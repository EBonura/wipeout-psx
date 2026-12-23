//! PAL Racectrl: new button edges and lifetime belong to completed callbacks.
#[derive(Copy, Clone)]
pub struct Owner {
    remaining: u32,
    active: bool,
    interrupted: bool,
    finished: bool,
}
impl Owner {
    pub const OFF: Self = Self { remaining: 0, active: false, interrupted: false, finished: false };
    pub const fn new(credits: bool) -> Self {
        Self { remaining: if credits { 0 } else { crate::rate::DEMO_STEPS }, active: true, interrupted: false, finished: false }
    }
    /// Preserve a video-frame edge until the native callback checks it.
    pub fn observe(&mut self, new_press: bool) { self.interrupted |= new_press; }
    pub fn step(&mut self) {
        if !self.active || self.finished { return; }
        if self.remaining != 0 {
            self.remaining -= 1;
            self.finished = self.remaining == 0;
        }
        self.finished |= self.interrupted;
    }
    pub fn finished(&self) -> bool { self.finished }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lifetime_counts_callbacks_and_latches_only_new_presses() {
        let mut owner = Owner::new(false);
        for _ in 0..10_000 { assert!(!owner.finished()); owner.observe(false); }
        for _ in 1..crate::rate::DEMO_STEPS { owner.step(); assert!(!owner.finished()); }
        owner.step(); assert!(owner.finished());
        let mut credits = Owner::new(true);
        for _ in 0..crate::rate::CREDITS_STEPS + 1 { credits.step(); assert!(!credits.finished()); }
        credits.observe(true); assert!(!credits.finished());
        credits.observe(false); credits.step(); assert!(credits.finished());
        let mut off = Owner::OFF; off.observe(true); off.step(); assert!(!off.finished());
    }

    #[test]
    fn actual_race_pending_halves_own_demo_lifetime_and_exit() {
        use crate::{race::Race,ship::Circuit,world::World};
        let _lock = crate::world::TEST_LOCK.lock().unwrap();
        let data = std::path::PathBuf::from(std::env::var_os("WO_NATIVE_TEST_DATA").unwrap());
        let tb=std::fs::read(data.join("tracks/chunk_2.wot")).unwrap();
        let cb=std::fs::read(data.join("common.woc")).unwrap();
        let track=wo_format::Track::parse(&tb).unwrap();
        let common=wo_format::Common::parse(&cb).unwrap();
        let w=World::new::<false>(&track);let h=track.header;
        let c=Circuit{start_line:h.start_line,behind_speed:h.behind_speed as i32,spread_base:h.spread_base as i32,spread_factor:h.spread_factor as i32};
        let hulls=core::array::from_fn(|m|{let v=common.bank.vertices_of(&common.parts(wo_format::model::COLLISION+m)[0]);core::array::from_fn(|i|[v[i].x as i32,v[i].y as i32,v[i].z as i32])});
        let mut r=Race::new(&w,0,0,c,1595,&hulls,None);
        r.demo=Owner::new(false);
        let input=crate::ship::Input::default();
        r.step_second(&w);assert_eq!(r.demo.remaining,crate::rate::DEMO_STEPS);
        r.step_first(&w,&input);assert_eq!(r.demo.remaining,crate::rate::DEMO_STEPS);
        r.step_second(&w);assert_eq!(r.demo.remaining,crate::rate::DEMO_STEPS-1);
        r.step_second(&w);assert_eq!(r.demo.remaining,crate::rate::DEMO_STEPS-1);
        r.step_first(&w,&input);
        r.step_first(&w,&input);assert_eq!(r.demo.remaining,crate::rate::DEMO_STEPS-2);
        r.demo.observe(true);assert!(!r.demo.finished());
        // A catch-up first half drains the pending native callback, then
        // stops rather than starting an extra callback after its exit.
        r.step_first(&w,&input);assert!(r.demo.finished());
        let elapsed=r.demo.remaining;r.step_second(&w);assert_eq!(r.demo.remaining,elapsed);
    }
}
