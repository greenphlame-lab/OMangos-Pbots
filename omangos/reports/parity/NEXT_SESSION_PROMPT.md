# Continuation prompt

Paste the block below into a fresh session. It is self-contained.

---

Continue the OMaNGOS parity campaign on `main`. Read `reports/parity/HANDOFF.md` first — it is written
to be read with no session context and carries the detail this prompt compresses.

## Work autonomously. Do not stop to ask what is next.

Dispatch a subagent, verify its work yourself, write the resolution, commit, dispatch the next one —
in the same turn. **Do not end a turn on a status summary while work remains**; that hands control back
and forces the user to restart you. They had to say "why do I have to tell you to keep going?" three
times in the previous session. If a batch is running and you have nothing to add to it, find
non-conflicting work (reports, docs, tooling, a disjoint crate) rather than stopping.

Use subagents for the fixing so your own context stays clean. Give each a disjoint file set.
`crates/world-core/src/world.rs` is ~80k lines, holds most findings, and is **strictly single-owner** —
only one agent may hold it at a time, so most batches run sequentially.

## Where things are

- **2 open / 1000 fixed**, drift **0 errors / 16 warnings**, **4084 tests**, HEAD `b883b4b3`.
- `just parity-burndown` is the live board. `just parity show '<id>'` reads a finding.
  `just parity apply <tsv>` closes rows (`id<TAB>verdict<TAB>evidence<TAB>note`, no header).
  `just parity-seed` mints rows for newly-filed findings. `just parity drift` must stay at 0 errors.
- **`gm__commands#F3`** is the large remaining item: batches 0–9 of its 15-batch table are done,
  **batches 10–14 remain** (`.instance`, `.worldstate`, `.auction`, `.link`, `.wp`). The table is in
  the finding. Batches 13 and 14 need a mutable link store and a mutable waypoint store — the same
  shape as batch 5's vendor store, which is the worked example.
- **`combat__Unit_target_selection#F6`** is 2 of 3 arms; arm (b) is deferred with a structural reason
  recorded on the finding. Read it before touching it — the deferral is sound.
- `.loot stats|fullstats` was refused, not skipped: this port never loads `mail_loot_template`. That
  decision and its reasoning are on `#F3`.

## Non-negotiables

- **FAITHFUL PORT.** The only permitted skips are entries under "Intentional divergences" in
  `docs/porting/M4I_AUDIT.md`. A `◌` marker, a FLAGGED note, or a "Resolution: accepted" block written
  by the report that raised the finding are none of them decisions. **Reachability sets priority,
  never existence.**
- **FAIL-FIRST.** Every fix needs its test seen RED against unfixed code, transcript pasted. Where no
  RED is obtainable, delete the arm being pinned, show only that test fails, and say so plainly.
  **Never use `git stash` for this** — copy to `scratchpad/` and probe there.
- **Writing a `- Resolution:` bullet CLOSES a finding.** Never write one while escalating.
- **Measure against the live DB** (`postgres://mangos:mangos@127.0.0.1:5432/mangos`, schema `vanilla`,
  21,813 characters), never estimate. Client DBCs under `data/dbc/` — parse them directly when the DB
  cannot answer. Check constants **by number** against the oracle at
  `../mangos-classic` (the forgejo path in CLAUDE.md is dead).
- **The user runs a live server from this checkout.** Targeted `git add` only. NEVER `git stash` /
  `reset --hard` / `checkout --` / `git add -A` / `--amend`. Never leave `world.rs` half-applied.
  `client-addons/BugReport.zip`, `local.log` and `config/soak.toml` are the user's — do not touch them.
- `cargo sqlx prepare` is **BANNED** (it prunes tracked entries). Use a runtime `sqlx::query_as` with
  `.bind`, or hand-author the `.sqlx` entry and prove it with `cargo sqlx prepare --workspace --check`,
  which is read-only.
- Gates before "done": `cargo fmt --check`, `taplo fmt --check`, `cargo clippy --workspace
  --all-targets -- -D warnings`, `cargo check --workspace`, `cargo nextest run --workspace`,
  `cargo test --workspace --doc`, `ast-grep scan`, `typos`, `cargo run -p docgen -- --check`,
  `cargo deny check`, `cargo check -p vanilla-world --no-default-features`.

## The three failure modes — this is what actually found things

**1. A finding's suggested FIX is wrong about as often as its premise — and so is your own dispatch
text.** Last session, four dispatches written by the orchestrator were corrected by the agents doing
the work: an accessor said to be missing already existed, a "process-global freeze" was an inert flag
with a `\todo`, a cited line number was stale, a named extractor did not exist. **Tell every agent to
verify what you tell it against the oracle and to say so when you are wrong.** Two separate findings
misread `GetDistance(obj, true, DIST_CALC_NONE)`'s `true` as a bounding-radius flag when the signature's
second parameter is `is3D`.

**2. A green test can be pinning the bug beside it.** Seven were found last session, two landed by
earlier batches the same day. Known fixture traps: `SpellTemplate::test_zeroed()` leaves `school = 0`
(physical); `flag_aura_spell` leaves both target slots at `TARGET_NONE`, falling back to
`TARGET_UNIT_CASTER` so the aura lands on the caster; `Dbc::empty()` answers `0.0` for
`spell_range_max`; several EventAI tests spawn every unit at the origin so radius is never exercised;
`TestMap::spawn_creature` stamps the guid before the builder runs so creatures share an entry unless
restamped; and asserting `sent_opcodes(..).contains(&SMSG_UPDATE_OBJECT)` passes on any co-emitted
update. **A refutation must be pinned by a test proved non-vacuous** — apply the finding's own remedy
and watch it fail.

**3. A "missing subsystem" claim is usually a naming mismatch found by too narrow a grep.** Twice in
one hour: `tapper` missed by a grep for `loot_recipient`, and `stored_dynamic_flags` missed by a grep
that skipped `world.rs`. Grep the whole crate for the *concept*.

## Operating notes

- **Verify every batch's claims yourself before committing** — run the gates, check the sharpest
  premise against the oracle, and mutation-check at least one fix. Several batches reported
  confidently and were wrong in a detail that mattered.
- **Two batches stalled last session.** One finished its work and died on the final gate run; one died
  mid-edit leaving `world.rs` with four compile errors. Tell agents to **report incrementally** and to
  run `cargo check -p world-core` after each leaf. If one stalls: preserve its diff to `scratchpad/`,
  restore with `git show HEAD:<path> > <path>` (a plain write, not a banned git command), verify the
  tree compiles and tests pass, then re-dispatch with narrower scope.
- **Do not chain a file edit and a `git commit` in one shell invocation.** An edit that aborts on a
  failed assertion still lets the commit run, landing code without its bookkeeping.
- The duplicate-finding-id and resolution-spelling checks in `parity drift` are recent and have caught
  the orchestrator's own mistakes twice. Trust them.

## Before calling the campaign done

- Re-run the e2e sweep: `MANGOS_DATA_DIR="$PWD/data" SQLX_OFFLINE=true cargo nextest run --workspace
  --run-ignored all --no-fail-fast`. Note the **workspace** scope — `reports/parity/E2E_BASELINE.md`
  records that the previously documented `-p vanilla-world` command misses 26 ignored tests.
- Nothing in this campaign is live-verified. The project's standing rule is that green tests are not
  enough; the loudest recent changes are listed in `HANDOFF.md` under "The defects that were live on
  the server" and in the per-finding "dead code woken" notes.
- One operational step is pending: `cargo run --release -p extractor -- gameobject-models --client
  <wow-1.12.1> --out <data>` — without it the dynamic line-of-sight artifact is absent and Sapphiron's
  ice-block shelter is inert. It fails open, so there is no rush and no risk.
