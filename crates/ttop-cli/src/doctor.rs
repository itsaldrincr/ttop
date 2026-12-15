//! `ttop doctor`: checks the config and every machine, and says how to fix
//! what fails. Each machine is checked on its own thread.

use std::process::Output;
use std::thread;

use serde::Serialize;
use ttop_core::model::{GpuPower, Snapshot};
use ttop_core::protocol::{self, ProbeMsg};
use ttop_transport::link::{ssh_to, RemoteCommand};
use ttop_transport::probe;
use ttop_transport::seed::SeedHost;

use crate::fmt;

const PRIVILEGED_MARK: &str = "ttop-doctor:privileged";

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

#[derive(Serialize, Debug)]
pub struct Finding {
    pub subject: String,
    pub status: Status,
    pub detail: String,
    pub hint: Option<String>,
}

impl Finding {
    pub fn new(subject: &str, status: Status, detail: String) -> Self {
        Finding {
            subject: subject.to_string(),
            status,
            detail,
            hint: None,
        }
    }

    pub fn hint(mut self, hint: String) -> Self {
        self.hint = Some(hint);
        self
    }
}

/// What every machine check needs to know.
#[derive(Clone)]
pub struct Checkup {
    pub local_name: String,
    pub remote: RemoteCommand,
}

pub fn check_machines(hosts: Vec<SeedHost>, checkup: &Checkup) -> Vec<Finding> {
    let threads: Vec<_> = hosts
        .into_iter()
        .map(|host| {
            let checkup = checkup.clone();
            thread::spawn(move || check_machine(&host, &checkup))
        })
        .collect();
    threads
        .into_iter()
        .map(|t| t.join().expect("a machine check panicked"))
        .collect()
}

fn check_machine(host: &SeedHost, checkup: &Checkup) -> Finding {
    if host.answers_to(&checkup.local_name) {
        let ProbeMsg::Snapshot(snap) = probe::once(std::time::Duration::from_secs(1)) else {
            unreachable!("probe::once returns a snapshot");
        };
        let mut f = from_snapshot(&host.name, &snap, false);
        f.detail = format!("this machine, read in-process · {}", f.detail);
        return f;
    }
    let dest = host.ssh.clone().unwrap_or_else(|| host.name.clone());
    match ssh_to(&dest, &remote_check_line(&checkup.remote)).output() {
        Ok(out) => from_output(
            &host.name,
            &RemoteRun {
                dest,
                out,
                remote: checkup.remote.clone(),
            },
        ),
        Err(e) => Finding::new(
            &host.name,
            Status::Fail,
            format!("could not start ssh: {e}"),
        )
        .hint("install an OpenSSH client and put `ssh` on PATH".into()),
    }
}

/// Reports whether the privileged probe exists, then the version, then one snapshot.
pub fn remote_check_line(remote: &RemoteCommand) -> String {
    let p = &remote.program;
    let privileged = remote
        .privileged
        .as_ref()
        .map(|x| format!("if [ -x {x} ]; then echo {PRIVILEGED_MARK}; fi; "))
        .unwrap_or_default();
    format!("{privileged}{p} --version && {p} probe --once")
}

pub struct RemoteRun {
    pub dest: String,
    pub out: Output,
    pub remote: RemoteCommand,
}

pub fn from_output(name: &str, run: &RemoteRun) -> Finding {
    let stderr = String::from_utf8_lossy(&run.out.stderr);
    let last_err = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    match run.out.status.code() {
        Some(0) => from_stdout(name, run),
        Some(255) => Finding::new(name, Status::Fail, format!("ssh to {} failed: {last_err}", run.dest))
            .hint(format!("make `ssh {} true` work with no prompt (a key in its authorized_keys, a Host entry in ~/.ssh/config)", run.dest)),
        Some(127) => Finding::new(name, Status::Fail, format!("`{}` is not found there", run.remote.program))
            .hint(format!("install ttop on {name} (scripts/setup.sh {name}), or set probe.remote_command to its full path")),
        code => Finding::new(name, Status::Fail, format!("the probe failed (exit {code:?}): {last_err}"))
            .hint(format!("run `ssh {} {} probe --once` to see the whole error", run.dest, run.remote.program)),
    }
}

fn from_stdout(name: &str, run: &RemoteRun) -> Finding {
    let stdout = String::from_utf8_lossy(&run.out.stdout);
    let privileged = stdout.lines().any(|l| l == PRIVILEGED_MARK);
    let version = stdout
        .lines()
        .find(|l| l.starts_with("ttop "))
        .unwrap_or("ttop ?");
    let snap = stdout
        .lines()
        .find_map(|l| match protocol::decode_probe(l) {
            Ok(ProbeMsg::Snapshot(s)) => Some(s),
            _ => None,
        });
    let Some(snap) = snap else {
        return Finding::new(
            name,
            Status::Fail,
            format!("{version} answered, but sent no snapshot"),
        )
        .hint("update ttop there to the same version as this machine".into());
    };
    let ours = crate::version_line();
    if release(version) != release(&ours) {
        return Finding::new(name, Status::Warn, format!("{version} there, {ours} here")).hint(
            format!(
                "install the same version on {name}; a different protocol shows as incompatible"
            ),
        );
    }
    let mut f = from_snapshot(name, &snap, privileged);
    if privileged {
        f.detail.push_str(" · privileged probe");
    }
    f
}

/// `ttop 0.1.0` from a `--version` line: builds of one release share a protocol.
fn release(line: &str) -> String {
    line.split_whitespace()
        .take(2)
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn from_snapshot(name: &str, snap: &Snapshot, privileged: bool) -> Finding {
    let detail = format!(
        "{} cpus, {} memory, {}, {} processes",
        snap.cpu.count,
        fmt::bytes(snap.mem.total),
        gpu_summary(snap),
        snap.proc_count
    );
    if snap.unreadable == 0 {
        return Finding::new(name, Status::Ok, detail);
    }
    let unreadable = format!("{detail}; {} of them unreadable", snap.unreadable);
    if !privileged {
        // Optional: the privileged probe unlocks other users' GPU use only.
        let note = format!(
            "{unreadable} without a privileged probe (it reads their GPU use; their disk use needs root)"
        );
        return Finding::new(name, Status::Ok, note);
    }
    if snap.gpu_unreadable == 0 {
        let note = format!("{unreadable}: their disk use, which only root can read");
        return Finding::new(name, Status::Ok, note);
    }
    Finding::new(name, Status::Warn, unreadable).hint(
        "the privileged probe lacks CAP_SYS_PTRACE: `sudo setcap cap_sys_ptrace+ep <its path>`"
            .into(),
    )
}

fn gpu_summary(snap: &Snapshot) -> String {
    if snap.gpus.is_empty() {
        return "no GPU".into();
    }
    let names: Vec<String> = snap
        .gpus
        .iter()
        .map(|g| match g.power_state {
            GpuPower::Suspended => format!("{} (asleep, not read)", g.name),
            GpuPower::Active => g.name.clone(),
        })
        .collect();
    names.join(", ")
}

pub fn print_human(findings: &[Finding]) {
    let width = findings.iter().map(|f| f.subject.len()).max().unwrap_or(0);
    for f in findings {
        let status = match f.status {
            Status::Ok => "ok  ",
            Status::Warn => "warn",
            Status::Fail => "FAIL",
        };
        println!("{status}  {:width$}  {}", f.subject, f.detail);
        if let Some(h) = &f.hint {
            println!("      {:width$}  → {h}", "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    fn hidden(unreadable: u32, gpu_unreadable: u32) -> Snapshot {
        Snapshot {
            unreadable,
            gpu_unreadable,
            ..Snapshot::default()
        }
    }

    #[test]
    fn unreadable_hints_say_what_the_capability_unlocks() {
        let plain = from_snapshot("nas", &hidden(5, 2), false);
        assert_eq!(plain.status, Status::Ok);
        assert!(plain
            .detail
            .contains("it reads their GPU use; their disk use needs root"));
        let disk_only = from_snapshot("nas", &hidden(5, 0), true);
        assert_eq!(disk_only.status, Status::Ok);
        assert!(disk_only
            .detail
            .contains("their disk use, which only root can read"));
        let no_cap = from_snapshot("nas", &hidden(5, 2), true);
        assert_eq!(no_cap.status, Status::Warn);
        assert!(no_cap.hint.is_some_and(|h| h.contains("CAP_SYS_PTRACE")));
    }

    fn run(code: i32, stdout: &str, stderr: &str) -> RemoteRun {
        RemoteRun {
            dest: "admin@nas".into(),
            out: Output {
                status: ExitStatus::from_raw(code << 8),
                stdout: stdout.as_bytes().to_vec(),
                stderr: stderr.as_bytes().to_vec(),
            },
            remote: RemoteCommand {
                program: "ttop".into(),
                privileged: None,
            },
        }
    }

    #[test]
    fn check_line_asks_for_the_privileged_probe_only_when_configured() {
        let mut remote = RemoteCommand {
            program: "ttop".into(),
            privileged: None,
        };
        assert_eq!(
            remote_check_line(&remote),
            "ttop --version && ttop probe --once"
        );
        remote.privileged = Some("/opt/ttop-probe".into());
        assert!(remote_check_line(&remote)
            .starts_with("if [ -x /opt/ttop-probe ]; then echo ttop-doctor:privileged; fi; "));
    }

    #[test]
    fn exit_codes_name_the_fix() {
        let ssh = from_output(
            "nas",
            &run(255, "", "admin@nas: Permission denied (publickey).\n"),
        );
        assert_eq!(ssh.status, Status::Fail);
        assert!(ssh.detail.ends_with("Permission denied (publickey)."));
        assert!(ssh.hint.unwrap().contains("ssh admin@nas true"));
        let missing = from_output("nas", &run(127, "", "sh: ttop: not found"));
        assert!(missing.hint.unwrap().contains("scripts/setup.sh nas"));
    }

    #[test]
    fn another_version_is_a_warning() {
        let f = from_output("nas", &run(0, "ttop 0.0.1\n", ""));
        assert_eq!(f.status, Status::Fail, "no snapshot is a failure");
        let snap = protocol::encode(&probe::once(std::time::Duration::from_millis(10)));
        let f = from_output("nas", &run(0, &format!("ttop 0.0.1\n{snap}\n"), ""));
        assert_eq!(f.status, Status::Warn);
        let ours = format!("ttop {}\n{snap}\n", env!("CARGO_PKG_VERSION"));
        assert_ne!(from_output("nas", &run(0, &ours, "")).status, Status::Fail);
    }
}
