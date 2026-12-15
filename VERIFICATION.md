# Verification

These checks were run on 15 December 2026.

The CPU pipeline read 262,144 vectors, processed all of them, and finished
with no errors:

```json
{"backend":"cpu","io_engine":"pread","read_bytes":134217728,"read_ops":512,"compute_vectors":262144,"errors":0}
```

A separate Python program recomputed every dot product from the same file.
Its Top-10 matched the Rust result exactly, in the same order. The largest
score difference was `0.000001648`.

Read latency is recorded per request. In a three-iteration run there were
1,536 read operations and 1,536 latency samples, with p50 at 44 µs and p99
at 5.07 ms. Two unit tests pass, including one that checks a slow request
is not hidden by faster ones.

CUDA, NVML, and `io_uring` still need testing on suitable hardware. This
machine had no NVIDIA GPU, and the reader fell back to `pread`.
