//! Presentation and input shared by every part of the game: the two
//! frames in flight, the hand-over to the SDK's presenter, and the pad.

use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;

use psx_gpu::display::{DoubleBuffer, Resolution};
use psx_hw::gpu::gp1;
use psx_io::periph::ControllerPort;
use psx_pad::{Controllers, PadEdges, PadFrame, PadState, Port, Rumble};
use psx_rt::interrupts;
use psx_rt::present::{self, Part, PresentCap, Presenter};
use psx_telemetry::{counter, emit as telemetry, stage};
use psx_vram::{upload_bytes, VramRect};

use crate::progress::Progress;
use crate::render::{Clear, Frame, SCREEN_H, SCREEN_W};

/// Zeroed (.bss) storage; Screen::new initializes both frames in place.
static mut FRAMES: MaybeUninit<[Frame; 2]> = MaybeUninit::zeroed();

pub struct Screen {
    frames: &'static mut [Frame; 2],
    /// The framebuffer side being drawn; the presenter moves it when a
    /// frame's last part goes out.
    buffers: DoubleBuffer,
    presenter: Presenter,
    presented: u32,
    fps_mark: u32,
    pub fps: u32,
    pub frame_id: u32,
}

impl Screen {
    /// Takes the frames; call once, after the VBlank counter is installed.
    pub fn new() -> Self {
        // SAFETY: the only reference to FRAMES, made once at boot. A
        // frame's storage is rebuilt only after the GPU has finished with
        // it: `begin` and `begin_view` wait for the walks that read it.
        let frames = unsafe {
            let ptr = addr_of_mut!(FRAMES).cast::<Frame>();
            Frame::initialize_at(ptr, 0);
            Frame::initialize_at(ptr.add(1), 1);
            &mut *ptr.cast::<[Frame; 2]>()
        };
        Self {
            frames,
            buffers: DoubleBuffer::new(Resolution::R320X240),
            // The frames' own lists clear and set the drawing area, so the
            // presenter adds no clear.
            presenter: Presenter::new(None),
            presented: 0,
            fps_mark: interrupts::vblank_count(),
            fps: 0,
            frame_id: 0,
        }
    }

    /// The framebuffer side the frame being built draws into.
    fn side(&self) -> usize {
        usize::from(self.buffers.draw_origin().1 != 0)
    }

    /// Waits until the GPU is done with both frames, so the retained
    /// storage can stage a chunk.
    pub fn release_retained(&mut self) {
        present::wait_idle();
    }

    /// Builds both frames' retained packets for racer `slot`'s ship.
    pub fn prepare_ship<const SPLIT: bool>(&mut self, slot: usize, bank: &wo_format::Bank, part: &wo_format::Object) {
        // The ship banks share the menus' overlay region (overlay.rs).
        assert!(!crate::overlay::resident(), "a race wrote its ships over the menus' code");
        self.release_retained();
        crate::render::place_ship(slot, bank, part);
        for frame in self.frames.iter_mut() {
            frame.prepare_ship(slot, bank, part);
        }
    }

    /// Builds both frames' retained packet banks for `track` from its
    /// templates, which may sit in the second frame's bank (the copy runs
    /// after the first bank is built).
    pub fn prepare(&mut self, track: &wo_format::Track, templates: &[u32]) {
        self.release_retained();
        let (first, second) = self.frames.split_at_mut(1);
        let words = first[0].prepare(track, templates);
        second[0].copy_retained(&first[0], words, track.objects.len());
    }

    /// Colours one light of the start gantries in both frames' retained
    /// packets (EFFECTS.C `ColourStartBoom`): polygon `light` of every
    /// gantry object.
    pub fn colour_booms(&mut self, track: &wo_format::Track, light: usize, rgb: u32) {
        let bank = track.bank();
        for &b in track.header.booms.iter().filter(|&&b| (b as usize) < track.objects.len()) {
            let heads = bank.heads_of(&track.objects[b as usize]);
            for frame in self.frames.iter_mut() {
                frame.recolor_retained(heads, b as usize, light, rgb);
            }
        }
    }

    /// Starts the next frame.
    pub fn begin(&mut self, clear: Clear) -> &mut Frame {
        telemetry::frame_begin(self.frame_id);
        self.frame_id = self.frame_id.wrapping_add(1);
        // This side's storage was last read by the frame two back.
        telemetry::stage_begin(stage::PRESENT);
        present::wait_arena_free();
        telemetry::stage_end(stage::PRESENT);
        let side = self.side();
        let frame = &mut self.frames[side];
        frame.begin((side as u16) * SCREEN_H as u16, clear);
        frame
    }

    pub fn frame(&mut self) -> &mut Frame {
        let side = self.side();
        &mut self.frames[side]
    }

    /// Hands the frame to the presenter, which shows it at the first
    /// VBlank the cap allows once it is drawn.
    pub fn present(&mut self) {
        // The frame before must be on screen before this one is handed over, as
        // the game's own queue made it wait: the loop then runs no frame ahead of
        // the display, so what a frame shows (a menu's animation, a race step)
        // and when a pad press reaches it stay where they were.
        telemetry::stage_begin(stage::PRESENT);
        present::wait_slot_empty();
        present::wait_flip();
        telemetry::stage_end(stage::PRESENT);
        telemetry::stage_begin(stage::OT_SUBMIT);
        let side = self.side();
        self.frames[side].finish();
        #[cfg(feature = "gatelock")]
        crate::rate::gate::before_submit();
        // SAFETY: the list is this frame's own, ends on the draw-done node,
        // and stays untouched until `begin` has waited for its walk.
        unsafe { self.presenter.submit(&mut self.buffers, self.frames[side].head(), Part::Final) };
        crate::music::update::<false>();
        crate::audio::tick::<false>();
        telemetry::stage_end(stage::OT_SUBMIT);
        telemetry::counter(counter::VISUAL_FRAMES, 1);
        self.count_presented();
    }

    fn count_presented(&mut self) {
        self.presented += 1;
        let now = interrupts::vblank_count();
        if now.wrapping_sub(self.fps_mark) >= crate::rate::FR60 as u32 {
            self.fps = self.presented * crate::rate::FR60 as u32 / now.wrapping_sub(self.fps_mark);
            self.presented = 0;
            self.fps_mark = now;
        }
    }

    /// Split screen (split.rs): frame 0 draws the first view and frame 1 the
    /// second, both into the framebuffer half the next displayed frame
    /// uses. Starts view `v`'s list for the screen rectangle `rect` (x, y,
    /// w, h), within the displayed frame [`Screen::begin_split_frame`] started.
    pub fn begin_view(&mut self, v: usize, rect: (u16, u16, u16, u16), clear: Clear) -> &mut Frame {
        let (x, y, w, h) = rect;
        // A view's storage was read by the same view of the frame before:
        // for the first view, until that frame's second part was kicked
        // (which needs its first part's walk to have ended); for the second,
        // until this frame's first part was kicked (which needs the frame
        // before to be on screen).
        telemetry::stage_begin(stage::PRESENT);
        present::wait_slot_empty();
        telemetry::stage_end(stage::PRESENT);
        let top = (self.side() as u16) * SCREEN_H as u16;
        let frame = &mut self.frames[v];
        frame.begin_view(x, top + y, w, h, clear, v == 1);
        frame
    }

    /// Starts a displayed frame of a split screen (its telemetry marker
    /// first, so the race step belongs to it).
    pub fn begin_split_frame(&mut self) {
        telemetry::frame_begin(self.frame_id);
        self.frame_id = self.frame_id.wrapping_add(1);
    }

    /// The framebuffer line the current split-screen frame draws from.
    pub fn split_top(&self) -> u16 {
        self.side() as u16 * SCREEN_H as u16
    }

    /// Hands over the first view, a part of the frame that shows nothing yet.
    pub fn submit_first_view(&mut self) {
        telemetry::stage_begin(stage::OT_SUBMIT);
        self.frames[0].finish();
        // SAFETY: as in `present`; the list holds no draw-done node.
        unsafe { self.presenter.submit(&mut self.buffers, self.frames[0].head(), Part::More) };
        telemetry::stage_end(stage::OT_SUBMIT);
    }

    /// Hands over the second view, which ends the frame: the presenter shows
    /// it at the first VBlank the split screen's cap allows.
    pub fn submit_last_view(&mut self) {
        telemetry::stage_begin(stage::OT_SUBMIT);
        self.frames[1].finish();
        // SAFETY: as in `present`.
        unsafe { self.presenter.submit(&mut self.buffers, self.frames[1].head(), Part::Final) };
        crate::music::update::<true>();
        crate::audio::tick::<true>();
        telemetry::stage_end(stage::OT_SUBMIT);
        telemetry::counter(counter::VISUAL_FRAMES, 1);
        self.count_presented();
    }

    /// Starts a split screen: no frame shows for less than two VBlanks.
    pub fn start_split(&mut self) {
        // The frames the last whole-screen frame used are now the views' storage.
        present::wait_idle();
        present::set_cap(PresentCap::HZ30);
    }

    /// Ends a split screen: its last frame is on screen, and the screen is
    /// back to whole frames at the full display rate.
    pub fn end_split(&mut self) {
        present::wait_idle();
        present::set_cap(PresentCap::UNCAPPED);
    }

    /// Waits until nothing is in flight, then puts a full-screen image in
    /// both framebuffers (a static screen during a load).
    pub fn show_image(&mut self, pixels: &[u8]) {
        present::wait_idle();
        for side in 0..2u16 {
            upload_bytes(VramRect::new(0, side * SCREEN_H as u16, SCREEN_W as u16, SCREEN_H as u16), pixels);
        }
    }
}

/// Puts the picture where SCREEN X and SCREEN Y say, in the GPU's display
/// range (GP1 06h and 07h): a CRT's overscan differs from set to set, and the
/// picture is moved in the video signal, not in VRAM, so nothing is cropped.
/// The 320x240 window starts at clock 0x260 and line 0x10 for NTSC or
/// 0x23 for PAL. A pixel is 8 clocks wide and the picture 240 lines high,
/// matching the SDK's `DisplayConfig::with_offset` for the selected mode.
pub fn apply_display(p: &Progress) {
    let left = (0x260 + p.screen_x as i32 * 8).max(0) as u32;
    let top = (crate::rate::literal(0x10, 0x23) + p.screen_y as i32).max(0) as u32;
    psx_io::gpu::write_display_control(gp1::h_display_range(left, left + 320 * 8));
    psx_io::gpu::write_display_control(gp1::v_display_range(top, top + 240));
}

/// The pad, with edges.
pub struct Pad {
    /// This poll's buttons and the poll before's (edges come from here).
    pub frame: PadFrame,
    edges: PadEdges,
    /// The left stick as the last poll found it, centred counts: the SDK's one
    /// stick rule (`PadState::menu_stick`), zero unless the pad reports sticks.
    pub stick: (i16, i16),
    /// The last poll found a pad in analog mode (a DualShock).
    pub analog: bool,
}

/// Both ports' driver state, one for every `Pad`: the analog handshake runs once for a
/// pad plugged in, not once for each `Pad::new`, and a garbled packet keeps the last clean
/// state instead of reading as every button released.
static mut CONTROLLERS: Controllers = Controllers::new();

fn poll_port(port: Port) -> PadState {
    // SAFETY: single-threaded; the pad polls, the rumble packets and the card run one after
    // another, each borrowing the port for the length of its transaction.
    let (pads, mut bus) = unsafe { (&mut *addr_of_mut!(CONTROLLERS), ControllerPort::steal()) };
    *pads.poll(&mut bus, port)
}

/// Port one's buttons now, for the boot splash's skip.
pub fn port_one_buttons() -> psx_pad::ButtonState {
    poll_port(Port::One).buttons
}

/// What the motors of a player's pad (`seat` 0 is port 1, 1 is port 2) are asked for on
/// every poll from now on. The first request for a port maps its motors, a few frames.
pub fn set_rumble(seat: usize, rumble: Rumble) {
    let port = if seat == 0 { Port::One } else { Port::Two };
    // SAFETY: as `poll_port`.
    let (pads, mut bus) = unsafe { (&mut *addr_of_mut!(CONTROLLERS), ControllerPort::steal()) };
    pads.set_rumble(&mut bus, port, rumble);
}

impl Pad {
    pub const fn new() -> Self {
        Self {
            frame: PadFrame::new(0, 0),
            edges: PadEdges::new(),
            stick: (0, 0),
            analog: false,
        }
    }

    pub fn poll(&mut self) {
        let state = poll_port(Port::One);
        self.frame = self.edges.update(state.buttons.bits());
        self.stick = state.menu_stick();
        self.analog = state.is_analog();
    }

    /// Polls the pad in port 2 instead (the split screen's second player);
    /// false when no pad answers there.
    pub fn poll_port2(&mut self) -> bool {
        let state = poll_port(Port::Two);
        self.frame = self.edges.update(state.buttons.bits());
        self.stick = state.menu_stick();
        self.analog = state.is_analog();
        state.is_connected()
    }

    pub fn is_held(&self, mask: u16) -> bool {
        self.frame.is_held(mask)
    }

    pub fn pressed(&self, mask: u16) -> bool {
        self.frame.group_pressed(mask)
    }

    /// Any digital button down, held or new.
    pub fn any_held(&self) -> bool {
        self.frame.held() != 0
    }

    /// Native raw digital edges, including a new button while another is held.
    pub fn any_pressed(&self) -> bool {
        self.frame.pressed() != 0
    }
}
