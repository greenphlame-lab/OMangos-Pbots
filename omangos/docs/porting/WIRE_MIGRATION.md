# Migrating the 1.12.1 wire protocol off `wow_world_messages`

This is a long job spread over many sessions. Everything needed to pick it up again is in the
repository — nothing lives in `/tmp`, which does not survive a restart.

**Where it stands (2026-09-02, `d843e6c2`+):** `wire` 609 · `legacy` 0 · `native` 0 ·
`handrolled` 0. Regenerate before trusting those; the ledger is the only thing that catches a
half-applied migration.

**Done. `wow_world_messages` and `wow_login_messages` are gone from the workspace.** Every opcode
in the 1.12.1 surface this server speaks — inbound and outbound, world and realm — is read or built
by `crates/wire`, and so is every CLIENT the e2e suites drive. The last two consumers were the e2e
suites themselves, and porting them was not bookkeeping: `bin/realmd`'s was RED before it moved and
green after (see below).

`wow_world_base` stays, for `crates/dbc` alone. It is `wow_dbc`'s own enum vocabulary
(`LockType`, `OceanType`, `PvpFlags`) for DBC rows the test seeders build by hand, pinned to 0.2
because that is what `wow_dbc` depends on. It has nothing to do with the protocol. `wow_srp` stays
too: SRP6 arithmetic, not a message model.

### Inbound

`wire::read_client_message` answers every in-world client opcode, and
`bin/vanilla-world/src/server.rs` names no `ClientOpcodeMessage::` variant at all — the typed
in-world dispatch (`handle_in_world`) is deleted. `wire` carries one `MovementInfo`, the
first-party one, with `flags: u32`, `fall_time: u32`, and the transport pose / swim pitch / jump
tail as `Option`s; the `fall_time_millis` / `fall_time_slot` shims and the separate `raw_flags`
argument that existed only because the dependency's flags hid their bits are gone with it.

Movement reaches the map through one path: `wire` parses the frame into a `MovementPacket` (opcode,
`MovementInfo`, the verbatim bytes a relay forwards, and the two optional tails — `new_speed` for
the speed acks, `old_mover` for `CMSG_MOVE_NOT_ACTIVE_MOVER`), and `handle_movement` applies it,
keyed on the opcode number. The relay table is `relay_opcode`.

### Outbound

`SMSG_UPDATE_OBJECT` was the last `legacy` row, and the largest: every create and every values
update is now `(field index, value)` pairs through `wire::server::update_object`, framed by
`fields_block` / `create_object_block` / `update_object`. The typed `UpdateMask` /
`UpdatePlayer` / `UpdateItem` / `UpdateUnit` builders are gone from `world-core`, and so are the
bridges that fed them: `values_block_bytes` (which serialized a typed mask just to strip its
header) and `living_movement` (which built the dependency's `MovementBlock`).

Bytes are unchanged. The typed builders seeded `OBJECT_FIELD_TYPE` in `Builder::new()`
(`update_mask_common/mod.rs:94-107`, `OBJECT | <type>`), so every create already carried the type
mask and the raw builders write the same word — 0x09 for a unit, 0x19 for a player, 0x03 for an
item, 0x07 for a container. (The commit that converted `create_creature` describes adding that
field as a *fix*; it is not, and the note is corrected here.)

One real behaviour change, and it is the defect class this migration exists for: a player's skills
went out through a closed `Skill` enum, so a skill id the dependency did not name was silently
dropped from the create and never appeared in the client's skill tab. The id is a raw `u16` now.

### The dependency no longer codes anything

Nothing in any production path called it well before it was deleted:

* `ClientPacket::Legacy` is gone. It was the inbound migration counter — an opcode this crate could
  not parse was rebuilt into an unencrypted frame and handed to the dependency's reader. Nothing
  reached it once the inbound half was entirely `wire`, and leaving it was not neutral: an unknown
  or malformed body would still meet a parser whose closed enums reject (or panic on) values the
  reference reads leniently. An unmodelled opcode is `ClientPacket::Unhandled { opcode }` — frame
  read whole so the stream stays aligned, number logged.
* `Outgoing::Legacy` is gone with it, along with the `impl<T: Into<ServerOpcodeMessage>> From<T>`
  bridge and the typed `WorldHandle::route_to_player`. Every outbound packet is
  `(ServerOpcode, Vec<u8>)`.
* `read_client_message` returns a first-party `wire::ReadError` instead of the dependency's
  `ExpectedOpcodeError`, with the same two shapes the session loops match on (`Io`, which for
  `UnexpectedEof`/`ConnectionReset`/`BrokenPipe` is a client hanging up; `Parse`, which leaves the
  stream aligned so `Network.KickOnBadPacket` off can skip the frame).

Five tests used to run the dependency on purpose — `typed_crate_rejects_the_real_set_watched_faction_frame`,
`typed_crate_rejects_an_out_of_range_quest_push_result_byte`,
`typed_crate_panics_on_a_flag_byte_the_reference_accepts`, `item_class`'s
`matches_gtker_for_every_shared_variant`, and the 38-builder `gtker_crosscheck`. They were the
record of WHY each opcode is parsed here, and each has a positive sibling that asserts what OUR
reader does. They went with the crate they call; the findings are the table above and the notes
below.

One was worth keeping, so it was kept by PINNING rather than calling: `wire::auth_session`'s
`the_dependency_client_writer_round_trips` now holds the exact 100 bytes the dependency's
`CMSG_AUTH_SESSION` writer produced, addon tail and all. That frame is the first one every
connection sends — a wrong offset means nobody logs in — so it is the one place a foreign encoder's
bytes are worth freezing.

### The vocabulary followed the codec

`wow_world_messages` is gone from `crates/world-core`, `crates/character` and (bar one table, below)
`bin/vanilla-world`. What it was still providing was its ENUM vocabulary, and that turned out not to
be neutral: five of those enums were rejecting or rewriting values the wire carries.

| Was | Is | What the enum was doing |
|---|---|---|
| `CastFailureReason` | `spells::CastFailure` | 147 generated constants; a reason it did not name could not be sent |
| `SpellMissInfo` | `spells::SpellMiss` | a 12-arm match back to the number it already was |
| `InventoryResult` | `inventory::InventoryResult` | 67 generated `EQUIP_ERR_*` constants |
| `GuildCommand` / `Result` / `Event` | `guilds::codes` | two `CommandErrors` names share `0x08`, which no enum can hold |
| `DuelWinnerReason`, `QuestPartyMessage` | `world::codes` | `DUEL_INTERRUPTED` (0) was not representable at all |
| `SpellSchool` | *(deleted)* | **rewrote an unnamed damage school to 0, physical** |
| `TextEmote` | `Dbc::emote_text_anim` | gated a bot emote on a hardcoded list; the reference gates on `EmotesText.dbc` |
| `Area` / `Map` in `SMSG_CHAR_ENUM` | *(deleted)* | **one character in an unmodelled zone failed the WHOLE character list** |
| `Class` / `Race` / `Gender` | `entities::identity` | validated what the `ChrRaces` lookup already validates |
| `CreatureFamily`, `InventoryType`, `CharacterFlags`, `GossipItem`, `PetEnabled`, `Vector3d`, `Guid` | first-party or `wire`'s own | pure re-wrapping |

Each generated table is written by a script in `docs/porting/` that reads the reference header and
cross-checks it against `wow_world_base`'s independent transcription before writing; each has
hand-written goldens in a SEPARATE file, because a golden the generator emits cannot disagree with
the generator.

The world handshake came with them: `CMSG_AUTH_SESSION` is read by `wire::auth_session` (verified
against pinned bytes from the dependency's own client writer, which is the fork's
we-decode/they-encode property), and the opening `SMSG_AUTH_RESPONSE` plus its three refusals are
`wire::server::session` builders.

### The realm protocol's client half, and the defect porting it found

`bin/realmd`'s e2e drove `wow_login_messages` clients. Its replacement, `wire::login::client`,
writes the three client commands (`CMD_AUTH_LOGON_CHALLENGE`, `CMD_AUTH_LOGON_PROOF`,
`CMD_REALM_LIST`) and reads the three server responses, mirroring `wire::login`'s own read/write
order.

The test was **failing before the port** and passes after:

```
Error: reading realm list: Parse(Enum(EnumError { name: "RealmCategory", value: 84 }))
```

`84` is ASCII `'T'` — a byte out of the realm NAME. `realm_list_response` opened every row with a
`u32` realm type, which is the VANILLA shape; `LoadRealmlist`'s 2.4.3+ arm writes
`uint8 icon; uint8 lock; uint8 realmFlags` (AuthSocket.cpp:1002-1004). Three bytes out, so a TBC
client read the name as its population and category.

Two things hid it, and both are this migration's themes. The dependency's closed `RealmCategory`
enum reported a garbage byte where a misaligned frame is what happened — the same "closed enum over
an open field" that started all of this, except here it obscured a defect instead of causing one.
And the existing golden built ONE row and reused it for both generations, asserting only that the
modern body was "one byte longer" — which held precisely because the row was wrong in the same way
the test was. Each generation's row is written out separately now, and a second golden pins the two
shapes against hand-written bytes. Mutation-checked: restoring the `u32` kills both goldens and the
e2e, and nothing else.

### The client half the e2e suites needed

`bin/vanilla-world`'s e2e was the largest single consumer left: 145 typed client writes and 279
typed reads across 7,900 lines. It now sends through `wire::messages::client` (75 builders) and
reads through `wire::messages::parse_server`, with four helpers carrying the whole transport —
`send` / `recv_frame` / `expect` / `recv_until`.

Converting it turned up things the typed model had been absorbing:

* **The ammo block's `inventoryType` was being read and dropped.** `Spell::WriteAmmoToPacket`
  resolves the loaded ammo through `PLAYER_AMMO_ID` and writes that prototype's `INVTYPE_AMMO`,
  overwriting the weapon's own type — the arm that went unported once. `SpellGo` carries an
  `AmmoBlock { display_id, inventory_type }` now, so the e2e's assertion on it has something to
  read.
* **A shadowed guid in a `matches!` guard.** `if *guid == guid` compared a create's guid to itself;
  the dependency's numbered field name (`guid3`) had hidden the collision behind a rename.
* Two client opcodes the vendored table never carried (`CMSG_PUSHQUESTTOPARTY` 0x019D,
  `CMSG_ZONEUPDATE` 0x01F4).

**What this costs.** The e2e's client half and our server half now both live in this repo, so a
layout wrong in BOTH the same way passes where the dependency would have disagreed. That is a real
loss and it is worth being plain about. What stands against it: every builder has a golden written
from independently transcribed expected bytes (never round-tripped through our own reader) and
mutation-checked; the reader and the builder for a given packet are separate code written from the
C++ separately; and the auth-session frame is pinned foreign bytes. The actual answer is a live
1.12.1 client, which **nothing in this migration has yet had**.

### What the e2e suite actually reported after the port

`cargo nextest run -p vanilla-world --run-ignored all` (Postgres + `MANGOS_DATA_DIR`):
**141 run, 138 passed, 3 failed** — `a_declined_bot_guild_invite_is_not_re_sent`,
`bot_ticks_in_map_and_greets_nearby`, `pull_command_makes_bot_engage_designated_target`.

All three are **pre-existing**, verified by checking out the pre-migration base `b1a0a928` in a
scratch worktree and running the same three: they fail there too, two with byte-identical error
text ("timed out waiting for an expected server packet"; "the watcher should hear the bot's in-map
greeting"). The third fails at both revisions but at different assertions — "the bot never pulled
the boar" at the base, "the stayed bot should not auto-engage the distant boar before the pull
command" here. Both are the bot's stay/pull timing, not a wire layout; that test is unstable in
which of its two guards trips first, and it was already failing.

`bin/realmd`'s single e2e passed, having failed before the port.

None of this is a live-client check.

### The character-management result byte, and one upstream table this port does not trust

`WorldResult` was the last of the dependency's types in a production path. It is
`wire::server::char_roster::ResponseCode` now — the whole `0x2D`..`0x3A` run, written out so the
evidence is visible in the file.

One value in that run is NOT the reference's. `SharedDefines.h` gives
`CHAR_CREATE_DISABLED = 0x3A`; `wow_world_base`'s independent transcription gives the sequential
`0x32`, and `0x32` is what this server has always sent. Four things say the reference is the one
that is wrong here:

* `0x3A` is already `CHAR_DELETE_FAILED`, two rows below it.
* `0x32` is the only gap in an otherwise unbroken `CHAR_CREATE_*` run.
* The three rows around it carry `/// UNSURE` markers, and `CHAR_CREATE_SERVER_QUEUE` and
  `CHAR_CREATE_ONLY_EXISTING` are both given the placeholder `0x30`.
* The whole `CHAR_LOGIN_*` block is commented out, and the `CHAR_NAME_*` run below it sits exactly
  two below the other table's — which is what a pair of missing rows in that commented-out block
  would cause.

So the run is pinned by a golden that walks `0x2D` upward one step at a time, which is what makes
`0x32` provable rather than asserted, and the disagreement is recorded rather than resolved: the
wider `CHAR_LOGIN_*` / `CHAR_NAME_*` divergence (22 values in all) needs a 1.12 client capture, and
this port sends none of those codes today.

### What is left

**Nothing in any production path.** `wow_world_messages` is a `[dev-dependency]` of `crates/wire`
and `bin/vanilla-world`, and `wow_login_messages` of `bin/realmd` — in all three cases so the e2e
suites can drive real CLIENTS against a running server, which is the other side of the fork and
exactly where a second independent implementation is worth having.

`wow_world_base` stays a dependency of `crates/dbc`, pinned at 0.2 to match `wow_dbc`'s own
(`Cargo.toml:116-120`): it is the enum vocabulary `wow_dbc`'s row structs are typed with, and the
DBC seeders build rows by hand. That is a DBC concern, not a wire one.

* **Live verification** (below). Still entirely outstanding, and now the only thing standing
  between this branch and done. The auth handshake is the sharpest edge: a wrong offset in
  `CMSG_AUTH_SESSION` means nobody logs in at all, and the e2e suite that would catch it needs a
  database.

### Two create-spline shapes, unresolved

This port emits two different node arrays for an in-flight create spline. Player creates send the
Catmull-Rom reconstruction, which is what `SplineBase::init_spline` selects — classic's
`spline.cpp:52-53` comments the linear initializer out with *"we should use catmullrom initializer
even for linear mode! (client's internal structure limitation)"*. Creature creates send
`InitLinear`'s three-node form instead — `[start, dest, dest + 0.02z]`, the trailing duplicate
broken by a small z offset — which came from field crash reports. Neither is client-verified, and
the creature spline is not currently sent at all (`build_create` passes no leg), so the bytes were
preserved as they were and the disagreement is recorded on
`update_object::spline_create_block_with_points`.

## Verification

### The e2e suite: 42 of 48, and the six failures predate this work

`bin/vanilla-world`'s e2e suite drives gtker CLIENTS against a live server over the encrypted
channel — the fork's they-encode/we-decode property applied to the whole protocol at once, which is
the strongest check available short of a real client. It is `#[ignore]`d because it needs Postgres
and the extracted data root:

```sh
. .env                      # DATABASE_URL
export MANGOS_DATA_DIR=…/data
export RUST_MIN_STACK=33554432
cargo nextest run -p vanilla-world --run-ignored all -E 'test(/^e2e::/)'
```

**42 passed, 6 failed.** Every one of the six fails identically at `2e3b1fd7`, the commit before any
of this migration's work, so none of them is a regression from it:

| test | failure |
|---|---|
| `a_declined_bot_guild_invite_is_not_re_sent` | timed out waiting for an expected server packet |
| `bank_deposits_withdraws_and_sells_slots` | the deposit should land in bank slot 39 |
| `bot_ticks_in_map_and_greets_nearby` | the watcher should hear the bot's in-map greeting |
| `chair_seats_the_player_after_teleport_ack` | acknowledging the seat teleport should sit the character |
| `deathknell_turn_in_quest_completes` | selling the shortsword should pay 7 copper |
| `pull_command_makes_bot_engage_designated_target` | the bot never pulled the boar |

`RUST_MIN_STACK` is not a workaround for anything here either: `enter_world_after_login` overflows
the default 2 MiB test stack at `2e3b1fd7` too. Both facts were established by checking out that
commit into a scratch worktree and running the same tests against the same database.

### A real 1.12.1 client is still untested

No real client has been pointed at this branch. The e2e suite is an independent implementation, but
it is the SAME independent implementation the migration replaced — where gtker and the 1.12 client
disagree, the suite agrees with gtker. Every defect below was found by reading the C++, and every
one of them changes bytes a real client renders:

| Defect | Where |
|---|---|
| PvP kill counters: `SESSION_KILLS`' halves swapped, and the three weekly totals byte-swapped (a five-kill week read as 327680) | `honor_update` and `create_player` |
| Skill bonuses: permanent and temporary halves crossed (a +5 item bonus read as +327680) | `skill_bonus_update` and `create_player` |
| Logon-proof refusal two bytes where the reference sends four, for build 6141 | `realmd` |
| A realm's type rewritten to PvE for any value the enum did not name | `realmd`'s realm list |
| A player's skills gated on a closed `Skill` enum, so an unnamed id never reached the skill tab | `create_player` |
| A damage school the enum did not name rewritten to 0, physical | every non-melee damage log |
| One character in an unmodelled zone failing the WHOLE character list | `SMSG_CHAR_ENUM` |

A live pass is what is left: log in, check the honor and skills panes, board a transport, run an
unfiltered auction search, open a book, share a quest, create and delete a character, and watch the
log for `unhandled in-world opcode`.

## Where the state lives

| | |
|---|---|
| The work list | `docs/porting/WIRE_MIGRATION.tsv` — one row per opcode, `status` is `legacy` / `native` / `handrolled` / `wire` |
| Regenerate it | `python3 docs/porting/wire_migration_ledger.py` |
| The number that had to reach zero | the `legacy` and `handrolled` counts. Both are 0; what keeps them there is the ledger test |
| Why the fork exists, and what was taken | `crates/wire/FORK.md` |
| Defect scans, and their blind spots | `docs/porting/wire_defect_scan/README.md` |
| Scratch (gitignored, survives restarts) | `scratchpad/` |

`bin/vanilla-world`'s `the_ledger_matches_the_dispatch` holds the TSV to the dispatch: every
inbound row must read `wire`, and a typed `ClientOpcodeMessage::` arm re-introduced anywhere in
`server.rs` must have a row to match. A stale ledger fails the suite rather than quietly
misreporting progress.

## `legacy` is not the only number

The ledger carries four statuses, and only two of them are finished work:

| Status | Meaning |
|---|---|
| `legacy` | the dependency owns the body. Migrate it. |
| `native` | this port reads the body from the reference layout but still hands it over in the dependency's vocabulary. |
| `handrolled` | **this port owns the body, but it is built outside `wire::server`** — no golden byte test, and `outbound.py` never compares it. Migrate it too. |
| `wire` | built by `wire::server`, pinned by a golden byte test transcribed from the C++. |

`handrolled` exists because the outbound work list is discovered from typed struct literals plus
mentions inside `crates/wire/src/server/`. A packet hand-rolled into a `Vec<u8>` somewhere in
`world-core` matches neither, so **it dropped off the work list the moment it was first
hand-serialized** — which is how `SMSG_CREATURE_QUERY_RESPONSE` sat unwatched with a live
`CreatureFamily` enum clamp until `f394f240`.

That was not a small residue when it was found: **152** outbound packets were in this state, and
reaching `legacy = 0` while they remained would have left the dependency gone and 152 encoders
still outside the crate this migration exists to consolidate into, unscanned and untested by
construction. It is zero now — see the next section for how, and for the six that turned out
never to have been work.

**`wire` is a grep, so it can be wrong in the flattering direction.** The status came from the
symbol appearing anywhere under `crates/wire/src/server/` — comments included. `taxi.rs`'s module
header names its four `SMSG_*` replies precisely to record that they are hand-serialized
*elsewhere*, and that sentence read as four finished rows. The scan now strips whole-line comments
before deciding `wire`, which moved `SMSG_SHOWTAXINODES`, `SMSG_TAXINODE_STATUS`,
`SMSG_ACTIVATETAXIREPLY` and `SMSG_NEW_TAXI_PATH` back to `handrolled` where they belong.

## `handrolled` is zero

It reached zero by the scan learning to read code rather than by six migrations. All six that
remained were prose or a test harness, each checked by hand against non-comment lines before the
generator was touched:

| row | why it was not work |
|---|---|
| `SMSG_ITEM_COOLDOWN` | a `world.rs` comment saying that path must NOT send it, plus a `wire::messages` reader (the fork's client half) |
| `MSG_MOVE_SET_RUN_BACK_SPEED` | a doc comment and a reader |
| `SMSG_GM_TICKET_STATUS_UPDATE` | one `server.rs` comment |
| `SMSG_GROUP_DESTROYED` | the explanation of why 1.12 suppresses it, and two tests asserting it is never sent |
| `MSG_MOVE_WORLDPORT_ACK` | the e2e harness sends it as a CLIENT; the inbound row is already `wire` |
| `SMSG_COMPRESSED_UPDATE_OBJECT` | the e2e harness decodes it |

So the scan now strips comments here too, and skips `bin/vanilla-world/src/e2e.rs`, which is
`#[cfg(test)] mod e2e` — a harness driving clients, not production sends. The comment strip had
been withheld deliberately, and the generator said why: it would have deleted the
`SMSG_QUESTGIVER_QUEST_FAILED` / `SMSG_QUESTUPDATE_FAILEDTIMER` rows, whose builders lived in
`crates/wire/src/lib.rs` — inside `wire`, but outside the `server/` directory the `wire` scan
reads. Those builders are in `wire::server::quest_log` now and `lib.rs` holds no outbound builder
at all, so the exception expired with the condition that justified it.

**The lesson generalises: check whether the reason for an exception still holds before treating it
as permanent.** Both directions of this scan were wrong at some point — over-reporting six rows
that were prose, and (in `status_for`) under-reporting four whose typed constructions were still
live because a finished builder was checked first.

## The one rule

**A wire field is the integer the C++ reads.** `recv_data >> uint8` is a `u8`, never a Rust enum,
even when today's values look like a closed set. Interpretation — enum conversion, range checks,
sentinels — belongs in `world-core`, where a bad value can be logged and shrugged off, not on the
network path where it drops the frame.

Every defect found so far is that rule being broken, or a length/order transcription slip.

## Doing one family

Templates: `crates/wire/src/server/binder.rs` (small, both directions) and `.../loot.rs` (larger,
shared sub-structs). Migrate a family **whole** — a half-migrated opcode pair is a silent bug,
which is why the ledger tracks direction per row.

1. Transcribe the C++ `data << ...` / `recv_data >> ...` sequence **in order**, from
   `/home/cg/Code/gitea/Karatefylla/mangos/classic/source/src/game`.
2. Write `crates/wire/src/server/<family>.rs`; register it in `server.rs`.
3. Provenance tag per packet: `/// upstream: classic/src/game/... (:LINE-LINE)`.
4. A golden byte test **written from the C++**, never round-tripped through your own builder — a
   round trip passes just as happily on a wrong layout. Assert the length too; length has been the
   bug twice.
5. Missing opcode number? `python3 docs/porting/wire_defect_scan/add_opcode.py NAME 0xNNNN <line>
   '<blurb>'` then `regen_crosscheck.py`. Verify the number and line in `Opcodes.h` yourself.
6. Migrate the call sites: outbound in `crates/world-core/`, inbound in
   `bin/vanilla-world/src/server.rs` plus a `ClientPacket` variant and read arm in
   `crates/wire/src/lib.rs`.
7. Regenerate the ledger (adding any now-fully-wire inbound opcode to `FULLY_WIRE` first).
8. Full gate, then commit.

Commit seam that works: **layouts / call sites / ledger**. Not per family — `opcodes.rs`
interleaves constants by number across three structures, and the `ClientPacket` enum,
`read_client_message` and the dispatch match are each one contiguous edit spanning every family in
a batch. Splitting those apart afterwards risks the transcription errors this work exists to
prevent.

## The gate

```
cargo fmt && taplo fmt
cargo clippy --workspace --all-targets -- -D warnings
cargo check --workspace
cargo nextest run --workspace
cargo test --workspace --doc
ast-grep scan && typos
cargo run -p docgen -- --check
```

`clippy.toml` bans `.unwrap()` (use `.expect`) and `println!` (use `tracing`). Never run
`cargo fmt` under a `ulimit -v` cap — it OOMs and exits 0, reporting a false pass.

Two tests flake ~1 run in 8-20 and are **pre-existing**, reproduced at the merge base with none of
this work applied: `frenzied_regeneration_converts_rage_into_health` and
`the_victim_of_a_heroic_strike_is_still_paid_rage_for_taking_it` (a level-1 creature swinging at a
level-1 player, with nothing pinning the melee hit roll). Re-run; do not chase.

`just check` also runs `cargo clippy -p world-core --no-default-features`, which is red on
pre-existing `#[cfg(feature = "playerbots")]` drift unrelated to this branch.

The `#[ignore]`d e2e suite needs `MANGOS_DATA_DIR=/home/cg/Code/gitea/CarlG/omangos/data`, a live
Postgres, and `RUST_MIN_STACK` raised — without it a debug-build world overflows its stack before
reaching any assertion.

## Traps that have each cost real time

- `WorldPacket data(OPCODE, N)` is a **reserve hint, not a body size**. Upstream reserves 4 and
  writes 8 routinely, and reserves 100 where it writes 444.
- Upstream **chains writes on one line**: `data << uint8(a) << uint32(b);` is two fields.
- `recv_data.read_skip<T>()` **consumes** bytes; it only discards the value.
- A **commented-out** read consumes nothing.
- `ObjectGuid` is 8 bytes unless written via `GetPackGUID()`.
- An empty C-string and a bare `uint8(0)` are the same single byte.
- Grouping is not layout: `u8 + u32` and `u8 + u16 + u8 + u8` are the same five bytes.
- **Never write a constant from memory.** `MAIL_ERR_EQUIP_ERROR` went in as 4; it is 1. Read the
  header, and pin it with an assertion naming the line.
- **A family is not migrated until the old implementation is gone.** Wiring the call sites while
  leaving the previous hand-serialized builders in place leaves two definitions of one layout,
  both `pub`, so nothing warns and the next caller may pick the one with no golden test behind it.
  The lfg family shipped in that state and had to be finished afterwards.
- **Writing the layout module is not migrating the packet.** The ledger used to count an opcode as
  `wire` on the strength of its name appearing under `crates/wire/src/server/`, so a complete
  `bg.rs` with no caller marked five rows done while `world-core/src/bg.rs` still built the
  bodies. Fixed, and the generator now names any builder module nothing calls.
- **...and the same trap has a per-builder shape.** The module check is not enough: adding a new
  builder to a module that *already* has consumers flipped its opcodes to `wire` on the spot.
  Three battleground bodies did exactly that, one commit before their call sites moved. The
  generator now judges each `-> (ServerOpcode, Vec<u8>)` builder by its own callers and prints a
  `BUILDERS with no caller` line. Two things had to go with it, both of which had been keeping an
  unwired opcode counted: the `#[cfg(test)]` module (a golden test names every opcode it pins) and
  `use` items (`bg.rs` imports every opcode its module might build in one list). An import is not
  a send. Opcodes a **consumer passes into** a builder are credited separately — `list_result`
  takes the opcode as an argument and names none itself, and the three auction pages would
  otherwise read as unmigrated.

### The ledger can claim a row is done when it is not

`SMSG_PLAY_SOUND` read `wire` while all seven sends still went through the typed lane. The
generator's per-builder "is this called?" check matched a **bare identifier**, and
`MapState::play_sound` in `world.rs` satisfied `sound::play_sound`. Fixed in `e1f85fae`:
`_builder_is_called` now resolves the `use` statements, because consumers legitimately reach a
builder three ways — qualified, through a module alias (`use wire::server::group as group_wire`),
and through a direct item import. Matching only the fully qualified path would have been wrong in
the other direction.

The lesson generalises past that one check: **a status column is a claim, and claims from a
heuristic need spot-checking.** Before trusting a `wire` row, grep for a call site.

### The ledger can also over-report `native`

Same failure as `wire`, one column across. The rule was `base in WIRE_SRC` — a raw substring test
over the whole of `crates/wire/src/lib.rs`, comments and tests included. A test comment that
merely NAMED `CMSG_TUTORIAL_FLAG` (to say why `0x0FE` must not be treated as empty-bodied) moved
its row from `legacy` to `native`, claiming work nobody did. The scan now drops `//`-comments and
cuts at `mod tests`, which exposed four more rows that had been `native` on prose alone:
`MSG_MOVE_TELEPORT_ACK` (whose comment says it is *deliberately absent*), `CMSG_PLAYER_LOGOUT`,
`CMSG_ITEM_QUERY_SINGLE` and `CMSG_STABLE_SWAP_PET`.

**Both over-reports were found by a human reading a count that moved the wrong way**, not by any
test. Regenerate the ledger after every batch and read the DELTA, not just the total: `legacy`
dropping by more than the number of rows migrated is a signal, not a bonus.

### A builder can ship with no callers

`wire::server::combat_log::spell_log_miss` landed in `34beeddf` with **zero** callers — all four
`SMSG_SPELLLOGMISS` sends still built the typed packet. Same shape as `sound::play_sound` before
it. The per-row check in the ledger only looks at builders a row NAMES, so
`scratchpad/wire/audit_uncalled_builders.py` walks *every* `pub fn` in `wire::server` instead.
Run it at the end of each batch; it takes a second and it is the only thing that catches this.

## Defects found so far

Found by static scan, not by reading opcodes in order — see the scan README. Keep the two
categories below apart: conflating them inflates the count and costs the next person's trust.

### Live — wrong on the wire with stock data

| Defect | Effect | Commit |
|---|---|---|
| `SMSG_TRANSFER_ABORTED` 6 bytes, 1.12 sends 1 | instance refusal never displayed | `fdbeff54` |
| `SMSG_LOOT_ROLL` 34 bytes, reference writes 35 | every roll line truncated | `09498704` |
| loot pass placeholder `128` folded to `0` | Pass rendered as **Need** | `09498704` |
| `TextEmote` enum short by 13 ids | `/goodluck`, `/mountspecial` + 11 did nothing | `26034895` |
| `SMSG_LIST_INVENTORY` empty-list byte | "Vendor has no inventory" never shown | `8083ecc9` |
| `SMSG_FORCE_MOVE_ROOT`/`SMSG_FORCE_MOVE_UNROOT` modelled a fixed 8-byte `Guid`; the reference writes a variable-length `PackedGuid` (`Unit.cpp:760,772` — `const PackedGuid& guid = GetPackGUID(); data << guid;`) | every root/un-root this port sent (stun, fear/confuse, logout stun, corpse-death root, ghost-release) carried the wrong body shape | `4c56cc3b` |
| `CMSG_GUILD_MOTD` required `body_size` in `1..=256`, rejecting a fully empty body; the reference treats an empty body as "clear the MOTD" (`if (!recvPacket.empty()) recvPacket >> MOTD; else MOTD.clear();`, `HandleGuildMOTDOpcode`) | a guild officer clearing the MOTD hit a parse error instead | `2b83b26c` |
| `SMSG_QUESTUPDATE_ADD_KILL` sent a **gameobject** objective's id as `entry.unsigned_abs()`, dropping the `0x8000_0000` the reference sets: `int32 entry = pQuest->ReqCreatureOrGOId[idx]; if (entry < 0) entry = (-entry) \| 0x80000000;` with its own comment *"client expected gameobject template id in form (id\|0x80000000)"* (`Player.cpp:13954-13957`). `quest_template.ReqCreatureOrGOId` is signed and a gameobject objective is stored negative, so every "use/loot this object" quest named its objective to the client as if it were a **creature** entry of the same number | the progress toast and quest-watch row this packet drives; the log counter itself is a separate object field and stayed correct, so the quest still completed. Found by transcription, not by any scan or test — nothing pinned these bytes | `86def83f` |
| `SMSG_CHANNEL_NOTIFY` sent with a **zero-length body** when `Channel.RestrictedLanguageMode` refuses a line. `Channels::say`'s language arm returned `Send { body: Vec::new() }` under a comment reading *"A refused line is dropped silently, as upstream returns without a notice"* — but `Channel::Say`'s arm is `MakeMuted(data, m_name); SendToOne(data, guid); return;` (`Channel.cpp:642-648`): it sends the **muted** notice and the comment was simply wrong about the C++ | the client reads the notice byte and the channel name out of an empty frame, and the player who typed the refused line is told nothing at all. Off by default (`channel_restricted_language_mode: 0`), so it needs a realm that turned the restriction on. Found by transcription while migrating the family; no scan sees a builder that returns an empty `Vec` | `902df6ac` |

| `set_water_walk` and `set_feather_fall` sent a hard-coded `0` move counter. `Unit::SetWaterWalk` / `SetFeatherFall` read `player->GetSession()->GetOrderCounter()`, send, then `IncrementOrderCounter()`; the client echoes that counter in its ACK and **drops an order whose counter it has already carried out** | the *second* waterwalk or feather-fall a given player was ever handed could be discarded client-side while the server believed it had landed — reclaiming a corpse while Water Walking is the reachable case. Same shape as the forced speed changes, where it had already been found and fixed once | `606692e4` |
| `CMSG_FORCE_RUN_SPEED_CHANGE_ACK` relayed a bare `MSG_MOVE_HEARTBEAT` with the new speed dropped. `HandleForceSpeedChangeAckOpcodes` broadcasts `SetSpeed2Opc_table[MOVE_RUN][2]` — `MSG_MOVE_SET_RUN_SPEED` — with `newspeed` appended after the movement block (`MovementHandler.cpp:444-449`). The old comment says why: *"no typed vanilla MSG_MOVE_SET_RUN_SPEED"*, i.e. the dependency modelled no such message and the port sent the nearest thing it could express | observers got a position update that never mentioned the speed change and kept dead-reckoning the unit at its old rate — a stealthed or snared player sliding at the wrong speed until the next full update contradicted them. **Silent by construction**: a heartbeat relay IS a valid movement packet, so positions stayed right and nothing failed | `603789dc` |

| `SMSG_SUMMON_REQUEST` named the summoner's **zone**. `Spell::EffectSummonPlayer` writes `uint32(m_caster->GetAreaId())` — the ADT area under the summoner's feet (`SpellEffects.cpp:4370`) | the client renders that id's name in the accept dialog, so a summon from Old Town read "Stormwind City" and one from the Crossroads read "The Barrens". Both fields are plain `u32`s, so nothing downstream could tell. The fix had to resolve the area on the SUMMONER's task — the target may be on another map — so it now travels with the offer through `WorldCommand::OfferSummon` → `MapCommand::OfferSummonRemote` | `31e9ee9d` |

### Latent — a real code path, but no user-visible effect

Either the path is unreachable with stock data, or it is reached and the wrong bytes happen not to
change what the client shows. Worth fixing (the reference validates none of these fields, and a
builder that can refuse to send — or that cannot express the reference's shape — is a liability),
but do not describe them as bugs users have hit.

| Defect | Why it does not bite today | Commit |
|---|---|---|
| `Mail_MailType` has no `Item` (5) variant, so the port's `_ =>` arm relabelled such mail as `Creature` (3) AND wrote a spurious 4-byte sender — shifting every later field in the rest of the inbox | upstream marks `MAIL_ITEM` `NYI` and never creates one; it would take a mail row arriving another way, e.g. `dbtool migrate-players` | `b6a20dbe` |
| `Map`/`Area` as closed enums: `EffectBind` defaulted an unknown id, the login path refused it outright, a far teleport to an unnamed map returned early, and `MSG_CORPSE_QUERY` collapsed its *entire* reply to "not found" (not just one field) on an unnamed corpse or ghost-entrance map | measured: the enums cover **every** id in the client's `AreaTable.dbc` (1081) and `Map.dbc` (44) | `77410f0c`, `fdbeff54`, `dc661347` |
| `BuybackSlot` enum (69..=81) fails to parse the **whole** `CMSG_BUYBACK_ITEM` packet on any other value; the reference reads a plain `uint32` and range-checks it later, inside `GetItemFromBuyBackSlot` | a stock client's buyback UI only ever offers 69..=80 | `4116a9d9` |
| `CMSG_WHO`'s `level_min`/`level_max` read as `Level::new(x as u8)` — a lossy cast, not a checked one — where the reference reads plain `uint32`s and never narrows them | the stock client's own `/who` level slider only ever sends `0..=100` | `18a5cedd` |
| `GmTicketType` accepts only `1..=10` and returns `Err(EnumError)` on anything else, `0` included, while `HandleGMTicketCreateOpcode` reads a plain unvalidated `uint8 category` | the stock client's ticket UI only ever emits `1..=10` | `1e95c85f` |
| `CMSG_GMTICKET_CREATE`'s Behaviour/Harassment tail: the typed model **inflates** the trailing compressed chat log during parsing, with `decoder.read_to_end(&mut buf).unwrap()` — a panic on the network path for a malformed blob. `HandleGMTicketCreateOpcode` never inflates it at all: it reads `chatDataLineCount` and `chatDataSizeInflated` and then `recv_data.read_skip(chatDataSizeDeflated)` | a stock client sends a well-formed zlib stream, so the panic needs a modified client. Same shape as `CMSG_UPDATE_ACCOUNT_DATA`'s inline inflate, which `FORK.md` names as a fork reason | `1e95c85f` |
| `CMSG_GMSURVEY_SUBMIT` modelled as a **fixed array of ten** `{u32 question, u8 answer, CString comment}` where `HandleGMSurveySubmitOpcode` breaks the run on the first `questionId == 0` and reads the closing comment straight after that word. Ten is the ceiling, not the shape. The model also demands `body_size` in `65..=2870`, where the reference's shortest valid body is 9 bytes (`u32` survey id + terminating `0` + an empty comment) | unreachable in this port: the survey is only shown after `SMSG_GM_TICKET_STATUS_UPDATE` with status 3, which needs the GM-side ticket resolution this port does not have, so no stock client can send one | `1e95c85f` |
| `SMSG_AUCTION_COMMAND_RESULT`'s `AUCTION_ERR_INVENTORY` arm writes the inventory code as a **`u8`** (`InventoryResult::as_int()` is a `u8`) where `SendAuctionCommandResult` writes `data << uint32(invError)` (`AuctionHouseHandler.cpp:79`) — a 13-byte body where the reference sends 16, with the client reading three bytes past the frame. The typed model also inverts the reference's nesting: upstream `switch`es on the **error** and this model branches on the **action** first | this port's auction handlers never take that arm at all — `auction_state.rs` answers with `ErrItemNotFound`, `ErrNotEnoughMoney`, `ErrDatabase`, `ErrBidOwn`, `ErrBidIncrement`, `ErrHigherBid` and `Ok`, and nothing constructs `ErrInventory`. So the wrong width was never on the wire | `afed436e` |
| `SpellCastTargets`: the typed model reads **nothing** for `TARGET_FLAG_LOCKED` (`0x4000`, its `UNK1`) where `SpellCastTargets::read` reads a gameobject packed guid (`Spell.cpp:253-254`), and reads `TARGET_FLAG_UNIT_ENEMY` (`0x0080`, its `OBJECT_UNK`) in the GAMEOBJECT arm behind an `else if` where the reference reads it in the UNIT arm. Either mismatch **desynchronises the rest of the block**, which is variable-length packed guids — nothing downstream can resynchronise | the real 1.12.1 client never puts `LOCKED` on the wire: benilla's `messages::spells::cast_spell_gameobject` records a whole-image census of every write to the outgoing mask word at `0xceac5c` (one `movw` restore, eleven `orb` sites) with no `0x4000` among them — the client consumes the bit in its own targeting word and sets `GAMEOBJECT` instead. `UNIT_ENEMY` costs a byte count only when paired with `UNIT` or `GAMEOBJECT`, which the client does not send either | `85f9b833` |
| `MSG_RAID_TARGET_UPDATE`'s whole-list reply modelled as a **fixed array** (`RaidTargetUpdate[8]`) where `Group::SendTargetIconList` (`Group.cpp:653-663`) writes a list terminated by the frame, skipping empty slots (`if (!m_targetIcons[i]) continue;`). Every reply went out 73 bytes with eight rows instead of `1 + 9n`; a raid with no marks could not be answered at all — the shortest body the model could produce was 73 bytes where the reference sends 1 | the padding rows are `(slot, 0)`, and a `0` guid on a slot means "nothing marked" — the same state the server holds — so the client lands where it should. This is the wrong bytes, not the wrong outcome. vmangos agrees with CMaNGOS here, so benilla's parser reads both forms | `ae6efb43` |
| Three closed-enum gates on OPEN fields, all removed while migrating their senders: `Emote::try_from(id)` on all seven `SMSG_EMOTE` sends (`Unit::HandleEmoteCommand` writes `uint32(emote_id)` unvalidated, and the ids arrive from EventAI rows and `broadcast_text`, i.e. from DATA); `Area::try_from(area)` wrapping the `SMSG_EXPLORATION_EXPERIENCE` send; and `u8` narrowing of `CMSG_STANDSTATECHANGE` / `CMSG_SETSHEATHED` at the SESSION boundary, ahead of the handlers' own range checks | measured, all three: the typed `Emote` covers every id `SharedDefines.h` names (117, checked id for id) and `Area` covers every id in the client's `AreaTable.dbc`, so neither gate ever refused a real value; and no stock client sends a stand state or sheath state above 255. The exploration one had the worst SHAPE of the three — the guard wrapped only the send, so a miss would have dropped the "Discovered X" line while `grant_xp` right below it still paid out — and the narrowing one the worst failure mode: a crafted `256` wrapped to `0` and was ACCEPTED as STAND / unarmed rather than dropped | `83f97762`, `18a43362` |
| `SMSG_ITEM_QUERY_SINGLE_RESPONSE` clamps two plain `uint32`s through closed enums in `bin/vanilla-world/src/query.rs`: `ItemStatType::try_from(..).unwrap_or_default()` (an unmodelled stat type becomes **Mana**) and `Skill::try_from(..).unwrap_or(Skill::None)` (an unmodelled skill becomes **no requirement at all**). The reference writes `pProto->ItemStat[i].ItemStatType` and `pProto->RequiredSkill` unvalidated (`ItemHandler.cpp:323,335`) | measured against the live DB: `stat_type` holds only `{0,1,3,4,5,6,7}`, exactly gtker's coverage. `RequiredSkill` holds one id gtker lacks — `242`, on Lucius's Lockbox (7869) — but 242 is absent from the client's own `SkillLine.dbc` (123 rows), so nothing renders differently, and `CanUseItem` gates on the proto rather than the wire | not yet migrated |

### Checked and clean — do not re-investigate

The scans cannot evaluate an enum with no same-named C++ counterpart, so these were compared by
hand. Each looked like a gap and is not one:

| Enum or field | Verdict |
|---|---|
| `GuildCommandResult` | A real gap — it stops at `0x0E` and lacks `ERR_GUILD_RANKS_LOCKED` (0x11), `ERR_GUILD_RANK_IN_USE` (0x12), `ERR_GUILD_IGNORING_YOU_S` (0x13) — but **unreachable**: upstream declares those three in `Guild.h` and never sends them from anywhere. |
| `QuestGiverStatus` | Covers `DIALOG_STATUS_NONE`..`REWARD2` (0..7), which is the whole sendable set. `DIALOG_STATUS_UNDEFINED` (100) is a `ScriptCall` sentinel that `QuestHandler.cpp:63,76` always replaces with `getDialogStatus(...)` before the packet is built. |
| `Map`, `Area` | Measured against the client's own DBCs: every id is covered. Recorded above as latent for the *code paths*, not for coverage. |
| `SMSG_QUESTGIVER_QUEST_DETAILS` / `SMSG_QUESTGIVER_OFFER_REWARD` reward lists | This port keeps the **non-zero** reward slots; the reference counts the non-zero slots (`m_rewitemscount`, `QuestDef.cpp:146-168`) and then writes the FIRST that many, so a row with a HOLE — `RewItemId = [0, 1234, 0, 0]` — makes upstream send a count of 1 and item `0`, naming nothing. Measured against the live 1.12.1 world database: **no** `quest_template` row has a hole in `rewitemid1..4` or in `rewchoiceitemid1..6`, so the two rules are byte-identical on stock data. Not a divergence in play, and the port's rule is the sane reading of a hole. (The *details emote* count is a different rule again — last non-zero index plus one, holes written as zero pairs — and this port follows it exactly.) |

## Known caller-side divergences (layout is right, behaviour is thinner)

Not wire defects — the builder matches the C++ — but the caller does less than the reference.
Recorded here so the next person does not re-derive them, and so they are not mistaken for
finished work.

| Divergence | Where |
|---|---|
| `ReputationMgr::SendState` writes a placeholder count, the faction that changed, and then every *other* faction whose `needSend` flag is set, patching the count afterwards. This port has no `needSend` flag and always sends a single row. `wire::server::notices::set_faction_standing` takes a slice, so the batching can arrive without touching the wire | `world.rs` `set_one_faction_reputation` |
| `Unit::SetHover` has a client-controlled arm (`SMSG_MOVE_SET_HOVER` / `SMSG_MOVE_UNSET_HOVER`) that this port never reaches — hover arrives only through creature scripts and summon flags. The two opcodes deliberately have **no builder** rather than an untested one | `wire::server::movement_flags` |
| Only the RUN row of `SetSpeed2Opc_table` is reachable: `CMSG_FORCE_RUN_SPEED_CHANGE_ACK` is the one speed ack this port handles. The other five rows get no mapping rather than an unreachable one | `wire::server::movement_relay` |

## Waiting on a real client

No 1.12.1 client has been pointed at this branch. Most of what that leaves open is ordinary risk —
a transcribed layout either matches the C++ or does not, the golden tests decide that without a
client, and the e2e suite (see [Verification](#verification)) drives 42 end-to-end flows through the
whole stack. These are the ones a client would actually *settle*, because neither the C++ nor an
independent Rust implementation of it can:

| Question | What to watch | Why the C++ cannot answer it |
|---|---|---|
| `CMSG_GMTICKET_UPDATETEXT`: does the client put a `GmTicketType` byte in front of the text? | the body length against the text typed — `len + 1` is CMaNGOS, `len + 2` is vmangos | CMaNGOS and `wow_world_messages` (following vmangos) disagree, and the disputed field is last, so neither reading desynchronises. An INBOUND layout is a question about the client, not about a server: "CMaNGOS wins" is the procedural default here, not evidence. See `crates/wire/FORK.md`. |
| `SMSG_QUESTUPDATE_ADD_KILL`: does the corrected gameobject id (`entry \| 0x8000_0000`) make the progress toast name the right objective? | the floating "Objective: n/m" text on a use/loot-object quest | the bytes are now the reference's, which is what this port owes; whether the client's quest-watch row keys on that word is a client-side question. Fixed in `86def83f`. |
