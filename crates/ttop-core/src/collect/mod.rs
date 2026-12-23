//! Platform collectors behind one trait, plus the probe's own cost meter.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::model::{ListedProc, ProbeCost, Snapshot, Tier};
use crate::sys;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod smc;
pub mod window;

/// What one sample should hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleRequest {
    pub tier: Tier,
    /// At the summary tier, how many processes to keep (by CPU use).
    pub top: usize,
}

/// Reads one machine. Rates (CPU %, bytes per second) are measured since the
/// previous call, so the first sample reports them as zero. Not `Send`:
/// macmon holds IOReport handles, so build a collector on the thread that uses it.
pub trait Collector {
    fn sample(&mut self, req: SampleRequest) -> Snapshot;
}

/// The collector for the machine this runs on.
pub fn local() -> Box<dyn Collector> {
    #[cfg(target_os = "linux")]
    return Box::new(linux::LinuxCollector::new());
    #[cfg(target_os = "macos")]
    return Box::new(macos::MacCollector::new());
}

/// The start time ttop recorded for `pid` (see `Proc::start`), or None when no such process exists.
pub fn process_start(pid: u32) -> Option<u64> {
    #[cfg(target_os = "linux")]
    return linux::process_start(pid);
    #[cfg(target_os = "macos")]
    return macos::process_start(pid);
}

/// Every process on this machine, read once, arguments masked.
pub fn list_processes() -> Vec<ListedProc> {
    #[cfg(target_os = "linux")]
    return linux::list_processes();
    #[cfg(target_os = "macos")]
    return macos::list_processes();
}

/// What follows the last `/`, as Python's `os.path.basename` gives it.
pub(crate) fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

/// Wraps a collector: stamps each snapshot and records what sampling cost.
pub struct Sampler {
    inner: Box<dyn Collector>,
    host: String,
    last: Option<(Instant, u64)>,
}

impl Sampler {
    pub fn new(inner: Box<dyn Collector>) -> Self {
        Sampler {
            inner,
            host: sys::short_hostname(),
            last: None,
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn sample(&mut self, req: SampleRequest) -> Snapshot {
        let wall = Instant::now();
        let (cpu_before, _) = sys::self_usage();
        let mut snap = self.inner.sample(req);
        let (cpu_after, rss) = sys::self_usage();
        let now = Instant::now();
        let cpu_pct = match self.last {
            Some((at, cpu)) => {
                let wall_us = now.duration_since(at).as_micros().max(1) as f64;
                (cpu_after.saturating_sub(cpu) as f64 * 100.0 / wall_us) as f32
            }
            None => 0.0,
        };
        self.last = Some((now, cpu_after));
        snap.host = self.host.clone();
        snap.tier = req.tier;
        snap.at_ms = epoch_ms();
        snap.cost = ProbeCost {
            sample_cpu_us: cpu_after.saturating_sub(cpu_before),
            sample_wall_us: now.duration_since(wall).as_micros() as u64,
            cpu_pct,
            rss,
        };
        snap
    }
}

pub fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Keeps the `top` busiest processes at the summary tier, all at the full tier,
/// sorted by CPU use, busiest first.
pub fn rank_processes(procs: &mut Vec<crate::model::Proc>, req: SampleRequest) {
    procs.sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct).then(b.rss.cmp(&a.rss)));
    if req.tier == Tier::Summary {
        procs.truncate(req.top);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_is_after_the_last_slash() {
        assert_eq!(file_name("/usr/bin/claude"), "claude");
        assert_eq!(file_name("claude"), "claude");
        assert_eq!(file_name("dir/"), "");
    }
}
