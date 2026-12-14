//! A live connection to one machine's probe: over SSH, or in-process for the
//! machine `ttop` runs on. Both report through one event channel.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use ttop_core::protocol::{self, Control, ProbeMsg};

use crate::probe::{self, ProbeConfig, ProbeIo};

/// Which machine an event is about: its index in the caller's host list.
pub type HostId = usize;

#[derive(Debug)]
pub struct Event {
    pub host: HostId,
    /// Which connection attempt sent it, so a late event from a closed link is ignored.
    pub generation: u64,
    pub kind: EventKind,
}

#[derive(Debug)]
pub enum EventKind {
    Msg(ProbeMsg),
    Closed(Closed),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closed {
    /// ssh's exit code: 255 is ssh's own failure, 127 means `ttop` is not installed.
    pub exit: Option<i32>,
    /// The last line ssh or the probe wrote to stderr.
    pub stderr: String,
}

/// Where events go, tagged with the sender's host and attempt.
#[derive(Clone)]
pub struct EventSink {
    pub tx: Sender<Event>,
    pub host: HostId,
    pub generation: u64,
}

impl EventSink {
    fn send(&self, kind: EventKind) -> bool {
        self.tx
            .send(Event {
                host: self.host,
                generation: self.generation,
                kind,
            })
            .is_ok()
    }
}

pub enum Link {
    Remote(RemoteLink),
    Local(LocalLink),
}

impl Link {
    pub fn send(&mut self, control: &Control) -> bool {
        match self {
            Link::Remote(r) => r.send(control),
            Link::Local(l) => l.tx.send(control.clone()).is_ok(),
        }
    }
}

/// The arguments `ttop` passes `ttop probe`, so the probe needs no config file.
pub fn probe_args(cfg: &ProbeConfig) -> Vec<String> {
    vec![
        "probe".into(),
        format!("--summary-ms={}", cfg.summary_every.as_millis()),
        format!("--full-ms={}", cfg.full_every.as_millis()),
        format!("--top={}", cfg.top),
    ]
}

/// The ssh command line for one probe.
pub fn ssh_command(target: &ProbeTarget) -> Command {
    ssh_to(&target.ssh, &remote_line(target))
}

/// ssh to `dest`, running `line` in its shell. BatchMode never prompts; the
/// keepalives end a link to a machine that went to sleep within about 15 s.
pub fn ssh_to(dest: &str, line: &str) -> Command {
    let mut cmd = Command::new("ssh");
    cmd.args([
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=6",
        "-o",
        "ServerAliveInterval=5",
        "-o",
        "ServerAliveCountMax=3",
    ]);
    cmd.arg(dest).arg("--").arg(line);
    cmd
}

/// The command line the remote shell runs. With a privileged probe configured,
/// it runs that where the machine has it, and the plain probe elsewhere.
pub fn remote_line(target: &ProbeTarget) -> String {
    let args = probe_args(&target.cfg);
    let plain = format!("exec {} {}", target.command.program, args.join(" "));
    match &target.command.privileged {
        Some(p) => format!(
            "if [ -x {p} ]; then exec {p} {}; else {plain}; fi",
            args[1..].join(" ")
        ),
        None => plain,
    }
}

/// What runs on a remote machine.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteCommand {
    /// `ttop` on the remote PATH, or a path to it.
    pub program: String,
    /// A copy installed as `ttop-probe` with read-only access to other users'
    /// process counters (`CAP_SYS_PTRACE`), used where it exists.
    pub privileged: Option<String>,
}

/// One machine to reach over SSH, and how its probe should sample.
pub struct ProbeTarget {
    pub ssh: String,
    pub command: RemoteCommand,
    pub cfg: ProbeConfig,
}

pub struct RemoteLink {
    pid: u32,
    exited: Arc<AtomicBool>,
    stdin: Option<ChildStdin>,
}

impl RemoteLink {
    pub fn spawn(target: &ProbeTarget, sink: EventSink) -> std::io::Result<Self> {
        let mut child = ssh_command(target)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("ssh gave no stdout"))?;
        let stderr_tail = Arc::new(Mutex::new(String::new()));
        let stderr_done = child
            .stderr
            .take()
            .map(|e| keep_last_line(e, Arc::clone(&stderr_tail)));
        let exited = Arc::new(AtomicBool::new(false));
        let pid = child.id();
        let flag = Arc::clone(&exited);
        thread::spawn(move || {
            read_messages(stdout, &sink);
            let exit = child.wait().ok().and_then(|s| s.code());
            flag.store(true, Ordering::SeqCst);
            if let Some(done) = stderr_done {
                let _ = done.join();
            }
            let stderr = stderr_tail.lock().map(|s| s.clone()).unwrap_or_default();
            sink.send(EventKind::Closed(Closed { exit, stderr }));
        });
        Ok(RemoteLink { pid, exited, stdin })
    }

    fn send(&mut self, control: &Control) -> bool {
        let Some(stdin) = &mut self.stdin else {
            return false;
        };
        writeln!(stdin, "{}", protocol::encode(control))
            .and_then(|()| stdin.flush())
            .is_ok()
    }
}

impl Drop for RemoteLink {
    fn drop(&mut self) {
        // Closing stdin is the probe's EOF. Ending ssh as well makes sure a
        // hung link ends; the reader thread reaps it.
        self.stdin.take();
        if !self.exited.load(Ordering::SeqCst) {
            let _ = ttop_core::sys::kill(self.pid, libc::SIGTERM);
        }
    }
}

fn read_messages(stdout: impl Read, sink: &EventSink) {
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        // A line that is not a probe message (a login banner) is skipped.
        if let Ok(msg) = protocol::decode_probe(&line) {
            if !sink.send(EventKind::Msg(msg)) {
                break;
            }
        }
    }
}

fn keep_last_line(
    stderr: impl Read + Send + 'static,
    tail: Arc<Mutex<String>>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if !line.trim().is_empty() {
                if let Ok(mut t) = tail.lock() {
                    *t = line;
                }
            }
        }
    })
}

/// The local machine, sampled on a thread in this process.
pub struct LocalLink {
    tx: Sender<Control>,
}

impl LocalLink {
    pub fn spawn(cfg: ProbeConfig, sink: EventSink) -> Self {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut emit = |msg: ProbeMsg| sink.send(EventKind::Msg(msg));
            probe::run(
                cfg,
                ProbeIo {
                    controls: &rx,
                    emit: &mut emit,
                },
            );
        });
        LocalLink { tx }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privileged_probe_is_tried_first_when_configured() {
        let plain = RemoteCommand {
            program: "ttop".into(),
            privileged: None,
        };
        let t = ProbeTarget {
            ssh: "host-a".into(),
            command: plain.clone(),
            cfg: ProbeConfig::default(),
        };
        assert_eq!(
            remote_line(&t),
            "exec ttop probe --summary-ms=2500 --full-ms=1000 --top=5"
        );
        let command = RemoteCommand {
            privileged: Some("/opt/ttop-probe".into()),
            ..plain
        };
        let line = remote_line(&ProbeTarget { command, ..t });
        assert_eq!(line, "if [ -x /opt/ttop-probe ]; then exec /opt/ttop-probe --summary-ms=2500 --full-ms=1000 --top=5; else exec ttop probe --summary-ms=2500 --full-ms=1000 --top=5; fi");
    }
}
