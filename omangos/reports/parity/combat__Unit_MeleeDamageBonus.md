---
area: combat
slice: Unit::MeleeDamageBonusDone / MeleeDamageBonusTaken / GetTotalAttackPowerValue / GetAPMultiplier — AP->damage conversion + flat/% melee modifiers (math only)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-06-15
---

# Summary
The AP->damage conversion (`ap/14 * speed`), the GetAPMultiplier speed table
(2H 3.3 / ranged 2.8 / dagger 1.7 / else 2.4, real delay otherwise; unarmed
2.0 non-normalized, 2.4 normalized), the off-hand 0.5 halving, and the
unarmed base-attack-time constant all match upstream exactly. However the
shipped white-swing bonus path is a hand-reduced subset of
`MeleeDamageBonusDone/Taken`, and it diverges in three concrete ways: (1) it
applies `SPELL_AURA_MOD_DAMAGE_DONE` (13) to the done side, which upstream
explicitly gates OFF for weapon-damage-based swings; (2) the swing's AP rider
ignores `SPELL_AURA_MOD_ATTACK_POWER` (99), so Battle Shout / Blessing of
Might raise the displayed attack-power field but not actual white-swing
damage; (3) several bonus arms that upstream always applies to a melee swing
(creature-type flat 59 + pct 168, melee-damage-taken flat 125, percent-taken
mults 87 / melee-pct, attacker AP-bonus auras 165) are absent. None of these
gaps is listed under "Missing - owners" in the Combat ledger note, so they are
untracked. `GetTotalAttackPowerValue`'s clamp and multiplier are not ported,
but with no AP multiplier auras in the shipped surface that is presently
inert.

# Findings

## F1: White swing applies MOD_DAMAGE_DONE (13), which upstream gates off for weapon swings [severity: major]
- C++: src/game/Entities/Unit.cpp:7734-7746 (`MeleeDamageBonusDone`). The flat
  `SPELL_AURA_MOD_DAMAGE_DONE` (=13) loop is guarded by
  `if (!isWeaponDamageBasedSpell || (spellInfo && (schoolMask &~ NORMAL) != 0))`.
  For a white melee swing `spellInfo == nullptr`, so `isWeaponDamageBasedSpell
  == true` and the whole condition is `false` — kind 13 is NOT summed into
  `DoneFlat`. (For weapon swings only the creature-type flat 59 + the AP-based
  `DoneTotal` ride.)
- Rust: crates/world-core/src/world.rs:19393 — the swing's `flat` term sums
  `self.auras.modifier_total_masked(attacker, 13, 0x1)` unconditionally
  (kind 13 = `MOD_DAMAGE_DONE` per world.rs:14299).
- Difference: a unit carrying a `SPELL_AURA_MOD_DAMAGE_DONE` aura whose
  miscvalue includes the normal school gets that flat amount added to every
  white auto-attack in the Rust port, where upstream adds nothing. Concrete
  input: any creature/effect granting flat physical MOD_DAMAGE_DONE (school
  mask & 0x1) would inflate auto-attacks. Reversed-direction risk vs F3, but
  it is an extra bonus, not a missing one.
- Suggested fix: drop the attacker-side kind-13 term from the white-swing
  `flat`; the white swing should carry only the creature-type flat (59) on
  the done side. Do NOT apply.
- Resolution: dropped the kind-13 term; the white swing's done-flat now scans
  only `MOD_DAMAGE_DONE_CREATURE` (59) by creature-type mask. New helper
  `World::melee_bonus_damage` (crates/world-core/src/world.rs:~31438) +
  the `swing` rewrite (world.rs:~19566). Test
  `mod_damage_done_aura_does_not_inflate_white_swing`.

## F2: White-swing AP rider ignores MOD_ATTACK_POWER auras (Battle Shout / Blessing of Might) [severity: major]
- C++: src/game/Entities/Unit.cpp:9508-9511 (`GetTotalAttackPowerValue`) feeds
  the swing's AP term; the field `UNIT_FIELD_ATTACK_POWER` already incorporates
  `SPELL_AURA_MOD_ATTACK_POWER` (applied via
  `Player::UpdateAttackPowerAndDamage`). `Player::CalculateMinMaxDamage` then
  rides `GetTotalAttackPowerValue(...)/14 * GetAPMultiplier`.
- Rust: crates/world-core/src/world.rs:31222-31223 computes the swing AP rider
  as `update::player_melee_attack_power(player)` (update.rs:129) which derives
  AP purely from class+level+equipped str/agi (update.rs:139-149) and does NOT
  add `modifier_total(unit, MOD_ATTACK_POWER=99, 0)`. The character-sheet path
  at world.rs:14994-14995 DOES add it, so the displayed AP and the damaging AP
  disagree.
- Difference: a warrior under Battle Shout (rank 7 = +232 AP) sees +232 in the
  paperdoll but his white swings roll `(min..=max)` with the un-buffed AP/14
  rider. For a 2.6s mainhand that is a missing ~+43 to both ends of the damage
  range per swing. M4I_AUDIT.md marks MOD_ATTACK_POWER (99) "done", so the
  miss is the swing-side recompute, not the aura handler.
- Suggested fix: have the swing AP rider use the same total AP as the
  character sheet (base formula + `modifier_total(.., 99, 0)`), i.e. route
  both through one `total_melee_attack_power(unit)` helper. Do NOT apply.
- Resolution: added `World::total_melee_attack_power(&self, unit) -> f32`
  (world.rs:~31405): class/level base over the aura-modified Str/Agi + flat
  `MOD_ATTACK_POWER` (99). Both `refresh_aura_modifiers` (the paperdoll,
  world.rs:~15050) and the swing AP rider in `roll_damage_hand`
  (world.rs:~31709) now route through it, so displayed and damaging AP agree.
  Test `attack_power_aura_raises_white_swing_range`.

## F3: Several always-applied melee bonus arms are absent from the white swing [severity: major]
- C++: src/game/Entities/Unit.cpp
  - Done flat by creature type: `MOD_DAMAGE_DONE_CREATURE` (59), :7754 —
    always applied.
  - Done pct by creature type: `MOD_DAMAGE_DONE_VERSUS` (168), :7792 — always.
  - Attacker melee AP-bonus auras (165) + `MOD_MELEE_ATTACK_POWER_VERSUS`,
    :7764-7765 — fold into the swing's AP term.
  - Taken flat melee: `MOD_MELEE_DAMAGE_TAKEN` (125), :7907.
  - Taken pct: `MOD_DAMAGE_PERCENT_TAKEN` (87) by school :7917 and
    `MOD_MELEE_DAMAGE_TAKEN_PCT` :7923.
- Rust: crates/world-core/src/world.rs:19393-19399. The swing's only bonus
  terms are flat kind 13 (attacker, see F1) and flat kind 14
  (`MOD_DAMAGE_TAKEN`, target). There is no percent-modifier arm and no
  creature-type / AP-attacker / melee-taken arm anywhere in `swing`
  (world.rs:19360-19536).
- Difference: e.g. Hunter's Mark (`MOD_MELEE_ATTACK_POWER_VERSUS`),
  Demoralizing-style `MOD_MELEE_DAMAGE_TAKEN`, and any `% physical taken`
  debuff/buff do not affect Rust auto-attack damage. Note kind 14 *is*
  honored, so `MOD_DAMAGE_TAKEN` flat works; the gap is the melee-specific
  (125) flat and all the percent multipliers.
- Suggested fix: port the percent-taken multiply and the creature-type/melee
  flat+pct arms into the swing, mirroring the `MeleeDamageBonusDone/Taken`
  structure rather than the current two-flat shortcut. Do NOT apply.
- Resolution: `World::melee_bonus_damage` (world.rs:~31438) now applies, in
  upstream order, `(weapon + DoneFlat) × DoneTotalMod` then
  `(… + TakenFlat) × TakenTotalMod` via the pure `melee_bonus_value`
  (world.rs:~31170):
  done flat 59 (by creature type), done pct 168 (by creature type), taken flat
  125 + 14 (physical school), taken pct 87 (physical) × 126 (melee). The AP
  attacker arms 165 + 102 fold into the AP term in `roll_damage_hand`
  (world.rs:~31700). Creature-type mask via `World::creature_type_mask`
  (world.rs:~31481). Tests
  `percent_physical_taken_debuff_scales_white_swing` and the F1 test.

## F4: GetTotalAttackPowerValue clamp + multiplier not ported [severity: minor]
- C++: src/game/Entities/Unit.cpp:9508-9511 — `if (ap < 0) return 0; return
  ap * (1 + UNIT_FIELD_ATTACK_POWER_MULTIPLIER)`.
- Rust: update.rs:139 `melee_attack_power` returns the raw formula with no
  `<0 -> 0` clamp and no `(1 + multiplier)` factor. (The displayed field write
  at update.rs:71 `float_to_int` does clamp to >=0, but the AP value fed to the
  damage rider at world.rs:31222 does not.)
- Difference: presently inert — no `MOD_ATTACK_POWER_PCT` / AP-multiplier auras
  exist in the shipped surface, and the base formula can only go negative for a
  level-1 caster class with str < 10 (Mage/Priest/Warlock: `str - 10`), which
  would yield a small negative AP rider instead of being clamped to 0. A
  level-1 mage with 9 strength would get AP = -1 -> rider `-1/14*2.0 ~= -0.14`
  shaved off the unarmed roll instead of 0. Marginal.
- Suggested fix: clamp the AP rider input to `>= 0` and, once AP-multiplier
  auras exist, apply `(1 + multiplier)`. Do NOT apply.
- Resolution: new pure `attack_power_rider(ap, speed)` (world.rs:~31185)
  clamps `ap` at 0 (`max(0, ap)/14 × speed`) before the rider; the
  `(1 + AP-multiplier)` factor is documented as omitted (no AP-pct auras
  exist; factor is 1.0). Test `attack_power_rider_clamps_negative_to_zero`.

# Acknowledged divergences
- AP->damage conversion `ap/14 * speed`: world.rs:31222-31223 and
  update.rs:357 / :1658 match `Player::CalculateMinMaxDamage`.
- `GetAPMultiplier` normalized table: `normalized_weapon_speed`
  (world.rs:32780-32795) is byte-for-byte the upstream switch (2H 3.3,
  ranged/thrown/rangedright 2.8, dagger 1.7, else 2.4); fist 2.4.
  INVTYPE/subclass constants verified against ItemPrototype: INVTYPE_2HWEAPON
  17, INVTYPE_RANGED 15, INVTYPE_THROWN 25, INVTYPE_RANGEDRIGHT 26,
  ITEM_SUBCLASS_WEAPON_DAGGER 15.
- `GetAPMultiplier` non-normalized branch returns the real weapon delay
  (`delay_ms/1000`); unarmed non-normalized 2.0 matches `BASE_ATTACK_TIME 2000`
  (Unit.h:68). Normalized unarmed 2.4 matches the fist fall-through.
- Off-hand 0.5 halving (world.rs:19397) is applied exactly once and matches the
  `UNIT_MOD_DAMAGE_OFFHAND` 0.5 default; not double-applied in
  `roll_damage_hand`.
- Aura type enum values stored as `kind`: MOD_DAMAGE_DONE=13, MOD_DAMAGE_TAKEN=14
  verified against SpellAuraDefines.h:97/102. The values themselves are correct;
  the divergence (F1/F3) is in *which* arms are summed, not the constants.

# Deferred (tracked)
- Ranged auto-shot (no hunters) — explicitly deferred in the Combat ledger
  note; the RANGED_ATTACK arms of these functions are out of this slice.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md Combat note (line ~126-129) lists "weapon damage with AP"
  as shipped but does not enumerate the melee bonus-aura arms as either done or
  "Missing - owners". F1-F3 are therefore *untracked gaps*: the white-swing
  bonus path is a reduced subset of `MeleeDamageBonusDone/Taken` and the ledger
  neither claims those arms nor defers them.
- M4I_AUDIT.md:72 marks `MOD_ATTACK_POWER` (99) done with a check. The aura
  *handler* exists and feeds the paperdoll (world.rs:14994), but the swing
  damage path bypasses it (F2). The audit's "done" is true for the character
  sheet, misleading for actual damage.
- Tag attribution (minor): the off-hand halving at world.rs:19390 is tagged
  "the OFF_ATTACK halving in Unit::MeleeDamageBonusDone". Upstream does the
  off-hand 0.5 via `UNIT_MOD_DAMAGE_OFFHAND` (TOTAL_PCT) in CalculateMinMaxDamage
  / GetModifierValue, not inside MeleeDamageBonusDone (which only does the
  OFF_ATTACK pct for *non*-weapon-based spells, :7787-7788). Behavior is
  correct; the citation points at the wrong function.
- Resolution: the off-hand-halving comment in `swing` (world.rs:~19571) now
  cites `Player::CalculateMinMaxDamage` (`UNIT_MOD_DAMAGE_OFFHAND`, TOTAL_PCT)
  instead of `MeleeDamageBonusDone`.

# Out of scope
- None. (No Eluna/PlayerBot/AHBot/extractor symbols in this slice.)

# Coverage
- C++ symbols in slice: 4 (`MeleeDamageBonusDone`, `MeleeDamageBonusTaken`,
  `GetTotalAttackPowerValue`, `GetAPMultiplier`). Mapped via tags/search: 4.
  Missing/diverging arms enumerated in F1-F4.
- AP->damage conversion + GetAPMultiplier table: full parity (see Acknowledged).
- Delegated (wow_srp/gtker): none — this is pure server-side math, no wire.
- Tests run: `cargo nextest run -p world-core melee` -> 1 passed
  (melee_swing_body_accumulates_hit_info_flags; wire-flag test only, exercises
  no bonus math). `cargo nextest run -p world-core attack_power` -> 0 tests
  (no AP math test exists). No golden/unit coverage pins the AP rider or the
  bonus arms.
