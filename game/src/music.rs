//! The original soundtrack, played from the user's own disc: XA-ADPCM song
//! files (music/xa.rs). One track at a time from track 2
//! on; at a track's end the next one starts, and Select skips during a
//! race.
//!
//! The drive cannot read data while it plays, so every chunk load stops
//! the music first ([`stop_for_load`]) and starts the same track again
//! afterwards ([`resume`]).

use core::ptr::addr_of_mut;

use psx_rt::interrupts;

#[cfg(not(test))]
#[path = "music/xa.rs"]
mod backend;

/// Soundtrack tracks on the disc (0: a data-only disc, no music).
const TRACKS: u8 = {
    let s = env!("WO_MUSIC_TRACKS").as_bytes();
    let mut n = 0u8;
    let mut i = 0;
    while i < s.len() {
        n = n * 10 + (s[i] - b'0');
        i += 1;
    }
    n
};

struct Music {
    /// The track in the playlist (the CD-DA track number, from 2).
    track: u8,
    playing: bool,
    /// Requested XA hold survives extension-menu data loads.
    held: bool,
}

static mut MUSIC: Music = Music {
    track: 2,
    playing: false,
    held: false,
};

fn music() -> &'static mut Music {
    // SAFETY: single-threaded; no interrupt handler touches the music state.
    unsafe { &mut *addr_of_mut!(MUSIC) }
}

/// Sets the music level, 0..=10: 2,250 a step, so level 10 is CD volume 22,500,
/// the one the retail disc sets (its SPU registers in the emulator at a race's
/// countdown, 2026-11-19). The old 0x2000 played 5.9 dB quieter than the retail
/// disc in the same emulator (2026-10-19; a console capture matches the emulator
/// within half a dB).
pub fn set_level(level: u8) {
    use psx_spu::CdVolume;
    let v = (2250 * level.min(10) as i32) as i16;
    psx_spu::set_cd_volume(CdVolume(v), CdVolume(v));
}

/// Native committed balance, or unchanged legacy/default independent music level.
pub fn apply_options(p: &crate::progress::Progress) {
    if p.audio_balance <= crate::rate::AUDIO_SLIDER_RANGE {
        preview_volume(crate::rate::audio_cd_level(p.audio_balance));
    } else { set_level(p.music); }
}

pub fn preview_volume(level: i32) {
    let v = psx_spu::CdVolume(level.clamp(0, 32767) as i16);
    psx_spu::set_cd_volume(v, v);
}

/// Turns CD audio on and starts the first track.
pub fn init() {
    apply_options(&crate::progress::get());
    psx_spu::enable_cd_audio(TRACKS > 0);
    if TRACKS > 0 {
        backend::init();
    }
    choose(crate::progress::cd_track());
}

/// Starts (or restarts) the current track.
pub fn resume() {
    if TRACKS == 0 {
        return;
    }
    let m = music();
    m.playing = true;
    let now = interrupts::vblank_count();
    backend::start(m.track, now, 0);
    if m.held { suspend_backend(now); }
}

/// Plays `track` from the top a few frames from now.
fn play(track: u8) {
    let m = music();
    // Native CDRestart cancels the old pause, even while its menu stays open.
    m.held = false;
    m.track = track;
    m.playing = true;
    backend::start(track, interrupts::vblank_count(), 4);
}

/// Race pause is distinct from loader `resume`, which restarts from the top.
pub fn race_suspend() {
    if TRACKS == 0 { return; }
    music().held = true;
    suspend_backend(interrupts::vblank_count());
}

pub fn race_continue() {
    music().held = false;
    if TRACKS > 0 { backend::continue_playback(interrupts::vblank_count()); }
}

fn suspend_backend(now: u32) {
    backend::suspend(now);
}

/// Release any remaining pause hold on every race return, including failures.
/// Results and menu notices may continue without a load: keep their music alive.
pub struct RacePlayback;
impl Drop for RacePlayback {
    fn drop(&mut self) {
        if music().held {
            race_continue();
        }
    }
}

/// The next track, wrapping to the first.
pub fn next() {
    if TRACKS == 0 {
        return;
    }
    let m = music();
    play(if m.track >= TRACKS + 1 {
        2
    } else {
        m.track + 1
    });
}

/// Stops playback before the drive reads data.
pub fn stop_for_load() {
    let m = music();
    if TRACKS == 0 || !m.playing {
        return;
    }
    m.playing = false;
    backend::stop();
}

/// Once a frame: drives the music and moves on at a track's end.
pub fn update<const SPLIT: bool>() {
    let m = music();
    if TRACKS == 0 || !m.playing {
        return;
    }
    if backend::update(interrupts::vblank_count(), m.track) {
        advance();
    }
}
/// The PAL disc's soundtrack, tracks 2 on, as the original's CD TRACK
/// option names it.
const NAMES: [&[u8]; 11] = [
    b"CAIRODROME",
    b"CARDINAL DANCER",
    b"COLD COMFORT",
    b"DOH T",
    b"MESSIJ",
    b"OPERATIQUE",
    b"TENTATIVE",
    b"TRANSVAAL",
    b"AFRO RIDE",
    b"CHEMICAL BEATS",
    b"WIPEOUT",
];

/// The durable CD TRACK preference, bounded against this disc's playlist.
pub fn choice() -> u8 {
    crate::progress::cd_track().min(TRACKS)
}

/// How many CD TRACK choices there are: RANDOM and each track.
pub fn choices() -> u8 {
    TRACKS + 1
}

/// A choice's name: RANDOM, the track's title on the PAL disc, else its
/// number.
pub fn choice_name(c: u8, buf: &mut [u8; 16]) -> &[u8] {
    let c = c.min(TRACKS);
    if c == 0 {
        return b"RANDOM";
    }
    if TRACKS as usize == NAMES.len() {
        return NAMES[c as usize - 1];
    }
    buf[..6].copy_from_slice(b"TRACK ");
    let mut d = [b' '; 3];
    crate::hud::three_digits(&mut d, c as i32 + 1);
    let s = d.iter().position(|&x| x != b' ').unwrap_or(2);
    let n = 3 - s;
    buf[6..6 + n].copy_from_slice(&d[s..]);
    &buf[..6 + n]
}

/// RANDOM MUSIC: a race starts a song picked at random, unless CD TRACK has
/// a song chosen.
pub fn race_start() {
    if crate::progress::get().random_music && choice() == 0 {
        choose(0);
    }
}

/// Changes the CD TRACK choice and starts its track.
pub fn choose(c: u8) {
    crate::progress::set_cd_track(c.min(TRACKS));
    audition(c);
}

/// Menu audition owns playback, without committing the selected preference.
/// Native Back leaves the audition playing but discards its staged selection.
pub fn audition(c: u8) {
    if TRACKS == 0 { return; }
    play(match c.min(TRACKS) {
        0 => 2 + (interrupts::vblank_count() % TRACKS as u32) as u8,
        c => c + 1,
    });
}

/// At a track's end: the same track again for a chosen one, else the next.
fn advance() {
    if choice() == 0 {
        next();
    } else {
        choose(choice());
    }
}

#[cfg(test)]
mod backend {
    pub static START: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    pub fn init() {}
    pub fn start(track: u8, _: u32, _: u32) {
        HELD.store(false, std::sync::atomic::Ordering::SeqCst);
        START.store(track, std::sync::atomic::Ordering::SeqCst);
    }
    pub static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    pub static CONTINUES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    pub fn stop() { HELD.store(false, std::sync::atomic::Ordering::SeqCst); }
    pub fn suspend(_: u32) { HELD.store(true, std::sync::atomic::Ordering::SeqCst); }
    pub fn continue_playback(_: u32) {
        HELD.store(false, std::sync::atomic::Ordering::SeqCst);
        CONTINUES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    pub fn update(_: u32, _: u8) -> bool {
        true
    }
}

#[cfg(test)]
mod choice_tests {
    use super::*;
    #[test]
    fn preference_reapplies_at_init_and_bounds_actual_playback() {
        let _lock = crate::progress::TEST_LOCK.lock().unwrap();
        let before = crate::progress::get();
        choose(255);
        assert_eq!(choice(), TRACKS);
        if TRACKS > 0 {
            assert_eq!(
                backend::START.load(std::sync::atomic::Ordering::SeqCst),
                TRACKS + 1
            );
            let mut p = crate::progress::get();
            p.cd_track = 1;
            crate::progress::set(p);
            init();
            assert_eq!(choice(), 1);
            advance();
            assert_eq!(choice(), 1);
            assert_eq!(backend::START.load(std::sync::atomic::Ordering::SeqCst), 2);
            let mut buf = [0; 16];
            assert!(!choice_name(255, &mut buf).is_empty());
        } else {
            assert_eq!(crate::progress::get().cd_track, 0);
        }
        choose(0);
        assert_eq!(choice(), 0);
        if TRACKS > 0 {
            advance();
            assert_eq!(choice(), 0);
        }
        assert_eq!(crate::progress::get().music, before.music);
        crate::progress::set(before);
    }
}

#[cfg(test)]
mod race_playback_tests {
    use super::*;
    use std::sync::atomic::Ordering::SeqCst;

    #[test]
    fn load_hold_audition_continue_and_all_exit_cleanup() {
        let _lock = crate::progress::TEST_LOCK.lock().unwrap();
        if TRACKS == 0 { return; }
        let saved = crate::progress::get();
        play(2);
        race_suspend();
        assert!(music().held && backend::HELD.load(SeqCst));
        // The extension Options loader clears hardware playback, not the hold.
        stop_for_load();
        assert!(music().held && !music().playing);
        resume();
        assert!(music().playing && backend::HELD.load(SeqCst));
        // NO does not call Continue; the hold stays untouched.
        let calls = backend::CONTINUES.load(SeqCst);
        assert!(music().held);
        race_continue();
        assert!(!music().held && !backend::HELD.load(SeqCst));
        assert_eq!(backend::CONTINUES.load(SeqCst), calls + 1);
        race_suspend();
        audition(1);
        assert!(!music().held);
        assert_eq!(crate::progress::get().cd_track, saved.cd_track);
        // Every return from Play/Split drops the same scope-owned exit guard.
        race_suspend();
        drop(RacePlayback);
        assert!(!music().held && music().playing);
        crate::progress::set(saved);
    }
}
