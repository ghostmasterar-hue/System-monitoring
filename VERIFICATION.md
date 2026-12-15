# Verification

We ran these checks on 15 December 2026.

Eight unit tests passed.

The CPU run read and scored 786,432 vectors.
It had no errors.
The reader, worker, and monitor used CPUs 0, 1, and 2.

We also checked the result with a separate Python program.
The Top-10 matched exactly.

CUDA and `io_uring` still need tests on the right hardware.
This machine had no NVIDIA GPU.
The reader used `pread` instead.
