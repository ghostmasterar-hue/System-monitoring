//! Small Linux CPU affinity and telemetry helpers.
//!
//! The pipeline has three long-lived threads. Keeping them on separate
//! allowed CPUs avoids needless migration and makes latency easier to read.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AffinityMode {
    Auto,
    Off,
    Explicit(Vec<usize>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AffinityPlan {
    pub allowed: Vec<usize>,
    pub io: Option<usize>,
    pub compute: Option<usize>,
    pub monitor: Option<usize>,
}

pub fn parse_affinity(value: &str) -> Result<AffinityMode, String> {
    match value {
        "auto" => Ok(AffinityMode::Auto),
        "off" => Ok(AffinityMode::Off),
        _ => {
            let cpus = value
                .split(',')
                .map(|part| {
                    part.trim()
                        .parse::<usize>()
                        .map_err(|_| format!("invalid CPU list: {value}"))
                })
                .collect::<Result<Vec<_>, _>>()?;

            if cpus.len() != 1 && cpus.len() != 3 {
                return Err(
                    "CPU list must contain one CPU or three CPUs: io,compute,monitor".into(),
                );
            }
            Ok(AffinityMode::Explicit(cpus))
        }
    }
}

pub fn plan_affinity(mode: &AffinityMode, allowed: Vec<usize>) -> Result<AffinityPlan, String> {
    if allowed.is_empty() {
        return Err("no allowed CPUs were found".into());
    }

    let assigned = match mode {
        AffinityMode::Auto => [
            Some(allowed[0]),
            Some(allowed[1 % allowed.len()]),
            Some(allowed[2 % allowed.len()]),
        ],
        AffinityMode::Off => [None, None, None],
        AffinityMode::Explicit(cpus) => {
            for cpu in cpus {
                if !allowed.contains(cpu) {
                    return Err(format!("CPU {cpu} is not in the allowed CPU set"));
                }
            }
            if cpus.len() == 1 {
                [Some(cpus[0]), Some(cpus[0]), Some(cpus[0])]
            } else {
                [Some(cpus[0]), Some(cpus[1]), Some(cpus[2])]
            }
        }
    };

    Ok(AffinityPlan {
        allowed,
        io: assigned[0],
        compute: assigned[1],
        monitor: assigned[2],
    })
}

pub fn allowed_cpus() -> Vec<usize> {
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        if libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut set) == 0 {
            let cpus: Vec<usize> = (0..libc::CPU_SETSIZE as usize)
                .filter(|cpu| libc::CPU_ISSET(*cpu, &set))
                .collect();
            if !cpus.is_empty() {
                return cpus;
            }
        }
    }

    let count = std::thread::available_parallelism()
        .map(|value| value.get())
        .unwrap_or(1);
    (0..count).collect()
}

pub fn pin_current_thread(cpu: Option<usize>) -> io::Result<()> {
    let Some(cpu) = cpu else {
        return Ok(());
    };

    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_ZERO(&mut set);
        libc::CPU_SET(cpu, &mut set);
        if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CpuTimes {
    total: u64,
    idle: u64,
}

impl CpuTimes {
    fn utilization_since(self, previous: Self) -> f64 {
        let total = self.total.saturating_sub(previous.total);
        if total == 0 {
            return 0.0;
        }
        let idle = self.idle.saturating_sub(previous.idle).min(total);
        (total - idle) as f64 * 100.0 / total as f64
    }
}

#[derive(Clone, Debug, Default)]
struct CpuSnapshot {
    total: CpuTimes,
    cores: BTreeMap<usize, CpuTimes>,
    process_ticks: u64,
    load_average: [f64; 3],
}

fn parse_cpu_times(fields: &[&str]) -> Option<CpuTimes> {
    if fields.len() < 8 {
        return None;
    }
    let values = fields
        .iter()
        .take(8)
        .map(|value| value.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    Some(CpuTimes {
        total: values.iter().sum(),
        idle: values[3] + values[4],
    })
}

fn parse_proc_stat(text: &str) -> (CpuTimes, BTreeMap<usize, CpuTimes>) {
    let mut total = CpuTimes::default();
    let mut cores = BTreeMap::new();

    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else {
            continue;
        };
        let values: Vec<&str> = fields.collect();
        if name == "cpu" {
            total = parse_cpu_times(&values).unwrap_or_default();
        } else if let Some(id) = name
            .strip_prefix("cpu")
            .and_then(|suffix| suffix.parse::<usize>().ok())
        {
            if let Some(times) = parse_cpu_times(&values) {
                cores.insert(id, times);
            }
        }
    }
    (total, cores)
}

fn parse_process_ticks(text: &str) -> u64 {
    // The command name may contain spaces, so start after its closing paren.
    let Some((_, fields)) = text.rsplit_once(") ") else {
        return 0;
    };
    let values: Vec<&str> = fields.split_whitespace().collect();
    let user = values.get(11).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let system = values.get(12).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    user + system
}

fn parse_load_average(text: &str) -> [f64; 3] {
    let mut values = text
        .split_whitespace()
        .take(3)
        .map(|value| value.parse::<f64>().unwrap_or(0.0));
    [
        values.next().unwrap_or(0.0),
        values.next().unwrap_or(0.0),
        values.next().unwrap_or(0.0),
    ]
}

fn read_snapshot() -> CpuSnapshot {
    let (total, cores) = fs::read_to_string("/proc/stat")
        .map(|text| parse_proc_stat(&text))
        .unwrap_or_default();
    let process_ticks = fs::read_to_string("/proc/self/stat")
        .map(|text| parse_process_ticks(&text))
        .unwrap_or(0);
    let load_average = fs::read_to_string("/proc/loadavg")
        .map(|text| parse_load_average(&text))
        .unwrap_or([0.0; 3]);

    CpuSnapshot {
        total,
        cores,
        process_ticks,
        load_average,
    }
}

fn clock_ticks_per_second() -> f64 {
    let value = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if value > 0 {
        value as f64
    } else {
        100.0
    }
}

fn optional_cpu(cpu: Option<usize>) -> String {
    cpu.map_or_else(|| "null".into(), |cpu| cpu.to_string())
}

pub struct CpuMonitor {
    plan: AffinityPlan,
    previous: CpuSnapshot,
    previous_at: Instant,
}

impl CpuMonitor {
    pub fn new(plan: AffinityPlan) -> Self {
        Self {
            plan,
            previous: read_snapshot(),
            previous_at: Instant::now(),
        }
    }

    pub fn json(&mut self) -> String {
        let now = Instant::now();
        let elapsed = now.duration_since(self.previous_at).as_secs_f64().max(0.001);
        let current = read_snapshot();

        let total_util = current.total.utilization_since(self.previous.total);
        let process_ticks = current
            .process_ticks
            .saturating_sub(self.previous.process_ticks);
        let process_util = process_ticks as f64 / clock_ticks_per_second() / elapsed * 100.0;

        let cores = current
            .cores
            .iter()
            .map(|(cpu, times)| {
                let util = self
                    .previous
                    .cores
                    .get(cpu)
                    .map_or(0.0, |previous| times.utilization_since(*previous));
                format!("{{\"cpu\":{cpu},\"util_pct\":{util:.1}}}")
            })
            .collect::<Vec<_>>()
            .join(",");
        let allowed = self
            .plan
            .allowed
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(",");

        self.previous = current.clone();
        self.previous_at = now;

        format!(
            "{{\"allowed\":[{allowed}],\"assigned\":{{\"io\":{},\"compute\":{},\"monitor\":{}}},\
             \"total_util_pct\":{total_util:.1},\"process_util_pct\":{process_util:.1},\
             \"load_average\":[{:.2},{:.2},{:.2}],\"cores\":[{cores}]}}",
            optional_cpu(self.plan.io),
            optional_cpu(self.plan.compute),
            optional_cpu(self.plan.monitor),
            current.load_average[0],
            current.load_average[1],
            current.load_average[2],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_affinity_modes() {
        assert_eq!(parse_affinity("auto").unwrap(), AffinityMode::Auto);
        assert_eq!(parse_affinity("off").unwrap(), AffinityMode::Off);
        assert_eq!(
            parse_affinity("2,4,6").unwrap(),
            AffinityMode::Explicit(vec![2, 4, 6])
        );
        assert!(parse_affinity("2,4").is_err());
        assert!(parse_affinity("fast").is_err());
    }

    #[test]
    fn plans_distinct_auto_cpus() {
        let plan = plan_affinity(&AffinityMode::Auto, vec![2, 4, 6, 8]).unwrap();
        assert_eq!(plan.io, Some(2));
        assert_eq!(plan.compute, Some(4));
        assert_eq!(plan.monitor, Some(6));

        let small = plan_affinity(&AffinityMode::Auto, vec![3]).unwrap();
        assert_eq!(small.io, Some(3));
        assert_eq!(small.compute, Some(3));
        assert_eq!(small.monitor, Some(3));
    }

    #[test]
    fn rejects_disallowed_explicit_cpu() {
        let mode = AffinityMode::Explicit(vec![0, 1, 9]);
        assert!(plan_affinity(&mode, vec![0, 1, 2]).is_err());
    }

    #[test]
    fn parses_cpu_telemetry() {
        let (total, cores) = parse_proc_stat(
            "cpu  100 0 100 800 0 0 0 0 0 0\ncpu0 50 0 50 400 0 0 0 0 0 0\n",
        );
        assert_eq!(total, CpuTimes { total: 1000, idle: 800 });
        assert_eq!(cores[&0], CpuTimes { total: 500, idle: 400 });
        assert_eq!(parse_load_average("1.25 0.50 0.25 1/100 123"), [1.25, 0.5, 0.25]);
    }

    #[test]
    fn parses_process_ticks_with_spaces_in_name() {
        let text = "123 (io gpu monitor) S 1 2 3 4 5 6 7 8 9 10 40 20";
        assert_eq!(parse_process_ticks(text), 60);
    }

    #[test]
    fn calculates_utilization() {
        let previous = CpuTimes { total: 1000, idle: 800 };
        let current = CpuTimes { total: 2000, idle: 1400 };
        assert_eq!(current.utilization_since(previous), 40.0);
    }
}
