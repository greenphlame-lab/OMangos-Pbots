---
description: Resumable batched parity audit of the CMaNGOS -> OMaNGOS port (one batch per run)
---

Run ONE batch of the parity sweep. Usage: /parity-sweep [C++ area, e.g. game/Spells]

# Step 0 — Load porting context (every run)
- docs/porting/MAPPING.md: parse the "Upstream sources" table to resolve
  CPP_ROOT (the classic reference checkout path), the "Subsystem -> Rust
  location" table, the "Recurring translation idioms" list, and the
  "Do NOT port" table.
- docs/porting/UPSTREAM_SYNC.md: parse the per-subsystem ledger table
  (Subsystem, Rust location, Upstream source, Synced-to, Status) AND the
  "Partial-port notes" section. Each subsystem's note is its KNOWN text,
  passed verbatim to its verifiers — the "Missing — owners" lists in
  those notes define what is DEFERRED vs MISSING.
- docs/porting/M4I_AUDIT.md: additional per-row notes for spells/auras;
  merge into KNOWN for those units.
- Verify the oracle: CPP_ROOT must exist AND
  `git -C CPP_ROOT rev-parse HEAD` must equal the SHA in UPSTREAM_SYNC.md's
  "Audit oracle" table (not the per-row Synced-to SHAs, which are
  nominal). If the checkout has moved,
  STOP and tell me — auditing against the wrong oracle revision produces
  confidently wrong reports. (Fetched-but-not-checked-out upstream
  history is fine and expected: /upstream-check fetches remote refs
  without moving HEAD.) (If areas ever diverge to different SHAs,
  use `git -C CPP_ROOT worktree` per baseline rather than moving the
  main checkout.)

# Step 1 — Worklist (ledger: reports/parity/STATUS.md)
- Scope: $ARGUMENTS if given, else iterate UPSTREAM_SYNC.md's ledger.
  Skip rows with Status `n/a` or `not started` entirely. Rows with
  Status `ported` are priority targets (their completeness claim is
  under audit). Rows with Status `partial` are audited against the
  implemented surface their note describes.
- Within the scoped subsystem, enumerate the C++ files named in its
  "Upstream source" column (expanding globs under CPP_ROOT/src/<area>).
  For `partial` rows, prefer slicing by the symbols the note says are
  implemented rather than sweeping whole files of deferred material.
  A work unit is one C++ file; files over ~1500 lines are split into
  symbol-group slices (e.g. Spell.cpp by handler families). List the
  symbols per slice in STATUS.md.
- STATUS.md format, one line per unit:
  `unit | area | baseline | status | report`
- A unit is pending if: no report; or report baseline != the area's
  current baseline in UPSTREAM_SYNC.md; or status DIVERGENT/MISSING
  without a FIXED resolution.
- If a unit's baseline drifted, mark it `STALE -> /port-upstream` in
  STATUS.md rather than dispatching a verifier: porting forward upstream
  changes is the /port-upstream skill's job; we audit what's ported.

# Step 2 — Dispatch one batch
- Take the next 15 pending units, prioritized: areas M4I_AUDIT.md flags
  as risky first; within an area, combat/spell math and crates/wire
  layouts before peripherals.
- Dispatch parity-verifier subagents, max 5 concurrent, one unit each.
  Each prompt includes: AREA, SLICE, CPP_ROOT, RUST_HINT (the ledger's
  Rust-location column), BASELINE (the row's Synced-to SHA),
  LEDGER_STATUS (ported|partial), KNOWN (the row's verbatim partial-port
  note + M4I_AUDIT extras), REPORT path
  (reports/parity/<area>__<file>[__<slice>].md), TEST_CMD if known
  (golden byte tests for wire units; scoped cargo test otherwise).
- Verifiers are read-only and write distinct reports; no write conflicts
  are possible in this phase.

# Step 3 — Record and stop
- Update STATUS.md and reports/parity/INDEX.md (sections: MISSING,
  DIVERGENT by severity, UNTESTABLE, PARITY, STALE).
- Collect every report's "Ledger & tag discrepancies" section into
  reports/parity/LEDGER_DRIFT.md — these are proposed edits to
  UPSTREAM_SYNC.md / MAPPING.md / provenance tags for human review;
  never edit the porting docs directly.
- Summarize: batch verdicts, running totals, estimated batches left,
  and which reports are ready for /parity-fix.
- STOP after one batch. Resume by re-invoking /parity-sweep (manually,
  or `/loop 30m /parity-sweep <area>` to grind a subsystem overnight).
