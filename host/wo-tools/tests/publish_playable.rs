//! Library packaging must retain CUE references and native audio pregaps
//! (test_publish_playable.py).

use std::fs;
use std::path::PathBuf;

use wo_tools::build::{cue_references, music_tracks, publish_playable};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wo-tools-test-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

#[test]
fn library_contains_exe_data_and_audio() {
    let root = scratch("library");
    let source = root.join("build");
    fs::create_dir(&source).unwrap();
    let exe = source.join("wipeout-psx.exe");
    fs::write(&exe, b"guest").unwrap();
    fs::write(exe.with_extension("bin"), b"data").unwrap();
    let audio = root.join("original music.bin");
    fs::write(&audio, b"music".repeat(4)).unwrap();
    fs::write(
        exe.with_extension("cue"),
        format!(
            "FILE \"wipeout-psx.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n\
             FILE \"{}\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n",
            audio.display()
        ),
    )
    .unwrap();
    let library = root.join("Downloads").join("ps1 games");
    let cue = publish_playable(&exe, &library).unwrap();
    // A repeated build leaves a usable complete library too.
    publish_playable(&exe, &library).unwrap();
    let text = fs::read_to_string(&cue).unwrap();
    let references = cue_references(&text);
    assert_eq!(
        references,
        vec!["WipEout PSoXide.bin", "WipEout PSoXide (Music 02).bin"]
    );
    let contents: Vec<Vec<u8>> = references
        .iter()
        .map(|name| fs::read(library.join(name)).unwrap())
        .collect();
    assert_eq!(contents, vec![b"data".to_vec(), fs::read(&audio).unwrap()]);
    assert_eq!(
        fs::read(library.join("WipEout PSoXide.exe")).unwrap(),
        b"guest"
    );
    assert!(text.contains("INDEX 00 00:00:00\n    INDEX 01 00:02:00"));
    let leftovers: Vec<_> = fs::read_dir(&library)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "tmp"))
        .collect();
    assert!(leftovers.is_empty());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn unexpected_data_reference_does_not_replace_library() {
    let root = scratch("unexpected");
    let exe = root.join("wipeout-psx.exe");
    fs::write(exe.with_extension("cue"), "FILE \"unrelated.bin\" BINARY\n").unwrap();
    assert!(publish_playable(&exe, &root.join("library")).is_err());
    assert!(!root.join("library").exists());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn music_reader_requires_pregap() {
    let root = scratch("music");
    let cue = root.join("source.cue");
    fs::write(root.join("audio.bin"), vec![0u8; 2352 * 151]).unwrap();
    fs::write(
        &cue,
        "FILE \"audio.bin\" BINARY\n TRACK 02 AUDIO\n INDEX 00 00:00:00\n INDEX 01 00:02:00\n",
    )
    .unwrap();
    assert_eq!(music_tracks(&cue).unwrap().len(), 1);
    fs::write(
        &cue,
        "FILE \"audio.bin\" BINARY\n TRACK 02 AUDIO\n INDEX 01 00:00:00\n",
    )
    .unwrap();
    assert!(music_tracks(&cue).is_err());
    fs::remove_dir_all(&root).unwrap();
}
