---
area: spells (target selection)
slice: SpellTargets.cpp + Spell::FillTargetMap/SetTargetMap/FillAreaTargets/FilterTargetMap/SelectMagnetTarget + max-affected cap
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARITY
checked: 2026-06-14
---

# Summary
The Rust port replaces CMaNGOS's entire data-driven implicit-target engine
(`SpellTargetMgr` + the 64-entry `SpellTargetInfoTable`, `FillTargetMap`,
`SetTargetMap`, `FillAreaTargets`, `FilterTargetMap`) with a single narrow
function, `World::spell_area_targets`, that handles only the two enemy-AoE
implicit targets (15 `…ENEMY_AOE_AT_SRC_LOC`, 16 `…ENEMY_AOE_AT_DEST_LOC`);
every other spell lands on the one client-resolved target. This is exactly the
implemented surface KNOWN describes for M4.r, so the audit asks only whether the
enemy-AoE path is faithful. It is *behaviorally close* but has two real, in-scope
divergences from `FillAreaTargets`/`FilterTargetMap`: (1) the cap-overflow
selection uses nearest-first truncation where vanilla's default scheme removes
*random* survivors (`SCHEME_RANDOM` via `urand`), and (2) the radius test omits
the player-vs-creature combat-reach extension that the C++ notifier adds, so the
Rust hit radius is slightly tighter against creature targets. Both are minor in
reachability terms for the currently shipped player-AoE spells (which are
uncapped and player-cast). Chain, cone, friend-/party-/raid-AoE, dynobj-AoE, the
target-flag fill path, and magnet are all unimplemented; per KNOWN these are
EXPECTED-MISSING (M7 / no in-scope caster) and are recorded as Deferred, not
findings. No constant/flag mismatch was found: targets 15/16 and the effect-15/16
mapping match the upstream table, and the `is_src_area` check keys correctly on 15.

# Findings

## F1: capped-AoE overflow picks nearest, upstream picks random [severity: minor]
- C++: src/game/Spells/Spell.cpp:7622-7639 (`Spell::FilterTargetMap`,
  `SCHEME_RANDOM`) — for an enemy-AoE implicit target the load-time scheme is
  `SCHEME_RANDOM` (SpellTargets.cpp:443, only overridden to `SCHEME_CLOSEST`/
  `SCHEME_FURTHEST` for the hand-listed ids in `GetSpellTargetingFilterScheme`,
  SpellTargets.cpp:501-521, none of which are reachable vanilla player spells).
  When `m_affectedTargetCount` caps the set, it `erase`s units at `urand(0, n-1)`
  until the size fits — a *random* subset survives, distance-independent.
- Rust: crates/world-core/src/world.rs:13556-13559 — `found.sort_by(dist)` then
  `found.truncate(max_affected_targets)`: always the *nearest* N. (tag searched:
  `upstream: Spell::FillTargetMap → FillAreaTargets`.)
- Difference: for any AoE with `MaxAffectedTargets > 0` and more candidates than
  the cap, Rust deterministically keeps the closest N; upstream keeps a random N.
  Concrete diverging input: Poison Bolt Volley (26052) is the *exception* upstream
  forces to CLOSEST; a generic capped trash AoE (e.g. Blizzard-style rows with
  `maxaffectedtargets`) would diverge. Reachability is low today: the shipped
  player AoE set (Arcane Explosion, Thunder Clap, Consecration, Volley) is
  uncapped (`max_affected_targets == 0`), so the branch is dead for them; it only
  bites creature-cast capped AoE once such a creature is scripted.
- Suggested fix: when `max_affected_targets > 0`, select a random subset with the
  task RNG instead of truncating the sorted list, mirroring `SCHEME_RANDOM`;
  keep nearest-first only for the explicit `SCHEME_CLOSEST` id list if/when those
  spells are ported. Do NOT apply.

## F2: AoE radius omits the player→creature combat-reach extension [severity: minor]
- C++: src/game/Spells/Spell.h:1162-1167 (`SpellNotifierCreatureAndPlayer::Visit`,
  PUSH_*_CENTER) — `radius += target->GetCombatReach()` when the original caster
  is player-controlled and the target is not, before the `<= radius²` test. The
  effective AoE radius against creatures is therefore larger by the creature's
  combat reach.
- Rust: crates/world-core/src/world.rs:13544-13546 — flat
  `if horizontal_distance(center, position) > radius { continue }`; no reach
  padding, and the distance is horizontal-only (C++ uses 3D `GetDistance`).
- Difference: a player AoE will miss a fat creature standing just past the bare
  radius that vanilla would clip in (difference ~= creature combat reach, up to a
  few yards for large models). Also the 2D-vs-3D distance differs for verticality,
  though AoE targets are normally near-coplanar. Reachability: affects every shipped
  player enemy-AoE against creatures at the radius edge — observable but small.
- Suggested fix: add `radius += combat_reach(guid)` for the player-caster /
  non-player-target case to match the notifier, matching the same idiom already
  used in the single-target range check at world.rs:12794. Do NOT apply.

# Acknowledged divergences
- Singleton `SpellTargetMgr` + the precomputed `SpellTargetingData` (implicitType,
  targetMask, ignoredTargets, filteringScheme) collapsed into an inline
  `spell_area_targets` scan: a deliberate idiom translation (manager → owned
  service). Observable behavior for the enemy-AoE case is what is audited above.
- Caster self-exclusion: C++ relies on `CanAttackSpell(self)==false`; Rust does an
  explicit `guid == caster` skip (world.rs:13532). Equivalent outcome.
- Attackability filter: C++ `SPELL_TARGETS_AOE_ATTACKABLE` uses
  `CanAttackSpell` + `IsAOEImmune`; Rust uses a symmetric `is_hostile` test plus
  alive/respawn gates (world.rs:13540-13553). For the ordinary hostile-creature /
  enemy-player case the result matches; AOE-immunity and sanctuary/CC nuances are
  not modeled but have no shipped enemy-AoE caster that exercises them.
- `is_src_area` / no-client-target self-AoE (Thunder Clap, Arcane Explosion):
  KNOWN-documented; verified at spells.rs:55-62 (keys on target 15) and the cast
  path at world.rs:12749-12752 (offensive + `is_src_area` ⇒ caster as center).
- Radius-less fallback to 5.0 yd (world.rs:3521-3523): a port-side default; upstream
  reads `GetSpellRadius` which yields 0 for radius index 0. No shipped enemy-AoE row
  has radius index 0, so the branch is inert; flagged here as a benign divergence,
  not a finding.

# Deferred (tracked)
KNOWN ("M4.r area-targeting … Single-target, self, and the ≤12 AoE/chain set are
the implemented surface. Chain … and cone … beyond the ≤12 set may be partial.
Magnet … and friendly-AoE-beyond-self are likely M7/out of scope.") covers all of:
- Chain targeting / multi-bounce (`EffectChainTarget`, `SCHEME_*_CHAIN`,
  `GetChainJumpRange`, `CHAIN_SPELL_JUMP_RADIUS`): Chain Lightning, Chain Heal,
  Multi-Shot. C++ Spell.cpp:2115-2200, FilterTargetMap:7682-7778. Not implemented;
  owner = M7 / future spell-targeting slice.
- Cone targeting (`PUSH_CONE`, targets 24/54/59/60, `GetCone`/`sSpellCones`):
  Cleave, Cone of Cold, Swipe. C++ Spell.cpp:2389-2432, Spell.h:1136-1157.
  Not implemented; owner = M7.
- Friend-AoE-beyond-self (targets 29/30/31, `SPELL_TARGETS_ASSISTABLE`),
  party-AoE (20/33/34) and raid-AoE (56) via `FillRaidOrPartyTargets`
  (Spell.cpp:2290-2299): Prayer of Healing, Tranquility. Owner = M7.
- DynObj-anchored AoE (28/29), persistent-area-aura target fills: owner = M7.
- `SelectMagnetTarget` / Grounding Totem (Spell.cpp:1763-1774, Unit.cpp:7173):
  KNOWN says M7/out of scope. Not implemented.
- Target-flag fill path (`FillFromTargetFlags` / `CanEffectBeFilledWithMask`,
  SpellTargets.cpp:467-483) and the corpse/lock/item/GO implicit-target branches
  of `SetTargetMap`: out of the enemy-AoE surface; not implemented.

# Ledger & tag discrepancies
- UPSTREAM_SYNC / KNOWN frame the implemented surface as "enemy-AoE sets (15/16) +
  SpellRadius.dbc + execute_cast→land_spell split"; the code matches that framing.
  No over-claim found: the ledger does not assert chain/cone/friend-AoE are done.
- The doc comment at world.rs:13491 says the cap is "nearest first, capped by
  MaxAffectedTargets" — this is accurate to the code but silently diverges from the
  upstream default `SCHEME_RANDOM` (see F1). Worth a one-line note in the comment
  that it intentionally (or not) departs from `SCHEME_RANDOM`.
- No constant/flag tag mismatch: targets 15/16, effect→target rows 15/16 in
  SpellTargets.cpp:48-49 match the Rust constants `ENEMY_AT_SRC=15`/`ENEMY_AT_DEST=16`
  (world.rs:13500-13501, spells.rs:56). `is_area_effect_target` set
  (spells.rs:946) matches the C++ `IsAreaEffectTarget` membership for the
  coefficient halving (separate from target selection; spot-checked 7,8,15,16,…).

# Out of scope
None encountered — no Eluna/PlayerBot/SOAP/AHBot/anticheat/extractor symbols touch
the targeting path.

# Coverage
- C++ symbols in slice: SpellTargetInfoTable, SpellEffectInfoTable,
  SpellTargetMgr::{Initialize, GetSpellTargetingData, CanEffectBeFilledWithMask,
  CanEffectConsumeTarget, GetJumpRadius, GetSpellTargetingFilterScheme},
  Spell::{FillTargetMap, SetTargetMap, FillAreaTargets, FilterTargetMap,
  CheckAndAddMagnetTarget, FillUnitTargets, FillFromTargetFlags, GetCone},
  SpellNotifierCreatureAndPlayer, Unit::SelectMagnetTarget (~18 symbols).
  Mapped to a Rust counterpart: 3 (the enemy-AoE selection =
  `spell_area_targets`; `is_src_area`; the single-target resolve in the cast path).
  Intentionally unmapped per KNOWN (deferred): the remaining ~15
  (chain/cone/friend/party/raid/dynobj/magnet/flag-fill/lock/corpse).
- Delegated (wow_srp/gtker): none — targeting is hand-written engine logic, no
  wire layout in this slice, so no golden byte tests apply.
- Tests run: `SQLX_OFFLINE=true cargo test -p world-core --lib` → 179 passed,
  0 failed, 7 ignored. No test directly exercises `spell_area_targets` (cap scheme,
  reach padding, hostility filter) — adding one would pin F1/F2 if they are fixed.

## Resolution (2026-06-14)
Both applied (the verifier's conservative "Do NOT apply" is overridden by the full-port directive; both are faithful, low-risk).
- **F1 FIXED**: a capped AoE (`max_affected_targets > 0`) now keeps a RANDOM subset (shuffle + truncate) instead of the nearest N, matching `Spell::FilterTargetMap`'s `SCHEME_RANDOM`. The `SCHEME_CLOSEST` hand-list (Poison Bolt Volley etc.) has no reachable vanilla player caster and is not special-cased.
- **F2 FIXED**: a player-controlled caster's enemy-AoE radius is padded by the target creature's combat reach (`radius += creature.combat_reach`), matching `SpellNotifierCreatureAndPlayer::Visit`. (Distance stays horizontal — AoE targets are near-coplanar; noted.)
