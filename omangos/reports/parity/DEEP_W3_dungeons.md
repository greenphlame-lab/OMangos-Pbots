---
area: deep parity W3 — dungeon scripts
slice: the 17 scripted 5-man dungeons (C++ ScriptDevAI dirs vs crates/content), in 4 groups
cpp_root: ../mangos-classic
baseline: 547c55eb9cd6b7795d2951f844d679d3d7f18957
status: FIXED (deep-check minors batch 3, 2026-10-21)
checked: 2026-10-20
---

# Summary

Rust `d1bd6bb4`. Four self-verifying finders compared every instance script and every boss, NPC,
GO and area-trigger script against cmangos ScriptDevAI. Each one applied the four gates itself and
recorded where it looked for the behaviour (refutation_attempt). The orchestrator re-read all 3
criticals on both sides, plus the DB, and all held. The run cost about 1.32M tokens.

**CONFIRMED: 39** (3 critical, 21 major, 15 minor).

The criticals are two blockers:
- **Sunken Temple, Avatar of Hakkar:** the ritual is bound to the wrong event id (3130 instead of 8502),
  and the Avatar's death reports the pre-morph entry, so the encounter can neither start nor finish.
- **Stratholme, Ramstein:** he is summoned behind the Slaughterhouse door with no move and gets shut in.

A recurring major pattern is summons created with a 0 ms out-of-combat despawn where upstream uses
dead-despawn (Plaguemaw, Postmaster Malown, the Wailing Caverns waves), so the summons vanish.
Morph-by-guid also loses the new entry (Balnazzar has the same defect as the Avatar).

Dungeons with no ScriptDevAI directory (e.g. Ragefire Chasm) run on DB EventAI only and are out of
scope here; the EventAI engine is covered elsewhere. Raw output: `deep_proofs/w3/w3_results.json`.

# Findings (CONFIRMED-DIVERGENCE — passed all four gates)

## F1: [stratholme] Ramstein is summoned behind the Slaughterhouse door and never walks out, and the door shuts on him after 10 s [severity: critical]
- Lead id: `stratholme-01`
- Difference: Upstream summons Ramstein inside the Slaughterhouse and immediately sends him with MovePoint to the centre of Slaughter Square. The Slaughterhouse door opens for 10 s while he walks out, then closes behind him. Rust summons him at the same inside point with no movement. Ramstein (10439) is MovementType 0 with no path, so he stands idle behind GO 175405, and the 10 s timer closes the door with him inside.
- C++: mangos-classic stratholme.cpp:362-375 (TYPE_RAMSTEIN SPECIAL, abomCount==0): DoOpenSlaughterhouseDoor(true); m_slaughterDoorTimer = 10s; ramstein = baron->SummonCreature(NPC_RAMSTEIN, stratholmeLocation[2]...); ramstein->GetMotionMaster()->MovePoint(0, stratholmeLocation[5].x/y/z) (4033.0,-3431.0 = square centre). Update() closes the door via m_slaughterDoorTimer.
- Rust: crates/content/src/eastern_kingdoms/stratholme.rs:2011-2041: the abominations.is_empty() arm pushes SetDoorOpen(GO_ZIGGURAT_DOOR_RAMSTEIN, true), sets slaughter_door_ms = 10_000, and pushes MapEffect::SummonCreatureAt{NPC_RAMSTEIN, RAMSTEIN_POS (4032.6,-3378.5)}. No move is issued. update() at :2357-2366 closes the door after 10 s. world.rs:76790-76802 SummonCreatureAt is a bare temp summon, with no movement and no attack.
- Example: The 13th abomination dies near the slaughter port (about y=-3469). Ramstein appears at y=-3378.5, behind door 175405 (DB position y=-3388.8), and stands still about 80 yd from the party. After 10 s the door closes. Ramstein's DONE is the only thing that starts the Mindless Undead and Black Guard waves, and the Baron door (175796) opens only when the Black Guards reach DONE. If no player reaches his aggro radius inside the 10 s window, Ramstein cannot be reached and the Baron cannot be reached.
- Reachability: Every Stratholme undead-side run that reaches Slaughter Square. The abominations are 13 DB spawns (4+9), and their last death runs this arm. Ramstein's template is MovementType 0 with no creature_movement_template rows. His EventAI rows are only a timer yell, Trample and Knockout, so nothing else moves him. The only escape is a player running about 75 yd to the door within 10 s, or a client-clickable door, which I did not verify.
- Refutation attempt: I grepped stratholme.rs for NPC_RAMSTEIN and RAMSTEIN_POS. There is no on_creature_create arm for him and nothing moves him. Effects that could have moved him exist (SummonCreatureScatter, CreatureMoveToPoint), but this arm uses neither. I checked creature_template 10439 (movementtype 0), creature_movement_template (no rows) and creature_ai_scripts (no movement action). I checked the GO positions: 175405 at y=-3388.84, 175796 at y=-3364.54, so the summon point is between them. The Rust test the_last_abomination_looses_ramstein only asserts that a SummonCreatureAt exists. Prior audit DUNGEON_AUDIT_scholo_strat.md:470 calls the 'Ramstein spawn loc' a match and missed the MovePoint. No ADR, M4I, UPSTREAM_BUGS or DIVERGENCE_REGISTER entry. Not in BURNDOWN.
- Verification: orchestrator: C++ stratholme.cpp:293-294 SummonCreature then MovePoint(stratholmeLocation[5]); Rust stratholme.rs:2029-2040 SummonCreatureAt with no move; DB 10439 MovementType 0
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-encounters @ddb2212c5, merged to main): New MapEffect::SummonCreatureMovePoint: a dead-despawn summon that gets an exact point move on arrival, reusing the scatter pending-move plumbing. Ramstein now uses it to walk to the square centre (stratholmeLocation[5]). The existing test only checked that some SummonCreatureAt existed; it now pins the summon point and the destination. Red was shown by a mutant whose destination equals the spawn point (stand still). Test: content eastern_kingdoms::stratholme::instance_tests::the_last_abomination_looses_ramstein (RED before, GREEN after).

## F2: [sunken_temple] Avatar of Hakkar ritual can never start: the native handler is bound to the Razorfen Downs gong event (3130) instead of event 8502 (Awaken the Soulflayer / Egg of Hakkar) [severity: critical]
- Lead id: `sunken_temple-01`
- Difference: Upstream starts the Avatar ritual from scripted_event_id 8502 (event_avatar_of_hakkar). Spell 12346 'Awaken the Soulflayer' sends that event when the Egg of Hakkar (10465) or Yeh'kinya's Scroll (10818) is used at spell focus 424. Rust binds AvatarOfHakkarEvent to event 3130, which is the Tuten'kash gong in Razorfen Downs (GO 148917, spawned only on map 129). Event 8502 has no native binding and no dbscripts_on_event rows, so TYPE_AVATAR never reaches IN_PROGRESS in Sunken Temple. The Shade of Hakkar, the waves, the flames and the Avatar of Hakkar are all unreachable.
- C++: sunken_temple/sunken_templeScripts.cpp ProcessEventId_event_avatar_of_hakkar, registered as 'event_avatar_of_hakkar'. DB: scripted_event_id 8502 -> event_avatar_of_hakkar; 3130 -> event_go_tutenkash_gong (razorfen_downs/instance_razorfen_downs.cpp:182).
- Rust: crates/content/src/lib.rs:1379-1381 `3130 => eastern_kingdoms::sunken_temple::AvatarOfHakkarEvent` (its comment calls 3130 'the Gong of Hakkar'). No 8502 entry anywhere in lib.rs. Events are bound by code only (ScriptRegistry::bind_event / event_script, scripts.rs:2069-2077), and scripted_event_id is not read.
- Example: A player on The Avatar of Hakkar uses the Egg of Hakkar at the altar. Spell 12346 runs SEND_EVENT 8502, world.rs:34572 calls dispatch_event_script(8502), finds no binding, then start_dbscript(Event, 8502) finds 0 rows. No Shade appears, the flames stay NO_INTERACT and the Avatar never spawns.
- Reachability: Every Sunken Temple run that attempts the Avatar. Measured: spell_template 12346 effect1=61 (SEND_EVENT) misc 8502, reagent items 10465/10818. gameobject 148917 (data2=3130) has one spawn, on map 129. dbscripts_on_event has 0 rows for 8502 and 3130.
- Refutation attempt: Checked whether any ST gameobject carries event 3130: no; the only 3130 goober is the RFD gong. Checked for a name-keyed scripted_event_id loader: none; lib.rs binds by id only. Checked dbscripts_on_event 8502: empty. Checked use_goober and the spell SEND_EVENT paths: both go through dispatch_event_script(event id). Prior report DUNGEON_AUDIT_midhigh.md MH-1/MH-8 asserted 'gong 148917 → event 3130'; that premise is false for map 109. Not in BURNDOWN OPEN rows, DIVERGENCE_REGISTER or UPSTREAM_BUGS. In RFD the stray binding is harmless: set_data(4) is ignored by InstanceRazorfenDowns.
- Verification: orchestrator: lib.rs:1381 binds 3130 to AvatarOfHakkarEvent and nothing binds 8502; DB scripted_event_id 3130=event_go_tutenkash_gong, 8502=event_avatar_of_hakkar
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-encounters @ddb2212c5, merged to main): AvatarOfHakkarEvent rebound from 3130 (the RFD Tuten'kash gong) to 8502 (spell 12346 Awaken the Soulflayer SEND_EVENT); doc comments corrected. Commit 7f9b1311. Test: content tests::the_avatar_ritual_is_bound_to_the_soulflayer_event_not_the_rfd_gong (RED before, GREEN after).

## F3: [sunken_temple] Avatar of Hakkar's death and evade report the Shade's entry (8440), so TYPE_AVATAR never reaches DONE and the combat doors never reopen (engine: morphed creatures keep the guid entry in instance hooks) [severity: critical]
- Lead id: `sunken_temple-02`
- Difference: SummonHakkar morphs the Shade (8440) into the Avatar (8443) with ctx.morph, which keeps the original guid. The instance death and evade hooks are fed creature.entry(), which is ObjectGuid::entry() and still returns 8440. InstanceSunkenTemple::on_creature_death matches NPC_AVATAR_OF_HAKKAR (8443) and never fires. TYPE_AVATAR therefore stays IN_PROGRESS, and the Hakkar combat doors 149432/149433 (shut at IN_PROGRESS) stay closed after the kill. An Avatar-only wipe does not FAIL the event either. This is an engine defect, reported here because it breaks this encounter specifically.
- C++: instance_sunken_temple.cpp OnCreatureDeath: `case NPC_AVATAR_OF_HAKKAR: SetData(TYPE_AVATAR, DONE)`, using GetEntry(), which is 8443 after Creature::UpdateEntry. SetData then runs DoUseDoorOrButton(GO_HAKKAR_DOOR_1/2) for DONE. OnCreatureEvade has NPC_AVATAR_OF_HAKKAR -> FAIL.
- Rust: world.rs:58595 `self.map_script_on_creature_death(creature.entry(), creature, killer)`, where creature is an ObjectGuid. shared/src/guid.rs:206 entry() reads the guid's entry bits. world.rs:49921-50020 morph_creature_reporting/finish_morph sets `fields.guid = original`, so the guid keeps 8440. sunken_temple.rs on_creature_death arm `NPC_AVATAR_OF_HAKKAR => self.set_data(TYPE_AVATAR, ENCOUNTER_DONE)` and the on_creature_evade arm compare against 8443.
- Example: The fourth flame is doused, the Shade casts 12639 and becomes the Avatar, and the party kills it. The hook reports entry 8440, so neither on_creature_death arm matches. set_avatar_data(DONE) never runs, the doors stay shut, and the gong/egg cannot restart the ritual because the slot is still IN_PROGRESS.
- Reachability: Every successful Avatar kill, once sunken_temple-01 is fixed (01 currently masks it). The Shade guid is minted with entry 8440: creature_stats.rs:1207 from_high_entry_counter(Unit, entry, counter). The doors are type 0 and flank the shade spawn at (-466,272), at (-420,276) and (-512,276).
- Refutation attempt: Looked for a morph-aware entry in the death path: morph_origins is only used for respawn revert (world.rs:26773, 31532, 31648). Looked for EventAI SET_INST_DATA on 8443 death: creature_ai_scripts 8443 has no death or SET_INST_DATA row. MH-8 'FIXED' is covered only by a unit test that calls on_creature_death(NPC_AVATAR_OF_HAKKAR, ...) directly and never goes through the engine. No OPEN BURNDOWN row covers morph and entry hooks.
- Verification: orchestrator: world.rs:58595 passes creature.entry() (the guid entry bits, guid.rs:206) and finish_morph keeps the original guid (world.rs:~50015), so the Avatar dies as 8440
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-encounters @ddb2212c5, merged to main): New MapState::live_creature_entry (the live template entry, falling back to guid.entry()). Used at the evade, enter-combat and death hooks, and for kill credit, AV kills, death dbscripts and SummonedCreatureJustDied. A morphed creature (Shade->Avatar, Balnazzar) now reports the entry it currently has, as upstream GetEntry() does after UpdateEntry. Commit bdc495bf. Test: world-core world::tests::a_morphed_creature_reports_its_current_entry_to_the_instance_hooks (RED before, GREEN after).

## F4: [blackrock_depths] Tomb of the Seven: after a wipe, every woken dwarf stays permanently hostile (faction 754 never restored) [severity: major]
- Lead id: `blackrock_depths-01`
- Difference: Upstream wakes each dwarf with a temporary faction that reverts when it reaches home or respawns. The port sets the hostile faction permanently. A wipe therefore leaves every dwarf that was woken hostile (754): the ones still alive after the evade, and the dead ones that the FAIL arm respawns. If Doom'rel had been woken, players can no longer talk to him to restart the challenge. The remaining dwarves all aggro on sight instead of rejoining the one-per-round gauntlet.
- C++: instance_blackrock_depths.cpp DoCallNextDwarf: pDwarf->SetFactionTemporary(FACTION_DWARF_HOSTILE, TEMPFACTION_RESTORE_RESPAWN | TEMPFACTION_RESTORE_REACH_HOME); SetData(TYPE_TOMB_OF_SEVEN, FAIL) respawns only the dead dwarves (!IsAlive) and relies on the REACH_HOME restore for the living ones.
- Rust: blackrock_depths.rs:2250 call_next_dwarf pushes MapEffect::EngageCreature{faction:754}. world.rs:77031 applies it with set_creature_faction(guid, faction), a permanent write (world.rs:49661) that records no temp_faction_restore entry. The FAIL arm (blackrock_depths.rs:2449) pushes RespawnCreature for every dwarf. respawn_creature (world.rs:31663) restores a faction only from temp_faction_restore with TEMPFACTION_RESTORE_RESPAWN, and evade (world.rs:58177) only restores REACH_HOME temp factions, so neither reverts 754.
- Example: Accept Doom'rel's challenge. Angerrel, Seethrel and Doperel are woken (754), then the party wipes. They evade, FAIL fires, and they keep 754, so they attack the party on re-entry. If the wipe came at round 7, Doom'rel is also 754 and his challenge gossip cannot be opened (he is hostile).
- Reachability: Map 230: all seven Tomb dwarves (9034-9040) are spawned and start at faction 35. Doom'rel 9039 has ScriptName boss_doomrel, bound in lib.rs:363. Any wipe during the gauntlet reaches this.
- Refutation attempt: I looked for a restore elsewhere. MapEffect::EngageCreature handler (world.rs:77031-77039): plain set_creature_faction. set_creature_faction_temporary (world.rs:49675) is the only path that writes temp_faction_restore, and EngageCreature does not use it. restore_temp_faction_on is called only for temp entries. The Tomb dwarves are EventAI; their creature_ai_scripts set no faction. Not in BURNDOWN (BRD rows 1-15 are all FIXED and none covers dwarf factions), not in DIVERGENCE_REGISTER, M4I_AUDIT or ADRs.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: Already fixed before batch 5 (by e67c0ea3), re-verified at 581504e9 by the batch 5 agent: Already fixed at base by e67c0ea3 (batch 4). call_next_dwarf (blackrock_depths.rs:2283) pushes EngageCreature{faction 754, flags RESTORE_RESPAWN|RESTORE_REACH_HOME}. world.rs:84371 applies it through set_creature_faction_temporary. Pinned by blackrock_depths::tests::the_tomb_challenge_seals_the_door_and_wakes_the_first_dwarf. One residual difference in the FAIL arm is listed under new_gaps.

## F5: [blackrock_depths] Ring of Law: arena crowd (54 Dark Iron spawns) never turns neutral on completion [severity: major]
- Lead id: `blackrock_depths-02`
- Difference: When the normal Ring of Law event finishes (DONE, not the Theldren SPECIAL variant), upstream switches every crowd NPC in the stands to FACTION_ARENA_NEUTRAL (15). The port never collects the crowd and never changes its faction, so all 54 hostile spectators/soldiers/senators in the stands stay hostile after the event.
- C++: instance_blackrock_depths.cpp OnCreatureCreate: arena-crowd entries (8916/8896/8902/8904/8893/8894/8895) inside aArenaCrowdVolume go into m_sArenaCrowdNpcGuids. SetData(TYPE_RING_OF_LAW, DONE) when not SPECIAL calls SetFactionTemporary(FACTION_ARENA_NEUTRAL, TEMPFACTION_RESTORE_RESPAWN) on each.
- Rust: blackrock_depths.rs:2320-2330: the TYPE_RING_OF_LAW arm only stores the slot and respawns GO_ARENA_SPOILS on the SPECIAL variant. Its comment calls the crowd neutralise 'cosmetic'. on_creature_create keeps no crowd list, and rg '8916|ARENA_NEUTRAL' finds nothing outside that comment (line 2000).
- Example: Finish the Ring of Law with the normal ring boss. The Arena Spectators and Anvilrage Soldiers/Medics/Officers in the stands stay faction 54 and keep attacking players who walk the stands or exit route, where upstream they would be neutral.
- Reachability: DB: 54 creatures of those entries sit inside the volume (center 595.78,-188.65, z -38.63..-28.63, r 69) on map 230, all faction 54 (FactionTemplate 54 hostile mask = players). Every normal Ring of Law completion reaches this.
- Refutation attempt: Searched for any crowd handling in blackrock_depths.rs (GrimstoneAi, InstanceBlackrockDepths), lib.rs and world-core: none. The 'cosmetic' label is only a code comment; it is not recorded in DIVERGENCE_REGISTER.md, M4I_AUDIT intentional divergences or UPSTREAM_BUGS.md. A faction change on 54 hostile mobs is not cosmetic. No BURNDOWN row.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: Already fixed before batch 5 (by e67c0ea3), re-verified at 581504e9 by the batch 5 agent: Already fixed at base by e67c0ea3 (batch 4). The arena crowd is collected in on_creature_create inside the volume (blackrock_depths.rs:2689) and turned to FACTION_ARENA_NEUTRAL (15) temporarily on a normal Ring of Law DONE (:2365). Pinned by winning_the_ring_of_law_turns_the_arena_crowd_neutral.

## F6: [blackrock_depths] Princess Moira melees: upstream's caster profile (no melee, 25 yd attack distance) is not applied [severity: major]
- Lead id: `blackrock_depths-03`
- Difference: Upstream Reset sets m_meleeEnabled=false and m_attackDistance=25, so Moira holds 25 yd and only casts. MoiraAi applies neither, so she closes to melee range and auto-attacks like a plain melee mob. The engine already provides set_melee_enabled and set_ranged_mode, and Whitemane uses them.
- C++: boss_emperor_dagran_thaurissan.cpp boss_moira_bronzebeardAI::Reset: m_attackDistance = 25.0f; m_meleeEnabled = false; UpdateAI has no DoMeleeAttackIfReady ('No meele?').
- Rust: blackrock_depths.rs:513 MoiraAi: its doc says 'Deferred: the caster profile (m_meleeEnabled = false, m_attackDistance = 25) so she may close to melee here'. reset() only rewrites timers. No set_melee_enabled(false) or set_ranged_mode call. ScriptCtx::set_melee_enabled (world.rs:4827) and set_ranged_mode (world.rs:3652) exist; scarlet_monastery.rs:974/981 uses both.
- Example: Pull Dagran's throne room: Moira chases the tank or her target into melee range and swings, instead of standing back at 25 yd casting Mind Blast, SW:P and Smite and healing the Emperor.
- Reachability: Map 230: one spawn of Moira (8929, ScriptName boss_moira_bronzebeard, bound at lib.rs:361). She is engaged on every Emperor kill unless she has been replaced by the Priestess (which keeps the same AI).
- Refutation attempt: Checked whether the engine infers caster mode for scripted creatures: it does not; ranged mode is opt-in via set_ranged_mode or EventAI ACTION_T_RANGED_MOVEMENT, and 8929 has an empty AIName. The prior DUNGEON_AUDIT_brd.md:567 noted this as an infra gap, but both verbs now exist. No BURNDOWN row (only BRD-6 mentions Moira). No ADR or divergence entry. The 'Deferred' note itself breaks the no-placeholder rule.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit ab631517: Moira's reset sets a 25 yd attack distance and turns melee off. The 'Deferred' note is removed. Test: content blackrock_depths::moira_tests::moira_holds_twenty_five_yards_and_never_swings.

## F7: [blackrock_spire] Emberseer finishes growing in 30 s instead of 60 s, and never visibly grows (16048/16049 never cast) [severity: major]
- Lead id: `blackrock_spire-01`
- Difference: Upstream starts the growth by casting SPELL_EMBERSEER_GROWING 16048 on Emberseer. That aura (aura 23, amplitude 3000 ms, duration index 3 = 60 s) triggers 16049 every 3 s. 16049 adds a MOD_SCALE stack (aura 61, +5% per stack) and sends AI_EVENT_CUSTOM_A (SpellEffects.cpp:552), so the 20th pulse and the transform come at 60 s. The port replaces the aura with an instance timer that pulses every 1.5 s, so he reaches full strength in 30 s and the party gets half the incarcerator window. Because the aura is never cast, Emberseer also never scales up.
- C++: instance_blackrock_spire.cpp DoProcessEmberseerEvent: pEmberseer->CastSpell(pEmberseer, SPELL_EMBERSEER_GROWING=16048, TRIGGERED_OLD_TRIGGERED). SpellEffects.cpp:552 case 16049 → SendAIEvent(AI_EVENT_CUSTOM_A). boss_pyroguard_emberseer.cpp DoHandleEmberseerGrowing transforms at 20 stacks. DB: 16048 effectamplitude1=3000, effecttriggerspell1=16049, durationindex 3 (60000 ms). 16049 effect2 aura 61 bp 4, stackamount 50.
- Rust: blackrock_spire.rs:609 const EMBERSEER_GROW_INTERVAL_MS: u32 = 1_500. update() (~1823-1840) pushes NotifyCreature(EVENT_EMBERSEER_GROW) every 1.5 s, 20 times. rg '16_048|16049' finds only a comment; no cast of 16048 anywhere.
- Example: Use the Altar of Emberseer: Emberseer transforms and engages 30 s later (20 × 1.5 s), at his original size, while upstream takes 60 s with him visibly growing each 3 s tick.
- Reachability: Map 229: Pyroguard Emberseer 9816 is spawned once. The altar event (4884) is required for UBRS progression past Emberseer, so every UBRS run reaches this.
- Refutation attempt: DUNGEON_AUDIT_brs.md:283 calls this 'behaviorally equivalent ... (verified stack count/cadence)'. The DB contradicts that: the amplitude is 3000 ms, not 1500, and SpellDuration.dbc row 3 is 60000 ms. That report is a lead, not a decision record. Not in DIVERGENCE_REGISTER, M4I_AUDIT intentional divergences or BURNDOWN (BRS-1..6 are all different issues).
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit 23415fc2: the altar has Emberseer cast Emberseer Growing (16048) on himself. The 16049 dummy sends AI_EVENT_CUSTOM_A each 3 s, so he grows for 60 s. The instance's 1.5 s pulse clock is removed. Test: world-core world::generic_effects_tests::emberseer_growing_tells_the_casters_ai_it_grew; content blackrock_spire::tests::the_altar_frees_the_incarcerators_and_grows_emberseer_to_full (updated).

## F8: [dire_maul] Event 8428 never suppresses its DB script, so Xorothian Glyphs summon the Dreadsteed without doing the ritual [severity: major]
- Lead id: `dire_maul-01`
- Difference: Upstream's event_spells_warlock_dreadsteed returns true, which blocks dbscripts_on_event, whenever its conditions fail. For 8428 the condition is TYPE_DREADSTEED == SPECIAL, which the wave AI sets only after all ten demon waves. Rust's DreadsteedRitualEvent never overrides EventScript::suppresses_default, so the engine always runs the 8428 DB script, which spawns the portal and the Xorothian Dreadsteed (14502).
- C++: dire_maul.cpp:42-80: for EVENT_ID_SUMMON_DREADSTEED, `if (GetData(TYPE_DREADSTEED) == SPECIAL) { SetData(DONE); return false; }` and otherwise falls to the final `return true;`, which suppresses Map::ScriptsStart(sEventScripts).
- Rust: crates/content/src/kalimdor/dire_maul.rs:862-889 DreadsteedRitualEvent::process. The 8428 arm only does map_set_data(DONE) when state is SPECIAL, and no suppresses_default override exists (default false, scripts.rs:870-872). world.rs:34570-34585 SEND_EVENT: `let suppressed = self.dispatch_event_script(..); if !suppressed { self.start_dbscript(ScriptKind::Event, event, ..) }`.
- Example: A warlock on quest 7631 stands at the always-spawned spell focus 179675 (gameobject guid 4290368, spawntime 180) and uses Xorothian Glyphs (item 18670, spell 23152, RequiresSpellFocus 1264) before releasing J'eevee or finishing the waves. Rust runs dbscripts_on_event 8428: it respawns portal 4290345, despawns the circle, and summons 14502 for 9,000,000 ms. The Dreadsteed fight starts without the 8-minute ritual.
- Reachability: Warlock level-60 mount quest (7631) in Dire Maul West. The Glyphs are a quest item, and focus 179675 is permanently spawned, so the bypass needs no setup.
- Refutation attempt: I checked EventScript (scripts.rs:859-873) and dispatch_event_script (world.rs:35658-35680): suppression is the static suppresses_default flag only. I grepped dire_maul.rs for suppresses_default: none. I verified dbscripts_on_event 8428 rows (command 10 summons 14502, command 9 respawns guid 4290345) and that spell 23152 sends event 8428. The only guards in the DB script are 'terminate if 14502/14504 already spawned', which do not stop a first summon. The same gap affects 8420 (the J'eevee say/face lines run on a refused re-trigger, which is cosmetic). No decision entry. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit 9d7db327: DB-script suppression is now decided on each call. Event 8428 suppresses its DB script unless the slot is SPECIAL, and 8420 unless it is NOT_STARTED or FAIL. Test: content dire_maul::dreadsteed_event_tests::the_glyphs_before_the_ritual_suppress_the_dreadsteed_db_script, the_glyphs_after_the_waves_let_the_db_script_summon_the_dreadsteed, a_refused_jar_suppresses_its_db_script.

## F9: [dire_maul] J'eevee is summoned without her waypoint path 1, so the Bell, Wheel and Candle are never respawned or lit [severity: major]
- Lead id: `dire_maul-02`
- Difference: Upstream starts J'eevee on MoveWaypoint(1). Her path-1 movement scripts respawn and activate the three survival objects: Bell of Dethmoora 4290344, Wheel of the Black March 4290342 and Doomsday Candle 4290343, all spawned -900, so dormant. They also speak her lines and finally despawn her. Rust summons J'eevee with ctx.summon_at and no path. 14500 is MovementType 0, so she never moves and none of those scripts run.
- C++: dire_maul.cpp:58-60 `if (Creature* pImp = SummonCreature(NPC_JEEVEE, ...)) pImp->GetMotionMaster()->MoveWaypoint(1);`.
- Rust: dire_maul.rs:871-884 summon_at(NPC_JEEVEE, RITUAL_SUMMON_SPOT, TempSpawn::dead(), None, None). The doc comment at :852-853 calls the amble 'cosmetic ritual flavor the summon path does not drive'. world.rs:2664-2691 summon_at starts no path. A path-capable variant exists (ScriptCtx::summon_on_path at world.rs:6033 and MapEffect::SummonCreatureOnPath).
- Example: A warlock uses J'eevee's Jar. In Rust, J'eevee stands on the pedestal and is silent (no 9705/9702-9704). Movement scripts 1450005-1450007 never run (command 9 respawns guids 4290344/4290342/4290343, command 13 activates them), and 1450008 never despawns her. The bell, wheel and candle never appear, so the party never gets Ritual Bell Aura, Black March Blessing or Ritual Candle Aura during the ten waves. InstanceDireMaul's lighting, pulse, snuff and fail logic (on_object_use, update) has nothing to act on, so the all-dark fail condition can never arm.
- Reachability: Every Dreadsteed ritual (quest 7631, event 8420 via spell 23136 J'eevee's Jar). creature_movement_template entry 14500 path 1 points 1-5 carry script ids 1450004-1450008. creature_template 14500 has movementtype 0. The three objects are DB spawns with spawntimesecs -900.
- Refutation attempt: I grepped crates for JEEVEE and 14500: only dire_maul.rs, which uses no path. I confirmed with the dbscripts_on_creature_movement rows that the objects' only spawner is the path-1 script. Prior audit DUNGEON_AUDIT_diremaul.md:206-209 noticed the missing path but misidentified guids 4290342-44 as 'ritual circle + side portals' and called it cosmetic. They are the three survival objects (gameobject ids 179672/179673/179674). Not in BURNDOWN. No decision entry.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit 9d7db327: J'eevee is summoned onto creature_movement_template path 1, running, so her movement scripts respawn and light the Bell, the Wheel and the Candle. Test: content dire_maul::dreadsteed_event_tests::jeevee_is_summoned_onto_her_path_one.

## F10: [gnomeregan] Blastmaster Emi fights back while planting charges, so the wave and phase clock stalls [severity: major]
- Lead id: `gnomeregan-01`
- Difference: Upstream blocks Emi's MoveInLineOfSight and AttackStart during the charge-preparation phases (11, 13, 26, 28). She never takes a victim, and her OOC phase timer keeps running while the Caverndeep waves pour in. Rust has no veto: when an ambusher hits her she takes a victim. Its update gates the whole phase machine on `ctx.victim().is_some()`, so each fight freezes the event clock and the wave cadence differs from upstream.
- C++: gnomeregan.cpp npc_blastmaster_emi_shortfuseAI: IsPreparingExplosiveCharge() (m_uiPhase 11/13/26/28) gates MoveInLineOfSight and AttackStart. UpdateEscortAI runs the phase timer when `!m_creature->GetVictim()`.
- Rust: gnomeregan.rs BlastmasterEmiAi has no move_in_line_of_sight/attack veto. update: `if self.phase_timer == 0 || ctx.victim().is_some() { return; }`. CreatureScript has no AttackStart veto hook (scripts.rs hook list).
- Example: At WP11 (phase 11 pending, 15 s timer) the pack-1 ambushers reach the door and attack Emi. She melees back, the 15 s pack-2 timer stops until the ambushers die, and packs 2/3 arrive late instead of overlapping as upstream does.
- Reachability: Every Grubbis/cave-in event run. Pack-1 ambushers MovePoint to the south cave-in door next to Emi's WP11.
- Refutation attempt: Searched ScriptCtx/CreatureScript for an attack-start veto (reacts_to_sight/move_in_line_of_sight only gate sight scans, not being attacked). Not in BURNDOWN or DIVERGENCE_REGISTER.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit 74bf2d4a: Blastmaster Emi vetoes AttackStart while she is planting a charge (steps 11/13/26/28), so the wave and phase clock keeps running. Test: content gnomeregan Emi refuses-attack test (commit 74bf2d4a).

## F11: [razorfen_downs] Belnistrasz's Brazier (quest 3525 turn-in) is never raised after the ritual; the idol fires are not put out [severity: major]
- Lead id: `razorfen_downs-01`
- Difference: At ritual step 10, upstream respawns GO 152097 'Belnistrasz's Brazier' for an hour within 10 yd and deactivates the idol fires 151951/151952/151973. The brazier is the GO quest-ender for 3525 and has spawntimesecs -100, so it is dormant until a script raises it. Rust ritual_step's final arm does neither. Belnistrasz then reaches his last waypoint (point 25, the same spot as 24) and end_escort_despawn removes him; he respawns after 7200 s. The party is left with no ender for 3525 for two hours.
- C++: razorfen_downs.cpp UpdateEscortAI case 10: RewardPlayerAndGroupAtEventExplored; GetClosestGameObjectWithEntry(GO_BELNISTRASZ_BRAZIER 152097, 10.0f) → if (!IsSpawned()) SetRespawnTime(HOUR) + Refresh(); then SetLootState(GO_JUST_DEACTIVATED) on every GO_IDOL_*_FIRE within 40 yd
- Rust: crates/content/src/kalimdor/razorfen_downs.rs BelnistraszAi::ritual_step `_ =>` arm: complete_quest_event, remove the IDOL_SHUTDOWN aura, cast IDOL_ROOM_SHAKE, unpause. Nothing touches 152097 or the fires (grep 152097/152_097/BRAZIER in crates/ returns nothing). Path end: world.rs tick_escorts → end_escort_despawn.
- Example: Complete the Extinguishing the Idol ritual. C++: the brazier appears beside the idol and the quest is turned in there. Rust: no brazier; Belnistrasz walks to point 25 and despawns; quest 3525 sits complete in the log with no ender until his 2 h respawn.
- Reachability: Every completion of quest 3525. gameobject guid 1290069 (id 152097, map 129, spawntimesecs -100); gameobject_involvedrelation (152097, 3525); creature 8516 spawntimesecs 7200; script_waypoint 8516 has points 1..25, with 24 and 25 at the same coordinates.
- Refutation attempt: Checked every dbscripts_on_* table for a command-9 respawn of guid 1290069 or buddy_entry 152097: none. Checked whether Belnistrasz survives as the alternative ender: tick_escorts despawns at the last point unless the script pauses, and the Rust script resumes. The prior audit's 'phase timings and wave composition match' did not cover this arm. Not in the decision docs or the OPEN rows of BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit 2d03ac7e: ritual step 10 raises Belnistrasz's Brazier (152097) and deactivates the idol fires. The upstream bug (SetRespawnTime with HOUR*IN_MILLISECONDS read as seconds) is documented and fixed here. Test: content razorfen_downs::belnistrasz_tests::sealing_the_idol_raises_the_brazier_for_an_hour_and_puts_out_the_fires.

## F12: [razorfen_downs] Plaguemaw the Rotting is summoned with a 0 ms out-of-combat despawn and vanishes on arrival [severity: major]
- Lead id: `razorfen_downs-02`
- Difference: Upstream summons Plaguemaw (7356) on the final ritual wave with TEMPSPAWN_TIMED_OOC_DESPAWN 60000. Rust uses TempSpawn::timed_ooc(0) with no attack target. The deadline is fixed at summon time (now + 0) and the summon arrives out of combat, so temp_summon_tick returns Despawn on its first beat and he is gone before anyone can engage him.
- C++: razorfen_downs.cpp SpawnerSummon: if (m_uiRitualPhase > 7) pSummoner->SummonCreature(NPC_PLAGUEMAW_THE_ROTTING, ..., TEMPSPAWN_TIMED_OOC_DESPAWN, 60000)
- Rust: crates/content/src/kalimdor/razorfen_downs.rs BelnistraszAi::summon_wave: `ctx.summon_at(NPC_PLAGUEMAW_THE_ROTTING, (x,y,z,0.0), TempSpawn::timed_ooc(0), None, None)`. world/summon_state.rs temp_summon_expiry = now + lifetime (timed_while_alive is true for TimedOocDespawn); temp_summon_tick for TimedOocDespawn with !in_combat → `expire` (Despawn once now >= expires_at). With attack None, nothing starts combat on arrival.
- Example: Ritual phase 8 runs summon_wave with ritual_phase > 7. C++: Plaguemaw lives and fights, despawning only 60 s after combat ends. Rust: he is placed, the next summon beat finds him out of combat and past a zero deadline, and he despawns.
- Reachability: Every Belnistrasz ritual that reaches phase 8, during quest 3525.
- Refutation attempt: Read TempSpawn::timed_ooc, temp_summon_expiry, temp_summon_tick and the world.rs ≈52380 in_combat computation (melee state or UNIT_FLAG_IN_COMBAT; neither is set for an attack=None summon). The Withered adds in the same function correctly use timed_ooc(60_000), which confirms the 0 is a value slip, not a design choice. Not in the decision docs.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit 2d03ac7e: Plaguemaw is summoned TIMED_OOC 60000 instead of 0 ms. Test: content razorfen_downs::belnistrasz_tests::plaguemaw_is_summoned_with_a_one_minute_out_of_combat_despawn.

## F13: [razorfen_downs] Belnistrasz keeps faction 35 (friendly to all) on quest accept, so the ritual waves never attack him; the ready line is also missing [severity: major]
- Lead id: `razorfen_downs-03`
- Difference: On accepting 3525, upstream says SAY_BELNISTRASZ_READY and switches him to FACTION_ESCORT_N_NEUTRAL_ACTIVE until respawn, which makes him a target for the quilboar waves and Plaguemaw (faction 152). Rust on_quest_accept only calls start_escort. start_escort_runtime records but never changes the faction, so he stays on template faction 35. The Withered waves then ignore him, he cannot fail the ritual by dying, and the defense part of the event does not happen.
- C++: razorfen_downs.cpp QuestAccept_npc_belnistrasz: Start(true, pPlayer, pQuest); DoScriptText(SAY_BELNISTRASZ_READY, pCreature, pPlayer); pCreature->SetFactionTemporary(FACTION_ESCORT_N_NEUTRAL_ACTIVE, TEMPFACTION_RESTORE_RESPAWN)
- Rust: crates/content/src/kalimdor/razorfen_downs.rs BelnistraszAi::on_quest_accept → ctx.start_escort(Some(player), quest) only; SAY_BELNISTRASZ_READY (-1129005) is not even declared. world.rs start_escort_runtime (≈49362) stores original_faction but never sets a new one. wailing_caverns.rs and thousand_needles.rs show the ported pattern (ctx.set_creature_faction / set_faction with the escort faction), and this script does not follow it.
- Example: Accept Extinguishing the Idol. C++: Belnistrasz says his ready line, turns escort-active, and the boars, quilguards and geomancers summoned during the ritual attack him. Rust: silent start, faction 35; the summons only fight players.
- Reachability: Every quest 3525 escort. creature_template 8516 faction=35; the wave entries 7329/7333/7335/7356 have faction=152.
- Refutation attempt: Looked for any faction write in the escort runtime: none (only npc_flags is cleared). Checked whether the script sets it elsewhere (reset, waypoint_reached): no. Not in the decision docs.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: Already fixed before batch 5 (by 4b0ad2ba), re-verified at 581504e9 by the batch 5 agent: Already fixed at base by 4b0ad2ba (batch 4). BelnistraszAi::on_quest_accept (razorfen_downs.rs:403) now runs start_escort, SAY_BELNISTRASZ_READY (-1129005) and set_faction_temporary(250, TEMPFACTION_RESTORE_RESPAWN).

## F14: [razorfen_downs] Tuten'kash gong waves spawn 46-82 yd from the gong and never advance on it [severity: major]
- Lead id: `razorfen_downs-04`
- Difference: Upstream summons each gong wave at a 5 yd random point around one of the two corridor ends and sends every summon running (SetWalk false) to the gong's contact point. Rust queues MapEffect::SummonCreatureAt with no destination, so the Tomb Fiends, Tomb Reavers and Tuten'kash stand idle at the corridor ends, 82 yd (right) and 46 yd (left) from the gong. The module doc excuses this with 'no instance movement verb', but MapEffect::SummonCreatureScatter (spawn + destination MovePoint) exists and is already used for exactly this in blackfathom_deeps.rs spawn_wave.
- C++: instance_razorfen_downs.cpp DoSpawnWaveIfCan: pGo->GetRandomPoint(aSpawnLocations[i%2], 5.0f) → SummonCreature(..., TEMPSPAWN_DEAD_DESPAWN) → SetWalk(false); pGo->GetContactPoint(pSummoned, ...); MovePoint(0, target)
- Rust: crates/content/src/kalimdor/razorfen_downs.rs InstanceRazorfenDowns::set_data(ENCOUNTER_IN_PROGRESS): pushes MapEffect::SummonCreatureAt { entry, position: SPAWN_RIGHT|SPAWN_LEFT, despawn_ms: 0 }; no movement. scripts.rs MapEffect::SummonCreatureScatter carries spawn/destination/move_radius.
- Example: Ring the gong. C++: 8 Tomb Fiends charge the party standing at the gong. Rust: they appear at (2484.8, 811.1) and (2546.0, 902.8) and wait there; the gong at (2552.4, 857.0) is 82 / 46 yd away, out of their aggro range.
- Reachability: Every Tuten'kash gong ring (GO 148917, guid 1290064, map 129).
- Refutation attempt: Measured the distances from the DB gong position against aSpawnLocations. Confirmed the wave counter, the ring-while-alive guard and the non-consumable gong (data5 = 0) are fine. The prior DUNGEON_AUDIT_mid called the missing MovePoint 'behavior-neutral'; it is not, since the mobs never reach the party, and the claimed missing verb exists. Not in DIVERGENCE_REGISTER or M4I_AUDIT.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit 2d03ac7e: each gong wave mob is dropped within 5 yd of its corridor end and runs to the gong's contact point. Test: content razorfen_downs::belnistrasz_tests::a_gong_wave_spawns_around_the_corridor_ends_and_runs_to_the_gong; razorfen_downs::tests::ringing_the_gong_summons_waves_in_order_and_blocks_while_a_wave_lives (updated).

## F15: [razorfen_kraul] Willix the Importer does not stop and re-flag as questgiver at waypoint 46; he walks to 47 and despawns, so quest 1144 cannot be turned in [severity: major]
- Lead id: `razorfen_kraul-01`
- Difference: At waypoint 46, upstream says SAY_WILLIX_END, restores UNIT_NPC_FLAG_QUESTGIVER, credits the group and pauses the escort, so he stays at the exit as the turn-in NPC. Rust says the line and credits the quest but neither restores the npc flags (zeroed by start_escort_runtime) nor pauses. He waits out point 46's 30 s with no questgiver flag, then reaches the last point (47) and end_escort_despawn removes him; respawn is 7200 s. Quest 1144's only ender is Willix (4508). Also missing: SAY_WILLIX_READY and FACTION_ESCORT_N_NEUTRAL_PASSIVE on accept, and Aggro yells every time instead of the 4-in-7 roll.
- C++: razorfen_kraul.cpp WaypointReached case 46: DoScriptText(SAY_WILLIX_END); m_creature->SetFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_QUESTGIVER); RewardPlayerAndGroupAtEventExplored; SetEscortPaused(true). QuestAccept: Start(false,...); DoScriptText(SAY_WILLIX_READY); SetFactionTemporary(FACTION_ESCORT_N_NEUTRAL_PASSIVE, TEMPFACTION_RESTORE_RESPAWN). Aggro: switch (urand(0, 6)) with only cases 0-3 speaking
- Rust: crates/content/src/kalimdor/razorfen_kraul.rs WillixAi::waypoint_reached 46 → script_text + complete_quest_event only. on_quest_accept → start_escort only. aggro → urand(0, 3), always a line. world.rs start_escort_runtime sets npc_flags = 0. tick_escorts: `if is_last && !paused { end_escort_despawn }`.
- Example: Escort Willix out of RFK. C++: he stops at point 46 with the quest-complete marker and the party turns in 1144 to him. Rust: no marker at 46 (npc_flags 0); 30 s later he moves to 47 and despawns; the party cannot turn in until he respawns 2 h later inside the instance.
- Reachability: Every quest 1144 escort. script_waypoint 4508 has points 1..47 (46 waittime 30000, 47 the last); creature_involvedrelation (4508, 1144) is the only ender; creature 4508 spawntimesecs 7200.
- Refutation attempt: Read the engine escort runtime for any npc-flag restore at path end: none, only a faction restore inside the despawn. DUNGEON_AUDIT_low_kalimdor listed this under 'Flagged (needs judgment)' but it never became a BURNDOWN row (grep willix/1144 finds no OPEN row) and has no decision entry.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit 6d9732d0: at waypoint 46 Willix gets the QUESTGIVER flag back and pauses the escort, so quest 1144 can be turned in. Test: content razorfen_kraul::willix_tests::at_the_exit_willix_stops_and_offers_the_turn_in.

## F16: [scarlet_monastery] Whitemane's 50% Deep Sleep is skipped when she is mid-cast; she still runs to resurrect Mograine with the raid awake [severity: major]
- Lead id: `scarlet_monastery-01`
- Difference: Upstream casts Deep Sleep with CAST_INTERRUPT_PREVIOUS, so it lands even when Whitemane is casting. Rust uses ctx.cast, which refuses while any cast is in flight. The result is ignored, and deep_sleep_used is set and the run to Mograine starts anyway. Whitemane chain-casts Holy Smite (2.5 s cast, 2-3 s recast at range) and Heal (3 s), so she is often mid-cast at 50%. In those pulls she never sleeps the room before the resurrection.
- C++: boss_mograine_and_whitemane.cpp WHITEMANE_ACTION_DEEP_SLEEP: `DoCastSpellIfCan(nullptr, SPELL_DEEPSLEEP, CAST_INTERRUPT_PREVIOUS);` then the movement and combat-script changes.
- Rust: scarlet_monastery.rs WhitemaneAi::update: `if !self.deep_sleep_used && ctx.health_pct() <= SM_HALF_HEALTH { ctx.cast(me, SPELL_DEEP_SLEEP); ... self.deep_sleep_used = true; ... move_to_point(..., 2) }`. world.rs:4232 ScriptCtx::cast returns false when `cast.pending` contains the caster. ScriptCtx has no interrupt-previous verb.
- Example: Whitemane is 1.2 s into a 2.5 s Holy Smite when she drops to 49%. cast(9256) returns false, Deep Sleep never goes out, and she walks to Mograine and resurrects him while the party keeps attacking.
- Reachability: Every Whitemane phase. Cast times are from data/dbc/SpellCastTimes.dbc: Holy Smite 9481 index 19 = 2500 ms, Heal 12039 index 14 = 3000 ms.
- Refutation attempt: Checked ScriptCtx for an interrupt or cast-interrupt-previous verb (grep 'interrupt' in world.rs pub fns): none. Checked the triggered alternative cast_triggered: unused here. Not in DIVERGENCE_REGISTER, UPSTREAM_BUGS or BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit c6ca9773: Deep Sleep is cast with CAST_INTERRUPT_PREVIOUS, so it cuts her Smite or Heal instead of being refused. Test: content scarlet_monastery::cathedral_tests::whitemanes_deep_sleep_interrupts_her_smite.

## F17: [scarlet_monastery] Whitemane's Dominate Mind almost never fires (timer is reset after a failed 1/51 roll) and is armed before the resurrection [severity: major]
- Lead id: `scarlet_monastery-02`
- Difference: Upstream re-rolls `!urand(0,50)` on every AI tick until it succeeds, because a CombatAI action stays ready until ResetCombatAction. Rust resets dominate_ms to 20-30 s whether or not the roll passed. That gives one 1/51 chance per 20-30 s, so Dominate Mind is effectively absent. Upstream also enables the action only in HandleResurrectionCombat (post-resurrection). Rust arms it at point 1, which is before the resurrection.
- C++: WHITEMANE_ACTION_DOMINATE_MIND is added disabled (`AddCombatAction(..., true)`) and armed only in HandleResurrectionCombat. ExecuteAction: `if (!urand(0, 50)) if (target...) if (DoCastSpellIfCan(target, SPELL_DOMINATEMIND)) ResetCombatAction(action, urand(20000, 30000));`. UnitAI::ExecuteActions (UnitAI.cpp:934) calls ExecuteAction every tick while the action is ready. Upstream bug: the reset condition is inverted (CAST_OK == 0), so a success never resets. Fixing it means resetting only on success.
- Rust: scarlet_monastery.rs WhitemaneAi::update: `if self.dominate_ms <= diff { if urand(0, 50) == 0 && let Some(target) = ctx.random_player_attacker() { ctx.cast(target, SPELL_DOMINATE_MIND); } self.dominate_ms = urand(20_000, 30_000); }`. on_movement_inform point 1 sets `self.dominate_ms = urand(5_000, 10_000)`.
- Example: In a 90 s Whitemane fight Rust makes about 3-4 rolls at 1/51 each, a ~7% chance of a single Dominate. Upstream's per-tick roll lands a Dominate within a few seconds of the action becoming ready.
- Reachability: Every Cathedral pull. Spell 14515 is valid (effect 6, target 6).
- Refutation attempt: Confirmed the CombatAI semantics in TimerAI.cpp:171-180 (UpdateTimers sets ready) and UnitAI.cpp:934-947 (ExecuteActions runs ready actions every tick). Checked UPSTREAM_BUGS.md for a Whitemane/Dominate entry: none. DUNGEON_AUDIT_mid.md:292 said '1/50 Dominate roll' matches; it did not account for the action-ready re-roll. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit c6ca9773: Dominate Mind re-rolls 1/51 every tick once ready and is armed only after the resurrection. The upstream re-arm-on-fail bug is documented in UPSTREAM_BUGS.md and fixed here. Test: content scarlet_monastery::cathedral_tests::reaching_mograine_does_not_arm_dominate_mind (and the dominate re-roll test).

## F18: [scarlet_monastery] Mograine's aggro call-for-help rallies every faction-67 creature within 80 yd, including Whitemane and Fairbanks, instead of the six listed Cathedral entries [severity: major]
- Lead id: `scarlet_monastery-03`
- Difference: Upstream MograineCallForHelp pulls only Scarlet Abbot, Centurion, Champion, Chaplain, Monk and Wizard within 80 yd (SetInCombatWithZone + AttackClosestEnemy). Rust calls the generic ctx.call_for_help(80.0), which runs begin_attack on every living same-faction creature within 80 yd. Whitemane (faction 67, 48 yd away, not immune) is therefore put into combat on the pull, long before Mograine's fake death. High Inquisitor Fairbanks (4542) is pulled too.
- C++: boss_mograine_and_whitemane.cpp MograineCallForHelp: entries {4303, 4301, 4302, 4299, 4540, 4300}, GetCreatureListWithEntryInGrid 80 yd -> SetInCombatWithZone + AttackClosestEnemy.
- Rust: scarlet_monastery.rs MograineAi::aggro -> ctx.call_for_help(80.0). world.rs:62706 call_for_help filters `friend.faction == faction && health > 0 && distance <= radius` -> assistance_state.rs:498 on_call_for_help -> begin_attack(receiver, enemy). There is no entry filter and no react-state gate.
- Example: The party pulls Mograine. Whitemane (spawn 1202.1,1399.1 vs Mograine 1153.9,1398.4) enters combat against his target while still REACT_PASSIVE with her rotation off. She is attackable early (unitflags 32832 has no immune bit) and her combat state no longer matches upstream, where she stays idle until the fake-death notify. Fairbanks also joins.
- Reachability: Every Mograine pull. Measured: both bosses faction 67, 48 yd apart. Within 80 yd of Mograine: 4542 x1 plus the six listed entries (4299 x5, 4300 x6, 4301 x8, 4302 x9, 4303 x5, 4540 x9).
- Refutation attempt: Checked call_for_help for an entry or react-passive filter: none. Checked on_call_for_help: the response comes from faction-template flags only. Not tested whether pathing lets her cross the closed Whitemane door; the combat-state divergence holds either way. Not in DIVERGENCE_REGISTER or BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit c6ca9773: Mograine's aggro now rallies only the six listed Cathedral entries within 80 yd. Test: content scarlet_monastery::cathedral_tests::mograines_call_for_help_rallies_only_the_listed_scarlets.

## F19: [shadowfang_keep] Killing Nandos's last ledge worg mid-fight sends an in-combat Wolf Master Nandos walking 50 yd away with the 'pack dead' yell [severity: major]
- Lead id: `shadowfang_keep-01`
- Difference: Upstream returns early when Nandos is already in combat before yelling and moving him. Rust has no such gate. It pushes YELL_PACK_DEAD and a CreatureMoveToPoint, which stacks a Point generator over his chase. The instance already knows his combat state: his EventAI sets TYPE_NANDOS=IN_PROGRESS on aggro, and on_creature_enter_combat exists.
- C++: instance_shadowfang_keep.cpp OnCreatureDeath: `if (nandos->IsInCombat()) return;` before DoScriptText(YELL_PACK_DEAD) + MovePoint(nandosMovement).
- Rust: shadowfang_keep.rs InstanceShadowfangKeep::on_creature_death: when nandos_wolves empties it pushes MonsterScriptTextGuid + CreatureMoveToPoint unconditionally (the comment admits it 'cannot read his combat state'). world.rs:50873 move_to_point_inform -> creature_move_point (world.rs:50658) pushes a PointGenerator over the current generator.
- Example: The party pulls the ledge pack; Nandos (EventAI, 7-12 yd from his worgs) joins. They kill the worgs first. On the last worg's death Nandos yells and walks from (-120.7,2162.0) toward (-170.6,2182.45), leaving the tank mid-fight.
- Reachability: Common pull. Measured: exactly 4 static worgs above z 151.91 (3861, 3862, 3863, 5058), all linked to 3300074 and within ~30 yd of Nandos (guid 3300137). EventAI 392701 sets inst data 4=1 on aggro.
- Refutation attempt: Verified CreatureMoveToPoint has no in-combat guard (world.rs:77010 -> move_to_point_inform). Confirmed the instance can gate on slot TYPE_NANDOS == IN_PROGRESS (creature_ai_scripts 392701) or on on_creature_enter_combat (used by scarlet_monastery.rs). Not in BURNDOWN or DIVERGENCE_REGISTER.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit ecb406fe: OnCreatureDeath returns before the yell and the MovePoint when Nandos is in combat (TYPE_NANDOS is IN_PROGRESS). Test: content shadowfang_keep::tests::an_engaged_nandos_is_not_sent_off_when_his_pack_dies.

## F20: [stratholme] Balnazzar's death reports Dathrohan's entry, so the Crimson Throne Scourge wave never spawns [severity: major]
- Lead id: `stratholme-02`
- Difference: Dathrohan (10812) transforms with ctx.morph(NPC_BALNAZZAR), and morph keeps the original guid. The engine's kill path passes `creature.entry()` read from the GUID to MapScript::on_creature_death, which is still 10812. InstanceStratholme only reacts to NPC_BALNAZZAR (10813), so DoScarletBastionDefense(CRIMSON_THRONE) never fires. Upstream reads the live GetEntry(), which is 10813 after UpdateEntry. This is an engine-level root cause that breaks this dungeon's event.
- C++: stratholme.cpp:725-727 OnCreatureDeath `case NPC_BALNAZZAR: DoScarletBastionDefense(CRIMSON_THRONE, creature)`. boss_dathrohan_balnazzar.cpp:142 `m_creature->UpdateEntry(NPC_BALNAZZAR)`, so GetEntry() returns 10813 at death.
- Rust: stratholme.rs:375-378 `ctx.morph(NPC_BALNAZZAR)`. world.rs:49993-50020 finish_morph: `fields.guid = original`, so the guid keeps entry 10812. world.rs:58595 kill_creature_inner: `self.map_script_on_creature_death(creature.entry(), creature, killer)`, where creature is an ObjectGuid and guid.rs:206 entry() decodes the GUID bits. stratholme.rs:1888 matches only `NPC_BALNAZZAR => self.scarlet_bastion_defense(CRIMSON_THRONE, guid)`.
- Example: A party drops Grand Crusader Dathrohan below 40%. He casts 17288, morphs to Balnazzar and is killed. on_creature_death(10812, ..) matches no arm, so the five Skeletal Guardians and Berserkers never rush the Crimson Throne (SCOURGE_INVADERS[5] to [6]).
- Reachability: Every live Scarlet-side run: Dathrohan is a DB spawn (creature guid 3290459, map 329), and the transform below 40% happens in every kill.
- Refutation attempt: I followed ScriptCtx::morph (world.rs:5013) through morph_creature_reporting and finish_morph, which explicitly preserves the guid. I followed the death hook from map_script_on_creature_death back to its only caller, world.rs:58595, which uses guid.entry(), and checked that ObjectGuid::entry decodes the GUID bits. The Rust unit test feeds 10813 directly, so it is green while the live path is broken. No DB death script for 10812 or 10813 compensates. No quest uses kill credit for either entry, so the visible damage is the missed wave. No ADR or register entry. BURNDOWN has no row about a morphed creature's entry at death.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: Already fixed before batch 5 (by bdc495bf), re-verified at 581504e9 by the batch 5 agent: Already fixed at base by bdc495bf. kill_creature_inner uses MapState::live_creature_entry (world.rs:64659) for map_script_on_creature_death, so a morphed Balnazzar reports 10813. Pinned by world::tests::a_morphed_creature_reports_its_current_entry_to_the_instance_hooks.

## F21: [stratholme] Gauntlet port is not re-sealed when Ramstein or the Black Guards are re-pulled after a wipe, so a later wipe closes it instead of opening it [severity: major]
- Lead id: `stratholme-03`
- Difference: Upstream toggles GO_PORT_GAUNTLET (175374) on every state edge: closed on SPECIAL, opened on FAIL, closed again on IN_PROGRESS after FAIL, for both TYPE_RAMSTEIN and TYPE_BLACK_GUARDS. TYPE_BARON IN_PROGRESS after FAIL also closes it. Rust ports the FAIL toggles but drops all three re-close arms. The toggle parity of 175374 flips, so after one re-pull the next wipe's toggle closes the port.
- C++: stratholme.cpp:378-379 `if (data == IN_PROGRESS && m_auiEncounter[type] == FAIL) DoUseDoorOrButton(GO_PORT_GAUNTLET);` (Ramstein). :504-506 the same for TYPE_BLACK_GUARDS. :507-509 `if (data == FAIL) DoUseDoorOrButton(GO_PORT_GAUNTLET)`. :439-441 TYPE_BARON IN_PROGRESS `if (m_auiEncounter[type] == FAIL) DoUseOpenableObject(GO_PORT_GAUNTLET, false)`.
- Rust: stratholme.rs TYPE_RAMSTEIN arm (:1999-2085) handles SPECIAL, FAIL (toggle) and DONE, with nothing for IN_PROGRESS. The TYPE_BLACK_GUARDS arm (:2172-2195) matches only FAIL (UseDoorOrButton) and DONE. TYPE_BARON (:2087-2103) closes only the Baron door on IN_PROGRESS.
- Example: Ramstein dies, then the raid wipes on the Mindless Undead and Black Guards: FAIL toggles the port open (correct). The raid comes back and re-engages: IN_PROGRESS, and Rust leaves the port open where upstream closes it. A second wipe: FAIL toggles again and Rust CLOSES the port. Players running back from the graveyard are sealed out of Slaughter Square. The only Rust path that reopens 175374 is TYPE_BARON going to a non-IN_PROGRESS state, which needs the Baron, who stands behind the still-closed Baron door. A Ramstein wipe followed by one Black Guard wipe gives the same inversion.
- Reachability: Any Stratholme undead run with two wipes on the post-Ramstein waves, or one Ramstein wipe plus one wave wipe. on_creature_evade for 11030, 10394 and 10439 is wired (stratholme.rs:1961-1979), so the FAIL toggles do fire live.
- Refutation attempt: I traced each value through the Rust set_data arms. No IN_PROGRESS branch touches GO_PORT_GAUNTLET anywhere in stratholme.rs (grepped all GO_PORT_GAUNTLET uses: :1328, :2003, :2052, :2097, :2178). I checked that UseDoorOrButton is a toggle (world.rs:76737 calls script_use_door_or_button). Prior audit SS-4 marked the enter-combat and evade hooks FIXED but did not check the re-seal arms. Not in BURNDOWN. No decision entry. I did not confirm whether the 175358 side gate gives graveyard runners another way into the square, so I graded this major rather than critical.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit 709eeec9: the three missing re-seal arms are ported (IN_PROGRESS from FAIL), so the gauntlet port toggles correctly again. Test: content stratholme::gauntlet_port_tests::{re_pulling_ramstein_after_a_wipe_reseals_the_port, re_engaging_the_black_guards_after_a_wipe_reseals_the_port, re_pulling_the_baron_after_a_wipe_closes_the_port, a_first_baron_pull_leaves_the_port_alone}.

## F22: [stratholme] Postmaster Malown and the Undead Postmen are summoned with a 0 ms out-of-combat despawn and vanish on the next summon tick [severity: major]
- Lead id: `stratholme-04`
- Difference: Upstream summons the postmen as TEMPSPAWN_DEAD_DESPAWN and Malown through spell 24627. Rust summons both with TempSpawn::timed_ooc_or_dead(0). That arms expires_at = now + 0, and the first tick_temp_summons after arrival despawns any summon that is alive and not yet in combat.
- C++: stratholmeScripts.cpp:97-125 GOUse_go_stratholme_postbox: `pPlayer->CastSpell(pPlayer, SPELL_SUMMON_POSTMASTER, ...)` and `pPlayer->SummonCreature(NPC_UNDEAD_POSTMAN, ..., TEMPSPAWN_DEAD_DESPAWN, 0)`.
- Rust: stratholme.rs:2578 `const POSTMASTER_DESPAWN_MS: u32 = 0;`. :2674-2691 summon_near_source(NPC_POSTMASTER / NPC_UNDEAD_POSTMAN, 3.0, TempSpawn::timed_ooc_or_dead(POSTMASTER_DESPAWN_MS)). summon_state.rs:252 timed_while_alive() is true for TimedOocOrDeadDespawn, so temp_summon_expiry = now + 0. summon_state.rs:497-503 returns Despawn when alive && !in_combat && due. world.rs:29326 tick_temp_summons runs every 500 ms tick.
- Example: A player opens the third postbox. Malown and three postmen arrive next to them. The aggro scan (acquire_targets) runs per player only every ai_relocation_notify_delay (about 1 s, world.rs:31863-31884). On any tick where that player's scan is not due, the summons are not yet in combat when tick_temp_summons runs, so they are unsummoned before they can engage. Malown and his loot never reach the party.
- Reachability: Every Stratholme run that opens the postboxes: 6 DB postboxes 176346-176353 are bound to StratholmePostbox (lib.rs:1523-1526). This hits every postman summon and the Malown summon, with roughly half the summons lost to the scan-cadence race.
- Refutation attempt: I read TempSpawn::timed_ooc_or_dead, temp_summon_expiry, temp_summon_tick and tick_temp_summons. Nothing special-cases lifetime 0. acquire_targets runs before tick_temp_summons in the tick (world.rs:29294 vs :29326), but it is gated per player by the relocation-notify cadence, so a summon is often not engaged on its first tick. The intent was clearly DEAD_DESPAWN: the constant comment says 'TEMPSPAWN_DEAD_DESPAWN'. Prior audit DUNGEON_AUDIT_scholo_strat.md:433 checked only the count logic. Not in BURNDOWN. No decision entry.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit e0a4ae1b: the postmen are dead-despawn summons, and the third opener casts 24627 to summon Malown. Test: content stratholme::postbox_tests::{the_undead_postmen_stand_until_killed, the_third_postbox_casts_the_postmaster_summon}.

## F23: [uldaman] Annora (Master Enchanter) never spawns: the Cleft Scorpid group-despawn hook that sets her worldstate is unported [severity: major]
- Lead id: `uldaman-01`
- Difference: Upstream raises worldstate variable 700001 (WORLD_STATE_CUSTOM_SPAWN_ANNORA) to 1 when spawn group 700000 (the 10 Cleft Scorpids) is wiped out. That releases spawn group 700001 (Annora, entry 11073, guid 700324), which is gated on condition 700001 (type 42, var 700001 == 1). InstanceUldaman has no on_creature_group_despawn and nothing in crates/ ever writes 700001, so Annora's gate never holds and she never spawns.
- C++: instance_uldaman.cpp Initialize: SetVariable(WORLD_STATE_CUSTOM_SPAWN_ANNORA, 0); OnCreatureGroupDespawn: if (pGroup->GetGroupId() == 700000) SetVariable(WORLD_STATE_CUSTOM_SPAWN_ANNORA, 1); WorldStateDefines.h WORLD_STATE_CUSTOM_SPAWN_ANNORA = 700001
- Rust: crates/content/src/eastern_kingdoms/uldaman.rs InstanceUldaman implements no on_creature_group_despawn. `grep -rn '700001\|700_001\|annora' crates/` finds nothing. The engine gates group 700001 through world.rs spawn_group_worldstate_ok (≈28083) → condition_store.satisfied_without_player(700001) against sim.variables, which stay at 0.
- Example: Kill all 10 Cleft Scorpids in Uldaman. C++: variable 700001 becomes 1 and Annora (Master Enchanter, the Artisan Enchanting trainer) appears. Rust: the variable stays 0, group 700001 fails its worldstate gate on every pass, and she never appears.
- Reachability: Every Uldaman run. DB: spawn_group 700000 'Uldaman - Cleft Scorpid (10) - Annora' has 10 members (700200-700209). spawn_group 700001 has worldstate=700001 and one member, guid 700324 = creature 11073 on map 70. conditions 700001 = type 42 (700001, 1, 1).
- Refutation attempt: Looked for another route that writes the variable: grep over crates/ for 700001/700_001/annora returned nothing; only world_eastern_kingdoms.rs and ruins_of_ahnqiraj.rs implement on_creature_group_despawn; MapEffect::SetWorldStateVariable (world.rs ≈77130) is the only writer and nothing in Uldaman queues it. Read the engine gate (world.rs 27908 initial pass, 28039 cycle) and confirmed a failing gate keeps every member down. Not in DIVERGENCE_REGISTER, M4I_AUDIT, UPSTREAM_BUGS or the OPEN rows of BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit cf4718b0: the OnCreatureGroupDespawn hook for spawn group 700000 sets worldstate 700001, which spawns Annora. Test: content uldaman::annora_tests::wiping_the_cleft_scorpids_releases_annora, another_group_despawning_leaves_annora_gated.

## F24: [wailing_caverns] Disciple's wave summons use a 0 ms out-of-combat despawn instead of dead-despawn; a summon that leaves combat vanishes uncounted and stalls the escort [severity: major]
- Lead id: `wailing_caverns-01`
- Difference: Upstream summons the raptors, moccasins, ectoplasms and Mutanus with TEMPSPAWN_DEAD_DESPAWN, so they never despawn while alive. Rust summons them with TempSpawn::timed_ooc_or_dead(0): the moment any of them is out of combat while alive (evade or leash), temp_summon_tick despawns it. DiscipleOfNaralexAi implements on_summon_died but not on_summon_despawn, so summoned_alive is never decremented for that summon. The stalled steps (point 12 phase 1, point 70 phases 3, 5 and 6, all waiting with event_timer_ms == 0) never resume: the escort sits paused and Naralex is never awakened.
- C++: wailing_cavernsScripts.cpp UpdateEscortAI: raptorLocations / moccasinLocations / ectoplasmLocations / Mutanus summons all TEMPSPAWN_DEAD_DESPAWN; SummonedCreatureJustDied decrements m_uiSummonedAlive and re-arms m_uiEventTimer = 2000 at 0
- Rust: crates/content/src/kalimdor/wailing_caverns.rs DiscipleOfNaralexAi::summon → ctx.summon_at(entry, point, TempSpawn::timed_ooc_or_dead(despawn_ms), Some(me), None), called with despawn_ms 0 for raptors, moccasins, ectoplasms and Mutanus. Only on_summon_died is implemented (scripts.rs:427 on_summon_despawn defaults to a no-op). summon_state.rs temp_summon_tick: TimedOocOrDeadDespawn and !in_combat → Despawn once now >= expires_at (= summon time + 0).
- Example: At the first corner two Deviate Raptors are summoned to attack the Disciple. If one evades (leash or lost target) before dying, C++ walks it home alive and the party can still kill it to continue. Rust despawns it on the next beat; summoned_alive stays at 1 and the escort never resumes.
- Reachability: Rare: a live wave summon has to leave combat. All summons are attack-on-arrival, so the normal kill path is unaffected. Leash-induced evades inside dungeons are a known live behaviour (BURNDOWN F125 OPEN). Not measured live.
- Refutation attempt: Checked whether attack-on-arrival keeps them safe: it does while they fight (RestartLifetime), but not after an evade. Checked for any on_summon_despawn or periodic recount in the Disciple script: none. Checked the decision docs: no entry for the despawn type. The vipers' TIMED_OOC 20000 is faithful and their step does not wait on kills.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-dungeons @23415fc2, merged to main): Commit eb496635: the wave summons use TEMPSPAWN_DEAD_DESPAWN and the circle vipers TIMED_OOC 20000. Test: content wailing_caverns::disciple_summon_tests::{the_first_corner_raptors_stand_until_killed, mutanus_stands_until_killed, the_circle_vipers_despawn_twenty_seconds_out_of_combat}.

## F25: [blackrock_depths] Plugger's death does not despawn Private Rocknot and Mistress Nagmara [severity: minor]
- Lead id: `blackrock_depths-04`
- Difference: When the bar turns hostile, upstream's HandleBarPatrons(PATRON_HOSTILE) has Rocknot yell 'I'm out of here!' and despawn, and has Nagmara cast Vanish (15341) and despawn. The port's riot handler only flips the patrons' faction and starts Phalanx, so both quest-givers stay. The ale quest 4295 and the Love Potion 4201 hand-in remain available after the riot.
- C++: instance_blackrock_depths.cpp HandleBarPatrons case PATRON_HOSTILE (reached from boss_plugger_spazzringAI::JustDied): DoScriptText(SAY_ROCKNOT_DESPAWN=-1230047, pRocknot); pRocknot->ForcedDespawn(); pNagmara->CastSpell(pNagmara, SPELL_NAGMARA_VANISH=15341); pNagmara->ForcedDespawn().
- Rust: blackrock_depths.rs:2699-2720 on_creature_death(NPC_PLUGGER_SPAZZRING): store_slot IN_PROGRESS, SetCreatureFaction(54) for the patrons, StartEscort(phalanx), and nothing else. rg 'ROCKNOT_DESPAWN|15_341|1_230_047' finds nothing.
- Example: Steal three ales and kill Plugger. The bar riots, but Rocknot and Nagmara keep standing there, offer their quests and can run the keg or Love Potion events in the middle of a hostile bar.
- Reachability: Map 230: Rocknot 9503 and Nagmara 9500 are each spawned once with ScriptNames bound. Plugger 9499 is spawned. Every Plugger kill reaches this.
- Refutation attempt: Checked PluggerAi (no just_died), RocknotAi and NagmaraAi (no reaction to TYPE_PLUGGER), and DB for 9499: AIName is empty, so no EventAI on death. No BURNDOWN row. The module comment lists only the patrons' stand/wander as omitted, so this was not a recorded decision.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21: already fixed before minors batch 3 by 41755d14 (Grim Guzzler patrons: Rocknot and Nagmara despawn); verified by the batch agent and (for commits) git merge-base against 226bb24c.

## F26: [blackrock_depths] Jail Break: Windsor is not given the escort faction (231) when the quest is accepted [severity: minor]
- Lead id: `blackrock_depths-05`
- Difference: Upstream switches Marshal Windsor to FACTION_ESCORT_A_NEUTRAL_ACTIVE (231) on QuestAccept. The port starts the escort but keeps his template faction 534. FactionTemplate 534 has ourMask=2 and hostileMask=0, so Dark Iron mobs ignore him and he never aggroes. Until the WP21 UpdateEntry to 9682 (template faction 231), he does not take part in fights the way the escort expects.
- C++: blackrock_depths.cpp QuestAccept_npc_marshal_windsor: pCreature->SetFactionTemporary(FACTION_ESCORT_A_NEUTRAL_ACTIVE, TEMPFACTION_RESTORE_RESPAWN); then Start(false, pPlayer, pQuest).
- Rust: blackrock_depths.rs:1170 WindsorAi::on_quest_accept calls only ctx.start_escort(Some(player), QUEST_JAIL_BREAK). start_escort_runtime (world.rs:49378) records the original faction but sets none. Other escorts (darkshore.rs:432) call ctx.set_faction(231) explicitly.
- Example: Accept 4322: on the walk from WP1 to WP21 (Dughal's cell, supply room), Anvilrage guards who engage the party ignore Windsor, and his aggro yells never fire.
- Reachability: Map 230: Windsor 9023 is spawned once, ScriptName npc_marshal_windsor bound at lib.rs:373. Alliance quest 4322. quest_template startscript=0 and no dbscripts_on_quest_start row sets the faction.
- Refutation attempt: Checked whether the escort runtime or the quest start sets a faction: neither does. DBC check: 534 (189, ourMask 2, friend 2, hostile 0) against 231 (ourMask 3, hostile 8). The impact ends at WP21, where morph to 9682 brings template faction 231, so the effect is limited to the first leg.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21: already fixed before minors batch 3 by 4b0ad2ba (Windsor gets the escort faction on quest accept); verified by the batch agent and (for commits) git merge-base against 226bb24c.

## F27: [blackrock_depths] Five Fat Finger Exploding Heart mirrors upstream's squared-distance comparison (~2.24 yd leash instead of the intended 5 yd) [severity: minor]
- Lead id: `blackrock_depths-06`
- Difference: Upstream compares Position::GetDistance, which by its own header warning returns a SQUARED distance, against 5.f. The script comment ('5 steps 5 yards?') shows a 5 yd leash was intended. The port copies the squared compare deliberately ('Replicated as written'), so the heart detonates once the victim moves about 2.24 yd. Project policy is to fix upstream bugs here, never mirror them, and this one is not documented in UPSTREAM_BUGS.md.
- C++: blackrock_depths.cpp FiveFatFingerExplodingHeartTechnique OnPeriodicTrigger/OnPeriodicTickEnd: pos.GetDistance(target->GetPosition()) >= 5.f. Object.h:298: 'float GetDistance(Position const& other) const; // WARNING: Returns squared distance'.
- Rust: blackrock_depths.rs:1049 const EXPLODING_HEART_DIST_SQ: f32 = 5.0, with doc 'the real leash is sqrt(5) ≈ 2.24 yd ... Replicated as written'. exploding_heart_bursts compares distance_sq >= 5.0.
- Example: Lefty (16049) stacks 27673 to 5 on a player. A 3 yd sidestep detonates 27676 (6650 damage); with the intended 5 yd leash it would not.
- Reachability: Theldren's gladiator variant of the Ring of Law (Banner of Provocation, quest 9015). Lefty is one of the 8 possible gladiators (4 rolled). His creature_spell_list 1604901 carries 27672.
- Refutation attempt: Checked UPSTREAM_BUGS.md, DIVERGENCE_REGISTER.md and M4I_AUDIT: no entry for 27673. DUNGEON_AUDIT_brd.md BRD-11 only calls it a 'suspected upstream bug'. The fix choice (5 vs 25 squared) needs a decision, but mirroring an undocumented upstream bug breaks policy. Severity is minor because it only affects the optional gladiator variant.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-dungeons @852974b0b, merged to main): fa0f9cf1: leash is a true 5 yd (compare against 5*5); upstream squared-distance bug documented as U?? (The Exploding Heart leash is √5 yards, not 5). Old test that pinned the √5 leash updated. Test: blackrock_depths::tests::the_exploding_heart_bursts_at_five_stacks_and_a_five_yard_leash.

## F28: [blackrock_spire] An incarcerator wipe does not reset Emberseer, so his growth stacks carry over into the next attempt [severity: minor]
- Lead id: `blackrock_spire-02`
- Difference: Upstream calls EnterEvadeMode on Emberseer when an incarcerator evades. That runs Reset (m_uiGrowingStacks=0), removes the growing aura, and fires JustReachedHome → FAIL. The port only sets FAIL. Emberseer's EmberseerAi.growing_stacks is never cleared, because he is not in combat before the transform and never evades. The next altar use therefore transforms him early: after (20 − carried stacks) pulses.
- C++: instance_blackrock_spire.cpp OnCreatureEvade(NPC_BLACKHAND_INCARCERATOR): pEmberseer->AI()->EnterEvadeMode(). boss_pyroguard_emberseer.cpp Reset(): m_uiGrowingStacks = 0; JustReachedHome → SetData(TYPE_EMBERSEER, FAIL).
- Rust: blackrock_spire.rs on_creature_evade (~1940): an incarcerator evading → set_data(TYPE_EMBERSEER, FAIL). The FAIL arm (~1487) respawns the incarcerators, resets the runes and zeroes the instance pulse counter, but pushes no MapEffect::EvadeCreature for Emberseer. EmberseerAi.growing_stacks (blackrock_spire.rs:320-350) is reset only in reset().
- Example: Use the altar and wipe to the incarcerators after 14 pulses: FAIL. Use the altar again: Emberseer transforms after 6 pulses (about 9 s) instead of a fresh 20.
- Reachability: Map 229 UBRS: any wipe on the Blackhand Incarcerators during the growth phase.
- Refutation attempt: Checked whether the FAIL path or a respawn resets Emberseer: it does not (he is alive and not in combat). MapEffect::EvadeCreature exists (world.rs:76763) but is not used here. No BURNDOWN row.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-dungeons @852974b0b, merged to main): 5fe6e11d: incarcerator evade pushes MapEffect::EvadeCreature(emberseer) so his Reset clears growth stacks and the evade strips the growing aura. Test: blackrock_spire::tests::an_incarcerator_wipe_fails_the_emberseer_event_and_respawns_the_captors (extended).

## F29: [blackrock_spire] BRS script texts dropped: Emberseer near/full/free, Gyth buff and knocked-off emotes, Rookery event start [severity: minor]
- Lead id: `blackrock_spire-03`
- Difference: Six upstream DoScriptText lines are never sent: EMOTE_NEAR (-1229001) at 10 stacks; EMOTE_FULL (-1229002) and SAY_FREE (-1229003) at 20 stacks; SAY_NEFARIUS_BUFF_GYTH (-1229017) when Nefarius casts Chromatic Chaos; EMOTE_KNOCKED_OFF (-1229019) when Rend is summoned; SAY_ROOKERY_EVENT_START (-1229020) on the first Flamewreath wave. All six rows exist in script_texts.
- C++: boss_pyroguard_emberseer.cpp DoHandleEmberseerGrowing (EMOTE_NEAR/EMOTE_FULL/SAY_FREE). boss_gyth.cpp UpdateAI (DoScriptText(SAY_NEFARIUS_BUFF_GYTH, pNefarius)) and JustSummoned (EMOTE_KNOCKED_OFF). instance_blackrock_spire.cpp DoSendNextFlamewreathWave (SAY_ROOKERY_EVENT_START on wave 0).
- Rust: blackrock_spire.rs EmberseerAi::on_notify (~330) transforms with no text. GythAi::update (~95) casts Chromatic Chaos with no text, and GythAi has no on_summoned. do_send_next_flamewreath_wave (~1362) has no text. rg '1_229_00[123]|1_229_01[79]|1_229_020' finds nothing.
- Example: Freeing Emberseer shows none of 'nearly at full strength', 'regains its power' or 'Thank you for freeing me, fools'. Gyth at 50%/11% shows neither 'Taste in my power!' nor '%s is knocked off his drake!'.
- Reachability: Map 229: every UBRS Emberseer, Stadium and Flamewreath run.
- Refutation attempt: The module doc says 'the two flavour script-texts are omitted' and 'negative-id flavour script-texts are omitted'. That is a code comment, not a recorded decision in DIVERGENCE_REGISTER or M4I_AUDIT. The texts exist in the DB, and ctx.script_text / MonsterScriptTextGuid are available.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-dungeons @852974b0b, merged to main): 8bb606ba: EMOTE_NEAR/EMOTE_FULL/SAY_FREE, SAY_NEFARIUS_BUFF_GYTH (by Nefarius), EMOTE_KNOCKED_OFF (Gyth on_summoned), SAY_ROOKERY_EVENT_START (first wave Hatcher on landing). Test: blackrock_spire::text_tests::{emberseer_announces_half_and_full_strength, gyth_hears_nefarius_at_half_health_and_announces_rend_knocked_off, the_first_rookery_wave_announces_the_event}.

## F30: [blackrock_spire] The transient altar marker TYPE_EMBERSEER=SPECIAL is persisted; after a restart the altar is blocked for the rest of the saved lockout [severity: minor]
- Lead id: `blackrock_spire-04`
- Difference: The port uses SPECIAL as the 'altar fired' state of slot TYPE_EMBERSEER (upstream never stores a SPECIAL there). The host persists every slot change (sync_instance_data), and decode_instance_data demotes only IN_PROGRESS. If the server restarts while the slot is SPECIAL (altar used, no incarcerator engaged yet), the restored slot stays SPECIAL. AltarOfEmberseer rejects SPECIAL, so the altar can never fire again: Emberseer stays uninteractible and GO_EMBERSEER_OUT stays shut for that UBRS save.
- C++: instance_blackrock_spire.cpp: DoProcessEmberseerEvent never calls SetData; only IN_PROGRESS/DONE/FAIL are stored for TYPE_EMBERSEER. Load demotes IN_PROGRESS. The altar gate checks only DONE/IN_PROGRESS.
- Rust: blackrock_spire.rs:2017 AltarOfEmberseer::process rejects IN_PROGRESS|SPECIAL|DONE. set_data(TYPE_EMBERSEER, SPECIAL) stores 4. persisted_state returns every slot. world.rs sync_instance_data saves after each dispatch. scripts.rs:1703 decode_instance_data keeps 4.
- Example: Use the altar, then a server restart or crash happens before anyone pulls an incarcerator. On reload the slot is 4, the altar does nothing, Emberseer is caged forever, and the instance cannot progress past him until it resets.
- Reachability: Map 229 (saved, reset_delay 3 days). Needs a restart inside the window between the altar use and the first incarcerator aggro, so it is rare, but the result is a soft-lock.
- Refutation attempt: Checked restore_state (blackrock_spire.rs:1984): a straight copy. on_object_create does not normalise SPECIAL, and nothing else clears it. Upstream cannot reach this state. No BURNDOWN row.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-dungeons @852974b0b, merged to main): 3ad5c1aa: restore_state demotes the port-only TYPE_EMBERSEER=SPECIAL marker to NOT_STARTED. Test: blackrock_spire::tests::a_restart_after_the_altar_fired_leaves_the_altar_usable.

## F31: [deadmines] Mr. Smite skips the 2.5 s post-Stomp pause before running to his chest, and never evades when no target remains after the swap [severity: minor]
- Lead id: `deadmines-01`
- Difference: Upstream: after a successful Smite Stomp, Smite stops attacking and stays in PHASE_EQUIP_START for 2500 ms (m_uiEquipTimer), then runs to the chest. In PhaseEquipEnd, with no threat target left, he calls EnterEvadeMode. Rust dash_to_chest runs in the same tick as the stomp, and the Resuming arm never checks for a target or evades.
- C++: boss_mr_smite.cpp UpdateAI PHASE_1/PHASE_2: on CAST_OK → m_uiPhase = PHASE_EQUIP_START; m_uiEquipTimer = 2500; AttackStop(true); the no-victim branch counts the timer down before PhaseEquipStart(). PhaseEquipEnd: `if (!pVictim) { EnterEvadeMode(); return; }`
- Rust: crates/content/src/eastern_kingdoms/deadmines.rs MrSmiteAi::update Sword/Axes arms: stomp → script_text → remove_aura → dash_to_chest (move_to_point now). The Resuming arm sets combat_script false and the new state only.
- Example: Smite at 65%: C++ stomps and stands for 2.5 s (stunned party) before running; Rust runs immediately.
- Reachability: Every Smite fight, at the 66% and 33% thresholds.
- Refutation attempt: Checked whether the engine adds a cast-time delay: Smite Stomp is cast non-triggered, but dash_to_chest is called in the same update. The prior DUNGEON_AUDIT_low_ek said 'all match'; it did not compare the equip timer. Not in the decision docs.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-dungeons @852974b0b, merged to main): 50de2c64: new Stomped state holds 2500 ms before the chest dash; PhaseEquipEnd attacks the top of the threat list or evades (with the in-place Reset the engine cannot re-enter). Test: deadmines::smite_tests::{smite_pauses_two_and_a_half_seconds_after_the_stomp_before_running, smite_evades_when_nobody_is_left_after_the_swap}.

## F32: [dire_maul] King Gordok's death turns Cho'Rush and Kromcrush friendly mid-combat without making them evade [severity: minor]
- Lead id: `dire_maul-03`
- Difference: Upstream makes Cho'Rush (if alive) always EnterEvadeMode, and Kromcrush evade if he has a victim, after switching them to faction 35. Rust only rewrites the faction. Cho'Rush is creature-linked to the King (creature_linking_template flag 3), so he is in the King fight. In Rust he stays in melee state chasing a victim he can no longer hit (every swing fails can_attack), and never resets home.
- C++: instance_dire_maul.cpp:316-342 (TYPE_KING_GORDOK DONE): Kromcrush SetFactionTemporary(FRIENDLY), then `if (pOgre->GetVictim()) pOgre->AI()->EnterEvadeMode();`. Cho'Rush DoScriptText, SetFactionTemporary(FRIENDLY), then `pOgre->AI()->EnterEvadeMode();`.
- Rust: dire_maul.rs:528-555 pushes SetCreatureFaction (and the yell) only. world.rs:77040-77047 plus :49661-49668 set_creature_faction is a raw field write with no combat drop. world.rs:33093-33096 the melee swing refuses a friendly target but does not end the fight. MapEffect::EvadeCreature exists (world.rs:76763) and is unused here.
- Example: The party kills King Gordok with the linked Cho'Rush still alive and attacking. He yells and turns faction 35, then keeps following his victim around the throne room in combat state, with swing errors each swing, instead of resetting to his post.
- Reachability: Every North tribute run where Cho'Rush is not killed before the King: creature_linking_template 14324 -> master 11501, flag 3.
- Refutation attempt: I checked set_creature_faction and the melee loop's can_attack gate. The swing is refused, but no evade or end_attack follows. The prior audit (DUNGEON_AUDIT_diremaul.md:331-333) waved this off as cosmetic without checking the creature link. Not in BURNDOWN. The open row DM-5 covers only the Mizzle summon gate. No decision entry.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21: already fixed before minors batch 3 by be255f14 (King Gordok death evades the surviving ogres); verified by the batch agent and (for commits) git merge-base against 226bb24c.

## F33: [gnomeregan] Thermaplugg: a wipe leaves the Walking Bombs alive, and his death leaves the gnome-face panels lit [severity: minor]
- Lead id: `gnomeregan-02`
- Difference: Upstream JustReachedHome force-despawns every summoned Walking Bomb. Upstream SetData(TYPE_THERMAPLUGG, DONE) also darkens every lit gnome face (DoDeactivateBombFace for all 6). Rust's on_evade only quiets the faces, never despawning bombs (the engine does not despawn summons on evade). just_died only sets DONE, and the instance DONE arm toggles only the door.
- C++: boss_thermaplugg.cpp JustReachedHome: ForcedDespawn over m_lSummonedBombGUIDs. instance_gnomeregan.cpp SetData TYPE_THERMAPLUGG DONE/FAIL: `for i < MAX_GNOME_FACES DoDeactivateBombFace(i)`.
- Rust: gnomeregan.rs ThermapluggAi::on_evade -> map_set_data(FAIL) + quiet_face loop (no despawn_summons). just_died -> map_set_data(DONE) only. InstanceGnomeregan TYPE_THERMAPLUGG DONE arm: lock flag + door only. world.rs:58200-58215 evade_inner has no generic summon cleanup.
- Example: The party wipes with three bombs trundling. On re-entry the bombs (EventAI 791501, explode on range) are still in the room. After a kill, the last armed faces stay in their activated state.
- Reachability: Any Thermaplugg wipe or kill while faces are armed.
- Refutation attempt: Checked evade_inner for a summon sweep: none. Checked TempSpawn::dead() lifetime: no timeout. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-dungeons @852974b0b, merged to main): e411018a: just_died quiets every lit face; just_reached_home despawns his Walking Bombs. Test: gnomeregan::thermaplugg_tests::{thermapluggs_death_darkens_the_lit_gnome_faces, a_wipe_despawns_the_walking_bombs}.

## F34: [gnomeregan] Emi's four Explosive Charges are never placed or detonated [severity: minor]
- Lead id: `gnomeregan-03`
- Difference: Upstream raises the sorted Explosive Charge GOs (144065) at phases 11/13/26/28 and Uses them at the collapse. Rust omits TYPE_EXPLOSIVE_CHARGE, citing missing per-guid dormant raise machinery. The four dormant spawns exist (900090-900093, spawntimesecs -86400), and a per-guid raise exists on ScriptCtx per sunken_temple.rs's own note. The charges are cosmetic: goober with no spell or event.
- C++: instance_gnomeregan.cpp SetData TYPE_EXPLOSIVE_CHARGE DATA_EXPLOSIVE_CHARGE_1..4 (DoRespawnGameObject sorted guid, HOUR) and DATA_EXPLOSIVE_CHARGE_USE (pExplosive->Use(blastmaster)).
- Rust: gnomeregan.rs module doc and run_phase comment: 'The explosive-charge plant on 11/13/26/28 is the data-blocked cosmetic GO, omitted.'
- Example: Emi kneels at WP11/13/16/17 but no charge appears by the cave-in, and nothing visibly blows at the collapse.
- Reachability: Every cave-in event.
- Refutation attempt: gameobject_template 144065: type 10, data2=0, data10=0 (no spell/event), so the omission is visual only. Not in DIVERGENCE_REGISTER.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-dungeons @852974b0b, merged to main): 054f3f18: charges sorted east-to-west and by tunnel, raised for an hour at steps 11/13/26/28, Used by Emi at 19/39 and on a wipe. New ScriptCtx verbs gameobject_spawns, raise_gameobject_for, use_gameobject. Test: gnomeregan::explosive_charge_tests::{emi_plants_the_four_charges_in_order_and_sets_them_off, emi_plants_the_northern_charges_at_steps_26_and_28}.

## F35: [shadowfang_keep] Arugal's Void Walker pack never patrols: the leader's MoveWaypoint(0) is ported as a per-guid path walk, which is a no-op for a summon [severity: minor]
- Lead id: `shadowfang_keep-02`
- Difference: Upstream's leader calls MoveWaypoint(0), which resolves the default path, falling back to creature_movement_template (entry 4627 has a 23-point path 0); the followers trail it. Rust's leader calls ctx.walk_waypoints(), which only reads the per-guid creature_movement path (paths.waypoint by guid counter). A summon has none, so the whole pack stands at the altar. ScriptCtx::walk_movement_template exists and would walk the template path.
- C++: shadowfang_keep.cpp mob_arugal_voidwalkerAI::SetLeader -> `GetMotionMaster()->MoveWaypoint(0)`.
- Rust: shadowfang_keep.rs VoidwalkerAi::check_group leader arm -> ctx.walk_waypoints() (comment: 'a no-op for a pathless summon'). motion_state.rs:727 walk_creature_waypoints reads `paths.waypoint.get(&guid.counter())` only. world.rs:6577 walk_movement_template exists.
- Example: After the Fenrus cinematic the four Void Walkers spawn at VWSpawns and stay there in formation instead of roaming the Sorcerer's level on their template route.
- Reachability: Every SFK run past Fenrus. creature_movement_template entry 4627 path 0 has 23 rows.
- Refutation attempt: Checked whether walk_waypoints falls back to the template: it does not (walk_default_waypoints_patrol does, but it is not what this verb calls). Not in BURNDOWN or DIVERGENCE_REGISTER.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-dungeons @852974b0b, merged to main): 3f164d06: leader uses creature_move_waypoint(me, 0), which falls back to creature_movement_template path 0. Test: shadowfang_keep::ai_tests::the_void_walker_leader_walks_its_template_path.

## F36: [shadowfang_keep] Arugal casts Thunderstomp on cooldown with nobody in melee range [severity: minor]
- Lead id: `shadowfang_keep-03`
- Difference: Upstream casts Thundershock only when SelectAttackingTarget(TOPAGGRO, SELECT_FLAG_IN_MELEE_RANGE) finds a target in melee, and resets the timer only then. Rust casts it every 30-38 s from the first second regardless of range. Mana and the cooldown are spent while players are at range, and the stomp is on cooldown when someone does close in.
- C++: shadowfang_keep.cpp boss_arugalAI ARUGAL_THUNDERSHOCK: `if (Unit* target = SelectAttackingTarget(ATTACKING_TARGET_TOPAGGRO, 0, 0, SELECT_FLAG_IN_MELEE_RANGE)) if (DoCastSpellIfCan(nullptr, SPELL_THUNDERSHOCK) == CAST_OK) ResetCombatAction(...)`.
- Rust: shadowfang_keep.rs ArugalAi::update: `if self.thundershock_ms <= diff { if ctx.cast(me, SPELL_THUNDERSHOCK) { self.thundershock_ms = urand(30_000, 38_000); } }` with no melee-range target check.
- Example: Arugal holds 50 yd from the tank on his ledge. At t=1 s he casts 7803 with nobody within reach, then again every 30-38 s.
- Reachability: Every Arugal fight.
- Refutation attempt: Checked for a melee-range gate elsewhere in ArugalAi: none. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-dungeons @852974b0b, merged to main): 3f164d06: Thundershock only when a threat-list target is in melee reach; held ready otherwise. Test: shadowfang_keep::ai_tests::{arugal_holds_thundershock_with_nobody_in_melee, arugal_thundershocks_a_foe_in_melee}.

## F37: [stratholme] Jarien and Sothos winner box (27645) is unported; the prior audit's 'unreachable' verdict is wrong [severity: minor]
- Lead id: `stratholme-05`
- Difference: When both Jarien (16101) and Sothos (16102) are dead, upstream has their spawner cast Summon Jarien/Sothos Winner Box (27645, GO 153464 Large Solid Chest). OnCreatureRespawn resets the kill flags. Rust has no arm for either entry, and the module doc lists the cast as missing.
- C++: stratholme.cpp:728-739 (NPC_JARIEN / NPC_SOTHOS death arms: flag, then spawner->CastSpell(SPELL_SUMMON_WINNER_BOX) once both are set). :750-755 the respawn resets.
- Rust: stratholme.rs:743 module doc: '...and the Jarien/Sothos winner-box cast' still missing. :1824 '(Jarien/Sothos are a follow-up.)'. :1902 '(Jarien/Sothos' kill-flag reset is part of the unported winner-box arc.)'. on_creature_death and on_creature_respawn have no 16101 or 16102 arm.
- Example: A party uses Brazier of Beckoning 22051 (spell 27191) for quest 8968/8991. Effect 2 (dummy, script target 16046) hits the Jarien and Sothos Trigger, and its EventAI 1604601 summons both. Both die, and no Large Solid Chest appears.
- Reachability: Summon chain measured in the DB: creature 16046 is spawned on map 329 (guid 3290469). spell_script_target 27191 -> 16046 and 27203 -> 16046. creature_ai_scripts 1604601/1604602 run action 32 summons of 16101/16102. Items 22051/22057 carry the spells, and quests 8968/8991 use them. Bodley's gossip 704304 re-creates the brazier. The quest items themselves drop from the corpses, so only the bonus chest is lost.
- Refutation attempt: Prior audit DUNGEON_AUDIT_scholo_strat.md:508 says 'NO summon path exists in the vanilla DB'. That is refuted by the creature_ai_scripts rows on 16046 and the spell_script_target rows above. I grepped crates/content and crates/world-core for jarien, sothos and 27_645: only doc comments, no handler, so no DB route replaces the C++ arm. No decision entry. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-dungeons @852974b0b, merged to main): 34ef884d: kill flags per pair (reset on create/respawn); second death pushes new MapEffect::SpawnerCastSpellTriggered (27645 from the summoning trigger). Test: stratholme::winner_box_tests::{the_second_of_jarien_and_sothos_to_fall_has_the_trigger_cast_the_winner_box, the_winner_box_is_cast_by_the_summoning_trigger}.

## F38: [sunken_temple] The small green light never appears at a correctly activated Atal'ai statue [severity: minor]
- Lead id: `sunken_temple-03`
- Difference: Upstream respawns the nearest dormant GO_ATALAI_LIGHT (148883) for 30 minutes on each correct statue. All six lights are dormant spawns (spawntimesecs -43200). Rust's EventCtx::nearest_gameobject_guid only sees placed objects and then just flips GO state, so no light ever appears. The order feedback players rely on is missing.
- C++: sunken_templeScripts.cpp ProcessEventId_event_antalarion_statue_activation: `GetClosestGameObjectWithEntry(pTarget, GO_ATALAI_LIGHT, INTERACTION_DISTANCE)` -> DoRespawnGameObject(guid, 30*MINUTE).
- Rust: sunken_temple.rs AntalarionStatue::process: nearest_gameobject_guid(GO_ATALAI_LIGHT, 5.0) + set_go_state; the comment marks this RESIDUAL (no dormant-aware search on EventCtx).
- Example: The player clicks the S statue (event 3094) correctly; the counter advances but no green light appears beside it.
- Reachability: Every statue puzzle. Measured: six 148883 spawns on map 109, each at -43200.
- Refutation attempt: The wrong-statue trap branch was also checked: the trap entries 177484/177485/148837 have no spawns on map 109, so upstream's trap Use is a no-op too and is not a finding.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-dungeons @852974b0b, merged to main): 7f39f464: correct statue raises the dormant light nearest the statue for 30 min (EventCtx::respawn_nearest_gameobject); wrong statue now springs a nearby Atal'ai trap (none spawned on map 109); a script's Use of a TRAP springs it. Test: sunken_temple::statue_light_tests::{the_correct_statue_raises_its_green_light, a_wrong_statue_springs_its_trap}.

## F39: [wailing_caverns] Upstream bug mirrored: the Disciple's first-spawn FAIL makes the SAY_INTRO call-to-arms dead code [severity: minor]
- Lead id: `wailing_caverns-02`
- Difference: Upstream's JustRespawned fires at AIM_Initialize and writes TYPE_DISCIPLE = FAIL at map load, so SetData's NOT_STARTED-gated SAY_INTRO (2101) can never play; the intended one-time intro is lost. The Rust reset deliberately replicates this ('a suspected upstream bug, replicated'). Project policy is that upstream bugs are fixed here, never mirrored, and nothing in UPSTREAM_BUGS.md or M4I_AUDIT records it.
- C++: wailing_cavernsScripts.cpp JustRespawned → SetData(TYPE_DISCIPLE, FAIL) when != DONE; Creature.cpp AIM_Initialize → m_ai->JustRespawned(); wailing_caverns.cpp SetData: `if (m_auiEncounter[4] == NOT_STARTED) DoBroadcastText(SAY_INTRO, pDisciple)`
- Rust: crates/content/src/kalimdor/wailing_caverns.rs DiscipleOfNaralexAi::reset (when !is_escorting): map_set_data(TYPE_DISCIPLE, ENCOUNTER_FAIL), with the comment that the bug is replicated; pinned by test a_spawn_time_fail_arms_the_escort_silently.
- Example: Kill the four Fang lords. Intended behaviour: the Disciple calls the party to Naralex once. C++ and Rust: silence, because the slot is already FAIL from spawn.
- Reachability: Every Wailing Caverns run.
- Refutation attempt: Verified upstream really calls JustRespawned at first spawn (Creature.cpp:887 inside AIM_Initialize). Grepped UPSTREAM_BUGS.md, M4I_AUDIT.md and DIVERGENCE_REGISTER.md for wailing/naralex/disciple: no entry. DUNGEON_AUDIT_low_kalimdor asked for a human ruling that was never recorded.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: no longer mirrored. `DiscipleOfNaralexAi::reset` fails the slot only when the event
  had been armed or was running, so a fresh instance stays NOT_STARTED and the four lords' deaths
  play SAY_INTRO once. Upstream bug U81 in `docs/porting/UPSTREAM_BUGS.md` (The Disciple of Naralex
  never calls the party to the ritual); fixed in df59b672. Tests:
  `the_disciples_first_spawn_leaves_the_event_not_started`, `a_respawn_after_the_escort_armed_fails_it`.

# Coverage

- find:blackrock_depths: 14 checked-faithful items, 7 not covered (listed in the raw JSON)
- find:deadmines: 8 checked-faithful items, 7 not covered (listed in the raw JSON)
- find:gnomeregan: 20 checked-faithful items, 7 not covered (listed in the raw JSON)
- find:stratholme: 16 checked-faithful items, 8 not covered (listed in the raw JSON)
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-dungeons @852974b0b, merged to main): df59b672: Disciple's reset fails the slot only when armed/running; upstream bug written up as U?? (The Disciple of Naralex never calls the party to the ritual). Old test renamed/reworded. Test: wailing_caverns::disciple_summon_tests::{the_disciples_first_spawn_leaves_the_event_not_started, a_respawn_after_the_escort_armed_fails_it}.
