# Monitoring plan

Cost rule for every item: under 0.1 percent of the whole machine.
Read counters the kernel already keeps. Sleep between reads.
Filter and count in the kernel with eBPF where events are busy.

## What we have

- CPU: busy share per core, assigned CPUs, load average.
- CPU detail: user, system, iowait, irq, softirq, steal, idle per core.
- CPU speed and heat sensors when the machine exposes them.
- Power: watts, voltage, and throttle counts where exposed.
- GPU: use, heat, memory, power, processes, hidden work warning.
- Memory: total and available in reports.
- Disk: free space per real disk, read delay per request.
- Network: listening ports and public listeners.
- Processes: integrity signs, deleted programs, preload hooks.
- Files: hashes, setuid files, persistence files, kernel modules.
- Logs: failed logins, crashes, backdoor signs.
- Security: strange logs, hidden files, public connections.

## What is missing, in build order

1. Memory detail: cache, buffers, slab, committed, swap rate,
   page faults, OOM kills, ECC errors where exposed.
2. GPU detail: engine split, copy and video load, PCIe rate,
   hotspot and memory heat, fan, power limit, throttle reason, Xid.
3. Storage detail: read and write rate, IOPS, queue depth,
   await, active time, inode use, SMART and NVMe health.
4. Network detail: RX and TX rate, drops, errors, retransmits,
   link speed, socket states, per-process traffic, Wi-Fi signal.
5. Process detail: tree, owner, command, state, RSS, threads,
   open files, failed services, containers through cgroups.
6. Board and battery: fan speed, voltages, battery health,
   cycles, charge power, and time left.
7. System events: uptime, boot time, logged-in users, clock
   offset, PCIe link state, USB changes, kernel error logs.

## Honest limits

- Single transistors cannot be watched from software.
- Voltage, watts, SMART, and some GPU sensors may need root,
  a driver, or hardware that exposes them.
- Windows-only items need a Windows build. This project is Linux.
- Each item ships only after a test proves it on real data
  or on a fixed sample that matches the kernel format.
