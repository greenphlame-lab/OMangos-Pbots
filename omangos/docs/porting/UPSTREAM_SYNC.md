# Upstream sync ledger

Tracks how far each subsystem has been carried forward from upstream CMaNGOS. When you port an
upstream change into a subsystem, bump its **Synced-to** SHA to the upstream commit you ported through
and note it here. This tells the next porter exactly which upstream history each area still owes.

See [`MAPPING.md`](./MAPPING.md) for the C++→Rust locations and
[`/port-upstream`](../../.claude/skills/port-upstream/SKILL.md) for the procedure.

## Baselines (reference checkouts at project start)

| Repo | Branch/role | Baseline SHA | Date |
|---|---|---|---|
| Core (classic) — `cmangos/mangos-classic` | behavioural oracle | `4d42ae0bfac5b70b6c3f73a6827f57fdf27d32b2` | 2026-05-23 |
| ~~Core (classic) — `theCarlG/Eluna-CMaNGOS-Classic`~~ | *retired 2026-08-05* | `2137d992…` | 2026-06-04 |
| classic-db — `cmangos/classic-db` | world content | `250a705a462c1acb457d3002359c7e0052c4dafe` | 2026-08-10 |
| PlayerBots — `cmangos/playerbots` **`master`**, at `<upstream>/src/modules/PlayerBots` | bot-AI oracle; **unbaselined** pending a fresh PlayerBots parity pass | — | 2026-08-19 |

### The oracle moved 2026-08-05: Eluna fork → pure `cmangos/mangos-classic`

The behavioural oracle at `../mangos-classic` **was** an Eluna
fork and **is now upstream `cmangos/mangos-classic`** (same path, so no citation path changes). Two
reasons, one of them a correctness one:

1. **The fork carried gameplay MODS.** `SoloCraft` (12 files) and `Dual Spec` were baked into
   `Player.cpp`, `Unit.cpp`, `StatSystem.cpp`, `Map.cpp`, `World.cpp` and `CharacterHandler.cpp` —
   files the campaign reads constantly. A faithful-port campaign reading a modded oracle can
   transcribe a mod as vanilla. **No leakage occurred** (verified 2026-08-05: zero `Solocraft` /
   `DualSpec` references in `crates/` or `bin/`), because earlier sweeps had already caught it —
   `COVERAGE_GRANULAR.md` and `HANDOFF_no_deferrals.md` both flag the checkout as modded and put
   SoloCraft on do-not-port. The risk was live for the whole campaign and was managed by vigilance
   rather than by construction; the switch removes it by construction.
2. **The fork was itself stale on CMaNGOS while looking current.** Its own `upstream` remote showed
   only 9 new commits, of which 6 were Eluna/mods/CI. Against real `cmangos/mangos-classic` the
   figure is **136 commits** (2026-06-04 → `ead2f062`, 2026-08-04). The fork's freshness was an
   illusion produced by rebasing its mod commits.

The Eluna surface also disappears from coverage: ~23 of the 77 unreferenced upstream files measured
in `reports/parity/COVERAGE_upstream_tree_2026-08-05.md` were Eluna and its hook plumbing, which do
not exist in the new oracle at all.

**The baseline SHA had to be re-anchored.** `2137d992` is a fork-only commit and is not in
`cmangos` history (it survives locally only as a leftover object from the old remote — do not be
fooled by `git cat-file -e` succeeding on it). The equivalent anchor is the newest `cmangos` commit
at or before the old baseline's date: `4d42ae0b` (2026-05-23). Every per-subsystem "Synced-to" SHA
below still names a fork commit and is therefore **nominal** until its subsystem is next carried
forward — treat them as "synced to roughly 2026-05-23", not as resolvable SHAs.

### classic-db moved to `88add820`, 2026-08-05 (was `f25ccc94`, 2025-11-21)

Eight months of content, and — the part that bit — **schema** drift: `just import` died on
`column "damagemultiplierold" of relation "creature_template" does not exist`. All of it comes from
one upstream file, `Updates/4833_cls_rework.sql` (`db_version` markers z2830…z2836), carried into
`crates/db/migrations/vanilla/0007_classicdb_4833_cls_rework.sql`:

| Change | Table | Kind |
|---|---|---|
| `+IconName varchar(100)` | `gameobject_template` | content (1.12 `SMSG_GAMEOBJECT_QUERY_RESPONSE` field) |
| `+WmoGroupId int` | `creature_zone`, `gameobject_zone` | tooling (written by `ObjectMgr`'s zone-cache generator) |
| `+inverseEffectMask int unsigned` | `spell_threat` | content (`SpellThreatEntry::CanCauseThreatOnMask`) |
| `ReputationSpilloverMask` → `RewFactionFlags` | `quest_template` | rename, same semantics |
| new table `pet_autocast_spell_list` | — | content (`ObjectMgr::LoadPetAutocastInfo`); ships empty |
| `+DamageMultiplierOLD`, `+DamageVarianceOLD` | `creature_template` | bookkeeping — upstream loads them and discards the result |
| `+BaseDamageExp0OLD` | `creature_template_classlevelstats` | bookkeeping (same) |
| `DamageVariance` default `1` → `0.4` | `creature_template` | bookkeeping (the COPY supplies every value) |
| `required_z2829_…` → `required_z2836_…` | `db_version` | bookkeeping marker |

**Every one of these columns is empty/zero in `88add820`**, so nothing behavioural changed with the
bump; only `quest_template`'s rename reaches Rust (`QuestTemplate::rew_faction_flags`). `dbtool
import` now runs a **schema preflight** before the first `TRUNCATE` and names every drifted table and
column at once, so the next classic-db bump reports its whole shape instead of one column per run.

**classic-db moved to `250a705`, 2026-08-18.** The two new updates after `88add820` are content-only:
`Updates/4836_badlands.sql` adds Badlands ore `gameobject` spawns and pool/spawn-group rows, and
`Updates/4837_mangos_string_near.sql` restores `mangos_string` entry 517. All touched tables already
exist in the transpiled vanilla schema, so no migration is needed; `dbtool import` carries the rows
from the updated checkout.

### PlayerBots oracle, corrected 2026-08-19

The bot oracle is the original `cmangos/playerbots` module checked out at
`<upstream>/src/modules/PlayerBots`. Earlier internal aliases and separate-fork checkout paths are
invalid. The previous PlayerBots baseline does not exist in this repository, so PlayerBots is marked
**unbaselined** until its implemented Rust surface is compared against this oracle.

### Audit oracle

Parity audits (`/parity-sweep`, `parity-verifier`, `parity-triager`, `/parity-coverage`) check the
oracle checkout's HEAD against **this** SHA and nothing else. The per-subsystem Synced-to SHAs
below are port bookkeeping, not an audit guard.

| Checkout | Audit SHA | Date | Pinned for |
|---|---|---|---|
| `../mangos-classic` | `547c55eb9cd6b7795d2951f844d679d3d7f18957` | 2026-10-19 | [`DEEP_2026-10.md`](../../reports/parity/DEEP_2026-10.md) |

### Pending: 136 upstream commits, untriaged

Superseded: `reports/parity/upstream-triage/` (2026-08-05) and
`reports/parity/UPSTREAM_DELTA_2026-08-18.md` triaged this range through `ca0775fe`. The deep check
re-verifies, at HEAD, which of those commits the port carries. The section below is kept as the
original measurement.

`git log --since='2026-06-04'` against the new oracle. Where they land, by files touched:

| area | files touched |
|---|---|
| `src/game/Entities` | 79 |
| `src/game/AI` | 69 |
| `src/game/Spells` | 57 |
| `sql/` | 26 |
| `src/game/Maps` | 17 |
| `src/game/Globals` | 17 |
| `src/game/Chat` | 11 |
| `src/game/BattleGround` | 10 |

By subject prefix the biggest identifiable groups are Spell (13), Creature/Unit/Player (12),
SpawnGroup (4), Movement (3), EAI (3) — with 70 carrying no prefix and needing individual reading.
`src/game/PlayerBot` (11) and `src/game/Anticheat` (4) are do-not-port surfaces.

This is now the parity queue: the divergence backlog is empty, coverage is measured and has no
subsystem-sized hole, so **carrying these 136 forward is the campaign's remaining work.** Use
`/upstream-check` to triage and `/port-upstream` to carry each one.

"Synced-to" SHAs below refer to the **Core (classic)** repo unless the row's source is `database/`.

## Per-subsystem ledger

Status: `ported` (synced to the listed SHA), `partial` (some symbols ported — see notes),
`not started` (no Rust yet), `n/a` (intentionally not ported — see MAPPING "Do NOT port").

> **Symbol-level coverage (2026-06-25):** the granular sweep gaps #1–#66 (B1–B9) are all BUILT or are
> verified 1.12 data-blocks — see the "BUILD-OUT COMPLETE" section of
> [`reports/parity/COVERAGE_GRANULAR.md`](../../reports/parity/COVERAGE_GRANULAR.md). `partial` rows below
> remain "partial" only in the sense that not every C++ symbol is transcribed; the behaviourally-meaningful
> untracked surface that sweep found is closed (visibility/invisibility/farsight, relations friendly-fire,
> creature-assist AI, UnitCondition/WorldStateExpression/CombatCondition engine, the spell-effect/aura tail,
> the `world/` ScriptDevAI utility layer, the session-opcode + server-loop tail).

| Subsystem | Rust location | Upstream source | Synced-to | Status |
|---|---|---|---|---|
| ObjectGuid / core primitives | `crates/shared` | `game/Entities/ObjectGuid.*` | `2137d99` | ported |
| Protocol / opcodes / messages | `crates/wire` (migrating), `wow_login_messages`, `wow_world_messages` | `game/Server/Opcodes.*`, `WorldPacket.h`, `shared/Util/ByteBuffer.h`, `game/Entities/Unit.cpp` (`MovementInfo::Read/Write`) | `2137d99` | partial (`crates/wire` owns the inbound frame + movement opcodes with reference-verified layouts; unmigrated opcodes fall back to gtker's parser; raw lane in `world-core::{raw,loot,inventory,update}` covers outbound packets the crates encode wrongly — see notes) |
| Auth (SRP6, realm list, world handshake) | `crates/auth`, `bin/realmd`, `bin/vanilla-world` | `realmd/AuthSocket.*`, `RealmList.*`, `game/Server/AuthCrypt.*`, `game/Server/WorldSocket.cpp` (`HandleAuthSession`) | `2137d99` | ported |
| DBC stores | `crates/dbc` | `game/Server/DBC*` | `2137d99` | partial |
| Collision (vmaps) | `crates/nav` → `nav-query` (`parry3d` BVH `line_of_sight`/`is_indoors`; ADR 0013, was namigator) | `game/vmap/*` | `2137d99` | partial |
| Pathfinding / LoS | `crates/nav` all-Rust stack (`nav-geom`+`nav-build`+`nav-query`, `rerecast` gen + a Detour-style polygon-corridor query with edge-overlap sub-tile links; ADR 0013 supersedes 0005/namigator, ADR 0014 replaced polyanya with the corridor query, 2026-07-04) | `game/MotionGenerators/PathFinder.*`, `MoveMap.*`, `game/vmap/*` | `2137d99` | partial |
| DB layer + schema | `crates/db`, `bin/dbtool` | `sql/base/*.sql` | `2137d99` | ported |
| World content data | Postgres via `bin/dbtool import` | `database/` (classic-db) | `250a705` | ported (schema carried by `crates/db/migrations/vanilla/0007_classicdb_4833_cls_rework.sql`; content-only updates through 4837 require no new migration) |
| Configuration | `crates/world-core::config` (`ServerConfig`), `bin/{vanilla-world,realmd}/src/config.rs`, `bin/docgen` | `mangosd/mangosd.conf.dist.in`, `realmd/realmd.conf.dist.in`, `Config/Config.*` | `2137d99` | ported (the gameplay/server-behaviour `mangosd.conf` keys are mirrored as nested TOML — `ServerConfig` flattened into `WorldConfig`, one section struct per conf section [server/rate/skill/death/interval/instance/quests/mirror_timer/creature/corpse/chat/visibility/battleground/outdoor_pvp/lfg/gm/group/guild/allow_two_side], C++-matching defaults + serde(default), `bin/docgen` regenerates `docs/config/*.example.toml` from them. Pure C++ infra [DB connections, logging, vmap/mmap, processor affinity, compression] is handled via `DbConfig`/`tracing`/the all-Rust `nav` stack/OS and intentionally omitted. **Wired** (≈25 keys): `Quests.LowLevelHideDiff`, `MailDeliveryDelay`, `MaxPlayerLevel` (incl. the level-up gate), `LeashRadius`, `Death.SicknessLevel`, and the rates `Rate.XP.{Kill,Quest,Explore}`, `Rate.Drop.{Money,Item.*}` (per-quality, all six `roll_*`), `Rate.Honor`, `Rate.Reputation.{Gain,LowLevel.Kill,LowLevel.Quest}`, `Rate.Creature.<rank>.{HP,Damage}`, `Rate.{Health,Mana,Energy,Rage.Income,Rage.Loss,Talent,Damage.Fall}`, `Rate.Auction.{Time,Deposit,Cut}`+`Auction.Deposit.Min`, plus `ListenRange.{Say,Yell,TextEmote}`, `EnvironmentalDamage.{Min,Max}`, `MirrorTimer.{Breath,Fatigue}.Max`, `SkillGain.{Crafting,Gathering,Weapon,Defense}`, `SkillChance.{Orange,Yellow,Green,Grey,MiningSteps,SkinningSteps}`. Helpers: `world::apply_rate`, `config::{CreatureRankRates::for_rank, DropRates::for_quality}`. **Also wired (binary connection chain — `ServerConfig` threaded `server::run`→`serve`→`serve_session`→`character_select`→char-create/rename)**: `StartPlayerLevel`/`StartPlayerMoney` (char-create INSERT), `CharactersPerAccount`, `MinPlayerName` (create+rename), `MinCharterName`/`MinPetName` (`petition::name_in_bounds` + pet rename, map-owned `self.config`), `InstantLogout` (security-tier instant logout in `logout_state`), `SkipCinematics` (0/1/2 → pre-mark `cinematic`, `character::account_has_race` for same-race). **Realmd (all `realmd.conf` keys addressed)**: `WrongPass.{MaxCount,BanTime,BanType}` (`WrongPassPolicy::from_config`, BanType 1→account/0→IP), `StrictVersionCheck` (full `verify_version` mirroring `AuthSocket::VerifyVersion` — ported per-build EXE hashes 5875/6005/6141/8606/12340, `SHA1(A‖exe_hash)` vs proof `crc_hash`, reconnect `SHA1(R1‖0)` vs R3); `MaxPingTime`/`RealmsStateUpdateDelay` documented as pool-liveness / read-through (no machinery to add). `DisableWaterBreath` documented inert (vestigial in CMaNGOS too — present in conf, read nowhere). **Pile B features built**: `ChatFlood.{MessageCount,MessageDelay,MuteTime}` (per-session `FloodFilter` in `run_in_world` mirroring `Player::UpdateSpeakTime`/`CanSpeak`+`m_muteTime`; gated once before chat routes, GM-exempt, muted lines dropped with `SMSG_NOTIFICATION`); `AllowTwoSide.Interaction.Chat` (whisper wrong-faction now config+GM gated in `route_whisper`), `AllowTwoSide.Interaction.Group` (cross-faction invite in `apply_invite`), `AllowTwoSide.AddFriend` (cross-faction friend in `social_add_known`, ignores always allowed) — all with the upstream GM exemption. **ALL `AllowTwoSide.*` now wired**: `Interaction.Guild` (invite + `petition_sign`/`petition_offer`), `Interaction.Trade` (`initiate_trade` WrongFaction), `Interaction.Mail` (`ErrNotYourTeam`, GM-exempt), `Interaction.Auction` (`valid_auctioneer` → shared neutral pool), `Interaction.Channel` (registry made config-aware via `Channels::with_two_side` — both factions share each named channel), `WhoList` (`respond_who` tier-gated), `Accounts` (PvP-realm one-faction-per-account at char-create; `character::{is_alliance_race,account_team}`; `GameType` default corrected 1→0). **More built**: `Rate.Rest.*` (in-game tick + offline catch-up in `entities::load`), `Rate.Creature.*.SpellDamage` (`spell_damage_done_mult`), `Rate.Mining.{Amount,Next}` (`vein_refill_decision`), `Visibility.Distance.{Continents,Instances,BGArenas}` (`maps::cell_radius_for_distance`, per map kind), `MaintenanceDay` (weekday gate; default 3→4), `GM.LoginState` (auto-GM-mode at map enter) + `GM.InWhoList.Level` (`OnlinePlayer.gm_level` tier), `CastUnstuck` (Stuck effect gated). **Now also BUILT**: `Corpse.Decay.*` (per-rank corpse-decay clock — `Corpse::decay_for_rank` + `remove_decayed_corpse`; corpse/respawn timers are independent in CMaNGOS so respawn timing is unchanged; emptied corpses accelerate to the 2-min `MINIMUM_LOOTING_TIME` via `accelerate_corpse_decay`), `Rate.Loyalty` (`HunterPet::modify_loyalty` scales positive gain). **Faithfully INERT — vestigial in CMaNGOS classic itself (set in the conf, consumed by NO code path; building them would *diverge* from the reference)**: `Rate.Skill.Discovery` (recipe discovery is a later-expansion system — `CONFIG_FLOAT_RATE_SKILL_DISCOVERY` read nowhere in classic), `DisableWaterBreath`, `Rate.Corpse.Decay.Looted` (the looting grace is the fixed `MINIMUM_LOOTING_TIME`). **Strict{Player,Charter,Pet}Names**: player names are ASCII-letters-only (clears every mask = strictest); charter/pet are length-only. **`Rate.Focus` now BUILT**: the pet-power subsystem for hunter pets — `HunterPet.focus` (0..=100), `setup_pet_focus` (BYTES_0 power type + power3/maxpower3 wire to the owner), `tick_pet_focus` (`24×rate`/5s regen mirroring `Creature::Regenerate(POWER_FOCUS)`), and `spend_pet_focus` (abilities pay focus; an unaffordable cast is refused) gated in `execute_cast` for `POWER_FOCUS` spells (mana pets like the Imp unaffected). **Status: COMPLETE — every behaviour-backed classic key is wired or built; the only inert keys (`Rate.Skill.Discovery`, `DisableWaterBreath`, `Rate.Corpse.Decay.Looted`) are faithfully inert because CMaNGOS classic itself registers but never consumes them.** **2026-08-07**: four more keys ported and wired — `CharDelete.*` (`[char_delete]`, see the Character selection row), `PlayerSave.Stats.MinLevel` / `.SaveOnlyOnLogout` (`[player_save]`, driving `Player::_SaveStats` into the new `vanilla.character_stats`, migration 0088), `Network.KickOnBadPacket` (`[network]`, gating all three of the session loops' undecodable-packet arms), `RabbitDay` (the Noblegarden self-transform at the tail of the creature placement pass, `Creature::LoadFromDB`:1757), and `TradeSkill.GMIgnore.MaxPrimarySkillsCount` — which also **retired a dead knob**: `MaxPrimaryTradeSkill` was declared but shadowed by a hardcoded `MAX_PRIMARY_PROFESSIONS = 2`, and `update::max_primary_professions` now reads both. **`TaxiFlightChatFix` is now PORTED** (`[server] taxi_flight_chat_fix`): a taxi flight raises `UNIT_FLAG_CLIENT_CONTROL_LOST | UNIT_FLAG_TAXI_FLIGHT` on the rider's `UNIT_FIELD_FLAGS` (`TaxiMovementGenerator::Initialize`/`Finalize`), and with the key on the rider's own client is shown the word without the taxi bit until its first `CMSG_ZONEUPDATE` since sign-on, which re-sends the word (`Object::BuildValuesUpdate`:508-515, `HandleZoneUpdateOpcode`:350-354). **`Spawns.ZoneArea` is now PORTED** (`[spawns] zone_area`, `entities::spawn_zone`): it regenerates the write-only `creature_zone`/`gameobject_zone` tables for external consumers, resolving terrain + WMO-group zone/area over every spawn via `world::zone_area_at_parts` (this port's `TerrainInfo::GetZoneAndAreaId` including its `wmoGroupId` out-param, over `Dbc::wmo_group_id`). Nothing in the core — upstream's included — ever reads the tables back, so the pass is a one-shot boot task and defaults to off. **No migration was needed**: both tables already exist as transpiled *content* tables (`migrations/vanilla/0001_initial_schema.sql:658`/`:1208`, `wmogroupid` added by `0007_classicdb_4833_cls_rework.sql:19-20`), with columns `guid`/`zoneid`/`areaid`/`wmogroupid`. Upstream's generator is broken — it never flushes either loop's remainder and resets neither the counter nor the tuple accumulator between the two loops, so it drops both tails and writes creature tuples into `gameobject_zone`; filed as **U29**, and deliberately not reproduced (this port writes every row, each to its own table). **Knobs closed since**: `interval.player_save` (`PlayerSave.Interval` — a per-player periodic-save clock, armed at a randomized point in `[interval/2, interval*3/2]` on map entry per `Player::Player`:511-515, counted down in the map tick per `Player::Update`:1526-1535, re-armed by every save per `Player::SaveToDB`:15602, plus `HandleSaveCommand`'s plain-player throttle in `save_command_admits`), `server.max_spell_casts_in_chain` (`MaxSpellCastsInChain` — the cast-chain recursion fuse was hardcoded at 10 and now reads the knob, honours upstream's `0 = no limit`, and answers `SPELL_FAILED_ERROR`; the port's counter is per-map rather than upstream's per-`WorldObject` `m_castCounter`, which is strictly the tighter bound and is what actually guards the Rust stack), and `server.world_boss_level_diff` (`WorldBossLevelDiff` — `MapData::level_for_target` ports `Creature::GetLevelForTarget`, routed through the melee hit table's attacker skill / victim defense / glancing / daze inputs and the `GetAttackDistance` aggro radius). `interval.grid_clean_up_delay` and `interval.save_respawn_time_immediately` belong to the grid load/unload work and are wired there. **`server.talents_inspecting` is REFUTED and deliberately left inert**: `TalentsInspecting` is a TBC-and-later feature. In classic it appears *only* as a line in `mangosd.conf.dist.in` (:915, :933) — there is no `CONFIG_BOOL_TALENTS_INSPECTING` enum member, no `setConfig` call registering it, and no reader; classic's `HandleInspectOpcode` (MiscHandler.cpp:920) simply echoes the guid back in an 8-byte `SMSG_INSPECT`, because 1.12 has no talent payload at all (the client reads the target's already-visible gear off the unit fields). TBC and WotLK *do* register it (`World.cpp:698`/`:740`) and gate their richer inspect reply on it (`MiscHandler.cpp:988`/`:1000`). Building a behaviour behind this key in a classic server would therefore be porting a later expansion's feature, i.e. a divergence — so it joins `Rate.Skill.Discovery`, `DisableWaterBreath` and `Rate.Corpse.Decay.Looted` as faithfully inert.) |
| Character selection (enum/create/delete) | `bin/vanilla-world::{character,query}`, `crates/world-core::entities::deleted_characters` | `game/Entities/CharacterHandler.cpp`, `Player::BuildEnumData`, `Player::DeleteFromDB`/`DeleteOldCharacters` | `2137d99` | ported (**soft deletion landed 2026-08-07**: `CharDelete.Method`/`MinLevel`/`KeepDays` are wired end to end — migration 0087 adds `delete_date`/`delete_infos_name`/`delete_infos_account` and makes the `lower(name)` unique index PARTIAL on `delete_date IS NULL` so a freed name really is free; `Player::DeleteFromDB`'s `case 1` is `deleted_characters::soft_delete` and its level demotion is `CharDelete::keeps_row`, both driven from `handle_char_delete`. **`DeleteFromDB`'s unwinding of related state is now ported too** (`world::delete_character_completely`, behind the new `WorldCommand::DeleteCharacter`, so BOTH deletion paths — `handle_char_delete` and the `.character deleted delete` / `KeepDays` sweep — run it with the guild registry, group registry, online directory and map handles all in scope, which only `run_world` has). Its pre-switch half runs for **both** methods, in upstream's order: corpse→bones (`ConvertCorpseForPlayer`), `Guild::DelMember` + `Disband` when it answers true, `RemoveFromGroup`, and `RemovePetitionsAndSigns` (including the pre-deletion `SendPetitionQueryOpcode` refresh to each still-online charter owner). The `case 0` half additionally returns COD mail to its senders, fans `FRIEND_REMOVED` to every online friend and prunes their resident lists, and deletes the rows the schema's ten `ON DELETE CASCADE` children miss — `character_pet` (→`pet_spell`), `character_stable`, `character_battleground_data`, `character_gifts`, `character_instance`, `character_spell_cooldown`, `character_social` in **both** directions (upstream's `WHERE guid = ? OR friend = ?`), and `mail`. Ordering is load-bearing and commented: the COD return must precede the character row's removal, because `item_instance.owner_guid` cascades from it and would otherwise destroy the attachments (upstream has the same hazard via its explicit `DELETE FROM item_instance WHERE owner_guid`). `case 1` deliberately does none of the `case 0` half — an unlinked row keeps everything it owns so a restore finds it intact. Pinned by `the_deletion_unwinding_decodes_against_the_live_schema`. **`auction` is deliberately NOT unwound**: `Player::DeleteFromDB` contains no auction handling at all, so a deleted character's listings and bids survive upstream and survive here; changing that would be a divergence, not a port. `guild_eventlog` and `mail_items` have no analogue in this port (its mail row carries its one attachment inline). Because a soft-deleted row parks at `account_id = 0` / `name = ''` exactly as upstream leaves it, the character list, the per-account count, the same-race probe, the faction probe, the rename availability check and every name-to-guid lookup already exclude it with no added filter — the one query that needed one was the mass mailer. `Player::DeleteOldCharacters` is the world registry's daily `DELETED_CHARACTER_SWEEP_TICK` arm (which also fires once at startup, as `SetInitialWorldSettings` does), and `characterDeletedCommandTable` is ported whole as `.character deleted <list|restore|delete|old>` — three leaves at the new `security::CONSOLE` tier, reachable only through the admin gRPC `RunGmCommand` (this port's RA), `restore` at SEC_ADMINISTRATOR. **Not carried**: upstream's `case 0` cleanup of guild membership, group membership, petitions, pets, socials and COD-mail return is still absent here for BOTH methods (this port relies on 10 `ON DELETE CASCADE` FKs, which do not cover `guild_member`, `character_social`, `character_pet`, `mail`, `auction`, `petition` or `player_group_member`) — that gap predates soft deletion and is unchanged by it.) |
| Entities (Player/Creature/Item) | `crates/world-core::entities` | `game/Entities/{Player,Creature,Item,Unit}.cpp` | `2137d99` | partial (**carried-through commits, ahead of the row's Synced-to**: `89f227e8d` + `478a5e388` — `Player::UpdateCombatSkills`' piecewise log/quadratic skill-up curve, `UpdateSkill`'s second roll removed, `UpdateDefense`'s zero-config early return, and the intellect bonus rebased onto the character's level bracket. Landed 2026-08-05 `903d6266` together with `entities__Player_skills#F6`. The row stays at `2137d99` because only these symbols were carried; the rest of `Player.cpp`'s delta is untriaged. **Resolved by the full class audit**: a combat skill gain immediately recomputes and sends dodge/parry/block/crit, matching `UpdateDefenseBonusesMod` / `UpdateAllCritPercentages`.) |
| GameObjects | `crates/world-core::{entities,world}` | `game/Entities/GameObject.cpp` | `2137d99` | partial (**carried-through commits, ahead of the row's Synced-to**: `aa7ddd2d9` + `b1906186b` + `e76616c32` + `48275eca6` — the whole `GameObject::CanUseNow` chain, ported at its final state, plus the `GameObjectInfo` readers it needs (`GetLockId`, `IsUsableMounted`, `IsUsableInCombat`, `CannotBeUsedUnderImmunity`) and `GetSpellForLock`. The row stays at `2137d99` because only these symbols were carried. **Still owed in the same handler**: `HandleGameObjectUseOpcode`'s `GO_FLAG_NO_INTERACT` and `IsSpawned()` / `GAMEOBJECT_TYPE_GENERIC` refusals.) |
| Inventory / item storage | `crates/world-core::inventory` | `game/Entities/Player.cpp` (`SwapItem`, `CanUseItem`, `CanEquipItem`) | `2137d99` | partial |
| Spells / auras | `crates/world-core::{spells,auras}` | `game/Spells/*` | `2137d99` | partial |
| Playable-class gameplay (all nine classes) | `crates/content::spells`, `crates/world-core::{spells,auras,combat,inventory,update,world}` | `game/Spells/Scripts/Scripting/ClassScripts/*.cpp` + reachable class-family branches and class-owned encounter mechanics | `ca0775fe352fb67a0e82dc6051f0563187d569a5` | ported (full gameplay audit completed 2026-08-19 at Rust `f6d39eaf23e486aa3a660a6431e82b43849abbfc`, classic-db `250a705a462c1acb457d3002359c7e0052c4dafe`, DBC manifest SHA-256 `213003ed79fc85218c0395d1420975b8e65c9dbf0de3ccf9abcd3a32b3e92cbb`; shared crit/effective-stat regen/Innervate/health-order/skill-percentage/AP seams, item-set thresholds, relic gates, and Nefarian's nine filters plus Shaman/Warlock effects are test-pinned; accepted deviation: post-purchase trainer-list refresh) |
| Maps / grids / visibility | `crates/world-core::maps`, `::world` | `game/Maps/*`, `game/Grids/*` | `2137d99` | partial |
| Instancing | `crates/world-core::{world,entities}`, migrations 0041/0042 | `game/Maps/Map.cpp` (instance maps), `MapPersistentStateMgr.cpp` (`DungeonPersistentState`/`DungeonResetScheduler`), `MapManager` (instance ids) | `2137d99` | partial (ADR 0008: a map-task per `(map_id, instance_id)`; fresh-per-entry dungeon instances + empty-task unload after a grace; relog-inside relocation to home; party-shared **soft-dungeon** bindings + the new-instance-per-hour throttle [persisted, migration 0041 `account_instances_entered`]; **saved-raid** binding + reset scheduler [migration 0042 `instance`/`character_instance`, `next_raid_reset` = CalculateNextResetTime]; the **InstanceData** door/encounter hook [`MapScript`: SetData/GetData + on_creature_create/death + on_object_create + the door/text/respawn/despawn/summon `MapEffect`s, EventAI `ACTION_T_SET_INST_DATA` (34)]. Match controllers [BattleGrounds] build on this. **InstanceData persistence (2026-06-18)**: a saved raid's boss progress now survives a restart — `MapScript::persisted_state`/`restore_state` serialize the encounter-slot array to `instance.data` (migration 0046), written after each `SetData` [`InstanceData::SaveToDB`] and restored before any actor spawns at map creation [`InstanceData::Load`, with `IN_PROGRESS → NOT_STARTED`], so doors derive their state from the loaded slots via `on_object_create`. Implemented for all seven ported saved raids [Onyxia, Molten Core, Blackwing Lair, AQ20, AQ40, Zul'Gurub, Naxxramas]; soft 5-mans declare no state. Plus the **completed-encounters mask** [migration 0047 `instance.encounters_mask`, `crates/world-core::encounters` loading `instance_encounters`⋈`instance_dungeon_encounters`]: a boss death credits its encounter [`UpdateEncounterState`, kill-creature credit] and persists the bit; the cast-spell credit is omitted [its only vanilla rows are two Naxx encounters no condition reads]. **Homebind eviction (2026-08-06)**: `crates/world-core::world::homebind` ports `Player::UpdateHomebindTime` + `Group::_homebindIfInstance`/`AddMember` — losing the bind that held the copy you are standing in starts a one-minute countdown (`SMSG_RAID_GROUP_ONLY`, whose name is a misnomer for the eviction timer) and then teleports you to your home bind; rejoining retracts it, entering any map restores eligibility, and an ineligible logout is relocated home before the position is saved. **Missing — owners**: nothing material for the ported raids, except the **raid global-reset scheduler** (`MapPersistentStateManager::_ResetOrWarnAll` → `DungeonMap::Reset(INSTANCE_RESET_GLOBAL)` + `SendResetWarnings`), which owns both the fourth `m_InstanceValid` writer and the `SMSG_RAID_INSTANCE_MESSAGE` warning ladder; `reset_expired_instances` models the per-copy `_ResetInstance` and correctly does not evict) |
| Movement / nav / LoS | `crates/world-core::{update,world}`, `crates/{terrain,nav}` | `game/Movement/*`, `game/MotionGenerators/PathFinder*`, `game/vmap/*` | `2137d99` | partial |
| Combat | `crates/world-core::combat`, `::world` | `game/Entities/Unit.cpp` (melee), `game/Combat/*` | `2137d99` | partial |
| Threat | `crates/world-core::world` (threat lists) | `game/Combat/ThreatManager.*` | `2137d99` | partial |
| AI (BaseAI / EventAI / DBScripts) | `crates/world-core::{ai,world}` | `game/AI/BaseAI/*`, `game/AI/EventAI/*`, `game/DBScripts/*` | `2137d99` | partial (**EventAI runtime is now type-complete for vanilla content** [2026-06-25]: every `EVENT_T_*`/`ACTION_T_*` with ≥1 row in `vanilla.creature_ai_scripts` is implemented — the earlier "code-complete" claim is now actually true after the no-deferral build-out [see `reports/parity/COVERAGE_GRANULAR.md`]; the only unimplemented types have zero vanilla rows. **DBScripts: 52/56 live commands ported**; the 4 missing — SEND_TAXI_PATH(30), SET_DATA_64(49), ZONE_PULSE(50), SET_STRING_ID(55) — have 0 rows in every `vanilla.dbscripts_on_*` table [data-blocks, not deferrals]; PLAY_MOVIE(19)=WotLK. BaseAI: GuardAI assist + CheckForHelp + AssistanceMovementGenerator family-rally ported; **the engage-time assistance call landed 2026-08-06** — `MarkCallAssistanceOnPull`/`CallAssistanceOnPull`/`HandleAssistanceCall`/`OnCallForHelp` in `crates/world-core/src/world/assistance_state.rs`, snapshot-at-pull + delivery after `CreatureCheckForHelpAggroDelay`; `m_AlreadyCallAssistance` deliberately unported [see that module's header], and the `ThreatManager::addThreatDirectly` half of `TriggerAggroLinkingEvent` is still unported so a second attacker joining an existing fight raises no linking/group/assistance event) |
| Quests | `crates/world-core::quests`, `::world` | `game/Quests/*`, `Player::*Quest*` | `2137d99` | partial (+ quest sharing 2026-06-17: `CMSG_PUSHQUESTTOPARTY` → `push_quest_to_party` offers a sharable quest [`QUEST_FLAGS_SHARABLE`] to each nearby groupmate via the existing `questgiver_query_quest` dialog, per-member result reported to the sharer with `MSG_QUEST_PUSH_RESULT`; accept path is giver-agnostic so it flows unchanged; covered by the `shared_quest_reaches_a_nearby_groupmate` two-client e2e) |
| Loot | `crates/world-core::loot` | `game/Loot/*` | `2137d99` | partial (**carried-through commit, ahead of the row's Synced-to**: `cbb8fb6f3` — `Loot::SendGold` now sends `SMSG_LOOT_MONEY_NOTIFY` for solo loot too. The row stays at `2137d99` because only this symbol delta was carried; the rest of `game/Loot/*` since that baseline is still untriaged.) |
| Death / corpses | `crates/world-core::{entities,world}` | `game/Entities/Player.cpp` (`KillPlayer`, `BuildPlayerRepop`, `CreateCorpse`), `Corpse.cpp` | `2137d99` | partial |
| Game events | `crates/world-core::game_events`, `::world` | `game/GameEvents/GameEventMgr.*`, `moon.cpp` | `2137d99` | partial |
| Weather | `crates/world-core::weather`, `::world` | `game/Weather/Weather.*` | `2137d99` | ported (per-zone season chances + the ReGenerate roll on a 10-min timer; SMSG_WEATHER on zone entry + change, hand-serialized with the 1.12 sound word; map-task-owned per-zone state) |
| Addons | `bin/vanilla-world::addons` | `game/Addons/AddonHandler.*` | `2137d99` | ported (SMSG_ADDON_INFO reply after auth — per-addon CRC check + 256-byte public key for modified addons, hand-serialized as the typed model omits the 1.12 key) |
| Cinematics | `crates/world-core::world`, `crates/dbc` | `game/Cinematics/CinematicMgr.*`, `Player::SendCinematicStart` | `2137d99` | partial (race intro cinematic on first login — SMSG_TRIGGER_CINEMATIC + the persisted `cinematic` flag, migration 0033; the CinematicMgr server-side camera-path follow is data-blocked on unextracted client M2 cinematic-camera data) |
| GM tickets | `bin/vanilla-world::gmticket` | `game/GMTickets/GMTicketHandler.*`, `GMTicketMgr.*` | `2137d99` | partial (player-facing create/view/update/delete of one open ticket per character, migration 0034 `gm_ticket`; GM-side resolution gated on the future admin interface) |
| LFG (meeting stones) | `crates/world-core::lfg`, `::world` | `game/LFG/{LFGMgr,LFGQueue,LFGDefines}.*`, `game/LFG/LFGHandler.cpp` | `2137d99` | ported (cross-map meeting-stone queue: JOIN/LEAVE/INFO with party-leader/raid/full gates, the role-based matcher on a 2s world-loop tick forming/filling real groups, SMSG_MEETINGSTONE_* wire; talent-tree role refinement is matchmaking-config-gated and left to class-based roles) |
| Outdoor PvP | `crates/world-core::outdoor_pvp`, `::world` | `game/OutdoorPvP/{OutdoorPvP,OutdoorPvPSI,OutdoorPvPEP,OutdoorPvPMgr}.*`, `GameObject::TickCapturePoint` | `2137d99` | ported (Silithus: gather/deliver silithyst → 200 captures the zone + Cenarion Favor buff + world states + rep/quest-credit. Eastern Plaguelands: the GAMEOBJECT_TYPE_CAPTURE_POINT slider engine [TickCapturePoint] drives four-tower control + the Echoes-of-Lordaeron buff progression + tower/count world states, ticked per-map every ~5s; the banner artkit/anim repaints on capture, the bonus spawns [Plaguewood flight master, Eastwall soldiers, Lordaeron shrines] fire through the dbscripts_on_event engine like upstream's StartEvents_Event, the bonus creatures are tracked [flight master owner-faction + particles] and dismissed when the tower is lost, the tower-quest kill credit fires on first capture, and the Crownguard graveyard link gates the EP graveyard to its holder. The honor-CP reward is now wired [SI grants 199, EP grants 189 via `add_honor_cp`] — the PvP honor subsystem shipped, closing the previously-noted "only remaining gap" [granular coverage sweep B9, 2026-06-24]. Remaining: only the minor `outdoor_pvp__OutdoorPvP` F1–F4 deltas.) |
| World events (WorldState) | `crates/world-core::world_state`, `::world`, `crates/content::world_scripts` | `game/World/WorldState.cpp`, `scripts/world/{war_effort,scourge_invasion}.cpp` (AQ War Effort, Scourge Invasion) | `2137d99` | ported (AQ War Effort complete + persistent; Scourge Invasion complete end-to-end + persistent — driver, all 4 content slices, `.scourge` command; only per-AI cosmetics omitted, e.g. storm weather) |
| BattleGrounds | `crates/world-core::{bg,bg_wsg,bg_ab,bg_av,world}` | `game/BattleGround/*` (`BattleGroundQueue`, `BattleGroundMgr`, `BattleGroundHandler`, `BattleGround`, `BattleGroundWS`/`AB`/`AV`) | `2137d99` | ported (all three classic battlegrounds complete — the cross-map queue [`bg::BgQueue` bracketed by level/10, faction-split, min/max-per-team pop → `SMSG_BATTLEFIELD_STATUS` queued/invited] + the full port-in [`CMSG_BATTLEMASTER_JOIN`/`BATTLEFIELD_PORT`/`LEAVE` → allocate one shared instance-type-3 instance, far-teleport the rosters to their `world_safe_locs` starts via `MapCommand::EnterBattleground`]. **WSG** [the `bg_wsg::WarsongGulch` CTF machine: flag pickup via the flag GOs + carrier auras 23333/23335, base-flag despawn-while-carried, capture at the base area-triggers → score + bonus honor [`hk_honor_at_level`], the dropped-flag 10s ground window with relay/return, the `SMSG_UPDATE_WORLD_STATE` scoreboard, first-to-3 win + win bonus + linger + port-out]. **AB** [the `bg_ab::ArathiBasin` node-capture machine — five nodes with the 60s capture timer + 3s banner delay, resource accrual scaled by held-node count, win at 2000; banner GO-use → `click_banner`, the per-node banner colour-swap [position-clustered], the resource/occupied-base/node-icon scoreboard, honor + reputation [509/510] + the 4/5-base quest casts [24061/24064] + sounds, exit triggers, port-out]. **AV** [the `bg_av::AlteracValley` machine — reinforcement pools [start 600, win at 0, near-lose 120], the 15-node capture machine [graveyards + towers + neutral Snowfall, 4-min/5-min timers, tower destruction −75], the 2 mines [45s reinforcement drip + 20-min reclaim], driven from the AV instance map task: banner GO-use → assault/defend [node resolved via `gameobject_battleground` event1], the per-(node,state) banner colour-swap [`event2`-keyed], the reinforcement + node-icon scoreboard, player-death −1, the general/captain/mine-boss kill hooks [`HandleKillUnit` → win / −100 / mine claim] with honor [730/729] + rep + quest spell 23658, the end-game surviving-tower/captain + held-grave/mine bonuses, exit triggers, port-out]. **Cross-battleground polish — now COMPLETE**: logout-from-queue cleanup [`WorldCommand::Logout` drains the BG + LFG queues]; the AV captain-death fire objects [`gameobject_battleground` event1 63/64, pulled off-field and shown on captain death]; the BG announcements [hardcoded English `LANG_BG_*` text since `mangos_string` isn't loaded — AB/WSG node/flag system chat via `bg_system_message_to_all` [`SendMessage2ToAll`, `$n` client-filled via `sender2`], AV node/mine/general herald monster-yells to all sessions via `av_herald_yell` [`DoSendYellToTeam`/`SendYell2ToAll`, Stormpike 11997 / Frostwolf 11998], AV near-lose neutral system chat]; per-node graveyard ownership [`SetGraveYardLinkTeam` → a dying player resurrects at the nearest `world_safe_locs` their team controls: `entities::nearest_among_graveyards` over a dynamic id set — AB `ab_owned_graveyards` (start GY + each occupied node), AV `av_owned_graveyards` (main GY + each owned-and-not-assaulted graveyard node), WSG `wsg_owned_graveyards` pinned to the team main (the both-allowed flagroom links are disabled during play)]. **The offline-hold feature landed 2026-08-03** (`#F2`/`#F10`/`#F11`): a logged-out participant keeps their slot for `MAX_OFFLINE_TIME` (300 s) instead of losing it at once, expiry stamps `AT_LOGIN_ADD_BG_DESERTER` (0x80) paid at the NEXT login rather than cast at logout, and the deserter gate now covers all three producers that reach `dispatch_bg_join` — only one had it, so a debuffed bot was re-dispatched into a queue it could not join. No migration was needed: `at_login_flags` already exists and `character.instance` already carries the rejoin. **The bot half was corrected the same day** (`#F15`/`#F16`/`#F17`): the exemption belongs on the bot manager, not inside the ported battleground function, so `step_bot_lifecycle` and the login manager now skip a bot inside a running battleground, and `step_bot_actions` gained the reference's `InBattleGround`/`InBattleGroundQueue` teleport guards — a bot can now be neither logged out nor teleported out of a match. Those guards are a deliberate improvement on the reference (it guards teleport/randomize but not logout) and are documented as such at each site, NOT as transcriptions. **`#F12` landed 2026-08-03** (`d7753928`): `bg_entry_point` IS persisted — migration 0079 adds `vanilla.character_battleground_data` (`Player::_SaveBGData`/`_LoadBGData`, minus the `instance_id`/`team` columns whose state this port already keeps on `character.instance` and derives from faction, plus a `join_zone` this port's `Position` needs), `save_bg_entry_point`/`load_bg_entry_point` write it at the two points that move the value and read it back in the character load, and `the_battleground_entry_point_round_trips_through_the_character_load` pins the round trip through the real save/load path. A relogged participant's exit portal now returns them where they entered. ~~**Missing — owners**: `#F18` (four `at_login` bits unported: RENAME / RESET_SPELLS / RESET_TALENTS / RESET_TAXINODES, left SET rather than silently consumed, and `AT_LOGIN_FIRST` now defined in two crates)~~ — **`#F18` is STALE as of 2026-08-06 and was already stale when written.** All four bits are wired. `RESET_SPELLS` / `RESET_TALENTS` / `RESET_TAXINODES` are paid AND cleared by the "Apply `at_login` requests" block at the end of the in-world login (`entities::at_login_flags_paid_on_login` selects the mask, `world::enter` runs `reset_spells_to_defaults` / `reset_talents` / `reset_taxi_nodes` in upstream's order and persists the clear through `entities::clear_at_login_flag`); `RENAME` is not in that block **upstream either** — `HandleCharRenameOpcode` consumes it on the character screen, which is where `character::rename` consumes it here. The one genuine gap was the PRODUCER side: nothing in the port could ever SET `AT_LOGIN_RENAME`, so the forced-rename flow was unreachable end to end. **Closed 2026-08-06**: `.character rename [$name]` is ported (`GmCommand::CharacterRename`, SEC_GAMEMASTER, the `characterCommandTable` row) — the selected-target arm runs on the map, the named arm goes to the world router (`WorldCommand::GmCharacterRename`) because the character may be on another map or offline, and both end in the same `at_login | AT_LOGIN_RENAME` UPDATE with upstream's two distinct confirmations (`LANG_RENAME_PLAYER` / `LANG_RENAME_PLAYER_GUID`). `AT_LOGIN_FIRST` **is** still defined in two crates, and `AT_LOGIN_RENAME` now joins it, for the reason documented at both sites: no crate edge joins `character` and `world-core`. Live-DB reach at the time of the fix: 644 characters, of which 617 carry `AT_LOGIN_FIRST` and **zero** carry any of RENAME / RESET_SPELLS / RESET_TALENTS / RESET_TAXINODES / BG_DESERTER — the four reset bits are transient by construction (a login pays them off), and RENAME had no producer, which is precisely why the count was zero. `bg__BattleGroundQueue#F7` (the free-slot top-up stops at the end of the warmup, not at `STATUS_WAIT_LEAVE`) landed earlier. Two findings owned by other slices also change BG behaviour: `combat__Unit_DealDamage#F8` (the death-durability gate omits `!InBattleGround()`, so a BG death to a creature still costs 10%) and `movement__RandomWaypointFleeHome#F6` (the >150yd despawn guard excludes battlegrounds as well as dungeons). This cell previously read "nothing material", which was wrong and is not an intentional divergence — a `ported` marker here ACKs nothing. **The `creature_battleground` spawn-event machinery landed 2026-08-06**: `LoadBattleEventIndexes`' creature half was never read — only `gameobject_battleground` was — so all 1,033 event-tagged battleground creature spawns (923 AV / 108 AB / 2 WSG, 26 of them spirit guides) stood on the field at once regardless of who held the node. `world/bg_spawn_event.rs` ports `m_eventObjects` + `m_activeEvents` + `SpawnEvent`/`OnObjectDBLoad`/`ChangeBgCreatureSpawnState`, seeded from each mode's `Reset`/`InitializeNode`, and the swap is driven from the points that already swapped the banners: AB `DoUpdateBanner`, AV `PopulateNode` (node family + the `BG_AV_MAX_NODES + node` graveyard-guard family), AV `ChangeMineOwner`, the tower-destroyed marshal despawn, the captain-death events, and WSG `StartingEventOpenDoors` for the two spirit guides. **One deliberate simplification**: the graveyard-guard tier (`m_teamQuestStatus` — the armour-scrap turn-ins that upgrade Stormpike Defender to Seasoned/Veteran/Champion) is unported, so the tier is always 0, which is every match's starting value. **`SMSG_BATTLEGROUND_PLAYER_JOINED` (0x2EC) / `_LEFT` (0x2ED) landed the same day**: neither opcode nor sender existed, so the live participant list never updated between `MSG_PVP_LOG_DATA` snapshots. Both are now broadcast to the subject's own team (never echoed to the subject): JOINED from the battleground map enter (`AddPlayer`, which upstream also fires on map arrival), LEFT from the leave-the-match paths only — a logout keeps the slot, so upstream's `EventPlayerLoggedOut` sends nothing and only `RemovePlayerAtLeave` builds the packet. **Residual**: upstream also sends LEFT when a five-minute offline hold expires unclaimed; this port drains those in the world router, which holds no handle on the instance's map task, so a long-gone participant stays listed until the match ends. `BattleGroundMgr::ToggleTesting` is deliberately not ported (dev-only). `just parity-burndown` is the live list; the only permitted skips are entries under "Intentional divergences" in `M4I_AUDIT.md`.) |
| Creature linking | `crates/world-core::linking`, `::world` | `game/Entities/CreatureLinkingMgr.*` | `2137d99` | partial |
| Spawn pools | `crates/world-core::pools`, `::world` | `game/Pools/PoolManager.*` | `2137d99` | ported |
| XP / leveling | `crates/world-core::{combat,entities,world}` | `game/Globals/Formulas.h` (`MaNGOS::XP`), `Player::GiveXP/GiveLevel` | `2137d99` | ported |
| Groups / guilds | `crates/world-core::groups`, `::guilds`, `::world` | `game/Groups/*`, `game/Guilds/*`, `game/Loot/LootMgr.cpp` | `2137d99` | parties complete (formation/promote/kick/chat/member-stats/shared XP+quest-credit/raid-convert+subgroups+ready-check+markers/persistence/loot-method + **group loot roll + all loot methods (round-robin/master/FFA/threshold + gold split)**); guilds complete bar the [vanilla-absent] event log (create/invite/accept/roster/info/query/promote/demote/notes/MOTD/info-text/ranks/leader/leave/remove/disband/guild+officer chat/emblem-vendor, distinct-account count, persistence) |
| Social (who / friends / inspect / trade / duels) | `crates/world-core::world`, `::trade`; `bin/vanilla-world::server` | `game/Handlers/{Misc,Social}Handler.cpp`, `game/Social/*`, `game/Trade/TradeHandler.cpp`, `game/Combat/DuelHandler.cpp` | `2137d99` | partial (/who [now with guild name], friends+ignore [migration 0021, persistent], inspect, trade [atomic item/gold swap], duels [flag GO + countdown + out-of-bounds + win-at-1-HP] done) |
| Chat | `crates/world-core::chat`, `::world` | `game/Chat/ChatHandler.cpp`, `Player::Say/Yell/TextEmote/Whisper` | `2137d99` | partial |
| NPC interactions (gossip/trainers/vendors/repair) | `crates/world-core::npc`, `::world` | `game/Entities/{NPCHandler,ItemHandler}.cpp`, `Player::PrepareGossipMenu/OnGossipSelect`, `GossipDef.*` | `2137d99` | partial |
| Conditions | `crates/world-core::conditions` | `game/Globals/Conditions.*` | `2137d99` | partial |
| Mail | `crates/world-core::mail`, `::world` | `game/Mails/Mail.{h,cpp}`, `MailHandler.cpp` | `2137d99` | ported (migration 0025; send/list/take/return/COD/query, 1h delivery, template mails + their `mail_loot_template` attachment). Both halves of template-item generation are ported: `MailDraft::prepareItems` as `mail::prepare_items`, run at **send** by `send_template_mail` (whose two callers — quest reward and the `SEND_MAIL` script — always address an online receiver, i.e. upstream's `if (pReceiver)` arm), and `Mail::prepareTemplateItems` as `mail::prepare_template_items`, run from the character load (`Player::_LoadMails`) for mails posted while the receiver was offline. Migration 0085 adds the `mail.has_items` column the deferred half needs to stay idempotent — it is sticky across the receiver taking the attachment, so a reward is never re-minted. **`game/Mails/MassMailMgr.{h,cpp}` is NOT ported** — no `AddMassMailTask`, no queue, no `GetStatistic`; its callers are `SendEventMails` (the one `game_event_mail` row: event 17 Scourge Invasion, serverside, no auto-start) and the `.send mass mail/items/money` GM commands, which the port also lacks |
| Mail | `crates/world-core::mail`, `::world` | `game/Mails/Mail.{h,cpp}`, `MailHandler.cpp` | `2137d99` | ported (migration 0025; send/list/take/return/COD/query, 1h delivery, template mails + their `mail_loot_template` attachment). `MailDraft::prepareItems` is ported as `mail::prepare_items`, run at **send** for online and offline receivers alike — the port's loot roll needs no `Player*`, so `Mail::prepareTemplateItems` (upstream's generate-at-load half for offline receivers) has nothing left to do and is deliberately absent; with no `has_items` column it would re-mint a taken attachment on every inbox open. **`game/Mails/MassMailMgr.{h,cpp}` is now ported** (2026-08-06) as `crates/world-core::mass_mail` + `::world::mass_mail_state`: `MassMailMgr::{AddMassMailTask,Update,GetStatistic}` and the `MassMailer.SendPerTick` knob (`ServerConfig::mass_mailer_send_per_tick`, default 10 per 50 ms tick). The queue lives on the **world registry**, not a map: a receiver set spans every map, so ADR 0008 puts it behind `WorldCommand::MassMail` + a resolved-task channel, drained by a 50 ms `select!` arm armed only while the queue is non-empty, and flushed whole (`Update(true)`) on shutdown as Master.cpp does. All four callers landed with it: `GameEventMgr::SendEventMails` (the `game_event_mail` loader now lives in `GameEventStore`, keyed by the SIGNED event id so a stop looks up the half upstream's `uint16` loader can never fill) and the three `.send mass mail|items|money` GM leaves (`sendMassCommandTable`, all SEC_ADMINISTRATOR, sharing the single-target `.send` path and its item validation). Upstream's two receiver `SELECT`s collapse into one (every character's race is playable, so the race-filtered form already IS the unfiltered form) and `deleteDate IS NULL` is carried as `delete_date IS NULL` (migration 0087 gave this port soft-deleted characters; mailing one would put a letter in a mailbox no account can open). `sMailTemplateStore.LookupEntry` validation is not reproduced: `MailTemplate.dbc` is not a DBC this port reads. ~~**Residual gap**: `game_event_status` is still absent~~ — **closed 2026-08-07** (migration 0086): the registry now reads the events that were running at shutdown, seeds each as `resume = true` only if it was among them, and mails the rest; every flip (schedule or `.event start`/`.event stop`) writes the table back. See the Game events row |
| Auction house | `crates/world-core::auction`, `::world` | `game/AuctionHouse/AuctionHouseMgr.*`, `AuctionHouseHandler.cpp` | `2137d99` | ported (migration 0026; sell/bid/buyout/cancel/search + 60s expiry sweep; per-faction pool; neutral goblin house + quality/category search filters deferred) |
| Trade | `crates/world-core::trade`, `::world` | `game/Trade/TradeHandler.cpp` | `2137d99` | ported (see the Social row — atomic item/gold swap + enchant-through-trade) |
| World tick / runtime | `crates/world-core::world`, `bin/vanilla-world` | `game/World/World.*`, `mangosd/*` | `2137d99` | partial |
| ScriptDevAI content | `crates/content` | `game/AI/ScriptDevAI/*` | `2137d99` | partial (engine + world/outdoor content + a large dungeon/raid boss layer in `crates/content`. **Instance door/event surfaces**: `instance_razorfen_kraul` [47] (+ the **Willix the Importer escort** [`npc_willix_the_importer`, quest 1144 — a player-attended `script_waypoint` escort out of the Kraul with two Raging Agam'ar boar ambushes + the quest reward at the exit]), `instance_scarlet_monastery` [189], `instance_onyxias_lair` [249], `instance_maraudon` [349], `instance_blackfathom_deeps` [48], `instance_razorfen_downs` [129], `instance_scholomance` [289], `instance_uldaman` [70], `instance_sunken_temple` [109] (backbone + the **Atal'ai statue order puzzle** — the six statue events [3094/3095/3097/3098/3099/3100, `AntalarionStatue` `EventScript` bindings] advance a counter only on the correct next statue [S,N,SW,SE,NW,NE], the sixth summoning Atal'alarion; a correct statue lights its green light, a wrong one makes no progress; slaying the six Atal'ai guardians drops the Jammal'an force field + wakes Jammal'an/Ogom [intro yell + `SetCreatureUnitFlag` immunity clear], Jammal'an's death wakes the Shade of Eranikus, and evade re-clears immunity so a wipe never locks the gate. The **Avatar of Hakkar flame ritual** is ported too [ringing the Gong of Hakkar (`AvatarOfHakkarEvent`, event 3130) → TYPE_AVATAR IN_PROGRESS summons the Shade + shuts the chamber doors + starts the `MapScript::update` wave summons (Hakkari Minions + a Bloodkeeper at the summoning circles via `SummonCreatureAtObject`, Nightmare Suppressors at the doors); dousing the four Eternal Flames (`EternalFlame` GO-use → SPECIAL) counts each and the fourth has the Shade self-cast Summon Avatar (`SummonHakkar` `SpellScript` → `morph` to the Avatar); a flame doused while a Suppressor lives arms a 20s grace window (the Shade's Suppression aura approximated by tracking live Suppressors, since `MapScript` can't query auras) and failing to kill it fails the ritual; Avatar death=DONE, an event mob evading=FAIL]; the Idol/big-light visuals + the wrong-statue trap [TRAP-type GO, no engine activation path] + the evil-circle despawn-on-summon + the Suppressor arrival yell are cosmetic follow-ups. **npc_malfurion_stormrage** (the summoned temple-speech NPC — Spirit Spawn-In + a 4-line bow-and-speak with the questgiver flag hidden during it) and **at_shade_of_eranikus** are ported too: the latter is the first **player-aware area-trigger script** [the new `AreaTriggerScript` engine subsystem — a trait bound by area-trigger id, dispatched with the entering player as the `EventCtx` source, so it can gate on the player's quest state, unlike the player-less `MapScript::on_area_trigger`; + the `EventCtx::quest_status`/`quest_rewarded` accessors], summoning Malfurion (once, instance-gated) for a player who turned in *The Charge of the Dragonflights* (8555) and is still on *Eranikus, Tyrant of the Dreams* (8733). **ST [109] is FULLY ported.**), `instance_stratholme` [329] (backbone — the 10 encounter slots + the door/gate surface: the three ziggurat doors open as Baroness/Nerub'enkan/Maleki fall, Ramstein's death opens the slaughter side gate, engaging the Baron seals his Slaughterhouse door [any other state reopens it + the gauntlet port], the Black Guards' fall opens the Baron door, and a door spawning into a progressed instance pre-opens [relog]; doors driven by entry via `UseDoorOrButton`/`SetDoorOpen`. The **Baron run + Ysida rescue** is ported [using the gauntlet gate (`GauntletGate` GO-use 175357) starts TYPE_BARON_RUN → summons Ysida caged + a 45-min `MapScript::update` timer that ticks only while the Baron is unengaged, with 10-min/5-min/Ysida warnings; expiry fails the run, opens the cage, and the Baron soul-drains Ysida; killing the Baron in time completes it via the NEW `MapEffect::RewardMapPlayers` (strip the ultimatum aura + credit Ysida for *Dead Man's Plea* + cast *Ysida Freed* across the map's players) + open the cage + Ysida's epilogue; the group-wide ultimatum visual aura is a cosmetic follow-up]. **npc_aurius** is ported [the Argent ally — turning in the Medallion of Faith (5122) enlists him (TYPE_AURIUS); when the Baron is engaged the instance teleports him in (the new `MapEffect::TeleportCreature`), turns him `FACTION_VICTIM`, and sets him on the Baron, and on the Baron's fall he feigns death with his questgiver flags restored; his 3-state gossip greeting is a cosmetic follow-up]. The **Ramstein slaughter gauntlet** is ported [the 13 abominations' deaths advance TYPE_RAMSTEIN SPECIAL — the first opens the gauntlet port, the last looses Ramstein (Slaughterhouse door opened then shut after 10s); his death floods the square with 30 Mindless Undead (one per 400ms) + 5 Black Guards, clearing the flood arms the 60s Black Guard march, and the last Black Guard's death sets TYPE_BLACK_GUARDS DONE (→ Baron door); the summoned creatures' staged walk into the square is a positional follow-up]. The **Barthilas patrol-run** is ported [the Service Entrance gate (`ServiceGate` GO-use 175368) sends Barthilas warning the Baron + walking to the door (`CreatureMoveToPoint`), then an 8s timer teleports him to his throne (`TeleportCreature`)]. Genuine defers: the ziggurat crystal/acolyte SPECIAL gating [needs the live-entity ziggurat sort `MapScript` lacks], the Scarlet Bastion defense, the type-6 gate traps, the optional Jarien/Sothos Reckoning event. The **Postmaster postbox event** is ported [`go_stratholme_postbox` on the six postboxes — opening one spawns three Undead Postmen; the instance counts opens via TYPE_POSTMASTER and the second readies the event (SPECIAL) so the next postbox opened summons Postmaster Malown (DONE)]), `instance_gnomeregan` [90] (the Thermaplugg surface — the Final Chamber door locks while he is engaged and reopens on his death/wipe, and the six gnome-face panels light/darken as the boss arms and players shut off their bomb-launchers; the **Blastmaster Emi Shortfuse cave-in event** is ported too [`npc_blastmaster_emi_shortfuse` `BlastmasterEmiAi` — a gossip-started, player-attended escort whose ~40-beat phase machine (run out of combat to stay in step with the waypoints) opens the south then north cave-in tunnels, pours seven hardcoded waves of Caverndeep Ambushers/Burrowers, counts down and detonates each (the Explosion casts collapse the tunnel via `nearest_gameobject_guid`+`use_door`), then lures out Grubbis (+ Chomper) whose death (`on_summon_died`) completes it; a wipe fails it, reseals the tunnels, and `despawn_summons` the waves]; only the cosmetic explosive-charge gameobjects Emi plants (`TYPE_EXPLOSIVE_CHARGE`) remain a data-block (their GO spawn positions the `OnObjectCreate` hook does not surface); plus the **Kernobee escort** [`npc_kernobee`, quest 2904 *A Fine Mess* — a `FollowerAI` captive stood up and led to the exit landing, where reaching it rewards the leader's party and despawns him]), `instance_wailing_caverns` [43] (the four serpent lords' deaths arm the Disciple's escort [slot SPECIAL] and — the first time — have the Disciple call the raid in [`SAY_INTRO` via `MonsterBroadcastText`]; the instance stores Naralex's guid for the ritual. The **Naralex awakening escort** is ported too [`npc_disciple_of_naralex` — gossip-started once SPECIAL, he walks his `waypoint_path` PATH_ID_NARALEX (reachable via the new waypoint_path escort source — see below), pausing at three stops: a Deviate Raptor corner, a banish circle (Cleansing + viper/adder ambush), and Naralex's chamber where the awakening ritual summons Moccasins→Nightmare Ectoplasms→Mutanus, awakens Naralex (slot DONE via `set_creature_stand_state`/`broadcast_text_by`), and plays the farewell; self-heals <80% + Sleeps a random attacker, first-hit context yell. The levitate/hover fly-out is a known upstream core gap; the `DespawnAll` instance-wide sweep + the Mysterious-Chest player-enter respawn need hooks the engine lacks and are cosmetic follow-ups]. NEW ENGINE: an escort started with a global path id now falls back to the shared `waypoint_path` store [`load_waypoint_path_escorts` + `start_escort_runtime`'s `or_else`] when no per-entry `script_waypoint` exists — upstream `npc_escortAI::Start`→`WaypointManager::GetPathFromOrigin`), `instance_deadmines` [36], `instance_dire_maul` [429] (backbone — the 19 slots + door surface: Tendris's Warpwood door, Alzzin's crumbled wall + corrupt vine, and the East pylon→Immol'thar force field [all five Crystal Generators shut off]; the wing bosses + North ogre guards record their slots on death; the pylon guards now drive the force field live [Aberrations/Remnants grouped to their generator by position]; the **Ironbark redemption** is ported [Zevrim's death morphs stored Old Ironbark 11491 into Ironbark the Redeemed 14241 via the new MapEffect::MorphCreature, and the Redeemed's death sets TYPE_IRONBARK; the Conservatory door's live open is DB gossip, its create-time open a persistence no-op for fresh DM]; the **Prince Tortheldrin betrayal** is ported too [Immol'thar's death (TYPE_IMMOLTHAR DONE) turns the stored, friendly Prince hostile (faction 14) + taunts + removes his loot-chest aura — `instance_dire_maul.cpp`'s TYPE_IMMOLTHAR arm]; the **Gordok tribute-run surrender** is ported too [King Gordok's death (TYPE_KING_GORDOK DONE) turns the surviving stored ogres (Captain Kromcrush + Cho'rush, alive = own slot not DONE) friendly and Cho'rush hails the party + summons Mizzle the Crafty — `instance_dire_maul.cpp`'s TYPE_KING_GORDOK arm]; the **Gordok Tribute loot condition** is ported too [`check_condition_criteria_meet` — the `CONDITION_INSTANCE_SCRIPT` ids 0..=6 (DB conditions 733-739) gate the Gordok Tribute chest's loot tier on how many of the six North-wing tribute bosses (Moldar/Fengus/Slipkik/Kromcrush/Cho'rush/Stomper Kreeg) survived to King Gordok's turn-in; was fail-closed, now answers the count]; Mizzle's tribute-chest gossip + waypoint walk are DB-driven (no C++ script) and the ogre-suit disguise is a cosmetic follow-up; the **Dreadsteed warlock ritual** is ported in slices — the `event_spells_warlock_dreadsteed` triggers [`DreadsteedRitualEvent`: 8420 summons the wave mob + J'eevee → IN_PROGRESS, 8428 SPECIAL→DONE] and the wave AI [`npc_warlock_mount_ritual` 14501 `WarlockMountRitualAi` — a no-movement timeline: a 48 s delay, then ten demon-wave relays fired via the NEW `ScriptCtx::start_relay(id)` verb on the existing `dbscripts_on_relay` engine (each relay summons a pack of Xorothian Imps + a Dread Guard, the mob their summoner), then teleport-out + TYPE_DREADSTEED SPECIAL]; and the **pulsing ritual objects** [`go_dreadsteed_quest_objects` — the instance stores the bell/candle/wheel (+ the candle's invisible aura-trap), and from `MapScript::update` pulses each lit object's survival aura (23117/23120/23226) onto the player who lit it via the NEW `MapScript::on_object_use` hook + `MapEffect::GameObjectCastSpell`, snuffs one out on a clock, and fails the ritual (despawning the wave mob) if all three ever go dark — the upstream `DreadsteedQuestObjects` AI tick + the wave mob's deactivate timer + the instance's all-dark check, consolidated onto the instance since gameobjects have no per-object AI]. **The DM Dreadsteed ritual is gameplay-complete**; only the cosmetic ritual-symbol/circle/portal glow (a respawn-by-guid visual) remains), `instance_shadowfang_keep` [33] (backbone — the courtyard door [freed NPCs], Wolf Master Nandos's Arugal door, and the Sorcerer door on the fourth Void Walker; the **Fenrus appear-event** is ported [his death summons a cinematic Archmage Arugal who runs his shadow-fire DialogueHelper sequence — appear/yell, shadow flame, lightning focus, vanish — leaving four Void Walkers (mob_arugal_voidwalker, whose deaths drive the Sorcerer-door counter), via the new MapEffect::SetCreatureVisible]; and the **Vincent/Arugal intro cinematic** is ported too — Vincent dies, Arugal fades in (via the new MapEffect::CreatureEmoteGuid + SetCreatureFacingTo), taunts, and teleports out; and Rethilgore's death now cues the freed prisoners Ada/Ash to cheer; and the **trapped-prisoner escort** is ported [`npc_shadowfang_prisoner` `SfkPrisonerAi` — one AI for Sorcerer Ashcrombe (3850) + Deathstalker Adamant (3849): a "Please unlock the courtyard door." gossip (gated on `TYPE_FREE_NPC != DONE`) starts each prisoner's player-attended `script_waypoint` escort to the courtyard door, where they pause (Ashcrombe held at his last WP via the paused-last-waypoint hold), unlock it (Ashcrombe casts Unlock 6421, Adamant fumbles by emote), and a small timed speech opens the door (`set_data(TYPE_FREE_NPC, DONE)`) — Ashcrombe then teleports out and vanishes, Adamant resumes to the exit and despawns; facing the door + the run-speed bump are cosmetic omissions]; and **Deathstalker Vincent's combat AI** is ported [`npc_deathstalker_vincent` `VincentAi` (4444) — the intro's hostile NPC made unkillable by players via `set_death_prevention` (the cinematic's dead pose is what fells him); a denied killing blow (`just_prevented_death`) turns him friendly (faction 35) and sends him evading with `SAY_VINCENT_DIE`, and a struck Vincent first rises from the dead pose] — **Shadowfang Keep is fully ported**), `instance_blackrock_spire` [229] (backbone — six encounter slots + the door surface: Pyroguard Emberseer's combat door [`SetDoorOpen`] + his exit on death, the Stadium/Gyth combat + exit doors, the Rookery entrance, and Drakkisath's twin doors on death; the Rookery Hatcher [npc_rookery_hatcher — Strike/Sunder plus peeling off to walk to and Disturb the nearest unhatched egg via the new ScriptCtx::nearest_available_gameobject + combat-movement toggle] is ported; the **Stadium arena event** is ported [the arena trigger summons Lord Victor Nefarius + Rend Blackhand; Nefarius's DialogueHelper commentary announces seven trash waves (chromatic whelps/dragons + Blackhand handlers), then Gyth, then Rend on Gyth's fall — a cleared wave sends the next off the mob-death chain, a wipe (an arena mob evading) fails it + despawns the announcers; the 12 spectators + the Nefarius/Rend cinematic walk-around + their 5% death-taunts are cosmetic tails]; the **Hall of Binding room event** is ported too [entering UBRS (`areatrigger` 2046, via `on_area_trigger`) sorts the captured Blackhand Summoner/Veteran garrison mobs into the seven rooms by proximity to each rune (within 10 yd, against the runes' fixed spawn positions — sidestepping the live-scan block by using positions stored at `on_creature_create`), and clearing a room lights its rune [`on_creature_death`], all seven opening `GO_EMBERSEER_IN`]; the **Solakar Flamewreath wave event** is ported too [the Father Flame brazier (`go_father_flame` 175245 GO-use) arms it via `set_data(TYPE_FLAMEWREATH, IN_PROGRESS)`, the instance then pouring six waves of two Rookery adds (first wave Hatchers, later rolled Hatcher/Guardian) at a 30 s→40 s cadence from `MapScript::update`, then Solakar (SPECIAL→DONE on his death); a wipe fails it and the brazier can re-arm]; the **Emberseer-freeing event** is ported too [using the Altar of Emberseer (`SEND_EVENT` 4884, `AltarOfEmberseer` EventScript) signals SPECIAL → the instance drops the captured Blackhand Incarcerators' immunity, emotes the start, and pulses `EVENT_EMBERSEER_GROW` into his AI from `MapScript::update` (twenty pulses → his existing transform); an Incarcerator pull seals his door, his death lights the seven binding runes + opens his exit, and an Incarcerator evade fails it, respawns the captors immune, and resets the runes] — **BRS [229] is now fully ported** (room event, Stadium, Flamewreath, Emberseer-free + all bosses); only Drakkisath's pure-`EventAI` shell remains, doors already open on his death), `instance_blackrock_depths` [230] (the 13 encounter slots + door-on-completion [Vault Secret Door, Lyceum + Iron Hall golem/throne doors, Tomb exit] + Flamelash's seven-dwarf-rune toggle; engaging Magmus rouses the Iron Hall stone guardians (npc_ironhand_guardian — passive statues that shed their stone and spew Gout of Flame, via the new MapScript::on_creature_enter_combat hook) and opens the golem-room doors, and his death opens the throne room; the **Tomb of the Seven dwarf gauntlet** is ported — `boss_doomrel`'s challenge gossip seals the combat door and the instance wakes the seven dwarves one per round [hostile faction 754 via the new `MapEffect::EngageCreature`], every 30s or as each round's dwarf dies, reopening + respawning on a wipe [`on_creature_evade`], Doomrel's death completing it; **Plugger Spazzring + the Grim Guzzler ale-theft event are ported** — looting a bar mug [`go_bar_ale_mug` GO-use] warns him, the third theft [or a pickpocket] turns him Dark Iron, and his death riots the bar [the stored patrons flip hostile via the new `MapEffect::SetCreatureFaction`]; the **Relic Vault** is ported too — the four constructs sit inert [`UNIT_FLAG_UNINTERACTIBLE` via the new `MapEffect::SetCreatureUnitFlag`] until all twelve coffer doors are opened [`go_relic_coffer_door`], which wakes them and summons Watcher Doomgrip, and clearing the vault opens the Secret Door; `npc_phalanx` is ported — Plugger's death sends him marching [the new `MapEffect::StartEscort`, a player-less path-walk] to bar the door, Ironforge-aligned, where he holds with Thunderclap/Mighty Blow/Fireball Volley; **the Grim Guzzler bar patrol is ported** — killing Ribbly Screwspigot [or Phalanx now arming his 10s `uiCallPatrolTimer` once Plugger is down] summons a Fireguard Destroyer + two Anvilrage Officers behind the bar door, who march into the Guzzler and deliver the Fireguard’s two challenges before the event completes [the new `MapEffect::MonsterScriptTextGuid` lets the one summoned Fireguard speak rather than a random one of the 45 static copies]; the **Ring of Law arena** is ported too — tripping the arena trigger [`areatrigger` 1526, via `on_area_trigger`] summons High Justice Grimstone [`npc_grimstone`, a player-less `script_waypoint` escort], who walks the ring narrating the event and opening the east/north gates for two rolled trash waves then a random ring boss; clearing a wave [every summon dead, via `on_summoned`/`on_summon_died`] advances his phase machine, his final waypoint marks it DONE + respawns the spoils chest [`GO_ARENA_SPOILS`], and an arena-combatant evade [`on_creature_evade`] fails it so he reopens the gates and despawns [the teleport/flash casts are cosmetic visuals]; the **Banner-of-Provocation gladiator variant** is ported too — using a banner casts the new `SummonThelrinDnd` `SpellScript` (27517), which primes a banner-pending marker the trigger promotes to SPECIAL [or flips a running event to it]; Grimstone's boss step then looses Warlord Theldren + four of eight rolled gladiators instead of a ring boss, clearing the band credits the challenge quest [9015, kill-credit 16166] to the arena party, and the spoils chest respawns only on this SPECIAL path; the **Jail Break Windsor escort** is ported too (core) — accepting quest 4322 [`on_quest_accept`] starts Marshal Windsor's player-attended `script_waypoint` escort out of the Detention Block, narrating each cell, opening the supply door + crate, `UpdateEntry`-ing to Reginald Windsor + self-casting Windsor's Frenzy on re-equip, and completing the quest for the party at the last waypoint; he pauses at each cell tracking the phase until the instance signals SPECIAL — set when a Detention Block jailer [Ograbisi/Shill/Crest/Jaz] dies — and his update resumes the matching step [the resume switch ported verbatim]; the **Dughal/Tobias prisoner gossip frees** are ported too [`npc_dughal_stormwing` / `npc_tobias_seecher` — while the quest is incomplete each offers a free-me gossip that signals SPECIAL to resume Windsor + thanks the player, the quest gate preventing a re-free; their exit walk is their `creature_movement_template`] — **the BRD Jail Break is fully ported**; only the cosmetic cell-facing remains; the **Grim Guzzler Rocknot ale event** is ported too [`npc_rocknot` — each ale rewarded [`on_quest_rewarded`, quest 4295] is counted by the instance [SPECIAL bump], the third tipping `get_data` to SPECIAL so he lurches off the standalone keg-smash waypoint path, casts Drunken Rage, shatters the keg [`GO_BAR_KEG_SHOT`] + blows the back door + arms its trap, and the bar reacts [DONE → the instance rouses Phalanx]; the **Hurley Blackbreath keg-smash brawl** is ported too [`npc_hurley_blackbreath` + `go_bar_beer_keg` — smashing the three kegs [TYPE_HURLEY SPECIAL count] storms Hurley + three cronies in immune; each crony [`BlackbreathCronyAi`, bound by entry] trails Hurley via `ctx.follow` while he marches his escort to the keg room, where he drops immunity + notifies the cronies to drop theirs and the brawl goes live with Flame Breath + a sub-third Drunken Rage]; the **Mistress-Nagmara Potion-of-Love branch** is ported too [`npc_mistress_nagmara` — handing her the Love Potion (quest 4201) starts a phase machine that chases Rocknot (`follow`/`within_dist`), seduces him, and feeds him the potion → `TYPE_NAGMARA` SPECIAL; Rocknot then starts his escort, diverts at WP1 onto the alternate WP10-34 path under the stairs (via the new `ScriptCtx::set_escort_waypoint` waypoint-jump verb + the paused-last-waypoint hold), and pokes Nagmara back (phase 4) for the endless kiss; the WP17 bar-door + Rocknot's questgiver-flag drop are cosmetic follow-ups]]), `instance_zulfarrak` [209], `instance_zulgurub` [309] (also: Hakkar's one-shot entrance/altar yells via the new `MapScript::on_area_trigger` hook), `instance_ruins_of_ahnqiraj` [509] (AQ20 backbone — 6 encounter slots [Kurinnaxx/Rajaxx/Moam/Buru/Ayamiss/Ossirian] + an entry-keyed boss/Rajaxx-army guid store [Andorov, the colonel, two majors, four captains] for the crystal/wave cross-actor lookups; the ported Moam/Buru/Ayamiss/Ossirian self-report IN_PROGRESS/DONE/FAIL through it, and it keeps the Ossirian crystal-weakness trigger ring as a guid *collection* [`select_guids`]; and it now runs the **Rajaxx army-wave sequencing** — `set_data(TYPE_RAJAXX, IN_PROGRESS)` starts the clock and `MapScript::update` marches the seven captain/major spawn-groups (Rajaxx heralding the later ones) then the General's own group every 3 min, via the new `MapEffect::SetSpawnGroupInCombat`; the early-trigger-on-wipe needs a group-despawn hook the engine lacks, so the timer is the floor; and the event is **driven end to end by the General Andorov escort** — `spawn_andorov` summons Andorov + four Kaldorei when Kurinnaxx falls, and `on_creature_death(Rajaxx)` closes it [`TYPE_RAJAXX` DONE] and notifies Andorov to quartermaster); the AQ20 elite trash mob_anubisath_guardian is ported too [a randomised loadout — one of two damage spells / AoEs / spell reflections / death throes (Enrage or Explode at 10%) / summons — keeping up to four adds], `instance_temple_of_ahnqiraj` [531] (AQ40; tracks the Bug Trio consume count and the dead/living bug guids, full-healing the survivors via the new `MapScript::on_notify`/`MapEffect::NotifyCreature` bridge), `instance_blackwing_lair` [469] (13 slots, the main-gate open/close, the per-wing exit doors opening as each boss falls [+ relog door state]; the **Razorgore egg event** — Grethok the Controller's pull starts it, the monster generators spew four egg-room defenders every 15 s [first at 40 s] against the 40-defender/12-dragonspawn caps, and a wipe schedules the 30 s Razorgore+egg respawn; the **Nefarian event** — Lord Victor Nefarius's gossip-intro opens two random drakonid tunnels, and the drakonid-count → Nefarian `SPECIAL` → 5 s descent via `SummonCreatureAt` + dismisses Nefarius. the **Orb of Domination possess** — Grethok's death frees the orb [`on_creature_death`→`get_data(DATA_ORB_READY)`], a raider clicks it [`GoUseScript`→the new `EventCtx::possess`] to seize Razorgore, whose Destroy Egg [`SpellScript`] signals the instance per egg [`set_data(DATA_EGG_DESTROYED)`], and the last egg marks him `SPECIAL` + frees him [`NotifyCreature` release]. The possessing-player cast path is now wired — a possessed creature's possess-bar `CMSG_CAST_SPELL` resolves AS the creature [`possessed_creature_of`→`possessed_cast`], and a gameobject-targeted script spell fires its effects against the GO [`cast_on_gameobject`→`dispatch_spell_effect`], so Destroy Egg lands on a dragon egg end-to-end. The **5-hour Scepter of the Shifting Sands quest** taunt clock is ported too (accept→`TYPE_QUEST_SCEPTER` IN_PROGRESS starts it, Nefarius jeers at the 0/2h/2h/30m/30m marks via `MonsterScriptText`, the final step fails the quest). **BWL [469] is fully ported** — all 7 bosses + Victor Nefarius + Grethok, the backbone, the Razorgore egg/orb/possess event, the Nefarian drakonid event, and the Scepter quest), `instance_naxxramas` [533] (the four-wing backbone — 16 encounter slots, a per-entry boss GUID store for cross-actor `select_guid` lookups, and the door/gate sequencing: the Arachnid gate/web/inner doors, the Plague entry/exit + Heigan self-seal reopen on win/wipe + Loatheb door, the Military Gothik two-side gates [+ Gothik dying now plays the **Four Horsemen taunt** cinematic — the first multi-speaker DialogueHelper consumer, via the new MapEffect::MonsterBroadcastText; and Sapphiron dying now plays the **Kel'Thuzad/Lich King pre-fight banter** through the same single-array DialogueHelper; and the **Faerlina intro** — her area trigger has her Worshippers stand, channel Dark Channeling, then kneel, via the new MapEffect::SetCreatureStandState + RemoveCreatureAura] + the Four Horsemen kill-counter door [opens only on the fourth fall], the Construct Patchwerk/Gluth exits + the Gluth→Thaddius bridge door + Thaddius SPECIAL guard, and the frostwyrm waterfall + Kel'Thuzad exit), `instance_molten_core` [409] (door-on-death / gong / cannon / Hakkar-power-stack / rune-dousing / area-trigger surfaces; IN_PROGRESS/FAIL combat-state tracking + gauntlets/patrols deferred — no `on_creature_enter_combat`/`evade` MapScript hook yet — for ZG: Arlokk's forcefield, the Mar'li/Arlokk wipe respawns, and Mandokir's descent are sequenced with those bosses + the evade hook). **Boss AIs** (~79): Onyxia; standalone raid singles Azuregos + the four emerald dragons (Ysondre/Emeriss/Taerar/Lethon, incl. the Spirit Shade add) + Kazzak + Maws (the Azshara leviathan summoned by the Arcanite Buoy event — Thrash / enraging Frenzy / Rampage / Dark Water, with the buoy `SEND_EVENT` summon ported as `ArcaniteBuoy`); **Molten Core** 9/10 (Lucifron, Magmadar, Gehennas, Garr+Firesworn, Baron Geddon, Shazzrah, Golemagg+Core Rager, Sulfuron+Flamewaker Priest, Majordomo Executus, Ragnaros — all 10 bosses ported — Golemagg now signals his unkillable Core Rager dogs to suicide on his death via the new SPELL_EFFECT_INSTAKILL engine effect) + `instance_molten_core` [409] (rune-dousing gates Majordomo's summon; Majordomo cannot be killed and submits when his 8 Flamewakers die — turning friendly; the flame-circle removal is a verified data-block [GO_CIRCLE_* unspawned], Ragnaros cycles emerged combat with a submerge phase ringing him with 8 Sons of Flame; Majordomo's defeat-retreat speech + the three-page gossip summon outro spawn Ragnaros and trigger his arrival via the Elemental-Fire kill — **all 10 MC bosses now run end to end**; only the lava splash/steam outro visuals + InstanceData save/load remain); **Blackwing Lair** the drake trio (Firemaw/Ebonroc/Flamegor) + Broodlord + Chromaggus (his two breaths rolled per encounter; Elemental Shield/Brood Affliction are upstream-TODO dummies) + Vaelastrasz (gossip-plea engage → hostile, Burning Adrenaline/Essence of the Red; the Nefarius corruption cinematic deferred — no area-trigger hook) + **Razorgore** (combat half — death prevention holds through the orb/egg intro event [his AI is suspended while a raider mind-controls him], and the instance releases him via `on_notify` → full heal via Warming Flames + Conflagration/Fireball Volley/War Stomp/Cleave; `just_prevented_death` → FAIL) + **Nefarian** (Shadow Flame, Bellowing Roar, Veil of Shadow, Cleave, Tail Lash + the signature **Class Call** — a class-specific curse on a random raider via the new `unit_class` read with its matching taunt — Raise Drakonid at 20% and the low-hp yell at 5%; engages on spawn, the waypoint fly-in is an unsupported cosmetic) + **Lord Victor Nefarius** (the Nefarian intro — a 3-step gossip taunt → the "games begin" speech → he barriers himself [damage-immune], shadow-blinks raining Shadow Bolt/Fear/Volley/Silence/Shadow Command, and opens two random drakonid tunnels; the instance descends Nefarian and dismisses him when the drakonid fall) + **Grethok the Controller** (his pull starts the Razorgore egg event); **BRD** Gerstahn/Angerforge/Flamelash(+Burning Spirit)/Dagran/Moira; **Gnomeregan** **Mekgineer Thermaplugg** (Knock Away — single-target until 50%, then a room-wide blast — periodic Activate Bomb arming a random gnome-face panel, and the armed faces spewing Walking Bombs that trundle at him; players shut a face off with its wall button; the per-face arm timers + bomb spawning ride on the boss, telling `instance_gnomeregan` to light/darken each panel); **BRS** Wyrmthalak + **Gyth** (Rend Blackhand's chromatic drake — Corrosive Acid / Freeze / Flame Breath / Knock Away, Nefarius's 50% Chromatic Chaos buff via `map_select_guid`, and the 11% death-prevention → Summon Rend transition) + **Pyroguard Emberseer** (channels caged/immune, grows per `EVENT_EMBERSEER_GROW` notify, transforms at 20 stacks to engage with Fire Nova / Flame Buffet / Pyroblast — the incarcerator/rune freeing layer is a follow-up; Drakkisath remains); **AQ20** Kurinnaxx/Moam + **Buru the Gorger** (hard-locks onto one random player via the new `ScriptCtx::add_threat`, gathering speed as the chase runs; the raid lures him onto Buru Eggs whose death-detonation deals proximity damage + 15% of his health when he is near [notifying him to re-target] and hatches a Hatchling; below 20% he transforms and chases at full speed — `boss_buru` + `npc_buru_egg`) + **Ayamiss the Hunter** (airborne [fly-to-point hover] raining Poison Stinger / Stinger Spray, Paralyzing a raider [a Larva hunts them], seeding wall-teleporting Swarmers sent at the raid every 60s; lands to melee at 70% with Lash + Thrash, frenzies <20%) [+ the **Hive'Zara Larva** `HiveZaraLarvaAi` (`npc_hive_zara_larva` 15555 — the feeder sent at her paralyzed altar-victim: defends + holds its swing during the fight and Feeds on the target the instant it reaches melee; a plain melee mob otherwise)] + **Ossirian the Unscarred** (stands permanently under Supreme — a damage-done buff re-applied every 45s — that the raid strips by clicking the Ossirian Crystals blooming by the ring of trigger NPCs: a click applies a weakness that knocks Supreme off and restarts its clock; full kit of Cyclone / War Stomp / Curse of Tongues, the 10s chase Speedup [the new `set_creature_run_speed`], the two Sand Vortex tornadoes [Sand Storm] on aggro, and the random pre-pull intro; the crystal lifecycle is centralised on the boss — a trigger casts Summon Crystal [25192, a `SUMMON_OBJECT_WILD` dropping the GO at the trigger] and the crystal `go_ossirian_crystal` GO-use notifies him a weakness landed, collapsing the reference's trigger→weakness-spell→`SpellHit` relay) + the **Rajaxx Qiraji-army event** (`npc_general_andorov` — summoned with his guard on Kurinnaxx's death, he marches the parley waypoints, gossip-offers to lead the assault, advances to the battle line reciting his charge [the `DialogueHelper` as a paused step timer], then sets `TYPE_RAJAXX` IN_PROGRESS to loose the wave engine; Aura of Command/Bash/Strike, turns on Rajaxx if he closes, killer gloats if it is Rajaxx, vendor + 135 s withdrawal once the army falls — and the four `npc_kaldorei_elite` honour guard [Cleave + Mortal Strike] trailing him, immune until the march; **AQ20 Rajaxx is complete end to end**); **AQ40** Prophet Skeram (the first boss — one AI drives him and his two split images, told apart by having a summoner: at 75/50/25% he splits, the images take a fraction of his full pool [0.10/0.20/0.50 as he weakens] and blink with him onto three distinct platforms via the new creature-teleport, he mind-controls a player with True Fulfillment [the charm aura layers its secondary buff], Arcane Explodes when enough players crowd melee, and spams Earth Shock at a target out of reach; the image-teleport dance is centralised on the boss rather than the upstream Initialize-Images/Teleport-Image spell-script relay) + **Viscidus** (frost spells slow→freeze him [100/150/200 hits], then melee swings crack/shatter/explode him [50/100/150]; on shatter he splits into globs [5% of the pool each, capped at 20], turns invisible/inert while they crawl to the centre — survivors rejoin and heal him 5% each, every glob killed is 5% gone for good; death prevention holds him until he suicides when all globs die or he shatters below 10%; a passive entry-bound `GlobOfViscidusAi` crawls home + notifies via `on_movement_inform`→`notify`, killed globs return through `on_summon_died`, and the frost/melee counters ride the Frost-Weakness [25926] / Freeze [25937] aura procs) + the **Twin Emperors** (Vek'lor caster + Vek'nilash melee — a shared health pool [every hit on one mirrors proportionally onto the other via the new `damage_taken` hook, a lethal mirror brings the brother down too], mutual Heal Brother within 60 yd, Vek'lor's periodic place-swap [teleport + threat wipe + a re-engage pause on both via `teleport_creature` + `notify`], the per-twin ability kits + 15-min berserk, and Mutate Bug turning a qiraji bug hostile; they share a `TwinCommon` and find each other through the instance's `select_guid`; both damage AND heals mirror onto the brother via the `damage_taken`/`healed` hooks) + **Ouro** (the immobile sand worm — melees the adjacent, Boulders the kited, Sweep + Sand Blast [the latter wiping his threat on the struck target via `spell_hit_target`], burrows every 90 s or after 10 s with no reachable melee target into five Quake/Dream-Fog mounds that spew scarabs, re-emerges with Ground Rupture, enrages below 20% and stops burrowing; the burrow is an invisible/inert phase on the *same* creature — health carries across for free — sidestepping the reference's under-specified despawn→mound→trigger→resummon chain; `npc_ouro_spawner` seeds the fight, `npc_ouro_mound` roams + spews, scarabs are plain adds; the sandworm-base GO visual is a cosmetic defer) + **C'Thun phase 1** (the Eye of C'Thun — opens with three Eye Beams on its victim, then loops a ~50 s Eye-Beam sub-phase [green chain beam on random raiders] with a ~40 s Dark Glare sweep [stops targeting, rotates its facing, rakes the room], erupting Eye + Claw Tentacles under random raiders throughout; a reset-check wipes the fight if the chamber empties; killing it notifies the C'Thun body to wake; phase-1 tentacles are summoned adds driven by their DB templates; the swept-cone Dark Glare geometry is approximated — no rotating-cone hit test in the engine) + **C'Thun phase 2** (the body — dormant until the Eye falls, then rises armored behind its Carapace [wholly damage-immune via the new `damage_immune` engine gate], raining Eye/Giant-Claw/Giant-Eye Tentacles and swallowing raiders into the stomach [Digestive Acid + two Flesh Tentacles]; killing both Flesh Tentacles drops the Carapace for a 45 s Weakened window — the only time it is hurtable — then it re-armors and reseeds; `mob_giant_claw_tentacle` is an immobile rupture/tremor pillar that teleports onto a fresh raider when untanked; the swallow is driven from the body rather than a Mouth-Tentacle relay and the eject is timed rather than placed on the chamber's area triggers) — **this completes AQ40 (map 531): Skeram, Bug Trio, Sartura, Fankriss, Viscidus, Twin Emperors, Huhuran, Ouro, C'Thun all ported** (+ the **Anubisath Defender** trash `AnubisathDefenderAi` [`mob_anubisath_defender` 15277 — a randomised per-aggro loadout: one of the two damage reflects + Meteor xor Plague + Shadow Storm xor Thunderclap, Warrior/Swarmguard summons, and a 10%-health enrage-or-explode coin flip; standalone] + the **Anubisath Sentinel** ability-sharing pack `AnubisathSentinelAi` [`mob_anubisath_sentinel` 15264 — the leader (first to aggro) finds its four packmates via `creatures_near`, shuffles nine abilities, takes one + hands one to each (cast on self, sent at the leader's target via synchronous `notify` + `start_attack`); a dying sentinel shares its ability + a Heal Brethren with every living packmate (the SetAbility/`SPELL_TRANSFER_POWER`+SharePowers relay collapsed into a `notify` whose receiver branches on already-having-an-ability); sub-30% enrage; an evade respawns the fallen so the pack re-forms — **AQ40 trash done**]) + Huhuran/Sartura/Fankriss + the **Bug Trio** (Lord Kri/Vem/Princess Yauj — each guards a death-prevention consume: the `just_prevented_death` hook reports the lethal blow to `instance_temple_of_ahnqiraj`, which counts consumed siblings and full-heals every still-living bug via `MapEffect::NotifyCreature`/`on_notify`, dropping the death-prevention so the last bug is killable once two are down; Kri's poison-cloud, Vem's enrage, and Yauj's brood-summon-on-death fire from each AI's consume); **SM** Arcanist Doan/Herod + the **Cathedral duo Mograine & Whitemane** (death prevention holds Mograine at 1 HP; his killing blow feigns him [untargetable, lying dead, combat suppressed] and rouses Whitemane — dormant/unkillable until then — who runs to his body and fights, then at 50% Deep Sleeps the room, runs to him and casts Scarlet Resurrection; his `spell_hit` revives him at full via Lay on Hands and drops death prevention on both for the final phase; the pair find each other through the instance `select_guid` and drive each other via `notify` + cross-actor cast; the instance now stores both boss guids); **Shadowfang Keep** Archmage Arugal (full-caster combat — Void Bolt / Thundershock / Arugal's Curse + the spawn-ledge/upper-ledge/stairs shadow-ports; the Fenrus appear-event + Void Walker summons are instance-coupled, below the combat AI); **Razorfen Downs** npc_belnistrasz (the Extinguishing the Idol escort + the idol-room ritual — Idol Shutdown channel, timed Withered/Plaguemaw wave summons, the 3/2/1-min warnings, quest credit on completion, Fireball/Frost Nova if attacked); **Scholomance** Jandice Barov + **Darkmaster Gandling** (the headmaster — Arcane Missiles, self Shadow Shield, Curse, and his signature Shadow Portal flinging a random raider into one of the six boss rooms via the new `ShadowPortal` dummy `SpellScript` [17950 → a random room-teleport spell 17863/17939/17943/17944/17946/17948, each `TELEPORT_UNITS` + `SEND_EVENT` → the room event's dbscript summons Risen Guardians on the displaced player], wiping his threat on them; his Shadow Portal also seals the destination boss-room gate behind the displaced player until the summoned Risen Guardians die — or a wipe resets them — via `GandlingPortal` `EventScript`s on the six room events sealing/reopening the gate [`SetDoorOpen`] and the new `MapScript::on_creature_evade` hook) + the **Spectral Tutor** trash [`npc_spectral_tutor` — Mana Burn / Silence / a brief Image Projection self-heal during which it cannot be pulled off (the combat-script suspension stands in for the `EnterEvadeMode` override)]; **Stratholme** Maleki/Cannon Master Willey + **Dathrohan / Balnazzar** (the dreadlord masquerading as Grand Crusader Dathrohan: phase-1 paladin kit [Mind Blast + the Crusader strikes], then below 40% Balnazzar Transform restores him to full and `morph`s his entry to the dreadlord's true form — weapon put away — for the shadow kit [Shadow Shock, Psychic Scream, Sleep, Mind Control]; a wipe after the reveal restores the disguise; instance-independent, the entry-swap rode the existing `ScriptCtx::morph`) + **Baroness Anastari** (the banshee — Banshee Wail / Silence / self-Curse, and her signature **Possess**: she casts the `AURA_MOD_POSSESS` on a raider, which the existing charm subsystem turns against their allies [server-AI-driven], cloaks herself with Possess Invisibility, and a 1 s poll releases the puppet at <50% health / on death / when her threat empties; instance-independent, no new infra — the charm subsystem was already in place) + the **Ghostly Citizen** trash [mobs_spectral_ghostly_citizen — Incorporeal Defense, freed by Egan's Blaster into a Soul-Freed freeze then a Summoned Freed Soul, and answering player /emotes; needed only the new ScriptCtx::enter_evade verb] + the **Restless Soul** quest target [mob_restless_soul — Egan's Blaster from a quest-taker morphs it to a Freed Soul via ScriptCtx::morph (a full Creature::UpdateEntry — template/model/faction/stats reload, guid preserved), grants the tagger group credit, and despawns; no new infra]; **Maraudon** Noxxion; **Naxxramas** Patchwerk + Grand Widow Faerlina + Anub'Rekhan [+ his door-triggered five-line approach greeting via the NEW DialogueHelper — a reusable timed multi-step instance-dialogue state machine, now available for the SFK Fenrus / BRS Stadium / DM Dreadsteed cinematics] + Loatheb + Grobbulus + Noth the Plaguebringer + Maexxna + **Gluth** (Mortal Wound + Frenzy + Terrifying Roar + Berserk, the raid-wide Decimate flooring everyone — and his Zombie Chow — at 5% health, and the Zombie Chow [entry-bound passive add] that shamble in via `on_movement_inform`→`notify` and are devoured for a 5% heal if they reach him; new ScriptCtx `unit_max_health` + `players_within_guids` back Decimate) + **Instructor Razuvious** (his lines + the scoff when a possessed Understudy taunts him via SPELL_TAUNT, the triumphant shout when Disrupting Shout silences a player, and Hopeless on death; his rotation is the data-driven list) + **Sapphiron** (ground phase: Frost Aura/Cleave/Tail Sweep/Life Drain/Blizzard; air phase every 46 s while >10% — lifts off untouchable [death-prevention + Dragon Hover], encases five raiders in ice for frost immunity, then Frost Breath spares only the encased, and lands; berserk at 15 min; abilities AI-driven, the ice-block shelter modelled as the encased players' frost immunity) (boss core + the **Web Wrap pull-to-wall** — Maexxna seeds three non-tank raiders, each message spell target-38-resolves to a wall anchor that reels them in via the distance-banded pull [28618-28621, effect 124 + the wrap stun]; the freeable `npc_web_wrap` is summoned on the pulled player and frees them when killed [`ClearWebWrap`]. **Maexxna is fully ported**) + **Thaddius + Stalagg + Feugen** (the construct-wing finale's encounter spine — the two tesla-coil adds share an `AddCommon` and run on death prevention: a killing blow clamps to 1 HP and fires `just_prevented_death`, where the add feigns death [1 HP, unselectable, immune, lying, AI suspended] and notifies its twin; the 10s revive check stands it back up unless the twin is also down, in which case the 14s tesla overload notifies the dormant Thaddius to wake [`EVENT_THADDIUS_ACTIVATE`]; pulling one drags in the twin, each carries Warstomp + its signature [Stalagg's Power Surge, Feugen's Static Field]. Thaddius starts dormant [stun aura + unselectable + immune, AI suspended], activates on the twins' notify, hurls Chain/Ball Lightning + berserks at 6 min, and clears both twins + opens the bridge on death; a wipe routes through the instance's `TYPE_THADDIUS` FAIL arm to stand the feigning twins fresh. His **Polarity Shift charge subsystem** is ported too — on a 30s timer he casts Polarity Shift [the `PolarityShift` `SpellScript` recharges each struck raider with a fresh Positive/Negative Charge], and each charge [28059/28084] is a periodic-trigger aura whose `ThaddiusCharge` `AuraScript` re-stacks its damage buff to the same-charge crowd within 13 yd and pulses its charge damage [a friendly-area pulse the `ThaddiusChargeDamage` `check_target` narrows to opposite-charge holders] — so matching charges cluster and opposite charges spread, riding the new friendly-AoE gather + target-filter hooks. The **Magnetic Pull tank-swap** is ported too — Stalagg drives a synchronized 20s swap, yanking its tank across to Feugen and notifying Feugen to yank its tank back [each add reads its own victim and fires the 28337 pull-towards; the 28338/28339 A/B spell-list+script-target relay is collapsed into the AI]. **Thaddius is fully ported** — all three actors, the activation gate, Polarity Shift, and the tank-swap) + the **Four Horsemen** (Lady Blaumeux, Highlord Mograine, Thane Korthazz, Sir Zeliek — the four share `HorsemanAi`; each periodically Marks every raider near it, the `HorsemenMark` aura stacking and escalating its damage by the holder's stack [1→0/2→250/3→1000/4→3000/then 1000·stack via the new `ScriptCtx::aura_stack_count`], so the raid rotates corners to keep any Mark low; each runs its signature [Void Zone / Righteous Fire / Meteor / Holy Wrath], Shield Wall once at 50% and 20%, a flavour taunt, and a 20-min enrage; on death it leaves its Spirit and reports DONE — the instance's kill-counter opens the wing door only on the fourth) + **Gothik the Harvester** (the AI phase spine — the four-line intro, the balcony phase [damage-immune via `SPELL_IMMUNE_ALL` + the damage gate] planting the three wave-summon periodics [trainee 4s / death knight 49s / mounted knight 104s, each a self-periodic the engine ticks into summons], then at 4m34s the teleport to ground, dropping immunity and ferrying between the living/spectral sides every 20s flinging Shadow Bolt, and after four teleports or <30% setting the instance `SPECIAL` to throw open the central combat gate; evade fires Reset Gothik Event to stop the summons. The **adds' side-aware targeting** is ported too — each summoned wave add engages a raider on its own side of the central gate via the Y-line geometry [gate Y=-3360.78], and once the gate opens (`SPECIAL`) engages whoever is nearest, driven from `on_summoned`. The **spectral-transfer relay** is ported too — a slain living add's `on_summon_died` casts To-Anchor-1, and the `GothikRelay` `SpellScript` hops the chain [To Anchor 1 → To Anchor 2 → Choose Skull → Anchor to Skull → spectral summon] across the gate, each To-Anchor step resolving its anchor spawn via the new target-38 `spell_script_target` resolution. **Gothik is fully ported**) + **Kel'Thuzad** (the frostwyrm wing's final boss — phase 1 a one-second channel tick advancing the wave-summon schedule [Soldiers/Abominations/Soul Weavers via the accelerating summon periodics `KT_SCHEDULE_A/B/C`, each type's periodic swapped to its scheduled rate as the gauntlet ramps], unattackable until 5m25s; phase 2 drops immunity and rotates Frostbolt / Frost Bolt Nova / Mana Detonation / Shadow Fissure / Frost Blast [the `FrostBlast` `AuraScript` dealing 26% max-health per tick] / Chains of Kel'Thuzad [the `ChainsKelThuzad` `SpellScript` charming up to four random raiders unless it would catch the whole raid]; phase 3 below 40% begs the Lich King and summons the Guardians of Icecrown via the periodic, stopping after 55s. The channel phase is a 1s tick rather than the channel-visual self-hit; the alcove-trigger spawn placement + the Guardian shackle sub-mechanic sit below the script layer) + **Heigan the Unclean** (the AI dance spine — the 90s ground phase [Decrepit Fever / Mana Burn / taunts / slow 10s eruption cadence] alternating with the 45s platform phase [teleports up, channels Plague Cloud, melee/movement off, fast 3s cadence]; the eruption sweep cycles the four floor quadrants in the back-and-forth pattern [0,1,2,3,2,1] via the faithful `PlagueWaveController` `AuraScript` planted on the plague-wave trigger [riding `ScriptCtx::aura_tick_count`]; each quadrant spell's effect-86 `SPELL_EFFECT_ACTIVATE_OBJECT` lights its Plague Fissure traps [resolved via the new `spell_script_target` loader] and the ones carrying Eruption [29371] scorch raiders who miss the safety dance; the instance seals his entrance on the pull and reopens it on win/wipe. **Heigan is fully ported**). **Naxxramas [533] is FULLY PORTED — all 15 bosses + the instance backbone + every mechanic (eruption GO-traps, charges, marks, mind-control, the spectral relay)** (+ the wing trash adds: Diseased/Rotting Maggots, Living Poison blobs, Guardian of Icecrown, and the **Stoneskin Gargoyle** `StoneskinGargoyleAi` [`npc_stoneskin_gargoyle` 16168 — an idle-movement gargoyle holds stone form (uninteractible + immune to players) until a non-feigning player closes within 17yd, re-stoning on reaching home; then Acid Volley (all but the upper-ledge patroller) + a Stoneskin/noise whenever below 30% without one; the coord-leash]) (+ the **Guardian of Icecrown** add `IcecrownGuardianAi` [`npc_icecrown_guardian` 16441 — Kel'Thuzad's phase-3 undead: a passive-buffed melee add that recasts Blood Tap whenever it switches tank or lands a kill, and sheds Blood Tap + despawns on a wipe]) (+ the **Diseased/Rotting Maggots** `DiseasedMaggotAi` [`npc_diseased_maggot` 16056/16057 — Heigan-room melee adds that force-evade when within 45yd of the room-centre World Trigger, keeping them off the eruption floor]) (+ the **Living Poison** `LivingPoisonAi` [`npc_living_poison` 16027 — Grobbulus's passive proximity-bomb blobs: never melee or chase, self-destruct (Explode) when any unit comes within ~4yd])); **Zul'Gurub** High Priest Venoxis + High Priestess Mar'li + Renataki + High Priestess Jeklik + Hakkar (the first bosses running on the ADR 0009 spell-list engine — list-driven rotations + their special mechanics on top; the ZG priests phase-swap their lists via `set_spell_list`; Renataki vanishes via the scripted combat-suspend toggles + his stealth-aura duration and fans Thousand Blades to nine players; Hakkar's Power stacks scale his HP/damage per living priest via the aura-stacking subsystem — `instance_zulgurub` sheds a stack on each priest's death through the new `MapEffect::CreatureCastSpell`, with Blood Siphon + Hakkar Power Down as `SpellScript`s; his Aspect-of-priest list casts await the `combat_condition` selector; **High Priest Thekal + Zealot Lor'Khan + Zealot Zath** are the feign-death/resurrect trio — death prevention clamps each to 1 HP, the new `just_prevented_death` hook stages the feign [untargetable + dead stand-state + Pacify Self + combat suspended + slot → SPECIAL + a 10s resurrect timer], a feigned member revives to full unless all three are SPECIAL at once, in which case the adds stay down and Thekal assumes Tiger form after a 5s visual and enrages below 11%; the upstream `ThekalResurrect` `SpellScript` is inlined into each AI's resurrect timer, and Thekal's death despawns both Zealots via the instance); **Bloodlord Mandokir + Ohgan** — his event starts when a Vilebranch Speaker dies [a DB `EventAI` row sets `TYPE_OHGAN == SPECIAL`], the instance walks him downstairs [`MapEffect::CreatureMoveToPoint`] where he drops `UNIT_FLAG_IMMUNE_TO_PLAYER` and pulls the raid; on aggro he rings the arena with 19 Chained Spirits [which resurrect his/Ohgan's victims via `SPELL_EFFECT_RESURRECT`], unmounts, and summons Ohgan [whose death enrages him]; Threatening Gaze pings him through the `AuraScript`→`notify` bridge to watch + punish a threat gain [Summon Player out-of-LOS + Charge], every third kill levels him up with Jin'do's cheer, his rotation is the data-driven spell list, and Ohgan sunders on a timer); **High Priestess Arlokk + the Zulian Prowlers** — gong-summoned (the goober event's dbscript) with her chamber's forcefield sealed while engaged; she plants the prowler-summon aura on a random left/right panther trigger [the instance hands her the guid via `map_select_guid`], toggles troll⟷panther form every 30/120s, taunts her Mark target, and vanishes periodically [Vanish Teleport + Super Invis, combat suspended, fresh victim after 10s, back after 50s — the `ArlokkVanish` `SpellScript` inlined], despawning on a wipe [she is a summon, re-arming the gong] and opening the forcefield + shedding a Power stack on death. **This completes Zul'Gurub: all 8 bosses + Hakkar + the full instance.** (+ trash adds: the **Gurubashi Bat Rider** `BatRiderAi` and the **Soulflayer** `SoulflayerAi` [`npc_soulflayer` 11359 — a loadout rolled on spawn: Fear xor Knockdown, Enrage/Frenzy/Thrash; Soul Tap on a random foe, Lightning Breath + the CC on its tank, the buff fired sub-30%]) (+ the **Gurubashi Bat Rider** add `BatRiderAi` [`npc_gurubashi_bat_rider` 14750 — Thrash on spawn, a Demoralizing Shout + becoming targetable when pulled normally, and a sub-40%-health Unstable Concoction self-detonate; a Jeklik-summoned rider stays passive and only drops its Liquid Fire]) New engine hooks built for these: `CreatureScript::spell_hit_target`/`on_spell_cast`/`on_evade`/`just_prevented_death` (`UnitAI::JustPreventedDeath`, fired when death prevention clamps a killing blow to 1 HP — drives the Thekal feign-death trio), `AuraScript::on_apply`/`on_remove`/`on_periodic_trigger`, the scripted combat-suspend toggles (`set_combat_script`/`set_melee_enabled`/`set_combat_movement` — `SetCombatScriptStatus`/`SetMeleeEnabled`/`SetCombatMovement`), the `spell_effects_in_flight` re-entry guard (`m_IsTriggeredSpell`), the `MapScript::on_creature_create` guid hook (so an instance can remember actor guids — `InstanceData::OnCreatureCreate`), the `MapScript::on_area_trigger` hook (a `pAreaTrigger` script firing into the instance — Hakkar's ZG intro yells), the `MapEffect::CreatureCastSpell` instance effect (a stored creature casts a spell, alive-guarded — `instance_zulgurub::RemoveHakkarPowerStack`), the `MapEffect::CreatureMoveToPoint` instance effect (walk a stored creature to a point + movement-inform — Mandokir's descent), the `MapScript::on_notify` hook + `MapEffect::NotifyCreature { target, sender, event }` instance effect (the instance pings a stored creature with an event id — the Bug Trio's consume/full-heal coordination), **creature teleport** (`EffectTeleportUnits` now relocates a *creature* target to its `spell_target_position`, not just players — Skeram's platform blinks via `creature_near_teleport`) and the ScriptCtx `set_creature_max_health`/`set_creature_health` (foreign vitals rescale — Skeram's images take a fraction of his pool), `map_player_count`, and `players_within` (the melee-crowd count behind Arcane Explosion), **`AuraScript::on_proc` now carries a `ProcInfo`** (trigger spell + school mask + melee-swing flag) so a scripted aura can gate on the triggering hit — Viscidus's frost-only / melee-only hit counters, matching the reference's `procData.spell->GetSchoolMask()` / `attType` reads, **`CreatureScript::damage_taken`/`healed`** (fire after a creature takes a confirmed hit / is healed, before death resolves — the Twin Emperors' shared-pool damage+heal mirror; gated on an already-instantiated script so unscripted creatures pay nothing), the ScriptCtx `teleport_creature` (a foreign near-teleport — the Twins' place-swap), the **`damage_immune`** gate + `ScriptCtx::set_damage_immune` (a creature wholly immune to damage, checked atop `apply_damage` — C'Thun's Carapace) and `ScriptCtx::teleport_player` (relocate a player on the map — C'Thun's stomach swallow/eject), `AuraScript::on_apply`/`on_remove` now exposing the aura's caster (Threatening Gaze pinging Mandokir), the `MapEffect::SetDoorOpen` (force a door open/closed and hold it — Arlokk's forcefield) and `MapEffect::RespawnGameObject` (re-arm a single-use object on wipe — Arlokk's gong) instance effects, `MapScript::select_guid` + `ScriptCtx::map_select_guid` (the guid-typed instance→boss query — Arlokk's panther triggers), the plural `MapScript::select_guids` + `ScriptCtx::map_select_guids` (a stored guid *collection* — Ossirian's crystal-trigger ring; upstream `GetCreatureGuidVectorFromStorage`), the `MapEffect::SetSpawnGroupInCombat { group_id }` instance effect (wake every live member of a DB spawn group — matched via `SpawnGroupStore::creature_group` — and throw it at the raid with `set_in_combat_with_zone`; the AQ20 Rajaxx army-wave march, upstream `instance->GetCreatures(stringId)` → `SetInCombatWithZone`/`AttackClosestEnemy`) and `ScriptCtx::set_creature_run_speed` (a script-forced creature run-speed rate consulted in `run_speed_rate` and broadcast via the existing spline path — Ossirian's Speedup; upstream `Creature::UpdateSpeed(MOVE_RUN, false, rate)`), `MapScript::on_creature_create` now carrying the spawn position (left/right panther split), and ScriptCtx `unmount`/`set_in_combat_with_zone`/`threat_of`/`within_los`/`script_text_by_entry`/`creature_remove_aura`, plus `set_invisible`/`call_for_help`/`creature_health_pct`/`random_non_mana_attacker`/`random_player_attacker`/`player_attackers_of`/`creature_cast_triggered`/`modify_threat_pct`/`reset_threat`/`set_spell_list`/`threat_list_ordered`/`unit_health`/`can_reach_melee`, the **`SpellScript::check_target`** per-candidate veto (run over a multi-target cast's gathered targets before any hit roll — `SpellScript::OnCheckTarget`; Thaddius's charge damage sparing same-charge raiders) and the **friendly-AoE target gather** (`spell_area_targets` now handles `TARGET_ENUM_UNITS_FRIEND_AOE_AT_SRC_LOC` (30) — a friendly-unit area around the caster, so a raider-cast charge pulse reaches fellow raiders). The **`SPELL_EFFECT_ACTIVATE_OBJECT` (86)** handler resolves a cast's `spell_script_target` gameobjects near the caster, sets them active, and fires any `TRAP` among them (its `data3` spell as area damage) — Heigan's quadrant eruptions; and **`spell_script_target` is now loaded** into `SpellStore` (`script_targets(spell)`). **`TARGET_UNIT_SCRIPT_NEAR_CASTER` (38)** now resolves a cast to the nearest `spell_script_target` creature near the caster (kind 1 by entry / kind 3 by spawn guid) — Gothik's anchor relay. **Missing — owners**: the remaining bosses are blocked on bigger infra, NOT on porting effort. The **creature SpellList engine** (ADR 0009) is now **built** (`crates/world-core::spell_list` + `MapTask::tick_spell_lists`): the loader, the per-creature runner (initial/repeat cooldowns + the 1200 ms turn), the support/ranged-chance roll, the probability/priority blocking selection, and target resolution for the hardcoded none/self/current/current-not-alone, random-attack, and support (lowest-hp friendly) selectors — so the `SetSpellList`-driven rotations (Naxxramas, Zul'Gurub, most of AQ40, Patchwerk-era) now **fire from data**. Their *special mechanics* (phases, the phased `set_spell_list` swaps, dances/polarity/etc.) still need their `boss_*.cpp` ported on top, and the engine still owes the dispellable-friendly / missing-buff / conditional-friendly / non-random-attack target selectors, the `combat_condition` gate, and the relay `script_id` (later ADR 0009 slices). **Deadmines** **Mr. Smite** (the three-weapon-phase first mate — sword until 66%, when a Smite Stomp staggers the party and he dashes to his arms chest to dual-wield axes [+ Thrash], then below 33% another Stomp and a dash back for the two-handed hammer [+ Smite Hammer] and Smite Slam; the swaps ride `set_virtual_item` with each weapon's display + info words, the dash suspends his combat AI and walks him to the hardcoded chest spot, instance-independent). **The raid/dungeon boss layer is nearly complete**, but the earlier filename-stem survey gave false negatives: **Zum'rah** (ZulFarrak — the neutral-until-9yd shadow priest: turns hostile [faction swap + drops IMMUNE_TO_PLAYER] on sight, then Shadow Bolt / Shadow Bolt Volley / Ward of Zumrah / Healing Wave; his raise-the-dead summon is a data-block, GO_SHALLOW_GRAVE 128403 unspawned) plus **Archaedas** (Uldaman — the stone titan watcher stands frozen + `UNINTERACTIBLE` until a player activates the Altar of Archaedas [the independent `event_spell_altar_boss_aggro` `SEND_EVENT` 2268 → `EventAltarArchaedas`, which hands him the activator and arms his slot to `SPECIAL`], whereupon his own AI breaks free over three beats [awaken visual → breaks-free emote → drop the freeze + charge the starter] and through the fight rouses his stoned vault guard — Earthen Guardians at 66%, Vault Warders at 33%, a trickle of wardens until none remain — with Ground Tremor throughout; the roused statues shed `SPELL_STONED` and join him via the awaken-spell scripts [`AwakenVaultWarder` 10258 / `AwakenEarthenArchaedas` 10252+10259]; built on the new `TARGET_ENUM_UNITS_SCRIPT_AOE_AT_SRC_LOC` (7) resolution that gathers a cast's `spell_script_target` creatures near the caster irrespective of faction. The Altar of the Keepers' entity-blind keeper-awaken `Update` stays deferred [`MapScript::update` has no live-entity access] and is independent of Archaedas — the doors already open on keeper death) — **every ScriptDevAI creature boss is now ported** (Plugger Spazzring — the Grim Guzzler barkeep with the ale-theft/pickpocket aggro and the death-riot — was the last). A 2026-06-18 scriptname re-survey closed the last functional gaps: the **Sapphiron birth** [`go_sapphiron_birth` GO-use → `TYPE_SAPPHIRON` SPECIAL → the instance's 22 s hatch timer summons him at his pit — he was AI-ported but had no spawn path], the **Shadowforge Brazier** [`go_shadowforge_brazier` → toggles `TYPE_LYCEUM`, the BRD Iron-Hall opener that already reacted to DONE], and the **Snufflenose Gopher** [`npc_snufflenose_gopher` + `SnufflenoseCommand` 8283 — the guardian pet walks to the nearest still-buried Blueleaf Tuber and ungates it for looting; new `ScriptCtx::nearest_gameobject_with_flag`]. What remains is the cosmetic non-boss tail (Dire Maul's ogre-suit disguise + Dreadsteed glow) and the engine gaps: `JustReachedHome`/evade + combat-state MapScript hooks, GO loot-state, gossip/event coupling for Majordomo. **`go_suppression`** (BWL Suppression Devices) is now **ported** (19dda3c) by mirroring VMaNGOS, which models a GameObject as a first-class spell caster: `world::spell_area_targets` resolves a GameObject caster's `gameobject_template.faction` (instead of bailing), so a trap GO gathers its enemy-AoE targets, and the BWL instance pulses each corridor device's trap aura (22247) every 5 s via `GameObjectCastSpell` while Broodlord (`TYPE_LASHLAYER`) lives. The player-disarmable trap loot-state (rearm clock) is a later GO-trap-loot refinement) |
| Guild charters / petitions | `crates/world-core::petition`, `::world` | `game/Entities/PetitionsHandler.cpp` | `2137d99` | ported (migration 0027; buy/sign/offer/decline/rename/turn-in → guild) |
| PvP honor | `crates/world-core::honor`, `::world`, `::update` | `game/Tools/Formulas.h` (`MaNGOS::Honor`), `Entities/Player.cpp` honor methods | `2137d99` | ported (the 19-rank ladder + the kill/dishonor/rank formulas; HonorState.award + add_honor_cp + SMSG_PVP_CREDIT + the full honor UI fields [today/yesterday/this-week/last-week/lifetime/rank/bar]; acquisition via the PvP-kill hook [RewardHonor], the OutdoorPvP objectives [SI 199, EP 189], and racial-leader [398] / civilian-dishonor creature honor; persistence of the aggregates [migration 0035] + the dated character_honor_cp log [migration 0036]; the weekly server-wide CP→RP→rank maintenance [GenerateScores/RpEarning/RpDecay batch + online refresh + restart-safe Thursday schedule]. KNOWN ACCEPTED divergence: the diminishing-returns repeat-kill `total_kills` is an in-memory per-map counter, not upstream's dated-log CalculateTotalKills — relog/restart/map-transfer resets the kill falloff. Deliberately not closed [marginal anti-farm edge; full fix needs an async restructure of the sync kill path]) |
| Accounts (account management) | `bin/realmd::admin`, `crates/auth`, `bin/vanilla-world::server` | `game/Accounts/AccountMgr.*` | `2137d99` | partial (account CRUD via the gRPC admin control plane — `CreateAccount`/`DeleteAccount`/`ChangePassword` with a freshly generated SRP6 salt+verifier; `CheckPassword`/`CalculateShaPassHash` handled by `wow_srp`; `GetSecurity`/`GetFlags`/`GetId`/`GetName`/`GetCharactersCount` wired into the session + char-create gates. `ChangeUsername` + `normalizeString` edge cases minor) |
| Charmed-player AI | `crates/world-core::world` | `game/AI/PlayerAI/{PlayerAI,CharmAI}.*` | `2137d99` | partial (the per-class `CharmAI` constructor seeding `PlayerAI::ExecuteSpells` — a charmed player casts its class spells at the controller's target, using its highest learned rank. The autonomous charmed-player driver [`JustGotCharmed`, `RequestFollow`, `AttackClosestEnemy`, `EnterEvadeMode`] lives in the unmerged `m7/pet-charm` worktree) |
| Reputation | `crates/world-core::{world,session,entities,conditions}`, `crates/wire`, `crates/dbc` | `game/Reputation/ReputationMgr.*`, `game/Spells/SpellAuras.cpp` (`HandleForceReaction`), `game/Entities/CharacterHandler.cpp` (`HandleSetFaction*Opcode`) | `2137d99` | ported (faction standing fully wired: `ModifyReputation`+`SendState`, `SetOneFactionReputation` clamped to `[Reputation_Bottom, Reputation_Cap]`, `ReputationToRank`/`GetBaseReputation`/`GetBaseRank`, `SaveToDB` flags column + `LoadFromDB`, `SendInitialReputations` on login, on-kill + quest + BG + taxi-discount gains. **Flag set completed 2026-06-20**: the full `FactionFlags` set (`VISIBLE`/`AT_WAR`/`HIDDEN`/`INVISIBLE_FORCED`/`PEACE_FORCED`/`INACTIVE`); `SetVisible`+`SendVisible` (`SMSG_SET_FACTION_VISIBLE`) fires on first standing change; the two-tier `SetAtWar` (peace-forced lock + invisible/hidden guard) drives both the auto-toggle and the manual `CMSG_SET_FACTION_ATWAR`; `SetInactive` drives `CMSG_SET_FACTION_INACTIVE`. Both client opcodes are parsed in `crates/wire` (`FactionToggle`) because the typed crate models their `u32` list index as a `u16` `Faction` enum — wrong size and value space. **Forced reactions**: `SPELL_AURA_FORCE_REACTION` (139) → `ApplyForceReaction`/`SendForceReactions` (`SMSG_SET_FORCED_REACTIONS`) + the `GetForcedRankIfAny` short-circuit in `creature_hostile_to_player` + the `StopAttackFaction` tail (the 16 classic disguise spells: Scarlet/ogre/dragonkin illusions, etc.)) |
| Maintenance tooling (PlayerDump, DB cleaner) | — | `game/Tools/PlayerDump.*`, `game/Tools/CharacterDatabaseCleaner.*` | — | deferred (named; surfaced by /parity-coverage 2026-06-20 — GM/DB maintenance, not gameplay: `.pdump write`/`.pdump load` character serialization and the orphaned-`character_*`-row startup sweep. Candidates for the gRPC admin control plane / a `bin/dbtool` maintenance subcommand) |
| Mod layer (was LuaEngine) | `crates/wasm-host`, `wit/` (future); design `docs/design/plugins.md` (ADR 0007) | `game/LuaEngine/*` | — | n/a (reimagined as WASM) |
| SOAP / RA | — | `mangosd/MaNGOSsoap.*`, `RASocket.*` | — | n/a (omitted) |
| CI / golden-capture automation | `crates/golden` (harness only) | — | — | n/a for now (user decision 2026-06-10: local gates only, no CI) |
| PlayerBots (server-side bots) | `crates/{playerbot-world,playerbot,playerbot-host}`, `world-core::bot_host`, `bin/vanilla-world` (the default-on `playerbots` feature); `realm.account.kind` (migration `0003`) | `<upstream>/src/modules/PlayerBots` | **unbaselined** | partial — the native AI and host are structurally refactored from the oracle, so ongoing PlayerBots syncs require manual re-threading. Re-establish the parity baseline before advancing this row. |
| AHBot (standalone server-side auction populator) | `crates/playerbot/src/random_mgr/ahbot/`, the `RandomMgrWorld` AHbot seam (`playerbot-world` + `playerbot-host`), `world-core::auction::insert_system_post`, migration `characters/0069`, `[playerbots.ahbot]` config | `<upstream>/src/modules/PlayerBots/ahbot/` (`AhBot`/`Category`/`ItemBag`/`PricingStrategy`/`AhBotConfig`) | (manual) | **v1 done** — populates the AH and bids on player listings with no bots online; class-level categories + faithful `PricingStrategy` + sell-to-caps/bid-on-cheap, flat available-money, no history tables. Off by default. v2 (deferred): `ai_playerbot_ahbot_{history,price,category}` tables → dynamic supply/demand multipliers + history-derived money + buy/sell-interval throttles + negotiation mail + per-profession `TradeSkill` categories + immediate buyout settlement + `/ahbot` admin commands. Reverses the former "do-not-port" mark. |

### Partial-port notes

All "Synced-to `2137d99`" rows were ported from the baseline checkout; none have carried later
upstream commits yet. Status as of 2026-06-10 (the plan-M4 audit):

- **Movement generators — `PATH_MOTION_TYPE` and `MoveFall` (2026-08-06)**: the two movement
  generators that had no port at all are now carried.
  `FixedPathMovementGenerator` (`MotionGenerators/PathMovementGenerator.{h,cpp}`) lands as
  `motion::motion_master::FixedPathGenerator` with both of its arms — the CYCLIC one (the whole
  `creature_movement` path flown as a single `Cyclic | Enter_Cycle` Catmull-Rom spline) and the
  delay-split one upstream falls back to when any node carries a `waittime`. That required the last
  untranslated parts of `Movement/spline.cpp` (`init_cyclic_spline` + `InitCatmullRom`'s cyclic
  padding → `motion::spline::Spline::init_cyclic`), of `Movement/MoveSpline.cpp` (the cyclic
  `time_passed % Duration()` wrap and the `enter_cycle` first-vertex erase →
  `motion::move_spline::MoveSpline::init_cyclic`/`update`), and of `Movement/packet_builder.cpp`
  (`WriteCatmullRomCyclicPath` → `wire::monster_move_flying_cyclic_body`). `FallMovementGenerator` +
  `MotionMaster::MoveFall` land as `FallGenerator` + `world::motion_state::move_fall`, over a full
  port of `Movement/util.cpp`'s `computeFallTime`/`computeFallElevation` (`motion::util`) — the drop
  is timed by the gravity curve, not by distance over velocity. `Movement/util.cpp`'s flag-name
  tables and `MoveSpline::ToString` are debug-only and deliberately not carried; `SplineBase`'s
  Bezier3 mode still has no producer (`init_spline` only selects Linear or Catmullrom), and
  `PointTOLMovementGenerator` and `MovementGenerator::IsActive` still have no call site anywhere in
  the upstream tree. One upstream defect found and NOT ported: `UPSTREAM_BUGS.md` U14.
  **Known partial**: per-node `MovementInform` on the *cyclic* arm. Upstream's
  `AbstractPathMovementGenerator::Update` walks `m_pathIndex` up to `movespline->currentPathIdx()`
  each tick and informs on every node the client-side loop crossed; the port only surfaces arrivals
  on the delay-split arm. Measured inert against classic-db `88add820`: all 7 `PATH_MOTION_TYPE`
  spawns carrying a `creature_movement.scriptid` also carry a `waittime` (delay-split arm), the
  other 31 spawns have no `scriptid`, and none of the 8 templates has a `scriptname` or a
  movement-inform EventAI row. Closing it needs a segment-crossing queue on `MoveSpline` (the port's
  arrival channel surfaces one node per tick, and a slow-tick lap can cross several).

- **DBC stores**: loaded via gtker `wow_dbc` — Map, ChrRaces, ChrClasses, Faction,
  FactionTemplate, CharStartOutfit, SkillLine, SkillRaceClassInfo, SpellCastTimes, SpellRange,
  SpellDuration. **`wow_dbc` 0.3.0's vanilla `Spell.dbc` struct is misaligned (unusable)** — spell
  data comes from `vanilla.spell_template` instead (`world-core::spells::SpellStore`). Remaining
  DBC tables load when their consumers arrive.
- **Entities**: Player/Creature/Item are live for everything the starter zones exercise (vitals,
  stats, outfit, skills, spells, money, XP, home bind, stand state; creature combat stats, loot
  ids, ranks). Creature addons (`creature_addon`/`creature_template_addon`, per-spawn over
  per-entry) apply mounts, stand states, sheath, looping emotes, and self-cast auras on every
  (re)spawn (`Creature::LoadCreatureAddon`); `creature_equip_template` renders virtual weapons
  through `item_template` (`Creature::SetVirtualItem` — slots 1–2 and the sheath bytes ride the
  raw lane past the typed builder). Addon `moveflags` are not applied (the reference ignores
  them too). GameObjects entirely absent. Corpses (`PlayerCorpse`) are in-memory snapshots —
  not persisted across restart, no bones decay, dead players not movement-rooted.
- **Inventory**: built-in bag (255) fully managed — swap/equip/unequip/auto-store/destroy/merge,
  CanUseItem checks (class/race/level/proficiency), two-hander rule, visible-item + weapon-stat
  refresh, transactional placement persistence. **Equipped bags** (slots 19–22) are fully usable
  (2026-06-17): manual drag-drop, `CMSG_SPLIT_ITEM` stack-splitting (`split_item` — new stack or
  same-entry merge, bag-aware placement via `placement_allowed`), and auto-store into bags for
  loot/vendor-buy/trade/buyback (the backpack-only trade + buyback paths now use the bag-aware
  `first_free_slot`). Covered by the `split_item_into_an_equipped_bag` e2e.
- **Spells / auras** (2026-06-11, M4.i — see `M4I_AUDIT.md` for the row-by-row ledger): cast
  pipeline (validate/price/GCD/cast bar/instant; per-spell + category cooldowns with item
  overrides; the reference's `SMSG_CAST_RESULT` ok/fail forms — the typed crate's encoding is
  inverted, ours is hand-serialized). Every effect and aura kind the level-≤12 ability set
  exercises is implemented, no-op'd with a recorded reason, or deferred to a named task: on-hit
  proc engine (`procflags`/`procchance`/`proccharges`, kind 42 + the seals' dummy-aura arm,
  Judgement 20271), absorb pools + damage shields, school immunity, crowd control
  (stun/root/fear/confuse + transform), dispels, recursive/periodic triggers, Charge spline,
  temporary weapon enchants (slot fields + countdown + damage rider, persisted), create-item,
  interrupt-cast, stat/speed/haste/threat/regen modifier kinds. **Missing — every item has a
  planned owner**: channeled casts + cast pushback (task #49 M4.o), spell hit/resist rolls +
  `spell_proc_event` procEx gates (task #50 M4.p), talents/spellmods (task #51 M4.q), area
  auras beyond self with the groups subsystem (M7 stage of the approved plan).
- **Maps / grids / visibility**: 1024² grid, per-player visible-set diffing (players, creatures,
  corpses). No GOs, no instances/transports, no LoS (vmaps not started).
- **Movement** (2026-06-10): player relay + teleport ack; creature wander, cyclic waypoint
  splines, chase. With `data/nav` present (ADR 0005, `bin/extractor nav` via namigator): chase
  legs follow the navigation mesh's corners instead of straight lines, wander targets come from
  `find_random_point_around_circle` (no clipping into rocks), and the same geometry answers
  line of sight — aggro cannot pull through walls/floors (`CanAttackOnSight` LoS) and casts
  fail with `SPELL_FAILED_LINE_OF_SIGHT` (`Spell::CheckCast`). Missing nav data degrades to the
  old straight legs and fail-open sight. **Missing**: movement validation/anticheat, swim/fly
  flags, creature LoS on its own casts, transports.
- **Charm/possess mover split (2026-08-05, upstream `3b08b4d55`)**: a client can now drive a unit
  that is not its own player. `MapCommand::Move` carries the *controlling* player (a 1.12
  `CMSG_MOVE_*` body has no guid at all, so the mover is server knowledge) and the map resolves it
  through `client_mover` — upstream's `Player::GetMover`, which follows a possess and not a plain
  charm (`Unit::IsClientControlled`). A player mover runs the whole `plMover` pipeline; a possessed
  creature takes `HandleMoverRelocation`'s `else // creature charmed` arm, relocation and relay only.
  `MapState::relay_mover_movement` is `Unit::SendMessageToAllWhoSeeMeMove`: everyone who sees the
  mover except the controller, plus the mover's own session when it is a player other than the
  controller (a mind-controlled player is the one observer its own see-me set can never contain).
- **One shared movement audience + the possess camera (2026-08-06, upstream `ead2f062b`)** — closes
  the two follow-ups the mover split left. `world::move_audience::who_see_me_move` is now the single
  statement of `Unit::SendMessageToAllWhoSeeMeMove`'s three clauses (everyone who sees the unit,
  minus the named `moverOwner`, plus the unit itself when it is a Player and not that owner), and
  every one of the twelve broadcast `SMSG_MONSTER_MOVE` emitters plus `relay_mover_movement` routes
  through it. The server-driven emitters pass an empty `moverOwner`, matching
  `MoveSplineInit::Launch`/`Stop`, so a server-splined PLAYER is handed its own leg — three sites
  (`stop_creature_movement`, the wander leg, the formation-follower leg) previously used an
  "everyone near me except me" audience that dropped exactly that client, so a feared, confused or
  mind-controlled body kept running its last leg on its own screen. The only emitter deliberately
  left out is `resend_bot_move_leg`, a directed per-observer create-time resync rather than a
  `SendMessageToAllWhoSeeMeMove` broadcast. `Camera::SetView` is now wired to possession:
  `take_charm_of`'s possess branch binds the possessor's camera to the possessed unit and `uncharm`
  resets it, so a raider driving Razorgore (Possess 19832) sees from the dragon. The camera
  subsystem itself (`crate::camera`, `MapState::set_view`/`reset_view`/`detach_viewpoint`) already
  existed for far-sight and bind-sight; possession was the caller that never used it.
- **Parity-sweep batch 1 fixes (2026-06-14, commits f659a79 + follow-up)** — divergences found by
  `/parity-sweep` and corrected (reports under `reports/parity/`): (1) magic **partial resist** now
  divides the 0..4 band by 5 (`combat::SPELL_PARTIAL_RESIST_BANDS`), giving 0/20/40/60/80% — was /4,
  which zeroed the top-band hit; (2) **group loot** all-passed/winner-unavailable slots are now
  freed to every owner (`loot_view.resolved`, mirroring `LootItem::isReleased`) instead of staying
  round-robin-gated; (3) **threat** now accrues from a player's pet/guardian (via
  `controlling_player`) and selects them as victims — was player-only; (4) **glancing blows** now
  roll the skill-difference band (`combat::glance_amount`, `Unit::CalculateGlanceAmount`) instead of
  a flat 0.7. Still open from the batch (tracked in `reports/parity/INDEX.md`): the
  `SMSG_LOOT_START_ROLL` vote-mask byte + NBG need-gate, threat master-aggro propagation, the
  `MaNGOS::XP::Gain` wrapper terms, and the percent stat/health auras (M4I rows 101/137/133).
- **Combat** (2026-06-10): swing timers, the full hit table (miss/dodge/parry/block/glance/
  crit/crush) with the reference's skill-difference factors, weapon/defense skill-ups,
  on-next-swing spells, weapon damage with AP. Armor mitigation (`CalcArmorReducedDamage`,
  capped 75%, min 1) grinds every physical swing; player armor = agility ×2 + worn gear +
  flat physical-resistance auras (also in the displayed stats). Block needs the Block passive
  (107) + a shield and bites the shield's flat value + str/20 −1 (`GetShieldBlockValue`;
  creatures block level/2). Facing: parry/block need the attacker in the victim's front π arc
  and players cannot dodge from behind (`IsFacingTargetsFront` gates) — a fighting creature's
  facing is its chase direction, an idle one's its spawn orientation. A sitting player victim
  turns connecting swings into crits. Dual wield: `DUAL_WIELD_FORCED` creatures and players
  with the 674 passive + an off-hand weapon swing both hands (staggered timer, off-hand ×0.5,
  +19% auto miss, `HITINFO_LEFTSWING`). **Ranged auto-attack** (2026-06-17): the auto-repeat
  spell loop (`_UpdateAutoRepeatSpell`) drives Auto Shot (75) and wand Shoot (5019) — armed by a
  `CMSG_CAST_SPELL` of an `SPELL_ATTR_EX2_AUTO_REPEAT` spell, re-fired on the ranged-weapon swing
  timer (delay × `MOD_RANGED_HASTE`) through the normal cast pipeline as a triggered ranged cast.
  The 0.5 s `m_AutoRepeatFirstCast` wind-up; movement re-arms Auto Shot but cancels wand Shoot
  (`AURA_INTERRUPT_FLAG_MOVING`); `CMSG_CANCEL_AUTO_REPEAT_SPELL` and target death/out-of-range
  stop it (`SMSG_CANCEL_AUTO_REPEAT`). Ranged hit table = melee minus parry
  (`CalculateEffectiveParryChance` returns 0 for `RANGED_ATTACK`; dodge/block/glance/crit/crush
  stay). Ranged AP (`UpdateAttackPowerAndDamage` ranged branch) rides the shot damage, ammo
  (`CMSG_SET_AMMO`, map-owned) adds compatible-projectile DPS × speed (`_ApplyAmmoBonuses` /
  `CheckAmmoCompatibility`) and is consumed one per shot. The required-weapon cast gate now
  checks the ranged slot for a ranged spell (not just the main hand). Fixed a latent constant:
  `SPELL_ATTR_USES_RANGED_SLOT` is bit 1 (`0x2`), not `0x0002_0000` (which is
  `SPELL_ATTR_ONLY_STEALTHED`) — so `is_ranged` had been missing every ranged spell. Covered by a
  full wire e2e test (`hunter_auto_shot_repeats_then_cancels`). **Spell reflection** (2026-06-17):
  the reflect-spells auras (`SPELL_AURA_REFLECT_SPELLS` 74 = all schools,
  `SPELL_AURA_REFLECT_SPELLS_SCHOOL` 76 = per-school mask; vanilla reflect items/boss mechanics
  like 13022 "Fire and Arcane Reflect" — note Warrior Spell Reflection is TBC, not vanilla) bounce
  a reflectable spell (`IsReflectableSpell`) back at its caster — `execute_cast` rolls
  `AuraBook::reflect_chance`, lists the target as `SpellMissInfo::Reflect`, spends a charge, and
  (since 442c739e) rolls the reflect result on the caster inside the same cast, as
  `Spell::AddUnitTarget` does: the target effects land on the caster with the caster's own stats,
  and a caster that reflects it again is `IMMUNE` ("full circle"). The reflector casts nothing.
  Covered by a wire e2e (`reflected_spell_bounces_to_the_caster`: in a duel, a 100%-reflect aura
  turns a mage's Fireball back — the mage's own `SMSG_SPELL_GO` lists the reflector as a
  `REFLECT` miss and no Fireball is cast by the reflector).
  **Weapon-skill values (2026-08-06)**: the hit table now reads the reference's skill functions
  rather than a raw `character_skill.value` lookup — `crates/world-core/src/world/weapon_skill.rs`
  ports `Unit::GetWeaponSkillValue` (:4050), `Unit::GetDefenseSkillValue` (:2984) and the
  `Player::GetWeaponForAttack(attType, nonbroken, useable)` (:8293) gate in front of them, and
  `MapState::melee_side` takes a `WeaponAttackType` instead of a `ranged` bool so the OFF-hand swing
  is measured on the off-hand weapon's own line. Six arms that had no port before: the **PvP
  full-skill** arm (`max(GetSkillMax, GetSkillValue)` on both weapon and defense whenever the other
  side is a player — 790 of 827 live weapon-skill rows and 201 of 204 Defense rows sit below their
  cap, so it moved nearly every duel); the **aura skill bonuses** (`GetSkillValue` is
  `SkillRank::effective_value`, so the 275 `SPELL_AURA_MOD_SKILL` and 90 `SPELL_AURA_MOD_SKILL_TALENT`
  spells — 62 + 22 of them on Defense alone — finally reach the table: this closes skills-slice
  finding **#50**); **`Item::GetSkill` verbatim** (`world::weapon_skill::item_combat_skill_line`,
  where a fishing pole swings on Fishing and the four empty subclasses carry NO line at all — 8 + 91
  live equippable `item_template` rows, against `combat::weapon_skill_id`'s deliberate
  Unarmed-widening for the skill-up/equip paths); the **broken-weapon** fallback to Unarmed
  (`Item::IsBroken`, now reachable because the durability loss below is ported); the
  **disarm/shapeshift** `CanUseEquippedWeapon` gates plus `IsNoWeaponShapeShift`'s always-maximized
  feral skill; and the **`IsSpellUseWeaponSkill`** fork (`spells::is_spell_use_weapon_skill`) — an
  ability that draws on no weapon rolls on `GetSkillMaxForLevel` instead, which is 54 of the 237
  `dmgclass = 3` rows including Blind, Net and Throw Rock. `CalculateEffectiveCrushChance` also now
  caps the victim's defense at their own `level × 5`, the one band that does.
  **Missing**: `Unit::CalculateEffectiveDazeChance` — the daze-on-hit proc (Dazed 1604) is not
  rolled at all; the aura itself and its `MECHANIC_DAZE` handling are ported, only the melee
  application is absent. `spell_crit_chance_weapon` still passes `BASE_ATTACK` unconditionally, so a
  ranged weapon ability's crit reads the main-hand line, and `attacker_weapon_hit` still resolves the
  `+hit%` weapon-fit filter from the main hand on an off-hand swing (`GetHitChance(OFF_ATTACK)`).
  (The old clause here read "weapon-skill crit/cap refinements, durability loss (repair lands with
  vendors in M4.g)". Its **durability half was stale**: `3a78c9b1` landed the whole slice —
  `Player::DurabilityLossAll`/`DurabilityLoss`/`DurabilityPointsLoss`/`DurabilityPointLossForEquipSlot`
  are all ported with the death hook (10%, gated `durabilityLoss && !responsiblePlayer &&
  !InBattleGround()`), the `DurabilityLossChance.Damage` 0.5% HIT-DONE/HIT-TAKEN attrition roll at
  the `apply_damage` chokepoint, the ranged-shot point loss, the 25% spirit-healer loss, the
  `SPELL_EFFECT_DURABILITY_DAMAGE`/`_PCT` effects — **and the repair side too**, which the clause
  said was deferred. Its **crit half was already half-stale**: `dc9de607` had landed the crit skill
  term and the glancing-chance level cap.)
- **AI** (2026-06-10): hostility via FactionTemplate (`dbc::is_hostile`), aggro radius, chase,
  leash, evade, plus the `EventAI` runtime (`world-core::ai`): events 0/1/2/4/6/9/11 with the
  reference's timer windows, chance, and phase masks; actions text (broadcast_text say/yell/emote),
  cast (no power/cooldown gates), set-phase, flee (fear leg; assistance call pending). Other
  event/action kinds load and skip with a debug log. **Threat**: per-creature lists, damage 1:1,
  heal-assist 0.5× split, the 110%/130% victim-switch rule; cleared on evade/death/logout.
  Taunt (effect 103 → top threat + forced victim), `spell_threat` flat/multiplier modifiers,
  call-for-help (radius rally), and flee-toward-the-nearest-friend (helper joins at flee end) are
  in. **Every event/action type exercised by spawned creatures is implemented except those whose
  subsystem does not exist yet**: summons/guardians (32/56 — temp-spawn system), dbscripts relay
  (53 — scripting engine), instance data (34 — instances), follow movement (64 — motion
  generators, slice #38), creature mana events (3 — creature power is static until tracked).
  First-client-test pass closed four more exercised kinds: `ACTION_T_RANDOM_EMOTE` (10),
  `ACTION_T_SET_UNIT_FLAG`/`REMOVE_UNIT_FLAG` (18/19, broadcast on `UNIT_FIELD_FLAGS`),
  `ACTION_T_THROW_AI_EVENT` (45) with `EVENT_T_RECEIVE_AI_EVENT` (30) receivers (type + optional
  sender-entry match in radius, invoker forwarded), and `ACTION_T_SET_REACT_STATE` (50, below
  aggressive blocks the proximity-aggro scan; spawn-time only, like the reference). Unimplemented
  kinds skip with a once-per-map debug log.
  **CORRECTION (2026-06-24, granular coverage sweep + DB sizing — supersedes the "every exercised
  kind is implemented" framing above):** the data-driven EventAI runtime is PARTIAL at the type level —
  16/43 `EVENT_T_*` and 31/65 `ACTION_T_*` implemented. Querying `vanilla.creature_ai_scripts`,
  unimplemented-but-content-used events total ≈485 rows (TARGET_MISSING_AURA(28)=93, RECEIVE_EMOTE(22)=90,
  FACING_TARGET(33)=89, TARGET_AURA(24)=69, TIMER_GENERIC(29)=51, FRIENDLY_MISSING_BUFF(16)=34,
  REACHED_HOME(21)=24, …) and unimplemented-but-used actions ≈150 slots (COMBAT_MOVEMENT(21)=28,
  UPDATE_TEMPLATE(36)=21, SET_FACTION(2)=17, ZONE_COMBAT_PULSE(38)=17, DIE(37)=11, QUEST_EVENT(15)=10,
  EVADE(24)=10, …). Many actions already have a World method on the dbscript side (SET_FACING,
  INTERRUPT_SPELL, PAUSE_WAYPOINTS, SET_SHEATH, MORPH, UPDATE_TEMPLATE) → wiring, not new engine work.
  DBScripts proper: **52/56 live commands ported** (the old "24+" figure is stale); missing live =
  SEND_TAXI_PATH(30), SET_DATA_64(49), ZONE_PULSE(50), SET_STRING_ID(55). See
  `reports/parity/COVERAGE_GRANULAR.md` (B5) + `COVERAGE_VERIFICATION.md`.
- **Creature spell-list engine (2026-06-17, ADR 0009)**: the data-driven ability rotation
  (`crates/world-core::spell_list` + `MapTask::tick_spell_lists`), parallel to EventAI, for the
  newer `SetSpellList`-driven creatures (235 templates carry a `spelllist`). Loads
  `creature_spell_list{,_entry}` + `creature_spell_targeting` into the `AiStore`
  (`DisabledForAI` from the joined `spell_template.attributesex` no-autocast bit). A per-creature
  `SpellListRunner` (created on the first in-combat turn) seeds initial cooldowns
  (`urand(InitialMin, InitialMax)`), gates one turn per 1200 ms, rolls the support/ranged chance
  once, filters spells by disabled-for-AI / cooldown / target, casts every non-blocking spell plus
  one probability-or-priority-selected blocking spell, and re-arms `urand(RepeatMin, RepeatMax)`.
  upstream: `UnitAI::UpdateSpellLists` / `ChooseTarget` / `Creature::GetSpellCooldown`. **Target
  resolution** covers the hardcoded none/self/current/current-not-alone + missing-buff selectors,
  the random attack selector (player / power-mana / power-not-mana / use-effect-radius flags), and
  the support lowest-hp-friendly selector. The phased `set_spell_list` swap verb and the
  `on_spell_cast` CreatureScript callback (upstream `UnitAI::OnSpellCast`, fired after each list
  cast) are **built** (used by Patchwerk's berserk swap and Faerlina's enrage shout). **Missing —
  owners** (later ADR 0009 slices): the dispellable-friendly / conditional-friendly selectors (need
  dispel-mask + unit-condition filtering), the non-random attack kinds with their NOT_AURA/CASTING/
  melee-range flags, the `combat_condition` gate (currently fail-closed), and the relay `script_id`
  on cast — plus each boss's special mechanics on top of the rotation floor.
- **Quests** (2026-06-10): the full solo loop — giver status icons (`getDialogStatus`), quest
  menu, details, accept (`CanTakeQuest`: race/class/level/prerequisite/log space, source item),
  kill + gameobject-use + item credit with log-counter wire updates, request-items/offer-reward,
  turn-in (`RewardQuest`: items, money incl. max-level conversion, XP via `Quest::XPValue`),
  abandon, `CMSG_QUEST_QUERY`. 20-slot log on the raw lane (base 198), persisted in
  `character_quest` (migration 0005). Repeatable/timed/exploration/reputation objectives, the
  generic questgiver greeting, reward spells (`RewSpellCast` over `RewSpell`), and required-money
  turn-in gating are all done. **Extended 2026-06-17**: chain ordering beyond `PrevQuestId` —
  `QuestStore::chain_blocked` ports `SatisfyQuestNextChain` + `SatisfyQuestPrevChain` (can't take a
  quest whose next-in-chain is already in the log, or whose predecessor is still active), wired into
  every start gate; and the `getDialogStatus` low-level `DIALOG_STATUS_CHAT` (faded `!` once the
  player outlevels an available quest past `Quests.LowLevelHideDiff`, default 5) + the auto-complete
  turn-in `?`. **Missing**: nothing material in the solo/group quest loop.
- **GameObjects** (2026-06-10): all spawns load and render (CREATE_OBJECT2, rotation quaternion
  slots 1–3 on the raw lane), `CMSG_GAMEOBJECT_QUERY` hand-serialized (typed crate carries 6 of
  the wire's 24 data words). Chests open `gameobject_loot_template` through the loot window and
  despawn/respawn when emptied; goobers grant use credit and despawn. Doors/buttons open on use
  (start-open state honoured, `GO_FLAG_IN_USE`, auto-close after `data2/0x10000` seconds —
  `UseDoorOrButton`/`SwitchDoorOrButton`); chairs seat the user on the nearest slot at the
  chair's height (`GetClosestChairSlotPosition`); standing traps fire their spell on hostile
  players inside `data2/2` yards with the per-trap cooldown, charge-limited traps despawn when
  spent, and stealthed/invisible traps are never revealed (no trap detection yet); guardian
  traps linked to buttons/chests fire on the user (`TriggerLinkedGameObject`; world traps have
  no owner, so the victim carries the cast per `GameObject::Use`); spell-focus objects gate
  focus-bound casts (`SPELL_FAILED_REQUIRES_SPELL_FOCUS` with the focus id on the wire).
  (**Fishing nodes are DONE** — this clause used to read "**Missing**: fishing nodes" and was stale
  on two counts: `GAMEOBJECT_TYPE_FISHINGNODE` landed with the terrain liquid layer and
  `GAMEOBJECT_TYPE_FISHINGHOLE` landed with `931c49b8`, both re-verified 2026-08-06 — see the
  fishing paragraph in the terrain row.) **Missing**: `chest.chestRestockTime` (`data2`), the
  restocking-chest arm of `GameObject::Update`'s `GO_NOT_READY` state — 130 templates / 385 live
  spawns carry it (locks 43/93/57, i.e. quest and Opening chests; **no herb or vein node has it**,
  so gathering is unaffected), and `Loot::Release`'s `SetChestDespawn()` five-minute timer for a
  chest left part-looted. (**Locks/keys are DONE** — this clause used to read "locks/keys
  (`data0` ignored — professions/lockpicking)" and was stale: `ba700faa` established that a door's
  lock id lives in `data1`, not `data0`, taught `go_lock_id` to read the right slot per GO type, and
  wired `open_lock` to it, so key/lockpick/skill gating runs off the real `Lock.dbc` row.) (The trap
  `triggerOn` friendly/all variants are **not** a gap: `trapCustom.triggerOn` is never assigned
  anywhere in the classic core — it is always 0, so only the default unfriendly mode is reachable
  in classic data; the port's unfriendly-only fire is complete and faithful.)
- **Loot**: creature corpse loot (plain + group + reference rolls, 16-item cap) and money,
  window/store/release protocol with the hand-serialized `SMSG_LOOT_RESPONSE` (typed crate's item
  record is wrong on the wire). Quest/conditional entries skipped (no quest/condition systems).
  (This clause used to end "no GO/pickpocket/skinning loot, no group loot rules" — a 2026-06-10
  snapshot superseded by the **M4.l** row below: gameobject, pickpocket, skinning, fishing and
  disenchant loot all roll today, and conditional entries evaluate through the conditions system.)
- **Game events** (2026-06-10): schedule evaluation is a pure function of wall time
  (`GameEventStore`), re-checked once a minute per map: fixed `game_event_time` windows,
  yearly transposition, Lunar New Year (the `moon.cpp` lunar-phase math, minus its host-DST
  nudges), Easter (`gaussEaster`), `occurence`/`length` repetition, and `linkedTo` chains.
  Positive `game_event_creature`/`game_event_gameobject` spawns exist only while their event
  runs; negative ones are removed during it (dormant parking, live flips with visibility
  refresh). `game_event_quest` gates quest offers/turn-ins to the event window.
  `game_event_creature_data` overrides apply at flips and at mid-event (re)spawns
  (`Creature::UpdateEntry` + `ApplyGameEventSpells`): entry swaps use variants preloaded from
  the replacement template (the guid changes with the entry; originals are snapshotted and
  restored at event end, including while parked dormant), model/equipment swaps broadcast on the
  live creature, and the start/end spells cast/lift like the reference. Event-linked pools
  spawn/despawn with their event, and negative-tagged pool members are barred from rolls and
  swapped out (`SetExcludeObject`). ~~**Missing**: operator-started events incl.
  resume-across-restart (`game_event_status` — needs the admin interface)~~ — **partly stale, and
  the real gap was elsewhere. Corrected 2026-08-06.** The admin interface was NOT what was missing:
  the realm-wide force-toggle (`WorldHandle::set_event_active` → `WorldCommand::SetEventActive` →
  every loaded map → `GameEventState::forced`, re-applied by `apply_game_events` on every reconcile)
  has existed since the Ahn'Qiraj and Scourge Invasion work and is what drives both. What was
  missing is that **`.event start` and `.event stop` were parsed and tier-checked and then routed
  nowhere**: they fell into `run_gm_command`'s "handled by the world router" arm, and no arm of the
  world router handled them, so every invocation answered that line and toggled nothing. Reach: all
  **26 serverside (`schedule_type` 0) `game_event` rows** in the live data were operator-unreachable
  — the 12 Scourge Invasion rows and the 13 Ahn'Qiraj War Effort rows (both driven only from their
  scripted orchestration) plus entry 100 "Before the Storm - Expansion Launch event", which is a
  **TBC-era row and dead in 1.12**. Now wired straight on the map task (the same `set_event_active`
  fan-out), with upstream's refusals in upstream's order and wording: `LANG_EVENT_NOT_EXIST` from
  `GameEventStore::is_valid_event` (upstream's `isValid()` — `scheduleType == SERVERSIDE || length >
  0`, deliberately NOT "could the clock start it", or `.event start` would refuse every row it exists
  for), then `LANG_EVENT_ALREADY_ACTIVE` / `LANG_EVENT_NOT_ACTIVE`. `.event list all` is ported too
  (the bare form lists the applied set; only `all` shows the inactive rows, which before this was all
  of them). Two related corrections: a DATE row with no `game_event_time` was DROPPED from the store
  entirely, where upstream leaves its start/end at 0 and keeps a valid, nameable, permanently
  inactive row — that is the boot warning `date-scheduled game event has no game_event_time entry=85`,
  and entry 85 is "Spirit of Competition (TBC+)", another **row dead in 1.12**; and `.event start`
  here records a STICKY force where upstream's `overwrite = true` rewrites `m_gameEvents[id].start`/
  `.end` so the minute-by-minute `Update` reconciles the event back off after `length` minutes. The
  two agree on the immediate effect and on `.event stop`; a `.event start`-ed event here stays up
  until stopped. That is the pre-existing shape of the forced map (AQ and SI both need a force that
  does not time out) and is documented at `MapState::run_event_toggle` as deliberate. `game_event_mail`
  **is now loaded and wired** (2026-08-06, with `MassMailMgr` — see the Mail row): `GameEventStore`
  holds the rows, and `GameEventMgr::SendEventMails` is raised to the world registry
  (`world::mass_mail_state::{EventMailState, send_event_mails}`) so a flip mails once per realm
  rather than once per loaded map. **Still missing**: `game_event_status`. On it specifically the
  ledger's framing was wrong: it does **not** resume operator-started events across a restart.
  Upstream reads it once in `GameEventMgr::Initialize`, truncates it, and uses it only to pass
  `resume = true` into `StartEvent`; a `.event start`-ed event's schedule rewrite is in-memory and is
  lost by a restart upstream too. `resume` has exactly two consumers — suppressing `SendEventMails`
  and `OnEventHappened(id, true, resume)`, which this port already threads and already passes `true`
  for every event active when a map loads. The first consumer is **no longer moot** now that
  `game_event_mail` is ported, but it is still unreachable with today's data. ~~The table is
  therefore still left out on purpose rather than deferred~~ — **`game_event_status` is now ported
  (2026-08-07, migration 0086)**, and the "leave it out" decision is reversed. The reasoning that
  supported leaving it out was about *today's* data, not about the code: the only difference from
  upstream is a clock-scheduled mail-carrying event whose window opens during downtime, and the live
  DB's one `game_event_mail` row is serverside (event 17, no auto-start), so no such event exists
  right now. But the gap is a data-shaped one — a single `game_event_mail` row added against a
  yearly event turns it on — and its failure mode is silent and permanent rather than noisy: the
  boot seeds the event straight into `applied`, so the flip never happens again and the letters are
  not delayed, they are *lost*. The port is small and exactly upstream's: `game_event_status` is a
  one-column table read (and cleared) once in `GameEventMgr::Initialize`, written by `ApplyNewEvent`
  and deleted by `UnApplyEvent`. Ported as `game_events::{take_active_at_shutdown,
  record_active_events, set_event_status_now, spawn_event_status_write}`, threaded into
  `EventMailState::new(store, tz, active_at_shutdown) -> (Self, Vec<i16>)` whose second half is the
  set of *fresh starts* the boot mails, and recorded on every flip from both the schedule reconcile
  and the `.event start`/`.event stop` fan-out. Upstream's `_TRUNCATE_` is a per-backend macro whose
  own non-MySQL expansion is `DELETE FROM`, which is what the port uses (no `ACCESS EXCLUSIVE`
  lock). The `resume` flag's other consumer, `OnEventHappened(id, true, resume)`, was already
  threaded. Guard test: `the_game_event_status_round_trip_decodes_against_the_live_schema`.
- **Creature linking** (2026-06-10): `creature_linking` (per-spawn) + `creature_linking_template`
  (per-entry, expanded to spawn pairs at load — both ends of the reference's range check use
  spawn coordinates, so resolution is load-time-stable). Events: aggro (slaves join the master's
  fight, `TO_AGGRO` pokes the master), evade (linked respawn/despawn/evade, `TO_RESPAWN` revives
  the master), death (self-kill/despawn/respawn), respawn (group revive/despawn), despawn
  (cascade), and `CANT_SPAWN_IF_BOSS_DEAD` (the corpse waits until the master lives, re-checked
  like `Creature::Update`'s `CanSpawn` gate). ~~**Missing**: `FLAG_FOLLOW` (motion system, slice
  #38, skipped with a debug log)~~ — **stale as of 2026-08-06**: `FLAG_FOLLOW` is ported
  (`linking::follow_offset` + `MapState::start_linked_follow`, reached from the respawn event and
  the reverse master arm), and `CANT_SPAWN_IF_BOSS_ALIVE` is implemented in
  `apply_load_time_spawn_gate` (it just has no rows in this classic-db). Still genuinely missing:
  runtime link insertion (`CreatureLinkingHolder::AddSlaveToHolder`/`AddMasterToHolder` — the
  store is built once at load and never mutated, so a summon is never linked), ~~`TryFollowMaster`
  at initial spawn (a `FLAG_FOLLOW` slave only starts following on a *respawn*)~~ — **fixed
  2026-08-06**: `apply_load_time_linked_follow` runs as a post-pass after the placement loop (both
  ends must already be on the map to resolve the offset, and it must follow the `CanSpawn` gate so a
  parked slave stays put), reproducing the *follow* effect of upstream's `Creature::LoadFromDB`
  firing `LINKING_EVENT_RESPAWN` ("Initial load is handled like respawn"). 386 `creature_linking` +
  32 `creature_linking_template` rows carry `FLAG_FOLLOW`. Only the follow arms are replayed at
  load, not the whole respawn event (the `RESPAWN_ON_RESPAWN`/`DESPAWN_ON_RESPAWN` cascades are
  load-time no-ops here — this port loads every master alive with no persisted creature death).
  Still missing on this axis: `TryFollowMaster` from `JustReachedHome` (upstream re-acquires the
  master after an evade leash-run completes; the port's combat/heel suppression covers the
  suspended-then-released case but not a generator actually replaced), the temp-summon
  (`SummonCreature`) and possession (`TakePossessOf`) initial-load event sites, and per-event
  `IsSlaveInRangeOfMaster` (range is resolved once at load, documented as intentional).
- **Spawn pools** (2026-06-10): full `PoolManager` port (`world-core::pools`), map-local per
  ADR 0001: explicit/equal-chance member split, the single-percent-roll + shuffle selection
  (`RollOne`), `max_limit` top-up with the trigger one-out-one-in swap (`SpawnObject`),
  template pools (`pool_creature_template`/`pool_gameobject_template` expand to every spawn of
  the entry), mother pools (`pool_pool`, re-rolled at the pool level on member respawn), the
  chance-sum load validation, and cycle-proof nesting. Pooled spawns start dormant, roll at map
  init, and re-roll when a member's respawn timer fires — a losing member parks and its
  replacement arrives after its own spawn delay, exactly the reference's non-instant spawn.
  Pure decision functions + map-task application; unit-tested with a seeded RNG.
- **Random-entry spawns** (2026-06-10): `creature.id = 0` / `gameobject.id = 0` rows (3 737 +
  3 886 spawns) draw their entry from `creature_spawn_entry`/`gameobject_spawn_entry` — the
  loaders silently dropped them through the template inner join. Now every candidate loads, one
  is rolled at placement, and the corpse is replaced by a freshly rolled candidate on every
  respawn (`ObjectMgr::GetRandomCreatureEntry` + `Creature::UpdateEntry`; the guid changes with
  the entry). **Missing**: spawn groups — the remaining 428 `id = 0` creatures on maps 0/1 take
  their entry from `spawn_group_entry` (`game/Maps/SpawnGroup.cpp`, with formations/squads),
  a separate subsystem.
- **Chat** (2026-06-10): say (25yd) / yell (300yd) / custom emote (25yd, forced universal) fan
  out by distance with the sender included (`Player::Say`/`Yell`/`TextEmote` + the ListenRange
  defaults); the language-skill gate rejects unlearned tongues with `SMSG_NOTIFICATION`
  (`lang_description` port in `world-core::chat`). Whispers route by name across maps through
  the world registry's online directory, forced universal, with `SMSG_CHAT_PLAYER_NOT_FOUND` /
  `SMSG_CHAT_WRONG_FACTION` notices (raw bodies; the typed crate lacks them) and the
  whisper-inform echo. `CMSG_TEXT_EMOTE` broadcasts the chat line + one-shot animation with the
  target's name resolved. Session opcodes handled alongside: in-world `CMSG_PING`,
  `CMSG_QUERY_TIME`, `CMSG_ZONEUPDATE` (zone tracked on the player), `CMSG_SET_SELECTION`
  (target stored for later consumers). Chat channels are DONE (stale "Missing" claim corrected
  2026-06-17): `crates/world-core::channels` + the full `CMSG_CHANNEL_*` handler set (join/leave/
  list/password/owner/moderator/mute/…); party/raid/guild/officer chat also ship with the
  groups/guilds subsystems. **Missing**: nothing. (This clause used to read "AFK/DND flags, the
  mute/flood controls, GM tags" and was stale on all three counts, re-verified 2026-08-06.
  **AFK/DND**: `e751341b` ported `HandleMessagechatOpcode`'s `CHAT_MSG_AFK`/`CHAT_MSG_DND` arms —
  `MapState::set_away` flips `PLAYER_FLAGS_AFK` 0x2 / `PLAYER_FLAGS_DND` 0x4 through
  `next_away_flags` (setting one clears the other, an empty message clears, a non-empty one only
  replaces the reply text), and the world registry mirrors the auto-reply a whisperer receives.
  **Mute**: `WorldSession::m_muteTime` is the session's `mute_until`, written by the
  `.mute <player> <minutes>` moderator command and read before every chat line. **Flood**:
  `12dc58f5` wired `ChatFlood.{MessageCount,MessageDelay,MuteTime}` into a per-session
  `FloodFilter` porting `Player::UpdateSpeakTime`/`Player::CanSpeak` — including the
  never-shorten-an-existing-mute guard, the disabled-counter early-out, and
  `is_flood_controlled_chat`'s `type != CHAT_MSG_AFK && type != CHAT_MSG_DND` exemption. **GM tag**:
  `chat_tag(gm, afk, dnd)` ports the GM > AFK > DND precedence of the `PlayerChatTag` byte, fed by
  `player.is_gm() && player.gm_chat`, and the friend-list status block answers Afk/Dnd the same way.)
- **Conditions** (2026-06-11): the shared `conditions` table evaluator
  (`ConditionEntry::Meets`) for the kinds the gossip/vendor/trainer data exercises —
  NOT/OR/AND combinators, aura, item (+bank variant scanning bags until a bank exists),
  item-equipped, area (zone-level), team, skill (+below), quest rewarded/taken/none/available,
  active game event, race/class mask, level, spell, gender, reputation rank (min/max), and
  `CONDITION_FLAG_REVERSE_RESULT`. **Extended 2026-06-17**: the remaining player-context kinds —
  Argent-Dawn-commission aura (10), PvP rank (11), area flag (13), active holiday (26, via
  `GameEventStore::is_active_holiday` over the map's applied events), and learnable-ability (28,
  the SkillLineAbility skill/class/race/rank gate). **Extended 2026-06-18**: the instance kinds —
  completed-encounter (31, the `instance.encounters_mask` bit test via `EncounterStore`, serving the
  AQ40 Ouro/Twin-Emperors gossip gate) and instance-script (18, the
  `MapScript::check_condition_criteria_meet` delegation; its sole vanilla consumer, Dire Maul's
  Gordok Tribute gate, fails closed until that instance script is ported, matching upstream's default
  `CheckConditionCriteriaMeet`). **Remaining unported (by design)**: the creature/world-targeted
  kinds last-waypoint (33), dead/away (36), creature-in-range (37), spawn-count (39), world-script
  (40), worldstate (42), in-combat (43) — these are evaluated from spawn-group/spell-area/dbscripts/
  SD2 contexts, not the player gossip path, and their gameplay is already delivered through the
  dedicated WorldState + spawn-group subsystems; they fail closed in the player path (correct, since
  they never legitimately appear there) and log once per kind.
- **NPC interactions** (2026-06-11): gossip menus (`PrepareGossipMenu`/`SendPreparedGossip`/
  `OnGossipSelect`: npcflag + condition filtering, option gates, menu-0 fallback, submenus,
  condition-aware `gossip_menu` window texts, `npc_gossip` per-spawn texts, questgiver
  greetings, single-quest auto-open); class/profession trainers (`SendTrainerList` with
  green/red/gray `GetTrainerSpellState`, learn-wrapper resolution, `SkillLineAbility` +
  `SkillRaceClassInfo` race/class fit, `spell_chain` rank gates, wrong-class canned texts,
  `HandleTrainerBuySpellOpcode` with `SMSG_SUPERCEDED_SPELL` rank upgrades, `character_spell`
  persistence); vendors (`SendListInventory` with per-player filtering, buy/buy-in-slot,
  sell with the 12-slot buyback ring on the real `PLAYER_FIELD_VENDORBUYBACK` fields, partial
  -stack clones, buyback restore); durability (item_instance column, 10% death loss +
  `SMSG_DURABILITY_DAMAGE_DEATH`, `CMSG_REPAIR_ITEM` priced from `DurabilityCosts`/
  `DurabilityQuality`). **Missing**: services without subsystems — taxi, innkeeper bind
  (M4.h with rested), banker, petitions, tabards, battlegrounds, auctions, stables, spirit
  -healer resurrection — their gossip rows show like the reference but the click closes the
  window with a debug log; gossip `action_poi_id`/`action_script_id` (POI/dbscripts); vendor
  limited-stock depletion + `incrtime` restocking (caps enforced, counts never drop); in-slot
  purchases land in the backpack; the item spell-charges sell-price multiplier;
  buyback timestamps are a
  constant 30 h (login-relative in the reference); `questgiver_greeting` type 1 (GO givers).
  (This list used to also carry "combat-attrition durability loss (only death loss)", which was
  stale — re-verified 2026-08-06: `roll_combat_durability` runs the reference's
  `DurabilityLossChance.Damage` 0.5% HIT-DONE / HIT-TAKEN roll at the `apply_damage` chokepoint, so
  melee, spell, ranged and periodic damage all wear gear, and the ranged shot additionally spends a
  point off `EQUIPMENT_SLOT_RANGED`. Whether a **broken** weapon then changes anything was the real
  gap, and it is closed in the combat row above.)
- **Transports — boats and zeppelins sail (2026-06-11)**: `crates/world-core/src/transports.rs`
  ports the reference's transport pipeline: the client's Catmull-Rom spline (basis matrix,
  virtual endpoints, 3-step arc lengths — Movement/spline.cpp), `GenerateWaypoints`
  step-for-step (keyframes, per-leg splines, stop distances, accel/brake/cruise physics,
  absolute arrive/depart clocks), and the runtime clock (`Transport::Update` +
  `CalculateSegmentPos`). All nine `transports` rows load against their
  `GAMEOBJECT_TYPE_MO_TRANSPORT` templates and TaxiPathNode.dbc routes; the DB `period`
  overrides the computed loop time. The 1.12 client animates the boat itself from the same
  taxi path — the create block's `UPDATEFLAG_TRANSPORT` path-progress timestamp synchronizes
  it. **Architecture translation (documented)**: upstream moves one `Transport` object
  between maps; our map tasks each read a shared-epoch timetable (`TransportSchedule`) —
  a pure function of elapsed time — so both ends of a route agree without messages. Objects
  are map-wide (created for every player at enter and on schedule arrival, destroyed when
  the route leaves the map), outside the range-based visibility. e2e: a fresh login receives
  an `MO_TRANSPORT` create. **Riding (same day)**: the `ONTRANSPORT` movement block is
  tracked per player (deck-local offset; the relay already carried it to observers), the
  transport tick carries riders' authoritative positions while the boat sails
  (`UpdatePassengerPositions` / `CalculatePassengerPosition` ported — rotation by the
  deck's facing), and the first teleport frame leaving the map far-teleports every rider to
  the arrival node plus their rotated offset, with `SMSG_TRANSFER_PENDING`'s transport
  block keeping the client standing on the deck through the loading screen
  (`Player::TeleportTo`'s transport arm + `Transport::TeleportTransport`). Also fixed the
  e2e harness flake: gtker's `SMSG_CAST_RESULT` vanilla model flips the ok/fail polarity
  (the reference's 5-byte ok packet is unparsable to it) — the test reader now skips
  crate-unparsable frames like the server's reader does. **Crossing fixes
  (field-reported: rider dropped into the sea north of Tirisfal)**: riders are excluded
  from the transport's create/destroy fan-outs (upstream `UpdateForMap`'s
  `GetTransport()` skip — the deck was being destroyed under the rider's feet at the
  map-change frame); a rider's `SMSG_NEW_WORLD` carries DECK-LOCAL coordinates and the
  transfer block names the OLD map (`TeleportTransport` passes `GetTransportPos()`;
  `TeleportTo` writes `GetEntry()`/`GetMapId()`); and the aboard offset now rides the
  `Player` through the transfer, so the destination map keeps carrying even a perfectly
  stationary passenger and never re-creates its deck (upstream keeps the passenger set on
  the Transport object). **Missing — owners**: the Deeprun Tram is
  `GAMEOBJECT_TYPE_TRANSPORT` (`ElevatorTransport`, TransportAnimation.dbc) — with that
  type's slice; the mid-course client-refresh quirk for ferry paths 303/293
  (`keyFrames[12].Update`) with the same.
- **Wire reader — `crates/wire` (2026-06-11)**: our own inbound packet path, replacing
  `wow_world_messages`' reader piece by piece (strangler-fig: the frame — header decryption,
  opcode, body — is always ours; migrated opcodes parse with layouts verified line-by-line
  against the C++; the rest fall back to the dependency's public unencrypted parser on the
  rebuilt frame). Forced by a third gtker model divergence, this one a FIELD BUG: the crate's
  vanilla `MovementInfo` reads the `ONTRANSPORT` block as a packed guid plus a phantom
  timestamp where the 1.12 wire is a RAW u64 guid and nothing more (`MovementInfo::Read`,
  Unit.cpp). For transport guids the byte counts can coincide, so real boarding packets
  "parsed" into a garbage guid — `track_aboard` never matched the zeppelin and riders were
  dropped into the sea at the crossing (the e2e passed because the fake client wrote through
  the same crate: a symmetric bug). Migrated: the 21 `MSG_MOVE_*` opcodes +
  `CMSG_FORCE_RUN_SPEED_CHANGE_ACK`; movement relays now forward the client's movement bytes
  verbatim behind the packed mover guid (`HandleMovementOpcodes` re-serializing the identical
  layout), so the reference layout survives end-to-end. The zeppelin e2e boards via a raw
  reference-layout frame (`send_raw_movement`). Golden byte tests pin every migrated layout
  to the C++ packet construction. **Create writer (next day)**: wire also assembles
  `SMSG_UPDATE_OBJECT` *player* creates (`update_object_body`/`create_object_block`/
  `living_create_movement`) — a passenger's create must carry its `ONTRANSPORT` block with
  the RAW u64 deck guid (`BuildMovementUpdate` writes `m_movementInfo` via
  `MovementInfo::Write`), which the typed `MovementBlock` packs. Values *bytes* still come
  from the typed builders, extracted through the public `Values`-message serialization
  (`values_block_bytes` strips the fixed prefix); `wire::values_block` frames them into a
  `UPDATETYPE_VALUES` block (`Object::BuildValuesUpdateBlockForPlayer`) so a hand-assembled
  batch can carry plain values blocks beside a create — which is what the ITEM creates need,
  their masks reaching field indices the typed `UpdateItem` builder cannot name
  (`TEMP_ENCHANTMENT_SLOT` 25/26/27, `PROP_ENCHANTMENT_SLOT_0..2` 31/34/37). A unit test pins the wire assembly
  byte-identical to the typed crate when no transport block is present, so every
  client-verified create is unchanged. `Map::SendInitSelf`/`SendInitTransports` order
  ported in `enter`: a rider's packet train opens with its own deck create
  (`send_rider_deck`, after settling the timetable on a freshly-spawned map), then the
  rider's create referencing it; other transports go out before the grid's creates. The
  zeppelin e2e reads the arrival frames raw and asserts deck-create-first plus the raw
  deck guid inside the rider's own create. **Missing — owners**:
  `SMSG_SUPERCEDED_SPELL`/`SMSG_CAST_RESULT` (swapped typed models, currently worked
  around crosswise at call sites) — next wire migrations; logout mid-ride is not
  persisted (upstream saves `transguid`+offsets and restores the rider at login; our
  aboard state is session-only) — with a characters-schema slice.
- **Taxi / flight masters (2026-06-12)**: the full ride — first contact with a flight
  master learns its node (`SMSG_NEW_TAXI_PATH` + status flip, taximask bit `node−1`,
  persisted as eight LE words in `vanilla.character.taximask`, migration 0017; fresh
  characters seed `ChrRaces.startingTaxiMask` at enter — the typed dbc crate labels that
  column `unknown2`); later contacts open the flight map (`SMSG_SHOWTAXINODES` with the
  mask, hand-serialized in `crates/wire` with golden tests, like `SMSG_TAXINODE_STATUS`
  and `SMSG_ACTIVATETAXIREPLY`). `CMSG_ACTIVATETAXI`(`EXPRESS`) validates per
  `Player::ActivateTaxiPathTo` (known nodes, fare, alive, out of combat, not already
  flying), charges the summed fare up-front (upstream's `Taxi::Tracker` charges per leg
  as it starts — same total), mounts the team's taxi creature
  (`TaxiNodes.MountCreatureID` → `creature_template.displayid1`), and flies the node
  chain as one-shot `SMSG_MONSTER_MOVE` splines over the `TaxiPathNode` waypoints at
  `TAXI_FLIGHT_SPEED` 32 (PathMovementGenerator); landing dismounts, persists, and
  refreshes. `CMSG_MOVE_SPLINE_DONE` is read and ignored like the reference.
  **Same day, field-driven fixes**: the flight packet is wire-assembled
  (`monster_move_flying_body`, golden-tested) — a flying spline is Catmull-Rom (ALL
  waypoints as FULL vectors, `WriteCatmullRomPath`) and the typed crate's writer can only
  emit the linear packed layout (sending that CRASHED the client); the reference's
  force-ORed `Runmode` bit is included. Durations come from the Catmull-Rom ARC length
  (the transports spline machinery), not chord sums — chord timing flew visibly fast.
  Interrupted flights RESUME at login (migration 0018 `taxi_path`; leave parks the rider
  at the leg's source node and persists the remaining chain; enter queues an internal
  `ResumeTaxi` after the packet train; landing clears it) — upstream `SaveToDB`/
  `LoadFromDB` + `ContinueTaxiFlight` at our leg grain. Flight speed stays the
  reference's `TAXI_FLIGHT_SPEED` 32 — validated against the official 1.12 client with the
  InFlight timer addon: Sepulcher↔Undercity (3378 yd arc) is 1:52 there vs 1:46 here
  (~30 vs 32 yd/s, within sampling tolerance); a brief 20 yd/s deviation based on an
  estimate was reverted once the measurement landed. **Reputation fare discount (2026-06-17)**:
  the fare now multiplies each leg by the flight master's `GetReputationPriceDiscount` (the shared
  vendor helper — Honored-rep / Sergeant-PvP-rank reduction). The upstream `Taxi::Tracker` gates the
  multiply on `int32(discountMulti) != 0`, which truncates any fractional discount to 0 and would
  make a Friendly+ fare free; that refactor quirk is not replicated. **Not a gap**: per-tick position
  carry — the port parks at leg nodes exactly as upstream does (the client animates the spline; the
  server snaps its authoritative position at node transitions).
- **M5 native content begun: the ScriptDevAI layer + the guard family (2026-06-12)**:
  `crates/content` is live — scripts are plain structs implementing
  `world_core::scripts::CreatureScript` (the `ScriptedAI` virtuals: reset/aggro/
  just_died/receive_emote/spell_hit/update), registered under their
  `creature_template.ScriptName` through one declarative `scripts!` macro table (the
  `AddSC_*` counterpart) and handed to the world at startup. The map task binds
  instances at spawn load (unbound names WARN — the porting inventory) and lazily on
  first hook for later spawns (pools/events/summons); hooks dispatch from the same
  sites as EventAI (`ai_trigger`), plus text-emote targeting, spell landing, and the
  world tick. `ScriptCtx` is the verb facade (`DoScriptText` over the now-loaded
  `script_texts` table, one-shot emotes, zone-under-attack — a new world-level
  broadcast to the defending faction via `SMSG_ZONE_UNDER_ATTACK`). First batch: the
  13 `guard_*` scripts (plain + Orgrimmar/Stormwind variants with faction-gated emote
  replies and the Windsor salute on spell 20275). **Missing — owners**: CombatAI's
  `creature_spell_list` casting tables (guards melee through the combat engine until
  that system ports); the remaining ~280 bound script names land in batches (instance
  scripts with their instances).
- **M5 batch 2: npc_chicken_cluck + mobs_spitelashes (2026-06-12)**: the chicken
  (111 spawns; /chicken 1-in-50 befriends + flags questgiver for 20 s, /cheer with
  quest 3861 complete reopens; `ScriptCtx` grew `set_faction`/`set_npc_flag`/
  `npc_flags`/`quest_status`, and `dispatch_script` a re-entrancy guard) and the five
  Spitelash naga (247 spawns, `scripts/kalimdor/azshara.cpp`): the shared
  `m_aSpitelashAbility` rotation table (per-entry timers, one ability per update, the
  timer re-armed only on a started cast) and the Fragmented Magic (9364) polymorph
  backfire (Polymorph 118/12824/12825/12826 from a quest player arms a 5 s morph that
  trigger-casts 28406 — summons the Polymorph Clone through the M4.m wild-summon
  pipeline — and force-despawns). New `ScriptCtx` combat verbs, each over existing
  engine state: `victim` (the `CombatState` target doubles as the
  `SelectHostileTarget()` gate), `cast` (`DoCastSpellIfCan`'s in-flight gate over
  `begin_creature_cast`), `cast_triggered` (straight to `execute_cast`),
  `random_attacker` (random live threat-list entry — **no `SELECT_FLAG_IN_LOS`**, the
  engine has no creature-cast LOS filtering anywhere yet), `lowest_hp_friendly`
  (most-missing-health same-faction creature in range — the same-faction idiom `flee`
  already uses, not the full reaction matrix), and `despawn` (`ForcedDespawn` →
  `despawn_creature`'s respawn clock).
- **M5 batch 2: follower movement + npc_rabid_bear + UpdateEntry (2026-06-12)**: ported
  the **follower-movement subsystem** (`FollowMovementGenerator`/`MoveFollow`): a creature
  trails a unit at the pet heel offset (`PET_FOLLOW_DIST` 1.0 / `PET_FOLLOW_ANGLE` π/2),
  repathing past `FOLLOW_RECALCULATE_RANGE` (2.5 yd) drift and snapping past 40 yd. The
  pet "heel" now rides this shared `step_follow` (more faithful than its old hand-rolled
  2.0/π4 offset), and the **linked-FOLLOW** link flag — previously a "motion system
  pending" warning — now follows the master (closes that deferral). `npc_rabid_bear`
  (101 spawns, `scripts/kalimdor/darkshore.cpp`, quest 2118): Bear Capture (9439, once)
  → morph to 11836 + kill credit + follow rescuer + 3-min despawn; in-combat Rabies
  (3150) on top threat. New reusable **UpdateEntry**: `morph_creature` loads the target
  template off-task (reusing `load_summon_template`) and `finish_morph` swaps the fields
  onto the live creature, KEEPING ITS GUID (the vanilla client reads the entry from
  `OBJECT_FIELD_ENTRY`, not the guid) and preserving the health fraction, then
  destroy+recreates it for observers (reuses the verified create writer rather than
  hand-indexing field offsets). New `ScriptCtx` verbs: `morph`, `kill_credit`, `follow`,
  `despawn_after`, `quest_incomplete`. The bear's `MoveInLineOfSight` early-despawn near
  Tharnariun (3701) is ALSO ported (no deferral): a new `move_in_line_of_sight` AI hook
  dispatched from `ai_tick` over a creature's visible units, gated by a
  `reacts_to_sight()` the script overrides (the bear only watches once captured —
  faithful to the `m_uiCheckTimer` gate, and the gate spares the proximity scan for
  every script that ignores sight); new verbs `unit_entry`/`within_dist`. Added a
  `.cast <spell>` GM command (`HandleCastCommand`) to land a spell on the GM's selection
  for testing. Minor deviation: `despawn_after` fires unconditionally vs the C++
  `!IsInCombat` gate (the captured bear is out of combat). **CLIENT-VERIFIED** end-to-end
  on the real 1.12.1 client via `tools/client-harness`: `.cast 9439` on a Darkshore bear
  morphed it to the green friendly Captured Rabid Thistle Bear, fired the quest objective
  (kill credit → 2118), and the bear trailed the player across the zone (follow), no
  crash.
- **M5 batch 2: Triage quest — npc_doctor + npc_injured_patient (2026-06-12)**: the
  coupled pair for quest 6622 (Horde) / 6624 (Alliance). The doctor (Gustaf VanHowzen /
  Gregory Victor) starts the event on quest accept, summons wounded soldiers into the
  infirmary bunks every 10 s, and tallies the run — 15 saved completes, 6 dead fails.
  Each patient lies "dead," bleeds out on its own timer, and on being bandaged (spell
  20804) or dying signals its summoning doctor. New engine pieces: two AI dispatch hooks
  — `on_quest_accept` (from `questgiver_accept_quest`) and `on_notify` (the Rust stand-in
  for one AI invoking another's method, the C++ `dynamic_cast`/`SendAIEvent` pattern);
  `temp_summon_creature` returns the summon's guid (fixed at counter allocation) so the
  doctor tracks each bunk; `ScriptCtx` verbs `summon_at`/`summoner`/`notify`/
  `set_health_pct`/`health`/`drain_health`/`set_unit_flag`/`set_stand_state` (creature)/
  `move_to`/`remove_summon`/`fail_quest`/`complete_quest_event`; creature-side live
  `UNIT_FIELD_FLAGS`/stand-state/health broadcasts, one-shot move-to-point, and
  `Player::FailQuest`. Patients summon with duration 0 so the script owns despawn via
  `remove_summon` (NOT `despawn_creature`, which schedules a respawn). Gate-tested; the
  summon/stand-state/health/move paths reuse already-client-verified writers. **Full
  event NOT field-verified**: the quest-accept dialog + bandaging interaction is not
  reliably drivable through the headless harness (it handles target-enemy + `.cast`, not
  friendly-NPC-click + multi-step gossip/quest dialogs); confirm by playing (accept Triage
  from the doctor, bandage the soldiers) or with future scripted-accept test tooling.
  Added a `.quest start <id>` GM command (fires the accept script on the selection) to
  ease that. **Two bugs found in manual field testing + fixed**: (1) patients spawned
  standing — `creature_stand_state` broadcast `UNIT_FIELD_BYTES_1` but didn't persist it,
  so the patient's own create (built right after the reset laid it down) re-emitted the
  default standing state, AND the broadcast itself used the typed `unit_bytes1_update`
  which emits a `UpdateMask::Player` block the client misread against a creature's Unit
  field map (crashing — float `0x3F80001C` read as a pointer). Fixed: `Creature` gains a
  live `stand_state` field that `create_creature` writes, and the broadcast uses the raw
  Unit values path. (2) The triage bandage (item 16991, `spellcharges_1 = -20` = 20 uses)
  was consumed after one heal — `consume_item` only decremented stack count, ignoring
  charges; a multi-charge expendable now loses one charge per use (with an
  `ITEM_FIELD_SPELL_CHARGES` update) and is destroyed only at zero. upstream:
  `Spell::TakeCastItem`. Charges are in-memory (reset on relog — immaterial for a
  single-sitting quest tool; per-instance persistence is a separate DB change).
- **M5 batch 2: npc_lazy_peon + a scripted-motion subsystem (2026-06-12)**: ported
  `npc_lazy_peon` (durotar.cpp, quest 5441 — 14 spawns on map 1) faithfully, including the
  `AwakenPeon` spell script folded into `spell_hit`. The sleeping peon self-casts Lazy Peon
  Sleep (17743, a `MOD_ROOT` aura the engine tracks, so `HasAura` works for both the wake
  reapply and the Awaken gate); a player's Awaken Peon (19938, a dummy) — gated on the sleep
  aura — or its own wake timer rouses it to walk to the nearest lumber pile GO (175784),
  kneel, chop the tree (its single `creature_movement` waypoint), and trudge back to spawn
  to doze again. The required **scripted-motion subsystem** (reusable for escort scripts):
  new `CreatureScript::on_movement_inform(move_type, point_id)` hook + a `move_arrivals`
  schedule + `tick_move_arrivals` dispatch; `scripts::POINT_MOTION_TYPE`/`WAYPOINT_MOTION_TYPE`
  constants (the upstream `MovementGeneratorType` values, shared so the engine and scripts
  branch on the same codes); ScriptCtx verbs `move_to_point` (MovePoint + arrival inform),
  `walk_waypoints` (MoveWaypoint to the path's end), `move_idle`, `nearest_gameobject`
  (`GetClosestGameObjectWithEntry`), `play_sound` (`PlayDistanceSound`), `set_emote_state`
  (`HandleEmoteState` → `UNIT_NPC_EMOTESTATE`), `position`, `set_facing`, `has_aura`,
  `remove_aura`. **Two cosmetic deviations, bounded by engine capability**: the peon always
  *walks* (scripted point-moves are walk-only — `create_point_move` sends `WALK_SPEED`/no
  Runmode; the `SetWalk(false)` player-woken run is not modelled, the state machine is
  unaffected), and `SetFacingTo(spawn)` updates the stored facing only — `set_facing` writes
  `Position.orientation` so the next create is correct, but sends no live turn (the engine
  has no standalone facing spline; the vanilla `MonsterMoveFacingAngle` path is untested
  against the 5875 client and not worth a crash risk for a cosmetic turn, given the #76
  history). Gate-clean; **awaits field verification** (cast Awaken Peon on a Valley of Trials
  peon — the headless harness can drive target + `.cast`, so this one is harness-testable
  like the rabid bear).
- **Morphed creatures revert to their spawn entry on respawn (2026-06-12)**: `UpdateEntry`
  swaps a creature's entry live, but the despawn/respawn paths brought it back still morphed
  — the wild bear/kodo never returned. cmangos reverts via `Creature::Respawn →
  UpdateEntry(m_originalEntry)`. Now `finish_morph` stashes the pre-morph self in
  `morph_origins` (by spawn counter; first morph wins so a chain still returns to the true
  original) and both respawn paths (force-despawn return + post-death respawn) restore it at
  full health. Closes a latent gap `npc_rabid_bear` shipped with (its captured form would have
  respawned captured); needed for the kodo's repeatability. The restored creature reappears at
  the despawn/corpse position, not the DB spawn point (our `Creature.position` is live; minor,
  and the kodo's tame spot is near its wander home anyway).
- **M5 batch 2: npc_aged_dying_ancient_kodo + a native spell-script & gossip-hook subsystem
  (2026-06-12)**: ported the Kodo Roundup (desolace.cpp, quest 5561 — 39 spawns on map 1):
  `npc_aged_dying_ancient_kodoAI` + its `GossipHello` + the `KodoKombobulator` spell script
  (18153). A player's Kodo Kombobulator calms a wild kodo (4700/4701/4702) → it buffs the
  player (18172), morphs to the tamed kodo (11627, via the morph-revert above), self-buffs
  (18377), and follows; led to Smeed (11596) it stops, greets, and opens its gossip; talking
  grants the talk credit (11627) and despawns it; a kodo left 60s reverts to wild. **New
  subsystems**: (1) a **native `SpellScript` arm** — `scripts::SpellScript` (`check_cast`
  → `CastDenied` → wire reason; `on_effect`, ctx centred on the spell's target), bound by
  spell id in the `ScriptRegistry` (the `RegisterSpellScript`/`spell_script_names` pairing
  collapsed into a code binding, since no `spell_script_names` table is loaded); dispatched
  from `begin_cast` (`OnCheckCast`) and the `dummy_effect`/`script_effect` tails
  (`OnEffectExecute`). (2) a **gossip-hello hook** — `CreatureScript::on_gossip_hello` (same
  name binding as the AI, like the C++ `pGossipHello`), dispatched at the top of `gossip_hello`;
  returns whether to skip the default menu. New verbs: `unit_has_aura`/`remove_unit_aura`
  (arbitrary unit). **Adaptation**: the C++ casts a dummy gossip spell (18362) on itself
  purely to notify its own `SpellHit`; our re-entrancy guard blocks a cast→spell_hit
  round-trip on a checked-out script, and the spell is a no-op self-signal, so that `SpellHit`
  (stop + open gossip + arm the 60s timer) is inlined into `move_in_line_of_sight`. The `.cast
  18153` GM path runs `OnEffectExecute` (it bypasses `begin_cast`, so it skips `OnCheckCast`)
  — the tame→morph→follow core is harness-testable; the lead-to-Smeed + gossip-credit tail
  needs manual play. Gate-clean; **awaits field verification**.
- **M5 batch 2: npc_corrupted_furbolg (Blackwood furbolgs) + native event-script & GO-use
  arms (2026-06-12)**: ported the Darkshore Blackwood Warrior/Totemic (2168/2169, 27 spawns,
  darkshore.cpp) — both share `npc_corrupted_furbolgAI`, the combat half (Thunder Clap 8078 /
  Healing Ward 5605 / Battle Stance 7165 / flee at 15%) plus the food-purification sequence,
  with `event_purify_food` (event 3938) and `go_furbolg_food` (the Blackwood food stores
  175329/330/331). **New subsystems**: (1) a **native event-script arm** — `scripts::EventScript`
  (`process`), bound by event id, dispatched from the existing `SEND_EVENT` (effect 61) handler
  alongside the dbscript path; the player's "Purify and Place Food" (spell 16072: SUMMON_OBJECT
  175336 + SEND_EVENT 3938) raises it. (2) a **native GO-use arm** — `scripts::GoUseScript`
  (`on_use`), bound by gameobject entry, dispatched from `gameobject_use`. Both run against a
  new **`EventCtx`** (source/target + map verbs: `creatures_near_source`, `nearest_creature`,
  `summon_near_source`, `notify`, `start_attack`, `in_combat`, `is_alive`, `can_attack_source`).
  New ScriptCtx verbs: `wander_around` (MoveRandomAroundPoint), `set_react_state`, `stop_combat`,
  `flee` (DoFlee), `health_pct`, `faction`. The `scripts!` macro gained `events {}`/`go_uses {}`
  sections. **Adaptations** (all documented in-code): the SEND_EVENT carries no GO target, so
  the event centres on the player (`source`) and the furbolg finds the placed food GO (175336)
  itself — that GO is summoned at the player's front = upstream's `bowlCoords`, so co-located;
  the furbolg-specific `SeekPurification(isFirst, bowl)` cross-AI call is collapsed to
  `on_notify` with leader/follower codes (the leader = the list's last element, per the C++
  `furbolg == furbolgs.back()`); `TEMPFACTION_RESTORE_COMBAT_STOP` is a script-tracked original
  faction restored on revert; `EVENT_FURBOLG_RESET` (EnterEvadeMode + MoveTargetedHome) is a
  faction/flag restore + fresh `reset()` (no precise reposition-to-spawn); Thunder Clap's
  random-melee target select is the existing victim-exists gate (no melee-range filter — the
  engine-wide gap). Gate-clean (4 new timer tests); **awaits field verification** (loot a
  Blackwood food store to rouse a warrior; use Purify and Place Food near furbolgs to purify).
- **M5 batch 2: escort_ai base + npc_therylune (2026-06-12)**: ported `npc_escortAI` (the base
  class 36 scripts derive from) as an engine-side runtime — we compose, not inherit. New:
  `entities::load_escort_waypoints` (the `script_waypoint` table, `pathid = 0`, keyed by entry);
  an `escorts: HashMap<guid, Escort>` runtime + `tick_escorts`/`advance_escort` (a StartDelay →
  Moving → Waiting phase machine that walks the path leg by leg, fires the `waypoint_reached`
  hook on arrival, holds at each point's `waittime`, despawns at the path's end, resumes after
  combat, and fails the quest + despawns if the player leaves `MAX_PLAYER_DISTANCE` = 66yd);
  `CreatureScript::waypoint_reached`/`waypoint_start` hooks; `ScriptCtx::start_escort`/
  `escort_player` verbs. A dying escort fails its quest in `kill_creature`
  (`npc_escortAI::JustDied`). A temp escort faction restores to the pre-escort faction on every
  end path (`end_escort_despawn` + the death path) so the respawn is normal
  (`TEMPFACTION_RESTORE_RESPAWN`, captured at `start_escort` before the script swaps it). First
  consumer **npc_therylune** (darkshore.cpp, quest 945): `on_quest_accept` → start escort +
  escort faction 231 + start line; `reset` keeps her `IMMUNE_TO_NPC` (upstream `JustRespawned`);
  `waypoint_reached(18)` → `complete_quest_event` (the existing `RewardPlayerAndGroupAtEventExplored`
  verb), `(20)` → farewell line. **Deviations** (documented): the escort always walks
  (`SetRun` is cosmetic — scripted moves are walk-only) and combat-return walks straight back to
  the current waypoint rather than re-pathing. Combat-ability escorts (`UpdateEscortAI`) reuse the
  existing `update` hook when the first fighting escort is ported. Regenerated the `.sqlx` cache
  for the new query. Gate-clean; **awaits field verification** (accept Therylune's Escape; she
  walks you to the camp). The sprite darter (which also needs the batch-4 map-script subsystem)
  stays deferred.
- **M5 batch 2: npc_garments_of_quests (2026-06-12)**: the five "Garments of …"
  priest-quest patients (5 spawns, maps 0+1: Sentinel Shaya 12429 / Guard Roberts 12423 /
  Mountaineer Dolf 12427 / Grunt Kor'ja 12430 / Deathguard Kel 12428;
  `scripts/world/npcs_special.cpp` `npc_garments_of_questsAI`, quests
  5621/5624/5625/5648/5650). One shared AI: `reset` kneels the patient at 70% health with
  `UNIT_FLAG_PVP` (the classic-only flag; the template's regen is off); `spell_hit` —
  Lesser Heal R2 (2052) stands him up + common thanks line, then Fortitude R1 (1243) earns
  the per-entry thanks and the credit (upstream `TalkedToCreature` lands on the same
  objective counter as `quest_credit`, so `kill_credit` covers it); `update` counts the
  5 s run-away timer (held in combat, re-armed at 30 s like upstream) and runs him off
  along his 2-point `script_waypoint` path. Engine: the escort runtime now supports the
  null-`pPlayer` `Start` — `Escort.player` is `Option<ObjectGuid>` (no player-range check,
  no quest fail when `None`; `ScriptCtx::start_escort` takes the `Option`), plus a
  `unit_exists` verb (the `Map::GetPlayer` null-check; a vanished healer re-kneels via the
  inlined `EnterEvadeMode → Reset`). **Field-verified (2026-06-12, quest 5648 Kor'ja)**:
  kneel at 70%, heal → stand + thanks, Fortitude R1 → thanks + talk-to credit → quest
  complete; a higher-rank Fortitude correctly does nothing (exact-rank gate — and note
  PW:Fortitude R1 is trainer-bought in vanilla, not a starting spell). The run-off walk
  (the unattended escort) is confirmed too; only the goodbye line went unobserved (same
  `script_text` path as every verified script). (Field-debug detour: the
  client's "..." names + "Invalid target" were its per-process query cache wedged by
  server restarts — client relaunch clears it; selections/queries traced clean.)
- **Engine: item random properties ("of the …" suffixes) (2026-06-14)** — built on the enchant
  infra. An item with `item_template.RandomProperty` rolls an `ItemRandomProperties` id once at
  creation (`entities::roll_random_property` — a chance-weighted pick from `item_enchantment_template`),
  persisted on a new `item_instance.randomprop_id` column (migration **0024**) and carried on
  `OwnedItem.random_prop`. The property's up-to-five enchants are resolved (new
  `Dbc::random_property_enchants` + `ItemRandomProperties.dbc` now loaded) and folded — together with
  any permanent enchant — into the item's cached `enchant_stats`/`enchant_resistances`
  (`item_extra_bonus`), so they apply to the wearer's stats. The create-object carries
  `ITEM_FIELD_RANDOM_PROPERTIES_ID` (the client shows the suffix + bonus). Resolved on enter and at
  loot-store; a traded item keeps its property.
- **Engine: bank bags (2026-06-14)** — extends the equipped-bag work to the bank side (bag slots
  63–68). `send_bag_contents` now links *every* bag (it filters on `container_slots`, not the 19–22
  range), so bank-bag contents display; `bank_space` (auto-deposit) returns `(bag, slot)`, stacks
  onto core-bank or bank-bag stacks, and falls back from the core bank to a free bank-bag slot. Drag
  into/out of bank bags already worked through the bag-aware `move_item`/`placement_allowed`.
- **Engine: agility→crit & dodge from cmangos formulas (2026-06-14)** — supersedes the earlier
  flat-1%/20 stand-in. Vanilla cmangos hardcodes these (no `gt*` GameTable DBC needed): `combat`
  gained `crit_from_agility(class, level, agility)` and `dodge_from_agility(...)` — both
  `agility / classrate`, where `classrate` linearly interpolates per-class level-1→60 coefficients
  (`Player::GetMeleeCritFromAgility` / `GetDodgeFromAgility`, Player.cpp) — plus `base_dodge_percent`
  (the static `PLAYER_BASE_DODGE` table, StatSystem.cpp). `melee_side` now derives the attacker's
  `crit_chance` and the victim's new `base_dodge` from these (effective/worn-gear agility); the hit
  table's dodge band uses `base_dodge` in place of the old flat 5. Parry/block bases keep the flat 5
  (they are not agility-derived in vanilla). No remaining data-block in the agility→avoidance path.
- **Engine: stat→vitals derivation (stamina→health, intellect→mana) (2026-06-14)** — the first
  layer of the stat-derivation system. `Player` keeps the raw class bases `base_health`/`base_mana`
  (`GetCreateHealth`/`GetCreatePowers`); `recompute_max_vitals` (called from `refresh_aura_modifiers`,
  so it fires on equip / enchant / aura change / level-up) re-derives max health = `base_health` +
  `stat_bonus(effective stamina, 10)` and, for mana classes, max mana = `base_mana` +
  `stat_bonus(effective intellect, 15)` (the first 20 points 1:1, then ×10 / ×15 — upstream
  `GetHealthBonusFromStamina`/`GetManaBonusFromIntellect`), clamps current down only if the max
  shrank, and sends the new vital fields (`update::max_vitals_update`). So +Stamina gear/enchants now
  actually raise the health bar. (The agility→crit/dodge derivation, which needs the combat-rating
  DBC tables, remains a later layer.)
- **Engine: equipped-bag inventory (2026-06-14)** — lifts the engine-wide backpack-only limitation.
  Items inside equipped bags now display (the login create emits the bag-contained item objects with
  `ITEM_FIELD_CONTAINED` = the bag, and a new `update::container_slot_fields` raw update links each
  bag's `CONTAINER_FIELD_SLOT_*`; `send_bag_contents` resends the links after any change). `move_item`
  is bag-aware (`valid_container` + a `(bag, slot)` `placement_allowed` that bans nested bags and
  bounds the slot; the move updates both endpoints' `bag`/`slot`, then `refresh_after_move` re-sends
  built-in inv fields and/or relinks bags); `merge_stacks` handles bag endpoints. Free-slot search
  (`first_free_slot`) and loot/give storage (`finish_loot_store` + `new_bag_item_update`) fall back
  to equipped bags when the backpack is full. Persistence already keyed on `(bag, slot)`. (Follow-up
  2026-06-14: the auto-store conveniences are now bag-aware too — `autostore_bag_item` stores into a
  chosen equipped bag via `first_free_in_container`, and `inventory_space` (bank-withdraw / generic
  store) stacks anywhere and falls back to bags via `first_free_slot`.)
- **Phase 2 (full parity): enchant-through-trade (2026-06-14)** — completes the trade subsystem now
  that the permanent-enchant effect exists. An enchant cast at an item in the partner's non-traded
  trade slot (`try_trade_enchant`) is held on the caster's `TradeData::spell` (shown via the
  extended frame's `spell_on_lowest_slot`) instead of enchanting immediately; on completion
  `apply_trade_enchant` resolves the spell's `ENCHANT_ITEM` misc value and lays the enchant on the
  partner's item (which stayed with them). Changing the non-traded slot drops the pending enchant
  (`clear_trade_spells`, mirroring `TradeData::SetItem`'s `SetSpell(0)`). upstream:
  `HandleAcceptTradeOpcode`'s `my_spell`/`his_spell` path.
- **Engine: gear stat bonuses + permanent item enchant (2026-06-14)** — closing two interlocked
  dependency-blocks. (1) **Gear stats**: worn items now apply their `item_template`
  `stat_type/value` (folded onto the five attributes) and `*_res` resistances. `OwnedItem` carries
  `bonus_stats` + `resistances` (loaded for both the inventory and loot paths); `Player::
  equipped_stats`/`equipped_resistances` sum base + gear (+ enchant), and these feed the displayed
  unit fields, the agility-armor term, and melee attack power. `refresh_aura_modifiers` re-derives
  stats/armor/AP/resistances from the gear-inclusive base, fired on every equip change; the
  create-object carries them at login. (Fixes the long-standing "gear gives no stats" gap. The
  stamina→health / intellect→mana / agility→crit *derivations* remain a separate stat-derivation
  layer.) (2) **Permanent enchant** (`SPELL_EFFECT_ENCHANT_ITEM`, 53): a new
  `enchant_item_permanent` sets the perm slot, resolves the `SpellItemEnchantment.dbc` stat /
  resistance / damage effects (new `Dbc::enchant_effects`) and caches them on the item
  (`enchant_stats`/`enchant_resistances`, so the aggregate needs no DBC at read time), writes the
  `ITEM_FIELD_ENCHANTMENT` perm field, recomputes worn stats, and persists (`perm_enchant_id`,
  migration **0023**). Loaded perm enchants are re-resolved on enter; weapon-damage enchants ride
  the existing combat damage path. 2 unit tests (stat fold, enchant winner reuse). This unblocks
  enchant-through-trade (wired next).
- **Phase 2 (full parity): guild charters / petitions (2026-06-14)** — the retail guild-creation
  flow (`game/Entities/PetitionsHandler.cpp`), completing the guild subsystem. New `vanilla.petition`
  + `petition_sign` tables (migration **0027**); the charter is a real inventory item (entry 5863)
  whose guid keys the petition, so the client addresses it by that item guid. New
  `crates/world-core/src/petition.rs`: constants, DB CRUD, and the typed wire builders (showlist /
  query response / show-signatures). Handlers run on the map task (player + petitioner NPC + charter
  item are map-local) with async DB; cross-player notices (offer / sign-result / decline) route
  through a new generic `WorldCommand::RouteToPlayer`; turn-in hands off via
  `WorldCommand::TurnInPetition` (oneshot reply) to the guild registry, which founds the guild with
  the owner as guild master and the signers as members (offline signer roster data read from the
  character row via `entities::guild_member_data`). Ported: showlist, buy (charge 10s + store charter
  + BoP/in-guild gates), query, show-signatures, rename, offer, sign (self / in-guild /
  already-signed-by-account / max-9 gates), decline, turn-in (≥9 signatures → create guild, destroy
  charter, delete petition). 3 unit tests. **Awaiting a field test.** Documented divergences: the
  guild-name-taken check happens at turn-in (registry-authoritative), not at buy; the tabard-designer
  NPC sub-flag and the offer/sign faction gates are not enforced; turn-in reuses the shared
  `PetitionResult` codes numerically (Ok=0; AlreadySigned=1 → already-in-guild; AlreadyInGuild=2 →
  need-more-signatures).
- **Phase 2 (full parity): auction house (2026-06-14)** — the second DB-backed subsystem, built on
  mail (`game/AuctionHouse/AuctionHouseMgr.{h,cpp}` + `AuctionHouseHandler.cpp`). New `vanilla.auction`
  table (migration **0026**, which drops the empty 1:1 transpiled artifact and creates a hand-designed
  schema); the listed item stays in `item_instance` (no `character_inventory` row) until the auction
  resolves into a mail attachment — every payout reuses the mail subsystem. New
  `crates/world-core/src/auction.rs`: the `HouseType` pool, the deposit/cut/out-bid formulas (vanilla
  faction-house rates — 15% deposit, 5% cut, 5%/min-1c out-bid; `AuctionHouse.dbc` is not in our DBC
  set), the DB CRUD, and the typed `AuctionListItem` builder. The map task orchestrates the handlers
  (player + auctioneer NPC + inventory are map-local) with async DB I/O; a 60 s sweep in the world
  registry loop resolves expired auctions and lights online recipients' mail icons. Ported: hello,
  sell (deposit + BoP/quest/duration gates), place-bid (incremental bid + buyout; raising your own bid
  pays the difference; the previous bidder is refunded by mail), remove/cancel (owner pays the cut +
  refunds the bidder, item mailed back), list-owner, list-bidder, list-items (name + level-range
  search), and the sold/expired sweep (sold → proceeds to seller + item to winner; unsold → item back,
  all by mail). 7 unit tests. **Awaiting a field test.** STILL ABSENT: the neutral goblin (cross-
  faction) house — the pool is keyed off the player's faction; the quality/category/usable search
  filters (the quality field has no "any" sentinel the typed enum can carry); the bidder/owner/removed
  UI notification packets (the mails + `SMSG_RECEIVED_MAIL` carry the actual money/item).
- **Phase 2 (full parity): mail (2026-06-14)** — the first DB-backed player-to-player subsystem
  (`game/Mails/Mail.{h,cpp}` + `MailHandler.cpp`). Recipients are usually offline, so there is no
  in-memory model: the new `vanilla.mail` table (migration **0025**) is the source of truth, queried
  on each mailbox interaction. A vanilla mail holds one item, which stays in `item_instance` (owner
  reassigned to the receiver on send) with no `character_inventory` row until taken. New
  `crates/world-core/src/mail.rs` owns the model + persistence (count/insert/load/mark-read/clear-
  money/clear-item/delete) + the typed `SMSG_MAIL_LIST_RESULT` builder; `entities.rs` gains
  `find_character_by_name` (offline lookup), `detach_item_to_mail` (send), `attach_mail_item` (take,
  preserving the instance's guid/durability/enchant/random-property). The map task orchestrates the
  handlers (player + mailbox GO + inventory are map-local) with async DB I/O, and a new
  `WorldCommand::MailDelivered` lights an online recipient's mail icon (`SMSG_RECEIVED_MAIL`). Ported:
  send (30c fee, item/money/COD, self/faction/cap-100/funds/attachment gates, BoP+quest rejected),
  get-list, mark-read, take-money, take-item (COD paid back to the sender as a fresh mail), delete
  (refused for COD), return-to-sender, item-text (body) query, query-next-mail-time, mailbox GO
  (`GAMEOBJECT_TYPE_MAILBOX` = 19, client-driven). Delivery delay is the faithful 1 hour
  (`DELIVERY_DELAY_SECS`); expiry 3 days COD / 30 days else. 3 inbox-builder unit tests. **Awaiting a
  field test.** STILL ABSENT: mail attachment expiry-return sweep (expired mail is not auto-purged
  yet), mail templates (`MailTemplate.dbc`), create-text-item (copy body to a letter item),
  multi-item mail (TBC+ only; vanilla is single-item).
- **Phase 2 (full parity): group loot roll (2026-06-13)** — the last open party-subsystem piece
  (`game/Loot/LootMgr.cpp` `GroupLootRoll`). Under Group / Need-Before-Greed loot, taking a
  threshold+ (quality ≥ the group's loot threshold) item from a corpse now starts a roll instead of
  giving it: the map learns the group's loot method + threshold (carried on the extended
  `SetGroupRoster` fan, re-fanned when `CMSG_LOOT_METHOD` changes it), gathers the eligible members
  near the corpse, and sends `SMSG_LOOT_START_ROLL`. `CMSG_LOOT_ROLL` records each need/greed/pass
  (rolling 1–100 for need/greed), echoes it with `SMSG_LOOT_ROLL`, and once everyone has voted (or
  the 60 s timer lapses, un-voted = pass) resolves with the pure `loot_roll_winner` (need beats
  greed, highest roll wins, ties to the earliest voter): `SMSG_LOOT_ROLL_WON` + award, or
  `SMSG_LOOT_ALL_PASSED` leaving the item free-for-all. Below-threshold items and the other loot
  methods keep the direct-take path. 3 unit tests on the winner rule. The parties/raids subsystem is
  now complete. **Awaiting a two-client field test.**
- **Phase 2 (full parity): group loot methods (2026-06-14)** — completes the shared-loot
  distribution around the roll (`game/Loot/LootMgr.cpp` `GetSlotTypeForSharedLoot`, the `Loot::Loot`
  group branch, `SendGold`, `HandleLootMasterGiveOpcode`). Each corpse captures a `LootContext` at
  loot-generation: the method in force, the eligible owners (near + alive), and a round-robin current
  looter that rotates through the owners per corpse (per-map pointer keyed by group id — a documented
  divergence from the cross-map `Group::m_currentLooterGuid`, justified since eligibility already
  implies same-map). The loot window is rendered per viewer via the new pure `loot::shared_slot_type`
  (NORMAL/VIEW/MASTER or hidden): **FFA** all-takeable; **round-robin** current-looter-only until
  release; **group/NBG** below-threshold round-robin + at/above auto-rolled (view-only while rolling,
  rolls now start at generation, not lazily on click); **master** below-threshold round-robin +
  at/above `LOOT_SLOT_MASTER`, assigned by `CMSG_LOOT_MASTER_GIVE` with `SMSG_LOOT_MASTER_LIST` on
  open (an absent master downgrades that corpse to group loot). `CMSG_LOOT_MONEY` splits gold evenly
  among owners with per-owner `SMSG_LOOT_MONEY_NOTIFY`. `store_loot_item` gates on the viewer's slot
  type. `SetGroupRoster` fan extended with master + group id. 5 unit tests on the slot-type policy.
  **Awaiting a two-client field test.**
- **Phase 2: social/guild parity follow-ups (2026-06-13)** — closing the gaps the first passes
  left: **trade** now merges traded stackables onto the receiver's existing partial backpack stacks
  (and removes-all-then-stores, the way `moveItems` does, so a vacated slot can receive an incoming
  item); **duels** enforce `AREA_FLAG_DUEL` (no dueling in cities — new `Dbc::area_allows_dueling`)
  and ignore-list suppression (the `Player` now carries its ignore list, set at login); **guilds**
  count distinct accounts in `SMSG_GUILD_INFO` (account id threaded `Player`→`OnlinePlayer`→
  `MemberSlot`, persisted in `guild_member`) and support the tabard/emblem vendor
  (`MSG_SAVE_GUILD_EMBLEM`: the map verifies a `UNIT_NPC_FLAG_TABARDDESIGNER` vendor + leadership +
  the 10g fee, then `GuildRequest::SetEmblem` stores it). Remaining genuine dependency-blocks (not
  trade/duel/guild skips): equipped-bag storage (the inventory engine is backpack-only everywhere),
  enchant-through-trade (waits on the permanent item-enchant effect from the unported enchanting
  profession), and the guild event log (no vanilla opcode — the inviter-for-decline it backs is
  already handled directly).
- **Phase 2 (full parity): Guilds (2026-06-13)**: the guild subsystem (`game/Guilds/{Guild,
  GuildHandler}.cpp`). A new pure `crates/world-core/src/guilds.rs` holds the model (`Guild`,
  `RankInfo`, `MemberSlot`, rank rights, the five default ranks) and the `GuildRegistry` (server-wide
  table + player→guild / invitee→offer indices + dirty-set). Like parties and channels, guilds live
  in the **world registry** (cross-map), driven by `WorldCommand::Guild` → `handle_guild_request`,
  which resolves names against the online directory and fans the typed packets (the vanilla
  `SMSG_GUILD_{ROSTER,EVENT,COMMAND_RESULT,QUERY_RESPONSE,INFO,INVITE}` all exist in the typed
  crate; only `SMSG_GUILD_DECLINE`, absent for vanilla, is hand-serialized). The ~20 opcodes route
  from the server: create/query/invite/accept/decline/info/roster/promote/demote/public+officer
  notes/leave/remove/disband/leader/MOTD/info-text/rank/add-rank/del-rank, plus guild + officer chat
  (`CMSG_MESSAGECHAT` Guild/Officer). Rights are enforced per rank (invite/remove/promote/demote/
  notes/MOTD/chat-speak), rank-ordering is checked on promote/demote/remove, and ranks stay bounded
  5–10. The player's `PLAYER_GUILDID`/`PLAYER_GUILDRANK` unit fields are set at login (from the
  registry) in the create-object and updated live via a new `MapCommand::SetGuild` fanned to every
  map (`update::guild_fields_update`). Persistence: migration **0022** (`guild`/`guild_rank`/
  `guild_member`), `load_guilds` at startup, `persist_guild`/`save_guild` on the dirty set (mirroring
  the groups persistence). Login broadcasts `GE_SIGNED_ON` + refreshes member stats; logout the
  reverse. `/who` now shows the guild name. 5 unit tests on the model. **Not ported** (noted): the
  guild event log, the emblem/tabard vendor (`MSG_SAVE_GUILD_EMBLEM`), the `AREA_FLAG`/account-count
  niceties. **Awaiting a two-client field test.**
- **Phase 2 (full parity): Duels (2026-06-13)**: the duel subsystem (`game/Combat/DuelHandler.cpp`
  + `Player::DuelComplete`/`CheckDuelDistance`/`UpdateDuelFlag` + `Spell::EffectDuel`). Map-local,
  combat-coupled. A new `SPELL_EFFECT_DUEL` (83) arm in `apply_world_effects` plants the duel-flag
  game object at the midpoint (its guid is deterministic from the reserved spawn counter, so the
  arbiter fields + `SMSG_DUEL_REQUESTED` go out synchronously while the template loads async through
  the existing `TempObjectArrived` path), sets `PLAYER_DUEL_ARBITER` on both via the new
  `update::duel_fields_update`, and records a `Duel` on the map task (keyed by initiator;
  participants resolve through `duel_of`). `CMSG_DUEL_ACCEPTED` starts the 3 s `SMSG_DUEL_COUNTDOWN`;
  `tick_duels` flips the duel live (setting `PLAYER_DUEL_TEAM` 1/2) and then enforces the 50/40-yd
  out-of-bounds band from the flag (`SMSG_DUEL_OUTOFBOUNDS`/`_INBOUNDS`, 10 s grace → flee). The
  killing blow is intercepted in `apply_damage`: a hit from the duel opponent (or its pet/guardian)
  that would drop a duelist to ≤1 HP instead pins them at 1 and ends the duel (`SMSG_DUEL_COMPLETE` +
  `SMSG_DUEL_WINNER` broadcast); a real death by a third party interrupts it. `CMSG_DUEL_CANCELLED`
  forfeits (live) or interrupts (pending); logout tears the duel down. No auto-heal at the end
  (faithful — the loser sits at 1 HP and regens). **Limitations** (NEED_TESTING): the
  `AREA_FLAG_DUEL` location gate and ignore-list suppression are not enforced. **Awaiting a
  two-client field test.**
- **Phase 2 (full parity): Trade — player-to-player trading (2026-06-13)**: the trade subsystem
  (`game/Trade/TradeHandler.cpp`). A new pure `crates/world-core/src/trade.rs` holds the per-side
  offer (`TradeData` — items by slot, money, accepted) and the `SMSG_TRADE_STATUS_EXTENDED`
  serialization (the typed crate *does* carry the vanilla trade messages, so no hand-rolled wire).
  Trading is **map-local** — both players within `TRADE_DISTANCE` (11.11y) on one map — so the state
  lives on the map task as a pair of `TradeData` (mirroring `Player::m_trade`), driven by ten new
  `MapCommand`s / `MapHandle` methods routed from the trade opcodes. `initiate_trade` validates the
  pair (alive/range/faction/not-busy) and opens both sides; `set_trade_item`/`clear_trade_item`/
  `set_trade_gold` build each offer, clear both Accepts (`BackToTrade`), and push the partner an
  extended window update; `accept_trade` re-checks range + money and, once both have accepted, runs
  `complete_trade` — a can-store check on both inventories, then the atomic item + gold swap
  (`move_traded_item` transfers each item via the new `entities::transfer_item`, which moves the
  `item_instance` ownership + `character_inventory` placement in one transaction; `apply_trade_money`
  swaps and persists the coin). Cancel/busy/ignore tear both sides down (`trade_cancel`), and a
  logging-out player's open trade cancels for the partner (hooked in `drop_session_state`). 3 unit
  tests. **Limitations** (noted in NEED_TESTING): receive-side storage is backpack-only and does not
  merge onto partial stacks; item-applied enchants in the non-traded slot are not implemented.
  **Awaiting a two-client field test.**
- **Phase 2 (full parity): Groups — core party formation (2026-06-13)**: the first slice of the
  party/raid subsystem (ADR 0006's phase 2 begins). A new pure `crates/world-core/src/groups.rs`
  carries the model — `Group` (roster, leader, loot rules), `GroupKind` (party/raid), `LootMethod`,
  and `GroupRegistry` (the server-wide table + the player→group and invitee→offer indices) — with
  the roster ops (form, add/remove with leader handoff, invite/accept/decline/leave with
  dissolve-below-two). The roster wire packet **`SMSG_GROUP_LIST` is hand-serialized** to the
  verified 1.12.1 layout (the typed crate has no vanilla variant), per-recipient, byte-tested. The
  registry **lives in the world registry** — the cross-map single owner, beside the chat channels
  and whisper directory — so an invite reaches a member on any continent; `WorldCommand::Group` →
  `handle_group_request` resolves names against the live online directory (same-faction only) and
  fans the packets each outcome implies (`SMSG_GROUP_INVITE` / `_LIST` / `_DECLINE` / `_DESTROYED`).
  The four party opcodes (`CMSG_GROUP_INVITE`/`_ACCEPT`/`_DECLINE`/`_DISBAND`) route from the server
  to `WorldHandle::group` (like whispers). 16 unit tests (roster ops + the two roster-packet
  layouts). **Awaiting a two-client field test** (the recipe is in NEED_TESTING). Pending slices:
  party-member stats (health/position in the frame), loot method + rolls, shared XP/quest credit,
  raid conversion + subgroups, and persistence.
- **M5: Scourge Invasion finish — persistence + the rune economy (2026-06-13)**: the two tail
  pieces that close the event out. **Persistence:** a `scourge_invasion` row in
  `vanilla.world_event_state` stores the long-term progress — whether the event runs, the defended
  tally (which drives the milestone tiers), and the last zone attacked — reusing the generic
  columns (`phase`←state, `killed_bosses`←battles won, `timer_ms`←last attack zone). In-progress
  attacks are intentionally not resumed (the per-zone `ResumeInvasion` spawn machinery is
  upstream-incomplete); on load an enabled invasion re-arms its timers fresh. `load_world_state`
  restores it; `spawn_scourge_invasion_save` upserts on the `.scourge` toggle and on a defended
  zone. Regenerated the `.sqlx` cache. upstream: `WorldState::Save/Load(SAVE_ID_SCOURGE_INVASION)`.
  **The rune economy:** a standing Necrotic Shard's camp now throws Scourge minions at the players
  — a capped top-up (≤4 nearby, one every 10 s, cycling Ghoul Berserker 16141 / Spectral Soldier
  16298 / Skeletal Shocktrooper 16299). Each minion already carries its own `creature_ai_scripts`
  (EventAI) abilities and drops Necrotic Runes from loot, so they fight and feed the ritual with no
  extra code — minions → runes → Cultist Engineer ritual, organic at last. Simplified from
  upstream's invisible finder → spawner → camp-type chain to a direct top-up (documented).
  **Scourge Invasion is now complete end to end and durable.** Only per-AI cosmetics remain (storm
  weather, formation-follow, guard auto-aggro, the city yells).
- **M5: Scourge Invasion content slice 4 — the capital-city raids (2026-06-13)**: the two city
  attack timers (Stormwind 1519 / Undercity 1497, both map 0) now drive Pallid Horror raids,
  completing the SI content cascade. **Driver/model (4a):** a new `CityAttack` model
  (`CITY_ATTACKS` — the pallid spawn points from the `ScourgeInvasionData` ctor + each city's
  crystal spell + its `SI_TIMER_MAX` slot 6/7); `enable()` now arms all eight countdowns;
  `orchestrate_scourge_invasion` handles a fired city timer by summoning a random Pallid Horror
  (16394) / Patchwork Terror (16382) at a random city point and re-arming the timer for the next
  raid (~52 min, the midpoint of the upstream 45–60 min window, mirroring
  `StartNewCityAttackIfTime`'s immediate re-schedule). **Content (4b):** `PallidHorrorAi`
  (`npc_pallid_horror`, both entries) conjures seven Flameshockers on spawn, radiates Aura of Fear,
  Scourge-Strikes a *creature* victim (the city guards, never a player), bellows a raid yell, and
  on death leaves the city's necrotic crystal (Faint 28699 in Undercity / Cracked 28424 elsewhere)
  and despawns its escort; `ScourgeMinionAi` gained the Flameshocker arm (the script is shared with
  the Shadow of Doom — Flameshocker's Touch on its victim, Flameshocker's Revenge on death).
  Faithful-core; cosmetics omitted (documented in source): the storm weather (no weather subsystem
  yet), the Flameshocker formation-follow, the guard auto-aggro `MoveInLineOfSight`, the
  Bolvar/Sylvanas victory yells, and Damage-vs-Guards. **The Scourge Invasion now runs end to end
  in-world** (`.scourge on` → zone attacks + city raids → clear → defended-tier milestones); the
  remaining tail is flavor (the trash-minion roster + rune drops) and SI persistence.
- **M5: Scourge Invasion content slice 3 — the Cultist / Shadow of Doom ritual (2026-06-13)**: the
  faithful crystal-kill path. A cracked Necrotic Shard now also summons a `CultistEngineerAi`
  (16230) beside the Damaged Necrotic Shard (upstream the cultist arrives on the damaged shard's
  hour-long buttress timer; we place it on the crack so the ritual is reachable without porting
  that timer). The cultist offers a one-option script gossip ("Use 8 necrotic runes and disrupt his
  ritual"); selecting it with eight Necrotic Runes (item 22484) consumes them, conjures a Shadow of
  Doom that turns on the summoner, and undoes the cultist. `ScourgeMinionAi` (the shared
  `scourge_invasion_minion` script, gated to the `NPC_SHADOW_OF_DOOM` arm — the Flameshocker arm is
  the city slice) hounds its victim with Mind Flay + Fear and, on death, collapses the nearest
  Damaged Necrotic Shard by a quarter of the crystal's 42 health (four slain Shadows → the
  death-bolt). **New `ScriptCtx` verbs:** `item_count` / `take_item` (HasItemCount /
  DestroyItemCount), `creature_max_health`, and `deal_damage(target, amount)` (direct damage
  credited to the caster, routed through the death pipeline so a lethal blow fires the target's
  `just_died` — the Shadow's crystal damage is dealt from the Shadow, not self-inflicted from the
  shard's `SpellHit`, because our dispatch forbids the shard re-entering its own hooks).
  **Deliberately omitted — the `DamageTaken` faction-gate** (shard immune to all but same-faction
  damage): in this `CMaNGOS` version it *deadlocks* the clear. It covers both shard forms, yet the
  only crystal damage is this ritual, whose cultist needs a damaged shard that can never exist if
  players cannot crack the player-immune necrotic shard (and the minion `ZAP_CRYSTAL` the header
  comments imply is never actually cast). So the shard stays directly killable and the ritual is a
  faithful *alternative* path to the same death-bolt; the no-heal `HealedBy` and the shard's
  minion-spawner timers (which feed the unreachable chain) are omitted with it. Still pending: the
  trash-minion roster + the Necrotic Rune drops (the ritual is testable now via `.additem 22484 8`),
  and the city-attack (Pallid/Flameshocker) slice.
- **M5: Scourge Invasion content slice 2 + the GameObject-AI hook (2026-06-13)**: the shard layer
  core, and with it the *first end-to-end clearable zone*. **New engine — a GameObject AI**:
  `GameObjectScript` (an `on_spawn` hook, the analog of `GameObjectAI::JustSpawned`), bound by GO
  entry, runs against a new `GoSpawnCtx` (verb: `summon_creature(entry, despawn_ms)` at the
  object's own position). Every natural GO spawn now routes through `MapTask::place_gameobject`
  (load / dormant activation / event placement / spawn-group / respawn), which adds the object and
  fires its AI; the lookup is skipped wholesale when no GO AIs are registered (GM/temp objects keep
  the raw add path). A `gameobjects { }` section was added to the `scripts!` macro. **Content:**
  `GoSummonCircle` (GO 181136 `on_spawn` summons a Necrotic Shard 16136 — the upstream
  `GO_SUMMON_CIRCLE` trap casting `SPELL_CREATE_CRYSTAL` 28344) and `NecroticShardAi` (bound to
  both 16136/16172: the Necrotic Shard cracks into a Damaged Necrotic Shard on death; the damaged
  shard's death casts Soul Revival 28681 and fires the death communique 28351 at the nearest relay
  — the trigger for slice 1's relay → proxy → health chain). **The full loop now runs end to end:**
  zone event → circle → shard → killed → damaged shard → killed → death-bolt → necropolis health →
  three shards → necropolis destroyed → zone repelled. **Simplified damage path (next slice):** the
  shard's `DamageTaken` faction-gate (immune to direct player damage, forcing the Cultist Engineer
  / Shadow of Doom ritual) is not yet ported, so the shard is currently killable directly — which
  is what makes the loop exercisable now. Also pending in that slice: the no-heal `HealedBy`, the
  minion roster + the shard's finder/spawner/camp-type timers, and the Necrotic Rune economy.
- **M5: Scourge Invasion content slice 1 — the necropolis death-bolt chain (2026-06-13)**: the
  *receiving* half of a necropolis camp (`crates/content/src/world_scripts/scourge_invasion.rs`).
  A dying Damaged Necrotic Shard's death communique (28351, a DUMMY carrier) is relayed
  `NecropolisRelayAi` (16386) → `NecropolisProxyAi` (16398) → `NecropolisHealthAi` (16421); each
  link forwards to the nearest next link within 200 y and despawns (one consumed per shard death),
  and the third arrival at the health collapses the necropolis — `si_necropolis_destroyed(zone)`
  + a sweep of the five `GO_NECROPOLIS_*` models + despawn. The chain rides the existing
  `spell_hit` hook (`land_spell` already dispatches it to creature targets) and `cast_triggered` /
  `nearest_creature` / `despawn`; the one new verb is `ScriptCtx::despawn_nearest_gameobject`.
  **Faithful divergence (commented in the source):** upstream bounces each communique through a
  *self-cast* of the zap spell whose armor-reduced 14-damage ticks (×3) kill the 42-hp health NPC,
  with an `m_zapped >= 3 → Suicide` backstop. Our `dispatch_script` forbids a creature re-entering
  its own hooks (the self-cast zap would be dropped), so we count the communique arrivals directly
  — same outcome (three shards → necropolis destroyed) without the HP/armor tuning. **Still in this
  layer (deferred to slice 2 where the shard↔circle link lives):** `NecropolisAI`'s outbound
  communique hub + fall-through teleport, `GoNecropolis`'s storm weather (needs a GO-AI lifecycle
  hook), and the health's 5 s sustain loop (respawn circles/necropolis GOs — needs continent GO
  storage). The chain is inert until the shard layer (slice 2) drives it.
- **M5 engine: the WorldState subsystem — AQ War Effort + Scourge Invasion (2026-06-13)**: a new
  `crates/world-core::world_state` module carrying `game/World/WorldState.cpp`'s two server-wide
  event-state machines, shared across map tasks as `Arc<parking_lot::Mutex<WorldState>>` in
  `ScriptServices`. **AQ War Effort** (slices 3–4): the phase ladder
  (`Disabled → GatheringResources → TransportingResources → GongTime → TenHourWar → Done`) with
  the 30 resource counters, the phase→game-event mapping (120–124), and persistence to a new
  `vanilla.world_event_state` row (loaded at `run_world` startup, upserted on every change; a
  detached 60 s ticker advances the AQ timers + toggles the phase events). `ScriptCtx`
  verbs `war_effort_progress` / `aq_phase` / `aq_transition` / `set_silithus_boss_killed` drive
  it from content (`npc_war_effort`, `npc_silithus_boss`, the Scarab Gong GO 180717). **Scourge
  Invasion** (slices 5a–5c): the pure driver (`ScourgeInvasion` — six staggered zone timers,
  `tick_timers` / `start_invasion` / `necropolis_destroyed` / the `can_start_invasion` guards /
  the defended-tier ladder) and its orchestration in `run_world` (which holds the live map
  handles): a `select!` on the 60 s SI tick calls `orchestrate_scourge_invasion`, opening an
  invasion on each fired zone whose continent is loaded — the zone game event activates (its
  dormant DB spawns appear) and the Mouth of Kel'Thuzad (16995) is summoned at the gate. **New
  engine plumbing**: dynamic game-event start/stop (`MapTask::apply_event` rides the dormant-spawn
  machinery to place/remove a live event's creatures/GOs — `game_events` was schedule-read-only),
  the cross-map summon primitive (`WorldCommand::SummonCreature` routes to the owning map),
  `WorldCommand::SetEventActive` / `SetScourgeInvasion`, and the zone-clear path:
  `ScriptCtx::si_necropolis_destroyed(zone_id)` (a dying Necropolis Health credits its zone —
  decrement, and on the last necropolis stop the zone event + re-arm the attack timer + reconcile
  the milestone events) + `ScriptCtx::zone()` (terrain area → parent zone via `Dbc::area_zone`) +
  `apply_scourge_defended_zones` (mirrors `HandleDefendedZones` — events 96–99 as the victory
  tally crosses 50/100/150, ending the umbrella event 17 at 150). Faithful collapse: the polled
  clear-detection of `HandleActiveZone` becomes event-driven off the necropolis death. **SI
  persistence and the SI content AIs (necropolis/shard/minion/pallid cascade) are the remaining
  slices** — see NEED_TESTING's build backlog.
- **M5 engine: native AuraScript framework + `SPELL_AURA_POWER_BURN_MANA` (2026-06-13)**: closes
  Kazzak's two aura sub-mechanics (the deferral from his AI port). A new `AuraScript` hook type
  (`on_periodic_tick_end` / `on_proc`), bound by spell id in the registry (`bind_aura` /
  `aura_script` / `has_aura_scripts`), the aura-side counterpart of `SpellScript`. The aura engine
  now parses + ticks `POWER_BURN_MANA` (64): each tick drains a mana-class player and deals the
  drained amount as the spell's-school damage. `on_periodic_tick_end` fires after each scripted
  aura's tick; `on_proc` fires from `trigger_procs` for scripted auras whose procflags match the
  event (the scan is skipped when none are registered). New `ScriptCtx::power()` / `is_mana_user()`.
  Content: **MarkOfLordKazzak** (21056 — detonates 21058 at empty mana, clears the mark) and
  **TwistedReflection** (21063 — procs on the marked target taking damage, reflects it as a heal
  21064 on that target, ported literally from the C++ `triggerTarget = victim`). Added an `auras { }`
  section to the `scripts!` macro. Still open (a *different* hook, cosmetic ambient, no quest):
  `TerrordaleHauntingSpirit` #2/#3's `OnInit`/`SetEffectChance` per-effect proc-chance tweak — needs
  a `SpellScript::on_init` + an effect-chance gate in the cast/effect path, deferred as
  disproportionate for two ambient ghost spells.
- **M5: `boss_kazzak` — Lord Kazzak, the Blasted Lands open-world boss (2026-06-13)**: a
  timer-driven combat rotation (Shadow Volley self-nova, Cleave/Void Bolt on the tank, Thunder
  Clap, Mark of Kazzak on a random mana-bearer, Twisted Reflection on a random attacker), the
  3-minute Supreme Mode (Berserk → fast Shadow Volley), Capture Soul on aggro, and the intro/
  aggro/kill/death yells. Pure existing arms (`cast`/`cast_triggered`, `random_attacker` /
  `random_mana_attacker`, `victim`, the yell/kill/death hooks) — no new engine. The intro uses an
  `introduced` flag in `reset` (no respawn-only hook; may repeat on a rare evade). **Known TODO
  (matches upstream "SD%Complete: 90", raid-unverifiable):** Kazzak *casts* Mark of Kazzak (21056)
  and Twisted Reflection (21063), but their `AuraScript` sub-mechanics are not modelled — Mark's
  mana-zero explosion (21058) needs the `SPELL_AURA_POWER_BURN_MANA` (64) periodic, which the aura
  engine does not yet parse/tick, plus an `AuraScript::OnPeriodicTickEnd` hook; Twisted Reflection's
  reflect (21064) needs a dummy-aura `AuraScript::OnProc`. Both are spell-engine subsystems (M4-tier
  aura work), deliberately not built here for a 40-man boss no solo session can verify; surfaced for
  a dedicated pass rather than shipped as a guessed proc. `npc_war_effort` / `scourge_invasion_*` and
  the instance/raid scripts remain (higher-count world-event + dungeon batches).
- **M5: eastern_plaguelands `npc_eris_havenfire` — Balance of Light and Shadow (2026-06-13)**:
  the Terrordale timed wave-defense (quest 7622). One self-contained AI: accepting the quest
  perches 8 Scourge Archers, then chains up to five peasant waves (`11 + waveNo`, 70% injured)
  that flee from spawn to the light, with footsoldiers summoned on a rolling timer to harry the
  priest. Saving (escorting to the light) 50 peasants wins; 15 killed fails. Reuses the summon /
  `move_summon_to` / `summoned_movement_inform` / `on_summon_died` arms; the wave/footsoldier
  clock, the per-wave Blessing of Nordrassil, and the win/fail bookkeeping are script-side. **New
  engine**: `ScriptCtx::nearest_creature_to(anchor, entry, range)` (the foreign-anchored
  `GetClosestCreatureWithEntry`) + `creature_victim(guid)` — the archers each retarget the peasant
  nearest *them* every 2 s, keeping a still-in-range victim. Deviations (noted): abandoned summons
  get a 10-min despawn cap (upstream `TEMPSPAWN_DEAD_DESPAWN` despawns on death); on a win the
  Scourge are despawned but the saved peasants are left ascending. **Deferred (cosmetic, no quest):**
  the two `TerrordaleHauntingSpirit` (#2/#3, spells 23209/23253) effect-chance tweaks — they need a
  `SpellScript::on_init` + per-effect proc-chance gate (`SetEffectChance`), a new hook not worth a
  whole effect-chance subsystem for two ambient ghost spells.
- **M5: western_plaguelands — the Taelan Fordring death event + the Scourge cauldrons (2026-06-13)**:
  four AIs from `western_plaguelands.cpp`. `npc_taelan_fordring` (escort 1842) directs the whole
  "Scarlet Subterfuge" (5862) → "In Dreams" (5944) event as a flattened `aScarletDialogue` ladder
  segmented by the quest turn-in, the cavalier-fight end, escort waypoints 26/56, the 50%-health
  trigger, and cross-AI signals; `npc_isillien` (1840) and `npc_tirion_fordring` (12126) are his
  summons with their own priest/paladin combat kits, steered via `notify`/`on_notify`. The
  `TaelanDeath` spell script (18969) poses Taelan's fake death. `npc_the_scourge_cauldron` (11152)
  is a per-farm proximity summoner keyed on terrain area (199–202 → the four Cauldron Lords).
  **New engine**: `ScriptCtx::area()` (terrain area id, the safe ADT-grid lookup), `unit_position()`
  (move toward a creature — the `GetContactPoint` stand-in), `stop_creature_combat()` (foreign
  `CombatStop`), and the `CreatureScript::on_quest_rewarded` hook (the `pQuestRewardedNPC` callback,
  dispatched from `questgiver_choose_reward`). Faithful cross-AI mapping: Taelan summons Isillien
  (+2 Crimson Elites) and Tirion and signals them START; Isillien executes Taelan on the KILL
  signal and calls Tirion (2 min / <20% HP) back to Taelan; Tirion walks to the body via
  `move_to_point` and reports arrival (100/200) back through `notify`. Adaptations (cosmetic): the
  mount is not modelled (the line still plays); the fake death is a `DEAD` pose without the internal
  aura-state minutiae; actors are posed in place rather than walked to exact home points on reset;
  Tirion's arrival re-syncs the dialogue (the upstream timing race is preserved). The cauldron
  summons its lord at its own spot (upstream's `0,0,0` = the summoner position).
- **M5: stormwind `npc_squire_rowe` + `npc_reginald_windsor` — the Great Masquerade (2026-06-13)**:
  the single largest scripted event in classic (quests 6402 "Stormwind Rendezvous" → 6403 "The
  Great Masquerade"). Squire Rowe (escort path 17804) signals Marshal Windsor, who is summoned,
  rides in, and hands over 6403; accepting it runs Windsor's ~460-line AI (escort path 12580): the
  gates choreography (6 summoned Royal Guards positioned at `aGuardLocations`/`aMoveLocations`,
  Jonathan's salute and the guards' kneel), the march to the Keep, the writ reading that reveals
  Lady Prestor as Onyxia, her transforming the Keep's Royal Guards into Elite Guards (which Bolvar
  fights), Windsor's scripted fake death, and the reward. Both `DialogueHelper` tables
  (`aIntroDialogue` + the ~40-beat `aMasqueradeDialogue`) are flattened into linear indexed ladders
  segmented by escort-waypoint / gossip / guard-death-poll resume points; the Keep speakers
  (Jonathan/Wrynn/Bolvar/Prestor) are the fixed Stormwind spawns, resolved by proximity (the
  `GetSingleCreatureFromStorage` stand-in). **New engine: foreign-creature cinematic verbs** —
  `creatures_near` (gather a local cohort), `creature_faction` (capture before a temp swap),
  `set_creature_facing`/`set_creature_facing_to` (pose a bystander), `creature_emote`,
  `morph_creature` (foreign `UpdateEntry`, reverts on respawn), `set_creature_npc_flag`,
  `move_creature_to`, `despawn_creature_after`/`respawn_creature`, `unit_alive`, and
  `quest_rewarded` (the `GetQuestRewardStatus` chain gate). Cosmetic adaptations: the mounts/
  dismount-horse and the inspiration-aura guard chatter are not modelled, the fake death poses the
  corpse without the internal aura-state minutiae, and the Keep actors are not walked to their
  exact home points on reset. The Onyxia transform/death/despawn/read spells are cast faithfully
  (cosmetic; the death is faked separately).
- **M5: westfall `npc_daphne_stilwell` — The Tome of Valor (2026-06-13)**: the wave-defense escort
  (quest 1651). At her homestead Daphne arms her rifle and, paused in place, guns down three
  escalating Defias waves (3/4/5) before stowing it. **New engine: creature equipment swap** —
  `ScriptCtx::set_virtual_item(slot, display, info)` / `clear_virtual_item(slot)` write a
  creature's `UNIT_VIRTUAL_ITEM_*` words live (the `Creature::SetVirtualItem` analog). The wave
  director (a per-tick timer summoning 50 s apart), her 2 s shot cadence, and the raiders' two-leg
  approach (reusing `move_summon_to` / `summoned_movement_inform`) are all script-side.
- **M5: burning_steppes `npc_grark_lorkrub` + `CaptureGrark` (2026-06-13)**: the captured-ogre
  march (quest 4121). Capture Grark (14250, a spell script that signals his AI via `notify`)
  shackles him with death-prevention; beaten to 25% he submits (friendly faction + questgiver),
  then escorts the player's quest through three ambushes (the kill tally 4/8/11 resumes each) to
  Flame Crest, where the summoned executioners (Nuzark/Lexlort) play the death-cinematic
  (`creature_text` speakers, a kneel → fake-death stand-state, reward + despawn). All existing
  arms — escort, `set_death_prevention`, summons, `on_summon_died`, a dialogue ladder.
- **M5: blasted_lands `go_rune_of_the_defiler` + `FelCurse` (2026-06-13)**: the Tainted Scar runes
  that hex anyone carrying the Ward of the Defiler. **New engine: a proximity-rune arm** —
  `ScriptRegistry::bind_proximity_trap(go_entry, spell, item, radius)` (a `proximity_traps { … }`
  macro section) consulted in `process_traps`: a player carrying `item` within `radius` of the
  spawned spell-focus rune (153203) is struck by the spell, the native stand-in for the C++'s
  `pTrapSearching` item filter on the spell-focus's linked trap (the type-6 trap 153204 ships
  unspawned). Plus `player_has_item` and the `FelCurse` spell script (12938 → 12941).
- **M5: tirisfal `npc_calvin_montague` + the mausoleum GOs (2026-06-13)**: Calvin (a Bartleby-style
  death-prevented brawl that concedes and drinks at 15%, "The Haunted Mills" 590) and the Agamand
  mausoleum door/trigger (GO 176594/104593) that rouse Ulag the Cleaver (6390) and open the way
  for "Ulag the Cleaver" (1819). The GO scripts run on `EventCtx`, which gained `quest_incomplete`
  and `nearest_gameobject_guid` (mirroring the `ScriptCtx` versions). GO scripts bound by entry.
- **M5: stranglethorn `mob_yenniku` + `mob_colonel_kurzen` (2026-06-13)**: Yenniku (the
  mind-controlled troll — Yenniku's Release 3607 frees him to a passive-horde, stunned state for
  60 s, "Saving Yenniku" 592) and Colonel Kurzen (a smoke-bomb-vanish + garrote-from-stealth
  combat cycle). **New engine: entry-based creature binding** (`ScriptRegistry::bind_entry` /
  `create_for_entry`, a `creatures_by_entry { … }` macro section) — Kurzen's template (813) ships
  with no `ScriptName` in classic-db, so it binds by entry (the lazy-bind path tries ScriptName
  first, then entry), mirroring the GO-use entry arm without hand-editing the 1:1 world DB.
- **M5: burning_steppes `npc_klinfran` — Stave of the Ancients (2026-06-13)**: the hunter-only
  Klinfran the Crazed challenge (quest 7636), bound to both forms (Franklin 14529 / Klinfran
  14534) and branching on the live entry. Franklin gossips → reveal emote → `morph` to Klinfran;
  the demon enforces a solo hunter duel (Demonic Frenzy 23257, stripped by Scorpid Sting R4
  14277 → Entropic Sting 23260) and punishes a non-hunter or a gang (`threat_list_size > 1`) by
  summoning The Cleaner (14503), with a 15-min/2-h respawn gate. **Built four reusable verbs**
  (the no-defer mandate — this was previously deferred for "needing plumbing"):
  `unit_class(guid)` (the class gate), `threat_list_size()` (solo enforcement),
  `set_respawn_delay(secs)` (writes the live creature's `respawn_secs`, which the death path
  reads), and `near_teleport(x, y, z, o)` (instant reposition + destroy/recreate, returning
  Franklin home after the morph-revert respawn).
- **M5: stormwind `npc_bartleby` + `npc_dashel_stonefist` — the SI:7 brawls (2026-06-13)**: "Beat
  Bartleby" (1640, a death-prevented bar brawl that yields with credit at 15%) and "The Missing
  Diplomat pt 8" (1447 — Dashel turns neutral and summons two Old Town Thugs that run in and
  attack; Dashel yields at 20%, the thugs trade a line and withdraw, then the quest completes).
  **New engine: the summoned-movement-inform arm** — `ScriptCtx::move_summon_to(summon, x, y, z,
  point_id)` walks one of a creature's summons to a point and, on arrival, fires the *summoner's*
  new `CreatureScript::summoned_movement_inform(summon, point_id)` hook (the translation of
  `SummonedMovementInform`, via a `summon_arrivals` map ticked alongside `move_arrivals`; cleared
  on the summon's death/despawn/expiry). Dashel's thugs use it to run to their fighting spots
  (point 1 → attack) and to withdraw (point 10 → despawn) — the first faithful staged-summon
  movement, no cosmetic collapse.
- **M5: elwynn `go_marshal_haggards_chest` (2026-06-13)**: a guardian-chest GO — looting Marshal
  Haggard's Chest (GO 1562) summons the Forlorn Spirit (2044) to attack the looter, unless one is
  already up. A `GoUseScript` bound by GO entry (the empty `gameobject_template.scriptname` is
  irrelevant — our `go_uses` arm keys on entry, not the template name), reusing the existing
  `EventCtx` `nearest_creature` / `is_alive` / `summon_at` verbs. Adaptation: the C++ fires on the
  chest's loot deactivation; we fire on its use (open) — the nearest GO hook — with the
  already-alive guard keeping it to one spirit. Deferred alongside: **npc_klinfran** (Burning
  Steppes, the hunter-only Klinfran challenge — needs a class gate, threat-list-size,
  respawn-delay control, and creature near-teleport).
- **M5: loch_modan `npc_miran` — "Protecting the Shipment" (2026-06-13)**: a guarded-courier
  escort (quest 309, the first Eastern Kingdoms slice of this run). Miran narrates the trek,
  is ambushed by two Dark Iron Raiders at the pass (they attack him and taunt; clearing them
  resumes the walk), and completes the quest at the end before despawning. Reuses the escort
  runtime (`start_escort_path` with the dedicated path 1379, `set_escort_paused`,
  `on_summoned`/`on_summon_died`) — no new mechanics, only one thin verb: `broadcast_text_by`
  (a summoned ambusher speaks a positive-id line, the `DoBroadcastText(id, otherCreature)`
  analog of the existing self `broadcast_text`). Deferred alongside: the **Gizelton caravan**
  (data-blocked — no movement paths), **go_rune_of_the_defiler** (Blasted Lands; infra-blocked —
  the trap GO is unspawned, needs linked-trap-on-proximity + a trap-filter arm), and
  **boss_kazzak** (the combat-boss tier).
- **M5: dustwallow `npc_ogron` — "Questioning Reethe" (2026-06-13)**: the staged Theramore
  interrogation (quest 1273). An escort that pauses at Lieutenant Reethe (a world spawn, found
  via `nearest_creature`) and runs a ~15-beat timed dialogue: Ogron + Reethe trade lines, then
  a summoned party (Caldwell + Hallan + two Skirmishers) arrives friendly, Hallan fake-shoots
  Reethe (spell 7105, DUMMY+SEND_EVENT, no damage), and the party turns hostile and attacks
  Ogron; surviving rewards the quest and resumes the escort. Reuses the escort runtime (the
  WP12 pause holds through combat because arrival leaves the phase `Waiting`, not `Moving`, so
  neither combat-resume nor the `!paused` advance fires; `set_escort_paused(false)` resumes at
  the final beat) and the summon/`on_summoned`/`on_summon_died` arms (the fight-over flips to the
  survival beat when the last guest dies — the Rust analog of the C++ `Reset`-flips-to-COMPLETE).
  **New `ScriptCtx` verbs** (the script drives third-party creatures): `start_attack(attacker,
  victim)`, `set_creature_faction`, and `creature_cast(caster, target, spell)` — thin wrappers
  over the task's `begin_attack` / `set_creature_faction` / `execute_cast`, the `ScriptCtx`
  counterparts of the existing `EventCtx` verbs. Cosmetic adaptation: the guests are summoned at
  the interrogation stand rather than walked in from the off-screen spawn (the `MoveFollow`
  formation reduces to a half-yard fan around Caldwell — the end state, faithful to the scene).
- **M5: the guardian-summon subsystem + felwood "Corrupted Sabertooth" kitten (2026-06-13)**:
  `npc_kitten` + `CorruptedSaberVisual` (`scripts/kalimdor/felwood.cpp`, quest 4506) — the
  first player-owned companion. **New engine work**: `SPELL_EFFECT_SUMMON_GUARDIAN` (effect 42),
  previously unported. `summon_guardian` routes through the temp-summon path (AI binding +
  duration + summoner tracking) and adds the guardian semantics: the owner's faction, the
  `SUMMONEDBY`/`CREATEDBY` owner fields, multi-count via the effect's base points, the
  player-recast toggle (a non-`duration+category` guardian dismisses on re-cast), and
  despawn-with-owner (death/logout) + a per-entry dismiss, tracked in `guardians` /
  `guardian_owner`. A new `ScriptCtx::owner()` reads `guardian_owner` — set the instant the
  guardian is summoned, so it is already known in `reset` (unlike `summoner()`, which the
  arrival fills only after the off-task load; `place_creature` fires `reset` before that).
  `forget_guardian` clears the registration on every exit path (death/despawn/expiry). Guardians
  are uncontrolled, so deliberately **no** action bar (that is the pet path). Owner-level
  `InitStatsForLevel` scaling is deferred to the first combat guardian — today's guardians run
  their own bound script and don't lean on scaled stats. The kitten itself reuses existing arms:
  FollowerAI (`start_follow_quest` + `set_follow_paused`), a moonwell countdown that casts the
  reveal spell 16510, `MoveInLineOfSight` raising the gossip flag near Winna, and the release
  gossip. The 16510 spell script morphs 9937 → 10042 — and because our `morph` keeps the guid
  (and so the bound AI), it is the faithful analog of the C++'s deliberate `SetEntry`-not-
  `UpdateEntry`; the C++'s separate `npc_corrupt_saber` gossip folds onto the surviving
  `KittenAi`. Awaits a field check (see NEED_TESTING.md → Felwood).
- **M5: the creature flight subsystem + moonglade "The Nightmare Manifests" (2026-06-13)**:
  the Keeper Remulos / Eranikus the Tyrant raid event (`scripts/kalimdor/moonglade.cpp`,
  quest 8736) — the first scripted *boss* and the first airborne event creature. **New engine
  work** (each with this script as its first consumer):
  (1) **Creature flight movement** (`creature_fly_point` / `fly_to_point_inform` + the
  `ScriptCtx::fly_to_point` verb): a FLYING `SMSG_MONSTER_MOVE` spline that renders the mover
  airborne, preserves the destination `z` (hover, not ground-clamped), times travel at a slow
  9 yd/s glide, and schedules `on_movement_inform(POINT_MOTION_TYPE, …)` through the same
  `move_arrivals` path as ground moves. The body is built RAW via
  `wire::monster_move_flying_body` — the typed writer's packed-offset layout crashes the 1.12
  client on a flying spline (the #76 bat-crash lesson). `SPELL_DRAGON_HOVER` (18430) was
  already MOD_ROOT, so hover = flight-z + that root, no levitate work.
  (2) **`CreatureScript::killed_unit`** hook (upstream `KilledUnit`): dispatched on a creature's
  killing blow in `apply_damage` (both the player and creature branches), alongside the existing
  EventAI `KILL` event. Eranikus's kill-taunt is the first consumer.
  (3) **`ScriptCtx::set_creature_stand_state`**: pose a *summoned* actor (Tyrande kneeling in the
  redemption), the foreign-creature analog of the existing self `set_stand_state`.
  The encounter itself is **two coordinating AIs**: `RemulosAi` directs (escort →
  summon-intro ladder → `cast(CONJURE_RIFT)` + summon Eranikus → Cenarion-faction wave
  summoning of phantasms + defenders for 10 turns, healing/starfiring → land Eranikus → reward
  + outro) and `EranikusAi` is the boss (spawn hovering immune; fly up on notify; land on the
  last wave; acid/noxious breath + shadowbolt volley; the 85/75/50/35/25% health-gated Tyrande
  + Priestess-of-Elune escalation; at 20% stop-combat + morph-to-redeemed + the arrival-gated
  redemption cinematic; hand the outro back to Remulos via notify). Cross-AI coordination uses
  the existing `notify`/`on_notify` channel (each AI moves only its own creature). Faithful
  adaptations: Eranikus's intro lines are spoken by Remulos via `creature_text` (right speaker,
  right order); the `aIntroDialogue` wp15–18 walk is folded out as cosmetic positioning;
  priestess/Tyrande healing relies on their templates as upstream does; defenders vs phantasms
  fight by faction auto-aggro. Awaits a field check (see NEED_TESTING.md).
- **M5 batch 2: the 1-spawn escort/follower sweep, 12 scripts (2026-06-13)**: four zone
  files ported in one autonomous run, all gate-clean, ALL await field checks.
  **darkshore.cpp remainder** (9704765): npc_kerlonian (FollowerAI naps + the Blessed
  Vial awaken spell script 17536), npc_prospector_remtravel (the `ReceiveAIEvent` ambush
  arm is inert pending `ACTION_T_SEND_AI_EVENT`), npc_threshwackonator (the first
  script-built gossip menu), npc_volcor (two quests, one collapsed classic-db path).
  **ashenvale.cpp** (a436f03): npc_muglash + go_naga_brazier (11-step event ladder,
  5-min brazier fail window, two summon waves + Vorsha via the NEW summoner hooks),
  npc_ruul_snowhoof, npc_torek, npc_feero_ironhand (three ambushes; summons speak via
  `creature_text`). **desolace.cpp** (6795108): npc_dalinda_malem, npc_melizza_brimbuzzle
  (cage door + Maraudine ambushes + the Hornizz dialogue as a script ladder; resequenced
  so the ladder outlives her walk). The Gizelton caravan is sized but unported (nothing
  missing engine-wise; large). **the_barrens.cpp** (4cae39c): npc_gilthares,
  npc_wizzlecranks_shredder (end monologue + the pilot's ghost over the dead machine).
  NEW engine surface, each piece with consumers in the batch: `CreatureScript`
  `on_gossip_select` / `on_summoned` / `on_summon_died`; escort runtime grew
  `start_escort_path` (explicit pathid), `end_escort` (End-in-place, no despawn),
  `set_escort_paused` (`STATE_ESCORT_PAUSED`), `is_escorting`; follower runtime grew
  `set_follow_paused`; `ScriptCtx` grew `broadcast_text` (positive-id table),
  `creature_text` (another speaker), `send_gossip_menu` (script menus routed through
  `script_gossips`), `nearest_creature`, `nearest_gameobject_guid`, `set_go_flag`,
  `use_door`, `attack`; `EventCtx` grew `set_go_flag`/`set_go_state`;
  `ScriptCtx::summon_at` unified onto the attack+arrival-notify shape. Known data gaps:
  `npc_text` 718/758 absent from classic-db (threshwackonator menu bodies fall back).
  **feralas remainder** (e005f2f): npc_oox22fe (plays dead → three fixed ambush waves →
  `just_died` despawns its summons via the NEW `despawn_summons` verb) and
  npc_shay_leafrunner (a wandering `FollowerAI` recalled by Shay's Bell spell script 11402;
  the recall watches for the leader via the sight hook, sidestepping upstream's no-op
  self-distance check). **thousand_needles** (6bd2fe7): npc_lakota_windsong (quest 4904,
  three Grim Bandit ambush pairs) and npc_paoka_swiftmountain (quest 4770, a wyvern
  swoop). npc_kanati (quest 4966) is DATA-BLOCKED: its escort path 10638 is absent from
  classic-db `script_waypoint`. New verb `despawn_summons`. **dustwallow_marsh +
  stonetalon** (72b962f): npc_morokk (quest 1173, a duel-escort — challenge at the pause
  point, fight to 30%, yield + reward + flee), npc_stinky_ignatz (quests 1222/1270, a
  bogbean-gather escort; the live GO use is ported as the gather emote), npc_kaya
  (quest 6523, one ambush trio). npc_ogron (the Reethe interrogation) deferred — a large
  multi-NPC dialogue event. **tanaris** (a406177): npc_oox17tn (quest 648, the second
  rescue robot — identical pattern to OOX-22/FE) and npc_tooga (quest 1560, a FollowerAI
  tortoise → Torta reunion six-line dialogue → waddle-to-water despawn). **ungoro_crater** (dce65e5):
  npc_ame01 (quest 4245, gorilla escort) and npc_ringo (quest 4491, a FollowerAI who faints
  on a timer + revive spell 15591 + an 8-line Spraggle reunion with a scripted mid-faint).
  The kalimdor open-world escort sweep is now ~complete; what remains is deferred large
  `DialogueHelper` events (felwood arei, moonglade keeper_remulos, winterspring ranshalla,
  dustwallow ogron, the gizelton caravan), murky/owner-summon ones (felwood
  captured_arkonarin's Trey pause, felwood kitten), and the eastern kingdoms zone files.
  See `NEED_TESTING.md` (repo root) for the running test checklist + the next-session map.
- **M5 batch 2: Eastern Kingdoms escorts begin (2026-06-13, aacc4d3 + 2740a74)**: the first
  EK content (new `eastern_kingdoms` module). Six clean escorts: silverpine
  npc_deathstalker_erland (435), hinterlands npc_00x09hl (836, third Homing Robot) +
  npc_rinji (2742), swamp_of_sorrows npc_galen_goodward (1393), arathi
  npc_professor_phizzlethorpe (665) + npc_kinelory (660). **Key discovery: classic-db's
  sniffed `script_waypoint` paths often lack the reward-waypoint indices the SD2 scripts
  reference** (SD2 was written against cmangos's own DB). VERIFY `SELECT bool_or(point=N)
  FROM script_waypoint WHERE entry=<path>` for the reward point N before porting any escort.
  Data-mismatched (deferred): westfall defias_traitor (path 467, no wp 65/94), redridge
  keeshan (path 349, no wp 69) — same class as kanati. Deferred for mechanics: westfall
  daphne (waves+equipment), searing_gorge dorius (spell-hit reward + relay script).
- **M5 batch 2: first DialogueHelper event — felwood Arei (2026-06-13, 9df054a)**: npc_arei
  (quest 4261), a fighting escort whose Irontree ambush at wp37 triggers a five-step
  purification epilogue (transform spell 14888 + reward). Confirms the deferred
  `DialogueHelper` events are tractable on the existing update-driven dialogue ladder
  (same shape as melizza/tooga/ringo) — they just need careful per-step porting.
- **M5 batch 2: teldrassil Mist (2026-06-13, 1d956b5)** — npc_mist (quest 938), a trivial
  FollowerAI tiger reunion. **This completes the cleanly-portable open-world escort/follower
  tier.** Every remaining open-world script needs a data import (Kanati/Defias/Keeshan
  waypoint paths), new engine plumbing (death-prevention-on-damage for tapoke; capture spell
  + questgiver-on-submit for grark; owner-summon for kitten; equipment swaps for daphne;
  relay script for dorius), or a large careful dialogue-event port (ranshalla, keeper_remulos,
  ogron, gizelton caravan). Instance-bound escorts (BRD/gnomeregan/razorfen/SFK/WC) go with
  the batch-4 instance milestone. See `NEED_TESTING.md` for the full per-script map.
- **M5 batch 2: wetlands Tapoke + death-prevention verb (2026-06-13, 7e3f117)** — npc_tapoke
  _slim_jahn (quest 1249): a chase escort that turns hostile then surrenders at ~20% HP to
  confess. New `ScriptCtx::set_death_prevention` wraps the existing `death_prevented` set
  (already enforced in `apply_damage`) so a script can stage a yield instead of dying —
  reusable for the remaining capture/surrender scripts (grark).
- **M5 batch 2: winterspring Ranshalla — the altar cinematic (2026-06-13, 43df9a6)**: the
  biggest single content script. npc_ranshalla (quest 4901) + go_elune_fire: a torch-lighting
  escort (5 torches, each lit via the fire GO → on_notify → resume) then the Altar of Elune
  ~21-line revelation cinematic (two priestess shades + Voice + Guardian summoned, speaking
  via creature_text on a CINEMATIC step table), ending in kneel + reward. Cosmetic
  adaptations: shades summoned at final positions (no walk choreography), gem/aura/light GO
  respawns skipped, cinematic plays in place. Confirms even the large DialogueHelper events
  reduce to the GO-use-notify + timer-ladder primitives already built — no new engine work.
- **M5 batch 2: map-script + FollowerAI subsystems + the sprite darter (2026-06-12)**: quest
  2969 "Freedom for All Creatures" (`scripts/kalimdor/feralas.cpp` + `world_kalimdor.cpp`,
  12 darter spawns + Kindal, the highest remaining open-world batch-2 name). THREE new
  arms, built with their first consumer per the no-deferral rule:
  (1) **Native map scripts** (`ScriptedMap`/`InstanceData`): `scripts::MapScript` trait
  (`set_data`/`get_data` + the shared `ENCOUNTER_*` states from `sc_instance.h`), bound by
  MAP ID in the registry (`bind_map`, the `world_template`/`GetInstanceData` pairing
  collapsed into code); each `MapTask` instantiates its bound script at spawn;
  `map_set_data`/`map_get_data` verbs on BOTH `ScriptCtx` and `EventCtx`. First consumer
  `world_map_kalimdor` (content `kalimdor/world_kalimdor.rs`): only the
  `TYPE_FREEDOM_CREATURES` slot (cage opening resets the freed counter, the sixth freed
  darter flips the slot to `DONE`); the C++'s other slots arrive with their scripts.
  (2) **FollowerAI base** as engine runtime (compose, not inherit, like escort_ai):
  `quest_followers: HashMap<guid, FollowerQuest>` + `tick_quest_followers` (2.5 s first
  check then 1 s: completed-and-unheld follows despawn; a dead/lost/100 yd-away leader
  despawns the follower WITHOUT failing the quest — only the follower's death fails it, in
  `kill_creature` via the shared `fail_guided_quests`); `despawn_creature` itself restores
  a follower's pre-follow faction (`TEMPFACTION_RESTORE_RESPAWN`) so script-driven
  despawns stay clean. Verbs: `start_follow_quest` (captures the original faction
  internally — no therylune-style ordering footgun), `follow_leader` (single-player
  reduction of `GetLeaderForFollower`; no group fallback, like the escort runtime),
  `is_following`, `set_follow_complete(post_event)`, plus `attack` (`AttackStart`) and
  `despawn_and_respawn` (`ForcedDespawn` + immediate `Respawn`, pulling the respawn-clock
  slot forward). NOT ported: `AssistPlayerInCombat` — its `CreatureTypeFlags::CAN_ASSIST`
  gate is 0 for Kindal (the only consumer), so the arm cannot fire; it comes with the
  first flagged consumer. The combat-return `POINT_COMBAT_START`/`STATE_FOLLOW_RETURNING`
  dance collapses to "the heel resumes after combat" (the follow registration survives).
  (3) **Multi-path escorts**: `script_waypoint` now loads ALL pathids (keyed
  `(entry, pathid)`); `EventCtx::start_escort_for(creature, player, pathid)` starts
  another creature's escort (the GO-handler `Start` call). Plus `EventCtx` verbs
  `summon_at` (exact-position summon; `attack` opens on arrival, `notify` signals a script
  with the summon as sender once it stands — the translation of synchronous
  code-after-`SummonCreature`, needed because our summons arrive a beat later),
  `set_creature_faction`, `creature_text` (a `DoScriptText` whose speaker is not the event
  creature), and `ScriptCtx::random_mana_attacker` (`SELECT_FLAG_POWER_MANA`; still no LOS
  filtering engine-wide). Content (`kalimdor/feralas.rs`): `npc_captured_sprite_darter`
  (random 1-of-4 flee path — rolled at the cage door instead of at `Reset`, an equivalent
  distribution; point 8 raises `SPECIAL`; the path-end despawn is the escort runtime's;
  Mana Burn 11981 on a random mana attacker), `npc_kindal_moonweaver` (quest-accept →
  stand + drop `IMMUNE_TO_NPC` + follow under faction 231; polls the map slot each second,
  rewards via `complete_quest_event` + farewell, leaves 5 s later via
  `despawn_and_respawn`; combat: flee at 15%, Shoot 14443 / Multi-Shot 6660 in the
  5–30 yd window — upstream re-arms the WRONG timer after Multi-Shot (a latent
  back-to-back-cast bug); we re-arm Multi-Shot itself), and `go_cage_door` (143979:
  darter search centres on the using player rather than the GO — interaction distance
  keeps the sets equal; Grimtotem Raider 7725 storms in at the fixed spawn for 10 min
  attacking the player; Kindal calls it out + counter-attacks via the arrival notify).
  Counter logic unit-tested (sixth darter completes, reopening resets); timer windows
  property-tested. Regenerated `.sqlx`. **Field-verified (2026-06-13, quest 2969
  completed)** — the verification run surfaced and fixed NINE engine bugs (each its own
  commit): the namigator quad-seam SIGABRT, the spirit-healer gossip arm, the
  resurrection-sickness duration (negative `SpellDuration` bases), `.die` self-kill
  fallback, effect 59 `OPEN_LOCK_ITEM` + unlocked doors routing to GO use,
  `CMSG_USE_ITEM` dropping gameobject targets, dead units re-entering combat (the
  "gliding corpses that kill"), dead creatures still patrolling/wandering, and the
  completed-timed-quest countdown not clearing. Plus `.gm on/off` (GM mode). Open
  field item: a Grimtotem net reportedly failed to root the player (needs its own repro;
  the force-root machinery exists and is wired).
- **Patrols emit per-leg splines (2026-06-12, the #76 audit)**: the single cyclic
  `SMSG_MONSTER_MOVE` loop that patrols used to send was unfaithful twice over — upstream
  `WaypointMovementGenerator::startMove` sends ONE spline per waypoint segment (the
  cyclic writer is effectively unreachable for ground paths: `Mask_CatmullRom = Flying`
  gates the encoding switch), and the typed crate cannot encode a full-vector path anyway
  (it packs every point after the first — the same writer defect that crashed the taxi).
  Patrols now send each leg's one-shot walk spline as the server's schedule advances; the
  leg packet replays to late observers via the existing movers cache, which also fixes
  their out-of-phase view (the old cached loop restarted at path[0] regardless of where
  the creature actually was). `create_monster_move` (cyclic) is deleted. Same day, the
  deferral closed (owner: "why are we deferring?"): a patrolling creature's CREATE now
  carries the in-flight spline block (`MOVEFLAG_SPLINE_ENABLED | FORWARD | WALK_MODE`,
  nodes opening at the leg's start per `args.path[0] = real_position`, elapsed/duration
  clocks, the same spline id as the leg's own move) — the typed crate's spline-block
  layout was verified field-for-field against `PacketBuilder::WriteCreate` and its
  `SPLINE_ENABLED` bit (0x400000) against the classic header, both pinned by a byte
  test; late observers join a leg mid-flight exactly, and the movers replay cache is
  deleted. **Field crash + fix (2026-06-12)**: the spline block's node list is NOT the
  waypoint list — `WriteCreate` sends `getPath()` = the spline's INTERNAL point array,
  and `SplineBase::InitLinear` pads it with a virtual point (the last control point
  doubled: `points[count] = controls[count - 1]`). The 1.12 client copies the wire
  nodes back as its internal array; two bare waypoints underflowed its segment index
  math into a `0xFFFFFFFF`-count copy loop (ERROR #132 ACCESS_VIOLATION at join, the
  Undercity emissary patrols in view — root-caused from the client's `Errors/` crash
  dump, which held the emissary position, waypoint 2, the speed run, and spline id
  190554 on the stack). A one-segment leg now ships `[start, dest, dest]`. Creates also
  stopped emitting spline blocks for finished legs (the reference strips
  `SPLINE_ENABLED` from stopped units in `BuildMovementUpdate`) and for zero-length
  legs (duration 0 lands in the client's progress division; classic-db has identical
  consecutive waypoints, e.g. guid 4567). **Second crash, same create**: consecutive
  DUPLICATE nodes are themselves fatal — the 5875 client parses them but corrupts its
  spline and crashes evaluating it ~250 ms later (both dumps shared the emissary's
  4752 ms leg duration; the second's t≈0.358 matched the leg clock). cmangos-classic
  lacks the guard (its `Movement::` tree is a WotLK-era backport — the
  `MOVEFLAG_ONTRANSPORT` lineage trap, this time in the C++ itself); vmangos, the
  1.12-proven lineage, breaks duplicates with a z offset ("1.4 client crashes with
  assert when it gets a zero offset", +0.01 odd / +0.02 even index). The virtual point
  now ships as `dest.z + 0.02`. New permanent diagnostic:
  `e2e::undercity_join_packet_audit` joins at the crash position against mid-leg
  patrols and walks every `SMSG_UPDATE_OBJECT`/`SMSG_MONSTER_MOVE` byte-for-byte
  (cursor must land on the body end; spline clocks sane; no zero-point or
  zero-duration moves; no consecutive duplicate nodes). **Third crash, the actual
  kill: the create's MOVEMENT-INFO TIMESTAMP.** We sent 0; the client anchors a
  carried spline's clock to that snapshot time, in the server-ms domain it learns
  from the transport creates' path progress — so elapsed read as the whole server
  uptime, and progress sailed past the node array (the dump's t = 0.357 IS
  frac(uptime 49 220 ms / leg 4 752 ms); deterministic across joins because the
  rebuild→restart→login rhythm is). The classic C++ leaves the unit's stale
  `m_movementInfo` time in the packet; vmangos explicitly patches creates with
  `m.stime = WorldTimer::getMSTime() + 1000`. Creature creates now carry the
  transport schedule's `elapsed_ms() + 1000` (the SAME clock the client syncs
  from), and the audit demands a nonzero timestamp on spline-bearing creates.
  Also from the same field log: `creature_template.scriptname` is a blank-padded
  `character` column — untrimmed it never matched the `ScriptRegistry` (every M5
  script silently unbound in the field; 23 017 spawns "named" 64 spaces). The
  loaders now `trim_end()` it, like `name` always was. **Fourth crash → the
  in-flight spline block is WITHDRAWN from creates (the #76 deferral reopens,
  owner: five field crashes)**: every variant — bare waypoints, the virtual point,
  the duplicate-breaking z offset, the real snapshot timestamp — died on the 5875
  client's first evaluation of the carried spline (constant t≈0.35 = the loading
  screen dropping ~1.6 s into the emissary's first leg; the map task spawns at
  login, so the leg phase is deterministic). Timeline pins the trigger: today's
  10:35/11:19 dumps were the known taxi crashes, the join crashes exist only on
  builds carrying the spline-in-create commit. Creates are back to the
  field-proven pre-#76 shape (mid-leg patrollers appear parked at the leg start
  until their next leg's move packet). The writer, golden tests, and audit spline
  checks remain. DO NOT re-enable by reasoning alone: capture a real vmangos
  server's create bytes for a mid-leg creature (or drive the local 5875 client
  against a test world) and diff first.
  **Conclusively verified against the real client (2026-06-12, `tools/client-harness/`)**:
  built a headless Xvfb+Wine harness driving the genuine 5875 client, with the
  account's character planted in the emissary patrol path and a relog cycle that
  reports PASS/CRASH from the client's `Errors/` dir. Results, deterministic across
  six logins: create WITHOUT the spline block → PASS; create WITH the block →
  ERROR #132 ACCESS_VIOLATION at 0x00453885 (`fld [eax+esi*4]`, eax=0 → the client's
  spline points vector is empty). Dumping the actual create bytes (server-side
  `write_unencrypted_server` hex log) showed them BYTE-IDENTICAL to cmangos's
  `WriteCreate` output — moveflags 0x00400101, the six speeds, then `spline{flags 0,
  tp 2145, dur 4752, id 190554, nodes 3=[start,dest,dest+0.02z], final=dest}` — and
  `MovementInfo::Write`, the create-type promotion (CREATE_OBJECT2), and the
  living→ALL→values ordering all matched cmangos by inspection. Toggling the spline
  flag to Runmode (0x100) did not help. So a byte-perfect cmangos-style create-spline
  crashes the actual 1.12.1 client; the revert is the final, client-verified answer.
  The "why does live cmangos not crash here" question is unresolved (no running
  cmangos to capture a known-good packet from) and is the only thing that should
  reopen this: get that capture, diff, then retry behind the harness.
  **Live cmangos capture obtained + retry (2026-06-12, REMOTE cmangos server)**: the
  owner pointed a client at their real cmangos world server; tcpdump on the world port
  + zlib-inflating the `SMSG_COMPRESSED_UPDATE_OBJECT` blocks yielded 9 real mid-leg
  creature creates from Undercity. cmangos's create-spline, decoded:
  `spline_flags=0`, snapshot timestamp `stime=0` (NOT the +1000 theory), the virtual
  point is an EXACT duplicate of the last control point (no z offset — vmangos's guard
  is for an older client and was wrong here), and the movement-block POSITION is the
  unit's INTERPOLATED current point, distinct from `node[0]` (= the leg origin) once
  time has passed. Critically, every captured create carried a MULTI-NODE pathfound
  path (4–6 nodes: real intermediate points + the duplicate), never our degenerate
  `[start, dest, dest]` single-real-segment shape. We rebuilt the create to match the
  first three (interpolated pos, exact-dup node, ts=0) and re-tested behind the harness
  against the local server: STILL ERROR #132 at 0x00453885. So pos/node/ts were
  necessary-looking but not the cause; the prime remaining suspect is the single-real-
  segment spline (a 2-distinct-point path whose only non-degenerate segment is
  start→dest, the rest a zero-length dup) — the client's segment math likely can't
  build that, whereas cmangos's pathfound multi-segment paths always have ≥2 real
  segments. Reproducing that needs real pathfinding for patrol legs (namigator),
  major work for a cosmetic mid-leg-resume nicety. SHIPPED STATE REMAINS no-spline
  (fceb86c). To finish properly later: give patrol legs pathfound multi-node paths and
  re-test behind the harness; the cmangos reference bytes are the spec. The capture
  tooling (tcpdump world port + zlib inflate + scan for moveflags `01 01 40 00`) is the
  method.
  Most flight masters teach + serve through GOSSIP: the node is learned at gossip hello
  (`HandleGossipHelloOpcode`'s `IsTaxi()` arm) and `GOSSIP_OPTION_TAXIVENDOR` (4) opens
  the map — field-debugged ("gossip option not serviced yet option=4"). NOT ported, by
  finding: zeppelin-master "where is the transport" announcements — classic has no dock
  events (TaxiPathNode event ids + Transport event firing are TBC+) and classic-db has
  no announcement scripts for the zeppelin masters; would be invention.
- **Death fidelity: persistence, spirit healers, 3D aggro (2026-06-12)**: death survives
  a relog — `vanilla.character` gains `health`/`power` (NULL = legacy/full) and
  `corpse_map/x/y/z` (migration 0016; the ghost bit rides the existing `player_flags`
  column); `save_death_state` runs at death, release, reclaim, and resurrect; `load`
  restores capped vitals; `enter` regenerates the corpse object on its map from the
  character (upstream keeps a corpse table — ours stores only the location, the
  cosmetic fields rebuild) and re-offers the release dialog to the unreleased dead.
  Spirit healers work: `CMSG_SPIRIT_HEALER_ACTIVATE` → 50% vitals, ghost flag cleared,
  25% durability off everything, corpse consumed as bones, resurrection sickness 15007
  past level 10 (one minute per level above 10 through 19 via a refresh-in-place
  duration override, full at 20+ — `SendSpiritResurrect` + `ResurrectPlayer`), and the
  player moves to the corpse's graveyard when it differs from the ghost's. Spirit
  healers/guides (npcflag 0x60) are visible ONLY to released ghosts (the living view
  vs ghost view split in `Creature::IsVisibleInGridForPlayer`; a dead-but-unreleased
  player still has the living view). Aggro proximity now measures full 3D distance
  (`MoveInLineOfSight` → `IsWithinDistInMap`), so overhead zeppelin riders and
  cliff-top players stop pulling ground mobs (field-reported: cursed and killed
  mid-flight). **Both "Missing — owners" clauses here were stale and are struck (2026-08-06)**:
  *corpse decay to bones over time* is BUILT — the world loop's `CORPSE_SWEEP_TICK` runs
  `remove_old_corpses`, which loads every persisted corpse older than
  `entities::CORPSE_RESURRECTABLE_LIFETIME_SECS` (3 days, `Corpse::IsExpired`'s non-bones arm),
  drops the row and posts `MapCommand::ConvertStaleCorpseToBones` to the map it lies on, where
  `convert_stale_corpse_to_bones` → `convert_corpse_to_bones` leaves a `CORPSE_FLAG_BONES` body on
  a `BONES_DECAY` (60-minute, `IsExpired`'s bones arm) clock that `expire_decayed_bones` sweeps off
  the map tick. Two deliberate, documented deviations remain: the sweep beats hourly rather than
  upstream's 20 minutes (ample for a 3-day expiry), and a corpse whose owner is *online* is left
  for the corpse-run instead of being converted under them. The symbol the clause named,
  `Corpse::IsCorpseExpired`, does not exist upstream — it is `Corpse::IsExpired`. *The
  reclaim-delay escalation per repeated death* is also BUILT: `character.death_expire_time` is
  persisted and loaded, each death inside a 5-minute `DEATH_EXPIRE_STEP` pushes the window out, and
  `corpse_reclaim_delay_secs` (`getCorpseReclaimDelayHelper`) ladders the reclaim gate 30 → 60 →
  120 s off it.
- **Aboard persistence + wire packet migrations (2026-06-12)**: a rider logging out
  mid-route logs back in ON the deck. `Player::SaveToDB`'s `transguid`/`trans_*` columns
  ported as `vanilla.character.aboard_transport` + `aboard_x/y/z/orientation` (migration
  0015; written by `save_position` from the entity's mirrored aboard state, read by
  `entities::load`). The login restore lives in the world registry (it owns the
  timetable): `transports::locate` cold-walks a fresh cursor to the route's CURRENT
  position — possibly the other continent — and the rider is re-placed at deck position +
  rotated offset (`LoadFromDB`'s transport arm, with the 50/50/50 offset bounds and the
  home-bind fallback when the route is gone). `enter()` then opens with the deck create
  as for any aboard arrival. e2e: board → disconnect → relog lands on the deck with the
  deck create preceding the rider's create carrying the raw deck reference. Same day:
  `SMSG_SUPERCEDED_SPELL` (OLD u16 then NEW u16) and `SMSG_CAST_RESULT` (ok 5-byte /
  fail 6-byte+extras) moved into `crates/wire` with golden tests; the learn_spell
  crosswise field assignment is retired (bytes unchanged).
- **THE transport boarding root cause — `MOVEFLAG_ONTRANSPORT` is `0x0200_0000` in 1.12
  (2026-06-12)**: the movement-flags debug log caught it live — the moment the rider's
  feet hit the deck every packet gained bit `0x0200_0000` (Object.h `MovementFlags`,
  NOT Unit.h as the wire crate's provenance tag claimed unread). The typed crate (and
  TBC+) place ONTRANSPORT at `0x200`; a reader checking that bit never sees a vanilla
  client's transport block, so every boarding in every field ride parsed "fine" with
  no transport data and `track_aboard` never fired. One constant fixed both directions
  (the reader's block gate and the rider create's flag). LESSON, again and sharper: a
  provenance tag is only as good as the line actually read — the constant was copied
  from the typed crate's model and tagged upstream without opening the header. The
  JUMPING/SWIMMING/SPLINE_ELEVATION bits happened to agree across layouts, which is why
  everything else worked.
- **Transport boarding wire fixes — create type (2026-06-12)**: after three rider-side
  fixes the field failure persisted ("boat despawned, fell into the water, no loading
  screen") and the new aboard tracing proved the client NEVER sent a single
  `MOVEFLAG_ONTRANSPORT` packet in any ride (`riders=0` at every crossing; no boarding,
  no misparse warns). Reference comparison found the wire divergence:
  `Object::BuildCreateUpdateBlockForPlayer`'s update-type switch promotes
  DYNAMICOBJECT/CORPSE/PLAYER/UNIT/GAMEOBJECT/TRANSPORT to `UPDATETYPE_CREATE_OBJECT2`
  but `HIGHGUID_MO_TRANSPORT` deliberately falls through — big transports are ALWAYS
  plain `UPDATETYPE_CREATE_OBJECT`. We sent `CREATE_OBJECT2`: the client renders and
  animates such a zeppelin (model + taxi path arrive fine) but never registers it as a
  boardable transport, so standing on the deck never sets the client's `m_transport` and
  movement is never flagged — the server cannot learn what the client never says. Fixed
  (`create_transport` → `CreateObject`), plus the previously-unset `GAMEOBJECT_FACTION`
  (Transport::Create sets it; carried through `TransportSpec`). Also ported the same
  session: `ProcessMovementInfo`'s transport-offset gate (the client sometimes sends
  t_* as ABSOLUTE coords at zeppelin/lift leave — drop the packet, 50/50/100 bounds),
  and `track_aboard`'s silent non-transport-guid arm now warns (boarding/leaving/
  crossing/visibility-flip all log at info — the instrumentation that pinned this).
- **Cross-map teleport (2026-06-11)**: far teleports work — GM `.tele`, hearthstone, and
  the Stuck spell route to `teleport_player_far` when the destination is another map. The
  old map sends `SMSG_TRANSFER_PENDING` + `SMSG_NEW_WORLD`, points the player's position
  at the destination (a crash mid-transfer relogs there), runs the full leave (threat,
  combat, auras snapshot, observers' destroy), and hands the live `Player` to the session
  (`Outgoing::TransferToMap`). On `MSG_MOVE_WORLDPORT_ACK` the session re-sends the
  pre-add packet set (`worldport_packets` — the login set minus the login-only head, per
  `SendInitialPacketsBeforeAddToMap`) and re-enters through the world registry, which
  spawns the destination map on demand; the session's map handle swaps. The ack and the
  staged player race on a fast client, so whichever arrives second completes the transfer
  (upstream's synchronous teleport semaphore equivalent). e2e: `.tele Orgrimmar` crosses
  Eastern Kingdoms → Kalimdor and the new map answers with the player's own create.
  **Buyback across a far teleport landed 2026-08-06** — the clause was real. Upstream keeps the
  ring in `m_items[BUYBACK_SLOT_START..BUYBACK_SLOT_END]` plus the `PLAYER_FIELD_VENDORBUYBACK` /
  `BUYBACK_PRICE` / `BUYBACK_TIMESTAMP` field triples, all of them `Player` members that
  `Player::TeleportTo` moves untouched; this port's ring is per-map, and `leave` destroyed it (and
  deleted the parked `item_instance` rows) on *every* departure, so a portal, boat or hearthstone
  silently ate a sold item. `leave` now only destroys on the logout arm — mirroring
  `Player::_SaveInventory`, whose whole job is deleting exactly those rows — and on a teleport lifts
  the ring onto the departing player as `entities::CarriedBuyback` (a new `Player` field), which
  `enter`'s `restore_carried_buyback` reinstalls on the far side, replaying the parked items'
  creates (upstream's `BuildCreateUpdateBlockForPlayer` builds one per buyback slot for the owner)
  and their field triples. Two supporting fixes: the expiry stamp is now computed once at the sale
  and stored on the entry (upstream writes `PLAYER_FIELD_BUYBACK_TIMESTAMP` once and never rewrites
  it, so a re-send must repeat it, not restart the 30 hours), and `login_unix` is stamped per LOGIN
  rather than per map entry (`m_logintime` is set in the `Player` constructor, which a far teleport
  does not re-run). Found while verifying: `buyback_item` had not ported
  `RemoveItemFromBuyBackSlot`'s `if (m_items[m_currentBuybackSlot]) m_currentBuybackSlot = slot;`,
  so buying an item back never pulled the write cursor onto the freed slot — now ported.
  **Still missing — owners**: transports-on-teleport (`m_teleportTransport`) with the transport
  slice (#58); battleground/instance arrival checks (`GetMapEntranceTrigger`, instance validity)
  with their subsystems.
  **Known divergence, deliberately NOT changed**: `add_to_buyback`'s full-ring fallback picks the
  first empty slot and only then the oldest, while `Player::AddItemToBuyBackSlot` immediately
  overwrites its own `slot = i; break;` with `slot = oldest_slot` — upstream's "found empty" branch
  is dead code, so the reference destroys a still-parked item when a freed slot sits past the first
  occupied one. Reproducing that bug would delete players' items; it is recorded here rather than
  ported.
- **Bank (2026-06-11)**: `CMSG_BANKER_ACTIVATE` (banker npcflag 0x100) opens
  `SMSG_SHOW_BANK`; the 24 core slots (39–62) are ordinary built-in-bag placements —
  deposits via `CMSG_AUTOBANK_ITEM`/`CMSG_AUTOSTORE_BANK_ITEM` walk `CanBankItem`'s order
  (same-entry stack with room, then first free core slot; withdrawals mirror it on the
  backpack) and ride the existing `move_item` swap/merge/persist machinery. Bag slots
  63–68 are purchasable (`CMSG_BUY_BANK_SLOT` → `BankBagSlotPrices.dbc` price,
  `SMSG_BUY_BANK_SLOT_RESULT`, count persisted in `character.bank_bag_slots` and shown in
  `PLAYER_BYTES_2` byte 2); unpurchased slots refuse placements with
  `EQUIP_ERR_MUST_PURCHASE_THAT_BAG_SLOT`. e2e: the full loop at an Ironforge banker
  (open, deposit, withdraw, broke-fail, funded purchase). **Missing — owners**: items
  *inside* bank bags (and equipped bags) need container storage — the bags sit in their
  slots but don't open as storage yet (with the container-storage slice); the GM-`.bank`
  self-open variant of `CheckBanker` (with remote-access tooling).
- **Live rested state (bugfix, 2026-06-11)**: the XP bar's rested byte (`PLAYER_BYTES_2`
  byte 3) was computed once at login and never again — a player resting up past 10 pool
  points (or burning the pool down on kills) saw no change until relog ("I do not get
  rested in Undercity"). `set_rest_bonus` now ports `Player::SetRestBonus` whole: cap
  clamp, no resting at 60, the 10/1-point hysteresis on the byte, and both client fields
  pushed; the accrual tick and the kill-XP drawdown go through it, and the byte rides the
  player (`rest_state`, derived at load). The capital-zone Zzz path itself was verified
  faithful — `CMSG_ZONEUPDATE`(1497) raises `PLAYER_FLAGS_RESTING` (new e2e
  `undercity_grants_city_rest`; AreaTable 1497 carries `AREA_FLAG_CAPITAL`, checked
  against the extracted DBC). Also: three trainer e2e probes (warrior/mage/undead mage at
  Cain Firesong) show `.levelup` cannot empty a trainer list server-side — that field
  report awaits a client-side retest.
- **Movement ground heights (bugfix, 2026-06-11)**: mobs sank through (or popped on top
  of) the world wherever movement z came straight from the terrain grid, which only knows
  the outdoor ADT ground — under a bridge it names the ravine floor, inside Ironforge the
  mountain top (data check: 4 400 of 24 960 map-0 spawns sit >5 yd off the grid height,
  all in/on WMOs). Movement destinations now resolve ground through the nav mesh first
  (namigator carries WMO geometry — the vmap stand-in per ADR 0005) picking the surface
  nearest the unit's own z (`ground_z`, upstream `Map::GetHeight`'s anchored search via
  `GetNearPoint`/`UpdateAllowedPositionZ`): chase contact points, charge, and flee.
  Wander now follows `PathFinder::ComputePathToRandomPoint` exactly: observed wanderers
  take mesh points (a failed query moves nothing for 500 ms, as upstream NOPATH), no-mesh
  and unobserved legs keep the spawn point's z (`BuildShortcut`) — the terrain grid is no
  longer consulted for wander at all. **Missing — owners**: true vmap line-of-sight and
  GetHeight (vmap subsystem, if namigator's mesh proves insufficient); swim/hover
  shortcut arms of `ComputePathToRandomPoint` (movement flags own swim state).
- **Leash/pursuit rules + chase pacing (bugfix, 2026-06-11)**: replaced the invented
  "evade at 25 yd from the engage point" rule (mobs released aggro almost immediately —
  field-reported) with the reference's `CombatManager`: every direct hit a creature takes
  restarts its pursuit window (`creature_template.pursuit`, 15 s across the DB) and stamps
  the creature's position; only after the window closes does a player victim more than
  30 yd (`LeashRadius` config default) from that stamp send it home. The rare
  `creature_template.leash` hard cap (10 templates) is measured from the engage point.
  A creature trading blows now never leashes. Chase also advances the authoritative
  position one tick of run speed along the nav spline instead of jumping a whole path
  corner per 500 ms — the server position stays where clients see the mob, so melee range,
  leash, and threat checks no longer fire from phantom positions (and players can actually
  outrun mobs). **Missing — owners**: the stationary-melee combat-timer refresh
  (`Unit::resetLeashFunc`, redundant while the victim stands inside the 30 yd radius) and
  dungeon exemption from the radius rule land with instanced maps; evade still jumps the
  authoritative position home instantly (evade-mode immunity owns the walk-back, with
  motion generators).
  MCNK area-id grid and the MCLQ liquid layer (subcell presence, cell kind, surface
  heights); `HeightMap::area_at`/`liquid_at` answer like `GridMap::getArea`/
  `getLiquidLevel` (data-tested against Northshire/Elwynn/Stormwind + a wet scan).
  **Crash fix**: exploration/.gps no longer call namigator's `ZoneAndArea` (its C++
  assert aborted the server off-mesh — field-reported SIGABRT); the terrain grid is the
  reference's own source. Fishing: effect 50 summons the bobber on rolled-range water
  (NotFishable otherwise), splash window 3–17 s into the channel tail (GO state + custom
  anim, 5 s), reel-in rolls `skill − area level + 5` on d100 against
  `skill_fishing_base_level` (area → parent-zone fallback; 57 rows, 135
  `fishing_loot_template` entries), `fishing_loot_template`
  opens as a fishing loot window, fishing practices on every reel-in,
  the bobber sinks with its channel. **Refined 2026-08-06**: the two miss packets are now
  distinguished the way `GameObject::Use` distinguishes them — a failed catch roll is
  `SMSG_FISH_ESCAPED` (the `GO_READY` arm's else branch), and only a click before the splash is
  `SMSG_FISH_NOT_HOOKED` (the `default:` loot-state arm); the port sent NOT_HOOKED for both, so a
  1.12 client never saw the escape message at all. Bobber siting also picked up the two
  `GetObjectBoundingRadius()` terms `Spell::EffectTransmitted` measures from (the throw distance and
  the angle-spread denominator, which used a hardcoded `+ 1.0`), the reference's
  `IsInWater(fx, fy, casterZ + 1.f)` probe in place of a kind-mask test that ignored `z` entirely
  and refused magma/slime the reference allows, and the `IsWithinLOS` gate
  (`SPELL_FAILED_LINE_OF_SIGHT`) that was absent. Also fixed:
  `go_type::QUESTGIVER` was 17 (the FISHINGNODE id; posters are type 2), and the group
  candidate loaders' `"id!"` coalesce lacked `chosen.entry` (pure-pool members failed
  the whole group load). **Fishing holes are DONE** (`931c49b8`): `LookupFishingHoleAround`
  (20 yd + `CONTACT_DISTANCE`, additionally inside the hole's own `data0` radius) picks the nearest
  school, its `data1` loot id overrides the area table, and `Loot::Release`'s `AddUse` + `urand`
  threshold over `data2/data3` depletes it — this clause used to list them as missing.
  Live shape: **33 `type=25` templates, 126 spawns**; 24 carry a real loot id, the eight
  `182951..182959` rows are TBC-era placeholders with `loot=0` behind a Fishing-375 lock and are
  **dead in 1.12 data**. **Missing — owners**: WMO liquid (city canals, building
  interiors — needs vmap liquid; with the vmap subsystem);
  outdoor/indoor + swimming state from liquid (movement flags own it);
  `SkillFail.Loot.Fishing` (junk loot on a failed cast, `LOOT_FISHING_FAIL`) and
  `SkillFail.Possible.FishingPool` (a hole rescuing a failed roll) both exist in the classic
  config with defaults `false`/`true` that make neither reachable, so the port's behaviour is the
  default one and only the knobs are absent (`config::SkillFail::loot_fishing` is declared and
  unread).
- **Minimal pets (M4.s, 2026-06-11)**: session-scoped pets on the summon pipeline —
  effect 56 `SUMMON_PET` (Summon Imp; Call Pet's zero uses the remembered tame), effect
  55 `TAMECREATURE` + Tame Beast's 13535 dummy final (the wild spawn leaves on its
  respawn timer, a copy joins the hunter), Dismiss Pet's 2641 dummy. Owner faction,
  SUMMONEDBY/CREATEDBY/PETNUMBER + owner SUMMON fields, `SMSG_PET_SPELLS` action bar
  (`InitPetActionBar` layout with the `creature_template_spells` pulse as an autocast
  button), `CMSG_PET_ACTION` (stay/follow/attack/dismiss, reactions, manual casts),
  `CMSG_PET_NAME_QUERY`. The pet tick heels/snaps to the owner, defends on defensive+,
  and beats the pulse (Imp Firebolt, 2 s). Death sheds the pet into the dead-temp-summon
  lifecycle; resummon works; pets leave with the session. **Missing — owners (all M7 pet
  system)**: `character_pet` persistence across sessions, feeding/loyalty/happiness, pet
  XP/levels/stats (`pet_levelstats` — template stats for now), autocast toggling
  (`CMSG_PET_SET_ACTION`), the stable, Revive Pet/Mend Pet riders, aggressive-react
  proximity scans (defensive covers the starter path).
- **Area-effect targeting (M4.r, 2026-06-11)**: enemy-AoE implicit targets resolve real
  target sets — `…ENEMY_AOE_AT_SRC_LOC` (15) around the caster (Thunder Clap, Arcane
  Explosion, Earthbind's pulse rings the totem now), `…_AT_DEST_LOC` (16) around the
  struck unit; radii from the newly loaded `SpellRadius.dbc` (guarded by a data test),
  nearest-first under `MaxAffectedTargets`. `execute_cast` now matches the reference
  shape: per-target hit rolls → `SMSG_SPELL_GO` hit/miss lists + batched
  `SMSG_SPELLLOGMISS`, avoider reactives, and a per-target `land_spell`
  (`Spell::DoAllEffectOnTarget`'s unit half) with per-target damage rolls, bonuses,
  partial resists, auras, and taunts; cast-level costs/cooldowns/combo stay singular.
  Self-area offensive casts skip the needs-a-target CheckCast gate (the client sends
  none).
  **The friendly/party clause landed 2026-08-06** — and the clause named the wrong modes.
  Prayer of Healing is `TARGET_ENUM_UNITS_PARTY_WITHIN_CASTER_RANGE` (**20**), not 30/31/33,
  and Tranquility is mode 1 + `SPELL_EFFECT_PERSISTENT_AREA_AURA` (35), not an enumerator at
  all. Mode 30 (`…FRIEND_AOE_AT_SRC_LOC`) was **already ported** in this same slice. What was
  actually missing: mode **31** (`…FRIEND_AOE_AT_DEST_LOC`, 15 slots — Commanding Shout,
  Shadow Protection, the AV tower captures, the Naxxramas detonations), added to
  `spell_area_targets` as the `PUSH_DEST_CENTER` sibling of 30; and the three **party**
  modes **20 / 33 / 34**, which share one `case` in `Spell::SetTargetMap` and do not sweep the
  grid at all — they call `Spell::FillRaidOrPartyTargets`, now
  `crates/world-core/src/world/party_area_targets.rs`: the beneficiary's roster
  (`GetBeneficiaryPlayer`, so a totem gathers its shaman's party), one subgroup for a raid,
  `withPets`, `withcaster`, distance measured from the CASTER with both combat reaches, the
  `TARGET_LOS_CASTER`/`_SRC`/`_DEST` filter, and the ungrouped `ownerOrSelf` fallback. Reach:
  79 slots for 20 (every rank of Prayer of Healing 30 yd, Battle Shout 20 yd, Holy Nova's heal
  half 10 yd, the Windfury/Flametongue totem auras 20 yd, Furious Howl 10-15 yd), 14 for 33
  (Tremor Totem 30 yd, the two Cleansing Totems 20 yd), **1 for 34 and it is dead data**
  (966 `zzOLDGroup Astral Recall`). Before this, mode 20 matched no area arm and the cast
  landed on its single resolved target — a self-cast buffed only the caster, and a creature's
  Battle Shout buffed its VICTIM. `IsAllowingDeadTarget` came with it (it was missing from the
  gather entirely), so the ten 1.12 area spells whose targets are corpses — Corpse Explosion,
  Prayer of Elune, Graveyard Teleport, the battleground Spirit Heal — stop gathering nobody.
  Per-effect target SPLITTING (each effect slot its own set — Intimidating Shout's
  single-fear + area-fear mix at 22, Holy Nova's mob version 23858 with an enemy-AoE slot 0 and
  a friendly-AoE slot 1, Dominion of Soul 16053's script/caster/enemy slots) has since been
  ported: `world/unit_target_lists.rs`. **Missing — owners**:
  script/dynobj enum targets (8/28/29) with
  their subsystems; `…ENEMY_WITHIN_CASTER_RANGE` (36, 6 slots); cone targets (24+) with
  ranged/breath consumers. (The "LoS filtering
  inside the gathered set" clause is **stale** — `spell_area_targets` has filtered per target
  from the gather centre since the Naxxramas slice, and the party walk does too.)
- **Spawn-group behaviors + formations (M4.k1, 2026-06-11)**: the `CreatureGroupFlags`
  fan-outs — AGGRO_TOGETHER (whole group onto the target; fighters gain threat only),
  EVADE_TOGETHER (everyone leashes home together), RESPAWN_TOGETHER (one member standing
  pulls every pending timer to now). Formations (`spawn_group_formation`, 136 groups on
  maps 0/1): first-alive-member leader, follower slot offsets ported from
  `FixSlotsPositions` (all seven shapes incl. the random-pack case table); waypoint
  formations walk `waypoint_path` cycles, linear ones a there-and-back cycle
  (heading-relative offsets mirror on the return half — `FORMATION_MIRRORING`'s shape),
  the wander formation re-fans followers per leader leg; formations restart after group
  respawn cycles. Patrols got server-side point schedules: authoritative position/facing
  advance leg by leg at the spline's walk speed, and scripted points fire
  `dbscripts_on_creature_movement` (the tenth script table — closes the M4.n deferral;
  504 scripted points on 0/1). ~~**Missing**: `creature_movement`/`waypoint_path` `waittime`
  pauses~~ — **stale as of 2026-08-06**: the `WaypointGenerator` walks one leg per node and
  holds each node's `wait`, so `waittime` has been live on every waypoint source since the
  MotionMaster port; it is loaded as `bigint` by all four loaders. Also corrected 2026-08-06:
  the "Missing — owners" list under **db-scripts** claimed `dbscripts_on_creature_movement`
  was unported — it has been ported since this very entry (the two clauses contradicted each
  other); see the note there. Fixed 2026-08-06 in the same pass: the patrol seam seeded its
  cursor at node **1**, so a path's FIRST node never fired its `scriptid`/`MovementInform`
  on the opening lap (and never at all on a one-shot path) — upstream seeds
  `i_path->begin()` with `m_lastReachedWaypoint = 0` and walks to that first node; 381
  `creature_movement` + 127 `creature_movement_template` + 33 `waypoint_path` rows carry a
  `scriptid` on `point = 1`. Single-node paths were dropped by a `len >= 2` filter instead of
  being kept with upstream's forced 5 s delay as repeating script drivers (157 `creature_movement`
  guids + 22 `creature_movement_template` pairs). And `MovementType` **4**
  (`LINEAR_WP_MOTION_TYPE`, there-and-back) fell through the spawn dispatch's catch-all, so
  **335 spawns** carrying it on the per-spawn `creature.MovementType` column (which overrides
  the template's — that carries 4 on only 9 entries) loaded a path and then stood still; the
  generator now takes a `WaypointWrap` (Cyclic / Linear / OneShot) reproducing all three
  `SwitchToNextNode` overrides. **Still missing — owners**: `MoveWaypoint(pathId != 0)` reads
  `waypoint_path` and moves straight to the last node where upstream walks
  `creature_movement_template[(entry, pathId)]` as a full patrol (1 161 rows / 121
  `(entry, path)` pairs — this also silently drops those nodes' scripts, and `ScriptCtx::walk_waypoints`
  shares the shortcut); no `UNIT_STAT_NOT_MOVE` / casting gate on the waypoint top (a rooted or
  casting patroller keeps walking); patrol speed uses flat walk/run constants rather than the
  creature's template speed and speed auras; `SetNextWaypoint` (so a formation master hand-off
  restarts the pack's progress); the `EXTERNAL_WAYPOINT_*` inform types; `SummonedMovementInform`
  from a waypoint arrival; the `m_scriptTime` incremental wait adjustment; `m_forcedMovement`;
  multi-node spline merging (`MinimumPathTime`/`PreSendTime`); spawn-group
  `LinkedGroups` chaining and `CREATURE_GROUP_EVENT_MEMBER_DIED` AI callbacks (no
  starter-zone rows); patrol schedules keep running through combat like the visible
  spline (combat pause + resume rides combat-grade movement interpolation); non-mirrored
  linear side-holding (no 0/1 consumer distinguishes it); worldstate gating stays with
  M7's worldstate subsystem.
- **Talents + spellmods (M4.q, 2026-06-11)**: `CMSG_LEARN_TALENT` with the full
  `Player::LearnTalent` validation (class tab mask, level−9 point budget, rank order,
  prerequisite talent/spell, the 5-points-per-row gate) against newly loaded
  `Talent.dbc`/`TalentTab.dbc` (layout guarded by a data test — the `wow_dbc`
  misalignment precedent); previous ranks unlearn on upgrade and
  `PLAYER_CHARACTER_POINTS1` follows learn/level-up/login. Passive spells now apply
  their auras into a hidden aura-book slot at learn/login (removed at unlearn,
  re-applied after death) — this turns on passive proc carriers (Defensive State
  5301→5302) and periodic passives generally. Spellmod auras 107/108 read live from the
  aura book with the family gate + `spell_affect`/`EffectItemType` mask
  (`GetSpellAffectMask`); ops applied: COST/CASTING_TIME at planning, DAMAGE/ALL_EFFECTS
  on landed values, DOT on periodic, DURATION, THREAT, RESIST_MISS_CHANCE in the magic
  die, NOT_LOSE_CASTING_TIME as the pushback-resist roll. Client aggregates via
  `SMSG_SET_FLAT/PCT_SPELL_MODIFIER` on learn/unlearn/login. **Missing — owners**:
  talent reset (`MSG_TALENT_WIPE_CONFIRM`, gold cost ladder) when trainers grow the
  reset gossip; finite/charged spellmods (Shadow Trance-style "next cast free") with
  their 20+ talent consumers; spellmod packets for TEMPORARY 107/108 buffs apply
  server-side but skip the client aggregate resend until a ≤12 consumer appears; the
  cost spellmod applies after the affordability check (a discount never rescues a cast
  the undiscounted cost would refuse — self-corrects next tick); spellmod ops beyond
  the listed set (crit chance 7, range 5, charges 4, GCD 21, …) land with their
  consumers (crit rolls, pets, …).
- **Spell hit/resist + proc gates (M4.p, 2026-06-11)**: offensive casts roll the reference
  hit dies before effects land — melee/ranged abilities on the weapon-skill die (miss/
  resist/dodge/parry/block, single-roll miss without the dual-wield penalty), magic on the
  pre-WotLK combined miss+resist side (4% base, ±1%/level, 11%/level vs creatures past two
  and 7 vs players, floor 1%); binary spells (`IsBinarySpell` port) add the full effective
  resistance percent, non-binary player spells the partial-resist table's full-resist
  column; dispel/mechanic resistance auras (178/117) add everywhere. Avoided casts still
  spend power/reagents/cooldowns/cast items and emit `SMSG_SPELL_GO` miss lists +
  `SMSG_SPELLLOGMISS`. Landed non-binary magic damage rolls the interpolated
  `SPELL_PARTIAL_RESIST_DISTRIBUTION` (quarters resisted in the damage log, the >54% NPC
  cut-off arm included); creature school resistances load from the template, players sum
  MOD_RESISTANCE auras less attacker penetration (123). `spell_proc_event` now gates
  `trigger_procs`: flag overrides, `PROC_EX_*` outcome qualifiers fed from melee outcomes
  and miss results, custom chance, PPM by weapon speed, hidden per-aura cooldowns. Swings
  fan out avoided outcomes so reactives arm: `UNIT_FIELD_AURASTATE` defense window (4 s,
  hunters' parry state, rogue dodge exception) lights Revenge and its `CasterAuraState`
  CheckCast gate; warrior attackers bank an Overpower combo mark on victim dodge with the
  finishing-move gate reporting the warrior aura-state error. **Missing — owners**: spell
  crit rolls vs the victim (`RollSpellCritOutcome`) and `SPELLMOD_RESIST_MISS_CHANCE`/
  pushback-resist spellmods ride #51 M4.q (talents own the spellmod engine); periodic-tick
  proc flags (`PROC_FLAG_DEAL/TAKE_HARMFUL_PERIODIC`) and dot partial resists (binary 10%
  arm) when a consumer appears (no ≤12 dot procs); spell reflect/deflect/evade hit results
  with their subsystems (grounding totem #54+, creature evade mode); wand school override
  (5019) with wands/auto-shot.
- **Channeled casts + pushback (M4.o, 2026-06-11)**: channeled spells (attributesEx 0x44)
  hold a channel after every cast path lands (`Spell::cast` → `SendChannelStart`):
  `UNIT_FIELD_CHANNEL_OBJECT`/`UNIT_CHANNEL_SPELL` for observers, `MSG_CHANNEL_START`/
  `_UPDATE` for the caster's bar, tick-completed with the channel-held auras dropped.
  Breaks: movement/turning per `channelinterruptflags`, a fresh cast
  (`SetCurrentCastedSpell`), `CMSG_CANCEL_CHANNELLING`/`CANCEL_CAST`, and death of either
  end (`IsAliveUnitPresentInTargetList`). Damage sweep per `Unit::DealDamage`: player cast
  bars cancel on `SPELL_INTERRUPT_FLAG_DAMAGE_CANCELS` else delay `1000−hits×200` ms
  (min 200, capped at a fresh bar, raw `SMSG_SPELL_DELAYED`); channels flagged
  `AURA_INTERRUPT_FLAG_DAMAGE_CHANNEL_DURATION` (0x4000) lose channel time (player-only,
  non-dot, non-self) and otherwise break on the plain damage flag — dots ride a
  `DamageKind` through `apply_damage` and never push. Aura 86 `CHANNEL_DEATH_ITEM` mints
  the effect item to the player caster when the victim dies with the aura on (Drain Soul →
  Soul Shard, non-gray kills only, deduped per caster per death). **Missing — owners**:
  the shard's tap-rights gate (`IsTappedBy`) waits on group tap tracking (M7 groups);
  Health Funnel channels but has no pet to heal (#55 M4.s);
  `SPELL_AURA_RESIST_PUSHBACK`/`SPELLMOD_NOT_LOSE_CASTING_TIME` resist rolls ride the
  talent spellmods (#51 M4.q). (**Fishing's bobber loop is DONE** — this clause used to carry
  "liquid-gated CheckCast, `GAMEOBJECT_TYPE_FISHINGNODE`, splash window, area loot — needs terrain
  liquid data the extractor does not produce (#56 M4.t)" and was stale: the extractor's MCLQ liquid
  layer landed and the whole loop with it. See the terrain row.)
- **DB scripts (M4.n, 2026-06-11)**: the engine — all nine `dbscripts_on_*` tables in a shared
  store, delayed step queues with per-run instance ids, buddy resolution (nearest entry in
  radius / explicit spawn guid) and the reverse/self/buddy-as-target flags. Twenty-four
  commands ported (talk, emote, moves, doors, casts, temp spawns, quest credit/explored,
  faction/npcflag/stand-state edits, terminate (+cond), AI events, relays, sounds, items,
  despawns); the rest log once per map and are added on sight, like spell effects. Triggers:
  quest start/complete scripts, gossip `action_script_id`, GO use (guid + template), goober
  use events, creature death by entry, the script-effect fallthrough to `dbscripts_on_spell`,
  and `SEND_EVENT` (61). **Missing — owners**: ~~`dbscripts_on_creature_movement` rides the
  waypoint-point hooks (#53 M4.k1, which owns movement behaviors)~~ — **stale as of 2026-08-06**:
  that slice landed and this clause was never retired, so the ledger contradicted its own
  spawn-groups entry above. The table loads (2 411 rows / 694 script ids) and fires from
  `fire_patrol_arrival` on every waypoint arrival. Its remaining reach gaps are the waypoint
  ones listed with the spawn-groups entry, not the script engine's; trap-fired and
  `game_event`-fired event scripts hook in when those systems next change.
- **Temporary summons (M4.m, 2026-06-11)**: a temp-summon pipeline (synthetic counters,
  template-only loaders, timed/out-of-combat lifecycles, dead summons linger a minute and
  never respawn). EventAI `ACTION_T_SPAWN` (12) / `ACTION_T_SUMMON_ID` (32, with the
  `creature_ai_summons` points) / `ACTION_T_DESPAWN_GUARDIANS` (56). Totems (effects 87–90):
  slot-fanned placement, slot replacement, the `creature_template_spells` spell as an arrival
  buff or owner-defending pulse; killable, duration-bound. `SUMMON_OBJECT_WILD` (76) places
  template objects for the spell duration. ~~**Missing — owners**: AoE implicit targeting (#54
  M4.r — Earthbind's pulse and buff-totem auras reach one target until then; party-wide totem
  auras additionally wait on groups at M7)~~ — **struck 2026-08-06, and it was stale on both
  halves.** The Earthbind half shipped with M4.r itself on the same day this row was written
  (2026-06-11): that bullet's own text already says "Earthbind's pulse rings the totem now".
  The party-wide totem half landed 2026-08-06 with the party target modes — a Windfury or
  Flametongue Totem (both mode 20, 20 yd) now buffs its shaman's party, resolved through
  `crates/world-core/src/world/party_area_targets.rs`, which reads the totem's owner out of
  `sim.totem_slots` and the roster out of the world registry's map mirror. **Still owed here**:
  pets get their own starter slice
  (#55 M4.s — warlock Imp via effect 28 and hunter taming are class-defining at ≤12; full pet
  parity beyond that is the M7 stage).
- **Loot / vendor economy (M4.l, 2026-06-11)**: conditional loot entries evaluate against the
  looter through the conditions system (corpse + chest rolls); Pick Pocket (effect 71) rolls
  `PickpocketLootId` once per life with level-scaled coin through the loot window; limited
  vendor stock depletes and restocks on its `incrtime` beat with live counts in the window
  (`Creature::Get/UpdateVendorItemCurrentCount`); `CMSG_BUY_ITEM_IN_SLOT` places into the
  requested backpack slot; buyback timestamps are login-relative. Locks: `Lock.dbc` behind
  `lock_ways` (key/skill slots), OPEN_LOCK (33) on game-object spell targets gates on the
  lock-type skill and pays the once-per-spawn gather skill-up (`UpdateGatherSkill` ladders,
  mining/skinning halved per 75 points); skinning (95) raises `UNIT_FLAG_SKINNABLE` on emptied
  skinnable corpses, rolls `skinning_loot_template`, and pays the level-laddered skill-up.
  Charge-scaled sell prices are live (`HandleSellItemOpcode`'s `money *= GetSpellCharges(i) /
  proto.Spells[i].SpellCharges` at the first charged slot), and the per-instance charges they
  read now survive a relog: `vanilla.item_instance.spell_charges` (migration 0082) is written as
  each charge is spent (`Spell::TakeCastItem` → `Item::SaveToDB`'s `charges`) and read back at
  login, so a part-spent stack no longer returns to the template's base.
  **Deferred with reasons**:
  locked-ITEM opening waits on Pick Lock content (level 16). (**Fishing no longer waits on
  anything** — this clause used to defer "fishing (lock type 19) rides the channeled-cast
  machinery (#49 M4.o owns the channel; the bobber minigame with it)"; the channel landed, the
  bobber loop with it, and lock type 19 turns out to be unreachable from `OPEN_LOCK` in 1.12 data
  anyway — a fishing hole is looted through the bobber, never through a lock. See the skills row.)
- **Spawn groups (M4.k, 2026-06-11)**: the `spawn_group`/`_spawn`/`_entry` system — the 428
  creature and 1955 game-object spawns on maps 0/1 whose `id` is 0 with no per-spawn entry row
  now spawn with pool-drawn entries (`SpawnGroup::Spawn`/`GetEligibleEntry` selection: minimum
  counts first, explicit d100 slices, equally-chanced remainder, per-entry caps against the
  alive census; `maxcount` normalization from `LoadSpawnGroups`). Groups with `maxcount` keep a
  random subset up (surplus members stand down at load); members respawn THROUGH the group —
  the next spawn may be a different point or entry — with group respawn overrides outranking
  spawn timers. All candidates preload at map start (one chosen-pairs query per kind), so
  cycles stay synchronous. **Missing — owners**: aggro/evade/respawn-together flags +
  formations (#53 M4.k1), worldstate gating reads as satisfied until the worldstate subsystem
  (M7 stage; gated groups counted in the boot log), group members carrying their own
  `*_spawn_entry` row sets keep their loader-rolled entry (none exist on maps 0/1).
- **GM commands (M4.gm, 2026-06-11)**: dot-prefixed chat commands with the reference's names,
  argument shapes, and security tiers (`Chat.cpp` command table; `commands.rs` is the pure
  parse layer). Authority = `realm.account.security_level`, read at world auth and never
  writable in-game. Implemented: .additem (links too), .modify money/hp/mana/speed/scale,
  .levelup, .learn/.unlearn, .setskill, .die/.revive, .cooldown, .repairitems, .gps,
  .go xyz, .tele (`game_tele`, exact-then-prefix), .lookup item/creature/object/quest/spell/
  tele/skill/area (clickable item/quest/spell links), .quest add/complete/remove, .respawn,
  .aura/.unaura, .npc info/add/delete (insert + single-guid spawn-loader reload; delete kills
  the row), .gobject add/delete, .wp (readout), .summon/.namego + .appear/.goname (same map;
  cross-map says so), .announce (world fan-out). **Excluded by design (user decision): server
  info/configuration and account info/configuration — the external admin plane owns those.**
  **Re-measured 2026-08-03** by a full mechanical walk of `Chat.cpp`'s `getCommandTable()` and every
  sub-table transitively (plus `AnticheatChatCommands.h`): **530 leaves, 521 in a default build,
  264 of them in-world gameplay, 186 implemented, 78 absent.** The "Implemented" list above is the
  2026-06 state and understates it badly — the whole `.modify` stat block, `.morph`/`.demorph`, seven
  of ten `.go` leaves, all seven named `.gobject` leaves, eighteen of twenty-two named `.npc` leaves,
  the `.learn all_*` family, `.kill`/`.damage`, `.mount`/`.dismount` and all thirteen `.lookup` kinds
  landed after it was written.
  **Missing — owners**: the 78 absent in-world leaves, tracked as `gm__commands#F3` with a 15-batch
  order; four of them are not leaves at all and need a mutable content store plus DB writes
  (`.npc additem`/`delitem`, the five `.link` commands, the three `.wp` editor commands).
  Also tracked: `#F6` (the `.modify` stat family writes update fields where the reference casts its
  `ModSpells` auras), `#F8` (the dot-command gate requires `gm_level > 0`, so the SEC_PLAYER leaves are
  unreachable), and cross-map `.tele`/`.summon`/`.appear` (map-transfer machinery).
  **Security tiers were per-family and are now per-leaf** (`#F5`, fixed 2026-08-03): 53 invocations
  carried the wrong tier, 33 of them escalations — including the bare `.gm on|off`, which was
  MODERATOR against the reference's `SEC_ADMINISTRATOR`, so a moderator could turn on GM mode and
  become invulnerable. `required_level()` is now transcribed row by row from the command table and its
  match is exhaustive with no wildcard, so a new command without a tier is a compile error.
- **Skills / professions (M4.j, 2026-06-11)**: skill-line granting on learn — explicit `SKILL`
  (118) effects teach their tier step (`SetSkillStep` via `SkillRaceClassInfo`→`SkillTiers`;
  First Aid Apprentice 1/75), race/class `SkillLineAbility` rows (weapon proficiencies) arrive
  at range-type starting values (`UpdateSpellTrainedSkills`); live skills-pane updates +
  `character_skill` upsert persistence. Crafting: reagent check at cast start
  (`SPELL_FAILED_REAGENTS`) + consumption ahead of effects (`TakeReagents` order), craft
  skill-ups by recipe difficulty color (`UpdateCraftSkill`/`SkillGainChance` defaults).
  Profession trainers: primary `first_rank` flag, the two-professions cap on buy, and
  `PLAYER_CHARACTER_POINTS2` slots at login/learn. **wow_dbc 0.3.0's vanilla
  `SkillLineAbility` drops column 7 (`MinSkillLineRank`) — corrected accessors in `crates/dbc`
  read the true columns.** (**Gathering skill-ups + herb/vein/skinning are DONE** — this clause
  used to read "**Missing — owners**: gathering skill-ups + herb/vein/skinning opening with locks
  (#46)" and was stale: `961c3605` landed `Player::UpdateGatherSkill` and the `OPEN_LOCK` chest
  route, `931c49b8` the vein refill. Re-verified and hardened 2026-08-06 — the band arithmetic now
  lives in `world::gather_skill::gather_skill_up_chance`, and the `SkillChance.{Mining,Skinning}
  Steps` halving is `checked_shr` rather than a raw `>>` that panicked in a debug build for any
  step count small enough to shift past 32 places. Live reach, by `Lock.dbc` way over
  `gameobject_template.type = 3`: **herbalism (lock type 2) 63 templates / 11,041 spawns; mining
  (type 3) 41 templates / 6,723 spawns, 39 of them veins with a `data4/data5` refill budget;
  lockpicking (type 1) 38 templates / 351 spawns**; skinning covers **907 `creature_template` rows
  with a `skinninglootid`** against 771 `skinning_loot_template` entries. `skill_for_lock_type`
  also maps lock type 19 to Fishing, which `UpdateGatherSkill` has no arm for — **dead in 1.12
  data**: no spell carries `OPEN_LOCK` with misc value 19 (the 51 `effect=33` spells use
  1..18 only), and `open_lock_route` sends a fishing hole down the `Unhandled` arm before the
  skill gate, so the port's generic band ladder is never reached with a non-gathering skill.)
  **Missing — owners**: bandage use is channeled (#49). **#50 (weapon-skill aura bonuses in the
  combat table) landed 2026-08-06** — `melee_side` now reads `SkillRank::effective_value`
  (`SKILL_VALUE + SKILL_PERM_BONUS + SKILL_TEMP_BONUS`) through
  `world::weapon_skill::player_skill_for_combat`, so the 275 `SPELL_AURA_MOD_SKILL` and 90
  `SPELL_AURA_MOD_SKILL_TALENT` rows the aura book already applied finally move the hit table; see
  the combat row.
- **XP/quest completeness (M4.h, 2026-06-11)**: quest reward spells (rewspellcast/rewspell,
  giver-cast when teaching/creating/targeting — Player::RewardQuest tail; effect 36 learns in
  the cast engine), repeatable quests (retakable, row deleted not rewarded), gameobject
  questgivers (hello + GAMEOBJECT_TYPE_QUESTGIVER use), area triggers
  (`HandleAreaTriggerOpcode`: dbc volume validation, exploration objectives via
  `areatrigger_involvedrelation` + the SPECIAL_FLAG 0x2 accept gate, taverns), timed quests
  (wall-clock fail_at in the log timer field, tick-failed with SMSG_QUESTUPDATE_FAILEDTIMER),
  exploration XP (navmesh area resolution → PLAYER_EXPLORED_ZONES bits + exploration_basexp
  bands, persisted), rested XP (tavern/capital detection, bubble-per-8h accrual + offline
  rates, kill-XP doubling draw), innkeeper home bind (BINDER_CONFIRM/ACTIVATE, persisted
  home_*, hearthstone teleports there), minimal reputation (quest rewards →
  character_reputation + hand-built SMSG_SET_FACTION_STANDING — the typed crate writes faction
  ids where the wire wants list indices; earned-relative INITIALIZE_FACTIONS fixing the
  base-as-standing M2 bug; rank condition kinds 5/30 live). **This "Missing" list was a milestone
  snapshot and went stale; corrected 2026-08-06** — *kill reputation* is BUILT
  (`OnKillReputationStore` loads all 470 `creature_onkill_reputation` rows, reaching 4 537 live
  `creature` spawns; `reward_kill_reputation` runs off the kill path for the killer and every alive
  groupmate inside `GROUP_REWARD_DISTANCE` — distance waived in a dungeon, per
  `IsAtGroupRewardDistance` — with the `IsNoReputation` pet/guardian guard, the team-dependent
  faction1/faction2 split, the `max_rank` cap, the half-share team award to the parent faction, and
  `kill_reputation_gain` folding `Rate.Reputation.Gain`/`LowLevel.Kill`, the rep-gain auras and
  `reputation_reward_rate.creature_rate`). *Spillover* is BUILT
  (`reputation_spillover_template` → `ReputationSpilloverStore`, with the per-reward-index
  `RewFactionFlags` suppression). *At-war flags* are BUILT (the full `FactionFlags` set + the
  two-tier `SetAtWar` and `CMSG_SET_FACTION_ATWAR`; see the Reputation row of the mapping table).
  *Rep-gated vendors* are BUILT (`required_reputation_faction`/`_rank` gate both the vendor list and
  the buy). Only *instance teleport triggers* were still open here, and they belong to the
  instances slice.
- **Chat channels (M4.c1, 2026-06-11)**: world-registry, faction-keyed, in-memory like the
  reference (no channel tables; the client re-joins at login). Join/leave/say/list, passwords,
  owner succession (moderators first), moderator/mute mode changes, kick/ban/unban,
  announcement + moderation toggles, faction-checked invites; built-ins matched against
  ChatChannels.dbc patterns for the flag byte and never announce. SMSG_CHANNEL_NOTIFY
  hand-serialized (typed crate drops every per-notice payload). ~~**Missing**: GM bypass levels~~ —
  **GM bypass levels landed 2026-08-06.** `Channel` reads exactly three `CONFIG_UINT32_GM_*` knobs,
  all now ported as `GM.ChannelModerationLevel` (default 1 = `SEC_MODERATOR`),
  `GM.ChannelSilentJoinLevel` (default 0 = off) and the pre-existing `GM.InWhoList.Level` (3), and
  resolved once per request into `channels::Bypass`. `ChannelModerationLevel` covers all ten
  upstream sites: `Join` waives the password, and `KickOrBan` / `UnBan` / `SetPassword` /
  `SetModeFlags` / `SetOwner` / `ToggleAnnouncements` / `ToggleModeration` / `Say` take the
  `IsModerator() || gm` form. `ChannelSilentJoinLevel` suppresses the JOINED and LEFT notices (the
  test is on the MOVING player, so a logout is silent too). `InWhoList.Level` filters
  `SMSG_CHANNEL_LIST` for a `SEC_PLAYER` asker, dropping hidden members from the rows AND from the
  back-patched count. **A zero level DISABLES its bypass** — upstream writes both as `level &&
  security >= level`, and the shipped silent-join level IS zero, so reading it as "everyone
  qualifies" would silence every announcement on a default realm; pinned by
  `a_zero_channel_gm_level_switches_its_bypass_off_rather_than_admitting_everybody`. Two divergences
  were found and fixed in passing: `ToggleModeration` was gated on OWNERSHIP answering `NOT_OWNER`
  where upstream gates on `IsModerator() || gm` answering `NOT_MODERATOR` (a promoted moderator could
  not mute the channel at all), and `SetModeFlags` was missing the owner's self-demotion
  short-circuit (an owner could strip their own moderator bit and lose every moderator-gated handler
  while still owning the channel). `SendChannelOwnerResponse`'s `InWhoList` check is deliberately NOT
  ported: upstream computes `ownerGuid` there and then serialises the REQUESTER's guid instead, so
  the visibility test has no observable effect — the port already replicates that bug-for-bug
  (`the_owner_inquiry_answers_with_the_askers_own_name`). **Still missing**: defense-channel
  honor-rank speak gates, restricted-language config (`CHANNEL_RESTRICTED_LANGUAGE_MODE`), join
  throttling.
- **World tick / runtime**: actor-per-map command loop (ADR 0001) with 500 ms tick driving
  respawns, aggro, combat, casts, auras, wander, regen. Single map task per map id; no instanced
  maps, no world-state save loop beyond per-event persistence.
- **Auth/handshake & character selection**: complete at baseline for the login → enum → create →
  delete → enter-world path (SRP6 via `wow_srp`, gear at select, starting outfit). ~~Rename/decline
  flows and GM levels untouched.~~ — **stale as of 2026-08-06**: the rename flow is complete end to
  end (`.character rename` sets `AT_LOGIN_RENAME`, `SMSG_CHAR_ENUM` carries the pending-rename byte,
  `character::rename` performs and clears it), and GM security tiers are read from
  `realm.account.security_level` into `Player::gm_level` and gate the whole `.` command table plus
  the `GM.*` config family. Still untouched: DECLINED names (a 3.x feature with no 1.12 opcode).

## Bumping the ledger

After porting an upstream change for subsystem _X_:

1. Confirm the five canonical checks pass and any relevant golden captures still match.
2. Set _X_'s **Synced-to** to the upstream SHA you ported through (`git -C <core> rev-parse <ref>`).
3. If only some symbols were carried, mark `partial` and list the carried-through commit(s) in a note.
4. If the change touched a `not started` subsystem, leave it `not started` and record the pending
   commit so it is folded in when that subsystem is first ported.
