# io-gpu-monitor

This small Rust program reads vectors from a file.
It scores them with the CPU or GPU.
It also shows simple live reports while it works.

## Run

```bash
cargo run --release -- --iterations 10 --backend auto
```

If `vectors.bin` does not exist, the program creates test data.

You can also use your own file:

```bash
cargo run --release -- --input vectors.bin --dim 128 --backend cuda
```

Use `--backend cpu` to use only the CPU.
Use `--backend cuda` to require the GPU.

## CPU and GPU

By default, the program gives the reader, worker, and monitor separate CPUs.

You can turn this off:

```bash
cargo run --release -- --cpu-affinity off
```

You can also choose the CPUs yourself:

```bash
cargo run --release -- --cpu-affinity 2,4,6
```

The order is reader, worker, then monitor.

CUDA uses two work lanes.
This lets the GPU work on one block while the CPU finishes the last one.

## Process integrity

Check all processes:

```bash
cargo run --release -- --integrity
```

Check one process:

```bash
cargo run --release -- --integrity --pid 1234
```

It prints one JSON line for each warning.
A warning is a sign to look closer. It is not proof of an attack.

## System call latency

```bash
cargo run --release -- --syscall-latency
```

It times a few common system calls.
The slowest calls come first.
A 1 ms sleep is included, so the slow end is easy to check.

## GPU guard

```bash
cargo run --release -- --gpu-guard --samples 10
```

Only allow known process names:

```bash
cargo run --release -- --gpu-guard --allow python3
```

## File integrity

Save hashes:

```bash
cargo run --release -- --file-integrity init baseline.txt /etc/passwd
```

Check them later:

```bash
cargo run --release -- --file-integrity check baseline.txt
```

## Network guard

List listening ports:

```bash
cargo run --release -- --network-guard
```

It warns when a port listens on all interfaces.
Allow a known port like this:

```bash
cargo run --release -- --network-guard --allow-port 22
```

Use `--all` to also show open connections.

## Kernel modules

List loaded modules:

```bash
cargo run --release -- --kernel-modules
```

Save the list, then check it later:

```bash
cargo run --release -- --kernel-modules init modules.txt
cargo run --release -- --kernel-modules check modules.txt
```

It warns when a module is added or removed.

## Setuid files

List setuid and setgid files:

```bash
cargo run --release -- --suid-watch
```

Save the list, then check it later:

```bash
cargo run --release -- --suid-watch init suid.txt
cargo run --release -- --suid-watch check suid.txt
```

It warns when a file is added, removed, or changed.
You can also give your own folders to scan.

## Persistence watch

```bash
cargo run --release -- --persistence-watch list
cargo run --release -- --persistence-watch init baseline.txt
cargo run --release -- --persistence-watch check baseline.txt
```

## Log watch

```bash
cargo run --release -- --log-watch /var/log/auth.log
```

## Disk watch

```bash
cargo run --release -- --disk-watch
```

## Security watch

```bash
cargo run --release -- --security-watch
cargo run --release -- --security-watch /var/log/auth.log
```

## Observer

```bash
cargo run --release -- --observer 5
```

It prints each CPU, its speed, heat sensors, and its own cost.
See `RING0.md` for the design.

## CPU detail

```bash
cargo run --release -- --cpu-detail 1
```

## Power detail

```bash
cargo run --release -- --power-detail 1
```

It shows watts, voltage, and throttle counts where the machine exposes them.
Some sensors need root or other hardware. Then it says so plainly.

## Memory detail

```bash
cargo run --release -- --memory-detail 1
```

It shows cache, buffers, slab, committed memory, swap and page fault
rates, and OOM kills. ECC errors show where the machine exposes them.

See `PLAN.md` for what is built and what comes next.

## Reports

The program prints JSON lines.
They show read speed, read delay, CPU use, and GPU use when available.

## Notes

The final Top-k step still runs on the CPU.
See `VERIFICATION.md` for the tests.
See `CHANGELOG.md` for version notes.
