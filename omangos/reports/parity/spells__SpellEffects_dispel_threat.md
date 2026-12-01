---
area: spells
slice: SpellEffects.cpp dispel/threat/aura-control family — EffectDispel, EffectDispelMechanic, EffectThreat, EffectTaunt, EffectModThreat (aura 103), EffectInterruptCast, EffectApplyAura/EffectApplyAreaAura wiring, EffectAddComboPoints, EffectHealMaxHealth, EffectScriptEffect/EffectDummy dispatch
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-06-15
---

# Summary
The implemented surface for this family is faithful in its broad shape: dispels remove auras by
polarity and charge down one at a time; taunt rockets the caster to the top of the creature's threat
list and forces the victim; `spell_threat` flat/multiplier modifiers and the threat-modifying auras
(kind 10 MOD_THREAT, kind 103 MOD_TOTAL_THREAT) apply on the threat generator exactly as
`ThreatCalcHelper::CalcThreat` does; interrupt cancels the victim's pending cast; combo points and the
apply-aura/area-aura wiring match. Findings are all minor and concentrated at the edges: the taunt
threat value is set 1% ABOVE the top instead of EQUAL to it (F1, the one genuine behavioral bug),
`EffectThreat` drops the alive/`CanHaveThreatList` gate (F2), and `EffectHealMaxHealth` bypasses the
heal pipeline so it generates no healing threat and logs the wrong amount (F3). The previously-flagged
dispel-type-mask gap and interrupt-school-lockout gap belong to the batch-2 `spells__SpellEffects_misc`
report and are referenced, not re-counted. No effect-specific tests pin any of this.

# Findings

## F1: Taunt sets the taunter's threat 1% above the top instead of equal to it [severity: minor]
- C++: `SpellEffects.cpp:3432-3438` `EffectTaunt` — `addedThreat = GetHighestThreat() -
  getThreat(m_caster)`, then `addThreatDirectly(m_caster, addedThreat, false)`. The result is that
  the taunter's threat becomes EXACTLY the current highest threat value, then
  `setCurrentVictimByTarget(m_caster)` forces the victim. Equal-threat is intentional: the taunt
  victim is forced by the victim override, not by being strictly highest, so when the taunt's forced
  state lapses the previous top-threat unit (now tied) can reclaim aggro without the taunter having
  been pushed permanently ahead.
- Rust: `crates/world-core/src/world.rs:14712-14723` — inserts `top.max(1.0) * 1.01` for the caster,
  i.e. 1% ABOVE the previous top, and sets `combat[target].target = caster`.
- Difference: the taunter ends up with strictly more threat than the prior aggro holder. Concrete
  case: mob has Tank at 1000 threat, Tank is fighting; an off-tank casts Mocking Blow (taunt). C++:
  off-tank reaches 1000 (tied), forced victim for the taunt duration, after which Tank's 1000 ties and
  the 110%/130% rule keeps Tank as victim (off-tank never exceeds). Rust: off-tank reaches 1010 and
  stays the highest-threat unit after the forced state ends, stealing aggro permanently. Also note
  `top.max(1.0)` invents a 1.0 floor on an empty/zero list that the C++ does not (C++ adds
  `highest - current = 0`, leaving the taunter at 0).
- Suggested fix: set the caster's threat to exactly the current top (`top`, not `top * 1.01`, and no
  1.0 floor); rely on the forced-victim assignment for the aggro swap, matching `addThreatDirectly` +
  `setCurrentVictimByTarget`.
- Resolution: the taunt block now inserts the exact current top (no `* 1.01`, no `.max(1.0)` floor)
  via a new pure `highest_threat` helper (`GetHighestThreat`, 0.0 on an empty list); the forced
  victim assignment is unchanged. `crates/world-core/src/world.rs` taunt block (`land_spell`, the
  `EFFECT_ATTACK_ME` arm) + `highest_threat` free fn. Tests:
  `taunt_sets_the_taunter_to_the_current_top_threat_not_above_it`,
  `taunt_on_an_empty_threat_list_leaves_the_taunter_at_zero`.

## F2: EffectThreat omits the alive and CanHaveThreatList gates [severity: minor]
- C++: `SpellEffects.cpp:3570-3580` `EffectThreat` returns early unless `unitTarget->IsAlive() &&
  m_caster->IsAlive()` AND `unitTarget->CanHaveThreatList()`; only then `AddThreat(m_caster, damage…)`.
- Rust: `crates/world-core/src/world.rs:13901-13914` — rolls the flat value and calls `add_threat`
  unconditionally. `add_threat` (21411) gates on attacker being player-controlled and target being an
  `Entity::Creature`, but never checks that either is alive, and `Entity::Creature` is broader than
  `CanHaveThreatList()` (totems, critters, pets, and no-threat-state NPCs all match the Rust check but
  fail the C++ one — though `CalcThreat` separately zeroes `GetNoThreatState()` mobs).
- Difference: a threat-effect spell landing on a dead/feign creature, or on a totem/critter, adds
  threat in Rust where C++ would not. Effect 63 in the ≤12 set is rare (Mocking Blow line / threat
  riders), so observable impact is small, but the gate is missing.
- Suggested fix: in the THREAT arm, skip when caster or target is dead, and verify the target can hold
  a threat list (exclude totems/critters/no-threat mobs) before calling `add_threat`.
- Resolution: the THREAT arm now gates on `caster_alive` (caster health > 0) and a new
  `can_have_threat_list(target)` helper that returns false for non-creatures, dead creatures
  (health 0), critters, totems (in `totem_slots`), and player-controlled pets/guardians (in
  `pet_owner`/`guardian_owner`) — the `CanHaveThreatList` equivalent, which also covers the
  target-alive requirement. `crates/world-core/src/world.rs` THREAT arm + `can_have_threat_list`
  fn (added above `add_threat`).

## F3: EffectHealMaxHealth bypasses the heal pipeline (no healing threat, wrong heal-log amount) [severity: minor]
- C++: `SpellEffects.cpp:3582-3592` `EffectHealMaxHealth` does `m_healing += GetMaxHealth()` — it
  feeds the accumulated heal through the normal heal-application path (`DealHeal` →
  `HostileRefManager::threatAssist`, overheal capping, the standard SMSG heal log with the EFFECTIVE
  gain).
- Rust: `crates/world-core/src/world.rs:13915-13926` — the HEAL_MAX_HEALTH arm sets health to max
  directly, broadcasts the health update, and emits `spell_heal_log(... max)`. It does NOT call
  `threat_assist` (contrast the normal heal path at `world.rs:14664-14681`, which does), and it logs
  the FULL max-health value as the heal amount regardless of how much was actually missing.
- Difference: Lay on Hands (633, the only ≤12 user) cast on a tank mid-fight generates no healing
  threat in Rust, where C++ draws threat from the tank's foes (`gain × 0.5 × multiplier` split over
  them). Concrete: tank at 4000/5000 HP being attacked; C++ Lay on Hands heals 1000 effective and the
  attacking mobs gain healing threat on the paladin; Rust heals to full and the mobs gain none. The
  heal-log packet also shows 5000 instead of the 1000 actually restored.
- Suggested fix: route HEAL_MAX_HEALTH through the same heal application used by EFFECT_HEAL (cap to
  missing health, log the effective amount, call `threat_assist`), or fold `max_health` into
  `outcome.heal` before the shared heal block runs rather than handling it as a separate world effect.
- Resolution: the separate world-effect arm is removed (HEAL_MAX_HEALTH=67 now sits in the
  "handled elsewhere" no-op arm of `apply_world_effects`); `land_spell` folds the CASTER's max
  health into `outcome.heal` just before the shared heal block, so it flows through overheal
  capping, the heal log, and `threat_assist`. `crates/world-core/src/world.rs` `land_spell`
  (heal-max-health fold + the shared heal block) + new `heal_gain` free fn. Tests:
  `heal_max_health_on_a_hurt_target_restores_only_the_missing_amount`,
  `heal_gain_caps_at_the_missing_health_so_overheal_draws_no_extra_threat`.
- Verified against C++ (binding over the report wording on two points): (1) `Unit::DealHeal` calls
  `SendHealSpellLog(pVictim, …, addhealth, critical)` — the heal log carries the FULL requested
  amount (overheal included), NOT the capped gain, so the log keeps logging `outcome.heal` (the
  report's "log the effective amount" is incorrect; the wrong-amount claim only ever held for
  HEAL_MAX_HEALTH because it bypassed the pipeline entirely). (2) `EffectHealMaxHealth` heals for
  `m_caster->GetMaxHealth()` (the CASTER's max, fed into `m_healing`), not the target's — the fold
  uses the caster's max accordingly. The healing-threat input was additionally corrected to use the
  effective `gain` (`Spell.cpp:1253 threatAssist(…, float(gain) * 0.5f * …)`) for ALL heals, not
  just HEAL_MAX_HEALTH — the prior code passed the full requested amount to `threat_assist`.

## F4: EffectDispelMechanic matches only the spell-wide Mechanic, never EffectMechanic [severity: major] [reachability: Escape Artist, 2149 characters]
- C++: `Spell::EffectDispelMechanic` (src/game/Spells/SpellEffects.cpp:2502-2522) selects holders with
  `iter->second->HasMechanic(mechanic)`. `SpellAuraHolder::HasMechanic`
  (src/game/Spells/SpellAuras.cpp:5788-5797) returns true for `m_spellProto->Mechanic == mechanic`
  **or** `m_spellProto->EffectMechanic[i] == mechanic` on any applied aura slot.
- Rust: crates/world-core/src/world.rs:24281 `MapState::dispel_mechanic` filters with
  `.is_some_and(|spell| spell.mechanic == mechanic)` — the per-effect half is absent, although
  `SpellTemplate::effect_mechanic` exists (crates/world-core/src/spells.rs:311) and is loaded
  (spells.rs:1483) and is already used for the immunity path (world/spell_math.rs:544-548).
- Difference: the snare and root mechanics are carried almost entirely per-effect in 1.12. Measured in
  `vanilla.spell_template`: mechanic 11 (snare) appears spell-wide on 64 spells but effect-only on 98,
  including Frostbolt (116), Cone of Cold (120), Hamstring (1715), Wing Clip (2974) and every
  `Chilled` proc; mechanic 7 (root) is 75 spell-wide vs 9 effect-only. Escape Artist (20589, gnome
  racial, misc 7 and 11, held by 2149 of 21811 live characters) therefore fails against exactly the
  snares it exists to break. Tremor Totem Effect (8146) and Undo Crowd Control (22890/22891) are
  affected the same way.
- Suggested fix: extend the `dispel_mechanic` filter to `spell.mechanic == mechanic ||
  spell.effect_mechanic.iter().any(|&m| m == mechanic)`, matching `HasMechanic`. (Upstream additionally
  requires the slot's aura to be applied; the port's aura book only holds applied auras, so the simple
  `any` is equivalent here.)
```
- Resolution: FIXED — `SpellAuraHolder::HasMechanic` (`SpellAuras.cpp:5788-5797`) returns
  `m_spellProto->Mechanic == mechanic` OR `m_spellProto->EffectMechanic[i] == mechanic` on any
  applied slot; the port matched only the spell-wide field. `world.rs:24988` now filters on
  `spell.mechanic == mechanic || spell.effect_mechanic.contains(&mechanic)`.
  Measured reach: 2,149 characters (Escape Artist vs every per-effect snare) — the highest
  reach-per-line item in the tier. Pinned by
  `mechanic_dispel_matches_the_per_effect_mechanic_not_just_the_spell_wide_one`, seen RED
  ("still held: [1715]").
- Left alone deliberately: the pre-existing `if mechanic == 0 { return; }` guard has no upstream
  counterpart (`HasMechanic(0)` would match every `Mechanic == 0` spell). Out of scope and strictly
  safer than upstream; recorded rather than silently changed.
- Bot note: bots run Tremor Totem, whose 8146 effect is a mechanic dispel — it now actually breaks
  per-effect fears and sleeps instead of silently doing nothing. `dispel_mechanic` has no positivity
  filter, and neither does upstream's `HasMechanic`, so a beneficial aura whose effect carries the
  dispelled mechanic is stripped too. Bug-for-bug.
- Resolution: not an upstream bug. vMaNGOS `EffectDispelMechanic` removes every holder with the
  mechanic just the same, with no positivity filter, so the port keeps it. No UPSTREAM_BUGS entry.

# Acknowledged divergences
- KNOWN "dispels … removes auras by positivity": confirmed. `dispel()`
  (`world.rs:14234-14248`) filters by `is_positive() == hostile_to_target` and charges one at a time;
  faithful to the polarity core of `EffectDispel`/`ProcessDispelList`. The dispel-type-mask gap is a
  pre-existing finding (see Ledger & tag discrepancies, not re-counted here).
- KNOWN "taunt (effect 103 → top threat + forced victim)": present at `world.rs:14708-14724` (modulo
  the F1 value bug). The handler keys on `spell.effect.contains(&103)` and only acts on creatures.
- KNOWN "spell_threat flat/multiplier modifiers": `apply_spell_threat`
  (`world.rs:21460-21484`) applies `flat + damage × (multiplier − 1)` plus `SPELLMOD_THREAT`,
  matching `GetSpellThreatModPercent`/`GetSpellThreatMultiplier`. Verified the 1:1 base was already
  added by `apply_damage` (the comment is correct), so only the delta is added here — no double-count.
- KNOWN "interrupt-cast (M4.i note)": `world.rs:13891-13897` cancels the victim's pending cast
  (`pending_casts.remove`). The school-lockout refinement is explicitly deferred and is the batch-2
  F3 (referenced below).
- Threat-modifying auras (kind 10 MOD_THREAT school-masked, kind 103 MOD_TOTAL_THREAT) are applied on
  the threat GENERATOR (`attacker`) inside `add_threat` (`world.rs:21423-21430`), which matches
  `ThreatCalcHelper::CalcThreat` calling `ApplyTotalThreatModifier` on `hatedUnit` (the
  threat-generating unit, per the `addThreat`→`CalcThreat(victim, iOwner, …)` callsite). The additive
  percent-sum vs C++'s `(1+pct/100)` product is a documented idiom; for the ≤12 single-aura cases the
  results are identical. There is no separate `EffectModThreat` handler in either tree — the slice's
  "EffectModThreat" is this aura path, and it is faithful.
- EffectApplyAura / EffectApplyAreaAura wiring: both reduce to CreateAura + AddAura in C++
  (`SpellEffects.cpp:1749-1750`, `2342-2343`); Rust routes both through `apply_spell_auras`
  (`world.rs:14269+`). The area-aura target set is gathered upstream by `spell_area_targets`; party
  scoping is the documented "self-only until groups" translation (M4I row 35). Faithful.
- EffectAddComboPoints: `spells.rs:1142-1146` accumulates and `world.rs:14858-14869` stores
  `(target, points).min(5)` on the caster, swapping the set on target change. Matches
  `Player::AddComboPoints(unitTarget, damage)` semantics; the caster-is-player constraint is implicit
  (only player sessions receive `combo_update`). Faithful for the ≤12 rogue/druid builders.
- EffectApplyAura's ghost/death gate (`SpellEffects.cpp:1740-1742`) is handled at a higher layer in
  Rust (offensive casts resolve on living targets; player-loading ghost auras are a load-time concern
  the map task does not exercise here). Not a divergence for the in-scope cast path.

# Deferred (tracked)
- EffectDispelMechanic (108): M4I_AUDIT.md row 108 marks it "◌-log until mechanics are tagged on
  auras" — auras don't yet carry a mechanic field, so no mechanic-keyed removal. Tracked, not a
  finding.
- Interrupt school-lockout (`LockOutSpells` in `EffectInterruptCast`): deferred per the M4.i note and
  already filed as batch-2 F3 (`spells__SpellEffects_misc`).

# Ledger & tag discrepancies
- EffectDispel ignores the dispel-type mask: ALREADY FILED as F2 in
  `reports/parity/spells__SpellEffects_misc.md` (`world.rs` `dispel()`, `let _ = dispel_type`).
  Re-confirmed still present at `world.rs:14234-14236`: `dispel_type` is discarded and candidates are
  filtered by polarity only. The per-aura `Dispel` type needed to build the mask
  (`GetDispellMask`/`IsDispellableByMask`, `SpellMgr.h:1508` / `SpellAuras.cpp:5810`) is NOT stored on
  `ActiveAura` (`auras.rs:84-103` has no dispel field), so a fix requires adding it. NOT re-counted
  here — pointer only.
- EffectInterruptCast school-lockout absent: filed as batch-2 F3; pointer only.
- The threat-effect arm is tagged `upstream: Spell::EffectThreat`; the dummy/script dispatch arms cite
  the right handlers. No mis-tags found in this slice. (Contrast batch-2 F1's SKILL mis-tag, which is
  outside this slice.)

# Out of scope
None encountered. (Eluna/PlayerBot/SOAP/AHBot/anticheat do not appear in this effect family.)

# Coverage
- C++ symbols in slice: EffectDispel, EffectDispelMechanic, ProcessDispelList/EvaluateResultLists,
  EffectThreat, EffectTaunt, EffectInterruptCast, EffectApplyAura, EffectApplyAreaAura,
  EffectAddComboPoints, EffectHealMaxHealth, EffectScriptEffect/EffectDummy dispatch (11 + 2 helpers).
  Mapped via behavior to `world.rs` (`apply_world_effects` dispatch, `dispel`, `add_threat`,
  `apply_spell_threat`, the taunt block, the HEAL_MAX arm, `apply_spell_auras`) and `spells.rs`
  (combo accumulation, threat-mod table). No effect-handler carried a literal `upstream:` tag bearing
  the C++ symbol name (the dispatch is grouped under one `// upstream: the corresponding
  Spell::Effect* handlers` comment at `world.rs:13806`); mapping was by behavior + inline per-arm
  comments. Missing: none of the in-scope handlers are absent; EffectDispelMechanic is the only
  effect deliberately log-only (deferred).
- Constants verified against CPP_ROOT: effect ids DISPEL=38, THREAT=63, HEAL_MAX_HEALTH=67,
  INTERRUPT_CAST=68, ADD_COMBO_POINTS=80, ATTACK_ME/taunt=103, DISPEL_MECHANIC=108 — all match
  `SpellEffects.cpp:64-180` dispatch table. Aura kinds MOD_THREAT=10, MOD_TOTAL_THREAT=103 match
  `world.rs:21413-21414`. `GetDispellMask` = `(1 << dispel)` / DISPEL_ALL exception
  (`SpellMgr.h:1508`); `IsDispellableByMask` adds the DISPEL_MAGIC friendly-polarity carve-out
  (`SpellAuras.cpp:5810`) — neither value-mismatch nor wrong-tag; the gap is the discarded type, not a
  bad constant.
- Delegated (wow_srp/gtker): none — no wire layout in this slice (the SMSG_SPELLDISPELLOG /
  SMSG_DISPEL_FAILED packets from `EvaluateResultLists` are NOT emitted by the Rust dispel, which
  removes auras silently; this is a known/acceptable simplification of the dispel log, not a migrated
  opcode, so no golden test is owed).
- Tests run: `cargo nextest run -p world-core dispel taunt threat` → 0 tests matched (no
  effect-specific tests exist for dispel/taunt/threat in world-core). No coverage pins F1–F3 or the
  referenced batch-2 findings.

```markdown
