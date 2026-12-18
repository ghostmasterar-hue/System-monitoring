# Ring 0 design

The goal is simple: see almost everything, cost almost nothing.
The budget is under 0.1 percent of the whole machine.

## Two layers

Ring 0 is the kernel. Our code does not run there as a module.
A bad module can crash the machine and hide real attacks.
Instead we use eBPF. The kernel checks each program before it runs.
It can watch system calls, scheduling, and network events.
See the `ebpf-syscall-guard` project for that layer.

Ring 3 is normal programs. This project lives here.
It only reads counters the kernel already keeps.
It does not poll hot paths and it does not wake up often.

## How the cost stays low

- Filter in the kernel first. Quiet events never reach ring 3.
- Count in the kernel. Send one summary, not one message per event.
- Sample busy paths. Security events are never sampled away.
- Read `/proc` and `/sys` at most once per second.
- Sleep between reads. The observer measures its own cost and
  warns if it reaches 0.1 percent of the whole machine.

## What can be seen

- Each CPU core: busy share, frequency, and load.
- Heat: thermal zones and hardware sensors in `/sys`.
- Memory, swap, disks, processes, files, and connections.
- System calls and backdoor signs through eBPF.

## What cannot be seen

No program can watch single transistors.
That level is inside the chip and has no software window.
We see its shadows instead: frequency, voltage steps, heat,
throttling, and error counters. That is the finest honest view.
