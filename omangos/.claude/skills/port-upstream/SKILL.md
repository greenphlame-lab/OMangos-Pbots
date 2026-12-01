---
name: port-upstream
description: Port an upstream CMaNGOS C++ change (commit, range, or PR) forward into the OMaNGOS Rust project. Use when carrying community changes from the reference C++ server into the Rust port, syncing a subsystem to a newer upstream commit, or when the user says "port upstream", "sync from cmangos", or names an upstream commit/PR to bring over.
---

# Port an upstream CMaNGOS change into OMaNGOS

You are carrying a change from the C++ reference server forward into the Rust port. The goal is a
**faithful, idiomatic** translation that keeps observable behaviour identical, with **no placeholders**
and the five canonical checks green. Read [`docs/porting/MAPPING.md`](../../../docs/porting/MAPPING.md)
and [`docs/porting/UPSTREAM_SYNC.md`](../../../docs/porting/UPSTREAM_SYNC.md) before starting.

`$ARGUMENTS` is the upstream reference to port: a commit SHA, a `A..B` range, a PR number, or empty
(meaning: port everything new since the ledger baseline for the subsystems the user names).

Reference core checkout: `../mangos-classic`
Reference classic-db checkout: `../classic-db`

## Procedure

1. **Resolve the change set.** In the relevant upstream checkout:
   - Commit/range: `git -C <checkout> show <ref>` / `git -C <checkout> log --stat <A>..<B>`.
   - PR: fetch it (`gh pr diff <n>` against the upstream remote) or ask for the merge SHA.
   - Empty: for each subsystem the user names, use its `Synced-to` SHA from `UPSTREAM_SYNC.md` as `A`
     and the checkout HEAD as `B`.
   List the touched C++ files and the specific symbols (functions/structs/enums) changed.

2. **Classify each touched file** against `MAPPING.md`:
   - **Mapped + ported** → carry the change (step 3).
   - **Mapped but `not started`** → do *not* scaffold it. Record the commit as pending for that
     subsystem in `UPSTREAM_SYNC.md` so it's folded in when the subsystem is first ported. Skip.
   - **"Do NOT port"** (LuaEngine, PlayerBot, SOAP/RA, extractors) → ignore for the server; if it is a
     `database/` (classic-db) change, note whether `dbtool import`/schema is affected instead.

3. **Locate the Rust counterpart.** For each changed symbol, find it via provenance tags:
   `rg "upstream:.*<CppPath-or-Symbol>" crates/ bin/`. Cross-check with the `MAPPING.md` table. If a
   symbol has no tag yet but its file is ported, find it by name/structure and *add* the provenance tag
   as part of this change.

4. **Translate.** Apply the C++ change to the Rust code following the idioms in `MAPPING.md`
   ("Recurring translation idioms") and the workspace Rust standards. Preserve behaviour exactly
   (this is a faithful port). Do **not** introduce `todo!()`, stubs, or partial handlers — if the change
   can't be fully carried, stop and surface why. Update the provenance tag if the C++ symbol moved.

5. **Test.** Add/adjust unit tests for the changed behaviour. If the change affects protocol output,
   refresh or add a golden packet-capture fixture from the C++ server and assert parity. Run the five
   canonical checks:
   ```
   cargo fmt --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo check --workspace
   cargo nextest run --workspace
   cargo test --workspace --doc
   ```

6. **Update the ledger.** In `UPSTREAM_SYNC.md`, set each carried subsystem's `Synced-to` to the
   upstream SHA you ported through (`partial` + a note if only some symbols were carried).

7. **Summarize.** Report: upstream ref(s) ported, C++ symbols → Rust locations touched, tests added,
   ledger rows bumped, and anything deliberately skipped (with the reason and where it was recorded).

## Guardrails

- One upstream change may touch several subsystems at different sync states — handle each per step 2.
- Never mark a subsystem synced past a commit whose changes you did not fully carry.
- A change that only adds content data (classic-db) is handled by `dbtool import`, not by editing
  `world-core`; a change to `sql/base/*.sql` structure means re-running `dbtool schema`.
- If the upstream change reveals the Rust side is missing prerequisite code (a `not started` dependency),
  do not stub it — report the gap and let the user sequence it.
