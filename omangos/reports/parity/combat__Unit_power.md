---
area: combat
slice: combat__Unit_power — Unit::ModifyPower / SetPower / SetPowerType, EnergizeBySpell (+ SMSG_SPELLENERGIZELOG), Creature::RegenerateAll/RegenerateHealth/RegeneratePower, POWER_* indexing
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F2/F3/F4 resolved, F2 re-verified 2026-08-03; F1 still OPEN — the OOC regen tick landed but `Creature::RegeneratePower`'s in-combat/controlled mana arm and `RegenerateHealth`'s player-controlled 13 % split are unmodelled)
checked: 2026-06-15
---

# Summary
The wire-facing primitives are faithful: SMSG_SPELLENERGIZELOG field order and the
gtker `Power` enum discriminants (Mana=0/Rage=1/Focus=2/Energy=3/Happiness=4) match
1.12 exactly, the shapeshift power-type byte swap (UNIT_FIELD_BYTES_0 offset 24, form
power reset to 0, druid mana restore) is a clean port, and the energize/power clamp
arithmetic matches ModifyPower for the positive (energize) case. The serious gap is
that **there is no periodic creature health/power regen tick at all**. C++ runs
`Creature::RegenerateAll` every `REGEN_TIME_FULL_UNIT` (5000 ms), healing out-of-combat
creatures by `maxValue/3` per tick (to full over ~15 s) and refilling creature power;
the Rust port has only an *instant snap-to-full on evade*, so a creature that leaves
combat any other way (its target/attacker dies → `end_attack`) never recovers HP, and
creature power is never regenerated. Two further behavioral gaps exist in the direct
EFFECT_ENERGIZE path: the energize power type is taken from the target's class instead
of the spell's `EffectMiscValue`, and the `EnergizeBySpell` threat-assist + the
level-scaled special-case spells are absent.

# Findings

## F1: No periodic creature health/power regen tick — only an evade snap [severity: major]
- C++: `src/game/Entities/Creature.cpp:799-891` (`Creature::RegenerateAll`,
  `RegeneratePower`, `RegenerateHealth`). Every `REGEN_TIME_FULL_UNIT` = 5000 ms
  (`src/game/Entities/Unit.h:1006`) a creature out of combat (`!IsInCombat() ||
  IsEvadeRegen()`) heals by `maxValue/3` (`RegenerateHealth`, line 888) and regenerates
  its power (`RegeneratePower`: mana `maxValue/3` when not controlled/in-combat, energy
  `+20*rate`, focus `+24*rate`). A creature healed gradually, to full over ~3 ticks.
- Rust: `crates/world-core/src/world.rs` — the only creature HP recovery is the evade
  snap at `world.rs:22411-22422` (`evade()`), which sets HP to full **instantly** when
  `regenerates_health`. There is no `regenerate_creatures`/`RegenerateAll` analogue:
  `update_tick` at `world.rs:12213-12216` calls only `regenerate_players()` on the
  `REGEN_EVERY_TICKS` cadence; `regenerate_players` (`world.rs:13493`) iterates players
  only. No creature power regen exists anywhere (search `RegeneratePower`/creature regen
  returns nothing).
- Difference: concrete divergence — a creature that *wins* a fight (its target dies)
  exits combat through `end_attack` (`world.rs:13907`, `16245`), which restores no
  health. In C++ that creature heals to full out of combat within ~15 s; in the Rust
  port it stays at its post-fight HP indefinitely until something forces an evade. A
  player pulling such a damaged creature gets a wounded mob in Rust, a full-HP mob in
  C++. Separately, energy/focus creatures (and OOC mana creatures) never refill their
  power pool, so a creature drained of mana/energy stays drained.
- Suggested fix: add a `regenerate_creatures` pass on a 5 s cadence that mirrors
  `RegenerateAll` — heal OOC (or evade-regen) creatures gated on `regenerates_health`
  by `max_health/3` per tick (not snap-to-full), and regenerate creature power by power
  type. The evade snap-to-full can remain as the documented evade approximation, but the
  routine OOC heal must not depend on an evade firing.
- Status 2026-08-03: NOT RESOLVED - the fix is partial, and the ledger row's own note says so ("Partial fix = OPEN"). Verified the out-of-combat half did land: `regenerate_creatures` (`crates/world-core/src/world.rs`) heals `(max_health / 3).max(1)` per beat to a non-fighting `regenerates_health` creature - not a snap to full - driven on `CREATURE_REGEN_EVERY_TICKS = 10` x `TICK_INTERVAL = 500 ms` = the 5 000 ms `REGEN_TIME_FULL_UNIT` (Unit.h:1006), and `regenerate_creature_power` + `creature_mana_regen` run the mana half behind `creature_regenerates_power` (REGEN_FLAG_POWER_IN_COMBAT 0x4 in combat, REGEN_FLAG_POWER 0x8 otherwise); `creature_regenerates_a_third_of_its_mana_out_of_combat` and `creature_power_regen_gate_switches_bit_on_combat` are green (`cargo nextest run -p world-core` 2026-08-03). Two arms of `Creature::RegeneratePower` / `Creature::RegenerateHealth` (Creature.cpp:813-891) remain unmodelled. (1) The in-combat/controlled mana arm `sqrt(intellect) x OCTRegenMPPerSpirit() x Rate.Mana / 5 x timerMultiplier`, together with its zero-result fallback `addValue = (GetMaxPower(POWER_MANA) / 20) / 5 x timerMultiplier` (= maxMana/20 on a 5 s beat) for a non-pet, non-player-controlled creature. `creature_mana_regen`'s doc comment justifies the omission with "this port carries no intellect or spirit on a creature", but the inputs do exist: `vanilla.creature_template_classlevelstats` carries `intellect` and `spirit` columns (checked live 2026-08-03), and `Unit::OCTRegenMPPerSpirit` (Unit.cpp:12222) returns non-zero for unitclass 2 (paladin, `spirit/5 + 15`) and 8 (mage, `spirit/4 + 12.5`), which is 1 559 of the 10 384 live `creature_template` rows (unitclass histogram 2026-08-03: 1 -> 8 825, 2 -> 1 075, 8 -> 484) - so every caster mob currently regenerates no mana at all while fighting, and the maxMana/20 fallback needs no stats to port. (2) `Creature::RegenerateHealth`'s `addvalue = IsPlayerControlled() ? maxValue * 0.13 : maxValue / 3` split: `regenerate_creatures` always heals a third, so a charmed/enslaved creature heals 33 % where upstream heals 13 %. The energy (`20 x rate`) and focus (`24 x rate`) arms are genuinely unreachable - no live `creature_template` row has unitclass 4, and focus is the pet pool handled on its own beat.
- Status 2026-08-04: **two of the three residuals landed; the mana arm (a) remains.** The headline
  "no periodic creature regen tick at all" is long stale — `regenerate_creatures` runs on
  `REGEN_TIME_FULL_UNIT` 5000 ms. What was left was (a) the in-combat mana arm, (b) the
  player-controlled health split, (c) an invented `.max(1)`. **(b) and (c) are now fixed**; they
  needed no new column and so were separable from (a), which does.
  **(b) landed on the RAW `UNIT_FLAG_PLAYER_CONTROLLED` bit, and an earlier spec's advice to route
  it through this port's `player_controlled()` helper was INVERTED — following it would have added a
  divergence.** `Creature::RegenerateHealth`'s 13% arm can never see a pet or guardian upstream,
  because `Pet` overrides BOTH regen entry points: `Pet::RegenerateAll` (`Pet.cpp:698`, a 4000 ms
  beat) and `Pet::RegenerateHealth` (`Pet.cpp:2233`, switching on `m_petType`). Every
  player-controlled summon in `SpellEffects.cpp` is a `Pet*` except the totem. So upstream's
  `IsPlayerControlled()` — literally `HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_PLAYER_CONTROLLED)`,
  `Unit.h:1437` — discriminates over exactly two populations here: player-cast totems and
  charmed/possessed non-pet creatures. That is precisely the set this port sets the bit on (the totem
  summon and the charm apply), and measured, **0 of 10,384 `creature_template` rows pre-seed it**, so
  there is no third population. `player_controlled()` is a superset that also answers true for
  warlock pets, hunter pets and guardians.
  **(c)'s floor was invented and is measurably unreachable** — `Creature.cpp:891` is a bare
  `ModifyHealth(addvalue)` which no-ops on 0, and the smallest `basehealthexp0` is 40, so
  `max_health / 3` is never 0 in live data. Removed as fidelity, not as a behaviour change.
  Reach for (b): **94 totem templates** (all regenerating) and **746 `character_spell` rows** for the
  six Mind Control / Enslave Demon ranks. A dropped totem or an enslaved demon healed 33% per 5 s
  where upstream gives 13%.
  Pinned by `a_player_controlled_creature_regenerates_thirteen_percent`. **The spec's own expected
  value was wrong and the test caught it**: `0.13f` is `0.12999999523162842`, so `900 * 0.13f` is
  `116.99999237060547` and the `uint32` cast truncates to **116**, not the 117 exact arithmetic
  gives. Reproducing the f32 operand is what makes this match — computing `900 * 13 / 100` in
  integers would be off by one. Mutation-checked: dropping the 13% arm fails exactly one of
  world-core's 1,646 tests.
- **(a) is still open and its blocker is now costed.** It needs `intellect`/`spirit` on the creature,
  which means six `sqlx::query!`/`query_as!` macros and therefore `.sqlx` entries — and
  `cargo sqlx prepare` is banned here. The runtime-`query_as` alternative was evaluated and
  **rejected**: two of the six select six same-typed `i32` columns in a row, where a positional tuple
  would silently bind spirit into base_armor with no compile error and no DB error, and the other
  four are 65-76-column anonymous records. Hand-authoring the six entries is the recommended route
  and the recipe is verified (filename and `"hash"` are both `sha256(query_text)`; serialization is
  `json.dumps(d, indent=2) + "\n"`, round-tripped byte-for-byte).
  **Do not land the `maxMana/20` fallback on its own.** It is gated on `addValue == 0`, which needs
  `intellect == 0`, and measured that is **0 rows** in live data — while shipping it standalone would
  give all 1,553 caster templates `maxMana/20` where upstream gives them the sqrt formula, e.g. 159
  vs 339 per beat for a level-40 mage mob: a 2.1x error.
  Two sub-claims the finding never named and (a) must carry: `IsUnderLastManaUseEffect()`
  (`Unit.h:2255`, a 5000 ms suppression) has no analogue here, and the two power-regen aura loops run
  AFTER the switch unconditionally, so a creature in combat holding one currently gets nothing.

- Resolution (2026-08-04): **arm (a) lands; `#F1` closes.** The in-combat/controlled mana arm is
  ported with its fallback, and the blocker that held it dissolved on re-examination.
  **The `.sqlx` blocker did not exist as costed.** The previous note said six `query!`/`query_as!`
  macros would need widening. Only **two** queries touch `creature_template_classlevelstats`
  (`load_class_level_stats`, `fetch_class_level_stats`), and both are converted to runtime
  `sqlx::query` reading columns **by NAME** through `try_get` — which is not positional and
  therefore cannot transpose `spirit` into `base_armor`, the exact hazard that got the runtime route
  rejected before. Ten columns, no `.sqlx` entry, no hand-authored hash, and `cargo sqlx prepare`
  never run. The two now-orphaned entries were located by `sha256(old query text)` and deleted.
  **The `IntellectMultiplier`/`SpiritMultiplier` side-map was measured away rather than built.**
  Upstream scales both attributes by them, but **all 10,384 `creature_template` rows carry exactly
  `1` for both** — min equals max — so threading two more columns through the 65-to-76-column spawn
  queries and the spawn context would have been dead code. Recorded at the resolver so a future
  dataset has an obvious home for it.
  **A correction to the previous Status line, and it matters for the numbers**: it quoted
  `OCTRegenMPPerSpirit` as "paladin `spirit/5 + 15`, mage `spirit/4 + 12.5`" and dropped the
  `addvalue /= 2.0f` tail. Every figure in its worked example is nevertheless right, because 339 was
  computed with the halving — but a port written from the quoted coefficients would have doubled
  every caster mob's regen.
  **Two corrections to the "0 rows" claim for the fallback.** There are **21** rows with
  `intellect = 0` (levels 64-70), not zero — but the fallback stays unreachable for a caster because
  no caster template has `maxlevel >= 64` (the maximum is 63). And `addValue == 0` has a *second*
  cause the finding never named: `OCTRegenMPPerSpirit` has no warrior or rogue arm, so those classes
  return 0 and DO reach the fallback. Both are ported and pinned.
  **A hazard nothing in the backlog named: `Pet::RegenerateAll` (`Pet.cpp:698`) overrides this whole
  routine on a 4000 ms beat with `timerMultiplier` 4.** Every warlock minion is a mana creature (Imp
  unitclass 8, the rest 2), so landing arm (a) naively on the 5000 ms beat would have credited every
  pet 25% too much. Pets are excluded at the caller, and the fallback's own `!IsPet()` guard is
  ported separately.
  The old code's `|| combat_or_controlled` early return folded a branch SELECTOR into a guard, and in
  doing so skipped **both aura loops** — which upstream runs after the switch unconditionally. So a
  creature fighting while holding a mana-regen aura regenerated 0, which is the second sub-claim the
  finding asked arm (a) to carry. The first, `IsUnderLastManaUseEffect()`, is confirmed to have no
  analogue: `sim.last_mana_use` exists but `pay_cast_cost` is player-gated, so a creature never
  stamps it and the 5000 ms suppression can never fire. Recorded, not approximated.
  Reach: **1,553 of 10,384 caster templates over 9,279 of 62,234 live spawns (14.0%) across 31 maps**
  regenerated zero mana while fighting.
  Pinned by `a_fighting_caster_mob_regenerates_mana_from_its_intellect_and_spirit`. Expected values
  computed exactly in f32, not sampled: a level-40 mage mob (`intellect = spirit = 163`,
  `maxmana = 3191`) gets `sqrtf(163) = 12.767145156860352` × `(163/4 + 12.5)/2 = 26.625` =
  `339.92523193359375` → **339**; the paladin coefficient gives **303**; the warrior fallback gives
  `3191/20 = 159`. **The "integer division" claim needed its own case to be true**, because
  truncation alone makes integer and float division agree — it is only observable through a percent
  aura applied afterwards (159 × 1.5 = 238, where a float 159.55 would give 239), and that case is
  asserted. Mutation-checked three ways: dropping the `/2.0` tail, restoring the early return, and
  making the fallback division float each fail exactly this test. Workspace 4,138 passing.
  **NOT LIVE-VERIFIED**: the observable is a caster mob no longer running dry mid-fight.

## F2: Direct EFFECT_ENERGIZE ignores EffectMiscValue power type and applies to primary pool only [severity: minor]
- C++: `src/game/Spells/SpellEffects.cpp:2082-2127` (`Spell::EffectEnergize`). Reads
  `Powers power = Powers(EffectMiscValue[eff_idx])`, validates `0 <= misc < MAX_POWERS`,
  gates on `unitTarget->GetMaxPower(power) == 0`, then calls `EnergizeBySpell(..., power)`
  which both logs and `ModifyPower`s that specific pool.
- Rust: `crates/world-core/src/world.rs:15487-15504`. The direct energize adds
  `outcome.energize` straight into `player.power` (the target's primary pool) and the
  log derives its power from `power_kind(player.class)` (`update.rs:2144-2163`),
  ignoring the spell's misc value entirely. (Note the *periodic* energize at
  `world.rs:16041-16058` correctly reads the misc value and matches the pool — only the
  direct path diverges.)
- Difference: an energize whose `EffectMiscValue` names a pool other than the target's
  primary power (e.g. a mana-restore consumable used by a Rogue, or any cross-pool
  energize) applies to and logs the wrong pool. For the common case where misc == the
  class's primary power the behavior is identical.
- Suggested fix: thread `EffectMiscValue` into the energize outcome and select the pool
  from it (gate on `max_power(pool) == 0`), passing the correct `Power` to
  `spell_energize_log` rather than re-deriving from class.
- Resolution: the direct energize ignored `EffectMiscValue` and always added to the target's primary pool, logging a power byte re-derived from the class. The misc value now rides the cast outcome - `CastOutcome::energize_power` in `crates/world-core/src/spells.rs`, set from `spell.misc_value[i]` in the effect walk - and the direct arm inside `land_spell` (`crates/world-core/src/world.rs`) gates on it: `match power_kind(player.class) { Mana => energize_power == 0, Rage => == 1, Energy => == 3 }`, so an energize naming a pool the target's class does not use is a no-op and the class-derived log byte is correct on every landing. That match is `Spell::EffectEnergize`'s `if (unitTarget->GetMaxPower(power) == 0) return;` plus its `EffectMiscValue < 0 || >= MAX_POWERS` early return, both re-read against the oracle (SpellEffects.cpp:2082-2127) on 2026-08-03. Pinned by `energizing_an_ally_in_combat_draws_the_attackers_threat` and `the_level_scaled_energize_spells_shed_power_past_their_design_level` (`cargo nextest run -p world-core --run-ignored all -E 'test(/energiz/)'` green 2026-08-03). The Furor shapeshift-pool grant stays out of scope per the report's own acknowledgement.

## F3: EnergizeBySpell threat-assist and level-scaled energize specials absent [severity: minor]
- C++: `src/game/Entities/Unit.cpp:7234-7241` (`EnergizeBySpell`) — after ModifyPower,
  `victim->getHostileRefManager().threatAssist(this, damage * 0.5f *
  GetSpellThreatMultiplier(spellInfo), spellInfo)`. Plus `EffectEnergize`
  (`SpellEffects.cpp:2095-2118`) level-scales spells 9512 / 24571 / 24532 and no-ops
  5530 for rogues.
- Rust: `crates/world-core/src/world.rs:15487-15504` — energize adds power and sends the
  log, with no threat assist and none of the special-case spell handling.
- Difference: energizing a hostile target generates no threat in Rust (relevant for the
  rare hostile-energize/mana-drain-style effects), and the four special-cased spells
  energize the wrong (un-scaled) amount or fire when they should no-op.
- Suggested fix: add the 0.5×threat-multiplier assist in the energize path and port the
  four spell-id special cases into the energize value computation.
- Resolution: FIXED, together with `spells__SpellEffects_apply_energize#F2` — one site, two finding ids.
  `Unit::EnergizeBySpell` (`Unit.cpp:7240`) runs the same `threatAssist` the heal path does, but on the
  REQUESTED amount rather than the gain (`ModifyPower` clamps internally) — unlike the heal, which
  passes `gain`. Added beside the energize apply in `land_spell`.
  The finding's other half also landed: `spells::energize_amount` ports all four `EffectEnergize`
  adjustments (`SpellEffects.cpp:2092-2121`) — the 9512/24571/24532 level scaling and the 5530 rogue
  no-op.
  RED: removing the `threat_assist` call fails `energizing_an_ally_in_combat_draws_the_attackers_threat`.

## F4: regenerates_health gate omits ALLOW_INTERACTION_WHILE_IN_COMBAT exclusion [severity: minor]
- C++: `src/game/Entities/Creature.h:835` — `IsRegeneratingHealth()` is
  `(RegenerateStats & REGEN_FLAG_HEALTH) != 0 && !HasFlag(ALLOW_INTERACTION_WHILE_IN_COMBAT)`.
- Rust: `crates/world-core/src/entities.rs:963` (and the mirrors at `:4162`, `:4346`) —
  `regenerates_health: row.regeneratestats & 0x2 != 0`, with no
  `ALLOW_INTERACTION_WHILE_IN_COMBAT` (a `creaturetypeflags` bit) exclusion.
- Difference: a creature carrying both REGEN_FLAG_HEALTH and the interaction-in-combat
  type flag would be treated as health-regenerating in Rust but not in C++. Few creatures
  carry the flag; `type_flags` is already loaded (`entities.rs:965`) so the data is
  available. Currently only affects the evade snap (F1), so impact is bounded.
- Suggested fix: fold the type-flag check into `regenerates_health` (and into the future
  creature-regen tick from F1).
- Resolution: FIXED — `regenerates_health(regenerate_stats, type_flags)`
  (`entities/creature_stats.rs:939`) now carries the exclusion, wired into all three literal sites
  (`creature_stats.rs:884`, `entities/world_load.rs:429`, `:838`; reached there by the sibling-module
  `use super::creature_stats::regenerates_health`, so no shared-file edit was needed). Constants
  checked BY NUMBER, not by name: `REGEN_FLAG_HEALTH = 0x002` (`Creature.h:426` — note `0x001` is
  the adjacent `REGEN_FLAG_HEALTH_IN_COMBAT`), and `ALLOW_INTERACTION_WHILE_IN_COMBAT = 0x00040000`
  in **`CreatureTypeFlags`** (`CreatureDefines.h:302`), which `HasFlag` reads off
  `CreatureInfo::TypeFlags` (`Creature.h:204-207`) — the `creaturetypeflags` column, not
  `staticflags`. Matches `Creature.h:835`. Pinned by
  `regenerating_health_is_vetoed_by_allow_interaction_while_in_combat`, seen red first, which also
  asserts the adjacent bits do not open or veto the gate (`0x001`/`0x008` on the regen mask;
  `0x0002_0000` USE_MODEL_COLLISION_SIZE and `0x0008_0000` COLLIDE_WITH_MISSILES on the type mask).
- Reachability, measured 2026-08-02 — **zero today**, correcting the note above that this gate is
  live in ordinary play. `creature_template` has 10,354 rows with REGEN_FLAG_HEALTH and **0** with
  `creaturetypeflags & 0x40000`; `staticflags3 & 0x40000`, which upstream folds into TypeFlags
  (`ObjectMgr.cpp:853`), is also 0 rows. The flag is a vehicle/siege concept with no vanilla data,
  so this changes no creature's behaviour today and arms the gate for future or plugin data.
  Fixed regardless: reachability sets priority, never existence.

# Acknowledged divergences
- Evade snap-to-full is the documented intentional approximation of out-of-combat regen
  ([[m4b-threat-eventai]] / the evade comment at `world.rs:22411-22413`). It is faithful
  as far as it goes; F1 only flags that it is the *sole* HP-recovery path and that the
  routine periodic OOC heal is missing.
- Shapeshift power-type swap (`world.rs:30545-30640`, `set_power_type_byte`
  `world.rs:30739-30759`): UNIT_FIELD_BYTES_0 power byte at offset 24, cat/bear form
  power reset to 0, druid mana restore on leave — matches `Unit::SetPowerType`
  (`Unit.cpp:6184-6219`) and `HandleAuraModShapeshift`. The Furor-talent starting-power
  grant is correctly noted as out of scope of the base reset.
- SMSG_SPELLENERGIZELOG: gtker layout (victim packGUID, caster packGUID, spell u32,
  power u32, damage u32) matches `Unit::SendEnergizeSpellLog` (`Unit.cpp:7212-7221`)
  byte-for-byte; delegation verified.
- Energize power clamp `(power + energize).min(max_power)` matches `ModifyPower` for the
  positive case (`Unit.cpp:8417-8446`); player power is unsigned and never driven
  negative here.

# Deferred (tracked)
None of these gaps appear under a "Missing — owners" entry in UPSTREAM_SYNC.md for the
Combat row. The KNOWN note explicitly asks to "verify the actual regen TICK exists and
matches RegenerateHealth (creatures regen to full out of combat at the reference's
cadence), not just the evade snap" — F1 is the answer: the tick does not exist. F1 is
therefore an **untracked gap**, not a deferred item.

# Ledger & tag discrepancies
- The KNOWN note's framing ("Creature OOC health regen was just gated on
  creature_template.regeneratestats") describes the gate but the ledger should record
  that the gate currently guards only the *evade snap*, not a periodic regen tick — the
  periodic `RegenerateAll` analogue is absent (F1). UPSTREAM_SYNC.md's Combat row should
  not claim creature OOC regen is ported beyond the evade approximation.
- No provenance tag was found for any of `ModifyPower` / `SetPower` / `EnergizeBySpell`
  on the Rust side (the searches in RUST_HINT returned nothing). The power-modify logic
  is inlined at call sites (`world.rs:15490`, `:16052`) rather than centralized and
  tagged. Not a behavioral finding, but the ledger/tag coverage for these primitives is
  effectively zero — a future centralization should carry the
  `// upstream: classic/.../Unit.cpp [ModifyPower]` tag.
- The energize-log power-from-class shortcut (`update.rs:2151-2155`, `power_kind`) has no
  tag pointing at `EffectEnergize`/`EnergizeBySpell`; it silently substitutes class for
  EffectMiscValue (F2).

# Out of scope
- LuaEngine/Eluna POWER_* documentation in `src/game/LuaEngine/...` (do-NOT-port).
- Pet happiness power (POWER_HAPPINESS) UpdateDamagePhysical side-effect in
  `Unit::SetPower` — pets are minimally modeled ([[m4s-minimal-pets]]); not part of this
  power-primitive slice.

# Coverage
- C++ symbols in slice: ModifyPower, SetPower, SetMaxPower, SetPowerType, EnergizeBySpell,
  SendEnergizeSpellLog, EffectEnergize, Creature::RegenerateAll/RegeneratePower/
  RegenerateHealth, IsRegeneratingHealth/IsRegeneratingPower, POWER_* indexing (11
  symbols + the REGEN_* constants). Mapped via behavior to Rust call sites: SetPowerType
  (shapeshift), EnergizeBySpell/SendEnergizeSpellLog (energize path), EffectEnergize
  (direct + periodic), RegenerateHealth (evade snap), IsRegeneratingHealth
  (regenerates_health). Missing in Rust: RegenerateAll/RegeneratePower (no periodic
  creature tick — F1), the EnergizeBySpell threat assist + special-case spells (F3).
  Provenance-tagged: none of the power primitives carry an `upstream:` tag.
- Delegated (wow_srp/gtker): SMSG_SPELLENERGIZELOG layout + `Power` enum discriminants —
  verified against C++ (Power 0/1/2/3/4 == POWER_MANA/RAGE/FOCUS/ENERGY/HAPPINESS); field
  order matches `SendEnergizeSpellLog`. Golden test status: NONE found
  (`crates/world-core`, `crates/wire`) — minor (non-movement/non-auth opcode).
- Player power/health regen and rage-from-damage: cross-checked, not re-audited
  (entities__Player_regen.md, combat__Unit_DealDamage.md) — no overlap.
- Tests run: none (read-only audit; no source touched).
