//! `.PRM` object files (scenery, sky), big-endian, into [`wo_format`]
//! objects and GPU packet templates.
//!
//! The light-sourced primitive types carry precomputed colours as well as
//! normals; they are drawn with those colours, like their unlit twins.

use wo_format::{head, Object, Sprite, Vertex, MAX_POINTS};

/// What an [`Item`] is; only the cooker needs the distinction.
mod prim_kind {
    pub const POLY: u8 = 0;
    pub const SPRITE: u8 = 1;
}

mod prim_flags {
    pub const SINGLE_SIDED: u8 = 1;
}

use crate::vram::TexRef;

const OBJECT_HEADER: usize = 16 + 128;

/// Original primitive flags.
const PRM_SINGLE_SIDED: i16 = 1;
const PRM_SHIP_ENGINE: i16 = 2;
const PRM_TRANSLUCENT: i16 = 4;

/// Texture index a glowing polygon uses in its one-texture list.
const GLOW_TEXTURE: i16 = 0;

/// The ship engine glow's colour, drawn additively.
const ENGINE_COLOR: u32 = 180 | 97 << 8 | 120 << 16;

pub struct Options {
    /// Replaces every object's origin (the sky sits around the camera,
    /// models at their instance's position).
    pub origin: Option<[i32; 3]>,
    /// Centre parts on their bounding box (scenery, sky), vertices stored
    /// around the centre's grid point (`wo_format::section_origin`), rather
    /// than on the model's own origin (models drawn rotated).
    pub center: bool,
    /// Colour engine primitives as glows and find the exhaust plume tips.
    pub engines: bool,
    /// Draw every untextured polygon as an additive glow over this (white)
    /// texture, in this colour: the weapon shield's bubble. Untextured
    /// translucency would take whatever blend mode the last textured
    /// polygon left.
    pub glow: Option<(TexRef, u32)>,
    /// The first this many polygons keep a colour per corner, even when
    /// their corners share one: the guest recolours them (the mines' lights).
    pub recolored: usize,
    /// Only objects whose name starts with this keep them (empty: all):
    /// the start gantries' lights, which the race recolours.
    pub recolored_names: &'static str,
}

/// One source object: its parts, and for ships the vertices the exhaust
/// plume animates (indices local to its only part).
pub struct Model {
    pub name: String,
    pub first_part: usize,
    pub part_count: usize,
    pub plume: [Option<u8>; 3],
    /// The object's origin in the file (a scenery object's position).
    pub origin: [i32; 3],
}

pub struct Cooked {
    pub objects: Vec<Object>,
    pub vertices: Vec<Vertex>,
    pub heads: Vec<u32>,
    pub words: Vec<u32>,
    pub sprites: Vec<Sprite>,
    pub prim_count: usize,
    pub sprite_count: usize,
}

impl Cooked {
    pub fn new() -> Self {
        Self { objects: Vec::new(), vertices: Vec::new(), heads: Vec::new(), words: Vec::new(), sprites: Vec::new(), prim_count: 0, sprite_count: 0 }
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        let s = self.b.get(self.at..self.at + n).ok_or("PRM ends early")?;
        self.at += n;
        Ok(s)
    }
    fn i16(&mut self) -> Result<i16, String> {
        let s = self.take(2)?;
        Ok(i16::from_be_bytes([s[0], s[1]]))
    }
    fn i32(&mut self) -> Result<i32, String> {
        let s = self.take(4)?;
        Ok(i32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    /// A colour as the GPU takes it; the file stores r, g, b, pad.
    fn color(&mut self) -> Result<u32, String> {
        let s = self.take(4)?;
        Ok(u32::from(s[0]) | u32::from(s[1]) << 8 | u32::from(s[2]) << 16)
    }
    fn skip(&mut self, n: usize) -> Result<(), String> {
        self.take(n).map(|_| ())
    }
}

/// One primitive as read: corners, colours, texture and UVs.
struct Poly {
    corners: Vec<i16>,
    colors: Vec<u32>,
    texture: Option<(i16, Vec<(u8, u8)>)>,
}

/// Reads `n` coords, then the texture fields if `textured`, in the file's
/// order for the given layout.
fn corners(r: &mut Reader, n: usize) -> Result<Vec<i16>, String> {
    (0..n).map(|_| r.i16()).collect()
}

fn texture(r: &mut Reader, n: usize) -> Result<(i16, Vec<(u8, u8)>), String> {
    let tex = r.i16()?;
    r.skip(4)?; // cba, tsb: the original's VRAM words, replaced by ours
    let uvs = (0..n).map(|_| Ok((r.u8()?, r.u8()?))).collect::<Result<_, String>>()?;
    Ok((tex, uvs))
}

fn colors(r: &mut Reader, n: usize) -> Result<Vec<u32>, String> {
    (0..n).map(|_| r.color()).collect()
}

enum Read {
    Poly(Poly),
    Sprite { coord: i16, w: i16, h: i16, tex: i16, color: u32, top: bool },
    Nothing,
}

fn read_prim(r: &mut Reader, kind: i16) -> Result<Read, String> {
    let poly = |corners, colors, texture| Ok(Read::Poly(Poly { corners, colors, texture }));
    match kind {
        // F3, FT3, F4, FT4
        1 => {
            let c = corners(r, 3)?;
            r.skip(2)?;
            poly(c, colors(r, 1)?, None)
        }
        2 => {
            let c = corners(r, 3)?;
            let t = texture(r, 3)?;
            r.skip(2)?;
            poly(c, colors(r, 1)?, Some(t))
        }
        3 => {
            let c = corners(r, 4)?;
            poly(c, colors(r, 1)?, None)
        }
        4 => {
            let c = corners(r, 4)?;
            let t = texture(r, 4)?;
            r.skip(2)?;
            poly(c, colors(r, 1)?, Some(t))
        }
        // G3, GT3, G4, GT4
        5 => {
            let c = corners(r, 3)?;
            r.skip(2)?;
            poly(c, colors(r, 3)?, None)
        }
        6 => {
            let c = corners(r, 3)?;
            let t = texture(r, 3)?;
            r.skip(2)?;
            poly(c, colors(r, 3)?, Some(t))
        }
        7 => {
            let c = corners(r, 4)?;
            poly(c, colors(r, 4)?, None)
        }
        8 => {
            let c = corners(r, 4)?;
            let t = texture(r, 4)?;
            r.skip(2)?;
            poly(c, colors(r, 4)?, Some(t))
        }
        // TSPR, BSPR
        10 | 11 => Ok(Read::Sprite {
            coord: r.i16()?,
            w: r.i16()?,
            h: r.i16()?,
            tex: r.i16()?,
            color: r.color()?,
            top: kind == 10,
        }),
        // LSF3, LSFT3, LSF4, LSFT4: one normal index
        12 => {
            let c = corners(r, 3)?;
            r.skip(2)?;
            poly(c, colors(r, 1)?, None)
        }
        13 => {
            let c = corners(r, 3)?;
            r.skip(2)?;
            let t = texture(r, 3)?;
            poly(c, colors(r, 1)?, Some(t))
        }
        14 => {
            let c = corners(r, 4)?;
            r.skip(4)?;
            poly(c, colors(r, 1)?, None)
        }
        15 => {
            let c = corners(r, 4)?;
            r.skip(2)?;
            let t = texture(r, 4)?;
            poly(c, colors(r, 1)?, Some(t))
        }
        // LSG3, LSGT3, LSG4, LSGT4: a normal per corner
        16 => {
            let c = corners(r, 3)?;
            r.skip(6)?;
            poly(c, colors(r, 3)?, None)
        }
        17 => {
            let c = corners(r, 3)?;
            r.skip(6)?;
            let t = texture(r, 3)?;
            poly(c, colors(r, 3)?, Some(t))
        }
        18 => {
            let c = corners(r, 4)?;
            r.skip(8)?;
            poly(c, colors(r, 4)?, None)
        }
        19 => {
            let c = corners(r, 4)?;
            r.skip(8)?;
            let t = texture(r, 4)?;
            r.skip(2)?;
            poly(c, colors(r, 4)?, Some(t))
        }
        // Spline, infinite, point and spot lights: no geometry.
        20 => r.skip(52).map(|_| Read::Nothing),
        21 => r.skip(12).map(|_| Read::Nothing),
        22 => r.skip(24).map(|_| Read::Nothing),
        23 => r.skip(36).map(|_| Read::Nothing),
        other => Err(format!("primitive type {other} is not supported")),
    }
}

/// UVs past their texture's edge, clamped (a few ship polygons have them;
/// the PC rewrite's atlas samples whatever lies next to the texture).
pub static CLAMPED_UVS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn uv_word(tex: &TexRef, uv: (u8, u8), high: u16) -> Result<u32, String> {
    let (mut cu, mut cv) = (uv.0 as u16, uv.1 as u16);
    let (w, h) = tex.source_size.unwrap_or((tex.w, tex.h));
    if cu > w || cv > h {
        CLAMPED_UVS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        cu = cu.min(w - 1);
        cv = cv.min(h - 1);
    }
    // Map shared UVs consistently even for fractional ratios. Identity also
    // covers empty placeholder textures, whose dimensions can be zero.
    let map = |v: u16, from: u16, to: u16| {
        if from == to { return v; }
        ((u32::from(v) * u32::from(to) + u32::from(from / 2)) / u32::from(from)) as u16
    };
    let (cu, cv) = (map(cu, w, tex.w), map(cv, h, tex.h));
    let u = tex.u as u32 + cu as u32;
    let v = tex.v as u32 + cv as u32;
    if u > 255 || v > 255 {
        return Err(format!("UV {uv:?} leaves its texture page"));
    }
    Ok(u | v << 8 | (high as u32) << 16)
}

fn texref(textures: &[TexRef], index: i16) -> Result<&TexRef, String> {
    textures.get(index as usize).ok_or_else(|| format!("texture {index} of {}", textures.len()))
}

/// The GP0 packet without its vertex words (see [`wo_format::head`]).
fn template(p: &Poly, translucent: Option<u16>, textures: &[TexRef], force_gouraud: bool) -> Result<Vec<u32>, String> {
    let n = p.corners.len();
    // A constant textured tint interpolates to itself at every pixel.
    // Flat textured polygons retain the same modulation/dither behaviour,
    // while avoiding Gouraud setup and redundant colour words. Keep plain
    // untextured Gouraud polygons: their dithering rules differ from flat.
    let uniform_textured = p.texture.is_some() && p.colors.iter().all(|&c| c == p.colors[0]);
    let gouraud = p.colors.len() > 1 && (!uniform_textured || force_gouraud);
    let mut cmd = 0x20u32 | if n == 4 { 0x08 } else { 0 } | if gouraud { 0x10 } else { 0 };
    let tex = match &p.texture {
        Some((index, uvs)) => {
            cmd |= 0x04;
            Some((texref(textures, *index)?, uvs))
        }
        None => None,
    };
    // Translucent textured polygons: the blend mode rides in the texture
    // page word (0: half, 1: add).
    let abr = match translucent {
        Some(abr) if tex.is_some() => {
            cmd |= 0x02;
            abr << 5
        }
        _ => 0,
    };
    let mut words = Vec::new();
    for i in 0..n {
        if i == 0 || gouraud {
            words.push(p.colors[i] | if i == 0 { cmd << 24 } else { 0 });
        }
        if let Some((t, uvs)) = tex {
            let high = match i {
                0 => t.clut,
                1 => t.tpage | abr,
                _ => 0,
            };
            words.push(uv_word(t, uvs[i], high)?);
        }
    }
    Ok(words)
}

fn push_poly(out: &mut Cooked, corners: [u8; 4], single_sided: bool, words: &[u32]) {
    let cmd = words[0] >> 24;
    let h = head::pack(corners, cmd & 0x10 != 0, cmd & 0x04 != 0, cmd & 0x08 != 0, single_sided);
    debug_assert_eq!(head::template_words(h), words.len());
    out.heads.push(h);
    out.words.extend_from_slice(words);
    out.prim_count += 1;
}

struct Item {
    /// Object-local vertex indices.
    corners: Vec<usize>,
    kind: u8,
    flags: u8,
    words: Vec<u32>,
}

/// Appends every object in `prm` to `out`, split into parts of at most
/// [`MAX_POINTS`] vertices. `origin` overrides the file's
/// origins (the sky is drawn around the camera).
pub fn cook(prm: &[u8], textures: &[TexRef], out: &mut Cooked, opts: &Options) -> Result<Vec<Model>, String> {
    cook_scenery(prm, textures, out, opts, Mapping::Original)
}

pub enum Mapping<'a> {
    Original,
    /// One texture reference per textured polygon, in PRM order.
    Sky(&'a [TexRef]),
    /// The left edge of Silverstream's first scene texture.
    Ice(TexRef),
}

pub fn cook_scenery(prm: &[u8], textures: &[TexRef], out: &mut Cooked, opts: &Options, mapping: Mapping<'_>) -> Result<Vec<Model>, String> {
    let mut polygon = 0;
    let origin = opts.origin;
    let mut r = Reader { b: prm, at: 0 };
    let mut models = Vec::new();
    while r.at < prm.len() {
        let start = r.at;
        let name = String::from_utf8_lossy(r.take(16)?.split(|&b| b == 0).next().unwrap_or_default()).into_owned();
        let vertex_count = r.i16()? as usize;
        r.skip(6)?;
        let normal_count = r.i16()? as usize;
        r.skip(6)?;
        let prim_count = r.i16()? as usize;
        // Padding and pointer, three words, extent, flags, next, then the
        // relative rotation; the origin sits at byte 84.
        r.skip(6 + 12 + 4 + 4 + 4 + 18 + 2)?;
        let file_origin = [r.i32()?, r.i32()?, r.i32()?];
        r.at = start + OBJECT_HEADER;
        let what = |e: String| format!("object {name}: {e}");


        let vertex_start = out.vertices.len();
        for _ in 0..vertex_count {
            let v = Vertex { x: r.i16()?, y: r.i16()?, z: r.i16()?, _pad: 0 };
            r.skip(2)?;
            out.vertices.push(v);
        }
        r.skip(normal_count * 8)?;
        let object_vertices = &out.vertices[vertex_start..].to_vec();
        out.vertices.truncate(vertex_start);

        // Read every primitive first: an object with more vertices than
        // the guest's point store is split into parts that fit.
        let mut items: Vec<Item> = Vec::with_capacity(prim_count);
        let mut engine_corners: Vec<usize> = Vec::new();
        for index in 0..prim_count {
            let kind = r.i16()?;
            let flag = r.i16()?;
            let corner = |c: i16| -> Result<usize, String> {
                if c < 0 || c as usize >= vertex_count {
                    return Err(format!("corner {c} of {vertex_count} vertices"));
                }
                Ok(c as usize)
            };
            match read_prim(&mut r, kind).map_err(what)? {
                Read::Poly(mut p) => {
                    let corners = p.corners.iter().map(|&c| corner(c)).collect::<Result<Vec<_>, _>>().map_err(what)?;
                    if let (Some((_, color)), None) = (opts.glow, &p.texture) {
                        p.colors.iter_mut().for_each(|c| *c = color);
                        p.texture = Some((GLOW_TEXTURE, vec![(0, 0); p.corners.len()]));
                    }
                    let engine = opts.engines && flag & PRM_SHIP_ENGINE != 0;
                    if engine {
                        p.colors.iter_mut().for_each(|c| *c = ENGINE_COLOR);
                        engine_corners.extend_from_slice(&corners);
                    }
                    let glow = opts.glow.is_some();
                    // The shield's bubble adds a quarter of its shimmer (the
                    // guest recolours its corners every frame); engines add.
                    let translucent = if glow { Some(3) } else if engine { Some(1) } else if flag & PRM_TRANSLUCENT != 0 { Some(0) } else { None };
                    let glow_list;
                    let list = match opts.glow {
                        Some((t, _)) => {
                            glow_list = vec![t; 1];
                            &glow_list[..]
                        }
                        None => textures,
                    };
                    let list = match (&mapping, &mut p.texture) {
                        (Mapping::Ice(strip), Some((0, uvs))) => {
                            if crate::surface::ice_uvs(uvs)? { std::slice::from_ref(strip) } else { list }
                        }
                        (Mapping::Sky(refs), Some((_, uvs))) => {
                            for (u, _) in uvs { *u = u.checked_mul(2).ok_or("sky U overflow")?; }
                            let tex = refs.get(polygon).ok_or("missing sky palette")?;
                            polygon += 1;
                            std::slice::from_ref(tex)
                        }
                        _ => list,
                    };
                    let words = template(&p, translucent, list, glow || (index < opts.recolored && name.starts_with(opts.recolored_names))).map_err(what)?;
                    let flags = if flag & PRM_SINGLE_SIDED != 0 { prim_flags::SINGLE_SIDED } else { 0 };
                    items.push(Item { corners, kind: prim_kind::POLY, flags, words });
                }
                Read::Sprite { coord, w, h, tex, color, top } => {
                    let t = texref(textures, tex).map_err(what)?;
                    let (u1, v1) = ((t.w - 1).min(255) as u8, (t.h - 1).min(255) as u8);
                    let words = vec![
                        0x2C00_0000 | color,
                        uv_word(t, (0, 0), t.clut).map_err(what)?,
                        uv_word(t, (u1, 0), t.tpage).map_err(what)?,
                        uv_word(t, (0, v1), 0).map_err(what)?,
                        uv_word(t, (u1, v1), 0).map_err(what)?,
                        (w as u16 as u32 / 2) | (h as u16 as u32) << 16,
                        top as u32,
                        t.mips[0],
                        t.mips[1],
                        t.spans as u32,
                    ];
                    items.push(Item { corners: vec![corner(coord).map_err(what)?], kind: prim_kind::SPRITE, flags: 0, words });
                    out.sprite_count += 1;
                }
                Read::Nothing => {}
            }
        }

        let fv: Vec<[f64; 3]> = object_vertices.iter().map(|v| [v.x as f64, v.y as f64, v.z as f64]).collect();
        let base = origin.unwrap_or(file_origin);
        // Grouping primitives by facing, so parts could be rejected whole by
        // a normal cone, was measured and lost: the per-part overhead cost
        // more than the few parts it rejected (see docs/STATUS.md).
        let everything: Vec<usize> = (0..items.len()).collect();
        let first_part = out.objects.len();
        // Plume tips: vertices more than three engine polygons share.
        let mut tips: Vec<usize> = Vec::new();
        for &c in &engine_corners {
            if engine_corners.iter().filter(|&&d| d == c).count() > 3 && !tips.contains(&c) && tips.len() < 3 {
                tips.push(c);
            }
        }
        let mut plume = [None; 3];
        {
            let mut rest = &everything[..];
            loop {
                // Greedily take primitives until one would overflow the part.
                let mut local: Vec<usize> = Vec::new();
                let mut take = 0;
                for &i in rest {
                    let item = &items[i];
                    let new = item.corners.iter().filter(|c| !local.contains(c)).count();
                    if local.len() + new > MAX_POINTS {
                        break;
                    }
                    for &c in &item.corners {
                        if !local.contains(&c) {
                            local.push(c);
                        }
                    }
                    take += 1;
                }
                if take == 0 && !rest.is_empty() {
                    return Err(what("a primitive does not fit the point store".into()));
                }
                let taken = &rest[..take];
                rest = &rest[take..];
                // The part's vertices are stored around their bounding box's
                // centre, which becomes the part's origin, so its sphere is
                // tight. A part spanning the whole 16-bit range keeps the
                // file's origin.
                let bounds = |k: usize| {
                    let (lo, hi) = local.iter().fold((i32::MAX, i32::MIN), |(lo, hi), &c| (lo.min(fv[c][k] as i32), hi.max(fv[c][k] as i32)));
                    if local.is_empty() { 0 } else { (lo + hi).div_euclid(2) }
                };
                let mut mid = [bounds(0), bounds(1), bounds(2)];
                let fits = |mid: [i32; 3]| local.iter().all(|&c| (0..3).all(|k| (fv[c][k] as i32 - mid[k]).abs() <= i16::MAX as i32));
                if !opts.center || !fits(mid) {
                    mid = [0; 3];
                }
                if !tips.is_empty() && out.objects.len() == first_part {
                    for (k, tip) in tips.iter().enumerate() {
                        plume[k] = local.iter().position(|l| l == tip).map(|i| i as u8);
                    }
                }
                let part_vertices = out.vertices.len();
                let origin = [base[0] + mid[0], base[1] + mid[1], base[2] + mid[2]];
                // Centred parts (scenery, sky) store their vertices around
                // the centre's grid point, as track sections do (see
                // `wo_format::section_origin`): the guest then places every
                // part exactly, so a corner two parts share lands on one
                // pixel. Others keep them around the origin they draw from.
                let anchor = if opts.center {
                    let g = wo_format::section_origin(origin);
                    [g[0] - base[0], g[1] - base[1], g[2] - base[2]]
                } else { mid };
                let mut radius = 0f64;
                for &c in &local {
                    let v = object_vertices[c];
                    let d = [v.x as i32 - mid[0], v.y as i32 - mid[1], v.z as i32 - mid[2]];
                    let s = [v.x as i32 - anchor[0], v.y as i32 - anchor[1], v.z as i32 - anchor[2]];
                    if d.iter().chain(&s).any(|&x| x < i16::MIN as i32 || x > i16::MAX as i32) {
                        return Err(what("a part vertex is too far from the part centre".into()));
                    }
                    radius = radius.max(((d[0] as f64).powi(2) + (d[1] as f64).powi(2) + (d[2] as f64).powi(2)).sqrt());
                    out.vertices.push(Vertex { x: s[0] as i16, y: s[1] as i16, z: s[2] as i16, _pad: 0 });
                }
                let head_start = out.heads.len();
                let word_start = out.words.len();
                let sprite_start = out.sprites.len();
                for &i in taken {
                    let item = &items[i];
                    let mut corners = [0u8; 4];
                    for (k, c) in item.corners.iter().enumerate() {
                        corners[k] = local.iter().position(|l| l == c).unwrap() as u8;
                    }
                    if item.kind == prim_kind::POLY {
                        push_poly(out, corners, item.flags & prim_flags::SINGLE_SIDED != 0, &item.words);
                    } else {
                        let w = &item.words;
                        out.sprites.push(Sprite {
                            corner: corners[0],
                            anchor_top: w[6] as u8,
                            half_w: w[5] as u16,
                            h: (w[5] >> 16) as u16,
                            spans: w[9] as u16,
                            words: [w[0], w[1], w[2], w[3], w[4]],
                            mips: [w[7], w[8]],
                        });
                    }
                }
                out.objects.push(Object {
                    origin,
                    vertex_start: part_vertices as u16,
                    vertex_count: local.len() as u16,
                    head_start: head_start as u32,
                    word_start: word_start as u32,
                    // One unit more for the centroid's rounding.
                    radius: (radius.ceil() + 1.0).min(u16::MAX as f64) as u16,
                    prim_count: (out.heads.len() - head_start) as u16,
                    sprite_start: sprite_start as u16,
                    sprite_count: (out.sprites.len() - sprite_start) as u16,
                });
                if rest.is_empty() {
                    break;
                }
            }
        }
        if out.vertices.len() > u16::MAX as usize {
            return Err("more object vertices than 16-bit indices".into());
        }
        models.push(Model { name, first_part, part_count: out.objects.len() - first_part, plume, origin: file_origin });
    }
    if matches!(mapping, Mapping::Sky(refs) if refs.len() != polygon) { return Err("unused sky palettes".into()); }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture_ref() -> TexRef {
        TexRef { clut: 123, tpage: 456, u: 0, v: 0, w: 32, h: 32, source_size: None, mips: [0; 2], spans: 0 }
    }

    #[test]
    fn constant_textured_colours_use_flat_packets_without_changing_uvs() {
        for n in [3, 4] {
            let p = Poly {
                corners: (0..n as i16).collect(), colors: vec![0x123456; n],
                texture: Some((0, vec![(0, 0), (31, 0), (0, 31), (31, 31)][..n].to_vec())),
            };
            for translucent in [None, Some(1)] {
                let words = template(&p, translucent, &[texture_ref()], false).unwrap();
                assert_eq!(words.len(), n + 1);
                assert_eq!(words[0], (if n == 4 { 0x2c000000 } else { 0x24000000 })
                    | if translucent.is_some() { 0x02000000 } else { 0 } | 0x123456);
                assert_eq!(words[1], 123 << 16);
                assert_eq!(words[2], (456 << 16) | translucent.map_or(0, |abr| abr as u32) << 21 | 31);
                assert_eq!(words[3], 31 << 8);
                if n == 4 { assert_eq!(words[4], (31 << 8) | 31); }
            }
        }
    }

    #[test]
    fn even_one_different_channel_keeps_gouraud_interpolation() {
        let p = Poly { corners: vec![0, 1, 2], colors: vec![0x123456, 0x123457, 0x123456],
            texture: Some((0, vec![(0, 0); 3])) };
        let words = template(&p, None, &[texture_ref()], false).unwrap();
        assert_eq!(words.len(), 6);
        assert_eq!(words[0], 0x34123456);
        assert_eq!(words[2], 0x123457);
    }

    #[test]
    fn fractional_surface_maps_shared_edges_and_rounds_once() {
        let t = TexRef { u: 8, v: 12, w: 216, h: 144, source_size: Some((144,96)), ..texture_ref() };
        assert_eq!(uv_word(&t, (1, 1), 1).unwrap(), 1 << 16 | 14 << 8 | 10);
        assert_eq!(uv_word(&t, (144, 96), 0).unwrap(), 156 << 8 | 224);
        let over = TexRef { u: 40, ..t };
        assert!(uv_word(&over, (144, 96), 0).is_err());
    }

    #[test]
    fn doubled_texture_doubles_uvs_within_its_page() {
        // A 32x20 disc texture replaced by a 64x40 remaster at (64, 8).
        let t = TexRef { clut: 0, tpage: 0, u: 64, v: 8, w: 64, h: 40, source_size: Some((32, 20)), mips: [0; 2], spans: 0 };
        assert_eq!(uv_word(&t, (10, 5), 0).unwrap(), (64 + 20) | (8 + 10) << 8);
        // The far edge lands on the remaster's own edge.
        assert_eq!(uv_word(&t, (32, 20), 0).unwrap(), (64 + 64) | (8 + 40) << 8);
        // A UV past the disc texture's edge clamps to its last texel first.
        assert_eq!(uv_word(&t, (40, 30), 0).unwrap(), (64 + 62) | (8 + 38) << 8);
    }

    #[test]
    fn constant_untextured_colours_keep_gouraud_dithering_rules() {
        let p = Poly { corners: vec![0, 1, 2], colors: vec![0x123456; 3], texture: None };
        assert_eq!(template(&p, None, &[], false).unwrap(), [0x30123456, 0x123456, 0x123456]);
    }
}

/// The texture index of every billboard in a PRM.
pub fn sprite_textures(prm: &[u8]) -> Result<Vec<i16>, String> {
    let mut out = Vec::new();
    let mut r = Reader { b: prm, at: 0 };
    while r.at < prm.len() {
        let start = r.at;
        r.skip(16)?;
        let vertices = r.i16()? as usize;
        r.skip(6)?;
        let normals = r.i16()? as usize;
        r.skip(6)?;
        let count = r.i16()? as usize;
        r.at = start + OBJECT_HEADER;
        r.skip((vertices + normals) * 8)?;
        for _ in 0..count {
            let kind = r.i16()?;
            r.skip(2)?;
            if let Read::Sprite { tex, .. } = read_prim(&mut r, kind)? {
                out.push(tex);
            }
        }
    }
    Ok(out)
}

/// The native GPU permits UVs past an individual TIM rectangle. Determine
/// each model's full sampling footprint before relocating its texture.
pub fn texture_bounds(prm: &[u8], texture_count: usize) -> Result<Vec<(u16,u16)>,String> {
    let mut out=vec![(0,0);texture_count];
    let mut r=Reader{b:prm,at:0};
    while r.at<prm.len() {
        let start=r.at;r.skip(16)?;let vertices=r.i16()? as usize;r.skip(6)?;
        let normals=r.i16()? as usize;r.skip(6)?;let count=r.i16()? as usize;
        r.at=start+OBJECT_HEADER;r.skip((vertices+normals)*8)?;
        for _ in 0..count {
            let kind=r.i16()?;r.skip(2)?;
            if let Read::Poly(p)=read_prim(&mut r,kind)? {if let Some((tex,uvs))=p.texture {
                let bound=out.get_mut(tex as usize).ok_or("ship texture index out of range")?;
                for (u,v) in uvs {bound.0=bound.0.max(u as u16+1);bound.1=bound.1.max(v as u16+1);}
            }}
        }
    }
    Ok(out)
}

/// Every textured polygon of a PRM as (object, texture, UVs, world
/// corners). Not used by the cooker; host/wo-gfx shares this module and
/// ranks scenery textures by on-screen size with it.
#[allow(dead_code, clippy::type_complexity)]
pub fn textured_polys(prm: &[u8]) -> Result<Vec<(usize, i16, Vec<(u8, u8)>, Vec<[i32; 3]>)>, String> {
    let mut out = Vec::new();
    let mut r = Reader { b: prm, at: 0 };
    let mut object = 0;
    while r.at < prm.len() {
        let start = r.at;
        r.skip(16)?;
        let vertex_count = r.i16()? as usize;
        r.skip(6)?;
        let normal_count = r.i16()? as usize;
        r.skip(6)?;
        let prim_count = r.i16()? as usize;
        r.skip(6 + 12 + 4 + 4 + 4 + 18 + 2)?;
        let origin = [r.i32()?, r.i32()?, r.i32()?];
        r.at = start + OBJECT_HEADER;
        let mut verts = Vec::with_capacity(vertex_count);
        for _ in 0..vertex_count {
            let v = [r.i16()? as i32, r.i16()? as i32, r.i16()? as i32];
            r.skip(2)?;
            verts.push([origin[0] + v[0], origin[1] + v[1], origin[2] + v[2]]);
        }
        r.skip(normal_count * 8)?;
        for _ in 0..prim_count {
            let kind = r.i16()?;
            r.skip(2)?;
            if let Read::Poly(p) = read_prim(&mut r, kind)? {
                if let Some((tex, uvs)) = p.texture {
                    let corners = p.corners.iter().map(|&c| verts.get(c as usize).copied().ok_or("corner out of range")).collect::<Result<_, _>>()?;
                    out.push((object, tex, uvs, corners));
                }
            }
        }
        object += 1;
    }
    Ok(out)
}

/// Original extro paths use the positions of type20 spline primitives.
/// SPLINE.C's linear callbacks ignore both control handles and the colour.
/// Use the same PRM reader/header as scenery, without emitting GPU geometry.
pub fn spline_positions(prm: &[u8]) -> Result<Vec<[i32; 3]>, String> {
    let mut r = Reader { b: prm, at: 0 };
    r.take(16)?;
    let vertices = r.i16()?;
    r.skip(6)?;
    let normals = r.i16()?;
    r.skip(6)?;
    let count = r.i16()?;
    if vertices < 0 || normals < 0 || count < 3 {
        return Err("extro spline has invalid PRM counts".into());
    }
    r.at = OBJECT_HEADER;
    r.skip((vertices as usize + normals as usize) * 8)?;
    let mut positions = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let kind = r.i16()?;
        r.skip(2)?; // primitive flag
        if kind != 20 { return Err(format!("extro path contains primitive type {kind}")); }
        r.skip(16)?; // first control handle (VECTOR xyz/pad)
        positions.push([r.i32()?, r.i32()?, r.i32()?]);
        r.skip(4 + 16 + 4)?; // position pad, second handle, colour
    }
    if r.at != prm.len() { return Err("extro path has unexpected extra object/data".into()); }
    Ok(positions)
}
