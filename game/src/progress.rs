//! What the player has won and the best times, kept on the memory card.
//!
//! As in the original, winning the Venom championship (first in the final
//! table) opens the Rapier class, and winning the Rapier championship opens
//! Firestar, which then also joins the championship. Records are the
//! original's tables: per class, circuit and mode (race or time trial) the
//! five best race times with their pilots' names, and the lap record.

use core::ptr::addr_of_mut;

#[cfg(test)]
extern crate std;
/// Host contracts exercise the production session singleton. All tests that
/// read or write Progress (including card round trips) share this lock.
#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Record index by mode: championship and single races share one table.
pub const RACE: usize = 0;
pub const TIME_TRIAL: usize = 1;

/// Names and times a table keeps.
pub const ENTRIES: usize = 5;

/// One circuit's records for a class and mode: the five best race times,
/// fastest first, with three-letter names (a shorter name ends in 0),
/// and the lap record. Times in 30 Hz steps.
#[derive(Copy, Clone)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub struct Table {
    pub names: [[u8; 3]; ENTRIES],
    pub times: [u32; ENTRIES],
    pub lap: u32,
    /// Native HiScores metadata. Pilot -1 means an older port save did not
    /// record the identity. Position is insertion bookkeeping, not race rank.
    pub pilots: [i8; ENTRIES],
    pub positions: [i16; ENTRIES],
    pub lap_pilot: i8,
}

/// The tables a new game starts with: the original's own, cooked from the
/// user's game executable (host/wo-cook scores.rs) into `BEST_TIMES`.
mod defaults {
    include!("../../data/best_times.rs");
}

/// The original's starting tables, [class][circuit][mode].
pub const fn default_tables() -> [[[Table; 2]; 7]; 2] {
    let mut out = [[[Table { names: [[0; 3]; ENTRIES], times: [0; ENTRIES], lap: 0, pilots: [0; ENTRIES], positions: [0; ENTRIES], lap_pilot: 0 }; 2]; 7]; 2];
    let mut i = 0;
    while i < 28 {
        let (names, times, lap) = defaults::BEST_TIMES[i];
        let (mode, class, circuit) = (i / 14, i % 14 / 7, i % 7);
        let t = &mut out[class][circuit][mode];
        *t = Table { names, times, lap, pilots: [0; ENTRIES], positions: [0; ENTRIES], lap_pilot: 0 };
        i += 1;
    }
    out
}

// `repr(C)`: the gates read the first fields by byte offset (rapier 0,
// firestar 1, music 2, cd_track 3), and the saved format is written field by
// field, so only these first offsets are a contract. Adding fields after
// them leaves the gates alone; reordering rustc's layout used to move them.
#[derive(Copy, Clone)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
#[repr(C)]
pub struct Progress {
    pub rapier: bool,
    pub firestar: bool,
    /// Music and effects volume, 0..=10.
    pub music: u8,
    /// CD TRACK: zero RANDOM, otherwise playlist choice (port manual-save units).
    pub cd_track: u8,
    pub sfx: u8,
    /// Precise native balance; 255 retains the legacy independent levels.
    pub audio_balance: u8,
    /// The view a race starts in after the countdown: the cockpit, as in
    /// the original, or the chase camera.
    pub start_chase: bool,
    /// 2097-style engine trails (Options; see trails.rs).
    pub trails: bool,
    /// MENU FX (Options): true (the default) adds the enhanced animations
    /// (menus/fx.rs), false is the original's menus. Saved inverted, as
    /// trails are, so a save without the bit reads as ENHANCED.
    pub menu_fx: bool,
    /// Two players share the screen side by side (true) or one above the
    /// other.
    pub split_vertical: bool,
    /// The split screen's field of view: 0 the default for the split,
    /// else a step of [`SPLIT_PROJ`] (1 the widest).
    pub split_fov: u8,
    /// The race HUD's text size: 0 the original's (a split screen, which
    /// the original did not have, draws small), 1 small.
    pub hud_size: u8,
    /// The shield's look (`shield::NAMES`; ENERGY unless chosen).
    pub shield_look: u8,
    /// BRIGHTNESS (Options): -BRIGHT_STEPS (darker) to BRIGHT_STEPS
    /// (brighter), 0 the picture as drawn (and no extra GPU work).
    pub brightness: i8,
    /// SCREEN X / SCREEN Y (Options): where the picture sits on the
    /// television, in pixels right and down of centre (-SCREEN_RANGE to
    /// SCREEN_RANGE), moved through the GPU's display range.
    pub screen_x: i8,
    pub screen_y: i8,
    /// CONTROLS: Modern (0), or native digital presets A..H (1..8).
    pub controls: u8,
    /// TEXTURES (Options): false (the default) the remastered texture pack,
    /// true the disc's own textures (cooked as a second copy of every track
    /// and of the menus; see `wo_format::ORIGINAL_TEXTURES`).
    pub original_textures: bool,
    /// UNLOCK ALL (Options): opens the Rapier class and Firestar while it is
    /// on, without touching `rapier` and `firestar`, which keep what the
    /// player has won (so turning it off locks nothing that was earned).
    pub unlock_all: bool,
    /// HUD OFF (Options): the race HUD's gauges and clocks are not drawn.
    pub hud_off: bool,
    /// RANDOM MUSIC (Options): each race starts a song picked at random
    /// (unless CD TRACK has one chosen). Saved inverted, so a save without
    /// the bit reads as on.
    pub random_music: bool,
    /// RUMBLE (Options): DualShock vibration on hits, impacts and boosts.
    pub rumble: bool,
    /// PRESS TO CONTINUE (Options): a track's loading screen waits for X
    /// before the race starts. Off by default.
    pub press_continue: bool,
    /// HIT CONFIRMATION (Options): a sound and a marker when your weapon
    /// hits a ship.
    pub hit_confirm: bool,
    /// SCREEN SHAKE (Options): 0 the original's, 2 off.
    pub shake_level: u8,
    /// WALL COLLISION (Options): true (the default) answers a wall hit the
    /// way WipEout 2097 does, false is the original's bounce. Saved
    /// inverted, so a save without the bit reads as 2097.
    pub wall_2097: bool,
    pub camera: CameraOptions,
    /// [class][circuit][mode].
    pub records: [[[Table; 2]; 7]; 2],
}

/// Default levels: full music, effects at the PC rewrite's default 0.6.
pub const MUSIC_DEFAULT: u8 = 10;
pub const SFX_DEFAULT: u8 = 6;
/// Trails are on unless a build sets `WO_TRAILS_OFF` (profiling builds
/// compare against images without them).
pub const TRAILS_DEFAULT: bool = option_env!("WO_TRAILS_OFF").is_none();

/// The remastered textures are on unless a test build sets
/// `WO_TEXTURES_ORIGINAL` (frames of both, without driving the options).
pub const TEXTURES_ORIGINAL_DEFAULT: bool = option_env!("WO_TEXTURES_ORIGINAL").is_some();

/// The wall collision answers like WipEout 2097's unless a test build sets
/// `WO_WALL_ORIGINAL` (the goldens of the original's behaviour, without
/// driving the options).
pub const WALL_2097_DEFAULT: bool = option_env!("WO_WALL_ORIGINAL").is_none();

/// The split screen's field of view steps, as projection distances from
/// the widest (single player's 160) to the narrowest.
pub const SPLIT_PROJ: [u16; 5] = [160, 176, 192, 208, 224];

/// The default projection for a split: 208 one above the other (Manny's
/// choice from frames, 2026-10-02), single player's 160 side by side.
pub const fn split_default(vertical: bool) -> u16 {
    if vertical { 160 } else { 208 }
}

/// The projection distance the split screen draws with.
pub fn split_proj(p: &Progress) -> u16 {
    match p.split_fov {
        0 => split_default(p.split_vertical),
        n => SPLIT_PROJ[(n as usize - 1).min(SPLIT_PROJ.len() - 1)],
    }
}

/// Whether the race HUD uses the small text: each line one cut smaller of
/// the original's own font (16 to 12, 12 to 8). A split screen always
/// uses it; single player does when HUD SIZE says SMALL.
pub fn hud_small(p: &Progress, split: bool) -> bool {
    split || p.hud_size != 0
}

/// Brightness steps either side of the picture as drawn, and the
/// screen position's reach either side of centre, in pixels.
pub const BRIGHT_STEPS: i8 = psx_display::Brightness::STEP_COUNT;
pub const SCREEN_RANGE: i8 = 16;

static mut PROGRESS: Progress = Progress {
    rapier: false,
    firestar: false,
    music: MUSIC_DEFAULT,
    cd_track: 0,
    sfx: SFX_DEFAULT,
    audio_balance: crate::rate::AUDIO_LEGACY,
    start_chase: false,
    trails: TRAILS_DEFAULT,
    menu_fx: true,
    split_vertical: false,
    split_fov: 0,
    hud_size: 0,
    shield_look: crate::shield::DEFAULT,
    brightness: 0,
    screen_x: 0,
    screen_y: 0,
    controls: crate::controls::MODERN,
    original_textures: TEXTURES_ORIGINAL_DEFAULT,
    unlock_all: false,
    hud_off: false,
    random_music: true,
    rumble: true,
    press_continue: true,
    hit_confirm: true,
    shake_level: 0,
    wall_2097: WALL_2097_DEFAULT,
    camera: CameraOptions::DEFAULT,
    records: default_tables(),
};

/// Single-player horizontal field of view and shared chase offset.
/// A tagged byte distinguishes the retired distance slider in early saves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraOptions {
    pub distance: u8,
    pub fov: u8,
}

impl CameraOptions {
    pub const DEFAULT: Self = Self { distance: 1, fov: 0 };

    pub fn chase(self) -> i32 {
        896 + self.distance as i32 * 128
    }

    pub fn projection(self) -> u16 {
        [160, 178, 190][self.fov as usize]
    }

    pub fn encode(self) -> u8 {
        if self == Self::DEFAULT { 0 } else { 0xa0 | (self.distance << 2) | self.fov }
    }

    pub fn decode(byte: u8) -> Self {
        let distance = (byte >> 2) & 7;
        let fov = byte & 3;
        if byte & 0xe0 == 0xa0 && distance <= 3 && fov <= 2 {
            Self { distance, fov }
        } else {
            Self::DEFAULT
        }
    }
}

pub fn get() -> Progress {
    // SAFETY: single-threaded.
    unsafe { *addr_of_mut!(PROGRESS) }
}

/// CD TRACK preference, without copying the score tables.
pub fn cd_track() -> u8 {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(PROGRESS)).cd_track }
}

/// Session preference only; card writes still belong to explicit SAVE.
pub fn set_cd_track(choice: u8) {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(PROGRESS)).cd_track = choice };
}

pub fn race_projection() -> u16 {
    // SAFETY: single-threaded, called after a pause-menu change.
    unsafe { (*addr_of_mut!(PROGRESS)).camera.projection() }
}

/// The shield's look, read every frame without copying the progress.
pub fn shield_look() -> u8 {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(PROGRESS)).shield_look }
}

/// Whether the Rapier class is open: won, or UNLOCK ALL.
pub fn rapier_open() -> bool {
    // SAFETY: single-threaded.
    let p = unsafe { &*addr_of_mut!(PROGRESS) };
    p.rapier || p.unlock_all
}

/// Whether Firestar (the seventh circuit) is open: won, or UNLOCK ALL.
pub fn firestar_open() -> bool {
    // SAFETY: single-threaded.
    let p = unsafe { &*addr_of_mut!(PROGRESS) };
    p.firestar || p.unlock_all
}

/// Whether HUD OFF hides the race HUD, read every frame without copying the
/// records.
pub fn hud_off() -> bool {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(PROGRESS)).hud_off }
}

/// RUMBLE, read every frame.
pub fn rumble() -> bool {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(PROGRESS)).rumble }
}

/// The settings a race frame looks at, read once when a race starts and
/// again when the pause menu changes one (play.rs keeps them in a local, so
/// a frame with every one off makes no read of the progress): bits for
/// RUMBLE or HIT CONFIRMATION on (the events pass runs), HUD OFF, and HIT
/// CONFIRMATION (the marker).
pub const RACE_EVENTS: u8 = 1;
pub const RACE_HUD_OFF: u8 = 2;
pub const RACE_HIT_MARKER: u8 = 4;

pub fn race_flags() -> u8 {
    // SAFETY: single-threaded.
    let p = unsafe { &*addr_of_mut!(PROGRESS) };
    (p.rumble | p.hit_confirm) as u8 * RACE_EVENTS | p.hud_off as u8 * RACE_HUD_OFF | p.hit_confirm as u8 * RACE_HIT_MARKER
}

/// HIT CONFIRMATION, read every frame.
pub fn hit_confirm() -> bool {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(PROGRESS)).hit_confirm }
}

/// A screen shake of `steps` (the camera's counter) as SCREEN SHAKE has it:
/// the original's or none.
pub fn shaken(steps: i32) -> i32 {
    // SAFETY: single-threaded.
    match unsafe { (*addr_of_mut!(PROGRESS)).shake_level } {
        0 => steps,
        _ => 0,
    }
}

/// Whether the trails option is on, without copying the records.
pub fn trails() -> bool {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(PROGRESS)).trails }
}

pub fn set(p: Progress) {
    // SAFETY: single-threaded.
    unsafe { *addr_of_mut!(PROGRESS) = p };
}

/// What a finished race beat.
#[derive(Copy, Clone, Default)]
pub struct Beaten {
    /// Its time places in the table (its name is still to be entered).
    pub race: bool,
    /// Its best lap is the new lap record (already kept).
    pub lap: bool,
}

/// Whether a finished race's time would place in the table.
pub fn places(class: usize, circuit: usize, mode: usize, race: u32) -> bool {
    let race = crate::rate::record_steps(race);
    race > 0 && race < table(class, circuit, mode).times[ENTRIES - 1]
}

/// Enters a lap as the lap record if it beats it, and says whether it did.
/// The original checks every lap as it is completed (HUD.C calling
/// HISCORES.C `CheckLapRecord`), so a record stands even if the race is
/// never finished.
pub fn lap(class: usize, circuit: usize, mode: usize, lap: u32, pilot: u8) -> bool {
    let lap = crate::rate::record_steps(lap);
    let mut p = get();
    let t = &mut p.records[class.min(1)][circuit.min(6)][mode.min(1)];
    let beaten = lap > 0 && lap < t.lap;
    if beaten {
        t.lap = lap;
        t.lap_pilot = pilot as i8;
        earned(p);
    }
    beaten
}

/// Puts a named time in its place in the table (the slower ones move down
/// and the last drops out); returns its row, if it placed.
pub fn insert(class: usize, circuit: usize, mode: usize, name: [u8; 3], race: u32, pilot: u8) -> Option<usize> {
    let race = crate::rate::record_steps(race);
    let mut p = get();
    let t = &mut p.records[class.min(1)][circuit.min(6)][mode.min(1)];
    let row = t.times.iter().position(|&time| race < time)?;
    if t.positions[row] == -1 {
        // PAL AddEntry2Table writes the pilot only on the vacant-row branch.
        t.pilots[row] = pilot as i8;
    } else {
        for k in (row + 1..ENTRIES).rev() {
            t.times[k] = t.times[k - 1];
            t.names[k] = t.names[k - 1];
            t.positions[k] = t.positions[k - 1];
        }
        // Native ordinary insertion neither shifts nor overwrites pilots.
        // Preserve that independent metadata rather than silently correcting it.
    }
    t.positions[row] = row as i16;
    t.times[row] = race;
    t.names[row] = name;
    earned(p);
    Some(row)
}

/// The table for a class, circuit and mode.
pub fn table(class: usize, circuit: usize, mode: usize) -> Table {
    get().records[class.min(1)][circuit.min(6)][mode.min(1)]
}

/// The lap record for a class, circuit and mode.
pub fn lap_record(class: usize, circuit: usize, mode: usize) -> u32 {
    table(class, circuit, mode).lap
}

/// Whether TEXTURES picked the disc's own textures, without copying the
/// records.
pub fn original_textures() -> bool {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(PROGRESS)).original_textures }
}

/// The controls layout, read every frame without copying the records.
pub fn controls() -> u8 {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(PROGRESS)).controls }
}

/// Commit a confirmed preset without copying records or writing the card.
pub fn set_controls(layout: u8) {
    // SAFETY: single-threaded, as for controls().
    unsafe { (*addr_of_mut!(PROGRESS)).controls = layout.min(crate::controls::NAMES.len() as u8 - 1) };
}

/// The brightness step, without copying the records (every frame reads it).
pub fn brightness() -> i8 {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(PROGRESS)).brightness }
}

/// Whether MENU FX is ENHANCED, without copying the records.
pub fn menu_fx() -> bool {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(PROGRESS)).menu_fx }
}

#[cfg(test)]
#[path="score_record_tests.rs"]
mod record_tests;

// The gates (tests/*.toml) and the journey driver read these bytes of
// PROGRESS by offset; repr(C) is what makes them stable.
#[cfg(test)]
mod layout_tests {
    use super::Progress;
    use core::mem::offset_of;

    #[test]
    fn camera_settings_roundtrip_and_legacy_cards_use_original_framing() {
        use super::CameraOptions as Camera;
        for byte in 0..=255u8 {
            let c = Camera::decode(byte);
            if byte < 0xa0 || byte > 0xaf || byte & 3 == 3 {
                assert_eq!(c, Camera::DEFAULT);
            }
            assert_eq!(Camera::decode(c.encode()), c);
            assert!((896..=1280).contains(&c.chase()));
            assert!((160..192).contains(&c.projection()));
        }
        assert_eq!(Camera::DEFAULT.encode(), 0);
        assert_eq!(Camera::DEFAULT.chase(), 1024);
        assert_eq!(Camera::DEFAULT.projection(), 160);
    }

    #[test]
    fn gate_offsets_are_the_first_fields() {
        assert_eq!(offset_of!(Progress, rapier), 0);
        assert_eq!(offset_of!(Progress, firestar), 1);
        assert_eq!(offset_of!(Progress, music), 2);
        assert_eq!(offset_of!(Progress, cd_track), 3);
        assert_eq!(offset_of!(Progress, sfx), 4);
        assert_eq!(offset_of!(Progress, audio_balance), 5);
    }
}

// Session only. A run can earn several records and unlocks before the
// player next visits the frontend. Offer one trip to SAVE DATA there.
static mut OFFER_SAVE: bool = false;

pub fn earned(p: Progress) {
    set(p);
    // SAFETY: like PROGRESS, only the main loop touches this flag.
    unsafe { OFFER_SAVE = true };
}

pub fn take_save_offer() -> bool {
    // SAFETY: the race has ended and the frontend is single-threaded.
    unsafe { core::ptr::replace(addr_of_mut!(OFFER_SAVE), false) }
}
