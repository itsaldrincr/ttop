# Setting up ttop for a user

You are an agent helping a person install ttop on their machines. Each person's network is different, so find out what theirs is, then use the tools below. Developing ttop itself: read `CONTRIBUTING.md` and `docs/architecture.md` instead.

## Rules

- Ask before every `sudo` command, and before installing anything outside `~/.local/bin` or `~/.config/ttop`.
- Never put a password or key in the config. ttop uses `ssh` in batch mode, and key-based login is the user's to set up. If it fails, tell them what to fix.
- Do not start a service, daemon or cron job. ttop needs none.
- After each change, run `ttop doctor` and read what it says before going on.
- To read the machines from a script, use `ttop snapshot` (JSON lines), not the screen. It also checks the setup: every machine should come back `live`.
- To list or stop processes, use `ttop ps [PATTERN]` and `ttop ps --kill PATTERN`, not `ps`, `pgrep -f` or `pkill -f`: those print or match raw arguments, which can hold tokens.

## Steps

1. **Find the machines.** Ask the user which machines to watch. Offer the `Host` entries in `~/.ssh/config` as a starting list. For each one, run:

   ```sh
   ssh -o BatchMode=yes -o ConnectTimeout=6 <destination> uname -sm
   ```

   A machine that fails here fails in ttop too. Tell the user which ones, and why (the last line of stderr).

2. **Build for each platform.** `uname -sm` gives the platform:

   | `uname -sm` | Rust target |
   |---|---|
   | `Linux x86_64` | `x86_64-unknown-linux-musl` |
   | `Linux aarch64` | `aarch64-unknown-linux-musl` |
   | `Darwin arm64` | `aarch64-apple-darwin` |

   Build the one for this machine with `cargo build --release`. Build a Linux musl target from macOS or another Linux machine with `cargo zigbuild --release --target <target>` (`cargo install cargo-zigbuild`, and Zig), after asking the user. Or build it on a machine of that platform with `cargo build --release --target <target>`.

3. **Install.** Name each machine as `NAME` or `NAME=SSH-DESTINATION`:

   ```sh
   sh scripts/setup.sh nas web=admin@web.lan
   sh scripts/setup.sh --binary target/x86_64-unknown-linux-musl/release/ttop web=admin@web.lan
   ```

   The script is safe to run again. It adds each machine to `~/.config/ttop/config.toml` once. When it creates that file, it sets `probe.remote_command` to `~/.local/bin/ttop`, because non-interactive ssh shells often leave `~/.local/bin` off PATH. If the binary must go elsewhere on the machines, pass `--remote-dir DIR` (relative to each home; default `.local/bin`) on the first run.

   If `target/release/ttop` is missing and no `--binary` is given, the script builds it. It runs `ttop doctor` at the end.

4. **Check.** Run `ttop doctor`. It exits with status 2 if any check fails. Add `--json` for one JSON object per line. Act on each hint:

   | doctor says | Do |
   |---|---|
   | `no file at …` (config) | Run `sh scripts/setup.sh`, or copy `config/ttop.example.toml` to that path |
   | `ssh to … failed` | The user fixes key login. Show them the stderr line |
   | `… is not found there` | Install there (step 3), or set `probe.remote_command` to the binary's path |
   | `the probe failed` | Run the `ssh … probe --once` command in the hint and read the error |
   | `ttop X there, ttop Y here` | Install the same release on both. Builds of one release agree |
   | `answered, but sent no snapshot` | Update ttop on that machine to the same release |
   | `N of them unreadable without a privileged probe` | Not an error. See below |
   | `N of them unreadable: their disk use, which only root can read` | Not an error: the privileged probe reads GPU use, not disk use |
   | `the privileged probe lacks CAP_SYS_PTRACE` | Run the `setcap` command in the hint |

5. **Hand over.** Tell the user to run `ttop`, and that `?` shows every key, Enter or a click opens a machine, `t` and `K` stop a process after asking (`y` sends), and `q` quits.

## Seeing other users' processes (optional, Linux)

Without privileges, ttop shows every process's CPU, memory and command line, but not other users' per-process disk and GPU use. A copy of ttop named `ttop-probe` with `CAP_SYS_PTRACE` can read their GPU use; their disk use stays hidden, because only root can read it. The probe cannot send signals any wider than before, and it clears its inheritable capabilities at start, so no program it runs gets the capability. Ask the user first: it gives that binary read access to every process on the machine.

On most distributions:

```sh
sudo install -o root -g "$(id -gn)" -m 0750 ~/.local/bin/ttop /usr/local/libexec/ttop-probe
sudo setcap cap_sys_ptrace+ep /usr/local/libexec/ttop-probe
```

On NixOS, in the system configuration:

```nix
security.wrappers.ttop-probe = {
  # The wrapper runs its source with the source's path as argv0, so the
  # source must itself be named ttop-probe.
  source = "${pkgs.runCommand "ttop-probe" {} "mkdir -p $out/bin; cp ${ttop}/bin/ttop $out/bin/ttop-probe"}/bin/ttop-probe";
  owner = "root";
  group = "ttop-probe";   # only the users who should read every process
  permissions = "u+rx,g+x";
  capabilities = "cap_sys_ptrace+ep";
};
users.groups.ttop-probe.members = [ "alice" ];
```

Then set its path in `~/.config/ttop/config.toml` on the machine running `ttop`:

```toml
[probe]
privileged_command = "/usr/local/libexec/ttop-probe"   # or /run/wrappers/bin/ttop-probe on NixOS
```

ttop uses it on every machine where it exists, and the plain probe elsewhere. The file must be named `ttop-probe`: that name makes the binary run as the probe. `ttop doctor` shows `privileged probe` on each machine that has it.
