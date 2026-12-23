//! A ship against the track's walls, as the original's `Ship2Track`,
//! `NoseCollision` and `WingCollision` (`COLLIDE.C`) do it.
//!
//! Detection and response are separate: [`detect`] finds which point of
//! the ship touched which wall (the original's tests, in its order, with
//! its junction special cases), and [`respond`] applies a [`Response`].
//! [`Response::Original`] is the PlayStation game's: a nose hit reflects
//! the ship and yaws it away by `speed / 16 + 400`; a wing hit reflects it
//! and rolls it by the cosine of its nose against the wall's centre line
//! times its speed. [`Response::Sequel`] answers the same contacts the way
//! WipEout 2097 does (see below); detection is shared.

use wo_format::{face_flags, section_flags};

use crate::fx::{self, V3};
use crate::psx;
use crate::ship::{flags, Ship};
use crate::world::World;

/// Which point of the ship touched the wall.
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Point {
    Nose,
    Wing,
}

/// One wall contact: the point, the wall face (and the section it belongs
/// to), and the side the reaction turns toward (the original's
/// `direction`, only its sign matters).
#[derive(Copy, Clone)]
pub struct Hit {
    pub point: Point,
    pub section: u16,
    pub face: u16,
    pub direction: i32,
}

/// How the ship reacts to a wall contact.
#[derive(Copy, Clone, PartialEq, Eq, Default)]
pub enum Response {
    /// The PlayStation original (`COLLIDE.C`).
    #[default]
    Original,
    /// WipEout 2097's: the ship leaves the wall along the road at a fixed
    /// speed, keeps an eighth of what ran along the wall, and has its nose
    /// swung off it. Measured on that game's disc as a black box (see
    /// `docs/PROVENANCE.md`); the contact test stays the original's.
    Sequel,
}

/// The sequel's numbers, in this step's units (velocity Q6 a step, the
/// rates the original's own 30 Hz step keeps). Fitted to retail WipEout 2097
/// (Europe), contact by contact (see `docs/PROVENANCE.md`).
///
/// A wing contact (a scrape along the wall) only kicks the ship off the wall:
/// the speed into the wall loses `WING_KICK`, the speed along the wall is kept
/// and the nose is not swung. A nose contact is the hard rebound: the ship
/// leaves along the wall's normal at `REBOUND - |v_n| * REBOUND_SLOPE / 100`
/// (kept within `REBOUND_MIN..=REBOUND_MAX`), keeps `KEPT_NUM / 64` of its
/// speed along the wall, is set back `SETBACK` world units and has its heading
/// rate kicked away from the wall by `SWING_BASE` plus a share of its speed (up
/// to `SWING_SPEED_CAP`), a little less when the nose already points at the
/// wall. `LIFT_MAX` caps what a leaning wall may add upward.
const REBOUND: i32 = 5500;
const REBOUND_SLOPE: i32 = 17;
const REBOUND_MIN: i32 = 2500;
const REBOUND_MAX: i32 = 5500;
const KEPT_NUM: i32 = 9;
const SETBACK: i32 = 100;
const SWING_BASE: i32 = 1600;
const SWING_SPEED_CAP: i32 = 24000;
const WING_KICK: i32 = 2480;
const LIFT_MAX: i32 = 780;

/// Whether `p`, `alpha` from the plane of face `f`, lands inside face `f`
/// (the original's `CheckPolygonCollision`; `alpha` is the wall face's,
/// even when `f` is a neighbouring section's face).
fn inside(w: &World, s: u16, f: u16, p: V3, alpha: i32) -> bool {
    let q = psx::drop_onto(p, w.normal(f), alpha);
    psx::inside_rim(q, [w.vertex(s, f, 1), w.vertex(s, f, 0), w.vertex(s, f, 3), w.vertex(s, f, 2)])
}

/// The original's `Ship2Track` tests: sets the ship's direction and side
/// flags and returns the first contact, if any. `base` is the section's
/// first track-base face.
pub fn detect(ship: &mut Ship, w: &World, base: u16) -> Option<Hit> {
    let p = ship.world_pos();
    let (nose, wing) = (ship.fwd, ship.right);
    let nose_pos = [0, 1, 2].map(|i| p[i] + (nose[i] >> 3));
    let wing_left = [0, 1, 2].map(|i| p[i] - (wing[i] >> 4) - (nose[i] >> 4));
    let wing_right = [0, 1, 2].map(|i| p[i] + (wing[i] >> 4) - (nose[i] >> 4));

    let sect = ship.section;
    let next = w.next(sect);
    let dir = fx::sub(w.center(next), w.center(sect));
    let down = dir[0] * nose[0] + dir[1] * nose[1] + dir[2] * nose[2];
    if down < 0 {
        ship.flags &= !flags::DIRECTION_FORWARD;
    } else {
        ship.flags |= flags::DIRECTION_FORWARD;
    }
    let to_face = fx::sub(w.vertex(sect, base, 0), w.vertex(sect, base, 1));
    let toward = fx::sub(w.center(sect), p);
    let section = w.section(sect);
    let start = section.flags & section_flags::JUNCTION_START != 0;
    // A section flagged both is treated as a start.
    let end = !start && section.flags & section_flags::JUNCTION_END != 0;
    let hit = |point, s, face, direction| Some(Hit { point, section: s, face, direction });

    // The wall on the ship's side. The original's guards here (a first
    // face, or a junction index other than 0; more than three faces, or
    // the same) hold on every section it loads, so they are not repeated.
    let left = toward[0] * to_face[0] + toward[1] * to_face[1] + toward[2] * to_face[2] > 0;
    let (face, d) = if left {
        ship.flags |= flags::LEFT_SIDE;
        (base - 1, -down)
    } else {
        ship.flags &= !flags::LEFT_SIDE;
        let mut f = base;
        let last = section.face_start + section.face_count - 1;
        while f < last && w.face(f).flags & face_flags::TRACK_BASE != 0 {
            f += 1;
        }
        (f, down)
    };
    let on = w.vertex(sect, face, 0);
    let n = w.normal(face);

    let alpha = psx::plane_alpha(on, nose_pos, n);
    if alpha <= 0 {
        // At a junction's ends the walls have gaps: the nose collides only
        // over this wall or over the neighbouring section's.
        if start || end {
            if inside(w, sect, face, nose_pos, alpha) {
                // The original's right-hand junction end turns the other way.
                let d = if end && !left { -down } else { d };
                return hit(Point::Nose, sect, face, d);
            }
            let other = if start { next } else { w.prev(sect) };
            let f2 = w.section(other).face_start + if left { 0 } else { 3 };
            if inside(w, other, f2, nose_pos, alpha) {
                // Over the neighbour's wall the reaction always turns by
                // -down, off this wall, except at a right-hand junction end,
                // which reacts off the neighbour's face (as written).
                return if left || !end { hit(Point::Nose, sect, face, -down) } else { hit(Point::Nose, other, f2, -down) };
            }
            return None;
        }
        return hit(Point::Nose, sect, face, d);
    }
    for wing_pos in [wing_left, wing_right] {
        let alpha = psx::plane_alpha(on, wing_pos, n);
        if alpha <= 0 {
            if start || end {
                if inside(w, sect, face, wing_pos, alpha) {
                    return hit(Point::Nose, sect, face, d);
                }
                return None;
            }
            return hit(Point::Wing, sect, face, d);
        }
    }
    None
}

/// Applies a wall contact's reaction.
pub fn respond(ship: &mut Ship, w: &World, hit: &Hit, response: Response) {
    match response {
        Response::Original => original(ship, w, hit),
        Response::Sequel => sequel(ship, w, hit),
    }
}

/// `n` (a wall's normal, Q12) with the part along `up` (the road's normal)
/// taken out and the length restored to 4096: the push along the road. A
/// wall lying nearly flat in the road keeps its own normal.
fn lateral(n: V3, up: V3) -> V3 {
    let d = (n[0] * up[0] + n[1] * up[1] + n[2] * up[2]) >> 12;
    let l = [0, 1, 2].map(|i| n[i] - ((up[i] * d) >> 12));
    let len = fx::len(l);
    if len < 1000 {
        return n;
    }
    l.map(|c| c * 4096 / len)
}

/// WipEout 2097's wall response. A ship already leaving the wall is left
/// alone. The speed the original keeps for a bounce tick is not kept: the
/// next step reads the new velocity's length (the speedometer follows it).
fn sequel(ship: &mut Ship, w: &World, hit: &Hit) {
    let wall = w.normal(hit.face);
    let side = (ship.flags & flags::LEFT_SIDE == 0) as u16;
    let n = lateral(wall, w.normal(w.base_face(ship.section) + side));
    let into = ((n[0] * ship.vel[0]) >> 12) + ((n[1] * ship.vel[1]) >> 12) + ((n[2] * ship.vel[2]) >> 12);
    if into >= 0 {
        return;
    }
    if hit.point == Point::Wing {
        for k in 0..3 {
            ship.vel[k] += (WING_KICK * n[k]) >> 12;
        }
        crate::audio::wall_contact(contact_point(ship, hit), (-into >> 4) + 400);
        return;
    }
    let rebound = (REBOUND + into * REBOUND_SLOPE / 100).clamp(REBOUND_MIN, REBOUND_MAX);
    // The lift a leaning wall gives, from the wall's own normal.
    let lift = ((rebound * wall[1]) >> 12).clamp(-LIFT_MAX, LIFT_MAX);
    for k in 0..3 {
        let along = (into * n[k]) >> 12;
        let kept = ((ship.vel[k] - along) * KEPT_NUM) >> 6;
        ship.vel[k] = ((rebound * n[k]) >> 12) + kept + if k == 1 { lift } else { 0 };
        ship.pos[k] += (SETBACK * n[k]) >> 6;
    }
    // Swung away from the wall as the original yaws a nose hit.
    let facing = (-((n[0] * ship.fwd[0] + n[1] * ship.fwd[1] + n[2] * ship.fwd[2]) >> 12)).clamp(0, 4096);
    let swing = (SWING_BASE + ((ship.speed.min(SWING_SPEED_CAP) * 25) >> 8)) * (40_960 - 7 * facing) / 40_960 * 4;
    ship.ang_vel[1] += if hit.direction > 0 { swing } else { -swing };
    crate::audio::wall_contact(contact_point(ship, hit), (-into >> 4) + 400);
}

/// `NoseCollision` / `WingCollision`.
fn original(ship: &mut Ship, w: &World, hit: &Hit) {
    let n = w.normal(hit.face);
    // Native magnitude is captured before the bounce changes anything.
    let magnitude = if hit.point == Point::Wing {
        let to_centre = fx::sub(w.center(ship.section), w.vertex(hit.section, hit.face, 2));
        let cos = psx::angle_of_collision(to_centre, ship.fwd);
        (cos.abs() * ship.speed) >> 16
    } else {
        (ship.speed >> 4) + 400
    };
    ship.vel = psx::reflect(ship.vel, n);
    if hit.point == Point::Nose {
        // vhdg (ours is it times four).
        let yaw = magnitude * 4;
        ship.ang_vel[1] += if hit.direction > 0 { yaw } else { -yaw };
    }
    // Back out along the bounce, halve it, push off the wall.
    ship.pos = fx::sub(ship.pos, ship.vel.map(|c| (c >> 6) << 6));
    ship.vel = fx::sub(ship.vel, ship.vel.map(|c| c >> 1));
    ship.vel = fx::add(ship.vel, n);
    if hit.point == Point::Wing {
        // vroll is Q12 turns a step; ours is Q20.
        ship.ang_vel[2] += if hit.direction > 0 { magnitude << 8 } else { -(magnitude << 8) };
    }
    // COLLIDE.C calls PlayDirectionalNote then SetVolume on every contact;
    // the floor's separate last-impact debounce does not own wall sounds.
    crate::audio::wall_contact(contact_point(ship, hit), magnitude);
}

/// Where the wall's sound comes from: the ship's nose, or the wing that
/// touched.
fn contact_point(ship: &Ship, hit: &Hit) -> V3 {
    let p = ship.world_pos();
    match hit.point {
        Point::Nose => [0, 1, 2].map(|i| p[i].wrapping_add(ship.fwd[i] >> 3)),
        Point::Wing => [0, 1, 2].map(|i| {
            let wing = ship.right[i] >> 4;
            let p = if hit.direction > 0 { p[i].wrapping_add(wing) } else { p[i].wrapping_sub(wing) };
            p.wrapping_sub(ship.fwd[i] >> 4)
        }),
    }
}

#[cfg(test)]
#[path = "wall_contact_tests.rs"]
mod tests;
