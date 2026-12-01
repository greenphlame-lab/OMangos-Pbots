---
area: movement / ChaseMovementGenerator backpedal + fan-out (commit 7cd690e1)
slice: chase_reposition / fan_out_destination / Backpedal / FanOut / near_point geometry
cpp_root: ../mangos-classic/src
baseline: TargetedMovementGenerator.cpp (classic)
checked: 2026-06-25
status: FIXED (F1, F2 both resolved and re-verified against the oracle 2026-08-03)
---

# Summary
The backpedal + fan-out repositioning port is geometrically and structurally close to
`ChaseMovementGenerator::Backpedal`/`FanOut`: the 2s closeness debounce, the `min(combinedReach,
3.75)` clamp, the 0.75x-reach backpedal point along `orientation+π` around the target, the
`π/5..π/4` fan band with a random `±direction`, the world-boss fan exclusion (rank 3) and the
`DONT_REPOSITION` flag value (0x00010000 in StaticFlags4) are all faithful, and the reposition
dispatches at walk speed with a self-consistent walk-speed server step (so it does NOT inherit the
chase-leg walk/run mismatch from movement__ChasePointFollow F1). Two real divergences remain: (1)
the too-close predicate compares a *linear 2D* distance against a *squared* threshold — a
dimensional mismatch that over-triggers backpedal (and starves fan-out) for larger combat reaches;
(2) the `DONT_REPOSITION` flag disables only backpedal in Rust, whereas in C++ it returns at the top
of `Backpedal` and therefore suppresses fan-out as well. A handful of low-severity nuances are
flagged.

# Findings

## F1: too-close test compares linear distance to a squared threshold [CONFIRMED-DIVERGENCE, severity: major]
- C++: `TargetedMovementGenerator.cpp:408` (`ChaseMovementGenerator::Backpedal`) —
  `i_target->GetDistance(x, y, z, DIST_CALC_NONE) < (targetDist*targetDist)*0.33f`.
  `GetDistance(..., DIST_CALC_NONE)` returns the **squared 3D** distance `dx²+dy²+dz²`
  (`Object.cpp:1314,1331`). So the predicate is `dist3d² < targetDist² * 0.33`, i.e.
  `dist3d < targetDist * sqrt(0.33) ≈ 0.574 * targetDist`.
- Rust: `crates/world-core/src/world.rs:39902` —
  `horizontal_distance(from, target_pos) < target_dist * target_dist * 0.33`, where
  `horizontal_distance` (`world.rs:80038`) is `hypot(dx, dy)` — the **linear 2D** distance. The unit
  test `too_close_test_fires_inside_one_third_of_reach_squared` (`world.rs:81058-81068`) and its
  comment explicitly acknowledge the LHS is linear while the C++ LHS is squared.
- Difference: the LHS is dimensionally inconsistent with the RHS. The Rust trigger radius is
  `targetDist² * 0.33` yards; the C++ trigger radius is `0.574 * targetDist` yards. They only roughly
  coincide near `targetDist ≈ 1.7`; they diverge sharply at the clamp `targetDist = 3.75`:
  C++ fires inside **2.15 yd**, Rust fires inside **4.64 yd** — more than double the radius. For a
  large-reach creature the Rust port treats almost the whole in-melee band as "too close" and
  backpedals, and because the too-close branch short-circuits before the fan-out branch, it also
  *suppresses fan-out* for stacked attackers on big mobs. The dz term is also dropped (2D vs 3D),
  a secondary, smaller effect on slopes.
- Suggested fix: square the LHS (and use 3D to match `DIST_CALC_NONE`):
  `distance_3d_sq(from, target_pos) < target_dist * target_dist * 0.33` (`distance_3d_sq` already
  exists at `world.rs:80490`). Update the test comment accordingly.
- Resolution: FIXED — the too-close predicate compared a LINEAR 2D distance (`horizontal_distance`) against a SQUARED threshold. It now reads `too_close = distance_3d_sq(&from, &target_pos) < target_dist * target_dist * 0.33` in `resolve_chase_input` (`crates/world-core/src/world.rs`), with `target_dist = self.combined_combat_reach(attacker, target).min(3.75)`. Verified against the oracle by number: `ChaseMovementGenerator::Backpedal` (`TargetedMovementGenerator.cpp:393-417`) tests `i_target->GetDistance(x, y, z, DIST_CALC_NONE) < (targetDist * targetDist) * 0.33f`, and `WorldObject::GetDistance(x,y,z,DIST_CALC_NONE)` (`Object.cpp:1308-1332`) returns `dx*dx + dy*dy + dz*dz` — squared 3D — so both sides are now squared 3D; `distance_3d_sq` (`crates/world-core/src/world/geometry.rs`) is exactly that sum, pinned by `distance_3d_sq_counts_the_vertical_separation`. The legacy `World::chase` arm the finding cited is gone: chase is a `ChaseGenerator` on the `MotionMaster` (`crates/world-core/src/motion/motion_master.rs`) consuming `ChaseInput.too_close`, and the stale test comment that documented the divergence no longer exists.

## F2: DONT_REPOSITION flag suppresses only backpedal, not fan-out [CONFIRMED-DIVERGENCE, severity: minor]
- C++: `TargetedMovementGenerator.cpp:399-417` — `Backpedal` returns at the top when
  `!m_backpedalEnabled` (the `DONT_REPOSITION_IF_MELEE_TARGET_IS_TOO_CLOSE` flag). `FanOut` is only
  ever reached from inside `Backpedal`'s else branch (`:415`; it has no other caller —
  `TargetedMovementGenerator.cpp:341` is the sole entry, via `Backpedal`). Therefore the flag
  disables BOTH backpedal and fan-out.
- Rust: `crates/world-core/src/world.rs:39903-39912` — the `backpedal_enabled` gate is checked only
  inside the `too_close` arm. When the creature is NOT too close, control falls to
  `else if fanning_enabled { fan_out_destination(...) }`, so a `DONT_REPOSITION`-flagged creature
  still fans out.
- Difference: a creature carrying StaticFlags4 0x00010000 that is on the contact radius (not too
  close) with a stationary sibling will fan out in Rust but stays put in C++. Practical impact is
  limited to the small set of creatures that carry this flag.
- Suggested fix: when `too_close && !backpedal_enabled`, the current early-return is correct; add an
  equivalent guard so that `!backpedal_enabled` also skips the fan-out branch (return false before
  evaluating `fanning_enabled`), mirroring the top-of-`Backpedal` return.
- Resolution: FIXED — `DONT_REPOSITION` gated only the backpedal arm, leaving fan-out reachable. `resolve_chase_input` (`crates/world-core/src/world.rs`) now opens the whole reposition block with `if target.is_player() && backpedal_enabled {`, so the `} else if fanning_enabled { self.fan_out_destination(...) }` arm sits INSIDE the gate and a flagged creature neither backpedals nor fans. Matches the oracle: `Backpedal` returns at the top on `!m_backpedalEnabled` (`TargetedMovementGenerator.cpp:399-400`) and `FanOut` is only ever called from `Backpedal`'s else branch (`:415`), its sole caller. Flag values re-checked by number in `reposition_flags`: `DONT_REPOSITION = 0x0001_0000` (`CreatureDefines.h` `CreatureStaticFlags4`) and `RANK_WORLD_BOSS = 3` (`CREATURE_ELITE_WORLDBOSS`). No unit test names this arm; the enclosing generator path is exercised by the `motion_master` chase tests.

# Acknowledged divergences (FLAGGED-NEEDS-JUDGMENT, low severity)
- Fan-out collider "is moving" proxy: C++ `!unit->IsMoving()` (`:440`) vs Rust
  `!self.move_arrivals.contains_key(&other)` (`world.rs:39965`). `move_arrivals` tracks scripted/
  point moves; a chasing sibling mid-spline may not be in it, so the proxy is approximate. Also the
  C++ `!UNIT_FLAG_UNINTERACTIBLE` exclusion (`:440`) is not reproduced. Low impact.
- Facing: Rust sets `orientation = atan2(target - from)` at dispatch (`world.rs:40043`), so the
  creature faces the target for the whole backpedal leg; C++ `SetInFront(target)` runs on arrival
  (`HandleFinalizedMovement:356-357`), facing movement direction during the leg. Cosmetic.
- Closeness cadence: C++ disables the timer (`m_closenessAndFanningTimer = 0`) on every re-path
  (`:280`) so an actively chasing creature never backpedals mid-chase; Rust's
  `closeness_fanning_at` is not reset by `chase()` (`world.rs:39745`), so in oscillating in/out-of-
  range cases it may fire a touch sooner. Minor cadence nuance.
- Fan mirror-retry: C++ retries the `-direction` angle if the first `DispatchSplineToPosition`
  fails (`:462-472`); Rust documents that its dispatch always resolves a reachable point so the
  retry has no trigger (`world.rs:39977-39980`). Acceptable given the differing dispatch contract.
- Pet edge: C++ `IsWorldBoss()` returns false for pets even at rank 3 (`Creature.h:669-672`); Rust
  keys purely on `creature.rank != 3` (`world.rs:39893`). Negligible (rank-3 pets do not occur).

# Verified faithful
- `CHASE_CLOSENESS_TIMER = 2000 ms` -> `Duration::from_secs(2)` (world.rs:39862). ✓
- `DONT_REPOSITION = 0x00010000`, read from `static_flags[3]` (StaticFlags4) — value matches
  `CreatureDefines.h:159`. ✓
- World-boss rank `CREATURE_ELITE_WORLDBOSS = 3` (`SharedDefines.h:1191`) -> `RANK_WORLD_BOSS = 3`. ✓
- `targetDist = min(combinedReach, 3.75)`; backpedal point at `0.75 * targetDist` along
  `NormalizeOrientation(orientation + π)` computed around the **target** via `GetNearPoint`
  (`:404,410-411`) -> `near_point(target_dist*0.75, ori, target_pos)` (world.rs:39910-39911). ✓
- Fan: `fanningRadius = 1`, `fanAngleMin = π/5`, `fanAngleMax = π/4`, `irand(0,1)`->∓1,
  `frand(min,max)*direction` off `orientation+π`, near point at full `combinedReach` around target
  (`:428-452`) -> `fan_out_destination` (world.rs:39955-39983). ✓
- Reposition dispatched walk-speed with a walk-speed server step (world.rs:40026,40035) — internally
  lockstep; does NOT carry the chase-leg walk/run desync (movement__ChasePointFollow F1). ✓
- Reposition only runs on the in-melee branch (`distance <= melee_reach`, world.rs:33901,33928),
  mutually exclusive with `chase()` (`distance > melee_reach`) — no plain-chase regression. ✓
- `normalize_orientation = rem_euclid(2π)` matches `MapManager::NormalizeOrientation`. ✓

# Coverage
- C++ symbols in slice: Backpedal, FanOut, HandleTargetedMovement reached-branch gate, Initialize
  (m_fanningEnabled/m_backpedalEnabled), closeness timer — all mapped via the `upstream:` tag at
  world.rs:39850-39851 and located in `World::{chase_reposition, fan_out_destination, near_point,
  dispatch_reposition_move, rearm_closeness}`.
- Constants opened and value-checked against headers: CHASE_CLOSENESS_TIMER, DONT_REPOSITION
  (0x00010000), CREATURE_ELITE_WORLDBOSS (3), DIST_CALC_NONE semantics (squared 3D),
  fan angles, 3.75/0.75/0.33 factors — all confirmed.
- Tests run: none executed (read-only); the in-file unit tests at world.rs:81041-81099 were read
  and one (`too_close_test_...`) documents F1.
