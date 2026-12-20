# Changelog

## 0.0.19

Added memory detail.
It shows cache, slab, committed memory, swap and fault rates, and OOM kills.

## 0.0.18

Added power detail.
It shows watts, voltage, and throttle counts where exposed.

## 0.0.17

Added CPU detail per core and a monitoring plan.
It splits user, system, iowait, interrupts, steal, and idle.

## 0.0.16

Added a quiet observer and a ring 0 design note.
It watches each CPU and heat sensor for under 0.1 percent cost.

## 0.0.15

Added a security watch.
It looks for backdoor signs in logs, processes, files, and connections.

## 0.0.14

Added a disk watch.
It warns when a disk is almost full.

## 0.0.13

Added a log watch.
It warns about failed logins, crashes, and kernel panics.

## 0.0.12

Added a persistence watch.
It checks cron jobs, systemd units, and SSH keys for changes.

## 0.0.11

Added a setuid file watch.
It lists setuid and setgid files and warns when the list changes.

## 0.0.10

Added a kernel module watch.
It lists loaded modules and warns when the list changes.

## 0.0.9

Added a network connection guard.
It lists listening ports and warns about public listeners.

## 0.0.8

Added a file integrity check.
It remembers file hashes and warns when a file changes or goes missing.

## 0.0.7

The GPU guard now tries the newer process lists first.
It also warns when the GPU is busy but no process is visible.

## 0.0.6

Added a GPU workload guard.
It warns about high use, heat, fast memory growth, and unknown processes.

## 0.0.5

Added a system call latency check.
It shows the middle value and the slow tail for each call.

## 0.0.4

Added a process integrity check.
It warns about deleted programs, strange memory, tracing, and preload hooks.

## 0.0.3

The reader, worker, and monitor can now use separate CPUs.
The report now shows CPU use.
CUDA now uses two work lanes.

## 0.0.2

Read delay is now measured for each read.
Slow reads are easier to see.

## 0.0.1

Added the first file reader and CPU/GPU scoring tool.
It also shows live I/O and GPU reports.
