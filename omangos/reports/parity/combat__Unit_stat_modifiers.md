---
area: combat
slice: Stat→combat derivation + stat-modifier application (HandleStatModifier, UpdateAttackPowerAndDamage, UpdateDamagePhysical, GetTotalStatValue, CalculateMinMaxDamage, the BASE/TOTAL VALUE/PCT slots and how aura stat mods feed melee damage/AP)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-06-15
---

# Summary
The four-slot `UnitMods` aggregation is faithfully translated as the documented "aggregate-and-apply"
idiom: `refresh_aura_modifiers` (world.rs:14943) builds each stat as
`pct_mod(add_mod(base, Σ flat), Σ pct)`, mirroring C++ `GetTotalStatValue`'s
`((base_value * base_pct) + total_value) * total_pct`. The flat (`TOTAL_VALUE`) path, the per-class
melee/ranged AP base formula, the agility×2 armor curve, and the stamina/intellect→vitals derivation all
match. Three behavioral divergences exist. The most serious: the **server-side melee damage roll**
(world.rs:31222, `roll_damage_hand`) computes attack power purely from class/level/equipped stats and
never folds the `SPELL_AURA_MOD_ATTACK_POWER` (99) bonus, whereas C++ `CalculateMinMaxDamage` reads
`GetTotalAttackPowerValue` which includes the `UNIT_MOD_ATTACK_POWER TOTAL_VALUE` aura mods — so Battle
Shout / Blessing of Might raise the displayed AP but not the actual damage dealt. Second, percent
modifiers (stat, resistance, damage, AP) are **summed then applied once** while C++ multiplies stacked
percent slots. Third, the initial self create-block reports AP from base (non-gear) stats while every
other path uses gear-inclusive stats.

# Findings

## F1: melee damage roll ignores attack-power auras [severity: major]
- C++: `src/game/Entities/StatSystem.cpp:314-374` (`Player::CalculateMinMaxDamage`) →
  `base_value = GetModifierValue(unitMod, BASE_VALUE) + GetTotalAttackPowerValue(attType)/14.0*att_speed`.
  `GetTotalAttackPowerValue` (Unit.cpp:9499-9512) reads
  `UNIT_FIELD_ATTACK_POWER + UNIT_FIELD_ATTACK_POWER_MODS` — and the `_MODS` 16-bit pair is fed by
  `Aura::HandleAuraModAttackPower` (SpellAuras.cpp:3987-3991) →
  `HandleStatModifier(UNIT_MOD_ATTACK_POWER, TOTAL_VALUE, amount, apply)`
  (Unit.cpp:9310-9316 stores it into `m_attackPowerMod`). So aura-granted AP increases the melee swing.
- Rust: `crates/world-core/src/world.rs:31222` (`roll_damage_hand`) uses
  `update::player_melee_attack_power(player)` (update.rs:129-133), which takes `&Player` only and computes
  `melee_attack_power(class, level, &equipped_stats())` with no `AuraBook` access. The aura-99 bonus
  added at world.rs:14995 (`+ modifier_total(unit, MOD_ATTACK_POWER, 0)`) feeds *only* the displayed
  `UNIT_FIELD_ATTACK_POWER` field via `stat_update`, never the damage roll.
- Difference: A level-60 warrior under Battle Shout (Rank 7, +232 AP) displays the bonus AP but his
  melee `min/max` damage roll is computed as if AP = base. With a 2.6-speed weapon the swing should gain
  `232/14*2.6 ≈ 43` damage per hit; in Rust it gains 0. Concrete: spell 25289 (Battle Shout Rank 7) or
  19740 (Blessing of Might) on any melee player → displayed AP rises, dealt damage does not.
- Suggested fix: have `roll_damage_hand` use the same effective AP as `refresh_aura_modifiers`
  (gear-inclusive base + `modifier_total(MOD_ATTACK_POWER, 0)`), i.e. thread the aura book into the AP
  used for the roll rather than the `&Player`-only helper.
- Resolution: already fixed by a prior fixer — `World::total_melee_attack_power` (world.rs) feeds both
  the paperdoll and `roll_damage_hand`; verified the roll reads it (world.rs `roll_damage_hand`, `let ap
  = self.total_melee_attack_power(attacker) + …`).

## F2: stacked percent modifiers are additive, C++ is multiplicative [severity: minor]
- C++: `Unit.cpp:9319-9326` — the `BASE_PCT`/`TOTAL_PCT` arm of `HandleStatModifier` does
  `m_auraModifiersGroup[unitMod][modifierType] *= (100+amount)/100` on each apply, so stacked percent
  auras **multiply** (the slot holds the running product). `GetTotalStatValue`/`GetTotalResistanceValue`
  then apply that product once.
- Rust: `world.rs:14962-14966` / `pct_mod` (world.rs:32696) — percents are summed by
  `modifier_total(unit, MOD_TOTAL_PCT_STAT, idx)` and applied as a single `(100 + Σpct)/100`. Same for
  resistance pct (101), damage-percent, and the AP-pct path is absent entirely (see F3).
- Difference: two co-active +10% stat auras → C++ `1.10×1.10 = 1.21×`, Rust `(100+20)/100 = 1.20×`. On a
  300-stat value that is 363 vs 360. Single-aura cases (the common case) are identical. The −100% hack-fix
  (C++ clamps amount to −200 then the negative product makes `GetTotalStatValue` return 0) and the Rust
  `pct_mod` floor-at-0 agree for a single −100% aura.
- Suggested fix: if vanilla ever stacks two `MOD_TOTAL_PCT_STAT`/`MOD_RESISTANCE_PERCENT` auras on one
  unit, fold them multiplicatively (product of per-aura `(100+a)/100`) instead of summing the percents.
  Low priority — verify a stacking pair exists in 1.12 data first.
- Resolution: new `total_pct_product`/`pct_mult_mod` helpers (world.rs) fold the `TOTAL_PCT` slot as a
  product with the upstream `amount <= -100 → -200` clamp and the `<= 0 → 0` floor. `refresh_aura_modifiers`
  (stat closure + resistance loop) and `total_melee_attack_power` (stat closure) now use it via new
  `stat_amounts`/existing `masked_amounts`. Single-aura case is numerically identical (test
  `single_percent_stat_aura_is_identical_to_the_additive_form`); two +10% auras give ×1.21
  (`stacked_percent_stat_auras_multiply`); −100% floors to 0 (`fully_negated_total_pct_slot_floors_at_zero`).

## F3: physical damage-percent (79) and AP-percent (166) auras unmodeled in the melee roll [severity: minor]
- C++: `SpellAuras.cpp:4136-4138` — `HandleModDamagePercentDone` (aura 79, physical school) feeds
  `UNIT_MOD_DAMAGE_{MAINHAND,OFFHAND,RANGED} TOTAL_PCT`, which `CalculateMinMaxDamage` applies as
  `* total_pct` (StatSystem.cpp:373-374). `HandleAuraModAttackPowerPercent` (aura 166, SpellAuras.cpp:4004)
  feeds `UNIT_MOD_ATTACK_POWER TOTAL_PCT` → the `attPowerMultiplier` in `UpdateAttackPowerAndDamage`
  (StatSystem.cpp:283) → `GetTotalAttackPowerValue` multiplier.
- Rust: the melee roll (world.rs:31222-31224) has no `total_pct` factor on weapon damage and no AP
  multiplier; `melee_attack_power*` never reads aura 166. `refresh_aura_modifiers` likewise has no
  `UNIT_MOD_DAMAGE_* TOTAL_PCT` or `MOD_ATTACK_POWER_PCT` aggregation.
- Difference: any physical %-damage buff (e.g. a +X% physical-done effect) or %-AP buff does not scale
  melee output. The common flat physical bonus (aura 13) *is* applied via the `MeleeDamageBonusDone` path
  (world.rs:19393, `modifier_total_masked(attacker, 13, 0x1)`), so only the percent arms are missing.
- Suggested fix: when an aura-79 (physical) or aura-166 source is added to vanilla content, extend the
  roll to apply `total_pct` to weapon damage and an AP multiplier, matching the slot order
  `((base+weapon)*base_pct + total_value)*total_pct`.
- Resolution: `total_melee_attack_power` (world.rs) now folds `MOD_ATTACK_POWER_PCT` (166) via new
  `ap_pct_mult` (clamp-then-multiply, matching `GetTotalAttackPowerValue`); `roll_damage_hand` now applies
  the physical `MOD_DAMAGE_PERCENT_DONE` (79, school bit 0x1) `TOTAL_PCT` product to the whole
  `(weapon + AP rider + enchant)` swing via new `pct_mult_damage` (base_pct is 1). Tests:
  `attack_power_percent_aura_raises_total_attack_power`, `physical_percent_done_aura_raises_weapon_damage`.

## F4: self create-block AP uses base (non-gear) stats [severity: minor]
- C++: `Player::UpdateAttackPowerAndDamage` (StatSystem.cpp:215-298) computes `val2` from `GetStat(...)`,
  which is the *effective* (gear-inclusive) stat. The create block sends the post-`UpdateAllStats` AP.
- Rust: `update::create_player` (update.rs:346) computes AP via
  `melee_attack_power(class, level, &player.stats)` — **base** stats, not `equipped_stats()`. Every other
  AP site (`player_melee_attack_power` update.rs:131, `refresh_aura_modifiers` world.rs:14994, the damage
  roll) uses gear-inclusive stats.
- Difference: a freshly-entering geared warrior's first `SMSG_UPDATE_OBJECT` advertises
  `level*3 + base_str*2 - 20`, omitting worn-strength. It self-corrects only if the player has ≥1 passive
  aura (`apply_known_passives` calls `refresh_aura_modifiers` only when `any` is true, world.rs:16138);
  a player with gear but no passive aura keeps the under-reported AP field until the next stat refresh.
- Suggested fix: in `create_player`, compute AP from `player.equipped_stats()` (as `player_melee_attack_power`
  already does) for consistency with the damage roll and the refresh path.
- Resolution: already fixed by a prior fixer — `update.rs` `create_player`/`player_melee_attack_power`
  use `player.equipped_stats()`. Verified, no change needed.

## F5: creature armor ignored the aura-22 pool — Sunder Armor reduced a mob's armor by zero [severity: major]

Filed retroactively on 2026-08-01: the fix landed in `eb1d8379` with no ledger id, found by the triage
of that batch (`TRIAGE_combat_aura_batch.md`). Recorded so the behaviour is pinned and so a later sweep
does not read it as an unexplained divergence from the report above.

- C++: `Creature::UpdateArmor` (`StatSystem.cpp:664-671`) is the same four-slot aggregation a player
  gets — `GetModifierValue(UNIT_MOD_ARMOR, BASE_VALUE/BASE_PCT/TOTAL_VALUE/TOTAL_PCT)` — and
  `Aura::HandleAuraModResistance` (`SpellAuras.cpp`) writes armor-masked amounts into `TOTAL_VALUE`
  for *any* unit, creature or player. `Aura::HandleModResistancePercent` likewise scales `TOTAL_PCT`
  from `SPELL_SCHOOL_NORMAL` upward.
- Rust, before the fix: `victim_armor` (`crates/world-core/src/world.rs`) read the aura-22 flat pool
  and the aura-101 percent slot for a PLAYER victim only; a creature victim got its template armor
  and nothing else.
- Difference: every armor debuff a group stacks on a mob did nothing. Sunder Armor (7386), Faerie Fire
  (770), Curse of Recklessness and Curse of Weakness (702) applied, showed on the target, and changed
  no damage. Measured against the live `vanilla` schema: **259 `spell_template` rows** carry an aura-22
  effect whose misc value has the armor bit set — this is the common raid path, not an edge case.
- Resolution: `victim_armor` (world.rs:59101) now folds `modifier_total_masked(victim, 22, ARMOR)` plus
  `resistance_exclusive_masked(victim, ARMOR)` and the `total_pct_product` of aura 101 for creature and
  player alike, with only the `BASE_VALUE` term (template armor vs agility×2 + gear) still branching on
  entity kind. Landed in `eb1d8379`.
- Test debt: the fold is covered by the pure-function test
  `creature_armor_folds_the_flat_resistance_pool_like_a_player` (`world/spell_math.rs:1924`). No integration
  test drives a Sunder Armor cast through to a reduced damage number; that gap is real and is why the
  regression survived this long.

# Acknowledged divergences
- Aggregate-and-apply UnitMods translation: `m_auraModifiersGroup[unitMod][slot]` arrays replaced by
  on-demand `Σ modifier_total(...)` + `add_mod`/`pct_mod`. The slot *ordering* (flat sum, then percent)
  and the create-stat base both match `GetTotalStatValue`. This is the documented idiom and is faithful
  for the single-modifier case (F2 is the only behavioral edge).
- Armor = agility×2 + worn gear + flat physical-resistance mods (`victim_armor`, mirrors
  `Player::UpdateArmor` StatSystem.cpp:136-154; the dynamic agility/intellect-derived term is added into
  `TOTAL_VALUE` transiently in C++ — Rust folds agility×2 directly, observable result identical).
- Stamina/intellect → max health/mana via `stat_bonus` (1:1 first 20, then ×10/×15) matches
  `GetHealthBonusFromStamina`/`GetManaBonusFromIntellect` (StatSystem.cpp:156-184). Regen swept earlier
  per the dispatch note; not re-audited.
- All-stat sentinel handling: Rust `modifier_total` treats any negative stored misc as "all stats",
  matching C++ `HandleAuraModStat`'s `m_miscvalue < 0` (−1/−2) check (auras.rs:485-499).
- Flat physical melee bonus (aura 13) applied on the swing via the `MeleeDamageBonusDone` path
  (world.rs:19393), equivalent to the C++ generic flat arm.

# Deferred (tracked)
None in KNOWN cover the AP-aura-to-damage feed; F1 is therefore an untracked gap (see ledger section),
not a deferred item. KNOWN states "gear stat bonuses + the BASE/TOTAL stat modifier slots are shipped" —
which is true for stats/armor/resistance display, but does not claim the AP-aura→damage-roll coupling.

# Ledger & tag discrepancies
- UPSTREAM_SYNC Combat note "player armor = agility×2 + worn gear" is accurate (verified
  `victim_armor`/`UpdateArmor`).
- The KNOWN claim that "the BASE/TOTAL stat modifier slots are shipped" is accurate for the **displayed**
  stat/armor/resistance fields and for the **flat** AP/damage feed, but the percent slots are additive not
  multiplicative (F2), the `UNIT_MOD_DAMAGE_* TOTAL_PCT` and `MOD_ATTACK_POWER_PCT` slots are absent (F3),
  and the `UNIT_MOD_ATTACK_POWER TOTAL_VALUE` slot does not reach the server-side damage roll (F1). These
  are untracked completeness gaps under the "partial" ledger surface, not documented deferrals.
- No provenance-tag/constant mismatches found. AP per-class formulas, the `/14.0`, agility×2, and the
  stat-index→`UnitMods` mapping (0 str … 4 spi) all match the upstream values at the cited lines.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: HandleStatModifier, GetModifierValue, GetTotalStatValue,
  GetTotalResistanceValue, GetTotalAttackPowerValue, Player::UpdateStats, UpdateAllStats, UpdateArmor,
  UpdateMaxHealth, UpdateMaxPower, Player::UpdateAttackPowerAndDamage, CalculateMinMaxDamage,
  UpdateDamagePhysical (13 core). Mapped via behavior/tags: all 13 (Rust equivalents in
  update.rs `melee_attack_power`/`stat_update`/`create_player`, world.rs `refresh_aura_modifiers`/
  `recompute_max_vitals`/`victim_armor`/`roll_damage_hand`, helpers `add_mod`/`pct_mod`,
  entities.rs `stat_bonus`/`equipped_stats`). Missing: the AP-aura→damage coupling (F1), damage/AP
  percent slots (F3).
- Delegated (wow_srp/gtker): none — this is server-side stat math, not wire layout. `stat_update`/
  `create_player` use the typed `UpdatePlayer` builder for the values block (encoding correct per the
  crate, movement blocks excluded), no golden test required for these scalar fields.
- Tests run: `cargo nextest run -p world-core stat` → 29 passed, 206 skipped. No test exercises the
  aura-AP→melee-damage path (consistent with F1 being unimplemented).
