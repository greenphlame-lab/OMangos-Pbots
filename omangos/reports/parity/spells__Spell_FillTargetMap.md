---
area: spells
slice: spells__Spell_FillTargetMap (FillTargetMap / SetTargetMap enemy-AoE + chain + caps + friend/foe gating; CheckTarget; SpellRadius lookup)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARTIAL (F1/F2/F4 FIXED and verified 2026-08-03; F3 OPEN — the max-range fallback landed but
  SPELLMOD_RADIUS is still unplumbed and the sweep that closed it measured SPELLMOD_HASTE by mistake;
  F5 OPEN — chain hops use a 2D metric and no line-of-sight test)
checked: 2026-06-15
rechecked: 2026-08-03 (ledger-evidence audit)
---

# Summary
The implemented surface is the enemy-AoE-at-src/dest target set, gathered around the
caster or the struck unit, hostility-filtered, alive-filtered, and capped to a random
subset. That set is faithful to the C++ `SCHEME_RANDOM` path for plain enemy AoE: the
default filtering scheme for AoE enumerators is `SCHEME_RANDOM` (SpellTargets.h:50), and
the Rust random-truncate (`shuffle` + `truncate`) matches `Spell::FilterTargetMap`'s
`SCHEME_RANDOM` erase-at-`urand` loop, including the "keep a random subset, not the
nearest N" semantics the Rust comment claims. The combat-reach radius pad and the
combat-reach distance gating are present and broadly correct. The findings are: (1) chain
targets are entirely unimplemented — chain spells (Chain Lightning, Cleave, Multi-Shot)
land only on the single resolved target instead of jumping to `EffectChainTarget` nearby
units via `SCHEME_CLOSEST_CHAIN`; (2) the AoE distance test is 2D (`horizontal_distance`)
where C++ uses 3D (`GetDistance(x,y,z, DIST_CALC_NONE)`); (3) the radius-less fallback is a
hardcoded 5.0 yd where C++ falls back to the spell's max range and applies `SPELLMOD_RADIUS`;
(4) the combat-reach pad condition over-pads player-controlled creature targets. The rest of
the per-`TargetIndex` enum cases (party/raid, friend AoE, cone, script-target, dynobj,
location-dest variants) are outside the <=12-content implemented surface and are
KNOWN-bounded, not findings.

# Findings

## F1: Chain targets are not implemented [severity: major]
- C++: src/game/Spells/Spell.cpp:537-554 (`FillTargetMap` reads
  `EffectChainTarget[i]`), :1677 (`InitializeDamageMultipliers` flags
  `TARGET_UNIT_ENEMY`/`TARGET_UNIT_FRIEND_CHAIN_HEAL` with `EffectChainTarget>1`),
  SpellTargets.cpp:444-457 (`TARGET_UNIT_ENEMY` -> `SCHEME_CLOSEST_CHAIN`,
  `TARGET_UNIT_FRIEND_CHAIN_HEAL` -> `SCHEME_LOWEST_HP_CHAIN`, `TARGET_UNIT` ->
  `SCHEME_RANDOM_CHAIN`), Spell.cpp:7700-7733 (`SCHEME_CLOSEST_CHAIN` walks from the
  primary, hops to the nearest in-LOS unit within `m_jumpRadius` until `chainTargetCount`
  reached). `m_jumpRadius = CHAIN_SPELL_JUMP_RADIUS` (SpellTargets.cpp:496).
- Rust: crates/world-core/src/world.rs:14894 (`spell_area_targets`) handles only enemy-AoE
  enumerators 15/16; execute_cast (world.rs:15351) is `spell_area_targets(...).unwrap_or_else(|| vec![target])`.
  No tag for chain jumps exists (searched `upstream:.*EffectChainTarget`, `CLOSEST_CHAIN`,
  `jump`, `chain_target` — only rank-chain `spell_chain` and taxi-node chains match). MISSING.
- Difference: a Chain Lightning (spell 421, EffectChainTarget=3 on a `TARGET_UNIT_ENEMY`
  effect) cast at one mob strikes only that mob in Rust; C++ jumps to the two nearest
  in-LOS hostile units within the jump radius, applying the per-jump damage multiplier
  (`m_damageMultipliers`). Same for Cleave (`TARGET_UNIT_ENEMY` chain) and Multi-Shot.
  The dispatch explicitly lists chain as in-scope for findings on implemented modes.
- Suggested fix: add a chain branch keyed on `EffectChainTarget>1` + the chain enumerator
  target, walking nearest-in-radius (`SCHEME_CLOSEST_CHAIN`) from the primary up to the cap,
  reusing the existing distance helper; carry the per-jump damage falloff at land time.
- Resolution: chain targets are implemented, both walks and the falloff. `spells::chain_scheme` (`crates/world-core/src/spells.rs`) maps the chaining effect's implicit target A to a walk and takes the largest `EffectChainTarget` as the count — enumerator ids checked by number, `TARGET_UNIT_ENEMY = 6` -> `ChainScheme::Closest` and `TARGET_UNIT_FRIEND_CHAIN_HEAL = 45` -> `ChainScheme::LowestHp` (`SpellTargetDefines.h:30`/`:69`); `MapState::spell_chain_targets` -> `hostile_chain_targets` / `friendly_chain_targets` (`crates/world-core/src/world.rs`) hop from the last struck unit to the nearest attackable / most wounded assistable unit within `CHAIN_SPELL_JUMP_RADIUS = 10.0` (`world.rs:1321` == `SharedDefines.h:1585 #define CHAIN_SPELL_JUMP_RADIUS 10`), the friendly walk carrying upstream's once-evaluated `isInGroup` gate against the PRIMARY. Wired in `execute_cast_inner` (`crates/world-core/src/world/cast_state.rs`) — `spell_chain_targets` runs when `spell_area_targets` finds no AoE row — which stamps each list position as `chain_index` and carries it through `apply_landings` into `land_spell`, where `spells::chain_damage_falloff` applies `DmgMultiplier^index` (Chain Lightning 100/70/49%, Chain Heal 100/50/25%) and `spells::effects_reaching_chain_index` masks the effects that do not reach that link. Pinned by `a_friendly_chain_takes_the_lowest_hp_walk`, `a_chain_cast_loses_damage_on_every_jump`, `a_chain_spell_only_jumps_the_effects_that_carry_a_chain_count`, `only_a_chain_flagged_effect_carries_a_falloff`, `a_uniform_chain_and_a_plain_spell_keep_every_effect` (`cargo nextest run -p world-core -E 'test(/chain/)'`, all green 2026-08-03). The two riders the walks still miss — a 2D hop metric where upstream squares a 3D bounding-radius distance, and no per-hop `IsWithinLOSInMap` — are re-filed as F5 rather than left buried in a closed finding.

## F2: AoE membership uses 2D distance; C++ uses 3D [severity: minor]
- C++: src/game/Spells/Spell.h:1166 — `itr->getSource()->GetDistance(i_centerX,i_centerY,
  i_centerZ, DIST_CALC_NONE) <= radius*radius` (full 3D, squared).
- Rust: crates/world-core/src/world.rs:14952 — `horizontal_distance(&center,&position) >
  radius + reach_pad` (X/Y only; world.rs:36050).
- Difference: a unit within `radius` horizontally but separated vertically (a target on a
  ledge / lower terrain) is included by Rust and excluded by C++. For ground AoE this rarely
  diverges; on multi-level terrain a vertically-distant mob is wrongly caught.
- Suggested fix: include the Z delta in the distance test (3D), matching `DIST_CALC_NONE`.
- Resolution: the 2D membership test is gone. `MapState::spell_area_targets` (`crates/world-core/src/world.rs`) now rejects a candidate on `distance_3d(&center, &position) > radius + reach_pad`, carrying the tag `upstream: GetDistance(x,y,z, DIST_CALC_NONE)`; the sibling script-AoE gather `spell_script_aoe_targets` uses the same `distance_3d` helper (`crates/world-core/src/world/geometry.rs`, pinned by `distance_3d_sq_counts_the_vertical_separation`). No `horizontal_distance` call remains in either gather — the report's cited `world.rs:14952` has drifted; the live symbol is `spell_area_targets`. A target on a ledge inside the horizontal radius is now excluded, as in `SpellNotifierCreatureAndPlayer::Visit` (Spell.h:1166).

## F3: radius-less fallback is hardcoded 5.0 and ignores SPELLMOD_RADIUS [severity: minor]
- C++: src/game/Spells/Spell.cpp:7509-7512 — when `EffectRadiusIndex==0`, radius =
  `GetSpellMaxRange(rangeIndex)` (the spell's range), not a constant; :7563
  `ApplySpellMod(SPELLMOD_RADIUS, radius)` applies talent/aura radius modifiers.
- Rust: crates/world-core/src/world.rs:14921-14923 — `if radius <= 0.0 { radius = 5.0; }`,
  with no range fallback and no SPELLMOD_RADIUS application.
- Difference: an enemy-AoE effect with `EffectRadiusIndex==0` gets a 5-yd reach in Rust vs
  the spell's actual max range in C++; and radius-boosting talents/glyph-equivalents do not
  widen the gathered set. Most enemy-AoE rows have a non-zero radius index, so the 5.0 path
  is rarely hit, but when hit it is wrong.
- Suggested fix: fall back to the spell's max range (rangeIndex lookup) when radius_index
  is 0, and apply the radius spellmod if/when spellmods reach this path.
- Status 2026-08-03: ESCALATED — half fixed, and the argument that closed the other half used the wrong constant. What checks out: the hardcoded 5.0 is gone. `MapState::spell_area_targets` (`crates/world-core/src/world.rs`) now does `if radius <= 0.0 { radius = self.sim.dbc.spell_range_max(spell.range_index).max(MELEE_RANGE); }`, which is `Spell::GetSpellRangeAndRadius`'s `else radius = GetSpellMaxRange(sSpellRangeStore.LookupEntry(rangeIndex));` (SpellEffects/Spell.cpp:7507-7511), and the script-AoE gather carries the same fallback. What does NOT: the code itself concedes "the SPELLMOD_RADIUS talent widening is not plumbed to this path yet", and the ledger graded that rider FIXED on a sweep of `EffectMiscValue == 23`. `SPELLMOD_RADIUS = 6`; **23 is `SPELLMOD_HASTE`** (`classic/src/game/Spells/SpellDefines.h`, `enum SpellModOp` at :394 — `SPELLMOD_RADIUS = 6` at :402, `SPELLMOD_HASTE = 23` at :419). Re-measured by number on the live DB: `aura 107/108 AND EffectMiscValue = 6` returns **19** rows — Booming Voice (12321, 12835-12838), Arctic Reach (16757-16758), Holy Reach (27789-27790), Earth's Grasp (16043, 16130), Totemic Mastery (16189), Increased Totem Radius (21895), Improved Rain of Fire/Hellfire (24430), Increased Area (23549), Increased Aura Radii (23565), Add Moogly Radius (12256), zzOLDImproved Distract (14084-14085) — of which 12 are held live for **374 `vanilla.character_spell` rows**; the misc-value-23 sweep returns exactly the six rows the ledger quoted (Improved Enslave Demon 18821-18825 + Bonescythe Breastplate 28107), i.e. it measured the wrong modifier. The rider is reachable ON THIS EXACT PATH, not vacuous: Booming Voice's affect mask (family 4, `EffectItemType` 196608) covers Demoralizing Shout and Holy Reach's (family 6, 1048704/138412544) covers Holy Nova — and both of those spells are `EffectImplicitTargetA = 22, EffectImplicitTargetB = 15` (`TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`), the enumerator `spell_area_targets` implements. 238 live warriors hold a Booming Voice rank and 39 live priests a Holy Reach rank; their shout/nova radii are not widened. Per the reachability rule ("no live rows today orders work, it never closes it") — and here there ARE live rows — no `- Resolution:` is written.
- Resolution: FIXED — but **this finding's own title and suggested fix were both wrong about the
  shape, and implementing them as written would have widened nothing measurable.** They scope
  `SPELLMOD_RADIUS` to the radius-*less* fallback ("apply the radius spellmod if/when spellmods reach
  this path"). Upstream's `ApplySpellMod` sits AFTER the `EffectRadiusIndex ? GetSpellRadius :
  GetSpellMaxRange` choice — `Spell.cpp:7509-7512` then `:7563` — so it widens BOTH arms. And every
  live radius talent rides a spell that HAS a radius index: Demoralizing Shout, Frost Nova and Holy
  Nova are all `EffectRadiusIndex = 13`. Only 4 spells in the whole 1.12 DB take the fallback
  (`711 Hellfire`, `965`, `10094 Sand Storms`, `26204`) and not one carries a radius talent.
  Landed as `MapState::spell_gather_radius`, which is `Spell::GetSpellRangeAndRadius` factored the
  way upstream has it — index-else-max-range, then the spellmod — and shared by both gather paths
  (`spell_area_targets`, `spell_script_aoe_targets`), plus `effect_radius` for the AreaAura and
  persistent-area sites. `SPELLMOD_RADIUS = 6` is now declared in `spells.rs`, checked by number
  against `SpellDefines.h:402` (23, which the ledger had swept, is `SPELLMOD_HASTE` at `:419`).
  **Not routed through `modded_coeff`, deliberately** — that helper converts to integer hundredths,
  which would divide a FLAT radius modifier by 100, and six of the nineteen live talents are flat
  (Totemic Mastery +10, Increased Totem Radius +10, Increased Aura Radii +10, Improved Rain of
  Fire/Hellfire +1). `apply_spell_mods` was split into a `spell_mod_terms` accumulator plus an integer
  and a float wrapper; the integer result is unchanged for its nine existing callers, and the neutral
  answer is `(0, 100)` rather than `(0, 0)`.
  **The mod owner is `controlling_player`, not the raw caster**, because upstream reads
  `realCaster->GetSpellModOwner()` — that is the whole of how Totemic Mastery widens the party aura a
  TOTEM casts. The nine pre-existing `apply_spell_mods` callers keep passing the raw caster; widening
  them is a separate fidelity question and was not smuggled in here.
  Reach, re-measured: **374 live `character_spell` rows over 132 characters**, of which 56 warriors
  (Booming Voice), 28 mages (Arctic Reach) and 21 priests (Holy Reach) press a spell on this exact
  gather path, plus 12 shamans on the AreaAura path via Totemic Mastery.
  Pinned by `a_radius_talent_widens_an_area_spell_that_already_has_a_radius`, which asserts the
  control case first (a 10 yd shout reaches 8 yd and not 13 yd) so the fix cannot have widened
  everything unconditionally, then that +50% reaches 15 yd. New `Dbc::push_spell_radius` seam: without
  seeding index 13 the `Dbc::empty()` default of 0.0 sends the cast down the fallback and greens the
  test for the wrong reason. Mutation-checked — removing the spellmod from both gather sites fails
  exactly one of world-core's 1,639 tests. 4116 workspace tests, clippy clean.
- Residual recorded rather than fixed here, all found while reading the same oracle function and each
  worth its own finding: **AoE leeway is unported** (`Spell.cpp:7570` adds `AOE_LEEWAY` 2.0 yd when the
  caster is moving and not walking, applied after the spellmod — far more reachable than this finding);
  the `.max(MELEE_RANGE)` floor on the fallback has **no upstream counterpart** (`Spell.cpp:7512` has no
  clamp) and is left in place rather than changed under cover of this fix; upstream's two safety
  branches at `:7520-7557` (the `50000.f` unlimited-range arm and the `radius == 0 && LOCATION_DEST`
  2 yd arm) are absent; and `effect_radius`'s doc comment calls itself "the single chokepoint every
  spell-cast effect-radius read goes through", which is false — six other sites read
  `dbc.spell_radius` directly, so `SpellScript::on_radius_calculate` overrides do not reach the target
  gather where upstream's `OnRadiusCalculate` does.

## F4: combat-reach pad over-applies to player-controlled creature targets [severity: minor]
- C++: src/game/Spells/Spell.h:1164 — pad added only when
  `i_originalCaster->IsControlledByPlayer() && !itr->getSource()->IsControlledByPlayer()`
  (i.e. NOT when the target is itself player-controlled, e.g. a player's pet/charm).
- Rust: crates/world-core/src/world.rs:14948-14950 — pad added for any
  `Entity::Creature` target when the caster is player-controlled, regardless of whether that
  creature is itself player-controlled.
- Difference: a player AoE near another player's pet/charmed creature pads the radius by the
  pet's combat reach in Rust; C++ does not. Marginal (a fraction of a yard at the boundary).
- Suggested fix: gate the pad on the target NOT being player-controlled, mirroring the C++
  condition.
- Resolution: both halves of the upstream predicate are present. In `MapState::spell_area_targets` (`crates/world-core/src/world.rs`) the pad is `match entity { Entity::Creature(creature) if caster_player_controlled && !self.controlling_player(guid).is_player() => creature.combat_reach, _ => 0.0 }`, which is `i_originalCaster->IsControlledByPlayer() && !itr->getSource()->IsControlledByPlayer()` (Spell.h:1164) — and `caster_player_controlled` is itself `self.controlling_player(caster).is_player()`, i.e. the CONTROLLER, so a charmed creature casting still pads and a player's pet target no longer does. A player AoE next to another player's pet gathers on the bare radius.

## F5: chain hops measure 2D distance and skip the per-hop line-of-sight test [severity: minor]
Filed 2026-08-03 while verifying `#F1`'s resolution; these are the riders the chain walk landed without,
and they are recorded here rather than left inside a closed finding.
- C++: `Spell::FilterTargetMap`'s `SCHEME_CLOSEST_CHAIN` (Spell.cpp:7700-7732) and
  `SCHEME_LOWEST_HP_CHAIN` (:7734-7773) both gate every hop on TWO tests:
  `prev->GetDistance(*next, true, DIST_CALC_NONE) > m_jumpRadius * m_jumpRadius` — a **squared 3D**
  distance with `includeBoundingRadius = true`, so the combat reaches of both units are subtracted —
  and `if (!prev->IsWithinLOSInMap(*next, true)) { ++next; continue; }`, which SKIPS an occluded
  candidate and keeps walking rather than ending the chain.
- Rust: `hostile_chain_targets` (`crates/world-core/src/world.rs`) and `friendly_chain_targets`
  (same file) both compute `let dist = horizontal_distance(&from, &entity.position());` and admit on
  `dist <= CHAIN_SPELL_JUMP_RADIUS`. There is no line-of-sight call anywhere between the two function
  bodies, and no bounding-radius term. The point-to-point helper the area gather uses,
  `MapState::point_within_los`, sits directly above them and is not called.
- Difference: (a) a Chain Lightning / Chain Heal / Cleave hop reaches a unit directly above or below
  the last link that upstream rejects, and conversely refuses a hop to a large-hitbox mob whose centre
  is just outside 10 yd but whose bounding radius is inside it; (b) a chain jumps THROUGH a wall,
  pillar or ice block that upstream's raycast stops — the AoE gather at `spell_area_targets` already
  does this raycast, so the two gathers disagree on the same geometry. Reachable by every chain spell:
  the six Chain Lightning ranks, the three Chain Heal ranks (1607 live shamans), Cleave 20691 and
  Multi-Shot.
- Suggested fix: replace `horizontal_distance` with the squared 3D distance minus both combat reaches
  and add `point_within_los(&from, &entity.position())` as a `continue` (not a `break`) inside both
  walks — the helper is already in the same impl block.
- Resolution: fixed — **and half of this finding's suggested fix was wrong in a way that would have
  made chain hops reach FURTHER than upstream.** It claims `prev->GetDistance(*next, true,
  DIST_CALC_NONE)` passes `includeBoundingRadius = true` "so the combat reaches of both units are
  subtracted". The signature is `GetDistance(const WorldObject*, bool is3D, DistanceCalculation)`
  (`Object.h:1017`) — **the `true` is `is3D`** — and `DIST_CALC_NONE` falls to `default: return distsq`
  (`Object.cpp:1305`), subtracting nothing. Verified against the header. Ported as the raw squared 3D
  distance. (This is the second finding today to misread that same argument; `DELTA_conditions_engine#F4`
  was the same shape.)
- The line-of-sight half was right, `continue` and all. One asymmetry preserved and explained in the
  code: `SCHEME_CLOSEST_CHAIN` breaks on distance and continues on LoS while `SCHEME_LOWEST_HP_CHAIN`
  continues on both — the port picks a minimum over a filtered candidate set rather than walking a
  sorted list, so both collapse to the same filter.
- RED, after making the friendly fixture non-vacuous — its first version passed the `None` assertion
  for the WRONG reason, because two harness players are not `is_friend` without a group:
  *"the jump radius is a 3D distance, so a unit 6 yards overhead is out of reach"* and *"the chain-heal
  bounce is bounded by a 3D distance too"*, both `Some([2, 3])` against `None`.
- Live reach: **113** `spell_template` rows carry a non-zero `EffectChainTarget` — 29 Cleave, 21 Chain
  Lightning, 9 Multi-Shot, 6 Chain Heal, 6 Swipe, 6 Mind Flay.
- Dead code woken: `point_within_los` now serves the chain walks as well as the area gather, so the
  two gathers finally agree on the same geometry.

# Acknowledged divergences
- Single shared area-set per cast (one radius/center from the first matching enemy-AoE slot)
  rather than per-effect `FillUnitTargets` + per-effect dedup into `m_UniqueTargetInfo`: this
  is the documented <=12-content "execute_cast -> land_spell" simplification (KNOWN: "gathers
  area targets around the caster or struck unit; everything else lands on the one resolved
  target"). Behavior preserved for single-AoE-effect spells, which is the implemented surface.
- Random-subset cap: Rust `shuffle`+`truncate` faithfully mirrors `SCHEME_RANDOM`'s
  erase-at-`urand` loop (Spell.cpp:7626-7639); the default scheme for AoE enumerators IS
  `SCHEME_RANDOM` (SpellTargets.h:50, only overridden for chain enumerators and a handful of
  hardcoded spell IDs in `GetSpellTargetingFilterScheme`, none in the <=12 set). The Rust
  comment's claim is correct.
- Bidirectional `is_hostile` faction gate stands in for `CanAttackSpell(target, spell, true)`.
  `CanAttackSpell` additionally screens UNIT_FLAG_NON_ATTACKABLE / feign-death / sanctuary /
  AOE-immunity; those refinements are beyond the <=12-content target surface.
- Combat-reach radius pad and the alive/respawn exclusion are present and match the intent of
  the notifier filter (Spell.h:1108-1167) for the player-AoE-vs-creature case.

# Deferred (tracked)
- Target modes beyond enemy-AoE-at-src/dest (party/raid AoE, friend AoE, cone PUSH_CONE,
  script-AoE, dynobj-AoE, the `TARGET_LOCATION_*`/`TARGET_UNIT_*` single cases not in the
  <=12 set) are KNOWN-bounded by the <=12-content scope and skip with a log; not findings.
  KNOWN: "Target modes beyond the <=12 set that are unimplemented and skip with a log are
  KNOWN-bounded by the <=12-content scope."

# Ledger & tag discrepancies
- crates/world-core/src/world.rs:14893 tags `spell_area_targets` as
  "upstream: Spell::FillTargetMap -> FillAreaTargets over the enum-units cases" — accurate
  for the enemy-AoE path, but the function silently omits the chain-enumerator branch that
  `FillTargetMap` reaches via `EffectChainTarget`/`SCHEME_*_CHAIN`; the tag overstates
  coverage (see F1). No constant/opcode/flag-bit values appear in this slice (enumerators 15
  and 16 are inline `const ENEMY_AT_SRC/ENEMY_AT_DEST`; both verified against
  `TARGET_ENUM_UNITS_ENEMY_AOE_AT_SRC_LOC`=15 / `_AT_DEST_LOC`=16 in
  SpellTargetDefines.h ordering and the Spell.cpp:2219/2284 case labels).

# Out of scope
- None encountered (no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: FillTargetMap, SetTargetMap (enemy-AoE cases + survey of the other
  enum cases), FillAreaTargets, SpellNotifierCreatureAndPlayer::Visit, FilterTargetMap (all
  schemes), CheckTarget, GetSpellRangeAndRadius, InitializeDamageMultipliers,
  SpellTargetMgr::GetSpellTargetingFilterScheme. Mapped via the Rust `spell_area_targets`
  counterpart: the enemy-AoE-at-src/dest filling + random cap. Missing (unmapped): chain
  schemes (F1), per-effect FillUnitTargets/dedup (acknowledged simplification), cone/party/
  raid/script/dynobj cases (deferred, <=12 scope).
- Delegated (wow_srp/gtker): none — this is pure gameplay target math, no wire layout.
- Tests run: `cargo nextest run -p world-core` — 298 passed, 8 skipped. No unit/integration
  test directly exercises `spell_area_targets` (no AoE cap / hostility / chain test found);
  coverage is indirect via content e2e only.
