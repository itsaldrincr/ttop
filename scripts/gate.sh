#!/bin/sh
set -eu

# Builders carry nix but not always shellcheck.
if command -v shellcheck >/dev/null 2>&1; then
    shellcheck scripts/*.sh deploy/*.sh
else
    nix shell nixpkgs#shellcheck -c shellcheck scripts/*.sh deploy/*.sh
fi
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
