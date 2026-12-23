//! `wo-tools build`: hydrate the pinned SDK, cook the user's disc, compile
//! the guest, patch and prove its load-delay hazards, and master a BIN/CUE.
//!
//! ```text
//! cargo wo build --disc "/path/to/WipEout (Europe) (v1.1).cue"
//! ```
//!
//! The disc path is remembered in .wopsx/disc.txt for later builds.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::args::Parser;
use crate::hazards;
use crate::json::{self, Value};
use crate::profile::self_exe;
use crate::util::{
    self, arg, copy2, read_text, read_universal, resolve, run, write, Env, Error, Result,
};

/// The guest crate and image name.
pub const NAME: &str = "wipeout-psx";
/// The playable library copy's name.
pub const PLAYABLE_NAME: &str = "WipEout PSoXide";

/// Where a checkout keeps its SDK, state and outputs.
#[derive(Clone, Debug)]
pub struct Paths {
    /// The repository root.
    pub root: PathBuf,
    /// The hydrated SDK (`.psoxide`).
    pub sdk: PathBuf,
    /// Local tooling state (`.wopsx`).
    pub state: PathBuf,
    /// Build outputs (`build`).
    pub build: PathBuf,
}

impl Paths {
    /// The paths of this checkout.
    pub fn here() -> Self {
        Self::at(util::root())
    }

    /// The paths of the checkout at `root`.
    pub fn at(root: PathBuf) -> Self {
        Self {
            sdk: root.join(".psoxide"),
            state: root.join(".wopsx"),
            build: root.join("build"),
            root,
        }
    }

    /// Profile-guided build (psoxide-pgo): the committed sample profile, one
    /// per shipped feature set (normal, telemetry).
    pub fn pgo_profile(&self, telemetry: bool) -> PathBuf {
        self.pgo_profile_for(telemetry, false)
    }

    pub fn pgo_profile_for(&self, telemetry: bool, pal: bool) -> PathBuf {
        if pal {
            return self.root.join(if telemetry { "pgo/wipeout-pal-telemetry.prof" } else { "pgo/wipeout-pal.prof" });
        }
        self.root.join(if telemetry {
            "pgo/wipeout-telemetry.prof"
        } else {
            "pgo/wipeout.prof"
        })
    }

    /// The I-cache layout collected on the normal or telemetry build.
    pub fn pgo_layout(&self, telemetry: bool) -> PathBuf {
        self.pgo_layout_for(telemetry, false)
    }

    /// The speed build's (`pollstep`) own I-cache layout: its play::run differs from the
    /// ship's, so the ship layout binds under what psoxide-pgo needs.
    pub fn pgo_pollstep_layout(&self) -> PathBuf {
        self.root.join("pgo/wipeout-pollstep.layout")
    }

    pub fn pgo_layout_for(&self, telemetry: bool, pal: bool) -> PathBuf {
        if pal {
            return self.root.join(if telemetry { "pgo/wipeout-pal-telemetry.layout" } else { "pgo/wipeout-pal.layout" });
        }
        self.root.join(if telemetry {
            "pgo/wipeout-telemetry.layout"
        } else {
            "pgo/wipeout.layout"
        })
    }
}

/// The playable library: `$WO_PLAYABLE_DIR`, or `~/Downloads/ps1 games`.
pub fn playable_dir() -> PathBuf {
    match std::env::var_os("WO_PLAYABLE_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
            .join("Downloads")
            .join("ps1 games"),
    }
}

// Pin the standalone host cooker independently of the profiled guest binary.
fn hydrate_texture_cooker(paths: &Paths, source: &Path, pin: &Value) -> Result<()> {
    let revision = pin.get("texture_cooker_revision").and_then(Value::as_str)
        .filter(|r| r.len() == 40 && r.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("invalid texture_cooker_revision")?;
    let expected = pin.get("texture_cooker_sha256").and_then(Value::as_str)
        .ok_or("missing texture_cooker_sha256")?;
    let matches = |bytes: &[u8]| util::sha256_hex(bytes) == expected;
    let target = paths.state.join("bands.rs");
    if fs::read(&target).is_ok_and(|data| matches(&data)) {
        return Ok(());
    }
    let blob = std::process::Command::new("git").arg("-C").arg(source)
        .args(["show", &format!("{revision}:crates/psxed-tex/src/bands.rs")]).output()?;
    if !blob.status.success() || !matches(&blob.stdout) {
        return Err(Error::new(format!("Cannot verify texture cooker at {revision}. Fetch PSoXide in {}.", source.display())));
    }
    fs::create_dir_all(&paths.state)?;
    let tmp = target.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&tmp, blob.stdout)?;
    fs::rename(tmp, target)?;
    Ok(())
}

/// Extract the pinned SDK revision into .psoxide once; never replace it
/// silently.
pub fn hydrate(paths: &Paths, source: &Path) -> Result<()> {
    let pin = json::parse(&read_text(&paths.root.join("sdk.lock.json"))?)?;
    hydrate_texture_cooker(paths, source, &pin)?;
    let revision = pin
        .get("revision")
        .and_then(Value::as_str)
        .ok_or("sdk.lock.json has no revision")?
        .to_string();
    let stamp = paths.state.join("sdk.json");
    if stamp.exists() {
        let have = json::parse(&read_text(&stamp)?)?;
        let have = have
            .get("revision")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if have != revision {
            return Err(Error::new(format!(
                "The hydrated SDK is {have}, the pin is {revision}: move .psoxide and {} aside.",
                stamp.display()
            )));
        }
        return Ok(());
    }
    if paths.sdk.exists() {
        return Err(Error::new(
            ".psoxide exists without a record of its revision: move it aside.",
        ));
    }
    fs::create_dir(&paths.sdk)?;
    let archive = paths.state.join("sdk.tar");
    run(
        &[
            arg("git"),
            arg("-C"),
            arg(source),
            arg("archive"),
            arg(&revision),
            arg("-o"),
            arg(&archive),
        ],
        None,
        None,
    )?;
    // -m: files get the time of extraction. The archive dates them by the
    // SDK's commit, and cargo keeps a crate built since then as fresh.
    run(
        &[
            arg("tar"),
            arg("-xmf"),
            arg(&archive),
            arg("-C"),
            arg(&paths.sdk),
        ],
        None,
        None,
    )?;
    fs::remove_file(&archive)?;
    write(
        &stamp,
        Value::object().with("revision", revision).dumps(None) + "\n",
    )
}

/// The disc image: `given` (remembered for later builds), or the
/// remembered one.
pub fn disc_path(paths: &Paths, given: Option<&str>) -> Result<PathBuf> {
    let remembered = paths.state.join("disc.txt");
    // `WO_DISC` stands for `--disc` (the test harness hands original game files to a build by
    // environment, so a clean clone needs no remembered state).
    let env_disc = std::env::var("WO_DISC").ok().filter(|v| !v.is_empty());
    let given = given.or(env_disc.as_deref());
    if let Some(given) = given {
        fs::create_dir_all(&paths.state)?;
        write(
            &remembered,
            format!("{}\n", resolve(Path::new(given)).display()),
        )?;
        return Ok(PathBuf::from(given));
    }
    if remembered.exists() {
        return Ok(PathBuf::from(read_text(&remembered)?.trim()));
    }
    Err(Error::new(
        "Pass --disc with your WipEout .cue (or .bin/.iso) once; it is remembered after that.",
    ))
}

/// A panic is a bare `break` at the faulting instruction (`-Cpanic=immediate-abort`):
/// `core::fmt`, the panic locations and their file names stay out of the image, and
/// psx-rt's exception handler records Cause, EPC and BadVAddr (`__psx_rt_fault_*`),
/// which `psoxide-size faults` reads from a RAM dump. `PSOXIDE_PANIC_MESSAGES=1`
/// (set, not empty, not `0`) restores the formatted panic.
pub fn panic_flags() -> Vec<String> {
    let messages = std::env::var("PSOXIDE_PANIC_MESSAGES").is_ok_and(|v| !v.is_empty() && v != "0");
    if messages {
        Vec::new()
    } else {
        vec!["-Zunstable-options".into(), "-Cpanic=immediate-abort".into()]
    }
}

/// The SDK's delay-slot filler switches (tools/sdk-examples.mk).
pub fn delay_slot_flags(paths: &Paths) -> Result<Vec<String>> {
    let text = read_text(&paths.sdk.join("tools/sdk-examples.mk"))?;
    for line in text.split('\n') {
        let Some(rest) = line.strip_prefix("PSX_DELAY_SLOT_FLAGS") else {
            continue;
        };
        let Some(value) = rest.trim_start().strip_prefix(":=") else {
            continue;
        };
        let value = value.trim_start();
        if value.is_empty() {
            continue;
        }
        // Every `"..."` (non-empty) on the line.
        let mut flags = Vec::new();
        let mut parts = value.split('"');
        parts.next();
        while let (Some(inside), Some(_)) = (parts.next(), parts.clone().next()) {
            if !inside.is_empty() {
                flags.push(inside.to_string());
            }
            parts.next();
        }
        return Ok(flags);
    }
    Err(Error::new(
        "The pinned SDK does not define PSX_DELAY_SLOT_FLAGS",
    ))
}

/// Build the SDK's psoxide-pgo host driver and return its path.
pub fn pgo_tool(paths: &Paths) -> Result<PathBuf> {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| paths.sdk.join("target"), PathBuf::from);
    run(
        &[
            arg("cargo"),
            arg("build"),
            arg("--release"),
            arg("--manifest-path"),
            arg(paths.sdk.join("Cargo.toml")),
            arg("-p"),
            arg("psoxide-pgo"),
        ],
        None,
        None,
    )?;
    Ok(target.join("release/psoxide-pgo"))
}

/// The guest links through this binary (link.rs): rust-lld, with the flat
/// image written by load address.
pub fn linker_flag() -> Result<String> {
    Ok(format!("-Clinker={}", std::env::current_exe()?.display()))
}

/// The guest's rustflags as a cargo --config entry (psoxide-pgo appends
/// its own).
pub fn pgo_rustflags(paths: &Paths) -> Result<String> {
    let mut flags = panic_flags();
    flags.extend(delay_slot_flags(paths)?);
    flags.push(linker_flag()?);
    for script in crate::overlay::core_scripts(paths)? {
        flags.push(format!("-Clink-arg=-T{}", script.display()));
    }
    flags.push(format!(
        "-Clink-arg=-T{}",
        crate::overlay::linker_script(paths)?.display()
    ));
    flags.push("-Clink-arg=--oformat=binary".into());
    // The split screen's code runs where single player's race loop does
    // (overlay.rs): two sections at one run address.
    flags.push("-Clink-arg=--no-check-sections".into());
    let quoted: Vec<String> = flags
        .into_iter()
        .map(|f| Value::Str(f).dumps(None))
        .collect();
    Ok(format!(
        "target.mipsel-sony-psx.rustflags=[{}]",
        quoted.join(",")
    ))
}

/// Set when a build refused its layout and fell back to plain profi, so the
/// build can say so again at the end of its output.
static LAYOUT_REFUSED: AtomicBool = AtomicBool::new(false);

/// The warning for a build that lost its link order: the image is correct
/// but slower, and without this only one line in the middle of a long log
/// says so.
fn stale_layout_warning(telemetry: bool) -> String {
    let only = if telemetry { "telemetry" } else { "normal" };
    format!(
        "WARNING: built WITHOUT the PGO link order (profi only): psoxide-pgo refused the layout,\n\
         usually because it no longer matches this code, so the image is slower than it\n\
         should be. Refresh it and rebuild:\n\
         \x20   cargo wo pgo-refresh --layout-only --only {only}"
    )
}

/// Profile-guided build through `psoxide-pgo apply`; returns the patched
/// exe.
///
/// The driver links an ELF twin, rebinds the portable profile onto it,
/// builds the variant, and hazard-patches, scans and stack-guards the image
/// with the link's own map. A layout from older code is refused: then the
/// build falls back to the profile without the +order link.
fn compile_guest_pgo(
    paths: &Paths,
    mut env: Env,
    output: &Path,
    link_map: &Path,
    feature_args: &[String],
    telemetry: bool,
) -> Result<PathBuf> {
    let tool = pgo_tool(paths)?;
    env.remove(&arg("CARGO_ENCODED_RUSTFLAGS"));
    let mut cargo = vec![arg("build"), arg("--release")];
    cargo.extend(feature_args.iter().map(arg));
    cargo.extend([arg("--config"), arg(pgo_rustflags(paths)?)]);
    let pal = feature_args.iter().any(|value| value.split(',').any(|feature| feature == "pal"));
    let mut layout = paths.pgo_layout_for(telemetry, pal);
    // The gate build is a test disc whose code differs from the ship build's (play::run), so the ship
    // layout binds under the 98% psoxide-pgo needs and is refused: it links with the profile alone.
    let gatelock = feature_args.iter().any(|value| value.split(',').any(|feature| feature == "gatelock"));
    // The speed build (`pollstep`) differs from the ship build in play::run and main the same way,
    // so it links with its own layout (pgo/wipeout-pollstep.layout, trained and searched on it):
    // without one its code order is the linker's default and the race window measures I-cache
    // luck, not the game.
    let pollstep = feature_args.iter().any(|value| value.split(',').any(|feature| feature == "pollstep"));
    if pollstep {
        layout = paths.pgo_pollstep_layout();
    }
    // The race region's finishing runs inside `apply`, in place of its hazard patch, so the
    // gate's receipt covers the image the disc gets (see `patch_exe`).
    let patcher = output.join("wo-patcher.sh");
    write(
        &patcher,
        format!("#!/bin/sh\nexec '{}' patch-exe \"$@\"\n", self_exe()?.display()),
    )?;
    fs::set_permissions(&patcher, fs::Permissions::from_mode(0o755))?;
    let base = vec![
        arg(&tool),
        arg("apply"),
        arg("--crate"),
        arg(paths.root.join("game")),
        arg("--work"),
        arg(output.join("pgo-work")),
        arg("--profile"),
        arg(paths.pgo_profile_for(telemetry, pal)),
        arg("--linker-script"),
        arg(crate::overlay::linker_script(paths)?),
        arg("--patcher"),
        arg(&patcher),
    ];
    let mut attempts = Vec::new();
    let mut ordered = false;
    // WO_NO_LAYOUT: the unordered first link the layout search places (psoxide-test layout).
    let unordered = std::env::var_os("WO_NO_LAYOUT").is_some();
    if layout.exists() && !gatelock && !unordered {
        attempts.push((vec![arg("--layout"), arg(&layout)], "profi+order"));
    }
    attempts.push((Vec::new(), "profi"));
    let built = output.join("guest/mipsel-sony-psx/release").join(format!("{NAME}.exe"));
    for (extra, variant) in attempts {
        for index in 0..2 {
            for extension in ["exe", "map"] {
                let _ = fs::remove_file(linked_copy(&built, index).with_extension(extension));
            }
        }
        let mut command = base.clone();
        command.extend(extra);
        command.extend([arg("--variant"), arg(variant), arg("--")]);
        command.extend(cargo.iter().cloned());
        println!("+ {}", util::shown(&command));
        let status = util::command(&command, Some(&paths.root), Some(&env)).status()?;
        if status.success() {
            println!("pgo: built variant {variant}");
            ordered = variant == "profi+order";
            break;
        }
        if variant == "profi" {
            util::check_status(status, &command)?;
        }
        LAYOUT_REFUSED.store(true, Ordering::Relaxed);
        println!("pgo: {variant} refused (stale layout?); building profi");
        println!("{}", stale_layout_warning(telemetry));
    }
    let maps_dir = output.join("guest/mipsel-sony-psx/psoxide-pgo-maps");
    let mut maps = Vec::new();
    for entry in fs::read_dir(&maps_dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "map") {
            maps.push((fs::metadata(&path)?.modified()?, path));
        }
    }
    maps.sort_by_key(|(modified, _)| *modified);
    let (_, newest) = maps
        .pop()
        .ok_or_else(|| Error::new(format!("no link map in {}", maps_dir.display())))?;
    copy2(&newest, link_map)?;
    let exe = output.join(format!("{NAME}.exe"));
    copy2(&built, &exe)?;
    // The race region's tenants, which `patch_exe` wrote beside the built image.
    for which in ["play", "split"] {
        let to = crate::overlay::tenant_path(&exe, which);
        let _ = fs::remove_file(&to);
        let from = crate::overlay::tenant_path(&built, which);
        if from.exists() {
            copy2(&from, &to)?;
        }
    }
    let tools = hazards::tools(paths)?;
    hazards::scan(&tools, &exe, link_map)?;
    hazards::stack_guard(&tools, &exe, link_map)?;
    let order = output.join(format!("{NAME}.order"));
    let _ = fs::remove_file(&order);
    let _ = fs::remove_file(placed_path(&order));
    if ordered {
        shipped_order(paths, output, &built, &layout, &order)?;
    }
    Ok(exe)
}

/// The `.placed` sidecar psoxide-pgo writes next to an ordering file.
fn placed_path(order: &Path) -> PathBuf {
    PathBuf::from(format!("{}.placed", order.display()))
}

/// The ordering file the ship link followed, under a fixed name with its `.placed` sidecar, so
/// the harness can prove the link map followed it (psoxide-test's order guard). `psoxide-pgo
/// apply` writes the ordering file into its work dir but no sidecar, so this places the layout
/// again on the profi link `apply` placed it on (kept by `patch_exe`) with `psoxide-pgo place`,
/// and refuses unless that gives the very file the relink followed.
fn shipped_order(
    paths: &Paths,
    output: &Path,
    built: &Path,
    layout: &Path,
    order: &Path,
) -> Result<()> {
    let first = linked_copy(built, 0);
    let (first_exe, first_map) = (first.with_extension("exe"), first.with_extension("map"));
    if !first_exe.exists() || !first_map.exists() {
        let kept = first.display();
        return Err(Error::new(format!("the profi link {kept} was not kept for the order")));
    }
    let tool = pgo_tool(paths)?;
    run(
        &[
            arg(&tool),
            arg("place"),
            arg(layout),
            arg(&first_map),
            arg(&first_exe),
            arg(crate::overlay::linker_script(paths)?),
            arg(order),
        ],
        Some(&paths.root),
        None,
    )?;
    let text = read_text(order)?;
    let mut followed = false;
    for entry in fs::read_dir(output.join("pgo-work"))? {
        let path = entry?.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let candidate = name.starts_with("order-") && name.ends_with(".txt");
        if candidate && read_text(&path)? == text {
            followed = true;
        }
    }
    if !followed {
        return Err(Error::new(format!(
            "psoxide-pgo place gave {} an order the ship relink did not follow \
             (no matching order-*.txt in pgo-work)",
            order.display()
        )));
    }
    println!("pgo: shipped order {} (+ .placed), the file the relink followed", order.display());
    Ok(())
}

/// Where `patch_exe` keeps a copy of the `index`th link it patched in one `apply` run (0 the
/// first; the profi link of a profi+order build), without an extension.
fn linked_copy(exe: &Path, index: usize) -> PathBuf {
    // Not beside the image: psoxide-pgo takes every other `.exe` there for a module.
    let dir = exe.parent().and_then(Path::parent).unwrap_or(Path::new(".")).join("wo-linked");
    dir.join(format!("{NAME}-linked-{index}"))
}

/// `wo-tools patch-exe EXE --map MAP`: the hazard patch `psoxide-pgo apply --patcher` runs
/// in place of its own (the same `hazard-patch EXE --map MAP`), then the race region's
/// finishing (`overlay::finish`). Both happen before the gate's receipt is written, so the
/// image the disc is mastered from is the image the receipt covers.
pub fn patch_exe(argv: &[String]) -> Result<()> {
    let [exe, flag, map] = argv else {
        return Err(Error::new("usage: wo-tools patch-exe EXE --map MAP"));
    };
    if flag != "--map" {
        return Err(Error::new("usage: wo-tools patch-exe EXE --map MAP"));
    }
    // `apply` sets the guest's target directory for its children; the SDK's tools are built
    // in the SDK's own.
    std::env::remove_var("CARGO_TARGET_DIR");
    let tools = hazards::tools(&Paths::here())?;
    hazards::patch(&tools, Path::new(exe), Path::new(map))?;
    crate::overlay::finish(&tools, Path::new(exe), Path::new(map))?;
    // Keep each patched link of this `apply` run (`shipped_order` places the layout again on the
    // first). `compile_guest_pgo` removes the copies before each `apply` run.
    let exe = Path::new(exe);
    let first = linked_copy(exe, 0);
    let index = usize::from(first.with_extension("exe").exists());
    let keep = linked_copy(exe, index);
    if let Some(dir) = keep.parent() {
        fs::create_dir_all(dir)?;
    }
    copy2(exe, &keep.with_extension("exe"))?;
    copy2(Path::new(map), &keep.with_extension("map"))?;
    Ok(())
}

/// What `compile_guest` builds.
#[derive(Clone, Debug, Default)]
pub struct Guest {
    /// The instrumented build in build/telemetry.
    pub telemetry: bool,
    /// Fixed camera at this section (telemetry only).
    pub benchmark_section: Option<i128>,
    /// Extra Cargo features.
    pub features: Vec<String>,
    /// Soundtrack tracks on the disc.
    pub music_tracks: usize,
    /// Where each track's XA song sits (`music::Plan::map`; empty without music).
    pub music_map: String,
    /// Race this circuit (telemetry only).
    pub profile_circuit: Option<i128>,
    /// Race the Rapier class (telemetry only).
    pub profile_rapier: bool,
    /// Use the committed PGO profile when there is one.
    pub pgo: bool,
    /// Every pickup gives this weapon (telemetry only).
    pub test_weapon: Option<i128>,
}

/// Compile, patch and prove the guest; returns the exe.
pub fn compile_guest(paths: &Paths, guest: &Guest) -> Result<PathBuf> {
    if guest.features.iter().any(|feature| feature == "pal") && !paths.build.ends_with("comparison-pal") {
        return Err("PAL comparison builds require the dedicated comparison harness; shipping build driver accepts NTSC only".into());
    }
    let telemetry = guest.telemetry;
    let output = if telemetry {
        paths.build.join("telemetry")
    } else {
        paths.build.clone()
    };
    fs::create_dir_all(&output)?;
    let link_map = output.join(format!("{NAME}.map"));
    let mut env = util::environ();
    env.insert(arg("CARGO_TARGET_DIR"), arg(output.join("guest")));
    for key in [
        "RUSTFLAGS",
        "WO_BENCH_SECTION",
        "WO_PROFILE_CIRCUIT",
        "WO_PROFILE_RAPIER",
        "WO_TEST_WEAPON",
    ] {
        env.remove(&arg(key));
    }
    let manual = env.remove(&arg("WO_PROFILE_MANUAL"));
    if telemetry && manual.is_some_and(|m| !m.is_empty()) {
        env.insert(arg("WO_PROFILE_MANUAL"), arg("1"));
    }
    if let (true, Some(circuit)) = (telemetry, guest.profile_circuit) {
        env.insert(arg("WO_PROFILE_CIRCUIT"), arg(circuit.to_string()));
    }
    if telemetry && guest.profile_rapier {
        env.insert(arg("WO_PROFILE_RAPIER"), arg("1"));
    }
    if let (true, Some(weapon)) = (telemetry, guest.test_weapon) {
        env.insert(arg("WO_TEST_WEAPON"), arg(weapon.to_string()));
    }
    env.insert(arg("WO_MUSIC_TRACKS"), arg(guest.music_tracks.to_string()));
    env.insert(arg("WO_MUSIC_MAP"), arg(&guest.music_map));
    if let Some(section) = guest.benchmark_section {
        env.insert(arg("WO_BENCH_SECTION"), arg(section.to_string()));
    }
    let mut flags = panic_flags();
    flags.extend(delay_slot_flags(paths)?);
    flags.push(linker_flag()?);
    for script in crate::overlay::core_scripts(paths)? {
        flags.push(format!("-Clink-arg=-T{}", script.display()));
    }
    flags.push(format!(
        "-Clink-arg=-T{}",
        crate::overlay::linker_script(paths)?.display()
    ));
    flags.push("-Clink-arg=--oformat=binary".into());
    // The split screen's code runs where single player's race loop does
    // (overlay.rs): two sections at one run address.
    flags.push("-Clink-arg=--no-check-sections".into());
    flags.push(format!("-Clink-arg=-Map={}", link_map.display()));
    env.insert(arg("CARGO_ENCODED_RUSTFLAGS"), arg(flags.join("\x1f")));
    let game = paths.root.join("game");
    // Cargo restores a cached exe without relinking, and so without a map.
    if !link_map.exists() {
        run(
            &[
                arg("cargo"),
                arg("clean"),
                arg("--release"),
                arg("-p"),
                arg(NAME),
            ],
            Some(&game),
            Some(&env),
        )?;
    }
    let mut enabled = guest.features.clone();
    if telemetry {
        enabled.push("emulator-telemetry".into());
    }
    let feature_args = if enabled.is_empty() {
        Vec::new()
    } else {
        vec!["--features".to_string(), enabled.join(",")]
    };
    let pal = enabled.iter().any(|feature| feature == "pal");
    if guest.pgo && paths.pgo_profile_for(telemetry, pal).exists() {
        return compile_guest_pgo(paths, env, &output, &link_map, &feature_args, telemetry);
    }
    let mut command = vec![arg("cargo"), arg("build"), arg("--release")];
    command.extend(feature_args.iter().map(arg));
    run(&command, Some(&game), Some(&env))?;
    let exe = output.join(format!("{NAME}.exe"));
    copy2(
        &output
            .join("guest/mipsel-sony-psx/release")
            .join(format!("{NAME}.exe")),
        &exe,
    )?;
    // Patch, then prove: an unpatched exe runs fast and renders wrong.
    let tools = hazards::tools(paths)?;
    hazards::patch(&tools, &exe, &link_map)?;
    crate::overlay::finish(&tools, &exe, &link_map)?;
    hazards::scan(&tools, &exe, &link_map)?;
    // After the patch, so the guard follows trampolines to the real callees:
    // every scratchpad stack call tree must fit its region.
    hazards::stack_guard(&tools, &exe, &link_map)?;
    Ok(exe)
}

/// One CD-DA track of the user's disc: its raw file and its CUE indices.
pub type MusicTrack = (PathBuf, Vec<String>);

/// Preserve the user's separate raw CD-DA files and their real pregaps.
pub fn music_tracks(disc: &Path) -> Result<Vec<MusicTrack>> {
    if !disc
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cue"))
    {
        return Ok(Vec::new());
    }
    let text = read_text(disc)?;
    let parent = disc.parent().unwrap_or(Path::new(""));
    let mut files: Vec<(PathBuf, Vec<String>)> = Vec::new();
    for line in util::py_splitlines(&text) {
        if let Some(name) = file_binary(line) {
            files.push((parent.join(name), Vec::new()));
        } else if let Some(current) = files.last_mut() {
            current.1.push(line.trim().to_string());
        }
    }
    let mut tracks = Vec::new();
    for (source, lines) in files {
        let audio = lines.iter().filter(|l| is_audio_track(l)).count();
        if audio == 0 {
            continue;
        }
        if audio != 1 || lines.iter().filter(|l| l.starts_with("TRACK ")).count() != 1 {
            return Err(Error::new("CD-DA currently needs one raw BIN per audio track; use --no-music for a single-BIN source"));
        }
        let indices: Vec<String> = lines
            .iter()
            .filter(|l| l.starts_with("INDEX "))
            .cloned()
            .collect();
        if indices != ["INDEX 00 00:00:00", "INDEX 01 00:02:00"] {
            return Err(Error::new(
                "expected a two-second audio pregap in the source CUE",
            ));
        }
        if !source.is_file() || fs::metadata(&source)?.len() % 2352 != 0 {
            return Err(Error::new(format!(
                "invalid raw CD-DA file: {}",
                source.display()
            )));
        }
        tracks.push((resolve(&source), indices));
    }
    Ok(tracks)
}

/// `\s*FILE "(name)" BINARY\s*`, case-insensitively.
fn file_binary(line: &str) -> Option<&str> {
    let line = line.trim();
    let rest = strip_prefix_ci(line, "FILE \"")?;
    let (name, tail) = rest.split_once('"')?;
    if name.is_empty() || !tail.eq_ignore_ascii_case(" BINARY") {
        return None;
    }
    Some(name)
}

/// `TRACK \d+ AUDIO`, case-insensitively.
fn is_audio_track(line: &str) -> bool {
    let Some(rest) = strip_prefix_ci(line, "TRACK ") else {
        return false;
    };
    let Some((number, kind)) = rest.split_once(' ') else {
        return false;
    };
    !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
        && kind.eq_ignore_ascii_case("AUDIO")
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// Master `exe` into a BIN/CUE beside it: the XA song files inside the ISO
/// (`xa`). A `telemetry` image
/// carries a diagnostic gate receipt, which mkisopsx masters only when told it is one.
/// The disc's scene manifest (mkisopsx `--scenes`): WipEout's one program and its start scene.
const SCENES: &str = "program PSX.EXE -\nscene WIPEOUT PSX.EXE start\n";

pub fn master(
    paths: &Paths,
    exe: &Path,
    xa: &[PathBuf],
    telemetry: bool,
) -> Result<PathBuf> {
    let out = exe.with_extension("bin");
    // Every cooked track, its pixels, the menus and the sound bank ride in
    // WORLD.PAK (chunk ids in shared/wo-format).
    let mut command = vec![
        arg("cargo"),
        arg("run"),
        arg("--release"),
        arg("--manifest-path"),
        arg(paths.sdk.join("tools/mkisopsx/Cargo.toml")),
        arg("--"),
        arg("--exe"),
        arg(exe),
        arg("--out"),
        arg(&out),
        arg("--volume"),
        arg("WIPEOUTPSX"),
        arg("--world-pack-extra-dir"),
        arg(paths.root.join("data/tracks")),
    ];
    if telemetry {
        command.push(arg("--diag"));
    }
    // A scene disc: SCENES.TBL at LBA 22, the boot exe after it, and the resident core's image,
    // whose word FNV every program on the disc must carry (scene-system CORE-ABI section 1).
    // WipEout is one program with one scene; its menus and race code stay its own fixed regions,
    // read as WORLD.PAK chunks through the core (docs/OVERLAYS.md).
    let manifest = exe.with_extension("scenes");
    write(&manifest, SCENES)?;
    command.extend([
        arg("--scenes"),
        arg(&manifest),
        arg("--core-image"),
        arg(paths.sdk.join("sdk/crates/psx-core/prebuilt/psx-core.bin")),
    ]);
    command.extend(crate::overlay::pack_args(exe)?);
    // The intro movie's raw XA sectors (host/wo-cook, from the user's disc).
    let intro = paths.root.join("data/fmv/INTRO.STR");
    if intro.exists() {
        command.extend([arg("--xa-file"), arg(&intro)]);
    }
    for file in xa {
        command.extend([arg("--xa-file"), arg(file)]);
    }
    run(&command, None, None)?;
    Ok(out)
}

/// Every `FILE "..." BINARY` reference of a CUE.
pub fn cue_references(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("FILE \"") {
        let after = &rest[at + 6..];
        match after.find('"') {
            Some(end) if end > 0 && after[end + 1..].starts_with(" BINARY") => {
                found.push(after[..end].to_string());
                rest = &after[end + 1 + 7..];
            }
            _ => rest = &rest[at + 1..],
        }
    }
    found
}

fn same_file_state(source: &Path, destination: &Path) -> Result<bool> {
    if !destination.exists() {
        return Ok(false);
    }
    let (a, b) = (fs::metadata(source)?, fs::metadata(destination)?);
    Ok(a.len() == b.len() && a.modified()? == b.modified()?)
}

/// Replace `destination` through `<destination>.tmp`, removing the staged
/// file whatever happens.
fn staged_replace(destination: &Path, fill: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
    let mut staged = destination.as_os_str().to_os_string();
    staged.push(".tmp");
    let staged = PathBuf::from(staged);
    let result = fill(&staged).and_then(|()| fs::rename(&staged, destination).map_err(Error::from));
    let _ = fs::remove_file(&staged);
    result
}

/// Refresh the local playable library in `library` after mastering a
/// normal game build; returns the library CUE.
pub fn publish_playable(exe: &Path, library: &Path) -> Result<PathBuf> {
    let cue = exe.with_extension("cue");
    let source_bin = exe.with_extension("bin");
    let mut cue_text = read_universal(&cue)?;
    let references = cue_references(&cue_text);
    let bin_name = source_bin
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    if references.first() != bin_name.as_ref() {
        return Err(Error::new(
            "mastered CUE does not reference the expected BIN",
        ));
    }
    fs::create_dir_all(library)?;
    let mut sources = vec![
        (
            source_bin.clone(),
            library.join(format!("{PLAYABLE_NAME}.bin")),
        ),
        (
            exe.to_path_buf(),
            library.join(format!("{PLAYABLE_NAME}.exe")),
        ),
    ];
    let cue_dir = cue.parent().unwrap_or(Path::new(""));
    for (i, reference) in references.iter().enumerate() {
        let number = i + 1;
        let filename = if number == 1 {
            format!("{PLAYABLE_NAME}.bin")
        } else {
            format!("{PLAYABLE_NAME} (Music {number:02}).bin")
        };
        if number != 1 {
            sources.push((resolve(&cue_dir.join(reference)), library.join(&filename)));
        }
        cue_text = cue_text.replace(
            &format!("FILE \"{reference}\" BINARY"),
            &format!("FILE \"{filename}\" BINARY"),
        );
    }
    // Replace each file only after its copy completes. Publish the CUE last.
    for (source, destination) in &sources {
        if same_file_state(source, destination)? {
            continue;
        }
        staged_replace(destination, |staged| copy2(source, staged).map(|_| ()))?;
    }
    let destination = library.join(format!("{PLAYABLE_NAME}.cue"));
    staged_replace(&destination, |staged| write(staged, &cue_text))?;
    Ok(destination)
}

/// `wo-tools build`.
pub fn main(argv: &[String]) -> Result<()> {
    let mut paths = Paths::here();
    let default_source = paths
        .root
        .parent()
        .unwrap_or(Path::new(".."))
        .join("PSoXide");
    let parser = Parser::new("wo-tools build", "Build wipeout-psx: hydrate the pinned SDK, cook the user's disc, compile the guest,\npatch and prove its load-delay hazards, and master a BIN/CUE.\n\nThe disc path is remembered in .wopsx/disc.txt for later builds.")
        .value("--disc", "your original WipEout (USA) SCUS-94301 disc, as the Redump .cue with its .bin files (the European disc is accepted only with --comparison-pal); WO_DISC is the same")
        .value("--sdk-source", "PSoXide checkout holding the pinned revision (WO_SDK_SOURCE is the same)")
        .flag("--no-disc", "stop after the patched exe")
        .flag("--no-music", "omit the user's soundtrack (the XA song files)")
        .flag("--no-texture-pack", "cook only the disc's own textures, without the remaster computed from them")
        .flag("--telemetry", "instrumented build in build/telemetry (keeps the normal image separate)")
        .value("--benchmark-section", "fixed camera at section N, without timing HUD (telemetry only)")
        .value("--features", "extra Cargo features, comma-separated")
        .flag("--comparison-pal", "comparison-only PAL port in build/comparison-pal; never publish")
        .value("--profile-circuit", "telemetry only: race circuit N (0-6) instead of Altima VII")
        .flag("--profile-rapier", "telemetry only: race the Rapier class")
        .value("--test-weapon", "telemetry only: every pickup gives the player this weapon (rocket 1, missile 2, mine 3, electro bolt 5, shield 8, turbo 9)")
        .flag("--no-pgo", "plain build without the committed PGO profile")
        .flag("--no-publish", "leave the playable library copy alone");
    let args = parser.parse(argv)?;
    let telemetry = args.flag("--telemetry");
    let comparison_pal = args.flag("--comparison-pal");
    let mut features_text = args.value("--features").unwrap_or("").to_string();
    if features_text.split(',').any(|feature| feature == "pal") && !comparison_pal {
        return Err(parser.error("PAL is comparison-only; the shipping build command accepts NTSC only"));
    }
    if comparison_pal {
        paths.build = paths.build.join("comparison-pal");
        paths.state = paths.state.join("comparison-pal");
        if !features_text.split(',').any(|feature| feature == "pal") {
            if !features_text.is_empty() { features_text.push(','); }
            features_text.push_str("pal");
        }
    }
    // The gate build (game feature `gatelock`) is a separate image, never the playable one.
    let gatelock = features_text.split(',').any(|feature| feature == "gatelock");
    if gatelock {
        // The late-draw gate build (`gatelock,latedraw`) is a third image beside it.
        let dir = if features_text.split(',').any(|feature| feature == "latedraw") { "latedraw" } else { "gatelock" };
        paths.build = paths.build.join(dir);
        paths.state = paths.state.join(dir);
    }
    // The speed build (game feature `pollstep`): the ship code with its race clock on race frames,
    // a separate image for the speed window, never the playable one. It keeps the ship's layout.
    let pollstep = features_text.split(',').any(|feature| feature == "pollstep");
    if pollstep {
        paths.build = paths.build.join("pollstep");
        paths.state = paths.state.join("pollstep");
    }
    let benchmark_section = parser.int(&args, "--benchmark-section")?;
    let profile_circuit = parser.int(&args, "--profile-circuit")?;
    let test_weapon = parser.int(&args, "--test-weapon")?;
    if let Some(weapon) = test_weapon {
        if ![1, 2, 3, 5, 8, 9].contains(&weapon) {
            return Err(parser.error(format!(
                "argument --test-weapon: invalid choice: {weapon} (choose from 1, 2, 3, 5, 8, 9)"
            )));
        }
    }
    if features_text.split(',').any(|f| f == "emulator-telemetry") && !telemetry {
        return Err(parser.error("use --telemetry to keep instrumented images separate"));
    }
    if test_weapon.is_some() && !telemetry {
        return Err(parser.error("--test-weapon requires --telemetry"));
    }
    if benchmark_section.is_some_and(|s| !telemetry || !(0..=65535).contains(&s)) {
        return Err(
            parser.error("--benchmark-section requires --telemetry and a u16 section index")
        );
    }

    if !paths.state.is_dir() {
        fs::create_dir_all(&paths.state)?;
    }
    if !paths.build.is_dir() {
        fs::create_dir_all(&paths.build)?;
    }
    // `WO_SDK_SOURCE` stands for `--sdk-source` (same reason as `WO_DISC`).
    let env_source = std::env::var("WO_SDK_SOURCE").ok().filter(|v| !v.is_empty());
    let source = args
        .value("--sdk-source")
        .or(env_source.as_deref())
        .map_or(default_source, PathBuf::from);
    // SDK identity belongs to the shared pinned checkout, while each
    // comparison remembers its own input disc independently.
    hydrate(&Paths::at(paths.root.clone()), &source)?;
    let disc = disc_path(&paths, args.value("--disc"))?;
    let features: Vec<String> = features_text
        .split(',')
        .filter(|f| !f.is_empty())
        .map(str::to_string)
        .collect();
    let no_disc = args.flag("--no-disc");
    let tracks = if !args.flag("--no-music") && !no_disc {
        music_tracks(&disc)?
    } else {
        Vec::new()
    };
    // XA song files, built from the tracks (kept in build/music).
    let xa = if tracks.is_empty() {
        None
    } else {
        Some(crate::music::encode(&paths, &tracks)?)
    };
    let mut cook = vec![
        arg("cargo"),
        arg("run"),
        arg("--release"),
        arg("--manifest-path"),
        arg(paths.root.join("host/wo-cook/Cargo.toml")),
        arg("--"),
        arg("--disc"),
        arg(&disc),
        arg("--out"),
        arg(paths.root.join("data")),
    ];
    if args.flag("--no-texture-pack") {
        cook.push(arg("--no-pack"));
    }
    // The shipping cook takes only the US disc, checked by hash; the PAL
    // comparison profile takes the European one.
    if comparison_pal {
        cook.push(arg("--pal-comparison"));
    }
    run(&cook, None, None)?;
    let guest = Guest {
        telemetry,
        benchmark_section,
        features: features.clone(),
        music_tracks: tracks.len(),
        music_map: xa.as_ref().map_or(String::new(), |plan| plan.map.clone()),
        profile_circuit,
        profile_rapier: args.flag("--profile-rapier"),
        pgo: !args.flag("--no-pgo"),
        test_weapon,
    };
    let exe = compile_guest(&paths, &guest)?;
    if !no_disc {
        println!(
            "disc: {}",
            master(&paths, &exe, xa.as_ref().map_or(&[][..], |plan| &plan.files), telemetry)?.display()
        );
        if !telemetry
            && !comparison_pal
            && !args.flag("--no-publish")
            && !gatelock
            && !pollstep
            && !features.iter().any(|f| f.starts_with("benchmark-"))
        {
            println!(
                "playable: {}",
                publish_playable(&exe, &playable_dir())?.display()
            );
        }
    }
    // Last, where a tail of the log shows it: this image runs slower than
    // the profile allows.
    if LAYOUT_REFUSED.load(Ordering::Relaxed) {
        println!("{}", stale_layout_warning(telemetry));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn training_remembers_a_disc_without_a_previous_build() {
        let root = std::env::temp_dir().join(format!("wo-disc-path-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let paths = Paths::at(root);
        let cue = paths.root.join("WipEout (USA).cue");
        let selected = disc_path(&paths, Some(cue.to_str().unwrap()));
        let saved = fs::read_to_string(paths.state.join("disc.txt"));
        fs::remove_dir_all(&paths.root).unwrap();
        assert_eq!(selected.unwrap(), cue);
        assert_eq!(saved.unwrap().trim(), resolve(&cue).to_str().unwrap());
    }

    #[test]
    fn regional_profiles_never_fall_back_to_shipping() {
        let paths = Paths::at(PathBuf::from("/private/game"));
        assert_eq!(paths.pgo_profile_for(false, false), paths.root.join("pgo/wipeout.prof"));
        assert_eq!(paths.pgo_profile_for(false, true), paths.root.join("pgo/wipeout-pal.prof"));
        assert_eq!(paths.pgo_layout_for(true, true), paths.root.join("pgo/wipeout-pal-telemetry.layout"));
    }

    #[test]
    fn shipping_rejects_pal_before_hydration() {
        let error = main(&["--features".into(), "pal".into()]).unwrap_err().to_string();
        assert!(error.contains("shipping build command accepts NTSC only"), "{error}");
    }

    #[test]
    fn cue_lines() {
        assert_eq!(file_binary("  FILE \"a b.bin\" BINARY "), Some("a b.bin"));
        assert_eq!(file_binary("file \"x.bin\" binary"), Some("x.bin"));
        assert_eq!(file_binary("FILE \"x.bin\" WAVE"), None);
        assert!(is_audio_track("TRACK 02 AUDIO"));
        assert!(is_audio_track("track 2 audio"));
        assert!(!is_audio_track("TRACK 01 MODE2/2352"));
        assert_eq!(
            cue_references("FILE \"a.bin\" BINARY\nFILE \"b c.bin\" BINARY\n"),
            vec!["a.bin", "b c.bin"]
        );
    }
}
