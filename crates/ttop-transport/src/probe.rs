//! The probe loop: sample at the current tier, emit, obey control messages.
//!
//! One loop serves both paths: `ttop probe` over SSH stdio (`run_stdio`) and
//! the local machine in-process (`crate::link::LocalLink`).

use std::io::{BufRead, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use ttop_core::collect::{self, SampleRequest, Sampler};
use ttop_core::model::Tier;
use ttop_core::protocol::{self, Control, Hello, ProbeMsg, SignalDone, PROTOCOL_VERSION};

use crate::signal;

/// The least time between two samples. CPU counters move in 10 ms ticks, so a
/// sample taken just after another (on a tier switch) read every core as 0%.
const MIN_GAP: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeConfig {
    pub summary_every: Duration,
    pub full_every: Duration,
    pub top: usize,
    pub tier: Tier,
}

impl Default for ProbeConfig {
    fn default() -> Self {
        ProbeConfig {
            summary_every: Duration::from_millis(2500),
            full_every: Duration::from_millis(1000),
            top: 5,
            tier: Tier::Summary,
        }
    }
}

impl ProbeConfig {
    fn interval(&self, tier: Tier) -> Duration {
        match tier {
            Tier::Summary => self.summary_every,
            Tier::Full => self.full_every,
        }
    }
}

pub fn hello(host: &str) -> Hello {
    Hello {
        protocol: PROTOCOL_VERSION,
        version: env!("CARGO_PKG_VERSION").to_string(),
        host: host.to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    }
}

/// Where a probe takes controls from and sends messages to.
pub struct ProbeIo<'a> {
    pub controls: &'a Receiver<Control>,
    /// Returns false when the reader went away.
    pub emit: &'a mut dyn FnMut(ProbeMsg) -> bool,
}

/// Runs until the controls disconnect (EOF) or the reader goes away.
pub fn run(cfg: ProbeConfig, io: ProbeIo) {
    let ProbeIo { controls, emit } = io;
    let mut sampler = Sampler::new(collect::local());
    if !emit(ProbeMsg::Hello(hello(sampler.host()))) {
        return;
    }
    let mut tier = cfg.tier;
    let mut next = Instant::now();
    let mut last = next;
    loop {
        if Instant::now() >= next {
            let snap = sampler.sample(SampleRequest { tier, top: cfg.top });
            if !emit(ProbeMsg::Snapshot(Box::new(snap))) {
                return;
            }
            last = Instant::now();
            next = last + cfg.interval(tier);
        }
        match controls.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(Control::SetTier { tier: t }) if t != tier => {
                tier = t;
                next = last + MIN_GAP;
            }
            Ok(Control::SetTier { .. }) | Err(RecvTimeoutError::Timeout) => {}
            Ok(Control::Signal(req)) => {
                let outcome = signal::deliver(&req);
                let done = SignalDone {
                    id: req.id,
                    pid: req.pid,
                    signal: req.signal,
                    outcome,
                };
                if !emit(ProbeMsg::SignalDone(done)) {
                    return;
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// `ttop probe`: controls on stdin, snapshots on stdout, until stdin closes.
pub fn run_stdio(cfg: ProbeConfig) {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            // An unknown control line is skipped: a newer ttop may send more.
            if let Ok(c) = protocol::decode_control(&line) {
                if tx.send(c).is_err() {
                    break;
                }
            }
        }
    });
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut emit = |msg: ProbeMsg| {
        writeln!(out, "{}", protocol::encode(&msg))
            .and_then(|()| out.flush())
            .is_ok()
    };
    run(
        cfg,
        ProbeIo {
            controls: &rx,
            emit: &mut emit,
        },
    );
}

/// `ttop probe --once`: one full-tier snapshot, after a baseline so rates are real.
pub fn once(baseline: Duration) -> ProbeMsg {
    let mut sampler = Sampler::new(collect::local());
    let req = SampleRequest {
        tier: Tier::Full,
        top: usize::MAX,
    };
    sampler.sample(req);
    thread::sleep(baseline);
    ProbeMsg::Snapshot(Box::new(sampler.sample(req)))
}
