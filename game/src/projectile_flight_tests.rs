use super::*;

#[test]
fn native_homing_ratio_steps_preserve_heading_and_pitch_quantization() {
    let mut ships = core::array::from_fn(|i| Ship::new(i as u8, i == 0));
    // Native ratio table indices1 and485 give1 and289. Signed quarter-step
    // truncation makes these actual steering decisions differ from CORDIC.
    for kind in [kind::MISSILE, kind::EBOLT, kind::REV_CON] {
        for (delta, heading, pitch) in [
            ([1, 0, 1024], -1, 0),
            ([100, 0, 211], -73, 0),
            ([0, 1, 1024], 0, -1),
        ] {
            ships[1].pos = delta.map(|c| c * 8 * 64);
            let mut projectile = Weapon { kind, target: 1, ..EMPTY };
            projectile.steer(&ships);
            assert_eq!((projectile.hdg, projectile.pitch), (heading, pitch));
        }
    }
}

#[test]
fn native_unlocked_homing_shot_preserves_its_initial_angles() {
    let ships = core::array::from_fn(|i| Ship::new(i as u8, i == 0));
    for kind in [kind::MISSILE, kind::EBOLT, kind::REV_CON] {
        let mut projectile = Weapon { kind, target: NO_TARGET, hdg: 4093, pitch: 3, ..EMPTY };
        projectile.steer(&ships);
        assert_eq!((projectile.hdg, projectile.pitch), (-3, 3));
    }
}

#[test]
fn native_final_projectile_callback_still_hits_mine_before_retirement() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let world = World::new::<false>(&track);
    let mut ships = core::array::from_fn(|i| Ship::new(i as u8, i == 0));
    for s in &mut ships { s.pos = [8_000_000; 3]; }
    let normal = world.normal(world.base_face(0));
    let start = [0, 1, 2].map(|i| world.center(0)[i] + ((normal[i] * 200) >> 12));
    for kind in [kind::ROCKET, kind::MISSILE, kind::EBOLT, kind::REV_CON] {
        let model_slot = match kind { kind::ROCKET => 0, kind::MISSILE => 19, _ => 26 };
        let initial = Weapon { kind, timer: 1, section: 0, state: State::Flying,
            pos: start, model_slot, model: Some(model::EBOLT), ..EMPTY };
        let mut trial = initial;
        let mut particles = Particles::new();
        let mut rng = Rng::new(7);
        let mut hit = false;
        assert!(!trial.fly(&mut ships, 0, &world, &mut particles, &mut rng, &mut hit, None));
        assert_eq!(trial.timer, 0, "fixture must expire without an earlier ship/track hit");
        let mut pool = Weapons::new();
        assert!(pool.add(0, kind, 1));
        pool.list[0] = initial;
        assert!(pool.add(1, kind::MINE, 9));
        pool.list[1].pos = trial.pos;
        pool.slot_model[0] = model_slot;
        pool.models_used = 1 << model_slot;
        pool.step(&mut ships, 0, &world, &mut particles, &mut rng, None);
        let projectile = pool.list[..pool.count].iter().find(|w| w.allocation == 0).unwrap();
        assert_eq!(projectile.timer, TRACK_EXPLODE);
        assert_eq!(pool.models_used & (1 << model_slot), 0);
        assert!(pool.list[..pool.count].iter().any(|w| w.allocation == 1 && w.timer == 8));
    }
}

#[test]
fn native_track_impact_returns_before_projectile_to_mine_dispatch() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let world = World::new::<false>(&track);
    let normal = world.normal(world.base_face(0));
    let start = [0, 1, 2].map(|i| world.center(0)[i] - ((normal[i] * 4000) >> 12));
    let mut ships = core::array::from_fn(|i| Ship::new(i as u8, i == 0));
    for s in &mut ships { s.pos = [8_000_000; 3]; }
    let initial = Weapon { kind: kind::ROCKET, timer: 1, section: 0,
        state: State::Flying, pos: start, model_slot: 0, ..EMPTY };
    let mut trial = initial;
    let mut particles = Particles::new();
    let mut rng = Rng::new(7);
    assert!(!trial.fly(&mut ships, 0, &world, &mut particles, &mut rng, &mut false, None));
    assert_eq!(trial.timer, TRACK_EXPLODE, "fixture must hit track before reaching a mine");
    let mut pool = Weapons::new();
    assert!(pool.add(0, kind::SHIELD, 100));
    pool.list[0].state = State::Flying;
    pool.list[0].model_slot = 23;
    pool.slot_model[0] = 23;
    assert!(pool.add(0, kind::ROCKET, 1));
    pool.list[1] = Weapon { allocation: 1, ..initial };
    assert!(pool.add(2, kind::MINE, 9));
    pool.list[2].pos = trial.pos;
    pool.models_used = (1 << 23) | 1;
    pool.step(&mut ships, 0, &world, &mut particles, &mut rng, None);
    assert!(pool.list[..pool.count].iter().any(|w| w.allocation == 0 && w.timer == 99));
    assert!(pool.list[..pool.count].iter().any(|w| w.allocation == 1 && w.timer == TRACK_EXPLODE));
    assert_ne!(pool.models_used & (1 << 23), 0);
}

#[test]
fn native_ship_impact_returns_before_projectile_to_mine_dispatch() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let world = World::new::<false>(&track);
    let normal = world.normal(world.base_face(0));
    let start = [0, 1, 2].map(|i| world.center(0)[i] + ((normal[i] * 200) >> 12));
    for kind in [kind::ROCKET, kind::MISSILE, kind::EBOLT, kind::REV_CON] {
        let mut ships = core::array::from_fn(|i| Ship::new(i as u8, i == 0));
        for s in &mut ships { s.pos = [8_000_000; 3]; }
        ships[1].pos = start.map(|c| c << 6);
        ships[1].flags = flags::SHIELDED;
        let mut pool = Weapons::new();
        assert!(pool.add(0, kind::SHIELD, 100));
        pool.list[0].state = State::Flying;
        pool.list[0].model_slot = 23;
        pool.slot_model[0] = 23;
        assert!(pool.add(0, kind, 1));
        pool.list[1] = Weapon { kind, allocation: 1, timer: 1, section: 0,
            state: State::Flying, pos: start, model_slot: 26, ..EMPTY };
        assert!(pool.add(2, kind::MINE, 9));
        pool.list[2].pos = start;
        pool.models_used = (1 << 23) | (1 << 26);
        pool.step(&mut ships, 0, &world, &mut Particles::new(), &mut Rng::new(7), None);
        assert!(pool.list[..pool.count].iter().any(|w| w.allocation == 0 && w.timer == 99));
        assert!(pool.list[..pool.count].iter().any(|w| w.allocation == 1 && w.timer == SHIP_EXPLODE));
        assert_ne!(pool.models_used & (1 << 23), 0, "early ship return must not clear native record zero through a mine");
    }
}
