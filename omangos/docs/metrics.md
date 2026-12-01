# Prometheus metrics (feature `metrics`)

Both servers can expose a Prometheus `/metrics` endpoint — realmd on **`:9101`**, the world
server on **`:9102`** (the Prometheus-community 9100 port block; 9103+ is reserved for future
portal/bot exporters). The endpoint is compiled in behind the opt-in **`metrics`** cargo feature
and further gated at runtime by the `[metrics]` config section, which is always present (and
documented in the generated example TOMLs) but inert without the feature.

Design and invariants: [`docs/design/metrics-prometheus.md`](design/metrics-prometheus.md).

## Building and enabling

```sh
cargo build --release -p realmd        --features metrics
cargo build --release -p vanilla-world --features metrics
```

Then enable the endpoint per server:

```toml
[metrics]
enabled = true
bind    = "0.0.0.0:9102"   # world; realmd defaults to 0.0.0.0:9101
```

A default build (no `--features metrics`) compiles none of the exporter machinery — the section
parses and is ignored.

> **The endpoint is unauthenticated.** It binds all interfaces by default and serves plaintext
> HTTP. Front it with a firewall rule, or bind loopback and scrape through an SSH tunnel or a
> reverse proxy. Population counts and auth-failure rates are operational data you may not want
> public.

## Scrape config

```yaml
# prometheus.yml
scrape_configs:
  - job_name: omangos
    scrape_interval: 15s
    static_configs:
      - targets:
          - "myserver:9101"   # realmd
          - "myserver:9102"   # world
```

Gauges are refreshed by an in-server sampler every ~10 s and idle gauge series are evicted after
45 s, so a scrape interval of 15–30 s works well. Counters and histograms are event-driven and
never evicted.

## Metric catalog

### World server (`world_*`)

| Metric | Type | Labels | Meaning |
| --- | --- | --- | --- |
| `world_players_online` | gauge | | Real players in world (bots excluded) |
| `world_bots_online` | gauge | | Server-side playerbots in world |
| `world_sessions_connected` | gauge | | Real client sessions registered with the world |
| `world_maps_active` | gauge | | Live map tasks (continents + instance copies) |
| `world_map_players` | gauge | `map`, `inst` | Real players on one map copy |
| `world_map_bots` | gauge | `map`, `inst` | Bots on one map copy |
| `world_map_creatures` | gauge | `map`, `inst` | Creatures on one map copy |
| `world_map_gameobjects` | gauge | `map`, `inst` | Gameobjects on one map copy |
| `world_map_dormant_creatures` | gauge | `map`, `inst` | Pool/event/condition-gated creatures held dormant (memory heft) |
| `world_map_dormant_objects` | gauge | `map`, `inst` | Gameobjects held dormant (memory heft) |
| `world_map_creature_variants` | gauge | `map`, `inst` | Backup spawn candidates for random-entry creatures, summed (memory heft) |
| `world_map_gameobject_variants` | gauge | `map`, `inst` | Backup spawn candidates for random-entry gameobjects, summed (memory heft) |
| `world_map_loot_entries` | gauge | `map`, `inst` | Live per-corpse loot tables held; a monotonic climb flags a loot leak |
| `world_map_queue_depth` | gauge | `map`, `inst` | Map-task command backlog (pressure signal) |
| `world_instances_active` | gauge | `map` | Instanced (non-overworld) copies per map |
| `world_tick_duration_seconds` | histogram | | World tick (500 ms cadence) latency |
| `bot_tick_duration_seconds` | histogram | | Bot AI tick latency |
| `movement_loop_duration_seconds` | histogram | | 20 Hz locomotion loop latency |
| `world_tick_diff_ms` | gauge | | Smoothed (EWMA) world-tick duration — the `sWorld` diff analog |
| `world_logins_total` | counter | | Real-player logins (bots and teleport re-inserts excluded) |
| `world_logouts_total` | counter | | Real-player logouts (every disconnect path) |
| `world_player_deaths_total` | counter | `class`, `zone`, `faction` | Player deaths |
| `world_creature_kills_total` | counter | `class`, `zone` | Creatures killed by (units controlled by) players |
| `world_levelups_total` | counter | `class`, `race` | Level-ups |
| `world_quests_completed_total` | counter | | Quest turn-ins |

Per-map series disappear from the scrape ~45 s after their map copy is torn down (gauge idle
eviction); `inst = 0` is the open-world copy. `zone` labels are numeric `AreaTable` zone ids.

### Realmd (`realmd_*`)

| Metric | Type | Labels | Meaning |
| --- | --- | --- | --- |
| `realmd_login_attempts_total` | counter | `result` | Logon outcomes by **internal** reason |
| `realmd_sessions_active` | gauge | | Live accepted auth connections |
| `realmd_connections_total` | counter | | Accepted auth connections |

`result` is one of `success`, `unknown_account`, `bad_password`, `banned`, `suspended`,
`no_access`, `version_invalid` — the internal reason, not the wire code: on the wire a wrong
password deliberately reuses the unknown-account code (client-lockout avoidance, faithful to
upstream), but the proof-verify site records `bad_password`. `suspended` covers both a temporary
ban and an IP-lock mismatch; `no_access` is a banned source IP; `version_invalid` covers both an
unsupported client build and a failed `StrictVersionCheck` integrity check.

### Runtime (both servers)

| Metric | Type | Meaning |
| --- | --- | --- |
| `process_resident_memory_bytes`, `process_virtual_memory_bytes` | gauge | procfs memory |
| `process_cpu_seconds_total` | counter | Total CPU time |
| `process_open_fds`, `process_max_fds` | gauge | File descriptors |
| `process_start_time_seconds` | gauge | Unix start time |
| `jemalloc_allocated_bytes` | gauge | Bytes in live allocations |
| `jemalloc_resident_bytes` | gauge | Bytes in physically resident jemalloc pages |
| `jemalloc_mapped_bytes` | gauge | Bytes in jemalloc-mapped extents |
| `jemalloc_retained_bytes` | gauge | Bytes retained (unmapped-but-held) by jemalloc |
| `db_pool_size` | gauge | Open Postgres connections |
| `db_pool_connections{state=idle\|in_use}` | gauge | Pool connections by state |

**RSS discrepancy note:** `process_resident_memory_bytes` (procfs — every mapping: code, stacks,
file-backed pages) and `jemalloc_resident_bytes` (the allocator's own arenas only) measure
different things and will legitimately disagree. Graph both; don't alert on their difference.

## Grafana

A ready-made demo dashboard covering the full catalog lives at
[`docs/grafana/omangos-demo-dashboard.json`](grafana/omangos-demo-dashboard.json) — import it via
*Dashboards → New → Import*, upload the JSON, and pick your Prometheus data source when prompted
(the dashboard binds every panel to a data-source variable). It groups the panels into Population,
Tick health, Gameplay, Realmd (auth), and Runtime rows; the gameplay counter panels stay empty
until the first matching event (counters only exist once incremented).

The duration histograms export real Prometheus buckets (every `*_seconds` key), so heatmaps and
quantiles work directly, e.g. the p99 world tick:

```promql
histogram_quantile(0.99, sum by (le) (rate(world_tick_duration_seconds_bucket[5m])))
```

Useful starters: `world_players_online` + `world_bots_online` stacked;
`rate(realmd_login_attempts_total{result!="success"}[5m])` by `result` for auth trouble;
`world_map_queue_depth` for a map task falling behind.
