# Hand-off: fresh granular /parity-coverage re-baseline (fleet)

You are continuing a CMaNGOS-classic → Rust port (OMaNGOS) at `.`,
branch `main`. Two large efforts just completed (all green, all on local `main`, **unpushed**):
1. **No-deferral build-out** of the symbol-level coverage gaps #1–#66 (B1–B9) — all built or genuine data-blocks.
2. **Full vmangos cross-check, options (a)+(b)** — every clearly-vanilla, data-present content script + per-class
   spell mechanic that vmangos has but cmangos lacked/inert is now ported.

The complete record is in `reports/parity/COVERAGE_GRANULAR.md` (read its "BUILD-OUT COMPLETE", "VMANGOS
CROSS-CHECK", and "OPTION (b) COMPLETE" sections). Tree is fully green: `cargo fmt --check`, `taplo fmt
--check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo nextest run --workspace` (~2583
pass), `cargo test --workspace --doc`, `typos`, `ast-grep scan`.

## Mission
Run a **fresh granular coverage pass as a fleet**, re-baselined to the CURRENT `git HEAD` (the old baseline
`2137d99` is stale after ~80+ commits). Goal = find any **remaining or newly-introduced untracked surface**,
then build out genuine gaps with **ZERO deferrals**. This is gap *classification* (presence), not behavioural
correctness — see "What this pass is NOT" below.

## THE ONE RULE (verbatim, in every agent prompt)
**Needing a subsystem / hook / verb / Entity-variant / new wire path / new loader is NOT a reason to defer —
BUILD it, then port the behaviour.** The only acceptable non-implementation is data that genuinely does not
exist in 1.12 (verified absent from our DB AND cmangos classic-db AND vmangos's repo SQL). Faithful = all the
behaviour, idiomatic Rust (owned state, enums over bools, no `Arc<Mutex>` cop-outs), not literal C++.

## Oracles
- **cmangos-classic (primary):** `../mangos-classic/src` — NOTE this
  checkout is MODDED (Eluna + SoloCraft baked into Map.cpp/World.cpp); ignore SoloCraft. Its DB source:
  `../classic-db`.
- **vmangos-core (secondary, script-complete vanilla):** `../vmangos-core` (src + sql).
  When cmangos is inert/missing for a vanilla behaviour, vmangos often has it. **Before calling anything a
  data-block, check vmangos's DB/source too** — but note vmangos's *full* spawn/waypoint data lives in its
  base world-dump, NOT its repo `sql/` migrations, so some paths are only in cmangos's DB or neither.
- **Our DB (always up):** `postgres://mangos:mangos@127.0.0.1:5432/mangos`, schema `vanilla` (world content,
  transpiled from cmangos classic-db) + `realm`/`support` (shared). Use `psql ... -X` (a `.psqlrc` interferes
  without `-X`). DB occasionally blips for a few seconds — retry, don't infer "absent".

## Method (per subsystem)
Fan out **read-only audit agents** partitioned by C++ subsystem/dir (entities, spells/auras, AI/EventAI,
maps/movement/combat, globals/server/world, social/economy, ScriptDevAI scripts by continent). Each: enumerate
behavioural C++ symbols → search the Rust tree (`upstream:` tags + ported fn/script names) + the sweep reports
+ `COVERAGE_GRANULAR.md` → bucket ACCOUNTED / GAP, citing evidence. Report only GAPs, sized, with a disposition
(PORT / DATA-BLOCK-with-query / IDIOM-REPLACED / ALREADY-COVERED). Then synthesize, dedup, and build genuine
PORT gaps with no-deferral porting agents.

## KNOWN data-blocks / already-decided — DO NOT re-flag as new
- yehkinya (8579) flight-escort path; arkonarin (11016/11018) ~106-wp escort path — both absent from our DB +
  cmangos classic-db + vmangos repo sql. Gizelton caravan IS ported (in-code). Kwee gift-vote *winner*
  game-events 110–115 (absent from `vanilla.game_event`; tally+determination ported).
- DBScript cmds 30/49/50/55, spell effects 106/107, FoW STATS, go_bubbly_fissure/ectoplasmic_distiller_trap,
  Toshley's/Area52 transporters, STV Fever waves (no stringid col) — all verified absent / TBC.
- vmangos customs already vetted-and-skipped: Twilight Corrupter combat threat-mechanic, EPL caravan
  (Didier/mule, Nostalrius+TBC), the vmangos Foulweald mound, Mana Tide dither, Hammer-of-Wrath crit override,
  Sweeping Strikes shapeshift, Blood Fury (1.12-excluded), JoL T3 28775 (TBC).

## What this pass is NOT (be honest about it in the final report)
Coverage classifies *presence*, not *correctness*. The biggest open risks after the build-out are (1)
**behavioural faithfulness** of the ~80 commits of new code → that's a `/parity-sweep` job, and (2) **none of
the new content/spells has been validated against a live client** (the content unit tests assert
constructors/constants because `ScriptCtx` needs a live map). Where a finding needs behavioural verification
rather than porting, say so and route it to a sweep / live-validation, don't pretend coverage settles it.

## Fleet playbook (learned the hard way — put the relevant bits in every agent prompt)
- **Worktree base is STALE.** `isolation:'worktree'` agents branch from `origin/main`, which is BEHIND local
  `main` (work is unpushed). Every agent prompt MUST start with `git merge --ff-only main`, then VERIFY the
  base has recent work (grep a known recent symbol) and return `base_ok` — STOP if false.
- **The USER commits to `main` concurrently while the fleet runs**, and occasionally lands commits that break
  the `-D warnings` gate (e.g. a build-script `println!`, a `too_many_lines`, a `doc_markdown`, a `.typos.toml`
  realignment). So: before integrating, `git rev-parse HEAD`; integrate via `git cherry-pick <agent-commit>`
  onto current HEAD (NOT ff-only assumptions); fix any user-introduced lint breakage forward with a scoped
  `#[allow(...)]` / backticks; keep the gate green.
- **world.rs (~75k lines) is the universal bottleneck** → cohesive engine work that converges on
  `world.rs`/`scripts.rs` = ONE focused single-agent round (parallel world.rs edits conflict). **Content
  (`crates/content`) fans out cleanly** — many agents, one per file/zone; the only shared file is
  `crates/content/src/lib.rs` (additive registry — resolve cherry-pick conflicts by keeping both sides).
- **Per-spell class mechanics live in `crates/content/src/spells/*.rs` as SpellScript/AuraScript (bound by
  spell id); only reusable PRIMITIVES go in `crates/world-core`.** Don't put per-spell logic in world-core
  (an agent correctly refused that once). Proc/aura special-cases (Ignite-style) legitimately live in the
  engine proc handler; per-spell check-cast/on-cast/on-effect logic is content.
- After each integration run the FULL gate (fmt/taplo/clippy -D warnings/nextest/typos/ast-grep; `cargo sqlx
  prepare` if a `query!` changed — DB is up). Commit per coherent piece with `upstream:` provenance + the
  `Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>` / `Claude-Session:` trailers. Prune the worktree
  ONLY after the gate passes. clippy.toml BANS `.unwrap()`/`println!`/`eprintln!` (use `.expect()`/`tracing`).
  Never edit an applied migration — add a new numbered one.

## Load these memories first
`granular-coverage-sweep` (the full history of both efforts + the fleet learnings), `no-deferrals-full-port`,
`faithful-means-functional-not-literal`, `vmangos-script-reference`, `content-porting-playbook`,
`postgres-dev-connection`, `sqlx-compile-time-queries`, `never-edit-applied-sqlx-migrations`.

## First moves
1. `git log --oneline -60`; read `reports/parity/COVERAGE_GRANULAR.md` end-to-end; confirm the tree is green.
2. Fan out the read-only audit agents (re-baselined to current HEAD). Synthesize their GAP lists; dedup against
   the KNOWN data-blocks above.
3. Build genuine PORT gaps with no-deferral fleet agents (engine serialized, content fanned out). Integrate,
   gate, commit, repeat until the new sweep section has zero un-built gaps. Append a new dated batch section to
   `COVERAGE_GRANULAR.md` and update `docs/porting/{UPSTREAM_SYNC,MAPPING}.md` for any ledger drift.
4. In the final report, separate "ported" from "needs behavioural sweep / live validation" — be honest that
   coverage ≠ correctness.
