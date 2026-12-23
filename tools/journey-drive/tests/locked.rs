#[path = "../src/locked/trace.rs"]
mod trace;
use trace::*;
const HEADER: &str = "tick,section,lap,flipped\n";
const TAPE: &str = "0000\n0200\n0280\n0220\n";
fn pilot() -> Pilot {
    Pilot::parse(TAPE, &format!("{HEADER}2,1,0,1\n3,2,0,0\n4,2,0,1\n")).unwrap()
}
fn frame(hash: u64) -> Frame {
    Frame {
        image: (320, 240, hash),
        flip: true,
        polls: 1,
    }
}

#[test]
fn malformed_pilot_fails_without_skipping_words_or_clipping_the_interval() {
    for wrong in [
        "",
        "1,1,0,1\n",
        "4,1,0,2\n",
        "4,1,0,1,0\n",
        "5,1,0,1\n",
        "2,1,0,1\n4,1,0,1\n",
        "4,1,0,1\n4,1,0,1\n",
    ] {
        assert!(
            Pilot::parse(TAPE, &format!("{HEADER}{wrong}")).is_err(),
            "{wrong}"
        );
    }
    for wrong in ["123", "zzzz", "+100", "", "00000"] {
        let tape = TAPE.replace("0280", wrong);
        assert!(Pilot::parse(&tape, &format!("{HEADER}4,1,0,1\n")).is_err());
    }
}

#[test]
fn either_trace_or_both_ending_early_fails() {
    let f = [frame(3); 4];
    for (a, b) in [(2, 3), (3, 2), (2, 2), (4, 3), (3, 4)] {
        assert!(compare(&pilot(), &f[..a], &f[..b]).is_err());
    }
}

#[test]
fn masks_are_one_based_and_shifted_images_do_not_count_as_exact() {
    let a = [frame(1), frame(2), frame(3)];
    let b = [frame(1), frame(3), frame(4)];
    let (csv, s) = compare(&pilot(), &a, &b).unwrap();
    assert!(csv.lines().nth(1).unwrap().starts_with("2,0200,"));
    assert!(csv.lines().last().unwrap().starts_with("4,0220,"));
    assert!(s.contains("exact=1 off_by_one=1 first_mismatch=3 longest_mismatch=2"));
    assert!(compare(&pilot(), &a, &a)
        .unwrap()
        .1
        .contains("exact=3 off_by_one=0 first_mismatch=none"));
}

#[test]
fn longest_repeat_counts_adjacent_held_ticks() {
    let hold = Frame {
        flip: false,
        ..frame(1)
    };
    assert!(stats(&[hold, hold, frame(2), hold]).contains("repeats=3 longest=2 fps=14.822"));
}

#[test]
fn detects_a_local_regression_even_if_total_repeats_are_unchanged() {
    let f = frame(1);
    let h = Frame { flip: false, ..f };
    let mut report = String::new();
    append_window(&mut report, 10, 2, &[h, h, f, h, f], &[h, f, f, h, h]);
    assert_eq!(
        report,
        "window=2 trial_repeats=2 first=13 extra_repeats=1 extra_first=13\n"
    );
}

#[test]
fn reports_first_tie_without_inventing_a_regression_or_short_window() {
    let mut report = String::new();
    let held = [Frame {
        flip: false,
        ..frame(1)
    }; 3];
    for width in [0, 2, 3, 4] {
        append_window(&mut report, 99, width, &held, &held);
    }
    assert_eq!(report, "window=2 trial_repeats=2 first=99 extra_repeats=0 extra_first=none\nwindow=3 trial_repeats=3 first=99 extra_repeats=0 extra_first=none\n");
}
