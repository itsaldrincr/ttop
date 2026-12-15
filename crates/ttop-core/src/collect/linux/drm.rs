//! Per-process GPU use from DRM `fdinfo` (amdgpu, xe, i915, amdxdna).
//!
//! `fdinfo` is kernel bookkeeping: reading it never touches the device, so it
//! is safe on a suspended GPU. Another user's `fdinfo` needs ptrace read access
//! (a privileged probe, docs/architecture.md); without it those PIDs
//! count as unreadable.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::time::{Duration, Instant};

use super::nvidia::ProcGpu;
use super::parse::{self, DrmClient};
use crate::model::Tier;

/// How often each tier rescans every process's open files for DRM clients.
/// Between rescans only processes known to hold one are read: a full scan
/// every second cost 17-55 ms of CPU per sample (ttop measure --full, 2026-12-15).
fn rescan_every(tier: Tier) -> Duration {
    match tier {
        Tier::Summary => Duration::from_secs(30),
        Tier::Full => Duration::from_secs(5),
    }
}

#[derive(Default)]
pub struct Usage {
    pub per_pid: HashMap<u32, ProcGpu>,
    /// Device memory held by every client seen, per PCI address.
    pub vram_by_pdev: HashMap<String, u64>,
    /// Busy percent per PCI address: every client's busiest engine, summed, at most 100.
    pub busy_by_pdev: HashMap<String, f32>,
    pub unreadable: HashSet<u32>,
}

#[derive(Clone)]
struct ClientPrev {
    engine_ns: Vec<(String, u64)>,
    cycles: Vec<(String, u64, u64)>,
}

impl ClientPrev {
    /// The busiest engine's percent between this reading and `now`.
    fn busy_pct_until(&self, now: &DrmClient, elapsed_ns: u64) -> f32 {
        let by_time = now.engine_ns.iter().filter_map(|(engine, ns)| {
            let (_, before) = self.engine_ns.iter().find(|(e, _)| e == engine)?;
            (elapsed_ns > 0).then(|| ns.saturating_sub(*before) as f64 * 100.0 / elapsed_ns as f64)
        });
        let by_cycles = now.cycles.iter().filter_map(|(class, busy, total)| {
            let (_, b0, t0) = self.cycles.iter().find(|(c, _, _)| c == class)?;
            let dt = total.saturating_sub(*t0);
            (dt > 0).then(|| busy.saturating_sub(*b0) as f64 * 100.0 / dt as f64)
        });
        by_time.chain(by_cycles).fold(0.0f64, f64::max).min(100.0) as f32
    }
}

#[derive(Default)]
pub struct DrmScan {
    prev: HashMap<(u32, String, u64), ClientPrev>,
    prev_at: Option<Instant>,
    holders: HashSet<u32>,
    last_rescan: Option<Instant>,
}

impl DrmScan {
    /// PIDs to read this tick: the known DRM holders, or every process when a rescan is due.
    pub fn targets(&mut self, tier: Tier) -> Vec<u32> {
        if self
            .last_rescan
            .is_none_or(|t| t.elapsed() >= rescan_every(tier))
        {
            self.last_rescan = Some(Instant::now());
            return all_pids();
        }
        self.holders.iter().copied().collect()
    }

    pub fn scan(&mut self, pids: &[u32]) -> Usage {
        let now = Instant::now();
        let elapsed_ns = self
            .prev_at
            .map_or(0, |p| now.duration_since(p).as_nanos() as u64);
        let mut usage = Usage::default();
        let mut next = HashMap::new();
        let mut holders = HashSet::new();
        for &pid in pids {
            let clients = match pid_clients(pid) {
                Ok(c) => c,
                Err(()) => {
                    usage.unreadable.insert(pid);
                    continue;
                }
            };
            if clients.is_empty() {
                continue;
            }
            holders.insert(pid);
            let mut proc_use = ProcGpu { pct: 0.0, mem: 0 };
            for c in clients {
                let key = (pid, c.pdev.clone(), c.client_id);
                let busy = self
                    .prev
                    .get(&key)
                    .map_or(0.0, |p| p.busy_pct_until(&c, elapsed_ns));
                proc_use.pct = proc_use.pct.max(busy);
                proc_use.mem += c.vram;
                *usage.vram_by_pdev.entry(c.pdev.clone()).or_insert(0) += c.vram;
                let card = usage.busy_by_pdev.entry(c.pdev.clone()).or_insert(0.0);
                *card = (*card + busy).min(100.0);
                next.insert(
                    key,
                    ClientPrev {
                        engine_ns: c.engine_ns,
                        cycles: c.cycles,
                    },
                );
            }
            usage.per_pid.insert(pid, proc_use);
        }
        self.prev = next;
        self.prev_at = Some(now);
        self.holders = holders;
        usage
    }
}

/// The DRM clients `pid` holds, one per client id. Err when its `fdinfo` is
/// unreadable. `fdinfo` is listed, not `fd`: another user's `fd` directory is
/// mode 0500 and stays closed even with CAP_SYS_PTRACE, while `fdinfo` is
/// gated by the ptrace check alone, so the privileged probe can read it.
fn pid_clients(pid: u32) -> Result<Vec<DrmClient>, ()> {
    let dir = match fs::read_dir(format!("/proc/{pid}/fdinfo")) {
        Ok(d) => d,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => return Err(()),
        Err(_) => return Ok(Vec::new()),
    };
    let clients = dir
        .flatten()
        .filter_map(|fd| fs::read_to_string(fd.path()).ok())
        .filter_map(|text| parse::drm_fdinfo(&text));
    Ok(one_per_client(clients))
}

/// Several fds can share one DRM client; keep the first of each.
fn one_per_client(clients: impl Iterator<Item = DrmClient>) -> Vec<DrmClient> {
    let mut seen = HashSet::new();
    clients
        .filter(|c| seen.insert((c.pdev.clone(), c.client_id)))
        .collect()
}

fn all_pids() -> Vec<u32> {
    let Ok(dir) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(pdev: &str, id: u64) -> DrmClient {
        DrmClient {
            pdev: pdev.into(),
            client_id: id,
            ..DrmClient::default()
        }
    }

    #[test]
    fn fds_sharing_a_client_count_once() {
        let fds = [
            client("a", 1),
            client("a", 1),
            client("a", 2),
            client("b", 1),
        ];
        let kept: Vec<(String, u64)> = one_per_client(fds.into_iter())
            .into_iter()
            .map(|c| (c.pdev, c.client_id))
            .collect();
        assert_eq!(kept.len(), 3);
    }

    #[test]
    fn own_processes_are_readable_without_privileges() {
        assert!(pid_clients(std::process::id()).is_ok());
    }
}
