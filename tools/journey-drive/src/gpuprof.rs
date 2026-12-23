//! wo-fix (local): GPU time and overdraw per displayed frame (`gpuprof on` .. `gpuprof off NAME`).
//!
//! Every GP0 packet the guest sends between two flips is replayed, in order, into a scratch GPU
//! (the same emulator-core timing law), which gives each packet's drawing cycles; the scratch
//! GPU's pixel tracer gives which packet owns each pixel of the displayed frame at the end, so a
//! packet's visible pixels against the pixels it wrote (its clipped screen area) is the
//! overdraw. Rows per frame go to NAME-gpu.csv, and every packet of the frames listed in
//! `WO_GPUDUMP` (route ticks) to NAME-gpu-TICK.csv.
use emulator_core::gpu::{Gpu, GpuCmdLogEntry};
use std::fmt::Write as _;

const GP0: u32 = 0x1f80_1810;

pub struct GpuProf {
    scratch: Gpu,
    /// The same frames without the drawing packets that left no visible pixel: what a
    /// perfect visibility answer would leave the GPU.
    oracle: Gpu,
    pub frame: Vec<GpuCmdLogEntry>,
    pub rows: String,
    pub dumps: Vec<(u64, String)>,
    dump_ticks: Vec<u64>,
    /// `WO_GPUKEYS=PATH`: per frame, each drawing packet's identity (its words other than
    /// the vertex positions, hashed), cycles and whether any pixel of it was visible, for
    /// an offline estimate of what a per-section visibility list would keep.
    keys: Option<std::io::BufWriter<std::fs::File>>,
    off: (i32, i32),
    area: (i32, i32, i32, i32),
    target: Option<(u32, u32)>,
}

/// What a packet is, for the per-frame sums.
pub fn class(op: u8) -> &'static str {
    match op {
        0x02 => "fill",
        0x20..=0x23 | 0x28..=0x2b => "flat",
        0x30..=0x33 | 0x38..=0x3b => "gouraud",
        0x24..=0x27 => "tex-tri",
        0x2c..=0x2f => "tex-quad",
        0x34..=0x37 => "gtex-tri",
        0x3c..=0x3f => "gtex-quad",
        0x40..=0x5f => "line",
        0x60..=0x7f => "rect",
        0xa0 => "upload",
        _ => "state",
    }
}

fn xy(w: u32) -> (f64, f64) {
    let x = ((w & 0x7ff) as i32) << 21 >> 21;
    let y = (((w >> 16) & 0x7ff) as i32) << 21 >> 21;
    (x as f64, y as f64)
}

fn clip_area(poly: &[(f64, f64)], (l, t, r, b): (f64, f64, f64, f64)) -> f64 {
    let mut out = poly.to_vec();
    for (axis, bound, lo) in [(0, l, true), (0, r, false), (1, t, true), (1, b, false)] {
        let inp = std::mem::take(&mut out);
        for i in 0..inp.len() {
            let (a, c) = (inp[i], inp[(i + 1) % inp.len()]);
            let get = |p: (f64, f64)| if axis == 0 { p.0 } else { p.1 };
            let inside = |p: (f64, f64)| if lo { get(p) >= bound } else { get(p) <= bound };
            if inside(a) {
                out.push(a);
            }
            if inside(a) != inside(c) {
                let k = (bound - get(a)) / (get(c) - get(a));
                out.push((a.0 + (c.0 - a.0) * k, a.1 + (c.1 - a.1) * k));
            }
        }
    }
    let mut s = 0.0;
    for i in 0..out.len() {
        let (a, c) = (out[i], out[(i + 1) % out.len()]);
        s += a.0 * c.1 - c.0 * a.1;
    }
    (s * 0.5).abs()
}

impl GpuProf {
    pub fn new() -> Self {
        let dump_ticks = std::env::var("WO_GPUDUMP").unwrap_or_default().split(',').filter_map(|t| t.parse().ok()).collect();
        GpuProf { scratch: Gpu::new(), oracle: Gpu::new(), frame: Vec::new(), rows: String::from("tick,packets,cycles,written,visible,hidden_cycles,oracle,draws,hidden_draws,classes\n"), dumps: Vec::new(), dump_ticks, keys: std::env::var("WO_GPUKEYS").ok().map(|p| std::io::BufWriter::new(std::fs::File::create(p).unwrap())), off: (0, 0), area: (0, 0, 1023, 511), target: None }
    }

    /// Screen pixels a packet writes: its polygon clipped to the drawing area.
    fn written(&mut self, e: &GpuCmdLogEntry, tris: &mut Vec<[(f64, f64); 3]>) -> f64 {
        let f = e.fifo.as_slice();
        let w = |i: usize| f.get(i).copied().unwrap_or(0);
        let (ox, oy) = (self.off.0 as f64, self.off.1 as f64);
        let at = |i: usize| { let p = xy(w(i)); (p.0 + ox, p.1 + oy) };
        let (l, t, r, b) = self.area;
        let bounds = (l as f64, t as f64, r as f64 + 1.0, b as f64 + 1.0);
        let corners: &[usize] = match e.opcode {
            0x20..=0x23 => &[1, 2, 3],
            0x28..=0x2b => &[1, 2, 3, 4],
            0x24..=0x27 | 0x30..=0x33 => &[1, 3, 5],
            0x2c..=0x2f | 0x38..=0x3b => &[1, 3, 5, 7],
            0x34..=0x37 => &[1, 4, 7],
            0x3c..=0x3f => &[1, 4, 7, 10],
            0x60..=0x7f => {
                let p = at(1);
                let size = match e.opcode >> 3 & 3 {
                    0 => { let s = w(if e.opcode & 4 != 0 { 3 } else { 2 }); ((s & 0xffff) as f64, (s >> 16) as f64) }
                    1 => (1.0, 1.0),
                    2 => (8.0, 8.0),
                    _ => (16.0, 16.0),
                };
                let q = [p, (p.0 + size.0, p.1), (p.0, p.1 + size.1), (p.0 + size.0, p.1 + size.1)];
                tris.push([q[0], q[1], q[2]]);
                tris.push([q[1], q[3], q[2]]);
                return clip_area(&[q[0], q[1], q[3], q[2]], bounds);
            }
            0x02 => {
                let (s, d) = (xy(w(1)), w(2));
                let (fw, fh) = ((d & 0x3ff) as f64, (d >> 16 & 0x1ff) as f64);
                let q = [s, (s.0 + fw, s.1), (s.0, s.1 + fh), (s.0 + fw, s.1 + fh)];
                tris.push([q[0], q[1], q[2]]);
                tris.push([q[1], q[3], q[2]]);
                return fw * fh;
            }
            0xe3 => { self.area.0 = (w(0) & 0x3ff) as i32; self.area.1 = (w(0) >> 10 & 0x1ff) as i32; return 0.0; }
            0xe4 => { self.area.2 = (w(0) & 0x3ff) as i32; self.area.3 = (w(0) >> 10 & 0x1ff) as i32; return 0.0; }
            0xe5 => { self.off = ((w(0) as i32) << 21 >> 21, (w(0) as i32) << 10 >> 21); return 0.0; }
            _ => return 0.0,
        };
        let p: Vec<(f64, f64)> = corners.iter().map(|&i| at(i)).collect();
        tris.push([p[0], p[1], p[2]]);
        if p.len() == 4 {
            tris.push([p[1], p[3], p[2]]);
            clip_area(&p[..3], bounds) + clip_area(&[p[1], p[3], p[2]], bounds)
        } else {
            clip_area(&p, bounds)
        }
    }

    /// Packets as they complete. A frame is the run of packets between two changes of the
    /// drawing area's top left (the guest draws each frame into its own buffer and sets the
    /// area first), evaluated over that buffer's 320 x 240.
    pub fn push(&mut self, tick: u64, log: &[GpuCmdLogEntry]) {
        for e in log {
            if e.opcode == 0xe3 {
                let w = e.fifo.as_slice()[0];
                let at = (w & 0x3ff, w >> 10 & 0x1ff);
                if self.target != Some(at) {
                    if let Some(prev) = self.target {
                        let frame = std::mem::take(&mut self.frame);
                        self.segment(tick, frame, (prev.0, prev.1, 320, 240));
                    }
                    self.target = Some(at);
                }
            }
            self.frame.push(e.clone());
        }
    }

    /// Forget a partial frame (outside the race).
    pub fn reset(&mut self) {
        self.frame.clear();
        self.target = None;
    }

    fn segment(&mut self, tick: u64, frame: Vec<GpuCmdLogEntry>, disp: (u32, u32, u32, u32)) {
        let mut rec: Vec<(u8, u32, u32, u64, f64)> = Vec::with_capacity(frame.len());
        let mut shapes: Vec<Vec<[(f64, f64); 3]>> = Vec::with_capacity(frame.len());
        for e in &frame {
            let before: u64 = self.scratch.gp0_timing_histogram().iter().sum();
            for &word in e.fifo.as_slice() {
                self.scratch.write32(GP0, word);
            }
            let cost = self.scratch.gp0_timing_histogram().iter().sum::<u64>() - before;
            let mut tris = Vec::new();
            let written = self.written(e, &mut tris);
            shapes.push(tris);
            let f = e.fifo.as_slice();
            let tpage = if matches!(e.opcode, 0x24..=0x27 | 0x2c..=0x2f) { f.get(4).map_or(0, |w| w >> 16) } else if matches!(e.opcode, 0x34..=0x37 | 0x3c..=0x3f) { f.get(5).map_or(0, |w| w >> 16) } else { 0 };
            let clut = if matches!(e.opcode, 0x24..=0x27 | 0x2c..=0x2f | 0x34..=0x37 | 0x3c..=0x3f) { f.get(2).map_or(0, |w| w >> 16) } else { 0 };
            rec.push((e.opcode, tpage, clut, cost, written));
        }
        // Visible pixels: back to front from the last packet, a pixel counts for the
        // first packet that reaches it, and an opaque packet (not semi-transparent)
        // hides it from every earlier one. Texels that are transparent (colour 0)
        // are not modelled, so a cut-out sprite counts as opaque.
        let _ = self.scratch.drain_completed_cmd_log();
        let (x0, y0, w, h) = disp;
        let mut covered = vec![false; (w * h) as usize];
        let mut visible = vec![0u32; rec.len()];
        for i in (0..rec.len()).rev() {
            let op = rec[i].0;
            let opaque = op == 0x02 || op & 2 == 0;
            for t in &shapes[i] {
                let (minx, maxx) = (t.iter().map(|p| p.0).fold(f64::MAX, f64::min), t.iter().map(|p| p.0).fold(f64::MIN, f64::max));
                let (miny, maxy) = (t.iter().map(|p| p.1).fold(f64::MAX, f64::min), t.iter().map(|p| p.1).fold(f64::MIN, f64::max));
                let (xa, xb) = ((minx.floor() as i64).max(x0 as i64), (maxx.ceil() as i64).min((x0 + w) as i64));
                let (ya, yb) = ((miny.floor() as i64).max(y0 as i64), (maxy.ceil() as i64).min((y0 + h) as i64));
                let edge = |a: (f64, f64), b: (f64, f64), p: (f64, f64)| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
                let area = edge(t[0], t[1], t[2]);
                if area == 0.0 { continue; }
                for y in ya..yb {
                    for x in xa..xb {
                        let p = (x as f64 + 0.5, y as f64 + 0.5);
                        let (e0, e1, e2) = (edge(t[0], t[1], p), edge(t[1], t[2], p), edge(t[2], t[0], p));
                        let inside = if area > 0.0 { e0 >= 0.0 && e1 >= 0.0 && e2 >= 0.0 } else { e0 <= 0.0 && e1 <= 0.0 && e2 <= 0.0 };
                        if !inside { continue; }
                        let k = ((y - y0 as i64) * w as i64 + (x - x0 as i64)) as usize;
                        if !covered[k] {
                            visible[i] += 1;
                            if opaque { covered[k] = true; }
                        }
                    }
                }
            }
        }
        let (mut cycles, mut written, mut seen, mut hidden) = (0u64, 0f64, 0u64, 0u64);
        let mut by: std::collections::BTreeMap<String, (u64, f64, u64, u64)> = Default::default();
        let mut dump = self.dump_ticks.contains(&tick).then(|| String::from("i,op,class,semi,tpage,clut,cycles,written,visible,words\n"));
        for (i, &(op, tpage, clut, cost, wr)) in rec.iter().enumerate() {
            let v = visible.get(i).copied().unwrap_or(0) as u64;
            cycles += cost;
            written += wr;
            seen += v;
            let draws = !matches!(class(op), "state" | "upload" | "fill");
            if draws && v == 0 {
                hidden += cost;
            }
            let semi = op & 2 != 0 && op >= 0x20;
            let key = format!("{}{}", class(op), if semi { "-semi" } else { "" });
            let a = by.entry(key).or_default();
            a.0 += cost;
            a.1 += wr;
            a.2 += v;
            if draws && v == 0 {
                a.3 += cost;
            }
            if let Some(d) = dump.as_mut() {
                let words: Vec<String> = frame.get(i).map(|e| e.fifo.as_slice().iter().map(|w| format!("{w:08x}")).collect()).unwrap_or_default();
                let _ = writeln!(d, "{i},{op:02x},{},{},{tpage:04x},{clut:04x},{cost},{wr:.0},{v},{}", class(op), semi as u8, words.join(" "));
            }
        }
        let (mut draws, mut hidden_draws) = (0u32, 0u32);
        let before: u64 = self.oracle.gp0_timing_histogram().iter().sum();
        for (i, e) in frame.iter().enumerate() {
            let draw = !matches!(class(e.opcode), "state" | "upload" | "fill");
            let unseen = draw && visible.get(i).copied().unwrap_or(0) == 0;
            draws += draw as u32;
            hidden_draws += unseen as u32;
            if !unseen {
                for &word in e.fifo.as_slice() {
                    self.oracle.write32(GP0, word);
                }
            }
        }
        let oracle = self.oracle.gp0_timing_histogram().iter().sum::<u64>() - before;
        if let Some(out) = self.keys.as_mut() {
            use std::io::Write as _;
            let drawn: Vec<usize> = (0..frame.len()).filter(|&i| !matches!(class(frame[i].opcode), "state" | "upload" | "fill")).collect();
            let _ = out.write_all(&(tick as u32).to_le_bytes());
            let _ = out.write_all(&(drawn.len() as u32).to_le_bytes());
            for i in drawn {
                let e = &frame[i];
                let xy: &[usize] = match e.opcode {
                    0x20..=0x23 => &[1, 2, 3],
                    0x28..=0x2b => &[1, 2, 3, 4],
                    0x24..=0x27 | 0x30..=0x33 => &[1, 3, 5],
                    0x2c..=0x2f | 0x38..=0x3b => &[1, 3, 5, 7],
                    0x34..=0x37 => &[1, 4, 7],
                    0x3c..=0x3f => &[1, 4, 7, 10],
                    _ => &[1],
                };
                let mut hsh = 0xcbf29ce484222325u64;
                for (k, w) in e.fifo.as_slice().iter().enumerate() {
                    // Track quads carry a fogged colour that changes with depth: not identity.
                    let fogged = k == 0 && matches!(e.opcode, 0x2c..=0x2f);
                    if !xy.contains(&k) && !fogged {
                        for b in w.to_le_bytes() { hsh = (hsh ^ b as u64).wrapping_mul(0x100000001b3); }
                    }
                }
                let _ = out.write_all(&hsh.to_le_bytes());
                let _ = out.write_all(&(rec[i].3 as u32).to_le_bytes());
                let _ = out.write_all(&[(visible.get(i).copied().unwrap_or(0) > 0) as u8]);
            }
        }
        let classes: Vec<String> = by.iter().map(|(k, a)| format!("{k}:{}:{:.0}:{}:{}", a.0, a.1, a.2, a.3)).collect();
        let _ = writeln!(self.rows, "{tick},{},{cycles},{written:.0},{seen},{hidden},{oracle},{draws},{hidden_draws},{}", rec.len(), classes.join(" "));
        if let Some(d) = dump {
            self.dumps.push((tick, d));
        }
    }
}
