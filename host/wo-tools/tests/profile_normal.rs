//! test_profile_normal.py.

use wo_tools::csv::Row;
use wo_tools::profile_normal::analyze;

fn route() -> Vec<Row> {
    (0..41)
        .map(|i| {
            Row::from_pairs(&[
                ("route_tick", i),
                ("port1_polls", i),
                ("bus_cycles", (i + 1) * 571_236),
                ("bus_cycle_delta", 571_236),
                ("display_start_changed", i64::from(i >= 3)),
            ])
        })
        .collect()
}

#[test]
fn boot_repeats_are_excluded_but_late_repeat_fails() {
    let mut rows = route();
    assert!(analyze(&rows, 40, 30).unwrap().cadence_pass);
    rows[37].set("display_start_changed", 0);
    let report = analyze(&rows, 40, 30).unwrap();
    assert!(!report.cadence_pass);
    assert_eq!(report.missed_route_ticks, vec![37]);
}

#[test]
fn short_or_discontinuous_capture_cannot_pass() {
    let mut rows = route();
    assert!(analyze(&rows[..40], 40, 30)
        .unwrap_err()
        .message
        .contains("requested controller poll"));
    let cycles = rows[35].get("bus_cycles");
    rows[35].set("bus_cycles", cycles + 1);
    assert!(analyze(&rows, 40, 30)
        .unwrap_err()
        .message
        .contains("discontinuous"));
}

#[test]
fn multiple_vblanks_during_one_poll_are_not_hidden() {
    let mut rows = route();
    let polls = rows[34].get("port1_polls");
    rows[35].set("port1_polls", polls);
    rows[35].set("display_start_changed", 0);
    assert_eq!(analyze(&rows, 40, 30).unwrap().missed_display_flips, 1);
}
