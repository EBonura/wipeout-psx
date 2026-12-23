//! MusicVSfx's staged selection. Audition changes hardware, confirmation
//! changes the session preference; neither action writes the memory card.

use crate::{progress, rate};

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Exit { Confirm, Back }

pub struct Selection {
    pub position: u8,
    pub track: u8,
    pub row: usize,
    pub active: bool,
    adjusted: bool,
}

pub struct Update {
    /// Direct SHIELDS channel volume, from the position before movement.
    pub preview: Option<i32>,
    pub cd_volume: Option<i32>,
    /// LEFT then RIGHT are independent edge owners on the CD row.
    pub audition: [Option<u8>; 2],
}

impl Selection {
    pub fn new(music: u8, sfx: u8, balance: u8, track: u8) -> Self {
        let legacy = if music >= 10 { 20 - sfx.min(10) } else { music };
        Self { position: if balance <= rate::AUDIO_SLIDER_RANGE { balance }
            else { (legacy as u16 * rate::AUDIO_SLIDER_RANGE as u16 / 20) as u8 },
            track, row: 0, active: true, adjusted: false }
    }

    pub fn navigate(&mut self, up: bool, down: bool) -> u8 {
        if !self.active { return 0; }
        let mut moves = 0;
        for pressed in [up, down] {
            if pressed { self.row ^= 1; moves += 1; }
        }
        moves
    }

    pub fn step(&mut self, left: bool, right: bool, left_edge: bool, right_edge: bool, tracks: u8) -> Update {
        let mut out = Update { preview: None, cd_volume: None, audition: [None; 2] };
        if !self.active { return out; }
        if self.row == 0 {
            out.preview = Some(0);
            if left || right {
                out.preview = Some(rate::audio_sample_level(self.position));
                self.position = if left { self.position.saturating_sub(1) }
                    else { self.position.saturating_add(1).min(rate::AUDIO_SLIDER_RANGE) };
                self.adjusted = true;
            }
            // Legacy/default volume behavior is untouched until adjustment.
            if self.adjusted { out.cd_volume = Some(rate::audio_cd_level(self.position)); }
        } else if tracks != 0 {
            if left_edge {
                self.track = if self.track == 0 { tracks - 1 } else { self.track - 1 };
                out.audition[0] = Some(self.track);
            }
            if right_edge {
                self.track = (self.track + 1) % tracks;
                out.audition[1] = Some(self.track);
            }
        }
        out
    }

    pub fn finish(&mut self, exit: Exit, committed: &mut progress::Progress) {
        self.active = false;
        if exit == Exit::Confirm {
            committed.cd_track = self.track;
            if self.adjusted { committed.audio_balance = self.position; }
        }
    }
}
