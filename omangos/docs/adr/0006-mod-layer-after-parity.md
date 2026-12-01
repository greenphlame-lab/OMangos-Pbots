# ADR 0006 — The WASM mod layer comes after full parity

- Status: accepted
- Date: 2026-06-12

## Context

The approved plan ordered the remaining milestones as M5 (WASM mod layer), M6 (native
ScriptDevAI content), M7+ (full parity). With M4 complete and client-verified, the owner
re-ordered: the mod layer ("plugins") is an extension surface, and extension surfaces cut
into whatever hook points exist when they are built. Building it before the server reaches
full parity means designing the ABI against a moving target — every subsequent parity
slice (groups, instances, battlegrounds, mail/auction/trade) would either be constrained
by the frozen hook ABI or force ABI revisions.

This also matches the plan's own integration philosophy ("integration points are
introduced by refactoring the then-existing code when each item is actually built") and
the PlayerBots precedent (integrated only once the server is stable).

## Decision

The remaining milestone order is:

1. **M5 (was M6) — native content**: port the 196 ScriptDevAI scripts into
   `crates/content`.
2. **M6 (was M7+) — full parity**: groups/guilds/mail/auction/trade, instances,
   battlegrounds, full professions, weather, events — complete coverage of all 829
   vanilla opcodes, plus the ledgered M4-tail debts.
3. **M7 (was M5) — WASM mod layer**: `wit/` ABI, `crates/wasm-host`, hook call sites,
   sample mod — designed against the finished, stable gameplay core. The design itself is
   recorded ahead of time in ADR 0007 and [`docs/design/plugins.md`](../design/plugins.md).

The deferred-by-design items (REST/gRPC admin surface, Leptos UI, PlayerBots, AHBot,
Anticheat) stay after the mod layer, unchanged.

## Consequences

- The next slice after M4 is native content (ScriptDevAI), then the parity tail.
- No `wit/` or `wasm-host` scaffolding exists until the mod-layer milestone starts
  (consistent with the no-placeholder rule).
- Hook-point design decisions encountered during parity work are recorded as they arise
  (in the ledger or ADRs) but not implemented speculatively.
