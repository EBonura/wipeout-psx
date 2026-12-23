//! Reads the live fleet and track out of guest RAM and picks pad buttons.
use crate::ship::{flags, Mode, Ship, SHIPS};
use crate::world::World;
use emulator_core::button;
use std::mem::{offset_of, size_of};

pub const THRUST: u16 = button::R2;
pub const BRAKE_L: u16 = button::L1;
pub const BRAKE_R: u16 = button::R1;

/// Candidate fleet bases (RAM offsets) with a plausible eight-pilot signature.
pub fn scan_fleets(ram: &[u8], want_humans: u8) -> Vec<usize> {
    let stride = size_of::<Ship>();
    let pilot = offset_of!(Ship, pilot);
    let team = offset_of!(Ship, team);
    let player = offset_of!(Ship, player);
    let mut out = Vec::new();
    let end = ram.len().saturating_sub(stride * SHIPS);
    let mut base = 0;
    while base < end {
        let mut seen = 0u16;
        let mut humans = 0;
        let ok = (0..SHIPS).all(|i| {
            let p = base + i * stride;
            let n = ram[p + pilot];
            if n >= 8 || seen & (1 << n) != 0 || ram[p + team] != n / 2 || ram[p + player] > 1 {
                return false;
            }
            seen |= 1 << n;
            humans += ram[p + player];
            true
        });
        if ok && humans == want_humans {
            out.push(base);
        }
        base += 4;
    }
    out
}

pub fn read_ship(ram: &[u8], base: usize, i: usize) -> Option<Ship> {
    let stride = size_of::<Ship>();
    let p = base + i * stride;
    let b = ram.get(p..p + stride)?;
    // Enum fields must hold valid discriminants before the struct is read.
    let mode = b[offset_of!(Ship, mode)];
    let strat = b[offset_of!(Ship, strategy)];
    let player = b[offset_of!(Ship, player)];
    if mode > 2 || strat > 6 || player > 1 {
        return None;
    }
    // SAFETY: bytes come from a guest Ship of this exact layout, with
    // enum discriminants range-checked above; Ship is plain data.
    Some(unsafe { std::ptr::read_unaligned(b.as_ptr() as *const Ship) })
}

pub fn human(ram: &[u8], base: usize) -> Option<(usize, Ship)> {
    (0..SHIPS).find_map(|i| read_ship(ram, base, i).filter(|s| s.player).map(|s| (i, s)))
}

/// Every human ship of the fleet in pilot order (a split screen has two).
pub fn humans(ram: &[u8], base: usize) -> Vec<(usize, Ship)> {
    (0..SHIPS).filter_map(|i| read_ship(ram, base, i).filter(|s| s.player).map(|s| (i, s))).collect()
}

#[derive(Clone, Debug)]
pub struct Params {
    /// Sections ahead for the aim point (base) plus speed-scaled extra.
    pub look: f64,
    pub look_speed: f64,
    pub look_far: u32,
    pub gain: f64,
    pub brake_err: f64,
    pub brake_far: f64,
    pub brake_speed: f64,
    /// Lateral correction: aim offset per world unit of predicted deviation.
    pub lat_gain: f64,
    pub pred: f64,
    /// Fraction of the half width kept clear of the walls.
    pub margin: f64,
    /// Heading-error units where the throttle is lifted.
    pub coast_far: f64,
    /// Steer onto boost pads this many sections ahead (0 = off).
    pub pad_look: u32,
    /// Use the model-predictive planner (0 = heading controller only).
    pub mpc: bool,
    /// Human ships in the fleet: 1, or 2 for a split screen (the second is driven through pad 2).
    pub humans: u8,
    /// Split screen only: pad 1 steers the higher-numbered human instead of the lower.
    pub swap: bool,
    /// Tap L2 (MODERN fire) for 3 ticks every this many ticks while racing (0 = never).
    pub fire: u32,
    /// Tap Triangle (view) for 4 ticks this many ticks after the race starts: the chase camera (0 = never).
    pub chase: u32,
    /// Log the mine lights' model colours (MODEL_RED) whenever they change.
    pub minelog: bool,
    /// Absolute ticks at which to take a frame during the race.
    pub shots: Vec<u64>,
    /// Steer into a wall: from this many ticks after the race starts, hold the
    /// D-pad toward the wall (the sign is the side: negative left) for the
    /// given number of ticks, throttle held, over whatever the planner wants
    /// (`(start, ticks, left)`, none by default).
    pub veer: Option<(u64, u64, bool)>,
    /// Every this many ticks, hand each human the next weapon and have them
    /// fire it, and have one remote ship fire one of its own (0 = never).
    pub arms: u32,
    /// Seed for driving that turns random for a while, over and over (0 = off).
    pub wild: u32,
}

impl Default for Params {
    fn default() -> Self {
        Params { look: 6.0, look_speed: 0.0, look_far: 8, gain: 1.5, brake_err: 99999.0, brake_far: 99999.0, brake_speed: 1500.0, lat_gain: 0.0, pred: 8.0, margin: 0.3, coast_far: 1.0e9, pad_look: 0, mpc: true, humans: 1, swap: false, fire: 0, chase: 0, minelog: false, shots: Vec::new(), veer: None, arms: 0, wild: 0 }
    }
}

pub fn wrap(mut a: i32) -> i32 {
    a &= 4095;
    if a >= 2048 {
        a -= 4096;
    }
    a
}

fn wrapf(a: f64) -> f64 {
    let mut a = a % 4096.0;
    if a >= 2048.0 {
        a -= 4096.0;
    } else if a < -2048.0 {
        a += 4096.0;
    }
    a
}

pub struct Decision {
    pub mask: u16,
    pub err: i32,
    pub err_far: i32,
    pub rate: i32,
}

const UNITS: f64 = 4096.0 / (2.0 * std::f64::consts::PI);

fn xz(v: [i32; 3]) -> (f64, f64) {
    (v[0] as f64, v[2] as f64)
}

pub fn decide(w: &World, s: &Ship, p: &Params) -> Decision {
    let pos = s.world_pos();
    let (px, pz) = xz(pos);
    let hdg = (s.angle[1] >> 8) as f64;
    let speed = s.speed as f64;
    let sec = s.section;
    let ahead = |k: u32| {
        let mut q = sec;
        for _ in 0..k {
            q = w.next(q);
        }
        q
    };
    // Lateral deviation, predicted a few steps ahead from the velocity.
    let c0 = xz(w.center(sec));
    let c1 = xz(w.center(w.next(sec)));
    let (tx, tz) = (c1.0 - c0.0, c1.1 - c0.1);
    let n = (tx * tx + tz * tz).sqrt().max(1.0);
    let r = (tz / n, -tx / n);
    let d0 = (px - c0.0) * r.0 + (pz - c0.1) * r.1;
    let vl = (s.vel[0] as f64 * r.0 + s.vel[2] as f64 * r.1) / 64.0;
    let dev = d0 + vl * p.pred;
    // Road extent relative to the centre line.
    let base = w.base_face(sec);
    let (mut lo, mut hi) = (0.0f64, 0.0f64);
    for f in [base, base + 1] {
        for k in 0..4 {
            let v = w.vertex(sec, f, k);
            let lat = (v[0] as f64 - c0.0) * r.0 + (v[2] as f64 - c0.1) * r.1;
            lo = lo.min(lat);
            hi = hi.max(lat);
        }
    }
    let look = (p.look + p.look_speed * speed / 10000.0).round().max(1.0) as u32;
    let tgt_sec = ahead(look);
    let ct = xz(w.center(tgt_sec));
    let cn = xz(w.center(w.next(tgt_sec)));
    let (ttx, ttz) = (cn.0 - ct.0, cn.1 - ct.1);
    let tn = (ttx * ttx + ttz * ttz).sqrt().max(1.0);
    let rt = (ttz / tn, -ttx / tn);
    // Desired lateral position of the aim point: pull the predicted deviation back inside the margins.
    let lo_m = lo * (1.0 - p.margin);
    let hi_m = hi * (1.0 - p.margin);
    let want_lat = (-p.lat_gain * dev).clamp(lo_m, hi_m);
    let mut aim = (ct.0 + rt.0 * want_lat, ct.1 + rt.1 * want_lat);
    if p.pad_look > 0 {
        // Aim at the first boost-pad half-face in the next few sections.
        'pads: for k in 1..=p.pad_look {
            let q = ahead(k);
            let cq = xz(w.center(q));
            let cqn = xz(w.center(w.next(q)));
            let (qx, qz) = (cqn.0 - cq.0, cqn.1 - cq.1);
            let qn = (qx * qx + qz * qz).sqrt().max(1.0);
            let rq = (qz / qn, -qx / qn);
            let bq = w.base_face(q);
            for f in [bq, bq + 1] {
                if w.face(f).flags & wo_format::face_flags::BOOST != 0 {
                    let mut lat = 0.0;
                    for j in 0..4 {
                        let v = w.vertex(q, f, j);
                        lat += (v[0] as f64 - cq.0) * rq.0 + (v[2] as f64 - cq.1) * rq.1;
                    }
                    lat /= 4.0;
                    aim = (cq.0 + rq.0 * lat, cq.1 + rq.1 * lat);
                    break 'pads;
                }
            }
        }
    }
    let heading_to = |q: (f64, f64)| wrapf(-((q.0 - px).atan2(q.1 - pz)) * UNITS - hdg);
    let err = heading_to(aim);
    let far_sec = ahead(p.look_far);
    let err_far = heading_to(xz(w.center(far_sec)));
    let inc = s.attr.turn_rate as f64;
    let max = s.attr.turn_rate_max as f64;
    let want = (err * 256.0 * p.gain).clamp(-max, max);
    let v = s.ang_vel[1] as f64;
    let mut mask = 0u16;
    if v < want - inc / 2.0 {
        mask |= button::LEFT;
    } else if v > want + inc / 2.0 {
        mask |= button::RIGHT;
    }
    mask |= THRUST;
    if speed > p.brake_speed {
        if err.abs() > p.brake_err {
            mask |= if err > 0.0 { BRAKE_L } else { BRAKE_R };
        }
        if err_far.abs() > p.brake_far {
            mask |= BRAKE_L | BRAKE_R;
            mask &= !THRUST;
        } else if err_far.abs() > p.coast_far {
            mask &= !THRUST;
        }
    }
    Decision { mask, err: err as i32, err_far: err_far as i32, rate: s.ang_vel[1] }
}

fn intro_apply(m: i32, press: bool, max: i32) -> i32 {
    let n = if press {
        m + crate::rate::THRUST_RATE
    } else if m >= crate::rate::THRUST_RATE {
        m - crate::rate::THRUST_RATE
    } else {
        m
    };
    n.min(max)
}

fn intro_can(m: i32, n: i32, max: i32, memo: &mut std::collections::HashMap<(i32, i32), bool>) -> bool {
    if let Some(&v) = memo.get(&(m, n)) {
        return v;
    }
    let ok = [true, false].iter().any(|&press| {
        let a = intro_apply(m, press, max);
        if n <= 1 { (680..=700).contains(&a) } else { intro_can(a, n - 1, max, memo) }
    });
    memo.insert((m, n), ok);
    ok
}

/// Throttle taps through the countdown so the thrust at the go lands in the launch window.
pub fn intro_mask(s: &Ship) -> u16 {
    let n = s.update_timer - crate::rate::TIME_GO;
    let max = s.attr.thrust_max;
    let mut memo = std::collections::HashMap::new();
    if n >= 1 {
        for press in [true, false] {
            let a = intro_apply(s.thrust_mag, press, max);
            if (n <= 1 && (680..=700).contains(&a)) || (n > 1 && intro_can(a, n - 1, max, &mut memo)) {
                return if press { THRUST } else { 0 };
            }
        }
    }
    if s.thrust_mag < 660 { THRUST } else { 0 }
}

pub fn racing(s: &Ship) -> bool {
    s.mode == Mode::Race && s.flags & flags::RACING != 0
}
