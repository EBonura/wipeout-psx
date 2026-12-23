//! The normal build's I-cache layout from several races, not one.
//!
//! `psoxide-pgo order` replays one press script, so the layout it writes
//! fits the race it trained on (Firestar, the profile's route) and can be
//! unlucky on others: two builds that differ by a few functions put
//! Korodera's start hot loop in conflicting I-cache sets by chance. This
//! replays the same image over several starts and lays the functions out
//! for their summed counts (`psoxide-pgo layout`), the way `order` does
//! for its one route.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::util::{arg, run, Env, Error, Result};

/// The SDK splash a BIOS boot shows before the film: the film starts this many route ticks
/// later than it did before the splash (measured on the modular core, 11-25: route tick 174
/// against 19), and the splash polls port 1 on each of its frames.
pub const SPLASH_TICKS: usize = 155;

/// The gameplay window the layout counts, in port-1 polls (loads and the
/// menus excluded), as the profile's own route. The race load starts at poll 1073 on the
/// modular core (819 before it): the splash's 154 polls, and about 100 more menu polls,
/// because the boot loads end about 100 VBlanks sooner while the presses stay on route ticks.
pub const POLLS: (usize, usize) = (810 + 254, 3450 + 254);

/// Boot loads the common pixels and the sound bank before the title.
const BOOT: usize = 292 + 79 + SPLASH_TICKS;
/// The intro movie, skipped with Cross at this route tick (a normal build
/// plays it at boot; the boot loads after it start 79 ticks later).
const INTRO_SKIP_AT: usize = 80 + SPLASH_TICKS;

/// A single race from boot: the frontend's pages (the test unlock held on
/// SELECT NUMBER OF PLAYERS), class, SINGLE RACE, team, pilot, then
/// `circuit` lines down the circuit list; R2 held (MODERN thrust), L2 (MODERN fire) every 300
/// ticks; Triangle in the countdown for the chase view.
pub fn race_press(rapier: bool, circuit: usize, chase: bool) -> String {
    let mut presses = vec![
        format!("{INTRO_SKIP_AT}:cross"),
        format!("{}:start", BOOT + 408),
        format!("{}:l1:20", BOOT + 498),
        format!("{}:r1:20", BOOT + 498),
        format!("{}:select:20", BOOT + 498),
        format!("{}:cross", BOOT + 508),
    ];
    if rapier {
        presses.push(format!("{}:down", BOOT + 568));
    }
    presses.push(format!("{}:cross", BOOT + 588));
    presses.push(format!("{}:down", BOOT + 648));
    presses.push(format!("{}:cross", BOOT + 668));
    presses.push(format!("{}:cross", BOOT + 748));
    presses.push(format!("{}:cross", BOOT + 828));
    presses.extend((0..circuit).map(|i| format!("{}:down", BOOT + 908 + 20 * i)));
    presses.push(format!("{}:cross", BOOT + 1048));
    presses.extend(crate::pgo_refresh::ready_crosses());
    presses.push(format!("{}:r2:5000", BOOT + 1812));
    presses.extend((BOOT + 2112..BOOT + 6500).step_by(300).map(|t| format!("{t}:l2")));
    if chase {
        presses.push(format!("{}:triangle", BOOT + 1570));
    }
    presses.join(",")
}

/// The starts the normal layout trains on: the profile's own route
/// (Firestar Venom, chase), and the starts where frames are tightest on
/// another layout: Korodera in both classes and views, Firestar's cockpit,
/// Altima's chase.
pub fn routes() -> Vec<(&'static str, String)> {
    vec![
        ("firestar-v-chase", race_press(false, 6, true)),
        ("firestar-v-cockpit", race_press(false, 6, false)),
        ("korodera-v-chase", race_press(false, 3, true)),
        ("korodera-v-cockpit", race_press(false, 3, false)),
        ("korodera-r-chase", race_press(true, 3, true)),
        ("altima-v-chase", race_press(false, 0, true)),
    ]
}

/// Route ticks and polls of a frontend route log.
fn route_polls(log: &Path) -> Result<Vec<(usize, usize)>> {
    let text = fs::read_to_string(log)?;
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().unwrap_or("").split(',').collect();
    let col = |name: &str| head.iter().position(|&c| c == name).ok_or_else(|| Error::new(format!("{} has no {name}", log.display())));
    let (tick, polls) = (col("route_tick")?, col("port1_polls")?);
    let mut out = Vec::new();
    for line in lines {
        let f: Vec<&str> = line.split(',').collect();
        let num = |i: usize| f.get(i).and_then(|v| v.parse().ok()).ok_or_else(|| Error::new(format!("bad row in {}", log.display())));
        out.push((num(tick)?, num(polls)?));
    }
    Ok(out)
}

fn completed_polls(output: &[u8]) -> Option<usize> {
    String::from_utf8_lossy(output).split_whitespace()
        .find_map(|s| s.strip_prefix("port1-polls="))?.parse().ok()
}

fn supports_start_poll(frontend: &Path) -> bool {
    Command::new(frontend).args(["launch", "--help"]).output().is_ok_and(|out| {
        out.status.success() && [out.stdout, out.stderr].iter().any(|stream| {
            String::from_utf8_lossy(stream).split_whitespace().any(|word| word == "--profile-start-poll")
        })
    })
}

/// One route's per-word counts over [`POLLS`] on `cue`, into `words`.
fn replay(frontend: &Path, cue: &Path, dir: &Path, press: &str, start_poll: bool) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let base = |stop: usize| {
        let mut command = Command::new(frontend);
        command
            .arg("launch")
            .arg("--path")
            .arg(cue)
            .arg("--config-dir")
            .arg(dir.join("cfg"))
            .args(["--steps", "60000000000", "--stop-at-poll", &stop.to_string(), "--press", press]);
        command
    };
    let status = |mut command: Command, what: &str| -> Result<Vec<u8>> {
        let out = command.output()?;
        if !out.status.success() {
            return Err(Error::new(format!("layout replay ({what}) failed: {}: {}", out.status, String::from_utf8_lossy(&out.stderr))));
        }
        Ok(out.stdout)
    };
    let mut command = base(POLLS.1);
    if start_poll {
        command.args(["--profile-start-poll", &POLLS.0.to_string()]);
    } else {
        // Older frontends need a separate boot to locate the start tick.
        let locate = dir.join("locate.csv");
        let mut probe = base(POLLS.0);
        probe.arg("--route-log").arg(&locate);
        status(probe, "locate")?;
        let start = route_polls(&locate)?
            .into_iter()
            .find(|&(_, polls)| polls >= POLLS.0)
            .map(|(tick, _)| tick)
            .ok_or_else(|| Error::new(format!("the {} route never reached poll {}", dir.display(), POLLS.0)))?;
        command.args(["--pc-line-start-route-tick", &start.to_string()]);
    }
    let words = dir.join("words.csv");
    command
        .arg("--pc-log-words")
        .arg("--pc-line-log")
        .arg(&words);
    let output = status(command, "words")?;
    // A flip can stop the emulator between route log rows. Use the final
    // counter, which includes polls completed since the last logged VBlank.
    if start_poll && completed_polls(&output).is_none_or(|n| n < POLLS.1) {
        return Err(Error::new(format!("the {} route never reached poll {}", dir.display(), POLLS.1)));
    }
    Ok(words)
}

/// Train `layout` (already written by `psoxide-pgo order` from the
/// profile's route, which gives its features and variant lines) on
/// [`routes`]: build the same `profi` image, master it, replay every
/// route, and write the layout for their summed counts.
#[allow(clippy::too_many_arguments)]
pub fn train(tool: &Path, guest: &[std::ffi::OsString], cargo: &[std::ffi::OsString], env: &Env, profile: &Path, layout: &Path, frontend: &Path, work: &Path, root: &Path) -> Result<()> {
    let jobs = replay_jobs(env.get(&arg("WO_PGO_JOBS")).map(|value| value.as_os_str()))?;
    let target = PathBuf::from(env.get(&arg("CARGO_TARGET_DIR")).ok_or_else(|| Error::new("no CARGO_TARGET_DIR for the layout build"))?);
    let mut command = vec![arg(tool), arg("apply")];
    command.extend(guest.iter().cloned());
    command.extend([arg("--profile"), arg(profile), arg("--variant"), arg("profi"), arg("--")]);
    command.extend(cargo.iter().cloned());
    run(&command, Some(root), Some(env))?;
    fs::create_dir_all(work)?;
    let exe = work.join("image.exe");
    fs::copy(target.join("mipsel-sony-psx/release/wipeout-psx.exe"), &exe)?;
    let maps = target.join("mipsel-sony-psx/psoxide-pgo-maps");
    let mut newest = None;
    for entry in fs::read_dir(&maps)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "map") {
            let modified = fs::metadata(&path)?.modified()?;
            if newest.as_ref().is_none_or(|(m, _)| modified > *m) {
                newest = Some((modified, path));
            }
        }
    }
    let (_, map) = newest.ok_or_else(|| Error::new(format!("no link map in {}", maps.display())))?;
    let disc = work.join("image.bin");
    let mut pack_env = env.clone();
    pack_env.insert(arg("PSOXIDE_PGO_EXE"), arg(&exe));
    pack_env.insert(arg("PSOXIDE_PGO_DISC"), arg(&disc));
    run(&[arg(std::env::current_exe()?), arg("pgo-refresh"), arg("--pack")], Some(root), Some(&pack_env))?;
    let cue = disc.with_extension("cue");
    let mut logs = Vec::new();
    let start_poll = supports_start_poll(frontend);
    for batch in routes().chunks(jobs) {
        let handles: Vec<_> = batch.iter().map(|(name, press)| {
            let (frontend, cue, dir, press) = (frontend.to_path_buf(), cue.clone(), work.join(name), press.clone());
            std::thread::spawn(move || replay(&frontend, &cue, &dir, &press, start_poll))
        }).collect();
        // Join every worker before propagating an error so no replay remains
        // detached when the driver returns. Preserve the original route order.
        let results: Vec<_> = handles.into_iter().map(|handle| {
            handle.join().map_err(|_| Error::new("a layout replay panicked")).and_then(|result| result)
        }).collect();
        for result in results { logs.push(result?); }
    }
    let merged = work.join("merged.layout");
    let mut command = vec![arg(tool), arg("layout"), arg(&map), arg(&exe)];
    command.extend(logs.iter().map(arg));
    command.push(arg(&merged));
    run(&command, Some(root), None)?;
    // The features and variant lines the merged profile lacks, from the
    // one `order` wrote for this build.
    let ordered = fs::read_to_string(layout)?;
    let tags: Vec<&str> = ordered.lines().filter(|l| l.starts_with("# features: ") || l.starts_with("# variant: ")).collect();
    // After the first line, the format's own header.
    let mut out = String::new();
    for (i, line) in fs::read_to_string(&merged)?.lines().enumerate() {
        if line.starts_with("# features: ") || line.starts_with("# variant: ") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
        if i == 0 {
            for tag in &tags {
                out.push_str(tag);
                out.push('\n');
            }
        }
    }
    fs::write(layout, out)?;
    println!("pgo: normal layout trained on {} routes", logs.len());
    Ok(())
}

fn replay_jobs(value: Option<&std::ffi::OsStr>) -> Result<usize> {
    match value {
        None => Ok(1),
        Some(value) => match value.to_str().and_then(|value| value.parse::<usize>().ok()) {
            Some(jobs @ 1..=2) => Ok(jobs),
            _ => Err(Error::new("WO_PGO_JOBS must be 1 or 2 (default 1)")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_counter_is_distinct_from_route_ticks_and_tape_position() {
        assert_eq!(completed_polls(b"route-ticks=4922  port1-polls=3704  tape-exhausted-at-poll=1\n"), Some(3704));
        assert_eq!(completed_polls(b"route-ticks=4922"), None);
        assert_eq!(completed_polls(b"port1-polls=3704x"), None);
    }

    /// The profile's own route is one of them, press for press.
    #[test]
    fn firestar_chase_is_the_profile_route() {
        let ours: Vec<String> = race_press(false, 6, true).split(',').map(String::from).collect();
        let theirs: Vec<String> = crate::pgo_refresh::normal_press().split(',').map(String::from).collect();
        let (mut a, mut b) = (ours.clone(), theirs.clone());
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }

    #[test]
    fn replay_concurrency_defaults_to_one_and_rejects_unbounded_values() {
        use std::ffi::OsStr;
        assert_eq!(replay_jobs(None).unwrap(), 1);
        for jobs in ["1", "2"] { assert_eq!(replay_jobs(Some(OsStr::new(jobs))).unwrap().to_string(), jobs); }
        for invalid in ["", "0", "3", "6", "-1", "unlimited"] {
            assert!(replay_jobs(Some(OsStr::new(invalid))).is_err());
        }
    }
}
