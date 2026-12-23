//! Model-predictive steering: the real player-ship physics (the game's own
//! `Ship::update`, imported from game/src) rolled forward from the live state
//! for a handful of candidate pad choices, scored by distance gained along the
//! road. The best first choice is pressed; a heading controller finishes each
//! rollout.
use crate::autopilot::{self, Params, BRAKE_L, BRAKE_R, THRUST};
use crate::fx::Rng;
use crate::ship::{Circuit, Input, Others, Ship};
use crate::world::World;
use emulator_core::button;

#[derive(Clone, Debug)]
pub struct MpcParams {
    /// Steps the candidate is held before the heading controller takes over.
    pub hold: u32,
    /// Total rollout length in sim steps.
    pub horizon: u32,
    /// Distance penalty (world units) per ground/wall impact in a rollout.
    pub impact_cost: f64,
}

impl Default for MpcParams {
    fn default() -> Self {
        MpcParams { hold: 6, horizon: 36, impact_cost: 600.0 }
    }
}

pub fn input_of(mask: u16) -> Input {
    Input {
        left: mask & button::LEFT != 0,
        right: mask & button::RIGHT != 0,
        thrust: mask & THRUST != 0,
        brake_left: mask & BRAKE_L != 0,
        brake_right: mask & BRAKE_R != 0,
        ..Input::default()
    }
}

/// Cumulative road distance by section id along the main chain.
pub struct Road {
    cum: Vec<f64>,
    seg: Vec<f64>,
    total: f64,
}

impl Road {
    pub fn new(w: &World) -> Road {
        let n = w.track.sections.len();
        let mut cum = vec![f64::NAN; n];
        let mut seg = vec![1.0; n];
        let mut s = 0u16;
        let mut d = 0.0;
        for _ in 0..w.main_sections {
            let c0 = w.center(s);
            let c1 = w.center(w.next(s));
            let l = (((c1[0] - c0[0]) as f64).powi(2) + ((c1[2] - c0[2]) as f64).powi(2)).sqrt();
            cum[s as usize] = d;
            seg[s as usize] = l.max(1.0);
            d += l;
            s = w.next(s);
        }
        // Branch sections borrow the road distance of the main section with the same number.
        for i in 0..n {
            if cum[i].is_nan() {
                let num = w.section(i as u16).num;
                let mut best = 0.0;
                for j in 0..n {
                    if !cum[j].is_nan() && w.section(j as u16).num == num {
                        best = cum[j];
                        break;
                    }
                }
                cum[i] = best;
            }
        }
        Road { cum, seg, total: d.max(1.0) }
    }

    pub fn dist(&self, w: &World, s: &Ship) -> f64 {
        let sec = s.section;
        let p = s.world_pos();
        let c0 = w.center(sec);
        let c1 = w.center(w.next(sec));
        let (tx, tz) = ((c1[0] - c0[0]) as f64, (c1[2] - c0[2]) as f64);
        let l2 = (tx * tx + tz * tz).max(1.0);
        let t = (((p[0] - c0[0]) as f64 * tx + (p[2] - c0[2]) as f64 * tz) / l2).clamp(0.0, 1.0);
        self.cum[sec as usize] + t * self.seg[sec as usize]
    }

    pub fn gain(&self, a: f64, b: f64) -> f64 {
        let mut d = b - a;
        if d < -self.total / 2.0 {
            d += self.total;
        } else if d > self.total / 2.0 {
            d -= self.total;
        }
        d
    }
}

pub fn plan(w: &World, road: &Road, s: &Ship, circuit: &Circuit, p: &Params, mp: &MpcParams) -> u16 {
    let others = Others {
        driver_is_reference: false,
        driver_is_first: false,
        player_total_section_num: s.total_section_num,
        player_flags: s.flags,
        any_just_in_front: false,
        zigzag_count: 0,
    };
    let mut start = *s;
    start.begin_step(w);
    let d0 = road.dist(w, &start);
    let mut best = (f64::MIN, THRUST);
    let steer = [0u16, button::LEFT, button::RIGHT];
    let brakes = [0u16, BRAKE_L, BRAKE_R, BRAKE_L | BRAKE_R];
    let throttle = [THRUST, 0];
    for &st in &steer {
        for &br in &brakes {
            for &th in &throttle {
                let first = st | br | th;
                let mut sim = *s;
                let mut rng = Rng::new(1);
                let mut impacts = 0u32;
                for step in 0..mp.horizon {
                    let mask = if step < mp.hold { first } else { autopilot::decide(w, &sim, p).mask };
                    sim.update(w, &input_of(mask), &others, circuit, &mut rng);
                    if sim.impacted {
                        impacts += 1;
                    }
                }
                sim.begin_step(w);
                let gain = road.gain(d0, road.dist(w, &sim)) - impacts as f64 * mp.impact_cost;
                if gain > best.0 {
                    best = (gain, first);
                }
            }
        }
    }
    best.1
}
