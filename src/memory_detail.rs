//! Memory detail: cache, slab, committed, swap, faults, and OOM.
//!
//! Reads counters the kernel already keeps in `/proc/meminfo` and
//! `/proc/vmstat`, plus ECC counts in `/sys/devices/system/edac`
//! where the machine exposes them. It sleeps between two reads, so
//! swap and fault rates cost almost nothing to measure.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Parse `/proc/meminfo` text into bytes, keyed by field name.
pub fn parse_meminfo(text: &str) -> HashMap<String, u64> {
    let mut fields = HashMap::new();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let Some(value) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        // meminfo reports kibibytes; a few fields have no unit.
        let bytes = if parts.next() == Some("kB") {
            value.saturating_mul(1024)
        } else {
            value
        };
        fields.insert(name.trim().to_string(), bytes);
    }
    fields
}

/// Parse `/proc/vmstat` text into raw counters, keyed by name.
pub fn parse_vmstat(text: &str) -> HashMap<String, u64> {
    let mut counters = HashMap::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(name), Some(value)) = (parts.next(), parts.next()) {
            if let Ok(value) = value.parse::<u64>() {
                counters.insert(name.to_string(), value);
            }
        }
    }
    counters
}

/// Per-second rate between two counter reads. A counter that went
/// backwards proves nothing, so it reads as zero.
pub fn rate(before: u64, after: u64, seconds: u64) -> f64 {
    if seconds == 0 || after < before {
        return 0.0;
    }
    (after - before) as f64 / seconds as f64
}

fn get(fields: &HashMap<String, u64>, name: &str) -> u64 {
    fields.get(name).copied().unwrap_or(0)
}

/// Warnings from one memory snapshot and the change over the window.
pub fn warnings(
    mem: &HashMap<String, u64>,
    vm_before: &HashMap<String, u64>,
    vm_after: &HashMap<String, u64>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    let total = get(mem, "MemTotal");
    let available = get(mem, "MemAvailable");
    if total > 0 && available.saturating_mul(20) < total {
        // Under 5 percent available: the kernel is close to OOM.
        warnings.push(format!(
            "low_available:{}%",
            available.saturating_mul(100) / total
        ));
    }
    let oom_before = get(vm_before, "oom_kill");
    let oom_after = get(vm_after, "oom_kill");
    if oom_after > oom_before {
        warnings.push(format!("oom_kill:{}", oom_after - oom_before));
    }
    warnings
}

/// ECC error counts per memory controller: (name, corrected, uncorrected).
pub fn ecc_counts(root: &Path) -> Vec<(String, u64, u64)> {
    let base = root.join("devices/system/edac/mc");
    let mut dirs: Vec<PathBuf> = fs::read_dir(&base)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().starts_with("mc"))
                        .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    let mut counts = Vec::new();
    for dir in dirs {
        let read = |file: &str| {
            fs::read_to_string(dir.join(file))
                .ok()
                .and_then(|text| text.trim().parse::<u64>().ok())
        };
        if let (Some(corrected), Some(uncorrected)) = (read("ce_count"), read("ue_count")) {
            let name = dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            counts.push((name, corrected, uncorrected));
        }
    }
    counts
}

pub fn run(seconds: u64) -> i32 {
    run_at(Path::new("/proc"), Path::new("/sys"), seconds)
}

pub fn run_at(proc_root: &Path, sys_root: &Path, seconds: u64) -> i32 {
    let seconds = seconds.max(1);
    let vm_before = parse_vmstat(
        &fs::read_to_string(proc_root.join("vmstat")).unwrap_or_default(),
    );
    std::thread::sleep(Duration::from_secs(seconds));
    let mem = parse_meminfo(
        &fs::read_to_string(proc_root.join("meminfo")).unwrap_or_default(),
    );
    let vm_after = parse_vmstat(
        &fs::read_to_string(proc_root.join("vmstat")).unwrap_or_default(),
    );

    if get(&mem, "MemTotal") == 0 {
        println!(
            "{{\"type\":\"memory_detail\",\"memory\":\"none\",\"note\":\"no meminfo exposed on this machine\"}}"
        );
        return 0;
    }

    let swap_used = get(&mem, "SwapTotal").saturating_sub(get(&mem, "SwapFree"));
    println!(
        "{{\"type\":\"memory_detail\",\"total_bytes\":{},\"available_bytes\":{},\"free_bytes\":{},\"buffers_bytes\":{},\"cached_bytes\":{},\"slab_bytes\":{},\"slab_reclaimable_bytes\":{},\"slab_unreclaimable_bytes\":{},\"committed_bytes\":{},\"commit_limit_bytes\":{},\"swap_total_bytes\":{},\"swap_used_bytes\":{},\"dirty_bytes\":{},\"writeback_bytes\":{},\"anon_bytes\":{},\"shmem_bytes\":{},\"page_tables_bytes\":{},\"kernel_stack_bytes\":{}}}",
        get(&mem, "MemTotal"),
        get(&mem, "MemAvailable"),
        get(&mem, "MemFree"),
        get(&mem, "Buffers"),
        get(&mem, "Cached"),
        get(&mem, "Slab"),
        get(&mem, "SReclaimable"),
        get(&mem, "SUnreclaim"),
        get(&mem, "Committed_AS"),
        get(&mem, "CommitLimit"),
        get(&mem, "SwapTotal"),
        swap_used,
        get(&mem, "Dirty"),
        get(&mem, "Writeback"),
        get(&mem, "AnonPages"),
        get(&mem, "Shmem"),
        get(&mem, "PageTables"),
        get(&mem, "KernelStack"),
    );
    println!(
        "{{\"type\":\"memory_detail\",\"swap_in_pages_per_sec\":{:.2},\"swap_out_pages_per_sec\":{:.2},\"page_faults_per_sec\":{:.2},\"major_faults_per_sec\":{:.2},\"oom_kills\":{}}}",
        rate(get(&vm_before, "pswpin"), get(&vm_after, "pswpin"), seconds),
        rate(get(&vm_before, "pswpout"), get(&vm_after, "pswpout"), seconds),
        rate(get(&vm_before, "pgfault"), get(&vm_after, "pgfault"), seconds),
        rate(
            get(&vm_before, "pgmajfault"),
            get(&vm_after, "pgmajfault"),
            seconds
        ),
        get(&vm_after, "oom_kill"),
    );
    let ecc = ecc_counts(sys_root);
    if ecc.is_empty() {
        println!(
            "{{\"type\":\"memory_detail\",\"ecc\":\"none\",\"note\":\"no ECC counters exposed; they need EDAC hardware and a driver\"}}"
        );
    }
    for (name, corrected, uncorrected) in &ecc {
        println!(
            "{{\"type\":\"memory_detail\",\"ecc_controller\":\"{}\",\"corrected_errors\":{},\"uncorrected_errors\":{}}}",
            name, corrected, uncorrected
        );
        if *uncorrected > 0 {
            println!(
                "{{\"type\":\"memory_detail\",\"warning\":\"ecc_uncorrected:{}\"}}",
                name
            );
        }
    }
    for warning in warnings(&mem, &vm_before, &vm_after) {
        println!(
            "{{\"type\":\"memory_detail\",\"warning\":\"{}\"}}",
            warning
        );
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEMINFO: &str = "\
MemTotal:       16384000 kB
MemFree:         1024000 kB
MemAvailable:    8192000 kB
Buffers:          512000 kB
Cached:          4096000 kB
Slab:             300000 kB
SReclaimable:     100000 kB
SUnreclaim:       200000 kB
SwapTotal:       2097152 kB
SwapFree:        1048576 kB
CommitLimit:    10485760 kB
Committed_AS:    6291456 kB
HugePages_Total:       0
";

    #[test]
    fn meminfo_parses_to_bytes() {
        let mem = parse_meminfo(MEMINFO);
        assert_eq!(get(&mem, "MemTotal"), 16_384_000 * 1024);
        assert_eq!(get(&mem, "Cached"), 4_096_000 * 1024);
        assert_eq!(get(&mem, "Slab"), get(&mem, "SReclaimable") + get(&mem, "SUnreclaim"));
        // Unitless fields stay raw, unknown fields read as zero.
        assert_eq!(get(&mem, "HugePages_Total"), 0);
        assert_eq!(get(&mem, "NoSuchField"), 0);
    }

    #[test]
    fn vmstat_and_rates() {
        let before = parse_vmstat("pgfault 1000\npgmajfault 10\npswpin 0\npswpout 5\noom_kill 1\n");
        let after = parse_vmstat("pgfault 3000\npgmajfault 30\npswpin 40\npswpout 5\noom_kill 3\n");
        assert_eq!(rate(get(&before, "pgfault"), get(&after, "pgfault"), 2), 1000.0);
        assert_eq!(rate(get(&before, "pswpin"), get(&after, "pswpin"), 2), 20.0);
        assert_eq!(rate(get(&before, "pswpout"), get(&after, "pswpout"), 2), 0.0);
        // A backwards counter proves nothing.
        assert_eq!(rate(100, 50, 1), 0.0);
        assert_eq!(rate(0, 100, 0), 0.0);
    }

    #[test]
    fn warnings_fire_and_stay_quiet() {
        let healthy = parse_meminfo(MEMINFO);
        let calm = parse_vmstat("oom_kill 2\n");
        assert!(warnings(&healthy, &calm, &calm).is_empty());

        let tight = parse_meminfo("MemTotal: 1000000 kB\nMemAvailable: 10000 kB\n");
        let killed = parse_vmstat("oom_kill 5\n");
        let found = warnings(&tight, &calm, &killed);
        assert_eq!(found, vec!["low_available:1%".to_string(), "oom_kill:3".to_string()]);
    }

    #[test]
    fn ecc_counts_read_fake_sysfs() {
        let root = std::env::temp_dir().join(format!("memory-detail-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mc = root.join("devices/system/edac/mc/mc0");
        fs::create_dir_all(&mc).unwrap();
        fs::write(mc.join("ce_count"), "7\n").unwrap();
        fs::write(mc.join("ue_count"), "0\n").unwrap();
        assert_eq!(ecc_counts(&root), vec![("mc0".to_string(), 7, 0)]);
        let _ = fs::remove_dir_all(&root);

        let empty = std::env::temp_dir().join(format!("memory-detail-empty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&empty);
        fs::create_dir_all(&empty).unwrap();
        assert!(ecc_counts(&empty).is_empty());
        let _ = fs::remove_dir_all(&empty);
    }
}
