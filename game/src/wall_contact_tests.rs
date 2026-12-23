use super::*;

#[test]
fn native_wall_contacts_keep_position_magnitude_and_callback_order() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let section = 0;
    let face = w.base_face(section);
    let mut ship = Ship::new(0, true);
    ship.section = section;
    ship.pos = w.center(section).map(|v| v << 6);
    ship.fwd = [0, 0, 4096];
    ship.right = [4096, 0, 0];
    ship.speed = 9600;
    // No generic impact cooldown can suppress consecutive wall contacts.
    ship.last_impact = 0;
    crate::audio::take_contact_test_queue();
    respond(&mut ship, &w, &Hit { point: Point::Nose, section, face, direction: 1 }, Response::Original);
    let first_pos = ship.world_pos();
    assert_eq!(ship.ang_vel[1], 4000);
    assert!(!ship.impacted);
    respond(&mut ship, &w, &Hit { point: Point::Wing, section, face, direction: -1 }, Response::Original);
    let second_pos = ship.world_pos();
    let events = crate::audio::take_contact_test_queue();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0], (wo_format::sfx::IMPACT, [first_pos[0], first_pos[1], first_pos[2] + 512], Some(2000)));
    assert_eq!(events[1].0, wo_format::sfx::IMPACT);
    assert_eq!(events[1].1, [second_pos[0] - 256, second_pos[1], second_pos[2] - 256]);
    let v = fx::sub(w.center(section), w.vertex(section, face, 2));
    let magnitude = (psx::angle_of_collision(v, ship.fwd).abs() * ship.speed) >> 16;
    assert_eq!(events[1].2, Some((magnitude - 500) << 2));
    assert_eq!(ship.ang_vel[2], -(magnitude << 8));
    assert_eq!(ship.last_impact, 0);
}

#[test]
fn native_wall_cosine_narrows_svector_before_magnitude() {
    assert_eq!(psx::angle_of_collision([32768, 0, 0], [4096, 0, 0]), -4096);
    assert_eq!(psx::angle_of_collision([0, 0, 65536], [0, 0, 4096]), 0);
}

/// A ship on section 0's road with its velocity set, for the sequel's response.
fn sequel_fixture(w: &World, vel: V3) -> (Ship, Hit, V3) {
    let section = 0;
    // The wall on the left of the road, as `detect` picks it.
    let face = w.base_face(section) - 1;
    let mut ship = Ship::new(0, true);
    ship.section = section;
    ship.flags |= flags::LEFT_SIDE;
    ship.pos = w.center(section).map(|v| v << 6);
    ship.fwd = [0, 0, 4096];
    ship.right = [4096, 0, 0];
    ship.vel = vel;
    ship.wall = Response::Sequel;
    let hit = Hit { point: Point::Nose, section, face, direction: 1 };
    let side = (ship.flags & flags::LEFT_SIDE == 0) as u16;
    let n = lateral(w.normal(face), w.normal(w.base_face(section) + side));
    (ship, hit, n)
}

#[test]
fn sequel_nose_hit_leaves_along_the_road_with_9_64_of_the_slide() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let (_, _, n) = sequel_fixture(&w, [0; 3]);
    // Square on, fast: the leave speed is the rebound's lower bound, whatever came in.
    for speed in [3000, 9000, 20000] {
        let vel = n.map(|c| -(c * speed >> 12));
        let (mut ship, hit, n) = sequel_fixture(&w, vel);
        crate::audio::take_contact_test_queue();
        let (yaw, pos) = (ship.ang_vel[1], ship.pos);
        respond(&mut ship, &w, &hit, Response::Sequel);
        let out = (n[0] * ship.vel[0] >> 12) + (n[1] * ship.vel[1] >> 12) + (n[2] * ship.vel[2] >> 12);
        assert!((REBOUND_MIN - 60..=REBOUND_MAX + 60).contains(&out), "left at {out} from {speed}");
        // Set back along the normal, nose swung off.
        assert!((ship.pos[0] - pos[0]) * n[0] + (ship.pos[1] - pos[1]) * n[1] + (ship.pos[2] - pos[2]) * n[2] > 0);
        assert_ne!(ship.ang_vel[1], yaw);
        assert_eq!(crate::audio::take_contact_test_queue().len(), 1);
    }
    // A nose hit keeps KEPT_NUM / 64 of what ran along the wall.
    let tangent = [n[2], 0, -n[0]];
    let slide = 8000;
    let vel = [0, 1, 2].map(|k| -(n[k] * 2000 >> 12) + (tangent[k] * slide >> 12));
    let (mut ship, hit, n) = sequel_fixture(&w, vel);
    respond(&mut ship, &w, &hit, Response::Sequel);
    let along = (tangent[0] * ship.vel[0] >> 12) + (tangent[2] * ship.vel[2] >> 12);
    let want = slide * KEPT_NUM / 64;
    assert!((want - 120..=want + 120).contains(&along), "kept {along}");
    let _ = n;
}

#[test]
fn sequel_wing_scrape_only_kicks_off_the_wall() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let (_, _, n) = sequel_fixture(&w, [0; 3]);
    let tangent = [n[2], 0, -n[0]];
    let (slide, into) = (12000, 3000);
    let vel = [0, 1, 2].map(|k| -(n[k] * into >> 12) + (tangent[k] * slide >> 12));
    let (mut ship, mut hit, _) = sequel_fixture(&w, vel);
    hit.point = Point::Wing;
    crate::audio::take_contact_test_queue();
    let (yaw, pos) = (ship.ang_vel[1], ship.pos);
    respond(&mut ship, &w, &hit, Response::Sequel);
    let along = (tangent[0] * ship.vel[0] >> 12) + (tangent[2] * ship.vel[2] >> 12);
    let out = (n[0] * ship.vel[0] >> 12) + (n[1] * ship.vel[1] >> 12) + (n[2] * ship.vel[2] >> 12);
    // The speed along the wall is kept; the speed into the wall shrinks by the kick.
    assert!((slide - 150..=slide + 150).contains(&along), "kept {along}");
    assert!((-into + WING_KICK - 40..=-into + WING_KICK + 40).contains(&out), "normal speed {out}");
    // No set-back, no swing.
    assert_eq!((ship.pos, ship.ang_vel[1]), (pos, yaw));
    assert_eq!(crate::audio::take_contact_test_queue().len(), 1);
}

#[test]
fn sequel_wall_leaves_a_ship_already_leaving_alone() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let (_, _, n) = sequel_fixture(&w, [0; 3]);
    let (mut ship, hit, _) = sequel_fixture(&w, n.map(|c| c * 5));
    crate::audio::take_contact_test_queue();
    let before = (ship.vel, ship.pos, ship.ang_vel);
    respond(&mut ship, &w, &hit, Response::Sequel);
    assert_eq!((ship.vel, ship.pos, ship.ang_vel), before);
    assert!(crate::audio::take_contact_test_queue().is_empty());
}
