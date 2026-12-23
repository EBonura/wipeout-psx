//! The frontend overlay's link and disc side (docs/OVERLAYS.md;
//! game/src/overlay.rs is the guest side).
//!
//! The guest links with a script derived here from the pinned SDK's
//! `sdk/psoxide.ld`: the menus' code goes into one region right after
//! `_start`, ahead of the resident code, and the race's ship packet banks
//! take the same region (linker-defined symbols, so the link map lists no
//! data inside `.text`'s bounds). The region is inside `.text`'s bounds,
//! so the SDK's hazard patcher, scanner and stack guard treat it like any
//! other code and need no change. `NOCROSSREFS_TO` makes the link fail if
//! resident code refers to the region; the guest enters it through one
//! absolute symbol.
//!
//! After the patch the region's code becomes WORLD.PAK chunk
//! [`FRONT_CHUNK`], which the guest reads back after a race.

use std::fs;
use std::path::{Path, PathBuf};

use crate::build::Paths;
use crate::util::{arg, read_text, write, Error, Result};

/// game/src/overlay.rs `FRONT_CHUNK`.
pub const FRONT_CHUNK: u32 = 121;

/// The region's first word (linker script): `lui $zero, 0x574f` ("WO"),
/// then `lui $zero, <code words>`. Both are no-ops to the CPU and to the
/// hazard tools, and they let a tool find the region in an EXE without
/// its link map.
const MARKER: u32 = 0x3C00_574F;
const HEADER: usize = 2048;

/// Input sections the frontend overlay holds, as linker-script patterns
/// over their (v0-mangled) names: every function of the menus module. The
/// entry (`wo_front_entry`, main.rs) is kept by name. A function listed
/// here that resident code also calls fails the link (NOCROSSREFS_TO).
pub const FRONT_TEXT: &[&str] = &[".text.*11wipeout_psx5menus*", ".text.*11wipeout_psx5saves4load*"];

/// The track pass's functions in call order, placed first in .text.
pub const TRACK_TEXT: &[&str] = &[
    ".text.*13TrackRenderer8sections*",
    ".text.*13TrackRenderer10split_face*",
    ".text.*6render7outward*",
    ".text.*13TrackRenderer9near_face*",
    ".text.*6render12clipped_cell*",
    ".text.*6render12outside_view*",
    ".text.*6render11cached_grid*",
];

/// game/src/overlay.rs `PLAY_CHUNK` and `SPLIT_CHUNK`: the race region's two
/// tenants.
pub const PLAY_CHUNK: u32 = 122;
pub const SPLIT_CHUNK: u32 = 123;

/// Single player's race region entry (play.rs `entry`): the race region
/// starts with it. A split-screen race never runs it, so the split
/// screen's code is linked at its address.
pub const PLAY_SYMBOL: &str = "wo_play_run";

/// Single player's race loop (play.rs `run`, mangled), which the entry
/// calls, the race's setup, and the parts of the loop that run on the
/// scratchpad stack, each with its closure and stack entry: the rest of the
/// race region's code. Only the loop calls them (the split screen sets its
/// race up with `init_split`). The region is as large as the split screen's code
/// either way, so here they take no RAM of their own.
pub const PLAY_TEXT: &[&str] = &[
    "11wipeout_psx4play3run",
    "11wipeout_psx4play10step_first",
    "11wipeout_psx4play11step_second",
    "11wipeout_psx4play11place_ships",
    "11wipeout_psx4play10race_audio",
    "11wipeout_psx4play8draw_hud",
    "4Race8with_rng",
];

/// Where the split screen's code is stored in the link: past the end of
/// RAM, where the BIOS never loads from (link.rs `TAIL_LMA`).
pub const SPLIT_LMA: u64 = 0x8020_0000;

/// The split code's first word, a `lui $zero` no-op ("WS"), then its length
/// in words as the front region's marker has it.
const SPLIT_MARKER: u32 = 0x3C00_5753;

/// The split screen's code: every function only a split-screen race runs.
/// The split module; the split screen's own copies of what single player
/// runs (the `Kb1_` instances, `SPLIT` or `TWO` true, of the functions
/// that take the marker, their closures and stack entries, and the
/// `_split` functions); the split track test. Nothing resident calls into
/// these: the hazard tools would see a call into single player's race loop
/// (overlay::finish checks). The split module is entered through a
/// pointer (game overlay.rs).
pub const SPLIT_TEXT: &[&str] = &[
    ".text.*11wipeout_psx5split*",
    // The track, scenery and sky passes.
    ".text.*13TrackRenderer8sectionsKb1_*",
    ".text.*13TrackRenderer10split_faceKb1_*",
    ".text.*13TrackRenderer9near_faceKb1_*",
    ".text.*13TrackRenderer10draw_split*",
    ".text.*13TrackRenderer18draw_scenery_split*",
    ".text.*13TrackRenderer14draw_sky_split*",
    ".text.*13TrackRenderer9new_split*",
    ".text.*6render14hidden_in_port*",
    // Models, shadows, particles, trails.
    ".text.*6render18clipped_cell_split*",
    ".text.*6render13draw_model_inKb1_*",
    ".text.*6render9draw_partKb1_*",
    ".text.*6render6spriteKb1_*",
    ".text.*6render12screen_pointKb1_*",
    ".text.*6render14draw_particlesKb1_*",
    ".text.*6render14polygons_split*",
    ".text.*6render16draw_model_split*",
    ".text.*6render17draw_shadow_split*",
    ".text.*5Frame10begin_view*",
    ".text.*5Order5clearKb1_*",
    ".text.*4View7shiftedKb1_*",
    ".text.*6trails10draw_split*",
    ".text.*6trails12ribbon_split*",
    ".text.*6trails5resetKb1_*",
    ".text.*6trails6updateKb1_*",
    ".text.*4play12draw_weaponsKb1_*",
    // The race's step.
    ".text.*4Race16step_first_split*",
    ".text.*4Race17step_second_split*",
    ".text.*4Race10step_shipsKb1_*",
    ".text.*4Race18weapons_step_split*",
    ".text.*4Race16step_ships_split*",
    ".text.*4Race15second_progress*",
    ".text.*4Race9others_of*",
    ".text.*4Race13nearest_human*",
    ".text.*4Race10init_split*",
    ".text.*4Race11init_humans*",
    ".text.*4Race11split_views*",
    ".text.*4Race17split_droid_poses*",
    ".text.*4Race15ship_pose_split*",
    ".text.*4Race12shadow_split*",
    ".text.*4Race21refresh_second_camera*",
    ".text.*4Race16second_lap_clock*",
    ".text.*4race17championship_gridKb1_*",
    ".text.*6Camera3new*",
    ".text.*5Droid10step_split*",
    ".text.*7weapons17find_target_split*",
    ".text.*7weapons12pickup_underKb1_*",
    ".text.*9Particles4stepKb1_*",
    ".text.*5World3newKb1_*",
    ".text.*4Ship4initKb1_*",
    // The HUD, screen and sound.
    ".text.*3Hud11speedo_barsKb1_*",
    ".text.*3Hud9speedo_at*",
    ".text.*3Hud14weapon_icon_at*",
    ".text.*3Hud13reticle_split*",
    ".text.*6Screen10begin_view*",
    ".text.*6Screen17begin_split_frame*",
    ".text.*6Screen9split_top*",
    ".text.*6Screen17submit_first_view*",
    ".text.*6Screen16submit_last_view*",
    ".text.*6Screen12release_flip*",
    ".text.*6Screen11start_split*",
    ".text.*6Screen9end_split*",
    ".text.*6Screen12prepare_shipKb1_*",
    ".text.*5audio17start_split_loops*",
    ".text.*5audio12second_droid*",
    ".text.*5audio4tickKb1_*",
    ".text.*5audio11start_loopsKb1_*",
    ".text.*5audio10race_startKb1_*",
    ".text.*5audio10pause_fadeKb1_*",
    ".text.*5audio9pause_endKb1_*",
    ".text.*5audio5droidKb1_*",
    ".text.*5audio11reverb_stepKb1_*",
    ".text.*5audio6listenKj2_*",
    ".text.*5audio5crowdKj2_*",
    ".text.*5audio14remote_enginesKj2_*",
    ".text.*5music6updateKb1_*",
];

/// The overlay's entries (main.rs), kept by name: (function, the absolute
/// symbol resident code calls it through).
pub const FRONT_ENTRIES: &[(&str, &str)] = &[("wo_front_entry", "WO_FRONT_CALL"), ("wo_front_boot", "WO_FRONT_BOOT")];

/// Data the overlay's code needs, placed after it in the region: only
/// used while the menus run or after a race, never during one (the race
/// owns the whole region). (symbol, bytes).
pub const FRONT_DATA: &[(&str, usize)] = &[("WO_SAVES_BUF", 8192)];

/// `pub const NAME: usize = VALUE;` from data/sizes.rs.
fn size(sizes: &str, name: &str) -> Result<usize> {
    let prefix = format!("pub const {name}: usize = ");
    sizes
        .lines()
        .find_map(|line| line.strip_prefix(&prefix))
        .and_then(|rest| rest.trim_end_matches(';').trim().parse().ok())
        .ok_or_else(|| Error::new(format!("data/sizes.rs has no {name}; cook first")))
}

/// Replace exactly one occurrence of `from` in `text`.
fn replace_once(text: &str, from: &str, to: &str) -> Result<String> {
    if text.matches(from).count() != 1 {
        return Err(Error::new(format!(
            "the SDK's psoxide.ld changed; review host/wo-tools/src/overlay.rs (looking for {from:?})"
        )));
    }
    Ok(text.replacen(from, to, 1))
}

/// The split screen's section: linked at single player's race loop's
/// address and stored past the end of RAM (its own memory regions, so RAM's
/// cursor does not move past it). Declared before `.text` so its rules see
/// their sections first.
fn split_section() -> String {
    let rules: String = SPLIT_TEXT.iter().map(|p| format!("        *({p})\n")).collect();
    let play: String = PLAY_TEXT.iter().map(|p| format!("        *(.text*{p}*)\n")).collect();
    format!(
        "    /* wipeout-psx race region (host/wo-tools/src/overlay.rs,
       docs/OVERLAYS.md): single player's race loop, or during a
       split-screen race the split screen's code, which is linked at the
       same address and stored past the end of RAM, where the BIOS never
       loads from (the build cuts it out, overlay::finish). The region is
       the larger of the two in whole 4 KiB pages, so it holds either
       whatever the profile inlines into the race loop, and .text keeps its
       I-cache sets. Both are declared before .text so their rules see
       their sections first. */
    .race_split __race_start : {{
        LONG({SPLIT_MARKER:#x});
        LONG(0x3C000000 | (SIZEOF(.race_split) >> 2));
{rules}        . = ALIGN(4);
    }} > RACE_VMA AT> SPLIT_LMA
    .race : {{
        __race_start = .;
        KEEP(*(.text.{PLAY_SYMBOL}))
        KEEP(*(.text.hot.{PLAY_SYMBOL}))
        *(.text*{PLAY_SYMBOL}*)
{play}        . = ALIGN(4);
        __play_end = .;
        . = __race_start + ALIGN(MAX(__play_end - __race_start, SIZEOF(.race_split)), 4096);
        __race_end = .;
    }} > IMAGE
    WO_RACE_START = ABSOLUTE(__race_start);
    WO_PLAY_END = ABSOLUTE(__play_end);
    WO_RACE_END = ABSOLUTE(__race_end);

"
    )
}

/// The game's linker script from the SDK's: `ship_words` and `lod_words`
/// are the two frames' full and reduced ship pools (render.rs).
pub fn script_text(sdk_script: &str, ship_words: usize, lod_words: usize, split_overlay: bool) -> Result<String> {
    let ship_bytes = 2 * ship_words * 4;
    let tenant_bytes = ship_bytes + 2 * lod_words * 4;
    let text = replace_once(
        sdk_script,
        "        __text_start = .;\n        KEEP(*(.text._start));\n",
        "",
    )?;
    let rules: String = FRONT_TEXT
        .iter()
        .map(|p| format!("        *({p})\n"))
        .collect();
    let rodata: String = FRONT_TEXT
        .iter()
        .map(|p| format!("        *({})\n", p.replacen(".text.", ".rodata.", 1)))
        .collect();
    let keeps: String = FRONT_ENTRIES.iter().map(|(f, _)| format!("        KEEP(*(.text.{f}))\n")).collect();
    let rodata_keeps: String = FRONT_ENTRIES.iter().map(|(f, _)| format!("        *(.rodata.{f})\n")).collect();
    let track: String = TRACK_TEXT.iter().map(|p| format!("        *({p})\n")).collect();
    // Without the overlay (psoxide-pgo's ELF twin, link.rs) the region is
    // just the race loop (game overlay.rs finds it by this symbol either
    // way), and the split screen's code sits past the end of RAM unloaded:
    // the twin's image is a single-player training run's, which never
    // calls it, and RAM holds only one of the two.
    let split = if split_overlay {
        split_section()
    } else {
        let rules: String = SPLIT_TEXT.iter().map(|p| format!("        *({p})\n")).collect();
        format!("    .race_split (NOLOAD) : {{\n{rules}    }} > SPLIT_LMA\n    WO_RACE_START = ABSOLUTE({PLAY_SYMBOL});\n\n")
    };
    let entries: String = FRONT_ENTRIES.iter().map(|(f, s)| format!("    {s} = ABSOLUTE({f});\n")).collect();
    let mut data = String::new();
    let mut data_bytes = 0;
    for (symbol, bytes) in FRONT_DATA {
        data += &format!("    {symbol} = ABSOLUTE(__front_end + {data_bytes:#x});\n");
        data_bytes += bytes;
    }
    let front = format!(
        "    /* wipeout-psx frontend overlay (host/wo-tools/src/overlay.rs,
       docs/OVERLAYS.md): the menus' code, then room for the race's ship
       packet banks, which take the same bytes during a race. Declared
       before .text so its rules see their sections first. The two marker
       words are `lui $zero` no-ops. The region is a whole number of 4 KiB
       pages, so the resident code keeps its I-cache sets. `_start` goes in
       `.text_head`, not an output section named `.text_entry`: the SDK's
       `.text_entry.*` input sections (psx-core's `__core_boot`) belong in
       .text, which psoxide-core.ld asserts. */
    .text_head : {{
        __text_start = .;
        KEEP(*(.text._start));
    }} > IMAGE

    .front : {{
        __front_start = .;
        LONG({MARKER:#x});
        LONG(0x3C000000 | ((__front_end - __front_start) >> 2));
{keeps}{rules}        . = ALIGN(4);
        __front_end = .;
        . = __front_start + ALIGN(MAX(__front_end - __front_start + {data_bytes:#x}, {tenant_bytes:#x}), 4096);
        __front_region_end = .;
    }} > IMAGE
    WO_FRONT_START = ABSOLUTE(__front_start);
    WO_FRONT_END = ABSOLUTE(__front_end);
    WO_FRONT_REGION_END = ABSOLUTE(__front_region_end);
{entries}{data}    WO_SHIP_BANKS = ABSOLUTE(__front_start);
    WO_SHIP_LOD_BANKS = ABSOLUTE(__front_start + {ship_bytes:#x});

{split}    .text : {{
        /* The track pass first, its face loop before the out-of-line split
           and near-plane paths it calls, so the hot parts of each sit in
           different I-cache sets (see the SDK's note below). */
{track}"
    );
    let text = replace_once(&text, "    .text : {", &front)?;
    let front_rodata = format!(
        "    /* The overlay's jump tables: resident, outside .text's bounds, and
       the only resident data allowed to point into the region. */
    .front_rodata : {{
{rodata_keeps}{rodata}    }} > IMAGE

    .data : {{"
    );
    let text = replace_once(&text, "    .data : {", &front_rodata)?;
    // The split screen's run and store regions (split_section).
    let ram = "    IMAGE (rwx) : ORIGIN = LOAD_ADDR - EXE_HEAD_BYTES,\n                  LENGTH = EXE_HEAD_BYTES + RAM_BASE + RAM_SIZE - LOAD_ADDR - STACK_RESERVE\n";
    let text = replace_once(
        &text,
        ram,
        &format!("{ram}    RACE_VMA (rwx) : ORIGIN = LOAD_ADDR, LENGTH = RAM_SIZE - BIOS_SIZE - STACK_RESERVE\n    SPLIT_LMA (rwx) : ORIGIN = {SPLIT_LMA:#x}, LENGTH = 512K\n"),
    )?;
    // A top-level command, after SECTIONS.
    Ok(format!(
        "{text}\n/* No resident code or data may refer to the overlay region. */\nNOCROSSREFS_TO(.front .text_head .text .data)\n"
    ))
}

/// RAM the guest links for on the scene core: the core's window and the handoff block take the top
/// 8,448 bytes, so `STACK_INIT` is 0x801FDF00 (CORE-ABI section 4.1; psoxide-core.ld asserts it).
pub const CORE_RAM_SIZE: u32 = 0x1F_E000;

/// The scripts the guest links with ahead of the game's own (CORE-ABI section 4.1, in this order):
/// the RAM size under the core, the core's window (psoxide-core.ld) and the boot-only memory
/// (psoxide-boot.ld: the film player, and the splash with feature `splash`). The game's script
/// (written from the SDK's psoxide.ld) comes last.
pub fn core_scripts(paths: &Paths) -> Result<Vec<PathBuf>> {
    fs::create_dir_all(&paths.build)?;
    let ram = paths.build.join("wipeout-ram.ld");
    let text = format!("/* wipeout-psx on the scene core (host/wo-tools/src/overlay.rs). */\nRAM_SIZE_OVERRIDE = {CORE_RAM_SIZE:#x};\n");
    if read_text(&ram).ok().as_deref() != Some(text.as_str()) {
        write(&ram, text)?;
    }
    Ok(vec![ram, paths.sdk.join("sdk/psoxide-core.ld"), paths.sdk.join("sdk/psoxide-boot.ld")])
}

/// Write build/wipeout.ld for this checkout (after the cook: it reads
/// data/sizes.rs) and return its path.
pub fn linker_script(paths: &Paths) -> Result<PathBuf> {
    // Its resident twin too: link.rs links ELF twins with it.
    script_file(paths, false)?;
    script_file(paths, true)
}

fn script_file(paths: &Paths, split_overlay: bool) -> Result<PathBuf> {
    let sdk = read_text(&paths.sdk.join("sdk/psoxide.ld"))?;
    let sizes = read_text(&paths.root.join("data/sizes.rs"))?;
    let text = script_text(
        &sdk,
        size(&sizes, "SHIP_POOL_WORDS")?,
        size(&sizes, "SHIP_LOD_POOL_WORDS")?,
        split_overlay,
    )?;
    fs::create_dir_all(&paths.build)?;
    let path = paths.build.join(if split_overlay { "wipeout.ld" } else { "wipeout-resident.ld" });
    // Rewrite only on change, so cargo's view of the link stays fresh.
    if read_text(&path).ok().as_deref() != Some(text.as_str()) {
        write(&path, text)?;
    }
    Ok(path)
}

/// The region's code in a patched EXE: the bytes from its marker on.
pub fn front_code(exe: &[u8]) -> Result<&[u8]> {
    let word = |at: usize| u32::from_le_bytes(exe[at..at + 4].try_into().unwrap());
    let end = exe.len().min(HEADER + 0x1000);
    let at = (HEADER..end.saturating_sub(8))
        .step_by(4)
        .find(|&at| word(at) == MARKER)
        .ok_or_else(|| Error::new("no frontend overlay marker in the EXE"))?;
    let len = word(at + 4);
    if len >> 16 != 0x3C00 {
        return Err(Error::new("the frontend overlay's length word is not a marker"));
    }
    let bytes = 4 * (len & 0xFFFF) as usize;
    exe.get(at..at + bytes)
        .ok_or_else(|| Error::new("the frontend overlay runs past the EXE"))
}

/// File offset of RAM address `addr` in a PS-EXE (loaded at 0x80010000,
/// after a 2 KiB header).
fn file_offset(addr: u64) -> usize {
    (addr - 0x8001_0000) as usize + HEADER
}

/// An output section's (VMA, size) from an ld.lld map.
fn section_row(map: &str, name: &str) -> Result<(u64, usize)> {
    for line in map.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() == 5 && f[4] == name {
            let hex = |s: &str| u64::from_str_radix(s, 16).map_err(|_| Error::new(format!("bad map row: {line}")));
            return Ok((hex(f[0])?, hex(f[2])? as usize));
        }
    }
    Err(Error::new(format!("the link map has no {name} section")))
}

/// A symbol's address from an ld.lld map (its row ends with the name).
fn symbol(map: &str, name: &str) -> Result<u64> {
    for line in map.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        // A symbol row, or a script assignment row (`name = expr`).
        if f.len() >= 5 && f[4] == name && (f.len() == 5 || f[5] == "=") && !line.contains(":(") {
            return u64::from_str_radix(f[0], 16).map_err(|_| Error::new(format!("bad map row: {line}")));
        }
    }
    Err(Error::new(format!("the link map has no symbol {name}")))
}

/// The guest's word-wise FNV-1a over little-endian words (game/src/overlay.rs, psx_pack::WordFnv32).
///
/// This is the host twin of the SDK function, kept as its own four lines on purpose: `wo-tools`
/// is built before it hydrates the pinned SDK (`build.rs` hydrates), so it cannot depend on
/// `psx-pack`, whose source lives in that checkout. `host/fx-tests` (built after hydration) holds
/// the two equal.
fn code_hash(code: &[u8]) -> u32 {
    code.chunks_exact(4).fold(0x811c_9dc5u32, |h, w| (h ^ u32::from_le_bytes(w.try_into().unwrap())).wrapping_mul(0x0100_0193))
}

/// The race region's two tenants beside a finished `exe`: single player's
/// race loop and the split screen's code, each as the region holds it.
pub fn tenant_path(exe: &Path, which: &str) -> PathBuf {
    exe.with_extension(format!("{which}.bin"))
}

/// After the link and the hazard patch of `exe` (whose map, `map_path`,
/// leaves the split screen's rows out: link.rs moves them to
/// `<map>.full` and its code to `<map>.split.raw`): prove the split code as
/// the race region would hold it (a second view of the EXE with the split
/// code over single player's race loop, patched, scanned and stack-guarded
/// with that view's map), keep the view's new trampolines, write both
/// tenants' lengths and the split code's hash into the EXE, and write the
/// tenants beside it for the disc. An image without split code (PGO
/// training links) is left as it is.
pub fn finish(tools: &Path, exe: &Path, map_path: &Path) -> Result<()> {
    let full_path = PathBuf::from(format!("{}.full", map_path.display()));
    let raw_path = PathBuf::from(format!("{}.split.raw", map_path.display()));
    for path in [tenant_path(exe, "play"), tenant_path(exe, "split")] {
        let _ = fs::remove_file(path);
    }
    if !full_path.exists() {
        return Ok(());
    }
    let full = read_text(&full_path)?;
    let split = fs::read(&raw_path)?;
    let (vma, size) = section_row(&full, ".race_split")?;
    // The `. =` rows inside .race: an ld.lld map gives an assignment's
    // location counter, which for `x = .` is its value.
    let start = symbol(&full, "__race_start")?;
    let play_size = (symbol(&full, "__play_end")? - start) as usize;
    let region = (symbol(&full, "__race_end")? - start) as usize;
    // The split view's map: the race region's rows are single player's.
    let view_map = crate::link::without_output_section(&full, ".race");
    if vma != start || size != split.len() || size > region || play_size > region {
        return Err(Error::new("the race region's tenants are not where the link map puts them"));
    }
    if split.get(..4) != Some(&SPLIT_MARKER.to_le_bytes()[..]) {
        return Err(Error::new("the split screen's code has no marker"));
    }
    let mut bytes = fs::read(exe)?;
    let r = file_offset(vma);
    let mut view = bytes.clone();
    view[r..r + region].fill(0);
    view[r..r + size].copy_from_slice(&split);
    let view_path = exe.with_extension("split.exe");
    let view_map_path = exe.with_extension("split.map");
    fs::write(&view_path, &view)?;
    fs::write(&view_map_path, view_map)?;
    crate::hazards::patch(tools, &view_path, &view_map_path)?;
    crate::hazards::scan(tools, &view_path, &view_map_path)?;
    crate::hazards::stack_guard(tools, &view_path, &view_map_path)?;
    let view = fs::read(&view_path)?;
    let split = view[r..r + size].to_vec();
    let play = bytes[r..r + play_size].to_vec();
    // Everything outside the region the split view's patch changed is its
    // trampolines, shared with the EXE.
    bytes[..r].copy_from_slice(&view[..r]);
    bytes[r + region..].copy_from_slice(&view[r + region..]);
    for (name, value) in [("WO_PLAY_WORDS", (play_size / 4) as u32), ("WO_SPLIT_WORDS", (size / 4) as u32), ("WO_SPLIT_HASH", code_hash(&split)), ("WO_PLAY_HASH", code_hash(&play))] {
        let at = file_offset(symbol(&full, name)?);
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fs::write(exe, &bytes)?;
    fs::write(tenant_path(exe, "play"), &bytes[r..r + play_size])?;
    if bytes[r..r + play_size] != play[..] {
        return Err(Error::new("the split view's patch changed single player's race loop"));
    }
    fs::write(tenant_path(exe, "split"), &split)?;
    for path in [view_path, view_map_path] {
        fs::remove_file(path)?;
    }
    println!("overlay: race region {region} bytes: race loop {play_size}, split screen {size}");
    Ok(())
}

/// Write `exe`'s overlay chunk into `<exe dir>/overlay/` and return the
/// mkisopsx arguments that pack it into WORLD.PAK.
pub fn pack_args(exe: &Path) -> Result<Vec<std::ffi::OsString>> {
    let dir = exe
        .parent()
        .unwrap_or(Path::new("."))
        .join(format!(
            "{}-overlay",
            exe.file_stem().map_or("exe".into(), |s| s.to_string_lossy())
        ));
    fs::create_dir_all(&dir)?;
    for entry in fs::read_dir(&dir)? {
        let path = entry?.path();
        if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("chunk_")) {
            fs::remove_file(path)?;
        }
    }
    let bytes = fs::read(exe)?;
    let code = front_code(&bytes)?;
    fs::write(dir.join(format!("chunk_{FRONT_CHUNK}.wfo")), code)?;
    println!(
        "overlay: frontend {} bytes -> chunk {FRONT_CHUNK}",
        code.len()
    );
    // The race region's tenants (finish); images without split code
    // (PGO training discs) race single player only and go without them.
    let (play, split) = (tenant_path(exe, "play"), tenant_path(exe, "split"));
    if play.exists() && split.exists() {
        let (play, split) = (fs::read(play)?, fs::read(split)?);
        fs::write(dir.join(format!("chunk_{PLAY_CHUNK}.wfo")), &play)?;
        fs::write(dir.join(format!("chunk_{SPLIT_CHUNK}.wfo")), &split)?;
        println!("overlay: race loop {} bytes -> chunk {PLAY_CHUNK}, split screen {} bytes -> chunk {SPLIT_CHUNK}", play.len(), split.len());
    }
    Ok(vec![arg("--world-pack-extra-dir"), arg(dir)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_from_the_sdk_layout() {
        let sdk = "MEMORY {\n    IMAGE (rwx) : ORIGIN = LOAD_ADDR - EXE_HEAD_BYTES,\n                  LENGTH = EXE_HEAD_BYTES + RAM_BASE + RAM_SIZE - LOAD_ADDR - STACK_RESERVE\n}\nSECTIONS {\n    .text : {\n        __text_start = .;\n        KEEP(*(.text._start));\n        *(.text .text.*);\n    } > IMAGE\n    .data : {\n    } > IMAGE\n}\n";
        let text = script_text(sdk, 10, 2, true).unwrap();
        assert!(text.contains(".text_head : {"));
        assert!(text.contains("WO_SHIP_LOD_BANKS = ABSOLUTE(__front_start + 0x50)"));
        assert!(text.contains("MAX(__front_end - __front_start + 0x2000, 0x60)"));
        assert!(text.contains("*(.rodata.*11wipeout_psx5menus*)"));
        assert!(text.trim_end().ends_with("NOCROSSREFS_TO(.front .text_head .text .data)"));
        assert_eq!(text.matches("__text_start = .;").count(), 1);
        assert!(text.contains(".race_split __race_start : {"));
        assert!(text.contains("KEEP(*(.text.wo_play_run))"));
        assert!(text.contains("*(.text*11wipeout_psx4play11place_ships*)"));
        assert!(text.contains("> RACE_VMA AT> SPLIT_LMA"));
        assert!(text.find(".race_split").unwrap() < text.find("    .text : {").unwrap());
    }

    #[test]
    fn finds_the_region_by_its_marker() {
        let mut exe = vec![0u8; HEADER + 0x80];
        exe.extend_from_slice(&MARKER.to_le_bytes());
        exe.extend_from_slice(&(0x3C00_0003u32).to_le_bytes());
        exe.extend_from_slice(&7u32.to_le_bytes());
        exe.extend_from_slice(&[0; 16]);
        let code = front_code(&exe).unwrap();
        assert_eq!(code.len(), 12);
        assert_eq!(&code[8..12], &7u32.to_le_bytes());
    }
}
