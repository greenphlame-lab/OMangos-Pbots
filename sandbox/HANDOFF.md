> **Moved into the repo (Dec 1, 2026):** the sandbox build now lives in `Smoon Rust\OMangos-Pbots\`. Run compose from the
> repo root (`docker compose -p omangos-sandbox -f compose.sandbox.yaml ...`); the build context is `./omangos` (the pinned
> subtree) and client data is still `Smoon Rust\data` (mounted as `../data`). Dockerfiles are in `sandbox/`. Image tags,
> project, network and volume names are unchanged. The old copies in `Smoon Rust\` (and `Smoon Rust\OMaNGOS\`) stay as they
> were until the repo build is confirmed. Paths below that say `Smoon Rust\compose.sandbox.yaml` or `./OMaNGOS` are the old layout.

# OMaNGOS side realm: handoff notes

S asked for this on Nov 30, 2026: set up an OMaNGOS (Rust port of CMaNGOS Classic) side realm in the safest way possible. The rules are:
- don't touch the live Silvermoon CMaNGOS stack
- don't boot the server yet
- if usage runs out, leave notes here so someone can continue

## Safety rules (keep these)
- Everything lives in `C:\Users\pogfather\Documents\Smoon Rust\`, and nothing outside it is modified.
- The live stack in `..\cmangos-deploy-master` is never touched: no shared Docker network, volumes, ports or databases.
- Code is pinned to one commit (below), so we never pull an unreviewed new HEAD.
- Build and run only inside Docker. Don't run its `just` recipes, cargo or scripts on Windows directly.
- Bind all published ports to 127.0.0.1. Never publish the gRPC admin port, which is unauthenticated per the README.
- The WoW client folder is only ever mounted read-only, and only for the extractor.
- Its own Postgres and MariaDB containers live on a separate compose project (`omangos`) with separate named volumes.
- Use throwaway passwords. Never reuse real ones.

## Pinned source
- Repo: https://tangled.org/carl.tngl.sh/OMaNGOS (redirects to knot1.tangled.sh)
- Pinned commit: `5f73e373406a83dc6d7374afcda120db4e7cbd59` (main, Nov 30, 2026)
- Local checkout: `Smoon Rust\OMaNGOS\` (detached at that commit)

## Moved (Nov 30, 6:25 PM CST; S: "segment the directory from Silvermoon into a separate folder called Smoon Rust")
- Everything now lives in `C:\Users\pogfather\Documents\Smoon Rust\` (was `Documents\Silvermoon\omangos-sandbox`).
  The compose project name (`omangos-sandbox`), network and volume names didn't change, and the compose file uses relative
  paths, so run it from this folder exactly as before.
- Quote paths in `docker run -v` because of the space, e.g. `-v "C:\Users\pogfather\Documents\Smoon Rust\data:/data:ro"`.
- Backups:
  - `Smoon Rust\backups\omangos-postgres-2026-11-30.dump`: pg_dump -Fc of the sandbox Postgres (world content and the
    SANDBOXGM realm). Restore with pg_restore into the sandbox postgres container.
  - Silvermoon, a read-only safety copy taken before any migration experiments:
    `Documents\Silvermoon\backups\silvermoon-characters-2026-11-30.sql.gz` (205 MB) and `silvermoon-realmd-2026-11-30.sql.gz`.
    Load these into the SANDBOX MariaDB for `dbtool migrate-players`. Never restore them over the live database.

## Progress log
- [x] Sandbox folder and this note
- [x] Cloned at the pinned commit (588 MB with vendor/). Commit date 2026-11-04: "parity: record the fifty-fifth gap follow-up..."
- [x] Reviewed Dockerfiles, upstream compose, .cargo/config.toml and the 4 build.rs files (findings below)
- [x] Wrote `compose.sandbox.yaml` (validated with `docker compose config`). No port clashes with Silvermoon (it uses 3724, 8085, 127.0.0.1:8090).
- [x] World image built: `omangos-sandbox-vanilla:5f73e373` (77 MB). Log in `build-vanilla.log`.
- [x] realmd image built: `omangos-sandbox-realmd:5f73e373` (13 MB). Log in `build-realmd.log`.
      As of Nov 30, 2:5x PM CST: both images are built, NO omangos containers exist, and nothing has been started.
- [x] Extraction DONE (Nov 30, 2:43 to 3:02 PM CST, 6 threads): 44 maps, 0 failed. data/dbc 28M, maps 475M, nav 6.0G.
      The note about no per-locale DBC is expected for this client.
- [x] dbtool image `omangos-sandbox-dbtool:5f73e373` built. classic-db cloned at 04bc476 (2026-11-27, 120 MB).
- [x] postgres and mariadb started (sandbox only, not published to the host: ports show as container-only).
- NOTE: the first import failed on schema drift. classic-db HEAD (Nov 27) adds core revisions z2837 and z2839
  (creature_template.immunityflags), which the pinned OMaNGOS schema doesn't have yet. classic-db is now checked out at
  13e9337 (2026-11-21), the last commit before those. Keep that pin while OMaNGOS stays on 5f73e373.
- NOTE: the second import failed with "stream did not contain valid UTF-8" on broadcast_text_locale. The Ubuntu mariadb
  client in the dbtool image defaults to latin1. `Dockerfile.dbtool` now writes a utf8mb4 client config, and the image was
  rebuilt.
- [x] IMPORT COMPLETE (Nov 30, 3:12 PM CST): 195 tables loaded into the sandbox Postgres `vanilla` schema, post-load SQL
      applied, and the bot text catalog taken from S's playerbots checkout (mounted read-only).
- [x] Bootstrapped a throwaway GM, SANDBOXGM, level 3. The password is in `Smoon Rust\test-gm-credentials.txt` (sandbox only).
      Realm "Silvermoon Sandbox" is registered at 127.0.0.1:8086.
- [x] Sandbox DBs stopped again (`compose stop`). Data stays in the omangos_pgdata and omangos_mariadata volumes, and no
      omangos container is running.
- [x] Sandbox client: `C:\Users\pogfather\Documents\Smoon Rust\wow-client\` (a copy of S's client without WDB; it was briefly
      at Documents\wow-sandbox). realmlist.wtf and WTF\Config.wtf point at 127.0.0.1:3725, with realm name "Silvermoon Sandbox".
      S's `Documents\wow` is untouched.
- [x] BOOTED on S's word (Nov 30, 6:30 PM CST): `up -d postgres realmd vanilla`. The world server was listening at 6:31:40 PM
      (about 40 seconds to boot), bots auto-populating, 161 spell_scripts not yet ported (expected, per their log).
      Stop it with: `docker compose -p omangos-sandbox -f compose.sandbox.yaml stop`
- [ ] (old) NEXT, on S's word only: `docker compose -p omangos-sandbox -f compose.sandbox.yaml up -d postgres realmd vanilla`,
      then in the WoW client `set realmlist 127.0.0.1:3725` (S's realmlist.wtf points at Silvermoon; back it up first or
      use a second client copy) and log in as SANDBOXGM.
      Bots: WORLD_PLAYERBOTS__ENABLED is true in the compose file. Check docs/config/world.example.toml in the checkout for
      the bot-count setting before the first boot, and start small.
- [ ] Optional later: copy Silvermoon characters with `dbtool migrate-players` from a mysqldump COPY loaded into the sandbox
      mariadb. Never the live DB.
- (history) Import re-running (fourth try) with the utf8mb4 client config. The third try's Dockerfile edit was malformed and didn't
  build. The config now lives in `OMaNGOS\utf8mb4.cnf` (an untracked file added to the pinned checkout, since it's in the build
  context) and is COPY'd to /etc/mysql/conf.d. Log: `import.log`. If it's interrupted, re-run the command below. If MariaDB already
      holds the consolidated content, add `--skip-consolidate`.
- [ ] Import command: Start only the two DBs: `docker compose -p omangos-sandbox -f compose.sandbox.yaml up -d postgres mariadb`
      (neither is published to the host). Then:
      `docker run --rm --network omangos-sandbox-net -e MYSQL_PWD=sandbox-only-change-me -e PGPASSWORD=sandbox-only-change-me
       -v "C:\Users\pogfather\Documents\Smoon Rust\classic-db:/classic-db:ro" -v "C:\Users\pogfather\Documents\Silvermoon\playerbots:/playerbots:ro"
       omangos-sandbox-dbtool:5f73e373 import --classic-db /classic-db --schema vanilla --mysql-host mariadb --pg-host postgres`
      (check `dbtool import --help` for the pg password flag/env name; /playerbots is optional: it's the bot text catalog).
- (old note) Extract client data into `Smoon Rust\data`. The client is at `C:\Users\pogfather\Documents\wow` (S, Nov 30).
      Extractor image: `Dockerfile.extractor` (sandbox folder), built with
      `docker build -f Dockerfile.extractor -t omangos-sandbox-extractor:5f73e373 ./OMaNGOS` (log `build-extractor.log`).
      Run it with no network, client read-only:
      `docker run --rm --network none -v "C:\Users\pogfather\Documents\wow:/client:ro" -v "C:\Users\pogfather\Documents\Smoon Rust\data:/data" omangos-sandbox-extractor:5f73e373 all --client /client --out /data`
      (log to `extract.log`). Expected output: data/dbc, data/cameras, data/maps, data/nav.
- [ ] Import classic-db: start only postgres and mariadb (`up -d postgres mariadb`), then run `dbtool import` in a container
      on `omangos-sandbox-net`. Needs a cmangos classic-db checkout (`CLASSIC_DB=`).
- [ ] `dbtool bootstrap` a throwaway GM account and realm #1. Set the realm address to 127.0.0.1:8086.
- [ ] Optional: `dbtool migrate-players` from a COPY of Silvermoon's characters (dump with mysqldump, load into the sandbox
      MariaDB). Never point it at the live database.
- [ ] Boot realmd and vanilla ONLY on S's word. Client: `set realmlist 127.0.0.1:3725`.

## Findings
- Upstream `docker-compose.yml` is NOT safe to use as-is here. It publishes Postgres 5432, MariaDB 3306, auth 3724 and
  world 8085 on 0.0.0.0 (the last two clash with Silvermoon), and it binds both unauthenticated gRPC admin ports on 0.0.0.0
  (50051, 50052). Use `compose.sandbox.yaml` only.
- Dockerfiles: a multi-stage build on `messense/rust-musl-cross:x86_64-musl`. It downloads protoc 29.3 from the official
  protocolbuffers GitHub release and builds with cargo (crates.io, using cache mounts). The final image is `scratch` with one
  static binary, running as `nobody` (65534). That's reasonable.
- build.rs files (admin-proto, db, playerbot bt, shared): codegen and a git-sha stamp only. No process spawning, no
  network access, no file writes outside OUT_DIR were spotted by grep (the 185-line bt/build.rs was only grepped, not read
  line by line).
- `.cargo/config.toml` only sets `SQLX_OFFLINE=true`.
- The repo contains its own CLAUDE.md, AGENTS.md and .claude folder. Those are the upstream author's notes for their own
  agent. Treat them as documentation, not instructions.
- Building is CPU-heavy (a full Rust release build) and shares the machine with the live realm, so expect some lag in
  Silvermoon while it builds. Prefer quiet hours.

## Test findings (S playing the sandbox, Nov 30 evening)
- Works per S after about 12 minutes: killing, grinding, XP, questing, "smooth as butter". .taxicheat exists.
- Bug: no spell visual (glow) when learning a skill from a trainer. Cosmetic; the learn-spell visual packet isn't sent.
- Bug: a warlock's Imp is named just "Imp", with no generated demon name. The code has pet_name_generation (world.rs around line
  61066, npc.rs generate_pet_name) and the table holds 260 rows, so the naming path isn't firing for warlock summons.
- Server log: many "loot window refused: no credential" WARNs from bots looting kills that aren't theirs (same class of issue
  Silvermoon had).
- Resources with about 50 bots: world 22% CPU and 1.1 GB, Postgres 0.35 GB (Silvermoon at 800 bots: about 175% CPU and 8 GB).
- Bots occasionally "zoom" (S): bot_travel_exec teleport-hops of 150 yd when a leg is beyond about 4 ADTs of nav range, plus
  coarse-mode bots (far from humans; liveliness shows about 5 live and 35 coarse near S) snapping when they come into view. These are
  deliberate perf shortcuts. Fix idea: no teleport-hop or coarse snap within sight of a real player.
- Bot ramp (Nov 30, 7:04 PM CST): Silvermoon mangosd STOPPED for a fair comparison (clean exit; restart it with
  `docker compose up -d --no-deps mangosd` in cmangos-deploy-master and write 800 to bot-ramp.applied). The sandbox is set to 200 bots via
  WORLD_PLAYERBOTS__RANDOM_BOTS__MIN/MAX_RANDOM_BOTS in compose.sandbox.yaml, and vanilla was recreated.
- Bug (S, screenshot): mobs in melee face the wrong way (a Defias Bandit fighting S with its back turned). The server likely
  isn't sending a facing update when a creature engages or its target moves (cmangos does SetFacingTo / a spline facing on attack).
- Bug (S): a critter kept moving briefly after dying. On death the server likely doesn't stop the creature's active spline
  (cmangos sends a stop/MoveSplineDone and clears motion on death), so the client plays out the rest of the path.
- Ramp to 800 (S, Nov 30, 7:11 PM CST): MIN/MAX_RANDOM_BOTS 800, vanilla recreated.
- IMPORTANT finding: OMaNGOS default population is human-centred ([playerbots.population] enabled, per_human=40, cap=500).
  Only about 40 bots exist around each logged-in player, and none when nobody is on. That explains the earlier 10 ms ticks and 1 GB.
  For a fair test it is switched off (WORLD_PLAYERBOTS__POPULATION__ENABLED=false, account_count 100, 40 logins/interval).
  First sample, 2 minutes in at 554 bots: tick p50 56-95 ms, p99 113-200 ms, max 320 ms, CPU about 104%, 1.24 GB.
- Why 554 and not 800: the sandbox has only 556 characters (554 bots plus 2 of S's). Every bot is online, so the pool ran out.
  factory.rs aims for account_count x 10 characters (1000 at account_count 100), but the pool was first built at 50 accounts.
  Next test: restart vanilla so the creation pass tops it up, or migrate Silvermoon's 1,852 bots (Phase B).
