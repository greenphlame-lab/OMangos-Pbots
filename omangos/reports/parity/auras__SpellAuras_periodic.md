---
area: auras (apply/remove + periodic ticks)
slice: SpellAuras.cpp — HandlePeriodicDamage/Heal/Leech/Energize, Aura::PeriodicTick math, HandleAuraModStat/ModIncreaseHealth/Mod*Resistance, SpellAuraHolder apply/remove lifecycle
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED
checked: 2026-08-01
---

<!-- F1-F8 all carry a Resolution. The divergence that fixing F6 surfaced — the
     `PickTargetsForSpellTrigger` friend/caster-arm CASTER swap — was filed as F7 and fixed
     2026-08-01, with its default-arm twin as F8; nothing in this slice is open. Each finding
     gained a `- Resolution:` bullet on 2026-08-01 pointing at its (already written) trailing
     resolution section, because the ledger parser only recognises the bullet form. -->


# Summary
HEAD matches BASELINE. The implemented surface (the ≤level-12 aura set the M4.i audit
claims) is largely faithful: the apply/refresh/expire/interrupt lifecycle, the periodic
tick cadence, absorb-before-damage, periodic-damage/heal/energize/trigger ticks, the MOD_STAT
and MOD_RESISTANCE flat-stat recompute, MOD_ATTACK_POWER, and `remove_aura` as the single
cleanup path are all present and behave like the reference for that content tier. Three aura
kinds the M4.i ledger marks "★ stat math" as IMPLEMENTED — MOD_RESISTANCE_PCT (101),
MOD_TOTAL_STAT_PERCENTAGE (137), MOD_INCREASE_HEALTH_PERCENT (133) — are NOT read by the stat
recompute (they fall into the generic modifier bag and affect nothing), which is a divergence
against the ledger's own claim. The displayed-resistance recompute uses equality instead of
the school bitmask the rest of the engine uses, and a few low-frequency edge cases (MOD_STAT
misc==-2, periodic energize ignoring the power-type misc, the <1000ms amplitude floor) drift
from upstream but do not affect the ≤12 set in practice. One mislabeled constant
(`AURA_POWER_BURN_MANA = 64`) carries a wrong name and a behavior that matches neither the
named kind nor the numeric kind for out-of-slice raid content.

# Findings

## F1: Aura kinds 101 / 137 / 133 marked implemented but read by nothing [severity: major]
- C++: SpellAuras.cpp:3388 `HandleModResistancePercent` (101, TOTAL_PCT on resistance),
  :3537 `HandleModTotalPercentStat` (137, TOTAL_PCT on stat + HP recompute on stamina),
  :3740 `HandleAuraModIncreaseHealthPercent` (133, TOTAL_PCT on UNIT_MOD_HEALTH) —
  each multiplies a stat/resistance/health pool by a percent while active.
- Rust: crates/world-core/src/auras.rs:174 (generic `modifiers` bag) +
  crates/world-core/src/world.rs:13808 `refresh_aura_modifiers`. The recompute reads only
  MOD_STAT (29), MOD_RESISTANCE (22), MOD_ATTACK_POWER (99). Kinds 101/137/133 are stored
  generically and never summed; `recompute_max_vitals` reads only MOD_STAT stamina/intellect,
  so kind 133 (max-HP percent) has no effect either.
- Difference: a ≤12 buff using any of these (M4I_AUDIT lists 101 n=1, 137 n=2, 133 n=1, all
  "★ stat math") grants the buff slot but no stat change. Concrete: a +N% stamina buff (kind
  137 on STAT_STAMINA) shows the icon but leaves max health unchanged; upstream raises max HP.
- Suggested fix: either implement the three percent kinds in `refresh_aura_modifiers`
  (TOTAL_PCT after the flat TOTAL_VALUE sum, mirroring `HandleStatModifier`'s
  base→total→pct ordering) or downgrade their M4I_AUDIT rows from ★ to → with a named task.
- Resolution: see "## Resolution" (2026-06-14) below — kinds 137/101/133 are summed as TOTAL_PCT
  after the flat pool. Re-verified 2026-08-01: 101 in `refresh_aura_modifiers`
  (`crates/world-core/src/world/aura_state.rs:790,846-851`), 137 in `AuraState::effective_stat`
  (`aura_state.rs:179-192`, `MOD_TOTAL_PCT_STAT = 137`), 133 in `recompute_max_vitals`
  (`crates/world-core/src/world.rs:26476`). Bullet added so the ledger parser sees the closure.

## F2: Displayed resistance recompute uses equality, not the school bitmask [severity: minor]
- C++: SpellAuras.cpp:3362 `HandleAuraModResistance` loops schools and applies when
  `m_miscvalue & (1 << i)` — a multi-school resistance aura (misc = a mask) hits every set bit.
- Rust: crates/world-core/src/world.rs:13836 calls
  `modifier_total(unit, MOD_RESISTANCE, 1 << (i+1))`, and `auras.rs:478 modifier_total` matches
  only `m == misc || m == -1` (exact equality), whereas the combat-time path
  (world.rs:14540 `victim_resistance`) correctly uses `modifier_total_masked`.
- Difference: a resistance aura whose misc is a multi-bit school mask updates the displayed
  resistance fields for none of its schools (equality fails), even though the actual in-combat
  magic mitigation is computed correctly via the masked path. Single-school auras (the ≤12
  norm) are unaffected, so this is latent for the audited tier.
- Suggested fix: use `modifier_total_masked(unit, MOD_RESISTANCE, 1 << (i+1))` in
  `refresh_aura_modifiers` for consistency with `victim_resistance`.
- Resolution: see "## Resolution (F2 + F3 + F4)" below. Re-verified 2026-08-01:
  `refresh_aura_modifiers` reads `modifier_total_masked(unit, MOD_RESISTANCE, school_bit)` plus the
  masked exclusive/percent pools (`crates/world-core/src/world/aura_state.rs:836-856`).

## F3: MOD_STAT all-stats sentinel -2 not handled [severity: minor]
- C++: SpellAuras.cpp:3445-3486 `HandleAuraModStat` — `m_miscvalue < 0` (i.e. -1 OR -2) means
  "all stats" (the comment at :3477 is explicit).
- Rust: crates/world-core/src/world.rs:13822-13826 + auras.rs:483 `modifier_total` matches
  `m == misc || m == -1`. A MOD_STAT aura stored with misc == -2 matches no individual stat
  query and the `-1` clause, so it grants nothing.
- Difference: an all-stats buff encoded with miscvalue -2 (rather than -1) is inert. Uncommon
  in ≤12 data; latent.
- Suggested fix: treat any negative misc as all-stats in the MOD_STAT recompute, or broaden the
  `modifier_total` predicate for that kind.
- Resolution: see "## Resolution (F2 + F3 + F4)" below. Re-verified 2026-08-01:
  `AuraBook::modifier_total`'s predicate is `k == kind && (m == misc || m < 0)`
  (`crates/world-core/src/auras.rs:1074-1082`). Test:
  `auras::tests::negative_misc_stat_modifier_counts_for_every_stat`.

## F4: Periodic energize ignores the power-type misc value [severity: minor]
- C++: SpellAuras.cpp:4809-4852 — reads `Powers(m_modifier.m_miscvalue)`, breaks if
  `GetMaxPower(power)==0`, and `ModifyPower(power, …)` on that specific pool.
- Rust: crates/world-core/src/world.rs:13913-13923 — unconditionally adds `value` to
  `player.power` (the class's single pool) and discards `misc` (`let _ = misc;`), with no
  max==0 guard.
- Difference: a periodic-energize aura that names a pool the target does not use would, in
  Rust, top up whatever the class's pool is instead of being a no-op. M4I_AUDIT lists kind 24
  n=1 (a mana spell on a mana class), so this matches in practice for the audited spell.
- Suggested fix: match the `misc` power type against the holder's pool as the drink path
  (MOD_POWER_REGEN, world.rs:13954) already does, and bail when it does not match.
- Resolution: see "## Resolution (F2 + F3 + F4)" below. Re-verified 2026-08-01:
  `tick_periodic_energize` matches `misc` against the holder's pool (0 mana / 1 rage / 3 energy) and
  returns on a mismatch (`crates/world-core/src/world.rs:26884-26894`).

## F5: Periodic-tick interval floored at 1000ms [severity: minor]
- C++: SpellAuras.cpp PeriodicTick cadence is driven by `EffectAmplitude` with no minimum;
  sub-second DOTs/HOTs tick at their amplitude.
- Rust: crates/world-core/src/auras.rs:144,149,169 — `Duration::from_millis(amplitude.max(1000))`
  floors every periodic interval at one second.
- Difference: an aura with amplitude < 1000ms ticks slower (and thus for fewer total ticks
  over a fixed duration) than upstream. All ≤12 DOTs/HOTs/regens use ≥1000ms amplitudes, so
  no audited spell diverges.
- Suggested fix: drop the `.max(1000)` floor and use the raw amplitude (still guarding 0 →
  the 5000ms food/drink default already handled separately).
- Resolution: see the "**F5 FIXED (2026-06-14)**" paragraph below. Re-verified 2026-08-01: no
  `.max(1000)` remains in `parse_aura_effects`. Test:
  `auras::tests::periodic_interval_uses_the_raw_amplitude`.

## F6: a periodic trigger always fires at the aura holder, never at the caster's target [severity: major]

Found 2026-08-01 while fixing `handlers__SpellHandler#F3` (the client target fill-in). The two are
coupled: F3 is necessary for Arcane Missiles and this is the rest of it.

- C++: `Aura::PickTargetsForSpellTrigger` (`SpellAuras.cpp:832-857`) re-picks the trigger's target
  before casting. When the TRIGGERED spell's effect-0 implicit target A is `TARGET_UNIT_ENEMY` or
  `TARGET_UNIT`, it uses `triggerTarget = triggerCaster->GetTarget()` — the caster's current
  target — rather than the holder. The function's own sibling comment names spell 15790, an Arcane
  Missiles copy, as the case it exists for.
- Rust: `crates/world-core/src/world/aura_state.rs:997-999` —
  `execute_cast(world, caster, value, holder, 0, None, None, true)` passes `holder` as the target
  unconditionally. There is no target re-pick.
- Difference: for a channel whose aura sits on the CASTER and whose per-tick trigger is meant for
  the enemy — Arcane Missiles being the archetype — every tick resolves onto the mage instead of
  the target. The fill-in landed in `handlers__SpellHandler#F3` gets the right guid onto the
  original cast; this is what carries it to the damage.
- NOT yet verified live. The claim rests on reading both sides, and it predicts something loud
  enough (a mage's own missiles landing on himself) that its absence from bug reports deserves
  explaining before a fix is written: check whether some other guard makes the trigger inert, and
  whether the holder is genuinely the caster for these spells in this port. Write the FAIL-first
  test first and let it answer that.
- Suggested fix: port `PickTargetsForSpellTrigger` — read the triggered spell's effect-0 target A,
  and for the `TARGET_UNIT_ENEMY` / `TARGET_UNIT` cases resolve the caster's current selection,
  falling back to the holder. `cast_state.rs`'s `is_unit_target_target` (added by F3) already
  enumerates the target ids and is verified against `SpellTargetDefines.h`.
- Resolution: see "## Resolution (F6)" below. Bullet added so the ledger parser sees the closure.

### Verdict on the "deliberately unverified" claim: CONFIRMED (2026-08-01)

The finding is real — case (a), under-exercised, with a specific reason for the silence.

Traced end to end, no guard anywhere on the path:

1. **The aura really does sit on the caster.** Arcane Missiles 5143 is
   `effect1 = 6 (APPLY_AURA)` / `effectapplyauraname1 = 23` / `effecttriggerspell1 = 7268` /
   `effectamplitude1 = 1000` with `effectimplicittargeta1 = 1 (TARGET_UNIT_CASTER)`; effect 2 is the
   `APPLY_AURA(4 = DUMMY)` at `TARGET_UNIT_ENEMY`. `spells::split_effects_by_caster_target`
   (`spells.rs:704`) puts effect 0 in the caster mask, so `land_spell` applies the periodic-trigger
   holder to the MAGE (`world.rs:25573-25588`).
2. **The tick really is armed.** `auras.rs:381-387` (`AURA_PERIODIC_TRIGGER`) pushes
   `(23, trigger = 7268, misc, 1000ms)` — the trigger spell id lands in the value slot.
3. **Nothing redirects or blanks it.** No `AuraScript` is bound to 5143/5144/5145/8416/8417/10211/
   10212/25345/15735/15790/22272 (`registry.aura_script` → `dispatch_aura_periodic_trigger` returns
   false; grep for those ids across `crates/` finds only the bonus-coefficient migration and doc
   comments). The two `continue` special cases ahead of the cast are Curse of Idiocy (1010) and
   Frost Trap Aura (13810) only.
4. **The self-cast is not filtered out.** `execute_cast` → `execute_cast_inner`
   (`cast_state.rs:1029`) has no friendly/self refusal: `spell_area_targets`/`spell_chain_targets`
   both decline for 7268, so the target list is `vec![caster]`; `spell_hit_result` on a self target
   only consults immunities; `land_spell` → the `school_damage > 0` arm calls
   `apply_damage(target = the mage, …, caster = the mage)` (`world.rs:25213`) and
   `begin_attack(caster, target)` with both sides the mage. So every missile lands on the mage.

**Why nobody reported it:** the population that casts spells on this server is bots, and the bot
mage never casts Arcane Missiles — `crates/playerbot/src/classes/mage/arcane.rs:8-11` delegates the
arcane spec to the frost levelling rotation precisely because the channel kept breaking. Real mage
carriers are therefore only human players, and the creature carriers are three EventAI rows.

### Reachability, measured 2026-08-01 (live `vanilla.spell_template`)

Periodic-trigger auras (`effectapplyauranameN = 23` with a non-zero `effecttriggerspellN`),
classified by the TRIGGERED spell's own `effectimplicittargeta1` — the column
`PickTargetsForSpellTrigger` switches on:

```
 periodic_triggers | enemy_or_unit | friend_or_caster | trigger_missing
-------------------+---------------+------------------+-----------------
               443 |            25 |              124 |               0
```

The 25 in the enemy/any-unit arm — the ones this finding is about — are: **Arcane Missiles ranks 1-8
(5143, 5144, 5145, 8416, 8417, 10211, 10212, 25345, all with a `spell_chain` row, i.e. player
ranks)**; the three creature Arcane Missiles copies 15735 / 15790 / 22272 (15790 in both
`creature_ai_scripts` and `creature_spell_list`, 15735 / 22272 in `creature_ai_scripts`); Mortal
Strike 9347, Fire Blossom 19636, Chains of Ice 22744 (all `creature_ai_scripts`); Initiate Secret
Technique 27672 (`creature_spell_list`); Frost Trap Aura 13810 (hunter — intercepted before the cast
by the Entrapment arm, so unaffected); and the remainder (1009, 1010, 11877, 12509, 13541, 13566,
21737, 22431, 28820) with no trainer / chain / AI row. Player-castable and reachable: the eight
Arcane Missiles ranks.

## Resolution (F6)

FIXED 2026-08-01. `trigger_target` (`crates/world-core/src/world/aura_state.rs:921`) ports the
`TARGET_UNIT_ENEMY` / `TARGET_UNIT` arm of `Aura::PickTargetsForSpellTrigger`: the tick is cast at
the trigger caster's current target, and at NOTHING (the tick is skipped) when that caster has no
target — mirroring `CastTriggeredSpell`'s `if (data.target) targets.setUnitTarget(data.target);`,
which leaves an enemy-targeted trigger with no unit to resolve. `current_target`
(`aura_state.rs:936`) is `Unit::GetTarget`: `MapData::unit_target` (a player's selection, a
creature's melee victim) filtered to a guid that still names a unit on this map.
`periodic_trigger_target` (`aura_state.rs:951`) resolves the triggered spell's effect-0 target A from
the spell store and applies upstream's `if (!triggerCaster) triggerCaster = triggerTarget;` fallback
(the holder stands in when the aura's caster has left the map). Call site:
`aura_state.rs:1070-1088`, replacing the unconditional `holder` argument to `execute_cast`.

Constants checked by number, not name (rule 3): `TARGET_UNIT_ENEMY = 6`
(`SpellTargetDefines.h:30`), `TARGET_UNIT = 25` (`:49`), `TARGET_UNIT_CASTER = 1` (`:25`), pinned by
`the_trigger_target_enumerators_match_the_upstream_enum`.

### Deliberate reduction, documented

Only the enemy/any-unit arm changes. The `TARGET_UNIT_FRIEND` / `TARGET_UNIT_CASTER` arm and the
location/script/default arm both keep the holder, which is what the port did for every mode before.
That is exact for the friend/caster arm's TARGET; it is a reduction in two named places:

- **The friend/caster arm's CASTER swap is not carried.** Upstream sets `triggerCaster = GetTarget()`
  as well, so a mob's debuff that triggers a friend/caster-targeted spell is re-cast BY the holder,
  not by the mob — which moves damage credit, threat and procs. 124 of the 443 periodic triggers take
  that arm. Left alone deliberately: it is a second, independent behaviour change with a wide blast
  radius, not the divergence this finding filed. Recorded below as an adjacent divergence.
- **The default arm's null target is expressed as the holder.** Upstream nulls `triggerTarget` and
  lets the triggered spell resolve its own implicit targets (`TARGET_LOCATION_CASTER_SRC`/`_DEST`,
  `TARGET_UNIT_SCRIPT_NEAR_CASTER`); the port has no null-target cast, and `execute_cast`'s own area
  and script-near-caster resolution already keys off the passed unit, so the ~294 spells in that arm
  are untouched by this fix.

### What the fix makes newly reachable (rule 4)

For the 25 enemy/any-unit carriers the per-tick `execute_cast` now runs against a hostile unit rather
than the holder, so the newly-live paths are the ordinary enemy-cast ones: `try_reflect`,
`spell_hit_result`'s avoidance/resist arms, `begin_attack` on both sides, `apply_spell_threat`, and
the `PROC_FLAG_DEAL_HARMFUL_SPELL` / `TAKE_HARMFUL_SPELL` proc pair — all against a real enemy
instead of a self-pair. The new `None` arm makes a tick a silent no-op; it is reachable for a caster
with no `UNIT_FIELD_TARGET`, which in this port includes a managed bot (only `CMSG_SET_SELECTION`
writes `sim.selections`, `world.rs:15496`, and a bot with no melee state has no fallback target). For
such a caster an Arcane Missiles tick now does nothing instead of self-damaging — upstream-consistent
given a null `GetTarget()`, and moot in practice since the bot mage does not cast it.

### Suspected upstream bug

None. `PickTargetsForSpellTrigger`'s default arm nulling the target looks lossy but is load-bearing
(the triggered spell re-resolves its own implicit targets), and the `if (!triggerCaster)
triggerCaster = triggerTarget;` fallback is reproduced as-is.

Resolution: no upstream bug is claimed here, so there is nothing to fix; the fallback is correct.

### Adjacent divergence found while fixing this — filed below as F7

## F7: the friend/caster periodic-trigger arm keeps the original caster [severity: minor]

Found 2026-08-01 while fixing F6, and deliberately not folded into it: F6 changed the
enemy/any-unit arm of the same upstream function, this is the other arm.

- C++: `Aura::PickTargetsForSpellTrigger` (`SpellAuras.cpp:832-857`) — when the triggered spell's
  effect-0 implicit target A is `TARGET_UNIT_FRIEND` or `TARGET_UNIT_CASTER`, it sets
  `triggerCaster = GetTarget()`, i.e. the trigger is cast BY the aura holder, not by whoever
  applied the aura.
- Rust: `crates/world-core/src/world/aura_state.rs` passes the aura's original `caster` to
  `execute_cast` on every tick, for both arms.
- Difference: for those triggers, kill credit, threat and proc attribution go to the unit that
  applied the aura rather than to the holder the tick actually came from. A mob's DoT that
  triggers a self-affecting spell on its victim credits the mob.
- Reachability: 124 of the 441 periodic triggers in `vanilla.spell_template` take this arm
  (re-measured 2026-08-01, live schema; F6's "443" counted the same 25 / 124 split, the total
  differs by two rows counted per-effect there and per-spell here). Which of those are
  player-reachable is not yet split out — do that before ranking it.
- Suggested fix: the same `periodic_trigger_target` shape F6 added, applied to the caster side —
  resolve the trigger's caster to the holder for the friend/caster target ids, keeping the
  `if (!triggerCaster) triggerCaster = triggerTarget;` fallback already reproduced.
- Resolution: see "## Resolution (F7)" below. Bullet added so the ledger parser sees the closure.

### Reachability, re-measured 2026-08-01 with the split F7 asked for

```
 periodic_triggers | enemy_or_unit | friend_or_caster | trigger_missing
-------------------+---------------+------------------+-----------------
               441 |            25 |              124 |               0
```

The 124 friend/caster carriers, split by the AURA spell's OWN effect-0 implicit target A — i.e. by
whether holder and caster can differ at all:

```
 aura_target_a | count      (1 = TARGET_UNIT_CASTER, 6 = _ENEMY, 21 = _FRIEND, 25 = TARGET_UNIT,
---------------+-------      22 = TARGET_LOCATION_CASTER_SRC, 38 = _SCRIPT_NEAR_CASTER, 0 = NONE)
             1 |    82
             6 |    19
            25 |    11
            22 |     6
            21 |     4
             0 |     1
            38 |     1
```

- **82 are self-applied** (`TARGET_UNIT_CASTER` on the aura itself): holder == caster, so the fix is
  a provable no-op for them.
- **42 are cross-unit**, and only for those does attribution actually move.
- **Player-reachable, of those 42 — 17**, by name: **552 Abolish Disease** (priest, `spellfamilyname
  = 6`, held right now by live characters in `character_spell`) and **2893 Abolish Poison** (druid,
  family 7, likewise held) — the two spells upstream's own comment on this arm names
  ("Abolish Disease / Poison confirms this"); **14253 Abolish Poison** (item-cast); **1515 Tame
  Beast** plus the twelve "Taming the Beast" quest spells 19597 / 19676-19686 (hunter, family 9);
  and **29519 Silithyst** (the PvP objective aura). A further **6** are boss auras a player is on the
  receiving end of: 18173 / 23620 Burning Adrenaline (Vaelastrasz) and 28618-28621 Web Wrap
  (Maexxna). The remaining 19 are creature-only (`creature_ai_scripts` /
  `creature_template_spells` rows, or unreferenced).

So the arm is not obscure: **every priest and druid on the server runs it on every Abolish tick.**

## Resolution (F7)

FIXED 2026-08-01. `trigger_caster` (`crates/world-core/src/world/aura_state.rs:934`) ports the
CASTER half of the same upstream function, and with it the initialisation the function depends on:
`Aura::TriggerSpell` opens `Unit* triggerCaster = triggerTarget;` — the aura HOLDER — and
`PickTargetsForSpellTrigger` overrides that in exactly one arm. So

- `TARGET_UNIT_ENEMY` (6) / `TARGET_UNIT` (25) → the aura's own caster, falling back to the holder
  when that caster has left the map (`if (!triggerCaster) triggerCaster = triggerTarget;`);
- `TARGET_UNIT_FRIEND` (21) / `TARGET_UNIT_CASTER` (1) → the holder (`triggerCaster = GetTarget()`);
- every other mode → the holder, because upstream's default arm nulls only the TARGET and leaves the
  caster at its initial value.

The friend/caster arm and the default arm therefore collapse to one answer in the port, which is why
no `TARGET_UNIT_FRIEND` constant is load-bearing here — noted in
`the_trigger_target_enumerators_match_the_upstream_enum`, which pins the two ids that are (6 and 25,
SpellTargetDefines.h:30 / :49, checked by number).

`periodic_trigger_target` became `periodic_trigger_cast` (`aura_state.rs:970`), returning the
`(caster, target)` pair; call site `aura_state.rs:1104-1120` passes `trigger_caster` to
`execute_cast` instead of the aura's `caster`.

**Scope note — the default arm is included deliberately.** F7 as filed named only the friend/caster
arm, but the default arm carries the identical divergence from the identical upstream statement (the
`triggerCaster = triggerTarget` initialisation), and splitting them would have left the same bug
filed twice. Filed as F8 below so the ledger has both.

### What this makes newly reachable (rule 5)

For the 42 cross-unit carriers the tick is now a SELF-cast (`caster == target == holder`) instead of
a cross-unit one. That closes paths rather than opening them: `begin_attack` on both sides,
`apply_spell_threat`, `try_reflect` and the harmful-spell proc pair no longer fire from the applier
for these triggers. It opens one: damage from such a trigger is now credited to the HOLDER, so a
kill by e.g. Burning Adrenaline's tick is a self-kill with no credit to the boss — which is exactly
what upstream does, and is recorded under "Suspected upstream bug" below rather than smoothed over.
For the 82 self-applied carriers nothing changes at all.

### Suspected upstream bug (F7)

`PickTargetsForSpellTrigger`'s friend/caster arm re-casts a HOSTILE trigger as its victim: a mob's
DoT whose trigger names `TARGET_UNIT_CASTER` becomes the victim damaging itself, so the mob loses
kill credit and the death is a suicide. Vaelastrasz's Burning Adrenaline (18173 / 23620) is the live
example. Replicated bug-for-bug.

Resolution: not an upstream bug, so the port keeps it and no code changed. Burning Adrenaline's
periodic trigger is 23619, an apply-aura on `TARGET_UNIT_CASTER` (effect 6, no damage), so the
holder casting it on itself is what the 1.12 data asks for. The explosion and the death are not this
arm at all: `Aura::HandlePeriodicTriggerSpell`'s removal case 18173/23620 (`SpellAuras.cpp:3106-3111`)
has the target cast 23478 (the AoE) and 23644 (instakill) on itself, on purpose ("kills himself/
herself (prevent durability loss)"). Abolish Disease / Poison, the arm's other carriers, need the
holder as caster. No UPSTREAM_BUGS entry.

## F8: the default periodic-trigger arm kept the original caster too [severity: minor] — **FIXED**

Found and fixed 2026-08-01 in the same pass as F7, filed separately so it is in the ledger.

- C++: `Aura::TriggerSpell` (`SpellAuras.cpp:945-956`) initialises `Unit* triggerCaster =
  triggerTarget;` where `triggerTarget = GetTriggerTarget()` is the aura holder.
  `PickTargetsForSpellTrigger`'s `default:` arm (`SpellAuras.cpp:849-855`) sets `triggerTarget =
  nullptr` and never touches `triggerCaster`, so a location / script-target trigger is cast BY the
  holder.
- Rust: the port passed the aura's original `caster` for that arm too.
- Difference: a location-resolved trigger (`TARGET_LOCATION_CASTER_SRC` / `_DEST`) measured its
  destination from the APPLIER's position rather than the holder's, and its damage/threat was
  credited to the applier. 275 of the 441 periodic triggers take this arm.
- Resolution: covered by `trigger_caster`'s `_ => holder` arm, `aura_state.rs:938`. Test:
  `a_location_targeted_trigger_is_also_cast_by_the_holder`.

### Transcripts (F7 + F8)

RED — `trigger_caster` written first with the PRE-FIX body (`aura_caster.unwrap_or(holder)` on every
arm, i.e. what the call site did), so the failure is a real assertion, not a missing symbol
(`cargo nextest run -p world-core -E 'test(/trigger_caster|_cast_by_the|departed_caster/)'`):

```
thread 'world::aura_state::tests::a_location_targeted_trigger_is_also_cast_by_the_holder'
panicked at crates/world-core/src/world/aura_state.rs:1895:13:
assertion `left == right` failed
  left: ObjectGuid(13)
 right: ObjectGuid(17379390962022744076)

thread 'world::aura_state::tests::a_caster_or_friend_targeted_trigger_is_cast_by_the_holder'
panicked at crates/world-core/src/world/aura_state.rs:1872:9:
assertion `left == right` failed
  left: ObjectGuid(17379390962022744075)
 right: ObjectGuid(10)

     Summary [   0.005s] 4 tests run: 2 passed, 2 failed, 1119 skipped
```

GREEN — after flipping the `_` arm to `holder`:

```
        PASS world-core world::aura_state::tests::a_caster_or_friend_targeted_trigger_is_cast_by_the_holder
        PASS world-core world::aura_state::tests::a_location_targeted_trigger_is_also_cast_by_the_holder
        PASS world-core world::aura_state::tests::an_enemy_targeted_trigger_is_cast_by_the_auras_caster
        PASS world-core world::aura_state::tests::a_departed_caster_leaves_the_holder_as_the_trigger_caster
        PASS world-core world::aura_state::tests::an_enemy_targeted_trigger_fires_at_the_casters_target
        PASS world-core world::aura_state::tests::an_any_unit_trigger_also_fires_at_the_casters_target
        PASS world-core world::aura_state::tests::an_enemy_targeted_trigger_with_no_target_lands_nowhere
        PASS world-core world::aura_state::tests::a_caster_or_friend_targeted_trigger_stays_on_the_holder
        PASS world-core world::aura_state::tests::a_location_targeted_trigger_keeps_the_holder
        PASS world-core world::aura_state::tests::the_trigger_target_enumerators_match_the_upstream_enum
     Summary [   0.016s] 19 tests run: 19 passed, 1106 skipped
```

Whole crate: `SQLX_OFFLINE=true cargo nextest run -p world-core` → `1120 tests run: 1120 passed,
14 skipped`; `SQLX_OFFLINE=true cargo clippy -p world-core --all-targets -- -D warnings` clean.

### Transcripts (F6)

RED — tests written first, against the unfixed code
(`cargo nextest run -p world-core -E 'test(/trigger/)'`):

```
error[E0432]: unresolved import `super::trigger_target`
    --> crates/world-core/src/world/aura_state.rs:1498:57
     |
1498 |         AURA_MOD_WATER_BREATHING, AURA_WATER_BREATHING, trigger_target, water_breathing_multiplier,
     |                                                         ^^^^^^^^^^^^^^ no `trigger_target` in `world::aura_state`
error: could not compile `world-core` (lib test) due to 1 previous error
```

GREEN — after the fix (the six new tests, shown inside the combined trigger+cancel selector):

```
        PASS [   0.003s] world-core world::aura_state::tests::an_any_unit_trigger_also_fires_at_the_casters_target
        PASS [   0.004s] world-core world::aura_state::tests::a_caster_or_friend_targeted_trigger_stays_on_the_holder
        PASS [   0.002s] world-core world::aura_state::tests::an_enemy_targeted_trigger_with_no_target_lands_nowhere
        PASS [   0.002s] world-core world::aura_state::tests::the_trigger_target_enumerators_match_the_upstream_enum
        PASS [   0.007s] world-core world::aura_state::tests::an_enemy_targeted_trigger_fires_at_the_casters_target
        PASS [   0.003s] world-core world::aura_state::tests::a_location_targeted_trigger_keeps_the_holder
     Summary [   0.008s] 22 tests run: 22 passed, 1090 skipped
```

Whole crate (`rustfmt --check` on `aura_state.rs`; `cargo nextest run -p world-core`, live DB —
`SQLX_OFFLINE=true` cannot build the crate while a concurrent agent's uncached `sqlx::query!` is in
flight):

```
     Summary [   0.249s] 1099 tests run: 1099 passed, 14 skipped
```

`cargo clippy -p world-core --all-targets -- -D warnings`: clean. (Two intermediate runs were red
inside `crates/world-core/src/world.rs` — a concurrent agent's half-applied `summon_corpse_linger`
move, no diagnostic ever in `aura_state.rs`; re-run to green once that file settled.)

# Acknowledged divergences
- Periodic damage stores the rolled value + spellmods at apply but does not fold
  `SpellDamageBonusDone`/`Taken` (spell power) — negligible at ≤12 and inside the deferred
  hit/resist scope.
- DOT ticks go through `apply_damage`, which applies absorb but not a partial-resist roll
  (SpellAuras.cpp:4561 `CalculateDamageAbsorbAndResist` does both). Partial resist is task #50
  (M4.p), deferred per UPSTREAM_SYNC.
- Periodic-heal threat-assist (SpellAuras.cpp:4734-4735) is N/A solo, as the M4I_AUDIT notes.
- `remove_aura` (world.rs:26202) is confirmed the single legal removal path: clears slot
  fields, refreshes modifiers when present, forgets persistence, dispatches fade side-effects;
  `expire`/`interrupted`/`absorb`-depletion all route through it or its `process_auras` twin.
- The C++ `HandleAuraModResistanceExclusive` (143) and `HandleModBaseResistance` (234) are
  higher-tier / not in the ≤12 set — EXPECTED-MISSING.
- Manager-singleton → owned `AuraBook`, GUID u64 → `ObjectGuid`, indexed fields via
  `crate::raw` are the prescribed idioms; behavior preserved.

# Deferred (tracked)
- Spell hit/resist rolls + partial resist on DOTs — task #50 (M4.p), per UPSTREAM_SYNC
  "Missing — every item has a planned owner".
- Talents/spellmods kinds 107/108 — task #51 (M4.q).
- Area auras beyond self — M7 (groups).

# Ledger & tag discrepancies
- M4I_AUDIT.md rows 101 / 137 / 133 are marked "★ … stat math" (implemented) but are not read
  by `refresh_aura_modifiers`/`recompute_max_vitals` (see F1). The ledger over-claims.
- crates/world-core/src/auras.rs:70-72: `AURA_POWER_BURN_MANA: u32 = 64` is mislabeled.
  Upstream `SPELL_AURA_POWER_BURN_MANA = 162` (SpellAuraDefines.h:297); value `64` is
  `SPELL_AURA_PERIODIC_MANA_LEECH` (SpellAuraDefines.h:199). CMaNGOS's `spell_template` row for
  21056 (Mark of Kazzak) does carry EffectApplyAuraName = 64, so the *number* matches the data
  the engine sees, but (a) the doc-comment/const name claim "POWER_BURN_MANA" is wrong, and
  (b) the implemented behavior (world.rs:13986 `power_burn_tick`: drain mana to nothing + deal
  the drained amount as damage to the holder) is the kind-162 behavior, whereas kind 64
  (PERIODIC_MANA_LEECH, SpellAuras.cpp:4740) drains mana TO THE CASTER and deals NO damage.
  Kazzak is level-60+ raid content (out of the ≤12 slice), so not a ≤12 finding, but the const
  name and the leech-vs-burn behavior should be reconciled or the const renamed
  `AURA_PERIODIC_MANA_LEECH` with the Kazzak damage handled by its AuraScript.

# Out of scope
None encountered (no Eluna/PlayerBot/SOAP/AHBot/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: HandlePeriodicDamage, HandlePeriodicHeal, HandlePeriodicLeech,
  HandlePeriodicEnergize, PeriodicTick (all arms), HandleAuraModStat, HandleAuraModIncreaseHealth,
  HandleAuraModResistance, HandleModResistancePercent, HandleAuraModResistanceExclusive,
  SpellAuraHolder apply/remove lifecycle — all read and mapped via the module-level
  `upstream:` tag on auras.rs and the function-level tags in world.rs.
  Mapped: damage/heal/energize/trigger ticks, MOD_STAT, MOD_RESISTANCE (flat), MOD_ATTACK_POWER,
  apply/refresh/expire/interrupt/remove lifecycle, absorb. Not mapped (findings/expected-missing):
  kinds 101/137/133 (F1), MOD_RESISTANCE_EXCLUSIVE (143, higher tier), MOD_BASE_RESISTANCE (234).
- HandlePeriodicLeech (53) / HealthFunnel (62): not modeled as a distinct kind (no ≤12 spell;
  not claimed in M4I_AUDIT) — EXPECTED-MISSING, not a finding.
- Delegated (wow_srp/gtker): none — auras are hand-rolled engine state, not a wire-message
  delegation. No golden-byte concern in this slice (slot field writes go through crate::raw,
  outside this slice's scope).
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib auras::` — 5 passed, 0 failed.

## Resolution
FIXED in commit (this) 2026-06-14: F1 — percent kinds 137 (MOD_TOTAL_PCT_STAT), 101 (MOD_RESISTANCE_PCT), 133 (MOD_INCREASE_HEALTH_PCT) now applied as TOTAL_PCT after the flat sum in refresh_aura_modifiers / recompute_max_vitals (new pct_mod helper). F2/others minor, open.

## Resolution (const mislabel)
FIXED 2026-06-14: aura 64 renamed `AURA_PERIODIC_MANA_LEECH` (auras.rs) / `PERIODIC_MANA_LEECH` (world.rs), matching SpellAuraDefines.h:199. The tick (`power_burn_tick` → `mana_leech_tick`) no longer deals damage — kind 64 is a pure mana drain upstream; Mark of Kazzak's empty-mana damage is its detonation (21058) cast by the `MarkOfLordKazzak` AuraScript, unchanged. Remaining faithful gap (documented in code): the reference transfers `drained × EffectMultipleValue` to the caster and adds `gain × 0.5` threat — not modeled (multiplier not loaded; Kazzak's caster side is unobservable). Test renamed `mana_leech_parses_as_a_periodic_drain`.

## Resolution (F2 + F3 + F4)
FIXED 2026-06-14:
- **F2** — `refresh_aura_modifiers` now reads resistances (flat MOD_RESISTANCE and MOD_RESISTANCE_PCT) via `modifier_total_masked`, so a multi-school resistance aura updates every set school's displayed field, matching the combat-time `victim_resistance` path and `HandleAuraModResistance`'s `misc & (1<<i)` loop.
- **F3** — `modifier_total`'s all-sentinel broadened from `m == -1` to `m < 0`, so an all-stats aura encoded with −2 (not just −1) is counted, per `HandleAuraModStat`'s `m_miscvalue < 0`. Test: `negative_misc_stat_modifier_counts_for_every_stat`.
- **F4** — the `PERIODIC_ENERGIZE` tick now matches the `misc` power type against the holder's pool (0 mana / 1 rage / 3 energy) and is a no-op on a mismatch, mirroring the drink (MOD_POWER_REGEN) path and `HandlePeriodicEnergize`'s `GetMaxPower(power)==0` break.

**F5 FIXED (2026-06-14)**: the `.max(1000)` floor is gone from both periodic arms in `parse_aura_effects` (the damage/heal/energize/mana-leech group and the periodic-trigger arm); each now ticks at the raw `EffectAmplitude` and only pushes a periodic entry when `amplitude > 0`, so the floor's old double-duty as a 0-amplitude guard is preserved without slowing sub-second DOTs/HOTs. Matches `Aura::PeriodicTick` (driven by amplitude, no minimum). The `MOD_REGEN`/`MOD_POWER_REGEN` arm keeps its separate 5000ms food/drink default for amplitude 0. Test: `auras::tests::periodic_interval_uses_the_raw_amplitude`.

## Resolution — periodic spell power (2026-06-14)
The acknowledged divergence "periodic damage/heal does not fold SpellDamageBonusDone/Taken/HealingBonusDone (spell power)" is now closed, enabled by the spell-power coefficient system (`SpellTemplate.bonus_coefficient`, computed with the DOT damage type for periodic effects). `apply_spell_auras` folds `benefit × coeff × level_penalty` into each periodic damage/heal value at apply (mirroring how the rolled value + spellmods are already stored at apply): PERIODIC_DAMAGE uses MOD_DAMAGE_DONE (caster) + MOD_DAMAGE_TAKEN (target), PERIODIC_HEAL uses MOD_HEALING (caster). The DOT coefficient already distributes the bonus across ticks (its DotFactor divides by tick count), so the per-tick stored value is correct. Shared `spell_power_delta` helper with the direct-damage path. Partial-resist on DOT ticks remains the only deferred periodic item (task #50 scope). Test: `world::tests::spell_power_delta_folds_benefit_coeff_penalty`.
