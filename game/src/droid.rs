//! The rescue droid, as the original's `DROID.C` flies it: it lifts off
//! the grid with its siren at the start, circles 3000 units above the
//! first jump, and when the player's ship leaves the track it comes over,
//! drops to 350 units above the ship, latches, and holds it while the
//! ship's own rescue step ([`crate::ship::Ship`]) tows it back.
//!
//! Positions are world units, angles the original's 4096 to the turn.

use wo_format::section_flags;

use crate::fx::{self, V3};
use crate::psx;
use crate::ship::{flags, Ship};
use crate::world::World;

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Phase {
    /// The race start's lift-off.
    Start,
    /// Waiting above a jump.
    Circle,
    /// Fetching or holding the player's ship.
    Rescue,
}

/// What the droid wants heard this step (the race voices it).
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Sound {
    None,
    /// The tractor beam keys on (a loop, not placed).
    Tractor,
    /// Every droid loop keys off.
    Off,
}

#[derive(Copy, Clone)]
pub struct Droid {
    pub pos: V3,
    vel: V3,
    acc: V3,
    pub hdg: i32,
    vhdg: i32,
    count: i32,
    pub phase: Phase,
    section: u16,
    /// Last step's position and heading, for drawing between steps.
    pub prev_pos: V3,
    pub prev_hdg: i32,
}

impl Droid {
    /// `InitRescueDroid`: 200 units over the player's ship, its station the
    /// first jump after section 0.
    pub fn new(w: &World, player: &Ship) -> Self {
        let mut s = 0;
        for _ in 0..w.track.sections.len() {
            s = w.next(s);
            if w.section(s).flags & section_flags::JUMP != 0 {
                break;
            }
        }
        let p = player.world_pos();
        let pos = [p[0], p[1] - 200, p[2]];
        Self { pos, vel: [0; 3], acc: [0; 3], hdg: 0, vhdg: 0, count: 800, phase: Phase::Start, section: s, prev_pos: pos, prev_hdg: 0 }
    }

    /// One step, after the ships. `camera_section` receives the section
    /// the droid camera watches from when a rescue begins.
    pub fn step(&mut self, w: &World, ship: &mut Ship, camera_section: &mut u16) -> Sound {
        self.step_in(w, ship, camera_section)
    }

    /// [`Droid::step`] for a split screen: its own copy, built for size.
    #[inline(never)]
    #[optimize(size)]
    pub fn step_split(&mut self, w: &World, ship: &mut Ship, camera_section: &mut u16) -> Sound {
        self.step_in(w, ship, camera_section)
    }

    #[inline(always)]
    fn step_in(&mut self, w: &World, ship: &mut Ship, camera_section: &mut u16) -> Sound {
        self.prev_pos = self.pos;
        self.prev_hdg = self.hdg;
        let mut sound = Sound::None;
        match self.phase {
            Phase::Start => {
                // No siren: DROID.C plays one here, but the PAL disc's
                // UpdateDroidStart has no sound call.
                self.count -= 1;
                // Forward along its heading (its pitch stays 0).
                let ahead = |shift: u32, hdg: i32| [(-psx::rsin(hdg) * 4096) >> shift, 0, (psx::rcos(hdg) * 4096) >> shift];
                if self.count < 400 {
                    self.acc = ahead(14, self.hdg);
                    self.vhdg = 0;
                } else if self.count < 710 {
                    self.acc = ahead(15, self.hdg);
                    self.acc[1] = -140;
                    self.vhdg = -8;
                } else if self.count == 770 {
                    self.acc[1] -= 90;
                    self.vhdg = 8;
                }
                self.integrate();
                if self.count == 0 {
                    sound = Sound::Off;
                    self.count = 800;
                    self.phase = Phase::Circle;
                    let c = w.center(self.section);
                    self.pos = [c[0], -3000, c[2]];
                }
            }
            Phase::Circle => {
                let c = w.center(self.section);
                let n = w.center(w.next(self.section));
                let target = [(c[0] + n[0]) >> 1, c[1] - 3000, (c[2] + n[2]) >> 1];
                let t = fx::sub(target, self.pos);
                let want = -ratan2(t[0], t[2]);
                // The shorter way round.
                let quickest = want - self.hdg;
                let turn = if self.hdg < 0 { want - (self.hdg + 4096) } else { want - (self.hdg - 4096) };
                self.vhdg = if turn.abs() < quickest.abs() { turn >> 6 } else { quickest >> 6 };
                self.acc = [(-psx::rsin(self.hdg) * 4096) >> 15, t[1] >> 6, (psx::rcos(self.hdg) * 4096) >> 15];
                if ship.flags & flags::IN_RESCUE != 0 {
                    self.phase = Phase::Rescue;
                    self.count = 800;
                    sound = Sound::Tractor;
                    ship.flags |= flags::REMOTE_VIEW;
                    *camera_section = if w.section(ship.section).flags & section_flags::JUMP != 0 { w.next(ship.section) } else { ship.section };
                }
                self.integrate();
            }
            Phase::Rescue => {
                if self.count == 800 {
                    if self.section != ship.section && self.section != w.prev(ship.section) {
                        self.section = ship.section;
                        let c = w.center(self.section);
                        let n = w.center(w.next(self.section));
                        self.pos = [(c[0] + n[0]) >> 1, c[1] - 3000, (c[2] + n[2]) >> 1];
                    }
                    ship.flags &= !flags::IN_TOW;
                    self.vel = [0; 3];
                    self.acc = [0; 3];
                    self.count = 799;
                }
                let p = ship.world_pos();
                let target = [p[0], p[1] - 350, p[2]];
                self.vhdg = 0;
                self.hdg = ship.angle[1] >> 8;
                let d = fx::sub(target, self.pos);
                // Fetch at sixteen times the gap, never slower than 129.
                self.vel = d.map(|c| {
                    let v = c << 4;
                    if v > 0 && v < 129 {
                        129
                    } else if v < 0 && v > -129 {
                        -129
                    } else {
                        v
                    }
                });
                if ship.flags & flags::IN_TOW != 0 {
                    self.acc = [0; 3];
                    self.vel = [0; 3];
                    self.pos = target;
                }
                if psx::magnitude(d) < 1 && ship.flags & flags::IN_TOW == 0 {
                    ship.flags |= flags::IN_TOW;
                    self.acc = [0; 3];
                    self.vel = [0; 3];
                    self.pos = target;
                }
                if ship.flags & flags::IN_RESCUE == 0 {
                    sound = Sound::Off;
                    self.phase = Phase::Circle;
                    self.count = 800;
                    ship.flags &= !flags::REMOTE_VIEW;
                    for _ in 0..w.track.sections.len() {
                        if w.section(self.section).flags & section_flags::JUMP != 0 {
                            break;
                        }
                        self.section = w.prev(self.section);
                    }
                }
                self.integrate();
            }
        }
        sound
    }

    /// `SetDroidVectors`.
    fn integrate(&mut self) {
        self.vel = fx::add(self.vel, self.acc);
        self.vel = self.vel.map(|c| c - (c >> 3));
        self.pos = fx::add(self.pos, self.vel.map(|c| c >> 6));
        self.hdg = psx::ang(self.hdg + self.vhdg << 8) >> 8;
    }
}

/// `ratan2` in the original's 4096-to-the-turn units.
fn ratan2(y: i32, x: i32) -> i32 {
    psx::ratan2(y, x)
}
