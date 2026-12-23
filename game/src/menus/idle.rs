/// Menu inactivity measured in VBlanks, independent of rendering rate.
pub struct Idle {
    since: u32,
}

impl Idle {
    pub fn new(now: u32) -> Self {
        Self { since: now }
    }

    pub fn due(&mut self, now: u32, action: bool, timeout: u32) -> bool {
        if now.wrapping_sub(self.since) >= timeout {
            return true;
        }
        if action {
            self.since = now;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::Idle;

    #[test]
    fn action_before_deadline_restarts_full_interval() {
        let mut idle = Idle::new(100);
        assert!(!idle.due(10_899, true, 10_800));
        assert!(!idle.due(21_698, false, 10_800));
        assert!(idle.due(21_699, false, 10_800));
    }

    #[test]
    fn action_on_deadline_does_not_prevent_demo() {
        let mut idle = Idle::new(100);
        assert!(idle.due(10_900, true, 10_800));
    }

    #[test]
    fn vblank_wrap_does_not_trigger_an_early_demo() {
        let mut idle = Idle::new(u32::MAX - 20);
        assert!(!idle.due(10, false, 40));
        assert!(idle.due(19, false, 40));
    }
}
