//! `RandomMgrWorld` — module-level interface the Rust random-playerbot
//! manager (Phase H of the migration) uses to reach `CMaNGOS`.
//!
//! Phase H moves the old `playerbot/RandomPlayerbotMgr.cpp` (≈4100 LOC)
//! into the Rust `playerbot` crate's `random_mgr` module. Like the
//! neighbouring [`LoginWorld`](crate::LoginWorld),
//! [`ItemWorld`](crate::ItemWorld) and
//! [`RandomFactoryWorld`](crate::RandomFactoryWorld) traits, every entry
//! here is a module-level call — nothing is per-bot, because the manager
//! itself is the singleton that owns the per-bot state.
//!
//! Responsibility split mirrors the legacy C++ class:
//!
//! * **Event KV store** — reads/writes against
//!   `ai_playerbot_random_bots` (one row per bot × event name).
//! * **Per-bot action dispatch** — `Randomize`, `Revive`, `ChangeStrategy`,
//!   `Refresh`, `Teleport`, etc. The bridge owns the `PlayerbotFactory`
//!   and `Player*` objects; Rust just issues the commands.
//! * **Teleport cache building** — `ai_playerbot_tele_cache` and its RPG
//!   flavour live in DB tables; the bridge populates them on demand from
//!   creature / game-object / quest-pool iteration.
//! * **BG/LFG/arena queue inspection** — the queue tables live in `CMaNGOS`
//!   globals; the bridge reads them into POD snapshots the worker tick
//!   consumes.
//! * **Auction house mirror** — `sAuctionMgr` scrape into a per-item price
//!   table.
//! * **Misc globals** — world diff, max level, "is shutting down" flag,
//!   current `MSTime` for DB delay tracking, RNG range for `urand`.
//!
//! The production implementation lives in `playerbot-host`;
//! [`MockRandomMgrWorld`] — feature-gated under `mock` — is the pure-Rust
//! fixture impl used by the `crates/playerbot` random-mgr tests.

/// One row from the `ai_playerbot_random_bots` table — the on-disk form
/// of the event KV store that drives `Randomize`, `logout`, `login`,
/// `bot_count` and every other runtime event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventRow {
    pub bot: u32,
    pub event: String,
    /// Numeric payload — most events store a cooldown or count here.
    pub value: u32,
    /// Seconds since epoch the row was last written.
    pub last_change_time: u32,
    /// TTL in seconds; `0` means "no TTL, don't expire".
    pub valid_in: u32,
    /// Free-form text payload — some events carry a reason string.
    pub data: String,
}

/// Snapshot of a real player used to evaluate player-level syncing,
/// distance gates on `CheckPlayers`, and "log in when a real player is
/// around" gating.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RealPlayerLevel {
    pub level: u32,
    /// Accumulated played time; used to recognise level-1 brand-new
    /// characters the legacy code ignored for level-averaging.
    pub total_time: u32,
}

/// World-diff summary used by [`RandomMgrWorld::world_diff_sample`].
/// Mirrors the three values the legacy C++ `ScaleBotActivity` pulled
/// from `sWorld` to drive the PID controller.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct WorldDiffSample {
    pub current_diff_ms: f32,
    pub average_diff_ms: f32,
    pub max_diff_ms: f32,
}

/// BG / Arena queue row used by `CheckBgQueue`. One per (queue type,
/// bracket id, team) cell the legacy C++ counter matrix stored.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BgQueueEntry {
    pub queue_type: u32,
    pub bracket_id: u32,
    /// `0 = Alliance`, `1 = Horde` — matches the C++ `TeamId` convention.
    pub team_id: u32,
    /// `true` if this row is a bot, `false` if it is a real player.
    pub is_bot: bool,
    /// Bot level (for bracketing). 0 on player rows.
    pub level: u32,
    pub map_id: u32,
    /// Arena team rating bucket — only populated when `arena_type != 0`.
    pub arena_rating: u32,
    /// Arena team type: `0 = non-arena`, `2 = 2v2`, `3 = 3v3`, `5 = 5v5`.
    pub arena_type: u8,
}

/// One player waiting in the meeting-stone queue, as `CheckLfgQueue` reads it: every solo-queued
/// player and every member of a queued group, humans and bots.
/// upstream: the `LFGPlayerQueueInfo` / `LFGGroupQueueInfo` reads of
/// `RandomPlayerbotMgr::CheckLfgQueue` (`MANGOSBOT_ZERO`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct LfgQueueEntry {
    /// The player's low guid.
    pub guid: u32,
    /// `0` Alliance, `1` Horde.
    pub team_id: u8,
    /// The meeting stone's `areaID` queued for.
    pub area_id: u32,
    /// A server-side bot rather than a human.
    pub is_bot: bool,
    /// Queued as a group member.
    pub grouped: bool,
    /// The LFG roles the player may fill (solo), or those the queued group still lacks.
    pub roles: u8,
    /// Solo wait so far, ms (`0` for a group member).
    pub time_in_lfg_ms: u32,
    /// The continent of the player's closest graveyard.
    pub grave_map_id: u32,
}

/// Auction-house mirror row — one per row in the live auction table.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AhMirrorRow {
    /// The `vanilla.auction.id` primary key so in-map bots can buy out a listing directly.
    pub auction_id: u32,
    pub item_id: u32,
    pub buyout: u32,
    pub count: u32,
    /// The auction owner's low guid, so a bot never undercuts its own listing. upstream:
    /// `AuctionEntry::owner`.
    pub owner: u32,
    /// The auction house (0 Alliance, 1 Horde, 2 neutral), so a bot counts only its own faction's
    /// listings.
    pub house: u8,
}

/// One live auction as the server-side AuctionHouseBot's buy phase sees it. Unlike [`AhMirrorRow`]
/// (which only carries what the price mirror needs), this carries the auction id and the current
/// bid/bidder the bot needs to decide whether to out-bid or buy out a listing. upstream: the
/// `AuctionEntry` fields `AhBot::Answer` reads.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AhListingRow {
    /// The auction id.
    pub id: u32,
    /// The pool discriminant (`0 = Alliance`, `1 = Horde`, `2 = Neutral`), matching
    /// `auction::HouseType::code`.
    pub house: u8,
    /// The listed item's template entry.
    pub item_entry: u32,
    /// Stack size.
    pub item_count: u32,
    /// The seller's low guid.
    pub owner: u32,
    /// The starting (minimum) bid.
    pub start_bid: u32,
    /// The current high bid (0 = no bids yet).
    pub current_bid: u32,
    /// The buyout price (0 = none).
    pub buyout: u32,
    /// The current high bidder's low guid (0 = none).
    pub bidder: u32,
}

/// A new auction the AHbot wants to post. The host mints the `item_instance` + auction ids and the
/// stock item itself; this carries only the listing parameters. upstream: the `AuctionEntry`
/// `AhBot::AddAuction` builds.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AhbotPost {
    /// The target pool (`0 = Alliance`, `1 = Horde`, `2 = Neutral`).
    pub house: u8,
    /// The AHbot system character that owns the listing.
    pub owner: u32,
    /// The item template to conjure and list.
    pub item_entry: u32,
    /// Stack size.
    pub item_count: u32,
    /// The starting (minimum) bid for the whole stack.
    pub start_bid: u32,
    /// The buyout price for the whole stack.
    pub buyout: u32,
    /// Unix-second expiry time.
    pub expire_time: i64,
}

/// A bid the AHbot wants to place on an existing (player) listing. A "buyout" is expressed as a bid
/// at the buyout price — it settles to the AHbot at expiry through the ordinary auction sweep, so the
/// dispatch is a plain bid update either way (immediate buyout settlement is a v2 refinement).
/// upstream: the `AuctionEntry::bid`/`bidder` write in `AhBot::Answer`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AhbotBid {
    /// The auction to bid on.
    pub auction_id: u32,
    /// The new high bid (whole stack).
    pub bid: u32,
    /// The AHbot system character placing the bid.
    pub bidder: u32,
    /// When true the bid equals the buyout and the host resolves the sale immediately (mailing the
    /// seller the proceeds and the item to the AHbot); otherwise it is escrowed and settles at expiry.
    pub is_buyout: bool,
}

/// A price-negotiation mail the AHbot sends a seller whose listing it finds overpriced. upstream: the
/// `MailDraft` in `AhBot::CheckSendMail`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct AhbotMail {
    /// The seller's low guid.
    pub receiver: u32,
    /// The listed item template (for the mail body).
    pub item_entry: u32,
    /// The listed stack size.
    pub item_count: u32,
    /// The price the AHbot proposes the seller drop to.
    pub proposed_price: u32,
}

bitflags::bitflags! {
    /// Flag bitmask for [`BotStatsSnapshotRow::flags`]. The bit values
    /// mirror the `PLAYERBOT_STATS_FLAG_*` values.
    #[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
    pub struct BotStatsFlags: u32 {
        /// `PlayerbotAI::IsActive()` — the bot ran at least one tick in
        /// the last second.
        const ACTIVE  = 1 << 0;
        /// `Player::IsAlive()` returned `false`.
        const DEAD    = 1 << 1;
        /// `Player::IsInCombat()` returned `true`.
        const COMBAT  = 1 << 2;
        /// `Player::IsTaxiFlying()` returned `true`.
        const TAXI    = 1 << 3;
        /// `Player::IsMoving()` returned `true` (and not on taxi/flight).
        const MOVING  = 1 << 4;
        /// `Player::IsMounted()` returned `true` (and not on taxi).
        const MOUNTED = 1 << 5;
        /// `Player::isAFK()` returned `true`.
        const AFK     = 1 << 6;
    }
}

/// Per-bot stats snapshot row, used by `print_stats` to build the
/// `/bot stats` chat output. Mirrors the iteration the C++
/// `PrintStats` did over the live `players` map.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BotStatsSnapshotRow {
    pub guid: u32,
    /// Mangos `Races` enum value.
    pub race: u8,
    /// Mangos `Classes` enum value.
    pub class_id: u8,
    /// `0 = Alliance, 1 = Horde`. Duplicated from the race lookup so
    /// the Rust side doesn't have to carry the race → team table.
    pub team: u8,
    pub level: u32,
    pub flags: BotStatsFlags,
}

/// One row from `ai_playerbot_named_location` — resolved by `LoadNamedLocations`.
#[derive(Clone, Debug, PartialEq)]
pub struct NamedLocationRow {
    pub name: String,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
}

/// One row of `ai_playerbot_tele_cache`. The bridge either yields
/// pre-built rows or triggers a regeneration pass that writes them back.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct TeleportRow {
    pub level: u32,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// Abstract interface the random-playerbot manager uses to reach `CMaNGOS`.
///
/// Every method is invoked from the thread that drives
/// [`random_mgr::update_tick`](../../playerbot/random_mgr/index.html) —
/// typically the Rust worker thread. Commands that mutate world state
/// (`dispatch_*`) are forwarded back to the main thread through an
/// `mpsc` channel so the vtable is free to block on the DB without
/// stalling the world update.
pub trait RandomMgrWorld: Send + Sync {
    // ─── RNG ───────────────────────────────────────────────────────────
    /// Pseudo-random integer in `[min, max]` (both inclusive). Wraps
    /// `CMaNGOS` `urand`.
    fn urand_range(&self, min: u32, max: u32) -> u32;

    // ─── World globals ─────────────────────────────────────────────────
    /// `sWorld.GetCurrentMSTime()` — unix-millisecond counter used for
    /// DB delay tracking.
    fn current_ms_time(&self) -> u32;

    /// `sWorld.IsShutdowning()` — the login-rush brake.
    fn is_shutting_down(&self) -> bool;

    /// `sWorld.getConfig(CONFIG_UINT32_MAX_PLAYER_LEVEL)` — the hard
    /// cap on random bot levels.
    fn world_max_level(&self) -> u32;

    /// Sampled world diff counters used by the PID controller.
    fn world_diff_sample(&self) -> WorldDiffSample;

    /// Async ping — `CharacterDatabase.AsyncPQuery("SELECT 1")`. The
    /// bridge records the round-trip elapsed time and exposes it via
    /// [`database_delay_ms`](Self::database_delay_ms).
    fn database_ping(&self);

    /// Last observed DB round-trip for the named database. Mirrors
    /// `sRandomPlayerbotMgr.GetDatabaseDelay("CharacterDatabase")`.
    fn database_delay_ms(&self, db: &str) -> u32;

    // ─── Event KV store (ai_playerbot_random_bots) ─────────────────────
    /// Load every row of `ai_playerbot_random_bots` with `owner = 0`.
    fn query_all_events(&self) -> Vec<EventRow>;

    /// Load every row for a specific bot (`WHERE owner = 0 AND bot = ?`).
    fn query_events_for_bot(&self, bot: u32) -> Vec<EventRow>;

    /// `REPLACE INTO ai_playerbot_random_bots (owner=0, bot, event,
    /// value, time, validIn, data)`. `time` should always be the
    /// current unix epoch seconds on the calling side.
    fn upsert_event(&self, row: &EventRow);

    /// `DELETE FROM ai_playerbot_random_bots WHERE owner = 0 AND bot =
    /// ? AND event = ?`.
    fn delete_event(&self, bot: u32, event: &str);

    /// `DELETE FROM ai_playerbot_random_bots WHERE owner = 0 AND bot =
    /// ?`. Used by `Remove(bot)`.
    fn delete_all_events_for_bot(&self, bot: u32);

    /// `DELETE FROM ai_playerbot_random_bots` — used by the console
    /// `reset` command.
    fn delete_all_events(&self);

    /// `UPDATE ai_playerbot_random_bots SET time = time + ? WHERE owner
    /// = 0 AND bot <> 0` — bumps every TTL by `delta_seconds`, called
    /// once per `SyncEventTimers` pass.
    fn bump_event_times(&self, delta_seconds: u32);

    // ─── Bot roster / per-bot actions ──────────────────────────────────
    /// Enumerate every playerbot currently owned by the manager (the
    /// `players` map in the C++ class).
    fn owned_bot_guids(&self) -> Vec<u32>;

    /// Per-bot level snapshot. Returns `None` if the guid is not in
    /// the manager's map.
    fn bot_level(&self, guid: u32) -> Option<u32>;

    /// Whether the bot carries a gathering profession (herbalism / mining / skinning) — i.e. its idle
    /// disposition is to be OUT gathering/grinding in the world rather than loitering in a city. Such
    /// bots are kept out of the RPG-hub and human-gravity relocations (which would teleport them into a
    /// capital they'd immediately leave — "teleport in, run out"); they relocate only to level-
    /// appropriate spawns where they can actually work. Defaults to `false` (the mock has no
    /// professions), so only the native world consults the character skills.
    fn bot_is_gatherer(&self, _guid: u32) -> bool {
        false
    }

    /// The bot's team (`0 = Alliance`, `1 = Horde`), or `None` if unknown. Used by BG-fill to
    /// queue bots on the under-represented side. upstream: `Player::GetTeam`.
    fn bot_team(&self, _guid: u32) -> Option<u32> {
        None
    }

    /// Whether the bot is standing inside a battleground that is still being fought — the
    /// registry's running-battleground set, so a match that has already ended (or one the bot is
    /// only queued for) answers `false`. Consulted only on the logout path, where a `true` keeps
    /// the bot in its match instead of draining it out mid-game.
    ///
    /// Defaults to `false`: only the native world can see the registry's battleground state, and a
    /// headless mock has no battlegrounds at all.
    ///
    /// upstream: classic/src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp
    /// `RandomPlayerbotMgr::ProcessBot(Player*)` (`if (player->InBattleGround()) return false;`).
    /// Called from the first-randomize gate in `step_first_randomize` and from the `.rndbot`
    /// relocation commands (both places upstream applies it — `ProcessBot` `:2295` and the
    /// `RandomTeleport` funnel `:2395`), and from the logout gate in `step_bot_lifecycle` (a path
    /// upstream does NOT apply it to — see that call site for the reasoning).
    fn bot_in_battleground(&self, _guid: u32) -> bool {
        false
    }

    /// Whether the bot is waiting in any cross-map battleground queue — including one it has
    /// already been invited into but not yet accepted. A bot about to be pulled into a match must
    /// not be relocated out from under its invitation.
    ///
    /// Defaults to `false`: only the native world can see the registry-owned queue, and a headless
    /// mock has no battlegrounds at all.
    ///
    /// upstream: classic/src/modules/PlayerBots/playerbot/RandomPlayerbotMgr.cpp
    /// `RandomPlayerbotMgr::ProcessBot(Player*)` (`if (player->InBattleGroundQueue()) return
    /// false;`, `:2298`) and the `RandomTeleport` relocation funnel (`:2398`).
    fn bot_in_battleground_queue(&self, _guid: u32) -> bool {
        false
    }

    /// True iff the given guid points at an in-world bot owned by this
    /// manager. Mirrors `GetPlayerBot(guid)`.
    fn has_player_bot(&self, guid: u32) -> bool;

    /// Issue a full `Randomize` pass on the given bot. The bridge uses
    /// `PlayerbotFactory` under the hood.
    fn dispatch_randomize(&self, guid: u32);

    /// Cheap randomise that doesn't touch equipment — mirrors
    /// `InstaRandomize(bot)`.
    fn dispatch_insta_randomize(&self, guid: u32);

    /// Like `Randomize` but starts the bot at level 1 and runs the
    /// factory once — mirrors `RandomizeFirst(bot)`.
    fn dispatch_randomize_first(&self, guid: u32);

    /// Re-apply gear + spell books without touching level / talents —
    /// mirrors `UpdateGearSpells(bot)`.
    fn dispatch_update_gear_spells(&self, guid: u32);

    /// Teach the bot its full trainable spell kit WITHOUT touching gear (the `Train` factory op). Run
    /// on max-level bots, whose full `Randomize` is skipped to protect their gear — so they still
    /// learn their abilities (a warrior with no stances can't use any ability). Default no-op so test
    /// mocks that don't dispatch factory work need not implement it.
    fn dispatch_learn_spells(&self, guid: u32) {
        let _ = guid;
    }

    /// Re-run the `Refresh` helper — mirrors `Refresh(bot)`.
    fn dispatch_refresh(&self, guid: u32);

    /// Teleport the bot to the next level-bucket location from the
    /// cache. Returns `false` when the cache entry for the bot's level
    /// is empty.
    fn dispatch_random_teleport_for_level(&self, guid: u32, active_only: bool) -> bool;

    /// Teleport the bot to a random RPG spot matching its level /
    /// faction. Returns `false` when the cache is empty.
    fn dispatch_random_teleport_for_rpg(&self, guid: u32, active_only: bool) -> bool;

    /// Run a generic teleport pass — mirrors the private
    /// `RandomTeleport(bot)` overload.
    fn dispatch_random_teleport(&self, guid: u32);

    /// Resurrect the bot (`Revive`). No-op if the bot isn't dead.
    fn dispatch_revive(&self, guid: u32);

    /// Queue the bot for `bg_type` (`battleground_template.id`) to fill a battleground a real player
    /// is waiting in. The map task re-checks eligibility. Default no-op (tests/headless). upstream:
    /// the BG-fill side of `RandomPlayerbotMgr`'s `NeedBots`.
    fn dispatch_bg_join(&self, _guid: u32, _bg_type: u32) {}

    /// Remove a random bot from the world — called by the `remove`
    /// command and by the `AddRandomBots` churn path when a bot's
    /// "logout" event has fired.
    fn dispatch_remove(&self, guid: u32);

    /// Force a logout + re-login flow on the given guid. Mirrors
    /// `MovePlayerBot(guid, newHolder)`.
    fn dispatch_logout(&self, guid: u32);

    // ─── Teleport cache (`ai_playerbot_tele_cache`) ────────────────────
    /// Read every row of `ai_playerbot_tele_cache` for the given
    /// `(map, level)` bucket. An empty vec triggers a regeneration pass
    /// on the caller.
    fn query_teleport_cache(&self) -> Vec<TeleportRow>;

    /// Rebuild the teleport cache table from scratch — iterates the
    /// creature, game-object, and quest pool tables and writes the
    /// resulting rows back into `ai_playerbot_tele_cache`. Called when
    /// [`query_teleport_cache`](Self::query_teleport_cache) returns
    /// empty.
    fn rebuild_teleport_cache(&self);

    // ─── Named locations (`ai_playerbot_named_location`) ───────────────
    /// Read every row of `ai_playerbot_named_location` (skipping
    /// fishing spots).
    fn query_named_locations(&self) -> Vec<NamedLocationRow>;

    // ─── BG / LFG queue inspection ─────────────────────────────────────
    /// Enumerate every current BG queue entry (real players + bots).
    /// The worker tick folds this into the `BgPlayers`/`BgBots` /
    /// `ArenaBots` bucket matrix.
    fn query_bg_queue(&self) -> Vec<BgQueueEntry>;

    /// Every player waiting in the meeting-stone queue (humans and bots, solo and grouped).
    fn query_lfg_queue(&self) -> Vec<LfgQueueEntry>;

    // ─── Auction house mirror ──────────────────────────────────────────
    /// Enumerate every live auction row — used by `MirrorAh`.
    fn query_ah_rows(&self) -> Vec<AhMirrorRow>;

    // ─── Server-side AuctionHouseBot (AHbot) ───────────────────────────
    /// The system character guids the AHbot posts and bids as (`AhBot::LoadRandomBots`). v1 returns
    /// the single dedicated AHbot character. Empty (the default) disables the AHbot — with no owner
    /// the listings it would post have no one to attribute them to. upstream: `AhBot::bidders`.
    fn ahbot_owner_guids(&self) -> Vec<u32> {
        Vec::new()
    }

    /// Every live auction (all three houses) with the bid/bidder fields the AHbot's buy phase needs.
    /// Drives both the buy scan and the per-category in-auction counts the sell phase measures
    /// against. upstream: the `AuctionHouseObject` scrape in `AhBot::Answer` / `InAuctionItemsBag`.
    fn query_auction_listings(&self) -> Vec<AhListingRow> {
        Vec::new()
    }

    /// Item ids any vendor stocks with unlimited supply (`npc_vendor WHERE maxcount = 0`). The AHbot
    /// excludes these from the items it posts — there is no point auctioning something players can buy
    /// from a vendor forever. upstream: `AvailableItemsBag::Load`'s `vendorItems` set.
    fn query_unlimited_vendor_items(&self) -> std::collections::HashSet<u32> {
        std::collections::HashSet::new()
    }

    /// The effective level of a quest item for pricing: `max(quest_template.QuestLevel, MinLevel)`
    /// over the quests that require it (0 = none). upstream: the `quest_template` lookup in
    /// `GetDefaultBuyPrice` for `ITEM_CLASS_QUEST`. Default 0 (tests/headless).
    fn ahbot_quest_item_level(&self, _item: u32) -> u32 {
        0
    }

    /// The AHbot's persistent market memory (history / price / category tables), or `None` when the
    /// host has not wired one (tests, headless). When absent the AHbot still posts and bids, but with
    /// no market history — neutral multipliers, flat money, no throttles. upstream: the `ahbot_*`
    /// `CharacterDatabase` tables.
    fn ahbot_store(&self) -> Option<&dyn crate::AhbotStore> {
        None
    }

    /// Mint a system-owned item and list it as a new auction. upstream: `AhBot::AddAuction`.
    fn dispatch_ahbot_post(&self, _post: &AhbotPost) {}

    /// Place the AHbot's bid (or buyout-price bid) on an existing listing. upstream: the bid write in
    /// `AhBot::Answer`.
    fn dispatch_ahbot_bid(&self, _bid: &AhbotBid) {}

    /// Deliver a price-negotiation mail to an overpriced seller. upstream: `AhBot::CheckSendMail`.
    fn dispatch_ahbot_mail(&self, _mail: &AhbotMail) {}

    /// Mark every auction owned by an AHbot system character (the [`ahbot_owner_guids`] pool) as
    /// expired by setting `expire_time = now`, so the ordinary auction sweep resolves them on its
    /// next pass. Returns the number of auctions touched. Drives the `/ahbot expire` admin command.
    /// upstream: `AhBot::Expire` (the `expireTime = GetGameTime()` loop over bot-owned auctions).
    ///
    /// [`ahbot_owner_guids`]: Self::ahbot_owner_guids
    fn expire_ahbot_auctions(&self, _now: i64) -> u32 {
        0
    }

    // ─── Real-player averaging ─────────────────────────────────────────
    /// Levels of every currently-online real player. Used by
    /// `CheckPlayers` to set `playersLevel = avg(real-player levels)`.
    fn query_real_player_levels(&self) -> Vec<RealPlayerLevel>;

    // ─── Per-bot stats snapshot ────────────────────────────────────────
    /// Snapshot of every owned bot's race/class/level/combat state.
    /// Rebuilt on demand by the console `stats` command. Default impl
    /// returns an empty vec — the mock overrides this for tests.
    fn query_bot_stats(&self) -> Vec<BotStatsSnapshotRow> {
        Vec::new()
    }

    // ─── Stats / logging ───────────────────────────────────────────────
    /// Forward a log line to `sLog.outString`.
    fn log_info(&self, _msg: &str) {}

    /// Forward a log line to `sLog.outError`.
    fn log_error(&self, _msg: &str) {}

    /// Forward a log line to `sPlayerbotAIConfig.log(file, …)`.
    /// Default: no-op.
    fn log_file(&self, _file: &str, _line: &str) {}
}

#[cfg(any(test, feature = "mock"))]
pub use mock_impl::{MockRandomMgrEvent, MockRandomMgrWorld};

#[cfg(any(test, feature = "mock"))]
mod mock_impl {
    // The mock impl is a child of its trait module; re-import its parent. Clippy exempts test
    // modules from `wildcard_imports`, so the lint only fires in the `mock`-feature library build.
    #[cfg_attr(not(test), expect(clippy::wildcard_imports))]
    use super::*;
    use parking_lot::Mutex;

    /// One recorded side effect the test can assert against.
    #[derive(Clone, Debug, PartialEq)]
    pub enum MockRandomMgrEvent {
        UpsertEvent(EventRow),
        DeleteEvent(u32, String),
        DeleteAllEventsForBot(u32),
        DeleteAllEvents,
        BumpEventTimes(u32),
        Randomize(u32),
        InstaRandomize(u32),
        RandomizeFirst(u32),
        UpdateGearSpells(u32),
        Refresh(u32),
        RandomTeleportForLevel(u32, bool),
        RandomTeleportForRpg(u32, bool),
        RandomTeleport(u32),
        Revive(u32),
        BgJoin(u32, u32),
        Remove(u32),
        Logout(u32),
        AhbotPost(AhbotPost),
        AhbotBid(AhbotBid),
        AhbotMail(AhbotMail),
        AhbotExpire(i64),
        DatabasePing,
        RebuildTeleportCache,
        LogInfo(String),
        LogError(String),
        LogFile(String, String),
    }

    /// Pure-Rust `RandomMgrWorld` impl for tests.
    pub struct MockRandomMgrWorld {
        inner: Mutex<MockState>,
        /// The optional market-memory store handed back by [`RandomMgrWorld::ahbot_store`]. Kept
        /// outside the `Mutex` (behind its own interior mutability) so it can be borrowed out for the
        /// `&dyn AhbotStore` return; install it with [`MockRandomMgrWorld::with_ahbot_store`].
        ahbot_store: Option<std::sync::Arc<crate::MockAhbotStore>>,
    }

    struct MockState {
        events: Vec<MockRandomMgrEvent>,
        event_rows: Vec<EventRow>,
        teleport_rows: Vec<TeleportRow>,
        named_locations: Vec<NamedLocationRow>,
        bg_queue: Vec<BgQueueEntry>,
        lfg_queue: Vec<LfgQueueEntry>,
        ah_rows: Vec<AhMirrorRow>,
        ahbot_owner_guids: Vec<u32>,
        ahbot_listings: Vec<AhListingRow>,
        unlimited_vendor: std::collections::HashSet<u32>,
        real_player_levels: Vec<RealPlayerLevel>,
        bot_stats: Vec<BotStatsSnapshotRow>,
        owned_guids: Vec<u32>,
        bot_levels: std::collections::HashMap<u32, u32>,
        bot_teams: std::collections::HashMap<u32, u32>,
        gatherers: std::collections::HashSet<u32>,
        in_battleground: std::collections::HashSet<u32>,
        in_battleground_queue: std::collections::HashSet<u32>,
        current_ms_time: u32,
        is_shutting_down: bool,
        world_max_level: u32,
        diff_sample: WorldDiffSample,
        database_delay_ms: u32,
        rng_cursor: u32,
    }

    impl MockRandomMgrWorld {
        #[must_use]
        pub fn new() -> Self {
            Self {
                inner: Mutex::new(MockState {
                    events: Vec::new(),
                    event_rows: Vec::new(),
                    teleport_rows: Vec::new(),
                    named_locations: Vec::new(),
                    bg_queue: Vec::new(),
                    lfg_queue: Vec::new(),
                    ah_rows: Vec::new(),
                    ahbot_owner_guids: Vec::new(),
                    ahbot_listings: Vec::new(),
                    unlimited_vendor: std::collections::HashSet::new(),
                    real_player_levels: Vec::new(),
                    bot_stats: Vec::new(),
                    owned_guids: Vec::new(),
                    bot_levels: std::collections::HashMap::new(),
                    bot_teams: std::collections::HashMap::new(),
                    gatherers: std::collections::HashSet::new(),
                    in_battleground: std::collections::HashSet::new(),
                    in_battleground_queue: std::collections::HashSet::new(),
                    current_ms_time: 0,
                    is_shutting_down: false,
                    world_max_level: 60,
                    diff_sample: WorldDiffSample::default(),
                    database_delay_ms: 0,
                    rng_cursor: 0,
                }),
                ahbot_store: None,
            }
        }

        /// Install an [`AhbotStore`](crate::AhbotStore) so [`RandomMgrWorld::ahbot_store`] yields it.
        /// The caller keeps a clone of the `Arc` to seed/assert against the same store the world
        /// hands the command handlers.
        #[must_use]
        pub fn with_ahbot_store(mut self, store: std::sync::Arc<crate::MockAhbotStore>) -> Self {
            self.ahbot_store = Some(store);
            self
        }

        /// Consume and return every recorded side effect. The internal
        /// log is cleared so tests can assert on deltas.
        pub fn events(&self) -> Vec<MockRandomMgrEvent> {
            let mut g = self.inner.lock();
            std::mem::take(&mut g.events)
        }

        pub fn set_event_rows(&self, rows: Vec<EventRow>) {
            self.inner.lock().event_rows = rows;
        }

        pub fn set_teleport_rows(&self, rows: Vec<TeleportRow>) {
            self.inner.lock().teleport_rows = rows;
        }

        pub fn set_named_locations(&self, rows: Vec<NamedLocationRow>) {
            self.inner.lock().named_locations = rows;
        }

        pub fn set_bg_queue(&self, rows: Vec<BgQueueEntry>) {
            self.inner.lock().bg_queue = rows;
        }

        pub fn set_lfg_queue(&self, rows: Vec<LfgQueueEntry>) {
            self.inner.lock().lfg_queue = rows;
        }

        pub fn set_ah_rows(&self, rows: Vec<AhMirrorRow>) {
            self.inner.lock().ah_rows = rows;
        }

        pub fn set_ahbot_owner_guids(&self, guids: Vec<u32>) {
            self.inner.lock().ahbot_owner_guids = guids;
        }

        pub fn set_ahbot_listings(&self, rows: Vec<AhListingRow>) {
            self.inner.lock().ahbot_listings = rows;
        }

        pub fn set_unlimited_vendor_items(&self, ids: std::collections::HashSet<u32>) {
            self.inner.lock().unlimited_vendor = ids;
        }

        pub fn set_real_player_levels(&self, rows: Vec<RealPlayerLevel>) {
            self.inner.lock().real_player_levels = rows;
        }

        pub fn set_bot_stats(&self, rows: Vec<BotStatsSnapshotRow>) {
            self.inner.lock().bot_stats = rows;
        }

        pub fn set_bot_levels(&self, levels: std::collections::HashMap<u32, u32>) {
            self.inner.lock().bot_levels = levels;
        }
        /// Mark `guid` as carrying a gathering profession (so `bot_is_gatherer` returns `true`).
        pub fn set_gatherer(&self, guid: u32) {
            self.inner.lock().gatherers.insert(guid);
        }
        /// Put `guid` inside a running battleground (so `bot_in_battleground` returns `true`).
        pub fn set_in_battleground(&self, guid: u32) {
            self.inner.lock().in_battleground.insert(guid);
        }
        /// Put `guid` in a battleground queue (so `bot_in_battleground_queue` returns `true`).
        pub fn set_in_battleground_queue(&self, guid: u32) {
            self.inner.lock().in_battleground_queue.insert(guid);
        }
        pub fn set_bot_teams(&self, teams: std::collections::HashMap<u32, u32>) {
            self.inner.lock().bot_teams = teams;
        }
        pub fn set_owned_guids(&self, guids: Vec<u32>) {
            self.inner.lock().owned_guids = guids;
        }

        pub fn set_current_ms_time(&self, t: u32) {
            self.inner.lock().current_ms_time = t;
        }

        pub fn set_is_shutting_down(&self, v: bool) {
            self.inner.lock().is_shutting_down = v;
        }

        pub fn set_world_max_level(&self, l: u32) {
            self.inner.lock().world_max_level = l;
        }

        pub fn set_world_diff_sample(&self, sample: WorldDiffSample) {
            self.inner.lock().diff_sample = sample;
        }

        pub fn set_database_delay_ms(&self, v: u32) {
            self.inner.lock().database_delay_ms = v;
        }
    }

    impl Default for MockRandomMgrWorld {
        fn default() -> Self {
            Self::new()
        }
    }

    impl RandomMgrWorld for MockRandomMgrWorld {
        fn urand_range(&self, min: u32, max: u32) -> u32 {
            if max <= min {
                return min;
            }
            let mut g = self.inner.lock();
            let span = max - min + 1;
            let v = min + (g.rng_cursor % span);
            g.rng_cursor = g.rng_cursor.wrapping_add(1);
            v
        }

        fn current_ms_time(&self) -> u32 {
            self.inner.lock().current_ms_time
        }

        fn is_shutting_down(&self) -> bool {
            self.inner.lock().is_shutting_down
        }

        fn world_max_level(&self) -> u32 {
            self.inner.lock().world_max_level
        }

        fn world_diff_sample(&self) -> WorldDiffSample {
            self.inner.lock().diff_sample
        }

        fn database_ping(&self) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::DatabasePing);
        }

        fn database_delay_ms(&self, _db: &str) -> u32 {
            self.inner.lock().database_delay_ms
        }

        fn query_all_events(&self) -> Vec<EventRow> {
            self.inner.lock().event_rows.clone()
        }

        fn query_events_for_bot(&self, bot: u32) -> Vec<EventRow> {
            self.inner
                .lock()
                .event_rows
                .iter()
                .filter(|r| r.bot == bot)
                .cloned()
                .collect()
        }

        fn upsert_event(&self, row: &EventRow) {
            let mut g = self.inner.lock();
            g.events.push(MockRandomMgrEvent::UpsertEvent(row.clone()));
            if let Some(existing) = g
                .event_rows
                .iter_mut()
                .find(|r| r.bot == row.bot && r.event == row.event)
            {
                *existing = row.clone();
            } else {
                g.event_rows.push(row.clone());
            }
        }

        fn delete_event(&self, bot: u32, event: &str) {
            let mut g = self.inner.lock();
            g.events
                .push(MockRandomMgrEvent::DeleteEvent(bot, event.to_string()));
            g.event_rows.retain(|r| !(r.bot == bot && r.event == event));
        }

        fn delete_all_events_for_bot(&self, bot: u32) {
            let mut g = self.inner.lock();
            g.events
                .push(MockRandomMgrEvent::DeleteAllEventsForBot(bot));
            g.event_rows.retain(|r| r.bot != bot);
        }

        fn delete_all_events(&self) {
            let mut g = self.inner.lock();
            g.events.push(MockRandomMgrEvent::DeleteAllEvents);
            g.event_rows.clear();
        }

        fn bump_event_times(&self, delta_seconds: u32) {
            let mut g = self.inner.lock();
            g.events
                .push(MockRandomMgrEvent::BumpEventTimes(delta_seconds));
            for r in &mut g.event_rows {
                r.last_change_time = r.last_change_time.saturating_add(delta_seconds);
            }
        }

        fn owned_bot_guids(&self) -> Vec<u32> {
            self.inner.lock().owned_guids.clone()
        }

        fn bot_is_gatherer(&self, guid: u32) -> bool {
            self.inner.lock().gatherers.contains(&guid)
        }

        fn bot_level(&self, guid: u32) -> Option<u32> {
            self.inner.lock().bot_levels.get(&guid).copied()
        }

        fn bot_team(&self, guid: u32) -> Option<u32> {
            self.inner.lock().bot_teams.get(&guid).copied()
        }

        fn bot_in_battleground(&self, guid: u32) -> bool {
            self.inner.lock().in_battleground.contains(&guid)
        }

        fn bot_in_battleground_queue(&self, guid: u32) -> bool {
            self.inner.lock().in_battleground_queue.contains(&guid)
        }

        fn has_player_bot(&self, guid: u32) -> bool {
            self.inner.lock().owned_guids.contains(&guid)
        }

        fn dispatch_randomize(&self, guid: u32) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::Randomize(guid));
        }

        fn dispatch_insta_randomize(&self, guid: u32) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::InstaRandomize(guid));
        }

        fn dispatch_randomize_first(&self, guid: u32) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::RandomizeFirst(guid));
        }

        fn dispatch_update_gear_spells(&self, guid: u32) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::UpdateGearSpells(guid));
        }

        fn dispatch_refresh(&self, guid: u32) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::Refresh(guid));
        }

        fn dispatch_random_teleport_for_level(&self, guid: u32, active_only: bool) -> bool {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::RandomTeleportForLevel(
                    guid,
                    active_only,
                ));
            true
        }

        fn dispatch_random_teleport_for_rpg(&self, guid: u32, active_only: bool) -> bool {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::RandomTeleportForRpg(guid, active_only));
            true
        }

        fn dispatch_random_teleport(&self, guid: u32) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::RandomTeleport(guid));
        }

        fn dispatch_bg_join(&self, guid: u32, bg_type: u32) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::BgJoin(guid, bg_type));
        }

        fn dispatch_revive(&self, guid: u32) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::Revive(guid));
        }

        fn dispatch_remove(&self, guid: u32) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::Remove(guid));
        }

        fn dispatch_logout(&self, guid: u32) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::Logout(guid));
        }

        fn query_teleport_cache(&self) -> Vec<TeleportRow> {
            self.inner.lock().teleport_rows.clone()
        }

        fn rebuild_teleport_cache(&self) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::RebuildTeleportCache);
        }

        fn query_named_locations(&self) -> Vec<NamedLocationRow> {
            self.inner.lock().named_locations.clone()
        }

        fn query_bg_queue(&self) -> Vec<BgQueueEntry> {
            self.inner.lock().bg_queue.clone()
        }

        fn query_lfg_queue(&self) -> Vec<LfgQueueEntry> {
            self.inner.lock().lfg_queue.clone()
        }

        fn query_ah_rows(&self) -> Vec<AhMirrorRow> {
            self.inner.lock().ah_rows.clone()
        }

        fn ahbot_owner_guids(&self) -> Vec<u32> {
            self.inner.lock().ahbot_owner_guids.clone()
        }

        fn query_auction_listings(&self) -> Vec<AhListingRow> {
            self.inner.lock().ahbot_listings.clone()
        }

        fn query_unlimited_vendor_items(&self) -> std::collections::HashSet<u32> {
            self.inner.lock().unlimited_vendor.clone()
        }

        fn dispatch_ahbot_post(&self, post: &AhbotPost) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::AhbotPost(*post));
        }

        fn dispatch_ahbot_bid(&self, bid: &AhbotBid) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::AhbotBid(*bid));
        }

        fn dispatch_ahbot_mail(&self, mail: &AhbotMail) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::AhbotMail(*mail));
        }

        fn ahbot_store(&self) -> Option<&dyn crate::AhbotStore> {
            self.ahbot_store
                .as_deref()
                .map(|s| s as &dyn crate::AhbotStore)
        }

        fn expire_ahbot_auctions(&self, now: i64) -> u32 {
            let mut g = self.inner.lock();
            g.events.push(MockRandomMgrEvent::AhbotExpire(now));
            let owners: std::collections::HashSet<u32> =
                g.ahbot_owner_guids.iter().copied().collect();
            u32::try_from(
                g.ahbot_listings
                    .iter()
                    .filter(|l| owners.contains(&l.owner))
                    .count(),
            )
            .unwrap_or(u32::MAX)
        }

        fn query_real_player_levels(&self) -> Vec<RealPlayerLevel> {
            self.inner.lock().real_player_levels.clone()
        }

        fn query_bot_stats(&self) -> Vec<BotStatsSnapshotRow> {
            self.inner.lock().bot_stats.clone()
        }

        fn log_info(&self, msg: &str) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::LogInfo(msg.to_string()));
        }

        fn log_error(&self, msg: &str) {
            self.inner
                .lock()
                .events
                .push(MockRandomMgrEvent::LogError(msg.to_string()));
        }

        fn log_file(&self, file: &str, line: &str) {
            self.inner.lock().events.push(MockRandomMgrEvent::LogFile(
                file.to_string(),
                line.to_string(),
            ));
        }
    }

    #[cfg(test)]
    mod tests {
        // Test assertions index fixtures whose length is asserted first.
        #![expect(clippy::indexing_slicing)]
        use super::*;

        #[test]
        fn upsert_event_records_and_updates_rows() {
            let w = MockRandomMgrWorld::new();
            let row = EventRow {
                bot: 42,
                event: "add".into(),
                value: 1,
                last_change_time: 100,
                valid_in: 60,
                data: String::new(),
            };
            w.upsert_event(&row);
            let rows = w.query_events_for_bot(42);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].value, 1);

            let updated = EventRow {
                value: 2,
                ..row.clone()
            };
            w.upsert_event(&updated);
            assert_eq!(w.query_events_for_bot(42)[0].value, 2);

            assert_eq!(w.query_all_events().len(), 1);
            assert_eq!(w.events().len(), 2);
        }

        #[test]
        fn delete_event_removes_matching_row() {
            let w = MockRandomMgrWorld::new();
            w.set_event_rows(vec![EventRow {
                bot: 1,
                event: "add".into(),
                value: 0,
                last_change_time: 0,
                valid_in: 0,
                data: String::new(),
            }]);
            w.delete_event(1, "add");
            assert!(w.query_events_for_bot(1).is_empty());
        }

        #[test]
        fn dispatch_helpers_record_events() {
            let w = MockRandomMgrWorld::new();
            w.dispatch_randomize(7);
            w.dispatch_revive(7);
            w.dispatch_remove(7);
            let ev = w.events();
            assert_eq!(ev.len(), 3);
            assert!(matches!(ev[0], MockRandomMgrEvent::Randomize(7)));
            assert!(matches!(ev[1], MockRandomMgrEvent::Revive(7)));
            assert!(matches!(ev[2], MockRandomMgrEvent::Remove(7)));
        }
    }
}
