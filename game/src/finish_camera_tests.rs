use super::*;

#[test]
fn native_owner_finish_hands_camera_over_only_at_final_crossing() {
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
    for (lap, finished) in [(2, false), (3, true)] {
        let mut race = Race::new(&w, 0, 0, circuit, 1, &[[[0; 3]; 4]; SHIPS], None);
        race.contacts = crate::contacts::Mode::None;
        race.camera.mode = CameraMode::External;
        race.camera.back = true;
        race.camera.timer = 91;
        race.crossed_line = lap;
        let owner = &mut race.ships[race.player];
        owner.mode = Mode::Race;
        owner.lap = lap;
        owner.prev_section_num = line as i32;
        owner.section_num = line as i32 + 1;
        owner.flags = flags::RACING | flags::VIEW_INTERNAL | flags::VISIBLE;
        race.pending = Some(Input::default());
        race.step_second(&w);
        assert_eq!(race.finished, finished);
        if finished {
            assert!(matches!(
                race.camera.mode,
                CameraMode::Orbit | CameraMode::Trackside
            ));
            assert_eq!(race.camera.timer, 149);
            assert!(!race.camera.back);
            assert_eq!(
                race.player().flags & (flags::RACING | flags::VIEW_INTERNAL),
                0
            );
        } else {
            assert!(matches!(
                race.camera.mode,
                CameraMode::External | CameraMode::Internal
            ));
            assert_eq!(race.camera.timer, 91);
        }
    }
}
