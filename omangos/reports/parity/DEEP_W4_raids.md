---
area: deep parity W4 — raid and world-boss scripts
slice: Naxxramas, AQ40, Onyxia, BWL, Molten Core, Zul'Gurub, AQ20, and the world bosses (Kazzak, Azuregos, the Emerald Dragons)
cpp_root: ../mangos-classic
baseline: 547c55eb9cd6b7795d2951f844d679d3d7f18957
status: FIXED (deep-check minors batch 1, 2026-10-21)
checked: 2026-10-20
---

# Summary

Rust `497fcc86`. Four self-verifying finders covered every raid and world-boss script. The
orchestrator re-read all 8 criticals on both sides, plus the DB, and all held. The run cost about
1.40M tokens.

**CONFIRMED: 51** (8 critical, 33 major, 10 minor).

The criticals are raid blockers:
- **Locked out after a wipe:** a wipe on most Molten Core bosses, or on Huhuran, Sartura or Fankriss,
  leaves the slot IN_PROGRESS, and the area lock then refuses re-entry (no JustReachedHome -> FAIL).
- **Nefarian:** the encounter cannot start (Victor Nefarius has no gossip flag), Nefarian cannot be
  attacked (UNINTERACTIBLE is never cleared), and after a phase-1 wipe Nefarius stays hostile.
- **Skeram:** his images believe they are the Prophet.
- **Moam:** Arcane Eruption goes off on the pull, because creature casts never check mana.
- **Loatheb:** his soft enrage starts counting at spawn.

The recurring major patterns are:
- scripts that re-implement a creature_spell_list rotation, so abilities fire twice (Naxxramas);
- unbound SCRIPT_EFFECT triggers (Kel'Thuzad's adds);
- missing JustReachedHome/evade handling across many bosses.

Raw output: `deep_proofs/w4/w4_results.json`.

# Findings (CONFIRMED-DIVERGENCE — passed all four gates)

## F1: [Blackwing Lair] Lord Victor Nefarius never gets UNIT_NPC_FLAG_GOSSIP, so the Nefarian encounter cannot be started [severity: critical]
- Lead id: `BWL-01`
- Difference: creature_template 10162 has npcflags=0. Upstream's Reset sets UNIT_NPC_FLAG_GOSSIP, which is how the raid opens his three-page taunt that starts the event. VictorNefariusAi::reset only resets its own state, and nothing else in the port sets the flag. The engine's gossip_hello runs can_interact first, and that returns false when npc_flags == 0, so on_gossip_hello never runs. The client does not offer a gossip interaction on a creature with no npc flags either.
- C++: boss_victor_nefarius.cpp Reset(): m_creature->SetFlag(UNIT_NPC_FLAGS, UNIT_NPC_FLAG_GOSSIP); RemoveFlag(UNIT_FLAG_UNINTERACTIBLE)
- Rust: crates/content/src/eastern_kingdoms/blackwing_lair.rs:1567-1569 (reset = default only); on_gossip_hello :1571 is unreachable; crates/world-core/src/world/gossip_state.rs:695 (can_interact gate) → world.rs:65693 (`if target_creature.npc_flags == 0 { return false; }`)
- Example: The raid clears Chromaggus and right-clicks Lord Victor Nefarius at his throne. C++: the 7134 gossip page opens, and three clicks start 'Let the games begin!'. Rust: no gossip window. The drakonid phase, Nefarian and the kill are unreachable.
- Reachability: Every BWL lockout. DB: creature 4690001 (id 10162, map 469). creature_template.npcflags=0, and creature_addon/creature_template_addon do not touch npc flags. rg finds 10162 nowhere in crates/db postload or world-core overrides.
- Refutation attempt: Looked for an engine path that grants the gossip flag to scripted gossip handlers (rg 'npc_flags |=' / 'npc_flags =' in world-core). Only explicit set_npc_flag calls and template load exist. VictorNefariusAi has no set_npc_flag. BURNDOWN RA-3, RA-6 and RA-7 and F104/F28/F43 cover other Nefarian issues, not this one. DUNGEON_AUDIT_raids_a:366 claimed the 'Victor Nefarius gossip→intro' path was faithful, but it never checked npcflags.
- Verification: orchestrator: DB 10162 npcflags=0; no set_npc_flag in the Nefarius script; world.rs:65693 can_interact returns false for npc_flags == 0
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-encounters @ddb2212c5, merged to main): On the BWL map only (new ScriptCtx::map_id; the UBRS stadium copy bails as upstream), VictorNefariusAi::reset sets UNIT_NPC_FLAG_GOSSIP, clears UNINTERACTIBLE and drops the barrier stand-in. Gossip page 3 removes the gossip flag as upstream. Commit db63a2cc. Test: content eastern_kingdoms::blackwing_lair::tests::victor_nefarius_resets_with_his_gossip_open (plus guard the_stadium_nefarius_offers_no_gossip) (RED before, GREEN after).

## F2: [Blackwing Lair] Nefarian keeps the template UNIT_FLAG_UNINTERACTIBLE for the whole fight and cannot be attacked [severity: critical]
- Lead id: `BWL-02`
- Difference: creature_template 11583 has unitflags 33554496 (0x02000040, which includes UNINTERACTIBLE). Upstream's HandleAttackStart, after the landing, removes UNIT_FLAG_UNINTERACTIBLE, sets REACT_AGGRESSIVE and attacks. Rust's NefarianAi never clears the flag. The port's player attack gate refuses UNINTERACTIBLE targets (can_player_attack NO_ATTACK_MASK), and can_initiate_attack refuses aggro from such a unit.
- C++: boss_nefarian.cpp HandleAttackStart: RemoveFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_UNINTERACTIBLE), SetReactState(REACT_AGGRESSIVE), SetInCombatWithZone, AttackStart
- Rust: crates/content/src/eastern_kingdoms/blackwing_lair.rs:1237-1247 (reset: speed burst, double attack, passive, aggro yell, set_in_combat_with_zone; no flag change); no set_unit_flag call for Nefarian anywhere in the file. crates/world-core/src/world.rs:39788-39794 (UNINTERACTIBLE in NO_ATTACK_MASK); world/combat_math.rs:36-41 (can_initiate_attack)
- Example: Phase 1 ends after 42 drakonids, and Nefarian is summoned at (-7348.8, -1495.1, 552.5). C++: he lands, becomes selectable and the raid fights him. Rust: he is still unselectable. Melee swings get SMSG_ATTACKSTOP, the client cannot target him for spells, and the encounter cannot be finished.
- Reachability: Every Nefarian phase 2. It is currently masked by BWL-01, and by F16's unported 22659 Spawn Drakonid, which also stalls phase 1. Template flags are applied to summons from the template row (entities/world_load.rs:423).
- Refutation attempt: rg for 11583 in crates/db and world-core: no override. No MapEffect or creature_unit_flag call in InstanceBlackwingLair targets Nefarian. entities__Unit_relations#F2 (OPEN) concerns the reverse immune cross-check, not the UNINTERACTIBLE mask, which is applied.
- Verification: orchestrator: DB 11583 unitflags 33554496 (0x02000000 set); the only set_unit_flag in blackwing_lair.rs is Vael's (line 737)
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-encounters @ddb2212c5, merged to main): The NefarianAi attack start clears UNIT_FLAG_UNINTERACTIBLE (upstream HandleAttackStart). Commit db63a2cc. Test: content eastern_kingdoms::blackwing_lair::tests::nefarian_is_attackable_once_he_engages (RED before, GREEN after).

## F3: [Blackwing Lair] Victor Nefarius's hostile faction is permanent: after a phase-1 wipe he can never be talked to again [severity: critical]
- Lead id: `BWL-04`
- Difference: Upstream switches Nefarius to faction 103 with SetFactionTemporary(TEMPFACTION_RESTORE_REACH_HOME | RESTORE_RESPAWN), and Reset restores gossip. Rust's begin_combat calls set_creature_faction(me, 103), a plain live faction write that is never put in temp_faction_restore. It also sets damage_immune, which is never cleared. After a phase-1 wipe, on_evade writes FAIL and cleanup_nefarian_stage(true) despawns the spawners and drakonids. Nefarius is not despawned in phase 1, so he is never respawned. He stays on faction 103 (FactionTemplate 103: enemyGroup=1, hostile to players), and can_interact requires reaction > Unfriendly in both directions. The event can never be restarted in that lockout.
- C++: boss_victor_nefarius.cpp JustDidDialogueStep: SetFactionTemporary(FACTION_BLACK_DRAGON, TEMPFACTION_RESTORE_REACH_HOME | TEMPFACTION_RESTORE_RESPAWN); Reset(): SetFlag(UNIT_NPC_FLAGS, GOSSIP), RemoveFlag(UNINTERACTIBLE); JustReachedHome → SetData(TYPE_NEFARIAN, FAIL)
- Rust: crates/content/src/eastern_kingdoms/blackwing_lair.rs:1426-1432 (set_creature_faction + set_damage_immune(true)), :1567 reset (no faction or immunity restore), :1626 on_evade (FAIL only); instance cleanup_nefarian_stage :2097-2122 respawns Nefarius only if nefarius_dismissed (phase 2). crates/world-core/src/world.rs:49661 set_creature_faction (no restore record); :65702-65703 can_interact reaction gate
- Example: A raid starts phase 1 (once BWL-01 is fixed) and wipes to the drakonids. C++: Nefarius reaches home, his faction reverts to 35, gossip is re-flagged and the raid restarts the event. Rust: he stays on faction 103 and damage-immune. Gossip is refused, so Nefarian cannot be attempted again until the instance resets.
- Reachability: Every phase-1 wipe. The test a_phase_one_wipe_leaves_the_live_nefarius_standing (blackwing_lair.rs ~3156) asserts he is not respawned, which keeps the hostile faction. Currently masked by BWL-01.
- Refutation attempt: Checked restore paths: restore_temp_faction_on (world.rs:49734) only acts on temp_faction_restore entries, which set_creature_faction never writes. Respawn restoration (world.rs:31778-31788) needs a respawn, which a phase-1 wipe does not cause. RA-3 (FIXED) covers only the phase-2 respawn. The ScriptCtx API has set_creature_faction_temporary, but it is not used here.
- Verification: orchestrator: begin_combat calls set_creature_faction(FACTION_BLACK_DRAGON) (permanent); on_evade only sets ENCOUNTER_FAIL
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-encounters @ddb2212c5, merged to main): New primitive ScriptCtx::set_faction_temporary(faction, flags); the TEMPFACTION_RESTORE_* constants are now public. Before this, the existing primitive was only reachable with RESTORE_RESPAWN. Phase 1 now uses SetFactionTemporary(103, REACH_HOME|RESPAWN), drops IMMUNE_TO_PLAYER and sets UNINTERACTIBLE as upstream. Reset restores the gossip flag and clears the damage-immunity barrier. a_phase_one_wipe_leaves_the_live_nefarius_standing still holds (upstream also does not respawn him) and was left unchanged. Commit db63a2cc. Test: content eastern_kingdoms::blackwing_lair::tests::a_phase_one_wipe_gives_nefarius_back_his_faction_and_gossip (RED before, GREEN after).

## F4: [Molten Core] Wiping on any Molten Core boss except Ragnaros leaves its slot IN_PROGRESS, so the raid cannot zone back in [severity: critical]
- Lead id: `MC-01`
- Difference: Upstream ports JustReachedHome on 9 bosses. Lucifron, Gehennas, Garr, Golemagg, Sulfuron and Majordomo set FAIL. Magmadar, Geddon and Shazzrah set NOT_STARTED. The Rust port has none of these, no on_evade and no instance on_creature_evade. After a wipe the slot stays IN_PROGRESS, so InstanceMoltenCore::is_encounter_in_progress() stays true. The area-lock check then returns ZoneInCombat to every player trying to enter.
- C++: boss_lucifron.cpp:68-72, boss_gehennas.cpp JustReachedHome, boss_magmadar.cpp:75-79, boss_baron_geddon.cpp JustReachedHome, boss_shazzrah.cpp JustReachedHome, boss_sulfuron_harbinger.cpp JustReachedHome, boss_golemagg.cpp:84-88, boss_garr.cpp JustReachedHome, boss_majordomo_executus.cpp JustReachedHome (FAIL when !m_bHasEncounterFinished); molten_core.cpp IsEncounterInProgress; Player.cpp:20063-20065 (ZONE_IN_COMBAT)
- Rust: crates/content/src/eastern_kingdoms/molten_core.rs: module doc :43 says 'Deferred (no engine hook): JustReachedHome'. The only on_evade is Ragnaros at :1903. Each aggro sets IN_PROGRESS (:119,:194,:288,:379,:462,:633,:733,:891,:1525) and nothing clears it short of DONE. :1090 is_encounter_in_progress. crates/world-core/src/world/area_lock.rs:283 returns ZoneInCombat. The hook does exist: scripts.rs:296 just_reached_home, dispatched at world.rs:58348, plus on_evade at scripts.rs:292.
- Example: The raid wipes on Lucifron, slot 0 is IN_PROGRESS, and everyone releases to the Blackrock Mountain graveyard. C++: the slot goes to FAIL, the portal admits them and they re-pull. Rust: every ghost or player entering MC gets TRANSFER_ABORT_ZONE_IN_COMBAT. The lockout lasts until the instance has been empty for Instance.UnloadDelay (30 min) and Load clamps the slot to NOT_STARTED. If anyone is still inside (did not release, or stayed behind), it never ends.
- Reachability: Every wipe on 9 of the 10 MC bosses. Measured: the area-lock path is live (world.rs:9831 EncounterInProgress command, area_lock.rs:283). The MC module has no hook that writes FAIL or NOT_STARTED for slots 0-8. The only ENCOUNTER_FAIL writes are Ragnaros at :1904 and the gossip read at :1569. It also forces Instance.StrictCombatLockdown feign behaviour (world.rs:57881) for the rest of the session.
- Refutation attempt: Looked for a central reset. restore_state's IN_PROGRESS clamp (decode_instance_data, RA-16) only runs on reload. There is no on_creature_evade in InstanceMoltenCore (MapScript impl :1088-1160), and the engine has no generic evade-to-FAIL. Checked the BURNDOWN rows for MC/JustReachedHome/ZoneInCombat: none OPEN. M4I_AUDIT, UPSTREAM_BUGS and DIVERGENCE_REGISTER have no MC entry. BWL bosses do port this via on_evade, so the MC omission is not a project-wide decision.
- Verification: orchestrator: molten_core.rs has no on_evade or on_creature_evade; area_lock.rs:283 returns ZoneInCombat while encounter_in_progress
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-encounters @ddb2212c5, merged to main): just_reached_home added to all 9 bosses. Lucifron, Gehennas, Garr, Golemagg and Sulfuron set FAIL, and so does Majordomo unless his slot is DONE. Magmadar, Geddon and Shazzrah set NOT_STARTED. The 'Deferred' module note is removed. New infrastructure: the world-core `testkit` feature (world::testkit::ScriptHarness), enabled only from content's dev-dependencies. It drives content creature scripts through a real ScriptCtx: spawn_scripted, spawn_summoned, engage, update, evade, reach_home, kill, dispatch, plus readers for map data, creature records, spell lists and damage immunity. Commits e52111 Test: content eastern_kingdoms::molten_core::tests::every_boss_releases_its_slot_when_it_reaches_home_after_a_wipe (RED before, GREEN after).

## F5: [Naxxramas] Loatheb's 5-minute soft enrage counts from spawn, not from the pull, so he opens the fight on his enrage spell list [severity: critical]
- Lead id: `NAXX-01`
- Difference: LoathebAi::update counts down enrage_ms on every tick with no in-combat gate. Native script update runs for every scripted creature whether or not it is in combat. Five minutes after Loatheb spawns or resets, set_spell_list(SPELLSET_LOATHEB_P2) fires while he is idle. On the first pull he therefore starts on list 1601102: Inevitable Doom and Summon Spore have initial 0, Doom repeats every 15 s, and the first Doom lands immediately. Upstream uses list 1601101 (Doom first at 120 s, repeat 30 s) for the first five minutes of combat.
- C++: boss_loatheb.cpp:50-87. AddCombatAction(LOATHEB_SOFT_ENRAGE, 5min) is a combat action, so its timer runs only in combat. Reset() calls SetSpellList(SPELLSET_LOATHEB). ExecuteAction swaps to SPELLSET_LOATHEB_P2 when the timer fires.
- Rust: crates/content/src/eastern_kingdoms/naxxramas.rs:523-532. LoathebAi::update has no ctx.victim() check: `if !self.enraged { if self.enrage_ms <= diff { ctx.set_spell_list(SPELLSET_LOATHEB_P2); self.enraged = true; } ... }`. crates/world-core/src/world.rs:60302-60313 (ai_tick) dispatches script.update for every key of sim.scripts.creatures each 500 ms tick, with no combat filter. reset() (naxxramas.rs:493-498) re-arms the timer only on spawn or evade (world.rs:58224, 60219-60230); nothing re-arms it on aggro.
- Example: A raid clears Noth and Heigan, about 20+ minutes after the instance is created, and pulls Loatheb. He casts Inevitable Doom (29204) at 0 s and every 15 s from the first second, with spores at 0 s. Upstream holds Doom until 120 s and repeats it every 30 s for five minutes.
- Reachability: Every first Loatheb pull that happens more than 5 minutes after the instance spawns him. That is effectively every raid, since he is the end of the Plague wing. DB: creature_template 16011 spelllist 1601101; creature_spell_list 1601102 has 29204 initial 0, repeat 15000.
- Refutation attempt: Looked for a combat gate in the update path: ai_tick (world.rs:60302) iterates sim.scripts.creatures unconditionally. AnubrekhanAi relies on this, driving its intro dialogue out of combat (naxxramas.rs:423-430 comment 'it runs out of combat'). Looked for a reset on aggro: AiTrigger::Reset is emitted only from the evade path (world.rs:58224) and Spawned. Checked M4I_AUDIT, DIVERGENCE_REGISTER and UPSTREAM_BUGS: no Loatheb entry. BURNDOWN has no Loatheb row.
- Verification: orchestrator: naxxramas.rs:523-532 LoathebAi::update counts down with no victim/combat gate
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-encounters @ddb2212c5, merged to main): LoathebAi::update now returns early without a victim, so the soft-enrage timer is a combat action as upstream (AddCombatAction under CombatAI's SelectHostileTarget gate). Commit b8afdeb8. Test: content eastern_kingdoms::naxxramas::tests::loathebs_soft_enrage_counts_from_the_pull_not_from_spawn (RED before, GREEN after).

## F6: [Ruins of Ahn'Qiraj] Moam casts Arcane Eruption on the pull and then every 5 s, because creature casts never check or spend mana [severity: critical]
- Lead id: `AQ20-01`
- Difference: Upstream, Moam's Arcane Eruption (25672, manacost 25000) only goes off once he has drained or energized up to 25000 mana. Reset sets his mana to 0, and Spell::CheckPower refuses the cast until then. In the port, ScriptCtx::cast → begin_creature_cast → execute_cast(.., cost 0, ..) neither checks nor spends creature power. Moam's Reset also never zeroes his mana (the doc comment marks it 'Deferred'). His arcane_eruption_ms starts at 0 and re-arms to 5000, so the raid takes a 3063-3937 arcane AoE with knockback (25672: effect 2, bp 3062, die 875, plus effect 98) on the first combat tick and every 5 s after that. This is an engine-level defect (creature spells ignore power cost). It breaks this encounter specifically because the eruption timer is a 0/5 s spam that upstream gates only on mana.
- C++: boss_moam.cpp:67-111 — AddCombatAction(MOAM_ARCANE_ERUPTION, 0u); Reset(): m_creature->SetPower(POWER_MANA, 0); ExecuteAction MOAM_ARCANE_ERUPTION: DoCastSpellIfCan(nullptr, SPELL_ARCANE_ERUPTION) == CAST_OK → ResetCombatAction(action, 5000) '// small CD to prevent AI spam' (the cast fails SPELL_FAILED_NO_POWER until mana >= 25000)
- Rust: crates/content/src/kalimdor/ruins_of_ahnqiraj.rs:206 'Deferred: the mana-power bookkeeping (SetPower(MANA, 0) on reset)'; :224 arcane_eruption_ms: 0; :290-295 `if ctx.cast(me, SPELL_ARCANE_ERUPTION) { ...; self.arcane_eruption_ms = 5_000; }`; crates/world-core/src/world.rs:4232-4242 ScriptCtx::cast returns true after begin_creature_cast; world.rs:63406-63470 begin_creature_cast: no power check, `execute_cast(self, caster, spell_id, target, 0, ..)` and PendingCast { cost: 0 }; cast_state.rs:2172 pay_cast_cost(caster, cost=0)
- Example: Pull Moam (15340, 1 spawn on map 509). First update with a victim: arcane_eruption_ms=0 → Arcane Eruption hits everyone in its area for ~3.5k. It repeats every 5 s for the whole fight. Upstream, the first eruption needs Moam at 25000 mana, which he only reaches after a long drain or energize.
- Reachability: Every Moam pull. vanilla.creature has 1 spawn of 15340 with ScriptName boss_moam bound at lib.rs:487. spell_template 25672: manacost=25000, effect1=2 (SCHOOL_DAMAGE, bp 3062, die 875), effect2=98. Moam max mana = minlevelmana 26200 (spawn sets mana = max_mana, world_load.rs:414-415). No creature cast path anywhere reads it.
- Refutation attempt: Searched for a creature power gate: spells::plan (spells.rs:4453-4478) is player-only; rg 'NO_POWER' finds only the player path and the melee-spell path. creature.mana is only decremented by subtract_unit_power (drains) and set by set_unit_power; nothing in begin_creature_cast or execute_cast reads it. ScriptCtx has no set_power verb (rg 'pub fn set_power' finds none). Not in BURNDOWN: F171 covers drain energize, F27 covers the drain chain; F171's verification says only in passing 'Creature mana costs are not enforced' and has no row for it. No divergence-register entry.
- Verification: orchestrator: ruins_of_ahnqiraj.rs:206 doc says "Deferred: SetPower(MANA, 0)"; :290-295 casts Arcane Eruption on a bare 5 s timer
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-encounters @ddb2212c5, merged to main): Engine primitive: creature casts now check power and pay it. spells::power_cost_for and power_cost_multiplied_for are the caster-agnostic CalculatePowerCost; the player functions delegate to them. begin_creature_cast prices the spell against creature health or mana, refuses with NO_POWER, carries the cost into execute_cast/PendingCast, and pay_cast_cost now spends it from creatures. EventAI CAST with the CAST_TRIGGERED flag ignores costs (upstream m_ignoreCosts). ScriptCtx::cast now returns whether the cast actually started. MoamAi::reset sets mana to 0, and the 'Deferred' note is removed. Rag Test: world-core world::tests::a_creature_cannot_cast_what_it_cannot_pay_for_and_pays_what_it_casts; content kalimdor::ruins_of_ahnqiraj::aq20_instance_tests::moam_erupts_only_once_he_has_the_mana (RED before, GREEN after).

## F7: [Temple of Ahn'Qiraj] Huhuran, Sartura and Fankriss never report FAIL on a wipe, so the instance stays 'encounter in progress' and blocks re-entry [severity: critical]
- Lead id: `AQ40-01`
- Difference: Upstream boss_huhuranAI, boss_sarturaAI and boss_fankrissAI each implement JustReachedHome -> SetData(TYPE_x, FAIL). The Rust HuhuranAi, SarturaAi and FankrissAi have no on_evade, so after a wipe their slot stays IN_PROGRESS. InstanceTempleOfAhnqiraj::is_encounter_in_progress is true for any IN_PROGRESS slot, and the area-trigger lock ladder refuses entry with ZoneInCombat while it is true.
- C++: boss_huhuran.cpp:79-83, boss_sartura.cpp:89-93, boss_fankriss.cpp:101-105 (JustReachedHome -> SetData(TYPE_*, FAIL)); temple_of_ahnqiraj.cpp IsEncounterInProgress (any slot == IN_PROGRESS); Player::GetAreaTriggerLockStatus 'In Combat check'
- Rust: crates/content/src/kalimdor/temple_of_ahnqiraj.rs:109-177 (HuhuranAi: reset/aggro/just_died/update only), :248-330 (SarturaAi: no on_evade), :409-484 (FankrissAi: no on_evade); :3185-3187 is_encounter_in_progress; crates/world-core/src/world/area_lock.rs:282-285 returns AreaLockStatus::ZoneInCombat
- Example: A raid wipes on Princess Huhuran and releases. AQ40's graveyard is outside the instance in Silithus. TYPE_HUHURAN is still 1 (IN_PROGRESS), so every ghost walking back through the portal gets 'zone in combat' and cannot reach its corpse. Nobody can re-enter until a server restart (decode_instance_data turns IN_PROGRESS into NOT_STARTED) or an instance reset. A wipe at Sartura also leaves areatrigger 4052 gated off, because its NOT_STARTED|FAIL test fails.
- Reachability: Any wipe, or any evade where the survivors reset the boss, on Sartura, Fankriss or Huhuran in normal play. The engine has no generic FAIL-on-evade: evade_inner (world.rs ~58213) only dispatches script.on_evade and map_script_on_creature_evade, and the AQ40 instance does not override on_creature_evade (default no-op, scripts.rs:1590).
- Refutation attempt: Grepped every on_evade in temple_of_ahnqiraj.rs. Skeram, Viscidus, both Twins, Ouro, the mounds, the Eye, the C'Thun body, Kri/Vem/Yauj, the Defender and the Sentinel all have one; Huhuran, Sartura and Fankriss do not. Checked the instance's on_creature_evade (not implemented) and the engine evade path (no map_set_data). Read area_lock.rs: there is no ghost or dead-player exemption above the ZoneInCombat rung. Nothing about this in DIVERGENCE_REGISTER, M4I_AUDIT or BURNDOWN.
- Verification: orchestrator: temple_of_ahnqiraj.rs on_evade impls are all at line 684 or later, none in HuhuranAi (109-177), SarturaAi (248-330) or FankrissAi (409-484); same area_lock gate
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-encounters @ddb2212c5, merged to main): HuhuranAi, SarturaAi and FankrissAi now implement just_reached_home -> FAIL. Commit 7b1d367c. Test: content kalimdor::temple_of_ahnqiraj::tests::huhuran_sartura_and_fankriss_fail_their_slot_on_reaching_home (RED before, GREEN after).

## F8: [Temple of Ahn'Qiraj] Skeram's split images think they are the Prophet: they split again without limit, and each image's death marks Skeram DONE and toggles his gate [severity: critical]
- Lead id: `AQ40-02`
- Difference: SkeramAi::reset decides is_image from ctx.summoner().is_some(). For a temp summon, reset runs inside place_creature -> init_creature_ai BEFORE finish_temp_summon inserts sim.summons.temp, so summoner() is None and every image gets is_image = false. Upstream decides this in the constructor from GetSpawnerGuid(), which is set at creation.
- C++: boss_skeram.cpp:66 m_isImage(!m_creature->GetSpawnerGuid().IsEmpty()); images skip SKERAM_SPLIT/BLINK and on JustDied only ForcedDespawn(1)
- Rust: temple_of_ahnqiraj.rs:643-648 (is_image = ctx.summoner().is_some() in reset); world.rs:6184 summoner() reads sim.summons.temp; world.rs:51429-51430 place_creature (which calls init_creature_ai -> ai_trigger(Spawned) -> script.reset at world.rs:28335 / 60068 / 60222) runs BEFORE summons.temp.insert; the doc on world.rs:6188-6191 states the summoner 'is filled only once the summon finishes loading'
- Example: Skeram drops below 75% and summons 2 images. 1.5 s later initialise_images sets each image to ~74% of its scaled pool. On the image's next tick, health_pct 0.74 is below hp_check 0.75, so the image runs the boss split: 2 more images, which do the same. That doubles roughly every 1.5 s with no bound. Each image also yells SAY_AGGRO and sets TYPE_SKERAM IN_PROGRESS on engage, blinks on its own timer, and when killed yells SAY_DEATH and sets TYPE_SKERAM DONE (door(GO_SKERAM_GATE) toggles once per image killed).
- Reachability: Every Skeram attempt: the 75% split is unconditional.
- Refutation attempt: Followed summon_at (world.rs:5997) -> temp_summon_creature (:51267, async load) -> finish_temp_summon (:51429 place_creature, then :51430 summons.temp.insert). place_creature calls init_creature_ai at :28335, which fires AiTrigger::Spawned -> script.reset at :60222. reset is not re-dispatched on arrival, and the next reset is an evade. There is no other is_image source in the file (grep: lines 644-722). The glob of Viscidus calls summoner() only in on_movement_inform, so the problem is limited to Skeram. Not in BURNDOWN or DIVERGENCE_REGISTER.
- Verification: orchestrator: temple_of_ahnqiraj.rs:643 is_image = ctx.summoner().is_some() in reset; world.rs:6184-6191 summoner() reads sim.summons.temp, which world.rs:51429-51430 fills after place_creature (its own doc says so)
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-20 (fix/deep-crit-encounters @ddb2212c5, merged to main): Engine primitive fix: finish_temp_summon records summons.temp before place_creature, so the spawn-time Reset already sees ctx.summoner(), as upstream SetSpawnerGuid runs before AIM_Initialize. This fixes Skeram's is_image and also Jeklik's Bat Riders. The summoner()/owner() docs are updated. Commit 1f692402. Test: world-core world::tests::a_summons_first_reset_already_knows_its_summoner; content kalimdor::temple_of_ahnqiraj::tests::a_summoned_skeram_is_an_image_from_its_first_reset (RED before, GREEN after).

## F9: [Blackwing Lair] Nefarian's Speed Burst (+100% run speed, permanent) is never removed [severity: major]
- Lead id: `BWL-03`
- Difference: Upstream casts Speed Burst 25184 for the fly-in and removes it in HandleAttackStart. Rust casts it in reset() and never removes it. 25184 is aura 31 MOD_INCREASE_SPEED, bp 99 (+100%), durationindex 21 (permanent). Nefarian fights the whole encounter at double run speed.
- C++: boss_nefarian.cpp JustRespawned (cast 25184) and HandleAttackStart (RemoveAurasDueToSpell(SPELL_SPEED_BURST))
- Rust: crates/content/src/eastern_kingdoms/blackwing_lair.rs:1131 const, :1240 cast_triggered in reset; there is no remove_aura(SPELL_SPEED_BURST) in the file (the only remove_aura is :773 for Vael)
- Example: After Bellowing Roar fears the raid, or when the tank repositions, Nefarian chases at about 2x speed. C++: normal 2.14 run speed once he has landed.
- Reachability: Every Nefarian spawn (spell_template 25184: effect 6 / aura 31 / bp 99 / duration 21). It is reachable once BWL-01 and BWL-02 are fixed.
- Refutation attempt: Checked whether evade or combat start strips 25184 generically: there is no such path, and its attributes do not mark it as removed on combat. No BURNDOWN row mentions 25184 or Speed Burst.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit 9fe385b7, from the earlier session and green at this HEAD: Nefarian loses Speed Burst 25184 when he engages. Test: content blackwing_lair::tests::nefarian_sheds_speed_burst_when_he_engages.

## F10: [Blackwing Lair] Chromaggus' Brood Affliction (23173) and Elemental Shield (22276) DUMMY arms are unported: no afflictions, no Chromatic Mutation, no resistance shift [severity: major]
- Lead id: `BWL-05`
- Difference: Both spells are single DUMMY effects whose whole behaviour is a C++ EffectDummy arm. 23173 picks one of the 5 afflictions (23153/23154/23155/23170/23169) and applies it to 15 threat-list players. A player carrying all five gets Chromatic Mutation (23174/23175/23177). 22276 removes the current 22277-22281 shield and applies a random new one, which is the weakness rotation. Rust casts both on timers (7 s and 45 s) and both fall through as unscripted dummies. The Rust comments call them 'a dummy whose script is an upstream TODO', but upstream implements both. Only the targeting carries a TODO note.
- C++: SpellEffects.cpp:937-990 (case 23173), :820-830 (case 22276); boss_chromaggus.cpp ExecuteAction BROOD_AFFLICTION / ELEMENTAL_SHIELD
- Rust: crates/content/src/eastern_kingdoms/blackwing_lair.rs:443-450 (consts and stale comments), :562 cast 22276, :586 cast 23173; crates/world-core/src/world.rs:35410-35441 fallthrough. rg finds no 23173/23153/23174/22277 handling in world-core or content.
- Example: Chromaggus, 7 s into the pull. C++: 15 raiders get, for example, Brood Affliction: Bronze (a stun), and every 45 s his vulnerable school changes. Rust: no debuffs ever land, Chromatic Mutation can never happen, and his resistances never rotate.
- Reachability: Every Chromaggus pull, every 7 s and every 45 s. spell_template 23173: effect1=3; 22276: effect1=3. No dbscripts_on_spell rows.
- Refutation attempt: Checked F16 (DEEP_W2): it lists 22282 Brood Power and Hourglass Sand 23645, which removes Bronze affliction, but not 23173 or 22276. No BURNDOWN row mentions Chromaggus, 23173 or 22276. There are no lib.rs spell-script bindings for either id.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: Already fixed before batch 5 (by 100df29a), re-verified at 581504e9 by the batch 5 agent: Already fixed before this batch, in commit 100df29a, an ancestor of 581504e9. crates/world-core/src/world/generic_effects.rs:389 has `22276 => self.reroll_self_buff(caster, [22277..22281])` and :444 has `23173 => self.brood_affliction(caster)` (afflictions plus Chromatic Mutation). No code changed.

## F11: [Blackwing Lair] Razorgore egg-room defenders spawn idle: no zone combat, and they keep loot and corpses [severity: major]
- Lead id: `BWL-06`
- Difference: Upstream's OnCreatureRespawn runs from AIM_Initialize for every creature, summons included. For anything spawned by a Monster Generator it calls SetNoLoot(true), SetCorpseDelay(5) and SetInCombatWithZone(). The legionnaire, mage and dragonspawn arm also calls SetInCombatWithZone. Every wave therefore charges the raid. Rust's InstanceBlackwingLair has no on_creature_respawn, and spawn_defenders pushes SummonCreatureAt with no summoner and no engage. The defenders' EventAI (12416/12420/12422) has no zone-combat action. Waves stand at the eight generator points (up to about 60 yd from Razorgore) until a player walks into aggro range.
- C++: blackwing_lair.cpp OnCreatureRespawn (spawner == NPC_MONSTER_GENERATOR → SetNoLoot, SetCorpseDelay(5), SetInCombatWithZone; defender entries → SetInCombatWithZone); Creature.cpp:880-890 AIM_Initialize → OnCreatureRespawn
- Rust: crates/content/src/eastern_kingdoms/blackwing_lair.rs:2042-2073 spawn_defenders (MapEffect::SummonCreatureAt despawn_ms 0); MapScript impl :2220-2602 has no on_creature_respawn; on_creature_create :2341-2372 only counts. crates/world-core/src/world.rs:76790-76801 SummonCreatureAt → TempSpawn::dead, no summoner, no engage.
- Example: Grethok dies 40 s after the pull and the first wave of 4 spawns at, for example, (-7659.8, -1043.8). C++: they run at the raid and pressure whoever controls the orb. Rust: they stand at the generator, and the egg phase loses its pressure. Killed defenders also stay lootable and leave corpses.
- Reachability: Every Razorgore attempt, 4 defenders every 15 s. creature_ai_scripts for 12416/12420/12422 carry only cast events, no zone combat. 8 generator spawns (4690005-4690012).
- Refutation attempt: Searched blackwing_lair.rs for set_in_combat_with_zone, SetSpawnGroupInCombat and EngageCreature: no defender use. finish_temp_summon only attacks when an `attack` target is passed, and SummonCreatureAt passes none. RA-1, RA-2 and RA-17 (FIXED) cover the event start, egg accounting and the success evade, not wave engagement.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit 219fc9bc: the Monster Generator defenders enter zone combat, drop no loot and leave corpses for only 5 s. Test: world-core a_zone_combatant_summon_charges_the_raid_and_leaves_no_loot (+ BWL egg-event test).

## F12: [Blackwing Lair] Orb of Domination bypasses Possess 19832: no 90 s control limit, no Mind Exhaustion, no possess visual (event 8302 unbound) [severity: major]
- Lead id: `BWL-07`
- Difference: Upstream's orb is GOOBER 177808 with data10=19869 (Dragon Orb). Its dummy casts Possess 19832 unless the user has Mind Exhaustion 23958. 19832 runs for 90 s (durationindex 23) and its effect2 SEND_EVENT 8302 starts a dbscript: the possess visual on the orb trigger, then after 90 s visual removal and Mind Exhaustion on the player. The PossessRazorgore aura script applies Mind Exhaustion and the Dragon Orb shrink. Rust's OrbOfDomination::on_use calls possess_with_bar directly, an indefinite charm through take_charm_of. It never casts 19869 or 19832, has no 90 s expiry and no Mind Exhaustion lockout, and nothing is registered for scripted_event_id 8302 'event_razorgore_possess'.
- C++: boss_razorgore.cpp PossessRazorgore (Mind Exhaustion + Dragon Orb), ProcessEventIdRazorgorePossess (8302); SpellEffects.cpp:771-776 (case 19869: cast 19832 unless HasAura 23958); DB dbscripts_on_event 8302 (90000 ms: remove 23014, cast 23958)
- Rust: crates/content/src/eastern_kingdoms/blackwing_lair.rs:1736-1750 (OrbOfDomination → ctx.possess_with_bar(razorgore, bar)); crates/world-core/src/world.rs:2769-2772 (take_charm_of, no duration). rg finds no 19832/19869/23958/23014/8302 in content or world-core.
- Example: A raider clicks the orb. C++: they control Razorgore for 90 s, are then exhausted for 60 s, and another raider must take the orb. Rust: one raider can hold Razorgore indefinitely and re-take him at once, so the controller-rotation mechanic is gone.
- Reachability: Every Razorgore attempt. DB: gameobject_template 177808 data10=19869. spell_template 19832 effects (6, 61 → misc 8302, 6), durationindex 23. scripted_event_id 8302 = event_razorgore_possess.
- Refutation attempt: Checked lib.rs event bindings: 8446-8455 and 8520-8529 are bound, 8302 is not. dbscripts_on_event 8302 exists, but the Rust path never fires SEND_EVENT because 19832 is never cast. No BURNDOWN row mentions Mind Exhaustion or 23958.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit d94248ce. The orb no longer seizes Razorgore by hand. Once Grethok is dead, the GOOBER casts its own data10 spell, Dragon Orb 19869. Its dummy casts Possess 19832, which brings the 90 s limit and SEND_EVENT 8302. New: the PossessRazorgore aura script (Mind Exhaustion and the Dragon Orb shrink on apply; the visual and the shrink removed on remove), and event_razorgore_possess (8302), where the orb trigger casts the visual and the event is consumed as upstream does. Razorgore drops the visual on aggro and on release. His Calm Dragonkin and Destroy Egg possess bar is now named per life through ScriptCtx::set_charmed_spells. Removed the EventCtx::possess and possess_with_bar bypass. The report-#92 engine test was rewritten to walk the real chain (goober, 19869, 19832 script target, MOD_POSSESS, SMSG_PET_SPELLS). Mutation check: removing the charmed_spell_bar arm makes both bar tests fail. Test: content blackwing_lair::tests::{the_orb_of_domination_hands_razorgore_over_through_dragon_orb, possess_razorgore_exhausts_its_caster_and_shrinks_him_while_it_lasts, razorgore_drops_the_possess_visual_on_aggro_and_on_release}; world-core clicking_the_orb_of_domination_hands_the_raider_razorgores_bar (rewritten), generic_effects_tests::dragon_orb_possesses_only_for_a_rested_player.

## F13: [Molten Core] Gate of Shazzrah (23138) does nothing: Shazzrah never blinks, never wipes threat and never casts his follow-up Arcane Explosion [severity: major]
- Lead id: `MC-02`
- Difference: Spell 23138 is a single DUMMY effect (effect1=3, A=22/B=15). Its C++ EffectDummy arm picks a random player in the area and makes that player cast 23139 on Shazzrah, which teleports him to the player. It then sends AI_EVENT_CUSTOM_A, which makes the boss DoResetThreat and cast Arcane Explosion. Rust casts 23138 every 45 s. The engine has no 23138 arm, no spell script and no dbscripts_on_spell row, so the cast hits the unscripted-dummy fallthrough. The ShazzrahAi comment says 'the Gate teleport itself is cast'. That is wrong: the teleport only exists inside the dummy arm.
- C++: SpellEffects.cpp:910-935 (case 23138); boss_shazzrah.cpp ReceiveAIEvent(AI_EVENT_CUSTOM_A) → DoResetThreat + SPELL_ARCANE_EXPLOSION; Gate action ResetCombatAction 45000
- Rust: crates/content/src/eastern_kingdoms/molten_core.rs:601 (SPELL_GATE_OF_SHAZZRAH), :680 ctx.cast(me, 23138); crates/world-core/src/world.rs:35410-35441 dummy fallthrough ('dummy spell effect not scripted'); rg finds 23_138/23138/23139 nowhere else in world-core or content
- Example: Shazzrah, 30 s into the fight. C++: he blinks onto a random raider, his threat table is wiped and he casts Arcane Explosion at once, which is the signature mechanic that scatters the tanks. Rust: the cast goes off visually and nothing happens. He stays on the main tank with his threat table intact.
- Reachability: Every Shazzrah pull, first at 30 s and then every 45 s. spell_template 23138: effect1=3, effect2=0, effect3=0. dbscripts_on_spell has no row for 23138 or 23139.
- Refutation attempt: Checked the DEEP_W2 F16 list of raid dummy arms: it names Inferno, Lava Bomb, Lava Burst, Arcane Vacuum and others, but not 23138. No BURNDOWN row mentions Shazzrah or 23138. Checked lib.rs spell-script and aura-script bindings and world.rs dummy match arms: no 23138. dispatch_spell_effect finds no native script, and can_spell_effect_start_dbscript/start_dbscript finds no row.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: Already fixed before batch 5 (by bcddb13d), re-verified at 581504e9 by the batch 5 agent: Already fixed before this batch, in commit bcddb13d (an ancestor of 581504e9), then carried through 100df29a. crates/content/src/lib.rs:992 binds `23_138 => eastern_kingdoms::molten_core::GateOfShazzrah`, which does the random-player 23139 teleport, the threat reset and Arcane Explosion, with a test at molten_core.rs:~2617. No code changed.

## F14: [Molten Core] Majordomo's defeat teleport (19484) is a no-op, so he never leaves the fight spot for Ragnaros' lair [severity: major]
- Lead id: `MC-03`
- Difference: Speech stage 4 casts 19484 'Majordomo Teleport Visual'. That spell is a pure DUMMY (effect1=3). Its C++ arm sets the gossip flag and casts 19527 'Majordomo Teleport', whose spell_target_position is map 409 (848.9, -812.9, -229.6), the lair. Rust has no 19484 arm or script, so Majordomo stays in his room at (758, -1176). The raid has to talk to him there. Ragnaros is then summoned about 355 yd away, and all of the arrival dialogue is spoken from the wrong room. Stage 11's MovePoint toward the lava (830.96, -814.71) is also missing. Upstream issues that move right after the summon cast.
- C++: boss_majordomo_executus.cpp HandleOutro case 4 (DoCastSpellIfCan(SPELL_TELEPORT_SELF)) and case 11 (MovePoint(1, 830.9636, -814.7055, -228.9733)); SpellEffects.cpp:744-751 (case 19484 → SetFlag GOSSIP + CastSpell 19527)
- Rust: crates/content/src/eastern_kingdoms/molten_core.rs:1281 const 19_484, :1423 stage 4 cast_triggered(me, 19484); stage 11 casts SPELL_SUMMON_RAGNAROS with no move. crates/world-core/src/world.rs:35410-35441 fallthrough. rg finds no 19484/19527 handling in world-core.
- Example: The raid kills all eight Flamewakers and Majordomo submits and gives his three defeat lines. C++: he teleports to the lair and the raid talks to him beside the lava. Rust: he stays in the rune room. The gossip summons Ragnaros at (838, -831, -232), far out of sight. Ragnaros's Elemental Fire is cast on a Majordomo about 355 yd away, and the raid is zone-pulled from the wrong room.
- Reachability: Every Majordomo kill. spell_template 19484: effect1=3, target 1. spell_target_position 19527 = map 409 lair coords. No dbscripts_on_spell row. A reload re-summons him at MAJORDOMO_LAIR (try_spawn_majordomo), but within the session he never moves.
- Refutation attempt: Checked whether Rust relocates him another way. Stage 5 only despawns summons, there is no teleport_self or move verb in handle_outro, and on_player_enter re-summons only when majordomo_summoned is false. Checked F16's list: 19484 is not named. Elemental Fire 19773 is target 38. resolve_script_near_caster falls back to the explicit target when nothing is within range, so the kill still lands and the encounter can be finished. That is why this is major and not critical.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit 67626adc: after his defeat Majordomo walks from the fight spot to Ragnaros' lair. Test: content molten_core::tests::majordomo_walks_to_the_lava_as_he_summons_ragnaros.

## F15: [Naxxramas] Bosses whose script re-implements the creature_spell_list rotation cast every ability twice (script + spell-list runner) [severity: major]
- Lead id: `NAXX-02`
- Difference: ADR 0009's spell-list runner fires for every in-combat creature with spelllist != 0 that is not in a combat-script sequence. Several Naxxramas scripts also cast the same list spells on their own timers, so each ability fires on two independent clocks. Affected: Heigan, Gluth, Sapphiron (ground phase), Thaddius, Stalagg, Feugen, Gothik (ground phase) and Kel'Thuzad phase 2, plus the Four Horsemen (see NAXX-15). Upstream these bosses drive the rotation only through the spell list. Gluth's GLUTH_MORTAL_WOUND/DECIMATE/ENRAGE/ROAR/BERSERK combat actions are vestigial, because ExecuteAction only handles GLUTH_CHOW_DELAY.
- C++: boss_gluth.cpp:65-150: ExecuteAction handles only GLUTH_CHOW_DELAY, so the rotation comes from list 1593201. boss_heigan.cpp: no Fever or Mana Burn actions; list 1593601. boss_sapphiron.cpp:91-170: SPELLSET_GROUND 1598901, with no cleave, tail or drain timers. boss_thaddius.cpp:85-130: no rotation actions; list 1592801 (Polarity Shift, Chain Lightning, Ball Lightning, Berserk). boss_four_horsemen.cpp:138-175: SetSpellList only. boss_kelthuzad.cpp:434-450: only the PHASE_GUARDIANS action; list 1599001.
- Rust: crates/world-core/src/world.rs:61139-61236 tick_spell_lists: users = melee.state keys, filtered on !combat_ai.is_scripted and spell_list_id != 0. There is no exemption for creatures with a CreatureScript. The scripts still cast the same spells: HeiganAi::update naxxramas.rs:4073-4110 (29998, 29310); GluthAi::update :1273-1390 (25646, 28371, 29685, 26662, plus its own decimate); SapphironAi::update :1653-1752 (19983, 15847, 28542, 28560); ThaddiusAi::update :1983-2030 (28167, 28299, 28089, 27680); AddCommon::update :2188-2265 (28125, 28134/28135); GothikAi::update :3012-3070 (29317); KelthuzadAi::combat_abilities :3481-3537 (28478, 28479, 28408, 27819, 27810, 27808). None of these scripts calls set_combat_script(true) in the phase where it casts. Sapphiron, Thaddius and Gothik clear it explicitly.
- Example: Thaddius phase 2. List 1592801 casts Polarity Shift (28089) at 15 s, then every 30 s. ThaddiusAi casts it on its own polarity_ms (15 s, then 30 s). Two Polarity Shifts reshuffle charges per 30-second window. Heigan: Decrepit Fever comes from list (21 s repeat) and from the script (20-25 s), and Mana Burn from list (10 s) and script (10-15 s). None of these spells has a recovery time to suppress the second cast (spell_template recoverytime/categoryrecoverytime are 0 for 29998, 29310, 28089, 28167, 28542, 28832-28835 and 28125).
- Reachability: Every pull of the affected bosses. DB: creature_template spelllist is non-zero for 15936, 15932, 15989, 15928, 15929, 15930, 16060, 15990 and 16062-16065. creature_spell_list rows for those ids contain exactly the spells the scripts also cast.
- Refutation attempt: Looked for an opt-out: grepped scripts.rs and world.rs for any rotation-ownership flag (none). set_spell_list is only used by Patchwerk and Loatheb. tick_spell_lists' only exclusion is combat_ai.is_scripted, which these scripts clear in their combat phases (Thaddius on_notify, Sapphiron land(), Gothik enter_ground_phase). ADR 0009 says the script 'keeps owning its special mechanics'. It does not sanction re-implementing the list. Checked whether cast state would prevent the double: ctx.cast fails only while a cast is pending, so the two clocks serialise but both fire. BURNDOWN DEEP_W2 F101 covers spell-list target selection, not duplication.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commit 961496a5. The scripts no longer cast their spell-list abilities on their own timers. Decimate 28374 plus its SEND_EVENT 10495 and Magnetic Pull 28338/28339 are now ported as list-spell scripts. Gluth's Frenzy emote and KT's lines moved to on_spell_cast. Red was confirmed by a mutation that re-adds a scripted Fever cast. Test: encounter_tests::{heigan,gluth,thaddius,gothik,kelthuzad}_leave*_to_*_spell_list(s), sapphiron_leaves_his_ground_rotation_to_his_spell_list, stalagg_and_feugen_leave_their_rotations_to_their_spell_lists, decimate_floors_a_raider_at_five_percent, decimates_event_marches_the_zombie_chow_onto_gluth, magnetic_pull_drags_the_casters_tank_to_the_struck_add.

## F16: [Naxxramas] Kel'Thuzad's phase-1 adds and phase-3 Guardians of Icecrown never spawn: spell_trigger_KT_add (28415/28416/28417/28455) is unbound [severity: major]
- Lead id: `NAXX-03`
- Difference: KT's summon periodics (29410, 29391, 28425 and the others, plus 28453) trigger 28415, 28416, 28417 and 28455. These are SCRIPT_EFFECT (77) spells whose only behaviour is upstream's TriggerKTAdd: the script-targeted alcove trigger or Invisible Man casts the summon (28421 Soldier, Abomination, Soul Weaver, or 28454 Guardian). Rust has no binding for any of them, so the effect does nothing. Phase 1 is five minutes of empty channelling, and phase 3 sends no Guardians.
- C++: boss_kelthuzad.cpp:530-550 TriggerKTAdd::OnEffectExecute: unitTarget->CastSpell(nullptr, SPELL_SUMMON_TYPE_A/B/C/D, ...). Registered as spell_trigger_KT_add at :649. sql/scriptdev2/spell.sql binds 28415, 28416, 28417 and 28455.
- Rust: KelthuzadAi::update_summoning (naxxramas.rs:3439-3458) correctly casts the periodic auras, and HandleLichKingAnswer's 28453 is cast at :3636. Neither content/src/lib.rs nor world-core has any binding for 28415, 28416, 28417 or 28455 (no id key, and no 'spell_trigger_KT_add' name entry; grep -i 'trigger_kt_add' returns nothing). The vanilla.spell_scripts rows exist, but the name resolves to no script. The EffectScriptEffect fallback (world.rs:35835-35960) only handles hard-coded ids and dbscripts_on_spell, which has no rows for these ids.
- Example: The raid crosses areatrigger 4112. KT channels, and the ticks reach 7 s, at which point Rust casts 29410 on KT. Every 5 s its periodic triggers 28415 on the alcove trigger, and nothing is summoned. No Soldiers, Abominations or Soul Weavers ever appear. At 5m25s KT engages alone. Below 40% he yells for aid and 28453 ticks 28455 every 10 s, but no Guardian of Icecrown arrives. The instance's window-opening hook keyed on NPC_GUARDIAN (naxxramas.rs on_creature_create) never fires either.
- Reachability: Every Kel'Thuzad attempt. DB: spell_template 29410 and the others are aura 23 with effecttriggerspell 28415/28416/28417; 28453 triggers 28455. All four are effect 77. spell_script_target 28415-28417 is type 5 / 5330001 and 28455 is 1 / 17286.
- Refutation attempt: Searched every crate for 28415, 28_415, 28421, 28454 and 16427/16428/16429, and found no summon path. lib.rs:720-728 deliberately leaves only events 10536 and 10537 unbound, not these spells. No test in naxxramas.rs asserts that an add spawns; the KT tests cover only the trigger, door and window state. Not in BURNDOWN, M4I_AUDIT or DIVERGENCE_REGISTER.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commits a25548e2 (engine) and 961496a5. TriggerKtAdd is bound to 28415-28417 and 28455. The trigger casts the summon on KT's behalf, so his JustSummoned hears it. Test: encounter_tests::kelthuzads_alcove_trigger_raises_his_soldier_on_his_behalf, a_guardian_of_icecrown_raised_for_kelthuzad_pulls_the_zone.

## F17: [Naxxramas] Kel'Thuzad's alcove intro packs (ticks 4/9/12) and their 5m10s despawn are not ported [severity: major]
- Lead id: `NAXX-04`
- Difference: Upstream, at channel ticks 4, 9 and 12, KT summons 9 Soldiers of the Frozen Wastes, 3 Unstoppable Abominations and 1 Soul Weaver around each KEL_THUZAD_WORLD_TRIGGERS_ADDS trigger. They are REACT_PASSIVE, wander with MoveRandomAroundPoint, cannot call for help, and are despawned at tick 310 unless engaged. Rust channel_tick only advances the periodic schedule, so the alcoves are empty.
- C++: boss_kelthuzad.cpp:213-232 SpellHit tick switch: case 4 SummonIntroCreatures(NPC_SOLDIER_FROZEN, 9), case 9 (NPC_UNSTOPPABLE_ABOM, 3), case 12 (NPC_SOUL_WEAVER, 1), case MAX_SUMMON_TICKS DespawnIntroCreatures. :300-330 SummonIntroCreatures. :352-362 JustSummoned (SetCanCallForAssistance(false) + MoveRandomAroundPoint).
- Rust: naxxramas.rs:3397-3420 KelthuzadAi::channel_tick: KT_AGGRO_TICK speech, KT_MAX_CHANNEL_TICKS start_combat, otherwise update_summoning. There is no tick-4/9/12 arm and no intro list, and on_summoned (:3650) just start_attacks the victim.
- Example: A raid enters KT's chamber. Upstream, each alcove fills with a passive pack the raid must avoid pulling. In Rust the alcoves stay empty.
- Reachability: Every KT attempt.
- Refutation attempt: Read the whole of KelthuzadAi (naxxramas.rs:3276-3660). The schedule constants mirror only the soldier/abomination/weaver periodic timelines. Checked whether the creature table spawns these packs statically in map 533: creature_template ids 16427, 16428 and 16429 have no grep hits in content, and there is no static spawn handling in the instance. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commit 961496a5. Intro packs spawn at ticks 4/9/12 per alcove: passive, wandering, and unable to call for assistance. DespawnIntroCreatures runs at 5m10s and on evade. Test: encounter_tests::kelthuzads_alcoves_fill_with_intro_packs_that_leave_at_five_minutes_ten.

## F18: [Naxxramas] Sapphiron's Blizzard never spawns: 28560 (spell_sapphiron_blizzard) is unbound [severity: major]
- Lead id: `NAXX-05`
- Difference: 28560 is a SCRIPT_EFFECT whose only behaviour is upstream's SummonBlizzard: the struck raider casts 28561, which summons NPC 16474. Rust casts 28560 from the script and the list also casts it, but no script handles it, so no Blizzard add is ever summoned. SapphironAi::on_summoned's NPC_BLIZZARD arm is dead code.
- C++: boss_sapphiron.cpp:288-296 SummonBlizzard::OnEffectExecute → unitTarget->CastSpell(unitTarget, SPELL_SUMMON_BLIZZARD 28561, ..., caster guid). Registered at :343. spell.sql (28560,'spell_sapphiron_blizzard').
- Rust: naxxramas.rs:1742-1752: `ctx.cast(target, SPELL_SUMMON_BLIZZARD_INIT)`. lib.rs has no 28560 id key and no 'spell_sapphiron_blizzard' name entry. vanilla.spell_scripts row 28560 → spell_sapphiron_blizzard resolves to nothing. grep for 28561 or 28_561 across crates finds nothing.
- Example: Sapphiron ground phase: every 20-25 s (and on the list's 10-30 s clock) a random raider is 'hit' by Summon Blizzard and nothing appears. The roaming frost-damage storm is absent from the whole fight.
- Reachability: Every Sapphiron ground phase. DB: 28560 effect1=77, target A=22. 28561 effect 41 SUMMON_WILD misc 16474.
- Refutation attempt: Checked dbscripts_on_spell for 28560 (no rows) and the EffectScriptEffect id arms (world.rs:35835-35960, no 28560). Checked whether on_summoned could be reached any other way: only a 16474 summon would reach it, and nothing produces one. Not in BURNDOWN; DEEP_W2 F34 covers only the 28522 icebolt aura.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commit 961496a5. SummonBlizzard is bound to 28560. The struck raider casts 28561 on Sapphiron's behalf, and his on_summoned sends the Blizzard after a raider. Test: encounter_tests::summon_blizzard_calls_the_blizzard_down_for_sapphiron.

## F19: [Naxxramas] Sapphiron's air phase fires Frost Breath instantly with the 5th icebolt; upstream casts 6 icebolts then a 7-second breath and lands 12 s later [severity: major]
- Lead id: `NAXX-06`
- Difference: Rust casts Frost Breath (28524) with cast_triggered, which runs execute_cast immediately, bypassing its 7000 ms cast time (castingtimeindex 32). It does this on the same tick as the 5th Icebolt, then lands 3 s later. Upstream drives the air phase through SPELLSET_AIR: Icebolt init 28526 every 3 s. The IceBolt script casts a 6th icebolt on the tick where m_iceboltCount >= 5, then starts the non-instant Frost Breath (only GCD and cooldown are ignored) and schedules the landing 10 s + 2 s later. The 5th encased raider is breathed on before 28522's first 1 s tick can grant frost immunity, and the raid gets no 7-second window to hide behind the blocks. The Wing Buffet summon and despawn (29329/29330) at lift-off is also missing.
- C++: boss_sapphiron.cpp:150-165 MovementInform (Wing Buffet 29329 + 29330, hover, SetSpellList(SPELLSET_AIR)). :250-272 IceBolt::OnEffectExecute (casts SPELL_ICEBOLT; at count >= 5 casts 30101 and 28524 with TRIGGERED_IGNORE_COOLDOWNS | TRIGGERED_IGNORE_GCD, so the cast time is kept; ResetCombatAction(SAPPHIRON_LANDING_PHASE, 10s)). :168-172 landing → GROUND_PHASE after 2 s. List 1598902: 28526 initial 2000, repeat 3000.
- Rust: naxxramas.rs:1665-1700: SAPPH_ICEBOLT_MS 2000, SAPPH_ICEBOLT_COUNT 5. `if self.icebolts_cast >= SAPPH_ICEBOLT_COUNT { ctx.cast_triggered(me, SPELL_FROST_BREATH); ... self.landing_ms = Some(SAPPH_BREATH_DELAY_MS /*3000*/) }`. world.rs:4261 cast_triggered = cast_state::execute_cast (instant). lift_off (:1601-1613) does no wing buffet.
- Example: Air phase: icebolts land at 2, 4, 6, 8 and 10 s. On the 10 s tick the 5th raider is encased and Frost Breath resolves the same instant. That raider has no 31800 immunity yet (granted on the aura's first 1 s tick) and is stunned, so the breath kills them. The rest of the raid must already be in a block's shadow at 10 s. Upstream: icebolts at about 2, 5, 8, 11, 14 and 17 s, the breath resolves at about 24 s, and Sapphiron lands at about 29 s.
- Reachability: Every Sapphiron air phase (every 46 s while above 10%). SpellCastTimes.dbc id 32 = 7000 ms. spell_template 28524 castingtimeindex 32.
- Refutation attempt: Confirmed cast_triggered's implementation at world.rs:4261-4263 (execute_cast, the triggered path), and read the DBC cast time directly (SpellCastTimes.dbc row 32 = 7000). RC-15 (FIXED) covers the ice-block shelter itself. DEEP_W2 F34 (OPEN) covers 28522's zero-trigger aura not ticking, which is separate from the timing. No M4I or divergence entry.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commit 961496a5. The air phase now runs on SPELLSET_AIR. He flies to the lift-off point and summons the Wing Buffet with its despawn aura. The 28526 IceBolt script drives the encasements, and the sixth icebolt starts the 7 s Frost Breath with its cast time kept, then switches him to SPELLSET_NULL. He lands 10 s later and is back on the ground list 2 s after that. The test from the earlier session stepped 11999 ms in one update, which the per-tick timers cannot resolve; it now ticks every 500 ms. Test: encounter_tests::sapphirons_sixth_icebolt_starts_a_seven_second_breath_and_he_lands_twelve_seconds_on, the_air_list_icebolt_drives_sapphirons_air_phase.

## F20: [Naxxramas] Heigan's Teleport Trigger (29499) does nothing: spell_teleport_trigger is unbound, so no raider is ever ported out [severity: major]
- Lead id: `NAXX-07`
- Difference: Heigan's spell list casts 29499 every 35-45 s. Upstream's TeleportTrigger caps it at 3 targets, and each struck player casts 29273 (teleport to 2905.63,-3769.96). Rust has no binding for 29499 (a SCRIPT_EFFECT), so the cast is inert.
- C++: boss_heigan.cpp:290-306 TeleportTrigger: SetMaxAffectedTargets(3), target->CastSpell(target, SPELL_TELEPORT_PLAYERS 29273, TRIGGERED_OLD_TRIGGERED). Registered :322. spell.sql (29499,'spell_teleport_trigger').
- Rust: No 29499 or 29_499 anywhere in crates (grep). lib.rs has no id or name binding. HeiganAi (naxxramas.rs:3979-4112) does not cast or handle 29273.
- Example: Heigan ground phase: at 35-45 s the list casts Teleport Trigger and nobody moves. Upstream, three raiders are teleported to the far corner of the eruption floor every cycle.
- Reachability: Every Heigan pull. creature_spell_list 1593601 row 29499 (35000-45000). spell_template 29499 effect1 77, A=22 B=15. spell_target_position 29273 = (533, 2905.63, -3769.96, 273.62).
- Refutation attempt: Checked dbscripts_on_spell (no rows for 29499) and the EffectScriptEffect id arms (none). Not covered by DEEP_W2 F28 (eruption trap) or F34 (plague-wave aura). Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commits a25548e2 and 961496a5. TeleportTrigger is bound to 29499 and capped at 3 targets through OnInit's SetMaxAffectedTargets. Each struck raider casts 29273. Test: encounter_tests::heigans_teleport_trigger_ports_three_raiders.

## F21: [Naxxramas] Anub'Rekhan's Crypt Guards are never put in combat: JustSummoned → SetInCombatWithZone is missing [severity: major]
- Lead id: `NAXX-08`
- Difference: Upstream boss_anubrekhanAI::JustSummoned calls SetInCombatWithZone on every summon. The Crypt Guard (16573), summoned by 29508 3 s after each Locust Swarm at the fixed spell_target_position (3333.5,-3475.9), therefore charges the raid. AnubrekhanAi has no on_summoned. The SUMMON_WILD path gives the summon no attack target, so the guard stands at the tunnel mouth until someone walks into its aggro radius.
- C++: boss_anubrekhan.cpp:107-110 `void JustSummoned(Creature* summoned) override { summoned->SetInCombatWithZone(); }`.
- Rust: naxxramas.rs:363-444 impl CreatureScript for AnubrekhanAi has no on_summoned. world.rs:47782-47852 summon_wild_creature → temp_summon_creature(..., attack=None). The engine fires on_summoned (world.rs:51515-51519), but Anub's script ignores it. Noth, Maexxna and KT all implement the equivalent (naxxramas.rs:849, 951, 3650).
- Example: Anub casts Locust Swarm. 3 s later a Crypt Guard appears about 60 yd east of him at (3333.5,-3475.9,287.1) and idles while the raid kites Anub around the room. Upstream it engages immediately.
- Reachability: Every Locust Swarm (list 1595601, 80-120 s). spell_template 29508 effect 41 misc 16573, target 17. spell_target_position 29508. Crypt Guard 16573 is EventAI with only combat-phase rows (no spawn or aggro-zone row).
- Refutation attempt: Checked whether finish_temp_summon or the SUMMON_WILD handler puts summons in combat (no combat or zone logic in world.rs:51267-51460). Checked the Crypt Guard's creature_ai_scripts for a spawn-time zone pull (none). Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commit 961496a5. AnubrekhanAi::on_summoned now calls SetInCombatWithZone on every summon. Test: encounter_tests::anubrekhans_crypt_guard_comes_in_fighting.

## F22: [Naxxramas] Corpse Scarabs never appear: the 29104 death arm and spell_summon_corpse_scarabs (28961) are both missing [severity: major]
- Lead id: `NAXX-09`
- Difference: Anub's aura 29103 periodically applies 29104 to raiders. Upstream's SpellAuras dummy arm makes a player whose 29104 is removed by death cast 29105 (10 Corpse Scarabs). Anub's list casts 28961 every 5 s on dead Crypt Guards (spell_script_target type 2), and upstream's SummonCorpseScarabs makes the corpse cast 28864 (scarabs) and despawn in 2 s. Rust has neither the 29104 death arm nor a 28961 script, so neither scarab source ever fires.
- C++: SpellAuras.cpp:1429-1434 `case 29104: if (m_removeMode == AURA_REMOVE_BY_DEATH && target is player) target->CastSpell(target, 29105, ...)`. boss_anubrekhan.cpp:155-168 SummonCorpseScarabs (dead target → CastSpell 28864 + ForcedDespawn(2000)). spell.sql (28961,'spell_summon_corpse_scarabs').
- Rust: grep for 29104, 29_104, 28961, 28_961, 28864 and 29105 across crates/world-core and crates/content returns nothing (only playerbot's ENTRY_CORPSE_SCARAB focus logic). No aura-remove-by-death dummy arm, and no 28961 binding in lib.rs. vanilla.spell_scripts has no 28961 row either.
- Example: A raider dies near Anub (holding 29104) and no scarabs rise. A Crypt Guard is killed, Anub's list casts 28961 on the corpse, and nothing happens; the corpse stays.
- Reachability: Every Anub'Rekhan fight with any death or any Crypt Guard kill. creature_spell_list 1595601 row 28961 (5 s). spell_script_target 28961 → 16573 type 2 (dead).
- Refutation attempt: Searched for a generic dummy-aura remove-by-death hook carrying 29104: none. This is engine-level, but it only matters to this encounter, so it is reported here. Checked BURNDOWN for scarab, 29104 and 28961: no rows (DEEP_W2 F17 'Petrified Scarab' is unrelated).
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commit 961496a5. SummonCorpseScarabs is bound to 28961: a dead guard casts 28864 for Anub, then the corpse ForcedDespawns after 2 s. The 29104 aura script's remove-by-death arm casts 29105 on a dying player. Test: encounter_tests::a_dead_crypt_guard_raises_corpse_scarabs_for_anubrekhan, a_raider_dying_under_anubrekhans_aura_raises_corpse_scarabs.

## F23: [Naxxramas] The Living Poison stream in Patchwerk's corridor is never spawned [severity: major]
- Lead id: `NAXX-10`
- Difference: Upstream instance_naxxramas arms m_livingPoisonTimer when the Naxxramas Trigger (16082) is created. Every 5 s it summons 3 Living Poisons (16027) at livingPoisonPositions[0..2] (TEMPSPAWN_DEAD_DESPAWN), immediately sends each one with MovePoint to positions [3..5], and ForcedDespawns it after 15 s. InstanceNaxxramas has no such timer. 16027 has no DB spawn, so the corridor is empty and the ported LivingPoisonAi is unreachable.
- C++: naxxramas.cpp:226-230 OnCreatureCreate NPC_NAXXRAMAS_TRIGGER → m_livingPoisonTimer = 5000. :741-762 Update: 3 × SummonCreature(NPC_LIVING_POISON, pos[i], TEMPSPAWN_DEAD_DESPAWN) + MovePoint(0, pos[i+3]) + ForcedDespawn(15000), re-armed at 5000. naxxramas.h:246-254 positions.
- Rust: naxxramas.rs:4699-5160 InstanceNaxxramas: no 16082 or 16027 handling, and update() covers only dialogue, the KT trigger, Sapphiron and the taunt. grep for 16_082, 16082 and NPC_LIVING_POISON finds nothing. LivingPoisonAi (:3814) is bound by name only.
- Example: A raid walks from Patchwerk toward Grobbulus. Upstream, poison blobs continuously cross the corridor and explode on contact. In Rust there are none.
- Reachability: Always, for any raid in the Construct quarter. DB: creature map 533 has 1 spawn of 16082 and 0 of 16027.
- Refutation attempt: Checked whether 16027 is DB-spawned (no rows in vanilla.creature for map 533) and whether any EventAI on 16082 does the spawning (none). This is the Wave-3 pattern (d) as well: the upstream MovePoint after summon is absent too. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commits a25548e2 and 961496a5. The Naxxramas Trigger 16082 arms a 5 s timer. Each tick summons 3 Living Poisons that MovePoint across the corridor and ForcedDespawn after 15 s. Test: encounter_tests::the_corridor_trigger_streams_living_poisons_across_patchwerks_corridor.

## F24: [Naxxramas] Noth's balcony waves are chosen by wave index instead of by balcony cycle, so composition and cadence are wrong in every balcony phase [severity: major]
- Lead id: `NAXX-11`
- Difference: Upstream picks each balcony's wave type and repeat from m_phaseSub (the balcony cycle): cycle 1 is 4 champions every 30 s; cycle 2 is 4 champions + 2 guardians every 45 s; cycle 3 is 2 champions + 2 constructs + 2 guardians every 60 s. Rust keys composition and repeat on sub_wave, the wave number within the current balcony, so every balcony goes champions → champions+guardians → constructs+guardians on 30 s / 45 s timers.
- C++: boss_noth.cpp:289-316 NOTH_SUMMON else-branch: `switch (m_phaseSub) { case PHASE_SKELETON_1: DoSummonPlaguedChampions(false); Reset 30s; case PHASE_SKELETON_2: champions(false)+guardians; 45s; case PHASE_SKELETON_3: champions(true)+guardians; 60s }`.
- Rust: naxxramas.rs:769-797 summon_wave: `let third = self.sub_wave >= 2;` ... `if self.sub_wave >= 1 { guardians }` ... `self.summon_ms = match self.sub_wave { 0 => 30_000, 1 => 45_000, _ => 60_000 }`. enter_balcony (:733-753) resets sub_wave to 0 on each balcony.
- Example: First balcony (70 s): upstream sends two 4-champion waves (10 s, 40 s). Rust sends 4 champions at 10 s, then 4 champions + 2 guardians at 40 s. Second balcony (97 s): upstream sends champions + guardians at 10 s and 55 s. Rust sends 4 champions at 10 s, champions + guardians at 40 s, and constructs + guardians at 85 s. Third balcony: upstream's first wave already includes constructs; Rust's does not until 85 s.
- Reachability: Every Noth fight that reaches a balcony phase (the first at 90 s).
- Refutation attempt: Re-read upstream: m_phaseSub increments in NOTH_PHASE_BALCONY and the summon switch is on m_phaseSub. m_subWavesCount is used only for the early return. Rust's waves_alive accounting matches upstream counts, but the selection does not. Not in BURNDOWN or any divergence doc.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commit 961496a5. Wave make-up and cadence now key on balcony_cycle (m_phaseSub) instead of sub_wave. The early return fires at sub_wave == 2. Test: encounter_tests::noths_first_balcony_sends_only_champions_every_thirty_seconds.

## F25: [Naxxramas] Gothik's spectral-side adds never engage: Check Spectral/Unrelenting Side (28749/29875) is unbound [severity: major]
- Lead id: `NAXX-12`
- Difference: Every wave add's EventAI casts its side-check dummy on spawn (spectral 28749, unrelenting 29875). Upstream's CheckGothikSide then makes the add attack the closest enemy on its own side, or zone-pulls it once the gate is open. Rust binds neither spell. Unrelenting adds are covered by GothikAi::on_summoned, but spectral adds are summoned by the anchor relay, not by Gothik, and on_summoned returns early for spectral entries anyway. Spectral adds therefore stand at the skull piles until a player wanders into aggro range. Any add spawned after the gate opens also misses the zone pull.
- C++: boss_gothik.cpp:436-475 CheckGothikSide::OnEffectExecute (gate open → SetInCombatWithZone + AttackClosestEnemy; else attack the closest enemy if players are on its side). spell.sql binds 28749 and 29875.
- Rust: lib.rs has no 28749 or 29875 binding (the vanilla.spell_scripts rows exist, but the name 'spell_check_gothik_side' is not in lib.rs). naxxramas.rs:2976-2996 on_summoned: `if !matches!(entry, NPC_UNREL_TRAINEE | NPC_UNREL_DEATH_KNIGHT | NPC_UNREL_RIDER) { return; }`. GothikRelay (:3193-3230) summons spectral adds from the anchor triggers via creature_cast_triggered, so Gothik is not their summoner.
- Example: An Unrelenting Trainee dies on the living side and the relay summons a Spectral Trainee at a skull pile on the spectral side. Its spawn EventAI casts 28749 and nothing happens. It never charges the half of the raid on the spectral side, and the wave pressure on that side vanishes.
- Reachability: Every Gothik attempt once the first living add dies. creature_ai_scripts 16127/16148/16149/16150 have event 11 (spawn) casting 28749. spell_template 28749 and 29875 are effect 3 DUMMY.
- Refutation attempt: Checked open_gates_assault (:2880-2925): it covers only adds alive when the gate opens. Checked GothikSideAssault (bound): it fires only from the instance's SPECIAL arm. Checked RC-17 (FIXED): it concerns the gate-open crossing, not spawn engagement. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commit 961496a5. CheckGothikSide is bound to 28749 and 29875. Gothik's JustSummoned now calls SetInCombatWithZone only when a raider holds the left side. Upstream's loop stops at the first player on the other side; that bug is fixed here and documented, not mirrored. Test: encounter_tests::a_spectral_adds_side_check_engages_raiders_on_its_side.

## F26: [Naxxramas] Thaddius's tesla coils are inert: spell_feugen_stalagg_tesla_effect (28098/28110) is unbound, so dragging Stalagg/Feugen off their coils is never punished [severity: major]
- Lead id: `NAXX-13`
- Difference: The two Tesla Coil spawns carry passives 28097 and 28109, which tick 28098 and 28110 (dummy) every second. Upstream's FeugenStalaggTeslaEffect chains the coil to its add while the add is within 60 yd. When the add is dragged beyond 60 yd, the coil drops the chain, becomes attackable, and casts Shock (28099) on a random raider every tick. Rust binds none of 28098, 28110, 28096 or 28111, so the coils do nothing and the adds can be tanked anywhere.
- C++: boss_thaddius.cpp:488-520 FeugenStalaggTeslaEffect::OnEffectExecute (in range → chain 28096/28111 + immune; out of range → remove chain, SetImmuneToPlayer(false), CastSpell(random target, 28099)). spell.sql binds 28098, 28110, 28096 and 28111.
- Rust: No 28098, 28110, 28096, 28111 or 28099 binding in lib.rs (grep for tesla_effect or stalagg_chain returns nothing). ThaddiusAddAi / AddCommon (naxxramas.rs:2076-2310) has no coil-range logic.
- Example: A raid pulls Stalagg and Feugen together into the middle of the platform. Upstream, both coils start Shocking random raiders. In Rust nothing happens and the two adds can be AoE'd together.
- Reachability: Every Thaddius phase 1. DB: creature_addon guids 5330759 (28097) and 5330760 (28109) on the two 16218 coils. spell_template 28097/28109 are aura 23 → 28098/28110 every 1000 ms, effect 3 DUMMY.
- Refutation attempt: Checked whether the Rust Thaddius adds or the instance model coil range (no). DEEP_W2 F34 is about zero-trigger periodic auras; these have a non-zero trigger, so it does not cover this. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commit 961496a5. FeugenStalaggTeslaEffect is bound to 28098 and 28110. Within 60 yd the coil chains its add and stays immune; beyond that it drops the chain, becomes attackable, and Shocks a random attacker. Test: encounter_tests::a_tesla_coil_chains_its_add_and_shocks_the_raid_once_it_is_dragged_away.

## F27: [Naxxramas] Four Horsemen 20-minute enrage never swaps to the +1 spell list; the port halves its own cadence instead [severity: major]
- Lead id: `NAXX-14`
- Difference: Upstream's *_ENRAGE action at 20 min calls SetSpellList(SpellList + 1). Lists 1606202, 1606302, 1606402 and 1606502 recast the Mark every 1000 ms, and Zeliek's adds Holy Bolt and Condemnation. Rust only sets berserked, which halves its own script mark timer to 6 s and shortens its signature timer. The active spell list stays on the base list (marks every 12 s), so the hard enrage that wipes the raid in upstream becomes a mild speed-up. This compounds with NAXX-02, where marks are already cast by both the script and the list.
- C++: boss_four_horsemen.cpp:170-173, 237-240, 304-307, 365-373: `m_creature->SetSpellList(m_creature->GetCreatureInfo()->SpellList + 1)` on the 20 min action.
- Rust: naxxramas.rs:2652-2660 `if self.enrage_ms <= diff { self.berserked = true; }` with no set_spell_list. :2620-2627 mark_ms = HORSEMEN_MARK_MS / 2 when berserked. HorsemanAi::reset (:2582) never sets the list either.
- Example: At 20:00 into a Horsemen fight, upstream marks stack once per second per Horseman (lethal within seconds). Rust marks come every 6 s from the script plus every 12 s from the unchanged list.
- Reachability: Any Four Horsemen fight lasting 20 minutes. creature_spell_list 1606x02 mark rows repeat 1000.
- Refutation attempt: Searched naxxramas.rs for set_spell_list: only Patchwerk and Loatheb use it. No divergence entry.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commit 961496a5. At 20 minutes each Horseman switches to SpellList+1, and Reset restores the template list. Zeliek's swapped action ids upstream are fixed here and documented, not mirrored. Test: encounter_tests::the_horsemen_swap_to_their_enrage_lists_at_twenty_minutes.

## F28: [Naxxramas] Four Horsemen Marks stack at double rate (script + spell list both cast them) [severity: major]
- Lead id: `NAXX-15`
- Difference: HorsemanAi::update casts its Mark every 12 s with cast_triggered, and list 1606x01 also casts the same Mark every 12 s, starting at 20 s. Marks have no cooldown, so each Horseman applies roughly two Marks per 12 s. HorsemenMark escalates damage by stack (2→250, 3→1000, 4→3000, then 1000·n), so the corner-rotation the encounter is built around overflows twice as fast. Signatures (Void Zone, Righteous Fire, Meteor, Holy Wrath) are likewise doubled.
- C++: boss_four_horsemen.cpp:138-175: no Mark or signature action; the rotation is the list only.
- Rust: naxxramas.rs:2620-2650: `if self.mark_ms <= diff { ctx.cast_triggered(me, self.which.mark()); self.mark_ms = HORSEMEN_MARK_MS; }` plus the signature cast. world.rs:61139 tick_spell_lists also fires 28832-28835 from lists 1606201/1606301/1606401/1606501 (initial 20000, repeat 12000).
- Example: A raider tanking Korth'azz from the pull holds 1 Mark at 12 s (script), 2 at 20 s (list), 3 at 24 s and 4 at 32 s, taking 3000 damage per new Mark thereafter. Upstream reaches 2 Marks at about 32 s.
- Reachability: Every Four Horsemen pull. spell_template recoverytime and categoryrecoverytime are 0 for 28832-28835.
- Refutation attempt: Same checks as NAXX-02 (no list exemption for scripted creatures, and HorsemanAi never sets combat_script). Kept as a separate row because the stack escalation makes this the most damaging instance. BURNDOWN DEEP_W2 F18 (Korth'azz Meteor split) is a different defect.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-naxx @961496a5, merged to main): Commit 961496a5. HorsemanAi no longer casts Marks or signature spells; the 1606x01 lists alone do. Red was confirmed by a mutation that re-adds a scripted Mark cast. Test: encounter_tests::the_horsemen_leave_their_marks_and_signatures_to_their_spell_lists.

## F29: [Onyxia's Lair] Bellowing Roar never fires in phase 3 [severity: major]
- Lead id: `ONY-01`
- Difference: Upstream re-arms ONYXIA_BELLOWING_ROAR to 0 ms (fire now) when phase 3 starts. Rust stores 0 in bellowing_roar_ms on landing but gates the cast on `bellowing_roar_ms != 0`, so the timer never ticks and the phase-3 fear is never cast.
- C++: boss_onyxia.cpp HandlePhaseTransition PHASE_END: ResetCombatAction(ONYXIA_BELLOWING_ROAR, 0); ExecuteAction ONYXIA_BELLOWING_ROAR re-arms urand(15000,45000)
- Rust: crates/content/src/kalimdor/boss_onyxia.rs:253 (Landing -> `self.bellowing_roar_ms = 0`), :317-324 (`self.phase == Phase::Ground && self.bellowing_roar_ms != 0 && tick(...)`); the default is also 0 (:183) and nothing else writes it
- Example: Onyxia lands at 40%. Upstream she casts Bellowing Roar (18431, AoE fear) at once and then every 15-45 s. Rust never casts it for the rest of the fight.
- Reachability: Every Onyxia kill: phase 3 is always reached.
- Refutation attempt: grep bellowing_roar_ms: written only at :183 (0), :253 (0) and :323 (only after a cast, which can't happen). DUNGEON_AUDIT_raids_a:648 listed 'Bellowing Roar phase-3-only' as faithful, but the zero gate disables it in phase 3 too. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit 30ad00a6: in phase 3 Onyxia stays on the ground and Bellowing Roar fires. Test: content boss_onyxia::tests::phase_three_opens_with_bellowing_roar_and_stays_grounded.

## F30: [Onyxia's Lair] At liftoff Onyxia skips the flight to the north point: an air-movement hop (possibly a Deep Breath) fires on the same tick and overrides the move [severity: major]
- Lead id: `ONY-02`
- Difference: Upstream switches to PHASE_BREATH and arms ONYXIA_FIREBALL/ONYXIA_MOVEMENT (movement at 25 s) only on arriving at POINT_ID_INIT_NORTH. Rust sets Phase::Breath when the liftoff timer fires and starts the north flight. movement_ms is still 0, so air_rotation calls air_movement on the same update. That issues a new fly_to_point, which replaces the arrivals entry, so POINT_ID_INIT_NORTH is never informed.
- C++: boss_onyxia.cpp PhaseTransition PHASE_TO_LIFTOFF -> PHASE_BREATH_PRE + MovePoint(POINT_ID_INIT_NORTH); MovementInform POINT_ID_INIT_NORTH -> m_uiPhase = PHASE_BREATH + HandlePhaseTransition (ResetCombatAction(ONYXIA_MOVEMENT, 25000))
- Rust: boss_onyxia.rs:241-249 (run_phase_transition sets Phase::Breath + fly_to_point INIT_NORTH), :440-442 (transition runs at the top of update, then air_rotation the same tick), :541-543 tick(&mut self.movement_ms=0) -> air_movement; :265-296 air_movement casts the breath for point 0 or moves to point 7/1; world.rs:50854-50866 fly_to_point_inform does arrivals.insert(guid, ...), replacing the INIT_NORTH entry
- Example: Onyxia lifts off at the south entrance. 3.5 s later, instead of flying north and waiting 25 s, she rolls 0..2 at once. One time in three she emotes and casts the north-to-south Deep Breath (17086) from the south entrance with no grace period. Otherwise she flies to NW or NE. The north point is never reached, so the POINT_ID_INIT_NORTH setup never runs.
- Reachability: Every phase-2 transition.
- Refutation attempt: Checked that movement_ms is never set before Breath: the default is 0 (:178), and it is set only in POINT_ID_INIT_NORTH (:420) and air_movement. Checked that victim() stays Some during the liftoff (no threat clear in begin_liftoff). Checked that arrivals is a per-guid map, so the second fly_to_point overwrites the first. The prior audit RA-12..18 did not cover this; not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit 30ad00a6: at liftoff Onyxia flies to the north point before the air-movement and Deep Breath circuit starts. Test: content boss_onyxia::tests::liftoff_flies_north_before_the_breath_circuit_starts.

## F31: [Ruins of Ahn'Qiraj] A wipe on the Qiraji army never sets TYPE_RAJAXX to FAIL: the event cannot be restarted and the wave clock keeps running [severity: major]
- Lead id: `AQ20-02`
- Difference: Upstream, the instance's OnCreatureEvade sets TYPE_RAJAXX = FAIL whenever Rajaxx or any captain or major evades. That stops the wave timer in Update, and Andorov's gossip offers the start option again (NOT_STARTED || FAIL), which restarts the waves from wave 0. The port's InstanceRuinsOfAhnqiraj does not implement on_creature_evade, and nothing else ever writes FAIL into TYPE_RAJAXX. After a wipe the slot stays IN_PROGRESS. The 3-minute clock keeps zone-pulling the remaining waves and finally Rajaxx into the map's players, who may be running back or rezzing. andorov_gossip_rows returns None for IN_PROGRESS, so Andorov's menu is empty and the event cannot be restarted until a server restart (decode resets IN_PROGRESS) or until Rajaxx is somehow killed.
- C++: ruins_of_ahnqiraj.cpp:131-155 OnCreatureEvade: case NPC_RAJAXX / NPC_COLONEL_ZERRAN / … / NPC_CAPTAIN_QEEZ: SetData(TYPE_RAJAXX, FAIL); :291-305 Update only ticks while TYPE_RAJAXX == IN_PROGRESS; boss_rajaxx.cpp:279-292 GossipHello: start item when NOT_STARTED || FAIL, `return true` with no menu when IN_PROGRESS
- Rust: crates/content/src/kalimdor/ruins_of_ahnqiraj.rs:1849-1980 impl MapScript for InstanceRuinsOfAhnqiraj: set_data / update / on_creature_create / on_player_enter / on_creature_group_despawn / on_creature_death, with no on_creature_evade (the default at scripts.rs:1590 is empty); :1886-1896 update sends a wave whenever the slot is IN_PROGRESS; :1332-1335 andorov_gossip_rows returns None on IN_PROGRESS; the only TYPE_RAJAXX writes are IN_PROGRESS (:1491) and DONE (:1950)
- Example: The raid triggers Andorov and wipes on wave 3. The army mobs evade home, TYPE_RAJAXX stays 1 (IN_PROGRESS), and every 3 minutes SetSpawnGroupInCombat zone-pulls the next wave at whoever is in the instance. Talking to Andorov shows nothing.
- Reachability: Any wipe during the Rajaxx army event, a common AQ20 wipe point. Rajaxx (15341) and the captains have no ScriptName, and their EventAI rows (1534101-1534107, 1538501-1539xxx) contain no ACTION_T_SET_INST_DATA, so no other route sets FAIL.
- Refutation attempt: rg 'ENCOUNTER_FAIL|on_creature_evade' in ruins_of_ahnqiraj.rs: FAIL is written only for Buru, Ayamiss and Ossirian, and there is no on_creature_evade. Queried creature_ai_scripts for 15341 and 15385-15392: phase and cast actions only. RB-8 (FIXED) covered Andorov dying or re-entry, not the evade→FAIL path. Not OPEN in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit f9bd664b: a wipe on the Qiraji army sets TYPE_RAJAXX to FAIL and stops the wave clock. Test: content ruins_of_ahnqiraj::tests::an_army_wipe_fails_the_rajaxx_event_and_stops_the_waves.

## F32: [Ruins of Ahn'Qiraj] Buru casts Creeping Plague from the pull instead of only after his 20% transform [severity: major]
- Lead id: `AQ20-03`
- Difference: Upstream, BURU_CREEPING_PLAGUE is added disabled (AddCombatAction(id, true)) and only enabled by the phase-2 transition (ResetCombatAction(BURU_CREEPING_PLAGUE, 0)). The port arms it at 6 s and casts it every 6 s in both phases ('Creeping Plague runs in both phases'). Creeping Plague (20512) is a 20 s area periodic nature aura (70 per 2 s, radius index 12), so the raid takes it through the whole egg phase.
- C++: boss_buru.cpp:71-80 `AddCombatAction(BURU_CREEPING_PLAGUE, true);` (disabled); :156-175 phase-2 transition: `ResetCombatAction(BURU_CREEPING_PLAGUE, 0);`
- Rust: crates/content/src/kalimdor/ruins_of_ahnqiraj.rs:415 plague_ms: 6_000 in Default; :491-498 '// Creeping Plague runs in both phases.' `if self.plague_ms <= diff { if ctx.cast(me, SPELL_CREEPING_PLAGUE) { self.plague_ms = 6_000; } }` placed before the `if self.transformed { return; }` gate
- Example: Pull Buru at 100%. At t=6 s, and every 6 s after, Creeping Plague ticks on the raid while they kite him over the eggs. Upstream there is no plague until he drops below 20%.
- Reachability: Every Buru pull: 15370 has 1 spawn and is bound to boss_buru at lib.rs:489. 20512: aura 3 (PERIODIC_DAMAGE), amplitude 2000, bp 69+1.
- Refutation attempt: Confirmed the C++ AddCombatAction(uint32, bool disabled) overload in TimerAI.h:124. Read the full BuruAi update: the only gate before the plague is ctx.victim(). Not in BURNDOWN (grep buru/creeping).
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit f9bd664b: Buru casts Creeping Plague only after his 20% transform. Test: content ruins_of_ahnqiraj::tests::buru_spreads_creeping_plague_only_after_his_transform.

## F33: [Ruins of Ahn'Qiraj] Ossirian's Sand Vortex tornadoes never move [severity: major]
- Lead id: `AQ20-04`
- Difference: Upstream JustSummoned has each Sand Vortex cast Sand Storm and then MoveRandomAroundPoint(crystal centre, 100 yd), so the tornadoes roam the arena carrying the Harsh Winds pulse (Sand Storm 25160 triggers 25161 every 1 s: -86% speed, silence aura 27, and 1961 damage). The port summons them with summon_at at the two far edge anchors and gives no movement ('the cosmetic half — no path is set'). They stand still at the arena edges, and the raid never meets them. This is pattern (d): the summon is missing the movement upstream issues right after it.
- C++: boss_ossirian.cpp:216-224 JustSummoned(NPC_SAND_VORTEX): CastSpell(SPELL_SAND_STORM) + GetMotionMaster()->MoveRandomAroundPoint(aCrystalSpawnPos[0..2], 100.0f)
- Rust: crates/content/src/kalimdor/ruins_of_ahnqiraj.rs:986-990 aggro: summon_at(NPC_SAND_VORTEX, .., TempSpawn::dead(), None, None); :992-999 on_summoned: only creature_cast_triggered(summon, summon, SPELL_SAND_STORM), with the comment '(Its wandering around the arena centre is the cosmetic half — no path is set.)'
- Example: Pull Ossirian. Two vortices appear at (-9523,1880) and (-9321,1822) and stay there for the whole fight. Upstream they wander within 100 yd of (-9355.75,1905.43) and knock through the raid.
- Reachability: Every Ossirian pull (15339, 1 spawn, boss_ossirian at lib.rs:494). Sand Vortex 15428 has EventAI only for the spawn cast (1542801), so it has no movement of its own.
- Refutation attempt: The engine has a wander verb: ScriptCtx::wander_around (world.rs:6608), plus world.rs:50893 wander_around_at for a guid, so the capability exists. It is just not called on the summon. Queried creature_ai_scripts 15428: one row, an on-spawn cast. Not in BURNDOWN or the divergence docs. The port's 'cosmetic' label is wrong: 25161 is a damaging, slowing, silencing pulse.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit f9bd664b: Ossirian's Sand Vortex tornadoes now move around the arena. Test: content ruins_of_ahnqiraj::tests::ossirians_sand_vortices_roam_the_arena.

## F34: [Temple of Ahn'Qiraj] Vek'lor has no 40-yd attack distance: he chases into melee and Arcane Bursts his own tank every 5 s [severity: major]
- Lead id: `AQ40-03`
- Difference: Upstream boss_veklorAI::Reset sets m_attackDistance = 40, so CombatAI chases his victim at 40 yd. It casts Arcane Burst only when the top-aggro player is within the spell's effect radius. Rust only disables melee: chase distance stays at melee, and Arcane Burst is cast unconditionally every 5 s.
- C++: boss_twinemperors.cpp boss_veklorAI::Reset (m_meleeEnabled=false; m_attackDistance=40.f); VEKLOR_ARCANE_BURST gated on SelectAttackingTarget(TOPAGGRO, ..., SELECT_FLAG_PLAYER | SELECT_FLAG_USE_EFFECT_RADIUS)
- Rust: temple_of_ahnqiraj.rs:1614-1619 (reset: set_melee_enabled(false) only, no set_ranged_mode); :1690-1697 Arcane Burst cast every 5 s with no target or radius gate; the engine holds range only via sim.ranged.attack_distance (world.rs:39916-39923), which only ScriptCtx::set_ranged_mode (world.rs:3652) sets
- Example: A warlock tanks Vek'lor with Shadow Bolts from 40 yd. Upstream he stays at 40 yd. Rust he walks up to the warlock and casts Arcane Burst (568: school damage plus knockback, radius index 13 = 10 yd) on the tank every 5 s.
- Reachability: Every Twin Emperors fight. Vek'lor's creature_template.spelllist is 0, so no spell list gives him a caster stance.
- Refutation attempt: grep set_ranged_mode in crates/content: used by guards, Gothik, Whitemane and Arugal, never by Vek'lor. Checked creature_template 15276 (spelllist 0, ScriptName boss_veklor). The DUNGEON_AUDIT_raids_c Twins verified-faithful note covered shared HP, heal, swap and bugs but not chase distance. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit 30881af9: Vek'lor keeps a 40-yd attack distance and casts Arcane Burst only when a raider is in melee range. Test: content temple_of_ahnqiraj::tests::veklor_holds_range_and_bursts_only_a_raider_in_his_face.

## F35: [Temple of Ahn'Qiraj] Giant Claw Tentacle repeats Giant Ground Rupture every 2 s and Ground Tremor every 7 s; upstream casts each once [severity: major]
- Lead id: `AQ40-04`
- Difference: Upstream registers GIANTCLAW_RUPTURE (2000 ms) and GIANTCLAW_GROUND_TREMOR (7000 ms) as custom actions whose handlers never re-arm, so each fires once after the tentacle spawns. Rust re-arms both after every cast.
- C++: boss_cthun.cpp npc_giant_claw_tentacleAI ctor: AddCustomAction(GIANTCLAW_RUPTURE, 2000u, HandleRupture) and AddCustomAction(GIANTCLAW_GROUND_TREMOR, 7000u, HandleGroundTremor); neither handler calls ResetTimer
- Rust: temple_of_ahnqiraj.rs:2906-2919 (rupture_ms = 2_000 / tremor_ms = 7_000 re-armed after each cast)
- Example: A Giant Claw Tentacle erupts and is tanked. Rust casts 26478 Ground Rupture (2250-2750 damage plus knock-up, radius index 18) every 2 s and 6524 Ground Tremor (AoE stun) every 7 s on everyone near it, for its whole life. Upstream does one eruption and one tremor.
- Reachability: Every C'Thun phase 2: a Giant Claw spawns 10 s in and every 60 s after.
- Refutation attempt: Re-read CombatAI::AddCustomAction semantics in the C++. A custom action fires once unless its function calls ResetTimer, and HandleRupture/HandleGroundTremor only call DoCastSpellIfCan. Checked spell_template 26478/6524 values. Giant Claw has spell list 1572800 (Hamstring/Thrash), which does not include these spells. Not in BURNDOWN; the raids_c C'Thun 'faithful' note did not cover the tentacle timers.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit 30881af9: the Giant Claw Tentacle casts Giant Ground Rupture once and Ground Tremor once. Test: content temple_of_ahnqiraj::tests::a_giant_claw_tentacle_ruptures_and_tremors_once.

## F36: [Temple of Ahn'Qiraj] spell_entangle_fankriss is not ported: Entangle never spawns Vekniss Hatchlings in the victim's alcove [severity: major]
- Lead id: `AQ40-05`
- Difference: DB spell_scripts binds 720/731/1121 to spell_entangle_fankriss. Upstream's EntangleFankriss makes every Entangle also cast the matching Spawn Vekniss Hatchlings spell (26630/26631/26632) in the alcove the player is teleported to. Rust registers no such script, so hatchlings appear only from the one-time initial pair.
- C++: boss_fankriss.cpp:183-200 EntangleFankriss::OnEffectExecute (EFFECT_INDEX_0 -> CastSpell(SPELL_SPAWN_VEKNISS_HATCHLING_n))
- Rust: crates/content/src/lib.rs: no 'spell_entangle_fankriss' key and no 720/731/1121 id binding (grep). temple_of_ahnqiraj.rs:458-481 casts only the initial two hatchling spells
- Example: Fankriss entangles a healer into an alcove 30 s into the fight. Upstream, Vekniss Hatchlings (15962) spawn there and attack the rooted healer. Rust leaves the healer alone in the alcove, and every later Entangle is harmless apart from the root and teleport.
- Reachability: Every Entangle (every 25-55 s) in every Fankriss fight.
- Refutation attempt: Queried vanilla.spell_scripts: 720/731/1121 are bound to spell_entangle_fankriss. Grepped lib.rs and the AQ40 module for the name and the ids: absent. Entangle's own effects (5 teleport, 6 root) contain no summon. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit 30881af9: ported spell_entangle_fankriss. Entangle now spawns Vekniss Hatchlings in the victim's alcove. Test: content temple_of_ahnqiraj::tests::every_entangle_spawns_its_alcoves_hatchlings.

## F37: [Temple of Ahn'Qiraj] Ouro always re-emerges where he burrowed instead of under the roaming first Dirt Mound [severity: major]
- Lead id: `AQ40-06`
- Difference: Upstream Burrow despawns Ouro. The first summoned Dirt Mound gets SPELL_SUMMON_OURO_TRIGG (26642, a 30 s periodic summon), so Ouro is re-summoned at that mound's position after it has chased a random player for 30 s. Rust keeps Ouro invisible in place and un-hides him at the same spot after 30 s. The mounds are placed on a fixed 15-yd ring and are only despawned.
- C++: boss_ouro.cpp Burrow (ForcedDespawn(2000), SUMMON_OURO_MOUNDS); JustSummoned NPC_DIRT_MOUND (m_firstMound -> SPELL_SUMMON_OURO_TRIGG 26642); npc_ouro_moundAI::PickNewTarget (chases a random player with 1e6 threat)
- Rust: temple_of_ahnqiraj.rs:1830-1874 burrow/emerge on the same creature at the same position (OURO_SUBMERGE_DURATION_MS doc :1771-1775 calls the re-summon 'fragile' and models it away)
- Example: Ouro burrows in the middle of the room. The mounds chase ranged players to the edge, and upstream Ouro bursts up there under the raid. Rust he re-emerges exactly where the melee were already standing.
- Reachability: Every burrow: every 90 s, or after 10 s with no melee target, until the 20% enrage.
- Refutation attempt: Checked spell 26642 (aura 6 with a 30000 ms period, the periodic Summon Ouro) and 26058 (5 mounds). Checked DIVERGENCE_REGISTER, M4I_AUDIT and UPSTREAM_BUGS for Ouro: nothing. DUNGEON_AUDIT_raids_c flags only the Ouro evade model (spawner respawn), not the emerge position. The in-code doc is the only justification and is not a recorded decision.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit 30881af9: Ouro re-emerges under the first roaming Dirt Mound. Test: content temple_of_ahnqiraj::tests::ouro_surfaces_under_the_first_dirt_mound.

## F38: [Temple of Ahn'Qiraj] Bug Trio: survivors heal in place; the run to devour the consumed bug and the pause before re-engaging are missing [severity: major]
- Lead id: `AQ40-07`
- Difference: Upstream AI_EVENT_CUSTOM_A makes each surviving royal stop combat (SetCombatScriptStatus, melee off, combat movement off, target cleared), run at 45/7 speed to the consumed bug, full-heal on arrival, then resume 2 s later. Rust casts Full Heal in place the moment the notify arrives and keeps fighting.
- C++: boss_bug_trio.cpp boss_silithidRoyaltyAI::ReceiveAIEvent (MovePoint(POINT_CONSUME, invoker close point)), MovementInform POINT_CONSUME (SPELL_FULL_HEAL + ResetTimer(ROYALTY_DEVOUR_DELAY, 2000)), HandleDevourDelay
- Rust: temple_of_ahnqiraj.rs:3473-3480 BugCommon::sibling_consumed (cast_triggered FULL_HEAL; death-prevention drop) called from on_notify :3523-3525/:3608-3610/:3702-3704; no movement or pause
- Example: Vem is consumed. Upstream, Kri and Yauj break from their tanks, sprint to Vem's body, heal there and re-engage after 2 s, so tanks re-pick them up and positions change. Rust: they heal on the spot and never stop swinging.
- Reachability: Twice per Bug Trio kill.
- Refutation attempt: Read MapEffect::NotifyCreature through to the bugs' on_notify: only sibling_consumed runs. No move_to_point or set_combat_script in BugCommon. Not in BURNDOWN or the RC-6 resolution. A side note checked while here: the instance comment at :3326-3332 claims a consumed (despawned) bug's RespawnCreature 'no-ops', but world.rs:31690-31702 does respawn parked despawns, so the trio is restored after a wipe and that is not a finding.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit 30881af9: in the Bug Trio, the survivors run to the consumed bug and pause before they heal and re-engage. Test: content temple_of_ahnqiraj::tests::the_survivors_run_to_the_consumed_royal_before_they_heal.

## F39: [World bosses (Emerald Dragons)] Dream Fog heels to the dragon instead of chasing the nearest player [severity: major]
- Lead id: `WB-01`
- Difference: Upstream boss_emerald_dragonAI::JustSummoned calls summoned->AI()->AttackClosestEnemy(), so every Seeping Fog cloud (15224, a guardian from 24813/24814) chases the closest enemy, with melee off through its EventAI. The port's dragons have no on_summoned. The engine's guardian path (summon_guardian → pending_follow_dist → start_follow) heels the fog to its owner. Dream Fog is UNIT_FLAG_UNINTERACTIBLE (33554432), which can_initiate_attack refuses for proximity aggro. So the sleep cloud (24777/24780 → 24778/24781) follows the dragon for its 300 s life instead of hunting a raider who can kite it away. The same missing AttackClosestEnemy leaves Demented Druid Spirits and Shades of Taerar to rely on proximity aggro alone. This is pattern (d).
- C++: bosses_emerald_dragons.cpp:86-89 `void JustSummoned(Creature* summoned) override { summoned->AI()->AttackClosestEnemy(); }`; :117-123 Seeping Fog R/L cast every 60 s
- Rust: crates/content/src/world_scripts/bosses_emerald_dragons.rs:94-101 EmeraldCommon::tick casts SPELL_SEEPING_FOG_R/L; YsondreAi/EmerissAi/TaerarAi/LethonAi implement no on_summoned (module doc: 'The summons ... are the cast spells' own data-driven effects'); crates/world-core/src/world.rs:47755-47768 summon_guardian queues pending_follow_dist; :51443-51458 start_follow(guid, owner, ..) when no attack is pending; world.rs:1862-1867 `if !can_initiate_attack(unit_flags) { continue; }` keeps an UNINTERACTIBLE creature from proximity aggro
- Example: Ysondre at 30 s: two Dream Fogs spawn at her flanks (implicit targets 49/50), follow her, and sit in the melee pack putting it to sleep. Upstream each fog drifts at 0.43 speed after the nearest player, who leads it away.
- Reachability: Every emerald dragon fight, first fog at 30 s and then every 60 s. All four dragons are bound at lib.rs:330-333 and spawned by the world_state EmeraldDragons rotation. 24813/24814: effect 42 (SUMMON_GUARDIAN), misc 15224. 15224: unitflags 33554432, EventAI 1522401/1522402 (on-spawn cast + disable melee).
- Refutation attempt: Checked whether the spell-summon path gives the fog a victim: summon_guardian passes no attack target, so finish_spawn takes the follow-owner arm. Checked proximity aggro: the UNINTERACTIBLE gate refuses it. Checked the fog's EventAI: no movement or attack action. F184 (Mark of Nature/Frost sleep) is a different mechanic. Not in BURNDOWN.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: Refuted in batch 5 against the oracle: Not a real divergence. Upstream `UnitAI::AttackClosestEnemy` (UnitAI.cpp:863-888) scans only the summon's OWN threat list. A Dream Fog that was just created through EffectSummonGuardian (SpellEffects.cpp:2817-2990) has an empty threat list when JustSummoned runs, so the call reaches AttackStart(nullptr) and does nothing. The fog is a GUARDIAN_PET, so CreatureAISelector.cpp:52-57 gives it GuardianAI. That AI follows the owner (JustRespawned → RequestFollow) and assists through AttackStart(owner->getAttackerForHelper()) while the owner is in combat (GuardianAI.cpp:55-70). The port does the same: summon_guardian registers guardian_owner and a follow (world.rs ~51359), and tick_guardians (world.rs ~52275) ports the GuardianAI assist arm. begin_attack has no UNINTERACTIBLE gate on the attacker, so the fog does engage. No code changed.

## F40: [Zul'Gurub] Thekal's Zealots resurrect into his Tiger phase and keep resurrecting until he dies [severity: major]
- Lead id: `ZG-01`
- Difference: Upstream, when Thekal's resurrect fires with both adds feigned, CanPreventAddsResurrect calls PreventRevive on Lor'Khan and Zath, which disables their ACTION_RESSURECTION timers, so the adds stay down for the Tiger phase. The port has no equivalent. Each Zealot's 10 s timer still fires, and it only checks whether TYPE_THEKAL != SPECIAL. Thekal's own on_resurrect has just set TYPE_THEKAL to IN_PROGRESS, so any pending Zealot timer revives that Zealot at full health. Every later feign re-arms a timer that revives it again, so both Zealots (Lor'Khan casting Great Heal) fight alongside Tiger Thekal until he dies.
- C++: boss_thekal.cpp:177-189 ACTION_RESSURECTION lambda: CanPreventAddsResurrect(); SetData(TYPE_THEKAL, IN_PROGRESS); :236-256 CanPreventAddsResurrect → pFakerAI->PreventRevive() on both adds; :348-352/:398-402 PreventRevive → DisableTimer(ACTION_RESSURECTION); :311-318 add lambda revives only if THEKAL != SPECIAL || other != SPECIAL
- Rust: crates/content/src/eastern_kingdoms/zulgurub.rs:1366-1383 on_resurrect: map_set_data(TYPE_THEKAL, ENCOUNTER_IN_PROGRESS) then Waiting/Tiger, with no reach into the adds; :1537-1560 ZealotAi::update: when ress_ms expires, `if ctx.map_get_data(TYPE_THEKAL) != ENCOUNTER_SPECIAL || ctx.map_get_data(self.other_slot) != ENCOUNTER_SPECIAL { revive_full(ctx); ... }`
- Example: t=0 Zath feigns (timer → t=10). t=2 Lor'Khan feigns (timer → t=12). t=4 Thekal feigns with both adds SPECIAL (fast 1 s timer → t=5). t=5 TYPE_THEKAL=IN_PROGRESS, Thekal goes Waiting, then Tiger at t=10. t=10 Zath's timer: THEKAL != SPECIAL → revive_full at 100% HP. t=12 Lor'Khan does the same. Killing either again just re-feigns it and it revives 10 s later.
- Reachability: Every successful Thekal kill. All three are spawned (11347, 11348, 14509: 1 row each on map 309) and bound to mob_zealot_lorkhan / mob_zealot_zath / boss_thekal at lib.rs:459-461. Thekal's fast path is 1 s and a Zealot's is 10 s, so at least one Zealot timer is always still pending when Thekal enters Tiger form.
- Refutation attempt: Read the whole Thekal/Zealot section (zulgurub.rs:1240-1560). No notify, map effect or slot value cancels a Zealot's ress_ms. The only gate is the TYPE_THEKAL/other-slot SPECIAL check at fire time, and Thekal has already changed that slot to IN_PROGRESS. Checked ThekalAi::enter_tiger: it touches only Thekal. The instance set_data (zulgurub.rs:1062-1150) handles TYPE_LORKHAN/ZATH as store-only. Not in BURNDOWN (grep thekal/zealot) and not in the divergence docs.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit 72450cb9: Thekal's Zealots no longer resurrect once his Tiger phase starts. Test: content zulgurub::tests::the_zealots_stay_down_once_thekal_rises_for_his_tiger_phase.

## F41: [Zul'Gurub] Mandokir's 3-kill level-up and Chained Spirit revive count pet and totem kills [severity: major]
- Lead id: `ZG-02`
- Difference: Upstream KilledUnit acts only when the victim IsPlayer(): it bumps the kill count, levels Mandokir up on the third kill, and has a Chained Spirit revive the victim. The port's killed_unit hook fires for any victim, players and creatures alike (world.rs:55958/55965), and MandokirAi::killed_unit has no player filter. Hunter and warlock pets, and shaman totems cut down by his Whirlwind, all count toward Level Up (24312), so he levels several times faster. A Chained Spirit also casts Revive (24341) on each dead creature. OhganAi::killed_unit has the same missing filter.
- C++: boss_mandokir.cpp:178-206 `void KilledUnit(Unit* victim) { if (victim->IsPlayer()) { ++m_uiKillCount; if (m_uiKillCount == 3) {... SPELL_LEVEL_UP ...} ... spirit->CastSpell(victim, SPELL_REVIVE ...) } }`; mob_ohganAI::KilledUnit:247-257 same IsPlayer gate
- Rust: crates/content/src/eastern_kingdoms/zulgurub.rs:1698-1709 `fn killed_unit(..) { self.kill_count += 1; if self.kill_count == MANDOKIR_LEVELUP_KILLS { ... cast_triggered(me, SPELL_LEVEL_UP) ... } chained_spirit_revive(ctx, victim); }`; :1774-1776 OhganAi::killed_unit → chained_spirit_revive with no filter; scripts.rs:297-299 'This creature dealt a killing blow to `victim` (player or creature)'; world.rs:55956-55966 dispatches killed_unit for both player and creature victims
- Example: A shaman drops 3 totems and Mandokir's Whirlwind (13736, on his spell list 1138201) kills all three. kill_count reaches 3 → 'DING!' + Jin'do's cheer + Level Up, with no player dead. Upstream the count stays 0.
- Reachability: Every Mandokir fight with a pet class or shaman. Mandokir (11382) has 1 spawn on map 309, bound to boss_mandokir at lib.rs:463. Totems and pets die to his Whirlwind and cleave AoE in normal play.
- Refutation attempt: Checked whether the engine only dispatches killed_unit for players: world.rs:55963-55966 calls it in the creature-victim branch too. Checked whether the script filters: the Kazzak, Azuregos and emerald dragon ports all filter with `ctx.unit_entry(victim) == 0`, Mandokir and Ohgan do not. Not in BURNDOWN (grep mandokir).
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-maj-b5-raids @d94248ced, merged to main): Commit 72450cb9: Mandokir's 3-kill level-up and Chained Spirit revive count player kills only. Test: content zulgurub::tests::mandokir_levels_up_on_player_kills_only.

## F42: [Blackwing Lair] Nefarian skips his DB fly-in path and lands straight into zone combat from his sky spawn [severity: minor]
- Lead id: `BWL-08`
- Difference: Upstream's JustRespawned calls StartLanding: MoveWaypoint(0) along creature_movement_template 11583 path 0 (9 points from (-7348, -1495, 552.5) down to (-7502, -1256.5, 476.8)). Point 1 gives the aggro yell. Point 9 lands him, and 4 s later HandleAttackStart arms the combat timers. Rust's reset() yells and calls set_in_combat_with_zone at spawn, about 284 yd away and 76 yd above the floor, and starts the class-call and Shadow Flame timers at once. This is the Wave 3 pattern (d): a summon without the waypoint move upstream issues.
- C++: boss_nefarian.cpp JustRespawned/StartLanding/MovementInform (points 1 and 9)/HandleAttackStart
- Rust: crates/content/src/eastern_kingdoms/blackwing_lair.rs:1108-1111 (comment: 'no flight-waypoint support'), :1237-1247 reset. ScriptCtx::walk_waypoints and MapEffect::CreatureMoveWaypoint do exist (scripts.rs:26, :1239).
- Example: Nefarian descends. C++: an 8-point flight with Speed Burst, then a landing emote, a 4 s delay, and the fight. Rust: zone combat from mid-air at (-7348, -1495, 552). The first class call comes 35 s after spawn instead of 35 s after landing.
- Reachability: Every Nefarian spawn. DB has the 9-point path 0 for entry 11583.
- Refutation attempt: The code comment calls the waypoint cosmetic and blames missing engine support, but walk_waypoints now exists. It is not recorded in M4I_AUDIT or DIVERGENCE_REGISTER. Rated minor because the fight still runs once BWL-01 and BWL-02 are fixed.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-content @bbf874f4, merged to main): Commit 51ae4e0a (earlier session). Nefarian flies his DB path in and lands before zone combat. Green at HEAD. Test: nefarian_flies_in_along_his_path_before_he_fights.

## F43: [Blackwing Lair] Lord Victor Nefarius never Shadowblinks in phase 1 and stays targetable [severity: minor]
- Lead id: `BWL-09`
- Difference: Upstream's intro ends with Nefarius Barrier plus Shadowblink 22664, and Shadowblink repeats every 30-40 s. Its dummy, on effect index 1, casts a random one of 22668-22676 and teleports him around the room. He is also set UNIT_FLAG_UNINTERACTIBLE for phase 1. Rust has no Shadowblink action or 22664 arm, uses set_damage_immune in place of the 22663 barrier, and never sets UNINTERACTIBLE. Nefarius stays fixed at his throne and players can select him.
- C++: boss_victor_nefarius.cpp JustDidDialogueStep (Barrier 22663, Shadowblink 22664, SetFlag UNINTERACTIBLE), NEFARIUS_SHADOW_BLINK action (40 s, then 30-40 s); SpellEffects.cpp case 22664
- Rust: crates/content/src/eastern_kingdoms/blackwing_lair.rs:1396-1468 VictorNefariusAi (no blink timer; begin_combat :1426-1467); rg finds no 22664/22663/22668 in content or world-core
- Example: Phase 1. C++: Nefarius blinks between balcony points, so his Shadow Bolt and Fear come from changing angles. Rust: he stands still at (-7588, -1262, 482).
- Reachability: Every phase 1, which is blocked today by BWL-01 and by F16's 22659.
- Refutation attempt: Checked F16's dummy list: 22664 is not named. No BURNDOWN row mentions Shadowblink.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-content @bbf874f4, merged to main): Commit 3f4339d5 (earlier session). Lord Victor Nefarius Shadowblinks during phase 1 and is not targetable. Green at HEAD. Test: nefarius_shadowblinks_through_phase_one.

## F44: [Naxxramas] Noth never teleports to and from the balcony; the in-file excuse that the destination is missing from the data is stale [severity: minor]
- Lead id: `NAXX-16`
- Difference: Upstream casts 29216 (teleport to the balcony) on NOTH_PHASE_BALCONY and 29231 (return) on NOTH_PHASE_GROUND, and while away sets UNIT_FLAG_UNINTERACTIBLE | IMMUNE_TO_PLAYER and immobilises him. Rust only applies 29230 and set_combat_script, leaving Noth standing targetable in the middle of the room for the whole balcony phase. The module doc says the teleport is omitted because 'the spell's destination is not in our data', but spell_target_position has both rows.
- C++: boss_noth.cpp:241-262 (SPELL_TELEPORT 29216 + SetAIImmobilizedState + IMMUNE_ALL + UNINTERACTIBLE|IMMUNE_TO_PLAYER + StopTargeting) and :264-281 (SPELL_TELEPORT_RETURN 29231).
- Rust: naxxramas.rs:31-36 doc ('the cosmetic teleport to the balcony ledge is omitted — the spell's destination is not in our data'). :733-765 enter_balcony and return_ground cast neither 29216 nor 29231 and set no unit flags.
- Example: At 90 s Noth 'goes to the balcony' but stays where he was, immune and idle, still selectable by the raid.
- Reachability: Every Noth balcony phase. spell_target_position 29216 = (533, 2633.49, -3529.56, 274.11) and 29231 = (533, 2685.06, -3502.37, 261.32). Both spells are effect 5 TELEPORT_UNITS.
- Refutation attempt: Verified that both spell_target_position rows exist in the live DB, so the excuse no longer holds. Gameplay impact is limited because he is immune and suspended either way.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-content @bbf874f4, merged to main): Commit 82dbb320 (earlier session). Noth teleports to his balcony and back; the stale in-file excuse is removed. Green at HEAD. Test: noth_teleports_up_to_his_balcony_and_back_down.

## F45: [Naxxramas] Heigan seals his entrance the instant he is pulled; upstream closes it 15 s after aggro [severity: minor]
- Lead id: `NAXX-17`
- Difference: Upstream's instance does nothing to GO_PLAG_HEIG_ENTRY_DOOR on IN_PROGRESS. Heigan's HEIGAN_DOOR custom action closes it 15 s after aggro (SetGoState READY), and DONE/FAIL force it ACTIVE. Rust toggles the door inside set_data on IN_PROGRESS, so it closes at the pull, and stragglers in the hallway are locked out for the whole fight. Eruptions likewise start at the pull instead of 5 s after it.
- C++: boss_heigan.cpp:107-112 Aggro: ResetTimer(HEIGAN_ERUPTIONS, 5s); ResetTimer(HEIGAN_DOOR, 15s). :173-181 CloseEntrance. naxxramas.cpp:463-474 TYPE_HEIGAN: only DONE/FAIL touch the door (SetGoState ACTIVE).
- Rust: naxxramas.rs InstanceNaxxramas::set_data TYPE_HEIGAN: `if value == ENCOUNTER_IN_PROGRESS || value == ENCOUNTER_DONE { self.door(GO_PLAG_HEIG_ENTRY_DOOR); } ... else if value == ENCOUNTER_FAIL { self.door(...) }`. HeiganAi::aggro (:4053-4058) calls start_eruptions immediately.
- Example: The tank pulls Heigan while two healers are still in the corridor. Rust shuts the gate at once and they are outside for the whole fight. Upstream gives them 15 s.
- Reachability: Every Heigan pull.
- Refutation attempt: The toggle bookkeeping is consistent (close on pull, open on FAIL or DONE), so this is a timing divergence only.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-content @bbf874f4, merged to main): Commit 1f81a56f (earlier session). Heigan's entrance closes 15 s after aggro, not at the pull. Green at HEAD. Test: heigan_seals_his_entrance_fifteen_seconds_after_the_pull.

## F46: [Naxxramas] Custom room leashes are missing for Faerlina (z>266), Heigan (90 yd / x>2825), the Four Horsemen (entrance line) and Stoneskin Gargoyles [severity: minor]
- Lead id: `NAXX-18`
- Difference: Upstream installs per-boss SetLeashingCheck predicates. Rust has no leash hook at all (no 'leash' function in world-core), so these bosses only reset by the generic rules and can be kited out of their rooms. Faerlina's omission is acknowledged in the module doc as 'Deferred'.
- C++: boss_faerlina.cpp:65-68 (z > 266). boss_heigan.cpp:64-70 (distance from respawn > 90 or x > 2825). boss_four_horsemen.cpp:118-124 (resetCoords line). naxxramas.cpp:900-905 gargoyle (x, y, z > gargoyleResetCoords).
- Rust: naxxramas.rs:16-17 ('Deferred: her custom "reset above z = 266" leash has no per-boss leash hook'). grep for 'fn .*leash' in crates/world-core returns nothing. StoneskinGargoyleAi's comment (:3841-3845) drops the coord leash.
- Example: A raid drags Faerlina up the ramp out of her room. Upstream she resets above z 266; Rust keeps fighting.
- Reachability: Only when a raid deliberately kites a boss out of its room.
- Refutation attempt: Looked for any engine leash predicate (none). Per 'nothing is blocked', a missing hook is itself the work item, not an exemption.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-content @bbf874f4, merged to main): Commit d893f772 (earlier session). Adds the room leashes for Faerlina, Heigan, the Four Horsemen and the gargoyles. Green at HEAD. Test: naxxramas_bosses_carry_their_room_leashes, faerlina_dragged_out_of_her_room_resets.

## F47: [Naxxramas] Mutating Injection's removal-mode test is inverted for non-dispel, non-expire removals (death or cancel spawns an Embalming Cloud instead of a Mutagen Explosion) [severity: minor]
- Lead id: `NAXX-19`
- Difference: Upstream: AURA_REMOVE_BY_EXPIRE → Embalming Cloud; any other removal (dispel, death, cancel) → Mutagen Explosion; always a Poison Cloud. Rust: Dispel → Mutagen Explosion; any other removal (including death) → Embalming Cloud.
- C++: boss_grobbulus.cpp:120-136 `if (aura->GetRemoveMode() == AURA_REMOVE_BY_EXPIRE) Embalming else Mutagen`.
- Rust: naxxramas.rs:634-643 `if mode == AuraRemoveMode::Dispel { MUTAGEN } else { EMBALMING }`.
- Example: An injected raider dies before the injection expires. Upstream, they burst into a Mutagen Explosion (AoE damage to nearby raiders); Rust drops an Embalming Cloud instead.
- Reachability: Any Grobbulus fight where an injected player dies or the aura is removed by something other than expiry or dispel.
- Refutation attempt: Read both branches. No divergence entry.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-content @bbf874f4, merged to main): Commit 69bfc2f3 (earlier session). Only an expiry spawns the Embalming Cloud; a dispel, death or cancel gives a Mutagen Explosion. I re-ran it green at this HEAD, but did not see it fail again in this session. Test: mutating_injection_bursts_into_an_explosion_unless_it_expired (crates/content/src/eastern_kingdoms/naxxramas/encounter_tests.rs).

## F48: [Onyxia's Lair] Phase-2 whelps live 300 s out of combat instead of 3 s [severity: minor]
- Lead id: `ONY-03`
- Difference: Upstream's phase-2 whelps are TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN with 3 * IN_MILLISECONDS. Rust uses TempSpawn::timed_ooc_or_dead(300_000).
- C++: boss_onyxia.cpp SummonWhelps: SummonCreature(NPC_ONYXIA_WHELP, ..., TEMPSPAWN_TIMED_OOC_OR_DEAD_DESPAWN, 3 * IN_MILLISECONDS)
- Rust: boss_onyxia.rs:100-101 WHELP_DESPAWN_MS = 300_000; :218-225 summon_at(..., TempSpawn::timed_ooc_or_dead(WHELP_DESPAWN_MS))
- Example: After a phase-2 wipe the 20+ whelps evade to the cave mouths and stay there for 5 minutes. Upstream they vanish 3 s after leaving combat, so a quick re-pull meets whelps from the last attempt.
- Reachability: Every phase-2 wipe, or any whelp that drops out of combat.
- Refutation attempt: DUNGEON_AUDIT_raids_a:652-653 noted it as a lead but it was never filed. Not in BURNDOWN. The instance-side spawner-GO whelp (60 s) is correct in onyxias_lair.rs.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-content @bbf874f4, merged to main): Commit e3cbeefd (earlier session). Phase-2 whelps use a 3 s out-of-combat despawn. Green at HEAD. Test: phase_two_whelps_despawn_three_seconds_out_of_combat.

## F49: [Ruins of Ahn'Qiraj] Buru never announces or force-attacks his new target ('%s sets eyes on $n!') [severity: minor]
- Lead id: `AQ20-05`
- Difference: Upstream, DoAttackNewTarget (and Aggro) calls DoScriptText(EMOTE_TARGET, -1509002, target) and AttackStart(target) on the newly fixated player. The port's lock_new_target only resets threat and adds 1,000,000 threat to a random player. The emote never fires, so the raid is never told who Buru is chasing, which is the cue for kiting him onto eggs.
- C++: boss_buru.cpp:91-96 Aggro → DoScriptText(EMOTE_TARGET, m_creature, who); :114-131 DoAttackNewTarget → AddThreat(1e6) + AttackStart(target) + DoScriptText(EMOTE_TARGET, m_creature, target)
- Rust: crates/content/src/kalimdor/ruins_of_ahnqiraj.rs:425-439 lock_new_target: reset_threat, remove speed auras, add_threat(target, 1_000_000.0), with no script_text and no start_attack; :445-450 aggro: no emote
- Example: Each egg detonation beside Buru, or each death of his prey, switches his target silently. Upstream raid chat shows 'Buru the Gorger sets eyes on <player>!'.
- Reachability: Every Buru pull and every retarget. script_texts -1509002 exists ('%s sets eyes on $n!').
- Refutation attempt: rg '1_509_002' finds nothing in the content crate, and no other Buru code emits it.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-content @bbf874f4, merged to main): Commit 41a3e998 (earlier session). Buru emotes '%s sets eyes on $n!' and force-attacks each new target. Green at HEAD. Test: buru_announces_and_attacks_each_new_prey.

## F50: [Ruins of Ahn'Qiraj] Ossirian's 'The walls have been breached!' yell after Kurinnaxx dies is not ported [severity: minor]
- Lead id: `AQ20-06`
- Difference: Upstream, SetData(TYPE_KURINNAXX, DONE) has the stored Ossirian yell SAY_OSSIRIAN_INTRO (-1509022). The port's set_data for TYPE_KURINNAXX DONE only spawns Andorov, and no code references -1509022.
- C++: ruins_of_ahnqiraj.cpp:218-227 `if (data == DONE) { DoSpawnAndorovIfCan(); if (Creature* ossirian = GetSingleCreatureFromStorage(NPC_OSSIRIAN)) DoScriptText(SAY_OSSIRIAN_INTRO, ossirian); }`
- Rust: crates/content/src/kalimdor/ruins_of_ahnqiraj.rs:1866-1870 `if kind == TYPE_KURINNAXX && value == ENCOUNTER_DONE { self.spawn_andorov(); }`
- Example: Kill Kurinnaxx: Andorov spawns, but Ossirian never yells across the zone.
- Reachability: Every Kurinnaxx kill. Ossirian is stored by the instance (AQ20_STORED_NPCS).
- Refutation attempt: rg '509_022|1509022' over crates/ returns nothing. The script_texts row exists.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-content @bbf874f4, merged to main): Commit a6e38041 (earlier session). Ossirian yells 'The walls have been breached!' after Kurinnaxx dies. Green at HEAD. Test: ossirian_yells_when_kurinnaxx_falls.

## F51: [Zul'Gurub] Jeklik's first Bat Rider sets off on its bombing path at once instead of idling 15 s [severity: minor]
- Lead id: `ZG-03`
- Difference: Upstream, the first rider is summoned with MoveIdle(), and only after the 15 s JEKLIK_DELAYED_BAT timer does it cast Liquid Fire and MovePath(1). The port spawns both riders with summon_on_path, so the delayed rider flies the path immediately and drops no fire for 15 s, sweeping alongside the second rider instead of staggering behind it.
- C++: boss_jeklik.cpp:93-101 JEKLIK_DELAYED_BAT lambda: bat->CastSpell(SPELL_LIQUID_FIRE) + bat->GetMotionMaster()->MovePath(1); :252-257 first rider: SummonCreature(..., TEMPSPAWN_DEAD_DESPAWN) + bat->GetMotionMaster()->MoveIdle() + ResetTimer(JEKLIK_DELAYED_BAT, 15000)
- Rust: crates/content/src/eastern_kingdoms/zulgurub.rs:588-597 the first rider is `ctx.summon_on_path(NPC_BAT_RIDER, .., TempSpawn::dead(), JEKLIK_BAT_RIDER_PATH_ID)`; :555-565 the delayed timer later only casts Liquid Fire
- Example: Jeklik at 35%: both riders leave immediately on path 1. The first stays silent for 15 s while flying, instead of hovering at (-12298,-1368) and then starting its sweep.
- Reachability: Every Jeklik kill that passes 35% health.
- Refutation attempt: summon_on_path starts the path at spawn (start_pending_summon_path in the spawn finish, world.rs:51436). The delayed timer has no movement call.
- Verification: finder self-verified through the four gates
- Proof: two-sided code reading plus DB; write the failing test with the fix.

# Coverage

- find:Blackwing Lair and Molten Core: 15 checked-faithful items, 8 not covered (raw JSON)
- find:Naxxramas: 16 checked-faithful items, 10 not covered (raw JSON)
- find:Temple of Ahn'Qiraj (AQ40) and Onyxia's Lair: 13 checked-faithful items, 9 not covered (raw JSON)
- find:Zul'Gurub, Ruins of Ahn'Qiraj (AQ20) and the world bosses (Kazzak, Azuregos, the four Emerald Dragons): 16 checked-faithful items, 10 not covered (raw JSON)
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b1-content @bbf874f4, merged to main): Commit d2194ca7 (earlier session), plus a clippy tidy of the test in bbf874f4. The first Bat Rider idles 15 s before it starts its path. Green at HEAD. Test: jekliks_first_bat_rider_idles_before_its_bombing_run.
