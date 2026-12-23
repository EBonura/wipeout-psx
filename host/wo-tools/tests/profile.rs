//! The measurement summary cannot count a truncated frame or nested stages
//! twice (test_profile.py).

mod common;

use common::{frame, frame600};
use wo_tools::json::Value;
use wo_tools::profile::summarize;

#[test]
fn excludes_warmup_and_open_tail() {
    let rows = [frame(0, 9_000_000), frame600(1), frame600(2), frame(3, 1)];
    let summary = summarize(&rows, 1).unwrap();
    assert_eq!(summary.guest_frame_range, [1, 2]);
    assert_eq!(summary.measured_frames, 2);
    assert_eq!(summary.mean_frame_cycles, Value::Int(600_000));
    assert_eq!(summary.mean_cpu_work_cycles, Value::Int(511_000));
    assert_eq!(summary.mean_frame_rate, 33_868_800.0 / 600_000.0);
}

#[test]
fn rejects_missing_telemetry() {
    assert!(summarize(&[], 0).is_err());
    let mut row = frame600(0);
    row.set("visual_frames", 0);
    assert!(summarize(&[row, frame600(1)], 0).is_err());
}

#[test]
fn reports_overflows() {
    let mut rows = [frame600(0), frame600(1), frame600(2)];
    rows[1].set("room_submit_primitive_overflows", 1);
    assert_eq!(summarize(&rows, 0).unwrap().arena_overflow_frames, 1);
}
