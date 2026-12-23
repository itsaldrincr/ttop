use std::collections::HashSet;

use fancy_regex::Regex;
use ttop_core::model::ListedProc;

use super::kill::{signal_number, targets, Scope};
use super::listing::{kept, matches, Keep, Tree};
use super::render::{age_text, header, json, json_str, line, Row};
use super::{parse, remote_line, sh_quote, Options, RemoteFailure};

fn proc([pid, ppid]: [u32; 2], [comm, command]: [&str; 2]) -> ListedProc {
    ListedProc {
        pid,
        ppid,
        uid: 1000,
        user: "alice".into(),
        state: "S".into(),
        age_s: Some(0),
        comm: comm.into(),
        program: command.split(' ').next().unwrap_or("").into(),
        command: command.into(),
        ..ListedProc::default()
    }
}

/// init 1 -> claude 10 -> bash 20 -> ttop 30 (me), with `grep` 31 beside me
/// in the pipeline, a child 40 of me, `python3` 50 in the same session,
/// another user's 60 and another session's 70.
fn table() -> Vec<ListedProc> {
    let mut other_user = proc([60, 10], ["python3", "python3 marker.py"]);
    other_user.uid = 0;
    vec![
        proc([1, 0], ["systemd", "/sbin/init"]),
        proc([10, 1], ["node", "claude --resume"]),
        proc([20, 10], ["bash", "bash -c ttop ps marker | grep marker"]),
        proc([30, 20], ["ttop", "ttop ps --kill marker"]),
        proc([31, 20], ["grep", "grep marker"]),
        proc([40, 30], ["ssh", "ssh box marker"]),
        proc([50, 20], ["python3", "python3 marker.py --token <masked>"]),
        other_user,
        proc([69, 1], ["claude", "claude"]),
        proc([70, 69], ["python3", "python3 marker.py"]),
    ]
}

fn rx(pattern: &str) -> Regex {
    Regex::new(pattern).expect("test pattern compiles")
}

fn pids(procs: &[&ListedProc]) -> Vec<u32> {
    procs.iter().map(|p| p.pid).collect()
}

#[test]
fn session_is_the_nearest_claude_by_program_or_name() {
    let procs = table();
    let t = Tree::new(&procs);
    assert_eq!(t.session_of(30), Some(10));
    assert_eq!(t.session_of(70), Some(69));
    assert_eq!(t.session_of(10), None);
}

#[test]
fn own_command_is_me_my_later_pipeline_and_the_shells_above() {
    let procs = table();
    assert_eq!(
        Tree::new(&procs).own_command(30),
        HashSet::from([30, 31, 50, 20])
    );
}

#[test]
fn ancestors_and_descendants_include_the_pid() {
    let procs = table();
    let t = Tree::new(&procs);
    assert_eq!(t.ancestors(30), HashSet::from([30, 20, 10, 1]));
    assert_eq!(t.descendants(30), HashSet::from([30, 40]));
}

#[test]
fn a_pattern_matches_masked_arguments_and_never_the_secret() {
    let p = proc([5, 1], ["python3", "python3 x.py --token <masked>"]);
    assert!(matches(&rx("--token <masked>"), &p));
    assert!(!matches(&rx("--token [^<]"), &p));
    assert!(matches(&rx("^python3$"), &p));
}

#[test]
fn a_listing_skips_the_given_pids_and_sorts_by_pid() {
    let mut procs = table();
    procs.reverse();
    let pattern = rx("marker");
    let keep = Keep {
        rx: Some(&pattern),
        skip: HashSet::from([20, 30, 31]),
    };
    assert_eq!(pids(&kept(&procs, &keep)), vec![40, 50, 60, 70]);
    let all = Keep {
        rx: None,
        skip: HashSet::new(),
    };
    assert_eq!(kept(&procs, &all).len(), procs.len());
}

#[test]
fn kill_targets_only_my_uid_my_session_and_never_my_tree() {
    let procs = table();
    let pattern = rx("marker");
    let mut scope = Scope {
        me: 30,
        uid: 1000,
        rx: &pattern,
        any_session: false,
    };
    assert_eq!(pids(&targets(&procs, &scope)), vec![31, 50]);
    scope.any_session = true;
    assert_eq!(pids(&targets(&procs, &scope)), vec![31, 50, 70]);
}

/// `table()` with the caller's `claude` replaced by `program`.
fn table_under(program: &str) -> Vec<ListedProc> {
    let mut procs = table();
    procs[1] = proc([10, 1], ["node", program]);
    procs
}

fn killed_by_marker(procs: &[ListedProc]) -> Vec<u32> {
    let pattern = rx("marker");
    let scope = Scope {
        me: 30,
        uid: 1000,
        rx: &pattern,
        any_session: false,
    };
    pids(&targets(procs, &scope))
}

#[test]
fn kill_in_a_codex_or_agy_session_reaches_only_that_session() {
    assert_eq!(killed_by_marker(&table_under("codex resume")), vec![31, 50]);
    assert_eq!(killed_by_marker(&table_under("agy")), vec![31, 50]);
}

#[test]
fn kill_outside_a_session_reaches_no_sessions_process() {
    assert_eq!(killed_by_marker(&table_under("-zsh")), vec![31, 50]);
}

#[test]
fn a_session_does_not_reach_the_one_it_started() {
    let mut procs = table();
    procs.push(proc([80, 20], ["codex", "codex exec marker"]));
    procs.push(proc([81, 80], ["python3", "python3 marker.py"]));
    assert_eq!(killed_by_marker(&procs), vec![31, 50, 80]);
}

#[test]
fn signal_names_parse_with_or_without_sig() {
    assert_eq!(signal_number("TERM"), Some(libc::SIGTERM));
    assert_eq!(signal_number("sigkill"), Some(libc::SIGKILL));
    assert_eq!(signal_number("NOPE"), None);
}

#[test]
fn columns_match_procs() {
    assert_eq!(
        header(),
        "    PID    PPID USER           AGE S  WAIT               SESSION  COMMAND"
    );
    let mut p = proc([4242, 1], ["sleep", "sleep 30"]);
    p.user = "a-very-long-user".into();
    p.state = "Ss".into();
    p.wait = "hrtimer_nanosleep_restart".into();
    p.age_s = Some(3 * 86_400 + 4 * 3600);
    let row = Row {
        proc: &p,
        session: Some(10),
    };
    assert_eq!(
        line(&row),
        "   4242       1 a-very-lon   3d04h Ss hrtimer_nanosleep_      10  sleep 30"
    );
    let none = Row {
        proc: &p,
        session: None,
    };
    assert!(line(&none).contains("      -  sleep 30"));
}

#[test]
fn ages_read_as_procs_writes_them() {
    assert_eq!(age_text(None), "-");
    assert_eq!(age_text(Some(0)), "0m00s");
    assert_eq!(age_text(Some(65)), "1m05s");
    assert_eq!(age_text(Some(2 * 3600 + 5 * 60)), "2h05m");
    assert_eq!(age_text(Some(86_400 + 3600)), "1d01h");
}

#[test]
fn json_has_procs_keys_in_order_with_its_spacing() {
    let p = proc([7, 1], ["sleep", "sleep \"30\" é"]);
    let row = Row {
        proc: &p,
        session: None,
    };
    assert_eq!(
        json(&row),
        "{\"pid\": 7, \"ppid\": 1, \"user\": \"alice\", \"age\": \"0m00s\", \"state\": \"S\", \
         \"wait\": \"\", \"session_claude_pid\": null, \"comm\": \"sleep\", \
         \"command\": \"sleep \\\"30\\\" \\u00e9\"}"
    );
    let v: serde_json::Value = serde_json::from_str(&json(&row)).expect("valid JSON");
    let keys: Vec<&str> = v
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys.len(), 9);
}

#[test]
fn json_strings_escape_as_python_does() {
    assert_eq!(json_str("a\tb\u{1}\u{7f}"), "\"a\\tb\\u0001\\u007f\"");
    assert_eq!(json_str("😀"), "\"\\ud83d\\ude00\"");
}

#[test]
fn options_parse_as_procs_reads_them() {
    let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
    let o = parse(&args("--kill marker --signal KILL --any-session")).expect("parses");
    assert!(o.kill && o.any_session && o.signal == "KILL");
    assert_eq!(o.pattern.as_deref(), Some("marker"));
    let o = parse(&args("--box=b --json -- --token")).expect("parses");
    assert_eq!(o.target.as_deref(), Some("b"));
    assert_eq!(o.pattern.as_deref(), Some("--token"));
    assert!(parse(&args("--nope")).is_err());
    assert!(parse(&args("a b")).is_err());
    assert_eq!(parse(&[]).expect("parses"), Options::default());
}

#[test]
fn the_remote_line_passes_the_flags_through_quoted() {
    let o = Options {
        pattern: Some("it's".into()),
        json: true,
        kill: true,
        target: Some("b".into()),
        ..Options::default()
    };
    let line = remote_line("ttop", &o);
    assert!(line.starts_with("ttop ps --print-token-prefixes >/dev/null 2>&1 || "));
    assert!(line.ends_with("; exec ttop ps --json --kill --signal TERM -- 'it'\"'\"'s'"));
    assert_eq!(sh_quote("sshd"), "sshd");
    assert_eq!(sh_quote(""), "''");
}

#[test]
fn a_remote_without_ttop_or_without_ps_says_how_to_recover() {
    let f = RemoteFailure {
        target: "nas",
        program: "ttop",
    };
    let (msg, code) = f.explain(97).expect("explained");
    assert_eq!(code, 2);
    assert!(msg.contains("ttop on nas has no `ps`") && msg.contains("install this release"));
    assert!(f
        .explain(96)
        .expect("explained")
        .0
        .contains("nas has no ttop"));
    assert_eq!(f.explain(255).expect("explained").1, 255);
    assert_eq!(f.explain(0), None);
    assert_eq!(f.explain(1), None);
}
