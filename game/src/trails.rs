//! Engine trails in the style of WipEout 2097, an addition to the original
//! (Options > SHIP TRAILS, on by default).
//!
//! What 2097 draws, from its attract demos and a driven race: every ship
//! leaves a blue additive streak from its engine along the path it flew,
//! so it bends through turns; it is brightest along its middle and fades
//! to nothing at its edges, it is a few ship lengths long at racing speed
//! and grows from nothing at the start, and a small star flare sits on the
//! nozzle. The same blue for every team.
//!
//! 2097's ships have one engine; the original's have engine pods (the
//! cooked plume tips, up to three), so near ships get a trail per pod and
//! distant ones a single trail from the pods' centre. Every third step a
//! ship keeps its pods' (and their centre's) positions, [`SAMPLES`] of
//! them. A trail runs from the pod where the ship is drawn now back
//! through those points, as a ribbon facing the camera: the points are
//! projected, each gets a sideways offset across the projected path, and
//! every span is two Gouraud quads (edge, middle, edge) blended
//! additively. Nothing here reads or changes the race.

use core::ptr::{self, addr_of_mut};
use psx_hw::gpu::{gp0, packet};

use psx_gte::{read_data, write_data, ops, scene};
use wo_format::{model, Common, NO_PLUME};

use crate::fx::{self, V3};
use crate::race::{self, Race};
use crate::render::{self, Frame, Instance, View};
use crate::ship::{Mode, SHIPS};

/// Positions kept per pod, one every [`EVERY`] steps (30 Hz): 0.4 s of
/// flight, about six ship lengths at top speed.
pub const SAMPLES: usize = 4;
const EVERY: u16 = 3;
/// The oldest point's age in steps; a trail fades out by then.
const MAX_AGE: usize = SAMPLES * EVERY as usize + 1;
/// Points of a ribbon: the pod now, then the samples.
const POINTS: usize = SAMPLES + 1;
/// A jump this far between steps (world units, summed axes) is a reset,
/// not flight (a restart, a rescue drop). Flight covers well under half
/// of it, and it keeps a whole trail within 16 bits of its ship.
const JUMP: i32 = 2_000;
/// Engine pods a ship may have (the cooked plume tips), plus their centre.
const ENGINES: usize = 3;
const SLOTS: usize = ENGINES + 1;
/// Half a pod's ribbon's width at the pod, world units, and a single
/// centre ribbon's.
const HALF_WIDTH: i32 = 22;
const HALF_WIDTH_CENTRE: i32 = 33;
/// Within this depth of the camera (half units, 1,400 world units: the
/// player's ship in the chase view at any distance option) a ship draws a
/// ribbon per pod, beyond it one from the pods' centre through every
/// sample, and from [`FAR_Z`] (8,000 world units) on through every other
/// sample.
const POD_Z: i32 = 700;
const FAR_Z: i32 = 4_000;
/// A rival's trail stays visible however far it is: never narrower on
/// screen than this half width (pixels), and brighter with depth, up to
/// twice as bright from [`BOOST_Z`] beyond [`POD_Z`] on (half units).
const MIN_HALF_PX: i32 = 2;
const BOOST_Z: i32 = 3_000;
/// Steps after the start before trails show, and over which they come up.
const START_DELAY: i32 = 45;
const START_RAMP: i32 = 30;
/// The trail's reach from its ship for the view test (world units).
const REACH: u32 = 13_000;
/// Speed (Q6 units a step) at which a trail is at full strength: 8,192,
/// so strength (Q12) is half the speed.
const FULL_SPEED_SHIFT: u32 = 1;
/// The middle colour at full strength (2097's blue, measured on its
/// frames as about (16, 74, 255) over a dark track).
const BLUE: (i32, i32, i32) = (20, 64, 240);
/// The flare's core colour and size (world units at full strength).
const FLARE: (i32, i32, i32) = (150, 190, 255);
const FLARE_SIZE: i32 = 40;
/// Widest a ribbon or flare may get on screen, pixels: the player's own
/// trail passes just under the camera.
const MAX_HALF_PX: i32 = 24;
/// GP0(E1h): dithering on, additive blending (B + F) for the untextured
/// semi-transparent quads that follow in the same packet.
const ADDITIVE: u32 = gp0::draw_mode_in_range(0, 0, 1, 0, true, false);
/// GP0(3Ah): a semi-transparent Gouraud quad.
const QUAD: u32 = packet::SHADED_QUAD | packet::SEMI_TRANSPARENT;

#[derive(Copy, Clone)]
struct Trail {
    /// Each slot's samples (pods, then their centre), world units;
    /// `at[slot][head]` is the newest, taken at step `born[head]`.
    at: [[V3; SAMPLES]; SLOTS],
    born: [u16; SAMPLES],
    head: u8,
    len: u8,
    /// Steps the ship has taken, and its `prev_pos` at the last one: a
    /// ship that has stepped since has a new one.
    steps: u16,
    tag: V3,
    /// The pods in model space (the plume tips), then their centre.
    engines: [V3; SLOTS],
    count: u8,
}

static mut TRAILS: [Trail; SHIPS] = [Trail {
    at: [[[0; 3]; SAMPLES]; SLOTS],
    born: [0; SAMPLES],
    head: 0,
    len: 0,
    steps: 0,
    tag: [0; 3],
    engines: [[0; 3]; SLOTS],
    count: 0,
}; SHIPS];

fn trails() -> &'static mut [Trail; SHIPS] {
    // SAFETY: single-threaded; only this module touches the trails.
    unsafe { &mut *addr_of_mut!(TRAILS) }
}

/// Clears every trail at the start of a race and finds each ship's pods.
pub fn reset<const SPLIT: bool>(race: &Race, common: &Common) {
    for (i, t) in trails().iter_mut().enumerate() {
        let s = &race.ships[i];
        let m = model::SHIPS + race::model_of(s.pilot);
        let base = common.bank.vertices_of(&common.parts(m)[0]);
        let mut sum = [0i32; 3];
        t.count = 0;
        for &p in common.models[m].plume.iter() {
            if p != NO_PLUME && (p as usize) < base.len() {
                let v = [base[p as usize].x as i32, base[p as usize].y as i32, base[p as usize].z as i32];
                t.engines[t.count as usize] = v;
                sum = [sum[0] + v[0], sum[1] + v[1], sum[2] + v[2]];
                t.count += 1;
            }
        }
        let n = (t.count as i32).max(1);
        t.engines[t.count as usize] = sum.map(|c| c / n);
        t.len = 0;
        t.head = 0;
        t.steps = 0;
        t.tag = s.prev_pos;
    }
}

/// A model-space point placed with axes (Q12) at `pos`.
#[inline(always)]
fn place(pos: V3, right: V3, down: V3, fwd: V3, p: V3) -> V3 {
    [0, 1, 2].map(|c| pos[c] + ((right[c] * p[0] + down[c] * p[1] + fwd[c] * p[2]) >> 12))
}

/// Counts the steps of every ship that stepped since the last call and
/// keeps a sample every [`EVERY`]. Once a frame, whichever views draw it.
pub fn update<const SPLIT: bool>(race: &Race) {
    // Nothing is kept on the grid: trails start with the race.
    if race.player().mode == Mode::Intro {
        return;
    }
    for (i, t) in trails().iter_mut().enumerate() {
        let s = &race.ships[i];
        if fx::same(s.prev_pos, t.tag) {
            continue;
        }
        let d = [0, 1, 2].map(|c| (s.prev_pos[c] - t.tag[c]) >> 6);
        if d[0].abs() + d[1].abs() + d[2].abs() > JUMP {
            t.len = 0;
        }
        t.tag = s.prev_pos;
        t.steps = t.steps.wrapping_add(1);
        if t.steps % EVERY != 0 {
            continue;
        }
        // A stepped ship's stored axes are its previous step's, the same
        // pose as prev_pos (see Race::ship_pose).
        let pos = s.prev_pos.map(|c| c >> 6);
        t.head = if t.head as usize + 1 == SAMPLES { 0 } else { t.head + 1 };
        for slot in 0..=t.count as usize {
            t.at[slot][t.head as usize] = place(pos, s.right, s.down, s.fwd, t.engines[slot]);
        }
        t.born[t.head as usize] = t.steps;
        t.len = (t.len + 1).min(SAMPLES as u8);
    }
}

fn rgb(c: (i32, i32, i32), k: i32) -> u32 {
    let ch = |v: i32| ((v * k) >> 12).min(255) as u32;
    ch(c.0) | ch(c.1) << 8 | ch(c.2) << 16
}

/// Packed screen positions (x low, y high, 16 bits each) added and
/// subtracted half by half, so a carry never crosses into the other half.
#[inline(always)]
fn add_xy(a: u32, b: u32) -> u32 {
    ((a & 0xFFFF_0000).wrapping_add(b & 0xFFFF_0000)) | (a.wrapping_add(b) & 0xFFFF)
}

#[inline(always)]
fn sub_xy(a: u32, b: u32) -> u32 {
    ((a & 0xFFFF_0000).wrapping_sub(b & 0xFFFF_0000)) | (a.wrapping_sub(b) & 0xFFFF)
}

/// Strength by age in steps (Q12): full for half the trail's life, then
/// down to nothing.
const FADE: [i32; MAX_AGE + 2] = {
    let mut f = [0; MAX_AGE + 2];
    let mut k = 0;
    while k < MAX_AGE + 2 {
        let left = if k < MAX_AGE { MAX_AGE - k } else { 0 };
        let v = 2 * left;
        f[k] = (if v < MAX_AGE { v } else { MAX_AGE } * 4096 / MAX_AGE) as i32;
        k += 1;
    }
    f
};

/// Half widths by age, as the numerator of offset = num / (sz * |d|) in
/// Q12: world half width times H / 2 (depths are half units), from the
/// full width at the pod down to half of it at the oldest point.
const fn widths(half_width: i32) -> [i32; MAX_AGE + 2] {
    let mut w = [0; MAX_AGE + 2];
    let mut k = 0;
    while k < MAX_AGE + 2 {
        let age = if k < MAX_AGE { k } else { MAX_AGE };
        let half = half_width * (2 * MAX_AGE - age) as i32 / (2 * MAX_AGE) as i32;
        w[k] = (half * render::PROJECTION_H as i32 / 2) << 12;
        k += 1;
    }
    w
}
const WIDTH_POD: &[i32; MAX_AGE + 2] = &widths(HALF_WIDTH);
const WIDTH_CENTRE: &[i32; MAX_AGE + 2] = &widths(HALF_WIDTH_CENTRE);

/// Scratchpad while trails draw (after the ship pass, outside every
/// pass's stack): per point its GTE input (packed x, y and z, from the
/// pod now), age, then packed screen position, depth, sideways offset and
/// colour. Projection works in threes, so the inputs have two spare.
const PAD: usize = psx_rt::scratchpad::BASE;
const PAD_VXY: *mut u32 = PAD as *mut u32;
const PAD_VZ: *mut u32 = (PAD + 4 * (POINTS + 2)) as *mut u32;
const PAD_AGE: *mut u32 = (PAD + 8 * (POINTS + 2)) as *mut u32;
const PAD_XY: *mut u32 = (PAD + 12 * (POINTS + 2)) as *mut u32;
const PAD_Z: *mut u32 = (PAD + 16 * (POINTS + 2)) as *mut u32;
const PAD_OFF: *mut u32 = (PAD + 20 * (POINTS + 2)) as *mut u32;
const PAD_RGB: *mut u32 = (PAD + 24 * (POINTS + 2)) as *mut u32;

/// The stack of a trail's drawing, after those words.
type TrailStack = psx_rt::scratchpad::ScratchpadStack<{ 28 * (POINTS + 2) }, 1024>;

#[inline(always)]
fn get(base: *mut u32, k: usize) -> u32 {
    // SAFETY: k < POINTS + 2, inside the trail's scratchpad words.
    unsafe { ptr::read_volatile(base.add(k)) }
}

#[inline(always)]
fn put(base: *mut u32, k: usize, v: u32) {
    // SAFETY: as for get.
    unsafe { ptr::write_volatile(base.add(k), v) }
}

/// Inside this guard band a span's packet stays within the GPU's limits
/// (1,023 by 511 pixels) and its coordinates within 11 bits, offsets
/// included; a trail ends at its first point outside (far off screen).
#[inline(always)]
fn guarded(xy: u32) -> bool {
    let (x, y) = (xy as i16 as i32, (xy >> 16) as i16 as i32);
    (-300..620).contains(&x) && (-100..340).contains(&y)
}

/// Draws ship `i`'s trails and flares behind its drawn `pose`.
#[inline(never)]
pub fn draw(frame: &mut Frame, view: &View, race: &Race, i: usize, pose: &Instance) {
    // SAFETY: trails draw outside every pass's stack, and the stack starts
    // past the words above; the guard bounds its depth on every image.
    unsafe { TrailStack::run(|| draw_in::<false>(frame, view, race, i, pose)) }
}

/// [`draw`] into a split view: its own copy, built for size.
#[inline(never)]
#[optimize(size)]
pub fn draw_split(frame: &mut Frame, view: &View, race: &Race, i: usize, pose: &Instance) {
    draw_in::<true>(frame, view, race, i, pose)
}

#[inline(always)]
fn draw_in<const SPLIT: bool>(frame: &mut Frame, view: &View, race: &Race, i: usize, pose: &Instance) {
    let s = &race.ships[i];
    // Trails come up over the second after the first one and a half of
    // the race, past its busiest frames (every ship accelerating in view).
    let ramp = (race.race_time - START_DELAY).clamp(0, START_RAMP);
    let strength = ((s.speed.max(0) >> FULL_SPEED_SHIFT).min(4096) * ramp) / START_RAMP;
    if strength < 128 {
        return;
    }
    let t = &trails()[i];
    // Every ribbon of the ship is projected from its pods' centre.
    let centre = place(pose.pos, pose.right, pose.down, pose.fwd, t.engines[t.count as usize]);
    let d = [centre[0] - view.pos[0], centre[1] - view.pos[1], centre[2] - view.pos[2]];
    let Some(tr) = render::visible_rel(view, d, REACH, false, if SPLIT { render::port_frustum() } else { None }) else { return };
    scene::load_translation(tr);
    if t.count > 1 && tr.z < POD_Z {
        for e in 0..t.count as usize {
            let now = place(pose.pos, pose.right, pose.down, pose.fwd, t.engines[e]);
            if SPLIT { ribbon_split(frame, view, t, e, centre, now, strength, WIDTH_POD, 1) } else { ribbon(frame, view, t, e, centre, now, strength, WIDTH_POD, 1) }
        }
    } else {
        let stride = if tr.z < FAR_Z { 1 } else { 2 };
        // Brighter with depth (Q12), so a distant trail still reads.
        let boost = 4096 + ((tr.z - POD_Z).max(0) * 4096 / BOOST_Z).min(4096);
        if SPLIT { ribbon_split(frame, view, t, t.count as usize, centre, centre, strength * boost >> 12, WIDTH_CENTRE, stride) } else { ribbon(frame, view, t, t.count as usize, centre, centre, strength * boost >> 12, WIDTH_CENTRE, stride) }
    }
}

/// One ribbon of slot `slot`'s samples (every `stride`th), from `now`, in
/// the GTE's translation to `origin`, `width` wide by age.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn ribbon(frame: &mut Frame, view: &View, t: &Trail, slot: usize, origin: V3, now: V3, strength: i32, width: &[i32; MAX_AGE + 2], stride: usize) {
    ribbon_in::<false>(frame, view, t, slot, origin, now, strength, width, stride)
}

/// [`ribbon`] for a split view: one out-of-line copy for both call sites,
/// built for size.
#[inline(never)]
#[optimize(size)]
#[allow(clippy::too_many_arguments)]
fn ribbon_split(frame: &mut Frame, view: &View, t: &Trail, slot: usize, origin: V3, now: V3, strength: i32, width: &[i32; MAX_AGE + 2], stride: usize) {
    ribbon_in::<true>(frame, view, t, slot, origin, now, strength, width, stride)
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn ribbon_in<const SPLIT: bool>(frame: &mut Frame, view: &View, t: &Trail, slot: usize, origin: V3, now: V3, strength: i32, width: &[i32; MAX_AGE + 2], stride: usize) {
    let (port_w, port_h, proj) = if SPLIT { render::port_dims() } else { (render::SCREEN_W as i32, render::SCREEN_H as i32, render::port_dims().2) };
    // The GTE inputs from the origin: the pod now, then the samples newest
    // first (update keeps them within 16 bits of the ship).
    let local = |p: V3| ((p[0] - origin[0]) as u16 as u32) | ((p[1] - origin[1]) as u32) << 16;
    put(PAD_VXY, 0, local(now));
    put(PAD_VZ, 0, (now[2] - origin[2]) as u16 as u32);
    put(PAD_AGE, 0, 0);
    let ring = &t.at[slot];
    let mut n = 1;
    // Every stride-th sample back, ending on the oldest.
    let mut back = (t.len as usize).saturating_sub(1) % stride;
    while back < t.len as usize {
        let k = (t.head as usize + SAMPLES - back) % SAMPLES;
        let p = ring[k];
        put(PAD_VXY, n, local(p));
        put(PAD_VZ, n, (p[2] - origin[2]) as u16 as u32);
        // The sample was the ship's position at the start of its step.
        put(PAD_AGE, n, t.steps.wrapping_sub(t.born[k]) as u32 + 1);
        n += 1;
        back += stride;
    }
    // Spare inputs repeat the last point.
    let (lxy, lz) = (get(PAD_VXY, n - 1), get(PAD_VZ, n - 1));
    put(PAD_VXY, n, lxy);
    put(PAD_VZ, n, lz);
    put(PAD_VXY, n + 1, lxy);
    put(PAD_VZ, n + 1, lz);
    let mut k = 0;
    while k < n {
        write_data!(0, get(PAD_VXY, k));
        write_data!(1, get(PAD_VZ, k));
        write_data!(2, get(PAD_VXY, k + 1));
        write_data!(3, get(PAD_VZ, k + 1));
        write_data!(4, get(PAD_VXY, k + 2));
        write_data!(5, get(PAD_VZ, k + 2));
        // SAFETY: three vertices loaded; the view's rotation, this
        // translation and the projection are set.
        unsafe { ops::project_triple() };
        put(PAD_XY, k, read_data!(12));
        put(PAD_XY, k + 1, read_data!(13));
        put(PAD_XY, k + 2, read_data!(14));
        put(PAD_Z, k, read_data!(17));
        put(PAD_Z, k + 1, read_data!(18));
        put(PAD_Z, k + 2, read_data!(19));
        k += 3;
    }
    // Keep points up to the first behind the near plane or outside the
    // guard band; one behind the plane cuts its span there instead.
    let near = render::Z_NEAR as u32;
    if get(PAD_Z, 0) < near || !guarded(get(PAD_XY, 0)) {
        return;
    }
    let mut m = 1;
    while m < n && get(PAD_Z, m) >= near && guarded(get(PAD_XY, m)) {
        m += 1;
    }
    let mut last_fade = FADE[get(PAD_AGE, m - 1) as usize];
    if m < n && get(PAD_Z, m) < near {
        if let Some(fade) = cut(view, origin, m) {
            last_fade = fade;
            m += 1;
        }
    }
    if SPLIT { flare_in::<true>(frame, get(PAD_XY, 0), get(PAD_Z, 0) as i32, strength) } else { flare(frame, get(PAD_XY, 0), get(PAD_Z, 0) as i32, strength) }
    if m < 2 {
        return;
    }
    // Each point's colour, and its sideways offset: across the projected
    // path there, the ribbon's half width at that depth.
    let mut off = 0u32;
    for k in 0..m {
        let age = get(PAD_AGE, k) as usize;
        let fade = if k + 1 == m { last_fade } else { FADE[age] };
        put(PAD_RGB, k, rgb(BLUE, strength * fade >> 12));
        let (a, b) = (get(PAD_XY, k.saturating_sub(1)), get(PAD_XY, (k + 1).min(m - 1)));
        let dx = (b as i16 as i32) - (a as i16 as i32);
        let dy = ((b >> 16) as i16 as i32) - ((a >> 16) as i16 as i32);
        let (ax, ay) = (dx.abs(), dy.abs());
        // |(dx, dy)| within 4%, without a square root.
        let len = if ax > ay { ax + (ay * 3 >> 3) } else { ay + (ax * 3 >> 3) };
        if len > 0 {
            // A split view projects at its own distance (widths are at
            // the whole screen's).
            let mut num = width[age];
            if proj != render::PROJECTION_H as i32 {
                num = num / render::PROJECTION_H as i32 * proj;
            }
            // Never under MIN_HALF_PX across, however far.
            let g = (num / (get(PAD_Z, k) as i32 * len)).max((MIN_HALF_PX << 12) / len);
            let ox = (-dy * g >> 12).clamp(-MAX_HALF_PX, MAX_HALF_PX);
            let oy = (dx * g >> 12).clamp(-MAX_HALF_PX, MAX_HALF_PX);
            off = (ox as u16 as u32) | (oy as u32) << 16;
        }
        put(PAD_OFF, k, off);
    }
    // Two quads a span (edge to middle, middle to edge), additive.
    let (w, h) = (port_w + MAX_HALF_PX, port_h + MAX_HALF_PX);
    let (mut xy0, mut z0, mut off0, mut c0) = (get(PAD_XY, 0), get(PAD_Z, 0), get(PAD_OFF, 0), get(PAD_RGB, 0));
    for k in 1..m {
        let (xy1, z1, off1, c1) = (get(PAD_XY, k), get(PAD_Z, k), get(PAD_OFF, k), get(PAD_RGB, k));
        let (x0, y0, x1, y1) = (xy0 as i16 as i32, (xy0 >> 16) as i16 as i32, xy1 as i16 as i32, (xy1 >> 16) as i16 as i32);
        let off_screen = x0.max(x1) < -MAX_HALF_PX || x0.min(x1) > w || y0.max(y1) < -MAX_HALF_PX || y0.min(y1) > h;
        if !off_screen {
            let z = render::ot_slot((z0 + z1) as u32 >> 1);
            {
                let words = [
                    ADDITIVE,
                    QUAD,
                    add_xy(xy0, off0),
                    c0,
                    xy0,
                    0,
                    add_xy(xy1, off1),
                    c1,
                    xy1,
                    QUAD | c0,
                    xy0,
                    0,
                    sub_xy(xy0, off0),
                    c1,
                    xy1,
                    0,
                    sub_xy(xy1, off1),
                ];
                put_two_quads(frame, z, &words);
            }
        }
        (xy0, z0, off0, c0) = (xy1, z1, off1, c1);
    }
}

/// A trail whose point `m` is behind the near plane ends on the plane:
/// its span from point `m - 1` is cut where it crosses (8 half units in
/// front), and the cut point stored as point `m`. Returns its fade.
/// Points are stored relative to `origin`.
#[cold]
#[inline(never)]
fn cut(view: &View, origin: V3, m: usize) -> Option<i32> {
    let near = render::Z_NEAR as i32;
    let unpack = |j: usize| {
        let (xy, z) = (get(PAD_VXY, j), get(PAD_VZ, j));
        [xy as i16 as i32, (xy >> 16) as i16 as i32, z as i16 as i32]
    };
    let (a, b) = (unpack(m - 1), unpack(m));
    // Depths in full world units (sz is half units).
    let za = 2 * get(PAD_Z, m - 1) as i32;
    let f = view.rot.m[2];
    let zb = (f[0] as i32 * (origin[0] + b[0] - view.pos[0]) + f[1] as i32 * (origin[1] + b[1] - view.pos[1])
        + f[2] as i32 * (origin[2] + b[2] - view.pos[2]))
        >> 12;
    let goal = 2 * near + 16;
    if za <= goal || za <= zb {
        return None;
    }
    let q = ((za - goal) << 12) / (za - zb);
    let p = [0, 1, 2].map(|c| a[c] + ((b[c] - a[c]) * q >> 12));
    write_data!(0, (p[0] as u16 as u32) | (p[1] as u32) << 16);
    write_data!(1, p[2] as u16 as u32);
    // SAFETY: one vertex loaded; rotation, translation and projection set.
    unsafe { ops::project_single() };
    let (xy, z) = (read_data!(14), read_data!(19));
    if (z as i32) < near || !guarded(xy) {
        return None;
    }
    let (fa, fb) = (FADE[get(PAD_AGE, m - 1) as usize], FADE[get(PAD_AGE, m) as usize]);
    put(PAD_XY, m, xy);
    put(PAD_Z, m, z);
    put(PAD_AGE, m, get(PAD_AGE, m - 1));
    Some(fa + ((fb - fa) * q >> 12))
}

/// The draw mode and two quads, as two nodes of the frame's list. A node
/// longer than the GPU's 16-word FIFO can lose words on a console (the
/// walk does not wait for room inside a node), so one 17-word node is out.
/// The second quad is linked first so it draws second, after the first
/// node's draw mode.
#[inline(always)]
fn put_two_quads(frame: &mut Frame, z: usize, words: &[u32; 17]) {
    if let Some(o) = frame.packet_at(z, 8) {
        for (j, &word) in words[9..].iter().enumerate() {
            // SAFETY: packet_at reserved 8 words at o.
            unsafe { ptr::write(o.add(j), word) };
        }
    }
    if let Some(o) = frame.packet_at(z, 9) {
        for (j, &word) in words[..9].iter().enumerate() {
            // SAFETY: packet_at reserved 9 words at o.
            unsafe { ptr::write(o.add(j), word) };
        }
    }
}

fn xy(x: i32, y: i32) -> u32 {
    (x as u16 as u32) | (y as u32) << 16
}

/// The nozzle's star at packed screen position `at`: a long horizontal and
/// a shorter vertical spike, each a quad bright along its middle and dark
/// at its tips.
#[inline(never)]
fn flare(frame: &mut Frame, at: u32, z: i32, strength: i32) {
    flare_in::<false>(frame, at, z, strength)
}

#[inline(always)]
fn flare_in<const SPLIT: bool>(frame: &mut Frame, at: u32, z: i32, strength: i32) {
    let (x, y) = (at as i16 as i32, (at >> 16) as i16 as i32);
    let (w, h, proj) = if SPLIT { render::port_dims() } else { (render::SCREEN_W as i32, render::SCREEN_H as i32, render::port_dims().2) };
    let size = (FLARE_SIZE * proj / 2 * (strength >> 4) / z) >> 8;
    if size < 2 || x + 2 * size < 0 || x - 2 * size > w || y + size < 0 || y - size > h {
        return;
    }
    let long = (2 * size).min(MAX_HALF_PX * 2);
    let short = size.min(MAX_HALF_PX);
    let thin = (size >> 3).max(1);
    let c = rgb(FLARE, strength);
    // Two coarse slots (32 half units) nearer, as before.
    let slot = render::ot_slot((z - 32).max(0) as u32);
    {
        let words = [
            ADDITIVE,
            QUAD,
            xy(x - long, y),
            c,
            xy(x, y - thin),
            c,
            xy(x, y + thin),
            0,
            xy(x + long, y),
            QUAD,
            xy(x, y - short),
            c,
            xy(x - thin, y),
            c,
            xy(x + thin, y),
            0,
            xy(x, y + short),
        ];
        put_two_quads(frame, slot, &words);
    }
}
