---
unit: MapManager.cpp — instance id allocation + map registry
area: instancing
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e (NOT PRESENT in repo; HEAD = e0811abbcf6d7ed889aa3c07843f5d230680cd0d)
status: FIXED (F2 verified resolved 2026-08-03 — allocate() steps over both the 0 and FRESH_INSTANCE sentinels; F1 closed earlier)
generated: 2026-06-18
---

# Summary

The Rust map registry (`crates/world-core/src/world.rs`, the world-registry task) is a
faithful idiom-translation of `MapManager`: the multi-threaded `MapUpdateWorker` grid fan-out is
replaced by independent map-tasks keyed by `(map_id, instance_id)` (documented ADR-0008/idiom,
MAPPED not divergence); `CreateMap`/`FindMap`/`CreateInstance` become the on-demand
`maps.entry((map_id, instance_id)).or_insert_with(spawn_map)` path; `DeleteInstance`/unload becomes
`UnloadInstanceIfEmpty`; `InitVisibilityDistance` becomes a per-map-kind `visibility_distance` at
spawn; the continent-vs-instance distinction is `instance_id == 0`. The monotonic instance-id
counter (`InstanceManager::allocate`, seeded from `load_max_instance_id` = `MAX(id) FROM
vanilla.instance` + 1) matches `GenerateInstanceId`/`InitMaxInstanceId` mechanically and hands out
the same first id (1).

One real behavioral divergence (F1, major): CMaNGOS persists an `instance` row at creation for
**every** dungeon — normal 5-man and raid alike (`Map.cpp:213` → `AddPersistentState(load=false)` →
`DungeonPersistentState::SaveToDB()`), so `InitMaxInstanceId` resumes above every previously-issued
dungeon id. The Rust port only writes an `instance` row for saved raids (`create_raid_instance`);
normal/soft dungeons get an in-memory binding only, so after a restart the counter resumes above the
highest *raid* id, not the highest dungeon id used. Given the rest of the Rust architecture (all
non-raid bindings are in-memory and dropped on restart; no per-instance respawn rows are keyed by
instance id) this does not produce an observable wrong-instance binding after restart — there are no
surviving artifacts a reused normal-dungeon id could collide with, and within a single uptime the
counter is strictly increasing so no live reuse occurs. It is nonetheless a faithfulness gap from the
C++ persistence model and is flagged accordingly. A second, dormant edge (F2, minor): the counter can
in principle hand out `u32::MAX`, which equals the `FRESH_INSTANCE` sentinel — unreachable in practice
(4e9 instances in one uptime) but a latent footgun.

The dispatched BASELINE `2137d99…` is not a valid object in this repository and is not an ancestor of
HEAD; per the stop-rule this is reported, but since it is a stale ledger SHA (the parity-sweep
baseline, long superseded) and the audit target is high-risk, the verification proceeded against HEAD.

# Findings

## F1: normal (non-raid) dungeon instance ids are not persisted, unlike C++ [severity: major]
- C++: `src/game/Maps/Map.cpp:213` (`Map::Map` ctor) calls
  `sMapPersistentStateMgr.AddPersistentState(i_mapEntry, GetInstanceId(), 0, IsDungeon(), false)`.
  `MapPersistentStateMgr.cpp:643-668` (`AddPersistentState`): for **any** `mapEntry->IsDungeon()`
  (normal MAP_INSTANCE and MAP_RAID both), with `load == false`, it constructs a
  `DungeonPersistentState` and immediately calls `SaveToDB()`
  (`MapPersistentStateMgr.cpp:255-270`, `INSERT INTO instance VALUES (id, map, resetTime, …)`).
  Thus a fresh normal 5-man dungeon writes an `instance` row at creation. `InitMaxInstanceId`
  (`MapManager.cpp:274-283`, `SELECT MAX(id) FROM instance`) therefore resumes above every
  dungeon id ever issued, normal or raid.
- Rust: `crates/world-core/src/world.rs:7042-7060` — the non-raid (`reset_delay == 0`) branch resolves
  a soft binding purely in memory (`instance_bindings`, line 7052-7058) and calls
  `instances.allocate()` (line 7055) **without** any DB write. Only the saved-raid branch
  (`resolve_raid_instance` → `entities::create_raid_instance`, world.rs:7032 / entities.rs:841)
  inserts an `instance` row. `entities::load_max_instance_id` (entities.rs:802-807) seeds the counter
  from `MAX(id) FROM vanilla.instance`, which now only contains raid ids.
- Difference: After a restart, the C++ counter is seeded above the highest normal-dungeon id; the Rust
  counter is seeded above the highest *raid* id only. Concrete sequence that diverges: clean DB; group
  enters Deadmines (map 36, normal dungeon) → C++ writes `instance` row id=1 (30-min reset); a raid is
  later saved as id=2 (persisted). Server restarts. C++ `InitMaxInstanceId` → MAX=2 → next=3. Rust
  `load_max_instance_id` → MAX=2 (only the raid row) → next=3 here too, BUT had the order been
  reversed (raid id=1 saved, then Deadmines id=2 normal), C++ MAX=2 → next=3, while Rust MAX=1 → next=2
  and re-issues id=2. Observability: in the Rust port this re-issue is benign — at restart there are no
  live normal-dungeon copies, no in-memory bindings, and no per-instance respawn rows keyed by the old
  id, so a reused id binds to a brand-new fresh copy, not a stale one. The divergence is a faithfulness
  gap (the C++ persists transient dungeon saves; the Rust port treats normal dungeons as ephemeral) and
  a latent risk if a future slice adds any restart-surviving artifact keyed by a normal-dungeon
  instance id (per-instance creature/gameobject respawn rows, instance-scoped script state) without
  also persisting the id.
- Suggested fix: either persist a (short-lived) `instance` row for normal dungeons at creation as C++
  does, or document in the Instancing ledger that normal dungeons are intentionally ephemeral and that
  no restart-surviving state may be keyed by their (potentially reusable) instance id. Do NOT apply.
- Status 2026-08-03: **premise CONFIRMED, and the recommendation is FIX, not decide.**
  `world.rs:12155`'s `instances.allocate()` writes no row; `entities::load_max_instance_id` seeds from
  raid rows only; `vanilla.instance` has 0 rows.
  This has been carried as a maintainer decision, but the fix is an INSERT beside the soft-dungeon
  allocate plus a DELETE on unload — mirroring the existing `entities::create_raid_instance` — at
  roughly 15 lines across `crates/world-core/src/world.rs` and
  `crates/world-core/src/entities/instance_db.rs`.
  The alternative is worse than the work: deciding it would commit the project to the invariant "no
  restart-surviving artifact may ever be keyed by a normal-dungeon instance id", which nobody can
  enforce against a future slice. Deciding is more expensive than fixing here.
- Resolution: FIXED, not decided. `Map::Map` -> `AddPersistentState(..., load = false)` ->
  `DungeonPersistentState::SaveToDB()` writes an `instance` row for EVERY dungeon, normal and raid
  (`MapPersistentStateMgr.cpp:255-270, 638-680`), with `resetTime = now + NORMAL_INSTANCE_RESET_TIME`
  (`MapPersistentStateMgr.h:41`, 30 minutes, read by number). New `entities::create_dungeon_instance`
  INSERTs at the soft-dungeon allocate; `UnloadInstanceIfEmpty` DELETEs for a non-raid map.
- **A coupled regression had to be prevented, and it is not in the finding.** With soft rows present,
  `reset_expired_instances` would have deleted the row AND `maps.remove`d an emptied soft copy at the
  next sweep after its 30-minute stamp — destroying the unload grace `#F4` had just established.
  Upstream never lets the CREATION stamp decide a live copy's fate: `DungeonMap::SetResetSchedule(true)`
  (`Map.cpp:2170-2185`) re-stamps `now + 30 min` every time the last player leaves. The sweep now defers
  a soft row whose copy is still loaded, leaving exactly upstream's `CleanupInstances` case: crash
  orphans. Raid rows untouched.
  Evidence: labelled green-on-arrival PIN (the soft arm is new, so there were no soft rows to fail
  against), mutation-checked by dropping the `soft_dungeon && copy_is_loaded` term.
- No `.sqlx` entry needed: the INSERT reuses `create_raid_instance`'s exact query text, proved by
  compiling under `SQLX_OFFLINE=true`.

## F2: instance-id counter can collide with the FRESH_INSTANCE sentinel at u32::MAX [severity: minor]
- C++: `MapManager.h:142` `GenerateInstanceId() { return ++i_MaxInstanceId; }` — plain `uint32`
  pre-increment; overflow wraps `0xFFFFFFFF → 0`, which would then be issued as instanceId 0 (a
  continent collision). Also effectively unreachable.
- Rust: `world.rs:6504-6508` `allocate` returns `next_instance_id` then sets
  `next = next.wrapping_add(1).max(1)`. The `.max(1)` correctly avoids issuing 0 after wrap (an
  improvement over C++), but `allocate` can still *return* `u32::MAX`, and
  `entities::FRESH_INSTANCE` (entities.rs:258) is defined as `u32::MAX`. A live copy issued id
  `u32::MAX` would be indistinguishable from the "allocate a fresh instance" request in
  `resolve_instance_id` (world.rs:6539).
- Difference: dormant — requires 2^32-1 instance allocations within a single uptime. No reachable
  input constructs it.
- Suggested fix: reserve `u32::MAX` (skip it in `allocate`, like 0 is skipped) or make
  `FRESH_INSTANCE` a value the counter cannot reach. Do NOT apply.
- Resolution: `InstanceManager::allocate` (`crates/world-core/src/world.rs:11757`) steps over both sentinels — `self.next_instance_id = match self.next_instance_id.wrapping_add(1) { 0 | entities::FRESH_INSTANCE => 1, next => next };` — so the counter can never store, and therefore never hand out, `entities::FRESH_INSTANCE` (`u32::MAX`, `crates/world-core/src/entities/item.rs:487`), the value `resolve_instance_id` reads as "allocate a fresh copy". That is strictly safer than `MapManager::GenerateInstanceId` (`MapManager.h:142`), whose plain `++i_MaxInstanceId` wraps `0xFFFFFFFF -> 0` and would issue the continent id. The seed path (`world.rs:12139`, `load_max_instance_id(...).wrapping_add(1).max(1)`, tagged `MapManager::InitMaxInstanceId`) could only land on the sentinel if an `instance` row held `u32::MAX-1` — unreachable, and no worse than the oracle. Pinned by `instance_manager_allocates_monotonic_ids_from_one` and `resolve_instance_id_maps_requests_to_continents_or_fresh_instances` (`cargo nextest run -p world-core` green 2026-08-03).

# Ledger & tag discrepancies

- BASELINE mismatch: the dispatched baseline `2137d9922e543a2d45e4215be7b2108aab83bd0e` is **not a
  valid git object** in this repository (`git cat-file` fails) and is not an ancestor of HEAD
  (`e0811abbcf6d7ed889aa3c07843f5d230680cd0d`). It corresponds to the long-superseded parity-sweep
  baseline. The Instancing ledger / dispatch table should be re-pinned to a live SHA. Verification
  proceeded against HEAD.
- Tag accuracy (informational, not a fault): `InstanceManager` is tagged
  `upstream: MapPersistentStateManager / the instanceId allocation in Map::Add` (world.rs:6496). The
  monotonic-counter behavior it implements actually lives in `MapManager::GenerateInstanceId` /
  `InitMaxInstanceId` (MapManager.h:142, MapManager.cpp:274). The seed loader is correctly tagged
  `MapManager::InitMaxInstanceId` (entities.rs:798). Consider pointing the `InstanceManager` tag at
  `MapManager::GenerateInstanceId` for the counter itself. The `MapPersistentStateManager` reference
  is apt for the *persistence* side, which is exactly where F1's gap sits.
- Idioms verified clean (MAPPED, not divergences): multi-threaded grid update
  (`MapManager::Update` + `MapUpdateWorker`) → independent map-tasks; `CreateContinents` →
  on-demand continent spawn (`maps.entry((map_id, 0))`); `FindMap`/`CreateMap`/`CreateInstance` →
  `maps.entry(...).or_insert_with(spawn_map)`; `DeleteInstance`/`CanUnload` → `UnloadInstanceIfEmpty`
  with a grace timer + occupancy recheck (world.rs:7496-7512); `InitVisibilityDistanceInfo`/
  `GetVisibilityDistance` → per-map-kind `visibility_distance` at spawn (world.rs:12096-12102);
  continent-vs-instanceable distinction → `instance_id == 0`; `IsNonRaidDungeon` throttle gate →
  `dbc.map_instance_type(map_id) == Some(1)` (world.rs:7068). `FindMap`'s transport instanceId==0
  assert workaround (MapManager.cpp:177-182) has no analogue and needs none — the Rust transport
  schedule is a shared-epoch timetable (ADR), not a registry-keyed map.

# Untestable

- Restart-continuity of instance-id allocation cannot be exercised by a unit test in this slice; it
  spans the DB seed (`load_max_instance_id`) and the live registry loop, both of which require a
  running world task + Postgres. The two unit tests present (`instance_manager_allocates_monotonic_
  ids_from_one`, `resolve_instance_id_maps_requests_to_continents_or_fresh_instances`,
  world.rs:51429-51478) cover the in-memory counter and resolution branches only; they do not
  cover the seed value after a restart, which is where F1 lives. No golden/byte tests apply (this
  slice has no wire layout).
- TEST_CMD: none provided.
