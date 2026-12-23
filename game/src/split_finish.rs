//! Local split-screen adaptation of disabled serial RACECTRL.C 1720..1766.
//! Wait for both humans, then use frozen race position; no transport claim.

use crate::ship::{flags, Ship};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Racing,
    Waiting,
    Winner,
    Loser,
}

pub fn outcome(ships: &[Ship], own: usize, other: usize) -> Outcome {
    if ships[own].flags & flags::RACING != 0 {
        Outcome::Racing
    } else if ships[other].flags & flags::RACING != 0 {
        Outcome::Waiting
    } else if ships[own].position_rank > ships[other].position_rank {
        Outcome::Loser
    } else {
        Outcome::Winner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversed_nonzero_humans_use_finish_position_not_pilot_or_clock() {
        let mut ships = core::array::from_fn::<_, 8, _>(|i| Ship::new(i as u8, true));
        ships[7].position_rank = 3;
        ships[6].position_rank = 5;
        ships[0].position_rank = 1;
        ships[7].flags &= !flags::RACING;
        ships[6].flags &= !flags::RACING;
        assert_eq!(outcome(&ships, 7, 6), Outcome::Winner);
        assert_eq!(outcome(&ships, 6, 7), Outcome::Loser);
        ships[6].position_rank = 2;
        assert_eq!(outcome(&ships, 7, 6), Outcome::Loser);
        assert_eq!(outcome(&ships, 6, 7), Outcome::Winner);
    }

    #[test]
    fn unfinished_opponent_waits_even_when_own_position_leads() {
        let mut ships = [Ship::new(0, true); 8];
        ships[7].flags |= flags::RACING;
        ships[6].flags |= flags::RACING;
        ships[7].position_rank = 1;
        ships[6].position_rank = 8;
        assert_eq!(outcome(&ships, 7, 6), Outcome::Racing);
        ships[7].flags &= !flags::RACING;
        assert_eq!(outcome(&ships, 7, 6), Outcome::Waiting);
        assert_eq!(outcome(&ships, 6, 7), Outcome::Racing);
        ships[6].flags &= !flags::RACING;
        assert_eq!(outcome(&ships, 7, 6), Outcome::Winner);
    }

    #[test]
    fn native_position_equality_takes_the_non_losing_branch() {
        let mut ships = [Ship::new(0, true); 8];
        for ship in &mut ships {
            ship.flags &= !flags::RACING;
            ship.position_rank = 2;
        }
        assert_eq!(outcome(&ships, 7, 6), Outcome::Winner);
        assert_eq!(outcome(&ships, 6, 7), Outcome::Winner);
    }
}
