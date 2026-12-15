//! How `ttop ps` prints a process: the column layout and the JSON line of
//! `procs`, byte for byte, so scripts written against it keep working.

use ttop_core::model::ListedProc;

/// One listed process and the pid of its session's `claude`, if any.
pub struct Row<'a> {
    pub proc: &'a ListedProc,
    pub session: Option<u32>,
}

pub fn header() -> String {
    format!(
        "{:>7} {:>7} {:<10} {:>7} {:<2} {:<18} {:>7}  COMMAND",
        "PID", "PPID", "USER", "AGE", "S", "WAIT", "SESSION"
    )
}

pub fn line(row: &Row) -> String {
    let p = row.proc;
    let session = row
        .session
        .map_or_else(|| "-".to_string(), |s| s.to_string());
    format!(
        "{:>7} {:>7} {:<10} {:>7} {:<2} {:<18} {:>7}  {}",
        p.pid,
        p.ppid,
        cut(&p.user, 10),
        age_text(p.age_s),
        cut(&p.state, 2),
        cut(&p.wait, 18),
        session,
        cut(&p.command, 200)
    )
}

/// One JSON object, with the keys, key order and spacing of `procs --json`.
pub fn json(row: &Row) -> String {
    let p = row.proc;
    let session = row
        .session
        .map_or_else(|| "null".to_string(), |s| s.to_string());
    format!(
        "{{\"pid\": {}, \"ppid\": {}, \"user\": {}, \"age\": {}, \"state\": {}, \"wait\": {}, \
         \"session_claude_pid\": {}, \"comm\": {}, \"command\": {}}}",
        p.pid,
        p.ppid,
        json_str(&p.user),
        json_str(&age_text(p.age_s)),
        json_str(&p.state),
        json_str(&p.wait),
        session,
        json_str(&p.comm),
        json_str(&p.command)
    )
}

/// `3d04h`, `2h05m` or `7m09s`; `-` when the start time is unknown.
pub fn age_text(secs: Option<u64>) -> String {
    let Some(secs) = secs else {
        return "-".into();
    };
    let (d, rest) = (secs / 86_400, secs % 86_400);
    let (h, rest) = (rest / 3600, rest % 3600);
    let (m, s) = (rest / 60, rest % 60);
    if d > 0 {
        format!("{d}d{h:02}h")
    } else if h > 0 {
        format!("{h}h{m:02}m")
    } else {
        format!("{m}m{s:02}s")
    }
}

/// The first `n` characters.
pub fn cut(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

/// A JSON string as Python's `json.dumps` writes it: ASCII only, other
/// characters as lowercase `\uXXXX` UTF-16 escapes.
pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
    out
}
