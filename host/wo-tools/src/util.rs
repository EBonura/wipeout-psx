//! Errors, the repository root, child processes and file helpers shared by
//! every command.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use sha2::{Digest, Sha256};

/// A failed command: the message for stderr and the exit status (1, or 2
/// for a bad command line).
#[derive(Debug)]
pub struct Error {
    /// What went wrong.
    pub message: String,
    /// The process exit status.
    pub status: i32,
}

impl Error {
    /// A failure with exit status 1.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: 1,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::new(error.to_string())
    }
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for Error {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

/// Result with [`Error`].
pub type Result<T> = std::result::Result<T, Error>;

/// Fail with `message` unless `condition` holds.
pub fn ensure(condition: bool, message: impl FnOnce() -> String) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(Error::new(message()))
    }
}

/// The repository root: this crate lives in `host/wo-tools`.
pub fn root() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    here.canonicalize().unwrap_or(here)
}

/// `path` made absolute with symlinks resolved where it exists, like
/// Python's `Path.resolve()`.
pub fn resolve(path: &Path) -> PathBuf {
    path.canonicalize()
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

/// A child process's environment: the parent's, edited.
pub type Env = BTreeMap<OsString, OsString>;

/// This process's environment.
pub fn environ() -> Env {
    std::env::vars_os().collect()
}

/// One argument of a command line.
pub fn arg(value: impl AsRef<std::ffi::OsStr>) -> OsString {
    value.as_ref().to_os_string()
}

/// A command line as the build log shows it: `+ prog arg ...`.
pub fn shown(args: &[OsString]) -> String {
    let words: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    words.join(" ")
}

/// A command for `args`, optionally in `cwd` with exactly `env`.
pub fn command(args: &[OsString], cwd: Option<&Path>, env: Option<&Env>) -> Command {
    let mut command = Command::new(&args[0]);
    command.args(&args[1..]);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    if let Some(env) = env {
        command.env_clear().envs(env);
    }
    command
}

/// Fail unless `status` is success.
pub fn check_status(status: ExitStatus, args: &[OsString]) -> Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(Error::new(format!(
            "command failed ({status}): {}",
            shown(args)
        )))
    }
}

/// Echo `args` as `+ ...`, run them and fail on a non-zero exit.
pub fn run(args: &[OsString], cwd: Option<&Path>, env: Option<&Env>) -> Result<()> {
    println!("+ {}", shown(args));
    io::stdout().flush()?;
    let status = command(args, cwd, env).status()?;
    check_status(status, args)
}

/// Run `args` with stdout and stderr both appended to `log`.
pub fn run_logged(
    args: &[OsString],
    cwd: Option<&Path>,
    env: Option<&Env>,
    log: &Path,
) -> Result<()> {
    let file = fs::File::create(log)?;
    let status = command(args, cwd, env)
        .stdout(Stdio::from(file.try_clone()?))
        .stderr(Stdio::from(file))
        .status()?;
    check_status(status, args)
}

/// The SHA-256 of `bytes`, lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The SHA-256 of the file at `path`, lowercase hex.
pub fn digest(path: &Path) -> Result<String> {
    Ok(sha256_hex(&read(path)?))
}

/// The bytes of `path`; the error names the file.
pub fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|e| Error::new(format!("{}: {e}", path.display())))
}

/// The text of `path`; the error names the file.
pub fn read_text(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|e| Error::new(format!("{}: {e}", path.display())))
}

/// Write `bytes` to `path`; the error names the file.
pub fn write(path: &Path, bytes: impl AsRef<[u8]>) -> Result<()> {
    fs::write(path, bytes).map_err(|e| Error::new(format!("{}: {e}", path.display())))
}

/// Copy `source` to `destination` with its permission bits and its access
/// and modification times, like Python's `shutil.copy2`. A directory
/// destination receives a file of the same name. Returns the file written.
pub fn copy2(source: &Path, destination: &Path) -> Result<PathBuf> {
    let destination = if destination.is_dir() {
        destination.join(source.file_name().ok_or("copy source has no name")?)
    } else {
        destination.to_path_buf()
    };
    fs::copy(source, &destination).map_err(|e| {
        Error::new(format!(
            "copy {} -> {}: {e}",
            source.display(),
            destination.display()
        ))
    })?;
    let meta = fs::metadata(source)?;
    let times = fs::FileTimes::new()
        .set_accessed(meta.accessed()?)
        .set_modified(meta.modified()?);
    fs::File::options()
        .write(true)
        .open(&destination)?
        .set_times(times)?;
    Ok(destination)
}

/// `root.rglob(pattern)` in Python 3.13's order (only `*` and `*.ext`
/// patterns): the root's matching children in directory order, then a
/// depth-first walk that pops the most recently found directory and lists
/// the matching children of each subdirectory as it meets it. Symlinked
/// directories are not entered.
pub fn py_rglob(root: &Path, suffix: Option<&str>) -> Result<Vec<PathBuf>> {
    let matches = |path: &Path| match suffix {
        None => true,
        Some(suffix) => path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().ends_with(suffix)),
    };
    let children = |dir: &Path| -> Vec<PathBuf> {
        match fs::read_dir(dir) {
            Ok(entries) => entries.filter_map(|e| e.ok()).map(|e| e.path()).collect(),
            Err(_) => Vec::new(),
        }
    };
    let is_dir = |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
    let mut found: Vec<PathBuf> = children(root).into_iter().filter(|p| matches(p)).collect();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in children(&dir) {
            if is_dir(&entry) {
                found.extend(children(&entry).into_iter().filter(|p| matches(p)));
                stack.push(entry);
            }
        }
    }
    Ok(found)
}

/// Python's `str.splitlines()`: split on every line boundary Python
/// recognises, without the terminators.
pub fn py_splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let boundary = matches!(
            c,
            '\n' | '\r'
                | '\x0b'
                | '\x0c'
                | '\x1c'
                | '\x1d'
                | '\x1e'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if boundary {
            lines.push(&text[start..i]);
            let mut end = i + c.len_utf8();
            if c == '\r' {
                if let Some(&(j, '\n')) = chars.peek() {
                    chars.next();
                    end = j + 1;
                }
            }
            start = end;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Python's true division of two integers, correctly rounded. Exact while
/// both fit in 53 bits, which every cycle count here does.
pub fn true_div(a: i128, b: i128) -> f64 {
    a as f64 / b as f64
}

/// The text of `path` with every `\r\n` and lone `\r` turned into `\n`,
/// as Python's `Path.read_text()` returns it.
pub fn read_universal(path: &Path) -> Result<String> {
    Ok(read_text(path)?.replace("\r\n", "\n").replace('\r', "\n"))
}
