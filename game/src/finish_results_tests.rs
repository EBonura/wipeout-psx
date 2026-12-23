use super::*;

fn at_finish(check: impl FnOnce(&World, &mut Race)) {
    let _lock = crate::world::TEST_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let bytes =
        std::fs::read(std::env::var("WO_WEAPON_TRACK").expect("owner-cooked track fixture"))
            .unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let line = track.header.start_line;
    let circuit = Circuit {
        start_line: line,
        behind_speed: 0,
        spread_base: 0,
        spread_factor: 0,
    };
    let mut race = Race::new(&w, 0, 0, circuit, 1, &[[[0; 3]; 4]; SHIPS], None);
    race.contacts = crate::contacts::Mode::None;
    race.race_time = 900;
    race.lap_times = [100, 200, 0];
    race.lap_start = 600;
    race.last_lap = 2;
    race.crossed_line = 3;
    let owner = &mut race.ships[race.player];
    owner.mode = Mode::Race;
    owner.lap = 3;
    owner.prev_section_num = line as i32;
    owner.section_num = line as i32 + 1;
    owner.flags = flags::RACING | flags::VISIBLE;
    race.pending = Some(Input::default());
    race.step_second(&w);
    check(&w, &mut race);
}

#[test]
fn results_wait_from_finish_crossing_instead_of_recorded_lap_sum() {
    at_finish(|_, race| {
        assert!(race.finished);
        assert_eq!(
            race.finish_time, 601,
            "recorded score remains the three laps' sum"
        );
        assert_eq!(
            race.finish_elapsed(),
            0,
            "finish stamp uses the actual crossing loop"
        );
        assert!(!race.results_ready(false));
        assert!(!race.results_ready(true));
        race.race_time += 1;
        assert!(race.results_ready(true));
        assert!(!race.results_ready(false));
        race.race_time += 298;
        assert_eq!(race.finish_elapsed(), 299);
        assert!(!race.results_ready(false));
        race.race_time += 1;
        assert!(race.results_ready(false));
    });
}

#[test]
fn a_later_owner_crossing_cannot_restart_the_results_deadline() {
    at_finish(|w, race| {
        race.race_time += 300;
        let line = race.circuit.start_line;
        // The finished owner keeps driving. A later line crossing must not
        // restart its finish timer or change the recorded score.
        race.ships[race.player].prev_section_num = line as i32;
        race.ships[race.player].section_num = line as i32 + 1;
        race.pending = Some(Input::default());
        race.step_second(&w);
        assert_eq!(race.finish_elapsed(), 301);
        assert_eq!(race.finish_time, 601);
        assert_eq!(race.lap_times, [100, 200, 301]);
        assert!(race.results_ready(false));
    });
}

#[test]
fn local_split_waits_for_second_actual_crossing_and_keeps_its_stamp() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let c = Circuit { start_line: track.header.start_line, behind_speed: 0, spread_base: 0, spread_factor: 0 };
    let mut storage = MaybeUninit::uninit();
    let race = Race::init_split(&mut storage, &w, 7, 6, 0, c, 1, &[[[0;3];4];SHIPS]);
    race.contacts = crate::contacts::Mode::None;
    race.race_time = 900;
    race.finished = true;
    race.lap_start = 700;
    race.finish_time = 300;
    race.ships[race.player].flags &= !flags::RACING;
    assert!(!race.split_results_ready());
    let second = race.second.as_mut().unwrap();
    second.lap_start = 600;
    second.last_lap = 2;
    second.lap_times = [100,200,0];
    let id = second.ship;
    race.ships[id].max_lap = LAPS;
    race.second_progress(&w);
    assert!(race.second.as_ref().unwrap().finished);
    assert_eq!(race.second.as_ref().unwrap().finish_time, 600);
    assert!(!race.split_results_ready(), "recorded lap sum is not the crossing loop");
    race.race_time += 1;
    assert!(race.split_results_ready());
    race.ships[id].max_lap += 1;
    race.second_progress(&w);
    assert_eq!(race.second.as_ref().unwrap().lap_start, 900);
    assert_eq!(race.second.as_ref().unwrap().finish_time, 600);
    assert!(race.split_results_ready());
}
