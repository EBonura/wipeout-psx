//! Patch and prove R3000 load-delay hazards over the exact linked `.text`.
//!
//! The SDK's hazard patcher and scanner guess which words of a PS-EXE are
//! code, and 4bpp texture bytes decode as plausible branches (0x11111111 is
//! `beq t0,s1`). The link map gives the real `.text` bounds, so both run
//! with `--text-only` and see only code. The tools are the pinned SDK's
//! `tools/psoxide-hazard` (`hazard-patch`, `hazard-scan`, `stack-guard`),
//! built from the hydrated `.psoxide` like mkisopsx and psoxide-pgo.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::build::Paths;
use crate::util::{self, arg, read_text, run, Error, Result};

/// `[__text_start, __text_end)` from a link map.
pub fn text_range(map_path: &Path) -> Result<(i64, i64)> {
    let text = read_text(map_path)?;
    let (mut lo, mut hi) = (None, None);
    for line in crate::util::py_splitlines(&text) {
        for (name, slot) in [("__text_start", &mut lo), ("__text_end", &mut hi)] {
            if defines(line, name) {
                let first = line.split_whitespace().next().unwrap_or("");
                *slot = Some(
                    i64::from_str_radix(first, 16)
                        .map_err(|_| Error::new(format!("bad map line: {line}")))?,
                );
            }
        }
    }
    let lo = lo.ok_or("__text_start missing from the link map")?;
    let hi = hi.ok_or("__text_end missing from the link map")?;
    if !(0x8001_0000 <= lo && lo < hi && hi <= 0x801F_8000) {
        return Err(Error::new(format!(
            "implausible .text bounds {lo:#x}..{hi:#x}"
        )));
    }
    Ok((lo, hi))
}

/// True when `line` has `\bNAME\s*=`.
fn defines(line: &str, name: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut from = 0;
    while let Some(at) = line[from..].find(name) {
        let start = from + at;
        let end = start + name.len();
        let boundary = line[..start].chars().next_back().is_none_or(|c| !word(c));
        if boundary && line[end..].trim_start().starts_with('=') {
            return true;
        }
        from = start + 1;
    }
    false
}

/// Build the SDK's post-link tools and return the directory holding them.
pub fn tools(paths: &Paths) -> Result<PathBuf> {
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
            arg("psoxide-hazard"),
        ],
        None,
        None,
    )?;
    Ok(target.join("release"))
}

/// `TOOL EXE --map MAP --text-only`, echoed; returns its exit success and
/// its output, which is also printed.
fn text_only(tools: &Path, tool: &str, exe: &Path, map_path: &Path) -> Result<(bool, String)> {
    let command: Vec<OsString> = vec![
        arg(tools.join(tool)),
        arg(exe),
        arg("--map"),
        arg(map_path),
        arg("--text-only"),
    ];
    println!("+ {}", util::shown(&command));
    let output = util::command(&command, None, None).output()?;
    let log = String::from_utf8_lossy(&output.stdout).into_owned();
    print!("{log}");
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    Ok((output.status.success(), log))
}

/// Patch every hazard in `.text`, in place.
pub fn patch(tools: &Path, exe: &Path, map_path: &Path) -> Result<()> {
    let (ok, _) = text_only(tools, "hazard-patch", exe, map_path)?;
    if !ok {
        return Err(Error::new("hazard patch failed"));
    }
    Ok(())
}

/// Prove `.text` free of hazards.
pub fn scan(tools: &Path, exe: &Path, map_path: &Path) -> Result<()> {
    let (lo, hi) = text_range(map_path)?;
    let (ok, log) = text_only(tools, "hazard-scan", exe, map_path)?;
    if !ok
        || !log
            .trim()
            .ends_with(&format!("0 hazards in {}", exe.display()))
    {
        return Err(Error::new("hazard scan failed"));
    }
    println!("proven: 0 hazards in .text {lo:#x}..{hi:#x}");
    Ok(())
}

/// The SDK's stack guard: every scratchpad stack call tree must fit its
/// region (after the patch, so it follows trampolines to the real callees).
pub fn stack_guard(tools: &Path, exe: &Path, map_path: &Path) -> Result<()> {
    run(
        &[arg(tools.join("stack-guard")), arg(exe), arg(map_path)],
        None,
        None,
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn map_symbols_need_a_word_boundary() {
        assert!(super::defines(
            "        80010000                __text_start = .",
            "__text_start"
        ));
        assert!(!super::defines(
            "        80010000                x__text_start = .",
            "__text_start"
        ));
        assert!(!super::defines(
            "        80010000                __text_start_x = .",
            "__text_start"
        ));
    }
}
