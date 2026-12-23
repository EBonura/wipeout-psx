//! Pure fixed-point helpers, also testable on the host.

pub const SCREEN_W: i16 = 320;
pub const SCREEN_H: i16 = 240;

/// Reject a common screen half-plane using packed GTE coordinates.
/// Each 16-bit lane has its sign bit reserved before subtraction, preventing
/// a borrow between X and Y. Original sign bits handle left/top rejection
/// and exclude negative coordinates from right/bottom rejection.
#[cfg(test)]
pub fn offscreen(a: u32, b: u32, c: u32, d: u32) -> bool {
    offscreen_in(bounds(SCREEN_W as u32, SCREEN_H as u32), a, b, c, d)
}

/// The packed bound [`offscreen_in`] tests against: a `w` x `h` screen.
pub const fn bounds(w: u32, h: u32) -> u32 {
    0x8000_8000 | ((h - 1) << 16) | (w - 1)
}

/// [`offscreen`] for a screen given by its packed [`bounds`] (a split
/// screen's view).
#[inline(always)]
pub fn offscreen_in(bounds: u32, a: u32, b: u32, c: u32, d: u32) -> bool {
    const SIGN: u32 = 0x8000_8000;
    let outside = |p: u32| !(bounds.wrapping_sub(p & !SIGN) | p);
    ((a & b & c & d) | (outside(a) & outside(b) & outside(c) & outside(d))) & SIGN != 0
}

/// Test a projected face against a view expanded by 4 or 16 pixels.
/// Bias both GTE coordinates by 32768. Each lane is then in 31744..=33791,
/// so adding the margin or subtracting the expanded right/bottom edge
/// cannot carry or borrow across lanes. A clear high bit after addition
/// means left/top, and a set high bit after subtraction means right/bottom.
#[inline(always)]
pub fn offscreen_padded(bounds: u32, margin: u32, a: u32, b: u32, c: u32, d: u32) -> bool {
    const SIGN: u32 = 0x8000_8000;
    let pad = margin | (margin << 16);
    let end = (bounds ^ SIGN) + 0x0001_0001 + pad;
    let (a, b, c, d) = (a ^ SIGN, b ^ SIGN, c ^ SIGN, d ^ SIGN);
    let low = !((a + pad) | (b + pad) | (c + pad) | (d + pad));
    let high = (a - end) & (b - end) & (c - end) & (d - end);
    (low | high) & SIGN != 0
}

/// One point of the midpoint edge. Arithmetic shifts retain the same
/// rounding as repeated midpoint subdivision, including negative inputs.
#[inline(always)]
pub fn edge_point<const N: usize>(a: [i32; 3], b: [i32; 3], i: i32) -> [i32; 3] {
    let shift = if N == 2 { 1 } else { 2 };
    let ch = |k: usize| a[k] + (((b[k] - a[k]) * i) >> shift);
    [ch(0), ch(1), ch(2)]
}

/// The full screen's frustum against a ball of radius `r` at view position
/// `v`: the bounds render.rs gives models (twice the radius at the sides).
/// Moving the centre by `off` moves each sum by at most twice that, so a
/// radius grown by twice `off` covers every centre that near.
#[inline(always)]
pub fn ball_in_view([x, y, z]: [i32; 3], r: i32, far: i32) -> bool {
    z + r >= 0 && z - r <= far && x.abs() <= z + 2 * r && y.abs() <= (z * 3 >> 2) + 2 * r
}

/// Whether a point within `r` of view position `v` can project inside the
/// trails' guard band (-300..620, -100..340), from the centre of the whole
/// screen or of either split half: at most 540 pixels across and 280 up or
/// down, at projection distance 160 or more.
#[inline(always)]
pub fn head_in_guard([x, y, z]: [i32; 3], r: i32) -> bool {
    let z = z + r + 8;
    z >= 0 && x.abs() - r <= (7 * z >> 1) + 64 && y.abs() - r <= 2 * z + 64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(x: i16, y: i16) -> u32 {
        x as u16 as u32 | ((y as u16 as u32) << 16)
    }

    fn reference(points: [u32; 4]) -> bool {
        let xy = points.map(|p| (p as i16, (p >> 16) as i16));
        xy.iter().all(|&(x, _)| x < 0)
            || xy.iter().all(|&(x, _)| x >= SCREEN_W)
            || xy.iter().all(|&(_, y)| y < 0)
            || xy.iter().all(|&(_, y)| y >= SCREEN_H)
    }

    #[test]
    fn screen_edges_and_mixed_half_planes() {
        for x in -1024..=1023 {
            for y in [-1024, -1, 0, 239, 240, 1023] {
                let p = pack(x, y);
                for anchor in [pack(-1024, -1024), pack(0, 0), pack(319, 239), pack(1023, 1023)] {
                    for quad in [[p; 4], [p, anchor, p, anchor]] {
                        assert_eq!(offscreen(quad[0], quad[1], quad[2], quad[3]), reference(quad), "{quad:x?}");
                    }
                }
            }
        }
        let mut state = 0x8420_591du32;
        let mut random = || { state ^= state << 13; state ^= state >> 17; state ^= state << 5; state };
        for _ in 0..500_000 {
            let quad = core::array::from_fn(|_| pack((random() % 2048) as i16 - 1024, (random() % 2048) as i16 - 1024));
            assert_eq!(offscreen(quad[0], quad[1], quad[2], quad[3]), reference(quad));
        }
    }

    #[test]
    fn padded_gte_coordinates_do_not_carry_between_axes() {
        for (w, h) in [(320, 240), (320, 120), (160, 240)] {
            let bound = bounds(w, h);
            for m in [4, 16] {
                for x in -1024..=1023i16 {
                    for y in -1024..=1023i16 {
                        let p = pack(x, y);
                        let outside = x < -m || y < -m || x >= w as i16 + m || y >= h as i16 + m;
                        assert_eq!(offscreen_padded(bound, m as u32, p, p, p, p), outside);
                    }
                }
            }
        }
    }

    #[test]
    fn padded_and_view_bounds_match_the_sized_tests() {
        let mut state = 0x1234_5679u32;
        let mut random = || { state ^= state << 13; state ^= state >> 17; state ^= state << 5; state };
        for _ in 0..200_000 {
            let q: [u32; 4] = core::array::from_fn(|_| pack((random() % 2048) as i16 - 1024, (random() % 2048) as i16 - 1024));
            let full = bounds(320, 240);
            assert_eq!(offscreen_in(full, q[0], q[1], q[2], q[3]), offscreen(q[0], q[1], q[2], q[3]));
            // The padded tiers are the bounds of a screen 8 and 32 pixels larger.
            assert_eq!(full + 0x0008_0008, bounds(328, 248));
            assert_eq!(full + 0x0020_0020, bounds(352, 272));
            for bound in [full, bounds(320, 120), bounds(160, 240)] {
                for m in [4, 16] {
                    let [a, b, c, d] = q.map(|p| pack(p as i16 + m, (p >> 16) as i16 + m));
                    let old = offscreen_in(bound + m as u32 * 0x0002_0002, a, b, c, d);
                    assert_eq!(offscreen_padded(bound, m as u32, q[0], q[1], q[2], q[3]), old);
                }
            }
            for (w, h) in [(320, 120), (160, 240)] {
                let xy = q.map(|p| (p as i16, (p >> 16) as i16));
                let expected = xy.iter().all(|&(x, _)| x < 0) || xy.iter().all(|&(x, _)| x >= w)
                    || xy.iter().all(|&(_, y)| y < 0) || xy.iter().all(|&(_, y)| y >= h);
                assert_eq!(offscreen_in(bounds(w as u32, h as u32), q[0], q[1], q[2], q[3]), expected);
            }
        }
    }

    fn midpoint(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
        core::array::from_fn(|k| (a[k] + b[k]) >> 1)
    }

    #[test]
    fn edge_points_preserve_repeated_midpoint_rounding() {
        for a in [-32768, -32767, -1025, -3, -2, -1, 0, 1, 2, 3, 1023, 32766, 32767] {
            for b in -32768..=32767 {
                let a = [a, b, -1];
                let b = [b, a[0], 1];
                let mid = midpoint(a, b);
                let expected = [a, midpoint(a, mid), mid, midpoint(mid, b), b];
                for i in 0..5 {
                    assert_eq!(edge_point::<4>(a, b, i as i32), expected[i]);
                }
                for i in 0..3 {
                    assert_eq!(edge_point::<2>(a, b, i as i32), expected[i * 2]);
                }
            }
        }
    }

    /// Whatever the draws' own bounds and guard band keep, the tests that
    /// skip a ship's pose keep, at every nearby centre.
    #[test]
    fn skipped_ships_would_not_have_drawn() {
        const FAR: i32 = 48_000;
        let mut seed = 7u32;
        let mut at = |k: i32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as i32 % (2 * k + 1) - k
        };
        // visible_rel's bounds for the full screen.
        let shown = |[x, y, z]: [i32; 3], r: i32| {
            !(z + r < 0 || z - r > FAR || x.abs() > z + 2 * r || y.abs() > (z * 3 >> 2) + 2 * r)
        };
        let (mut skipped, mut kept) = (0, 0);
        for i in 0..2_000_000 {
            let k = [1_500, 8_000, 60_000][i % 3];
            let v = [at(k), at(k / 3), at(k)];
            let r = 500 + at(300);
            if ball_in_view(v, r + 8, FAR) { kept += 1 } else {
                skipped += 1;
                assert!(!shown(v, r), "{v:?} {r}");
            }
            // A centre up to 640 away (369 on each axis).
            let p = [v[0] + at(369), v[1] + at(369), v[2] + at(369)];
            assert!(ball_in_view(v, 1024 + 2 * 640 + 8, FAR) || !shown(p, 1024), "{v:?} {p:?}");
            // A trail head inside the ship; trails need it at least 96 half
            // units deep and inside (-300..620, -100..340).
            let n = r * 577 / 1000;
            let h = [v[0] + at(n), v[1] + at(n), v[2] + at(n)];
            if h[2] >= 192 && !head_in_guard(v, r) {
                for (cx, cy) in [(160, 120), (160, 60), (80, 120)] {
                    let (x, y) = (cx + 160 * h[0] / h[2], cy + 160 * h[1] / h[2]);
                    assert!(!((-300..620).contains(&x) && (-100..340).contains(&y)), "{v:?} {h:?}");
                }
            }
        }
        assert!(skipped > 500_000 && kept > 200_000, "{skipped} {kept}");
    }
}
