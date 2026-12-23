//! Screen text and icons in the game's own font (`DRFONTS.CMP`).
//!
//! Every glyph is a textured quad carrying its own texture page, so HUD
//! elements from different pages need no draw-mode packets between them.

use wo_format::{texture, Common, Texture};
use psx_hw::gpu::{gp0, packet};


use crate::render::Frame;

#[derive(Copy, Clone)]
pub enum Size {
    S16 = 0,
    S12 = 1,
    S8 = 2,
}

/// Each size's glyphs: offset in its sheet and width, A-Z, 0-9, ':', '.'
/// (the layout of the original font sheets).
const GLYPHS: [[(u8, u8, u8); 38]; 3] = [
    [
        (0, 0, 25), (25, 0, 24), (49, 0, 17), (66, 0, 24), (90, 0, 24), (114, 0, 17), (131, 0, 25), (156, 0, 18),
        (174, 0, 7), (181, 0, 17), (0, 16, 17), (17, 16, 17), (34, 16, 28), (62, 16, 17), (79, 16, 24), (103, 16, 24),
        (127, 16, 26), (153, 16, 24), (177, 16, 18), (195, 16, 17), (0, 32, 17), (17, 32, 17), (34, 32, 29), (63, 32, 24),
        (87, 32, 17), (104, 32, 18), (122, 32, 24), (146, 32, 10), (156, 32, 18), (174, 32, 17), (191, 32, 18), (0, 48, 18),
        (18, 48, 18), (36, 48, 18), (54, 48, 22), (76, 48, 25), (101, 48, 7), (108, 48, 7),
    ],
    [
        (0, 0, 19), (19, 0, 19), (38, 0, 14), (52, 0, 19), (71, 0, 19), (90, 0, 13), (103, 0, 19), (122, 0, 14),
        (136, 0, 6), (142, 0, 13), (155, 0, 14), (169, 0, 14), (0, 12, 22), (22, 12, 14), (36, 12, 19), (55, 12, 18),
        (73, 12, 20), (93, 12, 19), (112, 12, 15), (127, 12, 14), (141, 12, 13), (154, 12, 13), (167, 12, 22), (0, 24, 19),
        (19, 24, 13), (32, 24, 14), (46, 24, 19), (65, 24, 8), (73, 24, 15), (88, 24, 13), (101, 24, 14), (115, 24, 15),
        (130, 24, 14), (144, 24, 15), (159, 24, 18), (177, 24, 19), (196, 24, 5), (201, 24, 5),
    ],
    [
        (0, 0, 13), (13, 0, 13), (26, 0, 10), (36, 0, 13), (49, 0, 13), (62, 0, 9), (71, 0, 13), (84, 0, 10),
        (94, 0, 4), (98, 0, 9), (107, 0, 10), (117, 0, 10), (127, 0, 16), (143, 0, 10), (153, 0, 13), (166, 0, 13),
        (179, 0, 14), (0, 8, 13), (13, 8, 10), (23, 8, 9), (32, 8, 9), (41, 8, 9), (50, 8, 16), (66, 8, 14),
        (80, 8, 9), (89, 8, 10), (99, 8, 13), (112, 8, 6), (118, 8, 11), (129, 8, 10), (139, 8, 10), (149, 8, 11),
        (160, 8, 10), (170, 8, 10), (180, 8, 12), (192, 8, 14), (206, 8, 4), (210, 8, 4),
    ],
];
const HEIGHT: [u8; 3] = [16, 12, 8];
const SPACE: i16 = 8;

/// The original's menu x coordinates land this many pixels right in its
/// display (measured on the PAL v1.1 disc in PSoXide).
pub const ORIGINAL_X: i16 = 2;

pub const WHITE: (u8, u8, u8) = (128, 128, 128);
pub const ACCENT: (u8, u8, u8) = (123, 98, 12);

fn glyph(c: u8) -> Option<usize> {
    match c {
        b'A'..=b'Z' => Some((c - b'A') as usize),
        b'a'..=b'z' => Some((c - b'a') as usize),
        b'0'..=b'9' => Some((c - b'0') as usize + 26),
        b':' => Some(36),
        b'.' => Some(37),
        _ => None,
    }
}

pub struct Hud<'a> {
    pub fonts: [&'a Texture; 3],
    /// The orange text palette: the CLUT of `DRFONTS.CMP` entry 4, which
    /// the original draws its "red" text through (DRTEXT_RED).
    pub red_clut: u16,
}

/// The original's two text colours: the font's own greys, or the same
/// glyphs through the orange palette.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Ink {
    White,
    Red,
}

fn xy(x: i16, y: i16) -> u32 {
    (x as u16 as u32) | (y as u16 as u32) << 16
}

impl<'a> Hud<'a> {
    pub fn new(common: &'a Common<'a>) -> Self {
        let t = &common.textures;
        Self { fonts: [&t[texture::FONTS], &t[texture::FONTS + 1], &t[texture::FONTS + 2]], red_clut: t[texture::FONTS + 4].clut }
    }

    /// Text in one of the original's inks, its left edge at `x`: one
    /// packet, the font's page and then a sprite per glyph, as the
    /// original draws it (a sprite shows exactly its texels; a quad
    /// stretches the cell's rows).
    pub fn ink_text(&self, frame: &mut Frame, mut x: i16, y: i16, text: &[u8], size: Size, ink: Ink) {
        const MOST: usize = 32;
        let s = size as usize;
        let tex = self.fonts[s];
        let clut = if ink == Ink::Red { self.red_clut } else { tex.clut } as u32;
        let h = HEIGHT[s] as u32;
        let mut words = [0u32; 1 + 4 * MOST];
        words[0] = gp0::draw_mode_from_texpage(tex.tpage as u32);
        let mut n = 1;
        for &c in text.iter().take(MOST) {
            match glyph(c) {
                Some(g) => {
                    let (u, v, w) = GLYPHS[s][g];
                    words[n] = 0x6480_8080;
                    words[n + 1] = xy(x, y);
                    words[n + 2] = (tex.u as u32 + u as u32) | (tex.v as u32 + v as u32) << 8 | clut << 16;
                    words[n + 3] = w as u32 | h << 16;
                    n += 4;
                    x += w as i16;
                }
                None => x += SPACE,
            }
        }
        // Nodes of at most three glyphs (13 words with the page): a longer
        // node overruns the GPU's 16-word FIFO on a console, which kept only
        // the tail of PRESS START and then lost the frame's closing GP0(1Fh).
        // The last group is linked first so the glyphs still draw left to
        // right.
        const GROUP: usize = 3;
        let glyphs = (n - 1) / 4;
        let mut first = 0;
        let mut groups = [0usize; MOST / GROUP + 1];
        let mut count = 0;
        while first < glyphs {
            groups[count] = first;
            count += 1;
            first += GROUP;
        }
        while count > 0 {
            count -= 1;
            let from = groups[count];
            let to = (from + GROUP).min(glyphs);
            let mut node = [0u32; 1 + 4 * GROUP];
            node[0] = words[0];
            let len = 4 * (to - from);
            node[1..1 + len].copy_from_slice(&words[1 + 4 * from..1 + 4 * to]);
            frame.packet(0, &node[..1 + len]);
        }
    }

    /// A texture as one sprite at its top left, `w` by `h` texels, colour
    /// modulated (128 leaves it as it is).
    pub fn sprite(&self, frame: &mut Frame, tex: &Texture, x: i16, y: i16, w: u16, h: u16, color: (u8, u8, u8)) {
        let c = color.0 as u32 | (color.1 as u32) << 8 | (color.2 as u32) << 16;
        frame.packet(0, &[gp0::draw_mode_from_texpage(tex.tpage as u32), packet::TEXTURED_RECT | c, xy(x, y), tex.u as u32 | (tex.v as u32) << 8 | (tex.clut as u32) << 16, w as u32 | (h as u32) << 16]);
    }

    /// Centred text: x = 160 - width / 2, which the original's display
    /// shows [`ORIGINAL_X`] pixels right.
    pub fn ink_centered(&self, frame: &mut Frame, y: i16, text: &[u8], size: Size, ink: Ink) {
        let w = self.text_width(text, size);
        self.ink_text(frame, crate::render::SCREEN_W / 2 - (w >> 1) + ORIGINAL_X, y, text, size, ink);
    }

    /// A texel rectangle of `tex` at a screen rectangle (quad, so the page
    /// rides in the packet), in the HUD's front slot.
    pub fn image(&self, frame: &mut Frame, tex: &Texture, src: (u8, u8, u8, u8), dst: (i16, i16, i16, i16), color: (u8, u8, u8), blend: Option<u16>) {
        frame.packet(0, &quad_words(tex, src, dst, color, blend));
    }

    /// Text that stays the same from frame to frame (labels, the lap
    /// record): each frame side keeps the glyph packets it built under
    /// `item` and, while the text, place, size and colour are unchanged,
    /// only links them again. The packets and their order are the ones
    /// [`Hud::text`] would make.
    #[inline(always)]
    pub fn kept_text(&self, frame: &mut Frame, item: usize, x: i16, y: i16, text: &[u8], size: Size, color: (u8, u8, u8)) {
        let ink = color.0 as u32 | (color.1 as u32) << 8 | (color.2 as u32) << 16 | (size as u32) << 24;
        self.kept(frame, item, xy(x, y), ink, text);
    }

    /// [`Hud::kept_text`] with its place and look packed in a word each. One
    /// copy, small, called for every item in turn: the race's HUD draws ten
    /// of these a frame, and the check alone inlined at each was 4 KiB of
    /// code run once.
    #[inline(never)]
    fn kept(&self, frame: &mut Frame, item: usize, at: u32, ink: u32, text: &[u8]) {
        if item >= KEPT_ITEMS || text.len() > KEPT_KEY {
            return self.unkept(frame, at, ink, text);
        }
        // SAFETY: single-threaded; each side's items are touched only
        // while building that side's frame, after the GPU is done with it.
        let k = unsafe { &mut (*core::ptr::addr_of_mut!(KEPT))[frame.side as usize & 1][item] };
        let same = k.at == at && k.ink == ink && k.len as usize == text.len() + 1 && k.key.iter().zip(text).all(|(a, b)| a == b);
        if !same && !self.rebuild(k, at, ink, text) {
            return self.unkept(frame, at, ink, text);
        }
        for packet in &mut k.words[..(k.glyphs as usize).min(KEPT_GLYPHS)] {
            frame.link_kept(0, packet.as_mut_ptr(), 9);
        }
    }

    /// Text [`Hud::kept`] has no room for, drawn afresh.
    #[cold]
    #[inline(never)]
    fn unkept(&self, frame: &mut Frame, at: u32, ink: u32, text: &[u8]) {
        let (size, color) = unpack_ink(ink);
        self.text(frame, at as i16, (at >> 16) as i16, text, size, color);
    }

    /// Builds an item's packets; false (and the item empty) when it has more
    /// glyphs than are kept.
    #[cold]
    #[inline(never)]
    fn rebuild(&self, k: &mut Kept, at: u32, ink: u32, text: &[u8]) -> bool {
        k.len = KEPT_EMPTY;
        let (size, color) = unpack_ink(ink);
        let s = size as usize;
        let tex = self.fonts[s];
        let h = HEIGHT[s];
        let (mut gx, y) = (at as i16, (at >> 16) as i16);
        let mut n = 0;
        for &c in text {
            match glyph(c) {
                Some(g) => {
                    if n == KEPT_GLYPHS {
                        return false;
                    }
                    let (u, v, w) = GLYPHS[s][g];
                    k.words[n][1..].copy_from_slice(&quad_words(tex, (u, v, w, h), (gx, y, w as i16, h as i16), color, None));
                    n += 1;
                    gx += w as i16;
                }
                None => gx += SPACE,
            }
        }
        k.key[..text.len()].copy_from_slice(text);
        (k.at, k.ink, k.glyphs) = (at, ink, n as u8);
        k.len = text.len() as u8 + 1;
        true
    }

    /// [`Hud::time`] through [`Hud::kept_text`].
    pub fn kept_time(&self, frame: &mut Frame, item: usize, x: i16, y: i16, steps: i32, size: Size, color: (u8, u8, u8)) {
        self.kept_text(frame, item, x, y, &time_text(steps), size, color);
    }
}

/// HUD text items kept per frame side, their longest text and glyphs.
pub const KEPT_ITEMS: usize = 10;
const KEPT_KEY: usize = 16;
const KEPT_GLYPHS: usize = 12;

/// `Kept::len` of an item not built yet. Zero, so the items start in .bss.
const KEPT_EMPTY: u8 = 0;

#[derive(Copy, Clone)]
struct Kept {
    /// The place, x then y, and the look: colour, then [`Size`] on top.
    at: u32,
    ink: u32,
    key: [u8; KEPT_KEY],
    /// The text's length plus one, or [`KEPT_EMPTY`].
    len: u8,
    glyphs: u8,
    /// Each glyph's packet: its tag word, then the nine GP0 words.
    words: [[u32; 10]; KEPT_GLYPHS],
}

fn unpack_ink(ink: u32) -> (Size, (u8, u8, u8)) {
    let size = match ink >> 24 {
        0 => Size::S16,
        1 => Size::S12,
        _ => Size::S8,
    };
    (size, (ink as u8, (ink >> 8) as u8, (ink >> 16) as u8))
}

const KEPT_NONE: Kept = Kept { at: 0, ink: 0, key: [0; KEPT_KEY], len: KEPT_EMPTY, glyphs: 0, words: [[0; 10]; KEPT_GLYPHS] };
static mut KEPT: [[Kept; KEPT_ITEMS]; 2] = [[KEPT_NONE; KEPT_ITEMS]; 2];

/// `MM:SS.T` from a step count at the selected simulation rate.
pub fn time_text(steps: i32) -> [u8; 7] {
    let tenths = crate::rate::clock_tenths(steps);
    time_text_tenths(tenths)
}

/// Saved records and cooked tables retain canonical 30 Hz units.
pub fn record_time_text(steps: u32) -> [u8; 7] {
    time_text_tenths(steps / 3)
}

/// `MM:SS.T` from tenths of a second: the one writer of the fixed-width time (the results page and the
/// score tables use it too).
pub fn time_text_tenths(tenths: u32) -> [u8; 7] {
    let mut out = *b"00:00.0";
    psx_math::fmt::u32_dec_padded(&mut out[0..2], tenths / 600 % 100, 2);
    psx_math::fmt::u32_dec_padded(&mut out[3..5], tenths / 10 % 60, 2);
    out[6] = b'0' + (tenths % 10) as u8;
    out
}

/// A texel rectangle of `tex` at a screen rectangle as a GP0 quad (see
/// [`Hud::image`]).
fn quad_words(tex: &Texture, src: (u8, u8, u8, u8), dst: (i16, i16, i16, i16), color: (u8, u8, u8), blend: Option<u16>) -> [u32; 9] {
    {
        let (su, sv, sw, sh) = src;
        let (x, y, w, h) = dst;
        let u0 = tex.u as u32 + su as u32;
        let v0 = tex.v as u32 + sv as u32;
        let u1 = (u0 + sw as u32).min(255);
        let v1 = (v0 + sh as u32).min(255);
        let (cmd, tpage) = match blend {
            Some(abr) => (packet::FLAT_TEXTURED_QUAD | packet::SEMI_TRANSPARENT, tex.tpage as u32 | (abr as u32) << 5),
            None => (packet::FLAT_TEXTURED_QUAD, tex.tpage as u32),
        };
        let c = color.0 as u32 | (color.1 as u32) << 8 | (color.2 as u32) << 16;
        [
            cmd | c,
            xy(x, y),
            u0 | v0 << 8 | (tex.clut as u32) << 16,
            xy(x + w, y),
            u1 | v0 << 8 | tpage << 16,
            xy(x, y + h),
            u0 | v1 << 8,
            xy(x + w, y + h),
            u1 | v1 << 8,
        ]
    }
}

impl<'a> Hud<'a> {

    pub fn text_width(&self, text: &[u8], size: Size) -> i16 {
        text.iter().map(|&c| glyph(c).map_or(SPACE, |g| GLYPHS[size as usize][g].2 as i16)).sum()
    }

    pub fn text(&self, frame: &mut Frame, mut x: i16, y: i16, text: &[u8], size: Size, color: (u8, u8, u8)) {
        let s = size as usize;
        let tex = self.fonts[s];
        let h = HEIGHT[s];
        for &c in text {
            match glyph(c) {
                Some(g) => {
                    let (u, v, w) = GLYPHS[s][g];
                    self.image(frame, tex, (u, v, w, h), (x, y, w as i16, h as i16), color, None);
                    x += w as i16;
                }
                None => x += SPACE,
            }
        }
    }

    pub fn text_centered(&self, frame: &mut Frame, x: i16, y: i16, text: &[u8], size: Size, color: (u8, u8, u8)) {
        let w = self.text_width(text, size);
        self.text(frame, x - w / 2, y, text, size, color);
    }

    /// `MM:SS.T` from a step count at 30 Hz.
    pub fn time(&self, frame: &mut Frame, x: i16, y: i16, steps: i32, size: Size, color: (u8, u8, u8)) {
        self.text(frame, x, y, &time_text(steps), size, color);
    }
}

/// `n` in decimal.
/// `n` (0..=999) right-aligned in three characters, blank-padded.
pub fn three_digits(out: &mut [u8], n: i32) {
    let mut text = [b' '; 3];
    psx_math::fmt::u32_dec(&mut text, n.clamp(0, 999) as u32);
    out[..3].copy_from_slice(&text);
}

pub fn digits(buf: &mut [u8; 10], n: u32) -> &[u8] {
    psx_math::fmt::u32_dec(buf, n).as_bytes()
}

/// The speedometer's twelve bar segments, read off the GP0 packets the
/// retail PAL disc draws for them (logged each vblank in the emulator):
/// each segment is a Gouraud quad whose corners are bottom left, bottom
/// right, top left and top right, in pixels from the dial's top left corner.
/// A segment is cut short at the right by moving its two right corners
/// along their way from the left ones; its colours stay as they are.
const SPEEDO_SEGMENTS: [[(i16, i16); 4]; 12] = [
    [(2, 26), (8, 26), (5, 18), (11, 18)],
    [(9, 26), (15, 26), (12, 18), (18, 18)],
    [(16, 26), (22, 26), (19, 18), (25, 18)],
    [(23, 26), (29, 26), (26, 18), (32, 18)],
    [(30, 26), (36, 26), (33, 18), (39, 18)],
    [(37, 26), (44, 26), (41, 17), (48, 16)],
    [(45, 26), (54, 24), (49, 16), (57, 15)],
    [(55, 24), (63, 23), (59, 13), (67, 12)],
    [(64, 22), (74, 21), (69, 10), (80, 8)],
    [(75, 21), (87, 21), (81, 8), (93, 7)],
    [(88, 21), (102, 21), (94, 7), (108, 7)],
    [(103, 21), (118, 21), (109, 7), (124, 7)],
];

/// The colour at each segment edge (segment k runs from edge k to edge
/// k + 1), from the same packets.
const SPEEDO_EDGE_COLOURS: [(u8, u8, u8); 13] = [
    (52, 17, 46),
    (111, 31, 71),
    (140, 46, 144),
    (110, 84, 199),
    (77, 137, 187),
    (69, 173, 136),
    (71, 195, 61),
    (181, 218, 48),
    (240, 134, 32),
    (255, 193, 44),
    (255, 215, 107),
    (255, 234, 170),
    (255, 255, 255),
];

/// Speed (the ship's speed word) per bar: the retail dial shows a bar for
/// each 2000, so it is full at 24000; and thrust per bar, 70.
const SPEED_PER_BAR: i32 = 2000;
const THRUST_PER_BAR: i32 = 70;

impl<'a> Hud<'a> {
    /// A flat or Gouraud quad in screen space (corners in packet order: the
    /// first three make the first triangle), blended when `half` (by the
    /// draw mode set before it).
    fn quad(&self, frame: &mut Frame, p: [(i16, i16); 4], c: [(u8, u8, u8); 4], half: bool) {
        let col = |c: (u8, u8, u8)| c.0 as u32 | (c.1 as u32) << 8 | (c.2 as u32) << 16;
        frame.packet(
            0,
            &[
                if half { packet::SHADED_QUAD | packet::SEMI_TRANSPARENT } else { packet::SHADED_QUAD } | col(c[0]),
                xy(p[0].0, p[0].1),
                col(c[1]),
                xy(p[1].0, p[1].1),
                col(c[2]),
                xy(p[2].0, p[2].1),
                col(c[3]),
                xy(p[3].0, p[3].1),
            ],
        );
    }

    /// The speedometer's bars up to `f` (Q8 bars; a value in `[k, k + 1)` fills
    /// k whole segments and part of the next), at the dial whose top left is
    /// (`x`, `y`): in their colours, or in one when `over` is given. A split
    /// screen's (`SPLIT`) scale their offsets by `scale` (Q8; 256 is the
    /// original's size).
    fn speedo_bars<const SPLIT: bool>(&self, frame: &mut Frame, x: i16, y: i16, scale: i32, f: i32, over: Option<(u8, u8, u8)>) {
        if f <= 0 {
            return;
        }
        let f = f.min(12 << 8);
        let whole = (f >> 8) as usize;
        // At the top of the dial every segment is complete.
        let count = if whole >= 12 { 12 } else { whole + 1 };
        let part = if whole >= 12 { 256 } else { f & 0xFF };
        for k in 0..count {
            let t = if k + 1 == count { part } else { 256 };
            let [bl, br, tl, tr] = SPEEDO_SEGMENTS[k];
            let cut = |left: (i16, i16), right: (i16, i16)| (left.0 + (((right.0 - left.0) as i32 * t) >> 8) as i16, left.1 + (((right.1 - left.1) as i32 * t) >> 8) as i16);
            // A whole segment's cut is its right corners exactly: skip the products.
            let (br, tr) = if t == 256 { (br, tr) } else { (cut(bl, br), cut(tl, tr)) };
            let at = |p: (i16, i16)| if SPLIT { (x + ((p.0 as i32 * scale) >> 8) as i16, y + ((p.1 as i32 * scale) >> 8) as i16) } else { (x + p.0, y + p.1) };
            let (left, right) = (over.unwrap_or(SPEEDO_EDGE_COLOURS[k]), over.unwrap_or(SPEEDO_EDGE_COLOURS[k + 1]));
            self.quad(frame, [at(bl), at(br), at(tl), at(tr)], [left, right, left, right], over.is_some());
        }
    }

    /// The speedometer: thrust in red behind the speed bars, then the dial.
    pub fn speedo(&self, frame: &mut Frame, common: &Common, speed: i32, thrust: i32) {
        // The retail US disc's: its dial's face is the quad (179, 195) to
        // (306, 226) in the race frames, drawn 1:1 (127 x 31 texels).
        self.speedo_in::<false>(frame, common, 179, 195, 256, speed, thrust);
    }

    /// [`Hud::speedo`] with its top left corner at (`x`, `y`), at `scale`
    /// (Q8; 256 is the original's size).
    pub fn speedo_at(&self, frame: &mut Frame, common: &Common, x: i16, y: i16, scale: i32, speed: i32, thrust: i32) {
        self.speedo_in::<true>(frame, common, x, y, scale, speed, thrust);
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn speedo_in<const SPLIT: bool>(&self, frame: &mut Frame, common: &Common, x: i16, y: i16, scale: i32, speed: i32, thrust: i32) {
        let face = &common.textures[texture::SPEEDO];
        let size = |n: u8| if SPLIT { ((n as i32 + 1) * scale >> 8) as i16 } else { n as i16 };
        // Inserted first so it draws last, over the bars.
        self.image(frame, face, (0, 0, face.w, face.h), (x, y, size(face.w), size(face.h)), WHITE, None);
        self.speedo_bars::<SPLIT>(frame, x, y, scale, (speed << 8) / SPEED_PER_BAR, None);
        // The thrust under the speed, red added to the dial: on the retail
        // disc's frames the unfilled dial (66, 57, 90) reads (206, 66, 90)
        // under thrust. The draw mode is set to additive blending (and
        // dithering) just before it.
        self.speedo_bars::<SPLIT>(frame, x, y, scale, (thrust << 8) / THRUST_PER_BAR, Some((140, 9, 0)));
        frame.packet(0, &[gp0::draw_mode_in_range(0, 0, 1, 0, true, false)]);
    }

    /// Championship lives as stars above the speedometer's right end, right
    /// to left, 13 pixels apart, as the retail US disc draws them: one quad
    /// each of 11 by 9 pixels from (294 - 13 i, 190), over the star's 12 rows
    /// of texels (the DR font archive's last image).
    pub fn lives(&self, frame: &mut Frame, common: &Common, lives: u32) {
        let t = &common.textures[texture::FONTS + 9];
        for i in 0..lives.min(3) as i16 {
            self.image(frame, t, (0, 0, 11, 12), (294 - 13 * i, 190, 11, 9), WHITE, None);
        }
    }

    /// The held weapon's icon, top centre.
    pub fn weapon_icon(&self, frame: &mut Frame, common: &Common, weapon: u8) {
        // The retail layout: just left of centre, under the top line.
        self.weapon_icon_in(frame, common, weapon, 144, 26);
    }

    /// [`Hud::weapon_icon`] with its top left corner at (`x`, `y`).
    pub fn weapon_icon_at(&self, frame: &mut Frame, common: &Common, weapon: u8, x: i16, y: i16) {
        self.weapon_icon_in(frame, common, weapon, x, y);
    }

    #[inline(always)]
    fn weapon_icon_in(&self, frame: &mut Frame, common: &Common, weapon: u8, x: i16, y: i16) {
        if weapon == 0 || weapon as usize > 9 {
            return;
        }
        let t = &common.textures[texture::ICONS + weapon as usize - 1];
        self.image(frame, t, (0, 0, t.w, t.h), (x, y, 32, 32), WHITE, None);
    }

    /// The lock-on reticle over a screen point.
    pub fn reticle(&self, frame: &mut Frame, common: &Common, x: i16, y: i16) {
        self.reticle_in(frame, common, x, y);
    }

    /// [`Hud::reticle`] for a split screen (its own copy).
    pub fn reticle_split(&self, frame: &mut Frame, common: &Common, x: i16, y: i16) {
        self.reticle_in(frame, common, x, y);
    }

    #[inline(always)]
    fn reticle_in(&self, frame: &mut Frame, common: &Common, x: i16, y: i16) {
        let t = &common.textures[texture::TARGET];
        let (w, h) = (t.w as i16 + 1, t.h as i16 + 1);
        self.image(frame, t, (0, 0, t.w, t.h), (x - w / 2, y - h / 2, w, h), WHITE, Some(1));
    }
}
