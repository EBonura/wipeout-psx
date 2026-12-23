//! test_survey_tracks.py.

use std::fs;

use wo_tools::json;
use wo_tools::survey_tracks::{archive, archive_with, plan, read_tar_gz, Plan, Section};
use wo_tools::util::sha256_hex;

fn section(x: i128, next: i128, prev: i128, junction: i128, flags: i128) -> Section {
    [x, 0, 0, next, prev, junction, flags, 0, 0, 0, 0, 0, 0]
}

fn plain(x: i128, next: i128, prev: i128) -> Section {
    section(x, next, prev, 65535, 0)
}

/// A scratch directory under the target dir, fresh for each test.
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("wo-tools-test-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn integer_lap_and_padding() {
    let route = plan(&[plain(0, 1, 2), plain(120, 2, 0), plain(240, 0, 1)], false).unwrap();
    assert_eq!(
        route,
        Plan {
            lap_ticks: 4,
            frames: 104,
            sections: vec![0, 1, 2]
        }
    );
}

#[test]
fn branch_entry_uses_authored_previous() {
    let sections = [
        section(0, 1, 2, 3, 0),
        section(120, 2, 0, 3, 0),
        section(240, 0, 4, 4, 0),
        section(150, 4, 1, 65535, 48),
        section(200, 2, 3, 65535, 40),
    ];
    assert_eq!(plan(&sections, false).unwrap().sections, vec![0, 1, 2]);
    assert_eq!(plan(&sections, true).unwrap().sections, vec![0, 1, 3, 4, 2]);
}

#[test]
fn rejects_nonreturning_cycle() {
    let error = plan(&[plain(0, 1, 0), plain(120, 1, 0)], false).unwrap_err();
    assert!(error.message.contains("return"));
}

#[test]
fn fractional_steps_require_more_than_distance_divided_by_speed() {
    let sections = [plain(0, 1, 1), plain(1001, 0, 0)];
    assert_eq!(plan(&sections, false).unwrap().lap_ticks, 17);
}

#[test]
fn roundtrip_keeps_summary_and_hashes_raw_files() {
    let root = scratch("roundtrip");
    fs::write(root.join("profile.csv"), b"important evidence\n").unwrap();
    fs::write(root.join("summary.json"), "{}").unwrap();
    archive(&root).unwrap();
    assert!(!root.join("profile.csv").exists());
    assert!(root.join("summary.json").exists());
    let raw = read_tar_gz(&root.join("evidence.tar.gz"))
        .unwrap()
        .remove("profile.csv")
        .unwrap();
    let hashes =
        json::parse(&fs::read_to_string(root.join("evidence-sha256.json")).unwrap()).unwrap();
    assert_eq!(
        hashes.get("profile.csv").unwrap().as_str(),
        Some(sha256_hex(&raw).as_str())
    );
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn failed_verification_preserves_original() {
    let root = scratch("corrupt");
    fs::write(root.join("profile.csv"), b"important evidence\n").unwrap();
    let error = archive_with(&root, &|_, _| Ok(b"corrupted".to_vec())).unwrap_err();
    assert!(error.message.contains("verification failed"));
    assert_eq!(
        fs::read(root.join("profile.csv")).unwrap(),
        b"important evidence\n"
    );
    fs::remove_dir_all(&root).unwrap();
}
