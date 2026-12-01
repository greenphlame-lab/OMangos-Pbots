---
description: Triage new upstream CMaNGOS commits against the UPSTREAM_SYNC.md ledger (read-only; never moves the oracle checkout)
---

Check what upstream owes us. Usage: /upstream-check [subsystem filter]

# Step 0 — Context and safety
- Parse docs/porting/UPSTREAM_SYNC.md: the per-subsystem ledger (Upstream
  source paths, Synced-to SHA, Status) and resolve CPP_ROOT (and the db
  checkout for `database/` rows) from MAPPING.md's "Upstream sources".
- NEVER check out, pull, merge, or reset in CPP_ROOT. The oracle's HEAD
  must remain at the sweep baseline. Only:
    git -C CPP_ROOT fetch --all --quiet
  and read-only log/diff against the remote ref (call it UPSTREAM_TIP,
  e.g. origin/master — confirm the branch from the remote's HEAD).
- Record UPSTREAM_TIP's SHA and date in the triage report header.

# Step 1 — Per-subsystem delta
For each ledger row (filtered by $ARGUMENTS if given):
- Skip Status `n/a` rows UNLESS the diff touches hook call sites we
  recreate (LuaEngine call sites); then note it as "hook surface moved".
- For `not started` rows: just count commits since the row's Synced-to
  (or project baseline if blank) and list them — per the ledger's rule
  these are folded in when the subsystem is first ported. No analysis.
- For `ported` / `partial` rows:
    git -C CPP_ROOT log --oneline <Synced-to>..UPSTREAM_TIP -- <source paths>
  If empty: the row is current; record "up to date".
  If non-empty, for each commit:
    git -C CPP_ROOT show --stat <sha>          # touched files
    git -C CPP_ROOT show <sha> -- <paths>      # the diff itself
  and classify:
  - PORT: changes behavior in code we have ported (locate the Rust
    counterparts via `rg "upstream:.*<Symbol>" crates/ bin/` and the
    MAPPING.md table; list them next to the commit)
  - DEFERRED-LAND: changes only symbols our ledger lists under
    "Missing — owners" — note it on the owning task so the change is
    included when that work lands; nothing to port now
  - OUT-OF-SCOPE: only touches Do-NOT-port areas, comments, formatting,
    build files, or expansions we don't track
  - DATA: classic-db rows — flag for `bin/dbtool import` refresh instead
- For large diffs (>~400 changed lines in ported code), dispatch a
  read-only parity-verifier subagent per commit to read the diff and the
  mapped Rust and assess impact; otherwise do it inline.

# Step 2 — Report
Write reports/parity/UPSTREAM_TRIAGE.md:
```markdown
---
upstream_tip: <sha> (<date>)
checked: <ISO date>
---
# Owed work (PORT)
| Subsystem | Commits | Symbols changed | Rust counterparts | Risk |
# Deferred-land notes (attach to owning tasks)
# Data refreshes (classic-db)
# Out of scope
# Up to date
<subsystems with no delta>
```
Summarize for me: how many commits owed per subsystem, the highest-risk
items (combat math, wire layouts, movement flags first), and the
suggested order.

# Step 3 — Handoff (do not do these yourself)
- Porting owed commits is /port-upstream's job, which also bumps the
  row's Synced-to SHA per the ledger's "Bumping" section.
- After a bump, /parity-sweep automatically re-queues that subsystem's
  units as STALE (report baseline != ledger Synced-to) and re-verifies
  the carried changes on the next batch.
- If subsystems end up at different Synced-to SHAs, tell me to create
  per-baseline worktrees (git -C CPP_ROOT worktree add) so sweeps always
  audit against the exact SHA a row claims.
