---
area: spells (magic hit chance + partial resist)
slice: Unit.cpp MagicSpellHitResult / MeleeSpellHitResult / SpellHitResult / CalculateSpellMissChance / CalculateEffectiveMagicResistancePercent / RollMagicResistanceMultiplierOutcomeAgainst / CalculateSpellResistChance
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-14
verdict: DIVERGENT — 1 major + 3 edge notes
---
(Report reconstructed by the orchestrator from the verifier's inline findings — the subagent hit a
"do not write .md" sandbox override and returned its findings to the parent instead.)

# Summary
The miss-chance-by-level table, the magic-resistance-percent formula, the 101-row partial-resist
anchor table, its interpolation, binary-spell full-resist handling, the >54% NPC full-damage cutoff,
and `is_binary` classification are all faithful. **One real, observable divergence (F1):** the
resisted damage fraction divides by 4 instead of `NUM_SPELL_PARTIAL_RESISTS` (5), so partial resists
subtract 25/50/75/100% where the reference subtracts 20/40/60/80%.

# Findings

## F1: Partial-resist damage fraction divides by 4, not 5 [severity: MAJOR]
- C++: `Unit.cpp:4013` (`RollMagicResistanceMultiplierOutcomeAgainst`) returns
  `float(portion)/float(NUM_SPELL_PARTIAL_RESISTS)` with `NUM_SPELL_PARTIAL_RESISTS = 5` (`Unit.h:63`).
  The 5-state outcome index 0..4 maps to resisted multipliers **0.0 / 0.2 / 0.4 / 0.6 / 0.8**
  (full 100% resist is excluded — already rolled as the RESIST die side). Applied at `Unit.cpp:2388`.
- Rust: `crates/world-core/src/world.rs:13521-13523` —
  `let quarters = combat::roll_partial_resist(...); resisted = damage * quarters / 4;`
  (plus the misleading "quarters (0–4)" doc on `combat::roll_partial_resist`, `combat.rs:417`).
  This maps the same 0..4 index to **0 / 0.25 / 0.5 / 0.75 / 1.0**.
- Impact: every non-binary magic damage hit in a partial-resist band loses too much damage; an
  index-4 outcome resists the hit **entirely (0 damage)** instead of 80%. e.g. 100-dmg spell,
  portion 2 → resists 50 (Rust) vs 40 (C++); portion 4 → 0 damage (Rust) vs 20 damage (C++).
  The anchor table, interpolation, roll boundaries, and >54% cutoff that produce `portion` are
  all correct — only the final divisor is wrong.
- Fix: `resisted = damage * quarters / 5;` (i.e. `portion / NUM_SPELL_PARTIAL_RESISTS`) and correct
  the `roll_partial_resist` doc (the index is a 5-state outcome, not literal quarters). Integer
  `damage * portion / 5` reproduces C++'s `int64(damage) * (portion/5.0f)` truncation exactly.
- NOTE: not covered by the current test suite (the tests exercise the portion index + anchor/miss/
  resistance formulas, not the `world.rs:13522` damage application).
- Resolution: FIXED exactly as the `- Fix:` bullet above specifies (`f659a79`, 2026-06-14),
  re-verified 2026-08-02. The divisor is now a named constant used by BOTH damage-application sites:
  `resisted = damage * outcome / combat::SPELL_PARTIAL_RESIST_BANDS;`
  (`crates/world-core/src/world.rs:26015`) and `value * outcome /
  combat::SPELL_PARTIAL_RESIST_BANDS` (`world.rs:29750`), with
  `pub const SPELL_PARTIAL_RESIST_BANDS: u32 = 5;` at `crates/world-core/src/combat.rs:827` — the
  number, carrying `NUM_SPELL_PARTIAL_RESISTS`'s own doc ("the full 100% band is the separate resist
  die, not here"). The misleading "quarters (0-4)" doc this finding called out is gone too:
  `roll_partial_resist`'s doc (`combat.rs:829-831`) now reads "the resisted fraction is
  `outcome / SPELL_PARTIAL_RESIST_BANDS` (so 0/20/40/60/80%)". Integer `damage * outcome / 5`
  reproduces the C++ truncation. Regression test at `combat.rs:1933`
  (`100 * outcome / SPELL_PARTIAL_RESIST_BANDS <= 80`).

## F2: MOD_MECHANIC_RESISTANCE omits the per-effect EffectMechanic term [severity: minor] [reachability: Surefooted/Concentration Aura arms fully dead]
- C++: `Unit::MagicSpellHitResult` (src/game/Entities/Unit.cpp:4043-4058) adds two independent terms:
  the spell-wide `if (const int32 mechanic = int32(spell->Mechanic)) chance +=
  GetTotalAuraModifierByMiscValue(SPELL_AURA_MOD_MECHANIC_RESISTANCE, mechanic);` and then a loop over
  the three effects taking the **maximum** (not the sum) of
  `GetTotalAuraModifierByMiscValue(SPELL_AURA_MOD_MECHANIC_RESISTANCE, spell->EffectMechanic[i])`,
  added as `chance += effects`.
- Rust: crates/world-core/src/world.rs:28975-28981 in `spell_hit_result` implements only the first
  term — `if spell.mechanic != 0 { resist_chance += … modifier_total(target,
  MOD_MECHANIC_RESISTANCE, spell.mechanic) }` (`const MOD_MECHANIC_RESISTANCE: u32 = 117`,
  world.rs:28946; id correct per SpellAuraDefines.h:252). No loop over `spell.effect_mechanic`, which
  is loaded (crates/world-core/src/spells.rs:311, :1483) and used elsewhere
  (world/spell_math.rs:544-548).
- Difference: which resistances work depends entirely on where the DB puts the mechanic. Measured in
  `vanilla.spell_template`: mechanic 11 (snare) 64 spell-wide vs 98 effect-only; mechanic 26
  (interrupt) 7 vs 42; mechanic 9 (silence) 29 vs 2; mechanic 7 (root) 75 vs 9; mechanic 12 (stun)
  180 vs 6. So Surefooted's (19290/19294/24283, misc 11 + 7; 27 holders) snare resistance and the
  interrupt-resistance arms of Concentration Aura (19746, misc 26 + 9) and Focused Casting
  (14743/27828) are effectively inert, while Orc Hardiness (20573, misc 12, 2756 holders) mostly
  works by luck of the data layout.
- Suggested fix: after the existing spell-wide add, fold in `spell.effect_mechanic.iter().filter(|&&m|
  m != 0).map(|&m| modifier_total(target, MOD_MECHANIC_RESISTANCE, m)).max()` and add it — the MAX,
  not a sum, to match upstream's `if (resist > effects) effects = resist`.
```
- Resolution: FIXED — `world.rs:29913-29933` adds the per-effect `EffectMechanic` term as a second,
  independent max-over-slots value.
  One correction to the finding: the terms live in `Unit::CalculateSpellResistChance`
  (`Unit.cpp:4016-4076`), which BOTH `MeleeSpellHitResult` and `MagicSpellHitResult` call — so the
  port's shared `resist_chance` placement was already correct and only the term was missing.
  Upstream takes the MAX over effect slots (`if (resist > effects) effects = resist`), adds it once,
  and skips slots where `spell->Effect[i] == 0`. Pinned by a test seen RED
  (`left: None, right: Resist`).

# Acknowledged divergences (verified correct)
- Float die vs integer die (idiom) — statistically identical, per-cast RNG.
- Combined miss+full-resist on one RESIST side — matches CalculateSpellResistChance.
- All 101 anchor rows + interpolation — byte-for-byte vs Unit.cpp:85-186/212.
- Binary full-resist + 100%-column, >54% NPC cutoff, is_binary (incl. Frostbolt rule) — all match.
- Miss-by-level table + magic-resistance-percent — match Unit.cpp:3884-3975.

# Edge notes (minor; bounded by ≤12 scope)
- E1: victim-skill floor in the NPC bonus term differs but is behaviorally inert in all reachable cases.
- E2: totem victims can't be missed (C++ 0% miss) — no totem targeting in scope.
- E3: `SPELL_ATTR_EX3_ALWAYS_HIT` not honored — no always-hit offensive spell in the ≤12 set.
- E4: player-controlled pets/charmed treated as non-player (Entity::Player check) — consistent with no-pets scope.

# Deferred (tracked — M4.p note "Missing — owners")
Spell crit vs victim (#51 M4.q), SPELLMOD_RESIST_MISS_CHANCE / pushback-resist spellmods (#51),
periodic-tick proc flags + binary-DoT 10% partial-resist arm, spell reflect/deflect/evade, wand-school override.

# Ledger & tag discrepancies
- `combat::roll_partial_resist` doc (combat.rs:417) "quarters … (0–4)" encodes the F1 error — fix doc + code (divisor 5).
- Provenance tags spot-checked correct (MeleeSpellHitResult, CalculateSpellMissChance,
  CalculateEffectiveMagicResistancePercent, RollMagicResistanceMultiplierOutcomeAgainst, SpellHitResult).

# Coverage
- 7 C++ symbols mapped; none missing. CalcArmorReducedDamage is melee (skipped per slice).
- Tests: `cargo test -p world-core --lib combat::` → 21 passed (but F1 path untested).
- Files: world.rs (13513-13524, 14550-14681), combat.rs (304-441, 580-682), spells.rs (104-166).

## Fix history (2026-06-14)
This note closes **F1 only**. **F2 is still open and deliberately carries no resolution bullet** —
re-checked 2026-08-02: `spell_hit_result` (`crates/world-core/src/world.rs:29867-29873`) still adds
only the spell-wide term, `if spell.mechanic != 0 { resist_chance += modifier_total(target,
MOD_MECHANIC_RESISTANCE, spell.mechanic) }`, with no loop taking the MAXIMUM over
`spell.effect_mechanic[i]`. Its ledger row correctly reads OPEN, and the measured DB split in its
`- Difference:` bullet still stands.

FIXED in commit f659a79 (2026-06-14): F1 — resisted fraction now /SPELL_PARTIAL_RESIST_BANDS (5); regression test added.

```markdown
