# Verification

We ran these checks on 15 December 2026.

Seventeen unit tests passed.

The CPU run read and scored 786,432 vectors.
It had no errors.
The reader, worker, and monitor used CPUs 0, 1, and 2.

We also checked the result with a separate Python program.
The Top-10 matched exactly.

CUDA and `io_uring` still need tests on the right hardware.
This machine had no NVIDIA GPU.
The reader used `pread` instead.

For process integrity, a clean `sleep` process had no warnings.
A test process with writable executable memory and `LD_PRELOAD` set warned.

For system call latency, a 1 ms sleep measured about 1.08 ms at p50.
Fast calls stayed near or below a few microseconds.

For the GPU guard, the warning logic passed its tests.
An idle test snapshot stayed quiet.
A strange test snapshot warned.
This machine had no GPU.
The guard was later tested on an RTX 4070 Laptop GPU.
Idle samples stayed quiet.
A 99% workload warned about high use.
NVML showed no processes, so hidden busy work now warns too.

For file integrity, a clean file passed.
After one byte changed, the check warned.
