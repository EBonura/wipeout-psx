//! `wo-tools compare-profiles`: compare deterministic renderer captures;
//! optionally require identical fixed-view pixels.
//!
//! ```text
//! cargo wo compare-profiles captures/control captures/candidate [--fixed]
//! ```

use std::path::Path;

use crate::args::Parser;
use crate::csv::{read_int_table, Row};
use crate::json::Value;
use crate::profile::summarize;
use crate::util::{read, sha256_hex, true_div, Error, Result};

/// Rendering decisions and poses must agree before performance is compared.
pub const FIELDS: [&str; 13] = [
    "guest_frame",
    "camera_x_biased",
    "camera_y_biased",
    "camera_z_biased",
    "current_room",
    "room_cells_drawn",
    "room_surface_packets",
    "world_commands",
    "textured_model_faces_counter",
    "model_instance_draws",
    "room_surf_backface_culled",
    "room_surf_screen_culled",
    "room_submit_primitive_overflows",
];
/// The camera pose columns.
pub const POSE_FIELDS: [&str; 4] = [
    "camera_x_biased",
    "camera_y_biased",
    "camera_z_biased",
    "current_room",
];

/// `100 * (before - after) / before` with Python's int/float rules.
fn reduction_percent(before: &Value, after: &Value) -> f64 {
    match (before, after) {
        (Value::Int(b), Value::Int(a)) => true_div(100 * (b - a), *b),
        _ => {
            let (b, a) = (before.as_f64().unwrap(), after.as_f64().unwrap());
            100.0 * (b - a) / b
        }
    }
}

/// Compare two captures frame by frame; the performance summary when every
/// rendering decision matches.
pub fn compare(control: &[Row], candidate: &[Row], fixed: bool, warmup: usize) -> Result<Value> {
    if control.len() != candidate.len() || control.len() < 2 {
        return Err(Error::new(
            "captures must contain the same nonempty frame range",
        ));
    }
    let open = control.len() - 1;
    for (a, b) in control[..open].iter().zip(&candidate[..open]) {
        if a.get("visual_frames") != 1 || b.get("visual_frames") != 1 {
            return Err(Error::new("incomplete frame before the final row"));
        }
        for key in FIELDS {
            if a.get(key) != b.get(key) {
                return Err(Error::new(format!(
                    "frame {}: {key} differs ({} vs {})",
                    a.get("guest_frame"),
                    a.get(key),
                    b.get(key)
                )));
            }
        }
        if a.get("room_submit_primitive_overflows") != 0 {
            return Err(Error::new(format!(
                "frame {}: packet arena overflow",
                a.get("guest_frame")
            )));
        }
        if fixed
            && POSE_FIELDS
                .iter()
                .any(|key| a.get(key) != control[0].get(key))
        {
            return Err(Error::new("fixed comparison requires a stationary camera"));
        }
    }
    let (a, b) = (summarize(control, warmup)?, summarize(candidate, warmup)?);
    Ok(Value::object()
        .with("matching_complete_frames", open)
        .with("measured_frames", a.measured_frames)
        .with("control_cpu_cycles", a.mean_cpu_work_cycles.clone())
        .with("candidate_cpu_cycles", b.mean_cpu_work_cycles.clone())
        .with(
            "cpu_reduction_percent",
            reduction_percent(&a.mean_cpu_work_cycles, &b.mean_cpu_work_cycles),
        )
        .with("control_fps", a.mean_frame_rate)
        .with("candidate_fps", b.mean_frame_rate))
}

/// `wo-tools compare-profiles`.
pub fn main(argv: &[String]) -> Result<()> {
    let parser = Parser::new(
        "wo-tools compare-profiles",
        "Compare deterministic renderer captures; optionally require identical fixed-view pixels.",
    )
    .positional("control")
    .positional("candidate")
    .flag(
        "--fixed",
        "also require identical final.ppm bytes and stationary poses",
    )
    .value("--warmup", "complete frames skipped (default 30)");
    let args = parser.parse(argv)?;
    let warmup = parser.int(&args, "--warmup")?.unwrap_or(30);
    if warmup < 0 {
        return Err(parser.error("--warmup must be nonnegative"));
    }
    let control = Path::new(&args.positionals()[0]);
    let candidate = Path::new(&args.positionals()[1]);
    let fixed = args.flag("--fixed");
    let mut result = compare(
        &read_int_table(&control.join("profile.csv"))?,
        &read_int_table(&candidate.join("profile.csv"))?,
        fixed,
        warmup as usize,
    )?;
    if fixed {
        let (a, b) = (
            read(&control.join("final.ppm"))?,
            read(&candidate.join("final.ppm"))?,
        );
        if a != b {
            return Err(Error::new("fixed-view final display pixels differ"));
        }
        result.set("identical_display_sha256", sha256_hex(&a));
    }
    println!("{}", result.pretty());
    Ok(())
}
