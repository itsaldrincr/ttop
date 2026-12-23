//! macOS collector: `sysinfo` for CPU, memory, disks, network and processes;
//! `macmon` (vladkens/macmon, MIT) for the Apple Silicon GPU and the CPU's
//! temperature, through IOReport and the SMC without sudo.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::process::Command;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use sysinfo::{
    CpuRefreshKind, Disks, MemoryRefreshKind, Networks, Pid, Process, ProcessRefreshKind,
    ProcessesToUpdate, System, UpdateKind, Users,
};

use super::smc::CpuDie;
use super::window::{TempPoint, TempWindow};
use super::{file_name, rank_processes, Collector, SampleRequest};
use crate::mask;
use crate::model::{
    Cpu, CpuTemp, Gpu, GpuPower, GpuVendor, ListedProc, Memory, Mount, Proc, Rate, Snapshot,
    TempReading, Tier,
};
use crate::sys;

pub struct MacCollector {
    sys: Option<System>,
    disks: Option<Disks>,
    nets: Option<Networks>,
    users: Option<Users>,
    soc: Option<macmon::Sampler>,
    die: Option<CpuDie>,
    temps: TempWindow,
    since: Instant,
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
            soc: macmon::Sampler::new().ok(),
            die: CpuDie::discover(),
            temps: TempWindow::default(),
            since: Instant::now(),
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
            temp: CpuTemp::NoSensor,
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

    /// The hottest of the CPU's sensors; Apple publishes no limit and counts no slowing.
    fn cpu_temp(&mut self) -> CpuTemp {
        let Some((key, temp_c)) = self.die.as_mut().and_then(CpuDie::hottest) else {
            return CpuTemp::NoSensor;
        };
        let sensor = format!("hottest sensor {key}");
        self.temps.push(TempPoint {
            at_s: self.since.elapsed().as_secs_f64(),
            temp_c,
            throttled_ms: None,
        });
        let recent = self.temps.recent();
        CpuTemp::Read(TempReading {
            temp_c,
            peak_c: recent.peak_c,
            window_s: recent.window_s,
            sensor,
            ..TempReading::default()
        })
    }
}

fn gpus(metrics: Option<&macmon::Metrics>) -> Vec<Gpu> {
    metrics
        .map(|m| Gpu {
            name: format!("Apple GPU {} MHz", m.gpu_freq_mhz),
            vendor: GpuVendor::Apple,
            power_state: GpuPower::Active,
            busy_pct: Some(m.gpu_active_ratio * 100.0),
            vram_used: None,
            vram_total: None,
            temp_c: m.temp.gpu_temp_avg.filter(|t| *t > 0.0),
            power_w: Some(m.gpu_power),
        })
        .into_iter()
        .collect()
}

impl Collector for MacCollector {
    fn sample(&mut self, req: SampleRequest) -> Snapshot {
        let mut cpu = self.cpu(req.tier);
        let soc = self.soc.as_mut().and_then(|s| s.get_metrics_now().ok());
        cpu.temp = self.cpu_temp();
        let (procs, proc_count, disk_io) = self.processes(req);
        Snapshot {
            uptime_s: System::uptime().unwrap_or(0),
            cpu,
            mem: self.memory(),
            gpus: gpus(soc.as_ref()),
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

/// Every process for `ttop ps`. The process table (`sys::kern_proc`) gives
/// parent, owner, start and state for every process, as `ps` reads them;
/// sysinfo gives names and the arguments of our own processes, and one run of
/// set-uid `/bin/ps` gives everyone else's arguments and the zombies.
pub fn list_processes() -> Vec<ListedProc> {
    let Ok(mut sys) = System::new() else {
        return Vec::new();
    };
    let kind = ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always);
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    let others = others_args();
    let mut pids: BTreeSet<u32> = sys.processes().keys().map(|p| p.as_u32()).collect();
    pids.extend(others.keys());
    let seen = Seen {
        sys: &sys,
        others: &others,
        now: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    };
    let mut rows: Vec<ListedProc> = pids
        .into_iter()
        .filter_map(|pid| listed(pid, seen))
        .collect();
    name_users(&mut rows);
    rows
}

/// Every process's arguments, joined by spaces, from one run of `/bin/ps`,
/// which is set-uid root: sysinfo cannot read another user's arguments, and
/// root's `login -pf USER zsh` must still match `zsh`. Empty when ps fails.
fn others_args() -> HashMap<u32, String> {
    let Ok(out) = Command::new("/bin/ps")
        .args(["-axww", "-o", "pid=,args="])
        .output()
    else {
        return HashMap::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (pid, args) = l.trim_start().split_once(' ')?;
            Some((pid.parse().ok()?, args.trim().to_string()))
        })
        .collect()
}

/// Arguments `ps` joined with spaces, masked as one string first (a header
/// such as `Authorization: Bearer X` spans words), then split on spaces.
pub(crate) fn split_joined(line: &str) -> Vec<String> {
    let whole = mask::mask_args(&[line]).concat();
    whole
        .split(' ')
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

/// What `listed` reads besides the process table.
#[derive(Clone, Copy)]
struct Seen<'a> {
    sys: &'a System,
    others: &'a HashMap<u32, String>,
    now: u64,
}

/// One process, or None when it exited before it was read. `user` is left
/// for `name_users`.
fn listed(pid: u32, seen: Seen) -> Option<ListedProc> {
    let p = seen.sys.process(Pid::from_u32(pid));
    let kern = sys::kern_proc(pid);
    if p.is_none() && kern.is_none() {
        return None;
    }
    let args = arguments(p, seen.others.get(&pid));
    let comm = p.map_or_else(
        || file_name(&args[0]),
        |p| p.name().to_string_lossy().into_owned(),
    );
    let uid = kern.map(|k| k.uid).or_else(|| p?.user_id().map(|u| **u));
    Some(ListedProc {
        pid,
        ppid: kern.map_or_else(
            || p.and_then(Process::parent).map_or(0, Pid::as_u32),
            |k| k.ppid,
        ),
        uid: uid.unwrap_or(u32::MAX),
        user: String::new(),
        state: kern
            .map_or('?', |k| state_letter(k.stat, sys::running_threads(pid)))
            .to_string(),
        age_s: kern
            .map(|k| k.start_s)
            .filter(|s| *s > 0)
            .map(|s| seen.now.saturating_sub(s)),
        wait: String::new(),
        program: file_name(&args[0]),
        command: mask::mask_command(&args),
        comm,
    })
}

/// sysinfo's arguments, else the ones `ps` printed, else the name; never empty.
fn arguments(p: Option<&Process>, joined: Option<&String>) -> Vec<String> {
    let own: Vec<String> = p
        .map(|p| {
            p.cmd()
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    if !own.is_empty() {
        return own;
    }
    let from_ps = joined.map(|l| split_joined(l)).unwrap_or_default();
    if !from_ps.is_empty() {
        return from_ps;
    }
    vec![p.map_or_else(|| "?".into(), |p| p.name().to_string_lossy().into_owned())]
}

/// Each row's owner by name, its uid when it has none, `?` when the uid is
/// unknown. One lookup per distinct uid.
fn name_users(rows: &mut [ListedProc]) {
    let mut names: HashMap<u32, String> = HashMap::new();
    for row in rows {
        row.user = match row.uid {
            u32::MAX => "?".into(),
            uid => names
                .entry(uid)
                .or_insert_with(|| sys::user_name(uid).unwrap_or_else(|| uid.to_string()))
                .clone(),
        };
    }
}

/// The letter `ps` prints for a process-table state. A runnable process is
/// `R` only while a thread of it is on a CPU, which only its owner can read;
/// otherwise it is sleeping, as `ps` shows nearly every process.
pub(crate) fn state_letter(stat: u8, running: Option<i32>) -> char {
    match u32::from(stat) {
        libc::SIDL => 'I',
        libc::SRUN if running.is_some_and(|n| n > 0) => 'R',
        libc::SRUN | libc::SSLEEP => 'S',
        libc::SSTOP => 'T',
        libc::SZOMB => 'Z',
        _ => '?',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_read_as_ps_prints_them() {
        let srun = libc::SRUN as u8;
        assert_eq!(state_letter(srun, Some(1)), 'R');
        assert_eq!(state_letter(srun, Some(0)), 'S');
        assert_eq!(state_letter(srun, None), 'S');
        assert_eq!(state_letter(libc::SSLEEP as u8, None), 'S');
        assert_eq!(state_letter(libc::SSTOP as u8, None), 'T');
        assert_eq!(state_letter(libc::SZOMB as u8, None), 'Z');
        assert_eq!(state_letter(libc::SIDL as u8, None), 'I');
        assert_eq!(state_letter(0, None), '?');
    }

    #[test]
    fn joined_arguments_mask_across_words() {
        let line = "curl -H Authorization: Bearer shortTok9 --token abc it's";
        assert_eq!(
            mask::mask_command(&split_joined(line)),
            "curl -H Authorization: Bearer <masked> --token <masked> it's"
        );
    }

    #[test]
    fn this_process_reads_from_the_process_table() {
        let me = std::process::id();
        let all = list_processes();
        let p = all
            .iter()
            .find(|p| p.pid == me)
            .expect("own process listed");
        assert_eq!(p.uid, sys::euid());
        assert!(all.iter().any(|q| q.pid == p.ppid));
        assert!(p.age_s.is_some_and(|a| a < 3600));
        assert_eq!(p.state, "R");
    }

    #[test]
    fn root_processes_have_an_owner_parent_and_age() {
        let all = list_processes();
        let launchd = all.iter().find(|p| p.pid == 1).expect("launchd listed");
        assert_eq!((launchd.uid, launchd.ppid), (0, 0));
        assert!(launchd.age_s.is_some());
        let root_known = all.iter().filter(|p| p.uid == 0).all(|p| p.user != "?");
        assert!(root_known);
        assert_eq!(launchd.user, "root");
        assert_eq!(sys::user_name(u32::MAX - 1).as_deref(), Some("nobody"));
        let launchd_args = &launchd.command;
        assert!(launchd_args.starts_with("/sbin/launchd"), "{launchd_args}");
    }
}
