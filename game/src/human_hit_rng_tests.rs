use super::*;

#[test]
fn special_reserves_record_then_inhibits_every_other_ship() {
    let _lock = crate::world::TEST_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let bytes = world_bytes();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let world = World::new::<false>(&track);
    let mut ships = fleet(&world, 7, Some(6));
    let mut pool = Weapons::new();
    pool.slot_pos[0] = [123, 456, 789];
    pool.slot_model[0] = 26;
    let mut particles = Particles::new();
    let mut rng = Rng::new(123);
    let mut expected = Rng::new(123);
    ships[7].weapon = kind::SPECIAL;
    pool.fire(&mut ships, 7, kind::SPECIAL, 7);
    assert_eq!(pool.count, 1);
    assert_eq!(ships[6].combat_attr, 0);
    pool.step(
        &mut ships,
        7,
        &world,
        &mut particles,
        &mut rng,
        Some([7, 6]),
    );
    assert_eq!(pool.count, 0);
    assert_eq!(pool.models_used, 0);
    assert_eq!(pool.slot_pos[0], [123, 456, 789]);
    assert_eq!(pool.slot_model[0], 26);
    assert_eq!(ships[7].combat_attr, 0);
    for ship in &ships[..7] {
        assert_eq!(ship.combat_attr & 2, 2);
        assert_eq!(ship.special_count, crate::rate::SPECIAL_DURATION as i16);
    }
    assert_eq!(rng.next(), expected.next());
    for _ in 0..crate::rate::SPECIAL_DURATION {
        ships[6].advance_player_counters(&crate::ship::Input::default());
    }
    assert_eq!(ships[6].combat_attr & 2, 0);
    assert_eq!(ships[5].combat_attr & 2, 2);
    for _ in 0..MAX {
        assert!(pool.add(0, kind::MINE, 99));
    }
    ships[7].weapon = kind::SPECIAL;
    pool.fire(&mut ships, 7, kind::SPECIAL, 7);
    assert_eq!(ships[7].weapon, kind::SPECIAL);
}

#[test]
fn pickup_table_and_hud_indices_use_native_weapon_ids() {
    assert_eq!(
        (
            kind::ROCKET,
            kind::MISSILE,
            kind::MINE,
            kind::SPECIAL,
            kind::EBOLT,
            kind::REV_CON,
            kind::SHIELD,
            kind::TURBO
        ),
        (1, 2, 3, 4, 5, 7, 8, 9)
    );
    let mut single = Rng::new(123);
    let mut two = Rng::new(123);
    let mut found = [false; 10];
    for _ in 0..10000 {
        assert!(!matches!(
            random::<false>(&mut single),
            kind::REV_CON | kind::SPECIAL
        ));
        found[random::<true>(&mut two) as usize] = true;
    }
    assert!(found[4] && found[7]);
}

#[test]
fn reverse_and_electro_share_three_models_in_record_order() {
    let _lock = crate::world::TEST_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let bytes = world_bytes();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let world = World::new::<false>(&track);
    let mut ships = fleet(&world, 0, Some(1));
    let mut pool = Weapons::new();
    let mut particles = Particles::new();
    let mut rng = Rng::new(123);
    for (owner, kind) in [kind::EBOLT, kind::REV_CON, kind::EBOLT, kind::REV_CON]
        .into_iter()
        .enumerate()
    {
        ships[owner].player = true;
        ships[owner].weapon = kind;
        pool.fire(&mut ships, owner, kind, 0);
    }
    pool.step(&mut ships, 0, &world, &mut particles, &mut rng, None);
    assert_eq!(pool.count, 3);
    for (slot, weapon) in pool.list[..3].iter().enumerate() {
        assert_eq!(weapon.model_slot as usize, 26 + slot);
        assert_eq!(weapon.model, Some(model::EBOLT));
    }
    assert_eq!(ships[3].weapon, kind::NONE);
    assert_eq!(ships[3].combat_attr & 1, 0);
}

#[test]
fn reverse_hit_uses_existing_human_counter_and_keeps_other_inputs() {
    let _lock = crate::world::TEST_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let bytes = world_bytes();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let world = World::new::<false>(&track);
    let mut ships = fleet(&world, 7, Some(6));
    let mut pool = Weapons::new();
    let mut particles = Particles::new();
    let mut rng = Rng::new(123);
    let mut expected = Rng::new(123);
    pool.fire(&mut ships, 7, kind::REV_CON, 7);
    pool.step(
        &mut ships,
        7,
        &world,
        &mut particles,
        &mut rng,
        Some([7, 6]),
    );
    assert_eq!(pool.list[0].model_slot, 26);
    ships[6].pos = pool.list[0].pos.map(|c| c * 64);
    pool.step(
        &mut ships,
        7,
        &world,
        &mut particles,
        &mut rng,
        Some([7, 6]),
    );
    assert_eq!(ships[6].combat_attr & 1, 1);
    assert_eq!(ships[6].reverse_count, crate::rate::REV_CON_DURATION as i16);
    assert_eq!(ships[7].combat_attr & 1, 0);
    assert_eq!(rng.next(), expected.next());
    let input = crate::ship::Input {
        left: true,
        brake_left: true,
        ..Default::default()
    };
    let reversed = ships[6].advance_player_counters(&input);
    assert!(!reversed.left && reversed.right && !reversed.brake_left && reversed.brake_right);
    let unchanged = ships[7].advance_player_counters(&input);
    assert!(unchanged.left && !unchanged.right);
    for _ in 1..crate::rate::REV_CON_DURATION {
        ships[6].advance_player_counters(&input);
    }
    assert_eq!(ships[6].reverse_count, 0);
    assert_eq!(ships[6].combat_attr & 1, 0);
    let restored = ships[6].advance_player_counters(&input);
    assert!(restored.left && !restored.right && restored.brake_left && !restored.brake_right);
}

fn world_bytes() -> Vec<u8> {
    std::fs::read(std::env::var("WO_WEAPON_TRACK").expect("owner-cooked track fixture path"))
        .unwrap()
}

fn fleet(world: &World, owner: usize, human: Option<usize>) -> [Ship; SHIPS] {
    let mut ships = core::array::from_fn(|i| Ship::new(i as u8, i == owner || human == Some(i)));
    for ship in &mut ships {
        ship.pos = [20000 * 64; 3];
    }
    ships[owner].pos = world.center(0).map(|c| c * 64);
    ships[owner].section = 0;
    ships[owner].weapon_target = NO_TARGET;
    ships
}

#[test]
fn actual_launch_then_human_hit_consumes_roll_then_heading_draw() {
    let _lock = crate::world::TEST_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let bytes = world_bytes();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let world = World::new::<false>(&track);
    for [owner, human, player] in [[7, 0, 0], [6, 7, 6]] {
        for kind in [kind::ROCKET, kind::MISSILE] {
            let mut ships = fleet(&world, owner, Some(human));
            let mut pool = Weapons::new();
            let mut particles = Particles::new();
            let mut rng = Rng::new(0x1456);
            let mut expected = Rng::new(0x1456);
            ships[owner].weapon = kind;
            pool.fire(&mut ships, owner, kind, player);
            pool.step(
                &mut ships,
                player,
                &world,
                &mut particles,
                &mut rng,
                Some([owner, human]),
            );
            assert_eq!(pool.count, 1);
            assert!(pool.list[0].state == State::Flying);
            ships[human].pos = pool.list[0].pos.map(|c| c * 64);
            ships[human].vel = [1024, -1024, 2560];
            ships[human].ang_vel[2] = 17 << 8;
            ships[human].turn_rate_from_hit = 77;
            let roll = expected.range(0, 32768) % 250;
            let heading = (expected.range(0, 32768) - 16384) >> 1;
            pool.step(
                &mut ships,
                player,
                &world,
                &mut particles,
                &mut rng,
                Some([owner, human]),
            );
            assert_eq!(ships[human].vel, [256, -256, 640]);
            assert_eq!(ships[human].ang_vel[2], (17 + roll) << 8);
            assert_eq!(ships[human].turn_rate_from_hit, heading);
            assert_eq!(
                rng.next(),
                expected.next(),
                "launch/hit must consume exactly two draws"
            );
        }
    }
}

#[test]
fn shield_hit_preserves_motion_and_consumes_no_hit_draw() {
    let _lock = crate::world::TEST_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let bytes = world_bytes();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let world = World::new::<false>(&track);
    for kind in [kind::ROCKET, kind::MISSILE] {
        let mut ships = fleet(&world, 6, Some(7));
        let mut pool = Weapons::new();
        let mut particles = Particles::new();
        let mut rng = Rng::new(5);
        let mut expected = Rng::new(5);
        ships[6].weapon = kind;
        pool.fire(&mut ships, 6, kind, 6);
        pool.step(
            &mut ships,
            6,
            &world,
            &mut particles,
            &mut rng,
            Some([6, 7]),
        );
        ships[7].pos = pool.list[0].pos.map(|c| c * 64);
        ships[7].flags |= flags::SHIELDED;
        ships[7].vel = [1024; 3];
        ships[7].ang_vel[2] = 17 << 8;
        ships[7].turn_rate_from_hit = 77;
        pool.step(
            &mut ships,
            6,
            &world,
            &mut particles,
            &mut rng,
            Some([6, 7]),
        );
        assert_eq!(ships[7].vel, [1024; 3]);
        assert_eq!(ships[7].ang_vel[2], 17 << 8);
        assert_eq!(ships[7].turn_rate_from_hit, 77);
        assert_eq!(rng.next(), expected.next());
    }
}

#[test]
fn rival_hit_retains_its_existing_kind_specific_draw_count() {
    let _lock = crate::world::TEST_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let bytes = world_bytes();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let world = World::new::<false>(&track);
    for kind in [kind::ROCKET, kind::MISSILE] {
        let mut ships = fleet(&world, 0, None);
        let mut pool = Weapons::new();
        let mut particles = Particles::new();
        let mut rng = Rng::new(0x1456);
        let mut expected = Rng::new(0x1456);
        ships[0].weapon = kind;
        pool.fire(&mut ships, 0, kind, 0);
        pool.step(&mut ships, 0, &world, &mut particles, &mut rng, None);
        ships[2].pos = pool.list[0].pos.map(|c| c * 64);
        ships[2].speed = 512;
        ships[2].ang_vel[2] = 17 << 8;
        let roll = if kind == kind::MISSILE {
            5000
        } else {
            expected.range(0, 32768) % 250
        };
        let heading = (expected.range(0, 32768) - 16384) >> 1;
        pool.step(&mut ships, 0, &world, &mut particles, &mut rng, None);
        assert_eq!(ships[2].speed, 16);
        assert_eq!(ships[2].ang_vel[2], (17 + roll) << 8);
        assert_eq!(ships[2].turn_rate_from_hit, heading);
        assert_eq!(rng.next(), expected.next());
    }
}

#[test]
fn no_hit_and_record_or_model_exhaustion_do_not_consume_hit_draws() {
    let _lock = crate::world::TEST_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let bytes = world_bytes();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let world = World::new::<false>(&track);
    for kind in [kind::ROCKET, kind::MISSILE] {
        for failure in 0..3 {
            let mut ships = fleet(&world, 0, None);
            let mut pool = Weapons::new();
            let mut particles = Particles::new();
            let mut rng = Rng::new(5);
            let mut expected = Rng::new(5);
            ships[0].weapon = kind;
            if failure == 1 {
                for _ in 0..MAX {
                    assert!(pool.add(1, kind, AI_DELAY));
                }
            }
            if failure == 2 {
                pool.models_used = u32::MAX;
            }
            pool.fire(&mut ships, 0, kind, 0);
            if failure == 1 {
                assert_eq!(ships[0].weapon, kind);
            } else {
                pool.step(&mut ships, 0, &world, &mut particles, &mut rng, None);
                pool.step(&mut ships, 0, &world, &mut particles, &mut rng, None);
            }
            assert_eq!(rng.next(), expected.next(), "failure case {failure}");
        }
    }
}
