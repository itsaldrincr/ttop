//! Which processes `ttop ps` lists: the process tree, sessions, and the
//! command line a listing runs in, as pure functions over one reading.

use std::collections::{HashMap, HashSet};

use fancy_regex::Regex;
use ttop_core::model::ListedProc;

const SHELLS: [&str; 6] = ["sh", "bash", "zsh", "dash", "ksh", "fish"];

/// The programs an agent session runs as.
const AGENTS: [&str; 3] = ["claude", "codex", "agy"];

/// How far up a session search climbs before it gives up.
const MAX_DEPTH: usize = 64;

/// One reading of the process table, indexed by pid and by parent.
pub struct Tree<'a> {
    by_pid: HashMap<u32, &'a ListedProc>,
    children: HashMap<u32, Vec<u32>>,
}

impl<'a> Tree<'a> {
    pub fn new(procs: &'a [ListedProc]) -> Self {
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        for p in procs {
            children.entry(p.ppid).or_default().push(p.pid);
        }
        Tree {
            by_pid: procs.iter().map(|p| (p.pid, p)).collect(),
            children,
        }
    }

    /// The pid of the nearest ancestor that is `claude`, by name or by program.
    pub fn session_of(&self, pid: u32) -> Option<u32> {
        self.nearest(pid, &["claude"])
    }

    /// The pid of the nearest ancestor that is an agent session of any kind.
    pub fn agent_of(&self, pid: u32) -> Option<u32> {
        self.nearest(pid, &AGENTS)
    }

    fn nearest(&self, pid: u32, programs: &[&str]) -> Option<u32> {
        let mut p = self.by_pid.get(&pid)?;
        for _ in 0..MAX_DEPTH {
            p = self.by_pid.get(&p.ppid)?;
            if programs.contains(&p.comm.as_str()) || programs.contains(&p.program.as_str()) {
                return Some(p.pid);
            }
        }
        None
    }

    /// `pid` and every process above it.
    pub fn ancestors(&self, pid: u32) -> HashSet<u32> {
        let mut out = HashSet::new();
        let mut next = self.by_pid.get(&pid);
        while let Some(p) = next.filter(|p| out.insert(p.pid)) {
            next = self.by_pid.get(&p.ppid);
        }
        out
    }

    /// `pid` and every process below it.
    pub fn descendants(&self, pid: u32) -> HashSet<u32> {
        let mut out = HashSet::from([pid]);
        let mut todo = vec![pid];
        while let Some(p) = todo.pop() {
            for &c in self.children.get(&p).into_iter().flatten() {
                if out.insert(c) {
                    todo.push(c);
                }
            }
        }
        out
    }

    /// The command line this listing runs in: `me`, the pipeline members its
    /// shell forked after it, and the shells above it. Their arguments hold
    /// the pattern, so `until ttop ps X | grep -q X` would match itself.
    pub fn own_command(&self, me: u32) -> HashSet<u32> {
        let parent = self.by_pid.get(&me).map(|p| p.ppid);
        let mut out: HashSet<u32> = self
            .by_pid
            .values()
            .filter(|p| Some(p.ppid) == parent && p.pid > me)
            .map(|p| p.pid)
            .collect();
        out.insert(me);
        let mut next = parent.and_then(|pp| self.by_pid.get(&pp));
        while let Some(p) = next.filter(|p| is_shell(&p.comm) && out.insert(p.pid)) {
            next = self.by_pid.get(&p.ppid);
        }
        out
    }
}

/// A login shell's `comm` starts with `-`.
fn is_shell(comm: &str) -> bool {
    SHELLS.contains(&comm.trim_start_matches('-'))
}

/// True when the pattern matches the masked command line or the process name.
/// A match the regex engine cannot finish counts as no match.
pub fn matches(rx: &Regex, p: &ListedProc) -> bool {
    rx.is_match(&p.command).unwrap_or(false) || rx.is_match(&p.comm).unwrap_or(false)
}

/// What a listing keeps: processes outside `skip` that match `rx`, if any.
pub struct Keep<'r> {
    pub rx: Option<&'r Regex>,
    pub skip: HashSet<u32>,
}

/// The processes a listing prints, by pid.
pub fn kept<'a>(procs: &'a [ListedProc], keep: &Keep) -> Vec<&'a ListedProc> {
    let mut out: Vec<&ListedProc> = procs
        .iter()
        .filter(|p| !keep.skip.contains(&p.pid))
        .filter(|p| keep.rx.is_none_or(|rx| matches(rx, p)))
        .collect();
    out.sort_by_key(|p| p.pid);
    out
}
