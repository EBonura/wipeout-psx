//! Native contact dispatch: time trials have none, head-to-head has one
//! ordered owner/serial pair, other local races visit the whole fleet.

use crate::ship::SHIPS;

#[derive(Copy, Clone)]
pub enum Mode {
    None,
    Fleet,
    HeadToHead { owner: usize, serial: usize },
}

pub struct Pairs {
    mode: Mode,
    a: usize,
    b: usize,
}

pub fn pairs(mode: Mode) -> Pairs {
    Pairs { mode, a: 0, b: 1 }
}

impl Iterator for Pairs {
    type Item = (usize, usize);

    fn next(&mut self) -> Option<Self::Item> {
        match self.mode {
            Mode::None => None,
            Mode::HeadToHead { owner, serial } => {
                self.mode = Mode::None;
                assert!(owner < SHIPS && serial < SHIPS && owner != serial);
                Some((owner, serial))
            }
            Mode::Fleet if self.a < SHIPS - 1 => {
                let pair = (self.a, self.b);
                self.b += 1;
                if self.b == SHIPS {
                    self.a += 1;
                    self.b = self.a + 1;
                }
                Some(pair)
            }
            Mode::Fleet => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fleet_keeps_native_face_then_hero_nested_order() {
        let actual: Vec<_> = pairs(Mode::Fleet).collect();
        assert_eq!(actual.len(), 28);
        assert_eq!(
            &actual[..7],
            &[(0, 1), (0, 2), (0, 3), (0, 4), (0, 5), (0, 6), (0, 7)]
        );
        assert_eq!(
            &actual[7..13],
            &[(1, 2), (1, 3), (1, 4), (1, 5), (1, 6), (1, 7)]
        );
        assert_eq!(actual.last(), Some(&(6, 7)));
    }

    #[test]
    fn time_trial_has_no_contact_calls_and_head_uses_actual_identity_order() {
        assert_eq!(pairs(Mode::None).count(), 0);
        for owner in 0..SHIPS {
            for serial in 0..SHIPS {
                if owner != serial {
                    assert_eq!(
                        pairs(Mode::HeadToHead { owner, serial }).collect::<Vec<_>>(),
                        [(owner, serial)]
                    );
                }
            }
        }
    }
}
