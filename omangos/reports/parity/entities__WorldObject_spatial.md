---
area: entities
slice: WorldObject spatial/positioning math (Object.cpp GetFirstRandomAngleCollisionPosition, GetRandomPoint, UpdateGroundPositionZ, UpdateAllowedPositionZ, MovePositionToFirstCollision, GetCombinedCombatReach, GetNearPoint2dAt/GetNearPointAt)
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL (F3 RE-OPENED 2026-08-03 — its BLOCKED rationale is stale: nav::hit_position exists at backend_rust.rs:567, so the gap is unwired rather than uninfrastructured. Every other finding resolved.)
checked: 2026-06-16
---

# Summary
The parity-bearing arithmetic in this slice is faithful. `GetCombinedCombatReach`
is a byte-for-byte match (`reach(target)+reach(attacker)+BASE_MELEERANGE_OFFSET=1.33`,
floored at `ATTACK_DISTANCE`/`MELEE_RANGE`=5.0), and the chase factor 0.5 is applied
correctly. The random-point distribution is faithful: C++ `GetRandomPoint` uses a
*radius*-uniform draw (`rand_norm_f()*distance`, clustered toward the centre — NOT
area-uniform), and the Rust `pick_wander_point` / summon-scatter call sites all use the
same radius-uniform form (`random_range(0..=radius)*cos/sin`). Angle is `[0,2π)` on both
sides. Ground-Z handling matches the `UpdateAllowedPositionZ` (no +0.05) vs
`UpdateGroundPositionZ` (+0.05) split where each is invoked. The genuine gaps are all
collision/LOS-walk features that depend on VMAP/nav and degrade exactly as the KNOWN
note prescribes (straight legs, fail-open sight) — there is no faithful counterpart that
silently diverged. Two minor, edge-only behavioural deltas are recorded below; neither is
a combat/wire correctness bug. Verdict: PARITY.

# Findings

## F1: GetRandomPoint `minDist` (minimum-distance) parameter never honoured [severity: minor]
- C++: src/game/Entities/Object.cpp:1646-1650 (`GetRandomPoint`) — when a caller passes
  `minDist != 0`, the radial draw is `new_dist = minDist + rand_norm_f()*(distance-minDist)`,
  so the point lands in an annulus `[minDist, distance]` rather than the full disc.
- Rust: crates/world-core/src/world.rs:41569 (`pick_wander_point`) and the summon-scatter
  sites at world.rs:20462-20469 / 20523-20530 — all draw `random_range(0.0..=radius)` with
  no minimum, i.e. always the full disc `[0, radius]`.
- Difference: any caller that wanted a hollow ring (`minDist>0`) gets centre-clustered
  points instead. In the audited Rust call sites the upstream calls being emulated
  (`GetClosePoint`, wild/guardian scatter, RandomMovementGenerator `_setRandomLocation`)
  all pass `minDist=0`, so there is no *observed* divergence today; this is a latent gap in
  the helper, not a live behaviour change. No concrete diverging input exists among current
  callers.
- Suggested fix: if/when a ring placement is ported, give `pick_wander_point` an optional
  `min_dist` and draw `min + rand*(radius-min)`.
- Resolution: FIXED — re-verified 2026-08-03 (movement_math line numbers have drifted ~35 lines
  from the ledger's). The annulus draw is at crates/world-core/src/world/movement_math.rs:273-279,
  with the destructure `let [max_dist, min_dist, fixed_dist] = dists;` at :254:
  `let span = max_dist - min_dist; let new_dist = if min_dist == 0.0 {
  rng.random_range(0.0..max_dist) } else if span > 0.0 { min_dist + rng.random_range(0.0..span) }
  else { min_dist };`
  Compared LINE BY LINE against the oracle at Object.cpp:1646-1650:
  `if (minDist == 0.0f) new_dist = rand_norm_f() * distance; else new_dist = minDist +
  rand_norm_f() * (distance - minDist);` — exact on both arms, since `rand_norm_f()` is [0,1) and
  `random_range(0.0..x)` is [0,x). The angle handling at :267-272 (`orientation == 0.0` -> random,
  else the given bearing) matches ScriptMgr.cpp:2821's `(orientation == 0.0f ? nullptr :
  &orientation)`. The third `else { min_dist }` arm has no upstream counterpart and is required
  rather than invented: upstream with `distance < minDist` simply yields `new_dist < minDist`,
  whereas Rust would panic on an empty range — so it differs only for malformed script data.
  The caller census in the ledger was re-derived, not trusted: of ~40 `GetRandomPoint(` sites in the
  oracle every one passes 4 positional args (default `minDist = 0.0f`) except exactly two —
  DBScripts/ScriptMgr.cpp:2820-2821 (`m_script->moveDynamic.minDist`, the path ported here) and
  AI/BaseAI/CreatureAI.cpp:360 (`HandleSpawnGuard`, minDist 20).
  Pinned by `move_dynamic_annulus_point_lands_in_band_at_the_bearing` (movement_math.rs:454), which
  draws 10k samples and asserts they land in the [2,5] band at the bearing — it does pin the minDist
  floor. Green 2026-08-03.
  RESIDUAL confirmed still open and NOT closed by this: `CreatureAI::HandleSpawnGuard`
  (CreatureAI.cpp:282, called from `AttackStart` at :96, needing `Map::GetReachableRandomPosition`)
  is not ported at all — `grep -rni "spawn_guard|SpawnGuard" crates/` finds only the unrelated
  DESPAWN_GUARDIANS action 56. That is a separate unfiled gap, as the ledger says.

## F2: No NormalizeMapCoord clamp on generated points [severity: minor]
- C++: src/game/Maps/GridDefines.h:169 (`NormalizeMapCoord`) clamps x/y into
  `±(MAP_HALFSIZE-0.5)` (~±17066.2 yd). It is applied at the tail of `GetRandomPoint`
  (Object.cpp:1656-1657), `MovePositionToFirstCollision` (1757-1758) and `GetNearPoint2dAt`
  (2352-2353).
- Rust: no `normalize_map_coord` equivalent exists in world.rs; `pick_wander_point`,
  `heel_point`, `reachable_point`, and the summon scatters return the raw projected x/y.
- Difference: only matters within ~a wander/scatter radius of the absolute map edge
  (±17066 yd), where C++ would clamp and Rust would emit a slightly out-of-bounds coord.
  Origins are already-valid creature/caster positions a few yards inside the world, so this
  is unreachable for normal content; flagged for completeness, not a live bug.
- Suggested fix: add a small `normalize_map_coord(&mut x); normalize_map_coord(&mut y)` at
  the same points the C++ applies it, if edge-of-map spawns ever surface.
- Resolution: FIXED — `NormalizeMapCoord` clamp added at both generated-point tails
  (`world/movement_math.rs:195`, `:210`). Constants by number: `SIZE_OF_GRIDS 533.33333f` x
  `MAX_NUMBER_OF_GRIDS 64` gives `MAP_HALFSIZE 17066.6665`, bound `MAP_HALFSIZE - 0.5 = 17066.1665`
  (`GridDefines.h:36-57,169-175`). `f32::clamp` propagates NaN, matching upstream, where both the `>`
  and `<` comparisons are false for NaN.
  The premise caveat was checked FIRST rather than assumed: `reachable_point` (`world.rs:58678`) IS a
  `GetRandomPoint` analogue, but its only raw-projection path is `pick_wander_point`, which is inside
  this batch's ownership; its other branch is `nav.random_point_around`, a navmesh sample that is
  in-bounds by construction and has no upstream `NormalizeMapCoord` counterpart. Every generated-point
  site in the crate routes through `pick_wander_point` or `move_dynamic_xy`, so the clamp is complete
  rather than half-applied — which was the specific risk flagged in the dispatch.
  Pinned by `move_dynamic_contact_points_are_clamped_into_the_map_square` and
  `wander_points_are_clamped_into_the_map_square`, both seen RED first; the pre-existing
  `wander_points_stay_within_the_radius` still passes.
- Deliberately NOT clamped, and flagged rather than silently skipped: `heel_point`
  (`motion_master.rs:1392`), the other `GetNearPoint2dAt` analogue. It carries a SEPARATE divergence
  (upstream passes `range = GetOffset() + ownerBR + targetBR`, the port passes bare `dist`), so it
  belongs with `movement__ChasePointFollow#F3`, not here.

## F3: EffectLeapForward uses a straight projection, not the stepped collision/liquid walk [severity: minor]
- C++: src/game/Spells/Spell.cpp:1854+ (`TARGET_LOCATION_CASTER_FRONT_LEAP`) walks the
  leap in steps, honouring ground/liquid level (`IN_OR_UNDER_LIQUID_RANGE`) and stopping at
  the first collision — i.e. the `MovePositionToFirstCollision`/`GetFirstCollisionPosition`
  family in this slice (Object.cpp:1678, 1616).
- Rust: crates/world-core/src/world.rs:20564-20567 (`leap_forward`) projects a single point
  `radius` ahead at the caster's orientation and snaps Z via `ground_z`; no collision walk,
  no liquid-surface handling.
- Difference: a player leaping into a wall/cliff in classic stops short at the obstacle;
  the Rust port lands at the full radius and clamps Z to ground, potentially placing the
  player past a thin wall or onto a ledge top. This is the same VMAP/collision-walk gap the
  KNOWN note describes for nav-dependent movement ("missing nav degrades to straight legs");
  `MovePositionToFirstCollision` itself is not ported anywhere.
- Suggested fix: route leap/blink-style dest resolution through the nav/VMAP hit-position
  query once that surface lands; until then this is the documented straight-line degradation.
- Status 2026-08-03: **ESCALATED — NOT resolved; the ledger has this as BLOCKED and the BLOCKER
  IS NO LONGER TRUE.** The ledger row states "crates/nav exposes only a boolean `line_of_sight` ...
  nothing that returns the stop point of a ray, which is what `MovePositionToFirstCollision` /
  `GetFirstCollisionPosition` need". That is false at HEAD.
  `nav` DOES expose a hit-position raycast: `pub fn hit_position(&self, from: NavPoint, to: NavPoint,
  modify_dist: f32) -> Option<NavPoint>` at crates/nav/src/backend_rust.rs:567, with the `&mut self`
  wrapper at :1227, backed by `CollisionBvh::object_hit_position`
  (crates/nav-query/src/collision_bvh.rs:133) and `DynTree::hit_position`
  (crates/nav-query/src/dyn_tree.rs:297), and pinned by `hit_position_clamps_a_leg_at_the_first_wall`
  (backend_rust.rs:2066). The signature already carries the `modify_dist` pullback that
  `Map::GetHitPosition(..., -0.5f)` needs. It is used inside nav itself (backend_rust.rs:687,
  `GROUND_HIT_PULLBACK`).
  `grep -rn hit_position crates/world-core/src/` returns ZERO hits — world-core calls `find_path`,
  `find_path_smooth`, `find_path_avoiding`, `line_of_sight`, `line_of_sight_loaded`,
  `random_point_around`, `reachable_random_point`, `height_at`, `is_indoors` and `los_view`, but
  never `hit_position`. So the gap is UNWIRED, not uninfrastructured, and the BLOCKED classification
  should become OPEN.
  The port is otherwise unchanged: `leap_forward` at crates/world-core/src/world.rs:35134 is still
  the straight projection at :35155-35159 (`at.orientation.cos().mul_add(radius, at.x)` /
  `.sin().mul_add(radius, at.y)`, then `ground_z(...).unwrap_or(at.z)`, then `teleport_player`).
  SCOPE CORRECTION for whoever picks this up: `Spell::EffectLeapForward` (SpellEffects.cpp:4904-4915)
  is trivial — it only `NearTeleportTo`s `m_targets.getDestination()`. The collision walk happens
  EARLIER, in target selection: Spell.cpp:1817 `caster->GetFirstCollisionPosition(pos, radius, angle);
  m_targets.setDestination(...)` for the TARGET_LOCATION_CASTER_FRONT/BACK/LEFT/RIGHT family.
  `GetFirstCollisionPosition` (Object.h:988-991) -> `MovePositionToFirstCollision`
  (Object.cpp:1678-1760), which is a PathFinder leg, then `AdjustZForCollision`, then two
  `GetHitPosition(..., -0.5f)` calls with a CONTACT_DISTANCE pullback, then the 10-step `dist/10`
  walk-back loop guarded by ATTACK_DISTANCE Z-deltas, then `NormalizeMapCoord` +
  `UpdateAllowedPositionZ`. nav supplies the raycast and the pathfinding; the remaining genuine gap
  is the `UpdateAllowedPositionZ` / liquid-surface step.
- Resolution: fixed — **and the scope correction recorded on this finding pointed at the wrong
  function.** It said the walk lives at `Spell.cpp:1817` `GetFirstCollisionPosition` →
  `MovePositionToFirstCollision`. Blink does not use that path: `1953.effectimplicittargetb1 = 55` =
  `TARGET_LOCATION_CASTER_FRONT_LEAP` (verified against the live row), whose walk is **inline at
  `Spell.cpp:1854-2007`** — a 2-yard stepped walk with four rejections (open air, water edge beyond
  2 yd, `GetHitPosition` wall, slope over 50°) plus the airborne arm.
  `GetFirstCollisionPosition` serves target modes 47-50, used by 6139/10232/14514/21655/29207-29211 —
  and **zero characters know any of them**, against **203 of 21,813** for Blink. Porting the named
  function would have fixed nothing anyone can reach.
- Ported as a pure `front_leap_destination` + `LeapProbe` in `world/math.rs`, with `MapState` supplying
  `GetHeightInRange` / `IsInWater` / `Map::GetHitPosition`. `nav::hit_position` explicitly excludes
  terrain from the cast — verified, because otherwise every leap would abort at 2 yards.
- RED corrected the fixer's own reading of the fourth sub-case: *"a 45-yard drop is refused: 2 yards
  down, no horizontal move — got (20.0, 0.0, -2.0)"*. The >40-yard guard is only reachable through
  `GetHeightInRange`'s magnitude comparison.
- Upstream bug replicated and documented: `Map::GetHeightInRange` compares
  `fabs(fabs(z) - fabs(height))` — magnitudes, not the signed gap — so a caster above sea level
  accepts a floor far below it. It is the only way the 40-yard guard is reachable, so it is
  load-bearing rather than incidental.
- Resolution: no longer replicated. `height_in_range` measures the true vertical distance, so a
  floor across `z = 0` is no longer folded onto the probe. Upstream bug filed as U107 in
  `docs/porting/UPSTREAM_BUGS.md`.

# Acknowledged divergences
- `GetCombinedCombatReach` (world.rs:39105 `combined_melee_reach`, world.rs:39089
  `combat_reach`): exact match to Object.cpp:1763-1781 incl. `BASE_MELEERANGE_OFFSET=1.33`
  (verified vs Unit.h:65) and the `ATTACK_DISTANCE`=5.0 floor (verified vs
  ObjectDefines.h:26). KNOWN states this was already audited/FIXED — confirmed still correct.
- Radius-uniform random draw: C++ `rand_norm_f()*distance` is centre-clustered, NOT
  sqrt/area-uniform; Rust `random_range(0..=radius)` matches that distribution shape. (Easy
  false-positive avoided: this is *not* a bug — both are intentionally radius-uniform.)
- `UpdateAllowedPositionZ` (no +0.05, sets z=ground) vs `UpdateGroundPositionZ` (+0.05):
  the Rust `ground_z` returns raw mesh/terrain height and is used at the allowed-Z call
  sites (chase contact point, reachable_point), matching `UpdateAllowedPositionZ` semantics.
- Nav-present path: wander targets via `nav.random_point_around` →
  `find_random_point_around_circle` (delegated to namigator, not audited internally per
  MAPPING delegation rule); NOPATH retried in 500 ms; non-nav fallback keeps origin/start z
  and never consults the terrain grid — exactly the documented degradation.
- Manager-singleton/`rand_norm_f` → `rand::rng()` idiom: behaviour-preserving translation.

# Deferred (tracked)
- Collision-walk placement (`MovePositionToFirstCollision`,
  `GetFirstRandomAngleCollisionPosition`, `GetFirstCollisionPosition`) and the LOS-arbitrated
  `GetNearPointAt` selector loop (`ObjectPosSelector` / `CheckOriginalAngle` /
  NextAngle/NextUsedAngle) are unported; they are the VMAP/LOS surface the KNOWN partial-port
  note covers ("missing nav degrades to straight legs + fail-open sight"). Not findings.

# Ledger & tag discrepancies
- world.rs:41557 `heel_point` is tagged `upstream: FollowMovementGenerator::_getLocation →
  GetNearPointAt`. The Rust does only the 2d projection (`GetNearPoint2dAt`,
  Object.cpp:2347) plus the follow angle; it does NOT run the `GetNearPointAt` LOS/Z
  selector (Object.cpp:2356+). The tag overstates coverage — it implements the 2d core, not
  the collision-arbitrated full method. Doc-level note only; behaviourally this is the
  same straight-leg degradation as the rest of the movement layer.
- world.rs:20453 / 20519 carry `GetRandomPoint`/`GetClosePoint` tags but implement the
  full-disc, minDist=0 form only (see F1). Tags are accurate for the call sites' actual
  upstream args (minDist=0); no correction needed beyond F1's latent-gap note.

# Out of scope
None encountered (no Eluna/PlayerBot/AHBot/anticheat/extractor symbols in this slice).

# Coverage
- C++ symbols in slice: 8 (GetFirstRandomAngleCollisionPosition, GetRandomPoint,
  UpdateGroundPositionZ, UpdateAllowedPositionZ, MovePositionToFirstCollision, 2×
  GetCombinedCombatReach, GetNearPoint2dAt, GetNearPointAt).
  - Faithfully mapped: GetCombinedCombatReach (both overloads), GetRandomPoint distribution
    (radius-uniform + angle), UpdateAllowedPositionZ/UpdateGroundPositionZ semantics,
    GetNearPoint2dAt core (via heel_point/scatter projections).
  - Unported/deferred (VMAP/LOS-dependent): MovePositionToFirstCollision,
    GetFirstRandomAngleCollisionPosition, GetNearPointAt selector loop. (tracked, KNOWN)
- Constants verified against upstream lines (value, not just name):
  BASE_MELEERANGE_OFFSET=1.33 (Unit.h:65) ✓; ATTACK_DISTANCE=5.0 (ObjectDefines.h:26) ✓ ==
  Rust MELEE_RANGE; CONTACT_DISTANCE=1.0 (ObjectDefines.h:24); INVALID_HEIGHT=-100000.0
  (GridDefines.h:60); DEFAULT_WORLD_OBJECT_SIZE=0.388999998569489 (ObjectDefines.h:42);
  MAP_HALFSIZE clamp (GridDefines.h:169) — no Rust equivalent (F2). CHASE factor 0.5 ✓.
- Delegated (namigator find_random_point_around_circle / height_at): call-site delegation
  verified per MAPPING; crate internals not audited; no golden wire layout in this slice.
- Tests run: none (slice is internal positioning math, no wire layout / golden bytes).
