---
area: dungeon mechanics — Deadmines (36), Shadowfang Keep (33), The Stockade (34), Gnomeregan (90)
slice: instance scripts + boss AIs + DB-driven mechanics (7 categories, patterns P1–P6)
cpp_root: ../mangos-classic
baseline: per UPSTREAM_SYNC.md content ledger
status: FIXED (LE-1..LE-9 all carry Resolutions; LE-8 verified and resolved 2026-08-03)
checked: 2026-07-02
fixed: 2026-07-02 — LE-4/LE-6/LE-7/LE-9 (the content-side findings) + LE-1 (engine, the
  open_lock→gameobject_use convergence) + LE-2 (engine G-6: dormant-at-load + the dormant-raise
  seam, see LE-2 Resolution) + LE-5 (content consumer of the SetGameObjectFlag verb, engine
  4c9a6f29); LE-3 (delayed-step source snapshot) landed later; LE-8 (the Use-route lock skill
  gate) verified and resolved 2026-08-03
---

# Summary

All four instances have substantial, mostly-faithful Rust ports (Deadmines/SFK/Gnomeregan modules
in `crates/content/src/eastern_kingdoms/`; Stockade correctly has no script upstream and its DB
content is engine-generic). The big divergences are **general-engine**, not content: (1) chests
opened via the Opening cast — the only path a real 1.12 client uses — never fire their
`dbscripts_on_go_template_use` script; (2) negative-`spawntimesecs` gameobjects (1541 spawns
worldwide) are placed visible at load instead of waiting for a script/instance respawn; (3) delayed
dbscript steps are dropped when their GO source despawns first (upstream keeps despawned GOs
resolvable). Together these break the Deadmines gunpowder→Overseer ambush and the
Mysterious-Chest / Red-Rocket / Explosive-Charge spawn gating. **9 CONFIRMED findings**
(0 critical-wire, 4 general-engine, 5 content), **5 FLAGGED** for judgment.

# Findings (CONFIRMED-DIVERGENCE)

## LE-1: Opening-cast chest path skips `dbscripts_on_go_template_use` [severity: broken-subtle; general-engine; pattern P4]
- Instance: Deadmines (exemplar); 12 chests globally.
- C++: `src/game/Entities/GameObject.cpp:1446-1448` — `GameObject::Use` starts
  `SCRIPT_TYPE_GAMEOBJECT_TEMPLATE` for every GO type before the type switch, and
  `Spell::SendLoot`'s CHEST arm calls `Use(m_caster)`, so the Opening/lockpick path fires it.
- Rust: `crates/world-core/src/world.rs:77717-77788` (`open_lock`) — the CHEST branch calls only
  `use_chest` (data6 event, the dfba0d3a P4 fix) + `open_chest_loot`; `start_dbscript(GoTemplateUse, …)`
  runs only in `gameobject_use` (72493), which a real client never sends for chests (the client
  casts Opening, landing at `OPEN_LOCK` → `open_lock`, world.rs:38353).
- Difference: chest 17155 "Defias Gunpowder" (map 36) has `dbscripts_on_go_template_use` id 17155
  (delay 1000, cmd 10: summon Defias Overseer 634 at −130.78/−605.47) — never fires when the chest
  is opened by a player. Could not refute: there is no other call site queuing GoTemplateUse from
  the spell path. Affected chests (DB): 17155, 113757, 175329–175331, 175888–175893, 176145,
  176751, 178553.
- Reachability: the gunpowder chest is a normal lootable chest in every Deadmines run.
- Suggested fix: fold the GoTemplateUse start into the shared `use_chest` helper (gated on
  script-consumed, mirroring `GameObject::Use`), so both paths fire it exactly once.
- Resolution: **FIXED** 2026-07-02 — `open_lock`'s CHEST route now tails into the full
  `gameobject_use` pipeline (`world.rs:77957-77964`, routed by the pure `open_lock_route`,
  `world.rs:84627`), so `start_dbscript(GoTemplateUse, entry, user, GO)` fires for spell-opened
  chests exactly as for clicked ones — gated on the native GO-use script's consumed flag and with
  the d5f51f66 endpoints (source=user, target=GO) intact, because it is literally the same call
  site (`gameobject_use`, `world.rs:72558-72566`). The Defias Gunpowder ambush (cmd 10, +1s)
  now fires on the Opening cast. Routing pinned by `open_lock_routes_a_chest_through_the_full_use_pipeline`
  (`world.rs:87074+`).

## LE-2: negative-`spawntimesecs` GOs spawn visible at load [severity: broken-visible; general-engine; new pattern]
- Instances: Deadmines + Gnomeregan (exemplars); 1541 spawns worldwide.
- C++: `GameObject.cpp:979-984` (`LoadFromDB`) — `spawntimesecsmin < 0` → `m_spawnedByDefault = false`:
  the GO sits in the map store but is not spawned/visible until `DoRespawnGameObject`/a script
  raises it, then stays up `-spawntimesecs`.
- Rust: `crates/world-core/src/entities.rs:4552` computes `script_spawn_secs`, but
  `world.rs:31874/31913` starts such a GO dormant **only if some dbscript cmd-9 targets its guid**
  (`respawn_gameobject_targets`); otherwise `place_gameobject` puts it in the world at load.
  DB: only 230 of 1771 negative-spawntime spawns are cmd-9 targets — 1541 spawn wrongly.
- Difference, in-slice: Mysterious Deadmines Chest 180024 (spawntime −300) is up in every run —
  quest 7938 "Fortune Awaits" gating (`instance_deadmines::OnPlayerEnter`) is inert, and once
  looted it goes to `dormant_objects` (74470-74473) where `MapEffect::RespawnGameObject` (73162)
  cannot raise it (that effect only fast-forwards `respawning_objects`). Gnomeregan: 3× Red Rocket
  103820 and 4× Explosive Charge 144065 (all spawntime −86400) stand permanently visible.
- Reachability: every Deadmines/Gnomeregan run; 1541 spawns worldwide.
- Suggested fix: start all `script_spawn_secs` GOs dormant at load, and teach
  `MapEffect::RespawnGameObject` (and the cmd-9 path) to raise dormant objects by entry/guid with
  the `-spawntimesecs` uptime; must land together with LE-4 or the Red Rockets become permanently
  invisible instead.
- Resolution: FIXED 2026-07-02 (engine G-6, on main uncommitted). Non-event-owned negative-
  spawntime GOs park dormant at load (`go_spawn_starts_dormant`, world.rs:31927-31942 + :84819;
  event-owned spawns exempt — they ride their game event, see G-6). `raise_gameobject_spawn`
  (world.rs:33309, route table `go_raise_action` :84856) now raises dormant/parked-after-loot
  script-spawns for their `-spawntimesecs` window and pulls pending respawns forward, from both
  `MapEffect::RespawnGameObject{entry}` (world.rs:73392) and dbscript cmd-9 (world.rs:45797).
  Deadmines: the Mysterious Chest is dormant, `instance_deadmines::on_player_enter`'s existing
  push now raises it — quest 7938 gating works end-to-end, and the looted chest re-raises next
  run. Gnomeregan: rockets + charges dormant; LE-4's landed Grubbis push raises the rockets.
  The 4 Explosive Charges (Emi cosmetics) stay down until the content half lands (documented
  omission in gnomeregan.rs). Tests: 8 pure-helper tests world.rs:90501+.

## LE-3: delayed dbscript steps dropped when their GO source despawns [severity: broken-subtle; general-engine; pattern P1]
- Instance: Deadmines (exemplar).
- C++: `Map::GetGameObject` still resolves a consumed/despawned DB gameobject (it stays in the map
  object store pending respawn — `GameObject.cpp` despawn only clears `isSpawned()`), so
  `dbscripts_on_event` id 619's 3000 ms step finds its chest source and summons.
- Rust: `world.rs:45700-45703` — cmd 10 needs `self.map.get(source)` for the map/position seed, but
  `despawn_gameobject` (74454) removes the entity from the map. The consumable (data3=1) gunpowder
  chest despawns at loot release; a player who loots the powder and closes within 3 s (the normal
  case) silently kills the event-619 Overseer summon (explicit coords −18.44/−617.46, 300 s despawn).
- Reachability: every Deadmines gunpowder loot; any consumable chest/goober with delayed source-anchored steps.
- Suggested fix: resolve GO script sources from `dormant_objects`/`respawning_objects` too (or
  snapshot the source position at queue time for coordinate-bearing commands).
- Status 2026-08-02: **CONFIRMED**, and the exact line is `world.rs:32437-32440` — cmd 10's
  `let Some(at) = self.sim.map.get(source).map(Entity::position) else { return; };`. `dbscripts.rs` is a
  pure store; the executor is entirely in `world.rs`.
- Reachability measured rather than assumed: **3** sites where a CONSUMABLE chest (`type = 3`,
  `data3 = 1`) owns an event with a DELAYED step — 17155 Defias Gunpowder -> event 619 @3000 ms
  summoning 634 (the Deadmines exemplar, 1 spawn, map 36), 176248 Premium Siabi Tobacco -> 5225 @5000
  summoning 11058, and 179499 Ogre Tannin Basket -> 8175 @5000 summoning 14351. 19 consumable chests
  carry an event at all.
- Suggested fix stands: snapshot the source position at QUEUE time for the coordinate-bearing commands.
  Safer than resolving despawned GOs, which would change buddy semantics too.
- Resolution: FIXED — `PendingScriptStep.source_position` is snapshotted in `start_dbscript` and used
  as the cmd-10 fallback **only when the endpoint was not buddy-rebound**, preserving buddy semantics
  rather than resolving a despawned GO.
  RED: summon counter `4026531840` vs `4026531841` — the step returned silently.
  The harness gained `spawn_gameobject` and a `ScriptStore::from_steps` seam. The test is the measured
  exemplar: 17155 Defias Gunpowder -> event 619 @3000 ms -> summon 634.

## LE-4: Grubbis DONE does not respawn the Red Rockets [severity: broken-subtle; content-specific; Gnomeregan; category 4]
- C++: `instance_gnomeregan.cpp:128-132` — `SetData(TYPE_GRUBBIS, DONE)` →
  `DoRespawnGameObject(redRocket, HOUR)` for every Red Rocket 103820.
- Rust: `crates/content/src/eastern_kingdoms/gnomeregan.rs:75` — `TYPE_GRUBBIS => self.grubbis = value`
  stores only. Currently masked by LE-2 (rockets always up, loot 4669 → item 5740 Red Fireworks
  Rocket freely available); once LE-2 lands they would never appear.
- Suggested fix: on `TYPE_GRUBBIS == DONE` push `MapEffect::RespawnGameObject { entry: 103820 }`
  (raising all three dormant spawns for an hour), landing with LE-2.
- Resolution: FIXED (content half) — `InstanceGnomeregan::set_data` now pushes
  `MapEffect::RespawnGameObject { entry: GO_RED_ROCKET }` on `TYPE_GRUBBIS == DONE`
  (crates/content/src/eastern_kingdoms/gnomeregan.rs:84-97, const at :65), mirroring the MC Cache
  fix (6e0a13e6). Regression tests `grubbis_done_respawns_the_red_rockets` /
  `grubbis_in_progress_or_fail_leaves_the_rockets_down` (gnomeregan.rs tests module). COUPLING: the
  dormant-at-load half is engine G-6 (LE-2) — LANDED 2026-07-02 (see LE-2 Resolution), both halves
  now complete together: the rockets are dormant from load and Grubbis DONE raises all three. The
  HOUR uptime rides the spawns' `-spawntimesecs` (the effect carries no duration), i.e. 24h here —
  a documented divergence from upstream's HOUR.

## LE-5: Final Chamber door not locked during the Thermaplugg fight [severity: broken-subtle; content + engine-lite; Gnomeregan; category 1]
- C++: `instance_gnomeregan.cpp:166-194` — IN_PROGRESS sets `GO_FLAG_LOCKED` (+ closes); DONE/FAIL
  clears the flag (+ reopens). Door 142207's lock 86 is "quick open" (Lock.dbc: no skill/item), so
  without the flag any player can click it open.
- Rust: `gnomeregan.rs:80-88` closes/opens via `MapEffect::SetDoorOpen`; `set_door_open` writes no
  GAMEOBJECT_FLAGS, and `gameobject_use`'s DOOR arm (world.rs:72520) has no lock/flag check — a
  player outside can re-open the chamber mid-fight.
- Suggested fix: add a `SetGameObjectLocked`-style MapEffect (flag bit 0x2, client-honored) and
  drive it from the Thermaplugg transitions; optionally have the DOOR use-arm respect GO_FLAG_LOCKED.
- Resolution: FIXED 2026-07-02 — `InstanceGnomeregan::set_data`'s TYPE_THERMAPLUGG arm now
  drives `MapEffect::SetGameObjectFlag` (engine 4c9a6f29): IN_PROGRESS pushes
  `{142207, GO_FLAG_LOCKED, on: true}` then shuts the door; DONE **and FAIL** push the
  flag off then reopen (gnomeregan.rs:101-133, const :63-65), matching upstream's
  SetFlag+ResetDoorOrButton / RemoveFlag+UseDoorOrButton pairs (the loot-state guards
  collapse into the state-targeted `SetDoorOpen`, already idempotent). The client honors
  GO_FLAG_LOCKED on the wire, so the quick-open lock 86 no longer lets an outside player
  reopen the chamber mid-fight; the optional server-side DOOR use-arm flag check remains
  un-built (engine-general, not needed for the 1.12 client path). Tests:
  `engaging_thermaplugg_locks_the_final_chamber_and_his_death_unlocks_it`,
  `a_thermaplugg_wipe_also_unlocks_the_final_chamber`.

## LE-6: Emi cave-in waves and Grubbis don't advance out of the tunnels [severity: broken-subtle; content-specific; Gnomeregan; category 4]
- C++: `gnomeregan.cpp:177-198` — `JustSummoned` MovePoints every Caverndeep Ambusher/Burrower to a
  point at the cave-in door; Grubbis/Chomper walk their DB waypoints (`creature_movement_template`
  7361/6215, movementtype 2).
- Rust: `gnomeregan.rs` `summon_pack` uses plain `ctx.summon_at` — the module doc calls the
  move-out "cosmetic" and omits it, and `finish_temp_summon` (world.rs:50754-50764) starts template
  paths only for `SummonCreatureOnPath`. Wave mobs and Grubbis idle at their tunnel spawn points;
  only those inside proximity-aggro range engage, so the event's assault pressure is largely lost.
- Suggested fix: issue `move_summon_to` toward the corresponding cave-in door for wave summons
  (pack ≤3 → south, ≥4 → north) and summon Grubbis/Chomper on their template path.
- Resolution: FIXED — `BlastmasterEmiAi::on_summoned`
  (crates/content/src/eastern_kingdoms/gnomeregan.rs:1090-1112) walks each Caverndeep
  Ambusher/Burrower to a point 2 yd off the matching cave-in door at a random angle
  (`nearest_gameobject` + `move_summon_to(…, 1)`, door picked by `phase > 20` exactly as upstream's
  `m_uiPhase > 20`; the post-increment phases 11/12/14 vs 26/27/29 classify identically). Grubbis
  and Chomper are now summoned via `summon_on_path(entry, …, 0, 0)` (gnomeregan.rs:795-806) onto
  their `creature_movement_template` path 0 (verified in DB: 7361 = 3 points, 6215 = 4 points,
  both `MovementType` 2), matching "Movement of Grubbis and Add to be handled by DB waypoints".
  `frand` helper at :43. Module docs updated (the "cosmetic move-to-the-tunnel omitted" claim
  dropped). AI-hook behavior — no in-process harness for `ScriptCtx` exists; covered by the
  compile-checked path plus the DB verification above.

## LE-7: Fenrus-event cinematic Archmage is attackable [severity: broken-subtle; content-specific; SFK; category 4]
- C++: `shadowfang_keep.cpp:399-407` — the `boss_arugalAI` copy constructed below
  `HEIGHT_FENRUS_ROOM` (z<140; the 30 s cinematic summon at z=136.58) gets `SetImmuneToPlayer(true)`,
  `SetImmuneToNPC(true)`, `VISIBILITY_OFF`.
- Rust: `shadowfang_keep.rs:833-841` summons NPC 4275 via `MapEffect::SummonCreatureAt` with no
  immunity (and visible from spawn rather than from the yell ~100 ms later — that part trivial).
  The copy binds the full `ArugalAi`, so the party that just killed Fenrus can engage and kill a
  hostile second Arugal mid-cinematic.
- Suggested fix: reuse `SummonReactiveActor`/add an immune-to-player effect for the cinematic copy
  (hidden until the `YELL_FENRUS` step, immune throughout).
- Resolution: FIXED — `InstanceShadowfangKeep::on_creature_create`'s cinematic-Archmage arm
  (crates/content/src/eastern_kingdoms/shadowfang_keep.rs:878-908) now pushes
  `SetCreatureVisible { visible: false }` (hidden until the existing `YELL_FENRUS` reveal) and
  `SetCreatureUnitFlag { flag: IMMUNE_TO_PLAYER | IMMUNE_TO_NPC, on: true }` (const
  `UNIT_FLAGS_CINEMATIC_IMMUNE` at :484-488) — both engine-honored (world.rs attack gates at
  42261/61894), matching `boss_arugalAI`'s below-`HEIGHT_FENRUS_ROOM` ctor
  (`SetImmuneToPlayer(true)` + `SetImmuneToNPC(true)` + `VISIBILITY_OFF`); immunity is never
  cleared, faithful to upstream (the copy despawns at 30 s). Test
  `fenrus_death_runs_arugals_shadow_fire_cinematic` extended to pin the hidden+immune create beats.

## LE-8: Pick Lock / blasting on doors bypasses the lock skill check [severity: broken-subtle; general-engine; category 3]
- C++: `Spell::CheckCast` → `CanOpenLock` validates the lock way's required skill
  (`reqSkillValue > irand(skill-25, skill+37)` → TRY_AGAIN, or outright skill gate) before
  `EffectOpenLock` uses the GO.
- Rust: `world.rs:77725-77735` — `open_lock`'s DOOR/BUTTON/QUESTGIVER/SPELL_FOCUS/GOOBER arm
  delegates to `gameobject_use` *before* the skill-way check that chests get; and `LockWay::Key`
  (item requirement) is consumed nowhere in world-core (only `Skill` ways at 77747/29101/28547).
- Difference: an honest rogue can target Gnomeregan's Workshop Door 90858 (lock 92: key 6893 OR
  Lockpicking **150** OR Blasting 150) and open it with Pick Lock at skill 1. (Deadmines' Iron Clad
  Door lock 202 needs Lockpicking 1, so parity holds there incidentally.) Direct `CMSG_GAMEOBJ_USE`
  without the key is client-enforced in *both* implementations — that part is faithful.
- Suggested fix: run the lock-way skill validation before the DOOR/GOOBER delegation in `open_lock`
  (same roll as the chest branch).
- Resolution: `open_lock`'s DOOR/BUTTON/QUESTGIVER/SPELL_FOCUS/GOOBER route delegated straight to `gameobject_use`, skipping the skill gate the chest route runs. The `OpenLockRoute::Use` arm of `open_lock` in `crates/world-core/src/world.rs` now runs `if !self.lock_skill_check(caster, target, lock_id, lock_type) { return; }` before `self.gameobject_use(caster, target)`, so every `Spell::SendLoot` route validates the lock way first, per `Spell::CheckCast` -> `CanOpenLock` running ahead of `EffectOpenLock` for all lock types; `lock_skill_check` implements the effective-skill floor (base + `MOD_SKILL` bonus), the `reqSkillValue > irand(skillValue-25, skillValue+37)` orange-band roll with the at-max exemption, and the `GameObject::IsInSkillupList` one-shot skill-up. CORRECTION to the finding's repro, measured against the live DB and Lock.dbc 2026-08-03: `gameobject_template` 90858 'Workshop Door' has `data0 = 0` (no lock at all) and NO gameobject template in the live DB carries lock 92, so that example was never reachable. The reachable carrier is entry 1721 'Locked ball and chain' (type 10 GOOBER, `data0 = 36`, one spawn), whose `Lock.dbc` row 36 offers item 3467 OR Lockpicking (type 2, index 1) at skill 100 — exactly the skill way this gate now enforces.

## LE-9: Goblin Woodcarver "Unarmed" equipment swap unported [severity: cosmetic; content-specific; Deadmines]
- C++: `deadmines.cpp:43-57` — `UnarmedWoodcutter` AuraScript (spell 6467, bound in
  scriptdev2/spell.sql): on apply `LoadEquipment(0)` (bare hands), on expire `LoadEquipment(641)`.
- Rust: no reference to 6467 anywhere (`rg 6467` — nothing in content/world-core).
- Reachability: 13 Goblin Woodcarver (641) spawns on map 36 cast Axe Toss 6466 via EventAI
  (creature_ai_scripts id 641), which applies 6467. Visual only — the mob keeps showing its axe.
- Suggested fix: a small aura hook (entry-bound on aura 6467 apply/remove) driving
  set/clear_virtual_item, like Mr. Smite's swaps.
- Resolution: FIXED — new `AuraScript` `UnarmedWoodcutter`
  (crates/content/src/eastern_kingdoms/deadmines.rs:655-698), bound to spell 6467 in lib.rs:913-915
  (the Rust counterpart of scriptdev2 spell.sql's `spell_unarmed_woodcutter`): `on_apply` clears
  all three virtual slots (`LoadEquipment(0, true)`), `on_remove` restores
  `creature_equip_template` 641 — main hand item 1905 (display 7428, [2,0,1,13]) + ranged item 5856
  (display 16751, [2,16,1,25]), off hand cleared (the template's slot 2 is empty), resolved from
  the DB like Mr. Smite's swaps (`LoadEquipment(641, true)`). Cosmetic-only, hook untestable
  in-process (needs a live `ScriptCtx`, same as the other AuraScripts in-tree).

# Flagged (needs judgment)

- **boss_arugal combat-shape fidelity (SFK)**: upstream is a `CombatAI` full caster — ranged mode
  50 yd, Thundershock only when a target is *in melee range*, curse target =
  `SelectAttackingTarget(RANDOM, 1)` (skips top-aggro), teleport casts cost mana (forced-triggered
  only when OOM on the upper ledge), upper ledge = no-melee mode. Rust `ArugalAi` melee-chases by
  default, Thundershocks on timer regardless, `random_player_attacker` can hit the tank, teleports
  are always triggered. Faithful port needs ranged/caster-mode infra on `ScriptCtx` — judgment call
  on cost vs one boss's feel (the same infra gap will recur for every caster boss).
- **Thermaplugg evade leaves Walking Bombs alive**: upstream `JustReachedHome` force-despawns
  outstanding bombs; Rust `on_evade` only fails the encounter. Bombs are short-lived self-destructors
  — cost of tracking summon guids vs a brief post-wipe nuisance.
- **Voidwalker evade-home**: upstream `SetRespawnCoord` to the room middle to avoid unreachable
  evade; Rust summons have no home override. Needs a summon-home verb; low impact.
- **5-man instance encounter persistence**: upstream Save/Load persists DM/SFK/Gnomeregan encounter
  slots across server restart; the port persists only raids (`persisted_state` implemented by the 7
  raid modules only) per the fresh-per-entry dungeon model (instancing ADR/prior sweep). Documented
  architecture translation — listed here only because all three of my instances carry upstream
  Save/Load; do not re-litigate without the instancing owner.
- **Localization of scripted gossip options**: Emi/prisoner gossip options are hardcoded English
  strings vs upstream `gossip_texts` ids (`GOSSIP_ITEM_START` −3090000, `GOSSIP_ITEM_DOOR` −3033000).
  Idiom-level; matters only if locale support is a goal.

# Verified-faithful (checked, holds)

- **Deadmines doors/cannon chain**: wing doors open on Rhahkzor/Sneed/Gilnid death
  (`on_creature_death` → `set_data` → `UseDoorOrButton`); cannon (`GoDefiasCannon`, entry-bound
  16398) → `TYPE_IRON_CLAD_DOOR` → 500 ms `BlowDoorOpen` (ACTIVE_ALTERNATIVE = upstream's
  `DoUseDoorOrButton(…, true)`), alarm 1, +15 s alarm 2; reload arm re-blows the door. Matches
  instance_deadmines.cpp exactly; in-module tests pin it.
- **Deadmines patrols**: `GUID_PREFIX+200..=206` all exist in DB (guids 3600200-06);
  `inactive_spawn_ids` honored at creature load (world.rs:31789) and `ActivateCreatureSpawn` raises
  dormant spawns; re-check on player enter ported.
- **Guard-rush**: upstream guids 3600148-150 are `id=0` placeholders in this DB (verified — its
  null-check makes the cmangos path a no-op too); vmangos pirate-rush substitution is behavior-
  preserving and anchored on the stored Smite guid.
- **Mr. Smite**: chest position const (2.69/−781.63/9.77) matches DB spawn 3600020 of GO 144111;
  phase thresholds (66/33), stomp-gated transitions, kneel/equip beats (3 s/1 s), Thrash in phase 2,
  Hammer cast + Slam (9 s first, 11 s repeat) all match boss_mr_smite.cpp. (Sheath-state toggles
  omitted — cosmetic.)
- **Mysterious-chest quest gate logic**: `quest_status == COMPLETE` correctly encodes upstream's
  complete-but-unrewarded (a rewarded quest leaves the log); the gap is only the spawn model (LE-2).
- **Deadmines/SFK door levers**: `dbscripts_on_go_use` rows 3600009-12 / 3300017-19 / 3300049-50
  are all cmd 11 (implemented); Rust cmd-11 arm resolves db-guid via `gameobject_guids`, honors the
  15 s floor and alternate-state flag (world.rs:45729-45745).
- **Gunpowder data6 event**: chest 17155 data6=619 fires via the shared `use_chest` on both paths
  (the dfba0d3a P4 fix verified at world.rs:77796-77822).
- **SFK encounter setters**: Rethilgore 3914 / Nandos 3927 / Fenrus 4274 drive
  `TYPE_RETHILGORE/NANDOS/FENRUS` via EventAI action 34 rows (aggro→1, death→3, evade→2 verified in
  creature_ai_scripts), and the Rust EventAI `SET_INST_DATA` arm (world.rs:58193) routes to
  `map_script_set_data`; encounter constants match (0/1/2/3).
- **SFK instance surface**: courtyard door on TYPE_FREE_NPC, Arugal door on TYPE_NANDOS, Sorcerer
  door on the 4th voidwalker (`count > 3` matches upstream `> 3`), Fenrus → Archmage summon at
  (−136.89, 2169.17, 136.58) + 30 s despawn, both cinematic chains step-for-step against
  `aArugalDialogue` (timers verified), Vincent dead-pose reload arm, Nandos pack (z-gate at 151.91,
  four entries) with the in-combat caveat documented. All spawns present in DB (3300136-44 incl.
  intro Arugal 10000).
- **SFK prisoners**: gossip gate on TYPE_FREE_NPC, WP11/12 beats, 5 s/6 s unlock waits, Ashcrombe
  teleport+vanish vs Adamant resume-to-WP31; script_waypoint rows exist (3849:31, 3850:12).
- **Vincent death-prevention**: 1-HP clamp → friendly + evade + dying words via
  `set_death_prevention`/`just_prevented_death`; stand-up-once guard matches.
- **Gnomeregan Thermaplugg**: entry 7800 confirmed; six face GOs/buttons bound per entry with the
  right index mapping (142211/210/209/208/213/212 ↔ buttons 142214-19); initial face 2 armed on
  aggro; bomb interpolation 0.35/0.65 and spawn Z −316.2625 match; Knock Away → AoE at <50%;
  Activate Bomb timers and 1-in-6 bark match; buttons quiet faces via notify (nearest 7800 in
  200 yd — room-sized, fine).
- **Walking Bomb**: DB-driven (creature_ai_scripts 7915: event 9 casts 11504 Walking Bomb Effect) —
  correctly not re-scripted in the module.
- **Kernobee (quest 2904)**: follow start on accept, 10 s/500 ms end-poll, 10 yd end range, party
  reward + 2 s despawn — matches npc_kernobeeAI.
- **Emi Shortfuse chain**: gossip gate NOT_STARTED||FAIL, phase machine 1-40 beat-for-beat
  (timers cross-checked), WP10/12/16 door opens + charges lines, south/north Explosion casts,
  wipe → FAIL + reseal + despawn summons, Grubbis death → DONE + finale; script_waypoint 7998 has
  19 points matching the WP ids used. (Movement of waves = LE-6; explosive-charge GO visuals =
  LE-2/cosmetic note below.)
- **Stockade (map 34)**: upstream has no instance script — correct that no Rust module exists. All
  7 bosses/mobs spawned (Targorr/Kam/Dextren/Hamhock/Thredd/Bruegal/Insurgents, 105 spawns), no
  GOs, no dbscripts, no traps; quest chain is kill-credit/loot-drop generic (heads are plain quest
  loot, not startquest).
- **Graveyards (P6)**: game_graveyard_zone rows exist for ghost zones 1581 (DM → gy 4/389), 209
  (SFK → 97 Alliance-ish/149), 717 (Stockade → 106), 721 (Gnomeregan → 101); no world_safe_locs
  inside the instance maps (correct — corpse ports to the entrance continent), matching the
  8650ea34/ad7ded5d fixes' data expectations.
- **Areatriggers**: entries 78 (DM lvl 10), 145 (SFK lvl 10), 101 (Stockade lvl 15), 324 + 523
  (Gnomeregan front + train depot, lvl 15) all present; level gate only — engine-generic.
- **dbscripts command coverage for these maps**: every row observed uses cmd 10, 11, or 15 — all in
  the implemented set; no unimplemented-command rows found for these instances (incl. zero
  dbscripts_on_quest_* rows for their quests).
- **Traps (category 7)**: no trap-type GOs and no linkedTrap data words on any spawn in the four
  maps — nothing to port.
- **P2 (create-then-patch)**: no new create-block-then-values-update sites introduced by these
  modules (door/face toggles are state updates on existing objects, which the client honors).

# Acknowledged divergences

- Fresh-per-entry 5-man instances (no Save/Load of encounter slots) — instancing framework
  decision, see flagged note; not re-audited per handoff.
- SFK Rethilgore cheer fires per-prisoner instead of upstream's both-alive gate — documented in the
  module, cosmetic.
- Explosive Charge GOs during the Emi event: module doc calls it "data-blocked"; actually the four
  spawns exist (900090-93) — the block is the hook surface (no per-guid GO respawn effect), and the
  charges are purely visual (collapse = door + Explosion casts, both ported). Cosmetic omission;
  becomes trivially portable once LE-2's dormant-raise machinery exists. The doc's "data-blocked"
  label should be corrected.
- Cinematic Archmage visible ~100 ms before his yell (upstream hides from ctor) — subsumed by LE-7.
- Emi wave mobs' `EMOTE_STATE_USESTANDING`/facing turns, Mr. Smite sheath states, Nandos
  `SetWalk(false)` run — cosmetic omissions, documented in-module.

# Deferred (tracked)

- **P5 item-startquest (engine gap, being designed separately — listed only)**:
  - Deadmines: item 2874 "An Unsent Letter" (VanCleef) → quest 373 "The Unsent Letter" — this is
    also the quest that sends players to The Stockade (Bazil Thredd chain), so the Stockade's
    headline quest chain is currently unstartable via loot.
  - Gnomeregan: item 9326 "Grime-Encrusted Ring" → quest 2945 (feeds the Sparklematic 5200 GO
    questgiver, which itself is engine-generic and fine).

# Ledger & tag discrepancies

- `gnomeregan.rs` doc comment claims the explosive-charge GOs are "data-blocked — they need
  gameobject spawn positions the OnObjectCreate hook does not surface": the spawns exist in the DB;
  it is an engine-hook gap, not a data block (see Acknowledged). *(Corrected with the LE-4/LE-6
  fixes: the docs now say the charges await the per-guid dormant-GO raise machinery, engine G-6.)*
- `deadmines.rs` module doc says the engine "keeps those spawns dormant at load" for reinforcements
  — true for creatures; the same doc's Mysterious-Chest note implies scripted respawn works, but
  the GO-side dormancy premise is false today (LE-2).

# Out of scope

- `spell_forsaken_skill` (7054, Sons of Arugal, Silverpine — world content compiled into the SFK
  C++ file, not map 33; unported, noted for the world-content sweep).
- Eluna/plugin GO-use hooks (Do-NOT-port replacement already in place via the plugins feature).

# Coverage

- C++ files audited: deadmines/{instance,deadmines,boss_mr_smite}, shadowfang_keep/{instance,shadowfang_keep},
  gnomeregan/{instance,gnomeregan,boss_thermaplugg}; Stockade has no upstream script (verified).
- Rust counterparts: deadmines.rs (652), shadowfang_keep.rs (1330), gnomeregan.rs (1087) + engine
  paths in world.rs (gameobject_use / open_lock / use_chest / dbscripts / MapEffect application /
  GO load) and dbscripts.rs, entities.rs.
- Data checked: gameobject+templates+addons, creature spawns/guids, creature_ai_scripts,
  dbscripts_on_{go_use,go_template_use,event,creature_death,quest_*}, script_waypoint,
  creature_movement_template, areatrigger_teleport, game_graveyard_zone/world_safe_locs,
  item_template.startquest joins, Lock.dbc (locks 43/57/83/85/86/92/93/202/279/479).
- Tests run: none (read-only audit; module unit tests exist in-tree for deadmines/SFK instance
  state machines and were read, not executed).
