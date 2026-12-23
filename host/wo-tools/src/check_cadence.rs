//! `wo-tools check-cadence`: require one actual display flip per VBlank
//! over a complete telemetry capture.

use std::path::Path;

use crate::args::Parser;
use crate::csv::{read_int_table, Row};
use crate::json::Value;
use crate::profile::{summarize, CLOCK_HZ};
use crate::util::{true_div, Error, Result};

/// Check a telemetry capture of `frames` frame markers.
pub fn check(profile: &[Row], route: &[Row], frames: i128, warmup: i128) -> Result<Value> {
    if warmup < 0 || frames <= warmup + 1 {
        return Err(Error::new("need complete frames after nonnegative warm-up"));
    }
    let summary = summarize(profile, warmup as usize)?;
    if summary.complete_frames as i128 != frames - 1 {
        return Err(Error::new(
            "capture did not reach the requested frame count",
        ));
    }
    if summary.arena_overflow_frames != 0 || summary.missed_vblank_slots != 0 {
        return Err(Error::new(
            "guest reported an overflow or missed VBlank slot",
        ));
    }
    let [first_frame, last_frame] = summary.guest_frame_range;
    let first = profile
        .iter()
        .find(|r| r.get("guest_frame") == first_frame)
        .expect("measured frame");
    let last = profile
        .iter()
        .find(|r| r.get("guest_frame") == last_frame)
        .expect("measured frame");
    let intervals: Vec<&Row> = route
        .iter()
        .filter(|r| {
            r.get("bus_cycles") - r.get("bus_cycle_delta") >= first.get("start_bus_cycles")
                && r.get("bus_cycles") <= last.get("end_bus_cycles")
        })
        .collect();
    if (intervals.len() as i128) < 1.max(summary.measured_frames as i128 - 2) {
        return Err(Error::new("missing display intervals"));
    }
    if intervals.windows(2).any(|w| {
        w[1].get("route_tick") != w[0].get("route_tick") + 1
            || w[1].get("bus_cycles") - w[1].get("bus_cycle_delta") != w[0].get("bus_cycles")
    }) {
        return Err(Error::new("missing or discontinuous display intervals"));
    }
    if intervals
        .iter()
        .any(|r| r.get("display_start_changed") != 1)
    {
        return Err(Error::new("display repeated a framebuffer at VBlank"));
    }
    let cycles: i128 = intervals.iter().map(|r| r.get("bus_cycle_delta")).sum();
    Ok(Value::object()
        .with("complete_frames", summary.complete_frames)
        .with("measured_frames", summary.measured_frames)
        .with("display_vblank_intervals", intervals.len())
        .with("missed_display_flips", 0)
        .with("missed_guest_vblank_slots", 0)
        .with(
            "display_rate",
            true_div(CLOCK_HZ * intervals.len() as i128, cycles),
        )
        .with("worst_cpu_work_cycles", summary.worst_cpu_work_cycles))
}

/// `wo-tools check-cadence`.
pub fn main(argv: &[String]) -> Result<()> {
    let parser = Parser::new(
        "wo-tools check-cadence",
        "Require one actual display flip per VBlank over a complete telemetry capture.",
    )
    .positional("capture")
    .value("--frames", "frame markers the capture asked for (required)")
    .value("--warmup", "complete frames skipped (default 30)");
    let args = parser.parse(argv)?;
    let frames = parser
        .int(&args, "--frames")?
        .ok_or_else(|| parser.error("the following arguments are required: --frames"))?;
    let warmup = parser.int(&args, "--warmup")?.unwrap_or(30);
    let capture = Path::new(&args.positionals()[0]);
    let result = check(
        &read_int_table(&capture.join("profile.csv"))?,
        &read_int_table(&capture.join("route.csv"))?,
        frames,
        warmup,
    )?;
    println!("{}", result.pretty());
    Ok(())
}
