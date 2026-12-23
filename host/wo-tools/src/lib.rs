//! Build driver and measurement tools for wipeout-psx, one binary with a
//! subcommand each (`cargo wo <command> --help` from the repository root).

pub mod args;
pub mod audit_projection;
pub mod audit_textures;
pub mod build;
pub mod check_cadence;
pub mod compare_profiles;
pub mod csv;
pub mod hazards;
pub mod json;
pub mod layout_routes;
pub mod link;
pub mod music;
pub mod overlay;
pub mod pgo_refresh;
pub mod profile;
pub mod profile_normal;
pub mod survey_tracks;
pub mod test_graphics;
pub mod util;

/// A command's entry point: its arguments, without the command name.
pub type Command = fn(&[String]) -> util::Result<()>;

/// Every command: its name, what it does, and its entry point.
pub const COMMANDS: [(&str, &str, Command); 11] = [
    (
        "test",
        "run the WipEout journey and exact graphics goldens with the hardware matrix",
        test_graphics::main,
    ),
    (
        "build",
        "hydrate the SDK, cook the disc, compile, prove hazards, master BIN/CUE",
        build::main,
    ),
    (
        "patch-exe",
        "psoxide-pgo apply's patcher: hazard patch, then the race region's finish",
        build::patch_exe,
    ),
    (
        "profile",
        "build and capture a telemetry fly-through",
        profile::main,
    ),
    (
        "profile-normal",
        "capture the normal image and check display cadence",
        profile_normal::main,
    ),
    (
        "compare-profiles",
        "compare two deterministic renderer captures",
        compare_profiles::main,
    ),
    (
        "check-cadence",
        "require one display flip per VBlank over a capture",
        check_cadence::main,
    ),
    (
        "survey-tracks",
        "capture full laps of every cooked track",
        survey_tracks::main,
    ),
    (
        "pgo-refresh",
        "regenerate the committed PGO profiles and layouts",
        pgo_refresh::main,
    ),
    (
        "audit-textures",
        "inventory the TIM images on the user's disc",
        audit_textures::main,
    ),
    (
        "audit-projection",
        "measure texel magnification from GP0 captures",
        audit_projection::main,
    ),
];

/// Run the command line `args` (without the program name); returns the
/// exit status.
pub fn main(args: &[String]) -> i32 {
    let usage = || {
        let mut text = String::from("usage: wo-tools <command> [options]\n\ncommands:\n");
        for (name, about, _) in COMMANDS {
            text += &format!("  {name:<18}{about}\n");
        }
        text
    };
    let Some(command) = args.first() else {
        eprint!("{}", usage());
        return 2;
    };
    // rustc runs this binary as the guest's linker (link.rs).
    if command == "-flavor" {
        return match link::main(args) {
            Ok(()) => 0,
            Err(error) => {
                if !error.message.is_empty() {
                    eprintln!("{}", error.message);
                }
                error.status
            }
        };
    }
    if command == "-h" || command == "--help" {
        print!("{}", usage());
        return 0;
    }
    let Some((_, _, run)) = COMMANDS.iter().find(|(name, _, _)| name == command) else {
        eprint!("unknown command {command:?}\n\n{}", usage());
        return 2;
    };
    match run(&args[1..]) {
        Ok(()) => 0,
        Err(error) => {
            use std::io::Write;
            let _ = std::io::stdout().flush();
            if !error.message.is_empty() {
                eprintln!("{}", error.message);
            }
            error.status
        }
    }
}
