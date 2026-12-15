//! The process table from `/proc/<pid>/{stat,cmdline,io}`.
//!
//! Every tick reads each process's `stat` (one small read) to rank by CPU.
//! Command lines are read and masked once per process (keyed by PID and start
//! time), and only for the processes the tier keeps.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::time::Instant;

use super::gpu::GpuSet;
use super::parse::{self, PidStat};
use crate::collect::SampleRequest;
use crate::mask;
use crate::model::{Proc, Rate, Tier};
use crate::sys;

pub struct Table {
    pub procs: Vec<Proc>,
    pub count: u32,
    pub unreadable: u32,
    pub gpu_unreadable: u32,
}

#[derive(Clone, Copy)]
struct Prev {
    start: u64,
    ticks: u64,
    io: Option<(u64, u64)>,
}

struct Row {
    pid: u32,
    uid: u32,
    stat: PidStat,
    cpu_pct: f32,
}

pub struct ProcessTable {
    hz: u64,
    page: u64,
    users: HashMap<u32, String>,
    prev: HashMap<u32, Prev>,
    prev_at: Option<Instant>,
    commands: HashMap<(u32, u64), String>,
}

impl ProcessTable {
    pub fn new() -> Self {
        ProcessTable {
            hz: sys::clock_ticks_per_second(),
            page: sys::page_size(),
            users: parse::passwd(&fs::read_to_string("/etc/passwd").unwrap_or_default()),
            prev: HashMap::new(),
            prev_at: None,
            commands: HashMap::new(),
        }
    }

    pub fn sample(&mut self, req: SampleRequest, gpus: &mut GpuSet) -> Table {
        let now = Instant::now();
        let secs = self
            .prev_at
            .map_or(0.0, |p| now.duration_since(p).as_secs_f64());
        let mut rows = self.read_rows(secs);
        let count = rows.len() as u32;
        rows.sort_by(|a, b| {
            b.cpu_pct
                .total_cmp(&a.cpu_pct)
                .then(b.stat.rss_pages.cmp(&a.stat.rss_pages))
        });
        if req.tier == Tier::Summary {
            rows.truncate(req.top);
        }
        let gpu_use = gpus.process_usage(req.tier);
        let gpu_unreadable = gpu_use.unreadable.len() as u32;
        let mut unreadable: HashSet<u32> = gpu_use.unreadable.clone();
        let uptime_ticks = uptime_ticks(self.hz);
        let procs = rows
            .into_iter()
            .map(|row| {
                let io = (req.tier == Tier::Full).then(|| self.io_rate(row.pid, secs));
                if let Some(None) = io {
                    unreadable.insert(row.pid);
                }
                let mut p = self.build_proc(row, uptime_ticks);
                p.io = io.flatten();
                if let Some(g) = gpu_use.per_pid.get(&p.pid) {
                    p.gpu_pct = Some(g.pct);
                    p.gpu_mem = Some(g.mem);
                }
                p
            })
            .collect();
        self.prev_at = Some(now);
        self.forget_dead();
        Table {
            procs,
            count,
            unreadable: unreadable.len() as u32,
            gpu_unreadable,
        }
    }

    /// Reads every process's `stat` and computes CPU use since the last tick.
    fn read_rows(&mut self, secs: f64) -> Vec<Row> {
        let Ok(dir) = fs::read_dir("/proc") else {
            return Vec::new();
        };
        let mut next = HashMap::with_capacity(self.prev.len());
        let mut rows = Vec::with_capacity(self.prev.len());
        for entry in dir.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            let Some(stat) = fs::read_to_string(entry.path().join("stat"))
                .ok()
                .and_then(|t| parse::pid_stat(&t))
            else {
                continue;
            };
            let uid = entry.metadata().map_or(u32::MAX, |m| m.uid());
            let prev = self.prev.get(&pid).filter(|p| p.start == stat.start);
            let cpu_pct = match prev {
                Some(p) if secs > 0.0 => {
                    (stat.ticks.saturating_sub(p.ticks) as f64 / self.hz as f64 / secs * 100.0)
                        as f32
                }
                _ => 0.0,
            };
            next.insert(
                pid,
                Prev {
                    start: stat.start,
                    ticks: stat.ticks,
                    io: prev.and_then(|p| p.io),
                },
            );
            rows.push(Row {
                pid,
                uid,
                stat,
                cpu_pct,
            });
        }
        self.prev = next;
        rows
    }

    /// Disk bytes per second since the last tick; None when `/proc/<pid>/io` is unreadable.
    fn io_rate(&mut self, pid: u32, secs: f64) -> Option<Rate> {
        let now = parse::pid_io(&fs::read_to_string(format!("/proc/{pid}/io")).ok()?)?;
        let prev = self.prev.get_mut(&pid)?;
        let rate = match prev.io {
            Some((r, w)) if secs > 0.0 => Rate {
                read_bps: (now.0.saturating_sub(r) as f64 / secs) as u64,
                write_bps: (now.1.saturating_sub(w) as f64 / secs) as u64,
            },
            _ => Rate::default(),
        };
        prev.io = Some(now);
        Some(rate)
    }

    fn build_proc(&mut self, row: Row, uptime_ticks: u64) -> Proc {
        let command = self.command(row.pid, &row.stat);
        Proc {
            pid: row.pid,
            ppid: row.stat.ppid,
            user: self
                .users
                .get(&row.uid)
                .cloned()
                .unwrap_or_else(|| row.uid.to_string()),
            name: row.stat.comm.clone(),
            command,
            state: row.stat.state,
            cpu_pct: row.cpu_pct,
            rss: row.stat.rss_pages * self.page,
            start: row.stat.start,
            age_s: uptime_ticks.saturating_sub(row.stat.start) / self.hz,
            ..Proc::default()
        }
    }

    /// The masked command line, read once per process.
    fn command(&mut self, pid: u32, stat: &PidStat) -> String {
        self.commands
            .entry((pid, stat.start))
            .or_insert_with(|| {
                let args =
                    parse::cmdline(&fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default());
                if args.is_empty() {
                    format!("[{}]", stat.comm)
                } else {
                    mask::mask_command(&args)
                }
            })
            .clone()
    }

    fn forget_dead(&mut self) {
        let prev = &self.prev;
        self.commands
            .retain(|(pid, start), _| prev.get(pid).is_some_and(|p| p.start == *start));
    }
}

pub(super) fn uptime_ticks(hz: u64) -> u64 {
    let text = fs::read_to_string("/proc/uptime").unwrap_or_default();
    let secs: f64 = text
        .split_whitespace()
        .next()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.0);
    (secs * hz as f64) as u64
}
