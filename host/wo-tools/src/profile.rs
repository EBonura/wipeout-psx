//! `wo-tools profile`: build and capture a bounded track fly-through using
//! PSoXide telemetry.
//!
//! ```text
//! cargo wo profile --out captures/baseline
//! cargo wo profile --out captures/baseline-legacy --dma-model legacy --no-build
//! ```
//!
//! The output directory must be new. Normal build/ images are never
//! overwritten.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::args::Parser;
use crate::csv::{self, read_int_table, Row};
use crate::json::{self, Value};
use crate::util::{
    self, arg, copy2, digest, ensure, read_text, resolve, run_logged, true_div, write, Error,
    Result,
};

/// The PS1 CPU clock.
pub const CLOCK_HZ: i128 = 33_868_800;

/// `statistics.mean` of integers: an integer when the mean is whole, else
/// the correctly rounded float.
pub fn mean(values: impl IntoIterator<Item = i128>) -> Value {
    let (mut sum, mut count) = (0i128, 0i128);
    for value in values {
        sum += value;
        count += 1;
    }
    assert!(count > 0, "mean of no values");
    if sum % count == 0 {
        Value::Int(sum / count)
    } else {
        Value::Float(true_div(sum, count))
    }
}

/// The measurement summary of a telemetry capture.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    /// Rows that are whole, drawn frames (the open final row excluded).
    pub complete_frames: usize,
    /// Leading complete frames skipped.
    pub warmup_frames: usize,
    /// Complete frames after the warm-up.
    pub measured_frames: usize,
    /// First and last measured guest frame.
    pub guest_frame_range: [i128; 2],
    /// Mean frame duration in CPU cycles.
    pub mean_frame_cycles: Value,
    /// Frames per second over the measured frames.
    pub mean_frame_rate: f64,
    /// Mean cycles of each stage the capture has.
    pub mean_stage_cycles: Vec<(String, Value)>,
    /// Mean update + render + OT submit (render contains its child stages).
    pub mean_cpu_work_cycles: Value,
    /// Frames whose packet arena overflowed.
    pub arena_overflow_frames: i128,
    /// VBlank slots the guest reported missing.
    pub missed_vblank_slots: i128,
    /// The largest update + render + OT submit.
    pub worst_cpu_work_cycles: i128,
    /// The longest frame.
    pub worst_frame_cycles: i128,
    /// Mean track surface packets.
    pub mean_track_quads: Value,
    /// Mean world commands.
    pub mean_scene_primitives: Value,
}

impl Summary {
    /// The summary as `summary.json` writes it.
    pub fn to_json(&self) -> Value {
        Value::object()
            .with("complete_frames", self.complete_frames)
            .with("warmup_frames", self.warmup_frames)
            .with("measured_frames", self.measured_frames)
            .with("guest_frame_range", self.guest_frame_range.to_vec())
            .with("mean_frame_cycles", self.mean_frame_cycles.clone())
            .with("mean_frame_rate", self.mean_frame_rate)
            .with(
                "mean_stage_cycles",
                Value::Object(self.mean_stage_cycles.clone()),
            )
            .with("mean_cpu_work_cycles", self.mean_cpu_work_cycles.clone())
            .with("arena_overflow_frames", self.arena_overflow_frames)
            .with("missed_vblank_slots", self.missed_vblank_slots)
            .with("worst_cpu_work_cycles", self.worst_cpu_work_cycles)
            .with("worst_frame_cycles", self.worst_frame_cycles)
            .with("mean_track_quads", self.mean_track_quads.clone())
            .with("mean_scene_primitives", self.mean_scene_primitives.clone())
    }
}

/// update + render + OT submit of one frame.
pub fn cpu_work(row: &Row) -> i128 {
    row.get("update") + row.get("render") + row.get("ot_submit")
}

/// Rows that are whole, drawn frames, without the open final row.
pub fn complete_frames(rows: &[Row]) -> Vec<&Row> {
    let open = rows.len().saturating_sub(1);
    rows[..open]
        .iter()
        .filter(|r| r.get("visual_frames") == 1 && r.get("render") > 0)
        .collect()
}

/// READY contributes markers before the first drawn race frame. Only this
/// prefix and the open final row may be absent from the measured frames.
fn check_markers(rows: &[Row], frames: i128) -> Result<()> {
    ensure(rows.len() as i128 == frames, || {
        format!("requested {frames} markers, captured {}. Check the step cap", rows.len())
    })?;
    let mut racing = false;
    for (index, row) in rows.iter().enumerate() {
        ensure(row.get("guest_frame") == index as i128, || format!("marker gap at {index}"))?;
        if index + 1 < rows.len() {
            let drawn = row.get("visual_frames") == 1 && row.get("render") > 0;
            ensure(!racing || drawn, || format!("incomplete race frame at {index}"))?;
            racing |= drawn;
        }
    }
    ensure(racing, || "no race frames after READY".into())
}

/// Summarise a telemetry capture after `warmup` complete frames.
pub fn summarize(rows: &[Row], warmup: usize) -> Result<Summary> {
    // A frame_begin flushes its predecessor. finish() also writes the open
    // final frame, whose duration is truncated even if it submitted a draw.
    let complete = complete_frames(rows);
    ensure(complete.len() > warmup, || {
        "not enough complete telemetry frames; check the feature and step cap".into()
    })?;
    let measured = &complete[warmup..];
    let stages = [
        "update",
        "render",
        "present",
        "ot_submit",
        "frame_clear",
        "camera",
        "sky",
        "room",
        "model_instances",
        "player",
    ];
    let frame_cycles: i128 = measured.iter().map(|r| r.get("frame_cycles")).sum();
    Ok(Summary {
        complete_frames: complete.len(),
        warmup_frames: warmup,
        measured_frames: measured.len(),
        guest_frame_range: [
            measured[0].get("guest_frame"),
            measured[measured.len() - 1].get("guest_frame"),
        ],
        mean_frame_cycles: mean(measured.iter().map(|r| r.get("frame_cycles"))),
        mean_frame_rate: true_div(CLOCK_HZ * measured.len() as i128, frame_cycles),
        mean_stage_cycles: stages
            .iter()
            .filter(|key| measured[0].has(key))
            .map(|key| (key.to_string(), mean(measured.iter().map(|r| r.get(key)))))
            .collect(),
        // render contains its child stages; never sum both levels.
        mean_cpu_work_cycles: mean(measured.iter().map(|r| cpu_work(r))),
        arena_overflow_frames: measured
            .iter()
            .filter(|r| r.get("room_submit_primitive_overflows") != 0)
            .count() as i128,
        missed_vblank_slots: measured
            .iter()
            .map(|r| r.get_or("visual_deadline_misses", 0))
            .sum(),
        worst_cpu_work_cycles: measured.iter().map(|r| cpu_work(r)).max().unwrap_or(0),
        worst_frame_cycles: measured
            .iter()
            .map(|r| r.get("frame_cycles"))
            .max()
            .unwrap_or(0),
        mean_track_quads: mean(measured.iter().map(|r| r.get("room_surface_packets"))),
        mean_scene_primitives: mean(measured.iter().map(|r| r.get("world_commands"))),
    })
}

/// The frontend next to this checkout.
pub fn default_frontend(root: &Path) -> PathBuf {
    root.parent()
        .unwrap_or(Path::new(".."))
        .join("PSoXide-emulator/target/release/frontend")
}

/// Copy a frozen image (`wipeout-psx.{exe,bin,cue,map}`) into `image`.
pub fn freeze_image(source: &Path, image: &Path) -> Result<()> {
    fs::create_dir(image)?;
    for suffix in [".exe", ".bin", ".cue", ".map"] {
        let file = source.join(format!("wipeout-psx{suffix}"));
        copy2(&file, &image.join(file.file_name().unwrap()))?;
    }
    Ok(())
}

/// `{relative path: sha256}` of `files` under `root`.
pub fn source_hashes(root: &Path, files: &[PathBuf]) -> Result<Value> {
    let mut hashes = Value::object();
    for file in files {
        let relative = file.strip_prefix(root).unwrap_or(file);
        hashes.set(&relative.display().to_string(), digest(file)?);
    }
    Ok(hashes)
}

/// The `*.rs` files under `root/folder` in Python's rglob order, skipping
/// any path with a `target` component.
pub fn rust_sources(root: &Path, folder: &str) -> Result<Vec<PathBuf>> {
    Ok(util::py_rglob(&root.join(folder), Some(".rs"))?
        .into_iter()
        .filter(|p| !p.components().any(|c| c.as_os_str() == "target"))
        .collect())
}

/// The new, empty output directory (`mkdir -p`, but it must not exist).
pub fn new_out(out: &Path) -> Result<PathBuf> {
    let out = resolve(out);
    if out.exists() {
        return Err(Error::new(format!(
            "[Errno 17] File exists: '{}'",
            out.display()
        )));
    }
    fs::create_dir_all(&out)?;
    Ok(out)
}

/// This tool's executable, for running its own `build` as a child.
pub fn self_exe() -> Result<PathBuf> {
    Ok(std::env::current_exe()?)
}

/// `wo-tools profile`.
pub fn main(argv: &[String]) -> Result<()> {
    let root = util::root();
    let parser = Parser::new("wo-tools profile", "Build and capture a bounded track fly-through using PSoXide telemetry.\n\nThe output directory must be new. Normal build/ images are never overwritten.")
        .value("--out", "new capture directory")
        .value("--frontend", "PSoXide frontend (default: ../PSoXide-emulator/target/release/frontend)")
        .value("--frames", "frame markers to capture (default 600)")
        .value("--steps", "emulator step cap (default 4000000000)")
        .value("--warmup", "complete frames skipped (default 30)")
        .value("--track", "unused; kept for older command lines (default 02)")
        .value("--dma-model", "fifo (default) pacing, or the old word-count DMA (legacy) for comparison")
        .value("--benchmark-section", "fixed camera at section N, no timing HUD")
        .value("--features", "additional Cargo features, comma-separated")
        .flag("--no-screenshots", "omit periodic images; retain the final display")
        .value("--image-source", "frozen image directory, requires --no-build")
        .flag("--no-build", "capture the existing telemetry image; --track is ignored");
    let args = parser.parse(argv)?;
    let out = parser.required(&args, "--out")?;
    let frontend = args
        .value("--frontend")
        .map_or_else(|| default_frontend(&root), PathBuf::from);
    let frames = parser.int(&args, "--frames")?.unwrap_or(600);
    let steps = parser.int(&args, "--steps")?.unwrap_or(4_000_000_000);
    let warmup = parser.int(&args, "--warmup")?.unwrap_or(30);
    let dma_model = args.value("--dma-model").unwrap_or("fifo").to_string();
    if dma_model != "fifo" && dma_model != "legacy" {
        return Err(parser.error(format!(
            "argument --dma-model: invalid choice: '{dma_model}' (choose from 'fifo', 'legacy')"
        )));
    }
    let benchmark_section = parser.int(&args, "--benchmark-section")?;
    let features = args.value("--features").unwrap_or("").to_string();
    let image_source = args.value("--image-source").map(PathBuf::from);
    let no_build = args.flag("--no-build");
    if image_source.is_some() && !no_build {
        return Err(parser.error("--image-source requires --no-build"));
    }
    if no_build && (benchmark_section.is_some() || !features.is_empty()) {
        return Err(parser.error(
            "--no-build cannot apply --benchmark-section or --features; select them when building",
        ));
    }
    if warmup < 0 || frames <= warmup + 1 || steps <= 0 {
        return Err(parser.error("need positive steps and frames > warmup + 1 >= 1"));
    }
    let out = new_out(Path::new(&out))?;
    if !no_build {
        let mut command = vec![
            arg(self_exe()?),
            arg("build"),
            arg("--telemetry"),
            arg("--features"),
            arg(&features),
        ];
        if let Some(section) = benchmark_section {
            command.extend([arg("--benchmark-section"), arg(section.to_string())]);
        }
        run_logged(&command, Some(&root), None, &out.join("build.log"))?;
    }
    let image = out.join("image");
    freeze_image(
        &image_source.unwrap_or_else(|| root.join("build/telemetry")),
        &image,
    )?;
    let exe = image.join("wipeout-psx.exe");
    let cue = exe.with_extension("cue");
    let mut cmd: Vec<String> = vec![
        resolve(&frontend).display().to_string(),
        "launch".into(),
        "--path".into(),
        cue.display().to_string(),
        "--steps".into(),
        steps.to_string(),
        "--guest-frames".into(),
        frames.to_string(),
        "--press".into(),
        crate::pgo_refresh::telemetry_press(),
    ];
    for (flag, name) in [
        ("profile-log", "profile.csv"),
        ("counter-log", "counters.csv"),
        ("route-log", "route.csv"),
        ("gpu-frame-stats-log", "gpu.csv"),
        ("cpu-cycle-profile-log", "cpu.csv"),
        ("dump-display", "final.ppm"),
    ] {
        cmd.push(format!("--{flag}"));
        cmd.push(out.join(name).display().to_string());
    }
    if !args.flag("--no-screenshots") {
        cmd.extend([
            "--route-screenshot-dir".into(),
            out.join("shots").display().to_string(),
        ]);
        cmd.extend(["--route-screenshot-interval".into(), "240".into()]);
    }
    cmd.push("--dump-guest-profile".into());
    let mut env = util::environ();
    env.insert(
        arg("PSOXIDE_EXPERIMENTAL_DMA_FIFO"),
        arg(if dma_model == "fifo" { "1" } else { "0" }),
    );
    let mut sources = Vec::new();
    for folder in [
        "game",
        "shared/wo-format",
        "host/wo-cook",
        "host/wo-tools/src",
    ] {
        sources.extend(rust_sources(&root, folder)?);
    }
    for file in [
        "Cargo.toml",
        "Cargo.lock",
        "game/Cargo.toml",
        "host/wo-cook/Cargo.toml",
        "host/wo-cook/Cargo.lock",
        "host/wo-tools/Cargo.toml",
        "host/wo-tools/Cargo.lock",
        "sdk.lock.json",
    ] {
        sources.push(root.join(file));
    }
    let mut cooked = Value::object();
    if let Ok(entries) = fs::read_dir(root.join("data")) {
        for entry in entries {
            let path = entry?.path();
            if path.is_file() {
                cooked.set(&path.file_name().unwrap().to_string_lossy(), digest(&path)?);
            }
        }
    }
    let metadata = Value::object()
        .with("command", cmd.clone())
        .with("dma_model", dma_model.as_str())
        .with("exe_sha256", digest(&exe)?)
        .with("disc_sha256", digest(&cue.with_extension("bin"))?)
        .with("frontend_sha256", digest(&frontend)?)
        .with("sdk", json::parse(&read_text(&root.join("sdk.lock.json"))?)?)
        .with("source_sha256_at_capture", source_hashes(&root, &sources)?)
        .with("cooked_sha256_at_capture", cooked)
        .with("note", "Source hashes describe the checkout, not proof of an existing --no-build image provenance.");
    write(&out.join("capture.json"), metadata.pretty() + "\n")?;
    println!("Capturing {frames} frame markers to {}", out.display());
    let command: Vec<_> = cmd.iter().map(arg).collect();
    run_logged(&command, Some(&root), Some(&env), &out.join("emulator.log"))?;

    let rows = read_int_table(&out.join("profile.csv"))?;
    check_markers(&rows, frames)?;
    let summary = summarize(&rows, warmup as usize)?;
    let ends: Vec<&Row> = rows
        .iter()
        .filter(|r| summary.guest_frame_range.contains(&r.get("guest_frame")))
        .collect();
    let [first, last] = ends.as_slice() else {
        return Err(Error::new(format!(
            "too many values to unpack (expected 2, got {})",
            ends.len()
        )));
    };
    let (start, end) = (first.get("start_bus_cycles"), last.get("end_bus_cycles"));
    // Keep only whole route intervals inside the measured guest-frame span.
    let mut route: Vec<(i128, Row)> = Vec::new();
    for r in read_int_table(&out.join("route.csv"))? {
        if r.get("bus_cycles") - r.get("bus_cycle_delta") >= start && r.get("bus_cycles") <= end {
            let tick = r.get("route_tick");
            match route.iter_mut().find(|(t, _)| *t == tick) {
                Some(entry) => entry.1 = r,
                None => route.push((tick, r)),
            }
        }
    }
    let ticks: HashSet<i128> = route.iter().map(|(t, _)| *t).collect();
    let gpu_cycles: i128 = read_int_table(&out.join("gpu.csv"))?
        .iter()
        .filter(|r| ticks.contains(&r.get("route_tick")))
        .map(|r| r.get("gpu_cycles"))
        .sum();
    let bus_cycles: i128 = route.iter().map(|(_, r)| r.get("bus_cycle_delta")).sum();
    let mut summary_json = summary.to_json();
    summary_json.set(
        "gpu_busy_fraction",
        if bus_cycles != 0 {
            Value::Float(true_div(gpu_cycles, bus_cycles))
        } else {
            Value::Null
        },
    );
    let (first_frame, last_frame) = (first.get("guest_frame"), last.get("guest_frame"));
    let mut table = csv::line(rows[0].columns());
    for r in &rows[..rows.len() - 1] {
        let frame = r.get("guest_frame");
        if first_frame <= frame
            && frame <= last_frame
            && r.get("visual_frames") == 1
            && r.get("render") > 0
        {
            table += &csv::line(&r.values().iter().map(i128::to_string).collect::<Vec<_>>());
        }
    }
    write(&out.join("measured-profile.csv"), table)?;
    write(&out.join("summary.json"), summary_json.pretty() + "\n")?;
    println!("{}", summary_json.pretty());
    Ok(())
}

#[cfg(test)]
mod marker_tests {
    use super::*;

    #[test]
    fn ready_is_allowed_only_before_the_race() {
        let row = |i, draw| Row::from_pairs(&[("guest_frame", i), ("visual_frames", draw), ("render", draw)]);
        let valid = [row(0, 0), row(1, 1), row(2, 1), row(3, 0)];
        assert!(check_markers(&valid, 4).is_ok());
        assert!(check_markers(&valid, 5).is_err());
        assert!(check_markers(&[row(0, 0), row(1, 0)], 2).is_err());
        assert!(check_markers(&[row(0, 1), row(1, 0), row(2, 0)], 3).is_err());
        assert!(check_markers(&[row(0, 1), row(2, 1)], 2).is_err());
    }
}
