//! macOS collector: `sysinfo` for CPU, memory, disks, network and processes;
//! `macmon` (vladkens/macmon, MIT) for the Apple Silicon GPU, through IOReport
//! without sudo.

use std::collections::{HashMap, HashSet};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use sysinfo::{
    CpuRefreshKind, Disks, MemoryRefreshKind, Networks, Pid, Process, ProcessRefreshKind,
    ProcessStatus, ProcessesToUpdate, System, UpdateKind, Users,
};

use super::{file_name, rank_processes, Collector, SampleRequest};
use crate::mask;
use crate::model::{
    Cpu, Gpu, GpuPower, GpuVendor, ListedProc, Memory, Mount, Proc, Rate, Snapshot, Tier,
};

pub struct MacCollector {
    sys: Option<System>,
    disks: Option<Disks>,
    nets: Option<Networks>,
    users: Option<Users>,
    gpu: Option<macmon::Sampler>,
    commands: HashMap<(u32, u64), String>,
    prev_io: Option<Instant>,
    last_net: Instant,
}

impl MacCollector {
    pub fn new() -> Self {
        MacCollector {
            sys: System::new().ok(),
            disks: Disks::new_with_refreshed_list().ok(),
            nets: Networks::new_with_refreshed_list().ok(),
            users: Users::new_with_refreshed_list().ok(),
            gpu: macmon::Sampler::new().ok(),
            commands: HashMap::new(),
            prev_io: None,
            last_net: Instant::now(),
        }
    }

    fn cpu(&mut self, tier: Tier) -> Cpu {
        let Some(sys) = &mut self.sys else {
            return Cpu::default();
        };
        sys.refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage());
        let load = System::load_average().map_or([0.0; 3], |l| {
            [l.one as f32, l.five as f32, l.fifteen as f32]
        });
        Cpu {
            usage_pct: sys.global_cpu_usage(),
            cores: match tier {
                Tier::Full => sys.cpus().iter().map(|c| c.usage()).collect(),
                Tier::Summary => Vec::new(),
            },
            count: sys.cpus().len() as u16,
            load,
            pressure_pct: None,
        }
    }

    fn memory(&mut self) -> Memory {
        let Some(sys) = &mut self.sys else {
            return Memory::default();
        };
        sys.refresh_memory_specifics(MemoryRefreshKind::everything());
        Memory {
            total: sys.total_memory(),
            used: sys.used_memory(),
            swap_total: sys.total_swap(),
            swap_used: sys.used_swap(),
        }
    }

    fn mounts(&mut self) -> Vec<Mount> {
        let Some(disks) = &mut self.disks else {
            return Vec::new();
        };
        disks.refresh(true);
        let mut out: Vec<Mount> = disks
            .iter()
            .filter(|d| {
                !d.mount_point().starts_with("/System/Volumes") || d.mount_point().ends_with("Data")
            })
            .map(|d| Mount {
                path: d.mount_point().to_string_lossy().into_owned(),
                fs: d.file_system().to_string_lossy().into_owned(),
                total: d.total_space(),
                used: d.total_space().saturating_sub(d.available_space()),
            })
            .collect();
        out.dedup_by(|a, b| a.total == b.total && a.used == b.used);
        out
    }

    fn net(&mut self) -> Rate {
        let Some(nets) = &mut self.nets else {
            return Rate::default();
        };
        nets.refresh(true);
        let secs = self.last_net.elapsed().as_secs_f64().max(1e-3);
        self.last_net = Instant::now();
        let (rx, tx) = nets
            .iter()
            .filter(|(name, _)| name.to_string_lossy().starts_with("en"))
            .fold((0, 0), |(r, t), (_, d)| {
                (r + d.received(), t + d.transmitted())
            });
        Rate {
            read_bps: (rx as f64 / secs) as u64,
            write_bps: (tx as f64 / secs) as u64,
        }
    }

    fn gpus(&mut self) -> Vec<Gpu> {
        let Some(m) = self.gpu.as_mut().and_then(|s| s.get_metrics_now().ok()) else {
            return Vec::new();
        };
        vec![Gpu {
            name: format!("Apple GPU {} MHz", m.gpu_freq_mhz),
            vendor: GpuVendor::Apple,
            power_state: GpuPower::Active,
            busy_pct: Some(m.gpu_active_ratio * 100.0),
            vram_used: None,
            vram_total: None,
            temp_c: m.temp.gpu_temp_avg.filter(|t| *t > 0.0),
            power_w: Some(m.gpu_power),
        }]
    }
}

impl Collector for MacCollector {
    fn sample(&mut self, req: SampleRequest) -> Snapshot {
        let cpu = self.cpu(req.tier);
        let (procs, proc_count, disk_io) = self.processes(req);
        Snapshot {
            uptime_s: System::uptime().unwrap_or(0),
            cpu,
            mem: self.memory(),
            gpus: self.gpus(),
            mounts: self.mounts(),
            disk_io,
            net: self.net(),
            procs,
            proc_count,
            ..Snapshot::default()
        }
    }
}

impl MacCollector {
    fn processes(&mut self, req: SampleRequest) -> (Vec<Proc>, u32, Rate) {
        let secs = self.io_interval();
        let Some(sys) = &mut self.sys else {
            return (Vec::new(), 0, Rate::default());
        };
        let mut kind = ProcessRefreshKind::nothing()
            .with_cpu()
            .with_memory()
            .with_cmd(UpdateKind::OnlyIfNotSet)
            .with_user(UpdateKind::OnlyIfNotSet);
        if req.tier == Tier::Full {
            kind = kind.with_disk_usage();
        }
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
        let mut moved = (0u64, 0u64);
        let mut procs = Vec::with_capacity(sys.processes().len());
        for p in sys.processes().values() {
            let u = p.disk_usage();
            moved = (moved.0 + u.read_bytes, moved.1 + u.written_bytes);
            let mut row = proc_row(p, self.users.as_ref());
            row.command = cached_command(&mut self.commands, p);
            row.io =
                (req.tier == Tier::Full).then(|| per_second((u.read_bytes, u.written_bytes), secs));
            procs.push(row);
        }
        let count = procs.len() as u32;
        let live: HashSet<(u32, u64)> = procs.iter().map(|p| (p.pid, p.start)).collect();
        self.commands.retain(|k, _| live.contains(k));
        rank_processes(&mut procs, req);
        (procs, count, per_second(moved, secs))
    }

    /// Seconds since the previous process refresh (0 on the first).
    fn io_interval(&mut self) -> f64 {
        let now = Instant::now();
        let secs = self
            .prev_io
            .map_or(0.0, |at| now.duration_since(at).as_secs_f64());
        self.prev_io = Some(now);
        secs
    }
}

fn per_second((read, written): (u64, u64), secs: f64) -> Rate {
    if secs <= 0.0 {
        return Rate::default();
    }
    Rate {
        read_bps: (read as f64 / secs) as u64,
        write_bps: (written as f64 / secs) as u64,
    }
}

fn proc_row(p: &Process, users: Option<&Users>) -> Proc {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    Proc {
        pid: p.pid().as_u32(),
        ppid: p.parent().map_or(0, Pid::as_u32),
        user: p
            .user_id()
            .and_then(|u| users?.get_user_by_id(u).map(|x| x.name().to_string()))
            .unwrap_or_default(),
        name: p.name().to_string_lossy().into_owned(),
        state: p.status().to_string().chars().next().unwrap_or('?'),
        cpu_pct: p.cpu_usage(),
        rss: p.memory(),
        start: p.start_time(),
        age_s: now.saturating_sub(p.start_time()),
        ..Proc::default()
    }
}

/// The masked command line, masked once per process.
fn cached_command(cache: &mut HashMap<(u32, u64), String>, p: &Process) -> String {
    cache
        .entry((p.pid().as_u32(), p.start_time()))
        .or_insert_with(|| {
            let args: Vec<String> = p
                .cmd()
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            if args.is_empty() {
                format!("[{}]", p.name().to_string_lossy())
            } else {
                mask::mask_command(&args)
            }
        })
        .clone()
}

pub fn process_start(pid: u32) -> Option<u64> {
    let mut sys = System::new().ok()?;
    let pids = [Pid::from_u32(pid)];
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&pids),
        true,
        ProcessRefreshKind::nothing(),
    );
    sys.process(Pid::from_u32(pid)).map(|p| p.start_time())
}

/// Every process for `ttop ps`, from one refresh: no CPU window, no wait channel.
pub fn list_processes() -> Vec<ListedProc> {
    let Ok(mut sys) = System::new() else {
        return Vec::new();
    };
    let kind = ProcessRefreshKind::nothing()
        .with_cmd(UpdateKind::Always)
        .with_user(UpdateKind::Always);
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    let users = Users::new_with_refreshed_list().ok();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    sys.processes()
        .values()
        .map(|p| listed(p, users.as_ref()))
        .map(|mut l| {
            l.age_s = now.saturating_sub(l.age_s);
            l
        })
        .collect()
}

/// One process; `age_s` holds its start time until the caller subtracts it.
fn listed(p: &Process, users: Option<&Users>) -> ListedProc {
    let name = p.name().to_string_lossy().into_owned();
    let mut args: Vec<String> = p
        .cmd()
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if args.is_empty() {
        args.push(name.clone());
    }
    let uid = p.user_id().map_or(u32::MAX, |u| **u);
    ListedProc {
        pid: p.pid().as_u32(),
        ppid: p.parent().map_or(0, Pid::as_u32),
        uid,
        user: p
            .user_id()
            .and_then(|u| users?.get_user_by_id(u).map(|x| x.name().to_string()))
            .unwrap_or_else(|| uid.to_string()),
        state: state_letter(p.status()).to_string(),
        age_s: p.start_time(),
        wait: String::new(),
        program: file_name(&args[0]),
        command: mask::mask_command(&args),
        comm: name,
    }
}

/// The letter the BSD process lister prints for a state.
fn state_letter(s: ProcessStatus) -> char {
    match s {
        ProcessStatus::Run => 'R',
        ProcessStatus::Sleep => 'S',
        ProcessStatus::Idle => 'I',
        ProcessStatus::Stop => 'T',
        ProcessStatus::Zombie => 'Z',
        _ => '?',
    }
}
