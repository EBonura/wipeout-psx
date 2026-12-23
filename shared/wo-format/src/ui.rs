//! Small resident references to disc-derived interface textures in track VRAM.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct UiSprite {
    pub clut: u16,
    pub tpage: u16,
    pub u: u8,
    pub v: u8,
    pub w: u8,
    pub h: u8,
}

pub const UI_MAGIC: [u8; 4] = *b"WOU1";
pub const UI_VERSION: u16 = 1;
pub const GLYPHS: &[u8; 38] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789:.";
pub const FONT_COUNT: usize = 3;
pub const ICON_START: usize = GLYPHS.len() * FONT_COUNT;
pub const SPEEDO: usize = ICON_START + 9;
pub const TARGET: usize = SPEEDO + 1;
pub const BUTTON_START: usize = TARGET + 1;
pub const SPRITE_COUNT: usize = BUTTON_START + 7;
