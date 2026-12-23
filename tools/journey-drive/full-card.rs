//! Exercise the US save menu using disposable copies of the manual-save-reload fixture.
use std::{env, fs, io, path::PathBuf, process::Command};

const BLOCK: usize = 8192;
const FRAME: usize = 128;

// Select Options and change the audio balance so a replacement changes the save.
const OPEN: &str = "at 235
press cross
at 934
press start
at 975
press down
at 1005
press down
at 1055
press cross
at 1175
press down
at 1235
press down
at 1295
press down
at 1355
press cross
at 1495
press right
at 1555
press cross
at 1695
press down
at 1755
press cross
wait 240
shot picker
press cross
wait 80
shot name
";

fn main() -> io::Result<()> {
    let [driver, cue, map, seed, out]: [PathBuf; 5] = env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>()
        .try_into()
        .expect("full-card DRIVER CUE MAP MANUAL_SAVE_CARD NEW_OUTPUT_DIRECTORY");
    let seed = fs::read(seed)?;
    assert_eq!(seed.len(), 16 * BLOCK);
    assert_eq!(&seed[FRAME + 10..FRAME + 26], b"BESLES-99999WOA\0");
    assert_eq!(seed[FRAME], 0x51);
    fs::create_dir(&out)?;
    for case in ["foreign", "cancel", "rename", "replace"] {
        let dir = out.join(case);
        fs::create_dir(&dir)?;
        let mut before = seed.clone();
        // Each synthetic file gets one allocated directory entry and one data block.
        let first = if case == "foreign" { 1 } else { 2 };
        for block in first..16 {
            let frame = &mut before[block * FRAME..][..FRAME];
            frame.copy_from_slice(&seed[FRAME..2 * FRAME]);
            frame[10..30].fill(0);
            let name = format!("BESLES-00000TEST{block:02}");
            frame[10..10 + name.len()].copy_from_slice(name.as_bytes());
            frame[127] = frame[..127].iter().fold(0, |a, b| a ^ b);
            before[block * BLOCK..][..BLOCK].copy_from_slice(&seed[BLOCK..2 * BLOCK]);
        }
        let mut steps = OPEN.to_owned();
        if case != "foreign" {
            if case == "rename" {
                steps.push_str("press cross\nwait 56\n"); // A -> AA
            }
            steps.push_str("press left\nwait 56\npress cross\nwait 80\nshot confirm\n");
            steps.push_str(if case == "cancel" {
                "press triangle\n"
            } else {
                "press cross\n"
            });
            steps.push_str("wait 350\nshot result\n");
        }
        fs::write(dir.join("input.mcd"), &before)?;
        fs::write(dir.join("test.script"), steps)?;
        let status = Command::new(&driver)
            .arg("--cue")
            .arg(&cue)
            .arg("--map")
            .arg(&map)
            .arg("--out")
            .arg(&dir)
            .arg("--script")
            .arg(dir.join("test.script"))
            .arg("--card-in")
            .arg(dir.join("input.mcd"))
            .arg("--card-out")
            .arg(dir.join("output.mcd"))
            .status()?;
        assert!(status.success(), "{case} failed to run");
        let after = fs::read(dir.join("output.mcd"))?;
        if case == "replace" {
            assert!(
                before[BLOCK..2 * BLOCK] != after[BLOCK..2 * BLOCK],
                "no replacement"
            );
            before[BLOCK..2 * BLOCK].copy_from_slice(&after[BLOCK..2 * BLOCK]);
        }
        assert!(before == after, "{case} changed unexpected card bytes");
        println!("PASS {case}");
    }
    Ok(())
}
