---
area: entities (player stat computation)
slice: StatSystem.cpp / Player.cpp — UpdateStats/UpdateAllStats, UpdateMaxHealth/Power, UpdateAttackPowerAndDamage, UpdateArmor/Resistances, crit/dodge/spell-crit/dodge-percentage, stat→derived formulas
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (every actionable finding resolved; book-keeping caught up 2026-08-03 — previously "DIVERGENT")
checked: 2026-06-14
---

# Summary
The heart of this slice — the per-class melee attack-power formulas, the
agility→crit and agility→dodge per-class level-interpolated coefficient tables,
the static per-class dodge bases, armor = agility×2 + gear, stamina→health and
intellect→mana pool derivation (with the 1:1-then-scaled break at 20), per-school
resistance folding, and the OCTRegenMPPerSpirit class table — is ported
faithfully and byte-for-byte against the upstream constants. Every constant in
the crit/dodge/spell-crit/AP/regen tables was opened in CPP_ROOT and matches.
One genuine, reachable behavioral divergence: out-of-combat health and mana
regeneration read the player's RAW base spirit (`player.stats.spirit`) instead
of the effective (gear + enchant + aura) spirit that the rest of the stat system
uses via `equipped_stats()`. The max-health/max-mana pools and AP/crit/dodge all
correctly use effective stats, so the regen path is the lone inconsistency and is
an untracked gap. Spell-crit-from-intellect and ranged attack power are absent,
but both feed subsystems the ledger already tracks as deferred (spell crit rolls
→ #51 M4.q; ranged combat/auto-shot unported), so they are not findings.

# Findings

## F1: HP/mana regen from spirit uses base spirit, not effective spirit [severity: major]
- C++: src/game/Entities/Unit.cpp:12222-12243 (`Unit::OCTRegenMPPerSpirit`) and
  the HP-from-spirit analogue read `GetStat(STAT_SPIRIT)` — the full effective
  spirit after item mods and auras. `Player::UpdateManaRegen` (StatSystem.cpp:559)
  drives mana regen from this value; HP regen likewise scales with effective spirit.
- Rust: crates/world-core/src/world.rs:12043 (`health_per_spirit(class, player.stats.spirit)`)
  and crates/world-core/src/world.rs:12087 (`mana_per_spirit(class, player.stats.spirit)`),
  in `regenerate_players`. Both pass `player.stats.spirit`, the raw base attribute
  (entities.rs:223), not `player.equipped_stats().spirit` (entities.rs:368) which
  folds gear + permanent enchants. The formula functions themselves
  (world.rs:30169 `health_per_spirit`, world.rs:30189 `mana_per_spirit`) match
  upstream exactly; only their input stat is wrong.
- Difference: a player wearing +Spirit gear/enchants regenerates health and mana
  as if they had only their base (creation/level) spirit. Concrete case: a level-60
  priest with base spirit 60 plus +50 spirit from gear. Upstream mana per 2s tick =
  effective_spirit/4 + 12.5 = 110/4 + 12.5 = 40.0. Rust computes 60/4 + 12.5 = 27.5,
  truncated to 27 — roughly 30% low. Every spirit item is wasted for regen purposes,
  while the same gear correctly raises the mana POOL (recompute_max_vitals uses the
  effective intellect/stamina), making the inconsistency visible to the player.
- Suggested fix: read `player.equipped_stats().spirit` (matching the AP/armor/crit
  paths and the max-vitals derivation) instead of `player.stats.spirit` at
  world.rs:12043 and :12087; ideally add the `SPELL_AURA_MOD_POWER_REGEN_PERCENT`
  multiplier and the `MOD_POWER_REGEN` mp5 flat term from `UpdateManaRegen` while
  there, though those are separate (and may be on a later aura task).
- reachability: REACHABLE — out-of-combat regen runs on the live tick for every
  logged-in player; +spirit gear/enchants are already shipped and equippable.

# Acknowledged divergences
- Melee attack power (update.rs:139 `melee_attack_power`): per-class branch matches
  StatSystem.cpp:256-275 exactly (warrior/paladin/druid level×3 + str×2 − 20;
  rogue/hunter level×2 + str + agi − 20; shaman level×2 + str×2 − 20; mage/priest/
  warlock str − 10). The druid shapeshift agility bonus (StatSystem.cpp:266-269) is
  intentionally out of scope until forms exist — documented in the doc-comment, and
  forms are not a live player path.
- `crit_from_agility` (combat.rs:100) — all per-class (level1, level60) pairs match
  GetMeleeCritFromAgility (Player.cpp:4952-4993): warrior 3.9/20, pal/sha/dru 4.6/20,
  hunter 3.5/53, rogue 2.2/29, priest 11/20, mage 12.9/20, warlock 8.4/20; classrate
  interpolation `v1*(60-L)/59 + v60*(L-1)/59` identical.
- `dodge_from_agility` (combat.rs:120) — matches GetDodgeFromAgility (Player.cpp:4996):
  identical to crit table except hunter 1.8/26.5 and rogue 1.1/14.5, as upstream.
- `base_dodge_percent` (combat.rs:149) — matches the PLAYER_BASE_DODGE table
  (StatSystem.cpp:486-500): pal/dru 0.75, hunter 0.64, priest 3.00, shaman 1.75,
  mage 3.25, warlock 2.00, warrior/rogue 0.00.
- Armor = agility×2 + gear (update.rs:292, world.rs:13959 via `victim_armor`) matches
  UpdateArmor's `dynamic = GetStat(STAT_AGILITY)*2` plus the normal-school resistance
  value (StatSystem.cpp:136-154). The int→armor aura term
  (SPELL_AURA_MOD_RESISTANCE_OF_INTELLECT_PERCENT) is talent-only and not in any
  shipped data set.
- stamina→health / intellect→mana: `stat_bonus` (entities.rs:4013) implements the
  1:1-to-20-then-×per_point break of GetHealthBonusFromStamina (per_point 10) and
  GetManaBonusFromIntellect (per_point 15), StatSystem.cpp:156-184. Upstream uses
  float math + std::round in UpdateMaxHealth/Power, but for integer stat inputs the
  float result is exact, so the integer port is bit-identical. `recompute_max_vitals`
  (world.rs:13998) gates the mana bonus on mana classes (matching `create_power > 0`),
  applies MOD_INCREASE_HEALTH_PERCENT as TOTAL_PCT, and clamps current down only on
  shrink — faithful.
- The base→flat(TOTAL_VALUE)→pct(TOTAL_PCT) ordering for stats, armor, and
  resistances in `refresh_aura_modifiers` (world.rs:13945-13980) mirrors
  HandleStatModifier / HandleAuraModResistance with the school-mask loop.
- `OCTRegenMPPerSpirit` class table (`mana_per_spirit`, world.rs:30189): druid/hunter/
  paladin/warlock spirit/5+15, mage/priest spirit/4+12.5, shaman spirit/5+17 —
  matches Unit.cpp:12231-12237. The /2 per-tick halving is correctly folded into the
  2s tick interval (documented). Idiom translation (manager singleton → world method),
  not a divergence — only the input stat (F1) is wrong.

# Deferred (tracked)
- Spell crit from intellect (`Player::GetSpellCritFromIntellect`, Player.cpp:5040;
  `UpdateSpellCritChance`/`UpdateAllSpellCritChances`, StatSystem.cpp:517-557) is not
  ported and no spell-crit roll exists in the spell damage/heal path. This is the
  INPUT to `RollSpellCritOutcome`, which UPSTREAM_SYNC.md's M4.p hit/resist note
  lists under "Missing — owners: spell crit rolls vs the victim
  (`RollSpellCritOutcome`) ... ride #51 M4.q". Tracked → not a finding. (The
  crit_data table at Player.cpp:5048-5067 was not transcribed anywhere, so when #51
  ports it, all base/rate0/rate1 triples must be copied from that block, not guessed.)
- Ranged attack power (`Player::UpdateAttackPowerAndDamage(true)`, StatSystem.cpp:227-253:
  hunter level×2 + agi×2 − 10, rogue/warrior level + agi − 10, others agi − 10) is not
  computed (no `set_unit_ranged_attack_power`, no UNIT_FIELD_RANGED_ATTACK_POWER).
  Ranged combat as a whole (auto-shot/wands) is unported — the M4.p note lists
  "wand school override (5019) with wands/auto-shot" under Missing — so ranged AP is
  not currently reachable. Owner: ranged-combat subsystem (with auto-shot).

# Ledger & tag discrepancies
- The 2026-06-14 stat-derivation ledger entry (UPSTREAM_SYNC.md:610-619) and the gear
  entry (:648) both claim only "stat→vitals derivation (stamina→health, intellect→mana)"
  and agility→avoidance as shipped, with spirit-regen unmentioned. The HP/mana regen
  path (world.rs:12013) IS implemented and class-correct, but on BASE spirit (F1). The
  ledger neither claims spirit regen is correct nor flags it as a gap — F1 is therefore
  an untracked gap, and the note should record that regen still reads base (not
  effective) spirit until F1 is fixed.
- Provenance tags in the slice are accurate: combat.rs:98/118 (`GetMeleeCritFromAgility`/
  `GetDodgeFromAgility`), update.rs:135 (`UpdateAttackPowerAndDamage`), world.rs:30185
  (`OCTRegenMPPerSpirit`), entities.rs:4010 (`GetHealthBonusFromStamina`/
  `GetManaBonusFromIntellect`) all point at the correct upstream symbols, and every
  constant behind them was verified against the named file. No mis-tagged constants found.

# Out of scope
- None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols touch this slice).

# Coverage
- C++ symbols in slice: UpdateStats, UpdateAllStats, UpdateResistances, UpdateArmor,
  GetHealthBonusFromStamina, GetManaBonusFromIntellect, UpdateMaxHealth, UpdateMaxPower,
  UpdateAttackPowerAndDamage (melee + ranged), UpdateDefenseBonusesMod, UpdateBlockPercentage,
  UpdateCritPercentage, UpdateAllCritPercentages, UpdateParryPercentage, UpdateDodgePercentage,
  UpdateSpellCritChance/UpdateAllSpellCritChances, UpdateManaRegen, GetMeleeCritFromAgility,
  GetDodgeFromAgility, GetSpellCritFromIntellect, OCTRegenMPPerSpirit, PLAYER_BASE_DODGE —
  23 examined.
  Mapped via tags: melee AP, crit-from-agi, dodge-from-agi, base-dodge, armor,
  stamina→health, intellect→mana, max-vitals, resistances, OCTRegenMPPerSpirit (10 mapped
  and verified faithful).
  Missing/divergent: regen-on-base-spirit (F1, divergent); GetSpellCritFromIntellect +
  UpdateSpellCritChance (deferred → #51); ranged AP (deferred → ranged combat).
  Not separately audited (item-application plumbing, per instruction): _ApplyAllStatBonuses,
  CalculateMinMaxDamage/UpdateDamagePhysical weapon-damage assembly, GetShieldBlockValue
  (block value str/20 noted as already audited), UpdateWeaponHitChances/UpdateSpellHitChances.
  Parry/block bases (flat 5, not agility-derived) confirmed unchanged in vanilla.
- Delegated (wow_srp/gtker): none — these are server-side stat computations, no wire
  layout delegation in this slice. The displayed unit fields ride update.rs builders;
  field encoding correctness is out of this slice.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib` → 175 passed, 0 failed,
  7 ignored. Includes crit_from_agility_interpolates_by_level and
  dodge_from_agility_uses_the_dodge_coefficients (both pin the agility tables) and
  stat_bonus_is_one_to_one_then_scaled. No test pins the spirit-regen input (F1).

## Resolution (2026-06-14)
- **F1 FIXED**: `regenerate_players` now reads `player.equipped_stats().spirit` (gear + permanent enchants folded) for both the HP and mana regen ticks, instead of the raw `player.stats.spirit`, matching `Unit::OCTRegenMPPerSpirit`'s `GetStat(STAT_SPIRIT)` and the mana-pool/AP/armor/crit paths. The `health_per_spirit`/`mana_per_spirit` formulas were already exact. The `MOD_POWER_REGEN` flat mp5 term and `SPELL_AURA_MOD_POWER_REGEN_PERCENT` multiplier remain a separate (later) aura task.
