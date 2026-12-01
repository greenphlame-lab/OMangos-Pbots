---
area: spells (direct effects: damage / heal / weapon-damage / create-item)
slice: SpellEffects.cpp — EffectSchoolDMG(2), EffectHeal(10), EffectWeaponDmg(2/17/58/121/31), EffectHealthLeech(62), EffectCreateItem(24), EffectEnergize(30); damage/heal math + spell-power/coefficient
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-14
---

# Summary
The direct-damage / heal / weapon-damage / create-item / energize effects exercised by the
level-≤12 ability set are present and route through the documented one-landing-sequence in
`World::land_spell` (crates/world-core/src/world.rs:13403+) using `spells::execute`
(crates/world-core/src/spells.rs:840). For the *claimed* surface (no +spell-power gear on
players yet, single-effect weapon abilities, positive dice) the base-value roll, the heal/
energize/create-item paths, and the flat MOD_DAMAGE_DONE/TAKEN/HEALING aura adds are faithful.
The real divergences are in the spell-damage *bonus* pipeline, which is the explicit focus of
this slice: the upstream `Unit::SpellBonusWithCoeffs` machinery (spell-power coefficient ×
`CalculateLevelPenalty`) is absent entirely, and the +damage auras that upstream feeds *into*
that coefficient are instead added at a flat 1.0 in the Rust port. Weapon-damage normalization
(effect 121) and the multi-weapon-effect folding in `EffectWeaponDmg` are not modeled. None of
these change the claimed ≤12 numbers materially today (players carry no spell power, abilities
are single-effect), but they are behavioral gaps the M4.i ledger marks as "★ damage math" /
"✔" without qualification, so they are recorded as findings against the completeness claim.
There is zero offline test coverage of this math — both `spells::` tests are DB-gated and
ignored.

# Findings

## F1: spell-power coefficient + level penalty (`SpellBonusWithCoeffs`) is entirely unimplemented [severity: minor]
- C++: src/game/Entities/Unit.cpp:7253 (`Unit::SpellBonusWithCoeffs`), called from
  `SpellDamageBonusDone` (7363) and `SpellHealingBonusDone`. The done bonus is
  `total += int32(benefit * coeff * LvlPenalty)` where `coeff =
  spellProto->effectBonusCoefficient[idx]`, `benefit = SpellBaseDamageBonusDone(schoolMask)`
  (sum of gear/aura +spell-damage), and `LvlPenalty = CalculateLevelPenalty`
  (Unit.cpp:2818, `spellLevel<20 ? 1-(20-spellLevel)*0.0375 : 1`). There is also an AP-from-spell
  term (`effectBonusCoefficientFromAP`).
- Rust: MISSING. `SpellTemplate` (crates/world-core/src/spells.rs:210+) has no
  `effectBonusCoefficient` / `effectBonusCoefficientFromAP` / level-penalty fields; searched
  `rg "coeff|spell_power|SpellBonusWithCoeffs|level_penalty|effectBonusCoefficient"` across
  world.rs + spells.rs → no hits in the spell-bonus path. `land_spell` adds only the flat
  MOD_DAMAGE_DONE/TAKEN/HEALING aura totals (world.rs:13434-13456).
- Difference: a spell with a benefit (spell power) would, in C++, gain `benefit * coeff * penalty`.
  The Rust port adds nothing scaled by coefficient. Concretely *unobservable today* because the
  Player model carries no spell-power stat (entities.rs:191 has no such field), so `benefit` is
  effectively 0 for the claimed scope. It becomes a real divergence the moment +spell-damage gear
  or the holy/spell-power stat is modeled.
- Resolution: done (2026-06-14), and the MECHANISM HAS SINCE CHANGED — re-verified 2026-08-02.
  `SpellTemplate::bonus_coefficient: [f32; 3]` (`crates/world-core/src/spells.rs:424`) is today
  imported VERBATIM from the `spell_template.effectbonuscoefficient1..3` columns
  (`spells.rs:1594-1601`, whose comment reads "imported verbatim from the `spell_template` columns
  (classic source-of-truth); no runtime derivation"). The 2026-06-14 note below describes a runtime
  `CalculateDefaultCoefficient` / `coefficient_override` derivation with curated fixes, adopted
  because the pinned snapshot lacked those columns — that code and its
  `coefficient_override_matches_curated_fixes` test are GONE; the DB now carries the columns and a
  DB-gated import test (`spells.rs:5250-5297`) pins the real values by number instead
  (Frostbolt 0.163 on effect slot 1, Life Tap 0.8, Power Word: Shield 0.1). The application side is
  unchanged and live in four places: `spells::level_penalty` (`spells.rs:2539`, the port of
  `CalculateLevelPenalty`) and `spell.bonus_coefficient` are read together at
  `crates/world-core/src/world.rs:24324-24325`, `:25692-25731`, `:29396-29398` and
  `crates/world-core/src/world/aura_state.rs:398-417`. Pinned by
  `spells::tests::level_penalty_scales_only_below_twenty` (`spells.rs:4294`).
  THE SUB-GAP THE NOTE BELOW TRACKS IS ALSO CLOSED: `bonus_coefficient_from_ap: [f32; 3]`
  (`spells.rs:429`) is imported from `effectbonuscoefficientfromap1..3` (`spells.rs:1602-1606`),
  read at `world.rs:61284`, and pinned by the same import test (Garrote 0.03).
- Suggested fix: when the spell-power stat lands, add `effectBonusCoefficient[..]`/
  `effectBonusCoefficientFromAP[..]` columns to `SpellTemplate` and port `SpellBonusWithCoeffs`
  (coeff × level-penalty × benefit) into the bonus step of `land_spell`; until then leave a tag
  noting the deliberate gap.

## F2: +damage auras (MOD_DAMAGE_DONE, kind 13) are added flat, not coefficient-scaled [severity: minor]
- C++: Unit.cpp:7408 `SpellBaseDamageBonusDone` sums MOD_DAMAGE_DONE amounts into `benefit`,
  which `SpellBonusWithCoeffs` then multiplies by the spell's coefficient and level penalty
  (see F1). MOD_DAMAGE_DONE is +spell-power, not flat per-cast damage.
- Rust: world.rs:13439-13447 adds `modifier_total_masked(caster, MOD_DAMAGE_DONE, school_bit)`
  directly to `school_damage` at 100% (and adds MOD_DAMAGE_TAKEN from the target the same way).
- Difference: a +N spell-power aura adds the full N to every direct-damage spell in the Rust
  port; upstream adds `N * coeff * penalty` (e.g. Frostbolt's ~0.81 coeff, a low-rank nuke's
  much smaller coeff). For a hypothetical "+10 frost damage" aura on a rank-1 nuke the Rust port
  over-credits the bonus. The M4.i ledger marks kind 13 "★ damage math" without this caveat.
- Resolution: done with F1 (2026-06-14), re-verified 2026-08-02. The flat 100% add is gone: the
  damage path now computes `let penalty = spells::level_penalty(spell);` and
  `spell.bonus_coefficient.get(slot)`, then folds the caster's `MOD_DAMAGE_DONE` benefit (and the
  target's `MOD_DAMAGE_TAKEN`) as `benefit × coeff × penalty` — `crates/world-core/src/world.rs:24324-24325`
  for the direct path, `:25692-25798` for the spell-damage-bonus path, `:29396-29398` for the melee
  side, and `crates/world-core/src/world/aura_state.rs:398-417` for the periodic/aura side, which
  reads the same pair per effect index. The healing arm goes through the same helper with
  `MOD_HEALING`. Read F1's bullet for the caveat about where the coefficients now come from.
- Suggested fix: same as F1 — once coefficients exist, feed MOD_DAMAGE_DONE through the
  coefficient term rather than adding it raw. The wand exclusion (`EquippedItemClass==-1 &&
  EquippedItemInventoryTypeMask==0`, Unit.cpp:7416-7418) is also not applied by
  `modifier_total_masked`; minor.

## F3: weapon-damage normalization (effect 121) is ignored [severity: minor]
- C++: EffectWeaponDmg (SpellEffects.cpp:3508) sets `normalized = true` for
  SPELL_EFFECT_NORMALIZED_WEAPON_DMG, then `CalculateDamage(m_attackType, normalized)`
  (Unit.cpp:2775) calls `Player::CalculateMinMaxDamage(.., normalized, ..)`, which substitutes a
  fixed normalized weapon speed (2.0/2.4/3.3/1.7 by type) for the real delay when computing the
  AP contribution.
- Rust: `roll_damage_hand` (world.rs:28844) always uses the real `weapon.delay_ms` for the AP
  term; `spells::execute` treats EFFECT_NORMALIZED_WEAPON_DMG (121) identically to
  EFFECT_WEAPON_DAMAGE (spells.rs:852) — `weapon_roll + value`, no normalization.
- Difference: for a 121 ability on a slow weapon (delay > normalized speed) the Rust AP rider is
  larger than upstream; on a fast weapon it is smaller. Sinister Strike (effect 121, level 1
  rogue) is in scope, so the per-hit AP contribution diverges by `(real_speed/norm_speed)`.
  The M4.i ledger lists 121 as "✔".
- Resolution: done exactly as suggested (2026-06-14), re-verified 2026-08-02.
  `spells::is_normalized_weapon_spell(spell)` (`crates/world-core/src/spells.rs:3439-3441`) is
  `spell.effect.contains(&EFFECT_NORMALIZED_WEAPON_DMG)` — the port of
  `IsSpellHaveEffect(spell, SPELL_EFFECT_NORMALIZED_WEAPON_DMG)` — and the flag it produces selects
  `combat_math::normalized_weapon_speed(inventory_type, item_subclass)`
  (`crates/world-core/src/world/combat_math.rs:406-422`) for the attack-power rider instead of the
  real weapon speed. CONSTANTS CHECKED BY NUMBER against `Unit::GetAPMultiplier`'s normalized
  branch: `INVTYPE_2HWEAPON` 17 → 3.3, `INVTYPE_RANGED` 15 / `INVTYPE_THROWN` 25 /
  `INVTYPE_RANGEDRIGHT` 26 → 2.8, `ITEM_SUBCLASS_WEAPON_DAGGER` 15 → 1.7, else 2.4. Sinister Strike
  now uses the normalized speed.
- Suggested fix: thread a `normalized` flag from the weapon-effect kind into `roll_damage_hand`
  and clamp the AP term's speed to the normalized table (Player::CalculateMinMaxDamage).

## F4: multi-weapon-effect folding in EffectWeaponDmg not modeled [severity: minor]
- C++: EffectWeaponDmg (SpellEffects.cpp:3499-3567) computes a single result across *all* weapon
  effect slots: `fixed_bonus` accumulates flat slots, then a WEAPON_PERCENT_DAMAGE slot both sets
  `weaponDamagePercentMod` AND multiplies the accumulated `fixed_bonus` into it; final damage is
  `((fixed_bonus) * weapon_total_pct) + CalculateDamage * weaponDamagePercentMod`. The handler
  guards (`if j > eff_idx return`) so it runs once.
- Rust: `spells::execute` (spells.rs:852-857) processes each weapon effect independently:
  flat slots add `weapon_roll + value` (so `weapon_roll` is double-counted if two weapon effects
  coexist), and percent slots add `weapon_roll * value / 100` separately. No folding of
  `fixed_bonus` into the percent, and `weapon_total_pct` (UNIT_MOD_DAMAGE_* TOTAL_PCT) is not
  applied to the bonus.
- Difference: any spell combining a flat weapon-damage effect with a WEAPON_PERCENT_DAMAGE
  effect (or two flat weapon effects) gets a different, larger number than upstream. No ≤12
  ability in the audited set combines them (the audit shows them on disjoint spells), so this is
  latent; flagged because the executor's shape will mis-handle such a spell silently.
- Resolution: done (2026-06-14), re-verified 2026-08-02 — the double-counting is gone.
  The weapon-effect walk folds in one pass (`crates/world-core/src/spells.rs:2570-2647`): flat slots
  accumulate into `let mut fixed_bonus = 0_i32;` (`spells.rs:2577`, `+= value` at `:2601`), a percent
  slot both scales the weapon roll AND multiplies the accumulated flat into itself —
  `fixed_bonus = (fixed_bonus as f32 * flat_pct) as i32;` (`spells.rs:2613`, whose comment quotes
  `EffectWeaponDamage`'s `fixed_bonus = int32(fixed_bonus * (custom ? 2.5 : weaponPct))`) — and the
  weapon roll is added once at `spells.rs:2647`. Pinned by
  `spells::tests::weapon_effects_fold_flat_into_percent` (`spells.rs:4315`). NOT modelled, as the
  note below says: the `TOTAL_PCT` weapon unit-mod, which defaults to 1.0.
- Suggested fix: when a real multi-weapon-effect ≤12 spell appears (or before claiming the
  effect family complete), port the single-pass folding from EffectWeaponDmg rather than summing
  per slot.

## F5: negative dice ranges are clamped to zero in the base-value roll [severity: minor]
- C++: WorldObject::CalculateSpellEffectValue (Object.cpp:2991-3010) rolls
  `irand(randomPoints, baseDice)` or `irand(baseDice, randomPoints)` ordered by sign — it
  preserves negative ranges (rand..1).
- Rust: `effect_value` (spells.rs:920-931) does `dice_min = base_dice.max(0)` and
  `dice_max = die_sides.max(dice_min)`, dropping any negative die side and any reversed range.
- Difference: an effect with a negative `EffectDieSides`/`EffectBaseDice` (rare, used by some
  reduce-style effects) would roll wrong. Damage/heal effects in scope use positive dice, so no
  ≤12 divergence; noting because it is a silent value-altering clamp on the shared roll helper.
- Suggested fix: order the range by sign (mirroring `irand`) instead of clamping the floor to 0.
- Resolution: done exactly as suggested (2026-06-14), re-verified 2026-08-02. `effect_value`'s die
  roll is now `match random_points { 0 | 1 => base_dice, _ =>
  rng.random_range(base_dice.min(random_points)..=base_dice.max(random_points)) }`
  (`crates/world-core/src/spells.rs:3516-3523`) — ordered by sign, so a reversed (negative) range is
  preserved rather than clamped to zero, and a 0/1 die contributes just the base dice, both matching
  `WorldObject::CalculateSpellEffectValue`. The function's return is signed all the way out
  (`spells.rs:3528`), so a reduction aura keeps its negative magnitude. Pinned by
  `spells::tests::effect_value_at_preserves_a_negative_grant` (`spells.rs:5423`).

# Acknowledged divergences
- Heal path (EffectHeal, SpellEffects.cpp:1834): Rust applies MOD_HEALING flat then spellmods
  (world.rs:13449-13464) — faithful to `SpellHealingBonusDone`'s flat term for the no-spell-power
  scope; the coefficient gap is F1/F2.
- Energize (EffectEnergize, SpellEffects.cpp:2082): Rust clamps to max power and emits the
  energize log + power update (world.rs:13566-13583). The level-multiplier special cases
  (9512/24571/24532, all level 40+/60) and the rogue-5530 skip are out of the ≤12 scope —
  EXPECTED-MISSING, not findings.
- CreateItem (effect 24): "★ conjured food/water, quest creates" — present via the
  CREATE_ITEM world-effect arm; not re-audited here (item placement is the inventory slice).
- EffectSchoolDMG family-specific arms (Bloodthirst icon 38, Shield Slam, Conflagrate, Ferocious
  Bite) are all level 40+ — EXPECTED-MISSING. Eviscerate's combo damage is carried by
  `points_per_combo` (spells.rs:866); only its small `AP*combo*0.03` rider (SpellEffects.cpp:333)
  is unmodeled — sub-finding under "completeness" but immaterial at ≤12 AP.
- The damaging-cast → mutual-combat-entry, non-melee damage log, partial-resist wheel for
  non-binary magic, school-immunity gate, and proc triggers (world.rs:13469-13549) match the
  reference's landing order.

# Deferred (tracked)
- EffectHealthLeech (effect 62) is NOT in the M4I_AUDIT ledger — no level-≤12 ability uses it
  (Drain Life is a periodic-leech aura, not effect 62; Health Funnel/Death Coil are 40+). It
  falls to `log_unported_effect` (world.rs:12985). EXPECTED-MISSING per the slice's scope rule,
  not a finding.
- Talents/spellmods beyond the SPELLMOD_DAMAGE/ALL_EFFECTS already wired: task #51 (M4.q),
  per UPSTREAM_SYNC.md.

# Ledger & tag discrepancies
- M4I_AUDIT.md marks effect 2 SCHOOL_DAMAGE "✔", 10 HEAL "✔", 121 NORMALIZED_WEAPON_DMG "✔",
  58 WEAPON_DAMAGE "✔", 17 NOSCHOOL "✔", 31 WEAPON_PERCENT_DAMAGE "✔", and aura 13
  MOD_DAMAGE_DONE "★ damage math" — none of these note the missing spell-power coefficient (F1),
  the flat-add of MOD_DAMAGE_DONE (F2), the missing weapon normalization (F3), or the
  multi-weapon-effect folding (F4). These are completeness over-claims for a "ported" effect
  family; the gaps are immaterial only because no spell-power stat exists yet. Recommend a
  footnote in M4I_AUDIT.md and the UPSTREAM_SYNC.md "Spells/auras" note that direct-damage
  spell-power coefficients are deferred until the +damage stat is modeled.
- `spells::execute`'s doc tag cites `Spell::CalculateDamage / Unit::CalculateSpellDamage`
  (spells.rs:913) for `effect_value`; the actual canonical base-value formula is
  `WorldObject::CalculateSpellEffectValue` (Object.cpp:2963). Minor tag target drift — the
  per-level scaling (`real_points_per_level`, maxLevel/baseLevel clamp, Object.cpp:2979-2989)
  lives there and is NOT applied by `effect_value` (it ignores `real_points_per_level` despite
  the field existing on `SpellTemplate`). Immaterial for fixed-base ≤12 nukes but is another
  silent base-value gap.

# Out of scope
None of the Do-NOT-port subsystems (Eluna/PlayerBot/SOAP/AHBot/Anticheat/extractors) appear in
this slice.

# Coverage
- C++ symbols in slice: 7 handlers (EffectSchoolDMG, EffectHeal, EffectWeaponDmg, EffectHealthLeech,
  EffectCreateItem, EffectEnergize, + shared CalculateSpellEffectDamage/SpellBonusWithCoeffs/
  SpellDamageBonusDone/SpellHealingBonusDone/CalculateSpellEffectValue). Mapped via tags/inspection: 6
  (SchoolDMG, Heal, WeaponDmg, CreateItem, Energize, base-roll). Missing/unmodeled: SpellBonusWithCoeffs
  (F1), normalization (F3), multi-effect folding (F4), HealthLeech (out-of-scope/deferred).
- Delegated (wow_srp/gtker): none — this is hand-written gameplay math, no wire layout in scope.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib spells::` → 0 passed, 2 ignored
  (both DB-gated: `frostbolt_is_binary_and_fireball_is_not`, `sinister_strike_resolves_against_real_data`),
  156 filtered out. No offline coverage of the damage/heal/coefficient math; the divergences in
  F1-F5 are unpinned by any test.

## Fix history — spell-power coefficient slice (2026-06-14)
HISTORICAL, and **partly out of date** — re-verified against today's tree on 2026-08-02, with each
finding's current evidence moved into its own `- Resolution:` bullet. Two things below no longer
describe the code: the coefficients are no longer derived at runtime from a cast-time formula with
curated overrides (they are imported verbatim from the `spell_template` columns, which the DB now
carries), and the `effectBonusCoefficientFromAP` "sub-gap (tracked)" has since been closed.

All five findings addressed.

- **F1 + F2** (spell-power coefficient + level penalty; MOD_DAMAGE_DONE fed through the coefficient):
  `SpellTemplate` now carries a per-effect `bonus_coefficient: [f32; 3]`, computed in
  `SpellStore::load` from the canonical cast-time formula (`CalculateDefaultCoefficient` /
  `GetSpellCastTimeForBonus`: castTime/3500 × DoT factor, with the DoT/AoE/multi-effect/leech
  penalties), with curated effect-0 overrides ported from classic-db `cmangos_fixes` (Life Tap,
  absorb shields, totems, Health Funnel, …) via `coefficient_override`. **Data note:** the pinned
  classic-db snapshot (`Full_DB` z2815) predates the `EffectBonusCoefficient` columns, so importing
  the stored data would have yielded all-zeros (no spell power at all); the computed formula
  reproduces the real game coefficients (e.g. Frostbolt ≈ 0.81 from 3000ms ×0.95 for its slow). This
  was a deliberate, user-approved choice over importing the degenerate snapshot data. `land_spell`
  now adds `benefit × coeff × level_penalty` for MOD_DAMAGE_DONE (caster) + MOD_DAMAGE_TAKEN
  (target) on damage and MOD_HEALING on heals, instead of the flat 100% add. `level_penalty` ports
  `CalculateLevelPenalty`. **Sub-gap (tracked):** the `effectBonusCoefficientFromAP` term (AP-scaled
  riders on ~4 bleed abilities — Garrote/Rake/Pounce/Swipe, applied on periodic ticks not the direct
  path) is not modeled; it is a distinct AP mechanism with no default formula (only curated data).
- **F3** (weapon normalization, effect 121): `roll_damage_hand` takes a `normalized` flag; when set
  the AP rider uses the fixed normalized speed (`normalized_weapon_speed`: 2H 3.3, ranged/thrown 2.8,
  dagger 1.7, else 2.4, fist 2.4) per `Unit::GetAPMultiplier`. `land_spell` passes
  `spells::is_normalized_weapon_spell(spell)` (Sinister Strike now uses normalized speed).
- **F4** (multi-weapon-effect folding): `execute` now folds all weapon effects in a single pass —
  flat slots accumulate into `fixed_bonus`, a percent slot scales the weapon roll AND multiplies the
  accumulated flat into itself — matching `Spell::EffectWeaponDamage`, instead of double-counting the
  weapon roll per slot. (The `TOTAL_PCT` weapon unit-mod defaults to 1.0 and is not modeled.)
- **F5** (negative dice): `effect_value` now orders the die roll by sign
  (`base_dice.min(random_points)..=max`) and contributes just the base dice for a 0/1 die, matching
  `WorldObject::CalculateSpellEffectValue`, instead of clamping the floor to zero.
- Tests added (offline): `spells::tests::{coefficient_override_matches_curated_fixes,
  level_penalty_scales_only_below_twenty, weapon_effects_fold_flat_into_percent}`. F5 is exercised by
  the existing roll path; the DB-gated `prevention_type_*` test loads the now-`&Dbc`-taking store.
- **Still tracked (ledger note):** `effectBonusCoefficientFromAP`, the `real_points_per_level`
  base-value scaling (the separate Object.cpp note), and the wand-aura exclusion on MOD_DAMAGE_DONE.

## Fix history — per-level base scaling (2026-06-14)
Re-verified 2026-08-02: `effect_value` carries the per-level block at
`crates/world-core/src/spells.rs:3506-3514` — `if points_per_level != 0.0 { let mut level =
caster_level; if spell.max_level > 0 { level = level.min(max_level); } level =
level.max(base_level) - spell_level; base += (level as f32 * points_per_level) as i32; }` — over
`SpellTemplate::base_level` (`spells.rs:342`) and `real_points_per_level` (`spells.rs:374`).

The `real_points_per_level` base-value gap (the ledger-discrepancy note above) is now closed.
`SpellTemplate` gained `base_level`/`max_level`, and `effect_value` ports
`WorldObject::CalculateSpellEffectValue`'s per-level block: `level = clamp(rank, baseLevel..=maxLevel)
- spellLevel; base += level × EffectRealPointsPerLevel`. The caster's `rank` is threaded in as
`caster_level` (a new `spell_rank_level` helper = `GetSpellRank/5`: a player's level — the class
schools' skill is always 5×level so `skill/5 == level` — and a creature's `level/5` matching base
`Unit::GetSpellRank`). `EffectDicePerLevel` is 0 across all 1.12 rows, so the random-per-level term
is intentionally omitted. This was a reachable divergence: every ranked nuke/heal previously dealt
its rank-1 base regardless of caster level (415 low-level spells scale, incl. Frostbolt 133, Fireball
143, Lightning Bolt, the Lesser/Healing Wave heals). `execute`/`effect_count`/`rolled_aura_values`
now take `caster_level`. Test: `spells::tests::ranked_effect_scales_base_by_caster_level`.
Remaining tracked: `effectBonusCoefficientFromAP` and the wand-aura exclusion.
