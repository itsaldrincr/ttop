//! Credential masking for process command lines.
//!
//! A port of the `mask_args` rules of `procs`, the author's process lister,
//! with its longer list of token prefixes, so a command line masks the same in
//! both. `tests/mask_parity.rs` checks the port against that tool's output.
//! When a pattern cannot finish (fancy-regex's backtrack limit), the whole
//! argument is masked: an unreadable argument beats a leaked token.

use std::borrow::Cow;
use std::sync::LazyLock;

use fancy_regex::{Captures, Regex};

pub const MASK: &str = "<masked>";

const CRED_WORDS: &str = r"(token|secret|password|passwd|api[_-]?key|apikey|auth|credential|private[_-]?key|session[_-]?key)";

/// The prefixed-token pattern of `procs`, which reads it from the author's
/// secret-read hook, character for character.
pub const TOKEN_PREFIX: &str = concat!(
    r"\b((ghp_|gho_|ghu_|ghs_|ghr_|github_pat_|glpat-|xox[bpsa]-|",
    r"AIza|npm_|dop_v1_|hvs\.|tskey-)[A-Za-z0-9_.-]{16,}|sk-ant-[A-Za-z0-9_-]{80,}",
    r"|AKIA[0-9A-Z]{16}|ASIA[0-9A-Z]{16}",
    r"|ya29\.[A-Za-z0-9_-]{20,}|1//0[A-Za-z0-9_-]{20,})",
    r"|(?<![0-9])[0-9]{8,10}:[A-Za-z0-9_-]{35}(?![A-Za-z0-9_-])",
);

/// The literal start of each token `TOKEN_PREFIX` masks, `xox[bpsa]-` spelled
/// out, in pattern order. A Telegram bot token has no prefix, so it is not
/// here. `ttop ps --print-token-prefixes` prints them, one per line.
pub const TOKEN_PREFIXES: [&str; 21] = [
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxs-",
    "xoxa-",
    "AIza",
    "npm_",
    "dop_v1_",
    "hvs.",
    "tskey-",
    "sk-ant-",
    "AKIA",
    "ASIA",
    "ya29.",
    "1//0",
];

/// Python's `$` without MULTILINE: the end, or just before a final newline.
const PY_END: &str = r"(?=\n?\z)";

const LONG_RANDOM: &str = r"(?<![\w/.-])(?=[A-Za-z0-9+/_=-]*[A-Z])(?=[A-Za-z0-9+/_=-]*[a-z])(?=[A-Za-z0-9+/_=-]*[0-9])[A-Za-z0-9+/_=-]{32,}(?![\w/.-])";

/// What a rule keeps of its match: capture group 1 then the mask, that plus
/// `@`, or nothing but the mask.
#[derive(Clone, Copy)]
enum Keep {
    Group,
    GroupAt,
    Nothing,
}

struct Rule {
    re: Regex,
    keep: Keep,
}

impl Rule {
    fn new(pattern: &str, keep: Keep) -> Self {
        // Constant patterns: `rules_compile` in the tests proves each one builds.
        let re = Regex::new(pattern)
            .unwrap_or_else(|e| panic!("mask pattern {pattern:?} must compile: {e}"));
        Rule { re, keep }
    }

    /// The text with every match replaced, or None when the pattern could not finish.
    fn apply(&self, text: &str) -> Option<String> {
        let keep = self.keep;
        let rep = move |c: &Captures<'_, str>| {
            let head = c.get(1).map_or("", |m| m.as_str());
            match keep {
                Keep::Group => format!("{head}{MASK}"),
                Keep::GroupAt => format!("{head}{MASK}@"),
                Keep::Nothing => MASK.to_string(),
            }
        };
        self.re.try_replacen(text, 0, rep).ok().map(Cow::into_owned)
    }
}

struct Rules {
    flag_value: Regex,
    /// Applied in this order, as `procs` applies them.
    rewrites: [Rule; 6],
}

static RULES: LazyLock<Rules> = LazyLock::new(|| Rules {
    flag_value: Rule::new(
        &format!(r"(?i)^--?[\w-]*{CRED_WORDS}[\w-]*{PY_END}"),
        Keep::Nothing,
    )
    .re,
    rewrites: [
        Rule::new(
            &format!(r"(?i)^(--?[\w-]*{CRED_WORDS}[\w-]*=).+{PY_END}"),
            Keep::Group,
        ),
        Rule::new(
            &format!(r"(?i)\b([\w.-]*{CRED_WORDS}[\w.-]*=)[^\s&;]+"),
            Keep::Group,
        ),
        Rule::new(
            r"(?i)(authorization:\s*(bearer|basic|token)\s+)\S+",
            Keep::Group,
        ),
        Rule::new(r"(\w+://[^/\s:@]+:)[^@\s/]+@", Keep::GroupAt),
        Rule::new(TOKEN_PREFIX, Keep::Nothing),
        Rule::new(LONG_RANDOM, Keep::Nothing),
    ],
});

/// Masks credential-looking arguments, one output per input argument.
pub fn mask_args<S: AsRef<str>>(args: &[S]) -> Vec<String> {
    let rules = &*RULES;
    let mut out = Vec::with_capacity(args.len());
    let mut hide_next = false;
    for arg in args {
        let arg = arg.as_ref();
        if hide_next {
            out.push(MASK.to_string());
            hide_next = false;
            continue;
        }
        if rules.flag_value.is_match(arg).unwrap_or(false) {
            out.push(arg.to_string());
            hide_next = true;
            continue;
        }
        out.push(mask_one(rules, arg).unwrap_or_else(|| MASK.to_string()));
    }
    out
}

/// The masked command line, arguments joined by spaces as `procs` prints it.
pub fn mask_command<S: AsRef<str>>(args: &[S]) -> String {
    mask_args(args).join(" ")
}

fn mask_one(rules: &Rules, arg: &str) -> Option<String> {
    rules
        .rewrites
        .iter()
        .try_fold(arg.to_string(), |s, rule| rule.apply(&s))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masked(args: &[&str]) -> String {
        mask_command(args)
    }

    #[test]
    fn rules_compile() {
        LazyLock::force(&RULES);
    }

    #[test]
    fn flag_then_value_hides_the_value() {
        assert_eq!(
            masked(&["cmux", "--auth-token", "abc", "next"]),
            "cmux --auth-token <masked> next"
        );
    }

    #[test]
    fn flag_equals_and_key_equals() {
        assert_eq!(masked(&["x", "--api-key=hunter2"]), "x --api-key=<masked>");
        assert_eq!(
            masked(&["env", "API_TOKEN=abc123", "x"]),
            "env API_TOKEN=<masked> x"
        );
    }

    #[test]
    fn a_flag_ending_in_a_newline_still_hides_its_value() {
        assert_eq!(
            masked(&["x", "--token\n", "hunter2"]),
            "x --token\n <masked>"
        );
        assert_eq!(masked(&["x", "--token=ab\n"]), "x --token=<masked>\n");
    }

    #[test]
    fn every_listed_prefix_is_in_the_pattern_and_masks() {
        // Upper case and digits only, so the long-random rule cannot mask it instead.
        let body = "A1".repeat(45);
        for prefix in TOKEN_PREFIXES {
            let literal = prefix.replace('.', r"\.");
            let in_class = prefix.starts_with("xox") && TOKEN_PREFIX.contains("xox[bpsa]-");
            assert!(
                TOKEN_PREFIX.contains(&literal) || in_class,
                "{prefix} is not in TOKEN_PREFIX"
            );
            let token = format!("{prefix}{body}");
            let out = masked(&["x", &token]);
            assert!(out.starts_with("x <masked>"), "{prefix}: {out}");
        }
    }

    #[test]
    fn the_pattern_has_no_prefix_the_list_lacks() {
        let alternatives = TOKEN_PREFIX
            .split(['|', '(', ')'])
            .filter(|a| a.starts_with(|c: char| c.is_ascii_alphanumeric()))
            .count();
        // 13 in the first group (xox[bpsa]- is one of them), then sk-ant-,
        // AKIA, ASIA, ya29. and 1//0; the list spells xox out as four.
        assert_eq!(alternatives, 18);
        assert_eq!(TOKEN_PREFIXES.len(), alternatives + 3);
    }

    #[test]
    fn header_and_url_userinfo() {
        assert_eq!(
            masked(&["curl", "-H", "Authorization: Bearer abc.def"]),
            "curl -H Authorization: Bearer <masked>"
        );
        assert_eq!(
            masked(&["git", "https://u:pw@host/r"]),
            "git https://u:<masked>@host/r"
        );
    }

    #[test]
    fn prefixed_tokens() {
        let gh = format!("ghp_{}", "a1B2".repeat(9));
        assert_eq!(masked(&["x", &gh]), "x <masked>");
        let tg = format!("123456789:{}", "A".repeat(35));
        assert_eq!(
            masked(&["x", &format!("https://api.telegram.org/bot{tg}/send")]),
            "x https://api.telegram.org/bot<masked>/send"
        );
    }

    #[test]
    fn long_random_masked_but_hex_and_paths_kept() {
        let random = "aB3".repeat(12);
        assert_eq!(masked(&["x", &random]), "x <masked>");
        let sha = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            masked(&["git", "checkout", sha]),
            format!("git checkout {sha}")
        );
        // procs masks a store path with a random-looking hash too; parity over taste.
        let path = format!("/nix/store/{random}-thing");
        assert_eq!(masked(&[path.as_str()]), MASK);
        assert_eq!(
            masked(&["/usr/bin/python3", "train.py"]),
            "/usr/bin/python3 train.py"
        );
    }
}
