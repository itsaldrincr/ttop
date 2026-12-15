//! Every process for `ttop ps`, from one pass over `/proc/<pid>/{stat,cmdline,wchan}`.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use super::parse;
use super::procs::uptime_ticks;
use crate::collect::file_name;
use crate::mask;
use crate::model::ListedProc;
use crate::sys;

struct Clock {
    hz: u64,
    now_ticks: u64,
}

pub fn list_processes() -> Vec<ListedProc> {
    let users = parse::passwd(&fs::read_to_string("/etc/passwd").unwrap_or_default());
    let hz = sys::clock_ticks_per_second();
    let clock = Clock {
        hz,
        now_ticks: uptime_ticks(hz),
    };
    let Ok(dir) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter_map(|pid| read_one(pid, &clock))
        .map(|p| with_user(p, &users))
        .collect()
}

/// One process, or None when it exited mid-read.
fn read_one(pid: u32, clock: &Clock) -> Option<ListedProc> {
    let dir = Path::new("/proc").join(pid.to_string());
    let stat = parse::pid_stat(&fs::read_to_string(dir.join("stat")).ok()?)?;
    let uid = fs::metadata(&dir).ok()?.uid();
    let mut args = parse::cmdline(&fs::read(dir.join("cmdline")).ok()?);
    if args.is_empty() {
        args.push(format!("[{}]", stat.comm));
    }
    Some(ListedProc {
        pid,
        ppid: stat.ppid,
        uid,
        state: stat.state.to_string(),
        age_s: Some(clock.now_ticks.saturating_sub(stat.start) / clock.hz),
        wait: wchan(&dir),
        program: file_name(&args[0]),
        command: mask::mask_command(&args),
        comm: stat.comm,
        user: String::new(),
    })
}

fn with_user(mut p: ListedProc, users: &HashMap<u32, String>) -> ListedProc {
    p.user = users
        .get(&p.uid)
        .cloned()
        .unwrap_or_else(|| p.uid.to_string());
    p
}

/// `wchan`, blank when unreadable or when the process is running (`0`).
fn wchan(dir: &Path) -> String {
    let text = fs::read_to_string(dir.join("wchan")).unwrap_or_default();
    match text.trim() {
        "0" => String::new(),
        w => w.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_this_process_with_its_arguments() {
        let me = std::process::id();
        let all = list_processes();
        let p = all
            .iter()
            .find(|p| p.pid == me)
            .expect("own process listed");
        assert_eq!(p.uid, sys::euid());
        assert!(!p.command.is_empty());
        assert!(all.iter().any(|q| q.pid == p.ppid));
    }
}
