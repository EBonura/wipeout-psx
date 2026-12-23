//! Shared track texture preparation for the cooker and VRAM diagnostics.
//! The diagnostics must see the same page order, grouped mips, sky and
//! split ice strip as the cooked track.
use crate::{bands, mip, objects, pack, sky, surface, textures, tim, track, vram};
use wo_disc::iso;

// The cooker consumes the geometry and the diagnostic tools inspect the images.
#[allow(dead_code)]
pub struct Placement {
    pub dir: String,
    pub dense: bool,
    pub cooked: track::Cooked,
    pub library: Vec<tim::Tim>,
    pub road: Vec<vram::TexRef>,
    pub scene: Vec<tim::Tim>,
    pub scene_tex: Vec<vram::TexRef>,
    pub scene_prm: Vec<u8>,
    /// Packed scenery and sky before billboard mips, including the ice strip.
    pub surfaces: Vec<tim::Tim>,
    pub sky_tex: Vec<vram::TexRef>,
    pub sky_prm: Vec<u8>,
    pub ice_left: Option<vram::TexRef>,
    pub wide: Option<bands::Banded>,
    pub billboard: Vec<usize>,
    pub vram: vram::Vram,
    pub layout: &'static str,
}

// Each 4bpp page holds 64 road tiles. Firestar's first three materials
// share 58 slots. Fill the remainder with the most common distant tiles,
// so the renderer can keep the same page as the road recedes.
fn firestar_order(track: &track::Cooked, slots: usize) -> Vec<usize> {
    let mut counts = vec![0usize; track.tiles.len()];
    for f in &track.faces {
        counts[f.tile as usize] += 1;
    }
    let mut tiles: Vec<_> = (0..counts.len()).collect();
    tiles.sort_by_key(|&i| std::cmp::Reverse(counts[i]));
    let mut seen = vec![false; slots];
    let mut order = Vec::with_capacity(slots);
    let mut push = |slot: u16| {
        let i = slot as usize;
        if !seen[i] {
            seen[i] = true;
            order.push(i);
        }
    };
    for tile in track.tiles.iter().take(3) {
        for &slot in tile.near.iter().chain(&tile.med) {
            push(slot);
        }
        push(tile.far);
    }
    for i in tiles {
        push(track.tiles[i].far);
    }
    order.extend((0..slots).filter(|&i| !seen[i]));
    order
}

pub fn prepare(disc: &mut iso::Disc, track: u8, pack: &pack::Pack, dense_scenery: bool) -> Result<Placement, String> {
    let dir = format!("WIPEOUT/TRACK{:02}", track);
    let mut read = |name: &str| disc.read(&format!("{dir}/{name}"));

    let mut library = textures(&read("LIBRARY.CMP")?, "LIBRARY.CMP")?;
    pack.replace(&format!("TRACK{track:02}/LIBRARY"), &mut library, false)?;
    let tiles = track::tiles(&read("LIBRARY.TTF")?, library.len())?;
    let cooked = track::cook(&read("TRACK.TRV")?, &read("TRACK.TRF")?, &read("TRACK.TRS")?, tiles)?;

    for (i, tile) in library.iter().enumerate() {
        if tile.bpp != 4 || tile.w != 8 || tile.h != 32 {
            return Err(format!("LIBRARY.CMP entry {i} is not a 32x32 4bpp tile"));
        }
    }
    let mut scene = textures(&read("SCENE.CMP")?, "SCENE.CMP")?;
    let source_sizes: Vec<_> = scene.iter().map(|t| {
        let (w, h) = mip::texels(t);
        (w as u16, h as u16)
    }).collect();
    let scene_scale = pack.replace(&format!("TRACK{track:02}/SCENE"), &mut scene, true)?;
    let dense = dense_scenery && pack.is_active();
    if dense {
        for (i, t) in scene.iter_mut().enumerate() {
            surface::resize(t, track, i);
        }
    }
    let mut sky = textures(&read("SKY.CMP")?, "SKY.CMP")?;
    pack.replace(&format!("TRACK{track:02}/SKY"), &mut sky, false)?;
    let sky_prm = read("SKY.PRM")?;
    let wide = if pack.is_active() { sky::prepare(&mut sky, &sky_prm)? } else { None };
    // Scenery and sky packed as one group, tallest first, so the tall sky
    // still finds a column when the pack makes scenery textures bigger.
    let mut both: Vec<tim::Tim> = scene.iter().chain(&sky).cloned().collect();
    let source = format!("{dir}/LIBRARY.CMP");
    let order: Vec<_> = if dense && track == 14 {
        firestar_order(&cooked, library.len())
    } else {
        (0..library.len()).collect()
    };
    // Karbonis interleaves the terrain (0, 17) and the trees (1) in the
    // ordering table. Keep their page resident without changing draw order.
    let n = both.len();
    let group: &[usize] = match track {
        4 | 5 if scene_scale.iter().all(|&s| s == 1)
            && [(0, 16, 64), (1, 25, 100), (17, 32, 128)].iter().all(|&(i, w, h)| {
                scene.get(i).is_some_and(|t| {
                    (t.bpp, t.w, t.h) == (4, w, h)
                        || (i == 17 && (t.bpp, t.w, t.h) == (4, 36, 144))
                })
            }) => {
                both.extend([mip::shrink(&scene[1], 1), mip::shrink(&scene[1], 2)]);
                &[0, 1, 17, n, n + 1]
            }
        1 => &[8, 27, 35],
        6 => &[9, 28, 35],
        2 if dense => &[0, 8, 20, 21, 27],
        2 | 3 => &[0, 20, 21],
        7 => &[1, 24, 35],
        12 => &[1, 24, 37],
        8 => &[1, 2, 14],
        // Keep the ice and its bordering surfaces together on Silverstream.
        9 if dense => &[0, 3, 44, 46],
        14 if dense => &[0, 2, 6, 45],
        // Keep hot Firestar Venom surface textures together when the sky is wide.
        10 if wide.is_some() => &[0, 1, 2, 29],
        11 => &[4, 5, 14],
        10 | 14 => &[0, 2, 45],
        _ => &[],
    };
    let split_ice = dense && track == 9 && source_sizes.first() == Some(&(128, 128))
        && scene_scale.first() == Some(&1) && both[0].w == 40 && both[0].h == 128;
    if split_ice {
        let left = surface::split_ice(&mut both[0]);
        both.push(left);
    }
    let grouped = if !group.is_empty() && group.iter().all(|&i| i < both.len()) {
        vram::place_track(&library, &order, &both, &source, group).ok()
    } else { None };
    let placed = match grouped {
        Some(p) => p,
        None => vram::place_track(&library, &order, &both[..n + usize::from(split_ice)], &source, &[])?,
    };
    let mut vram = placed.vram;

    let mut scene_tex = placed.rest;
    let layout = placed.layout;
    let ice_left = if split_ice { Some(scene_tex.pop().ok_or("missing ice strip")?) } else { None };
    let tree_mips = scene_tex.split_off(n);
    let sky_tex = scene_tex.split_off(scene.len());
    for (t, size) in scene_tex.iter_mut().zip(source_sizes) {
        t.source_size = (size != (t.w, t.h)).then_some(size);
    }
    // Place the remaining half and quarter size copies after the scene.
    let scene_prm = read("SCENE.PRM")?;
    if std::env::var("WO_TEXSTAT").is_ok() {
        for (i, (tim, t)) in sky.iter().zip(&sky_tex).enumerate() {
            let (tw, th) = mip::texels(tim);
            eprintln!("skystat {dir} {i} {tw}x{th} {}bpp tpage {:04x} uv {},{} clut {}", tim.bpp, t.tpage, t.u, t.v, t.clut);
        }
        let polys = objects::textured_polys(&scene_prm).map_err(|e| format!("SCENE.PRM: {e}"))?;
        let mut count = vec![0usize; scene.len()];
        for p in &polys { if let Some(c) = count.get_mut(p.1 as usize) { *c += 1; } }
        for (i, (tim, t)) in scene.iter().zip(&scene_tex).enumerate() {
            let (tw, th) = mip::texels(tim);
            eprintln!("texstat {dir} {i} {tw}x{th} {}bpp tpage {:04x} uv {},{} polys {} clut {}", tim.bpp, t.tpage, t.u, t.v, count[i], t.clut);
        }
    }
    let mut billboard: Vec<usize> = objects::sprite_textures(&scene_prm).map_err(|e| format!("SCENE.PRM: {e}"))?.into_iter().map(|t| t as usize).collect();
    billboard.sort_unstable();
    billboard.dedup();
    for &i in &billboard {
        let (Some(tim), Some(t)) = (scene.get(i), scene_tex.get(i)) else { continue };
        let (tw, th) = mip::texels(tim);
        if t.source_size.is_some() || tw < mip::MIN_TEXELS as usize || th < mip::MIN_TEXELS as usize {
            continue;
        }
        let mut mips = [0u32; 2];
        for level in 1..=2u32 {
            let r = if i == 1 && !tree_mips.is_empty() {
                tree_mips[level as usize - 1]
            } else {
                let m = mip::shrink(tim, level);
                vram.place_named(&m, &format!("{dir}/SCENE.CMP mip{level}"), i)?
            };
            if r.clut != t.clut {
                return Err(format!("SCENE.CMP entry {i}: mip {level} CLUT moved"));
            }
            mips[level as usize - 1] = r.u as u32 | (r.v as u32) << 8 | (r.tpage as u32) << 16;
        }
        let lum: Vec<String> = (0..3).map(|l| { let m = if l == 0 { tim.clone() } else { mip::shrink(tim, l) }; let (y, c) = mip::mean_luminance(&m); format!("{y:.4}/{c:.2}") }).collect();
        eprintln!("{dir}: billboard texture {i} ({tw}x{th}, {}bpp) mips {:08x} {:08x} luminance/opaque {}", tim.bpp, mips[0], mips[1], lum.join(" "));
        scene_tex[i].mips = mips;
    }
    both.truncate(n + usize::from(split_ice));
    Ok(Placement {
        dir, dense, cooked, library, road: placed.library, scene, scene_tex, scene_prm,
        surfaces: both, sky_tex, sky_prm, ice_left, wide, billboard, vram, layout,
    })
}
