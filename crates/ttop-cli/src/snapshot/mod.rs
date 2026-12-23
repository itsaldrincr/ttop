//! `ttop snapshot`: one reading of every machine, as JSON lines, then exit.
//! For programs and agents: the monitor's machines and probes, no screen.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use serde::Serialize;
use ttop_core::model::{CpuTemp, Snapshot, Tier};
use ttop_core::protocol::ProbeMsg;
use ttop_transport::fleet::{Fleet, FleetOptions, LinkState, Update};
use ttop_transport::link::{Event, HostId};
use ttop_transport::probe::ProbeConfig;
use ttop_transport::seed::SeedHost;

use crate::config::Config;

#[cfg(test)]
mod tests;

/// How long each machine has to send a complete snapshot. Machines are read
/// in parallel, so this bounds the whole run.
const DEADLINE: Duration = Duration::from_secs(8);

/// The CPU window: a probe's first snapshot reads every rate as zero, so the
/// next one at the asked-for tier is the first complete one. A probe starts
/// at the summary tier, so with `--full` that one comes 0.5 s after the
/// first (the probe's least gap after a tier switch), else this long after.
const WINDOW: Duration = Duration::from_millis(1000);

/// What `ttop snapshot` was asked to read.
#[derive(Debug, Default, PartialEq)]
pub struct Options {
    pub machines: Option<Vec<String>>,
    pub full: bool,
    pub config: Option<PathBuf>,
}

/// One machine's line.
#[derive(Serialize, Debug, PartialEq)]
pub struct Line {
    pub machine: String,
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<Box<Snapshot>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Live,
    Asleep,
    Maint,
    NoTtop,
    Unreachable,
}

pub fn run(args: &[String]) -> ExitCode {
    let opts = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("ttop snapshot: {e}\nusage: ttop snapshot [--machines a,b] [--full] [--config PATH]");
            return ExitCode::from(2);
        }
    };
    let cfg = match Config::load(opts.config.clone()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!(
                "ttop snapshot: {e}; fix the TOML (every key is in config/ttop.example.toml)"
            );
            return ExitCode::from(2);
        }
    };
    let hosts = chosen(crate::machines(&cfg), (&cfg, &opts));
    if hosts.is_empty() {
        eprintln!("ttop snapshot: no machine matches --machines; `ttop doctor` lists them");
        return ExitCode::from(2);
    }
    let lines = read_fleet(hosts, (&cfg, opts.full));
    print_lines(&lines)
}

fn print_lines(lines: &[Line]) -> ExitCode {
    for line in lines {
        match serde_json::to_string(line) {
            Ok(text) => println!("{text}"),
            Err(e) => eprintln!("ttop snapshot: {}: {e}", line.machine),
        }
    }
    exit_code(lines)
}

/// 1 when any machine was unreachable, else 0: asleep, in maintenance and
/// without ttop are answers, not failures.
pub fn exit_code(lines: &[Line]) -> ExitCode {
    if lines.iter().any(|l| l.state == State::Unreachable) {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// The monitor's machines, kept by the config's filters and `--machines`.
/// With none configured, this machine alone.
pub fn chosen(all: Vec<SeedHost>, (cfg, opts): (&Config, &Options)) -> Vec<SeedHost> {
    let all = if all.is_empty() {
        vec![this_machine()]
    } else {
        all
    };
    all.into_iter()
        .filter(|h| cfg.keeps(&h.name, h.alias.as_deref()))
        .filter(|h| {
            opts.machines
                .as_ref()
                .is_none_or(|names| names.iter().any(|n| h.answers_to(n)))
        })
        .collect()
}

fn this_machine() -> SeedHost {
    SeedHost {
        name: ttop_core::sys::short_hostname(),
        ..SeedHost::default()
    }
}

/// Starts every probe at once, waits for each machine's first complete
/// snapshot or its end, and closes every link.
fn read_fleet(hosts: Vec<SeedHost>, (cfg, full): (&Config, bool)) -> Vec<Line> {
    let probe = ProbeConfig {
        summary_every: WINDOW,
        full_every: WINDOW,
        top: cfg.sampling.summary_top_processes,
        tier: Tier::Summary,
    };
    let opts = FleetOptions {
        remote_command: cfg.remote_command(),
        local_name: ttop_core::sys::short_hostname(),
        probe,
    };
    let (mut fleet, events) = Fleet::start(hosts, opts);
    let tier = if full {
        fleet.focus_all();
        Tier::Full
    } else {
        Tier::Summary
    };
    let mut snaps = gather(&mut fleet, (&events, tier));
    let mut lines: Vec<Line> = fleet
        .hosts()
        .enumerate()
        .map(|(id, (seed, link))| {
            let close = fleet.last_close(id).map(|c| c.stderr.as_str());
            line_for(
                seed,
                Outcome {
                    link,
                    snapshot: snaps.remove(&id),
                    close,
                },
            )
        })
        .collect();
    let guests: Vec<Option<String>> = fleet.hosts().map(|(h, _)| h.guest_of.clone()).collect();
    fill_guests(&mut lines, &guests);
    // Dropping the fleet closes every probe's stdin and ends its ssh.
    drop(fleet);
    lines
}

/// Gives each virtual machine without a sensor the reading of the machine it runs on.
pub fn fill_guests(lines: &mut [Line], guests: &[Option<String>]) {
    let temps: HashMap<String, CpuTemp> = lines
        .iter()
        .filter_map(|l| Some((l.machine.clone(), l.snapshot.as_ref()?.cpu.temp.clone())))
        .collect();
    for (line, host) in lines.iter_mut().zip(guests) {
        let (Some(s), Some(host)) = (&mut line.snapshot, host) else {
            continue;
        };
        if let Some(temp) = temps.get(host) {
            s.cpu.temp = s.cpu.temp.or_hosts((host, temp));
        }
    }
}

/// Each machine's first complete snapshot at `tier`, until every machine has
/// one or ended, or the deadline passes. No link is retried.
fn gather(
    fleet: &mut Fleet,
    (events, tier): (&Receiver<Event>, Tier),
) -> HashMap<HostId, Box<Snapshot>> {
    let deadline = Instant::now() + DEADLINE;
    let mut seen: HashMap<HostId, u32> = HashMap::new();
    let mut snaps = HashMap::new();
    while !settled(fleet, &snaps) {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let Ok(ev) = events.recv_timeout(left.min(Duration::from_millis(200))) else {
            continue;
        };
        if let Some(Update::Msg(id, ProbeMsg::Snapshot(s))) = fleet.handle(ev) {
            let n = seen.entry(id).or_default();
            *n += 1;
            let ready = s.cpu.temp != CpuTemp::Starting;
            if ready && complete(*n, (s.tier, tier)) {
                snaps.entry(id).or_insert(s);
            }
        }
    }
    snaps
}

/// True for the `nth` snapshot of a link when its rates cover a window (not
/// the first) and it is at the tier asked for.
pub fn complete(nth: u32, (got, want): (Tier, Tier)) -> bool {
    nth >= 2 && got == want
}

/// True when every machine has a snapshot or its link has ended.
fn settled(fleet: &Fleet, snaps: &HashMap<HostId, Box<Snapshot>>) -> bool {
    fleet
        .hosts()
        .enumerate()
        .all(|(id, (_, link))| snaps.contains_key(&id) || !still_trying(link))
}

fn still_trying(link: &LinkState) -> bool {
    matches!(link, LinkState::Connecting | LinkState::Live)
}

/// What happened to one machine's link.
pub struct Outcome<'a> {
    pub link: &'a LinkState,
    pub snapshot: Option<Box<Snapshot>>,
    /// The ssh's stderr when the link closed.
    pub close: Option<&'a str>,
}

/// The line for one machine: its snapshot, or why there is none.
pub fn line_for(seed: &SeedHost, out: Outcome) -> Line {
    let (state, error) = match out.snapshot {
        Some(_) => (State::Live, None),
        None => why_not(out.link, (seed, out.close)),
    };
    Line {
        machine: seed.name.clone(),
        state,
        snapshot: out.snapshot,
        error,
    }
}

/// The state and message for a machine that sent no complete snapshot.
fn why_not(link: &LinkState, (seed, close): (&SeedHost, Option<&str>)) -> (State, Option<String>) {
    let said = close
        .and_then(|e| e.lines().rev().find(|l| !l.trim().is_empty()))
        .map(str::to_string);
    let (state, message) = match link {
        LinkState::Asleep => (
            State::Asleep,
            "did not answer and can be woken; not woken".into(),
        ),
        LinkState::Maintenance => (
            State::Maint,
            format!(
                "in maintenance ({}); not retried",
                seed.maint.as_deref().unwrap_or("maint")
            ),
        ),
        LinkState::NotInstalled => (State::NoTtop, "ttop is not installed there".into()),
        LinkState::Incompatible { probe } => (
            State::NoTtop,
            format!("ttop there speaks protocol v{probe}; install this release there"),
        ),
        LinkState::Unreachable => (State::Unreachable, "no ssh destination".into()),
        LinkState::Retrying { .. } => (
            State::Unreachable,
            said.unwrap_or_else(|| "the link closed before a snapshot".into()),
        ),
        LinkState::Connecting | LinkState::Live => (
            State::Unreachable,
            format!("no complete snapshot within {} s", DEADLINE.as_secs()),
        ),
    };
    (state, Some(message))
}

pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--full" => o.full = true,
            "--machines" => o.machines = Some(names(it.next(), a)?),
            "--config" => o.config = Some(PathBuf::from(value(it.next(), a)?)),
            s => o.take(s)?,
        }
    }
    Ok(o)
}

impl Options {
    /// `--machines=a,b` and `--config=PATH`.
    fn take(&mut self, arg: &str) -> Result<(), String> {
        if let Some(v) = arg.strip_prefix("--machines=") {
            self.machines = Some(split_names(v)?);
        } else if let Some(v) = arg.strip_prefix("--config=") {
            self.config = Some(PathBuf::from(v));
        } else {
            return Err(format!("no option {arg}"));
        }
        Ok(())
    }
}

fn value(next: Option<&String>, flag: &str) -> Result<String, String> {
    next.cloned().ok_or_else(|| format!("{flag} needs a value"))
}

fn names(next: Option<&String>, flag: &str) -> Result<Vec<String>, String> {
    split_names(&value(next, flag)?)
}

fn split_names(list: &str) -> Result<Vec<String>, String> {
    let names: Vec<String> = list
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(String::from)
        .collect();
    if names.is_empty() {
        return Err("--machines needs at least one name".into());
    }
    Ok(names)
}
