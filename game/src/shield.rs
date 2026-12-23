//! The weapon shield: its pose, and its two looks, picked in ENHANCEMENTS
//! (SHIELD).
//!
//! - ENERGY (the default, Manny's pick): the original's bubble redrawn as
//!   one clean shell of light. Only its facets that face the camera (one
//!   layer, where the original shows its far side through its near side),
//!   brighter where the shell turns away from the camera (a rim, from
//!   per-vertex colour), with a soft band of light that sweeps from nose
//!   to tail, a slow breathing, and a ring that spreads from where a
//!   weapon hits it.
//! - ORIGINAL: the port of the original's shimmering bubble.
//!
//! Both go through `render::draw_shell`, which colours each corner as it
//! writes the packet.

use core::ptr::addr_of_mut;

use wo_format::{head, model, Common, Vertex};

use crate::fx::{self, V3};
use crate::race::Race;
use crate::render::{self, Frame, Instance, View};
use crate::ship::{flags, SHIPS};

pub const ORIGINAL: u8 = 0;
pub const ENERGY: u8 = 1;
pub const NAMES: [&[u8]; 2] = [b"ORIGINAL", b"ENERGY"];

/// The look a fresh game (or a save from before the option) starts with:
/// ENERGY, unless a test build was made with WO_SHIELD_LOOK=N.
pub const DEFAULT: u8 = match option_env!("WO_SHIELD_LOOK") {
    Some(k) if k.len() == 1 && k.as_bytes()[0] >= b'0' && k.as_bytes()[0] <= b'1' => k.as_bytes()[0] - b'0',
    _ => ENERGY,
};

/// Test builds made with WO_TEST_SHIELD set keep a shield on the player
/// from the go and fake a hit on any shield every second and a half (cost
/// surveys and frames of the hit ring); never in a shipping build.
pub const TEST: bool = option_env!("WO_TEST_SHIELD").is_some();

/// The bubble's polygons and vertices at most (the disc's model has 64
/// and 58; a model that does not fit draws no shield).
const MAX_PRIMS: usize = 64;
const MAX_VERTS: usize = 64;
/// How long a hit's ring takes to cross the shell, 60 Hz frames.
const HIT_FRAMES: u32 = 36;

/// `owner`'s shield pose this frame: the ship's as it is drawn (between
/// its last two 30 Hz steps), lifted to the cockpit in the cockpit view.
/// The original placed it at the step's own position, which at 60 frames
/// a second runs half a step ahead of the drawn ship every other frame.
pub fn pose(race: &Race, owner: usize, phase: i32) -> Instance {
    let mut pose = race.ship_pose(owner, phase);
    if race.ships[owner].flags & flags::VIEW_INTERNAL != 0 {
        pose.pos = fx::sub(pose.pos, fx::along(pose.down, 128));
    }
    pose
}

/// The bubble, prepared once: each vertex's outward direction and place
/// along the length, each facet's centre and outward direction, and the
/// ENERGY shading's two curves as tables.
struct Bubble {
    ready: bool,
    radius: u32,
    normals: [[i16; 3]; MAX_VERTS],
    /// Position along the length, Q12 of half the length.
    along: [i16; MAX_VERTS],
    centres: [[i16; 3]; MAX_PRIMS],
    facing: [[i16; 3]; MAX_PRIMS],
}

static mut BUBBLE: Bubble = Bubble {
    ready: false,
    radius: 0,
    normals: [[0; 3]; MAX_VERTS],
    along: [0; MAX_VERTS],
    centres: [[0; 3]; MAX_PRIMS],
    facing: [[0; 3]; MAX_PRIMS],
};
static mut SHADE: [u32; MAX_VERTS] = [0; MAX_VERTS];
/// The last weapon hit on each ship's shield: when, and where.
static mut HITS: [Option<(u32, V3)>; SHIPS] = [None; SHIPS];
/// The time of the last shield drawn, 60 Hz frames.
static mut NOW: u32 = 0;

/// A weapon hit `ship`'s shield at `pos` (world units).
pub fn hit(ship: usize, pos: V3) {
    // SAFETY: single-threaded.
    unsafe { (*addr_of_mut!(HITS))[ship] = Some((*addr_of_mut!(NOW), pos)) };
}

/// Forgets the last race's hits.
pub fn reset() {
    // SAFETY: single-threaded.
    unsafe { *addr_of_mut!(HITS) = [None; SHIPS] };
}

fn v3(v: &Vertex) -> V3 {
    [v.x as i32, v.y as i32, v.z as i32]
}

impl Bubble {
    #[inline(never)]
    #[optimize(size)]
    fn build(&mut self, verts: &[Vertex], heads: &[u32]) {
        let n = verts.len().min(MAX_VERTS);
        let mut c = [0i32; 3];
        for v in &verts[..n] {
            c = fx::add(c, v3(v));
        }
        let c = c.map(|k| k / n.max(1) as i32);
        let (mut lo, mut hi) = (i32::MAX, i32::MIN);
        let mut radius = 1;
        for (i, v) in verts[..n].iter().enumerate() {
            let p = v3(v);
            let d = fx::sub(p, c);
            self.normals[i] = (if d == [0; 3] { [0, -4096, 0] } else { fx::normalize(d) }).map(|k| k as i16);
            radius = radius.max(fx::len(p));
            lo = lo.min(p[2]);
            hi = hi.max(p[2]);
        }
        let span = (hi - lo).max(1);
        for (i, v) in verts[..n].iter().enumerate() {
            self.along[i] = (((v.z as i32 - (lo + hi) / 2) << 13) / span) as i16;
        }
        for (p, &h) in heads.iter().take(MAX_PRIMS).enumerate() {
            let corners = if h & head::QUAD != 0 { 4 } else { 3 };
            let mut centre = [0i32; 3];
            for k in 0..corners {
                centre = fx::add(centre, v3(&verts[head::corner(h, k) as usize]));
            }
            let centre = centre.map(|k| k / corners as i32);
            let out = fx::sub(centre, c);
            let out = if out == [0; 3] { [0, -4096, 0] } else { fx::normalize(out) };
            self.centres[p] = centre.map(|k| k as i16);
            self.facing[p] = out.map(|k| k as i16);
        }
        self.radius = radius as u32;
        self.ready = true;
    }
}

/// The rim's brightness by how squarely a vertex faces the camera (|cos|,
/// Q12): (1 - |cos|)^4.
#[inline]
fn rim(facing: i32) -> i32 {
    let r = 4096 - (facing & !15).min(4096);
    let r2 = r * r >> 12;
    (r2 * r2 >> 12) * 140 >> 12
}

/// The band's brightness by its phase (1/256ths of a turn): the positive
/// half of a sine, to the fourth power.
#[inline]
fn band(phase: usize) -> i32 {
    let s = fx::sin(phase as i32 * (fx::TURN / 256)).max(0);
    let s2 = s * s >> 12;
    (s2 * s2 >> 12) * 50 >> 12
}

/// A GP0 colour word from 8-bit channels, clamped.
fn rgb(r: i32, g: i32, b: i32) -> u32 {
    r.clamp(0, 255) as u32 | (g.clamp(0, 255) as u32) << 8 | (b.clamp(0, 255) as u32) << 16
}

/// `v`'s components along `inst`'s axes, in `v`'s units.
fn to_model(inst: &Instance, v: V3) -> V3 {
    [fx::dot_unit(v, inst.right), fx::dot_unit(v, inst.down), fx::dot_unit(v, inst.fwd)]
}

/// Draws `owner`'s shield in `look` at `inst` (its [`pose`]): `timer` is
/// the shield's time left (the original's shimmer follows it), `now` the
/// race time in 60 Hz frames. ORIGINAL makes the very packets the generic
/// path made from the recoloured templates.
/// The original's shimmer, as the generic model path draws it: each
/// corner's brightness follows a sine of the time left times its vertex
/// number (sin(timer / 600 * v) in radians, as Q20 turns), written into
/// the model's templates.
#[inline(never)]
fn original(frame: &mut Frame, view: &View, common: &Common, inst: &Instance, timer: i32) {
    let parts = common.parts(model::SHIELD);
    let step = timer * (fx::TURN / 3770);
    let mut shade = [0u32; wo_format::MAX_POINTS];
    for (v, c) in shade.iter_mut().enumerate().take(parts[0].vertex_count as usize) {
        let s = ((fx::sin((step * v as i32) & (fx::TURN - 1)) * 127 >> 12) + 128).clamp(0, 255) as u32;
        *c = s | s << 8 | 255 << 16;
    }
    let heads = common.bank.heads_of(&parts[0]);
    render::recolor(&common.bank, &parts[0], usize::MAX, |prim, corner| {
        shade.get(head::corner(heads[prim], corner as u32) as usize).copied()
    });
    render::draw_model(frame, view, &common.bank, parts, inst, &[], None);
}

/// Both players' views of a split screen draw it too, with the whole
/// screen's culling tests (a superset of a half's), so the split screen
/// shares this code instead of carrying a copy.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub fn draw(frame: &mut Frame, view: &View, common: &Common, look: u8, inst: &Instance, owner: usize, timer: i32, now: u32) {
    let bank = &common.bank;
    let parts = common.parts(model::SHIELD);
    let part = &parts[0];
    let verts = bank.vertices_of(part);
    let count = verts.len();
    if look == ORIGINAL || parts.len() != 1 || count > MAX_VERTS || bank.heads_of(part).len() > MAX_PRIMS {
        original(frame, view, common, inst, timer);
        return;
    }
    // SAFETY: single-threaded; these statics are only used while drawing.
    let (bubble, shade, hits) = unsafe {
        *addr_of_mut!(NOW) = now;
        (&mut *addr_of_mut!(BUBBLE), &mut *addr_of_mut!(SHADE), &mut *addr_of_mut!(HITS))
    };
    let radius = parts.iter().map(|p| p.radius as u32).max().unwrap_or(0);
    let src_heads = bank.heads_of(part);
    if !bubble.ready {
        bubble.build(verts, src_heads);
    }
    if TEST && now % 90 == 0 {
        // A hit from a direction that turns 135 degrees each time.
        let a = (now / 90) as i32 * (fx::TURN * 3 / 8);
        let dir = fx::add(fx::scale(inst.right, fx::cos(a), 12), fx::scale(inst.fwd, fx::sin(a), 12));
        hits[owner] = Some((now, fx::add(inst.pos, fx::scale(dir, 512, 12))));
    }

    // The camera in model space, the direction it looks at the shield
    // from, and the hit's direction.
    let camera = to_model(inst, fx::sub(view.pos, inst.pos));
    let eye = fx::normalize(camera.map(|k| -k));
    let ring = hits[owner].and_then(|(at, pos)| {
        let age = now.wrapping_sub(at);
        (age < HIT_FRAMES).then(|| (age as i32, fx::normalize(to_model(inst, fx::sub(pos, inst.pos)))))
    });
    // One layer: only the facets whose outside faces the camera.
    let mut visible = [0u32; 4];
    for p in 0..src_heads.len().min(MAX_PRIMS) {
        let c = bubble.centres[p].map(|k| k as i32);
        let f = bubble.facing[p].map(|k| k as i32);
        let to = fx::sub(c, camera);
        if f[0] * to[0] + f[1] * to[1] + f[2] * to[2] < 0 {
            visible[p >> 5] |= 1 << (p & 31);
        }
    }
    // One band from tail to nose and round again every 1.6 seconds (its
    // phase in 1/256ths of a turn); the whole shell breathes a little
    // slower. The white texture adds twice the colour: a faint body, a
    // bright rim, the band.
    let wave = ((now % 96) * 8 / 3) as i32;
    let breath = 3584 + (fx::sin((now as i32).wrapping_mul(fx::TURN / 150) & (fx::TURN - 1)) >> 3);
    for i in 0..count {
        let n = bubble.normals[i].map(|k| k as i32);
        let facing = ((n[0] * eye[0] + n[1] * eye[1] + n[2] * eye[2]) >> 12).abs().min(4096);
        let phase = ((bubble.along[i] as i32 >> 5).wrapping_sub(wave) & 255) as usize;
        let k = (14 + rim(facing) + band(phase)) * breath >> 12;
        let flash = match ring {
            Some((age, dir)) => {
                // A ring at the angle the hit has spread to, fading.
                let along = (n[0] * dir[0] + n[1] * dir[1] + n[2] * dir[2]) >> 12;
                let front = 4096 - age * 8192 / HIT_FRAMES as i32;
                let d = (along - front).abs();
                if d < 1100 { (1100 - d) * (HIT_FRAMES as i32 - age) * 120 / (1100 * HIT_FRAMES as i32) } else { 0 }
            }
            None => 0,
        };
        shade[i] = rgb((k * 3 >> 3) + flash / 2, (k * 3 >> 2) + flash * 3 / 4, k + flash);
    }
    // The original's own white texture, added in full (semi-transparency
    // mode 1 in the page word's ABR bits).
    let shell = render::Shell { part, verts: &verts[..count], colors: &shade[..], visible };
    render::draw_shell(frame, view, bank, inst, radius, &shell);
}
