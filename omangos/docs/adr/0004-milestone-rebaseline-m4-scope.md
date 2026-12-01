# ADR 0004 — Milestone re-baseline: the plan's numbering is canonical

- Status: accepted
- Date: 2026-06-10

## Context

The approved project plan defines the roadmap as: Phase 0 (foundation), M1 (realmd), M2 (world
handshake + characters), M3 (enter world + movement), **M4 (leveling-playable starter zones — the
first integration checkpoint)**, M5 (WASM mod layer), M6 (ScriptDevAI content), M7+ (full parity).

During development, session-level work was labelled "M4 — visibility & creatures", "M5 — melee
combat / starting outfit", and "M6 — complete characters and combat". Those were all **vertical
slices inside the plan's M4** — but the colliding names made it look like the plan's M5 (WASM) and
M6 (ScriptDevAI) had been reached, and the porting ledger (`docs/porting/UPSTREAM_SYNC.md`) was not
updated past M2, so the project's own instruments no longer reflected reality.

## Decision

1. **The plan's milestone numbering is canonical.** Session work items are named as M4 slices
   (`M4.x — <subsystem>`) until the plan's M4 exit criteria are met. The plan's M5/M6 names are
   reserved for the WASM layer and ScriptDevAI.
2. **The plan-M4 exit criterion is unchanged**: a retail 1.12.1 client can create a character,
   enter a starter zone, kill mobs, **complete a quest**, ding a level, and relog with everything
   persisted — every system on that path fully implemented, no partial handlers.
3. **Remaining plan-M4 work**, in order:
   1. Quests + gameobjects (questgiver gossip, quest log, kill/collect credit, rewards; GO spawns
      and interaction — the playability core).
   2. Threat (`ThreatManager` port) + EventAI runtime (`creature_ai_scripts`).
   3. Chat (`CMSG_MESSAGECHAT` say/yell/whisper/emote).
   4. Armor mitigation (`CalcArmorReducedDamage`) and the other audited combat-fidelity gaps
      (block/facing, dual wield as data demands).
   5. The deferred pathfinding bake-off (`rerecast`+`landmass` vs `namigator-rs`) and vmaps/LoS.
4. **CI is intentionally out of scope for now** (user decision, 2026-06-10): verification is the
   local five-gate discipline plus the e2e suite and real-client smoke tests. The `crates/golden`
   harness is kept for future use; no workflow files are added.
5. `docs/porting/UPSTREAM_SYNC.md` is brought to the truth as of this ADR and **must be bumped in
   the same commit as any future subsystem port**, as `CLAUDE.md` already requires.

## Consequences

- Progress tracking matches the plan again; "where are we?" has one answer: mid-M4.
- The known fidelity simplifications inside shipped M4 slices are recorded in the ledger's
  partial-port notes rather than scattered across session memory.
- The WASM layer and ScriptDevAI remain untouched and unscheduled until M4 exits.
