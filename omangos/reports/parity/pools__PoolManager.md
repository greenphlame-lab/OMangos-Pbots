---
area: pools
slice: whole-file — RollOne, SpawnObject, DespawnObject, max_limit top-up, template/mother pools, CheckPool, IsSpawnedObject
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-14
status: PARITY
---

# Summary
The Rust port (`crates/world-core/src/pools.rs`) faithfully reproduces the decision core of
`PoolManager.cpp`: the single-percent-roll + shuffle `RollOne`, the explicit/equal split in
`AddEntry`, the `max_limit` top-up with the one-out-one-in trigger swap in `SpawnObject`,
per-member `DespawnObject`, mother-pool propagation through `UpdatePool`, the `CheckPool`
chance-sum integrity gate, the `IsSpawnedObject`/spawned-count bookkeeping of `SpawnedPoolData`,
and the load-time cycle/duplicate guards. The C++/Rust structural split (decision function +
map-task application; `Option<u32>` sentinel instead of guid 0; `SpawnChange` enum instead of
direct `Add`/`AddObjectToRemoveList`) is a clean idiom translation that preserves observable
behavior, verified against the `Creature::Update` call site. Constants and roll boundaries were
checked against the actual upstream lines: `rand_chance()` is `[0,100)` double and the Rust
`random_range(0.0..100.0)` is the matching half-open interval; the `roll < chance` boundary is
identical. No divergences found.

# Findings
None.

# Acknowledged divergences
Idiom translations checked and confirmed behavior-preserving:

- **Pure decision + map-task application** (KNOWN). `Spawn1Object`/`Despawn1Object`/`ReSpawn1Object`
  (PoolManager.cpp:441–560) do not run inside the roll; they emit `SpawnChange` variants the world
  task applies (`world.rs:9817` `apply_spawn_changes`). The C++ `instantly` flag (fresh respawn
  timer vs instant) is carried as the `instantly` argument at the apply site, matching
  `Spawn1Object`'s `!instantly` branch.
- **`lastDespawned = 0` sentinel → `Option<u32>`** (pools.rs:718). C++ uses guid 0 as "none"; Rust
  uses `None`. Strictly safer, identical semantics (guid 0 is never a real member).
- **`triggerFrom` re-roll contract.** C++ (`Creature::Update`, Creature.cpp:759–763) respawns the
  creature *then* calls `UpdatePool`; if the trigger loses the re-roll it is removed via
  `DespawnObject(triggerFrom)`. Rust `update_pool_creature` (pools.rs:575) returns
  `RespawnCreature` when the trigger wins or nobody is rolled, else emits `Despawn`+`Spawn`; the
  caller (world.rs:12337–12350) parks the corpse only when no `RespawnCreature` was produced.
  Observable outcome is identical: trigger stays iff it won or no sibling was eligible.
- **`SpawnObject` count math** (pools.rs:708–717 vs PoolManager.cpp:396–407). `limit - spawned`,
  with `+1` only when the trigger is still marked spawned, and `triggerFrom` cleared to disable
  the swap when it is not — matches line-for-line, including the no-count-increase swap
  (`DespawnObject(triggerFrom)` then `triggerFrom = 0`).
- **`RollOne`** (pools.rs:755 vs PoolManager.cpp:196–266). Explicit branch: shuffle, skip
  excluded / un-spawnable / already-spawned (unless trigger), remember first eligible as fallback,
  return on `roll < chance`; equal branch: shuffle, return first eligible; else fallback. Faithful.
  The C++ `CanSpawn` (grid-loaded check) is a map-side concern applied at `apply_spawn_changes`,
  not in the pure roll — consistent with the ADR 0001 map-local split.
- **`AddEntry` explicit/equal split** (pools.rs:163): `chance != 0 && max_limit == 1` → explicit,
  matching PoolManager.cpp:141.
- **`CheckPool`** (pools.rs:451): with no equal-chanced members, explicit chances must sum to 100
  or all-zero (`!= 100 && != 0`), over all three groups incl. pool-of-pools; matches
  PoolManager.cpp:148–160 + 1108–1114. Float compare uses a 0.01 epsilon vs the C++ exact `!= 100`;
  data chances are integral percents so this only loosens an already-pass-by-construction check.
- **Mother-pool `UpdatePool`** (pools.rs:665): `IsPartOfAPool<Pool>` returns the *immediate* mother
  (PoolManager.h:238) and the re-roll runs at the mother with the child pool as trigger
  (PoolManager.cpp:1143). Faithful — Rust uses `mother_pools.get(pool)` (immediate), not `top_pool`.
- **`SpawnedPoolData::AddSpawn<Pool>` resets child count to 0** then bumps the parent
  (PoolManager.cpp:77–81); Rust `add_spawn` SubPool inserts `narrow(id) -> 0` then `+= 1` on parent
  (pools.rs:96–109). `RemoveSpawn` decrements with the `>0` guard. Faithful.
- **Duplicate-guid guard.** C++ skips a `pool_*_template` guid already present via `IsPartOfAPool`
  (PoolManager.cpp:761, 898); Rust skips when `membership.contains_key(&guid)` (pools.rs:407).
- **Cycle/self-reference drop at load.** C++ erases the relation on a detected loop
  (PoolManager.cpp:961, 1007–1020); Rust refuses to nest on `child == mother` or `creates_cycle`
  (pools.rs:335). Both drop the offending link and keep loading.

# Deferred (tracked)
None — ledger status is `ported` and the implemented surface is complete for the decision core.

# Ledger & tag discrepancies

- **`top_pool` tag** (pools.rs:500) cites `PoolManager::IsPartOfTopPool`. That symbol exists
  (PoolManager.h:147) and walks to the top; the Rust helper matches it. Used only for
  event-binding (binding the *top* pool), which is correct. No discrepancy — noted for clarity
  since `update_pool` deliberately uses the *immediate* mother instead, also correct.
- **Map-locality is a documented architecture translation** (KNOWN / ADR 0001): C++
  `PoolManager` is a global singleton sharing `SpawnedPoolData` per `MapPersistentState`; the Rust
  `PoolStore`/`PoolState` are per-map-task. The C++ `Despawn1Object`/`ReSpawn1Object` cross-map
  lookup (`mapState.GetMapId() == data->mapid ? ... : sMapPersistentStateMgr.GetPersistentState`)
  has no Rust analog because each pool's members are loaded for exactly one map (the `WHERE
  c.map = $1` join, pools.rs:245). The C++ `PoolMapChecker` enforces single-map pools at load, so
  the cross-map branch is a non-instanceable-shared-state path that the map-local model collapses
  away without behavioral loss. Not a finding; recorded so the ledger reflects the rationale.
- **`pool_template` MAX(entry)/resize / `AutoSpawn` empty-template warnings**
  (PoolManager.cpp:614–1043) are load-time log lines (`outErrorDb "Pool Template Id is empty"`);
  Rust emits `tracing::warn!` equivalents (pools.rs:336, 398, 408, 416). Cosmetic log parity, not
  behavior.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in this file).

# Coverage
- C++ symbols in slice: `SpawnedPoolData` (GetSpawnedObjects, IsSpawnedObject, AddSpawn,
  RemoveSpawn), `PoolObject::CheckEventLinkAndReport`, `PoolGroup` (AddEntry, CheckPool, RollOne,
  DespawnObject, Despawn1Object, RemoveOneRelation, CanSpawn, SpawnObject, Spawn1Object,
  ReSpawn1Object, SetExcludeObject), `PoolManager` (LoadFromDB, Initialize, SpawnPoolGroup,
  SpawnPool, DespawnPool, CheckPool, SetExcludeObject, UpdatePool, SpawnPoolInMaps,
  DespawnPoolInMaps, InitSpawnPool, UpdatePoolInMaps), `IsPartOfAPool`/`IsPartOfTopPool`,
  `CanBeSpawnedAtMap`. All mapped via tags / structural equivalents in pools.rs and world.rs.
  Mapped: all. Missing: none.
- Genuinely C++-only and intentionally dropped under the map-local model:
  `Despawn1Object`/`ReSpawn1Object` cross-map persistent-state lookup, `SpawnPoolInMaps`/
  `DespawnPoolInMaps`/`UpdatePoolInMaps` (DoForAllStatesWithMapId fan-out) — the per-map task is
  the single state, so the fan-out collapses to the local `spawn_pool`/`despawn_pool`/`update_pool`
  calls in world.rs (9799, 10617, 12339). `CheckEventLinkAndReport` (an `outErrorDb` consistency
  warning over `game_event_creature`) is a load-time diagnostic with no spawn effect; not ported,
  no behavioral consequence.
- Delegated (wow_srp/gtker): none (no wire layout in this slice).
- Constants verified against upstream lines: `rand_chance()` = uniform `[0,100)` double
  (Util.cpp:110); `roll < chance` boundary (PoolManager.cpp:231); explicit-split predicate
  `chance != 0 && maxentries == 1` (PoolManager.cpp:141); `CheckPool` `!=100 && !=0`
  (PoolManager.cpp:156). All match.
- Tests run: `cargo nextest run -p world-core pool` → 9 passed, 0 failed (incl. spawns_up_to_limit,
  sole_member_respawns_in_place, excluded_member_swaps_out_on_reroll, mother_pool_spawns_one_child,
  despawn_pool_clears_all_members, explicit_chance_of_100_always_wins).
