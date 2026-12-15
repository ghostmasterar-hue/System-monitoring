# Verification

These checks were run on 15 December 2026.

Eight unit tests pass. They cover latency percentiles, CPU placement,
CPU telemetry parsing, and utilization calculations.

The CPU pipeline ran for three iterations with automatic CPU placement:

```json
{"backend":"cpu","io_engine":"pread","read_bytes":402653184,"read_ops":1536,"compute_vectors":786432,"errors":0,"read_latency_samples":1536,"cpu_assigned":{"io":0,"compute":1,"monitor":2}}
```

Monitor records included allowed CPUs, assigned CPUs, total and process
CPU use, load average, and per-core use. Runs with `--cpu-affinity off`
and `--cpu-affinity 3,2,1` also completed with no errors. A disallowed CPU
was rejected before the pipeline started.

A separate Python program recomputed every dot product from the same file.
Its Top-10 matched the Rust result exactly, in the same order. The largest
score difference was `0.000001648`.

CUDA, NVML, and `io_uring` still need testing on suitable hardware. This
machine had no NVIDIA GPU, and the reader fell back to `pread`. The CUDA
pinned-buffer and stream code compiles, but it has not run on a real GPU.
