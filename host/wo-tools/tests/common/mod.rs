//! Fixtures shared by the measurement tests (test_profile.py's `frame`).
#![allow(dead_code)]

use wo_tools::csv::Row;

/// One complete telemetry frame.
pub fn frame(index: i64, duration: i64) -> Row {
    Row::from_pairs(&[
        ("guest_frame", index),
        ("frame_cycles", duration),
        ("visual_frames", 1),
        ("update", 10_000),
        ("render", 500_000),
        ("present", 89_000),
        ("ot_submit", 1_000),
        ("frame_clear", 5_000),
        ("camera", 3_000),
        ("sky", 40_000),
        ("room", 200_000),
        ("model_instances", 220_000),
        ("room_submit_primitive_overflows", 0),
        ("room_surface_packets", 150),
        ("world_commands", 500),
    ])
}

/// `frame(index)` with the default 600,000-cycle duration.
pub fn frame600(index: i64) -> Row {
    frame(index, 600_000)
}
