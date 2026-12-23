//! DualShock vibration (RUMBLE): short pulses for hits on the ship,
//! impacts and boosts, sent to the pad of each local player (port 1, and
//! port 2 in a two-player race) only while a DualShock answers there in
//! analog mode. Off by default: the original does not vibrate,
//! and nothing here runs with RUMBLE off.
//!
//! The SDK's pad driver does the wire work (`psx_pad::Controllers`): the
//! first request for a port maps the motors, and what is asked for rides
//! every poll after it. This module only decides what each player's motors
//! are asked for each frame.
//! Not yet run on a console.

use core::ptr::addr_of_mut;

use psx_pad::Rumble;

use crate::screen::set_rumble;

/// What happened to the ship; each is one pulse: (large motor strength,
/// small motor on, frames at 60 Hz).
#[derive(Copy, Clone)]
pub enum Kind {
    /// A weapon hit the ship (the long shake).
    Hit,
    /// The ship struck a wall or another ship.
    Impact,
    /// A turbo boost.
    Boost,
}

const fn pulse(kind: Kind) -> (u8, bool, u16) {
    match kind {
        Kind::Hit => (0xC0, true, 36),
        Kind::Impact => (0x70, false, 10),
        Kind::Boost => (0x40, false, 50),
    }
}

struct State {
    big: u8,
    small: bool,
    frames: u16,
    /// Motors were last asked for on, so they are asked off once.
    on: bool,
}

const IDLE: State = State { big: 0, small: false, frames: 0, on: false };

/// One state a pad port: 0 the first player's, 1 the second's.
static mut STATE: [State; 2] = [IDLE; 2];

fn state(seat: usize) -> &'static mut State {
    // SAFETY: single-threaded.
    unsafe { &mut (*addr_of_mut!(STATE))[seat] }
}

/// Starts a pulse for a player (a stronger or longer one keeps its strength).
pub fn start(seat: usize, kind: Kind) {
    let (big, small, frames) = pulse(kind);
    let s = state(seat);
    s.big = s.big.max(big);
    s.small |= small;
    s.frames = s.frames.max(frames);
}

/// Asks a player's pad for these motors from the next poll on.
fn motors(seat: usize, big: u8, small: bool) {
    set_rumble(seat, Rumble::new(small, big));
}

/// Once a rendered frame, after the pad poll, for a player's pad. `analog`:
/// a DualShock in analog mode answered the poll.
pub fn frame(seat: usize, analog: bool) {
    let s = state(seat);
    if !crate::progress::rumble() || !analog {
        if s.on {
            motors(seat, 0, false);
            s.on = false;
        }
        s.frames = 0;
        (s.big, s.small) = (0, false);
        return;
    }
    if s.frames > 0 {
        s.frames -= 1;
        // The strength fades over the last quarter of a long pulse.
        let big = if s.frames < 8 { s.big / 2 } else { s.big };
        motors(seat, big, s.small);
        s.on = true;
        if s.frames == 0 {
            (s.big, s.small) = (0, false);
        }
    } else if s.on {
        motors(seat, 0, false);
        s.on = false;
    }
}

/// Stops the motors and ends any pulse (a new race calls it, and so does
/// switching RUMBLE off). With RUMBLE on it also asks both pads for motors
/// off, which has the SDK map the motors now, before the race, instead of
/// at the first pulse.
pub fn reset() {
    let on = crate::progress::rumble();
    for seat in 0..2 {
        let s = state(seat);
        let was = s.on;
        *s = IDLE;
        if on || was {
            motors(seat, 0, false);
        }
    }
}
