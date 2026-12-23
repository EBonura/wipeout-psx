//! Smaller copies of billboard textures (mip levels).
//!
//! A billboard drawn at fewer pixels than its texture has texels reads texels
//! it never shows, and once its texture outgrows the GPU's 2 KB texture cache
//! every pixel pays for misses (PSoXide hwtest v2.4, records 0x8E0 to 0x92B).
//! The guest draws such a billboard from a copy half or a quarter the size:
//! the same palette and the same CLUT, each texel the area average (in linear
//! light) of the texels it covers, matched back to the nearest palette colour.

use crate::tim::Tim;

/// Textures narrower or shorter than this keep one level: their footprint
/// already fits the cache.
pub const MIN_TEXELS: u16 = 32;

fn per_halfword(t: &Tim) -> usize {
    if t.bpp == 4 {
        4
    } else {
        2
    }
}

/// Size in texels.
pub fn texels(t: &Tim) -> (usize, usize) {
    (t.w as usize * per_halfword(t), t.h as usize)
}

fn texel(t: &Tim, x: usize, y: usize) -> usize {
    let n = per_halfword(t);
    let word = t.pixels[y * t.w as usize + x / n];
    let bits = 16 / n;
    ((word >> ((x % n) * bits)) & ((1 << bits) - 1)) as usize
}

fn linear(c5: u16) -> f64 {
    (c5 as f64 / 31.0).powf(2.2)
}

/// RGB of a 15-bit colour, linear light.
fn rgb(c: u16) -> [f64; 3] {
    [linear(c & 31), linear(c >> 5 & 31), linear(c >> 10 & 31)]
}

/// The copy `1 << level` times smaller (rounded up) of `t`, in the same
/// depth and with the same CLUT. Clear texels (CLUT colour 0) keep the full
/// size's share of the texture.
pub fn shrink(t: &Tim, level: u32) -> Tim {
    let f = 1usize << level;
    let (tw, th) = texels(t);
    let (mw, mh) = (tw.div_ceil(f), th.div_ceil(f));
    let transparent: Vec<bool> = t.clut.iter().map(|&c| c == 0).collect();
    let palette: Vec<[f64; 3]> = t.clut.iter().map(|&c| rgb(c)).collect();
    let first_clear = transparent.iter().position(|&t| t);
    let n = per_halfword(t);
    let bits = 16 / n;
    let hw = mw.div_ceil(n);
    // Each texel's box: the linear sum of its opaque texels, how many are
    // opaque, how many it covers, and which palette entries it holds.
    let mut boxes = Vec::with_capacity(mw * mh);
    let mut opaque_all = 0usize;
    for my in 0..mh {
        for mx in 0..mw {
            let (mut sum, mut opaque, mut total) = ([0f64; 3], 0usize, 0usize);
            let mut seen = Vec::new();
            for y in my * f..((my + 1) * f).min(th) {
                for x in mx * f..((mx + 1) * f).min(tw) {
                    let i = texel(t, x, y);
                    total += 1;
                    if transparent.get(i).copied().unwrap_or(false) {
                        continue;
                    }
                    opaque += 1;
                    let c = palette.get(i).copied().unwrap_or([0.0; 3]);
                    for k in 0..3 {
                        sum[k] += c[k];
                    }
                    seen.push(i);
                }
            }
            opaque_all += opaque;
            boxes.push((sum, opaque, total, seen));
        }
    }
    // Clear texels: as many as keep the full size's opaque share, taking the
    // boxes with the fewest opaque texels first (a box with none is always
    // clear), so silhouettes neither grow nor thin.
    let mut clear = vec![false; boxes.len()];
    if first_clear.is_some() {
        let keep = ((opaque_all as f64 / (tw * th) as f64) * boxes.len() as f64).round() as usize;
        let mut order: Vec<usize> = (0..boxes.len()).collect();
        order.sort_by(|&a, &b| {
            let fa = boxes[a].1 as f64 / boxes[a].2 as f64;
            let fb = boxes[b].1 as f64 / boxes[b].2 as f64;
            fb.total_cmp(&fa).then(a.cmp(&b))
        });
        for (rank, &i) in order.iter().enumerate() {
            clear[i] = rank >= keep || boxes[i].1 == 0;
        }
    }
    // Colours: the box's linear mean plus the error the texel before it on
    // the row left (matched in linear light), so the copy keeps the
    // texture's mean colour instead of drifting with the palette's spacing.
    let mut pixels = vec![0u16; hw * mh];
    let mut carry = [0f64; 3];
    for (k, (sum, opaque, _, seen)) in boxes.iter().enumerate() {
        let (mx, my) = (k % mw, k / mw);
        if mx == 0 {
            carry = [0.0; 3];
        }
        let index = if clear[k] {
            first_clear.unwrap()
        } else if seen.iter().all(|&i| i == seen[0]) {
            seen[0]
        } else {
            let want: [f64; 3] = core::array::from_fn(|c| sum[c] / *opaque as f64 + carry[c]);
            let mut best = (f64::MAX, seen[0]);
            for (i, c) in palette.iter().enumerate() {
                if transparent[i] {
                    continue;
                }
                let d = 3.0 * (c[0] - want[0]).powi(2) + 4.0 * (c[1] - want[1]).powi(2) + 2.0 * (c[2] - want[2]).powi(2);
                if d < best.0 {
                    best = (d, i);
                }
            }
            let got = palette[best.1];
            // At most half a step of error carries, so no streaks form.
            carry = core::array::from_fn(|c| ((want[c] - got[c]) * 0.5).clamp(-0.05, 0.05));
            best.1
        };
        pixels[my * hw + mx / n] |= (index as u16) << ((mx % n) * bits);
    }
    Tim { bpp: t.bpp, w: hw as u16, h: mh as u16, pixels, clut: t.clut.clone(), source_xy: (0, 0) }
}

/// Mean luminance of the opaque texels (linear light, Rec. 709 weights) and
/// the share of texels that are opaque.
pub fn mean_luminance(t: &Tim) -> (f64, f64) {
    let (tw, th) = texels(t);
    let (mut sum, mut n) = (0f64, 0usize);
    for y in 0..th {
        for x in 0..tw {
            let i = texel(t, x, y);
            let c = t.clut.get(i).copied().unwrap_or(0);
            if c == 0 {
                continue;
            }
            let [r, g, b] = rgb(c);
            sum += 0.2126 * r + 0.7152 * g + 0.0722 * b;
            n += 1;
        }
    }
    (sum / n.max(1) as f64, n as f64 / (tw * th).max(1) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tim4(w: usize, h: usize, at: impl Fn(usize, usize) -> u16, clut: Vec<u16>) -> Tim {
        let mut pixels = vec![0u16; w.div_ceil(4) * h];
        for y in 0..h {
            for x in 0..w {
                pixels[y * w.div_ceil(4) + x / 4] |= at(x, y) << ((x % 4) * 4);
            }
        }
        Tim { bpp: 4, w: w.div_ceil(4) as u16, h: h as u16, pixels, clut, source_xy: (0, 0) }
    }

    #[test]
    fn a_flat_texture_stays_its_colour_and_halves() {
        let mut clut = vec![0x1234; 16];
        clut[0] = 0;
        let t = tim4(100, 100, |_, _| 5, clut);
        let m = shrink(&t, 1);
        assert_eq!(texels(&m), (52, 50)); // 50 texels in 13 halfwords
        assert!((0..50).all(|y| (0..50).all(|x| texel(&m, x, y) == 5)));
        let q = shrink(&t, 2);
        assert_eq!((q.w, q.h), (7, 25));
    }

    #[test]
    fn copies_keep_the_opaque_share() {
        let mut clut = vec![0x7fff; 16];
        clut[0] = 0;
        let opaque = |m: &Tim| (0..4).flat_map(|y| (0..4).map(move |x| (x, y))).filter(|&(x, y)| texel(m, x, y) != 0).count();
        // One texel in four opaque: a quarter of the copy's texels are.
        let t = tim4(8, 8, |x, y| if x % 2 == 0 && y % 2 == 0 { 3 } else { 0 }, clut.clone());
        assert_eq!(opaque(&shrink(&t, 1)), 4);
        let t = tim4(8, 8, |x, y| if x % 2 == 0 && y % 2 == 0 { 0 } else { 3 }, clut.clone());
        assert_eq!(opaque(&shrink(&t, 1)), 12);
        // A solid left half stays the solid left half.
        let t = tim4(8, 8, |x, _| if x < 4 { 3 } else { 0 }, clut);
        let m = shrink(&t, 1);
        assert!((0..4).all(|y| (0..4).all(|x| (texel(&m, x, y) != 0) == (x < 2))));
    }

    #[test]
    fn a_mix_takes_the_nearest_palette_colour() {
        // Black and white average to a mid grey in linear light, which is
        // nearer the light grey than the dark one.
        let mut clut = vec![0u16; 16];
        clut[1] = 0x8000; // black, opaque
        clut[2] = 0x7fff;
        clut[3] = 10 | 10 << 5 | 10 << 10;
        clut[4] = 23 | 23 << 5 | 23 << 10;
        let t = tim4(8, 8, |x, _| if x % 2 == 0 { 1 } else { 2 }, clut);
        assert_eq!(texel(&shrink(&t, 1), 0, 0), 4);
    }
}

/// Whether texel (`x`, `y`) of a 4 or 8 bpp texture draws: the GPU skips
/// texels whose CLUT colour is 0000h.
pub fn opaque(t: &Tim, x: usize, y: usize) -> bool {
    t.clut.get(texel(t, x, y)).is_some_and(|&c| c != 0)
}
