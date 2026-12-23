//! Fixed-point maths for the simulation.
//!
//! Units follow the original game's 30 Hz integer step:
//! - positions are world units in Q6 (`<< 6`), because the original adds
//!   `velocity >> 6` to the position every step; velocities are in world
//!   units per step in the same Q6;
//! - directions and normals are Q12 unit vectors;
//! - angles are revolutions in Q20 (`1 << 20` is a full turn), so the
//!   original's fractional per-step turn rates keep their precision.

use psx_math::int32::mul_shr_i32;
use psx_math::Wide;

pub type V3 = [i32; 3];

/// A full turn in Q20.
pub const TURN: i32 = 1 << 20;

#[inline]
pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// `v * k >> shift` (`shift < 32`), through the full product so nothing overflows.
#[inline]
pub fn scale(v: V3, k: i32, shift: u32) -> V3 {
    v.map(|c| mul_shr_i32(c, k, shift))
}

/// [`scale`] by 12 for a unit axis `v` (Q12) and a `k` of at most 2^18: the
/// product fits a word, so no upper half is formed.
#[inline]
pub fn along(v: V3, k: i32) -> V3 {
    v.map(|c| {
        debug_assert!(c.abs() <= 8191 && k.abs() <= 1 << 18);
        c.wrapping_mul(k) >> 12
    })
}

/// `a + (b - a) * t >> 12`: the point `t / 4096` of the way from `a` to `b`.
#[inline]
pub fn lerp(a: V3, b: V3, t: i32) -> V3 {
    [0, 1, 2].map(|k| a[k] + mul_shr_i32(b[k] - a[k], t, 12))
}

/// [`lerp`] for angles, taking the short way round.
#[inline]
pub fn lerp_angle(a: V3, b: V3, t: i32) -> V3 {
    [0, 1, 2].map(|k| wrap(a[k] + mul_shr_i32(wrap(b[k] - a[k]), t, 12)))
}

/// Render-only noise for the camera shake (a seed to -0x8000..0x7FFF): the one copy, for the single
/// player and the split screen.
#[inline]
pub fn shake_noise(seed: u32) -> i32 {
    let mut x = seed.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as i32 - 0x8000
}

/// `v * num / den`, rounding toward zero.
#[inline]
pub fn muldiv(v: V3, num: i32, den: i32) -> V3 {
    let den = if den == 0 { 1 } else { den };
    // The SDK's native `mult` + `divu` form: the same quotient as the 64-bit
    // expression for every input (truncating toward zero, wrapping where it
    // does not fit), with no software 64-bit divide on the R3000.
    v.map(|c| psx_math::int32::mul_div_i32(c, num, den))
}

/// Dot product of a vector with a Q12 unit vector: the vector's length
/// along it, in the vector's units.
#[inline]
pub fn dot_unit(v: V3, unit: V3) -> i32 {
    Wide::dot3(v, unit).shr_i32(12)
}

/// The exact dot product, wide enough for world-sized vectors.
#[inline]
pub fn dot64(a: V3, b: V3) -> Wide {
    Wide::dot3(a, b)
}

pub fn len(v: V3) -> i32 {
    // Exact either way: below this bound the squared length fits 31 bits
    // and the 32-bit root avoids the R3000's software 64-bit arithmetic.
    let m = v[0].unsigned_abs().max(v[1].unsigned_abs()).max(v[2].unsigned_abs());
    if m < 26_754 {
        let sq = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
        return psx_math::int32::isqrt_u32(sq as u32) as i32;
    }
    dot64(v, v).isqrt() as i32
}

/// `v` scaled to length 4096.
pub fn normalize(v: V3) -> V3 {
    let l = len(v).max(1);
    muldiv(v, 4096, l)
}

/// `sin` of a Q20 angle, Q12.
#[inline]
pub fn sin(angle: i32) -> i32 {
    psx_math::sincos::sin_q12((angle >> 8) as u16)
}

#[inline]
pub fn cos(angle: i32) -> i32 {
    psx_math::sincos::cos_q12((angle >> 8) as u16)
}

/// An angle in `-TURN / 2 .. TURN / 2`.
#[inline]
pub fn wrap(angle: i32) -> i32 {
    ((angle + TURN / 2) & (TURN - 1)) - TURN / 2
}

/// The angle of `(x, y)` in Q20 turns, `-TURN / 2 .. TURN / 2`. The one live caller (a ship's
/// spawn yaw) and `sin`/`cos` below both work in Q12 (`angle >> 8`), so the SDK's Q12 arctangent,
/// under one Q12 unit of error, carries all the precision they read.
pub fn atan2(y: i32, x: i32) -> i32 {
    wrap(i32::from(psx_math::atan2_q12_fine(y, x)) << 8)
}

/// Whether two vectors are equal, in registers: `==` on three words is a
/// call to `memcmp` in the guest.
#[inline(always)]
pub fn same(a: V3, b: V3) -> bool {
    (a[0] ^ b[0]) | (a[1] ^ b[1]) | (a[2] ^ b[2]) == 0
}

/// Right, down and forward (Q12) of a body with Q20 pitch/yaw/roll, as the
/// original computes a ship's axes; the model's x, y and z axes map to
/// them, and a camera looks along forward.
pub fn basis(angle: V3) -> (V3, V3, V3) {
    let (sx, cx) = (sin(angle[0]), cos(angle[0]));
    let (sy, cy) = (sin(angle[1]), cos(angle[1]));
    let (sz, cz) = (sin(angle[2]), cos(angle[2]));
    let m = |a: i32, b: i32| a * b >> 12;
    let m3 = |a: i32, b: i32, c: i32| (a * b >> 12) * c >> 12;
    let fwd = [-m(sy, cx), -sx, m(cy, cx)];
    let right = [m(cy, cz) + m3(sy, sz, sx), -m(sz, cx), m(sy, cz) - m3(cy, sx, sz)];
    // The original's fin vector negated as a whole, so up is orthogonal to
    // forward and right. The PC rewrite's dir_up negates only its y, which
    // shears every pitched or banked view and model.
    let up = [m3(sy, sx, cz) - m(cy, sz), -m(cx, cz), -(m(sy, sz) + m3(cy, sx, cz))];
    (right, [-up[0], -up[1], -up[2]], fwd)
}

#[path = "native_rng.rs"]
pub mod native_rng;

/// A deterministic local BIOS model, or a handle to the shared boot-owned
/// BIOS stream. Global handles carry no per-owner seed.
pub struct Rng(Option<u32>);

impl Rng {
    /// Local deterministic replay; never reseeds the live BIOS stream.
    pub const fn new(seed: u32) -> Self { Self(Some(seed)) }

    /// The production stream seeded once by the boot owner.
    pub const fn global() -> Self { Self(None) }

    pub fn next(&mut self) -> u32 {
        match &mut self.0 {
            Some(seed) => native_rng::advance(seed),
            None => native_rng::next(),
        }
    }

    /// `lo..hi` (exclusive).
    pub fn range(&mut self, lo: i32, hi: i32) -> i32 {
        if hi <= lo { return lo; }
        lo + (self.next() % (hi - lo) as u32) as i32
    }
}
