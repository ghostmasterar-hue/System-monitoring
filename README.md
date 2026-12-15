# io-gpu-monitor

A small Rust experiment that reads vectors from storage, scores them on the
CPU or GPU, and reports what the pipeline is doing while it runs.

The reader uses `io_uring` when available and falls back to `pread`. A
bounded queue and reusable buffers keep memory use under control. Compute
uses a small CUDA kernel when a GPU is available, with a CPU fallback for
machines without one.

By default, the I/O, compute, and monitor threads are pinned to separate
allowed CPUs. CUDA uses two streams with pinned host buffers, so one block
can move through the GPU while the CPU collects the previous block.

## Run it

```bash
cargo run --release -- --iterations 10 --backend auto
```

If `vectors.bin` is missing, the program creates 262,144 synthetic vectors
with 128 dimensions. To use your own raw little-endian `f32` file:

```bash
cargo run --release -- --input vectors.bin --dim 128 --backend cuda
```

Use `--backend cpu` to force CPU scoring, or `--backend cuda` when falling
back silently would hide a problem.

CPU placement can be changed when needed:

```bash
# Do not pin threads.
cargo run --release -- --cpu-affinity off

# Pin I/O, compute, and monitor threads in that order.
cargo run --release -- --cpu-affinity 2,4,6
```

## What it reports

The monitor prints JSON lines with read throughput, IOPS, queued blocks,
per-request read latency percentiles, process I/O, CPU placement and use,
load average, per-core use, and NVIDIA GPU telemetry through NVML when
available.

## Current limits

Top-k still runs on the host after CUDA scoring. See `VERIFICATION.md` for
what has actually been tested and `CHANGELOG.md` for release notes.
