//! wo-next investigation (local, not for commit): aggregate textured GP0 polygons per
//! texture rectangle: on-screen pixels (clipped to the draw area), texel area and the
//! linear magnification (screen pixels per texel along an axis), plus VRAM upload and
//! sampling maps.
use std::collections::HashMap;
use std::fmt::Write as _;

/// Magnification bin edges (linear, screen px per texel).
pub const EDGES: [f64; 13] = [0.25, 0.35, 0.5, 0.71, 1.0, 1.41, 2.0, 2.83, 4.0, 5.66, 8.0, 11.3, 16.0];

#[derive(Hash, PartialEq, Eq, Clone, Copy)]
pub struct Key {
    /// Texture page attribute bits 0..=8 (x, y, blend, depth).
    pub tpage: u16,
    pub clut: u16,
    pub u0: u8,
    pub v0: u8,
    pub u1: u8,
    pub v1: u8,
}

#[derive(Default, Clone)]
pub struct Acc {
    pub prims: u64,
    pub px: f64,
    pub px_mag: f64,
    pub hist: [f64; 14],
    pub max_mag: f64,
    /// Pixels drawn from a zero-area UV footprint (one texel or a line).
    pub degenerate_px: f64,
}

pub struct GpStat {
    pub map: HashMap<Key, Acc>,
    off: (i32, i32),
    area: (i32, i32, i32, i32),
    pub frames: u64,
    pub uploads: Vec<(u16, u16, u16, u16)>,
    pub textured_prims: u64,
    pub untextured_px: f64,
    pub sprite_px: f64,
    pub cov: Vec<u32>,
    pub frame_id: u32,
    pub buffer_fill: HashMap<(u32, u32), u32>,
    pub gpu_dropped: u64,
    pub cur: HashMap<(u32, u32), Vec<(u8, Vec<u32>, (i32, i32))>>,
    pub cur_key: (u32, u32),
    pub last_disp: (u16, u16),
    pub flips: u64,
    /// wo-fix (local): oversize primitives by GP0 opcode.
    pub dropped_by_op: HashMap<u8, u64>,
    /// Draw order: one step per primitive or clear fill (never reset).
    seq: u32,
    /// Per VRAM pixel, the step of the last primitive the GPU drew there.
    last: Vec<u32>,
    /// Per VRAM pixel, the step of the last primitive the GPU dropped (span
    /// past 1023 x 511) that would have covered it.
    drop: Vec<u32>,
    /// This frame's dropped primitives: draw step, opcode, screen corners.
    pub drops: Vec<(u32, u8, Vec<(i32, i32)>)>,
}

/// How many primitives drawn just before a dropped one may stand in for it.
const DROP_SLACK: u32 = 64;

fn sx(w: u32) -> (f64, f64) {
    let x = ((w & 0x7ff) as i32) << 21 >> 21;
    let y = (((w >> 16) & 0x7ff) as i32) << 21 >> 21;
    (x as f64, y as f64)
}

fn clip(poly: &[(f64, f64)], l: f64, t: f64, r: f64, b: f64) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = poly.to_vec();
    // (axis 0 = x, 1 = y; keep >= bound when lo, <= bound when !lo)
    for (axis, bound, lo) in [(0, l, true), (0, r, false), (1, t, true), (1, b, false)] {
        let inp = std::mem::take(&mut out);
        if inp.is_empty() {
            break;
        }
        let inside = |p: &(f64, f64)| {
            let c = if axis == 0 { p.0 } else { p.1 };
            if lo { c >= bound } else { c <= bound }
        };
        for i in 0..inp.len() {
            let a = inp[i];
            let bpt = inp[(i + 1) % inp.len()];
            let (ia, ib) = (inside(&a), inside(&bpt));
            if ia {
                out.push(a);
            }
            if ia != ib {
                let (ca, cb) = if axis == 0 { (a.0, bpt.0) } else { (a.1, bpt.1) };
                let k = (bound - ca) / (cb - ca);
                out.push((a.0 + (bpt.0 - a.0) * k, a.1 + (bpt.1 - a.1) * k));
            }
        }
    }
    out
}

fn area(p: &[(f64, f64)]) -> f64 {
    let mut s = 0.0;
    for i in 0..p.len() {
        let (a, b) = (p[i], p[(i + 1) % p.len()]);
        s += a.0 * b.1 - b.0 * a.1;
    }
    (s * 0.5).abs()
}

impl GpStat {
    pub fn new() -> Self {
        GpStat { map: HashMap::new(), off: (0, 0), area: (0, 0, 1023, 511), frames: 0, uploads: Vec::new(), textured_prims: 0, untextured_px: 0.0, sprite_px: 0.0, cov: vec![0; 1024 * 512], frame_id: 1, buffer_fill: HashMap::new(), gpu_dropped: 0, cur: HashMap::new(), cur_key: (0, 0), last_disp: (0, 0), flips: 0, dropped_by_op: HashMap::new(), seq: 0, last: vec![0; 1024 * 512], drop: vec![0; 1024 * 512], drops: Vec::new() }
    }

    fn tri(&mut self, key: Key, v: [(f64, f64); 3], uv: [(f64, f64); 3]) {
        let (ox, oy) = (self.off.0 as f64, self.off.1 as f64);
        let pts: Vec<(f64, f64)> = v.iter().map(|p| (p.0 + ox, p.1 + oy)).collect();
        let full = area(&pts);
        let (l, t, r, b) = self.area;
        let clipped = area(&clip(&pts, l as f64, t as f64, r as f64 + 1.0, b as f64 + 1.0));
        let tex = area(&uv);
        let acc = self.map.entry(key).or_default();
        if clipped <= 0.0 {
            return;
        }
        if tex < 0.5 || full <= 0.0 {
            acc.degenerate_px += clipped;
            acc.px += clipped;
            return;
        }
        let mag = (full / tex).sqrt();
        acc.px += clipped;
        acc.px_mag += clipped * mag;
        let bin = EDGES.iter().position(|&e| mag < e).unwrap_or(EDGES.len());
        acc.hist[bin] += clipped;
        if mag > acc.max_mag {
            acc.max_mag = mag;
        }
    }

    pub fn packet(&mut self, opcode: u8, w: &[u32]) {
        match opcode {
            0xe3 => self.area = ((w[0] & 0x3ff) as i32, ((w[0] >> 10) & 0x1ff) as i32, self.area.2, self.area.3),
            0xe4 => self.area = (self.area.0, self.area.1, (w[0] & 0x3ff) as i32, ((w[0] >> 10) & 0x1ff) as i32),
            0xe5 => {
                let x = ((w[0] & 0x7ff) as i32) << 21 >> 21;
                let y = (((w[0] >> 11) & 0x7ff) as i32) << 21 >> 21;
                self.off = (x, y);
            }
            0xa0 if w.len() >= 3 => {
                let (x, y) = ((w[1] & 0x3ff) as u16, ((w[1] >> 16) & 0x1ff) as u16);
                let (ww, hh) = ((w[2] & 0xffff) as u16, (w[2] >> 16) as u16);
                self.uploads.push((x, y, ww, hh));
            }
            0x20..=0x3f => {
                let textured = opcode & 0x04 != 0;
                let quad = opcode & 0x08 != 0;
                let gouraud = opcode & 0x10 != 0;
                let n = if quad { 4 } else { 3 };
                let stride = 1 + textured as usize + gouraud as usize;
                let mut vs = [(0.0, 0.0); 4];
                let mut uvs = [(0.0, 0.0); 4];
                let mut uvw = [0u32; 4];
                for i in 0..n {
                    let base = if gouraud { i * stride } else { 1 + i * (1 + textured as usize) - 1 };
                    let vi = if gouraud { base + 1 } else { base + 1 };
                    let Some(&vw) = w.get(vi) else { return };
                    vs[i] = sx(vw);
                    if textured {
                        let Some(&t) = w.get(vi + 1) else { return };
                        uvw[i] = t;
                        uvs[i] = ((t & 0xff) as f64, ((t >> 8) & 0xff) as f64);
                    }
                }
                if !textured {
                    let (ox, oy) = (self.off.0 as f64, self.off.1 as f64);
                    let (l, t, r, b) = self.area;
                    for tri in [[0usize, 1, 2], [1, 2, 3]].iter().take(n - 2) {
                        let pts: Vec<(f64, f64)> = tri.iter().map(|&k| (vs[k].0 + ox, vs[k].1 + oy)).collect();
                        self.untextured_px += area(&clip(&pts, l as f64, t as f64, r as f64 + 1.0, b as f64 + 1.0));
                    }
                    return;
                }
                self.textured_prims += 1;
                let clut = (uvw[0] >> 16) as u16;
                let tpage = ((uvw[1] >> 16) & 0x1ff) as u16;
                let us = uvs[..n].iter().map(|p| p.0 as u8);
                let vv = uvs[..n].iter().map(|p| p.1 as u8);
                let key = Key {
                    tpage,
                    clut,
                    u0: us.clone().min().unwrap(),
                    u1: us.max().unwrap(),
                    v0: vv.clone().min().unwrap(),
                    v1: vv.max().unwrap(),
                };
                self.map.entry(key).or_default().prims += 1;
                for tri in [[0usize, 1, 2], [1, 2, 3]].iter().take(n - 2) {
                    self.tri(key, [vs[tri[0]], vs[tri[1]], vs[tri[2]]], [uvs[tri[0]], uvs[tri[1]], uvs[tri[2]]]);
                }
            }
            0x60..=0x7f => {
                // Textured or plain rectangles: drawn at one texel per pixel.
                let size = match (opcode >> 3) & 3 {
                    1 => (1.0, 1.0),
                    2 => (8.0, 8.0),
                    3 => (16.0, 16.0),
                    _ => {
                        let i = if opcode & 4 != 0 { 3 } else { 2 };
                        match w.get(i) {
                            Some(&s) => ((s & 0x3ff) as f64, ((s >> 16) & 0x1ff) as f64),
                            None => return,
                        }
                    }
                };
                self.sprite_px += size.0 * size.1;
            }
            _ => {}
        }
    }

    pub fn csv(&self) -> String {
        let mut s = String::from("tpage_x,tpage_y,depth,blend,clut_x,clut_y,u0,v0,u1,v1,prims,px,mean_mag,max_mag,degenerate_px");
        for e in EDGES {
            let _ = write!(s, ",lt{e}");
        }
        s.push_str(",ge16\n");
        let mut keys: Vec<_> = self.map.iter().collect();
        keys.sort_by(|a, b| b.1.px.partial_cmp(&a.1.px).unwrap());
        for (k, a) in keys {
            let good = a.px - a.degenerate_px;
            let mean = if good > 0.0 { a.px_mag / good } else { 0.0 };
            let _ = write!(
                s,
                "{},{},{},{},{},{},{},{},{},{},{},{:.0},{:.3},{:.3},{:.0}",
                (k.tpage & 0xf) * 64,
                ((k.tpage >> 4) & 1) * 256,
                (k.tpage >> 7) & 3,
                (k.tpage >> 5) & 3,
                (k.clut & 0x3f) * 16,
                (k.clut >> 6) & 0x1ff,
                k.u0,
                k.v0,
                k.u1,
                k.v1,
                a.prims,
                a.px,
                mean,
                a.max_mag,
                a.degenerate_px
            );
            for h in a.hist {
                let _ = write!(s, ",{h:.0}");
            }
            s.push('\n');
        }
        s
    }
}

impl GpStat {
    /// Coverage raster with one consistent tie rule (shared edges never leave a gap),
    /// clipped to the draw area; the PS1 GPU drops a primitive spanning more than 1023 x 511.
    fn cover_tri(&mut self, a: (i32, i32), b: (i32, i32), c: (i32, i32)) -> bool {
        let (minx, maxx) = (a.0.min(b.0).min(c.0), a.0.max(b.0).max(c.0));
        let (miny, maxy) = (a.1.min(b.1).min(c.1), a.1.max(b.1).max(c.1));
        self.seq += 1;
        let dropped = maxx - minx >= 1024 || maxy - miny >= 512;
        self.raster(a, b, c, dropped);
        !dropped
    }

    /// The pixels the triangle covers (inside the draw area): drawn ones mark
    /// coverage and draw order, dropped ones only what they would have covered.
    fn raster(&mut self, a: (i32, i32), b: (i32, i32), c: (i32, i32), dropped: bool) {
        let (minx, maxx) = (a.0.min(b.0).min(c.0), a.0.max(b.0).max(c.0));
        let (miny, maxy) = (a.1.min(b.1).min(c.1), a.1.max(b.1).max(c.1));
        let (ox, oy) = self.off;
        let (a, b, mut c) = ((a.0 + ox, a.1 + oy), (b.0 + ox, b.1 + oy), (c.0 + ox, c.1 + oy));
        let mut b2 = b;
        let area2 = (b2.0 - a.0) as i64 * (c.1 - a.1) as i64 - (b2.1 - a.1) as i64 * (c.0 - a.0) as i64;
        if area2 == 0 {
            return;
        }
        if area2 < 0 {
            std::mem::swap(&mut b2, &mut c);
        }
        let (l, t, r, bt) = self.area;
        let x0 = (minx + ox).max(l).max(0);
        let x1 = (maxx + ox).min(r).min(1023);
        let y0 = (miny + oy).max(t).max(0);
        let y1 = (maxy + oy).min(bt).min(511);
        let edges = [(a, b2), (b2, c), (c, a)];
        let (id, seq) = (self.frame_id, self.seq);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let mut inside = true;
                for &(p, q) in &edges {
                    let (dx, dy) = ((q.0 - p.0) as i64, (q.1 - p.1) as i64);
                    let e = dx * (y - p.1) as i64 - dy * (x - p.0) as i64;
                    let tie = dy > 0 || (dy == 0 && dx < 0);
                    if e < 0 || (e == 0 && !tie) {
                        inside = false;
                        break;
                    }
                }
                if inside {
                    let i = y as usize * 1024 + x as usize;
                    if dropped {
                        self.drop[i] = seq;
                    } else {
                        self.cov[i] = id;
                        self.last[i] = seq;
                    }
                }
            }
        }
    }

    fn cover_rect(&mut self, x: i32, y: i32, w: i32, h: i32) {
        let (l, t, r, b) = self.area;
        let id = self.frame_id;
        self.seq += 1;
        for yy in (y.max(t).max(0))..((y + h).min(b + 1).min(512)) {
            for xx in (x.max(l).max(0))..((x + w).min(r + 1).min(1024)) {
                self.cov[yy as usize * 1024 + xx as usize] = id;
                self.last[yy as usize * 1024 + xx as usize] = self.seq;
            }
        }
    }

    /// Coverage bookkeeping for one packet (called alongside `packet`).
    pub fn coverage(&mut self, opcode: u8, w: &[u32]) {
        if matches!(opcode, 0x20..=0x3f | 0x60..=0x7f) {
            let (k, off) = (self.cur_key, self.off);
            if let Some(v) = self.cur.get_mut(&k) {
                v.push((opcode, w.to_vec(), off));
            }
        }
        match opcode {
            0x02 if w.len() >= 3 => {
                let (x, y) = (w[1] & 0x3f0, (w[1] >> 16) & 0x1ff);
                let fw = ((w[2] & 0x3ff) + 0xf) & !0xf;
                if fw >= 256 {
                    self.frame_id += 1;
                    // A clear fill hides whatever an earlier dropped primitive
                    // would have drawn under it.
                    self.seq += 1;
                    self.drops.clear();
                    let fh = (w[2] >> 16) & 0x1ff;
                    for yy in y..(y + fh).min(512) {
                        for xx in x..(x + fw).min(1024) {
                            self.last[yy as usize * 1024 + xx as usize] = self.seq;
                        }
                    }
                    self.buffer_fill.insert((x, y), self.frame_id);
                    self.cur.insert((x, y), Vec::new());
                    self.cur_key = (x, y);
                }
            }
            0x20..=0x3f => {
                let textured = opcode & 0x04 != 0;
                let quad = opcode & 0x08 != 0;
                let gouraud = opcode & 0x10 != 0;
                let n = if quad { 4 } else { 3 };
                let mut v = [(0i32, 0i32); 4];
                for i in 0..n {
                    let vi = if gouraud { i * (2 + textured as usize) + 1 } else { i * (1 + textured as usize) + 1 };
                    let Some(&vw) = w.get(vi) else { return };
                    v[i] = (((vw & 0x7ff) as i32) << 21 >> 21, (((vw >> 16) & 0x7ff) as i32) << 21 >> 21);
                }
                if !self.cover_tri(v[0], v[1], v[2]) {
                    self.drops.push((self.seq, opcode, v[..n].to_vec()));
                    self.gpu_dropped += 1;
                    *self.dropped_by_op.entry(opcode).or_default() += 1;
                }
                if quad && !self.cover_tri(v[1], v[2], v[3]) {
                    self.drops.push((self.seq, opcode, v[..n].to_vec()));
                    self.gpu_dropped += 1;
                    *self.dropped_by_op.entry(opcode).or_default() += 1;
                }
            }
            0x60..=0x7f => {
                let textured = opcode & 4 != 0;
                let Some(&xy) = w.get(1) else { return };
                let (x, y) = (((xy & 0x7ff) as i32) << 21 >> 21, (((xy >> 16) & 0x7ff) as i32) << 21 >> 21);
                let (sw, sh) = match (opcode >> 3) & 3 {
                    1 => (1, 1),
                    2 => (8, 8),
                    3 => (16, 16),
                    _ => match w.get(if textured { 3 } else { 2 }) {
                        Some(&s) => ((s & 0x3ff) as i32, ((s >> 16) & 0x1ff) as i32),
                        None => return,
                    },
                };
                self.cover_rect(x + self.off.0, y + self.off.1, sw, sh);
            }
            _ => {}
        }
    }

    /// Pixels of the displayed buffer where a primitive the GPU dropped would
    /// have been on top: no primitive (or clear fill) drawn after it covers
    /// them. These are visible missing triangles, whatever lies under them
    /// (the hole count misses them where the sky, drawn first, shows through).
    pub fn dropped_visible(&self, dx: u32, dy: u32, w: u32, h: u32) -> u32 {
        self.dropped_visible_px(dx, dy, w, h).len() as u32
    }

    /// The pixels [`Self::dropped_visible`] counts, relative to the display.
    pub fn dropped_visible_px(&self, dx: u32, dy: u32, w: u32, h: u32) -> Vec<(u32, u32)> {
        let mut n = Vec::new();
        for y in dy..(dy + h).min(512) {
            for x in dx..(dx + w).min(1024) {
                let i = y as usize * 1024 + x as usize;
                // A primitive the game drew in a dropped one's place (a cut
                // piece) goes in the same OT slot, so it is drawn just before
                // the dropped one: within DROP_SLACK steps it counts as cover.
                if self.drop[i] > self.last[i].saturating_add(DROP_SLACK) {
                    n.push((x - dx, y - dy));
                }
            }
        }
        n
    }

    /// Pixels of the displayed buffer not drawn since its frame's clear fill.
    pub fn holes(&self, dx: u32, dy: u32, w: u32, h: u32) -> Option<Vec<(u32, u32)>> {
        let id = *self.buffer_fill.get(&(dx & 0x3f0, dy))?;
        let mut out = Vec::new();
        for y in dy..(dy + h).min(512) {
            for x in dx..(dx + w).min(1024) {
                if self.cov[y as usize * 1024 + x as usize] != id {
                    out.push((x - dx, y - dy));
                }
            }
        }
        Some(out)
    }
}

impl GpStat {
    /// The displayed buffer's primitives as CSV: draw index, opcode, screen vertices
    /// (offset applied), texpage/clut/uv words, and whether a hole pixel lies within
    /// two pixels of the primitive's bounding box.
    pub fn draws_csv(&self, dx: u32, dy: u32, holes: &[(u32, u32)]) -> Option<String> {
        let list = self.cur.get(&(dx & 0x3f0, dy))?;
        let mut s = String::from("idx,opcode,near_hole,words,verts\n");
        for (i, (op, w, off)) in list.iter().enumerate() {
            let textured = op & 4 != 0;
            let gouraud = op & 0x10 != 0;
            let n = if (0x20..=0x3f).contains(op) { if op & 8 != 0 { 4 } else { 3 } } else { 1 };
            let mut vs = Vec::new();
            for k in 0..n {
                let vi = if gouraud { k * (2 + textured as usize) + 1 } else { k * (1 + textured as usize) + 1 };
                if let Some(&vw) = w.get(vi) {
                    let x = (((vw & 0x7ff) as i32) << 21 >> 21) + off.0 - dx as i32;
                    let y = ((((vw >> 16) & 0x7ff) as i32) << 21 >> 21) + off.1 - dy as i32;
                    vs.push((x, y));
                }
            }
            let (x0, x1) = (vs.iter().map(|v| v.0).min().unwrap_or(0) - 2, vs.iter().map(|v| v.0).max().unwrap_or(0) + 2);
            let (y0, y1) = (vs.iter().map(|v| v.1).min().unwrap_or(0) - 2, vs.iter().map(|v| v.1).max().unwrap_or(0) + 2);
            let near = n > 1 && holes.iter().any(|&(x, y)| (x as i32) >= x0 && (x as i32) <= x1 && (y as i32) >= y0 && (y as i32) <= y1);
            let words: Vec<String> = w.iter().map(|x| format!("{x:08x}")).collect();
            let verts: Vec<String> = vs.iter().map(|v| format!("{}:{}", v.0, v.1)).collect();
            let _ = writeln!(s, "{i},{op:02x},{},{},{}", near as u8, words.join(" "), verts.join(" "));
        }
        Some(s)
    }
}

/// wo-fix (local): hole components of one displayed frame, split into thin cracks (at most
/// two pixels thick: area <= 2 x the longer bounding side) and wider gaps.
pub fn components(holes: &[(u32, u32)], w: u32, h: u32) -> (u32, u32, u32) {
    let mut mask = vec![false; (w * h) as usize];
    for &(x, y) in holes {
        if x < w && y < h {
            mask[(y * w + x) as usize] = true;
        }
    }
    let (mut thin, mut wide, mut wide_px) = (0, 0, 0);
    let mut stack = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] {
            continue;
        }
        mask[start] = false;
        stack.push(start);
        let (mut n, mut x0, mut y0, mut x1, mut y1) = (0u32, u32::MAX, u32::MAX, 0, 0);
        while let Some(i) = stack.pop() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            n += 1;
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
            let mut push = |j: usize| {
                if mask[j] {
                    mask[j] = false;
                    stack.push(j);
                }
            };
            if x > 0 { push(i - 1); }
            if x + 1 < w { push(i + 1); }
            if y > 0 { push(i - w as usize); }
            if y + 1 < h { push(i + w as usize); }
        }
        let long = (x1 - x0 + 1).max(y1 - y0 + 1);
        if n <= 2 * long {
            thin += 1;
        } else {
            wide += 1;
            wide_px += n;
        }
    }
    (thin, wide, wide_px)
}
