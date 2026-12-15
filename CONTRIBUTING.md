# Contributing

1. Read `docs/architecture.md`. A change that breaks one of its rules needs that rule changed first, with the reason.
2. Run the checks. They must pass with no warnings:

   ```sh
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   shellcheck scripts/*.sh
   ```

   Rust 1.95 or later is required (sysinfo needs it).

3. Test a collector change on the platform it touches. `ttop probe --once` prints one snapshot of the machine it runs on.

Keep functions small and single-purpose, and keep I/O at the edges: parsers in `collect/linux/parse.rs` are pure and tested without a machine.
