---
area: spells
slice: spells__Spell_cast_pipeline (Spell::cast, handle_immediate/handle_delayed, _handle_immediate_phase/_handle_finish_phase, DoAllEffectOnTarget, DoSpellHitOnUnit, target-list hand-off, SendSpellGo/SendSpellStart body, per-target miss/immune/resist aggregation, finish)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (deep-check majors batch 1, 2026-10-20)
checked: 2026-06-15
fixed: 2026-08-01
rechecked: 2026-08-01 (cast_state.rs + world.rs + combat_wire.rs pass: F7's deletion and F6's
  shared avoider block landed as one edit)
---

# Summary
The cast pipeline's happy path is faithful. The Rust port's `execute_cast`/`apply_landings`/
`land_spell` family mirrors C++ `Spell::cast` → `handle_immediate`/`handle_delayed` →
`DoAllEffectOnTarget` for the ≤12-content scope: ordering (reagents → power → CAST_RESULT → SPELL_GO
→ effects), the triggered-cast CAST_RESULT/SPELL_GO suppression, the projectile travel timetable,
crit/coeff/spellmod math, and the once-per-cast HandleThreatSpells are all present. The SMSG_SPELL_GO
and SMSG_SPELL_START bodies are delegated to the gtker typed crate, whose wire layout matches the C++
`SendSpellGo`/`WriteSpellGoTargets`/`SendSpellStart` byte-for-byte (verified field-by-field), and the
hand-rolled SMSG_CAST_RESULT ok/fail bodies match `Spell::SendCastResult`. The divergences are all in
the per-target *aggregation* the KNOWN note asked me to scrutinise: spell immunity is modeled at the
damage chokepoint rather than as a SPELL_MISS_IMMUNE outcome (so an immune target is reported as a hit
plus a damage-log line for damage never dealt), an all-avoided AoE collapses to a single miss entry,
and two `finish()` side-effects (DISCOUNT_POWER_ON_MISS refund, CANCELS_AUTO_ATTACK_COMBAT stop) are
absent. None are wire-fatal for single-target ≤12 content. One spell-reflect wire limitation in the
typed `SpellMiss` struct is latent (reflect is not rolled by the port). The stealth-break tag points
at a constant name that does not exist in this upstream tree, though its value is the correct bit.

**2026-08-01, second pass.** F2 is now FIXED: the zero-hit branch routes through a new
`finish_all_missed_cast` that writes the whole miss list to both packets and fans the per-avoider
side effects out over all of them. F5 is **REFUTED** — `IsNeedSendToClient()` is unconditionally
true for a non-triggered cast, and `begin_cast` only ever runs non-triggered casts, so the missing
gate is a no-op. Two new findings fall out of the F2 work: F6 (the *partially*-avoided path gives
avoiders no engagement and no DEAL/TAKE procs) and F7 (the one-guid avoided-cast finish in `world.rs`
forges a CAST_RESULT for triggered casts and engages friendly targets). Note also that the earlier
"reflect is not rolled by the port" claim above is **wrong** — see `spells__Spell_go_visual#F3`.

# Findings

## F1: immune target reported as a hit (no SPELL_MISS_IMMUNE), damage log shows phantom damage [severity: major]
- C++: src/game/Spells/Spell.cpp:1366-1391 (`DoSpellHitOnUnit`) + 3982-3992 (`WriteSpellGoTargets`)
  — a traveling spell rechecks per-effect immunity; a fully-immune target gets
  `Unit::SendSpellMiss(..., SPELL_MISS_IMMUNE)`, `ResetEffectDamageAndHeal()` and an early return, so
  no damage/heal log is sent and no effect lands. In `WriteSpellGoTargets`, a target with
  `effectHitMask == 0 && effectMask != 0` is rewritten to `SPELL_MISS_IMMUNE2` and counted in the
  SPELL_GO **miss** list, never the hit list.
- Rust: crates/world-core/src/world.rs:14868-14901 (`land_spell`). Immunity is only consulted at the
  damage chokepoint: lines 14868-14872 build and `broadcast_near` a full SMSG_SPELLNONMELEEDAMAGELOG
  with the pre-immunity damage, and only *then* (14874) does `school_immune` gate the actual
  `apply_damage`. The hit/miss split in `execute_cast` (world.rs:15022-15027) is driven solely by
  `spell_hit_result`, which never tests immunity, so an immune target lands in `hit_targets` and rides
  the SPELL_GO **hit** list.
- Difference: cast e.g. a Fire-school nuke at a target under a Fire school-immunity aura (Fire Ward
  style). C++: target appears in the SPELL_GO miss list as IMMUNE2, client shows "Immune", no damage
  number. Rust: target appears in the hit list, the client receives a yellow damage number equal to
  the rolled+bonused damage, then no health change is applied (the log lies). Aura-only immune spells
  (e.g. a stun on a stun-immune target) also still "land" with no miss feedback.
- Suggested fix: fold an immunity check into `spell_hit_result` (or a pre-land pass) so an immune
  target is classified `SpellMissInfo::Immune` and routed through the miss aggregation; move the
  `school_immune` test ahead of building the damage log so no phantom log is broadcast.
- Resolution: both halves closed, exactly as suggested — by `f8898729`, landed the same day this
  report was written, so the finding describes the pre-commit tree. Re-verified 2026-08-02: the
  hit/miss classification lives in the pure `spell_immunity_verdict`
  (`crates/world-core/src/world/spell_math.rs:1263-1302`), which returns
  `Some(SpellMissInfo::Immune2)` for an immunity that rejects the spell outright, so the target
  rides the SPELL_GO **miss** list; and `land_spell` tests
  `self.sim.aura.damage_immune_mask(target, 1 << spell.school)`
  (`crates/world-core/src/world.rs:26025`) BEFORE building `SMSG_SPELLNONMELEEDAMAGELOG`, so no
  phantom log is broadcast. Pinned by `world::spell_math::tests` at `spell_math.rs:1392`, `:1431`,
  `:1440`, `:1481`. Full write-up and the measured reachability numbers: the section below.
- Reopened: DEEP_W0b 2026-10-19 — When a projectile lands, Rust never re-checks school or spell immunity and never sends SPELL_MISS_IMMUNE. The damage half is silently swallowed: damage_immune_mask at world.rs:37712 skips the hit and sends no log at all. The aura half is not blocked for a player target. land_spell checks only creature_immunities (players return false at world.rs:85828) and the per-effect mechanic, effect and state immunity masks. apply_spell_auras has no school-immunity check. So a Frostbolt in flight when the target Ice Blocks or Divine Shields still applies its Chilled slow, and the client never sees 'Immune'. Proof: `reports/parity/deep_proofs/w0/spells__Spell_cast_pipeline_F1.patch` (RED at HEAD 193e0a0c, GREEN under the fix sketch).

### Resolution (F1) — 2026-08-01: the divergence was already closed; this pass pins it with a test

Re-verified against today's tree before touching anything: **both halves of F1 were already fixed**,
by `f8898729 fix(spells): classify a school-immune spell target as IMMUNE2 in the miss list` — landed
2026-06-15, the same day the report was written, so the finding describes the pre-commit tree.

- The hit/miss split: `spell_hit_result` returns `SpellMissInfo::Immune2` for a school-immune target
  (the arm `f8898729` added), so it rides the SPELL_GO **miss** list, never the hit list.
- The phantom damage log: `land_spell` now tests `damage_immune_mask` **before** building
  SMSG_SPELLNONMELEEDAMAGELOG and skips the whole block when immune —
  `crates/world-core/src/world.rs:25036-25090`.

Reachability, measured against the live DB as instructed (not estimated):

```
$ PGPASSWORD=… psql -X -q -h 127.0.0.1 -U mangos -d mangos -c "select …"
 school_immunity_39   |    67     -- spells granting SPELL_AURA_SCHOOL_IMMUNITY
 damage_immunity_40   |    16
 dispel_immunity_41   |    28
 mechanic_immunity_77 |    72
```
The 67 school-immunity carriers include Divine Protection (498/5573, level 6), Divine Shield
(642/1020), Blessing of Protection (1022/5599), Banish (710), Anti-Magic Shield (7121) and the
Quick Flame/Frost Ward pair (4979/4980) — squarely inside ≤12 content on the paladin side.

`Resolution:` the pre-roll immunity gate (dispel 41 / spell-wide mechanic 77 / school 39, with the
`SPELL_ATTR_NO_IMMUNITIES` carve-out) is extracted **behaviour-unchanged** out of `spell_hit_result`
into the pure, testable `spell_immunity_verdict`, so the classification is now pinned by a unit test
rather than only by inspection.
- `crates/world-core/src/world/spell_math.rs:1160-1213` — new `spell_immunity_verdict`
  (`Some(Immune2)` = miss list, `Some(None)` = unavoidable hit, `None` = roll the dice).
- `crates/world-core/src/world.rs:28634-28650` — `spell_hit_result` now defers to it.
- `crates/world-core/src/world/spell_math.rs:1280-1355` — tests
  `a_school_immune_target_is_classified_immune2_not_a_hit` and
  `dispel_and_mechanic_immunity_reject_before_any_roll`.

RED (test written first, run with the school-immunity arm removed from the verdict — i.e. the
pre-`f8898729` behaviour the finding describes):

```
running 3 tests
test world::spell_math::tests::a_school_immune_target_is_classified_immune2_not_a_hit ... FAILED

---- world::spell_math::tests::a_school_immune_target_is_classified_immune2_not_a_hit stdout ----
thread '…' panicked at crates/world-core/src/world/spell_math.rs:1295:9:
assertion `left == right` failed: a Fire-immune target must ride the SPELL_GO miss list as IMMUNE2
  left: None
- Resolution: DEEP fix 2026-10-20 (fix/deep-maj-b1-delta-combat @bfe4614a7, merged to main): traveling_spell_may_land ports DoSpellHitOnUnit's traveling arms. Immunity recheck: notImmunedMask, damage immunity, spell/creature immunity → SPELL_MISS_IMMUNE. Relations recheck: an invisible explicit target is dropped silently, and a target that can no longer be attacked refuses a negative spell with IMMUNE. Test: world-core world::tests::{a_projectile_landing_on_a_target_that_turned_immune_mid_flight_is_immune, a_negative_projectile_reaching_a_unit_no_longer_attackable_is_refused} (RED before, GREEN after).
 right: Some(Immune2)
```

GREEN (arm restored):

```
running 4 tests
test world::spell_math::tests::a_school_immune_target_is_classified_immune2_not_a_hit ... ok
test world::spell_math::tests::dispel_and_mechanic_immunity_reject_before_any_roll ... ok
test result: ok. 4 passed; 0 failed
```

**Residual sub-case, not closed (narrower than the finding).** `DoSpellHitOnUnit`'s
`traveling && !HasAttribute(SPELL_ATTR_NO_IMMUNITIES)` block (Spell.cpp:1373-1391) re-checks
immunity *on impact* and answers with `Unit::SendSpellMiss(..., SPELL_MISS_IMMUNE)` — an
SMSG_SPELLLOGMISS (Unit.cpp:5968). The port's `land_spell` does re-check
(`creature_immune_to_spell`, `spell_effect_immunity_mask`) and correctly lands nothing, but returns
silently instead of sending that miss packet, and it cannot be added there unconditionally: for a
NON-traveling spell upstream sends no SMSG_SPELLLOGMISS (the SPELL_GO IMMUNE2 rewrite covers it),
and `land_spell` is shared by both paths. Reaching it needs a target that acquires immunity during a
projectile's flight. Filed as a follow-up rather than fixed here; the finding's stated Difference and
Suggested fix are both fully closed.

## F2: all-avoided AoE collapses the SPELL_GO miss list / miss log to one entry [severity: minor]
- C++: src/game/Spells/Spell.cpp:3963-4036 (`WriteSpellGoTargets`) writes *every* `m_UniqueTargetInfo`
  entry: each hit guid in the hit array and each miss as guid+missCondition(+reflectResult) in the
  miss array. An AoE that every target avoids still lists all avoiders.
- Rust: crates/world-core/src/world.rs:15028-15034 — when `hit_targets.is_empty() && !missed.is_empty()`
  the port takes `finish_missed_cast` with `missed.first()`'s miss only; `finish_missed_cast`
  (world.rs:16320-16331) emits `spell_go_miss`, a SPELL_GO with exactly one miss entry for the primary
  `target`, and a one-entry SMSG_SPELLLOGMISS. The other avoiders are dropped from both packets (their
  reactives/procs at 16342-16361 only fire for the single primary target).
- Difference: a fully-resisted multi-target cast (rare in ≤12 content) under-reports the miss list to
  observers and skips the secondary avoiders' avoidance procs/reactives. The partial-avoid path
  (`execute_cast` 15086-15105) handles the full miss list correctly; only the *zero-hit* branch is lossy.
- Suggested fix: in the zero-hit branch, emit `spell_go_multi(.., &[], &missed, ..)` and the full
  SMSG_SPELLLOGMISS over `missed`, and run the avoider proc/reactive loop over all of `missed`, rather
  than funnelling through the single-target `finish_missed_cast`.

Verified against the oracle before fixing. `WriteSpellGoTargets` (Spell.cpp:4022-4035) walks
`m_UniqueTargetInfo` a second time and writes `targetGUID + uint8(missCondition)` for **every**
entry whose `missCondition != SPELL_MISS_NONE`, capped at 255 — there is no "primary only" arm. The
per-avoided-target side effects are `DoAllEffectOnTarget`'s (Spell.cpp:1215-1230 + 1327-1335):
`CasterHitTargetWithSpell` for each avoided target, then the proc system.

- Resolution: FIXED 2026-08-01 — the zero-hit branch no longer funnels through the one-guid finish.
  Re-verified 2026-08-02: `finish_all_missed_cast`
  (`crates/world-core/src/world/cast_state.rs:1291`) is what the zero-hit branch calls, and it
  writes the WHOLE miss list to both packets and fans the per-avoider side effects over all of them
  via `finish_avoiders` (`cast_state.rs:1361`). Detail, with the oracle lines each gate traces to
  and the RED/GREEN transcripts, below.
- `crates/world-core/src/world/cast_state.rs:1108-1111` — `execute_cast_inner`'s zero-hit branch now
  calls `finish_all_missed_cast(world, caster, spell, target, cost, item, triggered, &missed)`
  instead of `world.finish_missed_cast(.., missed.first())`.
- `crates/world-core/src/world/cast_state.rs` — a pure `lone_avoider`, the seam the test pinned:
  `Some(miss)` only for a one-entry miss list, `None` for two or more (and for none). NOTE
  (2026-08-02): `lone_avoider`, its test, and the `MapState::finish_missed_cast` it delegated to were
  all DELETED later the same day by F7's fix, so nothing in the tree carries those names now.
- `crates/world-core/src/world/cast_state.rs:1305-1420` — new `finish_all_missed_cast`: reagents,
  cost, `SMSG_CAST_RESULT` (now gated on `!triggered`, see F7), `SMSG_SPELL_GO` via
  `spell_go_multi(.., &[], missed, ..)` under the `is_need_send_to_client` gate and carrying
  `CAST_FLAG_PERSISTENT_AA`, a full-list `SMSG_SPELLLOGMISS`, cooldowns, cast-item consume, then a
  per-avoider loop (engagement, reactives, DEAL/TAKE procs, `AI::SpellHit`), the discount-on-miss
  refund over every outcome, and the auto-attack stop.
- `crates/world-core/src/world/cast_state.rs:1663-1691` — test
  `an_all_avoided_area_cast_is_not_a_lone_avoider_finish`.

Three upstream details the new path honours that the one-guid finish could not express, each read
from the C++ before the edit:
- REFLECT takes no procs — `if (m_canTrigger && missInfo != SPELL_MISS_REFLECT)` (Spell.cpp:1333).
  This is live, not hypothetical: the resolver *does* emit `SpellMissInfo::Reflect`
  (`cast_state.rs:1099-1102`). See `spells__Spell_go_visual#F3`.
- EVADE takes no engagement — `else if (missInfo != SPELL_MISS_EVADE)` (Spell.cpp:1215) wraps the
  `CasterHitTargetWithSpell` call.
- Only a hostile cast engages — `attack = (!IsPositiveSpell(spellInfo->Id, ...) && ...)`
  (Unit.cpp:6034). The one-guid `finish_missed_cast` engages unconditionally, so a buff its target
  was immune to (Power Word: Shield refused by Weakened Soul) puts the caster in combat with the
  friend it tried to help; the new path gates on `spells::is_positive_spell`. The one-guid finish's
  ungated arm is filed as F7.

RED (test written first, `lone_avoider` in its pre-fix collapsing form `missed.first().map(..)` —
i.e. exactly what the zero-hit branch did):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(all_avoided)'
    Starting 1 test across 1 binary (1139 tests skipped)
        FAIL [   0.002s] (1/1) world-core world::cast_state::tests::an_all_avoided_area_cast_is_not_a_lone_avoider_finish

    thread '…' panicked at crates/world-core/src/world/cast_state.rs:1674:9:
    assertion `left == right` failed: three avoiders must take the multi-target announcement, not `missed.first()`
      left: Some(Resist)
     right: None
     Summary [   0.004s] 1 test run: 0 passed, 1 failed, 1139 skipped
```

GREEN (the one-entry match arm restored, whole crate):

```
$ SQLX_OFFLINE=true cargo nextest run -p world-core -E 'test(all_avoided)'
        PASS [   0.002s] (1/1) world-core world::cast_state::tests::an_all_avoided_area_cast_is_not_a_lone_avoider_finish
     Summary [   0.003s] 1 test run: 1 passed, 1139 skipped

$ SQLX_OFFLINE=true cargo nextest run -p world-core
     Summary [   0.662s] 1127 tests run: 1127 passed, 14 skipped
```

**Residual, deliberate.** `MapState::finish_missed_cast` (world.rs) still owns the
single-avoider, non-triggered case, which it already writes byte-for-byte; `finish_all_missed_cast`
delegates to it there. Folding the two into one requires editing `world.rs`, held by another agent
this dispatch. The delegation guard is `!triggered && lone_avoider(missed).is_some()`, so every case
the one-guid finish cannot express (multi-avoider list, triggered cast) takes the new path.

## F3: `finish(ok)` DISCOUNT_POWER_ON_MISS power refund not ported [severity: major]
- C++: src/game/Spells/Spell.cpp:3660-3676 (`Spell::finish`) — for a spell with
  `SPELL_ATTR_EX_DISCOUNT_POWER_ON_MISS` (AttributesEx bit 27, 0x08000000), each target whose
  missCondition is MISS/DODGE/PARRY/DEFLECT refunds `int32(powerCost * 0.8f)` to the caster's power.
- Rust: no counterpart. `pay_cast_cost` (world.rs:16367) and both the hit and `finish_missed_cast`
  paths never re-credit power on miss; grep for `DISCOUNT_POWER` across crates/world-core returns
  nothing.
- Difference: a missed cast of a discount-on-miss ability over-charges the caster by 80% of the cost
  vs the reference. Whether any ≤12-content spell carries this attribute is data-dependent.
- Suggested fix: after the miss aggregation, if the spell has the attribute, refund
  `(cost * 4) / 5` per avoided target through the power pool.
- Resolution: FIXED 2026-08-01, exactly the suggested arithmetic; re-verified 2026-08-02. The pure
  `discount_power_on_miss_refund(spell, power_cost, outcomes)`
  (`crates/world-core/src/world/spell_math.rs:1320-1345`) returns 0 unless
  `spell.attributes_ex & DISCOUNT_POWER_ON_MISS != 0` — the constant declared BY NUMBER as
  `0x0800_0000` at `spell_math.rs:1325-1327` (AttributesEx bit 27) — then computes
  `let per_target = power_cost.saturating_mul(4) / 5;` and multiplies it by the count of outcomes in
  `{Miss, Dodge, Parry, Deflect}`, which is upstream's `int32(powerCost * 0.8f)` per avoided target
  over exactly that miss set. `MapState::refund_discount_power_on_miss`
  (`crates/world-core/src/world.rs:30011-30021`) is the `ModifyPower` half, and both finish paths
  call it — `crates/world-core/src/world/cast_state.rs:1265` and `:1364`. Pinned by
  `world::spell_math::tests::discount_power_on_miss_refunds_four_fifths_per_avoided_target`
  (`spell_math.rs:1454`). Detail below.

### Resolution (F3) — 2026-08-01: FIXED

Re-verified against today's tree: the claim held — `grep -rn DISCOUNT_POWER crates/world-core`
returned nothing, and neither `pay_cast_cost` nor `finish_missed_cast` re-credited anything.
Attribute bit re-checked against the oracle's header, not its name:
`SpellDefines.h:93 SPELL_ATTR_EX_DISCOUNT_POWER_ON_MISS = 0x08000000`.

Reachability re-measured against the live DB (`attributesex & 134217728`): **206** carriers —
Backstab (53), Shield Bash (72), Heroic Strike (78/284/285), Sinister Strike (1752). Power types
split 3 mana / 125 rage / 78 energy — no `POWER_HEALTH` carrier, and **0** of the 206 are delayed
(`speed > 0`), so the refund can never race a projectile's flight.

`Resolution:`
- `crates/world-core/src/world/spell_math.rs:1215-1257` — new pure
  `discount_power_on_miss_refund(spell, power_cost, outcomes)`: `(cost * 4) / 5` per target whose
  outcome is MISS/DODGE/PARRY/DEFLECT, nothing for RESIST/BLOCK/IMMUNE/REFLECT, nothing without the
  bit. `(cost * 4) / 5` is exactly `int32(float(cost) * 0.8f)` — `0.8f` rounds up from 0.8, so the
  truncating cast lands on the same floor for every cost.
- `crates/world-core/src/world.rs:28843-28882` — `MapState::refund_discount_power_on_miss`, the
  `ModifyPower` half (clamped at `max_power`, power update pushed to the caster).
- `crates/world-core/src/world/cast_state.rs:1150-1154` — the partial-avoid path: called from
  `execute_cast_inner`'s `finish(true)` tail over every entry of `missed`.
- `crates/world-core/src/world.rs:28835-28839` — the all-avoided path: called from
  `finish_missed_cast` over its single miss.
- Test: `crates/world-core/src/world/spell_math.rs:1352-1418`
  `discount_power_on_miss_refunds_four_fifths_per_avoided_target`.

RED (test written first, run against the pre-fix behaviour — the helper stubbed to `return 0`, i.e.
what the tree did at HEAD):

```
running 3 tests
test world::spell_math::tests::discount_power_on_miss_refunds_four_fifths_per_avoided_target ... FAILED

---- …discount_power_on_miss_refunds_four_fifths_per_avoided_target stdout ----
thread '…' panicked at crates/world-core/src/world/spell_math.rs:1366:9:
assertion `left == right` failed
  left: 0
 right: 12
```

GREEN:

```
test world::spell_math::tests::discount_power_on_miss_refunds_four_fifths_per_avoided_target ... ok
test result: ok. 4 passed; 0 failed
```

**Bug-for-bug replicated.** Upstream loops `m_UniqueTargetInfo` and calls `ModifyPower` once per
matching entry, so a multi-target ability two victims dodge refunds *twice*. Kept as-is; unreachable
in 1.12 data (every one of the 206 carriers is single-target). Pinned by an assertion in the test.

- Resolution: the per-target refund above is no longer replicated: a cast refunds its cost once
  when any target avoided it. Upstream bug filed as U113 in `docs/porting/UPSTREAM_BUGS.md`; fixed
  in 75af929f.

**Suspected upstream bug (not replicated).** `ModifyPower(Powers(m_spellInfo->powerType), …)` with a
`POWER_HEALTH` (`-2`) spell would index `Unit`'s power array out of range. No 1.12 carrier is
health-powered, so `refund_discount_power_on_miss` early-returns on `POWER_HEALTH` instead of
reproducing the out-of-range index.

Resolution: not reproduced. The cast of `Powers(-2)` to a `uint16` field offset makes upstream's
refund write the field two before `UNIT_FIELD_POWER1`; latent (0 carriers) and filed in
`docs/porting/UPSTREAM_BUGS.md` (A health-cost spell's miss refund writes the wrong field).

**What became reachable.** The refund is the first code to *add* to a player's power outside the
energize/regen paths; it clamps with `saturating_add(...).min(max_power)`, mirroring
`Unit::ModifyPower`. It runs after `pay_cast_cost`, so a fully-avoided Heroic Strike now nets
`cost / 5` rage spent instead of `cost`.

## F4: `finish(ok)` CANCELS_AUTO_ATTACK_COMBAT auto-attack stop not ported [severity: major]
- C++: src/game/Spells/Spell.cpp:3704-3714 (`Spell::finish`) — a spell with
  `SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT` (Attributes bit 20, 0x00100000) interrupts the autorepeat
  spell (if ranged), calls `AttackStop()` and sends an attack-swing-cancel to the controlling player.
- Rust: no counterpart on the cast-finish path. The `attack_stop`/`end_attack` plumbing exists
  (world.rs:2793, 15696) but is not driven from `execute_cast`/`apply_landings`; grep for
  `CANCELS_AUTO_ATTACK` across crates/world-core returns nothing.
- Difference: casting a stop-attack-flagged spell (e.g. some shoots/abilities that should drop the
  player out of auto-attack) leaves the caster swinging. Data-dependent on which ≤12 spells carry the
  bit.
- Suggested fix: after a successful cast resolves, if the spell has the attribute, route through the
  existing `attack_stop` and (for ranged) cancel the autorepeat.
- Resolution: FIXED 2026-08-01, re-verified 2026-08-02. The predicate is the pure
  `cancels_auto_attack_on_finish(spell)` (`crates/world-core/src/world/spell_math.rs:1353-1358`) =
  `spell.attributes & CANCELS_AUTO_ATTACK_COMBAT != 0`, with the constant declared BY NUMBER as
  `0x0010_0000` (Attributes bit 20) at `spell_math.rs:1354-1356`; it gates the stop at
  `crates/world-core/src/world.rs:30053`, whose doc comment records that 262 rows carry it —
  Polymorph, Gouge and every mount. Detail below.

### Resolution (F4) — 2026-08-01: FIXED

Re-verified: the claim held — `grep -rn CANCELS_AUTO_ATTACK crates/world-core` returned nothing and
nothing drove `end_attack` from the cast path. Attribute bit re-checked against the oracle's header:
`SpellDefines.h:50 SPELL_ATTR_CANCELS_AUTO_ATTACK_COMBAT = 0x00100000`. `IsRangedSpell()` is
`HasAttribute(SPELL_ATTR_USES_RANGED_SLOT)` (Spell.h:585) = the port's `spells::is_ranged`.

Reachability re-measured against the live DB (`attributes & 1048576`): **262** carriers, and the
named ones are exactly the crowd-control set a levelling group presses — Polymorph (118 +
12824/12825/12826), Sap (6770), Gouge (1776), Blind (2094), Sleep (1090), Hibernate (2637),
Stealth (1784), Vanish (1856), Repentance (20066), Mind Control (605) — plus every mount
(458/459/468/470…). 4 of the 262 also use the ranged slot; 5 are delayed; 10 are channeled.

`Resolution:`
- `crates/world-core/src/world/spell_math.rs:1252-1264` — new pure
  `cancels_auto_attack_on_finish(spell)` reading `Attributes` bit 20.
- `crates/world-core/src/world.rs:28884-28909` — `MapState::stop_auto_attack_on_finish`: for a
  ranged spell `cancel_auto_repeat` first (upstream's explicit "blizzlike order"), then `end_attack`
  (= `Unit::AttackStop`), then SMSG_CANCEL_COMBAT to a player caster
  (= `Player::SendAttackSwingCancelAttack`, Player.cpp:16570).
- `crates/world-core/src/world/cast_state.rs:1155-1159` — called at the end of
  `execute_cast_inner`'s `finish(true)` tail, after `OnSuccessfulFinish`, matching Spell.cpp's order
  (refund → OnSuccessfulFinish → combo → triggers → AttackStop).
- `crates/world-core/src/world.rs:28840` — also called from `finish_missed_cast`: a cast whose
  targets all avoided it still finished successfully upstream, so it still stops the attack.
- Test: `crates/world-core/src/world/spell_math.rs:1420-1443`
  `cancels_auto_attack_reads_attributes_bit_20` — asserts the neighbouring bits (`0x00080000`,
  `0x00200000`, `0x00000020`) are NOT mistaken for it (rule 6: constants pinned by value).

RED (test written first, run against the pre-fix behaviour — the predicate stubbed to `false`, i.e.
what the tree did at HEAD):

```
running 3 tests
test world::spell_math::tests::cancels_auto_attack_reads_attributes_bit_20 ... FAILED

---- …cancels_auto_attack_reads_attributes_bit_20 stdout ----
thread '…' panicked at crates/world-core/src/world/spell_math.rs:1431:9:
assertion failed: cancels_auto_attack_on_finish(&polymorph)
```

GREEN:

```
test world::spell_math::tests::cancels_auto_attack_reads_attributes_bit_20 ... ok
test result: ok. 4 passed; 0 failed
```

**Suspected upstream bug (not replicated).** `Unit::AttackStop` (Unit.cpp:6590-6604) already sends
SMSG_CANCEL_COMBAT for any player caster; `Spell::finish` then sends a *second* one at Spell.cpp:3713.
The 1.12 packet is empty, so the duplicate is a client no-op. Sent once here.

Resolution: not replicated; filed as U117 in `docs/porting/UPSTREAM_BUGS.md`.

**What became reachable.** `end_attack` is now driven from the cast path for the first time. It pops
the top `Chase` movement generator when it owns the mover and refreshes both sides' in-combat flags —
which is the intended effect (a rogue casting Sap/Vanish, a mage casting Polymorph, or anyone
mounting must stop swinging), and matches `Unit::AttackStop` → `MeleeAttackStop`. The victim's own
retaliation is untouched: `end_attack(caster)` clears only the caster's melee state, so a creature
already attacking back keeps its combat. `cancel_auto_repeat` (Auto Shot / wand) is likewise now
reachable from the cast path for the 4 ranged-slot carriers; it is the same helper
`CMSG_CANCEL_AUTO_REPEAT_SPELL` already used, and it early-returns when no autorepeat is armed.

**Known timing nuance (pre-existing anchor, not introduced here).** The port models `finish(true)` at
the tail of `execute_cast_inner` — that is where `dispatch_spell_on_successful_finish`
(= `Spell::finish`'s `OnSuccessfulFinish`) already lived — so for the 5 *delayed* carriers
(Wyvern Sting 19386/24132/24133, Reckless Charge 13327) and the 10 *channeled* ones (Mind Control
605/10911/10912, Soul Siphon 7290/9373, …) the attack stop fires at cast rather than at impact /
channel end, where upstream's `handle_delayed` / `Spell::update` calls `finish(true)`. Sub-second for
the delayed set; the channeled set is out of ≤12-content scope. 247 of the 262 carriers are exact.

## F5: SMSG_SPELL_START emitted without the IsNeedSendToClient gate [severity: minor]
- C++: src/game/Spells/Spell.cpp:3814-3817 (`SendSpellStart`) early-returns unless
  `IsNeedSendToClient()` (Spell.cpp:7108 — `SpellVisual != 0 || channeled || speed > 0 ||
  !triggered`, and never when `m_channelOnly`).
- Rust: crates/world-core/src/world.rs:13811-13823 (`begin_cast`) sends `spell_start` for *every*
  non-triggered cast unconditionally. The SPELL_**GO** path is correctly gated by
  `spells::is_need_send_to_client` (world.rs:15066), which itself matches the C++ predicate
  (spells.rs:462) — only the START path lacks the gate.
- Difference: a non-triggered cast with `SpellVisual == 0`, no speed, not channeled (a silent
  utility/aura cast) emits an SMSG_SPELL_START the reference would suppress. Benign for visible ≤12
  content; an extra packet for the edge case.
- Suggested fix: gate the `spell_start` send in `begin_cast` on `is_need_send_to_client(spell, false)`,
  mirroring the GO path.

- Resolution: REFUTED 2026-08-01 — the finding misreads `IsNeedSendToClient`; no code change was
  made and none is wanted. Re-verified 2026-08-02: `spells::is_need_send_to_client(spell, triggered)`
  (`crates/world-core/src/spells.rs:566-569`) is
  `spell.spell_visual != 0 || is_channeled(spell) || spell.speed > 0.0 || !triggered`, so it is
  unconditionally `true` at `triggered == false`; and `begin_cast` has no `triggered` parameter —
  it hands `triggered = false` to `execute_cast` — so every cast reaching the unconditional
  `spell_start` send is one upstream also sends unconditionally. Adding the gate would be a no-op.
  Ledger state stays REFUTED, not FIXED. Reasoning below.

The predicate
(Spell.cpp:7108-7115) is

```cpp
bool Spell::IsNeedSendToClient() const
{
    if (m_channelOnly) return false;
    return m_spellInfo->SpellVisual != 0 || IsChanneledSpell(m_spellInfo) ||
           m_spellInfo->speed > 0.0f || (!m_triggeredByAuraSpell && !m_IsTriggeredSpell);
}
```

The last disjunct is `true` for every non-triggered cast, so for a cast reaching `Spell::prepare`
from a client/AI the whole expression is unconditionally `true` regardless of `SpellVisual`, `speed`
or channeling. The one suppressor is `m_channelOnly`, which is set only from
`triggeredFlags & TRIGGERED_CHANNEL_ONLY` (Spell.cpp:477); the single caller of that flag in the
whole tree is `GameObject.cpp:1840` (`player->CastSpell(player, GetSpellId(), TRIGGERED_CHANNEL_ONLY)`
— the summoning-portal GO animation), i.e. always a *triggered* cast.

The port's `begin_cast` (`crates/world-core/src/world/cast_state.rs:403`) has no `triggered`
parameter at all — it hands `triggered = false` to `execute_cast` (cast_state.rs:867) — so every
cast that reaches the unconditional `spell_start` send is a non-triggered cast, for which upstream
also sends unconditionally. Adding `is_need_send_to_client(spell, false)` there would be a no-op
(the function returns `true` whenever `triggered == false`, spells.rs:567-569). No silent
utility/aura cast is suppressed upstream, so nothing is over-sent here. The finding's stated
Difference does not exist.

## F6: avoided targets in a *partially*-hit cast get no engagement and no DEAL/TAKE procs [severity: minor]
- C++: src/game/Spells/Spell.cpp:1215-1230 (`Spell::DoAllEffectOnTarget`) runs, for **every**
  `m_UniqueTargetInfo` entry whose `missCondition != SPELL_MISS_NONE` and `!= SPELL_MISS_EVADE`,
  `m_caster->CasterHitTargetWithSpell(affectiveCaster, unit, m_spellInfo, m_IsTriggeredSpell, false)`
  — "Failed hostile spell hits count as attack made against target" (Unit.cpp:6020-6050, which does
  `target->AttackedBy(realCaster)` under `CanAttack` + `!IsPositiveSpell`). Spell.cpp:1327-1335 then
  runs the proc system for the avoided target (`procEx = createProcExtendMask(&damageInfo, missInfo)`,
  gated on `m_canTrigger && missInfo != SPELL_MISS_REFLECT`).
- Rust: `crates/world-core/src/world/cast_state.rs:1173-1192` — `execute_cast_inner`'s avoider loop
  (the branch taken when at least one target was struck) runs only `proc_reactives` and
  `ai_spell_hit`. No `begin_attack`, no `trigger_procs(DEAL_/TAKE_HARMFUL_SPELL |
  DEAL_/TAKE_MELEE_ABILITY)`. Both the zero-hit paths (`MapState::finish_missed_cast` and the new
  `finish_all_missed_cast`) do run them, so the *partial*-avoid path is the odd one out.
- Difference: an AoE (Arcane Explosion, Consecration, Cleave) that hits some targets and is
  resisted/dodged by others leaves the resisted mobs *not* engaged with the caster and fires none of
  their avoidance-gated procs — a resisted mob standing in a Blizzard never enters combat unless the
  tick that follows connects. Same cast with a single target that resists engages correctly, so the
  behaviour is inconsistent within one spell.
- Suggested fix: lift the per-avoider block out of `finish_all_missed_cast`
  (cast_state.rs:1391-1415 — polarity gate, EVADE skip, REFLECT proc skip, `begin_attack`,
  `proc_reactives`, `trigger_procs`, `ai_spell_hit`) into a shared helper and call it from
  `execute_cast_inner`'s partial-avoid loop too. Not done in this dispatch: it changes the procs
  fired by every partially-avoided AoE, which wants its own fail-first coverage rather than riding
  F2's.

- Resolution: FIXED 2026-08-01 — done as suggested, by extracting the block into a shared helper.
  Re-verified 2026-08-02: `finish_avoiders` (`crates/world-core/src/world/cast_state.rs:1379-1384`)
  has exactly two callers, `execute_cast_inner`'s partial-avoid arm (`cast_state.rs:1189`) and
  `finish_all_missed_cast` (`cast_state.rs:1361`), so there is one spelling of "what an avoided
  target gets" — which is what upstream has, `Spell::DoAllEffectOnTarget` making no
  partial-versus-total distinction. The four gates and what became reachable are below.

The block is now `cast_state::finish_avoiders`
(`crates/world-core/src/world/cast_state.rs:1379`), called from BOTH
`execute_cast_inner`'s partial-avoid arm (cast_state.rs:1186) and `finish_all_missed_cast`
(cast_state.rs:1359). There is exactly one spelling of "what an avoided target gets", which is what
upstream has: `Spell::DoAllEffectOnTarget` runs once per `m_UniqueTargetInfo` entry and makes no
partial-versus-total distinction at all.

The oracle was re-read before the extraction, and the helper's four gates each trace to a line:
- `Unit::CasterHitTargetWithSpell(affectiveCaster, unit, m_spellInfo, m_IsTriggeredSpell, false)` is
  called from the `missInfo != SPELL_MISS_EVADE` arm (Spell.cpp:1217/1229) — hence the EVADE skip.
- Inside it (`Entities/Unit.cpp:6022-6055`) the engagement is gated on `realCaster->CanAttack(target)`
  and `attack = !IsPositiveSpell(spellInfo->Id, realCaster, target) && …` — hence the
  `!spells::is_positive_spell(spell)` polarity gate.
- The proc fan-out is `if (m_canTrigger && missInfo != SPELL_MISS_REFLECT)` (Spell.cpp:1333, and the
  passive/miss-only arm at :1322) — hence the REFLECT proc skip.
- `procEx = createProcExtendMask(&damageInfo, missInfo)` (Spell.cpp:1330) — the port's
  `MapState::miss_proc_ex`.

Fail-first: the partial-avoid arm's omission is a *missing call*, and `MapState` has no unit-test
harness in this crate (it cannot be built without a live `PgPool`), so there is no red-then-green
transcript for it. The evidence is the source diff, stated plainly:
```
$ git diff crates/world-core/src/world/cast_state.rs
-        for &(avoider, miss) in &missed {
-            let proc_ex = MapState::miss_proc_ex(miss);
-            world.proc_reactives(caster, avoider, proc_ex, now);
-            world.ai_spell_hit(avoider, spell_id, spell.school, now);
-        }
+        finish_avoiders(world, caster, spell, &missed, now);
```
The removed four lines are the whole of what a partially-avoided target used to get: no
`begin_attack`, no `trigger_procs(DEAL_/TAKE_HARMFUL_SPELL | DEAL_/TAKE_MELEE_ABILITY)`. The added
call is the same helper the zero-hit path uses, so the two paths cannot diverge again.

**What became reachable.** A resisted target of a partially-landing AoE now enters combat with the
caster, and — for a creature avoider — swings back (`begin_attack(avoider, caster, now)`), where
before it stood inert until a later tick connected. Blizzard, Rain of Fire, Arcane Explosion,
Consecration and Cleave all change behaviour here; this is the intended fix, not a side effect.

## F7: the one-guid avoided-cast finish forges a CAST_RESULT for triggered casts and engages friendly targets [severity: minor]
- C++: `Spell::SendCastResult` (Spell.cpp:3756-3762) early-returns when the cast is triggered, so a
  proc/aura cast that its target avoided sends no `SMSG_CAST_RESULT`. `Unit::CasterHitTargetWithSpell`
  (Unit.cpp:6022-6035) engages only under `realCaster->CanAttack(target)` **and**
  `!IsPositiveSpell(spellInfo->Id, realCaster, target)`.
- Rust: `crates/world-core/src/world.rs` `MapState::finish_missed_cast` takes no `triggered`
  parameter and sends `update::cast_result_ok(spell.id)` unconditionally, then calls
  `begin_attack(caster, target, now)` (and the reverse for a creature target) with no polarity gate.
  This is the same gap `spells__Spell_prepare_finish#F2` closed for `execute_cast_inner`; the
  avoided-cast finish was not covered by that fix.
- Difference: (a) a triggered cast whose only target avoided it clears the client's pending-cast
  lock with a `SMSG_CAST_RESULT` the reference never sends; (b) a beneficial cast refused by an
  immunity (Power Word: Shield onto Weakened Soul, Blessing of Protection onto Forbearance) puts the
  caster into melee combat with the friendly target — `begin_attack` inserts `melee.state` and, for a
  creature target, has it swing back.
- Suggested fix: the arm is now duplicated correctly in
  `crates/world-core/src/world/cast_state.rs:1305-1420` (`finish_all_missed_cast`), which gates the
  cast result on `!triggered` and the engagement on `!spells::is_positive_spell(spell)`. Delete
  `MapState::finish_missed_cast` and route the whole zero-hit branch through
  `finish_all_missed_cast` (drop the `!triggered && lone_avoider(..)` delegation guard at
  cast_state.rs:1315-1318). Blocked here only because it is a `world.rs` edit and `world.rs` was
  held by another agent this dispatch.
- **2026-08-01 (world.rs pass): STILL BLOCKED — on `crates/world-core/src/world/cast_state.rs`, not
  on `world.rs`.** Re-checked with world.rs in hand: `MapState::finish_missed_cast`
  (crates/world-core/src/world.rs:29392) has exactly ONE caller,
  `crates/world-core/src/world/cast_state.rs:1316`, reached through the
  `!triggered && lone_avoider(missed)` guard at :1315. Deleting the method without removing that
  guard (and `lone_avoider` at :1282 plus its test at :1671, which would go dead) does not compile,
  and the brief forbids leaving the deletion half-done. Its only wire helper,
  `update::spell_go_miss` (`crates/world-core/src/update/combat_wire.rs:206`), dies with it — that
  is `spells__Spell_go_visual` F7's recommended landing, so the two are one edit.
  **Escalated for `crates/world-core/src/world/cast_state.rs` and
  `crates/world-core/src/update/combat_wire.rs`.**

- Resolution: FIXED 2026-08-01, as the single edit the previous two passes described. Re-verified
  2026-08-02 by absence: `rg -n "fn finish_missed_cast|fn lone_avoider|fn spell_go_miss"
  crates/world-core/src/` returns NOTHING — all three symbols are gone from the tree — so every
  zero-hit cast reaches `finish_all_missed_cast` (`crates/world-core/src/world/cast_state.rs:1291`),
  one avoider or many, and both divergences the deleted method carried (the forged CAST_RESULT on a
  triggered cast, the ungated engagement of a friendly target) go with it. Detail below.

`MapState::finish_missed_cast` is deleted from `crates/world-core/src/world.rs`; with it went the
`!triggered && lone_avoider(missed)` delegation guard, `lone_avoider` and its test
(`crates/world-core/src/world/cast_state.rs`), and `update::spell_go_miss`
(`crates/world-core/src/update/combat_wire.rs`, that file's `spells__Spell_go_visual#F7`). Every
zero-hit cast now reaches `finish_all_missed_cast` (cast_state.rs:1305), one avoider or many.

Both divergences the deleted method carried are closed by the surviving arm, re-checked against the
oracle rather than assumed:
- **(a) the forged cast result.** `Spell::SendCastResult` (Spell.cpp:3756-3762) early-returns when
  the cast is triggered; `finish_all_missed_cast` sends `update::cast_result_ok` only under
  `if !triggered`. `finish_missed_cast` took no `triggered` parameter at all and sent it
  unconditionally.
- **(b) the ungated engagement.** `Unit::CasterHitTargetWithSpell` (Unit.cpp:6022-6035) engages only
  under `realCaster->CanAttack(target)` **and** `!IsPositiveSpell(spellInfo->Id, realCaster,
  target)`; the surviving arm gates on `!spells::is_positive_spell(spell)` and skips
  `SPELL_MISS_EVADE` (now inside `finish_avoiders`, cast_state.rs:1409-1416).
  `finish_missed_cast` called `begin_attack` in both directions with no polarity gate, so a
  Power Word: Shield refused by Weakened Soul put the priest into melee combat with the friend it
  tried to shield — and, for a creature target, had it swing back.

Fail-first (RED, compile-level — the exact blocker the two previous passes hit, reproduced here to
show the halves really are one edit): with `finish_missed_cast` deleted and the delegation guard
left in place,
```
$ SQLX_OFFLINE=true cargo check -p world-core
error[E0599]: no method named `finish_missed_cast` found for mutable reference `&mut world::MapState` in the current scope
    --> crates/world-core/src/world/cast_state.rs:1302:15
     |
1302 |         world.finish_missed_cast(caster, spell, target, cost, item, *only);
     |               ^^^^^^^^^^^^^^^^^^
error: could not compile `world-core` (lib) due to 1 previous error
```
GREEN (whole crate, after the guard, `lone_avoider`, its test and `spell_go_miss` went with it):
```
$ SQLX_OFFLINE=true cargo nextest run -p world-core
     Summary [0.326s] 1178 tests run: 1178 passed, 14 skipped
```
The behavioural half has no red-then-green transcript: `MapState` cannot be built in a unit test
(it needs a live `PgPool`), so this crate has no `MapState` harness. What IS pinned red-then-green
is the wire half that died with it —
`update::combat_wire::tests::an_all_avoided_cast_keeps_the_triggered_ammo_and_persistent_aa_flags`,
transcript in `spells__Spell_go_visual#F7`.

**What became reachable.** Deleting the one-guid arm changed what the all-avoided path *does*, and
two of those changes are new behaviour rather than dead-code removal: a single avoider of a
TRIGGERED cast now gets no `SMSG_CAST_RESULT` (previously forged), and a single avoider of a
POSITIVE cast is no longer engaged. It also made the surviving arm the only avoider path, which is
what let `finish_avoiders` (F6) be shared with the partial-avoid loop in the same edit.

# Acknowledged divergences
- KNOWN: SMSG_CAST_RESULT ok/fail hand-serialized because the typed crate inverts polarity —
  confirmed: crates/wire/src/lib.rs:417/430 emit `spellId u32` + `0` (ok) / `2` + reason (fail),
  byte-exact to `Spell::SendCastResult` (Spell.cpp:3756-3811).
- KNOWN: triggered casts suppress CAST_RESULT + gate SPELL_GO + ride HIDDEN_COMBATLOG — confirmed at
  world.rs:15054-15060 (CAST_RESULT only when `!triggered`, matching `SendCastResult`'s
  `m_triggeredByAuraSpell` early-return), 15066 (`is_need_send_to_client`), and
  update.rs:1833-1835 (`set_hidden_combatlog`).
- KNOWN: CAST_FLAG_AMMO + projectile travel-time delayed landing — confirmed: `cast_ammo`
  (world.rs:15304) mirrors `WriteAmmoToPacket` (Spell.cpp:3898) including the thrown-vs-bow display-id
  rule and the no-ammo (PLAYER_AMMO_ID absent) fallback; `queue_traveling_landings`/`travel_delay_ms`
  (world.rs:15229) mirror the per-target `timeDelay` flight.
- Idiom: per-target loop expressed as `hit_targets`/`missed` vectors + an `apply_landings` fold over
  the once-per-cast `HandleThreatSpells`; behavior-preserving vs the C++ `m_UniqueTargetInfo` loop.
- Delegated wire: SMSG_SPELL_GO / SMSG_SPELL_START / SpellMiss / SpellCastTargets bodies are the gtker
  typed crate; layout verified against the C++ packet construction (see Coverage).

# Deferred (tracked)
KNOWN bounds the scope to ≤12-effect content and explicitly does not claim per-effect immunity
aggregation, spell reflection, or the full finish() side-effect set. F1-F4 are not on a named
"Missing — owners" list in the Spells/auras partial-port note, so they are reported as untracked gaps
rather than deferred (the per-target outcome loop is exactly what KNOWN asked to be flagged).

# Ledger & tag discrepancies
- crates/world-core/src/spells.rs:49-51 defines `SPELL_ATTR_EX_NOT_BREAK_STEALTH = 0x00000020` and
  world.rs:15006-15011 tags the stealth-break guard `upstream: Spell::cast
  (SPELL_ATTR_EX_NOT_BREAK_STEALTH)`. No such symbol exists in this upstream tree: AttributesEx bit 5
  (0x00000020) is `SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED` (SpellDefines.h:71). The *value* (0x20) is the
  correct bit, and the observable behavior (the bit exempts a cast from breaking stealth) is
  approximately right, but the tag/name is fabricated. Moreover the real mechanism is
  `Unit::RemoveAurasOnCast(AURA_INTERRUPT_FLAG_ACTION)` (Spell.cpp:2948/3199, Unit.cpp:5267-5290) which
  removes any aura carrying AURA_INTERRUPT_FLAG_ACTION unless the cast has ALLOW_WHILE_STEALTHED *and*
  the held aura's `Dispel == DISPEL_STEALTH` — the port instead checks `apply_aura.contains(MOD_STEALTH)`
  as a proxy for the "don't break the stealth you are casting" case. Recommend renaming the constant to
  `SPELL_ATTR_EX_ALLOW_WHILE_STEALTHED` and re-pointing the tag at SpellDefines.h:71 / Unit.cpp:5277.
  (Doc/tag fix only — do not edit code as part of this audit.)
- The provenance-tag coverage for this Spell.cpp family is thin: only world.rs:14929 and 14935 carry
  `Spell.cpp:NNNN` line tags; the bulk of `execute_cast`/`land_spell`/`apply_landings` is tagged with
  symbol names (`Spell::DoAllEffectOnTarget`, `Spell::handle_delayed`) without file lines. Not a
  divergence, but the ledger could note this family as tag-sparse.

# Out of scope
- Eluna `OnSpellCast` hook (Spell.cpp:3160-3168) — Do-NOT-port (MAPPING.md).

# Coverage
- C++ symbols in slice: Spell::cast, handle_immediate, handle_delayed, _handle_immediate_phase,
  _handle_finish_phase, DoAllEffectOnTarget (Unit/GO/Item/Corpse), DoSpellHitOnUnit,
  DoAllTargetlessEffects, SendSpellGo, SendSpellStart, WriteSpellGoTargets, WriteAmmoToPacket, finish,
  SendCastResult, IsNeedSendToClient (15 symbols). Mapped via tags/structure: all 15 located in
  crates/world-core/src/world.rs (execute_cast, land_spell, apply_landings, queue_traveling_landings,
  land_traveling_spells, finish_missed_cast, spell_hit_result, cast_ammo, begin_cast) +
  crates/world-core/src/update.rs (spell_go/_multi/_miss, spell_start) + crates/wire/src/lib.rs
  (cast_result_ok/fail bodies). Missing: GO/Corpse/Item TargetInfo variants of DoAllEffectOnTarget are
  not separately modeled (the port lands all struck targets through one path) — acceptable for ≤12
  content; the finish() refund (F3) and auto-attack-stop (F4) side-effects.
- Delegated (gtker wow_world_messages): SMSG_SPELL_GO (smsg_spell_go.rs — PackedGuid cast_item,
  PackedGuid caster, u32 spell, CastFlags, u8 hit count + Guid[] hits, u8 miss count + SpellMiss[]
  misses, SpellCastTargets, optional ammo block) verified byte-exact against WriteSpellGoTargets
  (Spell.cpp:3963-4040) and SendSpellGo (3851-3896). SMSG_SPELL_START verified against SendSpellStart
  (3814-3848). SpellMiss (spell_miss.rs) = Guid + 1-byte miss_info — matches C++ for all non-REFLECT
  conditions; the C++ appends a second `uint8(reflectResult)` byte only for SPELL_MISS_REFLECT
  (Spell.cpp:4030-4031), which the typed struct cannot carry. LATENT, not live: the port never rolls
  `SpellMissInfo::Reflect` (spell_hit_result, world.rs:16190 has no reflect branch), so the
  short-by-one-byte reflect miss is currently unreachable. Golden test status: field-level assertions
  on the GO flags exist (update.rs:2381-2435 — hidden-combatlog and ammo block); no full golden-byte
  test pins the GO/START body, but the typed crate round-trips by construction (read_inner mirrors
  write). Flag a future golden-byte test for SPELL_GO as nice-to-have (minor; not movement/auth).
- Tests run: `cargo nextest run -p world-core --no-run` — compiled clean (test profile finished, no
  errors).

## Severity re-grade (2026-07-31, triage)

F3 and F4 were filed `minor, data-dependent` on the assumption that few spells carry the two
attributes. Counted against `data/dbc/Spell.dbc` during triage: DISCOUNT_POWER_ON_MISS has 206
carriers and CANCELS_AUTO_ATTACK_COMBAT 262, and the carriers include Heroic Strike (78),
Sinister Strike (1752), Polymorph (118) and Gouge (1776) — abilities a levelling warrior or rogue
presses constantly. Both re-graded major on that measurement.
