//! Actual camera dispatch at native integer boundaries, not a rendered journey.
use super::*;

#[test]
fn native_camera_start_chase_cockpit_and_attract_owners() {
    let _lock = world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let mut ship = Ship::new(0, true);
    ship.section = 0;
    // Karbonis Venom cooked fixture: this gives an independently
    // enumerated signed-short spring boundary, including FR60 rounding.
    assert_eq!(w.center(0), [34909, -124, -11309]);
    ship.pos = w.center(0).map(|v| v << 6);
    ship.pos[1] += 80 << 6;
    ship.update_timer = ship::TIME_RACE_VIEW + 1;
    ship.angle = [-(3 << 8), 1 << 8, 7 << 8];
    ship.update_axes();
    let mut rng = Rng::new(17);
    let mut camera = Camera::new(&w, &ship, &mut rng);
    // Native sar(-3,1)=-1 before Q20 representation, not -1.5 units.
    assert_eq!(camera.angle[0], -(1 << 8));
    let target = fx::sub(ship.world_pos(), camera.pos.map(|v| v >> 6));
    assert_eq!(camera.angle[1], -(psx::ratan2(target[0], target[2]) << 8));

    // SVECTOR narrowing occurs before signed sar damping. The listener
    // receives those exact integer units, despite the port's Q6 storage.
    camera.mode = CameraMode::External;
    camera.lift = 0; // initialized numeric boundary, not a global setter
    camera.vel = [32767 << 6, -(7 << 6), -(32768 << 6)];
    camera.update(&w, &ship, &mut rng);
    // Original GetTargetPos gives[34960,-124,-12302], hence distance
    // [-49,-124,-31]. X/Z acceleration crosses the signed-short limit;
    // Y acceleration>>6 is-2 NTSC/-3 PAL before sar damping.
    let y = if crate::rate::PAL { -4 } else { -5 };
    assert_eq!(camera.vel, [-28672 << 6, y << 6, -28672 << 6]);
    assert_eq!(camera.pos.map(|v| v >> 6), [6239, -249 + y, -41005]);
    assert_eq!(camera.section, 361);
    assert_eq!(camera.lift, 1);
    // InitCamera clears its velocity but leaves the static lift alone.
    let rebuilt_camera = Camera::new(&w, &ship, &mut rng);
    assert_eq!(rebuilt_camera.lift, 1);
    let circuit = Circuit { start_line: track.header.start_line, behind_speed: 0, spread_base: 0, spread_factor: 0 };
    let rebuilt_race = Race::new(&w, 0, 0, circuit, 19, &[[[0; 3]; 4]; SHIPS], None);
    assert_eq!(rebuilt_race.camera.lift, 1);
    assert_eq!(rebuilt_race.camera.vel, [0; 3]);
    assert!(camera.vel.iter().all(|v| v & 63 == 0));
    assert!(camera.vel.iter().all(|v| (-32768..=32767).contains(&(v >> 6))));
    assert!(camera.pos.iter().all(|v| v & 63 == 0));

    // The driver can have turned since fleet axes were captured. Internal
    // placement recomputes the current fin and shifts before subtraction.
    ship.angle = [17 << 8, -(129 << 8), 93 << 8];
    ship.down = [0, 4096, 0];
    camera.mode = CameraMode::Internal;
    camera.update(&w, &ship, &mut rng);
    let fin = psx::axes(ship.angle).1;
    assert_eq!(camera.pos.map(|v| v >> 6), fx::sub(ship.world_pos(), fin.map(|v| v >> 5)));
    assert_eq!(camera.angle, ship.angle);

    camera.mode = CameraMode::Orbit;
    camera.timer = 2;
    camera.update(&w, &ship, &mut rng);
    assert_eq!(camera.timer, 1);
    assert_eq!(camera.section, ship.section);
    let p = ship.world_pos();
    let expected = fx::sub([
        p[0] + psx::rsin(ship.angle[1] >> 8) / 6 + (psx::rsin(8) >> 3),
        p[1] + (ship.angle[0] >> 10) - 400,
        p[2] - psx::rcos(ship.angle[1] >> 8) / 6 + (psx::rcos(8) >> 3),
    ], fin.map(|v| v >> 4));
    assert_eq!(camera.pos.map(|v| v >> 6), expected);
    let target = fx::sub(p, expected);
    let flat = psx::magnitude([target[0], 0, target[2]]);
    assert_eq!(camera.angle, [-(psx::ratan2(target[1], flat) << 8), -(psx::ratan2(target[0], target[2]) << 8), 0]);

    camera.mode = CameraMode::Trackside;
    camera.timer = 2;
    camera.still = fx::sub(p, [1, 1, 1]);
    camera.update(&w, &ship, &mut rng);
    assert_eq!(camera.pos.map(|v| v >> 6), camera.still);
    // Native ratio table endpoints: ratan2(1,1)=512.
    assert_eq!(camera.angle, [-(512 << 8), -(512 << 8), 0]);

    // Local split keeps each listener's lift separate; it does not apply
    // the first human's carried chase state to the second human's view.
    let split_world = World::new::<true>(&track);
    let mut split_slot = core::mem::MaybeUninit::uninit();
    let split = Race::init_split(&mut split_slot, &split_world, 0, 1, 0, circuit, 23, &[[[0; 3]; 4]; SHIPS]);
    assert_eq!(split.camera.lift, 1);
    assert_eq!(split.second.as_ref().unwrap().camera.lift, 0);
}
