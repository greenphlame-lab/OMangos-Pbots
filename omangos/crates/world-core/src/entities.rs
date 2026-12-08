//! In-world entities. For M3's enter-world slice this is the [`Player`]: a character loaded into a
//! live, in-memory entity with the fields the create-object block and movement need.
//!
//! upstream: classic/src/game/Entities/Player.cpp (`Player::LoadFromDB`, the create-block fields)

use std::collections::HashMap;

use db::PgPool;
#[cfg(any(test, feature = "testkit"))]
use shared::HighGuid;
use shared::ObjectGuid;

mod areatrigger_db;
/// The race / class / gender byte tables, as the reference numbers them.
pub mod identity;
pub use areatrigger_db::{
    AreaTriggerTeleport, go_back_triggers, load_areatrigger_teleports, map_entrance_trigger,
    map_entrance_triggers,
};

mod item;
pub(crate) use item::NEW_INSTANCE_WINDOW_SECS;
pub use item::{
    ActionButton, FRESH_INSTANCE, GearBonus, ItemInstanceData, ItemTemplate,
    NEW_INSTANCE_LIMIT_PER_HOUR, OwnedItem, SkillRank, TempEnchant, build_owned_item,
    fold_item_stats, make_new_item, make_new_item_with_property,
};

mod buyback_carry;
pub use buyback_carry::{CarriedBuyback, CarriedBuybackSlot};

mod world_load;
pub use world_load::{
    CreatureSpawnTemplate, EscortWaypoint, Waypoint, load_creatures, load_escort_waypoints,
    load_event_creature_variants, load_formation_paths, load_movement_templates,
    load_waypoint_path_escorts, load_waypoints, waypoint_orientation,
};

mod player;
pub use player::{
    CharacterStats, LoginSkillTraining, add_at_login_flag, add_at_login_flag_for_all,
    clear_at_login_flag, delete_all_quests, delete_aura, delete_quest, delete_skill, delete_spell,
    level_up_data, load, load_active_gameobject_entries, load_bg_entry_point, load_cooldowns,
    load_custom_anim_gameobject_entries, load_entered_instances, load_gameobjects,
    load_stored_auras, load_trap_trigger_on, normalize_loaded_skills, persist_login_skill_training,
    reward_quest, reward_repeatable_quest, save_action_bar, save_ammo_id, save_aura,
    save_aura_remaining, save_bank_bag_slots, save_bg_entry_point, save_cinematic_shown,
    save_cooldowns, save_death_expire, save_death_state, save_drunk, save_entered_instances,
    save_explored_zones, save_home, save_money, save_offline_position, save_played, save_position,
    save_progress, save_quest, save_reputation, save_reputation_flags, save_rest, save_skill,
    save_spell, save_stats, save_talent_reset, save_taxi_path, save_taximask, save_watched_faction,
    set_spell_active, stats_snapshot_wanted, train_login_spells, train_spells_by_loaded_skills,
};
pub(crate) use player::{
    book_rank_replaced_by, book_rank_superseding, prev_rank_owned_by_an_unknown_talent,
};

mod misc_db;
pub use misc_db::{
    account_for_character, character_is_bot, find_character_by_name, find_character_name_by_guid,
    guild_member_data, load_tutorials, new_unplaced_instance, save_action, save_tutorials,
    set_account_mute, template_display_id,
};

pub mod deleted_characters;

// The startup `Spawns.ZoneArea` pass over the static spawn tables. `pub`, not re-exported through
// this module's flat surface: the world server binary calls `regenerate_zone_and_area_ids` once
// during boot, before the maps spawn, and nothing inside world-core ever does.
pub mod spawn_zone;

mod creature_load;
pub(crate) use creature_load::{
    DEFAULT_DETECTION_RANGE, DEFAULT_SPEED_RUN, DEFAULT_SPEED_WALK, INHABIT_AIR, INHABIT_GROUND,
    INHABIT_WATER, load_creature_addons, load_creature_call_for_help, load_creature_corpse_delays,
    load_creature_detection, load_creature_equipment, load_creature_inhabit_types,
    load_creature_no_call_assist, load_creature_school_immunity, load_creature_speeds,
    load_interaction_pause_timers,
};
pub use creature_load::{
    EquipmentSlotUpdate, load_template_addon, resolve_default_equipment, resolve_equipment_slots,
};

mod item_db;
pub use item_db::{
    ItemLootRow, attach_mail_item, delete_item, delete_item_instance, delete_item_loot,
    insert_mail_item, insert_new_item, items_in_set, load_item_loot, load_spell_charges,
    mail_attachment_entry, move_placements, place_item, remove_item_placement, save_durability,
    save_item_duration, save_item_loot, save_perm_enchant, save_random_property,
    save_spell_charges, save_stack_count, save_temp_enchant, set_item_dyn_flags, transfer_item,
    unwrap_item_db, wrap_item_db,
};

mod spawn_db;
pub use spawn_db::{
    SpawnLocation, delete_creature_spawn, delete_gameobject_spawn, insert_creature_spawn,
    insert_gameobject_spawn, next_spawn_after, update_gameobject_spawn,
};

mod corpse_db;
pub use corpse_db::{
    CORPSE_RESURRECTABLE_LIFETIME_SECS, StoredCorpse, corpse_is_stale, decode_corpse_equipment,
    delete_corpse, encode_corpse_equipment, load_corpses_for_map, load_stale_corpses, save_corpse,
};

mod graveyard_db;
pub use graveyard_db::{
    add_graveyard_link, closest_entrance_graveyard, closest_graveyard_link, default_graveyard,
    instance_graveyard_links, nearest_among_graveyards, nearest_graveyard,
};

mod creature_stats;
pub(crate) use creature_stats::load_class_level_stats;
use creature_stats::{
    ClassLevelStatStore, melee_damage_school, resolve_creature_scale, resolve_creature_stats,
    resolve_creature_vitals, select_creature_level, static_flags_array,
};
pub use creature_stats::{
    ConditionalSpawn, ConditionalSpawnStore, CreatureModelInfo, PetLevelStats, PetLevelStatsStore,
    SummonContext, SummonScaling, apply_pet_scaling, choose_display_id, fetch_creature_model_info,
    fetch_rolled_display_id, load_creature_conditional_spawns, load_creature_model_infos,
    load_pet_template, load_summon_gameobject, load_summon_template, paired_model,
    resolve_creature_model,
};

mod honor;
pub use honor::{
    HonorHistory, HonorStandingRow, apply_honor_maintenance, delete_honor_cp,
    finish_honor_maintenance, load_honor_history, load_honor_maintenance_day, load_honor_standings,
    load_today_victim_kills, load_week_contributions, log_honor_cp, oldest_honor_log_day,
    save_honor, set_honor_week,
};

mod instance_db;
pub use instance_db::{
    INSTANCE_RESET_HOUR, InstanceBind, InstanceTemplate, NORMAL_INSTANCE_RESET_TIME,
    RESPAWN_RESET_GRACE, RaidBind, adopt_leader_binds_into_group, bind_character_to_instance,
    bind_group_to_instance, character_bind_for_map, clear_raid_binds_except_map,
    clear_temporary_bind, create_dungeon_instance, delete_instance, delete_instances_for_map,
    find_expired_instances, forget_raid_reset_time, group_bind_for_map, load_creature_respawns,
    load_encounters_mask, load_group_bind_census, load_instance_data, load_instance_templates,
    load_map_mount_allowed, load_max_instance_id, load_permanent_raid_binds, load_raid_reset_times,
    next_raid_reset, perm_bind_character_to_instance, purge_orphan_respawns,
    reschedule_normal_dungeon_reset, rescue_reset_times_from_respawns,
    reset_instances_on_group_disband, resolve_ghost_entrance_heights, save_creature_respawn,
    save_encounters_mask, save_instance_data, save_raid_reset_time, unbind_character_from_map,
};

/// A character's customizable appearance (the packed `playerBytes`/`playerBytes2` of the reference).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Appearance {
    /// Skin colour.
    pub skin: u8,
    /// Face.
    pub face: u8,
    /// Hair style.
    pub hair_style: u8,
    /// Hair colour.
    pub hair_color: u8,
    /// Facial hair (beard/markings).
    pub facial_hair: u8,
}

/// A world position with facing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    /// Map id.
    pub map: u32,
    /// Zone (area) id.
    pub zone: u32,
    /// X coordinate.
    pub x: f32,
    /// Y coordinate.
    pub y: f32,
    /// Z coordinate.
    pub z: f32,
    /// Facing, in radians.
    pub orientation: f32,
}

/// A player's primary attributes at their current level (from `player_levelstats`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    /// Strength.
    pub strength: u32,
    /// Agility.
    pub agility: u32,
    /// Stamina.
    pub stamina: u32,
    /// Intellect.
    pub intellect: u32,
    /// Spirit.
    pub spirit: u32,
}

/// A player loaded into the world: their identity, appearance, position, and current vitals/stats.
///
/// This is the live entity a map owns once the player enters the world. Vitals are full on load
/// (a freshly logged-in character is at full health/power for its level).
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "a flat record of independent character/session flags, not a state machine"
)]
pub struct Player {
    /// The player's object guid (high part [`HighGuid::Player`]).
    pub guid: ObjectGuid,
    /// A server-side playerbot (`playerbots`), as opposed to a real client. Set by the bot login
    /// path; the map task uses it to register the player with its in-map [`crate::bot_host::BotHost`].
    pub is_bot: bool,
    /// A server-side bot playing a player's own character (always-online), not a random bot. Set by
    /// the bot login path from the account's kind. Its owner decides its talents, so the bot never
    /// spends or resets them.
    pub owned_character: bool,
    /// The bot's AI state while this `Player` is in flight between two maps (a far teleport): the
    /// map it left puts it in, the map it enters takes it out. Empty otherwise, and on every clone
    /// (see [`crate::bot_host::BotAiSlot`]).
    pub bot_ai: crate::bot_host::BotAiSlot,
    /// Character name.
    pub name: String,
    /// Race id.
    pub race: u8,
    /// Class id.
    pub class: u8,
    /// Gender (0 male, 1 female).
    pub gender: u8,
    /// Customizable appearance.
    pub appearance: Appearance,
    /// Level.
    pub level: u8,
    /// Current position.
    pub position: Position,
    /// Current health (full on load).
    pub health: u32,
    /// Maximum health at this level (`player_classlevelstats.basehp` + the stamina bonus).
    pub max_health: u32,
    /// The raw class/level base health (`player_classlevelstats.basehp`), before any stamina bonus,
    /// so the max can be re-derived as gear/aura stamina changes. upstream: `GetCreateHealth`.
    pub base_health: u32,
    /// Current primary power (mana; full on load). Rage/energy classes carry `0` base mana here.
    pub power: u32,
    /// Maximum primary power at this level (`player_classlevelstats.basemana` + the intellect bonus).
    pub max_power: u32,
    /// The live value of the two pools this player owns but does not spend from — `[rage, energy]`.
    ///
    /// `GetCreatePowers` gives EVERY player a rage and an energy ceiling whatever their class (its
    /// switch arms test `IsPlayer()` and nothing else), and `Player::InitStatsForLevel` writes all
    /// five power slots, so a mage genuinely holds a rage value upstream: a clicked Barbaric Belt
    /// credits it, and a druid shifting into bear form spends it. The class's own pool lives in
    /// `power`/`max_power` and is never mirrored here.
    ///
    /// This replaces a single-slot `form_power: Option<u32>` that approximated the shapeshift pool
    /// alone — and was written in two places and read in none, so it never worked.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetCreatePowers` (:9704, :9706) +
    /// `Unit::SetPowerType` (:6184-6218).
    pub off_power: [u32; 2],
    /// The raw class/level base mana (`player_classlevelstats.basemana`), before the intellect bonus
    /// (mana classes only). upstream: `GetCreatePowers(POWER_MANA)`.
    pub base_mana: u32,
    /// Primary attributes at this level.
    pub stats: Stats,
    /// In-world player flags (ghost, hidden helm/cloak, …).
    pub player_flags: u32,
    /// `UNIT_FIELD_FLAGS` — the unit-flags word (always carries `UNIT_FLAG_PLAYER_CONTROLLED`;
    /// gains/loses `UNIT_FLAG_IN_COMBAT` and other runtime bits). Mirrors the creature field so the
    /// combat/immune/feign state can be toggled and replicated to the player's own client.
    pub unit_flags: u32,
    /// Open-world PvP flag state machine (`UNIT_FLAG_PVP` + the contested flag + their drop timers).
    pub pvp: PvpInfo,
    /// `at_login` action bitmask (first login, pending rename, deserter, …). See
    /// [`AT_LOGIN_ADD_BG_DESERTER`].
    pub at_login_flags: u32,
    /// Experience points into the current level.
    pub xp: u32,
    /// Experience required to reach the next level (`player_xp_for_level`).
    pub next_level_xp: u32,
    /// Carried money in copper.
    pub money: u32,
    /// The last talent-reset cost paid in copper (`0` = never reset); drives the escalating cost
    /// curve. upstream: `Player::m_resetTalentsCost`.
    pub reset_talents_cost: u32,
    /// The unix second of the last talent reset (`0` = never); the cost decays from here.
    /// upstream: `Player::m_resetTalentsTime`.
    pub reset_talents_time: i64,
    /// Whether the last death was at another player's hands, which selects between
    /// `Death.CorpseReclaimDelay.PvP` and `.PvE` when the reclaim delay is computed. Session state,
    /// like upstream's `PLAYER_EXTRA_PVP_DEATH` bit — not persisted, so a relog reads as PvE.
    /// upstream: `Player::SetDeathPvP` / the `PLAYER_EXTRA_PVP_DEATH` read in
    /// `Player::UpdateCorpseReclaimDelay`.
    pub pvp_death: bool,
    /// Whether the race intro cinematic has already played (it plays once, on first login).
    /// upstream: `Player::m_cinematic`.
    pub cinematic_shown: bool,
    /// The guild this character belongs to (`PLAYER_GUILDID`), or `0` when guildless. Transient —
    /// set from the world's guild registry at login, not stored on the character row.
    pub guild_id: u32,
    /// The character's rank within its guild (`PLAYER_GUILDRANK`); `0` is the guild master.
    pub guild_rank: u32,
    /// The owning account id, for the guild's distinct-account count. upstream: the account a
    /// `MemberSlot` records.
    pub account_id: u32,
    /// Characters this player ignores (guids), loaded at login. Used map-side to refuse a duel
    /// from an ignored challenger. upstream: `PlayerSocial::HasIgnore`.
    pub ignores: Vec<ObjectGuid>,
    /// The home-bind location (hearthstone destination); the race/class start until innkeepers
    /// can rebind it.
    pub home: Position,
    /// Stand state (`UNIT_FIELD_BYTES_1` byte 0): 0 standing, 1 sitting. Transient — everyone
    /// logs in standing, like the reference.
    pub stand_state: u8,
    /// Sheath state (`UNIT_FIELD_BYTES_2` byte 0): 0 stowed, 1 melee drawn, 2 ranged drawn.
    /// Transient, like the stand state.
    pub sheath_state: u8,
    /// Shapeshift form (`UNIT_FIELD_BYTES_1` byte 2); Stealth is form 30. Transient — the
    /// persisted aura restores it at login.
    pub shapeshift_form: u8,
    /// Visibility flags (`UNIT_FIELD_BYTES_1` byte 3); stealth sets the creep bit. Transient.
    pub vis_flags: u8,
    /// The 64-word explored-areas bitmask (`PLAYER_EXPLORED_ZONES`), indexed by
    /// `AreaTable.dbc` `area_bit`. Boxed: creatures share the `Entity` layout and should not
    /// carry the mask's 256 bytes inline.
    pub explored_zones: Box<[u32; 64]>,
    /// Accumulated rested XP pool (the client doubles the drawn amount on display).
    pub rest_bonus: f32,
    /// Why the player is resting: 0 not resting, 1 tavern, 2 capital city.
    pub rest_source: u8,
    /// The tavern area trigger keeping the rest state (`rest_source` 1).
    pub rest_trigger: u32,
    /// The **subzone** (`AreaTable.dbc` leaf id) this player was last seen standing in — the
    /// tracking half of upstream's area-change event. [`Position::zone`] is the *zone*; a zone
    /// holds many areas, and crossing between two of them re-runs the area-dependent `spell_area`
    /// walks and the free-for-all-PvP flag without ever changing the zone.
    ///
    /// `0` is "no area known yet", which is why the very first check after login always fires:
    /// upstream starts `m_areaUpdateId` at 0 for the same reason. Derived from position, never
    /// persisted.
    ///
    /// upstream: classic/src/game/Entities/Player.h `Player::m_areaUpdateId` (:2538)
    pub area_update_id: u32,
    /// The rested-state byte shown on the XP bar (`PLAYER_BYTES_2` byte 3) — flips to
    /// [`REST_STATE_RESTED`] past 10 pool points and back to [`REST_STATE_NORMAL`] at 1
    /// (upstream `Player::SetRestBonus`'s hysteresis). Derived, never persisted.
    pub rest_state: u8,
    /// Purchased bank bag slots, 0–6 (`PLAYER_BYTES_2` byte 2; priced by
    /// `BankBagSlotPrices.dbc`).
    pub bank_bag_slots: u8,
    /// The multiple-action-bar toggle byte (`PLAYER_FIELD_BYTES` byte 2), set by
    /// `CMSG_SET_ACTIONBAR_TOGGLES` and persisted so the bar layout survives a relog. upstream:
    /// `Player::SetByteValue(PLAYER_FIELD_BYTES, 2, …)`.
    pub action_bar: u8,
    /// PvP honor accumulation (CP/rank). In-memory for now; persistence + the dated kill log are a
    /// later increment. upstream: the `Player` honor members.
    pub honor: crate::honor::HonorState,
    /// Today's kills of each enemy player, for the honor repeat-kill falloff. Carried across map
    /// transfers and seeded from the dated honor log at login. upstream: `m_honorCP` via
    /// `CalculateTotalKills`.
    pub honor_victim_kills: crate::honor::TodayVictimKills,
    /// Earned reputation per faction id (relative to the `Faction.dbc` base).
    pub reputations: HashMap<u32, i32>,
    /// Live faction-state flags (`FACTION_FLAG_*`) for factions the player has toggled (At-War /
    /// Inactive); absent = the DBC default state. upstream: `FactionState::Flags`.
    pub reputation_flags: HashMap<u32, u8>,
    /// Forced faction reactions from active disguise-style auras (`SPELL_AURA_FORCE_REACTION`):
    /// while held, the keyed `Faction.dbc` id treats the player as the given reputation rank,
    /// overriding real standing. Rebuilt from active auras, never persisted.
    /// upstream: `ReputationMgr::m_forcedReactions`.
    pub forced_reactions: HashMap<u32, u8>,
    /// The session's GM tier (`realm.account.security_level`); session state, never persisted
    /// with the character and never writable in-game. upstream: `WorldSession::GetSecurity`.
    pub gm_level: u8,
    /// The game client build this session connected with (e.g. `5875` for 1.12.1), captured from
    /// `CMSG_AUTH_SESSION` at auth and set on the player at login. Session state, never persisted —
    /// recorded on the data a map task attributes to the session (a `/bug` report's client build).
    /// upstream: `WorldSession::GetClientBuild` (the auth `build`).
    pub client_build: u32,
    /// The client locale this session connected with, read from `realm.account.locale` at auth and
    /// set on the player at login. Session state, never persisted with the character (a second
    /// client on the same account in another language must see that language).
    ///
    /// This is what every **database** string built for this player is selected with: the script
    /// gossip option rows, and the gossip page text. It is deliberately not consulted for DBC
    /// strings, which are a separate axis upstream (`GetSessionDbcLocale`).
    ///
    /// upstream: `WorldSession::GetSessionDbLocaleIndex` (`m_sessionDbLocaleIndex`).
    pub locale: crate::locales::Locale,
    /// The locale every **DBC** string shown to this player is read in — a different axis from
    /// [`Self::locale`], and not simply the account's locale.
    ///
    /// The account asks for a language; the extracted DBC data may not have it. This field is the
    /// answer after that filter: `GetAvailableDbcLocale(account locale)`, resolved once at auth
    /// against the locales the data actually carries, so a slot read can never land on an empty
    /// string. Session state, never persisted, set on the player at login beside [`Self::locale`].
    ///
    /// upstream: `WorldSession::GetSessionDbcLocale` (`m_sessionDbcLocale`), seeded in the
    /// `WorldSession` constructor as `sWorld.GetAvailableDbcLocale(locale)`
    /// (classic/src/game/Server/WorldSession.cpp:106).
    pub dbc_locale: crate::locales::Locale,
    /// A GM `.modify speed` run-speed multiplier; session state, reset at login. Kept and applied
    /// on every speed recompute, where upstream's one-shot `UpdateSpeed` ratio is lost at the next
    /// aura-driven recompute — see `UPSTREAM_BUGS.md` (A GM speed change is lost at the next speed
    /// recompute).
    pub gm_speed: f32,
    /// The GM walk / swim / backpedal multipliers `.modify aspeed`, `.modify swim` and
    /// `.modify bwalk` set (the run one is [`gm_speed`](Self::gm_speed)); session state, reset at
    /// login. upstream: the `ratio` argument of `Unit::UpdateSpeed` those commands pass.
    pub gm_speeds: GmSpeeds,
    /// Whether this session shows the `<GM>` chat badge on its lines. Session state seeded at
    /// login from `GM.Chat` and flipped by `.gm chat on|off` — deliberately NOT derived from
    /// [`Self::gm_level`], because a GM must be able to speak untagged. upstream: the
    /// `PLAYER_EXTRA_GM_CHAT` bit of `Player::m_ExtraFlags` (`Player::SetGMChat`/`isGMChat`).
    pub gm_chat: bool,
    /// The `.go next` iteration cursor: `(last db guid, is_gameobject)`. Session state (never
    /// persisted), rides the cross-map transfer so `.go next` keeps walking the global spawn
    /// list across continents. upstream: `Player::m_lastData` (`Get/SetLastData`).
    pub go_next_cursor: Option<(u32, bool)>,
    /// Standing on a big transport: `(entry, deck-local offset x/y/z/orientation)`.
    /// Session state riding the cross-map transfer so the destination map keeps carrying
    /// the passenger; never persisted.
    pub aboard: Option<(u32, f32, f32, f32, f32)>,
    /// Standing on an elevator (a `GAMEOBJECT_TYPE_TRANSPORT`): `(elevator guid, platform-local
    /// offset x/y/z/orientation)` — the other kind of `Unit::GetTransport()`, which the create
    /// block names and `character.aboard_transport` persists by the elevator's spawn counter. A
    /// guid loaded from the database carries no entry until the map resolves the spawn.
    /// upstream: `Player::m_movementInfo`'s `t_guid` / `t_pos` for a `GenericTransport` elevator.
    pub elevator: Option<(ObjectGuid, f32, f32, f32, f32)>,
    /// Which map *copy* the player is on, riding the cross-map transfer (never persisted):
    /// `None` / `Some(0)` = the continent/world map, `Some(n)` = a private instance copy, and
    /// [`FRESH_INSTANCE`] requests a freshly-allocated instance (the registry resolves it at
    /// login). upstream: the `instanceId` half of `WorldLocation` / `Player::GetInstanceId`.
    pub instance_id: Option<u32>,
    /// Where a far teleport took the player from — the spot and the map copy — riding the transfer
    /// so the destination can send them back if it refuses them on arrival. Never persisted.
    /// upstream: `HandleMoveWorldportAckOpcode`'s `old_loc` (the player's location before the
    /// relocation to `GetTeleportDest()`).
    pub transfer_origin: Option<(Position, u32)>,
    /// The destination's lock ladder refused this arrival: the map the player lands on sends them
    /// back to [`transfer_origin`](Self::transfer_origin) at once. Never persisted.
    /// upstream: `HandleMoveWorldportAckOpcode`'s `returnHomeFunc`.
    pub arrival_refused: bool,
    /// Unix second this character last logged out (`0` for one that never has). Read at login to
    /// size the offline window — how far rest and drunkenness moved, and whether a character who
    /// logged out inside an instance has been away long enough to be pushed back to its entrance.
    /// Written by the save path, never mutated in-world. upstream: `characters.logout_time`, read
    /// as `time_diff` in `Player::LoadFromDB`.
    pub logout_time: i64,
    /// Where the player stood when they were ported into the battleground, riding the cross-map
    /// transfer like [`aboard`](Self::aboard)/[`instance_id`](Self::instance_id) so the BG map can
    /// teleport them *back* there on leave (rather than to the home bind). `None` outside a BG.
    /// upstream: `Player::m_bgData.joinPos` (set by `SetBattleGroundEntryPoint`, read by
    /// `TeleportToBGEntryPoint`).
    pub bg_entry_point: Option<Position>,
    /// Transient battleground status metadata carried through the entry far teleport.
    pub bg_queue_slot: u32,
    /// The low client-visible battleground instance id.
    pub bg_client_instance_id: u32,
    /// The running battleground's creation time (`GetStartTime` origin).
    pub bg_formed_at: Option<std::time::Instant>,
    /// Recently *created* non-raid-dungeon instances, keyed by resolved instance id → the absolute
    /// unix second the entry expires (creation time + one hour). Feeds the new-instance-per-hour
    /// throttle; loaded per account at login and saved on leave. upstream:
    /// `Player::m_enteredInstances` + `account_instances_entered`.
    pub entered_instances: HashMap<u32, i64>,
    /// The soft-dungeon copies this character currently holds, keyed by **map id**. The bindings
    /// themselves live in the world registry (a soft dungeon has no `instance` row to look up), so
    /// the registry mirrors this character's slice of them onto the map-side player: seeded on every
    /// login/map transfer, and stripped again when a copy's binding is dropped (its map task
    /// unloading, or `CMSG_RESET_INSTANCES`). It exists so the area-trigger entrance gate — a
    /// synchronous map-task handler — can answer "which copy of the map I am about to enter do I
    /// already hold?" the way upstream's gate does, by a plain member read.
    /// upstream: `Player::m_boundInstances`, read at the gate via
    /// `GetBoundInstanceSaveForSelfOrGroup(at->target_mapId)`.
    pub bound_soft_instances: HashMap<u32, u32>,
    /// Whether the player is still *eligible* to stand where they are standing. `true` everywhere
    /// except inside a dungeon copy the player has lost their claim on — they left (or were kicked
    /// from) the party whose bind held it, and hold no permanent lock of their own. Cleared by the
    /// world registry when group membership moves, restored on every map entry (both of upstream's
    /// arms — `DungeonMap::Add` sets it unconditionally, and the worldport ack sets it for a
    /// non-instance destination — agree on `true`).
    ///
    /// Rides the cross-map transfer with the rest of the struct, which is what makes the retraction
    /// below reachable: a player who flees the copy mid-countdown arrives with the timer still
    /// running and gets the "never mind" packet on their first tick at the destination.
    ///
    /// upstream: `Player::m_InstanceValid` (`Player.h:2118`), written by
    /// `Group::_homebindIfInstance` / `Group::AddMember` / `DungeonMap::Add` / `DungeonMap::Reset`.
    pub instance_valid: bool,
    /// Milliseconds left before an ineligible player is thrown to their home bind; `0` means no
    /// countdown is running. Armed at [`wire::server::homebind::HOMEBIND_EVICTION_MS`] the first tick
    /// [`instance_valid`](Self::instance_valid) is found false, decremented every tick after, and
    /// zeroed when the countdown is retracted. Transient, never persisted — a relog re-derives
    /// eligibility from the binds.
    /// upstream: `Player::m_HomebindTimer` (`Player.h:2117`).
    pub homebind_timer_ms: u32,
    /// Where this character's corpse lies (`map, x, y, z`), while dead — regenerated as a
    /// corpse object when the ghost's map loads. upstream: the corpse table row.
    pub corpse: Option<(u32, f32, f32, f32)>,
    /// Discovered flight nodes (256 bits; node id − 1 = bit index). All-zero = fresh —
    /// the map seeds the race's starting mask at enter. Boxed like `explored_zones` to
    /// keep the `Entity` variants close in size. upstream: `PlayerTaxi::m_taximask`.
    pub taximask: Box<[u32; 8]>,
    /// An interrupted taxi flight to resume at enter, as the raw `character.taxi_path` cell —
    /// `resumenode#pathid#pathid…`, the resume waypoint followed by the flight paths still to fly.
    /// Empty means no flight was in progress. Boxed — `Entity` variant size. Parsed with
    /// [`crate::taxi::load_flight`], which accepts that one format and nothing else.
    /// upstream: `characters.taxi_path` (`Taxi::Tracker::Save`).
    pub taxi_path: Box<str>,
    /// Unix second this session entered the world (buyback timestamps are login-relative). Stamped
    /// once per login and then carried across every far teleport, because the reference sets
    /// `m_logintime` in the `Player` constructor and `Player::TeleportTo` moves that same object.
    pub login_unix: i64,
    /// The vendor-buyback ring in transit between two maps: filled by the departing map's `leave`
    /// on a teleport (never on a logout) and drained by the destination map's `enter`. Empty
    /// otherwise. upstream: the buyback slots live on `Player`, so a far teleport carries them.
    pub carried_buyback: CarriedBuyback,
    /// Accumulated seconds played across all prior sessions (the `/played` total). upstream:
    /// `characters.totaltime`.
    pub total_played: u32,
    /// Accumulated seconds played at the current level across prior sessions (resets on ding).
    /// upstream: `characters.leveltime`.
    pub level_played: u32,
    /// Unix second the played-time counters were last folded forward (set to `login_unix` at the
    /// session's enter); transient, not persisted.
    pub last_played_update: i64,
    /// The pinned reputation bar (`PLAYER_FIELD_WATCHED_FACTION_INDEX`); `-1` = none. upstream:
    /// `characters.watchedFaction`.
    pub watched_faction: i32,
    /// The `item_template` entry of the ammo loaded in the ranged weapon (`PLAYER_AMMO_ID`, field
    /// 1223); `0` = none. Chosen by `CMSG_SET_AMMO` (and by equipping ammo into the ammo slot),
    /// it feeds the ranged paperdoll's ammo DPS and is spent one round per auto-shot. Loaded here
    /// so the map can seed its live selection at enter and the create block can tell the client
    /// which stack is loaded. upstream: `characters.ammoId` ↔ `Player::SetAmmo` /
    /// `Player::_ApplyAmmoBonuses`.
    pub ammo_id: u32,
    /// The escalating death-window end (unix second): repeated deaths within 5-minute steps push it
    /// out, raising the corpse-reclaim delay (30→60→120s). `0` = no recent death. upstream:
    /// `characters.death_expire_time` (`m_deathExpireTime`).
    pub death_expire_time: i64,
    /// Inebriation level (`m_drunk`): drinking alcohol raises it by 256 per point, the client renders
    /// the blur/slur from the low word of `PLAYER_BYTES_3`, and it sobers a level every 10s.
    /// upstream: `characters.drunk` / `m_drunk`.
    pub drunk: u16,
    /// Active quests (at most [`crate::quests::MAX_QUEST_LOG_SIZE`]), in log-slot order.
    pub quest_log: Vec<QuestSlot>,
    /// Auras persisted from the last session, reapplied on entering the world.
    pub stored_auras: Vec<StoredAura>,
    /// Spell/category cooldowns persisted from the last session, re-armed on entering the world.
    pub stored_cooldowns: Vec<StoredCooldown>,
    /// Transient: set when the player became permanently bound to a raid on this entry (inheriting a
    /// group's existing lock), so the map task sends `SMSG_INSTANCE_SAVE_CREATED` once on enter.
    /// upstream: the `SMSG_INSTANCE_SAVE_CREATED` on `InstanceMap::Add`'s perm-inherit branch.
    pub instance_save_pending: bool,
    /// Quests already turned in (prerequisites; cannot be retaken). Repeatable quests never enter
    /// this set — it is upstream's `GetQuestRewardStatus`, which answers `false` for them.
    pub completed_quests: std::collections::HashSet<u32>,
    /// Repeatable quests turned in at least once. They stay retakable, but the turn-in is still
    /// remembered: it satisfies a successor's `prevquestid` (Aurius' Reckoning after The Medallion
    /// of Faith, Talismans of Merit after Vanquish the Invaders!) and is persisted as a rewarded
    /// row at `QUEST_STATUS_NONE`.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp [`Player::RewardQuest`] — `m_rewarded = true`
    /// for a repeatable quest whose status goes back to `QUEST_STATUS_NONE`
    pub rewarded_repeatable_quests: std::collections::HashSet<u32>,
    /// The character's known spells (the spellbook) — every rank ever learned, including superseded
    /// lower ranks (which stay "known" for proficiency/trainer checks but are listed in
    /// [`disabled_spells`](Self::disabled_spells)).
    pub spells: Vec<u32>,
    /// The subset of [`spells`](Self::spells) that are superseded (a higher rank was learned): still
    /// known, but not sent in `SMSG_INITIAL_SPELLS` and persisted with `active = false`. upstream:
    /// the `PlayerSpell::active` flag.
    pub disabled_spells: Vec<u32>,
    /// Talent points spent = Σ over known talent-rank spells of (`rank_index` + 1). Maintained
    /// incrementally on learn/unlearn (see `learn_spell`/`unlearn_spell`) and reconstructed from the
    /// spellbook on login, so the talent-point budget is an O(1) read instead of a per-query sweep
    /// over every talent. Derived from [`spells`](Self::spells); not persisted directly. upstream:
    /// `Player::m_usedTalentCount`.
    pub used_talent_count: u32,
    /// The character's action-bar buttons.
    pub actions: Vec<ActionButton>,
    /// The character's known skills.
    pub skills: Vec<SkillRank>,
    /// The items the character owns (equipped and carried).
    pub items: Vec<OwnedItem>,
    /// Loot windows the player is bringing onto a map: what is still sitting inside container items
    /// ([`items`](Self::items)) their owner opened but never emptied. Drained by the map on entry
    /// into its live loot state and empty again from then on.
    ///
    /// Filled twice — read back from `item_loot` at **login**, and taken off the map at every
    /// **departure** so a cross-map teleport carries the windows the way upstream's live `Item`
    /// objects do (`carry_item_loot_windows`). Without the second one the window survived in the
    /// database but not in play: it came back only at the next login.
    ///
    /// upstream: `PLAYER_LOGIN_QUERY_LOADITEMLOOT` → `Item::LoadLootFromDB` for the login half;
    /// `Item::m_loot` riding along with `Player::TeleportTo` for the teleport half.
    pub restored_item_loot: Vec<crate::loot::PersistedItemLoot>,
    /// Transient survival state: the breath/fatigue/lava mirror timers and liquid flags. Reset on
    /// login (not persisted). upstream: `Player::m_mirrorTimers` + `m_environmentFlags`.
    pub environment: crate::environment::PlayerEnvironment,
    /// While mind-controlled, the charmer's faction-template id: the player fights for the charmer
    /// (hostile to its former allies) until the charm ends. `None` = the player's own race faction
    /// applies. Transient — set on charm, cleared on uncharm, never persisted. upstream: the
    /// `Unit::setFaction(charmer->GetFaction())` swap in `Unit::TakeCharmOf`.
    pub charm_faction: Option<u32>,
}

/// One quest in the player's log.
///
/// upstream: Player.h `QuestStatusData` (item counts are derived from the bags instead of stored).
#[derive(Debug, Clone, Copy)]
pub struct QuestSlot {
    /// Quest id.
    pub quest: u32,
    /// [`crate::quests::status`] value (incomplete/complete/failed).
    pub status: u8,
    /// Kill/use credit per objective slot.
    pub counts: [u8; 4],
    /// Whether the exploration trigger fired (exploration-objective quests).
    pub explored: bool,
    /// Unix-seconds failure deadline for timed quests (`0` = untimed).
    pub fail_at: i64,
}

/// A persisted aura, reapplied at login.
#[derive(Debug, Clone, Copy)]
pub struct StoredAura {
    /// The applying spell.
    pub spell: u32,
    /// The caster's raw guid.
    pub caster: u64,
    /// Rolled value per effect slot.
    pub rolled: [u32; 3],
    /// Milliseconds left when last saved, signed exactly as upstream's `remaintime` column is:
    /// **`-1` means permanent** (the holder has no countdown), `0` means the countdown had already
    /// run out, and a positive value is the time remaining. The two must stay distinguishable —
    /// reading `0` as "permanent" resurrects an expired buff as an undismissable one.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_SaveAuras` (`addInt32(GetAuraDuration())`)
    /// / `Player::_LoadAuras` (`int32 remaintime = fields[12].GetInt32()`).
    pub remaining_ms: i32,
    /// The holder's stack count, charges left and per-slot amounts, or `None` for a row saved
    /// before they were persisted (the reload then keeps the freshly rebuilt holder's values).
    /// upstream: `_LoadAuras`'s `stackcount` / `remaincharges` / `basepoints0..2`.
    pub loaded: Option<crate::auras::HolderState>,
    /// The effect slots the holder was built from; the reload builds only these. A row saved
    /// before the column existed reads [`ALL_EFFECTS`](crate::spells::ALL_EFFECTS).
    /// upstream: `_LoadAuras`'s `effIndexMask` (`if ((effIndexMask & (1 << i)) == 0) continue;`).
    pub effect_mask: u8,
}

/// One holder's row as the periodic save and the map-leave snapshot write it: which holder it is,
/// the time it has left, and its live state. upstream: one `character_aura` row of
/// `Player::_SaveAuras`.
#[derive(Debug, Clone, Copy)]
pub struct AuraSnapshot {
    /// The applying spell.
    pub spell: u32,
    /// The caster's raw guid — with `spell`, the row's key.
    pub caster: u64,
    /// Milliseconds left, [`StoredAura::PERMANENT`] for a holder with no deadline.
    pub remaining_ms: i32,
    /// Stacks, charges and the per-slot amounts.
    pub state: crate::auras::HolderState,
}

impl StoredAura {
    /// The [`remaining_ms`](Self::remaining_ms) value marking a holder with no countdown, i.e.
    /// upstream's `GetAuraDuration() == -1`. `Player::_LoadAuras` keys both its offline-decay skip
    /// (`remaintime != -1`) and `SetLoadedState`'s restored permanence off this exact sentinel.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadAuras` (:14821, :14831, :14851).
    pub const PERMANENT: i32 = -1;

    /// Whether this row restores a permanent holder (no expiry) rather than a countdown.
    /// upstream: `SpellAuraHolder::SetLoadedState`'s `-1` duration.
    #[must_use]
    pub fn is_permanent(&self) -> bool {
        self.remaining_ms < 0
    }
}

/// A persisted spell or category cooldown, re-armed at login. A spell row has `category == 0`; a
/// category row carries the category and the spell whose record opened it.
/// upstream: a `character_spell_cooldown` row.
#[derive(Debug, Clone, Copy)]
pub struct StoredCooldown {
    /// The spell on cooldown; on a category row, the spell that opened the category (`0` when
    /// unknown).
    pub spell: u32,
    /// The cooldown category (`0` for a per-spell cooldown).
    pub category: u32,
    /// The absolute unix second the cooldown ends.
    pub expire_unix: i64,
    /// The item whose use made the cooldown record (`0` for a plain spell cast). On a category row
    /// it is the owning spell's record's item.
    /// upstream: `character_spell_cooldown.ItemId` / `CooldownData::m_itemId`
    pub item: u32,
    /// On a spell row, the category the record was made under even when that category has no
    /// recovery of its own (`0` on a category row, whose `category` already is it).
    /// upstream: `character_spell_cooldown.Category` / `CooldownData::m_category`
    pub spell_category: u32,
}

/// A unit/object's reaction toward another, on the 0-hated…7-exalted scale the client uses.
/// Only the four ranks the relations predicates branch on are named; the finer reputation tiers
/// (honored/revered/exalted) all read as [`ReputationRank::Friendly`] for friend/enemy purposes,
/// which is the only distinction the targeting code makes. upstream: SharedDefines.h `ReputationRank`
/// (`REP_HOSTILE`/`REP_UNFRIENDLY`/`REP_NEUTRAL`/`REP_FRIENDLY`) as used by `Unit::IsEnemy`/`IsFriend`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReputationRank {
    /// `REP_HOSTILE` — actively hostile; the unit attacks on sight.
    Hostile,
    /// `REP_UNFRIENDLY` — disliked but not attacked unprovoked.
    Unfriendly,
    /// `REP_NEUTRAL` — neither friend nor foe.
    Neutral,
    /// `REP_FRIENDLY` (and every higher tier) — an ally.
    Friendly,
}

impl ReputationRank {
    /// Whether this rank counts the unit as an enemy: a reaction below
    /// [`ReputationRank::Unfriendly`] (i.e. hostile). upstream: `IsEnemy` (`reaction < REP_UNFRIENDLY`).
    #[must_use]
    pub const fn is_enemy(self) -> bool {
        matches!(self, Self::Hostile)
    }

    /// Whether this rank counts the unit as a friend: a reaction above
    /// [`ReputationRank::Neutral`]. upstream: `IsFriend` (`reaction > REP_NEUTRAL`).
    #[must_use]
    pub const fn is_friend(self) -> bool {
        matches!(self, Self::Friendly)
    }
}

/// `UNIT_FLAG_PLAYER_CONTROLLED` — set on every player ("must be set" per the reference).
/// upstream: Unit.h `UnitFlags`.
pub const UNIT_FLAG_PLAYER_CONTROLLED: u32 = 0x8;
/// `PLAYER_FLAGS_GROUP_LEADER` — set while the player leads a live group. upstream: Player.h
/// `PlayerFlags`.
pub const PLAYER_FLAGS_GROUP_LEADER: u32 = 0x1;
/// `PLAYER_FLAGS_AFK` — the player marked themselves away (`/afk`). upstream: Player.h `PlayerFlags`.
pub const PLAYER_FLAGS_AFK: u32 = 0x2;
/// `PLAYER_FLAGS_DND` — the player marked themselves do-not-disturb (`/dnd`). upstream: Player.h
/// `PlayerFlags`.
pub const PLAYER_FLAGS_DND: u32 = 0x4;
/// The per-move-type GM speed multipliers beside the run one ([`Player::gm_speed`]): what
/// `.modify aspeed` (walk + swim, with run), `.modify swim` and `.modify bwalk` impose.
/// upstream: classic/src/game/Chat/Level1.cpp `HandleModifyASpeedCommand` /
/// `HandleModifySwimCommand` / `HandleModifyBWalkCommand` → `Unit::UpdateSpeed(…, ratio)`
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GmSpeeds {
    /// `MOVE_WALK`'s multiplier.
    pub walk: f32,
    /// `MOVE_SWIM`'s multiplier.
    pub swim: f32,
    /// `MOVE_RUN_BACK`'s multiplier.
    pub run_back: f32,
}

impl Default for GmSpeeds {
    fn default() -> Self {
        Self {
            walk: 1.0,
            swim: 1.0,
            run_back: 1.0,
        }
    }
}

/// `PLAYER_FLAGS_GHOST`. upstream: Player.h `PlayerFlags`.
pub const PLAYER_FLAGS_GHOST: u32 = 0x10;
/// `PLAYER_FLAGS_RESTING` — the Zzz icon while in a tavern or capital. upstream: Player.h.
pub const PLAYER_FLAGS_RESTING: u32 = 0x20;
/// `PLAYER_FLAGS_HIDE_HELM` — the player hid their head slot (toggled by `CMSG_TOGGLE_HELM`);
/// onlookers render the character without a helm. upstream: Player.h `PlayerFlags`.
pub const PLAYER_FLAGS_HIDE_HELM: u32 = 0x0000_0400;
/// `PLAYER_FLAGS_HIDE_CLOAK` — the player hid their back slot (toggled by `CMSG_TOGGLE_CLOAK`).
/// upstream: Player.h `PlayerFlags`.
pub const PLAYER_FLAGS_HIDE_CLOAK: u32 = 0x0000_0800;
/// `UNIT_FLAG_PVP` (`UNIT_FIELD_FLAGS`) — the red "PvP" name plate. upstream: Unit.h.
pub const UNIT_FLAG_PVP: u32 = 0x0000_1000;
/// `PLAYER_FLAGS_CONTESTED_PVP` — flagged toward enemy guards for 30 s. upstream: Player.h.
pub const PLAYER_FLAGS_CONTESTED_PVP: u32 = 0x0000_0100;
/// `PLAYER_FLAGS_FFA_PVP` — free-for-all PvP, set while standing in an arena area (Gurubashi);
/// any two FFA players may attack each other regardless of faction. upstream: Player.h.
pub const PLAYER_FLAGS_FFA_PVP: u32 = 0x0000_0080;
/// `PLAYER_FLAGS_PVP_DESIRED` — the player opted into PvP (`.pvp on` / toggle); freezes the
/// 5-minute drop timer. upstream: Player.h.
pub const PLAYER_FLAGS_PVP_DESIRED: u32 = 0x0000_0200;
/// Session-scoped `PLAYER_FLAGS` bits that must never survive logout or load across sessions:
/// AFK, DND, live group-leader badge, and ephemeral arena/contested PvP bits. Carrying `AFK`
/// across login leaves the 1.12 client's `g_isAFK` set at world entry.
///
/// upstream: classic/src/game/Entities/Player.cpp (`Player::LoadFromDB` / `Player::SaveToDB`).
pub const PLAYER_FLAGS_TRANSIENT: u32 = PLAYER_FLAGS_GROUP_LEADER
    | PLAYER_FLAGS_AFK
    | PLAYER_FLAGS_DND
    | PLAYER_FLAGS_FFA_PVP
    | PLAYER_FLAGS_CONTESTED_PVP;

/// Clears session-scoped [`PLAYER_FLAGS_TRANSIENT`] bits, keeping persistent state (`GHOST`,
/// `RESTING`, `HIDE_HELM`, `HIDE_CLOAK`, `PVP_DESIRED`, `GM`, …).
#[must_use]
pub const fn persistent_player_flags(flags: u32) -> u32 {
    flags & !PLAYER_FLAGS_TRANSIENT
}
/// `AT_LOGIN_ADD_BG_DESERTER` — the `at_login` bit a battleground sets on a character who was still
/// on its roster when their five offline minutes ran out. It is read at their NEXT login, which
/// casts the Deserter debuff and clears the bit; the battleground itself never casts anything.
/// upstream: classic/src/game/Entities/Player.h `AtLoginFlags::AT_LOGIN_ADD_BG_DESERTER` (0x80)
pub const AT_LOGIN_ADD_BG_DESERTER: u32 = 0x80;
/// `AT_LOGIN_RESET_SPELLS` — the `at_login` bit `.reset spells <name>` stamps on an offline
/// character. The next login unlearns their whole spellbook and relearns the class/race defaults
/// plus their quest-rewarded spells, then clears the bit.
/// upstream: classic/src/game/Entities/Player.h `AtLoginFlags::AT_LOGIN_RESET_SPELLS` (0x02)
pub const AT_LOGIN_RESET_SPELLS: u32 = 0x02;
/// `AT_LOGIN_RESET_TALENTS` — the `at_login` bit `.reset talents <name>` stamps on an offline
/// character. The next login wipes their talents free of charge and clears the bit.
/// upstream: classic/src/game/Entities/Player.h `AtLoginFlags::AT_LOGIN_RESET_TALENTS` (0x04)
pub const AT_LOGIN_RESET_TALENTS: u32 = 0x04;
/// `AT_LOGIN_RESET_TAXINODES` — the `at_login` bit `.reset taxinodes <name>` stamps on an offline
/// character. The next login throws the discovered flight map away and re-seeds the race's starting
/// nodes, then clears the bit.
///
/// It is `0x40`, NOT `0x08`: `0x08` is the post-3.x `AT_LOGIN_CUSTOMIZE`, commented out in the
/// classic enum, and `0x40` sits between `AT_LOGIN_FIRST` (0x20) and `AT_LOGIN_ADD_BG_DESERTER`
/// (0x80).
/// upstream: classic/src/game/Entities/Player.h `AtLoginFlags::AT_LOGIN_RESET_TAXINODES` (0x40)
pub const AT_LOGIN_RESET_TAXINODES: u32 = 0x40;
/// `AT_LOGIN_FIRST` — the `at_login` bit character creation stamps on a brand-new character. In
/// classic it gates exactly one thing this port implements: the `first_login` byte
/// `Player::BuildEnumData` emits in `SMSG_CHAR_ENUM` (`crates/character`). Upstream's only other
/// reader is the `BUILD_ELUNA` `OnFirstLogin` / `OnSave` pair, which has no counterpart here (the
/// port drives its own first-login plugin event off the persisted `cinematic` column instead).
/// upstream: classic/src/game/Entities/Player.h `AtLoginFlags::AT_LOGIN_FIRST` (0x20)
pub const AT_LOGIN_FIRST: u32 = 0x20;
/// `AT_LOGIN_RENAME` — the `at_login` bit `.character rename` stamps so the character screen offers
/// a rename at the target's next login. It is the one bit this crate only ever WRITES: the read and
/// the clear both live on the character screen (`character::rename`), which owns its own copy of the
/// constant because no crate edge joins the two (the same split `AT_LOGIN_FIRST` carries above).
/// upstream: classic/src/game/Entities/Player.h `AtLoginFlags::AT_LOGIN_RENAME` (0x01)
pub const AT_LOGIN_RENAME: u32 = 0x01;

/// The `at_login` bits a completed login pays off and clears, given the character's stored mask —
/// upstream's "Apply `at_login` requests" block at the end of `HandlePlayerLogin`.
///
/// Every bit `HandlePlayerLogin`'s "Apply `at_login` requests" block consumes:
/// `AT_LOGIN_RESET_SPELLS` (relearns the class defaults), `AT_LOGIN_RESET_TALENTS` (a free wipe),
/// `AT_LOGIN_ADD_BG_DESERTER` (casts the Deserter debuff), `AT_LOGIN_RESET_TAXINODES` (re-seeds the
/// starting flight mask) and `AT_LOGIN_FIRST` (pays nothing on its own — clearing it is the whole
/// point, so the character stops enumerating as never-logged-in).
///
/// `AT_LOGIN_RENAME` (0x01) is deliberately absent: upstream does not pay it at login either. It is
/// consumed by `HandleCharRenameOpcode` on the character screen, which is where this port clears it
/// too (`character::rename`'s `at_login_flags & ~RENAME`).
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `WorldSession::HandlePlayerLogin`
/// (:901-935)
#[must_use]
pub const fn at_login_flags_paid_on_login(flags: u32) -> u32 {
    flags
        & (AT_LOGIN_RESET_SPELLS
            | AT_LOGIN_RESET_TALENTS
            | AT_LOGIN_ADD_BG_DESERTER
            | AT_LOGIN_RESET_TAXINODES
            | AT_LOGIN_FIRST)
}

/// Open-world PvP flag state. The two timers count the drop delay down (frozen while a sticky
/// condition holds); `in_pvp_combat`/`in_pvp_enforced_area` are the sticky conditions we model
/// (BG capture-point / flag-carrier are not, so they are omitted from the freeze rather than kept
/// always-false). upstream: `Player::PvPInfo`.
#[derive(Debug, Clone, Copy, Default)]
pub struct PvpInfo {
    /// In melee/spell PvP combat with another player.
    pub in_pvp_combat: bool,
    /// Standing in an enemy capital / contested area.
    pub in_pvp_enforced_area: bool,
    /// Milliseconds until `UNIT_FLAG_PVP` drops (`300000` on refresh).
    pub timer_pvp_ms: u32,
    /// Milliseconds until `PLAYER_FLAGS_CONTESTED_PVP` drops (`30000` on refresh).
    pub timer_contested_ms: u32,
}
/// `REST_STATE_RESTED` — the blue XP bar (`PLAYER_BYTES_2` byte 3). upstream: Player.h.
pub const REST_STATE_RESTED: u8 = 0x01;
/// `REST_STATE_NORMAL` — the purple XP bar. upstream: Player.h.
pub const REST_STATE_NORMAL: u8 = 0x02;

impl Player {
    /// `GetMaxPower(Powers)` for a `Powers` id.
    ///
    /// The class's own pool reports its live (aura-modified) ceiling; rage and energy report the
    /// create defaults for every OTHER class, because `GetCreatePowers` hands them to every player;
    /// mana on a zero-base-mana class, focus (2), happiness (4) and any id outside `[0, MAX_POWERS)`
    /// report 0, which is upstream's "this unit has no such pool" answer and the only thing
    /// `EffectEnergize` actually gates on.
    ///
    /// upstream: classic/src/game/Entities/Unit.h `Unit::GetMaxPower` (:1355) over the slots
    /// `Player::InitStatsForLevel` (Player.cpp:2965-2966) fills from `Unit::GetCreatePowers`
    /// (Unit.cpp:9698-9711).
    #[must_use]
    pub fn max_power_of(&self, power: i32) -> u32 {
        if power == power_id(power_kind(self.class)) {
            return self.max_power;
        }
        match power {
            1 => POWER_RAGE_DEFAULT,
            3 => POWER_ENERGY_DEFAULT,
            _ => 0,
        }
    }

    /// `ModifyPower(power, amount)` for a positive `amount`: adds to whichever pool `power` names,
    /// clamped to that pool's ceiling, and returns the gain actually credited. A pool the unit does
    /// not have (`max_power_of == 0`) takes nothing.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::ModifyPower` (:8417-8445).
    pub fn add_power(&mut self, power: i32, amount: u32) -> u32 {
        let max = self.max_power_of(power);
        if max == 0 || amount == 0 {
            return 0;
        }
        let slot = if power == power_id(power_kind(self.class)) {
            &mut self.power
        } else if power == 1 {
            &mut self.off_power[0]
        } else {
            &mut self.off_power[1]
        };
        let before = *slot;
        *slot = slot.saturating_add(amount).min(max);
        *slot - before
    }

    /// `ModifyPower(power, -amount)`: takes from whichever pool `power` names, floored at 0, and
    /// returns the amount actually taken. The mirror of [`Self::add_power`] — a druid in bear form
    /// spends the off-class rage slot, a warrior the class pool, and the same slot resolution
    /// serves both. A pool the unit does not have (`max_power_of == 0`) gives nothing up.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::ModifyPower` (:8417-8445).
    pub fn spend_power(&mut self, power: i32, amount: u32) -> u32 {
        if self.max_power_of(power) == 0 || amount == 0 {
            return 0;
        }
        let slot = if power == power_id(power_kind(self.class)) {
            &mut self.power
        } else if power == 1 {
            &mut self.off_power[0]
        } else {
            &mut self.off_power[1]
        };
        let before = *slot;
        *slot = slot.saturating_sub(amount);
        before - *slot
    }

    /// `Unit::GetPowerType` — the pool this player is using right now: the one a cat, bear or dire
    /// bear form switches it to, else its class pool. This, not the class, decides whether melee
    /// damage pays rage and which bar the client shows.
    ///
    /// upstream: classic/src/game/Entities/Unit.h `Unit::GetPowerType`, set by
    /// classic/src/game/Entities/Player.cpp `Player::InitDataForForm` (:17450-17480)
    #[must_use]
    pub fn power_type(&self) -> i32 {
        shapeshift_power_id(self.shapeshift_form)
            .unwrap_or_else(|| power_id(power_kind(self.class)))
    }

    /// `SetPower(power, value)` on whichever slot holds the pool `power` names. A pool the player
    /// does not have (focus, happiness) is left alone. upstream:
    /// classic/src/game/Entities/Unit.cpp `Unit::SetPower`.
    pub fn set_power_of(&mut self, power: i32, value: u32) {
        if power == power_id(power_kind(self.class)) {
            self.power = value;
        } else if power == 1 {
            self.off_power[0] = value;
        } else if power == 3 {
            self.off_power[1] = value;
        }
    }

    /// The live value of the pool `power` names, whichever slot holds it.
    /// upstream: classic/src/game/Entities/Unit.h `Unit::GetPower` (:1354).
    #[must_use]
    pub fn power_of(&self, power: i32) -> u32 {
        if power == power_id(power_kind(self.class)) {
            self.power
        } else if power == 1 {
            self.off_power[0]
        } else if power == 3 {
            self.off_power[1]
        } else {
            0
        }
    }

    /// The items currently worn (equipment slots of the built-in bag).
    pub fn equipped_items(&self) -> impl Iterator<Item = &OwnedItem> {
        self.items.iter().filter(|item| {
            item.bag == crate::inventory::BUILTIN_BAG
                && item.slot <= crate::inventory::LAST_EQUIPMENT_SLOT
        })
    }

    /// Worn items whose ordinary modifiers are active. A durability-bearing item at zero
    /// durability remains equipped (and still counts for item sets), but `_ApplyItemMods` removes
    /// its stats, armor, resistances, block and enchant effects.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_ApplyItemMods` /
    /// `Player::DurabilityPointsLoss`.
    pub fn active_equipped_items(&self) -> impl Iterator<Item = &OwnedItem> {
        self.equipped_items()
            .filter(|item| item.max_durability == 0 || item.durability != 0)
    }

    /// Race/class stats plus active `item_template.stat_*` bonuses. These occupy the stat
    /// `BASE_VALUE` slot and are therefore scaled by `MOD_PERCENT_STAT`.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_ApplyItemBonuses`.
    #[must_use]
    pub fn equipped_template_stats(&self) -> Stats {
        let mut total = self.stats;
        for item in self.active_equipped_items() {
            total.strength += item.bonus_stats.stats.strength;
            total.agility += item.bonus_stats.stats.agility;
            total.stamina += item.bonus_stats.stats.stamina;
            total.intellect += item.bonus_stats.stats.intellect;
            total.spirit += item.bonus_stats.stats.spirit;
        }
        total
    }

    /// Active enchant primary-stat bonuses. Unlike item-template stats, enchant stats occupy the
    /// stat `TOTAL_VALUE` slot and are not scaled by `MOD_PERCENT_STAT`.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ApplyEnchantment`.
    #[must_use]
    pub fn equipped_enchant_stats(&self) -> Stats {
        let mut total = Stats::default();
        for item in self.active_equipped_items() {
            total.strength += item.enchant_stats.stats.strength;
            total.agility += item.enchant_stats.stats.agility;
            total.stamina += item.enchant_stats.stats.stamina;
            total.intellect += item.enchant_stats.stats.intellect;
            total.spirit += item.enchant_stats.stats.spirit;
        }
        total
    }

    /// The player's effective primary stats: the level base plus the bonuses (item stats and
    /// resolved permanent enchants) of every worn item. upstream: the unit stat fields after
    /// `Player::_ApplyItemMods` / `ApplyEnchantment`.
    #[must_use]
    pub fn equipped_stats(&self) -> Stats {
        let mut total = self.equipped_template_stats();
        let enchant = self.equipped_enchant_stats();
        total.strength += enchant.strength;
        total.agility += enchant.agility;
        total.stamina += enchant.stamina;
        total.intellect += enchant.intellect;
        total.spirit += enchant.spirit;
        total
    }

    /// The flat `(health, mana)` added to the max vital pools by worn gear and its enchants —
    /// `ITEM_MOD_HEALTH`/`ITEM_MOD_MANA` item stats and `ITEM_ENCHANTMENT_TYPE_STAT` arg-0/1 enchants
    /// — beyond the stamina/intellect derivation. upstream: the `UNIT_MOD_HEALTH`/`UNIT_MOD_MANA`
    /// `BASE_VALUE` arms of `_ApplyItemBonuses`/`ApplyEnchantment`.
    #[must_use]
    pub fn equipped_flat_vitals(&self) -> (u32, u32) {
        let mut health = 0;
        let mut mana = 0;
        for item in self.active_equipped_items() {
            health += item.bonus_stats.health + item.enchant_stats.health;
            mana += item.bonus_stats.mana + item.enchant_stats.mana;
        }
        (health, mana)
    }

    /// The flat armor granted by enchantments (an arg-0 `ITEM_ENCHANTMENT_TYPE_RESISTANCE` enchant);
    /// the item's own base armor is summed separately. upstream: `ApplyEnchantment`'s
    /// `UNIT_MOD_ARMOR` (`UNIT_MOD_RESISTANCE_START + 0`) arm.
    #[must_use]
    pub fn equipped_enchant_armor(&self) -> u32 {
        self.active_equipped_items()
            .map(|item| item.enchant_stats.armor)
            .sum()
    }

    /// The six magic-school resistances granted by worn gear and resolved permanent enchants
    /// (holy, fire, nature, frost, shadow, arcane). upstream: the resistance fields after
    /// `_ApplyItemMods`/`ApplyEnchantment`.
    #[must_use]
    pub fn equipped_resistances(&self) -> [u32; 6] {
        let mut total = [0_u32; 6];
        for item in self.active_equipped_items() {
            for (acc, add) in total
                .iter_mut()
                .zip(item.resistances.iter().zip(item.enchant_resistances))
            {
                *acc += u32::from(*add.0) + u32::from(add.1);
            }
        }
        total
    }

    /// Whether the player is a released spirit running back to their corpse.
    #[must_use]
    pub fn is_ghost(&self) -> bool {
        self.player_flags & PLAYER_FLAGS_GHOST != 0
    }

    /// Whether the player counts as dead: no health, or ghost form (health 1 but not alive).
    ///
    /// upstream: `Unit::IsAlive` is death-state based — a ghost is `DEAD` despite 1 health.
    #[must_use]
    pub fn is_dead(&self) -> bool {
        self.health == 0 || self.is_ghost()
    }

    /// The log slot index of `quest`, if taken.
    #[must_use]
    pub fn quest_slot(&self, quest: u32) -> Option<usize> {
        self.quest_log.iter().position(|slot| slot.quest == quest)
    }

    /// The player's status for `quest` (turned-in quests read as none, like the reference).
    ///
    /// upstream: `Player::GetQuestStatus`.
    #[must_use]
    pub fn quest_status(&self, quest: u32) -> u8 {
        self.quest_log
            .iter()
            .find(|slot| slot.quest == quest)
            .map_or(crate::quests::status::NONE, |slot| slot.status)
    }

    /// How many of item `entry` the player carries across all stacks.
    #[must_use]
    pub fn count_item(&self, entry: u32) -> u32 {
        self.items
            .iter()
            .filter(|item| item.entry == entry)
            .map(|item| item.count)
            .sum()
    }

    /// How many of item `entry` the player carries OUTSIDE the bank: worn, backpack, keyring and
    /// the contents of the equipped bags. A core bank slot (39-62), a bank-bag container slot
    /// (63-68) and anything inside a bank bag are skipped — `HasItemCount`'s default
    /// `inBankAlso = false`, which conditions, quest turn-ins and reagent checks all use.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::HasItemCount` (:8459) /
    /// `Player::GetItemCount(item, inBankAlso = false)`
    #[must_use]
    pub fn count_item_carried(&self, entry: u32) -> u32 {
        use crate::inventory::{BANK_BAG_END, BANK_BAG_START, BANK_ITEM_START, BUILTIN_BAG};
        self.items
            .iter()
            .filter(|item| {
                item.entry == entry
                    && !((item.bag == BUILTIN_BAG
                        && (BANK_ITEM_START..BANK_BAG_END).contains(&item.slot))
                        || (BANK_BAG_START..BANK_BAG_END).contains(&item.bag))
            })
            .map(|item| item.count)
            .sum()
    }

    /// Drops throttle entries whose hour has elapsed (relative to the unix second `now`), so a stale
    /// creation no longer counts against the new-instance cap. upstream:
    /// `Player::UpdateNewInstanceIdTimers`.
    pub fn prune_entered_instances(&mut self, now: i64) {
        self.entered_instances.retain(|_, expiry| *expiry > now);
    }

    /// Whether the player may still create a *new* instance: always if they would re-enter one they
    /// already hold, otherwise only while under the per-hour cap. Pass [`FRESH_INSTANCE`] (or any id
    /// the player does not yet hold) when the resolved id is not known at the call site — then this
    /// is the pure count check. upstream: `Player::CanEnterNewInstance`.
    #[must_use]
    pub fn can_enter_new_instance(&self, instance_id: u32) -> bool {
        self.entered_instances.contains_key(&instance_id)
            || self.entered_instances.len() < NEW_INSTANCE_LIMIT_PER_HOUR
    }

    /// The soft-dungeon copy of `map` this character currently holds, or `0` (never a live copy's
    /// id) when they hold none — the argument [`can_enter_new_instance`](Self::can_enter_new_instance)
    /// wants, so that re-entering a held copy is exempt from the per-hour cap. Reads the registry's
    /// mirror, [`bound_soft_instances`](Self::bound_soft_instances).
    /// upstream: the `state ? state->GetInstanceId() : 0` argument
    /// `Player::GetAreaTriggerLockStatus` passes to `CanEnterNewInstance`, where
    /// `state = GetBoundInstanceSaveForSelfOrGroup(at->target_mapId)`.
    #[must_use]
    pub fn held_instance_on(&self, map: u32) -> u32 {
        self.bound_soft_instances.get(&map).copied().unwrap_or(0)
    }

    /// Records entry into a non-raid dungeon copy for the throttle, expiring an hour after the unix
    /// second `now`. A repeat entry into a copy already recorded is a no-op (it does not refresh the
    /// clock), matching upstream. upstream: `Player::AddNewInstanceId`.
    pub fn add_new_instance_id(&mut self, instance_id: u32, now: i64) {
        self.entered_instances
            .entry(instance_id)
            .or_insert(now + NEW_INSTANCE_WINDOW_SECS);
    }

    /// The equipped main-hand weapon, if any (built-in slot 15).
    #[must_use]
    pub fn main_hand(&self) -> Option<&OwnedItem> {
        const MAIN_HAND_SLOT: u8 = 15;
        self.items
            .iter()
            .find(|item| item.bag == 255 && item.slot == MAIN_HAND_SLOT)
    }

    /// The equipped off-hand item, if any (built-in slot 16). A shield or held-in-off-hand trinket
    /// lands in the same slot as an off-hand weapon, so callers that need a *weapon* must still
    /// check the item class. upstream: `EQUIPMENT_SLOT_OFFHAND`.
    #[must_use]
    pub fn off_hand(&self) -> Option<&OwnedItem> {
        const OFF_HAND_SLOT: u8 = 16;
        self.items
            .iter()
            .find(|item| item.bag == 255 && item.slot == OFF_HAND_SLOT)
    }

    /// The equipped ranged weapon (bow/gun/crossbow/wand/thrown), if any (built-in slot 17).
    /// upstream: `Player::GetWeaponForAttack(RANGED_ATTACK)` / `EQUIPMENT_SLOT_RANGED`.
    #[must_use]
    pub fn ranged_weapon(&self) -> Option<&OwnedItem> {
        const RANGED_SLOT: u8 = 17;
        self.items
            .iter()
            .find(|item| item.bag == 255 && item.slot == RANGED_SLOT)
    }
}

#[cfg(any(test, feature = "testkit"))]
impl Player {
    /// A minimal level-1 human warrior at the origin for unit tests; mutate fields as needed.
    #[expect(clippy::too_many_lines, reason = "a flat Player fixture literal")]
    pub(crate) fn test_dummy() -> Self {
        let position = Position {
            map: 0,
            zone: 12,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        };
        Self {
            guid: ObjectGuid::from_high_counter(HighGuid::Player, 1),
            is_bot: false,
            owned_character: false,
            bot_ai: crate::bot_host::BotAiSlot::default(),
            name: "Dummy".to_owned(),
            race: 1,
            class: 1,
            gender: 0,
            appearance: Appearance {
                skin: 0,
                face: 0,
                hair_style: 0,
                hair_color: 0,
                facial_hair: 0,
            },
            level: 1,
            position,
            health: 20,
            max_health: 20,
            base_health: 20,
            power: 0,
            max_power: 0,
            off_power: [0, 0],
            base_mana: 0,
            stats: Stats {
                strength: 1,
                agility: 1,
                stamina: 1,
                intellect: 1,
                spirit: 1,
            },
            player_flags: 0,
            unit_flags: UNIT_FLAG_PLAYER_CONTROLLED,
            pvp: PvpInfo::default(),
            at_login_flags: 0,
            xp: 0,
            next_level_xp: 400,
            money: 0,
            reset_talents_cost: 0,
            reset_talents_time: 0,
            pvp_death: false,
            cinematic_shown: true,
            guild_id: 0,
            guild_rank: 0,
            account_id: 0,
            ignores: Vec::new(),
            home: position,
            stand_state: 0,
            sheath_state: 0,
            shapeshift_form: 0,
            entered_instances: HashMap::new(),
            bound_soft_instances: HashMap::new(),
            transfer_origin: None,
            arrival_refused: false,
            instance_valid: true,
            homebind_timer_ms: 0,
            vis_flags: 0,
            explored_zones: Box::new([0; 64]),
            rest_bonus: 0.0,
            rest_source: 0,
            rest_trigger: 0,
            area_update_id: 0,
            rest_state: REST_STATE_NORMAL,
            bank_bag_slots: 0,
            action_bar: 0,
            honor: crate::honor::HonorState::default(),
            honor_victim_kills: crate::honor::TodayVictimKills::default(),
            reputations: HashMap::new(),
            reputation_flags: HashMap::new(),
            forced_reactions: HashMap::new(),
            gm_level: 0,
            client_build: 0,
            locale: crate::locales::Locale::EnUs,
            dbc_locale: crate::locales::Locale::EnUs,
            gm_speed: 1.0,
            gm_speeds: crate::entities::GmSpeeds::default(),
            gm_chat: false,
            go_next_cursor: None,
            aboard: None,
            elevator: None,
            instance_id: None,
            logout_time: 0,
            bg_entry_point: None,
            bg_queue_slot: 0,
            bg_client_instance_id: 0,
            bg_formed_at: None,
            corpse: None,
            taximask: Box::new([0; 8]),
            taxi_path: String::new().into_boxed_str(),
            login_unix: 0,
            carried_buyback: CarriedBuyback::default(),
            total_played: 0,
            level_played: 0,
            last_played_update: 0,
            watched_faction: -1,
            ammo_id: 0,
            death_expire_time: 0,
            drunk: 0,
            quest_log: Vec::new(),
            stored_auras: Vec::new(),
            stored_cooldowns: Vec::new(),
            instance_save_pending: false,
            completed_quests: std::collections::HashSet::new(),
            rewarded_repeatable_quests: std::collections::HashSet::new(),
            spells: Vec::new(),
            disabled_spells: Vec::new(),
            used_talent_count: 0,
            actions: Vec::new(),
            skills: Vec::new(),
            items: Vec::new(),
            restored_item_loot: Vec::new(),
            environment: crate::environment::PlayerEnvironment::default(),
            charm_faction: None,
        }
    }
}

/// The `Powers` id a creature of `unit_class` advertises by default — warrior rage, rogue energy,
/// everything else mana, exactly as a player of that class would.
///
/// A hunter pet overrides this to focus at tame time; see [`Creature::power_type`].
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::CreateFromProto`'s `SetPowerType`
#[must_use]
pub fn default_power_type(unit_class: u8) -> u8 {
    match unit_class {
        1 => 1, // warrior -> POWER_RAGE
        4 => 3, // rogue   -> POWER_ENERGY
        _ => 0, // POWER_MANA
    }
}

/// A spawned creature (NPC) as needed to display it: identity, position, and the unit fields the
/// create-object carries. Static for now — no AI, movement, or combat (later M4 slices).
///
/// upstream: classic/src/game/Entities/Creature.cpp (`Creature::CreateFromProto`)
// The boolean fields mirror independent creature_template flag columns (dual-wield, regenerate,
// invisible, no-XP); they are not a state machine, so collapsing them into enums would obscure the
// 1:1 column mapping rather than clarify it.
#[expect(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct Creature {
    /// The creature's object guid (high part [`HighGuid::Unit`]).
    pub guid: ObjectGuid,
    /// `creature_template` entry id.
    pub entry: u32,
    /// Template name (monster chat lines carry it).
    pub name: String,
    /// The creature's *current* position — initialised from the DB spawn point but mutated in
    /// place by movement/chase/evade. The map retains the immutable spawn coordinate separately
    /// (`spawn_origins`) for respawn relocation. upstream: `WorldObject::m_position`.
    pub position: Position,
    /// Level (the template's minimum level for now).
    pub level: u8,
    /// Current health (full on spawn).
    pub health: u32,
    /// Maximum health.
    pub max_health: u32,
    /// Faction-template id (`creature_template.faction`).
    pub faction: u32,
    /// Creature family (`creature_template.family`) — a tameable beast's family keys its pet diet
    /// (`CreatureFamily.petFoodMask`); `0` for non-beasts.
    pub family: u32,
    /// Model display id (`creature_template.displayid1`).
    pub display_id: u32,
    /// Model scale (`creature_template.scale`).
    pub scale: f32,
    /// Default movement behaviour (`creature.movementtype`): 0 idle, 1 random wander, 2 waypoint.
    pub movement_type: u8,
    /// Random-wander radius around the spawn point, in yards (`creature.spawndist`).
    pub wander_distance: f32,
    /// Minimum melee swing damage (`creature_template.minmeleedmg`).
    pub min_damage: f32,
    /// Maximum melee swing damage (`creature_template.maxmeleedmg`).
    pub max_damage: f32,
    /// The base melee attack power its live attack power is built on — `m_baseAP ×
    /// m_damageMultiplier`: the class-level `BaseMeleeAttackPower` times the template's
    /// `DamageMultiplier` and the rank damage rate (`0` off the class-level path). Its `/ 14` is
    /// already inside `min_damage`/`max_damage`, so a swing adds only what the live attack power
    /// has moved from it. upstream: classic/src/game/Entities/Creature.cpp `Creature::SelectLevel`
    /// (`m_baseAP = meleeAttackPwr`) + classic/src/game/Entities/StatSystem.cpp
    /// `Creature::UpdateAttackPowerAndDamage` (`val2 += m_baseAP * m_damageMultiplier`).
    pub base_attack_power: f32,
    /// Minimum ranged shot damage — the ranged twin of [`Self::min_damage`]: the class-level band
    /// with the `BaseRangedAttackPower / 14` term already inside it, or the template's
    /// `MinRangedDmg` off that path. upstream: `Creature::SelectLevel`'s `minRangedDmg` →
    /// `SetBaseWeaponDamage(RANGED_ATTACK, MINDAMAGE, …)`.
    pub min_ranged_damage: f32,
    /// Maximum ranged shot damage (`MaxRangedDmg` off the class-level path).
    pub max_ranged_damage: f32,
    /// The base ranged attack power — `m_baseRAP × m_damageMultiplier`, the class-level
    /// `BaseRangedAttackPower` times the template and rank damage multipliers (`0` off the
    /// class-level path); its `/ 14` is already inside the ranged band, so a shot adds only what
    /// the live ranged attack power has moved from it. upstream: `Creature::SelectLevel`
    /// (`m_baseRAP = rangedAttackPwr`) + `Creature::UpdateAttackPowerAndDamage(true)`.
    pub base_ranged_attack_power: f32,
    /// Melee swing interval in milliseconds (`creature_template.meleebaseattacktime`).
    pub attack_time_ms: u32,
    /// Ranged swing interval in milliseconds (`creature_template.rangedbaseattacktime`).
    pub ranged_attack_time_ms: u32,
    /// Milliseconds without taking direct damage before the leash check applies
    /// (`creature_template.pursuit` — 15000 across the classic DB).
    pub pursuit_ms: u32,
    /// Hard leash radius in yards from the combat start point, `0` for none
    /// (`creature_template.leash` — set on a handful of special creatures only).
    pub leash: u32,
    /// Seconds to respawn after death (`creature.spawntimesecsmin`).
    pub respawn_secs: u32,
    /// Creature rank (`creature_template.rank`): 0 normal, 1+ elite variants.
    pub rank: u8,
    /// Template melee/ranged damage multiplier (`creature_template.damagemultiplier`).
    pub damage_multiplier: f32,
    /// Unit class (`creature_template.unitclass`): 1 warrior, 2 paladin, 8 mage.
    pub unit_class: u8,
    /// The `Powers` id this creature advertises in `UNIT_FIELD_BYTES_0`'s byte 3 — 0 mana, 1 rage,
    /// 2 focus, 3 energy.
    ///
    /// STORED rather than derived from [`unit_class`](Self::unit_class), because upstream stores it
    /// too: `Unit::SetPowerType` writes the byte, and `Pet::CreateBaseAtCreature` calls
    /// `SetPowerType(POWER_FOCUS)` (`Pet.cpp:1171`, `:1186`) for a hunter pet whose template class
    /// is an ordinary warrior. A create block that re-derives it from the class cannot know that,
    /// and silently publishes rage.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetPowerType` writing
    /// `UNIT_FIELD_BYTES_0` byte 3
    pub power_type: u8,
    /// The gender of the model the creature spawned with (`creature_model_info.gender` of the
    /// display id after the random-gender swap): 0 male, 1 female, 2 none. Published in
    /// `UNIT_FIELD_BYTES_0` byte 2, and the gender a broadcast text it speaks is picked by.
    ///
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::InitEntry` —
    /// `SetByteValue(UNIT_FIELD_BYTES_0, UNIT_BYTES_0_OFFSET_GENDER, minfo->gender)`
    pub gender: u8,
    /// Current mana — the live pool a spell cost is deducted from and an event tops up. Starts at
    /// [`max_mana`](Self::max_mana) (lowered by a spawn template's `curmana`); `0` for non-casters.
    /// upstream: `Unit::GetPower(POWER_MANA)`.
    pub mana: u32,
    /// Maximum mana (`creature_template.minlevelmana`, level-scaled); the cap [`mana`](Self::mana)
    /// regenerates/clamps to, and the base a "+N% of max" event adds against. `0` for non-casters.
    /// upstream: `Unit::GetMaxPower(POWER_MANA)`.
    pub max_mana: u32,
    /// Strength stat, from `creature_template_classlevelstats.strength × StrengthMultiplier`
    /// (`0` when no class-level row applies). Feeds the shield-block value.
    /// upstream: `Creature::SelectLevel` / `Creature::GetShieldBlockValue`.
    pub strength: u32,
    /// Intellect stat, from `creature_template_classlevelstats.intellect` (`0.0` when no class-level
    /// row applies). `sqrt(intellect)` leads the in-combat mana regen arm. An `f32`, not a `u32`
    /// like [`strength`](Self::strength): upstream keeps it float from `SetCreateStat` into `sqrt()`
    /// and never truncates. upstream: `Creature::SelectLevel` / `Unit::GetStat(STAT_INTELLECT)`.
    pub intellect: f32,
    /// Spirit stat, from `creature_template_classlevelstats.spirit` (`0.0` when no class-level row
    /// applies) — the sole input to `Unit::OCTRegenMPPerSpirit`.
    /// upstream: `Creature::SelectLevel` / `Unit::GetStat(STAT_SPIRIT)`.
    pub spirit: f32,
    /// Agility create stat, from `creature_template_classlevelstats.agility` (`0.0` when no
    /// class-level row applies; a player pet's `pet_levelstats.agi`): twice the live agility is
    /// armor, and the owner's pet frame shows it.
    /// upstream: `Creature::SelectLevel` / `Pet::InitStatsForLevel` → `SetCreateStat(STAT_AGILITY)`.
    pub agility: f32,
    /// Whether the spawn took the class-level damage path, which decides the off hand's base swing:
    /// the main hand's on it, the stored swing halved off it.
    /// upstream: `Creature::SelectLevel`'s `usedDamageMulti`.
    pub class_level_damage: bool,
    /// NPC interaction flags (`creature_template.npcflags`): vendor, trainer, quest giver, ….
    pub npc_flags: u32,
    /// `creature_template.ScriptName` — the native script bound to this creature
    /// (empty = none). upstream: `ScriptMgr::GetScriptId`.
    pub script_name: String,
    /// `creature_template.spelllist` — the data-driven ability rotation this creature runs
    /// (`0` = none). Fired by the [`crate::spell_list`] engine. upstream:
    /// `CreatureInfo::SpellList` / `Creature::m_spellList`.
    pub spell_list_id: u32,
    /// The script-match string id this spawn's `creature_spawn_data_template` row tags it with
    /// (`0` = none) — what a `SPELL_TARGET_TYPE_STRING_ID` script target or a `GetCreatures(name)`
    /// lookup finds (Kel'Thuzad's seven alcove triggers, `KEL_THUZAD_WORLD_TRIGGERS_ADDS`).
    /// upstream: `Creature::CreateFromProto` → `SetStringId(data->spawnTemplate->stringId, true)`.
    pub spawn_string_id: u32,
    /// Unit flags (`creature_template.unitflags`): non-attackable, pacified, ….
    pub unit_flags: u32,
    /// Dynamic flags (`creature_template.dynamicflags`): lootable, tapped, ….
    pub dynamic_flags: u32,
    /// Armor (`creature_template.armor`).
    pub armor: u32,
    /// `creature_loot_template` id (`creature_template.lootid`; `0` = no item drops).
    pub loot_id: u32,
    /// Minimum copper dropped (`creature_template.minlootgold`).
    pub min_gold: u32,
    /// Maximum copper dropped (`creature_template.maxlootgold`); `0` = no money.
    pub max_gold: u32,
    /// Model bounding radius (`creature_model_info.bounding_radius`).
    pub bounding_radius: f32,
    /// Melee reach (`creature_model_info.combat_reach`).
    pub combat_reach: f32,
    /// Swings with both hands (`creature_template.extraflags` `DUAL_WIELD_FORCED`).
    pub dual_wields: bool,
    /// `creature_template.ExtraFlags` — the raw `CreatureFlagsExtra` mask (`NO_PARRY` 0x4,
    /// `NO_PARRY_HASTEN` 0x8, `NO_BLOCK` 0x10, …). upstream: `CreatureInfo::ExtraFlags`.
    pub extra_flags: u32,
    /// Regenerates health out of combat / on evade (`creature_template.regeneratestats` &
    /// `REGEN_FLAG_HEALTH` 0x2). When clear, evade and idle ticks keep the current health instead
    /// of snapping to full — bosses/escort NPCs meant to hold their HP on a reset.
    pub regenerates_health: bool,
    /// Regenerates power out of combat (`creature_template.regeneratestats` & `REGEN_FLAG_POWER`
    /// 0x8). upstream: `Creature::IsRegeneratingPower` (Creature.cpp), which gates
    /// `Creature::RegeneratePower`.
    pub regenerates_power: bool,
    /// Regenerates power *while in combat* (`creature_template.regeneratestats` &
    /// `REGEN_FLAG_POWER_IN_COMBAT` 0x4) — the in-combat arm of the same upstream gate.
    pub regenerates_power_in_combat: bool,
    /// Hidden from non-GM players regardless of model (`creature_template.extraflags` &
    /// `CREATURE_EXTRA_FLAG_INVISIBLE` 0x80) — the standard trigger-creature concealment.
    pub invisible: bool,
    /// Killing this creature in a raid permanently binds every player in the copy
    /// (`creature_template.extraflags` & `CREATURE_EXTRA_FLAG_INSTANCE_BIND` 0x1) — a raid boss.
    /// upstream: `Unit::DealDamage` → `DungeonMap::PermBindAllPlayers`.
    pub binds_instance: bool,
    /// A civilian npc (`creature_template.civilian`): killing a trivial enemy civilian while
    /// PvP-flagged is a dishonorable kill. upstream: `Creature::IsCivilian`.
    pub civilian: bool,
    /// A city guard (`creature_template.extraflags` & `CREATURE_EXTRA_FLAG_GUARD` 0x400): runs the
    /// guard-assist `MoveInLineOfSight`, rushing to defend attacked players and friendly NPCs.
    /// upstream: `Creature::IsGuard`.
    pub guard: bool,
    /// An always-resident creature (`creature_template.extraflags` & `CREATURE_EXTRA_FLAG_ACTIVE`
    /// 0x1000): its grid is loaded at map creation and pinned, so the creature exists and ticks
    /// whether or not anyone is anywhere near it. 48 templates over 102 spawns carry the bit in
    /// this content DB — the ones a designer needs running unattended (escort anchors, event
    /// watchers, the boat and zeppelin crews).
    /// upstream: classic/src/game/Entities/Creature.h `CREATURE_EXTRA_FLAG_ACTIVE`, read by
    /// `ObjectMgr::LoadCreatures` into `m_activeCreatures` and by `Creature::AddToWorld`.
    pub active: bool,
    /// A faction racial leader (`creature_template.racialleader`): killing one awards honor.
    /// upstream: `Creature::IsRacialLeader`.
    pub racial_leader: bool,
    /// `creature_template.creaturetypeflags` (`CreatureTypeFlags`) — drives which gathering skill
    /// skinning credits (`SKIN_WITH_HERBALISM` 0x100 → herbalism, `SKIN_WITH_MINING` 0x200 → mining).
    pub type_flags: u32,
    /// Spawn-time cosmetics and passives, per-spawn row over template row.
    pub addon: Option<CreatureAddon>,
    /// Live stand state (`UNIT_FIELD_BYTES_1` byte 0): 0 standing, 7 lying. A script may
    /// change it (a triage patient lies "dead"); 0 means use the addon's, if any.
    pub stand_state: u8,
    /// Visibility flags (`UNIT_FIELD_BYTES_1` byte 3, `UNIT_VIS_FLAG_*`). `Aura::HandleAuraGhost`
    /// sets `UNIT_VIS_FLAG_GHOST` (0x01) on ANY unit — the `Player*` gate that owns
    /// `PLAYER_FLAGS_GHOST` and the corpse-run water walk comes after it — so a creature holding an
    /// aura-95 spell carries the ghost shading too. Transient, like the player's own copy; nothing
    /// server-side reads it (upstream's ghost *gameplay* gates all read the player-only
    /// `PLAYER_FLAGS_GHOST`). upstream: classic/src/game/Entities/Unit.h `Unit::SetVisFlags` (:1459)
    /// / classic/src/game/Spells/SpellAuras.cpp `Aura::HandleAuraGhost` (:4396).
    pub vis_flags: u8,
    /// Live sheath override (`UNIT_FIELD_BYTES_2` byte 0), set by a db-script
    /// (`SCRIPT_COMMAND_SET_SHEATHE`). `None` uses the addon's sheath (or melee default);
    /// `Some` wins. Unlike [`Self::stand_state`] this is an `Option` because 0 (stowed) is a
    /// meaningful value, so it cannot double as the "use the addon" sentinel.
    pub sheath_state: Option<u8>,
    /// Live looping emote (`UNIT_NPC_EMOTESTATE`) a script set (`SCRIPT_COMMAND_EMOTE` with a state
    /// emote, a native script's `set_emote_state`). `None` uses the addon's; `Some(0)` is a script
    /// that cleared it. Kept so a player who comes into range later is created with the emote the
    /// creature is actually playing. upstream: the `UNIT_NPC_EMOTESTATE` update field,
    /// `Unit::HandleEmote` / `Creature::LoadCreatureAddon`.
    pub emote_state: Option<u32>,
    /// Whether the creature floats (`MOVEFLAG_HOVER`), set by a db-script
    /// (`SCRIPT_COMMAND_SET_HOVER`). Carried in the creature's create movement block so a
    /// player entering range sees it hovering. upstream: `Unit::SetHover`.
    pub hover: bool,
    /// Whether gravity is disabled for the creature (`MOVEFLAG_LEVITATING`): a summon whose
    /// `creature_spawn_data_template` sets `SPAWN_FLAG_DISABLE_GRAVITY`. Carried in its create
    /// movement block. upstream: `Unit::SetLevitate`.
    pub levitating: bool,
    /// Whether this spawn's `creature_spawn_data_template` row sets `SPAWN_FLAG_RUN_ON_SPAWN`: it
    /// runs as its default walk mode, re-applied on every (re)spawn because the respawn's
    /// `ResetEntry` runs `UpdateEntry` again after `SetWalk(true, true)`.
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::UpdateEntry`
    /// (`if (data->spawnTemplate->IsRunning()) SetWalk(false);`)
    pub spawn_runs: bool,
    /// Virtual weapons: main hand, off hand, ranged (`creature_equip_template`).
    pub equipment: [Option<VirtualItem>; 3],
    /// Top-level gossip menu (`creature_template.gossipmenuid`; 0 = none).
    pub gossip_menu_id: u32,
    /// Live gossip-menu override set by a db-script (`SCRIPT_COMMAND_SET_GOSSIP_MENU`); when
    /// `Some` it replaces [`Self::gossip_menu_id`] for the top-level menu. upstream:
    /// `Creature::SetDefaultGossipMenuId`.
    pub override_gossip_menu_id: Option<u32>,
    /// What kind of trainer (`creature_template.trainertype`): 0 class, 1 mounts, 2 profession,
    /// 3 pets. Only meaningful with the trainer npcflag.
    pub trainer_type: u8,
    /// Class taught when `trainer_type` is 0 (`creature_template.trainerclass`).
    pub trainer_class: u8,
    /// Race taught when `trainer_type` is 1, mounts (`creature_template.trainerrace`).
    pub trainer_race: u8,
    /// `npc_trainer_template` id (`creature_template.trainertemplateid`; 0 = none).
    pub trainer_template: u32,
    /// Spell a profession (`trainer_type` 2) trainer requires its pupil to know
    /// (`creature_template.TrainerSpell`; 0 = none). upstream: `CreatureInfo::TrainerSpell`.
    pub trainer_spell: u32,
    /// `npc_vendor_template` id (`creature_template.vendortemplateid`; 0 = none).
    pub vendor_template: u32,
    /// `creature_template.pickpocketlootid` — rogue pickpocket loot (0 = empty pockets).
    pub pickpocket_loot_id: u32,
    /// `creature_template.skinninglootid` — skinning loot (0 = not skinnable).
    pub skinning_loot_id: u32,
    /// Magic resistances by school − 1 (holy, fire, nature, frost, shadow, arcane).
    pub resistances: [i32; 6],
    /// The school this creature's WEAPON swings deal (`creature_template.damageschool`, stored as
    /// `dmgschool` upstream): `0` physical … `6` arcane. Both hands carry the same school —
    /// `Creature::Create` calls the two-slot `SetMeleeDamageSchool(SpellSchools(cinfo->DamageSchool))`
    /// — and an out-of-range column value is sanitized to physical at load, exactly as `ObjectMgr`
    /// does. An elemental school makes the victim's matching resistance convert full resists into
    /// extra misses on the white swing.
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::Create`
    /// (`SetMeleeDamageSchool(SpellSchools(cinfo->DamageSchool))`, :471) +
    /// classic/src/game/Globals/ObjectMgr.cpp's `DamageSchool >= MAX_SPELL_SCHOOL` sanitizer (:505).
    pub damage_school: u8,
    /// Creature type (`creature_template.creaturetype`): 8 is `CREATURE_TYPE_CRITTER` (no kill XP).
    pub creature_type: u8,
    /// Per-creature kill-XP scalar (`creature_template.experiencemultiplier`; usually 1.0).
    /// upstream: `CreatureInfo::ExperienceMultiplier`.
    pub experience_multiplier: f32,
    /// `CreatureStaticFlags::NO_XP` (`staticflags1 & 0x2`): killing it grants no experience.
    /// upstream: `Creature::IsNoXp`.
    pub grants_no_xp: bool,
    /// The raw `staticflags1..4` columns. The runtime translation of the bits this engine honours
    /// (immune/uninteractible unit flags, unkillable/sessile/no-melee behaviour, AOI visibility
    /// override) is [`Creature::static_flag_effects`]. upstream: `CreatureInfo::StaticFlags{,2,3,4}`
    /// consumed by `CreatureSettings::ResetStaticFlags`.
    pub static_flags: [u32; 4],
    /// The first player (or player-controlled pet's owner) to damage this creature — the tapper
    /// whose group owns the kill. `None` until tapped; reset on respawn. upstream: `m_lootRecipient`.
    pub tapper: Option<ObjectGuid>,
    /// Damage dealt by anyone outside the tapper's group (other players, guards). Kill XP scales down
    /// by this as a fraction of max health. Reset on respawn. upstream: `Unit::m_damageByOthers`.
    pub damage_by_others: u32,
    /// The faction, npc flags and unit flags its template and spawn data give it — what every
    /// respawn writes back over whatever a script left. upstream: the values
    /// `Creature::UpdateEntry` reads from `GetCreatureInfo()` and `data->spawnTemplate`.
    pub entry_defaults: EntryDefaults,
}

/// What `Creature::UpdateEntry` resets from the creature's template and spawn data: the faction,
/// `UNIT_NPC_FLAGS` and `UNIT_FIELD_FLAGS`. Captured once the creature is built (template plus any
/// `creature_spawn_data_template` override), so a respawn can undo a script's permanent writes.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::UpdateEntry` (:540-575)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EntryDefaults {
    /// The faction template.
    pub faction: u32,
    /// `UNIT_NPC_FLAGS`.
    pub npc_flags: u32,
    /// `UNIT_FIELD_FLAGS`.
    pub unit_flags: u32,
    /// The max health `SelectLevel` leaves before any aura — `GetCreateHealth() ×
    /// m_healthMultiplier`, what `Creature::UpdateMaxHealth` adds the aura slots onto.
    pub create_health: u32,
    /// The max mana `SelectLevel` leaves before any aura, what `Unit::UpdateMaxPower` adds the
    /// aura slots onto.
    pub create_mana: u32,
}

/// The runtime translation of a creature's `staticflags1..4` — the engine-honoured subset of
/// `CreatureSettings::ResetStaticFlags`. The `unit_flags` are OR-ed into the create block at load;
/// the booleans drive the matching per-creature runtime registries at spawn.
///
/// upstream: `CreatureSettings::ResetStaticFlags` (the AOI / immune / uninteractible translation)
/// plus the `updateFlag` cases that `Creature::Create` re-applies (`UNKILLABLE`, `NO_MELEE_FLEE`,
/// `SESSILE`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one bool per independent static-flag bit, not a state machine — a flag-decode result"
)]
pub struct StaticFlagEffects {
    /// Unit-flag bits derived from static flags (`UNIT_FLAG_IMMUNE_TO_PC/NPC`, `UNINTERACTIBLE`).
    pub unit_flags: u32,
    /// `UNKILLABLE` — damage cannot drop it below 1 HP. upstream: `CreatureAI` death-prevention.
    pub unkillable: bool,
    /// `SESSILE` — rooted in place (cannot move). upstream: `SetAIImmobilizedState`.
    pub sessile: bool,
    /// `NO_MELEE_FLEE` — never melee-swings. upstream: `SetMeleeEnabled(false)`.
    pub no_melee: bool,
    /// `NO_WOUNDED_SLOWDOWN` (`staticflags2 & 0x40`) — the creature is *not* slowed while chasing
    /// at low health. When clear, a creature below 30% HP chases at a reduced speed.
    /// upstream: `Creature::IsNoWoundedSlowdown` / `Creature::IsSlowedInCombat`.
    pub no_wounded_slowdown: bool,
    /// `NO_SKILL_GAINS` (`staticflags2 & 0x40000000`) — players gain no weapon skill from hitting
    /// this creature (training dummies). upstream: `Creature::IsNoWeaponSkillGain`.
    pub no_weapon_skill_gain: bool,
    /// `IGNORE_COMBAT` (`staticflags1 & 0x02000000`) without `SPAWN_DEFENSIVE`
    /// (`staticflags2 & 0x04000000`) — the AI clears `m_canEnterCombat`.
    /// upstream: classic/src/game/AI/BaseAI/CreatureAI.cpp `CreatureAI::CreatureAI` (:41-44) /
    /// `CreatureAI::Reset` (:55-58)
    pub ignore_combat: bool,
    /// `SPAWN_DEFENSIVE` (`staticflags2 & 0x04000000`): the AI starts `REACT_DEFENSIVE`.
    /// upstream: classic/src/game/AI/BaseAI/CreatureAI.cpp `CreatureAI::CreatureAI` (:41-42)
    pub spawn_defensive: bool,
    /// The AOI visibility-distance override, if any (`LARGE`/`GIGANTIC`/`INFINITE_AOI`).
    pub visibility_override: Option<crate::maps::VisibilityDistanceType>,
}

impl Creature {
    /// Records the creature's current faction and flags as its template/spawn defaults. Called once
    /// it is fully built.
    pub fn capture_entry_defaults(&mut self) {
        self.entry_defaults = EntryDefaults {
            faction: self.faction,
            npc_flags: self.npc_flags,
            unit_flags: self.unit_flags,
            create_health: self.max_health,
            create_mana: self.max_mana,
        };
    }

    /// `self` with [`capture_entry_defaults`](Self::capture_entry_defaults) applied — for a builder
    /// that produces a finished creature in one expression.
    #[must_use]
    pub fn with_captured_defaults(mut self) -> Self {
        self.capture_entry_defaults();
        self
    }

    /// `ResetEntry(true)` as a respawn runs it: the faction, npc flags and unit flags go back to the
    /// template/spawn values, whatever a script wrote in the creature's previous life. The faction
    /// is left alone on a player-controlled unit, and the four runtime unit-flag bits a reset keeps
    /// (in combat, pet in combat, player controlled, possessed) survive it. The skinnable bit is
    /// not among them, so a fresh life is never skinnable.
    ///
    /// The template/spawn npc flags are what comes back. Upstream's `SetDeathState(JUST_ALIVED)`
    /// re-writes `UNIT_NPC_FLAGS` from the bare TEMPLATE once more after `LoadCreatureAddon`,
    /// discarding a `creature_spawn_data_template.NpcFlags` override that `UpdateEntry` had just
    /// applied; see `docs/porting/UPSTREAM_BUGS.md` U51.
    ///
    /// upstream: classic/src/game/Entities/Creature.cpp `Creature::SetDeathState` (`JUST_ALIVED`,
    /// :1911-1940) → `Creature::UpdateEntry` (:540-575)
    pub fn reset_entry(&mut self) {
        /// `UNIT_FLAG_PLAYER_CONTROLLED`, `UNIT_FLAG_IN_COMBAT`, `UNIT_FLAG_PET_IN_COMBAT`,
        /// `UNIT_FLAG_POSSESSED`. upstream: classic/src/game/Entities/Unit.h (:470-492).
        const PLAYER_CONTROLLED: u32 = 0x0000_0008;
        const PET_IN_COMBAT: u32 = 0x0000_0800;
        const IN_COMBAT: u32 = 0x0008_0000;
        const POSSESSED: u32 = 0x0100_0000;
        let defaults = self.entry_defaults;
        if self.unit_flags & (PLAYER_CONTROLLED | POSSESSED) == 0 {
            self.faction = defaults.faction;
        }
        self.npc_flags = defaults.npc_flags;
        let kept = self.unit_flags & (IN_COMBAT | PET_IN_COMBAT | PLAYER_CONTROLLED | POSSESSED);
        self.unit_flags = defaults.unit_flags | kept;
    }

    /// Whether this is a critter (rabbits, frogs, …); killing one grants no XP.
    /// upstream: `Creature::IsCritter` (`CreatureType == CREATURE_TYPE_CRITTER`).
    #[must_use]
    pub fn is_critter(&self) -> bool {
        self.creature_type == 8
    }

    /// Translates this creature's `staticflags1..4` into the runtime effects the engine honours.
    /// Only flags with a 1.12 effect are translated; the rest of the modern CMaNGOS flag space is
    /// retained raw in [`Self::static_flags`] but inert. upstream: `CreatureSettings::ResetStaticFlags`.
    #[must_use]
    pub fn static_flag_effects(&self) -> StaticFlagEffects {
        use crate::maps::VisibilityDistanceType;
        // staticflags1 (`CreatureStaticFlags`).
        const UNKILLABLE: u32 = 0x0000_0008;
        const IMMUNE_TO_PC: u32 = 0x0000_0020;
        const IMMUNE_TO_NPC: u32 = 0x0000_0040;
        const SESSILE: u32 = 0x0000_0100;
        const UNINTERACTIBLE: u32 = 0x0000_0200;
        const NO_MELEE_FLEE: u32 = 0x0010_0000;
        const IGNORE_COMBAT: u32 = 0x0200_0000;
        const LARGE_AOI: u32 = 0x8000_0000;
        // staticflags2 (`CreatureStaticFlags2`).
        const NO_WOUNDED_SLOWDOWN: u32 = 0x0000_0040;
        const SPAWN_DEFENSIVE: u32 = 0x0400_0000;
        const NO_SKILL_GAINS: u32 = 0x4000_0000;
        // staticflags3 (`CreatureStaticFlags3`).
        const GIGANTIC_AOI: u32 = 0x0000_0400;
        const INFINITE_AOI: u32 = 0x0000_0800;
        // Unit flag bits set by the immune/uninteractible translation. upstream: UnitDefines.h.
        const UNIT_FLAG_IMMUNE_TO_PLAYER: u32 = 0x0000_0100;
        const UNIT_FLAG_IMMUNE_TO_NPC: u32 = 0x0000_0200;
        const UNIT_FLAG_UNINTERACTIBLE: u32 = 0x0200_0000;

        let [f1, f2, f3, _f4] = self.static_flags;
        let mut unit_flags = 0;
        if f1 & IMMUNE_TO_PC != 0 {
            unit_flags |= UNIT_FLAG_IMMUNE_TO_PLAYER;
        }
        if f1 & IMMUNE_TO_NPC != 0 {
            unit_flags |= UNIT_FLAG_IMMUNE_TO_NPC;
        }
        if f1 & UNINTERACTIBLE != 0 {
            unit_flags |= UNIT_FLAG_UNINTERACTIBLE;
        }
        // INFINITE wins over GIGANTIC wins over LARGE — upstream applies them in that ascending order,
        // each overwriting the previous override.
        let visibility_override = if f3 & INFINITE_AOI != 0 {
            Some(VisibilityDistanceType::Infinite)
        } else if f3 & GIGANTIC_AOI != 0 {
            Some(VisibilityDistanceType::Gigantic)
        } else if f1 & LARGE_AOI != 0 {
            Some(VisibilityDistanceType::Large)
        } else {
            None
        };
        StaticFlagEffects {
            unit_flags,
            unkillable: f1 & UNKILLABLE != 0,
            sessile: f1 & SESSILE != 0,
            no_melee: f1 & NO_MELEE_FLEE != 0,
            no_wounded_slowdown: f2 & NO_WOUNDED_SLOWDOWN != 0,
            no_weapon_skill_gain: f2 & NO_SKILL_GAINS != 0,
            // `SPAWN_DEFENSIVE` takes the `if` arm (a defensive react state) and so skips the
            // `else if IGNORE_COMBAT` one.
            ignore_combat: f1 & IGNORE_COMBAT != 0 && f2 & SPAWN_DEFENSIVE == 0,
            spawn_defensive: f2 & SPAWN_DEFENSIVE != 0,
            visibility_override,
        }
    }

    /// The creature's resistance to a magic school (1 holy … 6 arcane; physical resists 0).
    #[must_use]
    pub fn resistance(&self, school: u8) -> i32 {
        match school {
            1..=6 => self
                .resistances
                .get(usize::from(school) - 1)
                .copied()
                .unwrap_or(0),
            _ => 0,
        }
    }

    /// A minimal, fully-defaulted creature for unit tests (entry/faction/flags set to neutral
    /// non-sentinel values so a spawn-template override is observable).
    #[cfg(any(test, feature = "testkit"))]
    #[expect(
        clippy::too_many_lines,
        reason = "one literal of every Creature field, so a new field cannot be forgotten"
    )]
    pub(crate) fn test_dummy() -> Self {
        Self {
            guid: ObjectGuid::from_high_entry_counter(HighGuid::Unit, 1, 1),
            entry: 1,
            name: "Dummy".to_owned(),
            position: Position {
                map: 0,
                zone: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            },
            level: 1,
            health: 100,
            max_health: 100,
            faction: 7,
            family: 0,
            display_id: 100,
            scale: 1.0,
            movement_type: 0,
            wander_distance: 0.0,
            min_damage: 1.0,
            max_damage: 2.0,
            base_attack_power: 0.0,
            min_ranged_damage: 0.0,
            max_ranged_damage: 0.0,
            base_ranged_attack_power: 0.0,
            attack_time_ms: 2000,
            ranged_attack_time_ms: 0,
            pursuit_ms: 0,
            leash: 0,
            respawn_secs: 0,
            rank: 0,
            damage_multiplier: 1.0,
            unit_class: 1,
            power_type: default_power_type(1),
            gender: 0,
            mana: 0,
            max_mana: 0,
            strength: 0,
            intellect: 0.0,
            spirit: 0.0,
            agility: 0.0,
            class_level_damage: false,
            npc_flags: 0,
            script_name: String::new(),
            spell_list_id: 0,
            spawn_string_id: 0,
            spawn_runs: false,
            unit_flags: 0,
            dynamic_flags: 0,
            armor: 0,
            loot_id: 0,
            min_gold: 0,
            max_gold: 0,
            bounding_radius: 0.5,
            combat_reach: 1.5,
            dual_wields: false,
            extra_flags: 0,
            regenerates_health: true,
            regenerates_power: true,
            regenerates_power_in_combat: false,
            invisible: false,
            binds_instance: false,
            civilian: false,
            guard: false,
            active: false,
            racial_leader: false,
            type_flags: 0,
            addon: None,
            stand_state: 0,
            vis_flags: 0,
            sheath_state: None,
            emote_state: None,
            hover: false,
            levitating: false,
            equipment: [None, None, None],
            gossip_menu_id: 0,
            override_gossip_menu_id: None,
            trainer_type: 0,
            trainer_class: 0,
            trainer_race: 0,
            trainer_template: 0,
            trainer_spell: 0,
            vendor_template: 0,
            pickpocket_loot_id: 0,
            skinning_loot_id: 0,
            resistances: [0; 6],
            // SPELL_SCHOOL_NORMAL — the `creature_template.damageschool` default.
            damage_school: 0,
            creature_type: 0,
            experience_multiplier: 1.0,
            grants_no_xp: false,
            static_flags: [0; 4],
            tapper: None,
            damage_by_others: 0,
            entry_defaults: EntryDefaults {
                faction: 7,
                npc_flags: 0,
                unit_flags: 0,
                create_health: 0,
                create_mana: 0,
            },
        }
    }
}

/// Spawn-time cosmetics and passives from `creature_addon` (per spawn) or
/// `creature_template_addon` (per entry): sleeping/sitting spawns, looping emotes, mounts, and
/// auras self-cast on every (re)spawn.
///
/// upstream: `CreatureDataAddon`, applied by `Creature::LoadCreatureAddon`.
#[derive(Debug, Clone, Default)]
pub struct CreatureAddon {
    /// Mount display id (`UNIT_FIELD_MOUNTDISPLAYID`); 0 = on foot.
    pub mount: u32,
    /// `UNIT_FIELD_BYTES_1` byte 0; 0 = standing.
    pub stand_state: u8,
    /// `UNIT_FIELD_BYTES_2` byte 0 (0 unarmed, 1 melee, 2 ranged).
    pub sheath_state: u8,
    /// `UNIT_NPC_EMOTESTATE` looping emote; 0 = none.
    pub emote_state: u32,
    /// Spell ids self-cast on every (re)spawn.
    pub auras: Vec<u32>,
}

/// One virtual weapon slot, resolved through `item_template`.
///
/// upstream: `Creature::SetVirtualItem` — display word plus the two info words' bytes.
#[derive(Debug, Clone, Copy, Default)]
pub struct VirtualItem {
    /// `UNIT_VIRTUAL_ITEM_SLOT_DISPLAY` word (`item_template.displayid`).
    pub display: u32,
    /// `UNIT_VIRTUAL_ITEM_INFO` word 0 bytes: class, subclass, material, inventory type.
    pub info: [u8; 4],
    /// `UNIT_VIRTUAL_ITEM_INFO` word 1 byte 0: sheath kind.
    pub sheath: u8,
}

/// A player's corpse left in the world after their spirit released: the snapshot the client needs
/// to render the body where it fell.
///
/// upstream: Entities/Corpse.h — appearance bytes, native display, and per-slot equipment
/// `display_id | inventory_type << 24` words.
#[derive(Debug, Clone)]
pub struct PlayerCorpse {
    /// The corpse object's guid (high part `HighGuid::Corpse`).
    pub guid: ObjectGuid,
    /// The dead player's guid.
    pub owner: ObjectGuid,
    /// Where the player died.
    pub position: Position,
    /// The player's native model (`ChrRaces` display for their race/gender).
    pub display_id: u32,
    /// Race id (corpse bytes).
    pub race: u8,
    /// Gender (corpse bytes).
    pub gender: u8,
    /// Appearance bytes.
    pub appearance: Appearance,
    /// Worn gear as `(equipment slot, display_id | inventory_type << 24)`.
    pub equipment: Vec<(u8, u32)>,
    /// The dead player's guild (`CORPSE_FIELD_GUILD`), shown on the body's tooltip; `0` when
    /// guildless. upstream: `Player::CreateCorpse` (`GetGuildId()`).
    pub guild_id: u32,
    /// `CORPSE_FIELD_FLAGS` (`CORPSE_FLAG_*`): always `CORPSE_FLAG_UNK2` on a resurrectable body, plus
    /// `CORPSE_FLAG_BONES` once converted to decaying bones. upstream: `Corpse`'s `CORPSE_FIELD_FLAGS`.
    pub flags: u32,
    /// `CORPSE_FIELD_DYNAMIC_FLAGS` (`CORPSE_DYNFLAG_LOOTABLE`): set on bones the enemy may strip for
    /// the insignia in a battleground. upstream: `Corpse`'s `CORPSE_FIELD_DYNAMIC_FLAGS`.
    pub dynamic_flags: u32,
    /// The dead player's PvP rank slot at death, snapshotted for the insignia loot. upstream:
    /// `Corpse::m_rankSnapshot` (`owner->GetHonorRankInfo().rank`).
    pub rank_snapshot: u8,
}

/// `CORPSE_FLAG_*`. upstream: Corpse.h `CorpseFlags`.
pub mod corpse_flag {
    /// A decaying bones corpse (no longer resurrectable).
    pub const BONES: u32 = 0x01;
    /// Always set on a player corpse/bones create block.
    pub const UNK2: u32 = 0x04;
    /// The dead player had their helm hidden, so the corpse hides it too.
    pub const HIDE_HELM: u32 = 0x08;
    /// The dead player had their cloak hidden, so the corpse hides it too.
    pub const HIDE_CLOAK: u32 = 0x10;
    /// In a battleground, marks a corpse the enemy can strip the insignia from.
    pub const LOOTABLE: u32 = 0x20;

    /// The `CORPSE_FIELD_FLAGS` a fresh resurrectable body gets: always `UNK2`, the owner's
    /// hide-helm/hide-cloak display toggles carried over so the corpse renders like the player did,
    /// and `LOOTABLE` in a battleground so the enemy can strip the insignia.
    /// upstream: `Player::CreateCorpse` — the flags block.
    #[must_use]
    pub fn on_death(player_flags: u32, battleground: bool) -> u32 {
        let mut flags = UNK2;
        if player_flags & super::PLAYER_FLAGS_HIDE_HELM != 0 {
            flags |= HIDE_HELM;
        }
        if player_flags & super::PLAYER_FLAGS_HIDE_CLOAK != 0 {
            flags |= HIDE_CLOAK;
        }
        if battleground {
            flags |= LOOTABLE;
        }
        flags
    }
}

/// `CORPSE_DYNFLAG_*`. upstream: Corpse.h `CorpseDynFlags`.
pub mod corpse_dynflag {
    /// The bones currently hold lootable insignia.
    pub const LOOTABLE: u32 = 0x0001;
}

/// The `gameobject_template.type` kinds the world interacts with.
/// upstream: GameObject.h (`GameobjectTypes`)
pub mod go_type {
    /// A generic object that still carries the activate/sparkle dyn flags on create.
    pub const GENERIC: u8 = 5;
    /// Opens and closes (`data0` startOpen, `data2` autoCloseTime).
    pub const DOOR: u8 = 0;
    /// Like a door, plus a linked trap (`data3`).
    pub const BUTTON: u8 = 1;
    /// Lootable container (`data1` loot id).
    pub const CHEST: u8 = 3;
    /// Casts `data3` on whoever steps inside `data2 / 2` yards.
    pub const TRAP: u8 = 6;
    /// Seats the user (`data0` slots, `data1` height).
    pub const CHAIR: u8 = 7;
    /// Enables casts requiring focus `data0` within `data1` yards.
    pub const SPELL_FOCUS: u8 = 8;
    /// Quest-use object.
    pub const GOOBER: u8 = 10;
    /// Quest-starting objects (wanted posters).
    pub const QUESTGIVER: u8 = 2;
    /// A path-following transport (elevator, tram); `data0` is the stop pause. upstream:
    /// `GAMEOBJECT_TYPE_TRANSPORT`.
    pub const TRANSPORT: u8 = 11;
    /// A big moving transport (boat, zeppelin) the client animates from its taxi path. Together
    /// with [`TRANSPORT`] this is `GameObject::IsTransport()`, the type pair whose create block
    /// carries no `GAMEOBJECT_DYN_FLAGS`. upstream: `GAMEOBJECT_TYPE_MO_TRANSPORT`.
    pub const MO_TRANSPORT: u8 = 15;
    /// A cinematic camera: plays `data0` (`cinematicId`) and starts `data2` (`eventID`) on use.
    /// upstream: `GAMEOBJECT_TYPE_CAMERA`.
    pub const CAMERA: u8 = 13;
    /// The fishing bobber.
    pub const FISHINGNODE: u8 = 17;
    /// A fishing-hole pool: when a bobber lands near one, the catch rolls the hole's `data1` loot id
    /// (from the gameobject loot store) and the hole depletes after `data2`..`data3` successful opens.
    /// `data0` = proximity radius, `data4` = lock id. upstream: `GAMEOBJECT_TYPE_FISHINGHOLE`.
    pub const FISHINGHOLE: u8 = 25;
    /// A dungeon meeting stone: summons a grouped, level-valid selected player (spell 23598).
    /// `data0`/`data1` = min/max level. upstream: `GAMEOBJECT_TYPE_MEETINGSTONE`.
    pub const MEETINGSTONE: u8 = 23;
    /// A mailbox (the client opens its own mail UI on use). upstream: `GAMEOBJECT_TYPE_MAILBOX`.
    pub const MAILBOX: u8 = 19;
    /// Casts a spell on the user (city portals, soulwells, quest portal stones). `data0` = spell.
    /// upstream: `GAMEOBJECT_TYPE_SPELLCASTER`.
    pub const SPELLCASTER: u8 = 22;
    /// An outdoor-pvp capture point (EP tower banners): the client-driven slider whose
    /// `data[]` carries the capture parameters. upstream: `GAMEOBJECT_TYPE_CAPTURE_POINT`.
    pub const CAPTURE_POINT: u8 = 29;
    /// A summoning ritual (Warlock Ritual of Summoning/Souls): participants accumulate by clicking
    /// until `data0` is reached, then `data1` is cast on the target. upstream:
    /// `GAMEOBJECT_TYPE_SUMMONING_RITUAL`.
    pub const SUMMONING_RITUAL: u8 = 18;
    /// An innkeeper's hearth binder. upstream: `GAMEOBJECT_TYPE_BINDER`.
    pub const BINDER: u8 = 4;
    /// A readable object (plaques, signposts). upstream: `GAMEOBJECT_TYPE_TEXT`.
    pub const TEXT: u8 = 9;
    /// A periodic area-damage field. upstream: `GAMEOBJECT_TYPE_AREADAMAGE`.
    pub const AREADAMAGE: u8 = 12;
    /// A battleground flag in its home stand (the WSG bases). upstream:
    /// `GAMEOBJECT_TYPE_FLAGSTAND`.
    pub const FLAGSTAND: u8 = 24;
    /// A battleground flag dropped on the ground, spawned at runtime rather than from the
    /// `gameobject` table. upstream: `GAMEOBJECT_TYPE_FLAGDROP`.
    pub const FLAGDROP: u8 = 26;
    /// A mini-game board (unused by 1.12 content). upstream: `GAMEOBJECT_TYPE_MINI_GAME`.
    pub const MINI_GAME: u8 = 27;
}

/// `GAMEOBJECT_STATE` open (doors swing visibly open at this value).
pub const GO_STATE_ACTIVE: u8 = 0;
/// `GAMEOBJECT_STATE` closed/ready.
pub const GO_STATE_READY: u8 = 1;

/// A game object spawned in the world: chests, doors, quest objects, herbs, ….
///
/// upstream: `GameObject::Create` + `gameobject`/`gameobject_template`.
#[derive(Debug, Clone)]
pub struct GameObject {
    /// The object's guid (high part [`HighGuid::GameObject`], entry-bearing like creatures).
    pub guid: ObjectGuid,
    /// `gameobject_template` entry id.
    pub entry: u32,
    /// Spawn position.
    pub position: Position,
    /// Rotation quaternion (`gameobject.rotation0..3`; 2/3 default to sin/cos of the facing).
    pub rotation: [f32; 4],
    /// Model (`gameobject_template.displayid`).
    pub display_id: u32,
    /// `GAMEOBJECT_TYPE_*` (3 chest, 10 goober, …).
    pub go_type: u8,
    /// Faction template id.
    pub faction: u32,
    /// `GO_FLAG_*` bits.
    pub flags: u32,
    /// Model scale.
    pub size: f32,
    /// Type-specific data (`data0..23`; chest: `data1` = loot id, goober: `data1` = quest id).
    pub data: [u32; 24],
    /// `GAMEOBJECT_STATE`: the door/button start-open default, overridden by a
    /// `gameobject_addon.state` row (when not `-1`).
    pub state: u8,
    /// `GAMEOBJECT_BYTES_1` animation frame (`gameobject_addon.animprogress`, default 100).
    pub anim_progress: u8,
    /// `GAMEOBJECT_LEVEL` (what `GameObject::GetLevel` answers): `0` for a world spawn; a
    /// spell-summoned object (an object slot's trap or standard, a trans-door portal or campfire)
    /// takes its caster's level. A `GAMEOBJECT_TYPE_TRANSPORT` carries its stop pause in this
    /// field instead, written from `data0` at create.
    ///
    /// upstream: classic/src/game/Entities/GameObject.h `GameObject::GetLevel` (:789), set by
    /// classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonObject` (:4774) and
    /// `Spell::EffectTransmitted` (:5402)
    pub level: u32,
    /// Stealthed/invisible traps are never revealed to clients.
    pub hidden: bool,
    /// An always-resident object (`gameobject_template.extraflags` &
    /// `GAMEOBJECT_EXTRA_FLAG_ACTIVE` 0x1000): its grid is loaded at map creation and pinned, so
    /// the object exists whether or not anyone is near it. 7 templates over 6 spawns carry the bit
    /// in this content DB.
    ///
    /// Read through [`load_active_gameobject_entries`], not off the spawn row: the checked spawn
    /// query does not select `extraflags` and the offline `.sqlx` cache is pinned.
    ///
    /// upstream: classic/src/game/Entities/GameObject.h `GAMEOBJECT_EXTRA_FLAG_ACTIVE`, read by
    /// `ObjectMgr::LoadGameObjects` into `m_activeGameObjects` and by `GameObject::AddToWorld`.
    pub active: bool,
    /// Respawn delay after use/despawn, in seconds.
    pub respawn_secs: u32,
    /// For a script-spawned object (negative `spawntimesecs`), how long it stays up once a
    /// `SCRIPT_COMMAND_RESPAWN_GAMEOBJECT` activates it; `None` for an ordinary object spawned at
    /// world load. Such an object starts dormant (not at world load) and despawns back to dormant
    /// after this many seconds. upstream: `GameObjectData` (negative `spawntimesecs` →
    /// `m_spawnedByDefault = false`, up-time `= -spawntimesecs`).
    pub script_spawn_secs: Option<u32>,
}

/// A live entity present on a map: a player or a creature.
// `Player` is legitimately the largest variant; boxing it would add an allocation per entity and
// churn hundreds of `Entity::Player(..)` match sites for a marginal size win, so we accept the gap.
#[expect(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Entity {
    /// A logged-in player.
    Player(Player),
    /// A spawned creature.
    Creature(Creature),
    /// A spawned game object.
    GameObject(GameObject),
}

impl Entity {
    /// The entity's object guid.
    #[must_use]
    pub fn guid(&self) -> ObjectGuid {
        match self {
            Entity::Player(player) => player.guid,
            Entity::Creature(creature) => creature.guid,
            Entity::GameObject(object) => object.guid,
        }
    }

    /// The entity's current position.
    #[must_use]
    pub fn position(&self) -> Position {
        match self {
            Entity::Player(player) => player.position,
            Entity::Creature(creature) => creature.position,
            Entity::GameObject(object) => object.position,
        }
    }

    /// Whether this entity is a player (an observer with a connection), as opposed to a creature.
    #[must_use]
    pub fn is_player(&self) -> bool {
        matches!(self, Entity::Player(_))
    }

    /// The entity's `UNIT_FIELD_FLAGS`. `GameObject`s carry none (`0`).
    #[must_use]
    pub fn unit_flags(&self) -> u32 {
        match self {
            Entity::Player(player) => player.unit_flags,
            Entity::Creature(creature) => creature.unit_flags,
            Entity::GameObject(_) => 0,
        }
    }

    /// The entity's current health.
    #[must_use]
    pub fn health(&self) -> u32 {
        match self {
            Entity::Player(player) => player.health,
            Entity::Creature(creature) => creature.health,
            // Game objects have no vitals; destructible buildings do not exist on vanilla.
            Entity::GameObject(_) => 0,
        }
    }

    /// The entity's maximum health.
    #[must_use]
    pub fn max_health(&self) -> u32 {
        match self {
            Entity::Player(player) => player.max_health,
            Entity::Creature(creature) => creature.max_health,
            Entity::GameObject(_) => 0,
        }
    }

    /// Whether the entity counts as alive.
    ///
    /// upstream: `Unit::IsAlive` is death-state based, not health-based — a released player ghost
    /// has health 1 but is DEAD. Creatures cannot be ghosts, so they reduce to the health test;
    /// game objects have no vitals and are never "alive".
    #[must_use]
    pub fn is_alive(&self) -> bool {
        match self {
            Entity::Player(player) => !player.is_dead(),
            Entity::Creature(creature) => creature.health > 0,
            Entity::GameObject(_) => false,
        }
    }

    /// The entity's current primary power (mana for casters). A creature carries a single mana
    /// pool that is never depleted in our model, so its current value equals its maximum.
    #[must_use]
    pub fn power(&self) -> u32 {
        match self {
            Entity::Player(player) => player.power,
            Entity::Creature(creature) => creature.mana,
            Entity::GameObject(_) => 0,
        }
    }

    /// The entity's maximum primary power (mana for casters). `0` for a non-caster creature
    /// (`creature_template.minlevelmana == 0`), which reads as "no mana".
    #[must_use]
    pub fn max_power(&self) -> u32 {
        match self {
            Entity::Player(player) => player.max_power,
            Entity::Creature(creature) => creature.mana,
            Entity::GameObject(_) => 0,
        }
    }

    /// Sets the entity's current health.
    pub fn set_health(&mut self, health: u32) {
        match self {
            Entity::Player(player) => player.health = health,
            Entity::Creature(creature) => creature.health = health,
            Entity::GameObject(_) => {}
        }
    }

    /// Moves the entity to a new position.
    pub fn set_position(&mut self, position: Position) {
        match self {
            Entity::Player(player) => player.position = position,
            Entity::Creature(creature) => creature.position = position,
            Entity::GameObject(object) => object.position = position,
        }
    }
}

/// An error loading a player.
#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    /// A database query failed.
    #[error("querying the database")]
    Query(#[from] sqlx::Error),
    /// A stored value does not fit the wire-facing width it must convert to.
    #[error("character field `{field}` value {value} is out of range")]
    OutOfRange {
        /// The offending field.
        field: &'static str,
        /// The offending value.
        value: i64,
        /// The conversion error.
        #[source]
        source: std::num::TryFromIntError,
    },
    /// The character exists but a required stats row is missing (corrupt/incomplete content data).
    #[error(
        "no {table} row for the character's race/class/level (race {race}, class {class}, level {level})"
    )]
    MissingStats {
        /// The stats table that lacked a row.
        table: &'static str,
        /// Character race.
        race: u8,
        /// Character class.
        class: u8,
        /// Character level.
        level: u8,
    },
    /// An item references an `item_template` entry that does not exist.
    #[error("no item_template row for entry {entry}")]
    MissingItem {
        /// The missing entry id.
        entry: u32,
    },
}

/// Loads one of an account's characters as a live [`Player`], resolving its level-based vitals and
/// stats from the content tables.
///
/// Scoping the load to `account_id` ensures a session can only enter the world as its own character.
/// The vanilla gold ceiling: the largest legal coinage value (`0x7FFFFFFF - 1`, the largest positive
/// `int32` minus one). A money gain clamps here. upstream: `MAX_MONEY_AMOUNT` (`Player.h`).
pub const MAX_MONEY_AMOUNT: u32 = 0x7FFF_FFFE;

/// Applies a signed copper `delta` to `money`, clamping the result to `0..=MAX_MONEY_AMOUNT` — the
/// single money-mutation rule. A gain that would exceed the cap pins at the cap (so the signed
/// `PLAYER_FIELD_COINAGE` wire field never overflows `i32`); a loss floors at zero. upstream:
/// `Player::ModifyMoney` / `SetMoney`.
#[must_use]
pub fn modify_money(money: u32, delta: i64) -> u32 {
    let result = (i64::from(money) + delta).clamp(0, i64::from(MAX_MONEY_AMOUNT));
    u32::try_from(result).unwrap_or(0)
}

/// Loads a character's owned items, joined to `item_template` for slot type and weapon damage.
// The length is the per-column field mapping (stats/resistances), not control-flow complexity.
/// Records a finished battleground for the operator-facing `pvpstats_battlegrounds` log. Nothing in
/// the server reads it back — it exists for out-of-game reporting, which is why it is behind
/// `Battleground.ScoreStatistics`.
///
/// upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::EndBattleGround`'s
/// `INSERT INTO pvpstats_battlegrounds (id, winner_team, bracket_id, type, date)`
///
/// # Errors
/// Returns [`LoadError`] if the insert fails.
pub async fn record_battleground_result(
    pool: &PgPool,
    _instance_id: u32,
    winner_team: u8,
    bracket_id: u8,
    bg_type: u8,
    scores: &[(u32, crate::bg::BgPlayerScore)],
) -> Result<(), LoadError> {
    let mut tx = pool.begin().await?;
    // Statistics ids are a durable sequence, not the runtime map-instance id (which restarts at
    // one on every boot). upstream: `SELECT MAX(id)` immediately before the two insert loops.
    sqlx::query!("LOCK TABLE vanilla.pvpstats_battlegrounds IN EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    let battleground_id = sqlx::query_scalar!(
        r#"SELECT COALESCE(MAX(id), 0) + 1 AS "id!" FROM vanilla.pvpstats_battlegrounds"#,
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO vanilla.pvpstats_battlegrounds (id, winner_team, bracket_id, type) \
         VALUES ($1, $2, $3, $4)",
        battleground_id,
        i16::from(winner_team),
        i16::from(bracket_id),
        i16::from(bg_type),
    )
    .execute(&mut *tx)
    .await?;
    for &(character_guid, score) in scores {
        let attrs = score.extra.fields();
        sqlx::query!(
            "INSERT INTO vanilla.pvpstats_players \
             (battleground_id, character_guid, score_killing_blows, score_deaths, \
              score_honorable_kills, score_bonus_honor, score_damage_done, score_healing_done, \
              attr_1, attr_2, attr_3, attr_4, attr_5) \
             VALUES ($1, $2, $3, $4, $5, $6, 0, 0, $7, $8, $9, $10, $11)",
            battleground_id,
            i32::try_from(character_guid).unwrap_or(0),
            i32::try_from(score.killing_blows).unwrap_or(i32::MAX),
            i32::try_from(score.deaths).unwrap_or(i32::MAX),
            i32::try_from(score.honorable_kills).unwrap_or(i32::MAX),
            i32::try_from(score.bonus_honor).unwrap_or(i32::MAX),
            i32::try_from(attrs.first().copied().unwrap_or(0)).unwrap_or(i32::MAX),
            i32::try_from(attrs.get(1).copied().unwrap_or(0)).unwrap_or(i32::MAX),
            i32::try_from(attrs.get(2).copied().unwrap_or(0)).unwrap_or(i32::MAX),
            i32::try_from(attrs.get(3).copied().unwrap_or(0)).unwrap_or(i32::MAX),
            i32::try_from(attrs.get(4).copied().unwrap_or(0)).unwrap_or(i32::MAX),
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// How many help tickets are currently waiting on a GM — the `open` count the ticket MOTD reports
/// to a staff account at login. Resolved and closed rows are history and are not counted.
///
/// upstream: classic/src/game/GMTickets/GMTicketMgr.cpp `m_currentTicketCountOpen`, printed by
/// `GMTicketMgr::ShowMOTD` (`LANG_TICKET_MOTD_SYSTEM_STATS_OPEN`)
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn open_gm_ticket_count(pool: &PgPool) -> Result<i64, LoadError> {
    let open = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!" FROM vanilla.gm_ticket
           WHERE status NOT IN ('resolved', 'closed')"#,
    )
    .fetch_one(pool)
    .await?;
    Ok(open)
}

/// Detaches an item from a sender's inventory into the mail system: removes its
/// `character_inventory` row (it leaves their bags) and reassigns its `owner_guid` to the receiver,
/// leaving the `item_instance` intact until the receiver takes it. upstream: the
/// `DeleteFromInventoryDB` + `UPDATE item_instance SET owner_guid` of `HandleSendMail`.
///
/// # Errors
/// Returns [`LoadError`] if either statement fails.
pub async fn detach_item_to_mail(
    pool: &PgPool,
    item_guid: u32,
    receiver: u32,
) -> Result<(), LoadError> {
    let item_guid = i32::try_from(item_guid).unwrap_or(0);
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "DELETE FROM vanilla.character_inventory WHERE item_guid = $1",
        item_guid,
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "UPDATE vanilla.item_instance SET owner_guid = $1 WHERE item_guid = $2",
        i32::try_from(receiver).unwrap_or(0),
        item_guid,
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Reassigns a mail attachment's `owner_guid` to a new owner when an expired mail is returned to its
/// sender. The item never had a `character_inventory` row (it lives in the mail), so only the
/// `item_instance` ownership moves. upstream: the `UPDATE item_instance SET owner_guid` of the
/// return branch in `ObjectMgr::ReturnOrDeleteOldMails`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn reassign_mail_item_owner(
    pool: &PgPool,
    item_guid: u32,
    new_owner: u32,
) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.item_instance SET owner_guid = $1 WHERE item_guid = $2",
        i32::try_from(new_owner).unwrap_or(0),
        i32::try_from(item_guid).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The active power resource a class uses.
///
/// upstream: classic `Player::SetPowerType` by class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerKind {
    /// Mana (casters and hybrids).
    Mana,
    /// Rage (warriors; starts empty, capped at 1000 raw = 100 displayed).
    Rage,
    /// Energy (rogues; starts full at 100).
    Energy,
}

/// The power resource for a class id.
#[must_use]
pub fn power_kind(class: u8) -> PowerKind {
    match class {
        1 => PowerKind::Rage,   // warrior
        4 => PowerKind::Energy, // rogue
        _ => PowerKind::Mana,
    }
}

/// The `Powers` id a shapeshift form switches its wearer to — energy for Cat Form, rage for Bear
/// and Dire Bear Form — or `None` for every form that keeps the class pool (the warrior stances
/// are rage, which is already a warrior's class pool).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::InitDataForForm` (:17452-17469)
#[must_use]
pub const fn shapeshift_power_id(form: u8) -> Option<i32> {
    match form {
        FORM_CAT => Some(power_id(PowerKind::Energy)),
        FORM_BEAR | FORM_DIREBEAR => Some(power_id(PowerKind::Rage)),
        _ => None,
    }
}

/// The base attack time (ms) a feral form sets on both hands — 1000 for Cat Form, 2500 for Bear and
/// Dire Bear — or `None` for a form that keeps the weapon's own. These are exactly the forms
/// `IsAttackSpeedOverridenShapeShift` names, so the same `Some` also means "the swing does not use
/// the weapon's damage".
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::InitDataForForm` (:17452-17465) +
/// classic/src/game/Entities/Unit.cpp `Unit::IsAttackSpeedOverridenShapeShift` (:10889)
#[must_use]
pub const fn form_attack_time_ms(form: u8) -> Option<u32> {
    match form {
        FORM_CAT => Some(1000),
        FORM_BEAR | FORM_DIREBEAR => Some(2500),
        _ => None,
    }
}

/// The weapon-damage range a feral form swings for in place of the held weapon's:
/// `lvl * 0.85 * speed .. lvl * 1.25 * speed`, with the level capped at 60.
///
/// upstream: classic/src/game/Entities/StatSystem.cpp `Player::CalculateMinMaxDamage` (:330-338)
#[must_use]
pub fn feral_weapon_damage(level: u8, att_speed: f32) -> (f32, f32) {
    let lvl = f32::from(level.min(60));
    (lvl * 0.85 * att_speed, lvl * 1.25 * att_speed)
}

/// `FORM_CAT`. upstream: classic/src/game/Spells/SpellDefines.h `ShapeshiftForm`.
const FORM_CAT: u8 = 0x01;
/// `FORM_BEAR`. upstream: classic/src/game/Spells/SpellDefines.h `ShapeshiftForm`.
const FORM_BEAR: u8 = 0x05;
/// `FORM_DIREBEAR`. upstream: classic/src/game/Spells/SpellDefines.h `ShapeshiftForm`.
const FORM_DIREBEAR: u8 = 0x08;

/// `POWER_RAGE_DEFAULT` — the rage ceiling `GetCreatePowers` hands every player, class-independent.
/// upstream: classic/src/game/Entities/Unit.h (:1011) + `Unit::GetCreatePowers` (Unit.cpp:9704).
pub const POWER_RAGE_DEFAULT: u32 = 1_000;
/// `POWER_ENERGY_DEFAULT` — the energy ceiling, likewise class-independent.
/// upstream: classic/src/game/Entities/Unit.h (:1012) + `Unit::GetCreatePowers` (Unit.cpp:9706).
pub const POWER_ENERGY_DEFAULT: u32 = 100;

/// The `Powers` id a pool carries in an `EffectMiscValue` and on the wire: mana 0, rage 1, energy 3.
/// upstream: classic/src/game/Globals/SharedDefines.h `enum Powers` (:139-147).
#[must_use]
pub const fn power_id(kind: PowerKind) -> i32 {
    match kind {
        PowerKind::Mana => 0,
        PowerKind::Rage => 1,
        PowerKind::Energy => 3,
    }
}

/// The max-vital bonus a stat grants: the first 20 points count 1:1, the rest `per_point` each.
///
/// upstream: classic/src/game/Entities/StatSystem.cpp (`GetHealthBonusFromStamina`,
/// `GetManaBonusFromIntellect` — `per_point` 10 for stamina→health, 15 for intellect→mana).
#[must_use]
pub fn stat_bonus(stat: u32, per_point: u32) -> u32 {
    let base = stat.min(20);
    base + (stat - base) * per_point
}

/// Narrows a `smallint` column into the `u8` the wire uses.
pub(crate) fn byte(value: i16, field: &'static str) -> Result<u8, LoadError> {
    u8::try_from(value).map_err(|source| LoadError::OutOfRange {
        field,
        value: i64::from(value),
        source,
    })
}

/// Narrows a `smallint` column into a `u16` (rejecting negatives).
pub(crate) fn short(value: i16, field: &'static str) -> Result<u16, LoadError> {
    u16::try_from(value).map_err(|source| LoadError::OutOfRange {
        field,
        value: i64::from(value),
        source,
    })
}

/// Narrows a `smallint` column into a `u32` count/attribute (rejecting negatives).
pub(crate) fn count16(value: i16, field: &'static str) -> Result<u32, LoadError> {
    u32::try_from(value).map_err(|source| LoadError::OutOfRange {
        field,
        value: i64::from(value),
        source,
    })
}

/// Narrows an `integer` column into a `u32` (rejecting negatives).
pub(crate) fn count(value: i32, field: &'static str) -> Result<u32, LoadError> {
    u32::try_from(value).map_err(|source| LoadError::OutOfRange {
        field,
        value: i64::from(value),
        source,
    })
}

/// Narrows a `bigint` column into a `u32` (rejecting negatives / overflow).
pub(crate) fn count_i64(value: i64, field: &'static str) -> Result<u32, LoadError> {
    u32::try_from(value).map_err(|source| LoadError::OutOfRange {
        field,
        value,
        source,
    })
}

#[cfg(test)]
mod tests {
    use rand::SeedableRng;

    use super::*;

    /// Every bit of the reference's "Apply `at_login` requests" block, and only those. The bit
    /// VALUES matter as much as the set: `at_login` is a stored column, so a constant off by one
    /// bit reads a neighbouring request — 0x08 in particular is the post-3.x `AT_LOGIN_CUSTOMIZE`,
    /// commented out in classic, and taxinodes is 0x40.
    ///
    /// `AT_LOGIN_RENAME` (0x01) stays out: upstream pays it in `HandleCharRenameOpcode`, not at
    /// login, and so does this port (`character::rename`). Consuming it here would silently drop a
    /// pending rename the character screen still owes the player.
    ///
    /// upstream: classic/src/game/Entities/Player.h `AtLoginFlags` (:498-508) +
    /// classic/src/game/Entities/CharacterHandler.cpp `WorldSession::HandlePlayerLogin` (:901-935)
    #[test]
    fn a_login_pays_off_every_at_login_request_except_the_pending_rename() {
        // Arrange / Act / Assert — the enum values, by number.
        assert_eq!(AT_LOGIN_RESET_SPELLS, 0x02);
        assert_eq!(AT_LOGIN_RESET_TALENTS, 0x04);
        assert_eq!(AT_LOGIN_FIRST, 0x20);
        assert_eq!(AT_LOGIN_RESET_TAXINODES, 0x40);
        assert_eq!(AT_LOGIN_ADD_BG_DESERTER, 0x80);

        assert_eq!(at_login_flags_paid_on_login(0), 0);
        for bit in [
            AT_LOGIN_RESET_SPELLS,
            AT_LOGIN_RESET_TALENTS,
            AT_LOGIN_ADD_BG_DESERTER,
            AT_LOGIN_RESET_TAXINODES,
            AT_LOGIN_FIRST,
        ] {
            assert_eq!(
                at_login_flags_paid_on_login(bit),
                bit,
                "bit {bit:#04x} is one of the login block's requests"
            );
        }
        let all = AT_LOGIN_RESET_SPELLS
            | AT_LOGIN_RESET_TALENTS
            | AT_LOGIN_ADD_BG_DESERTER
            | AT_LOGIN_RESET_TAXINODES
            | AT_LOGIN_FIRST;
        assert_eq!(at_login_flags_paid_on_login(all), all);
        // A pending rename survives the login untouched, and so does the post-3.x 0x08/0x10 space
        // classic never sets.
        assert_eq!(at_login_flags_paid_on_login(0x01), 0);
        assert_eq!(at_login_flags_paid_on_login(0x08 | 0x10), 0);
        assert_eq!(at_login_flags_paid_on_login(all | 0x01), all);
    }

    #[test]
    fn a_corpse_older_than_three_days_is_stale() {
        // Arrange: now, and a corpse that died three days and one second ago.
        let now = 1_000_000_000;
        let died = now - CORPSE_RESURRECTABLE_LIFETIME_SECS - 1;

        // Act / Assert
        assert!(corpse_is_stale(died, now));
    }

    #[test]
    fn a_corpse_younger_than_three_days_is_not_stale() {
        // Arrange: a corpse that died one hour ago.
        let now = 1_000_000_000;
        let died = now - 3600;

        // Act / Assert
        assert!(!corpse_is_stale(died, now));
    }

    #[test]
    fn corpse_flags_carry_the_owners_hidden_helm_and_cloak() {
        // Arrange: a player who hid both display slots, dying outside a battleground.
        let player_flags = PLAYER_FLAGS_HIDE_HELM | PLAYER_FLAGS_HIDE_CLOAK;

        // Act
        let flags = corpse_flag::on_death(player_flags, false);

        // Assert: UNK2 plus both hide toggles, no battleground lootable bit.
        assert_eq!(
            flags,
            corpse_flag::UNK2 | corpse_flag::HIDE_HELM | corpse_flag::HIDE_CLOAK,
            "the corpse must render helm/cloak-hidden like its owner did"
        );
    }

    #[test]
    fn persistent_player_flags_strips_transient_session_bits_and_keeps_persistent_ones() {
        let persistent = PLAYER_FLAGS_GHOST
            | PLAYER_FLAGS_RESTING
            | PLAYER_FLAGS_PVP_DESIRED
            | PLAYER_FLAGS_HIDE_HELM
            | PLAYER_FLAGS_HIDE_CLOAK;
        let transient = PLAYER_FLAGS_GROUP_LEADER
            | PLAYER_FLAGS_AFK
            | PLAYER_FLAGS_DND
            | PLAYER_FLAGS_FFA_PVP
            | PLAYER_FLAGS_CONTESTED_PVP;

        assert_eq!(persistent_player_flags(persistent | transient), persistent);
        assert_eq!(
            persistent_player_flags(PLAYER_FLAGS_RESTING | PLAYER_FLAGS_AFK),
            PLAYER_FLAGS_RESTING
        );
    }

    #[test]
    fn corpse_equipment_round_trips_through_the_bytea_encoding() {
        // Arrange: a worn-gear snapshot with several slots set.
        let equipment = vec![
            (0u8, 0x04d2_u32 | (5u32 << 24)),
            (4, 9876),
            (16, 0xABCD_1234),
        ];

        // Act
        let bytes = encode_corpse_equipment(&equipment);
        let decoded = decode_corpse_equipment(&bytes);

        // Assert
        assert_eq!(decoded, equipment);
    }

    #[test]
    fn corpse_equipment_decode_ignores_a_trailing_partial_record() {
        // Arrange: one valid 5-byte record plus 3 stray bytes (a corrupt tail).
        let mut bytes = encode_corpse_equipment(&[(2u8, 42u32)]);
        bytes.extend_from_slice(&[0xFF, 0xFF, 0xFF]);

        // Act
        let decoded = decode_corpse_equipment(&bytes);

        // Assert: only the complete record survives.
        assert_eq!(decoded, vec![(2, 42)]);
    }

    #[test]
    fn reputation_rank_enemy_is_only_hostile() {
        // Only a hostile reaction reads as an enemy (`IsEnemy` is `reaction < REP_UNFRIENDLY`).
        assert!(ReputationRank::Hostile.is_enemy());
        assert!(!ReputationRank::Unfriendly.is_enemy());
        assert!(!ReputationRank::Neutral.is_enemy());
        assert!(!ReputationRank::Friendly.is_enemy());
    }

    #[test]
    fn skill_effective_value_sums_base_and_bonuses() {
        // Arrange: a trained skill with both a temporary and a permanent buff.
        let rank = SkillRank {
            skill: 356,
            value: 150,
            max: 225,
            temp_bonus: 30,
            perm_bonus: 10,
        };

        // Act
        let effective = rank.effective_value();

        // Assert: checks see base + temp + perm (the buffed fishing skill).
        assert_eq!(effective, 190);
    }

    #[test]
    fn skill_effective_value_floors_at_zero() {
        // Arrange: a debuff larger than the trained value (a Forsaken-skill-style negative bonus).
        let rank = SkillRank {
            skill: 43,
            value: 5,
            max: 300,
            temp_bonus: -100,
            perm_bonus: 0,
        };

        // Act
        let effective = rank.effective_value();

        // Assert: never reads below zero.
        assert_eq!(effective, 0);
    }

    #[test]
    fn zone_limited_item_destroyed_when_area_differs() {
        // Arrange: an AV beacon bound to zone 2597 (Alterac Valley).
        let mut item = OwnedItem::test_dummy(1);
        item.area = 2597;
        item.map = 0;

        // Act / Assert: kept in its zone, destroyed in any other.
        assert!(!item.is_limited_to_another_map_or_zone(30, 2597));
        assert!(item.is_limited_to_another_map_or_zone(30, 1));
    }

    #[test]
    fn unbound_item_is_never_zone_limited() {
        // Arrange: an ordinary item with no Area/Map binding.
        let item = OwnedItem::test_dummy(1);

        // Act / Assert: it survives any zone/map change.
        assert!(!item.is_limited_to_another_map_or_zone(1, 1));
        assert!(!item.is_limited_to_another_map_or_zone(571, 4197));
    }

    #[test]
    fn reputation_rank_friend_is_only_friendly() {
        // Only a friendly-or-better reaction reads as a friend (`IsFriend` is `reaction > REP_NEUTRAL`).
        assert!(ReputationRank::Friendly.is_friend());
        assert!(!ReputationRank::Neutral.is_friend());
        assert!(!ReputationRank::Unfriendly.is_friend());
        assert!(!ReputationRank::Hostile.is_friend());
    }

    #[test]
    fn conditional_spawn_picks_the_alliance_entry_for_an_alliance_instance() {
        // Arrange
        let spawn = ConditionalSpawn {
            entry_alliance: 100,
            entry_horde: 200,
        };

        // Act
        let entry = spawn.entry_for(Some(crate::bg_wsg::Team::Alliance));

        // Assert
        assert_eq!(entry, Some(100));
    }

    #[test]
    fn static_flags_translate_to_unit_flags_runtime_state_and_aoi() {
        use crate::maps::VisibilityDistanceType;
        // Arrange: IMMUNE_TO_PC | IMMUNE_TO_NPC | SESSILE | UNINTERACTIBLE | NO_MELEE_FLEE | UNKILLABLE
        // in staticflags1, GIGANTIC_AOI in staticflags3.
        let mut creature = Creature::test_dummy();
        creature.static_flags = [
            0x0000_0008 | 0x0000_0020 | 0x0000_0040 | 0x0000_0100 | 0x0000_0200 | 0x0010_0000,
            0,
            0x0000_0400,
            0,
        ];

        // Act
        let effects = creature.static_flag_effects();

        // Assert: immune-to-player (0x100) + immune-to-npc (0x200) + uninteractible (0x02000000).
        assert_eq!(effects.unit_flags, 0x0100 | 0x0200 | 0x0200_0000);
        assert!(effects.unkillable);
        assert!(effects.sessile);
        assert!(effects.no_melee);
        assert_eq!(
            effects.visibility_override,
            Some(VisibilityDistanceType::Gigantic)
        );
    }

    #[test]
    fn infinite_aoi_wins_over_large_aoi() {
        use crate::maps::VisibilityDistanceType;
        // Arrange: LARGE_AOI (staticflags1 bit 31) and INFINITE_AOI (staticflags3 bit 11) both set.
        let mut creature = Creature::test_dummy();
        creature.static_flags = [0x8000_0000, 0, 0x0000_0800, 0];

        // Act / Assert: INFINITE takes precedence.
        assert_eq!(
            creature.static_flag_effects().visibility_override,
            Some(VisibilityDistanceType::Infinite)
        );
    }

    #[test]
    fn no_static_flags_means_no_effects() {
        // Arrange / Act
        let effects = Creature::test_dummy().static_flag_effects();

        // Assert
        assert_eq!(effects, StaticFlagEffects::default());
    }

    #[test]
    fn staticflags2_translates_wounded_and_skill_opt_outs() {
        // Arrange: NO_WOUNDED_SLOWDOWN (0x40) | NO_SKILL_GAINS (0x40000000) in staticflags2.
        let mut creature = Creature::test_dummy();
        creature.static_flags = [0, 0x0000_0040 | 0x4000_0000, 0, 0];

        // Act
        let effects = creature.static_flag_effects();

        // Assert
        assert!(effects.no_wounded_slowdown);
        assert!(effects.no_weapon_skill_gain);
    }

    #[test]
    fn conditional_spawn_picks_the_horde_entry_for_a_horde_instance() {
        // Arrange
        let spawn = ConditionalSpawn {
            entry_alliance: 100,
            entry_horde: 200,
        };

        // Act
        let entry = spawn.entry_for(Some(crate::bg_wsg::Team::Horde));

        // Assert
        assert_eq!(entry, Some(200));
    }

    #[test]
    fn conditional_spawn_yields_nothing_before_a_team_is_decided() {
        // Arrange
        let spawn = ConditionalSpawn {
            entry_alliance: 100,
            entry_horde: 200,
        };

        // Act: TEAM_NONE — no player has entered the instance yet.
        let entry = spawn.entry_for(None);

        // Assert
        assert_eq!(entry, None);
    }

    #[test]
    fn conditional_spawn_skips_a_faction_with_no_entry() {
        // Arrange: a single-faction (horde-only) conditional spawn.
        let spawn = ConditionalSpawn {
            entry_alliance: 0,
            entry_horde: 200,
        };

        // Act
        let entry = spawn.entry_for(Some(crate::bg_wsg::Team::Alliance));

        // Assert: no Alliance spawn at this point.
        assert_eq!(entry, None);
    }

    #[test]
    fn resolve_creature_scale_keeps_a_positive_template_scale() {
        // Arrange + Act: a non-zero template scale is used verbatim (no DBC lookup).
        let scale = resolve_creature_scale(1.5, 12345, None);

        // Assert
        assert!((scale - 1.5).abs() < f32::EPSILON);
    }

    #[test]
    fn resolve_creature_scale_defaults_to_one_without_a_dbc() {
        // Arrange + Act: a zero template scale with no DBC available falls back to 1.0 (never the
        // invisible zero that the raw stored value would render as).
        let scale = resolve_creature_scale(0.0, 12345, None);

        // Assert
        assert!((scale - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn choose_display_id_falls_back_to_first_model_when_all_probabilities_zero() {
        // Arrange: two models, no probability weights.
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);

        // Act
        let chosen = choose_display_id([(111, 0), (222, 0), (0, 0), (0, 0)], &mut rng);

        // Assert: the first non-zero model is used.
        assert_eq!(chosen, 111);
    }

    #[test]
    fn choose_display_id_only_returns_weighted_models() {
        // Arrange: a 30/70 split between two models.
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);

        // Act / Assert: every roll lands on one of the two configured ids, never a zero slot.
        for _ in 0..1000 {
            let chosen = choose_display_id([(111, 30), (222, 70), (0, 0), (0, 0)], &mut rng);
            assert!(
                chosen == 111 || chosen == 222,
                "rolled an unconfigured id: {chosen}"
            );
        }
    }

    #[test]
    fn resolve_creature_model_uses_defaults_without_model_info() {
        // Arrange: a display id with no `creature_model_info` row.
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);

        // Act
        let (id, bounding, reach, _) = resolve_creature_model(444, None, None, &mut rng);

        // Assert: the id is unchanged and the fallback dimensions apply.
        assert_eq!(id, 444);
        assert!((bounding - 0.389).abs() < f32::EPSILON);
        assert!((reach - 1.5).abs() < f32::EPSILON);
    }

    #[test]
    fn resolve_creature_model_only_swaps_to_the_paired_gender_model() {
        // Arrange: a model paired with an opposite-gender display id.
        let info = Some(CreatureModelInfo {
            other_gender: 555,
            bounding_radius: 1.0,
            combat_reach: 2.0,
            gender: 0,
        });
        let mut rng = rand::rngs::StdRng::seed_from_u64(3);

        // The paired model's OWN row — different dimensions, which is the point.
        let other = Some(CreatureModelInfo {
            other_gender: 444,
            bounding_radius: 3.0,
            combat_reach: 7.0,
            gender: 1,
        });

        // Act / Assert: every roll yields either the base or its paired model, never anything else,
        // and the dimensions and gender always travel WITH the model that won. Upstream returns
        // `minfo_tmp`, the swapped model's own row, so a swapped creature must not keep the base's
        // reach, and `InitEntry` writes that row's gender.
        let mut swapped = 0;
        for _ in 0..200 {
            let (id, bounding, reach, gender) = resolve_creature_model(444, info, other, &mut rng);
            assert!(id == 444 || id == 555, "swapped to an unpaired id: {id}");
            assert_eq!(
                gender,
                u8::from(id == 555),
                "model {id} carries its own gender"
            );
            let expected = if id == 555 { (3.0, 7.0) } else { (1.0, 2.0) };
            assert!(
                (bounding - expected.0).abs() < f32::EPSILON
                    && (reach - expected.1).abs() < f32::EPSILON,
                "model {id} must carry its own dimensions, got {bounding}/{reach}"
            );
            swapped += u32::from(id == 555);
        }
        assert!(swapped > 0, "the 50% swap must actually fire");

        // A paired id with no row of its own: upstream logs and returns `minfo` ENTIRELY, so the
        // display id reverts too. Swapping the id but keeping the base dimensions would be a third
        // behaviour belonging to neither side.
        for _ in 0..200 {
            let (id, bounding, reach, _) = resolve_creature_model(444, info, None, &mut rng);
            assert_eq!(id, 444, "a missing paired row reverts the id as well");
            assert!((bounding - 1.0).abs() < f32::EPSILON && (reach - 2.0).abs() < f32::EPSILON);
        }
    }

    /// A synthetic account id (valid `i32`) the live test owns, to avoid colliding with real data.
    const TEST_ACCOUNT_ID: u32 = 2_000_000_001;

    #[test]
    fn new_instance_throttle_caps_fresh_copies_but_allows_re_entry() {
        // Arrange: a player who has created the per-hour limit of distinct copies.
        let mut player = Player::test_dummy();
        let now = 1_700_000_000;
        for id in 0..u32::try_from(NEW_INSTANCE_LIMIT_PER_HOUR).expect("limit fits u32") {
            player.add_new_instance_id(id, now);
        }

        // Act / Assert: at the cap, a brand-new copy is refused but a held copy still admits.
        assert!(
            !player.can_enter_new_instance(FRESH_INSTANCE),
            "a sixth fresh copy is over the cap"
        );
        assert!(
            player.can_enter_new_instance(3),
            "re-entering an already-held copy is always allowed"
        );
    }

    #[test]
    fn add_new_instance_id_is_idempotent_per_copy() {
        // Arrange
        let mut player = Player::test_dummy();
        let now = 1_700_000_000;

        // Act: recording the same copy twice must not consume two throttle slots.
        player.add_new_instance_id(7, now);
        player.add_new_instance_id(7, now + NEW_INSTANCE_WINDOW_SECS);

        // Assert
        assert_eq!(player.entered_instances.len(), 1);
    }

    #[test]
    fn broken_equipment_loses_template_enchant_armor_and_resistance_bonuses() {
        let mut player = Player::test_dummy();
        player.stats.strength = 10;
        let mut item = OwnedItem::test_dummy(1);
        item.slot = 0;
        item.max_durability = 100;
        item.durability = 0;
        item.armor = 40;
        item.bonus_stats.stats.strength = 7;
        item.enchant_stats.stats.strength = 3;
        item.enchant_stats.armor = 5;
        item.resistances[1] = 11;
        item.enchant_resistances[1] = 2;
        player.items.push(item);

        assert_eq!(player.equipped_stats().strength, 10);
        assert_eq!(player.equipped_enchant_armor(), 0);
        assert_eq!(player.equipped_resistances(), [0; 6]);
        assert_eq!(
            player.equipped_items().count(),
            1,
            "the broken piece remains equipped"
        );
        assert_eq!(player.active_equipped_items().count(), 0);
    }

    #[test]
    fn prune_entered_instances_drops_only_expired_entries() {
        // Arrange: one entry already expired, one still live.
        let mut player = Player::test_dummy();
        let now = 1_700_000_000;
        player.entered_instances.insert(1, now - 1);
        player
            .entered_instances
            .insert(2, now + NEW_INSTANCE_WINDOW_SECS);

        // Act
        player.prune_entered_instances(now);

        // Assert
        assert!(
            !player.entered_instances.contains_key(&1),
            "expired entry dropped"
        );
        assert!(player.entered_instances.contains_key(&2), "live entry kept");
    }

    #[test]
    fn modify_money_clamps_at_the_gold_cap_and_floors_at_zero() {
        // A gain that would exceed the cap pins at the cap (never overflowing the signed coinage field).
        assert_eq!(modify_money(2_000_000_000, 200_000_000), MAX_MONEY_AMOUNT);
        assert_eq!(modify_money(MAX_MONEY_AMOUNT, 1), MAX_MONEY_AMOUNT);
        // A normal gain adds; a loss subtracts and floors at zero.
        assert_eq!(modify_money(100, 50), 150);
        assert_eq!(modify_money(100, -250), 0);
    }

    #[test]
    fn stat_bonus_is_one_to_one_then_scaled() {
        // The first 20 points count 1:1; the rest scale by `per_point`.
        assert_eq!(stat_bonus(15, 10), 15, "under 20 is 1:1");
        assert_eq!(stat_bonus(20, 10), 20, "exactly 20 is 1:1");
        assert_eq!(stat_bonus(25, 10), 20 + 5 * 10, "stamina: 20 + 5×10 health");
        assert_eq!(stat_bonus(25, 15), 20 + 5 * 15, "intellect: 20 + 5×15 mana");
    }

    #[test]
    fn item_stats_fold_onto_attributes_and_flat_vitals() {
        // Arrange: +10 Agility (type 3), +5 Stamina (type 7), +99 mana (type 0), +50 health (type 1).
        let types = [3, 7, 0, 1, 0, 0, 0, 0, 0, 0];
        let values = [10, 5, 99, 50, 0, 0, 0, 0, 0, 0];

        // Act
        let folded = fold_item_stats(&types, &values);

        // Assert: primary attributes onto stats; flat mana/health onto the vital pools.
        assert_eq!(folded.stats.agility, 10);
        assert_eq!(folded.stats.stamina, 5);
        assert_eq!(folded.stats.strength, 0);
        assert_eq!(folded.mana, 99);
        assert_eq!(folded.health, 50);
    }

    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn loads_a_character_with_level_based_vitals() -> Result<(), anyhow::Error> {
        // Arrange: connect in the `vanilla` schema, ensure the character tables exist, and insert a
        // level-1 human warrior directly (mirroring how character creation persists a fresh row).
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        sqlx::query("CREATE SCHEMA IF NOT EXISTS vanilla")
            .execute(&pool)
            .await?;
        db::CHARACTER_MIGRATIONS.run(&pool).await?;

        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
            % 100_000;
        let name = format!("Wcload{suffix}");
        let guid = sqlx::query_scalar!(
            r#"INSERT INTO vanilla.character
                   (account_id, name, race, class, gender, skin, face, hair_style, hair_color,
                    facial_hair, level, map, zone, position_x, position_y, position_z, orientation)
               VALUES ($1, $2, 1, 1, 0, 0, 0, 0, 0, 0, 1, 0, 12, -8949.95, -132.493, 83.5312, 0)
               RETURNING guid AS "guid!""#,
            i32::try_from(TEST_ACCOUNT_ID)?,
            &name,
        )
        .fetch_one(&pool)
        .await?;

        // Act
        let loaded = load(
            &pool,
            TEST_ACCOUNT_ID,
            u32::try_from(guid)?,
            &crate::config::RestRates::default(),
            &crate::loot::LootStore::empty(),
        )
        .await?;

        // Cleanup before asserting, so a failed assert still leaves no test row behind.
        sqlx::query!("DELETE FROM vanilla.character WHERE guid = $1", guid)
            .execute(&pool)
            .await?;

        // Assert: a level-1 human warrior loads full health from player_classlevelstats (basehp=20,
        // basemana=0) with non-zero attributes from player_levelstats.
        let player = loaded.expect("the inserted character loads");
        assert_eq!(player.guid.counter(), u32::try_from(guid)?);
        assert_eq!(player.level, 1);
        assert_eq!(player.health, player.max_health, "full health on load");
        // Max health = basehp 20 + the stamina bonus (first 20 points 1:1, then x10 each).
        let stamina = player.stats.stamina;
        let expected = 20 + stamina.min(20) + stamina.saturating_sub(20) * 10;
        assert_eq!(player.max_health, expected, "basehp plus stamina bonus");
        assert_eq!(player.power, 0, "rage starts empty");
        assert_eq!(player.max_power, 1000, "rage caps at 1000 raw");
        assert!(
            player.stats.stamina > 0,
            "attributes resolved from levelstats"
        );
        Ok(())
    }

    /// The battleground entry point survives a relog: `SetBattleGroundEntryPoint` records where the
    /// player stood when they were ported in, and `LeaveBattleground` → `TeleportToBGEntryPoint`
    /// sends them back there. Before `character_battleground_data` existed, a participant who logged
    /// out inside a held match and then walked the exit portal fell through to the home-bind
    /// fallback, because the entry point lived only in memory. The clear must round-trip too — a
    /// consumed entry point must not be resurrected by the next login.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::_SaveBGData` (:19973) /
    /// `Player::_LoadBGData` (:14111)
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_battleground_entry_point_round_trips_through_the_character_load()
    -> Result<(), anyhow::Error> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        sqlx::query("CREATE SCHEMA IF NOT EXISTS vanilla")
            .execute(&pool)
            .await?;
        db::CHARACTER_MIGRATIONS.run(&pool).await?;

        let suffix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
            % 100_000;
        let name = format!("Wcbgep{suffix}");
        let guid = sqlx::query_scalar!(
            r#"INSERT INTO vanilla.character
                   (account_id, name, race, class, gender, skin, face, hair_style, hair_color,
                    facial_hair, level, map, zone, position_x, position_y, position_z, orientation)
               VALUES ($1, $2, 1, 1, 0, 0, 0, 0, 0, 0, 1, 0, 12, -8949.95, -132.493, 83.5312, 0)
               RETURNING guid AS "guid!""#,
            i32::try_from(TEST_ACCOUNT_ID)?,
            &name,
        )
        .fetch_one(&pool)
        .await?;
        let counter = u32::try_from(guid)?;
        // Where the player stood when the battlemaster ported them in: outside Orgrimmar's WSG
        // battlemaster, not their home bind.
        let queued_from = Position {
            map: 1,
            zone: 1637,
            x: 1_629.36,
            y: -4_373.39,
            z: 31.26,
            orientation: 1.5,
        };

        save_bg_entry_point(&pool, counter, Some(queued_from)).await?;
        let held = load(
            &pool,
            TEST_ACCOUNT_ID,
            counter,
            &crate::config::RestRates::default(),
            &crate::loot::LootStore::empty(),
        )
        .await?;
        // …then the exit portal consumes it.
        save_bg_entry_point(&pool, counter, None).await?;
        let consumed = load(
            &pool,
            TEST_ACCOUNT_ID,
            counter,
            &crate::config::RestRates::default(),
            &crate::loot::LootStore::empty(),
        )
        .await?;

        // Cleanup before asserting, so a failed assert still leaves no test rows behind.
        // Runtime `query`, like the writer: the table is new in migration 0079 and is not in the
        // checked-in offline `.sqlx` cache.
        sqlx::query("DELETE FROM vanilla.character_battleground_data WHERE character_guid = $1")
            .bind(guid)
            .execute(&pool)
            .await?;
        sqlx::query!("DELETE FROM vanilla.character WHERE guid = $1", guid)
            .execute(&pool)
            .await?;

        assert_eq!(
            held.expect("the inserted character loads").bg_entry_point,
            Some(queued_from),
            "a relogged participant must still know where they queued from"
        );
        assert_eq!(
            consumed.expect("the character still loads").bg_entry_point,
            None,
            "a consumed entry point must not come back on the next login"
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires a running Postgres (docker-compose)"]
    async fn an_unknown_character_loads_as_none() -> Result<(), anyhow::Error> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        sqlx::query("CREATE SCHEMA IF NOT EXISTS vanilla")
            .execute(&pool)
            .await?;
        db::CHARACTER_MIGRATIONS.run(&pool).await?;

        // A guid that does not belong to the account yields None, not an error.
        assert!(
            load(
                &pool,
                TEST_ACCOUNT_ID,
                999_999_999,
                &crate::config::RestRates::default(),
                &crate::loot::LootStore::empty()
            )
            .await?
            .is_none()
        );
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires a running Postgres with the vanilla + plugins schemas (docker-compose)"]
    async fn load_creatures_includes_plugin_authored_spawns() -> Result<(), anyhow::Error> {
        // Arrange: a plugin-authored template + spawn in the dedicated `plugins` schema (ids in the
        // host-reserved 24-bit-safe ranges). The loader must UNION these with vanilla content.
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;
        let entry = 8_000_001_i32;
        let guid = 10_000_001_i64;
        for cleanup in [
            "DELETE FROM plugins.creature WHERE guid = 10000001",
            "DELETE FROM plugins.creature_template WHERE entry = 8000001",
        ] {
            sqlx::query(cleanup).execute(&pool).await?;
        }
        sqlx::query(
            "INSERT INTO plugins.creature_template
                 (entry, name, minlevel, maxlevel, unitclass, displayid1, displayidprobability1)
             VALUES ($1, 'Plugin Test NPC', 10, 10, 1, 1, 100)",
        )
        .bind(entry)
        .execute(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO plugins.creature (guid, id, map, position_x, position_y, position_z, orientation)
             VALUES ($1, $2, 0, 1.0, 2.0, 3.0, 0.0)",
        )
        .bind(guid)
        .bind(entry)
        .execute(&pool)
        .await?;

        // Act: load the spawn by its plugin guid — vanilla returns nothing, the plugins UNION supplies it.
        let loaded = load_creatures(
            &pool,
            0,
            Some(guid),
            &[],
            &crate::config::CreatureRates::default(),
            None,
            None,
        )
        .await?;

        // Assert
        let creature = loaded
            .iter()
            .find(|c| c.guid.counter() == 10_000_001)
            .expect("the plugin-authored spawn loads alongside vanilla content");
        assert_eq!(creature.entry, 8_000_001);
        assert_eq!(creature.name, "Plugin Test NPC");

        // Cleanup
        for cleanup in [
            "DELETE FROM plugins.creature WHERE guid = 10000001",
            "DELETE FROM plugins.creature_template WHERE entry = 8000001",
        ] {
            sqlx::query(cleanup).execute(&pool).await?;
        }
        Ok(())
    }
}
