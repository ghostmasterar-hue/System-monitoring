# Roadmap

This repository is for cybersecurity and low-level engineering.
We will build small tools.
Each tool must be easy to test.

## Rules

- Branch names: four words or less.
- Commit messages: four words or less.
- Code and docs: English only.
- Docs: short, simple, and human.
- Each feature adds `0.0.1`.
- Each feature gets a tag and a release.
- After 255 small updates, add `0.1.0`.
- A full new version adds `1.0.0`.
- Current version: `0.0.8`.

## Next tools

### 1. Process integrity monitor

Watch important processes.
Warn if a running program changes in a strange way.

- Branch: `process-integrity-monitor`
- First commit: `Add process integrity monitor`
- Test: a bad test process must warn. A clean process must not.

### 2. Syscall latency profiler

Measure how long system calls take.
Show slow calls clearly.

- Branch: `syscall-latency-profiler`
- First commit: `Add syscall latency profiler`
- Test: added delay must show in the slow results.

### 3. GPU workload guard

Watch GPU use.
Warn about strange processes, memory growth, heat, or power use.

- Branch: `gpu-workload-guard`
- First commit: `Add gpu workload guard`
- Test: a test workload must be seen. An idle GPU must stay quiet.

## Order

The process integrity monitor is done.
The syscall latency profiler is done.
The GPU workload guard is done.
It was tested on a real RTX 4070 Laptop GPU.
Idle samples stayed quiet. A 99% workload warned.

## More tools

### 4. File integrity monitor

Done in `0.0.8`.
Test: a changed file must warn. A clean file must not.

### 5. Network connection guard

List open network connections.
Warn about strange listening ports.

- Branch: `network-connection-guard`
- First commit: `Add network connection guard`
- Test: a test listener must be seen.

### 6. Kernel module watch

List loaded kernel modules.
Warn when the list changes.

- Branch: `kernel-module-watch`
- First commit: `Add kernel module watch`
- Test: a changed list must warn.
