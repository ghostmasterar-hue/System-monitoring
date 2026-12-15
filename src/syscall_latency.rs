//! Measure how long a few common system calls take.
//!
//! Each call is timed on its own. The report shows the middle value
//! and the slow tail, so one slow call does not hide in an average.

use std::ffi::CString;
use std::time::Instant;

pub struct Report {
    pub name: &'static str,
    pub samples: usize,
    pub min_ns: u64,
    pub p50_ns: u64,
    pub p95_ns: u64,
    pub p99_ns: u64,
    pub max_ns: u64,
}

pub fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = (p * sorted.len() as f64).ceil() as usize;
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

fn measure<F: FnMut()>(name: &'static str, iterations: usize, mut call: F) -> Report {
    // Warm up first so the first call does not skew the result.
    for _ in 0..100.min(iterations) {
        call();
    }
    let mut samples = Vec::with_capacity(iterations);
    for _ in 0..iterations {
        let start = Instant::now();
        call();
        samples.push(start.elapsed().as_nanos() as u64);
    }
    samples.sort_unstable();
    Report {
        name,
        samples: samples.len(),
        min_ns: samples.first().copied().unwrap_or(0),
        p50_ns: percentile(&samples, 0.50),
        p95_ns: percentile(&samples, 0.95),
        p99_ns: percentile(&samples, 0.99),
        max_ns: samples.last().copied().unwrap_or(0),
    }
}

pub fn run(iterations: usize) -> i32 {
    let iterations = iterations.max(1);
    let mut reports = Vec::new();

    reports.push(measure("getpid", iterations, || unsafe {
        std::hint::black_box(libc::getpid());
    }));

    reports.push(measure("clock_gettime", iterations, || unsafe {
        let mut ts: libc::timespec = std::mem::zeroed();
        std::hint::black_box(libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts));
        std::hint::black_box(ts.tv_nsec);
    }));

    let dev_null = CString::new("/dev/null").unwrap();
    let fd = unsafe { libc::open(dev_null.as_ptr(), libc::O_RDWR) };
    if fd >= 0 {
        let mut buf = [0u8; 64];
        reports.push(measure("read_dev_null", iterations, || unsafe {
            std::hint::black_box(libc::read(fd, buf.as_mut_ptr().cast(), buf.len()));
        }));
        reports.push(measure("write_dev_null", iterations, || unsafe {
            std::hint::black_box(libc::write(fd, buf.as_ptr().cast(), buf.len()));
        }));
        unsafe { libc::close(fd) };
    }

    reports.push(measure("open_close_dev_null", iterations, || unsafe {
        let fd = libc::open(dev_null.as_ptr(), libc::O_RDONLY);
        if fd >= 0 {
            libc::close(fd);
        }
        std::hint::black_box(fd);
    }));

    // A known delay. This proves the slow end of the report is real:
    // a 1 ms sleep must show up near 1,000,000 ns.
    let sleep_iters = iterations.min(200);
    reports.push(measure("nanosleep_1ms", sleep_iters, || unsafe {
        let req = libc::timespec {
            tv_sec: 0,
            tv_nsec: 1_000_000,
        };
        std::hint::black_box(libc::nanosleep(&req, std::ptr::null_mut()));
    }));

    // Slowest first, by p99.
    reports.sort_by_key(|report| std::cmp::Reverse(report.p99_ns));
    for report in &reports {
        println!(
            "{{\"type\":\"syscall_latency\",\"name\":\"{}\",\"samples\":{},\"min_ns\":{},\"p50_ns\":{},\"p95_ns\":{},\"p99_ns\":{},\"max_ns\":{}}}",
            report.name,
            report.samples,
            report.min_ns,
            report.p50_ns,
            report.p95_ns,
            report.p99_ns,
            report.max_ns
        );
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_picks_slow_tail() {
        let samples: Vec<u64> = (1..=100).collect();
        assert_eq!(percentile(&samples, 0.50), 50);
        assert_eq!(percentile(&samples, 0.99), 99);
        assert_eq!(percentile(&[], 0.99), 0);
    }

    #[test]
    fn known_delay_is_measured() {
        let report = measure("test_sleep", 20, || unsafe {
            let req = libc::timespec {
                tv_sec: 0,
                tv_nsec: 1_000_000,
            };
            libc::nanosleep(&req, std::ptr::null_mut());
        });
        // 1 ms sleep: allow timer slack, but it must be clearly slow.
        assert!(report.p50_ns >= 900_000, "p50 was {} ns", report.p50_ns);
    }
}
