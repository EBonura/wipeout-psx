//! Completed-lap records for the local two-player adaptation.
//!
//! PAL CheckLapRecord (80057724..800577cc) shares one race-mode table
//! between both players and transfers the new-record flag when the other
//! player beats it. Ties leave both the record and its owner unchanged.

use crate::{progress, race::Race};

pub struct Records {
    checked: [usize; 2],
    owner: Option<usize>,
}

impl Records {
    pub const fn new() -> Self {
        Self {
            checked: [0; 2],
            owner: None,
        }
    }

    /// After the complete race callback, before either HUD/results page.
    /// Local seat order corresponds to native ownShip then serialShip.
    pub fn step(&mut self, race: &Race, class: usize, circuit: usize) {
        let Some(second) = race.second.as_ref() else {
            return;
        };
        let times = [&race.lap_times, &second.lap_times];
        let pilots = [race.ships[race.player].pilot, race.ships[second.ship].pilot];
        for seat in 0..2 {
            while self.checked[seat] < times[seat].len() {
                let lap = times[seat][self.checked[seat]];
                if lap <= 0 {
                    break;
                }
                if progress::lap(class, circuit, progress::RACE, lap as u32, pilots[seat]) {
                    self.owner = Some(seat);
                }
                self.checked[seat] += 1;
            }
        }
    }

    pub fn is_new(&self, seat: usize) -> bool {
        self.owner == Some(seat)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_split_laps_transfer_record_ownership_without_rechecking_ties() {
        let _world = crate::world::TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _progress = progress::TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let world = crate::world::World::new::<false>(&track);
        let circuit = crate::ship::Circuit {
            start_line: track.header.start_line,
            behind_speed: 0,
            spread_base: 0,
            spread_factor: 0,
        };
        let mut storage = core::mem::MaybeUninit::uninit();
        let race = Race::init_split(&mut storage, &world, 6, 7, 0, circuit, 1, &[[[0; 3]; 4]; 8]);
        let saved = progress::get();
        let mut p = saved;
        p.records[0][0][progress::RACE].lap = 600;
        p.records[0][0][progress::RACE].lap_pilot = 2;
        progress::set(p);
        let runtime = |time| if crate::rate::PAL { time * 5 / 6 } else { time };
        let mut records = Records::new();
        race.lap_times[0] = runtime(540);
        records.step(race, 0, 0);
        assert!(records.is_new(0));
        assert_eq!(progress::table(0, 0, progress::RACE).lap_pilot, 6);
        race.second.as_mut().unwrap().lap_times[0] = runtime(480);
        records.step(race, 0, 0);
        assert!(!records.is_new(0));
        assert!(records.is_new(1));
        assert_eq!(progress::table(0, 0, progress::RACE).lap, 480);
        assert_eq!(progress::table(0, 0, progress::RACE).lap_pilot, 7);
        race.lap_times[1] = runtime(480);
        records.step(race, 0, 0);
        assert!(records.is_new(1), "a tie never transfers ownership");
        // Seat identity is independent of pilot identity: both may share art/team.
        race.ships[race.player].pilot = 7;
        race.lap_times[2] = runtime(420);
        records.step(race, 0, 0);
        assert!(records.is_new(0));
        assert_eq!(progress::table(0, 0, progress::RACE).lap_pilot, 7);
        records.step(race, 0, 0);
        assert!(
            records.is_new(0),
            "old completed laps must not steal it back"
        );
        // Fresh race cursors and ownership; an in-progress lap is not checked.
        let mut next = Records::new();
        assert!(!next.is_new(0) && !next.is_new(1));
        race.lap_times = [0; 3];
        race.second.as_mut().unwrap().lap_times = [0; 3];
        race.ships[race.player].lap_time = runtime(60);
        let partial = progress::get();
        next.step(race, 0, 0);
        assert_eq!(progress::get(), partial);
        race.lap_times[0] = runtime(360);
        race.second.as_mut().unwrap().lap_times[0] = runtime(360);
        next.step(race, 0, 0);
        assert!(
            next.is_new(0),
            "same-callback ties retain first-seat ownership"
        );
        assert!(!next.is_new(1));
        let changed = progress::get();
        let mut expected = saved;
        expected.records[0][0][progress::RACE].lap = 360;
        expected.records[0][0][progress::RACE].lap_pilot = 7;
        assert_eq!(
            changed, expected,
            "only the selected race-mode lap record changes"
        );
        progress::set(saved);
    }
}
