//! Card-level GPU and NPU readings from sysfs and `nvidia-smi`.
//!
//! Every device's `power/runtime_status` is read first. A `suspended` device is
//! reported as such and nothing else of it is read: amdgpu's
//! `gpu_busy_percent`, xe's `gtidle` and `nvidia-smi` all resume the device, which
//! would wake a GPU in D3cold, such as a laptop's idle discrete GPU
//! (docs/architecture.md, "Never wake a sleeping GPU").

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::drm::{DrmScan, Usage};
use super::nvidia;
use crate::model::{Gpu, GpuPower, GpuVendor, Tier};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Driver {
    Amdgpu,
    Xe,
    I915,
    Nvidia,
    Npu,
    Other,
}

struct Device {
    driver: Driver,
    /// The PCI device's sysfs directory.
    dev: PathBuf,
    pdev: String,
    name: String,
    vendor: GpuVendor,
    /// Idle residency (ms) or energy (µJ) and when it was read, for rates.
    prev_idle: Option<(Instant, u64)>,
    prev_energy: Option<(Instant, u64)>,
}

/// What the DRM clients of each device used, per PCI address.
#[derive(Default)]
struct ClientTotals {
    vram: HashMap<String, u64>,
    busy: HashMap<String, f32>,
}

pub struct GpuSet {
    devices: Vec<Device>,
    drm: DrmScan,
    /// Device memory per PCI address, summed from `fdinfo` on the last scan.
    client: ClientTotals,
}

pub struct ProcessUsage {
    pub per_pid: HashMap<u32, super::nvidia::ProcGpu>,
    pub unreadable: HashSet<u32>,
}

impl GpuSet {
    pub fn discover() -> Self {
        let mut devices = Vec::new();
        let mut seen = HashSet::new();
        for class_dir in class_entries("/sys/class/drm", "card")
            .into_iter()
            .chain(class_entries("/sys/class/accel", "accel"))
        {
            let Ok(dev) = fs::canonicalize(class_dir.join("device")) else {
                continue;
            };
            if seen.insert(dev.clone()) {
                devices.push(Device::new(dev));
            }
        }
        GpuSet {
            devices,
            drm: DrmScan::default(),
            client: ClientTotals::default(),
        }
    }

    pub fn sample(&mut self) -> Vec<Gpu> {
        let mut out = Vec::new();
        for d in &mut self.devices {
            if d.driver != Driver::Nvidia {
                out.push(d.sample(&self.client));
            }
        }
        let smi = if self.nvidia_safe() {
            nvidia::sample()
        } else {
            Vec::new()
        };
        if smi.is_empty() {
            let nv = self.devices.iter().filter(|d| d.driver == Driver::Nvidia);
            out.extend(nv.map(Device::suspended_or_idle));
        } else {
            out.extend(smi);
        }
        out
    }

    /// Per-process GPU use, and card-level device memory from the DRM holders. NVIDIA per-process
    /// memory is read at the full tier only (one more `nvidia-smi` call).
    pub fn process_usage(&mut self, tier: Tier) -> ProcessUsage {
        if self.devices.is_empty() {
            return ProcessUsage {
                per_pid: HashMap::new(),
                unreadable: HashSet::new(),
            };
        }
        let targets = self.drm.targets(tier);
        let Usage {
            mut per_pid,
            vram_by_pdev,
            busy_by_pdev,
            unreadable,
        } = self.drm.scan(&targets);
        self.client = ClientTotals {
            vram: vram_by_pdev,
            busy: busy_by_pdev,
        };
        if tier == Tier::Full && self.nvidia_safe() {
            per_pid.extend(nvidia::process_usage());
        }
        ProcessUsage {
            per_pid,
            unreadable,
        }
    }

    /// True while every NVIDIA device is on the `nvidia` driver and awake:
    /// only then may `nvidia-smi` run, because it resumes every device.
    fn nvidia_safe(&self) -> bool {
        let mut nv = self
            .devices
            .iter()
            .filter(|d| d.driver == Driver::Nvidia)
            .peekable();
        nv.peek().is_some() && nv.all(|d| !d.is_suspended() && d.bound_to("nvidia"))
    }
}

impl Device {
    fn new(dev: PathBuf) -> Self {
        let driver_name = fs::read_link(dev.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let vendor = match read_trim(&dev.join("vendor")).as_str() {
            "0x10de" => GpuVendor::Nvidia,
            "0x1002" | "0x1022" => GpuVendor::Amd,
            "0x8086" => GpuVendor::Intel,
            _ => GpuVendor::Other,
        };
        let driver = match driver_name.as_str() {
            "amdgpu" => Driver::Amdgpu,
            "xe" => Driver::Xe,
            "i915" => Driver::I915,
            "nvidia" => Driver::Nvidia,
            "amdxdna" | "intel_vpu" => Driver::Npu,
            _ if vendor == GpuVendor::Nvidia => Driver::Nvidia,
            _ => Driver::Other,
        };
        let pdev = dev
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let kind = if driver == Driver::Npu { "NPU" } else { "GPU" };
        let short = pdev.strip_prefix("0000:").unwrap_or(&pdev);
        let name = format!("{vendor:?} {kind} {driver_name} {short}").replace("  ", " ");
        Device {
            driver,
            dev,
            pdev,
            name,
            vendor,
            prev_idle: None,
            prev_energy: None,
        }
    }

    fn is_suspended(&self) -> bool {
        read_trim(&self.dev.join("power/runtime_status")) == "suspended"
    }

    fn bound_to(&self, driver: &str) -> bool {
        fs::read_link(self.dev.join("driver"))
            .is_ok_and(|p| p.file_name().is_some_and(|n| n == driver))
    }

    fn base(&self, power_state: GpuPower) -> Gpu {
        Gpu {
            name: self.name.clone(),
            vendor: self.vendor,
            power_state,
            ..Gpu::default()
        }
    }

    fn suspended_or_idle(&self) -> Gpu {
        self.base(if self.is_suspended() {
            GpuPower::Suspended
        } else {
            GpuPower::Active
        })
    }

    fn sample(&mut self, client: &ClientTotals) -> Gpu {
        if self.is_suspended() {
            self.prev_idle = None;
            self.prev_energy = None;
            return self.base(GpuPower::Suspended);
        }
        let mut g = self.base(GpuPower::Active);
        match self.driver {
            Driver::Amdgpu => self.read_amdgpu(&mut g),
            Driver::Xe => {
                g.busy_pct =
                    self.busy_from_idle(self.dev.join("tile0/gt0/gtidle/idle_residency_ms"));
                g.vram_used = client.vram.get(&self.pdev).copied();
            }
            // rc6 residency stays 0 on an Ivy Bridge iGPU, which read as 100% busy;
            // the engine time its DRM clients report is right everywhere.
            Driver::I915 => g.busy_pct = Some(client.busy.get(&self.pdev).copied().unwrap_or(0.0)),
            Driver::Npu => g.vram_used = client.vram.get(&self.pdev).copied(),
            Driver::Nvidia | Driver::Other => {}
        }
        self.read_hwmon(&mut g);
        g
    }

    fn read_amdgpu(&self, g: &mut Gpu) {
        g.busy_pct = read_num(&self.dev.join("gpu_busy_percent")).map(|v| v as f32);
        let vram_total = read_num(&self.dev.join("mem_info_vram_total"));
        // An APU (such as a Radeon 8060S) carves out a small VRAM and works in GTT.
        let carve_out = vram_total.is_some_and(|t| t < 2 << 30);
        let (used, total) = if carve_out {
            ("mem_info_gtt_used", "mem_info_gtt_total")
        } else {
            ("mem_info_vram_used", "mem_info_vram_total")
        };
        g.vram_used = read_num(&self.dev.join(used));
        g.vram_total = read_num(&self.dev.join(total));
    }

    /// Busy percent from a cumulative idle-residency counter in milliseconds.
    fn busy_from_idle(&mut self, path: PathBuf) -> Option<f32> {
        let idle = read_num(&path)?;
        let now = Instant::now();
        let busy = self.prev_idle.map(|(at, before)| {
            let wall_ms = now.duration_since(at).as_secs_f64() * 1000.0;
            (100.0 - idle.saturating_sub(before) as f64 * 100.0 / wall_ms.max(1.0))
                .clamp(0.0, 100.0) as f32
        });
        self.prev_idle = Some((now, idle));
        busy
    }

    fn read_hwmon(&mut self, g: &mut Gpu) {
        let Some(hwmon) = class_entries(&self.dev.join("hwmon").to_string_lossy(), "hwmon")
            .into_iter()
            .next()
        else {
            return;
        };
        g.temp_c = read_num(&hwmon.join("temp1_input")).map(|m| m as f32 / 1000.0);
        let power_uw = read_num(&hwmon.join("power1_average"))
            .or_else(|| read_num(&hwmon.join("power1_input")));
        g.power_w = power_uw
            .map(|uw| uw as f32 / 1e6)
            .or_else(|| self.power_from_energy(&hwmon));
    }

    /// Watts from a cumulative energy counter in microjoules (xe's `energy1_input`).
    fn power_from_energy(&mut self, hwmon: &Path) -> Option<f32> {
        let uj = read_num(&hwmon.join("energy1_input"))?;
        let now = Instant::now();
        let watts = self.prev_energy.map(|(at, before)| {
            (uj.saturating_sub(before) as f64
                / 1e6
                / now.duration_since(at).as_secs_f64().max(1e-3)) as f32
        });
        self.prev_energy = Some((now, uj));
        watts
    }
}

/// `<dir>/<prefix><digits>` entries, sorted.
pub(super) fn class_entries(dir: &str, prefix: &str) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(|e| e.path())
        .collect();
    out.sort();
    out
}

pub(super) fn read_trim(path: &Path) -> String {
    fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

pub(super) fn read_num(path: &Path) -> Option<u64> {
    read_trim(path).parse().ok()
}
