---
area: dungeon mechanics — Ragefire Chasm (389), Wailing Caverns (43), Blackfathom Deeps (48), Razorfen Kraul (47)
slice: 7 mechanic categories vs C++ oracle + world DB
cpp_root: ../mangos-classic
status: PARTIAL
checked: 2026-07-02
fixed: 2026-07-02 — LK-2/LK-3/LK-4/LK-5/LK-7 (content-scope) + LK-6 (engine, the
  open_lock→gameobject_use convergence) + LK-1 engine half (G-6 dormant-at-load + dormant-raise
  seam; content residual: WC on_player_enter + the RFK tuber dig raise — see LK-1 Resolution)
---

# Summary

Audited the four low-level Kalimdor dungeons against the ScriptDevAI oracle and the vanilla DB.
The three ported instance scripts (WC/BFD/RFK) are structurally faithful — encounter slots,
EventAI SET_INST_DATA wiring, door effects, escort machinery, and the GO-use handlers all match
the C++ — but **7 findings are CONFIRMED** (2 general-engine, 5 content-specific) and 5 items are
FLAGGED for judgment. RFC has no upstream script and its DB-driven content rides generic systems
cleanly; nothing RFC-specific is broken. The most consequential engine finding: the `open_lock`
(Opening-spell) chest path still skips the GO-use script / template dbscript / linked trap that
`GameObject::Use` runs upstream — the pattern-4 fix (`dfba0d3a`) replicated only `data6` + loot
state, so the Fathom Stone never summons Baron Aquanis.

# Findings (CONFIRMED)

## LK-1: WC Mysterious Chest is always spawned; quest-7944 gating absent [broken-visible]
- Instance: Wailing Caverns · Category: (2)/(5) quest GO · Pattern: new (script-spawn dormancy)
- Oracle: `wailing_caverns/wailing_caverns.cpp:38-44` `OnPlayerEnter` — `DoRespawnGameObject(GO_MYSTERIOUS_CHEST, HOUR)` only for a player with quest 7944 complete-but-unrewarded. DB: GO 180055, spawn guid 4300093, `spawntimesecs = -300` (not spawned by default), flags 4 (`INTERACT_COND`), quest-ender for 7944 (`gameobject_involvedrelation`).
- Rust: `crates/content/src/kalimdor/wailing_caverns.rs` — `InstanceWailingCaverns` implements no `on_player_enter` (module doc wrongly claims the hook doesn't exist; the trait has it at `crates/world-core/src/scripts.rs:1166` and `eastern_kingdoms/deadmines.rs:246` uses it). Engine: `world.rs:31913` makes a negative-spawntime GO dormant **only** if a dbscript cmd-9 step targets its guid (`dbscripts.rs:105`); 4300093 has none, so the chest is **placed live at map load**. Compounding: `MapEffect::RespawnGameObject` (`world.rs:73170`) only pulls forward `respawning_objects` — it can never raise a dormant script-spawn, so even a ported `on_player_enter` would no-op.
- Impact: chest exists for every group every run, instead of appearing only for a quest-7944 carrier (1 h window). Turn-in itself works (GO questgiver path answers status/hello for GOs).
- Triage: **general-engine** (make script-spawn GOs start dormant unconditionally, matching upstream `m_spawnedByDefault=false`; teach `MapEffect::RespawnGameObject` to raise a dormant object with an up-time) + **content** (implement `on_player_enter` exactly as deadmines.rs). NOTE: the same engine flaw silently defeats the Deadmines chest gating (other slice) — their `on_player_enter` fires an effect that cannot raise anything, while their chest also spawns at load.
- Resolution: ENGINE HALF FIXED 2026-07-02 (G-6, on main uncommitted): non-event negative-
  spawntime spawns park dormant at load (`go_spawn_starts_dormant`, world.rs:31927-31942 + :84819)
  and `MapEffect::RespawnGameObject{entry}` / dbscript cmd-9 raise dormant or parked-after-loot
  script-spawns for their `-spawntimesecs` window (`raise_gameobject_spawn` world.rs:33309, route
  table `go_raise_action` :84856, entry sweep :73392, cmd-9 :45797; 8 pure-helper tests
  world.rs:90501+). The Deadmines chest gating works end-to-end now. CONTENT RESIDUAL: WC still
  has no `on_player_enter` — until it lands (copy deadmines.rs:246) the WC chest is absent and
  quest 7944 cannot be turned in (before, it was up for everyone; neither state is upstream).
- COUPLED REGRESSION (content, must land next): **RFK Blueleaf Tubers** — the 70 tuber spawns
  (20920, -43200) now park dormant per upstream, but the gopher dig (razorfen_kraul.rs:243-253)
  only clears `GO_FLAG_INTERACT_COND` on a *placed* tuber; upstream digs up an *unspawned* one
  (`DoFindNewTubber` scans `!IsSpawned()`, `MovementInform` does `SetRespawnTime(5*MINUTE)` +
  `Refresh()` — razorfen_kraul.cpp:179-215). Quest 1221 is broken until the content half lands;
  it also needs two small engine surfaces in world.rs (this file's owner): a dormant-aware
  variant of `nearest_gameobject_with_flag` (world.rs:4214 — upstream's grid scan sees unspawned
  objects) and a per-spawn-guid raise effect/verb (one-liner over `raise_gameobject_spawn`,
  the GO twin of `ActivateCreatureSpawn`). This was the audit's own "couple the two changes"
  warning (see the FLAGGED tuber item below); flagged here so the orchestrator dispatches it.

## LK-2: WC Disciple escort is unrepeatable after a failure [broken-visible]
- Instance: Wailing Caverns · Category: (4) encounter · Pattern: new
- Oracle: `wailing_cavernsScripts.cpp:167-174` `JustRespawned` — `SetData(TYPE_DISCIPLE, FAIL)` if not DONE; `instance_wailing_caverns::SetData` then re-arms the slot to SPECIAL (four lords still DONE), so the gossip option returns after the Disciple respawns.
- Rust: `wailing_caverns.rs:452-463` `reset()` clears combat timers only; nothing ever writes `ENCOUNTER_FAIL`. The engine drops a dead escort (`world.rs:49100-49104 tick_escorts`) without touching instance data.
- Impact: if the Disciple dies (or the party abandons out of range), `TYPE_DISCIPLE` stays `IN_PROGRESS` for the life of the instance; `on_gossip_hello` shows the "not ready" page forever — the Naralex event can never be retried without a full instance reset. The re-arm logic and its unit test exist but are only reachable via another `set_data` call that never comes.
- Triage: **content-specific** — in `reset()` (fires on respawn), when `!ctx.is_escorting()` and `map_get_data(TYPE_DISCIPLE) != DONE`, call `ctx.map_set_data(TYPE_DISCIPLE, ENCOUNTER_FAIL)`.
- Resolution: **FIXED** — `DiscipleOfNaralexAi::reset` now writes `ENCOUNTER_FAIL` when not escorting and the slot is not DONE (`wailing_caverns.rs:486-509`); the instance's existing `set_data` re-arm flips it straight back to SPECIAL while the four lords stay DONE. Covers death *and* abandonment (both end in `end_escort_despawn`/corpse → respawn → reset). NOTE this hook also fires at the very first spawn — exactly as upstream (`Creature::AIM_Initialize` → `m_ai->JustRespawned()`, instance data existing from `Map::Initialize`), which marks the slot FAIL from map load; see "Suspected upstream bug" below. Regression tests: `a_spawn_time_fail_arms_the_escort_silently` + the pre-existing `a_failed_escort_rearms_silently_on_a_retry`.

## LK-3: WC post-event DespawnAll sweep missing [cosmetic]
- Instance: Wailing Caverns · Category: (4) · Pattern: new
- Oracle: `wailing_caverns.cpp:141-151` `DespawnAll` — after Naralex flies off, every tracked instance spawn is force-despawned with a 1-day respawn (case 13 of the ritual, `wailing_cavernsScripts.cpp:438-443`).
- Rust: `wailing_caverns.rs:439-446` despawns only the Disciple + Naralex; module doc acknowledges the gap ("needs a hook the engine does not have yet").
- Triage: **general-engine-lite** — a `MapEffect::DespawnAllMapCreatures`-style sweep (or per-entry batch despawn) then content wiring. Purely post-completion polish; nothing gates on it.
- Resolution: **FIXED (content-only, one residual)** — no engine change needed: `InstanceWailingCaverns` now tracks every non-pet creature guid in `on_creature_create` (`wailing_caverns.rs:69-77` = upstream `m_spawns`, deduped because our hook re-fires per placement), and the ritual's final arm relays `ctx.map_set_data(DATA_DESPAWN_ALL, 0)` (`wailing_caverns.rs:479`, the stand-in for the direct C++ `m_instance->DespawnAll()` call) into `despawn_all()` (`wailing_caverns.rs:143-151`), which queues `MapEffect::DespawnCreatureAfter { delay_ms: 1000 }` per tracked spawn. Residual: upstream also pushes each spawn's next respawn out a day (`SetRespawnDelay(1 * DAY)`); the `MapEffect` surface has no respawn-delay knob (shared-file change — world-core), so permanent spawns return on their normal `spawntimesecs` clock instead. Regression test: `despawn_all_sweeps_every_tracked_spawn` (also pins the pet exclusion + respawn dedup).

## LK-4: BFD shrine waves counted by entry, corruptible by world spawns [broken-subtle]
- Instance: Blackfathom Deeps · Category: (4) · Pattern: new
- Oracle: `instance_blackfathom_deeps.cpp:186-215` `OnCreatureDeath` removes the dead creature's **GUID** from `m_lWaveMobsGuids[wave]`; only tracked summons count.
- Rust: `blackfathom_deeps.rs:217-238` decrements `wave_remaining[wave_of_entry(entry)]` for **any** death of that entry while the shrine event runs. DB: map 48 has 7 world spawns of Akumai Snapjaw (4825) and 3 of Barbed Crustacean (4823) — killing world trash during the event drains the counters, so `wave_event_finished()` can go true (and the Portal of Aku'mai open) while actual wave summons are still alive; `saturating_sub` then also under-counts the real kills.
- Triage: **content-specific** — track the summoned guids (record them from the `SummonCreatureAt` application via `on_map_summon`, or keep a `Vec<ObjectGuid>` per wave and match `_guid` in `on_creature_death`).
- Resolution: **FIXED** — `wave_remaining` counters replaced with `wave_guids: [Vec<ObjectGuid>; 4]` (`blackfathom_deeps.rs:136` = upstream `m_lWaveMobsGuids`). `on_map_summon` only fires for `SummonReactiveActor`, but `MapScript::on_creature_create` fires for every temp-summon placement (`world.rs` `place_creature`), so the instance claims each just-placed wave entry against a per-wave `wave_pending` queue counter (`blackfathom_deeps.rs:230-251`); `on_creature_death` strikes the dead creature's *guid* from its wave (`retain`, `blackfathom_deeps.rs:270-280` = upstream's `remove(GetGUIDLow())`) — an untracked world Snapjaw/Crustacean death is a no-op. `wave_event_finished` additionally waits on `wave_pending == 0` (`blackfathom_deeps.rs:153-157`) to close the port-specific async-load window (upstream's `SummonCreature` is synchronous). Regression tests: `world_spawn_deaths_do_not_drain_the_waves`, reworked `the_door_opens_only_after_all_four_waves_are_cleared` (kills by tracked guid).

## LK-5: BFD shrine waves never advance on the shrine (no MovePoint) [broken-visible]
- Instance: Blackfathom Deeps · Category: (4) · Pattern: new (stale module doc)
- Oracle: `instance_blackfathom_deeps.cpp:96-110` `DoSpawnMobs` — each summon gets `MovePoint(0, <Kelris respawn coords>)`, marching the wave from the side alcoves (x≈-768/-867) to the shrine where the party stands.
- Rust: `blackfathom_deeps.rs:145-160` `spawn_wave` queues plain `MapEffect::SummonCreatureAt` — mobs stand at the walls, ~50 yd from the shrine, outside aggro range. The module doc's justification ("the engine has no instance-driven creature movement verb") is stale: `MapEffect::SummonCreatureScatter` (summon + run-to-destination, dead-despawn — `scripts.rs:796`) and `CreatureMoveToPoint` (`scripts.rs:920`) both exist now.
- Impact: lighting the fires appears to do nothing at the shrine; players must hunt statues-still waves in the alcoves. Completable, visibly wrong.
- Triage: **content-specific** — replace `SummonCreatureAt` with `SummonCreatureScatter { spawn: <alcove>, spawn_radius: 0.0, destination: <Kelris spawn from DB creature guid on map 48>, move_radius: 0.0 }` (or a follow-up `CreatureMoveToPoint` via `on_map_summon`).
- Resolution: **FIXED** — `spawn_wave` now queues `MapEffect::SummonCreatureScatter` with zero radii (`blackfathom_deeps.rs:163-180`): exact alcove spawn point + run-out to Kelris's respawn point, i.e. upstream's `SummonCreature` + `MovePoint(0, respawn)`. The destination comes from `on_creature_create(NPC_KELRIS)` recording his placement position (`blackfathom_deeps.rs:230-234`; creation position = spawn point = `GetRespawnCoord`), and `spawn_wave` bails without it, matching upstream's `if (!pKelris) return`. Stale module-doc claim removed. Regression test: `wave_summons_march_to_kelris_spawn_point`.

## LK-6: Opening-spell chest path skips GO-use script / gotpl dbscript / linked trap — Fathom Stone never summons Baron Aquanis [broken-visible]
- Instance: Blackfathom Deeps (engine-wide) · Category: (2)/(7) · Pattern: **P4 residual**
- Oracle: `SpellEffects.cpp:2148-2151` `Spell::SendLoot` CHEST arm calls the full `gameObjTarget->Use(m_caster)`; `GameObject.cpp:1446-1523` `Use` runs `sScriptDevAIMgr.OnGameObjectUse` (the pGOUse script), `ScriptsStart(SCRIPT_TYPE_GAMEOBJECT_TEMPLATE, …)`, `TriggerLinkedGameObject(user)`, and the chest `eventId` — then loot is taken.
- Rust: `world.rs:77717-77788` `open_lock` chest arm calls only `use_chest` (data6 event + loot-state hook, `world.rs:77796`) + `open_chest_loot`. It never calls `dispatch_go_use_script`, `map_script_on_object_use`, the `GoTemplateUse` dbscript, or `trigger_linked_trap` (the interact path `gameobject_use` at `world.rs:72476-72516` does all four — but a locked chest is always opened via the Opening spell, never that path).
- Concrete divergence: Fathom Stone 177964 (chest, lock 93 → LockType 12, no skill req; opened via Opening) is bound to `GoFathomStone` (`lib.rs:1193`). Upstream, using it summons Baron Aquanis (12876) once (`GOUse_go_fathom_stone`). In the port the script never runs: no Aquanis, no Strange Water Globe (16782) drop, Horde quest 6922 "Baron Aquanis" unobtainable (its P5 start-item never exists), and quest 6921's Fathom Core is looted guardian-free.
- Triage: **general-engine** — extend the chest arm of `open_lock` to mirror `gameobject_use`'s pre-loot sequence (script dispatch gating the gotpl dbscript, instance on-use hook, chest `data[7]` linked trap), shared with the interact path. This also fixes every other locked chest whose GOUse script / gotpl script / linked trap currently only fires on direct clicks.
- Resolution: **FIXED** 2026-07-02 — `open_lock`'s CHEST route now converges on the full `gameobject_use` pipeline (`world.rs:77957-77964`; routing per the pure `open_lock_route`, `world.rs:84627`, = `Spell::SendLoot`'s type switch). `dispatch_go_use_script` therefore fires on the Opening path: the Fathom Stone (lock 93 → LockType 12 `OPEN_TINKERING`, verified in `Lock.dbc` — no skill way, so the gate is skipped) dispatches `GoFathomStone` and Baron Aquanis summons; `map_script_on_object_use`, the GoTemplateUse dbscript (script-consumed-gated), and the `data7` linked trap all ride the same single call site. Tests: `open_lock_routes_a_chest_through_the_full_use_pipeline` + siblings (`world.rs:87074+`).

## LK-7: RFK Agathelos's "Left for Dead" follow-up not ported [broken-subtle]
- Instance: Razorfen Kraul · Category: (4) · Pattern: new
- Oracle: `razorfen_kraul.cpp:250-261` `LeftForDead` SpellScript — when 8555 (Left for Dead, ~200 school damage; cast by Agathelos the Raging 4422 via EventAI row 442203) hits, the target self-casts 8359 (triggered): auras 60+66 = pacify/silence + feign death — the victim is dropped "left for dead".
- Rust: no counterpart — `rg 8555|8359|LeftForDead crates/` finds nothing; `dbscripts_on_spell` has no 8555 rows to compensate. Only the plain damage of 8555 lands.
- Reachability: Agathelos is the RFK end-area boss (1 spawn, map 47); the EventAI cast row is live data.
- Triage: **content-specific** — a `SpellScript` on 8555 (same shape as `SnufflenoseCommand`, `lib.rs:728`): `on_effect` → target triggered-self-casts 8359.
- Resolution: **FIXED** — `LeftForDead` `SpellScript` added (`razorfen_kraul.rs:268-286`), bound `8555 => kalimdor::razorfen_kraul::LeftForDead` in `lib.rs` (next to the 8283 sibling). One deliberate shape difference from the triage note: it rides `on_hit`, not `on_effect` — Spell.dbc 8555 carries a single `SCHOOL_DAMAGE(2)` effect (base 199+1, verified against `data/dbc/Spell.dbc`), and the engine dispatches `SpellScript::on_effect` only from the dummy/script-effect arms, while `on_hit` fires per struck target on a real hit — the same moment upstream's `OnEffectExecute` runs for a damage effect. The victim (`ctx.me()`) triggered-self-casts 8359 (auras 60+66, pacify/silence + feign death) via `ctx.cast_triggered`, = `target->CastSpell(nullptr, 8359, TRIGGERED_OLD_TRIGGERED)`. Regression test: `left_for_dead_is_bound_so_agathelos_drops_his_victims` (registry binding — the dead-code failure mode this class of bug ships as).

# Suspected upstream bug (replicated)

- **WC `SAY_INTRO` (2101) is dead code upstream.** `Creature::AIM_Initialize` calls
  `m_ai->JustRespawned()` at the Disciple's *first* spawn too (`Creature.cpp:924-931`), and instance
  data exists from `Map::Initialize` (`Map.cpp:216`) — so `npc_disciple_of_naralexAI::JustRespawned`
  (`wailing_cavernsScripts.cpp:167-174`) marks `TYPE_DISCIPLE = FAIL` from map load, and
  `instance_wailing_caverns::SetData`'s intro yell (gated `m_auiEncounter[4] == NOT_STARTED`,
  `wailing_caverns.cpp:94`) can never fire: the fourth lord's death arms the escort silently.
  The LK-2 fix replicates this bug-for-bug (the Rust reset hook fires at first spawn as well);
  before it, the port played the yell once. If a human rules this intent-not-behavior, the
  divergence belongs in M4I_AUDIT.md and the reset hook needs a first-spawn carve-out.
  Pinned by `a_spawn_time_fail_arms_the_escort_silently` (`wailing_caverns.rs`).

Resolution: no longer replicated. The Disciple's reset fails the slot only when the event had been
armed or was running, so a fresh instance stays NOT_STARTED and SAY_INTRO plays once. Upstream bug
U81 in `docs/porting/UPSTREAM_BUGS.md` (The Disciple of Naralex never calls the party to the
ritual); fixed in df59b672 (DEEP_W3_dungeons#F39).

# Flagged (needs judgment)

- **Willix escort trimmings** (RFK, cat 4/5): missing on-accept `SAY_WILLIX_READY` (-1047000) + temp faction `FACTION_ESCORT_N_NEUTRAL_PASSIVE` (`razorfen_kraul.cpp:139-153`); at waypoint 46 upstream re-flags him QUESTGIVER and pauses (he stays put) — Rust walks on to path end and despawns (`razorfen_kraul.rs:181-186`). Quest credit itself is faithful (`complete_quest_event`). Cosmetic-to-subtle; cheap content fix, but the temp-faction verb interplay with the engine's escort faction restore needs care.
- **Blueleaf Tubers visible while "buried"** (RFK, cat 2): upstream tubers (20920, `spawntimesecs -43200`) are *unspawned* until the gopher digs (Refresh + 5-min window, `razorfen_kraul.cpp:179-193`); the port places them at load (same dormancy rule as LK-1) and gates them only by `GO_FLAG_INTERACT_COND`, which the gopher clears (`razorfen_kraul.rs:243-253`). Quest 1221 functions; the divergence is visual (all tubers visible) plus no server-side INTERACT_COND backstop on the loot path (client-side gating only). If LK-1's engine fix lands, this module must then arrange the dig to *raise* the tuber, or tubers break — couple the two changes. **2026-07-02: LK-1's engine fix HAS landed — this content change is now due (quest 1221 broken until it lands); see the COUPLED REGRESSION note under LK-1.**
- **GO type-11 transports never animate** (RFK, cat 1-adjacent, P2 family): upstream marks type-11 GOs `GO_FLAG_TRANSPORT|NODESPAWN` + `UPDATEFLAG_TRANSPORT` on the create block (`GameObject.cpp:233-237`); the Rust GO create sends only `ALL|HAS_POSITION` (`crates/wire/src/lib.rs:314-330`), no transport time — the two Mesa Elevators (11898/11899, guids 4700001/4700002, a 130-yd shaft) sit frozen. In RFK they are vestigial (no progression rides them), but the same gap freezes every local elevator (UC/TB lifts, other slices). Create-block code is crash-sensitive per the handoff guardrails → live-verify against the 5875 client before touching.
- **5-man instance state not persisted** (WC/BFD/RFK, cat 6): all three Rust scripts leave `persisted_state()` at `None`; upstream `SaveToDB`s on every DONE and reloads across restarts (`Load`/`OnObjectCreate` re-opening the ward/portal/fires). Only observable if the server restarts under a live bound instance. The BFD `OnObjectCreate` shrine-fire re-activation arm (missing in Rust, portal-only) is unreachable until this exists. Judgment: cost vs a restart-edge case.
- **BFD waves/Aquanis summon ownership**: upstream summons via Kelris/the player (`pKelris->SummonCreature`, `pPlayer->SummonCreature`) so summons enter combat immediately; `SummonCreatureAt` spawns unowned (proximity aggro only). For Aquanis the stone room is small — acceptable; for the waves LK-5's fix subsumes it.

# Item-startquest occurrences (P5 — list only, engine gap tracked elsewhere)

- WC: **Glowing Shard 10441** → quest 6981 "The Glowing Shard" (drops from Mutanus the Devourer 3654 — a script-summoned creature, so also gated on the WC escort working).
- BFD: **Damp Note 16790** → quest 6564 "Allegiance to the Old Gods" (Blackfathom Tide Priestess 4802).
- BFD: **Strange Water Globe 16782** → quest 6922 "Baron Aquanis" (drops from Baron Aquanis 12876 — currently double-blocked by LK-6).
- RFK: **Small Scroll 17008** → quest 6522 "An Unholy Alliance" (Charlga Razorflank 4421).
- RFC: none.

# Checked & faithful

- WC backbone: 4-lords→SPECIAL arming, one-shot SAY_INTRO (2101), FAIL re-arm logic, slot storage/tests (`wailing_caverns.rs:76-118` = `SetData` upstream); EventAI rows 366902…367303/365401-06 (aggro→1, evade→2, death→3 via action 34) present and action 34 → `SetData` implemented in the engine.
- WC escort: full 3-stop ritual state machine matches the C++ switch step-for-step (timers 2000/1000/20000/10000/5000/3000/7000/8000/30000; wave-stall resume via `on_summon_died` +2000; upstream's case-12 non-increment — not mirrored after all, see the resolution below); potion <80%/45 s and Sleep 30 s gates; aggro-line 90/10 roll; Mutanus/point≥30 yell selection; gossip MARK buff + 699/698 pages; `waypoint_path` 3678 (79 pts, stops 12/30/70) present and the engine explicitly falls back to the shared waypoint-path store (`world.rs:49039-49053`).
  Resolution: the case-12 non-increment is an upstream bug, not a deliberate choice: it leaves
  step 12 re-running every 30 s and step 13 (both despawns and `DespawnAll`) dead. The port
  advances to step 13 (`wailing_caverns.rs`, pinned by `the_flight_out_advances_to_the_despawn_step`);
  filed in `docs/porting/UPSTREAM_BUGS.md` (The Naralex outro never reaches its despawn step).
- WC chest turn-in path: GO questgiver status/hello answered for gameobjects (`world.rs:60999-61092`, `giver_relations`), so 7944 completes once spawn gating is fixed.
- BFD: fires GOUse gating faithful (Kelris-DONE gate, no restart after DONE); refuted my own "consumed use shouldn't swing the button" hypothesis — upstream's BUTTON arm swings + triggers linked GO regardless of scriptReturnValue (`GameObject.cpp:1467-1490`), Rust matches; per-fire 3 s wave timers and wave compositions (3/2/4/10 at positions) exact; portal opens via `UseDoorOrButton` on DONE; Kelris tracked through `on_creature_death` (the DB lacks the SET_INST_DATA row the upstream comment expects — the Rust hook covers it).
- BFD data: Blessing of Blackfathom trap 94039 (spell 8733) is **unspawned in the DB**, and upstream `TriggerLinkedGameObject` also needs a spawned trap GO → inert in both = parity. Morridune (6729) spawn scripts (altar 103016 gotpl-use + Aku'mai 4829 death) use commands 31/10 only — both implemented; the BUTTON interact path runs gotpl dbscripts + linked traps. Sapphires of Aku'Mai spawn on map 1 (exterior cave) — quest 6563 fine; Pitted Iron Chest (5359) on map 48 — quest 971 fine.
- RFK: ward-keeper tally/decrement and last-death ward opening exact (`instance_razorfen_kraul.cpp:63-76`); EventAI 462501 (death → 34(1,3)) present; ward 21099 + BFD portal 21117 flags 0x22 (LOCKED|NODESPAWN) → script-only doors, click-proof client-side. Gopher dig loop functional (nearest INTERACT_COND tuber in 40 yd, move, unflag, resume follow); Snufflenose Command bound (spell 8283 → notify). Willix path data complete (script_waypoint 4508: 47 pts covering all scripted stops); boar ambush pairs at 15/45 with 25 s OOC despawn and attack-Willix faithful.
- RFC (no upstream script — DB-driven audit): 13 GO spawns are doodads/braziers (type 5/8, inert), zero dbscripts rows touch map-389 content, no door/lever/key/trap mechanics exist upstream; quests 5722/5723/5724/5725/5728/5761 ride generic relations/loot (Maur Grimtotem 11834 dead pose via `creature_template_addon.stand_state=7`, loader reads template addons; npcflags=2 questgiver); entrance areatrigger 2230 (level 8, no key/quest condition) matches the other three (228/244/257 — none of these dungeons has an attunement gate).
- Graveyards (P6): `game_graveyard_zone` links exist for all four zones — 718→GY 10, 719→92/512, 491→39, 2437→850; no `world_safe_locs` inside the maps (correct: ghosts route to the exterior graveyard).
- dbscripts command coverage: every dbscript row reachable from these four instances uses commands {0,1,3,10,31} ⊆ implemented set; **no engine-gap command rows found**.

# Ledger & doc discrepancies

- `wailing_caverns.rs:9-12` module doc claims the player-enter hook doesn't exist — stale; `MapScript::on_player_enter` exists and deadmines.rs uses it (LK-1). *(Doc reworded with the LK-3 fix: it now names the real blocker — script-spawn GO dormancy, the LK-1 engine half.)*
- `blackfathom_deeps.rs:8-11` module doc claims "the engine has no instance-driven creature movement verb" — stale; `SummonCreatureScatter`/`CreatureMoveToPoint` exist (LK-5). *(Removed with the LK-5 fix; only the cosmetic Y fan-out deviation remains documented.)*
- Upstream comment expects Kelris's EventAI to `SetData(1,3)`; the vanilla DB carries no such row — the Rust `on_creature_death` hook is the (correct) compensating implementation, worth a code comment so nobody "fixes" it into double-set.

# Coverage

- Oracle files read in full: wailing_caverns{.cpp,.h}, wailing_cavernsScripts.cpp, instance_blackfathom_deeps.cpp + blackfathom_deeps.h, instance_razorfen_kraul.cpp, razorfen_kraul{.cpp,.h}; GameObject::Use + Spell::SendLoot chest arms.
- Rust read in full: kalimdor/{wailing_caverns,blackfathom_deeps,razorfen_kraul}.rs, lib.rs registrations, MapScript/CreatureScript/GoUseScript traits, engine paths: gameobject_use, gameobject_self_use, open_lock, use_chest, trigger_linked_trap, despawn/activate/dormancy, escort runtime, questgiver status.
- DB oracles: gameobject/gameobject_template/addon, creature/creature_template(_addon), creature_ai_scripts, all 10 dbscripts tables, quest_template + relations, areatrigger_teleport/involvedrelation, item_template.startquest joined to per-map loot, game_graveyard_zone/world_safe_locs, waypoint_path/script_waypoint; Lock.dbc + Spell.dbc parsed for locks 43/85/93 and spells 8555/8359/8733.
- Not covered: live-client verification of type-11 elevator animation and of BFD wave aggro behavior (flagged); RFC boss EventAI rows beyond SET_INST_DATA usage (generic EventAI coverage settled by ai__ScriptMgr_dbscripts audit).
- Tests run: none (read-only audit; existing in-module unit tests inspected, not executed).
