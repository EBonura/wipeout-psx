use super::*;

fn grid_of(race: &Race) -> [u8; SHIPS] {
    let mut slots = [0; SHIPS];
    for ship in &race.ships { slots[ship.grid_slot as usize] = ship.pilot; }
    slots
}

#[test]
fn native_rng_firmware_model_keeps_full_seed_and_zero_seed() {
    let mut rng = Rng::new(1);
    assert_eq!((rng.next(), rng.next(), rng.next()), (16838, 5758, 10113));
    let mut zero = Rng::new(0);
    assert_eq!((zero.next(), zero.next()), (0, 21468));
}

#[test]
fn native_rng_shared_interleaving_survives_race_and_particle_construction() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let c = Circuit { start_line: track.header.start_line, behind_speed: 0, spread_base: 0, spread_factor: 0 };
    crate::fx::native_rng::seed(1);
    let mut first = Race::with_rng(&w, 0, 0, c, &[[[0; 3]; 4]; SHIPS], None, Rng::global());
    assert_eq!(grid_of(&first), [0, 2, 4, 3, 5, 6, 1, 7]);
    // The firmware sequence has consumed12 draws including used-slot rejects.
    // Constructing another effect owner must neither seed nor isolate it.
    let mut effects = Particles::new();
    effects.trail_with_rng([0; 3], [0; 3], crate::particles::kind::SMOKE, &mut first.rng);
    assert_eq!((effects.list[0].vel, effects.list[0].count), ([7, 1, -2], 23));
    assert_eq!((effects.list[2].vel, effects.list[2].count), ([0, -5, 3], 26));
    // Firmware draw21=26966, %65=56; native53..58 bucket is Turbo.
    assert_eq!(weapons::random::<false>(&mut first.rng), weapons::kind::TURBO);
    assert!(!crate::credits::select()); // same stream's22nd draw, remainder3
    let second = Race::with_rng(&w, 0, 0, c, &[[[0; 3]; 4]; SHIPS], None, Rng::global());
    assert_eq!(grid_of(&second), [0, 3, 4, 6, 5, 7, 2, 1]);
    let _unused_particles = Particles::new();
    assert_eq!(first.rng.next(), 6561);
}

#[test]
fn native_rng_later_grid_and_camera_draw_after_effects_use_local_replay_owner() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();
    let w = World::new::<false>(&track);
    let c = Circuit { start_line: track.header.start_line, behind_speed: 0, spread_base: 0, spread_factor: 0 };
    let mut local = Rng::new(1);
    assert_eq!(later_championship_grid([0,1,2,3,4,5,6,7], &mut local), [0,3,2,4,1,5,6,7]);
    assert_eq!(local.next(), 4086); // nine draws: one swap plus rejectedmiddle slots
    let mut r = Race::with_rng(&w, 0, 0, c, &[[[0;3];4];SHIPS], Some(([0,1,2,3,4,5,6,7],true)), Rng::new(1));
    r.particles.trail_with_rng([0;3],[0;3],crate::particles::kind::SMOKE,&mut r.rng);
    r.camera.mode = CameraMode::Orbit;
    r.camera.timer = 0;
    r.camera.update(&w, &r.ships[r.player], &mut r.rng);
    assert!(r.camera.mode == CameraMode::Orbit);
    assert_eq!(r.rng.next(), 4086); // eighteffect draws, then one camera draw
}
