//! Sorting and filtering a process table for display. Pure functions.

use crate::model::Proc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SortKey {
    #[default]
    Cpu,
    Memory,
    Io,
    Gpu,
    Pid,
    Name,
}

impl SortKey {
    pub fn label(self) -> &'static str {
        match self {
            SortKey::Cpu => "cpu",
            SortKey::Memory => "mem",
            SortKey::Io => "io",
            SortKey::Gpu => "gpu",
            SortKey::Pid => "pid",
            SortKey::Name => "name",
        }
    }
}

fn io_total(p: &Proc) -> u64 {
    p.io.map_or(0, |r| r.read_bps + r.write_bps)
}

/// The processes that match `filter` (case-insensitive, over user, name and
/// command), sorted by `key`: largest first, except PID and name ascending.
pub fn arrange<'a>(procs: &'a [Proc], query: &ViewQuery) -> Vec<&'a Proc> {
    let needle = query.filter.to_lowercase();
    let mut out: Vec<&Proc> = procs
        .iter()
        .filter(|p| {
            needle.is_empty()
                || p.command.to_lowercase().contains(&needle)
                || p.user.to_lowercase().contains(&needle)
                || p.name.to_lowercase().contains(&needle)
        })
        .collect();
    out.sort_by(|a, b| match query.key {
        SortKey::Cpu => b.cpu_pct.total_cmp(&a.cpu_pct),
        SortKey::Memory => b.rss.cmp(&a.rss),
        SortKey::Io => io_total(b).cmp(&io_total(a)),
        SortKey::Gpu => b
            .gpu_pct
            .unwrap_or(-1.0)
            .total_cmp(&a.gpu_pct.unwrap_or(-1.0))
            .then(b.gpu_mem.cmp(&a.gpu_mem)),
        SortKey::Pid => a.pid.cmp(&b.pid),
        SortKey::Name => a.name.cmp(&b.name),
    });
    out
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewQuery {
    pub key: SortKey,
    pub filter: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, name: &str, cpu: f32, rss: u64) -> Proc {
        Proc {
            pid,
            name: name.into(),
            command: format!("/bin/{name} --x"),
            user: "alice".into(),
            cpu_pct: cpu,
            rss,
            ..Proc::default()
        }
    }

    #[test]
    fn sorts_and_filters() {
        let procs = [
            p(1, "init", 0.1, 10),
            p(2, "cargo", 90.0, 5),
            p(3, "python3", 5.0, 900),
        ];
        let q = |key, filter: &str| ViewQuery {
            key,
            filter: filter.into(),
        };
        let pids = |v: Vec<&Proc>| v.iter().map(|p| p.pid).collect::<Vec<_>>();
        assert_eq!(pids(arrange(&procs, &q(SortKey::Cpu, ""))), [2, 3, 1]);
        assert_eq!(pids(arrange(&procs, &q(SortKey::Memory, ""))), [3, 1, 2]);
        assert_eq!(pids(arrange(&procs, &q(SortKey::Pid, "PY"))), [3]);
        assert_eq!(arrange(&procs, &q(SortKey::Cpu, "alice")).len(), 3);
    }
}
