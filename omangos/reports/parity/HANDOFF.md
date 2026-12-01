# Parity campaign — handoff

State as of 2026-08-05. Reproducible from the repo; no session context needed.

## Where things stand

**0 open, 1024 fixed.** Every tier is empty. `cargo nextest run --workspace`: **4165 passing**.
`parity drift`: 0 errors, 0 warnings. HEAD `6527feb6`, 21 commits ahead of `origin/main`.

The backlog is drained for the first time in the campaign. That is a real milestone and also the
least informative number in this file — an empty board means nobody has looked lately, not that the
port is finished. Read the next section before concluding anything from it.

## The gate gap a live server found, and what now covers it

**A green board and a green `just check` coexisted with the entire waypoint subsystem being down.**
`waittime` is `bigint` in all four waypoint tables; three loaders decoded it as `i32`. A runtime
`sqlx::query` is not type-checked, so `cargo check`, clippy and 4,165 tests were all green while
`load_waypoints` failed on its first row and `?` took the whole load with it — `paths.waypoint`
empty on every map, **no creature in the world walking a `creature_movement` path** from
`4c567334` until `820e6b1e`, about a day. The server logged it at ERROR on every startup and nobody
read the log.

Found by running `.wp add` against a live server, which is the entire argument for live
verification in one incident.

Two things now cover it, and one hazard is defused:

- **`just check-db`** — the DB-backed half of the suite, deliberately NOT in `just check` (which is
  offline by design). `every_by_name_loader_decodes_against_the_live_schema` runs every loader that
  uses by-name `try_get` against the dev DB and asserts each both succeeds AND returns rows; the
  non-empty half matters as much as the `Ok`, because a loader pointed at the wrong table returns
  `Ok(empty)` and looks fine. Mutation-checked by restoring the `i32` decode: it fails with the
  exact `ColumnDecode` the server logged.
- **`just sqlx-prepare` now refuses by default.** It runs `cargo sqlx prepare`, which in this
  workspace ignores `SQLX_OFFLINE_DIR` and has silently pruned 97 tracked `.sqlx` entries. A recipe
  that invites you to run the thing the handoff says never to run is a trap; it now requires an
  explicit opt-in env var and prints the before/after entry count plus `git status .sqlx`.
- **The residual is stated, not closed.** There are 13 by-name decodes in the waypoint loaders alone
  and more elsewhere; `just check-db` covers the waypoint ones. Any NEW runtime query needs a line
  in that test, and nothing forces it — an offline gate structurally cannot.

## Both oracles were re-anchored 2026-08-05 — read this before citing either

**Core.** The behavioural oracle was an Eluna fork carrying the SoloCraft and Dual Spec gameplay
mods baked into `Player.cpp`, `Unit.cpp`, `StatSystem.cpp`, `Map.cpp`, `World.cpp` and
`CharacterHandler.cpp`. It is now upstream `cmangos/mangos-classic` at the same path. No mod
behaviour reached `crates/` — verified — because earlier sweeps had already flagged the checkout as
modded. The switch turns that from a guarded hazard into an impossible one.

**Bots.** The authoritative bot oracle is `cmangos/playerbots` at
`<upstream>/src/modules/PlayerBots`. Its prior baseline was tied to a different repository and is
not valid here; re-baseline PlayerBots before treating historical coverage claims as current.

**Two traps for the next reader.** The old core baseline `2137d992` is fork-only and NOT in cmangos
history, yet `git cat-file -e` still succeeds on it because fetching a new remote does not delete
old objects. And every per-subsystem "Synced-to" SHA in `UPSTREAM_SYNC.md` still names a fork
commit: treat them as "roughly 2026-05-23", not as resolvable SHAs, until each subsystem is next
carried forward.

**What the switch revealed: the backlog was hidden.** The fork's own remote showed 9 new commits,
6 of them Eluna/mods/CI — "upstream has barely moved". Against real CMaNGOS it is **136 commits**
(Entities 79 files, AI 69, Spells 57, `sql/` 26, Maps 17, Globals 17), and the bot oracle carries a
further **211**. The fork's freshness was an artefact of it rebasing its mod commits onto an old
base. **Carrying those forward is now the campaign's work** — `/upstream-check` to triage,
`/port-upstream` to carry.

## What to do with an empty board

**1. Live verification — partly done 2026-08-05, and it immediately paid for itself (above).**

**How to drive it, because this is reusable and was not obvious.** `AdminService::RunGmCommand`
(world gRPC, `127.0.0.1:50052` — the SAME port as inspect, not realmd's 50051) runs any GM command
as a named ONLINE character, so a bot is a usable GM proxy: `mangos-admin --world-endpoint
http://127.0.0.1:50052 gm <command> on <BotName>`. Observe with
`cargo build --release -p omangos-mcp --example inspect`, then `inspect entity <guid>` /
`inspect near <guid> <radius>` / `inspect bots`. **Use that CLI, not the MCP tools, for anything
guid-addressed** — creature guids are ~1.7e19 and the MCP tool's JSON integer input silently loses
precision; the CLI parses them as strings. Decode a creature's DB guid from its object guid with
`guid & 0xFFFFFF`, and its template entry with `(guid >> 24) & 0xFFFFFF`. Log timestamps are UTC
while `ps`/`stat` are local — that cost a confused minute. The server's stdout may be a pipe; find
its terminal via `/proc/<pid>/fd/2` and `tmux capture-pane -p -t <pane>`.

**Verified.** `.wp add` / `.wp export` (see `gm__commands#F3`). Waypoint paths load and are consumed:
12 `VISUAL_WAYPOINT` markers stood on a 12-node path, and patrolling guards went from 4 to 18 inside
a 120-yard sweep. Creature **walk** speed measured at exactly **2.5 yd/s** over ten consecutive
one-second samples of a patroller — vanilla's `baseMoveSpeed[MOVE_WALK]`.

**NOT verified, and worth knowing why before someone repeats the attempt.** The four interacting
combat fixes need a *controlled* scenario; opportunistic sampling of a live world does not reach
them:
- **creature run speed** (the 12.5% fix — `speedrun` 1.14286 x 7.0 = 8.0 vs a bare 7.0). Walking is
  the wrong observable: the fix is on the RUN rate. A creature already in melee stands still, and a
  charge or an evade-run is a ~1 s window. Round-trip latency through the inspect CLI is ~0.1 s per
  call, so tracking more than a handful of creatures makes the sampling interval coarser than the
  event. Track ONE creature from the moment it aggroes, or expose speed on `EntityView`.
- **aggro radius, assistance-by-faction, `is_friendly`** need two adjacent same-faction spawns and a
  provoked pull, then a before/after on the neighbours' `in_combat`. A live sweep found engagements
  with only one creature in range, which proves nothing either way.
The honest read: these want a scripted scenario (spawn, provoke, observe), not more polling.

What still needs a real client is only the marker-CLICK path (`.wp modify`, `.wp show info`) —
marker creatures are `CREATURE_EXTRA_FLAG_INVISIBLE` and selectable only under `.gm on`.
 Roughly 25 fixes across
the last three sessions are green-tests-only, against a project rule that says green tests are not
done — see the section below for the four that interact. One of them cannot be verified any other
way: every `.wp` editing leaf resolves its target through a selected marker, marker creatures carry
`CREATURE_EXTRA_FLAG_INVISIBLE`, and every test writes `sim.selections` directly, so no test can
reach the path. Sequence: `.gm on`, `.wp show on`, click a marker, `.wp show info`,
`.wp modify waittime 500`, `.wp add`, `.wp export test`, then check `wp-export/test` and the
`creature_movement` rows.

**2. Round four of the two-paths sweep.** `SWEEP_two_paths_round3.md` ends with the three detector
variants it did not run — match-arm tables (as opposed to constants), enum discriminants and bitflag
sets, and float constants — and lists the four it did run so they are not repeated. Rounds one
through three produced this campaign's highest-reach findings; round three came back thin, which is
evidence about the seams, not about the method.

**3. `docs/porting/UPSTREAM_BUGS.md`.** Six verified defects in CMaNGOS itself, each with the oracle
quote, a reproduction, and a measured exposure, written to be sent to the CMaNGOS maintainers. It
describes their defects only — no downstream workarounds; those belong at their call sites. Adding
to it is cheap while porting and expensive to reconstruct later.

**4. A new audit slice.** `just parity-coverage` maps the upstream tree against `MAPPING.md` and
`UPSTREAM_SYNC.md` and surfaces unported areas. An empty backlog is the right moment to run it.

## The debt that outweighs both

**Nothing from the last two sessions is live-verified.** That is ~25 fixes on green tests alone,
against a project rule that says green tests are not done. Four have real blast radius and they
INTERACT — speed × aggro range × rally size all feed the same pull, so one session on a running
server covers them together:

- **creature speed** — every creature in the world was 12.5% too slow; 62,234 spawns
- **aggro radius** — pull RANGES changed on 2,381 spawns, in both directions
- **assistance by faction** — pull SIZES: 47,724 spawns that rallied nobody now answer as a faction
- **`is_friendly`** — 2,273 spawns flipped from not-friendly to friendly

**And the whole `.wp` editor is unverified in the one way that matters.** `.wp show`'s markers are
`creature_template` entry 1, which carries `CREATURE_EXTRA_FLAG_INVISIBLE`. The port's invisibility
gate has no GM exemption at its own site — parity holds only because `hidden_from` hoists the GM
early-out ahead of it, mirroring `Creature::IsVisibleInGridForPlayer`. **So markers are visible and
selectable only to a GM with `.gm on`, and every test writes `sim.selections` directly, so no test
can catch a break here.** All three editing leaves resolve their target through a selected marker.
The sequence to run: `.gm on`, `.wp show on`, click a marker, `.wp show info`,
`.wp modify waittime 500`, `.wp add`, `.wp export test`, then check `wp-export/test` and the
`creature_movement` rows. If markers cannot be clicked, the editor's primary mode is dead code.

## What 2026-08-05 landed, and what it taught

Four commits. Two closed findings, five sweep fixes, one batch-infrastructure half, one finding
filed, one upstream bug documented.

**The fix that would have been inert, and the two that would have been regressions.**
`#F5`'s whole point was persisting a soft dungeon's binding — and the unload path deleted the
`instance` row the moment the copy emptied, so the new binding would have been written and
immediately destroyed. It would have compiled, passed, and changed nothing. Upstream keeps **unload**
and **reset** as two separate events and the port had fused them; splitting them was not a bonus, it
was the difference between a fix and a no-op. Meanwhile `.resetinstances` had walked a store that
held 5-man bindings only, so upstream's *"can only reset normal maps"* guard was satisfied by
construction and simply absent from the code — pointing the same routine at the real tables would
have put every raid lockout one missing predicate away from a client that asks nicely. And the reap
predicate's "…unless the copy is still loaded" clause, left in place, would have kept copies alive
past their real reset. **A store migration makes previously-unreachable guards reachable. Enumerate
them before writing the migration, not after.**

**A test can be non-vacuous for the wrong reason, and stop being so under your own patch.** Three
`resolve_relog_relocation` tests ran against a dead `connect_lazy` pool and passed only because the
soft-dungeon arm did no query at all. Once every arm queries, a failed lookup is treated as "binding
intact" — so those three would have gone quietly vacuous inside the very patch that made them so.
The function is now split around its one round trip (`relog_copy_to_resolve` / `relog_placement`) and
the tests pin the pure halves. **When you add a DB call to a routine, re-audit every test that
already covered it.**

**Mutation-checking found nothing wrong — and that is the point.** Sixteen mutations across the three
commits, each killing exactly one test. The value was in the ones that were awkward to construct:
writing the mutation for `merge_bind_mirror`'s permanent-overlay forced re-reading
`GetBoundInstanceSaveForSelfOrGroup` closely enough to notice the old owner-keyed mirror DROPPED a
player's own binds on joining a party, which upstream never does.

**The zeroed-default trap has a second form: a config whose defaults are all `1.0`.**
`apply_creature_rank_rates` is indistinguishable from the identity function under
`CreatureRankRates::default()`. Any fixture that does not set distinct rates on every slot pins
nothing at all.

**A dead field is worth reverting even when it is written and correct.** Six waypoint store mutators
were written, compiled, and then reverted, because their callers are the next batch and the compiler
had already proved that exact registry's fields dead once before. They are cheaper to re-type from
the spec than to review as dead weight.

**The sweep coming back thin is a result, not a failure.** Round three of "two paths compute one
quantity" ran five mechanical detectors over the whole tree — 9,741 constants cross-compared, every
Rust integer constant checked BY NUMBER against 11,879 oracle symbols, a percent-scale audit, the
armor/XP/resistance/skill-cap formulas — and found one latent classifier bug, one config surface
applied by one of three paths, and three wrong-by-number constants. Four candidates were refuted.
The report records the four detectors that came back clean and the three variants still unswept
(match-arm tables, enum discriminants and bitflags, float constants), so round four starts ahead.

**Do not hand the maintainer a judgement call the oracle already settles.** Three items were
surfaced "for attention" that were not decisions at all: a parity-correct visibility rule, an
upstream bug, and work deferred because it was large. In a faithful port the oracle settles the
first, the second gets **documented for upstream and fixed correctly here**, and the third just gets
done. `docs/porting/UPSTREAM_BUGS.md` exists because of that correction — six verified CMaNGOS
defects with reproductions and measured exposures, in a form that can be sent to them.

**Reverting correct code because its callers are not written yet is a defensible call exactly once.**
The six waypoint store mutators were written, compiled, reverted, and then re-typed from the spec an
hour later with their callers. The revert was right — dead production code is the mistake that
registry already made — but the better move was to keep going and land the callers, which is what
happened in the end.

**Two spec-writer fleets ran concurrently at zero memory cost and both led with a correction to my
own dispatch** — one about which upstream file the handlers live in, one about a leaf-count
instruction the finding itself had wrong in a way that would have corrupted the census. Both
corrections changed what got written. `git status --short .sqlx` was clean after each; the archive
copy held.

## An operational warning about fleets

Read-only spec-writing subagents are still the right shape and cost nothing — six ran concurrently at
zero memory cost and returned specs precise enough to implement from. **But the `.sqlx` cache was
wiped from the working tree during this session** — all 435 entries, unstaged — while a subagent
instructed to be read-only was running and had reported "checking `.sqlx/` offline metadata". It was
caught only because an untouched file (`ai.rs`) started failing with "no cached data for this query",
and recovered with `git checkout -- .sqlx`. **Treat the read-only constraint as advisory, not
enforced.** Run fleets against a `git archive HEAD` copy, or check `git status --short .sqlx` after
any fleet returns.

## What this session taught, beyond the earlier lists

**A pin can be vacuous while pinning the right behaviour.** The `set_skill` writer test asserted
in-memory state that reads identically whether a line was REMOVED or a zero was STORED — both
mutations passed. Rewritten to assert on the wire. When a mutation passes, the pin is wrong, not the
mutation.

**Check the schema, not just the code.** Two defects were caught only by querying the live DB:
`.link`'s binds were `i32` against `bigint` columns and would have failed at runtime on every leaf,
and `creature_linking`'s PRIMARY KEY is `guid` ALONE — which is what makes upstream's `.link add`
print success over a rejected write. **Dry-run every statement shape in a transaction and roll back.**

**Assert the semantic you claim.** "Integer division" was untestable as written — truncation makes
integer and float agree, and the claim is only observable through a percent aura applied afterwards.

**Ordering is where a correct fix silently no-ops.** `schoolimmunemask` had to sit ABOVE the
`creature_immunities` empty-set early-out: 141 of the 237 templates carrying a mask have no
immunities row, so the natural placement would have skipped them and passed every existing test.

**Re-derive a blocker before honouring it.** Four costed blockers did not exist: `Unit_power#F1`'s
"six `.sqlx` macros" was two; `SS-9`'s "no in-combat predicate is exposed" was false; `.link`/`.wp`'s
"needs a mutable store" overstated it since neither store is an `Arc`; and `#F5`'s stale-handle guard
was not the blocker at all.

**The side-map idiom is the answer to `.sqlx` churn** — used five times now (`inhabit_types` was the
precedent; `creature_speeds`, `call_for_help_radii`, `detection_ranges`, `school_immunities` follow).
Load the column as an entry-keyed map of exceptions with a runtime query. Where a macro must be
widened, convert it to a runtime query reading columns **by name** through `try_get`, never
positionally — a positional tuple silently transposes same-typed neighbours.

**Deleting is part of landing.** Eight helpers and one constant became unreachable as their findings
landed and were removed with their callers, plus five orphaned `.sqlx` entries located by
`sha256(old query text)`. `AGGRO_RADIUS` is the counter-example worth knowing: deleting it broke four
unrelated call sites, so it was restored with a doc saying it is no longer the formula's base.

## The three failure modes this session actually found

Read this section before working the backlog. Nearly every substantive result came from one of these,
not from implementing a finding as written.

**1. A finding's own suggested fix is wrong about as often as its premise.** Counted this session:
one would have added a divergence (`DISPATCH_COVERAGE_AURAS#F64` asked for a `147` arm in a function
that has no such arm upstream — and the only live 147 carrier can't fire it, so it would have been
dead code); one would have stranded creatures off every threat list permanently
(`charm_possess_fear#F5`); one pointed at a function with **zero live reach** while the real path was
elsewhere (`WorldObject_spatial#F3` named `GetFirstCollisionPosition`; Blink uses target mode 55);
one would have removed a floor from two other call sites (`maps__visibility#F7`).

**And two separate findings misread the same argument** — `GetDistance(obj, true, DIST_CALC_NONE)`'s
`true` is **`is3D`**, not a bounding-radius flag (`Object.h:1017`), and `DIST_CALC_NONE` subtracts
nothing. Implementing `Spell_FillTargetMap#F5` as filed would have made every chain hop reach
*further* than upstream. **Verify against the oracle header, not the call site.**

**2. A green test can be pinning the bug beside it.** Three found this session:
- one explicitly pinned the summing semantics that caused the critical talent wipe — green the whole
  time the defect shipped;
- two Sapphiron fixtures built with `SpellTemplate::test_zeroed()` never set `school`, so a spell whose
  own docstring says "frost damage" was physical. They passed only because armor never touched that
  path, which hid an armor bug for hours;
- a `friendly_hp` test landed EARLIER THE SAME DAY spawned both creatures at `faction = 0` against an
  empty faction store — NEUTRAL, therefore not assistable — so it passed only because the `CanAssist`
  check was missing.

If a fixture leaves a field at a zeroed default, confirm the live row agrees and **cite it**. A
refutation must be pinned by a test **proved non-vacuous**: apply the finding's own remedy and watch
the test fail.

**3. The instrumentation itself was lying.** `parity drift` reported 93 unresolved findings when the
true number was 32, because the parser read only `- Resolution:` and the corpus also uses
`- **Resolution:**` (29) and `- Resolution (2026-08-01):` (21). The `resolve.py` helper shared the
predicate and would have appended a SECOND resolution to already-closed findings. Separately, **17
duplicate finding ids across 11 reports** meant every tool resolved an id to the first match — so the
second finding was invisible to the ledger while a bullet written for it landed on the first. Both are
now errors in `parity drift`, and the duplicate-id check caught two of my own collisions within hours
of being added.

## The second ledger audit — 2026-08-04, and why the open count jumped to 18

The first audit (below, "The night the ledger was audited") fixed `parity drift`'s errors and left
**16 `ledger-ahead-of-report` warnings**: findings the LEDGER called `FIXED` whose report bodies
carried no resolution. A warning that never goes away is the same failure as a permanently-red gate,
so all 17 findings across those 14 reports were re-verified against today's code.

**One held.** `social__Misc_who_inspect#F3` — genuinely fixed, resolution bullet written.
**One was refuted.** `DELTA_conditions_engine#F3` — the premise was false in the way this campaign
keeps re-learning: `GetDistance(obj, true, DIST_CALC_NONE)`'s `true` is `is3D` (`Object.h:1017`), and
`DIST_CALC_NONE` hits `default: return distsq;` — no radius term, and it returns the SQUARE, which is
why the call site wraps it in `sqrt`.
**The other fifteen were not fixed** — thirteen PARTIAL, two STILL OPEN — and are re-opened.

The shape is structural, not bad luck: `ledger-ahead-of-report` fires exactly where an author wrote a
`Status:` escalation *instead of* a `Resolution:` bullet. The escalation records that work remains;
the ledger row saying FIXED is the stale artifact. **So the warning class was never cosmetic — it was
pointing at fifteen half-done fixes the board was counting as complete.**

Two of those escalations had themselves gone stale and are worth reading before touching their areas:

- **`entities__Player_talents#F3` is no longer the live incident it was.** `spent_talent_points` takes
  the `max` rank weight, not the sum. Re-measured by parsing `Talent.dbc` (432 rows → 1,357 rank
  spells) against `character_spell`: **102** characters exceed budget today versus **664** under the
  old summing semantics, of 2,346 talented — and upstream wipes those 102 too, because `LoadFromDB`
  calls `InitTalentForLevel()` with `resetIfNeed` defaulted true. What remains is the
  `SEC_ADMINISTRATOR` carve-out and the absent `resetIfNeed` parameter — **both FIXED 2026-08-04.**
  Two asymmetries in that port are worth knowing before touching it again: the carve-out is on the
  `level >= 10` arm ONLY (the `level < 10` arm has no security test), and the over-budget arm that
  declines to wipe writes a literal `0` rather than computing `total - spent` — which is what keeps
  that subtraction from underflowing now it is reachable. `bot_ops` had been calling the wipe-capable
  form where `PlayerbotFactory.cpp:4492` passes `false`.
- **`ai__CreatureAI_base#F2` would have shipped a regression if closed — FIXED 2026-08-04.** The port
  had the OPPOSITE divergence: it overrode on ANY player at ANY threat, so implementing the finding's
  own suggested fix ("switch unconditionally when the candidate is a player") would have entrenched
  the bug. `ThreatContainer::update` only activates the player-first sort key when the list OWNER is a
  player; for a creature the key is `(taunt, hostileState, threat)`, and `selectNextVictim` breaks the
  walk on reaching the current victim — so the player branch is reachable only from strictly higher
  threat. A pet tanking at 1000 threat lost its mob to a 10-threat owner. **This is the cleanest
  example in the corpus of a finding whose premise was overtaken by its own earlier fix.**

`DUNGEON_AUDIT_raids_b#RB-4` is the one that needs a **decision** rather than a fix: its gate is a
knowing divergence whose in-code comment declares itself intentional, which is not one of the two
entries under "Intentional divergences" in `M4I_AUDIT.md` — and both premises the comment rests on are
false. Blast radius is 2 templates.

Wrong-by-number found in the port, all verified against the oracle header: guild not-in-guild sends
**0x0A** where `Guild.h:89` is **0x09**; friend DND writes **3** where `SocialMgr.h:35` is **4** (3 is
`UNK3`, and the port's own comment misstates the enum); and `SPELLMOD_RADIUS` is **6**
(`SpellDefines.h:402`), not the 23 the port graded on — 23 is `SPELLMOD_HASTE`.

**`parity drift` now reports 0 errors and 0 warnings, for the first time in the campaign.** The open
count went 3 → 18. That is the board becoming honest again, exactly as it did at 5 → 12.

## What 2026-08-04 landed, and the pattern in it

Nine fixes and four new findings. **Every one of the fixes came from re-reading the oracle rather than
implementing a finding as filed**, and three of the four findings were surfaced by building something
else — which is the strongest argument in this corpus for the batch-and-verify loop over reading the
backlog top-down.

- **`.instance` (batch 10) and `.worldstate` (batch 11)** — 13 GM leaves, no refusals.
- **Two findings the GM work surfaced that no backlog entry described.** `.instance listbinds` exposed
  that **this port has no group-level instance binding at all** (`instancing__MapPersistentStateMgr#F3`):
  `to_regclass('vanilla.group_instance') IS NULL` and `resolve_raid_instance` binds each member
  individually, so a raid lockout is N per-character rows rather than one shared object. `.worldstate
  variables` exposed that **db-scripts write a worldstate store nothing reads**
  (`ai__ScriptMgr_dbscripts#F12`): 55 `SET_WORLDSTATE` rows write 25 ids that 25 `CONDITION_WORLDSTATE`
  rows read as 0, forever — perfect overlap, no partial.
- **The fist-weapon proficiency gate** (`entities__Player_skills#F1`). All 40 fist-weapon templates
  carry `requiredskill = 0`, so `required_skill` was the only gate — and **846 level-10+ paladins,
  priests, mages and warlocks could equip any fist weapon** upstream refuses. The subtlety is that
  `Item::GetSkill` answers 162 while `CanUseItem` overrides to 473, and upstream comments on the
  discrepancy; the fix belongs in the shared gate, NOT in `weapon_skill_id`, which the skill-up, melee
  and character-create paths share.
- **Three wrong-by-number constants**, each found by checking the oracle header rather than the name:
  guild not-in-guild 0x0A → 0x09; friend DND 3 → 4 (the unused `UNK3` sits between AFK and DND, which
  is what makes 3 look right by counting); `secs_to_time_string`'s long form gaining its trailing
  spaces and terminating period.

**Two of the fixes were sites where the port contradicted itself, and that self-contradiction is what
made the bug provable.** The DND byte read 4 in `SMSG_FRIEND_LIST` (via gtker's enum) and 3 in
`SMSG_FRIEND_STATUS`. The guild rank arms sent the name-substituting `_S` code while passing
`String::new()`, and the same file's own comment named the non-`S` constant. **When two paths in this
port disagree about one value, one of them is a defect — that is a cheap, high-yield thing to grep
for.**

## Running under memory pressure — read this before dispatching a fleet

2026-08-04 a build OOM-pressured the box and a test had to be killed. Two separate causes, both worth
knowing:

**1. A real infinite allocation loop, in uncommitted work.** `.auction item` splits an order into
max-stack lots; the helper capped each lot at `max_stack` with **no floor**, so `max_stack == 0` made
the lot `remaining.min(0)` = 0, `remaining` never shrank, and the caller allocated an auction per lot
forever. The test fixture passes 0 deliberately — so the test did not fail, it **hung and grew**. Both
the helper's doc comment and the test asserted a floor the code never had. This is the zeroed-default
fixture trap escalating from "vacuous green" to "kills the machine".

**2. `TMPDIR` was unset**, so rustc and the linker put intermediates in `/tmp`, which is tmpfs — RAM.
The standing note about `/tmp` applies to BUILD TEMP, not just to where you drop scratch files. Swap
was at 100% while a subagent's build and mine overlapped.

What works, and what this session ran on afterwards:
- `TMPDIR=$HOME/.cache/omangos-tmp` (disk) on every cargo invocation;
- `ulimit -v` and `CARGO_BUILD_JOBS=4` / `--test-threads 4` around every build and test run — this is
  what turned the next runaway into a clean 60-second timeout instead of a second OOM;
- **serialise compilation to ONE actor.** Fleets are still worth running: dispatch read-only
  spec-writers (`rg`/`psql`/file reads, explicitly forbidden from running cargo at all) and do the
  building yourself. Four such agents ran concurrently with zero memory cost and returned specs
  precise enough to implement from without re-reading the area.

**The spec-writer pattern earned its keep.** Told to lead with any premise of MINE that was wrong,
they did — twice materially. `SPELLMOD_RADIUS` was the clearest: the finding's own title and my
dispatch both scoped it to the radius-*less* fallback, and applying it there would have widened
nothing at all, because every live radius talent rides a spell that HAS a radius index.

## The defects that were live on the server

Not "would be" — were.

- **The login path deleted player talents.** `update_free_talent_points` wiped when `spent > total`,
  which is faithful; the operand was not — the login rebuild SUMMED every stored rank, so a 5-rank
  talent counted 15. **664 of 2,346 talented characters would have been wiped on their next login.**
  After the fix, 102 remain and those are correct (genuinely de-levelled).
- **Quest turn-ins destroyed items.** The capacity pre-check counted partial stacks in equipped bags;
  the grant merged only into the backpack. Gate passes, items taken, grant fails, no rollback.
  2,033 characters were one qualifying turn-in away.
- **Physical spell damage never met armor** — 70 live spells over 4,776 characters, Eviscerate losing
  roughly half against plate. Threat moved with it.
- **Dismissing a mind-controlled mob deleted the creature.**
- **BoE bags never bound** — 148 live instances, none of them bound.
- **Every stun, fear or silence broadcast clobbered `UNIT_FLAG_PVP`** on the wire.
- **`CMSG_PET_CAST_SPELL` bypassed pet cooldowns entirely.**
- **Every character reported "first login = 1"** in `SMSG_CHAR_ENUM`, forever.
- **Bots were being logged out of battlegrounds mid-match** on their per-bot TTL.
- **Eranikus left a permanently invulnerable dragon over Nighthaven** after any wipe above 20%.
- **Gandling's entire Shadow Portal subsystem had never executed once**, and 12 health gates were
  comparing a 0.0-1.0 fraction against 0-100 thresholds.
- **185 EventAI healer rows fired only OUT of combat** — the one state upstream forbids.
- **The Tonk Control Console was unlocked and never closed**, across 30 live spawns.

## Gates that existed and nobody ran

Three, all fixed this session. `taplo fmt --check` failed on seven files in gitignored scratch dirs, so
`just check` was red for everyone regardless of code. `cargo deny check` is named in AGENTS.md and
nothing invoked it — three advisories sat unread, including one needing a two-major `wasmtime` bump.
`docgen --check` existed and nothing ran it, so 176 stale `upstream:` lines survived in an
operator-facing reference. All three are now in `just check`.

The same shape recurs: **a gate that is always red, or never run, catches nothing** — and people learn
to skip it.

## The rules that matter, learned the hard way

**This is a faithful port.** The ONLY permitted skips are entries under "Intentional divergences" in
`docs/porting/M4I_AUDIT.md` — now exactly TWO (environmental fire absorb, and the AI-beat cadence added
this session, which carries a measurement). A `+` marker, a `FLAGGED-NEEDS-JUDGMENT` note, a
`BOUNDED (by design)` heading, and a "Resolution: accepted" block written by the report that raised the
finding are none of them decisions. Several were stripped this session.

**"It is hard" is not a reason to defer, and neither is "this changes behaviour".** The `TempSpawnType`
matrix was deferred by three batches because it alters loot at 176 content call sites. It was the right
work and it landed. What IS a legitimate hold is a *measured* unsafety or a *missing prerequisite* —
and those must be written down with the measurement, not left implicit.

**A finding is a hypothesis. So is a refutation. So is your own finding.**
`DISPATCH_COVERAGE_OPCODES#F26` was filed and materially corrected within hours: three of its five
sites were not divergences, and hardcoding `fallTime: 0` in the *creature* create block is parity,
because creatures never receive movement packets. "Fixing" it would have shipped a regression.

**Measure against the live DB. Never estimate.** Figures were wrong in BOTH directions by up to two
orders of magnitude this session:
- `DISPATCH_COVERAGE_AURAS#F19`, filed "0 reachable of 15": aura 58 rides `Ghost` (8326), the death
  aura — **every player death applies it**, 128 live rows. It sat near the bottom of the queue on a
  figure that was false.
- `conditions__Conditions#F3`, handed to a fixer at 16,430 characters. Measured: **82** (0.38%).
- `PET_FORMULAS_SWEEP#F5`, "the common endgame case". It is **58 level-60 hunters**.
- `DISPATCH_COVERAGE_AURAS#F48`'s "0 reachable" was refuted at 14.

**Check constants BY NUMBER.** In one session this caught: a five-index `OBJECT_END` double-add that
made Beast Lore rewrite the target's *level* on the hunter's own client; `UNIT_FLAG_UNTARGETABLE` vs
`UNIT_FLAG_NON_ATTACKABLE`; a 143-vs-142 typo that hid the real gap (aura 83's own `BASE_VALUE` slot);
and two same-named constants in different enums three orders of magnitude apart
(`CreatureTypeFlags::VISIBLE_TO_GHOSTS` 0x2 vs `CreatureStaticFlags::VISIBLE_TO_GHOSTS` 0x00200000).

**Name the dead-code hazard in the dispatch.** Highest-yield instruction available; it caught every bot
regression this session before it landed.

**One sweep names a red set; it cannot name a regression.** Run the second before touching code — and if
a failure is new, BISECT rather than reason. See `player_sees_nearby_creatures` in `E2E_BASELINE.md`:
two plausible hypotheses were wrong before the evidence arrived, and an initial 8/8 pass on the
pre-change tree looked like proof of a regression and was luck.

**Commit code fix + ledger row together.** When batches share a file, split the index by hunk
(`git apply --cached` on a filtered patch) rather than lumping them.

## The fourteen fixes that would have been bugs

Read this before implementing any finding as written.

1. `combat__ThreatManager#F5` — "drop the `guardian_owner` term". That set also holds vanity companions,
   and the obvious `is_critter()` discriminator was measured and refuted: **0 of 92** companion entries
   are creature type 8, while the one critter-typed summon in the DB is a real guardian.
2. `combat__Unit_DealDamage#F10` (filed by this campaign) — "upstream skips durability on every periodic
   tick". Only `PERIODIC_LEECH`/`HEALTH_FUNNEL` do; `PERIODIC_DAMAGE` passes true. Would have exempted
   every Corruption, Rend and poison death.
3. `DISPATCH_COVERAGE_AURAS#F35` — "sets `UNIT_FLAG_NON_ATTACKABLE`". It sets `UNIT_FLAG_UNTARGETABLE`,
   a different bit, after `CombatStop()`.
4. `combat__ThreatManager#F4` — deleting the player-control gate alone would have given every hunter and
   warlock PET a threat list, so mobs would re-pick their victim out from under the owner.
5. `spells__SpellMgr_chains_groups#F4` — a bare key swap to `forward_spellid` would have left talent
   rank 1 ACTIVE alongside rank 2 in every bot's spellbook.
6. `transports__Transports#F2` — "the reference's effective floor is 2 nodes". It is 4; lowering the
   guard imports an upstream assert or nullptr deref.
7. `entities__Player_item_use#F4` — the suggested move/destroy lock has no upstream basis;
   `Item::m_usedInSpell` has exactly one reader and it is `UpdateDuration`.
8. `ai__TotemAI_PetAI#F3` — dropping the fixed timer alone would have fired an Imp's Firebolt at the
   20 Hz map tick, because pet autocast bypasses cast time and GCD entirely.
9. `ai__TotemAI_PetAI#F7` — implementing the CC guard without an aura apply-timestamp **inverts** it,
   refusing a hunter who deliberately commands the pet onto a sapped target.
10. `entities__Player_pvp_flagging#F2` — the dispatch named the `world.rs` delegate; the real
    creature-aggro scan is `MapData::creature_hostile_to_player`. The fix would have been inert.
11. `combat__ThreatManager#F7` — the totem arm needed the `PLAYER_CONTROLLED` flag COPY too, or *every*
    totem would have gained a threat list.
12. `instancing__MapManager#F1` — soft rows would have made the reset sweep destroy the 30-minute unload
    grace; upstream re-stamps on last-player-leave and never lets the creation stamp decide a live copy.
13. `bg__BattleGroundQueue#F7` — swapping the `formed_at` window alone changes nothing, because the
    accept path `retain`s the record away. Also: an earlier note said to delete `formed_at`, which
    breaks the build.
14. `gameobject__types#F1`'s doc comment has `data1`/`data2` swapped against `GameObject.h`, so
    implementing from the comment ships an inverted party gate. (`handlers__CombatHandler#F3` was
    refuted outright — players genuinely have no virtual item slots upstream either.)

## Live defects found that no finding described

- **Every Searing/Magma/Fire Nova totem was doing 2.2x its upstream DPS** — pulse 3606's 2200 ms cast
  time IS its cadence, and the port fired it on a 1 s retry. Hunter pets lost 25% ability throughput the
  other way.
- **Every Night Elf was locked out of all five Eastern Plaguelands towers** — the capture gate tested
  stealth *strength* (auras 16 + 154) where upstream tests aura 16 alone, and Shadowmeld Passive is
  granted at character creation.
- **Beast Lore rewrote the target's maxhealth, level and training-point words on the hunter's own
  client** — five indices built by adding `OBJECT_END` to values that already included it.
- **Every relog inside an instance placed the player under the terrain** — `ghost_entrance` carried
  `z: 0.0` with a comment claiming Z was "derived on arrival"; nothing derived it.
- **184 of 758 dbscript summons were never seen** — `TEMP_SPAWN_CREATURE` passed `ooc_only`
  unconditionally, making the summon due to despawn on arrival. Sunken Temple's Hakkari-circle waves had
  the same shape from a different site.
- **Escort quests were inverted** — `TERMINATE_COND` terminated when the condition FAILED, so escorts
  aborted while the player was alive and nearby and ran to completion when he was dead.
- **`MSG_QUEST_PUSH_RESULT` dropped the entire frame**, not just the byte, because no `0x0276` arm
  existed and the typed parser's enum stops at 8.
- **All 21,812 characters shipped `UNIT_FIELD_BYTES_2 = 0`**, losing the flag observers use to allow
  healing and bandaging.
- **99.98% of characters were invisible to `/who <zone name>`** (21,808 of 21,812).
- **Dismiss Pet did nothing but drain power** — its `2641` DUMMY hardcode was unreachable dead code,
  because the spell has no DUMMY effect at all.

## The MapState harness

`crates/world-core/src/world/harness.rs` (landed `b59b5f6f`). `TestMap::new()` builds a **real
`MapState` with no database, no DBCs and no navmesh**. The backlog treated this as blocked on "MapState
needs a live PgPool"; it does not — construction is a pure struct literal that only *moves* a pool in,
and every DB touch is fire-and-forget through `persist::submit`, so `PgPool::connect_lazy` suffices.
The 1 ms acquire timeout is deliberate: an unexpected DB touch fails fast and loudly. Requires
`#[tokio::test]`.

**A harness test that cannot fail is worth nothing.** This bit three times: `Dbc::empty()` made every
map non-instanceable so a test passed against unfixed code; `nav: None` made an LoS branch
indistinguishable; a default `NpcStore` answers 0 for every entry, indistinguishable from "row not
found". **Always confirm the red.** Where none is obtainable, mutation-check the pin — delete the arm,
confirm only that test fails.

Seams built this session, all proven load-bearing: `NpcStore::with_creature_displays`, `Dbc::push_race`,
`Dbc::push_talent_tab`, `Dbc::push_faction_template`, `Dbc::push_faction`, `Dbc::push_map`,
`Dbc::push_spell_cast_time`, `SpellStore::insert_learn_spell`, `QuestStore::from_templates`,
`ScriptStore::from_steps`, `LootStore::push_item`, `ItemTemplate::test_zeroed`,
`NavMap::from_occluders`, `TestMap::with_los_occluders`, `TestMap::with_instance_templates`,
`TestMap::with_areatrigger_teleports`, `TestMap::with_creature_displays`, `TestMap::spawn_gameobject`.

Still out of reach: `bot_host: None`, nav only via occluder fixtures, no `map_script`, and the async map
loop itself — it hands you a constructed map, not a running one.

## The night the ledger was audited

`parity drift` had been red at 17 errors for the whole campaign. A permanently-red gate catches
nothing, so it was fixed — and the fix is why the open count went UP.

Two shapes. **24 findings across 12 reports whose frontmatter said `status: FIXED`/`PARITY` while
their bodies carried no resolution.** A frontmatter status is exactly the self-closing shape this
project's rules reject: a report deciding its own findings are done. All 24 were re-verified against
today's code. 20 held. **Four did not**, and are re-opened:

- **`quests__Quest_reward_math#F2` — the previous fix was a REGRESSION that destroyed player items.**
  The capacity pre-check counted partial stacks in equipped bags; `give_item_at` merged only into the
  backpack. Gate passes, turn-in items taken, grant fails, no rollback, no mail. Measured: 2,033 of
  21,813 characters were one qualifying turn-in away from it. Fixed properly in `c9ca71ea` by porting
  `_CanStoreItem`/`StoreItem` as plan-then-apply, so reservation and placement are one decision.
- **`DELTA_new_content_aqu_hint_scourge#F4` — Hendel's restored clamp was dead code**, and one of a
  class of twelve (below).
- **`entities__WorldObject_spatial#F3`** was BLOCKED on a rationale that had gone stale —
  `nav::hit_position` exists; the gap is unwired, not uninfrastructured.
- **`instancing__InstanceData_encounters#F3`** was REFUTED on evidence that measured condition type
  **32** (`CONDITION_UNUSED_6`). Type **31** has 2 live rows.

The 5 orphan ledger rows were proven spurious (seeded from ready-to-file bodies later demoted to
non-finding headings; all six are tracked under their owning reports) and dropped.

**Lesson for the next reader: a `status:` line is not evidence, and neither is a ledger row.** Both are
claims. Open the cited file.

## The health-percent scale class — why one finding was worth a sweep

`ScriptCtx::health_pct()` returns a **0.0-1.0 fraction**; upstream's `GetHealthPercent()` returns
**0-100**. Any script ported by transcribing a threshold literally got a gate that is always true or
always false. It compiles, it reads correctly, and nothing catches it.

Twelve sites in eight files (`92333414`). The dead code is the point:

- **Gandling's entire Shadow Portal subsystem had never executed** — target pick, threat wipe,
  `SpellScript`, all six room spells, all six event handlers, and the instance's per-room gate sealing
  and Risen Guardian binding. Now live and **never yet exercised in anger**.
- **The Theramore spar's blue team could never win** — the bout ended with both fighters at full
  health, so `red_pct < blue_pct` was always false.
- **Hendel could not be killed**; **Maws opened every fight permanently enraged**.

A near-miss recorded so it is not "fixed" into a bug later: **`EventCtx::health_pct(guid)` IS 0-100**,
so Emberstrife's `10.0` is correct. Its doc now says so.

Guard: `rules/health-fraction.yml` — three ast-grep rules (call sites, named constants, `*_pct`
locals; all three needed), verified in both directions and covered by `rule-tests/`. Known blind spot,
stated rather than papered over: a fractional-but-*wrong* threshold (`0.02` for `0.20`) is invisible to
any regex. Only the oracle catches that.

## A snapshot that went stale, kept for the lesson

This section used to enumerate "the fourteen that remain", by tier and by id. Every one of them has
since been closed, and the list sat here for two sessions describing a board that no longer existed —
directly contradicting this file's own header. **A handoff section that restates the ledger is the
same failure as a permanently-red gate: it stops being read, and then it starts misleading.**

`just parity-burndown` is authoritative and always was. Do not re-add a list here. What belongs in a
handoff is what the ledger cannot hold: why something is hard, what was tried, what a premise
turned out to be. The "What is left" section at the top is written that way deliberately.

For the record, the shape that section described — three P0s (`combat__Unit_target_selection#F6`,
`DELTA_eventai_fill#F11`, `spells__Spell_go_visual#F10`), five P1s and six P2s — is all closed. The
one piece of it worth carrying forward is not a finding at all:

**A divergence worth knowing before touching threat anywhere:** upstream `AttackStart` →
`EngageInCombatWith` → `AddThreat` seeds a threat entry at engage; this port's `begin_attack` does
not, so its threat table is strictly SMALLER than upstream's threat list. A literal
`isThreatListEmpty()` translation would evade every script-engaged mob. Porting `AddThreat` into
`begin_attack` would reseat every threat table on a live server.

## Judgement calls a maintainer may want to overrule

- **The bot battleground guard is a deliberate improvement on the reference, decided 2026-08-03.**
  Worth reading as a worked example of a reasoning error. The battleground offline hold first landed
  exempting server-side bots, justified thus: "the default-build reference has no bots, so there is
  nothing to diverge from". **The maintainer rejected that on two counts** — this port's bots sit
  behind a default-ON `playerbots` feature, which is the same shape as `#ifdef ENABLE_PLAYERBOTS` (a
  flag does not make behaviour unported), and the bot subsystem explicitly TRACKS the playerbot manager
  as an upstream (`step_bot_lifecycle` carries `upstream: RandomPlayerbotMgr.cpp:1891+`). Verified
  after: `ProcessBot(uint32)`, the logout path, has no `InBattleGround()` guard at all, and its only
  delay is itself gated on `botsAllowedInWorld` and so skipped in exactly the mass-drain case. So the
  reference DOES log bots out of battlegrounds and DOES stamp them.
  The decision was **"faithful, plus port the guard properly"**: drop the exemption, and give the
  logout path the guard `ProcessBot(Player*)` carries at `:2295`. That guard governs
  teleport/randomize upstream, not logout, so applying it to logout is knowingly NOT bug-for-bug. Same
  reasoning was then applied to the login manager (`#F16`), whose upstream has no `BattleGround`
  reference at all. Both are documented at their call sites as improvements, not transcriptions.
  Resolution: the missing logout guard is an upstream bug, filed as U127 in
  `docs/porting/UPSTREAM_BUGS.md` and fixed here (5eb335aa); not mirrored.
- **`inventory__Bank#F2` made deposits all-or-nothing**, matching `CanBankItem`. A stack that fits
  *partly* is now refused outright where the port used to deposit the part that fit. Parity fix,
  convenience regression. Pinned deliberately.
- **`instancing__Map_instance#F1`'s refusal shape** is architecturally blocked, not unfixed:
  `SMSG_TRANSFER_ABORTED` cannot precede `SMSG_NEW_WORLD` here, because `teleport_player_far` sends both
  before the registry resolves the copy. Sending the abort afterwards would be a cargo-cult packet.
  Wants an `M4I_AUDIT.md` entry.

## NOT LIVE-VERIFIED — the standing rule says this matters

Everything below is green-tests-only. The project's iron rule is that nothing counts as done on green
tests alone; these want eyes on a running server:

- **Warlock minions**: ~21% less white damage, and they now re-level on every owner ding.
- **Totem and pet cadence**: totems ~2.2x slower (correct), pet abilities ~25% faster (correct).
- **Swing cadence**: swings land up to 500 ms sooner and no longer round up to a 500 ms multiple.
- **Bot talent points**: bots were billing 6 points for a 3-point talent; builds should get deeper.
- **Contested guards**: level-60 bruisers now attack contested players. Analysis says a bot death loop
  is structurally impossible — creature combat cannot re-arm the flag, which is exactly the feedback
  edge the 30-44k-deaths/hr production incident had — but this is that surface.
- **The follow repath band**, the BG creature despawn, and the instance relog policy.

## How to work

- `just parity-burndown --tier P0` — the queue; `just parity show '<id>'` — one finding
- `just parity apply <tsv>` — fold verdicts in (`id<TAB>verdict<TAB>evidence<TAB>note`, no header)
- `.claude/agents/parity-triager.md` / `parity-fixer.md` — the contracts

**Dispatch on disjoint file sets.** `crates/world-core/src/world.rs` is single-owner and holds most of
the backlog; everything else parallelises. Seven parallel batches ran cleanly at peak.

**Give fixers an escalation clause, not a stop clause.** "If you need a file you do not own, reply
naming it" produced finished work every time. Agents correctly refused to half-apply across files they
did not hold, and several returned full blast-radius measurements instead of partial edits.

**Tell the fixer what is already refuted.** Findings carry stale premises, and a dispatch that says
"this half already landed, do not re-implement it" saves a whole cycle.

## Known hazards in the tooling

- **One test is FLAKY and it will cost someone an afternoon: `a_magnetised_cast_lands_on_the_totem_
  and_spares_the_party_mate` (`world.rs`).** Observed 2026-08-04 failing once in three consecutive
  full-workspace runs while passing 1642/1642 standalone in the same tree, immediately after an
  unrelated aura change — i.e. it presents exactly as a regression you just caused, and it is not.
  **Re-run before bisecting.** Untested lead, recorded so the next reader starts ahead: the fixture
  applies the magnet aura with `duration_ms: 0`, and a zero-duration non-permanent holder is dropped
  on the next unit update, so whether it survives to the cast may depend on ordering under
  `--test-threads`. A gate that fails one run in three is a gate people learn to ignore.

- `cargo sqlx prepare` ignores `SQLX_OFFLINE_DIR` here and **pruned 97 tracked entries** once. Do not
  run it. Hand-author instead: filename and the `"hash"` field are both `sha256(query_text)` — verified
  by recomputing an existing one byte-for-byte. Then check `git status .sqlx`.
- `Ledger::merge` only assigns state to NEW rows, so `just parity-seed` can never move the open count.
  Use `just parity apply`.
- **`/tmp` is tmpfs and will hit a disk quota** on a cargo target dir. Use the gitignored `scratchpad/`
  or `~/.cache`.
- **Watch the shell's working directory.** A `cd` into a scratch tree persists between calls, and
  `git diff <path>` then silently resolves against the wrong tree and reports nothing.
- `wow_dbc 0.3.0`'s `vanilla_tables::spell` omits `InterruptFlags`, shifting every field after
  `AuraInterruptFlags` by one. The port dodges it only because spells come from Postgres.
- gtker's `wow_world_messages` mis-encodes some 1.12 layouts and hides what you need behind
  `pub(crate)`. Hand-assemble in `crates/wire` and byte-verify against the oracle, not the crate.
- A bare `cargo fmt` reformats files other agents hold. Use `rustfmt` on your own files.
- `clippy::pedantic` is on: `similar_names` fires on a binding like `ranks` beside `rank1`.
- When the shared tree will not compile because another agent is mid-edit, verify against a pristine
  `git archive HEAD` tree carrying only your own files. Every agent used this successfully.
- `parity drift` catches the four ways a report silently lies. Writing a `- Resolution:` bullet CLOSES a
  finding — never write one while escalating.
- ~~`cargo check -p world-core --no-default-features` fails at HEAD with ~30 pre-existing errors.~~
  **Fixed 2026-08-05.** Every one was the same shape: a bot-only item whose *definition* carried
  `#[cfg(feature = "playerbots")]` and whose *consumer* did not — a gated `MapAccess` method with an
  ungated impl, a gated `BotIntent` producer with an ungated variant and match arm, a gated
  `guild_share` module imported unconditionally. Fixed by gating the consumers to match, never by
  un-gating a definition. `playerbots` and `inspect` are both default-ON, so the ordinary
  `cargo check --workspace` never compiles those paths; `just check` now runs
  `cargo clippy -p world-core --no-default-features --all-targets -- -D warnings` so it cannot drift
  red again. All four feature combinations (`none`, `playerbots`, `inspect`, default) are clean.

## One operational step before Sapphiron is live

`2359330e` ported dynamic game-object collision line of sight — `Map::IsInLineOfSight` is now
`static && dynamic` — which is how Sapphiron's ice blocks shelter the raid from Frost Breath. It reads
a new extractor artifact, `data/nav/gameobject_models.navgo`.

**An existing `data/` does not have it**, because `extractor nav` skips an already-built map before it
would write it (`RC-20`). It **fails open** — no artifact means an empty dynamic tree, every query
clear, behaviour exactly as before — so there is no regression and no urgency. To make it live:

```
cargo run --release -p extractor -- gameobject-models --client <wow-1.12.1> --out <data>
```

It reads nothing under `rnav/`, deletes nothing, rebuilds no tile; a test asserts a pre-existing
navtile is byte-identical afterwards. Safe to re-run after a client patch.

## Environment

- Dev DB: `postgres://mangos:mangos@127.0.0.1:5432/mangos`, schema `vanilla`. `just db-up` if down.
  21,812 live characters — the reachability denominator. Use `psql -X -t -A`; a `.psqlrc` prints a
  banner otherwise.
- e2e: `MANGOS_DATA_DIR` must be **absolute**.
- The user runs a live server from this checkout. Targeted `git add` only; never stash/reset/checkout.
- Migrations applied by hand to the dev DB so sqlx can type-check: 0077 (`character.ammo_id`) and
  **0078** (`character_aura` per-caster key). 0078 was deliberately NOT inserted into
  `vanilla._sqlx_migrations` — a hand-written row with a wrong checksum would fail the migration check,
  and the statement is idempotent, so the live server will re-apply and record it.
