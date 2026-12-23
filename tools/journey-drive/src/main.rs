//! wo-drive: a closed-loop headless driver for the WipEout PS1 disc.
//!
//! It boots the disc on the emulator core (no frontend), feeds the pad one
//! tick at a time like `launch --press`, and can drive a race by reading the
//! ship and track out of guest RAM and pressing ordinary pad buttons (Modern
//! layout: R2 thrust, L1/R1 airbrakes, D-pad steer). Every tick's pad state
//! is written to a tape so the retained frontend can replay the run.
#![allow(dead_code)]
#[path = "../../../game/src/fx.rs"]
mod fx;
#[path = "../../../game/src/psx.rs"]
mod psx;
#[path = "../../../game/src/rate.rs"]
mod rate;
#[path = "../../../game/src/ship.rs"]
mod ship;
#[path = "../../../game/src/wall.rs"]
mod wall;
#[path = "../../../game/src/world.rs"]
mod world;
mod sizes {
    pub const SECTIONS_MAX: usize = 593;
}
mod weapons {
    pub mod kind {
        pub const MINE: u8 = 3;
        pub const MISSILE: u8 = 2;
        pub const ROCKET: u8 = 1;
        pub const SPECIAL: u8 = 4;
        pub const EBOLT: u8 = 5;
        pub const REV_CON: u8 = 7;
        pub const SHIELD: u8 = 8;
        pub const TURBO: u8 = 9;
    }
}
extern crate self as psx_math;
#[path = "../../../.psoxide/sdk/crates/psx-math/src/int32.rs"]
pub mod int32;
#[path = "../../../.psoxide/sdk/crates/psx-math/src/sincos.rs"]
pub mod sincos;
#[path = "../../../.psoxide/sdk/crates/psx-math/src/wide.rs"]
pub mod wide;
pub use wide::{Mask64, Wide, WideU};
/// The SDK's math tests size their sweeps with this.
#[cfg(test)]
const fn random_cases(native: u32) -> u32 {
    native
}
// The game code above calls psx_math::atan2_q12_fine (fx.rs) and
// psx_fx::LcgRng (native_rng.rs) from the pinned SDK.
pub use sincos::atan2_q12_fine;
extern crate self as psx_fx;
#[path = "../../../.psoxide/sdk/crates/psx-fx/src/rng.rs"]
pub mod rng;
pub use rng::LcgRng;

mod autopilot;
mod mpc;
mod machine;
mod locked;
mod png;
mod script;
mod gpstat;
mod stall;
mod gpuprof;
mod shadow;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.split_first() {
        Some((command, rest)) if command == "locked" => locked::run(rest),
        Some((command, rest)) if command == "cost" => locked::cost(rest),
        Some((command, rest)) if command == "shadow" => shadow::run(rest),
        Some((command, rest)) if command == "stallsum" => stall::summarise(rest),
        _ => script::main(&args),
    };
    if let Err(e) = result {
        eprintln!("wo-drive: {e}");
        std::process::exit(1);
    }
}

#[cfg(not(test))]
mod audio {
    pub fn wall_contact(_pos: [i32; 3], _magnitude: i32) {}
}

// The imported wall tests observe sound callbacks. Keep the host driver
// silent and capture the same events as game/src/audio.rs without an SPU.
#[cfg(test)]
mod audio {
    use std::cell::RefCell;

    type Contact = (u8, [i32; 3], Option<i32>);
    thread_local! {
        static CONTACTS: RefCell<Vec<Contact>> = const { RefCell::new(Vec::new()) };
    }

    pub fn wall_contact(pos: [i32; 3], magnitude: i32) {
        CONTACTS.with_borrow_mut(|queue| {
            if queue.len() < 16 {
                let volume = magnitude.wrapping_sub(500).wrapping_shl(2);
                queue.push((wo_format::sfx::IMPACT, pos, Some(volume)));
            }
        });
    }

    pub fn take_contact_test_queue() -> Vec<Contact> {
        CONTACTS.with(RefCell::take)
    }
}
