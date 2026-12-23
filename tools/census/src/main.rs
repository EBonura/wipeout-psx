mod executable;
use wo_disc::{iso, lzss};
mod movie;
mod original_receipt;
mod prm;
mod provenance;
mod sound;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug)]
struct Row {
    id: String,
    category: String,
    name: String,
    original: String,
    port: String,
    status: String,
    evidence: String,
    rank: u8,
    exercised: bool,
}
fn row(category: &str, id: &str, name: &str, original: &str, port: &str, rank: u8) -> Row {
    Row {
        id: format!("{category}:{id}"),
        category: category.into(), name: name.into(), original: original.into(),
        port: port.into(), status: "partial/unresolved".into(),
        evidence: "original applicability/runtime behavior not yet adjudicated; no per-feature journey receipt".into(),
        rank, exercised: false,
    }
}
fn read(p: &Path) -> Result<String, String> {
    fs::read(p)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .map_err(|e| format!("{}: {e}", p.display()))
}
fn esc(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t")
    )
}
fn fingerprints(root: &Path, paths: &[&str]) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    for path in paths {
        let o = Command::new("git")
            .arg("hash-object")
            .arg(root.join(path))
            .output()
            .map_err(|e| e.to_string())?;
        if !o.status.success() {
            return Err(format!("cannot fingerprint {path}"));
        }
        result.push(format!(
            "{path}={}",
            String::from_utf8_lossy(&o.stdout).trim()
        ));
    }
    result.sort();
    Ok(result)
}
fn retail_fingerprints(cue: &Path) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    for (label, path) in [
        ("cue", cue.to_path_buf()),
        ("data-track", iso::first_track(cue)?),
    ] {
        let o = Command::new("shasum")
            .args(["-a", "256"])
            .arg(&path)
            .output()
            .map_err(|e| e.to_string())?;
        if !o.status.success() {
            return Err(format!("cannot fingerprint retail {}", path.display()));
        }
        let text = String::from_utf8_lossy(&o.stdout);
        let hash = text
            .split_whitespace()
            .next()
            .ok_or("empty retail digest")?;
        result.push(format!("{label}={hash}"));
    }
    Ok(result)
}
fn original_bindings_fresh(root: &Path, ledger: &str) -> Result<bool, String> {
    for line in ledger.lines() {
        let (file, expected) = line.split_once('\t').ok_or("bad original ledger")?;
        let o = Command::new("git")
            .arg("hash-object")
            .arg(root.join(file))
            .output()
            .map_err(|e| e.to_string())?;
        if !o.status.success() || String::from_utf8_lossy(&o.stdout).trim() != expected {
            return Ok(false);
        }
    }
    Ok(true)
}
fn adjudicate(rows: &mut [Row], repo: &Path) -> Result<(), String> {
    let ledger = include_str!("../reviewed.tsv");
    for line in ledger
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let v: Vec<_> = line.split('\t').collect();
        if v.len() != 6 {
            return Err("invalid reviewed ledger".into());
        }
        let mut fresh = true;
        for binding in v[3].split(';') {
            let (path, hash) = binding.split_once('=').ok_or("bad source binding")?;
            let o = Command::new("git")
                .args(["-C", repo.to_str().ok_or("repo path")?, "hash-object", path])
                .output()
                .map_err(|e| e.to_string())?;
            fresh &= o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == hash;
        }
        for r in rows.iter_mut().filter(|r| {
            r.category == v[0]
                && (v[1] == "*"
                    || v[1]
                        .split('|')
                        .any(|id| r.id.split_once(':').map(|(_, key)| key) == Some(id)))
                && !r.id.ends_with("extraction-incomplete")
        }) {
            if fresh {
                r.status = v[2].into();
                r.port = v[4].into();
                r.evidence = format!(
                    "review: {}; journey no: no per-feature executed assertion receipt",
                    v[5]
                );
            } else {
                r.status = "partial/unresolved".into();
                r.evidence =
                    "review ledger stale: bound runtime contents changed; re-review required"
                        .into();
            }
        }
    }
    Ok(())
}
fn retained_coverage(rows: &mut [Row], repo: &Path) -> Result<(), String> {
    let Ok(root) = std::env::var("CENSUS_RECEIPTS") else {
        return Ok(());
    };
    let root = Path::new(&root);
    for line in include_str!("../coverage.tsv")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let v: Vec<_> = line.split('\t').collect();
        if v.len() != 9 {
            return Err("invalid coverage ledger".into());
        }
        let log = root.join(v[5]);
        let o = Command::new("shasum")
            .args(["-a", "256"])
            .arg(&log)
            .output()
            .map_err(|e| e.to_string())?;
        if !o.status.success()
            || String::from_utf8_lossy(&o.stdout).split_whitespace().next() != Some(v[6])
        {
            return Err(format!(
                "retained gate receipt digest mismatch: {}",
                log.display()
            ));
        }
        let o = Command::new("git")
            .args(["-C", repo.to_str().ok_or("repo path")?, "hash-object", v[3]])
            .output()
            .map_err(|e| e.to_string())?;
        let fresh = o.status.success()
            && String::from_utf8_lossy(&o.stdout).trim() == v[4]
            && receipt_source_fresh(repo, v[2])?;
        for r in rows.iter_mut().filter(|r| {
            r.category == v[0]
                && v[1]
                    .split('|')
                    .any(|key| r.id.split_once(':').map(|(_, id)| id) == Some(key))
        }) {
            if fresh && r.status == "implemented" {
                r.exercised = true;
                r.evidence = format!(
                    "{}; source {}; binary {}; {}",
                    log.display(),
                    v[2],
                    v[7],
                    v[8]
                );
            } else if !fresh {
                r.evidence.push_str("; retained journey invalidated: source/build inputs differ from receipt; fresh source-bound gate required");
            }
        }
    }
    Ok(())
}
fn receipt_source_fresh(repo: &Path, base: &str) -> Result<bool, String> {
    let paths = [
        ".",
        ":(exclude)tools/census",
        ":(exclude)docs",
        ":(exclude)README.md",
    ];
    let o = Command::new("git")
        .args([
            "-C",
            repo.to_str().ok_or("repo path")?,
            "diff",
            "--quiet",
            base,
            "--",
        ])
        .args(paths)
        .output()
        .map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Ok(false);
    }
    let o = Command::new("git")
        .args([
            "-C",
            repo.to_str().ok_or("repo path")?,
            "ls-files",
            "--others",
            "--exclude-standard",
            "--",
        ])
        .args(paths)
        .output()
        .map_err(|e| e.to_string())?;
    Ok(o.status.success() && o.stdout.is_empty())
}
fn validate_rows(rows: &[Row]) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for r in rows {
        if !seen.insert(&r.id) {
            return Err(format!("duplicate stable ID {}", r.id));
        }
    }
    Ok(())
}
fn numeric_array(text: &str, symbol: &str) -> Result<Vec<usize>, String> {
    let initializer = text
        .split_once(symbol)
        .and_then(|(_, t)| t.split_once('='))
        .map(|(_, t)| t.trim_start())
        .ok_or_else(|| format!("array declaration missing: {symbol}"))?;
    let close = match initializer.chars().next() {
        Some('{') => '}',
        Some('[') => ']',
        _ => return Err(format!("unsupported array initializer: {symbol}")),
    };
    let values = initializer[1..]
        .split_once(close)
        .map(|(t, _)| t)
        .ok_or_else(|| format!("unterminated array initializer: {symbol}"))?;
    values
        .split(',')
        .filter(|t| !t.trim().is_empty())
        .map(|t| {
            t.trim()
                .parse::<usize>()
                .map_err(|_| format!("non-numeric {symbol} entry"))
        })
        .collect()
}
fn attract_inventory(src: &Path) -> Result<Vec<Row>, String> {
    let mut rows = Vec::new();
    for (id, name, file, needle, port) in [
        (
            "initial-title-trigger",
            "First title idle trigger",
            "MAIN.C",
            "if (firstTime == 1)",
            "game/src/menus.rs:417",
        ),
        (
            "repeat-title-trigger",
            "Subsequent title idle trigger",
            "MAIN.C",
            "TOut = 5;",
            "game/src/menus.rs:417",
        ),
        (
            "menu-idle-trigger",
            "Menu idle starts demonstration",
            "MENUS.C",
            "if(andyTimeout >= TOut * 30)",
            "game/src/menus.rs:449",
        ),
        (
            "random-pilot",
            "Eight-pilot demonstration selection",
            "MAIN.C",
            "ownShip = randy() % 8;",
            "game/src/menus.rs:441",
        ),
        (
            "orbit-camera",
            "Attract circle camera",
            "CAMERA.C",
            "void UpdateCameraAttractCircle",
            "game/src/race.rs:1104",
        ),
        (
            "trackside-camera",
            "Attract static follow camera",
            "CAMERA.C",
            "void UpdateCameraStaticFollow",
            "game/src/race.rs:1097",
        ),
        (
            "credits-scroll",
            "Attract credits scroll",
            "CREDITS.C",
            "void ShowCredits",
            "game/src/play.rs:606",
        ),
        (
            "demo-autopilot",
            "Demonstration automatic ship control",
            "RACECTRL.C",
            "ctrlshipIndex[ownShip].update = UpdatePlayerShipNormStart;",
            "game/src/play.rs:108",
        ),
        (
            "demo-duration",
            "Demonstration duration and credits extension",
            "RACECTRL.C",
            "attractDelay = 60 * FR30;",
            "game/src/play.rs:139",
        ),
        (
            "exit-buttons",
            "Demonstration input exits",
            "RACECTRL.C",
            "if ((GetMenuKey(M_START))",
            "game/src/play.rs:139",
        ),
        (
            "return-title",
            "Demonstration returns to title",
            "RACECTRL.C",
            "gameData->defaultMenu = -2",
            "game/src/main.rs:240",
        ),
    ] {
        let text = read(&src.join(file))?;
        let line = text
            .lines()
            .position(|line| line.contains(needle))
            .ok_or_else(|| format!("attract source query absent: {file} {needle}"))?;
        let rank = if matches!(
            id,
            "initial-title-trigger"
                | "repeat-title-trigger"
                | "menu-idle-trigger"
                | "demo-autopilot"
                | "exit-buttons"
                | "demo-duration"
                | "return-title"
        ) {
            2
        } else {
            3
        };
        rows.push(row("attract",id,name,&format!("{file}:{}; source trigger/route candidate, PAL dispatch/timing corroboration pending",line+1),port,rank));
    }
    let main = read(&src.join("MAIN.C"))?;
    let start = main
        .find("switch (randy() % 6)")
        .ok_or("missing six-route attract selector")?;
    let end = main[start..]
        .find("#ifdef PC_DEMO")
        .ok_or("missing attract selector boundary")?
        + start;
    let routes: Vec<_> = main[start..end]
        .lines()
        .filter_map(|line| line.trim().strip_prefix("trackNo = "))
        .filter_map(|line| line.split(';').next()?.trim().parse::<u8>().ok())
        .collect();
    if routes != [2, 4, 1, 12, 8, 9] {
        return Err("original six-route attract mapping changed".into());
    }
    for (circuit, track) in routes.into_iter().enumerate() {
        rows.push(row("attract",&format!("route-c{circuit}-class0"),&format!("Venom circuit slot {circuit} demonstration"),&format!("MAIN.C:453-493; six-way selector maps slot {circuit} to retail TRACK{track:02}, Firestar excluded"),"game/src/menus.rs:441; game/src/main.rs:146",3));
    }
    Ok(rows)
}

fn score_schema_inventory(src: &Path) -> Result<Vec<Row>, String> {
    let header = read(&src.join("HISCORES.H"))?;
    for (name, expected) in [("NumNames", 5), ("nameLetters", 3), ("HiScoreTracks", 14)] {
        let value = header.lines().find_map(|line| {
            let parts: Vec<_> = line.split_whitespace().collect();
            (parts.first() == Some(&"#define") && parts.get(1) == Some(&name))
                .then(|| parts.get(2).and_then(|n| n.parse::<usize>().ok()))
                .flatten()
        });
        if value != Some(expected) {
            return Err(format!("original score schema constant changed: {name}"));
        }
    }
    let body = header
        .split_once("typedef struct")
        .ok_or("missing HiScores struct")?
        .1
        .split_once("}HiScores")
        .ok_or("missing HiScores boundary")?
        .0;
    let declarations: Vec<_> = body
        .lines()
        .filter_map(|line| line.split(';').next().filter(|_| line.contains(';')))
        .collect();
    let expected = [
        ("names", 0, 20, "charnames[NumNames][nameLetters+1]"),
        ("lapTimes", 20, 20, "intlapTimes[NumNames]"),
        ("lapTimesPilot", 40, 5, "signedcharlapTimesPilot[NumNames]"),
        ("position", 46, 10, "shortposition[NumNames]"),
        ("lapRecord", 56, 4, "intlapRecord"),
        ("lapRecordPilot", 60, 1, "signedcharlapRecordPilot"),
    ];
    if declarations.len() != expected.len() {
        return Err("unexpected original HiScores field count".into());
    }
    let mut rows = Vec::new();
    for (declaration, (field, offset, size, shape)) in declarations.into_iter().zip(expected) {
        let compact: String = declaration.chars().filter(|c| !c.is_whitespace()).collect();
        if compact != shape {
            return Err(format!("unsupported original score field shape: {field}"));
        }
        let token = declaration
            .split_whitespace()
            .last()
            .ok_or("empty score field")?
            .split('[')
            .next()
            .unwrap_or("");
        if token != field {
            return Err(format!(
                "original HiScores field changed: expected {field}, found {token}"
            ));
        }
        let line = header
            .lines()
            .position(|line| line.contains(declaration.trim()))
            .ok_or("score source location missing")?
            + 1;
        rows.push(row("save-field",&format!("score-table-{field}"),&format!("High-score table {field}"),&format!("HISCORES.H:{line}; original PSX ABI offset {offset}, {size} bytes per 64-byte HiScores; CARD.C:473 serializes 28 tables = 1792 bytes before PC options payload; HISCORES.C updates this field, PAL serialized layout pending; leaderboard persistence does not gate championship progression"),"game/src/progress.rs:22; game/src/saves.rs:189",3));
    }
    Ok(rows)
}

fn inventory(src: &Path, repo: &Path, disc: &Path) -> Result<(Vec<Row>, Vec<String>), String> {
    let mut rows = Vec::new();
    let mut ids = BTreeSet::new();
    let menus = read(&src.join("MENUS.C"))?;
    for (i, l) in menus.lines().enumerate() {
        let t = l.trim();
        if !t.starts_with("strcpy") || !t.contains("menuSystem[") {
            continue;
        }
        let Some(label) = t.split('"').nth(1) else {
            continue;
        };
        let Some(key) = t
            .split("menuSystem[")
            .nth(1)
            .and_then(|x| x.split(',').next())
        else {
            continue;
        };
        let index = key.split(']').next().unwrap_or("");
        let cat = if t.contains("menuTitle") {
            "menu"
        } else {
            match index {
                "1" => "circuit",
                "5" => "class",
                "6" => "team",
                "8" => "race-mode",
                "2" | "15" | "16" => "two-player",
                _ => "option",
            }
        };
        let cat = if index == "7" && !t.contains("menuTitle") {
            "ship"
        } else {
            cat
        };
        let key = if cat == "ship" {
            format!("{key}:{}", label.to_lowercase().replace(' ', "-"))
        } else {
            key.to_string()
        };
        let key = if ids.contains(&format!("{cat}:{key}")) {
            format!("{key}@{}", label.to_lowercase().replace(' ', "-"))
        } else {
            key
        };
        let id = format!("{cat}:{key}");
        if !ids.insert(id) {
            continue;
        }
        rows.push(row(
            cat,
            &key,
            label,
            &format!("MENUS.C:{}", i + 1),
            "game/src/menus.rs; game/src/options.rs (candidate)",
            if cat == "circuit" || cat == "race-mode" {
                1
            } else {
                3
            },
        ));
    }
    if rows.iter().filter(|r| r.category == "circuit").count() != 7 {
        return Err("expected seven circuit declarations; inventory extraction changed".into());
    }
    if rows.iter().filter(|r| r.category == "team").count() != 4 {
        return Err("expected four team declarations; inventory extraction changed".into());
    }
    let circuits: Vec<Row> = rows
        .iter()
        .filter(|r| r.category == "circuit")
        .cloned()
        .collect();
    let classes: Vec<Row> = rows
        .iter()
        .filter(|r| r.category == "class")
        .cloned()
        .collect();
    if classes.len() != 2 {
        return Err("expected two class declarations".into());
    }
    for (ci, c) in circuits.iter().enumerate() {
        for (ki, k) in classes.iter().enumerate() {
            rows.push(row(
                "circuit-class",
                &format!("c{ci}-class{ki}"),
                &format!("{} / {}", c.name, k.name),
                &format!("{}; {}", c.original, k.original),
                "game/src/race.rs; game/src/play.rs (candidate)",
                1,
            ));
        }
    }
    for (file, cat, port, start, end) in [
        (
            "WEAPON.H",
            "weapon-pickup",
            "game/src/weapons.rs",
            "#define ROCKET",
            "#define NO_OF_WEAPON_TYPES",
        ),
        (
            "SOUND.H",
            "sound-cue",
            "game/src/audio.rs",
            "#define SHIP_2_SHIP",
            "#define REMOTE\t",
        ),
    ] {
        let text = read(&src.join(file))?;
        let mut active = false;
        let mut n = 0;
        for (i, l) in text.lines().enumerate() {
            if l.split_whitespace().nth(1) == start.split_whitespace().nth(1) {
                active = true
            }
            if active && l.split_whitespace().nth(1) == end.split_whitespace().nth(1) {
                break;
            }
            if active && l.starts_with("#define") {
                let fields: Vec<_> = l.split_whitespace().collect();
                if fields.len() >= 3 {
                    rows.push(row(cat,fields[1],fields[1],&format!("{file}:{}; source declaration candidate, PAL reachability requires confirmation",i+1),port,2));
                    n += 1;
                }
            }
        }
        if n == 0 {
            return Err(format!("no {cat} extracted"));
        }
    }
    let card = read(&src.join("CARD.C"))?;
    let mut fields = BTreeSet::new();
    for (i, l) in card.lines().enumerate() {
        if !(458..522).contains(&(i + 1)) {
            continue;
        }
        let t = l.trim();
        if t.starts_with('*') && t.contains("=") {
            let rhs = t
                .split('=')
                .nth(1)
                .unwrap_or("")
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .trim_start_matches("gameData->");
            if !rhs.contains("ptr") && fields.insert(rhs.to_string()) {
                rows.push(row(
                    "save-field",
                    rhs,
                    rhs,
                    &format!(
                        "CARD.C:{}; PC-modified serialized schema, PAL corroboration pending",
                        i + 1
                    ),
                    "game/src/saves.rs; game/src/progress.rs (candidate)",
                    if matches!(
                        rhs,
                        "RapierClass" | "showBonusTrack" | "NumTracks" | "totalTracks"
                    ) {
                        1
                    } else {
                        3
                    },
                ));
            }
        }
        if l.contains("fwrite(scoreTable") {
            rows.push(row(
                "save-field",
                "score-table",
                "score-table",
                "CARD.C:473; array schema extraction pending",
                "game/src/saves.rs:199",
                3,
            ));
        }
    }
    let hud = read(&src.join("HUD.C"))?;
    rows.extend(score_schema_inventory(src)?);
    let mut hud_ids = BTreeSet::new();
    for (i, l) in hud.lines().enumerate() {
        if l.trim_start().starts_with("AddText") || l.trim_start().starts_with("CentreText") {
            if let Some(name) = l.split('"').nth(1) {
                if !name.is_empty() && hud_ids.insert(name.to_string()) {
                    rows.push(row(
                        "hud",
                        &format!("text-{}", name.to_lowercase().replace(' ', "-")),
                        name,
                        &format!(
                            "HUD.C:{}; conditional/platform applicability review pending",
                            i + 1
                        ),
                        "game/src/play.rs:561; game/src/results.rs; game/src/hud.rs",
                        3,
                    ));
                }
            }
        }
    }
    for (cat, file, port, needle) in [
        ("unlock", "HUD.C", "game/src/results.rs", "showBonusTrack"),
        ("unlock", "HUD.C", "game/src/results.rs", "RapierClass"),
        ("hud", "HUD.C", "game/src/render.rs", "UpdateRaceHud"),
    ] {
        let t = read(&src.join(file))?;
        let line = t.lines().position(|x| x.contains(needle));
        rows.push(row(
            cat,
            needle,
            needle,
            &format!(
                "{file}:{}",
                line.map(|x| (x + 1).to_string())
                    .unwrap_or("unresolved".into())
            ),
            port,
            1,
        ));
    }
    rows.extend(attract_inventory(src)?);
    let mut cd = iso::Disc::open(disc)?;
    let retail_fingerprints = retail_fingerprints(disc)?;
    let boot = executable::boot_path(&cd.read("SYSTEM.CNF")?)?;
    let boot_strings = executable::strings(&cd.read(&boot)?)?;
    for r in rows
        .iter_mut()
        .filter(|r| matches!(r.category.as_str(), "menu" | "option" | "hud"))
    {
        if let Some(offsets) = boot_strings.get(&r.name) {
            r.original.push_str(&format!("; retail {boot} exact NUL-terminated label at file offsets {offsets:?}; original presence only, dispatch remains unverified"));
        } else {
            r.original.push_str(&format!("; retail {boot} has no exact NUL-terminated label match; absence is not proof of missing original feature"));
        }
    }
    let effects = read(&src.join("EFFECTS.C"))?;
    let icons = lzss::archive(&cd.read("WIPEOUT/COMMON/WICONS.CMP")?)?;
    if icons.len() != 9 {
        return Err(format!(
            "retail weapon icon archive has {} images, expected 9",
            icons.len()
        ));
    }
    let mut icon_index = 0;
    let mut active = false;
    for (i, line) in effects.lines().enumerate() {
        if line.starts_with("void InitWeaponSprtIcons") {
            active = true
        }
        if active && line.contains("weaponIconTextures[") && line.contains("TextureTable[loc++]") {
            let kind = line
                .split("weaponIconTextures[")
                .nth(1)
                .and_then(|t| t.split('-').next())
                .ok_or("icon slot extraction changed")?;
            let image = icons
                .get(icon_index)
                .ok_or("original icon mapping exceeds retail archive")?;
            if image.get(..4) != Some(&[0x10, 0, 0, 0][..]) {
                return Err(format!("retail icon {icon_index} is not a TIM"));
            }
            rows.push(row("hud",&format!("weapon-icon-{kind}"),&format!("{kind} held-weapon icon"),&format!("EFFECTS.C:{} InitWeaponSprtIcons; AYRACE.C:474 DrawWeaponSprtIcons; retail WIPEOUT/COMMON/WICONS.CMP entry {icon_index}, {} TIM bytes; original pickup reachability separate",i+1,image.len()),"game/src/hud.rs:441; game/src/play.rs:617",3));
            icon_index += 1;
            if icon_index == 9 {
                break;
            }
        }
    }
    if icon_index != 9 {
        return Err("original icon mapping does not enumerate all nine retail entries".into());
    }
    for (id, name, file, needle, port) in [
        (
            "speedometer",
            "Speedometer face and speed bar",
            "HUD.C",
            "void fill_speedo",
            "game/src/hud.rs:390; game/src/play.rs:612",
        ),
        (
            "thrust-bar",
            "Speedometer additive thrust overlay",
            "HUD.C",
            "andy = (thrust/70)",
            "game/src/hud.rs:405; game/src/play.rs:612",
        ),
        (
            "championship-lives",
            "Remaining championship lives stars",
            "HUD.C",
            "void DisplayLives",
            "game/src/hud.rs:420; game/src/play.rs:615",
        ),
        (
            "target-reticle",
            "Weapon target lock reticle",
            "WEAPON.C",
            "void MissileLock",
            "game/src/hud.rs:450; game/src/play.rs:623",
        ),
        (
            "lap-clock",
            "Current lap clock",
            "HUD.C",
            "AddTime(shipIndex[ownShip].lapTimes[shipIndex[ownShip].lapNo-1]",
            "game/src/play.rs:674",
        ),
        (
            "completed-lap-times",
            "Completed lap time list",
            "HUD.C",
            "AddTime(shipIndex[ownShip].lapTimes[i-1]",
            "game/src/play.rs:685",
        ),
    ] {
        let text = read(&src.join(file))?;
        let line = text
            .lines()
            .position(|l| l.contains(needle))
            .ok_or_else(|| format!("HUD source extraction missing {needle}"))?;
        rows.push(row(
            "hud",
            id,
            name,
            &format!("{file}:{}; source call-site element", line + 1),
            port,
            3,
        ));
    }
    let ships = read(&src.join("SHIPS.C"))?;
    let order = numeric_array(&ships, "shipShapeOrder[8]")?;
    if order.len() != 8 || order.iter().copied().collect::<BTreeSet<_>>() != (0..8).collect() {
        return Err("original ship model order is not an eight-element permutation".into());
    }
    let models = prm::inventory(&cd.read("WIPEOUT/COMMON/ALLSH.PRM")?)?;
    if models.len() != 8 {
        return Err(format!(
            "retail ship roster has {} models, expected 8",
            models.len()
        ));
    }
    let port_order = numeric_array(&read(&repo.join("game/src/race.rs"))?, "MODEL_TO_PILOT")?;
    let mapping_matches =
        port_order.len() == 8 && (0..8).all(|pilot| port_order[order[pilot]] == pilot);
    let pilots: Vec<_> = rows.iter_mut().filter(|r| r.category == "ship").collect();
    if pilots.len() != 8 {
        return Err(format!(
            "original pilot roster has {} entries, expected 8",
            pilots.len()
        ));
    }
    for (pilot, r) in pilots.into_iter().enumerate() {
        let model = &models[order[pilot]];
        r.original.push_str(&format!("; MENUS.C:1329 team*2+pilot; SHIPS.C:76,203 shipShapeOrder maps pilot {pilot} to retail WIPEOUT/COMMON/ALLSH.PRM object {} at byte {}, model {}, {} vertices/{} primitives",order[pilot],model.offset,model.name,model.vertices,model.primitives));
    }
    let bank = cd.read("WIPEOUT/SOUND/WIPEOUT.VB")?;
    let sample_mapping = sound::program_samples(&cd.read("WIPEOUT/SOUND/WIPEOUT.VH")?)?;
    if sample_mapping.len() != 30
        || sample_mapping
            .iter()
            .enumerate()
            .any(|(i, sample)| usize::from(*sample) != i + 1)
    {
        return Err("retail VAB programs do not map one-to-one to thirty VB samples".into());
    }
    if bank.len() % 16 != 0 {
        return Err("retail sound bank is not ADPCM-block aligned".into());
    }
    let ends = bank.chunks_exact(16).filter(|b| b[1] & 1 != 0).count();
    if ends != 30 {
        return Err(format!("retail sound bank has {ends} samples, expected 30"));
    }
    if rows.iter().filter(|r| r.category == "sound-cue").count() != sample_mapping.len() {
        return Err("original cue declaration count differs from retail program count".into());
    }
    for (program, r) in rows
        .iter_mut()
        .filter(|r| r.category == "sound-cue")
        .enumerate()
    {
        r.original.push_str(&format!("; retail WIPEOUT/SOUND/WIPEOUT.VH program {program}, one tone, parent {program}, VAG {}; WIPEOUT.VB has 30 ADPCM sample endings, {} bytes; SDK structure evidence ../../PSX26/INCLUDE/LIBSND.H:58,77,92", sample_mapping[program], bank.len()));
        let aliases = match program {
            12 => "TURBO_SOUND",
            13 => "REMOTE, REMOTE2, REMOTE3",
            19 => "CROWD2",
            _ => "",
        };
        if !aliases.is_empty() {
            r.original.push_str(&format!("; SOUND.H:54-58 aliases {aliases} share this program and do not add distinct bank samples"));
        }
    }
    for r in rows.iter_mut().filter(|r| r.category == "circuit-class") {
        let mut parts = r.name.split(" / ");
        let c = parts.next().unwrap_or("");
        let k = parts.next().unwrap_or("");
        let circuits = [
            "ALTIMA VII",
            "KARBONIS V",
            "TERRAMAX",
            "KORODERA",
            "ARRIDOS IV",
            "SILVERSTREAM",
            "FIRESTAR",
        ];
        let idx = circuits
            .iter()
            .position(|x| *x == c)
            .ok_or("unknown circuit")?;
        let tracks = [[2, 3], [4, 5], [1, 6], [12, 7], [8, 11], [9, 13], [10, 14]];
        let track = tracks[idx][usize::from(k.starts_with("RAPIER"))];
        for suffix in ["TRACK.TRV", "TRACK.TRF", "TRACK.TRS"] {
            let p = format!("WIPEOUT/TRACK{track:02}/{suffix}");
            let data = cd.read(&p)?;
            if data.is_empty() {
                return Err(format!("empty required retail file {p}"));
            }
            r.original
                .push_str(&format!("; retail {p} {} bytes", data.len()));
        }
    }
    let retail_files = cd.inventory()?;
    let mut movie_references = BTreeMap::<String, Vec<String>>::new();
    for (path, _) in retail_files.iter().filter(|(path, _)| {
        path.eq_ignore_ascii_case(&boot) || path.to_ascii_uppercase().ends_with(".EXE")
    }) {
        let bytes = cd.read(path)?;
        for (name, offsets) in executable::strings(&bytes)? {
            let normalized = name
                .trim_start_matches('\\')
                .replace('\\', "/")
                .split(';')
                .next()
                .unwrap_or("")
                .to_ascii_uppercase();
            if ![".AV", ".STR", ".MOV", ".AVI", ".MPG", ".MPEG"]
                .iter()
                .any(|suffix| normalized.ends_with(suffix))
            {
                continue;
            }
            if !retail_files
                .iter()
                .any(|(file, _)| file.eq_ignore_ascii_case(&normalized))
            {
                return Err(format!(
                    "retail executable {path} movie reference {name:?} has no ISO entry"
                ));
            }
            for offset in offsets {
                let calls = executable::filename_calls(&bytes, offset)?;
                if calls.is_empty() {
                    return Err(format!("unsupported static movie reference {path}:{offset}: filename argument call not resolved"));
                }
                for (pc, target) in calls {
                    movie_references.entry(normalized.clone()).or_default().push(format!("retail {path} filename at byte {offset}, argument a0 consumed by JAL at {pc:08x} to {target:08x}; static playback reference, no execution claim"));
                }
            }
        }
    }
    let mut movies = 0;
    for (path, size) in retail_files {
        let upper = path.to_uppercase();
        if [".AV", ".STR", ".MOV", ".AVI", ".MPG", ".MPEG"]
            .iter()
            .any(|suffix| upper.ends_with(suffix))
        {
            let xa = cd
                .read_xa(&path)?
                .ok_or_else(|| format!("movie disappeared from retail ISO: {path}"))?;
            if xa.is_empty() {
                return Err(format!("empty retail XA movie {path}"));
            }
            let metadata = movie::inventory(&xa)?;
            let references = movie_references.remove(&upper).ok_or_else(|| {
                format!("retail movie {path} has no supported executable playback reference")
            })?;
            movies += 1;
            rows.push(row(
                "fmv",
                &path,
                &path,
                &format!(
                    "retail ISO:{path}, {size} bytes, {} XA sectors validated: {} complete sequential frames {}x{}, {} video/{} audio/{} other sectors; {}; exhaustive ISO movie entries and BOOT plus all EXE filename-call scan",
                    xa.len() / 2336,metadata.frames,metadata.width,metadata.height,metadata.video,metadata.audio,metadata.other,references.join("; ")
                ),
                "host/wo-cook/src/fmv.rs; game/src/intro.rs (candidate)",
                3,
            ));
        }
    }
    if movies == 0 || !movie_references.is_empty() {
        return Err("retail movie inventory/reference reconciliation incomplete".into());
    }
    let cue = read(disc)?;
    for (i, l) in cue.lines().enumerate() {
        if l.contains("TRACK") && l.contains("AUDIO") {
            rows.push(row(
                "music-cue",
                l.trim(),
                l.trim(),
                &format!("retail cue:{}", i + 1),
                "game/src/music.rs (candidate)",
                3,
            ));
        }
    }
    let blockers = [
        ("hud", "Next: reconcile PAL executable HUD dispatch with extracted HUD.C DrawHud/DisplayLives, WEAPON.C MissileLock and EFFECTS.C weapon sprites; distinguish PC-only frame-rate/player-link labels and conditional result/record messages. Text, speed/thrust, lives, lock, clocks and all nine retail weapon icons are now enumerated."),
        ("two-player", "Next: trace original MENUS.C MenuMaster/MenuSlave and retail executable serial menu dispatch; separate link-cable transport from split-screen replacement and confirm non-SINGLE weapon selection branches."),
        ("save-field", "HiScores source schema extracted: six fields, 64-byte PSX ABI record, 28 tables/1792 bytes; missing port pilot IDs and position bookkeeping explicit. Next: bind PAL executable WriteFile/LoadCardData offsets and card payload to distinguish PC 256-byte joystick/keycode options from PAL settings; header directory names and source WIN95 serializer are insufficient. Static configuration-address propagation was unbound; MenuControl/serializer register trace is required."),
        ("sound-cue", "Bank extraction complete: thirty dense VH programs map one-to-one to thirty VB samples; five SOUND.H aliases share programs 12/13/19. Next: bind PAL executable PlayNote/AdjustNote call sites for reverse/special voices and REMOTE/CROWD alias behaviors; bank presence alone does not prove reachable retail trigger or audible journey."),
        ("attract", "Trigger/route source inventory extracted: initial/subsequent title timers, menu idle, eight-pilot choice, six Venom routes, two camera modes, credits, duration and exit. Next: PAL MenuControl/oldmain register trace must bind firstTime/titleTimeout/andyTimeout branches and credits dispatch; MAIN/RACECTRL contain PC timing edits, so source constants cannot establish PAL trigger durations. Static absolute/config-address scans were insufficient; no speculative RAM fixture."),
        ("option", "Next: resolve original MENUS.C InitMenuSystem preprocessor branches against PAL executable menu tables and retail strings; exclude PC-only network/Windows/graphics/calibration options from required denominator."),
    ];
    for (category, next_step) in blockers {
        rows.push(row(
            "extraction",
            category,
            next_step,
            "original extraction incomplete",
            "unresolved",
            0,
        ));
    }
    for r in &mut rows {
        for p in r.port.split(';') {
            let p = p
                .trim()
                .split(' ')
                .next()
                .unwrap_or("")
                .split(':')
                .next()
                .unwrap_or("");
            if p.starts_with("game/") || p.starts_with("host/") {
                if !repo.join(p).is_file() {
                    r.status = "missing".into();
                    r.evidence = format!("candidate path absent: {p}");
                }
            }
        }
    }
    adjudicate(&mut rows, repo)?;
    let expected_retail: Vec<_> = include_str!("../retail-reviewed.tsv").lines().collect();
    if !retail_fingerprints
        .iter()
        .map(String::as_str)
        .eq(expected_retail.iter().copied())
    {
        for r in &mut rows {
            r.status = "partial/original-unresolved".into();
            r.evidence="retail revision differs from reviewed cue/data-track content; original applicability and PAL claims require re-adjudication".into();
        }
    }
    if !mapping_matches {
        for r in rows.iter_mut().filter(|r| r.category == "ship") {
            r.status = "partial".into();
            r.evidence="original pilot-to-retail-model mapping differs from port MODEL_TO_PILOT; reachable selection does not preserve original ship identity".into();
        }
    }
    if !original_bindings_fresh(src, include_str!("../original-reviewed.tsv"))? {
        for r in &mut rows {
            r.status = "partial/unresolved".into();
            r.evidence =
                "original review stale: input content changed; re-adjudication required".into();
        }
    }
    retained_coverage(&mut rows, repo)?;
    if retail_fingerprints
        .iter()
        .map(String::as_str)
        .eq(expected_retail.iter().copied())
        && original_bindings_fresh(src, include_str!("../original-reviewed.tsv"))?
    {
        if let Ok(package) = std::env::var("CENSUS_ORIGINAL_RECEIPTS") {
            for proof in original_receipt::load(
                Path::new(&package),
                include_str!("../original-evidence.tsv"),
            )? {
                let row = rows
                    .iter_mut()
                    .find(|row| {
                        row.category == proof.category
                            && row.id == format!("{}:{}", proof.category, proof.key)
                    })
                    .ok_or("original receipt feature no longer exists")?;
                row.original.push_str(&format!("; {}", proof.evidence));
            }
        }
    }
    validate_rows(&rows)?;
    rows.sort_by(|a, b| (a.rank, &a.id).cmp(&(b.rank, &b.id)));
    Ok((rows, retail_fingerprints))
}
fn run() -> Result<(), String> {
    let a: Vec<_> = std::env::args().collect();
    if a.len() != 5 {
        return Err(
            "usage: wipeout-census ORIGINAL_SOURCE_DIR RETAIL_CUE PORT_REPO OUTPUT_DIR".into(),
        );
    }
    let src = Path::new(&a[1]);
    let repo = Path::new(&a[3]);
    let tool_fingerprint = provenance::verify(repo)?;
    let out = PathBuf::from(&a[4]);
    fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let (rows, retail_fingerprints) = inventory(src, repo, Path::new(&a[2]))?;
    let sha = Command::new("git")
        .args(["-C", &a[3], "rev-parse", "HEAD"])
        .output()
        .map_err(|e| e.to_string())?;
    if !sha.status.success() {
        return Err("cannot bind port HEAD".into());
    }
    let sha = String::from_utf8_lossy(&sha.stdout).trim().to_string();
    let original_fingerprints = fingerprints(
        src,
        &[
            "MENUS.C",
            "HUD.C",
            "CARD.C",
            "SOUND.H",
            "WEAPON.H",
            "WEAPON.C",
            "SHIPS.C",
            "EFFECTS.C",
            "AYRACE.C",
        ],
    )?;
    let port_fingerprints = fingerprints(
        repo,
        &[
            "game/src/menus.rs",
            "game/src/main.rs",
            "game/src/play.rs",
            "game/src/race.rs",
            "game/src/ship.rs",
            "game/src/weapons.rs",
            "game/src/progress.rs",
            "game/src/saves.rs",
            "game/src/options.rs",
            "game/src/split.rs",
            "game/src/audio.rs",
            "game/src/music.rs",
            "game/src/hud.rs",
            "game/src/intro.rs",
            "shared/wo-format/src/lib.rs",
            "host/wo-cook/src/fmv.rs",
            "tests/sdk835-save.toml",
            "tests/sdk835-gameplay.toml",
        ],
    )?;
    let features: Vec<_> = rows.iter().filter(|r| r.category != "extraction").collect();
    let blockers = rows.len() - features.len();
    let total = features.len();
    let implemented = features
        .iter()
        .filter(|r| r.status == "implemented")
        .count();
    let unresolved = features
        .iter()
        .filter(|r| r.status.contains("unresolved"))
        .count();
    let exercised = features.iter().filter(|r| r.exercised).count();
    let queue = rows
        .iter()
        .filter(|r| r.status != "implemented" || !r.exercised)
        .count();
    let mut counts = BTreeMap::<String, usize>::new();
    for r in &rows {
        *counts.entry(r.category.clone()).or_default() += 1;
    }
    let mut md = format!(concat!(
        "# WipEout missing-feature census\n\nPort HEAD: {sha}. Compiled census input fingerprint (Git blob manifest): {tool_fingerprint}. Embedded inputs verified against inspected tree before adjudication. Original source: {}. Retail cue: {}.\n\n",
        "INCOMPLETE: this is a source-candidate inventory with confirmed retail circuit files, FMV and audio-track inventory. ",
        "PC-modified declarations are candidates until PAL reachability is corroborated. They must not be treated as confirmed required retail features. ",
        "Reviewed implementation means reachable port behavior, not exact retail parity. File digests invalidate stale reviews. ",
        "Retained save assertions prove fixture persistence only. No earned championship, earned Firestar unlock, whole-game completion or exact parity pass is claimed.\n\n",
        "Feature candidates {total} = implemented {implemented} + missing/partial {}. ",
        "Exercised {exercised} + unexercised {} = {total}. Unresolved feature evidence {unresolved}. ",
        "Extraction blockers {blockers} are separate from the feature denominator. Queue {queue} = {} feature gaps + {blockers} blockers.\n\n",
        "| Category | Total | Implemented | Missing/partial | Exercised | Unexercised | Unresolved |\n",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: |\n"
    ), src.display(),a[2],total-implemented,total-exercised,queue-blockers,
    tool_fingerprint=tool_fingerprint,sha=sha,total=total,implemented=implemented,exercised=exercised,unresolved=unresolved,blockers=blockers,queue=queue);
    for (c, n) in counts {
        let category: Vec<_> = rows.iter().filter(|r| r.category == c).collect();
        let implemented = category
            .iter()
            .filter(|r| r.status == "implemented")
            .count();
        let exercised = category.iter().filter(|r| r.exercised).count();
        let unresolved = category
            .iter()
            .filter(|r| r.status.contains("unresolved"))
            .count();
        md.push_str(&format!(
            "| {c} | {n} | {implemented} | {} | {exercised} | {} | {unresolved} |\n",
            n - implemented,
            n - exercised
        ));
    }
    md.push_str("\n| ID | Name | Original location | Port candidate/status | Journey |\n| --- | --- | --- | --- | --- |\n");
    let mut json=format!("{{\"schema\":1,\"complete\":false,\"original_denominator_complete\":false,\"port_head\":{},\"feature_candidates\":{total},\"extraction_blockers\":{blockers},\"implemented\":{implemented},\"exercised\":{exercised},\"unresolved_features\":{unresolved},\"queue_count\":{queue},\"queue\":[",esc(&sha));
    let mut first = true;
    for r in &rows {
        md.push_str(&format!(
            "| {} | {} | {} | {}: {} | {}: {} |\n",
            r.id,
            r.name.replace('|', "/"),
            r.original,
            r.status,
            r.port,
            if r.exercised { "yes (retained)" } else { "no" },
            r.evidence
        ));
        if r.status == "implemented" && r.exercised {
            continue;
        }
        if !first {
            json.push(',')
        }
        first = false;
        json.push_str(&format!("{{\"id\":{},\"category\":{},\"name\":{},\"original\":{},\"port_candidate\":{},\"status\":{},\"journey_exercised\":{},\"evidence\":{},\"rank\":{}}}",esc(&r.id),esc(&r.category),esc(&r.name),esc(&r.original),esc(&r.port),esc(&r.status),r.exercised,esc(&r.evidence),r.rank));
    }
    json.push_str("]}\n");
    json.pop();
    json.pop();
    json.push_str(&format!(
        ",\"original_content_fingerprints\":[{}],\"port_content_fingerprints\":[{}],\"retail_sha256\":[{}]}}\n",
        original_fingerprints
            .iter()
            .map(|v| esc(v))
            .collect::<Vec<_>>()
            .join(","),
        port_fingerprints
            .iter()
            .map(|v| esc(v))
            .collect::<Vec<_>>()
            .join(","),
        retail_fingerprints.iter().map(|v|esc(v)).collect::<Vec<_>>().join(",")
    ));
    md.push_str("\nContent fingerprints (git blob hashes, including working-tree contents):\n\n");
    for f in original_fingerprints
        .iter()
        .chain(port_fingerprints.iter())
        .chain(retail_fingerprints.iter())
    {
        md.push_str(&format!("- `{f}`\n"));
    }
    fs::write(out.join("MISSING-FEATURES-wipeout.md"), md).map_err(|e| e.to_string())?;
    fs::write(out.join("MISSING-FEATURES-wipeout.queue.json"), json).map_err(|e| e.to_string())?;
    println!("rows={} queue={queue} unresolved={unresolved} implemented={implemented} exercised={exercised}; extraction incomplete",rows.len());
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("CENSUS FAILED: {e}");
        let args: Vec<_> = std::env::args().collect();
        if let Some(out) = args.get(4) {
            let out = Path::new(out);
            if out.is_dir() {
                let _=fs::write(out.join("MISSING-FEATURES-wipeout.md"),format!("# WipEout census failed\n\nExtraction failed: {e}. No current verified counts. Previous inventory is invalidated; completeness is blocked.\n"));
                let _=fs::write(out.join("MISSING-FEATURES-wipeout.queue.json"),format!("{{\"schema\":1,\"complete\":false,\"extraction_failed\":true,\"error\":{},\"queue\":[{{\"id\":\"extraction:failed\",\"rank\":0}}]}}\n",esc(&e)));
            }
        }
        std::process::exit(1)
    } else {
        std::process::exit(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unsupported_score_schema_never_drops_fields() {
        let root = std::env::temp_dir().join(format!("census-score-schema-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let prefix="#define NumNames 5\n#define nameLetters 3\n#define HiScoreTracks 14\ntypedef struct {\n";
        fs::write(
            root.join("HISCORES.H"),
            format!("{prefix}int unexpected;\n}}HiScores;\n"),
        )
        .unwrap();
        assert!(score_schema_inventory(&root)
            .unwrap_err()
            .contains("field count"));
        let fields = (0..6)
            .map(|i| format!("int unexpected{i};\n"))
            .collect::<String>();
        fs::write(
            root.join("HISCORES.H"),
            format!("{prefix}{fields}}}HiScores;\n"),
        )
        .unwrap();
        assert!(score_schema_inventory(&root)
            .unwrap_err()
            .contains("field shape"));
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn numeric_array_accepts_explicit_c_and_rust_initializers() {
        assert_eq!(
            numeric_array("short order[3] = {2,0,1};", "order").unwrap(),
            vec![2, 0, 1]
        );
        assert_eq!(
            numeric_array(
                "const ORDER: [u8; 3] = [2,0,1,]; fn later() { wrong }",
                "ORDER"
            )
            .unwrap(),
            vec![2, 0, 1]
        );
        assert!(numeric_array(
            "const ORDER: [u8; 3] = something; fn later() { 2,0,1 }",
            "ORDER"
        )
        .is_err());
    }
    #[test]
    fn changed_retail_data_changes_provenance() {
        let root =
            std::env::temp_dir().join(format!("wipeout-census-retail-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("disc.cue"),
            "FILE \"data.bin\" BINARY\nTRACK 01 MODE2/2352\n",
        )
        .unwrap();
        fs::write(root.join("data.bin"), "first image").unwrap();
        let before = retail_fingerprints(&root.join("disc.cue")).unwrap();
        fs::write(root.join("data.bin"), "different image").unwrap();
        let after = retail_fingerprints(&root.join("disc.cue")).unwrap();
        assert_eq!(before[0], after[0]);
        assert_ne!(before[1], after[1]);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn missing_original_source_fails_visibly() {
        let absent = Path::new("/nonexistent/wipeout-census-original");
        assert!(inventory(absent, absent, absent)
            .unwrap_err()
            .contains("MENUS.C"));
    }
    #[test]
    fn duplicate_ids_fail_visibly() {
        let r = row("test", "same", "test", "original", "port", 1);
        assert!(validate_rows(&[r.clone(), r])
            .unwrap_err()
            .contains("duplicate"));
    }
    #[test]
    fn stale_review_never_certifies_implementation() {
        let mut rows = [row("team", "test", "test", "original", "port", 1)];
        adjudicate(&mut rows, Path::new("/nonexistent/wipeout-census-port")).unwrap();
        assert_eq!(rows[0].status, "partial/unresolved");
        assert!(rows[0].evidence.contains("stale"));
    }
    #[test]
    fn queue_order_is_deterministic() {
        let a = row("test", "a", "a", "original", "port", 2);
        let b = row("test", "b", "b", "original", "port", 1);
        let mut rows = vec![a, b];
        rows.sort_by(|a, b| (a.rank, &a.id).cmp(&(b.rank, &b.id)));
        assert_eq!(rows[0].id, "test:b");
        assert_eq!(rows[1].id, "test:a");
    }
    #[test]
    fn changed_original_invalidates_review() {
        let root =
            std::env::temp_dir().join(format!("wipeout-census-original-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("source.c"), "fixture one").unwrap();
        let hash = fingerprints(&root, &["source.c"]).unwrap();
        let ledger = hash[0].replace('=', "\t");
        assert!(original_bindings_fresh(&root, &ledger).unwrap());
        fs::write(root.join("source.c"), "fixture two").unwrap();
        assert!(!original_bindings_fresh(&root, &ledger).unwrap());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn altered_build_inputs_invalidate_retained_execution() {
        let root =
            std::env::temp_dir().join(format!("wipeout-census-build-{}", std::process::id()));
        fs::create_dir_all(root.join("game")).unwrap();
        fs::create_dir_all(root.join("tools/census")).unwrap();
        fs::write(root.join("game/Cargo.toml"), "fixture build").unwrap();
        for args in [
            vec!["init", "-q"],
            vec!["add", "."],
            vec![
                "-c",
                "user.name=Census Fixture",
                "-c",
                "user.email=census-fixture@example.invalid",
                "commit",
                "-q",
                "-m",
                "Test receipt fixture",
            ],
        ] {
            assert!(Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .status()
                .unwrap()
                .success());
        }
        assert!(receipt_source_fresh(&root, "HEAD").unwrap());
        fs::write(root.join("tools/census/note"), "allowed tool increment").unwrap();
        assert!(receipt_source_fresh(&root, "HEAD").unwrap());
        fs::write(root.join("game/Cargo.toml"), "changed feature").unwrap();
        assert!(!receipt_source_fresh(&root, "HEAD").unwrap());
        fs::write(root.join("game/Cargo.toml"), "fixture build").unwrap();
        fs::write(root.join("rust-toolchain.toml"), "changed compiler").unwrap();
        assert!(!receipt_source_fresh(&root, "HEAD").unwrap());
        fs::remove_dir_all(root).unwrap();
    }
}
