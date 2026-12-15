//! Entry point for `ttop` (multi-machine TUI), `ttop probe` (headless stdio
//! collector), `ttop measure` (probe cost and freshness per machine),
//! `ttop ps` (the process listing with arguments masked) and `ttop snapshot`
//! (one reading of every machine as JSON lines).

mod app;
mod busiest;
mod config;
mod demo;
mod doctor;
mod feed;
mod fmt;
mod measure;
mod ps;
mod session;
mod snapshot;
mod ui;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use ttop_core::model::Tier;
use ttop_core::protocol;
use ttop_transport::fleet::{Fleet, FleetOptions};
use ttop_transport::link::Event;
use ttop_transport::probe::{self, ProbeConfig};
use ttop_transport::seed::SeedHost;

use config::Config;
use doctor::{Finding, Status};

const USAGE: &str = "\
usage: ttop [--config PATH]           the fleet monitor
       ttop --demo                    the monitor on made-up machines: no ssh, nothing real
       ttop doctor [--json] [--config PATH]
                                      check the config and every machine
       ttop measure [--seconds N] [--full] [--json] [--config PATH]
                                      probe cost and freshness per machine
       ttop probe [--summary-ms N] [--full-ms N] [--top N] [--once]
                                      the collector ttop runs over ssh
       ttop ps [PATTERN] [--json] [--box BOX] [--kill [--signal NAME]]
                                      processes with arguments masked; --kill
                                      signals your own matches, no prompt
       ttop snapshot [--machines a,b] [--full] [--config PATH]
                                      one reading of every machine as JSON lines
       ttop --version";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Installed as `ttop-probe` (the capability wrapper), it is only ever the probe.
    if std::env::args()
        .next()
        .is_some_and(|a0| a0.ends_with("ttop-probe"))
    {
        return exit_with(run_probe(&args));
    }
    if args.first().is_some_and(|a| a == "ps") {
        return ps::run(&args[1..]);
    }
    if args.first().is_some_and(|a| a == "snapshot") {
        return snapshot::run(&args[1..]);
    }
    exit_with(match args.first().map(String::as_str) {
        Some("probe") => run_probe(&args[1..]),
        Some("measure") => run_measure(&args[1..]),
        Some("doctor") => run_doctor(&args[1..]),
        Some("--version" | "-V") => {
            println!("{}", version_line());
            Ok(())
        }
        Some("--help" | "-h") => {
            println!("{USAGE}");
            Ok(())
        }
        _ => session::run(&args),
    })
}

/// `ttop 0.1.0 (d0910e5)`, or without the commit when the build had none.
pub fn version_line() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match env!("TTOP_GIT_SHA") {
        "" => format!("ttop {version}"),
        sha => format!("ttop {version} ({})", sha.get(..7).unwrap_or(sha)),
    }
}

fn exit_with(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ttop: {e}");
            ExitCode::from(2)
        }
    }
}

/// `--name VALUE` or `--name=VALUE`.
fn flag(args: &[String], name: &str) -> Option<String> {
    let eq = format!("{name}=");
    args.iter().enumerate().find_map(|(i, a)| {
        a.strip_prefix(&eq)
            .map(str::to_string)
            .or_else(|| (a == name).then(|| args.get(i + 1).cloned()).flatten())
    })
}

fn num<T: std::str::FromStr>(args: &[String], name: &str) -> Result<Option<T>, String> {
    flag(args, name)
        .map(|v| {
            v.parse()
                .map_err(|_| format!("{name} needs a number, got {v:?}"))
        })
        .transpose()
}

fn run_probe(args: &[String]) -> Result<(), String> {
    // Before any thread or child exists, so neither gets the probe's capability.
    #[cfg(target_os = "linux")]
    ttop_core::sys::keep_capabilities_to_self()
        .map_err(|e| format!("cannot clear the inheritable capabilities: {e}"))?;
    if args.iter().any(|a| a == "--once") {
        println!("{}", protocol::encode(&probe::once(Duration::from_secs(1))));
        return Ok(());
    }
    let d = ProbeConfig::default();
    let cfg = ProbeConfig {
        summary_every: num(args, "--summary-ms")?.map_or(d.summary_every, Duration::from_millis),
        full_every: num(args, "--full-ms")?.map_or(d.full_every, Duration::from_millis),
        top: num(args, "--top")?.unwrap_or(d.top),
        tier: Tier::Summary,
    };
    probe::run_stdio(cfg);
    Ok(())
}

fn start_fleet(cfg: &Config) -> Result<(Fleet, Receiver<Event>), String> {
    let hosts: Vec<_> = machines(cfg)
        .into_iter()
        .filter(|h| cfg.keeps(&h.name, h.alias.as_deref()))
        .collect();
    if hosts.is_empty() {
        return Err(format!(
            "no machines to watch: add a [[machine]] table for each to {}, then run `ttop doctor`",
            config::Config::default_path()
                .map_or("the config file".into(), |p| p.display().to_string())
        ));
    }
    let opts = FleetOptions {
        remote_command: cfg.remote_command(),
        local_name: ttop_core::sys::short_hostname(),
        probe: cfg.probe(),
    };
    Ok(Fleet::start(hosts, opts))
}

fn machines(cfg: &Config) -> Vec<SeedHost> {
    cfg.seed_hosts()
}

fn run_doctor(args: &[String]) -> Result<(), String> {
    let path = flag(args, "--config")
        .map(PathBuf::from)
        .or_else(Config::default_path);
    let (cfg, config_check) = doctor_config(path);
    let hosts: Vec<_> = machines(&cfg)
        .into_iter()
        .filter(|h| cfg.keeps(&h.name, h.alias.as_deref()))
        .collect();
    let mut findings = vec![config_check];
    if hosts.is_empty() {
        findings.push(
            Finding::new("machines", Status::Fail, "none to check".into())
                .hint("add a [[machine]] table for each machine (config/ttop.example.toml)".into()),
        );
    }
    let checkup = doctor::Checkup {
        local_name: ttop_core::sys::short_hostname(),
        remote: cfg.remote_command(),
    };
    findings.extend(doctor::check_machines(hosts, &checkup));
    if args.iter().any(|a| a == "--json") {
        for f in &findings {
            println!("{}", serde_json::to_string(f).map_err(|e| e.to_string())?);
        }
    } else {
        doctor::print_human(&findings);
    }
    let failed = findings.iter().filter(|f| f.status == Status::Fail).count();
    match failed {
        0 => Ok(()),
        n => Err(format!("{n} of {} checks failed", findings.len())),
    }
}

/// The config, and what doctor says about it. A broken file checks as empty.
fn doctor_config(path: Option<PathBuf>) -> (Config, Finding) {
    let Some(path) = path else {
        let f = Finding::new(
            "config",
            Status::Fail,
            "neither HOME nor XDG_CONFIG_HOME is set".into(),
        );
        return (
            Config::default(),
            f.hint("set HOME, or pass --config PATH".into()),
        );
    };
    let shown = path.display().to_string();
    if !path.exists() {
        let f = Finding::new("config", Status::Warn, format!("no file at {shown}"));
        let hint = format!("copy config/ttop.example.toml to {shown} and add your machines");
        return (Config::default(), f.hint(hint));
    }
    match Config::load(Some(path)) {
        Ok(cfg) => {
            let detail = format!("{shown}: {} machines", cfg.machine.len());
            (cfg, Finding::new("config", Status::Ok, detail))
        }
        Err(e) => {
            let f = Finding::new("config", Status::Fail, e);
            (
                Config::default(),
                f.hint("fix the TOML; every key is in config/ttop.example.toml".into()),
            )
        }
    }
}

fn run_measure(args: &[String]) -> Result<(), String> {
    let cfg = Config::load(flag(args, "--config").map(PathBuf::from))?;
    let (mut fleet, events) = start_fleet(&cfg)?;
    if args.iter().any(|a| a == "--full") {
        fleet.focus_all();
    }
    let span = Duration::from_secs(num(args, "--seconds")?.unwrap_or(20u64));
    let reports = measure::run(measure::Measurement {
        fleet,
        events,
        span,
    });
    if args.iter().any(|a| a == "--json") {
        for r in &reports {
            println!("{}", serde_json::to_string(r).map_err(|e| e.to_string())?);
        }
    } else {
        measure::print_table(&reports);
    }
    Ok(())
}
