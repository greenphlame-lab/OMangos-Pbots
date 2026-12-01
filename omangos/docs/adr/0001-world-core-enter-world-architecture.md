# 1. world-core enter-world architecture

- Status: Accepted
- Date: 2026-06-09

## Context

M3 brings players into the world: `CMSG_PLAYER_LOGIN` → the initial packet sequence →
`SMSG_UPDATE_OBJECT` (the player's own create-block) → movement. This is the first slice of
`crates/world-core`, the cohesive gameplay entity graph, and it forces the project's central
concurrency decision: how entity state is owned and mutated across many concurrent connections and
maps. The decision outlives the code, so it is recorded here.

Constraints from the approved plan and the engineering standards:

- Each map owns its entity state; maps run on a worker pool in parallel **from day one** (the map wall
  is hard early so we never refactor it in later).
- Intra-map update is single-threaded → deterministic, and lets us port cmangos's imperative
  object-method logic almost verbatim.
- **No `Arc<Mutex>`** as a sharing cop-out. Cross-map/global concerns are channel-addressed services.
- The 1.12.1 wire protocol is spoken via `wow_world_messages`; `SMSG_UPDATE_OBJECT` is built with its
  typed `UpdateMask::Player(UpdatePlayer::builder()…)` (named field setters; the crate owns the
  field-mask bits and serialization — no hand-rolled offsets).

## Decision

**Actor-per-map (map-owned state + channels).**

- Each map instance is owned by exactly one task and holds its entities (`Player`, later creatures)
  with plain `&mut` access — single-threaded within a map, so no locks and deterministic ordering.
  Maps are independent tasks on the multi-threaded tokio runtime → parallelism is free, and a
  single-worker degenerate case is just one map task (so the shape scales without a rewrite).
- A **connection task** owns its socket and `HeaderCrypto` and runs a `select!` over *(a)* inbound
  socket packets → decode → route to the owning map's `mpsc` inbox, and *(b)* an outbound
  `mpsc<ServerMessage>` → encrypt + write. The map never touches sockets; it sends typed messages to
  session channels. Character-select stays inline request/response (it predates any map); the outbound
  channel activates at enter-world.
- A **world registry** spawns/owns map tasks and routes a login to the correct map instance. Global
  services (chat, who, world tick) are added later as their own channel-addressed actors.
- **Grid/visibility:** a grid/cell spatial partition is built now (not deferred), so visibility and
  later creature/AI density have their home from the start.
- **Player base stats** (health/powers/stats for the create-block) are sourced from the imported
  `player_classlevelstats` / `player_levelstats` content tables.

Rejected alternatives: `Arc<RwLock<World>>` / `Arc<Mutex<Map>>` (the forbidden lock-sharing
anti-pattern — locks across `.await`, contention, loses determinism); a single global world task (no
per-map parallelism — but note it is Approach A with one worker, so Approach A subsumes it).

## Consequences

- No locks on the hot path; per-map determinism; cmangos object methods port directly.
- Cost: message-passing boilerplate (`MapCommand` / `ServerMessage` enums) and careful ownership of
  "who holds the player" (the map owns the entity; the session owns the socket + a sender to it).
- Cancellation-safety: a dropped connection sends a disconnect command (or the map observes a closed
  channel) and removes + persists the player; no orphaned entities.
- Delivered as one large but tree-green commit covering: the connection-task refactor, login + the
  initial packet sequence, map + grid + the self `SMSG_UPDATE_OBJECT`, movement, and logout
  persistence. Visibility of other players, creatures/spawns, combat, and spells are deferred to M4
  (absent, not stubbed).
- Verification: golden/e2e packet assertions in CI plus a real 1.12.1 client smoke test (the client
  must actually render the player and accept movement).
