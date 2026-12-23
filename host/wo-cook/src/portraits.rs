//! Original loss/win pilot art; native pixels and palettes, without remastering.
use crate::{iso::Disc, textures, vram::Block, write_blocks};

pub fn cook(disc: &mut Disc) -> Result<Vec<Vec<u8>>, String> {
    let mut out = Vec::with_capacity(16);
    for name in ["DEKKA", "CHANG", "ARIAL", "ANAST", "SOLAR", "ARIAN", "SOPHI", "PAUL"] {
        let path = format!("WIPEOUT/TEXTURES/{name}.CMP");
        let images = textures(&disc.read(&path)?, &path)?;
        if images.len() != 2 { return Err(format!("{path}: expected loss/win pair")); }
        for image in images {
            if image.bpp != 8 || image.w != 64 || image.h != 140 || image.clut.len() != 256 {
                return Err(format!("{path}: native128x140/256-colour portrait required"));
            }
            let mut pixels = 2u32.to_le_bytes().to_vec();
            write_blocks(&mut pixels, &[
                Block { x: wo_format::RESULT_PORTRAIT_X, y: wo_format::RESULT_PORTRAIT_Y, w: image.w, h: image.h, pixels: image.pixels },
                Block { x: 0, y: wo_format::RESULT_PORTRAIT_CLUT_Y, w: 256, h: 1, pixels: image.clut },
            ]);
            out.push(pixels);
        }
    }
    Ok(out)
}
