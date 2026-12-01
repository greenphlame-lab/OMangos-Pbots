---
area: Class trainers — game/Entities/NPCHandler.cpp (trainer arm) + SkillHandler.cpp + Creature trainer predicates
slice: HandleTrainerListOpcode / SendTrainerList / HandleTrainerBuySpellOpcode / GetTrainerSpellState / IsTrainerOf / CanTrainAndResetTalentsOf / MSG_TALENT_WIPE_CONFIRM / CMSG_UNLEARN_SKILL / resetTalents(+Cost) / npc_trainer(_template) load / SMSG_TRAINER_LIST + SMSG_TRAINER_BUY_SUCCEEDED wire
cpp_root: ../mangos-classic
baseline: 2137d99
status: FIXED (deep-check minors batch 3, 2026-10-21)
checked: 2026-08-07
---

# Summary
The trainer stack is a close port — the five prior BURNDOWN fixes (rep/PvP discount,
EffectTriggerSpell[0] chain display, both SkillHandler opcodes dispatched) all still match
upstream, the hand-checked wire layouts delegated to wow_world_messages are field-for-field
identical to the C++ packet builders, and the load-time filters upstream applies to
npc_trainer are all no-ops on the live data (verified by exhaustive DBC/DB cross-check of all
1846 trainer spells). Six CONFIRMED divergences remain (1 major, 5 minor): the
TRAINER_TYPE_TRADESKILLS `TrainerSpell` gate is missing (any 225+ blacksmith trains
Armorsmith/Weaponsmith-locked plans at 7 specialty trainers), the trainer skill-requirement
check reads the pure skill value instead of base+perm-bonus (gnome engineers / tauren
herbalists train 15 points late), the SMSG_TRAINER_LIST `trainer_type` header is
template-sourced instead of spell-data-derived (30 observable trainers), and three small
talent-wipe gaps (no SMSG_BUY_FAILED when unaffordable, pet not dismissed, untalent visual
cast by the player instead of the trainer). 2 FLAGGED items need judgment (packet row order,
missing shared GetNPCIfCanInteractWith range gate).

# Findings (CONFIRMED-DIVERGENCE — passed all four gates)

## F1: TRAINER_TYPE_TRADESKILLS `TrainerSpell` requirement not enforced [severity: major]
- C++: src/game/Entities/Creature.cpp:1016-1026 (`Creature::IsTrainerOf`) —
  `case TRAINER_TYPE_TRADESKILLS: if (GetCreatureInfo()->TrainerSpell &&
  !pPlayer->HasSpell(TrainerSpell)) { … SendGossipMenu(11031, …); return false; }`
- Rust: crates/world-core/src/world/trainer_ops.rs:333-354 (`trainer_fits`) — the match arm is
  `// TRAINER_TYPE_TRADESKILLS and anything else. _ => true`; `creature.trainer_spell` is
  never consulted anywhere in the trainer path (rg confirms no reader).
- Difference: upstream refuses to open the trainer window (and hides the gossip Train option —
  gossip_state.rs:707 uses the same `trainer_fits`) unless the player knows the required
  specialization spell; the port opens it for everyone. Concrete input: a Blacksmith with
  skill 225, NOT knowing Armorsmith (9788), at Grumnus Steelshaper (entry 5164): C++ refuses
  with gossip 11031; Rust shows spells 9955/9978 GREEN (their npc_trainer rows carry only
  reqskill=164/225-245, no reqability) and lets them buy — specialization-locked plans learned
  without the specialization. Could not refute: the rows carry no other gate, and
  `trainer_spell_state` passes them.
- Reachability: 7 live NPCs (`creature_template` trainertype=2 AND trainerspell<>0): 5164,
  7230, 7231, 7232, 11146, 11177, 11178 — the Armorsmith(9788)/Weaponsmith(9787) trainers;
  22 npc_trainer rows behind them.
- Suggested fix: in `trainer_fits`, split arm `2 =>` checking
  `creature.trainer_spell == 0 || player.spells.contains(&creature.trainer_spell)`, and give
  `trainer_mismatch_text` a `2 => Some(11031)` arm; keep `_ => false` for unknown types
  (C++ `default: return false`; no such rows live, so behavior-neutral).
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-npc-items-infra @60f9d80a, merged to main): Creature carries creature_template.trainerspell (all four loaders); trainer_fits arm 2 requires it (unknown trainer types now refused per default: return false); trainer_mismatch_text sends 11031. Commit 38af225d. Test: world::tests::a_specialization_trainer_turns_away_a_player_without_its_trainer_spell (RED before, GREEN after).

## F2: Trainer skill requirement checked against pure skill value, not base (+perm bonus) [severity: minor]
- C++: src/game/Entities/Player.cpp:3990-3992 (`GetTrainerSpellState`) —
  `GetSkillValueBase(reqSkill) < reqSkillValue` where `GetSkillValueBase = GetSkill(id, true,
  false)` = value + permanent bonus (Player.h:1696).
- Rust: crates/world-core/src/world/trainer_ops.rs:196-205 (`trainer_spell_state`) — uses
  `rank.value` only; `SkillRank` carries `perm_bonus` separately (entities/item.rs:59) and it
  IS populated live (world.rs:73792-73803 applies `AURA_MOD_SKILL_TALENT`).
- Difference: a permanent skill bonus counts toward trainer requirements upstream but not in
  the port. Concrete input: a Gnome with pure Engineering 210 — racial Engineering
  Specialization 20593 is aura 98 (+15 skill 202, verified in Spell.dbc) → C++ base = 225,
  shows/permits a reqskillvalue=225 row GREEN; Rust computes 210 → RED and blocks the buy.
  Same for Tauren Cultivation 20552 (+15 Herbalism 182).
- Reachability: 452 trainer rows carry reqskill=202 and 63 reqskill=182; every gnome engineer
  / tauren herbalist within 15 points of a threshold hits it.
- Suggested fix: use `rank.value + rank.perm_bonus` (the base-value semantics
  conditions.rs:1857 already uses) in the `trainer_spell_state` skill gate.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): Trainer skill gate uses SkillRank::base_value (value + perm bonus). Commit e51d3b59. Test: world::trainer_ops::tests::a_trainer_skill_requirement_counts_the_permanent_skill_bonus.

## F3: SMSG_TRAINER_LIST `trainer_type` header from creature_template, not spell-data [severity: minor]
- C++: src/game/Entities/NPCHandler.cpp:157-158 — `trainer_type = cSpells &&
  cSpells->trainerType ? cSpells->trainerType : (tSpells ? tSpells->trainerType : 0)` where
  `TrainerSpellData::trainerType` is 0 unless the loader saw a profession spell in the list
  (ObjectMgr.cpp:8967-8968: `if (IsProfessionSpell(EffectTriggerSpell[0])) data.trainerType =
  2`). The wire value is only ever 0 or 2.
- Rust: crates/world-core/src/world/trainer_ops.rs:84 — `trainer_type:
  u32::from(creature.trainer_type)` (the creature_template column, 0/1/2/3).
- Difference: replayed upstream's derivation over every live trainer's combined spell list
  (Spell.dbc trigger → Effect[1]==SKILL → profession/secondary skill): 53 reachable trainers
  send a different byte. Observable subset: 30 trainertype=2 NPCs whose lists hold only
  recipes (no rank-up spell — e.g. 1676 Finbus Geargrind, 2704 Hanashi, 2737 Durtham Greldon)
  get C++ 0 / Rust 2, flipping the client's `IsTradeskillTrainer()` frame layout. The
  15 pet (3) and 8 mount (1) trainers differ in bytes (C++ sends 0) but both sides are non-2,
  so the layout is the same. (The one reverse case, 11557 Meilosh, is unreachable: type 0,
  trainerclass 0 → both sides refuse every player.)
- Reachability: 30 NPCs observable, 53 on the wire.
- Suggested fix: compute the header as upstream does — 2 if any offered row's
  `EffectTriggerSpell[0]` is a profession spell (misc skill primary/fishing/cooking/first-aid),
  else 0 — either at npc_store load or in `send_trainer_list`.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): SMSG_TRAINER_LIST header type = 2 iff a row's wrapper EffectTriggerSpell[0] is a profession spell, else 0. Commit e51d3b59. Test: world::trainer_ops::tests::the_trainer_list_header_type_comes_from_the_offered_spells.

## F4: No SMSG_BUY_FAILED when a talent reset is unaffordable [severity: minor]
- C++: src/game/Entities/Player.cpp:3762-3766 (`resetTalents`) — `if (GetMoney() < cost) {
  SendBuyError(BUY_ERR_NOT_ENOUGHT_MONEY, nullptr, 0, 0); return false; }`, after which the
  handler (SkillHandler.cpp:54-61) also sends the empty MSG_TALENT_WIPE_CONFIRM.
- Rust: crates/world-core/src/world.rs:39031-39033 (`reset_talents` returns false) +
  38945-38953 (`talent_wipe_confirm` sends only the empty confirm). SMSG_BUY_FAILED exists and
  is used on the vendor path (world.rs:17726-17731) but not here.
- Difference: the client shows "You don't have enough money" upstream; the port fails
  silently (dialog just closes). Input: any player with spent talents and < resetTalentsCost()
  copper confirming the wipe.
- Reachability: every under-funded talent reset.
- Suggested fix: send `SMSG_BUY_FAILED { guid: 0, item: 0, result: CantFindItem/NotEnoughtMoney
  (2) }` from the unaffordable branch before the empty confirm.
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): reset_talents sends SMSG_BUY_FAILED NOT_ENOUGHT_MONEY before the empty confirm. Commit e51d3b59. Test: world::talent::tests::an_unaffordable_talent_wipe_reports_the_missing_money.

## F5: Pet not dismissed by a talent reset [severity: minor]
- C++: src/game/Entities/Player.cpp:3803 (`resetTalents`) — `RemovePet(PET_SAVE_REAGENTS)`
  unconditionally before returning true (comment: "to allow removing of talent related, pet
  affecting auras").
- Rust: crates/world-core/src/world.rs:38998-39084 (`reset_talents`) and the caller
  `talent_wipe_confirm` — no `dismiss_pet` call on this path (rg confirms).
- Difference: after a wipe, upstream despawns the active pet (stale owner-talent effects on
  the pet die with it); the port leaves the pet up, keeping any pet-affecting talent benefits
  until it is re-summoned. Input: hunter with pet out confirms a talent wipe.
- Reachability: every hunter/warlock talent reset with an active pet — routine.
- Suggested fix: call the existing `dismiss_pet`/RemovePet equivalent (reagent-preserving
  save mode) at the end of a successful `reset_talents`.
- Resolution: DEEP fix 2026-10-21: already fixed before minors batch 3 by an earlier commit: reset_talents ends with remove_pet(PetRemoval::Reagents); verified by the batch agent at 226bb24c; verified by the batch agent and (for commits) git merge-base against 226bb24c.

## F6: Untalent visual 14867 cast by the player, not the trainer [severity: minor]
- C++: src/game/Entities/SkillHandler.cpp:63 — `unit->CastSpell(_player, 14867, TRIGGERED…)`
  — caster is the TRAINER, target the player.
- Rust: crates/world-core/src/world.rs:38944 — `cast_state::execute_cast(self, player_guid,
  14867, player_guid, …)` — caster == target == player.
- Difference: the SMSG_SPELL_GO / cast visual for the wipe names the player as caster instead
  of the trainer; observers see the effect originate from the wrong unit. Input: any
  successful talent wipe.
- Reachability: every talent wipe.
- Suggested fix: pass the trainer guid as caster.

# Flagged (needs judgment)
- **Trainer list row order.** C++ `TrainerSpellData::spellList` is a `std::map` → SMSG rows
  ascend by wrapper spell id (entry rows then template rows); the Rust npc_store keeps
  unordered SQL fetch order (npc.rs:552-607, no ORDER BY). Whether the 1.12 client re-sorts
  the services itself is unverified; if it does not, lists render in nondeterministic order.
  Cheap, safe fix (sort rows by spell id at load) vs. live-client verification cost — did not
  confirm client behavior, so flagging rather than confirming.
- **No GetNPCIfCanInteractWith gate (range / hostility / alive) on CMSG_TRAINER_LIST,
  CMSG_TRAINER_BUY_SPELL, MSG_TALENT_WIPE_CONFIRM.** Upstream fronts every handler with
  `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_TRAINER)`; the port checks only
  `npc_flags & TRAINER` (trainer_ops.rs:37, 241; world.rs:38939). Reachable with a vanilla
  client: open the window, be ported/walk away, click Train — the buy still succeeds. This is
  a cross-cutting seam shared by the whole NPC-interaction family (vendors/gossip/bank show
  the same shape) and belongs in one shared helper, not a trainer-local patch — surfacing it
  here rather than silently scoping it out.

# Verified-faithful (checked, holds)
- SMSG_TRAINER_LIST layout (wow_world_messages 0.3.0): guid u64, trainer_type u32, count u32,
  38-byte TrainerSpell records (spell u32, state u8, cost u32, talent_cost u32, first_rank
  u32, reqlevel u8, reqskill u32, reqskillvalue u32, reqspell u32×3), CString greeting —
  field-for-field vs SendTrainerSpellHelper (NPCHandler.cpp:100-127, 170-236).
- SMSG_TRAINER_BUY_SUCCEEDED: guid u64 + spell u32, echoing the requested (wrapper) id — both sides.
- TrainerSpellState wire values Green=0/Red=1/Gray=2 match Player.h:132-138;
  GREEN_DISABLED→GREEN wire conversion is equivalent (Rust never emits it; the buy-side
  free-profession-points gate at trainer_ops.rs:270-274 reproduces the `!= GREEN` refusal).
- resolve_trainer_spell: display chain/first-rank keyed off `EffectTriggerSpell[0]` while
  fit/state use the load-time learnedSpell (prior F5 fix holds); reqLevel resolution
  (provided > 0 as-is, else wrapper spellLevel max fit-level) == ObjectMgr.cpp:8930/8952-8958
  + NPCHandler.cpp:198; the 3-slot reqAbility display fallback (`req?req:prev`,
  `req?prev:0`, third raw) == NPCHandler.cpp:115-126.
- trainer_spell_state: known→Gray, level gate with TradeSkill.GMIgnore.* (defaults
  SEC_CONSOLE=4 both sides, World.cpp:586-587 vs config.rs:1275-1276), chain prev/req gates,
  reqskill (modulo F2), reqAbility[0..3] gates — all branch-for-branch vs Player.cpp:3955-4013.
- Profession rank chains ARE gated: `augment_chains`/`resolve_ability_link`
  (spells.rs:3549-3604) reproduces LoadSpellChains' SkillLineAbility pass including the
  synthesized rank-1 node, so Journeyman-without-Apprentice is correctly RED (refuted my
  "profession chain missing" hypothesis).
- First-rank predicate equivalence: Rust's skill-step==1 heuristic vs upstream's
  chain-rank==1 — exhaustively equal over all 1846 live trainer spells against a full
  replica of LoadSpellChains (talent + ability + spell_chain table); zero mismatches.
- spell_fit_by_class_and_race == IsSpellFitByClassAndRace (Player.cpp:18439-18488) incl.
  NOT_TRAINABLE=0x100 and the reqLevel out-param; the wow_dbc SkillLineAbility column shift
  starts at column 8, race/class/skill/spell columns used here are pre-shift;
  SkillRaceClassInfo is 8 fields in both the crate and the raw DBC (parsed header).
- Upstream's npc_trainer load filters are all no-ops on live data: all 1846 spells exist in
  Spell.dbc, all have Effect[0]==SPELL_EFFECT_LEARN_SPELL, zero are talent ranks, zero
  entry-rows duplicate their template, zero rows belong to non-trainer creatures — so the
  port's filterless load serves an identical row set.
- learned_spell / wrapper_learned_spells: last self-targeted (target 0/1) LEARN_SPELL effect
  wins == ObjectMgr.cpp:8935-8950; buying a multi-teach wrapper learns every effect (the
  Judgement 20271+21084 case), matching the upstream cast of the wrapper.
- Buy path: entry-then-template lookup, fit re-check, state==GREEN, floor(cost*discount),
  money gate, 0xB3 SPELL_VISUAL on trainer + 0x016A SPELL_IMPACT on player, pet-trainer arm.
- Reputation discount: honored −10% plus PvP visualRank>=3 friendly −10% ==
  Player.cpp:18404-18428 (both prior discount fixes hold).
- IsTrainerOf class/pets/mounts arms incl. the mount exalted-reputation bypass; the class
  mismatch gossip ids (4985/1635/10090/4797/4436/5003/328/5836/4913) and pets 3620 all match.
- Mount-trainer refusal silence is faithful: all 8 live mount trainers have TrainerClass=0,
  so upstream's race-menu switch (keyed on TrainerClass!) matches no case and sends nothing —
  Rust's `None` is the same observable (refuted my "missing mount refusal gossip" hypothesis).
- CanTrainAndResetTalentsOf: level>=10 + TRAINER_TYPE_CLASS + class match (talent.rs:120-126).
- resetTalentsCost ladder: 1g/5g/10g, +5g per reset cap 50g, −5g per 30-day month floor 10g
  == Player.cpp:3720-3745 (unit-tested in talent.rs).
- resetTalents sweep: own-class talent tabs only (class-mask gate), rank spells removed,
  UpdateFreeTalentPoints(false), charge + persist cost/time, free wipe skips the ramp.
- MSG_TALENT_WIPE_CONFIRM: cost-confirm popup (trainer guid + resetTalentsCost) from the
  gossip option; empty (0,0) reply on failure — both match SkillHandler.cpp / Player.cpp.
- CMSG_UNLEARN_SKILL: SKILL_FLAG_CAN_UNLEARN=0x020 matches DBCEnums.h:121; the Rust
  mask==0-wildcard difference vs C++'s strict intersection is unreachable (0 of the 23
  CAN_UNLEARN SkillRaceClassInfo rows carry a zero race/class mask); removal drops the line's
  trained spells and zeroes the positional wire slot like SKILL_DELETED.
- Free profession points computed dynamically from known primary skills == the upstream
  counter for the default max of 2 (refund on unlearn is automatic).
- Rust's extra condition_id check on buy (C++ only filters the list) is a no-op: zero
  npc_trainer/npc_trainer_template rows carry condition_id.
- Opcode dispatch present for all five: CMSG_TRAINER_LIST, CMSG_TRAINER_BUY_SPELL
  (server.rs:2408-2419), CMSG_LEARN_TALENT, MSG_TALENT_WIPE_CONFIRM, CMSG_UNLEARN_SKILL
  (server.rs:3713-3730).
- Trainer greeting: per-entry trainer_greeting (491 rows) with session-locale overrides;
  fallback string matches mangos_string entry 51 (LANG_NPC_TAINER_HELLO) verbatim.

# Acknowledged divergences
- Direct spell-learn instead of casting the wrapper (upstream news a `Spell` and runs
  EffectLearnSpell; SpellVisual==222 self-cast arm): multi-effect teach parity is preserved
  via `wrapper_learned_spells`; the extra SMSG_SPELL_START/GO of the wrapper cast is folded
  into the 0xB3/0x016A visual pair both sides send. Documented in trainer_ops.rs.
- Sanctioned deviation (documented in-code, trainer_ops.rs:310-317): SMSG_TRAINER_LIST is
  re-sent after a successful buy to fix the client's wrapper-id recoloring — upstream does not.
- Manager-singleton → npc_store/map-task idioms throughout; MSG_TALENT_WIPE_CONFIRM via the
  typed crate (layout: guid u64 + cost u32, matches).

# Deferred (tracked)
None — the UPSTREAM_SYNC row for "NPC interactions (gossip/trainers/vendors/repair)" is
`partial` with no Missing-owners note, so nothing in this slice is formally deferred.

# Ledger & tag discrepancies
- UPSTREAM_SYNC's `partial` row carries no note describing what is missing; the gaps found
  here (F1-F6, the two flagged seams) are untracked. Suggest the row gain a note once these
  are triaged.
- No wrong provenance tags found in the slice; constants spot-checked against headers
  (CAN_UNLEARN 0x020, NOT_TRAINABLE 0x100, TrainerSpellState 0/1/2, SEC_CONSOLE=4,
  GOLD=10000, MONTH=30d, gossip menu ids, 0xB3/0x016A visual kits) all match.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP surface in this slice; the `#[cfg(feature =
"plugins")]` Eluna-event hooks in reset_talents are additive and behavior-neutral).

# Coverage
- C++ symbols in slice: 11 (HandleTrainerListOpcode, SendTrainerSpellHelper, SendTrainerList,
  HandleTrainerBuySpellOpcode, IsTrainerOf, CanTrainAndResetTalentsOf, GetTrainerSpellState,
  HandleTalentWipeConfirmOpcode, HandleUnlearnSkillOpcode, resetTalents/resetTalentsCost,
  LoadTrainers); mapped via tags/counterparts: 11; missing: none.
- Delegated (gtker wow_world_messages 0.3.0): SMSG_TRAINER_LIST + TrainerSpell,
  SMSG_TRAINER_BUY_SUCCEEDED, MSG_TALENT_WIPE_CONFIRM_Server — serialization read in-crate and
  compared field-by-field to the C++ builders (all match). No dedicated golden byte test;
  e2e coverage exists (bin/vanilla-world/src/e2e.rs:1594, 4584 exercise list + buy).
- Data oracles: live DB (trainer row counts, trainer types, trainerspell/trainerrace,
  condition usage, spell_chain, mangos_string) + raw Spell.dbc/SkillLine.dbc/
  SkillLineAbility.dbc/SkillRaceClassInfo.dbc/Talent.dbc parses (full LoadSpellChains replica).
- Tests run: none (no TEST_CMD provided; workspace build not run for this read-only audit).
- Resolution: DEEP fix 2026-10-21 (fix/deep-min-b3-npc @0b6e8a529, merged to main): Untalent visual 14867 cast by the trainer at the player. Commit e51d3b59. Test: world::talent::tests::the_untalent_visual_is_cast_by_the_trainer.
