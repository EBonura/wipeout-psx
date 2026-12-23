//! test_check_cadence.py.

mod common;

use common::frame600;
use wo_tools::check_cadence::check;
use wo_tools::csv::Row;

fn fixture() -> (Vec<Row>, Vec<Row>) {
    let profile = (0..5)
        .map(|i| {
            let mut row = frame600(i);
            row.set("start_bus_cycles", i * 600_000);
            row.set("end_bus_cycles", (i + 1) * 600_000);
            row.set("visual_deadline_misses", 0);
            row
        })
        .collect();
    let route = (0..5)
        .map(|i| {
            Row::from_pairs(&[
                ("route_tick", i),
                ("bus_cycles", (i + 1) * 600_000),
                ("bus_cycle_delta", 600_000),
                ("display_start_changed", 1),
            ])
        })
        .collect();
    (profile, route)
}

fn error(result: wo_tools::util::Result<wo_tools::json::Value>) -> String {
    result.expect_err("expected a failure").message
}

#[test]
fn actual_flips_and_open_tail() {
    let (profile, mut route) = fixture();
    route[4].set("display_start_changed", 0); // outside completed window
    let result = check(&profile, &route, 5, 1).unwrap();
    assert_eq!(
        result.get("display_vblank_intervals").unwrap().as_int(),
        Some(3)
    );
}

#[test]
fn repeated_display_fails_even_with_zero_guest_misses() {
    let (profile, mut route) = fixture();
    route[2].set("display_start_changed", 0);
    assert!(error(check(&profile, &route, 5, 1)).contains("repeated"));
}

#[test]
fn guest_miss_fails() {
    let (mut profile, route) = fixture();
    profile[2].set("visual_deadline_misses", 1);
    assert!(error(check(&profile, &route, 5, 1)).contains("missed"));
}

#[test]
fn truncated_run_fails() {
    let (profile, route) = fixture();
    assert!(error(check(&profile, &route, 6, 1)).contains("frame count"));
}

#[test]
fn missing_display_intervals_fails() {
    let (profile, _) = fixture();
    assert!(error(check(&profile, &[], 5, 0)).contains("missing display"));
}

#[test]
fn a_single_missing_middle_interval_fails() {
    let (profile, mut route) = fixture();
    route.remove(2);
    assert!(error(check(&profile, &route, 5, 1)).contains("discontinuous"));
}

#[test]
fn single_complete_frame() {
    let (profile, route) = fixture();
    let result = check(&profile[..2], &route, 2, 0).unwrap();
    assert_eq!(
        result.get("display_vblank_intervals").unwrap().as_int(),
        Some(1)
    );
}
