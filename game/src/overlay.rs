//! The frontend overlay: the menus' code shares its RAM with the race's
//! retained ship packets (docs/OVERLAYS.md).
//!
//! The build links the menus' code (host/wo-tools `overlay.rs` lists it by
//! module) into one region right after `_start`, ahead of the resident
//! code, and the same region is the race's ship packet banks. The BIOS
//! loads the region with the rest of the EXE, so the menus are there at
//! boot. A race writes its ship packets over them (`release`); `ensure`
//! reads them back from WORLD.PAK chunk [`FRONT_CHUNK`] before the menus
//! run again, checked against the hash taken at boot.
//!
//! Nothing resident may call into the region: the linker script's
//! `NOCROSSREFS_TO` refuses any reference to it from resident code, so the
//! only way in is [`enter`], through an absolute symbol the script defines.
//! Code in the region may call anything resident.

use core::ptr::{addr_of, addr_of_mut};

use crate::hud::Hud;
use crate::menus::Setup;
use crate::play::Outcome;
use crate::post::Championship;
use crate::screen::{Pad, Screen};
use wo_format::{Common, Track};

/// WORLD.PAK chunk holding the region's code, exactly as the EXE has it
/// after the hazard patch (written by `cargo wo build`).
pub const FRONT_CHUNK: u32 = 121;

extern "C" {
    /// The region's first byte and the end of its code (linker script).
    static mut WO_FRONT_START: u32;
    static WO_FRONT_END: u32;
    /// The region's end: its code and the ship banks both fit below it.
    static WO_FRONT_REGION_END: u32;
}

extern "Rust" {
    /// `wo_front_boot` (main.rs).
    fn WO_FRONT_BOOT();
    /// `menus::front_entry`, reached through the script's absolute alias.
    fn WO_FRONT_CALL(screen: &mut Screen, pad: &mut Pad, hud: &Hud, common: &Common, last: Setup, title: bool) -> Setup;
}

/// Whether the region holds the menus' code now, and that code's hash as
/// the BIOS loaded it.
#[export_name = "WO_FRONTEND_RESIDENT"]
static mut RESIDENT: bool = true;
static mut HASH: u32 = 0;

fn code() -> *mut u32 {
    unsafe { addr_of_mut!(WO_FRONT_START) }
}

fn code_words() -> usize {
    // SAFETY: linker symbols; only their addresses are used.
    unsafe { (addr_of!(WO_FRONT_END) as usize - addr_of!(WO_FRONT_START) as usize) / 4 }
}

/// Bytes the region holds (its code or a race's ship packets).
pub fn region_bytes() -> usize {
    // SAFETY: linker symbols; only their addresses are used.
    unsafe { addr_of!(WO_FRONT_REGION_END) as usize - addr_of!(WO_FRONT_START) as usize }
}

fn hash() -> u32 {
    let mut h = psx_pack::WordFnv32::new();
    // SAFETY: the region's code, word aligned (a linker-placed overlay), each word read once in order.
    unsafe { h.update_raw(code(), code_words()) };
    h.finish()
}

/// First thing at boot, while the region still holds the EXE's bytes.
pub fn boot() {
    assert!(crate::render::SHIP_BANK_BYTES <= region_bytes(), "the ship banks outgrew the overlay region");
    // SAFETY: single-threaded boot.
    unsafe {
        *addr_of_mut!(HASH) = hash();
        *addr_of_mut!(RESIDENT) = true;
    }
}

/// Whether the menus' code is in the region.
pub fn resident() -> bool {
    // SAFETY: single-threaded.
    unsafe { *addr_of!(RESIDENT) }
}

/// The region is about to hold a race's ship packets.
pub fn release() {
    // SAFETY: single-threaded.
    unsafe { *addr_of_mut!(RESIDENT) = false }
}

/// Reads the menus' code back into the region if a race used it.
fn ensure() {
    if resident() {
        return;
    }
    // SAFETY: no frame is in flight (the caller released the retained
    // storage, which waits for the GPU), and nothing runs from the region.
    // The whole region, not only the code: the chunk then comes in whole
    // sectors in one read (its last sector's tail lands on the card buffer,
    // which a race has overwritten already).
    let dst = unsafe { core::slice::from_raw_parts_mut(code(), region_bytes() / 4) };
    let Some(len) = crate::loader::load_into_slice(FRONT_CHUNK, dst) else { panic!("the menus' code did not load from the disc") };
    if len != code_words() * 4 || hash() != unsafe { *addr_of!(HASH) } {
        panic!("the disc's menus code does not match this EXE; rebuild the disc");
    }
    psx_rt::cache::flush_instruction_cache();
    // SAFETY: single-threaded.
    unsafe { *addr_of_mut!(RESIDENT) = true }
}

/// Boot-only loads (main.rs `wo_front_boot`), after [`boot`] while the
/// region still holds the EXE's bytes.
pub fn boot_loads() {
    assert!(resident());
    // SAFETY: the region holds the code `WO_FRONT_BOOT` names.
    unsafe { WO_FRONT_BOOT() }
}

/// Runs the menus (main.rs `choose`): their code back in the region first.
pub fn enter(screen: &mut Screen, pad: &mut Pad, hud: &Hud, common: &Common, last: Setup, title: bool) -> Setup {
    screen.release_retained();
    ensure();
    // The boot is over: the menus draw over the loading text.
    crate::boot_loading::end();
    // SAFETY: the region holds the code `WO_FRONT_CALL` names.
    unsafe { WO_FRONT_CALL(screen, pad, hud, common, last, title) }
}

// The race region: single player's race loop (play.rs `run`, exported as
// `wo_play_run`), or during a split-screen race the split screen's code,
// linked at the same address and stored on the disc only (host/wo-tools
// `overlay.rs`, docs/OVERLAYS.md). Single player's code is there at boot;
// a split-screen race reads its own in first, and the next single-player
// race reads the race loop back.

/// WORLD.PAK chunks of the race region's two tenants, each exactly as the
/// EXE holds it after the hazard patch.
pub const PLAY_CHUNK: u32 = 122;
pub const SPLIT_CHUNK: u32 = 123;

/// Written into the EXE by the build after the link (`overlay::finish`):
/// each tenant's length in words and hash. A zero split
/// length: the split code is resident (builds without the PGO profile,
/// whose race loop is too small to hold it) or cut out unproven (PGO
/// training images, which race one player only).
#[no_mangle]
#[used]
static WO_PLAY_WORDS: u32 = 0;
#[no_mangle]
#[used]
static WO_SPLIT_WORDS: u32 = 0;
#[no_mangle]
#[used]
static WO_SPLIT_HASH: u32 = 0;
#[no_mangle]
#[used]
static WO_PLAY_HASH: u32 = 0;

/// Whether the region holds the split screen's code (single player's is
/// there at boot). A single-player race checks only this word: it reads and
/// hashes nothing unless a split-screen race ran last.
static mut RACE_SPLIT: bool = false;

extern "C" {
    /// The race region's first word (linker script), where single
    /// player's race loop starts.
    static mut WO_RACE_START: u32;
}

fn race_region() -> *mut u32 {
    // SAFETY: a linker symbol; only its address is used.
    unsafe { addr_of_mut!(WO_RACE_START) }
}

/// A build-patched constant, read from memory rather than folded.
fn patched(value: &u32) -> u32 {
    // SAFETY: a valid reference.
    unsafe { core::ptr::read_volatile(value) }
}

fn race_hash(words: usize) -> u32 {
    let mut h = psx_pack::WordFnv32::new();
    // SAFETY: the race region, word aligned, each word read once in order.
    unsafe { h.update_raw(race_region(), words) };
    h.finish()
}

/// Puts single player's (`split` false) or the split screen's code in the
/// race region, from the disc if the other one is there. Between races:
/// nothing runs from the region and no frame is in flight. A chunk that
/// does not match this EXE stops the game rather than run.
fn race(split: bool) {
    // SAFETY: single-threaded.
    if unsafe { *addr_of!(RACE_SPLIT) } == split || patched(&WO_SPLIT_WORDS) == 0 {
        return;
    }
    let (chunk, words, want) = if split {
        (SPLIT_CHUNK, patched(&WO_SPLIT_WORDS) as usize, patched(&WO_SPLIT_HASH))
    } else {
        (PLAY_CHUNK, patched(&WO_PLAY_WORDS) as usize, patched(&WO_PLAY_HASH))
    };
    // SAFETY: nothing runs from the region between races.
    let dst = unsafe { core::slice::from_raw_parts_mut(race_region(), words) };
    let Some(len) = crate::loader::load_into_slice(chunk, dst) else { panic!("the race code did not load from the disc") };
    if len != words * 4 || race_hash(words) != want {
        panic!("the disc's race code does not match this EXE; rebuild the disc");
    }
    psx_rt::cache::flush_instruction_cache();
    // SAFETY: single-threaded.
    unsafe { *addr_of_mut!(RACE_SPLIT) = split }
}

/// A single-player race (main.rs): the race loop back in the region first.
pub fn play(screen: &mut Screen, pad: &mut Pad, hud: &Hud, common: &Common, track: &Track, setup: &Setup, champ: Option<&mut Championship>) -> Outcome {
    race(false);
    // Through a pointer, as the split screen's: the hazard tools prove the
    // split view with the region as split code, where a call to the race
    // loop's first word would name no function.
    let run: fn(&mut Screen, &mut Pad, &Hud, &Common, &Track, &Setup, Option<&mut Championship>) -> Outcome = core::hint::black_box(crate::play::entry);
    run(screen, pad, hud, common, track, setup, champ)
}

/// A split-screen race (main.rs): its code in the region first.
pub fn split(screen: &mut Screen, pad: &mut Pad, hud: &Hud, common: &Common, track: &Track, setup: &Setup) -> Outcome {
    race(true);
    // Through a pointer: resident code has no call into the region the
    // hazard tools could see (the region is single player's code to them).
    let run: fn(&mut Screen, &mut Pad, &Hud, &Common, &Track, &Setup) -> Outcome = core::hint::black_box(crate::split::run);
    run(screen, pad, hud, common, track, setup)
}
