//! `ttop measure`: connects to every machine for a while and reports, per
//! machine, what the probe costs it and how fresh the data is.

use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use serde::Serialize;
use ttop_core::collect::epoch_ms;
use ttop_core::protocol::ProbeMsg;
use ttop_transport::fleet::{Fleet, Update};
use ttop_transport::link::Event;

#[derive(Serialize, Default, Debug, Clone)]
pub struct HostReport {
    pub host: String,
    pub link: String,
    /// From starting ssh to the probe's hello.
    pub hello_ms: Option<u64>,
    /// From starting ssh to the first snapshot.
    pub first_snapshot_ms: Option<u64>,
    pub snapshots: u32,
    /// Mean time between snapshots as received.
    pub interval_ms: Option<f64>,
    /// Mean probe CPU, percent of one core, after the first `WARM_UP` snapshots.
    pub probe_cpu_pct: Option<f64>,
    pub probe_cpu_pct_max: Option<f64>,
    /// Mean CPU time one sample takes, in milliseconds.
    pub sample_cpu_ms: Option<f64>,
    pub probe_rss_bytes: Option<u64>,
    /// Receive time minus the probe's timestamp: transport delay plus clock offset.
    pub delivery_ms: Option<f64>,
    pub processes: Option<u32>,
    pub unreadable: Option<u32>,
    pub error: Option<String>,
}

const WARM_UP: usize = 3;

#[derive(Default)]
struct Tally {
    hello: Option<Duration>,
    first: Option<Duration>,
    arrivals: Vec<Instant>,
    cpu: Vec<f64>,
    sample_ms: Vec<f64>,
    delivery: Vec<f64>,
    rss: u64,
    procs: u32,
    unreadable: u32,
}

fn mean(v: &[f64]) -> Option<f64> {
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

pub struct Measurement {
    pub fleet: Fleet,
    pub events: Receiver<Event>,
    pub span: Duration,
}

/// Runs the fleet for `span`, then reports each machine.
pub fn run(m: Measurement) -> Vec<HostReport> {
    let Measurement {
        mut fleet,
        events,
        span,
    } = m;
    let started = Instant::now();
    let mut tallies: HashMap<usize, Tally> = HashMap::new();
    while started.elapsed() < span {
        fleet.tick(Instant::now());
        let Ok(ev) = events.recv_timeout(Duration::from_millis(200)) else {
            continue;
        };
        let Some(Update::Msg(id, msg)) = fleet.handle(ev) else {
            continue;
        };
        let t = tallies.entry(id).or_default();
        match msg {
            ProbeMsg::Hello(_) => t.hello = Some(started.elapsed()),
            ProbeMsg::Snapshot(s) => {
                t.first.get_or_insert(started.elapsed());
                // The first snapshots carry cold caches and a short gap after
                // a tier switch; steady state starts at the fourth.
                if t.arrivals.len() >= WARM_UP {
                    t.cpu.push(s.cost.cpu_pct as f64);
                    t.sample_ms.push(s.cost.sample_cpu_us as f64 / 1000.0);
                }
                t.arrivals.push(Instant::now());
                t.delivery.push(epoch_ms() as f64 - s.at_ms as f64);
                (t.rss, t.procs, t.unreadable) = (s.cost.rss, s.proc_count, s.unreadable);
            }
            ProbeMsg::SignalDone(_) => {}
        }
    }
    fleet
        .hosts()
        .enumerate()
        .map(|(id, (seed, state))| {
            let base = HostReport {
                host: seed.name.clone(),
                link: state.label(),
                error: fleet
                    .last_close(id)
                    .map(|c| c.stderr.clone())
                    .filter(|e| !e.is_empty()),
                ..HostReport::default()
            };
            tallies.remove(&id).map_or(base.clone(), |t| t.report(base))
        })
        .collect()
}

impl Tally {
    /// `base` (name, link, error) filled in with what this machine sent.
    fn report(self, base: HostReport) -> HostReport {
        let t = self;
        let gaps: Vec<f64> = t
            .arrivals
            .windows(2)
            .map(|w| w[1].duration_since(w[0]).as_secs_f64() * 1000.0)
            .collect();
        HostReport {
            hello_ms: t.hello.map(|d| d.as_millis() as u64),
            first_snapshot_ms: t.first.map(|d| d.as_millis() as u64),
            snapshots: t.arrivals.len() as u32,
            interval_ms: mean(&gaps),
            probe_cpu_pct: mean(&t.cpu),
            probe_cpu_pct_max: t.cpu.iter().copied().reduce(f64::max),
            sample_cpu_ms: mean(&t.sample_ms),
            probe_rss_bytes: Some(t.rss),
            delivery_ms: mean(&t.delivery),
            processes: Some(t.procs),
            unreadable: Some(t.unreadable),
            ..base
        }
    }
}

pub fn print_table(reports: &[HostReport]) {
    println!(
        "{:<13} {:<16} {:>7} {:>7} {:>5} {:>8} {:>7} {:>7} {:>8} {:>7} {:>6}",
        "machine",
        "link",
        "hello",
        "first",
        "snaps",
        "interval",
        "cpu%",
        "cpu%max",
        "ms/smpl",
        "rss",
        "procs"
    );
    let ms = |v: Option<u64>| v.map_or("-".into(), |v| format!("{v}ms"));
    let f = |v: Option<f64>, p: usize| v.map_or("-".into(), |v| format!("{v:.p$}"));
    for r in reports {
        println!(
            "{:<13} {:<16} {:>7} {:>7} {:>5} {:>8} {:>7} {:>7} {:>8} {:>7} {:>6}{}",
            r.host,
            r.link,
            ms(r.hello_ms),
            ms(r.first_snapshot_ms),
            r.snapshots,
            f(r.interval_ms, 0),
            f(r.probe_cpu_pct, 2),
            f(r.probe_cpu_pct_max, 2),
            f(r.sample_cpu_ms, 2),
            r.probe_rss_bytes.map_or("-".into(), crate::fmt::bytes),
            r.processes.map_or("-".into(), |p| p.to_string()),
            r.error.as_ref().map_or(String::new(), |e| format!("  {e}"))
        );
    }
}
