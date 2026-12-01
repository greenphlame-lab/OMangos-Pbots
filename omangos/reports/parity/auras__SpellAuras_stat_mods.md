---
area: auras
slice: SpellAuras.cpp stat/combat-rating modifier Apply-handlers (HandleAuraModStat, HandleModPercentStat, HandleAuraModResistance/HandleModResistancePercent, HandleModDamageDone/HandleModDamagePercentDone, HandleModHealingDone, HandleAuraModAttackPower/HandleAuraModRangedAttackPower, MOD_DAMAGE_TAKEN/PCT_TAKEN, HandleModCastingSpeed/HandleModAttackSpeed/haste)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-06-15
---

# Summary
The stat/damage/power aura "Apply" handlers are intentionally re-expressed: instead of
C++'s four-slot `UnitMods` accumulator written by each `Aura::HandleAuraMod*` on
apply/remove, the port stores every modifier flat on the unit and recomputes derived
fields lazily — `refresh_aura_modifiers` (world.rs:14943) for stats/armor/resistance/AP,
plus per-call `modifier_total_masked` reads in the damage/heal/haste paths. This is the
documented "singletons/handlers → owned recompute" idiom and the observable values match
C++ for the level-≤12 aura surface the M4.i ledger covers. Two genuine behavioral
divergences exist: (F1) melee/ranged **haste auras are summed then applied once**, where
C++ multiplies each aura independently onto the attack timer — observable when two haste
auras stack; and (F2) the spell-side `MOD_DAMAGE_DONE` masked sum ignores the
`EquippedItemClass`/`InventoryTypeMask` wand-exclusion that C++ `SpellBaseDamageBonusDone`
enforces. The remaining gaps (kinds 79/87 percent damage done/taken, 80 BASE_PCT stat,
124/127/166/167 ranged-AP and AP-percent) are outside the ≤12 surface and are untracked in
the ledger rather than divergences of implemented behavior. Constants/enum values
(UnitModifierType order, stat indices, school bit `1<<(i+1)`, misc sentinels) were checked
against Unit.h/Unit.cpp and are correct.

# Findings

## F1: Haste auras summed instead of multiplied onto the attack timer [severity: minor]
- C++: src/game/Entities/Unit.cpp:10798 `Unit::ApplyAttackTimePercentMod` →
  src/shared/Util/Util.h:156 `ApplyPercentModFloatVar`: each `MOD_ATTACKSPEED`(9) /
  `MOD_MELEE_HASTE`(138) aura multiplies the attack timer independently
  (`time *= (100+val)/100`, or divides for positive haste on apply).
- Rust: crates/world-core/src/world.rs:31480-31483 (`swing_interval`). The haste totals are
  **summed** (`modifier_total(.., MOD_ATTACKSPEED) + modifier_total(.., MOD_MELEE_HASTE)`)
  and applied once: `base * 100 / (sum + 100)`.
- Difference: two +30% haste auras → C++ `base/1.3/1.3 ≈ 0.592·base`; Rust
  `base*100/160 = 0.625·base`. Direction and single-aura magnitude match; only stacked
  haste diverges. The same additive-vs-multiplicative shape applies to
  `HandleModAttackSpeed`/`HandleModMeleeSpeedPct`/`HandleAuraModRangedHaste` if multiple
  apply. (Note also `modifier_total(..,9,0)`/`(..,138,0)` filter on misc==0; these kinds
  carry no misc, so that is correct.)
- Suggested fix: fold each haste aura as a product `Π (100+amount)/100` rather than summing
  the percents, mirroring `ApplyPercentModFloatVar`.
- Resolution: FIXED. `swing_interval` (world.rs:32614) now folds each MOD_ATTACKSPEED(9) /
  MOD_MELEE_HASTE(138) aura amount through the new free fn `attack_haste_mult` (world.rs, near
  the other `*_amounts` helpers), faithful to `ApplyAttackTimePercentMod`/`ApplyPercentModFloatVar`:
  v>0 divides the timer by `(100+v)/100`, v<0 multiplies by `(100-v)/100`. The base*mult
  truncation is the new `scaled_swing_ms`. Reused `all_amounts` (per the brief, no new per-aura
  iterator). Tests added: `stacked_haste_auras_multiply_onto_the_swing_timer` (two +30% →
  ~0.592·base, not 0.625) and `single_haste_aura_matches_the_additive_magnitude` (single +30%
  haste unchanged at 100/130; single −20% slow = 1.2; empty = identity).

## F2: Spell-side flat damage bonus ignores the wand/weapon exclusion [severity: minor]
- C++: src/game/Entities/Unit.cpp:7408 `Unit::SpellBaseDamageBonusDone` only sums a
  `MOD_DAMAGE_DONE`(13) aura when `EquippedItemClass == -1 && EquippedItemInventoryTypeMask
  == 0` (i.e. weapon/wand-independent). Weapon-conditional +damage auras are excluded from
  the generic spell bonus.
- Rust: crates/world-core/src/world.rs:14310 and :14529 sum **all** `MOD_DAMAGE_DONE` auras
  of the school via `auras.modifier_total_masked(caster, 13, school_bit)` with no
  EquippedItemClass filter (the port does not store that field on the active aura).
- Difference: a weapon/wand-conditional +spell-damage aura would be applied to spell damage
  of its school even when the C++ excludes it. No spell in the ≤12 set carries such an aura,
  so the implemented surface is not observably affected today.
- Suggested fix: when (if) wand/weapon-conditional spell-power auras are ported, carry the
  EquippedItemClass/InventoryTypeMask gate into the stored modifier and skip those in the
  spell-bonus sum (the melee path already separates physical via mask).
- Resolution: FIXED. The wand/weapon-exclusion gate is now enforced end to end:
    1. `SpellTemplate` (spells.rs) gained `equipped_item_inventory_type_mask: u32`, loaded
       via `clamp_u32(i64::from(row.equippediteminventorytypemask))` from the live
       `vanilla.spell_template` (column verified present, `integer`). sqlx cache regenerated.
    2. `ActiveAura` (auras.rs) gained `damage_done_unrestricted: bool`, computed at apply time
       from the source spell (`equipped_item_class == -1 && equipped_item_inventory_type_mask == 0`,
       free fn `damage_done_unrestricted`). Both `AuraBook::apply` and `apply_passive` set it.
    3. New `AuraBook::spell_damage_benefit_masked` (auras.rs) sums kind-13 MOD_DAMAGE_DONE
       for a school only across auras whose source spell is unrestricted — mirroring
       `Unit::SpellBaseDamageBonusDone` (Unit.cpp:7413-7420).
    4. The two world.rs spell-damage read sites (direct school-damage and periodic tick) now
       call `spell_damage_benefit_masked` instead of the raw `modifier_total_masked(.., 13, ..)`.
       The melee/physical path is untouched (it already separates physical via mask).
  Test `wand_bound_spell_damage_aura_is_excluded_from_the_benefit_pool` (auras.rs) applies a
  wand-bound and an unrestricted +damage aura and asserts only the unrestricted one feeds the
  pool. `cargo nextest run -p world-core` green.

# Acknowledged divergences
- Handler architecture: the C++ `HandleAuraMod*`/`HandleStatModifier` four-slot
  (BASE_VALUE/BASE_PCT/TOTAL_VALUE/TOTAL_PCT) accumulator is replaced by flat storage +
  `refresh_aura_modifiers` recompute (world.rs:14943) and per-read `modifier_total[_masked]`
  (auras.rs:474/490). Verified the observable stat formula matches C++ `GetTotalStatValue`
  (Unit.cpp:9387): flat sum then percent — `pct_mod(add_mod(base, MOD_STAT),
  MOD_TOTAL_PCT_STAT)` (world.rs:14962). Documented idiom, not a finding.
- `HandleModDamageDone`/`HandleModDamagePercentDone` are pure client-field / UnitMods writers
  in C++; the real damage math is in `Unit::SpellDamageBonusDone`/`MeleeDamageBonusDone`.
  The port consumes the flat school bonus at the damage sites (world.rs:14310/14529/19393/
  19817) — correct relocation of the consumption.
- White-swing flat physical `MOD_DAMAGE_DONE`(13): C++ does NOT add it in
  `MeleeDamageBonusDone` for a plain swing (Unit.cpp:7735, isWeaponDamageBasedSpell=true) —
  it is baked into the weapon range via `UNIT_MOD_DAMAGE_MAINHAND TOTAL_VALUE`. The port
  does not bake it into `roll_damage_hand` (world.rs:31177, which folds only weapon
  min/max + AP + enchant) and instead adds it once post-roll (world.rs:19393 with bit
  `0x1`). Net result: each adds the flat bonus exactly once; magnitudes match. Checked — not
  a double-count.
- `HandleAuraModResistance`/`HandleModResistancePercent`: misc is a positive school bitmask;
  the port's `modifier_total_masked` (`m.unsigned_abs() & bit != 0 || m == -1`) reduces to
  C++ `mod->m_miscvalue & misc_mask` (Unit.cpp:4566) for these. Resistance clamps to 0
  (`add_mod` saturating_sub / `pct_mod` max(0)) matching the non-vulnerability clamp in
  `GetTotalResistanceValue` (Unit.cpp:9422). School bit `1<<(i+1)` (world.rs:14982) is
  correct: physical (bit 0) is folded into armor, holy…arcane use bits 1..6.
- `HandleAuraModStat` negative-misc all-stats sentinel: C++ treats `m_miscvalue < 0` (−1 or
  −2) as every stat (Unit.cpp:3478); the port's `modifier_total` filter `m == misc || m < 0`
  (auras.rs:495) and test `negative_misc_stat_modifier_counts_for_every_stat` confirm a −2
  aura is not inert.
- `HandleAuraModAttackPower`(99): TOTAL_VALUE flat add, consumed at world.rs:14995
  (`+ to_f32_mod(modifier_total(.., MOD_ATTACK_POWER, 0))`) on top of the str/agi-derived
  base — matches C++ AP = base + total_value (the AP field is float in C++; f32 here).
- `HandleAuraModIncreaseHealthPercent`(133): TOTAL_PCT on max-health, world.rs:15021
  `pct_mod(base_health + stamina_bonus, health_pct)` — matches Unit.cpp `UNIT_MOD_HEALTH`
  TOTAL_PCT.

# Deferred (tracked)
None in this slice — the M4.i audit marks the implemented stat/damage/power kinds (22, 29,
99, 13, 14, 87→see ledger note, 101, 115, 133, 135, 137, 138, 9) as ✔/★; no "Missing —
owners" entry covers them.

# Ledger & tag discrepancies
- M4I_AUDIT.md row "124/127 RANGED_AP variants | ★ with ranged attacks": no ranged
  auto-attack / auto-shot damage routine exists, and nothing consumes the ranged
  attack-power field. `HandleAuraModRangedAttackPower`(124) writes
  `UNIT_MOD_ATTACK_POWER_RANGED TOTAL_VALUE` in C++ (Unit.cpp:3994) with a wand-user gate;
  the port has no `UNIT_MOD_ATTACK_POWER_RANGED` consumer (ranged abilities reuse the melee
  AP path). The ★ "implemented" claim overstates the surface — effectively a no-op aura
  today. Low impact; flag for the ledger, not a code fix.
- Kinds 79 (`MOD_DAMAGE_PERCENT_DONE`) and 87 (`MOD_DAMAGE_PERCENT_TAKEN`) are real C++
  multipliers in `SpellDamageBonusDone`/`MeleeDamageBonusDone` (Unit.cpp:7320/7775) but
  appear in neither the M4.i audit table nor the consumption paths. Outside the ≤12 set, so
  untracked gaps rather than divergences of implemented behavior — note for ledger
  completeness.
- Kind 80 (`MOD_PERCENT_STAT`, BASE_PCT) and the BASE_PCT slot generally are not modeled in
  the stat recompute (only TOTAL_VALUE via 29 and TOTAL_PCT via 137). Not in the ≤12 set;
  untracked. If a BASE_PCT stat aura is ever ported, the recompute's flat-then-pct telescope
  (world.rs:14962) would need the base-pct factor inserted before TOTAL_VALUE to match
  `GetTotalStatValue` (Unit.cpp:9395-9398).

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot symbols in this slice).

# Coverage
- C++ symbols in slice: HandleAuraModStat, HandleModPercentStat, HandleAuraModResistance,
  HandleModResistancePercent, HandleModBaseResistance(+pct), HandleModTotalPercentStat,
  HandleModHealingDone, HandleModDamageDone, HandleModDamagePercentDone, HandleModOffhandDamagePercent,
  HandleAuraModAttackPower, HandleAuraModRangedAttackPower, HandleAuraModAttackPowerPercent,
  HandleAuraModRangedAttackPowerPercent, HandleModCastingSpeed, HandleModAttackSpeed,
  HandleModMeleeSpeedPct, HandleAuraModRangedHaste, HandleRangedAmmoHaste, plus the
  HandleNoImmediateEffect kinds 14/87/115/135/136 (consumption-side). Confirmed there is NO
  `HandleHaste`/`HandleModHealingPct` named symbol in classic (the slice list named these
  speculatively; the haste path is `ApplyAttackTimePercentMod` and healing-pct is kind 118
  consumed in `SpellHealingBonusTaken`).
- Mapped via tags/structure: all implemented kinds located in crates/world-core/src/auras.rs
  (storage, `modifier_total[_masked]`) and crates/world-core/src/world.rs
  (`refresh_aura_modifiers` :14943, spell-bonus :14296/14520, melee-bonus :19393/19817,
  `swing_interval` :31480, `recompute_max_vitals` :15013). No provenance-tag mismatch found
  on the constants checked (UnitModifierType order, stat indices, school bit, misc sentinels).
- Delegated (wow_srp/gtker): none — stat math is hand-written, no golden wire layout in this
  slice (the stat/vitals SMSG fields are produced via update::stat_update / max_vitals_update,
  covered by the entities/update tests, not in scope here).
- Tests run: `cargo nextest run -p world-core aura` → 8 passed; `... stat` → 29 passed.
