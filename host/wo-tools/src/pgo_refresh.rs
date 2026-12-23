//! `wo-tools pgo-refresh`: regenerate the committed PGO profiles and
//! I-cache layouts (pgo/).
//!
//! ```text
//! cargo wo pgo-refresh [--layout-only] [--only normal|pollstep|telemetry]
//! ```
//!
//! Training routes:
//! - normal: boot, menus driven by scripted pad presses (with the test
//!   unlock, Firestar is locked on a fresh card) to a Firestar Venom single
//!   race, Cross held, Circle every 300 ticks, Triangle in the countdown
//!   (races start in the cockpit view; train on the costlier chase view);
//!   port-1 polls 1064..3704 (countdown and the first laps' racing, loads
//!   excluded).
//! - telemetry: the profiling build's Firestar autopilot race, polls
//!   100..1500.
//!
//! Run after code, feature or SDK changes; `build` falls back to the profile
//! without the +order link when a layout is stale. Needs a cooked data/ (run
//! `build` once first).

use std::fs;
use std::path::{Path, PathBuf};

use crate::args::Parser;
use crate::build::{disc_path, music_tracks, pgo_rustflags, pgo_tool, Paths};
use crate::util::{self, arg, run, Error, Result};

/// Boot loads the common pixels and the sound bank before the title.
const BOOT: i64 = 292 + INTRO_SKIP_DELAY + crate::layout_routes::SPLASH_TICKS as i64;
/// The intro movie plays at boot in a normal build; Cross at this route
/// tick skips it, and the boot loads that follow start this much later than
/// without a movie. (Profiling builds do not play it.)
const INTRO_SKIP_DELAY: i64 = 79;

/// Firestar Venom from boot (route ticks; see the module docs). The
/// frontend's pages: title, SELECT NUMBER OF PLAYERS, class, race type,
/// team, pilot, circuit.
pub fn normal_press() -> String {
    // Venom, Firestar (six lines down the circuit list), thrust held, a
    // weapon fired every 300 ticks, and Triangle in the countdown swing for
    // the chase view, so the profile trains on the costlier view: the
    // layout routes' race with those choices.
    crate::layout_routes::race_press(false, 6, true)
}

/// Telemetry skips the intro and menus but still waits at READY. Send
/// separate edges across the load window. The autopilot drives the ship.
pub fn telemetry_press() -> String {
    (500..=800).step_by(10).map(|tick| format!("{tick}:cross")).collect::<Vec<_>>().join(",")
}

// Polls advance on READY too. Check executed functions in the layout,
// not the full symbol inventory that is available even before a race.
fn raced(layout: &str) -> bool {
    layout.lines().any(|line| line.starts_with("f ") && line.contains("wipeout_psx::ship::"))
}

/// PRESS TO CONTINUE (on by default) holds a READY screen once the track has
/// loaded, until Cross. A Cross every 10 route ticks over the load's end
/// passes it whenever it shows; Cross does nothing in a MODERN race.
pub fn ready_crosses() -> impl Iterator<Item = String> {
    (BOOT + 1250..BOOT + 1550).step_by(10).map(|t| format!("{t}:cross"))
}

/// One training route.
struct Route {
    telemetry: bool,
    /// The speed build's own layout: trained on the `pollstep` build with the normal profile
    /// (which it does not collect), written to pgo/wipeout-pollstep.layout.
    pollstep: bool,
    name: &'static str,
    polls: &'static str,
    args: Vec<String>,
    features: Vec<&'static str>,
    env: Vec<(&'static str, &'static str)>,
}

/// The normal route's window: the layout routes' (see [`crate::layout_routes::POLLS`]).
const NORMAL_POLLS: &str = "1064..3704";

fn routes() -> [Route; 3] {
    [
        Route {
            telemetry: false,
            pollstep: false,
            name: "normal",
            polls: NORMAL_POLLS,
            args: vec!["--press".into(), normal_press()],
            features: vec![],
            env: vec![],
        },
        Route {
            telemetry: false,
            pollstep: true,
            name: "pollstep",
            polls: NORMAL_POLLS,
            args: vec!["--press".into(), normal_press()],
            features: vec!["--features", "pollstep"],
            env: vec![],
        },
        Route {
            telemetry: true,
            pollstep: false,
            name: "telemetry",
            polls: "100..1500",
            args: vec!["--press".into(), telemetry_press()],
            features: vec!["--features", "emulator-telemetry"],
            env: vec![("WO_PROFILE_CIRCUIT", "6")],
        },
    ]
}

/// `--pack` (psoxide-pgo's pack command): master the training image like a
/// normal build, the XA song files included, so the trained code is the
/// shipped code.
pub fn pack(paths: &Paths) -> Result<()> {
    let var = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .ok_or_else(|| Error::new(format!("{name} is not set")))
    };
    let (exe, disc) = (var("PSOXIDE_PGO_EXE")?, var("PSOXIDE_PGO_DISC")?);
    let tracks = music_tracks(&disc_path(paths, None)?)?;
    let xa = if tracks.is_empty() { Vec::new() } else { crate::music::encode(paths, &tracks)?.files };
    let mut command = vec![
        arg("cargo"),
        arg("run"),
        arg("-q"),
        arg("--release"),
        arg("--manifest-path"),
        arg(paths.sdk.join("tools/mkisopsx/Cargo.toml")),
        arg("--"),
        arg("--exe"),
        arg(&exe),
        arg("--out"),
        arg(&disc),
        arg("--volume"),
        arg("WIPEOUTPSX"),
        // A training image never ships; the telemetry route's carries a diagnostic receipt.
        arg("--diag"),
        arg("--world-pack-extra-dir"),
        arg(paths.root.join("data/tracks")),
    ];
    command.extend(crate::overlay::pack_args(&exe)?);
    for file in &xa {
        command.extend([arg("--xa-file"), arg(file)]);
    }
    let status = util::command(&command, None, None)
        .stdout(std::process::Stdio::null())
        .status()?;
    util::check_status(status, &command)
}

/// A scratch directory removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(parent: &Path) -> Result<Self> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let dir = parent.join(format!("tmp{}{nanos:08x}", std::process::id()));
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// `wo-tools pgo-refresh`.
pub fn main(argv: &[String]) -> Result<()> {
    let paths = Paths::here();
    if argv == ["--pack"] {
        return pack(&paths);
    }
    let parser = Parser::new(
        "wo-tools pgo-refresh",
        "Regenerate the committed PGO profiles and I-cache layouts (pgo/).",
    )
    .flag("--layout-only", "keep the profiles, regenerate the layouts")
    .value("--only", "normal, pollstep or telemetry");
    let args = parser.parse(argv)?;
    let only = args.value("--only");
    if let Some(only) = only {
        if !["normal", "pollstep", "telemetry"].contains(&only) {
            return Err(parser.error(format!(
                "argument --only: invalid choice: '{only}' (choose from 'normal', 'pollstep', \
                 'telemetry')"
            )));
        }
    }
    let root = &paths.root;
    let frontend = std::env::var_os("PSOXIDE_FRONTEND").map_or_else(
        || {
            root.parent()
                .unwrap_or(Path::new(".."))
                .join("PSoXide-emulator/target/release/frontend")
        },
        PathBuf::from,
    );
    let tool = pgo_tool(&paths)?;
    let pgo = root.join("pgo");
    if !pgo.is_dir() {
        fs::create_dir(&pgo)?;
    }
    let tracks = music_tracks(&disc_path(&paths, None)?)?;
    let music_map = if tracks.is_empty() { String::new() } else { crate::music::encode(&paths, &tracks)?.map };
    let tmp = TempDir::new(&root.join("build"))?;
    let pack_cmd = format!(
        "'{}' pgo-refresh --pack",
        std::env::current_exe()?.display()
    );
    for route in routes() {
        if only.is_some_and(|o| o != route.name) {
            continue;
        }
        let mut env = util::environ();
        env.insert(arg("WO_MUSIC_TRACKS"), arg(tracks.len().to_string()));
        env.insert(arg("WO_MUSIC_MAP"), arg(&music_map));
        for (key, value) in &route.env {
            env.insert(arg(key), arg(value));
        }
        for key in ["RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"] {
            env.remove(&arg(key));
        }
        if !route.telemetry {
            env.remove(&arg("WO_PROFILE_CIRCUIT"));
        }
        let target = std::env::var_os("WO_PGO_TARGET_DIR")
            .unwrap_or_else(|| root.join("build/pgo-train").into_os_string());
        env.insert(arg("CARGO_TARGET_DIR"), target);
        let mut cargo = vec![arg("build"), arg("--release")];
        cargo.extend(route.features.iter().map(arg));
        cargo.extend([arg("--config"), arg(pgo_rustflags(&paths)?)]);
        let mut launch = vec![
            arg("--launch-arg"),
            arg("--config-dir"),
            arg("--launch-arg"),
            arg(tmp.0.join("cfg")),
        ];
        for a in &route.args {
            launch.extend([arg("--launch-arg"), arg(a)]);
        }
        let mut common = vec![
            arg("--crate"),
            arg(root.join("game")),
            arg("--work"),
            arg(tmp.0.join("work")),
            arg("--frontend"),
            arg(&frontend),
            arg("--polls"),
            arg(route.polls),
            arg("--linker-script"),
            arg(crate::overlay::linker_script(&paths)?),
        ];
        common.extend(launch);
        common.extend([arg("--pack"), arg(&pack_cmd)]);
        let saved_profile = paths.pgo_profile(route.telemetry);
        let collecting = !args.flag("--layout-only") && !route.pollstep;
        let profile = if route.telemetry && collecting { tmp.0.join("race.prof") } else { saved_profile.clone() };
        let layout = if route.pollstep { paths.pgo_pollstep_layout() } else { paths.pgo_layout(route.telemetry) };
        let saved_layout = layout;
        let layout = if route.telemetry { tmp.0.join("race.layout") } else { saved_layout.clone() };
        if collecting {
            let mut command = vec![arg(&tool), arg("collect")];
            command.extend(common.iter().cloned());
            command.extend([arg("--out"), arg(&profile), arg("--")]);
            command.extend(cargo.iter().cloned());
            run(&command, Some(root), Some(&env))?;
        }
        let mut command = vec![arg(&tool), arg("order")];
        command.extend(common.iter().cloned());
        command.extend([
            arg("--profile"),
            arg(&profile),
            arg("--variant"),
            arg("profi"),
            arg("--out"),
            arg(&layout),
            arg("--"),
        ]);
        command.extend(cargo.iter().cloned());
        run(&command, Some(root), Some(&env))?;
        if route.telemetry {
            if !raced(&fs::read_to_string(&layout)?) {
                return Err(Error::new("telemetry PGO saw no ship code. Check the READY input and race window."));
            }
            if collecting {
                fs::rename(profile, saved_profile)?;
            }
            fs::rename(layout, saved_layout)?;
            continue;
        }
        // Merge the normal and pollstep race starts separately.
        let guest = [
            arg("--crate"),
            arg(root.join("game")),
            arg("--work"),
            arg(tmp.0.join("layout-build")),
            arg("--linker-script"),
            arg(crate::overlay::linker_script(&paths)?),
        ];
        crate::layout_routes::train(&tool, &guest, &cargo, &env, &profile, &layout, &frontend, &tmp.0.join("layout"), root)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn telemetry_leaves_ready_and_rejects_menu_only_layouts() {
        let route = super::routes().into_iter().find(|r| r.telemetry).unwrap();
        assert_eq!(route.args[0], "--press");
        assert!(route.args[1].split(',').any(|press| press == "560:cross"));
        assert!(!super::raced("f abc 20 wipeout_psx::hud::sprite\nw 0:970"));
        assert!(super::raced("f abc 20 <wipeout_psx::ship::Ship>::integrate\nw 0:970"));
    }

    /// The Firestar Venom route through the frontend's pages (the
    /// Triangle for the chase view last), press for press.
    #[test]
    fn normal_press_is_the_firestar_route() {
        let press = super::normal_press();
        // The intro skipped, then the title's Start 408 ticks after the boot,
        // the race's thrust held and the chase view picked in the countdown.
        assert!(press.starts_with("235:cross,934:start,"), "{press}");
        assert!(press.contains(",1274:cross,"), "{press}");
        let (from, to) = crate::layout_routes::POLLS;
        assert_eq!(super::NORMAL_POLLS, format!("{from}..{to}"));
        // The READY screen's Cross train, after the circuit's Cross.
        assert!(press.contains(&format!(",{}:cross,", super::BOOT + 1250)), "{press}");
        assert_eq!(press.matches(":cross").count(), 7 + 30, "{press}");
        assert!(press.contains(&format!(",{}:r2:5000,", super::BOOT + 1812)), "{press}");
        assert!(press.ends_with(&format!(",{}:triangle", super::BOOT + 1570)), "{press}");
        assert_eq!(press.matches(":l2").count(), 15, "{press}");
    }
}
