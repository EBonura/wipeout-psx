//! Retail interface art, with glyph boundaries derived from the source atlas.
use crate::{bytes_of, iso, lzss, tim, vram};
use std::path::Path;
use wo_format::ui::{self, UiSprite};

fn sprite(t: vram::TexRef, x: u16, y: u16, w: u16, h: u16) -> Result<UiSprite, String> {
    if x + w > t.w || y + h > t.h || w > 255 || h > 255 {
        return Err("interface sprite exceeds its texture".into());
    }
    Ok(UiSprite {
        clut: t.clut,
        tpage: t.tpage,
        u: t.u + x as u8,
        v: t.v + y as u8,
        w: w as u8,
        h: h as u8,
    })
}

fn glyph_rects(t: &tim::Tim, height: u16) -> Result<Vec<(u16, u16, u16, u16)>, String> {
    if t.bpp != 4 || t.h % height != 0 {
        return Err("invalid retail font atlas".into());
    }
    let width = t.w * 4;
    let mut out = Vec::new();
    for y in (0..t.h).step_by(height as usize) {
        let mut start = None;
        for x in 0..=width {
            let ink = x < width
                && (y..y + height).any(|yy| {
                    let word = t.pixels[yy as usize * t.w as usize + x as usize / 4];
                    let index = (word >> ((x % 4) * 4)) & 15;
                    t.clut[index as usize] & 0x7fff != 0
                });
            if ink && start.is_none() {
                start = Some(x);
            }
            if !ink {
                if let Some(left) = start.take() {
                    out.push((left, y, x - left, height));
                }
            }
        }
    }
    if out.len() != ui::GLYPHS.len() {
        return Err(format!(
            "retail font has {} glyphs, expected {}",
            out.len(),
            ui::GLYPHS.len()
        ));
    }
    Ok(out)
}

pub fn cook(disc: &mut iso::Disc, vram: &mut vram::Vram, out: &Path) -> Result<(), String> {
    let fonts = lzss::archive(&disc.read("WIPEOUT/TEXTURES/DRFONTS.CMP")?)?;
    if fonts.len() != 10 {
        return Err("expected ten DRFONTS entries".into());
    }
    let mut sprites = Vec::with_capacity(ui::SPRITE_COUNT);
    for (index,(entry,height)) in fonts[..3].iter().zip([16,12,8]).enumerate() {
        let image = tim::parse(entry)?;
        let rects = glyph_rects(&image, height)?;
        let texture=vram.place_named(&image,"WIPEOUT/TEXTURES/DRFONTS.CMP",index)?;
        for (x, y, w, h) in rects {
            sprites.push(sprite(texture, x, y, w, h)?);
        }
    }
    let icons = lzss::archive(&disc.read("WIPEOUT/COMMON/WICONS.CMP")?)?;
    if icons.len() != 9 {
        return Err("expected nine weapon icons".into());
    }
    let mut add=|entry: &[u8],source: &str,index| -> Result<(),String> {
        let image=tim::parse(entry)?;
        let texture=vram.place_named(&image,source,index)?;
        sprites.push(sprite(texture,0,0,texture.w,texture.h)?);
        Ok(())
    };
    for (i,entry) in icons.iter().enumerate() {add(entry,"WIPEOUT/COMMON/WICONS.CMP",i)?;}
    for path in ["WIPEOUT/TEXTURES/SPEEDO.TIM","WIPEOUT/TEXTURES/TARGET2.TIM"] {
        add(&disc.read(path)?,path,0)?;
    }
    for (i,entry) in fonts[3..].iter().enumerate() {add(entry,"WIPEOUT/TEXTURES/DRFONTS.CMP",i+3)?;}
    assert_eq!(sprites.len(), ui::SPRITE_COUNT);
    let mut bytes = ui::UI_MAGIC.to_vec();
    bytes.extend_from_slice(&ui::UI_VERSION.to_le_bytes());
    bytes.extend_from_slice(&(sprites.len() as u16).to_le_bytes());
    bytes.extend_from_slice(bytes_of(&sprites));
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    std::fs::write(out.join("ui.wou"), bytes).map_err(|e| e.to_string())?;
    println!(
        "Retail interface: {} glyphs, nine weapon icons, speedometer, target and button art",
        ui::GLYPHS.len() * 3
    );
    Ok(())
}
