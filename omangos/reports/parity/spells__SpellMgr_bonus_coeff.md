---
area: spells (SpellMgr.cpp bonus/coefficient + classification helpers)
slice: GetSpellCastTimeForBonus, GetSpellAuraMaxTicks, CalculateDefaultCoefficient, IsBinarySpell, IsAreaEffectTarget/IsAreaOfEffectSpell, IsPositiveSpell/IsPositiveEffect, IsSingleTargetSpell(s), spell_bonus_data/EffectBonusCoefficient pipeline
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
status: FIXED
---

# Resolution summary (2026-06-15)
All four findings resolved. Coefficients are now **imported** from
`spell_template.EffectBonusCoefficient1..3` / `EffectBonusCoefficientFromAP1..3` (the classic
source-of-truth) instead of being derived from the cast-time formula, and the `coeff == 0 ⇒ no
spell-power benefit` rule is applied verbatim. The `EffectBonusCoefficientFromAP` attack-power term
is added on the done side, and `IsSingleTargetSpell(s)` plus the per-caster single-target aura
eviction are ported.

**Important correction to the report's premise:** the reference DBC data this checkout ships does
*not* have Fireball/Shadow Bolt/Smite at coefficient 0. Parsing `original_data/Spell.sql` (resolved
with `cmangos_fixes/Spell.sql`) gives Fireball(133)=0.123, Shadow Bolt(686)=0.14, Smite(585)=0.123,
Corruption(172)=0.08, and Frostbolt(116)=0.163 on **effect index 1** (its school-damage slot; slot 0
is the slow aura). The faithful fix imports these exact values; `first_damage_effect()` already picks
the correct slot, so the consumer needed no slot change. The 14 curated `cmangos_fixes` overrides
(Life Tap 0.8, PW:Shield 0.1, Health Funnel 0.4485, …) are now redundant with the imported column and
the hard-coded `coefficient_override` table was removed in favour of the imported value.

## Data import (reproducible, in-repo)
- Migration `crates/db/migrations/vanilla/0002_spell_template_bonus_coefficients.sql` — adds the six
  `real` columns and carries the resolved (base + cmangos_fixes) per-effect coefficients for all 7037
  non-default spells, grouped by identical value-tuples into 168 `UPDATE … WHERE id IN (…)`
  statements. Source: `CPP_ROOT/sql/base/dbc/original_data/Spell.sql` (cols 152-157 of each INSERT
  tuple) with `CPP_ROOT/sql/base/dbc/cmangos_fixes/Spell.sql` UPDATEs applied on top. Applied to the
  live `vanilla.spell_template` and verified.

## Validation spot-checks (live DB, imported numbers)
| spell | column | imported value |
|-------|--------|----------------|
| Frostbolt 116 | EffectBonusCoefficient2 (slot 1) | 0.163 |
| Fireball 133 | EffectBonusCoefficient1 | 0.123 |
| Shadow Bolt 686 | EffectBonusCoefficient1 | 0.14 |
| Smite 585 | EffectBonusCoefficient1 | 0.123 |
| Corruption 172 | EffectBonusCoefficient1 | 0.08 |
| Life Tap 1454 | EffectBonusCoefficient1 (curated) | 0.8 |
| PW:Shield 17 | EffectBonusCoefficient1 (curated) | 0.1 |
| Garrote 703 | EffectBonusCoefficientFromAP1 | 0.03 |
| Rake 1822 | FromAP1 / FromAP2 | 0.01 / 0.02 |
| Pounce 9007 | FromAP1 | 0.03 |

DB-gated test `spells::tests::imported_coefficients_match_reference_data` asserts Frostbolt 0.163 on
slot 1, Life Tap 0.8, PW:Shield 0.1, Garrote FromAP 0.03, that a `coeff == 0` effect yields 0
spell-power benefit, and that Frostbolt yields `0.163 * benefit` — passes against the live DB.

## Files / functions touched
- `crates/world-core/src/spells.rs` — added `SpellTemplate.bonus_coefficient_from_ap`; rewrote the
  load to import both coefficient arrays from the columns (removed the second-pass derivation);
  removed dead `coefficient_override`/`effect_bonus_coefficient`/`default_coefficient`/
  `aura_max_ticks`/`cast_time_for_bonus`/`is_area_effect_target` (replaced the last with a fresh
  `is_area_effect_target`/`is_area_of_effect_spell` for F4); added `requires_ranged_ap`,
  `is_single_target_spell`, `SpellStore::first_spell_in_chain`, `SpellStore::is_single_target_spells`,
  `has_aura_kind`; dropped the now-unused `dbc` param from `SpellStore::load`.
- `crates/world-core/src/world.rs` — added `spell_ap_bonus` (the FromAP attack-power term) and folded
  it into both the periodic-aura and direct-cast bonus paths; added
  `evict_prior_single_target_aura` and called it on the aura-apply path.
- `crates/world-core/src/auras.rs` — added `AuraBook::auras_cast_by` (derives the caster's tracked
  single-target auras from live state); updated the `sample_spell` fixture for the new field.
- `crates/db/migrations/vanilla/0002_spell_template_bonus_coefficients.sql` — new (schema + data).
- `.sqlx/` — regenerated; the `SpellStore::load` query file changed
  (`query-95829eb…` → `query-63be5a1f574a95f3dfe0ff0b6f89fb98a01b5ba29235e908bd9b562c1796e699.json`),
  plus the canonical re-serialization of the cache.

## Tests
`cargo nextest run -p world-core` → 291 passed, 8 skipped; the DB-gated import + binary tests pass
with `--run-ignored`. `cargo clippy -p world-core --all-targets -- -D warnings` clean;
`SQLX_OFFLINE=true cargo check --workspace --exclude probe` clean (`probe` has unrelated uncommitted
breakage from another in-flight task — not in scope, not touched).
---

# Summary
The classification helpers that the port *does* implement are faithful: `is_binary`
mirrors `IsBinarySpell` bit-for-bit (including the dummy/trigger skips, the all-auras
and all-DoT shortcuts, and the Frostbolt same-target rule), `is_area_effect_target`
matches the `IsAreaEffectTarget` target-id set exactly, `effect_is_damage` matches
`IsSpellEffectDamage`, and the cast-time-for-bonus formula (`cast_time_for_bonus`)
reproduces `GetSpellCastTimeForBonus` clamp/penalty-for-penalty. The central problem is
architectural and behavioral: **CMaNGOS classic does NOT compute spell-power
coefficients at runtime — it reads them from the `spell_template.EffectBonusCoefficient1..3`
columns** (the old `spell_bonus_data` table was dropped in upstream update
`z2817_01_mangos_spell_template.sql`). The live damage path (`Unit::SpellBonusWithCoeffs`)
uses that imported column verbatim and applies **zero** spell-power benefit when the
column is 0 — which is the default for the overwhelming majority of nukes and heals
(Fireball, Shadow Bolt, Smite, Corruption all read 0 in `original_data/Spell.sql`). The
Rust port instead *derives* a coefficient from the `GetSpellCastTimeForBonus` formula for
every damaging/healing effect, so it scales spells the reference scales by 0 and produces
different magnitudes for the rest. Three further gaps: `GetSpellAuraMaxTicks` drops the
30000 ms (200%) cap; `EffectBonusCoefficientFromAP` (Garrote/Rake/Pounce attack-power
coefficients) is entirely unported; and `IsSingleTargetSpell(s)` (the single-target aura
break rule, e.g. only one Polymorph per target across casters) has no Rust counterpart.

# Findings

## F1: Coefficients are derived from the cast-time formula, not imported from the spell_template column [severity: critical]
- C++: `src/game/Entities/Unit.cpp:7253-7290` (`Unit::SpellBonusWithCoeffs`) reads
  `coeff = spellProto->effectBonusCoefficient[effectIndex]` and, when that column is 0
  for a player-controlled caster, leaves `coeff = 0` → **no spell-power scaling**
  (line 7260: the `if (...> 0 ...)` guard; line 7276 `if (coeff)` also skips the
  spellmod). The column is loaded straight from `spell_template`
  (`src/game/Server/SQLStorages.cpp:55`, format string `SpellEntryfmt` line 40 carries
  the trailing floats; `DBCStructure.h:809` `effectBonusCoefficient[3]`). Population:
  base `sql/base/dbc/original_data/Spell.sql` (default 0; Frostbolt(116)=0.163,
  Fireball(133)=0, Shadow Bolt(686)=0, Smite(585)=0, Corruption(172)=0) plus the curated
  `sql/base/dbc/cmangos_fixes/Spell.sql` UPDATEs. `CalculateDefaultCoefficient` /
  `GetSpellCastTimeForBonus` exist (`SpellMgr.cpp:174,314`) but are referenced only by
  the `.debug spellcoefs` command (`Chat/debugcmds.cpp:1295`), never by the damage path.
- Rust: `crates/world-core/src/spells.rs:613-628` computes `bonus_coefficient` per effect
  via `effect_bonus_coefficient`→`default_coefficient`→`cast_time_for_bonus`
  (lines 961-1098), overriding only effect-0 for the ~14 `coefficient_override` groups
  (lines 922-947). The SQL load (lines 437-461) does not select
  `effectbonuscoefficient1/2/3`, and the transpiled schema lacks those columns
  (`crates/db/migrations/vanilla/0001_initial_schema.sql:2755-2910` — `spell_template`
  ends at `attributesserverside` with no coefficient columns). Consumer:
  `crates/world-core/src/world.rs:14318,14534,14547` → `spell_power_delta`
  (`world.rs:32714`).
- Difference: every scaling spell whose imported coefficient is 0 (Fireball, Shadow Bolt,
  Smite, Flash Heal, Corruption, …) gets **0 spell-power benefit** in the reference but a
  full cast-time-derived coefficient (~0.43–0.857 for a 1.5–3 s cast) in the port; spells
  with a non-zero imported value (e.g. Frostbolt 0.163) get a *different* number than the
  port's derived ~0.857. Concrete oracle: a player with +100 spell damage casting
  Fireball (133) — reference adds `100 × 0 = 0`; port adds `100 × coeff × levelPenalty`
  (≈ +86 at level ≥ 20). This is a combat-math divergence on essentially every offensive
  and healing spell.
- Suggested fix: add `effectbonuscoefficient1..3` (and `…fromap1..3`) to the transpiled
  `spell_template` schema, load them into `SpellTemplate.bonus_coefficient`, and apply the
  reference's `coeff == 0 ⇒ no benefit` rule; retire the cast-time derivation (keep it only
  if a `.debug` parity command is wanted). Note: the `cmangos_fixes` override list the port
  hard-codes already matches the SQL exactly, so only the *base* import is missing.
- Resolution: imported the columns. Migration `0002_spell_template_bonus_coefficients.sql` adds the
  columns and the resolved base+fixes values; `SpellStore::load` (spells.rs:603-820) loads them into
  `SpellTemplate.bonus_coefficient`; the consumer (`world.rs:14413,14687`) already reads the imported
  value and `spell_power_delta` (`world.rs:34621`) yields 0 when `coeff == 0`. Cast-time derivation
  + hard-coded `coefficient_override` removed (spells.rs). Premise correction: Fireball/Shadow
  Bolt/Smite are non-zero in this checkout's data (0.123/0.14/0.123) — imported verbatim.

## F2: GetSpellAuraMaxTicks drops the 30000 ms (200%) duration cap [severity: minor]
- C++: `src/game/Spells/SpellMgr.cpp:276-300` — `if (DotDuration > 30000) DotDuration = 30000;`
  before `return DotDuration / EffectAmplitude`; returns 1 when duration is 0 and 6 when no
  periodic effect/zero amplitude is found.
- Rust: `crates/world-core/src/spells.rs:1002-1012` (`aura_max_ticks`) divides the *uncapped*
  `duration / amplitude`, and returns 0 (not 1/6) in the no-duration / no-periodic cases.
- Difference: for a DoT/HoT whose `SpellDuration.dbc` value exceeds 30 s, the port computes
  more ticks than the reference, so `default_coefficient`'s `DotFactor /= ticks` shrinks the
  coefficient too far (e.g. 36 000 ms / 3 000 ms amp: reference ticks = 10, port = 12 →
  ~17 % lower per-tick coefficient). The 1/6 fallbacks are inert here because
  `default_coefficient` only divides `if ticks > 0` and is only reached on periodic effects,
  so only the missing cap is observable. (Mostly moot if F1 is fixed by import, but the
  helper is still wrong on its own terms.)
- Suggested fix: clamp the duration to 30000 before dividing, matching the upstream 200% cap.
- Resolution: resolved by removal. The whole cast-time coefficient derivation (including
  `aura_max_ticks`) is retired by F1's import, so the uncapped-tick divergence no longer exists. The
  live aura runtime ticks by amplitude/duration directly and never used `aura_max_ticks`. (spells.rs:
  derivation functions deleted.)

## F3: EffectBonusCoefficientFromAP (attack-power coefficient) is unported [severity: major]
- C++: `src/game/Entities/Unit.cpp:7260-7268` adds `ap_bonus × attackPower` to the bonus when
  `effectBonusCoefficientFromAP[effectIndex] > 0` (ranged AP for ranged-required spells, else
  base AP). Populated by `cmangos_fixes/Spell.sql` (Garrote 703=0.03, Rake 1822 FromAP1=0.01
  FromAP2=0.02, Pounce 9007=0.03, …).
- Rust: no field, no load, no application — `grep FromAP|from_ap|ap_coeff` in
  `crates/world-core/src/spells.rs` / `world.rs` returns nothing.
- Difference: rogue/feral bleed DoTs that scale with attack power in the reference (Garrote,
  Rake, Rip, Pounce, Lacerate) gain no AP contribution in the port. Oracle: Garrote (703) with
  1000 AP — reference adds `0.03 × 1000 = 30` to the bonus pool; port adds 0.
- Suggested fix: import the `…fromap1..3` columns alongside F1 and add the AP term to the
  bonus calculation (with the ranged-vs-base AP selection by `IsSpellRequiresRangedAP`).
- Resolution: imported `effectbonuscoefficientfromap1..3` (F1 migration + loader →
  `SpellTemplate.bonus_coefficient_from_ap`). `World::spell_ap_bonus` (world.rs:32791) adds
  `ap_coeff * attackPower` on the done side; folded into the periodic-damage path (world.rs:~14446)
  and the direct school-damage path (world.rs:~14690). `spells::requires_ranged_ap` (the
  `IsSpellRequiresRangedAP` gate) is ported and asserted; every live FromAP spell is a melee bleed so
  the gate is always false and melee AP is used — the hunter ranged-AP FromAP rows are commented out
  upstream, so no separate ranged-AP accessor is needed yet (documented at the call site).

## F4: IsSingleTargetSpell / IsSingleTargetSpells have no Rust counterpart [severity: major]
- C++: `src/game/Spells/SpellMgr.h:2231-2283`. `IsSingleTargetSpell` flags non-AoE
  player crowd-control by mechanic (FEAR/TURN always; ROOT/SLEEP/KNOCKOUT/POLYMORPH/BANISH/
  SHACKLE only when player-cast, i.e. `SpellFamilyName && SpellFamilyFlags`) plus Hunter's
  Mark (`SPELLFAMILY_HUNTER` + `SPELL_AURA_MOD_STALKED`). `IsSingleTargetSpells` then matches
  two such spells across rank/family so re-casting on a new target removes the prior holder's
  aura.
- Rust: no implementation found (`grep single_target|scTarget|m_scAuras` in world-core is
  empty); there is no single-target-aura bookkeeping in the aura book.
- Difference: in the reference, casting Polymorph on mob B removes the Polymorph you had on
  mob A (one single-target aura per caster); the port lets both persist. Oracle: Polymorph
  Rank 1 (118) cast on two different targets in succession — reference: A's sheep breaks;
  port: both remain sheeped.
- Suggested fix: port `IsSingleTargetSpell(s)` and have the aura book evict a caster's prior
  single-target aura when a matching one is applied to a new target. (Note: this is aura-book
  behavior; if it is owned by the auras subsystem report, cross-reference there — it is a
  genuine gap, not in KNOWN's deferral list.)
- Resolution: ported. `spells::is_single_target_spell` (mechanic FEAR/TURN always; ROOT/SLEEP/
  KNOCKOUT/POLYMORPH/BANISH/SHACKLE only for player casts; Hunter's Mark via SPELLFAMILY_HUNTER +
  SPELL_AURA_MOD_STALKED), `SpellStore::first_spell_in_chain` + `SpellStore::is_single_target_spells`
  (same-id / rank / family-flavor match). `AuraBook::auras_cast_by` derives the caster's tracked
  single-target auras from live state; `World::evict_prior_single_target_aura` (world.rs:14543) is
  called on the aura-apply path and removes any matching single-target aura the caster holds on a
  *different* target — mirroring `Unit::AddSpellAuraHolder`'s TRACK_AURA_TYPE_SINGLE_TARGET loop.
  Verified mechanic enum (SharedDefines.h: FEAR=5/ROOT=7/SLEEP=10/KNOCKOUT=14/POLYMORPH=17/BANISH=18/
  SHACKLE=20/TURN=23) and family constants (DBCEnums.h: GENERIC=0, HUNTER=9) against CPP_ROOT.
  Tested by `spells::tests::single_target_spell_flags_player_crowd_control`.

# Acknowledged divergences
- `is_binary` (`spells.rs:112-168`) vs `IsBinarySpell` (`SpellMgr.h:698-760`): verified
  equivalent — same valid/nondmg/aura bitmasks, same effect==0/dummy/trigger skips
  (`IsSpellEffectDummy`/`IsSpellEffectTriggerSpell`, TRIGGER_MISSILE 32 / TRIGGER_SPELL 64),
  same `nondmg==valid || aura==valid` and all-DoT shortcuts, and the same pre-WotLK
  "non-damage effect shares a target with a direct-damage effect" loop (Frostbolt). The
  M4.p Frostbolt-binary / Fireball-not test still passes (`spells.rs:1424`).
- `is_area_effect_target` (`spells.rs:951-956`) vs `IsAreaEffectTarget` (`SpellMgr.h:860-884`):
  the target-id set {7,8,15,16,20,24,28,30,31,33,34,37,52,56,61} matches the enum values in
  `SpellTargetDefines.h` one-for-one.
- `cast_time_for_bonus` (`spells.rs:1022-1098`) vs `GetSpellCastTimeForBonus`
  (`SpellMgr.cpp:174-274`): clamp [1500,7000], DoT→3500, AoE /2, leech /2, the over-time +
  direct-damage split (DoT/direct portion), and the −5%-per-extra-effect multiplicative loop all match;
  the DUMMY/MOD_DECREASE_SPEED (+1) vs CONFUSE/STUN/ROOT (+2) effect weights match.
- `default_coefficient` (`spells.rs:985-998`) vs `CalculateDefaultCoefficient`
  (`SpellMgr.cpp:314-331`): `castTime/3500 × DotFactor`, `DotFactor = duration/15000` for
  non-channeled DoTs, channeled skips the /15000 — all match (modulo the F2 tick cap).
- `coefficient_override` (`spells.rs:922-947`): the 14 groups + values match
  `cmangos_fixes/Spell.sql` exactly (Life Tap 0.8, Fire Nova Totem 0.2142, PW:Shield 0.1,
  Health Funnel 0.4485, Lightwell Renew 0.33, …). Applied to effect-0 only, matching the SQL
  (all set `EffectBonusCoefficient1`).
- `is_offensive` (`spells.rs:892-903`) is a deliberate, much-simplified stand-in for the
  `IsPositiveSpell`/`IsPositiveEffect` target-mode machinery (`SpellMgr.h:1111-1290`), used
  only to pick the aura buff/debuff slot (`world.rs:14323,21341`). It does not reproduce the
  target-mode logic, the special-cased spell IDs (13139 net-o-matic, 18153 Kodo, …), the
  passive-talent workaround, or the recursive trigger-spell peek. This is an idiom
  simplification rather than a numeric divergence; it is adequate for the slot decision but
  would misclassify any spell whose positivity hinges on target mode rather than the presence
  of a damage effect (see Ledger note).

# Deferred (tracked)
None of these gaps appear under a "Missing — owners" entry in UPSTREAM_SYNC.md or the
M4I_AUDIT.md per-effect ledger; F1–F4 are untracked gaps, reported above.

# Ledger & tag discrepancies
- KNOWN / `[[parity-remaining-slices]]` records "spell-power coeffs computed not imported …
  computed from the cast-time formula rather than the spell_bonus_data table" as if it were a
  faithful choice. It is not faithful for *this* baseline: classic dropped `spell_bonus_data`
  and moved to the imported `spell_template.EffectBonusCoefficient1..3` columns
  (`z2817_01_mangos_spell_template.sql`), and the live path uses the column with a hard
  `coeff == 0 ⇒ no benefit` rule. The note should be reclassified from "intentional
  translation" to "open divergence" (F1).
- The transpiled `vanilla.spell_template` schema is missing the
  `effectbonuscoefficient1..3` and `effectbonuscoefficientfromap1..3` columns that exist in
  the upstream table; the 1:1 schema transpile is incomplete for this table.
- `is_offensive`'s doc comment does not claim to be `IsPositiveSpell`, but two call sites use
  it where the reference would call `IsPositiveSpell`/`IsPositiveEffect` for the buff/debuff
  split. Worth a comment cross-referencing the simplification so a future reader does not
  treat it as a faithful positivity oracle.
- The `is_binary` doc tags `upstream: IsBinarySpell` and `IsSpellEffectDummy` /
  `IsSpellEffectTriggerSpell`; all three tags point at the correct `SpellMgr.h` symbols
  (verified). No tag-value mismatches found in this slice (the AoE target id set and the
  damage-effect id set were value-checked against `SpellTargetDefines.h` /
  `SpellEffectDefines.h`).

# Out of scope
None (no Do-NOT-port symbols in this slice).

# Coverage
- C++ symbols in slice: GetSpellCastTimeForBonus, GetSpellAuraMaxTicks,
  CalculateDefaultCoefficient, IsBinarySpell, IsSpellEffectDamage/Dummy/TriggerSpell,
  IsAreaEffectTarget, IsAreaOfEffectSpell, IsPositiveSpell, IsPositiveEffect,
  IsPositiveEffectTargetMode, IsSingleTargetSpell, IsSingleTargetSpells,
  SpellBonusWithCoeffs (consumer) — 14 examined.
  Mapped via tags/equivalents: is_binary, effect_is_damage, is_area_effect_target,
  is_src_area, cast_time_for_bonus, aura_max_ticks, default_coefficient,
  effect_bonus_coefficient, coefficient_override, is_offensive, spell_power_delta.
  Faithful: 9 (is_binary, effect_is_damage, is_area_effect_target, cast_time_for_bonus,
  default_coefficient sans cap, coefficient_override, plus the matching clamp/penalty paths).
  Divergent/missing: F1 coefficient source, F2 tick cap, F3 FromAP, F4 single-target;
  IsPositiveSpell/IsPositiveEffect approximated by is_offensive (idiom simplification).
- Delegated (wow_srp/gtker): none — this slice is pure gameplay math, no wire layout.
- Tests run: `cargo nextest run -p world-core coeff` → 3 passed
  (coefficient_override_matches_curated_fixes, spell_power_delta_folds_benefit_coeff_penalty,
  dodge_from_agility_uses_the_dodge_coefficients). `... is_positive` / `... binary` → no
  matching tests (the binary test is named frostbolt_is_binary_and_fireball_is_not, requires a
  DB; not run here). The passing coeff tests pin the cast-time-derived behavior, i.e. they
  pin the divergent F1 behavior rather than the reference.
