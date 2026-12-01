---
area: Dungeon mechanics — Zul'Farrak (209), Maraudon (349), Sunken Temple (109)
slice: 7 mechanic categories x 3 instances (per HANDOFF_dungeon_mechanics_audit.md)
cpp_root: ../mangos-classic
baseline: ScriptDevAI content @ 2137d99 (UPSTREAM_SYNC.md)
status: PARTIAL (MH-1, MH-8, MH-9, MH-10 fixed 2026-07-02; rest open)
checked: 2026-07-02
---

# Summary

11 CONFIRMED findings (1 general-engine critical, 4 broken-visible, 4 broken-subtle, 2 cosmetic
clusters), 4 FLAGGED. The headline is a single engine gap: **goober-fired GO events never reach
native `EventScript` bindings** (`use_goober` runs `start_dbscript(ScriptKind::Event, …)` only;
`dispatch_event_script` is called solely from the spell `SEND_EVENT` arm, world.rs:38365). That one
gap kills the entire Sunken Temple statue puzzle (Atal'alarion unreachable) and the entire Avatar of
Hakkar event (gong 148917 → event 3130 has **zero** `dbscripts_on_event` rows — native-only), and
leaves the ZF gong ungated (multi-Gahz'rilla). The ZF gong P1 fix (37b6bc62) itself is verified
end-to-end and correct: mallet 9240 → spell 11434 (OPEN_LOCK_ITEM, Spell.dbc) → `open_lock` routes
GOOBER → `gameobject_use` → `use_goober` → dbscripts_on_event 2488 (cmd 10 summon @+2s, cmd 20 WP
@+3s) with the non-consumable gong kept alive as source. The ZF prisoner stair event's DB chain is
fully command-supported (cmds 32/13/45 ARE implemented, contrary to the dispatch brief's list); the
missing pieces there are the native gates and the instance-Update troll march. Both Maraudon
"deferral" rationales in module docs are stale — the engine hooks they claim don't exist now do.

# Findings (CONFIRMED-DIVERGENCE)

## MH-1: Goober/camera GO events never dispatch native EventScript handlers [severity: critical] 
- Instance: engine-wide; breaks ST hardest. Category 2 (gongs/statues/altars). Pattern: new
  (sibling of P3 — a GO-use path wired only for one of two upstream event routes).
- C++: GameObject.cpp:1641-1646 (`GAMEOBJECT_TYPE_GOOBER` Use) — `StartEvents_Event(GetMap(),
  info->goober.eventId, player, this)`, which runs `ProcessEventId` (native) FIRST and only falls
  through to `sEventScripts` DB rows when the native handler returns false. Same for CAMERA.
- Rust: world.rs:72930-72938 (`use_goober`) and world.rs:72677-72679 (`use_camera`) call only
  `start_dbscript(ScriptKind::Event, …)`. `dispatch_event_script` has exactly one call site, the
  spell SEND_EVENT arm (world.rs:38365). Documented as a known dormancy in
  crates/content/src/lib.rs:1027-1029 (for event 747) but never fixed nor ledger-tracked.
- Difference / reachability: ST Atal'ai statues 148830-148835 (goober data2 = 3094/3095/3097/3098/
  3099/3100) and the ST Gong 148917 (data2 = 3130) have NO dbscripts_on_event rows (verified: DB
  query returned 0) — the native bindings in lib.rs:1055-1063 are their ONLY effect. Clicking a
  statue or ringing the Hakkar gong does nothing: no Atal'alarion, no Avatar of Hakkar event, ever.
  The ~200 lines of ported ritual logic in sunken_temple.rs are dead code in practice.
- Suggested fix: in `use_goober` (and `use_camera`), call `dispatch_event_script(event, player,
  object)` before `start_dbscript`, skipping the DB rows when it returns suppressed — exactly the
  SEND_EVENT arm's shape. Note upstream's argument order: source = player, target = GO (the Rust
  goober DB path currently passes source=GO/target=player — see Flagged F-1).
- Resolution: FIXED 2026-07-02. All three GO-use `StartEvents_Event` sites now run
  `dispatch_event_script(event, player, object)` FIRST and skip `start_dbscript(ScriptKind::Event, …)`
  when the native handler suppresses — identical gating to the spell SEND_EVENT arm
  (world.rs:38361): camera world.rs:72712, goober world.rs:72974, chest world.rs:77884 (upstream
  `GameObject::Use` CHEST also routes through `StartEvents_Event`, GameObject.cpp:1517). Endpoint
  order (source = player, target = GO) preserved from ES-1 (d5f51f66). Engine-side dispatch is not
  unit-testable (world.rs tests cover pure fns only); the suppression semantics are pinned by the
  BRS-1 content test (`the_altar_event_suppresses_its_db_script_so_no_duplicate_emberseer_is_summoned`).
  NOTE for MH-2/MH-3 and the BRS-1 audit sibling: every `EventScript` reachable by goober/camera/
  chest use whose event also has `dbscripts_on_event` rows should be swept for a missing
  `suppresses_default` — those handlers were previously unreachable from these paths.
- Post-fix end-to-end verification (2026-07-02, static trace during the MH-8/9/10 pass): the ST
  statue/gong arms now dispatch. Statues 148830-148835 carry events 3094/3095/3097/3098/3099/3100
  and gong 148917 carries 3130 in goober data (re-verified in Postgres); `use_goober`
  (world.rs:73004-73021) reads `data[2]` and runs `dispatch_event_script(event, player, go)` →
  `AntalarionStatue`/`AvatarOfHakkarEvent` (lib.rs events 3094-3100/3130) → `EventCtx::map_set_data`
  → `map_script_set_data` (world.rs:73602) → `InstanceSunkenTemple::set_data` + `take_effects` →
  `apply_map_effects`. The ritual state machine behind that seam is covered by the module's unit
  tests (gong → Shade summon, statue order, flames → Avatar). One residual nuance:
  `AntalarionStatue` finds the green light via `EventCtx::nearest_gameobject_guid`, which searches
  from the SOURCE (the player) — upstream searches from the statue GO
  (`GetClosestGameObjectWithEntry((GameObject*)pTarget, …)`). Within INTERACTION_DISTANCE of the
  statue the same light wins, but a target-anchored search verb (world-core) would close it exactly.

## MH-2: ZF Gong of Zul'Farrak has no re-summon gate — multiple Gahz'rillas [severity: broken-visible]
- Instance: Zul'Farrak. Category 2 + 4. Pattern: P3-adjacent (missing native gate on a DB-placed GO).
- C++: zulfarrak.cpp:39-55 `ProcessEventId_event_go_zulfarrak_gong` — event 2488 only summons when
  `TYPE_GAHZRILLA` is NOT_STARTED/FAIL, then sets IN_PROGRESS; `OnCreatureEnterCombat`/`OnCreatureEvade`
  (instance_zulfarrak.cpp:150-178) move it IN_PROGRESS/FAIL so a wipe re-arms the gong.
- Rust: no binding for event 2488 (rg over crates/content, crates/world-core: absent); dbscripts_on_event
  2488 runs unconditionally on every gong use. `InstanceZulfarrak` implements neither
  `on_creature_enter_combat` nor `on_creature_evade` (zulfarrak.rs:67-126) though the trait has both.
  Already acknowledged as a follow-up in commit 37b6bc62's message; not tracked anywhere else.
- Difference / reachability: every mallet use (item 9240, spellcharges 0 = NOT consumed) rings the
  gong again → a second live Gahz'rilla next to the first, and a resummon after the boss is dead.
  Any group doing the Carrot on a Stick quest hits this.
- Suggested fix: after MH-1, bind an `EventScript` for 2488 gating on `TYPE_GAHZRILLA` (suppress the
  DB script unless NOT_STARTED/FAIL, set IN_PROGRESS), and wire `on_creature_enter_combat`/`on_creature_evade`
  for the eight tracked ZF bosses (otherwise a wipe leaves IN_PROGRESS and the gong is dead forever).
- Resolution: done, with one deliberate shape change. `GongOfZulfarrak`
  (`crates/content/src/kalimdor/zulfarrak.rs:329-346`) is bound to event 2488
  (`crates/content/src/lib.rs:1114`) and ALWAYS returns `suppresses_default() == true` — suppression
  is a static property of the handler here, not a per-call decision as in C++ — so the DB row can
  never run and the gate lives one level down: `process` sends `ctx.map_set_data(TYPE_GAHZRILLA,
  ENCOUNTER_SPECIAL)` after the `ctx.source().is_player()` check, and `InstanceZulfarrak::set_data`
  (`zulfarrak.rs:157-167`) accepts that ring only when the slot is
  `ENCOUNTER_NOT_STARTED | ENCOUNTER_FAIL`, flipping it to `IN_PROGRESS` and arming
  `gahzrilla_summon_ms = GAHZRILLA_SUMMON_DELAY_MS` (2000 ms, `zulfarrak.rs:80`, the 2488 row's own
  delay); `update` (`zulfarrak.rs:257-270`) then pushes the `SummonCreatureAt` for `NPC_GAHZRILLA`.
  A second ring in any other state is consumed silently, so no second boss. The wipe re-arm is
  there too: `on_creature_enter_combat` / `on_creature_evade` / `on_creature_death`
  (`zulfarrak.rs:221-249`) drive `encounter_slot(entry)` (`zulfarrak.rs:91`) to
  `IN_PROGRESS` / `FAIL` / `DONE` for the tracked bosses.

## MH-3: ZF pyramid event (Unlocking, event 2609) has no start gate [severity: broken-subtle]
- Instance: Zul'Farrak. Category 3/5. Pattern: P3-adjacent, same family as MH-2.
- C++: zulfarrak.cpp:61-76 `ProcessEventId_event_spell_unlocking` — event 2609 (spell 10738 Unlocking,
  SEND_EVENT verified in Spell.dbc: effects OPEN_LOCK_ITEM + SEND_EVENT misc 2609) runs its 111-row
  DB chain only when `TYPE_PYRAMID_EVENT == NOT_STARTED`, then sets IN_PROGRESS.
- Rust: SEND_EVENT does reach `dispatch_event_script` (this path is fine), but no binding exists for
  2609 → the DB chain runs on EVERY cast. The key (item 8444, Executioner's Key, spellcharges -1) is
  single-use, but its dropper respawns; a second key replays the full event: duplicate crew scripts,
  duplicate troll waves, and a SECOND Nekrum + Sezz'ziz at +250s.
- Reachability: needs a second Executioner's Key in one instance lifetime — uncommon but a plain
  farm/respawn scenario, no exploit needed.
- Suggested fix: bind an `EventScript` for 2609: suppress unless `TYPE_PYRAMID_EVENT == NOT_STARTED`,
  set IN_PROGRESS (which MH-4 also needs).
- Resolution: done as two halves, because suppression here is per-handler and not per-call. The veto
  is a `SpellScript` on 10738 — `UnlockingSpell::check_effect_target`
  (`crates/content/src/kalimdor/zulfarrak.rs:364-377`, bound at `crates/content/src/lib.rs:753`)
  returns `eff_index != UNLOCKING_SEND_EVENT_SLOT || pyramid_event_can_start(ctx.map_get_data(
  TYPE_PYRAMID_EVENT))`, so the `SEND_EVENT` effect is dropped on a replay while slot 0's
  `OPEN_LOCK_ITEM` still lands (the lock still opens). `UnlockingEvent`
  (`zulfarrak.rs:382-395`, bound at `lib.rs:1117`) then marks `TYPE_PYRAMID_EVENT = IN_PROGRESS`
  after its own `is_player()` gate. CONSTANT CHECKED, NOT ASSUMED: `UNLOCKING_SEND_EVENT_SLOT = 1`
  (`zulfarrak.rs:350`) reads as an off-by-one against the doc line above it ("effect 2 = 61"), but
  that line names Spell.dbc's 1-based `Effect2` column and `1` is its zero-based index — the same
  slot this finding's `- C++:` bullet identifies, with `OPEN_LOCK_ITEM` at index 0.
  `pyramid_event_can_start` (`zulfarrak.rs:355`) is
  `state == ENCOUNTER_NOT_STARTED`, so `FAIL` refuses too — the event runs at most once per instance
  lifetime, matching `ProcessEventId_event_spell_unlocking`'s `NOT_STARTED` check.

## MH-4: ZF pyramid gauntlet troll march (instance Update) unported [severity: broken-subtle]
- Instance: Zul'Farrak. Category 4. Pattern: new (instance Update loop).
- C++: instance_zulfarrak.cpp:195-244 — while `TYPE_PYRAMID_EVENT == IN_PROGRESS`, every 3-10s a
  random live troll from `m_lPyramidTrollsGuidList` (entries 7787/7788/7789/8876/8877, collected in
  OnCreatureCreate) walks to a random point within 4yd of Sergeant Bly; stops when Bly dies.
- Rust: zulfarrak.rs module doc defers this, claiming "the MapScript has no aggro/evade hook … needs
  the guid in on_creature_create" — STALE: the trait now has `on_creature_create(entry, guid, position)`,
  `update(diff)`, `select_guid`, and MapEffects `CreatureMoveToPoint`/`RushCreaturesToPoint` exist.
  Nothing implements it; the event's ~60 summoned trolls stand at their spawn points until proximity
  aggro.
- Reachability: every run of the Divino-matic Rod / stairway event.
- Suggested fix: content-specific — collect troll + Bly guids in `on_creature_create`, port the
  Update body onto `MapScript::update` gated on IN_PROGRESS (from MH-3's gate), emit
  `CreatureMoveToPoint` toward Bly.
- Resolution: done exactly as suggested. `InstanceZulfarrak::on_creature_create`
  (`crates/content/src/kalimdor/zulfarrak.rs:213-222`) stores Bly as `(guid, position)` and pushes
  every `PYRAMID_TROLL_ENTRIES` member onto `pyramid_trolls`, and `MapScript::update`
  (`zulfarrak.rs:256-313`) carries instance_zulfarrak.cpp:195-244 line for line: the wave clock is
  armed to `PYRAMID_FIRST_WAVE_MS` (20 000 ms, `zulfarrak.rs:84`) when `TYPE_PYRAMID_EVENT` goes
  `IN_PROGRESS` and zeroed on `DONE` (`zulfarrak.rs:188-194`); an empty troll list re-arms to
  `urand(3_000, 10_000)`; the pick is `rand::rng().random_range(0..len)` + `swap_remove`, standing in
  for `advance(iter, urand(0, size - 1))` + `erase`; a picked troll that is dead or in combat is
  consumed and the clock re-armed (the `pTroll->GetVictim() || !pTroll->IsAlive()` early-out); a
  dead Bly zeroes the timer for good; otherwise a `MapEffect::CreatureMoveToPoint` goes to
  `random_point_around(bly.x, bly.y, PYRAMID_MARCH_RADIUS)` with `point_id: 0`, matching
  `GetRandomPoint(..., 4.0f, ...)` + `MovePoint(0, ...)`. CONSTANTS CHECKED BY NUMBER against
  instance_zulfarrak.cpp:203/220/234/239: `PYRAMID_MARCH_RADIUS = 4.0` (`zulfarrak.rs:87`) and the
  re-arm `pyramid_rearm_ms()` (`zulfarrak.rs:107-113`) = `if urand(0, 2) == 0 { 1_000 } else {
  urand(3_000, 10_000) }`, which is upstream's `urand(0, 2) ? urand(3000, 10000) : 1000` with the
  ternary's truthiness written out — same distribution, not the inverted one the shape suggests.

## MH-5: ZF at_zulfarrak (areatrigger 1447, Antu'sul auto-attack) unbound [severity: broken-subtle]
- Instance: Zul'Farrak. Category 3. Pattern: new (missing areatrigger binding).
- C++: zulfarrak.cpp:82-105 — a live, non-GM player crossing trigger 1447 makes Antu'sul (8127)
  AttackStart them while `TYPE_ANTUSUL` is NOT_STARTED/FAIL.
- Rust: no `area_triggers { 1447 => … }` binding (verified in lib.rs; rg 1447 over content = only an
  unrelated quest const). Antu'sul waits passively to be pulled.
- Suggested fix: bind an `AreaTriggerScript` (EventCtx carries the player); store Antu'sul's guid in
  `InstanceZulfarrak::on_creature_create` and expose via `select_guid`; needs the MH-2 combat/evade
  wiring for the NOT_STARTED/FAIL gate to reset after wipes.
- Resolution: bound, with a proximity search instead of the stored guid. `AntusulChamberTrigger`
  (`crates/content/src/kalimdor/zulfarrak.rs:413-432`) is registered for areatrigger 1447
  (`crates/content/src/lib.rs:1176`); it returns early for a GM (`ctx.is_gamemaster`), then for
  `!antusul_guards_his_chamber(ctx.map_get_data(TYPE_ANTUSUL))` — `zulfarrak.rs:399` is
  `matches!(state, ENCOUNTER_NOT_STARTED | ENCOUNTER_FAIL)`, the upstream gate — then
  `ctx.start_attack(antusul, player)` on the nearest living Antu'sul. The engine only dispatches
  areatrigger scripts for living players, which covers the C++ `IsDead()` arm, and the MH-2
  combat/evade wiring supplies the `FAIL` reset. CORRECTION TO THE OLDER FIX NOTE BELOW, WHICH SAID
  "~61 yd": the search radius `ANTUSUL_PULL_SEARCH_YD` is **80.0** (`zulfarrak.rs:407`). Its doc
  comment reasons that a boundary crossing is at most ~61 yd from Antu'sul and then rounds up; 80 is
  the number the code actually passes to `ctx.nearest_creature`. This is a deliberate divergence
  from the C++, which reads his stored guid off the instance rather than searching — the only
  behavioural difference is that a SECOND Antu'sul within 80 yd (none exists in the world DB) would
  be eligible.

## MH-6: Maraudon Larva Spewer early-stop dead; open_lock is a no-op for TRAP GOs [severity: broken-subtle]
- Instance: Maraudon. Category 2/7. Pattern: P4 (Use-vs-unlock split) + stale deferral.
- C++: instance_maraudon.cpp:172-185 `go_ai_larva_spewer::OnLootStateChange` — the spewer (GO 178559,
  type 6 TRAP, lock 99) reaching GO_ACTIVATED sets `TYPE_NOXXION = SPECIAL` → spew stops early; DONE
  also flips both spewer GOs (178559/178570) to GO_ACTIVATED (destroyed visual), and OnObjectCreate
  re-activates on reload.
- Rust: maraudon.rs handles SPECIAL in `set_data` (maraudon.rs:74) but nothing ever sends it: the
  module doc claims the "gameobject-trap → instance-data bridge" doesn't exist — STALE
  (`map_script_on_object_use` fires for every GO type at world.rs:72480, and `on_loot_state_change`
  exists). The real hole: `open_lock` (world.rs:77717-77788) routes DOOR/BUTTON/QUESTGIVER/
  SPELL_FOCUS/GOOBER to the use path but a TRAP-type target falls through to `use_chest` (no-op) +
  `open_chest_loot(loot_id=0)` — clicking/unlocking the spewer does nothing server-side.
- Reachability: standard group behavior (players click the spewer to stop the drips); one larva
  (13533) keeps spawning every 60s regardless.
- Suggested fix: small engine piece — in `open_lock`, fire the loot-state/`on_object_use` hooks for a
  TRAP-type target (or route it through `gameobject_use`); content piece — `InstanceMaraudon`
  implements `on_object_use`/`on_loot_state_change` for 178559 → `set_data(TYPE_NOXXION, SPECIAL)`.
- Resolution: **FIXED** 2026-07-02 (engine half, then the content half in a follow-up dispatch).
  Engine: `open_lock` now has the upstream TRAP arm:
  `open_lock_route` (world.rs:84627) sends a TRAP target with a disarming lock way (LockType 0
  `NONE` / 4 `DISARM_TRAP` / 14 `OPEN_ATTACKING` — lock 99 is LockType **14**, verified in
  `Lock.dbc`) to the new `disarm_trap` (world.rs:74497): the trap is put out of action for its
  respawn delay (`trap_ready` + `disarmed_traps` rearm queue, drained in `process_traps`
  world.rs:74535), shows `GO_STATE_ACTIVE_ALTERNATIVE`, reverts to `GO_STATE_READY` on rearm, and
  fires `map_script_on_loot_state_change(entry, guid, ACTIVATED, EMPTY)` — the exact upstream
  `SetLootState(GO_ACTIVATED)` semantics from `Spell::SendLoot`'s TRAP arm + `GameObject::Update`'s
  `GO_ACTIVATED` TRAP arm (no user upstream either; the rearm's `m_lootState = GO_READY` plain
  assignment fires no notification, replicated). Non-disarming lock ways on a TRAP are now a no-op
  (upstream logs an error) instead of the accidental `open_chest_loot(data[1])`. Tests:
  `open_lock_disarms_a_trap_for_each_disarming_lock_way`, `open_lock_ignores_a_trap_with_a_non_disarming_lock_way`
  (world.rs:87088+). **Content half FIXED** 2026-07-02 (crates/content/src/kalimdor/maraudon.rs):
  `on_loot_state_change` (maraudon.rs:124) — 178559 reaching ACTIVATED → `set_data(TYPE_NOXXION,
  SPECIAL)`, the exact `go_ai_larva_spewer` bridge; the `set_data` DONE arm (maraudon.rs:73-91) now
  destroys the corruption spewer (178570) and falls through into the SPECIAL tail (timer = 0 +
  destroy the larva spewer 178559), matching upstream's "no break" comment; `on_object_create`
  (maraudon.rs:101) re-destroys a spewer arriving with Noxxion already DONE; `on_creature_evade`
  (maraudon.rs:116) stores the upstream FAIL. The destroyed visual rides
  `MapEffect::BlowDoorOpen(entry)` — the one state-setting effect: it holds
  `GO_STATE_ACTIVE_ALTERNATIVE` exactly like the trap's `GO_ACTIVATED` update arm, at the cost of
  also raising `GO_FLAG_IN_USE` (0x1), a harmless rider on a dead prop upstream does not set. The
  stale module-doc "no gameobject-trap → instance-data bridge" claim is rewritten (maraudon.rs:1-10).
  Tests: `disarming_the_larva_spewer_stops_the_drip_early`,
  `slaying_noxxion_stops_the_spew_and_destroys_both_spewers`,
  `a_larva_spewer_created_after_noxxions_fall_is_destroyed_on_arrival`.
  Suspected upstream bug, NOT replicated (unreachable here): upstream `SetLootState(GO_ACTIVATED)`
  notifies the GO AI *synchronously mid-SetData*, so the DONE arm's own larva-spewer flip re-enters
  `SetData(TYPE_NOXXION, SPECIAL)` and downgrades the just-stored DONE to SPECIAL **before** the
  `data == DONE` save runs — upstream persists `4` (SPECIAL), and on reload `OnObjectCreate`'s
  `== DONE` check misses, the constructor's fresh 60 s timer runs, and the spew *resumes* with the
  spewer looking intact. Unreachable in this port: the destroyed-visual flip is a queued `MapEffect`
  that fires no loot-state notification (no reentrancy), and Maraudon is fresh-per-entry (no
  persistence), so the slot honestly stays DONE.
- Resolution: both notes settled, no code change. The rearm's silent `m_lootState = GO_READY` is
  upstream's intended plain reset, not a bug. The DONE-to-SPECIAL downgrade is an upstream bug the
  port does not replicate; now filed in `docs/porting/UPSTREAM_BUGS.md` (Noxxion's defeat is saved
  as the spewer's SPECIAL), pinned by `slaying_noxxion_stops_the_spew_and_destroys_both_spewers`.

## MH-7: ST Eternal Flames spawn NO_INTERACT and the instance never toggles it [severity: broken-visible]
- Instance: Sunken Temple. Category 2. Pattern: P3-family (ownerless GO flag lifecycle).
- C++: instance_sunken_temple.cpp:236-239 — on `TYPE_AVATAR = IN_PROGRESS`, `DoUpdateFlamesFlags(false)`
  strips GO_FLAG_NO_INTERACT from all four flames (m_luiFlameGUIDs, collected in OnObjectCreate);
  FAIL restores usability the same way + resets the counter; each douse re-sets NO_INTERACT per-flame
  (sunken_templeScripts.cpp:226).
- Rust: gameobject_template 148418-148421 flags = 16 (0x10 NO_INTERACT — verified in DB) and the
  create block carries template flags; `InstanceSunkenTemple` neither collects flame guids nor emits
  any flag change (no MapEffect variant for GO flags exists at all). Even with MH-1 fixed, the client
  refuses to interact with the flames → the ritual can never pass flame 0, and after a FAIL, doused
  flames stay dead for the next attempt.
- Suggested fix: add a `MapEffect::SetGameObjectFlag { guid, flag, on }` (mirror of
  SetCreatureUnitFlag); collect 148418-148421 in `on_object_create`; clear on IN_PROGRESS and FAIL.
- Resolution: FIXED 2026-07-02 — rides the entry-keyed `MapEffect::SetGameObjectFlag`
  (engine 4c9a6f29; no guid collection needed since the four flames are four distinct
  entries, `GO_ETERNAL_FLAMES` sunken_temple.rs:113).
  `InstanceSunkenTemple::make_flames_interactable` (sunken_temple.rs:327-338, upstream
  `DoUpdateFlamesFlags(false)`) clears NO_INTERACT on all four; called at exactly
  upstream's two sites in `set_avatar_data` — the IN_PROGRESS arm right after
  `suppressor_ms = 0` (:387) and the FAIL arm before the flame-counter reset (:402). The
  per-douse re-set already existed (`EternalFlame::on_use`'s
  `set_go_flag(target, NO_INTERACT, true)`, upstream sunken_templeScripts.cpp:226). Test:
  `the_ritual_start_and_a_wipe_make_the_eternal_flames_usable`.

## MH-8: ST Hakkar chamber doors never reopen after the Avatar dies [severity: broken-visible]
- Instance: Sunken Temple. Category 1. Pattern: new (missed state arm).
- C++: instance_sunken_temple.cpp:284-286 — `DoUseDoorOrButton(GO_HAKKAR_DOOR_1/2)` executes for
  IN_PROGRESS, FAIL **and DONE** (only the SPECIAL branch returns early above it).
- Rust: sunken_temple.rs:362-387 `set_avatar_data` toggles `GO_HAKKAR_DOORS` only in the
  IN_PROGRESS and FAIL arms; DONE hits `_ => {}` → the combat doors (149432/149433, shut at event
  start) stay shut forever after a successful Avatar kill, locking the party in the chamber.
- Suggested fix: one-liner — `toggle_hakkar_doors()` on the DONE transition too (before/with
  `store_slot`).
- Resolution: FIXED 2026-07-02. `set_avatar_data` now toggles the doors on EVERY non-SPECIAL
  transition that passes the double-processing guard — the toggle moved out of the
  IN_PROGRESS/FAIL arms to a single unconditional call before `store_slot`, matching upstream's
  `DoUseDoorOrButton(GO_HAKKAR_DOOR_1/2)` after the branch arms
  (crates/content/src/eastern_kingdoms/sunken_temple.rs:327-394, the toggle at :393). Pinned by
  `killing_the_avatar_reopens_the_chamber_doors` (on_creature_death(NPC_AVATAR_OF_HAKKAR) →
  UseDoorOrButton ×2 + slot DONE).

## MH-9: ST Hex of Jammal'an aura script unported — the hex is inert [severity: broken-subtle]
- Instance: Sunken Temple. Category 4. Pattern: new (missing aura script).
- C++: sunken_templeScripts.cpp:273-285 `HexOfJammalanAura` (spell 12479) — on natural expiry the
  caster casts 12480 (transform, misc 8505) + 12483 on the target.
- Rust: no binding for 12479/12480 anywhere (rg over content + world-core = zero hits). Jammal'an's
  EventAI casts 12479 every fight (creature_ai_scripts 5710, verified), and Spell.dbc shows 12479 is
  bare AURA_DUMMY — with no script it applies, ticks nothing, and expires silently. His signature
  mechanic is gone.
- Suggested fix: port as an `AuraScript` on 12479 whose `on_remove` (AuraRemoveMode::Expire only)
  has the caster cast 12480 + 12483 triggered — same shape as Maraudon's `NoxxionSpawnsAura`.
- Resolution: FIXED 2026-07-02. `HexOfJammalanAura` ported
  (crates/content/src/eastern_kingdoms/sunken_temple.rs:810-831): `on_remove` gated on
  `AuraRemoveMode::Expire` only (upstream `AURA_REMOVE_BY_EXPIRE`; a dispel/death hands over
  nothing), caster → `creature_cast_triggered` of 12480 then 12483 on the holder — the same shape
  as ZG's `WyvernSting` (the closest sibling; `NoxxionSpawnsAura` is apply-side). Spell roles
  verified against Spell.dbc: 12480 = transform aura 56 misc 8505 + aura 79, 12483 = charm aura 6 +
  slow aura 33 (and vmangos SpellAuras.cpp:1841-1847 confirms the 12479 → 12480+12483 pair). Bound
  in the lib.rs `auras` table (12_479, crates/content/src/lib.rs:932-934); binding pinned by
  `hex_of_jammalan_expiry_pipeline_is_bound` (`registry().aura_script(12_479)`).

## MH-10: ST Nightmare Suppressors spawn but never walk in (no MoveWaypoint, no yell) [severity: broken-subtle]
- Instance: Sunken Temple. Category 4. Pattern: new.
- C++: instance_sunken_temple.cpp:486-507 — the summoned Suppressor gets
  `GetMotionMaster()->MoveWaypoint(uiSummonLoc)` (path 0/1 toward the Shade; "movement and script
  handled in DB") plus one of four random arrival yells.
- Rust: sunken_temple.rs:466-483 `tick_suppressor` emits only `SummonCreatureAt` at the door
  position. The Suppressor idles at the doorway instead of closing on the Shade to channel; since the
  Rust suppression model counts it alive from spawn, it blocks flame progress while standing
  somewhere players may not even see. Infra exists: `MapEffect::SummonCreatureOnPath` /
  `CreatureMoveWaypoint`, and `on_map_summon` for the yell (`MonsterScriptTextGuid`).
- Suggested fix: summon via `SummonCreatureOnPath` (or follow up in `on_map_summon` with
  `CreatureMoveWaypoint { path: uiSummonLoc }` + the random yell).
- Resolution: FIXED 2026-07-02. `tick_suppressor` now rolls the door index once and emits
  `SummonCreatureOnPath { position: SUPPRESSOR_DOORS[idx], path_id: idx }` — the exact analogue of
  upstream's `SummonCreature(aHakkariDoorLocations[uiSummonLoc])` + `MoveWaypoint(uiSummonLoc)`
  (crates/content/src/eastern_kingdoms/sunken_temple.rs:476-500). The DB carries both
  `creature_movement_template` paths (8497 pathid 0/1, 2 points each, verified in Postgres) ending
  by the Shade with movement-dbscript 849701 (idle + cast Suppression 12623), and the engine fires
  both on arrival (`start_pending_summon_path` world.rs:50731 + `fire_patrol_arrival`
  world.rs:45101). The arrival yell (one of SAY_SUPPRESSOR_1..4, urand(0,3)) is spoken from
  `on_creature_create`'s new NPC_SUPPRESSOR arm (sunken_temple.rs:525-533) via
  `MonsterScriptTextGuid` — the summon's guid
  only exists once it lands (script_texts -1109011..-1109014 verified present). NOT `on_map_summon`:
  that hook only fires for `SummonReactiveActor`, which would wrongly pin a react state. Pinned by
  `a_suppressor_walks_in_on_the_path_of_its_spawn_door` (path_id matches the spawn door) and
  `a_spawned_suppressor_yells_its_arrival`.

## MH-11: ST event-spawned visuals pre-placed / never respawned-despawned [severity: cosmetic]
- Instance: Sunken Temple. Category 2. Pattern: P3-family, rides a documented engine placement policy.
- C++: small green Atal'ai lights (148883, spawntimesecs -43200, 6 spawns) and evil circles (148998,
  -1800, 8 spawns) are DB-despawned; upstream respawns lights per correct statue
  (sunken_templeScripts.cpp:169-170), circles on IN_PROGRESS, despawns circles on FAIL/avatar-summon
  (`HakkarSummoned`), and respawns Idol of Hakkar + big lights when Atal'alarion rises
  (DoSpawnAtalarionIfCan).
- Rust: world.rs:31870-31917 deliberately places untriggered negative-spawntime GOs at load ("never
  makes an object unreachable"), so lights and circles are visible from map entry; the statue handler
  then flips light state (sunken_temple.rs:630-634) instead of respawning; circle despawn/respawn and
  idol/big-light effects are absent (module doc lists most of these as cosmetic follow-ups).
  Functionally the waves still work (circles exist → guids collected — this REFUTED my "no waves"
  hypothesis). Pure presentation drift; no `MapEffect` exists yet to (de)spawn a GO by guid.
- Suggested fix: only worth doing together: a guid-keyed respawn/despawn MapEffect pair, then wire
  the four upstream sites.
- Resolution: MOSTLY FIXED 2026-07-02 (engine 3d79b9e0 parked negative-spawntime GOs dormant, so
  this stopped being cosmetic: an empty circle list would have meant NO waves). Wired in
  crates/content/src/eastern_kingdoms/sunken_temple.rs: IN_PROGRESS raises the circles
  (`MapEffect::RespawnGameObject { entry: 148998 }`, sunken_temple.rs:419 — the -1800 uptime equals
  upstream's 30*MINUTE override exactly), FAIL sweeps them (`DespawnGameObject`, :434), and the
  Atalarion summon raises the Idol of Hakkar + big lights (:303-308). `on_object_create` now
  dedupes the circle guid list (:599) — a re-raise after a FAIL sweep re-fires the hook with the
  same stable guid (upstream collects once at grid load). Pinned by
  `ringing_the_gong_raises_the_evil_circles`, `a_wipe_sweeps_the_evil_circles`,
  `a_re_raised_circle_is_collected_once`, `summoning_atalarion_raises_the_idol_and_the_big_lights`.
  Suspected upstream dead code, replicated by omission: `HakkarSummoned` (the circle sweep at
  avatar-summon) is registered for spell 12948 ("Avatar of Hakkar is summoned",
  sql/scriptdev2/spell.sql:63), but nothing in the C++ or the paired classic-db ever casts 12948
  (all dbscripts/EventAI/spell_template trigger paths checked) — upstream's circles also just ride
  out their 30-min window on a kill.
  Resolution: the dead path is not mirrored any more. `HakkarSummoned` (12948) is ported and bound
  by id and by `spell_hakkar_summoned`, so a cast of it sweeps the circles within 40 yd as
  upstream's does (`the_avatar_summoned_spell_sweeps_the_nearby_evil_circles`). That nothing in the
  1.12 data casts 12948 is a data fact, not a code bug: no oracle names a caster, so none is
  invented, and on a normal run the circles still ride out their window.
  RESIDUALS (shared-surface, not touched): (1) the per-statue small green light — upstream raises
  the *nearest* 148883 per correct statue; the module's `set_go_state` fallback is inert while the
  lights sit dormant, and an entry-keyed raise would wrongly light all six on the first statue.
  Needs an EventCtx guid-keyed raise + dormant-aware nearest search (the ScriptCtx pair
  `raise_gameobject` / `nearest_gameobject_with_flag` from 3d79b9e0 is the template — world.rs
  seam, orchestrator-serial). (2) idol/big-light raise window is each spawn's own -43200 (12 h)
  vs upstream's 30-min override — exact match needs an optional `despawn_secs` on
  `MapEffect::RespawnGameObject` (scripts.rs + world.rs). (3) nuance: a >30-min ritual's circles
  auto-expire here and later waves stop (summon-at-object is a no-op on a despawned GO); upstream's
  grid lookup keeps summoning at the despawned circles' positions.

# Flagged (needs judgment)

- **F-1 — dbscript source/target swap for goober events.** Upstream `StartEvents_Event(map, id,
  player, go)`; Rust `use_goober` passes source=GO, target=player (world.rs:72930). For the audited
  rows (2488: absolute-coords summon + 150yd buddy; 2609 comes via SEND_EVENT with caster=player =
  faithful) the outcome is identical — I could not construct a diverging ZF/ST input — but any future
  event row using source-as-player semantics (TALK source, buddy flags) silently shifts. Folding the
  swap into MH-1's fix is cheap now, disruptive later; needs a decision + a pass over existing
  goober-event rows that may have been authored against the swapped convention (the 37b6bc62 fix
  exists BECAUSE the gong is the source in Rust — upstream never had that problem since the player
  was the source).
- **F-2 — ZF End Door opens on the pyramid bosses' deaths.** Upstream opens the End Door ONLY via
  Weegli's barrel (wp script 760713: cmds 15/13/40 — all implemented) or pre-opens on reload;
  `SetData(TYPE_PYRAMID_EVENT, DONE)` does NOT touch the door (instance_zulfarrak.cpp:91-97).
  zulfarrak.rs:87-89 pushes `UseDoorOrButton(GO_END_DOOR)` on DONE and its doc claims this is
  upstream behavior (it is not). It's a player-friendly fallback (door can't softlock if Weegli is
  dead) — decide whether to keep the leniency (then fix the doc/provenance) or mirror upstream.
  Resolution: decided for upstream, which is not a bug here: CMaNGOS and vMaNGOS both leave the
  End Door to Weegli (his barrel 141612 casts 11195 `Blow Zul'Farrak Door` at it, the data chain
  intact: `spell_script_target` 11195 → 146084, `GameObjectActions` 12 `DESTROY` ported); a
  Weegli who dies leaves the door shut on both cores too. The DONE arm no longer opens the door
  (`zulfarrak.rs`); the reload arm still does, as upstream's `OnObjectCreate` does. The test that
  pinned the leniency was rewritten as
  `both_pyramid_bosses_dying_completes_the_pyramid_but_leaves_the_end_door_to_weegli`.
- **F-3 — suppression approximation edge.** sunken_temple.rs resets `suppressors_alive = 0` on FAIL
  while previously summoned Suppressors may still be alive on the map (upstream keeps the trash and
  its channeled aura). A restarted ritual can count flames past a live leftover Suppressor. The whole
  aura-less model is a declared approximation (module doc); tightening it means either a
  creature-alive query verb for MapScript or despawning leftover event trash on FAIL.
- **F-4 — 5-man instance save/restore.** All three upstream instances SaveToDB their encounter
  states; the Rust `persisted_state` default (scripts.rs:1259-1264) documents 5-mans as never saved.
  Architecture seam, consistent across the port — but it means a server restart mid-run reopens
  nothing (ZF end door, Jammal'an barrier pre-open paths are dead code without it). Judgment call,
  not per-instance.

# Item-startquest occurrences (P5 — list only, engine gap tracked separately)

- Zul'Farrak: item 8623 "OOX-17/TN Distress Beacon" → quest 351 (drops from ZF Sandfury trash loot).
- Sunken Temple: item 10454 "Essence of Eranikus" → quest 3373 (Shade of Eranikus's chest/loot —
  the dungeon's capstone quest; highest-value P5 case of the three).
- Maraudon: none (both scepter quests are NPC-given; verified via loot-join query).

# Verified-faithful (checked, holds)

- **ZF gong P1 fix end-to-end** (the assigned re-verification): mallet 9240 use-spell 11434 =
  OPEN_LOCK_ITEM (Spell.dbc fields 61-63), `open_lock` GOOBER routing (world.rs:77725-77734),
  `use_goober` fires event 2488, non-consumable (data5=0) gong survives to be the +2s/+3s source
  (37b6bc62 diff read); dbscripts 2488 cmds 10/20 both implemented; Gahz'rilla EventAI rows exist (3).
- **ZF end-door compound**: Nekrum+Sezz'ziz cross-check → TYPE_PYRAMID_EVENT DONE and reload
  pre-open mirror instance_zulfarrak.cpp:81-97 + OnObjectCreate; unit tests pin it.
- **ZF Zumrah**: timers (1000 / 6-30s / 7-20s / 10-15s), 9yd LoS wake, temp-faction 14 +
  immune-flag toggle, JustSummoned pile-on all match boss_zumrah.cpp line-for-line; the
  shallow-grave zombie raise is a genuine data-block (0 spawns of GO 128403 on map 209 — same
  outcome as upstream's SelectNearbyShallowGrave returning null; upstream itself notes trap 128972
  is missing).
- **ZF prisoner event DB chain is executable**: cmds 32 (PAUSE_WAYPOINTS, world.rs:46335 — the
  dispatch brief's implemented-list omitted it), 13 (ACTIVATE_OBJECT, world.rs:46221), 45, 22, 29,
  25, 0, 11, 10, 20 all present; crew movementtype=2 with waypoint self-pause scripts (760401/760701
  cmd 32=1) fire via `fire_patrol_arrival` (world.rs:45098-45123). Gossip scripts 94001/94101 +
  relay 3 (Weegli bombing) rows all use implemented commands. No rows in the three instances use an
  unimplemented command id — the brief's "list divergent command ids" set is empty.
- **Maraudon spew loop**: 60s cadence, 10-min larva despawn, spew position, stop-on-DONE match
  instance_maraudon.cpp; Noxxion AI + `NoxxionSpawnsAura` (21708 apply-summon/fade-selectable) match
  boss_noxxion.cpp; both registered (lib.rs:484/887/1359).
- **Maraudon Celebras/Theradras**: fully EventAI-driven upstream (no C++ script) — action 32
  SUMMON_ID (Redeemed 13716 / Zaetar's Spirit 12238 on death) is implemented
  (world.rs:58310, creature_ai_summons loaded); scepter quest 7046 just rewards item 17191 (no
  ritual script exists in the classic oracle — the vmangos ritual is NOT the baseline).
- **ST protectors → Jammal'an gate**: count-on-create, all-six-dead barrier drop + intro yell +
  immunity clears, Jammal'an-death → Eranikus wake, evade re-clears immunity — all match; unit
  tests pin the gate. Statue ORDER logic + Atalarion single-summon guard match ProcessStatueEvent
  (dead only because of MH-1's dispatch gap, not its own logic).
- **ST Avatar ritual internals**: wave cadence (first wave all circles + Bloodkeeper, 50s gap, then
  1-3 summons at 75/95 splits, 30% Bloodkeeper re-roll), 20s suppression grace, suppressor 15-45s
  timers, evade→FAIL — all match the C++ Update/SetData; evil circles ARE collected (placement
  policy spawns them despite -1800 — refuted my "empty circle list" hypothesis).
- **ST Malfurion + Eranikus areatrigger**: at 4016 bound, quest gates (8555 rewarded, 8733 not
  rewarded/complete), single-summon via TYPE_MALFURION, speech timings/emotes match npc_malfurionAI.
- **Graveyards (P6)**: game_graveyard_zone rows exist for all three ghost zones (1477→108 ZF,
  2100→31 Maraudon, 1417→108 ST); no world_safe_locs rows on the instance maps themselves — matches
  upstream's continent-side graveyard resolution.
- **SummonHakkar spell script** (12639 → morph to 8443 + spawn yell) bound at lib.rs:705; Shade
  despawn-on-FAIL, door toggles on IN_PROGRESS/FAIL faithful.

# Acknowledged divergences

- Suppression-aura-as-live-count approximation (module doc declares it; MapScript can't read auras).
- Engine policy: untriggered negative-spawntime GOs place at load — SUPERSEDED 2026-07-02 by
  3d79b9e0 (they now park dormant, upstream spawnedByDefault=false); MH-11's choreography rides
  the new raise/sweep seam (see its Resolution).
- 5-man no-save default (F-4) — documented trait-level design.

# Deferred (tracked)

- Item `startquest` engine gap (P5) — handoff pattern 5, "needs a design call", being designed
  separately; occurrences listed above.
- (Nothing else in this slice appears on UPSTREAM_SYNC.md "Missing — owners" lists.)

# Ledger & tag discrepancies

- UPSTREAM_SYNC.md:79 describes the ST statue puzzle and Avatar of Hakkar ritual in present-tense
  working detail — both are unreachable (MH-1). Ledger overstates.
- zulfarrak.rs module doc (lines 6-11) defers the combat/evade tracking and pyramid march on "the
  MapScript has no aggro/evade hook" — stale; scripts.rs has had `on_creature_enter_combat` /
  `on_creature_evade` / `update` / positioned `on_creature_create` for some time.
- zulfarrak.rs:87-89 doc claims the End Door open-on-DONE ports upstream — upstream has no such arm
  (F-2); the provenance is wrong even if the behavior is kept.
  Resolution: the behaviour is gone with F-2 and the module doc now describes the reload arm only.
- maraudon.rs module doc (lines 5-8) claims the trap→instance bridge doesn't exist — stale
  (on_object_use / on_loot_state_change exist); the real gap is open_lock's TRAP fall-through (MH-6).
- sunken_temple.rs doc line 18 calls the wrong-statue Atal'ai trap (177484/177485/148837 — a damage
  punishment) "cosmetic" — it's a mechanic, though minor; `gameobject_self_use`/`trigger_linked_trap`
  suggest the claimed "no activation path" is also stale.
- crates/content/src/lib.rs:1027 documents the goober→native-event dormancy for event 747 only; the
  same dormancy silently applies to the six ST statues + ST gong bound right below it (MH-1).

# Out of scope

None encountered (no Eluna/PlayerBot/SOAP/AHBot symbols in this slice).

# Coverage

- C++ files read in full: instance_zulfarrak.cpp, zulfarrak.cpp, zulfarrak.h, boss_zumrah.cpp,
  instance_maraudon.cpp, maraudon.h, instance_sunken_temple.cpp, sunken_templeScripts.cpp,
  sunken_temple.h (partial: GameObject.cpp goober/Use arms, ScriptMgr.cpp cmd 32,
  WaypointMovementGenerator). boss_noxxion.cpp covered via the Rust mirror + constants check.
- Rust counterparts: zulfarrak.rs, maraudon.rs, sunken_temple.rs (full), world.rs GO-use/open_lock/
  dbscript/event-dispatch/placement paths, scripts.rs MapScript trait + MapEffect set, lib.rs
  registrations.
- DB oracles queried: gameobject/_template, dbscripts_on_event/_gossip/_relay/_creature_movement,
  creature/_movement_template, creature_ai_scripts, item_template (startquest/keys),
  quest_template, game_graveyard_zone. DBC: Spell.dbc (11434, 10738, 12479/80/83, 12535, 12639).
- Not verified live (flagged for the live session): Gahz'rilla's cmd-20 pool-exit waypoint walk for
  a temp summon; Weegli's barrel chain visually blowing the End Door; whether the 5875 client blocks
  bare-hand gong clicks via the goober lockId (server-side neither impl checks — parity holds either
  way).
- Tests run: none (read-only audit; module unit tests inspected, not executed).

### Fix history (2026-07-02, wave 4)
HISTORICAL. Re-verified 2026-08-02 and moved into each finding's own `- Resolution:` bullet with
today's `file:line`; one claim below was wrong and is corrected there (MH-5's search radius is 80 yd,
not ~61).

MH-2/MH-3/MH-4/MH-5 all FIXED on main (fixer interrupted before writing these notes; completed
by the orchestrator — bindings added for events 2488/2609, spell 10738, areatrigger 1447):
- MH-2: `GongOfZulfarrak` consumes event 2488 and the instance runs the dbscript summon row
  natively on the 2 s clock, gated on the Gahz'rilla slot (combat/evade/death now tracked for
  all eight bosses via `encounter_slot`), so a second ring cannot stack a second boss.
- MH-3: `UnlockingSpell` vetoes spell 10738's SEND_EVENT unless TYPE_PYRAMID_EVENT is untouched
  (the lock still opens); `UnlockingEvent` marks the event started. One-shot per instance.
- MH-4: the instance `update` marches a summoned trapped troll to a random point within 4 yd of
  Sergeant Bly on upstream's re-arm cadence (`urand(0,2) ? urand(3000,10000) : 1000`).
- MH-5: `AntusulChamberTrigger` (areatrigger 1447) sends Antu'sul at a living crossing player
  while his slot is untouched/wiped; the search is source-anchored (~61 yd), noted in-code.
