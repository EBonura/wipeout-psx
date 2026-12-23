//! Run with rustc --edition=2021 --test tools/manual-save-session.rs.
//! This checks session ownership only; the card journey checks persistence.
#![allow(dead_code)]
#[path = "../game/src/rate.rs"]
mod rate;
mod shield {
    pub const DEFAULT: u8 = 0;
}
extern crate self as psx_display;
pub struct Brightness;
impl Brightness { pub const STEP_COUNT: i8 = 5; }
mod controls {
    pub const NAMES: [&[u8]; 9] = [b""; 9];
    pub const MODERN: u8 = 0;
}
#[path = "../game/src/progress.rs"]
mod progress;

#[test]
fn options_unlocks_and_records_remain_in_session() {
    let _lock = progress::TEST_LOCK.lock().unwrap();
    let original = progress::get();
    let mut changed = original;
    changed.music = 9;
    changed.rapier = true;
    changed.firestar = true;
    progress::set(changed);
    assert!(progress::lap(0, 0, progress::RACE, 1, 0));
    assert_eq!(progress::insert(0, 0, progress::RACE, *b"MAN", 3, 0), Some(0));
    let retained = progress::get();
    assert_eq!(retained.music, 9);
    assert!(retained.rapier && retained.firestar);
    assert_eq!(retained.records[0][0][0].lap, rate::record_steps(1));
    assert_eq!(retained.records[0][0][0].times[0], rate::record_steps(3));
    assert_eq!(retained.records[0][0][0].names[0], *b"MAN");
    progress::set(original);
}
