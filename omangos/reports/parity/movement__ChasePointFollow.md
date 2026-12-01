---
area: movement
slice: movement__ChasePointFollow (ChaseMovementGenerator, PointMovementGenerator, FollowMovementGenerator)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
checked: 2026-06-15
status: PARTIAL (F1/F2/F3 resolved and re-verified 2026-08-03; F4 still open in the ledger as BLOCKED)
---

# Summary
The three server-side generators are present in `crates/world-core` as flattened tick
functions: chase lives in `World::chase` driven from `resolve_combat`, point-moves in
`create_point_move` / `creature_move_point` / `move_to_point_inform`, and follow in
`tick_follows` / `step_follow` / `heel_point`. The follow port is faithful in its
constants (`PET_FOLLOW_DIST 1.0`, `PET_FOLLOW_ANGLE π/2`, `FOLLOW_RECALCULATE_RANGE 2.5`,
40-yd snap) and matches `MotionMaster.h` byte-for-byte. The arrival-inform contract for
scripted point-moves (`MovementInform(POINT/WAYPOINT)`, summoner relay) is preserved. The
divergences are all in the *chase* arm: a hardcoded melee stop distance and re-chase
trigger that ignore combat-reach, a per-leg spline that is sent at WALK speed while the
authoritative position advances at RUN speed (the in-code comment claiming they agree is
false), and the absence of backpedal/fanning/distancing/closeness behavior that the ledger
note implies is present under "chase implemented". The follow repath threshold also uses a
simplified formula that closes ~1 yd later than upstream.

# Findings

## F1: Chase spline duration is WALK speed but the server advances at RUN speed [severity: major]
- C++: `TargetedMovementGenerator.cpp:569-576` (`DispatchSplineToPosition`) — the chase
  spline is launched via `MoveSplineInit`; `SetWalk(walk)` where `walk = EnableWalking()`
  is false for a chasing creature, so the client interpolates the leg at run speed; the
  server's spline position is the same machinery, so client render and server authority
  agree on velocity.
- Rust: `crates/world-core/src/world.rs:15747` builds the packet with
  `update::create_point_move`, whose duration (`crates/world-core/src/update.rs:1074`,
  `travel_ms` -> `update.rs:2126-2127`) divides the leg by `WALK_SPEED = 2.5`. The
  authoritative server step at `world.rs:15759` uses `RUN_SPEED (7.0) * TICK_INTERVAL`.
- Difference: the client is told to walk the whole corner over `leg_len / 2.5` seconds
  (2.5 yd/s), while the server jumps `7.0 * 0.5 = 3.5` yd per tick (7 yd/s). The comment
  at `world.rs:15752-15756` ("The move packet's duration uses the same speed, so the
  client's interpolation after one tick lands exactly here") is incorrect: 2.5 != 7.0.
  Concrete divergence: a creature 12 yd from its target — the server reports it at melee
  range after ~2 ticks (1 s, 7 yd closed), but every observing client still renders it
  ~2.5 yd into the leg. Melee-range, facing, and leash checks fire from a position the
  client never showed the creature occupying, which is the exact class of bug the comment
  was trying to avoid.
- Suggested fix: build the chase point-move at run speed (a run-speed variant of
  `create_point_move`, mirroring the existing charge variant at `update.rs:2131`) so the
  packet duration matches the `RUN_SPEED` server step; correct or delete the misleading
  comment.
- Resolution: FIXED — the chase leg's packet duration and the server cursor now come from ONE speed value, so the WALK-duration/RUN-step desync is structurally impossible. `resolve_chase_input` (`crates/world-core/src/world.rs`) computes `let run_speed = if walk { update::WALK_SPEED } else { update::RUN_SPEED * self.wounded_slow_factor(attacker) };` into `ChaseInput.run_speed`; `ChaseGenerator::decide` (`crates/world-core/src/motion/motion_master.rs`) emits `MotionAction::LaunchTo { dest: chase.contact, speed: chase.run_speed, walk: chase.walk, .. }`; `motion_state::update_motion` (`crates/world-core/src/world/motion_state.rs`) carries that `speed` through `LegRequest` into `MapState::apply_leg`, which passes the SAME `speed` to both `update::create_run_path` (whose duration is `spline_duration_ms(segments, speed)`, `crates/world-core/src/update/movement.rs`) and `MoveSpline::init(&controls, EvaluationMode::Linear, speed, facing, walk)`. `WALK_SPEED = 2.5` / `RUN_SPEED = 7.0` (`crates/world-core/src/update.rs`). The legacy one-tick-step `World::chase` and its false "uses the same speed" comment are gone. No test names the chase velocity directly; `builds_a_one_shot_point_move` pins the shared duration formula (`cargo nextest run -p world-core -E 'test(/builds_a_one_shot_point_move/)'` green 2026-08-03).

## F2: Chase stop distance and re-chase trigger ignore combat reach [severity: major]
- C++: `TargetedMovementGenerator.cpp:205-222` (`ChaseMovementGenerator::GetDynamicTargetDistance`):
  stop distance with `i_offset == 0` and `m_moveFurther == false` is
  `CHASE_DEFAULT_RANGE_FACTOR (0.5) * GetCombinedCombatReach(...)`; the re-chase trigger
  (`forRangeCheck = true`) is `i_offset + GetCombinedCombatReach(...)` and is evaluated via
  `RequiresNewPosition` (`:616-636`) which is squared-distance against the *spline final
  destination*, rechecked on a 250 ms `i_recheckDistance` timer (`:242`).
- Rust: `crates/world-core/src/world.rs:13502` triggers chase on a fixed
  `distance > MELEE_RANGE (5.0)`; `World::chase` (`:15723`) aims for
  `reach = MELEE_RANGE * 0.75 = 3.75` yards, a constant independent of either unit's
  combat reach / bounding radius.
- Difference: upstream's stop point scales with the combined combat reach of attacker and
  target (a tauren on a gnome vs a gnome on a tauren differ); the port uses a single
  3.75-yd contact and a single 5.0-yd re-chase threshold for all size pairings. Large
  creatures stop too far out (can fail to reach melee), small-vs-small stops too close.
  There is also no 250 ms recheck gate or "destination unchanged" short-circuit: chase
  re-sends a fresh `SMSG_MONSTER_MOVE` every 500 ms melee tick whenever `distance > 5.0`,
  where upstream suppresses the spline when the target has not moved past the window.
- Suggested fix: derive the stop and re-chase distances from a combined-combat-reach
  helper (attacker bounding radius + target bounding radius + base melee) and apply the
  0.5 / (offset + reach) factors, and gate re-dispatch on a "target moved past window"
  check instead of re-issuing each tick.
- Resolution: FIXED — combat reach now drives both the stop point and the re-chase trigger, and the 250 ms recheck exists. `combined_melee_reach` (`crates/world-core/src/world.rs`) is `combat_reach(target) + combat_reach(attacker) + BASE_MELEERANGE_OFFSET`, floored at `MELEE_RANGE`; constants re-checked BY NUMBER in the oracle: `BASE_MELEERANGE_OFFSET 1.33f` (`Entities/Unit.h:65`), `ATTACK_DISTANCE 5.0f` (`Entities/ObjectDefines.h:26`), and `WorldObject::GetCombinedCombatReach(forMeleeRange=true)` (`Object.cpp:1768-1781`) applies exactly that offset+floor. Stop point: `chase_contact_point` uses `CHASE_DEFAULT_RANGE_FACTOR * self.combined_melee_reach(...)` with `const CHASE_DEFAULT_RANGE_FACTOR: f32 = 0.5` — matching `#define CHASE_DEFAULT_RANGE_FACTOR 0.5f` (`TargetedMovementGenerator.cpp:176`) as consumed by `GetDynamicTargetDistance(forRangeCheck=false)` through `_getLocation`'s `GetNearPoint`. Relaunch: `ChaseInput.recheck_dist = combined_melee` tested in `ChaseGenerator::decide` as `distance_sq_3d(target.at.point, ctx.spline_final.unwrap_or(ctx.owner.point)) > recheck_dist * recheck_dist`, the squared-distance-against-spline-final form of `ChaseMovementGenerator::RequiresNewPosition` (`:616-635`, `i_offset == 0` and `m_moveFurther == false` giving the bare `distanceToCoords > dist` arm with `GetDynamicTargetDistance(forRangeCheck=true) = GetCombinedCombatReach(owner, true)`). Cadence: `ChaseGenerator::RECHECK_INTERVAL = Duration::from_millis(250)` mirrors `i_recheckDistance.Reset(250)`, and the no-op short-circuit `RELAUNCH_EPSILON_SQ = 0.3` mirrors `owner.GetDistance(x, y, z, DIST_CALC_NONE) > 0.3f` (also squared). The `MELEE_RANGE`-triggered `World::chase` the finding cited no longer exists.

## F3: Follow repath threshold uses a simplified formula [severity: minor]
- C++: `TargetedMovementGenerator.cpp:1065-1080` (`FollowMovementGenerator::GetDynamicTargetDistance`,
  `forRangeCheck = true`): `allowed_dist = (FOLLOW_RECALCULATE_RANGE - target_br)
  + FOLLOW_RECALCULATE_FACTOR * (owner_br + target_br)`, plus `i_offset` only when
  `i_offset > FOLLOW_DIST_GAP_FOR_DIST_FACTOR (1.0)`, and doubled when the target is
  wandering (`RANDOM_MOTION_TYPE`). `RequiresNewPosition` measures distance to the owner's
  current position, not raw center gap.
- Rust: `crates/world-core/src/world.rs:18732` repaths when
  `gap > dist + RECALCULATE_RANGE` i.e. `1.0 + 2.5 = 3.5` yards of raw center-to-center
  horizontal gap, with no bounding-radius term and no wandering-target doubling.
- Difference: for a default pet (`i_offset = 1.0`, which is NOT `> 1.0`, so upstream adds
  no offset term), upstream's allowed drift is `~2.5 + owner_br` (≈3.0-3.2 yd) measured to
  the heel, whereas the port allows 3.5 yd of center gap before repathing. The follower
  trails marginally farther and, against a wandering NPC target, repaths twice as often as
  upstream (no `*2` leeway). Observable as slightly looser/snappier heel-keeping; not
  combat- or wire-critical.
- Suggested fix: port `GetDynamicTargetDistance(forRangeCheck=true)` including the
  bounding-radius terms, the `i_offset > 1.0` gate, and the wandering-target doubling, and
  measure the gap to the heel position rather than raw centers.
- Resolution: FIXED — constants read by number at `TargetedMovementGenerator.cpp:1056-1063`
  (`FOLLOW_RECALCULATE_RANGE 2.5`, `FOLLOW_RECALCULATE_FACTOR 1.0`,
  `FOLLOW_DIST_GAP_FOR_DIST_FACTOR 1.0`, `FOLLOW_DIST_RECALCULATE_FACTOR 1.0`). Because the factor is
  exactly 1.0, `(2.5 - targetBR) + 1.0 * (ownerBR + targetBR)` collapses to `2.5 + ownerBR` — the
  TARGET radius cancels algebraically. `i_offset` joins only on a STRICT `>` against 1.0, and the band
  doubles under `RANDOM_MOTION_TYPE`.
  `MotionCtx.owner_bounding_radius` (`motion_master.rs:186`) is built at `world/motion_state.rs:250`
  from the real `MapData::unit_bounding_radius`, NOT the default constant — approximating it would be
  data-rot. `TargetSnapshot.wandering` (`motion_master.rs:89`) is resolved at `world.rs:21976` from
  the target's own `MotionMaster::top_kind()`. Band at `motion_master.rs:511-527`.
  The plan's suggested `TargetSnapshot.bounding_radius` was deliberately NOT added: the target radius
  cancels, so it would have been dead code.
  Pinned by `the_follow_recalc_band_is_the_owner_radius_not_the_follow_offset`, seen RED
  ("a 3.0 yd gap is past a pet's 2.889 yd band").
- The load-bearing constraint held: `owner_far` still gates BOTH the leg re-issue and the catch-up
  boost, verified by `a_follower_past_the_recalc_band_launches_with_a_catch_up_boost` still passing.
  That is the shipped grouped-follow work and was the stated regression risk.
- Bot effect, measured rather than guessed and NOT live-verified: bots follow at
  `follow_distance = 1.5` (> 1.0), so their band moves 4.0 -> 4.389 — 0.389 yd WIDER, marginally fewer
  re-issues, in the anti-stutter direction. The band NARROWS only where the offset is <= 1.0: pets and
  escort NPCs at `PET_FOLLOW_DIST = 1.0` go 3.5 -> 2.889, so pets tighten up and boost sooner, which
  is upstream's actual behaviour.
- Over-approximation logged rather than worked around: the port's `GeneratorKind::Random` covers both
  `RANDOM_MOTION_TYPE` and `CONFUSED_MOTION_TYPE`, so a CONFUSED master also doubles the band where
  upstream would not.

## F4: Chase backpedal / fanning / distancing / closeness behavior absent [severity: minor]
- Resolution: All four arms are now ported. Backpedal / FanOut / closeness / arrival-refacing were already in `resolve_chase_input` + `ChaseGenerator` (see the previous evidence). The fourth arm and its whole missing driver landed together: `crates/world-core/src/world/ranged_mode.rs` is the `UnitAI` caster layer (RangeModeType, m_mainSpells/m_distanceSpells harvested from CAST_MAIN_SPELL 0x100 / CAST_DISTANCE_YOURSELF 0x400 on ACTION_T_CAST, SetRangedMode, SetCurrentRangedMode, DistanceYourself with DISTANCING_CONSTANT, DistancingStarted/Ended, OnSpellCooldownAdded, OnSpellInterrupt, JustStoppedMovementOfTarget, IsMainSpellPrevented, IsEligibleForDistancing and the ranged arm of UnitAI::UpdateAI); CHASE_MODE_DISTANCING is `ChaseGenerator::{distance_yourself,is_distancing,take_distancing_ended}` in motion_master.rs, which suspends RequiresNewPosition while the leg flies and latches DistancingEnded on finalize / movement-failure / finalize-with-leg. m_attackDistance is `CombatState::hold_range`, which `resolve_chase_input` now turns into the i_offset destination (CutPath's stop distance) and relaunch band, and `begin_attack` pushes a chase for a ranged holder too. LIVE REACH (vanilla schema): 701 creature_ai_scripts rows carry ACTION_T_SET_RANGED_MODE over 686 entries (684 of them TYPE_PROXIMITY), 746 rows carry CAST_MAIN_SPELL over 667 entries, 71 rows carry CAST_DISTANCE_YOURSELF - none of it dead.
- C++: `TargetedMovementGenerator.cpp:340-475` (`Backpedal`, `FanOut`, `DistanceYourself`,
  `CHASE_MODE_*`, `CHASE_CLOSENESS_TIMER 2000`) — on reaching a player target a creature
  backpedals if it is inside `combatReach * 0.33`, fans out to avoid stacking with other
  attackers on the same victim, and re-faces the target on arrival
  (`HandleFinalizedMovement`, `:353-378`, `SetInFront`).
- Rust: no counterpart. `World::chase` sets orientation toward the target each step
  (`world.rs:15766`) but never backpedals, fans, or runs the closeness timer; chase ends
  implicitly when `distance <= MELEE_RANGE`.
- Difference: melee creatures attacking the same player stack on a single point instead of
  fanning, and a creature shoved into model-overlap does not back off. Visual/positional
  fidelity only; combat math is unaffected.
- Suggested fix: track this as an explicit chase-polish gap; port `Backpedal`/`FanOut`
  with the `CHASE_CLOSENESS_TIMER` gate once positional fidelity is in scope.

# Acknowledged divergences
- Manager singleton -> owned service: the C++ `MotionMaster`-driven generators are
  flattened into `World` tick functions (`tick_follows`, `resolve_combat`,
  `move_to_point_inform`). Behavior-preserving idiom per MAPPING.md; not a finding.
- Nav-mesh corner following in `chase`/`step_follow` (walking `path.get(1)` instead of the
  straight line) is the documented ADR-0005 architecture translation; KNOWN states chase
  legs follow nav corners with data present. Observable contract (creature routes around
  geometry) preserved.
- `PET_FOLLOW_DIST = 1.0`, `PET_FOLLOW_ANGLE = π/2` (`world.rs:143-145`) verified against
  `MotionMaster.h` (`#define PET_FOLLOW_DIST 1.0f`, `#define PET_FOLLOW_ANGLE (M_PI_F/2.0f)`).
  `FOLLOW_RECALCULATE_RANGE = 2.5` (`world.rs:18719`) and the 40-yd snap (`world.rs:18721`)
  match the C++ `#define FOLLOW_RECALCULATE_RANGE 2.5f` and the 40-yd catch-up clamp.
- Scripted point-moves are walk-only (`create_point_move` -> WALK_SPEED): KNOWN documents
  this; faithful for `MovePoint` scripted legs, which is the slice's arrival-inform path.
- `move_to_point_inform` / `summoned_movement_inform` arrival contract matches
  `PointMovementGenerator::MovementInform` (`PointMovementGenerator.cpp:110-129`): AI
  inform + temp-summon summoner relay. The `m_relayId` SCRIPT_TYPE_RELAY branch is handled
  elsewhere in the script engine (M4.n dbscripts) and is out of this slice.

# Deferred (tracked)
None of the findings appear under a "Missing — owners" entry in UPSTREAM_SYNC.md. The
Movement note (lines 107-115) lists chase/wander/waypoints/follow as *implemented*, so the
chase divergences (F1, F2, F4) are faithfulness findings against the implemented surface,
not tracked deferrals.

# Ledger & tag discrepancies
- UPSTREAM_SYNC.md Movement note (line 108) states "chase" is implemented without
  qualification, but the chase arm omits backpedal/fanning/distancing/closeness (F4) and
  diverges on stop distance and spline velocity (F1, F2). The note should either scope
  "chase" to "straight-line/nav-corner pursuit to a fixed melee contact" or add these as
  named gaps under "Missing — owners".
- `crates/world-core/src/world.rs:15756` carries a comment asserting the chase packet
  duration "uses the same speed" as the server step; this is factually wrong (WALK_SPEED
  2.5 vs RUN_SPEED 7.0) and should be corrected (F1). Documentation-only; no tag points at
  a wrong file.
- No mis-tagged constants found: every checked constant (`PET_FOLLOW_DIST`,
  `PET_FOLLOW_ANGLE`, `FOLLOW_RECALCULATE_RANGE`, 40-yd snap) matches its upstream value.

# Out of scope
- `FormationMovementGenerator` (`TargetedMovementGenerator.cpp:1157-1494`): formation slot
  following; outside the Chase/Point/Follow slice (formations tracked under M4.k1).
- `AssistanceMovementGenerator`, `RetreatMovementGenerator`, `StayMovementGenerator`,
  `PointTOLMovementGenerator` (`PointMovementGenerator.cpp:131-265`): point-move
  subclasses outside the slice's MovePoint/arrival-inform focus.

# Coverage
- C++ symbols in slice: Chase (`Initialize`, `Update`, `HandleTargetedMovement`,
  `GetDynamicTargetDistance`, `RequiresNewPosition`, `_getLocation`, `DispatchSplineToPosition`,
  `CutPath`, `HandleFinalizedMovement`, `Backpedal`, `FanOut`, `DistanceYourself`,
  `IsReachablePositionToTarget`); Point (`Initialize`, `Move`, `Update`, `MovementInform`);
  Follow (`GetDynamicTargetDistance`, `HandleTargetedMovement`, `_getLocation`, `Move`,
  `EnableWalking`, `GetSpeed`, `_getPollRate`). Mapped via implementation to Rust
  counterparts: chase -> `World::chase`/`resolve_combat`; point -> `create_point_move`/
  `creature_move_point`/`move_to_point_inform`; follow -> `tick_follows`/`step_follow`/
  `heel_point`. No `upstream:` tag points at a wrong file/symbol.
- Not covered (out of slice): Formation/Assistance/Retreat/Stay/PointTOL subclasses; the
  speed catch-up boost (`FollowMovementGenerator::GetSpeed`/`IsBoostAllowed`) — the port
  uses fixed walk-speed legs, a known simplification consistent with KNOWN's walk-only
  note (noted, not separately filed; see F3 cluster).
- Delegated (wow_srp/gtker): none — these are server-side generators, not wire crates.
  The chase/follow packets reuse the hand-built `SMSG_MONSTER_MOVE` from `create_point_move`
  (already audited under the wire-crate slice).
- Tests run: `cargo nextest run -p world-core --no-run` — builds clean. Existing unit
  tests cover `heel_point` and wander; none pin the chase velocity/stop-distance behavior
  flagged in F1/F2.
