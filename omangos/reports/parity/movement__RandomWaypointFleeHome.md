---
area: movement
slice: movement__RandomWaypointFleeHome (RandomMovementGenerator/WanderMovementGenerator, WaypointMovementGenerator, FleeingMovementGenerator + PanicMovementGenerator, ConfusedMovementGenerator, HomeMovementGenerator, IdleMovementGenerator, MotionMaster stack)
cpp_root: ../mangos-classic
baseline: 2137d9922e543a2d45e4215be7b2108aab83bd0e
status: FIXED (F1-F6 all resolved; F1-F5 re-verified against the oracle 2026-08-03)
checked: 2026-06-15
---

# Summary
The non-targeted movement generators are present and structurally faithful: wander, cyclic
waypoint patrols (with per-point dbscript firing), confused-wander, fear-flee with assistance
rally, evade-home, and idle are all implemented as map-task HashMaps rather than a per-unit
MotionMaster stack — an accepted singleton→service idiom, and the confused_wanderers save/restore
correctly models the C++ push/pop around MoveConfused. KNOWN's documented translations (flee as a
single leg, evade as faction/flag restore + fresh reset, waittime pauses ledgered, straight legs
when nav is absent) all hold. The findings are untracked numeric/behavioral mismatches in the
generators' tuning: the wander multi-leg burst (movesMax=3) is collapsed to a pause-after-every-leg;
the confused generator's radius and cadence are both wrong; and flee/run-home move at walk speed
where C++ runs. None are wire-layout or constant-tag-for-packet bugs; all are observable pacing
divergences.

# Findings

## F1: Wander does not burst 1-3 legs before pausing (movesMax=3 collapsed) [severity: major]
- C++: src/game/MotionGenerators/RandomMovementGenerator.cpp:99-117 + RandomMovementGenerator.h:30,166,178
  (`WanderMovementGenerator` constructs `AbstractRandomMovementGenerator(..., 3000, 10000, 3)` —
  `i_nextMoveDelayMin=3000, i_nextMoveDelayMax=10000, i_nextMoveCountMax=3`). `Update` only resets
  `i_nextMoveTimer` to `urand(3000,10000)` once `i_nextMoveCount` decays to 1; while count > 1 it
  re-launches the next leg with the timer still at 0, so a wanderer walks 1-3 legs back-to-back
  (count re-rolled each cycle via `urand(1,3)`) and only then pauses 3-10s.
- Rust: crates/world-core/src/world.rs:33615-33617 (`start_wander_leg`) and 13119-13135
  (`advance_wander`). Every finished leg schedules `next_move_at = now + travel + rng(WANDER_PAUSE_MS)`
  where `WANDER_PAUSE_MS = 3_000..=10_000` (world.rs:109). There is no move-count state, so the
  creature always pauses 3-10s after **every** leg.
- Difference: a Rust wanderer dawdles (one short hop, then 3-10s idle, repeat). A C++ wanderer
  frequently strings 2-3 hops together with no pause, covering noticeably more ground in bursts.
  Concrete: a creature with `wander_distance=10` averages ~2x the moving time per minute in C++.
- Suggested fix: add a `moves_left: u8` to `Wander` (re-rolled `rng(1..=3)`); in `start_wander_leg`
  only add the `WANDER_PAUSE_MS` pause when `moves_left` reaches 1 (otherwise schedule the next leg
  at `now + travel`), decrementing otherwise.
- Resolution: FIXED — the wander burst exists on both drivers. `crates/world-core/src/world.rs` `advance_wander` decrements `wander.moves_left` and schedules `next_move_at = now + travel_ms` while `moves_left > 1`, only re-rolling `moves_left = rng.random_range(1..=count_max)` and adding a pause on the burst's last leg, with `const WANDER_MOVE_COUNT_MAX: u8 = 3` and `const WANDER_PAUSE_MS: RangeInclusive<u64> = 3_000..=10_000`; `RandomGenerator` (`crates/world-core/src/motion/motion_master.rs`) mirrors it with `moves_left`/`moves_max` and `RandomGenerator::wander() = Self::new(false, 3_000, 10_000, 3)`. Constants re-checked BY NUMBER against the oracle: `WanderMovementGenerator` ctor is `AbstractRandomMovementGenerator(UNIT_STAT_ROAMING, UNIT_STAT_ROAMING_MOVE, 3000, 10000, 3)` (`RandomMovementGenerator.cpp:165-186`) and `AbstractRandomMovementGenerator::Update` only resets `i_nextMoveTimer` to `urand(min,max)` once `i_nextMoveCount` decays to 1 (`:83-116`). Pinned by `calm_wander_strings_burst_legs_back_to_back_without_a_pause`, `calm_wander_pauses_3_to_10s_after_a_lone_first_leg`, `calm_wander_launches_its_first_leg_immediately` (`cargo nextest run -p world-core -E 'test(/calm_wander/)'` green 2026-08-03).

## F2: Confused-wander radius is 4.0, C++ is 2.5 (constant-value mismatch, mis-tagged) [severity: minor]
- C++: src/game/MotionGenerators/RandomMovementGenerator.cpp:151-158 (`ConfusedMovementGenerator`
  ctor sets `i_radius = 2.5f`).
- Rust: crates/world-core/src/world.rs:112 `const CONFUSED_WANDER_RADIUS: f32 = 4.0;` consumed at
  world.rs:29683 when injecting the confused `Wander`.
- Difference: confused creatures roam a 4.0-yard circle instead of 2.5. Also the provenance tag
  (`upstream: MotionMaster::MoveConfused ... small randomized offsets`) points at the wrong
  symbol/file and describes a value that does not exist — the real value is the fixed `i_radius=2.5f`
  in `ConfusedMovementGenerator`'s ctor in RandomMovementGenerator.cpp. (See "Ledger & tag".)
- Suggested fix: set `CONFUSED_WANDER_RADIUS = 2.5` and retag to
  `RandomMovementGenerator.cpp ConfusedMovementGenerator`.
- Resolution: FIXED — both halves. `const CONFUSED_WANDER_RADIUS: f32 = 2.5;` (`crates/world-core/src/world.rs`) is consumed by `self.reachable_point(&origin, CONFUSED_WANDER_RADIUS)` on the confuse path, and the provenance tag was retargeted from the fabricated `MotionMaster::MoveConfused` "small randomized offsets" to the real `ConfusedMovementGenerator` ctor. Value verified BY NUMBER in the oracle: `ConfusedMovementGenerator::ConfusedMovementGenerator(float x, float y, float z)` sets `i_radius = 2.5f` (`RandomMovementGenerator.cpp:151-158`, `i_radius = 2.5f` at `:154`).

## F3: Confused-wander cadence is 3-10s, C++ is 0.5-1.5s [severity: minor]
- C++: src/game/MotionGenerators/RandomMovementGenerator.cpp:152 (`ConfusedMovementGenerator`
  passes `delayMin=500, delayMax=1500`, movesMax default 1).
- Rust: crates/world-core/src/world.rs:29679-29686 injects a `Wander` that is advanced by the same
  `start_wander_leg`, which uses `WANDER_PAUSE_MS = 3_000..=10_000` (world.rs:109,33615).
- Difference: a confused creature in Rust re-picks a destination only every 3-10s (+travel), versus
  the C++ twitchy 0.5-1.5s re-pick — confused mobs visibly barely move. Combined with F2 the confused
  generator does not match C++ on either parameter it owns.
- Suggested fix: give the confused-wander path its own `CONFUSED_PAUSE_MS = 500..=1500` rather than
  reusing the wander range (e.g. carry a per-`Wander` pause range, or branch in `start_wander_leg`
  on a `confused` flag).
- Resolution: FIXED — the confused stagger has its own cadence AND its own burst size. `const CONFUSED_PAUSE_MS: RangeInclusive<u64> = 500..=1_500;` (`crates/world-core/src/world.rs`) is selected in `advance_wander` by `let (count_max, pause_range) = if wander.confused { (1, CONFUSED_PAUSE_MS) } else { (WANDER_MOVE_COUNT_MAX, WANDER_PAUSE_MS) };`, and the generator path is `RandomGenerator::confused() = Self::new(true, 500, 1_500, 1)` (`crates/world-core/src/motion/motion_master.rs`). Verified BY NUMBER: the ctor is `AbstractRandomMovementGenerator(UNIT_STAT_CONFUSED, UNIT_STAT_CONFUSED_MOVE, 500, 1500)` with `movesMax` defaulting to 1 (`RandomMovementGenerator.cpp:151-152` + `RandomMovementGenerator.h:30`). Pinned by `confused_re_picks_a_single_leg_after_each_twitchy_pause` (`cargo nextest run -p world-core -E 'test(/confused_re_picks/)'` green 2026-08-03).

## F4: Fear-flee and evade-home move at walk speed; C++ runs both [severity: minor]
- C++: RandomMovementGenerator.cpp:239 (`FleeingMovementGenerator` ctor `i_walk = false` → run) and
  HomeMovementGenerator.cpp:72 with HomeMovementGenerator.h:35 / MotionMaster.h:137
  (`runHome` defaults to `true`; `init.SetWalk(!runHome)` → run on the normal combat evade).
- Rust: crates/world-core/src/world.rs flee() 23934, flee_in_place() ~29795, evade() 21651 all call
  `update::create_point_move`, whose duration is `travel_ms` at `WALK_SPEED = 2.5`
  (crates/world-core/src/update.rs:2126-2128, 37).
- Difference: a feared creature ambles 20 yards over ~8s (walk), and a creature that loses aggro
  walks home, where the client should see both running (7 yd/s). The spline flags are
  `SplineFlag::new(0)` either way, so the only signal is the duration — which here reads as walking.
- Suggested fix: thread a `walk: bool` (or a speed) into `create_point_move` so flee/flee_in_place
  and the default evade home-return use `RUN_SPEED`; keep wander/patrol on `WALK_SPEED`.
- Resolution: FIXED — both legs run. Evade: `evade_inner` (`crates/world-core/src/world.rs`) broadcasts `update::create_run_move(creature, from, to)` and installs the server cursor as `MoveSpline::init(&controls, EvaluationMode::Linear, update::RUN_SPEED, Facing::Tangent, false)` under a `PointGenerator::launched(.., update::RUN_SPEED, false, ..)`, with `create_run_move` = `point_move_at(.., RUN_SPEED)` (`crates/world-core/src/update/movement.rs`) — matching `HomeMovementGenerator<Creature>::_setTargetLocation`'s `init.SetWalk(!runHome)` with `runHome` defaulting true. Flee: both call sites route through `motion_state::push_flee_motion` to `FleeGenerator`, whose launch is `MotionAction::LaunchTo { speed: flee.run_speed.max(0.1), walk: false, .. }` fed `run_speed = update::RUN_SPEED * self.run_speed_rate(creature)` — matching `FleeingMovementGenerator`'s ctor `i_walk = false` (`RandomMovementGenerator.cpp:234-240`). Flee is now a repicking 0.5-1.5 s leg loop (`FleeGenerator::REPICK_MS_MIN/MAX = 500/1500`, the ctor's `AbstractRandomMovementGenerator(.., 500, 1500)`) rather than one walked 20 yd hop.

## F5: HomeMovementGenerator's >150yd despawn rule is absent [severity: minor]
- C++: HomeMovementGenerator.cpp:52-62 — if `GetDistance(home) > 150*150` and the creature is not in
  a dungeon, it `ForcedDespawn(1)` + `SetRespawnDelay(5)` instead of pathing home.
- Rust: crates/world-core/src/world.rs:21617-21663 (`evade`) unconditionally walks/teleports to
  `leash.home` regardless of how far it was dragged.
- Difference: a creature kited 150+ yards off should vanish and respawn at base in 5s; in Rust it
  glides back the whole distance. Edge case (only reached via long kiting), hence minor.
- Suggested fix: in `evade`, when `horizontal_distance(current, home) > 150.0` and the map is not a
  dungeon, despawn-and-respawn-in-5s instead of issuing the home spline.
- Resolution: FIXED — the despawn rule is in `evade_inner` (`crates/world-core/src/world.rs`): `if !self.map_is_dungeon() && horizontal_distance(&current, &home) > 150.0 { creature.position = home; self.despawn_creature(creature, Instant::now()); return; }`, tagged to `HomeMovementGenerator::_setTargetLocation`. Verified BY NUMBER against the oracle: `owner.GetDistance(pos, DIST_CALC_NONE) > 150.f * 150.f` with `!owner.GetMap()->IsDungeon()` guarding `SetRespawnDelay(5, true)` + `ForcedDespawn(1)` (`HomeMovementGenerator.cpp:52-62`). The battleground half of the guard (the sub-defect this row flagged) was filed and closed as F6 — the predicate is `map_is_dungeon`, not `map_is_instanceable`, today. Two documented imprecisions remain in-code: the respawn honours the creature's normal delay floor rather than the literal `SetRespawnDelay(5)`, and the leash is measured with `horizontal_distance` (2D) where upstream uses the squared 3D `DIST_CALC_NONE`. Pinned by `a_battleground_creature_kited_past_150_yards_still_despawns` and `a_dungeon_creature_kited_past_150_yards_walks_home_instead` (`cargo nextest run -p world-core -E 'test(/kited_past_150/)'` green 2026-08-03).

## F6: the >150yd despawn guard excludes battlegrounds as well as dungeons [severity: minor]
- C++: src/game/MotionGenerators/HomeMovementGenerator.cpp — the despawn rule is skipped only when
  `!IsDungeon()`, so it still applies on a battleground map.
- Rust: crates/world-core/src/world.rs:38320 gates on `!self.map_is_instanceable()`, which is true
  for battlegrounds as well as dungeons, so a battleground creature dragged >150yd from home never
  despawns.
- Difference: creatures pulled far out of position in a battleground persist where vanilla removes
  them.
- Reachability: every battleground creature. The exact analogue already exists — `map_is_dungeon`
  at crates/world-core/src/world.rs:49651, added for the quest credit-distance rule.
- Suggested fix: use `!self.map_is_dungeon()` for this guard.
- Provenance: found during triage of F5, whose own claim (the despawn rule being absent) is now
  correctly FIXED. This is the guard being wider than upstream's, not the rule still missing.
- Resolution: FIXED — the predicate verified by number rather than by name.
  `HomeMovementGenerator<Creature>::_setTargetLocation` uses `!owner.GetMap()->IsDungeon()`, and
  `MapEntry::IsDungeon` (`DBCStructure.h:593`) is `map_type == MAP_INSTANCE || map_type == MAP_RAID`
  — a battleground is `MAP_BATTLEGROUND` and is NOT exempt. `world.rs:40807` changed from
  `!self.map_is_instanceable()` to `!self.map_is_dungeon()`.
  Pinned by `a_battleground_creature_kited_past_150_yards_still_despawns` (seen RED) plus a companion
  test pinning the dungeon exemption, so both arms are covered.
- Harness lesson worth recording: the first version of this test PASSED against unfixed code, because
  `Dbc::empty()` makes every map non-instanceable. It only discriminated once it seeded a real
  `Map.dbc` row. A harness test that cannot fail is worth nothing — check the red.
- Pre-existing and untouched: the port measures the leash with `horizontal_distance` (2-D) where
  upstream uses `DIST_CALC_NONE` (3-D squared).

# Acknowledged divergences
- Fear modeled as a single flee leg with assistance rally (helper joins at flee end) — KNOWN; matches
  world.rs:23858-23937 + 13478-13494. The DoFleeToGetAssistance "run toward nearest friend, else
  straight away from victim" split is faithful (RandomMovementGenerator computes the radius; the
  friend-seeking is the assistance half — both observable behaviors are preserved).
- Evade = clear threat + EVADE event + linking fan-out + full heal + reposition to combat-start
  (`leash.home`, captured at engage in begin_attack world.rs:15655 == C++ GetCombatStartPosition) —
  KNOWN's "faction/flag restore + fresh reset". `GetResetPosition`-style return-to-patrol-point is the
  documented imprecision.
- MotionMaster push/pop as owned service maps (wanderers / patrols / confused_wanderers / combat /
  follow) — accepted singleton→service idiom. confused_wanderers (world.rs:29673-29707) correctly
  saves the prior wander leg and restores it when confusion clears, mirroring the stack push/pop.
- IdleMovementGenerator is a no-op in C++ (Update returns true); Rust simply registers no movement
  for idle creatures — observably identical.
- Straight-leg wander (uniform-in-radius `pick_wander_point`, keeps start z) when nav is absent;
  nav-mesh `random_point_around` with NOPATH→retry-in-500ms when present — KNOWN.

# Deferred (tracked)
- Per-waypoint `creature_movement.waittime` pauses: the column exists in schema
  (0001_initial_schema.sql:347) but `entities::Waypoint` (entities.rs:4153-4162) does not load it and
  the `Patrol` tick (world.rs:16897-16963) never pauses at a node. UPSTREAM_SYNC.md ledger:
  "waittime pauses → exact-pacing consumer" (M4.k1). NOT a finding — explicitly deferred. C++
  reference for when un-deferred: WaypointMovementGenerator.cpp:211-228 (OnArrived uses node.delay).
- Combat-pause for patrol schedules → "movement interpolation" (ledger, M4.k1).
- EventAI seek-assistance call beyond the flee-toward-friend half → "assistance call pending"
  (UPSTREAM_SYNC.md AI row).

# Ledger & tag discrepancies
- crates/world-core/src/world.rs:110-112 — `CONFUSED_WANDER_RADIUS` is tagged
  `upstream: MotionMaster::MoveConfused` with prose "small randomized offsets around the current
  position". The value actually lives in `ConfusedMovementGenerator`'s ctor
  (RandomMovementGenerator.cpp:154, `i_radius = 2.5f`) and is a fixed radius, not per-call random
  offsets. Wrong file/symbol AND the value (4.0) disagrees with the source (2.5). (Doc/tag fix; the
  value mismatch is also F2.)
- UPSTREAM_SYNC.md Movement row (`partial`, synced `2137d99`) does not mention the wander move-count
  burst (F1), confused radius/cadence (F2/F3), or the run-vs-walk speed of flee/evade (F4) as known
  gaps — these are untracked. The >150yd home despawn (F5) is likewise unmentioned.

# Out of scope
None encountered (no Eluna/PlayerBot/anticheat symbols in this slice).

# Coverage
- C++ symbols in slice: AbstractRandomMovementGenerator (Initialize/Finalize/Interrupt/Reset/Update/
  _setLocation), WanderMovementGenerator (ctor x2, Finalize, Interrupt, AddToRandomPauseTime),
  TimedWanderMovementGenerator, ConfusedMovementGenerator, FleeingMovementGenerator (_setLocation),
  PanicMovementGenerator, HomeMovementGenerator<Creature> (Initialize/Reset/_setTargetLocation/
  Update/Finalize), IdleMovementGenerator (+Distract/AssistanceDistract), WaypointMovementGenerator
  (LoadPath/Initialize/InitializeWaypointPath/Finalize/Interrupt/Reset/SwitchToNextNode/OnArrived/
  BuildIntPath/SendNextWayPointPath/Update/Stopped/CanMove/GetResetPosition/AddToWaypointPauseTime/
  SetNextWaypoint), LinearWPMovementGenerator (SwitchToNextNode/GetNodeAfter), MotionMaster
  (Initialize/UpdateMotion/Direct+DelayedClean/Direct+DelayedExpire/MoveIdle/MoveRandomAroundPoint/
  MoveTargetedHome/MoveConfused/MoveFleeing/MoveWaypoint/MoveLinearWP/Mutate/InterruptPanic/
  PauseWaypoints/UnpauseWaypoints/SetNextWaypoint).
  Count ~30 generator/manager methods; all mapped to Rust map-task functions via tags + structural
  match. None MISSING (idle/distract collapse to "no registered movement").
- Delegated (wow_srp/gtker): SMSG_MONSTER_MOVE wire layout for legs goes through create_point_move
  (update.rs); flying/catmull splines are a separate slice. Not re-audited here; no constants in
  this slice route through a KNOWN-wrong typed model. (Movement spline flag/MOVEFLAG constants are
  out of this slice.)
- Tests run: `cargo nextest run -p world-core --no-run` — compiled clean (Finished test profile).
  Relevant existing unit tests: world.rs:35430 confuse_and_fear_set_their_distinct_flag_bits,
  ~35xx wander_points_stay_within_the_radius. No golden test pins the wander move-count or the
  confused cadence (would catch F1/F3 as regressions).
