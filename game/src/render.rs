//! Frame building: every command for a frame, the draw environment and
//! the clear included, goes into one ordering table, so a frame is a
//! single DMA walk and the CPU builds the next one while the GPU draws.
//!
//! The track is drawn the way the original draws it: each face is a flat
//! textured quad, split into 2x2 or 4x4 cells as it gets closer. The
//! split keeps affine texture warp and near-plane loss small, and each
//! level samples its own 32x32 textures, which is what the library's
//! near/med/far tiles are for.
//!
//! Scenery uses a one-word header and a compact colour/UV template per
//! polygon. Per-frame retained packets keep invariant words; survivors only
//! update XY and links. Every cooked object has a retained packet range.
//!
//! The R3000 has no data cache and a main-RAM load stalls for about six
//! cycles, so the projected screen positions every primitive reads live
//! in the 1 KiB scratchpad, and the tests that reject most primitives run
//! before anything else is loaded.

use core::ptr;

use psx_gte::math::{Mat3I16, Vec3I16, Vec3I32};
use psx_gte::scene;
use psx_math::attributed_clip;
use crate::order::Order;
use psx_hw::gpu::{gp0, packet};
#[cfg(target_arch = "mips")]
use psx_hw::gte::{command, mvmva, Matrix, Translation, Vector, SF};

/// The light matrix times V0, no translation, without and with the fraction shift (the two
/// products of `bound_position`).
#[cfg(target_arch = "mips")]
const LIGHT_V0: u32 = mvmva(Matrix::Light, Vector::V0, Translation::None);
#[cfg(target_arch = "mips")]
const LIGHT_V0_SHIFTED: u32 = LIGHT_V0 | SF;
use psx_rt::scratchpad::{assert_disjoint, Region, ScratchpadStack};
use wo_format::{face_flags, head, Bank, Face, Object, Section, Slot, Sprite, Track, Vertex, MAX_POINTS, MAX_SECTION_POINTS};
use crate::sizes::{
    RETAINED_OBJECTS_MAX, RETAINED_WORDS_MAX, SHIP_LOD_HEADS_MAX, SHIP_LOD_POOL_WORDS, SHIP_LOD_VERTS_MAX, SHIP_POOL_WORDS,
    SHIP_VERTS_MAX, STAGING_BYTES_MAX, TEMPLATE_BYTES_MAX,
};

pub use crate::geometry::{SCREEN_W, SCREEN_H};
use crate::geometry::{ball_in_view, edge_point, head_in_guard, offscreen_in, offscreen_padded};
/// Projection plane distance: 90 degrees across 320 pixels, the
/// original's field of view.
pub const PROJECTION_H: u16 = 160;

/// The screen a view is drawn into: the whole screen, or one half of a
/// split screen (split.rs). Screen positions are relative to its top left
/// corner (the GTE's screen offset is its centre, the GPU's draw offset
/// its corner), so the culling below tests against its own size.
#[derive(Copy, Clone)]
pub struct Port {
    /// The primitive screen tests' bound ([`crate::geometry::bounds`]).
    pub bound: u32,
    pub w: i16,
    pub h: i16,
    /// The projection plane distance.
    pub proj: u16,
    /// A split view's frustum: the half-width and half-height over the
    /// projection distance, Q8, rounded up. The full screen tests its
    /// constant frustum (1 and 3/4) instead.
    pub split: Option<[i32; 2]>,
    /// A split view's tight mesh margins for the current camera
    /// ([`Port::fit`]): per unit of radius, Q12, how far a sphere's centre
    /// can lie outside the side and the top/bottom planes and still touch
    /// the view. Zero until fitted (then meshes take twice the radius).
    pub margin: [i32; 2],
}

impl Port {
    pub const FULL: Port = Port { bound: crate::geometry::bounds(SCREEN_W as u32, SCREEN_H as u32), w: SCREEN_W, h: SCREEN_H, proj: PROJECTION_H, split: None, margin: [0; 2] };

    /// A split-screen view of `w` x `h` pixels projected at `proj`.
    pub const fn split(w: i16, h: i16, proj: u16) -> Port {
        let p = proj as i32;
        let tan = [(w as i32 / 2 * 256 + p - 1) / p, (h as i32 / 2 * 256 + p - 1) / p];
        Port { bound: crate::geometry::bounds(w as u32, h as u32), w, h, proj, split: Some(tan), margin: [0; 2] }
    }

    /// This split view's margins for the camera `view`: the side planes'
    /// test is `right . d - t fwd . d`, which a sphere of radius r moves by
    /// at most r |right -+ t fwd|, rows as stored (not quite unit), so the
    /// tight test needs no orthonormality assumption.
    pub fn fit(mut self, view: &View) -> Port {
        let Some([tx, ty]) = self.split else { return self };
        let [right, down, fwd] = view.rot.m;
        let reach = |row: [i16; 3], t: i32| {
            let edge = |sign: i32| crate::fx::len([0, 1, 2].map(|k| row[k] as i32 + sign * (fwd[k] as i32 * t >> 8)));
            // One unit more per component for the >> 8 above.
            edge(1).max(edge(-1)) + 8
        };
        self.margin = [reach(right, tx), reach(down, ty)];
        self
    }
}

impl Port {
    /// What the culling tests take: a split view's frustum and margins.
    #[inline(always)]
    fn frustum(&self) -> Option<([i32; 2], [i32; 2])> {
        self.split.map(|t| (t, self.margin))
    }
}

static mut PORT: Port = Port::FULL;

/// Keep full-screen bounds and culling specialized even with a custom lens.
#[inline(always)]
fn full_view() -> Port {
    Port { proj: port().proj, ..Port::FULL }
}

/// The screen and lens the following draws use.
pub fn set_port(port: Port) {
    // SAFETY: single-threaded; read only by the draws.
    unsafe { PORT = port };
}

/// Fits the current split view's margins to `view` ([`Port::fit`]).
pub fn fit_port(view: &View) {
    set_port(port().fit(view));
}

/// The current view's frustum for [`visible_rel`] callers elsewhere
/// (trails): a split view's, or None for the whole screen.
pub(crate) fn port_frustum() -> Option<([i32; 2], [i32; 2])> {
    port().frustum()
}

/// The current view's width, height and projection plane distance
/// for trails and flares.
pub(crate) fn port_dims() -> (i32, i32, i32) {
    let p = port();
    (p.w as i32, p.h as i32, p.proj as i32)
}

#[inline(always)]
fn port() -> Port {
    // SAFETY: as for set_port.
    unsafe { *ptr::addr_of!(PORT) }
}

/// The current port's screen bound, read from memory where it is used:
/// held in a register across the track pass's face loop it would cost
/// that pass's scratchpad stack a saved register.
#[inline(always)]
fn port_bound() -> u32 {
    // SAFETY: as for set_port.
    unsafe { ptr::addr_of!(PORT.bound).read_volatile() }
}

pub const OT_LEN: usize = 2048;
/// OT slots below this are reserved for the HUD: slot 1 its draw mode,
/// slot 0 its glyphs (packets in one slot draw in reverse insert order).
pub(crate) const OT_FIRST_WORLD: usize = 2;

/// The ordering-table slot for a primitive at average depth `avg` (half
/// world units).
///
/// Nearer than [`OT_FINE_Z`] a slot is 2 half units deep (4 world units,
/// the original's AverageZ/4 resolution), beyond it 16. With 16 everywhere,
/// two faces of the player's ship a few units apart in depth shared a slot
/// in some frames and not in others, and a shared slot draws in insertion
/// order: the nearer face flickered behind the farther one (z-fighting on
/// the ship's side). The far part keeps its 16-unit steps, shifted by a
/// constant, so far order is unchanged. Zero to Z_FAR fits in 1948 slots.
const OT_FINE_Z: u32 = 1024;
const _: () = assert!(((Z_FAR as u32 >> 4) + (OT_FINE_Z >> 1) - (OT_FINE_Z >> 4)) as usize <= OT_LEN - 2);

#[inline(always)]
pub(crate) fn ot_slot(avg: u32) -> usize {
    // avg >> 1 below OT_FINE_Z, then (OT_FINE_Z >> 1) + (avg - OT_FINE_Z) >> 4;
    // the two meet at OT_FINE_Z, so the smaller one is the slot.
    let fine = avg >> 1;
    let coarse = (avg >> 4) + (OT_FINE_Z >> 1) - (OT_FINE_Z >> 4);
    (if fine < coarse { fine } else { coarse } as usize).clamp(OT_FIRST_WORLD, OT_LEN - 2)
}

/// [`ot_slot`] for a primitive whose corners are all at or beyond Z_NEAR
/// (every polygon that passed the depth test): the same slot, but the fine
/// part (at least Z_NEAR / 2) needs no lower bound and stays under
/// OT_FINE_Z / 2, so only the coarse part is bounded.
#[inline(always)]
fn ot_slot_tested(avg: u32) -> usize {
    if avg < OT_FINE_Z {
        (avg >> 1) as usize
    } else {
        (((avg >> 4) + (OT_FINE_Z >> 1) - (OT_FINE_Z >> 4)) as usize).min(OT_LEN - 2)
    }
}
const _: () = assert!(Z_NEAR as usize >> 1 >= OT_FIRST_WORLD);
/// Each frame's dynamic packets: what is built as the frame draws (near
/// faces, effects, the HUD), not the scenery, whose packets are retained.
/// The most a frame has used in the races measured is about 3,100 words
/// (the start with all eight ships close, chase view); 16K words leaves
/// five times that, and a frame that does fill it drops packets and sets
/// `arena_full` rather than overrun.
const ARENA_WORDS: usize = 16 * 1024;
/// Retained scenery/sky packets, one bank per frame, sized for the largest
/// track. Outside a race the same RAM stages chunks (menu images, the
/// sound bank, a track's pixels) on their way to VRAM or SPU RAM.
const RETAINED_STORAGE_WORDS: usize = {
    let banks = 2 * RETAINED_WORDS_MAX;
    let staging = STAGING_BYTES_MAX / 4;
    if banks > staging { banks } else { staging }
};
// A track's templates stage in the second bank while the first is built.
const _: () = assert!(TEMPLATE_BYTES_MAX <= RETAINED_WORDS_MAX * 4);
static mut RETAINED: [u32; RETAINED_STORAGE_WORDS] = [0; RETAINED_STORAGE_WORDS];
static mut RETAINED_OFFSETS: [[u32; RETAINED_OBJECTS_MAX]; 2] = [[0; RETAINED_OBJECTS_MAX]; 2];

/// Racers with a retained ship model per frame.
pub const SHIP_SLOTS: usize = 8;
/// Each frame's retained ship packets, one single-part model per racer, so
/// a ship only rewrites its XY words each frame, like the scenery. A race
/// has all eight ship models, so the pool holds exactly their words.
///
/// They live in the frontend overlay's region (overlay.rs): every race
/// rebuilds them (`prepare_ship`) over the menus' code, whose bytes the
/// menus read back from the disc. The linker script places them
/// (`WO_SHIP_BANKS`, `WO_SHIP_LOD_BANKS`) and sizes the region for both.
extern "C" {
    #[link_name = "WO_SHIP_BANKS"]
    static mut SHIP_BANKS: [[u32; SHIP_POOL_WORDS]; 2];
    #[link_name = "WO_SHIP_LOD_BANKS"]
    static mut SHIP_LOD_BANKS: [[u32; SHIP_LOD_POOL_WORDS]; 2];
}
/// Bytes the ship banks take in the overlay region.
pub const SHIP_BANK_BYTES: usize = 2 * SHIP_POOL_WORDS * 4 + 2 * SHIP_LOD_POOL_WORDS * 4;
/// Where each racer's packets start in the full and reduced pools.
static mut SHIP_AT: [(usize, usize); SHIP_SLOTS] = [(0, 0); SHIP_SLOTS];
/// The pools' words taken by racers placed so far.
static mut SHIP_PLACED: (usize, usize) = (0, 0);

/// Distant ships draw a reduced model (approved by Manny on 2026-10-01 from
/// before/after frames): beyond this half-scale view depth (10,000 world
/// units, where a ship is about 14 pixels across) only the largest
/// polygons that together cover 80% of its surface, in their original
/// order. A ship that far is a speck, and its many small polygons cost as
/// much to test as a near one's.
pub const SHIP_LOD_Z: i32 = 5_000;
/// Each racer's reduced model: its kept headers (shared by both frames)
/// and their retained packets per frame.
static mut SHIP_LOD_HEADS: [[u32; SHIP_LOD_HEADS_MAX]; SHIP_SLOTS] = [[0; SHIP_LOD_HEADS_MAX]; SHIP_SLOTS];
static mut SHIP_LOD_COUNT: [usize; SHIP_SLOTS] = [0; SHIP_SLOTS];
/// The vertices the kept polygons use, compacted (headers renumbered),
/// and each original vertex's new index (0xFF when unused).
static mut SHIP_LOD_VERTS: [[Vertex; SHIP_LOD_VERTS_MAX]; SHIP_SLOTS] = [[Vertex { x: 0, y: 0, z: 0, _pad: 0 }; SHIP_LOD_VERTS_MAX]; SHIP_SLOTS];
static mut SHIP_LOD_NVERTS: [usize; SHIP_SLOTS] = [0; SHIP_SLOTS];
static mut SHIP_LOD_REMAP: [[u8; SHIP_VERTS_MAX]; SHIP_SLOTS] = [[0xFF; SHIP_VERTS_MAX]; SHIP_SLOTS];

/// Places racer `slot`'s ship model in the pools: racers are prepared in
/// slot order from 0 at the start of each race, so each takes the words
/// after the one before.
pub fn place_ship(slot: usize, bank: &Bank, part: &Object) {
    assert!(slot < SHIP_SLOTS);
    let heads = bank.heads_of(part);
    let full: usize = heads.iter().map(|&h| 1 + head::packet_words(h)).sum();
    let mut keep = [false; wo_format::ship_lod::HEADS_MAX];
    wo_format::ship_lod::keep(heads, bank.vertices_of(part), &mut keep);
    let reduced: usize = heads.iter().enumerate().filter(|&(i, _)| keep[i]).map(|(_, &h)| 1 + head::packet_words(h)).sum();
    // SAFETY: serial, while no frame is in flight.
    unsafe {
        let placed = &mut *ptr::addr_of_mut!(SHIP_PLACED);
        if slot == 0 {
            *placed = (0, 0);
        }
        assert!(placed.0 + full <= SHIP_POOL_WORDS && placed.1 + reduced <= SHIP_LOD_POOL_WORDS);
        (*ptr::addr_of_mut!(SHIP_AT))[slot] = *placed;
        *placed = (placed.0 + full, placed.1 + reduced);
    }
}

/// Where racer `slot`'s full and reduced packets start in the pools.
fn ship_at(slot: usize) -> (usize, usize) {
    // SAFETY: written only while no frame is in flight.
    unsafe { (*ptr::addr_of!(SHIP_AT))[slot] }
}

/// The retained storage as a staging buffer for a chunk load.
///
/// # Safety
/// No frame may be in flight, and both frames must be prepared again
/// (`Frame::prepare`) before a track is drawn.
pub unsafe fn staging() -> &'static mut [u32] {
    unsafe { &mut *ptr::addr_of_mut!(RETAINED) }
}

/// Depths are half world units: the rotation loaded into the GTE is the
/// camera's scaled by 1/2, which doubles the depth the 16-bit SZ covers.
pub(crate) const Z_NEAR: u16 = PROJECTION_H / 2 + 16;
#[cfg(not(feature = "benchmark-far-125"))]
const Z_FAR: u16 = 24_000;
#[cfg(feature = "benchmark-far-125")]
const Z_FAR: u16 = 30_000;
const FOG_START: u16 = 14_000;
/// Faces nearer than these split into 4x4 and 2x2 cells.
const Z_SPLIT4: u16 = 1_200;
const Z_SPLIT2: u16 = 3_200;

/// How much nearer than its face's nearest corner a subdivision grid point
/// can project (half units). A grid point is a convex (bilinear) mix of the
/// corners, so its exact depth is no nearer than theirs; the midpoint
/// rounding (two levels of flooring) moves it under 2 units on each axis,
/// which the half-scale rotation (row length at most 1/2) turns into under
/// 2 half units of depth, and the GTE's own rounding adds one more. So a
/// face whose corners are all at least this far beyond Z_NEAR has no grid
/// point nearer than Z_NEAR, and its cells skip that test. The middle
/// level samples the fine grid's even points, and starts at Z_SPLIT4, far
/// past this.
const Z_GRID_SLACK: u16 = 16;
const _: () = assert!(Z_SPLIT4 >= Z_NEAR + Z_GRID_SLACK);

/// World-space cull distance, full units.
const FAR_WORLD: i32 = Z_FAR as i32 * 2;

/// Scratchpad while the track draws: a section's projected points, the
/// subdivision grid, and the pass's stack, so register spills in the
/// subdivision cost one cycle instead of a RAM stall.
/// Projection writes whole triples, so every point store has two spare
/// entries past its last point.
const T_XY: Region = Region::new(0, 4 * (MAX_SECTION_POINTS + 2));
const T_Z: Region = Region::new(T_XY.end(), T_XY.end() + 2 * (MAX_SECTION_POINTS + 2));
/// The grid's screen positions as drawn: outer-edge midpoints moved out
/// a pixel (see `outward`); the tests read T_GRID_XY. A face that reaches
/// the near plane draws unmoved, and `clipped_cell` works here instead.
const T_DRAW_XY: Region = Region::new(T_Z.end(), T_Z.end() + 4 * 25);
const T_GRID_XY: Region = Region::new(T_DRAW_XY.end(), T_DRAW_XY.end() + 4 * 27);
const T_GRID_Z: Region = Region::new(T_GRID_XY.end(), T_GRID_XY.end() + 2 * 27);
const _: () = assert!(core::mem::size_of::<ClipScratch>() <= T_DRAW_XY.len());
// Word stores: a misaligned one is an address error, which psx-rt's
// handler skips without a trace unless it sits in a branch delay slot.
const _: () = assert!(T_XY.addr() % 4 == 0 && T_DRAW_XY.addr() % 4 == 0 && T_GRID_XY.addr() % 4 == 0);
// Starts right after T_GRID_Z (370 bytes; the middle level projects its
// nine points straight from the cached grid, so it needs no staging).
type TrackStack = ScratchpadStack<372, 1024>;
const _: () = assert_disjoint(&[T_XY, T_Z, T_GRID_XY, T_GRID_Z, T_DRAW_XY, TrackStack::REGION]);

/// Scratchpad while scenery and sky draw: an object's projected points
/// and the pass's stack.
const O_XY: Region = Region::new(0, 4 * (MAX_POINTS + 2));
const O_Z: Region = Region::new(O_XY.end(), O_XY.end() + 2 * (MAX_POINTS + 2));
type ObjectStack = ScratchpadStack<672, 1024>;
const _: () = assert_disjoint(&[O_XY, O_Z, ObjectStack::REGION]);

/// Where one pass keeps projected screen positions and depths.
#[derive(Copy, Clone)]
struct Pad {
    xy: usize,
    z: usize,
}

const TRACK_PAD: Pad = Pad { xy: T_XY.addr(), z: T_Z.addr() };
const OBJECT_PAD: Pad = Pad { xy: O_XY.addr(), z: O_Z.addr() };
const GRID_PAD: Pad = Pad { xy: T_GRID_XY.addr(), z: T_GRID_Z.addr() };

impl Pad {
    #[inline(always)]
    fn xy(self, i: u8) -> u32 {
        // SAFETY: the cooker bounds every corner index by the pass's point
        // count, and the pass owns its scratchpad region.
        unsafe { ptr::read_volatile((self.xy as *const u32).add(i as usize)) }
    }

    /// [`Self::xy`] by the corner's byte offset in the xy table
    /// ([`corner_offset`]): one shift and mask from the head, not two.
    #[inline(always)]
    fn xy_at(self, offset: usize) -> u32 {
        // SAFETY: as for xy.
        unsafe { ptr::read_volatile((self.xy + offset) as *const u32) }
    }

    /// [`Self::z`] by the corner's xy byte offset.
    #[inline(always)]
    fn z_at(self, offset: usize) -> u16 {
        // SAFETY: as for xy.
        unsafe { ptr::read_volatile((self.z + (offset >> 1)) as *const u16) }
    }

    #[inline(always)]
    fn z(self, i: u8) -> u16 {
        // SAFETY: as for xy.
        unsafe { ptr::read_volatile((self.z as *const u16).add(i as usize)) }
    }

    /// Projects one vertex into entry `at`, using the three entries from
    /// `spare` on as scratch (projection writes whole triples).
    #[inline(always)]
    fn project_one(self, v: &Vertex, at: u8, spare: usize) {
        // SAFETY: callers keep spare + 2 inside the pass's point region.
        unsafe {
            let xy = (self.xy as *mut u32).add(spare);
            let z = (self.z as *mut u16).add(spare);
            project_triple(v, v, v, xy, z);
            ptr::write_volatile((self.xy as *mut u32).add(at as usize), ptr::read_volatile(xy));
            ptr::write_volatile((self.z as *mut u16).add(at as usize), ptr::read_volatile(z));
        }
    }

    #[inline(always)]
    fn project(self, verts: &[Vertex]) {
        if self.z == O_Z.addr() {
            project_objects(verts, self.xy as *mut u32, self.z as *mut u16);
        } else {
            project_into(verts, self.xy as *mut u32, self.z as *mut u16);
        }
    }
}

#[derive(Copy, Clone, Default)]
pub struct Stats {
    pub sections: u16,
    pub quads: u16,
    pub objects: u16,
    pub prims_seen: u16,
    pub prims: u16,
    pub arena_full: bool,
    /// Scenery and sky rejections by test (profiling builds only).
    pub rej_back: u16,
    pub rej_screen: u16,
    pub rej_depth: u16,
}

// Keep hot counters and the OT within signed 16-bit addressing range of
// the frame pointer, even when retained packet storage is large.
/// How a frame starts: a fill, or a copy of a full-screen image kept
/// elsewhere in VRAM (menu backdrops, the frozen race under the pause menu).
#[derive(Copy, Clone)]
pub enum Clear {
    Color(u8, u8, u8),
    Copy(u16, u16),
}

#[repr(C)]
pub struct Frame {
    ot: Order,
    used: usize,
    pub stats: Stats,
    /// This frame's retained bank (in RETAINED) and its per-object offsets.
    retained: *mut u32,
    retained_offsets: *mut u32,
    ships: *mut u32,
    ship_lods: *mut u32,
    /// Which of the two frames this is (0 or 1).
    pub side: u8,
    arena: [u32; ARENA_WORDS],
}

/// Copies packet words without a call into memcpy, which costs more than
/// the copy for packets this short.
#[inline(always)]
fn copy_words(dst: *mut u32, src: &[u32]) {
    for (i, w) in src.iter().enumerate() {
        // SAFETY: the caller reserved `src.len()` words at `dst`.
        unsafe { ptr::write(dst.add(i), ptr::read(w)) };
    }
}

impl Frame {
    /// Boot-only initialization after the overlapping texture upload ends.
    /// Zero is a valid value for every field. begin() wires the OT before DMA.
    pub unsafe fn initialize_at(ptr: *mut Self, side: usize) {
        unsafe {
            ptr.write_bytes(0, 1);
            (*ptr).side = side as u8;
            (*ptr).retained = ptr::addr_of_mut!(RETAINED).cast::<u32>().add(side * RETAINED_WORDS_MAX);
            (*ptr).retained_offsets = ptr::addr_of_mut!(RETAINED_OFFSETS[side]).cast::<u32>();
            (*ptr).ships = ptr::addr_of_mut!(SHIP_BANKS[side]).cast::<u32>();
            (*ptr).ship_lods = ptr::addr_of_mut!(SHIP_LOD_BANKS[side]).cast::<u32>();
        }
    }

    /// Installs a track's invariant polygon words from its templates, after
    /// a track load and before its first DMA. Returns the bank's words.
    pub fn prepare(&mut self, track: &Track, templates: &[u32]) -> usize {
        assert!(track.objects.len() <= RETAINED_OBJECTS_MAX);
        let bank = track.bank();
        let mut used = 0;
        for (index, object) in track.objects.iter().enumerate() {
            let heads = bank.heads_of(object);
            let needed: usize = heads.iter().map(|&h| 1 + head::packet_words(h)).sum();
            assert!(needed <= RETAINED_WORDS_MAX - used);
            unsafe { ptr::write(self.retained_offsets.add(index), used as u32 + 1); }
            let mut source = object.word_start as usize;
            for &h in heads {
                assert!(source + head::template_words(h) <= templates.len());
                unsafe { emit_shape(self.retained.add(used + 1), templates.as_ptr().add(source), h >> 28 & 7, [0; 4]); }
                used += 1 + head::packet_words(h);
                source += head::template_words(h);
            }
        }
        used
    }

    /// Sets every corner of polygon `prim` of scenery object `index` to
    /// `rgb` (a GP0 colour word) in this frame's retained packets, if it is
    /// a Gouraud polygon: the start gantries' lights. `heads` are the
    /// object's polygon heads.
    pub fn recolor_retained(&mut self, heads: &[u32], index: usize, prim: usize, rgb: u32) {
        // SAFETY: prepare() wrote the object's offset and its packets back to
        // back (each after a tag word); the caller passes that object's heads.
        unsafe {
            let mut at = ptr::read(self.retained_offsets.add(index)) as usize;
            for (i, &h) in heads.iter().enumerate() {
                if i == prim {
                    let shape = h >> 28 & 7;
                    if shape & 1 != 0 {
                        let corners = if shape & 4 != 0 { 4 } else { 3 };
                        let stride = 2 + (shape >> 1 & 1) as usize;
                        for c in 0..corners {
                            let w = self.retained.add(at + c * stride);
                            *w = (*w & 0xFF00_0000) | (rgb & 0x00FF_FFFF);
                        }
                    }
                    return;
                }
                at += 1 + head::packet_words(h);
            }
        }
    }

    /// Installs racer `slot`'s ship packets (a single-part model), once per
    /// race while no frame is in flight.
    pub fn prepare_ship(&mut self, slot: usize, bank: &Bank, part: &Object) {
        assert!(slot < SHIP_SLOTS);
        let at = ship_at(slot).0;
        let mut used = 0;
        let mut source = part.word_start as usize;
        for &h in bank.heads_of(part) {
            assert!(at + used + 1 + head::packet_words(h) <= SHIP_POOL_WORDS);
            assert!(source + head::template_words(h) <= bank.words.len());
            // SAFETY: bounds asserted; the slot's words belong to this frame.
            unsafe { emit_shape(self.ships.add(at + used + 1), bank.words.as_ptr().add(source), h >> 28 & 7, [0; 4]); }
            used += 1 + head::packet_words(h);
            source += head::template_words(h);
        }
        self.prepare_ship_lod(slot, bank, part);
    }

    /// The reduced model (see [`SHIP_LOD_Z`]): rank the polygons by a
    /// surface-area proxy, keep the largest until they cover the share,
    /// then retain the kept ones in their original order.
    fn prepare_ship_lod(&mut self, slot: usize, bank: &Bank, part: &Object) {
        let heads = bank.heads_of(part);
        let verts = bank.vertices_of(part);
        let mut keep = [false; wo_format::ship_lod::HEADS_MAX];
        wo_format::ship_lod::keep(heads, verts, &mut keep);
        let at = ship_at(slot).1;
        // SAFETY: serial; the slot's statics belong to this racer, and its
        // headers are identical for both frames.
        unsafe {
            let lod_heads = &mut (*ptr::addr_of_mut!(SHIP_LOD_HEADS))[slot];
            let lod_verts = &mut (*ptr::addr_of_mut!(SHIP_LOD_VERTS))[slot];
            let remap = &mut (*ptr::addr_of_mut!(SHIP_LOD_REMAP))[slot];
            assert!(verts.len() <= SHIP_VERTS_MAX);
            remap.fill(0xFF);
            let mut nverts = 0;
            let mut count = 0;
            let mut used = 0;
            let mut source = part.word_start as usize;
            for (i, &h) in heads.iter().enumerate() {
                if keep[i] {
                    // Renumber the corners onto the compacted vertices.
                    let mut renumbered = h;
                    let corners = if h & head::QUAD != 0 { 4 } else { 3 };
                    for c in 0..corners {
                        let old = head::corner(h, c) as usize;
                        if remap[old] == 0xFF {
                            remap[old] = nverts as u8;
                            lod_verts[nverts] = verts[old];
                            nverts += 1;
                        }
                        let shift = c * 7;
                        renumbered = (renumbered & !(0x7F << shift)) | (remap[old] as u32) << shift;
                    }
                    lod_heads[count] = renumbered;
                    count += 1;
                    assert!(at + used + 1 + head::packet_words(h) <= SHIP_LOD_POOL_WORDS);
                    emit_shape(self.ship_lods.add(at + used + 1), bank.words.as_ptr().add(source), h >> 28 & 7, [0; 4]);
                    used += 1 + head::packet_words(h);
                }
                source += head::template_words(h);
            }
            (*ptr::addr_of_mut!(SHIP_LOD_COUNT))[slot] = count;
            (*ptr::addr_of_mut!(SHIP_LOD_NVERTS))[slot] = nverts;
        }
    }

    /// Copies another frame's freshly prepared bank (`words` long) and
    /// offsets: both frames start from the same invariant words.
    pub fn copy_retained(&mut self, from: &Frame, words: usize, objects: usize) {
        assert!(words <= RETAINED_WORDS_MAX && objects <= RETAINED_OBJECTS_MAX);
        // SAFETY: both banks and offset tables are disjoint statics of at
        // least these lengths.
        unsafe {
            ptr::copy_nonoverlapping(from.retained, self.retained, words);
            ptr::copy_nonoverlapping(from.retained_offsets, self.retained_offsets, objects);
        }
    }

    /// Starts a frame drawn into the framebuffer at line `target_y`.
    pub fn begin(&mut self, target_y: u16, clear: Clear) {
        self.begin_in::<false>(0, target_y, SCREEN_W as u16, SCREEN_H as u16, clear, true);
    }

    /// Starts one view of a split screen: drawn into the framebuffer
    /// rectangle at (`x`, `y`), `w` x `h`, with screen positions relative
    /// to its corner. Every view of a frame but the last passes `closes =
    /// false`: its list must not raise draw-done, so the frame's queued
    /// flip waits for the last view.
    pub fn begin_view(&mut self, x: u16, y: u16, w: u16, h: u16, clear: Clear, closes: bool) {
        self.begin_in::<true>(x, y, w, h, clear, closes)
    }

    /// [`Self::begin`] and [`Self::begin_view`]: each its own copy, so
    /// single player's inlines as it did before the split screen.
    #[inline(always)]
    fn begin_in<const SPLIT: bool>(&mut self, x: u16, y: u16, w: u16, h: u16, clear: Clear, closes: bool) {
        self.ot.clear::<SPLIT>();
        if !closes {
            self.ot.open_end();
        }
        self.used = 0;
        self.stats = Stats::default();
        let (x, y, w, h) = (x as u32, y as u32, w as u32, h as u32);
        let size = h << 16 | w;
        // Slot N-1 draws first; within a slot the last insert draws first,
        // so the environment goes in after the clear.
        match clear {
            Clear::Color(r, g, b) => self.packet(OT_LEN - 1, &[gp0::fill_rect(r, g, b), y << 16 | x, size]),
            // GP0(80h): a VRAM-to-VRAM copy of a stored screen.
            Clear::Copy(sx, sy) => self.packet(OT_LEN - 1, &[gp0::COPY_VRAM_TO_VRAM, (sy as u32) << 16 | sx as u32, y << 16 | x, size]),
        };
        self.packet(
            OT_LEN - 1,
            &[
                gp0::draw_area_top_left(x, y),
                gp0::draw_area_bottom_right(x + w - 1, y + h - 1),
                gp0::draw_offset(x as i32, y as i32),
                // Draw mode: dithering on, as the original draws.
                gp0::draw_mode_in_range(0, 0, 0, 0, true, false),
            ],
        );
        // BRIGHTNESS, last of all: nothing is added at a neutral setting.
        let level = crate::progress::brightness();
        if closes && level != 0 {
            self.brightness::<SPLIT>(level, y);
        }
    }

    /// The BRIGHTNESS overlay (options.rs): one semi-transparent grey
    /// rectangle over the whole screen, subtracted (darker) or added
    /// (brighter), in the front slot before anything else is inserted there,
    /// so it draws after the HUD and the menus. A split screen's closing view
    /// first widens the drawing area to the whole frame, as its pause menu
    /// does ([`Self::full_screen_env`]); `y` is the view's top line.
    #[inline(always)]
    fn brightness<const SPLIT: bool>(&mut self, level: i8, y: u32) {
        // The fleet's one step: 8 grey either way (psx_display::Brightness). B+F brighter, B-F darker; the
        // rectangle is GP0(62h) over the whole 320 x 240 frame.
        let Some(overlay) = psx_display::Brightness::new(level).overlay(psx_gpu::display::Resolution::R320X240) else {
            return;
        };
        let rect = overlay.words();
        if SPLIT {
            let top = y - y % SCREEN_H as u32;
            self.packet(0, &[
                gp0::draw_area_top_left(0, top),
                gp0::draw_area_bottom_right(SCREEN_W as u32 - 1, top + SCREEN_H as u32 - 1),
                gp0::draw_offset(0, top as i32),
                rect[0], rect[1], rect[2], rect[3],
            ]);
        } else {
            self.packet(0, &rect);
        }
    }

    /// Inserts, at the HUD's front slot, the whole screen's drawing area
    /// and offset for the frame at framebuffer line `top`: what this
    /// view's front slot inserted before it then draws over both halves of
    /// a split screen (its pause menu and end pages).
    pub fn full_screen_env(&mut self, top: u16) {
        let y = top as u32;
        self.packet(0, &[gp0::draw_area_top_left(0, y), gp0::draw_area_bottom_right(SCREEN_W as u32 - 1, y + SCREEN_H as u32 - 1), gp0::draw_offset(0, y as i32)]);
    }

    /// Room for a packet of `words`: the tag's address, or None when full.
    #[inline(always)]
    fn reserve(&mut self, words: usize) -> Option<*mut u32> {
        let at = self.used;
        if at + 1 + words > ARENA_WORDS {
            self.stats.arena_full = true;
            return None;
        }
        self.used += 1 + words;
        // SAFETY: bounds checked above.
        Some(unsafe { self.arena.as_mut_ptr().add(at) })
    }

    /// Links a reserved packet into depth slot `z`.
    #[inline(always)]
    fn link(&mut self, z: usize, tag: *mut u32, words: usize) {
        // SAFETY: `tag` belongs to this frame's arena or retained bank, both
        // alive until DMA completes. `z` is clamped by every caller.
        unsafe { self.ot.insert_unchecked(z, tag, words as u8) };
    }

    /// Links a packet kept outside the arena (its words after `tag`) into
    /// depth slot `z`. The packet must belong to this frame's side, so the
    /// GPU is done with it from the frame before.
    pub fn link_kept(&mut self, z: usize, tag: *mut u32, words: usize) {
        self.link(z, tag, words);
    }

    /// Room for a `words`-word packet linked into depth slot `z`, for the
    /// caller to fill: the address of its first word, or None when full.
    #[inline(always)]
    pub(crate) fn packet_at(&mut self, z: usize, words: usize) -> Option<*mut u32> {
        let tag = self.reserve(words)?;
        self.link(z, tag, words);
        // SAFETY: reserve made room for the words after the tag.
        Some(unsafe { tag.add(1) })
    }

    /// Copies `words` into the arena as one packet at depth slot `z`.
    pub fn packet(&mut self, z: usize, words: &[u32]) -> bool {
        let Some(tag) = self.reserve(words.len()) else { return false };
        // SAFETY: reserve made room for the words after the tag.
        copy_words(unsafe { tag.add(1) }, words);
        self.link(z, tag, words.len());
        true
    }

    /// Where the next packet goes in the arena, for [`Frame::arena_since`].
    #[inline(always)]
    pub fn mark(&self) -> usize {
        self.used
    }

    /// The packets written into the arena since `from` (a [`Frame::mark`]),
    /// each its tag word (word count in the top byte) and then its GP0
    /// words, for the menus' effects to edit before the frame is submitted.
    #[inline(always)]
    pub fn arena_since(&mut self, from: usize) -> &mut [u32] {
        &mut self.arena[from.min(self.used)..self.used]
    }

    pub fn finish(&mut self) { self.ot.finish(); }

    /// The list's first node, for the presenter's `submit`.
    pub fn head(&self) -> *const u32 {
        self.ot.head()
    }

    pub fn ui_sprite(&mut self, sprite: wo_format::ui::UiSprite, x: i16, y: i16, color: (u8,u8,u8)) {
        // Keep the draw mode next to the sprite: mixed fonts and icons can
        // occupy different texture pages, including inside one HUD row.
        self.packet(0, &[
            gp0::draw_mode_from_texpage(sprite.tpage as u32),
            packet::TEXTURED_RECT | color.0 as u32 | (color.1 as u32)<<8 | (color.2 as u32)<<16,
            x as u16 as u32 | (y as u16 as u32)<<16,
            sprite.u as u32 | (sprite.v as u32)<<8 | (sprite.clut as u32)<<16,
            sprite.w as u32 | (sprite.h as u32)<<16,
        ]);
    }

    pub fn ui_quad(&mut self, xy: [(i16,i16);4], color: u32) {
        let word = |p: (i16,i16)| p.0 as u16 as u32 | (p.1 as u16 as u32)<<16;
        self.packet(1, &[packet::FLAT_QUAD|color,word(xy[0]),word(xy[1]),word(xy[2]),word(xy[3])]);
    }

    pub fn ui_rect(&mut self,x:i16,y:i16,w:u16,h:u16,color:u32) {
        self.packet(1,&[packet::FLAT_RECT|color,x as u16 as u32|(y as u16 as u32)<<16,w as u32|(h as u32)<<16]);
    }

}

/// The camera as the renderer needs it: position and world-to-view rows.
pub struct View {
    pub pos: [i32; 3],
    /// Rows: right, down, forward (4.12).
    pub rot: Mat3I16,
    pub tight_bounds: bool,
}

impl View {
    /// A view whose rows are checked for the tighter mesh bounds: they hold
    /// only while both frustum diagonals stay within the rotation's error.
    pub fn new(pos: [i32; 3], rot: Mat3I16) -> Self {
        let norm2 = |a: [i16; 3], b: [i16; 3], k: i32, l: i32| -> u32 {
            (0..3).map(|i| { let v = a[i] as i32 * k + b[i] as i32 * l; (v * v) as u32 }).sum()
        };
        let tight_bounds = norm2(rot.m[0], rot.m[2], 1, 1) <= 5888 * 5888
            && norm2(rot.m[0], rot.m[2], 1, -1) <= 5888 * 5888
            && norm2(rot.m[1], rot.m[2], 4, 3) <= 20736 * 20736
            && norm2(rot.m[1], rot.m[2], 4, -3) <= 20736 * 20736;
        View { pos, rot, tight_bounds }
    }

    /// The view turned so its image moves `sx`, `sy` pixels (screen
    /// shake): a yaw and a pitch of atan(s / PROJECTION_H) about its own
    /// axes. Turning the view, rather than moving the projection centre,
    /// keeps every visibility test in step with what is drawn.
    pub fn shifted<const SPLIT: bool>(&self, sx: i32, sy: i32) -> View {
        // atan(s / 160) in Q20 turns, for the few pixels a shake moves.
        let turn = |s: i32| s * (crate::fx::TURN / (2 * 3217 * PROJECTION_H as i32 / 1024));
        let (sa, ca) = (crate::fx::sin(turn(sx)), crate::fx::cos(turn(sx)));
        let (sb, cb) = (crate::fx::sin(turn(sy)), crate::fx::cos(turn(sy)));
        let [r, d, f] = self.rot.m.map(|row| row.map(|c| c as i32));
        let mix = |a: [i32; 3], ka: i32, b: [i32; 3], kb: i32| [0, 1, 2].map(|i| (a[i] * ka + b[i] * kb) >> 12);
        let r1 = mix(r, ca, f, sa);
        let f1 = mix(f, ca, r, -sa);
        let d2 = mix(d, cb, f1, sb);
        let f2 = mix(f1, cb, d, -sb);
        let row = |v: [i32; 3]| v.map(|c| c.clamp(-4096, 4096) as i16);
        View::new(self.pos, Mat3I16 { m: [row(r1), row(d2), row(f2)] })
    }
}

#[cfg(any(not(target_arch = "mips"), feature = "benchmark-bound-checks"))]
fn dot(row: [i16; 3], d: [i32; 3]) -> i32 {
    (row[0] as i32 * d[0] + row[1] as i32 * d[1] + row[2] as i32 * d[2]) >> 12
}

/// Loads the camera rotation into the GTE at half scale.
pub fn load_view(view: &View) {
    scene::load_light_matrix(&view.rot);
    let mut half = view.rot;
    for row in half.m.iter_mut() {
        for c in row.iter_mut() {
            *c >>= 1;
        }
    }
    scene::load_rotation(&half);
}

/// The track pass's projection: as [`project_objects`], each triple's RAM
/// reads overlapping the RTPT before it, through its own instance of
/// [`project_pipeline`] (one shared copy took registers, and with them
/// scratchpad stack, from the object passes that call it).
#[inline(always)]
fn project_into(verts: &[Vertex], xy: *mut u32, z: *mut u16) {
    project_with::<true>(verts, xy, z);
}

/// Projects `verts` three at a time into `xy` and `z` (a short tail
/// repeats the last vertex).
#[inline(always)]
fn project_objects(verts: &[Vertex], xy: *mut u32, z: *mut u16) {
    project_with::<false>(verts, xy, z);
}

#[inline(always)]
fn project_with<const TRACK: bool>(verts: &[Vertex], xy: *mut u32, z: *mut u16) {
    #[cfg(target_arch = "mips")]
    let i = {
        let n = verts.len() / 3 * 3;
        if n != 0 { unsafe { project_pipeline::<TRACK>(verts.as_ptr(), verts.as_ptr().add(n), xy, z); } }
        n
    };
    #[cfg(not(target_arch = "mips"))]
    let i = {
        let mut i = 0;
        for triple in verts.chunks_exact(3) {
            project_triple(&triple[0], &triple[1], &triple[2], unsafe { xy.add(i) }, unsafe { z.add(i) });
            i += 3;
        }
        i
    };
    let tail = &verts[i..];
    if !tail.is_empty() {
        project_triple(&tail[0], &tail[tail.len() - 1], &tail[tail.len() - 1], unsafe { xy.add(i) }, unsafe { z.add(i) });
    }
    #[cfg(feature = "benchmark-projection-checks")]
    check_projection(verts, xy, z);
}

#[cfg(feature = "benchmark-projection-checks")]
#[inline(never)]
fn check_projection(verts: &[Vertex], xy: *const u32, z: *const u16) {
    let mut reference_xy = [0u32; 3];
    let mut reference_z = [0u16; 3];
    for i in (0..verts.len()).step_by(3) {
        let last = verts.len() - 1;
        project_triple(&verts[i], &verts[(i + 1).min(last)], &verts[(i + 2).min(last)],
            reference_xy.as_mut_ptr(), reference_z.as_mut_ptr());
        for j in 0..3.min(verts.len() - i) {
            unsafe {
                assert!(ptr::read_volatile(xy.add(i + j)) == reference_xy[j], "pipelined XY mismatch");
                assert!(ptr::read_volatile(z.add(i + j)) == reference_z[j], "pipelined depth mismatch");
            }
        }
    }
}

// Preload the next triple through ordinary CPU registers while RTPT runs.
// The end check prevents any speculative read past the complete triples;
// project_objects handles its one- or two-vertex tail separately.
// Input gaps are unchanged. Independent SWC2/ADDIU instructions fill the
// CPU's MFC2 result delay before each depth store.
#[cfg(target_arch = "mips")]
#[inline(never)]
unsafe fn project_pipeline<const TRACK: bool>(verts: *const Vertex, end: *const Vertex, xy: *mut u32, z: *mut u16) {
    core::arch::asm!(
        ".set noreorder",
        "lw {a}, 0({verts})", "lw {az}, 4({verts})", "lw {b}, 8({verts})", "lw {bz}, 12({verts})", "lw {c}, 16({verts})", "lw {cz}, 20({verts})", "addiu {verts}, {verts}, 24",
        "2:", "mtc2 {a}, $0", "mtc2 {az}, $1", "mtc2 {b}, $2", "mtc2 {bz}, $3", "mtc2 {c}, $4", "mtc2 {cz}, $5",
        ".word 0", ".word 0", ".word {rtpt}",
        "beq {verts}, {end}, 3f", ".word 0",
        "lw {a}, 0({verts})", "lw {az}, 4({verts})", "lw {b}, 8({verts})", "lw {bz}, 12({verts})", "lw {c}, 16({verts})", "lw {cz}, 20({verts})", "addiu {verts}, {verts}, 24",
        "swc2 $12, 0({xy})", "mfc2 {depth}, $17",
        "swc2 $13, 4({xy})",
        "sh {depth}, 0({z})", "mfc2 {depth}, $18",
        "swc2 $14, 8({xy})",
        "sh {depth}, 2({z})", "mfc2 {depth}, $19",
        "addiu {xy}, {xy}, 12",
        "sh {depth}, 4({z})",
        "beq $0, $0, 2b", "addiu {z}, {z}, 6", "3:",
        "swc2 $12, 0({xy})", "mfc2 {depth}, $17",
        "swc2 $13, 4({xy})",
        "sh {depth}, 0({z})", "mfc2 {depth}, $18",
        "swc2 $14, 8({xy})",
        "sh {depth}, 2({z})", "mfc2 {depth}, $19",
        ".word 0",
        "sh {depth}, 4({z})",
        ".set reorder",
        verts = inout(reg) verts => _, end = in(reg) end, xy = inout(reg) xy => _, z = inout(reg) z => _,
        a = out(reg) _, az = out(reg) _, b = out(reg) _, bz = out(reg) _, c = out(reg) _, cz = out(reg) _, depth = out(reg) _,
        rtpt = const command::RTPT,
        options(nostack, preserves_flags),
    );
}

#[inline(always)]
fn project_triple(a: &Vertex, b: &Vertex, c: &Vertex, xy: *mut u32, z: *mut u16) {
    #[cfg(target_arch = "mips")]
    unsafe {
        // Vertex is two aligned words. LWC2 avoids staging each input in a
        // CPU register; VZ consumes only the signed low halfword.
        // Retain the SDK's final-input gap and result-read sequence.
        core::arch::asm!(
            "lwc2 $0, 0({a})", "lwc2 $1, 4({a})", "lwc2 $2, 0({b})", "lwc2 $3, 4({b})", "lwc2 $4, 0({c})", "lwc2 $5, 4({c})",
            ".word 0", ".word 0", ".word {rtpt}", "swc2 $12, 0({xy})", "swc2 $13, 4({xy})", "swc2 $14, 8({xy})",
            "mfc2 {z0}, $17",
            "mfc2 {z1}, $18",
            "mfc2 {z2}, $19",
            ".word 0",
            "sh {z0}, 0({z})", "sh {z1}, 2({z})", "sh {z2}, 4({z})",
            a = in(reg) a, b = in(reg) b, c = in(reg) c,
            xy = in(reg) xy, z = in(reg) z,
            z0 = out(reg) _, z1 = out(reg) _, z2 = out(reg) _,
            rtpt = const command::RTPT,
            options(nostack, preserves_flags),
        );
    }
    #[cfg(not(target_arch = "mips"))]
    {
    let v = |v: &Vertex| Vec3I16::new(v.x, v.y, v.z);
    let [p0, p1, p2] = scene::start_project_triple(v(a), v(b), v(c)).read();
    let pack = |p: psx_gte::scene::Projected| (p.sx as u16 as u32) | (p.sy as u16 as u32) << 16;
    // SAFETY: the caller reserves one whole triple, including tail padding.
    unsafe {
        ptr::write_volatile(xy, pack(p0));
        ptr::write_volatile(xy.add(1), pack(p1));
        ptr::write_volatile(xy.add(2), pack(p2));
        ptr::write_volatile(z, p0.sz);
        ptr::write_volatile(z.add(1), p1.sz);
        ptr::write_volatile(z.add(2), p2.sz);
    }
    }
}

/// Twice the signed screen area of a, b, c; positive faces the camera.
#[inline(always)]
#[cfg_attr(target_arch = "mips", allow(dead_code))]
fn facing(a: u32, b: u32, c: u32) -> i32 {
    let xy = |p: u32| (p as i16, (p >> 16) as i16);
    // The SDK includes the console-proven NCLIP input and result gaps.
    scene::screen_area_scheduled([xy(a), xy(b), xy(c)])
}

#[inline(always)]
fn screen_difference(p: u32, bound: u32) -> u32 {
    bound.wrapping_sub(p & 0x7fff_7fff)
}

/// Spend the hardware-required NCLIP input/result gaps doing the first
/// part of the screen bounds test. The two input slots and eight result
/// slots exactly match the SDK's console-tested scheduled NCLIP helper.
#[inline(always)]
fn facing_bounds(a: u32, b: u32, c: u32, bound: u32) -> (i32, u32, u32) {
    #[cfg(target_arch = "mips")]
    unsafe {
        let common: u32;
        let differences: u32;
        let area: u32;
        core::arch::asm!(
            "mtc2 {a}, $12", "mtc2 {b}, $13", "mtc2 {c}, $14",
            "and {common}, {a}, {b}", "and {common}, {common}, {c}",
            ".word {nclip}",
            "and {tmp}, {a}, {mask}", "subu {tmp}, {bound}, {tmp}",
            "and {diff}, {b}, {mask}", "subu {diff}, {bound}, {diff}",
            "or {tmp}, {tmp}, {diff}",
            "and {diff}, {c}, {mask}", "subu {diff}, {bound}, {diff}",
            "or {diff}, {tmp}, {diff}",
            "mfc2 {area}, $24", ".word 0",
            a = in(reg) a, b = in(reg) b, c = in(reg) c,
            mask = in(reg) 0x7fff_7fffu32, bound = in(reg) bound,
            common = out(reg) common, diff = out(reg) differences,
            tmp = out(reg) _, area = out(reg) area,
            nclip = const command::NCLIP,
            options(nostack, nomem, preserves_flags),
        );
        (area as i32, common, differences)
    }
    #[cfg(not(target_arch = "mips"))]
    (facing(a, b, c), a & b & c, screen_difference(a, bound) | screen_difference(b, bound) | screen_difference(c, bound))
}

/// Whether a quad with corners a, b, c, d (GPU order) is on screen and,
/// with `sign` for a flipped face's winding, faces the camera:
/// [`offscreen_in`] and the signed [`facing`] test in one, the screen test
/// filling NCLIP's wait slots ([`facing_bounds`]).
#[inline(always)]
fn quad_shown(bound: u32, a: u32, b: u32, c: u32, d: u32, sign: i32) -> bool {
    let (area, common, differences) = facing_bounds(a, b, c, bound);
    let common = common & d;
    let differences = differences | screen_difference(d, bound);
    let mask = sign >> 31;
    (common | !(differences | a | b | c | d)) & 0x8000_8000 == 0 && (area ^ mask) - mask > 0
}

/// The GTE translation for something at `center` with bounding `radius`,
/// or None when it is out of view or beyond the draw distance.
fn visible(view: &View, center: [i32; 3], radius: u32, split: Option<([i32; 2], [i32; 2])>) -> Option<Vec3I32> {
    visible_rel(view, [center[0] - view.pos[0], center[1] - view.pos[1], center[2] - view.pos[2]], radius, false, split)
}

/// Split full-width coordinates into signed low halves and small high
/// halves. Two light-matrix products reproduce each Q12 dot exactly.
/// Forming the high halves fills two input and eight result wait slots;
/// the second multiply retains both gaps and is skipped for a zero high half.
#[inline(always)]
fn bound_position(_view: &View, d: [i32; 3]) -> [i32; 3] {
    #[cfg(target_arch = "mips")]
    unsafe {
        let x: i32; let y: i32; let z: i32;
        core::arch::asm!(
            ".set noreorder",
            "mtc2 {loxy}, $0", "mtc2 {loz}, $1", "addu {hx}, {dx}, {bias}", "addu {hy}, {dy}, {bias}", ".word {light_shifted}",
            "addu {hz}, {loz}, {bias}", "sra {hx}, {hx}, 16", "andi {hx}, {hx}, 65535", "srl {hy}, {hy}, 16", "sll {hy}, {hy}, 16", "or {hx}, {hx}, {hy}",
            "sra {hz}, {hz}, 16", "or {hy}, {hx}, {hz}",
            "mfc2 {x}, $25",
            "mfc2 {y}, $26",
            "mfc2 {z}, $27",
            ".word 0",
            "beq {hy}, $0, 2f", ".word 0", "mtc2 {hx}, $0", "mtc2 {hz}, $1", ".word 0", ".word 0",
            ".word {light}",
            ".word 0", ".word 0", ".word 0", ".word 0", ".word 0", ".word 0", ".word 0", ".word 0",
            "mfc2 {hx}, $25",
            "mfc2 {hy}, $26",
            "mfc2 {hz}, $27",
            ".word 0",
            "sll {hx}, {hx}, 4", "addu {x}, {x}, {hx}",
            "sll {hy}, {hy}, 4", "addu {y}, {y}, {hy}",
            "sll {hz}, {hz}, 4", "addu {z}, {z}, {hz}",
            "2:", ".set reorder",
            loxy = in(reg) (d[0] as u16 as u32 | (d[1] as u16 as u32) << 16),
            loz = in(reg) d[2],
            dx = in(reg) d[0], dy = in(reg) d[1], bias = in(reg) 32768u32,
            x = out(reg) x, y = out(reg) y, z = out(reg) z,
            hx = out(reg) _, hy = out(reg) _, hz = out(reg) _,
            light_shifted = const LIGHT_V0_SHIFTED, light = const LIGHT_V0,
            options(nostack, nomem, preserves_flags),
        );
        let result = [x, y, z];
        #[cfg(feature = "benchmark-bound-checks")]
        assert!(result == _view.rot.m.map(|row| dot(row, d)), "GTE bound transform mismatch");
        result
    }
    #[cfg(not(target_arch = "mips"))]
    _view.rot.m.map(|row| dot(row, d))
}

/// [`visible`] for `d`, the centre relative to the camera. `split` is the
/// frustum and margins of a split-screen view ([`Port::split`],
/// [`Port::fit`]); the full screen's tight bounds are for its own frustum.
#[inline(always)]
pub(crate) fn visible_rel(view: &View, d: [i32; 3], radius: u32, mesh: bool, split: Option<([i32; 2], [i32; 2])>) -> Option<Vec3I32> {
    if d[0].abs() + d[1].abs() + d[2].abs() > FAR_WORLD * 2 {
        return None;
    }
    let r = radius as i32;
    let [vx, vy, vz] = bound_position(view, d);
    if vz + r < 0 || vz - r > FAR_WORLD {
        return None;
    }
    let (horizontal, vertical, wide, high) = match split {
        None => {
            let (horizontal, vertical) = if mesh && view.tight_bounds {
                (r + ((r + 1) >> 1) - (r >> 4) + 64, r + ((r + 3) >> 2) + ((r + 63) >> 6) + 64)
            } else { (2 * r, 2 * r) };
            (horizontal, vertical, vz, vz * 3 >> 2)
        }
        Some(([tx, ty], [mx, my])) => {
            let (horizontal, vertical) = if mesh && mx != 0 {
                ((r * mx >> 12) + 64, (r * my >> 12) + 64)
            } else { (2 * r, 2 * r) };
            (horizontal, vertical, vz * tx >> 8, vz * ty >> 8)
        }
    };
    if vx.abs() > wide + horizontal || vy.abs() > high + vertical {
        return None;
    }
    Some(Vec3I32::new(vx >> 1, vy >> 1, vz >> 1))
}

/// Whether the full screen could show anything within `radius` of a point
/// up to `off` from `pos`: false only where [`visible_rel`] there is None.
#[inline(always)]
pub fn may_show(view: &View, pos: [i32; 3], radius: u32, off: i32) -> bool {
    let d = [pos[0] - view.pos[0], pos[1] - view.pos[1], pos[2] - view.pos[2]];
    d[0].abs() + d[1].abs() + d[2].abs() <= FAR_WORLD * 2 + 2 * off
        && ball_in_view(bound_position(view, d), radius as i32 + 2 * off + 8, FAR_WORLD)
}

/// Whether the trail of a ship at `pos` with bounding `radius` can draw:
/// only from a head inside the guard band (trails.rs).
#[inline(always)]
pub fn trail_may_show(view: &View, pos: [i32; 3], radius: u32) -> bool {
    head_in_guard(bound_position(view, [pos[0] - view.pos[0], pos[1] - view.pos[1], pos[2] - view.pos[2]]), radius as i32)
}

/// The track pass's chunk and section tests: the whole screen's inline, a
/// split view's out of line, so the pass keeps its scratchpad stack.
#[inline(always)]
fn track_hidden<const SPLIT: bool>(view: &View, d: [i32; 3], radius: u32, mesh: bool) -> bool {
    if SPLIT {
        hidden_in_port(view, d, radius, mesh)
    } else {
        visible_rel(view, d, radius, mesh, None).is_none()
    }
}

#[inline(never)]
fn hidden_in_port(view: &View, d: [i32; 3], radius: u32, mesh: bool) -> bool {
    visible_rel(view, d, radius, mesh, port().frustum()).is_none()
}

// A bounded direct-mapped cache of static 5x5 subdivision grids. A miss
// regenerates the same midpoint grid; it never changes detail or visibility.
// The game owns one immutable track blob for its lifetime. A future track
// streaming implementation must invalidate keys before reusing blob addresses.
// The game shares PS1 RAM with ships, the loaded track and game code.
// Cache collisions only recompute the same grid; geometry is unchanged.
const GRID_CACHE_LEN: usize = 128;
static mut GRID_CACHE: [[Vertex; 25]; GRID_CACHE_LEN] = [[Vertex { x: 0, y: 0, z: 0, _pad: 0 }; 25]; GRID_CACHE_LEN];
static mut GRID_KEYS: [usize; GRID_CACHE_LEN] = [0; GRID_CACHE_LEN];

/// Forgets every cached grid: a newly loaded track reuses face addresses.
pub fn reset_grid_cache() {
    // SAFETY: the renderer runs serially and is not drawing.
    unsafe { (*ptr::addr_of_mut!(GRID_KEYS)).fill(0) };
}

#[inline(never)]
fn cached_grid(face: &Face, verts: &[Vertex]) -> *const Vertex {
    let key = face as *const Face as usize;
    // Face is five aligned words; multiplying its index by the odd
    // stride permutes power-of-two slots without an expensive division.
    let index = (key >> 2) % GRID_CACHE_LEN;
    // SAFETY: renderer runs serially, and keys are nonzero face addresses.
    unsafe {
        let grid = ptr::addr_of_mut!(GRID_CACHE).cast::<Vertex>().add(index * 25);
        let keys = ptr::addr_of_mut!(GRID_KEYS).cast::<usize>();
        if ptr::read(keys.add(index)) != key {
            // The cooker bounds every corner by the section's vertex count, so
            // there is no panic path (whose frames would sit below the track
            // pass's split on its scratchpad stack).
            let c = face.corners.map(|i| *verts.get_unchecked(i as usize));
            let v = |v: &Vertex| [v.x as i32, v.y as i32, v.z as i32];
            for j in 0..5 {
                let left = edge_point::<4>(v(&c[0]), v(&c[2]), j as i32);
                let right = edge_point::<4>(v(&c[1]), v(&c[3]), j as i32);
                for i in 0..5 {
                    let p = edge_point::<4>(left, right, i as i32);
                    ptr::write(grid.add(j * 5 + i), Vertex { x: p[0] as i16, y: p[1] as i16, z: p[2] as i16, _pad: 0 });
                }
            }
            ptr::write(keys.add(index), key);
        }
        grid
    }
}

/// GTE translations for track sections that agree on shared vertices.
///
/// Two sections that share a world point P store it as different local
/// vectors, and the GTE computes `T + floor(R' v / 4096)` with the
/// half-scale rotation R'. A translation rounded on its own per section
/// (the camera-relative centre, rotated at full precision and halved) puts
/// P a half unit or so apart in the two sections, which near the camera is
/// most of a pixel: a hairline crack along every section boundary. Measured
/// from [`wo_format::section_origin`], a multiple of 4096, R' applied to the
/// origin is a whole number, so with the camera term `X = floor(R' cam /
/// 4096)` shared by every section, `T * 4096 + R' v = R' P - 4096 X` holds
/// exactly and every section projects P to the same point.
struct SectionPlacer {
    /// The rotation the GTE holds ([`load_view`]'s half-scale matrix).
    #[cfg(not(target_arch = "mips"))]
    half: [[i32; 3]; 3],
    /// floor(R' cam / 4096).
    cam: [i32; 3],
    /// The last origin placed and its translation: consecutive sections
    /// mostly share an origin, so most sections skip the GTE product.
    last: ([i32; 3], Vec3I32),
}

impl SectionPlacer {
    fn new(view: &View) -> Self {
        Self::at(view, view.pos)
    }

    /// A placer for a camera at `p`: the view's own position, or the sky's
    /// (which sits around the camera, raised by the track's sky height).
    fn at(view: &View, p: [i32; 3]) -> Self {
        let half = view.rot.m.map(|row| row.map(|c| (c >> 1) as i32));
        // R' cam = 4096 (R' (cam >> 12)) + R' (cam & 4095), each term small
        // enough for 32 bits wherever the camera is.
        let cam = half.map(|r| {
            let whole = r[0] * (p[0] >> 12) + r[1] * (p[1] >> 12) + r[2] * (p[2] >> 12);
            let part = r[0] * (p[0] & 0xFFF) + r[1] * (p[1] & 0xFFF) + r[2] * (p[2] & 0xFFF);
            whole + (part >> 12)
        });
        SectionPlacer {
            #[cfg(not(target_arch = "mips"))]
            half,
            cam,
            last: ([i32::MIN; 3], Vec3I32::new(0, 0, 0)),
        }
    }

    #[inline(always)]
    fn translation(&mut self, center: [i32; 3]) -> Vec3I32 {
        let o = wo_format::section_origin(center).map(|c| c >> 12);
        let l = self.last.0;
        if o[0] == l[0] && o[1] == l[1] && o[2] == l[2] {
            return self.last.1;
        }
        // R' o on the GTE, which holds R' during the track pass: MVMVA with
        // the rotation, V0 and no translation, unshifted (sf=0), so MAC1-3
        // are the exact sums. The origin's 4096 multiples are small.
        #[cfg(target_arch = "mips")]
        let r = unsafe {
            let (x, y, z): (i32, i32, i32);
            core::arch::asm!(
                "mtc2 {xy}, $0", "mtc2 {vz}, $1", ".word 0", ".word 0",
                ".word {rotate}",
                ".word 0", ".word 0", ".word 0", ".word 0", ".word 0", ".word 0", ".word 0", ".word 0",
                "mfc2 {x}, $25", "mfc2 {y}, $26", "mfc2 {z}, $27", ".word 0",
                xy = in(reg) (o[0] as u16 as u32) | (o[1] as u16 as u32) << 16,
                vz = in(reg) o[2],
                x = out(reg) x, y = out(reg) y, z = out(reg) z,
                rotate = const command::ROTATE_V0_UNSHIFTED,
                options(nostack, nomem, preserves_flags),
            );
            [x, y, z]
        };
        #[cfg(not(target_arch = "mips"))]
        let r = self.half.map(|r| r[0] * o[0] + r[1] * o[1] + r[2] * o[2]);
        let t = Vec3I32::new(r[0] - self.cam[0], r[1] - self.cam[1], r[2] - self.cam[2]);
        self.last = (o, t);
        t
    }
}

/// The scenery and sky passes' placer ([`SectionPlacer`]), in memory: kept
/// in the passes' loops it took their small scratchpad stacks.
static mut OBJECT_PLACER: SectionPlacer = SectionPlacer {
    #[cfg(not(target_arch = "mips"))]
    half: [[0; 3]; 3],
    cam: [0; 3],
    last: ([i32::MIN; 3], Vec3I32::new(0, 0, 0)),
};

fn set_object_placer(place: SectionPlacer) {
    // SAFETY: single-threaded; only the object passes use it.
    unsafe { *ptr::addr_of_mut!(OBJECT_PLACER) = place };
}

/// Loads the GTE translation for an object part at `origin` (scenery or sky,
/// whichever pass set the placer). The GTE must hold the view's rotation.
#[inline(never)]
fn place_object(origin: &[i32; 3]) {
    // SAFETY: as for set_object_placer.
    let place = unsafe { &mut *ptr::addr_of_mut!(OBJECT_PLACER) };
    let t = place.translation(*origin);
    // SAFETY: as above; the clip pass places what it queued with it.
    unsafe { *ptr::addr_of_mut!(CLIP_TRANSLATION) = t };
    scene::load_translation(t);
}

/// The translation the GTE holds for the objects being drawn.
static mut CLIP_TRANSLATION: Vec3I32 = Vec3I32::new(0, 0, 0);

pub struct TrackRenderer<'a> {
    pub track: &'a Track<'a>,
    /// The race time the pickup faces cycle by, and which pickups are
    /// available (bit i); a face's colour is worked out only when drawn.
    /// The race's colours are read where they are.
    pickup_colors: *const [u32; crate::weapons::MAX_PICKUPS],
    pickup_armed: bool,
    /// The largest billboard extent of the track's scenery (world units).
    sprite_reach: u32,
}

impl<'a> TrackRenderer<'a> {
    pub fn new(track: &'a Track<'a>) -> Self {
        set_spans(track);
        Self { track, pickup_colors: &[0x808080; 64], pickup_armed: true, sprite_reach: 0 }
    }

    /// A split screen's renderer: its scenery tests need the track's
    /// largest billboard extent.
    pub fn new_split(track: &'a Track<'a>) -> Self {
        set_spans(track);
        let bank = track.bank();
        let sprite_reach = track.objects.iter().flat_map(|o| bank.sprites_of(o)).map(|s| s.half_w.max(s.h) as u32).max().unwrap_or(0);
        Self { track, pickup_colors: &[0x808080; 64], pickup_armed: true, sprite_reach }
    }

    /// The colours the next draw's pickup faces take.
    ///
    /// # Safety
    ///
    /// `colors` must outlive every draw until the next call.
    pub unsafe fn set_pickups(&mut self, colors: &[u32; crate::weapons::MAX_PICKUPS], armed: bool) {
        self.pickup_colors = colors;
        self.pickup_armed = armed;
    }

    /// The whole screen's track pass, with the full screen's constant tests.
    pub fn draw(&mut self, frame: &mut Frame, view: &View) {
        // SAFETY: nothing else uses the scratchpad during the pass; the
        // layout above is checked disjoint, and `cargo wo build` runs the
        // SDK's stack guard on the linked image.
        unsafe { TrackStack::run(|| self.draw_track::<false>(frame, view)) }
    }

    /// A split view's track pass, its tests from the view's port: its own
    /// instance, part of the split screen's code (overlay.rs), which only a
    /// split-screen race calls.
    pub fn draw_split(&mut self, frame: &mut Frame, view: &View) {
        // SAFETY: as for draw.
        unsafe { TrackStack::run(|| self.draw_track::<true>(frame, view)) }
    }

    fn draw_track<const SPLIT: bool>(&mut self, frame: &mut Frame, view: &View) {
        let track = self.track;
        let mut used = frame.used;
        let mut quads = 0u16;
        let mut place = SectionPlacer::new(view);
        // The port is read where each test needs it, not passed down: the
        // track pass's scratchpad stack has no room for its copies.
        for chunk in track.chunks {
            if track_hidden::<SPLIT>(view, [chunk.center[0] - view.pos[0], chunk.center[1] - view.pos[1], chunk.center[2] - view.pos[2]], chunk.section_radius, false) {
                continue;
            }
            let start = chunk.section_start as usize;
            self.sections::<SPLIT>(frame, view, &mut place, &track.sections[start..start + chunk.section_count as usize], &mut used, &mut quads);
        }
        frame.used = used;
        frame.stats.quads += quads;
    }

    // Out of line, a chunk at a time: the placer's state stays in memory
    // instead of taking registers from the face loop, and the loop's
    // constants are set up once per chunk rather than once per section.
    #[inline(never)]
    fn sections<const SPLIT: bool>(&mut self, frame: &mut Frame, view: &View, place: &mut SectionPlacer, sections: &[Section], used: &mut usize, quads: &mut u16) {
        let (mut u, mut q) = (*used, *quads);
        // The track's arrays, read once a chunk: the face loop's packet
        // stores could alias the track record as far as the compiler knows,
        // so it reloaded them (RAM reads) for every section.
        let track = self.track;
        let arrays = (track.vertices, track.faces, track.tiles, track.slots);
        let mut drawn = 0u16;
        for section in sections {
            drawn += self.section::<SPLIT>(frame, view, place, section, arrays, &mut u, &mut q) as u16;
        }
        frame.stats.sections += drawn;
        (*used, *quads) = (u, q);
    }

    #[inline(always)]
    #[allow(clippy::type_complexity)]
    fn section<const SPLIT: bool>(&mut self, frame: &mut Frame, view: &View, place: &mut SectionPlacer, section: &Section, (vertices, faces, tiles, slots): (&[Vertex], &[Face], &[wo_format::Tile], &[Slot]), used: &mut usize, quads: &mut u16) -> bool {
        if track_hidden::<SPLIT>(view, [section.center[0] - view.pos[0], section.center[1] - view.pos[1], section.center[2] - view.pos[2]], section.radius as u32, true) {
            return false;
        }
        scene::load_translation(place.translation(section.center));
        // face_start and face_count, then vertex_start and vertex_count,
        // each pair one aligned word: two RAM reads instead of four.
        // SAFETY: Section is word-aligned; the pairs sit at bytes 20 and 24.
        let (fw, vw) = unsafe {
            let words = section as *const Section as *const u32;
            (ptr::read_volatile(words.add(5)), ptr::read_volatile(words.add(6)))
        };
        const _: () = assert!(core::mem::offset_of!(Section, face_start) == 20 && core::mem::offset_of!(Section, face_count) == 22);
        const _: () = assert!(core::mem::offset_of!(Section, vertex_start) == 24 && core::mem::offset_of!(Section, vertex_count) == 26);
        let (face_start, face_count) = (fw as u16 as usize, (fw >> 16) as usize);
        let (vertex_start, vertex_count) = (vw as u16 as usize, (vw >> 16) as usize);
        let verts = &vertices[vertex_start..vertex_start + vertex_count];
        TRACK_PAD.project(verts);
        for face in &faces[face_start..face_start + face_count] {
            self.face::<SPLIT>(frame, face, verts, tiles, slots, used, quads);
        }
        true
    }

    pub fn draw_scenery(&mut self, frame: &mut Frame, view: &View) {
        // Parts store their vertices around their chunk's grid point, as
        // sections do, so the section placer puts a corner two parts share
        // on one pixel (a translation rounded per part left hairline cracks).
        // Set up here, on the ordinary stack: the scenery pass's scratchpad
        // stack has no room for it.
        set_object_placer(SectionPlacer::new(view));
        // SAFETY: as for draw.
        unsafe { ObjectStack::run(|| self.draw_scenery_pass::<false>(frame, view)) }
        self.clip_pass(frame);
    }

    /// A split view's scenery ([`Self::draw_split`]).
    pub fn draw_scenery_split(&mut self, frame: &mut Frame, view: &View) {
        set_object_placer(SectionPlacer::new(view));
        // SAFETY: as for draw.
        unsafe { ObjectStack::run(|| self.draw_scenery_pass::<true>(frame, view)) }
        self.clip_pass(frame);
    }

    fn draw_scenery_pass<const SPLIT: bool>(&mut self, frame: &mut Frame, view: &View) {
        let track = self.track;
        let port = if SPLIT { port() } else { full_view() };
        // A billboard reaches past its object's vertex radius (its anchor):
        // a split view's narrower frustum must not cut it at the anchor.
        let reach = if port.split.is_some() { self.sprite_reach } else { 0 };
        // Read once: through the frame's packet stores the compiler cannot
        // keep the track's tables or the view in registers across objects.
        let (bank, objects, pos) = (track.bank(), track.objects, view.pos);
        let (offsets, retained) = (frame.retained_offsets, frame.retained);
        for chunk in track.chunks {
            let own = chunk.object_radius & wo_format::CHUNK_OWN_ANCHORS != 0;
            if chunk.object_count == 0 || visible(view, chunk.center, (chunk.object_radius & !wo_format::CHUNK_OWN_ANCHORS) + reach, port.frustum()).is_none() {
                continue;
            }
            // One exact translation for every part of the chunk (the cooker
            // stores their vertices around the chunk's grid point), or one
            // per part where the chunk spans too far for that.
            if !own {
                place_object(&chunk.center);
            }
            let start = chunk.object_start as usize;
            for object in &objects[start..start + chunk.object_count as usize] {
                // The split pass reads these per object: hoisted, they overflow
                // its scratchpad stack (the clip queue's state lives there too).
                let pos = if SPLIT { view.pos } else { pos };
                let d = [object.origin[0] - pos[0], object.origin[1] - pos[1], object.origin[2] - pos[2]];
                // Each billboard object by its own largest sprite.
                let radius = object.radius as u32 + if reach != 0 && object.sprite_count != 0 {
                    bank.sprites_of(object).iter().map(|s| s.half_w.max(s.h) as u32).max().unwrap_or(0)
                } else { 0 };
                let Some(t) = visible_rel(view, d, radius, object.sprite_count == 0, port.frustum()) else { continue };
                frame.stats.objects += 1;
                if own {
                    place_object(&object.origin);
                }
                let (offsets, retained) = if SPLIT { (frame.retained_offsets, frame.retained) } else { (offsets, retained) };
                // The split pass keeps its old tests: its scratchpad stack has
                // no room for the depth bound's registers.
                let mode = if SPLIT { MODE_CAREFUL } else if careful(t, object.radius, port.proj) { MODE_CAREFUL | depth_safe(t, object.radius) } else { depth_safe(t, object.radius) };
                Self::object::<false, SPLIT>(frame, &bank, object, objects.as_ptr(), offsets, retained, port.bound, port.proj, mode);
            }
        }
    }

    /// The sky, around the camera and behind everything.
    pub fn draw_sky(&mut self, frame: &mut Frame, view: &View) {
        // SAFETY: as for draw.
        unsafe { ObjectStack::run(|| self.draw_sky_pass::<false>(frame, view)) }
    }

    /// A split view's sky ([`Self::draw_split`]).
    pub fn draw_sky_split(&mut self, frame: &mut Frame, view: &View) {
        // SAFETY: as for draw.
        unsafe { ObjectStack::run(|| self.draw_sky_pass::<true>(frame, view)) }
    }

    fn draw_sky_pass<const SPLIT: bool>(&mut self, frame: &mut Frame, view: &View) {
        let port = if SPLIT { port() } else { full_view() };
        let track = self.track;
        let (bank, objects, sky_y) = (track.bank(), track.objects, track.header.sky_y);
        let (offsets, retained) = (frame.retained_offsets, frame.retained);
        // Sky parts sit around the camera, raised with the sky: placed as
        // the scenery is, from a camera that far below the origin.
        set_object_placer(SectionPlacer::at(view, [0, -sky_y, 0]));
        for part in track.sky() {
            let d = [part.origin[0], part.origin[1] + sky_y, part.origin[2]];
            if visible_rel(view, d, part.radius as u32, false, port.frustum()).is_none() {
                continue;
            }
            place_object(&part.origin);
            // No sky polygon needed cutting on any track (6000 frames each,
            // ENGINE-REVIEW.md): the sky skips the box test; it is placed
            // exactly like the scenery.
            Self::object::<true, SPLIT>(frame, &bank, part, objects.as_ptr(), offsets, retained, port.bound, port.proj, 0);
        }
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn object<const SKY: bool, const SPLIT: bool>(frame: &mut Frame, bank: &wo_format::Bank, object: &Object, objects: *const Object, offsets: *mut u32, retained: *mut u32, bound: u32, proj: u16, mode: u32) {
        OBJECT_PAD.project(bank.vertices_of(object));
        frame.stats.prims_seen += object.prim_count;
        let index = unsafe { (object as *const Object).offset_from(objects) as usize };
        // Every object is prepared into this frame's complete retained bank.
        let offset = unsafe { ptr::read(offsets.add(index)) };
        let retained = unsafe { retained.add(offset as usize - 1) };
        // SAFETY: single-threaded; the polygon loop queues against it.
        unsafe { *ptr::addr_of_mut!(CLIP_OBJECT) = object };
        polys::<true, SKY, SPLIT>(frame, bank.heads_of(object), retained, bound, mode);
        for s in bank.sprites_of(object) {
            sprite::<SPLIT>(frame, s, proj);
        }
    }

    fn face<const SPLIT: bool>(&mut self, frame: &mut Frame, face: &Face, verts: &[Vertex], tiles: &[wo_format::Tile], slots: &[Slot], used: &mut usize, quads: &mut u16) {
        // Face starts with a word-aligned four-byte corner record. A single
        // RAM read is cheaper than four uncached byte reads on the R3000.
        let h = unsafe { ptr::read_volatile(face as *const Face as *const u32) };
        let (c0, c1, c2, c3) = (h as u8, (h >> 8) as u8, (h >> 16) as u8, (h >> 24) as u8);
        let p = TRACK_PAD;
        let (a, b, c, d) = (p.xy(c0), p.xy(c1), p.xy(c2), p.xy(c3));
        let z = [p.z(c0), p.z(c1), p.z(c2), p.z(c3)];
        let zmin = z[0].min(z[1]).min(z[2]).min(z[3]);
        if zmin > Z_FAR {
            return;
        }
        // Tile, flags and pickup share the record's second word: one RAM
        // read instead of three.
        let w = unsafe { ptr::read_volatile((face as *const Face as *const u32).add(1)) };
        // Texture order mirrors a flipped face, and with it the winding.
        let sign = if (w >> 8) as u8 & face_flags::FLIP_TEXTURE != 0 { -1 } else { 1 };
        if zmin >= Z_SPLIT2 {
            // Far: the whole face with the tile's far texture. Every corner
            // is beyond Z_NEAR. The colour, its fog and the tile are read
            // only for a face that passes the screen tests.
            if !quad_shown(if SPLIT { port_bound() } else { Port::FULL.bound }, a, b, c, d, sign) {
                return;
            }
            let zsum = z[0] as u32 + z[1] as u32 + z[2] as u32 + z[3] as u32;
            let color = fog(self.face_color(face, w), (zsum >> 2) as u16);
            let tile = &tiles[w as u8 as usize];
            quad(frame, used, quads, [a, b, c, d], zsum, &slots[tile.far as usize], color);
            return;
        }
        let zmax = z[0].max(z[1]).max(z[2]).max(z[3]);
        if zmax < Z_NEAR {
            return;
        }
        let zsum = z[0] as u32 + z[1] as u32 + z[2] as u32 + z[3] as u32;
        let color = fog(self.face_color(face, w), (zsum >> 2) as u16);
        let tile = &tiles[w as u8 as usize];
        if zmin < Z_NEAR {
            self.near_face::<SPLIT>(frame, face, verts, used, quads, color, tile, sign);
        } else {
            self.split_face::<SPLIT>(frame, face, verts, used, quads, [a, b, c, d], zmin, color, tile, sign);
        }
    }

    /// A face's colour before fog: a pickup's from its state, otherwise its
    /// own. `w` is the record's second word (tile, flags, pickup).
    #[inline(always)]
    fn face_color(&self, face: &Face, w: u32) -> u32 {
        let face_pickup = (w >> 16) as u16;
        if face_pickup != wo_format::NO_PICKUP && self.pickup_armed {
            // SAFETY: set_pickups' colours are live while the frame draws.
            unsafe { (*self.pickup_colors)[(face_pickup as usize).min(63)] }
        } else {
            // SAFETY: Face is five aligned words; the colour is the third.
            unsafe { ptr::read_volatile((face as *const Face as *const u32).add(2)) }
        }
    }

    /// A face near enough to split: its screen tests, then 2x2 or 4x4
    /// cells. Out of line, so the per-face path for the far faces that
    /// most of a frame draws stays small.
    #[inline(never)]
    fn split_face<const SPLIT: bool>(&mut self, frame: &mut Frame, face: &Face, verts: &[Vertex], used: &mut usize, quads: &mut u16, [a, b, c, d]: [u32; 4], zmin: u16, color: u32, tile: &wo_format::Tile, sign: i32) {
        let bound = if SPLIT { port_bound() } else { Port::FULL.bound };
        // With every corner well in front of the camera, a subdivided
        // face stays in the projected corner hull. Pad by four pixels for
        // fixed-point midpoint/projection rounding before rejecting it. The
        // near tier uses a much wider 16-pixel margin; its four corners are
        // all at or beyond Z_NEAR (nearer faces go to `near_face`).
        let margin = if zmin >= Z_SPLIT4 { 4 } else { 16 };
        if offscreen_padded(bound, margin, a, b, c, d) { return; }
        let cached = cached_grid(face, verts);
        // The counts in locals: through the pointers every cell would store
        // them back to memory.
        let (mut u, mut q) = (*used, *quads);
        if zmin >= Z_SPLIT4 {
            self.split::<2, false, SPLIT>(frame, &mut u, &mut q, cached, &tile.med, color, sign, bound, false);
        } else {
            self.split::<4, false, SPLIT>(frame, &mut u, &mut q, cached, &tile.near, color, sign, bound, zmin < Z_NEAR + Z_GRID_SLACK);
        }
        (*used, *quads) = (u, q);
    }

    /// A face that reaches the near plane, as 4x4 cells: rare, so out of
    /// line, and called from the face loop itself so that the clip path's
    /// stack does not sit below `split_face`'s.
    #[inline(never)]
    fn near_face<const SPLIT: bool>(&mut self, frame: &mut Frame, face: &Face, verts: &[Vertex], used: &mut usize, quads: &mut u16, color: u32, tile: &wo_format::Tile, sign: i32) {
        // Its corners' screen positions say nothing; test them in view
        // space instead.
        if outside_view(face, verts) {
            return;
        }
        let cached = cached_grid(face, verts);
        let bound = if SPLIT { port_bound() } else { Port::FULL.bound };
        let (mut u, mut q) = (*used, *quads);
        self.split::<4, true, SPLIT>(frame, &mut u, &mut q, cached, &tile.near, color, sign, bound, true);
        (*used, *quads) = (u, q);
    }

    /// Draws the face as N x N cells, cell (i, j) sampling `cells[j * N + i]`.
    /// `NEAR`: the face reaches the near plane (see `near_face`).
    /// `near_test`: a grid point may lie nearer than Z_NEAR, so each cell's
    /// depths are tested; false only when no point can (see Z_GRID_SLACK).
    #[inline(always)]
    fn split<const N: usize, const NEAR: bool, const SPLIT: bool>(&mut self, frame: &mut Frame, used: &mut usize, quads: &mut u16, cached: *const Vertex, cells: &[u16], color: u32, sign: i32, bound: u32, near_test: bool) {
        if N == 4 {
            // SAFETY: cached_grid returns 25 initialized vertices.
            GRID_PAD.project(unsafe { core::slice::from_raw_parts(cached, 25) });
        } else {
            // The middle-level points are exactly the even-indexed points of
            // the fine grid (same midpoint rounding): one triple per row.
            for j in 0..3 {
                // SAFETY: cached_grid returns 25 initialized vertices; the
                // grid pad holds a whole triple per row.
                unsafe {
                    let row = cached.add(j * 10);
                    project_triple(&*row, &*row.add(2), &*row.add(4), (T_GRID_XY.addr() as *mut u32).add(j * 3), (T_GRID_Z.addr() as *mut u16).add(j * 3));
                }
            }
        }
        // Outer edges that may border a coarser face (see `outward`): both
        // ends at or beyond this level's threshold. Top, bottom, left, right.
        let edges = if NEAR { 0 } else {
            let level = if N == 4 { Z_SPLIT4 } else { Z_SPLIT2 };
            let w = N as u8 + 1;
            let f = [0, N as u8, N as u8 * w, N as u8 * w + N as u8].map(|k| (GRID_PAD.z(k) >= level) as u32);
            (f[0] & f[1]) | (f[2] & f[3]) << 1 | (f[0] & f[2]) << 2 | (f[1] & f[3]) << 3
        };
        let slots = self.track.slots;
        let g = GRID_PAD;
        // The drawn copy with the outer-edge midpoints moved (see
        // `outward`); cells are culled on the projected positions.
        let draw = T_DRAW_XY.addr() as *const u32;
        if edges != 0 {
            outward::<N>(edges);
        }
        for j in 0..N {
            for i in 0..N {
                let at = (j * (N + 1) + i) as u8;
                let k = [at, at + 1, at + N as u8 + 1, at + N as u8 + 2];
                if NEAR {
                    // The face reaches the near plane: a cell with a corner
                    // in front of it and one behind is clipped to it, not
                    // dropped (the hole at the bottom of the screen). Test
                    // depth first, as a corner behind the camera has no
                    // usable screen position for the tests below.
                    let z = k.map(|k| g.z(k));
                    let behind = (z[0] < Z_NEAR) as u32 | ((z[1] < Z_NEAR) as u32) << 1 | ((z[2] < Z_NEAR) as u32) << 2 | ((z[3] < Z_NEAR) as u32) << 3;
                    if behind != 0 {
                        if behind != 0xF {
                            if SPLIT {
                                clipped_cell_split(frame, used, quads, cached, k, z, &slots[cells[j * N + i] as usize], color, sign);
                            } else {
                                clipped_cell(frame, used, quads, cached, k, z, &slots[cells[j * N + i] as usize], color, sign);
                            }
                        }
                        continue;
                    }
                }
                let [a, b, c, d] = k.map(|k| g.xy(k));
                if !quad_shown(bound, a, b, c, d, sign) {
                    continue;
                }
                let z = k.map(|k| g.z(k));
                if near_test && ((z[0] < Z_NEAR) | (z[1] < Z_NEAR) | (z[2] < Z_NEAR) | (z[3] < Z_NEAR)) {
                    continue;
                }
                let zsum = z[0] as u32 + z[1] as u32 + z[2] as u32 + z[3] as u32;
                // SAFETY: the drawn copy holds the same (N + 1)^2 points.
                let p = if edges != 0 { k.map(|k| unsafe { ptr::read_volatile(draw.add(k as usize)) }) } else { [a, b, c, d] };
                quad(frame, used, quads, p, zsum, &slots[cells[j * N + i] as usize], color);
            }
        }
    }
}

/// Whether all four corners (section-local, the section's translation
/// loaded) lie outside the same side of the view volume: x = +-z,
/// y = +-0.75 z in view space, which also holds behind the camera. A face
/// that passes may still be off screen; its cells are tested again.
#[inline(never)]
fn outside_view(face: &Face, verts: &[Vertex]) -> bool {
    let mut sides = 0xFu32;
    for i in face.corners {
        let v = &verts[i as usize];
        let p = scene::transform_vertex_scheduled(Vec3I16::new(v.x, v.y, v.z));
        let zy = p.z * 3 >> 2;
        sides &= (p.x > p.z) as u32 | ((-p.x > p.z) as u32) << 1 | ((p.y > zy) as u32) << 2 | ((-p.y > zy) as u32) << 3;
    }
    sides != 0
}

/// Draws the part of a near track cell in front of the near plane, for a
/// cell with corners on both sides of it (`z` its corners' depths, `k` its
/// grid points in GPU corner order).
///
/// Corners in front keep the screen positions the grid projection gave
/// them, which its neighbours share. Each edge that crosses the plane is
/// cut where it meets it, in view space (the GTE gives the corners' view
/// positions exactly as it projected them), always measured from the corner
/// in front, so the two cells sharing that edge cut it at the same point.
/// The texture coordinates are cut with it. The result (three to five
/// corners) is drawn as a fan of textured triangles at the cell's depth.
/// Only cells the old renderer dropped take this path.
#[repr(C)]
struct ClipScratch {
    vx: [i16; 4],
    vy: [i16; 4],
    vz: [i16; 4],
    xs: [i16; 6],
    ys: [i16; 6],
    ts: [u16; 6],
}

#[inline(never)]
fn clipped_cell(frame: &mut Frame, used: &mut usize, quads: &mut u16, cached: *const Vertex, k: [u8; 4], z: [u16; 4], slot: &Slot, color: u32, sign: i32) {
    clipped_cell_in::<false>(frame, used, quads, cached, k, z, slot, color, sign)
}

/// [`clipped_cell`] for a split view: its own copy, built for size.
#[inline(never)]
#[optimize(size)]
#[allow(clippy::too_many_arguments)]
fn clipped_cell_split(frame: &mut Frame, used: &mut usize, quads: &mut u16, cached: *const Vertex, k: [u8; 4], z: [u16; 4], slot: &Slot, color: u32, sign: i32) {
    clipped_cell_in::<true>(frame, used, quads, cached, k, z, slot, color, sign)
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn clipped_cell_in<const SPLIT: bool>(frame: &mut Frame, used: &mut usize, quads: &mut u16, cached: *const Vertex, k: [u8; 4], z: [u16; 4], slot: &Slot, color: u32, sign: i32) {
    const ZN: i32 = Z_NEAR as i32;
    // The view's screen: a split view's own size and projection (its
    // screen offset is its centre).
    let p = if SPLIT { port() } else { full_view() };
    let (sw, sh, proj) = (p.w as i32, p.h as i32, p.proj as i32);
    // View positions of the corners (half units; a cell at the near plane
    // is close, so they fit 16 bits) and the clipped outline, kept in the
    // scratchpad the outer-edge copy uses (a face that reaches the near
    // plane never fills it): the track pass's stack has no room for them
    // below this call.
    // SAFETY: T_DRAW_XY is free here and large enough (checked with it).
    let ClipScratch { vx, vy, vz, xs, ys, ts } = unsafe { &mut *(T_DRAW_XY.addr() as *mut ClipScratch) };
    // Outside the same side of the view volume for every corner (x = +-z,
    // y = +-0.75 z, which also holds behind the camera): nothing to draw.
    // Corners in front have screen positions, which say the same as the
    // view-space test; corners behind are transformed first, the ones in
    // front only once the cell survives.
    let g = GRID_PAD;
    let mut sides = 0xFu32;
    let view = |m: usize, vx: &mut [i16; 4], vy: &mut [i16; 4], vz: &mut [i16; 4]| {
        // SAFETY: cached_grid returns 25 initialized vertices; k indexes them.
        let v = unsafe { ptr::read(cached.add(k[m] as usize)) };
        let p = scene::transform_vertex_scheduled(Vec3I16::new(v.x, v.y, v.z));
        let (x, y, zz) = (p.x.clamp(-32768, 32767), p.y.clamp(-32768, 32767), p.z.clamp(-32768, 32767));
        vx[m] = x as i16;
        vy[m] = y as i16;
        vz[m] = zz as i16;
        let zy = zz * 3 >> 2;
        (x > zz) as u32 | ((-x > zz) as u32) << 1 | ((y > zy) as u32) << 2 | ((-y > zy) as u32) << 3
    };
    for m in 0..4 {
        sides &= if z[m] >= Z_NEAR {
            let xy = g.xy(k[m]);
            let (x, y) = ((xy as i16) as i32, ((xy >> 16) as i16) as i32);
            (x >= sw) as u32 | ((x < 0) as u32) << 1 | ((y >= sh) as u32) << 2 | ((y < 0) as u32) << 3
        } else {
            view(m, vx, vy, vz)
        };
    }
    if sides != 0 {
        return;
    }
    for m in 0..4 {
        if z[m] >= Z_NEAR {
            view(m, vx, vy, vz);
        }
    }
    // The outline (corners in GPU order 0, 1, 3, 2) with the plane's cuts:
    // at most five corners.
    let mut n = 0usize;
    for e in 0..4usize {
        let m = (0x2310u32 >> (e * 4) & 3) as usize;
        let l = (0x0231u32 >> (e * 4) & 3) as usize;
        let (fm, fl) = (z[m] >= Z_NEAR, z[l] >= Z_NEAR);
        // Texture offsets: corner c is (31 * (c & 1), 31 * (c >> 1)).
        let tex = |c: usize| (31 * (c & 1) as i32, 31 * (c >> 1) as i32);
        if fm && n < 6 {
            let xy = g.xy(k[m]);
            let (u, v) = tex(m);
            xs[n] = xy as i16;
            ys[n] = (xy >> 16) as i16;
            ts[n] = (u | v << 8) as u16;
            n += 1;
        }
        if fm != fl && n < 6 {
            let (f, b) = if fm { (m, l) } else { (l, m) };
            let (fz, bz) = (vz[f] as i32, vz[b] as i32);
            // The cut as a Q12 fraction of the edge from the front corner;
            // fz >= ZN > bz, so the divisor is positive.
            let t = ((fz - ZN) << 12) / (fz - bz).max(1);
            let cut = |a: i32, c: i32| a + ((c - a) * t >> 12);
            let h = proj;
            let ((uf, vf), (ub, vb)) = (tex(f), tex(b));
            xs[n] = (sw / 2 + cut(vx[f] as i32, vx[b] as i32) * h / ZN).clamp(-2048, 2047) as i16;
            ys[n] = (sh / 2 + cut(vy[f] as i32, vy[b] as i32) * h / ZN).clamp(-2048, 2047) as i16;
            ts[n] = (cut(uf, ub) | cut(vf, vb) << 8) as u16;
            n += 1;
        }
    }
    if n < 3 {
        return;
    }
    // Facing, as for a whole cell (twice the signed area of the outline),
    // and the screen and GPU coordinate bounds.
    let mut area = 0;
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for e in 0..n.min(6) {
        let f = if e + 1 >= n { 0 } else { e + 1 };
        let (ax, ay, bx, by) = (xs[e] as i32, ys[e] as i32, xs[f % 6] as i32, ys[f % 6] as i32);
        area += ax * by - bx * ay;
        x0 = x0.min(ax);
        y0 = y0.min(ay);
        x1 = x1.max(ax);
        y1 = y1.max(ay);
    }
    if area * sign <= 0 || x1 < 0 || y1 < 0 || x0 >= sw || y0 >= sh {
        return;
    }
    // The GPU takes 11-bit signed coordinates.
    if x0 < -1024 || y0 < -1024 || x1 > 1023 || y1 > 1023 {
        return;
    }
    let zsum = z[0].max(Z_NEAR) as u32 + z[1].max(Z_NEAR) as u32 + z[2].max(Z_NEAR) as u32 + z[3].max(Z_NEAR) as u32;
    let ot = ot_slot_tested(zsum >> 2);
    let pages = unsafe { ptr::read_volatile(slot as *const Slot as *const u32) };
    let base = unsafe { ptr::read_volatile((slot as *const Slot as *const u32).add(1)) } & 0xffff;
    let xy = |i: usize| (xs[i % 6] as u16 as u32) | (ys[i % 6] as u16 as u32) << 16;
    let texel = |i: usize| base + ts[i % 6] as u32;
    for t in 1..n - 1 {
        if *used + 8 > ARENA_WORDS {
            frame.stats.arena_full = true;
            return;
        }
        let tag = unsafe { frame.arena.as_mut_ptr().add(*used) };
        *used += 8;
        // SAFETY: reserved eight words: the tag and a GP0 24h packet.
        unsafe {
            ptr::write(tag.add(1), packet::FLAT_TEXTURED_TRIANGLE | color);
            ptr::write(tag.add(2), xy(0));
            ptr::write(tag.add(3), texel(0) | (pages << 16));
            ptr::write(tag.add(4), xy(t));
            ptr::write(tag.add(5), texel(t) | (pages & 0xffff_0000));
            ptr::write(tag.add(6), xy(t + 1));
            ptr::write(tag.add(7), texel(t + 1));
        }
        frame.link(ot, tag, 7);
        *quads += 1;
    }
}

/// Fills T_DRAW_XY with the grid's projected points, moving the midpoints
/// of the outer edges in `edges` (bits: top, bottom, left, right) one pixel
/// outward on the axis nearest each edge's normal.
///
/// A neighbour at a coarser level draws a shared edge as one straight
/// segment between the shared corners, while this face rounds each of its
/// midpoints on that edge to a whole pixel on its own, up to about 0.7 px
/// either side of the segment. A midpoint rounded inward leaves a sliver
/// between the two faces that pixel centres fall into, and the background
/// shows through as a dotted black line (a T-junction crack). Drawn one
/// pixel further out along the nearer axis (at least 0.7 px off the
/// segment), every midpoint lands on or beyond it, so the faces overlap by
/// at most a pixel instead. Only the drawn positions move: culling still
/// tests the projected ones, so a thin cell cannot flip to back-facing.
///
/// `face` picks the edges that may border a coarser face. A neighbour's
/// level comes from its nearest corner, which is no farther than the nearer
/// end of the shared edge; so an edge with an end nearer than this level's
/// own threshold borders a face at this level or a finer one (which handles
/// the edge itself), and is left alone.
#[inline(never)]
fn outward<const N: usize>(edges: u32) {
    let g = GRID_PAD;
    let w = N + 1;
    let (k0, k1, k2, k3) = (0u8, N as u8, (N * w) as u8, (N * w + N) as u8);
    let draw = T_DRAW_XY.addr() as *mut u32;
    for k in 0..w * w {
        // SAFETY: both regions hold (N + 1)^2 <= 25 points.
        unsafe { ptr::write_volatile(draw.add(k), g.xy(k as u8)) };
    }
    let unpack = |v: u32| ((v as i16) as i32, ((v >> 16) as i16) as i32);
    let (c0, c1, c2, c3) = (unpack(g.xy(k0)), unpack(g.xy(k1)), unpack(g.xy(k2)), unpack(g.xy(k3)));
    // Four times the corners' centre.
    let (sx, sy) = (c0.0 + c1.0 + c2.0 + c3.0, c0.1 + c1.1 + c2.1 + c3.1);
    let edge = |(ax, ay): (i32, i32), (bx, by): (i32, i32), first: usize, stride: usize| {
        let (mut nx, mut ny) = (by - ay, ax - bx);
        // Outward: away from the centre.
        if nx * (2 * (ax + bx) - sx) + ny * (2 * (ay + by) - sy) < 0 {
            nx = -nx;
            ny = -ny;
        }
        for m in 0..N - 1 {
            let at = first + m * stride;
            // SAFETY: at < (N + 1)^2.
            unsafe {
                let p = ptr::read_volatile(draw.add(at));
                let q = if nx.abs() >= ny.abs() {
                    // X is the low half: keep a carry out of Y.
                    (p.wrapping_add(if nx < 0 { 0xFFFF } else { 1 }) & 0xFFFF) | (p & 0xFFFF_0000)
                } else {
                    p.wrapping_add(if ny < 0 { 0xFFFF_0000 } else { 0x1_0000 })
                };
                ptr::write_volatile(draw.add(at), q);
            }
        }
    };
    if edges & 1 != 0 {
        edge(c0, c1, 1, 1);
    }
    if edges & 2 != 0 {
        edge(c2, c3, N * w + 1, 1);
    }
    if edges & 4 != 0 {
        edge(c0, c2, w, w);
    }
    if edges & 8 != 0 {
        edge(c1, c3, w + N, w);
    }
}

/// Parts this few pixels across or smaller are skipped: far off, a ship
/// or a weapon is a speck, and drawing it costs as much as drawing it close.
const MIN_PIXELS: u32 = 3;

/// Whether a sphere of `radius` whose centre sits at half-scale view depth
/// `t.z` projects smaller than [`MIN_PIXELS`] (radius * H / depth).
#[inline(always)]
fn too_small(radius: u32, t: Vec3I32, proj: u16) -> bool {
    let depth = (t.z.max(1) as u32) * 2;
    radius * (proj as u32) < MIN_PIXELS * depth
}

/// Projects a part's vertices (the part's own, or a patched copy) and draws
/// its polygons and sprites through the dynamic arena. Runs on the object
/// pass's scratchpad layout.
/// Out of line for a multi-part model; the single-part ship paths inline
/// [`draw_part_in`], as single player's did before the split screen.
#[inline(never)]
fn draw_part<const SPLIT: bool>(frame: &mut Frame, bank: &Bank, object: &Object, verts: &[Vertex], tips: &[(u8, Vertex)], retained: Option<(*mut u32, &[u32])>) {
    draw_part_in::<SPLIT>(frame, bank, object, verts, tips, retained)
}

/// A ship's single part: single player's inline (its model closure has
/// room on the object pass's scratchpad stack), a split view's out of line
/// (its closure has not).
#[inline(always)]
fn draw_ship_part<const SPLIT: bool>(frame: &mut Frame, bank: &Bank, object: &Object, verts: &[Vertex], tips: &[(u8, Vertex)], retained: Option<(*mut u32, &[u32])>) {
    if SPLIT {
        draw_part::<SPLIT>(frame, bank, object, verts, tips, retained)
    } else {
        draw_part_in::<SPLIT>(frame, bank, object, verts, tips, retained)
    }
}

#[inline(always)]
fn draw_part_in<const SPLIT: bool>(frame: &mut Frame, bank: &Bank, object: &Object, verts: &[Vertex], tips: &[(u8, Vertex)], retained: Option<(*mut u32, &[u32])>) {
    let bound = if SPLIT { port_bound() } else { Port::FULL.bound };
    OBJECT_PAD.project(verts);
    // Moved vertices (exhaust plume tips) replace their projections.
    if verts.len() + 2 <= MAX_POINTS + 1 {
        for (at, v) in tips {
            if (*at as usize) < verts.len() {
                OBJECT_PAD.project_one(v, *at, verts.len());
            }
        }
    }
    frame.stats.prims_seen += object.prim_count;
    match retained {
        Some((packets, heads)) => polys::<true, false, SPLIT>(frame, heads, packets, bound, 0),
        None => {
            // SAFETY: parse bounded the tables; the cooker writes each
            // part's templates back to back from its word_start. The
            // dynamic path only reads through this pointer.
            let words = unsafe { bank.words.as_ptr().add(object.word_start as usize) as *mut u32 };
            polys::<false, false, SPLIT>(frame, bank.heads_of(object), words, bound, 0);
        }
    }
    for s in bank.sprites_of(object) {
        sprite::<SPLIT>(frame, s, port().proj);
    }
}

/// Sets the corner colours of a part's first `count` Gouraud polygons in
/// its templates, where `color(polygon, corner)` gives one (a GP0 colour
/// word, `r | g << 8 | b << 16`): the mines' pulsing lights and the
/// shield's shimmer. Every draw of such a part sets its colours first, so
/// the shared templates never show another instance's.
pub fn recolor(bank: &Bank, part: &Object, count: usize, mut color: impl FnMut(usize, usize) -> Option<u32>) {
    let heads = bank.heads_of(part);
    let start = part.word_start as usize;
    // SAFETY: the cooker writes each part's templates back to back from
    // its word_start (parse bounded them); the renderer is serial and
    // reads templates only while it draws.
    let words = unsafe { bank.words.as_ptr().add(start) as *mut u32 };
    let mut at = 0;
    for (i, &h) in heads.iter().enumerate().take(count) {
        if h & head::GOURAUD != 0 {
            let corners = if h & head::QUAD != 0 { 4 } else { 3 };
            let stride = 1 + (h & head::TEXTURED != 0) as usize;
            for c in 0..corners {
                if let Some(rgb) = color(i, c) {
                    unsafe {
                        let w = words.add(at + c * stride);
                        *w = (*w & 0xFF00_0000) | (rgb & 0x00FF_FFFF);
                    }
                }
            }
        }
        at += head::template_words(h);
    }
}

/// A model drawn at a position with its own axes (world units, Q12).
#[derive(Copy, Clone)]
pub struct Instance {
    pub pos: [i32; 3],
    pub right: [i32; 3],
    pub down: [i32; 3],
    pub fwd: [i32; 3],
}

/// Draws a model's parts at `inst`. `tips` moves vertices of its first part
/// (index, new position): ship exhaust plumes. Leaves the camera rotation
/// reloaded.
///
/// `ship` names the racer slot whose retained packets (Frame::prepare_ship)
/// hold this single-part model; other models use the dynamic arena.
pub fn draw_model(frame: &mut Frame, view: &View, bank: &Bank, parts: &[Object], inst: &Instance, tips: &[(u8, Vertex)], ship: Option<usize>) {
    // The whole screen's instance, with its constant tests: small enough
    // to inline into single player's ship loop.
    draw_model_in::<false>(frame, view, bank, parts, inst, tips, ship)
}

/// [`draw_model`] inline: single player's ship loop, which the race loop
/// has always inlined it into (the profile build decides it either way
/// from one refresh to the next otherwise).
#[inline(always)]
pub fn draw_model_inline(frame: &mut Frame, view: &View, bank: &Bank, parts: &[Object], inst: &Instance, tips: &[(u8, Vertex)], ship: Option<usize>) {
    draw_model_in::<false>(frame, view, bank, parts, inst, tips, ship)
}

/// [`draw_model`] into a split view.
pub fn draw_model_split(frame: &mut Frame, view: &View, bank: &Bank, parts: &[Object], inst: &Instance, tips: &[(u8, Vertex)], ship: Option<usize>) {
    draw_model_in::<true>(frame, view, bank, parts, inst, tips, ship)
}

#[inline(always)]
fn draw_model_in<const SPLIT: bool>(frame: &mut Frame, view: &View, bank: &Bank, parts: &[Object], inst: &Instance, tips: &[(u8, Vertex)], ship: Option<usize>) {
    let d = [inst.pos[0] - view.pos[0], inst.pos[1] - view.pos[1], inst.pos[2] - view.pos[2]];
    let radius = parts.iter().map(|p| p.radius as u32).max().unwrap_or(0);
    let port = if SPLIT { port() } else { full_view() };
    let Some(t) = visible_rel(view, d, radius, false, port.frustum()) else { return };
    if too_small(radius, t, port.proj) {
        return;
    }
    // The model's axes into view space: camera rows times model columns,
    // halved like the camera's own rotation, i.e. (row . axis) >> 13. The
    // GTE forms each column's exact sum shifted down by 12 (MVMVA, sf=1);
    // one more shift is the same floor. Axis components are basis outputs
    // within +-8192, so they fit its 16-bit inputs, and the products stay
    // far inside 16 bits.
    let column = |k: usize| [inst.right[k] as i16, inst.down[k] as i16, inst.fwd[k] as i16];
    debug_assert!([inst.right, inst.down, inst.fwd].iter().flatten().all(|c| c.unsigned_abs() <= 8192));
    let mut m = scene::compose_rotation_scheduled(&view.rot, &Mat3I16 { m: [column(0), column(1), column(2)] });
    for row in m.m.iter_mut() {
        for c in row.iter_mut() {
            *c >>= 1;
        }
    }
    scene::load_rotation(&m);
    scene::load_translation(t);
    // SAFETY: as for the track pass.
    unsafe {
        ObjectStack::run(|| {
            match ship {
                Some(slot) if parts.len() == 1 && t.z > SHIP_LOD_Z => {
                    let heads = &(&*ptr::addr_of!(SHIP_LOD_HEADS))[slot][..(&*ptr::addr_of!(SHIP_LOD_COUNT))[slot]];
                    let verts = &(&*ptr::addr_of!(SHIP_LOD_VERTS))[slot][..(&*ptr::addr_of!(SHIP_LOD_NVERTS))[slot]];
                    let remap = &(&*ptr::addr_of!(SHIP_LOD_REMAP))[slot];
                    let mut moved = [(0u8, Vertex::default()); 3];
                    let mut n = 0;
                    for &(at, v) in tips.iter().take(3) {
                        if let Some(&to) = remap.get(at as usize) {
                            if to != 0xFF {
                                moved[n] = (to, v);
                                n += 1;
                            }
                        }
                    }
                    draw_ship_part::<SPLIT>(frame, bank, &parts[0], verts, &moved[..n], Some((frame.ship_lods.add(ship_at(slot).1), heads)));
                }
                Some(slot) if parts.len() == 1 => {
                    let packets = (frame.ships.add(ship_at(slot).0), bank.heads_of(&parts[0]));
                    draw_ship_part::<SPLIT>(frame, bank, &parts[0], bank.vertices_of(&parts[0]), tips, Some(packets));
                }
                _ => {
                    for (i, part) in parts.iter().enumerate() {
                        draw_part::<SPLIT>(frame, bank, part, bank.vertices_of(part), if i == 0 { tips } else { &[] }, None);
                    }
                }
            }
        })
    };
    frame.stats.objects += parts.len() as u16;
    load_view(view);
}

/// A weapon shield's ENERGY shell: one model part whose polygons are all
/// translucent Gouraud-textured (the bubble), drawn by its own emitter.
/// `colors` holds a colour word per vertex and `visible` a bit per polygon
/// (the far side is skipped; 128 polygons, four words). The generic path would first write the
/// colours into the shared templates and then copy them; this reads them
/// where they are, in one pass.
pub struct Shell<'a> {
    pub part: &'a Object,
    pub verts: &'a [Vertex],
    pub colors: &'a [u32],
    pub visible: [u32; 4],
}

/// Draws `shell` at `inst`, culled by `radius`, scaled towards the camera
/// by 7/8 (the same pixels, sorted nearer, so it draws over the ship it
/// surrounds), with each polygon's texture added to what is behind it
/// (semi-transparency mode 1). Leaves the camera rotation reloaded.
pub fn draw_shell(frame: &mut Frame, view: &View, bank: &Bank, inst: &Instance, radius: u32, shell: &Shell<'_>) {
    const NEARER_EIGHTHS: i32 = 7;
    let Some((t, mut m)) = model_transform(view, inst, radius) else { return };
    for row in m.m.iter_mut() {
        for c in row.iter_mut() {
            *c = (*c as i32 * NEARER_EIGHTHS >> 3) as i16;
        }
    }
    scene::load_rotation(&m);
    scene::load_translation(Vec3I32::new(t.x * NEARER_EIGHTHS >> 3, t.y * NEARER_EIGHTHS >> 3, t.z * NEARER_EIGHTHS >> 3));
    // SAFETY: as for the track pass.
    unsafe {
        ObjectStack::run(|| {
            OBJECT_PAD.project(shell.verts);
            frame.stats.prims_seen += shell.part.prim_count;
            shell_polygons(frame, bank, shell);
        })
    };
    frame.stats.objects += 1;
    load_view(view);
}

/// The shell's packets: `poly`'s tests, depth and links, with the colour
/// words from `colors` and the UV words from `uv`.
#[inline(never)]
fn shell_polygons(frame: &mut Frame, bank: &Bank, shell: &Shell<'_>) {
    let bound = Port::FULL.bound;
    let mut used = frame.used;
    let mut prims = 0;
    let p = OBJECT_PAD;
    let mut tpl = shell.part.word_start as usize;
    for (i, &h) in bank.heads_of(shell.part).iter().enumerate() {
        let template = tpl;
        tpl += head::template_words(h);
        if shell.visible.get(i >> 5).map_or(0, |word| word >> (i & 31) & 1) == 0 || h & (head::GOURAUD | head::TEXTURED) != head::GOURAUD | head::TEXTURED {
            continue;
        }
        let quad = h & head::QUAD != 0;
        let (c0, c1, c2, c3) = (head::corner(h, 0) as u8, head::corner(h, 1) as u8, head::corner(h, 2) as u8, head::corner(h, 3) as u8);
        let (a, b, c) = (p.xy(c0), p.xy(c1), p.xy(c2));
        let (mut common, mut differences) = if h & head::SINGLE_SIDED != 0 {
            let (area, common, differences) = facing_bounds(a, b, c, bound);
            if area <= 0 {
                continue;
            }
            (common, differences)
        } else {
            (a & b & c, screen_difference(a, bound) | screen_difference(b, bound) | screen_difference(c, bound))
        };
        let d = if quad { p.xy(c3) } else { c };
        if quad {
            common &= d;
            differences |= screen_difference(d, bound);
        }
        if (common | !(differences | a | b | c | d)) & 0x8000_8000 != 0 {
            continue;
        }
        let (z0, z1, z2) = (p.z(c0), p.z(c1), p.z(c2));
        let z3 = if quad { p.z(c3) } else { z2 };
        if (z0 < Z_NEAR) | (z1 < Z_NEAR) | (z2 < Z_NEAR) | (z3 < Z_NEAR) || (z0 > Z_FAR) & (z1 > Z_FAR) & (z2 > Z_FAR) & (z3 > Z_FAR) {
            continue;
        }
        let sum = z0 as u32 + z1 as u32 + z2 as u32;
        let z = if quad { ot_slot_tested((sum + z3 as u32) >> 2) } else { ot_slot_tested(sum * 21 >> 6) };
        let words = if quad { 12 } else { 9 };
        if used + 1 + words > ARENA_WORDS {
            frame.stats.arena_full = true;
            continue;
        }
        // SAFETY: reserved above; the template words lie inside the bank
        // (parse bounded them), and the corners inside the projected points.
        unsafe {
            let tag = frame.arena.as_mut_ptr().add(used);
            used += 1 + words;
            let w = bank.words.as_ptr().add(template);
            let cmd = ptr::read(w) & 0xFF00_0000;
            let color = |k: u8| *shell.colors.get_unchecked(k as usize);
            // Corner 1 carries the texture page word.
            let page = |k: usize, w: u32| if k == 1 { (w & !(3 << 21)) | 1 << 21 } else { w };
            let out = tag.add(1);
            ptr::write(out, cmd | color(c0));
            ptr::write(out.add(1), a);
            ptr::write(out.add(2), page(0, ptr::read(w.add(1))));
            ptr::write(out.add(3), color(c1));
            ptr::write(out.add(4), b);
            ptr::write(out.add(5), page(1, ptr::read(w.add(3))));
            ptr::write(out.add(6), color(c2));
            ptr::write(out.add(7), c);
            ptr::write(out.add(8), page(2, ptr::read(w.add(5))));
            if quad {
                ptr::write(out.add(9), color(c3));
                ptr::write(out.add(10), d);
                ptr::write(out.add(11), page(3, ptr::read(w.add(7))));
            }
            frame.link(z, tag, words);
        }
        prims += 1;
    }
    frame.used = used;
    frame.stats.prims += prims;
}

/// A model's translation and rotation into view space, or None when it is
/// culled (by the whole screen's tests, or a split view's).
#[inline(always)]
fn model_transform(view: &View, inst: &Instance, radius: u32) -> Option<(Vec3I32, Mat3I16)> {
    let d = [inst.pos[0] - view.pos[0], inst.pos[1] - view.pos[1], inst.pos[2] - view.pos[2]];
    let t = visible_rel(view, d, radius, false, Port::FULL.frustum())?;
    if too_small(radius, t, port().proj) {
        return None;
    }
    // The model's axes into view space: camera rows times model columns,
    // halved like the camera's own rotation, i.e. (row . axis) >> 13. The
    // GTE forms each column's exact sum shifted down by 12 (MVMVA, sf=1);
    // one more shift is the same floor. Axis components are basis outputs
    // within +-8192, so they fit its 16-bit inputs, and the products stay
    // far inside 16 bits.
    let column = |k: usize| [inst.right[k] as i16, inst.down[k] as i16, inst.fwd[k] as i16];
    debug_assert!([inst.right, inst.down, inst.fwd].iter().flatten().all(|c| c.unsigned_abs() <= 8192));
    let mut m = scene::compose_rotation_scheduled(&view.rot, &Mat3I16 { m: [column(0), column(1), column(2)] });
    for row in m.m.iter_mut() {
        for c in row.iter_mut() {
            *c >>= 1;
        }
    }
    Some((t, m))
}

/// A flat translucent textured triangle laid on the track (ship shadows):
/// `points` in world units, `uv` the texel corners, subtractive blend.
pub fn draw_shadow(frame: &mut Frame, view: &View, points: [[i32; 3]; 3], uv: [(u8, u8); 3], tex: &wo_format::Texture, shade: u8) {
    draw_shadow_in::<false>(frame, view, points, uv, tex, shade)
}

/// [`draw_shadow`] into a split view.
pub fn draw_shadow_split(frame: &mut Frame, view: &View, points: [[i32; 3]; 3], uv: [(u8, u8); 3], tex: &wo_format::Texture, shade: u8) {
    draw_shadow_in::<true>(frame, view, points, uv, tex, shade)
}

#[inline(always)]
fn draw_shadow_in<const SPLIT: bool>(frame: &mut Frame, view: &View, points: [[i32; 3]; 3], uv: [(u8, u8); 3], tex: &wo_format::Texture, shade: u8) {
    let d = [points[0][0] - view.pos[0], points[0][1] - view.pos[1], points[0][2] - view.pos[2]];
    let port = if SPLIT { port() } else { full_view() };
    let Some(t) = visible_rel(view, d, 1024, false, port.frustum()) else { return };
    scene::load_translation(t);
    let local = |p: [i32; 3]| Vec3I16::new((p[0] - points[0][0]) as i16, (p[1] - points[0][1]) as i16, (p[2] - points[0][2]) as i16);
    let [p0, p1, p2] = scene::start_project_triple(Vec3I16::new(0, 0, 0), local(points[1]), local(points[2])).read();
    if p0.sz < Z_NEAR || p1.sz < Z_NEAR || p2.sz < Z_NEAR {
        return;
    }
    let xy = |p: psx_gte::scene::Projected| (p.sx as u16 as u32) | (p.sy as u16 as u32) << 16;
    let (a, b, c) = (xy(p0), xy(p1), xy(p2));
    if offscreen_in(port.bound, a, b, c, c) {
        return;
    }
    // 32 half units nearer than the track under it, so it draws over it.
    let z = ot_slot(((p0.sz as u32 + p1.sz as u32 + p2.sz as u32) * 21 >> 6).saturating_sub(32));
    let (u0, v0) = (tex.u as u32, tex.v as u32);
    let uvw = |(u, v): (u8, u8)| (u0 + u as u32) | (v0 + v as u32) << 8;
    let s = shade as u32;
    frame.packet(
        z,
        &[
            packet::FLAT_TEXTURED_TRIANGLE | packet::SEMI_TRANSPARENT | s | s << 8 | s << 16,
            a,
            uvw(uv[0]) | (tex.clut as u32) << 16,
            b,
            uvw(uv[1]) | ((tex.tpage as u32) | 2 << 5) << 16,
            c,
            uvw(uv[2]),
        ],
    );
}

fn dot_view(row: [i16; 3], d: [i32; 3]) -> i32 {
    (row[0] as i32 * d[0] + row[1] as i32 * d[1] + row[2] as i32 * d[2]) >> 12
}

/// A world point's screen position, if it is in front of the camera.
pub fn screen_point<const SPLIT: bool>(view: &View, p: [i32; 3]) -> Option<(i16, i16)> {
    let [right, down, fwd] = view.rot.m;
    let d = [p[0] - view.pos[0], p[1] - view.pos[1], p[2] - view.pos[2]];
    let z = dot_view(fwd, d);
    if z < 256 {
        return None;
    }
    let port = if SPLIT { port() } else { full_view() };
    let (w, sh) = (port.w as i32, port.h as i32);
    let h = port.proj as i32;
    let x = w / 2 + dot_view(right, d) * h / z;
    let y = sh / 2 + dot_view(down, d) * h / z;
    ((0..w).contains(&x) && (0..sh).contains(&y)).then_some((x as i16, y as i16))
}

/// Weapon trails and explosions as the original draws them: a square
/// `(160 << shift) / (depth / 4)` pixels across (the GTE's ordering-table
/// depth, at most 64), showing the
/// `shape` texture unshaded in the `colors` texture's palette, adding a
/// quarter of it to the screen (the original's semi-transparency mode 3).
/// Retail frames agree: a flame core over (41, 41, 49) reads (222, 99, 49),
/// brighter than any half-and-half blend of these palettes could make it,
/// so the overlapping particles add.
/// The largest particle on screen. The PC port caps at 32 with a comment
/// about a bit mask on the PlayStation; the retail frames show explosion
/// puffs of about 50 pixels.
const MAX_PARTICLE_PX: i32 = 64;

pub fn draw_particles<const SPLIT: bool>(frame: &mut Frame, view: &View, parts: &crate::particles::Particles, tex: &dyn Fn(u8) -> wo_format::Texture) {
    let [right, down, fwd] = view.rot.m;
    let port = if SPLIT { port() } else { full_view() };
    let (w, sh) = (port.w as i32, port.h as i32);
    // `count` slots are in use (some still waiting to start).
    let mut left = parts.count;
    for p in &parts.list {
        if left == 0 {
            break;
        }
        if p.count == 0 {
            continue;
        }
        left -= 1;
        if p.count < 0 {
            continue;
        }
        let d = [p.pos[0] - view.pos[0], p.pos[1] - view.pos[1], p.pos[2] - view.pos[2]];
        let z = dot_view(fwd, d);
        if z < 256 || z > FAR_WORLD {
            continue;
        }
        let h = port.proj as i32;
        let x = w / 2 + dot_view(right, d) * h / z;
        let y = sh / 2 + dot_view(down, d) * h / z;
        let size = ((h << p.shift) / (z >> 2)).min(MAX_PARTICLE_PX);
        let (x, y) = (x - (size >> 1), y - (size >> 1));
        if size < 1 || x + size < 0 || x >= w || y + size < 0 || y >= sh {
            continue;
        }
        let t = tex(p.shape);
        let clut = tex(p.colors).clut;
        let (u0, v0) = (t.u as u32, t.v as u32);
        let (u1, v1) = (u0 + t.w as u32, v0 + t.h as u32);
        let xy = |x: i32, y: i32| (x as u16 as u32) | (y as u16 as u32) << 16;
        let slot = ot_slot(z as u32 >> 1);
        frame.packet(
            slot,
            &[
                // Raw texture (no shading, so no dithering), translucent.
                0x2F80_8080,
                xy(x, y),
                u0 | v0 << 8 | (clut as u32) << 16,
                xy(x + size, y),
                u1 | v0 << 8 | ((t.tpage as u32) | 3 << 5) << 16,
                xy(x, y + size),
                u0 | v1 << 8,
                xy(x + size, y + size),
                u1 | v1 << 8,
            ],
        );
    }
}

/// Counts a rejection in profiling builds; compiles away otherwise.
#[inline(always)]
fn count(_n: &mut u16) {
    #[cfg(feature = "emulator-telemetry")]
    {
        *_n += 1;
    }
}

/// Writes a packet from its template and vertex words, unrolled for one
/// shape: the first colour word, then per vertex its colour (Gouraud, after
/// the first), position and UV (textured), in GP0 order.
#[inline(always)]
unsafe fn emit<const N: usize, const TEX: bool, const GOURAUD: bool>(out: *mut u32, tpl: *const u32, xy: [u32; 4]) {
    // SAFETY: the caller reserved the packet and the template holds the
    // words this shape reads.
    unsafe {
        let mut o = out;
        let mut t = tpl;
        let mut put = |w: u32| {
            ptr::write(o, w);
            o = o.add(1);
        };
        let mut take = || {
            let w = ptr::read(t);
            t = t.add(1);
            w
        };
        put(take());
        for (i, &p) in xy.iter().enumerate().take(N) {
            if GOURAUD && i > 0 {
                put(take());
            }
            put(p);
            if TEX {
                put(take());
            }
        }
    }
}

#[inline(always)]
unsafe fn emit_shape(out: *mut u32, tpl: *const u32, shape: u32, xy: [u32; 4]) {
    match shape {
        0 => emit::<3, false, false>(out, tpl, xy),
        1 => emit::<3, false, true>(out, tpl, xy),
        2 => emit::<3, true, false>(out, tpl, xy),
        3 => emit::<3, true, true>(out, tpl, xy),
        4 => emit::<4, false, false>(out, tpl, xy),
        5 => emit::<4, false, true>(out, tpl, xy),
        6 => emit::<4, true, false>(out, tpl, xy),
        _ => emit::<4, true, true>(out, tpl, xy),
    }
}

/// [`polygons`] for a screen's packed bound: a split view's own for its
/// retained scenery and ships ([`polygons_split`], `SPLIT`), else the whole
/// screen's constant. A split view's sky and dynamic models test against
/// the whole screen too: its drawing area clips what lands outside the
/// view, and their own copies would not fit the race region.
#[inline(always)]
fn polys<const RETAINED: bool, const SKY: bool, const SPLIT: bool>(frame: &mut Frame, heads: &[u32], words: *mut u32, bound: u32, mode: u32) {
    if SPLIT && RETAINED && !SKY {
        polygons_split::<RETAINED, SKY>(frame, heads, words, bound, mode)
    } else {
        polygons::<RETAINED, SKY>(frame, heads, words, mode)
    }
}

#[inline(never)]
fn polygons<const RETAINED: bool, const SKY: bool>(frame: &mut Frame, heads: &[u32], words: *mut u32, mode: u32) {
    polygons_in::<RETAINED, SKY>(frame, heads, words, Port::FULL.bound, mode)
}

/// [`polygons`] into a split view: its own copy, named so the build puts
/// it with the split screen's code (overlay.rs).
#[inline(never)]
fn polygons_split<const RETAINED: bool, const SKY: bool>(frame: &mut Frame, heads: &[u32], words: *mut u32, bound: u32, mode: u32) {
    polygons_in::<RETAINED, SKY>(frame, heads, words, bound, mode)
}

const _: () = assert!(head::packet_words(3 << 28) == 9 && head::template_words(3 << 28) == 6);
const _: () = assert!(head::packet_words(7 << 28) == 12 && head::template_words(7 << 28) == 8);

#[inline(always)]
fn polygons_in<const RETAINED: bool, const SKY: bool>(frame: &mut Frame, heads: &[u32], mut words: *mut u32, bound: u32, mode: u32) {
    let mut stats = Stats::default();
    let mut used = frame.used;
    for &h in heads {
        unsafe {
            match h >> 28 & 7 {
                3 => {
                    poly::<3, RETAINED, SKY>(frame, &mut stats, &mut used, h, words, bound, mode);
                    words = words.add(if RETAINED { 10 } else { 6 });
                }
                7 => {
                    poly::<7, RETAINED, SKY>(frame, &mut stats, &mut used, h, words, bound, mode);
                    words = words.add(if RETAINED { 13 } else { 8 });
                }
                _ => {
                    poly::<8, RETAINED, SKY>(frame, &mut stats, &mut used, h, words, bound, mode);
                    words = words.add(if RETAINED { 1 + head::packet_words(h) } else { head::template_words(h) });
                }
            }
        }
    }
    frame.used = used;
    frame.stats.prims += stats.prims;
    #[cfg(feature = "emulator-telemetry")]
    if RETAINED {
        // Every retained polygon is either emitted or rejected by exactly
        // one test. Derive the common back-face case once per object.
        stats.rej_back = heads.len() as u16 - stats.prims - stats.rej_screen - stats.rej_depth;
    }
    frame.stats.rej_back += stats.rej_back;
    frame.stats.rej_screen += stats.rej_screen;
    frame.stats.rej_depth += stats.rej_depth;
}

/// Corner `i` of a polygon head times four: its xy word's byte offset in a
/// [`Pad`].
#[inline(always)]
fn corner_offset(h: u32, i: u32) -> usize {
    let at = i * head::CORNER_BITS;
    (if at >= 2 { h >> (at - 2) } else { h << (2 - at) } & (head::CORNER_MASK << 2)) as usize
}

/// One cooked scenery polygon: the template with its vertex words filled.
#[inline(always)]
fn poly<const SHAPE: u32, const RETAINED: bool, const SKY: bool>(frame: &mut Frame, stats: &mut Stats, used: &mut usize, h: u32, tpl: *const u32, bound: u32, mode: u32) {
    let careful = mode & MODE_CAREFUL != 0;
    let shape = if SHAPE == 8 { h >> 28 & 7 } else { SHAPE };
    let quad = shape & 4 != 0;
    let (c0, c1, c2, c3) = (corner_offset(h, 0), corner_offset(h, 1), corner_offset(h, 2), corner_offset(h, 3));
    let p = OBJECT_PAD;
    let (a, b, c) = (p.xy_at(c0), p.xy_at(c1), p.xy_at(c2));
    let (mut common, mut differences) = if h & head::SINGLE_SIDED != 0 {
        let (area, common, differences) = facing_bounds(a, b, c, bound);
        if area <= 0 {
            if !RETAINED { count(&mut stats.rej_back); }
            return;
        }
        (common, differences)
    } else {
        (a & b & c, screen_difference(a, bound) | screen_difference(b, bound) | screen_difference(c, bound))
    };
    let d = if quad { p.xy_at(c3) } else { c };
    if quad {
        common &= d;
        differences |= screen_difference(d, bound);
    }
    if (common | !(differences | a | b | c | d)) & 0x8000_8000 != 0 {
        count(&mut stats.rej_screen);
        return;
    }
    // Every corner inside one 1024 x 512 box (the SDK's GPU extent box,
    // `gpu_extent_box_code`, both halves at once: X offset by 0x8000 first so
    // only a failing X borrows from Y): the GPU draws the polygon whole.
    // One outside goes to `cut_check`, which queues what the GPU skips.
    let boxed = |q: u32| (q ^ 0x8000).wrapping_add((136 << 16) + 352u32.wrapping_sub(0x8000));
    let inside = !careful || (boxed(a) | boxed(b) | boxed(c) | boxed(d)) & 0xFE00_FC00 == 0;
    if !inside {
        cut_check(h, tpl);
    }
    let (z0, z1, z2) = (p.z_at(c0), p.z_at(c1), p.z_at(c2));
    let z3 = if quad { p.z_at(c3) } else { z2 };
    let near = (z0 < Z_NEAR) | (z1 < Z_NEAR) | (z2 < Z_NEAR) | (z3 < Z_NEAR);
    let far = (z0 > Z_FAR) & (z1 > Z_FAR) & (z2 > Z_FAR) & (z3 > Z_FAR);
    if mode & MODE_DEPTH_SAFE == 0 && (near || (!SKY && far)) {
        // A polygon reaching the near plane is dropped here; inside the box
        // it has not been checked yet.
        if careful && near && inside {
            cut_check(h, tpl);
        }
        count(&mut stats.rej_depth);
        return;
    }
    // Average depth, on the track's scale (avg >> 4).
    let sum = z0 as u32 + z1 as u32 + z2 as u32;
    let z = if SKY { OT_LEN - 2 }
        else if quad { ot_slot_tested((sum + z3 as u32) >> 2) }
        else { ot_slot_tested(sum * 21 >> 6) };
    let words = head::packet_words(shape << 28);
    // Retained packets already own their entire bank. Only packets actually
    // written into the dynamic arena consume its capacity.
    let tag = if RETAINED { tpl as *mut u32 } else {
        if *used + 1 + words > ARENA_WORDS {
            frame.stats.arena_full = true;
            return;
        }
        let at = *used;
        *used += 1 + words;
        unsafe { frame.arena.as_mut_ptr().add(at) }
    };
    unsafe {
        let out = tag.add(1);
        if !RETAINED {
            emit_shape(out, tpl, shape, [a, b, c, d]);
        } else {
            let stride = 1 + ((shape & 1 != 0) as usize) + ((shape & 2 != 0) as usize);
            ptr::write(out.add(1), a);
            ptr::write(out.add(1 + stride), b);
            ptr::write(out.add(1 + 2 * stride), c);
            if quad { ptr::write(out.add(1 + 3 * stride), d); }
        }
    }
    frame.link(z, tag, words);
    stats.prims += 1;
}

/// The GPU skips a primitive whose vertices span more than this many pixels
/// across or down.
const PRIM_SPAN_X: i32 = 1023;
const PRIM_SPAN_Y: i32 = 511;
/// Where a cut polygon that would still be too large is trimmed: a band
/// around the view's centre, under the GPU's limits and well past the screen.
const BAND_X: i32 = 500;
const BAND_Y: i32 = 250;

/// The polygon loop's per-object `mode` bits: the object takes the box test
/// ([`careful`]), and no corner of it can fail the depth test ([`depth_safe`]).
const MODE_CAREFUL: u32 = 1;
const MODE_DEPTH_SAFE: u32 = 2;
/// [`depth_safe`]'s allowance, in half units, for the GTE's and the bound's
/// rounding between an object's centre and its corners' depths: far more
/// than either (a few units), so the skipped test could never have fired.
const DEPTH_MARGIN: i32 = 256;

/// [`MODE_DEPTH_SAFE`] when every point of an object (centre `t`, half-scale
/// view position, bounding `radius` in full units) lies well between Z_NEAR
/// and Z_FAR: none of its polygons can reach the near plane or lie wholly
/// past the far one, so the polygon loop skips that test.
#[inline(always)]
fn depth_safe(t: Vec3I32, radius: u16) -> u32 {
    let reach = (radius as i32 + 1) >> 1;
    let safe = t.z - reach >= Z_NEAR as i32 + DEPTH_MARGIN && t.z + reach <= Z_FAR as i32 - DEPTH_MARGIN;
    if safe { MODE_DEPTH_SAFE } else { 0 }
}

/// Whether an object whose centre is at half-scale view position `t` with
/// bounding `radius` (full units) can have a polygon the GPU would not draw
/// whole: it reaches the near plane, or some point of it may project
/// outside the whole screen's GPU extent box (`gpu_extent_box_code`: within
/// 511 pixels across and 255 down of the centre, proj (|t| + reach) /
/// nearest bounds every point). Only such objects pay the polygon loop's
/// box test. A split view's centre is elsewhere: its objects always do.
#[inline(always)]
fn careful(t: Vec3I32, radius: u16, proj: u16) -> bool {
    let reach = (radius as i32 + 1) >> 1;
    let nearest = t.z - reach;
    let proj = proj as i32;
    nearest < Z_NEAR as i32
        || proj * (t.x.abs() + reach) > (PRIM_SPAN_X >> 1) * nearest
        || proj * (t.y.abs() + reach) > (PRIM_SPAN_Y >> 1) * nearest
}

/// Polygons of careful objects the polygon loop may not have had drawn whole
/// (a corner outside the GPU extent box, or nearer than Z_NEAR), recorded by
/// [`cut_check`] for [`TrackRenderer::clip_pass`]. About one or two a frame;
/// a full queue drops the rest, as before.
#[derive(Copy, Clone)]
struct Queued {
    object: *const Object,
    head: u32,
    packet: *const u32,
    /// The corners' GTE screen positions and which are nearer than
    /// Z_NEAR (bit i), as the polygon loop saw them.
    xy: [u32; 4],
    near: u8,
    /// The GTE translation the object was drawn with.
    t: Vec3I32,
}

const CLIP_QUEUE_LEN: usize = 64;
static mut CLIP_QUEUE: ([Queued; CLIP_QUEUE_LEN], usize) =
    ([Queued { object: ptr::null(), head: 0, packet: ptr::null(), xy: [0; 4], near: 0, t: Vec3I32::new(0, 0, 0) }; CLIP_QUEUE_LEN], 0);
/// The object the polygon loop is drawing.
static mut CLIP_OBJECT: *const Object = ptr::null();

/// Records a polygon (head `h`, retained packet after the tag at `tpl`) for
/// the clip pass, with its corners' screen positions and near-plane flags.
/// Out of line and a leaf: rare, and the polygon loop keeps its registers.
#[inline(never)]
fn cut_check(h: u32, tpl: *const u32) {
    // Written in place, a corner at a time: this runs on the object passes'
    // scratchpad stacks, and a frame of its own would overflow the split
    // screen's.
    // SAFETY: single-threaded; only the object passes and the clip pass
    // touch the queue.
    unsafe {
        let q = &mut *ptr::addr_of_mut!(CLIP_QUEUE);
        if q.1 == CLIP_QUEUE_LEN {
            return;
        }
        let e = &mut q.0[q.1];
        q.1 += 1;
        e.object = *ptr::addr_of!(CLIP_OBJECT);
        e.head = h;
        e.packet = tpl.add(1);
        e.t = *ptr::addr_of!(CLIP_TRANSLATION);
        let p = OBJECT_PAD;
        let last = if h & head::QUAD != 0 { 3 } else { 2 };
        let mut near = 0;
        for i in 0..4 {
            let k = head::corner(h, i.min(last)) as u8;
            e.xy[i as usize] = p.xy(k);
            near |= ((p.z(k) < Z_NEAR) as u8) << i;
        }
        e.near = near;
    }
}

/// Which of a queued polygon's GPU triangles (bit 0: 0 1 2, bit 1: 1 2 3)
/// the GPU did not draw: all of them when a corner is nearer than Z_NEAR
/// (the loop dropped the polygon), else those beyond its spans. None when
/// the polygon lies wholly behind the near plane or off one side of the
/// screen (that test holds for corners at or behind the near plane too:
/// the GTE saturates them on the side their view position is on).
fn skipped_triangles(q: &Queued, bound: u32) -> u8 {
    let xy = q.xy;
    let quad = q.head & head::QUAD != 0;
    let skipped = |t: [usize; 3]| {
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for i in t {
            let (x, y) = (xy[i] as i16 as i32, (xy[i] >> 16) as i16 as i32);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
        x1 - x0 > PRIM_SPAN_X || y1 - y0 > PRIM_SPAN_Y
    };
    let tris = if q.near != 0 { 1 | (quad as u8) << 1 } else { skipped([0, 1, 2]) as u8 | if quad { (skipped([1, 2, 3]) as u8) << 1 } else { 0 } };
    let [a, b, c, d] = xy;
    let common = a & b & c & d;
    let differences = screen_difference(a, bound) | screen_difference(b, bound) | screen_difference(c, bound) | screen_difference(d, bound);
    if q.near == 0xF || (common | !(differences | a | b | c | d)) & 0x8000_8000 != 0 {
        return 0;
    }
    tris
}

/// One corner of a polygon being cut: its view position (half units), its
/// screen position, texture coordinates and colour.
#[derive(Copy, Clone, Default)]
struct Cut {
    v: [i32; 3],
    s: [i32; 2],
    uv: [i32; 2],
    rgb: [i32; 3],
}

impl Cut {
    /// The point `fraction` (Q16) of the way from `self` to `o`.
    fn toward(&self, o: &Cut, fraction: u32) -> Cut {
        let at = |a: i32, b: i32| attributed_clip::lerp_q16_i32_exact(a, b, fraction);
        Cut {
            v: [0, 1, 2].map(|i| at(self.v[i], o.v[i])),
            s: [0, 1].map(|i| at(self.s[i], o.s[i])),
            uv: [0, 1].map(|i| at(self.uv[i], o.uv[i])),
            rgb: [0, 1, 2].map(|i| at(self.rgb[i], o.rgb[i])),
        }
    }
}

/// A clip plane for the SDK's polygon clipper: the near plane in view space
/// (whose cut points are projected onto the screen at its depth), or one
/// side of the screen band in screen space, where the GPU maps texture and
/// colour affinely, so trimming there leaves what shows unchanged.
enum Plane {
    Near { cx: i32, cy: i32, proj: i32 },
    /// Keeps `sign * s[axis] <= limit`.
    Band { axis: usize, sign: i32, limit: i32 },
}

impl attributed_clip::AttributedClipPlane<Cut> for Plane {
    type Distance = i32;

    fn distance(&self, _: usize, c: &Cut) -> i32 {
        match *self {
            Plane::Near { .. } => c.v[2] - Z_NEAR as i32,
            Plane::Band { axis, sign, limit } => limit - sign * c.s[axis],
        }
    }

    fn inside(&self, d: i32) -> bool {
        d >= 0
    }

    fn intersection(&self, _: usize, a: &Cut, da: i32, _: usize, b: &Cut, db: i32) -> Cut {
        // Always from the end inside, so the polygons sharing an edge cut it
        // at the same point whichever way they visit it.
        let (f, g, df, dg) = if da >= 0 { (a, b, da, db) } else { (b, a, db, da) };
        let mut c = f.toward(g, attributed_clip::crossing_fraction_q16_i32(df, dg));
        if let Plane::Near { cx, cy, proj } = *self {
            const ZN: i32 = Z_NEAR as i32;
            c.v[2] = ZN;
            c.s = [cx + c.v[0] * proj / ZN, cy + c.v[1] * proj / ZN];
        }
        c
    }
}

/// Clips `src` (`n` corners) to `plane` into `dst`, returning the count. Out of
/// line: the clip pass calls it for five planes, and one copy keeps the image small.
#[inline(never)]
fn clip_into(src: &[Cut; 10], n: usize, dst: &mut [Cut; 10], plane: &Plane) -> usize {
    attributed_clip::clip_to_plane(&src[..n], dst, plane, attributed_clip::ClipTraversal::CurrentToNext).unwrap_or(0)
}

impl<'a> TrackRenderer<'a> {
    /// Draws what [`cut_check`] recorded, on the ordinary
    /// stack after the pass: each of the GPU's own triangles of a polygon
    /// (0 1 2, then 1 2 3 for a quad) is cut at the near plane in view space
    /// and, if still too large, trimmed to the screen band, then drawn as a
    /// fan of triangles. The GTE still holds the view's rotation, and the
    /// object placer the pass's camera.
    #[inline(never)]
    #[optimize(size)]
    fn clip_pass(&mut self, frame: &mut Frame) {
        // SAFETY: single-threaded; see CLIP_QUEUE.
        let queue = unsafe { &mut *ptr::addr_of_mut!(CLIP_QUEUE) };
        let count = core::mem::replace(&mut queue.1, 0);
        let bank = self.track.bank();
        for q in &queue.0[..count] {
            // SAFETY: the queue holds this frame's objects.
            let object = unsafe { &*q.object };
            let tris = skipped_triangles(q, port().bound);
            if tris == 0 {
                continue;
            }
            scene::load_translation(q.t);
            clip_polygon(frame, q.head, q.packet, tris, bank.vertices_of(object));
        }
    }
}

#[inline(always)]
fn clip_polygon(frame: &mut Frame, h: u32, out: *const u32, tris: u8, verts: &[Vertex]) {
    const ZN: i32 = Z_NEAR as i32;
    let quad = h & head::QUAD != 0;
    let (gouraud, textured) = (h & head::GOURAUD != 0, h & head::TEXTURED != 0);
    let n = if quad { 4 } else { 3 };
    let port = port();
    let (cx, cy, hw, hh, proj) = (port.w as i32 / 2, port.h as i32 / 2, port.w as i32 / 2, port.h as i32 / 2, port.proj as i32);
    let stride = 1 + gouraud as usize + textured as usize;
    // SAFETY: `out` is the polygon's whole retained GP0 packet.
    let word = |i: usize| unsafe { ptr::read(out.add(i)) };
    let mut corner = [Cut::default(); 4];
    let mut sides = 0xFu32;
    let mut far = true;
    let mut zsum = 0u32;
    for (i, w) in corner.iter_mut().enumerate().take(n) {
        let k = head::corner(h, i as u32) as usize;
        // SAFETY: the cooker bounds every corner by the part's vertex count.
        let vx = unsafe { verts.get_unchecked(k) };
        let v = scene::transform_vertex_scheduled(Vec3I16::new(vx.x, vx.y, vx.z));
        let (x, y, z) = (v.x, v.y, v.z);
        w.v = [x, y, z];
        if z >= ZN {
            w.s = [cx + psx_math::int32::mul_div_i32(x, proj, z), cy + psx_math::int32::mul_div_i32(y, proj, z)];
        }
        let colour = if gouraud && i > 0 { word(i * stride) } else { word(0) };
        w.rgb = [colour & 0xFF, colour >> 8 & 0xFF, colour >> 16 & 0xFF].map(|c| c as i32);
        if textured {
            let t = word(i * stride + 2);
            w.uv = [(t & 0xFF) as i32, (t >> 8 & 0xFF) as i32];
        }
        // Outside one side of the view for every corner: nothing shows.
        sides &= (x * proj > z * hw) as u32 | ((-x * proj > z * hw) as u32) << 1 | ((y * proj > z * hh) as u32) << 2 | ((-y * proj > z * hh) as u32) << 3;
        far &= z > Z_FAR as i32;
        zsum += z.clamp(ZN, Z_FAR as i32) as u32;
    }
    if sides != 0 || far {
        return;
    }
    let ot = ot_slot_tested(zsum / n as u32);
    // The packet: the polygon's command less the quad bit, its CLUT and page.
    let cmd = word(0) & 0xF700_0000;
    let (clut, page) = if textured { (word(2) & 0xFFFF_0000, word(stride + 2) & 0xFFFF_0000) } else { (0, 0) };
    let tri_words = 1 + 3 * (1 + textured as usize) + 2 * gouraud as usize;
    let near = Plane::Near { cx, cy, proj };
    let mut a = [Cut::default(); 10];
    let mut b = [Cut::default(); 10];
    for t in 0..n - 2 {
        if tris & (1 << t) == 0 {
            continue;
        }
        // The triangle, then each plane it crosses cut off (one it does
        // not cross would hand back the same corners in the same order).
        b[..3].copy_from_slice(&corner[t..t + 3]);
        let mut m = 3;
        if b[..3].iter().any(|c| c.v[2] < ZN) {
            a[..3].copy_from_slice(&b[..3]);
            m = clip_into(&a, 3, &mut b, &near);
        }
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for q in &b[..m] {
            (x0, y0, x1, y1) = (x0.min(q.s[0]), y0.min(q.s[1]), x1.max(q.s[0]), y1.max(q.s[1]));
        }
        if x1 < 0 || y1 < 0 || x0 >= port.w as i32 || y0 >= port.h as i32 {
            continue;
        }
        if x1 - x0 > PRIM_SPAN_X || y1 - y0 > PRIM_SPAN_Y || x0 < -1024 || y0 < -1024 || x1 > 1023 || y1 > 1023 {
            for plane in [
                Plane::Band { axis: 0, sign: 1, limit: cx + BAND_X },
                Plane::Band { axis: 0, sign: -1, limit: BAND_X - cx },
                Plane::Band { axis: 1, sign: 1, limit: cy + BAND_Y },
                Plane::Band { axis: 1, sign: -1, limit: BAND_Y - cy },
            ] {
                if b[..m].iter().any(|c| attributed_clip::AttributedClipPlane::distance(&plane, 0, c) < 0) {
                    a[..m].copy_from_slice(&b[..m]);
                    m = clip_into(&a, m, &mut b, &plane);
                }
            }
        }
        let poly = &b[..m];
        if poly.len() < 3 {
            continue;
        }
        if h & head::SINGLE_SIDED != 0 {
            // Facing the camera, on the cut outline (all of it in front).
            let mut area = 0;
            for (i, p) in poly.iter().enumerate() {
                let q = &poly[if i + 1 == poly.len() { 0 } else { i + 1 }];
                area += p.s[0] * q.s[1] - q.s[0] * p.s[1];
            }
            // A quad's second triangle (corners 1 2 3) winds the other way
            // round from its first: GPU quads take their corners in Z order.
            if (if t & 1 == 0 { area } else { -area }) <= 0 {
                continue;
            }
        }
        for k in 1..poly.len() - 1 {
            let fan = [&poly[0], &poly[k], &poly[k + 1]];
            let Some(o) = frame.packet_at(ot, tri_words) else {
                frame.stats.arena_full = true;
                return;
            };
            let mut at = 0;
            let mut put = |w: u32| {
                // SAFETY: packet_at reserved tri_words words.
                unsafe { ptr::write(o.add(at), w) };
                at += 1;
            };
            for (i, q) in fan.iter().enumerate() {
                let rgb = (q.rgb[0] as u32) | (q.rgb[1] as u32) << 8 | (q.rgb[2] as u32) << 16;
                if i == 0 {
                    put(cmd | rgb);
                } else if gouraud {
                    put(rgb);
                }
                put((q.s[0] as u16 as u32) | (q.s[1] as u16 as u32) << 16);
                if textured {
                    put((q.uv[0] as u32 & 0xFF) | (q.uv[1] as u32 & 0xFF) << 8 | [clut, page, 0][i]);
                }
            }
            frame.stats.prims += 1;
        }
    }
}

/// A billboard: a textured quad scaled by depth.
fn sprite<const SPLIT: bool>(frame: &mut Frame, s: &Sprite, proj: u16) {
    let p = OBJECT_PAD.xy(s.corner);
    let depth = OBJECT_PAD.z(s.corner);
    if depth < Z_NEAR || depth > Z_FAR {
        return;
    }
    // Depths are half scale: screen = world * H / (2 * sz).
    let proj = proj as u32;
    let scale = |world: u16| ((world as u32 * proj) / (2 * depth as u32)) as i32;
    let hw = scale(s.half_w);
    let h = scale(s.h);
    let (x, y) = (p as i16 as i32, (p as i32) >> 16);
    let (top, bottom) = if s.anchor_top == 0 { (y - h, y) } else { (y, y + h) };
    // No pixels survive outside the view. Keep the split path's own
    // viewport and the GPU's original clipping for partial intersections.
    if !SPLIT && (x + hw <= 0 || x - hw >= SCREEN_W as i32 || bottom <= 0 || top >= SCREEN_H as i32) {
        return;
    }
    let z = ot_slot(depth as u32);
    let w = s.words;
    if 2 * hw > PRIM_SPAN_X || h > PRIM_SPAN_Y {
        // SAFETY: single-threaded; only sprite_cut reads it.
        unsafe { *ptr::addr_of_mut!(CUT_SPANS) = s.spans & !wo_format::TRIM_FLAG };
        sprite_cut(frame, z, &w, [x - hw, top, x + hw, bottom]);
        return;
    }
    let mut w = mip_level(s, w, hw, h);
    let (mut left, mut right) = (x - hw, x + hw);
    if s.spans & wo_format::TRIM_FLAG != 0
        && (wo_format::TRIM_FIRST..wo_format::TRIM_END).contains(&(hw as usize))
        && w[1] == s.words[1] && w[2] == s.words[2]
        && left >= -1024 && right <= 1023
    {
        // The cooker checked every column at this projected width. Only
        // the base image has this table. Never apply it to a smaller mip.
        let i = (s.spans & !wo_format::TRIM_FLAG) as usize;
        let at = i.wrapping_sub(1 + 2 * (wo_format::TRIM_END - hw as usize));
        // SAFETY: set_spans installed this track's live table. A bad
        // index, including underflow, falls back to the original quad.
        let (table, len) = unsafe { *ptr::addr_of!(SPANS) };
        if at < len.saturating_sub(1) {
            let [[l, r], [u, v]] = unsafe { [*table.add(at), *table.add(at + 1)] };
            left += l as i32;
            right -= r as i32;
            w[1] += u as u32;
            w[2] -= v as u32;
            w[3] += u as u32;
            w[4] -= v as u32;
        }
    }
    let xy = |x: i32, y: i32| (x.clamp(-1024, 1023) as u16 as u32) | (y.clamp(-1024, 1023) as u16 as u32) << 16;
    frame.packet(z, &[w[0], xy(left, top), w[1], xy(right, top), w[2], xy(left, bottom), w[3], xy(right, bottom), w[4]]);
    frame.stats.prims += 1;
}

/// The billboard's UV words for the texture copy that suits its drawn size
/// (`hw` half width and `h` height in pixels): level 1 (half size) from 1.5
/// texels a pixel on either axis, level 2 (quarter) from 3. Fixed thresholds
/// on the drawn size alone, so a billboard changes level only as its
/// distance crosses one.
#[inline(always)]
fn mip_level(s: &Sprite, mut w: [u32; 5], hw: i32, h: i32) -> [u32; 5] {
    let sw = (w[2] & 0xFF).wrapping_sub(w[1] & 0xFF) + 1;
    let sh = (w[3] >> 8 & 0xFF).wrapping_sub(w[1] >> 8 & 0xFF) + 1;
    let (dw, dh) = ((2 * hw).max(0) as u32, h.max(0) as u32);
    let level = if sw >= 3 * dw || sh >= 3 * dh {
        2
    } else if 2 * sw >= 3 * dw || 2 * sh >= 3 * dh {
        1
    } else {
        return w;
    };
    let m = s.mips[level - 1];
    if m == 0 {
        return w;
    }
    let base = m & 0xFFFF;
    let mw = (sw + (1 << level) - 1) >> level;
    let mh = (sh + (1 << level) - 1) >> level;
    w[1] = base | (w[1] & 0xFFFF_0000);
    w[2] = (base + mw - 1) | (m & 0xFFFF_0000);
    w[3] = base + ((mh - 1) << 8);
    w[4] = base + (mw - 1) + ((mh - 1) << 8);
    w
}

/// The track's billboard texel spans ([`wo_format::Sprite::spans`]).
static mut SPANS: (*const [u8; 2], usize) = (ptr::null(), 0);
/// The span table entry (one more than its first row; 0 for none) of the
/// billboard [`sprite_cut`] is cutting.
static mut CUT_SPANS: u16 = 0;
/// The cut billboard, for [`see_through`]: its left, right, top and bottom,
/// their texture coordinates (u at left and right, v at top and bottom),
/// and the uncut billboard's first UV word (its texture's top left).
static mut CUT: [i32; 9] = [0; 9];

/// Whether every texel the cut billboard in [`CUT`] would draw on screen is
/// transparent, so it draws nothing: a near tree's see-through margin can
/// cover the screen. Out of line and argument free: [`sprite_cut`] runs on
/// the passes' small scratchpad stacks.
#[inline(never)]
fn see_through() -> bool {
    // SAFETY: single-threaded; set before the call.
    let (at, c, (table, len)) = unsafe { (*ptr::addr_of!(CUT_SPANS) as usize, &*ptr::addr_of!(CUT), *ptr::addr_of!(SPANS)) };
    if at == 0 {
        return false;
    }
    let port = port();
    let Some((u_lo, u_hi)) = texel_range(c[0], c[1], c[4], c[5], port.w as i32, c[8] & 0xFF) else { return true };
    let Some((v_lo, v_hi)) = texel_range(c[2], c[3], c[6], c[7], port.h as i32, c[8] >> 8 & 0xFF) else { return true };
    let mut band = v_lo.max(0) as usize / wo_format::SPAN_BAND;
    while band <= v_hi as usize / wo_format::SPAN_BAND {
        let i = at - 1 + band;
        if i >= len {
            return false;
        }
        // SAFETY: i is within the track's span table (SPANS).
        let [a, b] = unsafe { *table.add(i) };
        if a <= b && a as i32 <= u_hi && b as i32 >= u_lo {
            return false;
        }
        band += 1;
    }
    true
}

/// One axis of [`see_through`]: the cut billboard's span `lo..hi` (texture
/// `t0..t1`), its part on a screen `size` pixels long, and the texels the GPU
/// maps that part to relative to the texture's `origin` (its affine mapping
/// of the cut corners' coordinates, give or take its rounding: two texels of
/// margin, within the corners' own). None when no part is on screen.
#[inline(always)]
fn texel_range(lo: i32, hi: i32, t0: i32, t1: i32, size: i32, origin: i32) -> Option<(i32, i32)> {
    let (a, b) = (lo.max(0), hi.min(size - 1));
    if a > b {
        return None;
    }
    // At most 255 texels across at most 1,000 pixels: no overflow.
    let (ta, tb) = (t0 + (t1 - t0) * (a - lo) / (hi - lo), t0 + (t1 - t0) * (b - lo) / (hi - lo));
    Some(((ta.min(tb) - 2).max(t0.min(t1)) - origin, (ta.max(tb) + 2).min(t0.max(t1)) - origin))
}

/// Points [`see_through`] at the track's billboard texel spans.
fn set_spans(track: &Track) {
    // SAFETY: single-threaded; the track outlives its renderers.
    unsafe { *ptr::addr_of_mut!(SPANS) = (track.spans.as_ptr(), track.spans.len()) };
}

/// One axis of [`sprite_cut`]: the span `lo..hi` (texture `t0..t1`) kept
/// within `band` of `centre`, and its texture coordinates.
#[inline(always)]
fn cut_axis(lo: i32, hi: i32, t0: u32, t1: u32, centre: i32, band: i32) -> (i32, i32, u32, u32) {
    let (a, b) = (centre - band, centre + band);
    let span = (hi - lo).max(1);
    let at = |p: i32| (t0 as i32 + psx_math::int32::mul_div_i32(t1 as i32 - t0 as i32, p - lo, span)) as u32 & 0xFF;
    let (l, tl) = if lo < a { (a, at(a)) } else { (lo, t0) };
    let (h, th) = if hi > b { (b, at(b)) } else { (hi, t1) };
    (l, h, tl, th)
}

/// A billboard too large for the GPU (`r` its left, top, right and bottom):
/// the part inside the band around the view's centre, its texture
/// coordinates cut with it. Runs on the passes' small scratchpad stacks, so
/// it keeps to registers and writes the packet in place.
#[inline(never)]
#[optimize(size)]
fn sprite_cut(frame: &mut Frame, z: usize, w: &[u32; 5], r: [i32; 4]) {
    let port = port();
    let (x0, x1, u0, u1) = cut_axis(r[0], r[2], w[1] & 0xFF, w[2] & 0xFF, port.w as i32 / 2, BAND_X);
    let (y0, y1, v0, v1) = cut_axis(r[1], r[3], w[1] >> 8 & 0xFF, w[3] >> 8 & 0xFF, port.h as i32 / 2, BAND_Y);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    // SAFETY: single-threaded; see CUT.
    unsafe { *ptr::addr_of_mut!(CUT) = [x0, x1, y0, y1, u0 as i32, u1 as i32, v0 as i32, v1 as i32, w[1] as i32] };
    if see_through() {
        return;
    }
    let Some(o) = frame.packet_at(z, 9) else { return };
    let xy = |x: i32, y: i32| (x as u16 as u32) | (y as u16 as u32) << 16;
    // SAFETY: packet_at reserved the nine words.
    unsafe {
        ptr::write(o, w[0]);
        ptr::write(o.add(1), xy(x0, y0));
        ptr::write(o.add(2), u0 | v0 << 8 | (w[1] & 0xFFFF_0000));
        ptr::write(o.add(3), xy(x1, y0));
        ptr::write(o.add(4), u1 | v0 << 8 | (w[2] & 0xFFFF_0000));
        ptr::write(o.add(5), xy(x0, y1));
        ptr::write(o.add(6), u0 | v1 << 8);
        ptr::write(o.add(7), xy(x1, y1));
        ptr::write(o.add(8), u1 | v1 << 8);
    }
    frame.stats.prims += 1;
}

/// Fades the colour to black between FOG_START and Z_FAR.
fn fog(color: u32, z: u16) -> u32 {
    if z <= FOG_START {
        return color;
    }
    let keep = (Z_FAR.saturating_sub(z) as u32 * 256) / (Z_FAR - FOG_START) as u32;
    // Red and blue in one product: keep is under 256, so each 16-bit lane's
    // product (at most 255 * 255) stays in its lane, and each channel comes
    // out as (c * keep) >> 8, as three products would give.
    let rb = ((color & 0x00ff_00ff) * keep >> 8) & 0x00ff_00ff;
    let g = ((color & 0x0000_ff00) * keep >> 8) & 0x0000_ff00;
    rb | g
}

/// A flat-shaded textured quad (GP0 2Ch) with corners in GPU order.
#[inline(always)]
fn quad(frame: &mut Frame, used: &mut usize, quads: &mut u16, p: [u32; 4], zsum: u32, slot: &Slot, color: u32) {
    // Two aligned reads cover the entire slot. UV components never exceed
    // 224, so the +31 cell edges cannot carry between packed components.
    let pages = unsafe { ptr::read_volatile(slot as *const Slot as *const u32) };
    let uv = unsafe { ptr::read_volatile((slot as *const Slot as *const u32).add(1)) } & 0xffff;
    let z = ot_slot_tested(zsum >> 2);
    if *used + 10 > ARENA_WORDS { frame.stats.arena_full = true; return; }
    let tag = unsafe { frame.arena.as_mut_ptr().add(*used) };
    *used += 10;
    // SAFETY: reserve made room for all nine GPU words after the tag.
    unsafe {
        ptr::write(tag.add(1), packet::FLAT_TEXTURED_QUAD | color);
        ptr::write(tag.add(2), p[0]);
        ptr::write(tag.add(3), uv | (pages << 16));
        ptr::write(tag.add(4), p[1]);
        ptr::write(tag.add(5), (uv + 31) | (pages & 0xffff_0000));
        ptr::write(tag.add(6), p[2]);
        ptr::write(tag.add(7), uv + (31 << 8));
        ptr::write(tag.add(8), p[3]);
        ptr::write(tag.add(9), uv + (31 << 8) + 31);
    }
    frame.link(z, tag, 9);
    *quads += 1;
}

#[cfg(test)]
mod fog_tests {
    use super::*;

    /// The paired product gives every channel exactly what one product per channel gives,
    /// at every depth the fog covers and past it, with the other lanes full and empty.
    #[test]
    fn fog_matches_one_product_per_channel() {
        let reference = |color: u32, z: u16| {
            if z <= FOG_START {
                return color;
            }
            let keep = (Z_FAR.saturating_sub(z) as u32 * 256) / (Z_FAR - FOG_START) as u32;
            let ch = |shift: u32| (((color >> shift) & 0xFF) * keep >> 8) << shift;
            ch(0) | ch(8) | ch(16)
        };
        for z in (FOG_START - 2..=Z_FAR + 2).step_by(7) {
            for c in 0..256u32 {
                for other in [0u32, 255] {
                    for color in [c | other << 8 | other << 16, other | c << 8 | other << 16, other | other << 8 | c << 16] {
                        assert_eq!(fog(color, z), reference(color, z), "{color:06x} at {z}");
                    }
                }
            }
        }
    }
}
