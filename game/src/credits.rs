//! Native attract roster cooked from the owner's disc: 23 groups on the PAL
//! disc, 20 on the US disc, each scrolled from its own origin and lifetime
//! (see `rate`); no retail text lives here.
use crate::{
    hud::{Hud, Ink, Size},
    render::Frame,
};

const ROSTER: &[u8] = include_bytes!("../../data/credits.bin");
const RECORD: usize = 36;

// The native executable seeds BIOS once at startup; demonstrations share
// the same stream as grid, ship, weapon and effect consumers.
pub fn seed(seed: u32) { crate::fx::native_rng::seed(seed); }
pub fn select() -> bool { selected(crate::fx::native_rng::next()) }

pub const fn selected(random: u32) -> bool {
    random % 5 == 0
}

pub struct Scroll {
    elapsed: u32,
}

impl Scroll {
    pub const fn new() -> Self {
        Self { elapsed: 0 }
    }
    pub fn step(&mut self) {
        self.elapsed = self.elapsed.saturating_add(1);
    }
    pub fn finished(&self, interrupted: bool) -> bool {
        interrupted || self.elapsed >= crate::rate::CREDITS_STEPS
    }
    pub fn draw(&self, frame: &mut Frame, hud: &Hud) {
        draw(frame, hud, self.elapsed);
    }
}

/// ShowCredits subtracts the scroll's origin (`rate::CREDITS_ORIGIN`: 1850 on
/// PAL, 1200 on the US disc) from the remaining simulation-step countdown.
/// The 16/12-pixel spacing and the visible window are shared by regions.
fn y(offset: u16, remaining: i32) -> Option<i16> {
    let place = remaining - crate::rate::CREDITS_ORIGIN + i32::from(offset);
    (-9..264).contains(&place).then_some(place as i16)
}

pub fn draw(frame: &mut Frame, hud: &Hud, elapsed: u32) {
    let remaining = crate::rate::CREDITS_STEPS.saturating_sub(elapsed) as i32;
    for line in ROSTER.chunks_exact(RECORD) {
        let offset = u16::from_le_bytes([line[0], line[1]]);
        if let Some(place) = y(offset, remaining) {
            let ink = if line[2] == 1 { Ink::Red } else { Ink::White };
            hud.ink_centered(frame, place, &line[4..4 + line[3] as usize], Size::S8, ink);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_selection_lifetime_reset_and_interrupt() {
        assert_eq!((0..100).filter(|seed| selected(*seed)).count(), 20);
        assert_eq!((0..=0x7fff).filter(|value| selected(*value)).count(), 6554);
        // Reducing the BIOS result modulo 257 changes the native decision.
        assert!(selected(260));
        assert!(!selected(260 % 257));
        assert!(selected(0));
        assert!(!selected(1));
        let mut scroll = Scroll::new();
        for _ in 0..crate::rate::CREDITS_STEPS - 1 {
            scroll.step();
        }
        assert!(!scroll.finished(false));
        assert!(scroll.finished(true));
        scroll.step();
        assert!(scroll.finished(false));
        let reset = Scroll::new();
        assert!(!reset.finished(false));
        assert_eq!(reset.elapsed, 0);
        assert_eq!(
            crate::rate::CREDITS_STEPS / crate::rate::STEPS_PER_SECOND as u32,
            if crate::rate::PAL { 90 } else { 53 }
        );
    }

    #[test]
    fn native_visibility_edges_and_scroll_direction() {
        const ORIGIN: i32 = crate::rate::CREDITS_ORIGIN;
        assert_eq!(y(0, ORIGIN - 10), None);
        assert_eq!(y(0, ORIGIN - 9), Some(-9));
        assert_eq!(y(0, ORIGIN + 263), Some(263));
        assert_eq!(y(0, ORIGIN + 264), None);
        assert_eq!(y(16, ORIGIN), Some(16));
        assert_eq!(y(16, ORIGIN - 1), Some(15));
    }

    #[test]
    fn complete_native_roster_remains_ordered_and_bounded() {
        assert_eq!(ROSTER.len(), (if crate::rate::PAL { 93 } else { 58 }) * RECORD);
        let mut previous = 0;
        let mut titles = 0;
        for line in ROSTER.chunks_exact(RECORD) {
            let offset = u16::from_le_bytes([line[0], line[1]]);
            assert!(offset >= previous);
            previous = offset;
            assert!(line[3] > 0 && line[3] < 32);
            assert!(line[2] <= 1);
            titles += u32::from(line[2]);
        }
        assert_eq!((titles, previous), if crate::rate::PAL { (23, 1770) } else { (20, 1068) });
    }
}
