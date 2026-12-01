---
area: entities (Creature combat-stat + entry derivation)
slice: Creature::SelectLevel, InitEntry/UpdateEntry, LoadCreatureAddon, creature_template → live stats (health/mana/AP/damage/armor/strength)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
status: FIXED
---

# Summary
The Rust port faithfully reproduces ONE branch of `Creature::SelectLevel` — the
class-level-stats **melee damage** formula (`(BaseDamage·variance[·1.5] +
BaseMeleeAttackPower/14)·attackTime·DamageMultiplier`) and the strength
attribute (`Strength·StrengthMultiplier`), with a correct fallback to the old
template damage when no class row applies or the multipliers are negative. That
part is byte-for-formula faithful and has a unit test pinning it. However, the
port only takes the class-level path for **damage and strength**: it derives
health, mana, and armor exclusively from the old-style template columns
(`minlevelhealth`, `minlevelmana`, `armor`), never reading
`creature_template_classlevelstats.basehealthexp0 / basemana / basearmor` nor
applying `creature_template.healthmultiplier / powermultiplier /
armormultiplier`. In CMaNGOS classic these multipliers default to 1 (≥ 0), so
the C++ default path computes `BaseHealth·HealthMultiplier`,
`BaseMana·PowerMultiplier`, and `round(BaseArmor·ArmorMultiplier)` from the
class table — meaning the port's health/mana/armor diverge for the standard
data path. Level is also pinned to `minlevel` rather than `urand(min,max)`. The
ledger claims "creature combat stats" are live without flagging the
health/mana/armor gap, so these are untracked divergences, not deferrals.
`LoadCreatureAddon` (mount/stand/sheath/emote/auras) is at parity.

# Findings

## F1: Creature max-health ignores class-level stats and HealthMultiplier [severity: major]
- C++: `src/game/Entities/Creature.cpp:1356-1364, 1451-1461` (`Creature::SelectLevel`)
  + `src/game/Entities/StatSystem.cpp:815-824` (`Creature::UpdateMaxHealth`).
  When a `CreatureClassLvlStats` row exists for `(level, UnitClass)` and
  `HealthMultiplier >= 0` (the default 1 qualifies), `health = cCLS->BaseHealth`
  and `m_healthMultiplier = HealthMultiplier` (when > 0); the final max health is
  `BaseHealth · HealthMultiplier · _GetHealthMod(rank)` (rate default 1.0). The
  old `MinLevelHealth`/`MaxLevelHealth` interpolation is the FALLBACK branch,
  taken only when `armor == -1.f` (i.e. no class row / negative ArmorMultiplier).
- Rust: `crates/world-core/src/entities.rs:647, 3678` (`load_summon_template`,
  bulk creature loader) — `let health = count_i64(row.minlevelhealth, ...)?.max(1)`.
  The `ClassLevelStats` struct (`entities.rs:480-484`) loads only
  `basedamageexp0 / basemeleeattackpower / strength`; it never reads
  `basehealthexp0`. The query never selects `healthmultiplier`.
- Difference: any creature whose row exists in
  `creature_template_classlevelstats` and has the default `HealthMultiplier=1`
  gets `MinLevelHealth` (often 0/legacy in modern CMaNGOS data, where the value
  of record is `BaseHealth`) instead of `BaseHealth`. Concrete: a level-11
  warrior creature (Thuros Lightfingers, the port's own damage test fixture)
  should take `cCLS->BaseHealth` for level 11 / class 1; the port instead reads
  whatever `creature_template.minlevelhealth` holds. Where modern data zeroes the
  legacy column, the port floors health to 1 hp.
- Suggested fix: extend `ClassLevelStats` to carry `base_health` / `base_mana` /
  `base_armor`, select `healthmultiplier`/`powermultiplier`/`armormultiplier`,
  and compute health = `BaseHealth · HealthMultiplier` (with the old-style
  interpolation only on the no-class-row fallback), mirroring the `usedDamageMulti
  || armor == -1.f` gate.
- Resolution: `ClassLevelStats` now carries `base_health`/`base_mana`/`base_armor`
  (entities.rs:480-487); new `resolve_creature_vitals` computes
  `round(max(BaseHealth,1) · HealthMultiplier).max(1)` on the class path (gated on
  `ArmorMultiplier >= 0`, the `armor == -1.f` sentinel) and falls back to
  `minlevelhealth.max(1)` otherwise (entities.rs:~630-686). Wired into all three
  creature loaders: `load_summon_template` (entities.rs:~660), `load_creatures`
  (entities.rs:~3790), `load_event_creature_variants` (entities.rs:~3975).

## F2: Creature max-mana ignores class-level BaseMana and PowerMultiplier [severity: major]
- C++: `Creature.cpp:1366-1370, 1421, 1470, 1484-1490` + the
  `SetModifierValue(... TOTAL_PCT, powerMultiplier)` at `1516`. Class path:
  `mana = cCLS->BaseMana`, then `powerMultiplier = PowerMultiplier`, applied as a
  TOTAL_PCT modifier on the unit's mana mod. Old path interpolates
  `MinLevelMana`/`MaxLevelMana`.
- Rust: `entities.rs:682, 3739` — `mana: count_i64(row.minlevelmana, ...)?`.
  No `basemana` read, no `powermultiplier` applied.
- Difference: same shape as F1 for the mana pool of POWER_MANA creatures
  (warrior/rogue creatures are unaffected since they use rage/energy, fixed
  defaults). A paladin/mage-class creature on the class-stat data path gets the
  legacy `minlevelmana` instead of `BaseMana · PowerMultiplier`.
- Suggested fix: carry `base_mana` in `ClassLevelStats`, select `powermultiplier`,
  and compute `BaseMana · PowerMultiplier` on the class path.
- Resolution: `resolve_creature_vitals` computes `round(BaseMana · PowerMultiplier)`
  on the class path (PowerMultiplier only scales when `> 0`, matching the C++ `> 0`
  gate / TOTAL_PCT modifier), falling back to `minlevelmana`. Both loaders now
  assign the resolved `mana` (entities.rs mana fields at the three loader sites).

## F3: Creature armor ignores class-level BaseArmor·ArmorMultiplier [severity: major]
- C++: `Creature.cpp:1373-1374, 1413-1424, 1493`. Class path:
  `armor = std::round(cCLS->BaseArmor · ArmorMultiplier)` when `ArmorMultiplier >= 0`.
  The old `cinfo->Armor` is used only when `armor == -1.f` (no class row /
  negative multiplier).
- Rust: `entities.rs:688, 3748` — `armor: count(row.armor, ...)`. Always the
  template `armor` column; the class-stat armor path is absent.
- Difference: armor mitigation differs for every creature on the class-stat path
  whose `ArmorMultiplier != 1` or whose template `armor` no longer matches
  `round(BaseArmor·ArmorMultiplier)`. Armor feeds the damage-reduction curve, so
  this is a combat-observable stat. Note the C++ `armor == -1.f` sentinel is also
  the gate that decides whether the WHOLE old-style health/mana block runs — the
  port has collapsed that coupled control flow.
- Suggested fix: carry `base_armor`, select `armormultiplier`, compute
  `round(BaseArmor · ArmorMultiplier)` on the class path; fall back to template
  `armor` only when no class row / negative multiplier.
- Resolution: `resolve_creature_vitals` computes `round(BaseArmor · ArmorMultiplier)`
  when `ArmorMultiplier >= 0`; that same gate (the `armor == -1.f` sentinel) now
  drives the coupled control flow — when it fails, the whole legacy
  health/mana/armor block runs from the template columns, matching the C++. Both
  loaders assign the resolved `armor`.

## F4: Level is pinned to minlevel instead of urand(minlevel, maxlevel) [severity: minor]
- C++: `Creature.cpp:1322-1325` — `level = minlevel == maxlevel ? minlevel :
  urand(minlevel, maxlevel)`. SelectLevel rolls a uniform level in [min,max].
- Rust: `entities.rs:665, 3719` — `level: byte(row.minlevel, ...)`. Always the
  minimum; `maxlevel` is never read, no RNG roll.
- Difference: any creature template with `minlevel != maxlevel` (e.g. a level
  10–12 trash mob) always spawns at the floor level in the port, and every
  downstream level-keyed lookup (the class-stat row, XP on kill) keys off the
  minimum. This also means the class-stat lookup uses level=minlevel, compounding
  F1–F3. Because the whole stat block then keys on a fixed level, all spawns of a
  ranged-level template are identical rather than varied. RNG-sequence ordering is
  not shared with anything the sim depends on, so only the distribution differs.
- Suggested fix: roll `urand(minlevel, maxlevel)` at spawn (per-creature), then
  key the class-stat lookup and vitals off the rolled level. If determinism is a
  deliberate design choice, record it in the Entities ledger note as an
  intentional divergence rather than leaving it silent.
- Resolution: new `select_creature_level(min, max, rng)` returns `min` when
  `min == max`, else `rng.random_range(min..=max)` — faithful to `level = minlevel
  == maxlevel ? minlevel : urand(minlevel, maxlevel)` (entities.rs:~613). All three
  loaders now roll the level, key the class-stat lookup off the rolled level, and
  set `Creature.level` from it. The `maxlevel` column is now selected in all three
  loader queries. Pure-function tests `select_level_pins_to_minimum_when_bounds_equal`
  and `select_level_rolls_within_inclusive_range` pin the behavior (seeded RNG, so
  deterministic in tests).

## F5: Rank-based HP/damage/spell rates (_GetHealthMod/_GetDamageMod) not applied [severity: minor]
- C++: `Creature.cpp:1352 (damageMod = _GetDamageMod(rank)), 1451 (health *=
  _GetHealthMod(rank)), 1504-1505 (AP *= damageMod)`. These read per-rank config
  floats (`Rate.Creature.*`), all defaulting to 1.0 (`World.cpp:434-448`).
- Rust: the port has no creature rate config and folds the rank rate out as "1.0".
  `class_level_melee_damage` takes only `DamageMultiplier`, not
  `DamageMultiplier · _GetDamageMod(rank)`; health has no rank rate.
- Difference: none at default config (all rates 1.0). Diverges only if an operator
  sets non-default `Rate.Creature.Elite.*`. The port exposes no such config, so
  this is latent, not active. Listed for completeness; behavior is identical for
  the shipped configuration.
- Suggested fix: none required now; when a creature-rate config surface lands,
  thread the per-rank multiplier into health and damage.
- Resolution: left latent (correct at default config 1.0). The fold-out is now
  documented explicitly on `resolve_creature_vitals` (entities.rs doc comment:
  "The per-rank `_GetHealthMod` rate is the config default `1.0` here, so it is
  folded out (matching the shipped configuration; no creature-rate config surface
  exists yet)") alongside the existing note on `class_level_melee_damage`.

# Acknowledged divergences
- Class-level **damage** + **strength** derivation (`Creature.cpp:1377-1402`):
  faithfully ported in `resolve_creature_stats` / `class_level_melee_damage`
  (`entities.rs:544-599`), including the "both DamageMultiplier and
  ArmorMultiplier >= 0" gate and the negative-multiplier fallback to stored
  template damage. Off-hand uses the same range as main-hand (the swing path
  halves it), matching `offMinDmg = mainMinDmg` at `Creature.cpp:1382`. Unit test
  `class_level_damage_matches_select_level_formula` pins the formula.
- `health.max(1)` mirrors `Creature.cpp:1452-1453` (`if (health < 1) health = 1`).
- `LoadCreatureAddon` parity (`Creature.cpp:2300-2341` vs `CreatureAddon` at
  `entities.rs:1152-1163`): mount, stand state, sheath state, looping emote, and
  self-cast auras all carried; `moveflags` intentionally not applied (the
  reference ignores them too — confirmed by the ledger note and absent in C++ here).
- `dual_wields` from `CREATURE_EXTRA_FLAG_DUAL_WIELD_FORCED` (0x0080_0000):
  matches `Creature.cpp:475` (`SetCanDualWield(extraflags & DUAL_WIELD_FORCED)`).
- Faction override from spawn template then `creature_template.Faction`
  (`Creature.cpp:554-559`): the port loads `faction` with spawn-entry override via
  the join; behavior preserved.

# Deferred (tracked)
None. The KNOWN/Entities ledger note presents "creature combat stats" as live and
does not list health/mana/armor class-level derivation under any
"Missing — owners" item, so F1–F4 are untracked gaps, not deferrals.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:79-81 (Entities note) states "creature combat stats, loot ids,
  ranks" are live without carving out that creature **health, mana, and armor**
  still use the legacy template columns rather than the class-level-stats path the
  C++ default takes. The note overstates completeness for the stat slice. Suggest
  amending to: "creature melee damage + strength derive from
  creature_template_classlevelstats; health/mana/armor and level randomization
  still pending (see F1–F4)."
- Provenance tags on `resolve_creature_stats` / `class_level_melee_damage` cite
  `Creature::SelectLevel` accurately for the damage path. No mis-pointed tags
  found. The struct doc on `ClassLevelStats` (`entities.rs:474-478`) is honest
  that only the damage fallback is modelled, but the surrounding loader does not
  surface that health/mana/armor never consult the class table.
- The schema (`crates/db/migrations/vanilla/0001_initial_schema.sql:642-657`)
  already carries `basehealthexp0`, `basemana`, `basearmor` and
  `creature_template.healthmultiplier/powermultiplier` (lines 491-492). The data
  is present and loadable; only the Rust derivation is missing — fixable without a
  migration.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in
this slice).

# Coverage
- C++ symbols in slice: SelectLevel, InitEntry, UpdateEntry, LoadCreatureAddon,
  _GetHealthMod, _GetDamageMod, _GetSpellDamageMod, CreatureClassLvlStats (struct),
  UpdateMaxHealth (referenced). Mapped via tags/structure: SelectLevel (damage +
  strength branch), LoadCreatureAddon, InitEntry's faction/flags/dual-wield bits.
  Partially mapped: SelectLevel health/mana/armor (class path MISSING — F1–F3),
  level roll (MISSING — F4), rank rates (folded out — F5).
- UpdateModelData / GetCreatureCondStats: not present as discrete symbols in this
  1.12 tree (ChooseDisplayId + SetDisplayId handle model selection in InitEntry;
  the bounding_radius/combat_reach come from creature_model_info, which the port
  loads via the LEFT JOIN — verified at entities.rs:633-634, defaults 0.389/1.5).
- Delegated (wow_srp/gtker): none in this slice (no wire layout).
- Tests run: not executed (DB-backed; the relevant pure-function test
  `class_level_damage_matches_select_level_formula` is present and asserts the
  damage formula). TEST_CMD `cargo nextest run -p world-core select_level` would
  exercise only the damage helper, which is already at parity; it would not
  surface F1–F4 (no test covers class-level health/mana/armor).
