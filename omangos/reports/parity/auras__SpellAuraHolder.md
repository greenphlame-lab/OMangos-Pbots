---
area: auras
slice: auras__SpellAuraHolder (AddSpellAuraHolder / RemoveSpellAuraHolder / RemoveAura / SpellAuraHolder stacking, charges, single-target eviction, slot 0xFF)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1-F5 closed; F6/F7 open, both need files outside the fixer's allowed set)
checked: 2026-08-01
---

# Summary
The Rust `AuraBook` faithfully implements the parts of the holder lifecycle the
≤12 ability set exercises: visible positive/negative slot assignment, the hidden
passive slot `0xFF`, refresh-not-stack for a re-applied spell, proc-charge
depletion (`consume_charge` == `DropAuraCharge`), single-target eviction
(`evict_prior_single_target_aura` == the `TRACK_AURA_TYPE_SINGLE_TARGET` loop),
absorb-pool walk, interrupt-flag removal, and field clears on fade. The
`is_single_target_spell` / `is_single_target_spells` heuristics match
`SpellMgr::IsSingleTargetSpell(s)` value-for-value. The model deliberately
collapses the whole `SpellAuraHolder` stack-amount machinery and per-caster
holder multiplicity into a single per-(unit, spell) entry. That collapse is
correct for self-cast buffs and single-caster debuffs, but it diverges from the
C++ in two observable ways once a second caster or a `StackAmount`>0 spell is in
play, and the refresh path keeps the original caster rather than the refresher.
None of these are reachable through the ≤12 content set with confidence, so the
verdict is DIVERGENT but low-reachability; the stacking gap is a major model
omission worth tracking even if dormant.

# Findings

## F1: `SpellAuraHolder::StackAmount` is not modelled at all [severity: major]
- C++: `src/game/Entities/Unit.cpp:4732-4738` and `:4776-4782`
  (`Unit::AddSpellAuraHolder`), `src/game/Spells/SpellAuras.cpp:5418-5490`
  (`ModStackAmount`/`SetStackAmount`). When `aurSpellInfo->StackAmount` is
  non-zero, a re-application (same caster, and also a different caster for a
  non-channeled non-cross-caster-stackable spell) calls
  `foundHolder->ModStackAmount(holder->GetStackAmount(), ...)`: the stack count
  grows up to `protoStackAmount`, each effect's `m_amount` is recomputed as
  `m_stackAmount * baseAmount`, the slot's application byte
  (`UNIT_FIELD_AURAAPPLICATIONS`, via `UpdateAuraApplication`) is rewritten, and
  the duration is refreshed. `RemoveAuraHolderFromStack`
  (`Unit.cpp:5177-5191`) decrements one stack and only removes the holder when
  the count reaches 0.
- Rust: `crates/world-core/src/auras.rs:241-296` (`AuraBook::apply`) — the
  refresh branch resets `expires_at`/`next_tick_at`/`charges` only; there is no
  stack count, no `m_amount` rescale, and no `UNIT_FIELD_AURAAPPLICATIONS`
  write. `SpellTemplate` has no `stack_amount` field (grep of the whole
  workspace for `StackAmount`/`stack_amount` outside item-stack code is empty),
  so the data is not even imported. `slot_fields`
  (`auras.rs:572-591`) and `clear_fields` (`:595-606`) never touch the
  application byte except to zero it on clear.
- Difference: a stacking aura (e.g. Deadly Poison, Lifebloom-class effects,
  Sunder Armor) applied N times shows stack count 1 and single-application
  magnitude instead of N. The client's stack-number overlay
  (`UNIT_FIELD_AURAAPPLICATIONS`) stays at the default. Reachability at ≤12 is
  low — Sunder Armor (rank 1, spell 7386, level 10) is the most plausible
  reachable case and it does carry `StackAmount`; cast it 3× on a target and the
  Rust port shows one application at base armor reduction instead of three
  stacks. Mark this reachable-but-untested rather than dormant.
- Suggested fix: add `stack_amount: u8` to `SpellTemplate` (DBC field
  `StackAmount`), give `ActiveAura` a `stacks: u8`, and on refresh of a
  `stack_amount > 0` spell increment toward the cap, rescale stored
  modifier/periodic `amount` by the new stack count, and write the application
  byte in `slot_fields`. Route the dbscript mode-2 path
  (`world.rs:17418`) and `RemoveAuraHolderFromStack` callers through a
  decrement-one helper instead of full removal.
- Resolution: landed before this dispatch and left unrecorded; re-verified 2026-08-01 against the
  C++ named above, closing the ledger entry. `SpellTemplate::stack_amount`
  (`crates/world-core/src/spells.rs`), `ActiveAura::stacks`
  (`crates/world-core/src/auras.rs:315-318`), the capped increment plus magnitude rescale on refresh
  (`auras.rs:554-568` with `scale_rolled`, `auras.rs:343-346`, tagged
  `SpellAuraHolder::ModStackAmount`), the decrement-one helper `remove_one_stack`
  (`auras.rs:675-706`, tagged `SetStackAmount`, with the periodic-trigger exemption), and the
  `UNIT_FIELD_AURAAPPLICATIONS` byte written as `charges * stacks` (or `stacks`) minus one
  (`auras.rs:1182-1201`, tagged `UpdateAuraApplication`). Tests:
  `auras::tests::stacking_aura_adds_stacks_and_scales_magnitude_up_to_the_cap`,
  `losing_a_stack_leaves_a_periodic_trigger_spell_id_intact`, and the packed-word test at
  `auras.rs:1520`.

## F2: refresh keeps the original caster instead of adopting the refresher [severity: minor]
- C++: `SpellAuras.cpp:5448-5459` (`SetStackAmount`, the `refresh` branch
  reassigns `m_casterGuid = newCaster->GetObjectGuid()`), and for the
  non-stack same-caster path the old holder is removed
  (`Unit.cpp:4771`) and a brand-new holder with the casting caster is added by
  the caller. Either way the live holder ends up attributed to the most-recent
  caster.
- Rust: `crates/world-core/src/auras.rs:257-269` — the refresh branch matches on
  `aura.spell == spell.id` only and mutates the existing entry in place; it
  never updates `caster`. Periodic ticks attribute to `aura.caster`
  (`auras.rs:362`).
- Difference: two players each cast the same DoT/debuff on one mob; in C++ the
  second cast (non-stackable, same-spell, different caster) replaces the holder
  and subsequent ticks credit caster #2. In Rust the first caster keeps
  attribution (kill credit / threat / `+spell-damage` scaling all read the wrong
  caster). Requires two casters on one target with the same spell — unlikely but
  possible in a ≤12 group.
- Suggested fix: in the refresh branch also set `existing.caster = caster` (and,
  once F1 lands, only when the new application out-stacks or matches per the
  `SetStackAmount` `stackAmount >= m_stackAmount` rule).
- Resolution: landed before this dispatch and left unrecorded; re-verified 2026-08-01. The refresh
  branch adopts the refresher in every respect — `existing.caster = caster`, plus
  `cast_item` / `caster_level` / `periodic` / `modifiers`
  (`crates/world-core/src/auras.rs:558-568`). Test:
  `auras::tests::two_casters_stack_a_dot_but_share_a_buff` asserts
  `buffs.first().caster == caster_b`, "the latest caster owns the single holder".

## F3: same-spell different-caster auras that SHOULD stack are merged [severity: minor]
- C++: `Unit.cpp:4776-4787` and `RemoveNoStackAurasDueToAuraHolder`
  (`Unit.cpp:4935-5060`) — `IsSpellStackableWithSpellForDifferentCasters`
  decides whether a different caster's holder coexists as a separate
  `SpellAuraHolder` (separate slot, independent duration/ticks) or replaces.
  Cross-caster-stackable spells get distinct holders.
- Rust: `crates/world-core/src/auras.rs:257` — `apply` finds any entry with the
  same `spell.id` regardless of caster and refreshes it, so a second caster can
  never obtain an independent slot for the same spell id; there is no
  `IsSpellStackableWithSpellForDifferentCasters` analog.
- Difference: a spell flagged cross-caster-stackable in `SpellGroup` data would
  show one instance instead of two. No such spell is confirmed reachable in the
  ≤12 set, so this is effectively dormant, but it is an untracked model gap (not
  named in KNOWN).
- Suggested fix: key the refresh match on `(spell.id, caster)` for
  cross-caster-stackable spells; needs the spell-group stacking table, which is
  itself unmodelled. Reasonable to defer behind a tracked task.
- Resolution: landed before this dispatch and left unrecorded; re-verified 2026-08-01. Exactly the
  suggested shape: `Application::stacks_across_casters`
  (`crates/world-core/src/auras.rs:453-458`, tagged
  `IsSpellStackableWithSpellForDifferentCasters`) narrows the refresh match to
  `aura.spell == spell.id && (!stacks_across_casters || aura.caster == caster)`
  (`auras.rs:545-549`), so a cross-caster-stackable spell gets its own slot per caster. The
  predicate is `spells::stacks_across_casters(spell, target.is_player())`. Test:
  `auras::tests::two_casters_stack_a_dot_but_share_a_buff` (two DoT holders, one buff holder).

## F4: multi-rank no-stack removal (`RemoveNoStackAurasDueToAuraHolder`) has no analog [severity: minor]
- C++: `Unit.cpp:4792-4799` + `:4935-5060` — applying a spell removes
  conflicting lower-rank auras of the same chain (and same-group "unique"
  auras), and refuses to apply when a stronger existing rank is present
  (`IsSimilarExistingAuraStronger`, `IsSpellHigherRankOfSpell` return `false`
  from `AddSpellAuraHolder`).
- Rust: no counterpart. `apply` only refreshes an exact-`id` match; a rank-2
  buff applied over a rank-1 buff lands as a second slot with both active, and a
  rank-1 applied over rank-2 is not rejected.
- Difference: stacking two ranks of the same buff (e.g. two ranks of a +stat
  buff, or downranking over a higher rank) double-applies the modifier where
  C++ keeps exactly one. Reachable only with multi-rank auras
  (`spell_chain`) — the ≤12 set rarely owns two ranks of an aura simultaneously,
  so low reachability, but it is the documented "stacking behavior reachable by
  higher-level multi-rank auras" that KNOWN asks be flagged.
- Suggested fix: on `apply`, when a different-id entry of the same spell chain
  (`first_spell_in_chain`) exists, replace the lower rank and reject the lower
  rank over a higher one. The chain plumbing already exists
  (`SpellStore::first_spell_in_chain`, used at `spells.rs:1034`).
- Resolution: landed before this dispatch and left unrecorded; re-verified 2026-08-01 against
  `Unit::RemoveNoStackAurasDueToAuraHolder` in full. The multirank arm is
  `crates/world-core/src/world/aura_state.rs:601-629`: same-caster entries whose
  `first_spell_in_chain` matches the incoming spell are collected, the application bails outright
  when any of them out-ranks the newcomer (`chain_rank_depth(other) > incoming_rank`, upstream's
  `IsSpellHigherRankOfSpell(existing, incoming) → return false`), and otherwise every lower rank is
  removed (upstream's `unique = personal = true` → `RemoveAurasByCasterSpell`). The spell-group
  (`UNIQUE` / `UNIQUE_PER_CASTER`) arm and `IsSimilarExistingAuraStronger` follow immediately at
  `aura_state.rs:630-665`. The sub-arms of the same C++ function that are still absent are filed
  separately as F6 below rather than left folded into this entry.

## F5: `UpdateAuraDuration` was sent for hidden-slot holders, and read permanence off a zero duration [severity: minor] — **FIXED**

Found 2026-08-01 while fixing `dbc__DBCStores#F1`; the two halves are the same conflation.

- C++: `SpellAuraHolder::UpdateAuraDuration` (`SpellAuras.cpp:5971-5983`) opens
  `if (GetAuraSlot() >= MAX_AURAS || m_isPassive) return;` and then sends `GetAuraDuration()` — an
  `int32`, so a permanent holder puts `-1` (0xFFFFFFFF) on the wire and a holder whose duration
  computed to `0` puts `0`.
- Rust: `crates/world-core/src/world/aura_state.rs:291-304` (pre-fix) mapped `duration_ms == 0` to
  `u32::MAX` unconditionally, and had no slot guard.
- Difference: (a) a holder overflowing into the hidden slot `0xFF` still got an
  `SMSG_UPDATE_AURA_DURATION` naming slot 255 — upstream sends nothing, and the value would not
  identify one aura anyway since several holders share `0xFF`; (b) the eight zero-duration spells
  from `dbc__DBCStores#F1` reported the permanent `-1` for the one tick they live instead of `0`.
- Resolution: `send_aura_duration` (`crates/world-core/src/world/aura_state.rs:291-315`) now
  early-returns on `slot >= auras::MAX_AURAS` and derives permanence from the stored
  `ActiveAura::expires_at` of the aura in that slot rather than from `duration_ms == 0`, so a
  permanent holder still reports `-1` and a zero-length one reports `0`. `MAX_AURAS` was widened
  from private to `pub(crate)` (`crates/world-core/src/auras.rs:18`); its value 48 was re-checked
  by number against `SpellAuraDefines.h:22`. The signature is unchanged, so the two callers outside
  this dispatch's allowed files (`world.rs:41355` login restore, `resurrect_ops.rs:506`) keep their
  behaviour: a restored permanent holder has no deadline and still reports `-1`. Covered by the
  `-p world-core` suite (1221 passed) — no unit test of its own, since `send_aura_duration` needs a
  live `MapState`.

## F6: the remaining arms of `RemoveNoStackAurasDueToAuraHolder` [severity: minor]

Split out of F4 on 2026-08-01 so closing F4's multirank arm does not silently swallow them.

- C++: `Unit::RemoveNoStackAurasDueToAuraHolder` (`Unit.cpp:4935-5060`) also implements, in this
  order: the passive/`IsPassiveSpellStackableWithRanks` early-out; the "passive non-stackable only
  vs another rank, and only for the same caster" filter; the mutual `GetTriggeredBy()` guard (an
  aura must not remove the aura that triggered it, nor be removed by it); `SPELL_ATTR_EX_AURA_UNIQUE`
  as a uniqueness source for a same-id holder; the diminishing-returns group as a uniqueness source
  (`drGroup == existingDrGroup && drGroup != DIMINISHING_LIMITONLY`); the cast-item guard on the
  multirank arm (`if (itemGuid != existing->GetCastItemGuid()) continue;` — what lets two weapon
  enchants coexist); the `IsSpellCanAffectSpell(triggeredBy, existing)` talent-trigger skip; and the
  `IsSpellWithCasterSourceTargetsOnly` exemption that lets a self-only spell skip the
  stronger-rank checks entirely.
- Rust: `crates/world-core/src/world/aura_state.rs:601-665` implements the multirank arm (F4) and
  the spell-group arm; none of the above are present. The cast-item guard in particular is not
  reached today because the multirank scan is same-caster-only and item-cast holders are passive
  (they take `apply_passive`), but that is a coincidence of the current call graph, not a port.
- Difference: not observable through any measured spell today (the DR-group and AURA_UNIQUE arms
  need the diminishing-returns model, which is unported; the triggeredBy guards need
  `SpellAuraHolder::m_triggeredBy`, which the port does not carry). Recorded so the gap is tracked
  rather than implied-closed by F4.
- Suggested fix: port them alongside the diminishing-returns model and a `triggered_by` field on
  `ActiveAura`; not attempted here (would need the DR slice, out of this dispatch's files).

Verification pass 2026-08-02 (P1). The "Rust:" bullet above is STALE — it predates the
`SpellStacker` port. Re-read against `aura_state.rs` `no_stack_removals` and `Unit.cpp:4935-5060`,
five of the eight arms are PORTED and now pinned; three remain blocked. Constants re-checked by
number: `SPELL_ATTR_IS_ABILITY` 0x10 (SpellDefines.h:34), `SPELL_ATTR_PASSIVE` 0x40 (:36),
`SPELL_ATTR_EX_AURA_UNIQUE` 0x800 (:77), `SPELL_ATTR_EX3_DOT_STACKING_RULE` 0x80 (:145),
`SPELL_EFFECT_APPLY_AREA_AURA_PARTY` 35 (SpellEffectDefines.h:61) — pinned by
`the_no_stack_attribute_numbers_match_the_upstream_enums`.

- PORTED, pinned this pass: the passive/`IsPassiveSpellStackableWithRanks` early-out
  (`aura_state.rs:774`, `a_passive_that_grants_no_aura_at_all_skips_the_whole_pass`); the passive
  non-stackable filter's same-caster-only and `SPELL_EFFECT_APPLY_AREA_AURA_PARTY` clauses
  (`:823-836`, `another_casters_passive_survives_unless_the_newcomer_is_a_party_area_aura`);
  `SPELL_ATTR_EX_AURA_UNIQUE` on a same-id holder (`:843-845`,
  `an_aura_unique_spell_is_one_per_target_even_when_it_stacks_per_caster`); the
  `IsSpellWithCasterSourceTargetsOnly` exemption (`:887-889`,
  `a_self_only_downrank_is_not_refused_by_its_stronger_rank`). Each pin was mutation-checked: with
  its arm removed it is the ONLY failing test in the crate.
- PORTED, already pinned: the cast-item guard on the multirank arm (`:872-876`,
  `an_item_cast_rank_only_displaces_a_rank_from_the_same_item`). The filter's "only against another
  rank" clause is pinned by `a_passive_and_an_active_of_the_same_shape_coexist`, whose provenance
  tag pointed at `SpellStacker::IsSpellStackableWithSpell` — the fixture never reaches the rule
  table, so the tag was corrected to the filter's `IsSpellAnotherRankOfSpell` `continue`.
- Reachability, measured against `vanilla.spell_template` on 2026-08-02: the same-id
  `AURA_UNIQUE` arm is DEAD against shipped data. 90 spells carry `AURA_UNIQUE`, 8 carry
  `SPELL_ATTR_EX3_DOT_STACKING_RULE`, and zero carry both — without the stacking rule the two
  casters' copies are already non-stackable, so `AddSpellAuraHolder`'s same-spell-id loop (this
  port: the refresh path) removes the standing holder before the pass runs.
- BLOCKED, needs files outside `aura_state.rs`: the mutual `GetTriggeredBy()` guard (`:4988-4991`)
  and the `IsSpellCanAffectSpell(triggeredBy, existing)` skip (`:5030-5031`). Both need
  `SpellAuraHolder::m_triggeredBy`, which upstream fills from `Spell::m_triggeredBySpellInfo`
  (`Spell.cpp:1449`) — a DIFFERENT field from `m_triggeredByAuraSpell`, the only one this port
  models (`cast_state.rs:55 triggered_by_aura`). Needs a `triggered_by` field on `ActiveAura`
  (`crates/world-core/src/auras.rs`), a per-cast field on `CastState`
  (`crates/world-core/src/world/cast_state.rs`) written by the cast path
  (`crates/world-core/src/world.rs`), and a new argument to `no_stack_removals`. The predicate
  itself is already available: `IsSpellCanAffectSpell` is `SpellStore::affect_mask`
  (`spells.rs:1940`) + `IsFitToFamilyMask`. Landing only the field would be a partial handler
  nobody writes, so nothing was shipped.
- BLOCKED, and the stated reason was wrong: the diminishing-returns arm (`:5006-5012`). The oracle
  DOES have a DR model (`GetDiminishingReturnsGroupForSpell`, `SpellMgr.cpp:2636`); it is this port
  that carries none. It cannot be recomputed inside the pass — upstream pins each holder's group at
  cast time (`Spell.cpp:1450` `setDiminishGroup(target->diminishGroup)`) from
  `Spell::CanSpellDiminish()` (caster player-controlled / `IsCreatureDRSpell`), the miss condition
  and the triggered flag, none of which survive on the holder here. Needs a DR group on `ActiveAura`
  plus the DR slice. The in-file comments claiming "1.12 has no DR system" were corrected.
- Adjacent divergence found while verifying, NOT part of this finding: `apply_spell_auras` routes
  every passive to `AuraBook::apply_passive` before the no-stack pass
  (`aura_state.rs:497`), and `apply_passive` runs no no-stack logic at all
  (`crates/world-core/src/auras.rs:633`). Upstream calls
  `RemoveNoStackAurasDueToAuraHolder` for passive holders too, so a passive that DOES apply an aura
  (a talent rank-up) should drop its lower rank and here does not. That also makes this finding's
  first arm and the `SPELL_ATTR_IS_ABILITY` sub-clause unreachable in the port's call graph — both
  are pinned in their reference shape, not for observable behaviour. Worth its own finding.
- Status 2026-08-02: **the report text above is STALE** — "none of the above are present" predates the
  2026-08-02 `SpellStacker` port. Re-read arm by arm against `Unit.cpp:4935-5060`, **five of the eight
  arms are PORTED**: the passive / `IsPassiveSpellStackableWithRanks` early-out (`aura_state.rs:774`),
  the passive non-stackable filter including its `IS_ABILITY` and `AREA_AURA_PARTY` sub-clauses
  (`:823-836`), `SPELL_ATTR_EX_AURA_UNIQUE` on a same-id holder (`:843-845`), the cast-item guard
  (`:872-876`), and the `IsSpellWithCasterSourceTargetsOnly` exemption (`:887-889`).
  Four of those five were UNPINNED and now have tests. They are **green-on-arrival pins, not fixes** —
  no red was obtainable from unfixed code and none is claimed. Each was instead MUTATION-CHECKED: with
  its arm deleted, it is the only failing test in the crate. A fifth test pins the attribute numbers
  0x10 / 0x40 / 0x800 / 0x80 / 35 by value.
  **Three arms remain BLOCKED**, and one previous explanation was wrong. Arms 3 and 7 (the mutual
  `GetTriggeredBy()` guard, and the `IsSpellCanAffectSpell(triggeredBy, existing)` skip) need
  `SpellAuraHolder::m_triggeredBy` — a `triggered_by` field on `ActiveAura` (`crates/world-core/src/auras.rs`),
  a per-cast field in `world/cast_state.rs`, and a write from the cast path in `world.rs`. Note the
  predicate itself is NOT missing: `IsSpellCanAffectSpell` is `SpellStore::affect_mask` (`spells.rs:1940`)
  plus a family-mask fit. Arm 5 (diminishing-returns group as a uniqueness source) needs a DR group on
  `ActiveAura` written at cast time — it cannot be recomputed inside the pass, because upstream pins it
  from `CanSpellDiminish()`, the miss condition and the triggered flag at cast time.
  **Correction to a previous pass's reason for arm 5**: it claimed the oracle has no DR model. The
  oracle DOES — `GetDiminishingReturnsGroupForSpell` (`SpellMgr.cpp:2636`). It is THIS PORT that has
  none. The stale "1.12 has no DR system" comments at `aura_state.rs:746` and `:853` were corrected.
- Reachability, measured 2026-08-02: arm 4 is dead against shipped data — 90 spells carry `AURA_UNIQUE`
  and 8 carry `DOT_STACKING_RULE`, but ZERO carry both, and without the latter the pre-loop has already
  removed the holder. Arms 1 and the `IS_ABILITY` sub-clause are dead in this port's call graph for a
  different reason, which is filed separately as `#F9`.

- Status 2026-08-02, second attempt: **all three remaining arms are ported. Eight of eight.** Both
  blockers were removed rather than worked around.

  **The `m_triggeredBy` model (arms 3 and 7).** `ActiveAura` gained `triggered_by: Option<u32>`
  (crates/world-core/src/auras.rs), fed through `auras::Application` and `AuraBook::apply_passive`
  from a new per-cast `CastState::triggered_by` (crates/world-core/src/world/cast_state.rs), scoped
  exactly like the existing `cast_item`: set around the nested cast and restored after, and carried
  to impact on `TravelingLanding` for a projectile. It is written at ONE place — the
  `TRIGGER_SPELL | TRIGGER_MISSILE` arm of `apply_world_effects` (crates/world-core/src/world.rs),
  which sets it to the parent spell's id around the nested `execute_cast`. That is faithful in the
  strong sense: grepping the reference, only THREE call sites in the whole tree pass a non-null
  `triggeredByParent` — `SpellEffects.cpp:1645` (`EffectTriggerSpell`), `:1683`
  (`EffectTriggerMissileSpell`) and one scripted random-spell dummy at `:625` — so `m_triggeredBy` is
  `nullptr` for an ordinary cast, a proc, an item use and a login restore, and the port now matches
  that exactly (the persisted-aura restore sets `None`, mirroring `Player::_LoadAuras`'
  `CreateSpellAuraHolder(spellproto, this, this)` with no `triggeredBy`).
  Arm 3 (`Unit.cpp:4988-4991`) and arm 7 (`:5030-5031`) then port literally; arm 7's predicate is
  the new `SpellStore::is_spell_can_affect_spell(spell_id, other)` = any of the three
  `GetSpellAffectMask` slots overlapping the other spell's family flags.

  **The diminishing-returns model (arm 5).** Ported, in `crates/world-core/src/spells.rs`:
  `DiminishingGroup` (all 19 `SharedDefines.h:1610-1638` variants),
  `diminishing_group_for_spell(spell, triggered)` (`SpellMgr.cpp:2636` arm for arm — the four
  explicit family branches, then `all_spell_mechanic_mask` = `GetAllSpellMechanicMask`, with the two
  `triggered` splits and the knockout/sap merge), `is_creature_dr_spell` (`SpellMgr.cpp:2785`) and
  `can_spell_diminish` (`Spell.cpp:1659`). `ActiveAura` gained `diminish_group`, pinned AT CAST TIME
  in `apply_spell_auras` from the caster's `UNIT_FLAG_PLAYER_CONTROLLED`, the triggered condition
  (`m_triggeredByAuraSpell != nullptr || (m_IsTriggeredSpell && m_CastItem)`, read from
  `CastState::triggered_by_aura` plus a new `CastState::triggered`), and the hit — reaching
  `apply_spell_auras` at all IS the reference's `missCondition == SPELL_MISS_NONE`. A passive holder
  gets `None`, matching upstream (a passive apply never runs `Spell::AddUnitTarget`).
  Only the uniqueness half of the DR model is used; duration shortening (`ApplyDiminishingToDuration`
  / `IncrDiminishing`) is a separate slice and is NOT claimed here.

  Constants re-checked BY NUMBER against `SharedDefines.h:353-383` and pinned in
  `spells::tests::the_diminishing_returns_table_matches_the_reference_arm_for_arm`: CHARM 1,
  DISARM 3, FEAR 5, ROOT 7, SILENCE 9, SLEEP 10, STUN 12, FREEZE 13, KNOCKOUT 14, POLYMORPH 17,
  BANISH 18, HORROR 24, SAPPED 30 — plus BLEED 15 asserted to have NO group, and the family masks
  0x200000 (Kidney Shot), 0x1000000 (Blind), 0x8 (Freezing Trap), 0x80000000 (warlock), 0x2
  (Hamstring). `only_player_controlled_casters_and_two_named_creature_spells_diminish` pins
  `IsCreatureDRSpell` = {31480, 36924} (both TBC ids, hence inert against 1.12 data — ported by
  number so the predicate is not silently "always false").

  Three tests in `crates/world-core/src/world/aura_state.rs`, each RED-then-GREEN with its own arm
  mutated out:
  - `a_holder_never_removes_the_aura_that_triggered_it_nor_is_removed_by_it` (arm 3) — RED:
    `assertion left == right failed: an aura must not be removed by the aura it triggered / left:
    NoStackOutcome { removals: [NoStackRemoval { spell: 4001, caster: None }], blocked: false } /
    right: NoStackOutcome { removals: [], blocked: false }`
  - `two_holders_of_one_diminishing_returns_group_cannot_coexist` (arm 5) — RED:
    `assertion left == right failed: the shared DR bucket evicts the standing holder / left: [] /
    right: [NoStackRemoval { spell: 4101, caster: None }]`. Also pins that DIFFERENT buckets coexist
    and that `DIMINISHING_LIMITONLY` is excluded.
  - `a_talent_triggered_holder_spares_the_auras_that_talent_affects` (arm 7) — RED:
    `assertion left == right failed: the triggering talent affects the standing spell, so it is
    spared / left: NoStackOutcome { removals: [NoStackRemoval { spell: 4201, caster: None }],
    blocked: false } / right: NoStackOutcome { removals: [], blocked: false }`. Also pins that a
    talent affecting something else spares nothing.
  Each test carries a control assertion proving the pair WOULD have been evicted without the arm, so
  the green is not vacuous. The stale "NOT PORTED (auras__SpellAuraHolder#F6)" comments in
  `no_stack_removals` are gone.
- Resolution: FIXED — **eight of eight arms.** Both blockers were removed rather than routed around.
  `ActiveAura` gained `triggered_by` and `diminish_group`, fed from new per-cast `CastState::triggered_by`
  / `triggered`, scoped exactly like the existing `cast_item` and carried on `TravelingLanding`. Written
  at ONE site, and that is faithful: only three reference call sites in the whole tree pass a non-null
  `triggeredByParent` (`SpellEffects.cpp:1645`, `:1683`, `:625`). Note the predicate itself was never
  missing — `IsSpellCanAffectSpell` is `SpellStore::affect_mask` plus a family-mask fit.
  The diminishing-returns model is now ported: `DiminishingGroup` (19 variants),
  `diminishing_group_for_spell` (`SpellMgr.cpp:2636`, arm for arm), `all_spell_mechanic_mask`,
  `is_creature_dr_spell`, `can_spell_diminish`. An earlier pass had claimed arm 5 was blocked because
  the oracle has no DR model; it does, and it is this port that had none.
  Constants pinned BY NUMBER: CHARM 1, DISARM 3, FEAR 5, ROOT 7, SILENCE 9, SLEEP 10, STUN 12, FREEZE 13,
  KNOCKOUT 14, POLYMORPH 17, BANISH 18, HORROR 24, SAPPED 30, with BLEED 15 asserted groupless.
  Three tests, each RED with its own arm mutated out, and each carrying a CONTROL assertion proving the
  pair WOULD have been evicted — so a test cannot pass by the pair simply never meeting.

## F7: the persisted `character_aura.remaining_ms` cannot tell a permanent holder from an elapsed one [severity: minor]

Found 2026-08-01 while fixing `dbc__DBCStores#F1`.

- C++: `Player::_SaveAuras` (`Player.cpp:16049-16050`) writes `GetAuraMaxDuration()` and
  `GetAuraDuration()` as `int32`, so a permanent holder is stored as `-1`; `_LoadAuras`
  (`Player.cpp:14831-14837`) then keys the offline-decay skip on `remaintime != -1` and hands the
  value to `SetLoadedState`, which restores permanence.
- Rust: the snapshot at `crates/world-core/src/world.rs:62551-62558` and `:62675-62682` computes
  `left = aura.expires_at.map_or(0, |at| at.saturating_duration_since(now)…)`, i.e. **0** both for a
  permanent holder (no deadline) and for a holder whose deadline has already passed. The restore at
  `world.rs:41355` feeds that back through `AuraBook::apply`, whose `permanent = duration_ms == 0`
  reading then makes BOTH permanent. `character_aura.remaining_ms` is `integer NOT NULL DEFAULT 0`
  (`crates/db/migrations/characters/0006_character_auras.sql:15`), so it can hold `-1`.
- Difference: an aura that expired between the last snapshot and logout comes back permanent
  instead of not coming back at all. Narrow (the snapshot runs on the save cadence, and
  `process_auras` normally reaps such an aura first), but it is the same 0-means-two-things defect
  `dbc__DBCStores#F1` fixed one layer up, and it is why `AuraBook::apply` had to keep the
  `duration_ms == 0` reading as a compatibility wrapper.
- Suggested fix: store `-1` for a holder with no deadline (the column is signed), read it back as
  the permanence flag, and switch the restore to `AuraBook::apply_holder(&application, remaining ==
  -1, now)` — after which `AuraBook::apply` can be deleted outright and the offline-decay skip
  (`remaintime != -1`) can be ported too.
- ESCALATION: needs `crates/world-core/src/world.rs` (snapshot + restore) and
  `crates/world-core/src/entities/player/auras.rs`; neither is in this dispatch's allowed files, so
  NOT APPLIED.
- Resolution: FIXED — `StoredAura.remaining_ms` widened `u32 -> i32` with `StoredAura::PERMANENT` /
  `is_permanent()`, the load passing the signed value straight through, both snapshot sites writing
  `PERMANENT` for `expires_at == None`, and the restore switching from `AuraBook::apply` to
  `apply_holder(&app, saved.is_permanent(), now)`.
  Premise verified: `_SaveAuras` writes `addInt32(GetAuraDuration())` = `-1` for a permanent holder and
  `_LoadAuras` reads it back as `int32`, and `IsSaveToDbHolder` DOES persist permanent non-passive
  holders (only eight world-buff ids are excluded), so `-1` really reaches the column. No migration
  needed — the column was already signed — and no `.sqlx` change, since the query text is byte-identical
  and both bound parameters were already `i32`.
- **A second write path the finding did not scope, and skipping it would have caused a REGRESSION**: the
  eager insert (`save_aura`, called from `aura_state.rs:685` with `applied.duration_ms`) also writes `0`
  for a permanent holder. Flipping only the snapshot would have made a crash-recovered permanent aura
  come back with an already-elapsed deadline. Handled inside `save_aura`, with the degenerate
  no-`SpellDuration.dbc`-row case documented as safe (the expiry sweep deletes its row long before any
  reload). The honest version is a `save_aura(..., remaining_ms: i32)` signature change plus one line in
  `aura_state.rs`; recorded as a follow-up rather than left implicit.
- `AuraBook::apply` was NOT deleted, contrary to the finding's suggestion — `spells.rs` and ~25 tests
  still use it. Its doc no longer claims to encode the persistence convention.
- Still unported and NOT this finding's difference: the offline-decay skip
  (`remaintime != -1 && ... timediff`). The port has no offline aura decay at all — a separate feature.
  RED was reduced to the `0` case, since `remaining_ms: -1` cannot compile against `u32`:
  `remaining_ms == 0 is an ELAPSED holder, not a permanent one`.

## F8: passive holders skip the no-stack pass entirely, so a passive rank-up keeps its lower rank [severity: minor]
Filed 2026-08-02 while pinning `#F6`'s ported arms. Found because two of those arms measured as dead
in this port's call graph even though they are correctly implemented — the reason is upstream of them.
- C++: `Unit::AddSpellAuraHolder` runs `RemoveNoStackAurasDueToAuraHolder` for EVERY holder, passive
  included. That is precisely why the function opens with a passive-specific early-out
  (`Unit.cpp:4945-4950`, `IsPassiveSpellStackableWithRanks`) and carries a passive non-stackable filter
  (`:4975-4986`) — those arms exist because passives reach the pass.
- Rust: `apply_spell_auras` (`crates/world-core/src/world/aura_state.rs:497`) short-circuits every
  passive to `AuraBook::apply_passive`, and `apply_passive` (`crates/world-core/src/auras.rs:633`) runs
  no no-stack logic at all. So the two passive arms in `no_stack_removals` are correctly written and
  unreachable.
- Difference: a passive talent rank-up should drop its lower rank and does not — both ranks stay in the
  book and both sets of modifiers apply. Wrong direction (over-granting), and silent.
- Reachability: NOT measured. Needs a count of passive spells that form rank chains and are reachable
  as talents. Measure before prioritising — but note the failure mode is stat inflation, which players
  notice and nobody reports as a bug.
- Suggested fix: route passive holders through the no-stack pass rather than around it, which is what
  makes `#F6`'s already-ported passive arms live. Check first whether `apply_passive` exists to avoid a
  cost the pass would impose; if so, run the pass and keep the cheap path for the no-conflict case.
- Owner slice: `crates/world-core/src/world/aura_state.rs` + `crates/world-core/src/auras.rs`.
- Resolution: FIXED — the no-stack block in `apply_spell_auras` is hoisted ABOVE the passive
  short-circuit, and nothing else moved. `RemoveNoStackAurasDueToAuraHolder` opens with
  `IsPassiveSpellStackableWithRanks` (`Unit.cpp:4945`) and carries a passive non-stackable filter
  (`:4975`) precisely BECAUSE passives reach it.
  No extra cheap-path gate was added: the one the task suggested already exists inside
  `no_stack_removals` as the `is_passive_spell_stackable_with_ranks` early-out, and adding a second
  would have been unfaithful.
  `#F6`'s two passive arms are now live, which is what makes them reachable at all, and the downrank is
  refused too.
  RED: `the lower passive rank must go — both ranks means both sets of modifiers /
  left: [90101, 90102] / right: [90102]`.

# Acknowledged divergences
- Refresh-not-stack for the same spell/same caster (no `StackAmount`):
  `auras.rs:256-269` faithfully mirrors `Unit.cpp:4770-4772`
  (`RemoveSpellAuraHolder(foundHolder, AURA_REMOVE_BY_STACK)` then re-add =
  duration/charges reset on a kept slot). Matches; charges reset to
  `spell.proc_charges` (`auras.rs:264`).
- Passive auras in hidden slot `0xFF`: `PASSIVE_SLOT` (`auras.rs:137`),
  `apply_passive` (`:304-332`), and the no-field-write guards in
  `slot_fields`/`clear_fields` mirror passive holders skipping the visible
  slots. Re-application is a no-op (`auras.rs:316`), matching the passive
  re-cast path.
- Single-target eviction: `evict_prior_single_target_aura`
  (`world.rs:14541-14564`) + `auras_cast_by` (`auras.rs:557-567`) reproduce the
  `TRACK_AURA_TYPE_SINGLE_TARGET` loop (`Unit.cpp:4801-4857`) deriving the
  tracked set from live state instead of a `TrackedAuraTargetMap` cache; the
  `itr_targetGuid == self` skip is captured by the `prior_target != target`
  filter. `is_single_target_spell(s)` (`spells.rs:1025-1046`, `:1396-1421`)
  match `SpellMgr::IsSingleTargetSpell(s)` (`SpellMgr.h:2231-2283`) value for
  value, including the player-only family/flag gate and Hunter `MOD_STALKED`
  case.
- Proc charges: `consume_charge` (`auras.rs:415-428`) == `DropAuraCharge`
  (`SpellAuras.cpp:5750-5769`): `charges == 0` never depletes, decrement,
  returns whether it reached 0; caller removes on `true`. Dbscript modes 0/1/2
  (`world.rs:17394-17419`) route correctly.
- Absorb walk: `absorb` (`auras.rs:451-484`) mirrors the
  `mod->m_miscvalue & schoolMask` school gate of
  `CalculateDamageAbsorbAndResist`; oldest-first, reports depleted pools.
- Interrupt-flag removal: `interrupted` (`auras.rs:375-395`) ==
  `RemoveAurasWithInterruptFlags` (`Unit.cpp:5225`).
- Dispel/expire/scripted removal: `remove_spell` (`auras.rs:431-439`) and the
  world `remove_aura` (`world.rs:29938-29949`) reproduce
  `RemoveSpellAuraHolder`'s map erase + per-aura cleanup + field clears +
  side-effect undo (`on_aura_removed`, modifier refresh).

# Deferred (tracked)
None of these findings are listed under "Missing — owners" in KNOWN. KNOWN names
charges, single-target eviction, and passive slot `0xFF` as implemented (all
confirmed). The stacking machinery (F1, F3, F4) and refresher-caster adoption
(F2) are NOT mentioned in KNOWN, so per the classification rules they are
untracked gaps (findings), not deferred items — see Ledger discrepancies.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md Spells/auras row is `partial`; KNOWN enumerates the
  implemented surface but does not record the `StackAmount` omission. Proposed
  doc edit (NOT applied): add to the partial-port note an explicit
  "Missing — `SpellAuraHolder` stack amount (`ModStackAmount`/`SetStackAmount`,
  `UNIT_FIELD_AURAAPPLICATIONS`), cross-caster holder multiplicity, and
  `RemoveNoStackAurasDueToAuraHolder` multi-rank conflict resolution — owner:
  TBD" so F1/F3/F4 become tracked rather than untracked gaps. F1 in particular
  is reachable (Sunder Armor rank 1, spell 7386, level 10) and should carry a
  named task.
- Module tag `auras.rs:3` claims `SpellAuraHolder` slot management; the slot
  management present is faithful but the holder's stack-amount state is absent —
  the tag overstates coverage. Minor; covered by the doc edit above.
- No mis-valued constants found. `PASSIVE_SLOT = 0xFF`, `MAX_AURAS = 48`,
  `MAX_POSITIVE_AURAS = 32`, `AFLAG_POSITIVE = 0x05`, `AFLAG_NEGATIVE = 0x08`,
  and the `AURA_*` kind numbers were checked against SpellAuraDefines.h /
  SpellAuraDefines usage and match.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/Anticheat/extractor symbols in
this slice).

# Coverage
- C++ symbols in slice: AddSpellAuraHolder, RemoveSpellAuraHolder, RemoveAura,
  RemoveAuraHolderFromStack, ModStackAmount, SetStackAmount, DropAuraCharge,
  IsSingleTargetSpell(s), RemoveNoStackAurasDueToAuraHolder, the
  TRACK_AURA_TYPE_SINGLE_TARGET loop, RemoveAurasWithInterruptFlags,
  Calculate*AbsorbAndResist (absorb walk). Mapped via tags/symbol search: all
  except ModStackAmount/SetStackAmount/StackAmount (F1 — genuinely absent) and
  RemoveNoStackAurasDueToAuraHolder (F4 — genuinely absent).
- Delegated (wow_srp/gtker): none — this is hand-written engine state, no wire
  layout in the slice beyond the indexed `UNIT_FIELD_AURA*` writes, which are
  covered by the unit values_update path (out of this slice).
- Tests run: `cargo nextest run -p world-core --no-run` — compiled clean. The
  module's unit tests (refresh-not-stack, charge depletion, single-school
  absorb, slot round-trip, proc trigger) all build; none exercise StackAmount
  (consistent with F1 being unmodelled).
