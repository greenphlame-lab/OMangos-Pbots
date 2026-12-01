---
description: Dispatch parity-fixer subagents from verifier reports with write isolation
---

Fix divergences found by /parity-sweep. Usage: /parity-fix [report paths or area]

1. Read reports/parity/INDEX.md and every DIVERGENT or MISSING report
   ($ARGUMENTS narrows). Skip reports whose `baseline` no longer matches
   the area's baseline in docs/porting/UPSTREAM_SYNC.md — mark them STALE
   in STATUS.md; they go back through /port-upstream and a fresh sweep.
   Cross-check findings against the unit's UPSTREAM_SYNC.md partial-port
   note and M4I_AUDIT.md: anything listed as intentional or under
   "Missing — owners" becomes ACKNOWLEDGED/DEFERRED, not fixed — deferred
   work belongs to its named task, not to this fixer.

2. Plan write isolation BEFORE dispatching:
   - For each report, list the Rust files its fixes touch (from the
     findings' Rust references; for MISSING items, the target module per
     MAPPING.md's subsystem table).
   - Batch reports so no two fixers in a batch overlap on any file.
   - Shared files are NEVER in a fixer's ALLOWED_FILES: mod.rs, lib.rs,
     Cargo.toml/Cargo.lock, anything in crates/shared, wit/, and
     docs/porting/*. Fixers request such edits; you apply them yourself,
     serially, between batches.

3. Per batch: dispatch parity-fixer subagents (max 4 parallel), each with
   exactly one REPORT, ALLOWED_FILES, CPP_ROOT, TEST_CMD. Wait for the
   batch, apply requested shared-file changes serially, run
   `cargo check --workspace`, then start the next batch.

4. Afterwards: run the full workspace test suite, update INDEX.md and
   STATUS.md, and summarize with `git diff --stat`. If fixes revealed
   MAPPING.md / M4I_AUDIT.md / UPSTREAM_SYNC.md are out of date, list the
   needed doc edits for me — do not edit the porting docs yourself.
   Commit nothing.
