//! Under WSL the kernel sees no sensor, so Windows' own `typeperf` streams its thermal zones.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const TYPEPERF: &str = "/mnt/c/Windows/System32/typeperf.exe";
const COUNTER: &str = r"\Thermal Zone Information(*)\High Precision Temperature";
const EVERY_S: &str = "2";
/// typeperf prints its first value about 4 s after it starts.
const PATIENCE: Duration = Duration::from_secs(6);
const STALE: Duration = Duration::from_secs(15);

type Latest = Arc<Mutex<Option<(Instant, f32)>>>;

/// A running `typeperf` and the last value it printed; dropping it ends the program.
pub struct Zone {
    child: Child,
    latest: Latest,
    started: Instant,
}

impl Zone {
    /// None outside WSL, or when Windows programs cannot run.
    pub fn start() -> Option<Self> {
        if !Path::new(TYPEPERF).exists() {
            return None;
        }
        let mut child = Command::new(TYPEPERF)
            .args([COUNTER, "-si", EVERY_S])
            .current_dir("/mnt/c")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdout = child.stdout.take()?;
        let latest = Latest::default();
        let shared = Arc::clone(&latest);
        thread::spawn(move || follow(stdout, &shared));
        Some(Zone {
            child,
            latest,
            started: Instant::now(),
        })
    }

    pub fn is_starting(&self) -> bool {
        self.last().is_none() && self.started.elapsed() < PATIENCE
    }

    pub fn celsius(&self) -> Option<f32> {
        self.last()
            .filter(|(at, _)| at.elapsed() < STALE)
            .map(|(_, c)| c)
    }

    fn last(&self) -> Option<(Instant, f32)> {
        self.latest.lock().ok().and_then(|l| *l)
    }
}

impl Drop for Zone {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn follow(stdout: ChildStdout, latest: &Latest) {
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { return };
        let Some(c) = hottest_zone(&line) else {
            continue;
        };
        if let Ok(mut l) = latest.lock() {
            *l = Some((Instant::now(), c));
        }
    }
}

/// The hottest zone on one CSV line of tenths of a kelvin; None for a header or a message.
fn hottest_zone(line: &str) -> Option<f32> {
    line.split(',')
        .skip(1)
        .filter_map(|cell| cell.trim().trim_matches('"').parse::<f32>().ok())
        .map(|tenths| tenths / 10.0 - 273.15)
        .filter(|c| (1.0..150.0).contains(c))
        .reduce(f32::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typeperf_lines_read_as_celsius() {
        let c = hottest_zone("\"12/23/2026 12:19:57.781\",\"3602.000000\"\r").expect("a value");
        assert!((c - 87.05).abs() < 0.01, "{c}");
        let two = hottest_zone("\"12/23/2026\",\"3000.0\",\"3602.0\"").expect("a value");
        assert!((two - 87.05).abs() < 0.01, "{two}");
        let zone = r"\\BOX\Thermal Zone Information(\_TZ.THM0)\High Precision Temperature";
        assert_eq!(hottest_zone(&format!("\"(PDH-CSV 4.0)\",\"{zone}\"")), None);
        assert_eq!(hottest_zone("Exiting, please wait..."), None);
        assert_eq!(hottest_zone("\"12/23/2026\",\"0.000000\""), None);
    }
}
