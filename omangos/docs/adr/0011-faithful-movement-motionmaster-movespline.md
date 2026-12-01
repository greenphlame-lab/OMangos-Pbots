# ADR 0011 — Faithful server movement: MotionMaster + MoveSpline

- Status: Accepted (2026-06-26)
- Supersedes for movement: the bespoke `BotMove` bot-locomotion shim and the
  `creature_move_point` server-snap (both kept until the staged migration retires them).
- Related: ADR 0003 (waypoint cyclic spline), ADR 0005 (namigator pathfinding).

## Context

The OMaNGOS playerbots read as **buggier and glitchier in their movement** than the original
CMaNGOS C++ playerbots ("PlayerBots"). The capability-parity pass (`reports/parity/PLAYERBOT_COVERAGE.md`)
classified bot *behaviours* as faithfully present, but that is a presence check — it says nothing
about locomotion *quality*. The maintainer's directive: **how the bots move should be faithful to
the original; the decision layer (the new BDI/GOAP/BT) stays new.** The glitch is in the
**locomotion layer**, not the brain.

### Root cause (verified in code)

PlayerBots bots are smooth because they *are* CMaNGOS — they ride its `MotionMaster` + `MoveSpline` with
the continuous `TargetedMovementGenerator` (Chase/Follow). OMaNGOS has **neither**. Instead:

- **Creatures** move via `world.rs::creature_move_point`, which broadcasts a path packet but
  **snaps the server position to the destination** (acceptable for a stand-and-fight mob).
- **Bots** cannot use that — their own AI reads their position every tick, so snapping made them
  teleport dest-to-dest (the speedhack noted at `world.rs:23078`). They got a **bespoke `BotMove`
  shim** (`start_bot_move`/`advance_bot_moves`, `world.rs:34251`): compute a navmesh path, broadcast
  one `SMSG_MONSTER_MOVE`, advance the server position along it each 500 ms map tick.

The shim glitches because:

1. **Restart-on-drift.** `start_bot_move` dedups a re-issue only within **2 yards** of the in-flight
   destination (`DEDUP_SQ`). For a *moving* anchor — following a walking master, chasing/fleeing a
   moving target — the destination shifts past 2 yd constantly, so the bot **re-runs a full navmesh
   path and re-broadcasts a whole new spline every time**: a visible hitch + heading jitter per
   restart. PlayerBots' `TargetedMovementGenerator` instead re-evaluates at most every **250 ms**
   (`i_recheckDistance`) and re-issues only when `RequiresNewPosition` says the target left the
   offset band — and `FollowMovementGenerator` trails at a fixed offset without rebuilding.
2. **Coarse advance.** The server steps the bot only on the 500 ms tick while the client interpolates
   the broadcast spline; mismatch + frequent re-broadcasts read as stutter / rubber-band.
3. **Broadcast-once + visibility-cell-gated re-send** (`world.rs:34365`) lets a standing observer see
   a snap on the cell-cross re-sync.

There is **no `MoveSpline` interpolation engine anywhere in `world-core`** (only the `create_run_path`
broadcast helper in `update.rs`, and the wire-level `SMSG_MONSTER_MOVE` builder in `crates/wire`).

## Decision

Port the **faithful CMaNGOS movement framework** as a shared `world-core` subsystem and route **both
creatures and bots** through it, replacing `BotMove` *and* `creature_move_point`'s snap:

1. **`MoveSpline` core** — a Rust port of `Movement/spline.{h,cpp}` + `MoveSpline.{h,cpp}` +
   `MoveSplineFlag.h`: the server-side spline state (control points, mode linear/Catmull-Rom, length
   table, time cursor, flags) with `update(ms) -> (position, orientation)`. The authoritative server
   position and the client both interpolate the *same* spline, so they cannot diverge. The wire
   packet already exists (`crates/wire` `SMSG_MONSTER_MOVE`, `monster_move_*`); `MoveSplineInit`
   becomes a thin builder over it.
2. **`MotionMaster`** — a per-unit generator stack (idle at the bottom; the active generator on top),
   ticked by the map.
3. **Movement generators** — port `MovementGenerator` (base) + `PointMovementGenerator` +
   `TargetedMovementGenerator` (`Chase` with backpedal/fan-out — the existing `world.rs::chase`
   math folds in here — and `Follow`) + `FleeingMovementGenerator` + `ConfusedMovementGenerator` +
   `HomeMovementGenerator`. The `RequiresNewPosition` / `i_recheckDistance` recalc throttle is the
   load-bearing fidelity detail.
4. **Seam** — the bot World-seam verbs (`move_to`, `follow`, `bot_move_avoiding_mobs`, `stop_moving`)
   and the creature movement verbs both call into `MotionMaster`. The bot AI (BT/BDI/GOAP) is
   **untouched** — it keeps calling `move_to`/`follow`; only what those *do* underneath changes.

### Alternatives rejected

- **Bot-scoped behaviour-faithful shim** (continuous trailing + finer advance, no full port): smaller,
  but stays a bespoke approximation and leaves creatures on the snap path. The maintainer chose full
  faithfulness.
- **Incremental dedup tuning**: a band-aid, not faithful.

## Staging (each stage keeps the tree green; bot movement improves before the riskier creature swap)

- **S1 — `MoveSpline` core** *(this ADR's first commit)*. New `crates/world-core/src/motion/`
  module: `spline.rs` (linear + Catmull-Rom evaluation, arc-length, `evaluate`/`evaluate_derivative`)
  + `move_spline.rs` (state + `update`) + `flags.rs`. Pure, unit-tested against the C++ math; **not
  yet wired**. Zero behavioural change.
- **S2 — `MotionMaster` + `PointMovementGenerator`**, and route bot `move_to` through it (retire
  `start_bot_move`/`advance_bot_moves`). Behind a default-on `faithful_motion` gate so it can be
  toggled if a regression appears. Bots move-to becomes spline-faithful.
- **S3 — `FollowMovementGenerator`** (continuous offset trailing) → bot follow-master + formations.
  This is the biggest visible win (the constant follow-restart hitch disappears).
- **S4 — `ChaseMovementGenerator`** (fold in the existing `chase` backpedal/fan-out) +
  `FleeingMovementGenerator` → bot combat pursuit + flee. The flee solver
  (`bot_flee_position`) feeds the Fleeing generator instead of a one-shot move.
- **S5 — migrate creatures** off `creature_move_point`'s snap onto the same `MotionMaster`
  (point/chase/follow/waypoint/home), unifying all server movement and fixing the creature
  server-snap.
- **S6 — validation**: golden `SMSG_MONSTER_MOVE` packet compare (the spline bytes must match the
  wire builder), plus live-client smoothness check of a following/chasing/fleeing bot.

## Consequences

- **Faithful, unified movement.** Creatures and bots share one battle-tested locomotion path; the
  client and server interpolate the same spline, killing the rubber-band/restart glitches.
- **Cost.** ~2,100 lines of spline core + ~2,000 of generators ported to idiomatic Rust, plus the
  seam migration. Multi-stage; S2–S4 deliver the bot win, S5 is the riskier broad swap.
- **Risk.** Touching the movement core affects every creature at S5 — gated behind `faithful_motion`,
  validated by golden packet compare before the snap path is deleted.
- **The bot brain is unaffected** — the BT/BDI/GOAP decision layer keeps its existing seam calls.
