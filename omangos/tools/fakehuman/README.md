# fakehuman — headless players for live bot scenarios

`fakehuman` logs real 1.12.1 client sessions into a local OMaNGOS world and scripts them: walk,
chat, whisper, invite, target, attack, enter area triggers, GM dot-commands. A scenario asserts on
the bots two ways: **on the wire** (where this player's client sees them) and **in their brains**
(why line, decision trace and spatial overlay over the read-only inspect gRPC,
[`docs/inspection.md`](../../docs/inspection.md)). This is the D33 harness
([`docs/design/bot-role-and-raid-coordination.md`](../../docs/design/bot-role-and-raid-coordination.md) §16):
live proof is driven, not hoped for.

The client side is [benilla](../../../benilla)'s `benilla-protocol` crate (SRP6 logon, the world
handshake and header crypto, the packet codecs). No Bevy, no game data, no rendering.

## Layout and building

`tools/fakehuman` is **its own Cargo workspace** (own `Cargo.lock`, own `target/`). The omangos
root workspace excludes it, so `cargo check --workspace`, the gate and CI never build it. It
path-depends on two crates:

| Dependency | Path (from `tools/fakehuman`) |
|---|---|
| `benilla-protocol` | `../../../benilla/crates/benilla-protocol` |
| `admin-proto` (inspect gRPC stubs, needs `protoc`) | `../../crates/admin-proto` |

So benilla must be checked out **next to** omangos:

```text
~/Code/gitea/CarlG/
├── omangos/      ← this repo
└── benilla/      ← github.com/samwhosung/benilla
```

Build and run it from the main checkout:

```sh
just fakehuman list
# = cargo run --manifest-path tools/fakehuman/Cargo.toml -- list
```

Its tests need no server:

```sh
cd tools/fakehuman
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
```

### From an agent worktree

In `.claude/worktrees/<name>/tools/fakehuman` the relative benilla path points at
`.claude/worktrees/benilla`, which does not exist. Do not commit a different path; rebuild the
main-checkout layout with symlinks somewhere scratch and build through them. Cargo keeps the
symlinked path when it is given as `--manifest-path` (a `cd` into the symlink does not work: the
working directory resolves to the real path):

```sh
mkdir -p ~/.cache/omangos-scratch/fakehuman-dev && cd ~/.cache/omangos-scratch/fakehuman-dev
ln -sfn /path/to/worktree omangos
ln -sfn /path/to/benilla benilla
CARGO_TARGET_DIR=$PWD/target cargo +1.98.1 test \
  --manifest-path ~/.cache/omangos-scratch/fakehuman-dev/omangos/tools/fakehuman/Cargo.toml
```

## A local world to run against

Scenarios are live and opt-in: they need realmd, the world server and Postgres on loopback.

1. **Databases + content** (once): `just db-up`, `just extract` (needs a 1.12.1 client),
   `just import` — see the top-level README, steps 1–3.
2. **A GM account** (security 3 by default) and the realm row:

   ```sh
   just bootstrap FAKEGM fakegm
   # = cargo run -p dbtool -- bootstrap --username FAKEGM --password fakegm
   ```

   The scenario's character (`Fakehuman` by default) is created on first login.
3. **realmd**: `just realmd`.
4. **The world, with bots and the bot debug sections.** Scenario assertions read the bot-brain
   debug sections (spatial overlay, decision trace, why line), which are compiled in only with the
   `bot-debug` cargo feature; a world built without it makes the assertions fail with an error
   saying so. Turn on a small, auto-created bot pool (`auto_create` mints the bot characters) and
   a small population per human — bots log in around a human and out after the last one leaves
   (`[playerbots.population]`, design D19-D22); the short grace and drift delay keep the
   population scenarios quick:

   ```toml
   # world-fakehuman.toml
   [playerbots]
   enabled = true
   [playerbots.random_bots]
   auto_create     = true
   min_random_bots = 40
   max_random_bots = 40
   [playerbots.population]
   per_human        = 12
   empty_grace_secs = 30
   drift_after_secs = 30
   ```

   ```sh
   cargo run --release -p vanilla-world --features bot-debug -- --config world-fakehuman.toml
   ```

   **Never run the world server under the cargo `ulimit -v` guard.** The navmesh is mmap'd
   zero-copy, so the server's virtual size is ~21 GiB at ~2.8 GiB RSS; a `ulimit -v` kills it as
   soon as bots load (`mmap … Cannot allocate memory`). Cap it with the config's
   `address_space_cap_gib` if a cap is wanted. When starting it from a tool, run it as a real
   background job, not `&` inside a foreground shell that gets torn down.

   The inspect service is on by default (`[inspect] enabled = true`, loopback `127.0.0.1:50052`).

## Running scenarios

```sh
just fakehuman list
just fakehuman run group-follow --account FAKEGM --password fakegm
just fakehuman run group-follow --account FAKEGM --password fakegm --bot Aldren --bot Morwen
```

| Option | Env | Default | |
|---|---|---|---|
| `--account` / `--password` | `FAKEHUMAN_ACCOUNT` / `FAKEHUMAN_PASSWORD` | — | a GM account (the scenarios set up with dot-commands) |
| `--character` | `FAKEHUMAN_CHARACTER` | `Fakehuman` | created on first use with `--race` / `--class` (`human` / `warrior`) |
| `--realmd` | `FAKEHUMAN_REALMD` | `127.0.0.1:3724` | |
| `--realm` | `FAKEHUMAN_REALM` | first listed | by name |
| `--world` | `FAKEHUMAN_WORLD` | the realm list's | `host:port` override |
| `--inspect` | `FAKEHUMAN_INSPECT` | `http://127.0.0.1:50052` | |
| `--bot <name>` | | online bots | repeatable; offline bots are `.bot add`-ed |
| `--spot x,y,z,map` | | faction start area | where to stage |
| `--walk-yards` | | `40` | |
| `--follow-timeout-secs` | | `30` | |
| `--follow-radius` | | `12` | ground distance, yards |

`RUST_LOG=fakehuman=debug` shows skipped packets and more. The run exits non-zero on failure and
logs each bot's distance from the human when a follow check times out.

### `group-follow` (the smoke scenario)

1. Log the GM human in (creating the character if needed) and `.go xyz` to the faction's starting
   area (Northshire Abbey / Valley of Trials) or `--spot`.
2. Get two bots of the human's faction: the `--bot` names (`.bot add` when offline), else online
   bots from `ListBots`, faction read from a name query. `.summon` each, `/invite` it, and wait
   for it on the group roster; with auto-picked bots a refusal moves on to the next candidate.
3. Wait for both bots to settle within the follow radius.
4. Walk 40 yards ahead (`MSG_MOVE_SET_FACING`, `START_FORWARD`, a heartbeat every 500 ms,
   `STOP`).
5. **Wire check:** within the timeout both bots stand within the follow radius of the human's
   new position, each having moved at least half the walk.
6. **Brain check:** each bot's spatial overlay names the human as its master; its why line,
   movement goal and the decision trace's winning path are logged.
7. Leave the group and log out.

### The population scenarios (design D19-D22)

Run them with no other human online. Each samples every bot's position through the inspect plane
twice a second and fails when a bot logs in or is moved within 175 yd of the human, or when a
player unit pops into the human's view closer than 60 yd (walking in enters at the view edge).

| Scenario | What it checks | Options |
|---|---|---|
| `empty-realm-drains` | the human logs out; within `--drain-timeout-secs` (default 660, past `empty_grace_secs`) the bot directory is empty | `--spot`, `--drain-timeout-secs` |
| `population-near-human` | `--expect-bots` (default 8) bots gather within 1200 yd of the human within `--population-timeout-secs` (default 180), none in sight at its spawn | `--spot`, `--expect-bots`, `--population-timeout-secs` |
| `human-moves-zones` | as above at the first spot, then the human jumps to `--far-spot` (Sentinel Hill / the Crossroads by default — beyond the 1200 y "around" radius of the start, so the bots really must move) and the bots rebalance there, none popping in view | `--spot`, `--far-spot`, `--expect-bots`, `--population-timeout-secs` |

```sh
just fakehuman run population-near-human --account FAKEGM --password fakegm --expect-bots 8
```

### `wild-questing` (design D23)

The human stands in the faction's first quest area (Northshire Abbey / the Valley of Trials, or
`--spot`) for `--watch-secs` (default 600) without moving. Every 2 s it reads every bot within
800 yd through the inspect plane — purpose, FSM, target, vitals, why line and the blackboard's
quest-spot keys (`QuestHubSpotKills`, `QuestHubSpotEntry`, `WildFightEntry`) — and, for a bot's
target in the human's view, the mob's level and rank from the wire (the creature query). It fails
when

* a bot in combat fights a mob above its own level, or an elite / rare, and its why line does not
  say it is defending itself (a mob that jumped it is not its pull);
* fewer than `--expect-objective-kills` (default 1) kills are made at a quest spot on the spot's own
  objective creature;
* any bot around the human dies;
* a bot watched for most of the run holds the `town` purpose on every sample;
* fewer than `--expect-bots` (default 8) bots are seen questing (`quest_hub`).

Give the population time to place bots first (run `population-near-human` before it, or raise
`--watch-secs`), and use a human the zone's mobs leave alone (a GM, or stand in the abbey yard).

```sh
just fakehuman run wild-questing --account FAKEGM --password fakegm --expect-bots 4 --watch-secs 900
```

### `town-life` (design D24)

The human stands in its side's capital (Stormwind / Orgrimmar centre, or `--spot` with
`--zone-name`), joins `General - <zone>`, `Trade - <zone>` and `LookingForGroup`, and idles for
`--idle-mins`. It passes when, on the wire:

* bots **visit counters** — at least `--expect-visits` (default 3) stands of 5 s within 8 yd of an
  auctioneer, banker, vendor, trainer, repairer or flight master, at two or more kinds;
* bots **sit or emote** (`UNIT_FIELD_BYTES_1` stand state, `SMSG_TEXT_EMOTE` / `SMSG_EMOTE`);
* every bot **channel line** is a suggestion line of the imported `ai_playerbot_texts` catalog
  (read from `--texts-sql`, default `../playerbots/sql/world/ai_playerbot_texts.sql`), at least
  `--expect-channel-lines` arrive, and no channel carries two closer together than its interval
  (`--general-interval-secs` / `--trade-interval-secs` / `--lfg-interval-secs`: give the world's
  `[playerbots.town_life]` values);
* bots **come and go** — at least `--expect-turnover` log out and as many log in (the population
  model replacing the bots that rode or flew out of town).

It also logs each bot `/say` with its catalog category (greetings, goodbyes) and how many bots it
saw mounted. Give the world a town-heavy population and turnover short enough for the idle:

```toml
[playerbots.population]
per_human              = 20
town_share_in_town_pct = 80
[playerbots.town_life]
leave_after_errands_min = 2
leave_after_errands_max = 3
away_after_leaving_secs = 120
```

```sh
just fakehuman run town-life --account FAKEGM --password fakegm --idle-mins 10
```

## Writing a scenario

A scenario is an async function over [`Human`](src/human.rs) (one per player; log in several for a
group of humans) and [`Inspect`](src/inspect.rs), registered in `SCENARIOS`
([`src/scenario.rs`](src/scenario.rs)):

| `Human` | What goes on the wire |
|---|---|
| `login`, `login_or_create`, `create_character` | SRP6 logon, `CMSG_AUTH_SESSION`, `CMSG_CHAR_ENUM`/`CREATE`, `CMSG_PLAYER_LOGIN` |
| `move_to`, `move_path`, `walk_forward`, `stop` | `MSG_MOVE_SET_FACING` / `START_FORWARD` / `HEARTBEAT` (500 ms) / `STOP` at run speed |
| `say`, `yell`, `whisper`, `party`, `gm`, `gm_expect` | `CMSG_MESSAGECHAT` (dot-commands as `/say`) |
| `join_channel` | `CMSG_JOIN_CHANNEL`, then waits for the "you joined" `SMSG_CHANNEL_NOTIFY` (a headless client hears no channel it did not join) |
| `gm_teleport`, `gm_tele` | `.go xyz` / `.tele`, then the teleport or worldport ack |
| `invite`, `accept_invite`, `decline_invite`, `leave_group` | `CMSG_GROUP_INVITE` / `ACCEPT` / `DECLINE` / `DISBAND` |
| `target`, `attack`, `stop_attack` | `CMSG_SET_SELECTION`, `CMSG_ATTACKSWING`, `CMSG_ATTACKSTOP` |
| `enter_area_trigger` | `CMSG_AREATRIGGER` |
| `wait_for`, `wait_for_chat`, `view`, `snapshot` | reads the mirror |
| `logout` | `CMSG_LOGOUT_REQUEST` until `SMSG_LOGOUT_COMPLETE`, then closes the socket |

Behind the API the session answers what the client owes without being asked: it claims the mover
on our create, acks teleports, worldports, forced speed changes, roots / water walk / feather fall
/ hover and knockbacks (then lands), reports server splines on our body done, completes
cinematics, name-queries players and creature templates it sees, and pings every 30 s.

The mirror ([`src/mirror.rs`](src/mirror.rs)) holds our pose, map and run speed; the units and
players in view (guid, name, position following server splines, health, level, target); the
group roster and a pending invite; party-command results; chat and whispers (channel lines with
their channel); the emotes units play in view; the channels we joined; notices; our selection and
auto-attack target. [`src/texts.rs`](src/texts.rs) reads the bot text catalog from the playerbots
SQL and names the category a line came from.

`Inspect` gives `list_bots` / `bot_named` (with why lines), `brain(guid, sections)`, `why`,
`spatial` and `decision_trace`; the last two wait out the capture lease their first request
opens.

## Limits

- A walk interpolates height between its points instead of sampling terrain; the server takes the
  height the client reports. Use even ground or give waypoints. Distances in checks are ground
  (2-D) distances.
- No Warden, like benilla; OMaNGOS does not ask for it.
- A transport (boat, zeppelin) under our own feet is not modelled.
