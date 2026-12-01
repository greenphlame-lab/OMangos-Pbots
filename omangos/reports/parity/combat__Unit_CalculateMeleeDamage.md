---
area: combat (melee damage + armor mitigation)
slice: Unit::CalculateMeleeDamage, MeleeDamageBonusDone/Taken, CalcArmorReducedDamage, block/crit/glance/crush application in CalculateMeleeDamage/DealMeleeDamage
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-14
---

# Summary
HEAD matches the baseline SHA. The armor-mitigation curve (`armor_reduced_damage`), the
order-of-operations (weapon roll -> flat/AP bonus -> armor -> outcome scaling), the crit 2x,
crush 1.5x, the block flat subtraction, full/partial block, sitting-player crit, facing arcs,
dual-wield +19%, and the partial-resist table are all faithful to the C++ and unit-tested. Two
real divergences remain: the glancing-blow multiplier is hard-coded to 0.7 where the reference
rolls a class-and-skill-dependent random band (which for an equal-skill melee class averages
~0.95, not 0.7), and the creature shield-block value drops the `STAT_STRENGTH/20` term. One
ledger note ("glancing ~0.7") is itself inaccurate against the upstream and should be corrected.

# Findings

## F1: Glancing-blow multiplier hard-coded to 0.7 instead of the class/skill random band [severity: major]
- C++: src/game/Entities/Unit.cpp:3372-3403 (`Unit::CalculateGlanceAmount`) — the glance
  multiplier is `urand(lowEnd*100, highEnd*100) * 0.01`, where for a non-caster (melee) class
  `baseLowEnd=1.3`, `baseHighEnd=1.2`, `maxLowEnd=0.91`; `highEnd = 1.2 - 0.03*diff` clamped to
  [0.2,0.99], `lowEnd = 1.3 - 0.05*diff` clamped to [0.01, min(maxLowEnd, highEnd)]. At
  `difference=0` (equal skill, the common raiding case where glances dominate) this is
  `lowEnd=0.91`, `highEnd=0.99` -> a uniform roll in [0.91, 0.99], averaging ~0.95. As the
  defense advantage grows the band slides down toward [0.01, ...].
- Rust: crates/world-core/src/combat.rs:37-47 (`MeleeOutcome::damage_factor`) returns a constant
  `0.7` for `Glance`, applied in crates/world-core/src/world.rs:18058
  (`rolled * outcome.damage_factor()`).
- Difference: for an equal-skill player vs same-level creature, a glancing blow deals 0.7x in
  the port vs an expected ~0.91-0.99x upstream — roughly 25-35% too little damage on every
  glance, and glances are a large fraction of player-vs-higher-level swings. The port also drops
  the skill-difference slope entirely: against a +3-level mob (defense diff ~15) the C++ band
  collapses toward the low end, but the port still pays a flat 0.7. There is no RNG roll for the
  glance amount at all.
- Suggested fix: replace the constant factor with a `glance_amount(attacker_skill,
  victim_defense, is_caster_class, rng)` helper mirroring `CalculateGlanceAmount` (compute
  lowEnd/highEnd from the skill difference, clamp, roll a uniform multiplier), and thread it into
  the swing path the same way the block value is. The current `damage_factor` abstraction cannot
  express a randomized, skill-dependent multiplier, so `Glance` likely needs to be resolved in
  the swing code rather than via the constant factor.
- Resolution: done exactly as suggested, signature included (`5a396af`), re-verified 2026-08-02.
  `combat::glance_amount(attacker_skill, victim_defense, caster_class, rng)`
  (`crates/world-core/src/combat.rs:801-822`) ports `Unit::CalculateGlanceAmount` line for line:
  `difference = defense - skill`, an early `return 1.0` when it is negative (upstream's "no action
  required"), the class-split bases — `(0.9, 0.6, 0.6)` for a wand user and `(1.2, 1.3, 0.91)`
  otherwise, matching `baseHighEnd`/`baseLowEnd`/`maxLowEnd` — then
  `high = (base_high - 0.03 * difference).clamp(0.2, 0.99)` and
  `low = (base_low - 0.05 * difference).clamp(0.01, max_low.min(high))`, and finally the roll as an
  INTEGER-PERCENT one, `rng.random_range((low * 100) as u32 ..= (high * 100) as u32) * 0.01`, which
  is upstream's `urand(uint32(lowEnd * 100), uint32(highEnd * 100)) * 0.01` including its
  truncation. Threaded into the swing at `crates/world-core/src/world.rs:37361-37370`: the `Glance`
  arm replaces `outcome.damage_factor()` with the rolled value, and the `caster_class` flag it
  passes is `side.attacker_is_wand_user` — the SAME `CLASSMASK_WAND_USERS` predicate the glancing
  CHANCE reads, carried on the hit-table inputs so the two halves of the glancing blow cannot drift
  apart. Applied to the armor-reduced amount, matching upstream's order.

## F2: Creature shield-block value omits the strength term [severity: minor]
- C++: src/game/Entities/Creature.h:704 (`Creature::GetShieldBlockValue`) returns
  `GetLevel()/2 + uint32(GetStat(STAT_STRENGTH)/20)`.
- Rust: crates/world-core/src/world.rs:28769 returns `u32::from(creature.level) / 2` only — the
  `+ strength/20` term is dropped.
- Difference: a high-strength creature that rolls a block bites slightly less than upstream
  (off by `creature_strength/20`). Creatures rarely block (no shield/passive on most), so the
  player-facing impact is small, but the value is wrong whenever a creature does block.
- Suggested fix: add `+ creature.strength / 20` to the creature arm of `block_value` (the
  Creature struct already carries strength for the player-block parity computation elsewhere; if
  it does not, this is data-blocked on creature strength being tracked).

# Acknowledged divergences
- Armor curve `t = 0.1*armor/(8.5*level+40)`, `t/(1+t)`, clamp [0,0.75], floor at 1
  (combat.rs:449-456) is byte-faithful to `CalcArmorReducedDamage` (Unit.cpp:2351-2375),
  including the >1 (not >=1) floor and the order (mitigation floors at 1 before outcome scaling).
  Test `armor_follows_the_reference_curve` pins t=0.4 -> 71.428 and the 75% cap.
- Order of operations matches: weapon roll -> flat done/taken aura bonus + off-hand x0.5 ->
  armor -> outcome scaling (world.rs:18048-18058). Crit therefore doubles the *armor-reduced*
  damage, exactly as `CalculateCritAmount(CalcDamageInfo*)` (Unit.cpp:3630-3656) doubles the
  already-armor-reduced subDamage. Crit factor 2.0 == `GetCritMultiplier` default 2.0
  (Unit.cpp:3570); `GetCritTakenMultiplier` is 1.0 in Classic (Unit.cpp:3607-3612), so the
  `max(amount, outgoing*taken)` floor reduces to 2x and the constant is correct.
- Crush 1.5x (combat.rs:43) == the `totalDamage += totalDamage/2` arm (Unit.cpp:2114).
- Block flat subtraction (world.rs:18062-18065, `block_value(target).min(damage)`) matches the
  MELEE_HIT_BLOCK arm (Unit.cpp:2056-2097): full block when value >= total (damage 0), else a
  flat bite. The single-school port collapses the per-subDamage loop correctly since melee here
  is one normal-school line.
- Player block value `shield_block + str/20 - 1`, floored at 0 (world.rs:28767) == 
  `Player::GetShieldBlockValue` (Player.cpp:4943-4950); the saturating_sub(1) mirrors the
  `(value<0)?0` guard (the PCT_MOD multiplier defaults to 1.0 and is not yet modeled — no Classic
  source exercises it in this slice).
- Landed-hit min-1 (world.rs:18066-18071) preserves the reference's "a connecting swing deals at
  least 1" via the armor floor; avoidances correctly zero damage.
- Sitting-player-crit, facing arcs (no parry/block/dodge from behind), dual-wield +19% miss,
  off-hand x0.5 all present and tested (combat.rs avoidance + roll_melee; world.rs:18051-18052,
  28611) — matches the KNOWN "M4.d combat fidelity" claims.

# Deferred (tracked)
- Ranged auto-shot, weapon-skill crit/cap refinements, durability loss: listed under "Missing"
  in the Combat (2026-06-10) note. Not in this slice's scope; not findings.

# Ledger & tag discrepancies
- docs/porting/UPSTREAM_SYNC.md "Combat" note and the combat.rs:40-41 doc-comment both describe
  the glancing blow as "~0.7" / "rolls 0.6-0.9 by skill; midpoint kept". This is inaccurate
  against 1.12.1: the melee-class band is 0.91-0.99 at equal skill (caster classes use 0.6-0.9).
  0.7 is neither the midpoint of the real band nor a value the upstream produces at equal skill.
  Both the doc and the code comment should be corrected when F1 is fixed.
- combat.rs:96-107 `crit_from_agility` and :116-128 `dodge_from_agility`: tagged
  `Player::GetMeleeCritFromAgility`/`GetDodgeFromAgility`. Not re-verified here (outside the
  CalculateMeleeDamage slice); flagged only so a future agility-stat audit covers them.

# Out of scope
None encountered (no Eluna/PlayerBot/AHBot/etc. in this slice).

# Coverage
- C++ symbols in slice: CalculateMeleeDamage, CalcArmorReducedDamage, MeleeDamageBonusDone,
  MeleeDamageBonusTaken, CalculateCritAmount (both overloads), CalculateGlanceAmount,
  GetCritMultiplier, GetCritTakenMultiplier, Player::GetShieldBlockValue,
  Creature::GetShieldBlockValue, the MELEE_HIT_* arms of CalculateMeleeDamage = 12; mapped via
  tags/locators: 12; missing: none (all have a Rust counterpart in combat.rs / world.rs).
  MeleeDamageBonusDone/Taken are only partially exercised: the flat school-mask arm
  (school 0x1, kinds 13/14) is ported (world.rs:18048-18049); the AP-versus-creature-type,
  done-percent-by-creature-type, and Seal-of-the-Crusader dummy arms are not modeled — out of
  this slice's stat scope and gated behind those aura kinds existing.
- Delegated (wow_srp/gtker): none — all melee math is hand-written in world-core; no wire layout
  in this slice.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib combat::` -> 21 passed, 0 failed.

## Fix history (first pass)
HISTORICAL. Re-verified against today's tree 2026-08-02; F1's evidence now lives in its own
`- Resolution:` bullet above with current `file:line`, and F2 is closed by the `**F2 FIXED**` marker
in the class-level-stats note below.

FIXED in commit 5a396af (2026-06-14): F1 — glancing now rolls the skill band via combat::glance_amount (port of Unit::CalculateGlanceAmount). F2 (creature shield-block strength term) remains open.

## F2 assessment (2026-06-14)
BLOCKED on a creature base-stat slice (not a quick fix). `GetShieldBlockValue` needs `GetStat(STAT_STRENGTH)`, which for creatures comes from `creature_template_classlevelstats[(level, unitclass)]`. That table exists in the schema, so this is not a hard data-block — but the `Creature` model carries no stats today (creature melee damage/AP are taken from the template's own `min*` fields, not class-level stats). Bolting a one-off `strength` field into all three creature loaders for a `/20` term that fires only when a creature blocks (most have no shield/passive) would be a wrong-shaped partial. Correct fix: a focused "creature class-level stats" pass that loads the full stat row and rebases AP/damage/block on it; the block term falls out for free. Tracked for that slice; impact until then is ≤ `creature_strength/20` block value on the rare creature block.

## Fix history — creature class-level stats slice (2026-06-14)
Re-verified 2026-08-02: `block_value`'s creature arm is
`u32::from(creature.level) / 2 + creature.strength / 20`
(`crates/world-core/src/world.rs:61491-61494`), matching `Creature::GetShieldBlockValue`'s
`GetLevel()/2 + GetStat(STAT_STRENGTH)/20`.

**F2 FIXED**, and the broader divergence behind it closed. Loaded `creature_template_classlevelstats` via a `(level, class)` store (`ObjectMgr::GetCreatureClassLvlStats`-style lookup, not a SQL join — a join broke sqlx's LEFT-JOIN nullability inference for the whole row), and rebased creature melee damage off it in all three creature loaders (`load_summon_template`, `load_creatures`, `load_event_creature_variants`):
- `class_level_melee_damage` / `resolve_creature_stats` port `Creature::SelectLevel`: main-hand min/max = `(BaseDamage·DamageVariance[·1.5] + BaseMeleeAttackPower/14)·(MeleeBaseAttackTime/1000)·DamageMultiplier`, used when both the damage and armor multipliers are ≥0, falling back to the template's stored `minmeleedmg`/`maxmeleedmg` otherwise (the SelectLevel old-style branch). The per-rank `_GetDamageMod` is the config default 1.0 here and is folded out.
- `Creature.strength` now carries `classStats.strength × StrengthMultiplier`, and `block_value`'s creature arm is `level/2 + strength/20`, matching `Creature::GetShieldBlockValue`.
- This is a real correctness fix, not just the block term: the imported vanilla DB pre-baked health/mana/armor from class stats (those matched exactly, so rebasing them is a no-op) but left ~64% of creatures' stored `minmeleedmg` as legacy hand-authored values that the C++ overrides — e.g. Thuros Lightfingers (lvl 11) had stored 71–93 melee where SelectLevel produces ~13–17. Creature melee damage now tracks the reference. Level stays `minlevel` (the existing behavior); SelectLevel's `urand(minlevel, maxlevel)` randomization remains a separate, untracked divergence.
- Tests: `entities::tests::{class_level_damage_matches_select_level_formula, resolve_falls_back_to_template_damage_without_class_stats, resolve_applies_strength_multiplier_from_class_stats, negative_multipliers_keep_old_style_damage}`.
