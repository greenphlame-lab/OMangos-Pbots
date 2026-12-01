# Upstream → OMaNGOS porting map

This file lets a human or an LLM agent locate the Rust counterpart of any changed C++ symbol when
carrying CMaNGOS community changes forward, and translate it idiomatically. Pair it with
[`UPSTREAM_SYNC.md`](./UPSTREAM_SYNC.md) (what baseline each area is synced to) and the
[`/port-upstream`](../../.claude/skills/port-upstream/SKILL.md) skill (the automated procedure).

## Upstream sources

| Repo | Remote | Role | Local reference checkout |
|---|---|---|---|
| Core (classic) | `cmangos/mangos-classic` | C++ server — the behavioural oracle | `../mangos-classic` |
| classic-db | `cmangos/classic-db` | World content data (continuously updated) | `../../classic-db` |
| Core (tbc) | CMaNGOS tbc | Future expansion reference | `../../cmangos-tbc` |
| tbc-db | `cmangos/tbc-db` | World content data (continuously updated) | `../../tbc-db` |
| Core (wotlk) | CMaNGOS wotlk | Future expansion reference | `../../cmangos-wotlk` |
| wotlk-db | `cmangos/wotlk-db` | World content data (continuously updated) | `../../wotlk-db` |
| PlayerBots (classic) | `cmangos/playerbots` **`master`** | Bot-AI behavioural oracle for `crates/playerbot*`; currently unbaselined | `<upstream>/src/modules/PlayerBots` |

> **The oracle was an Eluna fork until 2026-08-05 and is now upstream `cmangos/mangos-classic`.**
> The fork carried the SoloCraft and Dual Spec gameplay mods baked into `Player.cpp`, `Unit.cpp`,
> `StatSystem.cpp`, `Map.cpp`, `World.cpp` and `CharacterHandler.cpp` — a real hazard for a faithful
> port, managed until now by the do-not-port notes in `COVERAGE_GRANULAR.md` rather than by
> construction. No mod behaviour reached `crates/` (verified). See `UPSTREAM_SYNC.md` for the
> re-anchored baseline and the 136-commit backlog the switch revealed.

Paths below are relative to a core checkout's `src/` unless noted.

### PlayerBots oracle & provenance

The server-side bots are a first-class Rust **refactor** of the C++ `cmangos/playerbots` module at
`<upstream>/src/modules/PlayerBots`,
not a 1:1 port: `crates/playerbot-world` (the `World` seam + `MockWorld`), `crates/playerbot` (the
behaviour-tree AI, generic over `W: World`), and `crates/playerbot-host` (the native in-map `World`
impl), gated by the default-on `playerbots` feature (see `docs/porting/PLAYERBOTS.md`). Because the
`&mut self` + generic-`W` refactor structurally forks the AI from upstream (PLAYERBOTS.md D8), the
AI carries dense `PlayerBots …` doc-comments naming the behaviour it mirrors **instead of** `upstream:`
tags; only the `playerbot-host` adapter, which ports CORE server behaviour (CheckCast-style
validation, server movement), uses the normal `// upstream: classic/src/...` namespace.

Player vs. bot accounts are separated by the `realm.account.kind` enum (`'player'` | `'bot'`,
default `'player'`; migration `crates/db/migrations/realmd/0005_account_kind.sql`) — the random-bot
factory creates accounts with `kind = 'bot'`.

### First-party plugin ABI (no upstream counterpart)

The WASM plugin layer replaces Eluna, so most of its hooks cite the Eluna event they recreate:
`// upstream Eluna: PLAYER_EVENT_ON_GIVE_XP`. Some of the surface has **no** counterpart in either
CMaNGOS or Eluna — the veto hooks (`on-can-trade`, `on-can-send-mail`, `on-can-take-mail-item`,
`on-can-auction`, `on-can-resurrect`), the host functions they need to act on a verdict
(`player.kick`, `player.send-addon-message`, `player.get-gm-level`, `host.server-announce`), and the
deferred-reward seam that makes a value-returning hook possible at all.

Those carry a first-party tag instead, in the same spirit as the `PlayerBots …` convention above:

```rust
// OMaNGOS plugin ABI (first-party; no CMaNGOS/Eluna counterpart): <one line of why it exists>
```

A parity sweep must not report these as unported: there is nothing upstream to port them from. The
design and the reasoning live in `docs/design/plugins.md` (the "Bidirectional hooks" section) and
`docs/design/plugins-eluna-parity.md` (the "First-party hooks" table).

## Provenance tags (the locator)

Every non-trivial ported Rust item carries a doc-comment tag naming the C++ symbol it came from. This
is what makes an upstream diff mechanically traceable to Rust code.

**Grammar:**

```
upstream: <expansion>/<path-from-repo-root> [<C++ symbol>]
```

- `<expansion>` is `classic` (today), or `tbc`/`wotlk` later.
- `<path-from-repo-root>` starts at `src/...` (or `sql/...`, `dep/...`).
- `<C++ symbol>` is the function/struct/enum, optionally `Type::method`. Omit for whole-file ports.

**Examples** (as used in `crates/shared/src/guid.rs`):

```rust
//! upstream: classic/src/game/Entities/ObjectGuid.{h,cpp}

/// upstream: classic/src/game/Entities/ObjectGuid.h `ObjectGuid`
pub struct ObjectGuid(u64);
```

Place the tag on the module (`//!`) for whole-file ports and on the item (`///`) for specific
symbols. Find Rust counterparts of a changed C++ symbol with:

```
rg "upstream:.*ObjectGuid"        # by symbol or file
rg "upstream:.*Entities/Player"   # by C++ path
```

### The grammar above is aspirational, not enforced — and a lint was considered and rejected

Census of the tree on 2026-08-06 (`grep -r 'upstream:' --include='*.rs' crates/ bin/ tools/`):

| shape | count |
|---|---|
| **total `upstream:` tags** | **18,768** |
| carrying the documented full `classic/src/...` path | 3,058 (16%) |
| starting at a bare filename (`Object.cpp`, `LootMgr.h`) | 1,319 |
| using brace expansion (`ObjectGuid.{h,cpp}`) | 48 |
| naming only a C++ **enum constant** (`SCRIPT_COMMAND_*`), no file at all | 44 |

So ~84% of tags do not match the grammar this section documents, and the section's own worked
example (`ObjectGuid.{h,cpp}`) is one of the shapes that does not. The brace form and the
symbol-only form are what hid ~45 dbscript dispatch tags from a file-based symbol sweep — that is a
real cost, and it is how a "missing symbol" finding gets raised against code that is in fact ported.

**Decision: no lint.** A hard `ast-grep`/CI gate on tag grammar would fail on ~15,700 existing sites
on the day it lands, which makes it a tree-wide rewrite disguised as a lint — and a mechanical
rewrite of 15,700 provenance tags is exactly the kind of change that quietly breaks the traceability
it claims to protect. A lint is worth adding *after* a deliberate normalization pass, not as the
thing that forces one.

**What to do instead, until then:**

- **New tags use the full form** — `upstream: classic/src/game/<path> [<Symbol>]`. Prefer it even
  when the short form would be unambiguous.
- **Never tag with a symbol alone.** If the C++ item is an enum constant or a macro, name the file it
  lives in as well; a sweep that cannot map a tag to a file cannot tell ported from missing.
- **Prefer two tags over one brace expansion.** `ObjectGuid.{h,cpp}` is unsearchable by path.
- **When a sweep reports a symbol "missing", grep for the symbol name before believing it** — check
  this table first. Several findings on this campaign were tag defects, not port gaps.

## Subsystem → Rust location

| C++ area (`src/...`) | Rust crate / module | Notes |
|---|---|---|
| `game/Entities/ObjectGuid.*` | `crates/shared` | Done (baseline). Value primitives only. |
| `shared/Util/ByteBuffer.h`, `game/Server/WorldPacket.h` | `crates/wire` | `crates/wire` owns the inbound frame, the vendored benilla message layer (`messages`, `primitives` — see `crates/wire/FORK.md`), and reference-verified layouts for every opcode. An opcode it does not model is `ClientPacket::Unhandled` — the frame is read whole so the stream stays aligned, and the number is logged. There is no fallback parser. |
| `game/Server/Opcodes.*` | `crates/wire` (`opcodes`, `messages::opcode`, `login`) | Both opcode sets are first-party. The two world tables (161 consts read by line from `Opcodes.h`; 421 vendored from benilla/vmangos) agree on all 91 shared names, held by `opcodes::tests::the_two_opcode_tables_never_disagree`; the realm ones are `wire::login`'s `CMD_AUTH_*`. |
| `game/Entities/Unit.cpp` (`MovementInfo::Read/Write`), `WorldSession::HandleMovementOpcodes` | `crates/wire` | Hand-written movement parse/serialize + relay body; golden byte tests pin each layout to the C++ packet construction. |
| `realmd/AuthSocket.*` | `crates/auth` | SRP6 via the `wow_srp` crate (purpose-built for WoW). |
| `game/Server/AuthCrypt.*` | `wow_srp::vanilla_header` | World-header stream cipher + auth-session proof, via `wow_srp` (not hand-rolled). |
| `realmd/RealmList.*` | `crates/auth` + `bin/realmd` | Realm-list protocol + the realmd binary. |
| `game/Server/WorldSocket.cpp` (`HandleAuthSession`) | `bin/vanilla-world` + `crates/auth` → `world` | World handshake: auth-session digest (`session_digest`) + the world server binary. |
| `game/Server/DBC*.{h,cpp}` (`DBCStores`, `DBCStructure`, `DBCfmt`) | `crates/dbc` | Pure-Rust binary parser + typed stores. |
| `game/vmap/*` | `crates/nav` (`nav-query`) + `crates/terrain` | `.map` height (`terrain`) + `.vmap` collision / line-of-sight / `getAreaInfo` (`nav-query`, `parry3d` BVH); all-Rust, ADR 0013. |
| `game/Maps/GridMap.cpp` (`TerrainInfo::GetAreaFlag`/`GetAreaInfo`) | `crates/world-core` → `world::area_at_parts` + `crates/dbc` (`Dbc::wmo_area`) + `crates/nav` (`NavMap::area_info`) | The WMO-interior area override: the collision BVH's downward probe yields `(rootId, adtId, groupId)`, `WMOAreaTable.dbc` maps it to an area, and the flat ADT grid is the fallback. |
| `game/Maps/GridMap.cpp` (`TerrainInfo::getLiquidStatus`) + `game/vmap/WorldModel.cpp` (`WmoLiquid`) | `crates/world-core` → `world::liquid_status_parts` + `crates/nav` (`NavMap::liquid_level`) + `crates/dbc` (`Dbc::liquid_flag_index`) + `crates/terrain` (`HeightMap::liquid_status`) | The two liquid layers: a WMO group's `MLIQ` volume from the `.navbvh` first (the only source on a WMO-only instance — Molten Core's lava, Gnomeregan's slime), the ADT `MCLQ` grid second. |
| `game/MotionGenerators/PathFinder.*`, `MoveMap.*` | `crates/nav` (`nav-geom` + `nav-build` + `nav-query`) | All-Rust: `rerecast` gen + a Detour-style polygon-corridor query with edge-overlap sub-tile links (ADR 0013 + 0014, was namigator/Recast+Detour). Transport decks and elevator cars get per-display model navmeshes (`contrib/mmap` `buildGameObject` → `nav_build::generate_model_navmesh`, loaded as `GetModelNavMeshQuery` → `NavMap::find_model_path`). Terrain tiles build under `contrib/mmap` `getTileConfig` (the generator's per-map / per-tile JSON config, `nav_build::GeneratorConfig`) and carry `TerrainBuilder::loadMap` / `loadVMap`'s liquid surfaces as `NAV_AREA_WATER` / `NAV_AREA_MAGMA_SLIME` polygons. |
| `dep/recastnavigation/{Recast,Detour}` | `vendor/rerecast` (gen) + `crates/nav-query` (query) | All-Rust reimplementation: Recast nav-mesh gen (`rerecast`) + a first-party Detour-style corridor+funnel query (`nav-query`); no FFI, no `unsafe`. |
| `game/Entities/*` (Unit, Player, Creature, GameObject, Item, Pet, …) | `crates/world-core` → `entities/` | The cohesive gameplay graph. |
| `game/Spells/*` | `crates/world-core` → `spells/` (+ `auras/`) | |
| `game/Spells/Scripts/Scripting/ClassScripts/*.cpp` | `crates/content/src/spells/{druid,hunter,mage,paladin,priest,rogue,shaman,warlock,warrior}.rs` + `crates/world-core` class-family seams | Full nine-class gameplay ownership: native scripts live in `content`; shared spell/aura/proc, stats/regen, equipment/set/relic, trainer, and encounter dispatch lives in `world-core`. Audited at CMaNGOS `ca0775fe352fb67a0e82dc6051f0563187d569a5`; see `reports/parity/CLASS_PARITY.md`. |
| `game/Maps/*`, `game/Grids/*` | `crates/world-core` → `maps/` | Map-owned state; parallel map workers. |
| `game/Movement/*`, `game/MotionGenerators/*` (non-Detour) | `crates/world-core` → `motion/` (`spline`, `move_spline`, `motion_master`, `util`) + `world/motion_state.rs` for the map-side seams | Generators are pure decision functions: `decide` returns a `MotionAction` and the world performs the nav + packet IO it implies. Wire bodies live in `crates/wire` (`monster_move_*_body`). |
| `game/Combat/*` | `crates/world-core` → `combat/` | |
| `game/AI/BaseAI/*`, `game/AI/EventAI/*` | `crates/world-core` → `ai/` | EventAI is data-driven (DB tables). |
| `game/AI/ScriptDevAI/*` | `crates/content` | Native Rust port of the 196 scripts. |
| `game/DBScripts/*` | `crates/world-core` → `ai/` (interpreter) | Data-driven, reads DB tables. |
| `game/Quests/*` | `crates/world-core` → `quests/` | |
| `game/Loot/*` | `crates/world-core` → `loot/` | |
| `game/Groups/*`, `game/Guilds/*` | `crates/world-core` → `groups/`, `guilds/` | |
| `game/Reputation/ReputationMgr.*` | `crates/world-core` → `world/` (+ `session/`, `entities/`, `conditions/`) | Faction standing, rank, at-war, force-reactions. State threaded through the player graph, not a standalone manager. |
| `game/AI/PlayerAI/{PlayerAI,CharmAI}.*` | `crates/world-core` → `world/` | Charmed-player AI — per-class `CharmAI` seeds `ExecuteSpells`. Autonomous driver in the `m7/pet-charm` worktree. |
| `game/Accounts/AccountMgr.*` | `bin/realmd` → `admin/` (+ `crates/auth`, `bin/vanilla-world`) | Account CRUD via the gRPC admin control plane; password hashing via `wow_srp`. |
| `game/Chat/*` | `crates/world-core` → `chat/` | |
| `game/Mails/*`, `game/AuctionHouse/*`, `game/Trade/*` | `crates/world-core` → `mail/`, `mass_mail/` + `world/mass_mail_state.rs`, `auction/`, `trade/` | Cross-map → channel-addressed services. `MassMailMgr` is registry-owned rather than map-owned: a mass mail's receiver set spans every map, so the queue, its per-tick drain and the `SendEventMails` hook all live on the world loop behind `WorldCommand::MassMail`. |
| `game/BattleGround/*` | `crates/world-core` → `bg`, `bg_wsg`, `bg_ab`, `bg_av`, `world/battlegrounds.rs`, `world/bg_spawn_event.rs` | All three classic battlegrounds are ported; see the BattleGrounds row of `UPSTREAM_SYNC.md` for the per-feature detail. The `BattleGround` base class is split: the pure match rules live in the `bg_*` modules, the engine side (packets, spawns, world states) in `world/`. This row previously said "later phase", which had been wrong for a long time. |
| `game/Globals/*` (ObjectMgr, SharedDefines) | `crates/world-core` → `world/` + `crates/shared` | Singletons become owned services. |
| `game/World/World.*`, `mangosd/*` | `bin/vanilla-world` + `crates/world-core` → `world/` | Global tick, service registry, runtime wiring. |
| `game/Weather/Weather.*` | `crates/world-core` → `weather/` + `::world` | Per-zone weather state; map-task-owned, `game_weather` season chances shared read-only. |
| `game/Addons/AddonHandler.*` | `bin/vanilla-world` → `addons` | `SMSG_ADDON_INFO` built in the auth handshake; hand-serialized (typed model omits the 1.12 public key). |
| `game/Cinematics/{CinematicMgr,M2Stores,M2Structure}.*`, `Player::SendCinematicStart` | `crates/world-core` → `cinematics/` + `world/`, `crates/dbc`, `tools/extractor` | Fully ported, including the server-side camera follow. `extractor cameras` writes the ten `CinematicCamera.dbc` models to `<data_dir>/cameras/*.m2` (they live in `model.MPQ`); `cinematics::load_m2_cameras` parses their splines at startup into the `sFlyByCameraStore` equivalent; `CMSG_NEXT_CINEMATIC_CAMERA`/`CMSG_COMPLETE_CINEMATIC` summon and tear down a `VISUAL_WAYPOINT` remote-sight object that the 200 ms follow walks along the path with the player's camera bound to it. `ForceLoadGrid`/`SetActiveObjectState` are inert here — this port has no grid sleeping. **No player can see a difference**: the 1.12 client renders the movie from its own data, so the reach is which world the client streams during 10 race/gameobject cinematics. This row previously read "data-blocked", which was wrong — the models were always in the client, only the extractor pass was missing. |
| `game/GMTickets/GMTicketHandler.*` | `bin/vanilla-world` → `gmticket` | Player-facing ticket CRUD (DB-backed, hand-serialized replies); GM resolution gated on the admin API. |
| `sql/base/*.sql` | `crates/db/migrations` via `bin/dbtool schema` | Transpiled once, committed. |
| `database/` (classic-db) | `bin/dbtool import` | Not vendored; imported into Postgres. |
| A CMaNGOS realm's **player data** (`realmd` + `<realm>_characters`) | `tools/dbtool migrate-players` | Not a port of upstream code — a one-way data migration for operators moving an existing realm onto OMaNGOS. See the player-table correspondence below. |

### CMaNGOS player tables → OMaNGOS (`dbtool migrate-players`)

The character schema is a **remodel** of upstream's, not a rename of it, so this table records the
correspondence the migration implements. Only the rows that are *not* a straight rename are listed;
everything else maps column-for-column with snake-cased names.

| CMaNGOS | OMaNGOS | Transform |
|---|---|---|
| `realmd.account.gmlevel` | `realm.account.security_level` | Rename. |
| `realmd.account.v` / `.s` | `realm.account.password_verifier` / `.salt` | `BN_bn2hex` big-endian hex → little-endian `bytea`. The verifier is bound to the username, which carries over unchanged, so logins keep working. |
| `realmd.account_logons` | `realm.account.last_ip` / `.last_login` | Upstream moved these out of `account`; the latest logon row supplies them. |
| `characters.playerBytes` | `skin`, `face`, `hair_style`, `hair_color` | Byte 0..3 of the packed field. |
| `characters.playerBytes2` | `facial_hair`, `bank_bag_slots` | Bytes 0 and 2. |
| `characters.power1..power5` | `character.power` | Lossy: only the class's active pool. Vanilla hunters and druids are **mana**. |
| `characters.taximask` / `.exploredZones` | `bytea` | Space-separated decimals → 8 / 64 little-endian `u32` words. |
| `characters.watchedFaction` | `watched_faction` | `0xFFFFFFFF` ("none") → `-1`. |
| `characters.honor_standing` | `last_week_standing` | **Semantic drift**: upstream stores the current standing, this port last week's position. Carried verbatim and reported. |
| `character_homebind` | `character.home_map/zone/x/y/z` | Table → columns. |
| `characters.stable_slots` | `character_stable` | Column → table. |
| `character_tutorial` (per character) | `account_tutorial` (per **account**) | Eight `u32`s packed into one `bytea`; the first character's flags win. |
| `item_instance.enchantments` | `perm_enchant_id`, `temp_enchant_id`, `temp_enchant_expires_at` | 7 slots x (id, duration, charges) → typed columns. Slots 2..6 are random-property and regenerated from `randomprop_id`. |
| `item_instance.charges` | `spell_charges` | Lossy: 5 counters → 1. |
| `item_instance.giftCreatorGuid` | `character_gifts` | Column → table. |
| **`character_inventory.bag`** | `character_inventory.bag` | **Changes meaning**: upstream stores the container's *item guid*, this port the container's *slot* (255 built-in, 19..22 equipped, 63..68 bank). A straight copy scatters every bagged item. |
| `mail.itemTextId` + `item_text` | `mail.body` | Resolved and inlined; there is no `item_text` table. |
| `mail_items` | `mail.item_guid` / `.item_entry` | Inline single attachment, matching vanilla's one-per-mail limit. |
| `auction` | `vanilla.auction` | Rename only; classic's is already denormalized. |
| `pet_aura`, `equipmentCache`, `extra_flags`, `online`, `is_logout_resting`, `fishingSteps` | — | No target column. Dropped and named in the run report. |

## Recurring translation idioms

When porting, prefer these established mappings (keep behaviour faithful, idiom Rust):

- **`ByteBuffer << / >>` / opcodes** → `crates/wire`. Read inbound frames with
  `wire::read_client_message`; build outbound bodies with the `wire` builders. **Do not add
  `wow_world_messages` back** — its closed Rust enums over open wire fields are the defect this
  port migrated away from (a strict enum drops or panics on values the 1.12 client legitimately
  sends), and it is no longer in the workspace at all. A packet `wire` does not model yet is a
  packet to add there, from the C++ layout, with a golden byte test.
- **Wire field types** → the integers the C++ reads. A field read as `recv_data >> uint8` is a `u8`
  in `wire`, never an enum, even when today's values look like a closed set. Enum conversion, range
  checks and sentinel handling belong in `world-core`, where a bad value is logged and shrugged off
  rather than dropping the frame on the network path.
- **`uint64` GUID fields** → [`shared::ObjectGuid`]. Raw `u64` only at the DB/wire boundary.
- **Unsigned ints (`uint32`, `uint64`)** → keep `u32`/`u64` in Rust; the DB widens (`u32`→`bigint`,
  `u64`→`bigint` reinterpret). Convert only at the sqlx boundary.
- **Manager singletons (`sObjectMgr`, `sWorld`, `sMapMgr`)** → owned services, reached by `&`/channel,
  never global mutable state. No `Arc<Mutex>` to emulate a singleton.
- **`m_*` member fields** → plain struct fields (public where the C++ exposed accessors that do no
  work; methods only where an invariant is maintained).
- **`enum Foo { FOO_A, FOO_B }`** → `#[repr(...)] enum Foo { A, B }`; closed sets stay enums, matched
  exhaustively. Bitmask enums → `bitflags` only if a flag set, else plain consts.
- **Virtual AI (`UpdateAI`, ScriptedAI)** → in `content`, an enum/trait per the closed script set; the
  imperative `m_creature->CastSpell(...)` style ports directly since maps are single-threaded inside.
- **`MANGOS_ASSERT` / `sLog.outError` + shutdown** → `Result` propagation (`thiserror` in libs,
  `anyhow` in bins) or a documented `expect` only where the invariant is provably upheld.
- **Indexing (`vec[i]`)** → `.get(i)` (the `clippy::indexing_slicing` lint enforces this).

## Do NOT port (handled differently or omitted)

| C++ area | Disposition |
|---|---|
| `game/LuaEngine/*` (Eluna) | Replaced by the WASM mod layer (`crates/wasm-host` + `wit/`); design in [`docs/design/plugins.md`](../design/plugins.md) (ADR 0007). Hook *call sites* are recreated; the Lua engine itself is not ported. |
| `game/PlayerBot/*` | Integrated later from the separate Rust PlayerBots project; not ported here. |
| `mangosd/MaNGOSsoap.*`, `RASocket.*`, `CliRunnable.cpp`, SOAP | Omitted entirely; the gRPC admin control plane replaces the SOAP/RA/in-process-console admin surface (headless daemons, no REPL). |
| `game/Tools/PlayerDump.*`, `game/Tools/CharacterDatabaseCleaner.*` | Deferred (named). GM/DB-maintenance tooling — `.pdump write`/`load` character serialization and the orphaned-`character_*`-row startup sweep. Candidates for the gRPC admin control plane / a `bin/dbtool` maintenance subcommand. |
| `game/Server/PacketLog.*` (+ the `PacketLogFile` config key) | Deferred (named), **not** rejected. The PKT 3.1 capture writer: every packet in and out of a session, appended to a `.pkt` file when `PacketLogFile` is set. `crates/golden` already *consumes* PKT captures, so the only thing missing is the producer — which means every golden fixture must currently be captured from CMaNGOS and none can be captured from OMaNGOS itself, so the port cannot record its own behaviour for regression. Zero gameplay reach and pure developer value, which is why it keeps losing to gameplay work; it belongs with the session socket layer (`bin/vanilla-world/src/server.rs`) plus a `[server] packet_log_file` key. Recorded here because it was previously in neither the ported nor the do-not-port column. |
| `game/Chat/debugcmds.cpp` (the `.debug` family) | **Partly ported.** `debugCommandTable` (Chat.cpp:238-281) has ~45 leaves; the port carries `bg` (see the `ToggleTesting` row below). Three groups are **deliberately not ported**: `visibility {atclient,isvisible}`, `perf {tempspawn,gridsloaded}`, `spawn list` and `transports` — all pure read-outs that the read-only `WorldInspectService` + `omangos-mcp` + `bot-inspector` answer for any entity on any map rather than only the GM's own selection (see [`docs/inspection.md`](../inspection.md)). The rest is genuinely absent. **The largest block is architecturally blocked, not merely unwritten**: `get/set/mod value{,byindex,byname}`, `get/set/moditemvalue`, `listupdatefields` and `byte` all poke `Object::m_uint32Values` by numeric index, and this port has no such array — entities are typed Rust structs and the wire block is built as a typed `UpdateMask::Player(UpdatePlayer)` (`crates/world-core/src/update.rs`), with `crates/world-core/src/raw.rs` able to *serialize* an arbitrary `(index, value)` pair but with no server-side store behind it. Faking those leaves by sending a client-only values update would be a divergence (upstream mutates server state, which then propagates), so they need the object-model decision made first. The remainder are ordinary ports of varying size: `anim`, `setaurastate`, `moveflag`, `taxi`, `lootrecipient`, `spellcoefs`, `spellmods`, `getitemstate`, `spellcheck`, `utf8overflow`, `chatfreeze`, `opcode{out,inc}history` (needs a per-session opcode ring), `debugflags` (needs `CMDebugFlags` **and** its read sites, same trap as `ToggleTesting`), `script {help,command}` (needs `InstanceData::{Show,Execute}ChatCommand`), `play {cinematic,sound,music,petdismiss}`, all thirteen `send *` leaves (each is one hand-built body through `MapState::send_raw`), all four `dbscript*`, and `packetlog` (the toggle for the `PacketLog.*` row above). |
| `game/BattleGround/BattleGroundMgr::ToggleTesting` (+ `BattleGroundQueue::{Is,Set}Testing`, the `.debug bg` command) | **Ported**, all three read sites wired. `WorldCommand::GmDebugBg` owns the realm-wide flag (`crates/world-core/src/world.rs`), which reaches: `BgQueue::form_matches`'s `min = 1` and its 1v0 early-true (`crates/world-core/src/bg.rs`, upstream `BattleGroundQueue.cpp:842` and `:687`), and the frozen premature-finish countdown on every battleground map (`crates/world-core/src/world/battlegrounds.rs`, upstream `BattleGround.cpp:327`). The flag is mirrored onto maps with `MapCommand::SetBgTesting` because the third reader is per-map. |
| AHBot | **Ported** (`playerbots/ahbot/*` → `crates/playerbot/src/random_mgr/ahbot/`). The standalone server-side AuctionHouseBot populates the AH and bids on player listings with no bots online, driven by the random-bot manager tick. v1 = class-level categories + faithful `PricingStrategy` + sell-to-caps/bid-on-cheap, flat available-money, no history tables (v2 = `ai_playerbot_ahbot_{history,price,category}`, dynamic multipliers, negotiation mail, per-profession categories, immediate buyout). Off by default (`[playerbots.ahbot] enabled`). |
| PlayerBots `PlayerbotTextMgr` (+ `sql/world/ai_playerbot_texts.sql`) | **Ported** (`playerbot/PlayerbotTextMgr.cpp` → `crates/playerbot/src/text_mgr.rs`, loaded at boot by `crates/playerbot-host/src/texts.rs`). The `ai_playerbot_texts` / `_chance` tables (every category, toxic and meme lines included) are imported by `dbtool import --playerbots` into `vanilla` (migration `vanilla/0017`). Selection by name + `rollTextChance`, the reply-type pick, placeholders and the `text_loc1..8` columns (`[playerbots.town_life].text_locale`) are ported; upstream's per-session locale *priority* counter (`AddLocalePriority` / `GetLocalePriority`) is not — the locale is one configured column. The suggestion, combat-bark, reply, greeting and farewell lines all draw from it, with an embedded enUS fallback until the import has run. |
| Anticheat | Rewritten in Rust in a later phase; absent until then. |
| `contrib/extractor`, `vmap_extractor`, `mmap` | Ported to `tools/extractor` as a separate workstream. |
| SoloCraft (`Map::CalculateDifficulty`/`ApplyBuffs`/`_unitDifficulty` dungeon solo-scaling) | A community mod, NOT stock CMaNGOS. The port targets stock vanilla — omitted. Historical: it was baked into the pre-2026-08-05 Eluna-fork oracle (see the re-anchor note at the top of this file); the current oracle no longer carries it, so nothing flags it as "missing" any more. |
