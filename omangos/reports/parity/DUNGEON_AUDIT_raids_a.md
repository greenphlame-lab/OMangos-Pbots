---
area: Molten Core (409) + Onyxia's Lair (249) + Blackwing Lair (469)
slice: raid mechanics per HANDOFF_dungeon_mechanics_audit.md (7 categories, 6 root-cause patterns)
cpp_root: ../mangos-classic
baseline: UPSTREAM_SYNC.md ledger (MC/Onyxia/BWL content = ported)
status: PARTIAL (every originally-filed finding is closed — RA-1..RA-3, RA-5..RA-7, RA-9..RA-14 fixed, RA-4/RA-15/RA-16 refuted as stale, RA-8 flagged only; PARTIAL only because RA-17/RA-18 were newly filed 2026-08-01 and both need a shared world-core file)
checked: 2026-08-01
---

# Dungeon mechanics audit — Raids cluster A: Molten Core (409), Onyxia's Lair (249), Blackwing Lair (469)

Auditor: parity-verifier (read-only). Date: 2026-07-02. Re-verified end to end 2026-08-01 (the
findings had been filed under a non-`# Findings` heading and were invisible to the ledger until then;
every open one turned out already closed or refuted — see each finding's `- Resolution:` bullet).
Oracle: `../mangos-classic/src/game/AI/ScriptDevAI/scripts/`
(the forgejo path this report was written against is dead)
Rust: `crates/content/src/{eastern_kingdoms/molten_core.rs, eastern_kingdoms/blackwing_lair.rs, kalimdor/onyxias_lair.rs, kalimdor/boss_onyxia.rs}`, engine `crates/world-core/src/world.rs`.
DB: vanilla schema, live. Findings keyed to the 7 mechanic categories and the 6 root-cause patterns of
`HANDOFF_dungeon_mechanics_audit.md`.

Severity legend: broken-visible / broken-subtle / cosmetic.
Triage legend: general-engine / content-specific / data-block / live-verify.

---

## Blackwing Lair (map 469)

# Findings

### RA-1: Grethok the Controller script is never bound — the Razorgore egg event never starts [broken-visible]
- Raid: BWL. Category: 4 (boss encounter). Pattern: new (script binding vs C++ instance hook).
- Oracle: `blackwing_lair/blackwing_lair.cpp:370-377` — `OnCreatureEnterCombat(NPC_GRETHOK_CONTROLLER)` →
  `SetData(TYPE_RAZORGORE, IN_PROGRESS)` + `m_uiDefenseTimer = 40000`. This is an *instance* hook; Grethok
  (12557) has **no ScriptName** upstream or in our DB (verified: `creature_template.scriptname = ''`).
- Rust: the hook was re-homed into `GrethokControllerAi::aggro` (`blackwing_lair.rs:1254-1262`) which is
  registered only by name `"npc_grethok_the_controller"` (`lib.rs:449`). `dispatch_script` binds by
  `entity.script_name` (empty) then `create_for_entry(12557)` (no entry binding exists) → the script is
  **never instantiated**. `InstanceBlackwingLair` does not implement `MapScript::on_creature_enter_combat`
  (the trait has it, `scripts.rs:1209`).
- Difference: pulling Grethok never sets `TYPE_RAZORGORE = IN_PROGRESS` → no main-gate close, no defender
  waves (`update` gates on `IN_PROGRESS`, blackwing_lair.rs:1734), no encounter start. The whole
  orb/egg/wave event is inert; only Razorgore's own combat AI runs.
- Reachability: Grethok spawned once on 469 (guid present); first pull of the raid hits this.
- Fix: either `registry.bind_entry(12_557, ...)` in the lib.rs macro block, or (closer to upstream) move
  the hook onto `InstanceBlackwingLair::on_creature_enter_combat`. Triage: **content-specific** (one-line).
- Resolution: **ALREADY FIXED** — verified 2026-08-01, closed by 2dfdc562 ("fix(content): start and
  reset the Razorgore egg event faithfully", 2026-07-02), i.e. after this audit was written but
  before the finding became ledger-visible. The hook took the upstream route, not the entry binding:
  `InstanceBlackwingLair::on_creature_enter_combat` (blackwing_lair.rs:2005-2012) sets
  `TYPE_RAZORGORE = IN_PROGRESS`, whose `set_data` arm arms the 40 s first wave
  (blackwing_lair.rs:1854-1857) — upstream's `m_uiDefenseTimer = 40000`. The engine dispatches it
  from the Aggro trigger (`map_script_on_creature_enter_combat`, world.rs:42093 →
  world.rs:55483). `GrethokControllerAi` was deleted; lib.rs:449-451 now carries a comment saying
  why 12557 has no script binding. Ids re-checked by number: 12557 = "Grethok the Controller"
  (`vanilla.creature_template.scriptname` empty, matching `blackwing_lair.h:39`), one spawn on map
  469; 12435 Razorgore, 177807 egg, 177808 orb all match the header.
  Test: `pulling_grethok_starts_the_egg_event` (blackwing_lair.rs:2532).
  RED (mutation — the enter-combat arm re-broken to `entry == u32::MAX`, i.e. the unbound state
  the finding describes):
  ```
  FAIL [ 0.002s] content eastern_kingdoms::blackwing_lair::tests::pulling_grethok_starts_the_egg_event
  panicked at crates/content/src/eastern_kingdoms/blackwing_lair.rs:2539:9:
  assertion `left == right` failed
    left: 0
   right: 1
  ```
  GREEN (mutation reverted): `530 tests run: 530 passed, 0 skipped`.

### RA-2: Razorgore egg accounting breaks permanently after the first wipe [broken-visible]
- Raid: BWL. Category: 4. Pattern: new (create-hook double counting + missing FAIL cleanup).
- Oracle: `blackwing_lair.cpp:178-208` (FAIL arm: despawn all defenders, clear `m_lUsedEggsGuids`, zero
  both counts, despawn+respawn Razorgore, orb re-flagged NO_INTERACT); `SetData64` (327-368) counts
  **distinct egg GUIDs** (`m_lUsedEggsGuids.size() == m_lDragonEggsGuids.size()`), and on success evades +
  despawns all defenders.
- Rust: `blackwing_lair.rs:1674-1679` — `on_object_create(GO_BLACK_DRAGON_EGG)` does `eggs_total += 1`;
  the engine fires `map_script_on_object_create` on **every** (re)spawn (`world.rs:39195`,
  `place_gameobject`), so the 30 eggs respawned by the wipe-reset (`MapEffect::RespawnGameObject`,
  blackwing_lair.rs:1751) re-increment `eggs_total` → 60, 90, … Meanwhile `eggs_destroyed` is a running
  counter that is **never reset on FAIL** (`set_data` FAIL arm, 1597-1603) and live defenders are never
  despawned (counts are zeroed while the mobs still stand, corrupting the 12/40 caps).
- Difference: after one wipe the "all eggs destroyed" threshold (`eggs_destroyed >= eggs_total`,
  1507-1509) is unreachable (needs 53+ of 30 eggs) → Razorgore can never be freed → BWL is hard-blocked at
  the first boss for that instance's lifetime. On the success path the defender waves also keep fighting
  instead of fleeing/despawning.
- Reachability: 30 `177807` eggs spawned on 469; any wipe on Razorgore triggers it.
- Fix: track egg GUIDs (a `HashSet`) instead of a counter so respawn re-registration is idempotent; on
  FAIL clear the destroyed set and push `ForcedDespawnCreature` for tracked defenders (track their guids
  from summon effects); despawn defenders on success too. Triage: **content-specific**.
- Resolution: **ALREADY FIXED** — verified 2026-08-01, closed by the same 2dfdc562. The eggs are a
  `HashSet<ObjectGuid>` filled idempotently in `on_object_create` (blackwing_lair.rs:1626, 2018-2020),
  so the wipe-reset respawn cannot inflate the denominator; the completion gate is
  `eggs_destroyed >= dragon_eggs.len()` with a non-empty guard (blackwing_lair.rs:1752-1754). The
  `TYPE_RAZORGORE` FAIL arm (blackwing_lair.rs:1858-1880) now mirrors the C++ FAIL arm one for one:
  `defense_ms = None`, 30 s reset clock, orb re-flagged `GO_FLAG_NO_INTERACT`, `ForcedDespawnCreature`
  for every tracked defender (`m_lDefendersGuids` loop + `.clear()` — the Rust `drain(..)` does both),
  `eggs_destroyed = 0` (`m_lUsedEggsGuids.clear()`), both counts zeroed. The success path
  (`egg_destroyed`, blackwing_lair.rs:1752-1784) shuts the orb off and pushes
  `DespawnCreatureAfter { 10 s }` per defender — upstream's `ForcedDespawn(10000)`.
  Tests: `a_wipe_dismisses_the_defenders_and_resets_the_egg_tally` (2556),
  `freeing_razorgore_dismisses_the_defenders_and_shuts_off_the_orb` (2604),
  `destroying_every_egg_frees_razorgore` (2440).
  RED (mutation — the FAIL arm's defender despawn and `eggs_destroyed = 0` removed, i.e. the
  finding's state):
  ```
  FAIL [ 0.002s] content eastern_kingdoms::blackwing_lair::tests::a_wipe_dismisses_the_defenders_and_resets_the_egg_tally
  panicked at crates/content/src/eastern_kingdoms/blackwing_lair.rs:2577:13:
  defender 10 should be despawned on FAIL
  ```
  GREEN (mutation reverted): `530 tests run: 530 passed, 0 skipped`.
  Residual carved out as **RA-17** below: upstream's success path *evades* each defender before the
  10 s despawn; no `MapEffect` can make a creature evade, so ours keep swinging for those 10 s.

### RA-17: freed-Razorgore defenders keep fighting for 10 s instead of evading [cosmetic]
- Found 2026-08-01 while verifying RA-2. Raid: BWL. Category: 4. Pattern: missing engine verb.
- Oracle: `blackwing_lair.cpp:355-363` — when the last egg falls, every guid in `m_lDefendersGuids`
  gets `pDefender->AI()->EnterEvadeMode()` **and then** `pDefender->ForcedDespawn(10000)`: the wave
  breaks off, runs home and only then vanishes (the `EMOTE_TROOPS_FLEE` line one block up describes
  exactly this). The FAIL arm by contrast despawns with no evade (`ForcedDespawn()`), which we match.
- Rust: `InstanceBlackwingLair::egg_destroyed` (blackwing_lair.rs:1776-1781) pushes only
  `MapEffect::DespawnCreatureAfter { delay_ms: 10_000 }` per defender. There is no evade verb in the
  `MapEffect` enum (scripts.rs:728-1130 — `ForcedDespawnCreature`, `DespawnCreatureAfter`,
  `EngageCreature`, … but nothing that calls `MapState::evade`), so the content side cannot express
  the first half.
- Difference: for the ten seconds between Razorgore being freed and the wave despawning, the
  legionnaires/mages/dragonspawn keep swinging at the raid; upstream they disengage immediately and
  run for the door. Visible every successful Razorgore attempt, but bounded and non-blocking —
  nothing about the encounter's progression depends on it.
- Fix: add a `MapEffect::EvadeCreature(ObjectGuid)` variant (scripts.rs) with the world-core arm
  routing to the existing `evade` (world.rs:40445), then emit it ahead of the delayed despawn here.
  Triage: **general-engine** (shared files: `crates/world-core/src/scripts.rs`,
  `crates/world-core/src/world.rs`) + a two-line content follow-up.
- Status 2026-08-02: **CONFIRMED, and the "sibling was refuted" caution was discharged by checking the
  ENGINE rather than the script.** `blackwing_lair.cpp:355-363` is unambiguous:
  `pDefender->AI()->EnterEvadeMode();` and THEN `pDefender->ForcedDespawn(10000);` — two separate
  calls, where the FAIL arm (which this port matches) has only the second. Upstream's
  `Creature::ForcedDespawn(delay)` merely queues a `ForcedDespawnDelayEvent`; it does NOT evade. The
  port's `MapEffect::DespawnCreatureAfter` likewise only pushes `(now + delay, guid)` onto
  `respawn.pending_despawns`. So the 10 s of extra swings is real, and this is NOT a duplicate of the
  refuted Enrage finding.
- Blocked on `crates/world-core/src/scripts.rs`: `MapEffect` has `ForcedDespawnCreature`,
  `DespawnCreatureAfter`, `EngageCreature` and `RushCreaturesToPoint` but nothing routing to
  `MapState::evade`. Needs `MapEffect::EvadeCreature(ObjectGuid)` plus its `world.rs` arm — the callee
  already exists, as `GoSpawnCtx::evade_creature_home` (`world.rs:2585`) proves — then two lines at
  `blackwing_lair.rs:1776`. Deliberately NOT hacked via `MapEffect::NotifyCreature` into a purpose-built
  no-op `CreatureScript`: upstream gives those adds no AI, and that shape would be worse than waiting
  for the verb.
- Resolution: FIXED — new `MapEffect::EvadeCreature(ObjectGuid)` (`scripts.rs:755`) with its `world.rs`
  arm routing to `evade_creature_home`, emitted AHEAD of the delayed despawn, matching
  `blackwing_lair.cpp:355-363` where `EnterEvadeMode()` and `ForcedDespawn(10000)` are two separate
  calls and `ForcedDespawn` only queues an event.
  RED: `the freed defenders must break off combat, not just be queued for despawn`. The test also pins
  the ORDERING, so a future reshuffle that despawns first will fail.

### RA-3: Nefarian event — no stage cleanup: spawners keep spewing in phase 2, and a phase-2 wipe locks the event [broken-visible]
- Raid: BWL. Category: 4. Pattern: new.
- Oracle: `blackwing_lair.cpp:242-252` — `TYPE_NEFARIAN == SPECIAL` → `CleanupNefarianStage(false)`
  (despawn both drakonid spawners); `FAIL` → `CleanupNefarianStage(true)` (also despawn leftover
  drakonids + drakonid-bone GOs, zero `m_uiDeadDrakonidsCount`, **respawn Lord Victor Nefarius**,
  692-725).
- Rust: `blackwing_lair.rs:1627-1640` — the SPECIAL arm only schedules the descent; the FAIL arm only
  toggles the door. The spawners (summoned with a 1 h lifetime by `VictorNefariusAi::begin_combat`,
  1112-1125) keep producing drakonid all through the Nefarian phase-2 fight; `dead_drakonids` is never
  reset; and after a phase-2 wipe Nefarius stays despawned (`on_notify` EVENT_NEFARIUS_OUTRO despawned
  him, 1166-1173; `despawn_creature` removes him outright) → the gossip that restarts the event is gone
  until instance reset.
- Reachability: any Nefarian attempt; every phase-2 wipe.
- Fix: on SPECIAL despawn the two spawner summons (track their guids); on FAIL zero `dead_drakonids`,
  despawn tracked drakonids, and respawn Nefarius (10162 is a DB spawn — `RespawnCreature`).
  Triage: **content-specific**.
- Resolution: FIXED (blackwing_lair.rs). `cleanup_nefarian_stage` (1633) ports `CleanupNefarianStage`:
  spawner despawn always, on `full` also drakonid despawn + `dead_drakonids = 0` + Nefarius respawn
  gated on a new `nefarius_dismissed` flag (mirrors upstream's `IsDespawned()` guard — a phase-1 wipe
  leaves the live, evading Nefarius alone). Wired into the `TYPE_NEFARIAN` SPECIAL/FAIL arms (1803+);
  spawner/drakonid guids tracked in `on_creature_create` (1872-1873); the descent outro now also gates
  on `slot == SPECIAL && !nefarius_dismissed` per upstream's spawn-timer guard (2010-2020). Tests:
  `phase_two_dismisses_the_drakonid_spawners`, `a_phase_two_wipe_cleans_the_stage_and_respawns_nefarius`,
  `a_phase_one_wipe_leaves_the_live_nefarius_standing`.
  Residual: upstream's `full` cleanup also deactivates the leftover Drakonid Bones GOs (179804,
  `m_lDrakonidBonesGuids` → `SetLootState(GO_JUST_DEACTIVATED)`); there is no despawn-gameobject
  `MapEffect`, so that needs a shared-file addition (scripts.rs variant + world.rs arm) — noted in the
  cleanup's comment.
- Residual resolved: FIXED 2026-07-02 (the engine `MapEffect::DespawnGameObject` landed in
  4c9a6f29). `cleanup_nefarian_stage`'s `full` branch now pushes
  `DespawnGameObject { entry: GO_DRAKONID_BONES /*179804*/ }` (blackwing_lair.rs:1649-1653;
  constant 1436-1438) at the spot the comment marked — the entry-wide sweep matches upstream's
  tracked-guid loop, since every 179804 in the instance is event-spawned. Tests:
  `a_phase_two_wipe_cleans_the_stage_and_respawns_nefarius` pins the sweep on FAIL and
  `phase_two_dismisses_the_drakonid_spawners` pins that the phase-1→2 transition (non-`full`)
  does NOT sweep the bones (blackwing_lair.rs:2317-2377).

### RA-4: Orb of Command (BWL entrance) is inert — gameobject gossip menus are unimplemented [broken-visible]
- Raid: BWL (entrance, in Blackrock Mountain map 0). Category: 3 (attunement gate) + 2 (orb GO). Pattern: new (engine gap).
- Oracle: `GameObject::Use` GAMEOBJECT_TYPE_QUESTGIVER → `Player::PrepareGossipMenu(go, questgiver.gossipID)`
  → full gossip menu with options. Data: GO 179879 "Orb of Command", type 2, data3 = gossip 6001;
  `gossip_menu_option` row (menu 6001): "<Put your hand on the sphere.>", condition 249 (quest 7761
  Blackhand's Command rewarded), `action_script_id` 6001 → `dbscripts_on_gossip` id 6001, command 15
  (CAST_SPELL 23460, teleport to 469 — `spell_target_position` row present).
- Rust: `world.rs:72510-72512` — GO-use QUESTGIVER goes straight to `send_prepared_quest` (quest frame
  only); `build_gossip` (`world.rs:61246`) requires `Entity::Creature(giver)` and returns `None` for GOs;
  `npc_hello`'s GO arm (61201) is quest-frame-only. No path ever offers a GO's `gossip_menu_option` rows
  or dispatches a GO gossip select.
- Difference: attuned players touching the orb get nothing — the only intended way into BWL does not
  work. (The areatrigger 3726 gate itself is correctly enforced by `try_areatrigger_teleport`, but it
  sits *inside* BWL; the orb teleport is how you reach it.)
- Reachability: GO 179879 spawned once on map 0; quest 7761 exists; every BWL raid hits this.
- Fix: extend `prepare_gossip`/`build_gossip`/`gossip_select` to accept a GameObject giver (menu id from
  `data3` for type-2 GOs), reusing the existing condition/action_script plumbing. Triage: **general-engine**
  (any GO with a gossip menu benefits; the orb is the flagship case).
- Resolution: **REFUTED (premise stale — the engine gap is closed).** Verified 2026-08-01 against the
  current tree and the live DB, exactly the way the finding's own "Fix" line prescribes; no content
  change was needed or made. The GO-use QUESTGIVER arm reads `data3` and opens the menu when it is
  non-zero, falling through to the quest frame when it is not (world.rs:53729-53744, upstream
  `GameObject::Use` GAMEOBJECT_TYPE_QUESTGIVER → `PrepareGossipMenu(this, gossipID)`);
  `prepare_gossip` dispatches on giver kind (gossip_state.rs:546-568) into `build_go_gossip`
  (gossip_state.rs:710-806) — no npcflag gate, GOSSIP-only rows, condition-filtered with the GO as
  the condition source, quest-frame fallback; `gossip_select` fires the option's
  `action_script_id` with the GO-giver endpoint flip (player = source, GO = target,
  gossip_state.rs:866-885), which is what `SOURCE_TARGETS_SELF` needs. The doc comment there names
  the Orb of Command as a case it was written for. Live-DB chain re-checked by number:
  `gameobject_template` 179879 "Orb of Command" type 2 data3 = 6001 → `gossip_menu_option`
  (menu 6001, id 0, option_id 1 GOSSIP, "<Put your hand on the sphere.>", condition_id 249,
  action_script_id 6001) → `conditions` 249 = type 8 (quest 7761 rewarded) → `dbscripts_on_gossip`
  6001 = command 15 (CAST_SPELL) datalong 23460, data_flags 4 (`SCRIPT_FLAG_SOURCE_TARGETS_SELF`)
  → `spell_target_position` 23460 = map 469 (-7672.46, -1107.19, 396.65, 0.59). Every link exists.

### RA-5: Suppression Devices cannot be disarmed and pulse regardless of per-device state [broken-visible]
- Raid: BWL (Broodlord gauntlet). Category: 7 (traps). Pattern: P4-adjacent (GO use/lock interaction) + new.
- Oracle: `blackwing_lair.cpp:736-779` (`go_ai_suppression`) — each device (GO 179784, type 6 TRAP,
  lock 55 = LOCKTYPE_DISARM_TRAP, trap spell 22247) pulses only while its own loot state is `GO_READY`;
  when a rogue disarms it (`OnLootStateChange` → GO_ACTIVATED) it stays dark and rearms after a random
  30 s–2 min while Broodlord lives, never after his death; `OnObjectCreate` (135-139) deactivates the GOs
  outright when Lashlayer is already DONE on reload.
- Rust: `blackwing_lair.rs:1779-1796` — the instance pulses **all** tracked devices every 5 s in unison
  with no per-device state; nothing implements trap disarm at the engine level (`open_lock`,
  `world.rs:77717+`, handles DOOR/BUTTON/QUESTGIVER/SPELL_FOCUS/GOOBER then falls into the chest arm —
  TRAP GOs are untouched), so Disarm Trap on a device does nothing; devices are not deactivated at load
  when Lashlayer is DONE (pulsing stops, but the armed-looking GOs remain).
- Difference: the room's core counterplay (rogues disarming devices for a safe corridor) is absent; a
  disarmed device would keep pulsing anyway. Concrete input: rogue casts Disarm Trap (lock 55) on
  179784 → C++: device dark 30 s–2 min; Rust: no effect, next 5 s pulse still hits.
- Reachability: 38 devices spawned on 469.
- Fix: engine — teach `open_lock` the TRAP arm (LOCKTYPE_DISARM_TRAP → deactivate GO, notify loot-state
  change); content — key the pulse on per-device armed state with the 30 s–2 min rearm, and deactivate on
  load when TYPE_LASHLAYER == DONE. Triage: **general-engine** (disarm) + **content-specific** (per-device timers).
- Resolution: **FIXED** 2026-07-02 (engine half, then the content half in a follow-up dispatch).
  Engine: `open_lock` now routes a
  TRAP target with a disarming lock way (LockType 0/4/14; lock 55 = LockType 4 `DISARM_TRAP`,
  verified in `Lock.dbc`) through the new `disarm_trap` (world.rs:74497, dispatched via the pure
  `open_lock_route`, world.rs:84627): the trap goes out of action for its respawn delay
  (`trap_ready` + the `disarmed_traps` rearm queue drained in `process_traps`, world.rs:74535),
  shows `GO_STATE_ACTIVE_ALTERNATIVE` until rearm, and notifies
  `map_script_on_loot_state_change(entry, guid, ACTIVATED, EMPTY)` — upstream `Spell::SendLoot`
  TRAP arm `SetLootState(GO_ACTIVATED)` + `GameObject::Update` `GO_ACTIVATED` TRAP rearm, no user,
  no notification on rearm. Rogue Disarm Trap on a device now lands server-side and the instance
  script can hear it. Tests: `open_lock_disarms_a_trap_for_each_disarming_lock_way` +
  `open_lock_ignores_a_trap_with_a_non_disarming_lock_way` (world.rs:87088+).
  **Content half FIXED** 2026-07-02 (crates/content/src/eastern_kingdoms/blackwing_lair.rs):
  the unison pulse is replaced by per-device state (`SuppressionDevice`, blackwing_lair.rs:305 —
  guid + a fume clock seeded `urand(0, 5 s)` like each `go_ai_suppression` constructor + a rearm
  countdown). `update` ticks every device's fume clock continuously (upstream's timer runs while
  disarmed; the pulse is gated on the loot state at fire time) and pulses `GameObjectCastSpell`
  22247 only while armed. `on_loot_state_change` (blackwing_lair.rs:2113) — ACTIVATED on 179784 →
  rearm `urand(30 s, 2 min)` while `TYPE_LASHLAYER != DONE`, else a flat 7 days (604 800 000 ms,
  upstream's `SetRespawnTime(7 * 24 * HOUR)` — never within an instance lifetime).
  `on_object_create` with Lashlayer DONE queues one `MapEffect::DespawnGameObject { 179784 }`
  entry sweep instead of tracking (upstream's per-GO `SetLootState(GO_JUST_DEACTIVATED)`; the
  38 devices all share the entry and the condition, so the entry sweep collapses them; they
  respawn on the spawn's 604 800 s clock, same as upstream). FAITHFUL DIVERGENCE UNDONE while
  here: the old port went dark on Broodlord's death — upstream an un-disarmed device keeps
  fuming after his death until a reload sweeps it, and only a *disarm* parks it; now replicated
  (pinned by `a_device_disarmed_after_broodlords_death_never_rearms`'s first assert). Tests:
  `a_disarmed_suppression_device_goes_dark_while_its_neighbours_keep_fuming`,
  `a_disarmed_device_rearms_within_two_minutes_while_broodlord_lives`,
  `a_device_disarmed_after_broodlords_death_never_rearms`,
  `suppression_devices_are_swept_at_load_once_broodlord_is_done`.
  RESIDUALS (engine, out of content's reach): (1) after the content-side 30 s–2 min rearm the
  device *fumes* again but its `GO_STATE_ACTIVE_ALTERNATIVE` visual and `trap_ready` stay held
  for the engine's spawn-delay rearm (7 days here) — restoring the per-guid visual needs a
  per-guid trap-rearm/GO-state MapEffect in world-core; (2) the 5 s
  `SendGameObjectCustomAnim` beat alongside each pulse has no MapEffect (pre-existing).

### RA-6: Scepter of the Shifting Sands clock is dead code — quest-accept hook missing, and Nefarian's kill doesn't complete it [broken-subtle]
- Raid: BWL. Category: 5 (raid quest chain). Pattern: new.
- Oracle: `boss_vaelastrasz.cpp:361-368` — `QuestAccept_boss_vaelastrasz` (quest 8730 "Nefarius's
  Corruption") → `SetData(TYPE_QUEST_SCEPTER, IN_PROGRESS)`; `blackwing_lair.cpp:233-236` — Nefarian DONE
  while scepter IN_PROGRESS → scepter DONE. The FAIL/DONE states feed
  `CheckConditionCriteriaMeet` INSTANCE_CONDITION_ID_HARD_MODE(_2).
- Rust: `InstanceBlackwingLair` faithfully ports the 5-hour taunt/fail clock
  (`blackwing_lair.rs:1537-1575, 1641-1651`) but nothing ever sets `TYPE_QUEST_SCEPTER = IN_PROGRESS`:
  `VaelastraszAi` has no `on_quest_accept` (the `CreatureScript` trait provides it, `scripts.rs:154`), and
  the `TYPE_NEFARIAN DONE` arm (1627-1639) lacks the scepter-completion coupling. Verified no DB dbscript
  substitutes (no command-34 rows targeting slot 8).
- Difference: accepting 8730 at Vael starts no timer, Nefarius never taunts, the quest never
  hard-fails, and killing Nefarian doesn't mark it done — the red-scepter-shard branch of the AQ gate
  chain silently misbehaves.
- Reachability: quest 8730 exists in `quest_template`; Vael (13020) is its giver.
- Fix: implement `on_quest_accept` on `VaelastraszAi` (quest 8730 → `map_set_data(TYPE_QUEST_SCEPTER,
  IN_PROGRESS)`) and add the DONE coupling in the instance's TYPE_NEFARIAN arm. Triage: **content-specific**.
- Resolution: FIXED (blackwing_lair.rs). `VaelastraszAi::on_quest_accept` (711) starts the clock for
  quest 8730 (`QUEST_NEFARIUS_CORRUPTION`, engine dispatch verified at world.rs `dispatch_script` →
  `on_quest_accept` in the accept funnel); the `TYPE_NEFARIAN` arm now recurses
  `set_data(TYPE_QUEST_SCEPTER, DONE)` when Nefarian goes DONE while the scepter is IN_PROGRESS —
  placed *ahead* of the dedup check, exactly like upstream (1803-1811). The nested call also replays
  upstream's nested main-gate scan. Test: `nefarians_death_completes_a_running_scepter_quest`
  (completion + taunt clock stopped). No gap: both halves were expressible.

### RA-7: Vaelastrasz's Lord Victor Nefarius corruption intro (areatrigger 3626) missing — deferral reason is stale [cosmetic]
- Raid: BWL. Category: 3/4. Pattern: new (stale deferral).
- Oracle: `boss_vaelastrasz.cpp:370-390` — areatrigger 3626 (alive, non-GM, TYPE_VAELASTRASZ ==
  NOT_STARTED) → `BeginIntro()`: summons Nefarius (uninteractible), plays the corruption dialogue, and
  sets `TYPE_VAELASTRASZ = SPECIAL` (which also closes the main gate via the SetData header and, in the
  Rust port's own `TYPE_VAELASTRASZ` arm, is already special-cased at blackwing_lair.rs:1605-1613).
- Rust: absent. The module doc (blackwing_lair.rs:28-30, 552-553) defers it as "no area-trigger script
  hook" — but the engine has both `dispatch_area_trigger_script` (`world.rs:39059`, player-aware) and
  `MapScript::on_area_trigger` (`scripts.rs:1213`).
- Difference: no cinematic; Vael starts SPECIAL never set (main gate does not close during the intro).
- Fix: port `BeginIntro` behind an area-trigger binding for 3626. Triage: **content-specific** (also
  update the stale doc comment).
- Resolution: FIXED (blackwing_lair.rs; stale module/struct doc comments updated). Instance
  `on_area_trigger` (1888) fires on 3626 while `TYPE_VAELASTRASZ == NOT_STARTED` and notifies the
  stored Vael (`NPC_VAELASTRASZ` tracked at 1867); `VaelastraszAi::on_notify` (702) ports `BeginIntro`
  (sets SPECIAL — main gate closes via the existing `set_data` header — and arms the 1 s lead-in);
  `run_intro_stage` (637) ports `HandleIntro`: temp-summon Nefarius at `aNefariusSpawnLoc`
  (25 s, `UNIT_FLAG_UNINTERACTIBLE`), technician cry, corruption cast + both Nefarius lines (via
  `creature_cast_triggered`/`creature_text`), red lightning, then Vael's GOSSIP/QUESTGIVER flags +
  corruption-aura removal. The instance's stored Nefarius keeps upstream's `!IsTemporarySummon()`
  gate (first-registration, 1856-1865) so the cinematic summon cannot clobber the world spawn.
  Tests: `crossing_the_vael_areatrigger_starts_the_intro_once`,
  `the_intro_summon_does_not_clobber_the_world_nefarius`.
  Residuals: (1) the technicians' flee choreography — upstream starts per-side DB waypoint paths
  (`MoveWaypoint(0/1)` keyed on X vs Vael) and yells via one *left-side* technician; no engine verb
  starts an entry-keyed waypoint path with an explicit path index from a creature script, so only the
  yell is ported (nearest living technician within 40 yd). (2) the engine's area-trigger funnel gates
  on alive but not on GM (upstream also skips `IsGameMaster()`) — a GM crossing 3626 starts the intro;
  engine-level (world.rs:71203), out of scope here.

### RA-8 (also MC): weekly breath/tunnel selection re-rolled per spawn/attempt — flagged, acknowledged
- Chromaggus's two breaths: C++ persists the picks in instance slots 9/10 for the lockout (weekly
  selection events 8446-8455 via `event_weekly_chromatic_selection`); Rust rolls per Chromaggus spawn
  (`ChromaggusAi::default`, blackwing_lair.rs:418-432 — kept across `reset`, lost on despawn/reload).
  Nefarian tunnel colours likewise per-attempt (`begin_combat` shuffle) vs per-instance slots 11/12.
  In-fight behaviour identical; only lockout-persistence differs. The DB has no rows for events
  8446-8455/8520-8529 (`dbscripts_on_event` empty for those ids), so the C++ selection path is itself
  data-dead here. FLAGGED (needs judgment): persisting the roll into the already-saved encounter slots
  would match upstream at trivial cost, but with the selection events absent from data, both trees
  already diverge from the "weekly" flavor. Not counted as a confirmed finding.

### BWL checked & faithful
- Main gate open/close discipline (`update_main_gate`) — matches `SetData` header logic incl. the
  "keep closed while another of slots 0..TYPE_NEFARIAN runs" scan. Unit-tested.
- Per-wing exit doors on DONE (Razorgore/Vael/Lashlayer/Chromaggus) + reload re-open in
  `on_object_create` — matches `OnObjectCreate` GO_STATE_ACTIVE handling. Door GO entries verified
  against `blackwing_lair.h` (176964/176965/176966/179117/179364/179365).
- Chromaggus side-door Lever 179148 — pure data (`dbscripts_on_go_template_use` commands 11/25/3, all in
  the implemented set). No unimplemented dbscript command found on maps 409/249/469 (checked
  go_use/go_template_use/quest/event/creature_death/spell tables).
- Razorgore combat kit, Warming Flames release via `on_notify`, `just_prevented_death` → FAIL,
  death-only-counts-when-SPECIAL (`on_creature_death`, 1699-1704) — match boss_razorgore.cpp.
- Orb of Domination: correct entry 177808 (goober, 1 spawn), gated on Grethok's death via
  DATA_ORB_READY, possess via engine charm driver; DestroyEgg spell script bound to 19873. (End-to-end
  possess/egg-destroy flow needs a live check — the spell's GO-targeting through the goober path was not
  traceable statically: **live-verify**.)
- Drake trio (Firemaw/Ebonroc/Flamegor) incl. Wing Buffet −50% threat via `spell_hit_target`; Broodlord
  kit; Vael 30% health + Essence of the Red on aggro + Burning Adrenaline tank/mana split + 1-in-5 slay
  taunt; Nefarian class calls (all 9 class/spell/yell triples verified against the C++ switch), Raise
  Drakonid at 20%, 5% yell; Victor Nefarius gossip→intro→barrier+spawners. Timers within upstream ranges.
- Defender wave shape: 4 spawns/wave, 40 s first then 15 s, 12-dragonspawn/40-orc caps and the
  orc-only clamp — matches the C++ Update block (Rust summons directly instead of generator spell casts;
  behaviorally equivalent idiom).
- BWL areatrigger 3726 (quest 7761) gating enforced by `try_areatrigger_teleport` (level/item/quest/
  condition + raid-group lock).
- Minor cosmetic gaps noted, not counted: `npc_blackwing_orb` intro visual/orb-explosion-on-fail script
  (14449 has the ScriptName but no Rust binding → only cosmetics + the FAIL punish explosion), Razorgore
  FAIL death-yell/fireball, egg-break yells, EMOTE_ORB_SHUT_OFF/TROOPS_FLEE.

---

## Molten Core (map 409)

### RA-9: Rune dousing ignores the boss-must-be-dead gate [broken-subtle]
- Raid: MC. Category: 2 (runes). Pattern: P3-adjacent (GO-use gating), effectively new.
- Oracle: `molten_core/molten_coreScripts.cpp:36-57` — `GOUse_go_molten_core_rune` returns true (blocks
  the use, rune does not toggle) unless `GetData(type) == DONE`; only then sets SPECIAL.
- Rust: `molten_core.rs:1051-1058` — `on_use` sets SPECIAL unconditionally (only skips when already
  SPECIAL) and always returns `false` (default button toggle runs).
- Difference: a player with Aqual/Eternal Quintessence (lock 1459 keys 17333/22754 — client-side key
  check only, same as upstream) can douse a rune while its boss is alive; dousing all seven while bosses
  live summons Majordomo with the whole raid content skipped. Also the rune visually lights on a use the
  C++ rejects.
- Reachability: all 7 runes spawned; quintessence items obtainable (quest 6824 / Duke Hydraxis).
- Fix: in `on_use`, `if ctx.map_get_data(self.boss_type) != ENCOUNTER_DONE { return true; }`.
  Triage: **content-specific** (one branch).
- Resolution: FIXED — `GoMoltenCoreRune::on_use` now rejects (returns `true`, no button toggle)
  unless the boss slot is DONE, mirroring the C++ `GetData(type) != DONE` early-return; the accept
  path is the testable `douse_accepted` helper (`molten_core.rs:1143-1156`). A doused (SPECIAL) rune
  is likewise inert. Regression test `rune_douse_is_rejected_unless_its_boss_is_done`.

### RA-10: Cache of the Firelord never spawns — Majordomo drops no loot [broken-visible]
- Raid: MC. Category: 2/4 (event chest). Pattern: new.
- Oracle: `molten_core.cpp:162-165` — `SetData(TYPE_MAJORDOMO, DONE)` → `DoRespawnGameObject(
  GO_CACHE_OF_THE_FIRE_LORD, HOUR)`.
- Rust: `InstanceMoltenCore::set_data` (`molten_core.rs:1012-1020`) only stores the slot and checks the
  Majordomo summon; no respawn effect. `MapEffect::RespawnGameObject { entry }` exists (used by BWL eggs).
- Difference: GO 179703 is DB-spawned with `spawntimesecs = -604800` (event-only; verified guid 4090060)
  so it never appears — Majordomo's entire loot (his encounter awards loot via the chest, not a corpse)
  is unobtainable.
- Note (P4): the cache is a locked chest (lock 57, loot 16719); once spawned, opening it via the Opening
  spell routes through the shared `use_chest` helper (world.rs:77786), so the P4 chest-Use split is
  already covered — only the spawn is missing.
- Fix: in the TYPE_MAJORDOMO arm push `MapEffect::RespawnGameObject { entry: 179_703 }` on DONE.
  Triage: **content-specific**.
- Resolution: FIXED (content side) — `InstanceMoltenCore::set_data` pushes
  `MapEffect::RespawnGameObject { entry: GO_CACHE_OF_THE_FIRE_LORD }` when `TYPE_MAJORDOMO` goes
  DONE (`molten_core.rs:1067-1074`), the same idiom as the Deadmines Mysterious Chest / BWL eggs.
  Regression test `majordomo_done_respawns_the_cache_of_the_firelord`. **Engine residual (shared
  file, not touched):** the audit's spawn-state premise is off — the loader places *untriggered*
  negative-spawntime GOs at world load (`world.rs:31879-31927`; no dbscript RESPAWN_GAMEOBJECT
  targets guid 4090060, verified across all ten `dbscripts_on_*` tables), so today the cache is
  visible from instance creation, and once looted it parks in `dormant_objects`
  (`world.rs:74588-74591`) where the `MapEffect::RespawnGameObject` handler
  (`world.rs:73263-73270`, which only fast-forwards `respawning_objects`) cannot raise it. Full
  fidelity (chest absent until Majordomo DONE, then raised — upstream `DoRespawnGameObject`)
  needs the effect handler to also raise dormant event GOs, and an instance-declared dormant-GO
  mechanism (the GO analogue of `MapScript::inactive_spawn_ids`) — a world-core change for the
  orchestrator. The Deadmines chest respawn shares this engine gap. **Engine residual RESOLVED
  2026-07-02 (G-6, on main uncommitted):** the Cache (guid 4090060, -604800) now parks dormant at
  load (`go_spawn_starts_dormant`, world.rs:31927-31942 — no instance declaration needed, the
  negative spawntime itself is the key, = upstream `m_spawnedByDefault=false`), and the
  `MapEffect::RespawnGameObject{entry}` handler (world.rs:73392) raises dormant and
  parked-after-loot script-spawns via `raise_gameobject_spawn` (world.rs:33309). The content push
  above now works end-to-end: absent until Majordomo DONE, raised for 7 days (`-spawntimesecs`;
  upstream passes HOUR — same documented uptime divergence as the Red Rockets), re-raisable after
  looting. Also newly dormant on this map: Lava Steam/Splash 178107/178108 (cosmetic, no ported
  raiser).

### RA-11: Majordomo is never (re)summoned on player enter — lockout progression breaks across reloads [broken-visible]
- Raid: MC. Category: 4 + 6 (saved-raid persistence semantics). Pattern: new.
- Oracle: `molten_core.cpp:62-66` (`OnPlayerEnter` → `DoSpawnMajordomoIfCan(true)`) + 202-248: the spawn
  runs whenever all rune slots are SPECIAL and he is not alive, choosing position by state — fight spot
  when TYPE_MAJORDOMO != DONE, else **friendly at Ragnaros's lair** (`m_aMajordomoLocations[1]` =
  848.933,-812.875,-229.601) with IMMUNE_TO_PLAYER + GOSSIP so the raid can still summon Ragnaros; the
  early-out is only when *both* Majordomo and Ragnaros are DONE.
- Rust: `try_spawn_majordomo` (`molten_core.rs:993-1008`) runs only from `set_data(..., SPECIAL)`, keys
  off an in-memory `majordomo_summoned` bool, bails whenever `TYPE_MAJORDOMO == DONE`, and knows only the
  fight-spot position. `restore_state` (1037-1041) never triggers a spawn; `MapScript::on_player_enter`
  (`scripts.rs:1166`, wired at world.rs:20862) is not implemented.
- Difference: (a) reload a saved instance with all runes doused but Majordomo unkilled → he never
  spawns; (b) kill Majordomo, leave/restart before killing Ragnaros → the temp-summoned Majordomo is gone
  and never returns at the lair → Ragnaros can never be summoned for that (week-long) lockout. Both are
  standard multi-session raid flows.
- Fix: implement `on_player_enter` on `InstanceMoltenCore` mirroring `DoSpawnMajordomoIfCan` (needs the
  second location + friendly/gossip spawn variant; the `MajordomoAi` gossip path already exists).
  Triage: **content-specific**.
- Resolution: FIXED — `try_spawn_majordomo(by_player_enter)` (`molten_core.rs:1028-1058`) now
  mirrors `DoSpawnMajordomoIfCan` exactly: early-out only when *both* Majordomo and Ragnaros are
  DONE (the old `TYPE_MAJORDOMO == DONE` bail removed), all-runes-SPECIAL gate, position chosen by
  `TYPE_MAJORDOMO == DONE` (fight spot `m_aMajordomoLocations[0]` vs the new `MAJORDOMO_LAIR`
  848.933/-812.875/-229.601, `m_aMajordomoLocations[1]`). `on_player_enter` calls it with
  `by_player_enter = true` (`molten_core.rs:1109-1114`); `restore_state` stays spawn-free like the
  C++ `Load`, and `majordomo_summoned` (session-only, never persisted) stands in for the alive
  `GetSingleCreatureFromStorage` check. The friendly lair variant lives in `MajordomoAi::reset`
  (`molten_core.rs:1380-1387`): slot DONE ⇒ `FACTION_MAJORDOMO_FRIENDLY` + IMMUNE_TO_PLAYER +
  GOSSIP, no Flamewaker adds — the `SpawnMajordomo` `summonPos == 1` arm (correct because upstream
  picks pos 1 exactly when `TYPE_MAJORDOMO == DONE`). Also ported alongside, from the same C++
  functions: `SAY_MAJORDOMO_SPAWN` on the *initial* summon only (the `initialSummon =
  !bByPlayerEnter` gate; the instance yells via `on_creature_create(NPC_MAJORDOMO)` +
  `MonsterScriptText`, `molten_core.rs:1088-1097`) and the `OnObjectCreate` rune re-light after a
  reload (`UseDoorOrButton` per SPECIAL rune slot, `molten_core.rs:1099-1107`, table
  `MOLTEN_CORE_RUNES` = `m_aMoltenCoreRunes`). Regression tests:
  `restored_doused_runes_resummon_majordomo_on_player_enter`,
  `defeated_majordomo_returns_friendly_at_ragnaros_lair_on_player_enter`,
  `no_resummon_once_majordomo_and_ragnaros_are_both_done`,
  `player_enter_with_undoused_runes_summons_nothing`, `initial_summon_yells_on_arrival`,
  `player_enter_resummon_does_not_yell`, `restored_doused_rune_relights_as_it_spawns`.

### MC checked & faithful
- Rune→boss slot mapping (7 runes ↔ TYPE 1..7) verified entry-by-entry against `m_aMoltenCoreRunes`;
  Lucifron correctly rune-less; Majordomo summon requires all seven SPECIAL (unit-tested, incl.
  double-summon guard).
- Rune flame circles (GO_CIRCLE_178187-178193): confirmed **data-block** — templates exist, zero spawns
  in `vanilla.gameobject` (matches the module doc's claim).
- Boss kits Lucifron/Gehennas/Magmadar/Geddon (2% Armageddon)/Shazzrah/Sulfuron+priests/Golemagg+Core
  Ragers (death-prevention + Quiet Suicide release)/Garr+Firesworn (eruption/enrage trigger spells via
  `spell_hit`) — timers, spells, thresholds match the C++ files. Known small approximations are
  documented in-module (Sulfuron Inspire lowest-hp proxy; Shazzrah post-Gate threat wipe deferred).
- Majordomo combat (reflection roll, both teleports + threat wipe, Aegis, Champion/Encouragement/
  Immune-Poly add choreography, submit at 8th add) and the full defeat + gossip-driven Ragnaros summon
  outro (speech beats, timings, SPELL_SUMMON_RAGNAROS, Elemental Fire kill) match
  boss_majordomo_executus.cpp; Ragnaros arrival (SpellHitTarget on 19773 → 10 s + 3 s beats), 3-min
  submerge cycle, 8 Sons (ring approximation documented), 90 s cap, sons-dead early emerge, Wrath threat
  wipe, Magma Blast two-tick range gate — match boss_ragnaros.cpp.
- MC entrance gating: areatriggers 2886 (walk-in) and 3528/3529 (quest 7848 Attunement to the Core)
  enforced by `try_areatrigger_teleport` incl. condition/status-text handling; Core Fragment GO (179553)
  lives in BRD (map 230) — outside this cluster's maps, present in data.
- Graveyard: zone 2717 linked to safe-loc 636 (map 0) — data present for the fixed instance-graveyard
  lookup.
- Flagged (needs judgment, upstream jank mirrored imperfectly): after a Majordomo wipe with partial add
  kills, C++ dead adds respawn only after 2 h (`SetRespawnDelay(2*HOUR)`), Rust dead adds never respawn
  (`summon_at(.., 0, ..)` + `adds_spawned` once) — in both trees a partial-kill wipe stalls the "kill all
  8 adds" completion; Rust permanently, C++ for 2 h. A faithful-plus fix would respawn the adds on
  Majordomo reset. Also minor: Majordomo on-kill line (SAY_SLAY_1 9425 + sound 8036) not ported.
  Resolution: the stall is no longer mirrored, in either form. A reset before he submits sweeps his
  surviving guards and re-summons a fresh eight with the kill count zeroed
  (`reset_sweeps_summons`, molten_core.rs; pinned by
  `a_reset_sweeps_leftover_guards_but_never_the_summoned_ragnaros` and
  `killing_every_guard_makes_majordomo_submit`), so a partial-kill wipe cannot leave the submit
  threshold out of reach. Upstream's two-hour stall is filed in `docs/porting/UPSTREAM_BUGS.md` (A
  partial wipe leaves Majordomo unable to submit). The on-kill line is a separate port gap, reported
  with this sweep rather than folded in.

---

## Onyxia's Lair (map 249)

### RA-12: Idle Onyxia sets FAIL every tick — Warder corpses are force-despawned (loot lost) and instance data is re-persisted at 2 Hz [broken-visible]
- Raid: Onyxia. Category: 4 + 6. Pattern: new (evade-hook re-homed into the update loop).
- Oracle: `boss_onyxia.cpp:215-221` — `JustReachedHome()` sets FAIL **once**, only on an actual evade.
  `instance_onyxias_lair.cpp:104-112` — FAIL/DONE force-despawn the warders *that were respawned for the
  fight*.
- Rust: `boss_onyxia.rs:405-411` — `update` runs every 500 ms for the (alive, script-bound) boss; with no
  victim and `phase == Ground` it calls `map_set_data(TYPE_ONYXIA, ENCOUNTER_FAIL)` **every tick**, from
  map load onward. Each call routes through `map_script_set_data` (`world.rs:73509-73519`) which (a)
  applies `ForcedDespawnCreature` for every guid in `dead_warders` (`onyxias_lair.rs` FAIL arm) — and
  `despawn_creature` (`world.rs:59285`) removes the creature outright — and (b) submits an instance-data
  DB write.
- Difference: the raid kills an Onyxian Warder on the way in (instance `on_creature_death` records it);
  within ≤500 ms the idle boss's FAIL tick force-despawns the fresh corpse — no loot window, no skinning.
  Additionally the encounter slot reads FAIL before any pull (C++: NOT_STARTED), and the persist queue
  gets a write every 500 ms for the lifetime of the instance. (If the boss's script also ticks while she
  is dead, the same branch overwrites DONE with FAIL — same fix covers it.)
- Reachability: 4 Warders spawned on 249; every clear hits this.
- Fix: move the FAIL signal to `on_evade` (hook exists; Ragnaros/Chromaggus already use it) and drop the
  victim-None branch from `update`. Triage: **content-specific**.
- Resolution: **ALREADY FIXED** — verified 2026-08-01, closed by 62ed3aa5 ("fix(content): make
  Onyxia's wipe FAIL edge-triggered and fix the kite check", 2026-07-02), after this audit was
  written. Exactly the prescribed fix: `BossOnyxiaAi::on_evade` raises `TYPE_ONYXIA = ENCOUNTER_FAIL`
  once (boss_onyxia.rs:424-429, upstream `JustReachedHome`), and `update`'s victim-`None` arm is a
  bare `return` carrying the reason in a comment (boss_onyxia.rs:469-474) — no `map_set_data` on an
  idle tick, so the freshly killed Warder corpses survive and the instance-data write happens on
  encounter edges only. Idiom note (kept, not a divergence to fix here): the engine has no
  `just_reached_home` hook, so `on_evade` fires at `EnterEvadeMode` (world.rs:40469) rather than on
  arrival home — the FAIL lands a few seconds earlier than upstream's, still exactly once per wipe.
  Adding a home-arrival hook would be a shared-file change (`scripts.rs`), not warranted for that
  gap. Ids re-checked: 12129 Onyxian Warder (4 spawns on 249), instance FAIL/DONE arms match
  `instance_onyxias_lair.cpp:104-112`. No unit-test pin is possible (the branch needs a live
  `ScriptCtx`; the content crate has no ctx harness) — evidence is the read plus
  `cargo nextest run -p content` GREEN: `530 tests run: 530 passed, 0 skipped`.

### RA-13: Phase-2 Fireball does not shed its victim's threat [broken-subtle]
- Raid: Onyxia. Category: 4. Pattern: new.
- Oracle: `boss_onyxia.cpp:383-389` — `OnSpellCooldownAdded(SPELL_FIREBALL 18392)` →
  `modifyThreatPercent(m_fireballVictim, -100)`; C++ also targets with SELECT_FLAG_PLAYER.
- Rust: `boss_onyxia.rs:466-474` casts Fireball at `random_attacker()` with no threat wipe (and may pick
  a pet).
- Difference: during the air phase threat keeps accumulating on fireball victims; on landing (phase 3)
  Onyxia can turn to a random fireball target instead of re-establishing on the tank picture upstream
  produces. Concrete: a hunter hit twice by 18392 retains full threat in Rust, has 0 in C++.
- Fix: after a successful Fireball cast, `ctx.modify_threat_pct(target, -100)` (mirror the Wrath-of-
  Ragnaros handling one file over); prefer `random_player_attacker()`. Triage: **content-specific**.
- Resolution: **ALREADY FIXED** — verified 2026-08-01, closed by the same 62ed3aa5. `air_rotation`
  picks `ctx.random_player_attacker()` (upstream's `SELECT_FLAG_PLAYER`, so a pet can no longer be
  chosen) and, on a successful cast, calls `ctx.modify_threat_pct(target, FIREBALL_THREAT_PCT)` with
  `FIREBALL_THREAT_PCT = -100` (boss_onyxia.rs:53-55, 529-541) — upstream's
  `OnSpellCooldownAdded(SPELL_FIREBALL)` → `modifyThreatPercent(m_fireballVictim, -100)`, which fires
  on the same edge (cast accepted). Spell id re-checked by number: 18392 = `SPELL_FIREBALL`
  (boss_onyxia.cpp:44), and it is the id in `SPELL_FIREBALL` here. Small kept approximation: when no
  player target is available upstream leaves the action ready (retried next AI tick), ours re-arms in
  1000 ms. GREEN: `530 tests run: 530 passed, 0 skipped`.

### RA-14: `check_in_lair` proxy inverts the anti-kite mechanic — Heated Ground spammed in normal combat, entrance Breath unreachable [broken-subtle]
- Raid: Onyxia. Category: 4. Pattern: new (proxy divergence).
- Oracle: `boss_onyxia.cpp:427-447` — every 3 s, if Onyxia is >90 yd from the Onyxia Trigger (12758, the
  room-centre marker) she yells SAY_KITE once and casts SPELL_BREATH_ENTRANCE (21131); Heated Ground
  (22191) is cast **only** as a triggered follow-up when a directional Deep Breath spell hits her
  (SpellHit, 246-261).
- Rust: `boss_onyxia.rs:298-316` — the branch that fires SAY_KITE/21131 requires `ctx.victim().is_none()`,
  but `check_in_lair` is only ever reached from `ground_rotation`, which `update` calls with a victim
  present → the kite branch is dead code; the `else` branch casts SPELL_HEATED_GROUND at `me` every 3 s
  for the entire ground phases — a cast pattern that does not exist upstream (22191 triggers 22192 area
  fire at the tunnel positions).
- Difference: raids kiting her toward the entrance tunnels are never punished; instead the heated-ground
  tunnel fire is (attempted) permanently during normal phases 1/3.
- Reachability: trigger 12758 spawned on 249; every fight.
- Fix: use the trigger creature as the range anchor (`ctx.nearest_creature(12_758, …)` + a distance
  check, as C++ does) and cast Heated Ground from the breath path instead (the AI already knows when it
  casts a directional breath in `air_movement`). Triage: **content-specific**.
- Resolution: **ALREADY FIXED** — verified 2026-08-01, closed by the same 62ed3aa5, and by exactly
  the prescribed route. `check_in_lair` (boss_onyxia.rs:318-348) skips while she is casting
  (upstream's `IsNonMeleeSpellCasted` early-out, which also skips the 3 s re-arm), re-arms 3000 ms,
  finds the room-centre trigger with `ctx.nearest_creature(NPC_ONYXIA_TRIGGER, 200.0)` and compares
  the *planar* distance against `IN_LAIR_RANGE = 90.0` — upstream's
  `IsWithinDistInMap(onyxiaTrigger, 90.0f, false)` (`false` = 2D). Out of range → SAY_KITE once per
  lure (the `m_bHasYelledLured` latch, factored into the pure `kite_action`) + `SPELL_BREATH_ENTRANCE`
  21131; in range (or trigger missing) → nothing, and the yell re-arms. Heated Ground 22191 moved to
  the airborne Deep Breath in `air_movement` (boss_onyxia.rs:252-263), where upstream triggers it
  from `SpellHit` on the eight directional breaths — it is no longer cast in ground combat at all.
  Ids re-checked by number: 12758 "Onyxia Trigger" (`onyxias_lair.h:16`), exactly one spawn on map
  249; 21131 = `SPELL_BREATH_ENTRANCE`, 22191 = `SPELL_HEATED_GROUND` (boss_onyxia.cpp:65,68).
  Tests: `the_kite_yell_fires_once_per_lure_and_rearms_at_home`, `a_missing_trigger_never_punishes`
  (boss_onyxia.rs:564-593). Kept approximation, recorded not fixed: upstream's `_IsWithinDist` adds
  both objects' combat reach to the 90 yd (`Object.cpp:1395-1402`) and compares `<`, so its real
  leash is 90 + reach(Onyxia) + reach(trigger); ours is a flat `<= 90` — a few yards tighter, with no
  `combat_reach` accessor on `ScriptCtx` to close it from content.

### RA-18: the anti-kite leash is 90 yd instead of upstream's ~114 yd (combat reach ignored) [broken-subtle]
- Found 2026-08-01 while verifying RA-14. Raid: Onyxia. Category: 4. Pattern: proxy divergence
  (distance predicate translated without its size term).
- Oracle: `boss_onyxia.cpp:434` — `!m_creature->IsWithinDistInMap(onyxiaTrigger, 90.0f, false)`.
  `WorldObject::_IsWithinDist` (Object.cpp:1395-1402) does **not** compare the bare 90: it builds
  `maxdist = dist2compare + GetCombatReach() + obj->GetCombatReach()` and tests
  `distsq < maxdist * maxdist` (both squared — no unit mismatch here). Live DB, by number:
  Onyxia (10184, display 8570) has `creature_model_info.combat_reach = 23.4`, the Onyxia Trigger
  (12758, display 11686) has `1.0`, and neither carries a scale override
  (`creature_template.scale = 0` → native), so `Unit::UpdateModelData` (Unit.cpp:10594) puts
  23.4 and 1.0 on `UNIT_FIELD_COMBATREACH`. Upstream's real threshold is therefore ≈ 114.4 yd,
  planar.
- Rust: `BossOnyxiaAi::check_in_lair` (boss_onyxia.rs:329-338) compares `dx² + dy²` against
  `IN_LAIR_RANGE² = 90²` with no size term, and uses `<=` where upstream uses `<`.
- Difference: Onyxia yells SAY_KITE and starts casting Breath Entrance (21131) roughly 24 yd earlier
  than upstream — a raid positioned in the outer ring of the room, still well inside the lair by
  upstream's reckoning, gets punished as if it were kiting her down the tunnel. Wrong direction
  (over-punishing), and it fires on every fight that uses the room's full width, not just kites.
- Fix: give `ScriptCtx` a combat-reach accessor (the value is already on `Creature::combat_reach`,
  world.rs:25206) and add both reaches to the threshold, keeping the strict `<`. Hard-coding
  23.4 + 1.0 in content would be numerically closer but would silently rot against
  `creature_model_info` — not worth doing. Triage: **general-engine** (shared file:
  `crates/world-core/src/world.rs`) + a one-line content follow-up.
- Status 2026-08-02: **content half LANDED, engine half escalated.** Premise confirmed BY NUMBER:
  `Object.cpp:1394-1401 WorldObject::_IsWithinDist` builds
  `maxdist = dist2compare + GetCombatReach() + obj->GetCombatReach()`, and `Unit::UpdateModelData`
  (`Unit.cpp:10584-10594`) writes `normalizedScale * modelInfo->combat_reach` with
  `normalizedScale = 1` for both actors here. Live DB: 10184 -> displayid 8570 -> `combat_reach` 23.4;
  12758 -> displayid 11686 -> 1.0. So upstream's threshold is ~114.4 yd planar against our flat 90.
  The inline compare is now the named `within_lair(dist_sq)` predicate (`boss_onyxia.rs:67-83`) with
  the strict `<` upstream uses (we had `<=`), and its doc carries a KNOWN RESIDUAL block naming the
  missing size term with both DB numbers so it cannot silently rot.
  RED: `exactly on the leash must count as lured out`.
  **Remaining, 6 lines:** a `ScriptCtx::combat_reach` wrapper — `MapState::combat_reach` already exists
  at `world.rs:64038` — then `within_lair` takes the combined reach and `check_in_lair` passes
  `ctx.combat_reach(me) + ctx.combat_reach(trigger)`. Hard-coding 23.4 stays rejected as data-rot.
- Resolution: FIXED — the engine half landed. `ScriptCtx::combat_reach` (`world.rs:5486`) wraps the
  existing `MapState::combat_reach`, and `within_lair(dist_sq, combined_reach)` now takes
  `ctx.combat_reach(me) + ctx.combat_reach(trigger)` LIVE — 23.4 appears only in a test doc comment, so
  the data-rot the report warned about is avoided.
  RED via mutation (signature taken, body ignoring the reach): `100 yd out is inside the 114.4 yd leash`.
  Reachability: every Onyxia attempt that uses the room's width.

### Onyxia checked & faithful
- Instance side (`onyxias_lair.rs`): dead-warder tracking + respawn on IN_PROGRESS + despawn on
  FAIL/DONE (unit-tested) matches instance_onyxias_lair.cpp; whelp-spawner GO 176510 → whelp summon at
  the GO's position (upstream's own TODO says GO-cast is the ideal; the trigger-summon port is
  equivalent); DATA_LIFTOFF stored in the slot exactly as C++ stores `m_uiEncounter = uiData`.
- Boss: 65%/40% phase gates, liftoff point/z, land point, 8 cardinal points with the correct 8
  directional breath spells (verified against `aMoveData`, incl. `spell_target_position` rows present for
  all 8), breath = advance-half-ring + 25 s, sidestep ±1 on 15-25 s, whelp waves 20-then-4..10 with the
  90 s − n·(1750|3000) lull formula, first-wave-3 s-after-liftoff, Bellowing Roar phase-3-only, kill line.
- Entrance: areatrigger 2848 requires item 16309 (Drakefire Amulet) + level 50 — enforced by the engine
  gate. Graveyard links for zone 2159 exist (faction-split, both map 1).
- Acknowledged simplifications (documented in-module, accepted): she starts flying to the next point
  while the breath casts (C++ defers the move to SpellHit) — same path, slightly earlier motion; whelp
  temp-summon lifetime 300 s flat vs C++ 60 s/3 s OOC-or-dead (lingering un-engaged whelps only);
  `random_attacker` vs SELECT_FLAG_PLAYER on Fireball (folded into RA-13 fix).
- Onyxia's own encounter state is intentionally persisted in Rust where C++ saves nothing — harmless
  superset (nothing gates on it across sessions), noted not counted.

---

## Cross-cutting

### RA-15: item-startquest raid drops (P5 — KNOWN engine gap, listing only)
Items in this cluster's loot whose `startquest` cannot fire because world-core does not model item-started
quests:
- 18422 Head of Onyxia (Horde) → quest 7490 "Victory for the Horde"
- 18423 Head of Onyxia (Alliance) → quest 7495 "Victory for the Alliance"
- 19002 Head of Nefarian (Horde) → quest 7783 "The Lord of Blackrock"
- 19003 Head of Nefarian (Alliance) → quest 7781 "The Lord of Blackrock"
- 18703 Ancient Petrified Leaf (MC trash/cache loot) → quest 7632 "The Ancient Leaf"
(Ragnaros/Majordomo loot: no startquest rows.) Triage: **general-engine**, tracked separately per the
handoff — do not fix here.
- Resolution: **REFUTED (listing stale — the P5 engine gap is closed).** Verified 2026-08-01; nothing
  changed here, this row is bookkeeping only. `item_template.startquest` is loaded onto
  `Item::start_quest` (loot.rs:432, entities/item.rs:290-294) and both halves of the item-questgiver
  flow are ported: `questgiver_query_quest` accepts an item guid and gates it on
  `template.start_quest == quest` (questgiver_ops.rs:96-122, upstream `Item::HasQuest`), and
  `questgiver_accept_quest` re-validates ownership, destroys the starter item unless the quest keeps
  it, and then adds the quest (questgiver_ops.rs:145-195, upstream `Player::AddQuest`'s
  `TYPEMASK_ITEM` branch). Loot-side, `start_quest_hides_drop` (loot.rs:1185-1197) already honours
  the quest-status hide. All five rows re-checked by number in the live DB: 18422→7490, 18423→7495,
  19002→7783, 19003→7781, 18703→7632, and all five quests exist in `quest_template`.

### RA-16: restore_state does not sanitize IN_PROGRESS (all three raids) [cosmetic]
- Oracle: both `Load()` implementations coerce IN_PROGRESS → NOT_STARTED on reload
  (molten_core.cpp:266-270, blackwing_lair.cpp:310-314); C++ additionally only saves on DONE/SPECIAL,
  while Rust persists on **every** `set_data` (world.rs:73517-73518).
- Rust: `restore_state` in all three instances copies slots verbatim, so a crash mid-fight restores
  IN_PROGRESS. Nothing in these scripts hard-gates on NOT_STARTED except Vael's C++ intro (unported,
  RA-7) and the BWL defender-wave gate (which would resume waves with no event running — self-corrects on
  the next Razorgore FAIL/DONE). Suggest a shared "sanitize on restore" helper when RA-7 lands.
  Triage: **content-specific**, low priority.
- Resolution: **REFUTED (the shared helper the finding asks for already exists, and predates the
  audit).** Verified 2026-08-01. `restore_state` is never fed raw `instance.data`: the only call site
  parses it through `scripts::decode_instance_data` first (world.rs:15367-15371), and that decoder
  *is* the sanitizer — `Ok(value) if value != ENCOUNTER_IN_PROGRESS => value, _ => NOT_STARTED`
  (scripts.rs:1407-1419), the literal transcription of both `Load()`s'
  `for (uint32& i : m_auiEncounter) if (i == IN_PROGRESS) i = NOT_STARTED`. It landed in ecf0d0d3
  (2026-06-18), two weeks *before* this audit; the auditor read the three content-side
  `restore_state`s and missed the seam. Keeping the clamp in the decoder rather than in each script
  is the faithful placement (upstream puts it in `Load`, not in the instance bookkeeping), so the
  verbatim copy in each `restore_state` is correct as written and no content change was made beyond
  pinning the seam. New regression tests, one per raid, added in this dispatch:
  `a_crash_mid_razorgore_restores_the_slot_as_not_started` (blackwing_lair.rs:2802 — also asserts
  that a *verbatim* restore of the raw saved slots would keep IN_PROGRESS, so the test bites if the
  decoder ever stops clamping), `a_crash_mid_fight_restores_the_slot_as_not_started`
  (molten_core.rs:2285 — the doused rune's SPECIAL survives the round trip, which is what re-summons
  Majordomo) and `a_crash_mid_fight_restores_the_slot_as_not_started` (onyxias_lair.rs:187 — where
  the persisted slot is a Rust-only superset, since `instance_onyxias_lair` saves nothing).
  No RED transcript exists for this one: the behaviour was already correct, and the counterfactual
  is pinned inside the BWL test instead. GREEN: `530 tests run: 530 passed, 0 skipped`.
- Also checked while here (not a finding): upstream saves only on `uiData >= DONE` (BWL) /
  `DONE || SPECIAL` (MC) while Rust persists on every `set_data`, so a Rust save can carry FAIL where
  upstream's carries NOT_STARTED. Unobservable in these three maps — no restore path distinguishes
  FAIL from NOT_STARTED (doors re-derive from DONE, Majordomo from SPECIAL), and BWL's only FAIL
  reader, `CheckConditionCriteriaMeet` INSTANCE_CONDITION_ID_HARD_MODE, is data-dead: `SELECT * FROM
  vanilla.conditions WHERE type = 18 AND value1 IN (469, 409, 249)` returns 0 rows.

---

## Checked & faithful — summary for synthesis (coverage)

| Area | Verified |
|---|---|
| Doors/gates (cat 1) | BWL main gate + 4 wing doors + reload states; Chromaggus lever dbscripts (cmds 3/11/25 all implemented); no out-of-set dbscript command on maps 409/249/469 |
| Levers/orbs/runes (cat 2) | MC rune entry→slot map; BWL orb entry/gating; RA-4/RA-9/RA-10 divergences above |
| Attunement/areatriggers (cat 3) | 2848 (Ony, item 16309), 2886/3528/3529 (MC, quest 7848), 3726 (BWL, quest 7761): engine enforces level/item/quest/condition + raid-group lock + status text |
| Boss encounters (cat 4) | All 10 MC bosses, Onyxia 3 phases, all 8 BWL bosses cross-read against C++; divergences RA-1/2/3/6/11/12/13/14 |
| Quest chains (cat 5) | RA-6 (scepter), RA-15 (P5 list) |
| Graveyard/persistence (cat 6) | world_safe_locs links exist for zones 2717/2159/2677; persisted_state covers every slot both raids save upstream (MC 10, BWL 13, Ony 1-superset); RA-11/RA-16 |
| Traps (cat 7) | Suppression Devices RA-5; MC/Ony have no scripted traps upstream |

Live-verify queue: orb-possess → Destroy Egg (19873) → egg GO despawn end-to-end; Aqual Quintessence
(spell 21358) delivery onto the rune button through the open-lock path; spell 23460 GO-sourced cast via
dbscripts command 15 (the whole GO-gossip chain is implemented per RA-4's resolution — what is left is
watching a live attuned player touch the orb and land in BWL); Majordomo teleport-self 19484 destination.
