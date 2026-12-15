//! `ttop ps --kill PATTERN`: signal the caller's own matching processes with
//! no prompt, because an agent cannot answer one. Never another user's
//! process, never this command's own tree, and never another `claude`
//! session's work unless `--any-session` or `SHARED_KILL_OK=1`.

use std::process::ExitCode;

use fancy_regex::Regex;
use ttop_core::model::ListedProc;
use ttop_core::sys;

use super::listing::{matches, Tree};
use super::render::cut;

/// Who may be signalled: the caller's uid, outside its own tree, and in its
/// own `claude` session unless `any_session`.
pub struct Scope<'r> {
    pub me: u32,
    pub uid: u32,
    pub rx: &'r Regex,
    pub any_session: bool,
}

/// What to send, to which pattern, and whether other sessions are in reach.
pub struct Order<'a> {
    pub pattern: &'a str,
    pub signal: &'a str,
    pub any_session: bool,
}

/// The processes `scope` allows, by pid.
pub fn targets<'a>(procs: &'a [ListedProc], scope: &Scope) -> Vec<&'a ListedProc> {
    let tree = Tree::new(procs);
    let mut own = tree.ancestors(scope.me);
    own.extend(tree.descendants(scope.me));
    let session = tree.session_of(scope.me);
    let mut out: Vec<&ListedProc> = procs
        .iter()
        .filter(|p| !own.contains(&p.pid) && p.uid == scope.uid)
        .filter(|p| matches(scope.rx, p))
        .filter(|p| scope.any_session || session_allows(session, tree.session_of(p.pid)))
        .collect();
    out.sort_by_key(|p| p.pid);
    out
}

/// The session rule of `procs --kill`: a caller inside a `claude` session
/// reaches only that session's processes; a caller outside any reaches all.
pub fn session_allows(mine: Option<u32>, theirs: Option<u32>) -> bool {
    mine.is_none() || mine == theirs
}

/// Signals and reports; exit 0 when one was signalled, 1 when none matched,
/// 2 for a bad signal or pattern.
pub fn run(procs: &[ListedProc], order: &Order) -> ExitCode {
    let Some(number) = signal_number(order.signal) else {
        eprintln!("ttop ps: no signal {}", order.signal);
        return ExitCode::from(2);
    };
    let Ok(rx) = Regex::new(order.pattern) else {
        eprintln!("ttop ps: {:?} is not a regular expression", order.pattern);
        return ExitCode::from(2);
    };
    let scope = Scope {
        me: std::process::id(),
        uid: sys::euid(),
        rx: &rx,
        any_session: order.any_session || shared_kill_ok(),
    };
    let sent = signal_all(&targets(procs, &scope), (number, order.signal));
    if sent > 0 {
        return ExitCode::SUCCESS;
    }
    println!(
        "ttop ps: no process of this session matches {:?} (this command's own tree is never \
         matched; --any-session reaches other sessions)",
        order.pattern
    );
    ExitCode::from(1)
}

/// `SHARED_KILL_OK=1`, the fleet's older spelling of `--any-session`.
fn shared_kill_ok() -> bool {
    std::env::var("SHARED_KILL_OK").is_ok_and(|v| v == "1")
}

/// Signals each target, prints each one signalled, and counts them. A
/// process that exited or is not ours is skipped.
fn signal_all(targets: &[&ListedProc], (number, name): (i32, &str)) -> usize {
    let shown = name.to_uppercase();
    targets
        .iter()
        .filter(|p| sys::kill(p.pid, number).is_ok())
        .inspect(|p| println!("stopped {} ({shown}): {}", p.pid, cut(&p.command, 160)))
        .count()
}

/// `TERM`, `sigterm` or `SIGTERM`.
pub fn signal_number(name: &str) -> Option<i32> {
    let upper = name.to_uppercase();
    let bare = upper.strip_prefix("SIG").unwrap_or(&upper);
    let n = match bare {
        "HUP" => libc::SIGHUP,
        "INT" => libc::SIGINT,
        "QUIT" => libc::SIGQUIT,
        "ABRT" => libc::SIGABRT,
        "KILL" => libc::SIGKILL,
        "USR1" => libc::SIGUSR1,
        "USR2" => libc::SIGUSR2,
        "ALRM" => libc::SIGALRM,
        "TERM" => libc::SIGTERM,
        "CONT" => libc::SIGCONT,
        "STOP" => libc::SIGSTOP,
        "TSTP" => libc::SIGTSTP,
        "WINCH" => libc::SIGWINCH,
        _ => return None,
    };
    Some(n)
}
