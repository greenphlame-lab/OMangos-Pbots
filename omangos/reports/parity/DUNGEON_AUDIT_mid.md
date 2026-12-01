---
instances: Scarlet Monastery (map 189, all four wings), Razorfen Downs (map 129), Uldaman (map 70)
rust: crates/content/src/eastern_kingdoms/scarlet_monastery.rs, kalimdor/razorfen_downs.rs, eastern_kingdoms/uldaman.rs, engine crates/world-core/src/world.rs
oracle: ../mangos-classic/src/game/AI/ScriptDevAI/scripts/{eastern_kingdoms/scarlet_monastery,kalimdor/razorfen_downs,eastern_kingdoms/uldaman}
checked: 2026-07-02
verdict: 6 confirmed findings (1 critical general-engine, 2 broken-visible content, 2 broken-subtle, 1 cosmetic-subtle) + 3 minor/flagged
---

# Dungeon mechanics audit — SM / RFD / Uldaman

Every claim below was verified against the actual C++ (file:line), the actual Rust
(file:line), and the live DB (`vanilla` schema). All dbscripts rows touching these three
instances use only implemented command ids — **no engine-gap command rows found**
(checked: `dbscripts_on_go_use` guids 1890030/35/43; `dbscripts_on_go_template_use`
124371 + 113757; `dbscripts_on_relay` 9000/9001/9002; `dbscripts_on_creature_death` 4543;
commands seen: 0, 10, 11, 15, 20, 28, 29, 31, 36 — all in the implemented set).
EventAI event types (0,1,2,4,5,6,7,8,9,11,14,16,21,24,25,27,28,33) and action types
(1,11,22,25,28,38,40,47,53,54,56,57) used by creatures on maps 189/129/70 are all
supported by `crates/world-core/src/ai.rs`.

# Findings

## MID-1: Instance doors with autoCloseTime=0 snap shut after 1 second [critical, general-engine, pattern: NEW — "door auto-close vs. hold-open"]
- Category: doors/gates. Affects both SM and Uldaman (and every other instance using `MapEffect::UseDoorOrButton`).
- Oracle: `GameObject.cpp:1392` `UseDoorOrButton` sets `m_cooldownTime = now + time_to_restore` where
  `time_to_restore = GetAutoCloseTime()` (data2/0x10000); `GameObject.cpp:544` only resets when
  `GetAutoCloseTime() != 0`: **an autoclose-0 door stays open forever** until the script calls
  `DoUseDoorOrButton` again (sc_instance.cpp:15-32 — READY→use, ACTIVATED→reset, i.e. a toggle pair).
- Rust: `crates/world-core/src/world.rs:74055` `let restore = (object.data[2] / 0x10000).max(1);` then
  unconditionally pushes into `door_resets`; the drain at world.rs:33652-33661 toggles the door back.
  So every autoclose-0 door opened by `use_door_or_button` (the `MapEffect::UseDoorOrButton` handler
  at world.rs:73025, and the direct player-click DOOR arm at world.rs:72520) **closes ~1s later**.
- DB evidence: all script-driven doors here have data2 = 0 — SM 104600 High Inquisitor's Door,
  104591 Chapel Door, 97700 Secret Door, 101854 Herod's Door; Uldaman 124367/141869 Temple Doors,
  124369 The Ancient Vault, 124372 Seal of Khaz'Mul (query: gameobject_template.data2 for those entries).
- Concrete breakage: Uldaman temple doors and the Ancient Vault open for 1 second on
  encounter completion, then shut permanently (lock 85/86 = no player-openable way) → loot/progression
  sealed even when the events are done right. SM: Whitemane door shuts 1s into the Cathedral pull
  (Whitemane paths into a closed door; players can't chase); a Scarlet-Key/lockpicked wing door
  (Herod's/Chapel, lock 299) re-locks 1s after opening instead of staying open.
  (The three SM lever/torch chains are unaffected — they go through dbscripts cmd 11 with explicit
  reset times 15/20/300s → `change_door`.)
- Why not refutable: `.max(1)` forces a reset entry for data2=0; the reset drain has no filter; the
  oracle's reset branch is explicitly gated on nonzero autoCloseTime. Dates to the original GO-types
  commit 60211446 (2026-06-10), predating instance-door content.
- Suggested fix (general-engine): only schedule a `door_resets` entry when `data2/0x10000 != 0`;
  make a repeat `use_door_or_button` on an already-toggled autoclose-0 door toggle it back (the
  cmangos use/reset pair), so instance FAIL-branch "reopen/close" calls keep working. Watch the
  `door_resets`-membership guard at world.rs:74041 — after the fix an autoclose-0 door must not be
  left permanently "in use".
- Resolution: FIXED (2026-07-02, crates/world-core/src/world.rs). `door_resets` is now
  `Vec<(Option<Instant>, ObjectGuid)>`: `use_door_or_button` schedules `Some(now + secs)` only
  when `data2/0x10000 != 0` (new pure helper `door_auto_close`) and pushes a `None` "latched"
  entry otherwise, so the membership guard still models `GO_ACTIVATED` and a player re-click
  stays a no-op while the door never auto-closes. The tick drain (`due_door_resets`) skips
  `None` deadlines. `reset_door_or_button` gained upstream's loot-state guard (no-op unless
  activated) and cancels the entry itself (`m_cooldownTime = 0`), so an autoclose-0 door is
  not left permanently "in use". `MapEffect::UseDoorOrButton` now implements the
  `ScriptedInstance::DoUseDoorOrButton` use/reset toggle pair (activated → reset), so instance
  FAIL-branch reopen/close calls work. `change_door` (dbscripts 11/12, 15s floor untouched)
  pushes `Some` and its close arm cancels a pending auto-close. Tests:
  `autoclose_zero_door_schedules_no_reset`, `sub_unit_autoclose_also_schedules_no_reset`,
  `nonzero_autoclose_door_recloses_after_data2_seconds`, `latched_door_is_never_due_for_reset`,
  `scheduled_door_comes_due_once_its_delay_elapses`.

## MID-2: Uldaman Altar of the Keepers event unhandled — Stone Keepers unkillable, temple doors never open [broken-visible, Uldaman, category: altars + doors]
- Oracle: `instance_uldaman.cpp:192-206` `StartEvent(EVENT_ID_ALTAR_KEEPER=2228)` → `SetData(TYPE_ALTAR_EVENT, IN_PROGRESS)`
  → `Update` (l.266-306) rouses one stoned keeper every 5s (`RemoveAurasDueToSpell(SPELL_STONED)` + AttackStart on the
  starter), each keeper death re-arms the 5s cooldown (l.253-264), evade resets (l.246-251), last keeper death → DONE →
  both temple doors open (l.93-98).
- Data chain: GO 130511 "Altar of The Keepers" (type 18, 3 participants, spell 11568) → Spell.dbc 11568 = SEND_EVENT
  misc 2228 (verified by parsing Spell.dbc). Stone Keepers 4857 (4 spawns on map 70) carry `creature_template_addon`
  aura 10255 "Stoned"; the ported `Stoned` AuraScript (crates/content/src/world_scripts/spell_scripts.rs:150-203,
  registered lib.rs:925, applied through the full cast pipeline by `apply_addon_auras`, world.rs:32844) sets
  IMMUNE_TO_PLAYER + IMMUNE_TO_NPC + UNINTERACTIBLE + root.
- Rust: event 2228 has **no registration** (lib.rs registers only 2268, l.1038, and its own comment admits 2228 is
  undriven) and `dbscripts_on_event` has no 2228 rows. So the ritual completes, spell 11568 fires SEND_EVENT 2228
  (world.rs:38357 dispatch), and nothing happens. The keepers stay stoned/immune forever, `keepers_fallen` never
  moves, `TYPE_ALTAR_EVENT` never reaches DONE, doors 124367/141869 never open.
- The module doc's premise (uldaman.rs:5-11, "the keepers are simply fought as normal mobs and the doors open on
  the last keeper's death") is FALSE — they are immune statues. Front-door progression past the Temple Hall is
  hard-blocked (the back entrance still bypasses it).
- Suggested fix (content-specific): register an EventScript at 2228 that stores the starter and drives the
  one-keeper-per-5s awaken loop (remove Stoned + start_attack starter; evade → reset), e.g. by giving the keepers a
  small CreatureScript notified in sequence, mirroring the ArchaedasAi break-free approach the port already uses for
  event 2268. Also update the stale module doc.
- Resolution: FIXED (2026-07-02, crates/content/src/eastern_kingdoms/uldaman.rs + lib.rs bindings only).
  Full port of the keeper event, split across the module's three surfaces:
  - `EventAltarKeeper` (uldaman.rs:263, registered at 2228, lib.rs:1043) — `StartEvent`: hands every Stone
    Keeper within 100 yd of the ritual's activator the starter via `EventCtx::notify` (sender = the SEND_EVENT
    caster, the same verified 2268 path — GO 130511 type 18, spell 11568, confirmed in `gameobject_template`),
    then flips `TYPE_ALTAR_EVENT` NOT_STARTED → IN_PROGRESS. The starter notify runs before the state gate,
    matching upstream's unconditional `m_playerGuid` write.
  - `InstanceUldaman` (uldaman.rs:58) — `m_lKeepers` is now a guid list with dead/engaged tracking
    (`on_creature_create`/`on_creature_enter_combat`/`on_creature_evade`/`on_creature_death`);
    `set_data(IN_PROGRESS)` runs `DoResetKeeperEvent` (`MapEffect::RespawnCreature` for the fallen) and arms
    the 5 s pulse; `update` (the ported `instance_uldaman::Update`) picks the first alive, out-of-combat keeper
    and sends `MapEffect::NotifyCreature{AWAKEN}`; each non-final keeper death re-arms 5 s, the last death →
    DONE → both temple doors; any keeper evade → `SetData(NOT_STARTED)` (respawn dead, tally cleared).
  - `StoneKeeperAi` (uldaman.rs:282, bound by entry 4857 — lib.rs:644 — no ScriptName upstream; its Trample/Self-Destruct
    EventAI is preserved, native scripts and EventAI coexist) — on the AWAKEN notify: starter-if-alive, else
    first living non-GM player within 50 yd, else `SetData(TYPE_ALTAR_EVENT, NOT_STARTED)`; then sheds Stoned
    and `start_attack`s the target.
  Module doc's false "fought as normal mobs" premise rewritten (uldaman.rs:1-11). Tests (uldaman.rs mod tests):
  `the_altar_event_rouses_one_stoned_keeper_per_pulse`,
  `a_keeper_death_arms_the_next_awakening_skipping_the_fallen_and_fighting`,
  `a_keeper_evade_resets_the_altar_event_and_respawns_the_fallen`, plus the updated door test.
  ADJACENT BUG found while fixing (load-bearing for MID-2): the Stoned (10255) flag unwind upstream rides the
  removal recast of **10254** (`Spell::EffectDummy` case 10254 "Stone Dwarf Awaken Visual",
  SpellEffects.cpp:433 — clears IMMUNE_TO_PLAYER|IMMUNE_TO_NPC|UNINTERACTIBLE + root), and that dummy is
  scripted NOWHERE in the engine (`dummy_effect` world.rs:38852 falls through to "dummy spell effect not
  scripted") — so every awakened statue kept its immunity flags, including the Archaedas vault warders the
  earlier audit passed. Fixed inside the allowed file via `shed_stoned` (uldaman.rs:369), used by both the
  keeper awaken and `awaken_statue`. RESIDUALS — RESOLVED 2026-07-02 (follow-up dispatch): (1) the 10254
  unwind now lives as the `StoneDwarfAwakenVisual` SpellScript
  (crates/content/src/world_scripts/spell_scripts.rs:222, registered at 10254 in lib.rs:921) — the dummy
  acts on the *caster* when it is a creature, exactly upstream's `case 10254` on `m_caster` (the recast is
  always the statue's self-cast), so the natural-removal recast chain (Stoned expiry/death → 10254 →
  flags+root off) is complete; (2) blackrock_depths.rs:3118 (the Ironhand Guardian wake; the audit's :2841
  had drifted) now calls the shared `spell_scripts::shed_stoned` (spell_scripts.rs:240 — remove 10255 +
  the full flag-bundle unwind), because a *scripted* `ctx.remove_aura` does not replay the AuraScript
  `on_remove` recast (the engine dispatches `on_remove` only on Expire/Death, world.rs:41858/55714); the
  BRD vault constructs' flag-based inert model (blackrock_depths.rs:1990) was verified separate and left
  untouched. `uldaman.rs`'s instance-side `shed_stoned` stays as shipped. Pinned by
  `stoned_removal_recast_and_flag_bundle_match_upstream` (spell_scripts.rs tests).
  Suspected upstream bug, NOT replicated: upstream `StartEvent` overwrites
  `m_playerGuid` for BOTH altars, so ritualing the *Archaedas* altar mid-keeper-event retargets the keeper
  awakens; unreachable here (keepers hold their own starter and the Archaedas altar is out of notify range).
  Resolution: not replicated, and now filed in `docs/porting/UPSTREAM_BUGS.md` (One starter is
  kept for both Uldaman altars). No code change: the port keeps the keeper event's starter apart
  from Archaedas's.

## MID-3: SM Corrupted Ashbringer cathedral event chain not ported [broken-visible (event never triggers), SM Cathedral, category: areatrigger gate + boss event]
- Oracle, three unported native pieces (the DB side is present and healthy):
  1. `instance_scarlet_monastery.cpp:192-201` `at_cathedral_entrance` (areatrigger **4089**, gated on carrying item
     **22691** Corrupted Ashbringer, alive, non-GM) → `SetData(TYPE_ASHBRINGER_EVENT, IN_PROGRESS)` + simulated yell
     -1189036 by Mograine.
  2. `instance_scarlet_monastery.cpp:144-160` ASHBRINGER IN_PROGRESS side effects: chapel door use, despawn
     out-of-combat Whitemane, faction-35 swap of all tracked cathedral scarlets (entries 4294/4295/4298/4299/4300/
     4301/4302/4303/4540/4542 + Mograine), plus `OnCreatureRespawn` (l.87-93) re-faction while in progress.
  3. `boss_mograine_and_whitemane.cpp:197-215` Mograine `SpellHit` on **28441** (AB Effect 000, the 5s periodic the
     item aura 28282 triggers — verified in Spell.dbc: 28282 eff3 = periodic-trigger 28441 @5000ms) → starts relay
     **9001** (kneel + summon Highlord Mograine 16440 + scene) and sets ASHBRINGER DONE. (Plus the `ABEffect000`
     LOS target filter, l.203-212.)
- Rust: `scarlet_monastery.rs` has only the passive instance surface (slot + chapel-door open on IN_PROGRESS +
  pre-open on late spawn). **Nothing ever calls `set_data(TYPE_ASHBRINGER_EVENT, …)`** — grep for 4089/22691/28441/
  9001 finds no driver; `MograineAi::spell_hit` (l.499-505) handles only Scarlet Resurrection. The module doc claims
  the drivers are "separate units" — they do not exist.
- What DOES work already: item aura 28282→28442 is ported (world_scripts/item_scripts.rs:171-197); the trash and
  Fairbanks EventAI reactions to 28441 spell-hits (relay 9000 kneel + relay 9002 Fairbanks gossip/transform,
  creature_ai_scripts rows 429401…454208) are data-driven and the runtime supports event 8 + action 53. So a
  Corrupted Ashbringer wielder today gets kneeling trash but no door, no friendly cathedral, no Mograine scene.
- Reachability: 22691 drops from Naxx's Four Horsemen chest; Naxx is in the port.
- Suggested fix (content-specific): bind areatrigger 4089 (engine has `dispatch_area_trigger_script` with the player
  param) → item-count gate → instance IN_PROGRESS + faction-swap/despawn MapEffects; add the 28441 arm to
  `MograineAi::spell_hit` (`ctx.start_relay(9001)` — the verb exists — + set DONE); add the respawn re-faction hook.
- Resolution: FIXED (2026-07-02, crates/content/src/eastern_kingdoms/scarlet_monastery.rs + lib.rs bindings).
  All three pieces:
  1. `CathedralEntrance` `AreaTriggerScript` (scarlet_monastery.rs:255-278, bound at 4089 in lib.rs
     `area_triggers`) — GM + `has_item_count(22691, 1)` gates (the alive gate is the dispatcher's,
     world.rs:71203), NOT_STARTED check, then `map_set_data(TYPE_ASHBRINGER_EVENT, IN_PROGRESS)`.
  2. Instance IN_PROGRESS side effects (scarlet_monastery.rs `set_data` TYPE_ASHBRINGER_EVENT arm):
     chapel-door use + `ForcedDespawnCreature(Whitemane)` (alive- and combat-gated) +
     `SetCreatureFaction{35}` for every tracked guid (entries 4294/4295/4298/4299/4300/4301/4302/
     4303/4540/4542 + Mograine, collected in `on_creature_create`; the map-side effect is alive-gated,
     world.rs:73387) + the `MonsterScriptText` yell -1189036. In-combat actors are skipped via
     hook-maintained bookkeeping (`on_creature_enter_combat`/`on_creature_evade`/`on_creature_death`
     feeding an `in_combat` set — the pure script's stand-in for upstream's live `IsInCombat()`).
     The `OnCreatureRespawn` re-faction rides `on_creature_create` (the Rust hook fires on respawn
     too, world.rs:32816): a tracked scarlet (re)spawning while IN_PROGRESS gets the faction-35 effect.
  3. `MograineAi::spell_hit` 28441 arm: gated on ASHBRINGER == IN_PROGRESS, plays the confession and
     sets DONE. **Relay 9001 is replayed natively** (same rows, same delays: face+stand at 0, broadcast
     text 12390 at 2s, kneel at 3s, Highlord Mograine 16440 summon at 5s w/ 60s OOC despawn at
     1065.13/1399.35/30.7637) rather than via `ctx.start_relay(9001)`: the verb pins the relay target
     to the source creature (world.rs:3427), and two 9001 steps are target-dependent — the SET_FACING
     step (would face atan2(0,0)=east) and text 12390's `$N`/`$g` (would name Mograine himself, not the
     wielder). `MograineAi::tick_ashbringer_confession` carries the beats.
  Tests: `ashbringer_event_turns_the_cathedral_friendly_and_despawns_whitemane`,
  `embattled_actors_are_skipped_by_the_ashbringer_sweep`,
  `a_dead_whitemane_is_not_despawned_by_the_ashbringer_event`,
  `a_scarlet_respawning_mid_ashbringer_event_spawns_friendly` (scarlet_monastery.rs mod tests).
  RESIDUALS (shared files, not touched): (1) a `start_relay_with_target(id, target)` ScriptCtx verb
  (world.rs, next to `start_relay`) would let relay 9001 run data-driven — then the native beats in
  `MograineAi` collapse to one call; (2) the `ABEffect000` LOS target filter
  (instance_scarlet_monastery.cpp:203-212, `OnCheckTarget` for 28441) belongs in
  world_scripts/spell_scripts.rs (outside this dispatch's file scope) — without it the periodic can
  hit scarlets through walls; (3) upstream's `DoOrSimulateScriptText` yells even if Mograine is dead —
  `MapEffect::MonsterScriptText` needs a live creature, so a dead Mograine stays silent (noted in the
  code comment; the event is moot with him dead).

## MID-4: Chest opened via the Opening spell skips its go-template dbscripts / native GO-use script / linked trap [broken-subtle→visible, general-engine, pattern P4 residual]
- Oracle: `SpellEffects.cpp:2148-2151` (SendLoot CHEST) calls `gameObjTarget->Use(m_caster)`;
  `GameObject.cpp:1446-1448` Use() runs the native OnGameObjectUse + `ScriptsStart(GAMEOBJECT_TEMPLATE, entry, …)`
  for every type, and the CHEST arm (l.1506-1524) also fires `TriggerLinkedGameObject` (data7) + the data6 event.
- Rust: `open_lock` (world.rs:77717-77788) routes CHEST to `use_chest` + `open_chest_loot` only. `use_chest`
  (world.rs:77796) covers the data6 event + ACTIVATED loot-state (the dfba0d3a fix) but NOT
  `dispatch_go_use_script`, NOT `start_dbscript(ScriptKind::GoTemplateUse, …)`, NOT the linked trap. Since a real
  1.12 client opens chests by casting Opening (never plain CMSG_GAMEOBJ_USE), the full-featured chest arm in
  `gameobject_use` (world.rs:72513-72516) is dead code for chests.
- Concrete in-slice breakage: Uldaman **Shadowforge Cache 113757** — `dbscripts_on_go_template_use` rows summon two
  Shadowforge Ambushers 7091 (cmd 31 terminate-if-alive + 2× cmd 10); the ambush never fires. (Lock 43 chest,
  spawned on map 70.) Any other chest in the game with template-use scripts or a data7 linked trap has the same hole.
- Suggested fix (general-engine): make `open_lock`'s chest arm mirror `gameobject_use` — run
  `dispatch_go_use_script` + GoTemplateUse dbscript (gated on the script-consumed flag) + `trigger_linked_trap`
  before `use_chest`/`open_chest_loot`.
- Resolution: **FIXED** 2026-07-02 — stronger than mirroring: `open_lock`'s chest arm now *is* the
  `gameobject_use` pipeline. `open_lock` (world.rs:77886) routes per the pure `open_lock_route`
  (world.rs:84627, = `Spell::SendLoot`'s type switch); a CHEST falls through the skill gate and then
  calls `self.gameobject_use(caster, target)` (world.rs:77957-77964), which runs
  `dispatch_go_use_script` → `map_script_on_object_use` → plugin GO-use event → GoTemplateUse
  dbscript (gated on script-consumed, source=user/target=GO) → `trigger_linked_trap` (data7) →
  `use_chest` (data6 + ACTIVATED) → `open_chest_loot`, each exactly once. The Shadowforge Cache
  ambush now fires on the Opening cast. Tests: `open_lock_routes_a_chest_through_the_full_use_pipeline`
  + 4 route siblings (world.rs:87074+).

## MID-5: Uldaman Ancient Treasure not gated on Archaedas [broken-subtle, Uldaman, category: boss reward / GO respawn]
- Oracle: `instance_uldaman.cpp:113-118` — TYPE_ARCHAEDAS DONE → `DoRespawnGameObject(GO_ANCIENT_TREASURE=141979, HOUR)`.
  DB: guid 700187, `spawntimesecs = -14400` (script-raised only; despawned by default).
- Rust: `uldaman.rs:80` defers with "no respawn-gameobject effect" — stale: `MapEffect::RespawnGameObject` exists
  (scripts.rs:865, world.rs:73170) but only pulls forward already-pending respawns; and the GO loader
  (world.rs:31870-31917) keeps a negative-spawntime object PLACED at load unless a *dbscripts* RESPAWN_GAMEOBJECT
  step targets it. Net effect today: the Ancient Treasure chest is **up from instance creation** — lootable without
  touching Archaedas — instead of appearing only after the kill for one hour.
- Suggested fix: extend the dormant-at-load set to include respawn targets declared by the map's `MapScript` (a
  parallel to `script_store.respawn_gameobject_targets()`), have `RespawnGameObject` also raise dormant objects,
  then emit it from `set_data(TYPE_ARCHAEDAS, DONE)`. Content + a small engine hook.
- Resolution: FIXED for the content half (2026-07-02, crates/content/src/eastern_kingdoms/uldaman.rs).
  `set_data(TYPE_ARCHAEDAS, DONE)` (uldaman.rs:112-121) now queues
  `MapEffect::RespawnGameObject { entry: GO_ANCIENT_TREASURE }` alongside the vault door — the module's stale
  "no respawn-gameobject effect" claim removed (the effect exists, scripts.rs:865). Test:
  `archaedas_death_opens_the_ancient_vault_and_raises_the_treasure`. RESIDUALS (engine, coupled): (1) the
  dormant-at-load half is finding G-6 — until it lands, the negative-`spawntimesecs` chest is placed at map
  load and the DONE-time effect is a harmless no-op (nothing pending to pull forward); once G-6 parks the
  chest as a pending respawn, this emit raises it. (2) `MapEffect::RespawnGameObject` carries no duration, so
  upstream's `HOUR` re-despawn window (`DoRespawnGameObject(GO_ANCIENT_TREASURE, HOUR)`) is not expressible —
  needs an optional despawn-after field or G-6's dormant model to encode it (noted in the code comment).

## MID-6: Herod's Scarlet Trainee wave doesn't run its corridor path [broken-subtle, SM Armory, category: boss encounter]
- Oracle: `boss_herod.cpp:138-174` `mob_scarlet_traineeAI : npc_escortAI` — each of the 20 summoned trainees starts
  its escort path after `urand(1000, 6000)` ms (`Start(true)`, 12 `script_waypoint` rows for entry 6575 in the DB),
  and the first one to spawn speaks SAY_TRAINEE_SPAWN (-1189035) via `SummonedCreature`.
- Rust: `HerodAi::just_died` (scarlet_monastery.rs:317-329) summons the 20 trainees, but there is **no
  `mob_scarlet_trainee` binding anywhere** (`creature_template.scriptname` = mob_scarlet_trainee; rg finds no Rust
  handler) — they stand stacked on the spawn point until a player walks into aggro range. The module doc admits only
  the say is deferred, not the escort run.
- Suggested fix (content-specific): bind a trainee CreatureScript that starts the entry's script_waypoint escort
  after the random delay (the escort infra + `summoned_movement_inform` verbs already exist), and have Herod's
  first summon speak -1189035.
- Resolution: FIXED (2026-07-02, crates/content/src/eastern_kingdoms/scarlet_monastery.rs + lib.rs binding).
  `ScarletTraineeAi` (scarlet_monastery.rs, bound as `"mob_scarlet_trainee"` in lib.rs `creatures`) —
  `urand(1000, 6000)` start timer rolled once at construction (like the C++ ctor; the empty upstream
  `Reset()` maps to the default no-op `reset`, so an evade does not re-roll), then
  `ctx.start_escort(None, 0)` walks the entry-6575 `script_waypoint` path (12 rows verified in the
  live DB; the engine's escort infra handles combat pauses, matching `npc_escortAI`). Upstream's
  `Start(true)` run flag is not modelled by the escort infra (walk-only scripted moves — documented
  engine idiom, see `ScriptCtx::start_escort`). The first-trainee say -1189035 rides
  `HerodAi::on_summoned` (`m_bTraineeSay` → `trainee_said` + `ctx.creature_text(summon, …)`), firing
  off Herod's corpse exactly like `boss_herodAI::SummonedCreature`. Test:
  `a_fresh_trainee_rolls_its_charge_delay_in_the_upstream_window` (the escort start itself needs a
  live map task; the binding + path data were verified against the DB).

## MID-7 (flagged): SM SetData(FAIL) despawn matrix simplified [cosmetic→subtle, SM Cathedral]
- Oracle `instance_scarlet_monastery.cpp:108-140`: on FAIL — both alive → despawn both with 30s respawn, door use,
  slot NOT_STARTED; Mograine dead → despawn Whitemane (30s), door use, slot stays FAIL; Whitemane dead → despawn
  Mograine, slot stays FAIL (no door use).
- Rust `scarlet_monastery.rs:86-90`: always door-use + slot := NOT_STARTED; nobody despawns (the bosses just evade
  and `reset()` in place). The clean both-alive wipe nets out nearly the same (fresh fight, no 30s vanish). The
  half-dead cases differ in slot state (NOT_STARTED vs FAIL) but BOTH implementations end in a soft-lock until the
  dead boss respawns/instance resets (verified by reading both AIs' guards), so this is a fidelity gap, not a new
  player-visible break. The module doc mis-attributes the despawn to "the boss AI's bookkeeping".
- If fixed: replicate the despawn matrix with `ForcedDespawnCreature`/`RespawnCreature` MapEffects (both exist).

## MID-8 (minor): Doan can Polymorph the main tank [SM Library]
- Oracle `boss_arcanist_doan.cpp:99` `SelectAttackingTarget(ATTACKING_TARGET_RANDOM, 1)` — index 1 skips the
  top-threat target. Rust `ArcanistDoanAi::update` uses `ctx.random_attacker()` (world.rs:2486) which includes the
  victim. The NOT-TOP selection exists only in the EventAI resolver (world.rs:58108). Fix: add a
  `random_attacker_not_top()` ScriptCtx helper and use it here.

## MID-9 (minor/flagged): open_lock DOOR/BUTTON arm skips lock validation [general-engine]
- Oracle `Spell::CheckCast`/CanOpenLock validates lock ways (key item, lockpick skill vs required 175 for lock 299)
  before EffectOpenLock. Rust `open_lock` (world.rs:77725-77735) short-circuits DOOR/BUTTON/QUESTGIVER/SPELL_FOCUS/
  GOOBER straight into `gameobject_use` with no key/skill check, and its skill check for other types only covers
  Skill ways. Exposure with a legit client is limited to under-skilled Pick Lock succeeding on SM's lock-299 wing
  doors (client itself gates the key path); a modified client could open any locked door. Flagged as minor —
  fix is a lock-way validation shared by CheckCast-equivalent and open_lock.

# Checked & faithful (verified, no finding)

SM (map 189):
- Instance script surface: Whitemane-door open on IN_PROGRESS, chapel-door open + late-spawn pre-open on Ashbringer
  IN_PROGRESS, Vorrel yell on Vishas death — matches instance_scarlet_monastery.cpp (modulo MID-1/-3/-7).
- Mograine/Whitemane duo: full phase machine verified line-by-line vs boss_mograine_and_whitemane.cpp — feign at
  1 HP (death prevention + IMMUNE_TO_NPC 0x200 + UNINTERACTIBLE 0x0200_0000 — flag VALUES checked against the C++),
  Whitemane intro run to (1163.11, 1398.86, 32.53), Deep Sleep at 50%, Scarlet Resurrection → SPECIAL → Lay on
  Hands revive → both timers/urand windows match (8400/9600/40000; 13000/22-45k/2-3k/20-30k; 1/50 Dominate roll).
- Herod: aggro charge, cleave/whirlwind windows, 30% Frenzy, 20-trainee death wave at (1939.18,-431.58,17.09),
  600s OOC despawn — matches boss_herod.cpp (MID-6 covers the escort gap).
- Doan: timers, 50% bubble, 1s-delayed Detonation + say — matches (MID-8 covers the poly target).
- Lever/torch door chains (Torch→Secret Door 300s, Lever→Herod's Door 15s, Lever→Chapel Door 20s): data-driven via
  dbscripts_on_go_use cmd 11, guid mapping verified (1890030→1890029 etc.).
- Door start states: no gameobject_addon rows on map 189 (all doors spawn closed); lock ids verified in Lock.dbc
  (85 = script-only, 299 = key 7146 OR lockpicking 175).
- Ashbringer trash/Fairbanks EventAI (relays 9000/9002): rows exist, all commands + event/action types supported.
- Vishas/Vorrel EventAI-driven; Bloodmage Thalnos death-summon (dbscripts_on_creature_death 4543, cmd 10) supported.

RFD (map 129):
- Tuten'kash gong: GO 148917 is a NON-consumable goober (data5=0) → the post-37b6bc62 engine keeps it in the world;
  the module doc's "gong returns on its normal respawn timer" worry is stale — waves 2/3 ring immediately after a
  wave clears. Wave order/counts (8 fiends → 4 reavers → Tuten'kash), ring-while-wave-alive guard, DONE on boss
  death — all match instance_razorfen_downs.cpp. GoUseScript bound at entry 148917 (lib.rs:1195), instance at map
  129 (lib.rs:1365). Acknowledged cosmetic deviations (no run-to-gong MovePoint, no 5yd jitter, no custom anim, no
  NO_INTERACT flag — the guard substitutes) are documented in the module and behavior-neutral.
- Wave summons: `SummonCreatureAt` despawn_ms=0 = dead-despawn (matches TEMPSPAWN_DEAD_DESPAWN).
- Belnistrasz idol ritual escort: ported + registered ("npc_belnistrasz", lib.rs:210; DB scriptname matches);
  phase timings and wave composition match razorfen_downs.cpp.
- Amnennar/Mordresh/Tuten'kash combat AI: EventAI-driven; all event/action ids on the map are supported.
- P5: no startquest items drop in RFD-specific loot (only the world-drop Pendant of Myzrael 4614 → quest 635).

Uldaman (map 70):
- Archaedas altar chain verified END-TO-END: GO 133234 (type 18, 3 participants, persistent) → ownerless-ritual path
  (the 5c87eb5b P3 fix) → first user self-casts 10340 → SEND_EVENT 2268 (Spell.dbc verified) → EventAltarArchaedas
  (lib.rs:1038) → notify carries the activating player as sender (EventCtx::notify, world.rs:566-571) → SPECIAL →
  ArchaedasAi break-free beats (1s/2s/3s), charge starter, 66%/33% mass awakens (10252/10258), 10s dwarf trickle
  (10259), Ground Tremor — matches boss_archaedas.cpp. Awaken spell scripts registered (10252/10258/10259).
- Stoned (10255) aura script parity verified incl. addon-aura application through the full cast pipeline.
- Ironaya keystone: door 124371 lock 359 = requires item 7733 (Staff of Prehistoria, Lock.dbc verified); the
  dbscripts_on_go_template_use chain (summon Ironaya @1s → open Seal of Khaz'Mul 700165 @27s → move+yell @28s) is
  P1-clean (no source despawn; buddy exists before its steps) and uses only implemented commands; Opening-spell
  door use routes through gameobject_use so the template script fires. Ironaya herself is EventAI. (Her room's
  Seal opens via cmd 11 with a 9,000,000s hold — unaffected by MID-1.)
- Instance door-on-death bookkeeping (4 keepers counted on create; last death → DONE; Archaedas death → vault)
  matches the oracle shape (MID-1/-2 gate the observable outcome).
- Archaedas starter-dead fallback divergence (oracle EnterEvadeMode/re-freeze vs Rust stays-free) is documented in
  the module and is a defensible faithful-lite corner (starter must die during a 5s window).
- P5: Shattered Necklace 7666 (→ quest 2198 "The Shattered Necklace") drops from Uldaman creature loot — affected
  by the KNOWN startquest engine gap (design tracked separately); plus world-drop Pendant of Myzrael 4614 (→ 635).
- Graveyards (P6): ghost zones 796 (SM→Faol's Rest), 722 (RFD→Great Lift), 1337 (Uldaman→Badlands NE) all have
  game_graveyard_zone rows; instance graveyard resolution itself was fixed/audited previously (not re-audited).
- Areatrigger teleports (45/610/612/614; 442/444; 286/288/882/902) present for all wings/entrances/exits.

# Not re-audited (per brief)
Instance lifecycle/binding/reset framework (INSTANCE_FRAMEWORK_SWEEP.md F1-F4 — includes per-instance
Save/Load persistence that RFD (`m_auiEncounter` save on DONE) and Uldaman (2-slot save/load) do upstream);
generic dbscripts command coverage; item-startquest engine design (P5 rows listed above).
