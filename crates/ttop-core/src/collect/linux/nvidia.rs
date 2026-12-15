//! NVIDIA GPUs through `nvidia-smi`.
//!
//! ttop ships as a static musl binary, which cannot `dlopen` the driver's
//! glibc `libnvidia-ml.so`; one `nvidia-smi` query costs about 10 ms of CPU
//! on a GTX 1650 machine (measured 2026-12-15). `GpuSet` runs it only while
//! every NVIDIA device is bound to `nvidia` and runtime-active
//! (docs/architecture.md, "Never wake a sleeping GPU").

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use crate::model::{Gpu, GpuPower, GpuVendor};
use crate::sys;

const GPU_FIELDS: &str = "name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw";
const APP_FIELDS: &str = "pid,used_memory";
const MIB: u64 = 1024 * 1024;

pub struct ProcGpu {
    pub pct: f32,
    pub mem: u64,
}

pub fn sample() -> Vec<Gpu> {
    query(&format!("--query-gpu={GPU_FIELDS}")).map_or_else(Vec::new, |t| parse_gpus(&t))
}

/// GPU memory per PID. `nvidia-smi` has no cheap per-process busy figure
/// (`pmon` samples for a second), so `pct` stays 0.
pub fn process_usage() -> HashMap<u32, ProcGpu> {
    query(&format!("--query-compute-apps={APP_FIELDS}"))
        .map_or_else(HashMap::new, |t| parse_apps(&t))
}

fn query(what: &str) -> Option<String> {
    let out = Command::new(nvidia_smi()?)
        .args([what, "--format=csv,noheader,nounits"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `nvidia-smi` from the system directories, looked up once.
fn nvidia_smi() -> Option<&'static Path> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| sys::system_tool("nvidia-smi"))
        .as_deref()
}

fn fields(line: &str) -> Vec<&str> {
    line.split(',').map(str::trim).collect()
}

/// A number, or None for `[N/A]` and the like.
fn value(s: Option<&&str>) -> Option<f32> {
    s.and_then(|v| v.parse().ok())
}

pub fn parse_gpus(text: &str) -> Vec<Gpu> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let f = fields(l);
            Gpu {
                name: f.first().map_or("NVIDIA GPU", |n| n).to_string(),
                vendor: GpuVendor::Nvidia,
                power_state: GpuPower::Active,
                busy_pct: value(f.get(1)),
                vram_used: value(f.get(2)).map(|m| m as u64 * MIB),
                vram_total: value(f.get(3)).map(|m| m as u64 * MIB),
                temp_c: value(f.get(4)),
                power_w: value(f.get(5)),
            }
        })
        .collect()
}

pub fn parse_apps(text: &str) -> HashMap<u32, ProcGpu> {
    let mut out: HashMap<u32, ProcGpu> = HashMap::new();
    for line in text.lines() {
        let f = fields(line);
        let Some(pid) = f.first().and_then(|p| p.parse().ok()) else {
            continue;
        };
        let mem = value(f.get(1)).map_or(0, |m| m as u64 * MIB);
        out.entry(pid).or_insert(ProcGpu { pct: 0.0, mem: 0 }).mem += mem;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_zero_output() {
        let g = parse_gpus("NVIDIA GeForce GTX 1650, 29, 2444, 4096, 53, [N/A]\n");
        assert_eq!(g.len(), 1);
        assert_eq!(
            (g[0].busy_pct, g[0].temp_c, g[0].power_w),
            (Some(29.0), Some(53.0), None)
        );
        assert_eq!(g[0].vram_total, Some(4096 * MIB));
        let apps = parse_apps("2784034, 475\n2784035, 460\n2784034, 5\n");
        assert_eq!(apps[&2784034].mem, 480 * MIB);
    }
}
