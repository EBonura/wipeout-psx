//! The standard journey and two fixed graphics routes, run serially.
//! Every failure remains a failure, including hardware comparison failures.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::args::Parser;
use crate::util::{arg, read_text, root, run, Error, Result};

/// Boot executable names of the reviewed retail discs, and the golden set
/// each region compares against (tests/golden/<set>/<journey>). The US set
/// is the shipping NTSC one; the European set is for the PAL comparison
/// profile. Frames depend on the disc's data and boot timeline, so one set
/// cannot serve both.
const REGIONS: [(&str, &str); 2] = [("SCUS_943.01", "us"), ("SCES_000.10", "eu")];

/// The golden set of the source disc the build remembers (`.wopsx/disc.txt`):
/// its boot executable is named in SYSTEM.CNF and the directory, near the
/// start of the first data track.
fn region_of_remembered_disc(root: &Path) -> Result<&'static str> {
    let cue = PathBuf::from(read_text(&root.join(".wopsx/disc.txt"))?.trim());
    let text = read_text(&cue)?;
    let first = text
        .lines()
        .find_map(|line| {
            let rest = line.trim().strip_prefix("FILE")?;
            let (name, _) = rest.trim().strip_prefix('"')?.split_once('"')?;
            Some(name.to_string())
        })
        .ok_or_else(|| Error::new(format!("{} names no track file", cue.display())))?;
    let track = cue.parent().unwrap_or(Path::new("")).join(first);
    let mut head = Vec::new();
    File::open(&track)?.take(1 << 20).read_to_end(&mut head)?;
    for (exe, set) in REGIONS {
        if head.windows(exe.len()).any(|w| w == exe.as_bytes()) {
            return Ok(set);
        }
    }
    Err(Error::new(format!(
        "{} boots neither SCUS_943.01 nor SCES_000.10; pass --goldens us or eu",
        track.display()
    )))
}

pub fn main(argv: &[String]) -> Result<()> {
    let parser = Parser::new(
        "wo-tools test",
        "Run the standard WipEout journey and reviewed CPU graphics goldens; retain the full CPU1/HW1/HW3 matrix.",
    )
    .value("--gate", "psoxide-gate executable for the emulator revision under test")
    .value("--disc", "built port disc; defaults to build/wipeout-psx.cue")
    .value("--out", "report parent; defaults to build/test")
    .value("--goldens", "golden set, us (NTSC, shipping) or eu (PAL comparison); defaults to the region of the remembered source disc");
    let args = parser.parse(argv)?;
    // The emulator stops at any list node over the GPU's 16-word FIFO. A
    // console loses words from such a node (PRESS START drew as "RT" and the
    // title froze), and the emulator draws it whole, so nothing else notices.
    std::env::set_var("PSOXIDE_CHECK_GPU_LL_FIFO", "1");
    let gate = args
        .value("--gate")
        .ok_or_else(|| parser.error("--gate is required"))?;
    let root = root();
    let disc = args
        .value("--disc")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("build/wipeout-psx.cue"));
    let out = args
        .value("--out")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("build/test"));
    let set = match args.value("--goldens") {
        Some(given) => REGIONS
            .iter()
            .map(|(_, set)| *set)
            .find(|set| *set == given)
            .ok_or_else(|| parser.error(format!("--goldens: '{given}' is not us or eu")))?,
        None => region_of_remembered_disc(&root)?,
    };
    println!("golden set: tests/golden/{set}");
    let mut failed = Vec::new();
    // The race frames are exact only on the gate build (game feature `gatelock`, built with
    // `cargo wo build --features gatelock` into build/gatelock): its race loops present one
    // frame per simulation step on a fixed grid, so a frame does not depend on how fast the
    // build renders. Everything else runs on the shipping disc.
    let gate_disc = root.join("build/gatelock/wipeout-psx.cue");
    for (name, file, goldens, on_gate_disc) in [
        ("journey", "journey.toml", "wipeout", false),
        (
            "graphics",
            "graphics-regression.toml",
            "wipeout-graphics-regression",
            false,
        ),
        ("menus", "graphics-menus.toml", "wipeout-graphics-menus", false),
        ("gate-journey", "gatelock-journey.toml", "wipeout-gatelock", true),
        (
            "gate-graphics",
            "gatelock-graphics.toml",
            "wipeout-graphics-gatelock",
            true,
        ),
    ] {
        let command = [
            arg(gate),
            arg("run"),
            arg(root.join("tests").join(file)),
            arg("--disc"),
            arg(if on_gate_disc { &gate_disc } else { &disc }),
            arg("--strict"),
            arg("--scales"),
            arg("1,3"),
            arg("--golden-dir"),
            arg(root.join("tests/golden").join(set).join(goldens)),
            arg("--out"),
            arg(out.join(name)),
        ];
        if let Err(error) = run(&command, Some(&root), None) {
            eprintln!("{name}: {error}");
            failed.push(name);
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(Error::new(format!("failed routes: {}", failed.join(", "))))
    }
}
