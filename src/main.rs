mod cpu;
mod cpu_detail;
mod file_integrity;
mod cuda;
mod gpu_guard;
mod integrity;
mod kernel_module;
mod network_guard;
mod observer;
mod power_detail;
mod persistence_watch;
mod disk_watch;
mod log_watch;
mod memory_detail;
mod security_watch;
mod suid_watch;
mod syscall_latency;

use cpu::{AffinityMode, AffinityPlan, CpuMonitor};
use cuda::CudaEngine;
use io_uring::{opcode, types, IoUring};
use nvml_wrapper::{enum_wrappers::device::TemperatureSensor, Nvml};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::FileExt;
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackendMode {
    Auto,
    Cpu,
    Cuda,
}

#[derive(Clone, Debug)]
struct Config {
    input: PathBuf,
    generate_vectors: usize,
    dim: usize,
    block_kib: usize,
    queue_depth: usize,
    iterations: usize,
    monitor_ms: u64,
    top_k: usize,
    backend: BackendMode,
    cpu_affinity: AffinityMode,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            input: PathBuf::from("vectors.bin"),
            generate_vectors: 262_144,
            dim: 128,
            block_kib: 256,
            queue_depth: 32,
            iterations: 3,
            monitor_ms: 500,
            top_k: 10,
            backend: BackendMode::Auto,
            cpu_affinity: AffinityMode::Auto,
        }
    }
}

fn parse_config() -> Result<Config, String> {
    let mut config = Config::default();
    let mut args = env::args().skip(1);

    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| format!("missing value for {arg}"))
        };

        match arg.as_str() {
            "--input" => config.input = PathBuf::from(value()?),
            "--generate-vectors" => {
                config.generate_vectors = value()?.parse().map_err(|_| "invalid vector count")?
            }
            "--dim" => config.dim = value()?.parse().map_err(|_| "invalid dim")?,
            "--block-kib" => {
                config.block_kib = value()?.parse().map_err(|_| "invalid block size")?
            }
            "--queue-depth" => {
                config.queue_depth = value()?.parse().map_err(|_| "invalid queue depth")?
            }
            "--iterations" => {
                config.iterations = value()?.parse().map_err(|_| "invalid iterations")?
            }
            "--monitor-ms" => {
                config.monitor_ms = value()?.parse().map_err(|_| "invalid monitor interval")?
            }
            "--top-k" => config.top_k = value()?.parse().map_err(|_| "invalid top-k")?,
            "--backend" => {
                config.backend = match value()?.as_str() {
                    "auto" => BackendMode::Auto,
                    "cpu" => BackendMode::Cpu,
                    "cuda" => BackendMode::Cuda,
                    other => return Err(format!("unknown backend: {other}")),
                }
            }
            "--cpu-affinity" => {
                config.cpu_affinity = cpu::parse_affinity(&value()?)?
            }
            "--help" | "-h" => {
                println!(
                    "Usage: io-gpu-monitor [--input vectors.bin] [--dim 128] \
                     [--block-kib 256] [--queue-depth 32] [--iterations 3] \
                     [--monitor-ms 500] [--backend auto|cpu|cuda] [--top-k 10] \
                     [--cpu-affinity auto|off|io,compute,monitor] \
                     [--integrity [--pid PID]]"
                );
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    if config.dim == 0 || config.block_kib == 0 || config.queue_depth == 0 {
        return Err("dim, block-kib and queue-depth must be non-zero".into());
    }

    Ok(config)
}

#[derive(Default)]
struct Metrics {
    read_bytes: AtomicU64,
    read_ops: AtomicU64,
    read_batches: AtomicU64,
    read_batch_ns: AtomicU64,
    compute_vectors: AtomicU64,
    compute_batches: AtomicU64,
    compute_ns: AtomicU64,
    queued_blocks: AtomicUsize,
    errors: AtomicU64,
    read_latency_samples_ns: Mutex<Vec<u64>>,
}

impl Metrics {
    /// Record one batch. `latencies` holds one measured duration per read
    /// request (submit -> completion for io_uring, call -> return for
    /// pread), so percentiles reflect real per-request latency including
    /// queueing, not batch duration divided by operation count.
    fn record_read_batch(&self, bytes: u64, elapsed: Duration, latencies: &[Duration]) {
        self.read_bytes.fetch_add(bytes, Ordering::Relaxed);
        self.read_ops
            .fetch_add(latencies.len() as u64, Ordering::Relaxed);
        self.read_batches.fetch_add(1, Ordering::Relaxed);
        self.read_batch_ns
            .fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);

        if let Ok(mut samples) = self.read_latency_samples_ns.lock() {
            for latency in latencies {
                if samples.len() >= 100_000 {
                    break;
                }
                samples.push(latency.as_nanos() as u64);
            }
        }
    }

    fn record_compute(&self, vectors: usize, elapsed: Duration) {
        self.compute_vectors
            .fetch_add(vectors as u64, Ordering::Relaxed);
        self.compute_batches.fetch_add(1, Ordering::Relaxed);
        self.compute_ns
            .fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
    }
}

fn percentile(samples: &mut [u64], p: f64) -> u64 {
    if samples.is_empty() {
        return 0;
    }
    samples.sort_unstable();
    let rank = (p * samples.len() as f64).ceil() as usize;
    samples[rank.saturating_sub(1).min(samples.len() - 1)]
}

fn process_io_bytes() -> (u64, u64) {
    let Ok(text) = fs::read_to_string("/proc/self/io") else {
        return (0, 0);
    };

    let mut read = 0;
    let mut written = 0;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("read_bytes:") {
            read = value.trim().parse().unwrap_or(0);
        } else if let Some(value) = line.strip_prefix("write_bytes:") {
            written = value.trim().parse().unwrap_or(0);
        }
    }
    (read, written)
}

fn json_escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

fn gpu_json(nvml: &Option<Nvml>) -> String {
    let Some(nvml) = nvml else {
        return "{\"available\":false}".into();
    };

    let Ok(device) = nvml.device_by_index(0) else {
        return "{\"available\":false}".into();
    };

    let name = device.name().unwrap_or_else(|_| "unknown".into());
    let utilization = device.utilization_rates().ok();
    let memory = device.memory_info().ok();
    let temperature = device.temperature(TemperatureSensor::Gpu).ok();
    let power_mw = device.power_usage().ok();

    format!(
        "{{\"available\":true,\"name\":\"{}\",\"gpu_util_pct\":{},\"mem_util_pct\":{},\
         \"mem_used_bytes\":{},\"mem_total_bytes\":{},\"temp_c\":{},\"power_w\":{}}}",
        json_escape(&name),
        utilization.as_ref().map_or(0, |u| u.gpu),
        utilization.as_ref().map_or(0, |u| u.memory),
        memory.as_ref().map_or(0, |m| m.used),
        memory.as_ref().map_or(0, |m| m.total),
        temperature.unwrap_or(0),
        power_mw.map_or(0.0, |mw| mw as f64 / 1000.0),
    )
}

fn spawn_monitor(
    metrics: Arc<Metrics>,
    stop: Arc<AtomicBool>,
    interval: Duration,
    backend_name: String,
    io_engine: String,
    cpu_plan: AffinityPlan,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        if let Err(error) = cpu::pin_current_thread(cpu_plan.monitor) {
            eprintln!("could not pin monitor thread: {error}");
        }
        let nvml = Nvml::init().ok();
        let mut cpu_monitor = CpuMonitor::new(cpu_plan);
        let started = Instant::now();
        let mut previous_at = Instant::now();
        let mut previous_read_bytes = 0u64;
        let mut previous_read_ops = 0u64;
        let mut previous_compute_vectors = 0u64;

        while !stop.load(Ordering::Relaxed) {
            thread::sleep(interval);

            let now = Instant::now();
            let seconds = now.duration_since(previous_at).as_secs_f64().max(0.001);
            previous_at = now;

            let read_bytes = metrics.read_bytes.load(Ordering::Relaxed);
            let read_ops = metrics.read_ops.load(Ordering::Relaxed);
            let compute_vectors = metrics.compute_vectors.load(Ordering::Relaxed);

            let read_mib_s =
                (read_bytes - previous_read_bytes) as f64 / seconds / (1024.0 * 1024.0);
            let iops = (read_ops - previous_read_ops) as f64 / seconds;
            let vectors_s = (compute_vectors - previous_compute_vectors) as f64 / seconds;

            previous_read_bytes = read_bytes;
            previous_read_ops = read_ops;
            previous_compute_vectors = compute_vectors;

            let mut samples = metrics
                .read_latency_samples_ns
                .lock()
                .map(|samples| samples.clone())
                .unwrap_or_default();
            let p50 = percentile(&mut samples.clone(), 0.50);
            let p95 = percentile(&mut samples.clone(), 0.95);
            let p99 = percentile(&mut samples, 0.99);

            let (process_read, process_written) = process_io_bytes();
            let timestamp_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();

            println!(
                "{{\"ts_ms\":{},\"elapsed_s\":{:.3},\"backend\":\"{}\",\"io_engine\":\"{}\",\
                 \"read_mib_s\":{:.2},\"read_iops\":{:.1},\"vectors_s\":{:.0},\
                 \"queued_blocks\":{},\"read_latency_ns\":{{\"p50\":{},\"p95\":{},\"p99\":{}}},\
                 \"process_read_bytes\":{},\"process_write_bytes\":{},\"errors\":{},\"cpu\":{},\"gpu\":{}}}",
                timestamp_ms,
                started.elapsed().as_secs_f64(),
                backend_name,
                io_engine,
                read_mib_s,
                iops,
                vectors_s,
                metrics.queued_blocks.load(Ordering::Relaxed),
                p50,
                p95,
                p99,
                process_read,
                process_written,
                metrics.errors.load(Ordering::Relaxed),
                cpu_monitor.json(),
                gpu_json(&nvml),
            );
            let _ = io::stdout().flush();
        }
    })
}

fn ensure_input(config: &Config) -> io::Result<u64> {
    if let Ok(metadata) = fs::metadata(&config.input) {
        if metadata.len() > 0 {
            return Ok(metadata.len());
        }
    }

    eprintln!(
        "input not found; generating {} vectors x {} dims at {}",
        config.generate_vectors,
        config.dim,
        config.input.display()
    );

    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&config.input)?;

    // Deterministic xorshift generator; no external RNG dependency.
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next_f32 = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let unit = ((state >> 40) as u32) as f32 / (1u32 << 24) as f32;
        unit * 2.0 - 1.0
    };

    let mut buffer = Vec::with_capacity(1024 * 1024);
    for _ in 0..config.generate_vectors * config.dim {
        buffer.extend_from_slice(&next_f32().to_le_bytes());
        if buffer.len() >= 1024 * 1024 {
            file.write_all(&buffer)?;
            buffer.clear();
        }
    }
    file.write_all(&buffer)?;
    file.sync_all()?;

    Ok(fs::metadata(&config.input)?.len())
}

struct Block {
    iteration: usize,
    first_vector: usize,
    valid_floats: usize,
    data: Vec<f32>,
}

/// One completed read: bytes transferred and its own measured latency.
struct ReadOutcome {
    bytes: usize,
    latency: Duration,
}

fn read_batch_io_uring(
    ring: &mut IoUring,
    file: &File,
    buffers: &mut [Vec<f32>],
    offsets: &[u64],
) -> io::Result<Vec<ReadOutcome>> {
    let fd = types::Fd(file.as_raw_fd());

    for (index, (buffer, offset)) in buffers.iter_mut().zip(offsets).enumerate() {
        let entry = opcode::Read::new(
            fd,
            buffer.as_mut_ptr().cast::<u8>(),
            (buffer.len() * size_of::<f32>()) as u32,
        )
        .offset(*offset)
        .build()
        .user_data(index as u64);

        unsafe {
            ring.submission()
                .push(&entry)
                .map_err(|_| io::Error::new(io::ErrorKind::Other, "io_uring SQ full"))?;
        }
    }

    // All requests share one submit timestamp; each latency is stamped when
    // its CQE is drained. Waiting one completion at a time (instead of for
    // the whole batch) keeps early completions from being stamped with the
    // slowest request's finish time.
    let submitted_at = Instant::now();
    let mut outcomes: Vec<Option<ReadOutcome>> = (0..buffers.len()).map(|_| None).collect();
    let mut completed = 0usize;

    while completed < buffers.len() {
        ring.submit_and_wait(1)?;
        let drained_at = Instant::now();

        for completion in ring.completion() {
            let index = completion.user_data() as usize;
            let result = completion.result();
            if result < 0 {
                return Err(io::Error::from_raw_os_error(-result));
            }
            outcomes[index] = Some(ReadOutcome {
                bytes: result as usize,
                latency: drained_at.duration_since(submitted_at),
            });
            completed += 1;
        }
    }

    Ok(outcomes
        .into_iter()
        .map(|outcome| outcome.expect("every request completed"))
        .collect())
}

fn read_batch_pread(
    file: &File,
    buffers: &mut [Vec<f32>],
    offsets: &[u64],
) -> io::Result<Vec<ReadOutcome>> {
    let mut outcomes = Vec::with_capacity(buffers.len());

    for (buffer, offset) in buffers.iter_mut().zip(offsets) {
        let bytes = unsafe {
            std::slice::from_raw_parts_mut(
                buffer.as_mut_ptr().cast::<u8>(),
                buffer.len() * size_of::<f32>(),
            )
        };
        let started = Instant::now();
        let read = file.read_at(bytes, *offset)?;
        outcomes.push(ReadOutcome {
            bytes: read,
            latency: started.elapsed(),
        });
    }

    Ok(outcomes)
}

fn dot_product(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = [0.0f32; 8];
    let mut a_chunks = a.chunks_exact(8);
    let mut b_chunks = b.chunks_exact(8);

    for (x, y) in (&mut a_chunks).zip(&mut b_chunks) {
        for i in 0..8 {
            acc[i] += x[i] * y[i];
        }
    }

    let mut sum = ((acc[0] + acc[1]) + (acc[2] + acc[3]))
        + ((acc[4] + acc[5]) + (acc[6] + acc[7]));

    for (x, y) in a_chunks.remainder().iter().zip(b_chunks.remainder()) {
        sum += x * y;
    }
    sum
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    if raw_args.iter().any(|arg| arg == "--integrity") {
        let mut only_pid = None;
        let mut iter = raw_args.iter();
        while let Some(arg) = iter.next() {
            if arg == "--pid" {
                only_pid = iter.next().and_then(|value| value.parse().ok());
                if only_pid.is_none() {
                    return Err("--pid needs a number".into());
                }
            } else if arg != "--integrity" {
                return Err(format!("unknown integrity argument: {arg}").into());
            }
        }
        std::process::exit(integrity::run(only_pid));
    }
    if raw_args.iter().any(|arg| arg == "--syscall-latency") {
        let mut iterations = 10_000usize;
        let mut iter = raw_args.iter();
        while let Some(arg) = iter.next() {
            if arg == "--iterations" {
                iterations = iter
                    .next()
                    .and_then(|value| value.parse().ok())
                    .ok_or("--iterations needs a number")?;
            } else if arg != "--syscall-latency" {
                return Err(format!("unknown syscall latency argument: {arg}").into());
            }
        }
        std::process::exit(syscall_latency::run(iterations));
    }
    if raw_args.iter().any(|arg| arg == "--gpu-guard") {
        let mut samples = 5usize;
        let mut interval_ms = 1000u64;
        let mut allowed = Vec::new();
        let mut iter = raw_args.iter();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--gpu-guard" => {}
                "--samples" => {
                    samples = iter.next().and_then(|v| v.parse().ok()).ok_or("--samples needs a number")?;
                }
                "--interval-ms" => {
                    interval_ms = iter.next().and_then(|v| v.parse().ok()).ok_or("--interval-ms needs a number")?;
                }
                "--allow" => {
                    allowed.push(iter.next().ok_or("--allow needs a name")?.clone());
                }
                other => return Err(format!("unknown gpu guard argument: {other}").into()),
            }
        }
        std::process::exit(gpu_guard::run(samples, interval_ms, &allowed));
    }
    if raw_args.first().map(|arg| arg == "--file-integrity").unwrap_or(false) {
        // --file-integrity init BASELINE FILE...
        // --file-integrity check BASELINE
        let action = raw_args.get(1).map(|arg| arg.as_str()).unwrap_or("");
        let Some(baseline) = raw_args.get(2) else {
            return Err("--file-integrity needs init or check and a baseline file".into());
        };
        let code = match action {
            "init" => file_integrity::init(
                std::path::Path::new(baseline),
                &raw_args[3..],
            ),
            "check" => file_integrity::check(std::path::Path::new(baseline)),
            _ => return Err("--file-integrity needs init or check".into()),
        };
        std::process::exit(code);
    }
    if raw_args.iter().any(|arg| arg == "--network-guard") {
        let mut allowed_ports = Vec::new();
        let mut show_all = false;
        let mut iter = raw_args.iter();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--network-guard" => {}
                "--all" => show_all = true,
                "--allow-port" => {
                    allowed_ports.push(
                        iter.next()
                            .and_then(|value| value.parse().ok())
                            .ok_or("--allow-port needs a number")?,
                    );
                }
                other => return Err(format!("unknown network guard argument: {other}").into()),
            }
        }
        std::process::exit(network_guard::run(&allowed_ports, show_all));
    }
    if raw_args.first().map(|arg| arg == "--kernel-modules").unwrap_or(false) {
        // --kernel-modules
        // --kernel-modules init BASELINE
        // --kernel-modules check BASELINE
        let code = match raw_args.get(1).map(|arg| arg.as_str()) {
            None => kernel_module::list(),
            Some("init") => match raw_args.get(2) {
                Some(baseline) => kernel_module::init(std::path::Path::new(baseline)),
                None => return Err("--kernel-modules init needs a baseline file".into()),
            },
            Some("check") => match raw_args.get(2) {
                Some(baseline) => kernel_module::check(std::path::Path::new(baseline)),
                None => return Err("--kernel-modules check needs a baseline file".into()),
            },
            _ => return Err("--kernel-modules needs init or check".into()),
        };
        std::process::exit(code);
    }
    if raw_args.first().map(|arg| arg == "--suid-watch").unwrap_or(false) {
        // --suid-watch [PATH...]
        // --suid-watch init BASELINE [PATH...]
        // --suid-watch check BASELINE [PATH...]
        let code = match raw_args.get(1).map(|arg| arg.as_str()) {
            Some("init") => match raw_args.get(2) {
                Some(baseline) => suid_watch::init(std::path::Path::new(baseline), &raw_args[3..]),
                None => return Err("--suid-watch init needs a baseline file".into()),
            },
            Some("check") => match raw_args.get(2) {
                Some(baseline) => suid_watch::check(std::path::Path::new(baseline), &raw_args[3..]),
                None => return Err("--suid-watch check needs a baseline file".into()),
            },
            _ => suid_watch::list(&raw_args[1..]),
        };
        std::process::exit(code);
    }
    if raw_args.first().map(|arg| arg == "--persistence-watch").unwrap_or(false) {
        // --persistence-watch list [--root DIR]
        // --persistence-watch init|check BASELINE [--root DIR]
        let action = raw_args.get(1).map(|arg| arg.as_str()).unwrap_or("list");
        let mut baseline = "persistence-baseline.txt".to_string();
        let mut root = "/".to_string();
        let mut rest = raw_args.iter().skip(2).peekable();
        if action != "list" {
            if let Some(value) = rest.next() {
                baseline = value.clone();
            }
        }
        while let Some(arg) = rest.next() {
            if arg == "--root" {
                if let Some(value) = rest.next() {
                    root = value.clone();
                }
            }
        }
        std::process::exit(persistence_watch::run(
            action,
            std::path::Path::new(&baseline),
            std::path::Path::new(&root),
        ));
    }
    if raw_args.first().map(|arg| arg == "--disk-watch").unwrap_or(false) {
        std::process::exit(disk_watch::run());
    }
    if raw_args.first().map(|arg| arg == "--cpu-detail").unwrap_or(false) {
        let seconds = raw_args
            .get(1)
            .and_then(|value| value.parse().ok())
            .unwrap_or(1);
        std::process::exit(cpu_detail::run(seconds));
    }
    if raw_args.first().map(|arg| arg == "--power-detail").unwrap_or(false) {
        let seconds = raw_args
            .get(1)
            .and_then(|value| value.parse().ok())
            .unwrap_or(1);
        std::process::exit(power_detail::run(seconds));
    }
    if raw_args.first().map(|arg| arg == "--memory-detail").unwrap_or(false) {
        let seconds = raw_args
            .get(1)
            .and_then(|value| value.parse().ok())
            .unwrap_or(1);
        std::process::exit(memory_detail::run(seconds));
    }
    if raw_args.first().map(|arg| arg == "--observer").unwrap_or(false) {
        let seconds = raw_args
            .get(1)
            .and_then(|value| value.parse().ok())
            .unwrap_or(5);
        std::process::exit(observer::run(seconds));
    }
    if raw_args.first().map(|arg| arg == "--security-watch").unwrap_or(false) {
        std::process::exit(security_watch::run(
            raw_args.get(1).map(std::path::Path::new),
        ));
    }
    if raw_args.first().map(|arg| arg == "--log-watch").unwrap_or(false) {
        let Some(path) = raw_args.get(1) else {
            return Err("--log-watch needs a log file".into());
        };
        std::process::exit(log_watch::run(std::path::Path::new(path)));
    }
    let config = parse_config()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let file_len = ensure_input(&config)?;
    let vector_bytes = (config.dim * size_of::<f32>()) as u64;
    let total_vectors = (file_len / vector_bytes) as usize;

    if total_vectors == 0 {
        return Err("input contains no complete vectors".into());
    }

    let block_floats = (config.block_kib * 1024 / size_of::<f32>())
        .max(config.dim)
        / config.dim
        * config.dim;
    let vectors_per_block = block_floats / config.dim;

    let query: Vec<f32> = (0..config.dim)
        .map(|i| ((i % 17) as f32 - 8.0) / 8.0)
        .collect();
    let cpu_plan = cpu::plan_affinity(&config.cpu_affinity, cpu::allowed_cpus())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;

    // Decide the compute backend before starting the pipeline. In auto mode,
    // a missing GPU/driver is not fatal: the same pipeline runs on CPU.
    let mut cuda_engine = match config.backend {
        BackendMode::Cpu => None,
        BackendMode::Auto | BackendMode::Cuda => {
            match CudaEngine::new(config.dim, vectors_per_block) {
                Ok(engine) => Some(engine),
                Err(error) if config.backend == BackendMode::Auto => {
                    eprintln!("CUDA unavailable ({error}); falling back to CPU");
                    None
                }
                Err(error) => return Err(error.into()),
            }
        }
    };
    let backend_name = if cuda_engine.is_some() {
        "cuda"
    } else {
        "cpu"
    }
    .to_string();

    let mut ring = IoUring::new(config.queue_depth as u32).ok();
    let io_engine = if ring.is_some() {
        "io_uring"
    } else {
        "pread"
    }
    .to_string();

    eprintln!(
        "starting: vectors={} dim={} block={}KiB queue_depth={} iterations={} backend={} io={} cpu_io={:?} cpu_compute={:?} cpu_monitor={:?}",
        total_vectors,
        config.dim,
        config.block_kib,
        config.queue_depth,
        config.iterations,
        backend_name,
        io_engine,
        cpu_plan.io,
        cpu_plan.compute,
        cpu_plan.monitor
    );

    let metrics = Arc::new(Metrics::default());
    let stop_monitor = Arc::new(AtomicBool::new(false));
    let monitor = spawn_monitor(
        metrics.clone(),
        stop_monitor.clone(),
        Duration::from_millis(config.monitor_ms.max(50)),
        backend_name.clone(),
        io_engine.clone(),
        cpu_plan.clone(),
    );

    // Bounded channels provide backpressure between storage and compute.
    let pool_size = config.queue_depth * 2;
    let (pool_tx, pool_rx) = mpsc::sync_channel::<Vec<f32>>(pool_size);
    for _ in 0..pool_size {
        let _ = pool_tx.send(vec![0.0f32; block_floats]);
    }

    let (block_tx, block_rx) = mpsc::sync_channel::<Block>(config.queue_depth);
    let io_metrics = metrics.clone();
    let io_config = config.clone();
    let io_input = config.input.clone();

    let io_cpu = cpu_plan.io;
    let io_thread = thread::spawn(move || -> io::Result<()> {
        if let Err(error) = cpu::pin_current_thread(io_cpu) {
            eprintln!("could not pin I/O thread: {error}");
        }
        let file = File::open(&io_input)?;

        for iteration in 0..io_config.iterations {
            let mut first_vector = 0usize;

            while first_vector < total_vectors {
                let batch_blocks = io_config
                    .queue_depth
                    .min((total_vectors - first_vector).div_ceil(vectors_per_block));

                let mut buffers = Vec::with_capacity(batch_blocks);
                let mut offsets = Vec::with_capacity(batch_blocks);

                for block_index in 0..batch_blocks {
                    let buffer = pool_rx
                        .recv()
                        .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "buffer pool closed"))?;
                    buffers.push(buffer);
                    offsets.push(
                        (first_vector + block_index * vectors_per_block) as u64 * vector_bytes,
                    );
                }

                let started = Instant::now();
                let mut disable_io_uring = false;
                let outcomes = if let Some(ring) = ring.as_mut() {
                    match read_batch_io_uring(ring, &file, &mut buffers, &offsets) {
                        Ok(bytes) => bytes,
                        Err(error) => {
                            io_metrics.errors.fetch_add(1, Ordering::Relaxed);
                            eprintln!("io_uring read failed ({error}); falling back to pread");
                            disable_io_uring = true;
                            read_batch_pread(&file, &mut buffers, &offsets)?
                        }
                    }
                } else {
                    read_batch_pread(&file, &mut buffers, &offsets)?
                };
                if disable_io_uring {
                    ring = None;
                }

                let latencies: Vec<Duration> =
                    outcomes.iter().map(|outcome| outcome.latency).collect();
                io_metrics.record_read_batch(
                    outcomes.iter().map(|outcome| outcome.bytes).sum::<usize>() as u64,
                    started.elapsed(),
                    &latencies,
                );

                for (block_index, (buffer, outcome)) in
                    buffers.into_iter().zip(outcomes).enumerate()
                {
                    let valid_floats =
                        (outcome.bytes / size_of::<f32>() / io_config.dim) * io_config.dim;
                    io_metrics.queued_blocks.fetch_add(1, Ordering::Relaxed);

                    if block_tx
                        .send(Block {
                            iteration,
                            first_vector: first_vector + block_index * vectors_per_block,
                            valid_floats,
                            data: buffer,
                        })
                        .is_err()
                    {
                        return Ok(());
                    }
                }

                first_vector += batch_blocks * vectors_per_block;
            }
        }

        Ok(())
    });

    let compute_metrics = metrics.clone();
    let compute_config = config.clone();
    let compute_cpu = cpu_plan.compute;
    let compute_thread = thread::spawn(move || -> Result<Vec<(usize, f32)>, String> {
        if let Err(error) = cpu::pin_current_thread(compute_cpu) {
            eprintln!("could not pin compute thread: {error}");
        }

        let mut scores = vec![0.0f32; vectors_per_block];
        let mut top: Vec<(usize, f32)> = Vec::new();

        fn update_top(
            top: &mut Vec<(usize, f32)>,
            block: &Block,
            scores: &[f32],
            config: &Config,
        ) {
            // Keep the best candidates from the final pass. Earlier passes
            // still exercise the full I/O and compute pipeline.
            if block.iteration + 1 == config.iterations {
                for (index, score) in scores.iter().enumerate() {
                    top.push((block.first_vector + index, *score));
                }
                top.sort_by(|a, b| b.1.total_cmp(&a.1));
                top.truncate(config.top_k);
            }
        }

        if let Some(engine) = cuda_engine.as_mut() {
            struct Pending {
                slot: usize,
                block: Block,
                num_vectors: usize,
                started: Instant,
            }

            let mut pending: Option<Pending> = None;
            let mut next_slot = 0usize;

            while let Ok(block) = block_rx.recv() {
                compute_metrics
                    .queued_blocks
                    .fetch_sub(1, Ordering::Relaxed);
                let num_vectors = block.valid_floats / compute_config.dim;
                let started = Instant::now();

                // Submit this block before collecting the previous one. The
                // two slots use separate streams and pinned buffers, so the
                // GPU can work on this block while the CPU handles the last.
                engine.submit(
                    next_slot,
                    &block.data[..block.valid_floats],
                    &query,
                )?;
                let submitted = Pending {
                    slot: next_slot,
                    block,
                    num_vectors,
                    started,
                };
                next_slot ^= 1;

                if let Some(previous) = pending.replace(submitted) {
                    let collected = engine
                        .collect(previous.slot, &mut scores[..previous.num_vectors])?;
                    debug_assert_eq!(collected, previous.num_vectors);
                    compute_metrics
                        .record_compute(previous.num_vectors, previous.started.elapsed());
                    update_top(
                        &mut top,
                        &previous.block,
                        &scores[..previous.num_vectors],
                        &compute_config,
                    );
                    let _ = pool_tx.send(previous.block.data);
                }
            }

            if let Some(previous) = pending.take() {
                let collected =
                    engine.collect(previous.slot, &mut scores[..previous.num_vectors])?;
                debug_assert_eq!(collected, previous.num_vectors);
                compute_metrics
                    .record_compute(previous.num_vectors, previous.started.elapsed());
                update_top(
                    &mut top,
                    &previous.block,
                    &scores[..previous.num_vectors],
                    &compute_config,
                );
                let _ = pool_tx.send(previous.block.data);
            }
        } else {
            while let Ok(block) = block_rx.recv() {
                compute_metrics
                    .queued_blocks
                    .fetch_sub(1, Ordering::Relaxed);
                let num_vectors = block.valid_floats / compute_config.dim;
                let started = Instant::now();

                for (index, vector) in block.data[..block.valid_floats]
                    .chunks_exact(compute_config.dim)
                    .enumerate()
                {
                    scores[index] = dot_product(vector, &query);
                }

                compute_metrics.record_compute(num_vectors, started.elapsed());
                update_top(
                    &mut top,
                    &block,
                    &scores[..num_vectors],
                    &compute_config,
                );
                let _ = pool_tx.send(block.data);
            }
        }

        Ok(top)
    });

    let io_result = io_thread.join().expect("I/O thread panicked");
    let compute_result = compute_thread.join().expect("compute thread panicked");

    stop_monitor.store(true, Ordering::Relaxed);
    let _ = monitor.join();

    io_result?;
    let top = compute_result?;

    let read_bytes = metrics.read_bytes.load(Ordering::Relaxed);
    let read_ops = metrics.read_ops.load(Ordering::Relaxed);
    let compute_vectors = metrics.compute_vectors.load(Ordering::Relaxed);

    let mut latency_samples = metrics
        .read_latency_samples_ns
        .lock()
        .map(|samples| samples.clone())
        .unwrap_or_default();
    let latency_sample_count = latency_samples.len();
    let read_p50 = percentile(&mut latency_samples.clone(), 0.50);
    let read_p95 = percentile(&mut latency_samples.clone(), 0.95);
    let read_p99 = percentile(&mut latency_samples, 0.99);

    println!(
        "{{\"summary\":true,\"backend\":\"{}\",\"io_engine\":\"{}\",\"read_bytes\":{},\
         \"read_ops\":{},\"compute_vectors\":{},\"errors\":{},\
         \"read_latency_samples\":{},\"read_latency_ns\":{{\"p50\":{},\"p95\":{},\"p99\":{}}},\"cpu_assigned\":{{\"io\":{},\"compute\":{},\"monitor\":{}}}}}",
        backend_name,
        io_engine,
        read_bytes,
        read_ops,
        compute_vectors,
        metrics.errors.load(Ordering::Relaxed),
        latency_sample_count,
        read_p50,
        read_p95,
        read_p99,
        cpu_plan.io.map_or_else(|| "null".into(), |cpu| cpu.to_string()),
        cpu_plan
            .compute
            .map_or_else(|| "null".into(), |cpu| cpu.to_string()),
        cpu_plan
            .monitor
            .map_or_else(|| "null".into(), |cpu| cpu.to_string())
    );
    println!("top-k: {top:?}");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_picks_ranked_samples() {
        let mut samples: Vec<u64> = (1..=100).collect();
        assert_eq!(percentile(&mut samples.clone(), 0.50), 50);
        assert_eq!(percentile(&mut samples.clone(), 0.95), 95);
        assert_eq!(percentile(&mut samples, 0.99), 99);
        assert_eq!(percentile(&mut [], 0.99), 0);
    }

    #[test]
    fn each_request_contributes_its_own_latency_sample() {
        let metrics = Metrics::default();
        // One slow request among fast ones: a batch-average would hide it,
        // per-request samples must keep it visible at p99.
        let mut latencies = vec![Duration::from_micros(10); 99];
        latencies.push(Duration::from_millis(5));
        metrics.record_read_batch(100 * 262_144, Duration::from_millis(6), &latencies);

        assert_eq!(metrics.read_ops.load(Ordering::Relaxed), 100);
        let mut samples = metrics.read_latency_samples_ns.lock().unwrap().clone();
        assert_eq!(samples.len(), 100);
        assert_eq!(percentile(&mut samples.clone(), 0.50), 10_000);
        assert_eq!(percentile(&mut samples, 0.99), 10_000);
        assert_eq!(*samples.iter().max().unwrap(), 5_000_000);
    }
}
