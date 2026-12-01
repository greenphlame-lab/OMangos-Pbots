---
area: Dire Maul (map 429, East/West/North)
slice: instance_dire_maul.cpp + dire_maul.cpp + DM-specific DB data (dbscripts/gossip/EventAI/conditions/loot)
cpp_root: ../mangos-classic
rust: crates/content/src/kalimdor/dire_maul.rs + crates/world-core/src/{world,conditions,scripts}.rs
status: FIXED (deep-check majors batch 3, 2026-10-20)
checked: 2026-07-02
---

# Summary

The instance backbone (encounter slots, pylon/force-field logic, Ironbark redemption morph, Prince
betrayal, King-Gordok surrender chain, tribute-count instance condition, Dreadsteed ritual state
machine) is ported faithfully and unit-tested. The breakage is all in the *plumbing around* it:
**4 broken-visible findings** (Pusillin chase / Crescent Key hard-block, Conservatory Door never
opens, Gordok Tribute chest never spawns, Slip'kik ice trap inert) and **3 broken-subtle** (Felvine
Shards pre-spawned, West Library door gating, King-aura not removed on leave), plus cosmetics.
Three of the four criticals are *general engine gaps* that will bite other dungeons: unported
`CONDITION_LAST_WAYPOINT` (33), the `SCRIPT_COMMAND_MOVEMENT` waypoint arm (no template-path
fallback, no per-point movement-dbscript firing), and instance-summoned NPCs not starting their
`creature_movement_template` path. NOTE: the dispatch brief's "implemented dbscripts commands" list
is stale — commands 21/32 etc. ARE handled (21 as a safe no-op, 32 fully); no DM dbscript row uses
an unimplemented command.

# Findings

## East

## DM-1: Pusillin chase dead — Crescent Key unobtainable [broken-visible, CRITICAL]
- Mechanic category: (3) key gates + (2) gossip-driven event; root cause: **new** (unported condition kind)
- Oracle: no C++ script — the chase is pure data. `gossip_menu_option` menu 5709 (Pusillin 14354)
  options 0–4 → scripts 570901–570905, each gated by conditions 389/720/390/722/723, ALL of type
  **33 `CONDITION_LAST_WAYPOINT`** (wp 1/9/19/32/38 exact); the `gossip_menu` 5709 texts carry the
  same conditions. Movement scripts 1435401/1435402 pause him (cmd 32) + re-add gossip flag at each
  stop; 570905 finally summons 4× Wildspawn Imp 13276, casts 22735, sets faction (cmd 22) → fight.
- Rust: `crates/world-core/src/conditions.rs:341` — kind 33 falls to `log_unported` → **false**
  (module doc says so explicitly). `ConditionContext` is player-only; there is no condition-source
  (the gossip NPC) and no "last reached waypoint" read anywhere. Everything else in the chain IS
  implemented: Pusillin (movementtype 2) patrols via the template fallback (world.rs:32748), cmd 32
  pause (world.rs:46335), cmd 29/25/10/15/22, movement dbscripts on patrol nodes (fire_patrol_arrival
  world.rs:45099).
- Difference/reachability: every option/text of menu 5709 fails closed → the chase can never start;
  Pusillin is faction 35 (friendly, unattackable). Crescent Key 18249 drops ONLY from him
  (creature_loot_template: single row, 100%). Locks 1562 on doors 177221 (Warpwood), 179549 (North
  library), 179550 (West library) need that key. East wing progression hard-blocked.
  (Condition 978, also type 33 on Mizzle's wp 7, gates his "Henchmen? Tribute?" option — same fix.)
- Triage: **general-engine**. Implement condition 33: expose the patrol cursor's last-reached point
  (the `patrols`/WaypointGenerator already track node indices) and thread a condition *source*
  (gossip giver) into `ConditionContext`. value2: 0 exact, 1 `wp <= v1`, 2 `wp > v1`
  (Conditions.h:71).
- Resolution: FIXED — already, by commit `0ded607d` (2026-07-03, "condition 33 + cmd-20 default-path
  patrol — unblock Dire Maul East"), **the day after this report was written on 2026-07-02**. The prose
  was never updated, so a CRITICAL sat open against working code for a month.
  Verified end to end rather than taken on trust: `conditions.rs:377-393` implements kind 33 with the
  mode switch taken from the C++ `case` rather than the inverted `Conditions.h` comment (0 exact,
  1 `v1 <= wp`, 2 `v1 > wp`); `ConditionContext.source_last_waypoint` is fed by
  `map_data_reads.rs:3992` -> `escort.patrols[guid].last_reached`, which `motion_state.rs:892` sets in
  `fire_patrol_arrival` (upstream `m_lastReachedWaypoint`); and the gossip giver is threaded as the
  condition SOURCE at BOTH eval sites — the option filter (`gossip_state.rs:617`) and the menu text
  (`gossip_state.rs:750`).
  Pusillin genuinely patrols: `creature.4290921` has no `creature_movement` rows, `movementtype = 2`,
  and `creature_movement_template (14354, path 0)` carries 38 points, so `place_creature`'s
  `GetDefaultPath` fallback starts it.
  Reachability re-measured by number: menu 5709's five options map to scripts 570901-570905 and
  conditions 389/720/390/722/723, all type 33 at waypoints 1/9/19/32/38 with `value2 = 0`. Condition
  978 (Mizzle, wp 7) rides the same code.

## DM-2: Conservatory Door never opens (Ironbark the Redeemed walk) [broken-visible, CRITICAL]
- Mechanic category: (1) door + (2) gossip/altar chain; root cause: **new** engine gap (P1-family:
  dbscript chain depends on movement infra that isn't there)
- Oracle: data-driven. Gossip 5602 on Ironbark the Redeemed (14241, morphed from 11491 on Zevrim's
  death — the morph itself is ported): script 5602 = cmd 29 (drop gossip flag), talk 9099, **cmd 20
  datalong 2 (MOVEMENT → WAYPOINT, pathid 0)**. 14241's path lives ONLY in
  `creature_movement_template` (5 points, pathid 0); point 5 carries movement script **1424101**:
  emotes, `cmd 11 OPEN_DOOR guid 4290028` (Conservatory Door 176907), kneel, despawn.
- Rust: world.rs:45941 (cmd 20 WAYPOINT arm) → `walk_creature_waypoints` (world.rs:50249) which
  reads **only the guid-keyed `waypoint_paths` (`creature_movement`)** — no
  `movement_templates.get(&(entry, 0))` fallback (the fallback exists in `place_creature`,
  world.rs:32756, with an explicit GetDefaultPath provenance comment, but not here). Ironbark has no
  guid path → the step is a silent no-op. Even if it walked, `walk_creature_waypoints` drives
  straight to the final point and `tick_move_arrivals` (world.rs:49447) fires only
  `CreatureScript::on_movement_inform` — never `dbscripts_on_creature_movement` — so 1424101 would
  still not run. Door 4290028 never opens; Alzzin's wing is unreachable through the Conservatory.
- Triage: **general-engine** (any gossip/dbscript-started waypoint walk with a template-only path +
  per-point scripts is broken everywhere). Fix: make the cmd-20/`ACTION_T_CHANGE_MOVEMENT` waypoint
  arm resolve paths like `place_creature` (guid → template(entry, pathid)) and `start_patrol` it so
  `fire_patrol_arrival` runs node scripts, instead of the straight-to-end shortcut.
- Resolution: FIXED — already, by the same commit `0ded607d`, and likewise never written down.
  `motion_state.rs:579 walk_default_waypoints_patrol` resolves the guid path to
  `movement_templates[(entry, 0)]` and calls `start_patrol`; the cmd-20 arm routes `path_id == 0` to it
  while a non-zero path still drives straight to the last point, matching `MovePath`.
  `fire_patrol_arrival` then starts each node's `CreatureMovement` dbscript.
  Data chain verified by number: `dbscripts_on_gossip` 5602 is `29/1/2` @1000, talk 9099 @3000, then
  **cmd 20 datalong=2 datalong2=0** @7000. Ironbark 14241 has 0 `creature_movement` rows and a 5-point
  template path whose point 5 carries `scriptid = 1424101`, which at @9000 is
  `cmd 11 OPEN_DOOR guid 4290028` — GO 176907 on map 429. Reachable today.

## DM-3: Felvine Shards spawned from map load (and gone forever after one loot) [broken-subtle]
- Mechanic category: (2)/(5); root cause: **new** (script-spawn dormancy keyed only to *dbscript*
  respawn targets)
- Oracle: instance_dire_maul.cpp:241-245 — `TYPE_ALZZIN DONE` → `DoRespawnGameObject` each stored
  `GO_FELVINE_SHARD` (179559). The 12 spawns have `spawntimesecs = -604800` → `m_spawnedByDefault
  = false`: they exist only after Alzzin dies (quest 5526 "Shards of the Felvine").
- Rust: dire_maul.rs:419 queues `MapEffect::RespawnGameObject { entry: GO_FELVINE_SHARD }` — but
  (a) at load, a negative-spawntime GO is parked dormant only if a *dbscript* command-9 targets its
  guid (world.rs:31913 `respawn_targets`); no dbscript targets the shards (their respawner is the
  instance script), so they are **placed immediately** — lootable before Alzzin, a sequence break;
  (b) the effect handler (world.rs:73165) only pulls forward `respawning_objects` (used objects on
  cooldown) and never raises `dormant_objects`, so once looted (they park dormant via
  world.rs:74473) Alzzin's death cannot bring them back.
- Triage: **general-engine**: let a MapScript declare instance-respawned GO entries as dormant-at-
  load (or treat `RespawnGameObject{entry}` as also raising dormant script-spawn objects of that
  entry). Same shape will exist in any instance that uses `DoRespawnGameObject` on negative-spawn GOs.
- Resolution: FIXED 2026-07-02 (engine G-6, on main uncommitted). All 12 Felvine Shard spawns
  (non-event negative spawntime) park dormant at load (`go_spawn_starts_dormant`,
  world.rs:31927-31942), and the existing `TYPE_ALZZIN DONE` push (dire_maul.rs:419) now raises
  them: `MapEffect::RespawnGameObject{entry}` sweeps pending + dormant spawns of the entry through
  `raise_gameobject_spawn` (world.rs:73392 / :33309) — dormant script-spawns place for their
  `-spawntimesecs` (7 days here), and a shard looted then parked dormant again is re-raisable on
  the next Alzzin kill. Dreadsteed interplay verified: the bell/wheel/candle (guids 4290342-4)
  are cmd-9-by-guid targets of J'eevee's movement dbscripts 1450005-7 — dormant before and after
  this change, raised on his circle walk (now via `raise_gameobject_spawn`); the one
  dbscript-raised portal (guid 4290345, event 8428) likewise; the Gordok Tribute chest's raiser
  (Mizzle movement script 1435308) too. Newly dormant with NO raiser: the ritual circle 179668,
  symbols 179669-71 and the other 17 portals — upstream raises those from
  `ProcessDreadsteedRitualStart`/the wave glow, which dire_maul.rs:819 documents as its cosmetic
  unported tail; they were wrongly always-visible before, now they are absent until that tail
  lands (cosmetic either way, the ritual gameplay is unaffected).

## East — checked & faithful
- Zevrim Thornhoof: EventAI-only upstream (rows 1149001/2 — casts 22478 + 22651 Sacrifice); spell
  22651 = teleport-to-`spell_target_position` (row present for map 429: -25.98,-448.24) + stun +
  health leech; Rust spell engine supports DB-position teleports (spells.rs:1185). Death →
  `TYPE_ZEVRIM DONE` → Ironbark morph + say: ported + unit-tested.
- Old Ironbark morph adopts the FULL new template (npcflags 0 → 1, gossipmenuid) — finish_morph
  (world.rs:49521) swaps whole `Creature` fields; gossip appears only post-redemption, as upstream.
- Alzzin the Wildshaper: pure EventAI (ACID) — 40% HP row 1149214 `ACTION_T_SET_INST_DATA(0,SPECIAL)`
  (wall crumble) + satyr adds via `ACTION_T_SUMMON_ID` (rows 1149215-19, 15× 11460) + death row
  1149221 SET_INST_DATA(0,DONE); Rust EventAI supports actions 34/32/22/28/48 (ai.rs consts,
  world.rs SET_INST_DATA → `map_script_set_data`). Wall/vine/slot logic ported + tested.

## West

## DM-4: West Library door enter-gating missing (Shen'dralar shortcut) [broken-subtle]
- Mechanic category: (1) door start-state / (3) gate; root cause: content-specific (missing
  OnPlayerEnter port)
- Oracle: instance_dire_maul.cpp:62-73 + 179-182 — on player enter, if entering near DM North
  (2D within 20yd of 260,-20) and `TYPE_WARPWOOD != DONE` → West Library door 179550 gets
  `GO_FLAG_NO_INTERACT` (cannot be opened at all); otherwise `GO_FLAG_LOCKED` (Crescent Key).
- Rust: `MapScript::on_player_enter` hook EXISTS (scripts.rs:1166) but `InstanceDireMaul` does not
  implement it; the door keeps its template flags 34 (LOCKED|NODESPAWN) permanently — a
  North-first group can open the library shortcut with just the Crescent Key, which upstream forbids
  until Tendris Warpwood is dead.
- Triage: **content-specific** (implement on_player_enter in dire_maul.rs + a MapEffect to toggle GO
  flags — check whether a SetGameObjectFlags effect already exists; if not, small engine verb).
- Resolution: **FIXED** (2026-07-02, content half — the G-15 engine surfaces landed in 4c9a6f29).
  dire_maul.rs: `north_before_west: bool` field (`m_bDoNorthBeforeWest`, dire_maul.rs:263, default
  false like the upstream ctor), set in the new position-carrying `MapScript::on_player_enter_at`
  override (dire_maul.rs:704-719): `within 20yd 2D of (260,-20)` (the module's existing squared-
  distance idiom, matching upstream `IsWithinDist2d(260.0f, -20.0f, 20.0f)`)
  `&& slot(TYPE_WARPWOOD) != DONE`. Gating applied via the shared `gate_west_library_door` helper
  (dire_maul.rs:370-385): `MapEffect::SetGameObjectFlag { 179550, GO_FLAG_NO_INTERACT 0x10,
  on: north_before_west }` + `{ …, GO_FLAG_LOCKED 0x02, on: !north_before_west }` — exactly
  upstream's `DoToggleGameObjectFlags` pair (instance_dire_maul.cpp:71-72); the same helper runs
  from the new `on_object_create` `GO_WEST_LIBRARY_DOOR` arm (dire_maul.rs:682), matching the
  `SetFlag`/`RemoveFlag` pair on a fresh spawn (:180-181, an equivalent phrasing of the same two
  toggles). Constants 179550/0x02/0x10/(260,-20,20yd) at dire_maul.rs:120-132 with upstream tags.
  Tests: `entering_by_the_north_entrance_bars_the_west_library_door`,
  `entering_elsewhere_leaves_the_west_library_door_merely_locked`,
  `the_north_entrance_stops_barring_the_door_once_warpwood_is_dead`,
  `a_freshly_spawned_west_library_door_gets_the_current_gating` (dire_maul.rs:1057-1127, each
  asserting the *last* queued state of both bits). Note: `on_player_enter` itself stays
  un-overridden (the engine fires both hooks for the same entry; a script implements one).

## West — checked & faithful
- Pylons → force field: guard grouping by generator proximity (20yd, DB coordinates instead of live
  GO reads — behaviorally equal for fixed spawns), per-pylon DoUseDoorOrButton, fifth pylon drops
  GO 179503 + Highborne Summoners charge Immol'thar with SAY_KILL_IMMOLTHAR: ported + 4 unit tests.
  P3 (ownerless GO-use) not applicable: in CMaNGOS-classic data the pylons are instance-driven
  buttons, no player-Use path.
- Prince Tortheldrin betrayal on Immol'thar death (say, faction 14, chest-aura 179563 removed):
  ported + tested. Tendris death → Warpwood door: ported + tested.
- Dreadsteed wing plumbing (ritual itself previously gameplay-verified — not re-audited):
  event 8420/8428 native handlers registered (lib.rs:1067-1068); their DB tails use commands
  0/36/31/9/43/10 — all implemented; wave relays 1450101-1450110 are pure cmd-10 temp-summons with
  the wave mob as summoner, matching `WarlockMountRitualAi::on_summoned`. Lord Hel'nurath death →
  TYPE_DREADSTEED DONE: ported. Gordok-courtyard portal respawn on 8428 (guid 4290345) works
  (dormant at load via respawn_targets; cmd 9 raises it).
- Tribute-chest instance condition evaluated in LOOT path: `loot_view` → `condition_satisfied` →
  full `ConditionContext` incl. `instance_condition` → `check_condition_criteria_meet` (world.rs:
  78210ff, 61577, 73793). Condition chain 739-744 (type 18 ids 1-6 + OR cascades) resolves.

## West — flagged (needs judgment)
- **Dreadsteed fail-on-empty missing**: upstream `Update()` FAILs TYPE_DREADSTEED when players hit 0
  during the J'eevee phase (and the all-dark check runs unconditionally once he's gone). Rust has
  the all-dark/snuff-clock fail (verified live previously) but no players-gone check; whether the
  fresh-per-entry map teardown on empty makes this moot depends on the 30-min soft-binding window
  (re-entering the same instance mid-ritual after a full wipe-release would find it still
  IN_PROGRESS and the waves advanced unattended). Needs a judgment: mirror the player-count fail in
  `InstanceDireMaul::update` (cheap) or accept teardown semantics. Live-verify either way.
- **Prince respawn while TYPE_IMMOLTHAR == DONE** should re-apply hostile faction on create
  (instance_dire_maul.cpp:90-93). Rust `SetCreatureFaction` is a live-entity write; a respawned
  Prince reverts to template faction. Reachable only if the party kills Immol'thar, wipes to the
  Prince, and outlives his respawn timer inside the same instance — rare; one line in
  `on_creature_create` once a faction-restore-on-respawn story exists.
- **J'eevee never walks path 1** (summoned without a path), so his movement scripts 1450005-7
  (ritual circle 4290344 + side portals 4290342/43 respawn) never fire — module doc declares the
  circle/portal glow a cosmetic tail; with `MapEffect::SummonCreatureOnPath` now in the engine the
  cosmetic could ride `path_id: 1` for free. (Same one-line shape as DM-5's fix.)

## North

## DM-5: Gordok Tribute chest never spawns [broken-visible, CRITICAL]
- Mechanic category: (4) tribute-run state machine + (2); root cause: **new**, P1-adjacent (the
  chest's spawner is a movement dbscript on a walk that never starts)
- Oracle: instance_dire_maul.cpp:347-352 — on `TYPE_KING_GORDOK DONE`, Cho'Rush summons Mizzle the
  Crafty (14353), strips his gossip flag, `SetWalk(false)`, **`MoveWaypoint()`** — his
  `creature_movement_template` path (8 points): point 1 script 1435301 (say), point 7 script
  1435307 (re-add gossip flag, pause), point 8 script **1435308** = `RESPAWN_GAMEOBJECT 4290331`
  (Gordok Tribute 179564, spawntimesecs -3600, despawn 3600) — the ONLY spawner of the tribute
  chest in the entire DB (all dbscripts tables searched).
- Rust: dire_maul.rs:487 summons Mizzle with `MapEffect::SummonCreatureAt` — which never starts a
  patrol (`map_effect_summon`, world.rs:73064) — even though `MapEffect::SummonCreatureOnPath`
  (world.rs:73065ff → `pending_summon_paths` → `start_pending_summon_path` starting a REAL patrol
  that fires node dbscripts) exists precisely for this. Mizzle stands at the spawn point forever;
  1435308 never fires; the chest stays dormant (it IS correctly parked dormant at load as a
  respawn-target). The crowning itself works (gossip 5708 option 0, condition 977 = NOT aura 22799,
  script 570801 cmd 15 cast 22799 — force-reaction aura 139 misc 38), so a tribute run "succeeds"
  with no tribute. The module comment "Mizzle's waypoint is DB-driven, like J'eevee's" is wrong —
  nothing DB-side starts a summon's path; upstream starts it in C++.
- Triage: **content-specific one-liner**: `SummonCreatureOnPath { path_id: 0 }` (+ optionally strip
  npcflags 3 at summon so gossip only opens once 1435307 re-adds it at the throne — needs a
  set-npc-flag MapEffect or accept the early-gossip cosmetic).
- Resolution: **FIXED** (2026-07-02). dire_maul.rs:492-497 — Mizzle's summon switched from
  `MapEffect::SummonCreatureAt` to `MapEffect::SummonCreatureOnPath { path_id: 0 }` (upstream's
  `SummonCreature` + `MoveWaypoint()`, instance_dire_maul.cpp:347-352); the wrong "DB-driven"
  comment rewritten (dire_maul.rs:448-457). DB re-verified: `creature_movement_template` entry
  14353 pathid 0 has 8 points, point 8 scriptid 1435308 = cmd 9 `RESPAWN_GAMEOBJECT` guid 4290331
  (+ cmd 32 pause). **NOT gated by DM-2**: `SummonCreatureOnPath` routes through
  `pending_summon_paths` → `start_pending_summon_path` (world.rs:50731, resolving
  `movement_templates (entry, path_id)`) → `start_patrol` → `WaypointGenerator` arrivals →
  `fire_patrol_arrival` (world.rs:45101), which fires each node's `dbscripts_on_creature_movement`
  — a genuinely different route from DM-2's broken cmd-20 `walk_creature_waypoints` shortcut, so
  1435301/1435307/1435308 all fire and the tribute chest spawns. Regression test:
  `king_gordoks_death_makes_the_surviving_ogres_surrender_and_calls_mizzle` now pins
  `SummonCreatureOnPath` with `path_id == 0` (dire_maul.rs:898-905). Remaining cosmetic residuals
  (no engine verb; upstream one-liners at the summon site): (a) the npcflags gossip strip at spawn
  — no set-npc-flag MapEffect, so Mizzle's gossip is openable during the walk instead of only after
  1435307 re-adds it at the throne; (b) `SetWalk(false)` — `start_patrol` walks unless the creature
  is a `creature_runs_ooc` member, so Mizzle walks rather than runs his path. Both change pacing/
  early-chat only, not the chest spawn.
- Reopened: DEEP_W0b 2026-10-19 — Worse than the triager said. The Rust Mizzle summon sits inside the `slot(TYPE_CHORUSH) != DONE` (Cho'Rush still alive) arm. Upstream summons Mizzle whenever Cho'Rush is in storage, alive or dead; only the yell, faction change and evade are behind IsAlive(). So in a tribute run where Cho'Rush was killed (the 'kill all six' condition-0 tribute the module's own test models), Rust never summons Mizzle and the Gordok Tribute chest, whose only spawner is Mizzle's WP8 script, never appears. The triager's residuals are also real: no gossip strip (Mizzle's template NpcFlags=3 and the DB only re-adds gossip at WP7) and no SetWalk(false). Proof: `reports/parity/deep_proofs/w0/DUNGEON_AUDIT_diremaul_DM-5.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b3-effects @fa9c7b764, merged to main): Mizzle (the Gordok Tribute chest's only spawner) is summoned whenever Cho'rush is in storage; only the yell/faction stay behind the alive check (upstream TYPE_KING_GORDOK arm). Commit 7ce8712a. Test: content kalimdor::dire_maul::tests::king_gordoks_death_calls_mizzle_even_when_chorush_was_killed (RED before, GREEN after).

## DM-6: Slip'kik's ice trap inert (go_fixed_trap unported) [broken-visible]
- Mechanic category: (7) traps + (4); root cause: **new** (unported GO-AI script)
- Oracle: instance_dire_maul.cpp:637-665 `go_ai_fixed_trap` — the repaired trap (179512, spawned
  dormant, raised by quest 1193 "A Broken Trap" completescript → cmd 9 guid 4290049; the Broken
  Trap 179485 is a GO *questgiver*) polls for Guard Slip'kik (14323) within **0.5yd**, then
  `m_go->Use(slipkik)` (trap spell data3 = 5249 Ice Lock), SAY -1429004, EnterEvadeMode,
  SetImmuneToPlayer(true), temp faction 14, trap despawns. Companion spell script
  `GuardSlipkikTrigger` (31770, server-side `spell_template` row present, TRIGGERED by King of
  Gordok 22799 effect2 TriggerSpell — verified in spell_template) restores the frozen Slip'kik to
  ogre faction 45 when someone is crowned.
- Rust: no counterpart anywhere (`rg 179512|5249|31770|fixed_trap|Slipkik` — nothing). The quest/
  respawn data path works (quest-end scripts fire, chest dormancy correct), but the trap GO sits
  spawned and inert (trap data2 radius = 0, so the generic trap engine never fires it — at least it
  does not misfire on players). Consequence: Slip'kik cannot be frozen; a tribute run must kill him,
  permanently losing one tribute tier.
- Triage: **content-specific**: a GO script (the GO-AI trait with `update(GoSpawnCtx)` exists,
  scripts.rs:657) or an `InstanceDireMaul::update` poll over the trap guid + Slip'kik position; plus
  the 31770 dummy handler (restore faction 45).
- Status 2026-08-02: **CONFIRMED, and every precondition already works** — what is missing is four
  verbs on the shared engine surface, not content.
  GO 179512 "Fixed Trap" (type 6, lock 95, **data2 radius 0** so the generic trap engine correctly
  never fires it, data3 spell 5249) spawns at `spawntimesecs -7200` and is therefore dormant via
  `go_spawn_starts_dormant`; quest 1193's `completescript` raises it. Measured: the trap sits 18.3 yd
  from Slip'kik's spawn (14323, guid 4290914, `movementtype = 1`), so the mechanic is player-driven —
  the party lures him onto it. Consequence stands: a tribute run must kill Slip'kik and loses a tier.
  `GoSpawnCtx` (`world.rs:2255`, 27 verbs) is the right shape and already has `nearest_creature`,
  `evade_creature_home` and `despawn_self`. **Needs four additions in `world.rs`:**
  `creature_script_text` (= `DoScriptText(SAY_SLIPKIK_TRAP)`, `script_texts.-1429004` "Doh!", type 0);
  `set_creature_faction` (upstream `SetFactionTemporary(14, TEMPFACTION_RESTORE_RESPAWN)` — our respawn
  re-reads the template, which IS that flag's semantics); `set_creature_unit_flag` for
  `SetImmuneToPlayer(true)` = `UNIT_FLAG_IMMUNE_TO_PLAYER` **0x0000_0100** (`Unit.h:476`); and a
  `GAMEOBJECT_TYPE_TRAP` arm in `gameobject_self_use` (`world.rs:56082`), which today drops the data3
  cast. That last one is low stakes — 5249 Ice Lock is `effect1 = 77 SCRIPT_EFFECT` with no aura, so it
  is visual only and the real freeze is the faction/immune pair. Upstream's own comment declines the
  "UnitFlags 16"; do not port that.
  Content side is ~70 lines once those land, and also needs `InstanceDireMaul::on_creature_create` to
  store Slip'kik's guid plus a `select_guid` arm — the faithful stand-in for
  `GetSingleCreatureFromStorage`. The companion 31770 SpellScript was deliberately NOT landed alone:
  Slip'kik's template faction is already 45, so without the trap it can never fire, and an isolated
  no-op script is the half-item this campaign bans.
- Resolution: FIXED — four engine verbs on `GoSpawnCtx` (`creature_script_text`,
  `set_creature_faction_temporary`, `set_creature_unit_flag`) plus a `GAMEOBJECT_TYPE_TRAP` arm in
  `gameobject_self_use` routing to the existing `spring_trap_object`, including upstream's
  `if (scriptReturnValue) return;` (`GameObject::Use`, `:1534-1573`). Content: `GoFixedTrap` (179512) and
  `GuardSlipkikTrigger` (31770) in `dire_maul.rs`, both registered, with Slip'kik stored in
  `on_creature_create` behind a `select_guid` arm — the faithful stand-in for
  `GetSingleCreatureFromStorage`.
  Verified against the live DB rather than assumed: GO 179512 is type 6 with `data2` diameter **0**, so
  the generic trap engine can never fire it; `data3` 5249; `spawntimesecs` -7200;
  `script_texts.-1429004` is "Doh!" type 0 (SAY); `creature_template.faction` for 14323 is 45; and the
  trap sits **18.31 yd** from Slip'kik's spawn (SQL-computed), which is what makes the mechanic
  player-driven — the party lures him onto it. 22799's `effect2 = 64` triggers 31770. Upstream's
  declined "UnitFlags 16" not ported.
  RED, engine: `a_trap_used_on_a_unit_casts_its_trap_spell_at_that_unit` with the TRAP arm removed.
  RED, content: `the Fixed Trap (179512) must carry the AI that catches Guard Slip'kik`, and
  `left: None / right: Some(ObjectGuid(4290914))`.

## DM-7: King of the Gordok aura not removed on leaving the map [broken-subtle]
- Mechanic category: (4)/(6); root cause: **new** (missing engine hook)
- Oracle: instance_dire_maul.cpp:75-79 `OnPlayerLeave` — removes aura 22799 whenever a player
  leaves DM.
- Rust: `MapScript` has NO on_player_leave hook at all (scripts.rs:1121-1272; `rg on_player_leave`
  → nothing). A crowned player keeps the force-reaction aura (and its ogre-friendliness) after
  leaving, and can carry it into a *fresh* DM North instance — skipping the ogre-aggro of a new
  tribute run and hiding Mizzle's crowning option (977) there.
- Triage: **general-engine** (add the hook — upstream also uses OnPlayerLeave elsewhere) +
  one content line.
- Resolution: **FIXED** (2026-07-02, content half — the G-16 `on_player_leave` hook landed in
  4c9a6f29). dire_maul.rs:721-732 — `MapScript::on_player_leave` queues
  `MapEffect::RemoveCreatureAura { guid: player, spell: SPELL_KING_OF_GORDOK 22799 }`
  (dire_maul.rs:102); the engine's `remove_aura` is a holder-generic no-op when the aura is
  absent, so the unconditional queue equals upstream's `HasAura` guard +
  `RemoveAurasDueToSpell(SPELL_KING_OF_GORDOK)` (instance_dire_maul.cpp:75-79), and the hook
  fires before the departing player's aura snapshot persists (world.rs:84007 seam). Test:
  `a_leaving_player_sheds_the_king_of_the_gordok_crown` (dire_maul.rs:1128-1141).

## North — checked & faithful
- King Gordok death → Kromcrush + Cho'Rush turn friendly (only if their slots aren't DONE), Cho'Rush
  yells, Mizzle summoned: ported + unit-tested. (Cosmetic gaps: upstream also EnterEvadeMode's a
  mid-combat Kromcrush, and sits Cho'Rush on create when the king is already dead — both missing,
  cosmetic.)
- Tribute condition (0–6 alive of Mol'dar/Fengus/Slip'kik/Kromcrush/Cho'Rush/Stomper Kreeg):
  `check_condition_criteria_meet` ports the upstream count-compare exactly, unit-tested; loot-path
  wiring verified (see West section note).
- Guard/boss death slots (Mol'dar/Fengus/Slip'kik/Kromcrush/Cho'Rush/Stomper Kreeg/King): all in the
  Rust `on_creature_death` match.
- Knot Thimblejack's cache 179501: dormant at load (respawn-target), raised by quest-end script 5525
  (quests 5525 + repeatable 7429, cmd 9, 43200s) — engine runs QuestEnd dbscripts (world.rs:71766).
  Ball and Chain 179511 + Ogre Tannin Basket 179499 + Broken Trap 179485: normal positive spawns.
- Gordok ogre suit: fully data-driven and previously verified (module comment documents conditions
  926/927, force-reaction disguise via aura, recipes 22813/22815 taught by gossip scripts
  566701/566702); Kromcrush "prisoners" trick option rides condition 928 (aura 22736 of the worn
  suit) — aura conditions supported.
- North library door 179549 + Warpwood door 177221: template flags 34 (LOCKED, lock 1562 = Crescent
  Key); door-by-key opens through the Opening-spell → `open_lock` → `gameobject_use` route
  (world.rs:77712ff) — gated in practice on DM-1 (no key without Pusillin).
- Dbscript command sweep over every DM-referenced script id (gossip 5602/5708xx/5709xx/566701-2,
  movement 14241xx/14353xx/14354xx/14500xx, quest-end 1193/5525, events 8420/8428, relays
  1450101-1450110): commands {0,1,9,10,11,15,18,20,21,22,25,28,29,31,32,36,43} — all implemented
  (21 SET_ACTIVEOBJECT is an intentional no-op; maps here are always active). **No engine-gap rows.**
- Graveyard/spirit release: zone 2557 → `game_graveyard_zone` id 849 (map 1 Feralas, -4590/1632)
  present; instance graveyard + area-parent fixes (8650ea34 / ad7ded5d) have the data they need.
  Entrances: areatrigger_teleport 3183-3189, level 45, no key/quest gates — matches upstream.
- EventAI action coverage for all DM creatures ({1,5,11,22,28,30,32,34,39,48,57}): every action has
  a Rust const + executor arm (ai.rs:98-194); Cho'Rush's RANDOM_PHASE/SET_RANGED_MODE included.

# Item-startquest occurrences (P5 — list only, engine gap tracked separately)
DM loot items with `startquest != 0` (all class-book drops): 18356→7498 (Garona), 18357→7499
(Codex of Defense), 18358→7500 (Arcanist's Cookbook), 18359→7501 (Light and How to Swing It),
18360→7502 (Harnessing Shadows), 18361→7503 (Greatest Race of Hunters), 18362→7504 (Holy Bologna),
18363→7505 (Frost Shock and You), 18364→7506 (The Emerald Dream), 18401→7507 (Foror's Compendium).
None of these quests can currently be started from the looted book.

# Oracle-gap notes (absent in CMaNGOS classic too — NOT port divergences)
- Guard tribute buffs (Fengus' Ferocity/Mol'dar's Moxie/Slip'kik's Savvy) on gossip while crowned:
  no CMaNGOS classic implementation (SD%Complete 70 header lists the gaps); vmangos implements them
  in its instance script (src/scripts/kalimdor/feralas/dire_maul/instance_dire_maul.cpp) if the
  project wants to go beyond the oracle.
- Ogre-suit-for-Tribute-Run "Maul event" and Warpwood pods: flagged unimplemented in the oracle's
  own SD header; nothing to port.

# Acknowledged divergences (documented in module docs / prior reports)
- Fresh-per-entry, no encounter persistence (upstream Save/Load) — instancing framework decision,
  settled by INSTANCE_FRAMEWORK_SWEEP.md.
- Ritual snuff-clock uses a fixed 37.5s mid-range instead of urand(30,45)s and lives on the
  instance instead of per-object GO-AI — behaviorally equivalent, documented, gameplay-verified.
- Generator guard grouping uses DB spawn coordinates instead of live GO position reads — fixed
  spawns, equal outcome.

# Live-verify queue
- Tribute-run end-to-end after DM-5/DM-6 fixes: crown → Mizzle walk → chest spawn → loot tiers
  match alive-boss count.
- Dreadsteed wipe-release during J'eevee/wave phases (fail-on-empty vs map teardown).

# Coverage
- Oracle symbols: instance_dire_maul (all hooks), go_fixed_trap, GuardSlipkikTrigger,
  event_spells_warlock_dreadsteed, npc_warlock_mount_ritualAI, DreadsteedQuestObjects,
  RitualCandleAura, SummonNetherWalker — all examined. SummonNetherWalker (22876, wave-demon
  self-despawn on summon) not checked against a Rust counterpart (wave internals were
  gameplay-verified previously; low risk).
- DB surface: all DM gossip menus/options/conditions, all dbscripts referenced by DM ids, EventAI
  for 17 DM creatures, GO templates/spawns/addon states, loot conditions, graveyard, areatriggers,
  startquest items.
- Tests run: none (read-only audit); existing dire_maul.rs unit tests read and matched to upstream.
