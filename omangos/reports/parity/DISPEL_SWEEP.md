# DISPEL / aura-removal parity sweep (CMaNGOS classic 1.12.1 → OMaNGOS)

Summary: Our `dispel()` is a drastically simplified stub of vanilla `Spell::EffectDispel`.
It (1) ignores the dispel-type mask entirely, (2) always treats the cast as friendly so
offensive dispels (Purge / Dispel Magic on an enemy) do nothing useful, (3) hardcodes the
dispel count to 1 instead of using the effect base points, (4) removes whole aura holders
instead of stack-by-stack, and (5) sends no SMSG_SPELLDISPELLOG. The one omission that IS
faithful: vanilla rolls no dispel-resist chance by default (miss_chance starts at 0; only
SPELLMOD_RESIST_DISPEL_CHANCE — a caster-side mod absent from classic data — can raise it).

ORACLE references:
- src/game/Spells/SpellEffects.cpp:2470 Spell::EffectDispel
- src/game/Spells/SpellEffects.cpp:2524 Spell::ProcessDispelList
- src/game/Spells/SpellEffects.cpp:2580 Spell::EvaluateResultLists
- src/game/Spells/SpellAuras.cpp:5810 SpellAuraHolder::IsDispellableByMask
- src/game/Spells/SpellMgr.h:1508 GetDispellMask
- src/game/Globals/SharedDefines.h:403 enum DispelType, :418 DISPEL_ALL_MASK
- src/game/Entities/Unit.cpp:5096 Unit::RemoveAuraHolderDueToSpellByDispel

OURS:
- crates/world-core/src/world.rs:21177 DISPEL effect arm
- crates/world-core/src/world.rs:21628 fn dispel()
- crates/world-core/src/world.rs:49704 fn remove_aura()
- crates/world-core/src/auras.rs:179 ActiveAura::is_positive()
- crates/world-core/src/spells.rs:352 SpellTemplate.dispel

---

## Finding 1 — Dispel-type mask filtering is absent
SEVERITY: High
ORACLE: SpellEffects.cpp:2484 / SpellAuras.cpp:5812
  `uint32 dispelMask = GetDispellMask(DispelType(m_spellInfo->EffectMiscValue[eff_idx]));`
  `IsDispellableByMask`: `if ((1 << GetSpellProto()->Dispel) & dispelMask)` — only auras
  whose own `SpellEntry::Dispel` matches the casting spell's EffectMiscValue mask are
  eligible. GetDispellMask returns `1 << dispel`, or DISPEL_ALL_MASK (magic|curse|disease|
  poison) for DISPEL_ALL=7.
OURS: world.rs:21630 `let _ = dispel_type; // the data's low-level dispels are type-agnostic`
  The dispel type (EffectMiscValue, correctly read at world.rs:21084 and passed in as `misc`)
  is explicitly discarded. The candidate filter (world.rs:21635) uses only polarity, and
  `ActiveAura` (auras.rs:138) does not even store the aura's DispelType — it would have to
  look up each aura's `SpellTemplate.dispel` (spells.rs:352, which IS loaded).
VERDICT: DIVERGE. Concrete: Cure Poison (DISPEL_POISON=4) cast on a target carrying a Magic
  buff and a Poison debuff will, in our code, strip whichever of those happens to sit in the
  matching polarity slot regardless of school — and on a friendly target it removes a debuff
  that may be Magic/Disease/Curse rather than only the Poison. The comment's claim that the
  low-level cleanses are "type-agnostic" is false: Cure Poison, Cure Disease, Remove Curse,
  Abolish Poison, Dispel Magic, Purify, Cleanse all carry distinct DISPEL_* MiscValues and
  vanilla filters on them.

## Finding 2 — Offensive (hostile) dispels are not handled; polarity is hardcoded
SEVERITY: High
ORACLE: SpellAuras.cpp:5814-5822. For DISPEL_MAGIC the eligibility is polarity-aware via the
  caster's stance toward the aura's owner:
  `bool positive = IsPositive(); if (positive == caster->CanAssistSpell(GetTarget(), spellInfo))
   if (positive || !IsCharm()) return false;`
  i.e. you may NOT remove a positive aura from a friend, nor a negative aura from a foe;
  the inverse (positive off a foe = Purge/offensive Dispel Magic, negative off a friend =
  Cleanse) is allowed. For non-magic dispel types there is no polarity guard at all — Cure
  Poison etc. remove the matching-type aura regardless of sign.
OURS: world.rs:21629 `let hostile_to_target = false;` is a compile-time constant, and the
  candidate filter keeps only `is_positive() == hostile_to_target`, i.e. only ever removes
  negative auras (debuffs) from the target. There is no branch that, for an enemy target,
  removes positive auras. Offensive dispels (Purge spell 370/527/8012, hostile Dispel Magic)
  therefore strip the wrong set or nothing.
VERDICT: DIVERGE. Concrete: Shaman Purge (id 370, EffectMiscValue=DISPEL_MAGIC) on an enemy
  buffed with a Magic buff removes nothing in our code (it only looks at the enemy's debuffs);
  oracle removes the buff. Also note our `is_positive()` (auras.rs:179) is slot-derived
  (`slot < MAX_POSITIVE_AURAS`), not the effect-computed `IsPositive()` the oracle uses — a
  second-order divergence in how polarity itself is decided.

## Finding 3 — Dispel count uses 1 instead of effect base points
SEVERITY: Med
ORACLE: SpellEffects.cpp:2530-2534. `if (!damage) damage = 1;` then
  `for (int32 count = 0; count < damage && !dispelList.empty(); ++count)`. `damage` is the
  effect's calculated base points; some dispels remove N auras per cast (effect value > 1).
OURS: world.rs:21178 `self.dispel(target, misc, 1);` — count is the literal `1`. The effect
  base-points machinery (`spells::effect_count`, used by the neighbouring THREAT arm at
  world.rs:21191) is not consulted for DISPEL.
VERDICT: DIVERGE. For any vanilla dispel whose EffectBasePoints > 1 (mass/multi-dispels) we
  remove one aura where the oracle removes several. Most single-target cleanses use value 1,
  so impact is limited, but the source is hardcoded rather than data-driven.

## Finding 4 — Whole-holder removal instead of per-stack decrement
SEVERITY: Med
ORACLE: SpellEffects.cpp:2542-2546 decrements the candidate's stack-count entry per dispel
  pick and only erases it from the list at 0; EvaluateResultLists:2594 calls
  `RemoveAuraHolderDueToSpellByDispel(... stackAmount ...)` which (Unit.cpp:5104-5106)
  does `ModStackAmount(-stackAmount)` and removes the holder only when the modified stack
  count drops it. A single dispel pick removes ONE stack of a stacked aura, not the holder.
OURS: world.rs:21640 `self.remove_aura(target, spell);` → remove_aura (world.rs:49704) calls
  `auras.remove_spell` which deletes the entire holder. The per-stack path
  `remove_aura_stack`/`AuraBook::remove_stack` (auras.rs:430) exists but is not used by dispel.
VERDICT: DIVERGE. Concrete: a 5-stack debuff hit by one charge of a count-1 dispel should
  drop to 4 stacks (oracle); we remove the whole stack. (Note: vanilla also aggregates
  multiple successful picks of the same holder into one ModStackAmount via the successList
  coalescing at SpellEffects.cpp:2564-2574 — also unmodelled, but moot once count>1 and
  stacking are addressed.)

## Finding 5 — No dispel-resist roll (FAITHFUL)
SEVERITY: Faithful-divergence
ORACLE: SpellEffects.cpp:2549-2560. `int32 miss_chance = 0;` then only
  `modOwner->ApplySpellMod(... SPELLMOD_RESIST_DISPEL_CHANCE, miss_chance)` can raise it,
  followed by `if (roll_chance_i(miss_chance)) failList.push_back(...)`. There is no
  level-based or innate resist chance in vanilla; the TODO comment "possible chance depend
  from spell level??" confirms none exists. With no aura supplying SPELLMOD_RESIST_DISPEL_CHANCE
  (no such mod in 1.12 spell data), miss_chance stays 0 and every pick succeeds.
OURS: dispel() does no resist roll at all — every candidate up to `count` is removed.
VERDICT: MATCH. Our omission of a resist roll is faithful to vanilla 1.12. (The doc-comment
  at world.rs:21627 "no resist roll yet" should read "no resist roll — faithful".)

## Finding 6 — SMSG_SPELLDISPELLOG / SMSG_DISPEL_FAILED not sent; SpellLogExecute entry missing
SEVERITY: Med
ORACLE: SpellEffects.cpp:2586-2596 builds and broadcasts SMSG_SPELLDISPELLOG (victim guid,
  caster guid, count, then one spell id per dispelled holder) on success, and adds a
  SpellLogExecute entry (`m_spellLog.AddLog(SPELL_EFFECT_DISPEL, ...)`, :2597). On failure
  (:2622) it broadcasts SMSG_DISPEL_FAILED (caster guid, victim guid, failed spell ids).
OURS: No SMSG_SPELLDISPELLOG, SMSG_DISPEL_FAILED, or dispel SpellLogExecute entry exists
  anywhere in the workspace (grep of crates/ returns nothing). remove_aura broadcasts the
  generic aura-field clear (world.rs:49709) which fades the icon, but the dedicated dispel
  combat-log packet the client uses for the "dispelled X" floating text / combat log line is
  absent.
VERDICT: DIVERGE. Players and observers receive no dispel combat-log message. Since vanilla
  never fails a dispel (Finding 5), SMSG_DISPEL_FAILED is effectively never needed, but
  SMSG_SPELLDISPELLOG on success is.

## Note — Spellsteal / EffectStealBeneficialBuff
SPELL_EFFECT_STEAL_BENEFICIAL_BUFF (126) appears only as a name/target-table entry in vanilla
(SpellTargets.cpp:227) with no handler wired in the effect dispatch table and no spell data
using it in 1.12.1; Spellsteal is a TBC effect. Its absence in our port is correct — not a
finding.

---

Counts: 6 findings — High 2 (F1, F2), Med 3 (F3, F4, F6), Faithful-divergence 1 (F5). DIVERGE 5, MATCH 1. Spellsteal correctly absent (not counted).

---

## Resolution (2026-06-22, re-verified against oracle, all on `main`)

Re-verified every finding by reading `Spell::EffectDispel`, `ProcessDispelList`,
`EvaluateResultLists`, `SpellAuraHolder::IsDispellableByMask`, `GetDispellMask`/`DispelType`, and
`Unit::RemoveAuraHolderDueToSpellByDispel` directly. All five behavioral divergences confirmed.

- **F1 type filtering — FIXED** (`f620c7c5`). `dispel()` now builds the dispel mask from the
  effect's `EffectMiscValue` (`MapState::dispel_mask`, DISPEL_ALL fans out to
  magic|curse|disease|poison) and keeps only auras whose own `SpellTemplate.dispel` is in the mask.
- **F2 polarity / offensive dispels — FIXED** (`f620c7c5`, same `IsDispellableByMask` port).
  DISPEL_MAGIC auras are gated on caster↔target friendliness (`dbc.is_friendly`); a hostile dispel
  takes buffs, a friendly one takes debuffs, with the charm exception. Other types carry no gate.
  (Our `is_positive()` is slot-derived but the slot was assigned from `is_positive_spell`
  = `IsPositiveSpell`, so it is faithful for the in-range case.)
- **F3 count — FIXED** (`6fd49b55`). The DISPEL arm computes the dispel strength from the effect
  base points (`effect_count`, defaulting to 1 when 0), matching `if (!damage) damage = 1`.
- **F4 charge/stack handling — FIXED** (`6fd49b55`). `pick_dispels` selects one stack from a
  uniformly random eligible holder per strength point and removes per-stack via `remove_aura_stack`,
  porting `ProcessDispelList` (random pick, decrement, erase-at-0) instead of nuking the whole holder.
- **F5 resist roll — CONFIRMED FAITHFUL (MATCH).** Vanilla `miss_chance` starts at 0 and only
  `SPELLMOD_RESIST_DISPEL_CHANCE` (no 1.12 data) raises it, so dispels never fail. No action.
- **F6 SMSG_SPELLDISPELLOG — FIXED** (`8aa6edea`). The packet DOES exist in the vanilla
  `wow_world_messages` crate (opcode 0x027B; the earlier "wrath-only" note grepped the wrong
  module). `dispel()` now broadcasts the typed `SMSG_SPELLDISPELLOG` (victim + caster packed guids
  + one spell id per dispelled holder) to the caster's set. SMSG_DISPEL_FAILED stays unneeded
  (F5: dispels never fail in vanilla).

Status: dispel behavior is fully at parity.
