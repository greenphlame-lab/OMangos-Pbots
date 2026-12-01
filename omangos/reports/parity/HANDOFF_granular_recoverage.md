# Hand-off — fresh granular parity-COVERAGE re-pass (find what was missed)

Paste this into a FRESH session (`claude` in the repo root) so it runs with a clean context.
First instruction to the fresh agent: **read this file end-to-end, then execute it.**

/ Repo: `.`, branch `main`, current HEAD `2e26ea32` (move with it —
the user's fleet commits concurrently). This is a faithful 1.12.1 CMaNGOS-classic → Rust port; every
ported item carries a `// upstream: classic/src/... [Symbol]` provenance tag.

## Mission

A **granular symbol-level COVERAGE drill** against the *current* HEAD: find behaviourally-meaningful C++
symbols that are **NEITHER provenance-tagged in Rust, NOR covered by a `reports/parity/*.md` sweep
report, NOR named as a deferral** — i.e. genuinely untracked. This is **presence/gap analysis, NOT a
behavioural audit** (the behavioural delta-sweep just ran — see `DELTA_SWEEP_SUMMARY.md`). The goal is
explicitly to **catch what the prior coverage passes MISSED.**

Why re-run when `COVERAGE_GRANULAR.md` declares the surface "closed":
1. ~100+ commits have landed since the original `2137d99` baseline (the granular build-out R1–R16, the
   two vmangos cross-check rounds, this session's 19-fix delta-sweep, and the user's playerbot/world
   fleet) — new code can carry new untracked gaps.
2. The 2026-06-25 re-baseline was itself a fleet; fresh eyes + the **newly-hardened** verifier
   discipline (below) will catch residual over/under-calls the prior pass made.

## Read FIRST (dedup surface — do not re-report known items)

- `reports/parity/COVERAGE_GRANULAR.md` **end-to-end** — the B1–B9 sweep, the vmangos cross-check
  sections, the 2026-06-25 re-baseline, AND the niche-aura round. Every GAP, deferral, idiom-replacement,
  and data-block already logged there is OFF the table.
- `reports/parity/COVERAGE_PROGRESS.md` — the method + the Do-NOT-port skip list.
- `reports/parity/DELTA_SWEEP_SUMMARY.md` — this session's just-fixed divergences + the FLAGGED items
  (SET_UNIT_FIELD persistence, durability-negative, scourge rare-guard, …). Do NOT re-flag these.
- Skim `reports/parity/*.md` (195 reports) so you DEDUP — never re-surface a divergence a report covers.
- `docs/porting/MAPPING.md` (subsystem→Rust map, recurring idioms, Do-NOT-port table) +
  `docs/porting/UPSTREAM_SYNC.md` (the ledger + partial-port notes = the DEFERRED list).

## Method (the documented drill)

Per C++ file: enumerate public/behavioural symbols. For each, search the Rust tree (`rg "upstream:.*<Symbol>"`
+ ported fn names) AND the sweep reports AND `COVERAGE_GRANULAR.md`. Bucket **ACCOUNTED** | **GAP**.
Report only GAPs, sized, each with a disposition: **port / defer (genuine data-block only) / idiom-replaced
/ trivial**. Trivial accessors, operator overloads, and idiom-replaced infra are NOTED as such, not
counted as gaps.

## CRITICAL discipline — the coverage fleet OVER-CLAIMS "missing" (this bit us repeatedly)

A symbol with no `upstream:` tag is **NOT** automatically a gap. Before logging ANY gap, run the
four-gate confirmation from `.claude/agents/parity-verifier.md` (just hardened this session):
1. **Read the actual C++** — what the symbol does, not what its name implies.
2. **Read the actual Rust** — it is very often present one layer down under a different (idiomatic) name,
   inlined into a consumer, or folded into a data-driven path. *Verify in code before believing "missing".*
3. **Confirm reachability** — `psql postgres://mangos:mangos@127.0.0.1:5432/mangos -X` (schema `vanilla`)
   to count rows that exercise it; parse `data/dbc/*.dbc` for caster counts. A symbol no vanilla data
   reaches is a *non-gap* (the `MOD_CRITICAL_THREAT` 183 precedent) — but a path the DB DOES exercise is
   NOT dismissible as "niche/polish" (that's a dodge the user has corrected sharply).
4. **Check exemptions** — Do-NOT-port, documented idiom/architecture seam, delegated parity.

Default to ACCOUNTED. A gap that survives all four gates is real.

## Oracles

- **PRIMARY (modded — ignore SoloCraft + Eluna, both Do-NOT-port):**
  `../mangos-classic/src` (HEAD `2137d99`). Its DB:
  `../classic-db`.
- **Secondary (script-complete vanilla):** `../vmangos-core` — sneak-peek when
  cmangos is incomplete/inert.
- **Our DB (always up):** `psql postgres://mangos:mangos@127.0.0.1:5432/mangos -X`, schema `vanilla`.
- **DBCs:** `data/dbc/` (Spell.dbc WDBC 173 fields: aura 91-93, effect 61-63, miscvalue 106-108,
  trigger 109-111; SkillLineAbility.dbc / Talent.dbc for learnability/reachability).

## Do-NOT-port (skip entirely, never a gap)

LuaEngine, PlayerBot, `modules/` (ahbot + playerbots), Anticheat, AuctionHouseBot, SOAP/RASocket/
CliRunnable, Tools/Language.h table, **SoloCraft** (the reference checkout is a modded CMaNGOS).

## Fleet approach

Fan out **read-only `parity-verifier` agents** (read-only ⇒ fan freely, no `world.rs` serialization),
partitioned by subsystem — reuse the 7-way re-baseline partition: entities / spells+auras / AI+EventAI /
maps+motion+combat / globals+server+handlers / social+economy / ScriptDevAI content. Each enumerates its
slice's symbols, runs the four gates, and writes a structured report. The dispatcher appends a dated
findings section to `COVERAGE_GRANULAR.md`.

For any genuine new gap: **build it** (the project policy is no deferrals except genuine data-blocks —
build the infra and port). Fixes integrate via cherry-pick onto current HEAD; run the FULL gate after
each (`cargo fmt --check`, `taplo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo check --workspace`, `cargo nextest run --workspace`, `cargo test --workspace --doc`, `typos`,
`ast-grep scan`). `clippy.toml` bans `.unwrap()`/`println!`/`eprintln!`. After a `query!` change run
`cargo sqlx prepare --workspace` (with a NON-search-path `DATABASE_URL`, else it spuriously deletes ~22
feature-gated caches — `git checkout -- .sqlx/` to restore) and commit `.sqlx`. Never edit an applied
migration; add a new numbered one. The USER commits to main concurrently — integrate forward, never
touch their branches/worktrees, judge the gate on the main checkout only.

## Honesty

Coverage classifies presence, not correctness. Separate genuine NEW gaps from re-discoveries of
already-logged items. If the pass finds little, say so plainly — "the surface really is closed" is a
valid, valuable outcome, and far better than manufacturing gaps to look productive.

## Load these memories first

`granular-coverage-sweep`, `delta-parity-sweep`, `faithful-means-functional-not-literal`,
`no-deferrals-full-port`, `full-port-no-deferrals-nothing-niche`, `no-polish-label-to-dodge-porting`,
`debug-against-reference-not-theory`, `vmangos-script-reference`, `postgres-dev-connection`,
`never-edit-applied-sqlx-migrations`, `sqlx-compile-time-queries`.
</content>
