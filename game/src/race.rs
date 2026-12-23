//! A race: the field of eight ships, the start, the race camera and the
//! order. Steps at 30 Hz; rendering interpolates between the last two
//! steps with [`Race::view`] and [`Race::ship_pose`].

use psx_gte::math::Mat3I16;

use psx_telemetry::{emit as telemetry, stage};
use core::cell::Cell;
use core::mem::MaybeUninit;
use core::ptr;
use crate::fx::{self, Rng, V3};
use crate::particles::Particles;
use crate::droid::Droid;
use crate::psx;
use crate::weapons::{self, Pickups, Weapons};
use crate::render::{Instance, View};
use crate::ship::{self, flags, Circuit, Input, Mode, Others, Ship, SHIPS};
use crate::world::{self, World};

pub const LAPS: i32 = 3;
/// The eight ships' models in `ALLSH.PRM` order belong to these pilots.
const MODEL_TO_PILOT: [u8; 8] = [6, 4, 7, 1, 5, 2, 3, 0];

pub fn model_of(pilot: u8) -> usize {
    MODEL_TO_PILOT.iter().position(|&p| p == pilot).unwrap_or(0)
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum CameraMode {
    Intro,
    External,
    Internal,
    /// Attract mode (the original's): circling the ship, or watching it
    /// pass from beside the track, chosen at random every 150 steps.
    Orbit,
    Trackside,
    /// A rescue: from 1500 above the section where it began, watching
    /// the droid (the original's `UpdateCameraDroidView`).
    Droid,
}

// CAMERA.C's external-camera lift is static and survives InitCamera.
// Local split-screen gives each human its own boot-lifetime carry.
#[cfg(target_arch = "mips")]
static mut CAMERA_LIFT: [i32; 2] = [0; 2];
#[cfg(not(target_arch = "mips"))]
static CAMERA_LIFT: [core::sync::atomic::AtomicI32; 2] = [
    core::sync::atomic::AtomicI32::new(0),
    core::sync::atomic::AtomicI32::new(0),
];

fn camera_lift(seat: usize) -> i32 {
    #[cfg(target_arch = "mips")]
    // SAFETY: only the main race callback reads/writes these; no IRQ owner.
    unsafe { CAMERA_LIFT[seat] }
    #[cfg(not(target_arch = "mips"))]
    { CAMERA_LIFT[seat].load(core::sync::atomic::Ordering::Relaxed) }
}

fn carry_camera_lift(seat: usize, lift: i32) {
    #[cfg(target_arch = "mips")]
    // SAFETY: only the main race callback reads/writes these; no IRQ owner.
    unsafe { CAMERA_LIFT[seat] = lift; }
    #[cfg(not(target_arch = "mips"))]
    { CAMERA_LIFT[seat].store(lift, core::sync::atomic::Ordering::Relaxed); }
}

pub struct Camera {
    pub mode: CameraMode,
    /// Steps of screen shake left (hits on the player).
    pub shake: i32,
    /// The view the race starts in when the countdown's swing ends;
    /// Triangle during the countdown changes it for this race.
    pub start_internal: bool,
    /// The chase camera's distance behind the ship, world units (the
    /// original's 1024); its height follows in proportion.
    pub chase: i32,
    /// Attract mode: steps left in this shot and the trackside camera's place.
    timer: i32,
    still: V3,
    /// The chase camera's rise off the racing line, world units.
    lift: i32,
    /// The local human whose static chase lift this camera owns.
    lift_seat: usize,
    section: u16,
    /// Where the rescue droid is (world units), for the droid camera.
    droid: V3,
    /// Q6 world units, like the ships.
    pos: V3,
    /// Native signed-short world velocity, stored in Q6 for the listener API.
    vel: V3,
    angle: V3,
    prev_pos: V3,
    prev_angle: V3,
    /// The look-back camera is held (Square): the view turned round.
    back: bool,
}

pub struct Race {
    pub ships: [Ship; SHIPS],
    pub player: usize,
    pub class: usize,
    pub circuit: Circuit,
    pub camera: Camera,
    pub rng: Rng,
    pub exhaust: crate::exhaust::Exhaust,
    pub finished: bool,
    /// ATTRACT runs ship callbacks without native UpdateRaceHud.
    pub hud_updates: bool,
    /// HEAD_TO_HEAD updates only the own and serial participants.
    pub hud_participants: u8,
    pub contacts: crate::contacts::Mode,
    /// Each ship's hull in the world, worked out once a step when a ship is
    /// first near another (the original reads its drawn pose). Kept here
    /// rather than cleared on the stack every step.
    world_hulls: [[V3; 4]; SHIPS],
    /// HUD.C's reversible owner crossing count, distinct from lapNo.
    crossed_line: i32,
    /// Steps since the start, and the race time when the player finished.
    pub race_time: i32,
    pub demo: crate::demo::Owner,
    pub finish_time: i32,
    /// Ship indices by race position.
    pub order: [u8; SHIPS],
    pub weapons: Weapons,
    pub particles: Particles,
    pub pickups: Pickups,
    pub droid: Droid,
    /// Weapons are off in a time trial; each lap starts with a turbo.
    pub armed: bool,
    /// The player's finished laps' times, in steps.
    pub lap_times: [i32; LAPS as usize],
    /// Ships in the order they finished.
    finish_order: [u8; SHIPS],
    finishers: usize,
    lap_start: i32,
    last_lap: i32,
    /// A step split across two frames: its input, while
    /// ships from [`SPLIT`] on have not stepped yet.
    pending: Option<Input>,
    /// A split-screen race's second human (split.rs).
    pub second: Option<Second>,
    /// The half section each shadow corner was last over (World::corners_under).
    shadow_faces: [[Cell<(u16, u16)>; 3]; SHIPS],
}

/// The second human of a split-screen race: their ship, camera, rescue
/// droid, input and laps, as [`Race`] keeps them for the first (`player`).
pub struct Second {
    pub ship: usize,
    pub camera: Camera,
    pub droid: Droid,
    /// This step's input, set before [`Race::step_first`].
    pub input: Input,
    pub finished: bool,
    pub finish_time: i32,
    pub lap_times: [i32; LAPS as usize],
    lap_start: i32,
    last_lap: i32,
}

/// Ships `0..SPLIT` step in a step's first half, the rest in its second.
/// The 30 Hz step is split so each of the two 60 Hz frames it spans does
/// half of the work. The first half's frame draws the pending ships, and
/// the camera, at their latest state, which is where an unsplit step's
/// frame draws them; weapons and particles move in the second half.
/// Six ships go first: with every ship's begin_step, the camera, weapons,
/// contacts and effects, the halves then cost about the same (a half of four
/// ships each left the second about two thirds of the step). The order of
/// the step's work, and so every outcome, is the same for any split; on an
/// on-time frame the first half's frame draws at phase 0, where a stepped
/// ship's interpolated pose is its pending pose.
const SPLIT: usize = 6;

/// The same body's angles seen from the opposite way: half a turn of
/// heading, the pitch and the roll reversed.
fn turned_round(a: V3) -> V3 {
    [-a[0], fx::wrap(a[1] + fx::TURN / 2), -a[2]]
}

/// How far a shadow corner can lie from the ship's own dropped point: the
/// corners are at most 384 along and 256 across, and one dropped onto the
/// section's other half or a neighbouring section lands within a road
/// half's rise of the first half's plane.
pub const SHADOW_SPAN: i32 = 384 + 256 + 1_024;

impl Race {
    /// The ending enters after final HALL in this same live Race.
    pub(crate) fn ending_first_drivers(&mut self, w: &World) {
        for ship in &mut self.ships { ship.begin_step(w); }
        self.step_ships::<false>(w, &Input::default(), 0..SHIPS);
    }

    pub(crate) fn ending_droid(&mut self, w: &World) {
        let sound = self.droid.step(w, &mut self.ships[self.player], &mut self.camera.section);
        crate::audio::droid::<false>(sound);
    }

    pub(crate) fn ending_camera(&mut self, pose: &crate::extro::Pose, section: u16, jump: bool) {
        self.camera.prev_pos = self.camera.pos;
        self.camera.prev_angle = self.camera.angle;
        self.camera.pos = pose.pos.map(|v| v.wrapping_shl(6));
        self.camera.vel = pose.vel.map(|v| v.wrapping_shl(6));
        self.camera.angle = [-pose.angle[0] << 8, -pose.angle[1] << 8, 0];
        self.camera.section = section;
        self.camera.mode = CameraMode::External;
        if jump {
            // Interpolation is a port adaptation: cuts must not fly through
            // the track between the old and new native camera locations.
            self.camera.prev_pos = self.camera.pos;
            self.camera.prev_angle = self.camera.angle;
            for ship in &mut self.ships { ship.prev_pos = ship.pos; ship.prev_angle = ship.angle; }
        }
    }

    pub(crate) fn ending_after_camera(&mut self, w: &World) {
        self.exhaust.step(&self.ships, self.player, None, &mut self.rng);
        self.weapons_step(w, &Input::default());
        if core::mem::take(&mut self.weapons.player_hit) { self.camera.shake = 20; }
        self.contacts_step();
        self.weapons.effects_with_rng(&mut self.particles, &self.ships, &mut self.rng);
        self.particles.step_with_rng::<false>(&mut self.rng);
        for ship in &self.ships {
            if ship.impacted { crate::audio::play_at(wo_format::sfx::IMPACT, ship.world_pos()); }
        }
    }

    #[inline(never)]
    fn contacts_step(&mut self) {
        let mut have = 0u32;
        for (a, b) in crate::contacts::pairs(self.contacts) {
            let (face, hero) = if a < b {
                let (lo, hi) = self.ships.split_at_mut(b);
                (&mut lo[a], &mut hi[0])
            } else {
                let (lo, hi) = self.ships.split_at_mut(a);
                (&mut hi[0], &mut lo[b])
            };
            if !ship::near(face, hero) {
                continue;
            }
            for (i, s) in [(a, &*face), (b, &*hero)] {
                if have & 1 << i == 0 {
                    self.world_hulls[i] = ship::hull_points(s);
                    have |= 1 << i;
                }
            }
            if let Some(at) = ship::collide(face, hero, &self.world_hulls[a], &self.world_hulls[b]) {
                crate::audio::play_at(wo_format::sfx::CRUNCH, at);
            }
        }
    }

    /// `hulls` holds each ship model's collision hull (see [`model_of`]).
    /// `grid` is a championship's grid and whether this is its first race.
    /// A single-player race. Single player's own code (a split screen's is
    /// [`Race::init_split`]), so every function it calls has single
    /// player's callers only and inlines as it did before the split screen.
    pub fn new(w: &World, player_pilot: u8, class: usize, circuit: Circuit, seed: u32, hulls: &[[V3; 4]; SHIPS], grid: Option<([u8; SHIPS], bool)>) -> Self {
        Self::with_rng(w, player_pilot, class, circuit, hulls, grid, Rng::new(seed))
    }

    /// Production callers supply a handle to the boot-owned BIOS stream;
    /// local replay supplies its deterministic model, without a guest reseed.
    #[allow(clippy::too_many_arguments)]
    pub fn with_rng(w: &World, player_pilot: u8, class: usize, circuit: Circuit, hulls: &[[V3; 4]; SHIPS], grid: Option<([u8; SHIPS], bool)>, mut rng: Rng) -> Self {
        let mut ships = [Ship::new(0, false); SHIPS];
        for (i, s) in ships.iter_mut().enumerate() {
            *s = Ship::new(i as u8, i as u8 == player_pilot);
        }
        // The pilot in each grid slot from the back (the player's is 0). A
        // single race shuffles them; a championship keeps its first race's
        // grid (SHIPS.C): the front slot's pilot stays, the next two may
        // swap, and the four behind them shuffle among themselves, so each
        // rival keeps its speed for the season.
        let slots = match grid {
            Some((g, true)) => g,
            Some((g, false)) => {
                later_championship_grid(g, &mut rng)
            }
            None => championship_grid::<false>(player_pilot, &mut rng),
        };

        let mut section = 0u16;
        for _ in 0..(circuit.start_line as i32 - 15).max(0) {
            section = w.next(section);
        }
        let mut grid = [0u16; SHIPS];
        for (i, g) in grid.iter_mut().enumerate() {
            *g = section;
            section = w.next(section);
            if i % 2 == 0 {
                section = w.next(section);
            }
        }
        for (inv, &pilot) in slots.iter().enumerate() {
            ships[pilot as usize].init::<false>(w, grid[inv], inv, class, &circuit);
        }
        for s in ships.iter_mut() {
            s.hull = hulls[model_of(s.pilot)];
        }
        let player = player_pilot as usize;
        let mut camera = Camera {
            mode: CameraMode::Intro,
            shake: 0,
            start_internal: true,
            chase: 1024,
            timer: 0,
            still: [0; 3],
            lift: camera_lift(0),
            lift_seat: 0,
            section: ships[player].section,
            droid: [0; 3],
            pos: ships[player].pos,
            vel: [0; 3],
            angle: [0; 3],
            prev_pos: ships[player].pos,
            prev_angle: [0; 3],
            back: false,
        };
        camera.update(w, &ships[player], &mut rng);
        camera.prev_pos = camera.pos;
        let droid = Droid::new(w, &ships[player]);
        camera.prev_angle = camera.angle;
        let mut order = [0u8; SHIPS];
        for (i, o) in order.iter_mut().enumerate() {
            *o = i as u8;
        }
        Self {
            ships,
            player,
            class,
            circuit,
            camera,
            rng,
            finished: false,
            hud_updates: true,
            hud_participants: u8::MAX,
            contacts: crate::contacts::Mode::Fleet,
            world_hulls: [[[0; 3]; 4]; SHIPS],
            crossed_line: 0,
            race_time: 0,
            demo: crate::demo::Owner::OFF,
            finish_time: 0,
            order,
            weapons: Weapons::new(),
            particles: Particles::new(),
            pickups: Pickups::for_world(w),
            armed: true,
            lap_times: [0; LAPS as usize],
            finish_order: [0; SHIPS],
            finishers: 0,
            lap_start: 0,
            last_lap: -1,
            pending: None,
            exhaust: crate::exhaust::Exhaust::new(),
            shadow_faces: [const { [const { Cell::new((wo_format::NO_SECTION, 0)) }; 3] }; SHIPS],
            droid,
            second: None,
        }
    }

    /// A split-screen race in `slot`: pilots `first` and `second` both
    /// human, on the back row (the first last). Built in place: a race is
    /// about 9 KB, and a copy of it on the stack would sit under the
    /// split screen's already large frame.
    #[allow(clippy::too_many_arguments)]
    pub fn init_split<'a>(slot: &'a mut MaybeUninit<Self>, w: &World, first: u8, second: u8, class: usize, circuit: Circuit, seed: u32, hulls: &[[V3; 4]; SHIPS]) -> &'a mut Self {
        Self::init_split_with_rng(slot, w, first, second, class, circuit, hulls, Rng::new(seed))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn init_split_with_rng<'a>(slot: &'a mut MaybeUninit<Self>, w: &World, first: u8, second: u8, class: usize, circuit: Circuit, hulls: &[[V3; 4]; SHIPS], rng: Rng) -> &'a mut Self {
        let race = Self::init_humans(slot, w, first, Some(second), class, circuit, hulls, None, rng);
        let ship = second as usize;
        let camera = Camera::new_for(w, &race.ships[ship], &mut race.rng, 1);
        let droid = Droid::new(w, &race.ships[ship]);
        race.second = Some(Second {
            ship,
            camera,
            droid,
            input: Input::default(),
            finished: false,
            finish_time: 0,
            lap_times: [0; LAPS as usize],
            lap_start: 0,
            last_lap: -1,
        });
        race
    }

    #[allow(clippy::too_many_arguments)]
    #[optimize(size)]
    fn init_humans<'a>(slot: &'a mut MaybeUninit<Self>, w: &World, player_pilot: u8, second: Option<u8>, class: usize, circuit: Circuit, hulls: &[[V3; 4]; SHIPS], grid: Option<([u8; SHIPS], bool)>, mut rng: Rng) -> &'a mut Self {
        let p = slot.as_mut_ptr();
        // SAFETY: the ships are written first, in place, and every other
        // field below, before the slot is read as a race.
        let ships: &mut [Ship; SHIPS] = unsafe {
            let first = ptr::addr_of_mut!((*p).ships).cast::<Ship>();
            for i in 0..SHIPS {
                first.add(i).write(Ship::new(i as u8, i as u8 == player_pilot || Some(i as u8) == second));
            }
            &mut *ptr::addr_of_mut!((*p).ships)
        };
        // The pilot in each grid slot from the back (the player's is 0). A
        // single race shuffles them; a championship keeps its first race's
        // grid (SHIPS.C): the front slot's pilot stays, the next two may
        // swap, and the four behind them shuffle among themselves, so each
        // rival keeps its speed for the season.
        let slots = match grid {
            Some((g, true)) => g,
            Some((g, false)) => {
                later_championship_grid(g, &mut rng)
            }
            None => championship_grid::<true>(player_pilot, &mut rng),
        };
        // A second human starts just in front of the first.
        let mut slots = slots;
        if let Some(second) = second {
            if let Some(at) = slots.iter().position(|&p| p == second) {
                slots[1..=at].rotate_right(1);
                slots[1] = second;
            }
        }

        let mut section = 0u16;
        for _ in 0..(circuit.start_line as i32 - 15).max(0) {
            section = w.next(section);
        }
        let mut grid = [0u16; SHIPS];
        for (i, g) in grid.iter_mut().enumerate() {
            *g = section;
            section = w.next(section);
            if i % 2 == 0 {
                section = w.next(section);
            }
        }
        for (inv, &pilot) in slots.iter().enumerate() {
            ships[pilot as usize].init::<true>(w, grid[inv], inv, class, &circuit);
        }
        for s in ships.iter_mut() {
            s.hull = hulls[model_of(s.pilot)];
        }
        let player = player_pilot as usize;
        let camera = Camera::new(w, &ships[player], &mut rng);
        let droid = Droid::new(w, &ships[player]);
        let mut order = [0u8; SHIPS];
        for (i, o) in order.iter_mut().enumerate() {
            *o = i as u8;
        }
        macro_rules! set {
            ($($field:ident: $value:expr),* $(,)?) => {
                // SAFETY: each field once, into the slot's own storage.
                unsafe { $(ptr::addr_of_mut!((*p).$field).write($value);)* }
            };
        }
        set! {
            player: player,
            class: class,
            circuit: circuit,
            camera: camera,
            rng: rng,
            finished: false,
            hud_updates: true,
            hud_participants: u8::MAX,
            contacts: crate::contacts::Mode::Fleet,
            world_hulls: [[[0; 3]; 4]; SHIPS],
            crossed_line: 0,
            race_time: 0,
            demo: crate::demo::Owner::OFF,
            finish_time: 0,
            order: order,
            weapons: Weapons::new(),
            particles: Particles::new(),
            pickups: Pickups::for_world(w),
            armed: true,
            lap_times: [0; LAPS as usize],
            finish_order: [0; SHIPS],
            finishers: 0,
            lap_start: 0,
            last_lap: -1,
            pending: None,
            exhaust: crate::exhaust::Exhaust::new(),
            shadow_faces: [const { [const { Cell::new((wo_format::NO_SECTION, 0)) }; 3] }; SHIPS],
            droid: droid,
            second: None,
        }
        // SAFETY: the ships above and every other field here are written.
        unsafe { slot.assume_init_mut() }
    }

    /// Whether ship `i` is driven by a human.
    pub fn is_human(&self, i: usize) -> bool {
        i == self.player || self.second.as_ref().is_some_and(|s| s.ship == i)
    }

    /// Both humans have finished (the only one, outside a split screen).
    pub fn all_finished(&self) -> bool {
        self.finished && self.second.as_ref().is_none_or(|s| s.finished)
    }

    /// Native MASTER policy compares the leading human, the serial ship on
    /// a tie. Steering still reads the local ownShip's side.
    fn leading_human(&self) -> usize {
        match &self.second {
            Some(s) => {
                if self.ships[self.player].total_section_num > self.ships[s.ship].total_section_num {
                    self.player
                } else {
                    s.ship
                }
            }
            None => self.player,
        }
    }

    /// A native remote callback sees earlier callbacks' flag/count writes.
    /// It clears its own JUST_IN_FRONT before scanning the rest of the fleet.
    fn driver_others(&self, i: usize, reference: usize) -> Others {
        Others {
            driver_is_reference: i == reference,
            driver_is_first: i == 0,
            player_total_section_num: self.ships[reference].total_section_num,
            player_flags: self.ships[self.player].flags,
            any_just_in_front: self.ships.iter().enumerate().any(|(id, s)| {
                id != i && s.flags & flags::JUST_IN_FRONT != 0
            }),
            zigzag_count: self.ships[0].update_timer,
        }
    }

    pub fn player(&self) -> &Ship {
        &self.ships[self.player]
    }

    /// Elapsed race loops after the actual finish crossing, independent of
    /// the recorded lap sum (which excludes the run from grid to start line).
    pub fn finish_elapsed(&self) -> i32 {
        if self.finished { self.race_time - self.lap_start } else { 0 }
    }

    /// Explicit nonshipping final-race state. Never built into default discs.
    #[cfg(feature = "ending-fixture")]
    pub(crate) fn ending_fixture(&mut self) {
        for (i,s) in self.ships.iter_mut().enumerate() {
            s.mode = Mode::Race;
            s.flags &= !flags::RACING;
            s.lap=4; s.max_lap=3; s.position_rank=i as u8+1;
            s.vel=[128,64,-256];
        }
        self.finished=true;
        self.finish_time=1200;
        self.lap_times=[400;3];
        self.lap_start=1200;
        self.race_time=1200+crate::rate::POST_CHAMP_STEPS;
        self.last_lap=3;
        self.order=[0,1,2,3,4,5,6,7];
        self.finish_order=self.order;
        self.finishers=8;
        self.pending=None;
    }

    /// Native mode-specific counter expires before the results pages open.
    pub fn results_ready(&self, championship: bool) -> bool {
        let delay = if championship { crate::rate::POST_CHAMP_STEPS } else { crate::rate::POST_SINGLE_STEPS };
        self.finished && self.finish_elapsed() >= delay
    }

    /// Local split-screen adaptation of the original non-single finish handoff:
    /// wait for both actual participants and the loop after the later crossing.
    pub fn split_results_ready(&self) -> bool {
        self.all_finished() && self.second.as_ref().is_some_and(|s| {
            self.race_time > self.lap_start.max(s.lap_start)
        })
    }

    /// The HUD's clock (HUD.C `DrawHud`): the player's lap in progress, from
    /// its line crossing, including the crossing update (native +2 frame units
    /// are one simulation step); none before the line or after the finish.
    pub fn lap_clock(&self) -> Option<i32> {
        (!self.finished && (0..LAPS).contains(&self.ships[self.player].max_lap))
            .then(|| self.race_time - self.lap_start + 1)
    }

    /// [`Race::lap_clock`] for a split screen's second human.
    pub fn second_lap_clock(&self) -> Option<i32> {
        let s = self.second.as_ref()?;
        (!s.finished && (0..LAPS).contains(&self.ships[s.ship].max_lap))
            .then(|| self.race_time - s.lap_start + 1)
    }

    /// A step's first half: ships `0..SPLIT`. A
    /// pending second half runs first.
    ///
    /// A split-screen race (split.rs) steps with its own copies
    /// ([`Race::step_first_split`]; `TWO` in the shared bodies). Single
    /// player's never look for a second human, and what they call has
    /// single player's callers only, so it inlines as it did before the
    /// split screen. Functions both call take a `SPLIT` marker for the same
    /// reason: each mode calls its own copy.
    #[inline(never)]
    pub fn step_first(&mut self, w: &World, input: &Input) {
        self.step_first_in::<false>(w, input)
    }

    /// [`Race::step_first`] for a split screen, built for size: the split
    /// screen's code shares single player's race region.
    #[inline(never)]
    #[optimize(size)]
    pub fn step_first_split(&mut self, w: &World, input: &Input) {
        self.step_first_in::<true>(w, input)
    }

    #[inline(always)]
    fn step_first_in<const TWO: bool>(&mut self, w: &World, input: &Input) {
        if TWO { self.step_second_split(w) } else { self.step_second(w) }
        if self.demo.finished() { return; }
        // Profiling sub-stages (compiled out of normal builds); the SDK's
        // stage ids are shared names, mapped here as: active_room_window =
        // ships, room_surface_cache = weapons, room_visible_list = ship
        // contacts, room_cell_select = order and camera.
        telemetry::stage_begin(stage::ACTIVE_ROOM_WINDOW);
        // Native UpdateShips runs the whole SetUnitVectors pass before any
        // driver. Driver work still spans the same two rendered halves.
        self.begin_ships(w);
        self.step_ships::<TWO>(w, input, 0..SPLIT);
        telemetry::stage_end(stage::ACTIVE_ROOM_WINDOW);
        self.pending = Some(*input);
    }

    fn active_driver(&self, i: usize) -> bool {
        match self.contacts {
            crate::contacts::Mode::HeadToHead { owner, serial } => i == owner || i == serial,
            _ => true,
        }
    }

    fn begin_ships(&mut self, w: &World) {
        // Native multiplayer clears accepted notices before local callbacks.
        // Local split has no serial transport; both seats own local callbacks.
        if self.second.is_some() {
            for ship in &mut self.ships { ship.have_fired = 0; }
        }
        for i in 0..SHIPS {
            if !self.active_driver(i) { continue; }
            let finished = if i == self.player { self.finished } else {
                self.second.as_ref().is_some_and(|s| s.ship == i && s.finished)
            };
            if finished { self.ships[i].flags &= !flags::RACING; }
            // Native serialShip gets its axes/search from the other console.
            // In local split-screen both humans are owned local callbacks.
            self.ships[i].begin_step(w);
        }
    }

    fn step_ships<const TWO: bool>(&mut self, w: &World, input: &Input, range: core::ops::Range<usize>) {
        if TWO {
            return self.step_ships_split(w, input, range);
        }
        // Prepass axes/section/side are fixed, while callback-owned combat
        // flags and decision counts remain live in native ordinal order.
        for i in range {
            if !self.active_driver(i) { continue; }
            let input = if i == self.player && !self.finished { *input } else { Input::default() };
            let live = self.driver_others(i, self.player);
            let head = match self.contacts {
                crate::contacts::Mode::HeadToHead { owner, serial } => Some([owner, serial]),
                _ => None,
            };
            let weapons = &mut self.weapons;
            let player = self.player;
            self.ships[i].drive_with_fire(w, &input, &live, &self.circuit, &mut self.rng,
                &mut |ship| Self::dispatch_remote(weapons, ship, i, player, head));
        }
    }

    /// [`Race::step_ships`] with two humans: each drives with their own
    /// input, and each rival compares the leading human's progress.
    #[inline(never)]
    fn step_ships_split(&mut self, w: &World, input: &Input, range: core::ops::Range<usize>) {
        let Some(second) = self.second.as_ref() else { return };
        let (ship2, input2, finished2) = (second.ship, second.input, second.finished);
        for i in range {
            if !self.active_driver(i) { continue; }
            let input = if i == self.player && !self.finished {
                *input
            } else if i == ship2 && !finished2 {
                input2
            } else {
                Input::default()
            };
            let reference = self.leading_human();
            let live = self.driver_others(i, reference);
            let head = match self.contacts {
                crate::contacts::Mode::HeadToHead { owner, serial } => Some([owner, serial]),
                _ => None,
            };
            let weapons = &mut self.weapons;
            let player = self.player;
            self.ships[i].drive_with_fire(w, &input, &live, &self.circuit, &mut self.rng,
                &mut |ship| Self::dispatch_remote(weapons, ship, i, player, head));
        }
    }

    /// Consume the native remote callback decision before the next ordinal.
    fn dispatch_remote(weapons: &mut Weapons, ship: &mut Ship, i: usize, player: usize, head: Option<[usize; 2]>) {
        weapons.dispatch_remote(ship, i, player, head);
    }

    /// A step's second half, if one is pending: ships `SPLIT..`, weapons,
    /// contacts, order and camera, with the first half's input.
    #[inline(never)]
    pub fn step_second(&mut self, w: &World) {
        self.step_second_in::<false>(w)
    }

    /// [`Race::step_second`] for a split screen, built for size.
    #[inline(never)]
    #[optimize(size)]
    pub fn step_second_split(&mut self, w: &World) {
        self.step_second_in::<true>(w)
    }

    #[inline(always)]
    fn step_second_in<const TWO: bool>(&mut self, w: &World) {
        let Some(input) = self.pending.take() else { return };
        let input = &input;
        telemetry::stage_begin(stage::ACTIVE_ROOM_WINDOW);
        self.step_ships::<TWO>(w, input, SPLIT..SHIPS);
        telemetry::stage_end(stage::ACTIVE_ROOM_WINDOW);
        // The droid moves after the ships (the original's order).
        let sound = if TWO { self.droid.step_split(w, &mut self.ships[self.player], &mut self.camera.section) } else { self.droid.step(w, &mut self.ships[self.player], &mut self.camera.section) };
        crate::audio::droid::<TWO>(sound);
        if TWO {
            if let Some(s) = self.second.as_mut() {
                let sound = s.droid.step_split(w, &mut self.ships[s.ship], &mut s.camera.section);
                crate::audio::second_droid(sound);
            }
        }
        // PAL Racectrl calls camera then cone before weapons/effects. A hit
        // produced below therefore shakes the next callback's camera, rather
        // than retroactively moving this callback's native cone draw order.
        // HUD finish handoff below likewise selects the following camera mode.
        self.camera.follow(w, &mut self.ships[self.player], input.view, input.look_back, self.droid.pos, &mut self.rng);
        if TWO {
            if let Some(s) = self.second.as_mut() {
                let ship = &mut self.ships[s.ship];
                s.camera.shake = s.camera.shake.max(core::mem::take(&mut ship.shake_request) as i32);
                s.camera.follow(w, ship, s.input.view, s.input.look_back, s.droid.pos, &mut self.rng);
            }
        }
        self.exhaust.step(&self.ships, self.player, self.second.as_ref().map(|s|s.ship), &mut self.rng);
        telemetry::stage_begin(stage::ROOM_SURFACE_CACHE);
        if TWO { self.weapons_step_split(w, input) } else { self.weapons_step(w, input) }
        // Hits on the player shake the screen for 20 steps (the original's
        // long shake), an electrocuted cockpit for 2.
        if core::mem::take(&mut self.weapons.player_hit) {
            self.camera.shake = 20;
        }
        let request = core::mem::take(&mut self.ships[self.player].shake_request) as i32;
        self.camera.shake = self.camera.shake.max(request);
        telemetry::stage_end(stage::ROOM_SURFACE_CACHE);
        telemetry::stage_begin(stage::ROOM_VISIBLE_LIST);
        self.contacts_step();
        self.weapons.effects_with_rng(&mut self.particles, &self.ships, &mut self.rng);
        self.particles.step_with_rng::<TWO>(&mut self.rng);
        self.pickups_step::<TWO>(w);
        // Native attract lifetime/input is checked after the completed fleet,
        // weapons and effects callback, including a pending half drained below.
        self.demo.step();
        telemetry::stage_end(stage::ROOM_VISIBLE_LIST);
        for s in &self.ships {
            if s.impacted {
                crate::audio::play_at(wo_format::sfx::IMPACT, s.world_pos());
            }
        }
        telemetry::stage_begin(stage::ROOM_CELL_SELECT);
        self.hud_progress(w);

        if TWO {
            self.second_progress(w);
        }
        // Tunnels echo: the reverb follows the camera's section (a split
        // screen's more enclosed one).
        let mut faces = w.section(self.camera.section).face_count as i32;
        if TWO {
            if let Some(s) = &self.second {
                faces = faces.max(w.section(s.camera.section).face_count as i32);
            }
        }
        crate::audio::reverb_step::<TWO>(faces);
        telemetry::stage_end(stage::ROOM_CELL_SELECT);
        #[cfg(feature = "sim-trace")]
        trace(&self.ships[self.player], &self.ships);
    }

    /// Native outer HUD owner, after drivers, weapons and contacts.
    fn hud_progress(&mut self, w: &World) {
        if self.hud_updates {
            crate::race_hud::update(
                &mut self.ships,
                self.player,
                self.hud_participants,
                self.circuit.start_line as i32,
                w.main_sections as i32,
                &mut self.crossed_line,
            );
            if self.ships[self.player].mode != Mode::Intro {
                self.race_time += 1;
            }
            let lap = self.ships[self.player].max_lap;
            if lap > self.last_lap && !self.finished {
                if (1..=LAPS).contains(&lap) {
                    self.lap_times[lap as usize - 1] = self.race_time - self.lap_start;
                }
                self.lap_start = self.race_time;
                self.last_lap = lap;
            }
            // A time trial hands out a turbo at every forward crossing of the
            // line (HUD.C), a repeated one included.
            if !self.armed && self.ships[self.player].crossed {
                self.ships[self.player].weapon = weapons::kind::TURBO;
            }
            crate::race_hud::finish_non_owner(&mut self.ships, self.player, self.hud_participants, LAPS);
            if self.ships[self.player].max_lap >= LAPS && !self.finished {
                self.finished = true;
                // The race time is its laps' (the original's clock starts at the
                // line, not on the grid).
                self.finish_time = self.lap_times.iter().sum();
                // The autopilot takes over at the original's cruising pace (HUD.C).
                let s = &mut self.ships[self.player];
                s.remote_thrust_max = 3160;
                s.remote_thrust_mag = 32;
                s.speed = 3160;
                s.update_timer = 0;
                s.flags &= !(flags::SHIELDED | flags::VIEW_INTERNAL | flags::RACING);
                self.camera.finished();
            }
            self.rank(w);
        }
    }

    /// The second human's laps, finish, shake and camera, as for the first.
    fn second_progress(&mut self, w: &World) {
        let Some(s) = self.second.as_mut() else { return };
        let ship = &mut self.ships[s.ship];
        if self.hud_updates {
            let lap = ship.max_lap;
            if lap > s.last_lap && !s.finished {
                if (1..=LAPS).contains(&lap) {
                    s.lap_times[lap as usize - 1] = self.race_time - s.lap_start;
                }
                s.lap_start = self.race_time;
                s.last_lap = lap;
            }
            if !self.armed && ship.crossed {
                ship.weapon = weapons::kind::TURBO;
            }
            if lap >= LAPS && !s.finished {
                s.finished = true;
                s.finish_time = s.lap_times.iter().sum();
                ship.remote_thrust_max = 3160;
                ship.remote_thrust_mag = 32;
                ship.speed = 3160;
                ship.update_timer = 0;
                ship.flags &= !(flags::SHIELDED | flags::VIEW_INTERNAL | flags::RACING);
                s.camera.finished();
            }
        }
        s.camera.shake = s.camera.shake.max(core::mem::take(&mut ship.shake_request) as i32);
    }

    #[inline(never)]
    fn weapons_step(&mut self, w: &World, input: &Input) {
        self.weapons_step_in::<false>(w, input)
    }

    /// [`Race::weapons_step`] for a split screen, built for size.
    #[inline(never)]
    #[optimize(size)]
    fn weapons_step_split(&mut self, w: &World, input: &Input) {
        self.weapons_step_in::<true>(w, input)
    }

    #[inline(always)]
    fn weapons_step_in<const TWO: bool>(&mut self, w: &World, input: &Input) {
        use weapons::kind;
        let head = match self.contacts {
            crate::contacts::Mode::HeadToHead { owner, serial } => Some([owner, serial]),
            _ => None,
        };
        // The player's lock and trigger.
        let p = self.player;
        let held = self.ships[p].weapon;
        self.ships[p].weapon_target = if matches!(held, kind::MISSILE | kind::EBOLT | kind::REV_CON) { if TWO { weapons::find_target_split(&self.ships, p, w, head) } else { weapons::find_target(&self.ships, p, w) } } else { 0xFF };
        if input.fire && held != kind::NONE && self.ships[p].mode == Mode::Race && !self.finished {
            if self.ships[p].flags & flags::SHIELDED == 0 {
                self.weapons.fire(&mut self.ships, p, held, p);
            } else {
                // Shielded: the original refuses with the menu blip.
                crate::audio::play(wo_format::sfx::MENU_MOVE);
            }
        }
        // The second human's, with their own input.
        if let Some(s) = self.second.as_ref().filter(|_| TWO) {
            let (p, fire, finished) = (s.ship, s.input.fire, s.finished);
            let held = self.ships[p].weapon;
            self.ships[p].weapon_target = if matches!(held, kind::MISSILE | kind::EBOLT | kind::REV_CON) { if TWO { weapons::find_target_split(&self.ships, p, w, head) } else { weapons::find_target(&self.ships, p, w) } } else { 0xFF };
            if fire && held != kind::NONE && self.ships[p].mode == Mode::Race && !finished {
                if self.ships[p].flags & flags::SHIELDED == 0 {
                    self.weapons.fire(&mut self.ships, p, held, self.player);
                } else {
                    crate::audio::play(wo_format::sfx::MENU_MOVE);
                }
            }
        }
        if crate::shield::TEST && self.ships[p].mode == Mode::Race && !self.finished && self.ships[p].flags & flags::SHIELDED == 0 {
            self.weapons.fire(&mut self.ships, p, kind::SHIELD, self.player);
        }
        self.weapons.step(&mut self.ships, self.player, w, &mut self.particles, &mut self.rng, head);
        if weapons::TEST_EXPLODE && self.race_time % 60 == 30 {
            // As a missile hit on the player: three quarters of its speed
            // lost, then the explosion carried at what is left.
            let p = &mut self.ships[self.player];
            p.vel = p.vel.map(|c| c - (c * 3 >> 2));
            // (The autopilot drives by speed.)
            p.speed >>= 2;
            self.particles.explode_with_rng(p.world_pos(), crate::particles::kind::FIRE_WHITE, p.vel.map(|c| c >> 6), &mut self.rng);
        }
    }

    /// CycleWeaponGrids follows weapons, contact and effects in the
    /// completed callback; a pickup cannot be fired earlier in that step.
    fn pickups_step<const TWO: bool>(&mut self, w: &World) {
        if !self.armed { return; } // Native TimeTrial never calls CycleWeaponGrids.
        use weapons::kind;
        // Native grid record, then ordinal: a later grid can consume a
        // separate human RNG draw, and a taken grid stays unavailable to
        // later ordinals in this same callback.
        for grid in 0..self.pickups.count {
            for i in 0..SHIPS {
                let s = &mut self.ships[i];
                if self.armed && s.weapon == kind::NONE && s.flags & flags::VISIBLE != 0
                    && s.combat_attr & 2 == 0 && s.section == self.pickups.section(grid) {
                    let under = weapons::pickup_under::<TWO>(s, w);
                    let human = if TWO { s.player } else { i == self.player };
                    if under != wo_format::NO_PICKUP && self.pickups.collect(grid as u16) {
                        s.weapon = if human { weapons::TEST.unwrap_or_else(|| weapons::random::<TWO>(&mut self.rng)) } else { kind::ANY };
                        if human {
                            crate::audio::play(wo_format::sfx::POWERUP);
                            // The announcer names it (a free channel only).
                            if let Some(v) = weapons::voice(s.weapon) { crate::audio::announce(v); }
                        }
                    }
                }
            }
        }
        self.pickups.step(self.ships[self.player].combat_attr & 2 != 0);
    }

    /// HUD.C CalcPosition uses a pairwise projection in the ranked ship's
    /// section direction. Previous finishers retain their recorded position.
    #[inline(never)]
    fn rank(&mut self, w: &World) {
        let active = |i: usize| self.hud_participants & (1 << i) != 0;
        let old_finishers = self.finishers;
        let previous_order = self.finish_order;
        let finished = |i: usize| previous_order[..old_finishers].contains(&(i as u8));
        let mut positions = [1u8; SHIPS];
        for i in 0..SHIPS {
            if !active(i) || finished(i) { continue; }
            for j in 0..SHIPS {
                if i == j || !active(j) { continue; }
                if finished(j) || self.rank_ahead(w, i, j) {
                    positions[i] += 1;
                }
            }
            self.ships[i].position_rank = positions[i];
        }
        for i in 0..SHIPS {
            if active(i) && self.ships[i].max_lap >= LAPS && !finished(i) {
                self.finish_order[self.finishers] = i as u8;
                self.finishers += 1;
            }
        }
        // The results list follows the captured native positions. Its stable
        // ID tie only orders rows when per-ship projections share a rank.
        for i in old_finishers + 1..self.finishers {
            let mut j = i;
            while j > old_finishers && positions[self.finish_order[j] as usize] < positions[self.finish_order[j-1] as usize] {
                self.finish_order.swap(j,j-1);
                j -= 1;
            }
        }
        let mut order = [0u8; SHIPS];
        order[..self.finishers].copy_from_slice(&self.finish_order[..self.finishers]);
        let mut n = self.finishers;
        for i in 0..SHIPS as u8 {
            if !self.finish_order[..self.finishers].contains(&i) {
                order[n] = i;
                n += 1;
            }
        }
        for i in self.finishers + 1..SHIPS {
            let mut j = i;
            let key = |id: u8| (!active(id as usize), positions[id as usize]);
            while j > self.finishers && key(order[j]) < key(order[j-1]) {
                order.swap(j,j-1);
                j -= 1;
            }
        }
        self.order = order;
    }

    /// Whether j ranks ahead of i in native HUD.C's still-racing field.
    fn rank_ahead(&self, w: &World, i: usize, j: usize) -> bool {
        let a = &self.ships[i];
        let b = &self.ships[j];
        if a.total_section_num != b.total_section_num {
            return a.total_section_num < b.total_section_num;
        }
        let center = w.center(a.section);
        let direction = fx::sub(w.center(w.next(a.section)), center);
        let ab = fx::sub(a.world_pos(), center);
        let ac = fx::sub(b.world_pos(), w.center(b.section));
        let distance = |v| psx::rcos(psx::get_ang(v, direction) >> 3).wrapping_mul(psx::magnitude(v)) >> 12;
        let (da,db) = (distance(ab),distance(ac));
        da < db || (da == db && i > j)
    }

    /// The camera between the last two steps (`t` Q12).
    /// The player's view, cockpit or chase, as a setting changed in the
    /// pause menu asks: before the race view starts it picks the view the
    /// race starts in.
    pub fn set_internal_view(&mut self, internal: bool) {
        if self.camera.mode == CameraMode::Intro {
            self.camera.start_internal = internal;
        } else if internal {
            self.ships[self.player].flags |= flags::VIEW_INTERNAL;
        } else {
            self.ships[self.player].flags &= !flags::VIEW_INTERNAL;
        }
    }

    /// WALL COLLISION for the humans' ships: the sequel's response, or the
    /// original's (the computer ships always keep the original's).
    pub fn set_wall_2097(&mut self, on: bool) {
        let response = if on { crate::wall::Response::Sequel } else { crate::wall::Response::Original };
        for i in 0..SHIPS {
            if self.is_human(i) {
                self.ships[i].wall = response;
            }
        }
    }

    /// While paused: moves the camera one step for a changed setting (view
    /// or distance) with the race standing still. A few calls let the chase
    /// camera's spring settle at its new distance.
    pub fn refresh_camera(&mut self, w: &World) {
        if self.camera.mode != CameraMode::Intro {
            let internal = self.ships[self.player].flags & flags::VIEW_INTERNAL != 0;
            match self.camera.mode {
                CameraMode::Internal if !internal => self.camera.mode = CameraMode::External,
                CameraMode::External if internal => self.camera.mode = CameraMode::Internal,
                _ => {}
            }
        }
        self.camera.update(w, &self.ships[self.player], &mut self.rng);
    }

    /// A split screen's pause: the view and distance settings apply to
    /// the second player's camera too, moved one step as [`Self::refresh_camera`].
    #[optimize(size)]
    pub fn refresh_second_camera(&mut self, w: &World) {
        let internal = if self.camera.mode == CameraMode::Intro {
            self.camera.start_internal
        } else {
            self.ships[self.player].flags & flags::VIEW_INTERNAL != 0
        };
        let chase = self.camera.chase;
        let Some(s) = self.second.as_mut() else { return };
        s.camera.chase = chase;
        let ship = &mut self.ships[s.ship];
        if s.camera.mode == CameraMode::Intro {
            s.camera.start_internal = internal;
        } else {
            if internal {
                ship.flags |= flags::VIEW_INTERNAL;
            } else {
                ship.flags &= !flags::VIEW_INTERNAL;
            }
            match s.camera.mode {
                CameraMode::Internal if !internal => s.camera.mode = CameraMode::External,
                CameraMode::External if internal => s.camera.mode = CameraMode::Internal,
                _ => {}
            }
        }
        s.camera.update(w, ship, &mut self.rng);
    }

    pub fn view(&self, t: i32) -> View {
        self.camera_view(&self.camera, t)
    }

    /// A split screen's two views, as [`Race::view`] (its own copy).
    pub fn split_views(&self, t: i32) -> [View; 2] {
        let second = self.second.as_ref().map_or(&self.camera, |s| &s.camera);
        [self.camera_view(&self.camera, t), self.camera_view(second, t)]
    }

    /// The same interpolated camera pose as the view, and that camera's
    /// spring velocity for sound. The player's velocity is a different owner.
    pub fn audio_camera(&self, t: i32) -> (V3, V3) {
        self.camera_audio(&self.camera, t)
    }

    /// Local split adaptation: each view has its own actual listener.
    pub fn split_audio_cameras(&self, t: i32) -> [(V3, V3); 2] {
        let second = self.second.as_ref().map_or(&self.camera, |s| &s.camera);
        [self.camera_audio(&self.camera, t), self.camera_audio(second, t)]
    }

    fn camera_audio(&self, c: &Camera, t: i32) -> (V3, V3) {
        let t = if self.pending.is_some() { 4096 } else { t };
        (fx::lerp_angle(c.prev_angle, c.angle, t), c.vel.map(|v| (v >> 6) as i16 as i32))
    }

    #[inline(always)]
    fn camera_view(&self, c: &Camera, t: i32) -> View {
        // The camera steps in the second half: until then it is at its latest.
        let t = if self.pending.is_some() { 4096 } else { t };
        let pos = fx::lerp(c.prev_pos, c.pos, t).map(|v| v >> 6);
        let angle = fx::lerp_angle(c.prev_angle, c.angle, t);
        let (r, d, f) = fx::basis(angle);
        let row = |v: V3| v.map(|x| x.clamp(-4096, 4096) as i16);
        View::new(pos, Mat3I16 { m: [row(r), row(d), row(f)] })
    }

    /// The rescue droid between the last two steps (`t` Q12), upright. It
    /// steps in the second half, so until then it is at its latest, as the
    /// camera is: drawn at the frame's phase it showed the step before the
    /// camera's on every first-half frame and jumped back and forth at 60 Hz.
    pub fn droid_pose(&self, t: i32) -> Instance {
        droid_pose_of(&self.droid, if self.pending.is_some() { 4096 } else { t })
    }

    /// The position of [`Race::droid_pose`] alone.
    #[inline(always)]
    pub fn droid_pos(&self, t: i32) -> V3 {
        fx::lerp(self.droid.prev_pos, self.droid.pos, if self.pending.is_some() { 4096 } else { t })
    }

    /// A split screen's two rescue droids, as [`Race::droid_pose`].
    pub fn split_droid_poses(&self, t: i32) -> [Instance; 2] {
        let second = self.second.as_ref().map_or(&self.droid, |s| &s.droid);
        [droid_pose_of(&self.droid, t), droid_pose_of(second, t)]
    }
}

#[inline(always)]
fn droid_pose_of(d: &Droid, t: i32) -> Instance {
    let hdg = fx::lerp_angle([0, d.prev_hdg << 8, 0], [0, d.hdg << 8, 0], t);
    let (right, down, fwd) = fx::basis(hdg);
    Instance { pos: fx::lerp(d.prev_pos, d.pos, t), right, down, fwd }
}

impl Race {
    pub fn ship_pose(&self, i: usize, t: i32) -> Instance {
        self.ship_pose_in(i, t)
    }

    /// [`Race::ship_pose`] for a split screen (its own copy).
    pub fn ship_pose_split(&self, i: usize, t: i32) -> Instance {
        self.ship_pose_in(i, t)
    }

    /// The position of [`Race::ship_pose`] alone, for the view tests that
    /// decide whether the rest of the pose is needed.
    #[inline(always)]
    pub fn ship_pos(&self, i: usize, t: i32) -> V3 {
        let s = &self.ships[i];
        fx::lerp(s.prev_pos, s.pos, self.ship_phase(i, t)).map(|v| v >> 6)
    }

    #[inline(always)]
    fn ship_phase(&self, i: usize, t: i32) -> i32 {
        if self.pending.is_some() { if i >= SPLIT { 4096 } else { 0 } } else { t }
    }

    /// While a step's second half is pending, every ship is drawn at the
    /// step the camera shows: ships `SPLIT..` and the camera have not moved
    /// yet (their latest state, t = 4096), ships `..SPLIT` have, so they are
    /// drawn where they were (t = 0). Drawn at the frame's phase instead, a
    /// frame that started a VBlank late (phase one half) put ships `..SPLIT`
    /// half a step ahead of the camera and the next frame put them back: the
    /// ship flickering near and far on the console (wo-console-1125).
    #[inline(always)]
    fn ship_pose_in(&self, i: usize, t: i32) -> Instance {
        let pos = self.ship_pos(i, t);
        let t = self.ship_phase(i, t);
        let s = &self.ships[i];
        // The ship's axes are basis(prev_angle) (Ship::update sets both
        // together). An unturned ship, or one drawn at its previous step,
        // lerps to prev_angle up to whole turns, which sin and cos ignore,
        // so the stored axes are the same basis without recomputing it.
        let (right, down, fwd) = if t == 0 || fx::same(s.prev_angle, s.angle) {
            (s.right, s.down, s.fwd)
        } else {
            fx::basis(fx::lerp_angle(s.prev_angle, s.angle, t))
        };
        Instance { pos, right, down, fwd }
    }

    /// Where a ship's shadow falls: nose and wing tips dropped onto the
    /// base face under it.
    pub fn shadow(&self, w: &World, i: usize, pose: &Instance) -> [V3; 3] {
        self.shadow_in(w, i, pose)
    }

    /// [`Race::shadow`] for a split screen (its own copy).
    pub fn shadow_split(&self, w: &World, i: usize, pose: &Instance) -> [V3; 3] {
        self.shadow_in(w, i, pose)
    }

    /// `pos` dropped onto the shadow's plane: every corner of the ship's
    /// shadow lies within [`SHADOW_SPAN`] of it.
    #[inline(always)]
    pub fn shadow_centre(&self, w: &World, i: usize, pos: V3) -> V3 {
        let s = &self.ships[i];
        let base = w.base_face(s.section);
        let n = w.normal(base);
        fx::sub(pos, fx::scale(n, world::height(pos, w.vertex(s.section, base, 0), n), 12))
    }

    #[inline(always)]
    fn shadow_in(&self, w: &World, i: usize, pose: &Instance) -> [V3; 3] {
        let s = &self.ships[i];
        // Each corner onto the road face under it (World::corners_under): the
        // original drops all three onto the section's first base face, which
        // leaves corners off the road over the other half of a banked
        // section, and past a crest or a dip in the next or previous section.
        let side = (s.flags & flags::LEFT_SIDE == 0) as u16;
        let at = |f: i32, r: i32| fx::add(fx::add(pose.pos, fx::along(pose.fwd, f)), fx::along(pose.right, r));
        w.corners_under(s.section, side, [at(-384, -256), at(-384, 256), at(384, 0)], &self.shadow_faces[i])
    }
}

impl Camera {
    /// The intro camera on `ship`.
    fn new(w: &World, ship: &Ship, rng: &mut Rng) -> Self {
        Self::new_for(w, ship, rng, 0)
    }

    fn new_for(w: &World, ship: &Ship, rng: &mut Rng, seat: usize) -> Self {
        let mut camera = Camera {
            mode: CameraMode::Intro,
            shake: 0,
            start_internal: true,
            chase: 1024,
            timer: 0,
            still: [0; 3],
            lift: camera_lift(seat),
            lift_seat: seat,
            section: ship.section,
            droid: [0; 3],
            pos: ship.pos,
            vel: [0; 3],
            angle: [0; 3],
            prev_pos: ship.pos,
            prev_angle: [0; 3],
            back: false,
        };
        camera.update(w, ship, rng);
        camera.prev_pos = camera.pos;
        camera.prev_angle = camera.angle;
        camera
    }

    /// HUD.C hands the local finished human to the native attract camera.
    /// A split screen has one local view for each human.
    fn finished(&mut self) {
        self.mode = CameraMode::Orbit;
        self.timer = 0;
        self.back = false;
    }

    /// One step of the camera on its human's ship: the start view chosen
    /// during the swing, Triangle's view switch, the droid camera while the
    /// droid (at `droid`) has the ship, then the move.
    #[inline(always)]
    fn follow(&mut self, w: &World, ship: &mut Ship, view: bool, back: bool, droid: V3, rng: &mut Rng) {
        if self.mode == CameraMode::Intro {
            // Triangle during the swing picks this race's starting view.
            if view {
                self.start_internal = !self.start_internal;
            }
            if ship.update_timer <= ship::TIME_RACE_VIEW {
                if self.start_internal {
                    ship.flags |= flags::VIEW_INTERNAL;
                } else {
                    ship.flags &= !flags::VIEW_INTERNAL;
                }
                self.mode = CameraMode::External;
            }
        } else if view && ship.mode == Mode::Intro {
            // After the swing the countdown still runs; Triangle switches
            // the view as it does in the race.
            ship.flags ^= flags::VIEW_INTERNAL;
        }
        // The droid camera while the droid has the ship, then back.
        if ship.flags & flags::REMOTE_VIEW != 0 {
            self.mode = CameraMode::Droid;
            self.droid = droid;
        } else if self.mode == CameraMode::Droid {
            self.mode = CameraMode::External;
        }
        if ship.flags & flags::VIEW_INTERNAL != 0 {
            if self.mode == CameraMode::External {
                self.mode = CameraMode::Internal;
            }
        } else if self.mode == CameraMode::Internal {
            self.mode = CameraMode::External;
        }
        // Looking back only in a race's own views: the swing, the droid and
        // the attract shots keep their cameras.
        let back = back && matches!(self.mode, CameraMode::External | CameraMode::Internal);
        let turned = back != self.back;
        self.back = back;
        self.update(w, ship, rng);
        if turned {
            // The view turns round at once, not through the half turn.
            self.prev_pos = self.pos;
            self.prev_angle = self.angle;
        }
    }

    #[inline(never)]
    fn update(&mut self, w: &World, ship: &Ship, rng: &mut Rng) {
        if self.shake > 0 {
            self.shake -= 1;
        }
        self.prev_pos = self.pos;
        self.prev_angle = self.angle;
        let sp = ship.world_pos();
        match self.mode {
            CameraMode::Intro => {
                // Swing round the player's ship on the grid.
                let t = ship.update_timer - ship::TIME_RACE_VIEW;
                let swing = psx::rsin(t * 3);
                let mut pos = fx::sub(sp, fx::along(ship.fwd, 1024));
                pos[0] += swing;
                pos[1] -= 2 * t + 200;
                pos[2] += swing;
                self.section = w.nearest_section(pos, self.section, false).0;
                self.pos = pos.map(|c| c << 6);
                let target = fx::sub(sp, pos);
                self.angle = [(psx::sar(ship.angle[0] >> 8, 1)) << 8, -(psx::ratan2(target[0], target[2]) << 8), 0];
            }
            CameraMode::External if self.back => {
                // Looking back from the chase view: the camera swings round
                // to the ship's front, as far ahead as it sits behind, and
                // looks at the ship and the track behind it.
                let mut pos = fx::add(sp, fx::along(ship.fwd, self.chase));
                pos[1] -= 200 * self.chase / 1024;
                self.section = w.nearest_section(pos, self.section, false).0;
                self.pos = pos.map(|c| c << 6);
                self.vel = [0; 3];
                self.angle = turned_round([ship.angle[0], ship.angle[1], 0]);
            }
            CameraMode::External => {
                let mut pos = fx::sub(sp, fx::along(ship.fwd, self.chase));
                pos[1] -= 200 * self.chase / 1024;
                self.section = w.nearest_section(pos, self.section, false).0;
                let next = w.next(self.section);
                let target = psx::target_pos(pos, w.center(next), w.center(self.section));
                let off = fx::sub(pos, target);
                // CAMERA.C / PAL80020b34: narrow after acceleration, then
                // truncate signed damping toward zero, and narrow again.
                let velocity = core::array::from_fn(|i| {
                    let acc = off[i].wrapping_mul(60) / crate::rate::FR60;
                    let v = ((self.vel[i] >> 6).wrapping_sub(acc >> 6)) as i16 as i32;
                    (v - psx::sar(v, 3)) as i16 as i32
                });
                self.vel = velocity.map(|v| v << 6);
                self.lift += psx::magnitude(off) >> 7;
                self.lift -= self.lift >> 4;
                carry_camera_lift(self.lift_seat, self.lift);
                pos = fx::add(pos, velocity);
                pos[1] -= self.lift;
                self.pos = pos.map(|c| c << 6);
                self.angle = [ship.angle[0], ship.angle[1], 0];
            }
            CameraMode::Internal => {
                self.section = ship.section;
                // Native computes the fin from the current angles, then shifts
                // before subtracting; it does not reuse the prepass axes.
                let fin = psx::axes(ship.angle).1;
                self.pos = fx::sub(sp, fin.map(|v| v >> 5)).map(|v| v << 6);
                self.angle = if self.back { turned_round(ship.angle) } else { ship.angle };
            }
            CameraMode::Droid => {
                let c = w.center(self.section);
                let pos = [c[0] + 300, c[1] - 1500, c[2] + 300];
                self.pos = pos.map(|c| c << 6);
                let t = fx::sub(self.droid, pos);
                let flat = psx::magnitude([t[0], 0, t[2]]);
                self.angle = [-(psx::ratan2(t[1], flat) << 8), -(psx::ratan2(t[0], t[2]) << 8), 0];
            }
            CameraMode::Orbit | CameraMode::Trackside => {
                if self.timer == 0 {
                    // A new shot, either kind at random.
                    self.mode = if rng.range(0, 2) == 0 { CameraMode::Orbit } else { CameraMode::Trackside };
                    self.timer = 150;
                    // The trackside camera waits 500 units above the centre
                    // of the eleventh section ahead.
                    let mut s = ship.section;
                    for _ in 0..11 {
                        s = w.next(s);
                    }
                    self.section = s;
                    self.still = fx::sub(w.center(s), [0, 500, 0]);
                }
                self.timer -= 1;
                let pos = if self.mode == CameraMode::Orbit {
                    // Behind the ship, a sixth of a unit vector back, raised
                    // with its pitch and along its up axis, and swinging
                    // round it as the shot runs.
                    self.section = ship.section;
                    let turn = self.timer * 8;
                    let p = [
                        sp[0] + psx::rsin(ship.angle[1] >> 8) / 6 + (psx::rsin(turn) >> 3),
                        sp[1] + (ship.angle[0] >> 10) - 400,
                        sp[2] - psx::rcos(ship.angle[1] >> 8) / 6 + (psx::rcos(turn) >> 3),
                    ];
                    fx::sub(p, psx::axes(ship.angle).1.map(|c| c >> 4))
                } else {
                    self.still
                };
                self.pos = pos.map(|c| c << 6);
                let t = fx::sub(sp, pos);
                let flat = psx::magnitude([t[0], 0, t[2]]);
                self.angle = [-(psx::ratan2(t[1], flat) << 8), -(psx::ratan2(t[0], t[2]) << 8), 0];
            }
        }
        // Cutting between modes should not smear across the cut.
        if fx::len(fx::sub(self.pos, self.prev_pos)) > 64 * 4000 {
            self.prev_pos = self.pos;
            self.prev_angle = self.angle;
        }
    }
}

/// The player ship's state after each step, in the original's units, for
/// headless comparisons with the original game (watch its words).
#[cfg(feature = "sim-trace")]
#[no_mangle]
pub static mut SIM_TRACE: [i32; 32] = [0; 32];

#[cfg(feature = "sim-trace")]
#[inline(never)]
fn trace(s: &Ship, ships: &[Ship; SHIPS]) {
    let p = s.world_pos();
    // SAFETY: written only here, from the race step; read by the emulator.
    let t = unsafe { &mut *core::ptr::addr_of_mut!(SIM_TRACE) };
    t[0] += 1;
    t[1] = s.section as i32;
    t[2] = s.flags as i32;
    t[3..6].copy_from_slice(&p);
    t[6..9].copy_from_slice(&s.vel);
    t[9] = (s.angle[1] >> 8) & 0xFFFF | (s.angle[0] >> 8) << 16;
    t[10] = (s.angle[2] >> 8) & 0xFFFF | (s.ang_vel[1] >> 2) << 16;
    t[11] = (s.ang_vel[0] >> 4) & 0xFFFF | (s.ang_vel[2] >> 8) << 16;
    t[12] = s.brake_left & 0xFFFF | s.brake_right << 16;
    t[13] = s.speed & 0xFFFF | s.thrust_mag << 16;
    t[14] = s.lap;
    t[15] = s.mode as i32;
    // Every ship's speed and section (the remote ships' drive).
    for (i, o) in ships.iter().enumerate() {
        t[16 + i] = o.speed;
        t[24 + i] = o.section as i32;
    }
}

/// A random grid, the pilot in each slot from the back with the player's
/// at slot 0 (a single race's, and a championship's first). `SPLIT` is the
/// split screen's own copy (see [`Race::step_first`]).
pub fn championship_grid<const SPLIT: bool>(player: u8, rng: &mut Rng) -> [u8; SHIPS] {
    let mut slots = [0u8; SHIPS];
    let mut used = [false; SHIPS];
    slots[0] = player;
    used[0] = true;
    for pilot in 0..SHIPS as u8 {
        if pilot == player { continue; }
        loop {
            let at = rng.range(0, SHIPS as i32) as usize;
            if used[at] { continue; }
            slots[at] = pilot;
            used[at] = true;
            break;
        }
    }
    slots
}

/// SHIPS.C keeps the leader and swaps5/6, then assigns the four middle
/// slots with repeated rand%4 draws (including rejected used slots).
fn later_championship_grid(first: [u8; SHIPS], rng: &mut Rng) -> [u8; SHIPS] {
    let mut next = first;
    if rng.range(0, 2) != 0 { next.swap(5, 6); }
    let mut used = [false; 5];
    for at in 1..5 {
        loop {
            let pick = 1 + rng.range(0, 4) as usize;
            if used[pick] { continue; }
            used[pick] = true;
            next[at] = first[pick];
            break;
        }
    }
    next
}

#[cfg(test)]
#[path = "finish_camera_tests.rs"]
mod finish_camera_tests;

#[cfg(test)]
#[path = "ai_fleet_tests.rs"]
mod ai_fleet_tests;

#[cfg(test)]
#[path = "finish_rank_tests.rs"]
mod finish_rank_tests;

#[cfg(test)]
#[path = "finish_results_tests.rs"]
mod finish_results_tests;

#[cfg(test)]
#[path = "audio_camera_tests.rs"]
mod audio_camera_tests;

#[cfg(test)]
mod lap_clock_owner_tests {
    use super::*;

    #[test]
    fn crossing_frame_reverse_resume_and_finish_keep_native_clock_ownership() {
        let _lock = world::TEST_LOCK.lock().unwrap();
        let data = std::env::var_os("WO_NATIVE_TEST_DATA").map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::Path::new(file!()).parent().unwrap().parent().unwrap().parent().unwrap().join("data"));
        let bytes = std::fs::read(data.join("tracks/chunk_2.wot")).unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let common_bytes = std::fs::read(data.join("common.woc")).unwrap();
        let common = wo_format::Common::parse(&common_bytes).unwrap();
        let w = World::new::<false>(&track);
        let h = track.header;
        let circuit = Circuit { start_line:h.start_line, behind_speed:h.behind_speed as i32,
            spread_base:h.spread_base as i32, spread_factor:h.spread_factor as i32 };
        let hulls = core::array::from_fn(|m| {
            let v = common.bank.vertices_of(&common.parts(wo_format::model::COLLISION+m)[0]);
            core::array::from_fn(|i|[v[i].x as i32,v[i].y as i32,v[i].z as i32])
        });
        let mut r = Race::new(&w,0,0,circuit,1595,&hulls,None);
        for s in &mut r.ships { s.mode=Mode::Race; }
        assert_eq!(r.lap_clock(),None);
        let line = h.start_line as i32;
        let cross = |r:&mut Race,prev:i32,now:i32| {
            r.ships[r.player].prev_section_num=prev;
            r.ships[r.player].section_num=now;
            r.hud_progress(&w);
        };
        cross(&mut r,line,line+1);
        assert_eq!(r.lap_clock(),Some(1));
        assert_eq!(r.lap_times,[0;3]);
        cross(&mut r,line+1,line); // Reverse does not rewind lapNo or clock.
        assert_eq!(r.lap_clock(),Some(2));
        cross(&mut r,line,line+1); // Repeated forward crossing resumes same lap.
        assert_eq!(r.lap_clock(),Some(3));
        assert_eq!(r.ships[r.player].lap,1);
        cross(&mut r,line,line+1); // Next legitimate lap owns a fresh bucket.
        assert_eq!(r.lap_clock(),Some(1));
        assert_eq!(r.lap_times,[3,0,0]);
        cross(&mut r,line,line+1);
        cross(&mut r,line,line+1);
        assert!(r.finished);
        assert_eq!(r.lap_clock(),None);
        assert_eq!(r.lap_times,[3,1,1]);
        assert_eq!(r.finish_time,5);
        assert_eq!(r.finish_elapsed(),0);
        assert!(!r.results_ready(false));
        cross(&mut r,line+1,line+1);
        assert_eq!(r.finish_elapsed(),1);
        assert_eq!(r.lap_times,[3,1,1]);
        assert_eq!(crate::rate::record_steps(r.finish_time as u32),if crate::rate::PAL {6}else{5});

        let mut slot = MaybeUninit::uninit();
        let r = Race::init_split(&mut slot,&w,0,1,0,circuit,1595,&hulls);
        for s in &mut r.ships {s.mode=Mode::Race;}
        assert_eq!(r.second_lap_clock(),None);
        for step in 0..5 {
            for i in [0,1] {
                // First human finishes one outer update before the second.
                let crossing = if i==0 {step<4}else{step==0 || step>=2};
                r.ships[i].prev_section_num=if crossing {line}else{line+1};
                r.ships[i].section_num=line+1;
            }
            r.hud_progress(&w);
            r.second_progress(&w);
            if step==0 {assert_eq!(r.second_lap_clock(),Some(1));}
            if step==3 {assert!(r.finished);assert!(!r.split_results_ready());}
        }
        assert!(r.all_finished());
        assert_eq!(r.second_lap_clock(),None);
        assert!(!r.split_results_ready());
        assert_eq!(r.lap_start,4);
        assert_eq!(r.second.as_ref().unwrap().lap_start,5);
        for i in [0,1] {r.ships[i].prev_section_num=line+1;}
        r.hud_progress(&w);
        r.second_progress(&w);
        assert!(r.split_results_ready());

    }
}

#[cfg(test)]
#[path = "native_rng_tests.rs"]
mod native_rng_tests;

#[cfg(test)]
#[path = "rescue_owner_tests.rs"]
mod rescue_owner_tests;

#[cfg(test)]
#[path = "camera_owner_tests.rs"]
mod camera_owner_tests;

#[cfg(test)]
mod exhaust_owner_tests {
    use super::*;
    #[test]
    fn cone_runs_once_after_complete_callback_and_not_during_render() {
        let _lock = world::TEST_LOCK.lock().unwrap();
        let data = std::path::PathBuf::from(std::env::var_os("WO_NATIVE_TEST_DATA").unwrap());
        let bytes = std::fs::read(data.join("tracks/chunk_2.wot")).unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let bytes = std::fs::read(data.join("common.woc")).unwrap();
        let common = wo_format::Common::parse(&bytes).unwrap();
        let w = World::new::<false>(&track);
        let h = track.header;
        let circuit = Circuit { start_line:h.start_line,behind_speed:h.behind_speed as i32,
            spread_base:h.spread_base as i32,spread_factor:h.spread_factor as i32 };
        let hulls = core::array::from_fn(|m| {
            let v = common.bank.vertices_of(&common.parts(wo_format::model::COLLISION+m)[0]);
            core::array::from_fn(|i|[v[i].x as i32,v[i].y as i32,v[i].z as i32])
        });
        let mut r = Race::new(&w,0,0,circuit,1595,&hulls,None);
        r.exhaust.configure(&r.ships,&common);
        let mut ordered = Race::new(&w,0,0,circuit,1595,&hulls,None);
        ordered.exhaust.configure(&ordered.ships,&common);
        for race in [&mut r,&mut ordered] {
            race.camera.mode=CameraMode::Orbit;
            race.camera.timer=0; // Force the actual camera's one draw.
            race.weapons.fire(&mut race.ships,race.player,weapons::kind::ROCKET,race.player);
            race.step_first(&w,&Input::default());
        }
        r.step_second(&w);
        // Bind the callback under test to actual production consumers in the
        // original PAL order. This is an initialized owner boundary, not a race journey.
        let input = ordered.pending.take().unwrap();
        ordered.step_ships::<false>(&w,&input,SPLIT..SHIPS);
        ordered.ending_droid(&w);
        ordered.camera.follow(&w,&mut ordered.ships[ordered.player],false,false,ordered.droid.pos,&mut ordered.rng);
        ordered.exhaust.step(&ordered.ships,ordered.player,None,&mut ordered.rng);
        ordered.weapons_step(&w,&input);
        ordered.contacts_step();
        ordered.weapons.effects_with_rng(&mut ordered.particles,&ordered.ships,&mut ordered.rng);
        ordered.particles.step_with_rng::<false>(&mut ordered.rng);
        ordered.hud_progress(&w);
        assert!(r.particles.count>0,"actual weapon effect must consume draws after cone");
        assert_eq!(r.camera.mode as u8,ordered.camera.mode as u8);
        assert_eq!(r.particles.count,ordered.particles.count);
        for (a,b) in r.particles.list.iter().zip(&ordered.particles.list) {
            assert_eq!((a.pos,a.vel,a.count),(b.pos,b.vel,b.count));
        }
        // A completed second half cannot be run again by a render-only frame.
        r.step_second(&w);
        let m = wo_format::model::SHIPS+model_of(r.ships[r.player].pilot);
        let base = common.bank.vertices_of(&common.parts(m)[0]);
        for _ in 0..30 {
            for (j,&v) in common.models[m].plume.iter().enumerate() {
                if v!=wo_format::NO_PLUME {
                    assert_eq!(r.exhaust.vertex(r.player,j,base[v as usize]),ordered.exhaust.vertex(r.player,j,base[v as usize]));
                }
            }
        }
        assert_eq!(r.rng.next(),ordered.rng.next());
    }
}

#[cfg(test)]
mod ai_dispatch_owner_tests {
    use super::*;
    #[test]
    fn shield_reservation_precedes_remaining_callback_and_next_ordinal() {
        let _lock = world::TEST_LOCK.lock().unwrap();
        let data = std::path::PathBuf::from(std::env::var_os("WO_NATIVE_TEST_DATA").unwrap());
        let bytes = std::fs::read(data.join("tracks/chunk_2.wot")).unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let bytes = std::fs::read(data.join("common.woc")).unwrap();
        let common = wo_format::Common::parse(&bytes).unwrap();
        let w = World::new::<false>(&track);
        let h = track.header;
        let circuit = Circuit { start_line:h.start_line,behind_speed:h.behind_speed as i32,
            spread_base:h.spread_base as i32,spread_factor:h.spread_factor as i32 };
        let hulls = core::array::from_fn(|m| {
            let v = common.bank.vertices_of(&common.parts(wo_format::model::COLLISION+m)[0]);
            core::array::from_fn(|i|[v[i].x as i32,v[i].y as i32,v[i].z as i32])
        });
        let mut r = Race::new(&w,0,0,circuit,1595,&hulls,None);

        let i=1;
        r.ships[i].mode=Mode::Race;
        r.ships[i].flags=flags::RACING|flags::VISIBLE;
        r.ships[i].weapon=weapons::kind::ANY;
        r.ships[i].fight_back=true;
        r.ships[i].start_accelerate=0;
        r.ships[i].update_timer=0;
        r.ships[i].total_section_num=2;
        r.ships[r.player].total_section_num=0;
        r.rng=Rng::new(9); // Independently enumerated BIOS draw20472%64=56: shield.
        let live=r.driver_others(i,r.player);
        let old_speed=r.ships[i].speed;
        let mut called=false;
        let weapons=&mut r.weapons;
        r.ships[i].drive_with_fire(&w,&Input::default(),&live,&r.circuit,&mut r.rng,&mut |ship| {
            called=true;
            assert_eq!(ship.speed,old_speed);
            assert_eq!(ship.update_timer,crate::rate::TIME_JUST_FRONT);
            Race::dispatch_remote(weapons,ship,i,0,None);
            assert_eq!(ship.have_fired,weapons::kind::SHIELD as i16);
            assert_ne!(ship.flags&flags::SHIELDED,0);
        });
        assert!(called);
        assert_eq!(r.ships[i].weapon,weapons::kind::NONE);
        r.begin_ships(&w); // Single-player does not clear the last accepted notice.
        assert_eq!(r.ships[i].have_fired,weapons::kind::SHIELD as i16);
        // Only one free native record: first ordinal owns it, next keeps hand.
        r.weapons=Weapons::new();
        for _ in 0..19 { r.weapons.fire(&mut r.ships,7,weapons::kind::ROCKET,0); }
        for owner in [1,2] {
            r.ships[owner].weapon=weapons::kind::ANY;
            r.ships[owner].have_fired=0;
            r.ships[owner].fire_request=weapons::kind::SHIELD;
            r.ships[owner].flags &= !flags::SHIELDED;
            Race::dispatch_remote(&mut r.weapons,&mut r.ships[owner],owner,0,None);
        }
        assert_eq!((r.ships[1].weapon,r.ships[1].have_fired),(0,weapons::kind::SHIELD as i16));
        assert_eq!((r.ships[2].weapon,r.ships[2].have_fired),(weapons::kind::SHIELD,0));
        assert_eq!(r.ships[2].flags&flags::SHIELDED,0);
        let mut slot=MaybeUninit::uninit();
        let split=Race::init_split(&mut slot,&w,0,1,0,circuit,1595,&hulls);
        split.ships[0].have_fired=weapons::kind::MISSILE as i16;
        split.ships[1].have_fired=weapons::kind::MINE as i16;
        split.begin_ships(&w);
        assert_eq!((split.ships[0].have_fired,split.ships[1].have_fired),(0,0));
    }
}


#[cfg(test)]
mod grid_callback_owner_tests {
    use super::*;

    #[test]
    fn acquisition_follows_trigger_and_effect_rng_in_completed_race_callback() {
        let _lock = world::TEST_LOCK.lock().unwrap();
        let data = std::path::PathBuf::from(std::env::var_os("WO_NATIVE_TEST_DATA").unwrap());
        let bytes = std::fs::read(data.join("tracks/chunk_2.wot")).unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let bytes = std::fs::read(data.join("common.woc")).unwrap();
        let common = wo_format::Common::parse(&bytes).unwrap();
        let w = World::new::<false>(&track);
        let h = track.header;
        let circuit = Circuit { start_line:h.start_line, behind_speed:h.behind_speed as i32,
            spread_base:h.spread_base as i32, spread_factor:h.spread_factor as i32 };
        let hulls = core::array::from_fn(|m| {
            let v = common.bank.vertices_of(&common.parts(wo_format::model::COLLISION+m)[0]);
            core::array::from_fn(|i|[v[i].x as i32,v[i].y as i32,v[i].z as i32])
        });
        let make = |armed: bool| {
            let mut r = Race::new(&w,0,0,circuit,1595,&hulls,None);
            r.armed = armed;
            let section = (0..track.sections.len()).find(|&i| {
                let base = w.base_face(i as u16);
                (w.face(base).pickup != wo_format::NO_PICKUP)
                    || (w.face(base+1).pickup != wo_format::NO_PICKUP)
            }).unwrap() as u16;
            let p = r.player;
            r.ships[p].section = section;
            r.ships[p].pos = w.center(section).map(|v|v<<6);
            r.ships[p].mode = Mode::Race;
            r.ships[p].weapon = weapons::kind::NONE;
            r.ships[p].flags = flags::VISIBLE | flags::RACING;
            if w.face(w.base_face(section)).pickup != wo_format::NO_PICKUP {
                r.ships[p].flags |= flags::LEFT_SIDE;
            }
            // The captured-half boundary exercises the actual production
            // completion path without moving the already-completed human.
            r.pending = Some(Input { fire:true, ..Input::default() });
            r.rng = Rng::new(9);
            r.particles.list[0].count = -6;
            r.particles.count = 1;
            r
        };
        let mut reference = make(false);
        reference.step_second(&w);
        let expected = weapons::random::<false>(&mut reference.rng);
        let expected_next = reference.rng.next();
        let mut r = make(true);
        r.step_second(&w);
        assert_ne!(expected, weapons::kind::NONE);
        assert_eq!(r.ships[r.player].weapon, expected);
        assert_eq!(r.weapons.count, 0, "acquisition cannot satisfy the earlier trigger");
        assert_eq!(r.particles.list[0].count, reference.particles.list[0].count,
            "effect RNG is consumed before the pickup draw");
        assert_eq!(r.rng.next(), expected_next);
        let under = weapons::pickup_under::<false>(&r.ships[r.player], &w);
        assert_ne!(under, wo_format::NO_PICKUP);
        assert!(!r.pickups.active[under as usize]);

        // Both packed base halves exist in this real track. Retail visits
        // the left record first, but its collection check examines both
        // halves: the right-side human takes that first record.
        let duplicate = (0..track.sections.len()).find(|&i| {
            let base = w.base_face(i as u16);
            w.face(base).pickup != wo_format::NO_PICKUP
                && w.face(base+1).pickup != wo_format::NO_PICKUP
        }).unwrap() as u16;
        let base = w.base_face(duplicate);
        let left = w.face(base).pickup;
        let right = w.face(base+1).pickup;
        assert!(left < right);
        let mut opposite = make(true);
        opposite.ships[opposite.player].section = duplicate;
        opposite.ships[opposite.player].pos = w.center(duplicate).map(|v|v<<6);
        opposite.ships[opposite.player].flags &= !flags::LEFT_SIDE;
        assert_eq!(weapons::pickup_under::<false>(&opposite.ships[opposite.player],&w),right);
        opposite.step_second(&w);
        assert!(!opposite.pickups.active[left as usize]);
        assert!(opposite.pickups.active[right as usize]);

        let make_split = |armed: bool| {
            let mut slot = Box::new(MaybeUninit::uninit());
            let r = Race::init_split(&mut slot,&w,0,1,0,circuit,1595,&hulls);
            r.armed = armed;
            let first = r.pickups.section(0);
            let later = (1..r.pickups.count).map(|i|r.pickups.section(i))
                .find(|&section|section != first).unwrap();
            let seats = [r.player, r.second.as_ref().unwrap().ship];
            for (seat, section) in [(seats[0],later),(seats[1],first)] {
                r.ships[seat].section = section;
                r.ships[seat].pos = w.center(section).map(|v|v<<6);
                r.ships[seat].mode = Mode::Race;
                r.ships[seat].weapon = weapons::kind::NONE;
                r.ships[seat].flags = flags::VISIBLE | flags::RACING;
                if w.face(w.base_face(section)).pickup != wo_format::NO_PICKUP {
                    r.ships[seat].flags |= flags::LEFT_SIDE;
                }
            }
            r.pending = Some(Input::default());
            r.rng = Rng::new(9);
            r.particles.list[0].count = -6;
            r.particles.count = 1;
            unsafe { slot.assume_init() }
        };
        let mut reference = make_split(false);
        reference.step_second_split(&w);
        let first_weapon = weapons::random::<true>(&mut reference.rng);
        let later_weapon = weapons::random::<true>(&mut reference.rng);
        assert_ne!(first_weapon,later_weapon,"fixture draws must distinguish ordering");
        let expected_next = reference.rng.next();
        let mut split = make_split(true);
        split.step_second_split(&w);
        let second = split.second.as_ref().unwrap().ship;
        assert_eq!(split.ships[second].weapon,first_weapon,"earlier grid owns first draw");
        assert_eq!(split.ships[split.player].weapon,later_weapon,"ordinal zero does not skip grid ordering");
        assert_eq!(split.rng.next(),expected_next);

        // Actual packed files bind the native traversal representation.
        // Repeated branch records retain independent cooldown and phase.
        for chunk in (1..=14).chain(201..=214) {
            let bytes = std::fs::read(data.join(format!("tracks/chunk_{chunk}.wot"))).unwrap();
            let track = wo_format::Track::parse(&bytes).unwrap();
            let w = World::new::<false>(&track);
            let grids = Pickups::for_world(&w);
            assert!(grids.count <= weapons::MAX_PICKUPS);
            if chunk == 1 || chunk == 201 {
                assert_eq!((0..grids.count).map(|i|grids.face_id(i)).collect::<Vec<_>>(),
                    [0,1,2,3,8,9,10,11,12,4,5,6,7]);
            }
            if chunk == 13 || chunk == 213 {
                assert_eq!(grids.count, 48);
                assert_eq!((0..grids.count).filter(|&i|grids.face_id(i)==33).count(),2);
            }
        }
    }
}
