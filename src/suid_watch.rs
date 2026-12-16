//! List setuid and setgid files and warn when the list changes.
//!
//! A new setuid file is a classic way to keep root access, so it is
//! worth noticing. This only reports; it never changes a file.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub const DEFAULT_PATHS: [&str; 4] = ["/usr/bin", "/usr/sbin", "/bin", "/sbin"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
}

pub fn is_setid(mode: u32) -> bool {
    mode & 0o6000 != 0
}

fn scan_dir(dir: &Path, found: &mut BTreeMap<String, Entry>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            scan_dir(&path, found);
        } else if meta.is_file() && is_setid(meta.permissions().mode()) {
            let key = path.to_string_lossy().to_string();
            found.insert(
                key.clone(),
                Entry {
                    path: key,
                    mode: meta.permissions().mode() & 0o7777,
                    uid: meta.uid(),
                    gid: meta.gid(),
                },
            );
        }
    }
}

pub fn scan(paths: &[String]) -> Vec<Entry> {
    let mut found = BTreeMap::new();
    for path in paths {
        let path = PathBuf::from(path);
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if meta.is_dir() && !meta.file_type().is_symlink() {
                scan_dir(&path, &mut found);
            } else if meta.is_file() && is_setid(meta.permissions().mode()) {
                let key = path.to_string_lossy().to_string();
                found.insert(
                    key.clone(),
                    Entry {
                        path: key,
                        mode: meta.permissions().mode() & 0o7777,
                        uid: meta.uid(),
                        gid: meta.gid(),
                    },
                );
            }
        }
    }
    found.into_values().collect()
}

pub fn changes(
    baseline: &BTreeMap<String, Entry>,
    current: &BTreeMap<String, Entry>,
) -> Vec<(String, &'static str)> {
    let mut found = Vec::new();
    for (path, entry) in current {
        match baseline.get(path) {
            None => found.push((path.clone(), "suid_added")),
            Some(old) if old != entry => found.push((path.clone(), "suid_changed")),
            Some(_) => {}
        }
    }
    for path in baseline.keys() {
        if !current.contains_key(path) {
            found.push((path.clone(), "suid_removed"));
        }
    }
    found.sort();
    found
}

pub fn format_baseline(entries: &[Entry]) -> String {
    entries
        .iter()
        .map(|entry| format!("{:o} {} {} {}", entry.mode, entry.uid, entry.gid, entry.path))
        .collect::<Vec<_>>()
        .join("\n")
        + if entries.is_empty() { "" } else { "\n" }
}

pub fn parse_baseline(text: &str) -> BTreeMap<String, Entry> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(4, ' ');
            let mode = u32::from_str_radix(parts.next()?, 8).ok()?;
            let uid = parts.next()?.parse().ok()?;
            let gid = parts.next()?.parse().ok()?;
            let path = parts.next()?.to_string();
            Some((
                path.clone(),
                Entry {
                    path,
                    mode,
                    uid,
                    gid,
                },
            ))
        })
        .collect()
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

fn print_entry(entry: &Entry, warnings: &[&str]) {
    let warnings = warnings
        .iter()
        .map(|warning| format!("\"{warning}\""))
        .collect::<Vec<_>>()
        .join(",");
    println!(
        "{{\"type\":\"suid_file\",\"path\":\"{}\",\"mode\":\"{:o}\",\"uid\":{},\"gid\":{},\"warnings\":[{}]}}",
        escape(&entry.path),
        entry.mode,
        entry.uid,
        entry.gid,
        warnings
    );
}

fn roots(paths: &[String]) -> Vec<String> {
    if paths.is_empty() {
        DEFAULT_PATHS.iter().map(|path| path.to_string()).collect()
    } else {
        paths.to_vec()
    }
}

pub fn list(paths: &[String]) -> i32 {
    let entries = scan(&roots(paths));
    for entry in &entries {
        print_entry(entry, &[]);
    }
    eprintln!("shown {} setuid or setgid files, 0 warnings", entries.len());
    0
}

pub fn init(baseline_path: &Path, paths: &[String]) -> i32 {
    let entries = scan(&roots(paths));
    if let Err(error) = fs::write(baseline_path, format_baseline(&entries)) {
        eprintln!("cannot write baseline: {error}");
        return 1;
    }
    eprintln!("saved {} setuid or setgid files", entries.len());
    0
}

pub fn check(baseline_path: &Path, paths: &[String]) -> i32 {
    let Ok(text) = fs::read_to_string(baseline_path) else {
        eprintln!("cannot read baseline");
        return 1;
    };
    let baseline = parse_baseline(&text);
    let current: BTreeMap<String, Entry> = scan(&roots(paths))
        .into_iter()
        .map(|entry| (entry.path.clone(), entry))
        .collect();
    let found = changes(&baseline, &current);
    for (path, warning) in &found {
        let entry = current.get(path).or_else(|| baseline.get(path));
        if let Some(entry) = entry {
            print_entry(entry, &[warning]);
        }
    }
    eprintln!(
        "checked {} setuid or setgid files, {} warnings",
        current.len(),
        found.len()
    );
    if found.is_empty() { 0 } else { 2 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, mode: u32) -> Entry {
        Entry {
            path: path.to_string(),
            mode,
            uid: 0,
            gid: 0,
        }
    }

    #[test]
    fn setid_bits_are_detected() {
        assert!(is_setid(0o4755));
        assert!(is_setid(0o2755));
        assert!(!is_setid(0o755));
    }

    #[test]
    fn added_changed_and_removed_warn() {
        let baseline: BTreeMap<String, Entry> = [
            ("/usr/bin/su".into(), entry("/usr/bin/su", 0o4755)),
            ("/usr/bin/old".into(), entry("/usr/bin/old", 0o4755)),
        ]
        .into();
        let current: BTreeMap<String, Entry> = [
            ("/usr/bin/su".into(), entry("/usr/bin/su", 0o6755)),
            ("/tmp/evil".into(), entry("/tmp/evil", 0o4755)),
        ]
        .into();
        assert_eq!(
            changes(&baseline, &current),
            vec![
                ("/tmp/evil".to_string(), "suid_added"),
                ("/usr/bin/old".to_string(), "suid_removed"),
                ("/usr/bin/su".to_string(), "suid_changed"),
            ]
        );
    }

    #[test]
    fn same_list_stays_quiet() {
        let entries: BTreeMap<String, Entry> =
            [("/usr/bin/su".into(), entry("/usr/bin/su", 0o4755))].into();
        assert!(changes(&entries, &entries).is_empty());
    }

    #[test]
    fn baseline_round_trips_paths_with_spaces() {
        let entries = vec![entry("/tmp/my tool", 0o4755)];
        let parsed = parse_baseline(&format_baseline(&entries));
        assert_eq!(parsed["/tmp/my tool"], entries[0]);
    }

    #[test]
    fn scan_finds_only_setid_files() {
        let dir = std::env::temp_dir().join(format!("suid-watch-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let setuid = dir.join("setuid-tool");
        let plain = dir.join("plain-tool");
        fs::write(&setuid, "x").unwrap();
        fs::write(&plain, "x").unwrap();
        fs::set_permissions(&setuid, fs::Permissions::from_mode(0o4755)).unwrap();
        fs::set_permissions(&plain, fs::Permissions::from_mode(0o755)).unwrap();
        let found = scan(&[dir.to_string_lossy().to_string()]);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(found.len(), 1);
        assert!(found[0].path.ends_with("setuid-tool"));
        assert_eq!(found[0].mode, 0o4755);
    }
}
