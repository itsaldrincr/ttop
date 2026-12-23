# Architecture

ttop is one binary in two roles. `ttop` is the terminal UI on the machine you sit at. `ttop probe` is the collector that `ttop` starts over ssh on every other machine. The probe writes JSON lines to stdout, reads control lines from stdin, and exits when its stdin closes. The local machine is sampled in-process through the same loop.

## Crates

| Crate | Owns | Never does |
|---|---|---|
| `ttop-core` | Snapshot types, the wire protocol, credential masking, the Linux and macOS collectors, sorting and filtering | ssh, terminal output |
| `ttop-transport` | The probe loop, ssh links, retries, sampling tiers, signal delivery | Rendering, sysfs parsing |
| `ttop-cli` | The config file, the TUI (`overview`, `detail`, fleet strip), `doctor`, `measure` and `ps` | Transport or collector logic |

## Rules the code keeps

**No daemon and no listening port.** A probe runs only while `ttop` is open, over the ssh access you already have. Nothing new to secure, nothing left running.

**Two sampling tiers.** Every machine runs at the summary tier (2.5 s, totals and top 5 processes). Only the machine open in `detail` runs at the full tier (1 s, every process, per-process disk and GPU). See `docs/performance.md` for what each costs.

**Never wake a sleeping GPU.** On Linux, each GPU's and NPU's `power/runtime_status` is read first. A `suspended` device is shown as asleep and nothing else of it is read: `gpu_busy_percent`, xe's `gtidle` files and `nvidia-smi` all resume the device. A laptop's discrete GPU in D3cold stays there.

**Never retry-storm a sleeping machine.** A machine marked `wakeable` whose ssh does not connect is shown as asleep and gets no automatic retries. A machine in maintenance gets none either. A machine that was live and drops, and every other machine, backs off 2 s, 4 s, 8 s and so on, up to 60 s. A machine where `ttop` is not installed shows `no ttop` and is not retried. `r` retries by hand.

**Mask credentials before they leave the probe.** Command lines are masked on the machine they came from, so tokens in arguments never cross the wire, reach the screen, or appear in `ttop probe --once` output. If a masking pattern cannot finish, the whole argument is masked.

**Confirm every signal, and never escalate.** `t` (SIGTERM) and `K` (SIGKILL) always ask first. The probe sends the signal as your ssh user, and refuses if the PID now belongs to a process with a different start time.

**Read more, never kill more.** A probe installed with `CAP_SYS_PTRACE` (`probe.privileged_command`) can read other users' DRM `fdinfo`, so their GPU use shows. Their `/proc/<pid>/io` (mode 0400) and `/proc/<pid>/fd` (0500) stay closed: file permissions are checked before the ptrace check, so their disk use stays hidden (seen on a NixOS 7.3 kernel, 2026-12-15). The probe clears its ambient and inheritable capabilities at start and runs tools such as `nvidia-smi` by absolute path from fixed system directories, so no child gets the capability. It never gets `CAP_KILL`, so signals keep your user's permissions.

**A CPU temperature, or the reason there is none.** On Linux the probe reads the whole-package value from hwmon (`coretemp`, `k10temp`, `cpu_thermal`, `soc_thermal`), never `acpitz`, which is often a fixed number. On macOS it is the hottest of the CPU's SMC sensors (`TC*`, `Tp*`), and `detail` names it: one busy core can read 110 °C while macOS reports no thermal pressure. Under WSL the kernel has no sensor, so the probe keeps Windows' `typeperf.exe` running for as long as it runs, and reads the thermal zone from it. A virtual machine has none either: with `guest_of` set, ttop shows its host's, marked `host`. The limit is where the CPU slows itself, from the sensor, or the maker's published figure for the few chips listed in `collect/linux/temp.rs`. The peak and the slowed share cover the last five minutes, or the time since the probe started when that is shorter: about one second in `ttop snapshot`. `throttled_ms` counts from boot, so two snapshots give the share between them. Only Intel CPUs keep that count.

**NVIDIA through `nvidia-smi`, not NVML.** Linux builds are static musl binaries so one file runs on any distribution, and a static binary cannot load the driver's glibc `libnvidia-ml.so`. One query costs about 10 ms of CPU.
