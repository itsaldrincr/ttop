//! Number formatting for narrow terminal cells. Pure.

pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 6] = ["B", "K", "M", "G", "T", "P"];
    let mut v = n as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 || v >= 100.0 {
        format!("{v:.0}{}", UNITS[unit])
    } else {
        format!("{v:.1}{}", UNITS[unit])
    }
}

pub fn rate(bps: u64) -> String {
    format!("{}/s", bytes(bps))
}

pub fn age(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, secs / 3600 % 24, secs / 60 % 60);
    if d > 0 {
        format!("{d}d{h:02}h")
    } else if h > 0 {
        format!("{h}h{m:02}m")
    } else {
        format!("{m}m{:02}s", secs % 60)
    }
}

/// Cuts `s` to `width` characters, marking the cut with `…`.
pub fn clip(s: &str, width: usize) -> String {
    if s.chars().count() <= width {
        return s.to_string();
    }
    let mut out: String = s.chars().take(width.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// `s` cut or padded to `width` characters, flush left.
pub fn left(s: &str, width: usize) -> String {
    format!("{:<width$}", clip(s, width))
}

/// `s` cut or padded to `width` characters, flush right.
pub fn right(s: &str, width: usize) -> String {
    format!("{:>width$}", clip(s, width))
}

const STORE: &str = "/nix/store/";

/// The length of `<32-char hash>-` at the start of `s`, when it is one.
fn store_hash_len(s: &str) -> Option<usize> {
    let hash = s.get(..32)?;
    let hashed =
        hash.bytes().all(|b| b.is_ascii_alphanumeric()) && s.as_bytes().get(32) == Some(&b'-');
    hashed.then_some(33)
}

/// `s` with every `/nix/store/<hash>-` written as `…/`.
pub fn shorten_nix(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(STORE) {
        out.push_str(&rest[..i]);
        let after = &rest[i + STORE.len()..];
        match store_hash_len(after) {
            Some(n) => {
                out.push_str("…/");
                rest = &after[n..];
            }
            None => {
                out.push_str(STORE);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Where the program path ends: after `/<name>` followed by a space, else at the first space.
fn argv0_end(name: &str, command: &str) -> usize {
    let marker = format!("/{name}");
    command
        .match_indices(&marker)
        .map(|(i, _)| i + marker.len())
        .find(|&end| command[end..].is_empty() || command[end..].starts_with(' '))
        .unwrap_or_else(|| command.find(' ').unwrap_or(command.len()))
}

/// A process as (name, arguments). The name is the program's file name when it
/// agrees with the kernel's (possibly cut) name; the arguments drop the program
/// path then, and show nix store hashes as `…/`.
pub fn command_parts(name: &str, command: &str) -> (String, String) {
    let end = argv0_end(name, command);
    let argv0 = &command[..end];
    let base = argv0.rsplit('/').next().unwrap_or(argv0);
    let agrees = !base.is_empty() && (base.starts_with(name) || name.starts_with(base));
    if !agrees {
        let shown = if name.is_empty() { base } else { name };
        return (shown.to_string(), shorten_nix(command));
    }
    let shown = if base.len() > name.len() { base } else { name };
    (shown.to_string(), shorten_nix(command[end..].trim_start()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(bytes(512), "512B");
        assert_eq!(bytes(1536), "1.5K");
        assert_eq!(bytes(300 * 1024 * 1024), "300M");
        assert_eq!(age(59), "0m59s");
        assert_eq!(age(3 * 86400 + 7200), "3d02h");
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(right("7%", 4), "  7%");
        assert_eq!(left("abcdef", 4), "abc…");
    }

    const HASH: &str = "h0wkqzimc67ca88xml3qmsysmclqcpcd";

    #[test]
    fn nix_store_hashes_shorten_to_an_ellipsis() {
        let path = format!("/nix/store/{HASH}-python3-3.14.10/bin/python3 x.py");
        assert_eq!(shorten_nix(&path), "…/python3-3.14.10/bin/python3 x.py");
        assert_eq!(shorten_nix("/nix/store/short-x"), "/nix/store/short-x");
        assert_eq!(shorten_nix("plain"), "plain");
    }

    #[test]
    fn commands_split_into_a_name_and_their_arguments() {
        let nix = format!("/nix/store/{HASH}-tailscale-1.106.4/bin/tailscaled --state=/var");
        assert_eq!(
            command_parts("tailscaled", &nix),
            ("tailscaled".into(), "--state=/var".into())
        );
        let cut = "/usr/lib/systemd/systemd-journald --x";
        assert_eq!(
            command_parts("systemd-journal", cut),
            ("systemd-journald".into(), "--x".into())
        );
        assert_eq!(
            command_parts("steamwebhelper", "/proc/self/exe --type=utility"),
            (
                "steamwebhelper".into(),
                "/proc/self/exe --type=utility".into()
            )
        );
        let mac = "/Applications/A B.app/Contents/MacOS/A B Helper --type=gpu";
        assert_eq!(
            command_parts("A B Helper", mac),
            ("A B Helper".into(), "--type=gpu".into())
        );
        assert_eq!(
            command_parts("kworker/0:1", ""),
            ("kworker/0:1".into(), "".into())
        );
    }
}
