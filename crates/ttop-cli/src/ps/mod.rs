//! `ttop ps`: the process listing agents need, without printing a token.
//! A drop-in for `procs`: the same columns, JSON keys, `--box` and `--kill`.

mod kill;
mod listing;
mod render;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

use fancy_regex::Regex;
use ttop_core::collect;
use ttop_core::mask;
use ttop_core::model::ListedProc;
use ttop_core::sys;
use ttop_transport::link::ssh_to;

use crate::config::Config;
use listing::{Keep, Tree};
use render::Row;

const USAGE: &str = "\
usage: ttop ps [PATTERN]            every process, or those whose command or masked
                                    arguments match PATTERN (a regular expression)
       ttop ps --json [PATTERN]     one JSON object per line, for a program
       ttop ps --box BOX [...]      the same on another machine, over ssh
       ttop ps --kill PATTERN [--signal NAME] [--any-session]
                                    signal your own matching processes (default
                                    TERM), no prompt: never this command's own
                                    tree, and only those of the agent session it
                                    runs in, or of none, unless --any-session

Columns: PID, PPID, USER, AGE, S (state), WAIT (the kernel function a sleeping
process waits in, Linux only), SESSION (the pid of the nearest `claude`
ancestor), and the command with credential-looking arguments masked.";

/// What `ttop ps` was asked to do.
#[derive(Debug, PartialEq)]
pub struct Options {
    pub pattern: Option<String>,
    pub json: bool,
    pub kill: bool,
    pub any_session: bool,
    pub signal: String,
    pub target: Option<String>,
    pub print_prefixes: bool,
    pub help: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            pattern: None,
            json: false,
            kill: false,
            any_session: false,
            signal: "TERM".into(),
            target: None,
            print_prefixes: false,
            help: false,
        }
    }
}

pub fn run(args: &[String]) -> ExitCode {
    sys::default_sigpipe();
    let opts = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("ttop ps: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if opts.help {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if opts.print_prefixes {
        for prefix in mask::TOKEN_PREFIXES {
            println!("{prefix}");
        }
        return ExitCode::SUCCESS;
    }
    match &opts.target {
        Some(target) => remote(target, &opts),
        None => local(&opts),
    }
}

fn local(opts: &Options) -> ExitCode {
    if opts.kill {
        let Some(pattern) = &opts.pattern else {
            eprintln!("ttop ps --kill needs a PATTERN: it never stops everything");
            return ExitCode::from(2);
        };
        let order = kill::Order {
            pattern,
            signal: &opts.signal,
            any_session: opts.any_session,
        };
        return kill::run(&collect::list_processes(), &order);
    }
    let rx = match opts.pattern.as_deref().map(Regex::new).transpose() {
        Ok(rx) => rx,
        Err(e) => {
            eprintln!("ttop ps: PATTERN is not a regular expression: {e}");
            return ExitCode::from(2);
        }
    };
    let procs = collect::list_processes();
    let lines = listing_lines(&procs, (rx.as_ref(), opts.json));
    if let Err(e) = write_lines(&lines) {
        eprintln!("ttop ps: cannot write the listing: {e}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

/// The lines a listing prints: a header unless JSON, then one per process.
pub fn listing_lines(procs: &[ListedProc], (rx, json): (Option<&Regex>, bool)) -> Vec<String> {
    let tree = Tree::new(procs);
    let me = std::process::id();
    let skip = match rx {
        Some(_) => tree.own_command(me),
        None => HashSet::from([me]),
    };
    let kept = listing::kept(procs, &Keep { rx, skip });
    let header = (!json).then(render::header);
    let rows = kept.into_iter().map(|p| {
        let row = Row {
            proc: p,
            session: tree.session_of(p.pid),
        };
        if json {
            render::json(&row)
        } else {
            render::line(&row)
        }
    });
    header.into_iter().chain(rows).collect()
}

fn write_lines(lines: &[String]) -> io::Result<()> {
    let mut out = BufWriter::new(io::stdout().lock());
    for l in lines {
        writeln!(out, "{l}")?;
    }
    out.flush()
}

/// Runs `ttop ps` with the same options on `target`, and exits as ssh does.
fn remote(target: &str, opts: &Options) -> ExitCode {
    let program = Config::load(None)
        .map(|c| c.remote_command().program)
        .unwrap_or_else(|_| "ttop".into());
    let code = match ssh_to(target, &remote_line(&program, opts)).status() {
        Ok(status) => status.code().unwrap_or(255),
        Err(e) => {
            eprintln!("ttop ps: cannot run ssh: {e}; install OpenSSH or put ssh on PATH");
            return ExitCode::from(2);
        }
    };
    let failure = RemoteFailure {
        target,
        program: &program,
    };
    match failure.explain(code) {
        Some((message, exit)) => {
            eprintln!("ttop ps: {message}");
            ExitCode::from(exit)
        }
        None => ExitCode::from(code as u8),
    }
}

/// The exit codes the remote line uses when `ttop ps` cannot run there.
const NO_TTOP: i32 = 96;
const NO_PS: i32 = 97;

/// What went wrong on the other machine, for an exit code the remote line set.
pub struct RemoteFailure<'a> {
    pub target: &'a str,
    pub program: &'a str,
}

impl RemoteFailure<'_> {
    /// The message and exit code for `code`, or None when `ttop ps` ran there.
    pub fn explain(&self, code: i32) -> Option<(String, u8)> {
        let (target, program) = (self.target, self.program);
        match code {
            NO_TTOP => Some((
                format!("{target} has no {program}; install ttop there, or set probe.remote_command to its path"),
                2,
            )),
            NO_PS => Some((
                format!("{program} on {target} has no `ps` (an older release); install this release there, then run again"),
                2,
            )),
            255 => Some((
                format!("ssh to {target} failed (its message is above); check that `ssh {target} true` works"),
                255,
            )),
            _ => None,
        }
    }
}

/// The shell line the other machine runs.
pub fn remote_line(program: &str, opts: &Options) -> String {
    let mut words = vec!["ps".to_string()];
    if opts.json {
        words.push("--json".into());
    }
    if opts.kill {
        words.extend(["--kill".into(), "--signal".into(), opts.signal.clone()]);
    }
    if opts.any_session {
        words.push("--any-session".into());
    }
    if let Some(p) = &opts.pattern {
        words.extend(["--".into(), p.clone()]);
    }
    let quoted: Vec<String> = words.iter().map(|w| sh_quote(w)).collect();
    // An older ttop reads `ps` as the monitor's own arguments, and with none
    // starts the full-screen monitor, so ask a question only this release
    // answers first.
    format!(
        "{program} ps --print-token-prefixes >/dev/null 2>&1 || \
         {{ [ $? = 127 ] && exit {NO_TTOP}; exit {NO_PS}; }}; exec {program} {}",
        quoted.join(" ")
    )
}

/// A word the shell reads back unchanged, as Python's `shlex.quote` writes it.
pub fn sh_quote(word: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "@%+=:,./_-".contains(c);
    if !word.is_empty() && word.chars().all(safe) {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', "'\"'\"'"))
}

pub fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => o.json = true,
            "--kill" => o.kill = true,
            "--any-session" => o.any_session = true,
            "--print-token-prefixes" => o.print_prefixes = true,
            "-h" | "--help" => o.help = true,
            "--signal" => o.signal = value_of(it.next(), a)?,
            "--box" => o.target = Some(value_of(it.next(), a)?),
            "--" => {
                for p in it.by_ref() {
                    o.set_pattern(p)?;
                }
            }
            s => o.take(s)?,
        }
    }
    Ok(o)
}

fn value_of(next: Option<&String>, flag: &str) -> Result<String, String> {
    next.cloned().ok_or_else(|| format!("{flag} needs a value"))
}

impl Options {
    /// `--signal=NAME`, `--box=BOX`, or the pattern.
    fn take(&mut self, arg: &str) -> Result<(), String> {
        if let Some(v) = arg.strip_prefix("--signal=") {
            self.signal = v.to_string();
        } else if let Some(v) = arg.strip_prefix("--box=") {
            self.target = Some(v.to_string());
        } else if arg.starts_with('-') && arg.len() > 1 {
            return Err(format!("no option {arg}"));
        } else {
            self.set_pattern(arg)?;
        }
        Ok(())
    }

    fn set_pattern(&mut self, p: &str) -> Result<(), String> {
        if self.pattern.is_some() {
            return Err(format!("one PATTERN only; got another, {p:?}"));
        }
        self.pattern = Some(p.to_string());
        Ok(())
    }
}
