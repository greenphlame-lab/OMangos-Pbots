---
area: combat
slice: Spell damage/healing bonus math — Unit::SpellDamageBonus{Done,Taken}, SpellHealingBonus{Done,Taken}, SpellBonusWithCoeffs, SpellBase{Damage,Healing}Bonus{Done,Taken}, CalculateLevelPenalty; coefficient derivation + flat/%/coeff application
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
status: PARTIAL (F1/F2/F4/F6/F7/F8 resolved; F4/F8 re-verified 2026-08-03; F3/F5 still carry BLOCKED in the ledger and were not part of that pass)
---

# Summary
The Rust port folds spell power into damage/heal via `spell_power_delta` (world.rs)
= `benefit × coeff × level_penalty`, matching the *shape* of `Unit::SpellBonusWithCoeffs`
exactly (same truncation toward zero, same penalty formula). Two real behavioral
defects exist in the surrounding math. (1) The "+healing done" benefit queries aura
type **115 (`SPELL_AURA_MOD_HEALING`)**, which in 1.12 is the *taken* aura; the actual
"+healing power" aura is **135 (`SPELL_AURA_MOD_HEALING_DONE`)** — so +healing gear/talents
are never applied to heals while a taken-side aura is mis-applied as a done bonus.
(2) The entire percent-modifier chain (`DoneTotalMod`/`TakenTotalMod`:
`MOD_DAMAGE_PERCENT_DONE`=79, `MOD_DAMAGE_PERCENT_TAKEN`=87, `MOD_HEALING_DONE_PERCENT`=136,
`MOD_HEALING_PCT`=118, the `_versus`/creature-type flats, and the creature elite
`_GetSpellDamageMod`) is absent — caster %damage/%healing buffs and the creature rank
scaler do not affect spell output. Additionally the coefficient is **computed** from the
legacy cast-time formula at load, while upstream now reads the curated `spell_dbc`
coefficient straight from the table; the ported formula itself omits the 30 000 ms DoT
cap. AP-based coefficients (`effectBonusCoefficientFromAP`) and the
`SPELLMOD_SPELL_BONUS_DAMAGE` coefficient spellmod are unmodeled. Deferred aura kinds
(per M4I_AUDIT) are not counted as findings.

# Findings

## F1: "+healing done" reads the wrong aura type (115 vs 135) [severity: major]
- C++: src/game/Entities/Unit.cpp:7561-7568 (`SpellBaseHealingBonusDone`) sums
  `SPELL_AURA_MOD_HEALING_DONE` = **135** (SpellAuraDefines.h:270). The taken side,
  `SpellBaseHealingBonusTaken` (Unit.cpp:7590-7599), sums `SPELL_AURA_MOD_HEALING` = **115**.
- Rust: crates/world-core/src/world.rs:14301 and :14523 — `const MOD_HEALING: u32 = 115;`
  is used as the *done* benefit for both the direct-heal path (14545) and the periodic-heal
  path (14316). No query of aura 135 exists anywhere (`rg "135|MOD_HEALING_DONE"` → none).
- Difference: Any +healing-power source (healing gear `m_miscvalue & schoolMask` aura 135,
  e.g. +Healing on cloth) contributes **0** to heals. Meanwhile aura 115 (the taken-side
  flat, including healing debuffs) is incorrectly added as a caster done bonus. Concrete:
  a priest with +200 healing gear casting Greater Heal gets only base+coeff×0, i.e. the
  spell-power term vanishes; a target under a -50 MOD_HEALING flat would, on the caster,
  reduce the caster's own outgoing heals.
- Suggested fix: query aura **135** for the healing-done benefit; keep 115 for a (currently
  absent) taken-side flat. Do not apply.
- Resolution: FIXED. Replaced `const MOD_HEALING = 115` with `MOD_HEALING_DONE = 135` (verified
  against SpellAuraDefines.h:270) on both heal-bonus sites — direct heal at
  crates/world-core/src/world.rs:~14546 (`land_spell`) and periodic heal at :~14318
  (`apply_spell_auras`). Provenance comments now state 135 is the +healing-done aura and 115 is
  the taken side. Test `healing_done_reads_aura_135_not_115` pins it.

## F2: percent damage/heal modifier chain (DoneTotalMod/TakenTotalMod) not applied [severity: major]
- C++: Unit.cpp:7320-7337 (`MOD_DAMAGE_PERCENT_DONE`=79, `_versus`/`_creature` flats and
  multipliers), :7387 (`MOD_DAMAGE_PERCENT_TAKEN`=87), :7484-7486 (`MOD_HEALING_DONE_PERCENT`
  =136), :7523-7529 (`MOD_HEALING_PCT`=118, max-neg + max-pos), and :7317-7318
  (`Creature::_GetSpellDamageMod(Rank)` elite/boss scaler). Final form is
  `(pdamage + DoneTotal*stack) * DoneTotalMod`.
- Rust: world.rs:14517-14555 applies only the additive `spell_power_delta`; there is no
  `DoneTotalMod`/`TakenTotalMod` multiplier (`rg "MOD_DAMAGE_PERCENT|TotalMod|_versus"` in
  the bonus path → none). The only percent multiplier in the file is `apply_total_pct`
  (32694) for `TOTAL_PCT` stat auras, not wired into spell output.
- Difference: %-spell-damage/%-healing buffs and debuffs are inert for spell output.
  Concrete: a mob under a +20% MOD_DAMAGE_PERCENT_TAKEN takes the same spell hit as
  without it; a caster with a +10% MOD_DAMAGE_PERCENT_DONE shadow buff deals base damage;
  an elite/boss caster does not get its rank spell-damage multiplier. (Talent spellmods
  via `modded_value` SPELLMOD_DAMAGE *are* applied at 14559 — those are a different,
  spell-affect-masked channel, not these school-masked percent auras.)
- Suggested fix: build a `done_total_mod`/`taken_total_mod` from auras 79/87/136/118 (and
  the creature rank scaler) and multiply the post-additive value, floored at 0. Do not apply.
- Resolution: FIXED. Added `World::spell_damage_done_mult` (79, school-masked),
  `spell_damage_taken_mult` (87, school-masked), `healing_done_mult` (136, unmasked product),
  and `healing_taken_mult` (118, max-neg × max-pos), each mirroring the matching C++ aura scan
  exactly. The bonus block in `land_spell` (world.rs:~14533) and the periodic block in
  `apply_spell_auras` (world.rs:~14320) now compute `(value + DoneTotal) * DoneTotalMod *
  TakenTotalMod`, floored at 0, via free helpers `percent_mult_product`,
  `healing_taken_mult_from`, and `apply_total_mult`. Tests `percent_done_multiplier_scales_spell_damage`,
  `percent_taken_multiplier_scales_damage_on_victim`, `masked_amounts_filters_by_school_bit`, and
  `healing_taken_applies_max_negative_and_positive_once` pin the math.
  NOTE — creature elite/boss rank scaler `Creature::_GetSpellDamageMod` (Unit.cpp:7318) is
  config-driven (`Rate.Creature.*.SpellDamage`) and defaults to **1.0 for every rank**
  (World.cpp:444-448); there is no config subsystem in this port, so the faithful default
  contribution is an identity multiply and was intentionally omitted (documented in
  `spell_damage_done_mult`). NOTE — the upstream wand-only filter on aura 79
  (`EquippedItemClass==-1 && EquippedItemInventoryTypeMask==0`) is not modeled because
  `ActiveAura` does not carry those fields; this matches the existing flat-done path's
  simplification and is documented inline.

## F3: coefficients computed from the legacy formula, not read from spell_dbc [severity: major]
- Resolution: live vanilla 2026-08-06: 7024 of 22374 spells carry a non-zero effectbonuscoefficient; Frostbolt 116 effect2=SCHOOL_DAMAGE coeff 0.163, Fireball 25306 1.0, Flash Heal 2061 0.429 (=1.5/3.5), SW:Pain 589 0.067 (=0.4/6 ticks). The #[ignore]d guard spells::tests::imported_coefficients_match_reference_data PASSES against this DB.
- C++: Unit.cpp:7260-7269 (`SpellBonusWithCoeffs`) reads `spellProto->effectBonusCoefficient
  [effectIndex]` (DBCStructure.h:809, loaded from the `spell_dbc` SQL table via
  `ObjectMgr::LoadSpellTemplate`, Unit.cpp uses it verbatim). The runtime formula
  `CalculateDefaultCoefficient`/`GetSpellCastTimeForBonus` (SpellMgr.cpp:174-331) survives
  ONLY as the `.debug spellcoefs` diagnostic (debugcmds.cpp:1295-1296); it is *not* on the
  live damage path (`rg` confirms no other callers).
- Rust: crates/world-core/src/spells.rs:613-627 computes `bonus_coefficient[]` at load via
  `effect_bonus_coefficient`→`default_coefficient` (the ported formula, :958-998) plus a
  14-entry `coefficient_override` table (:922-947) for effect 0.
- Difference: the authoritative upstream coefficient is the curated per-effect `spell_dbc`
  value; the Rust value is a runtime re-derivation that classic-db's curated column exists
  precisely to replace. For any spell whose `spell_dbc.effectBonusCoefficient` differs from
  `castTime/3500`-derived value and is not in the 14-entry override list (e.g. spells with
  hand-tuned coefficients, hybrid/utility effects), the spell-power scaling diverges. This
  is the KNOWN "computed not imported" tradeoff; recorded as a finding because for
  LEDGER_STATUS=partial the *implemented* coefficient surface is what is audited, and it is
  derived rather than sourced from the parity-bearing table.
- Suggested fix: import `effectBonusCoefficient`/`effectBonusCoefficientFromAP` per effect
  from the world DB `spell_dbc` rows into `SpellTemplate`, dropping the load-time formula.
  Do not apply.

## F4: DoT max-ticks omits the 30 000 ms (200%) cap [severity: minor]
- C++: SpellMgr.cpp:282-284 (`GetSpellAuraMaxTicks`) clamps `DotDuration` to 30000 before
  `DotDuration / amplitude`, and returns the default `6` when no periodic effect is found,
  `1` when duration is 0.
- Rust: spells.rs:1002-1012 (`aura_max_ticks`) uses the full duration with no 30000 cap,
  returns `0` (not `6`) when no non-zero amplitude is found, and `0` when duration is 0;
  `default_coefficient` then divides only `if ticks > 0`.
- Difference: for a DoT with duration > 30 s the C++ uses 30000/amp ticks (a smaller tick
  count → larger per-tick coefficient), the Rust uses the full duration → more ticks →
  smaller per-tick coefficient. Per-tick spell-power scaling for long DoTs (and channels
  converted to DoT) diverges. The `0` vs `6`/`1` default only matters for malformed
  periodic spells lacking an amplitude.
- Suggested fix: cap `duration` at 30000 in `aura_max_ticks` and mirror the `1`/`6`
  fallbacks. Largely moot if F3's table-import lands. Do not apply.
- Resolution: resolved by deletion rather than by adding the 30 000 ms clamp, which is the correct outcome. The load-time derivation the finding measured is gone - `rg 'fn aura_max_ticks|fn default_coefficient' crates/` returns 0 hits (checked 2026-08-03); F3's table import replaced it, so `SpellTemplate::bonus_coefficient` / `bonus_coefficient_from_ap` are read straight from `spell_template.effectbonuscoefficient1..3` in `crates/world-core/src/spells.rs`, leaving no per-tick re-derivation to cap. Upstream's own `GetSpellAuraMaxTicks` (SpellMgr.cpp:276) is off the live damage path: its only caller is `CalculateDefaultCoefficient` (SpellMgr.cpp:314-323), whose only callers are `debugcmds.cpp:1295-1296` (`.debug spellcoefs`) - re-verified by `rg 'GetSpellAuraMaxTicks|CalculateDefaultCoefficient' src/` over the oracle, no other hit. Pinned by `imported_coefficients_match_reference_data` in `crates/world-core/src/spells.rs` (`cargo nextest run -p world-core --run-ignored all -E 'test(/imported_coefficients_match_reference_data/)'` green 2026-08-03).

## F5: AP-derived spell coefficient (effectBonusCoefficientFromAP) unmodeled [severity: minor]
- Resolution: live vanilla 2026-08-06: exactly 18 spells carry a non-zero effectbonuscoefficientfromap — the 6 Garrote, 4 Rake, 3 Pounce Bleed and 5 Swipe ranks the note itself named, i.e. the whole expected set. Garrote 703 = 0.03, Rake 1822 = 0.01.
- C++: Unit.cpp:7264-7268 — when `donePart` and `effectBonusCoefficientFromAP[idx] > 0`,
  adds `ap_bonus × (GetTotalAttackPowerValue(ranged?RANGED:BASE) + ap_benefit)` to `total`.
- Rust: no field/usage for an AP coefficient (`rg "from_ap|CoefficientFromAP|ap_benefit"`
  → none); `SpellTemplate` carries only `bonus_coefficient: [f32;3]`.
- Difference: classic vanilla has very few AP-scaling caster spells, so observable impact
  is small, but any such effect gets no AP rider. Tie to F3 (import both columns).
- Suggested fix: carry `effectBonusCoefficientFromAP[3]` and add the AP term on the done
  part. Do not apply.

## F6: SPELLMOD_SPELL_BONUS_DAMAGE not applied to the coefficient [severity: minor]
- C++: Unit.cpp:7276-7284 — when `coeff != 0`, the coefficient is scaled by
  `SPELLMOD_SPELL_BONUS_DAMAGE` (×100, ApplySpellMod, /100) before `total += benefit*coeff
  *LvlPenalty`.
- Rust: `spell_power_delta` (world.rs:32714) takes the raw `bonus_coefficient` with no
  spellmod applied to it (only SPELLMOD_ALL_EFFECTS/DAMAGE/DOT are applied to the *value*,
  not the coefficient).
- Difference: talents that increase the spell-power *coefficient* of a spell (the
  SPELLMOD_SPELL_BONUS_DAMAGE class) have no effect on the spell-power term. Narrow talent
  set; minor.
- Suggested fix: run SPELLMOD_SPELL_BONUS_DAMAGE on the coefficient before the fold. Do not
  apply.
- Resolution: FIXED. Added `pub const SPELLMOD_SPELL_BONUS_DAMAGE: u32 = 24;`
  (spells.rs:512, SpellDefines.h:420 verified). Added `MapTask::modded_coeff`
  (world.rs:~16486) which mirrors Unit.cpp:7276-7284 exactly: it skips a zero coefficient,
  scales the coefficient to integer hundredths (`coeff_to_hundredths`, world.rs:~34800),
  runs the existing `apply_spell_mods` percent machinery, then folds back
  (`coeff_from_hundredths`). Applied at all three `spell_power_delta` sites — direct
  school-damage (world.rs:~14731), direct heal (world.rs:~14756), and periodic ticks
  (world.rs:~14424). Test: `spell_bonus_damage_spellmod_scales_the_coefficient_in_hundredths`
  (world.rs tests) pins the ×100/÷100 round trip. `cargo nextest run -p world-core` green.

## F7: spirit→spell-power auras (174/175) unmodeled [severity: minor]
- C++: Unit.cpp:7430-7439 (`MOD_SPELL_DAMAGE_OF_STAT_PERCENT`=174) and :7579-7585
  (`MOD_SPELL_HEALING_OF_STAT_PERCENT`=175) add `GetStat(SPIRIT) × amount / 100` to the
  player advertised benefit.
- Rust: not summed into `benefit` (`rg "174|of_stat"` → none).
- Difference: the few talents granting "spell power/healing from spirit" (e.g. certain
  priest/druid talents) contribute nothing. Narrow; minor. Listed for completeness — may be
  intended as deferred, but it is not on the M4I_AUDIT "Missing — owners" list for these
  aura ids, so it is reported as an untracked gap.
- Suggested fix: when player, add the spirit-scaled term to the benefit. Do not apply.
- Resolution: FIXED. Added `World::spell_damage_spirit_benefit` (aura 174, school-masked) and
  `healing_spirit_benefit` (aura 175, unmasked), both backed by `stat_percent_benefit` which
  sums `GetStat(SPIRIT) × amount / 100` over a player caster only (via `player_spirit`, the
  flat+percent stat-aura chain matching `Unit::GetStat`). Wired into the done flat benefit of the
  damage and heal paths in both `land_spell` and `apply_spell_auras`. Aura ids 174/175 verified
  against SpellAuraDefines.h:309-310.

## F8: the spell-power coefficient migration is wiped by the import that follows it [severity: critical]
- C++: `Spell::CalculateSpellDamage` / `SpellDamageBonusDone` scale every spell by
  `EffectBonusCoefficient1..3` and `EffectBonusCoefficientFromAP1..3`, added upstream by
  `z2817_01_mangos_spell_template.sql` and `z2818_01_mangos_spell_template_ap.sql`.
- Rust: the port reads the columns correctly — `crates/world-core/src/spells.rs:1195-1197` selects
  them and `:1424-1433` loads them into `SpellTemplate::bonus_coefficient` /
  `bonus_coefficient_from_ap`. There is no derivation fallback; the fields default to `[0.0; 3]`.
- Difference: **every row is zero.** `select max(effectbonuscoefficient1..3),
  max(effectbonuscoefficientfromap1) from vanilla.spell_template` returns 0 across all 22374 rows;
  Frostbolt (116), Fireball (133) and Smite (585) all read 0. So +spell damage and +healing gear
  contributes exactly nothing to any spell, and Garrote/Rake/Swipe/Pounce get no AP scaling.
- Root cause: an ordering bug, not missing data. `crates/db/migrations/vanilla/`
  `0002_spell_template_bonus_coefficients.sql` carries all 174 UPDATE statements and IS recorded
  applied (`vanilla._sqlx_migrations_content` version 2, success). But `dbtool import` runs
  migrations as **stage 0** (`tools/dbtool/src/import.rs:89-95`) and then `TRUNCATE`s each content
  table before COPYing fresh rows from MariaDB (`import.rs:316`). The truncate discards everything
  the migration wrote, and sqlx will not re-run a migration it has recorded. The migration is
  therefore structurally incapable of ever taking effect.
- Reachability: every casting class, at every level. This is the widest-reaching defect in the
  backlog.
- Suggested fix: the coefficient UPDATEs must run AFTER the load, not before — either as a
  post-load step in `dbtool import` alongside `content-fixes/`, or by carrying the values through
  the consolidation stage so the COPY itself includes them. Re-running the migration by hand fixes
  the current database but regresses on the next `just import`, so the pipeline is the real fix.
- Provenance: found during triage of F3/F5, which are correctly BLOCKED on this. Filed separately
  because the blocker is a fixable pipeline defect, not an absent upstream dataset.
- Resolution: the coefficient UPDATEs ran as `dbtool import` stage 0 (sqlx migrations) and were then wiped by the per-table TRUNCATE + COPY, so every `effectbonuscoefficient*` row was 0 and no spell scaled with +spell damage or +healing. They moved to a post-load stage that runs AFTER the COPY: `crates/db/postload/0001_spell_template_bonus_coefficients.sql`, applied by `post_load` in `tools/dbtool/src/import.rs` (`--skip-postload` now warns "spell-power coefficients will be zero"). Pinned by `the_shipped_post_load_sql_still_carries_the_spell_coefficients` in `tools/dbtool/src/import.rs` (`cargo nextest run -p dbtool -E 'test(/the_shipped_post_load_sql_still_carries_the_spell_coefficients/)'` green 2026-08-03) and `imported_coefficients_match_reference_data` in `crates/world-core/src/spells.rs` (green 2026-08-03). Live DB re-measured 2026-08-03: 7 024 `vanilla.spell_template` rows carry a non-zero `effectbonuscoefficient1..3` (the finding measured 0 of 22 374); Frostbolt 116 `effectbonuscoefficient2` = 0.163, Fireball 133 and Smite 585 `effectbonuscoefficient1` = 0.123.

# Acknowledged divergences
- `spell_power_delta` (world.rs:32714) == `benefit × coeff × penalty` with a single
  truncation toward zero (`as i64`), matching C++ `int32(benefit*coeff*LvlPenalty)`. PARITY.
- `level_penalty` (spells.rs:911-917) == `CalculateLevelPenalty` (Unit.cpp:2819-2822):
  `spellLevel ∈ (0,20) ? 1 − (20−lvl)·0.0375 : 1`. Exact. Unit test
  `level_penalty_scales_only_below_twenty` pins it.
- `cast_time_for_bonus` (spells.rs:1022-1098) faithfully mirrors `GetSpellCastTimeForBonus`
  (clamp 1500..7000, DoT→3500, combined DoT+direct portion split, area /2, leech /2, −5%×effects
  multiplicative, +2 per confuse/stun/root, +1 per dummy/decrease-speed) — modulo F4.
- `coefficient_override` (spells.rs:922-947) reproduces the classic-db curated coeff UPDATEs
  (Life Tap 0.8, Fire Nova Totem 0.2142, PW:Shield 0.1, …); test
  `coefficient_override_matches_curated_fixes` pins three.
- The per-effect coefficient is selected by the effect slot that produced the damage/heal
  (`first_damage_effect`/`first_heal_effect`, spells.rs:321-335), matching C++ passing the
  producing `effectIndex` into `SpellBonusWithCoeffs`. PARITY.
- The "refresh, don't stack" architecture means `stack == 1` for the DoT/HoT spell-power
  fold; the C++ `DoneTotal*stack` reduces to `DoneTotal`. Documented translation.
- Periodic damage/heal fold the spell-power bonus per tick with the DoT coefficient already
  divided across ticks (world.rs:14306-14321) — matches C++ applying `SpellDamageBonusDone`
  per `Aura::PeriodicTick` with the DoT coefficient.

# Deferred (tracked)
Per docs/porting/M4I_AUDIT.md these aura kinds are ledgered as ◌-log / future and are NOT
counted as findings:
- 168 MOD_DAMAGE_DONE_VERSUS — "◌-log: creature-type damage bonus" (audit row). The C++
  flat `_versus`/`_creature` contributions (Unit.cpp:7334-7340) ride these; their absence is
  the tracked side. (F2 concerns the *percent-done/taken* multipliers 79/87/136/118, which
  are NOT on the deferral list.)

# Ledger & tag discrepancies
- M4I_AUDIT.md table row "| 22 | MOD_RESISTANCE | 12 | ✔ |" — id 22 is indeed MOD_RESISTANCE
  in 1.12; correct. But the spell-bonus percent auras (79 MOD_DAMAGE_PERCENT_DONE,
  87 MOD_DAMAGE_PERCENT_TAKEN, 136 MOD_HEALING_DONE_PERCENT, 118 MOD_HEALING_PCT) do not
  appear as their own rows; they are not classified anywhere, so F2's gap is untracked.
- world.rs:14301 / :14523 doc comment and the constant name `MOD_HEALING = 115` claim this
  is the heal-done benefit "upstream: Unit::SpellHealingBonusDone". The tag points at the
  Done function but the constant is the value the *Taken* function uses (115); the Done
  function uses 135. Tag/constant mismatch (the F1 defect).
- spells.rs:310-314 doc tags `bonus_coefficient` as `upstream: SpellEntry`
  (`effectBonusCoefficient`), but the value is computed by formula, not read from that field.
  The tag overstates fidelity (F3). The 1.12 `effectBonusCoefficient` lives in the world DB
  `spell_dbc` table, not the client DBC the comment implies.
- Constants verified against CPP_ROOT: aura ids 13/14/115/118/135/136/79/87/168/174/180 all
  read from SpellAuraDefines.h at baseline; `0.0375` level-penalty constant and the
  `3500`/`15000`/`1500..7000`/`0.95`/`30000` formula constants verified against Unit.cpp:2821
  and SpellMgr.cpp:174-331. The only value-level defect found is the 115-vs-135 aura id (F1)
  and the missing 30000 cap (F4).

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: 9 (SpellDamageBonusDone, SpellDamageBonusTaken, SpellHealingBonusDone,
  SpellHealingBonusTaken, SpellBonusWithCoeffs, SpellBaseDamageBonusDone/Taken,
  SpellBaseHealingBonusDone/Taken, CalculateLevelPenalty + the SpellMgr coeff formula pair).
  Mapped via code (RUST_HINT search, not provenance tags — the bonus path is tagged inline in
  world.rs/spells.rs): SpellBonusWithCoeffs→spell_power_delta; the Base*Bonus* aura sums→
  modifier_total_masked queries at world.rs:14308-14317/14527-14545; CalculateLevelPenalty→
  spells::level_penalty; coeff formula→spells.rs:958-1098. Not mapped (missing surface): the
  percent-modifier chain (79/87/136/118), 174/175, effectBonusCoefficientFromAP,
  SPELLMOD_SPELL_BONUS_DAMAGE.
- Delegated (wow_srp/gtker): none — this is pure server-side math, no wire layout.
- Tests run: `cargo nextest run -p world-core spell_power` → 1 passed
  (spell_power_delta_folds_benefit_coeff_penalty); `... bonus` → 2 passed (stat_bonus,
  per-level mob bonus — unrelated). No end-to-end SpellDamageBonus test, no coefficient
  golden values vs spell_dbc, no %-modifier test exist.
