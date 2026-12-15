# Changelog

## 0.0.3

Added CPU placement for the I/O, compute, and monitor threads. The monitor
now reports CPU use, load, and per-core activity. CUDA now uses pinned
memory, two streams, and double buffering.

## 0.0.2

Read latency is now measured for each request. Slow reads are no longer
hidden by batch averages.

## 0.0.1

Added the first storage, CPU, and CUDA scoring pipeline with live I/O and
GPU monitoring.
