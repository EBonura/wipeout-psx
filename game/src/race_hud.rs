//! Progress belongs to UpdateRaceHud, after all ship callbacks return.
//! HUD.C 761..916 keeps the owner's reversible crossedLine separate from
//! each ship's monotonic lapNo, then computes signed DPASectDiff.

use crate::ship::Ship;

/// HUD.C clears RACING for non-owner finishers before the owner's result
/// handoff. Other attributes, including shield state, remain untouched.
pub fn finish_non_owner(ships: &mut [Ship], owner: usize, participants: u8, end_lap: i32) {
    for (i, ship) in ships.iter_mut().enumerate() {
        if i != owner && participants & (1 << i) != 0 && ship.lap as u8 as i32 > end_lap {
            ship.flags &= !crate::ship::flags::RACING;
        }
    }
}

// Europe v1.1 HUD 80036654..80036660 uses lbu/addiu/sb, so lapNo is
// promoted unsigned after a wrapping byte store. The US disc has the same
// instructions at SCUS_943.01 80035588..80035594.
fn advance_lap(lap: i32) -> i32 {
    (lap as u8).wrapping_add(1) as i32
}

pub fn update(
    ships: &mut [Ship],
    owner: usize,
    participants: u8,
    line: i32,
    sections: i32,
    crossed_line: &mut i32,
) {
    for (i, ship) in ships.iter_mut().enumerate() {
        if participants & (1 << i) == 0 {
            continue;
        }
        ship.crossed = false;
        if i == owner && ship.prev_section_num == line + 1 && ship.section_num <= line {
            *crossed_line -= 1;
        }
        if ship.prev_section_num == line && ship.section_num > line && ship.section_num < line + 10
        {
            ship.crossed = true;
            if i == owner {
                if ship.lap == *crossed_line {
                    ship.lap = advance_lap(ship.lap);
                }
                *crossed_line += 1;
            } else {
                ship.lap = advance_lap(ship.lap);
            }
        }
        // Existing display/results APIs count completed laps from zero.
        // Native lapNo starts at zero and becomes one at the initial line.
        ship.max_lap = ship.lap - 1;
    }
    for (i, ship) in ships.iter_mut().enumerate() {
        if participants & (1 << i) == 0 {
            continue;
        }
        let laps = if i == owner { *crossed_line } else { ship.lap };
        let section = ship.section_num - (line + 1);
        let progress = section + if section < 0 { laps } else { laps - 1 } * sections;
        ship.total_section_num = progress as i16 as i32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finish_ownership_preserves_owner_and_non_racing_attributes() {
        use crate::ship::flags;
        let mut ships = [at(20, 21); 5];
        for ship in &mut ships {
            ship.lap = 4;
            ship.flags = flags::RACING | flags::SHIELDED | flags::VISIBLE;
        }
        ships[2].lap = 3;
        ships[4].lap = 255;
        finish_non_owner(&mut ships, 0, 0b10111, 3);
        assert_ne!(
            ships[0].flags & flags::RACING,
            0,
            "owner has a separate result handoff"
        );
        assert_eq!(ships[1].flags, flags::SHIELDED | flags::VISIBLE);
        assert_ne!(
            ships[2].flags & flags::RACING,
            0,
            "last racing lap remains active"
        );
        assert_ne!(
            ships[3].flags & flags::RACING,
            0,
            "inactive split participant is untouched"
        );
        assert_eq!(
            ships[4].flags,
            flags::SHIELDED | flags::VISIBLE,
            "native lap load is unsigned"
        );
        finish_non_owner(&mut ships, 0, 0b10111, 3);
        assert_eq!(
            ships[1].flags,
            flags::SHIELDED | flags::VISIBLE,
            "finish is idempotent"
        );
    }

    fn at(previous: i32, current: i32) -> Ship {
        let mut ship = Ship::new(0, true);
        ship.prev_section_num = previous;
        ship.section_num = current;
        ship.lap_time = 73;
        ship
    }

    #[test]
    fn owner_crossing_reverse_and_repeated_forward_keep_lap_monotonic() {
        let mut ships = [at(20, 21)];
        let mut crossed = 0;
        update(&mut ships, 0, u8::MAX, 20, 100, &mut crossed);
        assert_eq!(
            (
                ships[0].lap,
                ships[0].max_lap,
                crossed,
                ships[0].total_section_num
            ),
            (1, 0, 1, 0)
        );
        ships[0].prev_section_num = 21;
        ships[0].section_num = 20;
        update(&mut ships, 0, u8::MAX, 20, 100, &mut crossed);
        assert_eq!(
            (
                ships[0].lap,
                ships[0].max_lap,
                crossed,
                ships[0].total_section_num
            ),
            (1, 0, 0, -1)
        );
        ships[0].prev_section_num = 20;
        ships[0].section_num = 21;
        update(&mut ships, 0, u8::MAX, 20, 100, &mut crossed);
        assert_eq!(
            (ships[0].lap, crossed, ships[0].total_section_num),
            (1, 1, 0)
        );
        assert!(
            ships[0].crossed,
            "time trial still grants turbo on repeated forward crossing"
        );
        assert_eq!(
            ships[0].lap_time, 73,
            "raw lapTime is not the live HUD clock"
        );
    }

    #[test]
    fn serial_and_rivals_use_lap_no_without_owners_reverse_counter() {
        let mut ships = [at(19, 20), at(20, 22), at(20, 29)];
        let mut crossed = 0;
        update(&mut ships, 0, u8::MAX, 20, 100, &mut crossed);
        assert_eq!(
            ships
                .iter()
                .map(|s| s.total_section_num)
                .collect::<Vec<_>>(),
            [-1, 1, 8]
        );
        assert_eq!((ships[1].lap, ships[2].lap), (1, 1));
        ships[1].prev_section_num = 21;
        ships[1].section_num = 20;
        update(&mut ships, 0, u8::MAX, 20, 100, &mut crossed);
        assert_eq!((ships[1].lap, ships[1].total_section_num), (1, 99));
    }

    #[test]
    fn crossing_window_is_strict_and_progress_uses_native_signed_short() {
        let mut ships = [at(20, 30), at(20, 20), at(20, 21)];
        let mut crossed = 0;
        update(&mut ships, 0, u8::MAX, 20, 100, &mut crossed);
        assert_eq!((ships[0].lap, ships[1].lap, ships[2].lap), (0, 0, 1));
        ships[0].prev_section_num = 30;
        ships[0].lap = 70;
        crossed = 70;
        update(&mut ships, 0, u8::MAX, 20, 593, &mut crossed);
        assert_eq!(ships[0].total_section_num, (9 + 69 * 593) as i16 as i32);
    }

    #[test]
    fn lap_byte_promotes_unsigned_and_wraps_on_store() {
        let mut ships = [at(20, 21), at(20, 21)];
        ships[0].lap = 127;
        ships[1].lap = 255;
        let mut crossed = 127;
        update(&mut ships, 0, u8::MAX, 20, 100, &mut crossed);
        assert_eq!(
            (ships[0].lap, crossed, ships[0].total_section_num),
            (128, 128, 12700)
        );
        assert_eq!((ships[1].lap, ships[1].total_section_num), (0, -100));
    }

    #[test]
    fn head_to_head_leaves_nonparticipant_hud_fields_unchanged() {
        let mut ships = [at(20, 21), at(20, 21), at(20, 21)];
        ships[1].total_section_num = 345;
        let mut crossed = 0;
        update(&mut ships, 0, 0b101, 20, 100, &mut crossed);
        assert_eq!((ships[0].lap, ships[1].lap, ships[2].lap), (1, 0, 1));
        assert_eq!(ships[1].total_section_num, 345);
    }
}
