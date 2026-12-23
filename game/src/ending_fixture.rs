//! Nonshipping, typed final-race boundary; no card writes or earned-season claim.
use crate::{menus::{Setup,RaceType},post::Championship};
static mut USED: bool=false;
static mut ACTIVE: bool=false;
fn track() -> Option<u8> {
    match option_env!("WO_ENDING_FIXTURE") {Some("13")=>Some(13),Some("14")=>Some(14),_=>None}
}
pub fn setup(s: &mut Setup) {
    if s.race_type!=RaceType::Championship || track().is_none() {return}
    // Only the foreground main/play loop owns this one-shot fixture.
    unsafe {if USED {return} USED=true;ACTIVE=true;}
    let bonus=track()==Some(14);
    s.class=1;s.circuit=if bonus {6}else{5};s.pilot=0;s.demo=false;s.credits=false;
    let mut p=crate::progress::get();p.rapier=true;p.firestar=bonus;crate::progress::set(p);
}
pub fn championship(s: &Setup,c: &mut Championship) {
    if unsafe {ACTIVE} && s.track()==track().unwrap_or(0) {
        c.season.circuit=s.circuit;
        // Attainable prior season: identical native finishing order each race.
        c.points=crate::post::POINTS.map(|points|points*s.circuit as u32);
    }
}
pub fn take_race(s: &Setup) -> bool {
    if unsafe {ACTIVE} && s.track()==track().unwrap_or(0) {
        unsafe {ACTIVE=false;} true
    } else {false}
}
