# e2e baseline

Recorded 2026-08-01 on `parity-campaign`. Regenerate with:

```sh
MANGOS_DATA_DIR="$PWD/data" SQLX_OFFLINE=true \
  cargo nextest run -p vanilla-world --run-ignored all --no-fail-fast
```

`MANGOS_DATA_DIR` **must be absolute** — nextest runs test binaries with cwd at the package root,
so a relative `data` resolves to `bin/vanilla-world/data` and every e2e dies in ~30 ms on a missing
DBC. Needs the dev databases up (`just db-up`) with content imported (`just import`).

## Current: 124 tests — swept 2026-08-03 on `2abd13ad`

**122/124** (810 s). The suite grew 121 -> 124 over the session. Two failures, **both characterised by
re-running rather than assumed to be the known ones**:

| test | this sweep | verdict |
|---|---|---|
| `bot_ticks_in_map_and_greets_nearby` | fail 18.4 s | **The long-standing one, unchanged.** Same failure mode word for word: *"the watcher should hear the bot's in-map greeting — timed out waiting for an expected server packet."* Has failed EVERY sweep across five sessions. |
| `blade_flurry_cleaves_onto_a_second_enemy` | fail 20.9 s | **Flaky, and pre-existing.** Re-run five times in isolation: **4 pass / 1 fail**. It also failed on the pre-session tree, before any of this session's thirteen commits. |

**No new deterministic red**, across a session that changed dynamic game-object line of sight, the
whole item-grant path (plan-then-apply), the bot logout and teleport lifecycle, 53 GM command security
tiers, the `<GM>` chat badge default, and twelve boss/script health gates. The three load-sensitive
tests that failed one sweep each in the previous baseline (`campaign_smoke`,
`player_sees_nearby_creatures`, `pull_command_makes_bot_engage_designated_target`) and the
probabilistic `thunderfury_*` all passed here.

The measurement discipline that matters: a single failing run proves nothing about a suite with known
load-sensitivity, so a failure is only "real" once it survives isolation. `blade_flurry` did not.

## Coverage gap: the documented command misses 26 ignored tests

The regenerate command above is scoped `-p vanilla-world`, so it runs that package's 50 `#[ignore]`d
e2e tests and nothing else. **There are 26 more `#[ignore]`d tests outside it that it never runs:**

| crate | count | what they cover |
|---|---|---|
| `crates/world-core` | 15 | `spells.rs` (5 — coefficients, binary/prevention split and Sinister Strike against the real `spell_template`), `entities.rs` (3 — character load, plugin-authored spawns), `entities/graveyard_db.rs` (3 — sub-area link precedence), `update.rs` (2 — self-create parse, taxi probe), `update/player_create.rs` (1 — loaded ammo id), `transports.rs` (1 — the cross-continent zeppelin dock) |
| `crates/wasm-host` | 11 | `host_installer.rs` (6 — id allocation, table namespacing, typed template writes, capability-gated raw SQL, spawn writes, the undeclared-resource sweep), `driver.rs` (5 — component install, discovery/load, registration routing, metadata) |

They are `#[ignore]`d for the same reason the e2e ones are — they need Postgres, or extracted DBC, or a
built wasm component — so they are not dead code. They are simply outside the documented procedure, and
`cargo nextest run --workspace` skips them by design (it reports "123 skipped" every run, which is what
made this easy to miss).

**Sweep the workspace, not one package:**

```sh
MANGOS_DATA_DIR="$PWD/data" SQLX_OFFLINE=true \
  cargo nextest run --workspace --run-ignored all --no-fail-fast
```

Not yet run at the time of writing — the tree was mid-edit by a concurrent batch. Do it before trusting
the next baseline.

## Previous: 121 tests — swept twice 2026-08-03 on `d8f64073` (P0 empty)

Sweep A **118/121** (830 s). Sweep B **116/119** — it was killed by an external signal with
**2 of 121 unrun**, which is stated rather than rounded away. Everything below is from the 119 that did
run.

| test | sweep A | sweep B | why |
|---|---|---|---|
| `bot_ticks_in_map_and_greets_nearby` | fail | fail | Bot behaviour, outside this campaign. Has failed EVERY sweep across four sessions. |
| `campaign_smoke` | **fail** 29.3 s | pass 19.8 s | **Load-sensitive**, and the timings are the proof — see below. |
| `player_sees_nearby_creatures` | **fail** 17.8 s | pass 3.4 s | **Load-sensitive**, bisected as pre-existing in the previous session. |
| `pull_command_makes_bot_engage_designated_target` | pass | **fail** | **Load-sensitive**, documented ~1-in-3, bot-scoped. |
| `thunderfury_jumps_only_its_debuff_to_the_second_enemy` | pass | **fail** 59.9 s | **Probabilistic** — a 19%-per-swing proc. |

**No new deterministic red.** Exactly one test fails both sweeps, and it is the long-standing
bot-scoped one. Every other failure appears in one sweep and passes the other, which is the
discrimination the two-sweep rule exists to produce.

The timings carry the argument better than the pass/fail does. `campaign_smoke` failed sweep A at
**29.3 s** — its documented in-sweep failure signature is 28.9 s — and passed sweep B at **19.8 s**,
against a documented solo time of 19.3 s. `player_sees_nearby_creatures` failed A at **17.8 s**, on the
~18 s deadline the previous session bisected, and passed B at **3.4 s**. Neither is answering wrongly;
both are running out of time under load.

This tree is the one where that mattered most. It changed totem pulse cadence by 2.2x, pet ability
cadence by 25%, melee swing timing, creature aggro against contested players, the visibility gate, the
summon regime across 176 content call sites, and the escort-script terminate polarity. A single sweep
on this tree would have been actively misleading.

Caveat on the record: sweep B lost 2 tests to a signal, so it is a 119-test sweep, not 121. Both sweeps
were run on the same frozen code tree (`d8f64073`; only `HANDOFF.md` differed between them, which is
documentation). If the next session wants a clean pair before trusting this on a live server, re-running
sweep B is cheap.

### The load-sensitive set — do not add these to the red list on one sweep

Three tests failed in sweep 1 and passed in sweep 2, on an identical tree:
`campaign_smoke`, `hunter_auto_shot_repeats_then_cancels`,
`thunderfury_jumps_only_its_debuff_to_the_second_enemy`. A fourth,
`blade_flurry_cleaves_onto_a_second_enemy`, failed the previous sweep and passed both of these.

They share one shape: an assertion that needs N server-driven events inside a fixed window, run
against 110 concurrent world boots. Each passes alone at a stable time and fails in-sweep at
roughly its timeout.

`campaign_smoke` is worth spelling out, because it is the canary and its failure reads exactly
like a real combat regression: *"the boar should take melee damage (timed out; last seen hp 42/42
alive true in_combat true level 1)"* — in combat, alive, HP never moved. It passes 3/3 alone at a
steady 19.3 s and failed in-sweep at 28.9 s.

Two changes that same day could have produced precisely that, and both were checked rather than
assumed:

- the **elemental melee full-resist→miss conversion** — ruled out by reading it: it returns early
  on `percent <= 0.0`, and a player's physical school strips to 0, so it is inert on that path;
- the **melee reach gate**, which became 3D for player-controlled attackers with a strict `<`. A
  z-offset that the old 2D gate admitted could exclude the swing, and "in combat, no damage" is
  what that looks like.

Sweep 2 distinguished them: `campaign_smoke` passed. If it had failed twice, the reach change was
the thing to bisect. Keep that reasoning — the next person to see this failure will reach for the
same two suspects.

**Rule this produced:** a single sweep can name a red set, but it cannot name a REGRESSION. Run the
second one before touching code.

**`deathknell_turn_in_quest_completes` is no longer red, and the reason is not a server fix.**
It passed in-sweep and 3/3 alone at ~3.1 s. It was attributed here to a typed-decode defect
tracked as `quests__QuestHandler#F5`. That attribution was wrong. Traced (see `TRIAGE_quests.md`):
two TEST-side commits closed it —

- `a27ae5c2` dropped a redundant `CMSG_QUESTGIVER_QUERY_QUEST`. Turning in 363 auto-opens 364 via
  `GetNextQuest` → `SendQuestGiverQuestDetails`, so the explicit query queued a duplicate frame.
- `fc3ea7d2` drained the whole church create burst.

The panic came from gtker's reader (`base.rs` `read_c_string_to_vec` stops at
`CSTRING_LARGEST_ALLOWED` = 256) meeting that duplicate frame — a defect in the test's client, not
in the server. `quests__QuestHandler#F5` therefore stays OPEN, re-aimed at three still-unverified
`SMSG_QUESTGIVER_QUEST_COMPLETE` divergences, and this table no longer claims the finding explains
the test.

The general lesson, now paid for twice: a test going green tells you nothing about which change
made it green. Go and find the commit.

`pull_command_makes_bot_engage_designated_target` (previously ~1-in-3 flaky) also passed this
sweep. One observation; it stays on the watch list rather than being declared fixed.

### `hunter_auto_shot_repeats_then_cancels` — measured, 2026-08-01

Suspected on `eb1d8379` (the combat/aura batch fixed aura 141 ammo haste, which feeds
`ranged_swing_interval` — the auto-shot re-fire path). **Refuted**, two ways:

| tree | runs alone | fail | rate |
|---|---|---|---|
| `725c1684` (contains `eb1d8379`) | 30 | 5 | 17 % |
| `eb1d8379~1` (without it) | 11 | 4 | 36 % |

The batch is not implicated; the failure rate is if anything *lower* with it (players gained base
resistance, so the hunter survives the fight longer — not significant at this n). The ammo-haste
change is also arithmetically inert here: the test hunter carries no aura 141, so
`combat_math::ranged_ammo_haste` returns `0` and `attack_haste_mult([0])` is exactly `1.0`.

**What actually fails.** Never the first shot — always a re-fire, and always because the server
*cancels* the loop. The test now records the opcodes it saw while waiting; two failure trails:

```
... SMSG_ATTACKSTART ... SMSG_ATTACKSTOP SMSG_ATTACKSTOP SMSG_SPELLNONMELEEDAMAGELOG
    SMSG_CANCEL_AUTO_REPEAT  <- then 40 s of nothing but SMSG_MONSTER_MOVE

... SMSG_ATTACKSWING_NOTINRANGE ... SMSG_CANCEL_AUTO_REPEAT SMSG_FORCE_MOVE_ROOT
    SMSG_DURABILITY_DAMAGE_DEATH  <- the level-1 hunter was killed by the mob it shot
```

The test picks whatever creature the login burst creates first, stands 12 yards from it, and asks
for three uninterrupted shots. That creature aggroes, walks, fights back and sometimes kills the
hunter — and `Unit::_UpdateAutoRepeatSpell` interrupts the loop on `!CanAttack(currTarget)` and on
the `SpellStart != SPELL_CAST_OK` (out of range) arm, so the cancel is *faithful*. The test is
measuring the ambient world, not the shot loop.

Fixing it means giving the test a target it controls, not widening the deadline — 40 s is already
four times the passing runtime (8.8-9.5 s). Tracked as `AUTOREPEAT_SHOT_LOOP#F3`.

`campaign_smoke` (added 2026-08-01) is the fast per-batch net: ~19 s, covers login, levelling,
spawn, engage, damage, combat, kill and teleport through the inspection service.

Anything else red is a regression. Compare the failing **set**, not the count.

## What this replaced

The suite carried an eight-test "known-red baseline" that was treated as environmental. It was not.
One was a real wire defect (zero-duration `SMSG_MONSTER_MOVE`), one was a real gameplay defect
(no-item quest turn-ins never offered the reward), and four were tests blaming the server for their
own setup:

- attacking a `HashSet`-ordered target that was sometimes an immune friendly NPC
- aiming a facing-gated Auto Shot 180° away from the target
- casting a spell the class does not start with
- waiting 15 s for the server's faithful 20 s logout countdown (twice)

The cost of a red baseline is exactly that: a genuine wire bug sat in it for weeks, indistinguishable
from noise nobody trusted.

## Contention

The `world-boot-e2e` group serialises tests **within** one nextest invocation, not across them. Two
concurrent `cargo nextest` runs still contend on world boots and produce spurious
`reading char create: early eof` failures. Run the suite alone.
