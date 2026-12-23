//! The page a race ends on, as the original's (RACECTRL.C, HUD.C
//! DisplayRaceInfo): the race dimmed to half behind, the verdict, the
//! position, each lap's time, the race time and the lap record, and the
//! CONTINUE prompt. The original also shows the pilot's portrait at the
//! right, loaded between complete frames into its reserved VRAM column.

use psx_rt::interrupts;
use psx_hw::gpu::{gp0, packet};
use wo_format::{texture, Common};

use crate::hud::{self, Hud, Ink, Size, ORIGINAL_X as X};
use crate::render::Frame;

/// The original's coordinates land this many lines lower on screen.
const Y: i16 = 5;

/// How the race went, for the page's heading.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// First in a single race, top three in a championship.
    Congratulations,
    /// Below first in a single race.
    BadLuck,
    /// Below third in a championship.
    FailedToQualify,
    /// A time trial, which the original heads with nothing.
    None,
}

pub struct Page {
    pub verdict: Verdict,
    /// 1 to 8, or 0 to leave the position out (a time trial).
    pub position: u32,
    pub laps: [i32; 3],
    pub race_time: i32,
    pub lap_record: u32,
    /// A record the race set: its line flashes.
    pub new_race_record: bool,
    pub new_lap_record: bool,
}

/// `MM:SS.T` from the selected runtime step rate.
#[optimize(size)]
fn time(steps: i32) -> [u8; 7] {
    crate::hud::time_text_tenths(crate::rate::clock_tenths(steps))
}

/// The original's flashing record lines: shown 21 frames in every 30.
fn shown() -> bool {
    interrupts::vblank_count() / 2 % 30 <= 20
}

impl Page {
    /// Draws the page. Call before the rest of the HUD (its slot draws in
    /// reverse), so the dimming covers the race and the HUD but not this.
    #[optimize(size)]
    pub fn draw(&self, frame: &mut Frame, hud: &Hud, common: &Common) {
        let heading: &[u8] = match self.verdict {
            Verdict::Congratulations => b"CONGRATULATIONS",
            Verdict::BadLuck => b"BAD LUCK",
            Verdict::FailedToQualify => b"FAILED TO QUALIFY",
            Verdict::None => b"",
        };
        hud.ink_centered(frame, 20 + Y, heading, Size::S8, Ink::Red);
        if self.verdict != Verdict::None { crate::result_portrait::draw(frame, hud); }
        if self.position > 0 {
            let mut buf = [0u8; 10];
            hud.ink_text(frame, 15 + X, 50 + Y, b"RACE POSITION", Size::S8, Ink::Red);
            hud.ink_text(frame, 155 + X, 50 + Y, hud::digits(&mut buf, self.position), Size::S8, Ink::White);
        }
        hud.ink_text(frame, 15 + X, 80 + Y, b"RACE STATISTICS", Size::S8, Ink::Red);
        for (i, &lap) in self.laps.iter().enumerate() {
            let y = 95 + Y + 12 * i as i16;
            hud.ink_text(frame, 25 + X, y, b"LAP", Size::S8, Ink::Red);
            hud.ink_text(frame, 65 + X, y, &[b'1' + i as u8], Size::S8, Ink::Red);
            hud.ink_text(frame, 85 + X, y, &time(lap), Size::S8, Ink::White);
        }
        if !self.new_race_record || shown() {
            hud.ink_text(frame, 15 + X, 170 + Y, if self.new_race_record { b"RACE RECORD" } else { b"RACE TIME" }, Size::S8, Ink::Red);
            hud.ink_text(frame, 25 + X, 182 + Y, &time(self.race_time), Size::S8, Ink::White);
        }
        if self.lap_record > 0 && (!self.new_lap_record || shown()) {
            hud.ink_text(frame, 15 + X, 194 + Y, b"LAP RECORD", Size::S8, Ink::Red);
            hud.ink_text(frame, 25 + X, 206 + Y, &hud::record_time_text(self.lap_record), Size::S8, Ink::White);
        }
        // The CONTINUE prompt, brightened like the menus' prompts.
        let t = &common.textures[texture::CONTINUE];
        hud.sprite(frame, t, 120 + X, 220 + Y, t.w as u16, t.h as u16 + 1, (230, 230, 230));
        dim(frame);
    }
}

/// The original's DeSelectScreen: black at half over what is drawn before.
#[optimize(size)]
pub fn dim(frame: &mut Frame) {
    const WORDS: [u32; 6] = [
        gp0::draw_mode_in_range(0, 0, 0, 0, false, false),
        packet::FLAT_QUAD | packet::SEMI_TRANSPARENT,
        0,
        320,
        240 << 16,
        320 | 240 << 16,
    ];
    frame.packet(0, &WORDS);
}
