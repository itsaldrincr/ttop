# ttop

One terminal screen for every machine you run: CPU and its temperature, memory, GPU, disk, network and processes, read over the ssh access you already have. No daemon, no open port, and about 1% of one core per machine.

![ttop --demo: the overview of nine machines, then one machine's detail](docs/media/demo.gif)

The recording is `ttop --demo`, which shows invented machines. Run it yourself without any setup.

## How it works

`ttop` starts `ttop probe` over ssh on each machine in your config. Each probe streams small JSON snapshots over ssh's stdin and stdout, and exits when `ttop` closes. The machine you sit at is read in-process. Every machine samples every 2.5 s. The one you open in `detail` samples every second and lists every process. See `docs/architecture.md`.

## Install

Linux (x86_64, aarch64) and macOS (Apple Silicon). ttop needs Rust 1.95 or later to build, and `ssh` with key-based login to each machine.

1. Build and install it here, and copy it to the machines you name:

   ```sh
   sh scripts/setup.sh nas web=admin@web.lan
   ```

   If `target/release/ttop` does not exist, the script builds it. It installs `~/.local/bin/ttop`, writes `~/.config/ttop/config.toml` if none exists, and copies the binary to each machine with the same OS and architecture. For a machine that needs a different build, it prints the target to build. Run it again with `--binary PATH-TO-THAT-BUILD`. Use `--remote-dir DIR` to install under a different directory of each machine's home (default `.local/bin`).

2. Check everything:

   ```sh
   ttop doctor
   ```

   A line that starts with `FAIL` or `warn` has the fix on the line below it.

3. Run `ttop`.

With a coding agent (Claude Code, Codex), ask it to set up ttop: `AGENTS.md` tells it how.

## Use

```sh
ttop                    # the fleet monitor
ttop --demo             # try it on made-up machines: no ssh, no config, nothing real
ttop doctor [--json]    # check the config and every machine
ttop measure [--full]   # what each probe costs, and how fresh its data is
ttop probe --once       # one JSON snapshot of this machine
ttop ps [PATTERN]       # every process, arguments masked; --json, --box BOX, --kill
ttop snapshot           # one reading of every machine as JSON lines, then exit
ttop --version          # the release and the first 7 characters of the build commit
```

`ttop`, `doctor` and `measure` accept `--config PATH`. `--demo` needs no config; it shows nine invented machines, and a confirmed signal there replies `demo: not sent`. Press `?` in `ttop` for the key list.

`overview` shows one row per machine: meters, and on a wide terminal a CPU history graph and network rates. Below the rows it lists the busiest processes on every machine. `detail` shows one machine in full, with the other machines in a strip at the bottom.

| Screen | Key | Action |
|---|---|---|
| Both | `?` or `F1` | Show or hide help |
| `overview` | `↑` `↓` or `j` `k` | Select a machine |
| `overview` | `Enter`, `→` or `l` | Open it in `detail` |
| `overview` | `r` | Retry the selected machine's link now |
| `overview` | `q` or `Esc` | Quit |
| `detail` | `↑` `↓`, `PgUp`, `PgDn` | Move in the process table |
| `detail` | `Tab`, `Shift+Tab` | Next or previous machine |
| `detail` | `/` | Filter processes (case-insensitive; `Enter` ends it) |
| `detail` | `c` `m` `i` `g` `p` `n` | Sort by CPU, memory, I/O, GPU, PID or name |
| `detail` | `t`, `K` | Ask to send SIGTERM or SIGKILL |
| `detail` | `Esc`, `←` or `h` | Back to `overview` |
| `detail` | `r`, `q` | Retry the link, quit |

Sorts put the largest first. PID and name sort in ascending order.

The mouse works too. A click selects a machine, and a second click opens it. The wheel moves the selection or the process table. In `detail`, a click selects a process or opens a machine from the strip. Signals are keyboard-only.

`t` and `K` always ask first: press `y` to send, or any other key to cancel. The signal goes only to the process you confirmed: the probe checks the PID's start time before sending it.

`ttop snapshot [--machines a,b] [--full]` is for programs and agents: it reads every machine once, in parallel, and prints one JSON line each, `{"machine", "state", "snapshot"}` or `{"machine", "state", "error"}`, with `state` one of `live`, `asleep`, `maint`, `no-ttop` or `unreachable`. The snapshot is the probe's own, arguments masked, after a 1 s CPU window; `--full` lists every process instead of the top 5. It wakes nothing and retries nothing, gives each machine 8 s, and exits 1 when any machine was unreachable.

`ttop ps` prints every process once, for scripts and agents: PID, PPID, user, age, state, the kernel wait channel (Linux), the pid of the nearest `claude` ancestor (SESSION), and the command line with credentials masked. A PATTERN is a regular expression over the masked command line and the process name, so a token never matches. `--box BOX` runs it on another machine over ssh. `--kill PATTERN [--signal NAME]` signals your own matching processes without asking, never its own process tree. Run inside an agent session (`claude`, `codex` or `agy`), it reaches only that session's processes; run outside one, as in a terminal or over `--box`, it reaches only processes of no session; `--any-session` (or `SHARED_KILL_OK=1`) lifts that. It exits 1 when nothing matched.

## Configure

`config/ttop.example.toml` lists every key. The smallest config is one table per machine:

```toml
[[machine]]
name = "nas"
ssh = "admin@nas.lan"   # default: the name
```

## Cost

Measured on 11 machines, from a 2013 laptop to a 32-thread workstation: 0.1–2.5% of one core per probe at the normal rate, and 0.4–5.7% for the machine open in `detail`. The full table is in `docs/performance.md`.

## Thanks

ttop reads macOS through [`sysinfo`](https://github.com/GuillaumeGomez/sysinfo) and [`macmon`](https://github.com/vladkens/macmon), and draws with [`ratatui`](https://github.com/ratatui/ratatui). [`rigtop`](https://github.com/akivajp/rigtop) informed the Linux GPU approach.

## Licence

MIT. See `LICENSE`.
