//! Weapon trails and explosions, as the original draws them: billboards
//! from `EFFECTS.CMP`, each adding a quarter of its texture to the screen.
//!
//! Behaviour follows the original's effects code (WIPESRC `EFFECTS.C`, the
//! PC port of the PlayStation module, whose PlayStation source is not in
//! the archive): three trail particles a step per projectile, thirty per
//! explosion with staggered starts and random lives, sizes by depth.

use crate::fx::{Rng, V3};

/// `EFFECTS.CMP` textures, in the disc's order.
pub mod kind {
    pub const FIRE: u8 = 0;
    pub const FIRE_WHITE: u8 = 1;
    pub const SMOKE: u8 = 2;
    pub const EBOLT: u8 = 3;
    pub const GREENY: u8 = 5;
}

/// The original's effect budget.
pub const MAX: usize = 140;

/// Explosion particles; trail particles are half the size (a shift of 7
/// rather than 8 in the original's `(160 << shift) / depth`).
const EXPLOSION_SHIFT: u8 = 8;
const TRAIL_SHIFT: u8 = 7;
const EXPLOSION_COUNT: usize = 30;

#[derive(Copy, Clone, Default)]
pub struct Particle {
    /// World units, and world units per step.
    pub pos: V3,
    pub vel: V3,
    /// Steps left when positive (drawn); below -6 an explosion particle
    /// waits to start, at -6 it draws its life.
    pub count: i8,
    /// The texture whose UVs it shows, and the one whose colours it uses.
    pub shape: u8,
    pub colors: u8,
    /// Size shift: drawn `(160 << shift) / (depth / 4)` pixels across.
    pub shift: u8,
}

pub struct Particles {
    pub list: [Particle; MAX],
    pub count: usize,
}

impl Particles {
    pub const fn new() -> Self {
        Self {
            list: [Particle { pos: [0; 3], vel: [0; 3], count: 0, shape: 0, colors: 0, shift: 0 }; MAX],
            count: 0,
        }
    }

    /// The original's `(signed char)randy()`.
    fn byte(rng: &mut Rng) -> i32 {
        rng.next() as u8 as i8 as i32
    }

    fn add(&mut self, p: Particle) {
        if let Some(slot) = self.list.iter_mut().find(|slot| slot.count == 0) {
            *slot = p;
            self.count += 1;
        }
    }

    /// A projectile's trail for one step (`vel` its step): a drifting puff
    /// where it is, a short glow half a step back, and a drifting puff a
    /// quarter step back. `kind` is SMOKE (rockets, missiles) or EBOLT.
    pub fn trail(&mut self, pos: V3, vel: V3, kind: u8) {
        self.trail_with_rng(pos, vel, kind, &mut Rng::global());
    }

    pub fn trail_with_rng(&mut self, pos: V3, vel: V3, kind: u8, rng: &mut Rng) {
        if self.count == MAX { return; }
        let drift = |rng: &mut Rng| [Self::byte(rng) >> 4, Self::byte(rng) >> 4, Self::byte(rng) >> 4];
        let life = |rng: &mut Rng| (20 + rng.next() % 10) as i8;
        let v = drift(rng);
        let count = life(rng);
        self.add(Particle { pos, vel: v, count, shape: kind, colors: kind, shift: TRAIL_SHIFT });
        if self.count == MAX { return; }
        // The glow behind takes the fire's colours (the bolt's for a bolt).
        let glow = if matches!(kind, kind::EBOLT | kind::GREENY) { kind } else { kind::FIRE };
        let back = |d: i32| [pos[0] - (vel[0] >> d), pos[1] - (vel[1] >> d), pos[2] - (vel[2] >> d)];
        self.add(Particle { pos: back(1), vel: [0; 3], count: 5, shape: kind, colors: glow, shift: TRAIL_SHIFT });
        if self.count == MAX { return; }
        let v = drift(rng);
        let count = life(rng);
        self.add(Particle { pos: back(2), vel: v, count, shape: kind, colors: kind, shift: TRAIL_SHIFT });
    }

    /// An explosion: thirty particles of the bolt's round shape in `colors`
    /// (FIRE on the track, FIRE_WHITE on a ship, GREENY or EBOLT for the
    /// bolt), scattering at up to 32 units a step plus `carry`.
    pub fn explode(&mut self, pos: V3, colors: u8, carry: V3) {
        self.explode_with_rng(pos, colors, carry, &mut Rng::global());
    }

    pub fn explode_with_rng(&mut self, pos: V3, colors: u8, carry: V3, rng: &mut Rng) {
        self.explosion_particles(pos, colors, carry, EXPLOSION_COUNT, rng);
    }

    /// Native AddEffects returns before clearing the weapon sentinel after
    /// thirty free-slot allocations. A shorter exhausted scan clears it.
    pub fn explosion_batch(&mut self, pos: V3, colors: u8, carry: V3) -> bool {
        self.explosion_batch_with_rng(pos, colors, carry, &mut Rng::global())
    }

    pub fn explosion_batch_with_rng(&mut self, pos: V3, colors: u8, carry: V3, rng: &mut Rng) -> bool {
        let allocations = (MAX - self.count).min(EXPLOSION_COUNT);
        self.explosion_particles(pos, colors, carry, allocations, rng);
        allocations == EXPLOSION_COUNT
    }

    fn explosion_particles(&mut self, pos: V3, colors: u8, carry: V3, allocations: usize, rng: &mut Rng) {
        for _ in 0..allocations {
            let vel = [(Self::byte(rng) >> 2) + carry[0], (Self::byte(rng) >> 2) + carry[1], (Self::byte(rng) >> 2) + carry[2]];
            // PSX plain char is unsigned here: mask255/SRL4, then negate.
            let count = -(((rng.next() as u8 as i32) >> 4) + 8);
            if count == 0 {
                continue;
            }
            self.add(Particle { pos, vel, count: count as i8, shape: kind::EBOLT, colors, shift: EXPLOSION_SHIFT });
        }
    }

    pub fn step<const SPLIT: bool>(&mut self) {
        self.step_with_rng::<SPLIT>(&mut Rng::global());
    }

    pub fn step_with_rng<const SPLIT: bool>(&mut self, rng: &mut Rng) {
        // Native UpdateEffects visits all fixed slots in ascending order.
        // An expired slot remains a hole; later slots retain their identities.
        // `count` slots are in use: past the last of them there is nothing.
        let mut left = self.count;
        for i in 0..MAX {
            if left == 0 { break; }
            if self.list[i].count == 0 { continue; }
            left -= 1;
            let mut p = self.list[i];
            if p.count > 0 {
                p.pos = [p.pos[0] + p.vel[0], p.pos[1] + p.vel[1], p.pos[2] + p.vel[2]];
                p.count -= 1;
            } else if p.count < -6 {
                p.count += 1;
            } else if p.count == -6 {
                // Native mask255/SRL3 produces0..31, not a signed byte.
                p.count = ((rng.next() as u8) >> 3) as i8;
            }
            if p.count == 0 {
                self.count -= 1;
            }
            self.list[i] = p;
        }
    }
}

#[cfg(test)]
mod native_explosion_tests {
    use super::*;

    #[test]
    fn native_unsigned_byte_delay_is_minus_eight_through_minus_twenty_three() {
        let mut particles = Particles::new();
        particles.explode_with_rng([0; 3], kind::FIRE, [0; 3], &mut Rng::new(1));
        assert_eq!(particles.count, 30);
        assert!(particles.list[..particles.count].iter().all(|p| (-23..=-8).contains(&p.count)));
    }

    #[test]
    fn restart_minus_six_uses_unsigned_zero_through_thirty_one() {
        let mut particles = Particles::new();
        let mut rng = Rng::new(1);
        for _ in 0..256 {
            particles.count = 1;
            particles.list[0] = Particle { count: -6, ..Default::default() };
            particles.step_with_rng::<false>(&mut rng);
            if particles.count != 0 {
                assert!((1..=31).contains(&particles.list[0].count));
            }
        }
    }

    #[test]
    fn nonzero_inert_slots_remain_reserved_without_becoming_drawable() {
        let mut particles = Particles::new();
        let mut rng = Rng::new(1);
        for count in -5..=-1 { particles.add(Particle { count, ..Default::default() }); }
        for _ in 0..10 { particles.step_with_rng::<false>(&mut rng); }
        assert_eq!(particles.count, 5);
        assert!(particles.list[..particles.count].iter().all(|p| (-5..=-1).contains(&p.count)));
    }

    #[test]
    fn thirty_free_allocations_return_early_but_twenty_nine_do_not() {
        for free in [0, 29, 30] {
            let mut particles = Particles::new();
            let mut rng = Rng::new(1);
            particles.count = MAX - free;
            particles.list[..particles.count].fill(Particle { count: -1, ..Default::default() });
            assert_eq!(particles.explosion_batch_with_rng([0; 3], kind::FIRE, [0; 3], &mut rng), free == 30);
            assert_eq!(particles.count, MAX);
        }
    }

    #[test]
    fn expiration_keeps_later_native_slots_and_reuses_first_hole() {
        let mut particles = Particles::new();
        let mut rng = Rng::new(1);
        particles.add(Particle { count: 1, pos: [1; 3], ..Default::default() });
        particles.add(Particle { count: 5, pos: [2; 3], ..Default::default() });
        particles.step_with_rng::<false>(&mut rng);
        assert_eq!(particles.count, 1);
        assert_eq!(particles.list[0].count, 0);
        assert_eq!(particles.list[1].pos, [2; 3]);
        assert_eq!(particles.list[1].count, 4);
        particles.add(Particle { count: 7, pos: [3; 3], ..Default::default() });
        assert_eq!(particles.list[0].pos, [3; 3]);
        assert_eq!(particles.list[1].pos, [2; 3]);
    }

    #[test]
    fn full_or_partial_trail_pool_only_draws_rng_for_allocated_puffs() {
        for free in 0..=3 {
            let mut particles = Particles::new();
            particles.count = MAX - free;
            particles.list[..MAX - free].fill(Particle { count: -1, ..Default::default() });
            let mut expected = Rng::new(0x0E5C_A1A7);
            for _ in 0..if free == 0 { 0 } else if free < 3 { 4 } else { 8 } { expected.next(); }
            let mut actual = Rng::new(0x0E5C_A1A7);
            particles.trail_with_rng([0; 3], [0; 3], kind::SMOKE, &mut actual);
            assert_eq!(particles.count, MAX);
            assert_eq!(actual.next(), expected.next());
        }
    }
}
