//! Power detail: watts, voltage, and throttle flags where exposed.
//!
//! Reads counters the kernel already keeps: RAPL energy in
//! `/sys/class/powercap`, voltage and power sensors in
//! `/sys/class/hwmon`, and throttle counts under each CPU.
//! Some machines expose none of these, or need root to read them.
//! Then this prints one honest line saying so.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn read_number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn read_text(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let text = text.trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn subdirs(path: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(path)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    dirs
}

/// Watts from two RAPL energy readings, in microjoules.
/// The counter wraps at `max_uj` when the kernel reports a range.
pub fn watts(before_uj: u64, after_uj: u64, max_uj: u64, seconds: u64) -> f64 {
    if seconds == 0 {
        return 0.0;
    }
    let delta = if after_uj >= before_uj {
        after_uj - before_uj
    } else if max_uj > 0 {
        max_uj - before_uj + after_uj
    } else {
        0
    };
    delta as f64 / seconds as f64 / 1_000_000.0
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sensor {
    pub chip: String,
    pub label: String,
    pub kind: &'static str,
    pub value: f64,
}

/// Read voltage (millivolts) and power (microwatts) sensors from hwmon.
pub fn hwmon_sensors(root: &Path) -> Vec<Sensor> {
    let mut sensors = Vec::new();
    for chip_dir in subdirs(&root.join("class/hwmon")) {
        let chip = read_text(&chip_dir.join("name")).unwrap_or_else(|| {
            chip_dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        let mut files: Vec<PathBuf> = fs::read_dir(&chip_dir)
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default();
        files.sort();
        for file in files {
            let Some(name) = file.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let (kind, scale) = if name.starts_with("in") && name.ends_with("_input") {
                ("voltage_v", 1_000.0)
            } else if name.starts_with("power")
                && (name.ends_with("_input") || name.ends_with("_average"))
            {
                ("power_w", 1_000_000.0)
            } else {
                continue;
            };
            let Some(raw) = read_number(&file) else { continue };
            let base = name
                .trim_end_matches("_input")
                .trim_end_matches("_average");
            let label = read_text(&chip_dir.join(format!("{base}_label")))
                .unwrap_or_else(|| base.to_string());
            sensors.push(Sensor {
                chip: chip.clone(),
                label,
                kind,
                value: raw as f64 / scale,
            });
        }
    }
    sensors
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RaplZone {
    pub name: String,
    pub energy_uj: u64,
    pub max_uj: u64,
}

pub fn rapl_zones(root: &Path) -> Vec<RaplZone> {
    let mut zones = Vec::new();
    for zone_dir in subdirs(&root.join("class/powercap")) {
        let Some(energy_uj) = read_number(&zone_dir.join("energy_uj")) else {
            continue;
        };
        let name = read_text(&zone_dir.join("name")).unwrap_or_else(|| {
            zone_dir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        zones.push(RaplZone {
            name,
            energy_uj,
            max_uj: read_number(&zone_dir.join("max_energy_range_uj")).unwrap_or(0),
        });
    }
    zones
}

/// Throttle counts per CPU: (cpu, core count, package count).
pub fn throttle_counts(root: &Path) -> Vec<(usize, u64, u64)> {
    let mut counts = Vec::new();
    for cpu_dir in subdirs(&root.join("devices/system/cpu")) {
        let Some(cpu) = cpu_dir
            .file_name()
            .and_then(|name| name.to_string_lossy().strip_prefix("cpu").map(str::to_string))
            .and_then(|rest| rest.parse::<usize>().ok())
        else {
            continue;
        };
        let base = cpu_dir.join("thermal_throttle");
        let core = read_number(&base.join("core_throttle_count"));
        let package = read_number(&base.join("package_throttle_count"));
        if core.is_some() || package.is_some() {
            counts.push((cpu, core.unwrap_or(0), package.unwrap_or(0)));
        }
    }
    counts
}

pub fn run(seconds: u64) -> i32 {
    run_at(Path::new("/sys"), seconds)
}

pub fn run_at(root: &Path, seconds: u64) -> i32 {
    let seconds = seconds.max(1);
    let zones_before = rapl_zones(root);
    let throttle_before = throttle_counts(root);
    std::thread::sleep(Duration::from_secs(seconds));
    let zones_after = rapl_zones(root);
    let throttle_after = throttle_counts(root);
    let sensors = hwmon_sensors(root);

    let mut printed = 0;
    for after in &zones_after {
        if let Some(before) = zones_before.iter().find(|zone| zone.name == after.name) {
            println!(
                "{{\"type\":\"power_detail\",\"zone\":\"{}\",\"watts\":{:.2}}}",
                after.name,
                watts(before.energy_uj, after.energy_uj, after.max_uj, seconds)
            );
            printed += 1;
        }
    }
    for sensor in &sensors {
        println!(
            "{{\"type\":\"power_detail\",\"chip\":\"{}\",\"label\":\"{}\",\"{}\":{:.3}}}",
            sensor.chip, sensor.label, sensor.kind, sensor.value
        );
        printed += 1;
    }
    for (cpu, core, package) in &throttle_after {
        let (old_core, old_package) = throttle_before
            .iter()
            .find(|(old_cpu, _, _)| old_cpu == cpu)
            .map(|(_, core, package)| (*core, *package))
            .unwrap_or((*core, *package));
        let throttled = core > &old_core || package > &old_package;
        println!(
            "{{\"type\":\"power_detail\",\"cpu\":{},\"core_throttles\":{},\"package_throttles\":{},\"throttling\":{}}}",
            cpu, core, package, throttled
        );
        if throttled {
            println!(
                "{{\"type\":\"power_detail\",\"warning\":\"cpu_throttling:{}\"}}",
                cpu
            );
        }
        printed += 1;
    }
    if printed == 0 {
        println!(
            "{{\"type\":\"power_detail\",\"sensors\":\"none\",\"note\":\"no RAPL, hwmon, or throttle counters exposed; they may need root or other hardware\"}}"
        );
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watts_from_energy_delta() {
        // 25 joules over one second is 25 watts.
        assert_eq!(watts(1_000_000, 26_000_000, 0, 1), 25.0);
        assert_eq!(watts(0, 10_000_000, 0, 2), 5.0);
    }

    #[test]
    fn watts_survive_counter_wrap() {
        // Counter wraps at 100 joules: 90 -> 10 is 20 joules.
        assert_eq!(watts(90_000_000, 10_000_000, 100_000_000, 1), 20.0);
        // No range known: a backwards counter proves nothing.
        assert_eq!(watts(90, 10, 0, 1), 0.0);
    }

    fn fake_sysfs() -> PathBuf {
        let root = std::env::temp_dir().join(format!("power-detail-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let zone = root.join("class/powercap/intel-rapl:0");
        fs::create_dir_all(&zone).unwrap();
        fs::write(zone.join("name"), "package-0\n").unwrap();
        fs::write(zone.join("energy_uj"), "1000000\n").unwrap();
        fs::write(zone.join("max_energy_range_uj"), "262143328850\n").unwrap();
        let chip = root.join("class/hwmon/hwmon0");
        fs::create_dir_all(&chip).unwrap();
        fs::write(chip.join("name"), "coretemp\n").unwrap();
        fs::write(chip.join("in0_input"), "1250\n").unwrap();
        fs::write(chip.join("in0_label"), "Vcore\n").unwrap();
        fs::write(chip.join("power1_average"), "45000000\n").unwrap();
        fs::write(chip.join("temp1_input"), "55000\n").unwrap();
        let cpu = root.join("devices/system/cpu/cpu0/thermal_throttle");
        fs::create_dir_all(&cpu).unwrap();
        fs::write(cpu.join("core_throttle_count"), "3\n").unwrap();
        fs::write(cpu.join("package_throttle_count"), "1\n").unwrap();
        root
    }

    #[test]
    fn fake_sysfs_is_read() {
        let root = fake_sysfs();
        let zones = rapl_zones(&root);
        assert_eq!(zones.len(), 1);
        assert_eq!(zones[0].name, "package-0");
        assert_eq!(zones[0].energy_uj, 1_000_000);

        let sensors = hwmon_sensors(&root);
        assert_eq!(sensors.len(), 2);
        assert_eq!(sensors[0].label, "Vcore");
        assert_eq!(sensors[0].value, 1.25);
        assert_eq!(sensors[1].kind, "power_w");
        assert_eq!(sensors[1].value, 45.0);

        assert_eq!(throttle_counts(&root), vec![(0, 3, 1)]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_sysfs_reads_nothing() {
        let root = std::env::temp_dir().join(format!("power-detail-empty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        assert!(rapl_zones(&root).is_empty());
        assert!(hwmon_sensors(&root).is_empty());
        assert!(throttle_counts(&root).is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
