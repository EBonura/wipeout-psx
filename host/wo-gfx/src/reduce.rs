//! Reduces a generated (large, true-colour) image back to a PS1 texture:
//! the original's size times an integer factor, its bit depth, its
//! transparency mask, a fresh CLUT fitted by k-means in Lab space.

use std::path::Path;

use crate::img::{self, Rgba};
use crate::tim::{self, Tim};

pub fn srgb_lin(c: f32) -> f32 {
    let c = c / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}
pub fn lin_srgb(c: f32) -> f32 {
    let v = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (v * 255.0).clamp(0.0, 255.0)
}

pub fn lab(p: [f32; 3]) -> [f32; 3] {
    let (r, g, b) = (srgb_lin(p[0]), srgb_lin(p[1]), srgb_lin(p[2]));
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
    let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

pub fn d2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

/// Area-average resample in linear light. `wrap` samples across the
/// edges as a tiling texture does.
pub fn resample(w: usize, h: usize, px: &[Rgba], nw: usize, nh: usize, wrap: bool) -> Vec<[f32; 4]> {
    let mut out = Vec::with_capacity(nw * nh);
    let (sx, sy) = (w as f32 / nw as f32, h as f32 / nh as f32);
    // Footprint: the destination texel's box, widened a little for a
    // smoother (tent-like) result when shrinking.
    let grow = 0.25f32;
    for y in 0..nh {
        let (y0, y1) = ((y as f32 - grow) * sy, (y as f32 + 1.0 + grow) * sy);
        for x in 0..nw {
            let (x0, x1) = ((x as f32 - grow) * sx, (x as f32 + 1.0 + grow) * sx);
            let mut acc = [0f32; 4];
            let mut wsum = 0f32;
            let mut yy = y0.floor() as i64;
            while (yy as f32) < y1 {
                let wy = ((yy + 1) as f32).min(y1) - (yy as f32).max(y0);
                let ry = if wrap { yy.rem_euclid(h as i64) } else { yy.clamp(0, h as i64 - 1) } as usize;
                let mut xx = x0.floor() as i64;
                while (xx as f32) < x1 {
                    let wx = ((xx + 1) as f32).min(x1) - (xx as f32).max(x0);
                    let rx = if wrap { xx.rem_euclid(w as i64) } else { xx.clamp(0, w as i64 - 1) } as usize;
                    let p = px[ry * w + rx];
                    let a = p[3] as f32 / 255.0;
                    let wgt = wx * wy;
                    acc[0] += srgb_lin(p[0] as f32) * a * wgt;
                    acc[1] += srgb_lin(p[1] as f32) * a * wgt;
                    acc[2] += srgb_lin(p[2] as f32) * a * wgt;
                    acc[3] += a * wgt;
                    wsum += wgt;
                    xx += 1;
                }
                yy += 1;
            }
            let a = acc[3].max(1e-6);
            out.push([lin_srgb(acc[0] / a), lin_srgb(acc[1] / a), lin_srgb(acc[2] / a), acc[3] / wsum]);
        }
    }
    out
}

/// Fits `k` colours to `pts` (RGB) by k-means in Lab, seeded with `seed`
/// (the original palette's colours), deterministic.
pub fn kmeans(pts: &[[f32; 3]], k: usize, seed: &[[f32; 3]]) -> Vec<[f32; 3]> {
    let labs: Vec<[f32; 3]> = pts.iter().map(|&p| lab(p)).collect();
    let mut cent: Vec<[f32; 3]> = Vec::new();
    for s in seed.iter().take(k) {
        cent.push(*s);
    }
    // Farthest-point fill for the rest.
    while cent.len() < k && cent.len() < pts.len() {
        let cl: Vec<[f32; 3]> = cent.iter().map(|&c| lab(c)).collect();
        let far = (0..pts.len())
            .max_by(|&a, &b| {
                let da = cl.iter().map(|&c| d2(labs[a], c)).fold(f32::MAX, f32::min);
                let db = cl.iter().map(|&c| d2(labs[b], c)).fold(f32::MAX, f32::min);
                da.partial_cmp(&db).unwrap()
            })
            .unwrap();
        cent.push(pts[far]);
    }
    if cent.is_empty() {
        return cent;
    }
    for _ in 0..30 {
        let cl: Vec<[f32; 3]> = cent.iter().map(|&c| lab(c)).collect();
        let mut sum = vec![[0f32; 4]; cent.len()];
        for (i, l) in labs.iter().enumerate() {
            let j = (0..cl.len()).min_by(|&a, &b| d2(*l, cl[a]).partial_cmp(&d2(*l, cl[b])).unwrap()).unwrap();
            for c in 0..3 {
                sum[j][c] += pts[i][c];
            }
            sum[j][3] += 1.0;
        }
        let mut moved = false;
        for (j, s) in sum.iter().enumerate() {
            if s[3] > 0.0 {
                let n = [s[0] / s[3], s[1] / s[3], s[2] / s[3]];
                if d2(n, cent[j]) > 0.01 {
                    moved = true;
                }
                cent[j] = n;
            }
        }
        if !moved {
            break;
        }
    }
    cent
}

pub fn write_tim(path: &Path, t: &Tim) -> Result<(), String> {
    let mut b = Vec::new();
    let p32 = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
    let p16 = |b: &mut Vec<u8>, v: u16| b.extend_from_slice(&v.to_le_bytes());
    p32(&mut b, 0x10);
    p32(&mut b, if t.bpp == 4 { 8 } else { 9 });
    p32(&mut b, 12 + t.clut.len() as u32 * 2);
    p16(&mut b, 0);
    p16(&mut b, 480);
    p16(&mut b, t.clut.len() as u16);
    p16(&mut b, 1);
    for &c in &t.clut {
        p16(&mut b, c);
    }
    p32(&mut b, 12 + t.pixels.len() as u32 * 2);
    p16(&mut b, t.source_xy.0);
    p16(&mut b, t.source_xy.1);
    p16(&mut b, t.w);
    p16(&mut b, t.h);
    for &p in &t.pixels {
        p16(&mut b, p);
    }
    std::fs::write(path, b).map_err(|e| format!("{}: {e}", path.display()))
}

/// `reduce <orig.tim> <generated.png> <out.tim> <out.png> [--wrap] [--scale K] [--keep-clut] [--bleed]`
pub fn main(args: &[String]) -> Result<(), String> {
    if args.len() < 4 {
        return Err("reduce <orig.tim> <generated.png> <out.tim> <out.png> [--wrap] [--scale K] [--keep-clut]".into());
    }
    let orig = tim::parse(&std::fs::read(&args[0]).map_err(|e| format!("{}: {e}", args[0]))?)?;
    let (gw, gh, gpx) = img::read_png(Path::new(&args[1]))?;
    let wrap = args.iter().any(|a| a == "--wrap");
    let keep_clut = args.iter().any(|a| a == "--keep-clut");
    let scale: usize = args.iter().position(|a| a == "--scale").map_or(1, |i| args[i + 1].parse().unwrap());
    let (ow, oh, opx) = crate::tim_rgba(&orig);
    // With --canvas CW,CH the reference was letterboxed (img::upref):
    // crop the generated image back to the picture's own area.
    // Without it the whole generated image is the picture. --register
    // then refines that window so the result overlays the original.
    let mut win = match args.iter().position(|a| a == "--canvas") {
        Some(i) => {
            let v: Vec<usize> = args[i + 1].split(',').map(|s| s.parse().unwrap()).collect();
            let (x, y, s) = img::letterbox(ow, oh, v[0], v[1]);
            let (fx, fy) = (gw as f32 / v[0] as f32, gh as f32 / v[1] as f32);
            [x as f32 * fx, y as f32 * fy, (ow * s) as f32 * fx, (oh * s) as f32 * fy]
        }
        None => [0.0, 0.0, gw as f32, gh as f32],
    };
    if args.iter().any(|a| a == "--register") && !wrap {
        let before = win;
        win = register(gw, gh, &gpx, ow, oh, &opx, win);
        eprintln!(
            "register: window {:.0},{:.0} {:.0}x{:.0} -> {:.0},{:.0} {:.0}x{:.0}",
            before[0], before[1], before[2], before[3], win[0], win[1], win[2], win[3]
        );
    }
    let (gw, gh, gpx) = {
        let (cx, cy) = (win[0].round().max(0.0) as usize, win[1].round().max(0.0) as usize);
        let cw = (win[2].round() as usize).min(gw - cx);
        let ch = (win[3].round() as usize).min(gh - cy);
        let mut o = Vec::with_capacity(cw * ch);
        for yy in cy..cy + ch {
            o.extend_from_slice(&gpx[yy * gw + cx..yy * gw + cx + cw]);
        }
        (cw, ch, o)
    };
    let (nw, nh) = (ow * scale, oh * scale);
    let mut res = resample(gw, gh, &gpx, nw, nh, wrap);
    // --bleed: the outermost texels copy their neighbours inside. A window
    // that registers a little wide takes in the canvas's black bars, which
    // would show as a dark line along a picture whose own edge is plain.
    if args.iter().any(|a| a == "--bleed") && nw > 2 && nh > 2 {
        for x in 0..nw {
            res[x] = res[nw + x];
            res[(nh - 1) * nw + x] = res[(nh - 2) * nw + x];
        }
        for y in 0..nh {
            res[y * nw] = res[y * nw + 1];
            res[y * nw + nw - 1] = res[y * nw + nw - 2];
        }
    }
    let opaque = |x: usize, y: usize| opx[(y / scale) * ow + x / scale][3] != 0;
    let pts: Vec<[f32; 3]> =
        (0..nw * nh).filter(|&i| opaque(i % nw, i / nw)).map(|i| [res[i][0], res[i][1], res[i][2]]).collect();
    let has_clear = opx.iter().any(|p| p[3] == 0);
    let colours = if orig.bpp == 4 { 16 } else { 256 };
    let slots = colours - has_clear as usize;
    // The original palette's opaque colours, as seeds (or kept as is).
    let orig_cols: Vec<(u16, [f32; 3])> = orig
        .clut
        .iter()
        .filter(|&&c| c != 0)
        .map(|&c| {
            let p = img::c15_rgba(c);
            (c, [p[0] as f32, p[1] as f32, p[2] as f32])
        })
        .collect();
    let mut clut: Vec<u16> = Vec::with_capacity(colours);
    if keep_clut {
        clut = orig.clut.clone();
    } else {
        let seed: Vec<[f32; 3]> = orig_cols.iter().map(|c| c.1).collect();
        let cent = kmeans(&pts, slots, &seed);
        if has_clear {
            clut.push(0);
        }
        for c in &cent {
            // Semi-transparency bit from the nearest original entry.
            let stp = orig_cols
                .iter()
                .min_by(|a, b| d2(a.1, *c).partial_cmp(&d2(b.1, *c)).unwrap())
                .is_some_and(|o| o.0 & 0x8000 != 0);
            clut.push(img::rgb_c15(*c, stp));
        }
        clut.resize(colours, clut.last().copied().unwrap_or(0));
    }
    let pal_lab: Vec<Option<[f32; 3]>> = clut
        .iter()
        .map(|&c| {
            (c != 0).then(|| {
                let p = img::c15_rgba(c);
                lab([p[0] as f32, p[1] as f32, p[2] as f32])
            })
        })
        .collect();
    let clear_index = clut.iter().position(|&c| c == 0);
    let per = if orig.bpp == 4 { 4 } else { 2 };
    let mut pixels = vec![0u16; nw / per * nh];
    let mut preview = Vec::with_capacity(nw * nh);
    for y in 0..nh {
        for x in 0..nw {
            let idx = if !opaque(x, y) {
                clear_index.ok_or("original is transparent here but the CLUT has no clear entry")?
            } else {
                let l = lab([res[y * nw + x][0], res[y * nw + x][1], res[y * nw + x][2]]);
                (0..clut.len())
                    .filter(|&i| pal_lab[i].is_some())
                    .min_by(|&a, &b| d2(l, pal_lab[a].unwrap()).partial_cmp(&d2(l, pal_lab[b].unwrap())).unwrap())
                    .unwrap()
            };
            let bits = if per == 4 { 4 } else { 8 };
            pixels[y * (nw / per) + x / per] |= (idx as u16) << ((x % per) * bits);
            preview.push(img::c15_rgba(clut[idx]));
        }
    }
    let out = Tim { bpp: orig.bpp, w: (nw / per) as u16, h: nh as u16, pixels, clut, source_xy: orig.source_xy };
    write_tim(Path::new(&args[2]), &out)?;
    img::write_png(Path::new(&args[3]), nw, nh, &preview);
    Ok(())
}

/// Finds the window [x, y, w, h] of the generated image that best overlays
/// the original (Lab error at the original's texel centres, opaque texels
/// only), by pattern search from `start`. The generated image is first
/// shrunk so that one sample covers about one original texel.
fn register(gw: usize, gh: usize, gpx: &[Rgba], ow: usize, oh: usize, opx: &[Rgba], start: [f32; 4]) -> [f32; 4] {
    // A shrunk copy, about 2 samples per original texel.
    let k = ((start[2] / ow as f32) / 2.0).floor().max(1.0) as usize;
    let (sw, sh) = (gw / k, gh / k);
    let small: Vec<[f32; 3]> = resample(gw, gh, gpx, sw, sh, false).iter().map(|p| lab([p[0], p[1], p[2]])).collect();
    let olab: Vec<Option<[f32; 3]>> =
        opx.iter().map(|p| (p[3] != 0).then(|| lab([p[0] as f32, p[1] as f32, p[2] as f32]))).collect();
    let sample = |x: f32, y: f32| -> [f32; 3] {
        let (x, y) = ((x / k as f32 - 0.5).clamp(0.0, sw as f32 - 1.001), (y / k as f32 - 0.5).clamp(0.0, sh as f32 - 1.001));
        let (x0, y0) = (x as usize, y as usize);
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let p = |xx: usize, yy: usize| small[yy * sw + xx];
        let mut o = [0f32; 3];
        for c in 0..3 {
            o[c] = p(x0, y0)[c] * (1.0 - fx) * (1.0 - fy)
                + p(x0 + 1, y0)[c] * fx * (1.0 - fy)
                + p(x0, y0 + 1)[c] * (1.0 - fx) * fy
                + p(x0 + 1, y0 + 1)[c] * fx * fy;
        }
        o
    };
    let cost = |w: &[f32; 4]| -> f32 {
        let mut e = 0f32;
        for v in 0..oh {
            for u in 0..ow {
                if let Some(l) = olab[v * ow + u] {
                    let g = sample(w[0] + (u as f32 + 0.5) * w[2] / ow as f32, w[1] + (v as f32 + 0.5) * w[3] / oh as f32);
                    e += d2(l, g).sqrt();
                }
            }
        }
        e
    };
    let mut best = start;
    let mut best_e = cost(&best);
    let mut step = [start[2] * 0.06, start[3] * 0.06, start[2] * 0.06, start[3] * 0.06];
    for _ in 0..200 {
        let mut improved = false;
        for p in 0..4 {
            for dir in [-1.0f32, 1.0] {
                let mut c = best;
                c[p] += dir * step[p];
                // Moving the size keeps the centre (zoom about the middle).
                if p >= 2 {
                    c[p - 2] -= dir * step[p] / 2.0;
                }
                if c[0] < 0.0 || c[1] < 0.0 || c[0] + c[2] > gw as f32 || c[1] + c[3] > gh as f32 {
                    continue;
                }
                let e = cost(&c);
                if e < best_e {
                    best_e = e;
                    best = c;
                    improved = true;
                }
            }
        }
        if !improved {
            for s in &mut step {
                *s *= 0.5;
            }
            if step[0] < 0.5 {
                break;
            }
        }
    }
    best
}

