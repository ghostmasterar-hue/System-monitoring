//! A quiet observer. It reads counters the kernel already keeps,
//! so it stays far below 0.1 percent of the whole system.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuRow {
    pub cpu: usize,
    pub busy: u64,
    pub total: u64,
}

pub fn parse_stat(text: &str) -> Vec<CpuRow> {
    let mut rows = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else { continue };
        let Some(index) = name
            .strip_prefix("cpu")
            .and_then(|rest| rest.parse::<usize>().ok())
        else {
            continue;
        };
        let values: Vec<u64> = fields.filter_map(|v| v.parse().ok()).collect();
        if values.len() < 4 {
            continue;
        }
        let idle = values[3] + values.get(4).copied().unwrap_or(0);
        let total: u64 = values.iter().sum();
        rows.push(CpuRow {
            cpu: index,
            busy: total - idle,
            total,
        });
    }
    rows
}

pub fn busy_percent(before: &CpuRow, after: &CpuRow) -> f64 {
    let total = after.total.saturating_sub(before.total);
    if total == 0 {
        return 0.0;
    }
    after.busy.saturating_sub(before.busy) as f64 * 100.0 / total as f64
}

/// Our own share of the whole machine, in percent.
pub fn overhead_percent(own_ticks: u64, wall: Duration, cpus: usize) -> f64 {
    let ticks_per_second = 100.0;
    let own_seconds = own_ticks as f64 / ticks_per_second;
    let capacity = wall.as_secs_f64() * cpus.max(1) as f64;
    if capacity == 0.0 {
        return 0.0;
    }
    own_seconds * 100.0 / capacity
}

fn own_ticks() -> u64 {
    let Ok(text) = fs::read_to_string("/proc/self/stat") else {
        return 0;
    };
    // Fields after the name in parentheses: utime is 12th, stime 13th.
    let Some(rest) = text.rsplit(") ").next() else {
        return 0;
    };
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let user: u64 = fields.get(11).and_then(|v| v.parse().ok()).unwrap_or(0);
    let system: u64 = fields.get(12).and_then(|v| v.parse().ok()).unwrap_or(0);
    user + system
}

fn read_number(path: &Path) -> Option<i64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn temperatures() -> Vec<(String, f64)> {
    let mut found = Vec::new();
    if let Ok(entries) = fs::read_dir("/sys/class/thermal") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("thermal_zone") {
                if let Some(milli) = read_number(&entry.path().join("temp")) {
                    found.push((name, milli as f64 / 1000.0));
                }
            }
        }
    }
    if let Ok(entries) = fs::read_dir("/sys/class/hwmon") {
        for entry in entries.flatten() {
            let chip = fs::read_to_string(entry.path().join("name"))
                .map(|name| name.trim().to_string())
                .unwrap_or_else(|_| "hwmon".to_string());
            if let Ok(files) = fs::read_dir(entry.path()) {
                for file in files.flatten() {
                    let name = file.file_name().to_string_lossy().to_string();
                    if name.starts_with("temp") && name.ends_with("_input") {
                        if let Some(milli) = read_number(&file.path()) {
                            found.push((format!("{chip}:{name}"), milli as f64 / 1000.0));
                        }
                    }
                }
            }
        }
    }
    found
}

fn frequencies() -> Vec<(usize, u64)> {
    let mut found = Vec::new();
    if let Ok(entries) = fs::read_dir("/sys/devices/system/cpu") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(index) = name
                .strip_prefix("cpu")
                .and_then(|rest| rest.parse::<usize>().ok())
            else {
                continue;
            };
            let path = entry.path().join("cpufreq/scaling_cur_freq");
            if let Some(khz) = read_number(&path) {
                found.push((index, khz as u64));
            }
        }
    }
    found.sort();
    found
}

pub fn run(seconds: u64) -> i32 {
    let seconds = seconds.max(1);
    let started = Instant::now();
    let ticks_before = own_ticks();
    let stat_before = parse_stat(&fs::read_to_string("/proc/stat").unwrap_or_default());
    let cpus = stat_before.len().max(1);

    // Sleep in one go. Waking rarely is what keeps us invisible.
    std::thread::sleep(Duration::from_secs(seconds));

    let stat_after = parse_stat(&fs::read_to_string("/proc/stat").unwrap_or_default());
    let wall = started.elapsed();
    let overhead = overhead_percent(
        own_ticks().saturating_sub(ticks_before),
        wall,
        cpus,
    );

    for (before, after) in stat_before.iter().zip(stat_after.iter()) {
        println!(
            "{{\"type\":\"observer\",\"cpu\":{},\"busy_percent\":{:.2}}}",
            after.cpu,
            busy_percent(before, after)
        );
    }
    for (cpu, khz) in frequencies() {
        println!(
            "{{\"type\":\"observer\",\"cpu\":{cpu},\"freq_mhz\":{}}}",
            khz / 1000
        );
    }
    for (name, celsius) in temperatures() {
        println!(
            "{{\"type\":\"observer\",\"sensor\":\"{name}\",\"celsius\":{celsius:.1}}}"
        );
    }
    println!(
        "{{\"type\":\"observer\",\"cpus\":{cpus},\"seconds\":{},\"overhead_percent\":{overhead:.4}}}",
        wall.as_secs()
    );
    if overhead >= 0.1 {
        println!("{{\"type\":\"observer\",\"warning\":\"overhead_too_high\"}}");
        return 2;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_matrix_is_parsed() {
        let rows = parse_stat("cpu  1 2 3 4 5 6 7 8\ncpu0 10 0 10 80 0 0 0 0\ncpu1 20 0 20 60 0 0 0 0\n");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].busy, 20);
    }

    #[test]
    fn busy_share_is_right() {
        let before = CpuRow { cpu: 0, busy: 20, total: 100 };
        let after = CpuRow { cpu: 0, busy: 70, total: 200 };
        assert_eq!(busy_percent(&before, &after), 50.0);
    }

    #[test]
    fn overhead_share_is_right() {
        // One tick (10 ms) over 10 s on 4 cpus is 0.025 percent.
        let share = overhead_percent(1, Duration::from_secs(10), 4);
        assert!((share - 0.025).abs() < 0.001);
    }
}
