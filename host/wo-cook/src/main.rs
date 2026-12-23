//! `wo-cook --disc <WipEout.cue> [--track NN] --out data`
//!
//! Reads the tracks from the user's own WipEout disc image and writes
//! `data/tracks/chunk_<n>.wot` (one per track folder, packed onto the disc),
//! `data/common.woc`, `data/sizes.rs`, `data/fmv.rs` and the intro movie
//! (`data/fmv/INTRO.STR`) for the PS1 guest. Nothing from
//! the disc is kept in
//! this repository; everything under `data/` is derived at build time.

mod extro;
mod remote_angle;
mod credits;
// The disc reader and the CMP decoder are the one copy in shared/wo-disc.
use wo_disc::{iso, lzss};
mod chunks;
mod common;
mod portraits;
mod fmv;
mod menu;
mod mip;
mod trim;
mod sky;
mod surface;
#[path = "../../../.wopsx/bands.rs"]
mod bands;
mod objects;
mod pack;
mod placement;
mod scores;
mod sound;
mod tim;
mod track;
mod verify;
mod vram;

use std::path::PathBuf;
use std::process::ExitCode;

use wo_format::{Header, Slot, TRACK_MAGIC, TRACK_VERSION};

#[cfg(not(target_endian = "little"))]
compile_error!("the cooked layout is written as the host's memory image, which must be little-endian");

struct Options {
    disc: PathBuf,
    /// One track folder, or every one.
    track: Option<u8>,
    out: PathBuf,
    /// The remaster, computed from the disc (off with `--no-pack`).
    remaster: bool,
    /// Local replacement images, if the directory exists (default:
    /// `texture-pack/` in this repository, ignored by git).
    pack: Option<PathBuf>,
    /// Experimental larger scenery textures for remastered tracks.
    dense_scenery: bool,
    /// The PAL comparison profile: the European v1.1 disc instead of the
    /// US disc the shipping build requires (`verify`).
    pal_comparison: bool,
}

fn usage() -> ! {
    eprintln!("usage: wo-cook --disc <image.cue|.bin|.iso> [--track NN (default: all)] [--out DIR] [--pack DIR | --no-pack] [--no-dense-scenery] [--pal-comparison]");
    std::process::exit(2)
}

fn options() -> Options {
    let mut disc = None;
    let mut track = None;
    let mut out = PathBuf::from("data");
    let mut pack = Some(pack::default_root());
    let mut remaster = true;
    let mut pal_comparison = false;
    let mut dense_scenery = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().unwrap_or_else(|| usage());
        match arg.as_str() {
            "--disc" => disc = Some(PathBuf::from(value())),
            "--track" => track = Some(value().parse().unwrap_or_else(|_| usage())),
            "--out" => out = PathBuf::from(value()),
            "--pack" => pack = Some(PathBuf::from(value())),
            "--no-pack" => remaster = false,
            "--dense-scenery" => dense_scenery = Some(true),
            "--no-dense-scenery" => dense_scenery = Some(false),
            "--pal-comparison" => pal_comparison = true,
            _ => usage(),
        }
    }
    // The timing comparison covers the US release. Leave the PAL reference alone.
    let dense_scenery = dense_scenery.unwrap_or(!pal_comparison);
    Options { disc: disc.unwrap_or_else(|| usage()), track, out, remaster, pack, dense_scenery, pal_comparison }
}

/// A table's bytes as they sit in memory.
fn bytes_of<T>(items: &[T]) -> &[u8] {
    // SAFETY: the wo_format tables are repr(C) plain data without padding
    // holes the guest reads (explicit `_pad` fields are zeroed).
    unsafe { std::slice::from_raw_parts(items.as_ptr() as *const u8, std::mem::size_of_val(items)) }
}

/// Each track folder's settings from the original game: how far above the
/// camera its sky sits (y is down), the start line's section, the remote
/// ships' catch-up margin and the start's spacing (base, factor).
fn circuit(track: u8) -> (i32, [u16; 4]) {
    match track {
        1 => (-820, [27, 350, 60, 11]),
        2 => (-2520, [27, 300, 80, 20]),
        3 => (-1930, [27, 500, 80, 11]),
        4 => (-5000, [16, 200, 10, 8]),
        5 => (-5000, [16, 500, 10, 8]),
        6 => (0, [27, 500, 60, 8]),
        7 => (-2260, [16, 500, 30, 11]),
        8 => (-40, [16, 350, 80, 15]),
        9 => (-2700, [16, 150, 10, 8]),
        10 => (0, [27, 200, 40, 11]),
        11 => (-240, [16, 450, 30, 11]),
        12 => (-2120, [16, 450, 40, 11]),
        13 => (-2700, [16, 10, 10, 8]),
        _ => (0, [27, 500, 40, 11]),
    }
}

/// Appends VRAM rectangles: each header, its halfwords, padding to 4.
fn write_blocks(out: &mut Vec<u8>, blocks: &[vram::Block]) {
    for b in blocks {
        let head = wo_format::VramBlock { x: b.x, y: b.y, w: b.w, h: b.h };
        out.extend_from_slice(bytes_of(std::slice::from_ref(&head)));
        out.extend_from_slice(bytes_of(&b.pixels));
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
}

fn textures(cmp: &[u8], what: &str) -> Result<Vec<tim::Tim>, String> {
    lzss::archive(cmp)?
        .iter()
        .enumerate()
        .map(|(i, entry)| tim::parse(entry).map_err(|e| format!("{what} entry {i}: {e}")))
        .collect()
}

/// Cooks one track folder into a `.wot` blob.
/// A cooked track: the resident tables (VRAM table emptied) and its texture
/// pixels as a separate chunk, so the pixels can pass through frame
/// storage on their way to VRAM instead of occupying the track buffer.
struct CookedTrack {
    resident: Vec<u8>,
    pixels: Vec<u8>,
    /// The scenery/sky polygon templates (Track::prim_words), read once
    /// per load to build the retained banks.
    templates: Vec<u8>,
    /// Retained packet words every scenery/sky object needs, and the
    /// object count (the renderer's per-frame retained bank).
    retained_words: usize,
    objects: usize,
}

fn cook_track(disc: &mut iso::Disc, track: u8, pack: &pack::Pack, dense_scenery: bool) -> Result<CookedTrack, String> {
    let placement::Placement {
        dir, dense, cooked, road, scene, mut scene_tex, scene_prm,
        sky_tex, sky_prm, ice_left, wide, billboard, vram, layout, ..
    } = placement::prepare(disc, track, pack, dense_scenery)?;
    let slots: Vec<Slot> = road.iter().map(|t| Slot { clut: t.clut, tpage: t.tpage, u: t.u, v: t.v, _pad: 0 }).collect();
    // Every billboard texture's opaque columns per band of texel rows
    // ([`wo_format::Sprite::spans`]).
    let mut spans: Vec<[u8; 2]> = Vec::new();
    for &i in &billboard {
        let (Some(tim), Some(t)) = (scene.get(i), scene_tex.get_mut(i)) else { continue };
        let (tw, th) = mip::texels(tim);
        if tw > 256 || th > 256 || tim.bpp > 8 {
            continue;
        }
        let mut bands = Vec::new();
        for band in (0..th).step_by(wo_format::SPAN_BAND) {
            let opaque: Vec<usize> = (0..tw).filter(|&x| (band..(band + wo_format::SPAN_BAND).min(th)).any(|y| mip::opaque(tim, x, y))).collect();
            bands.push(match (opaque.first(), opaque.last()) {
                (Some(&a), Some(&b)) => [a as u8, b as u8],
                _ => [1, 0],
            });
        }
        let mut flag = 0;
        if t.source_size.is_none() {
            if let Some(table) = trim::table(tw, &bands) {
                spans.extend(table);
                flag = wo_format::TRIM_FLAG;
            }
        }
        if spans.len() + bands.len() >= wo_format::TRIM_FLAG as usize {
            return Err(format!("{dir}: billboard span table too long"));
        }
        t.spans = (spans.len() + 1) as u16 | flag;
        spans.extend(bands);
    }
    let mut objects = objects::Cooked::new();
    // The start gantries ("start..." objects) keep their three lights'
    // corner colours: the race lights them during the countdown.
    let scene_opts = objects::Options { origin: None, center: true, engines: false, glow: None, recolored: 3, recolored_names: "start" };
    let mapping = ice_left.map_or(objects::Mapping::Original, objects::Mapping::Ice);
    let models = objects::cook_scenery(&scene_prm, &scene_tex, &mut objects, &scene_opts, mapping)
        .map_err(|e| format!("SCENE.PRM: {e}"))?;
    let scenery = models.len();
    let boom_parts: Vec<u32> = models.iter().filter(|m| m.name.starts_with("start")).map(|m| objects.objects[m.first_part].word_start).collect();
    if boom_parts.len() > 4 {
        return Err(format!("{} start gantries, the original allows four", boom_parts.len()));
    }
    // The crowd's stands ("lost..." objects, SOUND.C InitCrowdSound).
    let crowd: Vec<[i32; 3]> = models.iter().filter(|m| m.name.starts_with("lost")).map(|m| m.origin).collect();
    let sky_first = objects.objects.len();
    let sky_opts = objects::Options { origin: Some([0, 0, 0]), center: true, engines: false, glow: None, recolored: 0, recolored_names: "" };
    let refs = wide.map(|image| sky::place(image, sky_tex[0]));
    let mapping = refs.as_deref().map_or(objects::Mapping::Original, objects::Mapping::Sky);
    let sky = objects::cook_scenery(&sky_prm, &sky_tex, &mut objects, &sky_opts, mapping)
        .map_err(|e| format!("SKY.PRM: {e}"))?.len();
    if sky != 1 {
        return Err(format!("SKY.PRM holds {sky} objects, expected one"));
    }
    let blocks = if dense { vram.compact_blocks() } else { vram.blocks() };
    let (mut chunk_table, mut ordered) = chunks::build(&cooked.sections, &objects.objects[..sky_first])?;
    ordered.extend_from_slice(&objects.objects[sky_first..]);
    objects.objects = ordered;
    // Every scenery part of a chunk stores its vertices around the chunk's
    // grid point (`wo_format::section_origin` of its centre), so the guest
    // places a whole chunk with one exact translation, as the track places a
    // section: a corner two parts share lands on one pixel.
    // The chunk's centre moves onto that grid point (or a neighbouring one,
    // where the nearest leaves a vertex outside 16 bits), its culling radii
    // grown to match.
    for chunk in &mut chunk_table {
        let start = chunk.object_start as usize;
        let parts = &objects.objects[start..start + chunk.object_count as usize];
        let fits = |anchor: [i32; 3]| {
            parts.iter().all(|object| {
                let own = wo_format::section_origin(object.origin);
                let first = object.vertex_start as usize;
                objects.vertices[first..first + object.vertex_count as usize].iter().all(|v| {
                    [v.x as i32 + own[0] - anchor[0], v.y as i32 + own[1] - anchor[1], v.z as i32 + own[2] - anchor[2]]
                        .iter()
                        .all(|&c| c >= i16::MIN as i32 && c <= i16::MAX as i32)
                })
            })
        };
        let nearest = wo_format::section_origin(chunk.center);
        let Some(anchor) = std::iter::once([0, 0, 0])
            .chain((0..27).map(|i| [i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1]))
            .map(|d: [i32; 3]| [nearest[0] + 4096 * d[0], nearest[1] + 4096 * d[1], nearest[2] + 4096 * d[2]])
            .find(|&a| fits(a))
        else {
            // Too wide for one grid point: its parts keep their own (each
            // around its centre's), and the guest places them one by one.
            chunk.object_radius |= wo_format::CHUNK_OWN_ANCHORS;
            eprintln!("{dir}: a chunk keeps per-part anchors ({} parts)", parts.len());
            continue;
        };
        let dist = |a: [i32; 3], b: [i32; 3]| {
            ((0..3).map(|k| ((a[k] - b[k]) as f64).powi(2)).sum::<f64>()).sqrt()
        };
        let sections = &cooked.sections[chunk.section_start as usize..(chunk.section_start + chunk.section_count) as usize];
        chunk.section_radius = sections.iter().map(|s| dist(anchor, s.center) + s.radius as f64).fold(0.0, f64::max).ceil() as u32;
        chunk.object_radius = parts.iter().map(|o| dist(anchor, o.origin) + o.radius as f64).fold(0.0, f64::max).ceil() as u32;
        chunk.center = anchor;
        for object in parts {
            let own = wo_format::section_origin(object.origin);
            let first = object.vertex_start as usize;
            for v in &mut objects.vertices[first..first + object.vertex_count as usize] {
                v.x = (v.x as i32 + own[0] - anchor[0]) as i16;
                v.y = (v.y as i32 + own[1] - anchor[1]) as i16;
                v.z = (v.z as i32 + own[2] - anchor[2]) as i16;
            }
        }
    }
    let mut booms = [u16::MAX; 4];
    for (b, part) in booms.iter_mut().zip(&boom_parts) {
        *b = objects.objects.iter().position(|o| o.word_start == *part).ok_or("a start gantry lost in the chunk order")? as u16;
    }

    let mut out = vec![0u8; std::mem::size_of::<Header>()];
    let mut table = |bytes: &[u8]| {
        let at = out.len() as u32;
        out.extend_from_slice(bytes);
        at
    };
    let sections_off = table(bytes_of(&cooked.sections));
    let vertices_off = table(bytes_of(&cooked.vertices));
    let faces_off = table(bytes_of(&cooked.faces));
    let tiles_off = table(bytes_of(&cooked.tiles));
    let slots_off = table(bytes_of(&slots));
    let objects_off = table(bytes_of(&objects.objects));
    let object_vertices_off = table(bytes_of(&objects.vertices));
    let heads_off = table(bytes_of(&objects.heads));
    let sprites_off = table(bytes_of(&objects.sprites));
    // The span table follows the sprites, padded to a word.
    let mut span_bytes: Vec<u8> = spans.iter().flatten().copied().collect();
    span_bytes.resize(span_bytes.len().next_multiple_of(4), 0);
    table(&span_bytes);
    let chunks_off = table(bytes_of(&chunk_table));
    let crowd_off = table(bytes_of(&crowd));
    // Polygon templates last: the guest reads them only to build its
    // retained packet banks, so they become their own chunk.
    let words_off = table(bytes_of(&objects.words));
    let vram_off = out.len() as u32;
    write_blocks(&mut out, &blocks);
    let header = Header {
        magic: TRACK_MAGIC,
        version: TRACK_VERSION,
        section_count: cooked.sections.len() as u16,
        vertex_count: cooked.vertices.len() as u16,
        face_count: cooked.faces.len() as u16,
        tile_count: cooked.tiles.len() as u16,
        slot_count: slots.len() as u16,
        sections_off,
        vertices_off,
        faces_off,
        tiles_off,
        slots_off,
        vram_off,
        vram_count: blocks.len() as u32,
        total_len: out.len() as u32,
        object_count: objects.objects.len() as u16,
        object_vertex_count: objects.vertices.len() as u16,
        objects_off,
        object_vertices_off,
        heads_off,
        head_count: objects.heads.len() as u32,
        sky_y: circuit(track).0,
        chunks_off,
        chunk_count: chunk_table.len() as u32,
        sky_first: sky_first as u32,
        words_off,
        word_count: objects.words.len() as u32,
        sprites_off,
        sprite_count: objects.sprites.len() as u32,
        start_line: circuit(track).1[0],
        behind_speed: circuit(track).1[1],
        spread_base: circuit(track).1[2],
        spread_factor: circuit(track).1[3],
        pickup_count: cooked.pickups,
        span_count: spans.len() as u16,
        booms,
        crowd_off,
        crowd_count: crowd.len() as u32,
    };
    out[..std::mem::size_of::<Header>()].copy_from_slice(bytes_of(std::slice::from_ref(&header)));
    // The guest checks what it borrows the same way.
    wo_format::Track::parse(&out).map_err(|e| format!("cooked track does not parse: {e:?}"))?;
    let retained_words = objects.heads.iter().map(|&h| 1 + wo_format::head::packet_words(h)).sum();
    let object_total = objects.objects.len();

    println!("{dir}: {} start gantries, {} crowd stands", boom_parts.len(), crowd.len());
    let max_radius = cooked.sections.iter().map(|s| s.radius).max().unwrap_or(0);
    println!(
        "{dir}: {} sections, {} faces, {} section vertices (max radius {max_radius}), {} tiles over {} textures; \
         {scenery} objects + sky in {} parts, {} prims ({} sprites), {} object vertices; {} VRAM columns, {} lines ({layout}); {} bytes",
        cooked.sections.len(),
        cooked.faces.len(),
        cooked.vertices.len(),
        cooked.tiles.len(),
        slots.len(),
        objects.objects.len(),
        objects.prim_count,
        objects.sprite_count,
        objects.vertices.len(),
        vram.columns_used(),
        vram.lines_used(),
        out.len(),
    );
    // Split: the pixels become their own chunk (a block count, then the
    // blocks), and the resident copy keeps every table but the VRAM one.
    let mut pixels = (blocks.len() as u32).to_le_bytes().to_vec();
    pixels.extend_from_slice(&out[vram_off as usize..]);
    let templates = out[words_off as usize..vram_off as usize].to_vec();
    let mut resident = out[..words_off as usize].to_vec();
    let mut h = header;
    h.vram_off = 0;
    h.vram_count = 0;
    h.words_off = 0;
    h.word_count = 0;
    h.total_len = words_off;
    resident[..std::mem::size_of::<Header>()].copy_from_slice(bytes_of(std::slice::from_ref(&h)));
    wo_format::Track::parse(&resident).map_err(|e| format!("resident track does not parse: {e:?}"))?;
    Ok(CookedTrack { resident, pixels, templates, retained_words, objects: object_total })
}

/// Every track the game races on (TRACK01..14; TRACK15 is not a circuit).
const TRACKS: std::ops::RangeInclusive<u8> = 1..=14;

fn write(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn run(o: &Options) -> Result<(), String> {
    if !o.pal_comparison {
        verify::require_us_disc(&o.disc)?;
    }
    let mut disc = iso::Disc::open(&o.disc)?;
    let (_, revision) = remote_angle::executable(&mut disc)?;
    let wanted = if o.pal_comparison { "SCES_000.10" } else { "SCUS_943.01" };
    if revision.exe != wanted {
        return Err(format!(
            "{}: this disc boots {}, but this build cooks {wanted} ({})",
            o.disc.display(),
            revision.exe,
            if o.pal_comparison { "WipEout (Europe) v1.1, the PAL comparison profile" } else { "WipEout (USA), SCUS-94301" }
        ));
    }
    let angle_table = remote_angle::cook(&mut disc)?;
    std::fs::create_dir_all(&o.out).map_err(|e| e.to_string())?;
    write(&o.out.join("remote-atan.bin"), &angle_table)?;
    write(&o.out.join("credits.bin"), &credits::cook(&mut disc)?)?;
    let texture_pack = pack::Pack::new(o.remaster, o.pack.clone());
    let tracks = o.out.join("tracks");
    std::fs::create_dir_all(&tracks).map_err(|e| format!("{}: {e}", tracks.display()))?;
    // The disc's-own-textures copies exist only for a build with a pack.
    if let Ok(entries) = std::fs::read_dir(&tracks) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let id = name.to_str().and_then(|n| n.strip_prefix("chunk_")).and_then(|n| n.split('.').next()).and_then(|n| n.parse::<u32>().ok());
            if id.is_some_and(|id| id >= wo_format::ORIGINAL_TEXTURES) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let wanted: Vec<u8> = match o.track {
        Some(t) => vec![t],
        None => TRACKS.collect(),
    };
    let (mut resident, mut staging, mut retained, mut objects, mut templates, mut sections) = (0, 0, 0, 0, 0, 0);
    // With the remaster on, every track is cooked twice: with the pack's
    // textures (the chunk ids as numbered in wo-format) and with the disc's
    // own, at the same ids plus `wo_format::ORIGINAL_TEXTURES`, which the
    // TEXTURES option picks between when a race loads.
    let original = pack::Pack::open(None);
    let mut variants = vec![(&texture_pack, 0)];
    if texture_pack.is_active() {
        variants.push((&original, wo_format::ORIGINAL_TEXTURES));
    }
    for t in wanted {
        for &(textures, plus) in &variants {
            let cooked = cook_track(&mut disc, t, textures, o.dense_scenery)?;
            resident = resident.max(cooked.resident.len());
            let parsed = wo_format::Track::parse(&cooked.resident).map_err(|e| format!("track {t}: {e:?}"))?;
            sections = usize::max(sections, parsed.sections.len());
            staging = staging.max(cooked.pixels.len());
            retained = retained.max(cooked.retained_words);
            objects = objects.max(cooked.objects);
            templates = templates.max(cooked.templates.len());
            write(&tracks.join(format!("chunk_{}.wtp", plus + wo_format::TEMPLATES_CHUNK_BASE + t as u32)), &cooked.templates)?;
            // WORLD.PAK chunk id = track folder number; its pixels follow at
            // folder + PIXELS_CHUNK_BASE.
            write(&tracks.join(format!("chunk_{}.wot", plus + t as u32)), &cooked.resident)?;
            write(&tracks.join(format!("chunk_{}.wop", plus + wo_format::PIXELS_CHUNK_BASE + t as u32)), &cooked.pixels)?;
        }
        // The original's loading screen for this folder (venue, class and
        // track maps), in its 320x240 version.
        let loading = menu::screen(&mut disc, &format!("WIPEOUT/TEXTURES/NLOAD{t:02}.TIM"))?;
        write(&tracks.join(format!("chunk_{}.wol", wo_format::LOADING_CHUNK_BASE + t as u32)), bytes_of(&loading))?;
    }
    let (common, common_pixels, common_clut_end) = common::cook(&mut disc, &texture_pack)?;
    // Retained packet words of the largest ship model (each racer gets its
    // own retained copy per frame); ships are single-part models.
    // Every race prepares all eight ship models, one per racer, into pools
    // of their summed packet words (the full model and the reduced one).
    let (ship_words, ship_pool, lod_pool, lod_heads, lod_verts, ship_verts) = {
        use wo_format::{head, ship_lod};
        let parsed = wo_format::Common::parse(&common).map_err(|e| format!("common: {e:?}"))?;
        let (mut most, mut pool, mut lod_pool, mut lod_heads, mut lod_verts, mut ship_verts) = (0, 0, 0, 0, 0, 0);
        for i in 0..8 {
            let parts = parsed.parts(wo_format::model::SHIPS + i);
            if parts.len() != 1 {
                return Err(format!("ship model {i} has {} parts, expected one", parts.len()));
            }
            let heads = parsed.bank.heads_of(&parts[0]);
            let verts = parsed.bank.vertices_of(&parts[0]);
            if heads.len() > ship_lod::HEADS_MAX || verts.len() > 0xFF {
                return Err(format!("ship model {i} has {} polygons and {} vertices", heads.len(), verts.len()));
            }
            let words: usize = heads.iter().map(|&h| 1 + head::packet_words(h)).sum();
            most = usize::max(most, words);
            pool += words;
            let mut keep = [false; ship_lod::HEADS_MAX];
            ship_lod::keep(heads, verts, &mut keep);
            let mut used = [false; 256];
            let mut kept = 0;
            for (k, &h) in heads.iter().enumerate().filter(|&(k, _)| keep[k]) {
                kept += 1;
                lod_pool += 1 + head::packet_words(h);
                let _ = k;
                for c in 0..if h & head::QUAD != 0 { 4 } else { 3 } {
                    used[head::corner(h, c) as usize] = true;
                }
            }
            lod_heads = usize::max(lod_heads, kept);
            lod_verts = usize::max(lod_verts, used.iter().filter(|&&u| u).count());
            ship_verts = usize::max(ship_verts, verts.len());
        }
        (most, pool, lod_pool, lod_heads, lod_verts, ship_verts)
    };
    // Keep every original pilot outcome on disc, not in resident RAM.
    for (index, pixels) in portraits::cook(&mut disc)?.into_iter().enumerate() {
        staging = staging.max(pixels.len());
        write(&tracks.join(format!("chunk_{}.wop", wo_format::RESULT_PORTRAIT_CHUNK_BASE + index as u32)), &pixels)?;
    }
    write(&o.out.join("common.woc"), &common)?;
    staging = staging.max(common_pixels.len());
    write(&tracks.join(format!("chunk_{}.wop", wo_format::COMMON_PIXELS_CHUNK)), &common_pixels)?;
    // Menu images, their VRAM art and the sound bank are staged in the
    // renderer's retained packet storage, which is idle outside a race; the
    // menus' models load into the track buffer, empty while they run.
    let menu = menu::cook(&mut disc, &texture_pack, common_clut_end)?;
    staging = staging.max(menu.menu.len()).max(menu.pixels.len());
    resident = resident.max(menu.models.len());
    write(&tracks.join(format!("chunk_{}.wom", wo_format::MENU_CHUNK)), &menu.menu)?;
    write(&tracks.join(format!("chunk_{}.wop", wo_format::MENU_PIXELS_CHUNK)), &menu.pixels)?;
    write(&tracks.join(format!("chunk_{}.wmm", wo_format::MENU_MODELS_CHUNK)), &menu.models)?;
    if texture_pack.is_active() {
        // The disc's own textures: the circuit pictures differ when local
        // images replace them, and the VRAM art and models too when they
        // remaster a pilot's emblem (twice the size, its UVs scaled). Where
        // they are the same the base chunks serve both.
        let plain = menu::cook(&mut disc, &original, common_clut_end)?;
        staging = staging.max(plain.menu.len()).max(plain.pixels.len());
        write(&tracks.join(format!("chunk_{}.wom", wo_format::ORIGINAL_TEXTURES + wo_format::MENU_CHUNK)), &plain.menu)?;
        if plain.pixels != menu.pixels || plain.models != menu.models {
            resident = resident.max(plain.models.len());
            write(&tracks.join(format!("chunk_{}.wop", wo_format::ORIGINAL_TEXTURES + wo_format::MENU_PIXELS_CHUNK)), &plain.pixels)?;
            write(&tracks.join(format!("chunk_{}.wmm", wo_format::ORIGINAL_TEXTURES + wo_format::MENU_MODELS_CHUNK)), &plain.models)?;
        }
    }
    let sound = sound::cook(&mut disc)?;
    staging = staging.max(sound.len());
    write(&tracks.join(format!("chunk_{}.wos", wo_format::SOUND_CHUNK)), &sound)?;
    let sizes = format!(
        "// Generated by host/wo-cook from the cooked tracks.\n\
         /// Largest resident track (no pixels), in sector-rounded bytes.\n\
         pub const TRACK_BYTES_MAX: usize = {};\n\
         /// Largest chunk staged through retained packet storage.\n\
         pub const STAGING_BYTES_MAX: usize = {};\n\
         /// Largest per-frame retained scenery/sky packet bank, in words.\n\
         pub const RETAINED_WORDS_MAX: usize = {retained};\n\
         /// Most scenery/sky objects in one track.\n\
         pub const RETAINED_OBJECTS_MAX: usize = {objects};\n\
         /// Largest polygon template chunk, in bytes.\n\
         pub const TEMPLATE_BYTES_MAX: usize = {templates};\n\
         /// Retained packet words of the largest ship model.\n\
         pub const SHIP_WORDS_MAX: usize = {ship_words};\n\
         /// Retained packet words of all eight ship models.\n\
         pub const SHIP_POOL_WORDS: usize = {ship_pool};\n\
         /// The same for their reduced (distant) models.\n\
         pub const SHIP_LOD_POOL_WORDS: usize = {lod_pool};\n\
         /// Most polygons and vertices of a reduced model.\n\
         pub const SHIP_LOD_HEADS_MAX: usize = {lod_heads};\n\
         pub const SHIP_LOD_VERTS_MAX: usize = {lod_verts};\n\
         /// Most vertices of a ship model.\n\
         pub const SHIP_VERTS_MAX: usize = {ship_verts};\n\
         /// Most sections of a track.\n\
         pub const SECTIONS_MAX: usize = {sections};\n",
        resident.div_ceil(2048) * 2048,
        staging.div_ceil(2048) * 2048,
    );
    write(&o.out.join("sizes.rs"), sizes.as_bytes())?;
    // The original's starting best-time tables, from the user's executable.
    let best = scores::cook(&mut disc)?;
    write(&o.out.join("best_times.rs"), scores::source(&best).as_bytes())?;
    write(&o.out.join("extro_splines.rs"), extro::source(&mut disc)?.as_bytes())?;
    let intro = fmv::cook(&mut disc, &o.out)?;
    write(&o.out.join("fmv.rs"), intro.as_bytes())?;
    Ok(())
}

#[test]
#[ignore = "requires the US disc"]
fn dense_tracks_parse_and_cover_every_selected_surface() {
    let mut disc = iso::Disc::open(&PathBuf::from(std::env::var_os("WO_US_TEST_DISC").unwrap())).unwrap();
    let pack = pack::Pack::open(Some(pack::default_root()));
    assert!(pack.is_active());
    for track in 1..=14 {
        let dir = format!("TRACK{track:02}/SCENE");
        let mut scene = textures(&disc.read(&format!("WIPEOUT/{dir}.CMP")).unwrap(), "SCENE.CMP").unwrap();
        pack.replace(&dir, &mut scene, true).unwrap();
        let expected: &[usize] = match track {
            1 => &[28, 32, 35],
            2 | 3 => &[20, 21, 22],
            4 | 5 => &[17, 30],
            6 => &[29, 31, 35],
            7 | 8 | 11 | 12 => &[24],
            9 => &[0, 45],
            10 | 14 => &[1, 45, 46],
            13 => &[24, 45],
            _ => unreachable!(),
        };
        for (i, t) in scene.iter_mut().enumerate() {
            let (w, h) = mip::texels(t);
            surface::resize(t, track, i);
            let (nw, nh) = mip::texels(t);
            if expected.contains(&i) {
                assert!(nw >= w && nh >= h && nw * nh > w * h, "{dir} entry {i}");
            } else {
                assert_eq!((w, h), (nw, nh), "{dir} entry {i}");
            }
        }
        assert!(expected.iter().all(|&i| i < scene.len()));
        let cooked = cook_track(&mut disc, track, &pack, true).unwrap();
        let base = cook_track(&mut disc, track, &pack, false).unwrap();
        let dense = wo_format::Track::parse(&cooked.resident).unwrap();
        let normal = wo_format::Track::parse(&base.resident).unwrap();
        // Texture placement can change UVs and page IDs. The scene geometry
        // and the size of the retained packet banks must stay unchanged.
        assert_eq!(dense.prim_heads, normal.prim_heads, "{dir} primitive headers");
        assert!(bytes_of(dense.object_vertices) == bytes_of(normal.object_vertices), "{dir} vertices");
        assert_eq!(dense.sprites.len(), normal.sprites.len(), "{dir} sprites");
        assert_eq!(cooked.retained_words, base.retained_words, "{dir} packet bank");
        assert_eq!(cooked.templates.len(), base.templates.len(), "{dir} templates");
        println!("{dir} upload {} -> {} bytes, {} retained words",
            base.pixels.len(), cooked.pixels.len(), cooked.retained_words);
        wo_format::pixel_blocks(&cooked.pixels).unwrap();
    }
}

/// Compare track data directly with two previously measured US builds.
/// This avoids remastering a disc to check a cooker-only refactor.
#[test]
#[ignore = "requires a US disc and both reference track directories"]
fn compare_scenery_profiles() {
    let mut disc = iso::Disc::open(&PathBuf::from(std::env::var_os("WO_US_TEST_DISC").unwrap())).unwrap();
    let pack = pack::Pack::open(Some(pack::default_root()));
    assert!(pack.is_active());
    for (dense, variable) in [(false, "WO_BASE_TRACKS"), (true, "WO_DENSE_TRACKS")] {
        let root = PathBuf::from(std::env::var_os(variable).unwrap());
        for track in 1..=14 {
            let cooked = cook_track(&mut disc, track, &pack, dense).unwrap();
            for (base, ext, bytes) in [
                (0, "wot", cooked.resident),
                (wo_format::PIXELS_CHUNK_BASE, "wop", cooked.pixels),
                (wo_format::TEMPLATES_CHUNK_BASE, "wtp", cooked.templates),
            ] {
                let path = root.join(format!("chunk_{}.{ext}", base + u32::from(track)));
                assert!(std::fs::read(&path).unwrap() == bytes, "{}", path.display());
            }
        }
    }
}

fn main() -> ExitCode {
    match run(&options()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("wo-cook: {e}");
            ExitCode::FAILURE
        }
    }
}
