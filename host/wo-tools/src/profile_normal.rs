//! `wo-tools profile-normal`: capture the normal image and independently
//! check actual display cadence.

use std::path::{Path, PathBuf};

use crate::args::Parser;
use crate::csv::{read_int_table, Row};
use crate::json::{self, Value};
use crate::profile::{
    default_frontend, freeze_image, new_out, rust_sources, self_exe, source_hashes, CLOCK_HZ,
};
use crate::util::{
    self, arg, digest, ensure, read_text, resolve, run_logged, true_div, write, Error, Result,
};

/// The cadence report of a normal-build capture.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// Controller polls captured.
    pub controller_polls: i128,
    /// Polls skipped at the start.
    pub warmup_polls: i128,
    /// VBlank intervals measured.
    pub display_intervals: usize,
    /// VBlanks that showed no new framebuffer.
    pub missed_display_flips: usize,
    /// Their route ticks.
    pub missed_route_ticks: Vec<i128>,
    /// Fresh frames per second.
    pub fresh_display_rate: f64,
    /// True when no VBlank repeated a framebuffer.
    pub cadence_pass: bool,
}

impl Report {
    /// The report as `summary.json` writes it.
    pub fn to_json(&self) -> Value {
        Value::object()
            .with("controller_polls", self.controller_polls)
            .with("warmup_polls", self.warmup_polls)
            .with("display_intervals", self.display_intervals)
            .with("missed_display_flips", self.missed_display_flips)
            .with("missed_route_ticks", self.missed_route_ticks.clone())
            .with("fresh_display_rate", self.fresh_display_rate)
            .with("cadence_pass", self.cadence_pass)
    }
}

/// Check the route log between controller polls `warmup` and `polls`.
pub fn analyze(route: &[Row], polls: i128, warmup: i128) -> Result<Report> {
    ensure(polls > warmup && warmup >= 1, || {
        "need controller polls after positive warm-up".into()
    })?;
    ensure(
        route.last().is_some_and(|r| r.get("port1_polls") == polls),
        || "capture did not reach the requested controller poll".into(),
    )?;
    let measured: Vec<&Row> = route
        .iter()
        .filter(|r| (warmup..=polls).contains(&r.get("port1_polls")))
        .collect();
    ensure(measured.len() as i128 >= polls - warmup, || {
        "missing display intervals".into()
    })?;
    let gap = measured.iter().any(|r| r.get("bus_cycle_delta") <= 0)
        || measured.windows(2).any(|w| {
            w[1].get("route_tick") != w[0].get("route_tick") + 1
                || w[1].get("bus_cycles") - w[1].get("bus_cycle_delta") != w[0].get("bus_cycles")
        });
    ensure(!gap, || "discontinuous display intervals".into())?;
    let missed: Vec<i128> = measured
        .iter()
        .filter(|r| r.get("display_start_changed") != 1)
        .map(|r| r.get("route_tick"))
        .collect();
    let cycles: i128 = measured.iter().map(|r| r.get("bus_cycle_delta")).sum();
    Ok(Report {
        controller_polls: polls,
        warmup_polls: warmup,
        display_intervals: measured.len(),
        missed_display_flips: missed.len(),
        fresh_display_rate: true_div(CLOCK_HZ * (measured.len() - missed.len()) as i128, cycles),
        cadence_pass: missed.is_empty(),
        missed_route_ticks: missed,
    })
}

/// `wo-tools profile-normal`.
pub fn main(argv: &[String]) -> Result<()> {
    let root = util::root();
    let parser = Parser::new(
        "wo-tools profile-normal",
        "Capture the normal image and independently check actual display cadence.",
    )
    .value("--out", "new capture directory")
    .value("--track", "passed to the build (default 02)")
    .value("--polls", "controller polls to capture (default 9000)")
    .value("--warmup", "polls skipped (default 30)")
    .value("--steps", "emulator step cap (default 8000000000)")
    .flag("--no-build", "capture the existing normal image")
    .value(
        "--image-source",
        "frozen image directory, requires --no-build",
    )
    .value(
        "--frontend",
        "PSoXide frontend (default: ../PSoXide-emulator/target/release/frontend)",
    );
    let args = parser.parse(argv)?;
    let out = parser.required(&args, "--out")?;
    let track = args.value("--track").unwrap_or("02").to_string();
    let polls = parser.int(&args, "--polls")?.unwrap_or(9000);
    let warmup = parser.int(&args, "--warmup")?.unwrap_or(30);
    let steps = parser.int(&args, "--steps")?.unwrap_or(8_000_000_000);
    let no_build = args.flag("--no-build");
    let image_source = args.value("--image-source").map(PathBuf::from);
    let frontend = args
        .value("--frontend")
        .map_or_else(|| default_frontend(&root), PathBuf::from);
    if image_source.is_some() && !no_build {
        return Err(parser.error("--image-source requires --no-build"));
    }
    if polls <= warmup || warmup < 1 || steps <= 0 {
        return Err(parser.error("need positive steps and polls > warmup >= 1"));
    }
    let out = new_out(Path::new(&out))?;
    if !no_build {
        let command = [
            arg(self_exe()?),
            arg("build"),
            arg("--track"),
            arg(&track),
            arg("--features"),
            arg(""),
        ];
        run_logged(&command, Some(&root), None, &out.join("build.log"))?;
    }
    let image = out.join("image");
    freeze_image(&image_source.unwrap_or_else(|| root.join("build")), &image)?;
    let cmd: Vec<String> = vec![
        resolve(&frontend).display().to_string(),
        "launch".into(),
        "--path".into(),
        image.join("wipeout-psx.cue").display().to_string(),
        "--steps".into(),
        steps.to_string(),
        "--stop-at-poll".into(),
        polls.to_string(),
        "--route-log".into(),
        out.join("route.csv").display().to_string(),
        "--dump-display".into(),
        out.join("final.ppm").display().to_string(),
        "--dump-guest-profile".into(),
    ];
    let mut sources = util::py_rglob(&root.join("game"), Some(".rs"))?;
    sources.extend(rust_sources(&root, "host/wo-tools/src")?);
    for file in [
        "Cargo.toml",
        "Cargo.lock",
        "game/Cargo.toml",
        "host/wo-tools/Cargo.toml",
        "host/wo-tools/Cargo.lock",
        "sdk.lock.json",
    ] {
        sources.push(root.join(file));
    }
    let metadata = Value::object()
        .with("command", cmd.clone())
        .with("dma_model", "fifo")
        .with("exe_sha256", digest(&image.join("wipeout-psx.exe"))?)
        .with("frontend_sha256", digest(&frontend)?)
        .with("sdk", json::parse(&read_text(&root.join("sdk.lock.json"))?)?)
        .with("source_sha256_at_capture", source_hashes(&root, &sources)?)
        .with("note", "Source hashes describe the checkout; frozen image provenance requires its build record.");
    write(&out.join("capture.json"), metadata.pretty() + "\n")?;
    println!("Capturing {polls} controller polls to {}", out.display());
    let mut env = util::environ();
    env.insert(arg("PSOXIDE_EXPERIMENTAL_DMA_FIFO"), arg("1"));
    let command: Vec<_> = cmd.iter().map(arg).collect();
    run_logged(&command, Some(&root), Some(&env), &out.join("emulator.log"))?;
    if !read_text(&out.join("emulator.log"))?.contains("guest_profile=empty") {
        return Err(Error::new(
            "normal-build check requires an uninstrumented image",
        ));
    }
    let report = analyze(&read_int_table(&out.join("route.csv"))?, polls, warmup)?;
    write(&out.join("summary.json"), report.to_json().pretty() + "\n")?;
    println!("{}", report.to_json().pretty());
    if !report.cadence_pass {
        return Err(Error {
            message: String::new(),
            status: 1,
        });
    }
    Ok(())
}
