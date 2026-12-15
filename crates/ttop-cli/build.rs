//! Embeds the commit ttop was built from, for `ttop --version`: `GIT_SHA` when
//! the build passes it (a container build has no .git), else `git rev-parse`.
//! The binary holds the full commit, so a release can prove which source it holds.

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=GIT_SHA");
    let sha = std::env::var("GIT_SHA")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(git_head)
        .unwrap_or_default();
    println!("cargo:rustc-env=TTOP_GIT_SHA={sha}");
}

fn git_head() -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}
