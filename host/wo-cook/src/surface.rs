//! Tiled relief for the remastered scenery. Match the source palette and
//! pixels together because classes reuse art under different archive indices.
//! Rebuild at higher density without new palettes or guest-side processing.
use crate::tim::Tim;

#[derive(Clone, Copy)]
enum Surface {
    Granite,
    Ice,
    Basalt,
    Dunes,
    Crag,
    Bank,
    Ripples,
    Vents,
    Plant,
    Tower,
}

fn material(t: &Tim) -> Option<Surface> {
    use Surface::*;
    if t.bpp != 4 || t.clut.len() != 16 {
        return None;
    }
    let key = t
        .clut
        .iter()
        .chain(&t.pixels)
        .fold(2166136261u32, |h, &word| {
            (h ^ u32::from(word)).wrapping_mul(16777619)
        });
    Some(match (t.w * 4, t.h, key) {
        (64, 64, 0x90c5139c) => Granite,
        (128, 128, 0xafabf63b) => Ice,
        (128, 128, 0xe00da60d | 0x57c76adb) => Basalt,
        (144, 96, 0x2cc7ea90) => Dunes,
        (96, 96, 0xca9ebb2f) => Crag,
        (128, 128, 0x016b1a69) => Bank,
        (64, 64, 0xe5ae66f0) => Ripples,
        (64, 64, 0xc54eb979) => Vents,
        (64, 64, 0xdeb20658) => Plant,
        (64, 64, 0x4f5c9eb6) => Tower,
        _ => return None,
    })
}

fn hash(x: i32, y: i32) -> i32 {
    let mut n = (x as u32).wrapping_mul(0x9e3779b9) ^ (y as u32).wrapping_mul(0x85ebca6b);
    n = (n ^ (n >> 16)).wrapping_mul(0x7feb352d);
    ((n ^ (n >> 15)) & 255) as i32
}

// New features are sampled on the destination grid, not enlarged from a
// coarse relief map. Use low-contrast flecks and directional highlights.
fn relief(kind: Surface, x: i32, y: i32) -> i32 {
    use Surface::*;
    let grain = hash(x, y);
    let wave = |u: i32, n: i32| (u.rem_euclid(n) - n / 2).abs();
    let fine = match grain {
        0..=24 => -1,
        230.. => 1,
        _ => 0,
    };
    let ridge = |phase: i32| match phase.rem_euclid(16) {
        0 => 1,
        1 => -1,
        _ => 0,
    };
    match kind {
        Granite | Crag => {
            fine + match grain {
                0..=6 => -1,
                249.. => 1,
                _ => 0,
            }
        }
        Ice => fine + ridge(y + wave(x + y, 32) / 3 + wave(x, 64) / 3),
        Basalt => fine + ridge(x + wave(y + wave(x, 16), 32) / 4),
        Bank => {
            if grain < 12 {
                1
            } else if grain > 242 {
                -1
            } else {
                0
            }
        }
        Ripples => ridge(x + wave(y, 16) / 2) + ridge(y + wave(x, 32) / 3),
        Dunes => ridge(y + wave(x + wave(y, 16) / 2, 24) / 4) + fine,
        // Preserve the existing architectural features at the finer sampling grid.
        Plant | Tower => 0,
        Vents => {
            let (a, b) = (x % 32, y % 32);
            if (a == 4 || a == 27) && b == 4 {
                return 3;
            }
            if a < 2 || b < 2 {
                return if a.min(b) == 0 { -2 } else { 1 };
            }
            if (10..=21).contains(&a) && (8..=24).contains(&b) {
                match b % 5 {
                    0 => 2,
                    1 => -3,
                    _ => 0,
                }
            } else {
                0
            }
        }
    }
}

fn sample(t: &Tim, x: usize, y: usize) -> usize {
    (t.pixels[y * usize::from(t.w) + x / 4] >> (4 * (x % 4)) & 15) as usize
}

// Interpolate only within a single coverage and blend class.
fn resample(t: &Tim, w: usize, h: usize, kind: Surface) -> Vec<u16> {
    let (sw, sh) = (usize::from(t.w) * 4, usize::from(t.h));
    let rgb = |c: u16| [0, 5, 10].map(|s| i32::from((c >> s) & 31u16));
    let palette: Vec<_> = t.clut.iter().copied().map(rgb).collect();
    let mut words = vec![0; w * h / 4];
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = (x * sw / w, y * sh / h);
            let (fx, fy) = ((x * sw % w * 256 / w) as i32, (y * sh % h * 256 / h) as i32);
            let (nx, ny) = ((sx + 1).min(sw - 1), (sy + 1).min(sh - 1));
            let center = sample(
                t,
                if fx >= 128 { nx } else { sx },
                if fy >= 128 { ny } else { sy },
            );
            let c = t.clut[center];
            if c == 0 {
                continue;
            }
            let valid = |j: usize| t.clut[j] != 0 && (t.clut[j] ^ c) & 0x8000 == 0;
            let mut color = [0i32; 3];
            for (xx, wx) in [(sx, 256 - fx), (nx, fx)] {
                for (yy, wy) in [(sy, 256 - fy), (ny, fy)] {
                    let p = sample(t, xx, yy);
                    let src = palette[if valid(p) { p } else { center }];
                    for k in 0..3 {
                        color[k] += src[k] * wx * wy;
                    }
                }
            }
            let light = relief(kind, x as i32, y as i32) * 3;
            let target = color.map(|v| (v + 16384) / 32768 + light);
            let best = (0..16)
                .filter(|&j| valid(j))
                .min_by_key(|&j| {
                    (0..3)
                        .map(|k| (palette[j][k] * 2 - target[k]).pow(2))
                        .sum::<i32>()
                })
                .unwrap();
            words[(y * w + x) / 4] |= (best as u16) << (4 * (x % 4));
        }
    }
    words
}

pub fn resize(t: &mut Tim, track: u8, i: usize) {
    let Some(kind) = material(t) else { return };
    let (sw, sh) = (usize::from(t.w) * 4, usize::from(t.h));
    // Venom's ice uses two overlapping pieces. Rapier fits a single piece.
    let (w, h) = match track {
        3 if sw == 64 => (128, 128),
        3 | 8 | 11 => (sw * 3 / 2, sh * 3 / 2),
        1 | 2 | 6 | 7 | 12 => (sw * 5 / 4, sh * 5 / 4),
        4 | 5 => (sw * 9 / 8, sh * 9 / 8),
        9 if sw == 128 && i == 0 && matches!(kind, Surface::Ice) => (160, 128),
        9 if sw == 128 => return,
        9 => (80, 80),
        13 => (sw * 5 / 4, sh),
        10 | 14 if sw == 64 => (80, 80),
        10 | 14 => (128, 160),
        _ => return,
    };
    if std::env::var_os("WO_TEXSTAT").is_some() {
        eprintln!("density {track} {i} {sw}x{sh} {w}x{h}");
    }
    t.pixels = resample(t, w, h, kind);
    t.w = (w / 4) as u16;
    t.h = h as u16;
}

// Venom has a 128px slot beside the other three ice faces. Put columns
// 32..160 there. The polygons at the left edge reach source U=42, which
// maps to column 53. Round that strip up to whole 4bpp words. The overlap
// lets each polygon sample one piece without adding a single primitive.
pub fn split_ice(t: &mut Tim) -> Tim {
    assert_eq!((t.bpp, t.w, t.h, t.pixels.len()), (4, 40, 128, 40 * 128));
    let mut left = t.clone();
    left.w = 14;
    left.pixels = t.pixels.chunks_exact(40).flat_map(|row| row[..14].iter().copied()).collect();
    t.w = 32;
    t.pixels = t.pixels.chunks_exact(40).flat_map(|row| row[8..].iter().copied()).collect();
    left
}

pub fn ice_uvs(uvs: &mut [(u8, u8)]) -> Result<bool, String> {
    let left = uvs.iter().any(|&(u, _)| u < 31);
    let (origin, width) = if left { (0, 56) } else { (32, 128) };
    for (u, v) in uvs {
        let x = (u16::from(*u) * 5 + 2) / 4;
        if *v >= 128 || !(origin..origin + width).contains(&x) {
            return Err("Silverstream ice polygon crosses the texture boundary".into());
        }
        *u = (x - origin) as u8;
    }
    Ok(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Tim {
        let mut clut = vec![0; 16];
        clut[1] = 0x8000;
        clut[2] = 0x4210;
        clut[3] = 0xffff;
        Tim {
            bpp: 4,
            w: 1,
            h: 2,
            pixels: vec![0x3210, 0x0123],
            clut,
            source_xy: (0, 0),
        }
    }

    #[test]
    fn ice_pieces_share_the_same_texels_and_cover_both_meshes() {
        let mut main = Tim { w: 40, h: 128, pixels: (0..40 * 128).collect(), ..source() };
        let full = main.clone();
        let left = split_ice(&mut main);
        assert_eq!(left.clut, main.clut);
        for y in 0..128 {
            let row = &full.pixels[y*40..][..40];
            assert_eq!(&left.pixels[y*14..][..14], &row[..14]);
            assert_eq!(&main.pixels[y*32..][..32], &row[8..]);
        }
        for seam in [31, 42] {
            let mut a = [(0, 0), (seam, 127)];
            let mut b = [(seam, 127), (127, 127)];
            assert!(ice_uvs(&mut a).unwrap());
            assert!(!ice_uvs(&mut b).unwrap());
            assert_eq!(a[1].0, b[0].0 + 32);
            assert_eq!(b[1], (127, 127));
        }
        assert!(ice_uvs(&mut [(0, 0), (63, 0)]).is_err());
        assert!(ice_uvs(&mut [(0, 128)]).is_err());
    }

    #[test]
    fn architectural_surfaces_keep_their_original_shading() {
        for (kind, side) in [(Surface::Tower, 128), (Surface::Plant, 72)] {
            for y in 0..side {
                for x in 0..side {
                    assert_eq!(relief(kind, x, y), 0);
                }
            }
        }
    }

    #[test]
    fn new_texels_keep_coverage_and_blending_class() {
        let t = source();
        let pixels = resample(&t, 8, 4, Surface::Granite);
        assert_eq!(pixels.len(), 8);
        let output = Tim {
            w: 2,
            h: 4,
            pixels,
            ..t.clone()
        };
        for y in 0..4 {
            for x in 0..8 {
                let c = t.clut[sample(&t, ((x + 1) / 2).min(3), ((y + 1) / 2).min(1))];
                let p = t.clut[sample(&output, x, y)];
                assert_eq!(c == 0, p == 0);
                assert_eq!((c ^ p) & 0x8000, 0);
            }
        }
    }

    #[test]
    fn fractional_size_packs_exact_number_of_words() {
        let t = source();
        let words = resample(&t, 180, 120, Surface::Dunes);
        assert_eq!(words.len(), 5400);
        assert_eq!(words, resample(&t, 180, 120, Surface::Dunes));
    }

    #[test]
    fn unrecognized_disc_art_is_untouched() {
        let mut t = source();
        let old = t.clone();
        resize(&mut t, 3, 21);
        assert_eq!(t.w, old.w);
        assert_eq!(t.h, old.h);
        assert_eq!(t.pixels, old.pixels);
        assert_eq!(t.clut, old.clut);
    }
}
