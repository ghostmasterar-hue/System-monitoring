//! Watch GPU work and warn about strange use.
//!
//! A warning is a sign to look closer. It is not proof of an attack.

use nvml_wrapper::{enum_wrappers::device::TemperatureSensor, Nvml};
use std::collections::HashMap;
use std::fs;
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub util_pct: u32,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub temp_c: u32,
    pub power_w: f64,
    pub processes: Vec<(u32, String, u64)>, // pid, name, gpu bytes
}

pub fn evaluate(
    now: &Snapshot,
    before: Option<&Snapshot>,
    allowed: &[String],
) -> Vec<String> {
    let mut warnings = Vec::new();
    if now.util_pct >= 95 {
        warnings.push(format!("high_gpu_use:{}%", now.util_pct));
    }
    if now.util_pct >= 50 && now.processes.is_empty() {
        // Busy GPU, but no owner is visible. That gap is worth a look.
        warnings.push("gpu_processes_hidden".into());
    }
    if now.temp_c >= 85 {
        warnings.push(format!("high_gpu_heat:{}C", now.temp_c));
    }
    if now.mem_total_bytes > 0
        && now.mem_used_bytes * 100 / now.mem_total_bytes >= 95
    {
        warnings.push("gpu_memory_almost_full".into());
    }
    if let Some(before) = before {
        let growth = now.mem_used_bytes.saturating_sub(before.mem_used_bytes);
        if growth >= 512 * 1024 * 1024 {
            warnings.push(format!("gpu_memory_grew_fast:{growth}"));
        }
    }
    if !allowed.is_empty() {
        for (pid, name, _) in &now.processes {
            if !allowed.iter().any(|item| item == name) {
                warnings.push(format!("unknown_gpu_process:{pid}:{name}"));
            }
        }
    }
    warnings
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

fn snapshot(nvml: &Nvml) -> Option<(String, Snapshot)> {
    let device = nvml.device_by_index(0).ok()?;
    let name = device.name().unwrap_or_else(|_| "unknown".into());
    let util = device.utilization_rates().ok();
    let memory = device.memory_info().ok();
    let mut processes = Vec::new();
    for list in [
        device.running_compute_processes_v2(),
        device.running_graphics_processes_v2(),
        device.running_compute_processes(),
        device.running_graphics_processes(),
    ] {
        if let Ok(list) = list {
            for process in list {
                let comm = fs::read_to_string(format!("/proc/{}/comm", process.pid))
                    .map(|text| text.trim().to_string())
                    .unwrap_or_else(|_| "unknown".into());
                let bytes = match process.used_gpu_memory {
                    nvml_wrapper::enums::device::UsedGpuMemory::Used(bytes) => bytes,
                    _ => 0,
                };
                if !processes.iter().any(|(pid, _, _)| *pid == process.pid) {
                    processes.push((process.pid, comm, bytes));
                }
            }
        }
    }
    Some((
        name,
        Snapshot {
            util_pct: util.as_ref().map_or(0, |u| u.gpu),
            mem_used_bytes: memory.as_ref().map_or(0, |m| m.used),
            mem_total_bytes: memory.as_ref().map_or(0, |m| m.total),
            temp_c: device.temperature(TemperatureSensor::Gpu).unwrap_or(0),
            power_w: device.power_usage().map_or(0.0, |mw| mw as f64 / 1000.0),
            processes,
        },
    ))
}

pub fn run(samples: usize, interval_ms: u64, allowed: &[String]) -> i32 {
    let Ok(nvml) = Nvml::init() else {
        println!("{{\"type\":\"gpu_guard\",\"available\":false,\"warnings\":[]}}");
        eprintln!("no NVIDIA GPU found; nothing to watch");
        return 0;
    };
    let mut before: Option<Snapshot> = None;
    let mut warned = false;
    for index in 0..samples.max(1) {
        let Some((name, now)) = snapshot(&nvml) else {
            println!("{{\"type\":\"gpu_guard\",\"available\":false,\"warnings\":[]}}");
            return 0;
        };
        let warnings = evaluate(&now, before.as_ref(), allowed);
        if !warnings.is_empty() {
            warned = true;
        }
        let processes = now
            .processes
            .iter()
            .map(|(pid, comm, bytes)| {
                format!(
                    "{{\"pid\":{pid},\"name\":\"{}\",\"gpu_bytes\":{bytes}}}",
                    escape(comm)
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let warning_json = warnings
            .iter()
            .map(|warning| format!("\"{}\"", escape(warning)))
            .collect::<Vec<_>>()
            .join(",");
        println!(
            "{{\"type\":\"gpu_guard\",\"available\":true,\"gpu\":\"{}\",\"util_pct\":{},\"mem_used_bytes\":{},\"mem_total_bytes\":{},\"temp_c\":{},\"power_w\":{:.1},\"processes\":[{}],\"warnings\":[{}]}}",
            escape(&name),
            now.util_pct,
            now.mem_used_bytes,
            now.mem_total_bytes,
            now.temp_c,
            now.power_w,
            processes,
            warning_json
        );
        before = Some(now);
        if index + 1 < samples.max(1) {
            thread::sleep(Duration::from_millis(interval_ms));
        }
    }
    if warned { 2 } else { 0 }
}

// Kept for a simple growth check by process in later versions.
#[allow(dead_code)]
fn memory_by_pid(snapshot: &Snapshot) -> HashMap<u32, u64> {
    snapshot
        .processes
        .iter()
        .map(|(pid, _, bytes)| (*pid, *bytes))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle() -> Snapshot {
        Snapshot {
            util_pct: 2,
            mem_used_bytes: 100,
            mem_total_bytes: 10_000,
            temp_c: 40,
            power_w: 20.0,
            processes: vec![],
        }
    }

    #[test]
    fn idle_gpu_is_quiet() {
        assert!(evaluate(&idle(), None, &[]).is_empty());
    }

    #[test]
    fn strange_work_warns() {
        let mut now = idle();
        now.util_pct = 99;
        now.temp_c = 90;
        now.mem_used_bytes = 9_900;
        now.processes = vec![(7, "miner".into(), 9_000)];
        let warnings = evaluate(&now, Some(&idle()), &["python3".into()]);
        assert!(warnings.iter().any(|w| w.starts_with("high_gpu_use")));
        assert!(warnings.iter().any(|w| w.starts_with("high_gpu_heat")));
        assert!(warnings.iter().any(|w| w.starts_with("unknown_gpu_process")));
    }

    #[test]
    fn busy_gpu_without_processes_warns() {
        // Real sample from an RTX 4070 Laptop GPU under load.
        let now = Snapshot {
            util_pct: 99,
            mem_used_bytes: 2_961_084_416,
            mem_total_bytes: 8_585_740_288,
            temp_c: 82,
            power_w: 120.0,
            processes: vec![],
        };
        let warnings = evaluate(&now, None, &[]);
        assert!(warnings.iter().any(|w| w == "high_gpu_use:99%"));
        assert!(warnings.iter().any(|w| w == "gpu_processes_hidden"));
    }
}
