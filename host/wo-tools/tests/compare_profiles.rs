//! test_compare_profiles.py.

mod common;

use common::frame600;
use wo_tools::compare_profiles::{compare, FIELDS};
use wo_tools::csv::Row;

fn capture() -> Vec<Row> {
    (0..4)
        .map(|index| {
            let pairs: Vec<(&str, i64)> = FIELDS.iter().map(|k| (*k, 0)).collect();
            let mut row = Row::from_pairs(&pairs);
            let frame = frame600(index);
            for (key, value) in frame.columns().iter().zip(frame.values()) {
                row.set(key, *value);
            }
            row
        })
        .collect()
}

#[test]
fn ignores_only_open_tail() {
    let (a, mut b) = (capture(), capture());
    b[3].set("world_commands", 999);
    let result = compare(&a, &b, true, 0).unwrap();
    assert_eq!(
        result.get("matching_complete_frames").unwrap().as_int(),
        Some(3)
    );
}

#[test]
fn rejects_changed_render_decision() {
    let (a, mut b) = (capture(), capture());
    b[1].set("room_surf_backface_culled", 1);
    assert!(compare(&a, &b, false, 0)
        .unwrap_err()
        .message
        .contains("room_surf_backface_culled"));
}

#[test]
fn rejects_moving_fixed_view() {
    let (mut a, mut b) = (capture(), capture());
    a[1].set("camera_x_biased", 1);
    b[1].set("camera_x_biased", 1);
    assert!(compare(&a, &b, true, 0)
        .unwrap_err()
        .message
        .contains("stationary"));
}

#[test]
fn rejects_truncated_run() {
    assert!(compare(&capture(), &capture()[..3], false, 0).is_err());
}

#[test]
fn rejects_overflow_even_when_both_match() {
    let (mut a, mut b) = (capture(), capture());
    a[1].set("room_submit_primitive_overflows", 1);
    b[1].set("room_submit_primitive_overflows", 1);
    assert!(compare(&a, &b, false, 0)
        .unwrap_err()
        .message
        .contains("overflow"));
}
