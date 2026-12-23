//! Ships: the player's physics, the remote (AI) ships' driving, track and
//! ship collisions, and race progress. Everything runs at the original's
//! 30 Hz step in its integer units (see [`crate::fx`]); per-second rates in
//! the PC rewrite's float version are these per-step values times 30.

use wo_format::{face_flags, section_flags};

use crate::fx::{self, Rng, V3, TURN};
use crate::psx;
use crate::rate::{BRAKE_RATE, FLY_PITCH, FR60, PITCH, STALL_DELAY, THRUST_FALLOFF, THRUST_RATE};
use crate::wall;
use crate::world::World;

pub const SHIPS: usize = 8;

pub mod flags {
    /// The rescue droid has hold of the ship.
    pub const IN_TOW: u32 = 1 << 0;
    /// The droid camera is watching the ship.
    pub const REMOTE_VIEW: u32 = 1 << 1;
    pub const VIEW_INTERNAL: u32 = 1 << 2;
    pub const DIRECTION_FORWARD: u32 = 1 << 3;
    pub const FLYING: u32 = 1 << 4;
    pub const LEFT_SIDE: u32 = 1 << 5;
    pub const RACING: u32 = 1 << 6;
    pub const COLL: u32 = 1 << 7;
    pub const VISIBLE: u32 = 1 << 9;
    pub const IN_RESCUE: u32 = 1 << 10;
    pub const OVERTAKEN: u32 = 1 << 11;
    pub const JUST_IN_FRONT: u32 = 1 << 12;
    pub const JUNCTION_LEFT: u32 = 1 << 13;
    pub const SHIELDED: u32 = 1 << 14;
    pub const ELECTROED: u32 = 1 << 15;
}

pub use crate::rate::{TIME_INITIAL, TIME_THREE, TIME_RACE_VIEW, TIME_TWO, TIME_ONE, TIME_GO};
use crate::rate::{TIME_JUST_FRONT, TIME_JUST_BEHIND, TIME_IN_SIGHT};
/// Impacts closer together than this make one sound.
const IMPACT_GAP: i32 = 6;

const FLYING_GRAVITY: i32 = 80_000;
const ON_TRACK_GRAVITY: i32 = 30_000;
const MIN_RESISTANCE: i32 = 20;
const MAX_RESISTANCE: i32 = 74;
const TRACK_MAGNET: i32 = 64;
const TRACK_FLOAT: i32 = 256;
/// A ship this far (flattened) from every section is off the track.
const FLYING_DISTANCE: i32 = 3700;
/// Quad-inside tolerance of the original's angle-sum test is implicit in
/// [`world::on_face`].

#[derive(Copy, Clone, Default)]
pub struct Team {
    pub mass: i32,
    pub thrust_max: i32,
    pub resistance: i32,
    /// Q20 turns per step squared.
    pub turn_rate: i32,
    /// Q20 turns per step.
    pub turn_rate_max: i32,
    pub skid: i32,
}

/// The four teams' ships in Venom and Rapier class, from the original
/// game's settings (turn rates converted to Q20 per step).
pub const TEAMS: [[Team; 2]; 4] = {
    const fn t(thrust_max: i32, resistance: i32, turn: i32, turn_max: i32, skid: i32) -> Team {
        Team { mass: 150, thrust_max, resistance, turn_rate: (turn * 60 / FR60) * 4, turn_rate_max: (turn_max * 60 / FR60) * 4, skid }
    }
    [
        [t(790, 140, 160, 2560, 12), t(1200, 140, 160, 2560, 10)],
        [t(850, 134, 140, 1920, 20), t(1400, 140, 120, 1920, 14)],
        [t(850, 140, 120, 1920, 24), t(1400, 130, 140, 1920, 16)],
        [t(790, 134, 180, 2560, 12), t(1200, 130, 180, 2560, 8)],
    ]
};

/// Remote ships by start position (from the back), per class:
/// (thrust_max, thrust_magnitude).
const AI: [[(i32, i32); 7]; 2] = [
    [(2550, 44), (2600, 45), (2630, 45), (2660, 46), (2700, 47), (2720, 48), (2750, 49)],
    [(3750, 50), (3780, 53), (3800, 55), (3850, 57), (3900, 60), (3950, 62), (4000, 65)],
];

/// A circuit's race settings, from the original game.
#[derive(Copy, Clone)]
pub struct Circuit {
    pub start_line: u16,
    pub behind_speed: i32,
    pub spread_base: i32,
    pub spread_factor: i32,
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Mode {
    Intro,
    Race,
    Rescue,
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Strategy {
    HoldCenter,
    HoldLeft,
    HoldRight,
    Block,
    Avoid,
    AvoidOther,
    ZigZag,
}

#[derive(Copy, Clone)]
pub struct Ship {
    pub pilot: u8,
    pub team: u8,
    pub player: bool,
    pub flags: u32,
    pub mode: Mode,
    pub section: u16,
    pub prev_section: u16,
    /// World units, Q6.
    pub pos: V3,
    pub vel: V3,
    pub acc: V3,
    /// Native shipTrkReaction force storage; remote callbacks preserve it.
    pub thrust: V3,
    pub angle: V3,
    pub ang_vel: V3,
    pub right: V3,
    pub down: V3,
    pub fwd: V3,
    /// The intro's rest position (Q6), then the rescue's hanging point
    /// (world units).
    pub temp_target: V3,
    pub attr: Team,
    pub thrust_mag: i32,
    pub current_thrust_max: i32,
    pub speed: i32,
    pub brake_left: i32,
    pub brake_right: i32,
    /// The original's `ahdg`: a weapon hit's heading kick on a remote ship
    /// (4096 to the turn), added to its heading error and decaying.
    pub turn_rate_from_hit: i32,
    pub remote_thrust_mag: i32,
    pub remote_thrust_max: i32,
    pub fight_back: bool,
    pub start_accelerate: i32,
    pub strategy: Strategy,
    pub update_timer: i32,
    pub last_impact: i32,
    pub position_rank: u8,
    /// Its place on the grid counted from the back (the player's is 0);
    /// the original keeps it all race (`shipOrder`).
    pub grid_slot: u8,
    pub lap: i32,
    pub max_lap: i32,
    pub lap_time: i32,
    /// It crossed the lap line forward this step.
    pub crossed: bool,
    pub section_num: i32,
    pub prev_section_num: i32,
    pub total_section_num: i32,
    /// Weapon held ([`crate::weapons::kind`]) and a homing weapon's lock
    /// (a ship index, or 0xFF).
    pub weapon: u8,
    pub weapon_target: u8,
    /// A remote ship's decision to fire, for the race to act on.
    pub fire_request: u8,
    /// Native accepted launch notice; single-player retains it until another launch.
    pub have_fired: i16,
    pub ebolt_timer: i32,
    pub combat_attr: u32,
    pub reverse_count: i16,
    pub special_count: i16,
    /// Events for audio and the HUD this step.
    pub impacted: bool,
    /// Last step's pose, for rendering between steps.
    pub prev_pos: V3,
    pub prev_angle: V3,
    /// The remote driver's steering between two sections (`steer_key`:
    /// section << 16 | next), which depends on the sections alone: the
    /// direction, its length and the unit ray back along it.
    steer_key: u32,
    /// Steps of camera shake this ship's driver asks for (the player's,
    /// electrocuted in the cockpit view).
    pub shake_request: u8,
    steer_target: V3,
    steer_gap: i32,
    /// How this ship reacts to the walls (the original by default).
    pub wall: wall::Response,
    /// Its collision hull's four corners (model units, `ALCOL.PRM`).
    pub hull: [V3; 4],
}

/// Inputs for the player's ship, one step's worth.
#[derive(Copy, Clone, Default)]
pub struct Input {
    pub left: bool,
    pub right: bool,
    pub up: bool,
    pub down: bool,
    pub thrust: bool,
    pub brake_left: bool,
    pub brake_right: bool,
    pub view: bool,
    pub fire: bool,
    /// The look-back camera is held (the camera's, not the ship's).
    pub look_back: bool,
}

fn world_pos(pos: V3) -> V3 {
    pos.map(|c| c >> 6)
}

#[cfg(test)]
#[path = "ai_speed_tests.rs"]
mod ai_speed_tests;

impl Ship {
    pub fn new(pilot: u8, player: bool) -> Self {
        Self {
            pilot,
            team: pilot / 2,
            player,
            flags: 0,
            mode: Mode::Intro,
            section: 0,
            prev_section: 0,
            pos: [0; 3],
            vel: [0; 3],
            acc: [0; 3],
            // Safe fresh Rust storage; native heap payload initialization is unbound.
            // Race init intentionally preserves this vector.
            thrust: [0; 3],
            angle: [0; 3],
            ang_vel: [0; 3],
            right: [4096, 0, 0],
            down: [0, 4096, 0],
            fwd: [0, 0, 4096],
            temp_target: [0; 3],
            attr: TEAMS[0][0],
            thrust_mag: 0,
            current_thrust_max: 0,
            speed: 0,
            brake_left: 0,
            brake_right: 0,
            turn_rate_from_hit: 0,
            remote_thrust_mag: 0,
            remote_thrust_max: 0,
            fight_back: false,
            start_accelerate: 0,
            strategy: Strategy::HoldCenter,
            update_timer: TIME_INITIAL,
            last_impact: 0,
            position_rank: 0,
            grid_slot: 0,
            lap: 0,
            max_lap: -1,
            lap_time: 0,
            crossed: false,
            section_num: 0,
            prev_section_num: 0,
            total_section_num: 0,
            weapon: 0,
            weapon_target: 0xFF,
            fire_request: 0,
            have_fired: 0,
            ebolt_timer: 0,
            combat_attr: 0,
            reverse_count: 0,
            special_count: 0,
            impacted: false,
            prev_pos: [0; 3],
            prev_angle: [0; 3],
            steer_key: u32::MAX,
            shake_request: 0,
            steer_target: [0; 3],
            steer_gap: 1,
            wall: wall::Response::Original,
            hull: [[0; 3]; 4],
        }
    }

    /// Places the ship on the start grid. `inv_rank` counts from the back
    /// (the player starts last).
    pub fn init<const SPLIT: bool>(&mut self, w: &World, section: u16, inv_rank: usize, class: usize, circuit: &Circuit) {
        let thrust = self.thrust;
        *self = Self::new(self.pilot, self.player);
        self.thrust = thrust;
        self.flags = flags::RACING | flags::VISIBLE | flags::DIRECTION_FORWARD;
        self.attr = TEAMS[self.team as usize][class];
        self.position_rank = (SHIPS - inv_rank) as u8;
        self.grid_slot = inv_rank as u8;
        if self.player {
            self.remote_thrust_max = 2900;
            self.remote_thrust_mag = 46;
        } else {
            let (max, mag) = AI[class][inv_rank.saturating_sub(1).min(6)];
            self.remote_thrust_max = max;
            self.remote_thrust_mag = mag;
            self.fight_back = true;
        }
        let p = inv_rank as i32 - 1;
        self.start_accelerate = p * (circuit.spread_base + p * circuit.spread_factor);

        self.section = section;
        self.prev_section = section;
        let mut f = w.section(section).face_start + 1;
        if inv_rank % 2 != 0 {
            f += 1;
        }
        let v0 = w.vertex(section, f, 0);
        let v2 = w.vertex(section, f, 2);
        let mid = [(v0[0] + v2[0]) / 2, (v0[1] + v2[1]) / 2, (v0[2] + v2[2]) / 2];
        let n = w.normal(f);
        let pos = fx::add(mid, fx::along(n, 200));
        self.pos = pos.map(|c| c << 6);
        let s = w.section(section).num as i32;
        self.section_num = s;
        self.prev_section_num = s;
        self.total_section_num = s;
        let dir = fx::sub(w.center(w.next(section)), w.center(section));
        self.angle[1] = -fx::atan2(dir[0], dir[2]);
        self.temp_target = self.pos;
        self.update_axes();
        self.prev_pos = self.pos;
        self.prev_angle = self.angle;
    }

    pub fn update_axes(&mut self) {
        let (r, d, f) = psx::axes(self.angle);
        self.right = r;
        self.down = d;
        self.fwd = f;
    }

    pub fn world_pos(&self) -> V3 {
        world_pos(self.pos)
    }

    /// Up, as the original's `dir_up`.
    pub fn up(&self) -> V3 {
        self.down.map(|c| -c)
    }

    pub fn cockpit(&self) -> V3 {
        fx::add(self.world_pos(), fx::along(self.up(), 128))
    }

    /// One 30 Hz step: section tracking, the ship's driver, race progress.
    pub fn update(&mut self, w: &World, input: &Input, others: &Others, circuit: &Circuit, rng: &mut Rng) {
        self.begin_step(w);
        self.drive(w, input, others, circuit, rng);
    }

    /// A step's first part, which reads only the ship and the track (no
    /// other ship, no random numbers): section tracking and side. The race
    /// runs it for the whole active fleet before any driver, matching native
    /// SetUnitVectors. Driver-owned flags/counts are read live afterward.
    #[inline(never)]
    pub fn begin_step(&mut self, w: &World) {
        self.prev_pos = self.pos;
        self.prev_angle = self.angle;
        self.impacted = false;
        self.update_axes();
        self.prev_section = self.section;
        let (section, distance) = w.nearest_section(self.world_pos(), self.section, true);
        self.section = section;
        if distance > FLYING_DISTANCE {
            self.flags |= flags::FLYING;
        } else {
            self.flags &= !flags::FLYING;
        }
        self.prev_section_num = w.section(self.prev_section).num as i32;
        self.section_num = w.section(self.section).num as i32;

        // Which side of the track the ship is on.
        let base = w.base_face(self.section);
        let to_face = fx::sub(w.vertex(self.section, base, 0), w.vertex(self.section, base, 1));
        let toward = fx::sub(w.center(self.section), self.world_pos());
        if fx::dot64(toward, to_face).is_positive() {
            self.flags |= flags::LEFT_SIDE;
        } else {
            self.flags &= !flags::LEFT_SIDE;
        }
    }

    /// A step's second part: the driver. HUD-owned progress runs only after
    /// every ship callback has returned (CONTROL.C / RACECTRL.C / HUD.C).
    #[inline(never)]
    pub fn drive(&mut self, w: &World, input: &Input, others: &Others, circuit: &Circuit, rng: &mut Rng) {
        self.drive_with_fire(w, input, others, circuit, rng, &mut |_| {});
    }

    pub fn drive_with_fire<F: FnMut(&mut Ship)>(&mut self, w: &World, input: &Input, others: &Others, circuit: &Circuit, rng: &mut Rng, fire: &mut F) {
        self.last_impact += 1;
        match (self.mode, self.player) {
            (Mode::Intro, true) => self.player_intro(input),
            (Mode::Intro, false) => self.ai_intro(),
            (Mode::Race, true) if self.flags & flags::RACING != 0 => self.player_race(w, input, rng),
            (Mode::Race, _) => self.ai_race_with_fire(w, others, circuit, rng, fire),
            (Mode::Rescue, _) => self.rescue(w),
        }
    }

    fn intro_bob(&mut self, rate: i32) {
        let bob = fx::sin((self.update_timer * rate) << 8) * 32 >> 12;
        self.pos[1] = self.temp_target[1] + (bob << 6);
    }

    /// `UpdatePlayerShipNormStart` (`CONTROL2.C`): the countdown.
    fn player_intro(&mut self, input: &Input) {
        self.update_timer -= 1;
        self.intro_bob(80);
        self.brakes(input);
        if input.thrust {
            self.thrust_mag += THRUST_RATE;
        } else if self.thrust_mag >= THRUST_RATE {
            self.thrust_mag -= THRUST_RATE;
        }
        self.thrust_mag = self.thrust_mag.min(self.attr.thrust_max);
        if self.update_timer <= TIME_GO {
            // A throttle held just right at the go launches the ship; too
            // much stalls it.
            if (680..=700).contains(&self.thrust_mag) {
                self.thrust_mag = 1800;
                self.current_thrust_max = 1800;
            } else if self.thrust_mag < 680 {
                self.current_thrust_max = self.attr.thrust_max;
            } else {
                self.current_thrust_max = 200;
            }
            self.update_timer = STALL_DELAY;
            self.mode = Mode::Race;
        }
    }

    fn ai_intro(&mut self) {
        self.intro_bob(80 + self.pilot as i32 * 3);
        self.update_timer -= 1;
        if self.update_timer <= TIME_GO {
            self.mode = Mode::Race;
        }
    }

    /// `SetBrake`: each air brake advances by its regional rate, to 256.
    fn brakes(&mut self, input: &Input) {
        let brake = |held: bool, v: &mut i32| {
            if held {
                *v += BRAKE_RATE;
            } else if *v > 0 {
                *v -= BRAKE_RATE;
            }
            *v = (*v).clamp(0, 256);
        };
        brake(input.brake_right, &mut self.brake_right);
        brake(input.brake_left, &mut self.brake_left);
    }

    /// A step's sound of a hard contact (floor, wall or ship).
    pub fn impact(&mut self) {
        if self.last_impact > IMPACT_GAP {
            self.last_impact = 0;
            self.impacted = true;
        }
    }

    /// The angular state in the original's units, which its arithmetic
    /// truncates at: heading and pitch rates, roll rate and the angles.
    /// Ours keep them as exact multiples (vhdg * 4, vpitch * 16, vroll and
    /// angles * 256), so every original step is reproduced bit for bit.
    fn snap_angles(&mut self) {
        self.ang_vel[1] = (self.ang_vel[1] >> 2) << 2;
        self.ang_vel[0] = (self.ang_vel[0] >> 4) << 4;
        self.ang_vel[2] = (self.ang_vel[2] >> 8) << 8;
        self.angle = self.angle.map(|a| (a >> 8) << 8);
    }

    /// CONTROL2.C251..295: signed counters, then effective player controls.
    /// Input is the ordinary layout before reverse combat changes it.
    /// This player-only transition does not infer remote counter ownership.
    pub(crate) fn advance_player_counters(&mut self, input: &Input) -> Input {
        if self.reverse_count > 0 {
            self.reverse_count -= 1;
        }
        if self.reverse_count == 0 {
            self.combat_attr &= !0x1;
        }
        if self.special_count > 0 {
            self.special_count -= 1;
        }
        if self.special_count == 0 {
            self.combat_attr &= !0x2;
        }
        let mut effective = *input;
        if self.combat_attr & 0x1 != 0 {
            effective.left = input.right;
            effective.right = input.left;
            effective.brake_left = input.brake_right;
            effective.brake_right = input.brake_left;
        }
        effective
    }

    /// `UpdatePlayerShipNorm` (`CONTROL2.C`): the pad, then the ship's
    /// reaction to the track.
    #[inline(never)]
    fn player_race(&mut self, w: &World, input: &Input, rng: &mut Rng) {
        self.snap_angles();
        if self.ebolt_timer > 0 {
            self.ebolt_timer -= 1;
        }
        if self.ebolt_timer == 0 {
            self.flags &= !flags::ELECTROED;
        }

        let effective_input = self.advance_player_counters(input);
        let input = &effective_input;

        // Heading rate: the pad adds the team's rate (twice as fast when
        // reversing); released, it falls back by the same rate, which can
        // overshoot zero and leave a small wobble, as the original does.
        let inc = self.attr.turn_rate;
        let max = self.attr.turn_rate_max;
        let v = self.ang_vel[1];
        let v = if input.left {
            if v >= 0 { v + inc } else { v + inc * 2 }
        } else if input.right {
            if v <= 0 { v - inc } else { v - inc * 2 }
        } else if v > 0 {
            v - inc
        } else if v < 0 {
            v + inc
        } else {
            v
        };
        self.ang_vel[1] = v.clamp(-max, max);

        // Electrocuted: a random heading kick every step, a cockpit shake.
        let electro = self.flags & flags::ELECTROED != 0;
        if electro {
            if self.flags & flags::VIEW_INTERNAL != 0 {
                self.shake_request = 2;
            }
            self.ang_vel[1] += (rng.range(0, 600) - 300) * 4;
        }
        if input.down {
            self.ang_vel[0] += PITCH << 4;
        }
        if input.up {
            self.ang_vel[0] -= PITCH << 4;
        }

        // Stall or launch after the go (decided at the go), creeping up by
        // a random 0..5 a step while under 500, then full power.
        if self.update_timer > 0 {
            self.update_timer -= 1;
        } else {
            self.current_thrust_max = self.attr.thrust_max;
        }
        if self.current_thrust_max < 500 {
            self.current_thrust_max += rng.range(0, 11) >> 1;
        }
        if input.thrust {
            self.thrust_mag += THRUST_RATE;
        } else if self.thrust_mag > THRUST_FALLOFF - 1 {
            self.thrust_mag -= THRUST_FALLOFF;
        }
        self.thrust_mag = self.thrust_mag.min(self.current_thrust_max);
        if electro && rng.range(0, 80) == 0 {
            self.thrust_mag -= self.thrust_mag >> 2;
        }

        self.brakes(input);
        if input.view {
            self.flags ^= flags::VIEW_INTERNAL;
        }
        self.track_reaction(w);
    }

    /// `shipTrkReaction` (`DYNAM.C`): thrust, the track's pull, walls,
    /// speed pads, the floor, drag, the nose's pitch, and the flying case.
    #[inline(never)]
    fn track_reaction(&mut self, w: &World) {
        self.thrust = self.fwd.map(|c| self.thrust_mag.wrapping_mul(c) >> 6);
        let speed = psx::magnitude(self.vel);
        self.speed = speed;
        let mut along = self.fwd.map(|c| psx::sar(speed * c, 12));
        let sect = self.section;

        // Over a jump the ship flies once it leaves the base's outline.
        if w.section(sect).flags & section_flags::JUMP != 0 {
            let base = w.base_face(sect);
            let n = w.normal(base);
            let p = self.world_pos();
            let q = psx::drop_onto(p, n, psx::plane_alpha(w.vertex(sect, base, 0), p, n));
            let rim = [w.vertex(sect, base, 1), w.vertex(sect, base + 1, 0), w.vertex(sect, base + 1, 3), w.vertex(sect, base, 2)];
            if !psx::inside_rim(q, rim) {
                self.flags |= flags::FLYING;
            }
        }

        let brake = self.brake_left + self.brake_right;
        let resistance = (self.attr.resistance * (MAX_RESISTANCE - (brake >> 3))) >> 7;
        // The air brakes' turn: the left brake (the original's r_brake_rot)
        // turns left.
        let brake_turn = psx::sar(psx::sar(self.brake_left - self.brake_right, 3) * speed, 15) << 8;
        if self.flags & flags::FLYING == 0 {
            let base = w.base_face(sect);
            if let Some(hit) = wall::detect(self, w, base) {
                wall::respond(self, w, &hit, self.wall);
                if self.wall == wall::Response::Sequel {
                    // The speed word and the grip's target follow the new
                    // velocity at once, where the original keeps the old.
                    self.speed = psx::magnitude(self.vel);
                    along = self.fwd.map(|c| psx::sar(self.speed * c, 12));
                }
            }
            let side = (self.flags & flags::LEFT_SIDE == 0) as u16;
            if w.face(base + side).flags & face_flags::BOOST != 0 {
                let dir = fx::sub(w.center(w.next(sect)), w.center(sect));
                self.vel = fx::add(self.vel, dir.map(|c| c * 60 / FR60));
            }
            let face = base + side;
            let n = w.normal(face);
            let on = w.vertex(sect, face, 0);
            let alpha = psx::plane_alpha(on, self.world_pos(), n);
            let nose_alpha = alpha;
            if alpha <= 0 {
                self.impact();
                self.vel = psx::reflect(self.vel, n);
                self.vel = fx::sub(self.vel, self.vel.map(|c| c >> 3));
                self.vel = fx::sub(self.vel, n.map(|c| c * 60 / FR60));
            } else if alpha <= 30 {
                self.vel = fx::add(self.vel, n.map(|c| c * 60 / FR60));
            }
            let skid = self.attr.skid + (brake >> 2);
            let mut acc = [0, 1, 2].map(|i| (along[i] - self.vel[i]) / skid);
            let a = alpha.max(50);
            let mut force = n.map(|c| c * TRACK_FLOAT * TRACK_MAGNET / a - c * TRACK_MAGNET);
            force[1] += ON_TRACK_GRAVITY;
            for i in 0..3 {
                acc[i] += (force[i] + self.thrust[i]) / self.attr.mass;
            }
            let acc = acc.map(|c| c * 60 / FR60);
            self.acc = acc;
            self.integrate(resistance);

            // Pitch toward the track: the nose's height against the
            // ship's height before the move.
            let nose = [0, 1, 2].map(|i| (self.fwd[i] >> 5) + self.world_pos()[i]);
            let nose_height = psx::plane_alpha(on, nose, n);
            if nose_height < 600 {
                self.ang_vel[0] += (nose_alpha - nose_height + 5) << 4;
            } else {
                self.ang_vel[0] -= 50 << 4;
            }
            self.ang_vel[0] -= ((self.ang_vel[0] >> 4) >> 2) << 4;
            self.angle[1] += brake_turn;
            self.ang_vel[2] += psx::sar(self.ang_vel[1] >> 2, 5) << 8;
            self.ang_vel[2] -= ((self.ang_vel[2] >> 8) >> 1) << 8;
        } else {
            let rescue = off_track(w, sect, self.world_pos());
            let mut acc = [0, 1, 2].map(|i| (along[i] - self.vel[i]) / (MIN_RESISTANCE + (brake << 2)));
            acc[0] += self.thrust[0] / self.attr.mass;
            acc[1] += (FLYING_GRAVITY + self.thrust[1]) / self.attr.mass;
            acc[2] += self.thrust[2] / self.attr.mass;
            let acc = acc.map(|c| c * 60 / FR60);
            self.acc = acc;
            self.integrate(resistance);
            self.ang_vel[0] -= FLY_PITCH << 4;
            self.ang_vel[0] -= ((self.ang_vel[0] >> 4) >> 2) << 4;
            self.angle[1] += brake_turn;
            self.ang_vel[2] += psx::sar(self.ang_vel[1] >> 2, 5) << 8;
            self.ang_vel[2] -= psx::sar(self.ang_vel[2] >> 8, 1) << 8;
            if rescue {
                // The droid takes over from the next step.
                self.start_rescue();
            }
        }
        self.angle[1] += psx::sar(self.ang_vel[1] >> 2, 6) << 8;
        self.angle[0] += ((self.ang_vel[0] >> 4) >> 4) << 8;
        self.angle[2] += self.ang_vel[2];
        self.angle[2] -= ((self.angle[2] >> 8) >> 3) << 8;
        self.angle = self.angle.map(psx::ang);

        // Going backwards off a jump's landing: push forward again.
        if self.flags & flags::DIRECTION_FORWARD == 0 && w.section(w.prev(self.section)).flags & section_flags::JUMP != 0 {
            let repulse = fx::sub(w.center(w.next(self.section)), w.center(self.section));
            self.vel = fx::add(self.vel, repulse.map(|c| c * 2));
        }
    }

    /// Velocity plus this step's acceleration, less drag, then the move
    /// (the original moves in whole units, truncating toward zero).
    fn integrate(&mut self, resistance: i32) {
        self.vel = fx::add(self.vel, self.acc);
        let r = resistance.max(1);
        self.vel = self.vel.map(|c| c - c / r);
        self.pos = [0, 1, 2].map(|i| self.pos[i] + (psx::sar(self.vel[i], 6) << 6));
    }
    /// The flying branch's call for the droid (`DYNAM.C`): the rescue
    /// starts with the next step.
    fn start_rescue(&mut self) {
        self.mode = Mode::Rescue;
        self.update_timer = 500;
        self.flags |= flags::IN_RESCUE;
    }

    /// `UpdateRescueDroid` (`DROID.C`): the first step picks the landing
    /// (the first jump from three sections back, else six ahead) and hangs
    /// the ship 2000 units above it; once the droid has latched on
    /// ([`flags::IN_TOW`]), the hanging point eases toward the next section
    /// a 128th a step and the ship follows, until it is within 800 units
    /// of its section's centre. Then the race resumes at full thrust with
    /// whatever speed the tow left (in world units, the original's).
    fn rescue(&mut self, w: &World) {
        self.flags |= flags::FLYING;
        if self.update_timer == 500 {
            let mut s = self.section;
            for _ in 0..4 {
                s = w.prev(s);
            }
            for _ in 0..10 {
                s = w.next(s);
                if w.section(s).flags & section_flags::JUMP != 0 {
                    break;
                }
            }
            self.section = s;
            let (a, b) = (w.center(s), w.center(w.next(s)));
            self.temp_target = [(a[0] + b[0]) >> 1, ((a[1] + b[1]) >> 1) - 2000, (a[2] + b[2]) >> 1];
            self.vel = [0; 3];
            self.update_timer -= 1;
        }
        let next = w.next(self.section);
        let p = self.world_pos();
        if self.flags & flags::IN_TOW != 0 {
            let c = w.center(next);
            self.temp_target = [0, 1, 2].map(|i| self.temp_target[i] + ((c[i] - self.temp_target[i]) >> 7));
            self.vel = [0, 1, 2].map(|i| (self.temp_target[i] - p[i]) * 60 / FR60);
            let dir = fx::sub(c, w.center(self.section));
            let hdg = self.angle[1] >> 8;
            let mut vhdg = -psx::ratan2(dir[0], dir[2]) - hdg;
            if vhdg > 2048 {
                vhdg -= 4096;
            } else if vhdg < -2048 {
                vhdg += 4096;
            }
            self.ang_vel[1] = vhdg * 4;
            self.angle[1] = psx::ang((hdg + (vhdg >> 6)) << 8);
        }
        self.vel = self.vel.map(|c| c - (c >> 4));
        self.pos = [0, 1, 2].map(|i| self.pos[i] + ((self.vel[i] >> 5) << 6));
        let a = self.angle.map(|c| c >> 8);
        self.angle[0] = (a[0] - (a[0] >> 3)) << 8;
        self.angle[2] = (a[2] - (a[2] >> 5)) << 8;
        let off = fx::sub(self.world_pos(), w.center(self.section));
        if self.flags & flags::IN_TOW != 0 && psx::magnitude(off) < 800 {
            self.mode = Mode::Race;
            self.update_timer = 0;
            self.flags &= !flags::IN_RESCUE;
        }
    }


    #[cfg(test)]
    fn ai_race(&mut self, w: &World, others: &Others, circuit: &Circuit, rng: &mut Rng) {
        self.ai_race_with_fire(w, others, circuit, rng, &mut |_| {});
    }

    /// `UpdateRemoteShip` (`Control.c`): a remote ship's driver. It picks
    /// a strategy from how far it is from the player (sections, in the
    /// original's units: ahead, just ahead, just behind, in sight, well
    /// ahead), aims at a point four sections on (offset by the strategy),
    /// and flies there at its scripted speed; the track's magnet holds it
    /// at height. Angular state is kept in the original's units: the
    /// heading and pitch rates are the whole error (ours times 16), and the
    /// heading moves by a sixteenth of it a frame.
    #[inline(never)]
    fn ai_race_with_fire<F: FnMut(&mut Ship)>(&mut self, w: &World, others: &Others, circuit: &Circuit, rng: &mut Rng, fire: &mut F) {
        self.snap_angles();
        if self.ebolt_timer > 0 {
            self.ebolt_timer -= 1;
        }
        if self.ebolt_timer == 0 {
            self.flags &= !flags::ELECTROED;
        }
        let armed = self.weapon != 0;
        let shielded = self.flags & flags::SHIELDED != 0;
        let racing = self.flags & flags::RACING != 0;
        let vhdg = self.ang_vel[1] >> 4;
        let vpitch = self.ang_vel[0] >> 4;
        if self.flags & flags::FLYING == 0 {
            let base = w.base_face(self.section);
            // Native UpdateRemoteShip stores the progress difference in short.
            let diff = self.total_section_num.wrapping_sub(others.player_total_section_num) as i16 as i32;
            self.flags &= !flags::JUST_IN_FRONT;
            let behind = circuit.behind_speed;
            if others.driver_is_reference {
                self.strategy = Strategy::AvoidOther;
                if self.remote_thrust_max > self.speed {
                    self.speed += self.remote_thrust_mag;
                }
            } else if self.start_accelerate > 0 {
                self.start_accelerate -= 1;
                self.update_timer = 0;
                self.strategy = Strategy::Avoid;
                if self.remote_thrust_max + 1200 > self.speed {
                    self.speed += self.remote_thrust_mag + 150;
                }
            } else if diff < -10 {
                // Left well behind: catch up to challenge a player who
                // fouls up.
                self.update_timer = 0;
                self.strategy = Strategy::Avoid;
                if self.remote_thrust_max + behind > self.speed {
                    self.speed += self.remote_thrust_mag;
                }
            } else if diff <= 4 && diff > 0 {
                // Just ahead of the player.
                self.flags |= flags::JUST_IN_FRONT;
                if self.update_timer == 0 {
                    // Make life difficult: block, drop mines or raise a shield.
                    let chance = rng.range(0, 64);
                    self.update_timer = TIME_JUST_FRONT;
                    if !self.fight_back {
                        self.strategy = Strategy::Avoid;
                    } else {
                        self.strategy = Strategy::Block;
                        if chance >= 40 && armed {
                            if chance < 52 {
                                if !shielded && racing {
                                    self.fire_request = 0x80 | crate::weapons::kind::MINE;
                                    fire(self);
                                }
                            } else if !shielded {
                                self.fire_request = crate::weapons::kind::SHIELD;
                                fire(self);
                            }
                        }
                    }
                }
                self.update_timer -= 1;
                let cap = if self.flags & flags::OVERTAKEN != 0 { behind } else { behind >> 1 };
                if self.remote_thrust_max + cap > self.speed {
                    self.speed += self.remote_thrust_mag;
                }
            } else if (-10..=0).contains(&diff) {
                // Just behind: decide whether to have a go back.
                if self.update_timer == 0 {
                    self.update_timer = TIME_JUST_BEHIND;
                    if self.fight_back {
                        if !armed {
                            self.strategy = Strategy::Avoid;
                            self.flags |= flags::OVERTAKEN;
                        } else {
                            // Have a go back: rockets, a missile or the bolt.
                            let chance = rng.range(0, 64);
                            if chance < 48 {
                                self.strategy = Strategy::Block;
                            } else {
                                self.strategy = Strategy::Avoid;
                                self.flags &= !flags::OVERTAKEN;
                                if !shielded && racing {
                                    use crate::weapons::kind;
                                    self.fire_request = 0x80
                                        | match chance {
                                            48..=53 => kind::ROCKET,
                                            54..=59 => kind::MISSILE,
                                            _ => kind::EBOLT,
                                        };
                                    fire(self);
                                }
                            }
                        }
                    } else {
                        self.remote_thrust_max = 2100;
                        self.remote_thrust_mag = 25;
                        self.speed = 2100;
                        self.strategy = Strategy::Avoid;
                        self.flags &= !flags::OVERTAKEN;
                    }
                }
                if others.any_just_in_front {
                    self.strategy = Strategy::Avoid;
                    self.flags &= !flags::OVERTAKEN;
                }
                self.update_timer -= 1;
                if self.flags & flags::OVERTAKEN != 0 {
                    if self.remote_thrust_max + 700 > self.speed {
                        self.speed += self.remote_thrust_mag << 1;
                    }
                } else if self.remote_thrust_max + behind > self.speed {
                    self.speed += self.remote_thrust_mag;
                }
            } else if diff > self.grid_slot as i32 * 15 && diff < 150 {
                // Well ahead: ease off for the player (by grid slot).
                self.speed += self.remote_thrust_mag >> 1;
                if self.speed > self.remote_thrust_max >> 1 {
                    self.speed = self.remote_thrust_max >> 1;
                }
                self.update_timer = 0;
                self.strategy = Strategy::HoldCenter;
            } else if diff >= 150 {
                self.update_timer = 0;
                self.strategy = Strategy::Avoid;
                if self.remote_thrust_max > self.speed {
                    self.speed += self.remote_thrust_mag;
                }
            } else if diff <= 10 && diff > 4 {
                // In sight of the player.
                if self.update_timer == 0 {
                    self.strategy = match rng.range(0, 5) {
                        0 => Strategy::HoldCenter,
                        1 => Strategy::HoldLeft,
                        2 => Strategy::HoldRight,
                        3 => Strategy::Block,
                        _ => Strategy::ZigZag,
                    };
                    self.update_timer = TIME_IN_SIGHT;
                }
                self.update_timer -= 1;
                if self.remote_thrust_max > self.speed {
                    self.speed += self.remote_thrust_mag;
                }
            } else {
                self.update_timer = 0;
                self.strategy = Strategy::HoldCenter;
                if self.remote_thrust_max > self.speed {
                    self.speed += self.remote_thrust_mag;
                }
            }

            let offset = self.strategy_offset(w, base, others);

            // Pick a branch at a junction coming up.
            let mut s = w.prev(self.section);
            for _ in 0..4 {
                s = w.next(s);
            }
            let junction = w.section(s).junction;
            if junction != wo_format::NO_SECTION && w.section(junction).flags & section_flags::JUNCTION_START != 0 {
                if rng.range(0, 2) == 0 {
                    self.flags |= flags::JUNCTION_LEFT;
                } else {
                    self.flags &= !flags::JUNCTION_LEFT;
                }
            }
            let mut s = w.prev(self.section);
            for _ in 0..4 {
                let j = w.section(s).junction;
                s = if j != wo_format::NO_SECTION
                    && w.section(j).flags & section_flags::JUNCTION_START != 0
                    && self.flags & flags::JUNCTION_LEFT != 0
                {
                    j
                } else {
                    w.next(s)
                };
            }
            let next = w.next(s);
            let section = self.section;

            // Bleed off speed as the heading and pitch change (last frame's).
            self.speed -= (self.speed * crate::rate::speed_bleed_rate(vhdg)).abs() >> 14;
            self.speed -= (self.speed * crate::rate::speed_bleed_rate(vpitch)).abs() >> 14;

            // The direction (over a jump, the section's own, so ships do not
            // stick on the lip) and its length depend on the sections alone.
            let key = (section as u32) << 16 | next as u32;
            if self.steer_key != key {
                let raw = if w.section(section).flags & section_flags::JUMP != 0 {
                    fx::sub(w.center(section), w.center(w.prev(section)))
                } else {
                    fx::sub(w.center(next), w.center(section))
                };
                self.steer_target = raw;
                self.steer_gap = psx::magnitude(raw).max(1);
                self.steer_key = key;
            }
            let target = self.steer_target.map(|c| c * self.speed / self.steer_gap);
            let p = self.world_pos();
            let path1 = fx::add(w.center(section), offset);
            let path2 = fx::add(w.center(next), offset);
            let best = psx::target_pos(p, path2, path1);
            let acc = [0, 1, 2].map(|i| (target[i] + ((best[i] - p[i]) >> 1)) * 60 / FR60);
            self.acc = acc;
            self.vel = fx::add(self.vel, acc);

            // Speed pads, by the strategy that holds that side.
            let holds_left = matches!(self.strategy, Strategy::HoldLeft | Strategy::HoldCenter);
            let holds_right = matches!(self.strategy, Strategy::HoldRight | Strategy::HoldCenter);
            if w.face(base).flags & face_flags::BOOST != 0 && holds_left {
                self.speed += 200;
            }
            let face = base + 1;
            if w.face(face).flags & face_flags::BOOST != 0 && holds_right {
                self.speed += 200;
            }

            // The track's magnet, measured on the base's right half.
            let n = w.normal(face);
            let alpha = psx::plane_alpha(w.vertex(section, face, 0), p, n).max(50);
            let pull = n.map(|c| (c * TRACK_FLOAT * TRACK_MAGNET / alpha - c * TRACK_MAGNET) >> 8);
            self.acc = pull;
            self.vel = fx::add(self.vel, pull);

            let flat = psx::sqrt0(target[0] * target[0] + target[2] * target[2]);
            let hdg = self.angle[1] >> 8;
            let pitch = self.angle[0] >> 8;
            let mut vhdg = -ratan2(target[0], target[2]) - hdg + self.turn_rate_from_hit;
            self.turn_rate_from_hit -= self.turn_rate_from_hit >> 3;
            if vhdg > 2048 {
                vhdg -= 4096;
            } else if vhdg < -2048 {
                vhdg += 4096;
            }
            vhdg = vhdg * 60 / FR60;
            let vpitch = (-ratan2(target[1], flat) - pitch) * 60 / FR60;
            self.ang_vel[1] = vhdg << 4;
            self.ang_vel[0] = vpitch << 4;
            let mut vroll = self.ang_vel[2] >> 8;
            vroll += psx::sar(vhdg, 2);
            vroll -= vroll >> 1;
            self.ang_vel[2] = vroll << 8;
            let roll = self.angle[2] >> 8;
            let roll = roll + vroll;
            self.angle = [(pitch + (vpitch >> 4)) << 8, (hdg + (vhdg >> 4)) << 8, (roll - (roll >> 3)) << 8];
        } else {
            let section = w.next(w.next(self.section));
            let next = w.next(section);
            self.strategy = Strategy::HoldCenter;
            if self.remote_thrust_max > self.speed {
                self.speed += self.remote_thrust_mag;
            }
            self.speed -= (self.speed * vhdg).abs() >> 14;
            let mut target = fx::sub(w.center(next), w.center(section));
            let gap = psx::magnitude(target).max(1);
            target[0] = target[0] * self.speed / gap;
            target[2] = target[2] * self.speed / gap;
            target[1] = 500;
            let p = self.world_pos();
            let best = psx::target_pos(p, w.center(next), w.center(self.section));
            let acc = [target[0] + ((best[0] - p[0]) >> 1), target[1], target[2] + ((best[2] - p[2]) >> 1)];
            self.acc = acc.map(|c| c * 60 / FR60);
            self.vel = fx::add(self.vel, self.acc);
            // Nose 200 down, a sixteenth a frame; heading to the track.
            let pitch = self.angle[0] >> 8;
            let vpitch = -200 - pitch;
            let hdg = self.angle[1] >> 8;
            let mut vhdg = -ratan2(target[0], target[2]) - hdg;
            if vhdg > 2048 {
                vhdg -= 4096;
            } else if vhdg < -2048 {
                vhdg += 4096;
            }
            self.ang_vel[0] = vpitch << 4;
            self.ang_vel[1] = vhdg << 4;
            self.angle[0] = (pitch + (vpitch >> 4)) << 8;
            self.angle[1] = (hdg + (vhdg >> 4)) << 8;
        }

        self.vel = self.vel.map(|c| c - (c >> 3));
        self.pos = [0, 1, 2].map(|i| self.pos[i] + ((self.vel[i] >> 6) << 6));
        if self.flags & flags::ELECTROED != 0 {
            // Jolted every frame, and now and then half the speed lost.
            for i in 0..3 {
                self.pos[i] += ((rng.range(0, 32768) - 16384) % 20) << 6;
            }
            if rng.range(0, 32768) % 50 == 0 {
                self.speed -= self.speed >> 1;
            }
        }
        self.angle = self.angle.map(psx::ang);
    }

    /// SPLINE.C's distinct spectator callback: centre line, constant cap,
    /// no race fightback, speed pads, weapon policy or ground speed bleed.
    #[inline(never)]
    pub(crate) fn extro_remote(&mut self, w: &World, rng: &mut Rng) {
        self.snap_angles();
        self.strategy = Strategy::HoldCenter;
        let old_yaw = self.ang_vel[1] >> 4;
        if self.remote_thrust_max > self.speed {
            self.speed = self.speed.wrapping_add(self.remote_thrust_mag) & 0xffff;
        }
        let (target, airborne) = if self.flags & flags::FLYING == 0 {
            let mut ahead = w.prev(self.section);
            for _ in 0..4 { ahead = w.next(ahead); }
            let junction = w.section(ahead).junction;
            if junction != wo_format::NO_SECTION && w.section(junction).flags & section_flags::JUNCTION_START != 0 {
                // PAL 8005da44..da8c consumes randy()%2 then unconditionally
                // clears JUNC_LEFT. Preserve consumption, even though no left
                // branch survives. Original generator parity remains unbound.
                let _ = rng.next();
                self.flags &= !flags::JUNCTION_LEFT;
            }
            let mut far = w.prev(self.section);
            for _ in 0..4 {
                let j = w.section(far).junction;
                far = if j != wo_format::NO_SECTION && w.section(j).flags & section_flags::JUNCTION_START != 0 && self.flags & flags::JUNCTION_LEFT != 0 { j } else { w.next(far) };
            }
            let next = w.next(far);
            let raw = if w.section(self.section).flags & section_flags::JUMP != 0 {
                fx::sub(w.center(self.section), w.center(w.prev(self.section)))
            } else { fx::sub(w.center(next), w.center(self.section)) };
            let gap = psx::magnitude(raw).max(1);
            let target = raw.map(|v| v.wrapping_mul(self.speed) / gap);
            let p = self.world_pos();
            let best = psx::target_pos(p, w.center(next), w.center(self.section));
            self.acc = core::array::from_fn(|k| target[k].wrapping_add(best[k].wrapping_sub(p[k]) >> 1).wrapping_mul(60) / FR60);
            self.vel = core::array::from_fn(|k| self.vel[k].wrapping_add(self.acc[k]));
            // The first base face, not normal AI's right half; no pad boost.
            let face = w.base_face(self.section);
            let n = w.normal(face);
            let alpha = psx::plane_alpha(w.vertex(self.section, face, 0), p, n).max(50);
            self.acc = n.map(|v| ((v.wrapping_mul(TRACK_FLOAT).wrapping_mul(TRACK_MAGNET) / alpha).wrapping_sub(v.wrapping_mul(TRACK_MAGNET)) >> 8).wrapping_mul(60) / FR60);
            self.vel = core::array::from_fn(|k| self.vel[k].wrapping_add(self.acc[k]));
            (target, false)
        } else {
            self.speed = self.speed.wrapping_sub(self.speed.wrapping_mul(old_yaw).wrapping_abs() >> 14) & 0xffff;
            let section = w.next(w.next(self.section));
            let next = w.next(section);
            let raw = fx::sub(w.center(next), w.center(section));
            let gap = psx::magnitude(raw).max(1);
            let target = [raw[0].wrapping_mul(self.speed) / gap, 500, raw[2].wrapping_mul(self.speed) / gap];
            let p = self.world_pos();
            let best = psx::target_pos(p, w.center(next), w.center(self.section));
            self.acc = [target[0].wrapping_add(best[0].wrapping_sub(p[0]) >> 1),500,target[2].wrapping_add(best[2].wrapping_sub(p[2]) >> 1)].map(|v| v.wrapping_mul(60) / FR60);
            self.vel = core::array::from_fn(|k| self.vel[k].wrapping_add(self.acc[k]));
            (target, true)
        };
        let hdg = self.angle[1] >> 8;
        let pitch = self.angle[0] >> 8;
        let mut yaw = (-ratan2(target[0], target[2])).wrapping_sub(hdg);
        if !airborne {
            yaw = yaw.wrapping_add(self.turn_rate_from_hit);
            self.turn_rate_from_hit -= self.turn_rate_from_hit >> 3;
        }
        yaw = yaw as i16 as i32;
        if yaw > 2048 { yaw -= 4096; } else if yaw < -2048 { yaw += 4096; }
        let vpitch = if airborne { -200 - pitch } else {
            let flat = psx::sqrt0(target[0].wrapping_mul(target[0]).wrapping_add(target[2].wrapping_mul(target[2])));
            ((-ratan2(target[1], flat)).wrapping_sub(pitch) as i16 as i32).wrapping_mul(60) / FR60
        } as i16 as i32;
        if !airborne { yaw = (yaw.wrapping_mul(60) / FR60) as i16 as i32; }
        self.ang_vel[0] = vpitch << 4;
        self.ang_vel[1] = yaw << 4;
        self.angle[0] = (pitch + (vpitch >> 4)) << 8;
        self.angle[1] = (hdg + (yaw >> 4)) << 8;
        if !airborne {
            let mut roll = ((self.ang_vel[2] >> 8).wrapping_add(psx::sar(yaw, 2)) as i16) as i32;
            roll = roll.wrapping_sub(roll >> 1) as i16 as i32;
            self.ang_vel[2] = roll << 8;
            let angle = (self.angle[2] >> 8).wrapping_add(roll) as i16 as i32;
            self.angle[2] = (angle.wrapping_sub(angle >> 3)) << 8;
        }
        self.vel = self.vel.map(|v| v.wrapping_sub(v >> 3));
        self.pos = core::array::from_fn(|k| self.pos[k].wrapping_add((self.vel[k] >> 6) << 6));
        self.angle = self.angle.map(psx::ang);
    }

    /// Where on the track the strategy steers, relative to the centre line
    /// (`HoldLeft` and friends: half the base's width, toward a side).
    #[inline(never)]
    fn strategy_offset(&self, w: &World, base: u16, others: &Others) -> V3 {
        let half = |a: V3, b: V3| fx::sub(a, b).map(|c| c >> 1);
        let left = || half(w.vertex(self.section, base, 1), w.vertex(self.section, base, 0));
        let right = || half(w.vertex(self.section, base, 0), w.vertex(self.section, base, 1));
        let player_left = others.player_flags & flags::LEFT_SIDE != 0;
        match self.strategy {
            Strategy::HoldCenter => [0; 3],
            Strategy::HoldLeft => left(),
            Strategy::HoldRight => right(),
            Strategy::Block => {
                if player_left {
                    left()
                } else {
                    right()
                }
            }
            Strategy::Avoid => {
                if player_left {
                    right()
                } else {
                    left()
                }
            }
            // The original's never finds a ship to avoid (its search starts
            // past every gap it then accepts).
            Strategy::AvoidOther => [0; 3],
            // The original reads the first ship's count (its array, not
            // this ship) and pulls to a side only on every 50th frame.
            Strategy::ZigZag => {
                let c = if others.driver_is_first { self.update_timer } else { others.zigzag_count };
                if c % 50 != 0 {
                    [0; 3]
                } else if (c / 50) % 2 == 0 {
                    left()
                } else {
                    right()
                }
            }
        }
    }
}

/// `ratan2` in the original's 4096-to-the-turn units.
fn ratan2(y: i32, x: i32) -> i32 {
    psx::ratan2(y, x)
}

/// What a ship's driver needs to know about the rest of the field: the
/// reference human's progress, local human's side and live fleet state
/// at this driver's callback, without a copy of the whole ship.
#[derive(Copy, Clone)]
pub struct Others {
    /// Native remoteShip == myShip, independent of human ownership or model.
    pub driver_is_reference: bool,
    /// Native array element zero, independent of the model's pilot identity.
    pub driver_is_first: bool,
    pub player_total_section_num: i32,
    pub player_flags: u32,
    pub any_just_in_front: bool,
    /// The first ship's update count, which the original's zigzag reads.
    pub zigzag_count: i32,
}

/// Ship against ship (`COLLIDE.C` `Ship2ShipCollision`): ships whose
/// centres are within 120 (in eighths of a unit) test their collision
/// hulls, the higher-numbered ship's six hull edges against the other's
/// four faces; on contact both step back, take the zero-momentum frame's
/// velocity plus half their difference from it, are pushed apart by four
/// times their offset, and step again. Returns where the crunch plays
/// (the first contact of a pair). `a` supplies faces and `b` supplies edges:
/// the lower/higher fleet pair, or owner/serial in head-to-head. [`near`]
/// has passed, and `ha`, `hb` are their hulls in the world ([`hull_points`]).
#[inline(never)]
pub fn collide(a: &mut Ship, b: &mut Ship, ha: &[V3; 4], hb: &[V3; 4]) -> Option<V3> {
    if !hulls_touch(hb, ha) {
        return None;
    }
    let (ma, mb) = (a.attr.mass, b.attr.mass);
    let vc = [0, 1, 2].map(|i| (a.vel[i] * ma + b.vel[i] * mb) / (ma + mb));
    let react_a = [0, 1, 2].map(|i| (vc[i] - a.vel[i]) >> 1);
    let react_b = [0, 1, 2].map(|i| (vc[i] - b.vel[i]) >> 1);
    let back = |s: &mut Ship| s.pos = [0, 1, 2].map(|i| s.pos[i] - (psx::sar(s.vel[i], 6) << 6));
    back(a);
    back(b);
    a.vel = fx::add(vc, react_a);
    b.vel = fx::add(vc, react_b);
    let apart = fx::sub(b.world_pos(), a.world_pos());
    b.vel = [0, 1, 2].map(|i| (b.vel[i] + (apart[i] << 2)) * 60 / FR60);
    a.vel = [0, 1, 2].map(|i| (a.vel[i] - (apart[i] << 2)) * 60 / FR60);
    let step = |s: &mut Ship| s.pos = [0, 1, 2].map(|i| s.pos[i] + (psx::sar(s.vel[i], 6) << 6));
    step(a);
    step(b);
    let first = a.flags & flags::COLL == 0 && b.flags & flags::COLL == 0;
    a.flags |= flags::COLL;
    b.flags |= flags::COLL;
    let (pa, pb) = (a.world_pos(), b.world_pos());
    first.then(|| [0, 1, 2].map(|i| (pa[i] + pb[i]) >> 1))
}

/// Whether two ships are close enough to test their hulls (within 120
/// eighths of a unit); a pair further apart is no longer in contact.
#[inline]
pub fn near(a: &mut Ship, b: &mut Ship) -> bool {
    let (pa, pb) = (a.world_pos(), b.world_pos());
    let d = [0, 1, 2].map(|i| (pb[i] - pa[i]) >> 3);
    // Any component past 120 puts the length past it too.
    if d.iter().any(|c| c.unsigned_abs() >= 120) || psx::magnitude(d) >= 120 {
        a.flags &= !flags::COLL;
        b.flags &= !flags::COLL;
        return false;
    }
    true
}

/// A hull's corners in the world: the model's axes are the ship's.
pub fn hull_points(s: &Ship) -> [V3; 4] {
    let p = s.world_pos();
    s.hull.map(|v| [0, 1, 2].map(|i| p[i] + ((s.right[i] * v[0] + s.down[i] * v[1] + s.fwd[i] * v[2]) >> 12)))
}

/// `collideLineToPlane`: whether any edge of `hero`'s hull crosses a face
/// of `other`'s (a point on the edge, in the face's plane, inside it by
/// the original's angle sum). The original's 32-bit products wrap.
fn hulls_touch(hero: &[V3; 4], other: &[V3; 4]) -> bool {
    let o = other;
    // Each edge from its first corner to its second.
    const EDGES: [[u8; 2]; 6] = [[1, 2], [0, 2], [3, 2], [0, 1], [0, 3], [1, 3]];
    let dot = |u: V3, v: V3| u[0].wrapping_mul(v[0]).wrapping_add(u[1].wrapping_mul(v[1])).wrapping_add(u[2].wrapping_mul(v[2]));
    // The hull's four faces, in the order its model lists them.
    for [i, j, k] in [[0, 1, 2], [1, 3, 2], [3, 0, 2], [3, 1, 0]] {
        let (p1, p2, p3) = (o[i], o[j], o[k]);
        let (u, v) = (fx::sub(p2, p1), fx::sub(p3, p1));
        let plane = [(u[1] * v[2] - u[2] * v[1]) >> 9, (u[2] * v[0] - u[0] * v[2]) >> 9, (u[0] * v[1] - u[1] * v[0]) >> 9];
        for [from, to] in EDGES {
            let start = hero[from as usize];
            let dir = fx::sub(hero[to as usize], start);
            let num = dot(fx::sub(p1, start), plane).wrapping_shl(12);
            let den = dot(dir, plane);
            if den == 0 {
                continue;
            }
            let alpha = num.wrapping_div(den);
            if !(0..=4096).contains(&alpha) {
                continue;
            }
            let x = [0, 1, 2].map(|n| start[n] + ((alpha * dir[n]) >> 12));
            let (r1, r2, r3) = (fx::sub(x, p1), fx::sub(x, p2), fx::sub(x, p3));
            if psx::get_ang(r1, r2) + psx::get_ang(r2, r3) + psx::get_ang(r3, r1) >= 30000 {
                return true;
            }
        }
    }
    false
}

/// Turns per step squared as full turns, for readers of the constants.
pub const _TURN: i32 = TURN;

/// Whether a flying ship at `p` over section `s` needs the rescue droid
/// (`DYNAM.C`): its offset from the original's best-path point, with a
/// drop below the track counted eight times over and a rise above it a
/// hundred-and-twenty-eighth, past 4000. An alternative test (a more
/// forgiving one, say) would slot in beside this one.
pub fn off_track(w: &World, s: u16, p: V3) -> bool {
    let best = psx::target_pos(p, w.center(w.next(s)), w.center(s));
    let mut d = fx::sub(best, p);
    if d[1] > 0 {
        d[1] >>= 7;
    } else {
        d = d.map(|c| c << 3);
    }
    psx::magnitude(d) > 4000
}

#[cfg(test)]
mod brake_tests {
    use super::*;

    #[test]
    fn native_brake_ramp_saturates_and_closes_each_side() {
        let mut ship = Ship::new(0, true);
        let opening: &[i32] = if crate::rate::PAL {
            &[38, 76, 114, 152, 190, 228, 256]
        } else {
            &[32, 64, 96, 128, 160, 192, 224, 256]
        };
        for &expected in opening {
            ship.brakes(&Input { brake_right: true, ..Default::default() });
            assert_eq!((ship.brake_right, ship.brake_left), (expected, 0));
        }
        ship.brakes(&Input { brake_left: true, brake_right: true, ..Default::default() });
        assert_eq!((ship.brake_right, ship.brake_left), (256, opening[0]));
        let closing: &[i32] = if crate::rate::PAL {
            &[218, 180, 142, 104, 66, 28, 0]
        } else {
            &[224, 192, 160, 128, 96, 64, 32, 0]
        };
        for &expected in closing {
            ship.brakes(&Input::default());
            assert_eq!((ship.brake_right, ship.brake_left), (expected, 0));
        }
        ship.brakes(&Input::default());
        assert_eq!((ship.brake_right, ship.brake_left), (0, 0));
    }
}

#[cfg(test)]
mod thrust_physics_tests {
    use super::*;
    #[test]
    fn native_thrust_force_feeds_grounded_and_airborne_acceleration() {
        let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p|p.into_inner());
        let bytes=std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
        let track=wo_format::Track::parse(&bytes).unwrap();let w=World::new::<false>(&track);
        let section=(0..track.sections.len() as u16).find(|&s| {
            let b=w.base_face(s);
            w.section(s).flags & section_flags::JUMP == 0 &&
            (w.face(b).flags|w.face(b+1).flags)&face_flags::BOOST==0
        }).unwrap();
        for airborne in [false,true] {
            let mut s=Ship::new(0,true);s.section=section;s.flags=flags::DIRECTION_FORWARD;
            let face=w.base_face(section)+1;let n=w.normal(face);
            let center=w.center(section);s.pos=fx::add(center,fx::along(n,200)).map(|x|x<<6);
            s.fwd=[1024,-2048,4096];s.thrust_mag=640;s.vel=[0;3];s.thrust=[-7,13,29];
            let mut expected_pose=s.clone();
            if !airborne {
                if let Some(hit)=wall::detect(&mut expected_pose,&w,w.base_face(section)) {
                    let mode=expected_pose.wall;
                    wall::respond(&mut expected_pose,&w,&hit,mode);
                }
            }
            let face=w.base_face(section)+(expected_pose.flags & flags::LEFT_SIDE == 0) as u16;
            let n=w.normal(face);
            let alpha=psx::plane_alpha(w.vertex(section,face,0),expected_pose.world_pos(),n);
            assert!(alpha>30,"fixture above track: {alpha}");
            if airborne{s.flags|=flags::FLYING;}
            let expected_force=[10240,-20480,40960];
            let expected_acc=if airborne {
                [expected_force[0]/s.attr.mass,(80000+expected_force[1])/s.attr.mass,expected_force[2]/s.attr.mass]
            } else {
                let a=alpha.max(50);let mut force=n.map(|c|c*TRACK_FLOAT*TRACK_MAGNET/a-c*TRACK_MAGNET);
                force[1]+=ON_TRACK_GRAVITY;
                [0,1,2].map(|i|(-expected_pose.vel[i])/s.attr.skid+(force[i]+expected_force[i])/s.attr.mass)
            }.map(|x|x*60/FR60);
            s.track_reaction(&w);
            assert_eq!(s.thrust,expected_force,"airborne={airborne}");
            assert_eq!(s.acc,expected_acc,"airborne={airborne}");
        }
    }
}
