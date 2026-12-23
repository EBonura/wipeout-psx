//! `menu.wom`: the title, menu and loading screens and the circuits'
//! pictures.

use wo_format::{image, menu_model, menu_texture, BankHeader, LitModel, MenuHeader, MenuModelsHeader, Model, Picture, Texture, MENU_MODELS_MAGIC, MENU_MODELS_VERSION, NO_PLUME, IMAGE_H, IMAGE_W, MENU_MAGIC, MENU_VERSION, PICTURE_MAX};

use crate::iso::Disc;
use crate::pack::Pack;
use crate::objects;
use crate::vram::{self, Packer, Vram};
use crate::{bytes_of, textures};

/// Menu art shares the track region with the backdrop (columns 0-4) and the
/// circuit picture (5-6). Its CLUTs take the lines the resident common
/// data leaves free (the pictures' own fill the track's lines), up to the
/// HUD's line 511: no track is loaded while the menus run.
const MENU_COLUMNS: std::ops::Range<usize> = 7..vram::TRACK_COLUMNS.end;
/// The same with the circuit picture's second column (column 6, which the
/// 128-texel pictures never touch): the pack's doubled pilot emblems need
/// it. The disc's own menus keep [`MENU_COLUMNS`], so their layout is the
/// one they always had.
const MENU_COLUMNS_WIDE: std::ops::Range<usize> = 6..vram::TRACK_COLUMNS.end;
const MENU_CLUT_END: u16 = 511;

/// A full-screen 16bpp TIM's pixels.
pub fn screen(disc: &mut Disc, path: &str) -> Result<Vec<u16>, String> {
    let bytes = disc.read(path)?;
    let r16 = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let r32 = |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    if bytes.len() < 20 || r32(4) != 2 {
        return Err(format!("{path}: not a 16bpp TIM"));
    }
    let (w, h) = (r16(16) as usize, r16(18) as usize);
    if w != IMAGE_W || h != IMAGE_H || bytes.len() < 20 + w * h * 2 {
        return Err(format!("{path}: {w}x{h}, expected {IMAGE_W}x{IMAGE_H}"));
    }
    Ok((0..w * h).map(|i| r16(20 + i * 2)).collect())
}

pub fn cook(disc: &mut Disc, pack: &Pack, clut_start: u16) -> Result<Cooked, String> {
    let mut images = Vec::new();
    for path in ["WIPEOUT/TEXTURES/WIPTITLE.TIM", "WIPEOUT/TEXTURES/WIPEOUT1.TIM", "WIPEOUT/TEXTURES/WIPEOUT.TIM"] {
        images.extend(screen(disc, path)?);
    }
    debug_assert_eq!(images.len(), image::COUNT * IMAGE_W * IMAGE_H);
    // The circuits' pictures, 8bpp at the original's 128x74 (the pack's
    // remaster where it has one), uploaded one at a time.
    let mut pics = textures(&disc.read("WIPEOUT/TEXTURES/TRACK.CMP")?, "TRACK.CMP")?;
    for (i, t) in pics.iter_mut().enumerate() {
        if let Some(p) = pack.get("menu", &format!("circuit_{i}.tim"))? {
            if (p.bpp, p.w, p.h) != (t.bpp, t.w, t.h) {
                return Err(format!("texture pack menu/circuit_{i}.tim is not {}x{} 8bpp", t.w * 2, t.h));
            }
            *t = p;
        }
    }
    for (i, t) in pics.iter().enumerate() {
        if t.bpp != 8 || t.w as usize * 2 > PICTURE_MAX || t.h as usize > PICTURE_MAX || t.clut.len() > 256 {
            return Err(format!("circuit picture {i} is not an 8bpp image of at most {PICTURE_MAX}x{PICTURE_MAX}"));
        }
    }
    if pics.len() > wo_format::PICTURES_MAX {
        return Err(format!("{} circuit pictures, at most {}", pics.len(), wo_format::PICTURES_MAX));
    }

    let mut out = vec![0u8; std::mem::size_of::<MenuHeader>()];
    let images_off = out.len() as u32;
    out.extend_from_slice(bytes_of(&images));
    let pictures_off = out.len() as u32;
    out.resize(out.len() + pics.len() * std::mem::size_of::<Picture>(), 0);
    let mut table = Vec::with_capacity(pics.len());
    for t in &pics {
        let pixels_off = out.len() as u32;
        out.extend_from_slice(bytes_of(&t.pixels));
        out.resize(out.len().next_multiple_of(4), 0);
        let clut_off = out.len() as u32;
        let mut clut = t.clut.clone();
        clut.resize(256, 0);
        out.extend_from_slice(bytes_of(&clut));
        table.push(Picture { w: t.w * 2, h: t.h, pixels_off, clut_off });
    }
    let at = pictures_off as usize;
    out[at..at + table.len() * std::mem::size_of::<Picture>()].copy_from_slice(bytes_of(&table));
    // The pilots' emblems, the pack's remaster where it has one (twice the
    // size; their models' UVs are scaled to match).
    let mut pilot = textures(&disc.read("WIPEOUT/COMMON/PILOT.CMP")?, "PILOT.CMP")?;
    let pilot_scale = pack.replace("COMMON/PILOT", &mut pilot, true)?;
    let wide = pilot_scale.iter().any(|&s| s > 1);
    if wide && pics.iter().any(|t| t.w as usize * 2 > wo_format::PICTURE_STRIP) {
        return Err(format!("the doubled pilot emblems take the circuit picture's second column, so its pictures must be at most {} texels wide", wo_format::PICTURE_STRIP));
    }
    // Interface art: the button prompts and the audio slider.
    // Shelves for the disc's own art; the doubled emblems leave too little
    // room for them, so maximal rectangles pack the wider layout.
    let mut vram = if wide {
        Vram::with_packer(MENU_COLUMNS_WIDE, clut_start..MENU_CLUT_END, Packer::MaxRects)
    } else {
        Vram::new(MENU_COLUMNS, clut_start..MENU_CLUT_END)
    };
    let buttons = vram.place_all(&textures(&disc.read("WIPEOUT/TEXTURES/BUTTONS.CMP")?, "BUTTONS.CMP")?)?;
    if buttons.len() != menu_texture::button::COUNT {
        return Err(format!("BUTTONS.CMP holds {} images, expected {}", buttons.len(), menu_texture::button::COUNT));
    }
    let mut art = buttons;
    for path in ["WIPEOUT/TEXTURES/SLIDER1.TIM", "WIPEOUT/TEXTURES/SLIDE1.TIM"] {
        art.push(vram.place(&crate::tim::parse(&disc.read(path)?)?)?);
    }
    let tex: Vec<Texture> = art
        .iter()
        .map(|t| Texture { clut: t.clut, tpage: t.tpage, u: t.u, v: t.v, w: (t.w - 1).min(255) as u8, h: (t.h - 1).min(255) as u8 })
        .collect();
    debug_assert_eq!(tex.len(), menu_texture::COUNT);
    let textures_off = out.len() as u32;
    out.extend_from_slice(bytes_of(&tex));

    // The 3D models the pages turn, with their textures, drawn about their
    // own origins. Objects that only hold lights are left out.
    let mut bank = objects::Cooked::new();
    let mut models = Vec::new();
    let mut lit = Vec::new();
    for (prm, cmp, count) in [
        ("TEAMS", None, 4),
        ("PILOT", Some("PILOT"), 8),
        ("CLASS", None, 2),
        ("CHAMP", None, 3),
        ("ALOPT", Some("ALOPT"), 5),
        ("CDOBJ", Some("CDOBJ"), 1),
        ("PAD1", Some("PAD1"), 1),
    ] {
        let tex = match cmp {
            Some("PILOT") => {
                let mut placed = vram.place_all(&pilot)?;
                for (t, s) in placed.iter_mut().zip(&pilot_scale) {
                    t.source_size = (*s != 1).then_some((t.w / s, t.h / s));
                }
                placed
            }
            Some(c) => vram.place_all(&textures(&disc.read(&format!("WIPEOUT/COMMON/{c}.CMP"))?, c)?)?,
            None => Vec::new(),
        };
        let opts = objects::Options { origin: Some([0, 0, 0]), center: false, engines: false, glow: None, recolored: 0, recolored_names: "" };
        let path = format!("WIPEOUT/COMMON/{prm}.PRM");
        let got: Vec<_> = objects::cook(&disc.read(&path)?, &tex, &mut bank, &opts)
            .map_err(|e| format!("{path}: {e}"))?
            .into_iter()
            .filter(|m| m.name != "LIGHTS")
            .collect();
        if got.len() != count {
            return Err(format!("{path} holds {} models, expected {count}", got.len()));
        }
        // The light-sourced models: their corners' normals, checked against
        // the cooked polygons (one corner each, in the same order).
        if prm == "CLASS" || prm == "CHAMP" {
            let (back, lights, objects) = lit_objects(&disc.read(&path)?).map_err(|e| format!("{path}: {e}"))?;
            if objects.len() != got.len() {
                return Err(format!("{path}: {} lit objects for {} models", objects.len(), got.len()));
            }
            for (m, o) in got.iter().zip(objects) {
                let cooked: usize = bank.objects[m.first_part..m.first_part + m.part_count]
                    .iter()
                    .flat_map(|part| &bank.heads[part.head_start as usize..part.head_start as usize + part.prim_count as usize])
                    .map(|&h| if h & wo_format::head::QUAD != 0 { 4 } else { 3 })
                    .sum();
                if cooked != o.corners.len() {
                    return Err(format!("{path} {}: {} lit corners, {cooked} cooked", m.name, o.corners.len()));
                }
                lit.push((models.len() + lit_index(&got, m), back, lights.clone(), o));
            }
        }
        // The original draws the pilots and the memory cards unshaded (their
        // texels as they are: TransformStaticObject), where its other
        // textured models keep their files' colours (TransformStaticMenuObject).
        let unshaded = |i: usize| prm == "PILOT" || (prm == "ALOPT" && (i == 1 || i == 2));
        {
            for m in got.iter().enumerate().filter(|(i, _)| unshaded(*i)).map(|(_, m)| m) {
                for part in &bank.objects[m.first_part..m.first_part + m.part_count] {
                    let mut at = part.word_start as usize;
                    for &h in &bank.heads[part.head_start as usize..part.head_start as usize + part.prim_count as usize] {
                        if h & wo_format::head::TEXTURED != 0 {
                            let quad = h & wo_format::head::QUAD != 0;
                            let colours = if h & wo_format::head::GOURAUD != 0 { 3 + quad as usize } else { 1 };
                            for c in 0..colours {
                                let w = &mut bank.words[at + 2 * c];
                                *w = (*w & 0xFF00_0000) | 0x0080_8080;
                            }
                        }
                        at += wo_format::head::template_words(h);
                    }
                }
            }
        }
        models.extend(got.iter().map(|m| Model { first_part: m.first_part as u16, part_count: m.part_count as u16, plume: [NO_PLUME; 3], _pad: 0 }));
    }
    debug_assert_eq!(models.len(), menu_model::COUNT);
    // Their lighting tables.
    out.resize(out.len().next_multiple_of(4), 0);
    let lit_off = out.len() as u32;
    out.resize(out.len() + lit.len() * std::mem::size_of::<LitModel>(), 0);
    let mut lit_table = Vec::new();
    for (model, back, lights, o) in &lit {
        let corners_off = out.len() as u32;
        out.extend_from_slice(bytes_of(&o.corners));
        out.resize(out.len().next_multiple_of(4), 0);
        let normals_off = out.len() as u32;
        out.extend_from_slice(bytes_of(&o.normals));
        lit_table.push(LitModel {
            model: *model as u16,
            _pad: 0,
            corners_off,
            corner_count: o.corners.len() as u32,
            normals_off,
            normal_count: o.normals.len() as u32,
            base: o.base,
            back: *back,
            dirs: [lights[0].0, lights[1].0, lights[2].0],
            colours: [lights[0].1, lights[1].1, lights[2].1],
        });
    }
    let at = lit_off as usize;
    out[at..at + lit_table.len() * std::mem::size_of::<LitModel>()].copy_from_slice(bytes_of(&lit_table));
    let blocks = vram.blocks();
    let header = MenuHeader {
        magic: MENU_MAGIC,
        version: MENU_VERSION,
        image_count: image::COUNT as u16,
        picture_count: table.len() as u16,
        texture_count: tex.len() as u16,
        images_off,
        pictures_off,
        textures_off,
        total_len: out.len() as u32,
        lit_off,
        lit_count: lit_table.len() as u32,
    };
    out[..std::mem::size_of::<MenuHeader>()].copy_from_slice(bytes_of(std::slice::from_ref(&header)));
    wo_format::Menu::parse(&out).map_err(|e| format!("cooked menu does not parse: {e:?}"))?;

    let mut pixels = (blocks.len() as u32).to_le_bytes().to_vec();
    crate::write_blocks(&mut pixels, &blocks);

    let mut bank_out = vec![0u8; std::mem::size_of::<MenuModelsHeader>()];
    let mut put = |bytes: &[u8]| {
        let at = bank_out.len() as u32;
        bank_out.extend_from_slice(bytes);
        bank_out.resize(bank_out.len().next_multiple_of(4), 0);
        at
    };
    let bank_header = BankHeader {
        models_off: put(bytes_of(&models)),
        model_count: models.len() as u32,
        objects_off: put(bytes_of(&bank.objects)),
        object_count: bank.objects.len() as u32,
        vertices_off: put(bytes_of(&bank.vertices)),
        vertex_count: bank.vertices.len() as u32,
        heads_off: put(bytes_of(&bank.heads)),
        head_count: bank.heads.len() as u32,
        words_off: put(bytes_of(&bank.words)),
        word_count: bank.words.len() as u32,
        sprites_off: put(bytes_of(&bank.sprites)),
        sprite_count: bank.sprites.len() as u32,
    };
    let h = MenuModelsHeader { magic: MENU_MODELS_MAGIC, version: MENU_MODELS_VERSION, _pad: 0, bank: bank_header, total_len: bank_out.len() as u32 };
    bank_out[..std::mem::size_of::<MenuModelsHeader>()].copy_from_slice(bytes_of(std::slice::from_ref(&h)));
    wo_format::MenuModels::parse(&bank_out).map_err(|e| format!("cooked menu models do not parse: {e:?}"))?;
    println!(
        "MENU: {} screens, {} circuit pictures, {} bytes; {} VRAM columns, {} bytes; {} models in {} parts, {} polygons, {} bytes",
        image::COUNT,
        table.len(),
        out.len(),
        vram.columns_used(),
        pixels.len(),
        models.len(),
        bank.objects.len(),
        bank.heads.len(),
        bank_out.len()
    );
    Ok(Cooked { menu: out, pixels, models: bank_out })
}

/// The menus' three chunks: [`wo_format::MENU_CHUNK`] (staged),
/// [`wo_format::MENU_PIXELS_CHUNK`] (staged, uploaded) and
/// [`wo_format::MENU_MODELS_CHUNK`] (the track buffer).
pub struct Cooked {
    pub menu: Vec<u8>,
    pub pixels: Vec<u8>,
    pub models: Vec<u8>,
}

/// One light-sourced object of a PRM: each polygon's corner normal
/// indices in file order, its normals, and its (single) colour.
struct LitObject {
    corners: Vec<u16>,
    normals: Vec<[i16; 4]>,
    base: [u8; 4],
}

/// A PRM's lights (the first point light, the infinite ones) and its
/// light-sourced objects, read the way `objects::cook` walks the file.
fn lit_objects(b: &[u8]) -> Result<([u8; 4], Vec<([i16; 4], [u8; 4])>, Vec<LitObject>), String> {
    let be16 = |at: usize| i16::from_be_bytes([b[at], b[at + 1]]);
    let mut back = [0u8; 4];
    let mut lights = Vec::new();
    let mut objects = Vec::new();
    let mut at = 0;
    while at + 144 <= b.len() {
        let (vc, nc, pc) = (be16(at + 16) as usize, be16(at + 24) as usize, be16(at + 32) as usize);
        let normals_at = at + 144 + vc * 8;
        let normals = (0..nc).map(|i| [be16(normals_at + i * 8), be16(normals_at + i * 8 + 2), be16(normals_at + i * 8 + 4), 0]).collect();
        let mut p = normals_at + nc * 8;
        let mut corners = Vec::new();
        let mut base = None;
        for _ in 0..pc {
            let kind = be16(p);
            let body = p + 4;
            let (n, size) = match kind {
                16 => (3, 24),
                18 => (4, 32),
                21 => {
                    let c = &b[body + 8..body + 11];
                    lights.push(([be16(body), be16(body + 2), be16(body + 4), 0], [c[0], c[1], c[2], 0]));
                    (0, 12)
                }
                22 => {
                    if lights.is_empty() && back == [0; 4] {
                        let c = &b[body + 16..body + 19];
                        back = [c[0] >> 1, c[1] >> 1, c[2] >> 1, 0];
                    }
                    (0, 24)
                }
                other => return Err(format!("light-sourced model with a type {other} primitive")),
            };
            if n > 0 {
                let normal_at = body + 2 * n;
                for c in 0..n {
                    corners.push(be16(normal_at + 2 * c) as u16);
                }
                let colour_at = body + size - 4 * n;
                let c = [b[colour_at], b[colour_at + 1], b[colour_at + 2], 0];
                if *base.get_or_insert(c) != c && c[0].abs_diff(base.unwrap()[0]) > 4 {
                    return Err("a light-sourced model with more than one colour".into());
                }
            }
            p += 4 + size;
        }
        if pc > 0 && !corners.is_empty() {
            objects.push(LitObject { corners, normals, base: base.unwrap_or([128; 4]) });
        }
        at = p;
    }
    if lights.len() != 3 {
        return Err(format!("{} infinite lights, expected three", lights.len()));
    }
    Ok((back, lights, objects))
}

fn lit_index(got: &[objects::Model], m: &objects::Model) -> usize {
    got.iter().position(|g| g.first_part == m.first_part).unwrap_or(0)
}
