//! Small process integrity checks based on Linux `/proc`.
//!
//! These are warning signs, not proof of an attack. A warning means a
//! person should look closer.

use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub pid: u32,
    pub comm: String,
    pub exe: String,
    pub warnings: Vec<&'static str>,
}

impl Finding {
    pub fn score(&self) -> usize {
        self.warnings.len()
    }

    pub fn to_json(&self) -> String {
        let warnings = self
            .warnings
            .iter()
            .map(|warning| format!("\"{warning}\""))
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"type\":\"process_integrity\",\"pid\":{},\"comm\":\"{}\",\"exe\":\"{}\",\"score\":{},\"warnings\":[{}]}}",
            self.pid,
            escape(&self.comm),
            escape(&self.exe),
            self.score(),
            warnings
        )
    }
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Check the facts for one process. Keeping this part pure makes it easy
/// to test without creating strange processes.
pub fn check_facts(
    exe: &str,
    maps: &str,
    environ: &[u8],
    tracer_pid: u32,
) -> Vec<&'static str> {
    let mut warnings = Vec::new();

    if exe.ends_with(" (deleted)") {
        warnings.push("deleted_executable");
    }
    let clean_exe = exe.trim_end_matches(" (deleted)");
    if clean_exe.starts_with("/tmp/")
        || clean_exe.starts_with("/dev/shm/")
        || clean_exe.starts_with("/run/user/")
    {
        warnings.push("executable_in_temp_dir");
    }
    if clean_exe.starts_with("/memfd:") {
        warnings.push("memfd_executable");
    }
    if tracer_pid != 0 {
        warnings.push("being_traced");
    }
    if environ
        .split(|byte| *byte == 0)
        .any(|item| item.starts_with(b"LD_PRELOAD=") && item.len() > b"LD_PRELOAD=".len())
    {
        warnings.push("ld_preload_set");
    }

    let mut anonymous_exec = false;
    let mut writable_exec = false;
    let mut deleted_map = false;
    for line in maps.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 2 {
            continue;
        }
        let perms = fields[1];
        let path = if fields.len() > 5 {
            fields[5..].join(" ")
        } else {
            String::new()
        };
        let path = path.as_str();
        if perms.contains('x') && path.is_empty() {
            anonymous_exec = true;
        }
        if perms.contains('w') && perms.contains('x') {
            writable_exec = true;
        }
        if path.ends_with(" (deleted)") && perms.contains('x') {
            deleted_map = true;
        }
    }
    if anonymous_exec {
        warnings.push("anonymous_executable_memory");
    }
    if writable_exec {
        warnings.push("writable_executable_memory");
    }
    if deleted_map {
        warnings.push("deleted_executable_mapping");
    }

    warnings
}

fn tracer_pid(status: &str) -> u32 {
    status
        .lines()
        .find_map(|line| line.strip_prefix("TracerPid:"))
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(0)
}

pub fn check_pid(pid: u32) -> Option<Finding> {
    let base = format!("/proc/{pid}");
    let comm = fs::read_to_string(format!("{base}/comm"))
        .ok()?
        .trim()
        .to_string();
    let exe = fs::read_link(format!("{base}/exe"))
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Kernel threads have no executable. They are not user processes.
    if exe.is_empty() {
        return None;
    }
    let maps = fs::read_to_string(format!("{base}/maps")).unwrap_or_default();
    let environ = fs::read(format!("{base}/environ")).unwrap_or_default();
    let status = fs::read_to_string(format!("{base}/status")).unwrap_or_default();
    let warnings = check_facts(&exe, &maps, &environ, tracer_pid(&status));
    Some(Finding {
        pid,
        comm,
        exe,
        warnings,
    })
}

pub fn all_pids() -> Vec<u32> {
    let mut pids = Vec::new();
    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            if let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() {
                if Path::new(&format!("/proc/{pid}")).exists() {
                    pids.push(pid);
                }
            }
        }
    }
    pids.sort_unstable();
    pids
}

/// Print one JSON line for each process with at least one warning.
/// When `only_pid` is set, check only that process, even if it is clean.
pub fn run(only_pid: Option<u32>) -> i32 {
    let pids = only_pid.map(|pid| vec![pid]).unwrap_or_else(all_pids);
    let mut checked = 0usize;
    let mut warned = 0usize;
    for pid in pids {
        let Some(finding) = check_pid(pid) else {
            continue;
        };
        checked += 1;
        if only_pid.is_some() || !finding.warnings.is_empty() {
            println!("{}", finding.to_json());
        }
        if !finding.warnings.is_empty() {
            warned += 1;
        }
    }
    eprintln!("checked {checked} processes, {warned} with warnings");
    if warned > 0 { 2 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_process_has_no_warnings() {
        let maps = "00400000-0040b000 r-xp 00000000 08:02 1 /usr/bin/sleep\n";
        assert!(check_facts("/usr/bin/sleep", maps, b"PATH=/usr/bin\0", 0).is_empty());
    }

    #[test]
    fn strange_process_warns() {
        let maps = "7f0000000000-7f0000001000 rwxp 00000000 00:00 0\n";
        let warnings = check_facts(
            "/tmp/tool (deleted)",
            maps,
            b"LD_PRELOAD=/tmp/hook.so\0",
            42,
        );
        assert!(warnings.contains(&"deleted_executable"));
        assert!(warnings.contains(&"executable_in_temp_dir"));
        assert!(warnings.contains(&"anonymous_executable_memory"));
        assert!(warnings.contains(&"writable_executable_memory"));
        assert!(warnings.contains(&"ld_preload_set"));
        assert!(warnings.contains(&"being_traced"));
    }
}
