# Hand-off: finish the OMaNGOS port — ZERO deferrals

You are continuing a CMaNGOS-classic → Rust port (OMaNGOS) at `.`,
on branch `main`. The prior session completed the spell class-scripts + EventAI + farsight + DynamicObject
subsystems. Your job: **build out every remaining gap the granular coverage sweep found, with NO deferrals.**

## THE ONE RULE (non-negotiable)
**Needing a subsystem / hook / verb / Entity-variant / new wire path / new loader is NOT a reason to
defer — BUILD it, then port the behaviour.** The ONLY acceptable non-implementation is **data that
genuinely does not exist in 1.12 classic-db** (e.g. a TBC-only mechanic, a missing movement path) — and
that must be stated with the precise reason, not used as an escape hatch. Put this rule verbatim in
EVERY agent prompt; agents default to subsystem-deferrals unless explicitly forbidden. (The user has
corrected this many times — treat any "deferred because it needs X subsystem" as a bug to fix.)

Faithful = **all the behaviour**, not a literal C++ transcription. Prefer idiomatic Rust (owned
services/maps, no `Arc<Mutex>` cop-outs, enums over bools, declarative over manual register/unregister).
The `// upstream:` tag records behavioural origin, not a transcription contract.

## Facts
- Repo: `.` (branch `main`). **Do all integration in the MAIN checkout
  on `main`** (the prior session consolidated everything there).
- C++ reference: `../mangos-classic/src` — **NOTE this checkout is
  MODDED** (Eluna + SoloCraft baked into Map.cpp/World.cpp); ignore SoloCraft. For pure-vanilla truth
  diff against a clean `cmangos/mangos-classic`.
- Postgres is always up: `postgres://mangos:mangos@127.0.0.1:5432/mangos` (schemas `vanilla`/`realm`).
- sqlx uses a committed `.sqlx` offline cache. After changing any `query!`, run
  `DATABASE_URL=postgres://mangos:mangos@127.0.0.1:5432/mangos cargo sqlx prepare --workspace -- --all-targets`.
- Gate (run before every commit): `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo nextest run --workspace`. `clippy.toml` BANS `.unwrap()`/`println!`/`eprintln!` (use `.expect()`/`tracing`).
  Migrations: never edit an applied one — add a new numbered file.

## Source of truth for the remaining work
1. `reports/parity/COVERAGE_GRANULAR.md` — the symbol-level gap log (gaps #1–#66, batches B1–B9). This is
   the master to-do list. **Reconcile it against `git log --oneline` first** — the prior session already
   BUILT: wave-1 mechanical fixes, wave-2 DB loaders, the spell class-scripts cluster (4 slices), EventAI
   dispatch fill, the DynamicObject + farsight subsystems, EquippedItemSubClassMask. Do NOT re-do those.
2. `reports/parity/COVERAGE_VERIFICATION.md` — which gap claims were adversarially confirmed real.
3. `reports/parity/COVERAGE_DOC_EDITS.md` — proposed ledger rows for `docs/porting/{UPSTREAM_SYNC,MAPPING}.md`
   (apply the (A) corrections; add (B)/(C) rows as you close gaps).
4. `reports/parity/DESIGN_class_scripts.md` — the class-scripts design + slice ledger (reference for the
   hook/verb/registry idioms already established).

## Known-remaining buckets (verify each against git before building)
- **Visibility cluster**: general invisibility detection (`CanDetectInvisibilityOf`, drunk/trap/spell
  invis — gap #21); per-object AOI distance override (LARGE/GIGANTIC/INFINITE — #22); `CreatureSettings::
  ResetStaticFlags` full staticflags1-4 → runtime translation (#23); stealth detection-strength + alert +
  player cap (#24). (Camera farsight #20 is DONE.)
- **Creature-assist AI**: `GuardAI::MoveInLineOfSight` (guards defend players — #41); `UnitAI::CheckForHelp`
  (same-faction assist; dead config `check_for_help_*` — #42); `AssistanceMovementGenerator` family-rally
  + the dead `family_assistance_*` config (#54); `GameObjectAI::OnLootStateChange`/`OnEventHappened` (#43/#44).
- **Session/opcodes**: account-data persistence `CMSG_UPDATE/REQUEST_ACCOUNT_DATA` (#25); `MSG_INSPECT_HONOR_STATS`
  (#26); `CMSG_SET_ACTIONBAR_TOGGLES`/`TOGGLE_HELM`/`TOGGLE_CLOAK` (#27/#28); `CMSG_BUG` (#29);
  `CMSG_RESET_INSTANCES` (#30); `CMSG_WORLD_TELEPORT`/`WHOIS` (#31); `CMSG_AUTOEQUIP_ITEM_SLOT` (#32).
- **`world/` utility scripts (ScriptDevAI)**: spell_scripts.cpp (#45), item_scripts.cpp (#46),
  areatrigger_scripts.cpp (#47), world_eastern_kingdoms.cpp (#48 — Kalimdor twin is ported), go_scripts
  partial (#49), npcs_special partial (#50). (Instances/raids are ~100% ported.)
- **Engine**: `UnitCondition`/`WorldStateExpression`/`CombatCondition` evaluators — spell_list gates fail
  closed today (#53); per-creature in-combat slowdown / combat-only-stealth / no-weapon-skill-gain
  (B1 #7/#8/#9); TemporarySpawn owner-aura link (B1 #10); item ConvertItem(eff34)/ModifySkillBonus(aura30)/
  DestroyZoneLimitedItem (B1 #1b/#2/#3); BG insignia (RemovedInsignia + Corpse rank-snapshot — B1 #4/#14);
  Corpse→bones (#13). Check each vs git — some may be done.
- **EventAI tail**: confirm the DB-confirmed event/action types (B5) are all wired (the prior session built
  the content-used set; verify none remain).
- **Spell effects**: re-run the SpellEffects coverage (B3) vs git — confirm every effect with a vanilla
  caster is handled (self-res, mana burn/drain, totemic recall, disenchant, etc. were wave-1; verify).
- **Docs**: apply `COVERAGE_DOC_EDITS.md` (A) ledger-drift corrections; add rows as gaps close.

## Fleet playbook (learned the hard way)
- **Worktree base is STALE.** Workflow `isolation:'worktree'` agents branch from **`origin/main`** (which
  is BEHIND local `main` — the work is unpushed). **Every agent prompt MUST start with**: run
  `git merge --ff-only main` (the LOCAL main, NOT origin/main), then VERIFY the base has the prior work
  (grep for a known recent symbol) and return a `base_ok` bool — STOP if false. Skipping this cost a full
  redo. *(Consider asking the user to `git push` main once; that removes this friction permanently.)*
- **Cohesive engine work (new hooks/verbs/subsystems that converge on `world.rs`/`scripts.rs`) → ONE
  focused single-agent Workflow**, not a fan-out (parallel world.rs edits conflict badly). **Independent,
  file-isolated work (e.g. one content script per zone/class) → fan out** with each agent owning its own file.
- Agents return the **full `git diff`** via a `schema`. Integrate by **copying the changed files from the
  agent's worktree** (base == main → clean) — or `git apply --3way --recount` when bases differ; resolve
  conflicts (they're usually additive — keep both sides). New (untracked) files won't show in `git diff` —
  copy them explicitly.
- Run the **full gate after each integration**; **commit per coherent piece** with `upstream:` provenance
  and the `Co-Authored-By` / `Claude-Session` trailers; prune the worktree.
- Use `AskUserQuestion` only for genuine design branch-points; otherwise proceed.

## Load these memories first
`no-deferrals-full-port` (the rule), `faithful-means-functional-not-literal`, `granular-coverage-sweep`,
`content-porting-playbook`, `sqlx-compile-time-queries`, `never-edit-applied-sqlx-migrations`,
`postgres-dev-connection`. (`MEMORY.md` indexes them.)

## First moves
1. Read `COVERAGE_GRANULAR.md` + `git log --oneline -40`; build the real open-gap list (git is truth).
2. Pick a cohesive cluster (e.g. the visibility cluster, or the `world/` utility scripts). Design briefly
   if non-trivial; otherwise build.
3. Dispatch with the base-guard + no-deferral rule in the prompt. Integrate, gate, commit. Repeat until
   `COVERAGE_GRANULAR.md` has zero un-built gaps. Then close out `COVERAGE_DOC_EDITS.md`.
