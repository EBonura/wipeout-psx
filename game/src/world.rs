//! The track as the simulation sees it: sections, and faces as world-space
//! quads in the original vertex order.

use core::cell::Cell;
use wo_format::{face_flags, Face, Section, Track};

use crate::fx::{self, V3};
use crate::psx;

/// A section where the road splits or joins.
const JUNCTION: u16 = wo_format::section_flags::JUNCTION_START | wo_format::section_flags::JUNCTION_END;

/// Where the cooker put original vertex `k` of a face (texture order is
/// the original order permuted; each permutation is its own inverse).
const ORDER: [[usize; 4]; 2] = [[1, 0, 2, 3], [0, 1, 3, 2]];

#[derive(Copy, Clone)]
pub struct World<'a> {
    pub track: &'a Track<'a>,
    /// Sections on the main path (the original's `NoOfMainSections`): a
    /// lap's length in race progress.
    pub main_sections: u16,
}

#[cfg(test)]
pub(crate) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Each section's first track-base face, found once per race: the ships
/// look it up several times a step.
static mut BASE_FACES: [u16; crate::sizes::SECTIONS_MAX] = [0; crate::sizes::SECTIONS_MAX];

impl<'a> World<'a> {
    /// The race's view of `track`; fills the per-section tables.
    pub fn new<const SPLIT: bool>(track: &'a Track<'a>) -> Self {
        let mut main = 1u16;
        let mut s = track.sections[0].next;
        while s != 0 && (main as usize) < track.sections.len() {
            main += 1;
            s = track.sections[s as usize].next;
        }
        let w = Self { track, main_sections: main };
        assert!(track.sections.len() <= crate::sizes::SECTIONS_MAX);
        // SAFETY: serial; written only here, before the race reads it.
        let faces = unsafe { &mut *core::ptr::addr_of_mut!(BASE_FACES) };
        for s in 0..track.sections.len() {
            faces[s] = w.find_base_face(s as u16);
        }
        w
    }

    pub fn section(&self, i: u16) -> &'a Section {
        &self.track.sections[i as usize]
    }

    pub fn center(&self, i: u16) -> V3 {
        self.section(i).center
    }

    pub fn next(&self, i: u16) -> u16 {
        self.section(i).next
    }

    pub fn prev(&self, i: u16) -> u16 {
        self.section(i).prev
    }

    pub fn face(&self, i: u16) -> &'a Face {
        &self.track.faces[i as usize]
    }

    /// Original vertex `k` (0..4) of face `f`, which belongs to section `s`,
    /// in world units.
    pub fn vertex(&self, s: u16, f: u16, k: usize) -> V3 {
        let section = self.section(s);
        let face = self.face(f);
        let order = &ORDER[(face.flags & face_flags::FLIP_TEXTURE != 0) as usize];
        let v = &self.track.vertices[section.vertex_start as usize + face.corners[order[k]] as usize];
        let o = wo_format::section_origin(section.center);
        [o[0] + v.x as i32, o[1] + v.y as i32, o[2] + v.z as i32]
    }

    /// The face's normal (Q12).
    pub fn normal(&self, f: u16) -> V3 {
        self.face(f).normal.map(|c| c as i32)
    }

    /// The section's first track-base face; the one after it is the base's
    /// other half, the one before a wall.
    #[inline]
    pub fn base_face(&self, s: u16) -> u16 {
        // SAFETY: filled by World::new for this track; only read after.
        unsafe { (*core::ptr::addr_of!(BASE_FACES))[s as usize] }
    }

    fn find_base_face(&self, s: u16) -> u16 {
        let section = self.section(s);
        let mut f = section.face_start;
        let end = section.face_start + section.face_count;
        while f + 1 < end && self.face(f).flags & face_flags::TRACK_BASE == 0 {
            f += 1;
        }
        f
    }

    /// Nearest section to `pos` (world units), as the original's
    /// `SectionSearch` (`flat`, the vertical difference quartered) and
    /// `FindNearestSection` find it: from three behind `from` to three
    /// ahead, then six down the last junction seen, by the 32-bit squared
    /// distance (which wraps far away, as the original's does), the first
    /// strictly nearest winning. Also returns that distance (`SquareRoot0`).
    #[inline(never)]
    pub fn nearest_section(&self, pos: V3, from: u16, flat: bool) -> (u16, i32) {
        let square = |s: u16| {
            let c = self.center(s);
            let d = [pos[0].wrapping_sub(c[0]), pos[1].wrapping_sub(c[1]), pos[2].wrapping_sub(c[2])];
            let dy = if flat { d[1] >> 2 } else { d[1] };
            d[0].wrapping_mul(d[0]).wrapping_add(dy.wrapping_mul(dy)).wrapping_add(d[2].wrapping_mul(d[2]))
        };
        let mut s = from;
        for _ in 0..3 {
            s = self.prev(s);
        }
        let mut best = (s, square(s));
        let mut junction = self.section(s).junction;
        for _ in 0..6 {
            s = self.next(s);
            let j = self.section(s).junction;
            if j != wo_format::NO_SECTION {
                junction = j;
            }
            let q = square(s);
            if q < best.1 {
                best = (s, q);
            }
        }
        if junction != wo_format::NO_SECTION {
            let forward = self.section(junction).flags & wo_format::section_flags::JUNCTION_START != 0;
            let mut s = junction;
            for _ in 0..6 {
                let q = square(s);
                if q < best.1 {
                    best = (s, q);
                }
                s = if forward { self.next(s) } else { self.prev(s) };
            }
        }
        (best.0, psx::sqrt0(best.1))
    }
}

impl World<'_> {
    /// The base face under a shadow corner `p` of a ship in section `s`
    /// hovering over half `side` (0 the first base face, 1 the other): the
    /// first of that half, the section's other half, then the next and the
    /// previous section's halves whose outline holds `p` dropped onto the
    /// face's plane (tested in x and z), else the one it lies least outside.
    /// Returns the section, the face and `p` dropped onto that face.
    #[inline(never)]
    pub fn face_under(&self, s: u16, side: u16, p: V3) -> (u16, u16, V3) {
        let base = self.base_face(s);
        let (next, prev) = (self.next(s), self.prev(s));
        let (nb, pb) = (self.base_face(next), self.base_face(prev));
        let candidates = [(s, base + side), (s, base + 1 - side), (next, nb), (next, nb + 1), (prev, pb), (prev, pb + 1)];
        self.under(&candidates, p)
    }

    /// The road under a ship's shadow corners, each dropped onto its face:
    /// what `face_under` finds, reached by walking. Each corner starts from
    /// the half section it was over last (`last`, NO_SECTION for none), which
    /// it stays over for several frames, and steps across the edges it has
    /// passed. Beyond the road's outer edge it keeps that half's plane. The
    /// search runs only where the walk does not settle (a junction, a drop).
    #[inline(always)]
    pub fn corners_under<const N: usize>(&self, s: u16, side: u16, ps: [V3; N], last: &[Cell<(u16, u16)>; N]) -> [V3; N] {
        let mut held = (wo_format::NO_SECTION, 0);
        let mut rim = [[0; 3]; 4];
        let mut normal = [0; 3];
        let mut out = ps;
        let own = self.section(s);
        'corner: for k in 0..N {
            let p = ps[k];
            let mut at = last[k].get();
            if at.0 == wo_format::NO_SECTION {
                at = (s, side);
            }
            for _ in 0..4 {
                if at != held {
                    held = at;
                    let face = self.base_face(at.0) + at.1;
                    rim = self.rim(at.0, face);
                    normal = self.normal(face);
                }
                let h = height(p, rim[1], normal);
                if h.abs() > 512 {
                    break;
                }
                let q = fx::sub(p, fx::scale(normal, h, 12));
                // On every circuit a base face's outline runs the same way
                // round: its front edge, the edge the halves share (first
                // half) or the outer one, the back edge, then the other side.
                let past = |a: V3, b: V3| {
                    (b[0] - a[0]).wrapping_mul(q[2] - a[2]).wrapping_sub((b[2] - a[2]).wrapping_mul(q[0] - a[0])) > 0
                };
                if past(rim[0], rim[1]) {
                    at.0 = self.next(at.0);
                } else if past(rim[2], rim[3]) {
                    at.0 = self.prev(at.0);
                } else if if at.1 == 0 { past(rim[1], rim[2]) } else { past(rim[3], rim[0]) } {
                    at.1 ^= 1;
                } else {
                    // On the ship's own stretch of road, or it took another
                    // branch than the ship did.
                    if at.0 != s && at.0 != own.next && at.0 != own.prev {
                        break;
                    }
                    // Past the outer edge where the road widens into a branch.
                    let beyond = if at.1 == 0 { past(rim[3], rim[0]) } else { past(rim[1], rim[2]) };
                    if beyond && self.section(at.0).flags & JUNCTION != 0 {
                        break;
                    }
                    last[k].set(at);
                    out[k] = q;
                    continue 'corner;
                }
            }
            last[k].set((wo_format::NO_SECTION, 0));
            out[k] = self.face_under(s, side, p).2;
        }
        out
    }

    /// The search of `face_under`.
    #[inline(always)]
    fn under(&self, candidates: &[(u16, u16); 6], p: V3) -> (u16, u16, V3) {
        // A ship floats about 256 above the road: a face that far below takes
        // the corner at once. Past a crest a corner can be over two outlines,
        // one far below it: the nearest wins. Each candidate's drop and edge
        // cross products are kept for the fallback below, its outline read
        // again there: the six took more stack than a shadow has.
        let mut tests = [([0i32; 3], [0i32; 4]); 6];
        let mut found: Option<(usize, i32)> = None;
        for i in 0..6 {
            let (sec, face) = candidates[i];
            let rim = self.rim(sec, face);
            let (h, q, cross) = drop_on(&rim, self.normal(face), p);
            if within(&cross) {
                if h.abs() <= 512 {
                    return (sec, face, q);
                }
                if found.is_none_or(|f| h.abs() < f.1) {
                    found = Some((i, h.abs()));
                }
            }
            tests[i] = (q, cross);
        }
        if let Some((i, _)) = found {
            return (candidates[i].0, candidates[i].1, tests[i].0);
        }
        // Past every outline (an edge, a gap): the face whose worst edge it
        // is least beyond, in units along that edge's normal (roughly). Every
        // candidate here has cross products of both signs, so its worst edge
        // is one the point is outside of: only those need the division.
        let mut best = (candidates[0].0, candidates[0].1, p, i32::MIN);
        for i in 0..6 {
            let (q, cross) = tests[i];
            let rim = self.rim(candidates[i].0, candidates[i].1);
            // The rim's winding: which sign of the cross products is inside.
            let (e0, e1) = (fx::sub(rim[1], rim[0]), fx::sub(rim[2], rim[1]));
            let inward = if e0[0].wrapping_mul(e1[2]).wrapping_sub(e0[2].wrapping_mul(e1[0])) >= 0 { 1 } else { -1 };
            let mut margin = i32::MAX;
            for k in 0..4 {
                let c = inward * cross[k];
                if c < 0 {
                    let (a, b) = (rim[k], rim[(k + 1) & 3]);
                    let reach = (b[0] - a[0]).abs() + (b[2] - a[2]).abs();
                    margin = margin.min(c / reach.max(1));
                }
            }
            if margin > best.3 {
                best = (candidates[i].0, candidates[i].1, q, margin);
            }
        }
        (best.0, best.1, best.2)
    }

    /// The face's corners in order round its outline (the original's vertex
    /// order is 1, 0, 3, 2): `vertex(sec, face, k)` for k = 1, 0, 3, 2, with
    /// the section and face read once.
    #[inline(always)]
    fn rim(&self, sec: u16, f: u16) -> [V3; 4] {
        let section = self.section(sec);
        let face = self.face(f);
        let order = &ORDER[(face.flags & face_flags::FLIP_TEXTURE != 0) as usize];
        let vs = &self.track.vertices[section.vertex_start as usize..];
        let o = wo_format::section_origin(section.center);
        [1, 0, 3, 2].map(|k| {
            let v = &vs[face.corners[order[k]] as usize];
            [o[0] + v.x as i32, o[1] + v.y as i32, o[2] + v.z as i32]
        })
    }
}

/// `p` dropped onto the plane of a face of outline `rim` and normal `n`: its
/// height, the point, and which side of each edge it falls (in x and z).
#[inline(always)]
fn drop_on(rim: &[V3; 4], n: V3, p: V3) -> (i32, V3, [i32; 4]) {
    // rim[1] is the face's vertex 0.
    let h = height(p, rim[1], n);
    let q = fx::sub(p, fx::scale(n, h, 12));
    let mut cross = [0i32; 4];
    for k in 0..4 {
        let (a, b) = (rim[k], rim[(k + 1) & 3]);
        let (ex, ez) = (b[0] - a[0], b[2] - a[2]);
        cross[k] = ex.wrapping_mul(q[2] - a[2]).wrapping_sub(ez.wrapping_mul(q[0] - a[0]));
    }
    (h, q, cross)
}

/// Whether the edge tests all fall on one side: inside, either winding.
#[inline(always)]
fn within(cross: &[i32; 4]) -> bool {
    cross.iter().all(|&x| x >= 0) || cross.iter().all(|&x| x <= 0)
}

/// Signed distance of `p` from the plane through `on` with unit normal `n`.
pub fn height(p: V3, on: V3, n: V3) -> i32 {
    fx::dot_unit(fx::sub(p, on), n)
}

/// `p` projected onto the line through `a` and `b`.
pub fn project_to_ray(p: V3, a: V3, b: V3) -> V3 {
    project_with_ray(p, a, fx::normalize(fx::sub(b, a)))
}

/// `p` projected onto the line through `a` along the unit `ray`.
#[inline]
pub fn project_with_ray(p: V3, a: V3, ray: V3) -> V3 {
    let along = fx::dot_unit(fx::sub(p, a), ray);
    fx::add(a, fx::scale(ray, along, 12))
}
