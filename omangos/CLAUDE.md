# CLAUDE.md

This project's contributor & agent contract lives in **[`AGENTS.md`](./AGENTS.md)** — read it first.

Quick reminders (full detail in `AGENTS.md`):

- **No placeholders, ever** — code is complete or absent; never `todo!()`/stubs/partial handlers.
- **Faithful port** — match the C++ reference (`../mangos-classic`)
  and the 1.12.1 wire protocol exactly.
- **Provenance tags** on every ported item: `// upstream: classic/src/... [Symbol]`
  (see `docs/porting/MAPPING.md`).
- **No `unsafe` in first-party crates** — the nav stack is all-Rust (ADR 0013), the workspace is
  FFI-free; map-owned state + channels, no `Arc<Mutex>` cop-outs.
- **Checks before "done":** `cargo fmt --check`, `taplo fmt --check`, `cargo clippy --workspace --all-targets
  -- -D warnings`, `cargo check --workspace`, `cargo nextest run --workspace`, `cargo test --workspace --doc`,
  `ast-grep scan`, `typos`, `cargo run -p docgen -- --check`, plus the default-OFF bot debug capture:
  `cargo clippy -p playerbot -p playerbot-host -p playerbot-world -p world-core -p vanilla-world
  --all-targets --features bot-debug -- -D warnings` and `cargo nextest run -p playerbot -p playerbot-host
  -p playerbot-world -p world-core -p vanilla-world --features bot-debug`. (`clippy.toml` bans `.unwrap()`
  and `println!`/`eprintln!` — use `.expect()`/`tracing`.)
- **Generated docs are generated** — `docs/gm-commands.md` and the example configs come from the code
  via `just docgen`. Never hand-edit them; change the doc comments instead. They are operator-facing,
  so they carry no `upstream:` provenance — that stays in the code.

**Inspecting a running server / bot brains:** the read-only `WorldInspectService` (loopback `:50052`,
default-on `inspect` feature) backs the `omangos-mcp` MCP and the `bot-inspector` egui app — see
`docs/inspection.md` for how to enable it and drive it from an LLM. **Bot brains** (decision trace,
why line, arbiter log, spatial overlay, `why` whisper) need the default-OFF `bot-debug` feature —
`just world` turns it on; a plain/production build compiles all bot debug capture out and answers
the bot RPCs "built without bot-debug". Debug-capture tests are `#[cfg(feature = "bot-debug")]`.

Carry upstream CMaNGOS changes with the `/port-upstream` skill, then bump `docs/porting/UPSTREAM_SYNC.md`.
The approved design plan: `~/.claude/plans/i-want-you-to-synchronous-moth.md`.
