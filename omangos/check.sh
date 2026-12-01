#!/bin/bash
set -eux

# Checks all tests, lints etc.
# Basically does what the CI does.

export RUSTDOCFLAGS="-D warnings" # https://github.com/emilk/egui/pull/1454

cargo fmt --check
taplo fmt --check                                          # TOML formatting
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace
# The `playerbots` feature is default-on; verify the world server still builds
# cleanly without bots (the feature must compile on AND off).
cargo clippy -p world-core -p vanilla-world --no-default-features --all-targets -- -D warnings
cargo nextest run --workspace
cargo test --workspace --doc                               # nextest does not run doctests
ast-grep scan                                              # structural rules (e.g. tracing field shape)
typos                                                      # spelling (upstream identifiers are allow-listed)
python3 -I docs/porting/check_upstream_bug_refs.py           # every `U<n>` comment names the right UPSTREAM_BUGS entry
