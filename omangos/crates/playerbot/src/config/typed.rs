//! Flat runtime `BotConfig` struct read by the AI hot path.
//!
//! Mirrors every field of the C++ `PlayerbotAIConfig` class (see
//! `playerbot/PlayerbotAIConfig.h`) using the same default values. The
//! grouped, operator-facing TOML shape lives in
//! [`super::toml::BotConfigToml`]; [`BotConfigToml::into_flat`] lowers it
//! into this struct (running the derive/finalize passes). Construct a
//! default via `BotConfigToml::default().into_flat()`.
//!
//! Hot-path consumers in the Rust AI crate read via
//! `crate::config::get()`, seeing the convenience-mirror field names
//! (`react_delay_ms`, `nearby_scan_range`, `eat_hp_threshold`, …).
//!
//! [`BotConfigToml::into_flat`]: super::toml::BotConfigToml::into_flat

use std::collections::BTreeMap;

use super::toml::BotConfigToml;

/// Number of gear progression phases (mirrors `MAX_GEAR_PROGRESSION_LEVEL`
/// in the C++ header).
pub const MAX_GEAR_PROGRESSION_LEVEL: usize = 6;

/// `CMaNGOS` `MAX_CLASSES` is 12 across all expansions (11 player classes
/// plus 0 as a sentinel; death knight is slot 6 and is only valid on
/// wotlk but the table size is the same everywhere).
pub const MAX_CLASSES: usize = 12;

/// `CMaNGOS` `MAX_RACES` is 12 (used as array size even though some races
/// are expansion-gated).
pub const MAX_RACES: usize = 12;

/// Upper bound on player level (`DEFAULT_MAX_LEVEL` in the core is 80
/// on wotlk, 70 on tbc, 60 on classic). We use the max across all
/// expansions as the array size; the C++ shim indexes into it using the
/// runtime-selected max level, and entries past that are never read.
pub const MAX_LEVEL_PROBABILITY_SLOTS: usize = 81;

/// One entry in the world-buff table. Matches the `worldBuff` struct
/// in the C++ header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorldBuff {
    pub spell_id: u32,
    pub faction_id: u32,
    pub class_id: u32,
    pub spec_id: u32,
    pub min_level: u32,
    pub max_level: u32,
    pub event_id: u32,
}

/// Standalone server-side AuctionHouseBot ("AHbot") settings. upstream: the C++ `AhBotConfig`.
/// Snapshotted per tick into [`AhbotTickConfig`](crate::random_mgr::ahbot::AhbotTickConfig).
#[derive(Debug, Clone, PartialEq)]
pub struct AhbotConfig {
    /// Master switch. Off by default — the AHbot injects auctions into the live economy.
    pub enabled: bool,
    /// Seconds between AHbot passes.
    pub update_interval_s: u32,
    /// Items above this item level are never posted or bid on.
    pub max_item_level: u32,
    /// Items above this required level are never posted or bid on.
    pub max_required_level: u32,
    /// Floor price for items with no vendor value.
    pub default_min_price: u32,
    /// Global price scale.
    pub price_multiplier: f32,
    /// Quality price scale.
    pub price_quality_multiplier: f32,
    /// Flat budget the buy phase spends per house per pass.
    pub always_available_money: u32,
    /// Maximum live auctions per `(category, quality)` cell per house.
    pub max_auction_count: u32,
    /// Chance (0.0..=1.0) a new auction is posted below its computed price.
    pub under_price_probability: f32,
    /// Above this price, posted stack sizes are scaled down.
    pub stack_reduce_price: u32,
    /// Minimum seconds between AHbot bids on the same item/category.
    pub item_buy_min_interval: u32,
    /// Maximum of that buy-throttle jitter, and the answer-count window.
    pub item_buy_max_interval: u32,
    /// Minimum seconds between AHbot re-lists of the same item/category.
    pub item_sell_min_interval: u32,
    /// Maximum of that sell-throttle jitter.
    pub item_sell_max_interval: u32,
    /// An item whose sell-delay elapsed longer than this ago is skipped, not re-listed.
    pub max_sell_interval: u32,
    /// Days of market history retained before pruning.
    pub history_days: u32,
    /// Send negotiation mail to players whose listings the AHbot finds overpriced.
    pub send_mail: bool,
    /// Item ids the AHbot never touches.
    pub ignore_item_ids: Vec<u32>,
    /// Vendor item ids exempt from the unlimited-vendor exclusion.
    pub ignore_vendor_item_ids: Vec<u32>,
}

impl Default for AhbotConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            update_interval_s: 900,
            max_item_level: 199,
            max_required_level: 80,
            default_min_price: 20,
            price_multiplier: 1.0,
            price_quality_multiplier: 1.0,
            always_available_money: 200_000,
            max_auction_count: 5,
            under_price_probability: 0.05,
            stack_reduce_price: 1_000_000,
            item_buy_min_interval: 600,
            item_buy_max_interval: 7200,
            item_sell_min_interval: 600,
            item_sell_max_interval: 7200,
            max_sell_interval: 28800,
            history_days: 30,
            send_mail: true,
            ignore_item_ids: vec![49283, 52200, 8494, 6345, 6891, 2460, 37164, 34835],
            ignore_vendor_item_ids: vec![755, 858, 4592, 4593, 1710, 3827, 2455, 3385],
        }
    }
}

/// Parsed URL for the LLM endpoint (`ParsedUrl` in the C++ header).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ParsedLlmUrl {
    pub hostname: String,
    pub path: String,
    pub port: u16,
    pub https: bool,
}

/// Full bot configuration. Fields are laid out in the same order the
/// C++ `Initialize()` method assigns them.
#[derive(Debug, Clone, PartialEq)]
#[expect(clippy::struct_excessive_bools)]
pub struct BotConfig {
    // ── master switch ────────────────────────────────────────────────
    pub enabled: bool,
    pub allow_guild_bots: bool,
    pub allow_multi_account_alt_bots: bool,

    // ── timing scalars ───────────────────────────────────────────────
    pub global_cool_down: u32,
    pub react_delay: u32,
    pub max_wait_for_move: u32,
    pub expire_action_time: u32,
    pub dispel_aura_duration: u32,
    pub passive_delay: u32,
    pub repeat_delay: u32,
    pub error_delay: u32,
    pub rpg_delay: u32,
    pub sit_delay: u32,
    pub return_delay: u32,
    pub loot_delay: u32,

    // ── distance / range scalars ─────────────────────────────────────
    pub sight_distance: f32,
    pub spell_distance: f32,
    pub react_distance: f32,
    pub grind_distance: f32,
    pub loot_distance: f32,
    pub group_member_loot_distance: f32,
    pub group_member_loot_distance_with_active_master: f32,
    pub gathering_distance: f32,
    pub group_member_gathering_distance: f32,
    pub group_member_gathering_distance_with_active_master: f32,
    pub shoot_distance: f32,
    pub flee_distance: f32,
    pub too_close_distance: f32,
    pub melee_distance: f32,
    pub follow_distance: f32,
    pub raid_follow_distance: f32,
    pub wander_min_distance: f32,
    pub wander_max_distance: f32,
    pub whisper_distance: f32,
    pub contact_distance: f32,
    pub aoe_radius: f32,
    pub rpg_distance: f32,
    pub target_pos_recalc_distance: f32,
    pub far_distance: f32,
    pub heal_distance: f32,
    pub proximity_distance: f32,
    pub max_free_move_distance: f32,
    pub free_move_delay: f32,

    // ── health / mana thresholds ─────────────────────────────────────
    pub critical_health: u32,
    pub low_health: u32,
    pub medium_health: u32,
    pub almost_full_health: u32,
    pub low_mana: u32,
    pub medium_mana: u32,

    // ── random bots: identity / population ───────────────────────────
    pub open_go_spell: u32,
    pub random_bot_autologin: bool,
    pub bot_autologin: u32, // BotAutoLogin enum
    pub random_bot_maps_as_string: String,
    pub random_bot_maps: Vec<u32>,
    pub random_bot_quest_items: Vec<u32>,
    pub random_bot_accounts: Vec<u32>,
    pub random_bot_spell_ids: Vec<u32>,
    pub random_bot_quest_ids: Vec<u32>,
    pub immune_spell_ids: Vec<u32>,
    /// Derived at runtime from the login/character DBs (free alt-bot accounts);
    /// not a config input, so lowering leaves it empty.
    pub free_alt_bots: Vec<(u32, u32)>,
    pub toggle_always_online_accounts: Vec<String>,
    pub toggle_always_online_chars: Vec<String>,
    pub enable_random_teleports: bool,
    pub enable_minimal_move: bool,
    pub random_bot_teleport_distance: u32,
    pub random_bot_teleport_near_player: bool,
    pub transport_teleport_type: u32,
    pub random_bot_teleport_near_player_max_amount: u32,
    pub random_bot_teleport_near_player_max_amount_radius: f32,

    // ── random gear ──────────────────────────────────────────────────
    pub random_gear_max_level: u32,
    pub random_gear_max_diff: u32,
    pub random_gear_upgrade_enabled: bool,
    pub random_gear_tabards: bool,
    pub random_gear_tabards_replace_guild: bool,
    pub random_gear_tabards_unobtainable: bool,
    pub random_gear_tabards_chance: f32,
    pub random_gear_blacklist: Vec<u32>,
    pub random_gear_whitelist: Vec<u32>,
    pub random_gear_progression: bool,
    pub random_gear_lowering_chance: f32,
    pub roll_bad_items_with_player: bool,
    pub random_bot_max_level_chance: f32,
    pub random_bot_rpg_chance: f32,
    pub use_potion_chance: f32,
    pub attack_emote_chance: f32,
    pub random_bot_auto_create: bool,
    pub min_random_bots: u32,
    pub max_random_bots: u32,
    pub random_bot_update_interval: u32,
    pub random_bot_count_change_min_interval: u32,
    pub random_bot_count_change_max_interval: u32,
    pub random_bot_timed_logout: bool,
    pub random_bot_timed_offline: bool,
    pub min_random_bot_in_world_time: u32,
    pub max_random_bot_in_world_time: u32,
    pub min_random_bot_revive_time: u32,
    pub max_random_bot_revive_time: u32,
    pub min_random_bot_pvp_time: u32,
    pub max_random_bot_pvp_time: u32,
    pub random_bots_max_logins_per_interval: u32,
    pub random_bots_per_interval: u32,
    pub min_random_bots_price_change_interval: u32,
    pub max_random_bots_price_change_interval: u32,

    // ── auction house ────────────────────────────────────────────────
    pub should_query_ah_listings_outside_of_ah: bool,
    pub ah_over_vendor_item_ids: Vec<u32>,
    pub vendor_over_ah_item_ids: Vec<u32>,
    pub bot_check_all_auction_listings: bool,
    pub bots_save_epics: bool,

    // ── LFG / BG / PvP ───────────────────────────────────────────────
    pub random_bot_join_lfg: bool,
    pub log_random_bot_join_lfg: bool,
    pub random_bot_join_bg: bool,
    pub random_bot_auto_join_bg: bool,
    pub random_bot_bracket_count: u32,
    pub random_bot_login_at_startup: bool,
    pub random_bot_tele_level: u32,
    pub log_in_group_only: bool,
    pub log_values_per_tick: bool,
    pub fleeing_enabled: bool,
    pub summon_at_innkeepers_enabled: bool,
    pub combat_strategies: String,
    pub non_combat_strategies: String,
    pub react_strategies: String,
    pub dead_strategies: String,
    pub random_bot_combat_strategies: String,
    pub random_bot_non_combat_strategies: String,
    pub random_bot_react_strategies: String,
    pub random_bot_dead_strategies: String,
    pub random_bot_min_level: u32,
    pub random_bot_max_level: u32,
    pub random_change_multiplier: f32,

    // ── class/race/spec tables ───────────────────────────────────────
    /// `[class][spec]` spec probability; size `MAX_CLASSES × 10` to
    /// match the C++ table.
    pub spec_probability: Box<[[u32; 10]; MAX_CLASSES]>,
    /// `[class][spec][level]` premade spec strings.
    pub premade_level_spec: Box<[[[String; 91]; 10]; MAX_CLASSES]>,
    pub class_race_probability_total: u32,
    pub class_race_probability: Box<[[u32; MAX_RACES]; MAX_CLASSES]>,
    pub use_fixed_class_race_counts: bool,
    pub fixed_class_race_counts: BTreeMap<(u8, u8), u32>,
    pub level_probability: Box<[u32; MAX_LEVEL_PROBABILITY_SLOTS]>,

    // ── gear progression ─────────────────────────────────────────────
    pub gear_progression_system_enabled: bool,
    /// `[phase][0|1]` → min/max item level.
    pub gear_progression_system_item_levels: Box<[[u32; 2]; MAX_GEAR_PROGRESSION_LEVEL]>,
    /// `[phase][class][spec][slot]` → item entry id (or `-1` for unset).
    /// `slot` is `SLOT_EMPTY = 19` (max across all expansions).
    pub gear_progression_system_items:
        Box<[[[[i32; 19]; 4]; MAX_CLASSES]; MAX_GEAR_PROGRESSION_LEVEL]>,

    // ── commands / chat ──────────────────────────────────────────────
    pub command_prefix: String,
    pub command_separator: String,
    pub random_bot_account_prefix: String,
    pub random_bot_account_count: u32,
    pub delete_random_bot_accounts: bool,
    pub random_bot_guild_count: u32,
    pub delete_random_bot_guilds: bool,
    pub random_bot_arena_team_count: u32,
    pub delete_random_bot_arena_teams: bool,
    pub random_bot_arena_teams: Vec<u32>,
    pub randombots_walking_rpg: bool,
    pub randombots_walking_rpg_in_doors: bool,
    pub boost_follow: bool,
    pub turn_in_rpg: bool,
    pub global_sound_effects: bool,
    pub share_targets: bool,
    pub random_bot_guilds: Vec<u32>,
    pub pvp_prohibited_zone_ids: Vec<u32>,
    pub enable_greet: bool,
    pub random_bot_show_helmet: bool,
    pub random_bot_show_cloak: bool,
    pub disable_random_levels: bool,
    pub instant_randomize: bool,
    pub gearscorecheck: bool,
    pub level_check: i32,
    pub random_bot_pre_quests: bool,
    pub playerbots_xp_rate: f32,
    pub disable_bot_optimizations: bool,
    pub disable_activity_priorities: bool,
    pub force_active_when_near_player: bool,
    pub limit_combat_activity: bool,
    pub guild_order_always_active: bool,
    pub bot_active_alone: u32,
    pub diff_with_player: u32,
    pub diff_empty: u32,
    pub min_enchanting_bot_level: u32,
    pub randombot_starting_level: u32,
    pub random_bot_say_without_master: bool,
    pub random_bot_invite_player: bool,
    pub random_bot_group_nearby: bool,
    pub random_bot_raid_nearby: bool,
    pub random_bot_guild_nearby: bool,
    pub random_bot_form_guild: bool,
    pub random_bot_random_password: bool,
    pub invite_chat: bool,
    pub enable_off_spec_strategies: bool,
    pub use_wander_as_default_follow_strategy: bool,
    pub default_formation: String,

    pub guild_max_bot_limit: u32,

    // ── broadcast switches / chances ─────────────────────────────────
    pub enable_broadcasts: bool,
    pub broadcast_chance_max_value: u32,

    pub broadcast_to_guild_global_chance: u32,
    pub broadcast_to_world_global_chance: u32,
    pub broadcast_to_general_global_chance: u32,
    pub broadcast_to_trade_global_chance: u32,
    pub broadcast_to_lfg_global_chance: u32,
    pub broadcast_to_local_defense_global_chance: u32,
    pub broadcast_to_world_defense_global_chance: u32,
    pub broadcast_to_guild_recruitment_global_chance: u32,
    pub broadcast_to_say_global_chance: u32,
    pub broadcast_to_yell_global_chance: u32,

    pub broadcast_chance_looting_item_poor: u32,
    pub broadcast_chance_looting_item_normal: u32,
    pub broadcast_chance_looting_item_uncommon: u32,
    pub broadcast_chance_looting_item_rare: u32,
    pub broadcast_chance_looting_item_epic: u32,
    pub broadcast_chance_looting_item_legendary: u32,
    pub broadcast_chance_looting_item_artifact: u32,

    pub broadcast_chance_quest_accepted: u32,
    pub broadcast_chance_quest_update_objective_completed: u32,
    pub broadcast_chance_quest_update_objective_progress: u32,
    pub broadcast_chance_quest_update_failed_timer: u32,
    pub broadcast_chance_quest_update_complete: u32,
    pub broadcast_chance_quest_turned_in: u32,

    pub broadcast_chance_kill_normal: u32,
    pub broadcast_chance_kill_elite: u32,
    pub broadcast_chance_kill_rareelite: u32,
    pub broadcast_chance_kill_worldboss: u32,
    pub broadcast_chance_kill_rare: u32,
    pub broadcast_chance_kill_unknown: u32,
    pub broadcast_chance_kill_pet: u32,
    pub broadcast_chance_kill_player: u32,

    pub broadcast_chance_levelup_generic: u32,
    pub broadcast_chance_levelup_ten_x: u32,
    pub broadcast_chance_levelup_max_level: u32,

    pub broadcast_chance_suggest_instance: u32,
    pub broadcast_chance_suggest_quest: u32,
    pub broadcast_chance_suggest_grind_materials: u32,
    pub broadcast_chance_suggest_grind_reputation: u32,
    pub broadcast_chance_suggest_sell: u32,
    pub broadcast_chance_suggest_something: u32,
    pub broadcast_chance_suggest_something_toxic: u32,

    pub broadcast_chance_suggest_toxic_links: u32,
    pub toxic_links_prefix: String,
    pub toxic_links_replies_chance: u32,

    pub broadcast_chance_suggest_thunderfury: u32,
    pub thunderfury_replies_chance: u32,

    pub broadcast_chance_guild_management: u32,

    pub guild_replies_rate: u32,

    pub bot_accept_duel_minimum_level: u32,

    pub talents_in_public_note: bool,
    pub non_gm_free_summon: bool,

    pub self_bot_level: u32, // BotSelfBotLevel enum
    pub iterations_per_tick: u32,

    pub auto_pick_reward: String,
    pub auto_equip_upgrade_loot: bool,
    pub sync_quest_with_player: bool,
    pub sync_quest_for_player: bool,
    pub auto_train_spells: String,
    pub auto_pick_talents: String,
    pub auto_learn_trainer_spells: bool,
    pub auto_learn_quest_spells: bool,
    pub auto_learn_dropped_spells: bool,
    pub auto_do_quests: bool,
    pub sync_level_with_players: bool,
    pub sync_level_max_above: u32,
    pub sync_level_no_player: u32,
    pub tweak_value: u32,
    pub respawn_mod_neutral: f32,
    pub respawn_mod_hostile: f32,
    pub respawn_mod_threshold: u32,
    pub respawn_mod_max: u32,
    pub respawn_mod_for_player_bots: bool,
    pub respawn_mod_for_instances: bool,

    pub random_bot_login_with_player: bool,
    pub async_bot_login: bool,
    pub preload_holders: bool,
    pub free_room_for_non_spare_bots: u32,
    pub login_bots_near_player_range: u32,
    pub default_login_criteria: Vec<String>,
    pub login_criteria: Vec<Vec<String>>,

    // ── jump tuning ──────────────────────────────────────────────────
    pub jump_in_bg: bool,
    pub jump_with_player: bool,
    pub jump_follow: bool,
    pub jump_chase: bool,
    pub use_knockback: bool,
    pub jump_no_combat_chance: f32,
    pub jump_melee_in_combat_chance: f32,
    pub jump_random_chance: f32,
    pub jump_in_place_chance: f32,
    pub jump_backward_chance: f32,
    pub jump_height_limit: f32,
    pub jump_v_speed: f32,
    pub jump_h_speed: f32,

    // ── logging ──────────────────────────────────────────────────────
    pub allowed_log_files: Vec<String>,
    pub debug_filter: Vec<String>,

    pub bot_cheat_mask: u32,
    pub rnd_bot_cheat_mask: u32,

    pub world_buffs: Vec<WorldBuff>,

    // ── standalone server-side AuctionHouseBot ───────────────────────
    pub ahbot: AhbotConfig,

    pub command_server_port: i32,
    pub perf_mon_enabled: bool,
    pub explicit_db_store_save: bool,

    // ── LLM ─────────────────────────────────────────────────────────
    pub llm_api_endpoint: String,
    pub llm_api_key: String,
    pub llm_api_json: String,
    pub llm_pre_prompt: String,
    pub llm_pre_rpg_prompt: String,
    pub llm_prompt: String,
    pub llm_post_prompt: String,
    pub llm_response_start_pattern: String,
    pub llm_response_end_pattern: String,
    pub llm_response_delete_pattern: String,
    pub llm_response_split_pattern: String,
    pub llm_enabled: u32,
    pub llm_context_length: u32,
    pub llm_bot_to_bot_chat_chance: u32,
    pub llm_generation_timeout: u32,
    pub llm_max_simultanious_generations: u32,
    pub llm_rpg_ai_chat_chance: u32,
    pub llm_global_context: bool,
    pub llm_end_point_url: ParsedLlmUrl,

    // ── Eat/drink tuning ─────────────────────────────────────────────
    pub eat_drink_min_distance: u32,
    pub eat_drink_max_distance: u32,

    // ── Rust-side convenience mirrors ────────────────────────────────
    /// Alias of `react_delay` in ms (kept for the hot path that reads
    /// `cfg.react_delay_ms`).
    pub react_delay_ms: u32,
    /// Alias of `max_wait_for_move` in ms.
    pub max_wait_for_move_ms: u32,
    /// How often to refresh the attacker scan (ms). Tracks
    /// `react_delay_ms * 5` matching the `PlayerBots` cadence unless overridden.
    pub attacker_refresh_ms: u64,
    /// How often to refresh the nearby scan (ms).
    pub nearby_refresh_ms: u64,
    /// All-nearby-unit scan distance (yards); mirrors `sight_distance`.
    pub nearby_scan_range: f32,
    /// HP% threshold for bots to eat (fraction 0.0–1.0).
    pub eat_hp_threshold: f32,
    /// Mana% threshold for bots to drink (fraction 0.0–1.0).
    pub drink_mana_threshold: f32,
    /// Rust-side debug flag (derived from `!debug_filter.is_empty()`).
    pub debug: bool,

    // ── dungeon coordination (`[playerbots.dungeon]`, no upstream mirror) ──
    /// The dungeon coordinator's trash tactics, as authored.
    pub dungeon: super::toml::Dungeon,

    // ── population around humans (`[playerbots.population]`, no upstream mirror) ──
    /// The population model (design D19-D22), as authored.
    pub population: super::toml::Population,

    // ── wild life (`[playerbots.wild]`, no upstream mirror) ──
    /// Free bots' wild life (design D23), as authored.
    pub wild: super::toml::Wild,

    // ── town life around humans (`[playerbots.town_life]`, no upstream mirror) ──
    /// Town errands, idle social, leaving and channel chatter (design D24), as authored.
    pub town_life: super::toml::TownLife,

    // ── getting a group (`[playerbots.get_a_group]`, no upstream mirror) ──
    /// Meeting-stone meet-up, the summon and on-demand logins (design D26), as authored.
    pub get_a_group: super::toml::GetAGroup,
}

impl Default for BotConfig {
    fn default() -> Self {
        BotConfigToml::default().into_flat()
    }
}
