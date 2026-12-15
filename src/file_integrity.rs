//! Remember file hashes and warn when a file changes.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;

pub fn hash_file(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

pub fn compare(
    baseline: &BTreeMap<String, String>,
    current: &BTreeMap<String, Option<String>>,
) -> Vec<(String, &'static str)> {
    let mut changes = Vec::new();
    for (path, old_hash) in baseline {
        match current.get(path) {
            Some(Some(new_hash)) if new_hash == old_hash => {}
            Some(Some(_)) => changes.push((path.clone(), "changed")),
            _ => changes.push((path.clone(), "missing")),
        }
    }
    changes
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn init(baseline_path: &Path, files: &[String]) -> i32 {
    let mut lines = Vec::new();
    for file in files {
        match hash_file(Path::new(file)) {
            Ok(hash) => lines.push(format!("{hash}  {file}")),
            Err(error) => {
                eprintln!("cannot read {file}: {error}");
                return 1;
            }
        }
    }
    if let Err(error) = fs::write(baseline_path, lines.join("\n") + "\n") {
        eprintln!("cannot write baseline: {error}");
        return 1;
    }
    println!(
        "{{\"type\":\"file_integrity\",\"action\":\"init\",\"files\":{}}}",
        lines.len()
    );
    0
}

pub fn check(baseline_path: &Path) -> i32 {
    let Ok(text) = fs::read_to_string(baseline_path) else {
        eprintln!("cannot read baseline {}", baseline_path.display());
        return 1;
    };
    let mut baseline = BTreeMap::new();
    for line in text.lines() {
        if let Some((hash, path)) = line.split_once("  ") {
            baseline.insert(path.to_string(), hash.to_string());
        }
    }
    let current: BTreeMap<String, Option<String>> = baseline
        .keys()
        .map(|path| (path.clone(), hash_file(Path::new(path)).ok()))
        .collect();
    let changes = compare(&baseline, &current);
    for (path, status) in &changes {
        println!(
            "{{\"type\":\"file_integrity\",\"path\":\"{}\",\"status\":\"{status}\"}}",
            escape(path)
        );
    }
    eprintln!(
        "checked {} files, {} changed or missing",
        baseline.len(),
        changes.len()
    );
    if changes.is_empty() { 0 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_and_missing_files_warn() {
        let baseline = BTreeMap::from([
            ("a".to_string(), "1".to_string()),
            ("b".to_string(), "2".to_string()),
            ("c".to_string(), "3".to_string()),
        ]);
        let current = BTreeMap::from([
            ("a".to_string(), Some("1".to_string())),
            ("b".to_string(), Some("9".to_string())),
            ("c".to_string(), None),
        ]);
        let changes = compare(&baseline, &current);
        assert_eq!(changes.len(), 2);
        assert!(changes.contains(&("b".to_string(), "changed")));
        assert!(changes.contains(&("c".to_string(), "missing")));
    }

    #[test]
    fn hash_is_stable() {
        let path = std::env::temp_dir().join("io-gpu-monitor-hash-test");
        fs::write(&path, b"hello").unwrap();
        let hash = hash_file(&path).unwrap();
        assert_eq!(
            hash,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        let _ = fs::remove_file(path);
    }
}
