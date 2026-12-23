use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const INPUTS: &[(&str, &str)] = &[
    ("Cargo.toml", include_str!("../Cargo.toml")),
    ("Cargo.lock", include_str!("../Cargo.lock")),
    ("reviewed.tsv", include_str!("../reviewed.tsv")),
    (
        "original-reviewed.tsv",
        include_str!("../original-reviewed.tsv"),
    ),
    ("coverage.tsv", include_str!("../coverage.tsv")),
    (
        "retail-reviewed.tsv",
        include_str!("../retail-reviewed.tsv"),
    ),
    (
        "original-evidence.tsv",
        include_str!("../original-evidence.tsv"),
    ),
    ("src/main.rs", include_str!("../src/main.rs")),
    ("src/executable.rs", include_str!("../src/executable.rs")),
    ("../../shared/wo-disc/src/iso.rs", include_str!("../../../shared/wo-disc/src/iso.rs")),
    ("../../shared/wo-disc/src/lzss.rs", include_str!("../../../shared/wo-disc/src/lzss.rs")),
    ("src/movie.rs", include_str!("../src/movie.rs")),
    (
        "src/original_receipt.rs",
        include_str!("../src/original_receipt.rs"),
    ),
    ("src/prm.rs", include_str!("../src/prm.rs")),
    ("src/sound.rs", include_str!("../src/sound.rs")),
    ("src/provenance.rs", include_str!("../src/provenance.rs")),
];

fn blob(bytes: &[u8]) -> Result<String, String> {
    let mut child = Command::new("git")
        .args(["hash-object", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    child
        .stdin
        .take()
        .ok_or("missing git stdin")?
        .write_all(bytes)
        .map_err(|e| e.to_string())?;
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("cannot fingerprint compiled census inputs".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}

pub fn verify(repo: &Path) -> Result<String, String> {
    verify_inputs(&repo.join("tools/census"), INPUTS)
}

fn verify_inputs(root: &Path, inputs: &[(&str, &str)]) -> Result<String, String> {
    let mut manifest = String::new();
    for &(path, embedded) in inputs {
        let current = fs::read(root.join(path))
            .map_err(|e| format!("cannot verify census tool input {path}: {e}"))?;
        if current != embedded.as_bytes() {
            return Err(format!(
                "stale compiled census input {path}; rebuild tool before adjudication"
            ));
        }
        manifest.push_str(&format!("{path}={}\n", blob(embedded.as_bytes())?));
    }
    blob(manifest.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_embedded_ledger_rejected_before_review() {
        let root = std::env::temp_dir().join(format!("census-provenance-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("reviewed.tsv"), "implemented").unwrap();
        let inputs = [("reviewed.tsv", "implemented")];
        let digest = verify_inputs(&root, &inputs).unwrap();
        assert_eq!(digest, verify_inputs(&root, &inputs).unwrap());
        fs::write(root.join("reviewed.tsv"), "partial").unwrap();
        assert!(verify_inputs(&root, &inputs)
            .unwrap_err()
            .contains("stale compiled"));
        fs::remove_file(root.join("reviewed.tsv")).unwrap();
        assert!(verify_inputs(&root, &inputs).is_err());
        fs::remove_dir(root).unwrap();
    }
}
