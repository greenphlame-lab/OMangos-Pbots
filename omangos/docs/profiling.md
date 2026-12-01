# Performance profiling the world server

This is the run-book for profiling `vanilla-world` under playerbot load to find CPU and
allocation hot paths. The supporting infrastructure (a `profiling` build profile, a deterministic
bot scenario, jemalloc/dhat allocation profiling, and always-on tick-latency metrics) is described
below. The strategy and rationale live in the approved plan
(`~/.claude/plans/i-want-to-explore-functional-oasis.md`).

> Do this work in the dedicated worktree (`../mangos-profiling`, branch `profiling/bot-load-allocs`),
> not the main checkout.

> **Historical note — superseded by ADR 0013.** The profiling below measured the vendored **C++
> namigator** pathfinding (`Ray::IntersectBoundingBox` / `RayCast`, Recast/Detour). That backend has
> since been replaced by an **all-Rust** nav stack (`crates/nav*`, with parry3d line-of-sight), so the
> "C++ nav raycasting" hot paths no longer exist. Treat those sections as a snapshot of the old
> backend; re-profile the Rust nav for current numbers.

## Why bots

Server-side playerbots drive `Player` objects directly through `MapAccess` and exercise the real hot
paths — combat, targeting, movement, pathfinding, spells, grid/visibility — and
scale to hundreds on one box with no external client. **They never go over TCP**, so the
wire/serialization/session path is *not* covered here (that needs the real-client harness in
`../mangos-tools`; see the plan's deferred section).

## The build profile

`[profile.profiling]` (root `Cargo.toml`) is `release` codegen (same opt-level/LTO/codegen-units, so
the hot paths you see are the real ones) plus symbols (`debug = "line-tables-only"`, `strip = false`)
so samply/perf, `jeprof`, and dhat can resolve frames. Build natively (gnu), not the musl static
build, for clean stack unwinding.

```fish
cargo build --profile profiling -p vanilla-world
```

## The load scenario

`config/profiling.toml` pins a flat 120-bot, single-map population (`min_bots == max_bots`,
`maps = "0"`) so runs are comparable. On the **first** boot it mints the `profbot*` accounts
(`auto_create = true`); afterwards set `auto_create = false` and restore a DB snapshot so each
session measures steady-state AI, not the one-time character factory:

```fish
# one-time, after the first boot has created the accounts:
pg_dump -Fc -n vanilla -n realm mangos > profiling-fixture.dump
# before each later session:
pg_restore --clean --if-exists -d mangos profiling-fixture.dump
```

Run it (background it — `nohup` dies and clients see "Failed to connect"):

```fish
set -x WORLD_REALM_ID 1
target/profiling/vanilla-world --config config/profiling.toml
```

## Tick-latency metrics (always on)

Each map task logs its rolling tick distribution every 30 s — no flags needed:

```
INFO world tick latency  map_id=0 count=… p50_us=… p99_us=… max_us=…
INFO bot tick latency    map_id=0 count=… p50_us=… p99_us=… max_us=…
```

These p50/p99 numbers are the durable before/after signal. Use the `bot tick latency` line for AI
work and `world tick latency` for the simulation loop.

## CPU profiling — samply

Attaches to the live PID and renders tokio async stacks in the Firefox Profiler.

```fish
cargo install --locked samply          # once
sudo sysctl kernel.perf_event_paranoid=1 kernel.kptr_restrict=0   # once per boot
set PID (pgrep -f 'vanilla-world.*profiling.toml')
samply record --pid $PID --duration 60 --rate 1000 -o profile-baseline.json.gz
samply load profile-baseline.json.gz
```

Read **self-time** (invert the call tree, or search `tick`, `tick_bots`, `cast`, and nav symbols) —
don't read the raw async `poll → poll` chains top-down. The single-map scenario keeps one busy task,
which keeps this readable.

## CPU profiling — cargo flamegraph (`just flamegraph`)

A one-shot `perf` sampler that renders a single SVG of the hot stacks — the quickest look, no code
changes. Two entry points, both wired as recipes (`cargo install flamegraph` once; same
`perf_event_paranoid`/`kptr_restrict` sysctls as samply above):

```fish
just flamegraph        # build the profiling binary + launch it under config/profiling.toml,
                       # profile until you Ctrl-C, then write flame.svg
just flamegraph-pid    # attach to an already-running profiling world instead; Ctrl-C -> flame.svg
```

Read self-time by frame **width**; the single-map `profiling.toml` scenario keeps one busy
`tokio-rt-worker` task so the graph stays legible (same as samply). Expect the current all-Rust nav
(`crates/nav*`), `entities_near`, and the AI/tick path to dominate — not the old C++ namigator
symbols in the tables below (the ADR-0013 note at the top of this file applies).

flamegraph, samply, and `perf report` are the same `perf` data, three views: flamegraph is the
quick one-shot SVG of the global hot stack, samply the interactive inverted call tree, `perf
report` the self-time percentage tables (see the perf section below).

## Allocation profiling — jemalloc heap-prof (primary)

Profiles the real production allocator, attaches to the live daemon, low overhead. Build with the
`heap-prof` feature and start with profiling active:

```fish
cargo build --profile profiling --features heap-prof -p vanilla-world
set -x _RJEM_MALLOC_CONF "prof:true,prof_active:true,lg_prof_sample:19,prof_prefix:jeprof.out"
set -x WORLD_REALM_ID 1
target/profiling/vanilla-world --config config/profiling.toml
```

`SIGUSR1` logs the current allocated/resident bytes and writes a `jeprof.out.*` heap profile, so you
can snapshot at a window's start and end and diff the steady-state churn:

```fish
set PID (pgrep -f 'vanilla-world.*profiling.toml')
kill -USR1 $PID            # at the window start  -> jeprof.out.<a>.heap
sleep 60
kill -USR1 $PID            # at the window end    -> jeprof.out.<b>.heap
jeprof --base=jeprof.out.<a>.heap target/profiling/vanilla-world jeprof.out.<b>.heap
```

(`jeprof --pdf … > alloc.pdf` for a call graph.) Symbols come from the profile's `strip = false`.

## Allocation profiling — dhat (secondary)

Exact per-call-site byte accounting for a narrowed subsystem. dhat replaces the global allocator, so
it is mutually exclusive with jemalloc/`heap-prof`. The profiler writes `dhat-heap.json` on the clean
`Ctrl-C` shutdown — do not `kill -9`.

```fish
cargo build --profile profiling --features dhat-heap -p vanilla-world
target/profiling/vanilla-world --config config/profiling.toml
# … run the window, then Ctrl-C; open dhat-heap.json in https://nnethercote.github.io/dh_view/dh_view.html
```

## Measurement protocol

Per run, scripted and fixed:

1. Restore the DB fixture; `auto_create = false`.
2. Boot the profiling binary (backgrounded).
3. **Warm up ~90 s** — wait until the bot count is flat and tick latency is stable for ~15 s
   (the first window is bot login + LOD/spec-resync settling; discard it).
4. **Capture a fixed 60 s window**: one of samply, the jemalloc `kill -USR1` pair, or a dhat run.
5. Report: world/bot tick p50/p99 (from the metrics log), avg CPU% (`pidstat -p $PID 1 60`),
   peak/steady RSS (`grep VmRSS /proc/$PID/status`, or the SIGUSR1 `resident` value), and
   allocations over the window (the `jeprof --base` top sites; for dhat, total/peak bytes).
6. Repeat 3×; report the median tick p99 and the spread.

For Phase 4 allocation work, re-run this protocol after each change and keep the change only on a
measured improvement in tick p99 or allocations/sec.

## Baseline — 2026-06-23 (119 bots, maps 0+1, profiling build)

First live bot-load run. Bots log in at their stored character positions, so the population spreads
across Eastern Kingdoms (map 0) and Kalimdor (map 1) regardless of `maps = "0"` (that only steers the
random-teleport cache). 119 bots online, 0 panics.

| metric | map 0 | map 1 |
| --- | --- | --- |
| world tick p50 | ~30 ms | ~32 ms |
| world tick p99 | ~42–62 ms (spikes to 335 ms) | ~56 ms (spikes to 335 ms) |
| world tick max | ~1.30 s | ~0.63 s |
| bot tick p50 | ~21–23 ms | ~22–25 ms |
| bot tick p99 | ~45–60 ms | ~147 ms |
| bot tick max | ~3.7 s | ~7.6 s (one-time first-entry factory pass) |

Heap (jemalloc): ~300 MB allocated, ~346 MB resident, **stable** — only ~0.6 MB net growth over a
60 s window, so no steady-state leak. The jemalloc live-heap profile is dominated by one-time startup
caches (`query_item_prototypes` ~11.5 MB) and, as a measurement artifact, jemalloc's own
`prof_backtrace` buffers (raise `lg_prof_sample` well above 19 to cut that noise next time).

**Takeaways:** tick p50s sit well inside budget (500 ms world / 200 ms bot) but p99/max spike into
hundreds of ms — worth a CPU profile (samply) once it's installed. Because the heap is stable, the
per-tick allocation **churn** (the Phase-4 target) is transient and won't show in a jemalloc
live-heap snapshot — use the `dhat-heap` build to attribute it to call sites.

## Allocation hotspots — dhat, 2026-06-23 (40 bots)

`cargo build --profile profiling --features dhat-heap` + `config/profiling-dhat.toml`, ~2.5 min run,
ended with SIGINT to flush `dhat-heap.json`. dhat counts *every* allocation (including freed), so it
sees the per-tick churn the jemalloc live-heap can't.

**Total churn: 4.04 GB in 15.8 M allocations** while live heap stayed ~300 MB — i.e. almost all of it
is transient per-tick allocation. Ranked targets (by allocation count = churn):

| # | site | allocs | bytes | shape |
| --- | --- | --- | --- | --- |
| 1 | **`MapState::entities_near`** (`maps.rs:186`) | **~9.7 M** | **~1.7 GB** | fresh `Vec<&Entity>` grown from empty each call — one call per entity per tick |
| 2 | `point_move_at` (`update.rs:1559`) | ~0.93 M | ~11 MB | `Box<[Vector3d; 1]>` per monster-move |
| 3 | `SMSG_MONSTER_MOVE` box (`opcodes.rs:9697`) | ~0.93 M | ~67 MB | the move packet boxed per broadcast |
| 4 | `Vec<Option<Range<u32>>>::with_capacity` | ~1.3 M | ~230 MB | tied to the monster-move build |

(#1 alone is ~40% of all allocations.) Lower-frequency big-byte sites are one-time startup caches
(hashbrown tables, item-prototype cache) and sqlx query futures — not churn.

**Fixes:**
- #1 **done + verified this pass:** presize `entities_near`'s `Vec` from the scanned cells'
  occupancy (`Vec::with_capacity`), collapsing the several amortized-grow reallocs per call into one.
  Re-measured on the identical dhat scenario:
  - `entities_near` site: **10.36 M → 2.29 M allocations (−78%)**, **1.95 GB → 687 MB (−65%)**
  - whole server: **15.84 M → 7.55 M allocations (−52%)**, 4.04 GB → 2.72 GB churn
  The residual 2.29 M is the irreducible one-alloc-per-call floor; killing it needs the deeper win
  (return `impl Iterator` / `SmallVec`, or a caller-reused scratch buffer) — a larger refactor across
  57 callers, deferred.
- #2–#4 (creature-movement packet boxing): build `SMSG_MONSTER_MOVE` without the per-move `Box`/
  `Vec<Range>` churn — follow-up.

Re-measure each with the same dhat scenario; keep only on a measured drop in allocation count.

## Re-ranking after the `entities_near` fix + main merge (2026-06-23)

Re-profiled on the merged tree (main brought synchronous item creation, persist-queue routing, and
the server-assigned id allocators). Whole-server churn holds at **2.72 GB / 7.59 M allocations** (down
from 4.04 GB / 15.84 M pre-fix — the `entities_near` win survived the merge). Top sites attributed to
our source:

| site | allocs | bytes | nature |
| --- | --- | --- | --- |
| `entities_near` (maps.rs:206) | 2.28 M | 659 MB | **post-fix floor** — one alloc/call; only the iterator/`SmallVec`/scratch refactor (57 callers) removes it |
| sqlx `DataRow::decode_body` | 1.29 M | 229 MB | DB row decode in sqlx's bg task; driven by total rows fetched — needs query-volume/caching cuts (not pinpointable from dhat) |
| `point_move_at` (update.rs:1559) | 0.92 M | 11 MB | `splines: vec![to]` 1-elem Vec — wire-struct-shaped, tiny bytes |
| `start_wander_leg` (world.rs:63030) | 0.78 M | 56 MB | `ServerOpcodeMessage::from` box + `message.clone()` per observer — wire-box + broadcast-clone |
| various world.rs `async_fn` / `item_world install` | <0.12 M each | 30–80 MB | one-time caches + per-op DB query futures |

**Assessment:** the one big *clean, safe* win (the `entities_near` presize) is done. Every remaining
top site needs a larger design change, not a one-line buffer reuse:
- the `entities_near` residual → return `impl Iterator` / `SmallVec` / caller scratch buffer, across
  ~57 callers (cross-cutting);
- the sqlx decode churn → cache per-bot item-ctx / random-mgr KV instead of a DB round-trip per call
  (those `block_anywhere` paths are also a *latency* cost on the tick) — touches the item/DB layer
  that is under active in-memory rework;
- the movement broadcast → share the packet across observers (Arc/by-ref send) instead of
  `clone()`-per-observer — a change to the send API.

These are worth doing but each is a scoped project; pick per appetite rather than grinding marginal
edits.

## CPU profile — perf, 2026-06-23 (120 bots)

Allocation work plateaued, so we profiled CPU (the tick p99/max are the real signal). samply captured
but failed to symbolicate the 244 MB static binary (frames came back as raw addresses), so we used
`perf` directly:

```fish
sudo sysctl kernel.perf_event_paranoid=1 kernel.kptr_restrict=0 kernel.perf_event_mlock_kb=65536
perf record -F 999 -p <PID> -o perf.data -- sleep 45
perf report -i perf.data --stdio -g none --sort overhead,symbol
```

**Baseline self-time** (120 bots, ~99.6% of CPU on the `tokio-rt-worker` map tasks):

| subsystem | ~% CPU |
| --- | --- |
| std HashMap **SipHash** (`sip::Hasher::write` + `hash_one`) | **~33%** |
| C++ nav raycasting (`Ray::IntersectBoundingBox` 17%, `RayCast` ~7.5%, `random_between_0_and_1` 8.8%, vec/matrix math) | **~37%** |
| `entities_near` scan loop (self) | 7.2% |
| our AI/tick (`ai_tick`, `talent_point_budget`, `tick`, bt) | ~4% |

Allocation was never the bottleneck — two-thirds of CPU was hashing + C++ navmesh raycasting.

### Fix + verified: foldhash for the spatial grid

The grid maps (`Map::entities`, `cells`, inner guid `HashSet`) are keyed by server-minted integer ids
(`ObjectGuid`, `CellPair`) — no attacker input — so SipHash's DoS resistance is pure overhead.
Switched them to `foldhash::fast::RandomState`. Re-profiled on the identical 120-bot scenario:

| | before | after |
| --- | --- | --- |
| `sip::Hasher::write` | 14.8% | 1.8% |
| `hash_one` (sum) | ~18.4% | ~6.4% |
| **total hashing** | **~33%** | **~8%** |
| world tick p50 / p99 | ~31 ms / ~335 ms | **~14 ms / ~180 ms** |
| bot tick p50 | ~22 ms | **~12 ms** |

~25 points of CPU recovered and **tick latency roughly halved**. The residual 1.8% SipHash is other
(non-grid) HashMaps still on the std hasher — convert the hot ones if they surface.

### Remaining #1: C++ nav raycasting (~40%)

Now dominant: `random_between_0_and_1` (21%), `Ray::IntersectBoundingBox` (14%), `RayCast` (~4%) — the
namigator LoS raycasts behind `nav.random_point_around` (creature wander-point selection, run when a
player/bot is near). rustc PGO can't touch C++. Levers: throttle/cache wander-point selection (fewer
raycasts per creature), or build the Recast/Detour TUs at `-O3 -march`. (Also ~14.5% in an
unsymbolized low-offset address — likely the allocator/libc.)

### Fix + verified: throttle the navmesh wander raycasts

Every observed creature's wander leg ran `nav.random_point_around` →
`find_random_point_around_circle` (rejection sampling, many raycasts). Throttled it to 1 leg in 3
(`NAV_WANDER_RAYCAST_ONE_IN`); the other legs take the existing cheap origin-anchored shortcut (both
arms pick around the fixed spawn origin, so no drift — only spawn-z vs mesh-z on the throttled beat).
Re-profiled on the identical 120-bot scenario:

| | post-foldhash | post-throttle |
| --- | --- | --- |
| `random_between_0_and_1` (wander RNG) | 21.1% | 9.9% |
| `Ray::IntersectBoundingBox` | 14.1% | 12.3% |
| nav total (relative) | ~41% | ~30% |
| total samples (≈ CPU used) | 11,064 | 9,073 (**−18%**) |
| world tick max | ~800 ms | ~520 ms |
| bot tick max | ~6.2 s | ~2.4–3.3 s |

Adjusting for the 18% fewer total samples, **nav CPU fell ~40% in absolute terms**, the wander RNG more
than halved, and tail tick latency dropped. The residual `IntersectBoundingBox` is shared with
pathfinding/LoS (not throttled — correctness-sensitive). `entities_near` is now the #1 self-time site
(~14%). New minor site: `tinfl_decompress` (~4%, zlib inflate — likely nav-tile/terrain
decompression) — candidate for a future look.

### Cumulative result (this branch vs the original baseline)

Two verified CPU wins compound: **foldhash** (hashing 33%→8%) + **wander-raycast throttle** (nav
~40% absolute reduction). Tick latency went from world p50 ~31 ms / p99 ~335 ms to **~14 ms / ~180 ms**,
and total CPU under 120-bot load is materially lower. Plus the earlier `entities_near` allocation
presize (−52% whole-server allocation churn).

## Follow-ups (not yet built)

PGO, `opt-level`/`target-cpu` tuning, C++ (namigator) optimization, and wire-path profiling with
real `../mangos-tools` clients are deferred — see the plan's "Deferred" section.
