//! Server configuration mirroring CMaNGOS `mangosd.conf` — the gameplay and server-behaviour
//! tunables, expressed as nested TOML. The C++ infrastructure keys (database connections, logging,
//! vmap/mmap, processor affinity, compression) are handled elsewhere in this port — `db::DbConfig`,
//! `tracing`, `namigator`, the OS — and are intentionally absent.
//!
//! Defaults match `mangosd.conf.dist`. Every struct is `#[serde(default)]` so a partial TOML layers
//! over them. Behaviours read these through the `Arc<ServerConfig>` each map task holds; fields not
//! yet consumed by an implemented behaviour are listed in `docs/porting/UPSTREAM_SYNC.md`.
//!
//! upstream: classic/src/mangosd/mangosd.conf.dist.in, read in C++ via `sWorld.getConfig(...)`.

// These are config-mirror structs: each bool maps 1:1 to a `mangosd.conf` toggle, so a section with
// many independent on/off keys naturally has many bools. Grouping them into sub-enums would obscure
// the conf correspondence the whole module is built around.
#![expect(
    clippy::struct_excessive_bools,
    reason = "1:1 mirror of mangosd.conf on/off keys"
)]

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The complete world-server configuration: one field per `mangosd.conf` section.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ServerConfig {
    /// Realm identity, character limits, and the headline gameplay caps.
    pub server: Server,
    /// Experience, drop, money, and other multipliers (`Rate.*`).
    pub rate: Rates,
    /// Per-tier skill point gained on a skill-up (`SkillGain.*`).
    pub skill_gain: SkillGain,
    /// Skill-up chances by difficulty colour (`SkillChance.*`).
    pub skill_chance: SkillChance,
    /// Fishing skill-fail behaviour (`SkillFail.*`).
    pub skill_fail: SkillFail,
    /// Per-event durability loss chances (`DurabilityLossChance.*`).
    pub durability_loss_chance: DurabilityLossChance,
    /// Death, resurrection sickness, and corpse-reclaim behaviour (`Death.*`).
    pub death: Death,
    /// World update and save cadences (`*Interval`, `*Delay`).
    pub interval: Intervals,
    /// Dungeon/raid instance behaviour (`Instance.*`).
    pub instance: Instance,
    /// Quest eligibility tuning (`Quests.*`).
    pub quests: Quests,
    /// Mirror-timer (breath/fatigue/environmental) maxima (`MirrorTimer.*`).
    pub mirror_timer: MirrorTimer,
    /// Environmental (lava/slime/fire) damage band (`EnvironmentalDamage.*`).
    pub environmental_damage: EnvironmentalDamage,
    /// Creature AI radiuses and timers (`Creature*`, `ThreatRadius`, `LeashRadius`).
    pub creature: Creature,
    /// Corpse loot visibility and decay timers (`Corpse.*`).
    pub corpse: Corpse,
    /// Chat ranges, flood control, and link checking (`ListenRange.*`, `ChatFlood.*`).
    pub chat: Chat,
    /// Visibility distances and stealth fog-of-war (`Visibility.*`).
    pub visibility: Visibility,
    /// Battleground behaviour (`Battleground.*`).
    pub battleground: Battleground,
    /// Outdoor PvP toggles (`OutdoorPvp.*`).
    pub outdoor_pvp: OutdoorPvp,
    /// Meeting-stone LFG behaviour (`LFG.*`).
    pub lfg: Lfg,
    /// Game Master defaults and visibility (`GM.*`).
    pub gm: Gm,
    /// Group behaviour (`Group.*`).
    pub group: Group,
    /// Guild behaviour (`Guild.*`).
    pub guild: Guild,
    /// Cross-faction interaction toggles (`AllowTwoSide.*`).
    pub allow_two_side: AllowTwoSide,
    /// WASM plugin layer: master switch + the component directory (`Plugins.*`).
    pub plugins: Plugins,
    /// `.wp export`'s destination directory.
    pub wp: Wp,
    /// Autonomous-bot town-economy policy (`BotEconomy.*`).
    pub bot_economy: BotEconomy,
    /// Autonomous-bot solicitation policy (`BotSocial.*`).
    pub bot_social: BotSocial,
    /// How a character deletion is carried out, and how long a soft-deleted one is kept
    /// (`CharDelete.*`).
    pub char_delete: CharDelete,
    /// The armory stats snapshot (`PlayerSave.Stats.*`).
    pub player_save: PlayerSave,
    /// Packet-level session policy (`Network.*`).
    pub network: Network,
    /// Startup regeneration of the spawn zone/area lookup tables (`Spawns.*`).
    pub spawns: Spawns,
    /// Movement path post-processing (`PathFinder.*`).
    pub path_finder: PathFinder,
}

/// How a unit's computed movement path is post-processed.
///
/// upstream: classic/src/game/World/World.cpp:838
/// (`setConfig(CONFIG_BOOL_PATH_FIND_NORMALIZE_Z, "PathFinder.NormalizeZ", false)`)
// `Default` is DERIVED: upstream's registered default is `false`, which is also `bool`'s.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct PathFinder {
    /// Correct every computed path point's height (`PathFinder.NormalizeZ`).
    ///
    /// Defaults to `false`, which is upstream's registered default.
    ///
    /// When on, each point of a unit's navmesh path (and of the straight shortcut it falls back to)
    /// is re-grounded to where that unit may stand: a walker is kept between the ground and, for a
    /// swimmer, the water surface less its own height; a flyer is only lifted out of the ground.
    /// Waypoint patrol legs are left as routed. A chasing creature's straight-line attempt is also
    /// abandoned for the full route when any of its steps climbs or drops more than a yard. Costs
    /// a few height lookups per path point; buys more accurate heights over uneven ground.
    pub normalize_z: bool,
}

/// Startup work over the static spawn tables.
///
/// upstream: classic/src/game/World/World.cpp:840
/// (`setConfig(CONFIG_BOOL_REGEN_ZONE_AREA_ON_STARTUP, "Spawns.ZoneArea", false)`) →
/// `World::SetInitialWorldSettings` (:1077) → `ObjectMgr::GenerateZoneAndAreaIds` (:6067)
// `Default` is DERIVED rather than written out: upstream's registered default is `false`
// (`setConfig(CONFIG_BOOL_REGEN_ZONE_AREA_ON_STARTUP, "Spawns.ZoneArea", false)`), which is also
// `bool`'s, so a hand-written impl would be `clippy::derivable_impls`. The neighbouring sections
// spell their defaults out only because theirs differ from the zero value.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Spawns {
    /// Regenerate `creature_zone` and `gameobject_zone` at startup (`Spawns.ZoneArea`).
    ///
    /// Defaults to `false`, which is upstream's registered default.
    ///
    /// Both tables are pure lookup: every static creature and gameobject spawn, resolved to the
    /// zone, area and WMO group it stands in. Nothing in the server reads them back — they exist
    /// for the content tooling and for queries against the world database ("every spawn in
    /// Duskwood", "everything inside the Deadmines"), which cannot otherwise answer an area
    /// question without a terrain and vmap stack of its own.
    ///
    /// Off by default, and deliberately: the pass truncates and rewrites both tables, and resolving
    /// every spawn means probing the collision geometry of every map that has any — minutes of work
    /// and a large amount of nav I/O that a normal boot has no reason to pay. Turn it on for one
    /// boot after the spawn data or the extracted map data changes, then turn it back off.
    pub zone_area: bool,
}

/// How a character deletion is carried out, and how long a soft-deleted character is kept before
/// the daily sweep removes it for good.
///
/// upstream: classic/src/game/World/World.cpp:785-788 (the "Load the `CharDelete` related config
/// options" block) → classic/src/game/Entities/Player.cpp `Player::DeleteFromDB` (:4027) /
/// `Player::DeleteOldCharacters` (:4243)
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct CharDelete {
    /// Deletion behaviour (`CharDelete.Method`): `0` removes the character from the database
    /// outright, `1` unlinks it — the row survives, the account and name are cleared onto
    /// `delete_infos_*`, and the character shows up in `.character deleted list` until the
    /// `keep_days` sweep collects it or a GM restores it.
    ///
    /// Upstream registers it with `setConfigMinMax(..., 0, 0, 1)`, so anything outside `0..=1` is
    /// replaced by the default `0`; the reader applies the same clamp.
    pub method: u32,
    /// Level at or above which `method` applies (`CharDelete.MinLevel`). Below it a deletion is
    /// always the outright removal, whatever `method` says — a level-2 throwaway is not worth
    /// keeping. `0` (the default) means "no floor": `method` governs every deletion.
    ///
    /// Upstream registers it with `setConfigMinMax(..., 0, 0, MaxPlayerLevel)`; the reader applies
    /// the same clamp against [`Server::max_player_level`].
    pub min_level: u32,
    /// Days a soft-deleted character is kept before it is removed for good
    /// (`CharDelete.KeepDays`). `0` keeps them forever. The sweep runs once at startup and once a
    /// day after that, and `.character deleted old [days]` runs it on demand.
    pub keep_days: u32,
}

impl Default for CharDelete {
    fn default() -> Self {
        Self {
            // upstream: `setConfigMinMax(CONFIG_UINT32_CHARDELETE_METHOD, "CharDelete.Method", 0, 0, 1)`.
            method: 0,
            // upstream: `setConfigMinMax(CONFIG_UINT32_CHARDELETE_MIN_LEVEL, "CharDelete.MinLevel",
            // 0, 0, getConfig(CONFIG_UINT32_MAX_PLAYER_LEVEL))`.
            min_level: 0,
            // upstream: `setConfig(CONFIG_UINT32_CHARDELETE_KEEP_DAYS, "CharDelete.KeepDays", 30)`.
            keep_days: 30,
        }
    }
}

impl CharDelete {
    /// The clamped `CharDelete.Method`, as `setConfigMinMax(..., 0, 0, 1)` would leave it: a value
    /// outside `0..=1` is not usable and falls back to the default.
    ///
    /// upstream: `World::setConfigMinMax` — an out-of-range value is logged and replaced by the
    /// registered default, which for this key is `0`.
    #[must_use]
    pub fn clamped_method(&self) -> u32 {
        if self.method > 1 { 0 } else { self.method }
    }

    /// Whether deleting a character at `level` should keep the row (soft delete) rather than remove
    /// it. `deleteFinally` callers — `.character deleted delete` and the `KeepDays` sweep — bypass
    /// this entirely and always remove.
    ///
    /// upstream: `Player::DeleteFromDB`'s
    /// `if (deleteFinally || Player::GetLevelFromDB(playerguid) < charDelete_minLvl)
    ///  charDelete_method = 0;`
    #[must_use]
    pub fn keeps_row(&self, level: u32, max_player_level: u32) -> bool {
        self.clamped_method() == 1 && level >= self.min_level.min(max_player_level)
    }
}

/// The armory stats snapshot (`PlayerSave.Stats.*`) — the one thing `PlayerSave` governs beyond its
/// interval, which lives with the other cadences in [`Intervals`].
///
/// upstream: classic/src/game/World/World.cpp:498-499 →
/// classic/src/game/Entities/Player.cpp `Player::_SaveStats` (:16283)
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct PlayerSave {
    /// Minimum level at which a character's paperdoll is written to `vanilla.character_stats`
    /// (`PlayerSave.Stats.MinLevel`). `0` — the default — disables the snapshot entirely; `1+`
    /// saves it for characters at that level or above.
    ///
    /// Upstream registers it with `setConfigMinMax(..., 0, 0, MAX_LEVEL)`; the reader applies the
    /// same clamp against [`Server::max_player_level`].
    pub stats_min_level: u32,
    /// Write the snapshot only when the character logs out (`PlayerSave.Stats.SaveOnlyOnLogout`,
    /// default on). With it off, every save — `.save`, `.saveall`, a shutdown drain — refreshes it
    /// too.
    pub stats_save_only_on_logout: bool,
}

impl Default for PlayerSave {
    fn default() -> Self {
        Self {
            // upstream: `setConfigMinMax(CONFIG_UINT32_MIN_LEVEL_STAT_SAVE,
            // "PlayerSave.Stats.MinLevel", 0, 0, MAX_LEVEL)`.
            stats_min_level: 0,
            // upstream: `setConfig(CONFIG_BOOL_STATS_SAVE_ONLY_ON_LOGOUT,
            // "PlayerSave.Stats.SaveOnlyOnLogout", true)`.
            stats_save_only_on_logout: true,
        }
    }
}

/// Packet-level session policy. The rest of upstream's `NETWORK CONFIG` block — thread count,
/// socket buffer sizes, `TCP_NODELAY` — is infrastructure this port leaves to tokio and the OS.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Network {
    /// Drop the session when a packet cannot be decoded (`Network.KickOnBadPacket`). Off — the
    /// default — the malformed packet is logged and skipped and the session carries on, which is
    /// what the real client needs when it sends an opcode this server does not model. On, anything
    /// that fails to parse ends the connection.
    // upstream: classic/src/game/World/World.cpp:717
    // (`setConfig(CONFIG_BOOL_KICK_PLAYER_ON_BAD_PACKET, "Network.KickOnBadPacket", false)`)
    // → classic/src/game/Server/WorldSession.cpp:336, classic/src/game/Server/WorldSocket.cpp:283
    pub kick_on_bad_packet: bool,
}

/// Realm identity, character limits, and the headline gameplay caps.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Server {
    /// Realm type (`GameType`): 0 = Normal, 1 = PvP, 6 = RP, 8 = RP-PvP.
    pub game_type: u32,
    /// Realm time zone (`RealmZone`): 1 = Development, 2 = United States, … (affects name policy).
    pub realm_zone: u32,
    /// DBC locale index (`DBC.Locale`): 255 = auto-detect from the client.
    pub dbc_locale: u32,
    /// Allow declined name sets for inflected locales (`DeclinedNames`). Vestigial in CMaNGOS
    /// classic too: the key is in `mangosd.conf.dist` but no `CONFIG_*` slot is registered for it
    /// and no code path reads it (declined names are a 2.4-era addition), so it is inert here by
    /// design.
    pub declined_names: bool,
    /// Player-name strictness (`StrictPlayerNames`), checked when a character is created or
    /// renamed. 0 accepts a name written in any single script (extended Latin, Cyrillic or East
    /// Asian); bit `0x2` restricts it to the scripts `RealmZone` admits, bit `0x1` adds basic Latin.
    /// A mixed-script name is always refused, and digits and spaces never pass.
    pub strict_player_names: u32,
    /// Guild-charter-name strictness (`StrictCharterNames`): the same masks as `strict_player_names`,
    /// checked when a charter is bought or renamed — a mixed-script name is refused — except that
    /// digits and spaces are allowed in a charter name.
    pub strict_charter_names: u32,
    /// Pet-name strictness (`StrictPetNames`): same scale. 0 accepts a name written in any single
    /// script; bit `0x2` restricts it to the scripts `RealmZone` admits, bit `0x1` adds basic Latin.
    /// Digits and spaces are never accepted in a pet name at any setting.
    pub strict_pet_names: u32,
    /// Minimum player-name length (`MinPlayerName`), 1–12.
    pub min_player_name: u32,
    /// Minimum guild/charter-name length (`MinCharterName`).
    pub min_charter_name: u32,
    /// Minimum pet-name length (`MinPetName`).
    pub min_pet_name: u32,
    /// Bitmask of races/classes barred from creation (`CharactersCreatingDisabled`): 0 = none.
    pub characters_creating_disabled: u32,
    /// Maximum characters per account (`CharactersPerAccount`).
    pub characters_per_account: u32,
    /// Maximum characters per account on this realm (`CharactersPerRealm`), ≤ 10.
    pub characters_per_realm: u32,
    /// Skip the race intro cinematic new characters play on their first login (`SkipCinematics`).
    /// `0` shows it to every new character, `1` shows it only for the first character of a race on
    /// the account, and `2` never shows it. Anything else reads as `0`.
    pub skip_cinematics: u32,
    /// Check a chosen move/summon position for collision with walls before using it
    /// (`DetectPosCollision`). With this on, a repositioning that lands out of the anchor's line of
    /// sight — or on a different storey — is swept outward in small angle steps until a visible
    /// spot is found. Off, the first projected point is taken as-is. Upstream's own note: "requires
    /// more CPU power". Default on, as upstream.
    pub detect_pos_collision: bool,
    /// The level cap (`MaxPlayerLevel`), 1–60.
    pub max_player_level: u8,
    /// The level new characters start at (`StartPlayerLevel`).
    pub start_player_level: u8,
    /// Starting money in copper (`StartPlayerMoney`).
    pub start_player_money: u32,
    /// Honor-point cap (`MaxHonorPoints`). Vestigial in CMaNGOS classic too: the value is
    /// registered into `CONFIG_UINT32_MAX_HONOR_POINTS` and then read by nothing but the clamp on
    /// `StartHonorPoints` beside it, so it caps nothing at runtime. Inert here by design.
    pub max_honor_points: u32,
    /// Honor points new characters start with (`StartHonorPoints`). Vestigial in CMaNGOS classic
    /// too: registered into `CONFIG_UINT32_START_HONOR_POINTS` and read by no code path — 1.12
    /// honor is recomputed from kills, not seeded. Inert here by design.
    pub start_honor_points: u32,
    /// Honorable kills a character must reach in a week to enter that week's honor standing list
    /// (`MinHonorKills`). Below it the character sets no score breakpoint and neither earns nor
    /// decays rank points. Upstream registers it with `setConfigMin(..., 1)`, so a configured `0`
    /// is clamped up to `1`; the reader applies the same floor.
    // upstream: classic/src/game/World/World.cpp:565
    // (`setConfigMin(CONFIG_UINT32_MIN_HONOR_KILLS, "MinHonorKills", HONOR_STANDING_MIN_KILL, 1)`)
    // → classic/src/game/Globals/ObjectMgr.cpp:3751 (`LoadStandingList`)
    pub min_honor_kills: u32,
    /// Weekly maintenance/reset day (`MaintenanceDay`): 0 = Sunday … 6 = Saturday (default 4 = Thursday).
    pub maintenance_day: u32,
    /// Security level at or above which logout is instant (`InstantLogout`).
    pub instant_logout: u32,
    /// Number of over-speed (`< 27 s` apart) `CMSG_PING`s a non-GM session may send before it is
    /// kicked (`MaxOverspeedPings` → `CONFIG_UINT32_MAX_OVERSPEED_PINGS`). `0` disables the check;
    /// upstream additionally clamps any value of `1` up to `2` at config load (the smallest enabled
    /// count), so the meaningful settings are `0` (off) or `>= 2`.
    pub max_overspeed_pings: u32,
    /// Security level at or above which water breathing never runs out (`DisableWaterBreath`).
    /// Vestigial in CMaNGOS too: the key is in the conf but no code path reads it, so it is inert
    /// here by design (faithful to upstream).
    pub disable_water_breath: u32,
    /// Always pop the quest-greeting frame before the quest (`AlwaysShowQuestGreeting`).
    pub always_show_quest_greeting: bool,
    /// Grant every flight path to every character (`AllFlightPaths`).
    pub all_flight_paths: bool,
    /// Persist long taxi flights across relog (`LongFlightPathsPersistence`).
    pub long_flight_paths_persistence: bool,
    /// Work around a client bug (`TaxiFlightChatFix`): a character that logs in while still on a
    /// taxi flight joins no chat channels until the flight ends, because the client sends no
    /// channel joins while its own taxi flag is up. On, the server hides that flag from the
    /// character's own client until the client names its first zone, then shows it, so the local
    /// channels of the zone flown over and every custom channel are joined at login. Off — the
    /// default — keeps the original client behaviour.
    // upstream: classic/src/game/World/World.cpp:567
    // (`setConfig(CONFIG_BOOL_TAXI_FLIGHT_CHAT_FIX, "TaxiFlightChatFix", false)`)
    // → classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdate` (:508-515) and
    // classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleZoneUpdateOpcode` (:350-354)
    pub taxi_flight_chat_fix: bool,
    /// Noblegarden's date, as a unix timestamp (`RabbitDay`). Only its month and day are read: on
    /// that calendar day every living creature loaded into a map casts one of the three rabbit
    /// transforms (`10710`, `10711`, `10712`) on itself. `0` — the default — turns it off.
    /// Upstream's suggested setting is `954547200` (1 April 2000), i.e. "the 1st of April, any
    /// year".
    // upstream: classic/src/game/World/World.cpp:577
    // (`setConfig(CONFIG_UINT32_RABBIT_DAY, "RabbitDay", 0)`)
    // → classic/src/game/Entities/Creature.cpp `Creature::LoadFromDB` (:1757-1766)
    pub rabbit_day: u32,
    /// Always grant max skill for the character's level (`AlwaysMaxSkillForLevel`).
    pub always_max_skill_for_level: bool,
    /// Run the weather system (`ActivateWeather`).
    pub activate_weather: bool,
    /// Offer the `.unstuck`/Stuck self-cast (`CastUnstuck`).
    pub cast_unstuck: bool,
    /// Max consecutive same-spell casts before throttling (`MaxSpellCastsInChain`).
    pub max_spell_casts_in_chain: u32,
    /// Maximum primary professions a character may learn (`MaxPrimaryTradeSkill`), 2 on retail. A
    /// GM at or above [`Gm::trade_skill_gmignore_max_primary_skills_count`] gets 10 instead.
    // upstream: classic/src/game/World/World.cpp:584
    // (`setConfigMinMax(CONFIG_UINT32_MAX_PRIMARY_TRADE_SKILL, "MaxPrimaryTradeSkill", 2, 0, 10)`)
    // → classic/src/game/Entities/Player.cpp `Player::InitPrimaryProfessions` (:18022)
    pub max_primary_trade_skill: u32,
    /// Signatures required to turn in a guild charter (`MinPetitionSigns`).
    pub min_petition_signs: u32,
    /// Maximum distance (yards) for shared group XP/quest credit (`MaxGroupXPDistance`).
    pub max_group_xp_distance: f32,
    /// Mail delivery delay in seconds (`MailDeliveryDelay`): 3600 = the retail one hour.
    pub mail_delivery_delay: u32,
    /// Mass mails sent per 50 ms world tick (`MassMailer.SendPerTick`). A `.send mass` or a game
    /// event's `game_event_mail` fans out to hundreds of characters, one mail row each; this paces
    /// the writes so the send never stalls the world. 10 per tick is 200 mails a second. Never 0 —
    /// the queue would stop draining.
    pub mass_mailer_send_per_tick: u32,
    /// Put a permanent pet away while its owner rides a mount (`PetUnsummonAtMount`): `false` leaves
    /// a hunter beast or warlock minion out and running alongside the mount, `true` stores it (saved
    /// into its current slot) and resummons it the moment the owner dismounts. A taxi flight always
    /// stores the pet regardless of this key.
    // upstream: classic/src/game/World/World.cpp:735
    // (`setConfig(CONFIG_BOOL_PET_UNSUMMON_AT_MOUNT, "PetUnsummonAtMount", false)`)
    // → classic/src/game/Entities/Player.cpp `Player::Mount` (:1823)
    pub pet_unsummon_at_mount: bool,
    /// Concurrent session cap (`PlayerLimit`). A positive value is a count: once that many sessions
    /// are in the world the next non-GM connection is parked in a FIFO wait queue and told its place
    /// in line (`AUTH_WAIT_QUEUE`) until a slot opens. A GM is never queued, so an administrator can
    /// always get in to raise the cap.
    ///
    /// A value of `0` uncaps the realm. A **negative** value does not reserve slots — it uncaps the
    /// count and instead means "this realm admits nobody below security level `-limit`", which is
    /// published to the realm list as `allowed_security_level` and enforced by realmd when it decides
    /// which realms to show a logging-in account, and again by this server's handshake, which turns
    /// away a lower account with `AUTH_UNAVAILABLE`. It is clamped at `-3` (`SEC_ADMINISTRATOR`).
    pub player_limit: i32,
    /// Maximum entries returned by a `/who` query (`MaxWhoListReturns`).
    pub max_who_list_returns: u32,
    /// Message of the day shown at login (`Motd`).
    pub motd: String,
    /// Allow non-GM players to use chat commands they are entitled to (`PlayerCommands`).
    pub player_commands: bool,
    /// Level difference at which a world boss is considered always-hit (`WorldBossLevelDiff`).
    pub world_boss_level_diff: u32,
    /// Allow inspecting other players' talents (`TalentsInspecting`). Vestigial in CMaNGOS classic
    /// too: the key is in `mangosd.conf.dist` with no `CONFIG_*` slot and no reader (the 1.12 client
    /// inspects gear only; talent inspection arrives with the 2.x armory), so it is inert here by
    /// design.
    pub talents_inspecting: bool,
    /// Enable the hidden addon channel (`AddonChannel`).
    pub addon_channel: bool,
    /// Announce a game event to the whole realm when it starts (`Event.Announce`). The line is the
    /// event's own `game_event.description` wrapped in the red `[Event Message]` template, sent as a
    /// system chat line to every online player. Off by default: the seasonal events start and stop
    /// on their own schedule and most realms do not want the traffic.
    pub event_announce: bool,
    /// Automatically select the correct rank when buffing/healing a lower-level player
    /// (`AutoDownrank`). With it off — the upstream default — a positive-aura spell whose
    /// `spellLevel` is more than ten levels above the target simply fails with
    /// `SPELL_FAILED_LOWLEVEL` instead of stepping down the rank chain.
    // upstream: classic/src/game/World/World.cpp:738
    // (`setConfig(CONFIG_BOOL_AUTO_DOWNRANK, "AutoDownrank", false)`)
    pub auto_downrank: bool,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            // upstream: `setConfig(CONFIG_UINT32_GAME_TYPE, "GameType", 0)` — Normal realm.
            game_type: 0,
            realm_zone: 1,
            dbc_locale: 255,
            declined_names: false,
            strict_player_names: 0,
            strict_charter_names: 0,
            strict_pet_names: 0,
            min_player_name: 2,
            min_charter_name: 2,
            min_pet_name: 2,
            characters_creating_disabled: 0,
            characters_per_account: 50,
            characters_per_realm: 10,
            skip_cinematics: 0,
            // upstream: `setConfig(CONFIG_BOOL_DETECT_POS_COLLISION, "DetectPosCollision", true)`
            // (classic/src/game/World/World.cpp:674).
            detect_pos_collision: true,
            max_player_level: 60,
            start_player_level: 1,
            start_player_money: 0,
            max_honor_points: 75_000,
            start_honor_points: 0,
            // upstream: `setConfigMin(MIN_HONOR_KILLS, "MinHonorKills", HONOR_STANDING_MIN_KILL, 1)`.
            min_honor_kills: crate::honor::MIN_HONOR_KILLS,
            // upstream: `setConfigMinMax(MAINTENANCE_DAY, "MaintenanceDay", 4, 0, 6)` — Thursday.
            maintenance_day: 4,
            instant_logout: 1,
            // upstream: `setConfig(CONFIG_UINT32_MAX_OVERSPEED_PINGS, "MaxOverspeedPings", 2)`.
            max_overspeed_pings: 2,
            disable_water_breath: 4,
            always_show_quest_greeting: false,
            all_flight_paths: false,
            long_flight_paths_persistence: false,
            taxi_flight_chat_fix: false,
            // upstream: `setConfig(CONFIG_UINT32_RABBIT_DAY, "RabbitDay", 0)`.
            rabbit_day: 0,
            always_max_skill_for_level: false,
            activate_weather: true,
            cast_unstuck: true,
            max_spell_casts_in_chain: 20,
            max_primary_trade_skill: 2,
            min_petition_signs: 9,
            max_group_xp_distance: 74.0,
            mail_delivery_delay: 3600,
            // upstream: `setConfigMin(CONFIG_UINT32_MASS_MAILER_SEND_PER_TICK,
            // "MassMailer.SendPerTick", 10, 1)`.
            mass_mailer_send_per_tick: 10,
            // upstream: `setConfig(CONFIG_BOOL_PET_UNSUMMON_AT_MOUNT, "PetUnsummonAtMount", false)`.
            pet_unsummon_at_mount: false,
            player_limit: 100,
            max_who_list_returns: 49,
            motd: "Welcome to the Oxidized Massive Network Game Object Server.".to_owned(),
            player_commands: true,
            world_boss_level_diff: 3,
            talents_inspecting: true,
            addon_channel: true,
            // upstream: `setConfig(CONFIG_BOOL_EVENT_ANNOUNCE, "Event.Announce", false)`
            // (World.cpp:659).
            event_announce: false,
            // upstream: `setConfig(CONFIG_BOOL_AUTO_DOWNRANK, "AutoDownrank", false)`.
            auto_downrank: false,
        }
    }
}

/// Experience, drop, money, and other multipliers. `1.0` is retail; `2.0` doubles, `0.5` halves.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Rates {
    /// Health regeneration (`Rate.Health`).
    pub health: f32,
    /// Mana regeneration (`Rate.Mana`).
    pub mana: f32,
    /// Rage gained from dealing/taking damage (`Rate.Rage.Income`).
    pub rage_income: f32,
    /// Rage decay out of combat (`Rate.Rage.Loss`).
    pub rage_loss: f32,
    /// Hunter-pet focus regeneration (`Rate.Focus` → `CONFIG_FLOAT_RATE_POWER_FOCUS`): scales a focus
    /// pet's `24 × rate`-per-5 s focus regen (`tick_pet_focus`), the focus its abilities spend
    /// (`spend_pet_focus`; `pet_focus_affordable` refuses an unaffordable cast).
    // upstream: `Creature::Regenerate(POWER_FOCUS)`.
    pub focus: f32,
    /// Hunter-pet loyalty gain (`Rate.Loyalty`): scales positive loyalty gains only (losses are never
    /// scaled), via `HunterPet::modify_loyalty`.
    // upstream: `Pet::ModifyLoyalty`.
    pub loyalty: f32,
    /// Rogue energy regeneration (`Rate.Energy`).
    pub energy: f32,
    /// Recipe-discovery chance (`Rate.Skill.Discovery`). Vestigial in CMaNGOS classic too: the key is
    /// registered but consumed by no code path (recipe discovery is a later-expansion system), so it is
    /// inert here by design — wiring it would add behaviour the classic reference does not have.
    pub skill_discovery: f32,
    /// Experience multipliers (`Rate.XP.*`).
    pub xp: XpRates,
    /// Item drop chances by quality + money (`Rate.Drop.*`).
    pub drop: DropRates,
    /// Rested-XP accumulation rates (`Rate.Rest.*`).
    pub rest: RestRates,
    /// Fall-damage multiplier (`Rate.Damage.Fall`).
    pub damage_fall: f32,
    /// Auction time/deposit/cut multipliers (`Rate.Auction.*`).
    pub auction: AuctionRates,
    /// Honor gain multiplier (`Rate.Honor`).
    pub honor: f32,
    /// Mining yield multipliers (`Rate.Mining.*`).
    pub mining: MiningRates,
    /// Talent point gain (`Rate.Talent`).
    pub talent: f32,
    /// Reputation gain multipliers (`Rate.Reputation.*`).
    pub reputation: ReputationRates,
    /// Creature stat/aggro multipliers (`Rate.Creature.*`).
    pub creature: CreatureRates,
    /// Decay rate of a looted creature corpse (`Rate.Corpse.Decay.Looted`). Vestigial in CMaNGOS too
    /// (set in the conf but read by no code path — the looted-corpse acceleration uses the fixed
    /// `MINIMUM_LOOTING_TIME`), so it is inert here by design; the fixed 2-minute looting grace is
    /// applied via `accelerate_corpse_decay`.
    pub corpse_decay_looted: f32,
    /// Multiplier on the days between global raid resets (`Rate.InstanceResetTime`).
    pub instance_reset_time: f32,
}

impl Default for Rates {
    fn default() -> Self {
        Self {
            health: 1.0,
            mana: 1.0,
            rage_income: 1.0,
            rage_loss: 1.0,
            focus: 1.0,
            loyalty: 1.0,
            energy: 1.0,
            skill_discovery: 1.0,
            xp: XpRates::default(),
            drop: DropRates::default(),
            rest: RestRates::default(),
            damage_fall: 1.0,
            auction: AuctionRates::default(),
            honor: 1.0,
            mining: MiningRates::default(),
            talent: 1.0,
            reputation: ReputationRates::default(),
            creature: CreatureRates::default(),
            corpse_decay_looted: 0.0,
            instance_reset_time: 1.0,
        }
    }
}

/// Experience multipliers (`Rate.XP.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct XpRates {
    /// Creature-kill XP (`Rate.XP.Kill`).
    pub kill: f32,
    /// Quest-reward XP (`Rate.XP.Quest`).
    pub quest: f32,
    /// Exploration XP (`Rate.XP.Explore`).
    pub explore: f32,
    /// Pet kill XP (`Rate.Pet.XP.Kill`).
    pub pet_kill: f32,
}

impl Default for XpRates {
    fn default() -> Self {
        Self {
            kill: 1.0,
            quest: 1.0,
            explore: 1.0,
            pet_kill: 1.0,
        }
    }
}

/// Item-drop chance multipliers by quality, plus money (`Rate.Drop.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct DropRates {
    /// Poor (grey) item drop chance (`Rate.Drop.Item.Poor`).
    pub item_poor: f32,
    /// Normal (white) item drop chance (`Rate.Drop.Item.Normal`).
    pub item_normal: f32,
    /// Uncommon (green) item drop chance (`Rate.Drop.Item.Uncommon`).
    pub item_uncommon: f32,
    /// Rare (blue) item drop chance (`Rate.Drop.Item.Rare`).
    pub item_rare: f32,
    /// Epic (purple) item drop chance (`Rate.Drop.Item.Epic`).
    pub item_epic: f32,
    /// Legendary (orange) item drop chance (`Rate.Drop.Item.Legendary`).
    pub item_legendary: f32,
    /// Artifact item drop chance (`Rate.Drop.Item.Artifact`).
    pub item_artifact: f32,
    /// Referenced-loot-template drop chance (`Rate.Drop.Item.Referenced`).
    pub item_referenced: f32,
    /// Quest item drop chance (`Rate.Drop.Item.Quest`).
    pub item_quest: f32,
    /// Money drop multiplier (`Rate.Drop.Money`).
    pub money: f32,
}

impl Default for DropRates {
    fn default() -> Self {
        Self {
            item_poor: 1.0,
            item_normal: 1.0,
            item_uncommon: 1.0,
            item_rare: 1.0,
            item_epic: 1.0,
            item_legendary: 1.0,
            item_artifact: 1.0,
            item_referenced: 1.0,
            item_quest: 1.0,
            money: 1.0,
        }
    }
}

impl DropRates {
    /// The drop-chance multiplier for an `item_template.quality` (0 poor … 5 legendary, 6 artifact;
    /// anything else falls back to normal). upstream: the `Rate.Drop.Item.*` slot per quality.
    #[must_use]
    pub fn for_quality(&self, quality: u8) -> f32 {
        match quality {
            0 => self.item_poor,
            2 => self.item_uncommon,
            3 => self.item_rare,
            4 => self.item_epic,
            5 => self.item_legendary,
            6 => self.item_artifact,
            _ => self.item_normal,
        }
    }
}

/// Rested-XP accumulation rates (`Rate.Rest.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct RestRates {
    /// While logged in and resting (`Rate.Rest.InGame`).
    pub in_game: f32,
    /// While offline in a tavern or city (`Rate.Rest.Offline.InTavernOrCity`).
    pub offline_in_tavern_or_city: f32,
    /// While offline in the wilderness (`Rate.Rest.Offline.InWilderness`).
    pub offline_in_wilderness: f32,
}

impl Default for RestRates {
    fn default() -> Self {
        Self {
            in_game: 1.0,
            offline_in_tavern_or_city: 1.0,
            offline_in_wilderness: 1.0,
        }
    }
}

/// Autonomous-bot town-economy policy (`BotEconomy.*`). Separate from the [`AuctionRates`] house-cut
/// multipliers: this tunes what a bot *lists* when it walks into town, not what the house charges.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct BotEconomy {
    /// Item ids a town bot should always post to the auction house regardless of quality or class
    /// (`BotEconomy.AuctionPostWhitelist`) — the catch-all for specific looted items worth listing
    /// that the trade-goods / blue-BoE rules would not otherwise pick up. Empty by default; the
    /// quality/class rules still apply on top of it. Configured via TOML (a list of ids).
    pub auction_post_whitelist: Vec<u32>,
}

/// How persistent the bot population may be when soliciting a player: guild invites
/// (`SMSG_GUILD_INVITE`) and guild-charter signature offers (`SMSG_OFFER_PETITION`). Every duration
/// is in seconds, and `0` disables that tier.
///
/// Not an upstream section. Upstream playerbots keep no record of who already refused, so every
/// guilded officer bot in sight re-invites the same unguilded player on its own timer, forever, and
/// a decline changes nothing beyond the dialog that is open — see `docs/porting/UPSTREAM_BUGS.md`
/// (U42). Setting all five to `0` restores that behaviour.
///
/// Two tiers, both consulted before a bot may solicit anyone: a per-source deadline (the specific
/// guild or charter) and a global one (every bot, every guild, every charter). The global tier is
/// what stops a crowd of recruiters from different guilds taking turns.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct BotSocial {
    /// Seconds before ANY bot may solicit a player again after that player was solicited at all
    /// (`BotSocial.SolicitQuietSecs`). The anti-burst window: without it, every officer bot in
    /// range fires inside one tick and the player collects a stack of popups before they can
    /// dismiss the first.
    pub solicit_quiet_secs: u32,
    /// Seconds before ANY bot may solicit a player again after that player declined
    /// (`BotSocial.DeclineQuietSecs`), doubling with each consecutive refusal up to
    /// `decline_quiet_max_secs`. The per-source cooldown alone
    /// cannot help against a crowd — each new guild would still get its own free first ask — so
    /// this is what makes a second decline mean more than the first.
    pub decline_quiet_secs: u32,
    /// Ceiling for the doubling above (`BotSocial.DeclineQuietMaxSecs`).
    pub decline_quiet_max_secs: u32,
    /// Seconds before one guild (or one charter) may solicit the same player again after asking,
    /// whatever the answer (`BotSocial.SourceCooldownSecs`). This is the one that covers an
    /// *ignored* dialog: a player who closes the popup without answering never clears the pending
    /// invite, and would otherwise be re-selected by the recruit scan on every tick.
    pub source_cooldown_secs: u32,
    /// Seconds before one guild (or one charter) may solicit a player who specifically declined it
    /// (`BotSocial.DeclineSourceCooldownSecs`). The default outlasts a play session, so a guild you
    /// turned down does not come back and ask again.
    pub decline_source_cooldown_secs: u32,
}

impl Default for BotSocial {
    fn default() -> Self {
        Self {
            solicit_quiet_secs: 120,
            decline_quiet_secs: 900,
            decline_quiet_max_secs: 14_400,
            source_cooldown_secs: 1_800,
            decline_source_cooldown_secs: 86_400,
        }
    }
}

/// Auction-house rate multipliers (`Rate.Auction.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct AuctionRates {
    /// Listing duration multiplier (`Rate.Auction.Time`).
    pub time: f32,
    /// Deposit charged at listing (`Rate.Auction.Deposit`).
    pub deposit: f32,
    /// House cut taken from the final price (`Rate.Auction.Cut`).
    pub cut: f32,
    /// Minimum deposit in copper regardless of multiplier (`Auction.Deposit.Min`).
    pub deposit_min: u32,
}

impl Default for AuctionRates {
    fn default() -> Self {
        Self {
            time: 1.0,
            deposit: 1.0,
            cut: 1.0,
            deposit_min: 0,
        }
    }
}

/// Mining yield multipliers (`Rate.Mining.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct MiningRates {
    /// Min/max uses of a deposit (`Rate.Mining.Amount`).
    pub amount: f32,
    /// Chance a deposit offers another use (`Rate.Mining.Next`).
    pub next: f32,
}

impl Default for MiningRates {
    fn default() -> Self {
        Self {
            amount: 1.0,
            next: 1.0,
        }
    }
}

/// Reputation gain multipliers (`Rate.Reputation.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct ReputationRates {
    /// Overall reputation gain (`Rate.Reputation.Gain`).
    pub gain: f32,
    /// Floor multiplier for reputation from a low-level kill (`Rate.Reputation.LowLevel.Kill`).
    pub low_level_kill: f32,
    /// Floor multiplier for reputation from a low-level quest (`Rate.Reputation.LowLevel.Quest`).
    pub low_level_quest: f32,
}

impl Default for ReputationRates {
    fn default() -> Self {
        Self {
            gain: 1.0,
            low_level_kill: 0.2,
            low_level_quest: 0.2,
        }
    }
}

/// Creature stat and aggro multipliers (`Rate.Creature.*`). Per rank: normal and the elite tiers.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct CreatureRates {
    /// Aggro radius multiplier (`Rate.Creature.Aggro`).
    pub aggro: f32,
    /// Health multipliers per creature rank (`Rate.Creature.*.HP`).
    pub hp: CreatureRankRates,
    /// Melee damage multipliers per creature rank (`Rate.Creature.*.Damage`).
    pub damage: CreatureRankRates,
    /// Spell damage multipliers per creature rank (`Rate.Creature.*.SpellDamage`).
    pub spell_damage: CreatureRankRates,
}

impl Default for CreatureRates {
    fn default() -> Self {
        Self {
            aggro: 1.0,
            hp: CreatureRankRates::default(),
            damage: CreatureRankRates::default(),
            spell_damage: CreatureRankRates::default(),
        }
    }
}

/// A multiplier per creature rank (`Normal`, `Elite`, `RareElite`, `WorldBoss`, `Rare`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct CreatureRankRates {
    /// Normal creatures.
    pub normal: f32,
    /// Elite creatures.
    pub elite: f32,
    /// Rare-elite creatures.
    pub rare_elite: f32,
    /// World bosses.
    pub world_boss: f32,
    /// Rare creatures.
    pub rare: f32,
}

impl Default for CreatureRankRates {
    fn default() -> Self {
        Self {
            normal: 1.0,
            elite: 1.0,
            rare_elite: 1.0,
            world_boss: 1.0,
            rare: 1.0,
        }
    }
}

impl CreatureRankRates {
    /// The multiplier for a `creature_template.rank` (0 normal, 1 elite, 2 rare-elite, 3 world boss,
    /// 4 rare; anything else falls back to normal). upstream: `CreatureInfo::Rank` → the matching
    /// `Rate.Creature.*` config slot.
    #[must_use]
    pub fn for_rank(&self, rank: u8) -> f32 {
        match rank {
            1 => self.elite,
            2 => self.rare_elite,
            3 => self.world_boss,
            4 => self.rare,
            _ => self.normal,
        }
    }
}

/// Per-tier skill point gained on each skill-up (`SkillGain.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct SkillGain {
    /// Crafting professions (`SkillGain.Crafting`).
    pub crafting: u32,
    /// Defense skill (`SkillGain.Defense`).
    pub defense: u32,
    /// Gathering professions (`SkillGain.Gathering`).
    pub gathering: u32,
    /// Weapon skills (`SkillGain.Weapon`).
    pub weapon: u32,
}

impl Default for SkillGain {
    fn default() -> Self {
        Self {
            crafting: 1,
            defense: 1,
            gathering: 1,
            weapon: 1,
        }
    }
}

/// Skill-up chance (0–100) by recipe/target difficulty colour (`SkillChance.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct SkillChance {
    /// Orange (guaranteed range) skill-up chance (`SkillChance.Orange`).
    pub orange: u32,
    /// Yellow skill-up chance (`SkillChance.Yellow`).
    pub yellow: u32,
    /// Green skill-up chance (`SkillChance.Green`).
    pub green: u32,
    /// Grey skill-up chance (`SkillChance.Grey`): normally 0.
    pub grey: u32,
    /// Mining skill-up chance decrease per skill point (`SkillChance.MiningSteps`): 0 = no decrease.
    pub mining_steps: u32,
    /// Skinning skill-up chance decrease per skill point (`SkillChance.SkinningSteps`).
    pub skinning_steps: u32,
}

impl Default for SkillChance {
    fn default() -> Self {
        Self {
            orange: 100,
            yellow: 75,
            green: 25,
            grey: 0,
            mining_steps: 0,
            skinning_steps: 0,
        }
    }
}

/// Fishing skill-fail behaviour (`SkillFail.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct SkillFail {
    /// Give junk loot instead of failing a fishing cast (`SkillFail.Loot.Fishing`).
    pub loot_fishing: bool,
    /// Allow a fishing skill-up even on a failed cast (`SkillFail.Gain.Fishing`). Vestigial in
    /// CMaNGOS classic too: registered into `CONFIG_BOOL_SKILL_FAIL_GAIN_FISHING` and read by no
    /// code path — `Player::UpdateFishingSkill` runs on every reel-in regardless, which is the
    /// permissive behaviour the option would have selected. Inert here by design.
    pub gain_fishing: bool,
    /// Whether a fishing-pool cast can fail from low skill (`SkillFail.Possible.FishingPool`). When
    /// off, a failed catch roll beside a fishing hole is turned into a success.
    pub possible_fishing_pool: bool,
}

impl Default for SkillFail {
    /// upstream: classic/src/game/World/World.cpp:639-641 — `SkillFail.Loot.Fishing` and
    /// `SkillFail.Gain.Fishing` off, `SkillFail.Possible.FishingPool` ON.
    fn default() -> Self {
        Self {
            loot_fishing: false,
            gain_fishing: false,
            possible_fishing_pool: true,
        }
    }
}

/// Per-event chance to lose one durability point (`DurabilityLossChance.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct DurabilityLossChance {
    /// On dealing or taking damage (`DurabilityLossChance.Damage`).
    pub damage: f32,
    /// On absorbing damage (`DurabilityLossChance.Absorb`). Vestigial in
    /// CMaNGOS classic too: the value is registered into `CONFIG_FLOAT_RATE_DURABILITY_LOSS_ABSORB`
    /// and read by no code path (only the `Damage` sibling is). Inert here by design.
    pub absorb: f32,
    /// On parrying (`DurabilityLossChance.Parry`). Vestigial in
    /// CMaNGOS classic too: the value is registered into `CONFIG_FLOAT_RATE_DURABILITY_LOSS_PARRY`
    /// and read by no code path (only the `Damage` sibling is). Inert here by design.
    pub parry: f32,
    /// On blocking (`DurabilityLossChance.Block`). Vestigial in
    /// CMaNGOS classic too: the value is registered into `CONFIG_FLOAT_RATE_DURABILITY_LOSS_BLOCK`
    /// and read by no code path (only the `Damage` sibling is). Inert here by design.
    pub block: f32,
}

impl Default for DurabilityLossChance {
    fn default() -> Self {
        Self {
            damage: 0.5,
            absorb: 0.5,
            parry: 0.05,
            block: 0.05,
        }
    }
}

/// Death, resurrection sickness, and corpse-reclaim behaviour (`Death.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Death {
    /// Level at which resurrection sickness begins (`Death.SicknessLevel`).
    pub sickness_level: i32,
    /// Lengthen the corpse-reclaim delay after frequent PvP deaths (`Death.CorpseReclaimDelay.PvP`).
    pub corpse_reclaim_delay_pvp: bool,
    /// Lengthen the corpse-reclaim delay after frequent PvE deaths (`Death.CorpseReclaimDelay.PvE`).
    pub corpse_reclaim_delay_pve: bool,
    /// Leave decaying bones on resurrection in the world (`Death.Bones.World`).
    pub bones_world: bool,
    /// Leave decaying bones on resurrection in a battleground (`Death.Bones.Battleground`).
    pub bones_battleground: bool,
    /// Ghost run-speed multiplier in the world (`Death.Ghost.RunSpeed.World`).
    pub ghost_run_speed_world: f32,
    /// Ghost run-speed multiplier in a battleground (`Death.Ghost.RunSpeed.Battleground`).
    pub ghost_run_speed_battleground: f32,
}

impl Default for Death {
    fn default() -> Self {
        Self {
            sickness_level: 11,
            corpse_reclaim_delay_pvp: true,
            corpse_reclaim_delay_pve: true,
            bones_world: true,
            bones_battleground: true,
            ghost_run_speed_world: 1.0,
            ghost_run_speed_battleground: 1.0,
        }
    }
}

/// World update and save cadences, in milliseconds unless noted.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Intervals {
    /// How long a grid with nobody in or near it waits before it is torn down
    /// (`GridCleanUpDelay`). Floored at one minute. A grid whose countdown expires while no player
    /// stands within visibility of it has its creatures and gameobjects taken off the map and put
    /// back in the spawn set, to be re-created when someone next walks in.
    pub grid_clean_up_delay: u32,
    /// Tear grids down at all (`GridUnload`). With this off every grid is pinned the moment it is
    /// created, so a map only ever grows: the part of it a player has visited stays resident for
    /// the life of the process. Leave it on unless you are chasing a bug that a grid reload
    /// perturbs.
    pub grid_unload: bool,
    /// Map ids whose grids are all loaded at startup instead of on demand
    /// (`LoadAllGridsOnMaps`). A map listed here comes up with every one of its creature and
    /// gameobject spawns already in the world and pinned, which costs the memory and the per-tick
    /// work of the whole map but removes the pop-in as a player crosses into a fresh grid. Empty
    /// by default: spawns are created grid by grid, as players reach them.
    ///
    /// Battleground maps are always fully loaded regardless of this list — their setup pass
    /// arranges the node banners across the whole field before anyone is on it.
    pub load_all_grids_on_maps: Vec<u32>,
    /// Load the grid of every spawn whose template is flagged always-active (`Autoload.Active`).
    /// A handful of creatures and gameobjects are marked in the content DB as needing to exist and
    /// tick with nobody near them; with this on (the default) their grids come up loaded and pinned
    /// at map creation. Turning it off leaves them to be created like any other spawn, when a player
    /// first reaches them. Ignored on a map listed in `load_all_grids_on_maps`, which loads
    /// everything anyway.
    pub autoload_active: bool,
    /// How often a map task advances the world, in ms (`MapUpdateInterval`).
    ///
    /// Defaults to 500 rather than upstream's 100 because the two are not the same tick. Upstream
    /// runs one `Map::Update` that does everything, so it has to be fast. This port splits it: the
    /// world tick here handles the coarse work (regeneration, respawns, AI updates) while
    /// locomotion — the part a client actually interpolates — runs on its own 20 Hz loop. Lowering
    /// this raises the coarse-work rate for every map and costs CPU accordingly.
    pub map_update: u32,

    /// Weather re-roll (`ChangeWeatherInterval`).
    pub change_weather: u32,
    /// Periodic player save (`PlayerSave.Interval`).
    pub player_save: u32,
    /// Uptime metric update, in seconds (`UpdateUptimeInterval`).
    pub update_uptime: u32,
    /// Pause before an idle NPC interaction window auto-closes (`InteractionPauseTimer`).
    pub interaction_pause_timer: u32,
    /// Persist a respawn time the moment it is set (`SaveRespawnTimeImmediately`). On, a creature's
    /// respawn is written to the database as it dies, so a crash cannot resurrect it. Off, the write
    /// is deferred to whenever the creature leaves the world — its grid unloading, or the server
    /// stopping — which is one database round trip per death cheaper and one crash away from losing
    /// the timer. A world boss is always written immediately either way.
    pub save_respawn_time_immediately: bool,
}

impl Default for Intervals {
    fn default() -> Self {
        Self {
            grid_clean_up_delay: 300_000,
            grid_unload: true,
            load_all_grids_on_maps: Vec::new(),
            autoload_active: true,
            map_update: 500,
            change_weather: 600_000,
            player_save: 900_000,
            update_uptime: 10,
            interaction_pause_timer: 180_000,
            save_respawn_time_immediately: true,
        }
    }
}

/// Dungeon/raid instance behaviour (`Instance.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Instance {
    /// Ignore the minimum-level requirement to enter (`Instance.IgnoreLevel`).
    pub ignore_level: bool,
    /// Ignore the raid-group requirement to enter (`Instance.IgnoreRaid`).
    pub ignore_raid: bool,
    /// Forbid changing instance difficulty while anyone is in combat (`Instance.StrictCombatLockdown`).
    pub strict_combat_lockdown: bool,
    /// Hour of day (0–23, server local) at which saved raids reset (`Instance.ResetTimeHour`).
    pub reset_time_hour: u32,
    /// Delay before an empty instance map unloads, in ms (`Instance.UnloadDelay`).
    pub unload_delay: u32,
    /// Keep a relogging player at their instance position instead of the entrance (`Instance.DisableRelocate`).
    pub disable_relocate: bool,
}

impl Default for Instance {
    fn default() -> Self {
        Self {
            ignore_level: false,
            ignore_raid: false,
            strict_combat_lockdown: false,
            reset_time_hour: 4,
            unload_delay: 1_800_000,
            disable_relocate: false,
        }
    }
}

/// Quest eligibility tuning (`Quests.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Quests {
    /// Level gap above a quest's level past which its giver shows the faded `!` (`Quests.LowLevelHideDiff`).
    pub low_level_hide_diff: u32,
    /// Level gap below which a too-high quest is hidden from the giver (`Quests.HighLevelHideDiff`).
    pub high_level_hide_diff: u32,
    /// Allow non-raid quests to advance for players in a raid (`Quests.IgnoreRaid`).
    pub ignore_raid: bool,
}

impl Default for Quests {
    fn default() -> Self {
        Self {
            low_level_hide_diff: 5,
            high_level_hide_diff: 7,
            ignore_raid: false,
        }
    }
}

/// Mirror-timer maxima, in seconds (`MirrorTimer.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct MirrorTimer {
    /// Maximum fatigue (exhaustion) timer (`MirrorTimer.Fatigue.Max`).
    pub fatigue_max: u32,
    /// Maximum breath timer underwater (`MirrorTimer.Breath.Max`).
    pub breath_max: u32,
    /// Environmental-damage tick interval (`MirrorTimer.Environmental.Max`).
    pub environmental_max: u32,
}

impl Default for MirrorTimer {
    fn default() -> Self {
        Self {
            fatigue_max: 60,
            breath_max: 60,
            environmental_max: 1,
        }
    }
}

/// Environmental (lava/slime/fire) damage band per tick (`EnvironmentalDamage.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct EnvironmentalDamage {
    /// Minimum damage (`EnvironmentalDamage.Min`).
    pub min: u32,
    /// Maximum damage (`EnvironmentalDamage.Max`).
    pub max: u32,
}

impl Default for EnvironmentalDamage {
    fn default() -> Self {
        Self { min: 605, max: 610 }
    }
}

/// Creature AI radiuses (yards) and timers (ms) (`Creature*`, `ThreatRadius`, `LeashRadius`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Creature {
    /// Delay after spawn before a creature re-acquires aggro, in ms (`CreatureRespawnAggroDelay`).
    pub respawn_aggro_delay: u32,
    /// Distance a creature may stray before it leashes/evades (`LeashRadius`).
    pub leash_radius: f32,
    /// Radius in which family members answer an assistance call (`CreatureFamilyAssistanceRadius`).
    pub family_assistance_radius: f32,
    /// Radius in which a creature checks for help (`CreatureCheckForHelpRadius`).
    pub check_for_help_radius: f32,
    /// Delay before a creature checks for help, in ms (`CreatureCheckForHelpAggroDelay`).
    pub check_for_help_aggro_delay: u32,
    /// Delay before a low-health creature flees, in ms (`CreatureFamilyFleeDelay`).
    pub family_flee_delay: u32,
    /// Delay before a pickpocketed creature restocks its pocket loot, in seconds (`CreaturePickpocketRestockDelay`).
    pub pickpocket_restock_delay: u32,
}

impl Default for Creature {
    fn default() -> Self {
        Self {
            respawn_aggro_delay: 5000,
            leash_radius: 30.0,
            family_assistance_radius: 10.0,
            check_for_help_radius: 5.0,
            check_for_help_aggro_delay: 2000,
            family_flee_delay: 10_000,
            pickpocket_restock_delay: 600,
        }
    }
}

/// Corpse loot visibility and decay timers, in seconds (`Corpse.*`).
///
/// The `decay_*` timers run a per-rank corpse-decay clock independent of the respawn timer (both start
/// at death): a slain **plain** creature's body — and its loot/skin window — is removed at
/// `Corpse.Decay.<rank>` while the respawn proceeds on its own schedule, and an emptied non-skinnable
/// corpse decays after the fixed 2-minute looting grace. Group/pooled corpses keep the prior lifetime
/// (their respawn re-selection reads the body straight from the map). See `world::remove_decayed_corpse`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Corpse {
    /// Show the loot window even for an empty corpse (`Corpse.EmptyLootShow`).
    pub empty_loot_show: bool,
    /// Show all items in master-loot mode (`Corpse.AllowAllItemsShowInMasterLoot`).
    pub allow_all_items_show_in_master_loot: bool,
    /// Decay timer for a normal creature corpse (`Corpse.Decay.NORMAL`).
    pub decay_normal: u32,
    /// Decay timer for a rare creature corpse (`Corpse.Decay.RARE`).
    pub decay_rare: u32,
    /// Decay timer for an elite creature corpse (`Corpse.Decay.ELITE`).
    pub decay_elite: u32,
    /// Decay timer for a rare-elite creature corpse (`Corpse.Decay.RAREELITE`).
    pub decay_rare_elite: u32,
    /// Decay timer for a world-boss corpse (`Corpse.Decay.WORLDBOSS`).
    pub decay_world_boss: u32,
}

impl Corpse {
    /// The corpse-decay delay (seconds) for a `creature_template.rank` (0 normal, 1 elite, 2
    /// rare-elite, 3 world boss, 4 rare; anything else falls back to normal). upstream: the
    /// `Corpse.Decay.<RANK>` slot keyed off `CreatureInfo::Rank`.
    #[must_use]
    pub fn decay_for_rank(&self, rank: u8) -> u32 {
        match rank {
            1 => self.decay_elite,
            2 => self.decay_rare_elite,
            3 => self.decay_world_boss,
            4 => self.decay_rare,
            _ => self.decay_normal,
        }
    }
}

impl Default for Corpse {
    fn default() -> Self {
        Self {
            empty_loot_show: true,
            allow_all_items_show_in_master_loot: true,
            decay_normal: 300,
            decay_rare: 900,
            decay_elite: 600,
            decay_rare_elite: 1200,
            decay_world_boss: 3600,
        }
    }
}

/// Chat ranges (yards), flood control, and link checking (`ListenRange.*`, `ChatFlood.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Chat {
    /// Hearing range for `/say` (`ListenRange.Say`).
    pub listen_range_say: f32,
    /// Hearing range for text emotes (`ListenRange.TextEmote`).
    pub listen_range_text_emote: f32,
    /// Hearing range for `/yell` (`ListenRange.Yell`).
    pub listen_range_yell: f32,
    /// Block fake system/whisper messages from clients (`ChatFakeMessagePreventing`).
    pub fake_message_preventing: bool,
    /// Strictness of item/quest link checking (`ChatStrictLinkChecking.Severity`): 0 = off.
    pub strict_link_checking_severity: u32,
    /// Kick on a bad chat link (`ChatStrictLinkChecking.Kick`).
    pub strict_link_checking_kick: bool,
    /// Messages allowed before flood muting (`ChatFlood.MessageCount`).
    pub flood_message_count: u32,
    /// Seconds the message count is measured over (`ChatFlood.MessageDelay`).
    pub flood_message_delay: u32,
    /// Mute duration after a flood, in seconds (`ChatFlood.MuteTime`).
    pub flood_mute_time: u32,
    /// Restrict raid warnings to raid leaders/assistants (`Chat.RestrictedRaidWarnings`).
    pub restricted_raid_warnings: bool,
    /// Which channels must be written in a script the realm zone admits
    /// (`Channel.RestrictedLanguageMode`): `0` none, `1` the client's built-in channels, `2` those
    /// plus any owner-less (static) channel, `3` every channel. Anything else reads as `0`.
    /// A refused line is dropped without a notice, as upstream drops it.
    pub channel_restricted_language_mode: u32,
    /// Member count above which a channel auto-assigns a moderator (`Channel.StaticAutoTreshold`).
    pub channel_static_auto_threshold: u32,
}

impl Default for Chat {
    fn default() -> Self {
        Self {
            listen_range_say: 25.0,
            listen_range_text_emote: 25.0,
            listen_range_yell: 300.0,
            fake_message_preventing: false,
            strict_link_checking_severity: 0,
            strict_link_checking_kick: false,
            flood_message_count: 10,
            flood_message_delay: 1,
            flood_mute_time: 10,
            restricted_raid_warnings: true,
            channel_restricted_language_mode: 0,
            channel_static_auto_threshold: 0,
        }
    }
}

/// Who, by relationship, sees through another player's stealth/invisibility regardless of distance
/// (`Visibility.FogOfWar.Stealth`). upstream: `CONFIG_UINT32_FOGOFWAR_STEALTH`
/// (`Unit::IsFogOfWarVisibleStealth`). There is no "off": group-mates always see through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FogOfWarStealth {
    /// Mode 0 (default): only group-mates (`IsInGroup`).
    #[default]
    Group,
    /// Mode 1: any cooperating unit (`CanCooperate` — same team in vanilla).
    Cooperate,
}

/// Whose absolute health values are visible to a player; non-matching observers see only a
/// percentage (`Visibility.FogOfWar.Health`). upstream: `CONFIG_UINT32_FOGOFWAR_HEALTH`
/// (`Unit::IsFogOfWarVisibleHealth`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FogOfWarHealth {
    /// Mode 0 (default): only group-mates (ignoring charms).
    #[default]
    Group,
    /// Mode 1: any same-team player.
    Team,
    /// Mode 2: everyone (no health fog-of-war).
    Everyone,
}

/// Whose absolute stat values are visible to a player (`Visibility.FogOfWar.Stats`). upstream:
/// `CONFIG_UINT32_FOGOFWAR_STATS` (`Unit::IsFogOfWarVisibleStats`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FogOfWarStats {
    /// Mode 0 (default): only self and one's own summons.
    #[default]
    OwnOnly,
    /// Mode 1: any same-team player.
    Team,
    /// Mode 2: everyone (no stat fog-of-war).
    Everyone,
}

/// Visibility distances (yards) and stealth fog-of-war (`Visibility.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Visibility {
    /// Player/creature visibility distance on the continents (`Visibility.Distance.Continents`).
    pub distance_continents: f32,
    /// Visibility distance inside instances (`Visibility.Distance.Instances`).
    pub distance_instances: f32,
    /// Visibility distance in battlegrounds/arenas (`Visibility.Distance.BGArenas`).
    pub distance_bg_arenas: f32,
    /// Who sees through another player's stealth/invisibility (`Visibility.FogOfWar.Stealth`).
    pub fog_of_war_stealth: FogOfWarStealth,
    /// Who sees another player's absolute health (`Visibility.FogOfWar.Health`).
    pub fog_of_war_health: FogOfWarHealth,
    /// Who sees another player's absolute stats (`Visibility.FogOfWar.Stats`). Vestigial in CMaNGOS
    /// classic too: `Unit::IsFogOfWarVisibleStats` is declared and defined but called from nowhere
    /// (unlike its `…Stealth` and `…Health` siblings), so the option reaches no behaviour there
    /// either. Inert here by design — wiring it would add stat-hiding the reference does not have.
    pub fog_of_war_stats: FogOfWarStats,
    /// How often a player's surroundings are re-scanned for aggro, in ms
    /// (`Visibility.AIRelocationNotifyDelay`). Upstream schedules one AI notify this long after a
    /// unit relocates, and the notify is what runs the proximity aggro check; this port scans from
    /// the player side, so the same number becomes the interval between a player's scans. `0`
    /// scans every world tick.
    pub ai_relocation_notify_delay: u32,
    /// How far a **guard** or a **charmed/pet** unit's AI notices a unit moving nearby
    /// (`GuarderSight`), in yards. This is the AI's sight window, not the client's draw distance:
    /// it decides whether a scripted NPC is told "someone came into view" at all. Every other
    /// creature notices at 166 yards; a guard or a charmed unit is deliberately short-sighted so a
    /// city guard does not react to a brawl three streets away.
    pub sight_guarder: f32,
}

impl Default for Visibility {
    fn default() -> Self {
        Self {
            distance_continents: 100.0,
            distance_instances: 170.0,
            distance_bg_arenas: 533.0,
            fog_of_war_stealth: FogOfWarStealth::default(),
            fog_of_war_health: FogOfWarHealth::default(),
            fog_of_war_stats: FogOfWarStats::default(),
            ai_relocation_notify_delay: 1000,
            // upstream: `setConfigPos(CONFIG_FLOAT_SIGHT_GUARDER, "GuarderSight", 50.0f)`
            // (World.cpp:469).
            sight_guarder: 50.0,
        }
    }
}

/// Battleground behaviour (`Battleground.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Battleground {
    /// Apply the Deserter debuff on leaving a BG early (`Battleground.CastDeserter`).
    pub cast_deserter: bool,
    /// Announce when a player joins a BG queue (`Battleground.QueueAnnouncer.Join`). Vestigial in
    /// CMaNGOS classic too: registered into `CONFIG_BOOL_BATTLEGROUND_QUEUE_ANNOUNCER_JOIN` and
    /// read by no code path (only its `.Start` sibling has one). Inert here by design.
    pub queue_announcer_join: bool,
    /// Announce when a BG is about to start (`Battleground.QueueAnnouncer.Start`).
    pub queue_announcer_start: bool,
    /// Record detailed score statistics (`Battleground.ScoreStatistics`).
    pub score_statistics: bool,
    /// Invitation policy (`Battleground.InvitationType`): `0` invites the greedy first-come fill,
    /// anything else runs a balancing pass over the selection pools first.
    ///
    /// Inert here, and not because the pass is unported: this port's queue holds *players*, not
    /// party-sized groups, so the greedy fill already takes exactly the same count from each side
    /// and the balancing loop's `abs(diffAli - diffHorde) > 1` condition can never be true. The pass
    /// exists upstream to fit whole parties into equal teams. (The underlying difference — that a
    /// queued party can be split across a pop here — is a separate gap from this option.)
    pub invitation_type: u32,
    /// Timer before an unbalanced BG ends early, in ms (`BattleGround.PrematureFinishTimer`).
    pub premature_finish_timer: u32,
    /// How long a premade group waits for an opposing premade before it falls back to the normal
    /// queue (`BattleGround.PremadeGroupWaitForMatch`). Inert here for the same reason as
    /// [`Self::invitation_type`]: this port has no separate premade queue for it to hold a group in
    /// — every party member is queued individually — so there is nothing to wait on.
    pub premade_group_wait_for_match: bool,
}

impl Default for Battleground {
    fn default() -> Self {
        Self {
            cast_deserter: true,
            queue_announcer_join: false,
            queue_announcer_start: false,
            score_statistics: false,
            invitation_type: 0,
            premature_finish_timer: 300_000,
            premade_group_wait_for_match: false,
        }
    }
}

/// Outdoor PvP toggles (`OutdoorPvp.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct OutdoorPvp {
    /// Silithus outdoor PvP enabled (`OutdoorPvp.SIEnabled`).
    pub si_enabled: bool,
    /// Eastern Plaguelands outdoor PvP enabled (`OutdoorPvp.EPEnabled`).
    pub ep_enabled: bool,
}

impl Default for OutdoorPvp {
    fn default() -> Self {
        Self {
            si_enabled: true,
            ep_enabled: true,
        }
    }
}

/// Meeting-stone LFG behaviour (`LFG.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Lfg {
    /// Automatically match players into groups (`LFG.Matchmaking`).
    pub matchmaking: bool,
    /// Seconds before matchmaking forms a partial group (`LFG.MatchmakingTimer`).
    pub matchmaking_timer: u32,
}

impl Default for Lfg {
    fn default() -> Self {
        Self {
            matchmaking: false,
            matchmaking_timer: 600,
        }
    }
}

/// Game Master defaults and visibility (`GM.*`). Levels are security tiers (0 player … 3 admin).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Gm {
    /// GM-mode state at login (`GM.LoginState`): 0 = off, 1 = on, 2 = last state.
    pub login_state: u32,
    /// GM visibility at login (`GM.Visible`): 0 = invisible, 1 = visible, 2 = last state.
    pub visible: u32,
    /// Whether GMs accept tickets at login (`GM.AcceptTickets`).
    pub accept_tickets: u32,
    /// Security tier that may accept tickets (`GM.AcceptTicketsLevel`).
    pub accept_tickets_level: u32,
    /// GM chat-tag state at login (`GM.Chat`).
    pub chat: u32,
    /// Security tier that gets the GM chat tag (`GM.ChatLevel`).
    pub chat_level: u32,
    /// Minimum security tier that moderates any chat channel without being one of its moderators
    /// (`GM.ChannelModerationLevel`). A GM at or above it skips the join password, kicks/bans and
    /// unbans, sets the password/owner/member flags, toggles announcements and moderation, and
    /// speaks through a moderated channel. **`0` disables the bypass entirely** — it is not "every
    /// tier passes", because upstream guards the whole test on the level being non-zero.
    pub channel_moderation_level: u32,
    /// Minimum security tier whose channel joins and leaves are not announced
    /// (`GM.ChannelSilentJoinLevel`). `0` disables it, which is the default — silent joining is
    /// opt-in.
    pub channel_silent_join_level: u32,
    /// GM whisper-acceptance state (`GM.WhisperingTo`).
    pub whispering_to: u32,
    /// Security tier hidden from the in-game GM list (`GM.InGMList.Level`).
    pub in_gm_list_level: u32,
    /// Security tier hidden from the `/who` list (`GM.InWhoList.Level`).
    pub in_who_list_level: u32,
    /// Log GM trades (`GM.LogTrade`).
    pub log_trade: bool,
    /// Security tier new GM characters start at (`GM.StartLevel`).
    pub start_level: u32,
    /// Allow a GM to target higher-security accounts (`GM.LowerSecurity`).
    pub lower_security: bool,
    /// Aura applied to make a GM invisible (`GM.InvisibleAura`).
    pub invisible_aura: u32,
    /// Whether the in-game help-ticket queue starts open (`GM.TicketsQueueStatus`). With it
    /// closed, the client's help window reports the queue unavailable and every ticket
    /// create/read/update/abandon is refused. `.tickets queue on|off` flips it at runtime; this key
    /// only decides where it starts.
    pub tickets_queue_status: bool,
    /// Minimum security tier that may train a profession spell below its level requirement
    /// (`TradeSkill.GMIgnore.Level`; default `SEC_CONSOLE` = 4, so no in-game GM bypasses).
    pub trade_skill_gmignore_level: u32,
    /// Minimum security tier that may train a profession spell below its skill requirement
    /// (`TradeSkill.GMIgnore.Skill`; default `SEC_CONSOLE` = 4).
    pub trade_skill_gmignore_skill: u32,
    /// Minimum security tier that ignores the primary-profession limit
    /// (`TradeSkill.GMIgnore.MaxPrimarySkillsCount`; default `SEC_CONSOLE` = 4, so no in-game GM
    /// bypasses). At or above it a character gets 10 primary-profession slots instead of
    /// [`Server::max_primary_trade_skill`], which is what lets a GM `.learn` every profession.
    // upstream: classic/src/game/World/World.cpp:585
    // (`setConfigMinMax(CONFIG_UINT32_TRADE_SKILL_GMIGNORE_MAX_PRIMARY_COUNT,
    // "TradeSkill.GMIgnore.MaxPrimarySkillsCount", SEC_CONSOLE, SEC_PLAYER, SEC_CONSOLE)`)
    // → classic/src/game/Entities/Player.cpp `Player::InitPrimaryProfessions` (:18022) and the
    // free-slot recount in `Player::removeSpell` (:3557)
    pub trade_skill_gmignore_max_primary_skills_count: u32,
}

impl Default for Gm {
    fn default() -> Self {
        Self {
            login_state: 2,
            visible: 2,
            accept_tickets: 2,
            accept_tickets_level: 2,
            chat: 2,
            chat_level: 1,
            // upstream: World.cpp:597-598 — `GM.ChannelModerationLevel` 1 (SEC_MODERATOR),
            // `GM.ChannelSilentJoinLevel` 0 (off).
            channel_moderation_level: 1,
            channel_silent_join_level: 0,
            whispering_to: 2,
            in_gm_list_level: 3,
            in_who_list_level: 3,
            log_trade: true,
            start_level: 1,
            lower_security: false,
            invisible_aura: 31_748,
            tickets_queue_status: true,
            trade_skill_gmignore_level: 4,
            trade_skill_gmignore_skill: 4,
            // upstream: `setConfigMinMax(..., "TradeSkill.GMIgnore.MaxPrimarySkillsCount",
            // SEC_CONSOLE, SEC_PLAYER, SEC_CONSOLE)` — SEC_CONSOLE is 4.
            trade_skill_gmignore_max_primary_skills_count: 4,
        }
    }
}

/// Group behaviour (`Group.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Group {
    /// Seconds an offline leader keeps leadership before it passes on (`Group.OfflineLeaderDelay`).
    pub offline_leader_delay: u32,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            offline_leader_delay: 300,
        }
    }
}

/// Guild behaviour (`Guild.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Guild {
    /// Number of guild event-log records kept (`Guild.EventLogRecordsCount`). Inert here by design:
    /// the log's only 1.12-observable effect upstream is remembering who invited a player, so a
    /// decline can notify them (`Guild::GetGuildInviter` → `SMSG_GUILD_DECLINE`) — and this port
    /// answers that from the live invite registry instead. The 1.12 client has no event-log query
    /// opcode (`MSG_GUILD_EVENT_LOG_QUERY` arrives with 2.x), and upstream's own read path has the
    /// config consult commented out in favour of a hardcoded cap, so a persisted ring buffer here
    /// would be write-only.
    pub event_log_records_count: u32,
}

impl Default for Guild {
    fn default() -> Self {
        Self {
            event_log_records_count: 100,
        }
    }
}

/// Cross-faction interaction toggles (`AllowTwoSide.*`). All default off (retail-faithful).
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct AllowTwoSide {
    /// Both factions on one account (`AllowTwoSide.Accounts`).
    pub accounts: bool,
    /// Cross-faction `/say`/`/yell` (`AllowTwoSide.Interaction.Chat`).
    pub interaction_chat: bool,
    /// Cross-faction custom channels (`AllowTwoSide.Interaction.Channel`).
    pub interaction_channel: bool,
    /// Cross-faction grouping (`AllowTwoSide.Interaction.Group`).
    pub interaction_group: bool,
    /// Cross-faction guilds (`AllowTwoSide.Interaction.Guild`).
    pub interaction_guild: bool,
    /// Cross-faction trading (`AllowTwoSide.Interaction.Trade`).
    pub interaction_trade: bool,
    /// Cross-faction auctions (`AllowTwoSide.Interaction.Auction`).
    pub interaction_auction: bool,
    /// Cross-faction mail (`AllowTwoSide.Interaction.Mail`).
    pub interaction_mail: bool,
    /// See the other faction in `/who` (`AllowTwoSide.WhoList`).
    pub who_list: bool,
    /// Befriend the other faction (`AllowTwoSide.AddFriend`).
    pub add_friend: bool,
}

/// WASM plugin layer settings (`Plugins.*`). This is an OMaNGOS extension, not a CMaNGOS key —
/// there is no native equivalent. The server loads enabled plugins from [`dir`](Self::dir) at
/// startup and dispatches world events into them.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Plugins {
    /// Master switch (`Plugins.Enabled`). When off, no plugin components are loaded or dispatched —
    /// the world server runs exactly as if the layer were absent. Defaults **on** when the plugin
    /// layer is compiled in (the `plugins` feature, which the world server enables by default) and
    /// off otherwise — a `--no-default-features` build never registers a dispatch factory, so the
    /// flag is moot there.
    pub enabled: bool,
    /// Directory holding plugin component files, one `<name>.wasm` per installed plugin
    /// (`Plugins.Dir`), where `<name>` is the plugin's manifest/registry name. A relative path
    /// resolves against the server's working directory. Defaults to `data/plugins`.
    ///
    /// That default is the same path `just plugin-deploy` writes to and the same one the container
    /// image mounts at `/data/plugins`, so a freshly built plugin is loaded by every way of running
    /// the server without configuring anything. It used to default to `plugins/`, which is the plugin
    /// *source* workspace — a server started with no config then silently loaded whatever stale
    /// artifacts happened to be sitting next to the sources, and a deploy appeared to do nothing.
    pub dir: PathBuf,
}

impl Default for Plugins {
    fn default() -> Self {
        Self {
            // On when the layer is compiled in: a default-features world-server build ships with
            // plugins live, while a `--no-default-features` build (no `world-core/plugins`, no
            // dispatch factory) leaves the moot flag off.
            enabled: cfg!(feature = "plugins"),
            dir: PathBuf::from("data/plugins"),
        }
    }
}

impl Plugins {
    /// Resolves the component file for a plugin `name`: `<dir>/<name>.wasm`.
    ///
    /// Returns `None` if `name` is not a safe single filename component — empty, `.`/`..`, or
    /// containing anything outside `[A-Za-z0-9._-]` (notably path separators). A plugin name comes
    /// from the registry, but validating here guarantees a resolved path can never escape the
    /// configured plugins directory.
    #[must_use]
    pub fn component_path(&self, name: &str) -> Option<PathBuf> {
        let safe = !name.is_empty()
            && name != "."
            && name != ".."
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        safe.then(|| self.dir.join(format!("{name}.wasm")))
    }
}

/// `.wp export`'s destination (`Wp.*`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Wp {
    /// Directory `.wp export` writes into (`Wp.ExportDir`). Created on first use.
    pub export_dir: PathBuf,
}

impl Default for Wp {
    fn default() -> Self {
        Self {
            export_dir: PathBuf::from("wp-export"),
        }
    }
}

impl Wp {
    /// Resolves a GM-supplied export file NAME to a path inside [`Self::export_dir`].
    ///
    /// Returns `None` unless `name` is a safe single filename component — not empty, not `.` or
    /// `..`, and nothing outside `[A-Za-z0-9._-]` (notably no path separators).
    ///
    /// **This is a deliberate divergence.** Upstream hands the raw chat token to
    /// `std::ofstream::open` (`Level2.cpp:3557`), which is an arbitrary-file-overwrite primitive
    /// running as the server process user, with partly GM-chosen bytes. This port has answered the
    /// same question twice before and answers it the same way here: see
    /// [`Plugins::component_path`] above, which this is modelled on verbatim, and
    /// `playerbot-host`'s `bot_data_path`, which confines a name that likewise arrives from chat.
    #[must_use]
    pub fn export_path(&self, name: &str) -> Option<PathBuf> {
        let safe = !name.is_empty()
            && name != "."
            && name != ".."
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        safe.then(|| self.export_dir.join(name))
    }
}

impl ServerConfig {
    /// The level a newly created character starts at: `GM.StartLevel` for a staff account
    /// (`SEC_MODERATOR` and above), otherwise `StartPlayerLevel`.
    ///
    /// Lives here rather than at the creation call site because both halves of the decision are
    /// config values, and because a `security_level >=` comparison in `bin/` is (rightly) banned by
    /// the `gm-tier-comes-from-the-leaf-table` lint — that rule guards *command* tiers, and this is
    /// not one, so the test belongs on the side of the wall where the constants live.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::Create` — `if (GetSession()->
    /// GetSecurity() >= SEC_MODERATOR) SetUInt32Value(UNIT_FIELD_LEVEL, CONFIG_UINT32_START_GM_LEVEL)`
    #[must_use]
    pub fn start_level_for(&self, security_level: u8) -> u8 {
        if security_level >= crate::commands::security::MODERATOR {
            u8::try_from(self.gm.start_level).unwrap_or(u8::MAX)
        } else {
            self.server.start_player_level
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `.wp export`'s destination is a NAME inside the configured directory, never a path.
    ///
    /// Upstream hands the raw chat token to `std::ofstream::open`, which is an arbitrary-file
    /// overwrite running as the server user. This is the deliberate divergence, and these are the
    /// forms it has to refuse.
    ///
    /// Mutation-checked: drop the `..` test and case 2 fails; drop the byte allowlist and cases
    /// 3-5 fail; drop the `is_empty` test and case 1 fails.
    #[test]
    fn the_waypoint_export_path_cannot_escape_its_directory() {
        let wp = Wp::default();
        assert_eq!(
            wp.export_path("shadowfang"),
            Some(PathBuf::from("wp-export/shadowfang"))
        );
        assert_eq!(
            wp.export_path("path.sql"),
            Some(PathBuf::from("wp-export/path.sql"))
        );
        // 1. empty, 2. traversal, 3-5. separators and an absolute path.
        assert_eq!(wp.export_path(""), None);
        assert_eq!(wp.export_path(".."), None);
        assert_eq!(wp.export_path("."), None);
        assert_eq!(wp.export_path("../../etc/passwd"), None);
        assert_eq!(wp.export_path("sub/dir"), None);
        assert_eq!(wp.export_path("/etc/passwd"), None);
        assert_eq!(wp.export_path("a\\b"), None);
    }

    /// Exact f32 equality without tripping `clippy::float_cmp` — config values are exact literals.
    fn bits_eq(got: f32, want: f32) -> bool {
        got.to_bits() == want.to_bits()
    }

    #[test]
    fn defaults_match_the_mangosd_conf_dist() {
        let config = ServerConfig::default();
        assert_eq!(config.server.max_player_level, 60);
        assert!(bits_eq(config.rate.xp.kill, 1.0));
        assert_eq!(config.quests.low_level_hide_diff, 5);
        assert_eq!(config.corpse.decay_normal, 300);
    }

    /// A fishing pool can fail at low skill unless the operator turns that off: both upstream
    /// sources default `SkillFail.Possible.FishingPool` to on, and so does an empty `[skill_fail]`.
    ///
    /// upstream: classic/src/game/World/World.cpp:641 (`"SkillFail.Possible.FishingPool", true`)
    /// and classic/src/mangosd/mangosd.conf.dist.in (`SkillFail.Possible.FishingPool = 1`)
    #[test]
    fn a_fishing_pool_can_fail_by_default() {
        assert!(SkillFail::default().possible_fishing_pool);
        let config: ServerConfig =
            toml::from_str("[skill_fail]\nloot_fishing = false\n").expect("valid config");
        assert!(config.skill_fail.possible_fishing_pool);
        assert!(!config.skill_fail.loot_fishing && !config.skill_fail.gain_fishing);
    }

    #[test]
    fn corpse_decay_maps_each_rank_to_its_timer() {
        let corpse = Corpse::default();
        assert_eq!(corpse.decay_for_rank(0), 300, "normal");
        assert_eq!(corpse.decay_for_rank(1), 600, "elite");
        assert_eq!(corpse.decay_for_rank(2), 1200, "rare-elite");
        assert_eq!(corpse.decay_for_rank(3), 3600, "world boss");
        assert_eq!(corpse.decay_for_rank(4), 900, "rare");
        assert_eq!(
            corpse.decay_for_rank(9),
            300,
            "unknown ranks fall back to normal"
        );
    }

    #[test]
    fn a_partial_toml_layers_over_the_defaults() {
        // Arrange: override only two nested keys.
        let toml = "[server]\nmax_player_level = 1\n\n[rate.xp]\nkill = 2.0\n";

        // Act
        let config: ServerConfig = toml::from_str(toml).expect("valid config");

        // Assert: the overrides take, everything else keeps its default.
        assert_eq!(config.server.max_player_level, 1);
        assert!(bits_eq(config.rate.xp.kill, 2.0));
        assert!(
            bits_eq(config.rate.xp.quest, 1.0),
            "unspecified keys keep defaults"
        );
        assert_eq!(config.server.start_player_money, 0);
    }

    #[test]
    fn plugins_default_tracks_the_compiled_in_feature_and_uses_the_deploy_dir() {
        let plugins = Plugins::default();
        assert_eq!(
            plugins.enabled,
            cfg!(feature = "plugins"),
            "the layer defaults on when compiled in, off otherwise"
        );
        assert_eq!(
            plugins.dir,
            PathBuf::from("data/plugins"),
            "the default is where `just plugin-deploy` writes and where the image mounts /data/plugins; \
             pointing it at the plugin source workspace loaded stale artifacts instead"
        );
    }

    #[test]
    fn component_path_resolves_safe_names_and_rejects_traversal() {
        let plugins = Plugins {
            enabled: true,
            dir: PathBuf::from("/srv/wow/plugins"),
        };

        // Arrange / Act / Assert: a plain manifest name resolves under the directory.
        assert_eq!(
            plugins.component_path("hello"),
            Some(PathBuf::from("/srv/wow/plugins/hello.wasm"))
        );
        assert_eq!(
            plugins.component_path("my_plugin-2.0"),
            Some(PathBuf::from("/srv/wow/plugins/my_plugin-2.0.wasm"))
        );

        // Anything that could escape the directory is rejected.
        for bad in ["../etc/passwd", "a/b", "a\\b", "..", ".", "", "na/me"] {
            assert_eq!(
                plugins.component_path(bad),
                None,
                "unsafe plugin name `{bad}` must not resolve"
            );
        }
    }

    /// `CharDelete.Method` is registered with `setConfigMinMax(..., 0, 0, 1)`, so a value outside
    /// that range is not "clamped to 1" — upstream logs it and falls back to the registered
    /// default, which is 0 (delete outright).
    #[test]
    fn an_out_of_range_char_delete_method_falls_back_to_deleting_outright() {
        for (configured, expected) in [(0, 0), (1, 1), (2, 0), (99, 0), (u32::MAX, 0)] {
            let char_delete = CharDelete {
                method: configured,
                ..CharDelete::default()
            };
            assert_eq!(
                char_delete.clamped_method(),
                expected,
                "CharDelete.Method = {configured}"
            );
        }
    }

    /// `CharDelete.MinLevel` is a FLOOR on the soft delete, not a switch: below it the deletion is
    /// always the outright removal, whatever the method says. Method 0 never keeps a row at any
    /// level, and a `MinLevel` past the level cap is clamped to the cap so a misconfiguration
    /// cannot disable soft deletion for a max-level character.
    #[test]
    fn char_delete_keeps_the_row_only_at_or_above_the_min_level() {
        let unlinking = |min_level| CharDelete {
            method: 1,
            min_level,
            keep_days: 30,
        };

        // No floor: every level is unlinked.
        assert!(unlinking(0).keeps_row(1, 60));
        assert!(unlinking(0).keeps_row(60, 60));

        // A floor of 10: level 9 is erased, level 10 is the first that is kept.
        assert!(!unlinking(10).keeps_row(9, 60));
        assert!(unlinking(10).keeps_row(10, 60));
        assert!(unlinking(10).keeps_row(60, 60));

        // Method 0 never keeps anything.
        let erasing = CharDelete {
            method: 0,
            min_level: 0,
            keep_days: 30,
        };
        assert!(!erasing.keeps_row(60, 60));

        // Upstream registers MinLevel with a max of MaxPlayerLevel; a larger value is clamped
        // there, so a level-60 character on a 60 cap is still kept.
        assert!(unlinking(999).keeps_row(60, 60));
        assert!(!unlinking(999).keeps_row(59, 60));
    }

    /// `PlayerSave.Stats.MinLevel = 0` disables the armory snapshot outright — it is NOT "level 0
    /// and up". That distinction is the whole default: the table stays empty unless an operator
    /// asks for it.
    #[test]
    fn the_stats_snapshot_defaults_to_off_and_is_a_level_floor_when_on() {
        use crate::entities::stats_snapshot_wanted;

        assert_eq!(PlayerSave::default().stats_min_level, 0);
        assert!(!stats_snapshot_wanted(1, 0));
        assert!(!stats_snapshot_wanted(60, 0));

        assert!(!stats_snapshot_wanted(9, 10));
        assert!(stats_snapshot_wanted(10, 10));
        assert!(stats_snapshot_wanted(60, 10));
    }

    /// The GM primary-profession bypass: below the configured tier a character gets
    /// `MaxPrimaryTradeSkill`, at or above it the flat 10 upstream hardcodes. The default tier is
    /// `SEC_CONSOLE` (4), which no in-game session holds, so nobody bypasses by default.
    #[test]
    fn only_a_console_tier_account_bypasses_the_primary_profession_limit() {
        use crate::update::max_primary_professions;

        let config = ServerConfig::default();
        assert_eq!(config.server.max_primary_trade_skill, 2);
        assert_eq!(config.gm.trade_skill_gmignore_max_primary_skills_count, 4);
        for tier in 0..=3 {
            assert_eq!(
                max_primary_professions(tier, &config),
                2,
                "tier {tier} must not bypass at the default setting"
            );
        }
        assert_eq!(max_primary_professions(4, &config), 10);

        // Lowered to SEC_GAMEMASTER, tiers 2+ bypass and 0/1 do not.
        let mut lowered = ServerConfig::default();
        lowered.gm.trade_skill_gmignore_max_primary_skills_count = 2;
        assert_eq!(max_primary_professions(1, &lowered), 2);
        assert_eq!(max_primary_professions(2, &lowered), 10);
    }
}
