---
area: world
slice: ObjectMgr player level-info interpolation + area-trigger getters
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (F1 verified resolved 2026-08-03 — try_areatrigger_teleport ships the full lock-status gate over 103 live areatrigger_teleport rows; F2 closed earlier)
checked: 2026-06-16
---

# Summary
Player level-info composition is at PARITY: the Rust port reads class+level
vitals from `player_classlevelstats` (race-independent, matching
`GetPlayerClassLevelInfo`) and race+class+level attributes from
`player_levelstats` (matching `GetPlayerLevelInfo`), exactly mirroring the
C++ `playerClassInfo[class]` vs `playerInfo[race][class]` split. The >max-level
extrapolation branch (`BuildPlayerLevelInfo`) is unreachable in both: the Rust
level cap is hard-clamped to 60 (the vanilla `DEFAULT_MAX_LEVEL`) on every
leveling path, and normal XP leveling is data-gated by `player_xp_for_level`
having no row at the cap — observably identical to C++ with stock config.

Area triggers diverge. Tavern (rested-XP) and quest-exploration triggers are
faithfully ported. But the **teleport-target** path is absent: `GetAreaTrigger`
(the `areatrigger_teleport` portal getter), `GetGoBackTrigger`, and
`GetMapEntranceTrigger` have no Rust counterpart, the `areatrigger_teleport`
table is never loaded, and the `HandleAreaTriggerOpcode` handler falls through
where C++ would teleport. The GoBack/MapEntrance getters are tracked-deferred
on the instance/transfer subsystem; the *non-instance* teleport portals are an
untracked gap given that the cross-map `teleport_player_far` machinery already
exists.

# Findings

## F1: areatrigger_teleport portal teleport not implemented [severity: major]
- C++: `src/game/Entities/MiscHandler.cpp:739-770` (`HandleAreaTriggerOpcode`)
  + `ObjectMgr.h:566` (`GetAreaTrigger`) + `ObjectMgr.cpp:6533` (`LoadAreaTriggerTeleports`).
  On a client area-trigger report that is not a tavern/quest/BG/OutdoorPvP
  trigger, C++ looks up `mAreaTriggers[id]`; if present it checks `conditionId`
  (sending `status_failed_text` on failure), then calls
  `player->TeleportTo(target_mapId, target_X, target_Y, target_Z,
  target_Orientation, TELE_TO_NOT_LEAVE_TRANSPORT, at)`. `TeleportTo` enforces
  `requiredLevel`/`requiredItem`/`requiredItem2`/`requiredQuest`.
- Rust: `crates/world-core/src/world.rs:32132-32186` (`area_trigger`) — handles
  taxi guard, DBC volume validation, exploration credit, tavern rest, and
  Silithus delivery, then falls through with the comment
  `// Teleport triggers wait on instances.` No `areatrigger_teleport` load, no
  `GetAreaTrigger` lookup, no condition/requirement gate, no `status_failed_text`
  message, no teleport. The `vanilla.areatrigger_teleport` table exists in the
  schema (`crates/db/migrations/vanilla/0001_initial_schema.sql:18-33`, columns
  1:1 with the C++ `AreaTrigger` struct) but nothing reads it
  (`rg areatrigger_teleport crates bin` finds only the schema and DBC).
  Tag searched: `upstream:.*GetAreaTrigger`, `upstream:.*areatrigger_teleport`
  — none exist.
- Difference: stepping onto any teleport-portal area trigger (e.g. a dungeon
  entrance such as the Deadmines portal, or a continent-transition trigger) does
  nothing — the player stays put. In C++ the same step teleports the player to
  `target_*`. The non-instance subset of these (open-world / continent
  relocations) does not need the instance subsystem: `teleport_player_far`
  already exists (`UPSTREAM_SYNC.md:1500`). Concrete input: walk into an
  `areatrigger_teleport` volume whose `target_map` is a continent (0 or 1) — the
  Rust server ignores it.
- Suggested fix: load `areatrigger_teleport` into a store, look it up in
  `area_trigger` after the tavern/OutdoorPvP arms, apply the
  condition/level/item/quest gate (emitting `status_failed_text` on failure),
  and route to the existing far-teleport path for non-instance targets;
  instance targets remain deferred to the instance subsystem.
- Resolution: teleport area-triggers were dropped on the floor ("Teleport triggers wait on instances"); they are implemented. `try_areatrigger_teleport` (`crates/world-core/src/world.rs:57046`) is called at the tail of the area-trigger handler (`world.rs:56973`) and looks the row up in `self.sim.areatrigger_teleports`, loaded by `entities::load_areatrigger_teleports` (table module `crates/world-core/src/entities/areatrigger_db.rs`). It then applies, in upstream's order, the GM bypass (`Player::GetAreaTriggerLockStatus`'s `if (IsGameMaster()) return AREA_LOCKSTATUS_OK`, `classic/src/game/Entities/Player.cpp:20152-20153`), the instance-script veto, the `condition_id` gate emitting `SMSG_AREA_TRIGGER_MESSAGE` with `status_failed_text`, and the `required_level` / `required_item`+`required_item2` / `required_quest` gates, before routing continent targets through the far-teleport path and instanceable targets through the fresh-instance sentinel. Measured live 2026-08-03: 103 rows in `vanilla.areatrigger_teleport`. Pinned end-to-end by `a_capped_player_may_still_re_enter_the_dungeon_copy_they_already_hold` and `a_capped_player_is_still_refused_a_dungeon_they_hold_no_copy_of`, which both drive `try_areatrigger_teleport` (`cargo nextest run -p world-core` green 2026-08-03). Real location is `world.rs:57046`; the report cited `world.rs:32132`.

## F2: GetGoBackTrigger / GetMapEntranceTrigger absent [severity: minor]
- C++: `ObjectMgr.cpp:6643` (`GetGoBackTrigger`) and `ObjectMgr.cpp:6688`
  (`GetMapEntranceTrigger`). Consumed at login to relocate a character logging
  in on an instance map back to the continent or to the map entrance
  (`CharacterHandler.cpp:826,838`), on corpse/repop relocation
  (`Player.cpp:1950,4462,14484,18340`), and by hearthstone-type effects
  (`SpellEffects.cpp:4350`, `Spell.cpp:5633`, `MovementHandler.cpp:118`). Both
  scan `mAreaTriggers` using `AreaTrigger::IsLessOrEqualThan` / `IsMinimal` to
  pick the best-fitting trigger.
- Rust: MISSING. Tag searched: `upstream:.*GetMapEntranceTrigger`,
  `upstream:.*GetGoBackTrigger` — none. There is no `mAreaTriggers`-equivalent
  store to scan, so the selection logic (and `IsLessOrEqualThan`/`IsMinimal`)
  is also absent.
- Difference: a character logged out inside an (unimplemented) instance map has
  no relocation-to-entrance/continent path at login. This is entirely gated on
  the instance/world-transfer subsystem, which KNOWN and the ledger both state
  is not yet built.
- Suggested fix: implement alongside the instance subsystem; depends on the
  same `areatrigger_teleport` store as F1. Tracked — see Deferred.
- Status 2026-08-03: **HALF DEAD — `GetMapEntranceTrigger` is fully ported AND consumed.**
  `crates/world-core/src/entities/areatrigger_db.rs:98-124` implements `map_entrance_triggers`,
  including the `IsLessOrEqualThan` comparison at `:80` and the ascending-id iteration that reproduces
  `std::map` order; it is built at `world.rs:11701` and consumed at `bin/vanilla-world/src/server.rs:458`
  and `crates/world-core/src/world/instance.rs:166`, with four unit tests at `areatrigger_db.rs:161-206`.
  Only `GetGoBackTrigger` (`ObjectMgr.cpp:6643`, one consumer at `CharacterHandler.cpp:838`) is absent,
  and it is functionally substituted by `instance_template.ghost_entrance` — modulo the missing Z, which
  is filed as `instancing__Map_instance#F5`.
  **Rewrite this finding's title and scope to "GetGoBackTrigger only" before dispatching it**, or a
  fixer will re-port the half that already exists.
- Resolution: FIXED — no code needed, because `instancing__Map_instance#F5` closed the only divergence
  that mattered. `GetGoBackTrigger` (`ObjectMgr.cpp:6643`) and its sole consumer
  (`CharacterHandler.cpp:838`) implement the "cannot enter this map at login, port out to the continent"
  path, and upstream takes Z from the areatrigger row's own `target_Z` — it never invents one. The
  port's substitute is `instance_template.ghost_entrance`, which as of this batch carries a real
  terrain-sampled Z. **The missing Z WAS the divergence.**
  The other half was already confirmed ported and consumed (`entities/areatrigger_db.rs:98-124`, built
  at `world.rs:11757`). Correction to an earlier scoping note: the cited consumers `server.rs:458` and
  `world/instance.rs:166` are DOC-COMMENT lines, not code — the one real consumer is `world.rs:12154`,
  and per `instancing__Map_instance#F6` it is currently unreachable.

# Acknowledged divergences
- Player level-info class-vs-race composition: PARITY. `player_classlevelstats`
  (class+level only, no race) supplies basehp/basemana; `player_levelstats`
  (race+class+level) supplies str/agi/sta/int/spi
  (`entities.rs:1956-1984`, `4677-4704`). Matches `playerClassInfo[class]` vs
  `playerInfo[race][class]` exactly.
- >max-level extrapolation (`BuildPlayerLevelInfo`): unreachable in both engines
  under stock config and therefore not a divergence. Rust clamps every leveling
  path to 60 (`world.rs:29800` GM `.levelup` `min(MAX_LEVEL)`; XP path gated by
  `next_level_xp == 0` at cap, `world.rs:25308`). C++'s extrapolation only fires
  when `CONFIG_UINT32_MAX_PLAYER_LEVEL` exceeds the table's max — not the stock
  1.12 value of 60. No per-class extrapolation table is needed for parity.
- `GetPlayerClassLevelInfo` `level > max` clamp (`ObjectMgr.cpp:3951-3952`):
  behaviorally subsumed by the Rust level cap; a request for level>60 cannot be
  generated.
- Tavern (rested-XP) area triggers: ported (`is_tavern_trigger`,
  `quests.rs:561`; handler arm `world.rs:32165`), per KNOWN.
- Quest-exploration area triggers: ported (`trigger_quest`, `quests.rs:555`;
  `world.rs:32160`).

# Deferred (tracked)
- Instance teleport triggers and `GetMapEntranceTrigger` / instance-validity
  arrival checks: `UPSTREAM_SYNC.md:1512-1515` ("Missing — owners: ...
  battleground/instance arrival checks (`GetMapEntranceTrigger`, instance
  validity) with their subsystems") and `UPSTREAM_SYNC.md:1792-1794` ("Missing:
  ... instance teleport triggers (instances)"). F2 in full and the
  instance-target subset of F1 fall here.

# Ledger & tag discrepancies
- The M4.h ledger note (`UPSTREAM_SYNC.md:1782-1794`) scopes the deferred
  area-trigger teleport gap to "instance teleport triggers (instances)". The
  `areatrigger_teleport` table also drives **non-instance** open-world teleport
  portals (continent-to-continent / same-continent relocations) that route
  through the already-built `teleport_player_far` and do **not** depend on the
  instance subsystem. That subset (F1) is an untracked gap: the ledger's
  "instances" qualifier understates what is missing. Recommend widening the note
  to "areatrigger_teleport portals (non-instance now portable via
  teleport_player_far; instance targets deferred)".
- No provenance-tag mismatches found in the audited surface (the level-info
  queries carry correct table references; no area-trigger teleport tags exist to
  be wrong).

# Out of scope
- ScriptDevAI `OnAreaTrigger` (`MiscHandler.cpp:705`) and BattleGround/OutdoorPvP
  `HandleAreaTrigger` arms — separate subsystems; the OutdoorPvP (Silithus) arm
  is in fact present in the Rust handler.

# Coverage
- C++ symbols in slice: 7
  (`GetPlayerClassLevelInfo`, `GetPlayerLevelInfo`, `BuildPlayerLevelInfo`,
  `GetGoBackTrigger`, `GetMapEntranceTrigger`, `GetAreaTrigger`/`IsTavernAreaTrigger`).
  Note: `GetTavernAreaTrigger` named in the dispatch does not exist in this
  version; the rested-XP membership test is `IsTavernAreaTrigger` (`ObjectMgr.h:551`).
  Mapped via behavior/tags: level-info (2/2 PARITY), tavern + quest triggers
  (PARITY). Missing: `GetAreaTrigger` teleport path, `GetGoBackTrigger`,
  `GetMapEntranceTrigger`, and the `LoadAreaTriggerTeleports` loader.
- `AreaTrigger` struct + `areatrigger_teleport` table shape verified:
  C++ `ObjectMgr.h:68-95` and load `ObjectMgr.cpp:6539-6573` vs Rust schema
  `0001_initial_schema.sql:18-33` — columns and types match 1:1 (the table is
  present but unconsumed).
- Delegated (wow_srp/gtker): none in this slice.
- Tests run: none available (no TEST_CMD; no golden tests apply to this slice).
