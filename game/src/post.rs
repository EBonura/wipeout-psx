//! After the finish line, as the original's race control (RACECTRL.C)
//! steps through its pages over the dimmed race: the results, then in a
//! championship the race's points and the championship table, or the
//! question to qualify again or quit, or GAME OVER; after a single race or
//! a time trial, whether to restart it.

use psx_pad::button;
use psx_rt::interrupts;
use wo_format::{sfx, Common};

use crate::hud::{self, Hud, Ink, Size, ORIGINAL_X as X};
use crate::menus::PILOTS;
use crate::render::Frame;
use crate::results::{self, Page as Results};
use crate::screen::Pad;

/// The original's coordinates land this many lines lower on screen.
const Y: i16 = 5;

/// Championship points by finishing position.
pub const POINTS: [u32; 8] = [9, 7, 5, 3, 2, 1, 0, 0];
/// A championship race qualifies the player in the top three.
pub const QUALIFY: usize = 3;

/// A championship in progress, kept by the caller across its races.
pub struct Championship {
    /// Points by pilot.
    pub points: [u32; 8],
    /// Lives left: failing to qualify or restarting costs one.
    pub lives: u32,
    pub season: crate::championship::Season,
    pub ending: Option<crate::championship::Advance>,
    /// Native standings are retained per pilot, not reconstructed as rows.
    pub positions: [u8; 8],
}

impl Championship {
    pub fn new(class: usize, bonus: bool, lives: u32) -> Self {
        Self { points: [0; 8], lives, season: crate::championship::Season::new(class, bonus), ending: None, positions: [0; 8] }
    }

    /// UpdateRaceHud owns this transition at the finish, before page input.
    pub fn finish(&mut self, ranks: [u8; 8], player: u8) {
        self.ending = None;
        let own_rank = ranks[player as usize];
        if own_rank == 0 { return; }
        if own_rank as usize > QUALIFY {
            self.lives = self.lives.saturating_sub(1);
            return;
        }
        if self.lives == 0 { return; }
        for (pilot, &rank) in ranks.iter().enumerate() {
            if let Some(points) = rank.checked_sub(1).and_then(|r| POINTS.get(r as usize)) {
                self.points[pilot] += points;
            }
        }
        self.positions = crate::championship::positions(&self.points, player, self.positions);
        self.ending = Some(self.season.qualified(&self.points, player));
        // UpdateRaceHud owns the earned flags too. Only the session changes;
        // the player's explicit SAVE remains the sole card writer.
        match self.ending {
            Some(crate::championship::Advance::VenomComplete { .. }) => {
                let mut p = crate::progress::get();
                if !p.rapier {
                    p.rapier = true;
                    crate::progress::earned(p);
                }
            }
            Some(crate::championship::Advance::RapierComplete) => {
                let mut p = crate::progress::get();
                if !p.firestar {
                    p.firestar = true;
                    crate::progress::earned(p);
                }
            }
            _ => {}
        }
    }
}

/// What the pages decided.
pub enum Done {
    /// The championship goes on (or a single race returns to the menus).
    Next,
    Restart,
    /// The failed finish already consumed its life.
    Retry,
    Quit,
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum Step {
    Results,
    RacePoints,
    Table,
    /// QUALIFY (false) or QUIT (true) chosen.
    Qualify(bool),
    GameOver,
    Venom(bool),
    /// YES (false) or NO (true) chosen.
    Restart(bool),
    /// HALL OF FAME: the name for a time that placed.
    Hall,
}

/// A time that places in its table, to be named.
#[derive(Copy, Clone)]
pub struct Hall {
    pub class: usize,
    pub circuit: usize,
    pub mode: usize,
    pub time: u32,
}

pub struct Post {
    step: Step,
    /// Pilots by finishing position, and each one's points this race.
    order: [u8; 8],
    player: u8,
    race_positions: [u8; 8],
    hall: Option<(Hall, crate::scores::Entry)>,
}

/// The original flashes the player's line every frame; at 60 frames a
/// second that is every other frame.
#[optimize(size)]
fn flash() -> bool {
    interrupts::vblank_count() / 2 % 2 == 0
}

/// The chosen word of a question: the original shows it in orange.
#[optimize(size)]
fn word(hud: &Hud, frame: &mut Frame, x: i16, text: &[u8], chosen: bool) {
    hud.ink_text(frame, x + X, 120 + Y, text, Size::S16, if chosen { Ink::Red } else { Ink::White });
}

impl Post {
    #[optimize(size)]
    pub fn new(order: [u8; 8], player: u8, hall: Option<Hall>) -> Self {
        let mut positions = [0; 8];
        for (rank, &pilot) in order.iter().enumerate() { positions[pilot as usize] = rank as u8 + 1; }
        Self { step: Step::Results, order, player, race_positions: positions, hall: hall.map(|h| (h, crate::scores::Entry::new(h.time))) }
    }

    /// Production single-player finish uses the captured CalcPosition ranks.
    pub fn with_positions(mut self, positions: [u8; 8]) -> Self {
        self.race_positions = positions;
        self
    }

    /// The player's finishing position, 1 to 8.
    pub fn position(&self) -> usize {
        self.race_positions[self.player as usize] as usize
    }

    /// One frame's input. Championship points/lives/flags were recorded
    /// by the production finish transition before page input.
    #[optimize(size)]
    pub fn step(&mut self, pad: &Pad, c: Option<&mut Championship>) -> Option<Done> {
        if self.step == Step::Hall {
            let Some((h, entry)) = &mut self.hall else { return Some(Done::Next) };
            let (named, done) = entry.step(pad);
            if let Some((name, time)) = named {
                entry.row = Some(crate::progress::insert(h.class, h.circuit, h.mode, name, time, self.player).unwrap_or(crate::progress::ENTRIES - 1));
            }
            if done {
                self.hall = None;
                // A championship goes on; a single race asks to restart.
                if let Some(c) = c {
                    if c.ending == Some(crate::championship::Advance::Lost) {
                        self.step = Step::GameOver;
                    } else {
                        return Some(Done::Next);
                    }
                    return None;
                }
                self.step = Step::Restart(false);
            }
            return None;
        }
        let cross = pad.pressed(button::CROSS);
        let side = pad.pressed(button::LEFT) || pad.pressed(button::RIGHT);
        if side && matches!(self.step, Step::Qualify(_) | Step::Restart(_)) {
            crate::audio::play(sfx::MENU_MOVE);
            self.step = match self.step {
                Step::Qualify(q) => Step::Qualify(!q),
                Step::Restart(r) => Step::Restart(!r),
                s => s,
            };
        }
        if !cross {
            return None;
        }
        crate::audio::play(sfx::MENU_SELECT);
        let qualified = self.position() <= QUALIFY;
        match (self.step, c) {
            (Step::Results, None) => self.step = if self.hall.is_some() { Step::Hall } else { Step::Restart(false) },
            (Step::Results, Some(c)) if qualified => {
                let _ = c;
                self.step = Step::RacePoints;
            }
            // UpdateRaceHud already consumed the failed finish's life.
            (Step::Results, Some(c)) => self.step = if c.lives == 0 { Step::GameOver } else { Step::Qualify(false) },
            (Step::RacePoints, _) => self.step = Step::Table,
            (Step::Table, Some(c)) => {
                self.step = match c.ending {
                    Some(crate::championship::Advance::VenomComplete { full }) => Step::Venom(full),
                    Some(crate::championship::Advance::Lost) if self.hall.is_none() => Step::GameOver,
                    _ if self.hall.is_some() => Step::Hall,
                    _ => return Some(Done::Next),
                };
            }
            (Step::Table, _) => return Some(Done::Next),
            (Step::Venom(_), _) if self.hall.is_some() => self.step = Step::Hall,
            (Step::Venom(_), _) => return Some(Done::Next),
            (Step::Qualify(quit), _) => return Some(if quit { Done::Quit } else { Done::Retry }),
            (Step::GameOver, _) => return Some(Done::Quit),
            (Step::Restart(no), _) => return Some(if no { Done::Next } else { Done::Restart }),
            (Step::Hall, _) => {}
        }
        None
    }

    /// Draws the page. Call before the rest of the HUD (its slot draws in
    /// reverse), so the dimming covers the race but not this.
    #[optimize(size)]
    pub fn draw(&self, frame: &mut Frame, hud: &Hud, common: &Common, results: &Results, c: Option<&Championship>) {
        match self.step {
            Step::Results => return results.draw(frame, hud, common),
            Step::RacePoints | Step::Table => {
                let table = self.step == Step::Table;
                hud.ink_centered(frame, 40 + Y, if table { b"CHAMPIONSHIP TABLE" } else { b"RACE POINTS" }, Size::S8, Ink::Red);
                hud.ink_text(frame, 85 + X, 65 + Y, b"PILOT NAME", Size::S8, Ink::Red);
                hud.ink_text(frame, 240 + X, 65 + Y, b"POINTS", Size::S8, Ink::Red);
                // Race rows use finish order; championship rows use native
                // retained positions, including PAL's fixed-pointer tie rule.
                let points = c.map_or([0; 8], |c| c.points);
                let rank_of = [0, 1, 2, 3, 4, 5, 6, 7];
                let rows = if table { [0, 1, 2, 3, 4, 5, 6, 7] } else { rank_of.map(|i| self.order[i]) };
                for (rank, &pilot) in rows.iter().enumerate() {
                    let position = if table { c.map_or(rank as u8 + 1, |c| c.positions[pilot as usize]) } else { self.race_positions[pilot as usize] };
                    let y = 80 + Y + 15 * position as i16;
                    let ink = if pilot == self.player && flash() { Ink::Red } else { Ink::White };
                    let n = if table { points[pilot as usize] } else { self.race_positions[pilot as usize].checked_sub(1).and_then(|r| POINTS.get(r as usize)).copied().unwrap_or(0) };
                    let mut buf = [0u8; 10];
                    hud.ink_text(frame, 35 + X, y, PILOTS[pilot as usize], Size::S8, ink);
                    hud.ink_text(frame, 255 + X, y, hud::digits(&mut buf, n), Size::S8, ink);
                }
            }
            Step::Qualify(quit) => {
                hud.ink_centered(frame, 95 + Y, b"CONTINUE QUALIFYING OR QUIT", Size::S8, Ink::White);
                word(hud, frame, 45, b"QUALIFY", !quit);
                word(hud, frame, 215, b"QUIT", quit);
            }
            Step::Hall => {
                if let Some((h, entry)) = &self.hall {
                    entry.draw(hud, frame, common, &crate::progress::table(h.class, h.circuit, h.mode));
                }
            }
            Step::Venom(full) => {
                for &(y, line) in crate::championship::venom_lines(full) {
                    let ink = if full && y == 45 { Ink::Red } else { Ink::White };
                    hud.ink_centered(frame, y, line, Size::S8, ink);
                }
            }
            Step::GameOver => hud.ink_centered(frame, 112 + Y, b"GAME OVER", Size::S16, Ink::Red),
            Step::Restart(no) => {
                hud.ink_centered(frame, 95 + Y, b"RESTART RACE", Size::S16, Ink::White);
                word(hud, frame, 68, b"YES", !no);
                word(hud, frame, 215, b"NO", no);
            }
        }
        results::dim(frame);
    }
}

#[cfg(test)]
mod championship_page_tests {
    use super::*;
    fn select() -> Pad {
        let mut p = Pad::new();
        p.frame = psx_pad::PadFrame::new(button::CROSS, 0);
        p
    }
    #[test]
    fn finish_owns_points_and_failed_life_before_results_input() {
        let _guard = crate::progress::TEST_LOCK.lock().unwrap();
        let mut c = Championship::new(0, false, 3);
        c.finish([1,2,3,4,5,6,7,8], 0);
        assert_eq!(c.points, POINTS);
        assert_eq!(c.season.circuit, 1);
        let mut p = Post::new([0,1,2,3,4,5,6,7], 0, None);
        p.step(&select(), Some(&mut c));
        assert_eq!(c.points, POINTS);
        let before = c.points;
        c.finish([4,1,2,3,5,6,7,8], 0);
        assert_eq!((c.lives, c.season.circuit), (2,1));
        assert_eq!(c.points, before);
        let mut p = Post::new([1,2,3,0,4,5,6,7], 0, None);
        p.step(&select(), Some(&mut c));
        assert!(matches!(p.step, Step::Qualify(false)));
        assert!(matches!(p.step(&select(), Some(&mut c)), Some(Done::Retry)));
        assert_eq!(c.lives, 2);
    }
    #[test]
    fn final_venom_page_precedes_pending_hall_without_changing_record_identity() {
        let _guard = crate::progress::TEST_LOCK.lock().unwrap();
        let mut c = Championship::new(0, false, 3);
        c.season.circuit = 5;
        c.points = [45,20,20,20,20,20,20,20];
        let mut session = crate::progress::get(); session.rapier = false; crate::progress::set(session);
        c.finish([1,2,3,4,5,6,7,8], 0);
        assert!(crate::progress::get().rapier);
        let mut p = Post::new([0,1,2,3,4,5,6,7], 0, Some(Hall {class:0,circuit:5,mode:0,time:100}));
        for _ in 0..3 { p.step(&select(), Some(&mut c)); }
        assert!(matches!(p.step, Step::Venom(false)));
        p.step(&select(), Some(&mut c));
        assert!(matches!(p.step, Step::Hall));
        let (h,_) = p.hall.unwrap();
        assert_eq!((h.class,h.circuit), (0,5));
        assert_eq!((c.season.class,c.season.circuit), (1,0));
    }
    #[test]
    fn final_losing_standings_show_game_over_only_after_hall() {
        let _guard = crate::progress::TEST_LOCK.lock().unwrap();
        let mut c = Championship::new(0, false, 3);
        c.season.circuit = 5;
        c.points = [0,100,0,0,0,0,0,0];
        c.finish([1,2,3,4,5,6,7,8],0);
        assert_eq!(c.ending, Some(crate::championship::Advance::Lost));
        let mut p = Post::new([0,1,2,3,4,5,6,7],0,Some(Hall{class:0,circuit:5,mode:0,time:100}));
        for _ in 0..3 {p.step(&select(),Some(&mut c));}
        assert!(matches!(p.step,Step::Hall));
        // A completed entry, without altering the session record singleton.
        p.hall.as_mut().unwrap().1.row=Some(0);
        for _ in 0..4 {p.step(&select(),Some(&mut c));}
        assert!(matches!(p.step,Step::GameOver));
        assert!(matches!(p.step(&select(),Some(&mut c)),Some(Done::Quit)));
        assert_eq!(c.season.class,0);
    }
    #[test]
    fn final_failed_qualification_consumes_last_life_before_game_over() {
        let _guard = crate::progress::TEST_LOCK.lock().unwrap();
        let mut c=Championship::new(0,false,1);
        c.finish([4,1,2,3,5,6,7,8],0);
        let mut p=Post::new([1,2,3,0,4,5,6,7],0,None);
        p.step(&select(),Some(&mut c));
        assert!(matches!(p.step,Step::GameOver));
        assert_eq!((c.lives,c.points,c.season.circuit),(0,[0;8],0));
    }
    #[test]
    fn actual_non_permutation_native_ranks_award_points_without_renumbering() {
        let _guard = crate::progress::TEST_LOCK.lock().unwrap();
        let mut c = Championship::new(0,false,3);
        c.finish([1,1,3,4,5,6,7,8],0);
        assert_eq!(c.points,[9,9,5,3,2,1,0,0]);
        let p=Post::new([0,1,2,3,4,5,6,7],1,None).with_positions([1,1,3,4,5,6,7,8]);
        assert_eq!(p.position(),1);
    }
    #[test]
    fn final_rapier_finish_owns_bonus_flag_without_inventing_an_extro_page() {
        let _guard = crate::progress::TEST_LOCK.lock().unwrap();
        let mut session=crate::progress::get();session.firestar=false;crate::progress::set(session);
        let mut c=Championship::new(1,false,3);
        c.season.circuit=5;c.points=[45,20,20,20,20,20,20,20];
        c.finish([1,2,3,4,5,6,7,8],0);
        assert_eq!(c.ending,Some(crate::championship::Advance::RapierComplete));
        assert!(crate::progress::get().firestar);
        let mut p=Post::new([0,1,2,3,4,5,6,7],0,None);
        p.step(&select(),Some(&mut c));p.step(&select(),Some(&mut c));
        assert!(matches!(p.step(&select(),Some(&mut c)),Some(Done::Next)));
    }
    #[test]
    fn retail_fixed_pointer_multiple_ties_keep_stale_pilot_positions() {
        let _guard = crate::progress::TEST_LOCK.lock().unwrap();
        assert_eq!(crate::championship::positions(&[9;8],0,[1,2,3,4,5,6,7,8]), [8,2,3,4,5,6,7,1]);
        assert_eq!(crate::championship::positions(&[9,9,0,0,0,0,0,0],0,[1,2,3,4,5,6,7,8])[0],2);
    }
}
