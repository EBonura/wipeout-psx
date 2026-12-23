//! `wo-tools survey-tracks`: capture full main and alternate laps of every
//! cooked track, retaining evidence.
//!
//! The remembered private disc supplies the assets. Optional --data reuses
//! a cooked inventory (NN/track.wot). Each run builds from the same private
//! disc. Source-only results go in survey.json; raw captures and
//! checksummed archives stay in the ignored output directory.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use flate2::read::GzDecoder;
use flate2::{Compression, GzBuilder};

use crate::args::{parse_int, Parser};
use crate::build::{disc_path, Paths};
use crate::check_cadence::check;
use crate::csv::{read_int_table, Row};
use crate::json::{self, py_repr, Value};
use crate::profile::{cpu_work, self_exe};
use crate::util::{
    self, arg, copy2, read, read_text, resolve, run_logged, sha256_hex, true_div, write, Error,
    Result,
};

/// One cooked track section: `x, y, z` (i32), then `next, prev, junction,
/// flags` and six more u16 fields, as `struct.unpack('<iii10H')` gave.
pub type Section = [i128; 13];

/// The section table of a cooked `track.wot` (format v7).
pub fn sections_from_blob(blob: &[u8]) -> Result<Vec<Section>> {
    let u16_at = |at: usize| {
        blob.get(at..at + 2)
            .map(|b| i128::from(u16::from_le_bytes([b[0], b[1]])))
    };
    let u32_at = |at: usize| {
        blob.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    if blob.get(..4) != Some(b"WOT1") || u16_at(4) != Some(7) {
        return Err(Error::new("expected cooked format v7"));
    }
    let count = u16_at(6).ok_or("truncated header")? as usize;
    let offset = u32_at(16).ok_or("truncated header")? as usize;
    (0..count)
        .map(|i| {
            let at = offset + 32 * i;
            let mut section = [0i128; 13];
            for (axis, value) in section.iter_mut().take(3).enumerate() {
                *value = i128::from(u32_at(at + 4 * axis).ok_or("truncated section")? as i32);
            }
            for (field, value) in section.iter_mut().skip(3).enumerate() {
                *value = u16_at(at + 12 + 2 * field).ok_or("truncated section")?;
            }
            Ok(section)
        })
        .collect()
}

/// A lap of one route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Camera ticks for the lap.
    pub lap_ticks: i128,
    /// Frame markers to capture (the lap plus 100).
    pub frames: i128,
    /// The sections in route order.
    pub sections: Vec<i128>,
}

impl Plan {
    /// The plan as survey.json writes it.
    pub fn to_json(&self) -> Value {
        Value::object()
            .with("lap_ticks", self.lap_ticks)
            .with("frames", self.frames)
            .with("sections", self.sections.clone())
    }
}

/// Plan one lap of the main route, or of the alternate route through every
/// junction that is a branch entry.
pub fn plan(sections: &[Section], alternate: bool) -> Result<Plan> {
    let successor = |i: i128| -> i128 {
        let section = &sections[i as usize];
        let junction = section[5];
        if alternate && junction != 65535 {
            let other = &sections[junction as usize];
            if other[6] & 16 != 0 && other[4] == i {
                return junction;
            }
        }
        section[3]
    };
    let mut route = Vec::new();
    let mut section = 0;
    while !route.contains(&section) {
        route.push(section);
        section = successor(section);
    }
    if section != 0 {
        return Err(Error::new("route does not return to its start"));
    }
    let lengths: BTreeMap<i128, i128> = route
        .iter()
        .map(|&i| {
            let (a, b) = (&sections[i as usize], &sections[successor(i) as usize]);
            let square: u128 = (0..3).map(|axis| (a[axis] - b[axis]).pow(2) as u128).sum();
            (i, 1.max(square.isqrt() as i128))
        })
        .collect();
    // Match camera.rs integer stepping, including its interpolation rounding.
    let (mut section, mut progress) = (0i128, 0i128);
    for ticks in 1..=100_000 {
        let mut budget = 120i128;
        while budget > 0 {
            let length = lengths[&section];
            let left = ((4096 - progress) * length) >> 12;
            if budget < left {
                progress += (budget << 12).div_euclid(length);
                break;
            }
            budget -= left;
            progress = 0;
            section = successor(section);
            if section == 0 {
                return Ok(Plan {
                    lap_ticks: ticks,
                    frames: ticks + 100,
                    sections: route,
                });
            }
        }
    }
    Err(Error::new("lap exceeds 100,000 ticks"))
}

/// Python's `str()` of a JSON number.
fn py_str(value: &Value) -> String {
    match value {
        Value::Float(f) => py_repr(*f),
        other => other.dumps(None),
    }
}

/// `bisect.bisect_right`.
fn bisect_right(sorted: &[i128], x: i128) -> usize {
    sorted.partition_point(|&v| v <= x)
}

/// Analyse one capture of `frames` markers over the `expected` sections.
pub fn analyze(capture: &Path, frames: i128, expected: &[i128]) -> Result<Value> {
    let rows = read_int_table(&capture.join("profile.csv"))?;
    let measured: &[Row] = if rows.len() > 31 {
        &rows[30..rows.len() - 1]
    } else {
        &[]
    };
    let seen: BTreeSet<i128> = measured.iter().map(|r| r.get("current_room")).collect();
    let missing: Vec<String> = expected
        .iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|s| !seen.contains(s))
        .map(i128::to_string)
        .collect();
    if !missing.is_empty() {
        return Err(Error::new(format!(
            "route coverage incomplete: [{}]",
            missing.join(", ")
        )));
    }
    let first = measured.first().ok_or("list index out of range")?;
    let last = measured.last().ok_or("list index out of range")?;
    let summary = json::parse(&read_text(&capture.join("summary.json"))?)?;
    let route_rows = read_int_table(&capture.join("route.csv"))?;
    let display: Vec<&Row> = route_rows
        .iter()
        .filter(|r| {
            r.get("bus_cycles") - r.get("bus_cycle_delta") >= first.get("start_bus_cycles")
                && r.get("bus_cycles") <= last.get("end_bus_cycles")
        })
        .collect();
    let window = measured.len().min(60);
    let mut elapsed: i128 = measured[..window]
        .iter()
        .map(|r| r.get("frame_cycles"))
        .sum();
    let (mut slowest, mut start) = (elapsed, 0);
    for i in window..measured.len() {
        elapsed += measured[i].get("frame_cycles") - measured[i - window].get("frame_cycles");
        if elapsed > slowest {
            (slowest, start) = (elapsed, i - window + 1);
        }
    }
    let slow_window = Value::object()
        .with("frames", window)
        .with("fps", true_div(33_868_800 * window as i128, slowest))
        .with("first_section", measured[start].get("current_room"))
        .with(
            "last_section",
            measured[start + window - 1].get("current_room"),
        )
        .with("first_frame", measured[start].get("guest_frame"));
    let display_window = display.len().min(60);
    if display_window == 0 {
        return Err(Error::new("missing measured display intervals"));
    }
    let flipped = |r: &Row| i128::from(r.get("display_start_changed") == 1);
    let mut flips: i128 = display[..display_window].iter().map(|r| flipped(r)).sum();
    let (mut fewest, mut first_display) = (flips, 0);
    for i in display_window..display.len() {
        flips += flipped(display[i]) - flipped(display[i - display_window]);
        if flips < fewest {
            (fewest, first_display) = (flips, i - display_window + 1);
        }
    }
    let block = &display[first_display..first_display + display_window];
    let starts: Vec<i128> = measured.iter().map(|r| r.get("start_bus_cycles")).collect();
    let first_guest = bisect_right(
        &starts,
        block[0].get("bus_cycles") - block[0].get("bus_cycle_delta"),
    )
    .saturating_sub(1);
    let last_guest =
        bisect_right(&starts, block[block.len() - 1].get("bus_cycles")).saturating_sub(1);
    let block_cycles: i128 = block.iter().map(|r| r.get("bus_cycle_delta")).sum();
    let slow_display = Value::object()
        .with("vblanks", display_window)
        .with("fresh_frames", fewest)
        .with("fps", true_div(33_868_800 * fewest, block_cycles))
        .with("first_section", measured[first_guest].get("current_room"))
        .with("last_section", measured[last_guest].get("current_room"));
    let cadence = match check(&rows, &route_rows, frames, 30) {
        Ok(cadence) => cadence,
        Err(error) => Value::object().with("failure", error.message),
    };
    let mut by_section: Vec<(i128, Vec<&Row>)> = Vec::new();
    for r in measured {
        let room = r.get("current_room");
        match by_section.iter_mut().find(|(s, _)| *s == room) {
            Some((_, samples)) => samples.push(r),
            None => by_section.push((room, vec![r])),
        }
    }
    let mut hot: Vec<(i128, i128, Value)> = Vec::new();
    for (section, samples) in &by_section {
        let mut worst = samples[0];
        for sample in &samples[1..] {
            if cpu_work(sample) > cpu_work(worst) {
                worst = sample;
            }
        }
        let missed: i128 = samples
            .iter()
            .map(|r| r.get("visual_deadline_misses"))
            .sum();
        hot.push((
            cpu_work(worst),
            missed,
            Value::object()
                .with("section", *section)
                .with("worst_cpu", cpu_work(worst))
                .with("missed_slots", missed)
                .with("frame", worst.get("guest_frame"))
                .with("sky", worst.get("sky"))
                .with("track", worst.get("room"))
                .with("scenery", worst.get("model_instances"))
                .with("commands", worst.get("world_commands")),
        ));
    }
    let missed_sections: Vec<Value> = hot
        .iter()
        .filter(|(_, missed, _)| *missed != 0)
        .map(|(_, _, v)| v.clone())
        .collect();
    let mut hotspots = hot.clone();
    hotspots.sort_by_key(|h| std::cmp::Reverse(h.0));
    let hotspots: Vec<Value> = hotspots.into_iter().take(10).map(|(_, _, v)| v).collect();
    Ok(Value::object()
        .with("summary", summary)
        .with("cadence", cadence)
        .with("visited_sections", seen.iter().copied().collect::<Vec<_>>())
        .with("display_intervals", display.len())
        .with(
            "repeated_display_intervals",
            display
                .iter()
                .filter(|r| r.get("display_start_changed") != 1)
                .count(),
        )
        .with("slowest_window", slow_window)
        .with("slowest_display_window", slow_display)
        .with("hotspots", hotspots)
        .with("missed_sections", missed_sections)
        .with(
            "provenance",
            json::parse(&read_text(&capture.join("capture.json"))?)?,
        ))
}

/// A tar member as the archive verification reads it back.
pub type Extract<'a> = &'a dyn Fn(&Path, &str) -> Result<Vec<u8>>;

/// Compress our raw output only, verifying every member before removing
/// it.
pub fn archive(capture: &Path) -> Result<()> {
    archive_with(capture, &|target, name| {
        read_tar_gz(target)?
            .remove(name)
            .ok_or_else(|| Error::new(format!("filename '{name}' not found")))
    })
}

/// [`archive`] reading members back through `extract`.
pub fn archive_with(capture: &Path, extract: Extract<'_>) -> Result<()> {
    let files: Vec<PathBuf> = util::py_rglob(capture, None)?
        .into_iter()
        .filter(|p| {
            p.is_file()
                && !matches!(
                    p.file_name().and_then(|n| n.to_str()),
                    Some("summary.json" | "capture.json" | "evidence.tar.gz")
                )
        })
        .collect();
    let mut hashes = Value::object();
    let mut names = Vec::new();
    for p in &files {
        let name = p.strip_prefix(capture).unwrap_or(p).display().to_string();
        hashes.set(&name, sha256_hex(&read(p)?));
        names.push(name);
    }
    let target = capture.join("evidence.tar.gz");
    write_tar_gz(&target, files.iter().zip(&names))?;
    let Value::Object(entries) = &hashes else {
        unreachable!()
    };
    for (name, digest) in entries {
        if Some(sha256_hex(&extract(&target, name)?).as_str()) != digest.as_str() {
            return Err(Error::new(format!("archive verification failed: {name}")));
        }
    }
    for p in &files {
        fs::remove_file(p)?;
    }
    write(
        &capture.join("evidence-sha256.json"),
        hashes.pretty() + "\n",
    )
}

fn octal(field: &mut [u8], value: u64) {
    let text = format!("{:0width$o}", value, width = field.len() - 1);
    field[..text.len()].copy_from_slice(text.as_bytes());
    field[field.len() - 1] = 0;
}

/// Write a gzipped ustar archive of `(file, member name)` pairs.
fn write_tar_gz<'a>(
    target: &Path,
    members: impl Iterator<Item = (&'a PathBuf, &'a String)>,
) -> Result<()> {
    let mtime = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let file = fs::File::create(target)?;
    let mut gz = GzBuilder::new()
        .filename("evidence.tar")
        .mtime(mtime as u32)
        .write(file, Compression::best());
    let mut written = 0u64;
    for (path, name) in members {
        if name.len() > 100 {
            return Err(Error::new(format!("archive member name too long: {name}")));
        }
        let data = read(path)?;
        let meta = fs::metadata(path)?;
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        #[cfg(unix)]
        let (mode, uid, gid) = {
            use std::os::unix::fs::MetadataExt;
            (
                u64::from(meta.mode() & 0o7777),
                u64::from(meta.uid()),
                u64::from(meta.gid()),
            )
        };
        #[cfg(not(unix))]
        let (mode, uid, gid) = (0o644, 0, 0);
        let modified = meta
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        octal(&mut header[100..108], mode);
        octal(&mut header[108..116], uid);
        octal(&mut header[116..124], gid);
        octal(&mut header[124..136], data.len() as u64);
        octal(&mut header[136..148], modified);
        header[148..156].fill(b' ');
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        octal(&mut header[329..337], 0);
        octal(&mut header[337..345], 0);
        let sum: u64 = header.iter().map(|&b| u64::from(b)).sum();
        let text = format!("{sum:06o}\0 ");
        header[148..156].copy_from_slice(text.as_bytes());
        gz.write_all(&header)?;
        gz.write_all(&data)?;
        let pad = (512 - data.len() % 512) % 512;
        gz.write_all(&vec![0u8; pad])?;
        written += 512 + (data.len() + pad) as u64;
    }
    // Two zero blocks, then padding to a whole 10240-byte record.
    written += 1024;
    let record = 10240;
    let total = written.div_ceil(record) * record;
    gz.write_all(&vec![0u8; (total - written + 1024) as usize])?;
    gz.finish()?;
    Ok(())
}

/// Every regular member of a gzipped tar archive by name.
pub fn read_tar_gz(target: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut bytes = Vec::new();
    GzDecoder::new(fs::File::open(target)?).read_to_end(&mut bytes)?;
    let mut members = BTreeMap::new();
    let mut at = 0;
    while at + 512 <= bytes.len() {
        let header = &bytes[at..at + 512];
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let field = |range: std::ops::Range<usize>| {
            let raw = &header[range];
            let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            String::from_utf8_lossy(&raw[..end]).into_owned()
        };
        let mut name = field(0..100);
        let prefix = field(345..500);
        if !prefix.is_empty() {
            name = format!("{prefix}/{name}");
        }
        let size = u64::from_str_radix(field(124..136).trim(), 8)
            .map_err(|_| Error::new("bad tar header"))? as usize;
        at += 512;
        let data = bytes
            .get(at..at + size)
            .ok_or("truncated tar member")?
            .to_vec();
        if matches!(header[156], b'0' | 0) {
            members.insert(name, data);
        }
        at += size.div_ceil(512) * 512;
    }
    Ok(members)
}

/// One capture to make.
struct Job {
    track: i128,
    key: String,
    route: Plan,
    features: Vec<String>,
}

fn capture_job(
    paths: &Paths,
    out: &Path,
    data: &Path,
    job: &Job,
    build_lock: &Mutex<()>,
) -> Result<(String, Value)> {
    let root = &paths.root;
    let capture = out.join(&job.key);
    println!(
        "{}: {} markers, {} sections",
        job.key,
        job.route.frames,
        job.route.sections.len()
    );
    let prepared = out.join(format!("prepared-{}", job.key));
    fs::create_dir(&prepared)?;
    {
        // Only compilation and copying share build/data paths. Emulator runs
        // use private frozen images and can safely execute concurrently.
        let _guard = build_lock.lock().unwrap_or_else(|e| e.into_inner());
        let command = [
            arg(self_exe()?),
            arg("build"),
            arg("--telemetry"),
            arg("--track"),
            arg(job.track.to_string()),
            arg("--features"),
            arg(job.features.join(",")),
        ];
        run_logged(&command, Some(root), None, &prepared.join("build.log"))?;
        let expected = read(&data.join(format!("{:02}", job.track)).join("track.wot"))?;
        let actual = read(&root.join("data/track.wot"))?;
        if sha256_hex(&expected) != sha256_hex(&actual) {
            return Err(Error::new(format!(
                "TRACK{:02}: inventory differs from the freshly cooked disc",
                job.track
            )));
        }
        for suffix in [".exe", ".bin", ".cue", ".map"] {
            let source = root.join(format!("build/telemetry/wipeout-psx{suffix}"));
            copy2(&source, &prepared)?;
        }
    }
    let command = [
        arg(self_exe()?),
        arg("profile"),
        arg("--out"),
        arg(&capture),
        arg("--frames"),
        arg(job.route.frames.to_string()),
        arg("--steps"),
        arg((job.route.frames * 650_000).to_string()),
        arg("--no-screenshots"),
        arg("--no-build"),
        arg("--image-source"),
        arg(&prepared),
    ];
    run_logged(
        &command,
        Some(root),
        None,
        &out.join(format!("{}.log", job.key)),
    )?;
    copy2(&prepared.join("build.log"), &capture.join("build.log"))?;
    let mut result = analyze(&capture, job.route.frames, &job.route.sections)?;
    result.set("plan", job.route.to_json());
    result.set("features", job.features.clone());
    let s = result.get("summary").cloned().unwrap_or(Value::Null);
    let field = |k: &str| s.get(k).cloned().unwrap_or(Value::Null);
    println!(
        "{}: {:.3} fps, {} misses, worst {}",
        job.key,
        field("mean_frame_rate").as_f64().unwrap_or(f64::NAN),
        py_str(&field("missed_vblank_slots")),
        py_str(&field("worst_cpu_work_cycles"))
    );
    archive(&capture)?;
    fs::remove_dir_all(&prepared)?;
    Ok((job.key.clone(), result))
}

/// `wo-tools survey-tracks`.
pub fn main(argv: &[String]) -> Result<()> {
    let paths = Paths::here();
    let parser = Parser::new(
        "wo-tools survey-tracks",
        "Capture full main and alternate laps of every cooked track, retaining evidence.",
    )
    .value(
        "--data",
        "existing cooked inventory; otherwise cook it from the remembered disc",
    )
    .value("--out", "output directory (survey.json and raw captures)")
    .value("--tracks", "comma-separated track folders (default 1..14)")
    .value("--features", "extra Cargo features")
    .value("--jobs", "concurrent captures, 1..4 (default 1)");
    let args = parser.parse(argv)?;
    let out = resolve(Path::new(&parser.required(&args, "--out")?));
    let tracks_text = args.value("--tracks").map_or_else(
        || (1..15).map(|t| t.to_string()).collect::<Vec<_>>().join(","),
        str::to_string,
    );
    let features_text = args.value("--features").unwrap_or("").to_string();
    let jobs_count = parser.int(&args, "--jobs")?.unwrap_or(1);
    if !(1..5).contains(&jobs_count) {
        return Err(parser.error(format!(
            "argument --jobs: invalid choice: {jobs_count} (choose from 1, 2, 3, 4)"
        )));
    }
    let tracks_error = || parser.error("--tracks must be comma-separated folder numbers 1..14");
    let mut tracks: Vec<i128> = Vec::new();
    for word in tracks_text.split(',') {
        let track = parse_int(word).ok_or_else(tracks_error)?;
        if !tracks.contains(&track) {
            tracks.push(track);
        }
    }
    if tracks.is_empty() || tracks.iter().any(|t| !(1..=14).contains(t)) {
        return Err(tracks_error());
    }
    let mut data = args.value("--data").map(|d| resolve(Path::new(d)));
    fs::create_dir_all(&out)?;
    let results_file = out.join("survey.json");
    let mut results = if results_file.exists() {
        json::parse(&read_text(&results_file)?)?
    } else {
        Value::object()
    };
    if data.is_none() {
        let cooked = out.join("cooked");
        for track in &tracks {
            let destination = cooked.join(format!("{track:02}"));
            fs::create_dir_all(&destination)?;
            let command = [
                arg("cargo"),
                arg("run"),
                arg("--release"),
                arg("--manifest-path"),
                arg(paths.root.join("host/wo-cook/Cargo.toml")),
                arg("--"),
                arg("--disc"),
                arg(disc_path(&paths, None)?),
                arg("--track"),
                arg(track.to_string()),
                arg("--out"),
                arg(resolve(&destination)),
            ];
            run_logged(
                &command,
                Some(&paths.root),
                None,
                &destination.join("cook.log"),
            )?;
        }
        data = Some(cooked);
    }
    let data = data.unwrap();
    let mut jobs = Vec::new();
    for &track in &tracks {
        let sections =
            sections_from_blob(&read(&data.join(format!("{track:02}")).join("track.wot"))?)?;
        let main_plan = plan(&sections, false)?;
        let alt_plan = plan(&sections, true)?;
        let mut variants = vec![("main", main_plan.clone())];
        if alt_plan.sections != main_plan.sections {
            variants.push(("alternate", alt_plan));
        }
        let covered: BTreeSet<i128> = variants
            .iter()
            .flat_map(|(_, p)| p.sections.iter().copied())
            .collect();
        let all: BTreeSet<i128> = (0..sections.len() as i128).collect();
        if covered != all {
            let miss: Vec<String> = all.difference(&covered).map(i128::to_string).collect();
            return Err(Error::new(format!(
                "TRACK{track:02}: route plans miss {{{}}}",
                miss.join(", ")
            )));
        }
        for (variant, route) in variants {
            let key = format!("{track:02}-{variant}");
            let mut features: Vec<String> = features_text
                .split(',')
                .filter(|f| !f.is_empty())
                .map(str::to_string)
                .collect();
            if variant == "alternate" {
                features.push("benchmark-alt-route".into());
            }
            if let Some(existing) = results.get(&key) {
                let have = existing
                    .get("features")
                    .cloned()
                    .unwrap_or(Value::Array(Vec::new()));
                if have != Value::from(features.clone()) {
                    return Err(Error::new(format!(
                        "{key}: existing result has different build features"
                    )));
                }
                continue;
            }
            jobs.push(Job {
                track,
                key,
                route,
                features,
            });
        }
    }

    // A pool of `jobs_count` workers; results are recorded as they finish.
    // After a failure no new capture starts.
    let queue = Arc::new(Mutex::new(jobs.into_iter()));
    let build_lock = Mutex::new(());
    let failed = std::sync::atomic::AtomicBool::new(false);
    let (send, receive) = mpsc::channel();
    let mut first_error = None;
    std::thread::scope(|scope| {
        for _ in 0..jobs_count {
            let (queue, send, paths, out, data, build_lock, failed) = (
                Arc::clone(&queue),
                send.clone(),
                &paths,
                &out,
                &data,
                &build_lock,
                &failed,
            );
            scope.spawn(move || loop {
                if failed.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                let Some(job) = queue.lock().unwrap_or_else(|e| e.into_inner()).next() else {
                    break;
                };
                let result = capture_job(paths, out, data, &job, build_lock);
                if result.is_err() {
                    failed.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                let _ = send.send(result);
            });
        }
        drop(send);
        for result in receive {
            match result {
                Ok((key, result)) if first_error.is_none() => {
                    results.set(&key, result);
                    if let Err(error) = write(&results_file, results.pretty() + "\n") {
                        first_error = Some(error);
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
    });
    let _ = std::io::stdout().flush();
    first_error.map_or(Ok(()), Err)
}
