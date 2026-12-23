//! Explicit manual card operations. Boot reads the original port filename
//! from slot 1; menus may select either card and named port saves. Existing
//! WOPS versions and all record/settings offsets stay compatible. No file is
//! created, overwritten, deleted or formatted merely by entering a menu.

use psx_mc::{Card, HardwareCard, Slot};

pub use psx_mc::Error;
pub type Result<T> = core::result::Result<T, Error>;
pub const PREFIX: &str = "BESLES-99999WO";
pub const LEGACY_NAME: &str = "BESLES-99999WIPEOUT";

use crate::progress::{self, ENTRIES, Progress, Table};

const NAME: &str = LEGACY_NAME;
const TITLE: &str = "WIPEOUT PSOXIDE";
const MAGIC: [u8; 4] = *b"WOPS";
const VERSION: u16 = 6;
const VERSION_5: u16 = 5;
const VERSION_4: u16 = 4;
const VERSION_3: u16 = 3;
/// Version 2 kept one best race and lap per table; its settings and
/// unlocks still load (its times give way to the original's tables).
const VERSION_2: u16 = 2;
/// magic, version u16, flags u16 (Rapier, Firestar, trails off, MENU FX original,
/// UNLOCK ALL, HUD OFF, RANDOM MUSIC off, RUMBLE, 8-9 the shield's look plus
/// one, PRESS TO CONTINUE, HIT CONFIRMATION, 12-13 the SCREEN SHAKE level, 14
/// WALL COLLISION original; a
/// bit older saves never set reads as the setting's default), music u8,
/// effects u8, start view u8 (0 cockpit, 1 chase), a tagged camera byte, then
/// the [class][circuit][mode] tables, each five names (3 bytes), a pad
/// byte, five times (u32) and the lap record (u32), in 30 Hz steps.
const HEADER: usize = 12;
const TABLE: usize = 3 * ENTRIES + 1 + 4 * ENTRIES + 4;
const LEN: usize = HEADER + 2 * 7 * 2 * TABLE;
/// Then the split screen byte (bit 0 side by side, bits 1-3 the field of
/// view step, bits 4-5 the HUD size (2 small; 1, an earlier original, reads as 0); bit 6 once held full-size distant
/// ship models and is written 0),
/// which older files lack (read as 0, the defaults).
const SPLIT_AT: usize = LEN;
/// Then the display bytes, which files from before BRIGHTNESS and the screen
/// position lack (read as 0, the picture as drawn and centred): brightness,
/// screen x and screen y, each an i8, then the controls layout (0 MODERN,
/// 1..8 native A..H; old 1 remains A and earlier files read as MODERN), then the textures
/// (0 the pack's, 1 the disc's own).
const DISPLAY_AT: usize = SPLIT_AT + 1;
/// Version 4 appends native record metadata after the unchanged version 3
/// tables/settings. Existing port cards keep their names, times and options.
/// This is the port's format, not a speculative copy of the retail card ABI.
const META_AT: usize = DISPLAY_AT + 5;
const META_TABLE: usize = ENTRIES + 2 * ENTRIES + 1;
const LEN_4: usize = META_AT + 28 * META_TABLE;
/// Version 5 appends CD TRACK; all older table/settings offsets stay intact.
const CD_TRACK_AT: usize = LEN_4;
const LEN_5: usize = CD_TRACK_AT + 1;
/// Version 6 appends precise audio balance; no earlier offset moves.
const AUDIO_BALANCE_AT: usize = LEN_5;
const LEN_6: usize = AUDIO_BALANCE_AT + 1;

extern "C" {
    /// Card I/O scratch, only used inside `load` and `save`. It lives in the
    /// frontend overlay's region after the menus' code (overlay.rs): saves
    /// happen only through explicit menu SAVE; loads happen at boot or through
    /// menu LOAD, never during a race,
    /// and every byte a save writes to the card is written here first.
    #[link_name = "WO_SAVES_BUF"]
    static mut BUF: [u8; 8192];
}

fn card(slot: u8) -> Card<HardwareCard> {
    Card::new(HardwareCard::new(if slot == 0 {
        Slot::One
    } else {
        Slot::Two
    }))
}

/// Free blocks on the card in `slot`.
pub fn free_blocks(slot: u8) -> Result<usize> {
    card(slot).free_blocks()
}

/// Only list this port's saves. Foreign/retail card files remain untouched.
pub fn files(slot: u8, out: &mut [psx_mc::Entry; 15]) -> Result<usize> {
    let mut c = card(slot);
    if !c.is_formatted()? {
        return Err(Error::NotFormatted);
    }
    let count = c.list(out)?;
    let mut n = 0;
    for i in 0..count {
        if out[i].name() == LEGACY_NAME || is_named_file(out[i].name()) {
            out[n] = out[i];
            n += 1;
        }
    }
    Ok(n)
}

/// Exact legacy save or a six-letter WipEout-namespaced filename only.
/// Product-code sharing cannot make an unrelated save an overwrite target.
pub fn is_named_file(name: &str) -> bool {
    name.strip_prefix(PREFIX).is_some_and(|tail| {
        !tail.is_empty() && tail.len() <= 6 && tail.bytes().all(|b| b.is_ascii_uppercase())
    })
}
pub fn display_name(name: &str) -> &[u8] {
    if name == LEGACY_NAME {
        b"WIPEOUT"
    } else {
        name.strip_prefix(PREFIX).unwrap_or("?").as_bytes()
    }
}

fn put(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

fn get(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

/// Loads the save if there is one; otherwise keeps the defaults.
pub fn load() {
    let _ = load_file(0, NAME);
}

/// Explicit menu load returns its actual I/O/format result. Invalid data
/// never changes live progress or playback.
pub fn load_file(slot: u8, name: &str) -> Result<()> {
    // SAFETY: single-threaded; the buffer is only used here and in save.
    let buf = unsafe { &mut *core::ptr::addr_of_mut!(BUF) };
    let mut c = card(slot);
    let len = match c.read(name, buf) {
        Ok(len) => len,
        Err(e) => {
            if slot == 0 {
                set_on_card(matches!(c.is_formatted(), Ok(true)).then_some(false));
            }
            return Err(e);
        }
    };
    // Card serial I/O has completed before restoring asynchronous CD playback.
    drop(c);
    if slot == 0 {
        set_on_card(Some(true));
    }
    let b = &buf[..len];
    if len < HEADER || b[0..4] != MAGIC {
        return Err(Error::BadContainer);
    }
    let version = u16::from_le_bytes([b[4], b[5]]);
    if !(version == VERSION && len >= LEN_6
        || version == VERSION_5 && len >= LEN_5
        || version == VERSION_4 && len >= LEN_4
        || version == VERSION_3 && len >= LEN
        || version == VERSION_2)
    {
        return Err(Error::BadContainer);
    }
    let flags = u16::from_le_bytes([b[6], b[7]]);
    let mut p = Progress {
        rapier: flags & 1 != 0,
        firestar: flags & 2 != 0,
        music: b[8].min(10),
        cd_track: if version >= VERSION_5 {
            b[CD_TRACK_AT]
        } else {
            0
        },
        sfx: b[9].min(10),
        audio_balance: if version == VERSION && b[AUDIO_BALANCE_AT] <= crate::rate::AUDIO_SLIDER_RANGE {
            b[AUDIO_BALANCE_AT]
        } else { crate::rate::AUDIO_LEGACY },
        start_chase: b[10] != 0,
        camera: progress::CameraOptions::decode(b[11]),
        trails: flags & 4 == 0,
        menu_fx: flags & 8 == 0,
        split_vertical: b.get(SPLIT_AT).is_some_and(|&v| v & 1 != 0),
        split_fov: b
            .get(SPLIT_AT)
            .map_or(0, |&v| (v >> 1 & 7).min(progress::SPLIT_PROJ.len() as u8)),
        // 0, and 1 (the original's even on a split screen) of an earlier
        // build, read as ORIGINAL; 2 (small) reads as SMALL.
        hud_size: b.get(SPLIT_AT).map_or(0, |&v| (v >> 4 & 3 == 2) as u8),
        // Stored plus one, so a save from before the option (0) takes the
        // default look.
        shield_look: match flags >> 8 & 3 {
            0 => crate::shield::DEFAULT,
            k => (k as u8 - 1).min(crate::shield::NAMES.len() as u8 - 1),
        },
        brightness: b.get(DISPLAY_AT).map_or(0, |&v| {
            (v as i8).clamp(-progress::BRIGHT_STEPS, progress::BRIGHT_STEPS)
        }),
        screen_x: b.get(DISPLAY_AT + 1).map_or(0, |&v| {
            (v as i8).clamp(-progress::SCREEN_RANGE, progress::SCREEN_RANGE)
        }),
        screen_y: b.get(DISPLAY_AT + 2).map_or(0, |&v| {
            (v as i8).clamp(-progress::SCREEN_RANGE, progress::SCREEN_RANGE)
        }),
        original_textures: b.get(DISPLAY_AT + 4).is_some_and(|&v| v != 0),
        unlock_all: flags & 1 << 4 != 0,
        hud_off: flags & 1 << 5 != 0,
        // Saved inverted, so a save without the bit reads as on (the default).
        random_music: flags & 1 << 6 == 0,
        // These three are saved inverted, so a save from before they were on by
        // default reads as on.
        rumble: flags & 1 << 7 == 0,
        press_continue: flags & 1 << 10 == 0,
        hit_confirm: flags & 1 << 11 == 0,
        // A third-strength level an earlier build offered reads as off.
        shake_level: if flags >> 12 & 3 == 0 { 0 } else { 2 },
        // Saved inverted, so a save from before the option reads as 2097.
        wall_2097: flags & 1 << 14 == 0,
        controls: b.get(DISPLAY_AT + 3).map_or(crate::controls::MODERN, |&v| {
            v.min(crate::controls::NAMES.len() as u8 - 1)
        }),
        records: progress::default_tables(),
    };
    if version == VERSION || version == VERSION_5 || version == VERSION_4 || version == VERSION_3 {
        let mut o = HEADER;
        let mut meta = META_AT;
        for class in &mut p.records {
            for circuit in class {
                for t in circuit {
                    *t = read_table(&b[o..o + TABLE]);
                    if version == VERSION || version == VERSION_5 || version == VERSION_4 {
                        read_metadata(&b[meta..meta + META_TABLE], t);
                    }
                    o += TABLE;
                    meta += META_TABLE;
                }
            }
        }
    }
    progress::set(p);
    crate::music::apply_options(&p);
    crate::music::choose(p.cd_track);
    crate::audio::apply_options(&p);
    crate::screen::apply_display(&p);
    Ok(())
}

/// Called only after the menu's explicit save/overwrite confirmation.
#[optimize(size)]
pub fn save_file(slot: u8, name: &str, replace_on_full: bool) -> Result<()> {
    let mut c = card(slot);
    if !c.is_formatted()? {
        if slot == 0 {
            set_on_card(None);
        }
        return Err(Error::NotFormatted);
    }
    let p = progress::get();
    // SAFETY: single-threaded; the buffer is only used here and in load.
    let buf = unsafe { &mut *core::ptr::addr_of_mut!(BUF) };
    buf[0..4].copy_from_slice(&MAGIC);
    buf[4..6].copy_from_slice(&VERSION.to_le_bytes());
    let flags = p.rapier as u16
        | (p.firestar as u16) << 1
        | (!p.trails as u16) << 2
        | (!p.menu_fx as u16) << 3
        | (p.unlock_all as u16) << 4
        | (p.hud_off as u16) << 5
        | (!p.random_music as u16) << 6
        | (!p.rumble as u16) << 7
        | (p.shield_look as u16 + 1 & 3) << 8
        | (!p.press_continue as u16) << 10
        | (!p.hit_confirm as u16) << 11
        | (p.shake_level as u16 & 3) << 12
        | (!p.wall_2097 as u16) << 14;
    buf[6..8].copy_from_slice(&flags.to_le_bytes());
    buf[8] = p.music;
    buf[9] = p.sfx;
    buf[10] = p.start_chase as u8;
    buf[11] = p.camera.encode();
    let mut o = HEADER;
    let mut meta = META_AT;
    for class in &p.records {
        for circuit in class {
            for t in circuit {
                write_table(&mut buf[o..o + TABLE], t);
                write_metadata(&mut buf[meta..meta + META_TABLE], t);
                o += TABLE;
                meta += META_TABLE;
            }
        }
    }
    buf[SPLIT_AT] =
        p.split_vertical as u8 | p.split_fov << 1 | p.hud_size << 5;
    buf[DISPLAY_AT] = p.brightness as u8;
    buf[DISPLAY_AT + 1] = p.screen_x as u8;
    buf[DISPLAY_AT + 2] = p.screen_y as u8;
    buf[DISPLAY_AT + 3] = p.controls;
    buf[DISPLAY_AT + 4] = p.original_textures as u8;
    buf[CD_TRACK_AT] = p.cd_track;
    buf[AUDIO_BALANCE_AT] = if p.audio_balance <= crate::rate::AUDIO_SLIDER_RANGE { p.audio_balance } else { crate::rate::AUDIO_LEGACY };
    match c.write(name, TITLE, &buf[..LEN_6]) {
        // psx-mc keeps the old file until the new one is complete, so it
        // needs room for both. On a full card the original overwrites in
        // place: drop the file being replaced, then write it again.
        Err(Error::NoSpace) if replace_on_full && c.delete(name).is_ok() => c.write(name, TITLE, &buf[..LEN_6])?,
        other => other?,
    }
    if slot == 0 {
        set_on_card(Some(true));
    }
    Ok(())
}

/// Whether slot 1 holds a formatted card (None if not), and if so whether
/// this game's file is on it. As the last load or save found it.
#[optimize(size)]
pub fn on_card() -> Option<bool> {
    // SAFETY: single-threaded.
    unsafe { *core::ptr::addr_of_mut!(ON_CARD) }
}

/// What the last card access found (see [`on_card`]), kept so the menus
/// need not stall on the card to show it.
static mut ON_CARD: Option<bool> = None;

fn set_on_card(state: Option<bool>) {
    // SAFETY: single-threaded.
    unsafe { *core::ptr::addr_of_mut!(ON_CARD) = state };
}

#[optimize(size)]
fn read_table(b: &[u8]) -> Table {
    let mut t = Table {
        names: [[0; 3]; ENTRIES],
        times: [0; ENTRIES],
        lap: get(b, TABLE - 4),
        pilots: [-1; ENTRIES],
        positions: [0; ENTRIES],
        lap_pilot: -1,
    };
    for k in 0..ENTRIES {
        t.names[k].copy_from_slice(&b[3 * k..3 * k + 3]);
        t.times[k] = get(b, 3 * ENTRIES + 1 + 4 * k);
    }
    t
}

#[optimize(size)]
fn write_table(b: &mut [u8], t: &Table) {
    for k in 0..ENTRIES {
        b[3 * k..3 * k + 3].copy_from_slice(&t.names[k]);
        put(b, 3 * ENTRIES + 1 + 4 * k, t.times[k]);
    }
    b[3 * ENTRIES] = 0;
    put(b, TABLE - 4, t.lap);
}

fn read_metadata(b: &[u8], t: &mut Table) {
    for k in 0..ENTRIES {
        t.pilots[k] = b[k] as i8;
        let at = ENTRIES + 2 * k;
        t.positions[k] = i16::from_le_bytes([b[at], b[at + 1]]);
    }
    t.lap_pilot = b[META_TABLE - 1] as i8;
}

fn write_metadata(b: &mut [u8], t: &Table) {
    for k in 0..ENTRIES {
        b[k] = t.pilots[k] as u8;
        let at = ENTRIES + 2 * k;
        b[at..at + 2].copy_from_slice(&t.positions[k].to_le_bytes());
    }
    b[META_TABLE - 1] = t.lap_pilot as u8;
}
