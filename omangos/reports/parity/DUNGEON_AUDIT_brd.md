---
area: Blackrock Depths (map 230)
slice: crates/content/src/eastern_kingdoms/blackrock_depths.rs + map-230 data (dbscripts, GOs, locks, graveyard) vs ScriptDevAI/scripts/eastern_kingdoms/blackrock_depths/*
cpp_root: ../mangos-classic
baseline: UPSTREAM_SYNC ledger (content/instances ported)
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-07-02
---

# Summary
The BRD script port is broad and structurally faithful (all 13 encounter slots, arena, tomb
gauntlet, jail break, bar events, vault, Lyceum/Iron Hall doors are present and mostly
line-accurate), but the audit found **12 CONFIRMED divergences** (3 general-engine, 9
content-specific) and **6 FLAGGED** judgment items. The single worst one is engine-wide:
`use_door_or_button` auto-closes every autoCloseTime=0 door after 1 second, where the oracle
latches such doors open forever — in BRD that re-seals the Golem Room / Throne Room / Tomb Exit /
Secret Door / arena gates / bar door one second after every scripted or player open
(progression-blocking). A prior report (gameobject__GameObject_Use.md) acknowledged the `.max(1)`
clamp as "behaviorally near-identical" based on a misreading of the C++ update gate; the actual
oracle line (`GameObject.cpp:544`) only resets when `GetAutoCloseTime() != 0`.

# Findings (CONFIRMED-DIVERGENCE)

## BRD-1: autoCloseTime=0 doors re-close 1s after opening [severity: broken-visible / critical]
- Category: 1 (doors/gates). Pattern: NEW (door latch semantics).
- C++: `src/game/Entities/GameObject.cpp:544` — `case GO_ACTIVATED: DOOR/BUTTON: if (GetGOInfo()->GetAutoCloseTime() && (m_cooldownTime < time(nullptr))) ResetDoorOrButton();` — a door whose `door.autoCloseTime` (data2) is 0 NEVER auto-resets; `UseDoorOrButton` also no-ops while the door is still ACTIVATED, so repeat `DoUseDoorOrButton` calls cannot re-close it.
- Rust: `crates/world-core/src/world.rs:74034` (`use_door_or_button`): `let restore = (object.data[2] / 0x10000).max(1);` then unconditionally schedules `reset_door_or_button` — an autoclose-0 door toggles back closed after 1 second, and once reset a later `UseDoorOrButton` call toggles it again (no latch).
- Difference: every BRD event door has data2=0 (verified in `vanilla.gameobject_template`: 170573/170574 Golem Rooms, 170575 Throne Room, 170577 Tomb Exit, 174553 Secret Door, 170571 Bar Door, 161522-161525 Arena Gates, 170561 Supply Door, 170578-84 dwarf runes, 170607 keg-shot). Magmus dies → `MapEffect::UseDoorOrButton(GO_THRONE_ROOM)` → door opens and re-closes 1s later → the Imperial Seat is unreachable (client-side door collision). Same for the arena gates Grimstone swings, the Iron Hall doors on every Magmus pull/fail (each SetData toggles them where C++ no-ops), the bar-patrol door, and the Flamelash rune visuals. Could not refute: the reset push is unconditional and `reset_door_or_button` closes the door; the only latching path (`set_door_open`) is used in BRD solely for GO_TOMB_ENTER.
- Reachability: every door-driving event in BRD (and every other instance using `UseDoorOrButton`/`ScriptCtx::use_door` — 127 content call sites).
- Suggested fix: general-engine — when `data[2]/0x10000 == 0`, do not schedule a reset (leave the door in `door_resets`-equivalent ACTIVATED state permanently, preserving the C++ "further uses no-op" latch); keep the explicit-reset path (`change_door` with datalong2) as is.
- Ledger note: `reports/parity/gameobject__GameObject_Use.md` "Acknowledged divergences" claims a C++ 0-restore "resets on the next update tick" — wrong; the C++ gate requires a nonzero autoCloseTime. That acknowledgment should be reversed.
- Resolution: FIXED (2026-07-02, crates/world-core/src/world.rs). `door_resets` entries now carry
  `Option<Instant>`: `use_door_or_button` schedules a reset only when `data2/0x10000 != 0` (pure
  helper `door_auto_close`) and otherwise pushes a `None` latch entry, preserving the C++
  "further uses no-op" behavior for player clicks / `ScriptCtx::use_door` / dbscript cmd 13
  (all `GameObject::Use`-shaped). One correction to the finding as written: the classic oracle's
  `ScriptedInstance::DoUseDoorOrButton` (sc_instance.cpp:15-32) DOES re-close an ACTIVATED door
  (`GO_ACTIVATED → ResetDoorOrButton`), so `MapEffect::UseDoorOrButton` now implements that
  use/reset toggle pair — the Iron Hall doors close again on a Magmus fail rather than no-op.
  `reset_door_or_button` gained the upstream loot-state guard and cancels its own entry;
  `change_door`'s explicit-reset path (datalong2, 15s floor) is unchanged apart from cancelling
  a pending auto-close when closing. The stale gameobject__GameObject_Use.md acknowledgment has
  been reversed. Tests: `autoclose_zero_door_schedules_no_reset`,
  `sub_unit_autoclose_also_schedules_no_reset`,
  `nonzero_autoclose_door_recloses_after_data2_seconds`, `latched_door_is_never_due_for_reset`,
  `scheduled_door_comes_due_once_its_delay_elapses`.

## BRD-2: dbscript buddy resolution is creature-only — GO buddies never found [severity: broken-visible / major]
- Category: 2/4 (coffers behind locks). Pattern: NEW (GO-buddy support), P4-adjacent.
- C++: `src/game/DBScripts/ScriptMgr.cpp:1353-1370` — `SCRIPT_FLAG_BUDDY_BY_GUID` resolves a **gameobject** buddy via `m_map->GetGameObject(searchRadiusOrGuid)` when `buddyEntry` is a GO template (also a radius `GameObjectLastSearcher` branch at :1594).
- Rust: `crates/world-core/src/world.rs:45504` — by-guid buddy = `self.creature_guids.get(...)`, radius branch filters `Entity::Creature` only; a GO buddy resolves `None` → the step is skipped (`None => return`).
- Difference: the 12 `Relic Coffer Door` + `Dark Coffer` rows in `vanilla.dbscripts_on_go_template_use` (ids 174554-174564, 174565) are `command=27 GO_LOCK_STATE datalong=8` with `buddy_entry=160836/160845` (GO entries!, flag 16 = BUDDY_BY_GUID). The Relic Coffer chest (160836) and Dark Coffer chest (160845) spawn with template `flags=16` (GO_FLAG_NO_INTERACT); only this step makes them interactable. In Rust the buddy lookup fails and the step silently skips → the coffers inside the Relic Vault and the Dark Coffer can never be looted. (The Rust cmd-27 arm itself at world.rs:46291 is correct — it's the buddy resolution that starves it.)
- Reachability: 13 GO spawns on map 230; the vault-wake counting (`RelicCofferDoor` GoUseScript) still works, so players open 12 doors, fight Doomgrip, and find 12 unlootable coffers.
- Suggested fix: general-engine — extend buddy resolution: when `buddy_entry` is a gameobject template, look up `gameobject` by guid (BUDDY_BY_GUID) or nearest-by-entry in radius, and bind it as source/target.
- Resolution: the by-guid buddy lookup read `creature_guids` unconditionally and the radius search matched `Entity::Creature` only, so a GO buddy resolved `None` and the step skipped. `resolve_script_buddies` in `crates/world-core/src/world.rs` now branches on `Step::is_creature_buddy` (`crates/world-core/src/dbscripts.rs` — commands 9/11/12/13/27/40/43 are always GO, 31/36/37 follow `BUDDY_BY_GO`, mirroring `ScriptInfo::IsCreatureBuddy` at ScriptMgr.h:549-569), reads `gameobject_guids` for a by-guid GO buddy (which resolves even while despawned), and `resolve_entry_buddies` carries an `Entity::GameObject(go) if !creature_buddy && go.entry == step.buddy_entry` arm; the gate in `run_script_step` widened to `step.buddy_entry != 0 || step.data_flags & flag::BUDDY_BY_GUID != 0`. Live DB 2026-08-03: `dbscripts_on_go_template_use` 174554 (cmd 27, buddy_entry 160836, search_radius 2300078, data_flags 16 = BUDDY_BY_GUID) and 174565 (cmd 27, buddy_entry 160845, search_radius 7, flags 0) both resolve now, and `gameobject_template` 160836 'Relic Coffer' / 160845 'Dark Coffer' still carry `flags = 16` (GO_FLAG_NO_INTERACT), so this step is the only thing that makes them lootable.

## BRD-3: Secret Safe never made interactable on vault completion [severity: broken-visible / major]
- Category: 4 (boss/encounter completion). Pattern: content omission.
- C++: `instance_blackrock_depths.cpp:232-236` — `TYPE_VAULT DONE`: `DoUseDoorOrButton(GO_SECRET_DOOR); DoToggleGameObjectFlags(GO_SECRET_SAFE, GO_FLAG_NO_INTERACT, false);`
- Rust: `blackrock_depths.rs:2114-2118` — the DONE arm pushes only `UseDoorOrButton(GO_SECRET_DOOR)`; there is no NO_INTERACT clear for 161495.
- Difference: Secret Safe (161495) has template `flags=16` (NO_INTERACT, verified in DB); after killing all Warbringer Constructs + Watcher Doomgrip the safe stays grey/unusable. Could not refute: no `SetGameObjectFlag`-style MapEffect is queued anywhere in the file.
- Reachability: 1 spawn (guid 2300096), end reward of the whole vault event.
- Suggested fix: content — add a `MapEffect` that clears GO_FLAG_NO_INTERACT on 161495 in the TYPE_VAULT DONE arm (engine already has `set_gameobject_flag`).
- Resolution: BLOCKED on a shared-file change (2026-07-02) — no GO-flag `MapEffect` exists. Verified
  read-only: `crates/world-core/src/scripts.rs` `MapEffect` (lines 706–1160) has creature-flag
  (`SetCreatureUnitFlag`) and door verbs but nothing GO-flag-shaped; the engine's
  `set_gameobject_flag` (world.rs:74273) is only reachable from `ScriptCtx`/`EventCtx`
  (world.rs:734/3112) and dbscript cmd 27 — none of which a `MapScript::set_data` arm can call.
  `GoSpawnCtx` (world.rs:927) also has neither a flag verb nor a map-data read, so a
  `GameObjectScript` on 161495 can't self-clear either. Orchestrator change needed (both shared
  files): (1) scripts.rs — add
  `MapEffect::SetGameObjectFlag { entry: u32, flag: u32, on: bool }` (upstream:
  `ScriptedInstance::DoToggleGameObjectFlags`); (2) world.rs `apply_map_effects` — resolve the
  first spawned GO of `entry` and forward to the existing `set_gameobject_flag`. Content follow-up
  (this file, ALLOWED): push
  `MapEffect::SetGameObjectFlag { entry: GO_SECRET_SAFE /*161495*/, flag: 0x10 /*NO_INTERACT*/, on: false }`
  in the `TYPE_VAULT` DONE arm (blackrock_depths.rs:2200, next to the `GO_SECRET_DOOR` push).
- Resolution: FIXED 2026-07-02 (the engine `MapEffect::SetGameObjectFlag` landed in 4c9a6f29).
  The `TYPE_VAULT` DONE arm now pushes
  `SetGameObjectFlag { entry: GO_SECRET_SAFE, flag: GO_FLAG_NO_INTERACT, on: false }` beside the
  `UseDoorOrButton(GO_SECRET_DOOR)` (blackrock_depths.rs:2382-2393; constants 1912-1917), matching
  the oracle's `DoToggleGameObjectFlags(GO_SECRET_SAFE, GO_FLAG_NO_INTERACT, false)` (161495,
  verified `blackrock_depths.h:101`). Test:
  `the_relic_vault_wakes_on_twelve_coffers_then_doomgrip_opens_the_door` extended to pin both DONE
  effects (blackrock_depths.rs:3703-3713).

## BRD-4: event-gated reward chests are up from map load (Chest of the Seven, Arena Spoils) [severity: broken-visible / major]
- Category: 4 (encounters) + 2. Pattern: NEW (dormant-spawn keying).
- C++: `instance_blackrock_depths.cpp:278` — `TYPE_TOMB_OF_SEVEN DONE` → `DoRespawnGameObject(GO_CHEST_SEVEN, HOUR)`; `:193` — Theldren-variant DONE → `DoRespawnGameObject(GO_ARENA_SPOILS, HOUR)`. Both GOs have negative `spawntimesecs` (-300 / -600, guids 2300134 / 2300116) so upstream keeps them despawned until the script raises them.
- Rust: (a) the Tomb DONE arm (`blackrock_depths.rs:2026-2032`) never respawns 169243 at all; (b) engine `world.rs:31870` starts negative-spawntime GOs dormant only when a **dbscript** RESPAWN_GAMEOBJECT step targets their guid (`respawn_gameobject_targets`); neither chest is a dbscript target, so both spawn at map load (a documented "never unreachable" fallback). `MapEffect::RespawnGameObject` (world.rs:73170) can only pull forward an entry already in `respawning_objects`, so the Arena Spoils push is a no-op too.
- Difference: both reward chests stand lootable from the moment the instance loads, without running the Ring of Law/Theldren or Tomb of the Seven events. (Inverse of "chest never appears" — the load-time fallback masks the missing respawn.)
- Reachability: every BRD run; Arena Spoils (loot 17918) and Chest of The Seven (loot 12260) are walk-up loot.
- Suggested fix: general-engine — let map scripts declare their respawnable GO entries (or treat `MapEffect::RespawnGameObject` entries as dormancy keys); content — add the missing `RespawnGameObject { entry: GO_CHEST_SEVEN }` to the Tomb DONE arm.
- Resolution: ENGINE HALF FIXED 2026-07-02 (G-6, on main uncommitted): both chests (guids
  2300134/2300116, non-event negative spawns) now park dormant at load (`go_spawn_starts_dormant`,
  world.rs:31927-31942), and `MapEffect::RespawnGameObject{entry}` raises dormant script-spawns
  for their `-spawntimesecs` window (`raise_gameobject_spawn`, world.rs:33309, entry sweep
  :73392). Arena Spoils works end-to-end now (the existing Theldren-DONE push,
  blackrock_depths.rs:2150, raises it). CONTENT RESIDUAL: the Tomb-of-Seven DONE arm still pushes
  no `RespawnGameObject { entry: 169243 }` — until that lands the Chest of The Seven is absent
  (the upstream-faithful gating direction, but its loot 12260 is unreachable; previously it was
  walk-up loot from load).

## BRD-5: at_shadowforge_bridge (AT 1786) ambush missing [severity: broken-subtle]
- Category: 3 (areatrigger events). Pattern: missing symbol.
- C++: `blackrock_depths.cpp:115-144` `AreaTrigger_at_shadowforge_bridge` — first (living, non-GM) player on the bridge: Loregrain (9024) summons two Anvilrage Guardmen (8891) at fixed points; master runs waypoints + charges the player (`SAY_GUARD_AGGRO` -1230043), slave follows; `TYPE_BRIDGE = DONE` gates it to once per instance.
- Rust: MISSING — `rg "1786|shadowforge_bridge|8891"` finds nothing in crates/content or world-core; `InstanceBlackrockDepths::on_area_trigger` handles only AT 1526. `vanilla.scripted_areatrigger` still binds 1786 → `at_shadowforge_bridge`.
- Difference: the scripted bridge ambush never spawns; TYPE_BRIDGE slot is dead weight.
- Reachability: every group crossing the Shadowforge bridge.
- Suggested fix: content — handle trigger 1786 in the instance (guard on TYPE_BRIDGE != DONE), summon 2×8891 at `aGuardSpawnPositions`, set DONE.
- Resolution: areatrigger 1786 had no handler anywhere. `ShadowforgeBridge` (an `AreaTriggerScript`) in `crates/content/src/eastern_kingdoms/blackrock_depths.rs` summons two `NPC_ANVILRAGE_GUARDMAN` (8891) at `GUARD_SPAWN_POSITIONS` and speaks `SAY_GUARD_AGGRO` behind the GM / `TYPE_BRIDGE == ENCOUNTER_DONE` gate, then latches TYPE_BRIDGE DONE. Every constant re-checked by number against `AreaTrigger_at_shadowforge_bridge` and `aGuardSpawnPositions` (blackrock_depths.cpp:103-144): SAY_GUARD_AGGRO = -1230043, and the two spawn points 642.366/-274.5155/-43.10918/0.4712389 and 740.1137/-283.3448/-42.75082/2.86234 match exactly. Pinned by `the_shadowforge_bridge_ambush_is_bound_and_fires_once` (`cargo nextest run -p content` green 2026-08-03). Residuals outside the finding's ask, noted for the record: upstream additionally requires a live Loregrain (`GetSingleCreatureFromStorage(NPC_LOREGRAIN)`) and drives `MoveWaypoint`/`MovePoint`/`MoveFollow` on the pair; the port summons and yells only.

## BRD-6: Princess Moira not replaced by High Priestess of Thaurissan on repeat runs [severity: broken-subtle]
- Category: 4/5 (Emperor/Princess quest dynamic). Pattern: content omission.
- C++: `instance_blackrock_depths.cpp:57-60` + `CanReplacePrincess()` (:596) — on creature create, if every player in the map has rewarded 4003 (H) / 4362 (A), `pCreature->UpdateEntry(NPC_PRIESTESS 10076)`.
- Rust: `on_creature_create` (blackrock_depths.rs:2175) has no NPC_PRINCESS arm; `rg 10076` finds nothing. Both templates exist in `vanilla.creature_template`; 8929 has 1 spawn on map 230.
- Difference: after the Princess quest is done, groups still meet quest-Moira (heal-bot on the Emperor, killable quest NPC) instead of the post-quest High Priestess.
- Reachability: every repeat farm run after the attunement/princess quest.
- Suggested fix: content — a `MapEffect::UpdateEntry`-style morph on princess create when all present players have both quests rewarded (needs a player-quest read at create time; the engine's `morph_creature` does UpdateEntry).
- Resolution: FIXED (2026-07-02, crates/content/src/eastern_kingdoms/blackrock_depths.rs). The
  check lives in `MoiraAi` (the seam with a rewarded-quest read — `MapScript::on_creature_create`
  has no player access, and `on_player_enter`'s callback only sees the quest *log*, which cannot
  answer rewarded): `MoiraAi::update` (blackrock_depths.rs:536-548) runs a once-only check when the
  first player comes within `PRINCESS_CHECK_RANGE` (100 yd — the port's stand-in for upstream's
  grid load, since all spawns load with the map here; upstream's `OnCreatureCreate` fires when
  players approach the Imperial Seat) and, if `can_replace_princess` holds over the full instance
  roster (`players_within_guids(WHOLE_MAP_RANGE)`), morphs her to `NPC_PRIESTESS` 10076
  (`ctx.morph` = `UpdateEntry`, keeping guid and — like upstream — this AI). Team→quest split
  `princess_quest_for_team` (A→4362 FATE_KINGDOM, H→4003 ROYAL_RESCUE, blackrock_depths.rs:477) and
  the roster predicate `can_replace_princess` (empty roster → false, blackrock_depths.rs:488) are
  pure ports of `CanReplacePrincess` (instance_blackrock_depths.cpp:596). The `replace_checked`
  flag survives `reset()` (upstream evaluates exactly once, at create). Tests:
  `the_princess_stays_when_no_player_is_in_the_map`,
  `the_princess_is_replaced_only_when_every_player_has_rewarded_the_quest`,
  `each_team_is_gated_on_its_own_princess_quest`.

## BRD-7: freed prisoners never leave, and the "free" gossip is repeatable [severity: broken-subtle]
- Category: 5 (Jail Break quest chain). Pattern: content omission.
- C++: `blackrock_depths.cpp:1388-1406 / 1421-1439` — GossipSelect for Dughal/Tobias: sets SPECIAL, **removes UNIT_NPC_FLAG_GOSSIP**, `SetWalk(false)` + `MoveWaypoint()` (their `creature_movement_template` exit walk, 3 and 5 points in DB); Windsor's WP7/WP49 are what grant the flag.
- Rust: `DughalAi`/`TobiasAi` `on_gossip_select` (blackrock_depths.rs:1117-1150) — close gossip, SPECIAL, say the line. No flag removal, no movement start (DB `npcflags=1`, `movementtype=1`, so the path never runs on its own).
- Difference: (a) the prisoners stay in their cells forever after being "freed"; (b) the option re-offers while the quest is incomplete, and each re-select injects another SPECIAL — Windsor's resume switch consumes it at whatever cell pause he is in, letting one player skip the Jaz/Shill/Crest jailer kills by re-freeing Dughal (sequence break).
- Reachability: every Jail Break run (quest 4322).
- Suggested fix: content — on select, drop the gossip flag (`set_npc_flag`) and start the movement-template walk (`ctx` movement verb); optionally only offer the option while Windsor is paused at that cell.
- Note: C++ also only grants the gossip flag when Windsor reaches the cell; with the transpiled DB shipping `npcflags=1` both cores offer it early, so only the repeatability/walk-out parts are divergent.
- Resolution: FIXED (2026-07-02, crates/content/src/eastern_kingdoms/blackrock_depths.rs). Shared
  helper `free_prisoner` (blackrock_depths.rs:1200), called from both `DughalAi::on_gossip_select`
  (:1188) and `TobiasAi::on_gossip_select` (:1231): (a) `set_npc_flag(NPC_FLAG_GOSSIP, false)` —
  the one-shot; upstream's guard is exactly this client-side flag drop (`HandleGossipHelloOpcode`
  uses `UNIT_NPC_FLAG_NONE`, NPCHandler.cpp:334, so neither core gates server-side) — no further
  "free me" click, no extra `SPECIAL` into Windsor's cell pauses; (b) `resume_waypoints(me)` = the
  `SetWalk(false)` half (with no per-guid `creature_movement` row it moves nothing itself); (c)
  `walk_movement_template()` = `MoveWaypoint()` — runs the `creature_movement_template` exit path
  (9022: 3 points / 9679: 5 points, DB-verified), whose last point's
  `dbscripts_on_creature_movement` row (902201/967901, command 18) despawns the prisoner —
  data-driven in both cores, and the Rust patrol arrival fires per-point scriptids
  (world.rs `fire_patrol_arrival`). Known engine idiom carried: `start_patrol`'s first leg targets
  node index 1 (the "spawned at node 0" convention), so DB point 1 (a few yards from the cell) is
  walked through rather than paused at — spatially negligible on these exit paths. Tests: no pure
  logic to pin (straight ctx-verb sequencing); covered by the compile-checked verb calls and the
  existing jail-break slot tests.

## BRD-8: Rocknot's bar-door and keg handling diverges from the latched GO states [severity: broken-subtle]
- Category: 1/2. Pattern: P1-adjacent + content omission.
- C++: `npc_rocknotAI` — break-door step checks `GetBarDoorIsOpen()` and only then `DoGo(GO_BAR_DOOR, GO_STATE_ACTIVE_ALTERNATIVE)` (the "broken" visual, latched, no toggle); keg = `DoGo(GO_BAR_KEG_SHOT, GO_STATE_ACTIVE)` (latched); WP17 (Nagmara branch) opens the bar door if closed; `OnObjectCreate` restores the broken state when TYPE_ROCKNOT==DONE.
- Rust: `RocknotAi` (blackrock_depths.rs:1262-1291) uses `use_door` (toggle + BRD-1 auto-close) unconditionally for keg, door, and trap; no `bar_door_open` consultation (if the bar-patrol already opened the door, the smash toggles it shut); no ACTIVE_ALTERNATIVE; `waypoint_reached` has no case 17 (the lovers walk out through a closed back door).
- Difference: wrong door state sequence around the keg-smash; wrong visual (open vs broken); Nagmara path leaves the door shut.
- Reachability: quest 4295 (ale event) and 4201 (Love Potion) runs.
- Suggested fix: content — use latching effects (`SetDoorOpen`/`BlowDoorOpen` exist: `MapEffect::BlowDoorOpen` already models ACTIVE_ALTERNATIVE) gated on the instance's `bar_door_open`, and add the WP17 arm.
- Resolution: FIXED (2026-07-02, crates/content/src/eastern_kingdoms/blackrock_depths.rs). The
  blind `use_door` toggles are gone (helper `use_bar_object` deleted); Rocknot's GO work now
  routes through three script-local pseudo-kinds (≥100, the Sunken Temple `DATA_PROCESS_STATUE`
  precedent) handled in the instance's `set_data`, which owns the `bar_door_open` latch:
  `DATA_ROCKNOT_SMASH_KEG` (blackrock_depths.rs:1276, AI at :1357, arm at :2180) latches the keg
  `SetDoorOpen{GO_BAR_KEG_SHOT, open: true}` = `DoGo(GO_STATE_ACTIVE)`; `DATA_ROCKNOT_BREAK_DOOR`
  (:1281, AI :1370, arm :2188) blows the door to its broken state (`BlowDoorOpen(GO_BAR_DOOR)` =
  ACTIVE_ALTERNATIVE) **only while `!bar_door_open`** and springs the trap latched — the door is
  deliberately not marked open there (upstream defers `SetBarDoorIsOpen` to the `TYPE_ROCKNOT`
  DONE arm, already ported); `DATA_ROCKNOT_OPEN_BAR_DOOR` (:1285) is the new WP17 arm
  (`waypoint_reached` case 17 at :1422, arm :2202): `UseDoorOrButton(GO_BAR_DOOR)` +
  `bar_door_open = true` iff still closed (Nagmara's re-issued `MoveChase` has no Rust work — her
  follow never stops, same treatment as the existing WP10 arm). The C++ `OnObjectCreate`
  GO_BAR_DOOR restore (broken state when TYPE_ROCKNOT==DONE on GO create) is dormant here: BRD is
  fresh-per-entry with no persisted state (the acknowledged Save/Load divergence), and the door GO
  is created at map load before any event can be DONE — not ported. Tests:
  `rocknots_keg_smash_latches_the_kegs_and_wrecks_a_closed_bar_door`,
  `the_keg_blast_spares_a_bar_door_already_swung_open`,
  `rocknots_walkout_opens_the_bar_door_exactly_once`.

## BRD-9: Nagmara potion hand-over gate is wrong-shaped [severity: cosmetic]
- Category: 5. Pattern: content simplification.
- C++: `GossipHello_npc_mistress_nagmara` offers the option only at `QUEST_STATUS_COMPLETE` (objectives done, not yet rewarded); `QuestRewarded_npc_mistress_nagmara` ALSO starts `DoPotionOfLoveIfCan` directly on turn-in.
- Rust: `NagmaraAi::on_gossip_hello` (blackrock_depths.rs:1402-1414) offers it when the quest is **rewarded or incomplete** (no complete-state predicate used); there is no `on_quest_rewarded` auto-start.
- Difference: a player who merely accepted 4201 (no potion yet) can start the tryst; turning the quest in does not auto-start it (they must re-gossip). Net flow reachable, edges differ.
- Suggested fix: content — gate on quest-complete (add/use a complete-not-rewarded predicate) and start the event from `on_quest_rewarded` as well.
- Resolution: FIXED (2026-07-02, crates/content/src/eastern_kingdoms/blackrock_depths.rs). The
  gossip gate is now `quest_status(player, 4201) == quests::status::COMPLETE` (objectives done,
  not yet rewarded — the existing ScriptCtx predicate, no new seam needed); everyone else gets
  the idle `GOSSIP_ID_NAGMARA` page. `DoPotionOfLoveIfCan` is factored as
  `NagmaraAi::do_potion_of_love` (blackrock_depths.rs:1506) and called from both the gossip pick
  and a new `on_quest_rewarded` (:1543), so turn-in auto-starts the tryst per
  `QuestRewarded_npc_mistress_nagmara`. While rewriting the shared path, the previously-missing
  `pRocknot->RemoveFlag(UNIT_NPC_FLAG_QUESTGIVER)` beat was added
  (`set_creature_npc_flag(rocknot, NPC_FLAG_QUESTGIVER, false)`). No pure-logic seam to pin in a
  unit test (gossip/quest-status live behind ScriptCtx); covered by the compile-checked verb
  calls per the module's pattern.

## BRD-10: Hurley post-wipe reset and Ribbly truce missing [severity: cosmetic]
- Category: 4. Pattern: content omission.
- C++: `npc_hurley_blackbreathAI::Reset` — if mid-escort, `SetCurrentWaypoint(5); SetEscortPaused(false)` (he returns to the keg room, not the start); `AttackStart` refuses targets 9543 (Ribbly) / 10043 (Ribbly's Crony).
- Rust: `HurleyAi::reset` (blackrock_depths.rs:1564) zeroes everything and re-arms the initial `start_escort_path`, restarting from WP1; no Ribbly guard anywhere.
- Difference: after a player wipe mid-brawl Hurley re-walks his entire path; and nothing stops him from turning on Ribbly's corner of the bar if factions align hostile.
- Suggested fix: content — mirror the Reset waypoint fast-forward; skip 9543/10043 as attack targets.
- Resolution: FIXED (2026-07-02, crates/content/src/eastern_kingdoms/blackrock_depths.rs).
  `HurleyAi` now tracks its march as an enum (`HurleyMarch::Pending/Marching/AtKegRoom`,
  blackrock_depths.rs:1670 — `AtKegRoom` is set by the WP6 pause, the path's only pause, standing
  in for `STATE_ESCORT_PAUSED`). `reset` mirrors upstream exactly: escorting + paused at the keg
  room → `set_escort_waypoint(5)` + `set_escort_paused(false)` (he backs up one node and walks
  back in, re-firing the WP6 brawl-live arm — upstream's `SetCurrentWaypoint(5)`); escorting
  mid-path → carry on in place (upstream's `SetCurrentWaypoint` no-ops with an error log unless
  PAUSED, so a mid-march wipe never jumps him — replicated); not yet marching → re-arm the 1 s
  `m_uiEventTimer`; `bIsEnraged = false` always. Ribbly truce (:1736): upstream's `AttackStart`
  entry veto (9543 Ribbly / 10043 `NPC_RIBBLY_CRONY`, new const :1635) has no hook counterpart —
  this engine's aggro scan and threat retarget are player/player-controlled-only, so the sole
  reachable path to a Ribbly victim is a player-charmed one — expressed in `update`: when the
  victim's entry is 9543/10043 Hurley holds fire (melee disabled via `set_melee_enabled(false)`,
  no Flame Breath / Drunken Rage, timers frozen), matching the refused-`AttackStart` victimless
  stall; melee re-enables the moment a real foe holds his attention, and the engine clears the
  disable with the fight (`holding_fire` dropped in `reset`). No pure seam for an in-process test
  (escort/combat state live behind ScriptCtx); compile-checked per the module's pattern.
- Resolution: the mid-march no-op "replicated" above is not a bug, so no code changed. `Reset`'s
  stated aim is to get Hurley back to the keg room; `SetCurrentWaypoint` refusing to jump an
  unpaused escort (`escort_ai.cpp:205-217`) leaves him walking the same path on to the keg room,
  which reaches that aim without skipping nodes.

## BRD-11: Five Fat Finger Exploding Heart Technique aura script missing [severity: broken-subtle]
- Category: 4 (Theldren gladiator fight). Pattern: missing symbol.
- C++: `blackrock_depths.cpp:1906-1937` `FiveFatFingerExplodingHeartTechnique` (AuraScript, spell 27673): stores the application position; each periodic tick at ≥5 stacks with the target ≥5 yd from that position triggers 27676 (Exploding Heart) and removes the stack aura.
- Rust: MISSING — `rg 27673|27676` finds nothing in crates. DBC/DB: 27672 (Lefty 16049's `creature_spell_list` row 1604901) applies periodic-trigger aura 27673 whose `effecttriggerspell1=0` — without the script the aura does literally nothing.
- Reachability: Banner of Provocation (item 21986, spell 27517 — bound in Rust) → Theldren wave can roll Lefty; quest 9015 exists.
- Suggested fix: content/engine — port as an aura script (needs a periodic-trigger substitution hook or a bespoke aura-54-style special case keyed on 27673).
- **Resolution: FIXED** (2026-08-01) — both engine prerequisites landed and the content side is in.
  - Prerequisite 1 (the `&& trigger != 0` gate) was already resolved as **BRD-13** in 5a6e9b54.
  - Prerequisite 2 — per-aura script storage — is `AuraState::apply_positions`
    (`crates/world-core/src/world/aura_state.rs:49-56`), a `HashMap<(ObjectGuid, u32),
    (f32, f32, f32)>` written in the aura-apply script dispatch (aura_state.rs:706-722) and dropped
    in `on_aura_removed` (aura_state.rs:1494-1498), read through the new
    `ScriptCtx::aura_apply_position(spell)` (`crates/world-core/src/world.rs:4595`). Note it lives
    on `AuraState` rather than as an `ActiveAura` field: `ActiveAura` is declared in
    `crates/world-core/src/auras.rs`, outside this dispatch's writable set, and the (holder, spell)
    key is exactly the port's aura identity anyway.
    The insert is `entry(...).or_insert(...)`, **not** `insert(...)`, and that is load-bearing:
    upstream's storage belongs to the `Aura` object, which a re-application does not replace
    (`Unit::AddSpellAuraHolder` folds the newcomer into the standing holder via `ModStackAmount`
    and discards it), so the anchor of a stacking aura stays at the FIRST stack. 27672 re-lands
    27673 five times over five seconds — an unconditional `insert` would have re-anchored the
    victim on every stack and the mechanic would never have fired. `remove_aura_stack` only calls
    `on_aura_removed` when the LAST stack goes (aura_state.rs:1463-1476), so a partial decrement
    keeps the anchor too.
  - Content: `FiveFatFingerExplodingHeartTechnique`
    (`crates/content/src/eastern_kingdoms/blackrock_depths.rs:1007-1057`), bound by id at
    `crates/content/src/lib.rs:986-988`. One hook, as the design note below argued: `stacks >= 5 &&
    squared-distance >= 5.0` → `cast_triggered(me, 27676)` → `remove_aura(27673)`. The cast target is
    `me` because upstream's `Aura::TriggerSpell` builds `PeriodicTriggerData(nullptr, triggerCaster,
    triggerTarget, …)` with both taken from `GetTriggerTarget()` — the holder (SpellAuras.cpp:940-946,
    1215-1222) — and 27676's own `effectimplicittargeta1 = 1` (self) agrees.
- **Suspected upstream bug (replicated): the "5 yards" is √5 ≈ 2.24 yards.** The script compares
  `…->pos.GetDistance(aura->GetTarget()->GetPosition()) >= 5.f`, and `Position::GetDistance` returns
  a **squared** distance — `Object.h:329` says so in the declaration
  (`// WARNING: Returns squared distance for performance reasons`) and `Object.cpp:3084-3094`
  confirms it returns `dx*dx + dy*dy + dz*dz` with no `sqrt`. The author's own `// 5 steps 5 yards?`
  comment shows the intent was 5 yd. Ported as written (`EXPLODING_HEART_DIST_SQ = 5.0` compared
  against a 3D squared distance) and pinned in the test, so a future reader cannot "fix" it into a
  behaviour change by reading the comment instead of the function.
- Resolution: no longer replicated. The leash is a true 5 yd (`EXPLODING_HEART_DIST_SQ = 5.0 * 5.0`
  against the squared distance), pinned by
  `the_exploding_heart_bursts_at_five_stacks_and_a_five_yard_leash`. Upstream bug U80 in
  `docs/porting/UPSTREAM_BUGS.md` (The Exploding Heart leash is √5 yards, not 5); fixed in
  fa0f9cf1 (DEEP_W3_dungeons#F27).
- The original escalation note, kept for the record — what the port needed, precisely:
  1. `crates/world-core/src/auras.rs` — `parse_aura_effects`'s `AURA_PERIODIC_TRIGGER` arm
     (auras.rs:381-387) is `if amplitude > 0 && trigger != 0`, so a periodic-trigger aura with
     `EffectTriggerSpell == 0` gets **no periodic entry at all** and never ticks. Upstream is
     the opposite: `Aura::PeriodicTick`'s `SPELL_AURA_PERIODIC_TRIGGER_SPELL` arm always calls
     `TriggerSpell()`, which builds `PeriodicTriggerData data(…, triggeredSpellInfo /* may be
     null */, …)`, runs `OnPeriodicTrigger(data)` and only then does `if (data.spellInfo)
     CastTriggeredSpell(data)` (SpellAuras.cpp:942, 1215-1222). Dropping `&& trigger != 0` is
     the whole hook — the tick arm already guards `value != 0` before casting
     (world/aura_state.rs:1112-1115). See new finding **BRD-13**: this same line silently
     disables five ALREADY-SHIPPED boss mechanics.
  2. `crates/world-core/src/world.rs` — per-aura script storage, upstream
     `Aura::SetScriptStorage`/`GetScriptStorage` (the script stores
     `aura->GetTarget()->GetPosition()` in `OnAuraInit`). `AuraScript` is a shared, stateless
     `&self` singleton per spell id (scripts.rs:1422 `HashMap<u32, Box<dyn AuraScript>>`), and
     `crates/content` contains zero interior mutability by design, so the anchor must come from
     the engine: an `ActiveAura` field written at apply plus a
     `ScriptCtx::aura_apply_position(spell) -> Option<(f32, f32, f32)>` accessor (every
     `impl ScriptCtx` lives in world.rs). `set_cast_value`/`cast_value` (world.rs:5481) is
     per-CAST, keyed `(caster, spell)` and cleared when the cast ends (world.rs:25930), so it
     cannot carry aura-lifetime state; `saved_var` is a DB-backed server-global.
  Once both land the content side is small and belongs here: bind 27673 to a
  `FiveFatFingerExplodingHeartTechnique` `AuraScript` whose `on_periodic_trigger` returns unless
  `ctx.aura_stack_count(27673) >= 5` and the holder is ≥5 yd from the anchor, then
  `cast_triggered(me, 27676)` and `remove_aura(27673)`. Upstream splits those last two across
  `OnPeriodicTrigger` (the `data.spellInfo = 27676` substitution) and `OnPeriodicTickEnd` (the
  `RemoveAurasDueToSpell`); folding them into one hook is behaviourally identical (upstream
  order is substitute → cast → remove, all inside one tick) and avoids a THIRD engine edit —
  the port's PERIODIC_TRIGGER arm `continue`s without calling `dispatch_aura_tick_end`
  (world/aura_state.rs:1127), whereas upstream runs `OnPeriodicTickEnd()` after EVERY periodic
  tick (SpellAuras.cpp:5001). That omission is real but only observable for an aura that has
  both a periodic trigger and a tick-end script; noted here rather than opened as its own
  finding.
- Constants re-verified BY NUMBER against the live DB (`vanilla.spell_template`), not from the
  brief: **27672** "Initiate Secret Technique" — aura 23, amplitude 1000, `effecttriggerspell1 =
  27673`, durationindex 28 = **5000 ms** (`SpellDuration.dbc` row 28), so it lands 5 stacks over
  5 s; **27673** "Five Fat Finger Exploding Heart Technique" — aura 23, amplitude 1000,
  `effecttriggerspell1 = 0`, `stackamount = 5`, durationindex 9 = **30000 ms**, so the watch
  window outlives the applier by 25 s (which is why the mechanic cannot be faked from 27672's
  side); **27676** "Exploding Heart" — effect 2, `effectbasepoints1 = 6649` (6650 damage).
  Reachability: `creature_spell_list` 1604901 position 2 = spell 27672 on Lefty (16049), initial
  20–30 s, repeat 80–100 s — confirmed present in the live DB.
- Constants re-verified BY NUMBER once more before the fix (`vanilla.spell_template`, not from the
  brief above): **27672** aura 23 / amplitude 1000 / `effecttriggerspell1 = 27673` / durationindex 28;
  **27673** aura 23 / amplitude 1000 / `effecttriggerspell1 = 0` / **`stackamount = 5`** /
  durationindex 9; **27676** `effectbasepoints1 = 6649`, `effectimplicittargeta1 = 1` (self).
  `creature_spell_list` 1604901 position 2 = 27672 still present. All match.
- Fail-first (RED, before the engine accessor existed — the escalation note's own prediction, that
  "a script bound to 27673 could not even compile", verbatim):

  ```
  error[E0599]: no method named `aura_apply_position` found for mutable reference `&mut ScriptCtx<'_>` in the current scope
      --> crates/content/src/eastern_kingdoms/blackrock_depths.rs:1049:38
       |
  1049 |         let Some((ax, ay, az)) = ctx.aura_apply_position(SPELL_FIVE_FAT_FINGER) else {
       |                                      ^^^^^^^^^^^^^^^^^^^
       |
  help: there is a method `unit_position` with a similar name

  error: could not compile `content` (lib) due to 3 previous errors
  error: could not compile `content` (lib test) due to 3 previous errors
  ```

- GREEN (after the fix) — the burst predicate pinned at the SQUARED threshold plus the by-id binding:

  ```
      PASS [   0.003s] (2/2) content eastern_kingdoms::blackrock_depths::tests::the_exploding_heart_bursts_at_five_stacks_and_the_squared_five_yard_leash
       Summary [   0.003s] 2 tests run: 2 passed, 522 skipped

       Summary [   0.133s] 524 tests run: 524 passed, 0 skipped     (whole content crate)
       Summary [   0.329s] 1187 tests run: 1187 passed, 15 skipped  (whole world-core crate)
  ```

## BRD-13: zero-trigger periodic-trigger auras never tick, so five shipped boss mechanics are inert [severity: broken-obvious]
- Category: engine (found while working BRD-11). Pattern: NEW.
- C++: `Aura::PeriodicTick` (SpellAuras.cpp:4993-4997) dispatches
  `SPELL_AURA_PERIODIC_TRIGGER_SPELL` to `TriggerSpell()` unconditionally; `TriggerSpell`
  (SpellAuras.cpp:942, 1215-1222) looks the trigger id up (`nullptr` for 0), hands it to the
  script via `PeriodicTriggerData`, and casts only `if (data.spellInfo)`. A 0 trigger means
  "the script supplies the spell", not "no periodic".
- Rust: `crates/world-core/src/auras.rs` `parse_aura_effects`, `AURA_PERIODIC_TRIGGER` arm —
  `if amplitude > 0 && trigger != 0 { periodic.push(...) }`. With `trigger == 0` the aura gets
  an EMPTY `periodic` vec, so it never ticks, `dispatch_aura_periodic_trigger`
  (world/aura_state.rs:1306) is never reached, and `AuraBook::force_periodicity`
  (auras.rs:1049 `if aura.periodic.is_empty() { return; }`) cannot rescue it from content
  either.
- Measured blast radius (live DB: 42 spells carry aura 23 with `amplitude > 0` and
  `effecttriggerspell = 0`). Five of them are ALREADY bound to `AuraScript`s in
  `crates/content/src/lib.rs` and are therefore dead code today:
  - **29252** Summon Skeletons (amplitude 5000) → `SummonSkeletonsNoth` (lib.rs:965,
    naxxramas.rs:904) — **Noth the Plaguebringer's Plagued Warriors never spawn**.
  - **29351** / **30114** Plague Wave Controller slow/fast (10000 / 3000) →
    `PlagueWaveController` (lib.rs:992-993, naxxramas.rs:4027) — **Heigan's dance floor never
    erupts**.
  - **27808** Frost Blast (slot 2, amplitude 1000) → `FrostBlast` (lib.rs:986,
    naxxramas.rs:3582) — **Kel'Thuzad's Frost Blast deals nothing** (its slot-1 aura 12 has
    amplitude 0, so the holder has no periodic at all).
  - **28522** Icebolt (slot 3, amplitude 1000) — unbound, and directly relevant to
    `DUNGEON_AUDIT_raids_c#RC-15` (Sapphiron).
  Contrast: Gothik's 28007/28009/28011 carry real triggers (27884/28008/28010) and work — which
  is why the gap went unnoticed.
- Suggested fix: drop `&& trigger != 0` in `parse_aura_effects` and push
  `(kind, trigger, misc, interval)` whenever `amplitude > 0`. The consumer already tolerates a 0
  value (`!dispatch_aura_periodic_trigger(...) && value != 0 && ...`, aura_state.rs:1112), so a
  zero-trigger aura with no bound script becomes a harmless empty tick — which is exactly what
  upstream does.
- Owning file: `crates/world-core/src/auras.rs` — OUTSIDE `crates/content`. Escalated, not
  attempted.
- **Resolution: FIXED** (2026-08-01) — `parse_aura_effects`'s `AURA_PERIODIC_TRIGGER` arm now
  pushes `(kind, trigger, misc, Duration::from_millis(amplitude))` unconditionally
  (`crates/world-core/src/auras.rs:403-411`). Upstream re-read before the edit and confirmed
  line-for-line: `Aura::PeriodicTick` dispatches `SPELL_AURA_PERIODIC_TRIGGER_SPELL → TriggerSpell()`
  with no guard (SpellAuras.cpp:4993-4997); `Aura::TriggerSpell` looks the id up
  (`sSpellTemplate.LookupEntry` → `nullptr` for 0), always runs `OnPeriodicTrigger(data)`, and only
  the cast is conditional — `if (data.spellInfo) CastTriggeredSpell(data);` (SpellAuras.cpp:940-946,
  1215-1222). `Aura::HandlePeriodicTriggerSpell` (SpellAuras.cpp:3092-3094) sets
  `m_isPeriodic = apply` with no reference to either the trigger or the amplitude.
- Constants re-verified BY NUMBER against `SpellAuraDefines.h` (not from the brief), and pinned in
  a test: `SPELL_AURA_PERIODIC_TRIGGER_SPELL = 23` (:143), `OBS_MOD_HEALTH = 20` (:130),
  `OBS_MOD_MANA = 21` (:131), `PERIODIC_DAMAGE = 3` (:51), `PERIODIC_ENERGIZE = 24` (:147),
  `PERIODIC_LEECH = 53` (:188), `HEALTH_FUNNEL = 62` (:197), `MANA_LEECH = 64` (:199),
  `MOD_REGEN = 84` (:219), `MOD_POWER_REGEN = 85` (:220), `PERIODIC_DAMAGE_PERCENT = 89` (:224),
  `POWER_BURN_MANA = 162` (:297). All twelve already matched.
- Blast radius re-measured against the live DB, not taken from the finding: **42** spells carry
  aura 23 with `effecttriggerspell = 0` (all 42 have `amplitude > 0`; **zero** spells carry aura 23
  with `amplitude = 0`). The five bound/relevant ones are as filed — 29252, 29351, 30114, 27808,
  28522 — and all five are cast by the port's own scripts
  (naxxramas.rs:888 / :3923+:3930+:3945 / :3428 / :1651), so they were reachable-but-inert.
- Consumer VERIFIED rather than trusted (aura_state.rs:1112-1128): the arm reads
  `if !dispatch_aura_periodic_trigger(...) && value != 0 && let Some(...) = periodic_trigger_cast(...)`,
  so a zero-trigger tick with no bound script short-circuits to nothing. Two knock-ons checked:
  (a) `similar_existing_stronger` (aura_state.rs:595-604) now sees an extra `(23, 0)` pair for these
  auras, which can never satisfy `existing.unsigned_abs() > incoming.unsigned_abs()` — inert;
  (b) `remove_stack` DID corrupt the new value — see **BRD-15**.
- What the five now-live scripts will do (each read against its upstream twin):
  - **29252 `SummonSkeletonsNoth`** (naxxramas.rs:904) — every 5 s casts 29247/29248/29249, spawning
    three Plagued Warriors. Upstream `SummonSkeletonsNoth::OnPeriodicTrigger` (boss_noth.cpp:322-331)
    nulls `data.spellInfo` and casts the same three. Match (the port's dispatch suppresses the engine
    cast unconditionally, which is the same net effect here since the trigger is 0 anyway).
  - **29351 / 30114 `PlagueWaveController`** (naxxramas.rs:4027) — each tick erupts the next floor
    quadrant, cycling `[0,1,2,3,2,1]` by `(tick-1) % 6` over `[30116,30117,30118,30119]`. Upstream
    `PlagueWaveController::OnPeriodicTrigger` (boss_heigan.cpp:280-290) has the identical
    `spellForTick[6]` table and `(GetAuraTicks() - 1) % 6` index; `due_ticks` increments
    `tick_count` before dispatch exactly as upstream does `++m_periodicTick` before `PeriodicTick()`,
    so tick 1 → quadrant 0 on both sides. Heigan's dance is live.
  - **27808 `FrostBlast`** (naxxramas.rs:3582) — each 1 s tick deals 26% of the holder's max health.
    Upstream `FrostBlast::OnPeriodicTrigger` (boss_kelthuzad.cpp:594-607) casts 29879 with
    `basePointsDamage = GetMaxHealth() * 26 / 100`. Match; the encasement is lethal again, as it
    should be.
  - **28522 Icebolt** — still unbound, so its ticks are empty no-ops (harmless). `DUNGEON_AUDIT_raids_c#RC-15`
    is now unblocked rather than resolved: the aura ticks, the script is still missing.
  - Knock-on for **BRD-11**: 27673's aura now carries a periodic entry, so `force_periodicity`'s
    `if aura.periodic.is_empty() { return; }` early-out (auras.rs:1069) no longer blocks it — the
    remaining BRD-11 blockers are the two engine additions already listed there.
- Also checked, holds: `dispatch_aura_periodic_trigger` returning `true` for ANY bound script (where
  upstream only skips the cast when the script nulls `data.spellInfo`) is compensated in content —
  the two bound aura-23 spells with a REAL trigger, Thaddius's 28059/28084, re-cast 28062/28085
  themselves (naxxramas.rs:2311), and Gothik's 28007/28009/28011 have no upstream `AuraScript` at all
  (the port's `SummonUnrelenting` replaces the engine cast deliberately). No fix needed.
- FAIL-FIRST transcripts: see the fenced blocks under **BRD-14** (the same run covers this finding's
  test `a_periodic_trigger_aura_with_no_trigger_spell_still_ticks`).

## BRD-14: the same `amplitude > 0` gate silently dropped every zero-amplitude periodic aura [severity: broken-subtle]
- Category: engine (found while fixing BRD-13, same function, same gate). Pattern: NEW.
- C++: a 0 `EffectAmplitude` is not "no periodic" upstream. `Aura::Aura` copies it verbatim into
  `m_modifier.periodictime` via `SetModifier` (SpellAuras.cpp:280) and seeds
  `m_periodicTimer += m_modifier.periodictime` (:289); `Aura::Update` (SpellAuras.cpp:394-405) then
  ticks whenever `m_periodicTimer <= 0` and re-arms with `m_periodicTimer += 0` — so a
  zero-amplitude periodic aura ticks on EVERY unit update. Exactly one kind gets a substitute:
  `Aura::HandleAuraModTotalManaPercentRegen` (SpellAuras.cpp:3595-3599) —
  `if (m_modifier.periodictime == 0) m_modifier.periodictime = 1000;`. (`HandleModRegen` 5000 /
  `HandleModPowerRegen` 2000-3000 are the two the port already models, and correctly: upstream's
  MOD_POWER_REGEN tick restores no mana at all — the drink rate is mp5 through
  `Player::UpdateManaRegen` — while the port folds it into the 5 s periodic, which is the same
  amount per 5 s. Left alone.)
- Rust: `parse_aura_effects`, the shared periodic arm — `if amplitude > 0 { periodic.push(...) }`,
  under a comment that read "a 0 amplitude carries no periodic … EffectAmplitude with no minimum".
  "No minimum" is exactly why it must still tick; the comment was a misreading.
- Measured blast radius (live DB, all three effect slots): **31** rows carry a periodic aura kind
  with `amplitude = 0` — 6 × aura 3, 13 × aura 8, 4 × aura 21, 8 × aura 24; **none** for kinds
  20/53/62/64/89/162, and none for kind 23. Reachability swept per spell across
  `creature_template_addon.auras`, `creature_spell_list`, `creature_template_spells`,
  `item_template.spellid_1..5` and `spell_template.effecttriggerspell1..3`:
  - **aura 21 (`OBS_MOD_MANA`), 4 LIVE spells** — 24707 Food, 25990 Graccu's Mince Meat Fruitcake,
    26263 Dim Sum, 29055 Refreshing Red Apple. Each is a combo food: slot 1 `OBS_MOD_HEALTH` at
    amplitude **1000**, slot 2 `OBS_MOD_MANA` at amplitude **0**. The port dropped the mana half
    outright, so all four restored health only.
  - **aura 3, 1 LIVE spell** — 6727 Poison Mushroom (10 damage/tick, duration index 9), carried by
    items **8526 Violet Tragan** and **5823 Poisonous Mushroom**. Upstream's per-update burn is what
    makes eating them lethal; the port made them harmless.
  - Everything else is dead data: 4 `zzOLD*`/2 `(TEST)` spells on `Deprecated *` items (5230/5231/
    5408/5409) or item 1165 "Test Food", and the aura-8/24 legacy ranks (1181-1183, 7200
    "Regeneration", 4312 "Strider Presence", 4517-4519/7198 "Meditation" — the 1.12 Meditation talent
    is the separate `MOD_POWER_REGEN_PERCENT` line) whose only referents are equally unreferenced
    trigger parents (1147-1149, 4521-4523, 4814, 7199, 7201 — all zero hits everywhere).
- Fix (bug-for-bug): the arm now pushes `Duration::from_millis(amplitude)` always, with
  `AURA_OBS_MOD_MANA` substituting `OBS_MOD_MANA_INTERVAL_MS = 1000` for a 0. A zero-length interval
  reproduces the upstream cadence exactly: `due_ticks` arms `next_tick_at = now + 0`, so the aura
  comes due on every world tick, one tick per poll — the same shape as `m_periodicTimer += 0` firing
  once per `Aura::Update`, not a spin loop.
- **Suspected upstream bug**: ticking a DoT/HoT once per world update because its `EffectAmplitude`
  is 0 is degenerate — the tick rate becomes a function of server frame time. Replicated anyway
  (`Aura::Update`, SpellAuras.cpp:394-405); the only live carrier is 6727, where the runaway burn IS
  the item's intended "this mushroom kills you" behaviour.
- Resolution: kept, no code change. A zero amplitude is how the 1.12 data spells "every update",
  the one live carrier (6727 Poison Mushroom) depends on it, and `OBS_MOD_MANA` already gets its
  one-second fallback, so there is no defect to fix on shipped data.
- **Resolution: FIXED** — `crates/world-core/src/auras.rs:381-395` (the arm) and
  `crates/world-core/src/auras.rs:262-268` (`OBS_MOD_MANA_INTERVAL_MS`). Tests
  `a_zero_amplitude_obs_mod_mana_falls_back_to_a_one_second_period`,
  `a_zero_amplitude_periodic_damage_ticks_every_world_tick`,
  `periodic_aura_constants_match_the_upstream_enum_ids`.
- FAIL-FIRST, before the fix (BRD-13's and BRD-14's tests in one run):

```text
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(/periodic_trigger_aura_with_no_trigger|zero_amplitude_obs_mod_mana|zero_amplitude_periodic_damage|periodic_aura_constants/)'
    Starting 4 tests across 1 binary (1196 tests skipped)
        FAIL [   0.003s] (1/4) world-core auras::tests::a_zero_amplitude_obs_mod_mana_falls_back_to_a_one_second_period
    thread 'auras::tests::a_zero_amplitude_obs_mod_mana_falls_back_to_a_one_second_period' panicked at crates/world-core/src/auras.rs:2543:9:
    assertion `left == right` failed
      left: []
     right: [(21, 2, 0, 1s)]
        FAIL [   0.003s] (2/4) world-core auras::tests::a_periodic_trigger_aura_with_no_trigger_spell_still_ticks
    thread 'auras::tests::a_periodic_trigger_aura_with_no_trigger_spell_still_ticks' panicked at crates/world-core/src/auras.rs:2510:9:
    assertion `left == right` failed
      left: []
     right: [(23, 0, 0, 5s)]
        FAIL [   0.003s] (3/4) world-core auras::tests::a_zero_amplitude_periodic_damage_ticks_every_world_tick
    thread 'auras::tests::a_zero_amplitude_periodic_damage_ticks_every_world_tick' panicked at crates/world-core/src/auras.rs:2572:9:
    assertion `left == right` failed
      left: []
     right: [(ObjectGuid(6727), ObjectGuid(6727), 6727, 3, 10, 0, 1)]
     Summary [   0.004s] 4 tests run: 1 passed, 3 failed, 1196 skipped
error: test run failed
```

- After the fix (includes BRD-15's test):

```text
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(/periodic_trigger_aura_with_no_trigger|zero_amplitude_obs_mod_mana|zero_amplitude_periodic_damage|periodic_aura_constants|losing_a_stack_leaves/)'
    Starting 5 tests across 1 binary (1196 tests skipped)
        PASS [   0.003s] (1/5) world-core auras::tests::a_periodic_trigger_aura_with_no_trigger_spell_still_ticks
        PASS [   0.003s] (2/5) world-core auras::tests::a_zero_amplitude_obs_mod_mana_falls_back_to_a_one_second_period
        PASS [   0.003s] (3/5) world-core auras::tests::losing_a_stack_leaves_a_periodic_trigger_spell_id_intact
        PASS [   0.003s] (4/5) world-core auras::tests::periodic_aura_constants_match_the_upstream_enum_ids
        PASS [   0.003s] (5/5) world-core auras::tests::a_zero_amplitude_periodic_damage_ticks_every_world_tick
     Summary [   0.004s] 5 tests run: 5 passed, 1196 skipped
```

## BRD-15: losing a stack divided a periodic-trigger aura's SPELL ID by the stack count [severity: broken-subtle]
- Category: engine (found by auditing BRD-13's newly-live `value` slot through every consumer).
  Pattern: NEW.
- C++: `SpellAuraHolder::SetStackAmount` (SpellAuras.cpp:5467-5486) rescales magnitudes only —
  `int32 amount = m_stackAmount * aur->GetModifier()->m_baseAmount;` — and the trigger spell is
  never derived from that: `Aura::TriggerSpell` re-reads
  `GetSpellProto()->EffectTriggerSpell[m_effIndex]` from the template on every tick
  (SpellAuras.cpp:944). A stack count cannot move a trigger id upstream.
- Rust: `AuraBook::remove_stack` (auras.rs:661, was an unconditional loop) rescaled EVERY periodic entry's `value` with
  `*value = *value / old_stacks * new_stacks` — but for `AURA_PERIODIC_TRIGGER` that slot holds the
  trigger SPELL ID (`parse_aura_effects` pushes `(kind, trigger, misc, interval)`), not a magnitude.
  One dispelled stack therefore rewrote the id.
- Reachability (live DB): the three stacking aura-23 spells are **1010 Curse of Idiocy**
  (stackamount 15, `effecttriggerspell3 = 1010` — self-retrigger), **22638 Poison Shock**
  (stackamount 3, trigger 22595) and 27673 (trigger 0, harmless). A partial dispel does reach it:
  `dispel_auras` (world.rs:24539) removes only the `pick_dispels` count, so Remove Curse stripping
  one stack of a 15-stack Curse of Idiocy leaves the survivor ticking spell **942** instead of 1010
  for the rest of its duration. Same shape for Poison Shock (22595 → 11297, a nonexistent id).
- Not upstream-shaped in any reading: this is a port-only defect in the storage layout, so it is a
  straight fix, not a bug-for-bug case.
- **Resolution: FIXED** — `crates/world-core/src/auras.rs:654-673`: the rescale skips
  `AURA_PERIODIC_TRIGGER` periodic entries and (for the identical modifier-side layout)
  `AURA_PROC_TRIGGER_SPELL` modifiers, whose `amount` is likewise a spell id. The proc-side twin is
  unreachable in 1.12 data (zero spells carry aura 42 with `stackamount > 1`) but shares the bug.
  Test `losing_a_stack_leaves_a_periodic_trigger_spell_id_intact`.
- FAIL-FIRST, with the guard removed:

```text
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(losing_a_stack_leaves_a_periodic_trigger)'
    running 1 test
    test auras::tests::losing_a_stack_leaves_a_periodic_trigger_spell_id_intact ... FAILED
    thread 'auras::tests::losing_a_stack_leaves_a_periodic_trigger_spell_id_intact' panicked at crates/world-core/src/auras.rs:2605:9:
    assertion `left == right` failed
      left: [(23, 505, 0, 10s)]
     right: [(23, 1010, 0, 10s)]
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1200 skipped
error: test run failed
```

  Green with the guard restored: see the second fenced block under BRD-14.

## BRD-12: escort quest completion credits only the escorting player [severity: broken-subtle]
- Category: 5. Pattern: NEW (general-engine).
- C++: `blackrock_depths.cpp:1321` — Windsor WP58 `pPlayer->RewardPlayerAndGroupAtEventExplored(QUEST_JAIL_BREAK, m_creature)` completes the quest for the player **and every group member in reward distance with it in their log**.
- Rust: `WindsorAi::waypoint_reached(58)` → `ctx.complete_quest_event(escort_player)` → `finish_quest` (world.rs:66569) — strictly single-player; no group loop exists anywhere (`rg RewardPlayerAndGroupAtEventExplored` — no counterpart).
- Difference: in a 5-man doing Jail Break together, only the quest-accepting player completes; the others walked the whole escort for nothing. Applies to every escort using `complete_quest_event`.
- Reachability: any grouped Jail Break (and all other group escorts).
- Suggested fix: general-engine — group-aware variant of `finish_quest` (iterate group members in reward distance with the quest incomplete), used by `complete_quest_event`.
- Resolution: `complete_quest_event` credited only the escorting player, with no group fan-out anywhere. `ScriptCtx::complete_quest_event` in `crates/world-core/src/world.rs` now resolves an anchor from the script creature (falling back to the player) and calls `MapData::finish_quest_and_group`, which credits the player plus every group member that is on the map, not a ghost, in reward distance and still carrying the quest. Checked arm-for-arm against `Player::RewardPlayerAndGroupAtEventExplored` (Player.cpp:13537-13552: group loop, `IsAtGroupRewardDistance` + `!HasFlag(PLAYER_FLAGS, PLAYER_FLAGS_GHOST)`, `AreaExploredOrEventHappens` which no-ops without a quest slot) and `Player::IsAtGroupRewardDistance` (Player.cpp:19020-19026: same map AND (`IsDungeon()` OR within `CONFIG_FLOAT_GROUP_XP_DISTANCE`)) — the port's `in_dungeon || distance_3d(..) <= GROUP_REWARD_DISTANCE` with `GROUP_REWARD_DISTANCE = 74.0` is the same predicate. A grouped Jail Break now completes for every member walking the escort.

# Flagged (needs judgment)
- **Moira caster profile + escape portal**: `MoiraAi` melees (no `m_meleeEnabled=false` / 25yd attack-distance equivalent) and lacks C++ `JustReachedHome` → cast 13912 OPEN_PORTAL when the Emperor is dead (the ported file documents both as hook gaps). Needs a reached-home/evade `CreatureScript` hook + a ranged-profile verb — engine infra before content can be faithful. Not relabeled cosmetic: the portal is the visible end-beat of the princess event.
- **Flamelash wipe never resets the runes**: C++ `JustReachedHome` → `SetData(TYPE_FLAMELASH, FAIL)` re-toggles the 7 runes off; Rust has no evade hook, so after a wipe the rune state is inverted for the rest of the instance (pure visual — spirits spawn off GO positions regardless). Same missing hook as above.
- **Grimstone FAIL gate off-by-one**: Rust tears down with `event_phase >= 9` where C++ uses `>= 10` for the north-gate branch — during the 5 s pause at WP5 a wipe toggles GO_ARENA_2 that C++ leaves alone. 5-second window, and the C++ behavior itself rides the ACTIVATED-latch no-op (BRD-1's semantics); resolve together with BRD-1.
- **Arena combatants don't walk to the arena center**: C++ `JustSummoned` MovePoints each wave to within 10yd of the areatrigger-captured center; Rust leaves them at the gate spawn (documented as cosmetic in-file). If proximity aggro doesn't reach idle players mid-ring the wave stalls until approached — live-verify.
- **open_lock skips the lockpicking skill roll for doors**: world.rs:77725 forwards DOOR/BUTTON/GOOBER straight to `gameobject_use` before the skill-band check; C++ `Spell::CheckCast` gates all OPEN_LOCK by skill. Legit 1.12 clients pre-validate via Lock.dbc so only hacked clients notice — decide if the server-side backstop is worth extending to doors (BRD locks: 699 cells, 680 Shadowforge, 739 bar door).
- **P5 (listed only, per handoff)**: item **11446 "A Crumpled Up Note"** (BRD creature loot) has `startquest=4264` — the known unmodelled item-startquest engine gap. No other startquest item drops from map-230 creature or GO loot (DB-verified).

# Verified-faithful (checked, holds)
- Encounter-slot surface: all 13 TYPE_* slots, values, skip-same guard on Tomb, FLAMELASH not stored, IRON_HALL never returning to NOT_STARTED after start (test pinned), Rocknot GetData SPECIAL synthesis at 3 ales — line-matched to `instance_blackrock_depths.cpp`.
- Tomb of the Seven: dwarf order (9035,9038,9040,9037,9036,9034,9039 = aTombDwarfes), 30s `DoCallNextDwarf` clock, wake-next only when the round's newest dwarf dies, FAIL respawn+reset, Doomrel gossip gate (NOT_STARTED|FAIL) + text 2601/-1230003; combat door via latched `SetDoorOpen` (immune to BRD-1).
- Jail Break machine: phase mapping incl. the case-2 double-kill bump for the Jaz cell (Ograbisi+Jaz), jailer-death → SPECIAL only while IN_PROGRESS, Windsor WP table 1-58 texts, supply door/crate at WP16/20, morph at 21 (Rust `morph` = full `UpdateEntry` — 9682 with faction/name), Frenzy 15167 at 22.
- Cell doors data path: locks 699 (Prison Cell Key) on 170562-170569; Opening-spell/key path routes `open_lock` → `gameobject_use` → `dbscripts_on_go_template_use` (commands 0 TALK + 22 SET_FACTION rows fire; jailers 9677/9678/9680/9681 turn faction 54) — the P4 door variant is covered by the DOOR forward at world.rs:77725.
- Shadowforge Lock path: guid-keyed `dbscripts_on_go_use` 2300093 (OPEN_DOOR 11 / CLOSE_DOOR 12 with explicit reset delays 10/7200 targeting guids 2300094/95/33/97) — commands and guid-keyed dispatch both implemented (world.rs:72534 uses `object_guid.counter()`); locks 680 on the Lock + East Garrison Door are Lock.dbc data.
- Dark Keeper path: all six portrait GOs (161456-59, 164818-19) drive command-10 TEMP_SUMMON scripts (implemented) summoning keepers 9437-9443+9445 at explicit coordinates; no P1 source-vanish (source GO persists).
- Relic vault: exactly 12 script-bound coffer doors (174554-64 + 174566, matching DB scriptnames; 174565 Dark Coffer door correctly unbound), 12-count wake, constructs held inert & position-filtered (vault volume), Doomgrip summon + DONE only when all vault npcs die while IN_PROGRESS (test pinned).
- Ring of Law: AT 1526 dispatch, banner marker 5 (`DATA_BANNER_BEFORE_EVENT`) promotion to SPECIAL, SummonThelrinDnd (27517, item 21986) state machine matches `OnEffectExecute`, phase machine 0-12 incl. empty case 6 re-fire, wave templates/counts (aRingMob), gladiator roll loop (forced-tail condition identical), FAIL teardown despawns summons+Grimstone, challenge credit 9015/16166 for incomplete players, spoils only on SPECIAL→DONE.
- Grim Guzzler: ale-mug/boar GoUse (165738/165739) with Plugger-present + roused guards, EventCtx notify sender = the thieving player (AttackThief target correct), 3-theft flip, pickpocket (921) delayed outrage, Plugger warlock kit incl. shadow-bolt `urand(36,63)*100`, riot on death (patron faction 54, Phalanx StartEscort), Ribbly-death patrol gated on bar/Plugger not roused, patrol 3-beat yells (-1230048/49) + SPECIAL transient + wipe-reactivation skip (Phalanx WP2 arm), Hurley 3-keg summon + crony immunity flags (0x100/0x200 = 1.12 values, checked against Unit.h) + WP6 engage.
- Boss kits: Gerstahn (4/14/32/8s init, 7/10/30/25s repeats), Angerforge (Flurry 15088/Enrage 15097 triggered on aggro, 8+2 alarm adds at aAlarmPoint, 30s despawn, 3min re-arm, <30%), Flamelash (Fire Blast, 4 Fireguard posts, per-rune 15-30s spirit timers, spirit 13489 empower at contact), Dagran (yell set, CallForHelp 166yd, Hand 17492 5-10s, Avatar 15636 18s, frees Moira to faction 734 alive-only), Moira spell kit/heal-the-emperor loop, Ironhand Guardian two-phase stone/gout (10255/15533/15529, 4-30s then 20-40s), senator-death Dagran gloat with 30s gate (test pinned).
- Graveyard (cat 6): zone 1584 → `game_graveyard_zone` id 636 (Thorium Point, faction 0); `entrance_graveyard` resolves cross-map zone links — BRD ghosts are served. Entrance areatrigger 1466 present in `areatrigger_teleport`.
- Constants sweep: factions 754/15/54/122/734, GO ids vs blackrock_depths.h, text ids (-1230000..-1230070), quest ids 4322/4295/4201/9015/4003/4362, spell ids — all value-matched against the opened headers, not just tags.

# Acknowledged divergences
- Cosmetic omissions documented in-file and confirmed harmless: Grimstone teleport/flash spells (15742/6422/15737-41) and UNIT_FLAG_SPAWNING, arena-crowd cheer + FACTION_ARENA_NEUTRAL spectators, PATRON_EMOTE/PISSED chatter, Windsor `SetFacingToObject` beats, Rocknot facing-the-donor, `SPELL_STONED` modeled as UNIT_FLAG_UNINTERACTIBLE (Uldaman precedent).
- BRD instance state not persisted (fresh-per-entry 5-man) — instance-framework scope, settled by prior reports (F1-F4 open items there); the C++ `Save/Load` arm is deliberately unported.
- `DoUseDoorOrButton(GO_JAIL_SUPPLY_CRATE)` — upstream calls it on a type-10 goober, which cmangos error-logs and no-ops; Rust `use_door` toggles it. Neither shows the C++-intended anim; equal-or-better, not a finding.

# Deferred (tracked)
- Item-startquest engine design (P5) — being designed separately per the handoff; BRD instance: item 11446 → quest 4264 (see flagged list).

# Ledger & tag discrepancies
- `reports/parity/gameobject__GameObject_Use.md` acknowledges the `.max(1)` auto-close clamp as "behaviorally near-identical" — the C++ Update gate (`GameObject.cpp:544`) requires `GetAutoCloseTime() != 0`, so autoclose-0 doors latch open upstream; the acknowledgment is factually wrong and masked BRD-1.
- `blackrock_depths.rs:236` doc comment says "the (not-yet-ported) BRD instance" above TYPE_FLAMELASH — stale; the instance is ported in the same file.
- The file's module doc claims "the cosmetic-only crowd/patron reactions ... are the sole omissions" — the omissions in BRD-3/4/5/6/7/8 are real and undocumented.

# Out of scope
- None encountered (no Eluna/PlayerBot/SOAP symbols in this slice).

# Coverage
- C++ symbols in slice: instance_blackrock_depths (13-slot SetData/GetData/OnCreatureCreate/Death/Evade/EnterCombat/Update/Load), 5 boss files, npc_grimstone + at_ring_of_law + SummonThelrinDnd, npc_phalanx, npc_mistress_nagmara (+Gossip/QuestRewarded), npc_rocknot (+QuestRewarded), npc_marshal_windsor (+QuestAccept), npc_dughal/npc_tobias, npc_hurley_blackbreath, boss_doomrel, boss_plugger_spazzring, go_bar_beer_keg/go_shadowforge_brazier/go_relic_coffer_door/go_bar_ale_mug, at_shadowforge_bridge, npc_ironhand_guardian, FiveFatFingerExplodingHeartTechnique — all read in full; Rust counterparts read in full (3388 lines) + engine seams (gameobject_use, open_lock/use_chest, use_door_or_button/reset/change_door, dbscript buddy resolution + cmd 27, negative-spawntime GO load, finish_quest, notify/EventCtx).
- Data cross-checked live: map-230 dbscripts (all command ids in use: 0,10,11,12,22,27 — all implemented, 27 starved by BRD-2), GO templates/locks/flags/addon states, spawn counts, script_waypoint paths (9023/9502/9503/9537/10096), graveyard links, startquest loot scan, gladiator spell lists, banner item.
- Not audited: Franclorn Forgewright / Dark Iron Legacy ghost-gossip (map 0, outside instance slice — noting only that Rust has a ghost-only-visibility aura mechanism at world.rs:22828); Gloom'rel smelting gossip / Spectral Chalice (gossip+conditions data path, no scripted C++ counterpart in this directory).
- Tests run: none (read-only audit); existing in-file instance tests (17) read and used as evidence.
