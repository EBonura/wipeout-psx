//! The soundtrack as XA-ADPCM: `cargo wo build` encodes the user's CD-DA
//! tracks into a few interleaved song files (host/wo-tools/src/music.rs),
//! the drive decodes them in hardware and the CPU never sees the audio.
//!
//! A song is one channel of one file. The files are found by name in the
//! ISO's root directory, so no LBA is baked in. The drive streams the
//! file's sectors while a song plays, so the loader stops it before a data
//! read and starts the same song again afterwards (music.rs).

use core::ptr::addr_of_mut;

use psx_io::iso;
use psx_io::cd::xa::{DriveSpeed, Event, File, Player};
use psx_io::periph::Cd;

/// The song files: how many there are and where each track's song sits
/// (`WO_MUSIC_MAP`: `file.channel` per track, comma separated).
const MAP: &[u8] = env!("WO_MUSIC_MAP").as_bytes();
const MAX_SONGS: usize = 32;
const SONGS: [(u8, u8); MAX_SONGS] = parse_map();
const FILES: usize = {
    let mut files = 0;
    let mut i = 0;
    while i < super::TRACKS as usize {
        if SONGS[i].0 as usize >= files {
            files = SONGS[i].0 as usize + 1;
        }
        i += 1;
    }
    files
};
/// File numbers in the subheaders: the intro movie keeps number 1.
const FILE_NUMBER_BASE: u8 = 2;
/// The song files are encoded for single speed (the drive reads nothing
/// else while a song plays; loads happen with the music stopped).
const SPEED: DriveSpeed = DriveSpeed::Single;

const fn parse_map() -> [(u8, u8); MAX_SONGS] {
    let mut out = [(0u8, 0u8); MAX_SONGS];
    let (mut n, mut i, mut value, mut file, mut in_channel) = (0usize, 0usize, 0u8, 0u8, false);
    while i < MAP.len() {
        let c = MAP[i];
        if c == b'.' {
            file = value;
            value = 0;
            in_channel = true;
        } else if c == b',' {
            out[n] = (file, value);
            n += 1;
            value = 0;
            in_channel = false;
        } else {
            value = value * 10 + (c - b'0');
        }
        i += 1;
    }
    if in_channel {
        out[n] = (file, value);
    }
    out
}

struct Xa {
    player: Player,
    files: [Option<File>; FILES],
    /// The track to start and the vblank to start it at. Starts wait for
    /// the next frame, so the loads of a boot or a track change (each one
    /// stops the music and asks for it back) cost the drive one start, not
    /// one per load.
    pending: Option<(u8, u32)>,
    /// Vblank from which the drive is asked where its head is (shortly
    /// before the song ends).
    poll_from: u32,
    poll_tick: u32,
    held: bool,
    /// Actual acknowledged hardware pause (or frozen pending start), not UI time.
    held_since: Option<u32>,
    resume_pending: bool,
}

// SAFETY: nothing else drives the CD controller as a token holder; the
// loader's core reads and this player never run at the same time (the
// music stops before a data read). With psx-io's `core-cd` the player's
// commands go through the scene core's CD slot (op 0), which proves the
// drive stopped after a core read before its first command.
static mut XA: Xa = Xa {
    player: Player::new(unsafe { Cd::steal() }),
    files: [None; FILES],
    pending: None,
    poll_from: 0,
    poll_tick: 0,
    held: false,
    held_since: None,
    resume_pending: false,
};

/// The drive is asked where its head is this often once a song is near its
/// end, which the song file's guard sectors (16, about 0.2 s) allow.
const POLL_VBLANKS: u32 = 6;
/// How long before a song's computed end the polling starts. The vblank
/// rate is not exactly 60 Hz (the headless emulator's is a percent or so
/// low), so the lead is long enough to cover a few percent of a song.
const POLL_LEAD_VBLANKS: u32 = 60 * 12;
/// Between a refused start and the next attempt.
const RETRY_VBLANKS: u32 = 30;

fn xa() -> &'static mut Xa {
    // SAFETY: single-threaded; no interrupt handler touches the player.
    unsafe { &mut *addr_of_mut!(XA) }
}

/// Finds the song files on the disc.
pub fn init() {
    let x = xa();
    x.player.set_volume(0x80, 0x80);
    let Some(root) = iso::root_directory(crate::loader::read_sector(iso::PVD_LBA)) else { return };
    let directory = crate::loader::read_sector(root.0);
    for (index, slot) in x.files.iter_mut().enumerate() {
        let name = [b'M', b'U', b'S', b'I', b'C', b'1' + index as u8, b'.', b'X', b'A'];
        let Ok(name) = core::str::from_utf8(&name) else { continue };
        *slot = iso::find_in_directory(directory, name)
            .map(|(lba, size)| File::from_directory_entry(lba, size, FILE_NUMBER_BASE + index as u8, SPEED));
    }
}

/// Starts `track` (CD-DA numbering, from 2) from the top, `delay` vblanks
/// from `now` or at the next frame.
pub fn start(track: u8, now: u32, delay: u32) {
    let x = xa();
    x.held = false;
    x.held_since = None;
    x.resume_pending = false;
    // A new audition invalidates the old suspension immediately.
    x.player.stop();
    x.pending = Some((track, now.wrapping_add(delay)));
}

/// Stops before the drive reads data, and forgets a start not yet made.
pub fn stop() {
    let x = xa();
    x.pending = None;
    x.held = false;
    x.held_since = None;
    x.resume_pending = false;
    // The loader reads the disc next: the Pause must have landed.
    x.player.stop_and_wait();
}

/// Holds a queued start, or requests an owned XA Pause without a seek.
pub fn suspend(now: u32) {
    let x = xa();
    x.held = true;
    x.resume_pending = false;
    if x.pending.is_some() {
        x.held_since.get_or_insert(now);
    } else {
        x.player.suspend();
        if x.player.is_suspended() { x.held_since.get_or_insert(now); }
    }
}

/// Continue retries a refused ReadS through normal frame service, without Setloc.
pub fn continue_playback(now: u32) {
    let x = xa();
    x.held = false;
    x.resume_pending = true;
    try_continue(x, now);
}

fn try_continue(x: &mut Xa, now: u32) {
    if x.pending.is_none() && x.player.resume().is_err() { return; }
    if let Some(since) = x.held_since.take() {
        let elapsed = now.wrapping_sub(since);
        if let Some((_, at)) = x.pending.as_mut() {
            *at = at.wrapping_add(elapsed);
        } else {
            x.poll_from = x.poll_from.wrapping_add(elapsed);
        }
    }
    x.poll_tick = now;
    x.resume_pending = false;
}

/// Plays `track` now.
fn begin(x: &mut Xa, track: u8, now: u32) {
    let (file, channel) = SONGS[track as usize - 2];
    let Some(file) = x.files.get(file as usize).copied().flatten() else { return };
    if x.player.play(file.song(channel), false).is_err() {
        x.pending = Some((track, now.wrapping_add(RETRY_VBLANKS)));
        return;
    }
    let song_vblanks = file.span_sector_count() / 75 * 60;
    x.poll_from = now.wrapping_add(song_vblanks.saturating_sub(POLL_LEAD_VBLANKS));
    x.poll_tick = now;
}

/// Once a frame: makes a due start; true when the song has ended.
pub fn update(now: u32, _track: u8) -> bool {
    let x = xa();
    // A stop sends its Pause without waiting for the drive; one look a frame completes it,
    // whatever the phase (held, resuming or idle).
    x.player.poll_stop();
    if x.held {
        if x.pending.is_none() {
            // Service Pause refusal even outside the normal near-end poll window.
            x.player.poll();
            if x.player.is_suspended() { x.held_since.get_or_insert(now); }
        }
        return false;
    }
    if x.resume_pending {
        try_continue(x, now);
        if x.resume_pending { return false; }
    }
    if let Some((track, at)) = x.pending {
        if now.wrapping_sub(at) < u32::MAX / 2 {
            x.pending = None;
            begin(x, track, now);
        }
        return false;
    }
    // Before the lead window the drive is not asked at all.
    if now.wrapping_sub(x.poll_from) > u32::MAX / 2 || now.wrapping_sub(x.poll_tick) < POLL_VBLANKS {
        return false;
    }
    x.poll_tick = now;
    x.player.poll() == Event::Finished
}
