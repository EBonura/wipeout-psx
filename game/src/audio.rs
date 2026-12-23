//! Sound effects on the SPU, with the original's mix (`SOUND.C`): placed
//! sounds fade linearly with distance and pan half again toward the near
//! ear, the engines loop under per-step volume and pitch, the two nearest
//! remote ships are heard with a Doppler shift, and one-shots share the
//! remaining voices under the native shared duration/priority owner.
//!
//! The race queues its sounds while it steps ([`play_at`]); play.rs voices
//! them once a frame with the camera ([`listen`]).

use core::ptr::addr_of_mut;

use psx_sfx::{retail, OneShot, Sample};
use psx_spu::{self as spu, Adsr, Pitch, ReverbArea, ReverbInput, ReverbPreset, Spu, SpuAddr, Voice, Volume};
use wo_format::{sfx, SoundBank};

use crate::fx::V3;

const BANK: SpuAddr = SpuAddr::new(0x1010);

/// The effects volume: a tenth of the SPU's full scale per options level
/// (the PC rewrite's default is 0.6).
static mut NATIVE_BALANCE: bool = false;
static mut NATIVE_SAMPLE_LEVEL: i32 = 8190;
/// The voice volume of an effects level 0..=10 (of the SPU's 0x3FFF).
const fn level_volume(level: i32) -> i32 {
    0x3FFF * level / 10
}

static mut FULL: i32 = level_volume(crate::progress::SFX_DEFAULT as i32);

/// Sets the effects level, 0..=10.
pub fn set_level(level: u8) {
    // SAFETY: single-threaded.
    unsafe { FULL = level_volume(level.min(10) as i32); NATIVE_BALANCE = false; }
    if !state().in_race { state().shot_level = 0x3FFF; }
}

fn full() -> i32 {
    // SAFETY: single-threaded.
    unsafe { if NATIVE_BALANCE { NATIVE_SAMPLE_LEVEL } else { FULL } }
}

fn effects_base() -> i32 {
    unsafe { if NATIVE_BALANCE { SAMPLE_LEVEL } else { level_volume(crate::progress::SFX_DEFAULT as i32) } }
}

/// Looping voices: the player's engine layers (the original's rumble,
/// intake, thrust, its own remote-engine layer and the air brakes'
/// turbulence), the shield, the two nearest remote ships (the original
/// voices no more), the rescue droid's beam and the crowd.
pub mod loops {
    pub const THRUST: u8 = 0;
    pub const INTAKE: u8 = 1;
    pub const TURBULENCE: u8 = 2;
    pub const SHIELD: u8 = 3;
    /// Two voices.
    pub const REMOTE: u8 = 4;
    /// The rescue droid's tractor beam.
    pub const DROID: u8 = REMOTE + 2;
    pub const RUMBLE: u8 = DROID + 1;
    /// The player's own ship's remote-engine layer.
    pub const OWN: u8 = RUMBLE + 1;
    /// Two voices: the crowd from the two nearest stands.
    pub const CROWD: u8 = OWN + 1;
    pub const COUNT: u8 = CROWD + 2;
    /// A split screen's second human: its six engine layers, then its
    /// droid, using distinct shared-pool identities ([`super::start_split_loops`]).
    pub const SECOND: u8 = COUNT;
    pub const DROID2: u8 = SECOND + 6;
    pub const SPLIT_COUNT: u8 = DROID2 + 1;
}

/// A human's engine loops: the first player's, or a split screen's second.
pub struct Engine {
    pub rumble: u8,
    pub intake: u8,
    pub thrust: u8,
    pub own: u8,
    pub turbulence: u8,
    pub shield: u8,
}

pub const FIRST: Engine = Engine {
    rumble: loops::RUMBLE,
    intake: loops::INTAKE,
    thrust: loops::THRUST,
    own: loops::OWN,
    turbulence: loops::TURBULENCE,
    shield: loops::SHIELD,
};

pub const SECOND: Engine = Engine {
    rumble: loops::SECOND,
    intake: loops::SECOND + 1,
    thrust: loops::SECOND + 2,
    own: loops::SECOND + 3,
    turbulence: loops::SECOND + 4,
    shield: loops::SECOND + 5,
};

// Native aliases 31/32 share sample13,30 shares 19,34 shares 12.
// Local second-human loops have distinct extra program identities 35..41.
const LOOP_PROGRAMS: [u8; loops::SPLIT_COUNT as usize] = [4, 2, 18, 15, 31, 32, 17, 3, 13, 19, 30, 35, 36, 37, 38, 39, 40, 41];
const LOOP_SAMPLES: [u8; loops::SPLIT_COUNT as usize] = [4, 2, 18, 15, 13, 13, 17, 3, 13, 19, 19, 3, 2, 4, 13, 18, 15, 17];

const QUEUE: usize = 16;

struct State {
    /// The SPU driver, taken in [`init`].
    spu: Option<Spu>,
    samples: [Sample; sfx::COUNT],
    owner: retail::Owner,
    levels: [[i16; 2]; 24],
    note_clock: u32,
    in_race: bool,
    shield_on: [bool; 2],
    queue: [(u8, V3, Option<i32>); QUEUE],
    queued: usize,
    ready: bool,
    /// Each droid loop's sample, or 0xFF: the first player's droid's, and
    /// a split screen's second's.
    droid: [u8; 2],
    /// Local split adaptation adds distinct second-human program identities.
    split: bool,
    /// The bank ends below the reverb's work area, and the reverb depth.
    reverb_fits: bool,
    reverb_depth: i16,
    /// A one-shot's volume ([`play`]): full in the menus, the original's
    /// `sampleLevel` in a race.
    shot_level: i32,
    /// Every voice's volume registers (left and right) as the pause began,
    /// or `None` while not paused.
    paused: Option<[u32; 24]>,
    /// The crowd voices' left and right levels, kept while they are out of
    /// earshot (`AdjustDirectionalNote` leaves a level it would zero).
    crowd: [(i32, i32); 2],
    /// Audio-menu direct channel writes bypass the effects multiplier.
    preview_channel: u8,
}

static mut STATE: State = State {
    spu: None,
    samples: [Sample::resident(BANK, 0, 0); sfx::COUNT],
    owner: retail::Owner::new(),
    levels: [[0; 2]; 24],
    note_clock: 0,
    in_race: false,
    shield_on: [false; 2],
    queue: [(0, [0; 3], None); QUEUE],
    queued: 0,
    ready: false,
    droid: [0xFF; 2],
    split: false,
    reverb_fits: false,
    reverb_depth: 2000,
    shot_level: 0x3FFF,
    paused: None,
    crowd: [(0, 0); 2],
    preview_channel: 0xFF,
};

fn state() -> &'static mut State {
    // SAFETY: single-threaded; no interrupt handler touches the audio state.
    unsafe { &mut *addr_of_mut!(STATE) }
}

/// Turns the SPU on and uploads the bank. The bank's bytes may be reused
/// once this returns.
pub fn init(bank: &SoundBank) {
    // SAFETY: the audio module is the only user of the SPU's DMA channel.
    let mut spu = Spu::new(unsafe { psx_io::periph::SpuDma::steal() });
    // A bank that did not land whole leaves the audio off rather than playing parts of it.
    let landed = spu.upload_adpcm(BANK, bank.adpcm).is_ok();
    let st = state();
    st.spu = Some(spu);
    for (i, s) in bank.sounds.iter().enumerate() {
        st.samples[i] = Sample::resident(SpuAddr::new(BANK.byte_offset() + s.offset), sfx::rate_hz(i as u8), s.blocks);
    }
    st.note_clock = psx_rt::interrupts::vblank_count();
    st.ready = landed;
    st.reverb_fits = BANK.byte_offset() as usize + bank.adpcm.len() <= REVERB_AREA.base() as usize;
}

/// Left and right SPU volumes (0..0x3FFF, the original's scale) at the
/// effects level: the default level plays them as the original sets them.
fn spu_volume(l: i32, r: i32) -> (Volume, Volume) {
    let v = |x: i32| Volume((x.clamp(0, 0x3FFF) * full() / effects_base()).min(0x3FFF) as i16);
    (v(l), v(r))
}

fn shoot(s: u8, l: i32, r: i32, pitch: i32) {
    shoot_in(s, l, r, pitch, false);
}

fn note(s: u8) -> (i16, i16) {
    match s {
        sfx::CRUNCH => (0, crate::rate::NOTE_CONTACT),
        sfx::EXPLOSION_1 | sfx::EXPLOSION_2 | sfx::POWERUP => (0, crate::rate::NOTE_EXPLOSION),
        sfx::MINE_DROP => (0, crate::rate::NOTE_MINE),
        sfx::EBOLT | sfx::MISSILE_FIRE => (1, crate::rate::NOTE_FIRE),
        sfx::VOICE_MINES..=sfx::VOICE_SPECIAL => (1, crate::rate::NOTE_WARNING),
        sfx::VOICE_COUNT_3..=sfx::VOICE_COUNT_GO => (1, crate::rate::NOTE_COUNTDOWN),
        _ => (1, crate::rate::NOTE_MENU),
    }
}

fn voice_levels(channel: u8, l: i32, r: i32, signed: bool) {
    let st = state();
    st.levels[channel as usize] = [l as i16, r as i16];
    if st.preview_channel == channel {
        Voice::new(channel).set_volume(Volume(l.clamp(0, 0x3FFF) as i16), Volume(r.clamp(0, 0x3FFF) as i16));
    } else {
        Voice::new(channel).set_volume(Volume(shot_volume(l, full(), effects_base(), signed)), Volume(shot_volume(r, full(), effects_base(), signed)));
    }
}

fn shoot_in(s: u8, l: i32, r: i32, pitch: i32, signed: bool) {
    let st = state();
    if !st.ready { return; }
    let (priority, duration) = note(s);
    let Some(channel) = st.owner.play(s, priority, duration) else { return; };
    if st.preview_channel == channel { st.preview_channel = 0xFF; }
    let shot = OneShot::new(st.samples[s as usize], Volume::MAX)
        .with_pitch(Pitch::raw(pitch.clamp(1, 0x3FFF) as u16));
    shot.play(Voice::new(channel));
    voice_levels(channel, l, r, signed);
}

/// The announcer naming a weapon the player has just picked up, heard
/// as-is like the player's own weapons, on a free channel only: it never
/// cuts a sound that is playing (with every channel busy it is not heard).
pub fn announce(s: u8) {
    if state().owner.has_free() {
        play(s);
    }
}

/// A sample's recorded rate as an SPU pitch (0x1000 is 44.1 kHz).
fn rate_pitch(s: u8) -> i32 {
    (sfx::rate_hz(s) * 4096 / 44100) as i32
}

/// A sound heard as-is: menus, the countdown, the player's own weapons.
pub fn play(s: u8) {
    let v = state().shot_level;
    shoot(s, v, v, rate_pitch(s));
}

/// Native own-ship rocket impact: PlayNote, then SetVolume on the
/// program's latest channel, including when allocation did not start a note.
/// SetVolume scales the full-level arguments back to the native sample level.
pub fn rocket_hit() {
    play(sfx::EXPLOSION_1);
    let st = state();
    if st.ready {
        voice_levels(st.owner.latest[sfx::EXPLOSION_1 as usize], SAMPLE_LEVEL, SAMPLE_LEVEL, false);
    }
}

/// `play` at a pitch, Q12 of the recorded rate.
pub fn play_pitched(s: u8, pitch_q12: i32) {
    let v = state().shot_level;
    let st = state();
    if !st.ready { return; }
    let Some(channel) = st.owner.play(34, 1, crate::rate::NOTE_TURBO) else { return; };
    if st.preview_channel == channel { st.preview_channel = 0xFF; }
    OneShot::new(st.samples[s as usize], Volume::MAX)
        .with_pitch(Pitch::raw((rate_pitch(s) * pitch_q12 >> 12).clamp(1, 0x3FFF) as u16))
        .play(Voice::new(channel));
    voice_levels(channel, v, v, false);
}

/// A sound from `pos` (world units), voiced at the next [`listen`].
pub fn play_at(s: u8, pos: V3) {
    let st = state();
    if st.queued < QUEUE {
        st.queue[st.queued] = (s, pos, None);
        st.queued += 1;
    }
}

/// Native NoseCollision/WingCollision: directional placement followed by
/// SetVolume with (magnitude - 500) * 4. Queued in driver/contact order.
pub fn wall_contact(pos: V3, magnitude: i32) {
    let st = state();
    if st.queued < QUEUE {
        st.queue[st.queued] = (sfx::IMPACT, pos, Some(magnitude.wrapping_sub(500).wrapping_shl(2)));
        st.queued += 1;
    }
}

/// Menus service notes at the native two-video-blank cadence. A blocked
/// card/CD operation does not invent missed native UpdateNotes calls.
/// Races service explicitly before each actual simulation update instead.
pub fn tick<const SPLIT: bool>() {
    let st = state();
    if !st.ready { return; }
    let now = psx_rt::interrupts::vblank_count();
    if st.in_race || st.paused.is_some() { st.note_clock = now; return; }
    let elapsed = now.wrapping_sub(st.note_clock);
    if elapsed >= crate::rate::NOTE_VIDEO_BLANKS {
        st.note_clock = now.wrapping_sub(elapsed % crate::rate::NOTE_VIDEO_BLANKS);
        update_notes(false);
    }
}

/// Racectrl services notes before UpdateShips; interpolated frames do not
/// consume another duration count. Local split keeps one call per step.
pub fn race_notes() {
    if state().ready { update_notes(false); }
}

fn update_notes(paused: bool) {
    let st = state();
    let out = st.owner.update(paused);
    if out.save {
        st.paused = Some(core::array::from_fn(|i| st.levels[i][0] as u16 as u32 | ((st.levels[i][1] as u16 as u32) << 16)));
        return;
    }
    if out.restore {
        if let Some(kept) = st.paused.take() {
            for i in 1..24 { voice_levels(i as u8, kept[i] as u16 as i16 as i32, (kept[i] >> 16) as u16 as i16 as i32, true); }
        }
        return;
    }
    for i in 1..24 {
        if out.fade & (1 << i) != 0 {
            let [l, r] = state().levels[i];
            voice_levels(i as u8, l as i32 - ((l as i32) >> out.shift), r as i32 - ((r as i32) >> out.shift), true);
        }
    }
    Voice::release(out.key_off);
}

#[path = "audio_placement.rs"]
mod placement;
pub use placement::{placed, Listener};
use placement::{bearing, contact_volume, distance, engine_pitch, panned, shot_volume};

/// Placement only keys an audible note. Native wall SetVolume still
/// follows the program's prior channel if placement/allocation did not play.
fn directional_note(s: u8, l: i32, r: i32, adjust: Option<i32>) {
    if l > 0 && r > 0 { shoot_in(s, l, r, rate_pitch(s), false); }
    if adjust.is_some() && state().ready {
        let channel = state().owner.latest[s as usize];
        let [left, right] = state().levels[channel as usize];
        let (left, right) = contact_volume(left as i32, right as i32, adjust);
        voice_levels(channel, left, right, true);
    }
}

/// Voices the queued sounds and times out finished ones. A split screen
/// has two listeners: each sound is heard from the one it is louder to.
pub fn listen<const N: usize>(ls: &[Listener; N]) {
    if N == 1 {
        return listen_one(&ls[0]);
    }
    let st = state();
    // Each droid's tractor beam, a `PlayNote`, at the one-shot level.
    for (k, voice) in [loops::DROID, loops::DROID2].into_iter().enumerate().take(N) {
        if st.ready && st.droid[k] != 0xFF {
            let (lv, rv) = spu_volume(st.shot_level, st.shot_level);
            loop_voice(voice).set_volume(lv, rv);
        }
    }
    let queued = core::mem::take(&mut st.queued);
    for i in 0..queued {
        let (s, pos, adjust) = state().queue[i];
        let mut best = (0, 0);
        for l in ls {
            let (lv, rv) = placed(l, pos);
            if lv + rv > best.0 + best.1 {
                best = (lv, rv);
            }
        }
        let (lv, rv) = best;
        directional_note(s, lv, rv, adjust);
    }
}

/// The remote ships' engines (`AdjustRemoteEngineSound`): only the two
/// nearest within 14000 eighths of a unit, full to 1000 then fading by
/// four per eighth, panned, and pitched by how fast they close on the
/// camera. `ship` gives each other ship's position and velocity (Q6), None
/// for a ship heard on its own loops.
/// The crowd (SOUND.C `AdjustCrowdSound`, as the PAL disc runs it every
/// frame): the two nearest stands within 8192 eighth-units each place one
/// crowd voice (`AdjustDirectionalNote`: 0x2FFF fading by one per two
/// units, panned); a stand further away silences its voice. A stand close
/// enough to count but too far to hear leaves the voice's level as it was,
/// so the crowd starts at `sampleLevel` until a stand is heard.
///
/// With two listeners (a split screen) each stand is heard from the nearer.
pub fn crowd<const N: usize>(ls: &[Listener; N], stands: &[V3]) {
    if N == 1 {
        return crowd_one(&ls[0], stands);
    }
    let mut near = [(10_000, usize::MAX, 0); 2];
    for (i, &pos) in stands.iter().enumerate() {
        let mut best = (10_000, 0);
        for (j, l) in ls.iter().enumerate() {
            let d = distance(l, pos);
            if d.iter().any(|c| c.unsigned_abs() >= 10_000) {
                continue;
            }
            let mag = crate::psx::magnitude(d);
            if mag < best.0 {
                best = (mag, j);
            }
        }
        let (mag, j) = best;
        if mag < near[0].0 {
            if near[0].1 != usize::MAX {
                near[1] = near[0];
            }
            near[0] = (mag, i, j);
        } else if mag < near[1].0 {
            near[1] = (mag, i, j);
        }
    }
    let st = state();
    for (k, &(mag, i, j)) in near.iter().enumerate() {
        if i == usize::MAX || mag >= 8192 {
            st.crowd[k] = (0, 0);
        } else {
            let (_, _, a) = bearing(&ls[j], stands[i]);
            let (lv, rv) = panned((0x2FFF - mag * 4).max(0), a);
            if lv > 0 && rv > 0 {
                st.crowd[k] = (lv, rv);
            }
        }
        let (lv, rv) = st.crowd[k];
        set_loop_spu(loops::CROWD + k as u8, lv, rv, 0x800);
    }
}

/// With two listeners (a split screen) each ship is heard from the nearer.
pub fn remote_engines<const N: usize>(ls: &[Listener; N], ship: impl Fn(usize) -> Option<(V3, V3)>) {
    if N == 1 {
        return remote_engines_one(&ls[0], ship);
    }
    let mut near = [(14_000, usize::MAX, 0); 2];
    for i in 0..crate::ship::SHIPS {
        let Some((pos, _)) = ship(i) else { continue };
        // The distance alone picks the two (the bearing is for those only).
        let mut best = (14_000, 0);
        for (j, l) in ls.iter().enumerate() {
            let d = distance(l, pos);
            if d.iter().any(|c| c.unsigned_abs() >= 14_000) {
                continue;
            }
            let mag = crate::psx::magnitude(d);
            if mag < best.0 {
                best = (mag, j);
            }
        }
        let (mag, j) = best;
        if mag < near[0].0 {
            if near[0].1 != usize::MAX {
                near[1] = near[0];
            }
            near[0] = (mag, i, j);
        } else if mag < near[1].0 {
            near[1] = (mag, i, j);
        }
    }
    for (k, &(_, i, j)) in near.iter().enumerate() {
        let voice = loops::REMOTE + k as u8;
        if i == usize::MAX {
            set_volume(voice, 0, 0, 0x800);
            continue;
        }
        let l = &ls[j];
        let Some((pos, vel)) = ship(i) else { continue };
        let (mag, d, a) = bearing(l, pos);
        let v = if mag > 1000 { (0x2FFF - ((mag - 1000) << 2)).max(0) } else { 0x2FFF };
        let (lv, rv) = panned(v, a);
        set_volume(voice, lv, rv, engine_pitch(l, vel, d, mag));
    }
}

fn loop_voice(i: u8) -> Voice {
    Voice::new(state().owner.latest[LOOP_PROGRAMS[i as usize] as usize])
}

fn start_loop(i: u8, level: i32) {
    let st = state();
    let program = LOOP_PROGRAMS[i as usize];
    let sample = st.samples[LOOP_SAMPLES[i as usize] as usize];
    let Some(channel) = st.owner.play(program, 0, -1) else { return; };
    if st.preview_channel == channel { st.preview_channel = 0xFF; }
    let voice = Voice::new(channel);
    voice.configure_sample(sample.addr(), sample.sample_rate_hz(), Volume::SILENCE, Adsr::sample());
    Voice::start(voice.mask());
    voice_levels(channel, level, level, false);
}

/// Crowd is acquired first by Racectrl, then GeneralStartProcs acquires
/// remote aliases, rumble/intake/thrust/own/turbulence in native order.
/// Shield and tractor acquire a shared channel only when actually started.
pub fn start_loops<const SPLIT: bool>() {
    let st = state();
    if !st.ready { return; }
    st.owner.stop_all();
    st.preview_channel = 0xFF;
    st.paused = None;
    st.shield_on = [false; 2];
    st.droid = [0xFF; 2];
    st.split = SPLIT;
    st.note_clock = psx_rt::interrupts::vblank_count();
    Voice::release(0x00fffffe);
    start_loop(loops::CROWD, SAMPLE_LEVEL);
    start_loop(loops::CROWD + 1, SAMPLE_LEVEL);
    for i in [loops::REMOTE, loops::REMOTE + 1, loops::RUMBLE, loops::INTAKE,
              loops::THRUST, loops::OWN, loops::TURBULENCE] { start_loop(i, 0); }
    state().crowd = [(SAMPLE_LEVEL, SAMPLE_LEVEL); 2];
}

/// Local second human shares the pool using explicit separate identities.
#[optimize(size)]
pub fn start_split_loops() {
    start_loops::<true>();
    for i in [SECOND.rumble, SECOND.intake, SECOND.thrust, SECOND.own, SECOND.turbulence] {
        start_loop(i, 0);
    }
}

/// The original's `sampleLevel` (8190 of 0x3FFF, measured on the PAL disc):
/// `PlayNote` keys a sound at it, the placed sounds scale by it (of 32768)
/// and `SetVolume` by it (of 0x3FFF).
const SAMPLE_LEVEL: i32 = 8190;

/// A loop's volume and pitch through the original's `SetVolume`, as the PAL
/// disc has it (the PC port's source drops the scaling): each side clamped
/// to 0x3FFF, then scaled by `sampleLevel` of 0x3FFF, so the engines play
/// at half the level their formulas give.
pub fn set_volume(i: u8, l: i32, r: i32, pitch: i32) {
    let s = |v: i32| v.min(0x3FFF) * SAMPLE_LEVEL / 0x3FFF;
    set_loop_spu(i, s(l), s(r), pitch);
}

/// A loop's left and right volume (0..0x3FFF) and SPU pitch (0x1000 is
/// 44.1 kHz), as the original sets them.
pub fn set_loop_spu(i: u8, l: i32, r: i32, pitch: i32) {
    if !state().ready {
        return;
    }
    if i == FIRST.shield || i == SECOND.shield {
        let seat = usize::from(i == SECOND.shield);
        let on = l != 0 || r != 0;
        let was = state().shield_on[seat];
        if on != was {
            state().shield_on[seat] = on;
            if on { start_loop(i, 0); }
            else { state().owner.kill(LOOP_PROGRAMS[i as usize]); }
        }
        if !on { return; } // native KillNote fades the held channel
    }
    let channel = state().owner.latest[LOOP_PROGRAMS[i as usize] as usize];
    voice_levels(channel, l, r, false);
    Voice::new(channel).set_pitch(Pitch::raw(pitch.clamp(1, 0x3FFF) as u16));
}

/// Legacy port levels survive old cards/defaults until the native slider is used.
pub fn apply_options(p: &crate::progress::Progress) {
    if p.audio_balance <= crate::rate::AUDIO_SLIDER_RANGE {
        unsafe { NATIVE_SAMPLE_LEVEL = crate::rate::audio_sample_level(p.audio_balance); NATIVE_BALANCE = true; }
        state().shot_level = SAMPLE_LEVEL;
    } else { set_level(p.sfx); }
}

/// MenuSelector reserves SHIELDS on entry, even before the slider is moved.
pub fn menu_preview_begin() {
    if !state().ready { return; }
    start_loop(FIRST.shield, SAMPLE_LEVEL);
    state().preview_channel = state().owner.latest[15];
}

/// MusicVSfx writes the latest program channel, including allocation failure.
/// Release mutes it; the indefinite reservation survives until menu exit.
pub fn menu_preview_volume(level: i32) {
    if state().ready {
        let channel = state().owner.latest[15];
        voice_levels(channel, level, level, false);
    }
}

pub fn menu_preview_end() {
    if state().ready { state().owner.kill(15); }
}

/// Confirmation commits sampleLevel and resets the native channel volumes.
pub fn menu_audio_confirm(p: &crate::progress::Progress) {
    menu_preview_end();
    apply_options(p);
    if state().ready && p.audio_balance <= crate::rate::AUDIO_SLIDER_RANGE {
        state().preview_channel = 0xFF;
        for channel in 1..24 { voice_levels(channel, SAMPLE_LEVEL, SAMPLE_LEVEL, false); }
    }
}

/// The audio page's navigation/CD-selection note is priority1, duration2.
pub fn menu_audio_move() {
    let st = state();
    if !st.ready { return; }
    let Some(channel) = st.owner.play(sfx::MENU_MOVE, 1, crate::rate::NOTE_AUDIO_MOVE) else { return; };
    if st.preview_channel == channel { st.preview_channel = 0xFF; }
    OneShot::new(st.samples[sfx::MENU_MOVE as usize], Volume::MAX)
        .with_pitch(Pitch::raw(rate_pitch(sfx::MENU_MOVE) as u16)).play(Voice::new(channel));
    voice_levels(channel, st.shot_level, st.shot_level, false);
}

/// PAL pause entry saves the owner levels without advancing duration;
/// subsequent updates fade all 23 channels by 1/8 and advance finite notes.
pub fn pause_fade<const SPLIT: bool>(steps: u32) {
    if !state().ready { return; }
    if state().paused.is_none() { update_notes(true); return; }
    for _ in 0..steps { update_notes(true); }
}

/// Native resume restores levels once, without advancing note duration.
pub fn pause_end<const SPLIT: bool>() {
    if state().paused.is_some() {
        update_notes(false);
        state().note_clock = psx_rt::interrupts::vblank_count();
    }
}

/// Stops every sound: the race is over.
pub fn stop_all() {
    let st = state();
    if !st.ready {
        return;
    }
    reverb_stop();
    spu::set_main_volume(Volume::MAX, Volume::MAX);
    st.shot_level = if unsafe { NATIVE_BALANCE } { SAMPLE_LEVEL } else { 0x3FFF };
    st.preview_channel = 0xFF;
    st.paused = None;
    st.in_race = false;
    st.note_clock = psx_rt::interrupts::vblank_count();
    st.owner.stop_all();
    st.levels = [[0; 2]; 24];
    st.shield_on = [false; 2];
    Voice::release(0x00fffffe);
    st.queued = 0;
    st.split = false;
}

/// The rescue droid's loop (`DROID.C`): the tractor beam, heard as-is,
/// keyed off by `Off`.
pub fn droid<const SPLIT: bool>(sound: crate::droid::Sound) {
    droid_loop(0, sound);
}

/// [`droid`] for a split screen's second human's droid.
pub fn second_droid(sound: crate::droid::Sound) {
    droid_loop(1, sound);
}

#[inline(always)]
fn droid_loop(k: usize, sound: crate::droid::Sound) {
    use crate::droid::Sound;
    let st = state();
    if !st.ready {
        return;
    }
    let i = if k == 0 { loops::DROID } else { loops::DROID2 };
    match sound {
        Sound::None => return,
        Sound::Off => {
            st.owner.kill(LOOP_PROGRAMS[i as usize]);
            st.droid[k] = 0xFF;
        }
        Sound::Tractor => {
            st.droid[k] = sfx::TRACTOR;
            start_loop(i, st.shot_level);
        }
    }
}

/// The original's reverb (`SOUND.C`): the SDK's Hall preset over every
/// voice and the CD audio, its work area the top 0xADE0 bytes of SPU RAM.
const REVERB_AREA: ReverbArea = ReverbArea::top_of_ram(ReverbPreset::HALL.work_bytes);

fn reverb_depth(d: i16) {
    spu::set_reverb_depth(d);
}

/// Turns the reverb on for a race, at depth 2000 (the original's start and
/// restart depth). Skipped if the sound bank reaches its work area.
/// The race mix: the original's voice and CD levels and reverb, with the
/// SPU's main volume at full scale as in the menus. The original sets 5134
/// (of 0x3FFF) here, 10.1 dB under its own menus, which on the console
/// played races 7 to 9 dB under the other games on the disc (2026-11-25).
/// Main volume scales music and effects together, so their balance is the
/// original's.
pub fn race_start<const SPLIT: bool>() {
    let st = state();
    if st.ready {
        st.in_race = true;
        spu::set_main_volume(Volume::MAX, Volume::MAX);
        // `PlayNote` keys every one-shot at `sampleLevel` (the PC port's
        // source says 0x3FFF).
        st.shot_level = SAMPLE_LEVEL;
    }
    reverb_start();
}

fn reverb_start() {
    let st = state();
    if !st.ready || !st.reverb_fits {
        return;
    }
    if let Some(spu) = st.spu.as_mut() {
        if spu.start_reverb(REVERB_AREA, &ReverbPreset::HALL, ReverbInput::ALL_VOICES_AND_CD, 2000).is_ok() {
            st.reverb_depth = 2000;
        }
    }
}

/// Once a step: the reverb deepens by 1000 a step toward 4571 per face of
/// the camera's section where it has more than four (a tunnel's walls and
/// roof), and eases back by 1000 toward 2000 elsewhere. The depth is a
/// 16-bit value; past seven faces it wraps, as the original's does.
pub fn reverb_step<const SPLIT: bool>(faces: i32) {
    let st = state();
    if !st.ready || !st.reverb_fits {
        return;
    }
    let d = st.reverb_depth;
    let next = if faces > 4 {
        if (d as i32) < 4571 * faces {
            d.wrapping_add(1000)
        } else {
            d
        }
    } else if d > 2000 {
        d - 1000
    } else {
        d
    };
    if next != d {
        st.reverb_depth = next;
        reverb_depth(next);
    }
}

/// Turns the reverb off (the race is over).
pub fn reverb_stop() {
    if !state().ready {
        return;
    }
    spu::stop_reverb();
}

// Single player's listener: the bodies the game had before the split
// screen's second listener, so one listener costs what it did.

#[inline(always)]
fn listen_one(l: &Listener) {
    let st = state();
    // The droid's tractor beam, a `PlayNote`, at the one-shot level.
    if st.ready && st.droid[0] != 0xFF {
        let (lv, rv) = spu_volume(st.shot_level, st.shot_level);
        loop_voice(loops::DROID).set_volume(lv, rv);
    }
    let queued = core::mem::take(&mut st.queued);
    for i in 0..queued {
        let (s, pos, adjust) = state().queue[i];
        let (lv, rv) = placed(l, pos);
        directional_note(s, lv, rv, adjust);
    }
}

#[inline(always)]
fn crowd_one(l: &Listener, stands: &[V3]) {
    let mut near = [(10_000, usize::MAX); 2];
    for (i, &pos) in stands.iter().enumerate() {
        let d = distance(l, pos);
        if d.iter().any(|c| c.unsigned_abs() >= 10_000) {
            continue;
        }
        let mag = crate::psx::magnitude(d);
        if mag < near[0].0 {
            if near[0].1 != usize::MAX {
                near[1] = near[0];
            }
            near[0] = (mag, i);
        } else if mag < near[1].0 {
            near[1] = (mag, i);
        }
    }
    let st = state();
    for (k, &(mag, i)) in near.iter().enumerate() {
        if i == usize::MAX || mag >= 8192 {
            st.crowd[k] = (0, 0);
        } else {
            let (_, _, a) = bearing(l, stands[i]);
            let (lv, rv) = panned((0x2FFF - mag * 4).max(0), a);
            if lv > 0 && rv > 0 {
                st.crowd[k] = (lv, rv);
            }
        }
        let (lv, rv) = st.crowd[k];
        set_loop_spu(loops::CROWD + k as u8, lv, rv, 0x800);
    }
}

#[inline(always)]
fn remote_engines_one(l: &Listener, ship: impl Fn(usize) -> Option<(V3, V3)>) {
    let mut near = [(14_000, usize::MAX); 2];
    for i in 0..crate::ship::SHIPS {
        let Some((pos, _)) = ship(i) else { continue };
        // The distance alone picks the two (the bearing is for those only).
        let d = distance(l, pos);
        if d.iter().any(|c| c.unsigned_abs() >= 14_000) {
            continue;
        }
        let mag = crate::psx::magnitude(d);
        if mag < near[0].0 {
            if near[0].1 != usize::MAX {
                near[1] = near[0];
            }
            near[0] = (mag, i);
        } else if mag < near[1].0 {
            near[1] = (mag, i);
        }
    }
    for (k, &(_, i)) in near.iter().enumerate() {
        let voice = loops::REMOTE + k as u8;
        if i == usize::MAX {
            set_volume(voice, 0, 0, 0x800);
            continue;
        }
        let Some((pos, vel)) = ship(i) else { continue };
        let (mag, d, a) = bearing(l, pos);
        let v = if mag > 1000 { (0x2FFF - ((mag - 1000) << 2)).max(0) } else { 0x2FFF };
        let (lv, rv) = panned(v, a);
        set_volume(voice, lv, rv, engine_pitch(l, vel, d, mag));
    }
}

#[cfg(test)]
pub(crate) fn take_contact_test_queue() -> std::vec::Vec<(u8, V3, Option<i32>)> {
    let st = state();
    let events = st.queue[..st.queued].to_vec();
    st.queued = 0;
    events
}
