//! One made-up machine over time: processes come and go, numbers wander, and a
//! snapshot reads it the way a probe reads a real machine.

use ttop_core::collect::window::{TempPoint, TempWindow};
use ttop_core::model::{
    Cpu, CpuTemp, Gpu, GpuPower, Memory, Mount, ProbeCost, Proc, Rate, Snapshot, TempReading, Tier,
};

use super::fleet::{GpuSpec, Kind, MountSpec, Profile, PEOPLE};
use super::walk::{Rng, Walk};

/// Processes a summary snapshot carries: the probe's default.
pub const TOP: usize = 5;
const MIB: f32 = 1024.0 * 1024.0;
const GIB: u64 = 1 << 30;
/// The demo clock's zero, as Unix milliseconds (2026-01-01).
const EPOCH_MS: u64 = 1_767_225_600_000;
/// Clock ticks per second in a Linux process start time.
const TICKS: f64 = 100.0;
const CPU_LIMIT_C: f32 = 100.0;

struct Process {
    kind: &'static Kind,
    command: &'static str,
    pid: u32,
    /// Seconds on the demo clock; negative for processes older than the demo.
    born_s: f64,
    dies_s: f64,
    cpu: Walk,
    rss_mb: Walk,
    io_mbs: Walk,
}

struct Device {
    spec: &'static GpuSpec,
    busy: Walk,
    vram_pct: Walk,
    temp_c: f32,
}

pub struct Machine {
    pub profile: &'static Profile,
    rng: Rng,
    clock_s: f64,
    next_pid: u32,
    procs: Vec<Process>,
    jobs: Walk,
    mem_pct: Walk,
    swap_pct: Walk,
    net_mbs: (Walk, Walk),
    disk_mbs: (Walk, Walk),
    gpus: Vec<Device>,
    load: [f32; 3],
    cpu_temp_c: f32,
    slowed_ms: f64,
    temps: TempWindow,
}

/// A rate in MB/s that idles near `rest` and bursts up to eight times it.
fn rate_walk(rest: f32) -> Walk {
    Walk::new(rest, (0.0, rest * 8.0 + 0.1)).bursty(0.05)
}

fn rate((read, write): &(Walk, Walk)) -> Rate {
    Rate {
        read_bps: (read.value * MIB) as u64,
        write_bps: (write.value * MIB) as u64,
    }
}

impl Device {
    fn new(spec: &'static GpuSpec) -> Self {
        Device {
            spec,
            busy: Walk::new(spec.busy, (0.0, 100.0)).bursty(0.04),
            vram_pct: Walk::new(spec.busy * 0.8 + 5.0, (2.0, 96.0)),
            temp_c: spec.temp_c.0,
        }
    }

    fn step(&mut self, rng: &mut Rng, dt: f32) {
        let busy = self.busy.step(rng, dt);
        self.vram_pct.step(rng, dt);
        let (cool, hot) = self.spec.temp_c;
        let goal = cool + (hot - cool) * busy / 100.0;
        self.temp_c += (goal - self.temp_c) * (1.0 - (-dt / 20.0).exp());
    }

    fn vram_used(&self) -> Option<u64> {
        let total = self.spec.vram_gib? * GIB;
        Some((total as f64 * f64::from(self.vram_pct.value) / 100.0) as u64)
    }

    fn reading(&self) -> Gpu {
        let s = self.spec;
        let base = Gpu {
            name: s.name.into(),
            vendor: s.vendor,
            ..Gpu::default()
        };
        if s.asleep {
            return Gpu {
                power_state: GpuPower::Suspended,
                ..base
            };
        }
        let busy = self.busy.value;
        Gpu {
            busy_pct: Some(busy),
            vram_used: self.vram_used(),
            vram_total: s.vram_gib.map(|g| g * GIB),
            temp_c: Some(self.temp_c),
            power_w: Some(s.watts.0 + (s.watts.1 - s.watts.0) * busy / 100.0),
            ..base
        }
    }
}

impl Machine {
    /// The machine as it is when the demo starts: daemons up since boot, jobs at their resting count.
    pub fn new(profile: &'static Profile, seed: u64) -> Self {
        let mem = profile.mem_pct;
        let (jobs_rest, jobs_most) = profile.job_count;
        let mut m = Machine {
            profile,
            rng: Rng::new(seed),
            clock_s: 0.0,
            next_pid: 1,
            procs: Vec::new(),
            jobs: Walk::new(jobs_rest, (0.0, jobs_most)).bursty(0.03),
            mem_pct: Walk::new(mem, ((mem - 15.0).max(5.0), (mem + 20.0).min(97.0))).bursty(0.0),
            swap_pct: Walk::new(4.0, (0.0, 30.0)).bursty(0.0),
            net_mbs: (rate_walk(profile.net_mbs), rate_walk(profile.net_mbs * 0.4)),
            disk_mbs: (
                rate_walk(profile.disk_mbs * 0.6),
                rate_walk(profile.disk_mbs * 0.4),
            ),
            gpus: profile.gpus.iter().map(Device::new).collect(),
            load: [0.0; 3],
            cpu_temp_c: profile.cpu_temp_c.map_or(0.0, |(cool, _)| cool),
            slowed_ms: 0.0,
            temps: TempWindow::default(),
        };
        m.start_daemons();
        m.fill_jobs();
        m.load = [m.running(); 3];
        m
    }

    fn start_daemons(&mut self) {
        let profile = self.profile;
        let boot = -(profile.uptime_h as f64) * 3600.0;
        for kind in profile.daemons {
            let by_hand = PEOPLE.contains(&kind.user);
            let hours_ago = -f64::from(self.rng.range((0.2, 9.0))) * 3600.0;
            let p = self.spawn(kind);
            p.born_s = if by_hand {
                hours_ago
            } else {
                boot + f64::from(p.pid) * 0.7
            };
            p.dies_s = f64::INFINITY;
        }
        self.next_pid = 20_000 + self.rng.below(30_000) as u32;
    }

    /// Starts one process of `kind` now.
    fn spawn(&mut self, kind: &'static Kind) -> &mut Process {
        let rng = &mut self.rng;
        let pid = self.next_pid;
        self.next_pid += 1 + rng.below(40) as u32;
        let (calm, peak) = kind.cpu;
        let rest = rng.range((calm, (calm + peak) / 2.0));
        let process = Process {
            kind,
            command: rng.pick::<&str>(kind.commands),
            pid,
            born_s: self.clock_s,
            dies_s: self.clock_s + f64::from(rng.range(kind.life_s)),
            cpu: Walk::new(rest, (0.0, peak)).bursty(0.03),
            rss_mb: Walk::new(kind.rss_mb, (kind.rss_mb * 0.6, kind.rss_mb * 1.6)),
            io_mbs: rate_walk(kind.io_mbs),
        };
        self.procs.push(process);
        let last = self.procs.len() - 1;
        &mut self.procs[last]
    }

    fn job_count(&self) -> usize {
        self.procs.iter().filter(|p| p.dies_s.is_finite()).count()
    }

    /// Starts jobs until as many run as the job walk says.
    fn fill_jobs(&mut self) {
        if self.profile.jobs.is_empty() {
            return;
        }
        let wanted = self.jobs.value.round() as usize;
        let jobs = self.profile.jobs;
        for _ in self.job_count()..wanted {
            let kind = self.rng.pick(jobs);
            self.spawn(kind);
        }
    }

    /// Cores' worth of CPU the processes use.
    fn running(&self) -> f32 {
        self.procs.iter().map(|p| p.cpu.value).sum::<f32>() / 100.0
    }

    /// Moves the machine `dt` seconds on.
    pub fn advance(&mut self, dt: f32) {
        self.clock_s += f64::from(dt);
        let now = self.clock_s;
        self.procs.retain(|p| p.dies_s > now);
        self.jobs.step(&mut self.rng, dt);
        self.fill_jobs();
        let rng = &mut self.rng;
        for p in &mut self.procs {
            p.cpu.step(rng, dt);
            p.rss_mb.step(rng, dt);
            p.io_mbs.step(rng, dt);
        }
        for w in [&mut self.mem_pct, &mut self.swap_pct] {
            w.step(rng, dt);
        }
        for w in [
            &mut self.net_mbs.0,
            &mut self.net_mbs.1,
            &mut self.disk_mbs.0,
            &mut self.disk_mbs.1,
        ] {
            w.step(rng, dt);
        }
        self.step_gpus(dt);
        self.step_load(dt);
        self.step_heat(dt);
    }

    /// The CPU warms toward what its use calls for, and slows itself at its limit.
    fn step_heat(&mut self, dt: f32) {
        let Some((cool, hot)) = self.profile.cpu_temp_c else {
            return;
        };
        let goal = cool + (hot - cool) * self.usage_pct() / 100.0;
        self.cpu_temp_c += (goal - self.cpu_temp_c) * (1.0 - (-dt / 8.0).exp());
        self.cpu_temp_c = self.cpu_temp_c.min(CPU_LIMIT_C);
        if self.cpu_temp_c > CPU_LIMIT_C - 2.0 {
            self.slowed_ms += f64::from(dt) * 60.0;
        }
        self.temps.push(TempPoint {
            at_s: self.clock_s,
            temp_c: self.cpu_temp_c,
            throttled_ms: Some(self.slowed_ms as u64),
        });
    }

    fn usage_pct(&self) -> f32 {
        (self.running() * 100.0 / f32::from(self.profile.cores) + 1.5).min(100.0)
    }

    fn cpu_temp(&self) -> CpuTemp {
        if self.profile.cpu_temp_c.is_none() {
            return CpuTemp::NoSensor;
        }
        let recent = self.temps.recent();
        let intel = self.profile.os == "linux";
        CpuTemp::Read(TempReading {
            temp_c: self.cpu_temp_c,
            peak_c: recent.peak_c,
            window_s: recent.window_s,
            limit_c: intel.then_some(CPU_LIMIT_C),
            throttled_pct: recent.throttled_pct.filter(|_| intel),
            throttled_ms: intel.then_some(self.slowed_ms as u64),
            sensor: if intel {
                "coretemp Package id"
            } else {
                "hottest sensor Tp1S"
            }
            .into(),
            from: None,
        })
    }

    /// GPUs idle down when no job uses them.
    fn step_gpus(&mut self, dt: f32) {
        let used = self.procs.iter().any(|p| p.kind.gpu);
        for g in &mut self.gpus {
            g.busy
                .rest_at(if used { g.spec.busy } else { g.spec.busy * 0.1 });
            g.step(&mut self.rng, dt);
        }
    }

    /// Load averages over 1, 5 and 15 minutes ease toward what runs now.
    fn step_load(&mut self, dt: f32) {
        let now = self.running();
        for (load, span) in self.load.iter_mut().zip([60.0, 300.0, 900.0]) {
            *load += (now - *load) * (1.0 - (-dt / span).exp());
        }
    }

    /// What a probe at `tier` would read now.
    pub fn snapshot(&mut self, tier: Tier) -> Snapshot {
        let p = self.profile;
        Snapshot {
            host: p.name.into(),
            at_ms: EPOCH_MS + (self.clock_s * 1000.0) as u64,
            tier,
            uptime_s: p.uptime_h * 3600 + self.clock_s as u64,
            cpu: self.cpu(tier),
            mem: self.memory(),
            gpus: self.gpus.iter().map(Device::reading).collect(),
            mounts: p.mounts.iter().map(mount).collect(),
            disk_io: rate(&self.disk_mbs),
            net: rate(&self.net_mbs),
            procs: self.procs_at(tier),
            proc_count: self.procs.len() as u32,
            unreadable: 0,
            gpu_unreadable: 0,
            cost: self.cost(tier),
        }
    }

    fn cpu(&mut self, tier: Tier) -> Cpu {
        let p = self.profile;
        let usage = self.usage_pct();
        let cores = match tier {
            Tier::Summary => Vec::new(),
            Tier::Full => (0..p.cores)
                .map(|_| (usage + self.rng.range((-25.0, 25.0))).clamp(0.0, 100.0))
                .collect(),
        };
        Cpu {
            usage_pct: usage,
            cores,
            count: p.cores,
            load: self.load,
            pressure_pct: (p.os == "linux").then_some((usage - 60.0).max(0.0) * 0.6),
            temp: self.cpu_temp(),
        }
    }

    fn memory(&self) -> Memory {
        let total = self.profile.mem_gib * GIB;
        let swap_total = self.profile.swap_gib * GIB;
        let share = |whole: u64, w: &Walk| (whole as f64 * f64::from(w.value) / 100.0) as u64;
        Memory {
            total,
            used: share(total, &self.mem_pct),
            swap_total,
            swap_used: share(swap_total, &self.swap_pct),
        }
    }

    /// Busiest first; a summary keeps the top few without disk or GPU use, as the probe does.
    fn procs_at(&self, tier: Tier) -> Vec<Proc> {
        let mut procs: Vec<Proc> = self.procs.iter().map(|p| self.proc_view(p)).collect();
        procs.sort_by(|a, b| b.cpu_pct.total_cmp(&a.cpu_pct));
        if tier == Tier::Summary {
            procs.truncate(TOP);
            for p in &mut procs {
                (p.io, p.gpu_pct, p.gpu_mem) = (None, None, None);
            }
        }
        procs
    }

    fn proc_view(&self, p: &Process) -> Proc {
        let cpu = p.cpu.value;
        let (gpu_pct, gpu_mem) = self.gpu_share(p);
        Proc {
            pid: p.pid,
            ppid: 1,
            user: p.kind.user.into(),
            name: p.kind.name.into(),
            command: p.command.into(),
            state: if cpu > 50.0 { 'R' } else { 'S' },
            cpu_pct: cpu,
            rss: (p.rss_mb.value * MIB) as u64,
            start: self.start_of(p),
            age_s: (self.clock_s - p.born_s).max(0.0) as u64,
            io: Some(Rate {
                read_bps: (p.io_mbs.value * MIB * 0.7) as u64,
                write_bps: (p.io_mbs.value * MIB * 0.3) as u64,
            }),
            gpu_pct,
            gpu_mem,
        }
    }

    /// A GPU job's even share of the first GPU; None for everything else.
    fn gpu_share(&self, p: &Process) -> (Option<f32>, Option<u64>) {
        let Some(gpu) = self.gpus.first().filter(|_| p.kind.gpu) else {
            return (None, None);
        };
        let users = self.procs.iter().filter(|q| q.kind.gpu).count().max(1);
        let mem = gpu.vram_used().map(|v| v / users as u64);
        (Some(gpu.busy.value / users as f32), mem)
    }

    /// Clock ticks since boot on Linux, seconds since the epoch on macOS: what the probe reports.
    fn start_of(&self, p: &Process) -> u64 {
        let boot_s = self.profile.uptime_h as f64 * 3600.0;
        match self.profile.os {
            "macos" => ((EPOCH_MS / 1000) as f64 + p.born_s.max(-boot_s)) as u64,
            _ => ((boot_s + p.born_s).max(0.0) * TICKS) as u64,
        }
    }

    fn cost(&mut self, tier: Tier) -> ProbeCost {
        let (us, pct) = match tier {
            Tier::Summary => (900.0, 0.08),
            Tier::Full => (3_600.0, 0.45),
        };
        let wobble = self.rng.range((0.8, 1.25));
        ProbeCost {
            sample_cpu_us: (us * wobble) as u64,
            sample_wall_us: (us * wobble * 1.4) as u64,
            cpu_pct: pct * wobble,
            rss: 9 * 1024 * 1024,
        }
    }
}

fn mount(m: &MountSpec) -> Mount {
    let total = m.gib * GIB;
    Mount {
        path: m.path.into(),
        fs: m.fs.into(),
        total,
        used: (total as f64 * f64::from(m.used_pct) / 100.0) as u64,
    }
}
