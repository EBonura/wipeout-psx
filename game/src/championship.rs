/// PAL UpdateRaceHud's fixed own-rank pointer is intentional: several
/// equal scores can duplicate the own ID and leave other positions stale.
/// DisplayChampTable consumes these positions directly.
pub fn positions(points: &[u32; 8], player: u8, prior: [u8; 8]) -> [u8; 8] {
    let mut rows = [0u8, 1, 2, 3, 4, 5, 6, 7];
    for _ in 0..8 {
        for i in 0..7 {
            if points[rows[i] as usize] < points[rows[i + 1] as usize] { rows.swap(i, i + 1); }
        }
    }
    let own_rank = rows.iter().position(|&p| p == player).unwrap_or(7);
    for i in 0..8 {
        if own_rank < i && points[rows[own_rank] as usize] == points[rows[i] as usize] {
            rows[own_rank] = rows[i];
            rows[i] = player;
        }
    }
    let mut result = prior;
    for (rank, pilot) in rows.into_iter().enumerate() { result[pilot as usize] = rank as u8 + 1; }
    result
}

/// The PAL championship ranks the player's ship after every opponent tied
/// on points. Only an outright lead earns the next class or bonus circuit.
pub fn has_strict_points_lead(points: &[u32; 8], player: u8) -> bool {
    let Some(&own_points) = points.get(player as usize) else {
        return false;
    };
    points
        .iter()
        .enumerate()
        .all(|(pilot, &score)| pilot == player as usize || own_points > score)
}

/// One season's circuit progression. The bonus allocation is fixed when the
/// season starts; earning Firestar changes the next season, never this one.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Season {
    pub class: usize,
    pub circuit: usize,
    pub bonus: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Advance {
    Race,
    /// The native Venom completion page differs once Firestar is available.
    VenomComplete { full: bool },
    /// The native Rapier ending uses its extro, which is not implemented here.
    RapierComplete,
    Lost,
}

impl Season {
    pub fn new(class: usize, bonus: bool) -> Self {
        Self { class, circuit: 0, bonus }
    }

    /// Called once by the production finish transition for a top-three finish. Failed
    /// qualification and pause restarts retain the circuit and cost a life.
    pub fn qualified(&mut self, points: &[u32; 8], player: u8) -> Advance {
        let last = if self.bonus { 6 } else { 5 };
        if self.circuit < last {
            self.circuit += 1;
            return Advance::Race;
        }
        if !has_strict_points_lead(points, player) {
            return Advance::Lost;
        }
        if self.class == 0 {
            // UpdateRaceHud changes class and advances to the first Rapier
            // track before returning to menus, even if Rapier was open.
            self.class = 1;
            self.circuit = 0;
            Advance::VenomComplete { full: self.bonus }
        } else {
            Advance::RapierComplete
        }
    }

    /// Both failing to qualify and restarting from pause use the same life.
    pub fn retry(&self, lives: &mut u32) -> bool {
        *lives = lives.saturating_sub(1);
        *lives != 0
    }
}

/// Native completion page contents shared with the actual frontend drawing.
/// No replacement text is supplied for the missing Rapier extro.
// Existing port HUD text anchors add five lines to the retail positions;
// the PAL regular page save reminder is y180/192, hence185/197 below.
pub fn venom_lines(full: bool) -> &'static [(i16, &'static [u8])] {
    if full {
        &[(45, b"AMAZING"), (70, b"YOU HAVE COMPLETED THE FULL"),
          (82, b"VENOM CLASS CHAMPIONSHIP"), (94, b"WELL DONE"),
          (119, b"YOU ARE A GREAT PILOT"), (131, b"NOW TAKE ON THE FULL"),
          (143, b"RAPIER CLASS CHAMPIONSHIP"), (167, b"KEEP GOING")]
    } else {
        &[(45, b"WELL DONE"), (70, b"VENOM CLASS"),
          (82, b"COMPETENCE ACHIEVED"), (94, b"YOU HAVE NOW QUALIFIED"),
          (106, b"FOR THE ULTRA FAST"), (130, b"RAPIER CLASS"),
          (185, b"WE RECOMMEND YOU"), (197, b"SAVE YOUR CURRENT GAME")]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_seasons_advance_once_and_preserve_bonus_boundary() {
        for bonus in [false, true] {
            for class in [0, 1] {
                let mut season = Season::new(class, bonus);
                let points = [54, 53, 20, 10, 0, 0, 0, 0];
                let last = if bonus { 6 } else { 5 };
                for circuit in 0..last {
                    assert_eq!(season.circuit, circuit);
                    assert_eq!(season.qualified(&points, 0), Advance::Race);
                }
                assert_eq!(season.circuit, last);
                let end = season.qualified(&points, 0);
                if class == 0 {
                    assert_eq!(end, Advance::VenomComplete { full: bonus });
                    assert_eq!((season.class, season.circuit), (1, 0));
                } else {
                    assert_eq!(end, Advance::RapierComplete);
                    assert_eq!((season.class, season.circuit), (1, last));
                }
                assert_eq!(season.bonus, bonus);
            }
        }
    }

    #[test]
    fn tied_or_losing_final_standings_end_without_promoting_class() {
        for bonus in [false, true] {
            for class in [0, 1] {
                let mut season = Season::new(class, bonus);
                season.circuit = if bonus { 6 } else { 5 };
                for points in [[54, 54, 0, 0, 0, 0, 0, 0], [53, 54, 0, 0, 0, 0, 0, 0]] {
                    let before = season;
                    assert_eq!(season.qualified(&points, 0), Advance::Lost);
                    assert_eq!(season, before);
                }
            }
        }
    }

    #[test]
    fn retries_keep_circuit_and_completion_pages_follow_earned_bonus() {
        let mut season = Season::new(0, true);
        season.circuit = 4;
        let before = season;
        let mut lives = 3;
        assert!(season.retry(&mut lives));
        assert!(season.retry(&mut lives));
        assert!(!season.retry(&mut lives));
        assert!(!season.retry(&mut lives));
        assert_eq!(lives, 0);
        assert_eq!(season, before);
        assert!(venom_lines(false).iter().any(|&(_, text)| text == b"SAVE YOUR CURRENT GAME"));
        assert!(!venom_lines(true).iter().any(|&(_, text)| text == b"YOU HAVE NOW QUALIFIED"));
        assert!(venom_lines(true).iter().any(|&(_, text)| text == b"VENOM CLASS CHAMPIONSHIP"));
    }

    #[test]
    fn tied_points_never_earn_an_unlock_for_any_player() {
        for player in 0..8 {
            assert!(!has_strict_points_lead(&[9; 8], player));
            let mut points = [0; 8];
            points[player as usize] = 54;
            points[(player as usize + 1) % 8] = 54;
            assert!(!has_strict_points_lead(&points, player));
        }
        // The former lower-pilot-ID rule incorrectly awarded this tie.
        assert!(!has_strict_points_lead(&[54, 54, 40, 30, 20, 10, 0, 0], 0));
    }

    #[test]
    fn outright_lead_earns_an_unlock_for_each_player() {
        for player in 0..8 {
            let mut points = [53; 8];
            points[player as usize] = 54;
            assert!(has_strict_points_lead(&points, player));
            points[(player as usize + 1) % 8] = 55;
            assert!(!has_strict_points_lead(&points, player));
        }
        assert!(!has_strict_points_lead(&[0; 8], 0));
        assert!(!has_strict_points_lead(&[0; 8], 8));
    }

    #[test]
    fn winner_matches_pal_player_last_tie_position() {
        for mask in 0..256 {
            let points = core::array::from_fn(|pilot| if mask & (1 << pilot) == 0 { 0 } else { 9 });
            for player in 0..8 {
                let position = 1
                    + (0..8)
                        .filter(|&pilot| pilot != player && points[pilot] >= points[player])
                        .count();
                assert_eq!(has_strict_points_lead(&points, player as u8), position == 1);
            }
        }
    }
}
