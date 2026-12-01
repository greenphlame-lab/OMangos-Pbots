# 2. M4 first slice — a populated, shared world (visibility + creatures)

- Status: Accepted
- Date: 2026-06-09

## Context

M3 brought a single player into the world (ADR 0001): a player logs in, spawns, moves, and persists
position, verified against the real 1.12.1 client. M4 is the plan's "leveling-playable starter zones"
integration checkpoint. Its first slice is to make the world **populated and shared** — players see each
other and see creatures, and entities move visibly — which is what the `maps` grid
(`players_near`) was built for. Combat, AI, spells, loot, quests, and XP are later M4 slices.

## Decision

Deliver the first M4 slice as two sequenced, tree-green commits.

**Slice 4.1 — player visibility & movement broadcast (built first).** Pure server-side; no new DB/DBC.
- **Generalize the map to a heterogeneous `Entity` (`Player | Creature`)** indexed in the grid, so
  visibility/broadcast work uniformly. This refactors the M3 `Map` (make-the-change-easy), done as part
  of 4.1 so creatures slot in next.
- The map task computes visibility from `players_near` on the events it already handles: *Enter* sends
  each nearby entity's create-object to the enterer and the enterer's to nearby players; *Move* relays
  the movement to currently-visible players and, on cell change, sends create to newly-visible and
  `SMSG_DESTROY_OBJECT` to no-longer-visible; *Leave* sends `SMSG_DESTROY_OBJECT` to nearby.
- The `update` create-object builder is generalized to build for *other* players (no `set_self()`).
- **Movement is relayed faithfully**: forward the real `MSG_MOVE_*` (the `_Server` variants carrying the
  mover's guid) so remote players animate correctly. This handles the **full move-opcode set** (the M3
  deferral), not just the heartbeat.

**Slice 4.2 — static creature spawns (built second).** Creatures load from the `creature` /
`creature_template` content tables, are placed on their map at task spawn, and become visible via 4.1's
broadcast. A `Creature` entity carries display id (from `creature_template` / `CreatureDisplayInfo`),
level, and faction; the create-object is the Unit block (`UpdateMask::Unit`/`UpdateCreature`).
**Creatures are static this slice** — no AI/EventAI, no creature movement, no combat (later M4 slices).

## Consequences

- Broadcast cost is bounded by grid locality (`players_near`), fine at starter-zone scale.
- The M3 `Map` (Player-only) is refactored to the general `Entity`; the actor model (ADR 0001) is
  unchanged — still one lock-free task per map, channel-routed.
- Remote-movement fidelity and creature rendering need a real-client smoke test to confirm (the e2e
  asserts the create/destroy/relay packet flow with two clients; it cannot judge what *looks* right).
- Still deferred to later M4 slices (absent, not stubbed): creature AI/EventAI and movement, combat and
  threat, spells, loot, quests, XP/leveling, and rage/energy base power.
