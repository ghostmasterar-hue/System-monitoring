# io-gpu-monitor

A small Rust experiment that reads vectors from storage, scores them on the
CPU or GPU, and reports what the pipeline is doing while it runs.

The reader uses `io_uring` when available and falls back to `pread`. A
bounded queue and reusable buffers keep memory use under control. Compute
uses a small CUDA kernel when a GPU is available, with a CPU fallback for
machines without one.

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

## What it reports

The monitor prints JSON lines with read throughput, IOPS, queued blocks,
per-request read latency percentiles, process I/O, and NVIDIA GPU telemetry
through NVML when available.

## Current limits

Each CUDA block is still copied from host memory to the GPU, and Top-k runs
on the host. Pinned memory, CUDA streams, and double buffering are the next
steps. See `VERIFICATION.md` for what has actually been tested.
