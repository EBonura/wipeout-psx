use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path},
    process::Command,
};

pub struct Proof {
    pub category: String,
    pub key: String,
    pub evidence: String,
}

fn relative_path(path: &str) -> Result<&Path, String> {
    let path = Path::new(path);
    if path.as_os_str().is_empty()
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err("original receipt path must stay inside its package".into());
    }
    Ok(path)
}

fn verify_files(root: &Path, bindings: &str) -> Result<bool, String> {
    for binding in bindings.split(';') {
        let (file, expected) = binding
            .split_once('=')
            .ok_or("bad original receipt binding")?;
        if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("bad original receipt SHA256".into());
        }
        let path = root.join(relative_path(file)?);
        if !path.is_file() {
            return Ok(false);
        }
        let output = Command::new("shasum")
            .args(["-a", "256"])
            .arg(path)
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success()
            || String::from_utf8_lossy(&output.stdout)
                .split_whitespace()
                .next()
                != Some(expected)
        {
            return Err(format!("stale original receipt: {file}"));
        }
    }
    Ok(true)
}

fn verify_ram(ram: &[u8], assertions: &str) -> Result<(), String> {
    if ram.len() != 2 * 1024 * 1024 {
        return Err("original RAM receipt must be exactly two MiB".into());
    }
    let mut offsets = BTreeSet::new();
    for assertion in assertions.split(';') {
        let (offset, value) = assertion
            .split_once('=')
            .ok_or("bad original RAM assertion")?;
        let offset = usize::from_str_radix(offset, 16).map_err(|_| "bad original RAM offset")?;
        let value = u8::from_str_radix(value, 16).map_err(|_| "bad original RAM byte")?;
        if !offsets.insert(offset) {
            return Err("duplicate original RAM assertion".into());
        }
        if ram.get(offset).copied() != Some(value) {
            return Err(format!("original RAM assertion failed at {offset:x}"));
        }
    }
    Ok(())
}

pub fn load(root: &Path, ledger: &str) -> Result<Vec<Proof>, String> {
    let mut proofs = Vec::new();
    let mut ids = BTreeSet::new();
    for line in ledger.lines().filter(|line| !line.is_empty()) {
        let fields: Vec<_> = line.split('\t').collect();
        if fields.len() != 6 {
            return Err("bad original receipt ledger row".into());
        }
        if !ids.insert((fields[0], fields[1])) {
            return Err("duplicate original receipt feature".into());
        }
        if !verify_files(root, fields[2])? {
            continue;
        }
        let ram = fs::read(root.join(relative_path(fields[3])?)).map_err(|e| e.to_string())?;
        if !fields[2].split(';').any(|binding| {
            binding
                .split_once('=')
                .is_some_and(|(path, _)| path == fields[3])
        }) {
            return Err("original RAM receipt is not digest-bound".into());
        }
        verify_ram(&ram, fields[4])?;
        proofs.push(Proof {
            category: fields[0].into(),
            key: fields[1].into(),
            evidence: fields[5].into(),
        });
    }
    Ok(proofs)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_ram_assertions_fail_closed() {
        let mut ram = vec![0; 2 * 1024 * 1024];
        ram[0x1f7046] = 1;
        assert!(verify_ram(&ram, "1f7046=01").is_ok());
        assert!(verify_ram(&ram, "1f7046=00").is_err());
        assert!(verify_ram(&ram, "200000=00").is_err());
        assert!(verify_ram(&ram, "1f7046=01;1f7046=01").is_err());
        assert!(verify_ram(&ram[..100], "0=00").is_err());
        assert!(relative_path("../ram.bin").is_err());
        assert!(relative_path("/ram.bin").is_err());
    }
    #[test]
    fn changed_original_receipt_invalidates_binding() {
        let root =
            std::env::temp_dir().join(format!("wipeout-original-receipt-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("receipt"), b"before").unwrap();
        let output = Command::new("shasum")
            .args(["-a", "256"])
            .arg(root.join("receipt"))
            .output()
            .unwrap();
        let hash = String::from_utf8(output.stdout)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_string();
        let binding = format!("receipt={hash}");
        assert!(verify_files(&root, &binding).unwrap());
        fs::write(root.join("receipt"), b"after").unwrap();
        assert!(verify_files(&root, &binding).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
