//! PlayStation TIM images, kept in their native 4/8bpp CLUT form so they
//! upload to VRAM unchanged.

#[derive(Clone)]
pub struct Tim {
    pub bpp: u8,
    /// Width in halfwords, as VRAM counts it.
    pub w: u16,
    pub h: u16,
    pub pixels: Vec<u16>,
    pub clut: Vec<u16>,
    /// Original texel origin inside its PS1 page, used by ship PRMs whose
    /// UVs are already page-relative.
    pub source_xy: (u16, u16),
}

pub fn parse(b: &[u8]) -> Result<Tim, String> {
    let r32 = |at: usize| -> Result<u32, String> {
        let s = b.get(at..at + 4).ok_or("TIM is short")?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };
    let r16 = |at: usize| -> Result<u16, String> {
        let s = b.get(at..at + 2).ok_or("TIM is short")?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    };
    let halfwords = |at: usize, n: usize| (0..n).map(|i| r16(at + i * 2)).collect::<Result<Vec<_>, _>>();
    if r32(0)? & 0xFF != 0x10 {
        return Err("not a TIM".into());
    }
    let kind = r32(4)?;
    let bpp = match kind & 7 {
        0 => 4,
        1 => 8,
        other => return Err(format!("TIM mode {other} is not a CLUT image")),
    };
    if kind & 8 == 0 {
        return Err("CLUT image without a CLUT".into());
    }
    let clut_len = r32(8)? as usize;
    let clut_colors = r16(16)? as usize * r16(18)? as usize;
    let clut = halfwords(20, clut_colors)?;
    let at = 8 + clut_len;
    let (w, h) = (r16(at + 8)?, r16(at + 10)?);
    let pixels = halfwords(at + 12, w as usize * h as usize)?;
    let source_xy = (r16(at + 4)?, r16(at + 6)?);
    Ok(Tim { bpp, w, h, pixels, clut, source_xy })
}
