//! Linux collector: `/proc` and sysfs only, no helper processes.

mod drm;
mod gpu;
mod listing;
mod nvidia;
pub(crate) mod parse;
mod procs;
mod temp;
mod windows;

use std::fs;
use std::path::Path;
use std::time::Instant;

use super::{Collector, SampleRequest};
use crate::model::{Cpu, Memory, Mount, Rate, Snapshot, Tier};
use crate::sys;
pub use listing::list_processes;
use parse::CpuTicks;

pub struct LinuxCollector {
    prev_cpu: Vec<CpuTicks>,
    prev_io: Option<Counter>,
    prev_net: Option<Counter>,
    procs: procs::ProcessTable,
    gpus: gpu::GpuSet,
    sensor: temp::CpuSensor,
}

/// A cumulative pair of byte counters and when they were read.
#[derive(Clone, Copy)]
struct Counter {
    at: Instant,
    read: u64,
    write: u64,
}

impl Counter {
    fn now((read, write): (u64, u64)) -> Self {
        Counter {
            at: Instant::now(),
            read,
            write,
        }
    }

    fn rate_since(self, prev: Option<Counter>) -> Rate {
        let Some(prev) = prev else {
            return Rate::default();
        };
        let secs = self.at.duration_since(prev.at).as_secs_f64().max(1e-3);
        let per_sec = |a: u64, b: u64| (a.saturating_sub(b) as f64 / secs) as u64;
        Rate {
            read_bps: per_sec(self.read, prev.read),
            write_bps: per_sec(self.write, prev.write),
        }
    }
}

impl LinuxCollector {
    pub fn new() -> Self {
        LinuxCollector {
            prev_cpu: Vec::new(),
            prev_io: None,
            prev_net: None,
            procs: procs::ProcessTable::new(),
            gpus: gpu::GpuSet::discover(),
            sensor: temp::CpuSensor::discover(Path::new("/sys"), &read("/proc/cpuinfo")),
        }
    }

    fn cpu(&mut self, tier: Tier) -> Cpu {
        let now = parse::proc_stat_cpus(&read("/proc/stat"));
        let pct = |i: usize| match (now.get(i), self.prev_cpu.get(i)) {
            (Some(n), Some(p)) => n.busy_pct_since(*p),
            _ => 0.0,
        };
        let cores = match tier {
            Tier::Full => (1..now.len()).map(pct).collect(),
            Tier::Summary => Vec::new(),
        };
        let cpu = Cpu {
            usage_pct: pct(0),
            cores,
            count: now.len().saturating_sub(1) as u16,
            load: parse::loadavg(&read("/proc/loadavg")),
            pressure_pct: parse::pressure_some_avg10(&read("/proc/pressure/cpu")),
            temp: self.sensor.sample(),
        };
        self.prev_cpu = now;
        cpu
    }

    fn disk_io(&mut self) -> Rate {
        let now = Counter::now(parse::diskstats(&read("/proc/diskstats"), is_whole_disk));
        let rate = now.rate_since(self.prev_io);
        self.prev_io = Some(now);
        rate
    }

    fn net(&mut self) -> Rate {
        let now = Counter::now(parse::net_dev(&read("/proc/net/dev"), is_physical_nic));
        let rate = now.rate_since(self.prev_net);
        self.prev_net = Some(now);
        rate
    }
}

impl Collector for LinuxCollector {
    fn sample(&mut self, req: SampleRequest) -> Snapshot {
        let cpu = self.cpu(req.tier);
        let table = self.procs.sample(req, &mut self.gpus);
        Snapshot {
            uptime_s: read("/proc/uptime")
                .split('.')
                .next()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0),
            cpu,
            mem: memory(),
            gpus: self.gpus.sample(),
            mounts: mounts(),
            disk_io: self.disk_io(),
            net: self.net(),
            procs: table.procs,
            proc_count: table.count,
            unreadable: table.unreadable,
            gpu_unreadable: table.gpu_unreadable,
            ..Snapshot::default()
        }
    }
}

pub fn process_start(pid: u32) -> Option<u64> {
    parse::pid_stat(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?).map(|s| s.start)
}

fn read(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn memory() -> Memory {
    let text = read("/proc/meminfo");
    let m = parse::meminfo(&text);
    let get = |k: &str| m.get(k).copied().unwrap_or(0);
    Memory {
        total: get("MemTotal"),
        used: get("MemTotal").saturating_sub(get("MemAvailable")),
        swap_total: get("SwapTotal"),
        swap_used: get("SwapTotal").saturating_sub(get("SwapFree")),
    }
}

fn mounts() -> Vec<Mount> {
    parse::local_mounts(&read("/proc/self/mounts"))
        .into_iter()
        .filter_map(|m| {
            let (total, free) = sys::statvfs(&m.path).ok()?;
            (total > 0).then(|| Mount {
                path: m.path,
                fs: m.fs,
                total,
                used: total.saturating_sub(free),
            })
        })
        .collect()
}

/// A physical disk, not a partition, loop, RAM or device-mapper device (those
/// would count the same bytes twice).
fn is_whole_disk(name: &str) -> bool {
    const VIRTUAL: &[&str] = &["loop", "ram", "zram", "dm-", "md", "sr", "nbd", "fd"];
    if VIRTUAL.iter().any(|p| name.starts_with(p)) {
        return false;
    }
    let dir = format!("/sys/block/{name}");
    Path::new(&dir).exists()
}

/// An interface backed by a device: leaves out lo, bridges, veths, tailscale0.
fn is_physical_nic(name: &str) -> bool {
    Path::new(&format!("/sys/class/net/{name}/device")).exists()
}
