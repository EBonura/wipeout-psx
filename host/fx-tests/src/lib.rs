//! Host tests for the game's pure arithmetic.

#[path = "../../../game/src/fx.rs"]
pub mod fx;

#[cfg(test)]
#[path = "../../../game/src/geometry.rs"]
mod geometry;

#[path = "../../../game/src/rate.rs"]
pub mod rate;

#[cfg(test)]
mod tests {
    use crate::fx::{self, V3};
    use crate::rate;

    fn rng(seed: u32) -> impl FnMut() -> u32 {
        let mut s = seed;
        move || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s
        }
    }

    /// A value of random magnitude, up to the full range.
    fn any(next: &mut impl FnMut() -> u32) -> i32 {
        (next() as i32) >> (next() % 32)
    }

    fn vec3(next: &mut impl FnMut() -> u32) -> V3 {
        [any(next), any(next), any(next)]
    }

    #[test]
    fn scale_matches_the_wide_form() {
        let mut next = rng(0x1111_2222);
        for _ in 0..1_000_000 {
            let v = vec3(&mut next);
            let k = any(&mut next);
            let shift = next() % 32;
            let want = v.map(|c| ((c as i64 * k as i64) >> shift) as i32);
            assert_eq!(fx::scale(v, k, shift), want, "{v:?} {k} {shift}");
        }
    }

    #[test]
    fn lerps_match_the_wide_form() {
        let mut next = rng(0x3333_4444);
        for _ in 0..1_000_000 {
            let (a, b) = (vec3(&mut next), vec3(&mut next));
            // The callers' t is 0..=4096; also try outside it.
            let t = if next() % 4 == 0 { any(&mut next) } else { (next() % 4097) as i32 };
            let wide = [0, 1, 2].map(|k| a[k].wrapping_add((((b[k].wrapping_sub(a[k])) as i64 * t as i64) >> 12) as i32));
            assert_eq!(
                [0, 1, 2].map(|k| a[k].wrapping_add(crate::fx::scale([b[k].wrapping_sub(a[k]), 0, 0], t, 12)[0])),
                wide
            );
            // Angles in range, as the race passes them.
            let (a, b) = (a.map(|v| fx::wrap(v)), b.map(|v| fx::wrap(v)));
            let wide = [0, 1, 2].map(|k| fx::wrap(a[k] + ((fx::wrap(b[k] - a[k]) as i64 * t as i64) >> 12) as i32));
            assert_eq!(fx::lerp_angle(a, b, t), wide);
            let (a, b) = (a.map(|v| v >> 4), b.map(|v| v >> 4));
            let wide = [0, 1, 2].map(|k| a[k] + (((b[k] - a[k]) as i64 * t as i64) >> 12) as i32);
            assert_eq!(fx::lerp(a, b, t), wide);
        }
    }

    #[test]
    fn dot_len_and_sign_match_the_wide_form() {
        let mut next = rng(0x5555_6666);
        let wide_dot = |a: V3, b: V3| a[0] as i64 * b[0] as i64 + a[1] as i64 * b[1] as i64 + a[2] as i64 * b[2] as i64;
        for round in 0..2_000_000u32 {
            let (a, b) = (vec3(&mut next), vec3(&mut next));
            // Keep the sum inside i64, as the callers' vectors are (an i64 sum of three
            // full-range i32 products can overflow; the former code wrapped there too).
            let want = wide_dot(a, b);
            let unit = b.map(|v| v >> 19); // a Q12-sized unit vector
            let want_unit = (a[0] as i64 * unit[0] as i64 + a[1] as i64 * unit[1] as i64 + a[2] as i64 * unit[2] as i64) >> 12;
            assert_eq!(fx::dot_unit(a, unit), want_unit as i32, "{a:?} {unit:?}");
            assert_eq!(fx::dot64(a, b).is_positive(), want > 0, "{a:?} {b:?}");
            assert_eq!(fx::dot64(a, b) > fx::dot64(b, a.map(|v| v >> 1)), want > wide_dot(b, a.map(|v| v >> 1)));
            let want_len = psx_math::int32::isqrt_u64(wide_dot(a, a) as u64) as i32;
            if round % 3 == 0 || a.iter().all(|c| c.unsigned_abs() < 26_754) {
                let m = a.iter().map(|c| c.unsigned_abs()).max().unwrap();
                let exact = if m < 26_754 {
                    psx_math::int32::isqrt_u32((a[0] * a[0] + a[1] * a[1] + a[2] * a[2]) as u32) as i32
                } else {
                    want_len
                };
                assert_eq!(fx::len(a), exact, "{a:?}");
            }
        }
    }

    #[test]
    fn atan2_stays_within_one_q12_unit_of_the_former_cordic() {
        // The former i64 CORDIC, verbatim, as the oracle. fx::atan2 is now the SDK's fine Q12
        // arctangent shifted to Q20, so it may differ by at most one Q12 unit (256 Q20 units).
        const ATAN: [i32; 16] = [131072, 77376, 40884, 20753, 10417, 5213, 2607, 1304, 652, 326, 163, 81, 41, 20, 10, 5];
        let wide = |y: i32, x: i32| -> i32 {
            if x == 0 && y == 0 {
                return 0;
            }
            let (mut x, mut y) = (x as i64, y as i64);
            let mut angle: i64 = 0;
            if x < 0 {
                if y >= 0 {
                    angle = (fx::TURN / 4) as i64;
                    (x, y) = (y, -x);
                } else {
                    angle = -(fx::TURN / 4) as i64;
                    (x, y) = (-y, x);
                }
            }
            while x.abs() > (1 << 40) || y.abs() > (1 << 40) {
                x >>= 4;
                y >>= 4;
            }
            x <<= 12;
            y <<= 12;
            for (i, &a) in ATAN.iter().enumerate() {
                let (nx, ny);
                if y > 0 {
                    nx = x + (y >> i);
                    ny = y - (x >> i);
                    angle += a as i64;
                } else {
                    nx = x - (y >> i);
                    ny = y + (x >> i);
                    angle -= a as i64;
                }
                x = nx;
                y = ny;
            }
            fx::wrap(angle as i32)
        };
        let close = |y: i32, x: i32| {
            let d = fx::wrap(fx::atan2(y, x) - wide(y, x)).abs();
            assert!(d <= 256, "{y} {x}: {d} Q20 units");
            d
        };
        let mut worst = 0;
        let edges = [i32::MIN, i32::MIN + 1, -(1 << 20), -(1 << 17), -(1 << 17) + 1, -1, 0, 1, (1 << 17) - 1, 1 << 17, 1 << 20, i32::MAX - 1, i32::MAX];
        for &y in &edges {
            for &x in &edges {
                worst = worst.max(close(y, x));
            }
        }
        let mut next = rng(0x7777_8888);
        for _ in 0..2_000_000 {
            let (y, x) = (any(&mut next), any(&mut next));
            worst = worst.max(close(y, x));
        }
        eprintln!("worst difference {worst} Q20 units");
    }

    #[test]
    fn record_steps_matches_the_wide_form() {
        let wide = |steps: u32| -> u32 {
            if rate::PAL {
                let converted = steps as u64 * 6 / 5;
                if converted > u32::MAX as u64 { u32::MAX } else { converted as u32 }
            } else {
                steps
            }
        };
        for steps in (0..100_000).chain([u32::MAX, u32::MAX - 1, u32::MAX / 6 * 5, u32::MAX / 6 * 5 + 1, u32::MAX / 6 * 5 + 5]) {
            assert_eq!(rate::record_steps(steps), wide(steps), "{steps}");
        }
        let mut next = rng(0x9999_aaaa);
        for _ in 0..2_000_000 {
            let steps = next() >> (next() % 32);
            assert_eq!(rate::record_steps(steps), wide(steps), "{steps}");
        }
    }
}

#[cfg(test)]
mod native_rng_stream {
    /// `native_rng::advance` is the BIOS rand recurrence: the former multiply and add, bit for bit.
    #[test]
    fn advance_equals_the_firmware_recurrence() {
        let mut seed = 0x1234_5678u32;
        let mut old = seed;
        for _ in 0..1_000_000 {
            old = old.wrapping_mul(0x41c6_4e6d).wrapping_add(0x3039);
            let expected = (old >> 16) & 0x7fff;
            assert_eq!(crate::fx::native_rng::advance(&mut seed), expected);
            assert_eq!(seed, old);
        }
    }
}

#[cfg(test)]
mod overlay_hash_twin {
    /// The host twin in `wo-tools` (overlay.rs `code_hash`) equals the SDK's `WordFnv32`, which the guest
    /// calls, over every length up to 300 words of a fixed stream.
    #[test]
    fn host_twin_equals_the_sdk_word_hash() {
        let twin = |code: &[u8]| {
            code.chunks_exact(4)
                .fold(0x811c_9dc5u32, |h, w| (h ^ u32::from_le_bytes(w.try_into().unwrap())).wrapping_mul(0x0100_0193))
        };
        let mut x = 0x1234_5678u32;
        let words: Vec<u32> = (0..300)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                x
            })
            .collect();
        for n in 0..=words.len() {
            let bytes: Vec<u8> = words[..n].iter().flat_map(|w| w.to_le_bytes()).collect();
            assert_eq!(twin(&bytes), psx_pack::WordFnv32::of(&words[..n]), "{n} words");
        }
    }
}
