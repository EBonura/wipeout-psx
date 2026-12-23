//! `journey-drive shadow TRACK.wot...`: where a ship's shadow lands against
//! the road under it, for three ways of choosing the plane the shadow's
//! corners are dropped onto.
//!
//! - `left`: the section's first base face, always (the shipping build).
//! - `side`: the base face of the half the ship hovers over, as the
//!   suspension picks it (the prototype).
//! - `corner`: each corner dropped onto the half that corner is over, by the
//!   same side test applied at the corner.
//!
//! Every section is swept with a ship placed at several points across and
//! along the road, at hover height above the face under it, pointing along
//! the track and yawed either side. The shadow's corners are computed with
//! the game's own integer helpers (`world::height`, `fx`), as
//! `Race::shadow` does, then measured against the face actually under each
//! dropped corner, found among the base faces of the nearby sections. A
//! corner more than a threshold above or below that face is a wrong-plane
//! case. Host-only measurement: nothing here runs on the console.

use std::fmt::Write as _;

use crate::fx::{self, V3};
use crate::world::{self, World};

/// Hover height used for the sweep, world units (the ships float about
/// this far above the road).
const HOVER: f64 = 256.0;
/// Shadow corner offsets, (forward, right), as `Race::shadow`.
const CORNERS: [(i32, i32); 3] = [(-384, -256), (-384, 256), (384, 0)];
/// Thresholds reported, world units.
const THRESHOLDS: [f64; 3] = [8.0, 16.0, 32.0];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Method {
    Left,
    Side,
    Corner,
    Local,
    Under,
}

const METHODS: [Method; 5] = [Method::Left, Method::Side, Method::Corner, Method::Local, Method::Under];
const M: usize = METHODS.len();

/// The furthest a corner landed from the ship's own dropped point, which
/// `race::SHADOW_SPAN` must cover.
static SPAN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

type F3 = [f64; 3];

fn f(v: V3) -> F3 {
    v.map(|c| c as f64)
}
fn sub3(a: F3, b: F3) -> F3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add3(a: F3, b: F3) -> F3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn mul3(a: F3, k: f64) -> F3 {
    a.map(|c| c * k)
}
fn dot3(a: F3, b: F3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross3(a: F3, b: F3) -> F3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit3(a: F3) -> F3 {
    let l = dot3(a, a).sqrt();
    if l == 0.0 { a } else { mul3(a, 1.0 / l) }
}

/// The guest's side rule (`Ship::update`): left when the section centre lies
/// along the base face's vertex 1 to vertex 0 edge from `p`.
fn left_of(w: &World, s: u16, p: V3) -> bool {
    let base = w.base_face(s);
    let to_face = fx::sub(w.vertex(s, base, 0), w.vertex(s, base, 1));
    let toward = fx::sub(w.center(s), p);
    let d = toward[0] as i64 * to_face[0] as i64
        + toward[1] as i64 * to_face[1] as i64
        + toward[2] as i64 * to_face[2] as i64;
    d > 0
}

/// A face's four corners in world units.
fn quad(w: &World, s: u16, face: u16) -> [F3; 4] {
    [1, 0, 3, 2].map(|k| f(w.vertex(s, face, k)))
}

/// Whether `p`, projected along the face normal, lies inside the quad
/// (corners in perimeter order, either winding), with `slack` units of edge
/// tolerance.
fn inside(q: &[F3; 4], n: F3, p: F3, slack: f64) -> bool {
    let mut pos = false;
    let mut neg = false;
    for k in 0..4 {
        let a = q[k];
        let b = q[(k + 1) % 4];
        let e = sub3(b, a);
        let len = dot3(e, e).sqrt().max(1.0);
        // Signed distance of p from the edge line, in the face plane.
        let side = dot3(cross3(e, sub3(p, a)), n) / len;
        if side > slack {
            pos = true;
        }
        if side < -slack {
            neg = true;
        }
    }
    !(pos && neg)
}

/// The base face under `p` among the sections around `s` (two either side,
/// following next/prev, so an overpass elsewhere on the lap is not taken):
/// (section, face, signed height of `p` above it along its normal).
fn truth(w: &World, s: u16, p: F3) -> Option<(u16, u16, f64)> {
    let mut sections = vec![s];
    let (mut a, mut b) = (s, s);
    for _ in 0..2 {
        a = w.next(a);
        b = w.prev(b);
        sections.push(a);
        sections.push(b);
    }
    let mut best: Option<(u16, u16, f64)> = None;
    for &sec in &sections {
        let base = w.base_face(sec);
        for face in [base, base + 1] {
            let q = quad(w, sec, face);
            let n = unit3(f(w.normal(face)));
            if !inside(&q, n, p, 1.0) {
                continue;
            }
            let h = dot3(sub3(p, q[0]), n);
            if best.is_none_or(|(_, _, bh)| h.abs() < bh.abs()) {
                best = Some((sec, face, h));
            }
        }
    }
    best
}

/// The section a point is over along the track: the ship's, or the next or
/// previous one when the point is past the halfway mark between centres.
fn local_section(w: &World, s: u16, p: V3) -> u16 {
    let c = w.center(s);
    let d = fx::sub(p, c);
    let ahead = fx::sub(w.center(w.next(s)), c);
    let behind = fx::sub(c, w.center(w.prev(s)));
    let dot = |a: V3, b: V3| a[0] as i64 * b[0] as i64 + a[1] as i64 * b[1] as i64 + a[2] as i64 * b[2] as i64;
    if 2 * dot(d, ahead) > dot(ahead, ahead) {
        w.next(s)
    } else if -2 * dot(d, behind) > dot(behind, behind) {
        w.prev(s)
    } else {
        s
    }
}

/// The guest's drop of `p` onto the plane of `face` (section `s`).
fn drop(w: &World, s: u16, face: u16, p: V3) -> V3 {
    let n = w.normal(face);
    let on = w.vertex(s, face, 0);
    fx::sub(p, fx::scale(n, world::height(p, on, n), 12))
}

#[derive(Default)]
struct Tally {
    corners: u64,
    off_road: u64,
    wrong: [u64; THRESHOLDS.len()],
    worst: f64,
    worst_at: String,
}

/// One sweep sample's three corner errors under each method, or None for a
/// corner with no base face under it.
struct Sample {
    section: u16,
    across: f64,
    seam: f64,
    bank_deg: f64,
    err: [[Option<f64>; 3]; M],
    crest_deg: f64,
}

fn sweep(w: &World) -> Vec<Sample> {
    let n_sections = w.track.sections.len() as u16;
    let mut out = Vec::new();
    let held: [std::cell::Cell<(u16, u16)>; 3] = [const { std::cell::Cell::new((wo_format::NO_SECTION, 0)) }; 3];
    for s in 0..n_sections {
        let base = w.base_face(s);
        let nl = unit3(f(w.normal(base)));
        let nr = unit3(f(w.normal(base + 1)));
        let bank_deg = dot3(nl, nr).clamp(-1.0, 1.0).acos().to_degrees();
        let nb = w.base_face(w.next(s));
        let nn = unit3(add3(f(w.normal(nb)), f(w.normal(nb + 1))));
        let crest_deg = dot3(unit3(add3(nl, nr)), nn).clamp(-1.0, 1.0).acos().to_degrees();
        let c = f(w.center(s));
        let along = sub3(f(w.center(w.next(s))), c);
        let up = unit3(add3(nl, nr));
        let fwd0 = unit3(sub3(along, mul3(up, dot3(along, up))));
        let right0 = unit3(cross3(up, fwd0));
        // The road's extent across, from the base faces' corners.
        let corners: Vec<F3> = quad(w, s, base).into_iter().chain(quad(w, s, base + 1)).collect();
        let lo = corners.iter().map(|v| dot3(sub3(*v, c), right0)).fold(f64::MAX, f64::min);
        let hi = corners.iter().map(|v| dot3(sub3(*v, c), right0)).fold(f64::MIN, f64::max);
        // The seam: the edge both halves share, as a lateral coordinate.
        let ql = quad(w, s, base);
        let qr = quad(w, s, base + 1);
        let shared: Vec<F3> = ql
            .iter()
            .filter(|a| qr.iter().any(|b| dot3(sub3(**a, *b), sub3(**a, *b)) < 4.0))
            .copied()
            .collect();
        let seam = if shared.is_empty() {
            (lo + hi) / 2.0
        } else {
            shared.iter().map(|v| dot3(sub3(*v, c), right0)).sum::<f64>() / shared.len() as f64
        };
        for t in [0.25, 0.5, 0.75] {
            for i in 0..=16 {
                let u = lo + 256.0 + (hi - lo - 512.0) * i as f64 / 16.0;
                if hi - lo < 600.0 {
                    continue;
                }
                let ground = add3(add3(c, mul3(along, t)), mul3(right0, u));
                // Onto the face under it, then up by the hover height.
                let Some((ts, tf, h)) = truth(w, s, ground) else { continue };
                let tn = unit3(f(w.normal(tf)));
                let _ = ts;
                // Up is against the stored normal's sense when the normal
                // points down (PS1 y down): hover on the side the section
                // centre's ships use, which is the normal's negative.
                let on_road = sub3(ground, mul3(tn, h));
                for yaw in [-20.0f64, 0.0, 20.0] {
                    let (sy, cy) = yaw.to_radians().sin_cos();
                    let fwd = add3(mul3(fwd0, cy), mul3(right0, sy));
                    let right = add3(mul3(right0, cy), mul3(fwd0, -sy));
                    let pos = add3(on_road, mul3(tn, HOVER));
                    let posi = pos.map(|v| v.round() as i32);
                    let fwdi = fwd.map(|v| (v * 4096.0).round() as i32);
                    let righti = right.map(|v| (v * 4096.0).round() as i32);
                    let at = |fo: i32, ro: i32| fx::add(fx::add(posi, fx::scale(fwdi, fo, 12)), fx::scale(righti, ro, 12));
                    let ship_left = left_of(w, s, posi);
                    let mut err = [[None; 3]; M];
                    for (m, method) in METHODS.iter().enumerate() {
                        for (k, &(fo, ro)) in CORNERS.iter().enumerate() {
                            let p = at(fo, ro);
                            let face = match method {
                                Method::Left => base,
                                Method::Side => base + (!ship_left) as u16,
                                Method::Corner => base + (!left_of(w, s, p)) as u16,
                                Method::Under => {
                                    let (us, uf, _) = w.face_under(s, (!ship_left) as u16, p);
                                    // As the game does, from where the last sample's corner was.
                                    let gq = w.corners_under(s, (!ship_left) as u16, [p], core::array::from_ref(&held[k]))[0];
                                    let q = f(gq);
                                    let span = sub3(q, f(drop(w, s, base, posi)));
                                    SPAN.fetch_max((span[0] * span[0] + span[1] * span[1] + span[2] * span[2]).sqrt() as u32, std::sync::atomic::Ordering::Relaxed);
                                    err[m][k] = truth(w, s, q).map(|(_, _, e)| e);
                                    // At a crease the point can lie on this face, inside its
                                    // outline, and still drop into the outline before it.
                                    let (hs, hh) = held[k].get();
                                    if hs != wo_format::NO_SECTION && err[m][k].is_some() {
                                        let o = [1usize, 0, 3, 2].map(|v| f(w.vertex(hs, w.base_face(hs) + hh, v)));
                                        if (0..4).all(|v| cross3(sub3(o[(v + 1) & 3], o[v]), sub3(q, o[v]))[1] >= -1.0) {
                                            err[m][k] = Some(0.0);
                                        }
                                    }
                                    if std::env::var_os("UNDER_DEBUG").is_some() {
                                        let le = truth(w, s, f(drop(w, s, base, p))).map(|(_, _, e)| e);
                                        if let (Some(e), Some(l)) = (err[m][k], le) {
                                            if e.abs() > 16.0 && l.abs() <= 16.0 {
                                                eprintln!("under s{s} k{k} pick ({us},{uf}) found {:?} p_truth {:?} q_truth {:?} err {e:.1} left {l:.1}", Some(w.face_under(s, (!ship_left) as u16, p)), truth(w, s, f(p)).map(|(a, b, c)| (a, b, c as i32)), truth(w, s, q).map(|(a, b, c)| (a, b, c as i32)));
                                            }
                                        }
                                    }
                                    continue;
                                }
                                Method::Local => {
                                    let ls = local_section(w, s, p);
                                    let q = f(drop(w, ls, w.base_face(ls) + (!left_of(w, ls, p)) as u16, p));
                                    err[m][k] = truth(w, s, q).map(|(_, _, e)| e);
                                    if std::env::var_os("SHADOW_DEBUG").is_some() {
                                        let lq = f(drop(w, s, base, p));
                                        let le = truth(w, s, lq).map(|(_, _, e)| e);
                                        if let (Some(e), Some(l)) = (err[m][k], le) {
                                            if e.abs() > 16.0 && l.abs() <= 16.0 {
                                                let tp = truth(w, s, f(p));
                                                eprintln!("new s{s} k{k} ls{ls} lface{} p_truth{:?} err{e:.1} left{l:.1} bases s{}:{} ls{}:{}", w.base_face(ls) + (!left_of(w, ls, p)) as u16, tp.map(|(a, b, c)| (a, b, c as i32)), s, base, ls, w.base_face(ls));
                                            }
                                        }
                                    }
                                    continue;
                                }
                            };
                            let q = f(drop(w, s, face, p));
                            err[m][k] = truth(w, s, q).map(|(_, _, e)| e);
                        }
                    }
                    out.push(Sample { section: s, across: u - seam, seam: u - seam, bank_deg, err, crest_deg });
                }
            }
        }
    }
    out
}

/// Case classes a sample can fall in (several at once).
const CLASSES: [&str; 6] = ["all", "seam", "banked", "crest", "flat", "nose"];

fn classes(s: &Sample, corner: usize) -> [bool; 6] {
    let seam = s.across.abs() < 320.0;
    let banked = s.bank_deg > 2.0;
    let crest = s.crest_deg > 2.0;
    [true, seam, banked, crest, !seam && !banked && !crest, corner == 2]
}

pub fn run(args: &[String]) -> Result<(), String> {
    let mut report = String::new();
    // [method][class][threshold]: corners, wrong, new-wrong (left right, method wrong),
    // fixed (left wrong, method right).
    let mut corners = [[0u64; 6]; M];
    let mut wrong = [[[0u64; THRESHOLDS.len()]; 6]; M];
    let mut new_wrong = [[[0u64; THRESHOLDS.len()]; 6]; M];
    let mut fixed = [[[0u64; THRESHOLDS.len()]; 6]; M];
    let mut worst_new: Vec<(f64, String)> = vec![(0.0, String::new()); M];
    let mut worst_left: (f64, String) = (0.0, String::new());
    for path in args {
        let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let mut words = vec![0u32; bytes.len().div_ceil(4)];
        // SAFETY: words has at least bytes.len() bytes, u32-aligned for the parser.
        let dst = unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr() as *mut u8, bytes.len()) };
        dst.copy_from_slice(&bytes);
        let words: &'static [u32] = Box::leak(words.into_boxed_slice());
        // SAFETY: the leaked buffer lives for the process.
        let b: &'static [u8] = unsafe { std::slice::from_raw_parts(words.as_ptr() as *const u8, bytes.len()) };
        let track: &'static wo_format::Track<'static> =
            Box::leak(Box::new(wo_format::Track::parse(b).map_err(|e| format!("{path}: {e:?}"))?));
        let w = World::new::<false>(track);
        if std::env::var_os("SHADOW_JUMPS").is_some() {
            let jumps: Vec<usize> = (0..track.sections.len()).filter(|&s| w.section(s as u16).flags & wo_format::section_flags::JUMP != 0).collect();
            println!("{path}: jump sections {jumps:?}");
            continue;
        }
        let samples = sweep(&w);
        let _ = writeln!(report, "{path}: {} sections, {} samples", track.sections.len(), samples.len());
        for smp in &samples {
            for k in 0..3 {
                let Some(l) = smp.err[0][k] else { continue };
                let cls = classes(smp, k);
                if l.abs() > worst_left.0 {
                    worst_left = (l.abs(), format!("{path} s{} corner {k} across {:.0} bank {:.1} crest {:.1} left {l:.1}", smp.section, smp.across, smp.bank_deg, smp.crest_deg));
                }
                for m in 0..M {
                    let Some(e) = smp.err[m][k] else { continue };
                    for (c, on) in cls.iter().enumerate() {
                        if !on {
                            continue;
                        }
                        corners[m][c] += 1;
                        for (i, th) in THRESHOLDS.iter().enumerate() {
                            if e.abs() > *th {
                                wrong[m][c][i] += 1;
                                if l.abs() <= *th {
                                    new_wrong[m][c][i] += 1;
                                }
                            } else if l.abs() > *th {
                                fixed[m][c][i] += 1;
                            }
                        }
                    }
                    if l.abs() <= 16.0 && e.abs() > worst_new[m].0 {
                        worst_new[m] = (e.abs(), format!("{path} s{} corner {k} across {:.0} bank {:.1} crest {:.1} left {l:.1} this {e:.1}", smp.section, smp.across, smp.bank_deg, smp.crest_deg));
                    }
                }
            }
        }
    }
    let _ = writeln!(report, "\ncorners whose dropped point has a base face under it (both methods); wrong = more than 8/16/32 units off that face");
    let _ = writeln!(report, "method class corners wrong8 wrong16 wrong32 new8 new16 new32 fixed8 fixed16 fixed32");
    for m in 0..M {
        for c in 0..CLASSES.len() {
            let _ = writeln!(
                report,
                "{:?} {} {} {} {} {} {} {} {} {} {} {}",
                METHODS[m], CLASSES[c], corners[m][c],
                wrong[m][c][0], wrong[m][c][1], wrong[m][c][2],
                new_wrong[m][c][0], new_wrong[m][c][1], new_wrong[m][c][2],
                fixed[m][c][0], fixed[m][c][1], fixed[m][c][2]
            );
        }
    }
    let _ = writeln!(report, "\nfurthest corner from the ship's dropped point: {}", SPAN.load(std::sync::atomic::Ordering::Relaxed));
    let _ = writeln!(report, "\nworst left: {:.1} {}", worst_left.0, worst_left.1);
    for m in 1..M {
        let _ = writeln!(report, "worst new ({:?}, left within 16): {:.1} {}", METHODS[m], worst_new[m].0, worst_new[m].1);
    }
    print!("{report}");
    Ok(())
}

/// Columns of a race's `-shadow.csv` (`race ... shadowlog=1`).
pub const CSV_HEAD: &str = "tick,ship,player,section,left_side,flying,landed_ago,bank,crest,\
left0,left1,left2,side0,side1,side2,corner0,corner1,corner2,local0,local1,local2,under0,under1,under2\n";

/// One visible ship's shadow corner errors this tick, as the sweep measures
/// them, from the simulation's pose (the drawn pose is interpolated
/// between steps, so this is the step's own). A corner with no base face
/// under it is left empty. Flying ships draw no shadow and are logged with
/// empty errors.
pub fn log_ship(csv: &mut String, w: &World, tick: u64, i: usize, s: &crate::ship::Ship) {
    use crate::ship::flags;
    if s.flags & flags::VISIBLE == 0 {
        return;
    }
    let sec = s.section;
    if sec as usize >= w.track.sections.len() {
        return;
    }
    let base = w.base_face(sec);
    let nl = unit3(f(w.normal(base)));
    let nr = unit3(f(w.normal(base + 1)));
    let bank = dot3(nl, nr).clamp(-1.0, 1.0).acos().to_degrees();
    let nb = w.base_face(w.next(sec));
    let nn = unit3(add3(f(w.normal(nb)), f(w.normal(nb + 1))));
    let crest = dot3(unit3(add3(nl, nr)), nn).clamp(-1.0, 1.0).acos().to_degrees();
    let flying = s.flags & flags::FLYING != 0;
    let left = s.flags & flags::LEFT_SIDE != 0;
    let _ = write!(csv, "{tick},{i},{},{sec},{},{},,{bank:.1},{crest:.1}", s.player as u8, left as u8, flying as u8);
    let pos = s.world_pos();
    let at = |fo: i32, ro: i32| fx::add(fx::add(pos, fx::scale(s.fwd, fo, 12)), fx::scale(s.right, ro, 12));
    for method in METHODS {
        for &(fo, ro) in &CORNERS {
            let p = at(fo, ro);
            let e = if flying {
                None
            } else {
                let q = match method {
                    Method::Left => drop(w, sec, base, p),
                    Method::Side => drop(w, sec, base + (!left) as u16, p),
                    Method::Corner => drop(w, sec, base + (!left_of(w, sec, p)) as u16, p),
                    Method::Under => {
                        w.face_under(sec, (!left) as u16, p).2
                    }
                    Method::Local => {
                        let ls = local_section(w, sec, p);
                        drop(w, ls, w.base_face(ls) + (!left_of(w, ls, p)) as u16, p)
                    }
                };
                truth(w, sec, f(q)).map(|(_, _, e)| e)
            };
            match e {
                Some(e) => {
                    let _ = write!(csv, ",{e:.1}");
                }
                None => csv.push(','),
            }
        }
    }
    csv.push('\n');
}
