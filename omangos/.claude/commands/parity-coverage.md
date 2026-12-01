---
description: Map the ENTIRE upstream C++ tree against MAPPING.md + UPSTREAM_SYNC.md and surface unported / untracked areas (gap analysis, not behavioral audit)
---

Answer "what haven't we ported, and what isn't even tracked?" for the
whole upstream codebase. Usage: /parity-coverage [path filter]

This is classification, not behavioral verification — /parity-sweep owns
that. Expect this to complete in one session (a few subagents at most).

# Step 0 — Context
- Resolve CPP_ROOT from MAPPING.md; verify HEAD == UPSTREAM_SYNC.md's "Audit oracle" SHA.
- Load MAPPING.md (subsystem table + Do-NOT-port) and UPSTREAM_SYNC.md
  (ledger rows, Status, partial-port notes incl. "Missing — owners").

# Step 1 — Enumerate the upstream surface
- Walk CPP_ROOT/src (and sql/, dep/ where MAPPING references them):
  list every directory and .cpp/.h file with `wc -l` line counts.
- Match each path against, in order:
  1. a Do-NOT-port row            -> EXCLUDED
  2. a ledger row's Upstream source paths -> that row's Status
  3. a MAPPING.md subsystem row (no ledger row) -> MAPPED-UNTRACKED
  4. nothing                       -> UNTRACKED (the interesting bucket)

# Step 2 — Drill into the gaps
- UNTRACKED paths: dispatch a read-only subagent per area (batch related
  dirs; max 5 concurrent) to skim ONLY the headers and answer: what does
  this area do, is its functionality plausibly (a) replaced by an idiom/
  crate per MAPPING, (b) genuinely absent in Rust (rg for related
  `upstream:` tags and obvious module names first), (c) dead/unused
  upstream code. One paragraph per area, no line-level diffing.
- `partial` ledger rows: per row, list the C++ public symbols in its
  source paths (ctags-style skim or grep for declarations) and bucket:
  implemented (provenance tag exists), deferred (in "Missing — owners"),
  or NEITHER — the neither bucket is the row's untracked surface, sized
  in symbols and lines. Do not verify behavior here.
- `not started` rows: just size them (files, lines, owed commits since
  baseline per /upstream-check if its report exists).

# Step 3 — Report
Write reports/parity/COVERAGE.md:
```markdown
---
baseline: <sha>  generated: <ISO date>
---
# Headline numbers
ported/partial/not-started/excluded/untracked: lines and % of tree

# UNTRACKED areas (not in any doc — propose: port, defer, or Do-NOT-port)
| Path | Lines | What it is | Suggested disposition |

# Partial rows: untracked surface
| Subsystem | Symbols neither implemented nor deferred | Est. lines |

# Not-started rows, sized
| Subsystem | Files | Lines | Owed upstream commits |

# Proposed doc edits
Rows/notes to add to MAPPING.md or UPSTREAM_SYNC.md (for human review —
never edit the porting docs directly).
```
Summarize the headline numbers and the top UNTRACKED surprises for me.

# Relationship to the other commands
- /parity-coverage: what exists upstream vs what we track (this command)
- /parity-sweep: is what we ported behaviorally faithful
- /upstream-check: what new upstream commits do we owe
A finding here usually becomes either a new ledger row (you edit the
docs), a named deferral, or a Do-NOT-port entry — after which sweeps and
checks account for it automatically.
