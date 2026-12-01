# 3. Waypoint creature movement via a cyclic spline

- Status: Accepted
- Date: 2026-06-09

## Context

M4.2 spawns creatures statically. The next movement slice makes patrolling creatures (those with a
`creature_movement` waypoint path) visibly walk their routes. Free movement (random wander, combat
chase) needs the deferred navmesh/pathfinding stack, but **waypoint paths are authored data** (explicit
points with their own Z), so they need no pathfinding — only the creature-movement wire packet
(`SMSG_MONSTER_MOVE`, the spline packet) and a way to drive it.

Two ways to drive it were considered:
- **Tick-driven generator:** a map tick advances each creature segment-by-segment, sending a
  `SMSG_MONSTER_MOVE` per segment and tracking live server-side position. Matches cmangos; needed
  eventually for random movement and combat.
- **Cyclic spline, sent once:** send one `SMSG_MONSTER_MOVE` describing the whole loop with the
  `CYCLIC` spline flag; the client animates the loop indefinitely. No tick, no per-segment state.

## Decision

**Cyclic spline, sent once.** When a waypoint creature becomes visible to a player, the map sends a
single `SMSG_MONSTER_MOVE` whose `splines` are the creature's full waypoint path and whose
`spline_flags` include `CYCLIC`; the client loops it. The packet is **built once at map-task startup**
(the path is constant) and cloned when sent. No map tick is introduced.

- Waypoints load from `creature_movement` (keyed by spawn guid) at map-task startup, alongside the
  creature spawns.
- The path is walked at the base walk speed (2.5 yd/s); per-creature `speedwalk` is a later refinement.
- Server-side **live position is not tracked** — the creature's authoritative position stays at its
  spawn. This is fine for display; live tracking arrives with combat (which needs range/aggro).

This deliberately defers the tick-driven generator: random movement (the majority of creatures) and
combat chase will introduce the map tick and live position tracking when they land, and will reuse the
same `SMSG_MONSTER_MOVE` builder. Building the tick now (for waypoints alone) would be speculative.

## Consequences

- Smallest correct "creatures patrol" slice: no tick, no per-creature movement state machine, and it
  rides the existing M4.1 visibility broadcast (send the move right after the create-object).
- Server position lag: code that later reasons about a patroller's exact position (combat) must not
  assume the spawn point — it will track live position then.
- Real-client risk: the `CYCLIC` flag's loop behaviour is verified by the user's smoke test (the e2e
  asserts the packet is sent and parses, not that it visually loops). If the client does not loop a
  one-shot cyclic spline as expected, the fallback is the tick-driven segment approach.
- Navmesh/pathfinding remain unbuilt and unblocked by this slice; they are required for random wander
  and combat chase (see `pathfinding-pure-rust-stack` memory — the rerecast+landmass vs namigator
  bake-off is still due).
