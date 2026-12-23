use super::*;

#[test]
fn native_remote_speed_and_strategy_cover_each_progress_band() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let section = (0..track.sections.len() as u16).find(|&section| {
        let base = w.base_face(section);
        (w.face(base).flags | w.face(base + 1).flags) & face_flags::BOOST == 0
    }).unwrap();
    let circuit = Circuit { start_line: track.header.start_line, behind_speed: 200,
        spread_base: 0, spread_factor: 0 };
    // CONTROL.C bands: behind; just behind; just ahead; visible; normal;
    // grid-dependent easing; a whole lap ahead. No new random decision occurs.
    for (diff, speed, timer, strategy) in [
        (-11, 25, 0, Strategy::Avoid), (-10, 25, 0, Strategy::Avoid),
        (0, 25, 0, Strategy::Avoid), (1, 25, 0, Strategy::Avoid),
        (4, 25, 0, Strategy::Avoid), (5, 25, 0, Strategy::Avoid),
        (10, 25, 0, Strategy::Avoid), (11, 25, 0, Strategy::HoldCenter),
        (16, 12, 0, Strategy::HoldCenter), (149, 12, 0, Strategy::HoldCenter),
        (150, 25, 0, Strategy::Avoid),
    ] {
        let mut ship = Ship::new(3, false);
        ship.section = section;
        ship.pos = w.center(section).map(|c| c << 6);
        ship.flags = flags::RACING;
        ship.total_section_num = diff;
        ship.grid_slot = 1;
        ship.start_accelerate = 0;
        ship.remote_thrust_max = 3000;
        ship.remote_thrust_mag = 25;
        ship.speed = 0;
        ship.update_timer = 1;
        ship.strategy = Strategy::Avoid;
        ship.ang_vel = [0; 3];
        let others = Others { driver_is_reference: false, driver_is_first: false,
            player_total_section_num: 0, player_flags: 0,
            any_just_in_front: false, zigzag_count: 1 };
        ship.ai_race(&w, &others, &circuit, &mut Rng::new(1));
        assert_eq!((ship.speed, ship.update_timer), (speed, timer), "diff={diff}");
        assert!(ship.strategy == strategy, "diff={diff}");
        assert_eq!(ship.flags & flags::JUST_IN_FRONT != 0, (1..=4).contains(&diff));
    }
}

#[test]
fn native_zigzag_observes_ship_zero_after_its_own_decision_timer_decrement() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let mut ship = Ship::new(0, false);
    ship.section = 0;
    ship.strategy = Strategy::ZigZag;
    ship.update_timer = 49;
    let mut others = Others { driver_is_reference: false, driver_is_first: true,
        player_total_section_num: 0, player_flags: 0,
        any_just_in_front: false, zigzag_count: 50 };
    let base = w.base_face(0);
    assert_eq!(ship.strategy_offset(&w, base, &others), [0; 3]);
    ship.update_timer = 50;
    let expected = fx::sub(w.vertex(0, base, 0), w.vertex(0, base, 1)).map(|c| c >> 1);
    assert_eq!(ship.strategy_offset(&w, base, &others), expected);
    ship.pilot = 3;
    others.driver_is_first = false;
    ship.update_timer = 49;
    assert_eq!(ship.strategy_offset(&w, base, &others), expected);
}

#[test]
fn finished_human_autopilot_uses_reference_identity_not_human_ownership() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let circuit = Circuit { start_line: track.header.start_line, behind_speed: 200,
        spread_base: 0, spread_factor: 0 };
    for (reference, expected) in [(false, Strategy::Avoid), (true, Strategy::AvoidOther)] {
        let mut ship = Ship::new(5, true);
        ship.mode = Mode::Race;
        ship.flags = 0; // Race clears RACING at the real finish handoff.
        ship.section = 0;
        ship.pos = w.center(0).map(|c| c << 6);
        ship.start_accelerate = 0;
        ship.speed = 0;
        ship.total_section_num = 100;
        let others = Others { driver_is_reference: reference, driver_is_first: false,
            player_total_section_num: 200, player_flags: 0,
            any_just_in_front: false, zigzag_count: 1 };
        ship.drive(&w, &Input::default(), &others, &circuit, &mut Rng::new(1));
        assert!(ship.strategy == expected);
    }
}
