---
area: spells
slice: spells__SpellMgr_positivity — IsPositiveEffect/IsPositiveSpell + SpellTargetInfoTable filter classification (aura buff/debuff positivity)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (deep-check majors batch 1, 2026-10-20)
checked: 2026-06-15
---

# Summary
The batch-6 chains_groups F1 gap is still entirely OPEN: the ~64-row
`SpellTargetInfoTable` (effect implicit-target → HELPFUL/HARMFUL/NEUTRAL/SCRIPT
filter) and the `IsPositiveEffect`/`IsPositiveSpell`/`IsPositiveAuraEffect`
decision tree are absent from the Rust port. Aura positivity (the buff/debuff
slot range, the click-cancelable bit, the dispel polarity, and the duel/strip
filters) is still derived solely from `spells::is_offensive`, which is true only
when an effect is a *direct damage* effect (SCHOOL_DAMAGE / WEAPON_DAMAGE family).
Every aura-only debuff with no direct-damage effect — slows, curses, weakening
shouts, poisons-as-auras, Hunter's Mark, Faerie Fire — is therefore mis-slotted
as a positive buff: it lands in the positive slot range (0..31), becomes
client-cancelable, and is treated as a buff by the dispel and duel-strip scans.
A correction is feasible: the Rust `SpellTemplate` already carries
`implicit_target_a/b`, `apply_aura`, `effect`, and `attributes_ex` (the
`SPELL_ATTR_AURA_IS_DEBUFF` bit 26 lives there), so the table and predicate can be
ported without new data plumbing. One important correction to the slice brief:
this *classic* CMaNGOS lineage does **not** use `SPELL_ATTR_NEGATIVE` and the
`IsPositiveEffect` switch does **not** do MOD_STAT/MOD_DAMAGE_DONE base-point
sign checks — those are TBC+/older-MaNGOS constructs. The classic positivity is
target-filter + `SPELL_ATTR_AURA_IS_DEBUFF` + `APPLY_AREA_AURA_ENEMY` + a tiny
spell-id special-case list (13139, 18153).

# Findings

## F1: SpellTargetInfoTable + IsPositiveEffect/IsPositiveAuraEffect not ported; positivity is `!is_offensive` [severity: major]
- C++: `src/game/Spells/SpellTargets.cpp:31-97` (`SpellTargetInfoTable`, 64 rows,
  each carrying a `SpellTargetFilter` of HELPFUL/HARMFUL/NEUTRAL/SCRIPT/PARTY/GROUP)
  drives `src/game/Spells/SpellMgr.h:1054-1092` (`IsScriptTarget`/`IsNeutralTarget`/
  `IsFriendlyTarget`/`IsHostileTarget` and the `IsEffectTarget{Positive,Negative,
  Neutral,Script}` combinators). The per-aura-effect positive bit is set in
  `src/game/Spells/SpellAuras.cpp:268` from `IsPositiveAuraEffect`
  (`SpellMgr.h:1214-1218`):
  `IsAuraApplyEffect && !IsEffectTargetNegative(targetA,targetB)
   && !HasAttribute(SPELL_ATTR_AURA_IS_DEBUFF) && Effect != APPLY_AREA_AURA_ENEMY`.
  The holder/spell-level `IsPositiveSpell` (`SpellMgr.h:1259-1288`) is
  "negative if ANY effect is negative", walking `IsPositiveEffect`
  (`SpellMgr.h:1158-1212`) → `IsPositiveEffectTargetMode` (`SpellMgr.h:1111-1156`):
  trigger-spell peek, `IsEffectTargetPositive||IsEffectTargetScript` → positive,
  `IsEffectTargetNegative` → negative (unless PASSIVE), neutral → point-target or
  `IsNeutralEffectTargetPositive` (the `CanAttackSpell` runtime check). Effect-level
  special cases in `IsPositiveEffect`: SEND_TAXI/QUEST_COMPLETE/TELEPORT_UNITS/
  CREATE_ITEM/SUMMON_CHANGE_ITEM → positive; APPLY_AREA_AURA_ENEMY → negative;
  DUMMY id 18153 → positive; AURA_DUMMY id 13139 → negative.
- Rust: positivity is `let positive = !spells::is_offensive(spell);` at
  `crates/world-core/src/world.rs:14920` (cast-landing aura application) and
  `crates/world-core/src/world.rs:22995`/`:23012` (the `.aura`/persistence path),
  feeding `auras::Application.positive`
  (`crates/world-core/src/auras.rs:221,246`) → the slot range split
  (`crates/world-core/src/auras.rs:278-279`, MAX_POSITIVE_AURAS) and the slot-flag
  nibble (`crates/world-core/src/auras.rs:579-588`) and `ActiveAura::is_positive`
  (`crates/world-core/src/auras.rs:124`). `is_offensive`
  (`crates/world-core/src/spells.rs:1225-1236`) is true ONLY for the direct-damage
  effects SCHOOL_DAMAGE / WEAPON_DAMAGE_NOSCHOOL / WEAPON_PERCENT_DAMAGE /
  WEAPON_DAMAGE / NORMALIZED_WEAPON_DMG. No `SpellTargetInfoTable`, no
  HELPFUL/HARMFUL filter, and no read of `SPELL_ATTR_AURA_IS_DEBUFF`
  (bit 26 = `0x0400_0000`) exist anywhere in `crates/world-core/src/`.
- Difference: any aura-only debuff with no direct-damage effect has
  `is_offensive == false` and is classified POSITIVE — placed in the buff slot
  range (0..31, client-cancelable via the cancel-aura opcode), shown in the buff
  frame rather than the debuff frame, and counted as a buff by the dispel polarity
  (`world.rs:14812`) and the duel-strip (`world.rs:13293`,
  `.filter(|a| !a.is_positive() && is_foe)`). Concrete diverging spells (all
  aura-only, target filter HARMFUL in the table, debuff in C++):
  Curse of Weakness (702), Demoralizing Shout (1160), Faerie Fire (770),
  Hunter's Mark (1130), Mind-Numbing Poison proc (5760), Frostbolt's slow aura
  (a damage spell so OK, but its standalone slow variants are not), any pure
  MOD_DECREASE_SPEED/MOD_STAT-down aura. Conversely, `APPLY_AREA_AURA_ENEMY`
  spells with no direct-damage effect (e.g. a hostile aura aura) are wrongly
  positive. Observable: a target can right-click-cancel Hunter's Mark / Curse of
  Weakness off itself; Cleanse/dispel polarity (which removes auras of the OTHER
  polarity) removes the wrong set; the debuff never shows in the client debuff frame.
- Suggested fix: port `SpellTargetInfoTable` (the 64-row filter column suffices —
  HELPFUL/HARMFUL/NEUTRAL/SCRIPT) and a `is_positive_effect` predicate mirroring
  `IsPositiveAuraEffect` for aura effects and `IsPositiveEffect`/
  `IsPositiveEffectTargetMode` for the holder-level `IsPositiveSpell`; drive
  `Application.positive` (the slot range) from the per-spell "negative if any
  effect negative" result instead of `!is_offensive`. Read
  `attributes_ex & 0x0400_0000` for `SPELL_ATTR_AURA_IS_DEBUFF` and add the
  13139/18153 spell-id special cases. Keep `is_offensive` only for its current
  "needs a hostile-capable target" gating (it is correct for that use).
- Resolution: `SpellTargetInfoTable` and the `IsPositive*` tree are ported in `crates/world-core/src/spells.rs`. `TARGET_FILTER` is the 64-row filter column (verified entry-by-entry against `SpellTargets.cpp` — HELPFUL/HARMFUL/NEUTRAL/SCRIPT kept, PARTY/GROUP/locations folded to OTHER exactly as `IsFriendlyTarget`/`IsHostileTarget` compare `filter ==` a single value); `target_filter`, `is_positive_effect_target_mode` (the `(!a && !b) || positive || script` -> true, harmful -> `HasAttribute(SPELL_ATTR_PASSIVE)`, neutral/unhandled -> true shape), `is_positive_effect` (SEND_TAXI/QUEST_COMPLETE/TELEPORT_UNITS/CREATE_ITEM/SUMMON_CHANGE_ITEM -> true, APPLY_AREA_AURA_ENEMY 129 -> false, dummy 18153 -> true, AURA_DUMMY on 13139 -> false), `is_positive_spell` (negative if any effect is negative) and `is_positive_aura_holder` (`IsPositiveAuraEffect` per aura-apply effect, ANDed as `SpellAuraHolder::IsPositive` does). `SPELL_ATTR_AURA_IS_DEBUFF = 0x0400_0000` (`SpellDefines.h:56`) is read at both the holder and the effect level, and `!is_offensive` is gone from every polarity site — the surviving `is_offensive` calls are the hostile-target/threat gates the report itself blessed. Known simplification, documented in the doc comment: no caster/target is available, so the trigger-spell peek and `IsNeutralEffectTargetPositive`'s `CanAttackSpell` both take their default-positive branch. Pinned by `aura_only_debuffs_are_classified_negative`, `an_enemy_targeted_aura_holder_is_a_debuff`, `the_debuff_attribute_still_forces_a_negative_holder`, `a_damage_spell_with_an_enemy_dot_keeps_a_negative_holder` (`cargo nextest run -p world-core` green 2026-08-03).
- Reopened: DEEP_W0b 2026-10-19 — is_positive_spell is used as the port of upstream IsPositiveSpell, but its is_positive_effect returns false for any APPLY_AURA, AREA_AURA_FRIEND or PERSISTENT_AREA_AURA effect on a spell with SPELL_ATTR_AURA_IS_DEBUFF. Upstream IsPositiveEffect has no such arm: the DEBUFF check lives only in IsPositiveAuraEffect. It also lacks the trigger-spell peek. The two predicates therefore disagree on spells such as Weakened Soul 6788 (attr 0x4000000, target 25 neutral, aura 77) and Forbearance 25771. One concrete observable caller is totem immunity: upstream Totem::IsImmuneToSpellEffect makes totems immune to all NEGATIVE aura effects. With Rust calling Weakened Soul negative, it never lands on a totem, so a priest can re-shield a totem with no 15 s lockout. Proof: `reports/parity/deep_proofs/w0/spells__SpellMgr_positivity_F1.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-delta-combat @bfe4614a7, merged to main): is_positive_effect drops the AURA_IS_DEBUFF arm. A new SpellTemplate::triggered_negative, resolved by the store, ports the one-layer trigger-spell peek. A new is_positive_aura_effect (IsPositiveAuraEffect) is used by the two Aura::IsPositive callers: the effect-immunity cancel and the RestoreDisplayId transform walk. Updated tests that pinned the old rule: aura_only_debuffs_are_classified_negative, and the Devour Magic fixture now uses TARGET_UNIT_ENEMY. Test: world-core spells::tests::{is_positive_spell_ignores_aura_is_debuff_like_upstream, a_trigger_effect_takes_the_triggered_spells_positivity} (RED before, GREEN after).

## F2: Dispel is polarity-only, type-agnostic, and hardcodes friendly-caster polarity [severity: minor]
- C++: `src/game/Spells/SpellMgr.h` positivity + `Spell::EffectDispel` selects
  auras by polarity AND by dispel type (the school family). The C++ `IsPositiveSpell`
  of the dispel spell decides whether it strips buffs or debuffs.
- Rust: `crates/world-core/src/world.rs:14805-14819` (`dispel`) hardcodes
  `hostile_to_target = false` ("friendly casts at ≤12") and `let _ = dispel_type`
  (type ignored). Because the candidate filter is `aura.is_positive() ==
  hostile_to_target` and `is_positive()` is itself wrong (F1), a friendly Cleanse
  removes auras whose `is_positive()` is false — i.e. it currently removes the
  spells `is_offensive` classified as offensive, not the true debuff set. The two
  bugs compound: a Curse of Weakness (positive under F1) is NOT removed by Cleanse
  even though it is the canonical dispel target.
- Suggested fix: fold into F1's positivity port; once `is_positive()` is correct
  the polarity filter is correct. Separately, honor `dispel_type` against the
  aura's `Dispel` school family when the data carries non-zero dispel types.
- Resolution: `dispel` ignored the dispel type and hardcoded a friendly caster. `MapState::dispel_mask` (`crates/world-core/src/world.rs`) reproduces `GetDispellMask` by number — `DISPEL_ALL = 7` -> `(1<<1)|(1<<2)|(1<<3)|(1<<4)`, else `1 << type`, against `SharedDefines.h:406-418` — and the candidate filter refuses any aura whose `spell.dispel` bit is outside the mask; `can_assist` is derived from `dbc.is_friendly(unit_faction(caster), unit_faction(target))` instead of `false`, and the `DISPEL_MAGIC` arm reproduces `SpellAuraHolder::IsDispellableByMask`'s `positive == CanAssistSpell` early-out with the `positive || !IsCharm` guard. The finding's dependency on F1 is discharged: `aura.is_positive()` is now the ported positivity tree. Pinned by `dispel_mask_is_one_type_or_the_whole_set`, `dispel_mask_selects_only_its_bit`, `dispel_mask_zero_selects_any_dispellable_type` (`cargo nextest run -p world-core` green 2026-08-03).

# Acknowledged divergences
- The slice brief's "MOD_STAT/MOD_DAMAGE_DONE sign checks" and `SPELL_ATTR_NEGATIVE`
  are NOT part of this classic lineage's `IsPositiveEffect` — verified absent in
  `SpellDefines.h` (no `SPELL_ATTR_NEGATIVE`; the only debuff attribute is
  `SPELL_ATTR_AURA_IS_DEBUFF = 0x04000000`). The classic decision tree is
  target-filter + debuff-attr + APPLY_AREA_AURA_ENEMY + spell-id list, as captured
  in F1. Not a Rust divergence — a brief/upstream-lineage clarification.
- `is_offensive` itself (the direct-damage-effect test) is a faithful, correctly
  scoped helper for "needs a hostile target" (used at world.rs:15142, 16791,
  19954, 20409, 33798, 33835). The defect is reusing it as the positivity oracle,
  not the helper.

# Deferred (tracked)
None. The gap is recorded as batch-6 chains_groups F1 ("positivity approximated by
`!is_offensive`", major) but the UPSTREAM_SYNC.md ledger does NOT carry a
"Missing — owners" line naming a task/slice for the SpellTargetInfoTable port,
so per the classification rules this is an UNTRACKED gap, not a deferred item
(see Ledger & tag discrepancies).

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md has no "Missing — owners" entry assigning an owner/task to the
  `SpellTargetInfoTable` / `IsPositiveEffect` port. The only record is the prior
  parity report (reports/parity/spells__SpellMgr_chains_groups.md F1). Recommend
  adding an explicit "Missing — owners" line to the spells/auras ledger row so the
  gap is tracked rather than living only in a report.
- No provenance-tag discrepancies in the slice: the Rust positivity sites carry no
  `upstream:` tag claiming `IsPositiveEffect`/`SpellTargetInfoTable` (correctly, as
  they do not implement it). `auras.rs:17` tags the slot split to
  `SpellAuraDefines.h` — accurate (MAX_POSITIVE_AURAS=32/MAX_NEGATIVE=16).

# Out of scope
None (Eluna/PlayerBot/SOAP/AHBot/anticheat/extractors not encountered in slice).

# Coverage
- C++ symbols in slice: SpellTargetInfoTable (64 rows), IsScriptTarget,
  IsNeutralTarget, IsFriendlyTarget, IsHostileTarget, IsEffectTargetScript/
  Neutral/Positive/Negative, IsNeutralEffectTargetPositive, IsPositiveEffectTargetMode,
  IsPositiveEffect, IsPositiveAuraEffect, IsPositiveSpell(+TargetMode variants) — 14
  symbols + 1 table. Mapped to a Rust equivalent: 0 (positivity approximated by the
  unrelated `is_offensive` helper). Missing/unported: ALL of the above (the table
  and the full IsPositive* tree).
- Constants verified against CPP_ROOT: SPELL_ATTR_AURA_IS_DEBUFF = 0x04000000
  (SpellDefines.h:56, bit 26) — confirmed; never read in Rust. SPELL_ATTR_NEGATIVE —
  confirmed ABSENT from classic source (no false-positive constant to mismatch).
  MAX_SPELL_TARGETS = 64 (table length) — confirmed. APPLY_AREA_AURA_ENEMY = 129
  (SpellEffectInfoTable row 129) — confirmed.
- Delegated (wow_srp/gtker): none — positivity is hand-rolled gameplay logic, not a
  wire/SRP concern.
- Tests run: none (read-only audit; no golden test exists for aura positivity, and
  the divergence is reasoned from the data model + cited line numbers). A regression
  test asserting Curse of Weakness (702) / Hunter's Mark (1130) land in the negative
  slot range would pin the fix.
