# Roadmap

This repository is moving toward cybersecurity and low-level engineering.
Each project should stay small, measurable, and honest about what was
actually tested.

## Working rules

- Branch names: at most four words.
- Commit messages: at most four words.
- Code and documentation: English only.
- Documentation: short, explanatory, and written in a natural human tone.
- Every performance or detection claim needs a repeatable test.
- Ship feature by feature. Each feature adds `0.0.1`, with a tag and
  release. After 255 patch increments, or when several special features
  justify it, add `0.1.0`. A full version update adds `1.0.0`.
- Current version: `0.0.3`, with CPU management and CUDA double buffering.

## Next projects

### 1. Process integrity monitor

Watch selected processes for unexpected executable mappings, deleted
binaries still running, and sudden changes in open file descriptors.
Start with `/proc`; add eBPF only when polling becomes the bottleneck.

- Branch: `process-integrity-monitor`
- First commit: `Add process integrity monitor`
- Proof: a test process triggers each alert, and a clean process does not.

### 2. Syscall latency profiler

Measure per-syscall latency distributions for a target workload, with
p50, p95, and p99 reported separately. The point is to find tail
latency that averages hide, especially around file and network I/O.

- Branch: `syscall-latency-profiler`
- First commit: `Add syscall latency profiler`
- Proof: injected delays appear in p99 without moving p50 much.

### 3. GPU workload guard

Extend the current I/O and GPU monitor with checks for unexpected GPU
processes, memory growth, and power or temperature anomalies. This is
useful both for shared lab machines and for spotting unauthorized use.

- Branch: `gpu-workload-guard`
- First commit: `Add gpu workload guard`
- Proof: a synthetic workload is detected, and idle runs stay quiet.

## Order

Start with the process integrity monitor. It needs no special
hardware, it fits the repository name, and it builds the `/proc`
foundation the other two projects can reuse.
