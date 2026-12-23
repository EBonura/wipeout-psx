//! The intro movie at boot, as the original plays it before the title:
//! its own WOPAL.AV (WONTSC.AV on the US disc), copied from the user's disc to
//! INTRO.STR (host/wo-cook) and streamed through the SDK's MDEC player with its
//! XA audio. Start or Cross skips it.
//!
//! The player borrows the renderer's retained storage, which is idle until the
//! first chunk stages (two 24-bit frames of the movie need about 360 KB).
//! Profiling builds skip the movie so their captures stay comparable.

use psx_fmv::player::{self, Config, Depth, Movie};
use psx_pad::button;

use crate::screen::Pad;
use crate::render::{SCREEN_H, SCREEN_W};

mod cooked {
    include!("../../data/fmv.rs");
}

/// VBlanks between a frame's last sector and its flip, which is also how
/// far the picture trails the sound. Measured headless at 24 bits: 5 shows
/// every frame on time at both emulated MDEC output speeds (the default
/// and the console-like 24 cycles a word), with the picture about 63 ms
/// behind the audio; the original's own player trails by roughly 45 to
/// 75 ms in the same emulator. 4 left about half the frames one VBlank late
/// at 24 cycles a word.
const LATENCY_VBLANKS: u32 = 5;
/// No sector for two seconds ends the movie.
const STALL_VBLANKS: u32 = 120;
const NAME: &str = "INTRO.STR";

/// Where the boot is, for tests that wait on game state instead of the power-on clock: 0 before
/// the film (the splash, when it plays), 1 while the film plays, 2 after it.
#[export_name = "WO_BOOT_STAGE"]
static mut BOOT_STAGE: u8 = 0;

fn stage(value: u8) {
    // SAFETY: single-threaded boot; a test reads the byte from outside.
    unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(BOOT_STAGE), value) }
}

/// Plays the intro if this disc has one. Returns what happened, for the TTY.
pub fn play() -> Option<player::Outcome> {
    let outcome = play_film();
    stage(2);
    outcome
}

fn play_film() -> Option<player::Outcome> {
    if cooked::INTRO_FRAMES == 0 || cfg!(feature = "emulator-telemetry") {
        return None;
    }
    let (lba, _) = player::find_root_file(NAME)?;
    let movie = Movie {
        lba,
        frames: cooked::INTRO_FRAMES,
        width: cooked::INTRO_WIDTH,
        height: cooked::INTRO_HEIGHT,
        max_chunks: cooked::INTRO_MAX_CHUNKS,
        rle_words: cooked::INTRO_RLE_WORDS,
        xa: cooked::INTRO_XA,
    };
    let config = Config {
        // The original shows its movie in 24-bit colour; 15-bit bands on
        // smooth gradients. The player fits the 30 fps US movie at 24 bits by
        // fetching each decoded frame in one MDEC transfer (psx-fmv): the MDEC
        // needs 1,106 of the 1,130 kcycles a frame gets, so it may not idle
        // between columns.
        depth: Depth::Rgb24,
        // VRAM is free at boot: nothing is uploaded before the movie ends.
        buffers: player::DEFAULT_BUFFERS,
        screen_width: SCREEN_W as u16,
        screen_height: SCREEN_H as u16,
        latency_vblanks: LATENCY_VBLANKS,
        stall_vblanks: STALL_VBLANKS,
    };
    stage(1);
    let mut pad = Pad::new();
    pad.poll();
    // SAFETY: boot, before any frame is prepared or any chunk staged.
    let memory = unsafe { crate::render::staging() };
    let outcome = player::play(&movie, &config, memory, &mut || {
        pad.poll();
        pad.pressed(button::START) || pad.pressed(button::CROSS)
    });
    // At 24 bits the player hands the display back black, so the boot's
    // loads would run behind black: show the loading indicator over it.
    crate::boot_loading::begin();
    Some(outcome)
}
