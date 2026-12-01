# dbtool

Offline database tooling for OMaNGOS. Four subcommands:

- **`schema`** — transpile a cmangos MySQL schema into a Postgres migration (run rarely; output is
  committed).
- **`import`** — consolidate the `cmangos/classic-db` content in MariaDB and load it into Postgres
  (run whenever you adopt a new classic-db revision).
- **`bootstrap`** — seed the realm DB with a GM account and a realm so a client can log in (run once
  on a fresh dev database; safe to re-run to reset a login).
- **`migrate-players`** — carry accounts and characters over from an existing CMaNGOS realm (run once,
  at cutover). This is **player data, not content**: it never touches the world tables, and `import`
  never touches player tables.

It shells out to the `mariadb` and `psql` clients (as cmangos's own installer does), so it stays a
thin, synchronous orchestrator around a tested value-mapping core.

## Prerequisites

- The `mariadb` and `psql` client binaries on `PATH`.
- The dev databases running (`docker compose up -d postgres mariadb`): Postgres 18 and a dev-only
  MariaDB, both with database/user/password `mangos` (MariaDB root password `toor`).
- A checkout of `cmangos/classic-db` (for `import`) — e.g.
  `../classic-db`.

> Connect to Postgres with `--pg-host 127.0.0.1`: `localhost` resolves to IPv6 (`::1`), which the
> compose Postgres (bound on IPv4) refuses.

## `dbtool schema` — MySQL → Postgres transpiler

Parses `CREATE TABLE`s (via `sqlparser`, tolerating mysqldump noise) and emits Postgres DDL into a
target schema, applying: unsigned widening (`u8`→`smallint`, `u16`/`u24`→`integer`,
`u32`/`u64`→`bigint`), `AUTO_INCREMENT`/`ENGINE`/`CHARSET`/`COMMENT` stripping, `bit(1)`→`boolean`,
`decimal`→`numeric`, inline `KEY`→separate `CREATE INDEX`, and lower-cased+quoted identifiers. It
**fails loudly** on any construct it does not yet handle.

```
dbtool schema <input.sql> [--schema <name>] [-o <output.sql>]
```

- `<input.sql>` — a MySQL schema file.
- `--schema` — target Postgres schema (default `vanilla`; the world content schema is per-expansion).
- `-o, --output` — write to a file (otherwise stdout).

**The world schema is generated from the *consolidated* classic-db structure**, not the core's
`sql/base/mangos.sql` (which is ~30 tables short). After an `import` consolidation, regenerate it with:

```sh
MYSQL_PWD=mangos mariadb-dump -h 127.0.0.1 -P 3306 -u mangos --no-data --skip-comments \
  --skip-add-drop-table mangos > /tmp/world_structure.sql
dbtool schema /tmp/world_structure.sql --schema vanilla \
  -o crates/db/migrations/vanilla/0001_initial_schema.sql
```

## `dbtool import` — load classic-db content into Postgres

1. **Consolidate**: applies classic-db's base dump and its numbered update files, in order, to MariaDB
   (delegating REPLACE/ALTER/ordering to upstream's own SQL). Skip with `--skip-consolidate` if MariaDB
   already holds the head-state content. The OMaNGOS content fixes go on top, then the playerbots
   checkout's bot text catalog (`--playerbots <path>`, default `../playerbots` next to this repo:
   `sql/world/ai_playerbot_texts.sql` → `ai_playerbot_texts` + `ai_playerbot_texts_chance`, every
   category). A missing checkout only warns — the bots then speak their small embedded catalog.
   The same file's `ai_playerbot_help_texts` has no reader and is not loaded.
2. **Load**: streams each table from MariaDB through the value mapper into Postgres `COPY`. The mapper
   reinterprets `bigint unsigned` bits as `i64`, maps `bit(1)`→`boolean`, and fixes the two ways
   `mariadb --batch` differs from COPY text (it prints `NULL` literally, and leaves carriage returns
   raw). Each table is truncated first, so the load is idempotent.

```
dbtool import --classic-db <path> [--playerbots <path>] [--schema vanilla] [--skip-consolidate]
              [--mysql-host 127.0.0.1] [--mysql-port 3306] [--mysql-user mangos]
              [--mysql-database mangos] [--pg-host 127.0.0.1] [--pg-port 5432]
              [--pg-user mangos] [--pg-database mangos]
```

Passwords come from `MYSQL_PWD` / `PGPASSWORD` (or `--mysql-password` / `--pg-password`) and are passed
to the clients via the environment, never on the command line.

## `dbtool bootstrap` — seed a login

Ensures the `realm` schema exists (applies the committed realm migrations), then **upserts** a single
GM account and registers a realm in `realm.list`. Credentials are derived with the same SRP6 path
realmd verifies against; the salt and verifier are stored little-endian as `bytea`. It is idempotent:
re-running with the same `--username` resets that account's password and security level, and re-running
with the same `--realm-name` updates its address/port.

```
dbtool bootstrap --username <name> --password <pass> [--gm-level 3]
                 [--realm-name MaNGOS] [--realm-address 127.0.0.1] [--realm-port 8085]
                 [--pg-host 127.0.0.1] [--pg-port 5432] [--pg-user mangos] [--pg-database mangos]
```

- `--gm-level` — `0` player, `1` moderator, `2` game master, `3` administrator (default).
- The realm `--realm-address`/`--realm-port` are what the **client** connects to for the world server.
- The Postgres password comes from `PGPASSWORD` (or `--pg-password`), never on the command line.

```sh
docker compose up -d postgres
dbtool bootstrap --username admin --password changeme   # now log in with ADMIN / changeme
```

## `dbtool migrate-players` — migrate a CMaNGOS realm's players

Moves real players — accounts, characters, bags, banks, mail, guilds, pets, auctions — from a
CMaNGOS realm into OMaNGOS. Playerbots are left behind.

```
dbtool migrate-players [--source-host ...] [--pg-host ...] [--dry-run] [--truncate]
                       [--allow-content-drift] [--report <path>] [--yes]
```

- `--source-realmd-db` (default `realmd`) / `--source-characters-db` (default `classic_characters`) —
  CMaNGOS splits accounts and characters across two databases, and one `realmd` is typically shared
  by several expansions. Name the pair for the realm you are migrating.
- `--dry-run` — do every read, resolution and check, print the plan, write nothing.
- `--truncate` — **destructive**: delete ALL existing player data first, bots included. Guarded by a
  typed `TRUNCATE` confirmation.
- `--allow-content-drift` — drop rows referencing content the target world DB lacks, instead of
  refusing to run.
- `--report` — where the run report lands (default `migration-report.md`).

Passwords come from `MYSQL_PWD` / `PGPASSWORD` so they never reach the process arguments.

### Who is migrated

An account is in scope when it has **at least one row in `realmd.account_logons`** — evidence a
human actually logged in. Name patterns are not the filter: `ai_playerbot_random_bots` in particular
lists genuine player alts the bot system was driving, and filtering on it would delete real
characters. The `RNDBOT` count is reported alongside as a cross-check only.

### What it does about the schema differences

The target is a remodel of CMaNGOS's schema, not a rename of it. Every transform is listed in
`docs/porting/MAPPING.md`; the ones most likely to surprise:

- `character_inventory.bag` **changes meaning** — upstream stores the container's item guid, this
  port stores the container's slot.
- `power1..power5` collapses to one column; `enchantments` and `charges` decompose into typed ones.
- `item_text`, `mail_items`, `character_homebind`, `character_tutorial` and `pet_aura` have no
  counterpart.

Anything that cannot be represented is **dropped and named in the report** rather than silently lost.

### Safety properties

- Everything from the truncate onward runs in **one transaction**. Any failure — including a failed
  reconciliation — leaves the target exactly as it was.
- Stage 1 accumulates every problem and reports them together, rather than failing on the first.
- Stage 11 re-reads both databases and compares per-character item, inventory, money, skill, guild,
  pet and mail counts. An unexplained delta rolls the migration back.

> **Stop the world server first.** Item, mail, auction and pet ids come from in-process counters
> seeded from `MAX(...)` at boot, not from database sequences, so a running server keeps issuing ids
> from its stale seed and will overwrite migrated rows. The tool warns and proceeds; the warning is
> not decorative.

### Cutover runbook

```
# 1. Freeze the source: stop the old CMaNGOS realm.
#    Anything played after this point is lost.

# 2. Snapshot it.
mysqldump -h <old-host> -u mangos -p --databases realmd classic_characters > cmangos-snapshot.sql

# 3. Restore into the dev MariaDB and rehearse as often as you like.
docker compose up -d mariadb
mysql -h 127.0.0.1 -u root -ptoor < cmangos-snapshot.sql
cargo run -p dbtool -- migrate-players --source-host 127.0.0.1 --dry-run

# 4. Stop the world server, then migrate for real.
cargo run -p dbtool -- migrate-players --source-host 127.0.0.1

# 5. Read the report, then log in as a migrated character and check bags, bank, mail and guild.
```

### Cutting over production

Production runs on a different host, database and role than the dev defaults (`localhost/mangos`),
so every `--pg-*` flag has to be given. Take `--pg-password` from `PGPASSWORD` rather than argv.

`--truncate` is the intended path when the target holds only test characters: it wipes the target's
player data wholesale, which removes the name collisions a merge would abort on. Read the wipe
scope below before running it — it reaches past `realm` and `vanilla`.

```sh
# 1. Freeze the source and stop OMaNGOS's world server.
#    The world server is not optional: it issues item/mail/auction/pet ids from in-process counters
#    seeded at boot, and would overwrite migrated rows using its stale seed.

# 2. Back up the target. --truncate cannot be undone and the whole run is one transaction, so this
#    is the only rollback that exists.
PGPASSWORD=... pg_dump -h <prod-host> -U omangos -d omangos -Fc -f omangos-pre-migration.dump

# 3. Rehearse against prod without writing. Pre-flight, drift and the plan all run.
PGPASSWORD=... MYSQL_PWD=... cargo run -p dbtool -- migrate-players \
    --source-host <old-host> \
    --pg-host <prod-host> --pg-user omangos --pg-database omangos \
    --truncate --dry-run

# 4. For real. The gate demands the word TRUNCATE typed in full.
PGPASSWORD=... MYSQL_PWD=... cargo run -p dbtool -- migrate-players \
    --source-host <old-host> \
    --pg-host <prod-host> --pg-user omangos --pg-database omangos \
    --truncate

# 5. Start the world server, read the report, log in as a migrated character.
```

**What `--truncate` wipes.** Every player table in `realm` and `vanilla` — accounts, characters,
items, inventory, mail, guilds, auctions, pets, corpses, GM tickets — bots included, with
`RESTART IDENTITY` so migrated characters are issued guids from 1 upward. It then clears two things
`TRUNCATE ... CASCADE` cannot reach, because Postgres does not see either as a referencing table:

- `plugins.kv` rows keyed `char:<guid>` are **deleted**. That key is text, so there is no foreign
  key to cascade along. The permanent ruleset (Normal/Boosted/Hardcore/Self-Found) lives here, and a
  survivor would be inherited by whichever migrated player is issued that guid next — handing
  someone permadeath they never chose.
- `support.bug_report.character_guid` and `.account_id` are **zeroed**, since both are `NOT NULL`
  integers with no foreign key. The report text and `character_name` are kept, which is what triage
  reads.

Content (`vanilla.item_template`, `creature_template`, …) is never touched.

## Typical end-to-end workflow

```sh
docker compose up -d postgres mariadb
DB=../classic-db

# 1. Consolidate + load content (also leaves MariaDB at head-state for schema regen).
dbtool import --classic-db "$DB" --pg-host 127.0.0.1

# 2. (Only if the structure changed) regenerate the committed world schema, then re-apply it and
#    re-load with --skip-consolidate. See the `schema` section above.
```

The `realm` and `vanilla` schemas are applied via the committed `sqlx` migrations
(`crates/db/migrations`); `dbtool` only handles the world *content*.
