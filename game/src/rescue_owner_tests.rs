//! Actual production rescue owners, on the owner's cooked Altima Rapier track.
//! Initial airborne/hover poses are host contract fixtures, not earned laps.
use super::*;

#[test]
fn native_rescue_hover_fall_latch_camera_tow_and_release() {
    let _lock = world::TEST_LOCK.lock().unwrap();
    let data = std::env::var_os("WO_NATIVE_TEST_DATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(file!())
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("data")
        });
    let bytes = std::fs::read(data.join("tracks/chunk_3.wot")).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let common_bytes = std::fs::read(data.join("common.woc")).unwrap();
    let common = wo_format::Common::parse(&common_bytes).unwrap();
    let w = World::new::<false>(&track);
    let h = track.header;
    let circuit = Circuit {
        start_line: h.start_line,
        behind_speed: h.behind_speed as i32,
        spread_base: h.spread_base as i32,
        spread_factor: h.spread_factor as i32,
    };
    let hulls = core::array::from_fn(|model| {
        let v = common
            .bank
            .vertices_of(&common.parts(wo_format::model::COLLISION + model)[0]);
        core::array::from_fn(|i| [v[i].x as i32, v[i].y as i32, v[i].z as i32])
    });
    let mut r = Race::new(&w, 0, 0, circuit, 1595, &hulls, None);
    // Isolate rescue ownership from weapon hits; use the real driver,
    // collision hulls, section search, droid, and camera dispatch.
    r.armed = false;
    let mut jump = w.next(0);
    for _ in 0..track.sections.len() {
        if w.section(jump).flags & wo_format::section_flags::JUMP != 0 {
            break;
        }
        jump = w.next(jump);
    }
    assert_ne!(w.section(jump).flags & wo_format::section_flags::JUMP, 0);
    let (a, b) = (w.center(jump), w.center(w.next(jump)));
    let hover = [(a[0] + b[0]) >> 1, a[1] - 3000, (a[2] + b[2]) >> 1];
    r.droid.phase = crate::droid::Phase::Circle;
    r.droid.pos = [hover[0] - 1, hover[1], hover[2] - 1];
    r.droid.hdg = -575;
    // SDK ratan2(1,1)=512. Native turn63>>6 is zero; old CORDIC511
    // incorrectly produces64>>6 and changes the actual droid heading.
    let sound = r
        .droid
        .step(&w, &mut r.ships[r.player], &mut r.camera.section);
    assert!(matches!(sound, crate::droid::Sound::None));
    assert_eq!(r.droid.hdg, -575);

    let ship = &mut r.ships[r.player];
    ship.mode = Mode::Race;
    ship.section = jump;
    ship.pos = [(a[0] + 5000) << 6, (a[1] + 5000) << 6, a[2] << 6];
    ship.vel = [0; 3];
    ship.flags |= flags::FLYING | flags::RACING;
    ship.begin_step(&w);
    assert_ne!(ship.flags & flags::FLYING, 0);
    assert!(crate::ship::off_track(&w, ship.section, ship.world_pos()));
    let input = Input::default();
    r.step_first(&w, &input);
    r.step_second(&w);
    assert!(r.ships[r.player].mode == Mode::Rescue);
    assert_ne!(r.ships[r.player].flags & flags::IN_RESCUE, 0);
    assert_ne!(r.ships[r.player].flags & flags::REMOTE_VIEW, 0);
    assert!(r.droid.phase == crate::droid::Phase::Rescue);
    assert!(r.camera.mode == CameraMode::Droid);
    let mut latched = false;
    let mut released = false;
    for _ in 0..2500 {
        r.step_first(&w, &input);
        r.step_second(&w);
        let ship = &r.ships[r.player];
        latched |= ship.flags & flags::IN_TOW != 0;
        if r.camera.mode == CameraMode::Droid {
            let c = w.center(r.camera.section);
            let offset = fx::sub(r.droid.pos, [c[0] + 300, c[1] - 1500, c[2] + 300]);
            let flat = psx::magnitude([offset[0], 0, offset[2]]);
            assert_eq!(
                r.camera.angle,
                [
                    -(psx::ratan2(offset[1], flat) << 8),
                    -(psx::ratan2(offset[0], offset[2]) << 8),
                    0
                ]
            );
        }
        if latched && ship.mode == Mode::Race {
            assert_eq!(ship.flags & (flags::IN_RESCUE | flags::REMOTE_VIEW), 0);
            assert_eq!(ship.update_timer, 0);
            assert!(r.droid.phase == crate::droid::Phase::Circle);
            assert!(
                r.camera.mode
                    == if ship.flags & flags::VIEW_INTERNAL != 0 {
                        CameraMode::Internal
                    } else {
                        CameraMode::External
                    }
            );
            released = true;
            break;
        }
    }
    assert!(latched, "the actual droid must latch before towing");
    assert!(
        released,
        "the actual ship and camera must return from rescue"
    );
}
