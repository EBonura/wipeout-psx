//! Weapons: mines, rockets, homing missiles, the electro bolt, shields and
//! turbos, and the pickups that hand them out, as the original's
//! `WEAPON.C` runs them. Steps with the race at 30 Hz; positions are world
//! units and velocities world units per step; angles are the original's
//! 4096 to the turn.

use wo_format::{model, section_flags, sfx, NO_PICKUP, NO_SECTION};

use crate::fx::{Rng, V3};
use crate::particles::{kind as pk, Particles};
use crate::psx;
use crate::rate::FR60;
use crate::ship::{flags, Ship, SHIPS};
use crate::world::World;

pub mod kind {
    pub const NONE: u8 = 0;
    pub const MINE: u8 = 3;
    pub const MISSILE: u8 = 2;
    pub const ROCKET: u8 = 1;
    pub const SPECIAL: u8 = 4;
    pub const EBOLT: u8 = 5;
    pub const REV_CON: u8 = 7;
    pub const SHIELD: u8 = 8;
    pub const TURBO: u8 = 9;
    /// A remote ship holding something unspecified.
    pub const ANY: u8 = 1;
}

/// The original's weapon slots (`NO_ACTIVE_WEAPONS`): a shot, a mine still
/// to drop, or a remote ship's shot still to launch each take one.
const MAX: usize = 20;
/// Models per kind (`WEAPON.H`): a launch with none free fizzles.
pub(crate) const MINE_SHAPES: usize = 15;
pub(crate) const MINE_FIRST: usize = 4;
const ROCKET_SHAPES: usize = 4;
const MISSILE_SHAPES: usize = 4;
const SHIELD_SHAPES: usize = 3;
const EBOLT_SHAPES: usize = 3;
const MINE_COUNT: i32 = 5;
const MINE_DURATION: i32 = crate::rate::MINE_DURATION;
const MINE_RELEASE_RATE: i32 = 3;
const ROCKET_DURATION: i32 = crate::rate::ROCKET_DURATION;
const MISSILE_DURATION: i32 = crate::rate::MISSILE_DURATION;
pub const EBOLT_DURATION: i32 = crate::rate::EBOLT_DURATION;
const SHIELD_DURATION: i32 = crate::rate::SHIELD_DURATION;
/// A remote ship's shot launches this many frames after its decision
/// (`WEAPON_DELAY`, FR40), its mines that much later than the player's.
const AI_DELAY: i32 = crate::rate::WEAPON_DELAY;
const PICKUP_COOLDOWN: i32 = 30;
pub const MAX_PICKUPS: usize = 64;
const SHIP_EXPLODE: i32 = -1;
const TRACK_EXPLODE: i32 = -2;

#[derive(Copy, Clone, PartialEq, Eq)]
enum State {
    /// Counting down to its launch (`InitRocket` and friends), a mine's
    /// drop, or a shield's first frame.
    Waiting,
    Flying,
}

#[derive(Copy, Clone)]
pub struct Weapon {
    kind: u8,
    state: State,
    pub timer: i32,
    owner: u8,
    target: u8,
    section: u16,
    pub pos: V3,
    vel: V3,
    acc: V3,
    /// Heading and pitch (the original's units).
    hdg: i32,
    pitch: i32,
    /// For drawing: Q20 pitch, yaw, roll.
    pub angle: V3,
    /// Stable native WeaponData record and WeaponShape identities.
    allocation: u8,
    model_slot: u8,
    /// A mine's model slot (its drift's phase).
    slot: u8,
    /// The model drawn, if any.
    pub model: Option<usize>,
}

const NO_TARGET: u8 = 0xFF;

const EMPTY: Weapon = Weapon {
    kind: 0,
    state: State::Waiting,
    timer: 0,
    owner: 0,
    target: NO_TARGET,
    section: NO_SECTION,
    pos: [0; 3],
    vel: [0; 3],
    acc: [0; 3],
    hdg: 0,
    pitch: 0,
    angle: [0; 3],
    allocation: 0,
    model_slot: 0,
    slot: 0,
    model: None,
};

#[derive(Copy, Clone)]
struct ModelPose {
    pos: V3,
    angle: V3,
    owner: u8,
    timer: i32,
}
const EMPTY_POSE: ModelPose = ModelPose { pos: [0; 3], angle: [0; 3], owner: 0, timer: 0 };
const MODEL_SLOTS: usize = 29;

pub struct Weapons {
    pub list: [Weapon; MAX],
    pub count: usize,
    slot_pos: [V3; MAX],
    slot_model: [u8; MAX],
    models_used: u32,
    shield_loops: u8,
    model_pose: [ModelPose; MODEL_SLOTS],
    /// Set when the player was hit this step (the camera shakes).
    pub player_hit: bool,
}

pub struct Pickups {
    pub active: [bool; MAX_PICKUPS],
    cooldown: [i32; MAX_PICKUPS],
    sections: [u16; MAX_PICKUPS],
    face_ids: [u16; MAX_PICKUPS],
    pub face_active: [bool; MAX_PICKUPS],
    pub colors: [u32; MAX_PICKUPS],
    phase: [i16; MAX_PICKUPS],
    pub count: usize,
}

impl Pickups {
    pub fn new(count: usize) -> Self {
        Self { active: [true; MAX_PICKUPS], cooldown: [0; MAX_PICKUPS],
            sections: [NO_SECTION; MAX_PICKUPS], face_ids: core::array::from_fn(|i|i as u16),
            face_active: [false; MAX_PICKUPS], colors: [0x808080; MAX_PICKUPS],
            phase: [0; MAX_PICKUPS], count: count.min(MAX_PICKUPS) }
    }

    pub fn for_world(w: &World) -> Self {
        let mut out = Self::new(0);
        let mut section = 0u16;
        for _ in 0..w.track.sections.len() {
            out.add_section(w, section);
            let junction = w.section(section).junction;
            if junction != NO_SECTION {
                let mut branch = junction;
                let mut ended = false;
                for _ in 0..w.track.sections.len() {
                    out.add_section(w, branch);
                    branch = w.next(branch);
                    if w.section(branch).junction != NO_SECTION { ended = true; break; }
                }
                assert!(ended, "native grid branch does not end");
            }
            section = w.next(section);
            if section == 0 { return out; }
        }
        panic!("native grid main path does not close");
    }

    fn add_section(&mut self, w: &World, section: u16) {
        let base = w.base_face(section);
        for (face, flag, initial) in [
            (w.face(base), wo_format::face_flags::PICKUP_LEFT, 0x7523ff),
            (w.face(base + 1), wo_format::face_flags::PICKUP_RIGHT, 0x75ee54),
        ] {
            if face.flags & flag == 0 { continue; }
            assert_ne!(face.pickup, NO_PICKUP);
            assert!(self.count < MAX_PICKUPS, "native grid record capacity exceeded");
            assert!((face.pickup as usize) < MAX_PICKUPS);
            self.sections[self.count] = section;
            self.face_ids[self.count] = face.pickup;
            self.face_active[face.pickup as usize] = true;
            self.colors[face.pickup as usize] = initial;
            self.count += 1;
        }
    }

    pub fn section(&self, i: usize) -> u16 { self.sections[i] }
    pub fn face_id(&self, i: usize) -> u16 { self.face_ids[i] }

    /// PAL CycleWeaponGrids colors before advancing its signed cooldown
    /// and phase. Rendering only reads this completed-callback snapshot.
    pub fn step(&mut self, special: bool) {
        for i in 0..self.count {
            let face = self.face_ids[i] as usize;
            self.colors[face] = if self.cooldown[i] < 0 || special { 0x808080 } else {
                let a = self.phase[i] as i32;
                let c = |angle: i32| ((crate::psx::rsin(angle) >> 5) + 128).clamp(0, 255) as u32;
                c(a) | (((crate::psx::rcos(a) >> 5) + 128).clamp(0, 255) as u32) << 8 | c(a.wrapping_neg()) << 16
            };
            if self.cooldown[i] < 0 { self.cooldown[i] += 1; }
            self.active[i] = self.cooldown[i] >= 0;
            self.face_active[face] = self.active[i] && !special;
            self.phase[i] = self.phase[i].wrapping_add(crate::rate::PICKUP_CYCLE_STEP);
        }
    }

    /// Takes pickup `i` if it is there.
    pub fn collect(&mut self, i: u16) -> bool {
        let i = i as usize;
        if i >= self.count || !self.active[i] {
            return false;
        }
        self.active[i] = false;
        self.cooldown[i] = -PICKUP_COOLDOWN;
        true
    }
}

/// Profiling builds made with `cargo wo build --test-weapon KIND` hand the player
/// that weapon at every pickup (frames of one weapon); never in a shipping
/// build.
pub const TEST: Option<u8> = match option_env!("WO_TEST_WEAPON") {
    Some(k) if cfg!(feature = "emulator-telemetry") && k.len() == 1 => Some(k.as_bytes()[0] - b'0'),
    _ => None,
};

/// Profiling builds made with WO_TEST_EXPLODE set blow up a ship-hit
/// explosion on the player every two seconds (frames of the effect at a
/// known distance); never in a shipping build.
pub const TEST_EXPLODE: bool = cfg!(feature = "emulator-telemetry") && option_env!("WO_TEST_EXPLODE").is_some();

/// What a pickup holds (`GetNewWeapon`). The original's narrower table for
/// a shielded ship is never reached (its caller needs an empty hand).
pub fn random<const TWO: bool>(rng: &mut Rng) -> u8 {
    match rng.range(0, if TWO { 70 } else { 65 }) {
        0..=16 => kind::ROCKET,
        17..=34 => kind::MINE,
        35..=44 => kind::SHIELD,
        45..=52 => kind::MISSILE,
        53..=58 => kind::TURBO,
        59..=64 => kind::EBOLT,
        65..=68 => kind::REV_CON,
        _ => kind::SPECIAL,
    }
}

/// The announcer's name for a weapon, where the sound bank has one: a
/// rival about to fire it, or the player picking it up. The bolt is
/// announced as SHOCKWAVE. Shield and turbo have no name sample.
pub fn voice(k: u8) -> Option<u8> {
    use wo_format::sfx;
    match k {
        kind::MINE => Some(sfx::VOICE_MINES),
        kind::ROCKET => Some(sfx::VOICE_ROCKETS),
        kind::MISSILE => Some(sfx::VOICE_MISSILE),
        kind::EBOLT => Some(sfx::VOICE_SHOCKWAVE),
        kind::REV_CON => Some(sfx::VOICE_REVCON),
        kind::SPECIAL => Some(sfx::VOICE_SPECIAL),
        _ => None,
    }
}

/// Whether `a` and `b` are within `r` once each axis is shifted down by
/// `shift` (the original's hit tests).
fn near(a: V3, b: V3, shift: u32, r: i32) -> bool {
    // Native GetMagnitude uses the quantized SDK SquareRoot0, not a
    // mathematical radius. For example [100,0,0] has magnitude99. An axis
    // rejection at100 wrongly skips the native hit before ordinal search.
    // Shared original/PAL rule; needs NTSC retail confirmation.
    let d = [0, 1, 2].map(|i| a[i].wrapping_sub(b[i]) >> shift);
    psx::magnitude(d) < r
}

impl Weapons {
    pub const fn new() -> Self {
        Self { list: [EMPTY; MAX], count: 0, slot_pos: [[0; 3]; MAX], slot_model: [0; MAX], models_used: 0, shield_loops: 0, model_pose: [EMPTY_POSE; MODEL_SLOTS], player_hit: false }
    }

    fn add(&mut self, owner: usize, kind: u8, timer: i32) -> bool {
        if self.count == MAX {
            return false;
        }
        let mut allocation = 0;
        let mut at = 0;
        while at < self.count && self.list[at].allocation == allocation {
            allocation += 1;
            at += 1;
        }
        self.list.copy_within(at..self.count, at + 1);
        self.list[at] = Weapon {
            kind, timer, owner: owner as u8, allocation,
            pos: self.slot_pos[allocation as usize], model_slot: self.slot_model[allocation as usize], ..EMPTY
        };
        self.count += 1;
        true
    }

    /// `FireWeapon`: ship `owner` uses `kind`. A rocket, missile or bolt
    /// launches in this step's weapon update (a remote ship's 40 frames
    /// later); mines drop every third frame from the next but one; a
    /// shield goes up from the next frame. Nothing happens if every slot
    /// is taken (the weapon is kept).
    pub fn fire(&mut self, ships: &mut [Ship; SHIPS], owner: usize, kind: u8, player: usize) {
        self.fire_ship(&mut ships[owner], owner, kind, player);
    }

    pub fn fire_ship(&mut self, s: &mut Ship, owner: usize, kind: u8, player: usize) {
        let remote = !s.player && owner != player;
        match kind {
            kind::ROCKET | kind::MISSILE | kind::EBOLT | kind::REV_CON => {
                if !self.add(owner, kind, if remote { AI_DELAY } else { 1 }) {
                    return;
                }
                if !remote {
                    crate::audio::play(if matches!(kind, kind::EBOLT | kind::REV_CON) { sfx::EBOLT } else { sfx::MISSILE_FIRE });
                }
            }
            kind::MINE => {
                // As many mines as there are slots; the weapon is spent only
                // once all five are placed.
                let mut placed = 0;
                for i in 1..=MINE_COUNT {
                    let t = i * MINE_RELEASE_RATE + if remote { AI_DELAY } else { 0 };
                    if !self.add(owner, kind, t) {
                        break;
                    }
                    placed += 1;
                }
                if placed < MINE_COUNT {
                    return;
                }
            }
            kind::SPECIAL => {
                if !self.add(owner, kind, 1) { return; }
            }
            kind::SHIELD => {
                // FireWeapon reserves a record and raises protection before
                // InitShield tries its three models. If model allocation fails,
                // the record ends but native protection remains raised.
                if !self.add(owner, kind, 1) {
                    return;
                }
                s.flags |= flags::SHIELDED;
            }
            kind::TURBO => {
                // Native Turbo requires a free record but does not occupy it.
                if self.count == MAX { return; }
                s.vel = [0, 1, 2].map(|i| s.vel[i] + ((s.fwd[i] << 3) * FR60) / 50);
                if !remote {
                    // The launch sample an octave down (the original's 0x400).
                    crate::audio::play_pitched(sfx::MISSILE_FIRE, 2048);
                }
            }
            _ => return,
        }
        if kind != kind::TURBO { s.have_fired = kind as i16; }
        s.weapon = kind::NONE;
    }

    /// Control.c's remote decision boundary, before remaining driver physics.
    pub(crate) fn dispatch_remote(&mut self, ship: &mut Ship, i: usize, player: usize, head: Option<[usize; 2]>) {
        // A remote ship's decision to fire.
        let request = core::mem::take(&mut ship.fire_request);
        if target_allowed(i, head) && request != 0 && !ship.player {
            let k = request & 0x7F;
            // Control selects the hand before FireWeapon attempts reservation.
            ship.weapon = k;
            if matches!(k, kind::MISSILE | kind::EBOLT | kind::REV_CON) {
                // Native remote decisions set targetShip to ownShip even
                // when their MASTER progress policy compares serialShip.
                ship.weapon_target = player as u8;
            }
            if request & 0x80 != 0 {
                // A remote ship about to fire is announced.
                if let Some(voice) = voice(k) {
                    crate::audio::play(voice);
                }
            }
            self.fire_ship(ship, i, k, player);
        }
    }

    /// InitShield starts its loop only when a model was allocated. Protection
    /// can remain raised after a failed allocation without a model or sound.
    pub fn shield_model_active(&self, owner: usize) -> bool {
        self.list[..self.count].iter().any(|w| {
            w.kind == kind::SHIELD && w.owner as usize == owner && w.state == State::Flying
        })
    }

    /// InitShield starts the loop; only UpdateShield expiry stops it.
    /// Weapon2Mine's unrelated record-zero clear has no KillNote call.
    pub fn shield_loop_active(&self, owner: usize) -> bool {
        self.shield_loops & (1 << owner) != 0
    }

    #[inline(never)]
    pub fn step(&mut self, ships: &mut [Ship; SHIPS], player: usize, w: &World, particles: &mut Particles, rng: &mut Rng, head: Option<[usize; 2]>) {
        // Native UpdateWeapons visits fixed allocation slots in ascending order.
        // Keep dead entries until this pass ends so clearing slot zero cannot
        // change which slot the current iterator visits next.
        for i in 0..self.count {
            if self.list[i].timer <= 0 {
                continue;
            }
            let mut wp = self.list[i];
            let alive = match wp.state {
                State::Waiting => {
                    if wp.kind == kind::SPECIAL {
                        for (id, ship) in ships.iter_mut().enumerate() {
                            if id != wp.owner as usize {
                                ship.combat_attr |= 2;
                                ship.special_count = crate::rate::SPECIAL_DURATION as i16;
                            }
                        }
                        false
                    } else {
                        self.launch(&mut wp, ships, player, w)
                    }
                }
                State::Flying => {
                    // UpdateMine colors after decrement, before impact tests.
                    // count==0 returns before touching the shared model colors.
                    if wp.kind == kind::MINE && wp.timer > 1 {
                        crate::mine_lights::update_model(wp.model_slot, wp.timer - 1);
                    }
                    let alive = wp.fly(ships, player, w, particles, rng, &mut self.player_hit, head);
                    // Native projectile expiry releases the model but still
                    // finishes this callback's collision pass. Ship/track
                    // impacts return early with a negative explosion count.
                    let mine_pass = alive || wp.timer == 0;
                    if mine_pass && matches!(wp.kind, kind::ROCKET | kind::MISSILE | kind::EBOLT | kind::REV_CON) && self.hit_mine(&wp) {
                        crate::audio::play_at(sfx::EXPLOSION_2, wp.pos);
                        wp.timer = TRACK_EXPLODE;
                        false
                    } else {
                        alive
                    }
                }
            };
            if wp.state == State::Flying {
                self.model_pose[wp.model_slot as usize] = ModelPose {
                    pos: wp.pos, angle: wp.angle, owner: wp.owner, timer: wp.timer,
                };
            }
            self.slot_pos[wp.allocation as usize] = wp.pos;
            self.slot_model[wp.allocation as usize] = wp.model_slot;
            // Init failure has no model to release; in-flight expiry/hits do.
            if !alive && wp.state == State::Flying {
                if wp.kind == kind::SHIELD { self.shield_loops &= !(1 << wp.owner); }
                self.models_used &= !(1 << wp.model_slot);
            }
            if !alive || self.list[i].timer == 0 {
                if wp.timer >= 0 { wp.timer = 0; }
                wp.model = None;
            }
            self.list[i] = wp;
        }
        self.compact();
    }

    /// Native records draw the shared WeaponShape skeleton last written by
    /// its update, including a writer whose record expired later that pass.
    pub fn draw_pose(&self, wp: &Weapon) -> (V3, V3, usize, i32) {
        let pose = self.model_pose[wp.model_slot as usize];
        (pose.pos, pose.angle, pose.owner as usize, pose.timer)
    }

    /// Read the model-owned color; record compaction and draw count cannot change it.
    pub fn mine_light(&self, wp: &Weapon) -> Option<u8> {
        crate::mine_lights::model_red(wp.model_slot)
    }

    fn compact(&mut self) {
        let mut live = 0;
        for i in 0..self.count {
            if self.list[i].timer != 0 {
                self.list[live] = self.list[i];
                live += 1;
            }
        }
        self.count = live;
    }

    /// Outer native AddEffects pass, after weapon controls and ship contact.
    /// Negative records retain their allocation until emission clears them.
    pub fn effects(&mut self, particles: &mut Particles, ships: &[Ship; SHIPS]) {
        self.effects_with_rng(particles, ships, &mut Rng::global());
    }

    pub fn effects_with_rng(&mut self, particles: &mut Particles, ships: &[Ship; SHIPS], rng: &mut Rng) {
        for i in 0..self.count {
            let wp = &self.list[i];
            if wp.timer > 0 {
                if matches!(wp.kind, kind::ROCKET | kind::MISSILE | kind::EBOLT | kind::REV_CON) {
                    particles.trail_with_rng(wp.pos, wp.vel, match wp.kind { kind::EBOLT => pk::EBOLT, kind::REV_CON => pk::GREENY, _ => pk::SMOKE }, rng);
                }
                continue;
            }
            if !matches!(wp.timer, SHIP_EXPLODE | TRACK_EXPLODE) { continue; }
            let (colors, carry) = if wp.timer == SHIP_EXPLODE {
                (if matches!(wp.kind, kind::EBOLT | kind::REV_CON) { pk::GREENY } else { pk::FIRE_WHITE }, ships[wp.target as usize].vel.map(|c| c >> 6))
            } else {
                (match wp.kind { kind::EBOLT => pk::EBOLT, kind::REV_CON => pk::GREENY, _ => pk::FIRE }, [0; 3])
            };
            if particles.explosion_batch_with_rng(wp.pos, colors, carry, rng) {
                // The native return skips both the reset and later records.
                self.compact();
                return;
            }
            self.list[i].timer = 0;
        }
        self.compact();
    }

    /// `Weapon2Mine` considers every positive-count mine, including a queued
    /// mine. A hit clears original allocation zero, not the encountered mine.
    /// The caller separately explodes the projectile.
    fn hit_mine(&mut self, wp: &Weapon) -> bool {
        let hit = self.list[..self.count].iter()
            .any(|m| m.kind == kind::MINE && m.timer > 0 && near(m.pos, wp.pos, 2, 30));
        if hit {
            // Native uses weaponIndex->currentWeapon even when record zero is
            // inactive. That stale identity can release another live model.
            self.models_used &= !(1 << self.slot_model[0]);
            self.models_used &= !(1 << wp.model_slot);
            if let Some(first) = self.list[..self.count].iter_mut().find(|m| m.allocation == 0) {
                first.timer = 0;
                first.model = None;
            }
        }
        hit
    }

    /// `InitRocket`, `InitMissile`, `InitElecBolt`, `InitMine`,
    /// `InitShield`: count down, then take a model and launch from the
    /// ship (no move this step).
    fn launch(&mut self, wp: &mut Weapon, ships: &[Ship; SHIPS], player: usize, w: &World) -> bool {
        if wp.timer > 1 {
            wp.timer -= 1;
            return true;
        }
        let ship = &ships[wp.owner as usize];
        let (offset, shapes, duration) = match wp.kind {
            kind::ROCKET => (0, ROCKET_SHAPES, ROCKET_DURATION),
            kind::MISSILE => (19, MISSILE_SHAPES, MISSILE_DURATION),
            kind::EBOLT | kind::REV_CON => (26, EBOLT_SHAPES, EBOLT_DURATION),
            kind::SHIELD => (23, SHIELD_SHAPES, SHIELD_DURATION),
            _ => (MINE_FIRST, MINE_SHAPES, MINE_DURATION),
        };
        let Some(model_slot) = (offset..offset + shapes).find(|&slot| self.models_used & (1 << slot) == 0) else {
            return false;
        };
        wp.model_slot = model_slot as u8;
        self.models_used |= 1 << model_slot;
        wp.state = State::Flying;
        wp.timer = duration;
        wp.section = ship.section;
        wp.pos = ship.world_pos();
        wp.hdg = ship.angle[1] >> 8;
        wp.pitch = ship.angle[0] >> 8;
        wp.angle = ship.angle;
        wp.vel = ship.vel.map(|c| c >> 6);
        match wp.kind {
            kind::SHIELD => {
                wp.model = Some(model::SHIELD);
                self.shield_loops |= 1 << wp.owner;
            }
            kind::MINE => {
                wp.slot = (model_slot - 4) as u8;
                wp.hdg = 0;
                wp.angle = [0; 3];
                wp.vel = [0; 3];
                wp.model = Some(model::MINE);
                if wp.owner as usize == player || ships[wp.owner as usize].player {
                    crate::audio::play(sfx::MINE_DROP);
                }
            }
            kind::ROCKET | kind::MISSILE => {
                wp.acc = fire_vector(ship, w).map(|c| c * 60 / FR60);
                wp.target = if wp.kind == kind::MISSILE { ship.weapon_target } else { NO_TARGET };
                wp.model = Some(if wp.kind == kind::MISSILE { model::MISSILE } else { model::ROCKET });
            }
            _ => {
                wp.acc = ship.fwd.map(|c| (c >> 8) * 60 / FR60);
                wp.target = ship.weapon_target;
                wp.model = Some(model::EBOLT);
            }
        }
        true
    }
}

/// `GetFireVector`: a step along the nose (a 64th of it), lowered to keep
/// the shot at the ship's height over the track.
fn fire_vector(ship: &Ship, w: &World) -> V3 {
    let base = w.base_face(ship.section);
    let p = ship.world_pos();
    let n = w.normal(base);
    let on = w.vertex(ship.section, base, 0);
    let t = [0, 1, 2].map(|i| p[i] + (ship.fwd[i] >> 6));
    let alpha = ((psx::plane_alpha(on, t, n) * 31) >> 5) - psx::plane_alpha(on, p, n);
    [0, 1, 2].map(|i| t[i] - ((alpha * n[i]) >> 12) - p[i])
}

impl Weapon {
    /// The ship that fired it (a shield's: the ship it covers).
    pub fn owner(&self) -> usize {
        self.owner as usize
    }

    /// A homing shot turns a quarter of the way to its target a step, then
    /// accelerates along its nose (`UpdateMissile`, `UpdateElecBolt`).
    fn steer(&mut self, ships: &[Ship; SHIPS]) {
        let (mut vhdg, mut vpitch) = (0, 0);
        if self.target != NO_TARGET {
            let t = ships[self.target as usize].world_pos();
            let d = [0, 1, 2].map(|i| (t[i] - self.pos[i]) >> 3);
            let flat = psx::sqrt0(d[0] * d[0] + d[2] * d[2]);
            vhdg = -psx::ratan2(d[0], d[2]) - self.hdg;
            vpitch = -psx::ratan2(d[1], flat) - self.pitch;
        }
        let wrap = |a: i32| if a > 2048 { a - 4096 } else if a < -2048 { a + 4096 } else { a };
        self.hdg = psx::ang((self.hdg + (wrap(vhdg) >> 2)) << 8) >> 8;
        self.pitch = psx::ang((self.pitch + (wrap(vpitch) >> 2)) << 8) >> 8;
        let (sh, ch) = (psx::rsin(self.hdg), psx::rcos(self.hdg));
        let (sp, cp) = (psx::rsin(self.pitch), psx::rcos(self.pitch));
        self.acc = [(-sh * cp) >> 16, -sp >> 4, (ch * cp) >> 16].map(|c| c * 60 / FR60);
        self.angle = [self.pitch << 8, self.hdg << 8, 0];
    }

    /// The shot's move: acceleration, drag (`>> drag`), the step.
    fn advance(&mut self, drag: u32) {
        self.vel = [0, 1, 2].map(|i| self.vel[i] + self.acc[i]);
        self.vel = self.vel.map(|c| c - (c >> drag));
        self.pos = [0, 1, 2].map(|i| self.pos[i] + self.vel[i]);
    }

    /// Eases a shot toward 200 units over the base, half the error a step.
    fn hover(&mut self, w: &World) {
        let base = w.base_face(self.section);
        let n = w.normal(base);
        let alpha = psx::plane_alpha(w.vertex(self.section, base, 0), self.pos, n);
        if alpha < 2000 {
            self.pos = [0, 1, 2].map(|i| self.pos[i] + (((200 - alpha) * n[i]) >> 13));
        }
    }

    /// `FindNearestSection`: the shot's section, searched in three dimensions.
    fn track_section(&mut self, w: &World) {
        self.section = w.nearest_section(self.pos, self.section, false).0;
    }

    /// Below any face of its section (rockets fly over jumps' gaps).
    fn hit_track(&self, w: &World) -> bool {
        let s = w.section(self.section);
        if self.kind == kind::ROCKET && s.flags & section_flags::JUMP != 0 {
            return false;
        }
        (s.face_start..s.face_start + s.face_count).any(|f| psx::plane_alpha(w.vertex(self.section, f, 0), self.pos, w.normal(f)) <= 0)
    }

    /// The first other ship within reach: a rocket or a mine 400 units, a
    /// missile or a bolt 800 (the original's shifts before its test of 100).
    fn hit_ship(&self, ships: &[Ship; SHIPS], head: Option<[usize; 2]>) -> Option<usize> {
        let shift = if matches!(self.kind, kind::MISSILE | kind::EBOLT | kind::REV_CON) { 3 } else { 2 };
        (0..SHIPS).find(|&i| i != self.owner as usize && target_allowed(i, head) && near(ships[i].world_pos(), self.pos, shift, 100))
    }

    /// One step in flight; false when spent.
    fn fly(&mut self, ships: &mut [Ship; SHIPS], player: usize, w: &World, _particles: &mut Particles, rng: &mut Rng, player_hit: &mut bool, head: Option<[usize; 2]>) -> bool {
        match self.kind {
            kind::SHIELD => {
                // `UpdateShield`: round the ship (ahead of the cockpit when
                // seen from it), down when its count runs out.
                let owner = &mut ships[self.owner as usize];
                let p = owner.world_pos();
                self.pos = if owner.flags & flags::VIEW_INTERNAL != 0 { [0, 1, 2].map(|i| p[i] + (owner.fwd[i] >> 6)) } else { p };
                self.angle = owner.angle;
                self.timer -= 1;
                if self.timer == 0 {
                    owner.flags &= !flags::SHIELDED;
                    return false;
                }
                return true;
            }
            kind::MINE => {
                // `UpdateMine`: spent when its count runs out; drifts sideways
                // and spins while it lies.
                self.timer -= 1;
                if self.timer == 0 {
                    return false;
                }
                self.pos[0] += psx::sar(psx::rsin((self.slot as i32 + 4) * 400 + self.timer * 40), 9);
                self.hdg = psx::ang((self.hdg + 128) << 8) >> 8;
                self.angle = [0, self.hdg << 8, 0];
            }
            kind::ROCKET => {
                self.track_section(w);
                self.advance(5);
                self.hover(w);
                self.timer -= 1;

            }
            kind::MISSILE => {
                self.steer(ships);
                self.track_section(w);
                self.advance(2);
                self.hover(w);
                self.timer -= 1;

            }
            _ => {
                self.steer(ships);
                self.advance(2);
                self.track_section(w);
                self.hover(w);
                self.timer -= 1;

            }
        }

        if let Some(hit) = self.hit_ship(ships, head) {
            let ebolt = matches!(self.kind, kind::EBOLT | kind::REV_CON);
            // The player hears a rocket hit its own ship as-is, everything
            // else from the blast; the bolt makes no sound on a ship.
            if !ebolt {
                if ships[hit].player && self.kind == kind::ROCKET {
                    crate::audio::rocket_hit();
                } else {
                    crate::audio::play_at(sfx::EXPLOSION_1, self.pos);
                }
            }
            // A ship explosion: white fire (green for the bolt), carried along
            // at the ship's speed once the hit has slowed it, as the original's
            // effects pass sees it (vel is Q6 per step).
            self.target = hit as u8;
            if ships[hit].flags & flags::SHIELDED != 0 {
                crate::shield::hit(hit, self.pos);
                self.timer = SHIP_EXPLODE;
                return false;
            }
            // HIT CONFIRMATION (events.rs): a shot a human fired found another
            // ship (seat 0 the first human, 1 the second in a split screen).
            // Not a mine, which lies on the track and finds a ship long after
            // it was dropped, often out of sight; not a hit a shield took.
            let owner = self.owner();
            if self.kind != kind::MINE && ships[owner].player && hit != owner {
                crate::events::landed((owner != player) as usize, hit);
            }
            let target = &mut ships[hit];
            if hit == player && !ebolt {
                *player_hit = true;
            } else if target.player && !ebolt {
                // A split screen's second human: their camera shakes the same.
                target.shake_request = 20;
            }
            match self.kind {
                kind::MINE => {
                    if target.player {
                        target.vel = target.vel.map(|c| c - (c >> 3));
                    } else {
                        target.speed >>= 3;
                    }
                }
                kind::ROCKET | kind::MISSILE => {
                    if target.player {
                        target.vel = target.vel.map(|c| c - ((c * 3) >> 2));
                        // A roll of 0..249 (the original's units, Q12 turns a frame).
                        target.ang_vel[2] += (rng.range(0, 32768) % 250) << 8;
                        // The native human branch also draws and stores ahdg.
                        // Player control does not apply that field as steering.
                        target.turn_rate_from_hit = (rng.range(0, 32768) - 16384) >> 1;
                    } else {
                        target.speed >>= 5;
                        // A rocket rolls the ship by 0..249, a missile by 5000,
                        // and both kick its heading by up to two turns either
                        // way, which decays an eighth a frame.
                        target.ang_vel[2] += if self.kind == kind::MISSILE { 5000 << 8 } else { (rng.range(0, 32768) % 250) << 8 };
                        target.turn_rate_from_hit = (rng.range(0, 32768) - 16384) >> 1;
                    }
                }
                kind::REV_CON => {
                    target.combat_attr |= 1;
                    target.reverse_count = crate::rate::REV_CON_DURATION as i16;
                }
                _ => {
                    target.flags |= flags::ELECTROED;
                    target.ebolt_timer = EBOLT_DURATION;
                }
            }
            self.timer = SHIP_EXPLODE;
            return false;
        }
        if self.kind != kind::MINE && self.hit_track(w) {
            crate::audio::play_at(sfx::EXPLOSION_2, self.pos);
            // The original's track explosion: fire, or the bolt's own.
            self.timer = TRACK_EXPLODE;
            return false;
        }
        self.timer > 0
    }
}

/// Native head-to-head eligibility is the actual owner/serial pair; other
/// race modes retain the original whole-fleet search. Visibility is unrelated.
#[inline(always)]
pub(crate) fn target_allowed(ship: usize, head: Option<[usize; 2]>) -> bool {
    match head {
        Some([owner, serial]) => ship == owner || ship == serial,
        None => true,
    }
}

/// `MissileLock`: the ship a player's homing weapon locks, the nearest
/// ahead by section within ten, searched from the last ship to the first.
/// Across a junction it walks the sections (taking the branch when the
/// player is on the main line).
pub fn find_target(ships: &[Ship; SHIPS], me: usize, w: &World) -> u8 {
    find_target_in(ships, me, w, None)
}

/// [`find_target`] for a split screen: its own copy, built for size.
#[inline(never)]
#[optimize(size)]
pub fn find_target_split(ships: &[Ship; SHIPS], me: usize, w: &World, head: Option<[usize; 2]>) -> u8 {
    find_target_in(ships, me, w, head)
}

#[inline(always)]
fn find_target_in(ships: &[Ship; SHIPS], me: usize, w: &World, head: Option<[usize; 2]>) -> u8 {
    use section_flags::JUNCTION;
    let (mut best, mut near) = (999, NO_TARGET);
    let mine = ships[me].section;
    let on_branch = w.section(mine).flags & JUNCTION != 0;
    for i in (0..SHIPS).rev() {
        if i == me || !target_allowed(i, head) {
            continue;
        }
        let theirs = ships[i].section;
        let d = if on_branch == (w.section(theirs).flags & JUNCTION != 0) {
            w.section(theirs).num as i32 - w.section(mine).num as i32
        } else {
            let mut s = mine;
            let mut found = 999;
            for k in 0..10 {
                let j = w.section(s).junction;
                s = if !on_branch && j != NO_SECTION { j } else { w.next(s) };
                if s == theirs {
                    found = k;
                    break;
                }
            }
            found
        };
        if d > 0 && d < best {
            best = d;
            near = i as u8;
        }
    }
    if best < 10 {
        near
    } else {
        NO_TARGET
    }
}

/// The pickup under a ship, if its current base face half has one.
pub fn pickup_under<const SPLIT: bool>(ship: &Ship, w: &World) -> u16 {
    let mut face = w.base_face(ship.section);
    if ship.flags & flags::LEFT_SIDE == 0 {
        face += 1;
    }
    let f = w.face(face);
    if f.flags & (wo_format::face_flags::PICKUP_LEFT | wo_format::face_flags::PICKUP_RIGHT) != 0 {
        f.pickup
    } else {
        NO_PICKUP
    }
}

#[cfg(test)]
mod shield_pool_tests {
    use super::*;

    fn fleet() -> [Ship; SHIPS] {
        core::array::from_fn(|i| Ship::new(i as u8, i == 0))
    }

    #[test]
    fn no_weapon_record_retains_held_shield_without_protection() {
        let mut ships = fleet();
        ships[0].weapon = kind::SHIELD;
        let mut pool = Weapons::new();
        for _ in 0..MAX {
            assert!(pool.add(1, kind::ROCKET, AI_DELAY));
        }
        pool.fire(&mut ships, 0, kind::SHIELD, 0);
        assert_eq!(ships[0].weapon, kind::SHIELD);
        assert_eq!(ships[0].flags & flags::SHIELDED, 0);
        assert_eq!(pool.count, MAX);
    }

    #[test]
    fn reserved_shields_allocate_models_in_update_order_and_failed_model_keeps_protection() {
        let _world_lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let path = std::env::var("WO_SHIELD_TRACK").expect("owner-cooked track fixture path");
        let bytes = std::fs::read(path).unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let world = World::new::<false>(&track);
        let mut ships = fleet();
        let mut pool = Weapons::new();
        for owner in 0..4 {
            ships[owner].weapon = kind::SHIELD;
            pool.fire(&mut ships, owner, kind::SHIELD, 0);
            assert_eq!(ships[owner].weapon, kind::NONE);
            assert_ne!(ships[owner].flags & flags::SHIELDED, 0);
            assert!(!pool.shield_model_active(owner));
        }
        // Waiting records do not consume models before InitShield runs.
        assert_eq!(pool.count, 4);
        let mut particles = Particles::new();
        let mut rng = Rng::new(7);
        pool.step(&mut ships, 0, &world, &mut particles, &mut rng, None);
        assert_eq!(pool.count, SHIELD_SHAPES);
        for owner in 0..3 {
            assert!(pool.shield_model_active(owner));
            assert!(pool.shield_loop_active(owner));
        }
        assert!(!pool.shield_model_active(3));
        assert!(!pool.shield_loop_active(3));
        assert_ne!(ships[3].flags & flags::SHIELDED, 0);
        for _ in 0..SHIELD_DURATION {
            pool.step(&mut ships, 0, &world, &mut particles, &mut rng, None);
        }
        assert_eq!(pool.count, 0);
        for owner in 0..3 {
            assert_eq!(ships[owner].flags & flags::SHIELDED, 0);
            assert!(!pool.shield_loop_active(owner));
        }
        // Failed model allocation has no UpdateShield callback to clear it.
        assert_ne!(ships[3].flags & flags::SHIELDED, 0);
        assert!(!pool.shield_model_active(3));
        for _ in 0..SHIELD_DURATION {
            pool.step(&mut ships, 0, &world, &mut particles, &mut rng, None);
        }
        assert_ne!(ships[3].flags & flags::SHIELDED, 0);
    }
}

#[cfg(test)]
mod head_target_tests {
    use super::*;

    #[test]
    fn lock_uses_actual_reversed_human_ids_not_hidden_or_visible_ai() {
        let _world_lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let bytes = std::fs::read(
            std::env::var("WO_WEAPON_TRACK").expect("owner-cooked track fixture path"),
        )
        .unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let world = World::new::<false>(&track);
        for [owner, serial] in [[7, 6], [6, 7]] {
            let head = Some([owner, serial]);
            let mut ships: [Ship; SHIPS] =
                core::array::from_fn(|i| Ship::new(i as u8, i == owner || i == serial));
            let next = world.next(0);
            ships[owner].section = 0;
            ships[serial].section = world.next(next);
            ships[2].section = next;
            ships[2].flags &= !flags::VISIBLE;
            assert_eq!(find_target_in(&ships, owner, &world, None), 2);
            assert_eq!(find_target_in(&ships, owner, &world, head), serial as u8);
            ships[2].flags |= flags::VISIBLE;
            assert_eq!(find_target_in(&ships, owner, &world, head), serial as u8);
            ships[serial].section = 0;
            assert_eq!(find_target_in(&ships, owner, &world, head), NO_TARGET);
            assert_eq!(find_target_in(&ships, owner, &world, None), 2);
        }
    }

    #[test]
    fn all_hit_kinds_use_the_same_human_pair() {
        let _world_lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let bytes = std::fs::read(
            std::env::var("WO_WEAPON_TRACK").expect("owner-cooked track fixture path"),
        )
        .unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let world = World::new::<false>(&track);
        for [owner, serial] in [[7, 6], [6, 7]] {
            let head = Some([owner, serial]);
            let mut ships: [Ship; SHIPS] =
                core::array::from_fn(|i| Ship::new(i as u8, i == owner || i == serial));
            for ship in &mut ships {
                ship.pos = [8000 * 64; 3];
            }
            ships[owner].pos = [0; 3];
            ships[2].pos = [50 * 64, 0, 0];
            ships[2].flags &= !flags::VISIBLE;
            ships[serial].pos = [100 * 64, 0, 0];
            for kind in [kind::ROCKET, kind::MISSILE, kind::MINE, kind::EBOLT, kind::REV_CON] {
                let shot = Weapon {
                    kind,
                    owner: owner as u8,
                    ..EMPTY
                };
                assert_eq!(shot.hit_ship(&ships, None), Some(2));
                assert_eq!(shot.hit_ship(&ships, head), Some(serial));
                ships[serial].pos = [8000 * 64; 3];
                assert_eq!(shot.hit_ship(&ships, head), None);
                assert_eq!(shot.hit_ship(&ships, None), Some(2));
                ships[serial].pos = [100 * 64, 0, 0];
            }

        }
    }

    #[test]
    fn actual_mine_effect_changes_only_the_opposing_human() {
        let _world_lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let bytes = std::fs::read(
            std::env::var("WO_WEAPON_TRACK").expect("owner-cooked track fixture path"),
        )
        .unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let world = World::new::<false>(&track);
        for [owner, serial] in [[7, 6], [6, 7]] {
            let head = Some([owner, serial]);
            let mut ships: [Ship; SHIPS] =
                core::array::from_fn(|i| Ship::new(i as u8, i == owner || i == serial));
            for ship in &mut ships {
                ship.pos = [8000 * 64; 3];
            }
            ships[owner].pos = [0; 3];
            ships[2].pos = [50 * 64, 0, 0];
            ships[2].flags &= !flags::VISIBLE;
            ships[serial].pos = [100 * 64, 0, 0];
            // Actual mine flight takes the same participant predicate before
            // applying impact velocity and second-human camera shake.
            ships[serial].vel = [8192; 3];
            ships[2].speed = 512;
            let mut mine = Weapon {
                kind: kind::MINE,
                state: State::Flying,
                owner: owner as u8,
                timer: 200,
                ..EMPTY
            };
            let mut particles = Particles::new();
            let mut rng = Rng::new(9);
            let mut player_hit = false;
            assert!(!mine.fly(
                &mut ships,
                owner,
                &world,
                &mut particles,
                &mut rng,
                &mut player_hit,
                head
            ));
            assert_eq!((ships[serial].vel, ships[2].speed), ([7168; 3], 512));
            assert_eq!(ships[serial].shake_request, 20);
            assert!(!player_hit);
        }
    }
}

#[cfg(test)]
mod mine_interaction_tests {
    use super::*;

    #[test]
    fn waiting_mine_is_reachable_before_its_launch() {
        let mut pool = Weapons::new();
        assert!(pool.add(0, kind::MINE, 9));
        assert!(pool.hit_mine(&Weapon { kind: kind::ROCKET, ..EMPTY }));
        assert_eq!(pool.list[0].timer, 0);
    }

    #[test]
    fn encountered_flying_mine_does_not_replace_record_zero() {
        let mut pool = Weapons::new();
        assert!(pool.add(0, kind::ROCKET, 100));
        assert!(pool.add(1, kind::MINE, 100));
        pool.list[1].state = State::Flying;
        assert!(pool.hit_mine(&Weapon { kind: kind::EBOLT, ..EMPTY }));
        assert_eq!(pool.list[0].timer, 0);
        assert_eq!(pool.list[1].timer, 100);
    }

    #[test]
    fn allocation_reuses_lowest_native_hole_and_preserves_stale_fields() {
        let mut pool = Weapons::new();
        for _ in 0..4 { assert!(pool.add(0, kind::ROCKET, 10)); }
        pool.slot_pos[1] = [12, 34, 56];
        pool.slot_model[1] = 2;
        pool.list[1].timer = 0;
        pool.compact();
        assert!(pool.add(7, kind::MINE, 9));
        assert_eq!(pool.list[..pool.count].iter().map(|w| w.allocation).collect::<std::vec::Vec<_>>(), [0, 1, 2, 3]);
        assert_eq!(pool.list[1].pos, [12, 34, 56]);
        assert_eq!(pool.list[1].model_slot, 2);
    }

    #[test]
    fn every_projectile_clears_native_zero_not_encountered_waiting_mine() {
        for kind in [kind::ROCKET, kind::MISSILE, kind::EBOLT, kind::REV_CON] {
            let mut pool = Weapons::new();
            assert!(pool.add(0, kind::SHIELD, 100));
            assert!(pool.add(1, kind::MINE, 9));
            pool.slot_model[0] = 23;
            pool.list[0].model_slot = 23;
            pool.list[0].state = State::Flying;
            pool.models_used = (1 << 23) | (1 << 19);
            let projectile = Weapon { kind, pos: [0; 3], model_slot: 19, ..EMPTY };
            assert!(pool.hit_mine(&projectile));
            assert_eq!(pool.list[0].timer, 0);
            assert_eq!(pool.list[1].timer, 9);
            assert_eq!(pool.models_used, 0);
            pool.compact();
            assert_eq!(pool.count, 1);
            assert_eq!(pool.list[0].allocation, 1);
        }
    }

    #[test]
    fn actual_update_clears_earlier_zero_without_skipping_later_records() {
        let _world_lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").expect("owner-cooked track fixture path")).unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let world = World::new::<false>(&track);
        let mut ships = core::array::from_fn(|i| Ship::new(i as u8, i == 0));
        for ship in &mut ships { ship.pos = [8_000_000; 3]; }
        let n = world.normal(world.base_face(0));
        let start = [0, 1, 2].map(|i| world.center(0)[i] + ((n[i] * 200) >> 12));
        let mut projectile = Weapon { kind: kind::ROCKET, timer: 100, section: 0,
            state: State::Flying, pos: start, model: Some(model::ROCKET), ..EMPTY };
        let mut particles = Particles::new();
        let mut rng = Rng::new(7);
        let mut hit = false;
        assert!(projectile.fly(&mut ships, 0, &world, &mut particles, &mut rng, &mut hit, None));
        let mut pool = Weapons::new();
        assert!(pool.add(0, kind::SHIELD, 100));
        pool.list[0].state = State::Flying;
        pool.list[0].model_slot = 23;
        pool.list[0].model = Some(model::SHIELD);
        pool.slot_model[0] = 23;
        pool.shield_loops = 1;
        assert!(pool.add(0, kind::ROCKET, 100));
        pool.list[1] = Weapon { allocation: 1, pos: start, timer: 100, ..projectile };
        assert!(pool.add(1, kind::MINE, 50));
        pool.list[2].pos = projectile.pos;
        assert!(pool.add(1, kind::ROCKET, 100));
        pool.models_used = (1 << 23) | 1;
        pool.step(&mut ships, 0, &world, &mut particles, &mut rng, None);
        assert_eq!(pool.count, 3);
        assert_eq!((pool.list[0].allocation, pool.list[0].timer), (1, TRACK_EXPLODE));
        assert_eq!((pool.list[1].allocation, pool.list[1].timer), (2, 49));
        assert_eq!((pool.list[2].allocation, pool.list[2].timer), (3, 99));
        assert_eq!(pool.models_used, 0);
        assert!(pool.shield_loop_active(0));
        assert_eq!(pool.model_pose[0].pos, projectile.pos);
    }

    #[test]
    fn two_records_draw_the_shared_last_writer_even_after_it_expires() {
        let mut pool = Weapons::new();
        let first = Weapon { model_slot: 2, pos: [1; 3], ..EMPTY };
        let second = Weapon { model_slot: 2, pos: [2; 3], ..EMPTY };
        pool.model_pose[2] = ModelPose { pos: [9; 3], angle: [8; 3], owner: 7, timer: 0 };
        assert_eq!(pool.draw_pose(&first), ([9; 3], [8; 3], 7, 0));
        assert_eq!(pool.draw_pose(&second), pool.draw_pose(&first));
    }

    #[test]
    fn stale_model_release_reopens_native_lowest_model_without_releasing_on_init_failure() {
        let _world_lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").expect("owner-cooked track fixture path")).unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let world = World::new::<false>(&track);
        let ships = core::array::from_fn(|i| Ship::new(i as u8, i == 0));
        let mut pool = Weapons::new();
        let mut rocket = Weapon { kind: kind::ROCKET, timer: 1, ..EMPTY };
        assert!(pool.launch(&mut rocket, &ships, 0, &world));
        assert_eq!(rocket.model_slot, 0);
        pool.models_used = (1 << ROCKET_SHAPES) - 1;
        let mut rejected = Weapon { kind: kind::ROCKET, timer: 1, model_slot: 1, ..EMPTY };
        assert!(!pool.launch(&mut rejected, &ships, 0, &world));
        assert_eq!(pool.models_used, 15);
        assert!(pool.add(0, kind::MINE, 9));
        pool.list[0].allocation = 1; // Native zero is inactive; its stale model is zero.
        assert!(pool.hit_mine(&Weapon { model_slot: 26, ..EMPTY }));
        assert_eq!(pool.models_used, 14);
        assert!(pool.launch(&mut rejected, &ships, 0, &world));
        assert_eq!(rejected.model_slot, 0);
        assert_eq!(pool.models_used, 15);
    }

    #[test]
    fn inactive_zero_still_releases_its_stale_model_identity() {
        let mut pool = Weapons::new();
        assert!(pool.add(0, kind::ROCKET, 1));
        assert!(pool.add(1, kind::MINE, 10));
        pool.list[0].timer = 0;
        pool.slot_model[0] = 2;
        pool.models_used = (1 << 2) | (1 << 26);
        pool.compact();
        assert!(pool.hit_mine(&Weapon { model_slot: 26, ..EMPTY }));
        assert_eq!(pool.models_used, 0);
        assert_eq!(pool.list[0].allocation, 1);
        assert_eq!(pool.list[0].timer, 10);
    }

    #[test]
    fn nonpositive_mines_and_quarter_unit_boundary_do_not_hit() {
        let mut pool = Weapons::new();
        assert!(pool.add(0, kind::MINE, 1));
        pool.list[0].pos = [120, 0, 0];
        assert!(!pool.hit_mine(&EMPTY));
        pool.list[0].pos = [119, 0, 0];
        pool.list[0].timer = 0;
        assert!(!pool.hit_mine(&EMPTY));
        pool.list[0].timer = 1;
        assert!(pool.hit_mine(&EMPTY));
    }
}

#[cfg(test)]
#[path = "projectile_flight_tests.rs"]
mod projectile_flight_tests;

#[cfg(test)]
mod explosion_lifetime_tests {
    use super::*;

    fn fleet() -> [Ship; SHIPS] {
        core::array::from_fn(|i| Ship::new(i as u8, i == 0))
    }

    #[test]
    fn full_batch_retains_record_and_stops_later_waiting_trails() {
        let mut pool = Weapons::new();
        assert!(pool.add(0, kind::ROCKET, TRACK_EXPLODE));
        assert!(pool.add(1, kind::MISSILE, 100));
        let mut particles = Particles::new();
        pool.effects_with_rng(&mut particles, &fleet(), &mut Rng::new(1));
        assert_eq!(particles.count, 30);
        assert_eq!(pool.count, 2);
        assert_eq!(pool.list[0].timer, TRACK_EXPLODE);
        assert_eq!(pool.list[1].timer, 100);
    }

    #[test]
    fn pending_record_blocks_fire_until_short_exhausted_batch_clears_it() {
        let mut pool = Weapons::new();
        assert!(pool.add(0, kind::ROCKET, TRACK_EXPLODE));
        for _ in 1..MAX { assert!(pool.add(1, kind::SHIELD, 100)); }
        let mut ships = fleet();
        let mut particles = Particles::new();
        pool.effects_with_rng(&mut particles, &ships, &mut Rng::new(1));
        assert_eq!(pool.count, MAX);
        ships[0].weapon = kind::ROCKET;
        pool.fire(&mut ships, 0, kind::ROCKET, 0);
        assert_eq!(ships[0].weapon, kind::ROCKET);
        particles.count = crate::particles::MAX;
        particles.list.fill(crate::particles::Particle { count: -1, ..Default::default() });
        pool.effects_with_rng(&mut particles, &ships, &mut Rng::new(1));
        assert_eq!(pool.count, MAX - 1);
        pool.fire(&mut ships, 0, kind::ROCKET, 0);
        assert_eq!(ships[0].weapon, kind::NONE);
        assert_eq!(pool.list[0].allocation, 0);
        assert_eq!(pool.list[0].timer, 1);
    }

    #[test]
    fn only_native_minus_one_and_minus_two_emit_and_short_scan_frees_both() {
        let mut pool = Weapons::new();
        assert!(pool.add(0, kind::ROCKET, -3));
        assert!(pool.add(0, kind::EBOLT, SHIP_EXPLODE));
        pool.list[1].target = 7;
        assert!(pool.add(0, kind::ROCKET, TRACK_EXPLODE));
        let mut particles = Particles::new();
        particles.count = crate::particles::MAX - 29;
        particles.list[..particles.count].fill(crate::particles::Particle { count: -1, ..Default::default() });
        pool.effects_with_rng(&mut particles, &fleet(), &mut Rng::new(1));
        assert_eq!(particles.count, crate::particles::MAX);
        assert_eq!(pool.count, 1);
        assert_eq!(pool.list[0].timer, -3);
        assert_eq!(pool.list[0].allocation, 0);
    }
}

#[cfg(test)]
#[path = "human_hit_rng_tests.rs"]
mod human_hit_rng_tests;

#[cfg(test)]
mod native_contact_tests {
    use super::*;

    fn world_bytes() -> std::vec::Vec<u8> {
        std::fs::read(std::env::var("WO_WEAPON_TRACK").expect("owner-cooked track fixture")).unwrap()
    }

    #[test]
    fn all_ship_hit_kinds_obey_native_quantization_and_first_eligible_ordinal() {
        assert_eq!(psx::magnitude([100, 0, 0]), 99);
        let mut ships=core::array::from_fn(|i|Ship::new(i as u8,i==0||i==6||i==7));
        for ship in &mut ships {ship.pos=[8000*64;3];}
        for kind in [kind::ROCKET,kind::MINE,kind::MISSILE,kind::EBOLT,kind::REV_CON] {
            let shift=if matches!(kind,kind::MISSILE|kind::EBOLT|kind::REV_CON){3}else{2};
            let radius=100<<shift;
            ships[0].pos=[radius*64,0,0];ships[0].flags|=flags::SHIELDED;
            ships[1].pos=[20*64,0,0];ships[1].flags&=!flags::VISIBLE;
            ships[6].pos=[radius*64,0,0];
            let shot=Weapon{kind,owner:7,..EMPTY};
            // Shielding/visibility/distance priority must not replace native
            // ascending eligibility: first contact wins, even if shielded.
            assert_eq!(shot.hit_ship(&ships,None),Some(0));
            assert_eq!(shot.hit_ship(&ships,Some([7,6])),Some(6));
            ships[6].pos=[(101<<shift)*64,0,0];
            assert_eq!(shot.hit_ship(&ships,Some([7,6])),None);
            ships[6].pos=[-radius*64,0,0];
            assert_eq!(shot.hit_ship(&ships,Some([7,6])),Some(6));
            ships[0].flags&=!flags::SHIELDED;
        }
    }

    #[test]
    fn native_distance_wrap_and_signed_shift_are_not_euclidean_bounds() {
        assert!(near([400,0,0],[0;3],2,100));
        assert!(near([403,0,0],[0;3],2,100));
        assert!(!near([404,0,0],[0;3],2,100));
        assert!(near([-400,0,0],[0;3],2,100));
        assert!(!near([-401,0,0],[0;3],2,100));
        // Native 32-bit squares wrap; this is a helper contract, not a
        // claim that ordinary track geometry reaches this remote position.
        assert_eq!(psx::magnitude([65536,0,0]),0);
        assert!(near([262144,0,0],[0;3],2,100));
        assert!(near([262144,0,0],[0;3],2,30));
        assert!(near([119,0,0],[0;3],2,30));
        assert!(!near([120,0,0],[0;3],2,30));
        assert!(!near([-119,0,0],[0;3],2,30));
    }

    #[test]
    fn actual_mine_boundary_contact_applies_damage_releases_model_and_retains_effect_record() {
        let _lock=crate::world::TEST_LOCK.lock().unwrap_or_else(|p|p.into_inner());
        let bytes=world_bytes();let track=wo_format::Track::parse(&bytes).unwrap();let world=World::new::<false>(&track);
        let mut ships=core::array::from_fn(|i|Ship::new(i as u8,i==0));
        for ship in &mut ships {ship.pos=[8000*64;3];}
        ships[0].pos=[400*64,0,0];ships[0].vel=[8192;3];
        // Mine slot4 and count1 after decrement yield this native drift.
        let drift=psx::sar(psx::rsin(4*400+40),9);
        let mut pool=Weapons::new();assert!(pool.add(7,kind::MINE,2));
        pool.list[0]=Weapon{kind:kind::MINE,state:State::Flying,timer:2,owner:7,pos:[-drift,0,0],model:Some(model::MINE),model_slot:4,..EMPTY};
        pool.models_used=1<<4;
        pool.step(&mut ships,0,&world,&mut Particles::new(),&mut Rng::new(1),None);
        assert_eq!(ships[0].vel,[7168;3]);
        assert!(pool.player_hit);
        assert_eq!(pool.models_used,0);
        assert_eq!(pool.count,1);
        assert_eq!((pool.list[0].timer,pool.list[0].target,pool.list[0].model),(SHIP_EXPLODE,0,None));
    }

    #[test]
    fn actual_shielded_first_boundary_contact_stops_before_closer_unshielded_ship() {
        let _lock=crate::world::TEST_LOCK.lock().unwrap_or_else(|p|p.into_inner());
        let bytes=world_bytes();let track=wo_format::Track::parse(&bytes).unwrap();let world=World::new::<false>(&track);
        let mut ships=core::array::from_fn(|i|Ship::new(i as u8,i<2));
        for ship in &mut ships {ship.pos=[8000*64;3];ship.vel=[8192;3];}
        ships[0].pos=[400*64,0,0];ships[0].flags|=flags::SHIELDED;
        ships[1].pos=[20*64,0,0];
        let drift=psx::sar(psx::rsin(4*400+40),9);
        let mut mine=Weapon{kind:kind::MINE,state:State::Flying,timer:2,owner:7,pos:[-drift,0,0],model_slot:4,..EMPTY};
        let mut hit=false;
        assert!(!mine.fly(&mut ships,0,&world,&mut Particles::new(),&mut Rng::new(1),&mut hit,None));
        assert_eq!((mine.timer,mine.target),(SHIP_EXPLODE,0));
        assert_eq!((ships[0].vel,ships[1].vel),([8192;3],[8192;3]));
        assert!(!hit);
    }
}

#[cfg(test)]
mod reservation_owner_tests {
    use super::*;
    #[test]
    fn full_partial_and_turbo_preserve_native_hand_and_notice() {
        let mut ships=core::array::from_fn(|i|Ship::new(i as u8,i==0));
        let mut weapons=Weapons::new();
        for _ in 0..MAX { assert!(weapons.add(7,kind::ROCKET,40)); }
        ships[1].weapon=kind::MINE; ships[1].have_fired=kind::MISSILE as i16;
        weapons.fire(&mut ships,1,kind::MINE,0);
        assert_eq!((ships[1].weapon,ships[1].have_fired),(kind::MINE,kind::MISSILE as i16));
        ships[1].weapon=kind::TURBO; let velocity=ships[1].vel;
        weapons.fire(&mut ships,1,kind::TURBO,0);
        assert_eq!(ships[1].vel,velocity); assert_eq!(ships[1].weapon,kind::TURBO);
        weapons=Weapons::new();
        for _ in 0..MAX-2 { assert!(weapons.add(7,kind::ROCKET,40)); }
        ships[1].weapon=kind::MINE;
        weapons.fire(&mut ships,1,kind::MINE,0);
        assert_eq!(weapons.count,MAX);
        assert_eq!((ships[1].weapon,ships[1].have_fired),(kind::MINE,kind::MISSILE as i16));
        weapons=Weapons::new(); ships[1].weapon=kind::TURBO; ships[1].fwd=[4096,0,0];
        weapons.fire(&mut ships,1,kind::TURBO,0);
        assert_eq!(weapons.count,0); assert_ne!(ships[1].vel,velocity);
        assert_eq!((ships[1].weapon,ships[1].have_fired),(kind::NONE,kind::MISSILE as i16));
        ships[1].weapon=kind::SHIELD;
        weapons.fire(&mut ships,1,kind::SHIELD,0);
        assert_eq!(ships[1].have_fired,kind::SHIELD as i16);
        assert_ne!(ships[1].flags&flags::SHIELDED,0);
    }
}


#[cfg(test)]
mod grid_owner_tests {
    use super::*;

    #[test]
    fn unavailable_color_precedes_reactivation_and_phase_only_steps_with_logic() {
        let mut grids = Pickups::new(2);
        grids.phase = [0; MAX_PICKUPS];
        grids.phase[1] = 1024;
        grids.step(false);
        assert_eq!(grids.colors[0], 0x80ff80);
        assert_eq!(grids.colors[1], 0x0080ff);
        grids.phase[1] = 32760;
        grids.step(false);
        assert_eq!(grids.phase[1], -32744);
        assert!(grids.collect(0));
        assert!(!grids.collect(0));
        grids.step(false);
        assert_eq!(grids.colors[0], 0x808080);
        assert_eq!(grids.cooldown[0], -29);
        let snapshot = grids.colors;
        let phase = grids.phase;
        assert_eq!(grids.colors, snapshot); // Rendering does not call step.
        assert_eq!(grids.phase, phase);
        for _ in 0..29 { grids.step(false); }
        assert!(grids.active[0]);
        assert_eq!(grids.colors[0], 0x808080); // Color was computed at -1.
        assert!(grids.collect(0));
        grids.step(true);
        assert_eq!(grids.colors[1], 0x808080);
        assert!(!grids.face_active[1]);
        assert!(grids.active[1], "special only disables presentation, not rival collection");
        grids.step(false);
        assert!(grids.face_active[1]);
        assert_ne!(grids.colors[1], 0x808080);
    }
}

#[cfg(test)]
mod mine_light_owner_tests {
    use super::*;
    #[test]
    fn mine_color_is_written_by_flight_and_survives_compaction_reuse_and_expiry() {
        let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let world = World::new::<false>(&track);
        let mut ships = core::array::from_fn(|i| Ship::new(i as u8, i == 0));
        for ship in &mut ships { ship.pos = [8000 * 64; 3]; }
        crate::mine_lights::begin_models();
        let mut pool = Weapons::new();
        pool.count = 2;
        for (i, count) in [25, 5].into_iter().enumerate() {
            pool.list[i] = Weapon { kind: kind::MINE, state: State::Flying, timer: count,
                owner: 7, allocation: i as u8, model_slot: 4 + i as u8,
                model: Some(model::MINE), ..EMPTY };
        }
        let mut rng = Rng::new(1);
        pool.step(&mut ships, 0, &world, &mut Particles::new(), &mut rng, None);
        assert_eq!(pool.mine_light(&pool.list[0]), Some(crate::mine_lights::red(24)));
        assert_eq!(pool.mine_light(&pool.list[1]), Some(crate::mine_lights::red(4)));
        // Paused draws/both views only read the color; no RNG or clock owner.
        for _ in 0..32 { assert_eq!(pool.mine_light(&pool.list[1]), Some(crate::mine_lights::red(4))); }
        assert_eq!(rng.next(), Rng::new(1).next());
        pool.list[0].timer = 0; pool.compact();
        assert_eq!(pool.count, 1);
        assert_eq!(pool.mine_light(&pool.list[0]), Some(crate::mine_lights::red(4)));
        // Native zero-count return does not recolor the old model.
        pool.list[0].timer = 1;
        pool.step(&mut ships, 0, &world, &mut Particles::new(), &mut rng, None);
        assert_eq!(pool.count, 0);
        assert_eq!(crate::mine_lights::model_red(5), Some(crate::mine_lights::red(4)));
        let reused = Weapon { model_slot: 5, ..EMPTY };
        assert_eq!(pool.mine_light(&reused), Some(crate::mine_lights::red(4)));
        // Pause Restart/Retry rebuilds the port Race, but native model colors survive.
        assert_eq!(Weapons::new().mine_light(&reused), Some(crate::mine_lights::red(4)));
        // Actual new-track initWeapons reloads PRMs, restoring original pixels.
        crate::mine_lights::begin_models();
        assert_eq!(Weapons::new().mine_light(&reused), None);
        assert_eq!(core::mem::size_of::<ModelPose>(), 32);
    }
}
