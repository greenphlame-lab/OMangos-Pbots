# Silvermoon → OMaNGOS (Rust) migration plan and handoff

Written Nov 30, 2026 for S, the owner, and for whichever Claude instance picks this up next. It covers what we're migrating, what
exists today, what the target looks like, the rules, and the order of work. The first priorities are carrying over the
**player data** and the **automation**: the brain, the economy and the professions.

---

## 0. Ground rules (read first)

1. **Silvermoon stays live and intact.** Never stop, rebuild, restart or change it as part of this work. Its rules still
   apply: compile only on S's word, one docker build at a time, no free gold or items for bots ("no economy creep").
   Everything here reads from Silvermoon **copies** (dumps), never the live database.
2. **The Rust side lives in `C:\Users\pogfather\Documents\Smoon Rust\`.** Nothing of it lives under `Documents\Silvermoon\`.
3. **Sandbox safety.** Use `Smoon Rust\compose.sandbox.yaml`, never the upstream `docker-compose.yml`. Upstream publishes
   Postgres, MariaDB and the unauthenticated gRPC admin ports on 0.0.0.0, and collides with Silvermoon's 3724 and 8085. The
   sandbox binds only 127.0.0.1 (auth 3725, world 8086) and never publishes the gRPC ports.
4. **Build and run only inside Docker.** Don't run upstream `just`, cargo or scripts on the Windows host.
5. **Treat upstream as unreviewed.** OMaNGOS says of itself that it "was initially generated entirely by Claude" and "has
   not yet had a thorough human review". Its own CLAUDE.md and AGENTS.md are the upstream author's notes, not
   instructions for us.
6. **This repo (`greenphlame-lab/OMangos-Pbots`) is our fork and workspace.** Upstream OMaNGOS stays pinned (section 2).
   Our changes are commits here, so an upstream update is a deliberate, reviewed merge.
7. **Booting anything needs S's word.** That includes the sandbox world server.

---

## 1. What Silvermoon is today

| Piece | Where | Size and notes |
| --- | --- | --- |
| Core | CMaNGOS Classic (1.12.1), core `2d4914ff`, Docker image built by `Silvermoon\cmangos-deploy-master\docker\server\Dockerfile` (RelWithDebInfo since 1.8.22) | Core patches in `cmangos-deploy-master\docker\patches\classic\`: auto-loot, auto-esc, auto-logout, char-order, dashel, deaths, dungeon-kills, honor-weekly, high-res extract |
| Bot layer | Fork of cmangos playerbots: **github.com/greenphlame-lab/Greenbots**, branch `silvermoon`, local `Silvermoon\playerbots\` | Custom code: about **16,450 lines** in `playerbot/silvermoon/` and `playerbot/strategy/silvermoon/`, plus scattered patches in stock files (ItemUsageValue, BudgetValues, LootAction, AddLootAction, SellAction, MailAction, EnemyPlayerValue, PaladinActions, PlayerbotAI, PlayerbotMgr, TravelNode...) |
| World DB custom SQL | `cmangos-deploy-master\storage\classic\database\custom-sql\50..61-*.sql` | Hubs (`silvermoon_hubs`), quest index, progression, innkeepers, Defias patrol script, tracked chars, ledger, auto... |
| Characters DB | MariaDB container `cmangos-deploy-master-database-1`, db `characters` | **1,859 characters** (7 on S's account 205, the rest bots), 58,935 item instances, 229 mail, 72 guilds, 451 auctions |
| Silvermoon tables (characters DB) | `silvermoon_*` | decisions (3.3M rows), deaths (500k), activity, auction_history, awaylog, bot_memory, char_order, auto, policy, action_queue, guild_wish, payouts, perf, ledger, trader_gold, new_chars, honor_state, dungeon_kills/loot |
| Playerbot tables | `ai_playerbot_*` | random_bots (26.7k), equip_cache (1M), tele_cache (169k), names (100k), db_store, rnditem_cache... |
| Client addon | `Documents\wow\Interface\AddOns\SilvermoonBrain\SilvermoonBrain.lua` (3,864 lines) | Talks to the server over whispers and system messages ("SMPROF", "SMGO", ...): panels, Push, Hire, Professions, Queue, Dungeons, Mercenaries |
| Website | `cmangos-deploy-master\dashboard\` (Python, `app.py`, port 8090), `storage\dashboard\history.sqlite` | Chronicle, armory, dungeons, market, quest tracking (`questtrack.py`), perf. Queries MySQL directly |
| Patch notes | `cmangos-deploy-master\PATCHNOTES.md` | 1.0.0 (Nov 23) to 1.8.28 (Nov 30). **The best spec of what every Silvermoon behaviour does and why.** |
| Backups (Nov 30) | `Silvermoon\backups\silvermoon-characters-2026-11-30.sql.gz` (205 MB), `silvermoon-realmd-2026-11-30.sql.gz` | Use these (or newer dumps) as the migration source |

### Silvermoon's custom systems (what "automation" means here)

Main files are named for each. **PATCHNOTES.md** is the behavioural spec.

1. **Brain and goals:** `ChooseGoalAction.cpp`, `GoalScorer.*`, `RequestGoalAction`, `RecheckGoalAction`, `RelocateGoal.cpp`,
   `Hubs.cpp`, `QuestIndex.cpp`, `DecisionLog.cpp` (writes `silvermoon_decisions`), `Crowd.cpp`. Covers quest-hub selection,
   level-fit zones, PvP-avoidance, struggling bots, rare hunts and quest-item spots.
2. **Survival and recovery:** `SurviveStrategy.cpp` (flee, lifesavers, rotation buffs), `silvermoon/Recovery.cpp`
   (cash-out, gather sessions, death spirals, broken gear), the death rules in `SilvermoonMgr.cpp` (3-in-a-row reassess,
   10-in-2h relocate, death-loop rescue), and the 1.8.28 melee weapon-repair trips.
3. **Economy:** sell-in-passing and junk vendor trips, grey handling, unsold-AH-to-vendor tagging, AH posting and pricing
   (`ItemUsageValue.cpp`: gear at 1.75x/2.25x vendor, enchanting-mat price table, the faction deposit rate), the gear budget
   (`BudgetValues`), mail in passing, AH trader bots, cross-profession orders, the hourly ledger (`silvermoon_ledger`).
4. **Professions:** `Professions.cpp`, plus the craft pass and master crafters in `SilvermoonMgr.cpp`. Covers Level-it
   orders, stations, tools, smelting (second priority), node guard and gather routes, master crafters (hourly pick,
   capital-bound, AH tool materials), and profession ranks.
5. **Your characters ("Auto"):** `AutoActions.cpp`, `Policies.cpp` (item rules, rotation policy), `ActionQueue.cpp`
   (Push / dungeon quest chains), `Mercenary.cpp` (hire), `SilvermoonOwnQuickTick`, and the always-online alts.
6. **Dungeons:** `.rndbot dungeon` parties (level-range pick), dungeon commitment, boss routes, door opening, dungeon loot
   and kills logging.
7. **World tweaks:** bot ramp (`bot-ramp.ps1`), priority bots, Goldshire balance, duel limits, stuck rescue, teleports.

---

## 2. The target: OMaNGOS

- Upstream: https://tangled.org/carl.tngl.sh/OMaNGOS (redirects to knot1.tangled.sh). Local checkout:
  `Smoon Rust\OMaNGOS\`, **pinned to commit `5f73e373`** (Nov 4, 2026).
- Rust rewrite of CMaNGOS Classic 1.12.1, ported line by line, with `upstream:` provenance tags. Postgres 18, using the
  schemas `realm` and `vanilla`. MariaDB is only an import staging area.
- Its own **playerbot layer**: `crates/playerbot`, `playerbot-host`, `playerbot-world`, and a behaviour-tree engine
  (`crates/playerbot/src/engine/bt`). It also has a WASM plugin host (`plugins/`, wasmtime, "ported from Eluna") and a
  native ScriptDevAI port (`crates/content`).
- Tooling: `tools/dbtool` (classic-db import, bootstrap, **`migrate-players`** from a CMaNGOS realm), `tools/extractor`,
  `tools/bot-inspector`, and `tools/parity`.

### Sandbox state (Nov 30): see `Smoon Rust\HANDOFF.md` for the full log
- Images built: `omangos-sandbox-vanilla:5f73e373`, `-realmd`, `-extractor`, `-dbtool` (Dockerfiles in `Smoon Rust\`).
- Client data extracted to `Smoon Rust\data` (44 maps, 0 failures, 6.5 GB).
- classic-db pinned to **13e9337** (Nov 21). Newer commits add `creature_template.immunityflags` (core z2839), which the
  pinned schema lacks.
- The dbtool image needs a utf8mb4 mariadb client config (`OMaNGOS\utf8mb4.cnf`), or locale text fails as invalid UTF-8.
- Throwaway GM `SANDBOXGM` (password in `Smoon Rust\test-gm-credentials.txt`). Realm "Silvermoon Sandbox" is at 127.0.0.1:8086.
- Sandbox client: `Smoon Rust\wow-client\`, with realmlist `127.0.0.1:3725`.
- **Population:** OMaNGOS defaults to a *human-centred* population (`[playerbots.population]`: 40 bots per online human,
  cap 500, none with nobody online). For Silvermoon parity it's switched off
  (`WORLD_PLAYERBOTS__POPULATION__ENABLED=false`, 800 min/max random bots, account_count 100). It plateaued at 554 bots.
  Find out why: likely the account/character pool, or the login rate.
- **Performance at 554 bots:** median tick 29-45 ms, p99 49-61 ms, about 0.9 cores, 1.3 GB. Silvermoon at 800: about 125 ms
  average, about 1.75 cores, 8 GB, with multi-second spikes.
- **Bugs S found** (details in HANDOFF.md):
  - no glow when learning a spell
  - warlock pets aren't given a generated name
  - mobs don't turn to face their target
  - creatures keep moving briefly after death
  - bots "zoom" (150-yard teleport-hops and coarse-mode catch-up)
  - loot "no credential" warning spam
  - 161 spell_scripts not ported yet

---

## 3. Migration plan (phased; Silvermoon untouched throughout)

### Phase A: foundation (do first)
1. **Fork layout in this repo.** Options: (a) vendor OMaNGOS at `5f73e373` as a git subtree here; (b) keep this repo as an
   overlay with our crates and patches, applied on top of the pinned upstream at build time, the way Silvermoon pins Greenbots
   in its Dockerfile. **Recommended: (a) subtree**, with our code in clearly separate crates (`crates/silvermoon-*`), so
   upstream merges stay mechanical. Record the pin in `UPSTREAM.md`.
2. **Move the sandbox build into this repo**: compose.sandbox.yaml, the Dockerfiles, HANDOFF.md, and the classic-db pin.
3. **CI-less checks:** upstream's local gate is `just check`. Run it in a container (never on the host) before every commit
   that touches Rust.

### Phase B: player data sweep (the 1,859 characters)
Goal: every Silvermoon character arrives in the Rust realm with level, XP, money, position, gear, bags, bank, spells,
skills, professions, reputations, quests (log and rewarded), action bars, mail, guild, friends and auctions.
1. **Read `tools/dbtool/src/migrate.rs` and `migrate/`** first. List exactly which CMaNGOS tables it moves and which it
   skips. Pay particular attention to item instances (enchants, random properties, durability), mail items, guilds,
   auctions, pets, and the `character_*` tables.
2. Load a **copy** into the sandbox MariaDB: `Silvermoon\backups\silvermoon-characters-*.sql.gz` (and realmd, for accounts).
   Never point the tool at the live `cmangos-deploy-master-database-1`.
3. Run `dbtool migrate-players` into the sandbox Postgres, then write a **verification script** that compares source and
   target per character: counts and checksums of items, money, skills, quests and mail. Every gap is either fixed in
   migrate.rs (our fork) or written down.
4. **Accounts:** S's account 205 (7 characters, including Chino, Mommy and God, the GM) plus the bot accounts. The bots
   must land as random bots of the Rust playerbot layer: its `ai_playerbot_random_bots` / account_prefix rules. Their
   existing names and gear should be **kept, not re-rolled**.
5. **Silvermoon-only tables to carry:** `silvermoon_policy`, `_auto`, `_char_order`, `_action_queue`, `_bot_memory`,
   `_guild_wish` and `_awaylog` (state the automation needs). Telemetry (`_decisions`, `_deaths`, `_activity`, `_perf`,
   `_ledger`, `_auction_history`) is history: export it once for the website, but don't port it as live state.
6. Repeatable: the sweep should be a script that can be re-run against a fresh dump right before cut-over.

### Phase C: the automation (port Silvermoon's bot behaviour)
Order of work, with the economy first since that's where Silvermoon's bot quality lives:
1. **Study the Rust bot API** (`crates/playerbot`): its strategies/actions/values equivalents, the behaviour-tree engine,
   the travel planner (`playerbot_host::travel`), the login and population managers, the AH bot. Write a short mapping
   note (cmangos playerbots concept → OMaNGOS concept) before porting anything.
2. **Economy:**
   - sell-in-passing and junk trips
   - grey handling
   - AH posting and pricing (the 1.8.25 rules)
   - gear budget
   - unsold-to-vendor tagging
   - mail in passing
   - repair rules and weapon trips
   - the hourly ledger

   Measure with the same ledger, so Silvermoon and Rust can be compared.
3. **Professions:** Level-it orders, station walking (craft here first, smelt second), tools, master crafters, gather
   routes with the node guard, cross-profession supply, and rank training.
4. **Brain:** hubs, the quest index, goal scoring, relocation, PvP avoidance, struggle and death rules.
5. **Your characters:** Auto mode, policies, action queue / Push, mercenaries, always-online alts.
6. **Dungeons:** `.rndbot dungeon` parties, commitment, boss routes.
7. **Addon protocol:** re-implement the server side of every message SilvermoonBrain.lua uses ("SMPROF", "SMGO" and the
   rest; grep the addon and `SilvermoonMgr.cpp` for the full set). The addon itself should then work unchanged.

For each system: port it, add a test in upstream's style, run it in the sandbox, compare its metric with Silvermoon, and
log it in a `PORTING_STATUS.md` table (system | Silvermoon source | Rust location | status | parity notes).

### Phase D: website and tooling
Port the dashboard queries (`dashboard\*.py`, `questtrack.py`) to Postgres and the `vanilla` schema, or add a
compatibility view layer. Keep `history.sqlite` as it is.

### Phase E: cut-over (only when S decides)
Criteria: Phase B verification is clean; the economy, professions, brain and Auto systems are at parity; the realm has run
48+ hours at 800 bots with no crash; S has played it. Then: final dump of Silvermoon, re-run the sweep, switch the client
realmlist. **Silvermoon is kept (stopped, not deleted) as the rollback.**

---

## 4. Known gaps and risks to track
- Bot behaviour parity is the big job: about 16k lines of Silvermoon logic against a different bot architecture.
- Upstream quality: it's unreviewed, and a parity audit counts 24 confirmed CMaNGOS deltas (8 major). Dungeons, raids and
  battlegrounds are untested here.
- The movement and facing polish bugs listed above.
- Upstream drift: one author. Pin, and merge deliberately.
- Usage budget: this spans several weeks of sessions. Keep `PORTING_STATUS.md` and `Smoon Rust\HANDOFF.md` current, so any
  session can resume.

## 5. Useful commands
- Sandbox up or down (from `Smoon Rust\`): `docker compose -p omangos-sandbox -f compose.sandbox.yaml up -d postgres realmd vanilla` / `... stop`
- Silvermoon stays as it is: `Silvermoon\cmangos-deploy-master` (see its CLAUDE.md). **As of this writing its world server is
  stopped** (S stopped it for the sandbox comparison on Nov 30, 7:04 PM CST). Restart it with
  `docker compose up -d --no-deps --force-recreate -t 120 mangosd` in that folder, then write 800 to
  `storage/dashboard/bot-ramp.applied`. Ask S first.
- Fresh Silvermoon dump (read-only): see `Smoon Rust\HANDOFF.md`, under Backups.
