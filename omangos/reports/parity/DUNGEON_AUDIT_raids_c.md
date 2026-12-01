---
area: Raid mechanics — Temple of Ahn'Qiraj (531) + Naxxramas (533)
slice: instance scripts + boss mechanics + doors/GOs/areatriggers/traps/quests per the 7-category grid
cpp_root: ../mangos-classic
rust: crates/content/src/kalimdor/temple_of_ahnqiraj.rs, crates/content/src/eastern_kingdoms/naxxramas.rs, crates/world-core/src/world.rs
status: FIXED
checked: 2026-07-02
---

# Summary

Both raids are substantially ported (every boss has a Rust AI; Naxx additionally has a full
door-driving instance backbone with tests). The audit CONFIRMED **16 divergences** (2 critical,
9 broken-visible, 5 broken-subtle) and **7 flagged** items. The two criticals share one new
root-cause pattern not yet in the handoff: **combat-scoped `update()` logic that free-runs from
map load** because `CreatureScript::update` is dispatched every 500 ms for every scripted
creature regardless of combat (world.rs:57052-57062) — the Eye of C'Thun despawns itself ~5 s
after the instance spins up, and Kel'Thuzad's phase-1 gauntlet starts (and finishes) with nobody
in the room. A second new engine-level pattern: **`reset()` is dispatched before `on_evade()`**
(world.rs:55294-55311, inverted vs. `ScriptedAI::EnterEvadeMode`), so any `on_evade` that cleans
up state stored in `self` operates on freshly-defaulted state — Viscidus can kill himself and
mark the encounter DONE after a wipe. AQ40's instance drives **no doors at all** while the DB
spawns all three and the engine already has `MapEffect::UseDoorOrButton`.

# Findings — Temple of Ahn'Qiraj (AQ40, map 531)

## RC-1: AQ40 boss doors never driven (and never restored) [severity: broken-visible]
- Category: 1 (doors); pattern: new (unwired content).
- C++: `temple_of_ahnqiraj.cpp:228-303` — `SetData` `DoUseDoorOrButton(GO_SKERAM_GATE 180636)` on
  Skeram DONE; `GO_TWINS_ENTER_DOOR 180634` on Huhuran DONE + toggled on every `TYPE_TWINS`
  change; `GO_TWINS_EXIT_DOOR 180635` on Twins DONE. `OnObjectCreate:186-210` re-opens them on
  reload from the saved slots.
- Rust: `temple_of_ahnqiraj.rs:2571-2637` — `set_data` only stores slots; zero `MapEffect`
  door usage; no `on_object_create`. The engine facility exists and is used heavily by
  `InstanceNaxxramas` (`naxxramas.rs:3951-4128`).
- Reachability: all three doors are DB-spawned on map 531 (gameobject guids 5310001-5310003).
  Raids are walled off from Bug Trio/Sartura wing and the Twins→C'Thun corridor never opens.
- Triage: content-specific. Mirror the Naxx `door()` pattern into `InstanceTempleOfAhnqiraj`
  (3 arms) + an `on_object_create` restore.
- Resolution: FIXED (2026-07-02) — `set_data` now drives the doors per the upstream arms
  (`temple_of_ahnqiraj.rs:2810-2907`): `TYPE_SKERAM` DONE → `UseDoorOrButton(GO_SKERAM_GATE)`,
  `TYPE_HUHURAN` DONE → `UseDoorOrButton(GO_TWINS_ENTER_DOOR)`, `TYPE_TWINS` toggles the enter
  door on every distinct value (with upstream's same-value early return, since either twin
  reports) and opens `GO_TWINS_EXIT_DOOR` on DONE. A new `on_object_create`
  (`temple_of_ahnqiraj.rs:2954-2968`) re-derives each door from the restored slots as its object
  reloads (`SetDoorOpen{open:true}` for a DONE slot — upstream `OnObjectCreate`'s
  `GO_STATE_ACTIVE`). Door/GO constants at `:2590-2594`. Regression tests:
  `skerams_fall_swings_his_gate_open`, `huhurans_fall_opens_the_twins_entrance`,
  `the_twins_toggle_their_entrance_per_state_and_open_the_exit_on_done`,
  `restored_slots_rederive_the_door_states_as_the_objects_reload`.

## RC-2: Eye of C'Thun despawns itself seconds after the instance loads [severity: broken-visible, CRITICAL]
- Category: 4 (boss script); pattern: NEW — combat logic ungated, free-runs out of combat.
- C++: `boss_cthun.cpp:142-154` — the empty-chamber check (`SPELL_CHECK_RESET_AURA 26255`) is
  applied **on Aggro** and removed on evade; only while fighting does "no player within range"
  reset the encounter (evade → `SetRespawnDelay(60)` + `ForcedDespawn`).
- Rust: `temple_of_ahnqiraj.rs:2121-2133` — `EyeOfCthunAi::update` runs the
  `players_within(120) == 0 → set_data(FAIL) + despawn_creature_after(me, 1)` check BEFORE the
  `victim().is_none()` early-return, and `update` is dispatched every tick for all scripted
  creatures (world.rs:57052-57062) even out of combat. Players zoning in stand far outside
  120 yd of the C'Thun chamber, so the first 5 s check despawns the Eye.
- Reachability: Eye 15589 is a DB spawn with `spawntimesecs = 604800` (7 days) — despawn is
  permanent for the lockout. C'Thun is unreachable in **every** AQ40 instance.
- Suggested fix: gate the reset check on `ctx.victim().is_some()` (mirror the aggro-applied
  aura), and see RC-3 for the recovery path.
- Resolution: FIXED — `EyeOfCthunAi::update` now returns on `victim().is_none()` BEFORE the
  empty-chamber scan, so it only runs in combat (mirroring the aggro-applied / evade-removed
  `SPELL_CHECK_RESET_AURA`); when it trips it also arms `set_respawn_delay(60)` before the
  despawn, and `EyeOfCthunAi::on_evade` now mirrors the full upstream `EnterEvadeMode`
  (`SetRespawnDelay(60, true)` + `ForcedDespawn` + FAIL).
  `crates/content/src/kalimdor/temple_of_ahnqiraj.rs:2121-2156` (+ `EYE_WIPE_RESPAWN_SECS`
  at :2014-2017).

## RC-3: no Eye-of-C'Thun respawn on C'Thun FAIL [severity: broken-visible]
- Category: 4; pattern: new.
- C++: `temple_of_ahnqiraj.cpp:320-341` — `TYPE_CTHUN FAIL` evades a live Eye or respawns a
  dead/missing one via the spawn manager (60 s); `boss_cthun.cpp` evade paths set
  `SetRespawnDelay(60)` before despawning both the Eye and the body. `OnCreatureCreate:174-182`
  also revives a dead Eye when the encounter is not DONE.
- Rust: after a legitimate phase-1 wipe (Eye despawn path) or a phase-2 wipe (Eye already dead,
  body resets to Dormant), nothing respawns the Eye; its DB clock is 7 days. One wipe on
  phase 2 = C'Thun gone for the lockout.
- Triage: content-specific — on the `TYPE_CTHUN FAIL` arm, queue a respawn-Eye effect (needs a
  small `MapEffect::RespawnCreature`-by-stored-guid if not present; `respawn_creature` exists
  on ScriptCtx).
- Resolution: FIXED — phase-1 wipes ride the Eye's own `set_respawn_delay(60)` + despawn (RC-2's
  evade port); for phase-2 wipes `InstanceTempleOfAhnqiraj` now tracks Eye liveness
  (`on_creature_create` / new `on_creature_death`) and its `set_data(TYPE_CTHUN, FAIL)` arm arms
  a 60 s clock, serviced by a new `MapScript::update` that queues the already-existing
  `MapEffect::RespawnCreature(eye_guid)` — upstream's
  `GetSpawnManager().RespawnCreature(dbGuid, 60)`.
  `crates/content/src/kalimdor/temple_of_ahnqiraj.rs:2579-2586` (fields), `:2611-2622` (FAIL
  arm), `:2640-2683` (create/death/update hooks). Regression tests (MapScript-level, ZG test
  pattern): `phase_two_wipe_respawns_the_eye_after_sixty_seconds`,
  `phase_one_wipe_leaves_the_eye_on_its_own_comeback_clock`,
  `a_second_phase_two_wipe_rearms_the_eye_respawn` (`:3327+`).
  Residual (content-unfixable, engine limitation): if the raid idles past the boss corpse-decay
  window (~1 h) before the phase-2 wipe, the Eye's corpse has been parked off-map in
  `despawned_creatures` and `MapEffect::RespawnCreature` no-ops (world.rs `respawn_creature`
  requires the entity in-map); needs an engine-side respawn-by-guid that also services parked
  despawns. Upstream's `OnCreatureCreate` dead-Eye revive safeguard has no Rust trigger (the
  hook only fires for live placements) — same engine seam. Upstream's FAIL-arm "evade a live
  in-combat Eye / body" safety nets are unreachable redundancy here (FAIL is only ever set from
  those actors' own evade paths) and were not ported for lack of an evade `MapEffect`.

## RC-4: `reset()` dispatched before `on_evade()` — evade cleanup operates on wiped state [severity: broken-visible, general-engine]
- Category: 4; pattern: NEW (engine dispatch order).
- C++: `ScriptedAI::EnterEvadeMode` runs the script's cleanup FIRST and calls `Reset()` last.
- Rust: `world.rs:55294-55311` — `evade()` fires `AiTrigger::Reset` (→ `script.reset`, which in
  these scripts does `*self = Default::default()`) at :55297, **then** dispatches
  `script.on_evade` at :55308.
- Concrete breakages (all read `self` in `on_evade`):
  - `ViscidusAi::on_evade` (`temple_of_ahnqiraj.rs:1002-1008`) iterates `self.globs` — already
    emptied by reset → globs leak. Worse: each leaked glob still crawls home and notifies
    `EVENT_GLOB_REACHED` (`:1116-1124`); the reset Viscidus sees `globs.is_empty()` →
    `Rejoin` → `alive_globs == 0` → `Suicide` (`:1047-1059`, `:963-982`) — after a wipe in the
    shatter phase, **Viscidus kills himself out of combat and `just_died` marks the encounter
    DONE** with a lootable corpse.
  - `OuroAi::on_evade` (`:1800-1806`) iterates `self.mounds` — emptied → the five Dirt Mounds
    (permanent summons, Quake/Dream-Fog pulsers) leak forever.
  - `CthunBodyAi` — `self.stomach` emptied before any force-eject could run; players wiped
    while digesting are never ported out (C++ evade ports them out, boss_cthun.cpp:311-317).
- Triage: **general-engine** — swap the order in `evade()` (cleanup before reset, matching
  upstream), then re-check every instance's `on_evade` for double-cleanup assumptions. This
  will bite any future script the same way.
- Resolution: the dispatch order is inverted. `evade_inner` in `crates/world-core/src/world.rs` now runs `self.dispatch_script(creature, |script, ctx| script.on_evade(ctx))` — then the instance evade hook, the creature-linking fan-out, `group_evade` and `script_group_evade` — and only reaches `self.ai_trigger(creature, ai::AiTrigger::Reset, None, ..)` at the end, matching the tail of `CreatureAI::EnterEvadeMode` (CreatureAI.cpp:66-71: `UnitAI::EnterEvadeMode(); ResetTimersOnEvade(); Reset();`), where a boss override's own cleanup runs before the base call. `ViscidusAi::on_evade` and every other script that reads state stored in `self` during evade now sees the fight's state instead of a freshly-defaulted struct.

## RC-5: script-side invisibility never cleared on evade [severity: broken-visible (wipe-timing conditional)]
- Category: 4; pattern: NEW (engine — non-aura state outliving the fight).
- C++: Viscidus/Ouro use invisibility AURAS (`SPELL_INVIS_SELF 25905`, submerge auras), removed
  by `RemoveAllAurasOnEvade` automatically.
- Rust: `ScriptCtx::set_invisible` flips a raw `creature.invisible` flag (world.rs:49675-49686)
  that is set nowhere else and cleared on neither evade nor script reset. A wipe while Ouro is
  burrowed (`OuroAi` reset does not call `set_invisible(false)`; the pending `emerge_ms` is
  lost with `*self = default`) or while Viscidus is exploded leaves the boss **permanently
  invisible** but aggro-able.
- Triage: general-engine (clear `creature.invisible` in the evade path alongside the
  combat-scripted toggles at world.rs:56763-56766) or content-specific (`set_invisible(false)`
  in both `reset()`s). Engine fix preferred — same hazard for every user of the flag.
- Resolution: script-side invisibility is a raw creature flag in this port, not an aura, so the aura-removal step of an evade could never clear it. `evade_inner` in `crates/world-core/src/world.rs` calls `self.creature_invisible(creature, false)` at its head, before the evade event fan-out and the script cleanup — the port's stand-in for upstream modelling the state as `SPELL_INVIS_SELF`, which `UnitAI::EnterEvadeMode` -> `RemoveAllAurasOnEvade` strips. A boss burrowed or shattered at wipe time (Ouro submerged, Viscidus) no longer stays permanently invisible yet aggro-able.

## RC-6: Bug Trio wipe bookkeeping missing [severity: broken-subtle]
- Category: 4; pattern: new.
- C++: `temple_of_ahnqiraj.cpp:237-282` — `IN_PROGRESS` resets `m_uiBugTrioDeathCount = 0`;
  FAIL despawns Vem/Yauj, evades/respawns Kri, and despawns the death-ability spawns
  (poison clouds/broods); the linking rows (15543/15544 → master 15511, flag 1167 incl.
  respawn-on-evade) bring the despawned pair back when Kri evades/respawns.
- Rust: `temple_of_ahnqiraj.rs:2572-2590` — `bug_deaths` is **never reset**, so after a wipe
  with one bug consumed, the next attempt's first consume raises the count to 2 and drops the
  last bug's death prevention a kill early. A consumed bug despawns on the 7-day DB clock; the
  linking respawn only fires from the *master* (Kri) evading — if **Kri** was the consumed one,
  the trio stays incomplete for the lockout. No poison-cloud cleanup on FAIL.
- Triage: content-specific — reset `bug_deaths` on `IN_PROGRESS`, add the FAIL arm
  (despawn survivors' spawns + respawn consumed bugs via stored guids).
- Resolution: FIXED (2026-07-02), one residual — the `TYPE_BUG_TRIO` arm
  (`temple_of_ahnqiraj.rs:2823-2871`) now resets `bug_deaths = 0` on IN_PROGRESS and ports the
  FAIL dance behind upstream's already-FAIL guard: the tracked death-ability spawns
  (`bug_trio_spawns`, filled by `on_creature_create` for `NPC_POISON_CLOUD` 15933 and
  `NPC_YAUJ_BROOD` 15621) are `ForcedDespawnCreature`d and the three bugs get
  `MapEffect::RespawnCreature`. Upstream's shape (despawn Vem/Yauj, evade/respawn Kri, the
  linking rows 15543/15544→15511 flag 1167 bringing the pair home) is collapsed to its net
  observable — all three fresh at their spawns — because FAIL only ever fires from a bug's own
  evade (every live bug is already evading; there is no evade `MapEffect`), and a Rust
  `ForcedDespawn` would park the survivors on their 7-day clock with no linked comeback
  (`force_linked_respawn` only services corpses with a scheduled respawn). Broods ride the
  instance sweep instead of upstream's `SPELL_DESPAWN_BROOD` (25792) home-cast — same
  observable. Tests: `a_fresh_pull_resets_the_bug_death_count`,
  `a_bug_trio_wipe_sweeps_spawns_and_restores_the_trio_once`.
  Residual (engine seam, same as RC-3's): a *consumed* bug has been despawned
  (`despawn_creature_after`) and parked off-map in `despawned_creatures`, where
  `MapEffect::RespawnCreature` no-ops — so a wipe with a consumed bug still leaves that bug on
  its 7-day DB clock until the engine grows a respawn-by-guid that services parked despawns.
  The `RespawnCreature` effects are already queued for all three, so fixing the seam heals this
  with no content change. **RESOLVED 2026-07-02 (engine, rode the G-6 dispatch as the creature
  half of the same raise seam, on main uncommitted): `respawn_creature` now raises a
  force-despawned creature parked in `despawned_creatures` by pulling its return clock forward
  (world.rs:36558-36568, = `Creature::Respawn` on a despawned creature) — the already-queued
  `MapEffect::RespawnCreature` effects heal the consumed bug (and RC-3's parked Eye) with no
  content change, exactly as predicted.**

## RC-7: AQ40 areatrigger scripts (4047 Twins intro, 4052 Sartura) unhandled [severity: broken-subtle]
- Category: 3/4; pattern: new.
- C++: `temple_of_ahnqiraj.cpp:110-128, 441-453` — trigger 4047 starts the Twin Emperors intro
  (Masters Eye 15963 faces the player, 8-step dialogue, twins kneel → stand,
  `TYPE_TWINS_INTRO` slot 9 saved); 4052 force-engages Sartura when players enter her room.
- Rust: `scripted_areatrigger` rows exist for both (scriptname `at_temple_ahnqiraj`), the engine
  routes every trigger to `MapScript::on_area_trigger` (world.rs:71131-71143), but
  `InstanceTempleOfAhnqiraj` implements no `on_area_trigger`, and there is no registry handler
  (grep for 4047/4052/15963: only a tanaris coordinate matches). Twins spawn standing (the
  kneel pose from `OnCreatureCreate:151-155` is also absent). Sartura never pre-engages.
- Triage: content-specific — Naxx's Faerlina intro (`naxxramas.rs:4174-4184` + DialogueHelper)
  is the exact template.
- Resolution: FIXED (2026-07-02), one residual — `InstanceTempleOfAhnqiraj::on_area_trigger`
  (`temple_of_ahnqiraj.rs:2970-2999`) now handles both triggers. **4052**: gated on
  `TYPE_SARTURA` NOT_STARTED/FAIL, it notifies the stored Sartura
  (`EVENT_SARTURA_ENGAGE`, `:213`) and `SarturaAi::on_notify` (`:254-261`) runs
  `set_in_combat_with_zone()` — upstream's `SetInCombatWithZone`. **4047**: gated on
  `TYPE_TWINS_INTRO == NOT_STARTED`, it sets IN_PROGRESS and starts the ported `aIntroDialogue`
  (`TWINS_INTRO_DIALOGUE`, `:2626-2666`, on the crate's `DialogueHelper`), pumped from
  `MapScript::update` and played by `handle_dialogue_step` (`:2756-2806`): the Masters Eye's
  broadcast emote 11700 + its 6 s `ForcedDespawn`, the silent stand marker raising both
  Emperors (`SetCreatureStandState`), the six alternating Vek'lor/Vek'nilash `script_texts`
  lines on upstream's 2/6/6/8/3/3/1 s timers, and `SetData(TYPE_TWINS_INTRO, DONE)` on the
  last — saved in slot 9 so the cinematic plays once per instance life span. The bundled kneel
  pose is in too: `on_creature_create` kneels a spawning Emperor while `TYPE_TWINS_INTRO !=
  DONE` (`:2913-2929`, upstream `OnCreatureCreate`). Tests:
  `crossing_sarturas_threshold_engages_her_until_she_is_beaten`,
  `twins_spawn_kneeling_until_the_intro_is_done`,
  `the_twins_intro_plays_once_from_the_areatrigger`.
  Residual (engine seam): upstream's `eye->SetFacingToObject(player)` is inexpressible —
  `MapScript::on_area_trigger` carries only the trigger id, not the crossing player's guid
  (`MapEffect::SetCreatureFacingTo` exists but has no player target to aim at); needs a
  player-aware areatrigger hook.

# Findings — Naxxramas (map 533)

## RC-9: Kel'Thuzad's phase-1 gauntlet free-runs from map load [severity: broken-visible, CRITICAL]
- Category: 4 (+3: the missing areatrigger gate); pattern: NEW — combat logic ungated.
- C++: phase 1 starts only when the instance applies `SPELL_CHANNEL_VISUAL 29423`
  (`naxxramas.cpp:645-654`), which happens when a player crosses `AREATRIGGER_KELTHUZAD 4112`
  (`naxxramas.cpp:1097-1101`); each 1 s tick also force-evades if no player is left alive
  (`boss_kelthuzad.cpp:200-242`).
- Rust: `naxxramas.rs:3104-3114` — `update` in `KtPhase::Channel` ticks unconditionally (no
  victim guard, deliberate for the channel), and `update` is dispatched from spawn. Result:
  the summon schedules start at instance load (first periodic at tick 7), waves pour into an
  empty room, and at tick 325 `start_combat()` strips his immunity/uninteractable flags —
  when the raid finally arrives, **KT stands attackable with phase 1 already consumed**.
  `InstanceNaxxramas::on_area_trigger` handles only 4115 (Faerlina); 4112 is not referenced
  anywhere in the Rust tree. KT 15990 is a DB spawn with `boss_kelthuzad` bound.
- Suggested fix: add a `started` latch set from an `on_area_trigger(4112)` →
  `set_data(TYPE_KELTHUZAD, IN_PROGRESS)` → notify path; tick the channel only after it, and
  evade (reset the latch) when `players_within` is empty, mirroring the per-tick check.
- Resolution: FIXED (2026-07-02) in `crates/content/src/eastern_kingdoms/naxxramas.rs` only.
  `KtPhase::Idle` is now the spawn/default state and `update` is parked until the instance's
  start notify (naxxramas.rs:2904-2911, 3163-3167); `InstanceNaxxramas::on_area_trigger`
  handles `AREATRIGGER_KELTHUZAD 4112` (NOT_STARTED/FAIL → `set_data(TYPE_KELTHUZAD,
  IN_PROGRESS)`, naxxramas.rs:4253-4264) and the `TYPE_KELTHUZAD` IN_PROGRESS arm pushes
  `MapEffect::NotifyCreature(EVENT_KELTHUZAD_CHANNEL)` at the stored KT guid
  (naxxramas.rs:4186-4199, mirroring the upstream `SPELL_CHANNEL_VISUAL` cast); KT's
  `on_notify` (naxxramas.rs:3139-3146) latches Idle→Channel exactly once and speaks
  SAY_SUMMON_MINIONS there (moved out of `aggro`, matching upstream's `SpellHit`). Each 1 s
  channel tick force-evades when no player in the map is alive
  (`players_within_guids(f32::MAX)` + `unit_alive`, the `GetPlayerInMap(true, false)` check) —
  the evade cleanup (summon-aura strip, FAIL, despawn, back to Idle) runs inline because
  `enter_evade` cannot re-enter the in-flight script (naxxramas.rs:2990-3020).
  `restore_state` (naxxramas.rs:4289-4300) now reloads IN_PROGRESS slots as NOT_STARTED
  (upstream `Load`), so the gate re-arms after a restart (engine persists on every
  `set_data`). Regression tests: `kelthuzads_gauntlet_waits_for_the_chamber_areatrigger`,
  `a_repeat_kelthuzad_trigger_is_inert_until_a_wipe_rearms_it`,
  `kelthuzad_ai_latches_the_gauntlet_open_exactly_once`,
  `a_restart_reloads_an_in_progress_slot_as_not_started`. No engine change needed — the
  engine already routes every DBC areatrigger to `MapScript::on_area_trigger` with the
  alive-player gate (world.rs:71130-71143).

## RC-10: Gluth's Zombie-Chow conveyor runs out of combat [severity: broken-visible]
- Category: 4; pattern: NEW — combat logic ungated.
- C++: `boss_gluth.cpp:108-136` — the chow-summoning auras go onto the three world triggers
  **on Aggro** and are removed on evade/death.
- Rust: `naxxramas.rs:1167-1182` — the 6 s `chow_summon_ms` block sits **before** the
  `victim().is_none()` return, so chows spawn forever from map load, shamble to Gluth
  (`ZombieChowAi` walks at spawn), notify `EVENT_CHOW_REACHED`, "heal" him and despawn — an
  endless conveyor in an idle instance. Secondary: Rust chows are `REACT_PASSIVE` from spawn
  and never fight the raid, where upstream chows are combat adds (`SetInCombatWithZone`,
  `OnCreatureRespawn naxxramas.cpp:393-408`) that only march on Gluth under the periodic
  call/search spells — net devour pressure is similar, but the raid is never threatened by
  them. (Upstream's Decimate dbscript event 10495 — emote 12348 + cast 28404, commands 0/15,
  both implemented — is unreachable because Rust hand-rolls Decimate; fold the emote in.)
- Triage: content-specific — move the summon block behind the victim guard (arm it on aggro,
  clear on evade), optionally make chows aggressive until devour-called.
- **Resolution (FIXED, 2026-07-02)**: the conveyor is combat-gated — the summon block sits
  behind the `victim().is_none()` return (naxxramas.rs:1247-1263), spawning one chow per
  trigger point (the three `GLUTH_WORLD_TRIGGER_ZOMBIE_CHOW` spots, coordinates per vmangos
  `aZombieSummonLoc`) every 6 s; `just_died`/`on_evade` despawn the outstanding summons
  (`StopSummoning`). Chows are combat adds: `ZombieChowAi::reset` → `set_in_combat_with_zone`
  (upstream `OnCreatureRespawn`), corpse fades 2 s after death (`OnCreatureDeath`); the
  scripted death-walk + `EVENT_CHOW_REACHED` notify are gone. Gluth owns the devour chain
  (naxxramas.rs:1180-1314): a 3 s search (28236's 15 yd) emotes 12242 and eats the spotted
  chow 1.5 s later (kill + 5% heal — `ReceiveAIEvent`/`GLUTH_CHOW_DELAY`), a 3 s call glues
  chows within 29682's 8 yd to him, and Decimate marches every chow passive at Gluth
  (`DoHandleEvent` `EVENT_ID_DECIMATE`) and 7 s later folds in dbscript event 10495: emote
  12348 + 28404's bare instakill of chows within 10 yd. Residual nuance: the Decimate march
  skips the per-chow `DoResetThreat` (no foreign-threat-wipe verb); passivity + the point move
  dominate. No in-process test (the Gluth AI is ctx-driven; the module's test harness covers
  the instance layer only).

## RC-11: wing-clear choreography missing — Four Horsemen chest, eye ramps, hub portals, KT taunts [severity: broken-visible]
- Category: 1/2 (doors + summon GOs); pattern: new.
- C++: on each wing-end DONE (`naxxramas.cpp:445-452, 477-484, 561-569, 625-632`):
  `DoUseDoorOrButton` the wing's EYE_RAMP + EYE_BOSS GOs, `DoRespawnGameObject(<wing PORTAL>,
  30min)` + clear `GO_FLAG_NO_INTERACT`, arm the 5 s Kel'Thuzad wing-taunt
  (`DoTaunt`, :881-913), and for the Horsemen additionally
  `DoRespawnGameObject(GO_CHEST_HORSEMEN_NORM 181366, 30min)` — **the Four Horsemen loot
  chest**.
- Rust: `InstanceNaxxramas::set_data` opens only the wing doors; none of the above exists
  (grep 181366/181575/181212/12984: absent). All the GOs are DB-spawned on 533.
- Reachability: Horsemen award their loot through that chest — killing the wing yields
  **no loot** unless the chest happens to spawn by default (its DB row exists; upstream relies
  on despawned-until-respawned semantics — verify its spawntimesecs, then wire the respawn).
- Triage: content-specific; needs a `MapEffect` for "respawn GO + clear NO_INTERACT" if not
  already available (check `MapEffect` variants — Use/hold/wreck exist; respawn may need adding).
- Resolution: FIXED (the expressible whole) — `InstanceNaxxramas::wing_cleared`
  (naxxramas.rs:4346) fires on each wing-end DONE from the `TYPE_MAEXXNA` / `TYPE_LOATHEB` /
  `TYPE_FOUR_HORSEMEN` / `TYPE_THADDIUS` `set_data` arms: `UseDoorOrButton` on the wing's
  EYE_RAMP + EYE_BOSS, `MapEffect::RespawnGameObject` on its hub portal, and the 5 s
  `taunt_ms` arming `do_taunt` (naxxramas.rs:4356 — KT's 12984-12987 line keyed on the
  cleared-wing count, silent once `TYPE_KELTHUZAD` is DONE, via `MonsterBroadcastText`).
  The fourth Horseman additionally queues `RespawnGameObject { 181366 }` (the loot chest;
  naxxramas.rs:4564). Tests: `a_wing_end_kill_opens_the_eyes_respawns_the_portal_and_taunts`,
  `kelthuzads_taunt_scales_with_cleared_wings_and_stops_once_he_is_done`,
  `the_fourth_horseman_respawns_the_loot_chest`.
  Residual (engine seam, same G-6 coupling as MC's Cache in RA-10): (a) the chest
  (spawntimesecs −604800) is a negative-spawntime spawn the loader still places visible at
  load — the dormancy half lands with the engine fix, and `RespawnGameObject` only pulls a
  *pending* respawn forward; (b) `DoToggleGameObjectFlags(<PORTAL>, GO_FLAG_NO_INTERACT,
  false)` has no `MapEffect` — the portals (template flags 16) stay non-interactive until a
  GO-flag effect exists (shared-file change: a `SetGameObjectFlag`-style variant in
  `world-core/src/scripts.rs` + its `world.rs` apply arm). The portal respawns are queued
  regardless so the rest lands with the effect. Upstream's ambient 30-40 min Horsemen idle
  taunt (`m_horsemenTauntTimer`) was not part of this finding and remains unported.
  **Residual (a) RESOLVED 2026-07-02 (engine G-6, on main uncommitted):** the Horsemen chest
  181366 parks dormant at load (`go_spawn_starts_dormant`, world.rs:31927-31942) and the queued
  `RespawnGameObject { 181366 }` now raises it via `raise_gameobject_spawn` (world.rs:73392 /
  :33309) — absent until the fourth Horseman falls, then up for its `-spawntimesecs` (7 days vs
  upstream's 30 min, the usual uptime divergence), re-raisable after looting.
  **Residual (b) RESOLVED 2026-07-02 (consumer of engine 4c9a6f29, on main uncommitted):**
  `wing_cleared` (naxxramas.rs:4349) now queues `MapEffect::SetGameObjectFlag { <PORTAL>,
  GO_FLAG_NO_INTERACT, on: false }` right behind the portal's `RespawnGameObject`, matching
  upstream's `DoRespawnGameObject` + `DoToggleGameObjectFlags(GO_FLAG_NO_INTERACT, false)`
  pair on every wing-clear arm; the reload half lands in `on_object_create` (see RC-13).
  Tests: `a_wing_end_kill_opens_the_eyes_respawns_the_portal_and_taunts`,
  `the_fourth_horseman_respawns_the_loot_chest` pin the flag clear.

## RC-12: Frostwyrm Lair teleporter not gated on the four wing-ends [severity: broken-subtle]
- Category: 3 (areatrigger gate); pattern: new.
- C++: `naxxramas.cpp:1123-1129` — `AREATRIGGER_FROSTWYRM_TELE 4156` returns `true` (blocks the
  DB teleport) unless Thaddius, Loatheb, Maexxna AND Four Horsemen are DONE.
- Rust: 4156 is a plain `areatrigger_teleport` row (condition_id 0) and
  `MapScript::on_area_trigger` has no veto channel — any raider can ride the central teleporter
  straight to Sapphiron/Kel'Thuzad with zero wings cleared. (This also *is* the "Sapphiron
  requires all four wing ends" gating from the brief — Sapphiron's spawn itself is GO-driven,
  the gate lives on this teleport.)
- Triage: general-engine (small): let the map script answer area-trigger teleports (a
  `veto_area_trigger_teleport(trigger) -> bool` or a bool return on `on_area_trigger`), then
  one content arm. Naxx entry attunement itself is NOT modelled in data upstream either
  (4055/4156 condition_id = 0) — not a finding.
- Resolution: verified independently 2026-08-03 (the block above is the fixer's own record). The veto channel exists — `MapScript::veto_area_trigger_teleport` in `crates/world-core/src/scripts.rs`, consulted in the areatrigger-teleport path of `crates/world-core/src/world.rs` ahead of the condition gate, returning silently like the upstream `pAreaTrigger` — and `InstanceNaxxramas::veto_area_trigger_teleport` in `crates/content/src/eastern_kingdoms/naxxramas.rs` blocks `AREATRIGGER_FROSTWYRM_TELE` while any of TYPE_THADDIUS / TYPE_LOATHEB / TYPE_MAEXXNA / TYPE_FOUR_HORSEMEN is not DONE. Constants checked by number: `AREATRIGGER_FROSTWYRM_TELE = 4156` (naxxramas.h:184) and the same four-slot conjunction returning true at naxxramas.cpp:1123-1129. Pinned by `the_frostwyrm_teleporter_stays_shut_until_all_four_wings_fall` (green 2026-08-03), which also asserts the gate never fires for `AREATRIGGER_KELTHUZAD` (4112). Residual: the port skips the veto for GMs, where upstream's script hook runs ahead of the GM lock bypass.

## RC-13: doors not re-derived after a server restart (ledger claims they are) [severity: broken-visible (restart path)]
- Category: 1; pattern: new; also a ledger discrepancy.
- C++: `naxxramas.cpp:215-346` `OnObjectCreate` sets every progress door/gate/ramp/portal to
  its saved-slot state on map re-creation.
- Rust: neither `InstanceNaxxramas` nor `InstanceTempleOfAhnqiraj` implements
  `on_object_create` (other raids do — blackwing_lair.rs, onyxias_lair.rs, ...), yet
  UPSTREAM_SYNC.md's instancing row states "doors derive their state from the loaded slots via
  `on_object_create` … Implemented for all seven ported saved raids [… AQ40 … Naxxramas]".
  After a restart mid-lockout, every previously-opened Naxx door spawns closed (Anub gate,
  Faerlina door, Noth exit, Heigan hallway, Gothik exit, Horsemen door, KT waterfall) and the
  raid is walled off from its own progress.
- Triage: content-specific (implement the hook in both instances) + fix the ledger sentence.
- Resolution: FIXED (Naxxramas; AQ40 was fixed separately by 450717bb this session) —
  `InstanceNaxxramas::on_object_create` (naxxramas.rs:4736) re-derives every progress object
  from the restored slots as it (re)loads, mirroring upstream `OnObjectCreate`: Anub gate,
  Faerlina/Maexxna-outer doors, Noth exit + Heigan entry, Heigan hallway, Gothik exit +
  Horsemen door, Patchwerk exit, Gluth exit + Thaddius door, KT waterfall, and all four wings'
  EYE_RAMP/EYE_BOSS pairs open (`SetDoorOpen { open: true }`) per their DONE slot; the two
  Tesla visuals (181477/181478) switch off (`open: false` = `GO_STATE_READY`) when Thaddius is
  DONE. Test: `restored_slots_rederive_the_doors_on_object_create`. With this, the
  UPSTREAM_SYNC.md instancing-row claim ("Implemented for all seven ported saved raids")
  becomes accurate — no ledger edit needed (out of this dispatch's file scope anyway).
  Residuals (no `MapEffect`): the DONE portals' `GO_FLAG_NO_INTERACT` clear (see RC-11) and
  the `GO_KELTHUZAD_TRIGGER` despawn (`SetLootState(GO_JUST_DEACTIVATED)`) when
  `TYPE_KELTHUZAD != NOT_STARTED` — the trigger visual merely stays in its unfired READY
  state instead of vanishing.
  **Residuals RESOLVED 2026-07-02 (consumers of engine 4c9a6f29, on main uncommitted):**
  `on_object_create` (naxxramas.rs:4741) now re-derives both — a DONE wing's hub portal
  sheds `GO_FLAG_NO_INTERACT` via `SetGameObjectFlag` (naxxramas.rs:4778, upstream's
  `GO_*_PORTAL` `RemoveFlag` arms) and a started `TYPE_KELTHUZAD` slot sweeps the reloading
  trigger via `DespawnGameObject` (naxxramas.rs:4800, upstream's `SetLootState(
  GO_JUST_DEACTIVATED)`). One deliberate delta: the trigger arm exempts FAIL, because this
  engine fires `on_object_create` on *every* placement (`place_gameobject` runs for load,
  respawn, and event spawns alike) — upstream's hook runs once per map session, so a literal
  `!= NOT_STARTED` here would despawn the object again the instant the KT FAIL arm's own
  respawn re-places it. FAIL is never in a fresh save's slots (only DONE / Sapphiron's
  SPECIAL persist), so the reload behaviour is identical. Tests:
  `restored_slots_rederive_the_doors_on_object_create` (portal halves),
  `a_started_kelthuzad_slot_sweeps_the_reloading_trigger` (DONE sweep + virgin/FAIL exempt).

## RC-14: Sapphiron lost to a restart after the birth GO is lit [severity: broken-visible (restart path)]
- Category: 2 (summon GO) + saved-raid persistence; pattern: new.
- C++: `naxxramas.cpp:124-135` `OnPlayerEnter` re-summons Sapphiron whenever the saved slot is
  SPECIAL and he is absent (explicitly "only used to summon Sapphiron in case of server
  reload"); SPECIAL is deliberately persisted (:690).
- Rust: the engine persists on every `set_data` (world.rs:73504-73537) so SPECIAL survives the
  restart, `restore_state` restores it — and then nothing re-summons him: the spawn timer is
  not part of the persisted state, `on_player_enter` is unimplemented, and `SapphironBirth`
  (`naxxramas.rs:1601-1610`) returns inert for any state ≠ NOT_STARTED. Sapphiron (not a DB
  spawn) is unobtainable for the rest of the lockout, which also blocks KT's waterfall door.
- Triage: content-specific — implement `on_player_enter` (slot == SPECIAL && no stored
  Sapphiron guid alive → queue the summon effect).
- Resolution: FIXED — `InstanceNaxxramas::on_player_enter` (naxxramas.rs:4779) queues
  `summon_sapphiron()` (the same `SummonCreatureAt` at `sapphironPositions`, manual-despawn,
  shared with the 22 s hatch path in `update`) when the restored `TYPE_SAPPHIRON` slot is
  SPECIAL and he is absent. Absence = upstream's `GetSingleCreatureFromStorage` check restated
  across the queued-effect seam: `!bosses.contains_key(NPC_SAPPHIRON)` plus a
  `sapphiron_summoned` latch (set when either path queues him, since the guid only lands in
  `bosses` once the summon materialises) plus `sapphiron_spawn_timer == 0`.
  Tests: `a_restored_special_slot_resummons_sapphiron_on_player_enter`,
  `a_player_entering_mid_hatch_or_with_sapphiron_up_summons_nothing`.
  Suspected upstream bug (guarded, not replicated): upstream's `OnPlayerEnter` does not check
  `m_sapphironSpawnTimer`, so a player entering during the 22 s hatch window would summon a
  second Sapphiron (the timer summons another at expiry). Our `sapphiron_spawn_timer != 0`
  guard closes that race — behaviour-preserving in every non-racy path, and required here
  because our effect queue widens the window upstream closes synchronously.
  Resolution: not replicated, and now filed in `docs/porting/UPSTREAM_BUGS.md` (A raider entering
  during the hatch summons a second Sapphiron); pinned by
  `a_player_entering_mid_hatch_or_with_sapphiron_up_summons_nothing`.
  Shared upstream quirk (kept bug-for-bug): a restart after a Sapphiron *wipe* (slot FAIL,
  persisted by a later save) re-summons nothing in upstream either — `OnPlayerEnter` only
  fires on SPECIAL; the birth object stays inert (`GOUse` requires NOT_STARTED). Both
  codebases lose him for that lockout on this exact path.
  Resolution: no longer kept. A FAIL slot is only written by Sapphiron's own evade, after he
  hatched, so `on_player_enter` now re-summons him for a restored FAIL as for SPECIAL
  (`a_restored_failed_slot_resummons_sapphiron_on_player_enter`). Upstream bug filed in
  `docs/porting/UPSTREAM_BUGS.md` (A reload after a Sapphiron wipe loses Sapphiron).

## RC-15: Sapphiron air phase has no ice-block shelter for the un-encased [severity: broken-visible]
- Category: 4; pattern: new (documented approximation whose gameplay is the fight's core).
- C++: `boss_sapphiron.cpp` — Icebolt (28522) encases up to five targets, granting them
  `SPELL_ICEBOLT_IMMUNITY 31800` and spawning physical ice-block GOs; the *rest of the raid
  survives Frost Breath (28524 → 29318) by standing in the blocks' line-of-sight shadow*
  (core GO-collision LoS), and 30132 despawns the blocks after the breath.
- Rust: `naxxramas.rs:1504-1533` grants 31800 to the five encased only; no block GO, no LoS
  shelter — as modelled, everyone else eats the breath (or, if the 28524→29318 trigger chain
  is not resolved by the spell engine, nobody does — either direction diverges).
- Triage: live-verify first (does 28524 resolve to raid damage?), then judgment call: faithful
  needs dynamic-GO LoS in spell targeting (big engine arc) vs. a scripted stand-in (extend the
  immunity to players within N yd of an encased target during the breath).
- Note: the module doc's "as the script intends" claim holds for the encased five; the shelter
  half is genuinely absent.
- Status 2026-08-02: **CONFIRMED, and the report's open question is answered — the breath lands and it
  is lethal.** `spell_template` 28524 Frost Breath is `effect1 = 2` school damage with
  `effectbasepoints1 = 74999` (75,000), targetA 22 `TARGET_LOCATION_CASTER_SRC`, targetB 15
  `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`, `effectradiusindex1 = 22` — and reading
  `data/dbc/SpellRadius.dbc` directly, **index 22 is 200.0 yd**. 31800 is `aura 39 SCHOOL_IMMUNITY`
  with misc 127 (all seven schools). So today exactly the five encased players survive and the rest of
  the raid eats 75,000 frost. Unsurvivable as filed.
- **This is an ENGINE arc, not content, and it is a maintainer decision.** Upstream's shelter is
  `PeriodicIceBolt` swapping the periodic trigger to 28535 `Summon Ice Block`
  (`effect1 = 76 TRANS_DOOR, misc 181247`), and the block GO occludes AoE gathering through
  `Map::IsInLineOfSight` = `VMapManager::isInLineOfSight(...) && m_dyn_tree.isInLineOfSight(...)`
  (`Map.cpp:2815-2819`) — the **dynamic** GO-model tree. This port's `los_cache.rs` documents LoS as a
  pure function of two points over **loaded static geometry**; there is no GO model tree anywhere in the
  nav stack. A faithful fix is dynamic-GO collision LoS spanning `nav`/`nav-query`, `world.rs` and
  `spells.rs`.
  The report's own suggested "scripted stand-in — extend immunity to players within N yd of an encased
  target" is an INTENTIONAL DIVERGENCE and therefore not a fixer's call; it would need an
  `M4I_AUDIT.md` entry. Recommend re-filing the engine arc as its own ticket rather than leaving it
  under a dungeon audit.
- Resolution: fixed the faithful way (a) — dynamic game-object collision line of sight, ported
  whole. `Map::IsInLineOfSight` is now `static && dynamic` (`crates/nav/src/backend_rust.rs:411`),
  the AoE gather line-of-sight filters every candidate before the `MaxAffectedTargets` truncation
  exactly where `Spell::CheckTarget` runs (`world.rs:26532`, and the script-AoE gather at `:26285`),
  and `PeriodicIceBolt` is bound to 28522 so each encasement raises GO 181247 whose model occludes
  (`content/src/eastern_kingdoms/naxxramas.rs:1773`). No `M4I_AUDIT.md` divergence entry was needed,
  which is the whole reason (a) was chosen over the scripted stand-in: (b) would have required a
  maintainer's decision, (a) only work.
- Four of this finding's premises were wrong, and each was re-derived before building:
  (1) **28535 is not `TRANS_DOOR`.** `SpellEffects.cpp:137` — 76 is `SPELL_EFFECT_SUMMON_OBJECT_WILD`;
  `TRANS_DOOR` is 50. `EffectSummonObjectWild` spawns at `GetClosePoint(...)`, i.e. BESIDE the encased
  raider, so 31800 — not geometry — is what reliably spares the encased five.
  (2) **`boss_sapphiron.cpp`'s script→spell comments are backwards.** The file says `// 28526` above
  `PeriodicIceBolt` and `// 28522` above `IceBolt`; `vanilla.spell_scripts` says
  `28522 → spell_sapphiron_icebolt_aura` and `28526 → spell_sapphiron_icebolt`, and the spell data
  agrees with the DB (28526 is `effect1 = 77` SCRIPT_EFFECT with no aura; 28522 is `effect3 = 6`
  APPLY_AURA / `applyauraname3 = 23` / `amplitude3 = 1000 ms`). Trusting the comments would have bound
  the script to the wrong spell and nothing would ever have ticked.
  (3) **Frost Breath is 75,000–125,000, not 75,000.** `effectdiesides1 = 50001`, `effectbasedice1 = 1`
  → `74999 + irand(1, 50001)`. The filed number is the floor.
  (4) **The dynamic-tree model occludes even under `ignoreM2Model`**, unlike the same doodad placed by
  the map: `setModelFlags` has exactly two call sites, both in `StaticMapTree::LoadMapTile`, so a model
  acquired for a game object keeps `modelFlags = 0` and `WorldModel::IntersectRay:430` never skips it.
  That is *why* the ice block occludes at all.
- Verified rather than assumed: the AoE gather IS line-of-sight filtered upstream
  (`SpellTargets.cpp:48` tables `[15] TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC` with `TARGET_LOS_SRC`;
  `Spell::FillUnitTargets:746` runs `CheckTarget` over every gathered unit; `CheckTarget:7039` casts
  `IsWithinLOS(src…)`), `SpellRadius.dbc` row 22 = 200.0 yd and row 28 = 50000.0 yd read directly, and
  `World\Goober\G_IceBlock.m2` carries real collision geometry (20 vertices, 36 triangles, a ~4-yard
  wide ~29-yard tall spike) — 943 collidable displays over 939 meshes extract from the client.
- RED, verified independently of the fixer by mutation (disabling the gather's line-of-sight arm):
  `an_area_cast_spares_a_target_it_cannot_see` and `an_ice_block_shelters_an_unencased_raider_from_frost_breath`
  both fail `left: 25001, right: 100000`; stubbing `dynamic_line_of_sight` to `true` fails the ice-block
  test alone, so both halves are load-bearing. 3908 tests pass (+18).
- Cost, measured (`dynamic_tree_query_cost`, release, 200-yard segments): 3.31 us for a whole 40-target
  gather at 8 placements (a Sapphiron air phase), 61.11 us at a pathological 5000. The registration
  sync is O(churn) — zero on a quiet tick — because `Map::add`/`remove`/`update_position` record the
  guid and `sync_gameobject_collision_models` drains it once per 50 ms arm, rather than hooking 29
  separate `map.remove` sites.
- **Fails open**: a nav directory with no `gameobject_models.navgo` yields an empty model store, so
  every dynamic query is clear and behaviour is exactly as before this change — the reference's own
  state when `GameObjectModels.dtree` is absent. An existing `data/` therefore needs the artifact
  built once before this is live; until then there is no regression.
- Two follow-ups named rather than half-built, and filed as `RC-20` / `RC-21` below: the extractor
  skips a map whose `rnav/<map>/` is already populated, so an already-built `data/` never gains the
  artifact; and 30132 `DespawnIceBlock` needs `SPELL_EFFECT_ACTIVATE_OBJECT` (86) with
  `GameObjectActions::DESPAWN`, which this port implements only as a trap-fissure special case —
  meanwhile the blocks self-despawn on 28535's own 22 s duration.

## RC-20: an already-built `data/` never gains the game-object collision artifact [severity: minor]
- Category: 4; pattern: new (fallout of RC-15's fix, named by it rather than left silent).
- Rust: `crates/nav/src/backend_rust.rs:1531` `build_nav_data` writes
  `data/nav/gameobject_models.navgo`, but `tools/extractor`'s `build_nav` skips a map whose
  `rnav/<map>/` is already populated *before* calling it — so an existing `data/` keeps an empty
  dynamic tree and RC-15's shelter silently does nothing. Fails open (no regression), but the fix
  is not live until the artifact exists.
- Fix: give the artifact its own extractor path, so building it does not require deleting a map's
  `rnav/` and re-running the whole nav build.
- Resolution: fixed — `extractor gameobject-models --client <client> --out <data>` produces the
  artifact against a populated data root, reading nothing under `rnav/` and rebuilding no tile.
  `build_gameobject_models` is now `pub` on `crates/nav` and takes an explicit `ModelArtifact` mode:
  `KeepExisting` for the per-map nav build (so a 40-map run pays once) and `Regenerate` for the
  dedicated pass. `all` runs it unconditionally, ahead of `build_nav`.
- Premise CONFIRMED by reading `tools/extractor/src/main.rs`: `build_nav` returns on a populated
  `rnav/<map>/` **before** reaching `nav::build_nav_data`, and the multi-map path filters the same way
  into `todo`, so `build_gameobject_models` was reachable only from inside a map build that never ran.
- The always-overwrite choice is upstream's, not a convenience: `vmapexport.cpp:542` calls
  `ExtractGameobjectModels()` from `main` as a whole binary invocation of its own, independent of any
  map, and both `gameobject_extract.cpp:58` and `TileAssembler::exportGameobjectModels`
  (`TileAssembler.cpp:332`) open their destination `"wb"` on every run. Expressed as a named
  `ModelArtifact::Regenerate` rather than a bare bool so the call site reads.
- RED, against unfixed code: `error: unrecognized subcommand 'gameobject-models'` → both new tests
  fail at `tools/extractor/tests/gameobject_models.rs:122`. They are not parse-level stubs — each
  builds a real fixture client (an `ArchiveBuilder` `dbc.MPQ` holding a `GameObjectDisplayInfo.dbc`
  and a hand-assembled classic `MD20` M2 with one collision triangle) plus a data root with a
  populated `nav/rnav/Azeroth/32_48.navtile`, drives `CARGO_BIN_EXE_extractor` end to end, then
  asserts `display_count() == 1`, that the mesh carries the M2's single triangle, and that the
  pre-existing navtile is **byte-identical** afterwards. 3910 tests (+2).
- `extractor nav`'s incremental skip is deliberately unchanged: an already-built map still skips
  before its model pass. The finding asked for a separate path, not a changed rebuild contract.
- Operator step for an existing `data/`, which is what makes `RC-15` live:
  `cargo run --release -p extractor -- gameobject-models --client <wow-1.12.1> --out <data>`.

## RC-21: `SPELL_EFFECT_ACTIVATE_OBJECT` (86) is a trap-fissure special case, not an effect [severity: broken-subtle]
- Category: 4; pattern: new.
- C++: `SpellEffects.cpp` `Spell::EffectActivateObject` dispatches `EffectMiscValue` through
  `GameObjectActions` — `DESPAWN` (15) among them. Sapphiron's 30132 `DespawnIceBlock` uses it
  (`effect1 = 86`, `effectmiscvalue1 = 15`, `effectradiusindex1 = 22`), and 28524 Frost Breath's
  `effect3 = 64` triggers 30132, so upstream tears the ice blocks down as the breath lands.
- Rust: `world.rs:24075` `activate_script_target_objects` implements the effect only for trap
  fissures; a general `GameObjectActions` dispatch is absent, so 30132 does nothing and every ice
  block lingers for 28535's full 22 s duration instead of falling with the breath.
- Note: upstream's own 30132 unit gather is `TARGET_LOS_SRC`-filtered and so may not reach players
  standing next to their own blocks; port the behaviour, do not out-think it.
- Resolution: fixed — the general `GameObjectActions` dispatch is ported (`effect_activate_object`,
  `world.rs:24484`; `apply_gameobject_action`, `:24511`), replacing the trap-fissure special case.
- **This finding's MECHANISM was wrong, and porting only the arm it cited would have closed nothing.**
  I wrote it as "30132 `DespawnIceBlock` uses effect 86 … so upstream tears the ice blocks down as the
  breath lands". Verified against the live DB and the oracle: 30132's effect1 (86, misc 15) targets
  A=22 / **B=51** `TARGET_ENUM_GAMEOBJECTS_SCRIPT_AOE_AT_SRC_LOC`, and **there is no
  `spell_script_target` row for 30132 — in this database or in CMaNGOS's own `cmangos_db.sql` dump**.
  Upstream resolves no gameobject for it either; that arm is a no-op on both sides.
  The blocks actually fall through 30132's **second** effect (77 `SCRIPT_EFFECT`), whose
  `DespawnIceBlock` SpellScript (`boss_sapphiron.cpp:292`) strips 31800 and 28522 from each player and
  makes **the player** cast **28523** — which is the real effect-86 `DESPAWN`, at
  `TARGET_GAMEOBJECT_SCRIPT_NEAR_CASTER` (40), and 28523 DOES carry a `spell_script_target` row naming
  GO 181247. Confirmed by query.
- The finding's "upstream's 30132 unit gather is `TARGET_LOS_SRC`-filtered" was true but
  mis-attributed: target 51 is a GAMEOBJECT enumerator; the actual unit gather is target 15, which
  carries the same flag. Ported as-is rather than "fixed".
- The collision-tree interaction was verified rather than assumed: `maps.rs:270` pushes the guid on
  remove and `sync_gameobject_collision_models` drains it to `nav.remove_gameobject_model`, so a
  despawned block leaves the dynamic tree landed in `2359330e`. Pinned by the test.
- RED: `an_activate_object_despawn_tears_down_only_the_nearest_script_target_block`.
- Dead code woken: `spring_trap_object_as_area`, `use_gameobject_as`'s DOOR/BUTTON and template-use
  arms, `reset_door_or_button`, `set_door_open(alternate)` and `set_gameobject_flag` are all reachable
  from a SPELL effect for the first time. **One behaviour change worth watching:** Onyxia's Eruption
  (17731) now takes upstream's `case 17731: SendGameObjectCustomAnim` arm instead of springing its
  fissure trap. All 104 of 17731/18431's script-target objects are `type = 6` TRAP, so 18431 Bellowing
  Roar is unchanged; only 17731 moves, and it moves ONTO upstream.
- Also new: `SpellStore::with_script_targets`, a `#[cfg(test)]` seam. The harness previously had no way
  to seed `spell_script_target`, so **any test touching a script-targeted gather passed green either
  way** — worth knowing when reading older green tests in this area.
- Deliberately NOT done, filed as `RC-22`: per-slot `ACTIVATE_OBJECT` firing via
  `spell_script_target.inverseeffectmask`. Upstream runs every effect-86 slot with a different subset
  of script-target rows per slot, which is how Heigan's 30116-30119 light one fissure row per effect
  index (masks 6 / 5 / 3 in the live rows). `spells::ScriptTarget` carries no `inverseeffectmask`, so
  the pre-existing "first `ACTIVATE_OBJECT` slot only" collapse was kept — firing all three slots
  without the mask would activate the same full fissure set three times over, a regression.

## RC-22: `ACTIVATE_OBJECT` fires only its first effect slot; upstream masks script targets per slot [severity: minor]
Filed 2026-08-03 while porting `RC-21`. Named rather than half-built — implementing it wrong is a
regression, not a gap.
- C++: `Spell::EffectActivateObject` runs on EVERY effect index carrying effect 86, and each slot uses
  a different subset of the spell's `spell_script_target` rows via
  `SpellTargetEntry::CanNotHitWithSpellEffect` reading `inverseeffectmask`. That is how Heigan's
  30116-30119 light **one row of fissures per effect index** — the live rows carry masks 6 / 5 / 3.
- Rust: `spells::ScriptTarget` has no `inverseeffectmask` field, so the port collapses to the first
  `ACTIVATE_OBJECT` slot only. Pre-existing; `RC-21` preserved it deliberately.
- Difference: a multi-slot effect-86 spell activates one subset where upstream activates several
  distinct ones. Firing all slots WITHOUT the mask would be worse than the current state — it would
  activate the same full fissure set three times over.
- Fix: add `inverseeffectmask` to `ScriptTarget`, which means converting the `sqlx::query!` at
  `spells.rs:2058` to a runtime query (`cargo sqlx prepare` is banned in this repo), then fire every
  effect-86 slot against its masked subset.
- Reachability: Heigan the Unclean's fissure choreography (Naxxramas), and any other multi-slot
  effect-86 spell. Note this changes a shipped, currently untested encounter.
- Owner slice: `crates/world-core/src/spells.rs` + `crates/world-core/src/world.rs`.
- Resolution: fixed — **and this finding's headline example is a nil-diff.** Measured against the live
  DB: for Heigan's 30116-30119 the masks 6/5/3 **partition** the rows (16 + 13 + 9 = 38 for 30116), so
  upstream lights each fissure exactly once — and the port's "first slot, all rows" lit each exactly
  once too. **Heigan was never divergent.** The hazard the finding named (firing all slots without the
  mask activates the same set three times over) is real, and probe B below proves it.
- The real payload was found by measuring rather than by reading the finding: **24938 "Close Control
  Console"** carries `86 (UNLOCK, misc 6)` and `86 (CLOSE, misc 10)` over one unmasked row for GO
  **180524 "Tonk Control Console" — 30 live spawns on maps 0 and 1**. The port unlocked the console
  and **never closed it**. Confirmed by query. Of 9 live spells with more than one effect-86 slot,
  10731 and 21767 have zero `spell_script_target` rows and are inert either way.
- `ScriptTarget` gained `inverse_effect_mask` + `can_not_hit_with_spell_effect`; the loader became a
  runtime `sqlx::query_as` (no `cargo sqlx prepare`); `script_target_gameobjects` filters per slot and
  the `ACTIVATE_OBJECT` arm lost its first-slot guard. 157 of 913 rows carry a non-zero mask.
- Two REDs, the second proving the finding's own hazard: probe A (first-slot guard re-inserted) —
  *"slot 1's CLOSE resets the console"*, `left: 0, right: 1`; probe B (all slots, mask filter removed)
  — *"effect 0 may only use the rows whose inverseeffectmask omits it"*, three guids where one was
  expected.
- The new column is pinned against live data by an `#[ignore]`d DB test,
  `script_target_masks_partition_heigans_fissures` (38 rows → 16/13/9), so it cannot pass vacuously.
- Deliberately NOT done: `resolve_script_near_caster` and `spell_script_aoe_targets` still ignore the
  mask, because neither takes a per-effect slot. Live spells affected are 19250/24731 (already correct
  by accident) and 26399/28732/29379, where the effects are identical verbs so the despawned set is
  the same.

## RC-16: Faerlina's Widow's Embrace (worshipper sacrifice) missing — its "charm-blocked" excuse is stale [severity: broken-subtle]
- Category: 4; pattern: new; also a doc discrepancy.
- C++: `boss_faerlina.cpp:89-118` — `WidowEmbrace` (28732, cast by a mind-controlled
  Worshipper): suicides the caster and casts 28797 on Faerlina (strips/queues her Frenzy and
  silences the poison volley window) — the encounter's core counterplay.
- Rust: no 28732 script anywhere; the module header (naxxramas.rs:13-17) defers it because
  "charm/mind-control is unported" — but the engine now implements
  MOD_CHARM/MOD_POSSESS/AOE_CHARM (world.rs:75761-75770, auras.rs:126-137), so the blocker is
  gone and the missing piece is just the spell script + Faerlina-side handling.
- Triage: content-specific (small SpellScript + register). Update the module doc. Live-verify
  that a possessed Worshipper's bar exposes 28732 (same check applies to Razuvious's
  Understudy Taunt 29060 — the AI-side taunt reaction is ported, the possess path needs a live
  pass).
- **Resolution (FIXED, 2026-07-02)**: `WidowEmbrace` ported with upstream's exact split
  (naxxramas.rs:256-276): the `SpellScript` half suicides the caster (28748 Instakill Self,
  triggered — `OnEffectExecute` `EFFECT_INDEX_1`), the `AuraScript` half fires `on_apply` on
  Faerlina (28732's effect-0 aura, applied by the data engine off the type-1 `spell_script_target`
  row onto 15953) — she sheds 28798 Enrage and answers with the 28797 self-cast. Bound in
  lib.rs under both the spell (28_732) and aura tables; module header's stale "charm-blocked"
  deferral rewritten (naxxramas.rs:11-17). Residuals: 28797 itself is a bare serverside dummy
  (whatever cooldown/volley-delay semantics upstream hangs off it via the spell-list
  `scriptid` 23010 is data this engine's list runner does not model — the next Enrage rides
  its own 60 s list clock, as before); the possessed-Worshipper action-bar exposure of 28732
  remains the flagged live-verify. No in-process test (spell/aura scripts are ctx-driven).

## RC-17: Gothik gate-open assault — existing adds don't cross [severity: broken-subtle]
- Category: 4; pattern: new.
- C++: `naxxramas.cpp:498-510` — on `TYPE_GOTHIK SPECIAL` every live spectral-side add casts
  `SPELL_SPECTRAL_ASSAULT 28781` and every living-side add `SPELL_UNRELENTING_ASSAULT 29874`,
  flinging both armies across the opened gate.
- Rust: `naxxramas.rs:2667-2688` — the side filter is applied only to *newly summoned* adds;
  adds alive when the gate opens keep their old side's targets until natural retargeting.
- Triage: content-specific — on the SPECIAL arm, queue notifies to live wave adds (the
  instance already tracks nothing per-side; simplest is a room-scan by the three entries).
- **Resolution (FIXED, 2026-07-02)**: ported at both upstream layers. Instance: side rosters
  tracked via `on_creature_create`/`on_creature_death` (16124/25/26 unrelenting;
  16127/16148/16149/16150 spectral — `m_unrelentingSideList`/`m_spectralSideList`,
  naxxramas.rs:4581-4624), and the `TYPE_GOTHIK SPECIAL` arm queues
  `MapEffect::CreatureCastSpell` of 28781 on every listed spectral add and 29874 on every
  living add (naxxramas.rs:4325-4350; dead casters are dropped by the effect's alive guard).
  The `GothikSideAssault` spell script (naxxramas.rs:2971-2990, bound to 28_781/29_874 in
  lib.rs) gives a not-yet-fighting add `SetInCombatWithZone` + attack-closest. Boss side:
  `GothikAi::open_gates_assault` (naxxramas.rs:2769-2807) runs on the SPECIAL transition —
  every live add of the seven entries gains the opposite side's players at zero threat
  (`AddThreat`) and victimless adds charge the closest player (`HandleOpenGates`). Tests:
  `gothiks_gate_open_casts_the_side_assaults_on_both_armies`,
  `a_slain_gothik_add_leaves_the_assault_roster`.

## RC-18: Kel'Thuzad's Guardian shackle watchdog missing [severity: minor/broken-subtle]
- Category: 4; pattern: new.
- C++: spell events `EVENT_GUARDIAN_SHACKLE 10537` / `EVENT_CLEAR_SHACKLES 10536` count
  shackled Guardians every 2 s; more than 3 → KT yells 13492 and casts
  `SPELL_CLEAR_ALL_SHACKLES 29910` (`naxxramas.cpp:803-820, 940-946`).
- Rust: no handling (grep 29910/10537: absent). Priests can permanently shackle all Guardians.
- Triage: content-specific once spell-fired events reach the map script; can also be
  approximated with a periodic count of shackle auras on stored guardian guids.
- **Resolution (FIXED, 2026-07-02)**: `KelthuzadAi::shackle_watchdog` (naxxramas.rs:3350-3378)
  — armed with the `SPELL_GUARDIAN_INIT` cast at the Lich King answer (upstream 29898 →
  `EVENT_CLEAR_SHACKLES` → `m_checkGuardiansTimer = 2 s`), it counts live Guardians of
  Icecrown (16441, room scan) holding a `MOD_STUN` aura every 2 s — the exact
  `HasAuraType(SPELL_AURA_MOD_STUN)` census `GuardianPeriodic` self-reports with, covering
  every Shackle Undead rank. More than 3 → KT yells 13492 and every Guardian's stun auras are
  stripped (`remove_unit_auras_of_type(AURA_MOD_STUN)` — 29910 Clear All Shackles' dispel
  expressed directly rather than cast, since 29910 is a serverside dummy+script pair this
  engine has no handler for). The census disarms with the AI reset on evade (upstream's FAIL
  bookkeeping wipe). No in-process test (ctx-driven AI; the window half of the phase is
  covered by `the_first_guardian_opens_the_windows_and_a_wipe_shuts_them`).

## RC-19: KT exit door not sealed during the fight; trigger/window choreography absent [severity: minor]
- Category: 1; pattern: new.
- C++: `naxxramas.cpp:645-674` — `GO_KELTHUZAD_EXIT_DOOR` is toggled on **every** TYPE_KELTHUZAD
  change (sealed at IN_PROGRESS, reopened on FAIL/DONE); IN_PROGRESS also fires the
  `GO_KELTHUZAD_TRIGGER` visual (despawned 5 s later) and FAIL resets the four window portals.
- Rust: `naxxramas.rs:4119-4124` opens the exit door on DONE only; no seal, no trigger/window
  handling. Players can leave/enter mid-fight.
- Triage: content-specific (one-line door move + cosmetics with the RC-9 rework).
- **Resolution (FIXED, 2026-07-02)**: the `TYPE_KELTHUZAD` arm (naxxramas.rs:4483-4539) now
  heads with an unconditional `UseDoorOrButton(GO_KELTHUZAD_EXIT_DOOR)` — the engine's effect
  carries upstream's use/reset toggle, so the door seals on the areatrigger IN_PROGRESS and
  swings back on FAIL/DONE. Trigger visual (reworked 2026-07-02 onto engine 4c9a6f29's
  `DespawnGameObject`): every IN_PROGRESS fires `UseDoorOrButton(181444)` and re-arms the 5 s
  timer (naxxramas.rs:4643, upstream's unconditional `DoUseDoorOrButton` +
  `m_despawnKTTriggerTimer = 5000` — the phase-2 re-assert hits an already-swept object, a
  no-op both sides); at expiry the timer queues the reset-toggle then
  `DespawnGameObject{181444}` (naxxramas.rs:4685, upstream's `ResetDoorOrButton` +
  `SetLootState(GO_JUST_DEACTIVATED)` + `SetForcedDespawn`); FAIL queues
  `RespawnGameObject{181444}` and leaves the timer ticking (naxxramas.rs:4652, upstream's
  `SetRespawnTime(5)` + `Respawn()`). Windows: the four portals (181402-05) swing open with the first Guardian
  of Icecrown's `on_creature_create` (the instance-visible half of `HandleLichKingAnswer`) and
  a FAIL swings them back exactly once (`kt_windows_open` pairing). Tests:
  `kelthuzads_exit_door_toggles_on_every_slot_change`,
  `the_kelthuzad_trigger_fires_despawns_after_five_seconds_and_a_wipe_respawns_it`,
  `the_first_guardian_opens_the_windows_and_a_wipe_shuts_them`.
- **Suspected upstream bug (replicated)**: upstream toggles the exit door on *every* SetData —
  including `BossAI::Aggro`'s IN_PROGRESS re-assert when phase 2 engages, which *re-opens* the
  sealed door mid-fight (`DoUseDoorOrButton` on a `GO_ACTIVATED` door runs
  `ResetDoorOrButton`). Our arm reproduces the same toggle-per-SetData rule with the same
  call sequence, so the door tracks the C++ state exactly, bug included.
- Resolution: no longer replicated. The `TYPE_KELTHUZAD` arm toggles the exit door only when the
  slot actually changes, so the phase-2 IN_PROGRESS re-assert leaves the sealed door sealed
  (`kelthuzads_phase_two_aggro_keeps_the_exit_door_sealed`; the pull/wipe/win toggles of
  `kelthuzads_exit_door_toggles_on_every_slot_change` are unchanged). Upstream bug filed in
  `docs/porting/UPSTREAM_BUGS.md` (Kel'Thuzad's second phase reopens his exit door).
- Residuals: (a) **RESOLVED 2026-07-02** — the trigger now genuinely despawns after 5 s and
  a FAIL pulls its respawn forward (see the reworked trigger-visual paragraph above). Remaining
  nuance, noted not fixed: a FAIL *inside* the 5 s fire window lets the still-ticking timer
  despawn the just-respawned trigger onto its DB clock (181444's `spawntimesecs` 604800, 7
  days) where upstream's `SetRespawnTime(5)` brings it back in seconds — the usual uptime
  divergence (same class as the Horsemen chest's 7 d vs 30 min), self-healing because the
  next wipe's `RespawnGameObject` pulls it forward again; (b) the windows open when
  the first Guardian spawns (≤10 s after the Lich King answers — 28453's first periodic tick)
  rather than at the `HandleLichKingAnswer` instant, because the AI-side `use_door` latch and
  the instance-side FAIL reset cannot be paired across owners without a door-reset verb on
  `ScriptCtx`; (c) the DONE-side Guardian `EnterEvadeMode` + `EMOTE_FLEE` send-off
  (`naxxramas.cpp:675-686`) is untouched here — it belongs to no audited finding.

# Flagged (needs judgment)

- **Four Horsemen FAIL coordination**: C++ (`naxxramas.cpp:539-560`) force-evades all four on
  any FAIL and despawns the four Spirits on FAIL/DONE. Rust relies on `creature_linking`
  (16063/64/65 → master 16062 flag 143, engine implements respawn-on-evade both directions) for
  the respawn story but has no coordinated evade and no spirit lifecycle. Whether spirit spells
  28931/28928/28932/28934 even summon (and then keep Marking after a wipe) needs a live check
  before deciding how much to script. Tradeoff: linking may already cover 90 % of it.
- **Thaddius tesla sub-mechanic**: NPC 16218 + GOs 181477/78 (chain visuals, the Shock when a
  tank drags an add out of tether, GO state reset on FAIL — `naxxramas.cpp:588-624`) is absent;
  the adds/polarity core is ported. Cost (spell-chain infra + trigger NPC AI) vs. a mostly
  visual/edge punish mechanic. Also missing: areatrigger 4113 Thaddius greet (cosmetic).
- **Ouro evade model**: C++ despawns Ouro on evade and respawns the Ouro Spawner via the
  instance FAIL arm (`temple_of_ahnqiraj.cpp:304-318`, `boss_ouro.cpp:365-375`); Rust keeps the
  summoned Ouro alive at full HP for a re-pull (no Ground-Rupture re-intro, spawner stays
  consumed). Functionally recoverable (unlike RC-5's burrow case) — decide whether to mirror
  the despawn/respawn dance when fixing RC-5/RC-8. Sandworm Base GO 180795 is not spawned in
  this DB (the C++ despawn arm is a data no-op here) — data-block, not a code gap.
  Resolution: "mirror" here means port upstream's behaviour, which is not a bug: a wiped Ouro
  despawns and his spawner respawns for a fresh emerge. The port's divergence is a port gap, not a
  mirrored upstream bug, and is reported with this sweep as an open gap; no code changed here.
- **Sapphiron breath chain + Razuvious possess bar + KT chains MC**: three live-verify items —
  whether 28524→29318 deals raid damage, whether a possessed Understudy exposes Taunt 29060,
  and whether `ChainsKelThuzad`'s 28410 actually charms now that the engine has possession.
- **Ambience cluster** (all cosmetic, listed once): C'Thun whispers + Skeram prophecy sounds +
  AQ mount-aura removal on leave (`OnPlayerLeave`) + tentacle portal spawns/despawns (AQ40);
  Thaddius screams, Horsemen idle taunts (30-40 min), Mr. Bigglesworth → KT line 13150,
  KT wing taunts (also in RC-11) (Naxx).
- **Gothik FAIL edge**: C++ re-checks `m_auiEncounter[type] == IN_PROGRESS` AFTER assigning it
  (a C++ ordering bug — the checks at :512/:521 compare against the already-updated slot);
  Rust's `was`-based logic is arguably more correct. Do not "fix" Rust toward the C++ bug.
- **AQ40 Twins standing pose pre-intro** (kneel until intro done) — bundled with RC-7 and fixed
  with it (see RC-7's Resolution).

# Verified-faithful (checked, holds)

- **Naxx door matrix**: all 20 wing/encounter door arms in `InstanceNaxxramas::set_data`
  compared line-by-line against `naxxramas.cpp:423-687` — Anub (door+gate), Faerlina
  (web/door/Maex outer), Maexxna inner, Noth entry/exit+Heigan entry, Heigan entry-on-win/wipe
  + exit hallway, Loatheb, Gothik entry/combat/exit gates incl. the was==IN_PROGRESS combat-gate
  reopen, Horsemen count-to-4 door, Patchwerk/Gluth/Thaddius construct doors, Sapphiron
  waterfall, KT exit-on-DONE. Faithful (modulo RC-13/RC-19).
- **Four Horsemen counter**: door only on the 4th DONE, counter reset on FAIL — matches
  `:527-570`; per-slot dedup guard matches the C++ early-return. Tested in-tree.
- **Sapphiron birth GO → SPECIAL → 22 s timer → summon at `sapphironPositions`** — matches
  `GOUse_go_sapphiron_birth` + `m_sapphironSpawnTimer`; unit-tested. (Restart path is RC-14.)
- **Faerlina intro** (areatrigger 4115, worshipper stand/channel/kneel, once-only) — matches
  `JustDidDialogueStep` + `DoHandleAreaTrigger`; unit-tested.
- **Sapphiron→KT Lich-King banter and Gothik→Horsemen taunt dialogues** — step ids/timers match
  `naxxDialogue`; unit-tested.
- **Thaddius spine**: dormant stun (28160) + uninteractable/immune, twin feign-death with the
  10 s revive window, twin-down → 14 s tesla overload → activation, FAIL → instance stands the
  twins up (notify stand-in for the C++ 30 s respawn — same observable), Magnetic Pull 28337
  both directions, PolarityShift (random assignment matches the C++ 3rd+ target branch; the
  strict first-two alternation is unavailable to a stateless script — acceptable), charge
  proximity buff stacking (13 yd, count-based restack) and opposite-charge-only damage filter —
  all match `boss_thaddius.cpp` shapes.
- **Heigan**: 90 s/45 s phase clock, fever/mana-burn/taunts, plague-wave controller auras
  29351/30114 on the central trigger 17293 (DB-spawned), the [0,1,2,3,2,1] quadrant sweep, and
  the eruption data path — engine implements `SPELL_EFFECT_ACTIVATE_OBJECT` (86)
  (world.rs:37953-38130, trap GO → its data3 spell), `spell_script_target` maps 30116-30119 to
  the fissure GOs, and fissures 181676/77/78/695 carry trap spell 29371. Dance is data-complete
  (live-verify recommended). Diseased-maggot leash (world-trigger proximity evade) matches.
- **Gothik relay**: the full spectral-transfer chain (27892/27928/27935 → …→ skull-pile hops)
  is registered in lib.rs:751-762 and driven from `on_summon_died` — module doc claiming it's
  "a separate engine arc" is stale (see discrepancies), the code is there.
- **Patchwerk**: Hateful Strike primer (top-4 threat, melee reach, highest current HP), 5 %
  enrage, 7 min berserk + spell-list swap — matches; spell-list rows exist (1602801/02).
- **Loatheb** enrage list-swap + spore aggro; **Grobbulus** slime-stream out-of-reach loop,
  slime-spray → fallout slime on player hits, mutating-injection expiry branch (dispel branch
  dormant — engine `AuraRemoveMode::Dispel` not yet produced, documented at scripts.rs:468);
  **Maexxna** web-wrap subsystem (message spells → anchor pull bands → freeable NPC 16486 →
  clear-wrap pair); **Anub'Rekhan** door-greeting via GO 181126 (a P3-clean handler: no owner
  assumption, works for the DB-placed door), locust-swarm-armed crypt guard; **Razuvious**
  taunt/shout reactions + Hopeless on death; **Gargoyles** (stone form wake at 17 yd LoS,
  30 % stoneskin; the one-gargoyle-skips-volley nuance consciously dropped); **Living Poison**
  proximity explode (instance corridor *spawner* is upstream-dynamic and absent here — but DB
  has no 16027 spawns either; corridor blobs won't appear: folded into the ambience flag since
  Patchwerk's corridor hazard is trash-level).
- **AQ40 Skeram**: 75/50/25 splits, image health factors (unit-tested, boundaries match the
  C++ cascade), shuffled three-platform teleports + threat reset, blink cadence, arcane-explosion
  crowd gate (players/10+1), earth-shock range-spam — all match `boss_skeram.cpp`. True
  Fulfillment aura layering ported (MC itself now engine-supported — live-verify).
- **Bug Trio consume loop**: death-prevention → consume (death ability + Bloody Death +
  stand-state + 3 s despawn) → instance count + full-heal notify → killable at 2 — matches
  `boss_bug_trio.cpp` + the `data > SPECIAL` instance arm (wipe path is RC-6).
- **Huhuran** 30 %/5 min berserk-or-frenzy interlock; **Sartura** enrage/berserk (whirlwind
  threat script consciously deferred, documented); **Fankriss** worm waves + entangle +
  first-entangle hatchling seed; **Twin Emperors** shared-pool mirror damage/heal (proportional,
  set-direct to avoid recursion, lethal → joint death), 60 yd Heal Brother, position swap with
  stun/visual/threat reset + 2 s hold, bug mutate/explode (nearest scarab/scorpion, faction 16 +
  virulent poison via the MutateBug aura script) — match `boss_twinemperors.cpp` shapes.
- **Viscidus phase ladder**: frost-hit 100/150/200 via the FrostWeakness proc aura, melee
  50/100/150 while frozen via the Freeze proc aura, freeze-fade reset, sub-10 % shatter suicide,
  glob count = hp%/5 (cap 20), 5 % shrink/regrow, rejoin-vs-suicide — matches (wipe paths are
  RC-4/RC-5).
- **Ouro combat**: sweep/sandblast(+threat -100 on struck target)/boulder range-gate, 90 s +
  no-melee-10-tick burrow, five mounds w/ quake+dream-fog+scarab spawner, 20 % enrage stops
  burrowing — matches (evade paths RC-4/RC-5/flag).
- **C'Thun**: eye-beam opener ×3 → beam/dark-glare alternation (glare = rotating facing,
  documented approximation of the swept cone), eye death → 5 s body emerge → armored/
  flesh-tentacle/weaken-45 s cycle, stomach swallow + digestive acid + timed eject (documented
  stand-in for the stomach exit trigger), evade force-eject (subject to RC-4) — matches the
  boss_cthun.cpp architecture.
- **Anubisath Defender/Sentinel**: randomized loadouts, 10 % enrage-or-explode; sentinel
  9-ability shuffle, dying-share + Heal Brethren, wipe-respawns-pack — match
  `mob_anubisath_sentinel.cpp`.
- **Graveyards (cat 6)**: zone 3428/3429 → safeloc 913 (Silithus, AQ gates), zone 3456 →
  safeloc 909 (EPL) present in `game_graveyard_zone`/`world_safe_locs`; no in-instance
  graveyards on 531/533 upstream either. Covered by the prior area/zone + instance-graveyard
  fixes.
- **dbscripts command audit**: the only dbscripts rows tied to these maps are event 10495
  (Gluth Decimate: commands 0 TALK, 15 CAST) — both in the implemented set. No engine-gap
  command ids.
- **Naxx attunement**: not data-modelled upstream (areatrigger_teleport 4055/4156
  condition_id = 0) — nothing to port.
- **Scarab Coffers (180690 ×12, lock 1630)**: plain locked chests, no data6 event — P4 clean.
- **AQ war effort / Scepter gong**: lives on Silithus/map 1 (BWL ledger notes the Scepter
  quest), not on map 531 — out of this audit's scope, not modelled as part of AQ40.

# Pattern-5 occurrences (item startquest — list only, engine gap tracked separately)

- 21230 "Ancient Qiraji Artifact" → quest 8784 (Secrets of the Qiraji), dropped by 15 AQ40
  trash entries (Vekniss/Qiraji/Anubisath/Obsidian).
- 21221 "Eye of C'Thun" → quest 8801 (The Savior of Kalimdor), dropped by C'Thun 15727.
- 22520 "The Phylactery of Kel'Thuzad" → quest 9120 (The Fall of Kel'Thuzad), dropped by
  Kel'Thuzad 15990.
Until item-startquest lands, C'Thun's and KT's capstone quest rewards and the AQ40 rep book
are unobtainable.

# Deferred (already documented in module docs / engine notes)

- Wyvern Sting & Mutating Injection dispel branches — dormant pending the engine producing
  `AuraRemoveMode::Dispel` (scripts.rs:468 documents this).
- Sartura Whirlwind threat-shuffle spell script (`AQWhirlwind`) — noted at
  temple_of_ahnqiraj.rs:202-204.
- Noth balcony teleport cosmetic (fights suspended-in-place; destination not in data) — noted.
- Faerlina z>266 leash — noted (no per-boss leash hook).

# Ledger & tag discrepancies

- UPSTREAM_SYNC instancing row: "doors derive their state from the loaded slots via
  `on_object_create` … Implemented for all seven ported saved raids" — **false for Naxxramas
  and AQ40** (neither implements the hook; AQ40 has no doors at all). Feeds RC-1/RC-13.
- UPSTREAM_SYNC: "Naxxramas [533] is FULLY PORTED — all 15 bosses + the instance backbone +
  every mechanic (eruption GO-traps, charges, marks, mind-control, the spectral relay)" —
  over-claims: RC-9/10/11/12/13/14/15/16/17/18/19 all sit inside that "fully ported" surface.
- naxxramas.rs:15 "charm/mind-control is unported" — stale; the engine implements
  MOD_CHARM/MOD_POSSESS/AOE_CHARM (world.rs:75761+). The real gap is the 28732 spell script
  (RC-16).
- naxxramas.rs:2670-2672 claims the spectral-transfer relay "is a separate engine arc" — stale;
  the relay is registered and driven (lib.rs:751-762).
- naxxramas.rs:3421-3423 claims the effect-86 GO-trap subsystem "is the next engine piece" —
  stale; the engine implements SPELL_EFFECT_ACTIVATE_OBJECT (world.rs:37953+) and the data is
  present.

# Out of scope

None encountered (no Eluna/PlayerBot/AHBot surfaces in this slice).

# Coverage

- AQ40: all 9 encounter scripts + instance + trash AIs read in full (3,274 lines) against
  boss_*.cpp + temple_of_ahnqiraj.cpp/h. Naxx: all 15 boss scripts + instance + trash AIs read
  in full (4,426 lines) against boss_*.cpp + naxxramas.cpp/h (instance read in full; boss files
  spot-read at the mechanic level for KT/Gluth/Sapphiron/Faerlina/Razuvious/Gothik/Horsemen).
- Engine surfaces verified: script update dispatch (57052), evade order (55294), invisibility
  (49675), linking flags (32035+), areatrigger routing (71110+), instance persistence (73504+),
  ACTIVATE_OBJECT (37953+), charm auras (75761+).
- DB: GO/creature spawns 531/533, creature_linking_template, scripted_areatrigger,
  areatrigger_teleport, spell_script_target (Heigan), creature_spell_list, dbscripts_on_event,
  loot→startquest joins, graveyard tables.
- Not covered: byte-level spell-chain resolution for Frost Breath / spirit summons / possess
  bars (flagged for live-verify); AQ20/other raids (other auditors).
- Tests run: none (read-only audit); existing in-tree Naxx instance unit tests reviewed.
