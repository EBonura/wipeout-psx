//! MENU FX ENHANCED (Options): motion layered over the original's menus.
//!
//! The confirm strobe, the sliding highlight, page slides, value nudges,
//! the title's PRESS START pulse and the glint across the logo. Nothing
//! here runs with MENU FX ORIGINAL, which draws the original's menus
//! unchanged. No art and no VRAM: a few untextured or self-textured GPU
//! primitives, and edits of the packets a page has just written into the
//! frame (moved or tinted before the frame goes to the GPU), so the pages
//! draw exactly as they do without the effects.
//!
//! Everything counts presented frames: the menus present one a VBlank.

use crate::render::Frame;
use psx_hw::gpu::{gp0, packet};

/// Frames the chosen line strobes before the choice takes effect.
pub const STROBE: u8 = 12;

/// A primitive's layout: GP0 words, vertex count, and the distance between
/// vertex words (the first is word 1).
#[derive(Copy, Clone)]
struct Shape {
    words: usize,
    verts: usize,
    stride: usize,
    gouraud: bool,
}

/// The layout of GP0 command `cmd`, or None for one this pass cannot step
/// over (it then leaves the rest of that packet alone).
fn shape(cmd: u32) -> Option<Shape> {
    let c = (cmd >> 24) as usize;
    let none = Shape { words: 1, verts: 0, stride: 0, gouraud: false };
    match c {
        0x00 | 0x01 | 0xE1..=0xE6 => Some(none),
        0x20..=0x3F => {
            let (tex, gouraud, verts) = ((c >> 2) & 1, (c >> 4) & 1, 3 + ((c >> 3) & 1));
            Some(Shape { words: 1 + verts * (1 + tex) + gouraud * (verts - 1), verts, stride: 1 + tex + gouraud, gouraud: gouraud != 0 })
        }
        // Single lines only (polylines run to a terminator word).
        0x40..=0x5F if c & 0x08 == 0 => {
            let gouraud = (c >> 4) & 1;
            Some(Shape { words: 3 + gouraud, verts: 2, stride: 1 + gouraud, gouraud: gouraud != 0 })
        }
        0x60..=0x7F => {
            let (tex, var) = ((c >> 2) & 1, ((c >> 3) & 3 == 0) as usize);
            Some(Shape { words: 2 + tex + var, verts: 1, stride: 0, gouraud: false })
        }
        _ => None,
    }
}

/// One drawing primitive written since a mark, for [`edit`].
pub struct Prim<'a> {
    words: &'a mut [u32],
    shape: Shape,
}

impl Prim<'_> {
    /// The first vertex: its packed x and y.
    pub fn xy(&self) -> (i16, i16) {
        let w = self.words[1];
        (w as i16, (w >> 16) as i16)
    }

    /// The command's colour word (the first vertex's colour).
    pub fn color(&self) -> u32 {
        self.words[0] & 0x00FF_FFFF
    }

    /// Moves every vertex `dx` pixels right.
    pub fn shift(&mut self, dx: i16) {
        for k in 0..self.shape.verts {
            let w = &mut self.words[1 + k * self.shape.stride];
            let x = (*w as i16).wrapping_add(dx);
            *w = (*w & 0xFFFF_0000) | x as u16 as u32;
        }
    }

    /// Sets the (first) vertex colour, `0xBBGGRR`.
    pub fn paint(&mut self, rgb: u32) {
        self.words[0] = (self.words[0] & 0xFF00_0000) | rgb;
    }

    /// Scales every vertex colour by `k`/128 (128 leaves it), saturating.
    pub fn tint(&mut self, k: u32) {
        let scale = |w: &mut u32| {
            let ch = |s: u32| ((*w >> s & 0xFF) * k / 128).min(255) << s;
            *w = (*w & 0xFF00_0000) | ch(0) | ch(8) | ch(16);
        };
        scale(&mut self.words[0]);
        if self.shape.gouraud {
            for k in 1..self.shape.verts {
                scale(&mut self.words[k * self.shape.stride]);
            }
        }
    }
}

/// Calls `f` on every drawing primitive written into `frame` since `from`
/// (a [`Frame::mark`]), in the order they were written.
#[inline(never)]
#[optimize(size)]
pub fn edit(frame: &mut Frame, from: usize, f: &mut dyn FnMut(&mut Prim)) {
    let words = frame.arena_since(from);
    let mut i = 0;
    while i < words.len() {
        let end = (i + 1 + (words[i] >> 24) as usize).min(words.len());
        let mut j = i + 1;
        while j < end {
            let Some(shape) = shape(words[j]) else { break };
            if j + shape.words > end {
                break;
            }
            if shape.verts > 0 {
                f(&mut Prim { words: &mut words[j..j + shape.words], shape });
            }
            j += shape.words;
        }
        i = end;
    }
}

/// Frames the old page is shown leaving (its last lines are still on their
/// way out when the new page starts), then the new one takes to arrive.
const LEAVE: u8 = 4;
const ARRIVE: u8 = 5;
/// Each line's travel, in sixteenths of a frame, and how much later the
/// screen's bottom starts than its top.
const TRAVEL: i32 = 48;
const STAGGER: i32 = 24;
/// How far a line slides: past the screen's edge.
const SLIDE_PX: i32 = 336;

/// A page change: the old page's lines slide off, top first, then the new
/// page's slide in. Forward pages leave to the left and arrive from the
/// right; going back runs it the other way.
#[derive(Copy, Clone)]
pub struct Slide {
    /// Frames since the change (1 on its first frame).
    t: u8,
    back: bool,
}

impl Slide {
    pub const fn new(back: bool) -> Self {
        Self { t: 0, back }
    }

    /// Only the arrival: the menus opening.
    pub const fn arriving() -> Self {
        Self { t: LEAVE, back: false }
    }

    /// Advances a frame; false once the slide is over.
    pub fn step(&mut self) -> bool {
        self.t += 1;
        self.t <= LEAVE + ARRIVE
    }

    /// The old page is still on screen (and input waits).
    pub fn leaving(&self) -> bool {
        self.t <= LEAVE
    }

    /// How far right a primitive whose top is at line `y` is this frame.
    pub fn offset(&self, y: i16) -> i16 {
        let delay = (y.clamp(20, 220) as i32 - 20) * STAGGER / 200;
        let (frames, dir) = if self.leaving() { (self.t, if self.back { 1 } else { -1 }) } else { (self.t - LEAVE, if self.back { -1 } else { 1 }) };
        let u = ((frames as i32 * 16 - delay).clamp(0, TRAVEL) * 256 / TRAVEL) as i32;
        // Leaving speeds up; arriving slows into place.
        let far = if self.leaving() { u } else { 256 - u };
        (dir * (SLIDE_PX * far * far >> 16)) as i16
    }

    /// Moves everything written since `from` by its line's offset.
    #[inline(never)]
    #[optimize(size)]
    pub fn apply(&self, frame: &mut Frame, from: usize) {
        edit(frame, from, &mut |p| {
            let dx = self.offset(p.xy().1);
            p.shift(dx);
        });
    }
}

/// The highlight's glow at its middle row, added to the screen (its top
/// and bottom rows add [`BAR_EDGE`]/256 of it, its ends fade to nothing).
const BAR_RGB: (u32, u32, u32) = (104, 48, 4);
const BAR_EDGE: u32 = 72;
/// Pixels it reaches past the line's text either side, the last
/// [`BAR_FADE`] of them fading out.
const BAR_PAD: i32 = 26;
const BAR_FADE: i32 = 20;

/// The highlight behind a list's chosen line: an orange glow that glides
/// to the line the cursor moves to.
pub struct Bar {
    /// Its line and its text's width, in sixteenths of a pixel.
    y: i32,
    w: i32,
    /// Jumps to the next line drawn rather than gliding (a page opened).
    snap: bool,
}

impl Bar {
    pub const fn new() -> Self {
        Self { y: 0, w: 0, snap: true }
    }

    pub fn snap(&mut self) {
        self.snap = true;
    }

    /// Glides toward the line at `y` whose text is `w` wide (centred as
    /// the menus centre text) and draws itself behind the text; `flare`
    /// brightens it (the confirm strobe).
    #[optimize(size)]
    pub fn draw(&mut self, frame: &mut Frame, y: i16, w: i16, flare: bool) {
        let (ty, tw) = ((y as i32) << 4, (w as i32) << 4);
        if self.snap {
            (self.y, self.w, self.snap) = (ty, tw, false);
        }
        let glide = |at: &mut i32, to: i32| {
            let d = to - *at;
            *at = if d.abs() < 8 { to } else { *at + d * 3 / 8 };
        };
        glide(&mut self.y, ty);
        glide(&mut self.w, tw);
        let top = ((self.y + 8) >> 4) as i16 - 2;
        let cx = (crate::render::SCREEN_W / 2 + crate::hud::ORIGINAL_X) as i32;
        let half = (self.w >> 5) + BAR_PAD;
        let xs = [cx - half, cx - half + BAR_FADE, cx + half - BAR_FADE, cx + half].map(|x| x as i16);
        let ys = [top, top + 6, top + 12];
        let gain = if flare { 400 } else { 256 };
        let rgb = |edge: bool, end: bool| {
            if end {
                return 0;
            }
            let k = if edge { BAR_EDGE * gain >> 8 } else { gain };
            let ch = |c: u32| (c * k >> 8).min(255);
            ch(BAR_RGB.0) | ch(BAR_RGB.1) << 8 | ch(BAR_RGB.2) << 16
        };
        let xy = |x: i16, y: i16| x as u16 as u32 | (y as u16 as u32) << 16;
        // Additive blending (draw mode ABR 1), dithered as the game draws.
        let mut words = [0u32; 1 + 6 * 8];
        words[0] = gp0::draw_mode_in_range(0, 0, 1, 0, true, false);
        let mut n = 1;
        for row in 0..2 {
            for col in 0..3 {
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (c, r) = (col + dx, row + dy);
                    let color = rgb(r != 1, c == 0 || c == 3);
                    words[n] = if dx == 0 && dy == 0 { packet::SHADED_QUAD | packet::SEMI_TRANSPARENT | color } else { color };
                    words[n + 1] = xy(xs[c], ys[r]);
                    n += 2;
                }
            }
        }
        // Behind the text, which goes in the front slot. One node a quad
        // (9 words with the draw mode): a longer node overruns the GPU's
        // 16-word FIFO on a console. Additive, so the order is free.
        for quad in words[1..].chunks_exact(8) {
            let mut node = [0u32; 9];
            node[0] = words[0];
            node[1..].copy_from_slice(quad);
            frame.packet(1, &node);
        }
    }
}

/// How far a changed value is kicked, frame by frame, toward the side its
/// arrow points.
const KICK: [i16; 7] = [5, 4, 3, 2, 1, 1, 0];
/// The lit arrow: the art (grey) modulated toward the menus' orange.
const ARROW_LIT: u32 = 0x3C_AA_FF;

/// A value changed by left or right: it jumps that way and settles, and
/// the arrow on that side lights.
pub struct Nudge {
    t: u8,
    dir: i8,
}

impl Nudge {
    pub const fn new() -> Self {
        Self { t: KICK.len() as u8, dir: 0 }
    }

    pub fn kick(&mut self, dir: i8) {
        (self.t, self.dir) = (0, dir);
    }

    /// Advances a frame.
    pub fn step(&mut self) {
        self.t = (self.t + 1).min(KICK.len() as u8);
    }

    /// The value's offset this frame.
    pub fn offset(&self) -> i16 {
        KICK.get(self.t as usize).map_or(0, |k| k * self.dir as i16)
    }

    /// The side whose arrow is lit (-1 left, 1 right), or 0.
    pub fn lit(&self) -> i8 {
        if (self.t as usize) < KICK.len() - 1 {
            self.dir
        } else {
            0
        }
    }

    /// Moves the value written since `from` (glyphs whose top is within
    /// `rows` and that start at or right of `x`) and lights the arrow on
    /// the kicked side, art told apart from text by its brighter colour
    /// (the menus draw art at 230, text at 128).
    #[inline(never)]
    #[optimize(size)]
    pub fn apply(&self, frame: &mut Frame, from: usize, rows: (i16, i16), x: i16, arrow_mid: i16) {
        let (dx, lit) = (self.offset(), self.lit());
        if dx == 0 && lit == 0 {
            return;
        }
        edit(frame, from, &mut |p| {
            let (px, py) = p.xy();
            if py < rows.0 || py > rows.1 {
                return;
            }
            if p.color() == 0x00E6_E6E6 {
                let side = if px < arrow_mid { -1 } else { 1 };
                if side == lit {
                    p.shift(dx / 2 + side as i16);
                    p.paint(ARROW_LIT);
                }
            } else if px >= x {
                p.shift(dx);
            }
        });
    }
}

/// 0..=256 along a smooth rise and fall over `period` frames.
fn wave(t: u32, period: u32) -> u32 {
    let p = t % period * 512 / period;
    let tri = if p < 256 { p } else { 512 - p };
    // Smoothstep: eases at both ends.
    tri * tri * (768 - 2 * tri) >> 16
}

/// PRESS START's brightness (128 is the original's) `t` frames after the
/// title appeared: a slow, gentle breath.
pub fn pulse(t: u32) -> u32 {
    92 + wave(t, 110) * 64 / 256
}

/// The glint: frames between sweeps, the first one's delay, how long a
/// sweep takes, and how long its light takes to come up and go.
const GLINT_EVERY: u32 = 300;
const GLINT_FIRST: u32 = 75;
const GLINT_FRAMES: u32 = 44;
const GLINT_FADE: u32 = 8;
/// The logo's rows and the columns the glint's centre crosses (the title
/// image's letters fill lines 14 to 66 and columns 28 to 302).
const LOGO_TOP: i32 = 12;
const LOGO_BOTTOM: i32 = 68;
const SWEEP: (i32, i32) = (10, 316);
/// The band's lean (its top this far right of its bottom) and its profile
/// across: offsets from its centre line and the image's brightness there
/// (128 leaves the image as it is, 255 doubles it), a soft shoulder
/// either side of a bright core.
const GLINT_LEAN: i32 = 26;
const GLINT_PROFILE: [(i32, u32); 5] = [(-13, 128), (-4, 184), (0, 255), (4, 184), (13, 128)];

/// A slanted band of light across the WIPEOUT logo, `t` frames after the
/// title appeared. It is the backdrop itself, still in VRAM at `backdrop`
/// (15-bit, 1:1 with the screen), drawn back over the frame with its
/// colour raised toward the band's middle: the logo's bright metal flares
/// almost white while the dark city behind it barely changes, so the light
/// reads as lying on the letters.
#[inline(never)]
#[optimize(size)]
pub fn glint(frame: &mut Frame, t: u32, backdrop: (u16, u16)) {
    let Some(s) = t.checked_sub(GLINT_FIRST).map(|s| s % GLINT_EVERY).filter(|&s| s < GLINT_FRAMES) else { return };
    // Eased across; the light comes up and goes at the ends.
    let along = wave(s * 128 / GLINT_FRAMES, 256) as i32;
    let cx = SWEEP.0 + (SWEEP.1 - SWEEP.0) * along / 256;
    let level = (s.min(GLINT_FRAMES - 1 - s) * 256 / GLINT_FADE).min(256);
    let lean = |y: i32| GLINT_LEAN * (LOGO_BOTTOM + LOGO_TOP - 2 * y) / (2 * (LOGO_BOTTOM - LOGO_TOP));
    // The texture page holding every column the band touches: the image's
    // first 256 columns, or 64 to 319.
    let min_x = (cx + GLINT_PROFILE[0].0 - GLINT_LEAN / 2).max(0);
    let base = if min_x < 64 { 0 } else { 64 };
    let page = ((backdrop.0 as u32 + base as u32) / 64) | (backdrop.1 as u32 / 256) << 4 | 2 << 7;
    let corner = |(dx, k): (i32, u32), y: i32| {
        let x = (cx + dx + lean(y)).clamp(base, base + 255).min(319);
        let c = 128 + ((k - 128) * level >> 8);
        (c | c << 8 | c << 16, x as u16 as u32 | (y as u32) << 16, (x - base) as u32 | ((y - backdrop.1 as i32) as u32) << 8)
    };
    let mut words = [0u32; 1 + 4 * 12];
    // 15-bit texels, no dithering (the band's edges must match the image
    // exactly).
    words[0] = gp0::draw_mode_from_texpage(page);
    let mut n = 1;
    for pair in GLINT_PROFILE.windows(2) {
        let v = [corner(pair[0], LOGO_TOP), corner(pair[1], LOGO_TOP), corner(pair[0], LOGO_BOTTOM), corner(pair[1], LOGO_BOTTOM)];
        for (k, (color, xy, uv)) in v.into_iter().enumerate() {
            // GP0(3Ch): a shaded textured quad; its second UV word carries
            // the page.
            words[n] = if k == 0 { packet::SHADED_TEXTURED_QUAD | color } else { color };
            words[n + 1] = xy;
            words[n + 2] = uv | if k == 1 { page << 16 } else { 0 };
            n += 3;
        }
    }
    // Nodes of one quad (13 words with the page): a longer node overruns the
    // GPU's 16-word FIFO on a console. Linked last quad first, after the
    // frame's own draw mode again (dithering on), so they draw in order and
    // that mode comes last.
    debug_assert!(n == words.len());
    frame.packet(0, &[gp0::draw_mode_in_range(0, 0, 0, 0, true, false)]);
    for q in (0..4).rev() {
        let mut node = [0u32; 13];
        node[0] = words[0];
        node[1..].copy_from_slice(&words[1 + 12 * q..13 + 12 * q]);
        frame.packet(0, &node);
    }
    // GP0(01h) first: the texture cache may hold other texels from these
    // columns (a track's textures). The front slot draws its last insert
    // first.
    frame.packet(0, &[gp0::CLEAR_CACHE]);
}
