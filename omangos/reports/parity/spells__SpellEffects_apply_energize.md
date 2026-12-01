---
area: spells (SpellEffects.cpp — energize/leech/power/persistent-AA/apply-aura)
slice: EffectApplyAura, EffectApplyAreaAura, EffectPersistentAA, EffectEnergize, EffectHealMaxHealth, EffectHealthLeech, EffectPowerBurn, EffectPowerDrain
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
rechecked: 2026-08-03 (ledger-evidence audit)
status: PARTIAL (F2 FIXED; F1 OPEN — the misc power type is carried and the headline case is fixed,
  but the landed gate is `power_kind(class) == misc`, which is stricter than upstream's
  `GetMaxPower(power) == 0`: every player has MaxPower(RAGE) 1000 and MaxPower(ENERGY) 100, so a
  cross-pool rage/energy energize that upstream credits is now silently dropped)
---

# Summary
EffectHealMaxHealth is a faithful port (caster max-health folded into the heal
pipeline, overheal capped, threat on the effective gain). EffectApplyAura /
EffectApplyAreaAura are translated as the slot-by-slot aura engine and behave
correctly for the level-≤12 surface. EffectHealthLeech, EffectPowerDrain,
EffectPowerBurn and EffectPersistentAA have no direct-effect handler (they fall
to the unscripted-dummy `warn` arm); all four are out of the level-≤12 set and
are covered by the recorded KNOWN reasons, so they are DEFERRED rather than
findings. The one in-range divergence is EffectEnergize: the direct-energize
apply path ignores the spell's `EffectMiscValue` power type and the
`GetMaxPower(power)==0` guard, adding the amount to the target's *active* pool
and logging the *class-derived* power. A level-≤12 warrior or rogue drinking a
mana potion gets rage/energy and an incorrect SMSG_SPELLENERGIZELOG, where
upstream no-ops. Notably the *periodic* energize aura path next door
(world.rs:16041) already implements the correct misc-pool gate, so the direct
path is internally inconsistent as well.

# Findings

## F1: Direct EffectEnergize ignores EffectMiscValue power type and the max-power guard [severity: major]
- C++: src/game/Spells/SpellEffects.cpp:2082-2127 (`Spell::EffectEnergize`) +
  src/game/Entities/Unit.cpp:7234-7241 (`Unit::EnergizeBySpell`),
  Unit.cpp:7212-7221 (`Unit::SendEnergizeSpellLog`). The handler reads
  `Powers power = Powers(EffectMiscValue[eff_idx])`, returns early if
  `EffectMiscValue` is out of `[0, MAX_POWERS)` or if
  `unitTarget->GetMaxPower(power) == 0`, then `ModifyPower(power, damage)` and
  sends the log with `uint32(powertype)` = that misc value.
- Rust: crates/world-core/src/world.rs:15487-15504 (energize branch of
  `land_spell`) + crates/world-core/src/update.rs:2144-2163
  (`spell_energize_log`). The amount is accumulated in
  crates/world-core/src/spells.rs:1313 (`EFFECT_ENERGIZE => outcome.energize += value`)
  with no power-type carried. The apply does
  `player.power = (player.power + energize).min(player.max_power)` — i.e. it
  always targets the class-default *primary* pool (`player.power`) — and the log
  derives its power from `power_kind(player.class)` (update.rs:2151), never from
  `misc_value`. There is no `max_power == 0` guard and the branch only matches
  `Entity::Player`.
- Difference: a level-≤12 warrior (`power_kind` = Rage, so `player.power` is the
  rage pool) or rogue (Energy) using a mana-restore energize (`EffectMiscValue`
  = 0 = POWER_MANA), e.g. Minor Mana Potion (spell 437): upstream returns early
  (`GetMaxPower(POWER_MANA) == 0`) → no power change, no log. Rust adds the
  potion's rolled value to the unit's rage/energy and broadcasts
  SMSG_SPELLENERGIZELOG with `power = Rage`/`Energy`. Same wrong-pool problem
  hits a shapeshifted druid (active pool is `form_power`, but the energize lands
  on `player.power`/mana) and any cross-pool energize. The `misc_value` field is
  already loaded on the template (spells.rs:262) and the periodic-energize path
  at world.rs:16041-16059 already does the correct class↔misc gate
  (`Mana => misc == 0, Rage => misc == 1, Energy => misc == 3` and skip
  otherwise), so the data and pattern exist; the direct path simply doesn't use
  them.
- Suggested fix: carry the slot's `misc_value` into the energize outcome and, in
  the apply, gate exactly as the periodic path does — match the target's pool
  against the misc power, no-op when it does not match (the `GetMaxPower == 0`
  equivalent), and pass the misc-derived power to `spell_energize_log` instead of
  `power_kind(class)`.
- Status 2026-08-03: ESCALATED — the misc power type IS now carried, but the gate that was landed is NOT `GetMaxPower(power) == 0`, and calling it "the equivalent" is what needs re-deciding before this can close. What checks out: `spells::execute` (`crates/world-core/src/spells.rs`) sets `outcome.energize_power = spell.misc_value.get(i).copied().unwrap_or(0)` on the `EFFECT_ENERGIZE` arm, `CastOutcome` carries the field, and `MapState::land_spell` (`crates/world-core/src/world.rs`) gates the apply on `match power_kind(player.class) { PowerKind::Mana => outcome.energize_power == 0, PowerKind::Rage => outcome.energize_power == 1, PowerKind::Energy => outcome.energize_power == 3 }` before `player.power = (player.power + energize).min(player.max_power)`. Power ids are right by number (`SharedDefines.h:141-145`: MANA 0, RAGE 1, FOCUS 2, ENERGY 3, HAPPINESS 4), and the finding's headline case is genuinely fixed — a warrior drinking a mana potion now gains nothing. What does NOT hold: upstream's guard is `if (unitTarget->GetMaxPower(power) == 0) return;`, and for a PLAYER `GetMaxPower` is non-zero for RAGE and ENERGY on **every class**, not just the class whose primary pool it is. `Unit::GetCreatePowers` (Unit.cpp:9698) returns `POWER_RAGE_DEFAULT` (1000) and `POWER_ENERGY_DEFAULT` (100) for anything satisfying `IsPlayer()` — there is no class test in it — and `Player::InitStatsForLevel` writes all five with `for (int i = POWER_MANA; i < MAX_POWERS; ++i) SetMaxPower(Powers(i), GetCreatePowers(Powers(i)));` (Player.cpp:2965-2966), `Player::UpdateAllStats` looping the same way (StatSystem.cpp:108-109). `Unit::SetPowerType` (Unit.cpp:6184) only touches the NEW power type's max/current, so a druid keeps MaxPower(RAGE) = 1000 in every form. Upstream's guard therefore blocks only FOCUS/HAPPINESS and MANA-for-zero-basemana-classes; the port's gate additionally blocks every cross-pool RAGE/ENERGY energize. Concretely: Furor 17057, Primal Fury 16959, Improved Enrage 17080/17081 and Wolfshead Helm Rage 17769 are all `EFFECT_ENERGIZE` with `EffectMiscValue = 1` cast on a DRUID (`power_kind` = Mana), so upstream credits rage and the port silently drops it. The port also has no plumbing to credit a non-primary pool at all — `player.power` is the class pool and the shapeshift rage/energy value lives in `Player::form_power` (`crates/world-core/src/entities.rs`), which neither the gate nor the apply nor `update::spell_energize_log`'s `power_kind(target_class)` byte consults — so closing this needs the pool to become addressable, not just the gate widened. Reachability today is zero-but-not-vacuous: 1,082 live druids, but 0 characters currently know 17057/16959/17080/17081 (125 know Enrage 5229, which is an aura, not an energize) — that orders the work, it does not close it. No `- Resolution:` written.

- Resolution (2026-08-04): the gate is upstream's, and the original suggested fix was wrong in the
  way this campaign keeps re-learning — it proposed copying the *periodic* path's class gate and
  called that "the `GetMaxPower == 0` equivalent". It is not equivalent, and the false equivalence IS
  the bug.
  **`GetMaxPower(Powers(EffectMiscValue)) == 0` is not a class test.** `Unit::GetCreatePowers`
  (`Unit.cpp:9698-9711`) hands RAGE 1000 and ENERGY 100 to every player — its arms test `IsPlayer()`
  and carry no class arm at all — and `Player::InitStatsForLevel` (`Player.cpp:2965-2966`) writes all
  five power slots. So for a player the guard refuses exactly three things: mana on a zero-base-mana
  class (warrior, rogue), focus (2) and happiness (4). **Rage and energy are admitted on every
  class.** The port tested `power_kind(class) == misc_value`, which is strictly narrower and dropped
  every cross-pool energize.
  Fixing it needed an addressable pool, because `Player` carried only the class pool. `off_power:
  [rage, energy]` replaces `form_power: Option<u32>` — **which was written in two places and read in
  none, so the shapeshift pool it approximated never worked either**. `max_power_of` / `add_power` /
  `power_of` are `GetMaxPower` / `ModifyPower` / `GetPower` over the three slots, and the off-class
  clamp is the create default rather than `max_power`.
  Two wire defects rode along and are fixed with it. `power_update` picked its field from
  `power_kind(class)` and could not address a non-class slot; it is now a thin wrapper over an
  id-keyed `power_update_of`, so every existing caller compiles unchanged. And
  `spell_energize_log` derived the wire `Power` byte from the victim's CLASS where upstream writes
  `uint32(powertype)` verbatim from the value handed to `EnergizeBySpell` — that byte was only ever
  accidentally right, because the class gate above it admitted nothing that could disagree.
  On leaving a form the port cleared the form pool; that was itself a small divergence.
  `SetPowerType(POWER_MANA)` takes its `new_powertype == POWER_MANA` early-out and touches neither
  rage nor energy, so a druid now keeps the rage they built until the next shift resets it.
  **Reachability, re-measured — the finding's "zero" was wrong**, because it looked up the
  *triggered* spell ids (17057/16959/17080/17081), which are never in a spellbook. The talent ranks
  are: **22 druids** hold Furor, Primal Fury or Improved Enrage, and **4 characters** carry a
  Barbaric Belt (item 4264, `allowableclass = -1`, spell 9174 — the only class-unrestricted
  cross-pool energize in the item table). Union **26 of 21,813 = 0.119%**. Honest caveat that orders
  the follow-up work: **only the 4 belt carriers are fixed by this patch alone**, because this port
  does not model the Furor/Primal Fury procs at all; the 22 druids stay latent until it does.
  Two residuals recorded rather than quietly fixed: the accumulator does `+=` on the amount but `=`
  on the power, so a two-energize-slot spell would credit both to the last slot's pool (no 1.12 spell
  has two `effect == 30` slots — 135 rows over 135 distinct ids, so unreachable), and a creature
  target is skipped entirely where upstream energizes a caster mob's mana (measured 0 reach).
  `#F2` in the same report is a DIFFERENT finding ("no threat assist") and was already closed; the
  threat call is deliberately kept inside the widened guard.
  Pinned by `a_rage_energize_credits_a_mana_class_because_every_player_has_a_rage_pool` (modelled on
  spell 9174's real row; the expected 300 is exact — `die_sides <= 1` makes the roll the `base_dice`,
  so `299 + 1`, no RNG and no float arithmetic) and by
  `a_mana_energize_still_no_ops_on_a_warrior_who_has_no_mana_pool`, which exists so the widened gate
  cannot become "energize everything". Mutation-checked in BOTH directions: removing the rage arm
  from `max_power_of` fails the first, and making it admit every id fails the second. Workspace 4,137
  passing.
  **NOT LIVE-VERIFIED**: the observable is a Barbaric Belt click giving a non-rogue rage, with the
  combat log naming Rage.

## F2: EffectEnergize performs no threat assist [severity: minor]
- C++: src/game/Entities/Unit.cpp:7240 (`EnergizeBySpell`) —
  `victim->getHostileRefManager().threatAssist(this, float(damage)*0.5f*sSpellMgr.GetSpellThreatMultiplier(spellInfo), spellInfo)`.
- Rust: crates/world-core/src/world.rs:15487-15504 — the energize branch sends
  the power update and log but never calls `apply_spell_threat`/`threat_assist`.
- Difference: a caster restoring power to a *third party* in combat (a priest
  giving mana to an ally) should split threat to the ally's attackers; the Rust
  port does not. For the level-≤12 in-range exercisers this is benign — they are
  self-casts (potions, drink, wand has no energize) where `threatAssist` targets
  the caster's own refManager and changes nothing. Recorded for completeness.
- Suggested fix: after the energize apply, mirror the heal pipeline's
  `threat_assist(target, caster, damage as f32 * 0.5 * spell_threat_mult, …)`.
- Resolution: FIXED — the same site and the same missing `threatAssist` as `combat__Unit_power#F3`,
  which carries the full resolution. Two finding ids, one edit.

# Acknowledged divergences
- EffectHealMaxHealth (SpellEffects.cpp:3582-3592): Rust world.rs:15460-15465
  folds the *caster's* `max_health()` into `outcome.heal`, flowing through the
  shared heal pipeline (overheal cap via `heal_gain`, heal log carrying the full
  requested amount, threat on the effective gain). Matches
  `m_healing += m_caster->GetMaxHealth()`. Verified by
  world.rs:36849 `heal_max_health_on_a_hurt_target_restores_only_the_missing_amount`.
- EffectApplyAura / EffectApplyAreaAura (SpellEffects.cpp:1734-1751, 2337-2344):
  both upstream handlers just `CreateAura` + `AddAura` per slot; the Rust aura
  engine (`apply_spell_auras`, world.rs:15506) is the idiom translation (manager
  → owned aura slots). Duration/stacking/slot occupancy verified for the ≤12
  surface in earlier slices; no behavioral divergence observed here.
- Effect-ID constants checked against SpellEffectDefines.h: APPLY_AURA=6,
  ENERGIZE=30, HEAL_MAX_HEALTH=67 (world.rs:14361, 15460) all match. SUMMON=28
  (world.rs:14387) matches `SPELL_EFFECT_SUMMON = 28` (the Rust dispatch routes
  28 to the summon arm, which is correct for Classic).

# Deferred (tracked)
KNOWN (Spells partial-port note) records that "every effect kind the level-≤12
set exercises is implemented or has a recorded reason"; the following are NOT
exercised by ≤12 spells and are explicitly named in KNOWN:
- EffectHealthLeech (SpellEffects.cpp:1908-1937, effect id 9) — KNOWN: "Drain
  Life 689 Warlock @ level 14 — borderline". No Rust handler; effect 9 falls to
  the unscripted-dummy `warn` arm (world.rs ~14637). Owner: KNOWN borderline
  note. When implemented, mind the order: SpellNonMeleeDamageLog first, cap to
  `curHealth`, then `heal = damage * EffectMultipleValue` (×SPELLMOD_MULTIPLE_VALUE),
  then SpellHealingBonusTaken, then DealHeal to the *caster*.
- EffectPowerDrain (SpellEffects.cpp:1753-1795, effect id 8) — KNOWN: drain-mana
  is an out-of-range exerciser. No Rust handler. When implemented: clamp to
  `curPower`, gain to caster only if `caster power type == drained type && caster != target`,
  multiplied by `EffectMultipleValue` (×SPELLMOD), via `EnergizeBySpell(..., sendLog=false)`.
- EffectPowerBurn (SpellEffects.cpp:1804-1832, effect id 62) — out of ≤12 range.
  No Rust handler. Drains power then converts `new_damage * EffectMultipleValue`
  into school damage; logs as SPELL_EFFECT_POWER_DRAIN (POWER_BURN is client-unimplemented).
- EffectPersistentAA (SpellEffects.cpp:2048-2081, effect id 27) — KNOWN:
  "underpins Blizzard/Rain of Fire/Hurricane (mostly > level 12) but Earthbind
  totem-style ground auras may use it". No DynamicObject subsystem in world-core
  (no `DynamicObject`/`AddDynObject` analogue). Note: Earthbind's ground tick is
  currently realised through the totem pulse / area-target path
  (see MEMORY M4.r "Earthbind rings the totem"), not a persistent-area dynobject,
  so the ≤12 ground-aura need is met by a different mechanism; the general
  PersistentAA/DynamicObject is deferred with the >12 AoE channels.

# Ledger & tag discrepancies
- The level-dependent EffectEnergize special cases (SpellEffects.cpp:2095-2121:
  5530 rogue no-op, 9512 Restore Energy, 24571 Blood Fury, 24532 Burst of Energy
  — the `damage -= level_multiplier * level_diff` adjustments) have no
  counterpart in the Rust energize path. All four are level-40/60+ spells (out of
  the ≤12 surface) and not named individually in KNOWN; they are implicitly
  covered by the "> level 12 / recorded reason" framing but are not on an explicit
  "Missing — owners" line. Recommend adding them to the deferred list when the
  energize path is generalised, so the ledger's completeness claim stays honest.
- No provenance-tag value mismatches found in this slice. The only directly
  tagged item (world.rs:15454 `upstream: Spell::EffectHealMaxHealth`) is accurate.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in
this slice).

# Coverage
- C++ symbols in slice: 8 (EffectApplyAura, EffectApplyAreaAura, EffectPersistentAA,
  EffectEnergize, EffectHealMaxHealth, EffectHealthLeech, EffectPowerBurn,
  EffectPowerDrain). Plus the helpers EnergizeBySpell / SendEnergizeSpellLog.
  - Faithful: EffectHealMaxHealth, EffectApplyAura, EffectApplyAreaAura (3).
  - Divergent (in-range): EffectEnergize (1) — F1 (major), F2 (minor).
  - Deferred (out-of-range, KNOWN-covered): EffectHealthLeech, EffectPowerDrain,
    EffectPowerBurn, EffectPersistentAA (4).
- Tags searched: `upstream:.*EffectEnergize`, `upstream:.*EffectApplyAura`,
  `upstream:.*HealthLeech`, `upstream:.*PowerBurn`, `upstream:.*PowerDrain`,
  `upstream:.*PersistentAA`, plus semantic searches (energize, leech, power_burn,
  apply_aura, persistent_area, SPELLENERGIZELOG). Only one literal provenance tag
  exists for the slice (HealMaxHealth); the rest are located by the effect-id
  dispatch and the energize/aura pipelines.
- Constant value-check vs SpellEffectDefines.h: APPLY_AURA=6, POWER_DRAIN=8,
  HEALTH_LEECH=9, HEAL=10, PERSISTENT_AREA_AURA=27, SUMMON=28, ENERGIZE=30,
  POWER_BURN=62, HEAL_MAX_HEALTH=67 — all confirmed against
  src/game/Spells/SpellEffectDefines.h:26-93. Rust's defined constants
  (ENERGIZE=30, SUMMON=28, HEAL_MAX_HEALTH=67) match.
- Delegated (wow_srp/gtker): SMSG_SPELLENERGIZELOG is a gtker wow_world_messages
  type; the hand-built `spell_energize_log` (update.rs:2144) fills it. Field order
  victim/caster/spell/power/damage matches Unit.cpp:7214-7220. No golden byte
  test was found pinning SMSG_SPELLENERGIZELOG specifically; this is incidental to
  F1 (the power field is computed wrong upstream of the wire layout).
- Tests run: none (read-only static audit; TEST_CMD not required — the divergence
  is established by reading the apply path and the C++ guard). The existing
  `heal_max_health_*` test confirms the HealMaxHealth parity.
