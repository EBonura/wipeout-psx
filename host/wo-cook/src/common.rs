//! `common.woc`: ships, collision hulls, the rescue droid, weapons and the
//! HUD's textures, which every race shares whatever the track.

use wo_format::{model, texture, CommonHeader, Model, Texture, COMMON_MAGIC, COMMON_VERSION, NO_PLUME};

use crate::iso::Disc;
use crate::objects::{self, Options};
use crate::vram::{self, TexRef, Vram};
use crate::{bytes_of, textures, tim};

fn texture(t: &TexRef) -> Texture {
    Texture { clut: t.clut, tpage: t.tpage, u: t.u, v: t.v, w: (t.w - 1).min(255) as u8, h: (t.h - 1).min(255) as u8 }
}

/// The common data's resident tables (VRAM table emptied) and its pixels
/// chunk (block count, then the blocks), uploaded once at boot.
/// Also returns the first CLUT line the common data leaves free.
pub fn cook(disc: &mut Disc, pack: &crate::pack::Pack) -> Result<(Vec<u8>, Vec<u8>, u16), String> {
    let mut read = |path: &str| disc.read(path);
    let mut vram = Vram::new(vram::COMMON_COLUMNS, vram::COMMON_CLUT_LINES);
    let place = |vram: &mut Vram, tims: &[tim::Tim]| vram.place_all(tims);

    // Textures the models use, then the HUD's own, in `texture` order.
    let mut ships = textures(&read("WIPEOUT/COMMON/ALLSH.CMP")?, "ALLSH.CMP")?;
    pack.replace("COMMON/ALLSH", &mut ships, false)?;
    let ship_tex = place(&mut vram, &ships)?;
    let weapon_tex = place(&mut vram, &textures(&read("WIPEOUT/COMMON/MINE.CMP")?, "MINE.CMP")?)?;
    let rescue_tex = place(&mut vram, &textures(&read("WIPEOUT/COMMON/RESCU.CMP")?, "RESCU.CMP")?)?;
    let mut hud: Vec<Texture> = Vec::with_capacity(texture::COUNT);
    for i in 1..=4 {
        // The ship shadows at the disc's full 128x256.
        let tim = tim::parse(&read(&format!("WIPEOUT/TEXTURES/SHAD{i}.TIM"))?)?;
        hud.push(texture(&vram.place(&tim)?));
    }
    for name in ["SPEEDO", "TARGET2"] {
        let tim = tim::parse(&read(&format!("WIPEOUT/TEXTURES/{name}.TIM"))?)?;
        hud.push(texture(&vram.place(&tim)?));
    }
    for (path, count) in [("WIPEOUT/COMMON/WICONS.CMP", 9), ("WIPEOUT/COMMON/EFFECTS.CMP", 6), ("WIPEOUT/TEXTURES/DRFONTS.CMP", 10)] {
        let placed = place(&mut vram, &textures(&read(path)?, path)?)?;
        if placed.len() != count {
            return Err(format!("{path} holds {} textures, expected {count}", placed.len()));
        }
        hud.extend(placed.iter().map(texture));
    }
    let race_buttons = textures(&read("WIPEOUT/TEXTURES/RACEBUTT.CMP")?, "RACEBUTT.CMP")?;
    hud.push(texture(&vram.place(&race_buttons[0])?));
    let buttons = textures(&read("WIPEOUT/TEXTURES/BUTTONS.CMP")?, "BUTTONS.CMP")?;
    for i in [0, 2, 15, 16] {
        hud.push(texture(&vram.place(&buttons[i])?));
    }
    debug_assert_eq!(hud.len(), texture::COUNT);

    // Models are drawn rotated about their own origin, so parts keep it.
    let mut bank = objects::Cooked::new();
    let mut models: Vec<objects::Model> = Vec::new();
    // A white 4x4 texture for additive glows (the shield); CLUT entry 1 is
    // white with the translucency bit set.
    let mut white_clut = vec![0u16; 16];
    white_clut[1] = 0xFFFF;
    let white = vram.place(&tim::Tim { bpp: 4, w: 1, h: 4, pixels: vec![0x1111; 4], clut: white_clut, source_xy: (0, 0) })?;
    let opts = |engines, glow, recolored| Options { origin: Some([0, 0, 0]), center: false, engines, glow, recolored, recolored_names: "" };
    let mut add = |bank: &mut objects::Cooked, path: &str, tex: &[TexRef], engines: bool, expect: usize| -> Result<(), String> {
        // The shield's bubble glows blue.
        let glow = path.ends_with("SHLD.PRM").then_some((white, 40 | 56 << 8 | 150 << 16));
        // A mine's first eight polygons are its lights (the guest pulses them).
        let recolored = if path.ends_with("MINE.PRM") { 8 } else { 0 };
        let got = objects::cook(&read(path)?, tex, bank, &opts(engines, glow, recolored)).map_err(|e| format!("{path}: {e}"))?;
        if got.len() != expect {
            return Err(format!("{path} holds {} objects, expected {expect}", got.len()));
        }
        models.extend(got);
        Ok(())
    };
    add(&mut bank, "WIPEOUT/COMMON/ALLSH.PRM", &ship_tex, true, 8)?;
    // The hulls' polygons are never drawn; their textures are not loaded.
    add(&mut bank, "WIPEOUT/COMMON/ALCOL.PRM", &[ship_tex[0]; 64], false, 8)?;
    add(&mut bank, "WIPEOUT/COMMON/RESCU.PRM", &rescue_tex, false, 1)?;
    for name in ["ROCK", "MINE", "MISS", "SHLD", "EBOLT"] {
        add(&mut bank, &format!("WIPEOUT/COMMON/{name}.PRM"), &weapon_tex, false, 1)?;
    }
    debug_assert_eq!(models.len(), model::COUNT);
    for (i, m) in models.iter().enumerate().take(model::COLLISION) {
        if m.part_count != 1 {
            return Err(format!("ship {i} ({}) needs one part, has {}", m.name, m.part_count));
        }
    }
    let table: Vec<Model> = models
        .iter()
        .map(|m| Model {
            first_part: m.first_part as u16,
            part_count: m.part_count as u16,
            plume: m.plume.map(|p| p.unwrap_or(NO_PLUME)),
            _pad: 0,
        })
        .collect();

    let mut out = vec![0u8; std::mem::size_of::<CommonHeader>()];
    let mut put = |bytes: &[u8]| {
        let at = out.len() as u32;
        out.extend_from_slice(bytes);
        at
    };
    let models_off = put(bytes_of(&table));
    let objects_off = put(bytes_of(&bank.objects));
    let vertices_off = put(bytes_of(&bank.vertices));
    let heads_off = put(bytes_of(&bank.heads));
    let words_off = put(bytes_of(&bank.words));
    let sprites_off = put(bytes_of(&bank.sprites));
    let textures_off = put(bytes_of(&hud));
    let blocks = vram.blocks();
    let vram_off = out.len() as u32;
    crate::write_blocks(&mut out, &blocks);
    let header = CommonHeader {
        magic: COMMON_MAGIC,
        version: COMMON_VERSION,
        model_count: table.len() as u16,
        object_count: bank.objects.len() as u16,
        vertex_count: bank.vertices.len() as u16,
        texture_count: hud.len() as u16,
        _pad: 0,
        models_off,
        objects_off,
        vertices_off,
        heads_off,
        head_count: bank.heads.len() as u32,
        words_off,
        word_count: bank.words.len() as u32,
        sprites_off,
        sprite_count: bank.sprites.len() as u32,
        textures_off,
        vram_off,
        vram_count: blocks.len() as u32,
        total_len: out.len() as u32,
    };
    out[..std::mem::size_of::<CommonHeader>()].copy_from_slice(bytes_of(std::slice::from_ref(&header)));
    wo_format::Common::parse(&out).map_err(|e| format!("cooked common data does not parse: {e:?}"))?;
    println!(
        "COMMON: {} models in {} parts, {} polygons, {} textures in {} VRAM columns, {} UVs clamped, {} bytes",
        table.len(),
        bank.objects.len(),
        bank.heads.len(),
        hud.len(),
        vram.columns_used(),
        objects::CLAMPED_UVS.load(std::sync::atomic::Ordering::Relaxed),
        out.len()
    );
    let mut pixels = (blocks.len() as u32).to_le_bytes().to_vec();
    pixels.extend_from_slice(&out[vram_off as usize..]);
    let mut resident = out[..vram_off as usize].to_vec();
    let mut h = header;
    h.vram_count = 0;
    h.total_len = vram_off;
    resident[..std::mem::size_of::<CommonHeader>()].copy_from_slice(bytes_of(std::slice::from_ref(&h)));
    wo_format::Common::parse(&resident).map_err(|e| format!("resident common data does not parse: {e:?}"))?;
    Ok((resident, pixels, vram.clut_end()))
}
