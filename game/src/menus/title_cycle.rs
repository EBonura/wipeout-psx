/// Original MAIN.C firstTime state: demos shorten later title waits;
/// selecting interactive play restores the initial wait.
pub struct TitleCycle {
    first: bool,
}

impl TitleCycle {
    pub const fn new() -> Self {
        Self { first: true }
    }

    pub fn timeout(&self) -> u32 {
        if self.first {
            crate::rate::TITLE_INITIAL
        } else {
            crate::rate::TITLE_REPEAT
        }
    }

    pub fn demo_started(&mut self) {
        self.first = false;
    }

    pub fn interactive_started(&mut self) {
        self.first = true;
    }
}

/// One title visit. Native expiry owns the decision before a fresh START.
/// Both retail executables suppress input for the first ten title loops
/// (SCES_000.10 80019888, SCUS_943.01 80019890).
pub struct TitleWait {
    start: u32,
    timeout: u32,
    loops: u32,
}

impl TitleWait {
    pub fn new(start: u32, timeout: u32) -> Self {
        Self { start, timeout, loops: 0 }
    }

    /// `false` starts a demo; `true` enters the interactive menus.
    pub fn step(&mut self, now: u32, start_pressed: bool) -> Option<bool> {
        self.loops = self.loops.saturating_add(1);
        if now.wrapping_sub(self.start) >= self.timeout {
            Some(false)
        } else if self.loops > crate::rate::TITLE_INPUT_SUPPRESSED_LOOPS && start_pressed {
            Some(true)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{TitleCycle, TitleWait};

    #[test]
    fn title_expiry_input_gate_and_cycle_ownership() {
        let mut cycle = TitleCycle::new();
        let initial = cycle.timeout();
        let mut wait = TitleWait::new(u32::MAX - 5, initial);
        for step in 1..=crate::rate::TITLE_INPUT_SUPPRESSED_LOOPS {
            assert_eq!(wait.step((u32::MAX - 5).wrapping_add(step), true), None);
        }
        assert_eq!(wait.step((u32::MAX - 5).wrapping_add(crate::rate::TITLE_INPUT_SUPPRESSED_LOOPS + 1), true), Some(true));
        cycle.interactive_started();
        assert_eq!(cycle.timeout(), initial);
        let mut wait = TitleWait::new(100, initial);
        assert_eq!(wait.step(100 + initial, true), Some(false));
        cycle.demo_started();
        assert_eq!(cycle.timeout(), crate::rate::TITLE_REPEAT);
        let mut repeat = TitleWait::new(1000, cycle.timeout());
        assert_eq!(repeat.step(1000 + crate::rate::TITLE_REPEAT - 1, false), None);
        assert_eq!(repeat.step(1000 + crate::rate::TITLE_REPEAT, true), Some(false));
        cycle.demo_started();
        assert_eq!(cycle.timeout(), crate::rate::TITLE_REPEAT);
        cycle.interactive_started();
        assert_eq!(cycle.timeout(), initial);
    }

    #[test]
    fn only_starting_a_demo_shortens_the_title_wait() {
        let mut cycle = TitleCycle::new();
        assert_eq!(cycle.timeout(), 30 * crate::rate::FR60 as u32);
        cycle.interactive_started();
        assert_eq!(cycle.timeout(), 30 * crate::rate::FR60 as u32);
        cycle.demo_started();
        assert_eq!(cycle.timeout(), 5 * crate::rate::FR60 as u32);
        cycle.demo_started();
        assert_eq!(cycle.timeout(), 5 * crate::rate::FR60 as u32);
    }

    #[test]
    fn selecting_interactive_play_restores_the_first_wait() {
        let mut cycle = TitleCycle::new();
        cycle.demo_started();
        assert_eq!(cycle.timeout(), 5 * crate::rate::FR60 as u32);
        cycle.interactive_started();
        assert_eq!(cycle.timeout(), 30 * crate::rate::FR60 as u32);
    }
}
