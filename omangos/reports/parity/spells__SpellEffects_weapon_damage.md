---
area: spells — weapon-based spell-damage effects
slice: Spell::EffectWeaponDmg (SPELL_EFFECT_WEAPON_DAMAGE 58 / _NOSCHOOL 17 / _NORMALIZED_WEAPON_DMG 121 / _WEAPON_PERCENT_DAMAGE 31) + the AP rider / normalized-speed table / melee-pipeline reuse
cpp_root: ../mangos-classic
baseline: 2137d99
checked: 2026-08-01
rechecked: 2026-08-03 (ledger-evidence audit)
status: PARTIAL (F3 REFUTED as filed — hunter ranged abilities already draw the ranged slot, and no
  1.12 spell carries the off-hand attribute; its residual was re-filed as F7. F1/F2/F4/F5/F6/F7 FIXED
  and verified 2026-08-03. F8 OPEN — F1's armor step keys off `weapon_damage` where upstream keys off
  the spell's school, so physical SPELL_EFFECT_SCHOOL_DAMAGE abilities land unmitigated)
---

# Summary
The weapon-damage spell effects are largely faithful on the parts the slice emphasizes: the four effect ids match upstream (17/31/58/121 — note the dispatch text's "122/123" are wrong; those ids are not weapon effects), the multi-effect fold (flat slots accumulate, a percent slot scales both the weapon roll and the already-accumulated flat bonus) matches `EffectWeaponDmg` byte-for-byte including the order trap, the normalized-weapon-speed table (`normalized_weapon_speed`) reproduces `GetAPMultiplier` exactly (3.3/2.8/1.7/2.4, fist 2.4), and the result correctly rides the melee/ability hit table (`roll_ability_hit`, single-roll, no dual-wield penalty). A fully-blocked ability correctly deals zero (parity with `DoSpellHitOnUnit` only running on `SPELL_MISS_NONE`).

However the result does **not** ride the rest of the melee damage pipeline. Upstream's `CalculateSpellEffectDamage` runs `MeleeDamageBonusDone`/`MeleeDamageBonusTaken`, and physical spell damage is then armor-reduced in `DoSpellHitOnUnit` (Spell.cpp:1281-1282). The Rust `land_spell` weapon-damage path applies neither, so Sinister Strike / Mortal Strike / Backstab etc. deal full unmitigated physical damage. Three further gaps: weapon-spell damage always rolls the main hand (ignoring OFF_ATTACK and RANGED_ATTACK selection), the Ambush 250% flat-bonus special case is unported, and the weapon TOTAL_PCT modifier is applied to the weapon roll but not to the flat bonus.

# Findings

## F1: weapon-spell damage is never armor-reduced [severity: major]
- C++: src/game/Spells/Spell.cpp:1278-1283 (`DoSpellHitOnUnit`) — for `m_spellSchoolMask & SPELL_SCHOOL_MASK_NORMAL`, `spellDamageInfo.damage = CalcArmorReducedDamage(...)`. All four weapon effects are physical, so every Sinister/Heroic/Mortal Strike is armor-reduced.
- Rust: crates/world-core/src/world.rs:16507-16531 (`land_spell`) delivers `outcome.weapon_damage` straight to `apply_damage` (world.rs:23018), which handles absorb/immunity/threat but performs **no** armor reduction (contrast the auto-attack path at world.rs:22533 which calls `combat::armor_reduced_damage`).
- Difference: against an armored target the Rust port overdamages. Concrete: a 200-damage Sinister Strike vs a target whose armor gives ~30% mitigation lands 200 in Rust, ~140 in C++.
- Suggested fix: route `outcome.weapon_damage` (when `spell.school == 0`) through `combat::armor_reduced_damage` before `apply_damage`, as the swing path does.
- Resolution: weapon-spell damage is armor-reduced. `MapState::land_spell` (`crates/world-core/src/world.rs`) now runs `if outcome.weapon_damage > 0 && spell.school == 0 { outcome.weapon_damage = combat::armor_reduced_damage(attacker_level, self.victim_armor(target), outcome.weapon_damage as f32).round() as u32; }` tagged `upstream: DoSpellHitOnUnit's CalcArmorReducedDamage for SPELL_SCHOOL_MASK_NORMAL`. The ORDER was re-read in the oracle rather than assumed: `Spell::DoSpellHitOnUnit` (Spell.cpp:1269-1285) applies `CalculateCritAmount` first, then `CalcArmorReducedDamage` under `if (m_spellSchoolMask & SPELL_SCHOOL_MASK_NORMAL)`, then `CalculateAbsorbResistBlock` — and the port's block sits after the `crit_amount` call and before `apply_damage` (which owns absorb), so the sequence matches. `attacker_level` reads Player.level / Creature.level with a 1 fallback for a GameObject caster, mirroring `affectiveCaster ? affectiveCaster : m_trueCaster`. The report's cited world.rs:16507 has drifted; the live symbol is `land_spell`. `combat::armor_reduced_damage` itself is pinned by `armor_follows_the_reference_curve` (`crates/world-core/src/combat.rs`). NOTE: the gate is `weapon_damage`-only — a PHYSICAL `SPELL_EFFECT_SCHOOL_DAMAGE` spell (Eviscerate, Revenge, Shield Slam) still lands unmitigated; that is filed separately as F8, not folded in here.

## F2: MeleeDamageBonusDone/Taken not applied to weapon-spell damage [severity: major]
- C++: src/game/Spells/Spell.cpp:6294-6322 (`CalculateSpellEffectDamage`) — for `SPELL_DAMAGE_CLASS_MELEE`/`_RANGED` the damage passes through `MeleeDamageBonusDone` then `* damageDoneMod` then `MeleeDamageBonusTaken`.
- Rust: crates/world-core/src/world.rs:16452-16459 — `outcome.weapon_damage` receives only `SPELLMOD_ALL_EFFECTS`/`SPELLMOD_DAMAGE` spellmods and the crit multiplier. The `melee_bonus_damage` helper (world.rs:38418, the done-by-creature-type / versus / taken flat+pct arms) is applied only on the auto-attack swing, never on the spell path.
- Difference: auras like `MOD_DAMAGE_DONE_CREATURE` (59), `MOD_DAMAGE_DONE_VERSUS` (168), `MOD_MELEE_DAMAGE_TAKEN`/`_PCT` (125/126), `MOD_DAMAGE_TAKEN`/`_PERCENT_TAKEN` (14/87 physical) do not modify weapon abilities. E.g. a target under a "+10% melee damage taken" debuff takes the unmodified amount from a Mortal Strike.
- Suggested fix: feed weapon_damage through `melee_bonus_damage` (and the `damageDoneMod` per-effect multiplier, see F6) before crit and delivery, matching `CalculateSpellEffectDamage`'s MELEE/RANGED arm.
- Resolution: the weapon-spell path now rides the melee bonus chain. `MapState::land_spell` (`crates/world-core/src/world.rs`) runs `if outcome.weapon_damage > 0 { outcome.weapon_damage = self.melee_bonus_damage(caster, target, f64::from(outcome.weapon_damage), spells::is_ranged(spell)).max(0.0).round() as u32; }` after the spellmod fold and BEFORE the crit roll — matching `Spell::CalculateSpellEffectDamage` (Spell.cpp:6294-6322), which runs `MeleeDamageBonusDone` -> `MeleeDamageBonusTaken` inside the effect handler while the crit multiplier is applied later in `DoSpellHitOnUnit`. `melee_bonus_damage` (`crates/world-core/src/world.rs`) carries exactly the arms the finding named, every id re-checked against `SpellAuraDefines.h`: `MOD_DAMAGE_DONE_CREATURE = 59` (:194), `MOD_DAMAGE_DONE_VERSUS = 168` (:303) via `damage_done_versus_mult`, `MOD_DAMAGE_TAKEN = 14` (:102) masked to the physical school, `MOD_DAMAGE_PERCENT_TAKEN = 87` (:222), and the attack-type-specific taken pair `MOD_MELEE_DAMAGE_TAKEN`/`_PCT = 125/126` (:260-261) or `MOD_RANGED_DAMAGE_TAKEN`/`_PCT = 113/114` (:248-249) picked by the `ranged` flag. Pinned indirectly by `mod_damage_done_aura_does_not_inflate_white_swing` and `percent_physical_taken_debuff_scales_white_swing`, which pin `melee_bonus_value`/`masked_amounts` themselves (green 2026-08-03). Residual, recorded not hidden: the port applies the melee chain whenever `weapon_damage > 0`, where `CalculateSpellEffectDamage` switches on `DmgClass` — so a MAGIC/NONE-class weapon-percent spell takes the melee done/taken arms here and the spell done/taken arms upstream; the population is the same handful of rows F6's `add_damage` gate covers.

## F3: weapon-spell damage always rolls the main hand; OFF_ATTACK / RANGED_ATTACK ignored [severity: major]
- C++: src/game/Spells/SpellMgr.cpp:333-356 (`GetWeaponAttackType`) sets `m_attackType` = OFF_ATTACK for `SPELL_ATTR_EX3_REQUIRES_OFFHAND_WEAPON`, RANGED_ATTACK for `SPELL_DAMAGE_CLASS_RANGED`; `EffectWeaponDmg` (SpellEffects.cpp:3547-3560) then rolls `CalculateDamage(m_attackType, normalized)` for that hand.
- Rust: crates/world-core/src/world.rs:16373-16382 always calls `roll_damage_hand(caster, target, false /*offhand*/, ...)`; `roll_damage_hand` (world.rs:38742-38750) selects only main-hand or the explicit off-hand item, and has **no** ranged-slot branch at all.
- Difference: a hunter ranged ability (e.g. Aimed Shot / Multi-Shot, `NORMALIZED_WEAPON_DMG` + `DAMAGE_CLASS_RANGED`) rolls the equipped melee main-hand instead of the bow/gun — wrong base damage and wrong normalized speed (2.4 melee default vs 2.8 ranged). An off-hand-required ability rolls the main hand.
- Suggested fix: derive the attack type from `spell.dmg_class` + the offhand attribute (mirror `GetWeaponAttackType`), pass it into `roll_damage_hand`, and add a ranged-weapon branch there.
- **Resolution: REFUTED AS FILED, downgraded to minor, residual escalated — verified 2026-08-01.**
  Every claim was re-checked against the oracle and the live DB before acting; the headline is wrong
  on both halves.
  - **"RANGED_ATTACK ignored" — REFUTED.** The cited line numbers are stale. `apply_landings`
    (`crates/world-core/src/world.rs:24948`) already branches
    `if spells::is_ranged(spell) { self.roll_ranged_hand(caster, target) } else { … }`, and
    `roll_ranged_hand` (`:60572`) draws `player.ranged_weapon()`, folds ammo damage, and rides the
    **ranged** attack power. Checked by number in `vanilla.spell_template`: **Aimed Shot (19434)**
    and **Multi-Shot (2643)** are both `dmgclass = 3` *and* carry `SPELL_ATTR_USES_RANGED_SLOT`
    (attribute bit 1 = `0x2`, verified against `SpellDefines.h`), so the finding's own worked example
    already takes the bow.
  - **"OFF_ATTACK ignored" — REFUTED as unreachable in 1.12.**
    `SPELL_ATTR_EX3_REQUIRES_OFFHAND_WEAPON` is bit 24 (`0x01000000`, `SpellDefines.h:162`).
    `SELECT count(*) FROM vanilla.spell_template WHERE (attributesex3 & 16777216) <> 0` returns
    **0** — no 1.12 spell carries it at all, let alone a weapon-damage one. The `OFF_ATTACK` arm of
    `GetWeaponAttackType` is dead data in this client version. Porting it would be writing a branch
    no row can take.
  - **Residual, real but small — see F7 below.** The port keys off `Spell::IsRangedSpell`
    (`USES_RANGED_SLOT`) where upstream keys off `GetWeaponAttackType`, and the two predicates
    disagree on **3 of the 414 weapon-damage rows** in the live DB. Filed as its own numbered
    finding rather than left inside this one, because the fix is in a file this pass does not own.

## F4: Ambush 250% flat-bonus special case (`customBonusDamagePercentMod`) unported [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp:3483-3490, 3516-3519 — for `SPELLFAMILY_ROGUE` with family flag `0x200` (Ambush), `bonusDamagePercentMod = 2.5`; when the percent effect is processed the accumulated `fixed_bonus` is scaled by **2.5**, not by the weapon percent.
- Rust: crates/world-core/src/spells.rs:1446-1451 always folds `fixed_bonus *= weapon_pct` with no rogue/Ambush branch.
- Difference: Ambush (flat `NORMALIZED_WEAPON_DMG` + `WEAPON_PERCENT_DAMAGE`) scales its flat component by the Ambush weapon-percent instead of the fixed 250%. Concrete: with flat=50 and the Ambush percent slot at e.g. 390%, C++ yields `50*2.5 = 125` flat; Rust yields `50*3.9 = 195` flat.
- Suggested fix: detect the rogue-Ambush family flag in `spells::execute` and, when set, fold the flat bonus by 2.5 instead of `weapon_pct` (the weapon roll still takes `weapon_pct`).
- Resolution: the `customBonusDamagePercentMod` special case is ported. `spells::execute` (`crates/world-core/src/spells.rs`) computes `let custom_bonus_pct = spell.family_name == SPELLFAMILY_ROGUE && spell.family_flags & 0x0000_0200 != 0;` and, in the `EFFECT_WEAPON_PERCENT_DAMAGE` arm, `let flat_pct = if custom_bonus_pct { 2.5 } else { weapon_pct }; fixed_bonus = (fixed_bonus as f32 * flat_pct) as i32;` — the exact shape of `Spell::EffectWeaponDamage` (SpellEffects.cpp:3481-3491 sets `customBonusDamagePercentMod = true; bonusDamagePercentMod = 2.5f;` for `SPELLFAMILY_ROGUE & 0x00000200`, and :3515-3520 picks `bonusDamagePercentMod` over `weaponDamagePercentMod` for the accumulated flat only). `SPELLFAMILY_ROGUE = 8` (`crates/world-core/src/spells.rs`). Pinned by `ambush_scales_the_flat_bonus_by_two_and_a_half` (`cargo nextest run -p world-core -E 'test(/ambush_scales/)'` green 2026-08-03), which asserts flat 40 × 2.5 = 100 rather than 40 × 3.9.

## F5: weapon TOTAL_PCT modifier applied to the weapon roll but not the flat bonus [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp:3544-3560 — the non-weapon `bonus` (= fixed + spell bonus) is multiplied by `weapon_total_pct` (the `UNIT_MOD_DAMAGE_* TOTAL_PCT`, fed by physical `MOD_DAMAGE_PERCENT_DONE` 79) before the weapon roll is added.
- Rust: crates/world-core/src/spells.rs:1467-1470 adds `fixed_bonus` raw (comment: TOTAL_PCT "not modeled"); the same TOTAL_PCT *is* applied to the weapon roll in `roll_damage_hand` (world.rs:38804-38812). So the flat bonus alone is left unscaled.
- Difference: under a +X% physical-damage-done aura, the flat spell bonus of a weapon ability is not lifted. Small in magnitude (flat is the minor component) and these auras are uncommon in vanilla.
- Suggested fix: apply the same physical `MOD_DAMAGE_PERCENT_DONE` product to `fixed_bonus` (it must be threaded from the world layer into `execute`, or `execute` must return the components for the caller to scale).
- Resolution: the flat bonus takes the weapon TOTAL_PCT. `spells::execute` (`crates/world-core/src/spells.rs`) gained a real `weapon_total_pct: f32` parameter and folds `let mut bonus = fixed_bonus as f32; if add_damage { bonus = bonus * weapon_total_pct + weapon_roll as f32 * weapon_pct; }` — `SpellEffects.cpp:3541-3560`'s `bonus = int32(bonus * weapon_total_pct);` then `bonus += int32(CalculateDamage(m_attackType, normalized) * weaponDamagePercentMod);`, in that order. The argument is fed from `MapState::land_spell` as `self.sim.aura.physical_damage_percent(caster)`, the product of the physical-school `MOD_DAMAGE_PERCENT_DONE` (79, `SpellAuraDefines.h:214`) amounts (`total_pct_product(masked_amounts(book.of(unit), 79, 0x1))`, `crates/world-core/src/world/aura_state.rs`). The stale "TOTAL_PCT is not modeled" comment the report called out is gone. Pinned by `physical_percent_done_aura_raises_weapon_damage` and `weapon_effects_fold_flat_into_percent` (green 2026-08-03). Known simplification, matching the port's single-roll fold: Rust always reads the MAINHAND TOTAL_PCT where upstream switches `UNIT_MOD_DAMAGE_MAINHAND/OFFHAND/RANGED` on `m_attackType`; with zero 1.12 rows carrying `SPELL_ATTR_EX3_REQUIRES_OFFHAND_WEAPON` (see F3) that differs only for the RANGED slot, whose roll already carries the same physical-79 product internally.

## F6: weapon roll added regardless of DmgClass; per-effect DamageMultiplier not applied [severity: minor]
- C++: src/game/Spells/SpellEffects.cpp:3529-3560 — the weapon `CalculateDamage` term is added only when `addDamage` (DmgClass MELEE/RANGED, or a `WEAPON_DAMAGE_NOSCHOOL` effect). A `DAMAGE_CLASS_MAGIC`/`NONE` weapon-percent spell adds only the flat bonus. Separately, Spell.cpp:6306 multiplies by `damageDoneMod` (the per-effect `m_damageDoneMultiplier`) and Spell.cpp:4516-4527 scales by the chain `DamageMultiplier`.
- Rust: crates/world-core/src/spells.rs:1467-1471 adds `weapon_roll * weapon_pct` whenever any weapon effect is present, with no DmgClass gate; the per-effect/chain damage multiplier is not applied to the weapon term.
- Difference: rare in vanilla (few weapon-effect spells are MAGIC/NONE class, and chain falloff on weapon abilities is uncommon), so low impact, but the gate and the multiplier are both absent.
- Suggested fix: gate the weapon-roll addition on `dmg_class ∈ {MELEE, RANGED}` or a NOSCHOOL effect, and thread the per-effect/chain multiplier into the weapon term.
- Resolution: both halves landed. (1) The DmgClass gate: `spells::execute` (`crates/world-core/src/spells.rs`) computes `let add_damage = matches!(spell.dmg_class, DAMAGE_CLASS_MELEE | DAMAGE_CLASS_RANGED) || noschool_weapon;` and adds the weapon roll (and the flat bonus's TOTAL_PCT) only under it, which is `Spell::EffectWeaponDamage`'s `switch (m_spellInfo->DmgClass) { case MELEE: case RANGED: addDamage = true; ... }` plus the `Effect[eff_idx] == SPELL_EFFECT_WEAPON_DAMAGE_NOSCHOOL` override (SpellEffects.cpp:3529-3541); `SPELL_DAMAGE_CLASS_MELEE = 2` / `_RANGED = 3` (`SharedDefines.h`). A MAGIC/NONE-class weapon-percent spell now contributes its flat bonus alone — pinned by `a_magic_class_weapon_percent_spell_adds_only_its_flat_bonus` (green 2026-08-03). (2) The per-effect multiplier: `MapState::land_spell` (`crates/world-core/src/world.rs`) applies `spells::chain_damage_falloff(spell, spell.first_weapon_effect(), chain_index)` to `outcome.weapon_damage` off its OWN effect slot, alongside the school-damage and heal slots — the `m_damagePerEffect[i] * DamageMultiplier[i]` fold, placed after the done/taken chain and before the crit roll as upstream orders it. Pinned by `a_chain_cast_loses_damage_on_every_jump` and `only_a_chain_flagged_effect_carries_a_falloff` (green 2026-08-03). The remaining `damageDoneMod` factor of the same C++ line is dormant on BOTH sides and was verified so rather than assumed: `Spell::SetDamageDoneModifier` has no caller anywhere in the classic oracle (only its declaration at Spell.h:790 and its definition at Spell.cpp:7881), so `m_damageDoneMultiplier` never leaves the `1.0f` its constructor writes (Spell.cpp:408-409); the port has no counterpart symbol at all.

## F7: attack-type selection keys off `IsRangedSpell`, not `GetWeaponAttackType` [severity: minor] [reachability: 3 of 414 weapon-damage rows; 1 live, gameplay-neutral] [OPEN — needs world.rs]
- C++: `classic/src/game/Spells/SpellMgr.cpp:333-356` (`GetWeaponAttackType`) selects the hand from
  the damage class first — `MELEE` → `OFF_ATTACK` if `SPELL_ATTR_EX3_REQUIRES_OFFHAND_WEAPON` else
  `BASE_ATTACK`; `RANGED` → `RANGED_ATTACK`; **default (MAGIC/NONE)** → `RANGED_ATTACK` only if
  `SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK` (bit 15, `0x8000`), else `OFF_ATTACK`/`BASE_ATTACK`.
- Rust: `crates/world-core/src/world.rs:24948` uses `spells::is_ranged(spell)` —
  `SPELL_ATTR_USES_RANGED_SLOT`, attribute bit 1 — as the sole ranged test.
- Difference, measured 2026-08-01 over the 414 rows carrying a weapon-damage effect
  (17 / 31 / 58 / 121, ids verified against `SpellEffectDefines.h:43,57,84,147`), the two predicates
  disagree on exactly three:
  | id | name | dmgclass | ranged-slot attr | upstream hand | port hand | live? |
  |---|---|---|---|---|---|---|
  | 8363 | Parasite | 3 (RANGED) | no | RANGED | **main** | yes — Blackfathom Oracle (4803), 1 spell-list + 1 EventAI row |
  | 18375 | Aynasha's Arrow | 0 (NONE) | yes, no `NORMAL_RANGED_ATTACK` | **BASE** | ranged | no — 0 `item_template` references |
  | 19881 | Shoot (TEST) | 1 (MAGIC) | yes, no `NORMAL_RANGED_ATTACK` | **BASE** | ranged | test row |
  Wand Shoot (5019) is *not* in the divergent set: it is `dmgclass 1` but carries
  `SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK`, so both paths agree on `RANGED_ATTACK`.
- The one live row is **gameplay-neutral today**: Parasite's caster is a creature, and for a creature
  attacker `roll_ranged_hand` and `roll_damage_hand` both roll the same
  `creature.min_damage..=creature.max_damage` template range. It becomes observable the moment a
  player-controlled unit casts a RANGED-class weapon-damage spell that lacks the ranged-slot
  attribute.
- Suggested fix: port `GetWeaponAttackType` as a pure helper (it is three branches over
  `dmg_class` + two `attributes_ex3` bits, a natural fit for
  `crates/world-core/src/world/combat_math.rs`) and select the roll from its result, replacing the
  `is_ranged` test. Per rule 7 the `is_ranged` spelling must then be **removed from this call site**
  so the two predicates cannot drift — it stays valid for `Spell::IsRangedSpell`'s other users
  (ammo/projectile cast flags), which is a genuinely different question. **The call site is
  `crates/world-core/src/world.rs:24948`, which this pass does not own — escalated, not deferred.**
- **FIXED (world.rs pass, 2026-08-01).** `GetWeaponAttackType` re-read at `SpellMgr.cpp:333-356`
  before editing; every id re-checked BY NUMBER: `SPELL_DAMAGE_CLASS_MELEE = 2` /
  `SPELL_DAMAGE_CLASS_RANGED = 3` (`SharedDefines.h:473-476`),
  `SPELL_ATTR_EX3_NORMAL_RANGED_ATTACK = 0x0000_8000` (`SpellDefines.h:153`),
  `SPELL_ATTR_EX3_REQUIRES_OFFHAND_WEAPON = 0x0100_0000` (`SpellDefines.h:162`). Note the default
  arm tests `NORMAL_RANGED_ATTACK` **before** the off-hand bit — the order matters and is preserved.
- The three divergent rows were re-measured against the live DB rather than trusted:
  ```
  $ PGPASSWORD=mangos psql -X -q -h 127.0.0.1 -U mangos -d mangos -c "SELECT id, spellname, dmgclass,
      attributes & 2 AS ranged_slot, attributesex3 & 32768 AS normal_ranged,
      attributesex3 & 16777216 AS req_offhand FROM vanilla.spell_template
      WHERE id IN (8363, 18375, 19881, 5019) ORDER BY id;"
     id   |    spellname    | dmgclass | ranged_slot | normal_ranged | req_offhand
    ------+-----------------+----------+-------------+---------------+-------------
     5019 | Shoot           |        1 |           2 |         32768 |           0
     8363 | Parasite        |        3 |           0 |             0 |           0
    18375 | Aynasha's Arrow |        0 |           2 |             0 |           0
    19881 | Shoot (TEST)    |        1 |           2 |             0 |           0
  ```
  Exactly as filed: Parasite is RANGED upstream and was main-hand here; 18375 / 19881 are BASE
  upstream and were ranged here; wand Shoot agrees under both spellings.
- Fail-first transcript (RED, helper absent):
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(weapon_attack_type_follows)'
  error[E0425]: cannot find function `weapon_attack_type` in this scope
  error[E0433]: failed to resolve: use of undeclared type `WeaponAttackType`
  ```
- GREEN:
  ```
  $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(weapon_attack_type_follows)'
      PASS world::tests::weapon_attack_type_follows_the_damage_class_not_the_ranged_slot_attribute
  ```
- Rule 4 honoured: `spells::is_ranged` is **gone from this call site**. It survives only where it
  answers `Spell::IsRangedSpell`'s own question (ammo / projectile cast flags, the ranged hit-table
  side, the auto-repeat arm) — four sites, all a different predicate.
- Dead code made live (rule 3): the off-hand arm now reaches `roll_damage_hand(offhand = true)`,
  which previously took `false` unconditionally from this path.
- Resolution: FIXED — pure `weapon_attack_type` + `WeaponAttackType`
  (crates/world-core/src/world.rs:601-641), consumed at world.rs:25290 (`land_spell`'s weapon roll),
  pinned by `weapon_attack_type_follows_the_damage_class_not_the_ranged_slot_attribute`.

## F8: physical `SPELL_EFFECT_SCHOOL_DAMAGE` is not armor-reduced — Eviscerate, Revenge, Shield Slam land unmitigated [severity: major]
Filed 2026-08-03 while verifying `#F1`'s resolution. F1 fixed the armor step for `outcome.weapon_damage`;
this is the same missing step on the other arm of the same C++ line, and it is the wider one.
- C++: `Spell::DoSpellHitOnUnit` (Spell.cpp:1277-1283) gates armor on the SPELL's school mask, not on
  which effect produced the number: `if (spellDamageInfo.damage > 0) { if (m_spellSchoolMask &
  SPELL_SCHOOL_MASK_NORMAL) spellDamageInfo.damage = Unit::CalcArmorReducedDamage(...); }`, where
  `spellDamageInfo.damage = m_damage` is the sum of every effect's contribution. A physical spell whose
  damage comes from `SPELL_EFFECT_SCHOOL_DAMAGE` (2) is mitigated exactly like one built from the
  weapon effects.
- Rust: `MapState::land_spell` (`crates/world-core/src/world.rs`) gates the armor block on
  `if outcome.weapon_damage > 0 && spell.school == 0`, and `spells::execute`
  (`crates/world-core/src/spells.rs`) accumulates `EFFECT_SCHOOL_DAMAGE | EFFECT_HEALTH_LEECH` into
  `outcome.school_damage`, a different field. The `school_damage` delivery block below it applies the
  partial-resist wheel (magic dmgclass only), immunity and absorb, and then calls `apply_damage` —
  which is `apply_damage_with`, and contains no armor mitigation of any kind. `combat::armor_reduced_damage`
  has exactly two production call sites in the whole crate: the weapon-spell block in `land_spell` and
  the auto-attack `swing`.
- Difference: every physical ability that deals its damage through effect 2 lands at full value.
  Measured on the live DB 2026-08-03: **258** `vanilla.spell_template` rows are `school = 0` AND
  `dmgclass IN (2,3)` AND carry effect id 2 in some slot; **70** of them are known by at least one live
  character, for **17,544** `vanilla.character_spell` rows. The top holders are Eviscerate 2098
  (3,727 characters) and 6760 (437), Hamstring 1715 (519), Shield Bash 72 (493), Revenge 6572 (477) and
  6574 (411), Mocking Blow 694 (463), Gouge 1776 (457), Kick 1766 (412) — plus Shield Slam
  (8242/15655, `effect1 = 6` aura + `effect2 = 2`) and Swipe. Against a plate target with ~40%
  mitigation a rogue's finisher currently hits for roughly 1.7× its correct value. (Mortal Strike is NOT
  affected — its ranks use effects 31/121 and go through the F1 path.)
- Suggested fix: hoist the armor step so it keys off the spell's school rather than off which outcome
  field is populated — `if spell.school == 0 { mitigate(outcome.weapon_damage); mitigate(outcome.school_damage); }`
  in `land_spell`, placed exactly where the current block sits (after the crit multiplier, before
  `apply_damage`). Guard against double-mitigation: the physical `school_damage` arm must not also take
  the magic partial-resist wheel, which it already does not (`dmg_class == DAMAGE_CLASS_MAGIC` gate).
- Owner slice: `crates/world-core/src/world.rs` (`land_spell`).
- Resolution: fixed. `combat::armor_reduced_damage` now runs on `outcome.school_damage`, gated on
  `spell.school == 0`, which it never did before — physical `SPELL_EFFECT_SCHOOL_DAMAGE` landed
  completely unmitigated. upstream: `Spell.cpp:1277-1283` gates armor on the spell's school applied to
  the summed `m_damage`, and `Unit.cpp:1847-1853` (`CalculateSpellDamage`) is the identical second
  site.
- **The coordinator's diagnosis of the regression this exposed was WRONG, and the correction is the
  more useful half.** Two Sapphiron tests started failing (`left: 25309, right: 25001`) and I read that
  as the mitigation ignoring the spell's school. It was not: the gate was `spell.school == 0` from the
  start. **My own fixtures were unfaithful** — both built `SpellTemplate::test_zeroed()` and never set
  `school`, so a spell whose docstring says "75,000 **frost** damage" carried `school = 0`, i.e.
  physical. Live row re-derived: `28524 school = 4`. They were green before only because armor never
  touched `school_damage` at all, which made the wrong school invisible. One line added to each
  fixture (`breath.school = SPELL_SCHOOL_FROST`); no assertion and no zeroed die was altered, and both
  now pin the school gate as genuine regression tests. Re-verified by mutation: deleting
  `spell.school == 0` fails all three.
- Reach, re-derived school-filtered rather than inherited: **258** `spell_template` rows are
  `school = 0 AND dmgclass IN (2,3)` with an effect-2 slot; **70** are known live across **17,544**
  `character_spell` rows and **4,776 distinct characters** — Eviscerate 2098 (3,727), Hamstring 1715
  (519), Shield Bash 72 (493), Revenge 6572 (477), Mocking Blow 694 (463), Gouge 1776 (457), Kick 1766
  (412). **1,463 non-physical effect-2 spells are correctly left untouched.** Zero school-0 spells
  carry both an effect-2 and a weapon effect, so per-field and summed mitigation are arithmetically
  identical here.
- Dead code woken, and it changes live damage numbers: Eviscerate against a plate target loses roughly
  half (6,000 armor at 60 is a ~52% cut), and Revenge, Shield Slam, Shield Bash, Hamstring, Gouge,
  Kick, Mocking Blow and Swipe move the same way. **Threat moves with it** — `apply_spell_threat` is
  fed the post-armor number, as upstream feeds it the post-`CalcArmorReducedDamage` value. Physical
  `SPELL_EFFECT_HEALTH_LEECH` (16 school-0 spells) heals its caster less, because the cap rides the
  damage actually dealt. Mortal Strike is unaffected — effects 31/121, already on the `#F1` path.
- Deliberately NOT touched, named: upstream's `CalculateDamageAbsorbAndResist` gates partial resist on
  `schoolMask & SPELL_SCHOOL_MASK_MAGIC`, not on `dmg_class`, so a school≠0 / dmgclass≠1 spell (28524
  itself is `dmgclass = 0`) resists upstream and not here. Pre-existing and adjacent; filed as `#F9`.

## F9: partial resist is gated on `dmg_class`, upstream gates it on the school mask [severity: minor]
Filed 2026-08-03 while landing `#F8`. Adjacent to that edit and deliberately not folded into it.
- C++: `Unit::CalculateDamageAbsorbAndResist` gates partial resistance on
  `schoolMask & SPELL_SCHOOL_MASK_MAGIC` — i.e. on the school, not the damage class.
- Rust: the port gates it on `dmg_class == DAMAGE_CLASS_MAGIC`.
- Difference: a spell with a magic school but a non-magic damage class resists upstream and does not
  here. Sapphiron's Frost Breath is exactly that shape — `school = 4`, `dmgclass = 0` — so it is
  currently unresistable where upstream allows a partial resist.
- Owner slice: `crates/world-core/src/world.rs` + `crates/world-core/src/combat.rs`.
- Resolution: fixed — **and the example I wrote into this finding is refuted.** The premise (wrong
  gate) holds, but the gate is not "school instead of class". `Unit::CalculateAbsorbResistBlock`
  (`Unit.cpp:2618`) passes `canResist = IsResistableSpell(spellInfo)`, and `SpellMgr.h:628` defines
  that as `entry->DmgClass != SPELL_DAMAGE_CLASS_NONE` — verified against the header. Sapphiron's
  Frost Breath 28524 is `dmgclass = 0` → `canResist = false`, so **upstream resists nothing on it
  either**. The correct gate is `dmg_class != NONE` **AND** `schoolMask & SPELL_SCHOOL_MASK_MAGIC`.
- Reach, re-derived: **118** `spell_template` rows are `dmgclass in (2,3) and school > 1`; of those
  **30** carry a `SCHOOL_DAMAGE` effect and **31** a periodic-damage aura. The headline is **Arcane
  Shot** (3044 + ranks 14281-14287, `dmgclass = 3, school = 6`) plus Serpent Sting, Volley and Black
  Arrow — hunter staples that were unresistable in this port.
- Pinned in both directions, and the second transcript IS the refutation: with the finding's literal
  remedy applied (`spell.school != SPELL_SCHOOL_NORMAL`),
  `assertion failed: !is_resistable(&shaped(DAMAGE_CLASS_NONE, 4))`.
- Note the helper is named `spells::takes_partial_resist` rather than after upstream's
  `IsResistableSpell`, because `typos` rejects "resistable"; the provenance cites the two callers and
  the one-line body instead.

# Acknowledged divergences
- Effect ids 17/31/58/121 verified against SpellEffectDefines.h:43/57/84/147 — correct in both spells.rs:24-29 and the crit-gate at world.rs:37950-37953. The dispatch hint's "122/123" do not correspond to weapon effects; no action.
- `normalized_weapon_speed` (world.rs:40833) == `Unit::GetAPMultiplier` normalized branch (Unit.cpp:10858-10871): 2H 3.3 / ranged-thrown 2.8 / dagger 1.7 / else 2.4, fist 2.4 handled via the unarmed branch. PARITY.
- Multi-effect fold order (flat accumulate, percent scales weapon roll AND prior flat) == `EffectWeaponDmg` (SpellEffects.cpp:3500-3524). PARITY; pinned by `weapon_effects_fold_flat_into_percent`.
- Hit table reuse: `spell_hit_result` MELEE/RANGED arm (world.rs:18319-18333) rolls `roll_ability_hit` with no dual-wield penalty, matching `MeleeSpellHitResult`. A `SPELL_MISS_BLOCK` deals zero damage in both (C++ skips `DoSpellHitOnUnit` for non-NONE miss; Rust routes Block to the missed list). PARITY.
- Crit: `damage_crit` gated by `SPELL_ATTR_EX3_IGNORE_CASTER_MODIFIERS` and the ×2 melee-ability multiplier match `DoSpellHitOnUnit` (Spell.cpp:1269-1275). PARITY for this slice.

# Deferred (tracked)
None specific to this slice in KNOWN. KNOWN states "weapon damage with AP" and the melee math are ported/audited; F1–F3 show the weapon-*spell* path does not reuse that audited melee pipeline — these are untracked gaps, not deferred items.

# Ledger & tag discrepancies
- KNOWN claims "the combat melee math ... is already audited PARITY/FIXED" and "weapon damage with AP" is ported. That is true for the auto-attack swing path (world.rs:22500+), but the weapon-*spell-effect* path (`land_spell`) bypasses `melee_bonus_damage` and `armor_reduced_damage` (F1, F2). The ledger's completeness implication for this surface is optimistic; F1–F3 are untracked gaps.
- spells.rs:1468 comment ("weapon-total-percent unit mod (TOTAL_PCT) defaults to 1.0 and is not modeled") is inaccurate: the same TOTAL_PCT *is* modeled for the weapon roll in `roll_damage_hand`, just not for the flat bonus (F5). Comment should be corrected.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: `EffectWeaponDmg`, `GetWeaponAttackType`, `Unit::CalculateDamage`, `Player::CalculateMinMaxDamage`, `Unit::GetAPMultiplier`, `Spell::CalculateSpellEffectDamage`, `DoSpellHitOnUnit` damage arm. All mapped to Rust counterparts via inspection (no provenance-tag grep needed — the handlers are inlined into `spells::execute` + `land_spell` + `roll_damage_hand` + `normalized_weapon_speed`).
- Constants verified against upstream files (not just tags): effect ids 17/31/58/121 (SpellEffectDefines.h), normalized speeds 3.3/2.8/1.7/2.4 (Unit.cpp:10860-10870), INVTYPE 2HWEAPON=17 / RANGED=15 / THROWN=25 / RANGEDRIGHT=26 / dagger subclass=15 (world.rs:40834-40841) — all match.
- Delegated (wow_srp/gtker): none — this slice is hand-computed math, not wire serialization.
- Tests run: `cargo test -p world-core weapon` → 2 passed (`weapon_effects_fold_flat_into_percent`, `physical_percent_done_aura_raises_weapon_damage`). No regression test exists for armor reduction / melee bonus on the spell path (the gap behind F1/F2).
