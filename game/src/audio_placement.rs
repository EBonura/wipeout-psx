//! Native positional sound geometry (`SOUND.C`), shared by actual one-shots,
//! crowds and rival engines. The camera's inverse yaw, not its tilted basis,
//! owns pan; its spring velocity owns Doppler. The SOUND.C routines are the same
//! code on the US disc: all 2534 words of the sound region (SCES_000.10
//! 8003d8c0..80040058, SCUS_943.01 8003c7a4..8003ef3c) differ only by relocation.
use crate::fx::V3;
use super::SAMPLE_LEVEL;

pub struct Listener {
    pub pos: V3,
    /// Native inverse-camera yaw in 4096-to-the-turn units.
    pub heading: i32,
    /// Active camera spring velocity, signed world units (native SVECTOR).
    pub vel: V3,
}

impl Listener {
    /// The port view stores body orientation in Q20; CAMERA.C stores the
    /// opposite integer yaw. Quantize first, then negate: -(a>>8) differs
    /// from (-a)>>8 for fractional headings, including negative fractions.
    pub fn from_pose(pos: V3, pose: V3, vel: V3) -> Self {
        Self { pos, heading: (-(pose[1] >> 8)) as i16 as i32, vel }
    }
}

pub(super) fn distance(l: &Listener, pos: V3) -> V3 {
    [0, 1, 2].map(|i| pos[i].wrapping_sub(l.pos[i]) >> 3)
}

pub(super) fn bearing(l: &Listener, pos: V3) -> (i32, V3, i32) {
    let d = distance(l, pos);
    let mag = crate::psx::magnitude(d);
    let mut a = (l.heading.wrapping_sub(crate::psx::ratan2(d[0], d[2])) as i16 as i32) & 4095;
    // UTILS.C ang keeps positive2048, then SOUND.C folds the back half.
    if a > 2048 { a -= 4096; }
    if a > 1024 { a = 2048 - a; }
    if a < -1024 { a = -2048 - a; }
    (mag, d, a)
}

pub(super) fn panned(v: i32, a: i32) -> (i32, i32) {
    let delta = v.wrapping_mul(a) >> 11;
    let (l, r) = (v.wrapping_add(delta), v.wrapping_sub(delta));
    ((l.wrapping_mul(SAMPLE_LEVEL)) >> 15, (r.wrapping_mul(SAMPLE_LEVEL)) >> 15)
}

pub fn placed(l: &Listener, pos: V3) -> (i32, i32) {
    let (mag, _, a) = bearing(l, pos);
    panned((0x2FFF - mag).max(0), a)
}

pub(super) fn engine_pitch(l: &Listener, ship_vel: V3, d: V3, mag: i32) -> i32 {
    let closing = [0, 1, 2].map(|i| (ship_vel[i] >> 6).wrapping_sub(l.vel[i]).wrapping_add(d[i]));
    0x800i32.wrapping_add(mag).wrapping_sub(crate::psx::magnitude(closing))
}

#[cfg(test)]
#[path = "audio_placement_tests.rs"]
mod tests;

/// PAL SetVolume takes signed short arguments, clamps only their upper bound,
/// then scales by sampleLevel. Test audibility before this second adjustment:
/// quiet contacts can produce zero/negative adjusted levels.
pub(super) fn contact_volume(l: i32, r: i32, adjust: Option<i32>) -> (i32, i32) {
    match adjust {
        None => (l, r),
        Some(delta) => {
            let scale = |v: i32| (v.wrapping_add(delta) as i16 as i32).min(0x3fff) * SAMPLE_LEVEL / 0x3fff;
            (scale(l), scale(r))
        }
    }
}

/// SetVolume can leave a negative static SPU level (phase inversion); ordinary
/// unadjusted one-shots retain their existing nonnegative level policy.
pub(super) fn shot_volume(v: i32, full: i32, default: i32, signed: bool) -> i16 {
    let lo = if signed { -0x4000 } else { 0 };
    (v.clamp(lo, 0x3fff) * full / default).clamp(lo, 0x3fff) as i16
}
