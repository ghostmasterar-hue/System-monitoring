//! Watch places where programs hide to run again later.
//!
//! Cron jobs, systemd units, and SSH keys are common hiding spots.
//! A new or changed file there is worth a look.

use crate::file_integrity::hash_file;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const PLACES: &[&str] = &[
    "etc/crontab",
    "etc/cron.d",
    "etc/cron.daily",
    "etc/cron.hourly",
    "etc/systemd/system",
    "etc/ssh/authorized_keys",
    "root/.ssh/authorized_keys",
    "var/spool/cron/crontabs",
];

fn collect(path: &Path, out: &mut Vec<PathBuf>) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.is_file() {
        out.push(path.to_path_buf());
    } else if meta.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                collect(&entry.path(), out);
            }
        }
    }
}

pub fn scan(root: &Path) -> BTreeMap<String, String> {
    let mut files = Vec::new();
    for place in PLACES {
        collect(&root.join(place), &mut files);
    }
    // Home SSH keys: /home/*/.ssh/authorized_keys
    if let Ok(homes) = fs::read_dir(root.join("home")) {
        for home in homes.flatten() {
            collect(&home.path().join(".ssh/authorized_keys"), &mut files);
        }
    }
    files.sort();
    files.dedup();
    files
        .into_iter()
        .filter_map(|path| {
            hash_file(&path)
                .ok()
                .map(|hash| (path.to_string_lossy().into_owned(), hash))
        })
        .collect()
}

pub fn compare(
    baseline: &BTreeMap<String, String>,
    current: &BTreeMap<String, String>,
) -> Vec<(String, &'static str)> {
    let mut changes = Vec::new();
    for (path, hash) in current {
        match baseline.get(path) {
            None => changes.push((path.clone(), "persistence_added")),
            Some(old) if old != hash => {
                changes.push((path.clone(), "persistence_changed"))
            }
            _ => {}
        }
    }
    for path in baseline.keys() {
        if !current.contains_key(path) {
            changes.push((path.clone(), "persistence_removed"));
        }
    }
    changes
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn run(action: &str, baseline_path: &Path, root: &Path) -> i32 {
    let current = scan(root);
    match action {
        "list" => {
            for path in current.keys() {
                println!(
                    "{{\"type\":\"persistence_watch\",\"path\":\"{}\"}}",
                    escape(path)
                );
            }
            eprintln!("found {} persistence files", current.len());
            0
        }
        "init" => {
            let lines: Vec<String> = current
                .iter()
                .map(|(path, hash)| format!("{hash}  {path}"))
                .collect();
            if fs::write(baseline_path, lines.join("\n") + "\n").is_err() {
                eprintln!("cannot write baseline");
                return 1;
            }
            println!(
                "{{\"type\":\"persistence_watch\",\"action\":\"init\",\"files\":{}}}",
                current.len()
            );
            0
        }
        "check" => {
            let Ok(text) = fs::read_to_string(baseline_path) else {
                eprintln!("cannot read baseline");
                return 1;
            };
            let baseline: BTreeMap<String, String> = text
                .lines()
                .filter_map(|line| line.split_once("  "))
                .map(|(hash, path)| (path.to_string(), hash.to_string()))
                .collect();
            let changes = compare(&baseline, &current);
            for (path, status) in &changes {
                println!(
                    "{{\"type\":\"persistence_watch\",\"path\":\"{}\",\"status\":\"{status}\"}}",
                    escape(path)
                );
            }
            eprintln!("{} changes", changes.len());
            if changes.is_empty() { 0 } else { 2 }
        }
        _ => {
            eprintln!("use list, init, or check");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_changed_removed_warn() {
        let baseline = BTreeMap::from([
            ("a".to_string(), "1".to_string()),
            ("b".to_string(), "2".to_string()),
        ]);
        let current = BTreeMap::from([
            ("a".to_string(), "9".to_string()),
            ("c".to_string(), "3".to_string()),
        ]);
        let changes = compare(&baseline, &current);
        assert_eq!(changes.len(), 3);
    }

    #[test]
    fn same_list_is_quiet() {
        let map = BTreeMap::from([("a".to_string(), "1".to_string())]);
        assert!(compare(&map, &map).is_empty());
    }

    #[test]
    fn scan_finds_cron_and_keys() {
        let root = std::env::temp_dir().join("io-gpu-monitor-persistence-test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("etc/cron.d")).unwrap();
        fs::create_dir_all(root.join("home/test/.ssh")).unwrap();
        fs::write(root.join("etc/cron.d/job"), "* * * * * root id\n").unwrap();
        fs::write(root.join("home/test/.ssh/authorized_keys"), "ssh-ed25519 AAAA\n")
            .unwrap();
        let found = scan(&root);
        assert_eq!(found.len(), 2);
        let _ = fs::remove_dir_all(&root);
    }
}
