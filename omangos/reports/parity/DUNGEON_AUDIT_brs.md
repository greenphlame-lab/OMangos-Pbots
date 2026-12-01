---
area: Blackrock Spire (LBRS + UBRS, map 229)
slice: crates/content/src/eastern_kingdoms/blackrock_spire.rs + map-229 data (dbscripts/EventAI/GOs/quests)
cpp_root: ../mangos-classic (scripts/eastern_kingdoms/blackrock_spire/)
baseline: see UPSTREAM_SYNC.md content ledger
status: FIXED (BRS-1, BRS-2, BRS-4, BRS-5, BRS-6 fixed 2026-07-02; BRS-3 fixed 2026-07-02 once
the on_creature_corpse_removed engine hook landed in 4c9a6f29)
checked: 2026-07-02
---

# Summary

The ported surface (Wyrmthalak, Gyth, Emberseer boss AI, Rookery Hatcher, the instance backbone:
room event, Emberseer altar event, Solakar waves, Stadium event, Dragonspine/Seal door, Drakkisath
doors) is a close, mostly line-faithful port — constants, timers, positions and wave tables all
verified against the C++ and the DB (room-rune coordinates match the actual `gameobject` spawns to
the centimeter). The DB-driven LBRS mechanics (Urok Doomhowl challenge, Halycon→Gizrul, all
EventAI bosses, Drakkisath's linked gate guardians) ride on engine features that all exist
(SEND_EVENT→dbscripts, commands 9/10/40, EventAI actions 25/32/47/53/57, negative-spawntimesecs
script spawns, spell-focus gating, linked traps, GO questgivers). **6 CONFIRMED divergences**
(1 broken-visible, 4 broken-subtle, 1 cosmetic), **5 flagged** judgment items. The headline: the
Emberseer altar event — the very event fix 5c87eb5b targeted — now double-fires: the native
handler runs AND the `dbscripts_on_event` 4884 row temp-summons a second Pyroguard Emberseer,
because the Rust `EventScript` does not suppress the DB default the way the C++ handler's
`return true` does.

# Findings

## LBRS

## BRS-1 … none confirmed in LBRS proper (see checked-&-faithful + flagged)

LBRS's mechanics are almost entirely data-driven and check out end-to-end:

- **Urok Doomhowl challenge** (cat 2 summon-GOs / cat 4; P1-adjacent): full chain verified against
  data. Omokk drops Omokk's Head (12534) → spell 16447 "Spawn Challenge to Urok" (`RequiresSpellFocus`
  743 = Urok's Tribute Pile 175621; focus check exists at world.rs:37442) → SEND_EVENT **4845** →
  `dbscripts_on_event` 4845: cmd 9 RESPAWN_GO of the negative-spawned "Challenge to Urok" button
  (guid 2290301, -7200) + 6 Ogre Coup circles (-65), then cmd 10 waves (Spirestone Enforcer/Magus
  at 5/13/28/42/58 s) and Urok 10584 at 66 s. Urok's on-spawn EventAI (1058401: cast 16473 + say
  5832 + action 53 → relay 9999, cmd 40 despawns the button, 10 yd away — in range). All commands
  (9, 10, 40) and EventAI actions (11-spawn event, 53) are in the implemented set; negative
  `spawntimesecs` GOs are held un-spawned until RESPAWN_GAMEOBJECT (entities.rs:4548-4552).
  The button's linked trap 175589 (spell 16452 "Kill Urok Minion") fires via
  `trigger_linked_trap` (world.rs:72496). **Live-verify** recommended (long delayed chain,
  P1-style source resolution on the 66 s step), but nothing is missing on inspection.
- **Mother Smolderweb** (10596), **Quartermaster Zigris** (9736, range-mode action 57),
  **War Master Voone**, **Highlord Omokk**, **Bannok Grimaxe** (9596, 2 static spawns, EventAI
  only — no quest in classic-db references him or the Roughshod Pike 12533; the pike is inert
  upstream too), **The Beast combat kit** (incl. event 36 unreachable → 20477): all pure EventAI;
  every action id used (1, 11, 25, 32, 47, 53, 57) exists in `ai.rs`.
- **Halycon → Gizrul** (cat 4): EventAI 1022002 on-death action 32 `SUMMON_ID` with
  `creature_ai_summons` id 20 (-167.54, -415.01, 76.15) — action and table both implemented
  (ai.rs:138, 304-339). Gizrul's own EventAI present.
- **Drakkisath's Command** (P5): item **12780 "General Drakkisath's Command"** (drops from
  Overlord Wyrmthalak 9568 at quest-chance 100) has `startquest = 5089` — the ONE
  `item_template.startquest` occurrence lootable on map 229. Listed per the handoff; the
  loot-item-starts-quest engine gap is being designed separately. Affected: quest 5089 (Horde
  UBRS/BWL attunement chain opener).

## UBRS

## BRS-1: Emberseer altar double-fires — a second Pyroguard Emberseer is summoned [cat 2 altars; pattern P3-family (new sub-pattern: unsuppressed native event handler); severity: broken-visible]
- C++: `instance_blackrock_spire.cpp:874-885` (`ProcessEventId_event_spell_altar_emberseer`) —
  returns **true** for a player source, and `DBScripts/ScriptMgr.cpp:3410-3416`
  (`StartEvents_Event`) — `if (sScriptDevAIMgr.OnProcessEvent(...)) return true;` skips the
  `dbscripts_on_event` rows entirely.
- Rust: `crates/content/src/eastern_kingdoms/blackrock_spire.rs:1691-1702` (`AltarOfEmberseer`)
  does **not** override `EventScript::suppresses_default` (default `false`,
  scripts.rs:588-590), so `world.rs:38357-38375` (SEND_EVENT arm) runs the native handler and
  THEN `start_dbscript(ScriptKind::Event, 4884, …)`.
- Difference: the ritual at the Blackrock Altar (GO 175706, type 18, spawned guid 2290336; its
  finish spell 16533 "Emberseer Start" = SEND_EVENT 4884, verified in Spell.dbc) frees the
  Incarcerators (native) **and** executes the DB row
  `dbscripts_on_event id=4884: cmd 10 TEMP_SUMMON 9816 @ (144.32, -258.16, 96.32), 9,000,000 ms` —
  a duplicate Pyroguard Emberseer (a full boss) appears next to the caged static one for 2.5 h.
  Worse, the temp copy's `on_creature_create(9816)` overwrites `self.emberseer`, so the growth
  pulses drive the *duplicate*. Could not refute: the ritual caster is the first-user player
  (world.rs:72812-72816), exactly the case where C++ returns true and suppresses.
- Reachability: every UBRS Emberseer attempt (altar is a static spawn; event required to reach
  Solakar/Stadium wing progression).
- Suggested fix: `impl EventScript for AltarOfEmberseer { fn suppresses_default(&self) -> bool { true } }`
  (mirrors the C++ `return true`). General-engine follow-up: sweep every registered `EventScript`
  whose event id also has `dbscripts_on_event` rows for the same missing override.
- Triage: content-specific (one line) + a general-engine audit sibling.
- Resolution: FIXED 2026-07-02. `AltarOfEmberseer` now overrides `suppresses_default() -> true`
  (blackrock_spire.rs:1706), mirroring `ProcessEventId_event_spell_altar_emberseer` returning
  `true` for a player source; the SEND_EVENT arm (world.rs:38361-38370) then skips
  dbscripts_on_event 4884's duplicate TEMP_SUMMON. Regression test
  `the_altar_event_suppresses_its_db_script_so_no_duplicate_emberseer_is_summoned`
  (blackrock_spire.rs:1874). The same suppression gating now also applies to the goober/camera/
  chest event paths added for MH-1 (DUNGEON_AUDIT_midhigh.md). The audit-sibling sweep of other
  registered `EventScript`s remains open.

## BRS-2: The Beast's area triggers 2066/2067 unhandled — no intro, Beast never leaves its lair [cat 4 encounters + cat 2; pattern new; severity: broken-subtle]
- C++: `instance_blackrock_spire.cpp:827-869` — trigger 2067 (BEAST_INTRO): summons 3 Blackhand
  Elite (10317) at `aBeastLocs` who flee on waypoint paths 0/1/2 (killed by the Beast — flavor);
  trigger 2066 (BEAST_AGGRO): `pBeast->MoveWaypoint(0)`, the Beast starts patrolling the dark
  chamber (`m_bBeastOutOfLair`), once each.
- Rust: `blackrock_spire.rs:1393-1418` (`on_area_trigger`) handles only 2046 and 2026; no
  reference to 2066/2067/10430 anywhere in the crate; the instance never stores the Beast's guid.
- Difference: the Beast stands inert at spawn instead of roaming; the fleeing-elites intro never
  plays. Not refutable: the dispatcher does deliver all triggers to the map script
  (world.rs:71133-71145), so the arms are simply absent.
- Reachability: data complete — `creature_movement_template` entry 10317 has paths 0/1/2
  (3 points each); Beast 10430 spawned (1 row).
- Suggested fix: track the Beast guid in `on_creature_create`, add the two trigger arms with
  `m_bBeastIntroDone`/`m_bBeastOutOfLair` bools; needs a path-id variant of
  `MapEffect::CreatureMoveWaypoint` (it currently takes only a guid = path 0) for the three
  elites — or summon them with distinct waypoint starts.
- Triage: content-specific (small engine verb extension).
- Resolution: FIXED 2026-07-02, no engine verb needed — both halves ride existing seams:
  - **Intro (2067)**: the three elites use `MapEffect::SummonCreatureOnPath` (already exists;
    `world.rs:73165` → `start_pending_summon_path` walks `creature_movement_template
    (10317, path 0/1/2)` as a patrol), `despawn_ms: 0` = dead-despawn, matching
    `TEMPSPAWN_DEAD_DESPAWN`. The flee itself (talk, SET_RUN, the suicide cast 8329 at the last
    point) is `dbscripts_on_creature_movement` off the template rows' `scriptid`, which
    `fire_patrol_arrival` (world.rs:45103) already executes — fully data-driven.
    `do_beast_intro` (blackrock_spire.rs:1428) gates on the stored Beast (upstream hangs the
    summons off `pBeast`) and burns `beast_intro_done` once, like `m_bBeastIntroDone`.
  - **Aggro (2066)**: the Beast has no per-guid `creature_movement` rows (his 13-point path is
    `creature_movement_template (10430, 0)`), so `CreatureMoveWaypoint` (guid-keyed
    `creature_movement` only) cannot express `MoveWaypoint(0)`. Instead the instance queues
    `MapEffect::NotifyCreature` (`EVENT_BEAST_LEAVE_LAIR`) into a new one-hook entry-bound AI,
    `TheBeastAi` (blackrock_spire.rs:963; registered by entry 10430 in lib.rs:557 — no
    `ScriptName` upstream), whose `on_notify` calls `ScriptCtx::walk_movement_template()` — the
    exact `MoveWaypoint(0, PATH_FROM_ENTRY)` analogue (the BRD-prisoner precedent, c9fdeab8).
    His combat kit stays EventAI: native entry scripts and EventAI coexist in this port
    (world.rs `dispatch_script` binds independently of `ai_store`). `beast_out_of_lair` gates it
    once, and the aggro arm replays a missed intro, both per upstream (:1638-1660).
  - The instance stores the Beast guid in `on_creature_create` (:1699), mirroring the
    `NPC_THE_BEAST` guid-store arm. Regression tests
    `entering_the_furnace_flees_three_elites_down_their_paths_once`,
    `crossing_to_the_dark_chamber_sends_the_beast_on_patrol_once_and_replays_a_missed_intro`,
    `the_lair_triggers_are_inert_without_the_beast` (blackrock_spire.rs:2500-2566).

## BRS-3: Finkle Einhorn never spawns from The Beast [cat 4/5; pattern new (missing despawn hook); severity: cosmetic]
- C++: `instance_blackrock_spire.cpp:488-492` (`OnCreatureDespawn`) — when The Beast's corpse
  despawns (i.e. after skinning/loot), it self-casts 16710 "Finkle is Einhorn" (Spell.dbc: effect
  41 SUMMON_WILD, misc 10776) → Finkle Einhorn pops out.
- Rust: MISSING — no `on_creature_despawn` hook on `MapScript` (scripts.rs:1121-1272), no
  reference to 16710/10776/Finkle in the tree.
- Difference: the classic "gnome inside the Beast" moment never happens. Finkle is flavor-only in
  1.12 (no quest), hence cosmetic.
- Reachability: every Beast kill + skin.
- Suggested fix: either a `MapScript::on_creature_despawn(entry, guid)` hook (general-engine —
  CMaNGOS has the hook; other instances may use it) or trigger the summon from the corpse-despawn
  path for entry 10430.
- Triage: general-engine (hook), then one content line.
- Resolution: NOT PORTABLE content-side 2026-07-02 — checked every candidate seam; the G-17
  engine hook is genuinely required (shared-file change, for the orchestrator):
  - `MapScript::on_loot_state_change` is GO-only: every `map_script_on_loot_state_change` call
    site is a gameobject path (`use_chest` world.rs:77934, the GO despawn/spawn arms 72589/72661/
    74475/74582). A creature corpse never reaches it.
  - The skinning path removes nothing synchronously: `skin_creature` (world.rs:77991) only opens
    the skin-loot window; releasing it re-enters `release_loot`'s creature arm (world.rs:78952)
    which re-flags/accelerates `corpse_decay`; actual removal happens later in
    `remove_decayed_corpse` (world.rs:59284), whose only dispatch is the WASM plugin event
    `PendingPluginEvent::CreatureCorpseRemoved` (world.rs:59300) — unreachable from `MapScript`
    and from any content crate seam. Firing at `on_creature_death` instead would be a visible
    divergence (Finkle pops mid-fight, before the corpse is even looted) — rejected.
  - Proposed shared-file change: fire a `MapScript` sibling next to the plugin event in
    `remove_decayed_corpse` — e.g. `on_creature_corpse_removed(entry, guid, position)` (position
    included: the creature is already off the map when the hook runs, so the content side cannot
    look it up). Content follow-up is then one arm: for `NPC_THE_BEAST` (10430) queue the Finkle
    summon at the corpse spot — spell 16710 "Finkle is Einhorn" is effect 41 SUMMON_WILD misc
    10776, so `MapEffect::SummonCreatureAt { entry: 10776, position, despawn_ms: 0 }` (a direct
    `CreatureCastSpell` cannot carry it: the caster is despawned and the effect guards on a
    living caster, world.rs:73223).
- Resolution: FIXED 2026-07-02 (the `MapScript::on_creature_corpse_removed` hook landed in
  4c9a6f29). `InstanceBlackrockSpire::on_creature_corpse_removed` (blackrock_spire.rs:1875-1888)
  queues `MapEffect::SummonCreatureAt { entry: NPC_FINKLE_EINHORN /*10776*/, position, despawn_ms: 0 }`
  for `NPC_THE_BEAST` (10430) at the corpse spot — the direct-summon translation of upstream's
  `OnCreatureDespawn` self-cast of `SPELL_FINKLE_IS_EINHORN` 16710 (effect 41 SUMMON_WILD of
  10776), exactly as proposed above (the corpse is off the map, so a cast effect would be
  dropped by the living-caster guard). Constant: blackrock_spire.rs:923-925. Tests:
  `the_beasts_corpse_decaying_pops_finkle_einhorn_out_at_the_spot` +
  `another_corpse_decaying_summons_nobody` (blackrock_spire.rs:2609-2641).

## BRS-4: Stadium wave mobs and Gyth are not walked to the arena center [cat 4; pattern new; severity: broken-subtle]
- C++: `instance_blackrock_spire.cpp:615-664` (`DoSendNextStadiumWave`) — each wave mob is
  summoned near `aStadiumLocs[0]` (210.0, -420.3) and immediately
  `MovePoint(0, aStadiumLocs[2] ± 5)` = the stadium center (163.62, -420.33); Gyth likewise
  summons at `aStadiumLocs[1]` and moves to center.
- Rust: `blackrock_spire.rs:1080-1115` — `SummonCreatureAt` at `STADIUM_WAVE_SPAWN` /
  `STADIUM_GYTH_SPAWN` with no follow-up movement.
- Difference: the spawn point is ~46 yd from the arena center; proximity aggro (~18-20 yd) will
  not pull a wave onto players holding the center, so waves can idle at the east wall until
  players walk over — upstream they charge in. Concrete case: raid stands at (163, -420); wave 1
  spawns and never engages; the 60 s timer sends wave 2 on top of it.
- Reachability: every stadium run.
- Suggested fix: after each `SummonCreatureAt`, queue `MapEffect::CreatureMoveToPoint` toward the
  center via `on_map_summon`-style tracking (as done for spectators), with a ±5 yd scatter.
- Triage: content-specific.
- Resolution: FIXED 2026-07-02. Every creature placement flows through
  `MapScript::on_creature_create` (world.rs:32816), so the walk-in rides that hook: new
  wave-mob/Gyth arms (blackrock_spire.rs:1589-1612, gated on `TYPE_STADIUM == IN_PROGRESS`) queue
  `CreatureMoveToPoint` to the arena center `aStadiumLocs[2]` (`STADIUM_CENTER`, :708) — wave mobs
  with the upstream ±5 yd scatter + x-clamp (`GetRandomPoint(…, 5.0f)` + `std::min`), Gyth straight
  in, both on the upstream `MovePoint(0, …)` id (`POINT_STADIUM`, :733). The spawn side now also
  carries upstream's ±7 yd x-clamped scatter around `aStadiumLocs[0]`
  (`do_send_next_stadium_wave`, :1150-1165). The Gyth branch additionally ports the neighbouring
  `MoveIdle()` + `MovePoint(0, aStadiumLocs[5])` — Nefarius drops his pacing and returns to his
  announce spot (`STADIUM_NEFARIUS_MOVE`, :718) as Gyth rides in. Regression test
  `stadium_wave_mobs_and_gyth_are_walked_to_the_arena_center` (:2241).

## BRS-5: Stadium wipe leaves the arena mobs alive (C++ despawns evaders) [cat 4; pattern new; severity: broken-subtle]
- C++: `instance_blackrock_spire.cpp:463-473` (`OnCreatureEvade`) — an evading temp-summoned
  whelp/dragon/handler/Gyth/Rend sets FAIL **and is `ForcedDespawn()`ed**; the FAIL arm
  (252-286) additionally despawns Nefarius, Rend *and Gyth* from storage.
- Rust: `blackrock_spire.rs:1331-1344, 1626-1640` — FAIL despawns Nefarius/Rend (announcers) and
  the spectators, but neither the evading wave mobs nor a live Gyth.
- Difference: after a wipe, leftover chromatic trash (and Gyth, if the wipe happened on him)
  resets and lingers in the arena; a retry (trigger re-fires: state FAIL passes the gate) layers
  a fresh event over the leftovers. Upstream the arena is cleaned.
- Reachability: any stadium wipe (common).
- Suggested fix: in `on_creature_evade` for arena entries, also queue
  `MapEffect::ForcedDespawnCreature(guid)` for the evader; track/despawn a summoned Gyth guid in
  the FAIL arm.
- Triage: content-specific.
- Resolution: FIXED 2026-07-02. `on_creature_evade`'s stadium arm (blackrock_spire.rs:1752-1779)
  now queues `ForcedDespawnCreature(guid)` for every evading arena entry alongside the FAIL flip,
  gated on `IN_PROGRESS | FAIL` so the stragglers evading *after* the first mob flipped the state
  still clean themselves up (upstream's `ForcedDespawn()` runs per-evader with only the
  `IsTemporarySummon` gate; the state gate is the established entry/state proxy — map 229 has no
  static spawns of these entries). The instance now tracks the summoned Gyth
  (`gyth: Option<ObjectGuid>`, :922, stored in `on_creature_create` :1602) and the FAIL arm
  despawns Nefarius, Rend *and* Gyth (:1429), matching `SetData(TYPE_STADIUM, FAIL)`'s three
  storage despawns. Regression test `a_stadium_wipe_despawns_the_evading_wave_mobs_and_gyth`
  (:2300).

## BRS-6: Post-victory outro never runs — Nefarius stays on the balcony forever [cat 4; pattern new; severity: cosmetic]
- C++: `instance_blackrock_spire.cpp:604-611` — the final dialogue step (`NPC_REND_BLACKHAND`
  marker, 5 s after SAY_NEFARIUS_VICTORY) makes Nefarius walk to `aStadiumLocs[6]` and
  `ForcedDespawn(5000)`. Also at the HANDLER step (566-586) Nefarius repositions to
  `aStadiumLocs[5]` and Rend faces the arena.
- Rust: `blackrock_spire.rs:981-1044` (`handle_dialogue_step`) — no arm for the trailing
  `NPC_REND_BLACKHAND` marker; the HANDLER arm summons the spectators but skips the two
  repositions.
- Difference: after Gyth/Rend die, Nefarius remains standing on the balcony permanently
  (hostile-factioned, immune-flag-less announcer). Pure staging, no progression impact.
- Suggested fix: add the REND-marker arm (`CreatureMoveToPoint` + `DespawnCreatureAfter(5000)`
  for Nefarius), optionally the HANDLER-step repositions.
- Triage: content-specific.
- Resolution: FIXED 2026-07-02. `handle_dialogue_step` grew the trailing `NPC_REND_BLACKHAND`
  marker arm (blackrock_spire.rs:1092-1109): 5 s after SAY_NEFARIUS_VICTORY, Nefarius is walked
  to `aStadiumLocs[6]` (the exit Rend used, `STADIUM_REND_PREP`) and `DespawnCreatureAfter(5000)`,
  mirroring `pNefarius->ForcedDespawn(5000)` + `MovePoint(0, aStadiumLocs[6])`. The HANDLER-step
  Nefarius reposition to `aStadiumLocs[5]` is ported too (:1043-1056). **Residual (cosmetic)**:
  the HANDLER step's `pRend->SetFacingTo(aStadiumLocs[5].o)` — an orientation-only turn — has no
  `MapEffect` verb (`SetCreatureFacingTo` faces a target guid, not an angle) and is omitted with
  a comment at the port site. Regression test
  `the_victory_outro_walks_nefarius_off_the_balcony_once` (:2333), which also pins that the
  marker ends the dialogue (the outro fires exactly once).
- Adjacent fix (found while porting the victory path): the `on_creature_create` Rend arm applied
  the announcer's `UNIT_FLAG_IMMUNE_TO_PLAYER` to *every* Rend created while the stadium is
  IN_PROGRESS — including the combat Rend Gyth drops at 11 % via `SPELL_SUMMON_REND`, leaving the
  boss unattackable (the DONE/outro path unreachable). Upstream flags only the areatrigger's
  announcer summon (instance_blackrock_spire.cpp:819). Now gated on `stadium_waves == 0`
  (blackrock_spire.rs:1577); test `only_the_announcer_rend_is_held_player_immune` (:2369).

# Flagged (needs judgment)

- **Flamewreath re-arm while Solakar is alive**: C++ `StartflamewreathEventIfCan` refuses if
  Solakar is still around (alive-from-storage check). Rust's brazier gate
  (blackrock_spire.rs:1673-1686) blocks on state IN_PROGRESS/SPECIAL/DONE, but an evade sets
  FAIL — re-clicking then runs 6 new waves + a **second Solakar** while the first patrols.
  Fix needs Solakar guid/alive tracking (small); judged minor because it needs a wipe-then-retry
  on the final wave. (C++ also caps Solakar at 1 h OOC-or-dead despawn; Rust `despawn_ms: 0` =
  permanent — same judgment bucket: summon-lifetime fidelity, incl. the 300 s OOC despawn of the
  wave adds and Wyrmthalak's 5-min adds which Rust does honor.)
- **Emberseer engages the whole zone on transform** (`set_in_combat_with_zone`,
  blackrock_spire.rs:340): C++ removes the immunity flags and waits to be attacked (the freed
  Incarcerators are already fighting, so in practice combat is immediate). Faithful-lite; costs
  nothing to keep, but noting the difference: a raid that frees him and runs away gets aggro in
  Rust, not upstream.
- **Room-event sort counts dead garrison mobs**: C++ `DoSortRoomEventMobs` filters
  `IsAlive() && distance < 10` at sort time; Rust sorts every mob captured at create
  (blackrock_spire.rs:1128-1147). A garrison mob dead *before* the first player crosses trigger
  2046 (only possible by pulling through the door) would permanently block its room's rune until
  it respawns and is re-killed. Edge-case cost vs a tiny alive-filter — needs an alive-flag in
  the captured list or a death-before-start purge.
- **Emberseer growth translation**: instance-timer pulses (20 × 1.5 s) replace the
  `SPELL_EMBERSEER_GROWING` 16048 periodic-trigger aura (16049 stacks) driving
  `AI_EVENT_CUSTOM_A`; EMOTE_NEAR (10 stacks), EMOTE_FULL/SAY_FREE (20), the incarcerators'
  OOC Encage channel (15281, `m_uiEncageTimer` 10 s) and `InterruptNonMeleeSpells` on release are
  all omitted, and the redundant `SetData(IN_PROGRESS)` at full grow is replaced by the direct
  transition. Behaviorally equivalent for progression (verified stack count/cadence); the emotes
  and the visible channel beams are genuine staging losses — surfaced, not silently dropped.
- **`FatherFlameBrazier::on_use` returns `false` where C++ returns `true`**: today a no-op —
  the return only gates dbscripts (GameObject.cpp:1446-1448) and GO 175245 has none; the chest
  loot (item 13371 at 100 %) flows through the Opening-spell path in BOTH implementations
  (verified: C++ `GameObject::Use` CHEST arm sends no loot), so behavior matches. Flagged only so
  a future dbscript row doesn't silently change behavior.

# Acknowledged divergences (idiom / verified translations)

- Explicit `SetDoorOpen{open}` replaces C++ `DoUseDoorOrButton` toggles for the Emberseer/Gyth
  combat doors — same observable states, more robust against double-toggle.
- `TYPE_EMBERSEER` uses an explicit SPECIAL data value for the altar where C++ calls
  `DoProcessEmberseerEvent()` directly — same transitions, incl. FAIL→re-arm.
- Wyrmthalak's adds engage on arrival instead of C++'s AttackStart-then-MovePoint overlap —
  same net "run in, then fight".
- `RespawnCreature` queued unconditionally on Emberseer FAIL vs C++'s `!IsAlive()` guard —
  respawning a living incarcerator is a reset, matching the re-flag intent.
- Nefarius/Rend stadium taunts: Rust gates on event state instead of `IsTemporarySummon()` —
  equivalent, since map 229 has **zero** static spawns of 10442/10447/10742 (DB verified).

# Deferred (tracked)

- None of the KNOWN "Missing — owners" items intersect this slice beyond the P5 startquest gap
  (item 12780 → quest 5089), which the handoff says is being designed separately — listed under
  LBRS above, not a finding here.

# Ledger & tag discrepancies

- `blackrock_spire.rs:877-878` claims "BRS is not a saved instance, so no state is persisted"
  (`persisted_state` = None). Upstream **does** save BRS: `SetData` serializes all 6 slots on any
  DONE (instance_blackrock_spire.cpp:295-306), `Load` restores them, `OnObjectCreate`
  (123-146) re-opens GO_EMBERSEER_IN / GO_EMBERSEER_OUT / GO_GYTH_EXIT_DOOR from the restored
  state, and `instance_template.map=229` has `reset_delay=3`. Overlaps the settled instance
  lifecycle framework (F1-F4), so filed as a doc/ledger discrepancy, not re-audited: after a
  server restart mid-lockout the Rust instance forgets Emberseer/Stadium DONE and the pre-opened
  doors.
- Upstream Seal-of-Ascension *pre-quest* (Scarshield Infiltrator 10299 → Vaelan 10296 transform,
  areatriggers 1946/1986/1987) is NYI in BOTH oracles (CMaNGOS SD-comment "Seal of Ascension
  related event NYI"; vmangos only stores the infiltrator guid) and Vaelan 10296 has quest
  relations (4742/4743) but **no spawn** on map 229 — the forging chain is an upstream
  data-block, not a port gap. Same for quest 4866 "Mother's Milk" completion (spell 16468 dummy
  aura → `AreaExploredOrEventHappens`): zero handlers in either oracle's C++ or DB.

# Out of scope

- None (no Do-NOT-port symbols encountered).

# Checked & faithful (coverage list)

- `GythAi` vs boss_gyth.cpp: all 7 spell ids, timers (8/11/4/23 s + resets 7/16/10.5/23 s),
  death-prevention, mount aura 16167, Chromatic Chaos 16337 via stored Nefarius guid at <50 %,
  Rend summon 16328 gate at <11 % w/ CAST_OK-style guard. (Flavor texts -1229017/-1229019 omitted.)
- `WyrmthalakAi` vs boss_overlord_wyrmthalak.cpp: kit/timers incl. the deliberate
  unconditional-reset semantics; summon pool {9583, 9268, 9216}; spawn/destination coordinates
  byte-identical to `afLocations`; 51 % gate; 300 s despawn.
- `EmberseerAi`: flags 0x0200_0000/0x100 (correct 1.12 UNINTERACTIBLE/IMMUNE_TO_PLAYER values),
  Fire Shield 13377, 20-stack transform casting 16047/16534/16052, combat kit 23462/23341/20228
  with C++ timer values, DONE/FAIL wiring.
- `RookeryHatcherAi` vs npc_rookery_hatcherAI: timers incl. urand ranges, egg search 20 yd,
  in-use filter (`nearest_available_gameobject`), 2 s wait, combat-movement suspension. Egg chain
  data verified: 15746 (effect 86 ACTIVATE_OBJECT — implemented, world.rs:38123) → egg trap
  175124 (spell 16474) → spawner GO 175622 (spell 15745).
- Instance room event: rune entries + hardcoded rune (x, y) match the live `gameobject` rows
  exactly (7/7); 10 yd sort radius; per-room rune light; DONE → GO_EMBERSEER_IN.
- Emberseer event: incarcerator flag encage at create, altar SPECIAL frees + EMOTE_BEGIN,
  IN_PROGRESS on incarcerator aggro seals GO_DOORS, DONE opens door + exit + lights 7 runes,
  FAIL respawns captors immune + resets runes; incarcerator evade → Emberseer FAIL (mirrors the
  EnterEvadeMode chain).
- Stadium: trigger 2026 gate (not IN_PROGRESS/DONE), Nefarius faction 103 + Rend immune flag,
  dialogue table (ids, speakers, timers) == `aStadiumDialogue`, 7-wave table == `aStadiumEventNpcs`,
  wave pacing 1 s/60 s/30 s, mobs-alive bookkeeping incl. Gyth=2, 5 % taunt rolls from both
  taunt tables, 12 spectators (entries/spawn/seat coords == headers) filed to seats and despawned
  on DONE/FAIL, Rend's WARCHIEF walk-off + 5 s despawn + Nefarius `MoveWaypoint`.
- Seal door: trigger 2046, item 12344 held-not-consumed, once-only, brazier pairs
  175528-175533 at 100 ms + 3×1 s then Dragonspine 164725 — identical sequence.
- Flamewreath: brazier gating, spawn pos/jitter, first-wave-hatchers rule, 4×30 s + 2×40 s
  cadence, Solakar 10264 → SPECIAL, death → DONE, evade → FAIL.
- Drakkisath: death → DONE + doors 175946/175947; gate guardians via
  `creature_linking_template` (10814 → master 10363, flag 7) — engine linking, data present.
- Drakkisath's Brand GO 179880 (type 2 questgiver, ends 7761 "Blackhand's Command"): generic GO
  questgiver arm present (world.rs QUESTGIVER → `send_prepared_quest`).
- Doomrigger's Coffer 175382 (loot 12871 → 12352 quest-drop), Bijou's Belongings 175334 (12 spawns,
  loot → 12345), Inconspicuous Documents 175785 — plain lock/loot chests, generic engine, no
  data6 events (P4 n/a: no map-229 chest has `data6 != 0`).
- Graveyard (cat 6): `game_graveyard_zone` safe-loc 636 ↔ ghost zones 25/1583/1584 present; relies
  on the already-fixed instance graveyard lookup (8650ea34), rows confirmed.
- dbscripts command coverage for map-229 rows: events 4845 (9, 10), 4884 (10), relay 9999 (40) —
  all within the implemented set {0,1,3,7,…,53}; **no map-229 dbscript row uses an unimplemented
  command id**.
- Stadium/areatrigger dispatch plumbing: map script receives every trigger, alive-gated
  (world.rs:71129-71145), matching the C++ `!IsAlive() || IsGameMaster()` guard.

## Tests run
`cargo nextest run -p content blackrock_spire` not run (read-only session); the module's 10
in-process tests cover room event, flamewreath waves, altar/grow, wipe paths, stadium intro/wipe,
spectators, Rend walk-off, Drakkisath doors.
