---
area: entities
slice: entities__Creature_movement — Creature::SetBaseWalkSpeed/SetBaseRunSpeed, Unit::UpdateSpeed's creature arm, creature_template.speedwalk/speedrun
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: PARITY (F1-F3 resolved 2026-08-04)
generated: 2026-08-04
---

# Summary

Filed 2026-08-04 while measuring `entities__Player_skills#F5`, which asked whether
`creature_model_info.speedwalk`/`speedrun` needed a reader. They do not — every one of the 10,534
rows is identical, so that column pair cannot change any creature's speed. But tracing WHY it is
dead led through `Creature::SetBaseRunSpeed`'s precedence walk to the columns that are not dead, and
those have no reader either.

This is the "two paths compute the same quantity differently" shape in its purest form: the port
reproduces the multiplier's *position* in `Unit::UpdateSpeed` — there is a real `creature_run_speed`
slot, applied after the 191 cap, exactly where upstream applies `m_baseSpeedRun` — but never its
data-driven *value*. The slot is written only by a script (Ossirian's Speedup) and by GM
`.modify speed`, and defaults to `1.0` for every other creature on every map.

# Findings

## F1: `creature_template.speedwalk`/`speedrun` have no reader, so every creature moves at the wrong speed [severity: major]

- C++: `Creature::SetBaseWalkSpeed` / `SetBaseRunSpeed`
  (`src/game/Entities/Creature.cpp:2911` / `:2925-2935`) resolve a creature's base speed multiplier
  by a strict precedence — **mount, then `creature_template.SpeedRun`, then the model's speed** —
  falling through to the model only when the template value is zero. `Unit::UpdateSpeed`
  (`src/game/Entities/Unit.cpp:8740-8753`) then applies it as the **last** term, after the slow aura
  and inside an `if (IsCreature())` arm:
  ```cpp
  if (IsCreature())
  {
      switch (mtype)
      {
          case MOVE_RUN:  speed *= m_baseSpeedRun;  break;
          case MOVE_WALK: speed *= m_baseSpeedWalk; break;
          default: break;
      }
  }
  SetSpeedRate(mtype, speed * ratio, forced);
  ```
  The base itself is `baseMoveSpeed[MOVE_RUN] = 7.0f`, which is why the *default* template value is
  `1.14286`: `7.0 × 1.14286 = 8.0 yd/s`, the number every player knows as creature run speed.
- Rust: `MapState::move_speed_rate` (`crates/world-core/src/world.rs`) folds the speed auras and then,
  for `MoveType::Run`, multiplies by `self.sim.creature_run_speed.get(&holder)`. That map is this
  port's `m_baseSpeedRun` and it sits in exactly the right place — but nothing seeds it from the
  creature's template. Its only writers are the Ossirian script and GM `.modify speed`; every other
  creature reads the `unwrap_or(1.0)` default. `MoveType::Walk` has no equivalent term at all.
  `rg 'speedrun|speed_run|speedwalk|speed_walk' crates/` returns **no reader** — only migration DDL
  and two prose comments.
- Difference: **every creature in the world runs at `7.0 yd/s` where upstream runs it at
  `7.0 × speedrun`.** Two populations, and the first is the one that matters:
  - the 43,747 spawns on the default `1.14286` run at **7.0 instead of 8.0 — a flat 12.5% too
    slow, everywhere**. This is not a corner case; it is the baseline chase speed of the game.
  - the 18,487 spawns whose template differs from the default are wrong by their own factor, in
    both directions: 9,779 spawns at `0.85714` should run 6.0 yd/s and run 7.0 (**17% too fast**),
    5,375 at `1.42857` should run 10.0 and run 7.0 (**30% too slow**), and the extreme is the drag
    cars (entries 4945/4946, `speedrun = 4.28571`) which should run **30.0 yd/s** and run 7.0.
  Walk speed has the same gap on a smaller population.
- Reachability, MEASURED against the live DB 2026-08-04:
  ```sql
  SELECT count(*) AS spawns,
         count(*) FILTER (WHERE t.speedrun = 0) AS speedrun_zero,
         count(*) FILTER (WHERE abs(t.speedrun - 1.14286) > 0.0001) AS run_differs,
         count(*) FILTER (WHERE abs(t.speedwalk - 1.0)   > 0.0001) AS walk_differs
  FROM vanilla.creature c JOIN vanilla.creature_template t ON t.entry = c.id;
  -- 62,234 | 0 | 18,487 | 10,571
  ```
  **62,234 of 62,234 live spawns (100%)** get the wrong run speed, because the port applies no
  multiplier at all and no template carries the identity value 1.0. 18,487 (29.7%) are additionally
  wrong by a template-specific factor; 10,571 (17.0%) walk wrong. **0 of 10,384 templates have
  `speedrun = 0`**, which is separately why `entities__Player_skills#F5`'s model-info columns are
  unreachable — the template value always wins the precedence.
- Suggested fix: seed `sim.creature_run_speed` from `creature_template.speedrun` at spawn (and add
  the walk twin), keeping the script/GM writers as overrides above it — which is upstream's
  precedence, since `SetBaseRunSpeed(force = true)` is exactly what a script override is. **Do not
  fold it into the aura rate**: it belongs after the 191 cap, and it must not apply to players.
  Note the precedence order carefully — mount before template — and note that `speedrun = 0` means
  "fall through", not "stand still", even though no live row exercises it.
- Owner slice: `crates/world-core/src/world.rs` (`move_speed_rate`, the creature spawn path),
  `crates/world-core/src/entities.rs` (the `Creature` template fields), the creature loader.
- Resolution (2026-08-04): ported. **Filing this rather than fixing it was the wrong call and was
  corrected the same day** — "it changes behaviour" and "it is universal" are explicitly NOT grounds
  to defer under this project's rules; only a *measured* unsafety or a *missing* prerequisite is, and
  neither applied. The multiplier's slot already existed.
  `load_creature_speeds` reads `speedwalk`/`speedrun` as a **side map keyed by template entry**, the
  pattern `load_creature_inhabit_types` already uses — so neither the 65-to-76-column spawn queries
  nor any `.sqlx` entry is touched, and `cargo sqlx prepare` is not needed. It is a runtime
  `query_as` over `plugins.creature_template_all`, storing only the templates that differ from the
  engine defaults; a missing key means the defaults, exactly as the inhabit-type map means
  ground+water.
  `creature_base_speeds` resolves `Creature::SetBaseRunSpeed`'s precedence — a script-forced rate
  (upstream's `force = true`; Ossirian's Speedup and GM `.modify speed` are the only writers) wins,
  otherwise the template's own value — and `move_speed_rate` applies it where upstream does, after
  the 191 cap and inside the equivalent of `if (IsCreature())`. **A player takes none of it.**
  Two publish sites needed it, not one: the rate feeds the spline the creature actually moves on
  (`RUN_SPEED * owner_speed_rate` in the chase generator), and the creature CREATE block was writing
  the bare `baseMoveSpeed` constants — a create saying 7.0 while the server moves at 8.0 makes the
  client skate. `living_movement` now takes the resolved `(walk, run)` pair.
  **The `speedrun = 0` fallthrough is deliberately not modelled.** `SetBaseRunSpeed` consults the
  model's speed only when the template value is zero, and **0 of 10,384 templates carry a zero**, so
  the arm is unreachable on this data — and `creature_model_info`'s own columns are identical on all
  10,534 rows anyway (`entities__Player_skills#F5`, refuted). Stated rather than silently omitted.
  **An existing test had been calibrated against the bug**, which is the clearest evidence of its
  reach: `full_speed_multiplies_the_run_rate_and_a_negative_one_divides_it` asserted Buru's rate as a
  flat 4.0 for a +300% aura. Upstream folds the auras and THEN multiplies by `m_baseSpeedRun`, so the
  real answer is `4.0 × 1.14286`. It is now written as that product rather than a baked 4.5714, so
  the dependency is visible to the next reader. It was the only affected test of 4,141.
  Pinned by `a_creature_runs_at_its_template_speed_multiplier_not_the_bare_base`, which asserts the
  DEFAULT case first because that is where the bug lives — an ordinary creature must read 8.0, not
  the bare 7.0. Mutation-checked twice: making the default `(1.0, 1.0)` fails it, and dropping the
  multiplier fails it.
  **STILL NOT LIVE-VERIFIED, and this is the surface that most wants it.** Chase closure, leash
  behaviour and the fleeing paths are all downstream of a 12.5% baseline change.

## F2: a waypoint node's stored facing is never applied [severity: minor]
Filed 2026-08-04 while specifying `gm__commands#F3` batch 14, which cannot write an orientation the
port does not read.
- C++: `WaypointNode` (`MotionGenerators/WaypointManager.h:40`) carries
  `std::optional<float> orientation`, loaded from the three waypoint tables with `100.0` as the "no
  orientation" sentinel (`WaypointManager.cpp:239` / `:364` / `:473` —
  `ori == 100.f ? std::nullopt : std::make_optional(ori)`). Its ONE behavioural consumer is
  `SendNextWayPointPath` (`WaypointMovementGenerator.cpp:396-399`):
  `if (nextNode->orientation && nextNode->delay != 0) init.SetFacing(*nextNode->orientation);` —
  which rides the movement spline's own terminal facing (`Final_Angle`), NOT a standalone
  `SetFacingTo` turn.
- Rust: `entities::Waypoint` had no orientation field and none of the three loaders selected one, so
  the facing could not exist; `WaypointGenerator::launch` hardcoded `Facing::Tangent`.
- Difference: a patroller that should stop and face a specific direction at a node instead keeps
  whatever heading it arrived on. Visible on guards, innkeeper patrols and any scripted stand-post.
- Reachability, MEASURED: **1,283 nodes over 501 spawns across 23 maps** — 15.3% of patrollers. The
  `delay != 0` half of upstream's gate is what makes that number small: 31,449 rows carry a real
  facing but only 1,283 of them also carry a non-zero `WaitTime`.
- Resolution (2026-08-04): ported, all three links — the field, the conversion, and the generator's
  facing. A loader-only patch would have been dead code, which is the hazard this campaign keeps
  hitting; the port's facing seam (`Facing::Angle` → `SMSG_MONSTER_MOVE` type 4) already existed and
  was already byte-tested, so what was missing was the three links between it and the data.
  **`Option<f32>`, not a float sentinel, and the reason is measured**: a stored `0.0` is a REAL
  east-facing (21,932 of 53,469 `creature_movement` rows) while `100.0` means "none" (22,020), so no
  single float can encode both. The `== 100.0` compare is upstream's own and correct here because
  the value round-trips bit-for-bit from a `real` column; it is deliberately not "fixed" to an
  epsilon compare, which would swallow a genuine facing of 100 radians.
  **The `delay != 0` gate is the part that is easy to lose.** Upstream turns a creature only at a
  node it actually STOPS at — its `SendNextWayPointPath` merges consecutive zero-delay nodes into one
  spline, so a pass-through node's facing is never even read. Dropping that term looks harmless and
  would apply ~24x too many facings. It is pinned in both directions.
  Non-finite orientations collapse to `None` — a deliberate divergence from upstream, which only
  logs and would leave a `Some(NaN)` in place; a `NaN` would poison `MonsterMoveFacingAngle` on the
  wire, and `IsValidMapCoord`'s optional overload exists to express exactly this. Angles are wrapped
  to `[0, 2π)` as `MoveSplineInit::SetFacing` does — 10 live rows are out of range.
  All three loaders were `sqlx::query!` macros, so widening the SELECT would have needed
  `cargo sqlx prepare` (banned — it once pruned 97 entries). They are converted to runtime queries
  reading columns BY NAME through `try_get`, which cannot transpose the three same-typed coordinate
  columns, and the three orphaned `.sqlx` entries are deleted (the fourth `waypoint_path` reader,
  `load_waypoint_path_escorts`, is untouched).
  Pinned by `a_waypoint_facing_applies_only_where_the_creature_stops`, mutation-checked twice:
  dropping the wait gate fails it, and dropping the facing arm fails it. Workspace 4,144 passing.
  **NOT LIVE-VERIFIED** — the observable is a patrolling guard turning to face his post on arrival.

- Follow-up (2026-08-05): **that fix shipped a regression that took the entire waypoint subsystem
  down, and only a live server surfaced it.** Reading the orientation meant converting
  `load_waypoints`, `load_movement_templates` and the `waypoint_path` loader from `sqlx::query!`
  macros to runtime by-name queries — and the transcription decoded `waittime` as `i32` where the
  column is `bigint` in all four waypoint tables. A runtime query is not type-checked, so nothing
  caught it: `cargo check`, clippy and 4,165 tests were all green.
  It does not fail on a large value; it fails on **every row**, and `?` takes the whole load with
  it. So `paths.waypoint` and `paths.movement` were **empty on every map**, and from
  `4c567334` (2026-08-04 23:12) until this fix **no creature in the world walked a
  `creature_movement` path** — 53,469 rows plus 17,131 template rows, every patrolling guard and
  roamer standing still.
  Found by running `.wp add` against a live server: the leaf refused, and the server log had been
  saying why since startup —
  `could not load creature waypoints map_id=0 err=ColumnDecode { index: "waittime", source:
  "Rust type i32 (as SQL type INT4) is not compatible with SQL type INT8" }`.
  Fixed at all three sites (`i64`, then a checked narrowing). Every other runtime `try_get` in these
  loaders was cross-checked against `information_schema` in the same pass — `id` bigint/`i64`,
  `pathid` bigint/`i64`, `point` integer/`i32`, `scriptid` integer/`i32` all already correct;
  `waittime` was the only mismatch, and it was wrong in all three.
  **The gate gap is real and is not closed by this fix.** A runtime query buys freedom from `.sqlx`
  churn at the cost of compile-time column typing, and this port now has 13 such decodes in the
  waypoint loaders alone. Nothing in `just check` can catch the next one — it needs a database.
  The error was logged at ERROR on every startup for a day and nobody read it, which is the same
  shape as the three gates this campaign found that nobody ran.

## F3: `CallAssistance` recruits by creature family where upstream recruits by faction [severity: major]
Filed 2026-08-04 by a "two paths compute the same quantity differently" sweep — the sibling
`call_for_help` filtered on faction all along, which is what made the disagreement provable rather
than a judgement call.
- C++: `Creature::CallAssistance` (`Entities/Creature.cpp:2192-2209`) fans
  `AI_EVENT_CALL_ASSISTANCE` over a radius, and recruitment is gated by `Creature::CanAssistTo`
  (`:2225-2251`), whose ONLY kinship test is `if (checkfaction) { if (GetFaction() != u->GetFaction())
  return false; }`. **There is no creature-family term anywhere in it.** Its other gates: alive, not
  `IsNoAggroOnSight`, not `SPAWNING|UNINTERACTIBLE|IMMUNE_TO_NPC`, not already in combat, and
  `if (GetMasterGuid()) return false` — only a FREE creature assists.
- Rust: `family_rally` (`crates/world-core/src/world.rs`) filtered `friend.family == family` and
  returned early on `caller.family == 0`.
- Difference: **the config constant's name is the trap.**
  `CONFIG_FLOAT_CREATURE_FAMILY_ASSISTANCE_RADIUS` supplies only the RADIUS; reading its name as the
  semantic turned the whole recruitment into a beast-family filter. A creature with family 0 —
  every humanoid, every named NPC — rallied nobody at all, and the rest rallied only their own beast
  family instead of their faction.
- Reachability, MEASURED 2026-08-04: **47,724 of 62,234 live spawns (76.7%) have `family = 0` and so
  rallied nobody**; the remaining 14,510 rallied the wrong set. Separately, `CreatureInfo::CallForHelp`
  overrides the radius per template (`Creature.cpp:2205`) and was never read: 2,484 spawns carry an
  override, of which 2,038 coincide with the 5.0 default, so **446 assist at the wrong radius**.
- Resolution (2026-08-04): the filter is faction, the function is renamed to upstream's
  `call_assistance`, and the per-template radius override is loaded as an entry-keyed side map (the
  `inhabit_types` pattern — no `.sqlx` churn).
  **Widening the kinship test alone would have been a regression in the other direction**, so
  `CanAssistTo`'s other gates came with it: the `SPAWNING|UNINTERACTIBLE` marker flags through the
  existing `combat_math::can_initiate_attack`, and — the one that matters — `GetMasterGuid()`, so
  only a FREE creature assists. Without that, every player's pet standing nearby would be recruited
  into every mob's rally, which is a far worse bug than the one being fixed.
  Not ported, and named rather than omitted: `IsNoAggroOnSight` has no port predicate yet.
  Pinned by `assistance_recruits_by_faction_and_never_a_pet`, whose caller is deliberately family 0 —
  the case the old code could never rally. Mutation-checked: filtering on family again fails it.
  Workspace 4,145 passing.
  **NOT LIVE-VERIFIED**, and this one changes pull sizes across the whole world: a humanoid camp
  that used to aggro singly now answers as a faction. That is upstream's behaviour, but it is a
  visible difficulty change and wants eyes on a running server before anyone concludes it is wrong.
