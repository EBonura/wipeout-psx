//! The loading indicator the boot shows between the intro movie and the first
//! menu frame: a small black square in the bottom-right corner with a spinner
//! in it, the same corner box every PSoXide game uses for its loads.
//!
//! The movie hands the display back black, and the boot then reads the sound
//! bank, the common pixels and the menus' code off the disc and the card. None
//! of it draws, so the screen read as a hang. This keeps the SDK's psx-loading
//! widget moving through those reads: the scene core calls [`idle`] on every
//! look of every CD wait (`psx_core::link::set_idle_hook`), and the widget
//! redraws when its spinner steps. The hook must not call the core.
//!
//! The widget is plain GP0 rectangles, so it needs no texture in VRAM and
//! nothing from the game's own renderer, which has not started yet. The spinner
//! is WipEout's red. It is drawn into both of the renderer's buffers, because
//! the movie leaves it unsaid which one the display shows.
//!
//! The hook stays for every later load, where it only speaks up: when the disc
//! has failed to read a few times in a row, it says so over the picture.

use psx_font::fonts::BASIC;
use psx_hw::gpu::{gp0, gp1};
use psx_loading::{Gp0, Look, Rgb, Style, Tail};
use psx_rt::interrupts;

const STYLE: Style = Style::new(&BASIC, "", Rgb(255, 64, 48), Rgb(0, 0, 0))
    .with_tail(Tail::Spinner {
        lit: Rgb(255, 64, 48),
        unlit: Rgb(64, 16, 12),
    })
    .scaled(2)
    .in_corner(32, 320, 240, 12)
    .timed(2, 64);

/// Reads that must fail in a row, a second or more each, before the player is told.
const FAILURES_TOLD: u32 = 3;
const FAULT: Style = Style::new(&BASIC, "DISC READ ERROR. CLEAN THE DISC", Rgb(255, 64, 48), Rgb(0, 0, 0)).with_tail(Tail::None);

/// VRAM line of the second 320x240 buffer.
const SECOND_BUFFER_Y: u32 = 240;

static mut ACTIVE: bool = false;
static mut START: u32 = 0;
static mut SHOWN: Option<Look> = None;
/// The disc error is on the picture.
static mut TOLD: bool = false;

/// Start showing the widget over the black the movie left.
pub fn begin() {
    // SAFETY: single-threaded boot; nothing else draws until the menus start.
    unsafe {
        START = interrupts::vblank_count();
        SHOWN = None;
        ACTIVE = true;
    }
    // The movie player leaves the display on one of its own buffers (it shows
    // them at (0, 0), (0, 256) and (512, 0)), cleared to black. Show the first
    // renderer buffer, at (0, 0), in the game's own mode (320 x 240, 15-bit,
    // progressive: the movie player rebuilds the caller's mode from GPUSTAT
    // and may leave its 24-bit one), and make sure the video is on. A
    // display start left on a movie buffer shows whatever the boot uploads
    // there (the common textures) until the first frame flips.
    psx_io::gpu::write_display_control(gp1::display_mode(1, 0, crate::rate::PAL, false, false));
    psx_io::gpu::write_display_control(gp1::display_start(0, 0));
    psx_io::gpu::write_display_control(gp1::display_enable(true));
    psx_core::link::set_idle_hook(Some(idle));
    idle();
}

/// Between disc sectors and during seeks: redraw if the spinner stepped, and
/// say when the disc does not read.
extern "C" fn idle() {
    // SAFETY: single-threaded; the state is only touched here and in `begin`/`end`.
    unsafe {
        let failing = psx_core::link::disc_failures() >= FAILURES_TOLD;
        if failing && !TOLD {
            draw(FAULT, FAULT.look(0));
        }
        TOLD = failing;
        if !ACTIVE {
            return;
        }
        let look = STYLE.look(interrupts::vblank_count().wrapping_sub(START));
        if SHOWN != Some(look) {
            SHOWN = Some(look);
            draw(STYLE, look);
        }
    }
}

/// `style`'s widget into both of the renderer's buffers.
#[optimize(size)]
fn draw(style: Style, look: Look) {
    // The mask bit and draw mode at their defaults, whatever was there before.
    psx_loading::prepare(&mut Gp0);
    for top in [0, SECOND_BUFFER_Y] {
        psx_io::gpu::write_command(gp0::draw_area_top_left_in_range(0, top));
        psx_io::gpu::write_command(gp0::draw_area_bottom_right_in_range(319, top + 239));
        psx_io::gpu::write_command(gp0::draw_offset_in_range(0, top));
        psx_loading::Indicator::new(style).draw(&mut Gp0, look);
    }
}

/// Stop the spinner: the menus are about to draw over the picture.
pub fn end() {
    // SAFETY: single-threaded.
    unsafe { ACTIVE = false };
}
