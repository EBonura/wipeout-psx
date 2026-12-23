use super::*;

fn listener(pose: V3) -> Listener { Listener::from_pose([0; 3], pose, [0; 3]) }

#[test]
fn native_yaw_only_pan_ignores_camera_pitch_and_roll() {
    let level = listener([0, 0, 0]);
    let tilted = listener([512 << 8, 0, 1024 << 8]);
    assert_eq!(placed(&level, [4096, 8192, 8192]), placed(&tilted, [4096, 8192, 8192]));
    assert_eq!(bearing(&tilted, [4096, 0, 8192]).2, -302);
}

#[test]
fn native_ratio_rounding_and_integer_volume_are_not_cordic() {
    // Owner-cooked SDK ratio[512]=302; SquareRoot0(512^2+1024^2)=1144.
    // Native0x2fff attenuation, signed>>11 pan and sampleLevel8190 give these.
    assert_eq!(placed(&listener([0; 3]), [4096, 0, 8192]), (2374, 3195));
}

#[test]
fn native_inverse_yaw_and_back_half_fold_preserve_sides() {
    let quarter = listener([0, -(1024 << 8), 0]);
    assert_eq!(bearing(&quarter, [0, 0, 4096]).2, 1024);
    assert_eq!(bearing(&quarter, [0, 0, -4096]).2, -1024);
    assert_eq!(bearing(&listener([0, 2048 << 8, 0]), [0, 0, 4096]).2, 0);
    assert_eq!(bearing(&listener([0, -(2048 << 8), 0]), [0, 0, 4096]).2, 0);
}

#[test]
fn fractional_view_yaw_quantizes_before_inverse_conversion() {
    assert_eq!(listener([0, 128, 0]).heading, 0);
    assert_eq!(listener([0, -128, 0]).heading, 1);
    assert_eq!(listener([0, 256, 0]).heading, -1);
    assert_eq!(listener([0, -256, 0]).heading, 1);
}

#[test]
fn native_distance_subtraction_wraps_before_signed_shift() {
    let mut l = listener([0; 3]);l.pos = [i32::MAX, 1, 0];
    assert_eq!(distance(&l, [i32::MIN, 0, -1]), [0, -1, -1]);
}

#[test]
fn doppler_is_owned_by_camera_spring_velocity() {
    let stationary_camera = listener([0; 3]);
    // Power-of-two native magnitudes512 and1024 pin exact pitch arithmetic.
    assert_eq!(engine_pitch(&stationary_camera, [0, 0, 512 << 6], [0, 0, 512], 512), 1536);
    let mut moving_camera = listener([0; 3]);moving_camera.vel = [0, 0, 512];
    assert_eq!(engine_pitch(&moving_camera, [0, 0, 512 << 6], [0, 0, 512], 512), 2048);
}

#[test]
fn wall_contact_volume_follows_directional_then_signed_setvolume() {
    // The second SetVolume rescales even a zero adjustment.
    assert_eq!(contact_volume(3000, 2000, None), (3000, 2000));
    assert_eq!(contact_volume(3000, 2000, Some(0)), (1499, 999));
    assert_eq!(contact_volume(3000, 2000, Some(2000)), (2499, 1999));
    assert_eq!(contact_volume(100, 200, Some(-2000)), (-949, -899));
    assert_eq!(contact_volume(16000, 16000, Some(4000)), (8190, 8190));
    assert_eq!(contact_volume(30000, 30000, Some(4000)), (-15765, -15765));
    assert_eq!(shot_volume(-949, 10000, 10000, true), -949);
    assert_eq!(shot_volume(-949, 10000, 10000, false), 0);
    assert_eq!(shot_volume(-949, 0, 10000, true), 0);
}
