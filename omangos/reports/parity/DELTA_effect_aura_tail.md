---
area: game/Spells (SpellEffects.cpp + SpellAuras.cpp) — effect/aura tail R7
slice: effects 103/45/43/79/108/111/115/92/97/73/104/105/75 + auras 176/177
cpp_root: ../mangos-classic/src
baseline: commits 4f5440bc / d1e49fa5 / 52d6c355
checked: 2026-06-25
status: FIXED (F1 resolved and re-verified 2026-08-03 — the spell reputation arm carries MOD_REPUTATION_GAIN; F2 resolved earlier)
---

# Summary
The tail is overwhelmingly faithful. The meatiest item — SPIRIT_OF_REDEMPTION (176) —
is a correct end-to-end port: lethal-blow interception (talent dummy 20711, pin to 1 HP,
RemoveAllAurasOnDeath, cast 27827), the shapeshift form-32 boost chain casting 27792+27795,
the aura-176 immunity/full-mana/stand state, and the die-at-aura-end 27965 suicide all match
`Unit::DealDamage` + `Aura::HandleSpiritOfRedemption` + `HandleShapeshiftBoosts`. Effect value
sources were re-checked against Spell.dbc rows in `vanilla.spell_template`: every reputation/honor/
durability/dispel spell in the slice carries `die_sides=1`, so the Rust `effect_value`/`effect_count`
roll reproduces the reference `m_currentBasePoints`/`damage` exactly, and faction/mechanic/slot ids
are read from the correct `EffectMiscValue` field. Two real divergences surfaced: (F1) the
SPELL_EFFECT_REPUTATION path omits the SPELL_AURA_MOD_REPUTATION_GAIN (156) bonus that the reference
applies to *all* reputation sources (Human Diplomacy +10%), and (F2) negative durability values
(= repair-to-full in C++) are floored to a no-op. Everything else is faithful or cosmetic.

# Findings

## F1: SPELL_EFFECT_REPUTATION drops the MOD_REPUTATION_GAIN aura bonus [severity: minor]
- C++: Entities/Player.cpp:6366 (`Player::CalculateReputationGain`) — for *every* source
  (including REPUTATION_SOURCE_SPELL) `percent += GetTotalAuraModifier(SPELL_AURA_MOD_REPUTATION_GAIN)`,
  signed by the rep sign, before the faction `spell_rate` multiply. Only the faction-specific aura
  190 is kill-only. SpellEffects.cpp:4932 routes the spell grant through this function.
- Rust: crates/world-core/src/world.rs:35349 — the REPUTATION arm computes
  `spell_reputation_gain(delta, spell_rate)` (world.rs:79928), which applies only the per-faction
  `spell_rate`. The 156 aura percent is applied on the kill (world.rs:59048) and quest
  (world.rs:66813) paths via `reputation_gain_aura_pct`, but the spell path never calls it, and
  `modify_reputation` (world.rs:58568) is the raw `ModifyReputation` (spillover + set).
- Difference: a Human (Diplomacy, aura 156 = +10%) gaining reputation from an effect-103 spell/item
  (e.g. the AB/WSG mark turn-ins, holiday rep tokens, AQ war-effort scrolls) gets the base standing
  in Rust vs +10% in the reference. Concrete: spell 23523 (faction 890, base 34) on a Diplomacy human
  → C++ 34*1.10 = 37, Rust 34.
- Suggested fix: thread `reputation_gain_aura_pct(target, faction, false)` into the spell arm and
  fold it into the delta before `spell_rate`, mirroring the quest path.
- Resolution: the SPELL_EFFECT_REPUTATION arm applied only the per-faction `spell_rate`, dropping SPELL_AURA_MOD_REPUTATION_GAIN. The arm in `apply_world_effects` (`crates/world-core/src/world.rs`) now reads `let rep_mod = self.sim.aura.reputation_gain_aura_pct(target, faction, false);` and passes it into `spell_reputation_gain(delta, rate.reputation.gain, spell_rate, rep_mod)`; `spell_reputation_gain` in `crates/world-core/src/world/reputation_state.rs` computes `rep x source_rate x gain_rate x reputation_aura_factor(rep, rep_mod)` with `reputation_aura_factor = 1 + (rep > 0 ? rep_mod : -rep_mod) / 100` and returns 0 when `source_rate <= 0.0`. That is `Player::CalculateReputationGain` for REPUTATION_SOURCE_SPELL term for term - `percent = 100 + (rep > 0 ? repMod : -repMod)`, `percent *= repRate`, `if (repRate <= 0.0f) return 0`, with no level taper (creatureOrQuestLevel 0) and no faction-specific kill aura (Player.cpp:6366-6440, re-read 2026-08-03). Pinned by `per_faction_rate_scales_the_gain_on_top_of_the_global_rate`, which carries the report's own Diplomacy case as `assert_eq!(spell_reputation_gain(100, 1.0, 1.0, 10.0), 110)`, and `a_zero_per_faction_rate_disables_the_gain` (`cargo nextest run -p world-core -E 'test(/per_faction_rate_scales_the_gain_on_top_of_the_global_rate/) + test(/a_zero_per_faction_rate_disables_the_gain/)'` green 2026-08-03).

## F2: negative durability (= repair) values no-op instead of repairing [severity: trivial]
- C++: SpellEffects.cpp:5218 `EffectDurabilityDamage` / :5245 `EffectDurabilityDamagePCT` pass the
  signed `damage` straight to `Player::DurabilityPointsLoss(All)` (Player.cpp:4652), where
  `pNewDurability = pOldDurability - points` clamps up to `pMaxDurability` — so a negative `points`
  *repairs* the item(s) to full. The flat-damage path has no `damage <= 0` guard.
- Rust: world.rs:35379/35392 roll the value through `spells::effect_count` (spells.rs:1934), which
  floors negatives to 0; `effect_durability_damage`/`_pct` (world.rs:36314/36333) then short-circuit
  on `points == 0`/`pct == 0`. Both take `u32`, so a repair value can never be represented.
- Difference: the three negative-base effect-111 spells — 5978 "rf", 22068 "rfo" (GM repair test
  spells, misc -2 = all items) and 23438 "Corrupt Weapon" (misc 17, ranged) — fully repair gear in
  the reference and do nothing in Rust. Not player-reachable in normal play (GM/unused spells).
- Suggested fix: roll these via signed `effect_value_at` and let the loss helpers take `i32`,
  handling the negative (repair-clamp-to-max) branch. Low priority given reachability.
- Resolution: FIXED (2026-08-02), exactly as the suggested fix directs, in
  `crates/world-core/src/world.rs`.
  - `world.rs:603` new `durability_after_points(old, max, points: i32)` — `old - points` clamped
    into `0..=max` at BOTH ends, the whole of `Player::DurabilityPointsLoss`'s arithmetic.
  - `world.rs:24094` (the `DURABILITY_DAMAGE` arm) rolls `spells::effect_value_at` instead of
    `spells::effect_count`, which floored the negative to `0` and dropped the effect silently.
  - `world.rs:14485`/`:14512` `durability_points_loss_all` / `_slot` take `i32`, and their
    `item.durability > 0` filter is GONE: upstream has no such guard, and it was the second reason
    a broken item could never be repaired. `item.max_durability > 0` stays (with a zero max the
    reference's clamp pins the result at 0 anyway). Publishing is now gated on the value actually
    moving, which is upstream's `if (pOldDurability != pNewDurability)` and also stops the
    ordinary damage path re-sending an unchanged 0.
  - Measured: effect 111 is `SPELL_EFFECT_DURABILITY_DAMAGE` and 115 is `..._PCT`
    (`SpellEffectDefines.h:137/:141`), and the live DB confirms the three carriers and their signs
    (`5978 effect2=111 basepoints2=-50001 misc2=-2`, `22068 effect2=111 basepoints2=-5001 misc2=-2`,
    `23438 effect1=111 basepoints1=-50001 misc1=17`). Zero rows carry a negative base on the PCT
    effect, so the untouched percentage path is unreachable in the negative — see the suspected
    upstream bug below.
  - Test: `world.rs:66726` `a_negative_durability_hit_repairs_the_item_to_full`.
  - Red transcript (against the tree as it stood — negatives floored, no upper clamp):
    ```
    $ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(a_negative_durability_hit_repairs)'
        thread 'world::tests::a_negative_durability_hit_repairs_the_item_to_full'
        panicked at crates/world-core/src/world.rs:66714:9:
        assertion `left == right` failed
          left: 10
         right: 120
         Summary 1 test run: 0 passed, 1 failed, 1276 skipped
    ```
    Green after the fix; `1262 tests run: 1262 passed` for the crate.
- Suspected upstream bug (NOT replicated, zero live carriers): `EffectDurabilityDamagePCT`
  (SpellEffects.cpp:5244-5268) guards `damage <= 0` only on its per-slot arm — the `slot < 0` arm
  returns before the guard, so a negative percent reaches `DurabilityLoss`, where
  `uint32(pMaxDurability * percent)` casts a negative double to `uint32`. That is undefined
  behaviour in C++ (on x86 it lands on `0x8000_0000`, which then re-reads as a large negative
  `int32` inside `DurabilityPointsLoss`). No `spell_template` row carries a negative base on effect
  115, so the port keeps its `pct == 0` reject and stays unsigned there rather than porting UB.
- Resolution: not replicated, no code change. `effect_durability_damage_pct` takes the percent from
  `spells::effect_count`, which floors a negative value at 0, and rejects 0 before either arm, so a
  negative percent docks nothing on both the all-items and the per-slot path. Upstream bug filed in
  `docs/porting/UPSTREAM_BUGS.md` (A negative durability percent skips its guard on the all-items
  path).

# Acknowledged divergences (verified faithful or cosmetic-only)
- AURA 176 SPIRIT_OF_REDEMPTION — full chain verified faithful (world.rs:49874 interception,
  50047 `enter_spirit_of_redemption`, 70813 form-32 boost casting 27792+27795, 50072
  `handle_spirit_of_redemption`). Two cosmetic gaps vs `HandleSpiritOfRedemption`: it does not
  `InterruptNonMeleeSpells` on apply (priest mid-cast), and the form skips display id 16031 (spirit
  healer model; `handle_shapeshift` default arm gives 0). The 5-sec window is data-driven by 27795's
  durationindex 21 — read from the same SpellDuration.dbc as the reference, so identical.
- AURA 177 AOE_CHARM (world.rs:70352) — charm via `take_charm_of`, self-charm guard
  (world.rs:51680 mirrors `GetCasterGuid()==target`), uncharm on remove. The `advertised=false`
  co-existence-with-other-charms nuance of `HandleAoECharm` is not modeled (both charm kinds route
  through `take_charm_of` identically); irrelevant for the three users (boss MC: 26740/28225/28410).
- DISPEL_MECHANIC (108, world.rs:36195) — mechanic from misc, count `effect_count.max(1)` matches
  `damage` defaulting to 1, removes matching-mechanic auras. `ProcessDispelList`'s miss_chance is 0
  unless the aura caster has SPELLMOD_RESIST_DISPEL_CHANCE (not modeled — niche) and SMSG_SPELLDISPELLOG
  is not sent (cosmetic combat-log line). Faithful in the common case.
- ADD_HONOR (45, world.rs:36221) — `damage` from `effect_value_at`, player-only, AddHonorCP. Faithful.
  Nit: passes `dishonorable = (amount < 0)` where C++ always passes HONORABLE; unreachable (all honor
  spells have positive base).
- ADD_FARSIGHT (43, world.rs:40337) — FARSIGHT_FOCUS dynobject radius 0, camera SetView, dest fallback
  to caster. Faithful; adds a sensible "no duration → don't bind" guard (the reference passes m_duration
  through, but a 0 here would leak the focus).
- SANCTUARY (79, world.rs:36299) — `combat_stop` + rogue-Vanish (`SPELLFAMILY_ROGUE` flag 0x800) root
  clear on the caster. Faithful; omits the cosmetic `SetCannotBeDetectedTimer(1000)` the reference
  itself flags "what is this for?".
- ENCHANT_HELD_ITEM (92, world.rs:36355) — equipped main-hand temp enchant. Faithful.
- SUMMON_CRITTER (97, world.rs:44435) — entry from misc, toggle-off on same entry, despawn-old,
  template-level companion. Faithful (summons at caster, not the dest point — minor positional).
- SUMMON_POSSESSED (73, world.rs:44492) — entry from misc, dest, caster-level, possess via
  `take_charm_of(possess=true)`. Faithful.
- SUMMON_OBJECT_SLOT1/2 (104/105, world.rs:44529) — per-slot GO bookkeeping, despawns the prior
  occupant. Faithful (summons at caster rather than dest/GetClosePoint — minor positional).
- HEAL_MECHANICAL (75) — folds into `outcome.heal` like a plain heal (spells.rs:1776); 1 spell,
  mechanical restriction via target_creature_type. Faithful.
- REPUTATION value source — `effect_value_at` reproduces `m_currentBasePoints` exactly for every
  effect-103 spell (all `die_sides=1`, `ppl=0`, `combo=0`); faction id read from misc. Only the
  156-aura bonus (F1) is missing.

# Deferred (tracked)
None in scope for this slice.

# Ledger & tag discrepancies
- world.rs:131 comment says the SoR form spell "shapeshift (form 32) links in the aura-176 holder
  27795"; verified correct against `HandleShapeshiftBoosts` (SpellAuras.cpp:4270, spellId1=27792,
  spellId2=27795). Tags accurate.
- All constants spot-checked against the reference: effect table ids 103/45/43/79/108/111/115/92/97/
  73/104-107/75 (SpellEffects.cpp:104-176), aura 176/177 (SpellAuras.cpp:237-238), SoR talent dummy
  20711, form/suicide 27827/27795/27965, FORM_SPIRITOFREDEMPTION=0x20. No mismatches.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP symbols in this slice).

# Coverage
- C++ symbols in slice: 14 effect handlers + 2 aura handlers = 16; mapped via tags/ids: 16; missing: 0.
- Value sources cross-checked against `vanilla.spell_template` (Spell.dbc): effects 103/45/108/111/115
  all `die_sides=1` so the rolled value == reference base points; faction/mechanic/slot from misc.
- Delegated (wow_srp/gtker): none in this slice.
- Tests run: none executed (read-only audit). Existing offline tests cover heal_mechanical fold
  (spells.rs:2988) and reputation-loss sign preservation (spells.rs:3003).
