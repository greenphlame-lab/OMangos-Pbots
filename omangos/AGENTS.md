# OMaNGOS — agent & contributor guide

A faithful, idiomatic Rust rewrite of CMaNGOS Classic (game version 1.12.1), wire-compatible with the
retail client. The C++ reference server and the community DB data are the behavioural oracle.

The full design lives in the approved plan: `~/.claude/plans/i-want-you-to-synchronous-moth.md`.
General Rust engineering standards are in `~/.claude/CLAUDE.md` (global). This file is the
project-specific contract.

## Layout

- `crates/` — libraries: `shared`, `auth`, `dbc`, `db`, `wire`, `terrain`, the all-Rust navigation
  stack (`nav` facade over `nav-geom` geometry extraction + `nav-build` navmesh/BVH generation +
  `nav-query` Detour-style polygon-corridor pathing / parry3d line of sight; ADR 0013 + 0014),
  `wasm-host`, `world-core` (the
  cohesive gameplay graph), `content` (native ScriptDevAI port), `playerbot*` (the bot brains).
  Both wire protocols are `wire` — the world one (the vendored benilla message layer plus our
  server-side halves, see `crates/wire/FORK.md`) and the realm one (`wire::login`). `gtker`'s
  `wow_world_messages` / `wow_login_messages` are **gone from the workspace**: `wire` speaks both
  protocols end to end, and the e2e suites drive their CLIENTS through `wire::messages::client`
  and `wire::login::client` — separate implementations from the server halves they exercise.
  (`wow_world_base` stays, for `crates/dbc` alone: it is `wow_dbc`'s own enum vocabulary for
  hand-built DBC rows, nothing to do with the protocol.)
  Support crates: `character` (the character model + persistence), `admin-proto` (the gRPC
  control-plane contract), `telemetry` and `observability` (tracing + Prometheus), `golden`
  (packet-capture parity fixtures).
- `bin/` — servers: `realmd`, `vanilla-world` (per-expansion siblings later), `mangos-admin`
  (the gRPC admin CLI/TUI), `portal` (the Leptos player web portal).
- `tools/` — dev tooling: `dbtool` (`schema`/`import`/`bootstrap`/`migrate-players`), `extractor`,
  `docgen`, `plugingen`, `omangos-mcp`, `bot-inspector`, `nav-viewer`, `parity`.
- `docs/porting/` — the upstream-sync map and ledger.
- `.claude/skills/port-upstream/` — the upstream-porting skill.
- `docker-compose.yml` — dev Postgres 18 + dev-only MariaDB (for the import pipeline).

## Finding your way around

The navigation map is rustdoc, next to the code: run `just doc` and read `world-core`'s crate doc —
a symptom → module table, the four kinds of module, and a worked bug hunt. Its `world` module doc
indexes the ~90 private `world/` submodules that rustdoc cannot list;
`bin/vanilla-world/src/server.rs` documents where every `CMSG_*` is dispatched. `README.md` links
all four. `docs/porting/MAPPING.md` runs the map the other way (C++ area → Rust module).

## Non-negotiables

1. **No placeholders, ever.** No `todo!()`, `unimplemented!()`, stubbed handlers, empty bodies, or
   silent `_ =>` fallthroughs that drop work. Code is **complete or absent**. Stage by complete
   increments, never by stubs. (`clippy::{todo,unimplemented}` + `-D warnings` enforce this.)
2. **Faithful behaviour.** Match the C++ reference and the 1.12.1 wire protocol exactly. When in
   doubt, read the C++ in the reference checkout and mirror its semantics.
3. **Provenance tags.** Every non-trivial ported item carries `// upstream: classic/src/... [Symbol]`
   (see `docs/porting/MAPPING.md` for the grammar). This is what makes upstream changes portable.
4. **`unsafe_code = "deny"` workspace-wide.** The workspace is FFI-free — the navigation stack is
   all-Rust (ADR 0013, superseding the vendored C++ namigator), so there is no `-sys` crate and no
   `unsafe` in any first-party crate. What `unsafe` exists lives inside third-party dependencies
   (e.g. `parry3d` SIMD, the allocator), never our code.
5. **Concurrency:** map-owned state + channels, no `Arc<Mutex>` to placate the borrow checker. No
   `MutexGuard`/`RefCell` borrow held across `.await`.
6. **Headless servers.** `realmd` and `vanilla-world` are daemons: **no interactive console or
   prompt** (the C++ `CliRunnable`/CLI is *not* ported). They emit `tracing` logs only. All runtime
   control/administration happens out-of-band via the future REST/gRPC API + separate CLI — never an
   in-process REPL. Stdin is not read.

## The canonical checks (all green = reviewable)

```
cargo fmt --check
taplo fmt --check                                          # TOML formatting
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p world-core --no-default-features --all-targets -- -D warnings   # the bot-less build
cargo clippy -p playerbot -p playerbot-host -p playerbot-world -p world-core -p vanilla-world \
  --all-targets --features bot-debug -- -D warnings          # the default-OFF bot debug capture
cargo check --workspace
cargo nextest run --workspace
cargo nextest run -p playerbot -p playerbot-host -p playerbot-world -p world-core -p vanilla-world \
  --features bot-debug                                       # its tests (`#[cfg(feature = "bot-debug")]`)
cargo test --workspace --doc                               # nextest does not run doctests
ast-grep scan                                              # structural rules (e.g. tracing field shape)
typos                                                      # spelling (upstream identifiers are allow-listed)
cargo run -p docgen -- --check                             # generated docs match the code they derive from
cargo run -p plugingen -- --check                          # wit/plugin.wit + docs/plugin-api.md match the plugin IDL
cargo deny check                                           # supply chain (deny.toml); see docs/security/advisories.md
```

**Bot debug capture is `bot-debug`, default OFF.** The per-tick decision trace, the movement-arbiter
log, the "why" line, the SPATIAL lease, traced debug chat, BT_TRACE/utility capture and the inspect
service's bot-brain RPCs compile only with `--features bot-debug` (`just world` enables it; the
production image does not), so production bots pay nothing for them. New debug capture goes behind the
same feature, and its tests are `#[cfg(feature = "bot-debug")]` — the default `cargo nextest run
--workspace` must stay green without it, and the feature run above covers them. See
`docs/inspection.md`.

`clippy.toml` additionally **disallows `.unwrap()`** (use `.expect("invariant")` or `?`) and
`println!`/`eprintln!` (use `tracing`) — everywhere, including tests. `cargo deny check` gates the
supply chain (`deny.toml`). See `CONTRIBUTING.md` for the conventions a linter can't enforce (naming,
error context, API shape). **There is no CI** — run the checks locally before every change.

### Compile-time-checked SQL (`sqlx` offline cache)

Fixed queries use the compile-time-checked `sqlx::query!`/`query_as!` macros; the verified metadata is
committed under **`.sqlx/`**, so builds and the checks above run **offline** (no `DATABASE_URL` needed —
set `SQLX_OFFLINE=true` to force it). Only `dbtool import`'s fully dynamic SQL stays runtime-built.

When you add or change a macro query (or the schema it hits), regenerate the cache against a live dev DB
and commit the result:

```
export DATABASE_URL=postgres://mangos:mangos@127.0.0.1:5432/mangos
cargo sqlx prepare --workspace -- --all-targets   # --all-targets so test queries are cached too
```

A **DB-backed** verification step (run when the stack is up, alongside the `#[ignore]`d live tests)
confirms the committed cache is current:

```
cargo sqlx prepare --workspace --check -- --all-targets
```

**Protocol parity** is verified with golden packet captures: the `golden` crate
(`crates/golden`) parses fixtures (directional frames, `??` for volatile bytes) and compares a replay
byte-for-byte against the C++ reference. See `docs/testing/golden-captures.md`; the per-server capture
and replay drivers land with each server (realmd first).

## Conventions

- Errors: `thiserror` in libraries, `anyhow` (+ `.context`) in binaries. No `Box<dyn Error>` in public
  APIs, no `.unwrap()`/`.expect()` outside tests/`main`/provable invariants.
- Logging: `tracing` only; no `println!`/`eprintln!` in library code.
- Time: `jiff`. Config: TOML mirroring the original server's option set, every entry env-overridable
  (defaults ← TOML ← env), validated at startup.
- Tests: live with the code (`#[cfg(test)] mod tests`), Arrange/Act/Assert, behaviour-named, one
  concept each. Protocol output is additionally checked against C++ golden packet captures.
- Public library items get doc comments (`#![warn(missing_docs)]`).

## Carrying upstream changes

CMaNGOS is actively maintained. Use the [`/port-upstream`](.claude/skills/port-upstream/SKILL.md) skill
to bring a commit/range/PR forward, then bump `docs/porting/UPSTREAM_SYNC.md`. The provenance tags +
`docs/porting/MAPPING.md` are how you locate the Rust counterpart of any changed C++ symbol.

## Database

- Postgres only at runtime. The **`realm` schema** is hand-authored (`crates/db/migrations/realmd`).
  Each expansion's **world content lives in a schema named after the expansion** (`vanilla` today;
  `tbc`/`wotlk` later) — `dbtool schema` transpiles it from the **consolidated classic-db structure**
  (`mariadb-dump --no-data` of the head-state DB → 193 tables), *not* from the core's
  `sql/base/mangos.sql` (which is incomplete — ~30 tables short). Regenerate it when adopting a new
  classic-db revision. The schema will diverge later after a DBA review, so the import path goes
  through a mapping layer, not a raw column-identical COPY.
- World content is **not vendored**; `dbtool import` consolidates classic-db in the dev-only MariaDB,
  then streams it into Postgres via the value mapper (default target schema `vanilla`). The `realm`
  schema is shared across expansions; world/characters are per-expansion, each in its own Postgres
  schema, never `public`.
- **`mariadb --batch` quirks the mapper fixes:** SQL `NULL` prints as the literal `NULL` (not `\N`),
  and carriage returns are left literal (Postgres `COPY` treats a bare CR as a row terminator).
- **Content-data fixes go in [`content-fixes/`](./content-fixes/), never in the classic-db checkout.**
  When world content (creatures, loot, GOs, quests) is wrong or missing *in both oracles*
  (cmangos/classic-db **and** vmangos), add a numbered MariaDB `*.sql` there; `dbtool import` applies
  them after the classic-db consolidation, so they override head state and flow into Postgres through
  the normal load. Keep each self-contained and idempotent so it can be **contributed back to
  classic-db verbatim**. Anything one oracle already has correctly belongs upstream — carry it through
  the import, don't fork it here. See `content-fixes/README.md`.
