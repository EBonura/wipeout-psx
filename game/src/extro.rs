//! The original ending's integer spline callbacks (SPLINE.C).
//! Stage/camera/remote-ship dispatch is integrated separately; these are
//! native world-unit states, before the renderer's Q6 conversion.

use crate::fx::V3;
use crate::psx;

pub struct Spline {
    point: usize,
    subdivision: u8,
    finished: bool,
}

impl Spline {
    pub const fn new() -> Self { Self { point: 0, subdivision: 0, finished: false } }

    /// Ship stops two primitives before the end; camera stops one before.
    /// Each group has eight callback updates, not a Bezier evaluation.
    pub fn next(&mut self, positions: &[V3], tail: usize) -> Option<(V3, V3)> {
        if self.finished { return None; }
        if positions.len() < tail + 1 { self.finished = true; return None; }
        if self.subdivision == 8 {
            self.point += 1;
            self.subdivision = 0;
            if self.point >= positions.len() - tail { self.finished = true; return None; }
        }
        self.subdivision += 1;
        let a = *positions.get(self.point)?;
        let b = *positions.get(self.point + 1)?;
        let target = core::array::from_fn(|i| {
            // C's signed /8 truncates toward zero, then multiplies by eight.
            a[i].wrapping_add((b[i].wrapping_sub(a[i]) / 8).wrapping_mul(8))
        });
        Some((target, b))
    }
}

pub struct Pose {
    pub pos: V3,
    pub vel: V3,
    /// Original coarse 4096-unit angles, not the game's Q20 angles.
    pub angle: V3,
    pub angular_velocity: V3,
}

impl Pose {
    pub fn ship(&mut self, target: V3, next: V3) {
        for i in 0..3 {
            self.vel[i] = self.vel[i].wrapping_add(target[i].wrapping_sub(self.pos[i]));
            self.vel[i] = self.vel[i].wrapping_sub(self.vel[i] >> 3);
            // Ship spline is >>7; ordinary ship integration is >>6.
            self.pos[i] = self.pos[i].wrapping_add(self.vel[i] >> 7);
        }
        self.aim(next, -1);
    }

    pub fn camera(&mut self, target: V3, own_ship: V3) {
        for i in 0..3 {
            self.vel[i] = self.vel[i].wrapping_add(target[i].wrapping_sub(self.pos[i]) >> 7);
            self.vel[i] = self.vel[i].wrapping_sub(self.vel[i] >> 3);
            // Native camera velocity is in world units, unlike ship velocity.
            self.pos[i] = self.pos[i].wrapping_add(self.vel[i]);
        }
        self.aim(own_ship, 1);
    }

    fn aim(&mut self, target: V3, sign: i32) {
        let d: V3 = core::array::from_fn(|i| target[i].wrapping_sub(self.pos[i]));
        let flat = psx::sqrt0(d[0].wrapping_mul(d[0]).wrapping_add(d[2].wrapping_mul(d[2])));
        let yaw = sign * psx::ratan2(d[0], d[2]);
        let pitch = sign * psx::ratan2(d[1], flat);
        // vhdg/vpitch are original short fields; narrow before damping.
        let mut v = yaw.wrapping_sub(self.angle[1]) as i16 as i32;
        if v > 2048 { v -= 4096; } else if v < -2048 { v += 4096; }
        v = v.wrapping_sub(v >> 3) as i16 as i32;
        self.angular_velocity[1] = v;
        let p = pitch.wrapping_sub(self.angle[0]) as i16 as i32;
        let p = p.wrapping_sub(p >> 3) as i16 as i32;
        self.angular_velocity[0] = p;
        self.angle[1] = (psx::ang(self.angle[1].wrapping_add(v >> 4) << 8)) >> 8;
        self.angle[0] = (psx::ang(self.angle[0].wrapping_add(p >> 4) << 8)) >> 8;
    }
}

use crate::{race::Race, ship, world::World};
#[path = "../../data/extro_splines.rs"]
mod paths;

/// SPLINE.C's physical-index search, distinct from local SectionSearch.
fn nearest_all(w: &World, pos: V3) -> Option<u16> {
    let mut closest = 32767;
    let mut found = None;
    for (i, section) in w.track.sections.iter().enumerate() {
        let d: V3 = core::array::from_fn(|k| pos[k].wrapping_sub(section.center[k]));
        if d.iter().all(|v| v.wrapping_abs() < 32767) {
            let square = d.iter().fold(0i32, |sum, v| sum.wrapping_add(v.wrapping_mul(*v)));
            let distance = psx::sqrt0(square);
            if distance < closest { closest = distance; found = Some(i as u16); }
        }
    }
    found
}

#[derive(Copy, Clone)]
enum CameraCallback { Dispatch, Spline, Follow, Stationary }

enum Stage {
    Spline { path: usize, remotes: u16 },
    Watch { own: u16, remotes: u16, section: Option<u16>, offset: V3, seconds: i32, drift: bool },
    Done,
}

/// Original physical track13/14 dispatch. A season plays its current last
/// circuit's ending, not a new sequence that loads both circuits.
fn stage(track: u8, number: u8) -> Stage {
    match (track, number) {
        (14, 0) => Stage::Spline { path: 0, remotes: 50 },
        (14, 1) => Stage::Watch { own: 50, remotes: 1, section: None, offset: [4350,9850,4400], seconds: 13, drift: false },
        (14, 2..=4) => Stage::Spline { path: number as usize - 1, remotes: 0 },
        (14, _) => Stage::Done,
        (13, 0) => Stage::Spline { path: 4, remotes: 100 },
        (13, 1) => Stage::Watch { own: 75, remotes: 91, section: Some(87), offset: [2000,2750,0], seconds: 3, drift: false },
        (13, 2) => Stage::Watch { own: 120, remotes: 91, section: Some(132), offset: [2250,1500,-1500], seconds: 6, drift: false },
        (13, 3) => Stage::Watch { own: 193, remotes: 51, section: None, offset: [350,11100,-2850], seconds: 6, drift: false },
        (13, 4..=5) => Stage::Spline { path: number as usize + 1, remotes: 100 },
        (13, 6) => Stage::Watch { own: 335, remotes: 91, section: None, offset: [1100,7850,4400], seconds: 7, drift: true },
        (13, _) => Stage::Done,
        _ => unreachable!("Rapier ending has only original tracks13/14"),
    }
}

pub struct Ending {
    track: u8,
    next_stage: u8,
    camera_callback: CameraCallback,
    owner_spline: bool,
    ship_cursor: Spline,
    camera_cursor: Spline,
    path: usize,
    camera: Pose,
    camera_section: u16,
    offset: V3,
    timeout: i32,
    entered: bool,
    finished: bool,
    text: bool,
    text_y: i16,
    draw_y: i16,
}

impl Ending {
    pub fn new(track: u8, race: &mut Race) -> Self {
        assert!(matches!(track, 13 | 14));
        // PAL Racectrl8003cce4..cd0c, source gameComplete START_EXTRO.
        for ship in &mut race.ships {
            ship.remote_thrust_max = 3160;
            ship.remote_thrust_mag = 32;
            ship.speed = 3160;
        }
        Self { track, next_stage: 0, camera_callback: CameraCallback::Dispatch, owner_spline: false,
            ship_cursor: Spline::new(), camera_cursor: Spline::new(), path: 0,
            camera: Pose { pos: [0;3], vel: [0;3], angle: [0;3], angular_velocity: [0;3] },
            camera_section: 0, offset: [0;3], timeout: 0, entered: false, finished: false, text: false, text_y: 300, draw_y: 300 }
    }

    /// One original logical update: all-unit prepass, ordered ship callbacks,
    /// droid, camera callback, then weapons/contacts/effects. No race policy
    /// callback is substituted for the distinct spectator callback.
    pub fn step(&mut self, w: &World, race: &mut Race) -> bool {
        if self.finished { return true; }
        if !self.entered {
            // START_EXTRO changes CameraUpdate after the last race's pages;
            // ship callback pointers are changed by the first camera dispatch.
            race.ending_first_drivers(w);
            self.entered = true;
        } else {
            for ship in &mut race.ships { ship.begin_step(w); }
            for i in 0..ship::SHIPS {
                if i == race.player && self.owner_spline {
                    if let Some((target, next)) = self.ship_cursor.next(paths::SHIP[self.path], 2) {
                        let ship = &mut race.ships[i];
                        let mut pose = Pose { pos: ship.world_pos(), vel: ship.vel,
                            angle: ship.angle.map(|v| v >> 8),
                            angular_velocity: [ship.ang_vel[0] >> 4, ship.ang_vel[1] >> 4, ship.ang_vel[2] >> 8] };
                        pose.ship(target, next);
                        ship.pos = pose.pos.map(|v| v.wrapping_shl(6));
                        ship.vel = pose.vel;
                        ship.angle = pose.angle.map(|v| v << 8);
                        ship.ang_vel[0] = pose.angular_velocity[0] << 4;
                        ship.ang_vel[1] = pose.angular_velocity[1] << 4;
                        ship.section = nearest_all(w, pose.pos).expect("original ending ship nearest section");
                    } else {
                        // Ship callback changes CameraUpdate, which is called
                        // after all ships in this same native update.
                        self.camera_callback = CameraCallback::Dispatch;
                    }
                } else { race.ships[i].extro_remote(w, &mut race.rng); }
            }
        }
        race.ending_droid(w);
        let mut jump = false;
        match self.camera_callback {
            CameraCallback::Dispatch => { jump = true; self.dispatch(w, race); }
            CameraCallback::Spline => {
                if let Some((target, _)) = self.camera_cursor.next(paths::CAMERA[self.path], 1) {
                    self.camera.camera(target, race.player().world_pos());
                    self.camera_section = w.nearest_section(self.camera.pos, self.camera_section, false).0;
                } else {
                    // Already inside the camera callback: new dispatch waits
                    // for the next update, unlike ship-spline completion.
                    self.camera_callback = CameraCallback::Dispatch;
                }
            }
            CameraCallback::Follow | CameraCallback::Stationary => {
                self.timeout -= 1;
                let from = if matches!(self.camera_callback, CameraCallback::Follow) {
                    self.camera_section = race.player().section;
                    race.player().world_pos()
                } else { w.center(self.camera_section) };
                self.camera.pos = core::array::from_fn(|i| from[i].wrapping_sub(self.offset[i]));
                self.look_at(race.player().world_pos());
                if self.timeout <= 0 { self.camera_callback = CameraCallback::Dispatch; }
            }
        }
        if !self.finished {
            race.ending_camera(&self.camera, self.camera_section, jump);
            race.ending_after_camera(w);
            // Original drawing updates once per logical frame. The port
            // renders interpolated frames too, which must not double scroll.
            self.draw_y = self.text_y;
            if self.text && self.text_y > -350 { self.text_y -= 3; }
        }
        self.finished
    }

    fn look_at(&mut self, own: V3) {
        let d: V3 = core::array::from_fn(|i| own[i].wrapping_sub(self.camera.pos[i]));
        let flat = psx::sqrt0(d[0].wrapping_mul(d[0]).wrapping_add(d[2].wrapping_mul(d[2])));
        self.camera.angle = [psx::ratan2(d[1],flat),psx::ratan2(d[0],d[2]),0];
    }

    fn place(ship: &mut ship::Ship, w: &World, section: u16, align: bool) {
        ship.section = section;
        ship.pos = w.center(section).map(|v| v.wrapping_shl(6));
        if align {
            let d: V3 = core::array::from_fn(|i| w.center(w.next(section))[i].wrapping_sub(w.center(section)[i]));
            ship.angle[1] = -psx::ratan2(d[0],d[2]) << 8;
        }
    }

    fn dispatch(&mut self, w: &World, race: &mut Race) {
        let number = self.next_stage;
        self.next_stage += 1;
        match stage(self.track, number) {
            Stage::Spline { path, remotes } => {
                if number != 0 { self.text = false; }
                for (i, ship) in race.ships.iter_mut().enumerate() {
                    Self::place(ship,w,remotes+i as u16,false);
                }
                self.path = path;
                let ship = &mut race.ships[race.player];
                let start = paths::SHIP[path][0];
                ship.section = nearest_all(w,start).expect("original ending ship start section");
                ship.pos = start.map(|v| v.wrapping_shl(6));
                ship.angle[2] = 0;
                ship.ang_vel[2] = 0;
                // Original keeps ship velocity when changing spline paths.
                self.camera.pos = paths::CAMERA[path][0];
                self.camera.vel = [0;3];
                self.camera_section = nearest_all(w,self.camera.pos).expect("original ending camera start section");
                self.look_at(start);
                self.ship_cursor = Spline::new();
                self.camera_cursor = Spline::new();
                self.owner_spline = true;
                self.camera_callback = CameraCallback::Spline;
            }
            Stage::Watch { own, remotes, section, offset, seconds, drift } => {
                for (i, ship) in race.ships.iter_mut().enumerate() {
                    Self::place(ship,w,remotes+i as u16,true);
                }
                let ship = &mut race.ships[race.player];
                Self::place(ship,w,own,drift);
                if drift {
                    let d: V3 = core::array::from_fn(|i| w.center(w.next(own))[i].wrapping_sub(w.center(own)[i]));
                    ship.vel = d.map(|v| v >> 2);
                }
                self.camera_section = section.unwrap_or(own);
                self.offset = offset;
                // FR30 steps a second: 25 on PAL, 30 on the US disc. The shot
                // lengths are the executables' own: SCUS_943.01 8005e110 (13 s,
                // 390), 8005eb94 (3 s, 90), 8005ed00 and 8005eefc (6 s, 180),
                // 8005f63c (7 s, 210) against SCES_000.10 325, 75, 150, 175.
                self.timeout = seconds * crate::rate::literal(30,25);
                self.owner_spline = false;
                self.camera_callback = if section.is_some() { CameraCallback::Stationary } else { CameraCallback::Follow };
                if number == 1 { self.text = true; self.text_y = 300; }
            }
            Stage::Done => { self.finished = true; }
        }
        race.ships[race.player].flags &= !ship::flags::VIEW_INTERNAL;
    }

    pub fn draw(&self, frame: &mut crate::render::Frame, hud: &crate::hud::Hud) {
        if !self.text { return; }
        let lines: &[&[u8]] = if self.track == 14 { &FIRE } else { &ICE };
        for (i, line) in lines.iter().enumerate() {
            let y = self.draw_y + i as i16 * 12;
            if y <= -10 || y >= 270 { continue; }
            let fire_red = self.track == 14 && matches!(i,0|4|12|17|23);
            let size = if self.track == 14 && i == 12 { crate::hud::Size::S16 } else { crate::hud::Size::S8 };
            hud.ink_centered(frame,y+5,line,size,if fire_red { crate::hud::Ink::Red } else { crate::hud::Ink::White });
        }
    }
}

const FIRE: [&[u8];26] = [b"AWESOME",b" ",b"YOU HAVE BEATEN",b" ",b"WIPEOUT",b" ",b"YOU ARE A TRULY",b" ",b"AMAZING PILOT",b" ",b" ",b" ",b"CONGRATULATIONS",b" ",b" ",b" ",b" ",b"A BIG THANKS",b" ",b"FROM ALL OF US ON THE TEAM",b" ",b"LOOK OUT FOR",b" ",b"WIPEOUT II",b" ",b"COMING SOON"];
const ICE: [&[u8];23] = [b"CONGRATULATIONS",b" ",b"RAPIER CLASS",b" ",b"COMPETENCE ACHIEVED",b" ",b"YOU NOW HAVE ACCESS TO THE",b" ",b"FULL VENOM AND RAPIER",b" ",b"CHAMPIONSHIPS WITH THE ",b" ",b"NEWLY CONSTRUCTED CIRCUIT",b" ",b"FIRESTAR",b" ",b"WE RECOMMEND YOU",b" ",b"SAVE",b" ",b"YOUR CURRENT GAME",b" ",b"GOOD LUCK"];

#[cfg(test)]
mod tests {
    use super::*;

    fn with_race(track_number: u8, test: impl FnOnce(&World, &mut Race)) {
        let _world = crate::world::TEST_LOCK.lock().unwrap();
        let source = std::path::Path::new(file!());
        let data = if source.is_absolute() { source.parent().unwrap().parent().unwrap().parent().unwrap().join("data") }
            else { std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../data") };
        let common_bytes = std::fs::read(data.join("common.woc")).unwrap();
        let common = wo_format::Common::parse(&common_bytes).unwrap();
        let bytes = std::fs::read(data.join(format!("tracks/chunk_{track_number}.wot"))).unwrap();
        let track = wo_format::Track::parse(&bytes).unwrap();
        let w = World::new::<false>(&track);
        let h = track.header;
        let circuit = ship::Circuit { start_line: h.start_line, behind_speed: h.behind_speed as i32, spread_base: h.spread_base as i32, spread_factor: h.spread_factor as i32 };
        let hulls = core::array::from_fn(|m| { let v = common.bank.vertices_of(&common.parts(wo_format::model::COLLISION+m)[0]);core::array::from_fn(|i|[v[i].x as i32,v[i].y as i32,v[i].z as i32]) });
        let mut r = Race::new(&w,0,1,circuit,1595,&hulls,None);
        for (i, s) in r.ships.iter_mut().enumerate() {
            s.mode = ship::Mode::Race;
            s.flags &= !ship::flags::RACING;
            s.lap = 4; s.max_lap = 3;
            s.position_rank = i as u8 + 1;
            s.vel = [128,64,-256];
        }
        r.finished = true;
        test(&w,&mut r);
    }

    #[test]
    fn native_signed_eighths_and_callback_terminal_limits() {
        let points = [[0,0,0],[-9,0,9],[-18,0,18]];
        let mut ship = Spline::new();
        for _ in 0..8 { assert_eq!(ship.next(&points,2),Some(([-8,0,8],[-9,0,9]))); }
        assert!(ship.next(&points,2).is_none());
        assert!(ship.next(&points,2).is_none());
        let mut camera = Spline::new();
        for _ in 0..8 { assert!(camera.next(&points,1).is_some()); }
        for _ in 0..8 { assert_eq!(camera.next(&points,1),Some(([-17,0,17],[-18,0,18]))); }
        assert!(camera.next(&points,1).is_none());
    }

    #[test]
    fn native_ship_camera_damping_units_and_opposite_yaw() {
        let mut ship = Pose { pos:[0;3],vel:[0;3],angle:[0;3],angular_velocity:[0;3] };
        ship.ship([128,0,0],[0,0,-1000]);
        assert_eq!((ship.vel[0],ship.pos[0]),(112,0));
        let mut camera = Pose { pos:[0;3],vel:[0;3],angle:[0;3],angular_velocity:[0;3] };
        camera.camera([128,0,0],[0,0,-1000]);
        assert_eq!((camera.vel[0],camera.pos[0]),(1,1));
        let mut ship = Pose { pos:[0;3],vel:[0;3],angle:[0;3],angular_velocity:[0;3] };
        ship.ship([0;3],[0,0,-1000]);
        assert_eq!(ship.angle[1],-112);
        let mut camera = Pose { pos:[0;3],vel:[0;3],angle:[0;3],angular_velocity:[0;3] };
        camera.camera([0;3],[0,0,-1000]);
        assert_eq!(camera.angle[1],112);
    }

    #[test]
    fn original_resources_first_dispatch_and_whole_fleet_prepass() {
        assert_eq!(paths::CAMERA.map(|v|v.len()),[49,90,40,50,80,71,58]);
        assert_eq!(paths::SHIP.map(|v|v.len()),[50,90,40,50,80,71,58]);
        with_race(14,|w,r| {
            let mut ending = Ending::new(14,r);
            assert!(r.ships.iter().all(|s|s.speed==3160 && s.remote_thrust_max==3160 && s.remote_thrust_mag==32));
            for s in &mut r.ships {s.angle=[0,256,0];s.fwd=[0;3];}
            assert!(!ending.step(w,r));
            assert!(r.ships.iter().all(|s|s.fwd!=[0;3]));
            assert_eq!(r.player().world_pos(),paths::SHIP[0][0]);
            assert_eq!(r.view(4096).pos,paths::CAMERA[0][0]);
            assert_eq!(ending.next_stage,1);
            assert!(ending.owner_spline);
            // Native dispatch resets camera velocity, not ship velocity.
            assert_eq!(ending.camera.vel,[0;3]);
            assert_ne!(r.player().vel,[0;3]);
        });
    }

    #[test]
    fn both_actual_production_endings_reach_native_final_stage() {
        for track in [13,14] {
            with_race(track,|w,r| {
                let mut ending = Ending::new(track,r);
                let mut steps=0;
                while !ending.step(w,r) {steps+=1;assert!(steps<3000,"original ending must terminate");}
                assert_eq!(ending.next_stage,if track==13 {8}else{6});
                assert!(ending.finished);
                assert!(ending.step(w,r));
                assert_eq!(ending.next_stage,if track==13 {8}else{6});
            });
        }
    }

    #[test]
    fn timed_camera_updates_finish_current_frame_before_next_dispatch() {
        with_race(13,|w,r| {
            let mut ending = Ending::new(13,r);
            ending.entered=true;ending.next_stage=1;
            ending.dispatch(w,r);
            assert_eq!(ending.timeout,crate::rate::literal(90,75));
            assert!(matches!(ending.camera_callback,CameraCallback::Stationary));
            ending.timeout=1;
            assert!(!ending.step(w,r));
            assert!(matches!(ending.camera_callback,CameraCallback::Dispatch));
            assert_eq!(ending.next_stage,2);
            assert_eq!(ending.camera.pos,core::array::from_fn(|i|w.center(87)[i]-[2000,2750,0][i]));
            assert!(!ending.step(w,r));
            assert_eq!(ending.next_stage,3);
            assert_eq!(ending.timeout,crate::rate::literal(180,150));
        });
    }
}
