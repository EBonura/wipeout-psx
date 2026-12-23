use super::*;

#[test]
fn native_master_policy_uses_leader_progress_and_own_ship_side() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let h = track.header;
    let circuit = Circuit { start_line: h.start_line, behind_speed: h.behind_speed as i32,
        spread_base: h.spread_base as i32, spread_factor: h.spread_factor as i32 };
    let mut slot = MaybeUninit::uninit();
    let race = Race::init_split(&mut slot, &w, 2, 5, 0, circuit, 1, &[[[0; 3]; 4]; SHIPS]);
    race.ships[3].total_section_num = 110;
    race.ships[2].flags = flags::LEFT_SIDE;
    race.ships[5].flags = 0;
    // The rival is nearer the trailing human in each first case.
    for (own, serial, reference) in [(200, 100, 2), (100, 200, 5), (100, 100, 5)] {
        race.ships[2].total_section_num = own;
        race.ships[5].total_section_num = serial;
        assert_eq!(race.leading_human(), reference);
        let others = race.driver_others(3, race.leading_human());
        assert_eq!(others.player_total_section_num, own.max(serial));
        assert_eq!(others.player_flags & flags::LEFT_SIDE, flags::LEFT_SIDE);
    }
}

#[test]
fn native_fleet_reads_live_flags_and_count_without_its_own_stale_front_bit() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let h = track.header;
    let circuit = Circuit { start_line: h.start_line, behind_speed: h.behind_speed as i32,
        spread_base: h.spread_base as i32, spread_factor: h.spread_factor as i32 };
    let mut race = Race::new(&w, 2, 0, circuit, 1, &[[[0; 3]; 4]; SHIPS], None);
    for s in &mut race.ships { s.flags = 0; }
    race.ships[3].flags = flags::JUST_IN_FRONT;
    assert!(!race.driver_others(3, 2).any_just_in_front);
    race.ships[0].flags = flags::JUST_IN_FRONT;
    race.ships[0].update_timer = 50;
    let before = race.driver_others(3, 2);
    assert!(before.any_just_in_front);
    assert_eq!(before.zigzag_count, 50);
    // Earlier callback writes must be visible to the next driver, including
    // the callback in the next half of the same simulation step.
    race.ships[0].flags = 0;
    race.ships[0].update_timer = 49;
    let after = race.driver_others(3, 2);
    assert!(!after.any_just_in_front);
    assert_eq!(after.zigzag_count, 49);
    race.ships[3].flags = 0;
    race.ships[1].flags = flags::JUST_IN_FRONT;
    assert!(race.driver_others(6, 2).any_just_in_front);
}

#[test]
fn native_fleet_prepass_prepares_second_half_before_first_driver() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let h = track.header;
    let circuit = Circuit { start_line: h.start_line, behind_speed: h.behind_speed as i32,
        spread_base: h.spread_base as i32, spread_factor: h.spread_factor as i32 };
    let mut race = Race::new(&w, 6, 0, circuit, 1, &[[[0; 3]; 4]; SHIPS], None);
    race.ships[6].section = 0;
    race.ships[6].pos = w.center(0).map(|c| c << 6);
    race.ships[6].prev_pos = [i32::MIN; 3];
    race.ships[6].flags |= flags::LEFT_SIDE;
    let pos = race.ships[6].pos;
    let timer = race.ships[6].update_timer;
    race.step_first(&w, &Input::default());
    // The future-half human has been searched and its side prepared, but
    // its countdown callback has not run yet. A group prepass fails this.
    assert_eq!(race.ships[6].prev_pos, pos);
    assert_eq!(race.ships[6].flags & flags::LEFT_SIDE, 0);
    assert_eq!(race.ships[6].update_timer, timer);
    let others = race.driver_others(1, 6);
    assert_eq!(others.player_flags & flags::LEFT_SIDE, 0);
    race.step_second(&w);
    assert_eq!(race.ships[6].update_timer, timer - 1);
}

#[test]
fn local_head_to_head_updates_only_its_two_actual_driver_records() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let h = track.header;
    let circuit = Circuit { start_line: h.start_line, behind_speed: h.behind_speed as i32,
        spread_base: h.spread_base as i32, spread_factor: h.spread_factor as i32 };
    let mut slot = MaybeUninit::uninit();
    let race = Race::init_split(&mut slot, &w, 2, 5, 0, circuit, 1, &[[[0; 3]; 4]; SHIPS]);
    race.contacts = crate::contacts::Mode::HeadToHead { owner: 2, serial: 5 };
    for s in &mut race.ships { s.prev_pos = [i32::MIN; 3]; }
    let before: Vec<_> = race.ships.iter().map(|s| (s.pos, s.prev_pos, s.flags, s.update_timer)).collect();
    race.step_first_split(&w, &Input::default());
    race.step_second_split(&w);
    for (id, s) in race.ships.iter().enumerate() {
        if id == 2 || id == 5 {
            assert_eq!(s.update_timer, before[id].3 - 1);
            assert_ne!(s.prev_pos, [i32::MIN; 3]);
        } else {
            assert_eq!((s.pos, s.prev_pos, s.flags, s.update_timer), before[id]);
        }
    }
}
