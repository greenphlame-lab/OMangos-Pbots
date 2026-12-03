//! Grouped, nested TOML config for the playerbots (`[playerbots.*]`).
//!
//! [`BotConfigToml`] is the operator-facing, serde-deserialized shape of
//! the bot configuration: every knob the C++ `PlayerbotAIConfig` class
//! exposed, laid out as nested TOML tables grouped by concern
//! (`[playerbots.timing]`, `[playerbots.distance]`, `[playerbots.gear]`,
//! `[playerbots.broadcasts]`, `[playerbots.llm]`, …) instead of the flat
//! `AiPlayerbot.*` `.conf` key space.
//!
//! Each grouping sub-struct is `#[serde(default)]` with a hand-written
//! [`Default`] carrying the exact upstream defaults, so any missing table
//! or field yields the documented default. [`BotConfigToml::into_flat`]
//! lowers the grouped shape into the flat runtime [`BotConfig`] the AI
//! hot path reads, running the same derive/finalize passes the old
//! `from_raw` did (broadcast gating, class/race matrix expansion,
//! gear-progression scatter, LLM-URL parse, convenience mirrors, …).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::typed::{
    BotConfig, MAX_CLASSES, MAX_GEAR_PROGRESSION_LEVEL, MAX_LEVEL_PROBABILITY_SLOTS, MAX_RACES,
    ParsedLlmUrl, WorldBuff,
};

/// Full playerbot configuration in grouped TOML form.
///
/// `#[serde(default)]` so any omitted `[playerbots.*]` table falls back
/// to its documented default; the whole struct defaults to "bots off".
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
#[must_use]
pub struct BotConfigToml {
    /// Master switch (`enabled`). When off, the population manager never starts.
    pub enabled: bool,
    /// Allow bots to belong to player guilds (`allow_guild_bots`).
    pub allow_guild_bots: bool,
    /// Allow alt bots that share an account with a real player (`allow_multi_account_alt_bots`).
    pub allow_multi_account_alt_bots: bool,

    /// Reaction/cooldown/delay timing scalars (milliseconds).
    pub timing: Timing,
    /// Distance and range scalars (yards).
    pub distance: Distance,
    /// Health/mana percentage thresholds.
    pub health: Health,
    /// Random-bot identity, population, and teleport behaviour.
    pub random_bots: RandomBots,
    /// Random-gear generation and progression.
    pub gear: Gear,
    /// Auction-house behaviour.
    pub auction: Auction,
    /// Standalone server-side AuctionHouseBot ("AHbot").
    pub ahbot: Ahbot,
    /// LFG / battleground / PvP behaviour.
    pub lfg_bg_pvp: LfgBgPvp,
    /// Combat and non-combat strategy strings.
    pub strategies: Strategies,
    /// Class/race/spec selection tables.
    pub class_race: ClassRace,
    /// Gear-progression-system phases (item levels + per-slot items).
    pub gear_progression: GearProgression,
    /// General behaviour, chat, and command tuning.
    pub behavior: Behavior,
    /// Bot chat broadcast switches and per-event chances.
    pub broadcasts: Broadcasts,
    /// Quest / leveling / spell-learning automation.
    pub quests: Quests,
    /// Bot login pacing and criteria.
    pub login: Login,
    /// Jump tuning.
    pub jump: Jump,
    /// Logging filters.
    pub logging: Logging,
    /// Bot cheat toggles (named flags).
    pub cheats: Cheats,
    /// Large-language-model RPG chat integration.
    pub llm: Llm,
    /// The 5-man dungeon coordinator's trash tactics (threat gate, kill order, CC, pull pacing).
    pub dungeon: Dungeon,
    /// The bot population around humans: how many, where they log in, when they leave.
    pub population: Population,
    /// Wild life for free bots: purposes, plausible questing, safe fights, quiet death recovery.
    pub wild: Wild,
    /// Town life around humans: errands, idle social, leaving and channel chatter.
    pub town_life: TownLife,
    /// Getting a group: meeting-stone meet-up, the summon, and bots logged in on demand.
    pub get_a_group: GetAGroup,
}

impl Default for BotConfigToml {
    fn default() -> Self {
        Self {
            enabled: false,
            // `AllowGuildBots` / `AllowMultiAccountAltBots` default on upstream.
            allow_guild_bots: true,
            allow_multi_account_alt_bots: true,
            timing: Timing::default(),
            distance: Distance::default(),
            health: Health::default(),
            random_bots: RandomBots::default(),
            gear: Gear::default(),
            auction: Auction::default(),
            ahbot: Ahbot::default(),
            lfg_bg_pvp: LfgBgPvp::default(),
            strategies: Strategies::default(),
            class_race: ClassRace::default(),
            gear_progression: GearProgression::default(),
            behavior: Behavior::default(),
            broadcasts: Broadcasts::default(),
            quests: Quests::default(),
            login: Login::default(),
            jump: Jump::default(),
            logging: Logging::default(),
            cheats: Cheats::default(),
            llm: Llm::default(),
            dungeon: Dungeon::default(),
            population: Population::default(),
            wild: Wild::default(),
            town_life: TownLife::default(),
            get_a_group: GetAGroup::default(),
        }
    }
}

// ── timing ───────────────────────────────────────────────────────────

/// Reaction/cooldown/delay timing scalars (`[playerbots.timing]`, milliseconds).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Timing {
    /// Global cooldown between bot actions (`global_cool_down`).
    pub global_cool_down: u32,
    /// Base reaction delay (`react_delay`); also the hot-path scan cadence base.
    pub react_delay: u32,
    /// Max time to wait while moving before re-planning (`max_wait_for_move`).
    pub max_wait_for_move: u32,
    /// How long a queued action stays valid (`expire_action_time`).
    pub expire_action_time: u32,
    /// Dispel-aura grace duration (`dispel_aura_duration`).
    pub dispel_aura_duration: u32,
    /// Delay between passive (out-of-combat) ticks (`passive_delay`).
    pub passive_delay: u32,
    /// Delay before repeating a failed action (`repeat_delay`).
    pub repeat_delay: u32,
    /// Delay after an action error (`error_delay`).
    pub error_delay: u32,
    /// Delay between RPG (idle roleplay) actions (`rpg_delay`).
    pub rpg_delay: u32,
    /// How long a bot sits before standing (`sit_delay`).
    pub sit_delay: u32,
    /// Delay before returning to the master/anchor (`return_delay`).
    pub return_delay: u32,
    /// Delay between loot attempts (`loot_delay`).
    pub loot_delay: u32,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            global_cool_down: 500,
            react_delay: 100,
            max_wait_for_move: 3000,
            expire_action_time: 5000,
            dispel_aura_duration: 2000,
            passive_delay: 4000,
            repeat_delay: 5000,
            error_delay: 5000,
            rpg_delay: 3000,
            sit_delay: 30000,
            return_delay: 7000,
            loot_delay: 750,
        }
    }
}

// ── distance ─────────────────────────────────────────────────────────

/// Distance and range scalars (`[playerbots.distance]`, yards).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Distance {
    /// Maximum sight range (`sight_distance`); also the nearby-unit scan range.
    pub sight: f32,
    /// Default spell cast range (`spell_distance`).
    pub spell: f32,
    /// Reaction range to hostiles (`react_distance`).
    pub react: f32,
    /// Grinding wander range (`grind_distance`).
    pub grind: f32,
    /// Loot pickup range (`loot_distance`).
    pub loot: f32,
    /// Group-member loot range (`group_member_loot_distance`).
    pub group_member_loot: f32,
    /// Group-member loot range with an active master (`group_member_loot_distance_with_active_master`).
    pub group_member_loot_with_active_master: f32,
    /// Gathering node range (`gathering_distance`).
    pub gathering: f32,
    /// Group-member gathering range (`group_member_gathering_distance`).
    pub group_member_gathering: f32,
    /// Group-member gathering range with an active master (`group_member_gathering_distance_with_active_master`).
    pub group_member_gathering_with_active_master: f32,
    /// Ranged-shoot range (`shoot_distance`).
    pub shoot: f32,
    /// Distance to flee to when fleeing (`flee_distance`).
    pub flee: f32,
    /// "Too close" threshold for casters (`too_close_distance`).
    pub too_close: f32,
    /// Melee engage range (`melee_distance`).
    pub melee: f32,
    /// Follow distance (`follow_distance`).
    pub follow: f32,
    /// Raid follow distance (`raid_follow_distance`).
    pub raid_follow: f32,
    /// Minimum wander distance (`wander_min_distance`).
    pub wander_min: f32,
    /// Maximum wander distance (`wander_max_distance`).
    pub wander_max: f32,
    /// Whisper range (`whisper_distance`).
    pub whisper: f32,
    /// Contact (touch) range (`contact_distance`).
    pub contact: f32,
    /// Area-of-effect radius (`aoe_radius`).
    pub aoe_radius: f32,
    /// RPG-interaction range (`rpg_distance`).
    pub rpg: f32,
    /// Movement target-recalc threshold (`target_pos_recalc_distance`).
    pub target_pos_recalc: f32,
    /// "Far" classification threshold (`far_distance`).
    pub far: f32,
    /// Heal range (`heal_distance`).
    pub heal: f32,
    /// Proximity classification threshold (`proximity_distance`).
    pub proximity: f32,
    /// Max free-move distance from the anchor (`max_free_move_distance`).
    pub max_free_move: f32,
    /// Free-move re-pick delay (`free_move_delay`).
    pub free_move_delay: f32,
}

impl Default for Distance {
    fn default() -> Self {
        Self {
            sight: 75.0,
            spell: 25.0,
            react: 150.0,
            grind: 75.0,
            loot: 25.0,
            group_member_loot: 15.0,
            group_member_loot_with_active_master: 10.0,
            gathering: 15.0,
            group_member_gathering: 10.0,
            group_member_gathering_with_active_master: 5.0,
            shoot: 25.0,
            flee: 8.0,
            too_close: 5.0,
            melee: 1.5,
            follow: 1.5,
            raid_follow: 5.0,
            wander_min: 5.0,
            wander_max: 50.0,
            whisper: 6000.0,
            contact: 0.5,
            aoe_radius: 5.0,
            rpg: 80.0,
            target_pos_recalc: 0.1,
            far: 20.0,
            heal: 125.0,
            proximity: 20.0,
            max_free_move: 150.0,
            free_move_delay: 30.0,
        }
    }
}

// ── health / mana ────────────────────────────────────────────────────

/// Health/mana percentage thresholds (`[playerbots.health]`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Health {
    /// Critical-health percentage (`critical_health`).
    pub critical_health: u32,
    /// Low-health percentage (`low_health`); also derives the eat-HP threshold.
    pub low_health: u32,
    /// Medium-health percentage (`medium_health`).
    pub medium_health: u32,
    /// Almost-full-health percentage (`almost_full_health`).
    pub almost_full_health: u32,
    /// Low-mana percentage (`low_mana`).
    pub low_mana: u32,
    /// Medium-mana percentage (`medium_mana`); also derives the drink-mana threshold.
    pub medium_mana: u32,
}

impl Default for Health {
    fn default() -> Self {
        Self {
            critical_health: 20,
            low_health: 50,
            medium_health: 70,
            almost_full_health: 90,
            low_mana: 15,
            medium_mana: 40,
        }
    }
}

// ── random bots ──────────────────────────────────────────────────────

/// Random-bot identity, population, and teleport behaviour (`[playerbots.random_bots]`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools)]
pub struct RandomBots {
    /// Spell used to open game objects (`open_go_spell`).
    pub open_go_spell: u32,
    /// Auto-log random bots in (`random_bot_autologin`).
    pub autologin: bool,
    /// Bot auto-login mode enum (`bot_autologin`).
    pub bot_autologin: u32,
    /// Map ids the random-teleport cache draws from (`random_bot_maps`).
    pub maps: Vec<u32>,
    /// Quest item ids bots are seeded with (`random_bot_quest_items`).
    pub quest_items: Vec<u32>,
    /// Spell ids bots are taught for utility (`random_bot_spell_ids`).
    pub spell_ids: Vec<u32>,
    /// Quest ids bots are pre-completed for (`random_bot_quest_ids`).
    pub quest_ids: Vec<u32>,
    /// Spell ids bots are immune to (`immune_spell_ids`).
    pub immune_spell_ids: Vec<u32>,
    /// Player accounts whose characters are all kept always-online
    /// (`toggle_always_online_accounts`; uppercased): each plays as a bot whenever its owner is not
    /// playing it, and steps aside when they log it in. From the environment, a comma-separated
    /// list.
    pub toggle_always_online_accounts: Vec<String>,
    /// Player characters kept always-online (`toggle_always_online_chars`; capitalised): each plays
    /// as a bot whenever its owner is not playing it (also beside them while they play another
    /// character of the account), and steps aside when they log it in.
    /// `.bot always <name>` switches a character on or off at runtime, and switched off wins over
    /// this list. From the environment, a comma-separated list.
    pub toggle_always_online_chars: Vec<String>,
    /// Enable periodic random teleports (`enable_random_teleports`).
    pub enable_random_teleports: bool,
    /// Enable minimal-move optimisation (`enable_minimal_move`).
    pub enable_minimal_move: bool,
    /// Random teleport scan distance (`random_bot_teleport_distance`).
    pub teleport_distance: u32,
    /// Bias random teleports toward online players (`random_bot_teleport_near_player`).
    pub teleport_near_player: bool,
    /// How a travelling bot uses boats and zeppelins (`transport_teleport_type`): 0 or 1 = wait at
    /// the dock and ride, 2 = step from dock to dock without the ride when no player is near either
    /// dock (else it rides).
    pub transport_teleport_type: u32,
    /// Cap on bots teleported near a player (`random_bot_teleport_near_player_max_amount`).
    pub teleport_near_player_max_amount: u32,
    /// Radius for the near-player teleport cap (`random_bot_teleport_near_player_max_amount_radius`).
    pub teleport_near_player_max_amount_radius: f32,

    /// Auto-create the random-bot pool at boot (`random_bot_auto_create`).
    pub auto_create: bool,
    /// Lower bound on the online-bot target (`min_random_bots`).
    pub min_random_bots: u32,
    /// Upper bound on the online-bot target (`max_random_bots`).
    pub max_random_bots: u32,
    /// Population tick interval, milliseconds (`random_bot_update_interval`).
    pub update_interval: u32,
    /// Min interval between population-count changes, seconds (`random_bot_count_change_min_interval`).
    pub count_change_min_interval: u32,
    /// Max interval between population-count changes, seconds (`random_bot_count_change_max_interval`).
    pub count_change_max_interval: u32,
    /// Time-based logout enabled (`random_bot_timed_logout`).
    pub timed_logout: bool,
    /// Time-based offline enabled (`random_bot_timed_offline`).
    pub timed_offline: bool,
    /// Min in-world dwell time, seconds (`min_random_bot_in_world_time`).
    pub min_in_world_time: u32,
    /// Max in-world dwell time, seconds (`max_random_bot_in_world_time`).
    pub max_in_world_time: u32,
    /// Min revive delay, seconds (`min_random_bot_revive_time`).
    pub min_revive_time: u32,
    /// Max revive delay, seconds (`max_random_bot_revive_time`).
    pub max_revive_time: u32,
    /// Min PvP dwell time, seconds (`min_random_bot_pvp_time`).
    pub min_pvp_time: u32,
    /// Max PvP dwell time, seconds (`max_random_bot_pvp_time`).
    pub max_pvp_time: u32,
    /// Max bot logins per interval (`random_bots_max_logins_per_interval`).
    pub max_logins_per_interval: u32,
    /// Bot logins per interval (`random_bots_per_interval`).
    pub per_interval: u32,
    /// Min AH price-change interval, seconds (`min_random_bots_price_change_interval`).
    pub min_price_change_interval: u32,
    /// Max AH price-change interval, seconds (`max_random_bots_price_change_interval`).
    pub max_price_change_interval: u32,
}

impl Default for RandomBots {
    fn default() -> Self {
        Self {
            open_go_spell: 6477,
            autologin: true,
            bot_autologin: 0,
            maps: vec![0, 1, 530, 571],
            quest_items: vec![
                6948, 5175, 5176, 5177, 5178, 16309, 12382, 13704, 11000, 22754,
            ],
            spell_ids: vec![54197],
            quest_ids: vec![7848, 3802, 5505, 6502, 7761, 9378],
            immune_spell_ids: Vec::new(),
            toggle_always_online_accounts: Vec::new(),
            toggle_always_online_chars: Vec::new(),
            enable_random_teleports: true,
            enable_minimal_move: true,
            teleport_distance: 1000,
            teleport_near_player: false,
            transport_teleport_type: 2,
            teleport_near_player_max_amount: 0,
            teleport_near_player_max_amount_radius: 0.0,
            auto_create: true,
            min_random_bots: 50,
            max_random_bots: 200,
            update_interval: 1000,
            count_change_min_interval: 1800,
            count_change_max_interval: 2 * 3600,
            timed_logout: true,
            timed_offline: false,
            min_in_world_time: 1800,
            max_in_world_time: 6 * 3600,
            min_revive_time: 60,
            max_revive_time: 300,
            min_pvp_time: 0,
            max_pvp_time: 0,
            max_logins_per_interval: 10,
            per_interval: 0,
            min_price_change_interval: 2 * 3600,
            max_price_change_interval: 48 * 3600,
        }
    }
}

// ── random gear ──────────────────────────────────────────────────────

/// Random-gear generation and progression (`[playerbots.gear]`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools)]
pub struct Gear {
    /// Max item level random gear may roll (`random_gear_max_level`).
    pub max_level: u32,
    /// Max item-level diff between bot and gear (`random_gear_max_diff`).
    pub max_diff: u32,
    /// Allow upgrading existing gear (`random_gear_upgrade_enabled`).
    pub upgrade_enabled: bool,
    /// Give bots tabards (`random_gear_tabards`).
    pub tabards: bool,
    /// Replace guild tabards (`random_gear_tabards_replace_guild`).
    pub tabards_replace_guild: bool,
    /// Allow unobtainable tabards (`random_gear_tabards_unobtainable`).
    pub tabards_unobtainable: bool,
    /// Tabard roll chance (`random_gear_tabards_chance`).
    pub tabards_chance: f32,
    /// Item ids never rolled (`random_gear_blacklist`).
    pub blacklist: Vec<u32>,
    /// Item ids preferentially rolled (`random_gear_whitelist`).
    pub whitelist: Vec<u32>,
    /// Use the gear-progression system (`random_gear_progression`).
    pub progression: bool,
    /// Chance to roll lower-tier gear (`random_gear_lowering_chance`).
    pub lowering_chance: f32,
    /// Bots roll on bad items beside players (`roll_bad_items_with_player`).
    pub roll_bad_items_with_player: bool,
    /// Chance a random bot spawns at max level (`random_bot_max_level_chance`).
    pub max_level_chance: f32,
    /// Chance a random bot is in RPG mode (`random_bot_rpg_chance`).
    pub rpg_chance: f32,
    /// Chance bots use potions (`use_potion_chance`).
    pub use_potion_chance: f32,
    /// Chance bots emote on attack (`attack_emote_chance`).
    pub attack_emote_chance: f32,
}

impl Default for Gear {
    fn default() -> Self {
        Self {
            max_level: 500,
            max_diff: 9,
            upgrade_enabled: false,
            tabards: false,
            tabards_replace_guild: false,
            tabards_unobtainable: false,
            tabards_chance: 0.1,
            blacklist: Vec::new(),
            whitelist: Vec::new(),
            progression: true,
            lowering_chance: 0.15,
            roll_bad_items_with_player: false,
            max_level_chance: 0.15,
            rpg_chance: 0.35,
            use_potion_chance: 1.0,
            attack_emote_chance: 0.0,
        }
    }
}

// ── auction house ────────────────────────────────────────────────────

/// Auction-house behaviour (`[playerbots.auction]`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Auction {
    /// Query AH listings even away from an AH (`should_query_ah_listings_outside_of_ah`).
    pub should_query_listings_outside_of_ah: bool,
    /// Item ids preferred on the AH over vendoring (`ah_over_vendor_item_ids`).
    pub ah_over_vendor_item_ids: Vec<u32>,
    /// Item ids preferred vendored over the AH (`vendor_over_ah_item_ids`).
    pub vendor_over_ah_item_ids: Vec<u32>,
    /// Scan every AH listing when pricing (`bot_check_all_auction_listings`).
    pub bot_check_all_listings: bool,
    /// Keep epics rather than auctioning them (`bots_save_epics`).
    pub bots_save_epics: bool,
}

impl Default for Auction {
    fn default() -> Self {
        Self {
            should_query_listings_outside_of_ah: true,
            ah_over_vendor_item_ids: Vec::new(),
            vendor_over_ah_item_ids: Vec::new(),
            bot_check_all_listings: false,
            bots_save_epics: true,
        }
    }
}

// ── standalone server-side AuctionHouseBot ───────────────────────────

/// Standalone server-side AuctionHouseBot ("AHbot") behaviour (`[playerbots.ahbot]`). The AHbot
/// keeps the auction house populated and bids on player listings even with no bots online. upstream:
/// the C++ `AhBotConfig`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Ahbot {
    /// Master switch (`AhBot.Enabled`). Off by default — the AHbot injects auctions into the economy.
    pub enabled: bool,
    /// Seconds between AHbot passes (`AhBot.UpdateIntervalInSeconds`).
    pub update_interval_s: u32,
    /// Items above this item level are never posted/bid on (`AhBot.MaxItemLevel`).
    pub max_item_level: u32,
    /// Items above this required level are never posted/bid on (`AhBot.MaxRequiredLevel`).
    pub max_required_level: u32,
    /// Floor price for items with no vendor value (`AhBot.DefaultMinPrice`).
    pub default_min_price: u32,
    /// Global price scale (`AhBot.PriceMultiplier`).
    pub price_multiplier: f32,
    /// Quality price scale (`AhBot.PriceQualityMultiplier`).
    pub price_quality_multiplier: f32,
    /// Flat per-house per-pass buy budget (`AhBot.AlwaysAvailableMoney`).
    pub always_available_money: u32,
    /// Maximum live auctions per `(category, quality)` cell per house (`AhBot.MaxAuctionCount`).
    pub max_auction_count: u32,
    /// Chance (0.0..=1.0) a new auction is posted below price (`AhBot.UnderPriceProbability`).
    pub under_price_probability: f32,
    /// Above this price, posted stack sizes are scaled down (`AhBot.StackReducePrice`).
    pub stack_reduce_price: u32,
    /// Minimum seconds between AHbot bids on the same item/category (`AhBot.ItemBuyMinInterval`).
    pub item_buy_min_interval: u32,
    /// Maximum buy-throttle jitter and answer-count window (`AhBot.ItemBuyMaxInterval`).
    pub item_buy_max_interval: u32,
    /// Minimum seconds between AHbot re-lists (`AhBot.ItemSellMinInterval`).
    pub item_sell_min_interval: u32,
    /// Maximum sell-throttle jitter (`AhBot.ItemSellMaxInterval`).
    pub item_sell_max_interval: u32,
    /// Skip re-listing an item whose sell-delay elapsed longer than this ago (`AhBot.MaxSellInterval`).
    pub max_sell_interval: u32,
    /// Days of market history retained before pruning (`AhBot.History.Days`).
    pub history_days: u32,
    /// Send negotiation mail to over-pricing sellers (`AhBot.SendMail`).
    pub send_mail: bool,
    /// Item ids the AHbot never touches (`AhBot.IgnoreItemIds`).
    pub ignore_item_ids: Vec<u32>,
    /// Vendor item ids exempt from the unlimited-vendor exclusion (`AhBot.IgnoreVendorItemIds`).
    pub ignore_vendor_item_ids: Vec<u32>,
}

impl Default for Ahbot {
    fn default() -> Self {
        let typed = crate::config::typed::AhbotConfig::default();
        Self {
            enabled: typed.enabled,
            update_interval_s: typed.update_interval_s,
            max_item_level: typed.max_item_level,
            max_required_level: typed.max_required_level,
            default_min_price: typed.default_min_price,
            price_multiplier: typed.price_multiplier,
            price_quality_multiplier: typed.price_quality_multiplier,
            always_available_money: typed.always_available_money,
            max_auction_count: typed.max_auction_count,
            under_price_probability: typed.under_price_probability,
            stack_reduce_price: typed.stack_reduce_price,
            item_buy_min_interval: typed.item_buy_min_interval,
            item_buy_max_interval: typed.item_buy_max_interval,
            item_sell_min_interval: typed.item_sell_min_interval,
            item_sell_max_interval: typed.item_sell_max_interval,
            max_sell_interval: typed.max_sell_interval,
            history_days: typed.history_days,
            send_mail: typed.send_mail,
            ignore_item_ids: typed.ignore_item_ids,
            ignore_vendor_item_ids: typed.ignore_vendor_item_ids,
        }
    }
}

// ── LFG / BG / PvP ───────────────────────────────────────────────────

/// LFG / battleground / PvP behaviour (`[playerbots.lfg_bg_pvp]`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools)]
pub struct LfgBgPvp {
    /// Bots join the LFG queue (`random_bot_join_lfg`).
    pub join_lfg: bool,
    /// Log LFG joins (`log_random_bot_join_lfg`).
    pub log_join_lfg: bool,
    /// Bots join battlegrounds (`random_bot_join_bg`).
    pub join_bg: bool,
    /// Bots auto-join battlegrounds (`random_bot_auto_join_bg`).
    pub auto_join_bg: bool,
    /// BG bracket count (`random_bot_bracket_count`).
    pub bracket_count: u32,
    /// Log bots in at startup (`random_bot_login_at_startup`).
    pub login_at_startup: bool,
    /// Level window for random teleport scans (`random_bot_tele_level`).
    pub tele_level: u32,
    /// Only log values for grouped bots (`log_in_group_only`).
    pub log_in_group_only: bool,
    /// Log values every tick (`log_values_per_tick`).
    pub log_values_per_tick: bool,
    /// Whether bots may run from a fight they are losing (`fleeing_enabled`); off = they never flee.
    pub fleeing_enabled: bool,
    /// Whether an innkeeper (and the bot's ready hearthstone) serves a non-GM `summon` like a meeting
    /// stone (`summon_at_innkeepers_enabled`).
    pub summon_at_innkeepers_enabled: bool,
    /// Min bot level (legacy clamp) (`random_bot_min_level`).
    pub min_level: u32,
    /// Max bot level (legacy clamp) (`random_bot_max_level`).
    pub max_level: u32,
    /// Random-change interval multiplier (`random_change_multiplier`).
    pub change_multiplier: f32,
}

impl Default for LfgBgPvp {
    fn default() -> Self {
        Self {
            join_lfg: true,
            log_join_lfg: false,
            join_bg: true,
            auto_join_bg: false,
            bracket_count: 3,
            login_at_startup: true,
            tele_level: 5,
            log_in_group_only: true,
            log_values_per_tick: false,
            fleeing_enabled: true,
            summon_at_innkeepers_enabled: true,
            min_level: 1,
            max_level: 255,
            change_multiplier: 1.0,
        }
    }
}

// ── strategies ───────────────────────────────────────────────────────

/// Combat and non-combat strategy strings (`[playerbots.strategies]`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Strategies {
    /// Player-bot combat strategies (`combat_strategies`).
    pub combat: String,
    /// Player-bot non-combat strategies (`non_combat_strategies`).
    pub non_combat: String,
    /// Player-bot react strategies (`react_strategies`).
    pub react: String,
    /// Player-bot dead strategies (`dead_strategies`).
    pub dead: String,
    /// Random-bot combat strategies (`random_bot_combat_strategies`).
    pub random_bot_combat: String,
    /// Random-bot non-combat strategies (`random_bot_non_combat_strategies`).
    pub random_bot_non_combat: String,
    /// Random-bot react strategies (`random_bot_react_strategies`).
    pub random_bot_react: String,
    /// Random-bot dead strategies (`random_bot_dead_strategies`).
    pub random_bot_dead: String,
}

impl Default for Strategies {
    fn default() -> Self {
        Self {
            combat: String::new(),
            non_combat: "+return,+delayed roll".to_owned(),
            react: String::new(),
            dead: String::new(),
            random_bot_combat: "-threat,+custom::say".to_owned(),
            random_bot_non_combat: "+custom::say".to_owned(),
            random_bot_react: String::new(),
            random_bot_dead: String::new(),
        }
    }
}

// ── class / race / spec tables ───────────────────────────────────────

/// One sparse class/race probability override (`[[playerbots.class_race.prob]]`).
///
/// The three-pass override precedence matches the upstream `.conf` keys:
/// `race`-only (class omitted) seeds every class for that race; `class`-only
/// (race omitted) seeds every race for that class; both present overrides the
/// single cell. Later, more-specific entries win.
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default)]
pub struct ClassRaceProb {
    /// Class id (1-based). Omit to apply the weight to every class for `race`.
    pub class: Option<u8>,
    /// Race id (1-based). Omit to apply the weight to every race for `class`.
    pub race: Option<u8>,
    /// Selection weight.
    pub weight: u32,
}

/// One per-(class, race) fixed-count entry (`[[playerbots.class_race.fixed_count]]`).
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default)]
pub struct FixedClassRaceCount {
    /// Class id (1-based).
    pub class: u8,
    /// Race id (1-based).
    pub race: u8,
    /// Number of bots to mint for this class/race pair.
    pub count: u32,
}

/// One per-level selection weight (`[[playerbots.class_race.level_probability]]`).
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default)]
pub struct LevelProbability {
    /// Player level.
    pub level: u32,
    /// Selection weight for that level.
    pub weight: u32,
}

/// Class/race/spec selection tables (`[playerbots.class_race]`).
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default)]
pub struct ClassRace {
    /// Use the fixed per-class/race counts instead of probabilities (`use_fixed_class_race_counts`).
    pub use_fixed_class_race_counts: bool,
    /// Sparse class/race probability overrides; default 100 per race when empty.
    pub prob: Vec<ClassRaceProb>,
    /// Per-(class, race) fixed counts (only read when `use_fixed_class_race_counts`).
    pub fixed_count: Vec<FixedClassRaceCount>,
    /// Sparse per-level selection weights; levels not listed default to 100.
    pub level_probability: Vec<LevelProbability>,
}

// ── gear progression ─────────────────────────────────────────────────

/// One gear-progression phase (`[[playerbots.gear_progression.phase]]`).
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default)]
pub struct GearProgressionPhase {
    /// Phase index (0-based, < 6).
    pub phase: usize,
    /// Minimum item level for this phase (`MinItemLevel`).
    pub min_item_level: Option<u32>,
    /// Maximum item level for this phase (`MaxItemLevel`).
    pub max_item_level: Option<u32>,
    /// Per-(class, spec, slot) item entries scattered into the dense matrix.
    pub item: Vec<GearProgressionItem>,
}

/// One gear-progression item placement (`[[playerbots.gear_progression.phase.item]]`).
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default)]
pub struct GearProgressionItem {
    /// Class id (1-based, < 12).
    pub class: usize,
    /// Spec index (0-based, < 4).
    pub spec: usize,
    /// Equipment slot (0-based, < 19).
    pub slot: usize,
    /// Item entry id.
    pub item_id: i32,
}

/// Gear-progression-system phases (`[playerbots.gear_progression]`).
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default)]
pub struct GearProgression {
    /// Enable the gear-progression system (`gear_progression_system_enabled`).
    pub enabled: bool,
    /// Per-phase item-level windows and item placements.
    pub phase: Vec<GearProgressionPhase>,
}

// ── general behaviour ────────────────────────────────────────────────

/// One world-buff entry (`[[playerbots.behavior.world_buff]]`).
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default)]
pub struct WorldBuffEntry {
    /// Spell id to apply.
    pub spell_id: u32,
    /// Faction id gate (0 = any).
    pub faction_id: u32,
    /// Class id gate (0 = any).
    pub class_id: u32,
    /// Spec id gate (0 = any).
    pub spec_id: u32,
    /// Minimum level gate (0 = any).
    pub min_level: u32,
    /// Maximum level gate (0 = any).
    pub max_level: u32,
    /// World-event gate (0 = always).
    pub event_id: u32,
}

/// General behaviour, chat, and command tuning (`[playerbots.behavior]`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools)]
pub struct Behavior {
    /// Chat command prefix (`command_prefix`).
    pub command_prefix: String,
    /// Chat command separator (`command_separator`).
    pub command_separator: String,
    /// Random-bot account prefix (`random_bot_account_prefix`).
    pub account_prefix: String,
    /// Random-bot account count (`random_bot_account_count`).
    pub account_count: u32,
    /// Delete random-bot accounts on shutdown (`delete_random_bot_accounts`).
    pub delete_accounts: bool,
    /// Random-bot guild count (`random_bot_guild_count`).
    pub guild_count: u32,
    /// Delete random-bot guilds (`delete_random_bot_guilds`).
    pub delete_guilds: bool,
    /// Random-bot arena-team count (`random_bot_arena_team_count`).
    pub arena_team_count: u32,
    /// Delete random-bot arena teams (`delete_random_bot_arena_teams`).
    pub delete_arena_teams: bool,
    /// Bots wander while in RPG mode (`randombots_walking_rpg`).
    pub walking_rpg: bool,
    /// Bots wander indoors while in RPG mode (`randombots_walking_rpg_in_doors`).
    pub walking_rpg_in_doors: bool,
    /// Bots follow via boost (`boost_follow`).
    pub boost_follow: bool,
    /// Bots turn in quests while in RPG mode (`turn_in_rpg`).
    pub turn_in_rpg: bool,
    /// Play global sound effects (`global_sound_effects`).
    pub global_sound_effects: bool,
    /// Bots share targets (`share_targets`).
    pub share_targets: bool,
    /// Zone ids where PvP is prohibited (`pvp_prohibited_zone_ids`).
    pub pvp_prohibited_zone_ids: Vec<u32>,
    /// Bots greet players (`enable_greet`).
    pub enable_greet: bool,
    /// Show bot helmets (`random_bot_show_helmet`).
    pub show_helmet: bool,
    /// Show bot cloaks (`random_bot_show_cloak`).
    pub show_cloak: bool,
    /// Disable random leveling (`disable_random_levels`).
    pub disable_random_levels: bool,
    /// Instantly randomize new bots (`instant_randomize`).
    pub instant_randomize: bool,
    /// Gate randomization on a gear-score check (`gearscorecheck`).
    pub gearscorecheck: bool,
    /// How many levels a free bot may be above a stranger before it only talks to them — "You are
    /// too low level" instead of an invite (`AiPlayerbot.LevelCheck`; upstream defaults to 30, this
    /// server to 4 so a bot never joins a group it would carry). A guildmate is exempt.
    pub level_check: i32,
    /// Pre-complete starter quests (`random_bot_pre_quests`).
    pub pre_quests: bool,
    /// XP rate multiplier for bots (`playerbots_xp_rate`).
    pub xp_rate: f32,
    /// Disable bot CPU optimizations (`disable_bot_optimizations`).
    pub disable_bot_optimizations: bool,
    /// Disable activity priorities (`disable_activity_priorities`).
    pub disable_activity_priorities: bool,
    /// Force bots active near a player (`force_active_when_near_player`).
    pub force_active_when_near_player: bool,
    /// Limit bot combat activity (`limit_combat_activity`).
    pub limit_combat_activity: bool,
    /// Keep guild-order bots always active (`guild_order_always_active`).
    pub guild_order_always_active: bool,
    /// Activity budget when alone (`bot_active_alone`).
    pub bot_active_alone: u32,
    /// Activity diff near a player (`diff_with_player`).
    pub diff_with_player: u32,
    /// Activity diff on an empty map (`diff_empty`).
    pub diff_empty: u32,
    /// Minimum level for an enchanting bot (`min_enchanting_bot_level`).
    pub min_enchanting_bot_level: u32,
    /// Level new random bots start at (`randombot_starting_level`); also the no-player sync default.
    pub starting_level: u32,
    /// Bots talk without a master (`random_bot_say_without_master`).
    pub say_without_master: bool,
    /// Bots invite nearby players (`random_bot_invite_player`).
    pub invite_player: bool,
    /// Bots group with nearby bots (`random_bot_group_nearby`).
    pub group_nearby: bool,
    /// Bots raid with nearby bots (`random_bot_raid_nearby`).
    pub raid_nearby: bool,
    /// Bots prefer nearby guildmates (`random_bot_guild_nearby`).
    pub guild_nearby: bool,
    /// Bots form guilds (`random_bot_form_guild`).
    pub form_guild: bool,
    /// Use a random account password (`random_bot_random_password`).
    pub random_password: bool,
    /// Accept group invites via chat (`invite_chat`).
    pub invite_chat: bool,
    /// Enable off-spec strategies (`enable_off_spec_strategies`).
    pub enable_off_spec_strategies: bool,
    /// Use wander as the default follow strategy (`use_wander_as_default_follow_strategy`).
    pub use_wander_as_default_follow_strategy: bool,
    /// Default group formation (`default_formation`).
    pub default_formation: String,
    /// Per-guild bot cap (`guild_max_bot_limit`).
    pub guild_max_bot_limit: u32,
    /// Minimum level to accept a duel (`bot_accept_duel_minimum_level`).
    pub accept_duel_minimum_level: u32,
    /// Put a bot's talents in its public note (`talents_in_public_note`).
    pub talents_in_public_note: bool,
    /// Let any player's `summon` teleport the bot outright (`non_gm_free_summon`); off = a non-GM needs
    /// a meeting stone (or innkeeper) beside them or the bot.
    pub non_gm_free_summon: bool,
    /// Self-bot access level enum (`self_bot_level`).
    pub self_bot_level: u32,
    /// AI iterations per tick (`iterations_per_tick`).
    pub iterations_per_tick: u32,
    /// Eat/drink minimum distance (`eat_drink_min_distance`).
    pub eat_drink_min_distance: u32,
    /// Eat/drink maximum distance (`eat_drink_max_distance`).
    pub eat_drink_max_distance: u32,
    /// Command-server TCP port, 0 = disabled (`command_server_port`).
    pub command_server_port: i32,
    /// Enable the bot performance monitor (`perf_mon_enabled`).
    pub perf_mon_enabled: bool,
    /// Explicitly flush bot DB stores on save (`explicit_db_store_save`).
    pub explicit_db_store_save: bool,
    /// World-buff entries applied to bots.
    pub world_buff: Vec<WorldBuffEntry>,
}

impl Default for Behavior {
    fn default() -> Self {
        Self {
            command_prefix: String::new(),
            command_separator: "\\\\".to_owned(),
            account_prefix: "rndbot".to_owned(),
            account_count: 50,
            delete_accounts: false,
            guild_count: 20,
            delete_guilds: false,
            arena_team_count: 20,
            delete_arena_teams: false,
            walking_rpg: false,
            walking_rpg_in_doors: false,
            boost_follow: false,
            turn_in_rpg: false,
            global_sound_effects: false,
            share_targets: true,
            pvp_prohibited_zone_ids: vec![
                2255, 656, 2361, 2362, 2363, 976, 35, 2268, 3425, 392, 541, 1446, 3828, 3712, 3738,
                3565, 3539, 3623, 4152, 3988, 4658, 4284, 4418, 4436, 4275, 4323,
            ],
            enable_greet: false,
            show_helmet: false,
            show_cloak: false,
            disable_random_levels: false,
            instant_randomize: true,
            gearscorecheck: false,
            level_check: 4,
            pre_quests: true,
            xp_rate: 1.0,
            disable_bot_optimizations: false,
            disable_activity_priorities: false,
            force_active_when_near_player: false,
            limit_combat_activity: false,
            guild_order_always_active: true,
            bot_active_alone: 10,
            diff_with_player: 100,
            diff_empty: 200,
            min_enchanting_bot_level: 60,
            starting_level: 5,
            say_without_master: false,
            invite_player: true,
            group_nearby: true,
            raid_nearby: true,
            guild_nearby: true,
            form_guild: true,
            random_password: true,
            invite_chat: true,
            enable_off_spec_strategies: true,
            use_wander_as_default_follow_strategy: true,
            default_formation: "near".to_owned(),
            guild_max_bot_limit: 1000,
            accept_duel_minimum_level: 10,
            talents_in_public_note: false,
            non_gm_free_summon: false,
            self_bot_level: 1,
            iterations_per_tick: 100,
            eat_drink_min_distance: 5,
            eat_drink_max_distance: 1000,
            command_server_port: 0,
            perf_mon_enabled: false,
            explicit_db_store_save: false,
            world_buff: Vec::new(),
        }
    }
}

// ── broadcasts ───────────────────────────────────────────────────────

/// Bot chat broadcast switches and per-event chances (`[playerbots.broadcasts]`).
///
/// `enabled` gates `broadcast_chance_max_value`: 30000 when on, 0 when off.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Broadcasts {
    /// Master broadcast switch (`enable_broadcasts`).
    pub enabled: bool,

    /// Per-channel global chances.
    pub to_guild_global_chance: u32,
    pub to_world_global_chance: u32,
    pub to_general_global_chance: u32,
    pub to_trade_global_chance: u32,
    pub to_lfg_global_chance: u32,
    pub to_local_defense_global_chance: u32,
    pub to_world_defense_global_chance: u32,
    pub to_guild_recruitment_global_chance: u32,
    pub to_say_global_chance: u32,
    pub to_yell_global_chance: u32,

    /// Looting-event chances by item quality.
    pub looting_item_poor: u32,
    pub looting_item_normal: u32,
    pub looting_item_uncommon: u32,
    pub looting_item_rare: u32,
    pub looting_item_epic: u32,
    pub looting_item_legendary: u32,
    pub looting_item_artifact: u32,

    /// Quest-event chances.
    pub quest_accepted: u32,
    pub quest_update_objective_completed: u32,
    pub quest_update_objective_progress: u32,
    pub quest_update_failed_timer: u32,
    pub quest_update_complete: u32,
    pub quest_turned_in: u32,

    /// Kill-event chances by target type.
    pub kill_normal: u32,
    pub kill_elite: u32,
    pub kill_rareelite: u32,
    pub kill_worldboss: u32,
    pub kill_rare: u32,
    pub kill_unknown: u32,
    pub kill_pet: u32,
    pub kill_player: u32,

    /// Level-up event chances.
    pub levelup_generic: u32,
    pub levelup_ten_x: u32,
    pub levelup_max_level: u32,

    /// Suggestion-event chances.
    pub suggest_instance: u32,
    pub suggest_quest: u32,
    pub suggest_grind_materials: u32,
    pub suggest_grind_reputation: u32,
    pub suggest_sell: u32,
    pub suggest_something: u32,
    pub suggest_something_toxic: u32,

    /// Toxic-links chance + prefix + reply chance.
    pub suggest_toxic_links: u32,
    pub toxic_links_prefix: String,
    pub toxic_links_replies_chance: u32,

    /// Thunderfury suggestion chance + reply chance.
    pub suggest_thunderfury: u32,
    pub thunderfury_replies_chance: u32,

    /// Guild-management chat chance.
    pub guild_management: u32,
    /// Guild reply rate.
    pub guild_replies_rate: u32,
}

impl Default for Broadcasts {
    fn default() -> Self {
        Self {
            enabled: true,
            to_guild_global_chance: 30000,
            to_world_global_chance: 30000,
            to_general_global_chance: 30000,
            to_trade_global_chance: 30000,
            to_lfg_global_chance: 30000,
            to_local_defense_global_chance: 30000,
            to_world_defense_global_chance: 30000,
            to_guild_recruitment_global_chance: 30000,
            to_say_global_chance: 30000,
            to_yell_global_chance: 30000,
            looting_item_poor: 30,
            looting_item_normal: 300,
            looting_item_uncommon: 10000,
            looting_item_rare: 20000,
            looting_item_epic: 30000,
            looting_item_legendary: 30000,
            looting_item_artifact: 30000,
            quest_accepted: 6000,
            quest_update_objective_completed: 300,
            quest_update_objective_progress: 300,
            quest_update_failed_timer: 300,
            quest_update_complete: 1000,
            quest_turned_in: 10000,
            kill_normal: 30,
            kill_elite: 300,
            kill_rareelite: 3000,
            kill_worldboss: 20000,
            kill_rare: 10000,
            kill_unknown: 100,
            kill_pet: 10,
            kill_player: 30,
            levelup_generic: 20000,
            levelup_ten_x: 30000,
            levelup_max_level: 30000,
            suggest_instance: 5000,
            suggest_quest: 10000,
            suggest_grind_materials: 5000,
            suggest_grind_reputation: 5000,
            suggest_sell: 300,
            suggest_something: 30000,
            suggest_something_toxic: 0,
            suggest_toxic_links: 0,
            toxic_links_prefix: "gnomes".to_owned(),
            toxic_links_replies_chance: 30,
            suggest_thunderfury: 1,
            thunderfury_replies_chance: 40,
            guild_management: 30000,
            guild_replies_rate: 100,
        }
    }
}

// ── quests / leveling ────────────────────────────────────────────────

/// Quest / leveling / spell-learning automation (`[playerbots.quests]`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools)]
pub struct Quests {
    /// Auto-pick quest reward mode (`auto_pick_reward`).
    pub auto_pick_reward: String,
    /// Auto-equip upgrade loot (`auto_equip_upgrade_loot`).
    pub auto_equip_upgrade_loot: bool,
    /// Sync the bot's quests with the player (`sync_quest_with_player`).
    pub sync_quest_with_player: bool,
    /// Sync the player's quests with the bot (`sync_quest_for_player`).
    pub sync_quest_for_player: bool,
    /// Auto-train spells mode (`auto_train_spells`).
    pub auto_train_spells: String,
    /// Auto-pick talents mode (`auto_pick_talents`).
    pub auto_pick_talents: String,
    /// Hand bots their class-trainer spells for free when they level up and log in. Off (the
    /// default), a bot buys them from a class trainer of its own when it passes one, paying the
    /// trainer's price; the class-quest spells are handed out either way.
    pub auto_learn_trainer_spells: bool,
    /// Auto-learn quest-reward spells (`auto_learn_quest_spells`).
    pub auto_learn_quest_spells: bool,
    /// Auto-learn dropped spells (`auto_learn_dropped_spells`).
    pub auto_learn_dropped_spells: bool,
    /// Bots auto-do quests (`auto_do_quests`).
    pub auto_do_quests: bool,
    /// Sync bot level with nearby players (`sync_level_with_players`).
    pub sync_level_with_players: bool,
    /// Max levels above a player a bot may sync (`sync_level_max_above`).
    pub sync_level_max_above: u32,
    /// Bot level when no player is present; `None` ⇒ `behavior.starting_level` (`sync_level_no_player`).
    pub sync_level_no_player: Option<u32>,
    /// Tuning scratch value (`tweak_value`).
    pub tweak_value: u32,
    /// Respawn-acceleration modifier near neutral spawns (`respawn_mod_neutral`).
    pub respawn_mod_neutral: f32,
    /// Respawn-acceleration modifier near hostile spawns (`respawn_mod_hostile`).
    pub respawn_mod_hostile: f32,
    /// Bot-count threshold for respawn acceleration (`respawn_mod_threshold`).
    pub respawn_mod_threshold: u32,
    /// Respawn-acceleration cap (`respawn_mod_max`).
    pub respawn_mod_max: u32,
    /// Apply respawn modifier for player bots (`respawn_mod_for_player_bots`).
    pub respawn_mod_for_player_bots: bool,
    /// Apply respawn modifier inside instances (`respawn_mod_for_instances`).
    pub respawn_mod_for_instances: bool,
}

impl Default for Quests {
    fn default() -> Self {
        Self {
            auto_pick_reward: "no".to_owned(),
            auto_equip_upgrade_loot: false,
            sync_quest_with_player: false,
            sync_quest_for_player: false,
            auto_train_spells: "no".to_owned(),
            auto_pick_talents: "no".to_owned(),
            auto_learn_trainer_spells: false,
            auto_learn_quest_spells: false,
            auto_learn_dropped_spells: false,
            auto_do_quests: true,
            sync_level_with_players: false,
            sync_level_max_above: 5,
            sync_level_no_player: None,
            tweak_value: 0,
            respawn_mod_neutral: 10.0,
            respawn_mod_hostile: 5.0,
            respawn_mod_threshold: 10,
            respawn_mod_max: 18,
            respawn_mod_for_player_bots: false,
            respawn_mod_for_instances: false,
        }
    }
}

// ── login ────────────────────────────────────────────────────────────

/// Bot login pacing and criteria (`[playerbots.login]`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Login {
    /// Log a bot in when its owning player logs in (`random_bot_login_with_player`).
    pub with_player: bool,
    /// Log bots in asynchronously (`async_bot_login`).
    pub async_login: bool,
    /// Preload update holders (`preload_holders`).
    pub preload_holders: bool,
    /// Reserved free slots for non-spare bots (`free_room_for_non_spare_bots`).
    pub free_room_for_non_spare_bots: u32,
    /// Range within which to log bots in near a player (`login_bots_near_player_range`).
    pub bots_near_player_range: u32,
    /// Default login-criteria tokens (`default_login_criteria`).
    pub default_criteria: Vec<String>,
    /// Ordered login-criteria groups; empty ⇒ the built-in seven-group default (`login_criteria`).
    pub criteria: Vec<Vec<String>>,
}

impl Default for Login {
    fn default() -> Self {
        Self {
            with_player: false,
            async_login: false,
            preload_holders: false,
            free_room_for_non_spare_bots: 1,
            bots_near_player_range: 1000,
            default_criteria: vec![
                "maxbots".to_owned(),
                "spareroom".to_owned(),
                "offline".to_owned(),
            ],
            criteria: Vec::new(),
        }
    }
}

/// Split configured login-criteria entries on `,`, so a comma-joined group such as
/// `"logoff,classrace,level,online"` becomes the four separate tokens
/// [`crate::login::criteria::parse_criterion`] actually matches. Entries are trimmed and empties
/// dropped, exactly as the reference list loader does.
///
/// Without this the whole comma string is looked up as ONE criterion name, `parse_criterion`
/// returns `None`, and `criteria_for_attempt` silently drops it — so the group contributes no
/// criteria at all. That fails OPEN: the `classrace` and `level` brackets never apply on any
/// attempt, and a single human online admits candidates the brackets were meant to hold back.
/// upstream: classic/src/modules/PlayerBots/playerbot/PlayerbotAIConfig.cpp `LoadListString`
fn split_criteria_tokens(entries: &[String]) -> Vec<String> {
    entries
        .iter()
        .flat_map(|entry| entry.split(','))
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect()
}

// ── jump ─────────────────────────────────────────────────────────────

/// Jump tuning (`[playerbots.jump]`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
#[expect(clippy::struct_excessive_bools)]
pub struct Jump {
    /// Jump in battlegrounds (`jump_in_bg`).
    pub in_bg: bool,
    /// Jump while following a player (`jump_with_player`).
    pub with_player: bool,
    /// Jump while following (`jump_follow`).
    pub follow: bool,
    /// Jump while chasing (`jump_chase`).
    pub chase: bool,
    /// Use knockback jumps (`use_knockback`).
    pub use_knockback: bool,
    /// Jump chance out of combat (`jump_no_combat_chance`).
    pub no_combat_chance: f32,
    /// Jump chance in melee combat (`jump_melee_in_combat_chance`).
    pub melee_in_combat_chance: f32,
    /// Random jump chance (`jump_random_chance`).
    pub random_chance: f32,
    /// Chance to jump in place (`jump_in_place_chance`).
    pub in_place_chance: f32,
    /// Chance to jump backward (`jump_backward_chance`).
    pub backward_chance: f32,
    /// Jump height limit (`jump_height_limit`).
    pub height_limit: f32,
    /// Jump vertical speed (`jump_v_speed`).
    pub v_speed: f32,
    /// Jump horizontal speed (`jump_h_speed`).
    pub h_speed: f32,
}

impl Default for Jump {
    fn default() -> Self {
        Self {
            in_bg: false,
            with_player: false,
            follow: true,
            chase: true,
            use_knockback: true,
            no_combat_chance: 0.5,
            melee_in_combat_chance: 0.5,
            random_chance: 0.20,
            in_place_chance: 0.50,
            backward_chance: 0.10,
            height_limit: 60.0,
            v_speed: 7.96,
            h_speed: 7.0,
        }
    }
}

// ── logging ──────────────────────────────────────────────────────────

/// Logging filters (`[playerbots.logging]`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Logging {
    /// Log files bots may write (`allowed_log_files`).
    pub allowed_log_files: Vec<String>,
    /// Debug-output filter tokens (`debug_filter`); a non-empty list enables debug mode.
    pub debug_filter: Vec<String>,
}

impl Default for Logging {
    fn default() -> Self {
        Self {
            allowed_log_files: Vec::new(),
            debug_filter: vec![
                "add gathering loot".to_owned(),
                "check values".to_owned(),
                "emote".to_owned(),
                "check mount state".to_owned(),
                "jump".to_owned(),
            ],
        }
    }
}

// ── cheats ───────────────────────────────────────────────────────────

/// Bot cheat toggles (`[playerbots.cheats]`).
///
/// Each list holds cheat names (`taxi`, `gold`, `health`, `mana`, `power`,
/// `item`, `cooldown`, `repair`, `movespeed`, `attackspeed`, `breath`,
/// `glyph`, `quest`, `maxMask`) lowered into the `u32` mask the AI reads.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Cheats {
    /// Cheats granted to player bots (`bot_cheats`).
    pub bot: Vec<String>,
    /// Cheats granted to random bots (`rnd_bot_cheats`).
    pub rnd_bot: Vec<String>,
}

impl Default for Cheats {
    /// Silvermoon: no `item` cheat by default. Upstream grants `taxi,item,breath`, and `item` hands
    /// bots free consumables at every login, free ammo, and (with the login gear fill) free gear from
    /// the item pool. Silvermoon's economy rule is that bots only own what they loot, quest, craft or
    /// buy, so the default drops it; an operator can still list it here.
    fn default() -> Self {
        Self {
            bot: vec!["taxi".to_owned(), "breath".to_owned()],
            rnd_bot: vec!["taxi".to_owned(), "breath".to_owned()],
        }
    }
}

// ── LLM ──────────────────────────────────────────────────────────────

/// Large-language-model RPG chat integration (`[playerbots.llm]`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Llm {
    /// Generation endpoint URL (`llm_api_endpoint`); parsed into host/port/path.
    pub api_endpoint: String,
    /// API key (`llm_api_key`).
    pub api_key: String,
    /// Request-body JSON template (`llm_api_json`).
    pub api_json: String,
    /// Pre-prompt persona template (`llm_pre_prompt`).
    pub pre_prompt: String,
    /// RPG pre-prompt template (`llm_pre_rpg_prompt`).
    pub pre_rpg_prompt: String,
    /// Prompt template (`llm_prompt`).
    pub prompt: String,
    /// Post-prompt template (`llm_post_prompt`).
    pub post_prompt: String,
    /// Response start-of-text regex (`llm_response_start_pattern`).
    pub response_start_pattern: String,
    /// Response end-of-text regex (`llm_response_end_pattern`).
    pub response_end_pattern: String,
    /// Response delete-pattern regex (`llm_response_delete_pattern`).
    pub response_delete_pattern: String,
    /// Response split-pattern regex (`llm_response_split_pattern`).
    pub response_split_pattern: String,
    /// LLM enabled level (`llm_enabled`).
    pub enabled: u32,
    /// Context length, tokens (`llm_context_length`).
    pub context_length: u32,
    /// Bot-to-bot chat chance (`llm_bot_to_bot_chat_chance`).
    pub bot_to_bot_chat_chance: u32,
    /// Generation timeout, seconds (`llm_generation_timeout`).
    pub generation_timeout: u32,
    /// Max simultaneous generations (`llm_max_simultanious_generations`).
    pub max_simultanious_generations: u32,
    /// RPG-AI chat chance (`llm_rpg_ai_chat_chance`).
    pub rpg_ai_chat_chance: u32,
    /// Use a single shared global context (`llm_global_context`).
    pub global_context: bool,
}

impl Default for Llm {
    fn default() -> Self {
        Self {
            api_endpoint: "http://127.0.0.1:5001/api/v1/generate".to_owned(),
            api_key: String::new(),
            api_json: "{ \"max_length\": 100, \"prompt\": \"[<pre prompt>]<context> <prompt> <post prompt>\"}".to_owned(),
            pre_prompt: "You are a roleplaying character in World of Warcraft: <expansion name>. Your name is <bot name>. The <other type> <other name> is speaking to you <channel name> and is an <other gender> <other race> <other class> of level <other level>. You are level <bot level> and play as a <bot gender> <bot race> <bot class> that is currently in <bot subzone> <bot zone>. Answer as a roleplaying character. Limit responses to 100 characters.".to_owned(),
            pre_rpg_prompt: "In World of Warcraft: <expansion name> in <bot zone> <bot subzone> stands <bot type> <bot name> a level <bot level> <bot gender> <bot race> <bot class>. Standing nearby is <unit type> <unit name> <unit subname> a level <unit level> <unit gender> <unit race> <unit faction> <unit class>. Answer as a roleplaying character. Limit responses to 100 characters.".to_owned(),
            prompt: "<receiver name>:<initial message>".to_owned(),
            post_prompt: "<sender name>:".to_owned(),
            response_start_pattern: r#"("text":\s*")"#.to_owned(),
            response_end_pattern: r#"("|\b(?!<sender name>\b)(\w+):)"#.to_owned(),
            response_delete_pattern: r"(\\n|<sender name>:|\\[^ ]+)".to_owned(),
            response_split_pattern: r"(\*.*?\*)|(\[.*?\])|(\'.*\')|([^\*\[\] ][^\*\[\]]+?[.?!])"
                .to_owned(),
            enabled: 1,
            context_length: 4096,
            bot_to_bot_chat_chance: 0,
            generation_timeout: 600,
            max_simultanious_generations: 100,
            rpg_ai_chat_chance: 100,
            global_context: false,
        }
    }
}

// ── dungeon coordination ─────────────────────────────────────────────

/// The dungeon coordinator's trash tactics (`[playerbots.dungeon]`): the threat gate that holds the
/// DPS until the tank has the mob, the kill-order marks, the crowd control of extra mobs and the
/// pull pacing. These are this server's own coordination layer
/// (`docs/design/bot-role-and-raid-coordination.md` D5 / D10 / D14), not upstream playerbot keys.
/// The section is read live, so a reload takes effect on the next pull.
// Independent operator switches (tactics, CC, fear, auto-pull), not a state machine.
#[expect(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Dungeon {
    /// Master switch. Off, the dungeon coordinator only binds the raid slots (MT / OT / healer /
    /// DPS) and leaves every fight to the bots' own judgement.
    pub enabled: bool,
    /// How long (ms) the tank must hold the top of a mob's threat list before the DPS may open on
    /// it ("Start DPS").
    pub dps_open_hold_ms: u64,
    /// Give up waiting for the tank after this long (ms) on one mob and let the DPS open anyway —
    /// the grace window for a tank (often a human) who never takes the mob.
    pub dps_open_timeout_ms: u64,
    /// A DPS in melee range keeps its threat on a mob below this percentage of the tank's — the
    /// 110% at which a melee attacker pulls aggro.
    pub threat_cap_melee_pct: u32,
    /// A DPS out of melee range keeps its threat below this percentage of the tank's — the 130%
    /// at which a ranged attacker pulls aggro.
    pub threat_cap_ranged_pct: u32,
    /// The DPS stops attacking at this percentage of its cap, so it stays clear of the line instead
    /// of riding it (90 = hold at 99% of the tank's threat in melee, 117% at range).
    pub threat_cap_margin_pct: u32,
    /// The leader warns a group member ("Back off, Name!") at most once per this many ms.
    pub backoff_warn_cooldown_ms: u64,
    /// Crowd-control the extra mobs of a pull (sheep, shackle, trap, banish, hibernate, sap), each
    /// assigned to one capable bot.
    pub cc_enabled: bool,
    /// A pull with more than this many mobs nobody controls gets the rest crowd-controlled.
    pub cc_max_uncontrolled: u32,
    /// A bot re-applies its crowd control once fewer than this many ms of it are left.
    pub cc_recast_before_ms: u32,
    /// A crowd control that has not landed (or has not been re-applied) for this long (ms) is given
    /// up and the mob is fought instead.
    pub cc_land_timeout_ms: u64,
    /// Let a warlock Fear a mob it cannot Banish. Off by default: a feared mob runs through the
    /// packs around it.
    pub cc_allow_fear: bool,
    /// When a bot main tank leads the group in a dungeon without a route, it pulls the nearest
    /// pack itself — paced: only out of combat, rested, gathered and after a ready check. Off, it
    /// pulls only when told to. (A group led or tanked by a human is never pulled by a bot. In a
    /// dungeon with a route the pulls are the bot-led run's — see `lead_offer`.)
    pub pull_auto: bool,
    /// A bot-led pull waits until every bot healer has more than this much mana (%) — upstream's
    /// ready check `ManaChecker` (`mana > MediumHealth`, 70).
    pub pull_min_healer_mana_pct: u32,
    /// A bot-led pull waits until every member is within this many yards of the tank.
    pub pull_regroup_range: f32,
    /// The bot tank looks this far (yards) for the next pack to pull.
    pub pull_search_range: f32,
    /// After a pull order that did not start a fight, wait this long (ms) before the next one.
    pub pull_retry_ms: u64,
    /// A ready check nobody finished answering is asked again after this long (ms).
    pub ready_check_timeout_ms: u64,
    /// Between pulls the group waits this many yards behind the tank.
    pub hold_distance: f32,
    /// The leader speaks a tactical call (marks, crowd control, "Pulling …") at most once per
    /// this many ms; what comes in between is said together with the next one. Critical calls
    /// ("Start DPS!", a ready check, a warning to a human) are never held back.
    pub narration_gap_ms: u64,
    /// In a dungeon with a route, the bot tank asks a group with a human in it "Want me to lead?";
    /// a yes has it walk the route pack by pack and pull each one when the group is ready. Off, it
    /// never asks (`lead` still makes it lead). A human tank is never asked.
    pub lead_offer: bool,
    /// After each fight the leader waits this long (ms) before it moves on, so the group can loot.
    pub lead_loot_ms: u64,
    /// After a death or a wipe, once everyone is back, the leader waits this long (ms) for the
    /// group to rebuff before it moves on.
    pub lead_rebuff_ms: u64,
    /// A dead bot waits this long (ms) after the fight for a groupmate's rez before it releases
    /// and runs back in.
    pub lead_rez_wait_ms: u64,
    /// On the way to the next pack, the leader stops for anyone this many yards behind it.
    pub lead_max_spread: f32,
}

impl Default for Dungeon {
    fn default() -> Self {
        Self {
            enabled: true,
            dps_open_hold_ms: 2_000,
            dps_open_timeout_ms: 10_000,
            threat_cap_melee_pct: 110,
            threat_cap_ranged_pct: 130,
            threat_cap_margin_pct: 90,
            backoff_warn_cooldown_ms: 8_000,
            cc_enabled: true,
            cc_max_uncontrolled: 2,
            cc_recast_before_ms: 3_000,
            cc_land_timeout_ms: 8_000,
            cc_allow_fear: false,
            pull_auto: true,
            // upstream: classic/src/modules/PlayerBots/playerbot/PlayerbotAIConfig.cpp [mediumHealth]
            pull_min_healer_mana_pct: 70,
            pull_regroup_range: 30.0,
            pull_search_range: 30.0,
            pull_retry_ms: 10_000,
            ready_check_timeout_ms: 30_000,
            hold_distance: 8.0,
            narration_gap_ms: 2_000,
            lead_offer: true,
            lead_loot_ms: 6_000,
            lead_rebuff_ms: 10_000,
            lead_rez_wait_ms: 60_000,
            lead_max_spread: 40.0,
        }
    }
}

// ── population around humans ─────────────────────────────────────────

/// The bot population around humans (`[playerbots.population]`): how many random bots are online,
/// where they log in, and when they leave (design D19-D22 in
/// `docs/design/bot-role-and-raid-coordination.md`). The login manager is the only thing that logs
/// a random bot in or out, and with this on it follows the humans: no human online means no bots
/// after `empty_grace_secs`; each human gets a share of bots placed around them out of sight, mostly
/// in town when they are in a town and mostly in the wild when they are not; bots a human leaves
/// behind drift away (log out out of sight, or are moved on to wherever bots are needed). A bot in
/// a group with a human, pinned with `.bot add` / `.bot always`, or fighting a battleground is never
/// moved or logged out by any of this. These are this server's own keys, not upstream playerbot ones.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Population {
    /// Follow the humans. Off, the login manager fills to `[playerbots.random_bots].max_random_bots`
    /// whether or not anyone is online (upstream's behaviour; `[playerbots.login].with_player`
    /// then empties the world the moment the last human leaves).
    pub enabled: bool,
    /// Bots per online human, for the first `shrink_after` humans.
    pub per_human: u32,
    /// Never more random bots online than this, however many humans there are.
    pub cap: u32,
    /// After this many humans, each further human adds only `per_human_after_shrink` bots, so the
    /// share per human shrinks as the realm fills (1 human: 40, 5: 200, 10: 250 with the defaults).
    pub shrink_after: u32,
    /// Bots each human past `shrink_after` adds.
    pub per_human_after_shrink: u32,
    /// How long (seconds) the bots stay after the last human logs out, before they all log out.
    pub empty_grace_secs: u32,
    /// Percent of a human's bots placed in town while the human is in a town (the rest in the wild).
    pub town_share_in_town_pct: u32,
    /// Percent of a human's bots placed in town while the human is out in the wild.
    pub town_share_in_wild_pct: u32,
    /// A human within this many yards of a friendly innkeeper, flight master, auctioneer or banker
    /// counts as being in a town.
    pub town_radius: f32,
    /// How far (yards) to look for the nearest friendly town to put a human's town bots in.
    pub town_search_radius: f32,
    /// A bot logs in (or is moved) at least this many yards from every human, so nobody sees it
    /// appear. Never less than 175 (the edge of what a client draws).
    pub spawn_min_distance: f32,
    /// Wild bots log in at most this many yards from their human.
    pub wild_max_distance: f32,
    /// A bot this many yards (or a map) away from the human it was placed for is left behind.
    pub left_behind_distance: f32,
    /// How long (seconds) a left-behind bot lingers before it drifts: moved to a human who needs
    /// bots, or logged out where nobody can see it.
    pub drift_after_secs: u32,
    /// Most bots logged in, moved or logged out per manager tick.
    pub moves_per_tick: u32,
}

impl Default for Population {
    fn default() -> Self {
        Self {
            enabled: true,
            per_human: 40,
            cap: 500,
            shrink_after: 5,
            per_human_after_shrink: 10,
            empty_grace_secs: 450,
            town_share_in_town_pct: 70,
            town_share_in_wild_pct: 30,
            town_radius: 150.0,
            town_search_radius: 1_500.0,
            spawn_min_distance: 250.0,
            wild_max_distance: 700.0,
            left_behind_distance: 900.0,
            drift_after_secs: 180,
            moves_per_tick: 10,
        }
    }
}

// ── wild life ────────────────────────────────────────────────────────

/// Wild life for free bots (`[playerbots.wild]`, design D23 in
/// `docs/design/bot-role-and-raid-coordination.md`): what an ungrouped random bot does out in the
/// world. It holds one purpose at a time — questing at a quest hub, gathering, travelling to a new
/// area, or a town visit — and keeps it for a while. At a quest hub it walks to where the zone's
/// quests send players (the quests' kill and loot objectives and their givers), fights the mobs
/// there, loots, sometimes uses the quest object, rests, moves to the next spot and, after enough
/// kills or with full bags, goes back to town. It never keeps a quest log. Its fights are safe: only
/// mobs at or below its level that are not elite or rare and that come alone, it backs off when a
/// fight goes badly and rests between pulls. When it dies it recovers where no human can see it.
/// None of this touches a bot in a group. These are this server's own keys, not upstream ones.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Wild {
    /// How far (yards) a questing bot looks for its next quest spot.
    pub quest_hub_range: f32,
    /// How far (yards) a bot with no quest spot nearby will travel to find one.
    pub travel_range: f32,
    /// A questing bot moves on to its next spot after this many kills there (the fewest).
    pub spot_kills_min: u32,
    /// A questing bot moves on to its next spot after this many kills there (the most).
    pub spot_kills_max: u32,
    /// A questing bot moves on after this long (seconds) at one spot, however many it killed.
    pub spot_max_secs: u32,
    /// A questing bot moves on after this long (seconds) at a spot with nothing left to fight.
    pub spot_empty_secs: u32,
    /// A questing bot old enough for town goes back to town after this many kills.
    pub kills_before_town: u32,
    /// A gatherer switches between questing and gathering after this long (seconds).
    pub gather_stint_secs: u32,
    /// A town visit lasts at least this long (seconds) once the errands are done.
    pub town_dwell_secs: u32,
    /// A bot doing nothing worth doing this long (seconds) — no fight, loot, gathering, errand or
    /// walk to a destination — goes to town (or, too young for town, somewhere new).
    pub idle_secs: u32,
    /// A mob with another mob this close (yards) is not pulled: it would not come alone.
    pub pack_radius: f32,
    /// A bot does not start a fight below this much health (percent); it rests first — eats, or
    /// with nothing to eat sits and regenerates — before it walks anywhere, also after reviving.
    pub min_pull_health_pct: u32,
    /// A bot that uses mana does not start a fight below this much mana (percent), and rests to it
    /// the same way.
    pub min_pull_mana_pct: u32,
    /// A bot backs off from a fight below this much health (percent) while its mob still has more
    /// and it has no mana left to heal or fight with (below `[playerbots.health].low_mana`).
    pub back_off_health_pct: u32,
    /// A dead bot that cannot revive unseen for this long (seconds) asks to log out instead.
    pub death_logout_after_secs: u32,
}

impl Default for Wild {
    fn default() -> Self {
        Self {
            quest_hub_range: 600.0,
            travel_range: 3_000.0,
            spot_kills_min: 3,
            spot_kills_max: 6,
            spot_max_secs: 300,
            spot_empty_secs: 12,
            kills_before_town: 25,
            gather_stint_secs: 600,
            town_dwell_secs: 240,
            idle_secs: 180,
            pack_radius: 10.0,
            min_pull_health_pct: 60,
            min_pull_mana_pct: 40,
            back_off_health_pct: 30,
            death_logout_after_secs: 120,
        }
    }
}

// ── town life around humans ──────────────────────────────────────────

/// Town life around humans (`[playerbots.town_life]`, design D24 in
/// `docs/design/bot-role-and-raid-coordination.md`). A free bot in a town walks between the auction
/// house, bank, mailbox, vendors, trainers, repairers and the flight master, does its business there
/// and lingers like a player would; between rounds it sits, emotes and greets a human who walks
/// past; after a few errands it mounts up and rides out of town or takes a flight, and the
/// population model logs it out once nobody can see it (a fresh face then arrives). Bots in the
/// zones humans are in post the odd line in General / Trade / `LookingForGroup`, never more often than
/// the per-channel intervals below. A bot in a group with a human does none of this. These are this
/// server's own keys, not upstream playerbot ones.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct TownLife {
    /// The town errand loop, idle social and leaving town. Off, a free bot in town only does the
    /// errands it needs (repair, sell junk) and otherwise wanders.
    pub enabled: bool,
    /// Which `ai_playerbot_texts` column the bots speak: `0` the base (English) text, `1`-`8` the
    /// `text_loc1`-`text_loc8` translations (an untranslated line falls back to the base text).
    pub text_locale: u8,
    /// How much a dwell at an errand varies, percent either way around its base length (30 s at the
    /// auction house, 15 s at the bank, …), so two bots at one NPC do not leave in step.
    pub dwell_jitter_pct: u32,
    /// Between errand rounds, the chance (percent) a bot sits down for a while rather than standing
    /// about or emoting.
    pub sit_chance_pct: u32,
    /// The chance (percent) a bot also says hello when it waves at a human walking past.
    pub greet_say_chance_pct: u32,
    /// A bot leaves town after at least this many errands…
    pub leave_after_errands_min: u32,
    /// …and at most this many (rolled per visit).
    pub leave_after_errands_max: u32,
    /// The chance (percent) a leaving bot takes a flight when a flight master is in reach; otherwise
    /// it mounts up and rides out.
    pub leave_by_flight_pct: u32,
    /// How far (yards) a bot riding out of town goes per leg; it keeps riding until no human can see
    /// it.
    pub ride_out_distance: f32,
    /// How long (seconds) a bot that left waits out of sight for the population model to log it
    /// out, before it gives up and carries on (with `[playerbots.population]` off nothing logs it
    /// out).
    pub departed_linger_secs: u32,
    /// A bot the population model logged out after it left town stays offline at least this long
    /// (seconds), so the bot that arrives in its place is a different face.
    pub away_after_leaving_secs: u32,
    /// Channel chatter (General / Trade / `LookingForGroup` suggestions). Only while a human is in the
    /// bot's zone.
    pub chatter_enabled: bool,
    /// At most one bot line per zone in General every this many seconds.
    pub general_interval_secs: u32,
    /// At most one bot line per zone in Trade every this many seconds.
    pub trade_interval_secs: u32,
    /// At most one bot line per zone in `LookingForGroup` every this many seconds.
    pub lfg_interval_secs: u32,
}

impl Default for TownLife {
    fn default() -> Self {
        Self {
            enabled: true,
            text_locale: 0,
            dwell_jitter_pct: 40,
            sit_chance_pct: 35,
            greet_say_chance_pct: 30,
            leave_after_errands_min: 3,
            leave_after_errands_max: 7,
            leave_by_flight_pct: 40,
            ride_out_distance: 220.0,
            departed_linger_secs: 300,
            away_after_leaving_secs: 900,
            chatter_enabled: true,
            general_interval_secs: 90,
            trade_interval_secs: 150,
            lfg_interval_secs: 150,
        }
    }
}

// ── getting a group ──────────────────────────────────────────────────

/// Getting a group with bots (`[playerbots.get_a_group]`, design D26 in
/// `docs/design/bot-role-and-raid-coordination.md`). A player who queues at a meeting stone, or
/// says or whispers `lfg`, `need tank`, `need healer for Deadmines` near bots, gets level-fitting
/// bots of the missing roles; when none is online one is logged in out of sight nearby. Bots in a
/// group bound for a dungeon travel to its meeting stone and, if the group has not gathered there
/// after a while, summon the missing members with it. These are this server's own keys, not
/// upstream playerbot ones.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct GetAGroup {
    /// Bots in a group bound for a dungeon go to its meeting stone and summon the rest there.
    pub meet_up: bool,
    /// How long (seconds) after the group formed a bot waiting at the meeting stone starts
    /// summoning the members who have not arrived.
    pub summon_after_secs: u32,
    /// When no online bot can take a role a player asked for, log one in near them.
    pub spawn_on_demand: bool,
    /// A player gets at most one bot logged in per role every this many seconds.
    pub spawn_cooldown_secs: u32,
    /// A bot logged in for a player who no longer needs it within this many seconds is left to
    /// the population model.
    pub spawn_ttl_secs: u32,
    /// A call for a dungeon takes bots at the top of its meeting stone's band (26 for the
    /// Deadmines) instead of within four levels of the player, so the group carries a player who
    /// leaves the fighting to it. Off: upstream `LfgAction`'s four levels, inside the band.
    pub dungeon_band_top: bool,
}

impl Default for GetAGroup {
    fn default() -> Self {
        Self {
            meet_up: true,
            summon_after_secs: 120,
            spawn_on_demand: true,
            spawn_cooldown_secs: 60,
            spawn_ttl_secs: 180,
            dungeon_band_top: false,
        }
    }
}

// ── lowering to the flat runtime config ──────────────────────────────

/// The cheat names, in bit order, matching the upstream inline lambda.
const CHEAT_NAMES: &[&str] = &[
    "taxi",
    "gold",
    "health",
    "mana",
    "power",
    "item",
    "cooldown",
    "repair",
    "movespeed",
    "attackspeed",
    "breath",
    "glyph",
    "quest",
    "maxMask",
];

/// Lower a list of cheat names into the `u32` bitmask the AI reads.
fn cheat_mask(names: &[String]) -> u32 {
    let mut mask = 0u32;
    for name in names {
        let t = name.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(i) = CHEAT_NAMES.iter().position(|c| *c == t) {
            mask |= 1 << i;
        }
    }
    mask
}

/// Capitalise the first ASCII letter of a lowercased character name, as the
/// upstream `ToggleAlwaysOnlineChars` normalisation did.
fn capitalize_first(name: &str) -> String {
    let mut lc = name.to_lowercase();
    if let Some(first) = lc.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    lc
}

/// Parse `http(s)://host[:port][/path]` into a [`ParsedLlmUrl`].
fn parse_llm_url(url: &str) -> ParsedLlmUrl {
    let (scheme, rest) = if let Some(s) = url.strip_prefix("https://") {
        ("https", s)
    } else if let Some(s) = url.strip_prefix("http://") {
        ("http", s)
    } else {
        return ParsedLlmUrl::default();
    };
    let https = scheme == "https";

    let (host_part, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (hostname, port) = match host_part.find(':') {
        Some(idx) => {
            let host = &host_part[..idx];
            let port = host_part[idx + 1..]
                .parse::<u16>()
                .unwrap_or(if https { 443 } else { 80 });
            (host.to_string(), port)
        }
        None => (host_part.to_string(), if https { 443 } else { 80 }),
    };
    ParsedLlmUrl {
        hostname,
        path: path.to_string(),
        port,
        https,
    }
}

impl BotConfigToml {
    /// Lower the grouped TOML config into the flat runtime [`BotConfig`].
    ///
    /// Runs the same derive/finalize passes the legacy `.conf` path did:
    /// broadcast gating, class/race matrix expansion, gear-progression
    /// scatter, world-buff/login-criteria fallbacks, LLM-URL parsing, and
    /// the hot-path convenience mirrors.
    #[must_use]
    #[expect(clippy::too_many_lines)]
    pub fn into_flat(self) -> BotConfig {
        let Self {
            enabled,
            allow_guild_bots,
            allow_multi_account_alt_bots,
            timing,
            distance,
            health,
            random_bots,
            gear,
            auction,
            ahbot,
            lfg_bg_pvp,
            strategies,
            class_race,
            gear_progression,
            behavior,
            broadcasts,
            quests,
            login,
            jump,
            logging,
            cheats,
            llm,
            dungeon,
            population,
            wild,
            town_life,
            get_a_group,
        } = self;

        // ── class/race probability matrix: 3-pass override expansion ──
        // Base — every valid (class, race) cell defaults to 100, mirroring the
        // upstream pass-1 race default of `get_i32("ClassRaceProb.0.{race}", 100)`.
        let mut class_race_probability = Box::new([[0u32; MAX_RACES]; MAX_CLASSES]);
        for cls in 1..MAX_CLASSES {
            for race in 1..MAX_RACES {
                if let Some(cell) = class_race_probability
                    .get_mut(cls)
                    .and_then(|r| r.get_mut(race))
                {
                    *cell = 100;
                }
            }
        }
        // Pass 1 — race-only entries seed every class for that race.
        for entry in class_race.prob.iter().filter(|p| p.class.is_none()) {
            if let Some(race) = entry.race.map(usize::from) {
                for cls in 1..MAX_CLASSES {
                    if let Some(cell) = class_race_probability
                        .get_mut(cls)
                        .and_then(|r| r.get_mut(race))
                    {
                        *cell = entry.weight;
                    }
                }
            }
        }
        // Pass 2 — class-only entries seed every race for that class.
        for entry in class_race
            .prob
            .iter()
            .filter(|p| p.class.is_some() && p.race.is_none())
        {
            if let Some(cls) = entry.class.map(usize::from) {
                for race in 1..MAX_RACES {
                    if let Some(cell) = class_race_probability
                        .get_mut(cls)
                        .and_then(|r| r.get_mut(race))
                    {
                        *cell = entry.weight;
                    }
                }
            }
        }
        // Pass 3 — fully-specified entries override the single cell.
        for entry in class_race
            .prob
            .iter()
            .filter(|p| p.class.is_some() && p.race.is_some())
        {
            if let (Some(cls), Some(race)) =
                (entry.class.map(usize::from), entry.race.map(usize::from))
                && let Some(cell) = class_race_probability
                    .get_mut(cls)
                    .and_then(|r| r.get_mut(race))
            {
                *cell = entry.weight;
            }
        }
        let class_race_probability_total = class_race_probability
            .iter()
            .flat_map(|row| row.iter().copied())
            .sum();

        let mut fixed_class_race_counts = BTreeMap::new();
        if class_race.use_fixed_class_race_counts {
            for entry in &class_race.fixed_count {
                fixed_class_race_counts.insert((entry.class, entry.race), entry.count);
            }
        }

        // ── level probability: per-level overrides, default 100 ──
        let mut level_probability = Box::new([100u32; MAX_LEVEL_PROBABILITY_SLOTS]);
        for entry in &class_race.level_probability {
            if let Some(slot) = level_probability.get_mut(entry.level as usize) {
                *slot = entry.weight;
            }
        }

        // ── gear progression: scatter phases into the dense matrices ──
        let mut gear_progression_system_item_levels =
            Box::new([[9_999_999u32; 2]; MAX_GEAR_PROGRESSION_LEVEL]);
        // Heap-built row-by-row to avoid one large stack temporary before the `Box`.
        let mut gear_progression_system_items: Box<
            [[[[i32; 19]; 4]; MAX_CLASSES]; MAX_GEAR_PROGRESSION_LEVEL],
        > = (0..MAX_GEAR_PROGRESSION_LEVEL)
            .map(|_| std::array::from_fn(|_| std::array::from_fn(|_| [-1_i32; 19])))
            .collect::<Vec<_>>()
            .into_boxed_slice()
            .try_into()
            .unwrap_or_else(|_: Box<[_]>| unreachable!("MAX_GEAR_PROGRESSION_LEVEL rows"));
        for phase in &gear_progression.phase {
            if let Some(levels) = gear_progression_system_item_levels.get_mut(phase.phase) {
                if let Some(min) = phase.min_item_level
                    && let Some(slot) = levels.get_mut(0)
                {
                    *slot = min;
                }
                if let Some(max) = phase.max_item_level
                    && let Some(slot) = levels.get_mut(1)
                {
                    *slot = max;
                }
            }
            for item in &phase.item {
                if let Some(cell) = gear_progression_system_items
                    .get_mut(phase.phase)
                    .and_then(|a| a.get_mut(item.class))
                    .and_then(|b| b.get_mut(item.spec))
                    .and_then(|c| c.get_mut(item.slot))
                {
                    *cell = item.item_id;
                }
            }
        }

        // ── world buffs ──
        let world_buffs: Vec<WorldBuff> = behavior
            .world_buff
            .iter()
            .map(|b| WorldBuff {
                spell_id: b.spell_id,
                faction_id: b.faction_id,
                class_id: b.class_id,
                spec_id: b.spec_id,
                min_level: b.min_level,
                max_level: b.max_level,
                event_id: b.event_id,
            })
            .collect();

        // ── login criteria: built-in fallback when none supplied ──
        let login_criteria = if login.criteria.is_empty() {
            vec![
                vec!["group".to_owned()],
                vec!["arena".to_owned()],
                vec!["bg".to_owned()],
                vec!["guild".to_owned()],
                vec!["logoff,classrace,level,online".to_owned()],
                vec!["logoff,classrace,level".to_owned()],
                vec!["logoff,classrace".to_owned()],
            ]
        } else {
            login.criteria
        };
        // Comma-joined groups (the built-in fallback above, and anything an operator writes as
        // `criteria = [["logoff,classrace,level"]]`) become one token per criterion here, so the
        // brackets they name actually apply. See `split_criteria_tokens`.
        let login_criteria: Vec<Vec<String>> = login_criteria
            .iter()
            .map(|group| split_criteria_tokens(group))
            .collect();

        // ── name-list case normalisation ──
        let toggle_always_online_accounts = random_bots
            .toggle_always_online_accounts
            .iter()
            .map(|s| s.to_uppercase())
            .collect();
        let toggle_always_online_chars = random_bots
            .toggle_always_online_chars
            .iter()
            .map(|s| capitalize_first(s))
            .collect();

        let random_bot_maps = random_bots.maps.clone();
        let random_bot_maps_as_string = random_bot_maps
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");

        let llm_end_point_url = parse_llm_url(&llm.api_endpoint);

        // Derived hot-path mirrors.
        let react_delay = timing.react_delay;
        let max_wait_for_move = timing.max_wait_for_move;
        let eat_hp_threshold = if health.low_health > 0 {
            crate::num::f32_from_u32(health.low_health) / 100.0
        } else {
            0.75
        };
        let drink_mana_threshold = if health.medium_mana > 0 {
            crate::num::f32_from_u32(health.medium_mana) / 100.0
        } else {
            0.75
        };
        let debug = !logging.debug_filter.is_empty();

        BotConfig {
            enabled,
            allow_guild_bots,
            allow_multi_account_alt_bots,

            global_cool_down: timing.global_cool_down,
            react_delay,
            max_wait_for_move,
            expire_action_time: timing.expire_action_time,
            dispel_aura_duration: timing.dispel_aura_duration,
            passive_delay: timing.passive_delay,
            repeat_delay: timing.repeat_delay,
            error_delay: timing.error_delay,
            rpg_delay: timing.rpg_delay,
            sit_delay: timing.sit_delay,
            return_delay: timing.return_delay,
            loot_delay: timing.loot_delay,

            sight_distance: distance.sight,
            spell_distance: distance.spell,
            react_distance: distance.react,
            grind_distance: distance.grind,
            loot_distance: distance.loot,
            group_member_loot_distance: distance.group_member_loot,
            group_member_loot_distance_with_active_master: distance
                .group_member_loot_with_active_master,
            gathering_distance: distance.gathering,
            group_member_gathering_distance: distance.group_member_gathering,
            group_member_gathering_distance_with_active_master: distance
                .group_member_gathering_with_active_master,
            shoot_distance: distance.shoot,
            flee_distance: distance.flee,
            too_close_distance: distance.too_close,
            melee_distance: distance.melee,
            follow_distance: distance.follow,
            raid_follow_distance: distance.raid_follow,
            wander_min_distance: distance.wander_min,
            wander_max_distance: distance.wander_max,
            whisper_distance: distance.whisper,
            contact_distance: distance.contact,
            aoe_radius: distance.aoe_radius,
            rpg_distance: distance.rpg,
            target_pos_recalc_distance: distance.target_pos_recalc,
            far_distance: distance.far,
            heal_distance: distance.heal,
            proximity_distance: distance.proximity,
            max_free_move_distance: distance.max_free_move,
            free_move_delay: distance.free_move_delay,

            critical_health: health.critical_health,
            low_health: health.low_health,
            medium_health: health.medium_health,
            almost_full_health: health.almost_full_health,
            low_mana: health.low_mana,
            medium_mana: health.medium_mana,

            open_go_spell: random_bots.open_go_spell,
            random_bot_autologin: random_bots.autologin,
            bot_autologin: random_bots.bot_autologin,
            random_bot_maps_as_string,
            random_bot_maps,
            random_bot_quest_items: random_bots.quest_items,
            random_bot_accounts: Vec::new(),
            random_bot_spell_ids: random_bots.spell_ids,
            random_bot_quest_ids: random_bots.quest_ids,
            immune_spell_ids: random_bots.immune_spell_ids,
            free_alt_bots: Vec::new(),
            toggle_always_online_accounts,
            toggle_always_online_chars,
            enable_random_teleports: random_bots.enable_random_teleports,
            enable_minimal_move: random_bots.enable_minimal_move,
            random_bot_teleport_distance: random_bots.teleport_distance,
            random_bot_teleport_near_player: random_bots.teleport_near_player,
            transport_teleport_type: random_bots.transport_teleport_type,
            random_bot_teleport_near_player_max_amount: random_bots.teleport_near_player_max_amount,
            random_bot_teleport_near_player_max_amount_radius: random_bots
                .teleport_near_player_max_amount_radius,

            random_gear_max_level: gear.max_level,
            random_gear_max_diff: gear.max_diff,
            random_gear_upgrade_enabled: gear.upgrade_enabled,
            random_gear_tabards: gear.tabards,
            random_gear_tabards_replace_guild: gear.tabards_replace_guild,
            random_gear_tabards_unobtainable: gear.tabards_unobtainable,
            random_gear_tabards_chance: gear.tabards_chance,
            random_gear_blacklist: gear.blacklist,
            random_gear_whitelist: gear.whitelist,
            random_gear_progression: gear.progression,
            random_gear_lowering_chance: gear.lowering_chance,
            roll_bad_items_with_player: gear.roll_bad_items_with_player,
            random_bot_max_level_chance: gear.max_level_chance,
            random_bot_rpg_chance: gear.rpg_chance,
            use_potion_chance: gear.use_potion_chance,
            attack_emote_chance: gear.attack_emote_chance,
            random_bot_auto_create: random_bots.auto_create,
            min_random_bots: random_bots.min_random_bots,
            max_random_bots: random_bots.max_random_bots,
            random_bot_update_interval: random_bots.update_interval,
            random_bot_count_change_min_interval: random_bots.count_change_min_interval,
            random_bot_count_change_max_interval: random_bots.count_change_max_interval,
            random_bot_timed_logout: random_bots.timed_logout,
            random_bot_timed_offline: random_bots.timed_offline,
            min_random_bot_in_world_time: random_bots.min_in_world_time,
            max_random_bot_in_world_time: random_bots.max_in_world_time,
            min_random_bot_revive_time: random_bots.min_revive_time,
            max_random_bot_revive_time: random_bots.max_revive_time,
            min_random_bot_pvp_time: random_bots.min_pvp_time,
            max_random_bot_pvp_time: random_bots.max_pvp_time,
            random_bots_max_logins_per_interval: random_bots.max_logins_per_interval,
            random_bots_per_interval: random_bots.per_interval,
            min_random_bots_price_change_interval: random_bots.min_price_change_interval,
            max_random_bots_price_change_interval: random_bots.max_price_change_interval,

            should_query_ah_listings_outside_of_ah: auction.should_query_listings_outside_of_ah,
            ah_over_vendor_item_ids: auction.ah_over_vendor_item_ids,
            vendor_over_ah_item_ids: auction.vendor_over_ah_item_ids,
            bot_check_all_auction_listings: auction.bot_check_all_listings,
            bots_save_epics: auction.bots_save_epics,

            ahbot: crate::config::typed::AhbotConfig {
                enabled: ahbot.enabled,
                update_interval_s: ahbot.update_interval_s,
                max_item_level: ahbot.max_item_level,
                max_required_level: ahbot.max_required_level,
                default_min_price: ahbot.default_min_price,
                price_multiplier: ahbot.price_multiplier,
                price_quality_multiplier: ahbot.price_quality_multiplier,
                always_available_money: ahbot.always_available_money,
                max_auction_count: ahbot.max_auction_count,
                under_price_probability: ahbot.under_price_probability,
                stack_reduce_price: ahbot.stack_reduce_price,
                item_buy_min_interval: ahbot.item_buy_min_interval,
                item_buy_max_interval: ahbot.item_buy_max_interval,
                item_sell_min_interval: ahbot.item_sell_min_interval,
                item_sell_max_interval: ahbot.item_sell_max_interval,
                max_sell_interval: ahbot.max_sell_interval,
                history_days: ahbot.history_days,
                send_mail: ahbot.send_mail,
                ignore_item_ids: ahbot.ignore_item_ids,
                ignore_vendor_item_ids: ahbot.ignore_vendor_item_ids,
            },

            random_bot_join_lfg: lfg_bg_pvp.join_lfg,
            log_random_bot_join_lfg: lfg_bg_pvp.log_join_lfg,
            random_bot_join_bg: lfg_bg_pvp.join_bg,
            random_bot_auto_join_bg: lfg_bg_pvp.auto_join_bg,
            random_bot_bracket_count: lfg_bg_pvp.bracket_count,
            random_bot_login_at_startup: lfg_bg_pvp.login_at_startup,
            random_bot_tele_level: lfg_bg_pvp.tele_level,
            log_in_group_only: lfg_bg_pvp.log_in_group_only,
            log_values_per_tick: lfg_bg_pvp.log_values_per_tick,
            fleeing_enabled: lfg_bg_pvp.fleeing_enabled,
            summon_at_innkeepers_enabled: lfg_bg_pvp.summon_at_innkeepers_enabled,
            combat_strategies: strategies.combat,
            non_combat_strategies: strategies.non_combat,
            react_strategies: strategies.react,
            dead_strategies: strategies.dead,
            random_bot_combat_strategies: strategies.random_bot_combat,
            random_bot_non_combat_strategies: strategies.random_bot_non_combat,
            random_bot_react_strategies: strategies.random_bot_react,
            random_bot_dead_strategies: strategies.random_bot_dead,
            random_bot_min_level: lfg_bg_pvp.min_level,
            random_bot_max_level: lfg_bg_pvp.max_level,
            random_change_multiplier: lfg_bg_pvp.change_multiplier,

            spec_probability: Box::new([[0; 10]; MAX_CLASSES]),
            premade_level_spec: (0..MAX_CLASSES)
                .map(|_| std::array::from_fn(|_| std::array::from_fn(|_| String::new())))
                .collect::<Vec<[[String; 91]; 10]>>()
                .into_boxed_slice()
                .try_into()
                .unwrap_or_else(|_: Box<[[[String; 91]; 10]]>| unreachable!("MAX_CLASSES rows")),
            class_race_probability_total,
            class_race_probability,
            use_fixed_class_race_counts: class_race.use_fixed_class_race_counts,
            fixed_class_race_counts,
            level_probability,

            gear_progression_system_enabled: gear_progression.enabled,
            gear_progression_system_item_levels,
            gear_progression_system_items,

            command_prefix: behavior.command_prefix,
            command_separator: behavior.command_separator,
            random_bot_account_prefix: behavior.account_prefix,
            random_bot_account_count: behavior.account_count,
            delete_random_bot_accounts: behavior.delete_accounts,
            random_bot_guild_count: behavior.guild_count,
            delete_random_bot_guilds: behavior.delete_guilds,
            random_bot_arena_team_count: behavior.arena_team_count,
            delete_random_bot_arena_teams: behavior.delete_arena_teams,
            random_bot_arena_teams: Vec::new(),
            randombots_walking_rpg: behavior.walking_rpg,
            randombots_walking_rpg_in_doors: behavior.walking_rpg_in_doors,
            boost_follow: behavior.boost_follow,
            turn_in_rpg: behavior.turn_in_rpg,
            global_sound_effects: behavior.global_sound_effects,
            share_targets: behavior.share_targets,
            random_bot_guilds: Vec::new(),
            pvp_prohibited_zone_ids: behavior.pvp_prohibited_zone_ids,
            enable_greet: behavior.enable_greet,
            random_bot_show_helmet: behavior.show_helmet,
            random_bot_show_cloak: behavior.show_cloak,
            disable_random_levels: behavior.disable_random_levels,
            instant_randomize: behavior.instant_randomize,
            gearscorecheck: behavior.gearscorecheck,
            level_check: behavior.level_check,
            random_bot_pre_quests: behavior.pre_quests,
            playerbots_xp_rate: behavior.xp_rate,
            disable_bot_optimizations: behavior.disable_bot_optimizations,
            disable_activity_priorities: behavior.disable_activity_priorities,
            force_active_when_near_player: behavior.force_active_when_near_player,
            limit_combat_activity: behavior.limit_combat_activity,
            guild_order_always_active: behavior.guild_order_always_active,
            bot_active_alone: behavior.bot_active_alone,
            diff_with_player: behavior.diff_with_player,
            diff_empty: behavior.diff_empty,
            min_enchanting_bot_level: behavior.min_enchanting_bot_level,
            randombot_starting_level: behavior.starting_level,
            random_bot_say_without_master: behavior.say_without_master,
            random_bot_invite_player: behavior.invite_player,
            random_bot_group_nearby: behavior.group_nearby,
            random_bot_raid_nearby: behavior.raid_nearby,
            random_bot_guild_nearby: behavior.guild_nearby,
            random_bot_form_guild: behavior.form_guild,
            random_bot_random_password: behavior.random_password,
            invite_chat: behavior.invite_chat,
            enable_off_spec_strategies: behavior.enable_off_spec_strategies,
            use_wander_as_default_follow_strategy: behavior.use_wander_as_default_follow_strategy,
            default_formation: behavior.default_formation,

            guild_max_bot_limit: behavior.guild_max_bot_limit,

            enable_broadcasts: broadcasts.enabled,
            broadcast_chance_max_value: if broadcasts.enabled { 30000 } else { 0 },

            broadcast_to_guild_global_chance: broadcasts.to_guild_global_chance,
            broadcast_to_world_global_chance: broadcasts.to_world_global_chance,
            broadcast_to_general_global_chance: broadcasts.to_general_global_chance,
            broadcast_to_trade_global_chance: broadcasts.to_trade_global_chance,
            broadcast_to_lfg_global_chance: broadcasts.to_lfg_global_chance,
            broadcast_to_local_defense_global_chance: broadcasts.to_local_defense_global_chance,
            broadcast_to_world_defense_global_chance: broadcasts.to_world_defense_global_chance,
            broadcast_to_guild_recruitment_global_chance: broadcasts
                .to_guild_recruitment_global_chance,
            broadcast_to_say_global_chance: broadcasts.to_say_global_chance,
            broadcast_to_yell_global_chance: broadcasts.to_yell_global_chance,

            broadcast_chance_looting_item_poor: broadcasts.looting_item_poor,
            broadcast_chance_looting_item_normal: broadcasts.looting_item_normal,
            broadcast_chance_looting_item_uncommon: broadcasts.looting_item_uncommon,
            broadcast_chance_looting_item_rare: broadcasts.looting_item_rare,
            broadcast_chance_looting_item_epic: broadcasts.looting_item_epic,
            broadcast_chance_looting_item_legendary: broadcasts.looting_item_legendary,
            broadcast_chance_looting_item_artifact: broadcasts.looting_item_artifact,

            broadcast_chance_quest_accepted: broadcasts.quest_accepted,
            broadcast_chance_quest_update_objective_completed: broadcasts
                .quest_update_objective_completed,
            broadcast_chance_quest_update_objective_progress: broadcasts
                .quest_update_objective_progress,
            broadcast_chance_quest_update_failed_timer: broadcasts.quest_update_failed_timer,
            broadcast_chance_quest_update_complete: broadcasts.quest_update_complete,
            broadcast_chance_quest_turned_in: broadcasts.quest_turned_in,

            broadcast_chance_kill_normal: broadcasts.kill_normal,
            broadcast_chance_kill_elite: broadcasts.kill_elite,
            broadcast_chance_kill_rareelite: broadcasts.kill_rareelite,
            broadcast_chance_kill_worldboss: broadcasts.kill_worldboss,
            broadcast_chance_kill_rare: broadcasts.kill_rare,
            broadcast_chance_kill_unknown: broadcasts.kill_unknown,
            broadcast_chance_kill_pet: broadcasts.kill_pet,
            broadcast_chance_kill_player: broadcasts.kill_player,

            broadcast_chance_levelup_generic: broadcasts.levelup_generic,
            broadcast_chance_levelup_ten_x: broadcasts.levelup_ten_x,
            broadcast_chance_levelup_max_level: broadcasts.levelup_max_level,

            broadcast_chance_suggest_instance: broadcasts.suggest_instance,
            broadcast_chance_suggest_quest: broadcasts.suggest_quest,
            broadcast_chance_suggest_grind_materials: broadcasts.suggest_grind_materials,
            broadcast_chance_suggest_grind_reputation: broadcasts.suggest_grind_reputation,
            broadcast_chance_suggest_sell: broadcasts.suggest_sell,
            broadcast_chance_suggest_something: broadcasts.suggest_something,
            broadcast_chance_suggest_something_toxic: broadcasts.suggest_something_toxic,

            broadcast_chance_suggest_toxic_links: broadcasts.suggest_toxic_links,
            toxic_links_prefix: broadcasts.toxic_links_prefix,
            toxic_links_replies_chance: broadcasts.toxic_links_replies_chance,

            broadcast_chance_suggest_thunderfury: broadcasts.suggest_thunderfury,
            thunderfury_replies_chance: broadcasts.thunderfury_replies_chance,

            broadcast_chance_guild_management: broadcasts.guild_management,

            guild_replies_rate: broadcasts.guild_replies_rate,

            bot_accept_duel_minimum_level: behavior.accept_duel_minimum_level,

            talents_in_public_note: behavior.talents_in_public_note,
            non_gm_free_summon: behavior.non_gm_free_summon,

            self_bot_level: behavior.self_bot_level,
            iterations_per_tick: behavior.iterations_per_tick,

            auto_pick_reward: quests.auto_pick_reward,
            auto_equip_upgrade_loot: quests.auto_equip_upgrade_loot,
            sync_quest_with_player: quests.sync_quest_with_player,
            sync_quest_for_player: quests.sync_quest_for_player,
            auto_train_spells: quests.auto_train_spells,
            auto_pick_talents: quests.auto_pick_talents,
            auto_learn_trainer_spells: quests.auto_learn_trainer_spells,
            auto_learn_quest_spells: quests.auto_learn_quest_spells,
            auto_learn_dropped_spells: quests.auto_learn_dropped_spells,
            auto_do_quests: quests.auto_do_quests,
            sync_level_with_players: quests.sync_level_with_players,
            sync_level_max_above: quests.sync_level_max_above,
            sync_level_no_player: quests
                .sync_level_no_player
                .unwrap_or(behavior.starting_level),
            tweak_value: quests.tweak_value,
            respawn_mod_neutral: quests.respawn_mod_neutral,
            respawn_mod_hostile: quests.respawn_mod_hostile,
            respawn_mod_threshold: quests.respawn_mod_threshold,
            respawn_mod_max: quests.respawn_mod_max,
            respawn_mod_for_player_bots: quests.respawn_mod_for_player_bots,
            respawn_mod_for_instances: quests.respawn_mod_for_instances,

            random_bot_login_with_player: login.with_player,
            async_bot_login: login.async_login,
            preload_holders: login.preload_holders,
            free_room_for_non_spare_bots: login.free_room_for_non_spare_bots,
            login_bots_near_player_range: login.bots_near_player_range,
            default_login_criteria: split_criteria_tokens(&login.default_criteria),
            login_criteria,

            jump_in_bg: jump.in_bg,
            jump_with_player: jump.with_player,
            jump_follow: jump.follow,
            jump_chase: jump.chase,
            use_knockback: jump.use_knockback,
            jump_no_combat_chance: jump.no_combat_chance,
            jump_melee_in_combat_chance: jump.melee_in_combat_chance,
            jump_random_chance: jump.random_chance,
            jump_in_place_chance: jump.in_place_chance,
            jump_backward_chance: jump.backward_chance,
            jump_height_limit: jump.height_limit,
            jump_v_speed: jump.v_speed,
            jump_h_speed: jump.h_speed,

            allowed_log_files: logging.allowed_log_files,
            debug_filter: logging.debug_filter,

            bot_cheat_mask: cheat_mask(&cheats.bot),
            rnd_bot_cheat_mask: cheat_mask(&cheats.rnd_bot),

            world_buffs,

            command_server_port: behavior.command_server_port,
            perf_mon_enabled: behavior.perf_mon_enabled,
            explicit_db_store_save: behavior.explicit_db_store_save,

            llm_api_endpoint: llm.api_endpoint,
            llm_api_key: llm.api_key,
            llm_api_json: llm.api_json,
            llm_pre_prompt: llm.pre_prompt,
            llm_pre_rpg_prompt: llm.pre_rpg_prompt,
            llm_prompt: llm.prompt,
            llm_post_prompt: llm.post_prompt,
            llm_response_start_pattern: llm.response_start_pattern,
            llm_response_end_pattern: llm.response_end_pattern,
            llm_response_delete_pattern: llm.response_delete_pattern,
            llm_response_split_pattern: llm.response_split_pattern,
            llm_enabled: llm.enabled,
            llm_context_length: llm.context_length,
            llm_bot_to_bot_chat_chance: llm.bot_to_bot_chat_chance,
            llm_generation_timeout: llm.generation_timeout,
            llm_max_simultanious_generations: llm.max_simultanious_generations,
            llm_rpg_ai_chat_chance: llm.rpg_ai_chat_chance,
            llm_global_context: llm.global_context,
            llm_end_point_url,

            eat_drink_min_distance: behavior.eat_drink_min_distance,
            eat_drink_max_distance: behavior.eat_drink_max_distance,

            react_delay_ms: react_delay,
            max_wait_for_move_ms: max_wait_for_move,
            attacker_refresh_ms: u64::from(react_delay) * 5,
            nearby_refresh_ms: u64::from(react_delay) * 10,
            nearby_scan_range: distance.sight,
            eat_hp_threshold,
            drink_mana_threshold,
            debug,
            dungeon,
            population,
            wild,
            town_life,
            get_a_group,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat() -> BotConfig {
        BotConfigToml::default().into_flat()
    }

    #[test]
    fn default_convenience_mirrors_track_canonical_fields() {
        let cfg = flat();
        assert_eq!(cfg.react_delay, 100);
        assert_eq!(cfg.max_wait_for_move, 3000);
        assert_eq!(cfg.react_delay_ms, 100);
        assert_eq!(cfg.max_wait_for_move_ms, 3000);
        assert!((cfg.nearby_scan_range - 75.0).abs() < 0.01);
        assert!((cfg.eat_hp_threshold - 0.50).abs() < 0.01);
        assert!((cfg.drink_mana_threshold - 0.40).abs() < 0.01);
    }

    #[test]
    fn overriding_health_thresholds_retunes_eat_drink() {
        let mut toml = BotConfigToml::default();
        toml.health.low_health = 40;
        toml.health.medium_mana = 30;
        toml.timing.react_delay = 200;
        toml.timing.max_wait_for_move = 5000;

        let cfg = toml.into_flat();

        assert_eq!(cfg.react_delay_ms, 200);
        assert_eq!(cfg.attacker_refresh_ms, 1000);
        assert_eq!(cfg.nearby_refresh_ms, 2000);
        assert!((cfg.eat_hp_threshold - 0.40).abs() < 0.01);
        assert!((cfg.drink_mana_threshold - 0.30).abs() < 0.01);
    }

    #[test]
    fn debug_flag_follows_debug_filter() {
        let mut toml = BotConfigToml::default();
        toml.logging.debug_filter = vec!["x".to_owned()];
        assert!(toml.into_flat().debug);

        let mut empty = BotConfigToml::default();
        empty.logging.debug_filter.clear();
        assert!(!empty.into_flat().debug);
    }

    #[test]
    fn world_buffs_lower_from_array_of_tables() {
        let parsed: BotConfigToml = toml::from_str(
            "[[behavior.world_buff]]\nspell_id = 100\n\
             [[behavior.world_buff]]\nspell_id = 200\nfaction_id = 7\n",
        )
        .expect("parse world buffs");
        let cfg = parsed.into_flat();
        assert_eq!(cfg.world_buffs.len(), 2);
        let spell_ids: Vec<u32> = cfg.world_buffs.iter().map(|b| b.spell_id).collect();
        assert!(spell_ids.contains(&100));
        assert!(spell_ids.contains(&200));
        assert_eq!(cfg.world_buffs.get(1).map(|b| b.faction_id), Some(7));
    }

    #[test]
    fn login_criteria_falls_back_to_defaults() {
        let cfg = flat();
        assert_eq!(cfg.login_criteria.len(), 7);
        assert_eq!(cfg.login_criteria.first(), Some(&vec!["group".to_owned()]));
    }

    #[test]
    fn login_criteria_uses_supplied_groups() {
        let parsed: BotConfigToml =
            toml::from_str("[login]\ncriteria = [[\"group\"], [\"arena\", \"bg\"]]\n")
                .expect("parse login criteria");
        assert_eq!(parsed.into_flat().login_criteria.len(), 2);
    }

    /// The comma-joined fallback groups must arrive as SEPARATE criterion tokens.
    ///
    /// Regression: they were stored as one string per group (`"logoff,classrace,level,online"`),
    /// and `parse_criterion` matches exact names only — so the group parsed to NOTHING and the
    /// class/race and level brackets never applied on any attempt. That fails open: with the
    /// brackets inert, attempts 4-6 admit essentially any offline bot.
    #[test]
    fn comma_joined_login_criteria_are_split_into_tokens() {
        let cfg = flat();
        assert_eq!(
            cfg.login_criteria.get(4),
            Some(&vec![
                "logoff".to_owned(),
                "classrace".to_owned(),
                "level".to_owned(),
                "online".to_owned(),
            ]),
            "attempt 4's group must be four criteria, not one unmatched string"
        );
        assert_eq!(
            cfg.login_criteria.get(6),
            Some(&vec!["logoff".to_owned(), "classrace".to_owned()])
        );
    }

    /// An operator writing a comma string (the reference config's own syntax) gets the same
    /// treatment, and surrounding whitespace is trimmed rather than producing dead tokens.
    #[test]
    fn supplied_comma_criteria_are_split_and_trimmed() {
        let parsed: BotConfigToml =
            toml::from_str("[login]\ncriteria = [[\"logoff, classrace ,level\"]]\n")
                .expect("parse login criteria");
        assert_eq!(
            parsed.into_flat().login_criteria.first(),
            Some(&vec![
                "logoff".to_owned(),
                "classrace".to_owned(),
                "level".to_owned(),
            ])
        );
    }

    #[test]
    fn cheat_names_lower_to_the_expected_mask() {
        assert_eq!(cheat_mask(&["taxi".to_owned()]), 1);
        assert_eq!(
            cheat_mask(&["taxi".to_owned(), "item".to_owned(), "breath".to_owned()]),
            1 | (1 << 5) | (1 << 10)
        );
        assert_eq!(cheat_mask(&[]), 0);
        assert_eq!(cheat_mask(&["unknown".to_owned()]), 0);
    }

    #[test]
    fn default_cheats_leave_out_the_item_cheat() {
        let cfg = flat();
        let expected = 1 | (1 << 10); // taxi | breath (Silvermoon: no free items)
        assert_eq!(cfg.bot_cheat_mask, expected);
        assert_eq!(cfg.rnd_bot_cheat_mask, expected);
    }

    #[test]
    fn llm_endpoint_parses_into_host_port_path() {
        let url = parse_llm_url("http://localhost:5001/api/v1/generate");
        assert_eq!(url.hostname, "localhost");
        assert_eq!(url.port, 5001);
        assert_eq!(url.path, "/api/v1/generate");
        assert!(!url.https);

        let https = parse_llm_url("https://api.example.com/v1");
        assert_eq!(https.hostname, "api.example.com");
        assert_eq!(https.port, 443);
        assert!(https.https);

        let no_path = parse_llm_url("http://host");
        assert_eq!(no_path.hostname, "host");
        assert_eq!(no_path.port, 80);
        assert_eq!(no_path.path, "/");
    }

    #[test]
    fn toggle_always_online_lists_are_case_normalised() {
        let parsed: BotConfigToml = toml::from_str(
            "[random_bots]\n\
             toggle_always_online_accounts = [\"admin\", \"User\"]\n\
             toggle_always_online_chars = [\"boss\", \"thrall\"]\n",
        )
        .expect("parse toggle lists");
        let cfg = parsed.into_flat();
        assert_eq!(cfg.toggle_always_online_accounts, vec!["ADMIN", "USER"]);
        assert_eq!(cfg.toggle_always_online_chars, vec!["Boss", "Thrall"]);
    }

    #[test]
    fn broadcast_max_value_is_gated_by_the_enable_flag() {
        let on = flat();
        assert_eq!(on.broadcast_chance_max_value, 30000);

        let mut off_toml = BotConfigToml::default();
        off_toml.broadcasts.enabled = false;
        assert_eq!(off_toml.into_flat().broadcast_chance_max_value, 0);
    }

    #[test]
    fn sync_level_no_player_inherits_starting_level() {
        let mut toml = BotConfigToml::default();
        toml.behavior.starting_level = 25;
        assert_eq!(toml.into_flat().sync_level_no_player, 25);
    }

    #[test]
    fn sync_level_no_player_can_be_overridden() {
        let mut toml = BotConfigToml::default();
        toml.behavior.starting_level = 25;
        toml.quests.sync_level_no_player = Some(50);
        assert_eq!(toml.into_flat().sync_level_no_player, 50);
    }

    #[test]
    fn class_race_probability_overrides_stack_by_specificity() {
        let parsed: BotConfigToml = toml::from_str(
            "[[class_race.prob]]\nrace = 1\nweight = 80\n\
             [[class_race.prob]]\nclass = 2\nweight = 50\n\
             [[class_race.prob]]\nclass = 2\nrace = 3\nweight = 25\n",
        )
        .expect("parse class/race prob");
        let cfg = parsed.into_flat();

        // Race 1 default override: every class gets 80…
        assert_eq!(
            cfg.class_race_probability
                .get(1)
                .and_then(|r| r.get(1))
                .copied(),
            Some(80)
        );
        assert_eq!(
            cfg.class_race_probability
                .get(4)
                .and_then(|r| r.get(1))
                .copied(),
            Some(80)
        );
        // …but class 2's class-wide override wins over the race default.
        assert_eq!(
            cfg.class_race_probability
                .get(2)
                .and_then(|r| r.get(2))
                .copied(),
            Some(50)
        );
        // Class 2 / race 3 specific cell.
        assert_eq!(
            cfg.class_race_probability
                .get(2)
                .and_then(|r| r.get(3))
                .copied(),
            Some(25)
        );
    }

    #[test]
    fn gear_progression_defaults_to_unset_sentinels() {
        let cfg = flat();
        for phase in 0..MAX_GEAR_PROGRESSION_LEVEL {
            assert_eq!(
                cfg.gear_progression_system_item_levels
                    .get(phase)
                    .and_then(|a| a.first())
                    .copied(),
                Some(9_999_999)
            );
        }
        assert_eq!(
            cfg.gear_progression_system_items
                .first()
                .and_then(|a| a.get(1))
                .and_then(|b| b.first())
                .and_then(|c| c.first())
                .copied(),
            Some(-1)
        );
    }

    #[test]
    fn gear_progression_scatters_phase_items() {
        let parsed: BotConfigToml = toml::from_str(
            "[[gear_progression.phase]]\nphase = 0\nmin_item_level = 10\nmax_item_level = 20\n\
             [[gear_progression.phase.item]]\nclass = 1\nspec = 0\nslot = 5\nitem_id = 1234\n",
        )
        .expect("parse gear progression");
        let cfg = parsed.into_flat();
        assert_eq!(
            cfg.gear_progression_system_item_levels.first().copied(),
            Some([10, 20])
        );
        assert_eq!(
            cfg.gear_progression_system_items
                .first()
                .and_then(|a| a.get(1))
                .and_then(|b| b.first())
                .and_then(|c| c.get(5))
                .copied(),
            Some(1234)
        );
    }

    #[test]
    fn default_round_trips_through_toml() {
        let text = toml::to_string_pretty(&BotConfigToml::default()).expect("serialize");
        let parsed: BotConfigToml = toml::from_str(&text).expect("re-parse");
        assert_eq!(parsed.into_flat(), BotConfigToml::default().into_flat());
    }
}
