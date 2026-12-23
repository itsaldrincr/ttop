//! The snapshot a probe emits: one self-contained reading of a machine.

use serde::{Deserialize, Serialize};

/// How often and how deeply a probe samples (see GLOSSARY "sampling tier").
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// Host totals plus the top processes, for machines not in `detail`.
    #[default]
    Summary,
    /// Per-core CPU, every process, per-process disk and GPU use.
    Full,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub host: String,
    /// Wall-clock milliseconds since the Unix epoch when sampling finished.
    pub at_ms: u64,
    pub tier: Tier,
    pub uptime_s: u64,
    pub cpu: Cpu,
    pub mem: Memory,
    pub gpus: Vec<Gpu>,
    pub mounts: Vec<Mount>,
    pub disk_io: Rate,
    pub net: Rate,
    /// Processes, sorted by CPU use. Summary carries only the top few.
    pub procs: Vec<Proc>,
    pub proc_count: u32,
    /// Processes whose disk or GPU use this probe could not read (another
    /// user's, without the read-only capability).
    pub unreadable: u32,
    /// Of those, the ones whose GPU use was unreadable. A privileged probe
    /// (CAP_SYS_PTRACE) reads other users' GPU use; their disk use needs
    /// root, which ttop never asks for. Absent from older probes.
    #[serde(default)]
    pub gpu_unreadable: u32,
    pub cost: ProbeCost,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Cpu {
    /// Busy percent across all cores, 0-100.
    pub usage_pct: f32,
    /// Busy percent per core. Empty at the summary tier.
    pub cores: Vec<f32>,
    pub count: u16,
    pub load: [f32; 3],
    /// Linux PSI `some avg10` for CPU, when the kernel has it.
    pub pressure_pct: Option<f32>,
    /// Absent from older probes.
    #[serde(default)]
    pub temp: CpuTemp,
}

/// The CPU's temperature, or why there is none.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum CpuTemp {
    /// An older probe that does not read it.
    #[default]
    NotReported,
    /// The sensor has not answered yet.
    Starting,
    NoSensor,
    Read(TempReading),
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct TempReading {
    pub temp_c: f32,
    /// The highest reading in the last `window_s` seconds, at most five minutes.
    pub peak_c: f32,
    pub window_s: u32,
    /// Where the CPU slows itself down, when the sensor or its maker states it.
    pub limit_c: Option<f32>,
    /// Share of `window_s` the CPU was slowed by heat, where it counts that.
    pub throttled_pct: Option<f32>,
    /// The same count since boot, in milliseconds.
    pub throttled_ms: Option<u64>,
    pub sensor: String,
    /// For a virtual machine, the machine it runs on, whose sensor this is.
    pub from: Option<String>,
}

impl CpuTemp {
    pub fn reading(&self) -> Option<&TempReading> {
        match self {
            CpuTemp::Read(r) => Some(r),
            _ => None,
        }
    }

    /// A guest without a sensor takes its host's reading, marked as the host's.
    pub fn or_hosts(&self, (host, temp): (&str, &CpuTemp)) -> CpuTemp {
        match (self, temp) {
            (CpuTemp::NoSensor, CpuTemp::Read(r)) => CpuTemp::Read(TempReading {
                from: Some(host.into()),
                ..r.clone()
            }),
            _ => self.clone(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Memory {
    pub total: u64,
    pub used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

impl Memory {
    pub fn used_pct(&self) -> f32 {
        percent(self.used, self.total)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    #[default]
    Other,
}

/// Whether a GPU was read, or left alone because reading it would wake it.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum GpuPower {
    #[default]
    Active,
    /// Runtime-suspended (D3cold). Nothing past `power/runtime_status` was read.
    Suspended,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub vendor: GpuVendor,
    pub power_state: GpuPower,
    pub busy_pct: Option<f32>,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
    pub temp_c: Option<f32>,
    pub power_w: Option<f32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Mount {
    pub path: String,
    pub fs: String,
    pub total: u64,
    pub used: u64,
}

impl Mount {
    pub fn used_pct(&self) -> f32 {
        percent(self.used, self.total)
    }
}

/// Bytes per second in and out (disk: read/write; network: received/sent).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Rate {
    pub read_bps: u64,
    pub write_bps: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub user: String,
    pub name: String,
    /// The command line with credentials masked (see `mask`).
    pub command: String,
    pub state: char,
    pub cpu_pct: f32,
    pub rss: u64,
    /// Start time in clock ticks since boot (Linux) or seconds since the
    /// epoch (macOS). With `pid` it names one process across PID reuse.
    pub start: u64,
    pub age_s: u64,
    pub io: Option<Rate>,
    pub gpu_pct: Option<f32>,
    pub gpu_mem: Option<u64>,
}

/// One process as `ttop ps` lists it: no CPU window, every process.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListedProc {
    pub pid: u32,
    pub ppid: u32,
    pub uid: u32,
    pub user: String,
    pub state: String,
    /// Seconds since it started, or None when the start time is unknown.
    pub age_s: Option<u64>,
    /// The kernel function a sleeping process waits in (Linux `wchan`), or empty.
    pub wait: String,
    pub comm: String,
    /// The file name of the first argument, unmasked and never printed: it
    /// finds a session's `claude` when `comm` is an interpreter's name.
    pub program: String,
    /// The command line with credentials masked (see `mask`).
    pub command: String,
}

/// What sampling cost the probe itself, measured in the probe.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct ProbeCost {
    /// CPU time the last sample took, in microseconds.
    pub sample_cpu_us: u64,
    /// Wall time the last sample took, in microseconds.
    pub sample_wall_us: u64,
    /// The probe's CPU use since the previous snapshot, as percent of one core.
    pub cpu_pct: f32,
    pub rss: u64,
}

pub fn percent(part: u64, whole: u64) -> f32 {
    if whole == 0 {
        return 0.0;
    }
    (part as f64 * 100.0 / whole as f64) as f32
}
