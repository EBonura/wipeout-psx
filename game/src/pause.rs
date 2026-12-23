//! The race's pause menu, as the original's (OPTIONS.C InGameReset,
//! InGameConfirm, DeSelectScreen): the screen dimmed to half, PAUSED above a
//! steady highlight with pulsing text, CONTINUE, RESTART, QUIT and CD TRACK,
//! and a YES / NO question before restarting or quitting. ENHANCEMENTS is
//! the rebuild's own: it opens the menus' options page over the race, which
//! takes each change at once.

use psx_pad::button;
use psx_rt::interrupts;
use wo_format::{sfx, Common};

use crate::hud::{Hud, Ink, Size, ORIGINAL_X as X};
use crate::options;
use crate::race::Race;
use crate::render::Frame;
use crate::screen::Pad;

const ITEMS: [&[u8]; 5] = [b"CONTINUE", b"RESTART", b"QUIT", b"CD TRACK", options::TITLE];
const CD_TRACK: usize = 3;
const ENHANCEMENTS: usize = 4;

/// What the menu asks of the race.
pub enum Action {
    None,
    Resume,
    Restart,
    Quit,
    /// A setting changed: the race should move its camera to show it.
    Changed,
}

pub struct Pause {
    pub at: usize,
    /// Asking before quitting (true) or restarting, and whether YES is
    /// chosen (NO is first).
    confirm: Option<(bool, bool)>,
    /// The ENHANCEMENTS page, while it is open.
    options: Option<options::Page>,
}

/// START is an entry edge only while a race is running. Once paused,
/// the same edge belongs to the menu/modal's native selection path.
#[inline]
pub fn enter_requested(pad: &Pad, paused: bool, demo: bool, finished: bool) -> bool {
    !demo && !paused && !finished && pad.pressed(button::START)
}

/// PAUSED and the chosen line show for two thirds of each 75-VBlank
/// cycle, as near as the original's 50-tick captures show.
fn lit() -> bool {
    interrupts::vblank_count() % 75 < 50
}

impl Pause {
    pub const fn new() -> Self {
        Self { at: 0, confirm: None, options: None }
    }

    /// Whether the ENHANCEMENTS page is open: the race shows behind it
    /// without its HUD (the HUD SIZE line shows a sample of its own).
    pub fn options_open(&self) -> bool {
        self.options.is_some()
    }

    /// The menu as Start opens it.
    #[optimize(size)]
    pub fn open(&mut self) {
        self.at = 0;
        self.confirm = None;
        self.options = None;
        crate::audio::play(sfx::MENU_SELECT);
    }

    /// One frame's input. Settings changed here go to the progress and
    /// to `race` at once.
    #[optimize(size)]
    pub fn step(&mut self, pad: &Pad, race: &mut Race) -> Action {
        if let Some(page) = &mut self.options {
            return match page.step(pad, Some(race)) {
                options::Step::Back => {
                    self.options = None;
                    Action::None
                }
                options::Step::Changed => Action::Changed,
                options::Step::None => Action::None,
            };
        }
        if let Some((quit, yes)) = &mut self.confirm {
            if pad.pressed(button::TRIANGLE) {
                crate::audio::play(sfx::MENU_SELECT);
                self.confirm = None;
                return Action::None;
            }
            if pad.pressed(button::LEFT) || pad.pressed(button::RIGHT) {
                *yes = !*yes;
                crate::audio::play(sfx::MENU_MOVE);
            }
            if pad.pressed(button::CROSS) || pad.pressed(button::START) {
                crate::audio::play(sfx::MENU_SELECT);
                let (quit, yes) = (*quit, *yes);
                self.confirm = None;
                if yes {
                    return if quit { Action::Quit } else { Action::Restart };
                }
                // Native NO returns to CONTINUE and consumes the edge.
                self.at = 0;
            }
            return Action::None;
        }
        if pad.pressed(button::UP) {
            self.at = (self.at + ITEMS.len() - 1) % ITEMS.len();
            crate::audio::play(sfx::MENU_MOVE);
        }
        else if pad.pressed(button::DOWN) {
            self.at = (self.at + 1) % ITEMS.len();
            crate::audio::play(sfx::MENU_MOVE);
        }
        let step = if pad.pressed(button::LEFT) { -1 } else if pad.pressed(button::RIGHT) { 1 } else { 0 };
        if step != 0 {
            match self.at {
                CD_TRACK => {
                    let n = crate::music::choices();
                    crate::music::choose(((crate::music::choice() + n) as i8 + step) as u8 % n);
                    crate::audio::play(sfx::MENU_MOVE);
                }
                _ => {}
            }
        }
        if pad.pressed(button::CROSS) || pad.pressed(button::START) {
            match self.at {
                0 => {
                    crate::audio::play(sfx::MENU_SELECT);
                    return Action::Resume;
                }
                1 | 2 => {
                    crate::audio::play(sfx::MENU_SELECT);
                    self.confirm = Some((self.at == 2, false));
                }
                CD_TRACK => {
                    // Selection is acknowledged but does not leave pause.
                    crate::audio::play(sfx::MENU_SELECT);
                }
                ENHANCEMENTS => {
                    crate::audio::play(sfx::MENU_SELECT);
                    self.options = Some(options::Page::new());
                }
                _ => {}
            }
        }
        Action::None
    }

    /// The menu over the dimmed race. Call before the rest of the HUD:
    /// the HUD's slot draws in reverse order, so the race, the HUD, the
    /// dimming and then this text.
    #[optimize(size)]
    pub fn draw(&self, frame: &mut Frame, hud: &Hud, common: &Common, owner: Option<usize>) {
        use options::rect;
        if let Some(page) = &self.options {
            page.draw(frame, hud, common, true);
        } else {
            // The game draws slot zero backwards. Place the text first, then
            // the steady focus stripe so a blink never hides the selection.
            let lit = lit();
            let title: &[u8] = match owner {
                Some(0) => b"PLAYER 1 PAUSED",
                Some(_) => b"PLAYER 2 PAUSED",
                None => b"PAUSED",
            };
            let cx = 160 + X;
            let (top, bottom) = if let Some((quit, yes)) = self.confirm {
                hud.ink_centered(frame, 106, if quit { b"QUIT RACE" } else { b"RESTART RACE" }, Size::S8, Ink::White);
                for (on, x, text) in [(yes, cx - 49, &b"YES"[..]), (!yes, cx + 49, &b"NO"[..])] {
                    hud.ink_text(frame, x - hud.text_width(text, Size::S12) / 2, 132, text, Size::S12,
                        if on && lit { Ink::Red } else { Ink::White });
                    if on {
                        rect(frame, x - 34, 147, 68, 2, 0x18baff);
                        rect(frame, x - 34, 127, 68, 20, 0x70401c);
                    }
                }
                (66, 158)
            } else {
                for (i, item) in ITEMS.iter().enumerate() {
                    let y = 92 + 16 * i as i16;
                    hud.ink_centered(frame, y, item, Size::S8, if i == self.at && lit { Ink::Red } else { Ink::White });
                    if i == self.at {
                        rect(frame, cx - 91, y - 3, 3, 14, 0x18baff);
                        rect(frame, cx - 88, y - 3, 179, 14, 0x70401c);
                    }
                }
                if self.at == CD_TRACK {
                    let mut buf = [0; 16];
                    hud.ink_centered(frame, 177, crate::music::choice_name(crate::music::choice(), &mut buf), Size::S8, Ink::Red);
                    for (id, x) in [(wo_format::texture::ARROW_LEFT, cx - 90), (wo_format::texture::ARROW_RIGHT, cx + 78)] {
                        let tex = &common.textures[id];
                        hud.sprite(frame, tex, x, 175, tex.w as u16, tex.h as u16 + 1, (230, 230, 230));
                    }
                }
                (54, if self.at == CD_TRACK { 195 } else { 174 })
            };
            hud.ink_centered(frame, top + 9, title, Size::S12, Ink::Red);
            rect(frame, cx - 91, top + 27, 182, 1, 0x975727);
            let half = if owner.is_some() { 128 } else { 100 };
            rect(frame, cx - half, top, half * 2, bottom - top, 0x281810);
        }
        crate::results::dim(frame);
    }
}
