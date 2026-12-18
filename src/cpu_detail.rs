//! Per-core CPU detail: where the time really went.

use std::fs;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CoreTime {
    pub cpu: usize,
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CoreTime {
    pub fn total(&self) -> u64 {
        self.user
            + self.nice
            + self.system
            + self.idle
            + self.iowait
            + self.irq
            + self.softirq
            + self.steal
    }
}

pub fn parse_stat(text: &str) -> Vec<CoreTime> {
    let mut cores = Vec::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else { continue };
        let Some(cpu) = name
            .strip_prefix("cpu")
            .and_then(|rest| rest.parse::<usize>().ok())
        else {
            continue;
        };
        let values: Vec<u64> = fields.filter_map(|v| v.parse().ok()).collect();
        if values.len() < 8 {
            continue;
        }
        cores.push(CoreTime {
            cpu,
            user: values[0],
            nice: values[1],
            system: values[2],
            idle: values[3],
            iowait: values[4],
            irq: values[5],
            softirq: values[6],
            steal: values[7],
        });
    }
    cores
}

pub fn share(before: u64, after: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    after.saturating_sub(before) as f64 * 100.0 / total as f64
}

pub fn counter(text: &str, name: &str) -> u64 {
    text.lines()
        .find_map(|line| line.strip_prefix(name))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

fn read_number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn idle_states(cpu: usize) -> Vec<(String, u64)> {
    let base = format!("/sys/devices/system/cpu/cpu{cpu}/cpuidle");
    let mut states = Vec::new();
    if let Ok(entries) = fs::read_dir(&base) {
        for entry in entries.flatten() {
            let name = fs::read_to_string(entry.path().join("name"))
                .map(|name| name.trim().to_string())
                .unwrap_or_default();
            if let Some(time) = read_number(&entry.path().join("time")) {
                states.push((name, time));
            }
        }
    }
    states.sort();
    states
}

pub fn run(seconds: u64) -> i32 {
    let seconds = seconds.max(1);
    let before_text = fs::read_to_string("/proc/stat").unwrap_or_default();
    let before = parse_stat(&before_text);
    std::thread::sleep(Duration::from_secs(seconds));
    let after_text = fs::read_to_string("/proc/stat").unwrap_or_default();
    let after = parse_stat(&after_text);

    for (old, new) in before.iter().zip(after.iter()) {
        let total = new.total().saturating_sub(old.total());
        println!(
            "{{\"type\":\"cpu_detail\",\"cpu\":{},\"user\":{:.2},\"nice\":{:.2},\"system\":{:.2},\"idle\":{:.2},\"iowait\":{:.2},\"irq\":{:.2},\"softirq\":{:.2},\"steal\":{:.2}}}",
            new.cpu,
            share(old.user, new.user, total),
            share(old.nice, new.nice, total),
            share(old.system, new.system, total),
            share(old.idle, new.idle, total),
            share(old.iowait, new.iowait, total),
            share(old.irq, new.irq, total),
            share(old.softirq, new.softirq, total),
            share(old.steal, new.steal, total),
        );
        let base = format!("/sys/devices/system/cpu/cpu{}/cpufreq", new.cpu);
        let current = read_number(&Path::new(&base).join("scaling_cur_freq"));
        let low = read_number(&Path::new(&base).join("cpuinfo_min_freq"));
        let high = read_number(&Path::new(&base).join("cpuinfo_max_freq"));
        if current.is_some() || high.is_some() {
            println!(
                "{{\"type\":\"cpu_detail\",\"cpu\":{},\"freq_mhz\":{},\"base_mhz\":{},\"boost_mhz\":{}}}",
                new.cpu,
                current.unwrap_or(0) / 1000,
                low.unwrap_or(0) / 1000,
                high.unwrap_or(0) / 1000,
            );
        }
        for (name, time) in idle_states(new.cpu) {
            println!(
                "{{\"type\":\"cpu_detail\",\"cpu\":{},\"c_state\":\"{name}\",\"time_us\":{time}}}",
                new.cpu
            );
        }
    }

    let load = fs::read_to_string("/proc/loadavg").unwrap_or_default();
    let load: Vec<&str> = load.split_whitespace().collect();
    let switches = counter(&after_text, "ctxt")
        .saturating_sub(counter(&before_text, "ctxt"))
        / seconds;
    let interrupts = counter(&after_text, "intr")
        .saturating_sub(counter(&before_text, "intr"))
        / seconds;
    println!(
        "{{\"type\":\"cpu_detail\",\"load1\":{},\"load5\":{},\"load15\":{},\"context_switches_per_second\":{switches},\"interrupts_per_second\":{interrupts}}}",
        load.first().copied().unwrap_or("0"),
        load.get(1).copied().unwrap_or("0"),
        load.get(2).copied().unwrap_or("0"),
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bucket_is_parsed() {
        let cores = parse_stat("cpu0 10 1 20 60 5 2 1 1 0 0\n");
        assert_eq!(cores[0].iowait, 5);
        assert_eq!(cores[0].steal, 1);
        assert_eq!(cores[0].total(), 100);
    }

    #[test]
    fn shares_add_up() {
        let before = CoreTime::default();
        let after = CoreTime {
            cpu: 0,
            user: 25,
            system: 25,
            idle: 50,
            ..Default::default()
        };
        let total = after.total() - before.total();
        let sum = share(before.user, after.user, total)
            + share(before.system, after.system, total)
            + share(before.idle, after.idle, total);
        assert_eq!(sum, 100.0);
    }

    #[test]
    fn counters_are_read() {
        assert_eq!(counter("ctxt 12345\nintr 678\n", "ctxt"), 12345);
        assert_eq!(counter("ctxt 12345\n", "intr"), 0);
    }
}
