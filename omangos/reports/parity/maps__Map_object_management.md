---
area: game/Maps/Map.cpp (object/creature lifecycle + grid management)
slice: Map::Add/Remove (Player/Creature/GO/DynObj/Corpse non-instance), CreatureRespawnRelocation, GetHitPosition, UpdateObjectVisibility, SendObjectUpdates, AddObjectToRemoveList/RemoveAllObjectsInRemoveList, GetReachableRandomPosition (GetClosePoint/ScriptsStart out of slice)
cpp_root: ../mangos-classic
baseline: 2137d99
status: PARTIAL
checked: 2026-06-19
---

# Summary
The Map.cpp object-management surface is faithfully ported as the map-task model
(ADR 0008): `crates/world-core::maps::Map` is the pure grid state (1024² cell
index, add/remove/move/visibility broad-phase), and `::world` orchestrates the
add/remove + per-observer visibility diffs and respawn relocation. The
behaviorally load-bearing pieces — `UpdateObjectVisibility` (per-observer
create/destroy diff), `Map::Add(Player)` visibility ordering, the deferred-delete
queue, `CreatureRespawnRelocation`, `SendObjectUpdates`, and the ground branch of
`GetReachableRandomPosition` — all preserve the observable C++ outcome. The single
genuine, untracked gap is the air/underwater branches of
`GetReachableRandomPosition` (flying/swimming creatures); the only constant-value
check in scope (`SIZE_OF_GRID_CELL`, cell math) verifies against GridDefines.h.
`GetHitPosition` has no Rust counterpart but is currently unreachable (no
server-driven charge; knockback is client-side), so it is a tracked-as-absent note
rather than a live divergence. No critical or major findings.

**Update 2026-08-01 (nav pass).** F3 is ported: `Map::GetHitPosition` →
`NavMap::hit_position` over a new `CollisionBvh::object_hit_position`. F1's *geometry* half is
ported — `GetRandomPointInTheAir`, `GetRandomPointUnderWater`, `GetHeight`, `GetHeightInRange` and
the `GetReachableRandomPosition` fly/swim/ground dispatch all now live in `crates/nav`, behind one
entry point (`NavMap::reachable_random_point` taking a `RandomMover` of raw mover facts) so the
world.rs caller has a single place to dispatch; only that caller change remains. Re-reading the
reference while porting the dispatcher promoted one former "acknowledged divergence" — the ground
branch — to a real finding, F4, now also ported. Three upstream bugs found and replicated
bug-for-bug (an unused `max_z` ceiling, a player always treated as swimming, and a slope gate that
measures only the X delta and so rejects every due-north/south wander candidate). Status stays
PARTIAL on F1's caller half alone.
Resolution: none of the three is replicated any more: the swimming default is U131 and the slope
gate U123 (both fixed), and the unused `max_z` is not a bug (see F1); the off-map `Remove<T>` leak
under F2 is now fixed too.

# Findings

## F1: GetReachableRandomPosition air/water branches missing [severity: minor]
- C++: src/game/Maps/Map.cpp:3040-3100 (`Map::GetReachableRandomPosition`) — branches on
  `isFlying` → `GetRandomPointInTheAir` (Map.cpp:2966) and `isSwimming` + liquid status →
  `GetRandomPointUnderWater` (Map.cpp:2930), else `GetReachableRandomPointOnGround` (Map.cpp:2993).
- Rust: crates/world-core/src/world.rs:49645-49661 (wander random-point) and
  crates/nav/src/lib.rs:114 (`random_point_around` → namigator `find_random_point_around_circle`).
  Only the ground/mesh branch exists; there is no `isFlying`/`isSwimming` dispatch.
- Difference: a flying creature (e.g. a wyvern/gryphon escort) or an aquatic
  creature given a random-movement leg gets a ground-mesh point instead of an air
  or underwater point. Concrete input: a `MOVEMENT_TYPE_RANDOM` creature with the
  fly flag set wanders along the floor rather than airborne. Most wandering mobs are
  grounded, so impact is narrow.
- Suggested fix: add air/underwater point generators (or note that fly/swim wander is
  deferred) and branch in the wander path on the creature fly/swim state, mirroring
  `GetReachableRandomPosition`.
- Resolution (nav half — the generators and the dispatcher now exist; the world.rs wander leg still
  has to call them, which is the remaining half of this finding and lives in a file this agent does
  not own):
  - `Map::GetRandomPointInTheAir` → `LosView::random_point_in_the_air`
    (crates/nav/src/backend_rust.rs:496): the flat `0.7 * radius` cylinder, the `ground + 2.5`
    lift when the cylinder floor would sink into the ground, and the `GetHeight` failure → `None`.
  - `Map::GetRandomPointUnderWater` → `LosView::random_point_under_water`
    (crates/nav/src/backend_rust.rs:518): `ground + 0.5` floor clearance and the
    `min_z > level - 2` refusal when the water column is too thin to hold the mover.
  - `Map::GetReachableRandomPosition` → `NavMap::reachable_random_point`
    (crates/nav/src/backend_rust.rs:1044) / `LosView::reachable_random_point`
    (backend_rust.rs:588): the `radius < 1 → 1` widening and the isFlying / (isSwimming ∧ in-water)
    / ground dispatch, spelled ONCE here. The caller hands over raw facts as `RandomMover`
    (backend_rust.rs:256, re-exported from `nav`) — `is_flying`, `is_swimming`, and
    `liquid_level: Option<f32>` (the `GridMapLiquidData::level` when the origin's liquid status
    carries `LIQUID_MAP_IN_WATER | LIQUID_MAP_UNDER_WATER`, which `crates/nav` cannot compute since
    it holds no terrain grid — `terrain::HeightMap::liquid_status` does).
  - Supporting height probes, both absent before: `Map::GetHeight` →
    `LosView::ground_height` (backend_rust.rs:474) and `Map::GetHeightInRange` →
    `LosView::height_in_range` (backend_rust.rs:487), over a new
    `CollisionBvh::height_below` (crates/nav-query/src/collision_bvh.rs:168) that casts a vertical
    ray against terrain, WMO and doodads alike. The reference reconciles a raw `.map` grid height
    against a bounded vmap ray through three fallback casts; our tile carries the terrain surface
    and the placed models in one BVH, so that reconciliation collapses to one unbounded downward
    cast plus, for a mover under the terrain, one upward cast (the reference's unconditional
    `mapHeight` arm). Documented at backend_rust.rs:466-473.
  - Cost on the map tick: one BVH ray cast per height probe, two per air/underwater sample
    (microseconds each) — one sample per wander-leg *generation*, not per tick per unit.
    `NavMap::reachable_random_point` additionally does 5 `ensure_loaded` hash lookups so a mover
    within `radius` of an ADT seam can still be handed a point across it.
  - Pinned by `backend_rust::tests::air_random_point_keeps_clear_of_the_ground`
    (backend_rust.rs:1642) and `…::underwater_random_point_needs_a_water_column`
    (backend_rust.rs:1677), plus `nav-query`'s
    `collision_bvh::tests::height_below_finds_the_nearest_surface_including_terrain`
    (collision_bvh.rs:360), over a synthetic ADT-(54,30) tile carrying a flat terrain floor and a
    WMO wall. A flat floor makes the ground height constant, so the sampled angle only moves X/Y
    and every Z assertion is exact regardless of the draw.
  - Fail-first transcript (pre-fix, same tests):
    ```
    error[E0432]: unresolved imports `super::DiskSample`, `super::RandomMover`
    error[E0599]: no method named `reachable_random_point` found for struct `NavMap` in the current scope
    error[E0599]: no method named `reachable_random_point_on_ground` found for struct `LosView<'a>` in the current scope
    error[E0599]: no method named `height_below` found for struct `CollisionBvh` in the current scope
    error: could not compile `nav` (lib test) due to 10 previous errors
    error: could not compile `nav-query` (lib test) due to 10 previous errors
    ```
  - Post-fix: `32 tests run: 32 passed, 12 skipped` (`cargo nextest run -p nav -p nav-query`).
- Still open (world.rs, not this agent's file): the wander leg must build a `RandomMover` from the
  creature's fly/swim state plus `terrain::HeightMap::liquid_status` at the origin and call
  `NavMap::reachable_random_point` instead of `nav.random_point_around`.
- Resolution: FIXED — `start_wander_leg` now builds a `nav::RandomMover` and calls
  `NavMap::reachable_random_point`. `liquid_level` comes from `terrain::HeightMap::liquid_status` on
  `In | Under`, so the swim arm lights up the moment movement flags are modelled. The ground arm — the
  already-ported `radius * u` sampling with wall clamp and slope gate — now reaches all 40,445
  RANDOM-movement spawns, which is the real win.
  RED: with `random_point_around` restored, `a hovering wanderer takes the AIR generator` fails.
- **`creature_addon.moveflags` deliberately NOT ported, and this finding's reachability note needs
  amending because of it.** Current CMaNGOS loads `move_flags` into `CreatureDataAddon`
  (`Creature.h:331`) and then NEVER READS IT — a grep over the whole oracle returns that one
  declaration. Seeding live movement flags from it would be an INTENTIONAL DIVERGENCE, not parity. So
  the earlier note that "14 addon rows carry LEVITATING, so the branch change touches <= 14 spawns" is
  true of the DB but overstates the effect: those rows change nothing in CMaNGOS either, so the air
  branch touches ZERO spawns until the port models live movement flags. `is_flying` reads the port's own
  `MOVEFLAG_HOVER` and `is_swimming` is `false`, as `world.rs:740` already documents.

### Suspected upstream bugs (recorded, replicated)
- `Map::GetRandomPointInTheAir` (Map.cpp:2984) computes
  `float max_z = std::max(z + 0.7f * radius, min_z);` and then never reads it — the intended ceiling
  on the sampling cylinder is missing, so an air point's Z is only ever raised, never clamped down.
  Replicated by not clamping (backend_rust.rs:511-513).
- `Map::GetReachableRandomPosition` (Map.cpp:3046) initialises `bool isSwimming = true;` and assigns
  it only in the `TYPEID_UNIT` arm, so a **player** is unconditionally treated as swimming and takes
  the underwater branch whenever standing in water. Documented on `RandomMover::is_swimming`
  (backend_rust.rs:260-265) so a caller can reproduce it.
- Resolution: neither is mirrored any more. The `isSwimming = true` default is a real upstream bug
  (U131 in `docs/porting/UPSTREAM_BUGS.md`): the `RandomMover::is_swimming` doc no longer tells a
  caller to pass `true` for a player. The unused `max_z` is not a bug: the chosen Z is
  `max(min_z, z)`, which `max_z` always bounds, so the missing clamp changes nothing, and the comment
  no longer calls it replicated. Both in ab0e2371.

## F2: Map::Add<T> off-map coordinate gate replaced by silent clamp [severity: minor]
- C++: src/game/Maps/Map.cpp:583-617 (`Map::Add<T>`) and 1213-1218 (`Map::Remove<T>`) — if
  `p.x_coord >= TOTAL_NUMBER_OF_CELLS_PER_MAP` the object is NOT added/removed (`sLog.outError` +
  early return), leaving it out of the grid.
- Rust: crates/world-core/src/maps.rs:60-64 (`coord`) clamps off-map coordinates into
  `[0, CELLS_PER_MAP-1]`; `Map::add` (maps.rs:148) then indexes the object at the clamped edge
  cell unconditionally. `place_creature` (world.rs:15351) has no validity gate.
- Difference: an object with corrupt/off-map coordinates is silently pinned to a border cell
  instead of being rejected and logged. With valid DB spawn data this path is never hit, so it
  is defensive only — arguably the clamp is the safer default. No reproducible gameplay input
  with well-formed content.
- Suggested fix: optionally log + reject (or at least warn) when a spawn's coordinates fall
  outside the on-map range, to match the diagnostic the reference emits.
- Resolution: the gate is ported, split per object type exactly as the reference splits it.
  `checked_cell_of` (crates/world-core/src/maps.rs:100-107) returns `None` for a point off the
  1024-cell grid — mirroring the single `p.x_coord >= TOTAL_NUMBER_OF_CELLS_PER_MAP` test, which
  catches both ends because `CoordPair` holds `uint32` and a negative `int` wraps. `Map::add`
  (maps.rs:225-237) and `Map::remove` (maps.rs:246-257) now route an off-map object through
  `off_map_cell` (maps.rs:267-289), which `tracing::error!`s and refuses the operation —
  `Map::Add<T>`'s `sLog.outError` + early return, and `Map::Remove<T>`'s (which likewise returns
  before unlinking; that leak is upstream's, replicated bug-for-bug). A **player** is exempt:
  `Map::Add(Player*)` (Map.cpp:461-479) and `Map::Remove(Player*, bool)` (Map.cpp:1175-1185) have
  no such gate, so the player still enters/leaves. `cell_index` (maps.rs:110-113) also switched
  the shared axis math from `.floor()` to `.trunc()`, matching the reference's `int(...)` cast;
  the two agree for every on-map coordinate and differ only in `(-1, 0)`, which the reference
  accepts as cell 0.
- Reachability, measured 2026-08-01 against the live `vanilla` schema: 0 of the `creature` rows
  and 0 of the `gameobject` rows are off-map (largest |x| 16320.2 / |y| 16403.4, against a bound
  of 17066.67), so the gate is defensive exactly as the finding says. What it buys is the
  diagnostic — a runtime-computed position (summon, temp spawn, corpse) that goes wild is now
  logged and dropped instead of silently pinned to the border cell.
- Pinned by `maps::tests::an_off_map_object_is_rejected_not_pinned_to_a_border_cell`,
  `…::an_off_map_player_still_enters_the_map` and `…::an_object_that_drifts_off_map_is_not_removed`
  (maps.rs:517-605).
  - Fail-first transcript (pre-fix, same tests):
    ```
    FAIL world-core maps::tests::an_off_map_object_is_rejected_not_pinned_to_a_border_cell
    FAIL world-core maps::tests::an_object_that_drifts_off_map_is_not_removed
    panicked at crates/world-core/src/maps.rs:517:9:
    off-map coordinates make the reference refuse the removal
    ```
    (`an_off_map_player_still_enters_the_map` passed before and after — the player exemption was
    already the behaviour, it is now the documented one.)
  - Post-fix: `11 tests run: 11 passed` (`-E 'test(maps::tests)'`).
- Resolution: the `Map::Remove<T>` leak is no longer replicated. `Map::remove` logs the invalid
  coordinates and still removes the object from the border cell it was clamped into, so a despawn
  is never lost. Upstream bug filed in `docs/porting/UPSTREAM_BUGS.md` (An object off the grid is
  never removed from the map); `an_object_that_drifts_off_map_is_not_removed` was rewritten to the
  correct expectation as `an_object_that_drifts_off_map_is_still_removed`.

### Suspected upstream bug (recorded, replicated)
`Map::Add(Player*)` and `Map::Remove(Player*, bool)` skip the coordinate gate the templated
overloads apply, then build a `Cell` from the out-of-range `CellPair` and index through it
(Map.cpp:468 `Cell cell(p);`). That is undefined behaviour in the reference, not a design choice.
The port keeps the *observable* — the player stays on the map — by falling back to the clamped
border cell, and drops only the memory unsafety, which is not reproducible in a crate that denies
`unsafe`. Documented at maps.rs:262-270.

Resolution: the undefined behaviour is not reproduced; a player off the grid is indexed in the
clamped border cell and stays on the map. Filed with the `Remove<T>` leak in
`docs/porting/UPSTREAM_BUGS.md` (An object off the grid is never removed from the map).

## F3: GetHitPosition has no Rust counterpart [severity: minor]
- C++: src/game/Maps/Map.cpp:2825-2847 (`Map::GetHitPosition`) — returns the static-vmap +
  dynamic-tree wall-hit point so a charge/movement clamps at the first obstacle.
- Rust: MISSING (tag searched: `upstream:.*GetHitPosition` — none). crates/nav exposes
  `line_of_sight` (lib.rs:94) but no hit-position query.
- Difference: none observable today. The charge effect is not ported as a server-driven move,
  and knockback delegates to the client via `SMSG_MOVE_KNOCK_BACK` (world.rs:24765), so no caller
  needs the clamped landing point. Becomes a real gap only when a server-side charge/forced-move
  effect that must stop at walls is added.
- Suggested fix: when server-driven charge/forced movement is ported, add a hit-position query
  (namigator can supply the ray hit) rather than relying on LoS alone.
- Resolution: ported. `Map::GetHitPosition` → `NavMap::hit_position`
  (crates/nav/src/backend_rust.rs:1024) over the read-only `LosView::hit_position`
  (backend_rust.rs:446), on a new `CollisionBvh::object_hit_position`
  (crates/nav-query/src/collision_bvh.rs:133) that is a faithful port of
  `StaticMapTree::getObjectHitPos` — the closest hit along the leg, then the `modifyDist` nudge:
  negative pulls the point BACK toward the source and collapses to the source itself when the
  obstacle is nearer than the pull-back, positive pushes past it.
  - The Rust signature is `Option<NavPoint>` rather than the reference's `bool` + mutated out-params:
    `Some(hit)` is `true` with `dest` overwritten, `None` is `false` with the caller's `dest` left
    alone. Same two bits of information, one value.
  - **This cast is NOT the line-of-sight cast.** The reference reaches
    `getIntersectionTime` here through its default `ignoreM2Model = false`, so M2 doodads DO block a
    hit position, where `IsInLineOfSight` passes `true` and they do not. Terrain is excluded because
    it is not vmap geometry at all (the static tree holds only placed models); our tile carries the
    `.map` surface as `TriTag::TERRAIN` triangles for the height probes, so the filter is
    `!tag.is_terrain()` — exactly WMO ∪ M2, since `nav_geom::TriTag` has only those three classes.
  - Not modelled: the second arm, `m_dyn_tree.getObjectHitPos` (Map.cpp:2838). The port has no
    dynamic `GameObjectModel` tree (`rg dyn_tree|GameObjectModel` → no hits), so there is nothing to
    cast against; the static arm is chained across the leg's endpoint ADT tiles in the same
    re-cast-against-the-clamped-destination shape the reference uses to chain static → dynamic, which
    also makes the result the nearest hit.
  - Cost: one BVH ray cast per endpoint tile, the same shape and cost as an existing `line_of_sight`
    query (microseconds); no new hot-path work — nothing calls it every tick.
  - Pinned by `backend_rust::tests::hit_position_clamps_a_leg_at_the_first_wall`
    (backend_rust.rs:1612) and
    `nav-query collision_bvh::tests::object_hit_position_clamps_at_the_first_model`
    (collision_bvh.rs:326), which cover the clamp, the collapse-to-source case, the
    doodads-do-block case, and terrain never blocking.
  - Fail-first transcript (pre-fix, same tests):
    ```
    error[E0599]: no method named `hit_position` found for struct `NavMap` in the current scope
        --> crates/nav/src/backend_rust.rs:1247:14
    error[E0599]: no method named `object_hit_position` found for struct `CollisionBvh` in the current scope
        --> crates/nav-query/src/collision_bvh.rs:329:14
    error: could not compile `nav` (lib test) due to 10 previous errors
    error: could not compile `nav-query` (lib test) due to 10 previous errors
    ```
  - Post-fix: `32 tests run: 32 passed, 12 skipped` (`cargo nextest run -p nav -p nav-query`).
- Now-reachable callers (the "no caller today" premise of this finding no longer holds — these are
  the upstream sites a future port can wire straight through, all outside `crates/nav`):
  `WorldObject::GetFirstCollisionPosition` (Object.cpp:1715/1725, the knock-back / forced-move
  landing clamp), the leap/blink destination arms of `Spell::SetTargetMap` (Spell.cpp:1896/1976),
  and `Map::GetReachableRandomPointOnGround` itself (Map.cpp:3003), which is what makes the query
  live *inside this crate* today — see F4.

## F4: GetReachableRandomPointOnGround's one-shot sample replaced by navmesh resampling [severity: minor]
- C++: src/game/Maps/Map.cpp:2993-3038 (`Map::GetReachableRandomPointOnGround`) — ONE polar sample
  (`angle = rand_norm_f() * 2π`, `range = rand_norm_f() * radius`), clamped at the first wall via
  `GetHitPosition(..., -0.5f)`, then `GetHeightInRange` (±4 yd) and a 50° slope gate. It returns
  false and the caller retries; it does not resample internally.
- Rust (before this pass): `NavMap::random_point_around` → `nav_query`'s
  `random_point_around` (crates/nav-query/src/poly_mesh.rs:568) draws up to 32 samples, keeps the
  first that lands on the navmesh, and samples **area-uniformly** (`radius * sqrt(u)`) with no wall
  clamp and no slope gate. This was carried in the report's "Acknowledged divergences" as the ground
  branch of `GetReachableRandomPosition`; re-reading the reference, it is not equivalent.
- Difference: three observable ones. (a) Sampling density — the reference's `radius * u` clusters
  wander targets toward the spawn point; `radius * sqrt(u)` spreads them evenly over the disk, so
  wanderers roam wider than they should. (b) Failure rate — the reference fails a leg whenever the
  one sample is unusable (and, per the bug below, on every due-north/south sample), so the caller's
  retry cadence and the resulting movement rhythm differ; resampling internally never fails the same
  way. (c) The reference's point is wall-clamped and slope-gated against real collision geometry, so
  it never sits across a wall from the spawn; the navmesh sample is only "on some walkable polygon".
- Resolution: the reference's shape is ported as
  `LosView::reachable_random_point_on_ground` (crates/nav/src/backend_rust.rs:548) — one
  `DiskSample` (backend_rust.rs:209, `radius * u`, NOT `sqrt`), the `-0.5` wall clamp through the
  new `hit_position` (which is what makes F3's query live inside this crate), `height_in_range` at
  the reference's default 4 yards, and the 50° `MAX_SLOPE_IN_RADIAN` gate — and is the ground arm of
  `reachable_random_point`. `random_point_around` is deliberately left untouched and still serves
  its existing callers (flee / safe-point sampling), which are not this reference function.
- Pinned by `backend_rust::tests::ground_random_point_rejects_a_due_north_candidate`
  (backend_rust.rs:1711), which drives the branch at a fixed `DiskSample` so the direction-dependent
  gate is deterministic. Fail-first transcript and the post-fix run are the ones recorded under F1.

### Suspected upstream bug (recorded, replicated)
`Map::GetReachableRandomPointOnGround` measures the slope triangle's horizontal leg with the X delta
ALONE — `float ab = fabs(x - i_x);` (Map.cpp:3020) — where the diagram above it wants the horizontal
distance. Two consequences, both replicated at backend_rust.rs:570-577: a candidate on the origin's
own X (angle ±π/2, i.e. due north or south) has `ab == 0`, fails the `if (ab > 0.0f)` guard and is
rejected outright; and every near-north/south candidate gets an inflated `atan(ac/ab)` and is
rejected as "too steep" on ground that is in fact flat. Ground wander is therefore biased toward
east/west legs.

- Resolution: no longer replicated. The slope leg `ab` is now the 2-D horizontal distance, so a
  due-north or due-south candidate is accepted and a near-north/south one is no longer rejected as
  too steep; the test that pinned the rejection now pins the acceptance. Upstream bug filed as U123
  in `docs/porting/UPSTREAM_BUGS.md`; fixed in 5a8f9a04.

# Acknowledged divergences
- Map-task-per-(map,instance) model (ADR 0008) replaces `MapManager::Update` /
  `MapUpdateWorker` / grid load-unload threads — treated as MAPPED per the dispatch, not a
  finding. Confirmed: `crates/world-core::maps::Map` is map-task-owned pure state, mutated
  without locks.
- Deferred-delete queue (`i_objectsToRemove` / `RemoveAllObjectsInRemoveList`,
  Map.cpp:1586-1643): C++ defers deletes to end-of-update for iterator safety. The Rust port
  removes immediately (`despawn_creature` world.rs:32577 → `map.remove` → `refresh`), but every
  bulk update path first snapshots due guids into a `Vec` before mutating (e.g. `due_despawns`
  world.rs:17704-17713), so iterator invalidation cannot occur. Idiom-equivalent; observable
  outcome (object gone, observers get a destroy) preserved.
- `Map::Remove<T>` ordering (UpdateObjectVisibility BEFORE RemoveFromGrid, Map.cpp:1236-1237):
  the Rust order is reversed (`map.remove` then `refresh`), but `refresh` (world.rs:50449) rebuilds
  each observer's visible set from the grid and sends `destroy` for any guid in `previously` not
  in `now_visible`; since the removed entity is no longer gridded it is destroyed. Same observable
  result.
- `UpdateObjectVisibility` (Map.cpp:1459-1475) → per-observer create/destroy diff in
  `refresh` (world.rs:50449-50535), keyed to the observer's `visible` client set and only latching
  a guid as seen once its create-block built — matches `Player::UpdateVisibilityOf` inserting into
  the client set only after the create. Includes the precise 100yd + bounding-radius 2D distance
  gate over the cell broad-phase (world.rs:50463-50469).
- `Map::Add(Player)` (Map.cpp:461-580) self+nearby visibility ordering preserved in `enter`
  (world.rs:50037-50039): self refreshes (sees nearby), then each nearby observer refreshes (sees
  self). SOLOCRAFT (Map.cpp:489-573) and Eluna hooks are out of scope.
- `CreatureRespawnRelocation` (Map.cpp:1368-1390) → `relocate_to_spawn_origin` +
  `refresh_relocation` (world.rs:17808-17840): corpse teleported back to its DB spawn origin
  before standing up, with an epsilon short-circuit, and visibility re-fired at both the death
  spot and the spawn point. Wanderer origin re-seeded so the circle does not drift across death
  cycles.
- `SendObjectUpdates` (Map.cpp:2552-2571) — the drain-pending-updates-and-fan-out pattern is
  realized per-observer through the `refresh`/raw-update emission in `world.rs`; values-update
  packets ride `raw::values_update`. No standalone batched queue, but the observable field-update
  delivery is equivalent.
- ~~`GetReachableRandomPointOnGround` ground branch → `nav.random_point_around` (world.rs:49645)…
  faithful~~ — **withdrawn**: re-reading the reference shows the two are not equivalent (one-shot
  sample + wall clamp + slope gate vs. 32-try area-uniform navmesh resampling). Promoted to F4 and
  ported. The observed-only gate on the *caller* side stands: only player-activated grid cells tick,
  matching the reference.

# Deferred (tracked)
None. The Maps / grids / visibility ledger row (UPSTREAM_SYNC.md:40) is marked `partial` but
carries no "Missing — owners" list, so F1/F2/F3 are untracked gaps (see Ledger & tag
discrepancies), not deferrals.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md:40 "Maps / grids / visibility … partial" has NO inline gap note, unlike most
  partial rows. The three findings above (fly/swim random-point, off-map add gate, GetHitPosition)
  are real but untracked. The row should either gain a "Missing — owners" note enumerating them or
  be tightened; as written it under-documents the partial surface. As of this pass the only gap left
  under that row from this slice is F1's caller half (the world.rs wander leg's fly/swim dispatch);
  the geometry it needs now exists in `crates/nav`. UPSTREAM_SYNC.md is a shared file and was NOT
  edited here — the orchestrator applies that row change.
- No `upstream:` provenance tag in the codebase points at `Map.cpp` for any object-management
  symbol (only `crates/terrain/src/lib.rs:3` tags `GridMap.cpp`). The faithful ports
  (`relocate_to_spawn_origin` world.rs:17807, the `SendInitSelf`/`UpdateObjectVisibility` ordering
  comments world.rs:49769/50037, `refresh` world.rs:50482) cite the symbols in prose comments but
  not in the canonical `// upstream: classic/src/...` tag form, so a `rg "upstream:.*Map\.cpp"`
  locator returns nothing for this slice. Tag-form provenance would make these discoverable.

# Untestable
- ~~`GetHitPosition` parity cannot be exercised (no caller; see F3).~~ Withdrawn — the query is a
  pure geometric function of a tile's collision mesh, so a synthetic tile exercises it directly with
  no caller at all (`hit_position_clamps_a_leg_at_the_first_wall`, backend_rust.rs:1612).
- ~~The air/underwater random-point math (F1) is untestable until fly/swim wander exists.~~
  Withdrawn for the same reason: over a flat synthetic floor the sampled angle only moves X/Y, so
  every Z assertion in the cylinder math is exact regardless of the draw (backend_rust.rs:1642/1677).
  What genuinely remains untestable here is the *dispatch input* — that world.rs classifies a
  creature as flying/swimming correctly — which is the open half of F1.
- Live visibility/notify ordering is verified by reading the diff logic and the documented
  two-client harness runs noted in MEMORY; no golden byte test is in scope for this slice
  (visibility is create/destroy fan-out of already-pinned create-objects, not a new wire layout).
