//! Things that happened in a race, for the settings that answer them (HIT
//! CONFIRMATION, RUMBLE). The race code reports what it alone knows with
//! one call; everything else is read from the ships and the cameras by
//! `play.rs` (one player) and `split.rs` (two). Each local player has a
//! seat (0 the first human, 1 the second) with its own marker and pad.

use core::ptr::addr_of_mut;

/// The ship each seat's shot hit since the last [`take_landed`] (index 0
/// the first human, 1 the second; NONE for no hit).
static mut LANDED: [u8; 2] = [NONE; 2];
const NONE: u8 = 0xFF;

/// A human's shot hit another ship (called where a weapon finds the ship
/// it hit, past its shield); `seat` is 0 for the first human, 1 for the
/// second, `ship` the ship hit.
pub fn landed(seat: usize, ship: usize) {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(LANDED))[seat] = ship as u8 };
}

/// The ship each seat hit since the last call (NONE for none).
fn take_landed() -> [u8; 2] {
    // SAFETY: single-threaded.
    unsafe { core::mem::replace(&mut *addr_of_mut!(LANDED), [NONE; 2]) }
}

/// Frames each seat's hit marker shows.
const MARKER_FRAMES: u8 = 10;
/// Frames each seat's hit marker still shows, and the ship it is on.
static mut MARKER: [(u8, u8); 2] = [(0, NONE); 2];

/// Shows a seat's hit marker on a ship for a few frames.
fn show_marker(seat: usize, ship: u8) {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(MARKER))[seat] = (MARKER_FRAMES, ship) };
}

/// The ship a seat's hit marker is on this frame, and whether this is its
/// first frame, counting it down.
pub fn marker(seat: usize) -> Option<(usize, bool)> {
    // SAFETY: single-threaded.
    let m = unsafe { &mut (*addr_of_mut!(MARKER))[seat] };
    if m.0 == 0 {
        return None;
    }
    let fresh = m.0 == MARKER_FRAMES;
    m.0 -= 1;
    Some((m.1 as usize, fresh))
}

/// A seat's marker whose ship is not on screen as the hit lands: no
/// marker and no sound (the explosion is out of sight too).
pub fn drop_marker(seat: usize) {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(MARKER))[seat].0 = 0 };
}

/// The marker's sound, once a frame however many seats hit: the contact
/// knock pitched up by half, a hit rather than a menu's select.
pub fn blip() {
    // SAFETY: single-threaded.
    let frames = unsafe { *addr_of_mut!(FRAMES) };
    // SAFETY: single-threaded.
    let last = unsafe { &mut *addr_of_mut!(BLIP_FRAME) };
    if *last != frames {
        *last = frames;
        crate::audio::play_pitched(wo_format::sfx::CRUNCH, 6144);
    }
}

static mut BLIP_FRAME: u32 = u32::MAX;

/// The hit marker: four short white strokes round a screen point (the hit
/// ship), pointing at it, as a crosshair does on a hit.
pub fn draw_marker(frame: &mut crate::render::Frame, cx: i16, cy: i16) {
    let stroke = |frame: &mut crate::render::Frame, sx: i16, sy: i16| {
        // From 5 to 11 pixels out along a diagonal, 2 pixels thick.
        let (a, b) = ((cx + 5 * sx, cy + 5 * sy), (cx + 11 * sx, cy + 11 * sy));
        frame.ui_quad([a, (a.0 + 2, a.1), b, (b.0 + 2, b.1)], 0x00F0_F0F0);
    };
    stroke(frame, -1, -1);
    stroke(frame, 1, -1);
    stroke(frame, -1, 1);
    stroke(frame, 1, 1);
}

/// HIT CONFIRMATION's marker for a seat this frame: on the ship hit, where
/// `at` says it is drawn, if it is on screen. The marker's first frame
/// decides: a ship out of sight gets no marker and no sound.
pub fn hit_marker<const SPLIT: bool>(frame: &mut crate::render::Frame, view: &crate::render::View, seat: usize, at: impl Fn(usize) -> [i32; 3]) {
    let Some((ship, fresh)) = marker(seat) else { return };
    match crate::render::screen_point::<SPLIT>(view, at(ship)) {
        Some((x, y)) => {
            if fresh {
                blip();
            }
            draw_marker(frame, x, y);
        }
        None => {
            if fresh {
                drop_marker(seat);
            }
        }
    }
}

/// What the settings that answer events saw in the frame before, for one
/// seat.
#[derive(Copy, Clone)]
pub struct Seen {
    shake: i32,
    impacted: bool,
    weapon: u8,
    frames: u32,
}

/// Test builds made with WO_TEST_EVENTS set raise a weapon hit, a hit on the
/// ship and an impact every 3 seconds (on the seats in turn in a two-player
/// race), for frames of what answers them without winning a fight; never in
/// a shipping build.
const TEST: bool = option_env!("WO_TEST_EVENTS").is_some();

impl Seen {
    pub const fn new() -> Self {
        Self { shake: 0, impacted: false, weapon: 0, frames: 0 }
    }
}

/// Once a rendered frame, after the pad polls: the race's events of the
/// last frame, read from each local player's ship and camera (`seats` of
/// them: one, or two in a split screen), go to RUMBLE and HIT CONFIRMATION.
/// A hit on a ship starts the long camera shake (20), an impact is the
/// ship's own flag, a boost is the turbo leaving the ship's weapon slot.
/// `analog`: a DualShock in analog mode answered each seat's poll.
pub fn feedback(race: &crate::race::Race, seen: &mut [Seen; 2], analog: [bool; 2], seats: usize) {
    use crate::rumble::{self, Kind};
    let frames = seen[0].frames.wrapping_add(1);
    // SAFETY: single-threaded.
    unsafe { *addr_of_mut!(FRAMES) = frames };
    let raised = TEST && frames % 180 == 120;
    let turn = (frames / 180) as usize % seats;
    for seat in 0..seats {
        let (ship, shake) = match (seat, race.second.as_ref()) {
            (1, Some(s)) => (s.ship, s.camera.shake),
            _ => (race.player, race.camera.shake),
        };
        let p = &race.ships[ship];
        let test = raised && turn == seat;
        if test {
            landed(seat, (ship + 1) % crate::ship::SHIPS);
        }
        if crate::progress::rumble() {
            if test || shake == 20 && seen[seat].shake != 20 {
                rumble::start(seat, Kind::Hit);
            }
            if p.impacted && !seen[seat].impacted {
                rumble::start(seat, Kind::Impact);
            }
            if seen[seat].weapon == crate::weapons::kind::TURBO && p.weapon != crate::weapons::kind::TURBO {
                rumble::start(seat, Kind::Boost);
            }
        }
        seen[seat] = Seen { shake, impacted: p.impacted, weapon: p.weapon, frames };
        rumble::frame(seat, analog[seat]);
    }
    // HIT CONFIRMATION: the marker of whoever hit, on the ship hit; the
    // frame that draws it decides whether that ship is on screen, and only
    // then shows it and plays the sound (blip).
    let hits = take_landed();
    if crate::progress::hit_confirm() {
        for seat in 0..seats {
            if hits[seat] != NONE {
                show_marker(seat, hits[seat]);
            }
        }
    }
}

/// A test build's camera shake (WO_TEST_EVENTS): the long shake for the
/// 20 frames after each raised hit, so SCREEN SHAKE shows without a fight.
pub fn test_shake() -> i32 {
    // SAFETY: single-threaded.
    if TEST && unsafe { *addr_of_mut!(FRAMES) } % 180 < 20 {
        20
    } else {
        0
    }
}

static mut FRAMES: u32 = 0;
