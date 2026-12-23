//! The title screen and the menus that choose a race: the original's
//! frontend (MENUS.C), page by page, measured against the PAL v1.1 disc.
//!
//! Every page is a title in orange, a centred list whose chosen line
//! flashes orange and white, and the button prompts from `BUTTONS.CMP`.
//! Positions are the original's: its coordinates land [`Y`] lines lower
//! in its 240-line display, which is what these constants say.

use psx_pad::button;
use psx_hw::gpu::gp0;
use psx_rt::interrupts;
use psx_vram::{upload_bytes, VramRect};
use wo_format::menu_texture::{self, button as prompt};
use psx_gte::math::Mat3I16;
use psx_gte::scene;
use wo_format::{clut_word, image, menu_model, model, sfx, tpage_word, Common, Menu, MenuModels, Picture, Texture, IMAGE_H, IMAGE_W, PICTURE_CLUT, PICTURE_STRIP, PICTURE_VRAM};

use crate::hud::{self, Hud, Ink, Size};
use crate::render::{self, Clear, Frame, Instance, View, SCREEN_H, SCREEN_W};
use crate::screen::{Pad, Screen};

mod fx;
mod idle;
mod title_cycle;
mod audio_config;

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum RaceType {
    Championship,
    Single,
    TimeTrial,
    /// Split screen, with the six rivals (the original's link-cable
    /// TWO PLAYER RACE).
    TwoPlayer,
    /// Split screen, the two players alone (the original's HEAD TO HEAD).
    HeadToHead,
}

impl RaceType {
    pub fn two_player(self) -> bool {
        matches!(self, RaceType::TwoPlayer | RaceType::HeadToHead)
    }
}

/// How a two-player race shares the screen.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Split {
    /// One player above the other, each 320 x 120.
    Horizontal,
    /// Side by side, each 160 x 240.
    Vertical,
}

/// What the menus chose.
#[derive(Copy, Clone)]
pub struct Setup {
    pub race_type: RaceType,
    /// 0 Venom, 1 Rapier.
    pub class: usize,
    pub pilot: u8,
    pub circuit: usize,
    /// An attract-mode demonstration: the player's ship on autopilot.
    pub demo: bool,
    /// The native one-in-five attract branch overlays its staff roster.
    pub credits: bool,
    /// Championship lives left, shown as stars by the speedometer (0
    /// outside a championship).
    pub lives: u32,
    /// A championship's grid, the pilot in each slot from the back (the
    /// player's is 0), drawn when it starts (see [`crate::race::Race::new`]).
    pub grid: Option<[u8; 8]>,
    /// A two-player race's second pilot and screen split.
    pub pilot2: u8,
    pub split: Split,
    /// One return from the original ending to OPTION_MENU, not saved data.
    pub return_options: bool,
}

// MAIN.C firstTime transitions: 30 seconds on the first title, 5 after a
// demonstration (SCUS_943.01 loads 5 and 30 at 80019874/80019878 and multiplies
// by 30 loops a second, two video blanks each).
static mut TITLE_CYCLE: title_cycle::TitleCycle = title_cycle::TitleCycle::new();
// Retail MenuControl: 900 loops of two video blanks on the US disc, 750 on PAL.
const MENU_ATTRACT_AFTER: u32 = crate::rate::MENU_IDLE;

fn demonstration(screen: &mut Screen, menu: &Menu, last: Setup) -> Setup {
    // MAIN.C clears firstTime for both title and menu-idle demonstrations.
    // SAFETY: only the foreground menu loop accesses this state.
    unsafe { (&mut *core::ptr::addr_of_mut!(TITLE_CYCLE)).demo_started() };
    let choice = crate::demo_selection::Selection::new(&mut crate::fx::Rng::global());
    screen.show_image(menu.image(image::LOADING));
    Setup { race_type: RaceType::Single, class: 0, pilot: choice.pilot, circuit: choice.circuit, demo: true, credits: false, lives: 0, grid: None, ..last }
}

impl Setup {
    pub const fn new() -> Self {
        Self { race_type: RaceType::Single, class: 0, pilot: 6, circuit: 0, demo: false, credits: false, lives: 0, grid: None, pilot2: 7, split: Split::Horizontal, return_options: false }
    }

    /// The track folder for this circuit and class.
    pub fn track(&self) -> u8 {
        CIRCUITS[self.circuit].1[self.class]
    }
}

/// Circuits in the original's order, with their Venom and Rapier folders.
pub const CIRCUITS: [(&[u8], [u8; 2]); 7] = [
    (b"ALTIMA VII", [2, 3]),
    (b"KARBONIS V", [4, 5]),
    (b"TERRAMAX", [1, 6]),
    (b"KORODERA", [12, 7]),
    (b"ARRIDOS IV", [8, 11]),
    (b"SILVERSTREAM", [9, 13]),
    (b"FIRESTAR", [10, 14]),
];
pub const TEAMS: [&[u8]; 4] = [b"AG SYSTEMS", b"AURICOM", b"QIREX", b"FEISAR"];
pub const PILOTS: [&[u8]; 8] = [
    b"JOHN DEKKA",
    b"DANIEL CHANG",
    b"ARIAL TETSUO",
    b"ANASTASIA CHEROVOSKI",
    b"KEL SOLAAR",
    b"ARIAN TETSUO",
    b"SOFIA DE LA RENTE",
    b"PAUL JACKSON",
];

/// The original's menu coordinates are this many lines above where its
/// 240-line display shows them.
const Y: i16 = 5;
const X: i16 = hud::ORIGINAL_X;
/// A page title's top, and a list's first line and spacing.
const TITLE_Y: i16 = 21 + Y;
const LIST_Y: i16 = 130 + Y;
const LINE: i16 = 12;
/// The button prompts: select or start on the left, back on the right.
const PROMPT_LEFT: (i16, i16) = (30 + X, 210 + Y);
const PROMPT_RIGHT: (i16, i16) = (240 + X, 210 + Y);
/// The chosen line shows orange for this many VBlanks, then white as
/// long (measured: a 105-VBlank cycle).
const FLASH: u32 = 52;

/// Where menu backdrops are kept for the per-frame copy: the track's
/// first five texture columns, free while no track is loaded.
const BACKDROP: (u16, u16) = (320, 0);

fn upload_backdrop(menu: &Menu, i: usize) {
    psx_rt::present::wait_idle();
    upload_bytes(VramRect::new(BACKDROP.0, BACKDROP.1, IMAGE_W as u16, IMAGE_H as u16), menu.image(i));
}

/// Uploads circuit picture `i` and its CLUT; one is in VRAM at a time.
fn upload_picture(menu: &Menu, i: usize) {
    let Some(p) = menu.pictures.get(i) else { return };
    let (pixels, clut) = menu.picture(p);
    psx_rt::present::wait_idle();
    upload_bytes(VramRect::new(PICTURE_VRAM.0, PICTURE_VRAM.1, p.w / 2, p.h), pixels);
    upload_bytes(VramRect::new(PICTURE_CLUT.0, PICTURE_CLUT.1 + i as u16, 256, 1), clut);
}

/// The uploaded picture 1:1 with its top left at `(x, y)`: one quad per
/// texture page, UVs half-open so every texel lands on one pixel.
fn draw_picture(frame: &mut Frame, hud: &Hud, i: usize, p: &Picture, x: i16, y: i16) {
    let h = p.h.min(255);
    let mut sx = 0;
    while sx < p.w {
        let sw = (p.w - sx).min(PICTURE_STRIP as u16);
        let tex = Texture {
            clut: clut_word(PICTURE_CLUT.0, PICTURE_CLUT.1 + i as u16),
            tpage: tpage_word(PICTURE_VRAM.0 + sx / 2, PICTURE_VRAM.1, true),
            u: 0,
            v: 0,
            w: (sw - 1) as u8,
            h: (h - 1) as u8,
        };
        hud.image(frame, &tex, (0, 0, sw as u8, h as u8), (x + sx as i16, y, sw as i16, h as i16), hud::WHITE, None);
        sx += sw;
    }
    // GP0(01h) clears the texture cache, which VRAM uploads leave stale on
    // a console. Slot 0 draws in reverse insert order, so it runs first.
    frame.packet(0, &[gp0::CLEAR_CACHE]);
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Page {
    SaveOffer,
    /// SELECT NUMBER OF PLAYERS: the original's main menu.
    Players,
    /// The two-player race type (the original's link race types).
    RaceType2,
    /// The second player's team and pilot, on pad 2.
    Team2,
    Pilot2,
    Class,
    RaceType,
    Team,
    Pilot,
    Circuit,
    /// GAME CONFIGURATION: the original's options.
    Config,
    /// LOAD FROM (false) or SAVE TO (true) MEMORY CARD.
    Card(bool),
    Joypad,
    Audio,
    BestTimes,
    /// The best times of races (false) or time trials (true).
    Times(bool),
    /// Settings the original did not have (`options.rs`).
    Extras,
}

/// What a page's prompts offer.
#[derive(Copy, Clone, PartialEq, Eq)]
enum Prompts {
    Select,
    SelectBack,
    StartBack,
    Back,
}

/// MENU FX ENHANCED's state across frames (see `fx.rs`); `on` false is
/// the original's menus.
struct Fx {
    on: bool,
    bar: fx::Bar,
    nudge: fx::Nudge,
}

/// One page being drawn: the frame, the art, and the flash phase.
struct Draw<'a, 'f> {
    frame: &'f mut Frame,
    hud: &'a Hud<'a>,
    menu: &'a Menu<'a>,
    /// The chosen line is orange this frame.
    lit: bool,
    fx: &'f mut Fx,
    /// The confirm strobe is running (MENU FX ENHANCED).
    strobe: bool,
}

impl Draw<'_, '_> {
    /// A two-player page's header above its title: whose choice it is.
    fn player(&mut self, which: u8) {
        self.hud.ink_centered(self.frame, TITLE_Y - 14, if which == 1 { b"PLAYER 1" } else { b"PLAYER 2" }, Size::S8, Ink::White);
    }

    fn title(&mut self, text: &[u8]) {
        self.hud.ink_centered(self.frame, TITLE_Y, text, Size::S8, Ink::Red);
    }

    /// A centred list from `y`; line `at` flashes.
    fn list(&mut self, y: i16, items: &[&[u8]], at: usize) {
        for (i, item) in items.iter().enumerate() {
            let ink = if i == at && self.lit { Ink::Red } else { Ink::White };
            let from = self.frame.mark();
            self.hud.ink_centered(self.frame, y + i as i16 * LINE, item, Size::S8, ink);
            if i == at && self.strobe && !self.lit {
                // The strobe's white phase, brighter than the font's white.
                fx::edit(self.frame, from, &mut |p| p.tint(200));
            }
        }
        if self.fx.on {
            let w = self.hud.text_width(items[at.min(items.len() - 1)], Size::S8);
            // The orange phase flares the glow with the text.
            self.fx.bar.draw(self.frame, y + at as i16 * LINE, w, self.strobe && self.lit);
        }
    }

    /// A value changed by left or right on this page: written since `from`
    /// (a [`Frame::mark`]), on lines `rows`, from column `x` (see
    /// [`fx::Nudge::apply`]).
    fn nudge(&mut self, from: usize, rows: (i16, i16), x: i16, arrow_mid: i16) {
        if self.fx.on {
            self.fx.nudge.apply(self.frame, from, rows, x, arrow_mid);
        }
    }

    /// Starts a nudge toward `dir` (-1 left, 1 right; 0 none).
    fn kick(&mut self, dir: i8) {
        if self.fx.on && dir != 0 {
            self.fx.nudge.kick(dir);
        }
    }

    /// Menu art at its top left, unscaled and brightened as the original
    /// draws its prompts (colour 230: measured whites of 255 where the
    /// art holds 148). Like the original's sprites, one texel column short.
    fn art(&mut self, index: usize, x: i16, y: i16) {
        let t = &self.menu.textures[index];
        self.hud.sprite(self.frame, t, x, y, t.w as u16, t.h as u16 + 1, (230, 230, 230));
    }

    fn prompts(&mut self, p: Prompts) {
        match p {
            Prompts::Select | Prompts::SelectBack => self.art(menu_texture::BUTTONS + prompt::SELECT, PROMPT_LEFT.0, PROMPT_LEFT.1),
            Prompts::StartBack => self.art(menu_texture::BUTTONS + prompt::START, PROMPT_LEFT.0, PROMPT_LEFT.1),
            Prompts::Back => {}
        }
        if p != Prompts::Select {
            self.art(menu_texture::BUTTONS + prompt::BACK, PROMPT_RIGHT.0, PROMPT_RIGHT.1);
        }
    }
}

/// The chosen line of a list, moved by up and down (wrapping).
struct Cursor {
    at: usize,
    /// MENU FX ENHANCED: X on this page strobes the chosen line before the
    /// choice takes effect (set each frame by the page).
    confirm: bool,
    /// Frames of the confirm strobe left (0: none).
    strobe: u8,
}

/// What a list page's input did.
enum Choice {
    None,
    Chosen(usize),
    Back,
}

impl Cursor {
    fn step(&mut self, pad: &Pad, len: usize, back: bool) -> Choice {
        if self.strobe > 0 {
            self.strobe -= 1;
            return if self.strobe == 0 { Choice::Chosen(self.at) } else { Choice::None };
        }
        if pad.pressed(button::UP) {
            self.at = (self.at + len - 1) % len;
            crate::audio::play(sfx::MENU_MOVE);
        }
        if pad.pressed(button::DOWN) {
            self.at = (self.at + 1) % len;
            crate::audio::play(sfx::MENU_MOVE);
        }
        if pad.pressed(button::CROSS) {
            crate::audio::play(sfx::MENU_SELECT);
            if self.confirm {
                self.strobe = fx::STROBE;
                return Choice::None;
            }
            return Choice::Chosen(self.at);
        }
        if back && pad.pressed(button::TRIANGLE) {
            crate::audio::play(sfx::MENU_SELECT);
            return Choice::Back;
        }
        Choice::None
    }
}

/// The credit's colours, a loop: the logo's silver and blues into the
/// HUD's orange and yellow and back (GPU colour, 128 leaves the font's
/// greys as they are).
/// Silver sits between the blues and the warm colours, so no step mixes
/// blue with orange.
const CREDIT_COLOURS: [(u8, u8, u8); 6] = [(200, 204, 220), (110, 165, 235), (60, 100, 215), (200, 204, 220), (240, 205, 70), (232, 135, 35)];
/// VBlanks a colour takes to sweep once round the loop, and how far apart
/// in the loop neighbouring letters sit (in 256ths of the loop).
const CREDIT_PERIOD: u32 = 180;
const CREDIT_SPREAD: u32 = 10;
/// Its line, under the WIPEOUT logo (whose letters end on line 65) with
/// room to breathe, well above PRESS START (line 205).
const CREDIT_Y: i16 = 79;
/// Its right end, flush with the logo's last letter (which ends on
/// column 300).
const CREDIT_RIGHT: i16 = 300;

/// REBUILT WITH PSOXIDE, under the logo and flush with its right end, a
/// gradient sweeping along its letters in the logo's and the HUD's colours, over a shadow.
fn credit(hud: &Hud, frame: &mut Frame, t: u32) {
    const TEXT: &[u8] = b"REBUILT WITH PSOXIDE";
    let mut x = CREDIT_RIGHT - hud.text_width(TEXT, Size::S8);
    let phase = t % CREDIT_PERIOD * 256 / CREDIT_PERIOD;
    let n = CREDIT_COLOURS.len() as u32;
    for (i, &c) in TEXT.iter().enumerate() {
        let w = hud.text_width(&[c], Size::S8);
        if c != b' ' {
            // Where this letter is in the loop, 0..256, the gradient
            // running from right to left as the colours move.
            let at = (phase + 256 * 4 - CREDIT_SPREAD * i as u32) % 256;
            let k = at * n;
            let (a, b) = (CREDIT_COLOURS[(k / 256) as usize], CREDIT_COLOURS[((k / 256 + 1) % n) as usize]);
            let f = (k % 256) as i32;
            let mix = |p: u8, q: u8| (p as i32 + ((q as i32 - p as i32) * f >> 8)) as u8;
            // The HUD slot draws in reverse: the letter goes in before its
            // shadow so it lands on top.
            hud.text(frame, x, CREDIT_Y, &[c], Size::S8, (mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2)));
            hud.text(frame, x + 1, CREDIT_Y + 1, &[c], Size::S8, (12, 12, 20));
        }
        x += w;
    }
}

/// The title screen until Start (true), or until the attract demo is due.
#[optimize(size)]
fn title(screen: &mut Screen, pad: &mut Pad, hud: &Hud, menu: &Menu) -> bool {
    upload_backdrop(menu, image::TITLE);
    let start = interrupts::vblank_count(); #[cfg(feature = "gatelock")] let _grid = crate::rate::gate::Grid::begin_title();
    // SAFETY: only the foreground menu loop accesses this state.
    let timeout = unsafe { (&*core::ptr::addr_of!(TITLE_CYCLE)).timeout() };
    let mut wait = title_cycle::TitleWait::new(start, timeout);
    let enhanced = crate::progress::menu_fx();
    // MENU FX ENHANCED: frames of the confirm strobe left.
    let mut strobe = 0u8;
    loop {
        pad.poll();
        let frame = screen.begin(Clear::Copy(BACKDROP.0, BACKDROP.1));
        let t = interrupts::vblank_count().wrapping_sub(start); #[cfg(feature = "gatelock")] let t = crate::rate::gate::title_t();
        if enhanced {
            // First in, so it draws after the text (none of which it meets).
            fx::glint(frame, t, BACKDROP);
        }
        let from = frame.mark();
        let ink = if strobe > 0 && strobe / 2 % 2 == 0 { Ink::Red } else { Ink::White };
        hud.ink_centered(frame, 200 + Y, b"PRESS START", Size::S8, ink);
        if enhanced {
            // A slow breath, or the strobe's white phase at full.
            let k = if strobe > 0 { 176 } else { fx::pulse(t) };
            fx::edit(frame, from, &mut |p| p.tint(k));
        }
        // Not in the original: the edition name under the logo.
        credit(hud, frame, t);
        screen.present();
        if strobe > 0 {
            strobe -= 1;
            if strobe == 0 {
                return true;
            }
            continue;
        }
        // Retail MAIN expires the title before considering this input edge.
        let decision = wait.step(interrupts::vblank_count(), pad.pressed(button::START));
        if decision == Some(false) {
            return false;
        }
        if decision == Some(true) {
            crate::audio::play(sfx::MENU_SELECT);
            if enhanced {
                strobe = fx::STROBE;
                continue;
            }
            return true;
        }
    }
}

/// The title screen, then the menus. Returns the race to run, starting
/// from the previous choice.
pub fn run(screen: &mut Screen, pad: &mut Pad, hud: &Hud, common: &Common, menu: &Menu, models: &MenuModels, last: Setup, show_title: bool) -> Setup {
    // The original projects its menu models about (160, 90) of its menu
    // coordinates.
    scene::set_screen_offset(((SCREEN_W / 2 + X) as i32) << 16, ((90 + Y) as i32) << 16);
    let stage = Stage { common, models, view: View::new([0; 3], Mat3I16 { m: [[4096, 0, 0], [0, 4096, 0], [0, 0, 4096]] }) };
    // Retail MenuControl returns to MAIN when the menus sit idle, and MAIN's
    // loop shows the title again, with the title's own wait before any
    // demonstration (SCUS_943.01 80048dd8; see `rate::MENU_IDLE`).
    let mut show_title = show_title;
    let setup = loop {
        if let Some(setup) = pages(screen, pad, hud, &stage, menu, last, show_title) {
            break setup;
        }
        show_title = true;
    };
    scene::set_screen_offset(((SCREEN_W / 2) as i32) << 16, ((SCREEN_H / 2) as i32) << 16);
    setup
}

/// One visit to the menus; `None` when they were left idle, back to the title.
#[optimize(size)]
fn pages(screen: &mut Screen, pad: &mut Pad, hud: &Hud, stage: &Stage, menu: &Menu, last: Setup, show_title: bool) -> Option<Setup> {
    if show_title && !title(screen, pad, hud, menu) {
        // Left alone, the title runs a demonstration race.
        return Some(demonstration(screen, menu, last));
    }
    if show_title {
        // MAIN.C sets firstTime on selecting interactive play at the title.
        // Ordinary menu/race returns do not change it.
        unsafe { (&mut *core::ptr::addr_of_mut!(TITLE_CYCLE)).interactive_started() };
    }
    upload_backdrop(menu, image::BACKGROUND);

    let mut setup = last;
    setup.demo = false;
    setup.credits = false;
    let mut page = if crate::progress::take_save_offer() { Page::SaveOffer } else if setup.return_options { Page::Config } else { Page::Players };
    setup.return_options = false;
    // As in the original, every page opens on its first line.
    let mut cursor = Cursor { at: 0, confirm: false, strobe: 0 };
    let mut team = (setup.pilot / 2) as usize;
    // The circuit picture in VRAM, if any.
    let mut shown = None;
    let mut team2 = (setup.pilot2 / 2) as usize;
    // The second player's pad, polled on their pages only.
    let mut pad2 = Pad::new();
    let mut pad2_connected = false;
    // Whether the card holds this game's file, read when a card page opens.
    let mut card = crate::card_menu::Menu::new(false);
    let mut pad_selection = crate::controls::Selection::new(crate::progress::controls());
    let mut audio_selection = audio_config::Selection::new(0, 0, crate::rate::AUDIO_LEGACY, 0);
    audio_selection.active = false;
    let mut fxs = Fx { on: false, bar: fx::Bar::new(), nudge: fx::Nudge::new() };
    let mut fx_on;
    // MENU FX ENHANCED: the page change under way, and the page (and its
    // chosen line) being left.
    let mut slide: Option<(fx::Slide, Page, usize)> = crate::progress::menu_fx().then_some((fx::Slide::arriving(), page, 0));
    // A pad with nothing pressed, for frames that take no input.
    let still = Pad::new();
    let mut idle = idle::Idle::new(interrupts::vblank_count());
    // Opens a page on its first line.
    macro_rules! go {
        ($to:expr) => {
            turn(&mut page, &mut cursor.at, &mut slide, fx_on, $to)
        };
    }
    loop {
        pad.poll();
        if matches!(page, Page::Team2 | Page::Pilot2) {
            pad2_connected = pad2.poll_port2();
        }
        // MenuControl counts a loop with every button up and restarts the
        // count at any button down, held or new (SCUS_943.01 80048d44..80048d58).
        let now = interrupts::vblank_count();
        let action = pad.any_held()
            || (matches!(page, Page::Team2 | Page::Pilot2) && pad2.any_held());
        if idle.due(now, action, MENU_ATTRACT_AFTER) {
            if audio_selection.active { crate::audio::menu_preview_end(); }
            return None;
        }
        fx_on = crate::progress::menu_fx();
        fxs.on = fx_on;
        fxs.nudge.step();
        cursor.confirm = fx_on;
        let mut arrived = false;
        if let Some((s, ..)) = &mut slide {
            let was = s.leaving();
            if !s.step() {
                slide = None;
            } else {
                arrived = was && !s.leaving();
            }
        }
        if arrived {
            fxs.bar.snap();
        }
        // While the old page slides off it is drawn in place of the new one,
        // and nothing takes input until it has gone or the strobe ends.
        let leaving = slide.filter(|(s, ..)| s.leaving());
        let shown_page = (page, cursor.at);
        if let Some((_, from, at)) = leaving {
            (page, cursor.at) = (from, at);
        }
        let pad: &Pad = if leaving.is_some() || cursor.strobe > 0 { &still } else { &*pad };
        let pad2_in: &Pad = if leaving.is_some() || cursor.strobe > 0 { &still } else { &pad2 };
        let frame = screen.begin(Clear::Copy(BACKDROP.0, BACKDROP.1));
        let lit = if cursor.strobe > 0 { cursor.strobe / 2 % 2 == 0 } else { interrupts::vblank_count() / FLASH % 2 == 0 };
        let mut d = Draw { frame, hud, menu, lit, fx: &mut fxs, strobe: cursor.strobe > 0 };
        stage.draw(d.frame, menu, page, cursor.at, if page == Page::Pilot2 { team2 } else { team });
        // The page's own packets start here (the models stay in place).
        let from = d.frame.mark();
        match page {
            Page::SaveOffer => {
                d.title(b"SAVE PROGRESS");
                d.list(LIST_Y, &[b"NOT NOW", b"SAVE DATA"], cursor.at);
                d.prompts(Prompts::SelectBack);
                match cursor.step(pad, 2, true) {
                    Choice::Chosen(1) => {
                        card = crate::card_menu::Menu::new(true);
                        card.refresh();
                        go!(Page::Card(true));
                    }
                    Choice::Chosen(_) | Choice::Back => go!(Page::Players),
                    Choice::None => {}
                }
            }
            Page::Players => {
                d.title(b"SELECT NUMBER OF PLAYERS");
                d.list(LIST_Y, &[b"ONE PLAYER", b"TWO PLAYER", b"OPTIONS"], cursor.at);
                d.prompts(Prompts::Select);
                // Not in the original: L1, R1 and Select held while choosing
                // open every class and circuit, for testing.
                if pad.is_held(button::L1) && pad.is_held(button::R1) && pad.is_held(button::SELECT) && pad.pressed(button::CROSS) {
                    let mut p = crate::progress::get();
                    p.rapier = true;
                    p.firestar = true;
                    crate::progress::set(p);
                    crate::audio::play(sfx::MENU_TRANSITION);
                }
                match cursor.step(pad, 3, false) {
                    Choice::Chosen(0) => {
                        if setup.race_type.two_player() {
                            setup.race_type = RaceType::Single;
                        }
                        go!(Page::Class);
                    }
                    Choice::Chosen(1) => {
                        // The split and its field of view are ENHANCEMENTS.
                        setup.race_type = RaceType::TwoPlayer;
                        setup.split = if crate::progress::get().split_vertical { Split::Vertical } else { Split::Horizontal };
                        go!(Page::Class);
                    }
                    Choice::Chosen(_) => go!(Page::Config),
                    _ => {}
                }
            }
            Page::RaceType2 => {
                d.title(b"SELECT RACE TYPE");
                d.list(LIST_Y, &[b"TWO PLAYER RACE", b"HEAD TO HEAD"], cursor.at);
                d.prompts(Prompts::SelectBack);
                match cursor.step(pad, 2, true) {
                    Choice::Chosen(i) => {
                        setup.race_type = [RaceType::TwoPlayer, RaceType::HeadToHead][i];
                        go!(Page::Team);
                    }
                    Choice::Back => go!(Page::Class),
                    Choice::None => {}
                }
            }
            Page::Team2 | Page::Pilot2 => {
                // The second player chooses on pad 2; pad 1 can go back.
                let choosing_team = page == Page::Team2;
                let taken = !choosing_team && (team2 * 2 + cursor.at) as u8 == setup.pilot;
                if choosing_team {
                    d.player(2);
                    d.title(b"SELECT YOUR TEAM");
                    d.list(LIST_Y, &TEAMS, cursor.at);
                } else {
                    d.player(2);
                    d.title(b"SELECT YOUR PILOT");
                    d.list(LIST_Y, &[PILOTS[team2 * 2], PILOTS[team2 * 2 + 1]], cursor.at);
                    if taken {
                        d.hud.ink_centered(d.frame, 190 + Y, b"PLAYER ONE PILOT", Size::S8, Ink::Red);
                    }
                }
                if !pad2_connected {
                    d.hud.ink_centered(d.frame, 200 + Y, b"CONNECT CONTROLLER 2", Size::S8, Ink::Red);
                }
                d.prompts(Prompts::SelectBack);
                let step = match cursor.step(pad2_in, if choosing_team { 4 } else { 2 }, true) {
                    Choice::Chosen(_) if taken => Choice::None,
                    Choice::None if pad.pressed(button::TRIANGLE) => {
                        crate::audio::play(sfx::MENU_SELECT);
                        Choice::Back
                    }
                    other => other,
                };
                match (step, choosing_team) {
                    (Choice::Chosen(i), true) => {
                        team2 = i;
                        go!(Page::Pilot2);
                    }
                    (Choice::Chosen(i), false) => {
                        setup.pilot2 = (team2 * 2 + i) as u8;
                        go!(Page::Circuit);
                    }
                    (Choice::Back, true) => go!(Page::Pilot),
                    (Choice::Back, false) => go!(Page::Team2),
                    _ => {}
                }
            }
            Page::Class => {
                let rapier = crate::progress::rapier_open();
                d.title(b"SELECT RACING CLASS");
                d.list(LIST_Y, &[b"VENOM CLASS", b"RAPIER CLASS"], cursor.at);
                if !rapier && cursor.at == 1 {
                    d.hud.ink_centered(d.frame, 190 + Y, b"NOT AVAILABLE", Size::S12, Ink::Red);
                }
                d.prompts(Prompts::SelectBack);
                // Nothing to strobe for: RAPIER CLASS is not open yet.
                cursor.confirm &= rapier || cursor.at == 0;
                match cursor.step(pad, 2, true) {
                    Choice::Chosen(1) if !rapier => {}
                    Choice::Chosen(i) => {
                        setup.class = i;
                        go!(if setup.race_type.two_player() { Page::RaceType2 } else { Page::RaceType });
                    }
                    Choice::Back => go!(Page::Players),
                    Choice::None => {}
                }
            }
            Page::RaceType => {
                d.title(b"SELECT RACE TYPE");
                d.list(LIST_Y, &[b"CHAMPIONSHIP RACE", b"SINGLE RACE", b"TIME TRIAL"], cursor.at);
                d.prompts(Prompts::SelectBack);
                match cursor.step(pad, 3, true) {
                    Choice::Chosen(i) => {
                        setup.race_type = [RaceType::Championship, RaceType::Single, RaceType::TimeTrial][i];
                        go!(Page::Team);
                    }
                    Choice::Back => go!(Page::Class),
                    Choice::None => {}
                }
            }
            Page::Team => {
                if setup.race_type.two_player() {
                    d.player(1);
                }
                d.title(b"SELECT YOUR TEAM");
                d.list(LIST_Y, &TEAMS, cursor.at);
                d.prompts(Prompts::SelectBack);
                match cursor.step(pad, 4, true) {
                    Choice::Chosen(i) => {
                        team = i;
                        go!(Page::Pilot);
                    }
                    Choice::Back => go!(if setup.race_type.two_player() { Page::RaceType2 } else { Page::RaceType }),
                    Choice::None => {}
                }
            }
            Page::Pilot => {
                if setup.race_type.two_player() {
                    d.player(1);
                }
                d.title(b"SELECT YOUR PILOT");
                d.list(LIST_Y, &[PILOTS[team * 2], PILOTS[team * 2 + 1]], cursor.at);
                // X SELECT even when it starts a championship, as the PAL disc shows.
                d.prompts(Prompts::SelectBack);
                match cursor.step(pad, 2, true) {
                    Choice::Chosen(i) => {
                        setup.pilot = (team * 2 + i) as u8;
                        if setup.race_type == RaceType::Championship {
                            setup.circuit = 0;
                            return Some(setup);
                        }
                        if setup.race_type.two_player() {
                            go!(Page::Team2);
                            pad2_connected = pad2.poll_port2();
                        } else {
                            go!(Page::Circuit);
                        }
                    }
                    Choice::Back => go!(Page::Team),
                    Choice::None => {}
                }
            }
            Page::Circuit => {
                // Firestar, the seventh, once won.
                let count = if crate::progress::firestar_open() { 7 } else { 6 };
                if cursor.at >= count {
                    cursor.at = 0;
                }
                d.title(b"SELECT RACING CIRCUIT");
                d.hud.ink_centered(d.frame, 40 + Y, if setup.class == 0 { b"VENOM CLASS" } else { b"RAPIER CLASS" }, Size::S8, Ink::Red);
                // The original's 128x74 picture, unscaled (a texture pack
                // may remaster it at that size).
                if let Some((at, p)) = menu.circuit_picture(cursor.at) {
                    if shown != Some(at) {
                        upload_picture(menu, at);
                        shown = Some(at);
                    }
                    draw_picture(d.frame, hud, at, p, 96 + X, 50 + Y);
                }
                let names: [&[u8]; 7] = CIRCUITS.map(|c| c.0);
                d.list(127 + Y, &names[..count], cursor.at);
                d.prompts(Prompts::StartBack);
                match cursor.step(pad, count, true) {
                    Choice::Chosen(i) => {
                        setup.circuit = i;
                        return Some(setup);
                    }
                    Choice::Back => {
                        if setup.race_type.two_player() {
                            go!(Page::Pilot2);
                            pad2_connected = pad2.poll_port2();
                        } else {
                            go!(Page::Pilot);
                        }
                    }
                    Choice::None => {}
                }
            }
            Page::Config => {
                d.title(b"GAME CONFIGURATION");
                // ENHANCEMENTS is not in the original: the rebuild's settings.
                d.list(LIST_Y, &[b"LOAD DATA", b"SAVE DATA", b"JOYPAD CONFIG", b"AUDIO CONFIG", b"VIEW BEST TIMES", crate::options::TITLE], cursor.at);
                d.prompts(Prompts::SelectBack);
                match cursor.step(pad, 6, true) {
                    Choice::Chosen(i @ (0 | 1)) => {
                        card = crate::card_menu::Menu::new(i == 1);
                        card.refresh();
                        go!(Page::Card(i == 1));
                    }
                    Choice::Chosen(2) => {
                        pad_selection = crate::controls::Selection::new(crate::progress::controls());
                        go!(Page::Joypad);
                    }
                    Choice::Chosen(3) => {
                        let p = crate::progress::get();
                        audio_selection = audio_config::Selection::new(p.music, p.sfx, p.audio_balance, crate::music::choice());
                        crate::audio::menu_preview_begin();
                        go!(Page::Audio);
                    },
                    Choice::Chosen(4) => go!(Page::BestTimes),
                    Choice::Chosen(_) => go!(Page::Extras),
                    Choice::Back => {
                        go!(Page::Players);
                    }
                    Choice::None => {}
                }
            }
            Page::Card(_) => {
                if card_page(&mut d, pad, &mut card) {
                    go!(Page::Config);
                }
            }
            Page::Joypad => {
                if joypad(&mut d, pad, &mut pad_selection) {
                    go!(Page::Config);
                }
            }
            Page::Audio => {
                if audio(&mut d, pad, &mut cursor, &mut audio_selection) {
                    go!(Page::Config);
                }
            }
            Page::BestTimes => {
                d.title(b"VIEW BEST TIMES");
                d.list(LIST_Y, &[b"VIEW BEST RACE TIMES", b"VIEW BEST TIME TRIAL TIMES"], cursor.at);
                d.prompts(Prompts::SelectBack);
                match cursor.step(pad, 2, true) {
                    Choice::Chosen(i) => go!(Page::Times(i == 1)),
                    Choice::Back => go!(Page::Config),
                    Choice::None => {}
                }
            }
            Page::Times(trial) => {
                if times(&mut d, pad, &mut cursor, trial) {
                    go!(Page::BestTimes);
                }
            }
            Page::Extras => {
                if extras(&mut d, pad, &mut cursor, stage.common) {
                    go!(Page::Config);
                }
            }
        }
        if let Some((s, ..)) = slide {
            s.apply(d.frame, from);
        }
        if leaving.is_some() {
            (page, cursor.at) = shown_page;
        }
        screen.present();
    }
}

/// Opens page `to` on its first line, sliding from the page shown when
/// `slide_on` (MENU FX ENHANCED). Out of line: the menus call it from many
/// places.
#[inline(never)]
fn turn(page: &mut Page, at: &mut usize, slide: &mut Option<(fx::Slide, Page, usize)>, slide_on: bool, to: Page) {
    if slide_on {
        *slide = Some((fx::Slide::new(depth(to) < depth(*page)), *page, *at));
    }
    *page = to;
    *at = 0;
}

/// How deep a page is in the menus, for which way a page change slides
/// (toward a shallower page is going back).
fn depth(page: Page) -> u8 {
    match page {
        Page::SaveOffer | Page::Players => 0,
        Page::Class | Page::Config => 1,
        Page::RaceType | Page::RaceType2 | Page::Card(_) | Page::Joypad | Page::Audio | Page::BestTimes | Page::Extras => 2,
        Page::Team | Page::Times(_) => 3,
        Page::Pilot => 4,
        // A two-player race picks the second player's team and pilot
        // between the first's pilot and the circuit.
        Page::Team2 => 5,
        Page::Pilot2 => 6,
        Page::Circuit => 7,
    }
}

/// Native MusicVSfx: held balance audition, edge CD selection, explicit
/// session confirmation. Back discards the draft but leaves CD audition
/// playing, as the compiled caller does; the memory card is never written.
fn audio(d: &mut Draw, pad: &Pad, cursor: &mut Cursor, selection: &mut audio_config::Selection) -> bool {
    const BAR: (i16, i16) = (48 + X, 85 + Y);
    let from = d.frame.mark();
    for _ in 0..selection.navigate(pad.pressed(button::UP), pad.pressed(button::DOWN)) {
        crate::audio::menu_audio_move();
    }
    cursor.at = selection.row;
    d.hud.ink_text(d.frame, 60 + X, 20 + Y, b"AUDIO CONFIGURATION", Size::S8, Ink::Red);
    let lit = d.lit;
    let ink = |row| if selection.row == row && lit { Ink::Red } else { Ink::White };
    d.hud.ink_text(d.frame, 33 + X, 51 + Y, b"SFX", Size::S8, ink(0));
    d.hud.ink_text(d.frame, 250 + X, 139 + Y, b"MUSIC", Size::S8, ink(0));
    d.art(menu_texture::KNOB, BAR.0 - 9 + selection.position as i16, BAR.1 - 24);
    d.art(menu_texture::SLIDER, BAR.0, BAR.1);
    d.hud.ink_text(d.frame, 15 + X, 175 + Y, b"CD TRACK", Size::S8, ink(1));
    let mut buf = [b' '; 16];
    let name = crate::music::choice_name(selection.track, &mut buf);
    d.hud.ink_text(d.frame, 130 + X, 175 + Y, name, Size::S8, Ink::Red);
    d.prompts(Prompts::SelectBack);
    if selection.active {
        let update = selection.step(pad.is_held(button::LEFT), pad.is_held(button::RIGHT),
            pad.pressed(button::LEFT), pad.pressed(button::RIGHT), crate::music::choices());
        if let Some(level) = update.preview { crate::audio::menu_preview_volume(level); }
        if let Some(level) = update.cd_volume { crate::music::preview_volume(level); }
        for choice in update.audition.into_iter().flatten() {
            crate::audio::menu_audio_move();
            crate::music::audition(choice);
            d.kick(if pad.pressed(button::LEFT) { -1 } else { 1 });
        }
        let exit = if pad.pressed(button::CROSS) { Some(audio_config::Exit::Confirm) }
            else if pad.pressed(button::TRIANGLE) { Some(audio_config::Exit::Back) } else { None };
        if let Some(exit) = exit {
            let mut p = crate::progress::get();
            selection.finish(exit, &mut p);
            if exit == audio_config::Exit::Confirm {
                crate::audio::play(sfx::MENU_SELECT);
                crate::progress::set(p);
                crate::music::apply_options(&p);
                crate::audio::menu_audio_confirm(&p);
            } else {
                crate::audio::menu_preview_end();
                crate::audio::play(sfx::MENU_SELECT);
            }
            return true;
        }
    }
    d.nudge(from, (175 + Y, 175 + Y), 130 + X, 160);
    false
}

/// BEST RACE TIMES or BEST TIME TRIAL TIMES (ShowHiScores): a circuit's
/// five best times and names and its lap record, left and right through
/// Venom's circuits, then Rapier's once it is open. Returns true on back.
fn times(d: &mut Draw, pad: &Pad, cursor: &mut Cursor, trial: bool) -> bool {
    let count = if crate::progress::firestar_open() { 7 } else { 6 };
    let last = if crate::progress::rapier_open() { 2 * count - 1 } else { count - 1 };
    cursor.at = cursor.at.min(last);
    let (class, circuit) = (cursor.at / count, cursor.at % count);
    let from = d.frame.mark();
    let title: &[u8] = if trial { b"BEST TIME TRIAL TIMES" } else { b"BEST RACE TIMES" };
    d.hud.ink_centered(d.frame, 21 + Y, title, Size::S12, Ink::Red);
    d.hud.ink_centered(d.frame, 40 + Y, if class == 0 { b"VENOM" } else { b"RAPIER" }, Size::S8, Ink::Red);
    d.hud.ink_centered(d.frame, 58 + Y, CIRCUITS[circuit].0, Size::S12, Ink::Red);
    let mode = if trial { crate::progress::TIME_TRIAL } else { crate::progress::RACE };
    let t = crate::progress::table(class, circuit, mode);
    crate::scores::draw_table(d.hud, d.frame, &t);
    // The lap record and the arrows show 21 frames in 30 (the original's
    // frames at its 25 a second).
    let on = interrupts::vblank_count() / 2 % 30 <= 20;
    if on {
        d.hud.ink_text(d.frame, 40 + X, 195 + Y, b"LAP RECORD", Size::S8, Ink::White);
        crate::scores::big_time(d.hud, d.frame, 165 + X, 188 + Y, t.lap, Ink::Red);
    }
    // An arrow shows where there is a page that way (the PAL disc shows
    // no left arrow on the first).
    if cursor.at < last && on {
        d.art(menu_texture::BUTTONS + prompt::ARROW_RIGHT, 290 + X, 116 + Y);
    }
    if cursor.at > 0 && on {
        d.art(menu_texture::BUTTONS + prompt::ARROW_LEFT, 20 + X, 116 + Y);
    }
    d.prompts(Prompts::Back);
    if pad.pressed(button::RIGHT) {
        cursor.at = (cursor.at + 1).min(last);
        d.kick(1);
        crate::audio::play(sfx::MENU_MOVE);
    }
    if pad.pressed(button::LEFT) {
        cursor.at = cursor.at.saturating_sub(1);
        d.kick(-1);
        crate::audio::play(sfx::MENU_MOVE);
    }
    // The circuit's name and table, and the arrows.
    d.nudge(from, (58 + Y, 170), 0, 160);
    if pad.pressed(button::TRIANGLE) {
        crate::audio::play(sfx::MENU_SELECT);
        return true;
    }
    false
}

/// ENHANCEMENTS: the settings the original did not have (`options.rs`),
/// the same page the pause menu opens. Returns true on back.
fn extras(d: &mut Draw, pad: &Pad, cursor: &mut Cursor, common: &Common) -> bool {
    use crate::options::{Page, Step, VALUE_X};
    let mut page = Page { at: cursor.at };
    let step = page.step(pad, None);
    if matches!(step, Step::Changed) {
        // X steps a value the way right does.
        d.kick(if pad.pressed(button::LEFT) { -1 } else { 1 });
    }
    cursor.at = page.at;
    let from = d.frame.mark();
    page.draw(d.frame, d.hud, common, false);
    // The chosen value and its arrows (drawn two lines higher).
    let y = page.row_y();
    d.nudge(from, (y - 2, y), VALUE_X - 60, VALUE_X);
    if d.fx.on {
        // The highlight across the whole row, label to value.
        d.fx.bar.draw(d.frame, y, 228, false);
    }
    matches!(step, Step::Back)
}

/// The production manual-card owner retains failures and requires a fresh
/// confirmation before overwriting; entering or browsing never writes.
fn card_page(d: &mut Draw, pad: &Pad, card: &mut crate::card_menu::Menu) -> bool {
    use crate::card_menu::Stage;
    d.title(if card.save { b"SAVE TO MEMORY CARD" } else { b"LOAD FROM MEMORY CARD" });
    let label: &[u8] = if card.slot == 0 { b"CARD 1" } else { b"CARD 2" };
    d.hud.ink_centered(d.frame, 210 + Y + 1, label, Size::S8, Ink::Red);
    match card.stage {
        Stage::Browse => {
            let head: &[u8] = if card.full && card.error.is_none() { b"CARD FULL: REPLACE A FILE" } else { b"SELECT A SLOT" };
            if !(card.save && matches!(card.error, Some(crate::saves::Error::NoSpace))) {
                d.hud.ink_centered(d.frame, 60 + Y, head, Size::S8, Ink::White);
            }
            if let Some(e) = card.error {
                d.hud.ink_centered(d.frame, 112 + Y, crate::card_menu::error_text(e, card.save), Size::S12, Ink::Red);
                if card.save && matches!(e, crate::saves::Error::NoSpace) {
                    d.hud.ink_centered(d.frame, 134 + Y, b"FREE ONE BLOCK IN THE", Size::S8, Ink::White);
                    d.hud.ink_centered(d.frame, 146 + Y, b"MEMORY CARD MANAGER OR", Size::S8, Ink::White);
                    d.hud.ink_centered(d.frame, 158 + Y, b"PRESS SQUARE TO SWITCH.", Size::S8, Ink::White);
                }
            } else if card.rows() == 0 {
                d.hud.ink_centered(d.frame, 112 + Y, b"NO SAVED GAMES", Size::S8, Ink::Red);
            } else {
                for i in 0..card.rows() {
                    let (x, y) = (23 + (i % 2) as i16 * 150, 77 + Y + (i / 2) as i16 * 14);
                    let name: &[u8] = if i < card.count {
                        crate::saves::display_name(card.files[i].name())
                    } else { b"NEW FILE" };
                    d.hud.ink_text(d.frame, x, y, name, Size::S8, if i == card.at && d.lit { Ink::Red } else { Ink::White });
                }
            }
            d.hud.ink_centered(d.frame, 40 + Y, b"SQUARE SWITCH CARD", Size::S8, Ink::White);
            if pad.pressed(button::SQUARE) { card.switch_card(); }
            if pad.pressed(button::LEFT) { card.move_column(false); }
            if pad.pressed(button::RIGHT) { card.move_column(true); }
            if pad.pressed(button::UP) { card.move_row(false); }
            if pad.pressed(button::DOWN) { card.move_row(true); }
        }
        Stage::Name => {
            d.hud.ink_centered(d.frame, 60 + Y, b"ENTER NAME OF FILE", Size::S8, Ink::Red);
            d.hud.ink_text(d.frame, 40, 175 + Y, &card.letters[..card.len], Size::S16, Ink::White);
            let character = [b'A' + card.character];
            let text: &[u8] = match card.character { 26 => b"DEL", 27 => b"END", _ => &character };
            d.hud.ink_centered(d.frame, 150 + Y, text, Size::S16, Ink::Red);
            card.name_input(pad.is_held(button::LEFT), pad.is_held(button::RIGHT));
        }
        Stage::Confirm => {
            if card.full && card.overwrite {
                d.hud.ink_centered(d.frame, 100 + Y, b"CARD FULL", Size::S8, Ink::Red);
                d.hud.ink_centered(d.frame, 114 + Y, b"OLD FILE REMOVED FIRST", Size::S8, Ink::White);
            }
            d.hud.ink_centered(d.frame, 60 + Y, if card.overwrite { b"OVERWRITE EXISTING FILE" } else { b"PERFORM SAVE" }, Size::S8, Ink::Red);
            d.hud.ink_centered(d.frame, 74 + Y, card.selected_name(), Size::S8, Ink::White);
        }
        Stage::Saving => {
            d.hud.ink_centered(d.frame, 60 + Y, b"SAVING", Size::S8, Ink::Red);
            d.hud.ink_centered(d.frame, 74 + Y, card.selected_name(), Size::S8, Ink::White);
            d.hud.ink_centered(d.frame, 114 + Y, b"DO NOT REMOVE THE CARD", Size::S8, Ink::White);
            return card.saving();
        }
        Stage::Error => {
            if card.save && matches!(card.error, Some(crate::saves::Error::NoSpace)) {
                d.hud.ink_centered(d.frame, 136 + Y, b"USE AN EXISTING NAME", Size::S8, Ink::White);
                d.hud.ink_centered(d.frame, 150 + Y, b"OR FREE ONE BLOCK", Size::S8, Ink::White);
            }
            if let Some(e) = card.error { d.hud.ink_centered(d.frame, 112 + Y, crate::card_menu::error_text(e, card.save), Size::S12, Ink::Red); }
        }
    }
    d.prompts(Prompts::SelectBack);
    card.activate(pad.pressed(button::CROSS), pad.pressed(button::TRIANGLE))
}

/// JOYPAD CONFIGURATION previews native A..H and commits on Select;
/// Back discards the staged choice. Modern keeps its existing captions.
fn joypad(d: &mut Draw, pad: &Pad, selection: &mut crate::controls::Selection) -> bool {
    d.title(b"JOYPAD CONFIGURATION");
    let modern = selection.layout == crate::controls::MODERN;
    // Each control's caption and the red line to its button, measured on
    // the original's page.
    let line = |d: &mut Draw, a: (i16, i16), b: (i16, i16)| d.frame.ui_quad([a, b, (a.0, a.1 + 2), (b.0, b.1 + 2)], 0x0000_00FF);
    if modern {
        d.art(menu_texture::BUTTONS + prompt::VIEW, 249, 43);
        line(d, (248, 45), (208, 67));
        // Square looks back; the shoulder buttons are labelled in text, the
        // left pair left of the pad and the right pair above its right end.
        d.hud.ink_text(d.frame, 2, 124 + Y, b"LOOK BACK", Size::S8, Ink::White);
        line(d, (100, 128 + Y), (193, 88));
        d.hud.ink_text(d.frame, 6, 138 + Y, b"L2 FIRE", Size::S8, Ink::White);
        d.hud.ink_text(d.frame, 6, 150 + Y, b"L1 BRAKE", Size::S8, Ink::White);
        line(d, (60, 148 + Y), (121, 169));
        line(d, (80, 160 + Y), (121, 174));
        d.hud.ink_text(d.frame, 210, 138 + Y, b"R2 THRUST", Size::S8, Ink::White);
        d.hud.ink_text(d.frame, 210, 150 + Y, b"R1 BRAKE", Size::S8, Ink::White);
        line(d, (228, 148 + Y), (216, 157));
        line(d, (222, 160 + Y), (216, 163));
        d.hud.ink_centered(d.frame, 210 + Y, b"MODERN", Size::S8, Ink::Red);
    } else {
        let binding = crate::controls::binding(selection.layout);
        // The original's action captions move to the button used by each
        // preset; retain the port's already calibrated controller model.
        for (mask, art) in [(binding.thrust, prompt::THRUST), (binding.view, prompt::VIEW), (binding.fire, prompt::FIRE)] {
            let (x, y, from, to) = match mask {
                button::TRIANGLE => (249, 43, (248, 45), (208, 67)),
                button::CIRCLE => (255, 72, (254, 74), (223, 80)),
                button::CROSS => (237, 101, (232, 103), (206, 92)),
                button::SQUARE => (133, 121, (132, 119), (193, 80)),
                button::L1 => (23, 189, (81, 187), (121, 187)),
                _ => (255, 189, (252, 187), (216, 173)),
            };
            d.art(menu_texture::BUTTONS + art, x, y);
            line(d, from, to);
        }
        d.art(menu_texture::BUTTONS + prompt::LEFT_BRAKE, 19, 157);
        d.art(menu_texture::BUTTONS + prompt::RIGHT_BRAKE, 239, 157);
        for (a, b) in [((254, 158), (216, if binding.right == button::R1 { 173 } else { 163 })),
            ((89, 169), (121, if binding.left == button::L1 { 187 } else { 171 }))] {
            line(d, a, b);
        }
        d.hud.ink_centered(d.frame, 210 + Y, crate::controls::NAMES[selection.layout as usize], Size::S8, Ink::Red);
    }
    if d.lit {
        d.art(menu_texture::BUTTONS + prompt::ARROW_LEFT, 20, 120);
        d.art(menu_texture::BUTTONS + prompt::ARROW_RIGHT, 290, 120);
    }
    d.prompts(Prompts::SelectBack);
    match selection.step(pad) {
        crate::controls::SelectionStep::Changed => crate::audio::play(sfx::MENU_MOVE),
        crate::controls::SelectionStep::Confirm(_) => {
            crate::audio::play(sfx::MENU_SELECT);
            return true;
        }
        crate::controls::SelectionStep::Back => {
            crate::audio::play(sfx::MENU_SELECT);
            return true;
        }
        crate::controls::SelectionStep::None => {}
    }
    false
}

/// The pages' turning 3D models, drawn by the race renderer from a camera
/// at the origin looking along +z (the original's menu view).
struct Stage<'a> {
    common: &'a Common<'a>,
    models: &'a MenuModels<'a>,
    view: View,
}

/// The original's heading units: 4096 a turn.
fn instance(pos: [i32; 3], heading: i32) -> Instance {
    let (right, down, fwd) = crate::fx::basis([0, heading << 8, 0]);
    Instance { pos, right, down, fwd }
}

impl Stage<'_> {
    /// Menu model `index` at `pos`, turned to `heading`.
    fn model(&self, frame: &mut Frame, index: usize, pos: [i32; 3], heading: i32) {
        render::draw_model(frame, &self.view, &self.models.bank, self.models.parts(index), &instance(pos, heading), &[], None);
    }

    /// Pilot `pilot`'s ship at `pos`, turned to `heading`.
    fn ship(&self, frame: &mut Frame, pilot: u8, pos: [i32; 3], heading: i32) {
        let parts = self.common.parts(model::SHIPS + crate::race::model_of(pilot));
        render::draw_model(frame, &self.view, &self.common.bank, parts, &instance(pos, heading), &[], None);
    }

}

/// The original's turn rates, in its heading units a VBlank (it adds 40 a
/// frame to its models and takes 10 from its ships, at about 24 frames a
/// second in its menus).
const SPIN: i32 = 16;
const SHIP_SPIN: i32 = -4;

impl Stage<'_> {
    /// A light-sourced model's corner colours for `heading` (see
    /// [`wo_format::LitModel`]): each corner's normal turned with the
    /// model, lit by the file's three lights over its ambient term.
    fn light(&self, menu: &Menu, index: usize, heading: i32) {
        let Some(l) = menu.lit.iter().find(|l| l.model as usize == index) else { return };
        let (corners, normals) = menu.lit_tables(l);
        let (right, down, fwd) = crate::fx::basis([0, heading << 8, 0]);
        let dot = |a: [i32; 3], d: [i16; 4]| (a[0] * d[0] as i32 + a[1] * d[1] as i32 + a[2] * d[2] as i32) >> 12;
        // The lights in the model's own axes.
        let dirs = l.dirs.map(|d| [dot(right, d), dot(down, d), dot(fwd, d)]);
        let mut k = 0;
        for part in self.models.parts(index) {
            render::recolor(&self.models.bank, part, part.prim_count as usize, |_, _| {
                let n = normals.get(*corners.get(k)? as usize)?;
                k += 1;
                let mut rgb = 0;
                for ch in 0..3 {
                    let mut ir = (l.back[ch] as i32) << 4;
                    for (d, c) in dirs.iter().zip(&l.colours) {
                        let lit = ((d[0] * n[0] as i32 + d[1] * n[1] as i32 + d[2] * n[2] as i32) >> 12).clamp(0, 0x7FFF);
                        ir += ((c[ch] as i32) << 4) * lit >> 12;
                    }
                    let v = (l.base[ch] as i32 * ir.clamp(0, 0x7FFF) >> 12).min(255);
                    rgb |= (v as u32) << (8 * ch);
                }
                Some(rgb)
            });
        }
    }

    /// A light-sourced model, lit for its heading, then drawn.
    fn lit(&self, frame: &mut Frame, menu: &Menu, index: usize, pos: [i32; 3], heading: i32) {
        self.light(menu, index, heading);
        self.model(frame, index, pos, heading);
    }

    /// The models of a page and its chosen line, where the original puts
    /// them (MENUS.C), turning.
    fn draw(&self, frame: &mut Frame, menu: &Menu, page: Page, at: usize, team: usize) {
        // The renderer's visibility test reads the camera from the GTE's
        // light matrix, which a race leaves turned its own way.
        render::load_view(&self.view);
        let t = interrupts::vblank_count() as i32;
        let (spin, ship) = (t * SPIN, t * SHIP_SPIN);
        match page {
            Page::Players => match at {
                0 => self.ship(frame, 0, [0, 0, 800], ship),
                1 => {
                    self.ship(frame, 7, [-450, 0, 1100], ship);
                    self.ship(frame, 1, [450, 0, 1100], ship);
                }
                _ => self.lit(frame, menu, menu_model::RACE_TYPES, [0, -50, 600], spin),
            },
            Page::Class => self.lit(frame, menu, menu_model::CLASSES + at, [0, -25 * at as i32, 500], spin),
            Page::RaceType => match at {
                0 => self.lit(frame, menu, menu_model::RACE_TYPES + 1, [0, -50, 600], spin),
                1 => self.lit(frame, menu, menu_model::RACE_TYPES + 2, [0, -50, 600], spin),
                _ => self.model(frame, menu_model::OPTIONS, [0, -50, 600], spin),
            },
            Page::RaceType2 => match at {
                0 => self.lit(frame, menu, menu_model::RACE_TYPES + 2, [0, -50, 600], spin),
                _ => {
                    self.ship(frame, 7, [-450, 0, 1100], ship);
                    self.ship(frame, 1, [450, 0, 1100], ship);
                }
            },
            Page::Team | Page::Team2 => {
                // TEAMS.PRM holds Auricom, Qirex, Feisar, then AG Systems.
                self.model(frame, menu_model::TEAMS + [3, 0, 1, 2][at], [0, 0, 9000], spin);
                self.ship(frame, (at * 2) as u8, [-900, 800, 1500], ship);
                self.ship(frame, (at * 2 + 1) as u8, [900, 800, 1500], ship);
            }
            Page::Pilot | Page::Pilot2 => {
                const ORDER: [usize; 8] = [0, 4, 6, 7, 2, 5, 1, 3];
                let pilot = team * 2 + at;
                self.model(frame, menu_model::PILOTS + ORDER[pilot], [0, -400, 11000], spin);
                self.ship(frame, pilot as u8, [0, 700, 1300], ship);
            }
            Page::Config => match at {
                0 => self.model(frame, menu_model::OPTIONS + 2, [0, 0, 580], spin),
                1 => self.model(frame, menu_model::OPTIONS + 1, [0, 0, 580], spin),
                2 => self.model(frame, menu_model::PAD, [0, 0, 8700], spin),
                3 => self.model(frame, menu_model::OPTIONS + 3, [0, -28, 600], spin),
                4 => self.model(frame, menu_model::OPTIONS, [0, 0, 600], spin),
                _ => self.ship(frame, 0, [0, 0, 800], ship),
            },
            Page::BestTimes => self.model(frame, menu_model::OPTIONS, [0, 0, 600], spin),
            Page::Audio => self.model(frame, menu_model::OPTIONS + 4, [60, 404, 691], spin),
            Page::Joypad => {
                // The pad from the front, and again tipped over to show its
                // shoulder buttons; this page projects about line 120.
                scene::set_screen_offset(((SCREEN_W / 2 + X) as i32) << 16, ((120 + Y) as i32) << 16);
                self.model(frame, menu_model::PAD, [0, -1140, 6220], 0);
                let (right, down, fwd) = crate::fx::basis([-3440 << 8, 250 << 8, 10 << 8]);
                render::draw_model(frame, &self.view, &self.models.bank, self.models.parts(menu_model::PAD), &Instance { pos: [0, 2260, 6670], right, down, fwd }, &[], None);
                scene::set_screen_offset(((SCREEN_W / 2 + X) as i32) << 16, ((90 + Y) as i32) << 16);
            }
            _ => {}
        }
    }
}
