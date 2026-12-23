use super::*;

#[test]
fn actual_camera_audio_uses_view_phase_and_not_player_velocity() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p|p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();let w = World::new::<false>(&track);
    let c = Circuit { start_line:track.header.start_line, behind_speed:0, spread_base:0, spread_factor:0 };
    let mut r = Race::new(&w, 0, 0, c, 1, &[[[0;3];4];SHIPS], None);
    r.camera.prev_angle = [0, -128, 0];r.camera.angle = [0, 384, 0];
    r.camera.vel = [7 << 6, -129, 0];r.ships[r.player].vel = [999 << 6;3];
    let (pose, vel) = r.audio_camera(2048);
    assert_eq!(pose, [0,128,0]);assert_eq!(vel, [7,-3,0]);
    assert_ne!(vel, r.player().vel.map(|v|v>>6));
    r.pending = Some(Input::default());
    assert_eq!(r.audio_camera(0).0, r.camera.angle);
}

#[test]
fn split_listeners_keep_their_actual_camera_and_short_velocity() {
    let _lock = crate::world::TEST_LOCK.lock().unwrap_or_else(|p|p.into_inner());
    let bytes = std::fs::read(std::env::var("WO_WEAPON_TRACK").unwrap()).unwrap();
    let track = wo_format::Track::parse(&bytes).unwrap();let w = World::new::<true>(&track);
    let c = Circuit { start_line:track.header.start_line, behind_speed:0, spread_base:0, spread_factor:0 };
    let mut slot = core::mem::MaybeUninit::uninit();
    let r = Race::init_split(&mut slot, &w, 0, 1, 0, c, 1, &[[[0;3];4];SHIPS]);
    r.camera.prev_angle = [0;3];r.camera.angle = [0,1024<<8,0];r.camera.vel = [32768<<6,0,0];
    let second = &mut r.second.as_mut().unwrap().camera;
    second.prev_angle = [0;3];second.angle = [0,-(1024<<8),0];second.vel = [0,-(9<<6),0];
    let listeners = r.split_audio_cameras(4096);
    assert_eq!(listeners[0], ([0,1024<<8,0],[-32768,0,0]));
    assert_eq!(listeners[1], ([0,-(1024<<8),0],[0,-9,0]));
}
