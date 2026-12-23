//! The original's best-times tables (HISCORES.C): five names and race
//! times a circuit, class and mode, the lap record, and the HALL OF FAME
//! name entry a placing race leads to.

use psx_pad::button;
use psx_rt::interrupts;
use wo_format::{sfx, texture, Common};

use crate::hud::{Hud, Ink, Size, ORIGINAL_X as X};
use crate::progress::{Table, ENTRIES};
use crate::render::Frame;
use crate::screen::Pad;

/// The original's coordinates land this many lines lower on screen.
const Y: i16 = 5;
const NAME_X: i16 = 40 + X;
const TIME_X: i16 = 165 + X;
/// The table's first row and spacing (DisplayHiScore), and the entry row.
const ROW_Y: i16 = 80 + Y;
const ROW: i16 = 20;
const ENTRY_Y: i16 = 185 + Y;

/// A time as the original's tables show it: minutes, seconds and the
/// point in the 16-pixel font, the tenths in the 8-pixel one, lower.
#[optimize(size)]
pub fn big_time(hud: &Hud, frame: &mut Frame, x: i16, y: i16, steps: u32, ink: Ink) {
    let time = crate::hud::time_text_tenths(steps / 3);
    let (text, tenth) = time.split_at(6);
    hud.ink_text(frame, x, y, text, Size::S16, ink);
    let w = hud.text_width(text, Size::S16);
    hud.ink_text(frame, x + w, y + 8, tenth, Size::S8, ink);
}

/// A name up to its first zero.
pub fn name(n: &[u8; 3]) -> &[u8] {
    &n[..n.iter().position(|&c| c == 0).unwrap_or(3)]
}

/// The five native DisplayHiScore rows: names in white, times in orange.
/// Its flashing branch tests i == -1 and is unreachable for rows 0..4.
#[optimize(size)]
pub fn draw_table(hud: &Hud, frame: &mut Frame, t: &Table) {
    for k in 0..ENTRIES {
        let y = ROW_Y + ROW * k as i16;
        hud.ink_text(frame, NAME_X, y, name(&t.names[k]), Size::S16, Ink::White);
        big_time(hud, frame, TIME_X, y, t.times[k], Ink::Red);
    }
}

/// Letters A to Z, then DEL and END (the original's character values).
const DEL: u8 = 26;
const END: u8 = 27;
/// Native NewHighScore's callback-counted horizontal pad delay. PAL retail
/// uses five, including the callback that accepts the direction.
const REPEAT: u32 = 5;

/// HALL OF FAME: a three-letter name for a time that placed. Left and
/// right choose a letter (or DEL, END), X takes it; after three letters
/// only DEL and END remain. Then the table shows the new row until X.
pub struct Entry {
    name: [u8; 3],
    letters: usize,
    at: u8,
    time: u32,
    held: u32,
    pending: bool,
    confirm_count: u8,
    /// The row the time took, once the name is entered.
    pub row: Option<usize>,
}

impl Entry {
    #[optimize(size)]
    pub fn new(time: u32) -> Self {
        Self { name: [0; 3], letters: 0, at: 0, time, held: 0, pending: false, confirm_count: 0, row: None }
    }

    /// One frame's input; the finished name and time once END is taken,
    /// and true when the page is done.
    #[optimize(size)]
    pub fn step(&mut self, pad: &Pad) -> (Option<([u8; 3], u32)>, bool) {
        if self.row.is_some() {
            if self.confirm_count >= 3 && pad.pressed(button::CROSS) {
                crate::audio::play(sfx::MENU_SELECT);
                return (None, true);
            }
            self.confirm_count = self.confirm_count.saturating_add(1);
            return (None, false);
        }
        // END changes ownership first; AddEntry2Table runs on the following
        // callback. That callback also advances the native confirmation gate.
        if self.pending {
            self.pending = false;
            self.confirm_count += 1;
            return (Some((self.name, self.time)), false);
        }
        let dir = if pad.is_held(button::RIGHT) { 1 } else if pad.is_held(button::LEFT) { -1 } else { 0 };
        if dir != 0 && self.held == 0 {
            let first = if self.letters == 3 { DEL } else { 0 };
            let n = END + 1 - first;
            self.at = first + ((self.at.max(first) - first + if dir > 0 { 1 } else { n - 1 }) % n);
            crate::audio::play(sfx::MENU_MOVE);
            self.held = REPEAT;
        }
        self.held = self.held.saturating_sub(1);
        if pad.pressed(button::CROSS) {
            match self.at {
                DEL => {
                    if self.letters > 0 {
                        crate::audio::play(sfx::MENU_SELECT);
                        self.letters -= 1;
                        self.name[self.letters] = 0;
                        self.at = 0;
                    }
                }
                END => {
                    crate::audio::play(sfx::MENU_SELECT);
                    self.pending = true;
                    self.confirm_count = 1;
                }
                c => {
                    crate::audio::play(sfx::MENU_SELECT);
                    self.name[self.letters] = b'A' + c;
                    self.letters += 1;
                    if self.letters == 3 {
                        self.at = END;
                    }
                }
            }
        }
        (None, false)
    }

    /// The page: HALL OF FAME, the table (with the new row once entered)
    /// and, while entering, the name so far with the flashing letter and
    /// the time.
    #[optimize(size)]
    pub fn draw(&self, hud: &Hud, frame: &mut Frame, common: &Common, table: &Table) {
        hud.ink_centered(frame, 20 + Y, b"HALL OF FAME", Size::S16, Ink::White);
        draw_table(hud, frame, table);
        if self.row.is_some() {
            return;
        }
        let entered = &self.name[..self.letters];
        hud.ink_text(frame, NAME_X, ENTRY_Y, entered, Size::S16, Ink::White);
        big_time(hud, frame, TIME_X, ENTRY_Y, crate::rate::record_steps(self.time), Ink::Red);
        let x = NAME_X + hud.text_width(entered, Size::S16);
        let ink = if interrupts::vblank_count() / 2 % 3 == 0 { Ink::White } else { Ink::Red };
        match self.at {
            DEL | END => {
                // The DEL and END marks, 24 pixels wide (AddDelEnd).
                let mut t = common.textures[texture::FONTS + if self.at == END { 7 } else { 8 }];
                if ink == Ink::Red {
                    t.clut = common.textures[texture::FONTS + 4].clut;
                }
                hud.sprite(frame, &t, x, ENTRY_Y, 24, 16, (128, 128, 128));
            }
            c => hud.ink_text(frame, x, ENTRY_Y, &[b'A' + c], Size::S16, ink),
        }
    }
}

#[cfg(test)]
#[path = "score_entry_tests.rs"]
mod entry_tests;
