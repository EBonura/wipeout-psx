//! Wrapper around the retained regional capture executable. No emulator code.
use std::{collections::BTreeSet, env, fs, path::PathBuf, process::Command};

const PAL_TOOL_SHA: &str = "02e950095681e296da1da3247164a975e63d9f5dda9561d8b11022db20d333c0";
const PAL_CUE_SHA: &str = "2f0340d1560744c516bcdf1e8d7569f361db2c5c7cea7d790a5c470a0dacb05f";
const PAL_DATA_SHA: &str = "81b0e8aa5eabf48d736ef56031cdeb8f81e091cbdeec2543085d29ed691367b2";

#[derive(Clone, Debug)]
struct Entry {
    id: String,
    region: String,
    revision: String,
    names: [String; 4],
    layout: String,
}

fn entries(text: &str) -> Result<Vec<Entry>, String> {
    let mut ids = BTreeSet::new();
    let mut result = Vec::new();
    for line in text
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
    {
        let columns: Vec<_> = line.split('\t').collect();
        if columns.len() != 8 || !ids.insert(columns[0]) {
            return Err("region manifest requires eight columns and unique IDs".into());
        }
        if !matches!(columns[1], "PAL" | "NTSC") {
            return Err("region must be PAL or NTSC".into());
        }
        result.push(Entry {
            id: columns[0].into(),
            region: columns[1].into(),
            revision: columns[2].into(),
            names: std::array::from_fn(|index| columns[index + 3].into()),
            layout: columns[7].into(),
        });
    }
    Ok(result)
}

fn layout(entry: &Entry) -> Result<(), String> {
    if entry.layout == "-" {
        return Err(format!(
            "{} {}: no validated regional layout; capture refused",
            entry.region, entry.revision
        ));
    }
    // This retained executable has PAL addresses compiled into it. Merely
    // supplying a different layout string cannot make it safe for a US disc.
    if entry.region != "PAL"
        || entry.revision != "Europe-v1.1"
        || entry.layout != "pal-eu11-compact-v1"
    {
        return Err("layout has no verified retained capture adapter; PAL addresses cannot be used for NTSC".into());
    }
    Ok(())
}

#[derive(Debug)]
struct Plan {
    tool: PathBuf,
    args: Vec<String>,
    output: PathBuf,
    from: u64,
    end: u64,
}

fn plan(
    entry: &Entry,
    paths: &[PathBuf; 4],
    tool: PathBuf,
    run: &str,
    from: u64,
    end: u64,
) -> Result<Plan, String> {
    layout(entry)?;
    if run.is_empty()
        || !run
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err("run ID must contain only letters, digits, hyphen or underscore".into());
    }
    if end <= from || end - from > 10_000 {
        return Err("capture window must be 1..10000 ticks".into());
    }
    let output = paths[3].join(&entry.id).join(run);
    if output.exists() {
        return Err(format!(
            "existing corpus will not be overwritten: {}",
            output.display()
        ));
    }
    Ok(Plan {
        tool,
        args: vec![
            paths[0].display().to_string(),
            paths[1].display().to_string(),
            paths[2].display().to_string(),
            from.to_string(),
        ],
        output,
        from,
        end,
    })
}

fn digest(path: &std::path::Path) -> Result<String, String> {
    let output = Command::new("/usr/bin/shasum")
        .arg("-a")
        .arg("256")
        .arg(path)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!("cannot hash {}", path.display()));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .into())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("region-capture: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 7 || args.len() > 8 {
        return Err("usage: region-capture MANIFEST ENTRY RETAINED_TOOL RUN FROM END DISC_SHA256 [--execute]".into());
    }
    let execute = args.get(7).map(String::as_str);
    if execute.is_some() && execute != Some("--execute") {
        return Err("unknown argument".into());
    }
    let all = entries(&fs::read_to_string(&args[0]).map_err(|error| error.to_string())?)?;
    let entry = all
        .iter()
        .find(|entry| entry.id == args[1])
        .ok_or("unknown entry")?;
    layout(entry)?;
    let resolve = |name: &str| -> Result<PathBuf, String> {
        let path = PathBuf::from(env::var_os(name).ok_or_else(|| format!("set {name}"))?);
        if !path.is_absolute() {
            return Err(format!("{name} must be an absolute path"));
        }
        Ok(path)
    };
    let paths = [
        resolve(&entry.names[0])?,
        resolve(&entry.names[1])?,
        resolve(&entry.names[2])?,
        resolve(&entry.names[3])?,
    ];
    for other in all.iter().filter(|other| other.id != entry.id) {
        if let Some(root) = env::var_os(&other.names[3]) {
            if PathBuf::from(root) == paths[3] {
                return Err("regional output roots must be independent".into());
            }
        }
    }
    let plan = plan(
        entry,
        &paths,
        PathBuf::from(&args[2]),
        &args[3],
        args[4].parse().map_err(|_| "invalid FROM")?,
        args[5].parse().map_err(|_| "invalid END")?,
    )?;
    println!("region={} revision={} layout={} output={} from={} end={} comparison=PAL-port-vs-PAL-retail", entry.region, entry.revision, entry.layout, plan.output.display(), plan.from, plan.end);
    println!(
        "tool={:?} args={:?} COMPACT_GZIP=1 COMPACT_OUT={:?} CAPTURE_END_TICK={}",
        plan.tool,
        plan.args,
        plan.output.join("callbacks.wocb.gz"),
        plan.end
    );
    if execute.is_none() {
        return Ok(());
    }
    if env::var_os("POKES").is_some() {
        return Err("POKES must be unset for this capture wrapper".into());
    }
    if digest(&plan.tool)? != PAL_TOOL_SHA {
        return Err("retained capture executable mismatch".into());
    }
    if args[6] != PAL_CUE_SHA || digest(&paths[0])? != PAL_CUE_SHA {
        return Err("disc cue does not match the validated PAL revision".into());
    }
    let cue = fs::read_to_string(&paths[0]).map_err(|error| error.to_string())?;
    let file = cue
        .lines()
        .find(|line| line.trim_start().starts_with("FILE "))
        .and_then(|line| line.split('"').nth(1))
        .ok_or("cue has no quoted data file")?;
    let data = paths[0].parent().ok_or("cue parent missing")?.join(file);
    if digest(&data)? != PAL_DATA_SHA {
        return Err("data track does not match the validated PAL revision".into());
    }
    for path in &paths[..3] {
        if !path.is_file() {
            return Err(format!("missing input {}", path.display()));
        }
    }
    let parent = plan.output.parent().ok_or("missing output parent")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    fs::create_dir(&plan.output)
        .map_err(|error| format!("cannot reserve fresh capture directory: {error}"))?;
    let log = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(plan.output.join("capture.log"))
        .map_err(|error| error.to_string())?;
    let status = Command::new(&plan.tool)
        .args(&plan.args)
        .env("COMPACT_GZIP", "1")
        .env("COMPACT_OUT", plan.output.join("callbacks.wocb.gz"))
        .env("CAPTURE_END_TICK", plan.end.to_string())
        .env_remove("POKES")
        .stdout(log.try_clone().map_err(|error| error.to_string())?)
        .stderr(log)
        .status()
        .map_err(|error| error.to_string())?;
    if !status.success() {
        return Err("capture failed; partial directory preserved, choose a new run ID".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn inventory() -> Vec<Entry> {
        entries(include_str!("regions.tsv")).unwrap()
    }
    #[test]
    fn pal_command_keeps_disc_and_output_separate() {
        let entries = inventory();
        let paths =
            ["/disc/PAL.cue", "/state/PAL", "/press/PAL", "/capture/PAL"].map(PathBuf::from);
        let plan = plan(
            &entries[0],
            &paths,
            "/retained/capture".into(),
            "pilot",
            1045,
            1048,
        )
        .unwrap();
        assert_eq!(
            plan.args,
            ["/disc/PAL.cue", "/state/PAL", "/press/PAL", "1045"]
        );
        assert_eq!(plan.output, PathBuf::from("/capture/PAL/pal-eu11/pilot"));
    }
    #[test]
    fn ntsc_path_cannot_reuse_pal_layout() {
        let mut entry = inventory()[1].clone();
        let paths = ["/disc/US.cue", "/state/US", "/press/US", "/capture/US"].map(PathBuf::from);
        assert!(plan(
            &entry,
            &paths,
            "/retained/capture".into(),
            "pilot",
            1045,
            1048
        )
        .unwrap_err()
        .contains("no validated"));
        entry.layout = "pal-eu11-compact-v1".into();
        assert!(plan(
            &entry,
            &paths,
            "/retained/capture".into(),
            "pilot",
            1045,
            1048
        )
        .unwrap_err()
        .contains("PAL addresses"));
    }
    #[test]
    fn existing_corpus_is_preserved() {
        let root = env::temp_dir().join(format!("region-capture-test-{}", std::process::id()));
        let output = root.join("pal-eu11/existing");
        fs::create_dir_all(&output).unwrap();
        let paths = [
            PathBuf::from("/disc/PAL"),
            PathBuf::from("/state/PAL"),
            PathBuf::from("/press/PAL"),
            root.clone(),
        ];
        assert!(
            plan(&inventory()[0], &paths, "/tool".into(), "existing", 1, 2)
                .unwrap_err()
                .contains("not be overwritten")
        );
        fs::remove_dir_all(root).unwrap();
    }
}
