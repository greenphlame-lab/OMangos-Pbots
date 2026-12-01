# Playerbots integration — design (iteration 2)

- Status: Draft / Proposed
- Date: 2026-06-18 (supersedes iteration 1, 2026-06-14)
- Scope: target architecture for bringing the WIP Rust playerbots AI into OMaNGOS as
  first-class workspace crates and hosting it natively. **Forward-looking — no bot code lands
  until the core port reaches parity (see Prerequisites).**

> **What changed since iteration 1.** Iteration 1 proposed a per-map *decider task* reading an
> *eager per-bot snapshot*, with bot writes as commands plus *pre-flight predictions*, and the
> 78k-LOC AI kept untouched behind an `Arc`-free seam. Two things broke that: (a) the real
> `World` trait has ~14–21 **unbounded spatial/world queries** an eager snapshot cannot serve,
> and (b) the constraints were loosened — the AI may now be refactored freely *as long as the
> behaviour tree is preserved*, and it is wanted as a first-class, performant, statically
> dispatched part of this repo. The decider + snapshot + prediction architecture (old D1/D2/D9)
> is therefore **replaced by in-map synchronous ticking**. Decisions D4/D5/D8 and the locomotion
> approach carry over.

## Mission & vision

**North star: a bot should be indistinguishable in spirit from a real player** — someone
inhabiting the world with their own purpose, *and* someone who can clear group content on their
own. Not an NPC on rails; not a buff-bot trailing a master. The ambition is total: **anything a
vanilla player can do, a bot can do** — leveling, professions, 5-mans, every raid, the world
bosses, and battlegrounds. Two pillars:

1. **Alive in the open world.** When a player flies over a zone or stands in a city, the bots
   they see *read as people doing their own thing* — a herbalist roaming for nodes, a miner out
   in the hills, a fisher at the lake, someone questing in-band. Purpose is **stable** (held for
   tens of minutes, not flipped every few seconds) and driven by the bot's own
   class/race/professions/level. What matters is the **impression of intent** — looking
   purposeful beats perfect mechanics. The detailed behaviour design for this pillar lives in the
   port's `LIVING_WORLD.md`; this section is its home in the integration design and extends it to
   the second pillar.

2. **Autonomous in group content.** Bots **form and join groups, travel to and navigate
   dungeons/raids (and BGs), hold a role** (tank / heal / dps), and **clear real encounters on
   their own** — reacting to the *actual scripted boss mechanics*, not a canned routine — with no
   human babysitting. A full bot party, or a mixed player+bot party, should be able to down a
   boss. A designated leader (default: the main tank) drives the run and **explains the tactics
   in raid chat for the human followers** — so a bot-led raid also carries *inexperienced*
   players through content. Full design:
   [`docs/design/playerbots-group-content.md`](../design/playerbots-group-content.md).

Cross-cutting commitments:

- **They are players to the rest of the system.** Real accounts + real characters through the
  normal login / map-routing / group / guild / chat path (D4) — the server treats a bot like any
  client, so their presence is faithful by construction, not special-cased.
- **Cooperative, not adversarial.** Bots are server-side company for PvE (and PvP). Reading
  authoritative game state to play *correctly* — e.g. real boss phase (D11) — is faithful, not
  cheating; PlayerBots' C++ had the same in-process access.
- **The architecture serves the mission.** In-map synchronous ticking (D1) exists so reactions
  are exact and timely; ground-truth phase reading (D11) so encounter decisions match reality;
  static dispatch + low allocation (D2/D9) so a *populated, living* world stays within tick
  budget. The decisions below are the *how*; this is the *why*.

## Status & prerequisites

This is a **design document, not an implementation plan to execute now.** No bot code is added
until the cmangos→Rust core port reaches sufficient parity — bots can only drive systems that
already exist natively: server-side movement/splines, spell casting + `CheckCast`-style
validation, combat, inventory/equip, vendor/loot, quests, groups/guilds/chat, and character
create/load/save. The phased roadmap is **future work**, sequenced to begin once the core is
ready; the go decision for Phase A is the maintainer's.

## Context

The Rust PlayerBots port is a native rewrite of the CMaNGOS `cmangos/playerbots` module at
`<upstream>/src/modules/PlayerBots`: a behaviour-tree AI engine, class rotations, raid encounters,
factory, item pool, chat commands, and random-bot manager.

**Where it lives.** The port is in this workspace: `crates/playerbot` contains the AI,
`crates/playerbot-world` defines its world seam, and `crates/playerbot-host` provides the native
in-map adapter. It is Rust-only and has no C++ bridge or external Rust workspace dependency.

### The seam, as it really is (informs every decision below)

- **`World` is 288 methods, all `&self`** (`crates/cmangos/src/world.rs:50`). The `&self` shape
  is an artifact of the C-ABI/FFI origin (the FFI impl mutates via interior state). ~132 pure
  reads, ~42 fire-and-forget commands, ~69 transactional `factory_*`/lifecycle ops.
- **~14–21 reads are unbounded spatial/world queries:** `get_nearby_units(range, hostile)`,
  `get_nearby_npcs`, `get_nearby_lootable`, `get_nearby_gatherables`, `get_nearby_enemies`,
  `find_travel_dests`, `nearest_taxi_node_pos`, `nearby_gameobject_by_entry`, `nearest_*`. They
  take runtime range params and return live, variable-length entity lists. **An eager per-bot
  snapshot cannot serve these** — this is the hole that sank iteration-1's D1.
- **List returns are owned, not borrowed.** `OwnedList<'a, T>` (`crates/cmangos/src/owned.rs`)
  carries a `Free` enum: `Ffi(callback)` | `Boxed` | `Empty`. The `Boxed` variant is a plain
  `Box<[T]>`. Because returned lists own their buffer, they do **not** borrow `World` — which is
  what makes a `&mut self` trait tractable (see D2).
- **`MockWorld` is a partial proof:** it implements 164/288 methods in pure Rust (in-memory
  `RefCell<MockState>`); the other 124 are default stubs. The implemented set covers the core
  combat/movement/cast/threat/aura/inventory/factory paths and is the AI's **regression net**.
- **The AI is single-threaded, synchronous, per-call.** `crates/playerbot` has no async, spawns
  no per-bot threads, holds no long-lived borrows of `World` across calls; every interaction is
  one trait-method call. Global state is limited to a group registry and a random-factory
  singleton.

### OMaNGOS architectural facts

- **Actor-per-map** (ADR 0001): each `Map` is a single-threaded Tokio task owning `&mut` all its
  entities; the outside world talks to it only via `MapCommand` over an `mpsc` channel. No
  `Arc<Mutex>`. Maps run in parallel. The 500 ms tick drives periodic systems; `MapCommand`s are
  processed event-driven as they arrive.
- **The map is the single writer of its own state** — non-negotiable.
- **Immutable shared data** (DBC/spell/item stores, navmesh, terrain) is `Send + Sync`.
- **Per-map nav is `&mut self`** (`nav::Map::{line_of_sight,height_at}`; namigator isn't
  free-threaded per query) — fine here, since the bot's `World` impl runs *inside* the map task
  that already owns the nav handle.

## Decisions

### D1 — Hosting: in-map synchronous tick *(supersedes iteration-1 D1/D2/D9)*

Each bot's behaviour tree ticks **synchronously inside its owning map task**, through a single
`World` impl with direct access to the map's `&mut` state and spatial index — exactly how C++
CMaNGOS ticks bots inside the world update. This **deletes** the per-map decider task, the eager
snapshot + `watch` channel, the `SnapshotWorld`/`LiveWorld` split, and **all pre-flight
prediction**. Consequences:

- The AI gets **real synchronous read-after-write** — it never branches on a faked
  `can_cast`/`has_los`/`can_reach` (iteration-1's Risk P is gone).
- The **unbounded spatial queries are served directly** off the map's spatial index — the hole
  is closed for free.
- It is **more** faithful to "the map is the single writer": bot writes go through the same
  `&mut Map` as everything else.
- **No snapshot DTOs at all** *(decided 2026-06-19, supersedes the "POD snapshot types" in the
  Files-inventory below).* Because the AI ticks in-map with direct live access, there is no task
  boundary to ferry a snapshot across and no reason to materialise one. The `World` seam therefore
  exposes **granular live accessors** (`unit_health(u)`, `unit_is_casting(u)`,
  `unit_current_target(u)`, …) read straight off map state, rather than `get_unit_snapshot(u)` →
  `BotUnitSnapshot` / `get_snapshot()` → `BotWorldSnapshot`. The `BotUnitSnapshot` /
  `BotWorldSnapshot` structs and the `snapshot`/`unit` accessor modules are dropped; the AI's
  former `snapshot.field` reads become `world.field(u)` calls (HP%/mana% etc. become default
  methods on `World`). The lightweight `BotPlayerSnapshot` (account online/level state) is *not* a
  live-state DTO and is kept for the random-bot manager.

**Trade-off:** bots share their owning map's thread (maps still run in parallel with each
other). This is how C++ CMaNGOS scales to hundreds of bots, and a bot tick is mostly cheap
boolean checks at a ~200 ms cadence.

**Parallel decider (Model A, built).** The escape hatch above tripped: at the ~2000-player target the
single-threaded per-map tick is the scaling wall, and bot behaviour-tree reasoning is ~22% of that
thread's CPU (flamegraph-measured). So bot *cognition* now runs off the map thread. `MapState` was
split into `MapState { sim: MapData, nav, los_cache, map_script }` — every `Sync` piece of the
simulation is `MapData`, the three `!Sync` machinery fields stay on the wrapper (a `const _` guard
asserts `MapData: Sync`). Each tick, `MapBotHost::tick_bots` runs three phases over an LOD-selected
cohort: **prepare** (serial, live map — factory / spec resync / master), **decide** (a scoped
`std::thread::scope` worker pool, each worker borrowing `&self.sim` and a disjoint `&mut BotState`, the
behaviour tree recording `BotIntent`s read-only), then **apply** (serial, live map — replay each
intent, re-validating like a late client packet). `block_in_place` frees the map's tokio worker for
the decide window, so sibling maps keep running. The residual map-thread stall is the decide window,
bounded by `BOT_TICK_BUDGET_MS` and shrinking with worker count (~22% → ~22%/workers). The five nav
reads (`units_near` / `has_line_of_sight` / `can_reach` / `safe_position` / `bot_flee_position`) run
for real off the map thread against a `Sync` `nav::LosView` — a `Copy` borrow of the map's resident
tile geometry (`Arc<CollisionBvh>` / mesh handles, all `Sync`), lent to the workers alongside `&sim`;
it fails open where a tile isn't resident, exactly like the inline `*_loaded` reads. (Only
`bot_av_endgame_target` still degrades to `None` — it needs a `&MapState`-recursive BG read.) Cast
targets are still re-validated for LoS on apply, so a through-wall pick is dropped at cast time, never
fired. Chosen
over the zero-stall Model B (an owned `ArcSwap` snapshot bots read fully off-thread) because A needs no
new `Clone` and no field copy; B stays a delivery-swap away if the residual stall ever justifies it.

### D2 — `World` becomes `&mut self`; AI generic over `W: World` *(new)*

To mutate map state during the in-map tick without interior mutability, the `World` trait is
refactored from `&self` to **`&mut self`** on all methods. The native impl mutates the owned map
state directly; `MockWorld` drops its `RefCell` for plain `&mut` fields. This is tractable
precisely because `OwnedList` returns are **owned** — a loop like
`for u in world.get_nearby_units(..) { world.cast_spell(u, ..) }` reborrows `world` cleanly,
since the list does not borrow it.

The AI is made **generic over `W: World`** (`Ctx<W>`, `Node<W>`, `BotState<W>`), monomorphized
per server binary. The node tree stays `Box<dyn Node<W>>` (a behaviour tree is inherently a
runtime-composed heterogeneous tree; that dispatch is cheap and orthogonal). Per binary `W` is
one concrete type, so **the in-map `World` impl inlines fully** into the AI — no vtable hop on
`cast_spell`/`get_nearby_units`. This is also the only clean fit for the multi-binary topology
(D3): the AI crate stays 100% host-agnostic.

*Rejected:* keeping `&self` + a scoped `RefCell<&mut MapState>` adapter (avoids the AI diff but
introduces an interior-mutability island — declined); `enum_dispatch` over an `AnyWorld` enum
(the enum must name every per-expansion host impl, which live in crates the AI must not depend
on — breaks layering); `&mut dyn World` (forfeits inlining).

The `&mut self` + generic-`W` changes land in **one mechanical, behaviour-preserving pass**,
gated by the `MockWorld` test suite (`cargo nextest -p playerbot`). Green proves the signature
changes didn't alter decision logic; full 288/288 mock coverage is **not** required for a
signature refactor.

### D3 — Topology: first-class workspace crates in OMaNGOS *(supersedes iteration-1 D3)*

The bots are part of *this* port, shared by multiple server binaries (vanilla now, TBC/WotLK
later), **not** a submodule or external project. Vendor as workspace crates:

- **`crates/playerbot-world`** — the `World` trait (granular live accessors, no snapshot
  returns) + POD query-result/id types + `OwnedList` (FFI-free; the former `cmangos`, with
  `cmangos-sys`/`VtableWorld` stripped). Plus `MockWorld` behind a `mock` feature.
- **`crates/playerbot`** — the behaviour-tree AI, generic over `W: World`.
- **`crates/playerbot-host`** — the native in-map `World` impl, the snapshot-free adapters, the
  per-bot scratch buffers, command translation for off-map actions, the global bot-manager task,
  and the sqlx DB impls. Implements a `BotHost` trait defined in world-core.

The `World` trait is the seam that lets **one AI serve multiple server binaries**, each
supplying its own concrete `World` impl. `cmangos-sys`, `VtableWorld`, and `cpp_wrapper/` are
**not** vendored — the native impl replaces them.

`world-core` stays bot-agnostic. Under the `playerbots` feature it gains an optional dep on the
lightweight `playerbot-world` types, feature-gated bot-session plumbing, and the `BotHost` trait
the binary injects at `world::spawn(...)` (the `content::registry()` pattern, one arg over).

### D4 — Bot identity & accounts *(carried from iteration 1, unchanged)*

Bots are **real accounts + real characters**, reusing the existing character create/load/save
path. The realmd `account` table gains a **`type` enum column** (`player` | `bot`, default
`player`) so the manager can enumerate/own bot accounts. A bot becomes a live `Player` via the
normal login path with a **sink `SessionSender`** (no socket; outbound SMSG dropped), so it
flows through the same login / map-routing / group / guild machinery as a real player. The map
still relays the bot's state to nearby real players' sessions.

### D5 — Data layer: faithful DB, caches rebuilt *(carried from iteration 1, unchanged)*

Postgres + compile-time `sqlx::query!` + offline `.sqlx`. Bot DB code lives in `playerbot-host`
(holds the `PgPool`), on the manager task / at startup — **never on the per-tick hot path**.
Per-bot inventory/skill/quest reads come from the live `Player`, not SQL.

- **Runtime state** (`ai_playerbot_random_bots`) → a new characters-set migration + sqlx queries.
- **Reference data** (name pools, guild/arena names, weight scales, enchant recs, named
  locations, travel-node graph) → migrations with seeds transpiled from `playerbots/sql/`,
  loaded into in-memory `Arc` stores at startup.
- **Derived caches** (equip/rarity/random-item/teleport) → rebuilt in RAM each boot.

### D6 — Management tier *(carried from iteration 1, simplified)*

A single global **bot-manager Tokio task** in `playerbot-host` owns the population policy, the
event KV store, and login staggering. It logs bots in/out through world-core's `WorldHandle`
(sink session), so bots flow through the same machinery as real players.

**Simplification under D1:** there is no per-map decider to hand bots to — the map task simply
**ticks any bot `Player`s it owns, inline**, via the `BotHost` hook. Re-roll/refresh are issued
as `MapCommand`s.

### D7 — Bot writes reuse the map's internal apply-methods *(carried from iteration 1, reframed)*

With in-map `&mut` access, bot writes call the **same internal map apply-methods the client
opcode handlers call** (a cast is a cast), not the `MapCommand` *envelope* — even more direct and
faithful than iteration-1's "emit the same MapCommand variants," and zero round-trip. New
feature-gated `MapCommand` variants remain only for *manager*-driven, off-map actions
(`SpawnBot`/`DespawnBot`/manager teleport/`RunFactory`).

### D8 — Provenance: PlayerBots as a second pinned oracle *(carried from iteration 1)*

Pin a `cmangos/playerbots` checkout as a **second oracle** beside the classic-core one (a row in
the `MAPPING.md` upstream-sources table; sha in `UPSTREAM_SYNC.md`). The vendored AI keeps its
dense `PlayerBots …` doc-comments; the `playerbot-host` adapter ports CORE behaviour (CheckCast-style
validation, server movement) under the normal `// upstream: classic/src/...` namespace.

**Note:** the `&mut self` + generic-`W` refactor structurally forks the AI from PlayerBots, so ongoing
PlayerBots AI syncs become manual re-threads. Accepted — the AI is now *our* crate, maintained here.

### D9 — Performance & low allocation *(new)*

- **Static dispatch (D2)** gives inlining of the in-map `World` impl — the primary win.
- **Low allocation on the hot path:** the per-tick spatial reads currently allocate a `Box<[T]>`
  every call. Back them with **reusable per-bot scratch buffers / `SmallVec`** so a steady-state
  tick is allocation-free — rather than rewriting the BT's list-consuming call sites into
  visitors (which would perturb the preserved behaviour tree). Drop `OwnedList`'s FFI `Free`
  variant (no FFI in our host).

### D10 — Feature gate: `playerbots`, enabled by default *(new)*

A `playerbots` Cargo feature gates the bot crates, the in-map `BotHost` hook in world-core, and
the binary wiring. It is **enabled by default** (bots are part of the standard product — see
`LIVING_WORLD.md` in the port). Feature-**off** compiles to a **clean no-op** (zero-cost absent
hook, no bot code compiled), for minimal/fast builds and the CI matrix. `check.sh` builds + tests
**both** on and off; the `.sqlx` cache includes feature-on queries.

### D11 — Bots read authoritative boss phase via InstanceData *(new)*

Bots make better encounter decisions by reading the **boss script's authoritative phase**
instead of re-deriving it. Today each bot encounter module keeps a *parallel, inferred* phase —
e.g. `naxxramas/kel_thuzad.rs` has its own `KtPhase` updated from boss health% + timers
(`phase_id()` → `phase_bt()`), which can drift/lag the real scripted phase. The native boss
script already holds the truth, and OMaNGOS already has the publish/read channel:
`InstanceData::set_data(kind, value)`/`get_data(kind)` (`world-core/src/scripts.rs:561–563`,
upstream `ScriptedInstance::SetData/GetData`).

- **Mechanism:** expose the existing `get_data` through the `World` seam, read-only for bots
  (`world.instance_data(slot) -> Option<u32>`). Phased native raid bosses publish their live
  phase via `set_data(PHASE_SLOT, phase)` on each transition. The bot encounter `phase_id()`
  reads ground-truth and **falls back to its current inference** when unpublished — no
  regression. Chosen over a new semantic `EncounterState` API (gold-plating over the raw phase
  id the bot already keys on) and over a per-boss `CreatureScript::encounter_phase()` accessor
  (no consumer — there are no bot world-boss encounter strategies yet; add that accessor *with*
  the first such encounter, not before).
- **Nearly free under D1:** in-map ticking puts the bot's `World` impl in-process with the live
  boss script + instance state, so the read is exact (no snapshot/lag).
- **Content stays bot-agnostic** (mirrors the `world-core` rule): the native script publishes
  generic state, exactly as it does for doors; bots are just another reader. The native→bot
  phase-id mapping lives on the **bot** side and is pinned by a test; `content`/`world-core`
  never depend on `playerbot`. The per-instance `PHASE_SLOT` numbering is the small
  producer/consumer contract.
- **Coverage:** all current bot encounters (Naxx, BWL, AQ20/40, MC, ZG, Onyxia) are instanced,
  so `InstanceData` covers 100% of them with **zero new content-side trait surface**.
- **Not "cheating":** cooperative server-side PvE AI; PlayerBots' C++ had the same in-process access.

## Implementation grounding (verified against the current tree)

- **Map actor loop:** `crates/world-core/src/world.rs` `run_map`/`spawn_map` (~`world.rs:7350`),
  a `tokio::select!` over `rx.recv()` and `time::interval(TICK_INTERVAL)`. The in-map bot tick is
  driven from here on a configurable bot-AI interval (default ~200 ms).
- **The injection seam already exists:** `world::spawn(...) -> WorldHandle` (`world.rs:3506`);
  `content::registry()` (`crates/content/src/lib.rs:30`). `BotHost` is the same pattern, one arg
  over.
- **Sessions are just channels:** `SessionSender = mpsc::UnboundedSender<Outgoing>`
  (`world.rs:1926`); login is `world.login(player, session_tx)` (`world.rs:3487`). The sink
  session = create the channel, hand `session_tx` to `login`, drain+drop `session_rx` — no core
  change required.
- **Server-side movement is guid-agnostic:** `creature_move_point` (`world.rs:15808`),
  `step_follow`/`start_follow`/`tick_follows` (`world.rs:15584/15375`), `chase` (`world.rs:13096`)
  act on `self.map.get(guid)` (any `Entity`) and emit `SMSG_MONSTER_MOVE`; the taxi path already
  drives a *player* guid this way (`world.rs:18011`).
- **The AI is already FFI-decoupled:** `playerbot` depends only on `cmangos`; `MockWorld`
  (`crates/cmangos/src/mock.rs`, pure-Rust) is the regression net that survives the FFI strip.
- **Cross-map social is in the world registry:** `WorldHandle::{group,guild,who,social,whisper,
  channel}` (`world.rs:3444`); the map task holds the `WorldHandle` and forwards social verbs.

## The one-time refactor (in the to-be-vendored AI)

Mechanical, behaviour-preserving, guarded by `cargo nextest -p playerbot`:

- `World` trait: `&self` → `&mut self` on all 288 methods.
- Thread `W: World` through the AI — **confirmed shape (see below):** `TickContext<'a, W>`
  (`interface: &'a mut W`), `BtNode<W>` (`fn tick(&self, ctx: &mut TickContext<'_, W>)`),
  `BotState<W>`/`BotTrees<W>` (own `Box<dyn BtNode<W>>`), and the two leaf closure types
  (`Condition.check`, `ActionLeaf.execute`). `BotState` **drops** its owned `Box<dyn World>`
  (state.rs:147) — the map supplies `&mut W` per tick: `tick<W: World>(bot: &mut BotState<W>,
  world: &mut W, …)` builds `TickContext { interface: world, … }` (one disjoint field-borrow of
  bot vs. external world to handle).
- `MockWorld`: drop `RefCell`, plain `&mut` fields.
- `OwnedList`: drop the FFI `Free` variant; spatial reads use reusable scratch buffers/`SmallVec`.
- Strip `cmangos-sys`/`VtableWorld`/FFI from the vendored crates.
- Leave `LoginWorld` (`cmangos/src/login_world.rs:52`) and `ItemWorld` (`item_world.rs:73`) as
  `&dyn` — cold-path seams (login manager, item pool), not the per-tick BT; the host implements
  them, no generic-`W` needed.

### Node-trait shape (confirmed in `crates/playerbot`)

The generic-`W` refactor is concentrated, because `World` is threaded only through the context,
never node signatures:

- **`BtNode` trait** (`engine/bt_nodes.rs:30`): `fn tick(&self, ctx: &mut TickContext<'_>) ->
  BtResult`. Nodes are **`&self`**, stateless, allocated once, reused every tick (zero-alloc tick
  — aligns with the low-alloc goal; scratch buffers live in `TickContext`/host, not nodes). Only
  **~10 node types** (`Sequence`/`Selector`/`UtilitySelector`/`CooldownGate`/`Condition`/
  `ActionLeaf`/`PhaseSelector` + 2 in combat/noncombat); **10 `impl BtNode`, 27 `dyn BtNode`**
  sites total.
- **`TickContext<'a>`** (`engine/context.rs:20`) holds `interface: &'a dyn World` (line 33). Node
  bodies call `ctx.interface.*` / `TickContext` helpers — they never name `World`.
- **Leaves are closure-based** (`bt_nodes.rs:187,203`): `Condition.check: Box<dyn
  Fn(&TickContext)->bool>`, `ActionLeaf.execute: Box<dyn Fn(&mut TickContext)->BtResult>`.
  Strategy authors write `|ctx| ctx.interface.cast_spell(..)` — `W` is inferred, never spelled.
  So the `<W>` DX tax is **near-zero**: it lives in ~10 node defs + `TickContext` + `BotState`
  plumbing, not in the 78k LOC of strategy/encounter content.
- The node trait **stays object-safe** as `dyn BtNode<W>` (`W` is a trait *type param*, not a
  generic method) → per binary `W` concrete → the in-map `World` impl inlines through
  `ctx.interface.*`.

## Phased roadmap (future work — begins once the core port is ready)

Each phase compiles green under `check.sh` with the `playerbots` feature on **and** off. Phase A
can only start once the prerequisite native systems exist.

- **A — Vendor + refactor + feature scaffold + `account.type` migration.** Vendor
  `playerbot-world` (FFI-stripped), `playerbot` (AI), and an empty `playerbot-host` + `BotHost`
  stub. Do the one-time `&mut self` + generic-`W` refactor; `MockWorld` regression net green. Add
  the `playerbots` feature (default-on) to world-core + binary. Add the realmd `account.type`
  migration; regen `.sqlx`. Register both oracles in `MAPPING.md`/`UPSTREAM_SYNC.md`.
  **Verify:** `check.sh` green feature on+off; `cargo nextest -p playerbot` green; `sqlx
  prepare --check` clean.
- **B — BotHost hook + sink session + one static bot.** `BotHost` trait + extra `world::spawn`
  param; feature-gated `WorldCommand::SpawnBot/DespawnBot`. Host loads a real bot character,
  makes `(session_tx, session_rx)`, calls `WorldHandle::login`, drains+drops `session_rx`.
  **Verify:** e2e — bot appears, a real player sees it, despawn clean.
- **C — In-map tick + native `World` impl (trivial strategy).** Drive the BT from the map loop on
  the ~200 ms bot interval; implement the `World` trait natively over the map's `&mut` state +
  spatial index + nav handle; per-bot scratch buffers. **Verify:** a trivial strategy ticks
  in-map; a bot performs one observable action; no extra task spawned per map.
- **D — Port `World` methods by subsystem.** Order: movement (server spline, Risk M) → combat →
  inventory/equip/loot/vendor → quests/gossip/NPC → social/chat (forward via map→`WorldHandle`) →
  lifecycle. Each method maps to the map's internal apply-method. **Verify:** per-subsystem e2e.
- **D.enc — Encounter phase read (D11).** Expose `instance_data(slot)` on the seam (reads the
  map's `InstanceData::get_data`); add `set_data(PHASE_SLOT, phase)` publishing to the phased
  native raid bosses in `crates/content`; switch bot encounter `phase_id()` to read ground-truth
  with inference fallback; pin the native→bot phase-id mapping with a test. **Verify:** a bot's
  `phase_bt` follows the real scripted phase (e.g. Kel'Thuzad add-waves → active) instead of
  inferring it.
- **E — Factory & lifecycle.** Run `factory_*`/re-roll/lifecycle synchronously in-map (they're
  infrequent and fit the tick budget) or at bot creation pre-map-entry. **Verify:** a re-rolled
  bot ends with valid gear/stats/spells.
- **F — DB-backed subsystems + migrations.** `ai_playerbot_random_bots` KV; reference-data
  migrations+seeds from `playerbots/sql/`, loaded into `Arc` stores at boot; derived caches
  rebuilt in RAM; regen `.sqlx`. **Verify:** stores load at boot; `sqlx prepare --check` clean
  feature-on.
- **G — Global bot-manager + population.** Population policy, KV, staggered logins via
  `WorldHandle`. **Verify:** population logs in over time, distributes across maps, persists KV;
  soak-test visibility/packet cost and per-map tick budget.

## Gaps & risks

- **M (biggest) — locomotion.** Server-driven `SMSG_MONSTER_MOVE` spline path
  (`creature_move_point`/`start_follow`/`chase`/`tick_follows`), guid-agnostic, already driving a
  player guid for taxi (`world.rs:18011`). **Never** client-driven `move_player`; never
  synthesize `MSG_MOVE_*`. Validate in Phase D that a non-taxi player spline renders for
  observers (golden capture if available).
- **Tick budget.** In-map ticking puts bot AI on the map thread. Mitigated by static-dispatch
  inlining (D2/D9), allocation-free ticks (D9), the ~200 ms cadence, and PlayerBots' internal
  reaction-time throttle. If a populated map's tick exceeds budget, the escape hatch is a
  parallel decider — built only on a measured failure (D1).
- **Refactor fidelity.** The `&mut self` + generic-`W` pass is large and mechanical. The
  `MockWorld` suite is the gate; the 124 currently-stubbed methods don't block a *signature*
  refactor but should be filled in as Phase D ports each subsystem (so the regression net deepens
  alongside the native impl).
- **`<W>` DX tax.** Leaf-node authors carry one `<W>` bound. Mitigate with per-binary type
  aliases and keeping bounds in the framework layer.
- **Social impedance.** The in-map impl reaches cross-map social via the map's `WorldHandle`
  (single forwarding point) — no parallel path.
- **Raid-warning chat (small core dependency for the pillar-2 coaching feature).** The
  group-content moonshot has the raid leader narrate tactics for human followers; the right
  channel is `CHAT_MSG_RAID_WARNING` (the on-screen flash), which currently has **no handler**
  (only the config gate `config.rs:916-917`; no `chat.rs` raid-warning kind). Small additive
  handler — not a refactor. See
  [`docs/design/playerbots-group-content.md`](../design/playerbots-group-content.md) →
  Moonshot readiness. (The rest of the raid substrate — groups/raid-convert/markers/ready-check/
  loot/raid-chat — already exists in `world-core`.)
- **V — sink-session cost.** The map still serializes the bot's self-directed `Outgoing` before
  the sink drops them. Start with a cheap drain (move+drop); add a feature-gated `is_sink` fast
  path that skips building self-directed packets only if soak shows cost.
- **Scope.** ahbot → **DONE** (the standalone server-side AuctionHouseBot is ported in
  `crates/playerbot/src/random_mgr/ahbot/`, driven by the random-bot manager tick; v1 shipped, v2
  history/multipliers/mail deferred — see the AHBot row in `MAPPING.md`). Travel-node pathing →
  load in Phase F. RTSC file-IO methods → re-target to `tracing`/an in-memory buffer (tracing-only
  ethos; the trait defaults returning `false`/`None` are "absent," not placeholders).

## Files inventory (representative — for the eventual implementation)

**Create:** `crates/playerbot-world/` (World trait with granular live accessors, owned list, id +
query-result POD types,
`mock.rs` behind a `mock` feature); `crates/playerbot/` (AI, generic over `W`);
`crates/playerbot-host/` (`lib.rs` BotHost impl, native `world_impl.rs`, scratch buffers,
`manager.rs`, `db.rs`); a realmd migration for `account.type`; a characters migration for
`ai_playerbot_random_bots` + reference-data migrations/seeds.

**Modify:** `crates/world-core/src/world.rs` (feature-gated `BotHost` trait, extra `spawn`
param, in-map bot-tick in the map loop, off-map `MapCommand` variants, social-verb forwarding);
`crates/world-core/{lib.rs,Cargo.toml}` (the `playerbots` default-on feature + optional
`playerbot-world` dep); `bin/vanilla-world/src/server.rs` (inject `BotHost` into `spawn`,
config); `bin/vanilla-world/src/e2e.rs`; `check.sh` (feature on+off); `docs/porting/
MAPPING.md` + `UPSTREAM_SYNC.md` (second oracle); `.sqlx/` (regen feature-on).

**Not vendored:** `cmangos-sys`, `VtableWorld`, the `cpp_wrapper/` C++ glue, and the FFI
`real.rs` adapters — their behaviour is re-authored as the native `World` impl + `db.rs` sqlx in
`playerbot-host`.

## Verification (end-to-end, when implemented)

- `./check.sh` green with the feature **off and on** (fmt, taplo, clippy `-D warnings`, check,
  nextest, doc tests, ast-grep, typos).
- `cargo nextest run -p playerbot` green throughout the refactor (AI semantics preserved vs
  `MockWorld`).
- `cargo sqlx prepare --check` clean with `--features playerbots`.
- e2e in `bin/vanilla-world/src/e2e.rs`: a bot logs in via the normal path, is visible to
  a real player, moves via server-spline, casts/attacks, is re-rolled by the factory, and a
  configured population logs in and distributes across maps.
- Perf smoke: a populated map's tick stays within budget; steady-state bot tick allocates ~zero
  (allocation counter / `dhat` on `playerbot-host`).

## Open items for later iterations

- Exact `BotHost` trait surface (attach-map vs. per-bot hooks; the synchronous `run_factory`
  callback signature).
- ~~The `<W>` threading shape against the real node-trait structure.~~ **Resolved 2026-06-18:**
  the BT passes `World` via the `TickContext` blackboard, not into node `tick` — see
  [Node-trait shape](#node-trait-shape-confirmed-in-cratesplayerbot). Threading is concentrated
  in `BtNode<W>` + `TickContext<'a, W>` + `BotState<W>` + the leaf closures; strategy content is
  untouched.
- Bot config schema in OMaNGOS's TOML (the legacy `AiPlayerbot.*` keys → TOML mapping).
- Whether the KV store and reference data live in the `characters`/`vanilla` schemas or a
  dedicated `playerbot` schema.
- ~~A behaviour-design doc for pillar 2 (group-content autonomy).~~ **Written 2026-06-18:**
  [`docs/design/playerbots-group-content.md`](../design/playerbots-group-content.md) — leader +
  reactive-follower model, chat tactics as a *coaching channel for human followers*, the
  phase-by-phase run, coordination primitives, and the autonomous-full-clear moonshot with its
  decomposition. (Open sub-item: the coordinator/leader layer + per-instance coordination
  blackboard + chat-narration system are not built — the doc is the north star.)
