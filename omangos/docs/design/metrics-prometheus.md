# Prometheus metrics for world server + realmd (feature `metrics`)

> Status: **designed, not yet implemented** — 2026-06-30, amended 2026-07-02 after a
> pre-implementation review (code-site verification + `metrics`-crate API verification).
> All open decisions resolved; the review's corrections are folded in below.

## Context

The OMaNGOS servers expose live state today only over the loopback `inspect` gRPC
service (per-map census, tick percentiles, bot brains) and via 30-second
`tracing::info!` log lines from `crates/world-core/src/tick_metrics.rs`. There is no
pull-based metrics surface, so operational data (players online, bots online, tick
latency, auth health) can't be graphed in Grafana or alerted on.

This change adds a Prometheus `/metrics` HTTP endpoint to **both** `bin/vanilla-world`
and `bin/realmd`, gated behind a new compile-time cargo feature **`metrics`** (off by
default). When compiled and enabled it serves the standard Prometheus text format for a
Prometheus server to scrape and Grafana to visualise.

Outcome: a Grafana-ready metrics surface — headline population numbers, reused
tick-latency histograms, gameplay counters, realmd auth-outcome counters, and standard
process/jemalloc/DB-pool runtime metrics — with bounded cardinality and near-zero cost
when the feature is off.

## Decisions

- **Library:** `metrics` facade (0.24) + `metrics-exporter-prometheus` (0.18) with
  `default-features = false, features = ["http-listener"]` — the exporter's default
  features drag in the `push-gateway` HTTP client + TLS stack we don't want. The exporter
  runs its **own** HTTP listener (`PrometheusBuilder::with_http_listener`) — neither
  binary grows an axum/hyper stack. `install()` called inside the tokio runtime just
  spawns the listener + the histogram upkeep task; it must run **before** any
  `describe_*!`/`Collector::describe()` call (emissions before install, descriptions
  included, are silently dropped), and a second `install()` errors — relevant only to
  in-process tests that construct a server twice.
- **Gauge sourcing — sampler-only, macro path.** *Every* gauge is published by a **~10s
  periodic sampler** through the `gauge!(...)` macro; no gauge is `.set()` from event
  chokepoints and no gauge handle is ever hoisted. Rationale: `idle_timeout` eviction +
  a hoisted handle is an upstream landmine (metrics-rs
  [#314](https://github.com/metrics-rs/metrics/issues/314) /
  [#372](https://github.com/metrics-rs/metrics/issues/372), both open — writes through a
  handle to an evicted metric go to orphaned storage and the series never re-exports),
  and a chokepoint-set gauge on a quiet server (no logins for the timeout window) would
  be evicted despite being valid. The sampler reads authoritative sources each tick:
  the inspect census (`world.list_maps()` / `get_map_detail()`) for per-map and headline
  population gauges, plain atomics maintained at the session chokepoints for connection
  counts, `WorldDiffMeter::sample()` for the tick-diff gauge, jemalloc/sqlx/process
  collectors for runtime gauges.
- **Eviction:** `idle_timeout(MetricKindMask::GAUGE, ~45s)` drops gauge series no longer
  updated, so torn-down instances disappear. **Invariant: the idle timeout is ≥ 3× the
  sampler period** (a 20s timeout against a 10s sampler was one missed tick away from
  flapping live series). Counters and histograms are exempt from the mask, so hoisted
  handles for them are safe.
- **Counters:** event-driven inline `increment()`. Hot paths (e.g. creature kills)
  **hoist the metric handle** (or memoize per label combo) to avoid per-call label
  hashing — safe because counters are never idle-evicted. (With no recorder installed a
  dynamic-label macro call still allocates its label vector, but all instrumentation here
  is `#[cfg(feature = "metrics")]`-compiled-out, so a default build pays nothing.)
- **Labels:** counters carry rich but **bounded** labels (class/race/zone/faction) —
  bounded because class/race/zone are enums. Per-map gauges carry `map` + `inst`
  (instance churn handled by idle eviction, not unbounded series growth).
- **Histograms:** explicit exponential **buckets** via `set_buckets_for_metric` (real
  Prometheus histograms — Grafana heatmaps + `histogram_quantile` work). NOT the
  exporter's default rolling-window summaries (which are non-aggregatable). Naming
  invariant: every duration histogram key ends in **`_seconds`** so a single
  `Matcher::Suffix("_seconds")` bucket rule catches them all; the exporter appends
  `_bucket`/`_sum`/`_count` itself.
- **Runtime metrics:** process (CPU/mem/fds) + jemalloc + sqlx DB pool.
  `metrics_process::Collector::collect()` is **not** automatic — the sampler calls it
  each tick. jemalloc stats only refresh on `epoch::advance()`: the sampler hoists the
  MIBs (`epoch::mib()`, `stats::allocated::mib()`, …) once and advances/reads per tick.
  Note for the ops doc: `process_resident_memory_bytes` (procfs) and
  `jemalloc_resident_bytes` (allocator internals) will legitimately disagree. **Tokio
  runtime metrics deferred** — they require project-wide `--cfg tokio_unstable` (a global
  RUSTFLAGS setting that can't be scoped to the feature), and the tick histograms already
  reveal loop health. Revisit only if executor starvation is actually suspected.
- **Crate layout:** new `crates/observability`, **light by default**: the default feature
  set contains only the serde `MetricsConfig`, so both binaries depend on it
  unconditionally (and docgen can document `[metrics]`); an **`exporter`** feature gates
  the heavy deps (`metrics-exporter-prometheus`, `metrics-process`, `tikv-jemalloc-ctl`)
  plus exporter install, collectors, and sampler scaffolding. Instrumented crates
  (`world-core`, `realmd`) depend only on the lightweight `metrics` **facade** behind
  their own `metrics` feature.
- **Config is unconditional.** The `[metrics]` section (`MetricsConfig`) is **not**
  `#[cfg]`-gated in `WorldConfig`/`RealmdConfig` — it always parses and always appears in
  the docgen-generated example TOMLs, with a doc comment stating it is inert unless the
  binary was built with `--features metrics` (same pattern as the `InspectConfig`
  runtime-toggle comment). Only the *code* (deps, instrumentation, install, sampler) is
  feature-gated.
- **Bind:** `0.0.0.0` default, configurable. Ports: **realmd `:9101`**, **world `:9102`**
  (Prometheus-community 9100-block convention; reserve 9103+ for portal/bots). The
  endpoint is unauthenticated — firewalling is the operator's responsibility (documented).
- **Feature:** opt-in at compile time, NOT in `default` features. In the world binary the
  `metrics` feature **also requires `inspect`** — the sampler reuses the inspect census
  read path, which is `#[cfg(feature = "inspect")]`.

## Metric catalog

### World server (`world_*`)
- **Population gauges** (sampler, from `list_maps()` sums): `world_players_online`
  (real players — `MapSummary` splits bots out), `world_bots_online`,
  `world_sessions_connected` (from a session-registry atomic), `world_maps_active`.
- **Per-`(map,instance)` gauges** (sampler, from `get_map_detail()` — `MapSummary` lacks
  a gameobject count, and the detail also carries the queue depth):
  `world_map_players{map,inst}`, `world_map_bots{map,inst}`,
  `world_map_creatures{map,inst}`, `world_map_gameobjects{map,inst}`,
  `world_map_queue_depth{map,inst}` (map-task command backlog — a direct pressure
  signal); plus `world_instances_active{map}`.
- **Tick/perf histograms** (raw observations → buckets): `world_tick_duration_seconds`,
  `bot_tick_duration_seconds`, `movement_loop_duration_seconds`; gauge
  `world_tick_diff_ms` (sampler reads the lock-free `WorldDiffMeter::sample()`).
- **Gameplay counters:** `world_logins_total`, `world_logouts_total`,
  `world_player_deaths_total{class,zone,faction}`,
  `world_creature_kills_total{class,zone}` (hoisted handle),
  `world_levelups_total{class,race}`, `world_quests_completed_total`.

### Realmd (`realmd_*`)
- **Login outcomes:** `realmd_login_attempts_total{result}` with
  `result = success | unknown_account | bad_password | banned | suspended | no_access |
  version_invalid` — matching the internal `LogonFailure` enum plus the proof outcome.
  The metric records the **internal** reason: on the wire a wrong password deliberately
  reuses the unknown-account code (client lockout avoidance, faithful to upstream), but
  the proof-verify site knows the difference; `suspended` covers both a temp ban and an
  IP-lock mismatch, `no_access` is a banned source IP, `version_invalid` an unsupported
  client build.
- **Connections:** `realmd_sessions_active` (gauge — an RAII guard on the per-connection
  task maintains an atomic, inc on accept / dec on drop, drift-proof; the sampler
  publishes it), `realmd_connections_total` (counter on accept).

### Runtime (both binaries)
- **Process:** `process_resident_memory_bytes`, `process_cpu_seconds_total`,
  `process_open_fds`, `process_start_time_seconds` (via `metrics-process`, collected by
  the sampler).
- **jemalloc:** `jemalloc_allocated_bytes`, `_resident_`, `_mapped_`, `_retained_`
  (via `tikv-jemalloc-ctl` MIBs + epoch advance in the sampler).
- **DB pool:** `db_pool_size`, `db_pool_connections{state=idle|in_use}` (via sqlx
  `Pool::size()` / `num_idle()` — cheap atomic reads, safe every tick).

## New crate: `crates/observability`

Small workspace crate (mirrors the shared-crate role of `admin-proto`). Default features:
**none of the heavy deps** — just `serde` for `MetricsConfig`, so the binaries (and
docgen) depend on it unconditionally. The `exporter` feature adds `metrics`,
`metrics-exporter-prometheus` (`default-features = false`, `http-listener`),
`metrics-process`, `tikv-jemalloc-ctl`, `sqlx`, `tokio`. Contents:

- `MetricsConfig { enabled: bool, bind: SocketAddr }` — serde, `#[serde(default)]`,
  `Default` → `enabled: false`; per-binary default bind supplied by the caller. Always
  compiled; everything below is `exporter`-only.
- `install(cfg, buckets) -> anyhow::Result<()>` — builds `PrometheusBuilder` with
  `with_http_listener(cfg.bind)`, `idle_timeout(MetricKindMask::GAUGE, Some(~45s))`,
  `set_buckets_for_metric(Matcher::Suffix("_seconds"), &[...])`, then `.install()`
  (spawns the listener + upkeep task on the current tokio runtime). No-op when
  `!cfg.enabled`. Callers register collectors/descriptions only **after** this returns.
- `process.rs` — owns the `metrics_process::Collector` and the hoisted jemalloc MIBs;
  exposes a `collect()` the sampler calls each tick (collector snapshot + epoch advance
  + jemalloc gauge writes).
- `db.rs` — `record_pool(pool: &PgPool)` → DB-pool gauges.
- `sampler.rs` — generic helper: spawn a feature-gated task that ticks every N secs and
  calls a caller-supplied closure to refresh sampled gauges. The invariant `idle_timeout
  ≥ 3× period` is asserted here.
- `names.rs` — shared `const` metric-name strings where useful.

## World server changes (`bin/vanilla-world` + `crates/world-core`)

**`crates/world-core/Cargo.toml`:** add `metrics = ["dep:metrics"]` feature; `metrics`
as optional dep. All instrumentation `#[cfg(feature = "metrics")]`.

Instrumentation sites in `crates/world-core/src/`:
- **Tick histograms** — the per-map tick observation block in `run_map`'s select loop
  (`world.rs:21947-21953`, beside the existing `tick_metrics.record_world` /
  `record_tick_diff` calls):
  `histogram!("world_tick_duration_seconds").record(dt.as_secs_f64())` and the
  bot/movement equivalents. Raw observations → bucketed by the exporter. Existing
  hdrhistogram + inspect DTOs untouched.
- **Session/login chokepoints** — the `online: HashMap<ObjectGuid, OnlinePlayer>`
  registry map (`world.rs:12142`) has exactly two mutation sites: the login insert
  (`world.rs:12519`) and the logout remove (`world.rs:12711`); every
  kick/disconnect/shutdown path funnels through them. They increment
  `world_logins_total`/`world_logouts_total` and maintain the session-count atomics the
  sampler publishes. `OnlinePlayer.is_bot` (`world.rs:15365`) splits bots from real
  players. (No gauge `.set()` here — gauges are sampler-only, see Decisions.)
- **Gameplay counters** — `increment()` at event sites (death/kill in
  `handle_lethal_blow`, level-up, quest turn-in); class/race/zone/faction are already on
  the player or event context at each site. Hoist handles / small
  `HashMap<labelkey, Counter>` cache on the hot paths.

**`bin/vanilla-world`:**
- `metrics = ["dep:metrics", "observability/exporter", "world-core/metrics", "inspect"]`
  feature (not in `default`; `inspect` is required for the sampler's census reads and is
  default-on anyway).
- `WorldConfig` gains an **unconditional** `metrics: observability::MetricsConfig` field
  (default bind `0.0.0.0:9102`), mirroring the `InspectConfig` pattern in `src/config.rs`
  — doc comment notes the section is inert unless built with `--features metrics`.
- `main.rs` (after the world handle exists, before the server `JoinSet` spawns —
  alongside the existing `track_uptime` detached-task precedent): feature-gated
  `observability::install(&cfg.metrics, WORLD_BUCKETS)?`, then spawn the sampler
  (census via `world.list_maps()` + `get_map_detail()` per instance, session atomics,
  `WorldDiffMeter`, jemalloc/DB-pool/process refresh), added to the existing
  shutdown-coordinated `JoinSet`.

## Realmd changes (`bin/realmd`)

- New `[features]` block (realmd's first):
  `metrics = ["dep:metrics", "observability/exporter"]` (not in `default`); `metrics`
  facade optional dep for realmd's own counters.
- `RealmdConfig` gains an **unconditional** `metrics: MetricsConfig` field (default bind
  `0.0.0.0:9101`), same inert-without-feature doc comment.
- Instrument `src/server.rs`: `realmd_login_attempts_total{result}` at each outcome site
  — the challenge-stage failures where `LogonFailure` is chosen (`server.rs:364-379`
  variants), `bad_password` at the SRP proof-verify failure (`server.rs:456`), `success`
  on a completed proof. RAII session guard on the per-connection task
  (`server.rs:289` spawn): inc/dec an atomic the sampler publishes as
  `realmd_sessions_active`; `realmd_connections_total` on accept.
- `main.rs`: feature-gated `observability::install(&cfg.metrics, &[])?` (no duration
  histograms in v1) + the sampler task (sessions atomic, jemalloc/DB-pool/process) in
  the `JoinSet`.

## Config + docs

- The example TOMLs (`docs/config/world.example.toml`, `docs/config/realmd.example.toml`)
  are **auto-generated**: doc-comment the new config fields (including the 0.0.0.0
  firewall caveat and the inert-without-feature note) and run `cargo run -p docgen`.
  If `MetricsConfig` lives in `crates/observability`, add its config module to docgen's
  parsed-source list (`tools/docgen/src/lib.rs`) so the comments render;
  `docgen --check` guards staleness.
- New `docs/metrics.md`: feature build (`cargo build --features metrics`), endpoints
  (`:9101` / `:9102`), full metric catalog, an example `prometheus.yml` scrape config,
  the unauthenticated-endpoint warning (front with firewall / reverse proxy), and the
  jemalloc-vs-procfs RSS discrepancy note.

## Workspace wiring

- Add `crates/observability` to the root `Cargo.toml` workspace members.
- Pin new deps at the workspace level: `metrics 0.24`,
  `metrics-exporter-prometheus 0.18` (`default-features = false`,
  `features = ["http-listener"]`), `metrics-process 2.4`. Hoist the **existing**
  `tikv-jemalloc-ctl 0.7` pin (currently a vanilla-world optional dep under `heap-prof`)
  into `[workspace.dependencies]` and reuse it — don't introduce a second version.
- Confirm a default `cargo build` compiles none of the new heavy deps into the binaries
  (the unconditional `observability` default feature is serde-only).

## Verification

1. **Default build clean:** `cargo check --workspace` pulls no exporter/metrics-process
   deps (the light `observability` default is serde-only); gate commands
   (`cargo clippy --workspace --all-targets -- -D warnings`,
   `cargo nextest run --workspace`) stay green; `cargo run -p docgen -- --check` green
   after the config-field additions.
2. **Feature builds:** `cargo check -p vanilla-world --features metrics` and
   `cargo check -p realmd --features metrics`; clippy on both with the feature.
3. **Live world:** build world `--features metrics`, run via the live client+server
   recipe, `curl 127.0.0.1:9102/metrics` → assert `world_players_online`,
   `world_bots_online`, `world_tick_duration_seconds_bucket`,
   `world_map_players{map,inst}` present. Log a char in/out (`.summon`/`.revive` per the
   live recipe) → `world_players_online` and `world_logins_total` move. Spawn bots →
   `world_bots_online` rises; tear down an instance, wait > idle timeout → its
   `world_map_*{inst=...}` series is evicted.
4. **Quiet-server eviction guard:** with a player logged in, generate no login/logout
   activity for > idle timeout → `world_players_online` is still present and correct in
   the scrape (the sampler, not chokepoint writes, keeps gauges alive).
5. **Live realmd:** run realmd `--features metrics`, attempt good + bad logins,
   `curl 127.0.0.1:9101/metrics` → `realmd_login_attempts_total{result="success"}` and
   `{result="bad_password"}` increment; `realmd_sessions_active` returns to 0 after
   disconnect (no drift).
6. **Cardinality sanity:** per-instance series count tracks live instances only (idle
   eviction working); process/jemalloc/db_pool gauges populate.
7. **Optional:** load the scrape into a local Prometheus + Grafana; confirm a
   `histogram_quantile(0.99, world_tick_duration_seconds)` panel renders.
