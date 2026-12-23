//! Original integer frame-rate configuration. The default ships NTSC at
//! 60 vblanks and 30 simulation steps per second. `pal` selects the retail
//! European literals at 50 vblanks and 25 simulation steps per second.
//! PAL literals are selected explicitly rather than rounded NTSC timers.

pub const PAL: bool = cfg!(feature = "pal");
pub const fn literal(ntsc: i32, pal: i32) -> i32 {
    if PAL { pal } else { ntsc }
}
pub const FR60: i32 = literal(60, 50);
pub const STEPS_PER_SECOND: i32 = FR60 / 2;
pub const THRUST_RATE: i32 = literal(16, 19);
pub const THRUST_FALLOFF: i32 = literal(8, 10);
// Native SetBrake steps by 38 on PAL (SCES_000.10 8005bde4, 8005bdf8, 8005be54,
// 8005be68) and by 32 on the US disc (SCUS_943.01 8005ab90, 8005aba4, 8005abec,
// 8005ac00). The US ramp has no lower clamp: multiples of 32 never go below 0.
pub const BRAKE_RATE: i32 = literal(32, 38);
pub const PITCH: i32 = literal(30, 36);
pub const FLY_PITCH: i32 = literal(50, 60);
pub const STALL_DELAY: i32 = literal(90, 75);
// MAIN expires the title after TOut * FR30 native loops, TOut being 30 the first
// time and 5 after a demonstration. SCUS_943.01 8001987c..80019884 multiplies by
// 30 (PAL 80019870..8001987c by 25), the 5 and 30 loaded at 80019874/80019878
// (PAL 80019868/8001986c), so the retail wait is 900 loops of two video blanks.
// A headless run of the US disc agrees: the title loop flips the display every
// second tick from route tick 5343 to 7139, 1796 blanks, then leaves for the
// demonstration. This replaces the port's earlier 1860.
pub const TITLE_INITIAL: u32 = 30 * FR60 as u32;
pub const TITLE_REPEAT: u32 = 5 * FR60 as u32;
// MAIN ignores the pad until loop 11 on both discs: SCES_000.10 80019888 and
// SCUS_943.01 80019890 both test `slti s0, 11` before the START check. The
// count is in title() iterations; a native loop is two video blanks, and the
// port's iteration is not shown to span the same time.
pub const TITLE_INPUT_SUPPRESSED_LOOPS: u32 = 10;
// MenuControl counts menu loops with no button down and starts over at any
// button, held or new: it leaves at 750 (SCES_000.10 80049eec) or 900
// (SCUS_943.01 80048dd8), 30 s at 25/30 loops a second. The caller then shows
// the title again, whose own wait leads to a demonstration. A headless run of
// the US disc: menus from route tick 6090 to 7886, title again at 8141, the
// next demonstration's race init at 11020.
pub const MENU_IDLE: u32 = 30 * FR60 as u32;
// The attract-credits branch (one demonstration in five) stores 2250 simulation
// steps on PAL (SCES_000.10 8003b424) but 1600 on the US disc (SCUS_943.01
// 8003a358, `ori v0,zero,0x640`): the US roster has 20 groups against 23 and
// scrolls from CREDITS_ORIGIN, not from the PC source's 75 * 30.
pub const CREDITS_STEPS: u32 = literal(1600, 2250) as u32;
/// ShowCredits subtracts this from the remaining steps to place the roster:
/// `addiu s0, a0, -1850` at SCES_000.10 80061c6c, `-1200` at SCUS_943.01 80060430.
pub const CREDITS_ORIGIN: i32 = literal(1200, 1850);
// Ordinary demonstrations run 750 completed callbacks on PAL (SCES_000.10
// 8003ba40, 8003b414) and 900 on the US disc (SCUS_943.01 8003a950, 8003a348),
// both 30 s at the region's step rate.
pub const DEMO_STEPS: u32 = 30 * STEPS_PER_SECOND as u32;
/// HUD.C starts this counter at the local owner's finish. Nonchampionship
/// single-player results wait 300 race loops; championship waits one.
/// Neither retail executable holds a 300 stored into attractDelay (the only
/// `ori 0x12c` sites are unrelated), so both counts remain the PC source's.
pub const POST_SINGLE_STEPS: i32 = 300;
pub const POST_CHAMP_STEPS: i32 = 1;

// Original SOUND/COLLIDE/WEAPON call counts, shared by both regions: PlayNote
// (SCES_000.10 8003f2fc, SCUS_943.01 8003e1e0) has 83 call sites in each
// executable and the immediate (voice, priority, duration) arguments of those
// sites are the same multiset. The clock remains 30Hz NTSC/25Hz PAL, not PAL
// timing imposed on shipping. Duration counts are UpdateNotes calls.
pub const NOTE_MENU: i16 = 20;
pub const NOTE_CONTACT: i16 = 30;
pub const NOTE_EXPLOSION: i16 = 40;
pub const NOTE_FIRE: i16 = 50;
pub const NOTE_MINE: i16 = 10;
pub const NOTE_WARNING: i16 = 70;
pub const NOTE_COUNTDOWN: i16 = 30;
pub const NOTE_TURBO: i16 = 100;
pub const NOTE_VIDEO_BLANKS: u32 = 2;

/// Native MenuPlayPad's 32 menu-callback delay after a preset edge: stored at
/// SCES_000.10 800536ac, 80053700, 80053c40, 80053c94 and at the matching
/// SCUS_943.01 8005251c, 80052570, 80052ab0, 80052b04 (`ori v0,zero,0x20`).
pub const PAD_PRESET_COOLDOWN: u8 = 32;

pub const TIME_INITIAL: i32 = literal(200, 166);
pub const TIME_THREE: i32 = literal(150, 125);
pub const TIME_RACE_VIEW: i32 = 100;
pub const TIME_TWO: i32 = literal(100, 83);
pub const TIME_ONE: i32 = literal(50, 41);
pub const TIME_GO: i32 = 0;
pub const TIME_JUST_FRONT: i32 = literal(150, 125);
pub const TIME_JUST_BEHIND: i32 = literal(200, 166);
pub const TIME_IN_SIGHT: i32 = literal(200, 83);
pub const MINE_DURATION: i32 = literal(450, 350);
pub const ROCKET_DURATION: i32 = literal(200, 150);
pub const MISSILE_DURATION: i32 = literal(200, 150);
pub const EBOLT_DURATION: i32 = literal(140, 100);
pub const SHIELD_DURATION: i32 = literal(200, 150);
pub const REV_CON_DURATION: i32 = literal(60, 50);
pub const SPECIAL_DURATION: i32 = literal(400, 300);
pub const WEAPON_DELAY: i32 = literal(40, 33);

/// CONTROL2.C normalizes last frame's angular rate before each speed
/// product. Keep the NTSC identity branch and signed division order.
pub const fn speed_bleed_rate(previous: i32) -> i32 {
    if PAL { previous * 50 / 60 } else { previous }
}

/// HUD clock conversion, with the default's integer `/ 3` preserved.
pub const fn clock_tenths(steps: i32) -> u32 {
    let steps = if steps > 0 { steps as u32 } else { 0 };
    if PAL { steps * 2 / 5 } else { steps / 3 }
}

/// Card version 3 and cooked starting tables keep canonical 30 Hz steps.
/// Convert a newly earned runtime time once, before record comparison/store.
pub const fn record_steps(steps: u32) -> u32 {
    if PAL {
        // floor(6s / 5) = 6 floor(s / 5) + floor(6 (s mod 5) / 5), saturating.
        let whole = match (steps / 5).checked_mul(6) { Some(whole) => whole, None => return u32::MAX };
        whole.saturating_add((steps % 5) * 6 / 5)
    } else { steps }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_tracks_real_seconds_and_truncates_tenths() {
        assert_eq!(clock_tenths(-1), 0);
        assert_eq!(clock_tenths(STEPS_PER_SECOND), 10);
        assert_eq!(clock_tenths(STEPS_PER_SECOND * 60), 600);
        assert_eq!(clock_tenths(2), 0);
        assert_eq!(clock_tenths(3), 1);
        assert_eq!(record_steps(STEPS_PER_SECOND as u32), 30);
        assert_eq!(record_steps(STEPS_PER_SECOND as u32 * 60), 1800);
        assert_eq!(record_steps(u32::MAX), u32::MAX);
        for steps in 0..1000 {
            assert_eq!(record_steps(steps) / 3, clock_tenths(steps as i32));
        }
    }

    #[test]
    fn attract_counts_match_each_retail_executable() {
        // SCES_000.10 and SCUS_943.01 as read by tools/ntsc-exe.
        let (credits, origin, demo) = if PAL { (2250, 1850, 750) } else { (1600, 1200, 900) };
        assert_eq!((CREDITS_STEPS, CREDITS_ORIGIN, DEMO_STEPS), (credits, origin, demo));
        // The scroll starts 400 pixels below the top on both discs.
        assert_eq!(CREDITS_STEPS as i32 - CREDITS_ORIGIN, 400);
        assert_eq!(TITLE_INPUT_SUPPRESSED_LOOPS, 10);
        assert_eq!(DEMO_CIRCUITS, &[0, 2, 1]);
    }

    #[test]
    fn rate_literals_and_signed_speed_bleed_order() {
        if PAL {
            assert_eq!(BRAKE_RATE, 38);
            assert_eq!((FR60, THRUST_RATE, THRUST_FALLOFF, PITCH, FLY_PITCH), (50, 19, 10, 36, 60));
            assert_eq!((TIME_INITIAL, TIME_THREE, TIME_TWO, TIME_ONE), (166, 125, 83, 41));
            assert_eq!((TIME_JUST_FRONT, TIME_JUST_BEHIND, TIME_IN_SIGHT), (125, 166, 83));
            assert_eq!((speed_bleed_rate(-1), speed_bleed_rate(-59), speed_bleed_rate(-60)), (0, -49, -50));
            assert_eq!((MINE_DURATION, EBOLT_DURATION, WEAPON_DELAY), (350, 100, 33));
        } else {
            assert_eq!(BRAKE_RATE, 32);
            assert_eq!((FR60, THRUST_RATE, THRUST_FALLOFF, PITCH, FLY_PITCH), (60, 16, 8, 30, 50));
            assert_eq!((TIME_INITIAL, TIME_THREE, TIME_TWO, TIME_ONE), (200, 150, 100, 50));
            assert_eq!((TIME_JUST_FRONT, TIME_JUST_BEHIND, TIME_IN_SIGHT), (150, 200, 200));
            for value in [i32::MIN, -60, -1, 0, 1, 60, i32::MAX] {
                assert_eq!(speed_bleed_rate(value), value);
            }
            assert_eq!((MINE_DURATION, EBOLT_DURATION, WEAPON_DELAY), (450, 140, 40));
        }
        assert_eq!(TIME_RACE_VIEW, 100);
    }
}

/// File-name entry's held-direction counter, not a wall-clock duration. Both
/// discs reload 5 after a character move: SCES_000.10 80051744, 800517bc and
/// SCUS_943.01 800505b4, 8005062c.
pub const CARD_NAME_REPEAT: u8 = 5;

// MAIN picks one of three physical tracks (Altima2, Terramax1, Karbonis4)
// from a BIOS remainder-three draw: SCES_000.10 80019b4c..80019be8 and
// SCUS_943.01 80019b54..80019bf0 are the same code with the same track
// literals, so the US disc has the same three circuits, not six.
pub const DEMO_CIRCUITS: &[usize] = &[0, 2, 1];

/// CycleWeaponGrids advances 32 native angle units per callback on both discs
/// (SCES_000.10 8002df20, SCUS_943.01 8002d490, `addiu v0,v0,32`); the two
/// 241-word functions are otherwise identical, so NTSC colours the pads from
/// the native phase once per 30 Hz callback, as PAL does at 25 Hz.
pub const PICKUP_CYCLE_STEP: i16 = 32;

/// MusicVSfx geometry and gain units, the same code on both discs: the slider
/// range 0xda is loaded at SCES_000.10 8004f0f8 and SCUS_943.01 8004df68.
/// Default/legacy port volumes remain active until the slider is adjusted.
pub const AUDIO_SLIDER_RANGE: u8 = 218;
pub const AUDIO_LEGACY: u8 = 255;
pub const fn audio_sample_level(position: u8) -> i32 { 0x3fff - 75 * position as i32 }
pub const fn audio_cd_level(position: u8) -> i32 { 150 * position as i32 }
pub const NOTE_AUDIO_MOVE: i16 = 2;

/// Gate builds (`gatelock`): the race's presentation is made exact. The race, ending and
/// profiling loops step the simulation once per frame, finish the GPU's work, wait for the
/// next point of an absolute VBlank grid and only then queue the flip, so the frame on screen
/// at a given VBlank is a function of the step count alone, not of how long the build took.
/// Nothing else changes: same renderer, assets and simulation.
#[cfg(feature = "gatelock")]
pub mod gate {
    use psx_rt::interrupts;

    /// VBlanks per frame. A frame that needs more ends on the next grid point after it.
    pub const PERIOD: u32 = 4;

    /// Simulation steps run since the race began; the gates wait on it.
    pub static mut RACE_STEPS: u32 = 0;
    static mut NEXT: u32 = 0;
    static mut ACTIVE: bool = false;

    /// The race loop starts: step zero, and the grid starts at the next point.
    pub fn begin_race() {
        // SAFETY: single-threaded; only the race loop and the flip path touch these.
        unsafe {
            core::ptr::write_volatile(core::ptr::addr_of_mut!(RACE_STEPS), 0);
            core::ptr::write_volatile(core::ptr::addr_of_mut!(ACTIVE), true);
            core::ptr::write_volatile(core::ptr::addr_of_mut!(NEXT), (interrupts::vblank_count() / PERIOD + 1) * PERIOD);
        }
    }

    /// Frames the title screen has begun; the gate waits on it. The title's effects take their
    /// time from it (`title_t`), not from the VBlank count, so a title frame is a function of
    /// this counter alone.
    pub static mut TITLE_FRAMES: u32 = 0;

    /// Held while the title loop runs: the grid (and the grid-locked flip) is on, and ends when
    /// the title returns, so every other screen presents as it always did.
    pub struct Grid;

    impl Grid {
        /// The title loop starts.
        pub fn begin_title() -> Grid {
            // SAFETY: as for begin_race.
            unsafe {
                core::ptr::write_volatile(core::ptr::addr_of_mut!(TITLE_FRAMES), 0);
                core::ptr::write_volatile(core::ptr::addr_of_mut!(NEXT), (interrupts::vblank_count() / PERIOD + 1) * PERIOD);
                core::ptr::write_volatile(core::ptr::addr_of_mut!(ACTIVE), true);
            }
            Grid
        }
    }

    impl Drop for Grid {
        fn drop(&mut self) {
            end_race();
        }
    }

    /// The title's time for the frame being drawn: its index times the frame period.
    pub fn title_t() -> u32 {
        // SAFETY: as for begin_race.
        unsafe {
            let frames = core::ptr::read_volatile(core::ptr::addr_of!(TITLE_FRAMES)).wrapping_add(1);
            core::ptr::write_volatile(core::ptr::addr_of_mut!(TITLE_FRAMES), frames);
            (frames - 1).wrapping_mul(PERIOD)
        }
    }

    /// The race loop has returned: menus and loads present as they always do.
    pub fn end_race() {
        // SAFETY: as for begin_race.
        unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(ACTIVE), false) };
    }

    /// One simulation step has run.
    #[inline(always)]
    pub fn count() {
        // SAFETY: as for begin_race.
        unsafe { core::ptr::write_volatile(core::ptr::addr_of_mut!(RACE_STEPS), core::ptr::read_volatile(core::ptr::addr_of!(RACE_STEPS)).wrapping_add(1)) };
    }

    /// Before a frame's list is handed to the presenter: the grid point has come, so the frame
    /// is kicked there and shown at the next VBlank once drawn.
    pub fn before_submit() {
        // SAFETY: as for begin_race.
        if !unsafe { core::ptr::read_volatile(core::ptr::addr_of!(ACTIVE)) } {
            return;
        }
        // SAFETY: as for begin_race.
        unsafe {
            let next = core::ptr::read_volatile(core::ptr::addr_of!(NEXT));
            while interrupts::vblank_count().wrapping_sub(next) >= 0x8000_0000 {}
            let now = interrupts::vblank_count();
            let following = next.wrapping_add(PERIOD);
            let following = if following.wrapping_sub(now) >= 0x8000_0000 || following == now { (now / PERIOD + 1) * PERIOD } else { following };
            core::ptr::write_volatile(core::ptr::addr_of_mut!(NEXT), following);
        }
    }
}

/// The race clock's time. Ship and gate builds: the VBlank count. Speed builds (`pollstep`,
/// never shipped): the race loop's own frame count, so the race steps on every second frame,
/// one pad poll each, however long each frame took to draw. A poll-bound tape then replays the
/// same race on any binary of the same game logic, while every frame still presents as soon as
/// it is drawn: the speed window compares drawing cost and slow frames over the same scenes.
/// A macro whose debug lines collapse to the call site, so the ship build's code and the lines
/// its PGO profile and link layout bind to are the ones a plain `vblank_count()` call gave.
#[collapse_debuginfo(yes)]
macro_rules! race_time {
    ($race_frame:expr) => {
        if cfg!(feature = "pollstep") { $race_frame } else { psx_rt::interrupts::vblank_count() }
    };
}
#[allow(unused_imports)]
pub(crate) use race_time;

#[cfg(all(feature = "pollstep", feature = "gatelock"))]
compile_error!("pollstep and gatelock are separate test builds");
#[cfg(all(feature = "latedraw", not(feature = "gatelock")))]
compile_error!("latedraw is a gate build: build it with --features gatelock,latedraw");

/// The interpolation phase a race frame draws at. Ship, gate and speed builds: the clock's.
/// Late-draw gate builds (`latedraw`): every second step's frame draws as if it had started
/// one VBlank after the step fell due (phase one half), with the step's second half still
/// pending, which is what a console frame that misses its VBlank does. The gate then sees the
/// frame that once drew ships 0..5 half a step ahead of the camera (the 15 Hz ship flicker).
#[inline(always)]
pub fn late_phase(stepped: bool, phase: i32) -> i32 {
    #[cfg(feature = "latedraw")]
    {
        // SAFETY: single-threaded read of the gate's step count.
        let steps = unsafe { core::ptr::read_volatile(core::ptr::addr_of!(gate::RACE_STEPS)) };
        if stepped && steps & 1 == 1 {
            return 2048;
        }
    }
    let _ = stepped;
    phase
}
