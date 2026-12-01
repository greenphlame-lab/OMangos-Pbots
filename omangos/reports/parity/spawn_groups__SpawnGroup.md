---
area: spawn_groups (SpawnGroup / CreatureGroup / GameObjectGroup / FormationData)
slice: SpawnGroup.cpp Update/Spawn/Despawn, slot+guid selection, max-count gating, respawn scheduling, chosen mode, formation linkage, worldstate gating; SpawnGroupDefines.h structs
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARITY
checked: 2026-06-16
---

# Summary
The implemented surface is a faithful port. The spawn cap (`MaxCount` with
`LoadSpawnGroups` normalization), the pool selection (`GetEligibleEntry`: minimums
first → explicit-d100 slices → equally-chanced remainder, all against the alive
census), the per-member shuffle/draw, own-entry passthrough, group-driven respawn
with respawn-override outranking the spawn timer, and the three behavioral flags
(AGGRO/EVADE/RESPAWN_TOGETHER) all match the reference. All seven formation shapes
are ported from `FixSlotsPositions`. Every gap I found that is in-scope for Classic
is already named under "Missing — owners" in UPSTREAM_SYNC.md (LinkedGroups
chaining, MEMBER_DIED AI callbacks, worldstate gating, own-`*_spawn_entry` group
members — none of which have data on maps 0/1). Two items are worth recording: a
genuine but data-dormant behavioral divergence in per-member `chance` persistence
(`HasChancedSpawns`), and a ledger note that misdescribes what the code does for
own-spawn-entry members (skips vs "keeps loader-rolled entry"). No critical or
major findings; the Classic-relevant behavior is preserved.

# Findings

## F1: per-member spawn `chance` re-rolls every cycle instead of persisting until full wipe [severity: minor]
- C++: `SpawnGroup::Spawn` SpawnGroup.cpp:308-330 (and the clear at :87-99,
  `RemoveObject`). With `HasChancedSpawns`, a member's `Chance` roll is cached in
  `m_chosenSpawns[dbGuid]` on first evaluation and *reused* (`spawn = spawnItr->second`)
  on every subsequent `Spawn` pass; the cache is cleared only on a full group wipe
  (`m_objects.empty()`), at which point all members are also given the same persisted
  respawn time so the chanced set re-rolls together. The roll happens *before* the
  `MaxCount` truncation (:334), so a "no" member is removed from eligibility entirely.
- Rust: `plan_spawns` crates/world-core/src/spawn_groups.rs:349 rolls
  `rng.random_range(1..=100) > member.chance` fresh on every call; there is no
  `HasChancedSpawns` flag and no `m_chosenSpawns` equivalent. `world.rs:plan_group_cycle`
  (12450-12461) re-enters this per respawn.
- Difference: for a group with non-zero per-spawn `chance`, a member that rolled
  "absent" can reappear on the next partial respawn cycle (and vice versa), and the
  chanced subset is not re-rolled atomically on full wipe. Concrete input: a
  `spawn_group_spawn` row with `chance = 30` and `maxcount < member_count` — C++ keeps
  the same members present/absent across partial respawns; Rust reshuffles the chanced
  membership each cycle.
- Data status: the `chance` column defaults to 0 and I found no evidence of chanced
  group spawns on the Classic starter maps; this is dormant for current content.
- Suggested fix: persist the per-member chance decision (keyed by db-guid) in the
  map-task group state, clearing it on full-group wipe, mirroring `m_chosenSpawns`.
- Resolution: FIXED — `GroupSpawnCandidates.chosen_spawns` in `world/group_spawn_state.rs` (a better
  home than the suggested `spawn_pool_state.rs`, since it is already a `MapData` field and needs no
  literal churn), plumbed through `plan_spawns` and cleared in `plan_group_cycle` when the census is
  empty, matching upstream's clear-on-full-wipe at `SpawnGroup.cpp:87-99`.
- **A second defect was found and fixed while doing it**: the roll now runs BEFORE the `MaxCount`
  truncation, as at `SpawnGroup.cpp:334`. The port's previously interleaved loop silently skipped rolls
  for members past the cap, so those members never got a cached verdict at all. Pinned by a second test
  (4 rolls cached, 1 placement).
  RED: `a partial respawn reuses the cached roll, it does not re-roll / left: false / right: true`.
  Measured: 2 of 4,530 rows, both `chance = 50` Bloodseeker Bats on map 309.

# Acknowledged divergences
- AGGRO_TOGETHER / EVADE_TOGETHER / RESPAWN_TOGETHER (SpawnGroupDefines.h:76-78,
  0x01/0x02/0x04): values and behavior verified against `TriggerLinkingEvent`
  (SpawnGroup.cpp:515-585) — `world.rs:group_aggro` (19520), `group_evade` (19556),
  and `respawn_creature` RESPAWN_TOGETHER pull-forward (14898-14913). The member-on-
  member target guard (SpawnGroup.cpp:524) is present (world.rs:19528-19535).
- `MaxCount` normalization: `normalized_max_count` (spawn_groups.rs:277-290) matches the
  reference — explicit value capped at member count; otherwise all members unless every
  pool entry is capped, then the pool total. Verified against the LoadSpawnGroups intent
  and unit-tested.
- `GetEligibleEntry` ordering (SpawnGroup.cpp:116-155) vs `eligible_pool_entry`
  (spawn_groups.rs:385-422): minimums-first (uniform pick), explicit-chanced d100 with
  the no-decrement-on-capped-out skip (C++ :134-140 ↔ Rust :403-410), then shuffled
  equally-chanced remainder filtered on remaining budget. Match.
- Respawn override outranks spawn timer: SpawnGroup.cpp:80-81 (`RespawnOverrideMin/Max`)
  ↔ world.rs:24944-24956. `respawn_override` parse (spawn_groups.rs:219-227) honors the
  min-only and max-only cases.
- Group members respawn THROUGH the group (next spawn may be a different point/entry):
  SpawnGroup.cpp:367-412 ↔ world.rs:respawn_creature → plan_group_cycle → spawn_group_member
  (14914-14920).
- Formation shapes: all seven `SpawnGroupFormationType` (SpawnGroupDefines.h:128-139)
  and `FixSlotsPositions` (SpawnGroup.cpp:1532-1845, incl. the random-pack case table)
  reported ported under #53 M4.k1; the leader = first-alive-member + slot-offset model
  matches the FormationData master/follower design. (Formation geometry not re-derived
  line-by-line here — flagged in Coverage.)
- Squad mode (`m_chosenSquad`, `SpawnGroupSquad`, SpawnGroup.cpp:184,268-279,359-365):
  the "choose only on first spawn in dungeon" path is dungeon/instance-only and out of
  scope (instancing not started). `spawn_group_squad` table exists but is intentionally
  unread.

# Deferred (tracked)
All named in UPSTREAM_SYNC.md "Missing — owners" (lines 1631-1638, 1749-1752):
- `LinkedGroups` chaining (SpawnGroup.cpp:544-549) — `spawn_group_linked_group` is never
  loaded/used in the port; owner: #53 M4.k1, "no starter-zone rows".
- `CREATURE_GROUP_EVENT_MEMBER_DIED` AI callbacks (SpawnGroup.cpp:576-583) — owner: #53.
- Worldstate gating (`IsWorldstateConditionSatisfied`, SpawnGroup.cpp:178-179,415-427,
  and `SPAWN_GROUP_DESPAWN_ON_COND_FAIL` despawn at :166-173) — reads as satisfied;
  gated groups only counted in the boot log (world.rs:12379-12382). Owner: M7 worldstate
  subsystem. Note this uses the generic Conditions/`IsWorldStateExpressionSatisfied`
  evaluator, distinct from the AQ/SI WorldState already implemented.
- Own-`*_spawn_entry` group members (self-contained random entry, C++
  `guids->RandomEntry`, SpawnGroup.cpp:195-196,209-210) — owner: M4.k note, "none exist
  on maps 0/1". (See ledger discrepancy below re: the exact behavior.)

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:1751-1752 states own-`*_spawn_entry` group members "keep their
  loader-rolled entry". The code does not do that: `plan_spawns` passes
  `spawn_entry_roll = &mut |_| 0` at both call sites (world.rs:12392, 12460), so a member
  with `has_spawn_entry` resolves to entry 0 and is *skipped* (spawn_groups.rs:359-360),
  not spawned with a rolled entry. Such members are also excluded from candidate preload
  (world.rs:12336). Behaviorally a no-op only because no such rows exist on maps 0/1, but
  the note overstates the implementation. Recommend rewording to "are not spawned by the
  group (skipped); none exist on maps 0/1." The `plan_spawns` doc comment
  (spawn_groups.rs:296-298) describes a `spawn_entry_roll` consumer that no caller
  supplies — the parameter is effectively dead.
- `RespawnIfInVicinity` (SpawnGroup.cpp:429-462) / `RespawnSpawnGroupsInVicinity` is only
  reachable from a GM command (Level3.cpp:5434); not ported. Not ledgered, but GM-tool
  scope only — recording for completeness, not a content gap.

# Out of scope
- Squad / dungeon "choose-on-first-spawn" mode (instancing not started).
- `FormationData` slot bookkeeping, dynamic add/remove of script/player slots
  (`Add(Creature*)`/`Add(Player*)`, SpawnGroup.cpp:1205-1377), master-death handoff
  (`TrySetNewMaster`/`OnDeath`/`OnHome`) — movement-system internals owned by #53; this
  audit confirmed the shape table and the leader/offset model, not the live slot machine.

# Coverage
- C++ symbols in slice: SpawnGroup ctor, AddObject/RemoveObject, GetGuidEntry, Update,
  GetEligibleEntry, Spawn, IsWorldstateConditionSatisfied, RespawnIfInVicinity,
  IsRespawnOverriden/GetRandomRespawnTime, CreatureGroup (RemoveObject,
  TriggerLinkingEvent, Update, MoveHome, Despawn, IsOutOfCombat/IsEvading,
  ClearRespawnTimes), GameObjectGroup (RemoveObject, Despawn), FormationData (full),
  FormationSlotData; SpawnGroupDefines.h structs/enums/flags.
  Mapped via tags: SpawnGroup::Spawn, GetEligibleEntry, MaxCount normalization, the three
  CreatureGroup flags, respawn overrides, formation shapes (delegated to #53 verification).
  Not individually re-derived: FormationData/FormationSlotData geometry (ledger-confirmed
  under #53; trig case table in FixSlotsPositions :1559-1845 not byte-checked here).
- Constants/flags checked against headers: CREATURE_GROUP_AGGRO/RESPAWN/EVADE_TOGETHER
  0x01/0x02/0x04 (SpawnGroupDefines.h:76-78) — match Rust spawn_groups.rs:19-23.
  SPAWN_GROUP_DESPAWN_ON_COND_FAIL 0x08, CREATURE_GROUP_FORMATION_MIRRORING 0x10,
  SpawnGroupFormationType 0..6/COUNT=7, formation-option KEEP_COMPACT 0x02 — all read
  correctly where used.
- Delegated (wow_srp/gtker): none (pure server-side logic, no wire layout).
- Tests run: `cargo test -p world-core spawn` → 12 passed, 0 failed. Coverage gap: no
  test exercises per-member `chance` persistence (F1), worldstate gating, or own-spawn-
  entry group members (all data-dormant / deferred).
