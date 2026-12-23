//! Native title/menu demonstration choice ownership. PAL MAIN calls BIOS
//! once for the pilot, then independently for the circuit; RaceCtrl chooses
//! credits after ship/grid construction. Both retail discs draw from the same
//! three circuits (see `rate::DEMO_CIRCUITS`).
use crate::fx::Rng;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub pilot: u8,
    pub circuit: usize,
}

impl Selection {
    pub fn new(rng: &mut Rng) -> Self {
        let pilot = (rng.next() % 8) as u8;
        let circuit = crate::rate::DEMO_CIRCUITS[rng.next() as usize % crate::rate::DEMO_CIRCUITS.len()];
        Self { pilot, circuit }
    }
}

/// Called only after the live race has consumed its grid initialization.
pub fn credits(rng: &mut Rng) -> bool {
    crate::credits::selected(rng.next())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_demo_draws_pilot_then_circuit_then_grid_then_credits() {
        let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let world = crate::world::World::new::<false>(&track);
        let circuit = crate::ship::Circuit { start_line: track.header.start_line, behind_speed: 0, spread_base: 0, spread_factor: 0 };
        let mut rng = Rng::new(1);
        let choice = Selection::new(&mut rng);
        // Independently enumerated BIOS draws1/2:16838 and5758.
        assert_eq!(choice, Selection { pilot: 6, circuit: 2 });
        let mut race = crate::race::Race::with_rng(&world, choice.pilot, 0, circuit, &[[[0; 3]; 4]; 8], None, rng);
        let mut grid = [0; 8];
        for ship in &race.ships { grid[ship.grid_slot as usize] = ship.pilot; }
        // Native rejected-slot draws3..12 are consumed before credits draw13.
        assert_eq!(grid, [6, 0, 2, 1, 3, 5, 4, 7]);
        assert!(!credits(&mut race.rng)); // draw13=9084, remainder4
        assert_eq!(race.rng.next(), 12060); // draw14 remains available
        let next = Selection::new(&mut race.rng);
        assert_eq!(next.pilot, (32225u32 % 8) as u8); // draw15, no demonstration reseed
    }
}
