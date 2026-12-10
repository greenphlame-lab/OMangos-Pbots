//! In-memory `World` implementation for tests and offline simulation.
//!
//! `MockWorld` is the single replacement for the legacy `NullInterface`,
//! `TestInterface`, and ~18 per-module `MockIface` impls. It owns a
//! [`MockState`] (snapshots, learned spells, inventories, skills, …) and
//! records every command issued through it as a [`MockEvent`].
//!
//! Construction is via the [`MockWorldBuilder`]:
//!
//! ```ignore
//! use cmangos::mock::MockWorld;
//! let world = MockWorld::builder()
//!     .knows_spell(133)         // fireball
//!     .item_in_bags(6948, 1)    // hearthstone
//!     .build();
//! ```
//!
//! Tests call methods on the `World` trait through `&world` and then
//! inspect `world.events()` / `world.last_event()` to assert what the AI
//! actually did. Mutators (`bot_learn_spell`, `bot_set_skill`, …) update
//! both the underlying `MockState` and the event log so tests can verify
//! either way.

#![cfg(any(test, feature = "mock"))]
#![forbid(unsafe_code)]
#![expect(
    clippy::missing_const_for_fn,
    clippy::too_many_lines,
    clippy::doc_markdown
)]

use core::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::string::{String, ToString};
use std::vec::Vec;

use crate::owned::OwnedList;
use crate::{
    AuraList, BotAuraInfo, BotInventoryItem, BotMailSummary, BotPosition, BotQuestInfo,
    BotReputationEntry, BotRole, BotSkillEntry, BotSpellInfo, BotSpellList, BotTalentEntry,
    BotTaxiNode, BotThreatEntry, BotTravelDest, GatherableList, InventoryList, ItemId, QuestLog,
    ReputationList, SkillList, SpellId, TalentList, TaxiNodeList, ThreatList, TravelDestList,
    UnitHandle, UnitList, World,
};

/// In-memory unit state the mock answers the `unit_*` accessors from.
///
/// A mock-only test fixture — *not* a seam type. Build one in
/// [`MockWorldBuilder::unit`] / [`MockWorldBuilder::self_snap`] or in tests.
// Independent state flags, not a modellable state machine.
#[expect(clippy::struct_excessive_bools)]
#[derive(Debug, Default, Copy, Clone)]
pub struct MockUnit {
    pub health: u32,
    pub max_health: u32,
    pub mana: u32,
    pub max_mana: u32,
    pub power_type: u8,
    pub class_id: u8,
    pub race_id: u8,
    pub level: u8,
    pub team: u8,
    pub role: u8,
    pub combo_points: u8,
    pub shapeshift_form: u8,
    pub pos: BotPosition,
    pub is_alive: bool,
    pub is_ghost: bool,
    pub on_taxi: bool,
    pub in_combat: bool,
    pub is_casting: bool,
    pub is_moving: bool,
    pub is_channeling: bool,
    pub casting_spell_id: u32,
    pub casting_progress: f32,
    pub current_target: UnitHandle,
    pub aura_state_mask: u32,
    pub npc_entry: u32,
    pub is_mounted: bool,
    pub creature_type: u8,
}

/// In-memory bot context the mock answers the `bot_*` accessors from. Mock-only
/// test fixture — not a seam type.
// Independent state flags, not a modellable state machine.
#[expect(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct MockBot {
    pub self_: MockUnit,
    pub group_members: [UnitHandle; 40],
    pub group_size: u8,
    /// Whether a real human player is within range — backs `bot_human_player_nearby`, which the AI
    /// LOD reads to pick the `Active` tier by actual proximity (not group membership). Default
    /// `false` (the no-human / offline case).
    pub human_player_nearby: bool,
    pub instance_id: u32,
    pub zone_id: u32,
    pub area_id: u32,
    pub server_time_ms: u64,
    pub is_leader: bool,
    pub subgroup: u8,
    pub is_raid_group: bool,
    pub in_guild: bool,
    pub is_guild_leader: bool,
    pub guild_id: u32,
    pub durability_pct: u8,
    pub bag_space_pct: u8,
    pub equip_gear_score: u32,
    pub is_overworld: bool,
    pub group_raid_target_icons: [u64; 8],
    pub map_name_lower: String,
    pub area_name_lower: String,
    pub guild_name: String,
    pub guild_rank_name: String,
    pub current_quest_ids: [u32; 25],
    pub current_quest_count: u8,
    pub just_leveled: u8,
}

impl Default for MockBot {
    fn default() -> Self {
        Self {
            self_: MockUnit::default(),
            group_members: [0; 40],
            group_size: 0,
            human_player_nearby: false,
            instance_id: 0,
            zone_id: 0,
            area_id: 0,
            server_time_ms: 0,
            is_leader: false,
            subgroup: 0,
            is_raid_group: false,
            in_guild: false,
            is_guild_leader: false,
            guild_id: 0,
            durability_pct: 0,
            bag_space_pct: 0,
            equip_gear_score: 0,
            is_overworld: false,
            group_raid_target_icons: [0; 8],
            map_name_lower: String::new(),
            area_name_lower: String::new(),
            guild_name: String::new(),
            guild_rank_name: String::new(),
            current_quest_ids: [0; 25],
            current_quest_count: 0,
            just_leveled: 0,
        }
    }
}

/* ── Event log ───────────────────────────────────────────────────────────── */

/// One observable side effect produced by an AI action. Tests assert on
/// these via [`MockWorld::events`] / [`MockWorld::last_event`].
#[derive(Debug, Clone, PartialEq)]
pub enum MockEvent {
    /// `bot_use_hearthstone` — the bot started its hearthstone cast.
    UseHearthstone,
    /// `factory_repair_all_free` — every item the bot carries was mended at no cost.
    RepairAllFree,
    /// `destroy_item` — the bot destroyed (one stack of) `item`.
    DestroyItem {
        item: ItemId,
    },
    /// `accept_summon` — the bot accepted its pending summon.
    AcceptSummon,
    /// `lfg_join` — the bot queued for meeting-stone dungeon `area_id`.
    LfgJoin {
        area_id: u32,
    },
    /// `lfg_leave` — the bot left the meeting-stone queue.
    LfgLeave,
    /// `invite_to_group` — the bot invited `UnitHandle` to its group.
    InviteToGroup(UnitHandle),
    /// `join_group_of` — `leader` invited the bot and it accepted.
    JoinGroupOf {
        leader: UnitHandle,
        convert_to_raid: bool,
    },
    /// `request_group_need` — the bot asked the population manager for a bot of `need`.
    RequestGroupNeed {
        need: crate::GroupNeedRequest,
    },
    /// `meeting_stone_summon` — the bot used its meeting stone to summon `summonee`.
    MeetingStoneSummon {
        summonee: UnitHandle,
    },
    /// `use_item_on_weapon` — the bot used `item` on its weapon in `hand`.
    UseItemOnWeapon {
        item: ItemId,
        hand: u8,
    },
    /// `accept_ready_check` — the bot answered a ready check ready.
    AcceptReadyCheck,
    CastSpell {
        spell: SpellId,
        target: UnitHandle,
    },
    CastSpellPos {
        spell: SpellId,
        x: f32,
        y: f32,
        z: f32,
    },
    MoveTo {
        x: f32,
        y: f32,
        z: f32,
    },
    Teleport {
        map_id: u32,
        x: f32,
        y: f32,
        z: f32,
    },
    SummonToPlayer(u64),
    /// The core travel executor was asked to route the bot to `(map, x, y, z)`.
    SetTravelTarget {
        map: u32,
        x: f32,
        y: f32,
        z: f32,
    },
    Follow {
        target: UnitHandle,
        dist: f32,
        angle: f32,
    },
    /// A melee contact pursuit (the native world's `MoveChase`): the bot closes to melee contact
    /// whatever distance was asked — see [`crate::chase::plan_chase`].
    Chase(UnitHandle),
    StopMoving,
    /// `equip_item` put this bag item on.
    EquipItem(u32),
    /// The bot turned in place to this orientation (radians) — the native world's facing update.
    SetFacing(f32),
    LeaveGroup,
    EnterAreaTrigger(u32),
    /// The giver recorded trade-give offers for these item ids.
    RecordGiveOffers(Vec<u32>),
    /// The receiver accepted a trade-give offer of `(giver, item_id)`.
    AcceptGiveOffer(u64, u32),
    Attack(UnitHandle),
    /// `World::select_target` — a no-melee selection (ranged engage).
    SelectTarget(UnitHandle),
    PetAttack(UnitHandle),
    /// `World::set_pet_react_state` — the pet's reaction stance was set.
    SetPetReact(crate::PetReactState),
    CastPetSpell {
        spell: SpellId,
        target: UnitHandle,
    },
    RevivePet,
    AutoAttack(bool),
    UseGameObject(u64),
    /// `release_spirit` — the dead bot released (became a ghost).
    ReleaseSpirit,
    /// `use_spirit_healer` — the ghost revived at a spirit healer.
    UseSpiritHealer,
    /// `reclaim_corpse` — the ghost revived at its corpse.
    ReclaimCorpse,
    Say {
        msg: String,
        lang: u32,
    },
    /// `/yell`.
    Yell(String),
    /// A line in a named chat channel: `"General"`, `"Trade"`, `"LookingForGroup"`, `"World"`.
    ChannelSay {
        channel: String,
        msg: String,
    },
    /// `bot_greet_nearby_player(line)` greeted a human.
    Greet {
        line: String,
    },
    /// A text emote (`/wave`, `/hello`, …).
    TextEmote(u32),
    /// A one-shot emote animation.
    Emote(u32),
    /// A stand-state change (`0` stand, `1` sit).
    StandState(u8),
    /// `mount_up`.
    MountUp,
    /// `dismount`.
    Dismount,
    Whisper {
        target: u64,
        msg: String,
    },
    TellPlayer {
        target: u64,
        msg: String,
    },
    TellAddon {
        target: u64,
        msg: String,
    },
    UseItem {
        item: ItemId,
        target: UnitHandle,
    },
    Taunt(UnitHandle),
    LearnSpell(u32),
    RemoveSpell(u32),
    LearnDefaultSpells,
    LearnClassLevelSpells {
        include_quest_rewards: bool,
    },
    ResetSpells,
    SetSkill {
        skill: u32,
        value: u32,
        max: u32,
    },
    ClearSkill(u32),
    UpdateSkillsForLevel,
    SetReputation {
        faction: u32,
        value: i32,
    },
    SetTaxiNode(u32),
    SetAmmo(u32),
    SaveToDbIfNotBusy,
    ResurrectFull,
    CombatStop,
    SetLevelAndResetXp(u32),
    SetPlayerFlag {
        flag: u32,
        set: bool,
    },
    RewardQuestComplete(u32),
    InventoryAddItem {
        item: ItemId,
        count: u32,
    },
    StoreInBestSlots {
        item: ItemId,
        count: u32,
    },
    DestroyEquippedAndBags,
    DestroyAll,
    RemoveAllAuras,
    RemoveAura(SpellId),
    UpdateFreeTalentPoints,
    PickSpecNo {
        incremental: bool,
    },
    ResetAllQuests,
    AcceptAllQuests {
        npc: UnitHandle,
    },
    /// Bot attempted to join `guild_id` at `rank`. Produced by
    /// `factory_guild_add_member`. The mock treats this as an always-success
    /// add; tests that want a failure path can pre-seed `guild_summaries`
    /// to omit the target guild.
    GuildAddMember {
        guild_id: u32,
        rank: u32,
    },
    /// A `factory_kv_set_u32(key, value)` call — used by
    /// `PlayerbotFactory::InitTradeSkills` to cache the two professions
    /// assigned to a bot. Tests can assert on the exact key/value pairs.
    FactoryKvSet {
        key: String,
        value: u32,
    },
    /// A `factory_learn_tradeskill_recipes()` call — the opaque trainer
    /// iteration delegated back to C++. The mock only records that the
    /// callback fired since there is no spell-loop to simulate.
    LearnTradeskillRecipes,
    /// A `factory_destroy_all_equipped_items()` call — the factory
    /// dropping every equipped item before rerolling gear. The mock
    /// clears `equipped_item_in_slot` alongside the recorded event.
    DestroyAllEquippedItems,
    /// A `factory_equip_new_item_in_slot(slot, item, …)` call — InitEquipment
    /// handing the target slot a new item id. Includes any random-enchant id
    /// and whether to apply the socket/enchant pass.
    EquipNewItemInSlot {
        slot: u8,
        item: u32,
        random_enchant: u32,
        apply_enchants: bool,
    },
    /// A `factory_init_stats_for_level_and_update()` call — the factory's
    /// tail `InitStatsForLevel(true); UpdateAllStats()` pair that recomputes
    /// derived stats after equipment changes.
    InitStatsForLevelAndUpdate,
    /// A `factory_tell_master(msg)` call — the factory announcing the
    /// old/new gear-score pair to the synced master.
    TellMaster(String),
    /// `World::group_say` — a group line (a raid warning when `warning`).
    GroupSay {
        msg: String,
        warning: bool,
    },
    /// `World::group_set_target_icon` — raid-target icon `icon` (0..=7) set on `target`.
    SetTargetIcon {
        target: UnitHandle,
        icon: u8,
    },
    /// `World::start_ready_check`.
    StartReadyCheck,
    /// `World::auto_shoot` on the unit — the bot carries a ranged weapon.
    AutoShoot(UnitHandle),
    /// `World::stop_auto_shoot`.
    StopAutoShoot,
    /// A `factory_create_hunter_pet(entry)` call — InitPet picking a
    /// creature from the tameable-creatures list. The mock stamps
    /// `pet_entry` / `pet_family` based on the matching [`PetCreature`]
    /// entry before recording the event.
    CreateHunterPet(u32),
    /// A `factory_pet_refresh_stats()` call — InitPet's tail that
    /// re-runs the pet's stat / level / happiness / REACT_DEFENSIVE
    /// pass after creation.
    PetRefreshStats,
    /// A `factory_pet_learn_spell(spell_id)` call — InitPet or
    /// InitPetSpells teaching a new spell to the pet.
    PetLearnSpell(u32),
    /// A `factory_pet_toggle_autocast(spell_id, enable)` call —
    /// flipping the autocast bit on a pet spell. Both InitPet's mass-
    /// on loop and InitPetSpells' per-spell Cower toggle go through
    /// this path.
    PetToggleAutocast {
        spell: u32,
        enable: bool,
    },
    /// A `factory_pet_force_dismiss()` call — InitPet's "fix the
    /// missing flags" `SetDeathState(JUST_DIED)` workaround.
    PetForceDismiss,
    /// A `factory_load_enchant_container()` call — the legacy
    /// `PlayerbotFactory::LoadEnchantContainer` that pulls per-bot enchant
    /// templates out of the world DB. Delegated to C++ because the container
    /// lives on the (deleted) factory object.
    LoadEnchantContainer,
    /// A `bot_reset_talents()` call — `Randomize`'s non-incremental random
    /// bot branch wiping talents before the fresh learn pass.
    ResetTalents,
    /// A `bot_learn_quest_rewarded_spells()` call — `Randomize` folding quest
    /// reward spells into the spellbook after rewarding the special quest
    /// list on a real random bot.
    LearnQuestRewardedSpells,
    /// A `bot_set_money(amount)` call — `Randomize`'s tail stipend. The mock
    /// also stores the new balance in `money` so follow-up `bot_get_money`
    /// queries observe it.
    SetMoney(u32),
    /// `buy_from_vendor` — the bot bought `qty` lots of `item`.
    BuyFromVendor {
        item: u32,
        qty: u32,
    },
    /// A `factory_init_all_gems()` call — the atomic TBC/WotLK gem fan-out
    /// delegated to C++. No-op on Classic bridges.
    InitAllGems,
    /// A `factory_enchant_all_equipment()` call — the atomic per-slot enchant
    /// template dispatch delegated to C++.
    EnchantAllEquipment,
    /// `World::auction_buy` — the bot bought out an auction house listing.
    AuctionBuy {
        auction_id: u32,
        buyout: u32,
    },
}

/// Descriptor for a tameable creature in [`MockState::tameable_creatures`].
/// Pairs the creature id with the `CreatureInfo::Family` value the mock
/// should stamp onto `pet_family` when the create callback picks this id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PetCreature {
    pub entry: u32,
    pub family: u32,
}

/* ── State ───────────────────────────────────────────────────────────────── */

/// In-memory game state. Every field has a sensible empty default; tests
/// fill in only what they need via [`MockWorldBuilder`] or by mutating the
/// state directly through the helper methods on [`MockWorld`].
// Independent fixture flags, not a modellable state machine.
#[expect(clippy::struct_excessive_bools)]
pub struct MockState {
    /* live state the accessors read from */
    pub world_snap: MockBot,
    pub units: HashMap<UnitHandle, MockUnit>,
    /// Handle that `bot_self` returns and that the `unit_*` accessors resolve to
    /// the bot's own state (`world_snap.self_`). Defaults to `1`.
    pub self_handle: UnitHandle,

    /* aura / threat */
    pub auras: HashMap<UnitHandle, Vec<BotAuraInfo>>,
    /// Unit-agnostic aura set: any `has_aura(_, spell)` lookup against an
    /// id in this set returns `true`. Mirrors the legacy `TestInterface`'s
    /// "this aura is on whoever you ask about" semantics.
    pub global_auras: HashSet<u32>,
    pub threat: HashMap<UnitHandle, Vec<BotThreatEntry>>,

    /* nearby */
    pub nearby_hostile: Vec<UnitHandle>,
    pub nearby_friendly: Vec<UnitHandle>,
    pub attackers: Vec<UnitHandle>,
    pub nearby_lootable: Vec<UnitHandle>,
    pub nearby_npcs: Vec<UnitHandle>,
    pub nearby_enemies: Vec<UnitHandle>,
    pub nearby_gossip_npcs: Vec<UnitHandle>,
    pub nearby_gatherables: Vec<u64>,

    /* spells */
    pub knows_spell: HashSet<u32>,
    pub spell_cooldown_ms: HashMap<u32, u32>,
    pub spell_info: HashMap<u32, BotSpellInfo>,
    pub bot_spells: Vec<u32>,
    pub random_bot_spell_ids: Vec<u32>,
    pub can_cast_default: bool,
    /// Spells `can_cast` refuses whatever `can_cast_default` says (unaffordable, out of reagents…).
    pub uncastable: HashSet<u32>,
    /// Spells the live map refused on the last apply — `can_cast` refuses them and
    /// `cast_recently_refused` reports them, as the native world's refusal hold does.
    pub refused_casts: HashSet<u32>,
    /// Per-spell global cooldown for `spell_gcd_ms` (default 1500 ms).
    pub spell_gcd_ms: HashMap<u32, u32>,
    /// Units `can_attack` refuses even when hostile or attacking (crowd-controlled, evading…).
    pub unattackable: HashSet<UnitHandle>,

    /* unit distances */
    pub unit_distance: HashMap<UnitHandle, f32>,
    pub default_unit_distance: f32,
    /// Forced `master_location()` result — the master's `(map_id, position)`, for cross-map follow.
    pub master_location: Option<(u32, BotPosition)>,
    /// Forced `master_follow_aim()` result — the corpse / landing point / bot-leader destination.
    pub master_follow_aim: Option<crate::world::FollowAim>,
    /// What `bot_notices()` holds (filtered by `after` like the core's poll).
    pub notices: Vec<crate::world::BotNotice>,
    pub has_los_default: bool,
    /// `bot_is_at_flank` result — drives `MoveToFlank` "already in position".
    pub at_flank: bool,
    /// `bot_injured_friendly_npc_nearby` result — drives the `RpgHeal` gate.
    pub injured_friendly_npc: bool,
    /// `bot_leave_far_away_facts` result — drives the `LeaveFarAway` gate. `None` = not grouped.
    pub leave_far_away_facts: Option<crate::BotLeaveFarAwayFacts>,
    /// `bot_in_battleground_queue` result — a queued bot stays in its group for the pop.
    pub in_battleground_queue: bool,
    /// Spell ids `spell_applies_fear` should report as fear spells — drives the reactive Fear Ward.
    pub fear_spells: std::collections::HashSet<u32>,
    /// `bot_rooted_party_member` result (`0` = nobody rooted) — drives the paladin's free-roots leaf.
    pub rooted_party_member: UnitHandle,
    /// `find_dispellable_target` result: `(member, debuff spell, 1 << dispel type)`. Answered when
    /// the query's mask is `0` (any) or selects that dispel type.
    pub dispellable_target: Option<(UnitHandle, u32, u8)>,
    /// `find_potion_in_bags` results by category (`0` = buff, `1` = utility); `ItemId(0)` = none.
    pub bag_potions: [ItemId; 2],
    /// `unit_kind` per unit (`1` = player); unlisted units answer `0`.
    pub unit_kinds: HashMap<UnitHandle, u8>,
    /// `is_in_battleground` result.
    pub in_battleground: bool,
    /// `bot_in_instance` result.
    pub in_instance: bool,
    /// `bot_instance_exit` result.
    pub instance_exit: Option<(u32, f32, f32, f32)>,
    /// `bot_use_hearthstone` result (a stone in the bags, off cooldown).
    pub hearthstone_ready: bool,
    /// `bot_weapon_enchanted` per hand (`0` main hand, `1` off hand, `2` ranged).
    pub enchanted_weapons: [bool; 3],
    /// `pending_summoner` result: the summoner and whether they are a GM.
    pub pending_summoner: Option<(UnitHandle, bool)>,
    /// `meeting_stones` result.
    pub meeting_stones: Vec<crate::MeetingStone>,
    /// `lfg_board` result.
    pub lfg_board: crate::LfgBoard,
    /// `meeting_stone_summon` result: whether a stone is in reach.
    pub stone_in_reach: bool,
    /// `player_party` per player.
    pub parties: HashMap<UnitHandle, crate::PartyView>,
    /// `unit_spec_tab` per unit.
    pub spec_tabs: HashMap<UnitHandle, u32>,
    /// `unit_is_bot` units.
    pub bot_units: std::collections::HashSet<UnitHandle>,
    /// `bot_group_leader` result.
    pub group_leader: Option<UnitHandle>,
    /// `leave_group` return value — lets a test exercise the actual-leave path.
    pub leave_group_ok: bool,
    /// `bot_enter_area_trigger` return value — whether the fired trigger was a known portal.
    pub enter_area_trigger_ok: bool,
    /// `unit_is_fleeing` result for every unit — drives the `threat` strategy's
    /// fleeing-target branch.
    pub fleeing_target: bool,
    /// Per-player-guid world positions returned by `get_player_position`.
    pub player_positions: HashMap<u64, BotPosition>,
    /// Nearby gameobjects by entry → handle, for `nearby_gameobject_by_entry`.
    pub nearby_gos: HashMap<u32, u64>,
    /// Gameobject world positions by handle, for `gameobject_position`.
    pub go_positions: HashMap<u64, BotPosition>,
    /// Gameobject hazard positions by template entry, for `gameobject_positions_by_entry` (the
    /// multi-hazard avoidance search). When empty for an entry, the override falls back to the single
    /// `nearby_gos`/`go_positions` GO so the single-hazard tests keep working.
    pub go_hazard_positions: HashMap<u32, Vec<BotPosition>>,
    /// Valid BG node `(index, position)` set returned by `bot_bg_valid_nodes` (drives the AB/AV
    /// node-rotation sticky-objective tests).
    pub bg_valid_nodes: Vec<(u32, BotPosition)>,
    /// `bot_wsg_carry_home` result — the WSG flag-carrier's own base flag stand. `None` = not
    /// carrying / not in WSG.
    pub wsg_carry_home: Option<BotPosition>,
    /// `bot_av_endgame_target` result — the AV endgame objective position. `None` = none.
    pub av_endgame_target: Option<BotPosition>,

    /* inventory / items */
    pub bag_items: HashMap<u32, u32>, // item_id -> count
    /// Item id `find_food_drink_in_bags` returns for any category. `0` (the
    /// default) means the bot carries no food/drink, so `tick_consumables`
    /// falls through instead of pretending to eat with an empty bag.
    pub food_drink_in_bags: u32,
    /// What `food_drink_count` returns for any category.
    pub food_drink_count: u32,
    /// What `vendor_food_drink` returns for any vendor and category.
    pub vendor_food_drink: Option<(u32, u32, u32)>,
    pub item_max_stack: HashMap<u32, u32>,
    pub item_quality: HashMap<u32, u32>,
    pub item_info: HashMap<u32, (String, u8)>,
    pub equipped_weapon_subclass: HashMap<u8, u32>,
    /// Per-spell `spell_max_range`; a spell not listed is unbounded (the trait default).
    pub spell_max_range: HashMap<u32, f32>,
    pub equipped_ranged_subclass: u32,
    /// `bot_ranged_weapon_broken`.
    pub ranged_weapon_broken: bool,
    pub current_ammo_id: u32,
    pub empty_bag_slots: u32,
    pub inventory_items: Vec<BotInventoryItem>,
    pub equipped_items: Vec<BotInventoryItem>,
    pub bank_items: Vec<BotInventoryItem>,
    pub mail_items: Vec<BotInventoryItem>,

    /* factory refresh */
    pub cheat_mask: u32,

    /* factory prepare / config flags */
    pub disable_random_levels: bool,
    pub random_bot_show_helmet: bool,
    pub random_bot_show_cloak: bool,

    /* factory randomize orchestration */
    /// `factory_is_random_bot` — whether the bot is currently tracked in
    /// the random-bot account list. Default `false`.
    pub is_random_bot: bool,
    /// `self_is_owned_character` — the bot is a player's own character in auto mode.
    pub self_is_owned_character: bool,
    /// `factory_has_real_player_master` — whether the bot currently has a
    /// human master assigned. Default `false` (the default "unclaimed"
    /// state).
    pub has_real_player_master: bool,
    /// `factory_group_has_real_player` — whether the bot's group contains any
    /// real player (present OR momentarily unresolvable), the leave-far-away
    /// "is this a human's party?" gate. Default `false` (bot-only party).
    pub group_has_real_player: bool,
    /// `factory_is_in_real_guild` — whether the bot is in a guild that
    /// contains at least one real player. Default `false`.
    pub is_in_real_guild: bool,
    /// `factory_config_min_enchanting_bot_level` — cut-off level used by
    /// `Randomize` to gate `LoadEnchantContainer`. Default `0` (always
    /// loads).
    pub min_enchanting_bot_level: u32,
    /// `bot_get_money` backing — mirrored `bot_set_money` writes update
    /// this scalar so follow-up reads observe the new balance.
    pub money: u32,

    /* skills */
    pub skills: HashMap<u32, (u32, u32)>, // skill_id -> (value, max)

    /* talents */
    pub class_talents: HashMap<u8, Vec<BotTalentEntry>>,
    pub free_talent_points: u32,
    pub spec_tab: u32,

    /* taxi */
    pub taxi_nodes: HashMap<u8, Vec<BotTaxiNode>>,

    /* reputation */
    pub reputations: HashMap<u32, BotReputationEntry>,
    pub reputation_rank: HashMap<u32, u8>,

    /// Backs `has_sellable_items` (default `false`, the trait default).
    pub has_sellable_items: bool,

    /* quests */
    pub quest_log: Vec<BotQuestInfo>,
    /// NPCs reported as having an available quest by `npc_has_available_quest`.
    pub available_quest_npcs: HashSet<UnitHandle>,
    /// Quest IDs the bot is eligible to turn in via the factory
    /// `quest_is_eligible_for_bot` predicate. Every id *not* present here
    /// makes the predicate return false (matching `PlayerbotFactory::InitQuests`
    /// filtering out class/race/min-level mismatches).
    pub eligible_quests: HashSet<u32>,

    /* arena team */
    /// Owning account id returned by `bot_get_account_id` — the
    /// `WorldSession` account used by `PlayerbotFactory::InitArenaTeam`
    /// to gate random-bot work. Default `0` (the "no session" sentinel).
    pub account_id: u32,

    /* guild */
    /// Bot's current guild id returned by `factory_bot_guild_id`. Default
    /// `0` (the "not in a guild" sentinel).
    pub bot_guild_id: u32,
    /// Guild summaries keyed by guild id, read by
    /// `factory_query_guild_summary`. Unknown ids return `None`.
    pub guild_summaries: HashMap<u32, crate::GuildSummary>,
    /// Rank-name lookup keyed by `(guild_id, rank_id)`, read by
    /// `factory_get_guild_rank_name`. Unknown keys return `None`.
    pub guild_rank_names: HashMap<(u32, u32), String>,

    /* per-bot KV store (backs factory_kv_get_u32 / factory_kv_set_u32) */
    /// In-memory mirror of `sRandomPlayerbotMgr.GetValue(bot, key)` —
    /// the factory persists things like `firstSkill`/`secondSkill` here
    /// so subsequent re-rolls hand out the same professions. Unknown
    /// keys return 0.
    pub kv: HashMap<String, u32>,

    /* factory equipment */
    /// Value returned by `factory_bot_guid_low`. Default `0`. Every
    /// itempool query that identifies the bot by guid-low reads through
    /// this, so tests only have to set it when they care about
    /// per-bot variation (e.g., `has_same_quest_rewards`).
    pub bot_guid_low: u32,
    /// Per-slot current item id read by `factory_bot_equipped_item_in_slot`.
    /// Missing slots return `0` (empty). Writes via
    /// `factory_equip_new_item_in_slot` update this map so back-to-back
    /// factory queries observe the new gear.
    pub equipped_item_in_slot: HashMap<u8, u32>,
    /// Bag items `equip_item` can put on, each into the slot given here (the mock has no item
    /// prototypes to read the slot from). Equipping one moves whatever the slot held into this map
    /// in its place — a real swap. Empty by default: `equip_item` then fails, the trait default.
    pub equippable: HashMap<u32, u8>,
    /// Value returned by `factory_master_equip_gear_score`. `None` means
    /// "no master", matching the nullable `GetMaster()` path. Used by the
    /// sync-with-master tail in `InitEquipment`.
    pub master_equip_gear_score: Option<u32>,

    /* factory pet */
    /// `factory_pet_entry` — `0` means the bot has no pet. Writes via
    /// `factory_create_hunter_pet` update this value so subsequent
    /// `factory_bot_has_pet` / `factory_pet_entry` queries observe the
    /// freshly-created pet. Mirrors `bot->GetPet()->GetEntry()`.
    pub pet_entry: u32,
    /// `factory_pet_family` — the `CreatureInfo::Family` bucket for
    /// the current pet. Read per-creature from [`tameable_creatures`]
    /// at create time and cached here.
    pub pet_family: u32,
    /// `factory_pet_level` — the pet's current level. Used by
    /// `InitPetSpells` to gate each spell rank.
    pub pet_level: u32,
    /// `factory_pet_has_spell` — set of spell ids currently in the
    /// pet's spellbook. Writes via `factory_pet_learn_spell` update
    /// this set so test assertions can observe the progression.
    pub pet_spells: HashSet<u32>,
    /// Tracks the autocast bit of each pet spell, so tests can assert
    /// on the order / direction of `factory_pet_toggle_autocast` calls.
    pub pet_autocast: HashMap<u32, bool>,
    /// Answers `factory_pet_autocast_candidate_spells` — non-passive,
    /// non-removed spells from `PetSpellMap` that `InitPet` mass-
    /// toggles autocast on. Kept as a plain `Vec<u32>` so tests can
    /// preserve creation order.
    pub pet_autocast_candidates: Vec<u32>,
    /// Creature entries that count as incomplete quest-kill objectives —
    /// `is_quest_objective_creature` returns true for these.
    pub quest_objective_entries: Vec<u32>,
    /// Result returned by `use_nearby_quest_object`.
    pub use_quest_object_result: bool,
    /// Position returned by `nearest_taxi_node_pos` (None = no taxi network).
    pub nearest_taxi_node: Option<BotPosition>,
    /// Result returned by `has_taxi_route_to`.
    pub has_taxi_route: bool,
    /// `(state, landing)` returned by `city_elevator_travel`.
    pub city_elevator: (u8, Option<BotPosition>),
    /// Result returned by `take_taxi_toward`.
    pub take_taxi_result: bool,
    /// `(state, dock)` returned by `cross_continent_travel`.
    pub cross_continent: (u8, Option<BotPosition>),
    /// Handle returned by `active_escort_npc` (0 = no active escort).
    pub active_escort_npc: UnitHandle,
    /// Result returned by `bot_greet_nearby_player`.
    pub bot_greet_result: bool,
    /// The bot's stand state (`set_stand_state`).
    pub stand_state: u8,
    /// `is_in_capital`.
    pub in_capital: bool,
    /// `is_mounted` (set by `mount_up` / `dismount`).
    pub mounted: bool,
    /// Whether `mount_up` succeeds (the bot knows a mount).
    pub can_mount: bool,
    /// Whether the pet is alive. Gates `factory_pet_force_dismiss`
    /// in the mock (mirrors the `if (pet->IsAlive())` check at the
    /// bottom of `InitPet`). Flipped to `false` when the dismiss is
    /// recorded.
    pub pet_is_alive: bool,
    /// Runtime `has_pet()` result (distinct from the factory pet fields).
    pub has_pet: bool,
    /// The active pet's reaction stance (`pet_react_state` / `set_pet_react_state`); only read
    /// while `has_pet`.
    pub pet_react: crate::PetReactState,
    /// `is_casting_interruptible()` result for any target.
    pub casting_interruptible: bool,
    /// `cast_pet_spell()` result.
    pub pet_cast_result: bool,
    /// Tameable creature ids returned by
    /// `factory_tameable_creatures_for_bot_level` — already filtered
    /// by the mock's notion of "≤ bot level + tameable". Each
    /// `PetCreature` carries the family the create-callback should
    /// stamp onto `pet_family` when it picks this id.
    pub tameable_creatures: Vec<PetCreature>,

    /* random */
    pub rng_seq: RefCell<VecDeque<u32>>,
    pub rng_default: u32,

    /* factory pickers */
    pub potion_picks: HashMap<(u32, u32), ItemId>, // (level, effect) -> item
    pub food_picks: HashMap<(u32, u32), ItemId>,
    pub trade_picks: HashMap<u32, u32>,       // level -> item
    pub ammo_picks: HashMap<(u32, u32), u32>, // (level, subclass) -> item

    /* positioning */
    pub safe_pos: Option<BotPosition>,
    pub random_point_nearby: Option<BotPosition>,
    pub can_reach_default: bool,
    /// Points the navmesh cannot route to (within a yard of each): `nav_can_pathfind_to` answers
    /// `false` there and `can_reach_default` everywhere else.
    pub unpathable: Vec<(f32, f32)>,

    /* groups */
    pub group_tank: Option<UnitHandle>,
    pub group_healer: Option<UnitHandle>,
    pub group_roles: HashMap<UnitHandle, BotRole>,

    /* travel */
    pub travel_dests: Vec<BotTravelDest>,

    /* wild life (design D23) */
    /// `unit_creature_rank` answers per unit (default `0`, a normal mob).
    pub creature_ranks: HashMap<UnitHandle, u8>,
    /// `unit_pack_mates` answers per unit (default none).
    pub pack_mates: HashMap<UnitHandle, Vec<UnitHandle>>,
    /// `unit_aggro_reach` answers per unit (default `0`, never aggroes on sight).
    pub aggro_reach: HashMap<UnitHandle, f32>,
    /// `self_under_water` answer (default dry).
    pub under_water: bool,
    /// Human positions `(x, y)` the `human_player_near_point` test measures against.
    pub human_points: Vec<(f32, f32)>,
    /// `get_corpse_position` answer (default none).
    pub corpse_pos: Option<BotPosition>,
    /// `corpse_location` answer (default none).
    pub corpse_location: Option<BotPosition>,
    /// `bot_graveyard_position` answer (default none).
    pub graveyard_pos: Option<BotPosition>,

    /* logs */
    pub log_files: RefCell<HashMap<String, String>>,

    /* recorded events */
    pub events: Vec<MockEvent>,
    /// The per-tick movement arbiter, mirroring the native world's: inside a bot tick's window the
    /// movement ops are buffered and only the winner is recorded (see [`crate::movement`]).
    pub arbiter: crate::MovementArbiter,
    /// `unit_move_path` answers: the in-flight spline remainder per unit (default none).
    #[cfg(feature = "bot-debug")]
    pub move_paths: HashMap<UnitHandle, Vec<(f32, f32, f32)>>,
    /// `travel_route` answer (default none).
    #[cfg(feature = "bot-debug")]
    pub travel_route: Option<crate::BotTravelRoute>,
    /// Units `is_attackable` reports true for (default none — the trait default `false`).
    pub attackable: HashSet<UnitHandle>,
    /// Units held by a damage-broken crowd control: `is_unit_cc` answers `true` and `can_attack`
    /// refuses them, like the live `bot_can_attack` CC gate.
    pub crowd_controlled: HashSet<UnitHandle>,
    /// `bot_is_behind` result for every target (default `false`, the trait default).
    pub behind_target: bool,
    /// `bot_lowest_item_durability_pct` (default `None`: 100, the trait default — nothing worn).
    pub lowest_item_durability_pct: Option<u8>,
    /// `bot_area_level` (default 0: the area has no level).
    pub area_level: i32,
    /// `bot_repair_bill` (default 0, the trait default — nothing to pay).
    pub repair_bill: u32,
    /// `vendor_item_price`: what every vendor charges for a lot of the item.
    pub vendor_prices: HashMap<u32, u32>,
    /// `bot_cheapest_repair` (default 0, the trait default).
    pub cheapest_repair: u32,
    /// `travel_route_exists` result for every map (default `true`, the trait default).
    pub travel_route_exists: bool,
    /// Active listings returned by `ah_house_listings` (filtered by `max_price`).
    pub ah_house_listings: Vec<crate::BotAhListing>,
    /// Return value of `auction_buy` (default `true`).
    pub auction_buy_result: bool,
}

impl Default for MockState {
    fn default() -> Self {
        Self {
            world_snap: MockBot::default(),
            units: HashMap::new(),
            self_handle: 1,
            auras: HashMap::new(),
            global_auras: HashSet::new(),
            threat: HashMap::new(),
            nearby_hostile: Vec::new(),
            nearby_friendly: Vec::new(),
            attackers: Vec::new(),
            nearby_lootable: Vec::new(),
            nearby_npcs: Vec::new(),
            nearby_enemies: Vec::new(),
            nearby_gossip_npcs: Vec::new(),
            nearby_gatherables: Vec::new(),
            knows_spell: HashSet::new(),
            spell_cooldown_ms: HashMap::new(),
            spell_info: HashMap::new(),
            bot_spells: Vec::new(),
            random_bot_spell_ids: Vec::new(),
            can_cast_default: true,
            uncastable: HashSet::new(),
            refused_casts: HashSet::new(),
            spell_gcd_ms: HashMap::new(),
            unattackable: HashSet::new(),
            unit_distance: HashMap::new(),
            default_unit_distance: 0.0,
            master_location: None,
            master_follow_aim: None,
            notices: Vec::new(),
            has_los_default: true,
            at_flank: false,
            injured_friendly_npc: false,
            leave_far_away_facts: None,
            in_battleground_queue: false,
            fear_spells: std::collections::HashSet::new(),
            rooted_party_member: 0,
            dispellable_target: None,
            bag_potions: [ItemId(0); 2],
            unit_kinds: HashMap::new(),
            in_battleground: false,
            in_instance: false,
            instance_exit: None,
            hearthstone_ready: false,
            enchanted_weapons: [false; 3],
            pending_summoner: None,
            meeting_stones: Vec::new(),
            lfg_board: crate::LfgBoard::default(),
            stone_in_reach: false,
            parties: HashMap::new(),
            spec_tabs: HashMap::new(),
            bot_units: std::collections::HashSet::new(),
            group_leader: None,
            leave_group_ok: false,
            enter_area_trigger_ok: true,
            fleeing_target: false,
            player_positions: HashMap::new(),
            nearby_gos: HashMap::new(),
            go_positions: HashMap::new(),
            go_hazard_positions: HashMap::new(),
            bg_valid_nodes: Vec::new(),
            wsg_carry_home: None,
            av_endgame_target: None,
            bag_items: HashMap::new(),
            food_drink_in_bags: 0,
            food_drink_count: 0,
            vendor_food_drink: None,
            item_max_stack: HashMap::new(),
            item_quality: HashMap::new(),
            item_info: HashMap::new(),
            equipped_weapon_subclass: HashMap::new(),
            spell_max_range: HashMap::new(),
            equipped_ranged_subclass: u32::MAX,
            ranged_weapon_broken: false,
            current_ammo_id: 0,
            empty_bag_slots: 0,
            inventory_items: Vec::new(),
            equipped_items: Vec::new(),
            bank_items: Vec::new(),
            mail_items: Vec::new(),
            cheat_mask: 0,
            disable_random_levels: false,
            random_bot_show_helmet: true,
            random_bot_show_cloak: true,
            is_random_bot: false,
            self_is_owned_character: false,
            has_real_player_master: false,
            group_has_real_player: false,
            is_in_real_guild: false,
            min_enchanting_bot_level: 0,
            money: 0,
            skills: HashMap::new(),
            class_talents: HashMap::new(),
            free_talent_points: 0,
            spec_tab: 0,
            taxi_nodes: HashMap::new(),
            reputations: HashMap::new(),
            reputation_rank: HashMap::new(),
            has_sellable_items: false,
            quest_log: Vec::new(),
            available_quest_npcs: HashSet::new(),
            eligible_quests: HashSet::new(),
            account_id: 0,
            bot_guild_id: 0,
            guild_summaries: HashMap::new(),
            guild_rank_names: HashMap::new(),
            kv: HashMap::new(),
            bot_guid_low: 0,
            equipped_item_in_slot: HashMap::new(),
            equippable: HashMap::new(),
            master_equip_gear_score: None,
            pet_entry: 0,
            pet_family: 0,
            pet_level: 0,
            pet_spells: HashSet::new(),
            pet_autocast: HashMap::new(),
            pet_autocast_candidates: Vec::new(),
            quest_objective_entries: Vec::new(),
            use_quest_object_result: false,
            nearest_taxi_node: None,
            has_taxi_route: false,
            city_elevator: (0, None),
            take_taxi_result: false,
            cross_continent: (0, None),
            active_escort_npc: 0,
            bot_greet_result: false,
            stand_state: 0,
            in_capital: false,
            mounted: false,
            can_mount: false,
            pet_is_alive: false,
            has_pet: false,
            pet_react: crate::PetReactState::Defensive,
            casting_interruptible: false,
            pet_cast_result: true,
            tameable_creatures: Vec::new(),
            rng_seq: RefCell::new(VecDeque::new()),
            rng_default: 0,
            potion_picks: HashMap::new(),
            food_picks: HashMap::new(),
            trade_picks: HashMap::new(),
            ammo_picks: HashMap::new(),
            safe_pos: None,
            random_point_nearby: None,
            can_reach_default: true,
            unpathable: Vec::new(),
            group_tank: None,
            group_healer: None,
            group_roles: HashMap::new(),
            travel_dests: Vec::new(),
            creature_ranks: HashMap::new(),
            pack_mates: HashMap::new(),
            aggro_reach: HashMap::new(),
            under_water: false,
            human_points: Vec::new(),
            corpse_pos: None,
            corpse_location: None,
            graveyard_pos: None,
            log_files: RefCell::new(HashMap::new()),
            events: Vec::new(),
            arbiter: crate::MovementArbiter::default(),
            #[cfg(feature = "bot-debug")]
            move_paths: HashMap::new(),
            #[cfg(feature = "bot-debug")]
            travel_route: None,
            attackable: HashSet::new(),
            crowd_controlled: HashSet::new(),
            behind_target: false,
            lowest_item_durability_pct: None,
            area_level: 0,
            repair_bill: 0,
            vendor_prices: HashMap::new(),
            cheapest_repair: 0,
            travel_route_exists: true,
            ah_house_listings: Vec::new(),
            auction_buy_result: true,
        }
    }
}

/* ── MockWorld ───────────────────────────────────────────────────────────── */

/// In-memory `World` implementation backed by a plain `MockState`.
///
/// Reader trait methods take `&self`; mutator trait methods and the
/// test-setup helpers take `&mut self` and mutate the state directly —
/// mirroring the native host's exclusive-borrow model (no interior
/// mutability), so `cargo nextest -p playerbot` exercises the real
/// `&mut World` borrow constraints.
#[derive(Default)]
pub struct MockWorld(MockState);

impl MockWorld {
    /// Resolve a handle to its unit state: the bot's own state for
    /// [`MockState::self_handle`], otherwise the fixture in `units` (default
    /// when absent).
    fn unit_state(&self, h: UnitHandle) -> MockUnit {
        let s = &self.0;
        if h == s.self_handle {
            s.world_snap.self_
        } else {
            s.units.get(&h).copied().unwrap_or_default()
        }
    }

    /// Start building a `MockWorld` with the default empty state.
    #[must_use]
    pub fn builder() -> MockWorldBuilder {
        MockWorldBuilder::default()
    }

    /// Convenience constructor: a `MockWorld` with the default empty state.
    /// Mirrors the legacy `TestInterface::new()` / `NullInterface` API used
    /// throughout the encounter and BT tests.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /* ── Legacy `TestInterface` chainable convenience methods ────────── */

    /// Mark `spell_id` as a unit-agnostic aura — `has_aura(_, spell_id)`
    /// returns `true` for any unit. Matches the legacy
    /// `TestInterface::with_aura` semantics.
    #[must_use]
    pub fn with_aura(mut self, spell_id: SpellId) -> Self {
        self.0.global_auras.insert(spell_id.0);
        self
    }

    /// Mark the bot as positioned on its target's flank, so `bot_is_at_flank`
    /// returns `true` (drives the `MoveToFlank` "already in position" path).
    #[must_use]
    pub fn with_at_flank(mut self) -> Self {
        self.0.at_flank = true;
        self
    }

    /// Report a hurt friendly NPC nearby, so `bot_injured_friendly_npc_nearby`
    /// returns `true` (opens the `RpgHeal` idle-heal gate).
    #[must_use]
    pub fn with_injured_friendly_npc(mut self) -> Self {
        self.0.injured_friendly_npc = true;
        self
    }

    /// Supply the map-side `LeaveFarAway` facts (group-member safety + leader AFK/level/guild) and
    /// make `leave_group` succeed, so a test can drive the full leave-far-away path.
    #[must_use]
    pub fn with_leave_far_away_facts(mut self, facts: crate::BotLeaveFarAwayFacts) -> Self {
        self.0.leave_far_away_facts = Some(facts);
        self.0.leave_group_ok = true;
        self
    }

    /// Mark the bot as waiting in a battleground queue, so the `LeaveFarAway` gate keeps it grouped.
    #[must_use]
    pub fn with_in_battleground_queue(mut self, queued: bool) -> Self {
        self.0.in_battleground_queue = queued;
        self
    }

    /// Register `spell_id` as a fear spell, so `spell_applies_fear` returns true for it.
    #[must_use]
    pub fn with_fear_spell(mut self, spell_id: u32) -> Self {
        self.0.fear_spells.insert(spell_id);
        self
    }

    /// Set the rooted/snared group member the paladin free-roots leaf should target.
    #[must_use]
    pub fn with_rooted_party_member(mut self, member: UnitHandle) -> Self {
        self.0.rooted_party_member = member;
        self
    }

    /// Carry `item` as the bags' first potion of `category` (`0` = buff, `1` = utility), for
    /// `find_potion_in_bags`.
    #[must_use]
    pub fn with_bag_potion(mut self, category: u8, item: ItemId) -> Self {
        if let Some(slot) = self.0.bag_potions.get_mut(usize::from(category)) {
            *slot = item;
        }
        self
    }

    /// Report `unit` as unit kind `kind` (`1` = player), for `unit_kind`.
    #[must_use]
    pub fn with_unit_kind(mut self, unit: UnitHandle, kind: u8) -> Self {
        self.0.unit_kinds.insert(unit, kind);
        self
    }

    /// Report the weapon in `hand` (`0` main, `1` off, `2` ranged) as carrying a temporary enchant,
    /// for `bot_weapon_enchanted`.
    #[must_use]
    pub fn with_enchanted_weapon(mut self, hand: u8) -> Self {
        if let Some(slot) = self.0.enchanted_weapons.get_mut(usize::from(hand)) {
            *slot = true;
        }
        self
    }

    /// The meeting stones `meeting_stones` answers.
    #[must_use]
    pub fn with_meeting_stones(mut self, stones: Vec<crate::MeetingStone>) -> Self {
        self.0.meeting_stones = stones;
        self
    }

    /// The LFG read `lfg_board` answers.
    #[must_use]
    pub fn with_lfg_board(mut self, board: crate::LfgBoard) -> Self {
        self.0.lfg_board = board;
        self
    }

    /// Put a meeting stone in the bot's reach, for `meeting_stone_summon`.
    #[must_use]
    pub fn with_stone_in_reach(mut self) -> Self {
        self.0.stone_in_reach = true;
        self
    }

    /// `player`'s party, for `player_party`.
    #[must_use]
    pub fn with_party(mut self, player: UnitHandle, party: crate::PartyView) -> Self {
        self.0.parties.insert(player, party);
        self
    }

    /// `unit`'s dominant talent tab, for `unit_spec_tab`.
    #[must_use]
    pub fn with_spec_tab(mut self, unit: UnitHandle, tab: u32) -> Self {
        self.0.spec_tabs.insert(unit, tab);
        self
    }

    /// Mark `unit` a server-side bot, for `unit_is_bot`.
    #[must_use]
    pub fn with_bot_unit(mut self, unit: UnitHandle) -> Self {
        self.0.bot_units.insert(unit);
        self
    }

    /// Offer the bot a summon from `summoner` (`is_gm`: the summoner is a GM), for
    /// `pending_summoner` / `accept_summon`.
    #[must_use]
    pub fn with_pending_summon(mut self, summoner: UnitHandle, is_gm: bool) -> Self {
        self.0.pending_summoner = Some((summoner, is_gm));
        self
    }

    /// Make `leader` the bot's group leader, for `bot_group_leader`.
    #[must_use]
    pub fn with_group_leader(mut self, leader: UnitHandle) -> Self {
        self.0.group_leader = Some(leader);
        self
    }

    /// Add a live faction Auction House listing returned by `ah_house_listings`.
    #[must_use]
    pub fn with_ah_house_listing(mut self, listing: crate::BotAhListing) -> Self {
        self.0.ah_house_listings.push(listing);
        self
    }

    /// Put the bot inside a battleground, for `is_in_battleground`.
    #[must_use]
    pub fn with_in_battleground(mut self) -> Self {
        self.0.in_battleground = true;
        self
    }

    /// Put the bot inside a dungeon or raid, for `bot_in_instance`.
    #[must_use]
    pub fn with_in_instance(mut self) -> Self {
        self.0.in_instance = true;
        self
    }

    /// Give the bot a hearthstone it can use now, for `bot_use_hearthstone`.
    #[must_use]
    pub fn with_hearthstone_ready(mut self) -> Self {
        self.0.hearthstone_ready = true;
        self
    }

    /// Give `member` a dispellable debuff `spell_id` of dispel type bit `dispel_bit`
    /// (`1 << DISPEL_*`), for `find_dispellable_target`.
    #[must_use]
    pub fn with_dispellable_target(
        mut self,
        member: UnitHandle,
        spell_id: u32,
        dispel_bit: u8,
    ) -> Self {
        self.0.dispellable_target = Some((member, spell_id, dispel_bit));
        self
    }

    /// Add a hostile unit with the given NPC entry so `get_nearby_units(_, true)`
    /// returns it and the `unit_*` accessors report its entry. For add-focus tests.
    #[must_use]
    pub fn with_nearby_entry(mut self, handle: UnitHandle, entry: u32) -> Self {
        {
            let s = &mut self.0;
            s.nearby_hostile.push(handle);
            let snap = MockUnit {
                npc_entry: entry,
                ..Default::default()
            };
            s.units.insert(handle, snap);
        }
        self
    }

    /// Give the bot a living pet (`has_pet` + `pet_is_alive` both true).
    #[must_use]
    pub fn with_living_pet(mut self) -> Self {
        {
            let s = &mut self.0;
            s.has_pet = true;
            s.pet_is_alive = true;
        }
        self
    }

    /// Give the bot a dead pet (`has_pet` true, `pet_is_alive` false) — the
    /// hunter "revive a dead pet" case.
    #[must_use]
    pub fn with_dead_pet(mut self) -> Self {
        {
            let s = &mut self.0;
            s.has_pet = true;
            s.pet_is_alive = false;
        }
        self
    }

    /// Make every target report as casting an interruptible spell.
    #[must_use]
    pub fn with_interruptible_target(mut self) -> Self {
        self.0.casting_interruptible = true;
        self
    }

    /// Register a nearby gameobject so `nearby_gameobject_by_entry(entry, _)`
    /// returns `handle` (and `use_gameobject` then records a `UseGameObject`).
    #[must_use]
    pub fn with_nearby_gameobject(mut self, entry: u32, handle: u64) -> Self {
        self.0.nearby_gos.insert(entry, handle);
        self
    }

    /// Mark this bot as a WSG flag carrier with its home flag-stand at `(x, y, z)`, so
    /// `bot_wsg_carry_home` returns it — drives the `CarryFlagToBase` leaf.
    #[must_use]
    pub fn with_wsg_carry_home(mut self, x: f32, y: f32, z: f32) -> Self {
        self.0.wsg_carry_home = Some(BotPosition {
            x,
            y,
            z,
            o: 0.0,
            map_id: 0,
        });
        self
    }

    /// Set the bot's AV endgame objective at `(x, y, z)`, so `bot_av_endgame_target` returns it —
    /// drives the `BgMoveToAvObjective` leaf.
    #[must_use]
    pub fn with_av_endgame_target(mut self, x: f32, y: f32, z: f32) -> Self {
        self.0.av_endgame_target = Some(BotPosition {
            x,
            y,
            z,
            o: 0.0,
            map_id: 0,
        });
        self
    }

    /// Register multiple hazard gameobjects of template `entry` at `positions` so
    /// `gameobject_positions_by_entry(entry, _)` returns them all — for the multi-hazard avoidance
    /// search.
    #[must_use]
    pub fn with_gameobject_hazards(mut self, entry: u32, positions: &[(f32, f32, f32)]) -> Self {
        self.0.go_hazard_positions.insert(
            entry,
            positions
                .iter()
                .map(|&(x, y, z)| BotPosition {
                    x,
                    y,
                    z,
                    o: 0.0,
                    map_id: 0,
                })
                .collect(),
        );
        self
    }

    /// Set the valid BG node `(index, x, y, z)` set `bot_bg_valid_nodes` returns — for the AB/AV
    /// node-rotation sticky-objective tests.
    #[must_use]
    pub fn with_bg_valid_nodes(mut self, nodes: &[(u32, f32, f32, f32)]) -> Self {
        self.0.bg_valid_nodes = nodes
            .iter()
            .map(|&(index, x, y, z)| {
                (
                    index,
                    BotPosition {
                        x,
                        y,
                        z,
                        o: 0.0,
                        map_id: 0,
                    },
                )
            })
            .collect();
        self
    }

    /// Place a gameobject `handle` at `(x, y, z)` so `gameobject_position(handle)` returns it — for
    /// the ground-hazard avoidance leaf.
    #[must_use]
    pub fn with_gameobject_position(mut self, handle: u64, x: f32, y: f32, z: f32) -> Self {
        self.0.go_positions.insert(
            handle,
            BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id: 0,
            },
        );
        self
    }

    /// Set the world position `get_player_position(guid)` returns for a player.
    #[must_use]
    pub fn with_player_position(mut self, guid: u64, x: f32, y: f32, z: f32) -> Self {
        self.0.player_positions.insert(
            guid,
            BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id: 0,
            },
        );
        self
    }

    /// Set a non-empty safe position so `get_safe_position` returns `Some`.
    /// The exact coordinates match the legacy `TestInterface` defaults.
    #[must_use]
    pub fn with_safe_pos(mut self) -> Self {
        self.0.safe_pos = Some(BotPosition {
            x: 1.0,
            y: 2.0,
            z: 3.0,
            o: 0.0,
            map_id: 0,
        });
        self
    }

    /// Mutably set (or clear) the safe/flee position between ticks — lets a test model the
    /// enemy-aware flee solver returning a DIFFERENT point on successive ticks (the "surrounded pack"
    /// oscillation) so `move_to_safe`'s stickiness can be asserted.
    pub fn set_safe_pos(&mut self, pos: Option<BotPosition>) {
        self.0.safe_pos = pos;
    }

    /// Set the default `unit_distance` returned for any unit not explicitly
    /// configured.
    #[must_use]
    pub fn with_unit_dist(mut self, dist: f32) -> Self {
        self.0.default_unit_distance = dist;
        self
    }

    /// Force `master_location()` to report the master at `(map_id, x, y, z)` — for cross-map follow.
    #[must_use]
    pub fn with_master_location(mut self, map_id: u32, x: f32, y: f32, z: f32) -> Self {
        self.0.master_location = Some((
            map_id,
            BotPosition {
                x,
                y,
                z,
                o: 0.0,
                map_id,
            },
        ));
        self
    }

    /// Queue a core notice for the bot's brain (see `World::bot_notices`).
    #[must_use]
    pub fn with_notice(mut self, notice: crate::world::BotNotice) -> Self {
        self.0.notices.push(notice);
        self
    }

    /// Force `master_follow_aim()` — where the bot should head instead of the master itself.
    #[must_use]
    pub fn with_master_follow_aim(mut self, aim: crate::world::FollowAim) -> Self {
        self.0.master_follow_aim = Some(aim);
        self
    }

    /// Configure `get_random_point_nearby` to return the given coordinates.
    #[must_use]
    pub fn with_wander_point(mut self, x: f32, y: f32, z: f32) -> Self {
        self.0.random_point_nearby = Some(BotPosition {
            x,
            y,
            z,
            o: 0.0,
            map_id: 0,
        });
        self
    }

    /// Configure the taxi mock: `node` is the nearest flight master position
    /// (`None` = no taxi network), `can_fly` is the `take_taxi_toward` result.
    #[must_use]
    pub fn with_taxi(mut self, node: Option<BotPosition>, can_fly: bool) -> Self {
        {
            let s = &mut self.0;
            s.nearest_taxi_node = node;
            s.has_taxi_route = node.is_some() && can_fly;
            s.take_taxi_result = can_fly;
        }
        self
    }

    /// Configure the `cross_continent_travel` mock result `(state, dock)`.
    #[must_use]
    pub fn with_cross_continent(mut self, state: u8, dock: Option<BotPosition>) -> Self {
        self.0.cross_continent = (state, dock);
        self
    }

    /// Configure the handle returned by `active_escort_npc` (0 = no escort).
    #[must_use]
    pub fn with_escort_npc(mut self, handle: UnitHandle) -> Self {
        self.0.active_escort_npc = handle;
        self
    }

    /// Configure the `bot_greet_nearby_player` result.
    #[must_use]
    pub fn with_greet(mut self, greet: bool) -> Self {
        self.0.bot_greet_result = greet;
        self
    }

    /// Let `mount_up` succeed (the bot knows a mount).
    #[must_use]
    pub fn with_mount(mut self) -> Self {
        self.0.can_mount = true;
        self
    }

    /// Put the bot in a capital city (`is_in_capital`).
    #[must_use]
    pub fn in_capital(mut self) -> Self {
        self.0.in_capital = true;
        self
    }

    /// Borrow the underlying `MockState` mutably for ad-hoc setup or
    /// inspection from a test body.
    pub fn with_state<R>(&mut self, f: impl FnOnce(&mut MockState) -> R) -> R {
        f(&mut self.0)
    }

    /// Snapshot of every event recorded so far (oldest first).
    pub fn events(&self) -> Vec<MockEvent> {
        self.0.events.clone()
    }

    /// The most recent recorded event, if any.
    pub fn last_event(&self) -> Option<MockEvent> {
        self.0.events.last().cloned()
    }

    /// Clear the event log without touching any other state.
    pub fn clear_events(&mut self) {
        self.0.events.clear();
    }

    /// Advance simulated game time by `ms`. Decays per-spell cooldowns.
    pub fn tick(&mut self, ms: u32) {
        let s = &mut self.0;
        s.world_snap.server_time_ms = s.world_snap.server_time_ms.saturating_add(u64::from(ms));
        for cd in s.spell_cooldown_ms.values_mut() {
            *cd = cd.saturating_sub(ms);
        }
    }

    /// Push an aura onto a unit's aura list.
    pub fn inject_aura(&mut self, target: UnitHandle, aura: BotAuraInfo) {
        self.0.auras.entry(target).or_default().push(aura);
    }

    /// Set the bot's current target on the world snapshot.
    pub fn set_self_target(&mut self, target: UnitHandle) {
        self.0.world_snap.self_.current_target = target;
    }

    /// Replace the bot's own unit state (what `bot_self`/`unit_*` resolve to).
    pub fn set_self(&mut self, unit: MockUnit) {
        self.0.world_snap.self_ = unit;
    }

    /// Replace the entire bot/group/zone context the `bot_*` accessors read.
    pub fn set_world(&mut self, world: MockBot) {
        self.0.world_snap = world;
    }

    /// Set the bot's active group members (and `group_size`) for tests.
    pub fn set_group(&mut self, members: &[UnitHandle]) {
        let s = &mut self.0;
        s.world_snap.group_size = u8::try_from(members.len().min(40)).unwrap_or(40);
        s.world_snap.group_members = [0; 40];
        for (slot, &h) in s.world_snap.group_members.iter_mut().zip(members.iter()) {
            *slot = h;
        }
    }

    /// Set whether a real human player is within range (backs `bot_human_player_nearby`).
    pub fn set_human_player_nearby(&mut self, v: bool) {
        self.0.world_snap.human_player_nearby = v;
    }

    /// Mark `unit` as wearing raid-target `icon` (0..8) for tests.
    pub fn set_raid_target_icon(&mut self, icon: u8, unit: UnitHandle) {
        if let Some(slot) = self
            .0
            .world_snap
            .group_raid_target_icons
            .get_mut(icon as usize)
        {
            *slot = unit;
        }
    }
}

fn boxed<T>(v: Vec<T>) -> OwnedList<T> {
    OwnedList::from_boxed_slice(v.into_boxed_slice())
}

fn record(state: &mut MockState, event: MockEvent) {
    state.events.push(event);
}

/* ── Builder ─────────────────────────────────────────────────────────────── */

/// Fluent builder for [`MockWorld`]. Every setter mutates an in-progress
/// `MockState` and returns `self` so calls can be chained.
#[derive(Default)]
pub struct MockWorldBuilder {
    state: MockState,
}

impl MockWorldBuilder {
    #[must_use]
    pub fn build(self) -> MockWorld {
        MockWorld(self.state)
    }

    /* snapshots */
    #[must_use]
    pub fn world_snap(mut self, snap: MockBot) -> Self {
        self.state.world_snap = snap;
        self
    }
    #[must_use]
    pub fn self_snap(mut self, snap: MockUnit) -> Self {
        self.state.world_snap.self_ = snap;
        self
    }
    #[must_use]
    pub fn unit(mut self, h: UnitHandle, snap: MockUnit) -> Self {
        self.state.units.insert(h, snap);
        self
    }
    #[must_use]
    pub fn unit_distance(mut self, h: UnitHandle, dist: f32) -> Self {
        self.state.unit_distance.insert(h, dist);
        self
    }
    #[must_use]
    pub fn default_unit_distance(mut self, dist: f32) -> Self {
        self.state.default_unit_distance = dist;
        self
    }
    /// `unit` is of creature rank `rank` (`1` elite, `2` rare elite, `3` boss, `4` rare).
    #[must_use]
    pub fn creature_rank(mut self, unit: UnitHandle, rank: u8) -> Self {
        self.state.creature_ranks.insert(unit, rank);
        self
    }
    /// Pulling `unit` also pulls `mates` (its linked / spawn-group pack).
    #[must_use]
    pub fn pack_mates(mut self, unit: UnitHandle, mates: Vec<UnitHandle>) -> Self {
        self.state.pack_mates.insert(unit, mates);
        self
    }
    /// `unit` aggroes on sight on a bot within `reach` yards of it.
    #[must_use]
    pub fn aggro_reach(mut self, unit: UnitHandle, reach: f32) -> Self {
        self.state.aggro_reach.insert(unit, reach);
        self
    }
    /// A human stands at `(x, y)` on the bot's map.
    #[must_use]
    pub fn human_at(mut self, x: f32, y: f32) -> Self {
        self.state.human_points.push((x, y));
        self
    }
    /// The dead bot's corpse lies at `pos`.
    #[must_use]
    pub fn corpse_at(mut self, pos: BotPosition) -> Self {
        self.state.corpse_pos = Some(pos);
        self
    }
    /// The dead bot's corpse lies at `pos` on map `pos.map_id` — another map than the bot's for a
    /// ghost released out of an instance (`corpse_location`).
    #[must_use]
    pub fn corpse_location(mut self, pos: BotPosition) -> Self {
        self.state.corpse_location = Some(pos);
        self
    }
    /// The dead bot's graveyard is at `pos`.
    #[must_use]
    pub fn graveyard_at(mut self, pos: BotPosition) -> Self {
        self.state.graveyard_pos = Some(pos);
        self
    }

    /* nearby */
    #[must_use]
    pub fn nearby_hostile(mut self, units: Vec<UnitHandle>) -> Self {
        self.state.nearby_hostile = units;
        self
    }
    #[must_use]
    pub fn nearby_friendly(mut self, units: Vec<UnitHandle>) -> Self {
        self.state.nearby_friendly = units;
        self
    }
    #[must_use]
    pub fn attackers(mut self, units: Vec<UnitHandle>) -> Self {
        self.state.attackers = units;
        self
    }
    #[must_use]
    pub fn nearby_lootable(mut self, units: Vec<UnitHandle>) -> Self {
        self.state.nearby_lootable = units;
        self
    }
    #[must_use]
    pub fn nearby_npcs(mut self, units: Vec<UnitHandle>) -> Self {
        self.state.nearby_npcs = units;
        self
    }
    #[must_use]
    pub fn nearby_enemies(mut self, units: Vec<UnitHandle>) -> Self {
        self.state.nearby_enemies = units;
        self
    }
    #[must_use]
    pub fn nearby_gossip_npcs(mut self, units: Vec<UnitHandle>) -> Self {
        self.state.nearby_gossip_npcs = units;
        self
    }
    #[must_use]
    pub fn nearby_gatherables(mut self, gos: Vec<u64>) -> Self {
        self.state.nearby_gatherables = gos;
        self
    }

    /* auras / threat */
    #[must_use]
    pub fn global_aura(mut self, spell_id: SpellId) -> Self {
        self.state.global_auras.insert(spell_id.0);
        self
    }
    #[must_use]
    pub fn aura(mut self, unit: UnitHandle, aura: BotAuraInfo) -> Self {
        self.state.auras.entry(unit).or_default().push(aura);
        self
    }
    #[must_use]
    pub fn auras(mut self, unit: UnitHandle, auras: Vec<BotAuraInfo>) -> Self {
        self.state.auras.insert(unit, auras);
        self
    }
    #[must_use]
    pub fn threat(mut self, target: UnitHandle, list: Vec<BotThreatEntry>) -> Self {
        self.state.threat.insert(target, list);
        self
    }

    /* spells */
    #[must_use]
    pub fn knows_spell(mut self, spell_id: u32) -> Self {
        self.state.knows_spell.insert(spell_id);
        self
    }
    #[must_use]
    pub fn spell_cooldown(mut self, spell_id: u32, ms: u32) -> Self {
        self.state.spell_cooldown_ms.insert(spell_id, ms);
        self
    }
    #[must_use]
    pub fn spell_info(mut self, spell_id: u32, info: BotSpellInfo) -> Self {
        self.state.spell_info.insert(spell_id, info);
        self
    }
    #[must_use]
    pub fn bot_spells(mut self, spells: Vec<u32>) -> Self {
        self.state.bot_spells = spells;
        self
    }
    #[must_use]
    pub fn random_bot_spell_ids(mut self, ids: Vec<u32>) -> Self {
        self.state.random_bot_spell_ids = ids;
        self
    }
    #[must_use]
    pub fn can_cast_default(mut self, ok: bool) -> Self {
        self.state.can_cast_default = ok;
        self
    }
    /// `can_cast` refuses `spell_id` (it cannot be paid for, has no reagent, …).
    #[must_use]
    pub fn cannot_cast(mut self, spell_id: u32) -> Self {
        self.state.uncastable.insert(spell_id);
        self
    }
    /// The live map refused `spell_id` on the last apply (the native refusal hold).
    #[must_use]
    pub fn cast_refused(mut self, spell_id: u32) -> Self {
        self.state.refused_casts.insert(spell_id);
        self
    }
    /// `can_attack` refuses `unit` (it is crowd-controlled, evading, …).
    /// Report `unit` as attackable (`is_attackable`).
    #[must_use]
    pub fn attackable(mut self, unit: UnitHandle) -> Self {
        self.state.attackable.insert(unit);
        self
    }
    #[must_use]
    pub fn unattackable(mut self, unit: UnitHandle) -> Self {
        self.state.unattackable.insert(unit);
        self
    }
    /// `unit` is held by a damage-broken crowd control (polymorph, shackle, sap, …).
    #[must_use]
    pub fn crowd_controlled(mut self, unit: UnitHandle) -> Self {
        self.state.crowd_controlled.insert(unit);
        self
    }
    /// `spell_id` starts a `ms` global cooldown (`0` = off the GCD).
    #[must_use]
    pub fn spell_gcd(mut self, spell_id: u32, ms: u32) -> Self {
        self.state.spell_gcd_ms.insert(spell_id, ms);
        self
    }

    /* inventory / items */
    #[must_use]
    pub fn item_in_bags(mut self, item_id: u32, count: u32) -> Self {
        self.state.bag_items.insert(item_id, count);
        self
    }
    /// Seed the food/drink item `find_food_drink_in_bags` returns, so a bot in
    /// a recovery test actually has something to eat/drink.
    #[must_use]
    pub fn food_drink_in_bags(mut self, item_id: u32) -> Self {
        self.state.food_drink_in_bags = item_id;
        self
    }
    #[must_use]
    pub fn item_max_stack(mut self, item_id: u32, stack: u32) -> Self {
        self.state.item_max_stack.insert(item_id, stack);
        self
    }
    #[must_use]
    pub fn item_quality(mut self, item_id: u32, quality: u32) -> Self {
        self.state.item_quality.insert(item_id, quality);
        self
    }
    #[must_use]
    pub fn item_info(mut self, item_id: u32, name: impl Into<String>, quality: u8) -> Self {
        self.state.item_info.insert(item_id, (name.into(), quality));
        self
    }
    #[must_use]
    pub fn equipped_weapon_subclass(mut self, slot: u8, subclass: u32) -> Self {
        self.state.equipped_weapon_subclass.insert(slot, subclass);
        self
    }
    #[must_use]
    pub fn equipped_ranged_subclass(mut self, subclass: u32) -> Self {
        self.state.equipped_ranged_subclass = subclass;
        self
    }
    #[must_use]
    pub fn current_ammo_id(mut self, ammo: u32) -> Self {
        self.state.current_ammo_id = ammo;
        self
    }
    #[must_use]
    pub fn empty_bag_slots(mut self, slots: u32) -> Self {
        self.state.empty_bag_slots = slots;
        self
    }
    #[must_use]
    pub fn inventory_items(mut self, items: Vec<BotInventoryItem>) -> Self {
        self.state.inventory_items = items;
        self
    }
    #[must_use]
    pub fn equipped_items(mut self, items: Vec<BotInventoryItem>) -> Self {
        self.state.equipped_items = items;
        self
    }
    #[must_use]
    pub fn bank_items(mut self, items: Vec<BotInventoryItem>) -> Self {
        self.state.bank_items = items;
        self
    }
    #[must_use]
    pub fn mail_items(mut self, items: Vec<BotInventoryItem>) -> Self {
        self.state.mail_items = items;
        self
    }

    /* factory refresh */
    #[must_use]
    pub fn cheat_mask(mut self, mask: u32) -> Self {
        self.state.cheat_mask = mask;
        self
    }

    /* factory prepare / config flags */
    #[must_use]
    pub fn disable_random_levels(mut self, disabled: bool) -> Self {
        self.state.disable_random_levels = disabled;
        self
    }
    #[must_use]
    pub fn random_bot_show_helmet(mut self, show: bool) -> Self {
        self.state.random_bot_show_helmet = show;
        self
    }
    #[must_use]
    pub fn random_bot_show_cloak(mut self, show: bool) -> Self {
        self.state.random_bot_show_cloak = show;
        self
    }

    /* factory randomize orchestration */
    #[must_use]
    pub fn is_random_bot(mut self, v: bool) -> Self {
        self.state.is_random_bot = v;
        self
    }
    #[must_use]
    pub fn has_real_player_master(mut self, v: bool) -> Self {
        self.state.has_real_player_master = v;
        self
    }
    #[must_use]
    pub fn is_in_real_guild(mut self, v: bool) -> Self {
        self.state.is_in_real_guild = v;
        self
    }
    #[must_use]
    pub fn min_enchanting_bot_level(mut self, level: u32) -> Self {
        self.state.min_enchanting_bot_level = level;
        self
    }
    #[must_use]
    pub fn money(mut self, amount: u32) -> Self {
        self.state.money = amount;
        self
    }
    /// Every vendor sells a lot of `item` for `price` copper (`vendor_item_price`).
    #[must_use]
    pub fn vendor_price(mut self, item: u32, price: u32) -> Self {
        self.state.vendor_prices.insert(item, price);
        self
    }
    /// The bot's ranged weapon is broken (`bot_ranged_weapon_broken`).
    #[must_use]
    pub fn ranged_weapon_broken(mut self, broken: bool) -> Self {
        self.state.ranged_weapon_broken = broken;
        self
    }

    /* skills */
    #[must_use]
    pub fn skill(mut self, skill_id: u32, value: u32, max: u32) -> Self {
        self.state.skills.insert(skill_id, (value, max));
        self
    }
    #[must_use]
    pub fn skills(mut self, skills: &[u32]) -> Self {
        for &id in skills {
            self.state.skills.entry(id).or_insert((1, 1));
        }
        self
    }

    /* talents */
    #[must_use]
    pub fn class_talents(mut self, spec_no: u8, talents: Vec<BotTalentEntry>) -> Self {
        self.state.class_talents.insert(spec_no, talents);
        self
    }
    #[must_use]
    pub fn free_talent_points(mut self, n: u32) -> Self {
        self.state.free_talent_points = n;
        self
    }
    #[must_use]
    pub fn spec_tab(mut self, tab: u32) -> Self {
        self.state.spec_tab = tab;
        self
    }

    /* taxi */
    #[must_use]
    pub fn taxi_nodes(mut self, team: u8, nodes: Vec<BotTaxiNode>) -> Self {
        self.state.taxi_nodes.insert(team, nodes);
        self
    }

    /* reputation */
    #[must_use]
    pub fn reputation(mut self, faction_id: u32, value: i32, standing: u8) -> Self {
        self.state.reputations.insert(
            faction_id,
            BotReputationEntry {
                faction_id,
                value,
                standing,
            },
        );
        self.state.reputation_rank.insert(faction_id, standing);
        self
    }

    /* quests */
    #[must_use]
    pub fn quest(mut self, quest_id: u32, complete: bool) -> Self {
        self.state
            .quest_log
            .push(BotQuestInfo { quest_id, complete });
        self
    }
    /// Mark `quest_id` as eligible for the bot — the factory
    /// `quest_is_eligible_for_bot` predicate returns true for anything in this
    /// set.
    #[must_use]
    pub fn eligible_quest(mut self, quest_id: u32) -> Self {
        self.state.eligible_quests.insert(quest_id);
        self
    }

    /// Set the owning account id returned by `bot_get_account_id`.
    #[must_use]
    pub fn account_id(mut self, id: u32) -> Self {
        self.state.account_id = id;
        self
    }

    /// Set the bot's current guild id returned by `factory_bot_guild_id`.
    /// `0` = "not in a guild" (the default).
    #[must_use]
    pub fn bot_guild_id(mut self, id: u32) -> Self {
        self.state.bot_guild_id = id;
        self
    }

    /// Register a guild summary returned by `factory_query_guild_summary`
    /// for `guild_id`.
    #[must_use]
    pub fn guild_summary(mut self, guild_id: u32, summary: crate::GuildSummary) -> Self {
        self.state.guild_summaries.insert(guild_id, summary);
        self
    }

    /// Register a rank-name lookup for `(guild_id, rank_id)` returned by
    /// `factory_get_guild_rank_name`.
    #[must_use]
    pub fn guild_rank_name(mut self, guild_id: u32, rank_id: u32, name: impl Into<String>) -> Self {
        self.state
            .guild_rank_names
            .insert((guild_id, rank_id), name.into());
        self
    }

    /// Pre-seed the per-bot KV store read by `factory_kv_get_u32`. Used
    /// by trade-skill tests to stash `firstSkill`/`secondSkill` and
    /// verify the cache-hit branch.
    #[must_use]
    pub fn kv(mut self, key: impl Into<String>, value: u32) -> Self {
        self.state.kv.insert(key.into(), value);
        self
    }

    /* factory equipment */

    /// Set the value returned by `factory_bot_guid_low`. Tests that need
    /// per-bot itempool queries to disambiguate (`has_same_quest_rewards`)
    /// should set this to a non-zero id.
    #[must_use]
    pub fn bot_guid_low(mut self, guid_low: u32) -> Self {
        self.state.bot_guid_low = guid_low;
        self
    }
    /// Pre-seed the equipped item id for a single slot. Returned by
    /// `factory_bot_equipped_item_in_slot`. Tests for the incremental
    /// `InitEquipment` branch use this to place the "old" item the
    /// factory must beat.
    #[must_use]
    pub fn equipped_item_in_slot(mut self, slot: u8, item_id: u32) -> Self {
        self.state.equipped_item_in_slot.insert(slot, item_id);
        self
    }
    /// Pre-seed the value returned by `factory_master_equip_gear_score`.
    /// `Some(gs)` makes the sync-with-master tail log; `None` matches the
    /// "no master" default.
    #[must_use]
    pub fn master_equip_gear_score(mut self, gs: u32) -> Self {
        self.state.master_equip_gear_score = Some(gs);
        self
    }

    /* factory pet */

    /// Pre-seed the bot with an existing pet. Matches the state the
    /// mock would be in after a successful `factory_create_hunter_pet`
    /// call. `level` is the pet's level; pass `0` to reuse the bot's
    /// current level from `self_snap`.
    #[must_use]
    pub fn pet(mut self, entry: u32, family: u32, level: u32) -> Self {
        self.state.pet_entry = entry;
        self.state.pet_family = family;
        self.state.pet_level = if level == 0 {
            u32::from(self.state.world_snap.self_.level)
        } else {
            level
        };
        self.state.pet_is_alive = true;
        self
    }

    /// Pre-seed the pet's autocast-candidate spell list returned by
    /// `factory_pet_autocast_candidate_spells`. Used by tests of
    /// `InitPet`'s mass-toggle pass.
    #[must_use]
    pub fn pet_autocast_candidates(mut self, candidates: Vec<u32>) -> Self {
        self.state.pet_autocast_candidates = candidates;
        self
    }

    /// Pre-seed the tameable-creatures list returned by
    /// `factory_tameable_creatures_for_bot_level`.
    #[must_use]
    pub fn tameable_creatures(mut self, creatures: Vec<PetCreature>) -> Self {
        self.state.tameable_creatures = creatures;
        self
    }

    /* random */
    #[must_use]
    pub fn random_seq(mut self, seq: Vec<u32>) -> Self {
        self.state.rng_seq = RefCell::new(seq.into());
        self
    }
    #[must_use]
    pub fn random_default(mut self, n: u32) -> Self {
        self.state.rng_default = n;
        self
    }

    /* factory pickers */
    #[must_use]
    pub fn potion_pick(mut self, level: u32, effect: u32, item: ItemId) -> Self {
        self.state.potion_picks.insert((level, effect), item);
        self
    }
    #[must_use]
    pub fn food_pick(mut self, level: u32, category: u32, item: ItemId) -> Self {
        self.state.food_picks.insert((level, category), item);
        self
    }
    #[must_use]
    pub fn trade_pick(mut self, level: u32, item: u32) -> Self {
        self.state.trade_picks.insert(level, item);
        self
    }
    #[must_use]
    pub fn ammo_pick(mut self, level: u32, subclass: u32, item: u32) -> Self {
        self.state.ammo_picks.insert((level, subclass), item);
        self
    }

    /* positioning */
    #[must_use]
    pub fn safe_pos(mut self, pos: BotPosition) -> Self {
        self.state.safe_pos = Some(pos);
        self
    }
    #[must_use]
    pub fn wander_point(mut self, x: f32, y: f32, z: f32) -> Self {
        self.state.random_point_nearby = Some(BotPosition {
            x,
            y,
            z,
            o: 0.0,
            map_id: 0,
        });
        self
    }
    #[must_use]
    pub fn can_reach_default(mut self, ok: bool) -> Self {
        self.state.can_reach_default = ok;
        self
    }

    /* groups */
    #[must_use]
    pub fn group_tank(mut self, h: UnitHandle) -> Self {
        self.state.group_tank = Some(h);
        self
    }
    #[must_use]
    pub fn group_healer(mut self, h: UnitHandle) -> Self {
        self.state.group_healer = Some(h);
        self
    }
    #[must_use]
    pub fn group_role(mut self, h: UnitHandle, role: BotRole) -> Self {
        self.state.group_roles.insert(h, role);
        self
    }

    /* travel */
    #[must_use]
    pub fn travel_dests(mut self, dests: Vec<BotTravelDest>) -> Self {
        self.state.travel_dests = dests;
        self
    }
}

/* ── World impl ──────────────────────────────────────────────────────────── */

impl World for MockWorld {
    /* ── Snapshots ───────────────────────────────────────────────────── */

    fn bot_self(&self) -> UnitHandle {
        self.0.self_handle
    }

    fn unit_health(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).health
    }
    fn unit_max_health(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).max_health
    }
    fn unit_mana(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).mana
    }
    fn unit_max_mana(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).max_mana
    }
    fn unit_power_type(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).power_type
    }
    fn unit_class(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).class_id
    }
    fn unit_race(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).race_id
    }
    fn unit_level(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).level
    }
    // The combat-target level reader resolves from the same registered unit state as `unit_level`
    // (the trait default returns 0, which would make flee/threat level math untestable).
    fn get_unit_level(&self, target: UnitHandle) -> u8 {
        self.unit_state(target).level
    }
    fn unit_team(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).team
    }
    fn unit_role(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).role
    }
    fn unit_combo_points(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).combo_points
    }
    fn unit_shapeshift_form(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).shapeshift_form
    }
    fn unit_position(&self, unit: UnitHandle) -> BotPosition {
        self.unit_state(unit).pos
    }
    fn unit_is_alive(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).is_alive
    }
    fn unit_is_ghost(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).is_ghost
    }
    fn unit_on_taxi(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).on_taxi
    }
    fn unit_in_combat(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).in_combat
    }
    fn unit_is_casting(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).is_casting
    }
    fn unit_is_moving(&self, unit: UnitHandle) -> bool {
        // Once the movement arbiter has applied a goal, the mock bot does what it was told: it is
        // moving under any move goal and standing after a stop — the same feedback the live world
        // gives the arbiter's "already in effect" check. Before that, the fixture decides.
        if unit == self.0.self_handle
            && let Some(committed) = self.0.arbiter.committed()
        {
            return !matches!(committed.goal, crate::MoveGoal::Stop);
        }
        self.unit_state(unit).is_moving
    }
    fn unit_is_channeling(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).is_channeling
    }
    fn unit_casting_spell_id(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).casting_spell_id
    }
    fn unit_casting_progress(&self, unit: UnitHandle) -> f32 {
        self.unit_state(unit).casting_progress
    }
    fn unit_current_target(&self, unit: UnitHandle) -> UnitHandle {
        self.unit_state(unit).current_target
    }
    fn is_attackable(&self, target: UnitHandle) -> bool {
        target != 0 && self.0.attackable.contains(&target)
    }
    fn bot_is_behind(&self, _target: UnitHandle) -> bool {
        self.0.behind_target
    }
    fn can_attack(&self, target: UnitHandle) -> bool {
        // A unit the fixture marked as a nearby hostile, or one attacking the bot, is attackable.
        // Tests that set neither keep the trait default (`false`), so this is additive.
        target != 0
            && !self.0.unattackable.contains(&target)
            && !self.0.crowd_controlled.contains(&target)
            && (self.0.nearby_hostile.contains(&target) || self.0.attackers.contains(&target))
    }
    fn is_unit_cc(&self, target: UnitHandle) -> bool {
        self.0.crowd_controlled.contains(&target)
    }
    fn get_unit_with_raid_icon(&self, icon: u8) -> Option<UnitHandle> {
        // 1..=8 here; the stored array is the raw 0..=7 marker slots.
        let slot = usize::from(icon.checked_sub(1)?);
        self.0
            .world_snap
            .group_raid_target_icons
            .get(slot)
            .copied()
            .filter(|&unit| unit != 0)
    }
    fn group_set_target_icon(&mut self, target: UnitHandle, icon: u8) -> bool {
        let Some(slot) = self
            .0
            .world_snap
            .group_raid_target_icons
            .get_mut(usize::from(icon))
        else {
            return false;
        };
        *slot = target;
        record(&mut self.0, MockEvent::SetTargetIcon { target, icon });
        true
    }
    fn group_say(&mut self, msg: &str, warning: bool) -> bool {
        record(
            &mut self.0,
            MockEvent::GroupSay {
                msg: msg.to_owned(),
                warning,
            },
        );
        true
    }
    fn start_ready_check(&mut self) -> bool {
        record(&mut self.0, MockEvent::StartReadyCheck);
        true
    }
    fn unit_aura_state_mask(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).aura_state_mask
    }
    fn unit_npc_entry(&self, unit: UnitHandle) -> u32 {
        self.unit_state(unit).npc_entry
    }
    fn unit_is_mounted(&self, unit: UnitHandle) -> bool {
        self.unit_state(unit).is_mounted
    }
    fn unit_creature_type(&self, unit: UnitHandle) -> u8 {
        self.unit_state(unit).creature_type
    }

    fn bot_group_members(&self) -> UnitList {
        let s = &self.0;
        let members: Vec<UnitHandle> = s
            .world_snap
            .group_members
            .iter()
            .take(s.world_snap.group_size as usize)
            .copied()
            .filter(|&h| h != 0)
            .collect();
        OwnedList::from(members)
    }
    fn bot_group_size(&self) -> u8 {
        self.0.world_snap.group_size
    }
    fn bot_human_player_nearby(&self, _range: f32) -> bool {
        self.0.world_snap.human_player_nearby
    }
    fn human_player_near_point(&self, x: f32, y: f32, range: f32) -> bool {
        let r_sq = range * range;
        self.0
            .human_points
            .iter()
            .any(|&(hx, hy)| (hx - x).powi(2) + (hy - y).powi(2) <= r_sq)
    }
    fn bot_instance_id(&self) -> u32 {
        self.0.world_snap.instance_id
    }
    fn bot_zone_id(&self) -> u32 {
        self.0.world_snap.zone_id
    }
    fn bot_area_id(&self) -> u32 {
        self.0.world_snap.area_id
    }
    fn bot_area_level(&self) -> i32 {
        self.0.area_level
    }
    fn bot_server_time_ms(&self) -> u64 {
        self.0.world_snap.server_time_ms
    }
    fn bot_is_leader(&self) -> bool {
        self.0.world_snap.is_leader
    }
    fn bot_subgroup(&self) -> u8 {
        self.0.world_snap.subgroup
    }
    fn bot_is_raid_group(&self) -> bool {
        self.0.world_snap.is_raid_group
    }
    fn bot_in_guild(&self) -> bool {
        self.0.world_snap.in_guild
    }
    fn bot_is_guild_leader(&self) -> bool {
        self.0.world_snap.is_guild_leader
    }
    fn bot_guild_id(&self) -> u32 {
        self.0.world_snap.guild_id
    }
    fn bot_durability_pct(&self) -> u8 {
        self.0.world_snap.durability_pct
    }
    fn bot_lowest_item_durability_pct(&self) -> u8 {
        self.0.lowest_item_durability_pct.unwrap_or(100)
    }
    fn bot_repair_bill(&self) -> u32 {
        self.0.repair_bill
    }
    fn bot_cheapest_repair(&self) -> u32 {
        self.0.cheapest_repair
    }
    fn bot_bag_space_pct(&self) -> u8 {
        self.0.world_snap.bag_space_pct
    }
    fn has_sellable_items(&self) -> bool {
        self.0.has_sellable_items
    }
    fn bot_equip_gear_score(&self) -> u32 {
        self.0.world_snap.equip_gear_score
    }
    fn bot_is_overworld(&self) -> bool {
        self.0.world_snap.is_overworld
    }
    fn bot_raid_target_icon(&self, icon: u8) -> UnitHandle {
        self.0
            .world_snap
            .group_raid_target_icons
            .get(icon as usize)
            .copied()
            .unwrap_or(0)
    }
    fn bot_map_name_lower(&self) -> String {
        self.0.world_snap.map_name_lower.clone()
    }
    fn bot_area_name_lower(&self) -> String {
        self.0.world_snap.area_name_lower.clone()
    }
    fn bot_guild_name(&self) -> String {
        self.0.world_snap.guild_name.clone()
    }
    fn bot_guild_rank_name(&self) -> String {
        self.0.world_snap.guild_rank_name.clone()
    }
    fn bot_current_quest_ids(&self) -> OwnedList<u32> {
        let s = &self.0;
        let ids: Vec<u32> = s
            .world_snap
            .current_quest_ids
            .iter()
            .take(s.world_snap.current_quest_count as usize)
            .copied()
            .filter(|&q| q != 0)
            .collect();
        OwnedList::from(ids)
    }
    fn bot_just_leveled(&self) -> u8 {
        self.0.world_snap.just_leveled
    }

    /* ── Auras ───────────────────────────────────────────────────────── */

    fn has_aura(&self, unit: UnitHandle, spell_id: SpellId) -> bool {
        let s = &self.0;
        if s.global_auras.contains(&spell_id.0) {
            return true;
        }
        s.auras
            .get(&unit)
            .is_some_and(|v| v.iter().any(|a| a.spell_id == spell_id.0))
    }

    fn get_aura(&self, unit: UnitHandle, spell_id: SpellId) -> Option<BotAuraInfo> {
        self.0
            .auras
            .get(&unit)
            .and_then(|v| v.iter().find(|a| a.spell_id == spell_id.0).copied())
    }

    fn get_auras(&self, unit: UnitHandle) -> AuraList {
        let v = self.0.auras.get(&unit).cloned().unwrap_or_default();
        boxed(v)
    }

    /* ── Threat ──────────────────────────────────────────────────────── */

    fn get_threat_list(&self, target_unit: UnitHandle) -> ThreatList {
        let v = self.0.threat.get(&target_unit).cloned().unwrap_or_default();
        boxed(v)
    }

    fn get_unit_threat(&self, target_unit: UnitHandle, from_unit: UnitHandle) -> f32 {
        self.0
            .threat
            .get(&target_unit)
            .and_then(|v| v.iter().find(|t| t.unit == from_unit).map(|t| t.threat))
            .unwrap_or(0.0)
    }

    /* ── Units ───────────────────────────────────────────────────────── */

    fn unit_distance(&self, target: UnitHandle) -> f32 {
        let s = &self.0;
        s.unit_distance
            .get(&target)
            .copied()
            .unwrap_or(s.default_unit_distance)
    }

    fn master_location(&self) -> Option<(u32, BotPosition)> {
        self.0.master_location
    }

    fn master_follow_aim(&self) -> Option<crate::world::FollowAim> {
        self.0.master_follow_aim
    }

    fn bot_notices(&self, after: u64) -> Vec<crate::world::BotNotice> {
        self.0
            .notices
            .iter()
            .filter(|notice| notice.seq > after)
            .cloned()
            .collect()
    }

    fn can_cast(&self, spell_id: SpellId, _target: UnitHandle) -> bool {
        let s = &self.0;
        if s.spell_cooldown_ms.get(&spell_id.0).copied().unwrap_or(0) > 0
            || s.uncastable.contains(&spell_id.0)
            || s.refused_casts.contains(&spell_id.0)
        {
            return false;
        }
        s.can_cast_default
    }

    fn cast_recently_refused(&self, spell_id: SpellId) -> bool {
        self.0.refused_casts.contains(&spell_id.0)
    }

    fn spell_gcd_ms(&self, spell_id: SpellId) -> u32 {
        self.0
            .spell_gcd_ms
            .get(&spell_id.0)
            .copied()
            .unwrap_or(1_500)
    }

    fn spell_cooldown_ms(&self, spell_id: SpellId) -> u32 {
        self.0
            .spell_cooldown_ms
            .get(&spell_id.0)
            .copied()
            .unwrap_or(0)
    }

    fn has_los(&self, _target: UnitHandle) -> bool {
        self.0.has_los_default
    }

    fn spell_max_range(&self, spell_id: SpellId) -> f32 {
        self.0
            .spell_max_range
            .get(&spell_id.0)
            .copied()
            .unwrap_or(f32::MAX)
    }

    fn get_nearby_units(&self, _range: f32, hostile: bool) -> UnitList {
        let s = &self.0;
        let v = if hostile {
            s.nearby_hostile.clone()
        } else {
            s.nearby_friendly.clone()
        };
        boxed(v)
    }

    fn bot_is_at_flank(&self, _target: UnitHandle) -> bool {
        self.0.at_flank
    }

    fn get_player_position(&self, player_guid: u64) -> Option<BotPosition> {
        self.0.player_positions.get(&player_guid).copied()
    }

    fn has_pet(&self) -> bool {
        self.0.has_pet
    }

    fn pet_is_alive(&self) -> bool {
        self.0.pet_is_alive
    }

    fn revive_pet(&mut self) -> bool {
        record(&mut self.0, MockEvent::RevivePet);
        true
    }

    fn is_casting_interruptible(&self, _target: UnitHandle) -> bool {
        self.0.casting_interruptible
    }

    fn cast_pet_spell(&mut self, spell_id: SpellId, target: UnitHandle) -> bool {
        record(
            &mut self.0,
            MockEvent::CastPetSpell {
                spell: spell_id,
                target,
            },
        );
        self.0.pet_cast_result
    }

    fn nearby_gameobject_by_entry(&self, entry: u32, _range: f32) -> Option<u64> {
        self.0.nearby_gos.get(&entry).copied()
    }

    fn bot_bg_valid_nodes(&self, _role: u8) -> Vec<(u32, BotPosition)> {
        self.0.bg_valid_nodes.clone()
    }

    fn gameobject_hazards_by_entry(&self, entry: u32, _range: f32) -> Vec<(u64, BotPosition)> {
        if let Some(positions) = self.0.go_hazard_positions.get(&entry) {
            // Synthesise a stable per-position guid (index-based) so the hazard store dedups them.
            return positions
                .iter()
                .enumerate()
                .map(|(i, &pos)| (0x1000 + u64::try_from(i).unwrap_or(0), pos))
                .collect();
        }
        // Fall back to the single registered GO (the single-hazard test setup).
        self.0
            .nearby_gos
            .get(&entry)
            .and_then(|handle| self.0.go_positions.get(handle).map(|&pos| (*handle, pos)))
            .into_iter()
            .collect()
    }

    fn gameobject_position(&self, handle: u64) -> BotPosition {
        self.0
            .go_positions
            .get(&handle)
            .copied()
            .unwrap_or_default()
    }

    fn bot_wsg_carry_home(&self) -> Option<BotPosition> {
        self.0.wsg_carry_home
    }

    fn bot_av_endgame_target(&self, _role: u8) -> Option<BotPosition> {
        self.0.av_endgame_target
    }

    fn use_gameobject(&mut self, handle: u64) -> bool {
        record(&mut self.0, MockEvent::UseGameObject(handle));
        true
    }

    fn unit_creature_rank(&self, target: UnitHandle) -> u8 {
        self.0.creature_ranks.get(&target).copied().unwrap_or(0)
    }

    fn unit_pack_mates(&self, target: UnitHandle) -> UnitList {
        boxed(self.0.pack_mates.get(&target).cloned().unwrap_or_default())
    }

    fn unit_aggro_reach(&self, unit: UnitHandle) -> f32 {
        if !self.unit_state(unit).is_alive {
            return 0.0;
        }
        self.0.aggro_reach.get(&unit).copied().unwrap_or(0.0)
    }

    fn self_under_water(&self) -> bool {
        self.0.under_water
    }

    /// Every unit with an aggro reach whose position lies within `radius` of the point — the mock
    /// has no line of sight to hide one behind.
    fn aggro_units_near(&self, x: f32, y: f32, _z: f32, radius: f32) -> UnitList {
        let mut units: Vec<UnitHandle> = self
            .0
            .aggro_reach
            .keys()
            .copied()
            .filter(|&unit| {
                let p = self.unit_state(unit).pos;
                self.unit_aggro_reach(unit) > 0.0
                    && (p.x - x).powi(2) + (p.y - y).powi(2) <= radius * radius
            })
            .collect();
        units.sort_unstable();
        boxed(units)
    }

    /// A grid search: the bot's own spot, then rings every 5 yards out to `radius` at 16 bearings;
    /// the clear point nearest the bot (open ground everywhere — the mock has no navmesh).
    fn safe_spot_near(
        &self,
        x: f32,
        y: f32,
        z: f32,
        radius: f32,
        margin: f32,
    ) -> Option<BotPosition> {
        let me = self.0.world_snap.self_.pos;
        let threats: Vec<(f32, f32, f32)> = self
            .0
            .aggro_reach
            .keys()
            .filter_map(|&unit| {
                let reach = self.unit_aggro_reach(unit);
                let p = self.unit_state(unit).pos;
                (reach > 0.0).then_some((p.x, p.y, reach + margin))
            })
            .collect();
        let clear = |px: f32, py: f32| {
            threats
                .iter()
                .all(|&(tx, ty, r)| (px - tx).powi(2) + (py - ty).powi(2) > r * r)
        };
        // Under water the bot's own spot is the wet one (the mock's whole water model): never kept.
        let mut candidates = if self.0.under_water {
            Vec::new()
        } else {
            vec![(me.x, me.y)]
        };
        let mut ring = 5.0_f32;
        while ring <= radius {
            for step in 0..16_u8 {
                let a = f32::from(step) * std::f32::consts::TAU / 16.0;
                candidates.push((x + ring * a.cos(), y + ring * a.sin()));
            }
            ring += 5.0;
        }
        candidates
            .into_iter()
            .filter(|&(px, py)| {
                (px - x).powi(2) + (py - y).powi(2) <= radius * radius && clear(px, py)
            })
            .min_by(|a, b| {
                let da = (a.0 - me.x).powi(2) + (a.1 - me.y).powi(2);
                let db = (b.0 - me.x).powi(2) + (b.1 - me.y).powi(2);
                da.total_cmp(&db)
            })
            .map(|(px, py)| BotPosition {
                x: px,
                y: py,
                z,
                ..me
            })
    }

    fn get_corpse_position(&self) -> Option<BotPosition> {
        self.0.corpse_pos
    }

    fn corpse_location(&self) -> Option<BotPosition> {
        self.0.corpse_location
    }

    fn bot_graveyard_position(&self) -> Option<BotPosition> {
        self.0.graveyard_pos
    }

    /// Releases a dead, not-yet-ghost bot: it becomes a ghost at its graveyard.
    fn release_spirit(&mut self) -> bool {
        let me = &mut self.0.world_snap.self_;
        if me.is_alive || me.is_ghost {
            return false;
        }
        me.is_ghost = true;
        if let Some(grave) = self.0.graveyard_pos {
            self.0.world_snap.self_.pos = grave;
        }
        record(&mut self.0, MockEvent::ReleaseSpirit);
        true
    }

    /// Revives a ghost that stands within 10 yards of its graveyard.
    fn use_spirit_healer(&mut self) -> bool {
        let me = self.0.world_snap.self_;
        let near = self
            .0
            .graveyard_pos
            .is_some_and(|g| (g.x - me.pos.x).powi(2) + (g.y - me.pos.y).powi(2) <= 100.0);
        if !me.is_ghost || !near {
            return false;
        }
        let me = &mut self.0.world_snap.self_;
        me.is_ghost = false;
        me.is_alive = true;
        record(&mut self.0, MockEvent::UseSpiritHealer);
        true
    }

    /// Revives a ghost that stands within 5 yards of its corpse.
    fn reclaim_corpse(&mut self) -> bool {
        let me = self.0.world_snap.self_;
        let near = self.0.corpse_pos.is_some_and(|c| {
            // upstream: `CORPSE_RECLAIM_RADIUS` (39 yards).
            (c.x - me.pos.x).powi(2) + (c.y - me.pos.y).powi(2) <= 39.0 * 39.0
        });
        if !me.is_ghost || !near {
            return false;
        }
        let me = &mut self.0.world_snap.self_;
        me.is_ghost = false;
        me.is_alive = true;
        record(&mut self.0, MockEvent::ReclaimCorpse);
        true
    }

    fn get_attackers(&self) -> UnitList {
        boxed(self.0.attackers.clone())
    }

    fn bot_equipped_weapon_subclass(&self, slot: u8) -> u32 {
        self.0
            .equipped_weapon_subclass
            .get(&slot)
            .copied()
            .unwrap_or(u32::MAX)
    }

    fn bot_item_count(&self, item_id: ItemId) -> u32 {
        self.0.bag_items.get(&item_id.0).copied().unwrap_or(0)
    }

    fn knows_spell(&self, spell_id: SpellId) -> bool {
        self.0.knows_spell.contains(&spell_id.0)
    }

    /* ── Pathfinding / positioning ───────────────────────────────────── */

    fn get_behind_position(&self, _target: UnitHandle, _distance: f32) -> BotPosition {
        BotPosition::default()
    }

    fn get_safe_position(&self, _search_radius: f32) -> Option<BotPosition> {
        self.0.safe_pos
    }

    fn get_spread_position(
        &self,
        _center: UnitHandle,
        _radius: f32,
        _idx: u8,
        _total: u8,
    ) -> BotPosition {
        BotPosition::default()
    }

    fn can_reach(&self, _x: f32, _y: f32, _z: f32) -> bool {
        self.0.can_reach_default
    }

    fn nav_can_pathfind_to(&mut self, x: f32, y: f32, _z: f32) -> bool {
        self.0.can_reach_default
            && !self
                .0
                .unpathable
                .iter()
                .any(|&(ux, uy)| (ux - x).hypot(uy - y) <= 1.0)
    }

    /* ── Commands ────────────────────────────────────────────────────── */

    fn cast_spell(&mut self, spell_id: SpellId, target: UnitHandle) -> bool {
        record(
            &mut self.0,
            MockEvent::CastSpell {
                spell: spell_id,
                target,
            },
        );
        true
    }

    fn cast_spell_pos(&mut self, spell_id: SpellId, x: f32, y: f32, z: f32) -> bool {
        record(
            &mut self.0,
            MockEvent::CastSpellPos {
                spell: spell_id,
                x,
                y,
                z,
            },
        );
        true
    }

    fn movement_arbiter(&mut self) -> Option<&mut crate::MovementArbiter> {
        Some(&mut self.0.arbiter)
    }

    fn move_to(&mut self, x: f32, y: f32, z: f32) -> bool {
        if self.movement_intercept(crate::MoveGoal::MoveTo { x, y, z }) {
            return true;
        }
        record(&mut self.0, MockEvent::MoveTo { x, y, z });
        true
    }

    fn teleport_to(&mut self, map_id: u32, x: f32, y: f32, z: f32, _o: f32) -> bool {
        record(&mut self.0, MockEvent::Teleport { map_id, x, y, z });
        true
    }

    fn factory_repair_all_free(&mut self) -> usize {
        record(&mut self.0, MockEvent::RepairAllFree);
        0
    }

    fn summon_to_player(&mut self, requester_guid: u64) -> bool {
        record(&mut self.0, MockEvent::SummonToPlayer(requester_guid));
        true
    }

    fn set_travel_target(&mut self, map: u32, x: f32, y: f32, z: f32) {
        if self.movement_intercept(crate::MoveGoal::Travel { map, x, y, z }) {
            return;
        }
        record(&mut self.0, MockEvent::SetTravelTarget { map, x, y, z });
    }

    #[cfg(feature = "bot-debug")]
    fn travel_route(&self) -> Option<crate::BotTravelRoute> {
        self.0.travel_route.clone()
    }

    #[cfg(feature = "bot-debug")]
    fn unit_move_path(&self, unit: UnitHandle) -> Vec<(f32, f32, f32)> {
        self.0.move_paths.get(&unit).cloned().unwrap_or_default()
    }

    fn follow(&mut self, target: UnitHandle, dist: f32, angle: f32) -> bool {
        if self.movement_intercept(crate::MoveGoal::Follow {
            target,
            dist,
            angle,
        }) {
            return true;
        }
        record(
            &mut self.0,
            MockEvent::Follow {
                target,
                dist,
                angle,
            },
        );
        true
    }

    /// Models the native world's chase exactly — the same [`crate::chase::plan_chase`] decision,
    /// with each mover recorded as the event the native one amounts to: a contact pursuit as
    /// [`MockEvent::Chase`] (never a follow at `dist`, which is what let a ranged approach that ran
    /// casters into melee pass every mock test), an offset follow as [`MockEvent::Follow`], and a
    /// ranged approach as a [`MockEvent::MoveTo`] to its stop point.
    fn chase(&mut self, target: UnitHandle, dist: f32, angle: f32) -> bool {
        if self.movement_intercept(crate::MoveGoal::Chase {
            target,
            dist,
            angle,
        }) {
            return true;
        }
        let me = self.unit_position(self.bot_self());
        let them = self.unit_position(target);
        let cur = self.unit_distance(target);
        match crate::chase::plan_chase(&me, &them, cur, dist, angle) {
            crate::chase::ChasePlan::Contact => {
                record(&mut self.0, MockEvent::Chase(target));
                true
            }
            crate::chase::ChasePlan::Offset { dist, angle } => self.follow(target, dist, angle),
            crate::chase::ChasePlan::Standoff { x, y, z } => self.move_to(x, y, z),
            crate::chase::ChasePlan::InRange => false,
        }
    }

    fn stop_moving(&mut self) -> bool {
        if self.movement_intercept(crate::MoveGoal::Stop) {
            return true;
        }
        record(&mut self.0, MockEvent::StopMoving);
        true
    }

    fn set_facing(&mut self, angle: f32) {
        record(&mut self.0, MockEvent::SetFacing(angle));
    }

    fn attack(&mut self, target: UnitHandle) -> bool {
        record(&mut self.0, MockEvent::Attack(target));
        true
    }

    fn select_target(&mut self, target: UnitHandle) -> bool {
        // The selection IS the bot's current target, as on the live map (`unit_target` reads it).
        self.0.world_snap.self_.current_target = target;
        record(&mut self.0, MockEvent::SelectTarget(target));
        true
    }

    fn pet_attack(&mut self, target: UnitHandle) -> bool {
        record(&mut self.0, MockEvent::PetAttack(target));
        true
    }

    fn pet_react_state(&self) -> Option<crate::PetReactState> {
        self.0.has_pet.then_some(self.0.pet_react)
    }

    fn set_pet_react_state(&mut self, state: crate::PetReactState) -> bool {
        if !self.0.has_pet {
            return false;
        }
        self.0.pet_react = state;
        record(&mut self.0, MockEvent::SetPetReact(state));
        true
    }

    fn is_quest_objective_creature(&self, entry: u32) -> bool {
        self.0.quest_objective_entries.contains(&entry)
    }

    fn use_nearby_quest_object(&mut self, _range: f32) -> bool {
        self.0.use_quest_object_result
    }

    fn nearest_taxi_node_pos(&self) -> Option<BotPosition> {
        self.0.nearest_taxi_node
    }

    fn has_taxi_route_to(&self, _dest_map: u32, _x: f32, _y: f32, _z: f32) -> bool {
        self.0.has_taxi_route
    }

    fn city_elevator_travel(&mut self, _x: f32, _y: f32, _z: f32) -> (u8, Option<BotPosition>) {
        self.0.city_elevator
    }

    fn take_taxi_toward(&mut self, _dest_map: u32, _x: f32, _y: f32, _z: f32) -> bool {
        self.0.take_taxi_result
    }

    fn cross_continent_travel(&mut self, _dest_map: u32) -> (u8, Option<BotPosition>) {
        self.0.cross_continent
    }

    fn active_escort_npc(&self) -> UnitHandle {
        self.0.active_escort_npc
    }

    fn bot_greet_nearby_player(&mut self, line: &str) -> bool {
        if self.0.bot_greet_result {
            record(
                &mut self.0,
                MockEvent::Greet {
                    line: line.to_owned(),
                },
            );
        }
        self.0.bot_greet_result
    }

    fn set_stand_state(&mut self, state: u8) -> bool {
        self.0.stand_state = state;
        record(&mut self.0, MockEvent::StandState(state));
        true
    }

    fn yell(&mut self, msg: &str) -> bool {
        record(&mut self.0, MockEvent::Yell(msg.to_owned()));
        true
    }

    fn say_channel(&mut self, channel: &str, msg: &str) -> bool {
        record(
            &mut self.0,
            MockEvent::ChannelSay {
                channel: channel.to_owned(),
                msg: msg.to_owned(),
            },
        );
        true
    }

    fn say_trade(&mut self, msg: &str) -> bool {
        record(
            &mut self.0,
            MockEvent::ChannelSay {
                channel: "Trade".to_owned(),
                msg: msg.to_owned(),
            },
        );
        true
    }

    fn is_in_capital(&self) -> bool {
        self.0.in_capital
    }

    fn do_text_emote(&mut self, emote_id: u32) -> bool {
        record(&mut self.0, MockEvent::TextEmote(emote_id));
        true
    }

    fn emote(&mut self, emote_id: u32) -> bool {
        record(&mut self.0, MockEvent::Emote(emote_id));
        true
    }

    fn is_mounted(&self) -> bool {
        self.0.mounted
    }

    fn mount_up(&mut self) -> bool {
        if !self.0.can_mount {
            return false;
        }
        self.0.mounted = true;
        record(&mut self.0, MockEvent::MountUp);
        true
    }

    fn dismount(&mut self) -> bool {
        if !self.0.mounted {
            return false;
        }
        self.0.mounted = false;
        record(&mut self.0, MockEvent::Dismount);
        true
    }

    fn auto_attack(&mut self, enable: bool) -> bool {
        record(&mut self.0, MockEvent::AutoAttack(enable));
        true
    }
    fn auto_shoot(&mut self, target: UnitHandle) -> bool {
        // Ranged slot 2 holds the bow / gun / wand; an empty slot has no ranged attack.
        if self.bot_equipped_weapon_subclass(2) == u32::MAX {
            return false;
        }
        record(&mut self.0, MockEvent::AutoShoot(target));
        true
    }
    fn stop_auto_shoot(&mut self) {
        record(&mut self.0, MockEvent::StopAutoShoot);
    }

    fn say(&mut self, msg: &str, lang: u32) -> bool {
        record(
            &mut self.0,
            MockEvent::Say {
                msg: msg.to_string(),
                lang,
            },
        );
        true
    }

    fn bot_mount_special_anim(&mut self) -> bool {
        // The relay reaches nobody in a unit test; report success so the gate-open path is testable.
        true
    }

    fn bot_injured_friendly_npc_nearby(&self, _range: f32) -> bool {
        self.0.injured_friendly_npc
    }

    fn bot_leave_far_away_facts(&self) -> Option<crate::BotLeaveFarAwayFacts> {
        self.0.leave_far_away_facts
    }

    fn bot_in_battleground_queue(&self) -> bool {
        self.0.in_battleground_queue
    }

    fn spell_applies_fear(&self, spell_id: u32) -> bool {
        self.0.fear_spells.contains(&spell_id)
    }

    fn bot_rooted_party_member(&self) -> UnitHandle {
        self.0.rooted_party_member
    }

    fn bot_weapon_enchanted(&self, slot: u8) -> bool {
        self.0
            .enchanted_weapons
            .get(usize::from(slot))
            .copied()
            .unwrap_or(false)
    }

    fn use_item_on_weapon(&mut self, item_id: ItemId, hand: u8) -> bool {
        record(
            &mut self.0,
            MockEvent::UseItemOnWeapon {
                item: item_id,
                hand,
            },
        );
        true
    }

    fn pending_summoner(&self) -> Option<(UnitHandle, bool)> {
        self.0.pending_summoner
    }

    fn meeting_stones(&self) -> std::sync::Arc<[crate::MeetingStone]> {
        std::sync::Arc::from(self.0.meeting_stones.clone())
    }

    fn lfg_board(&self) -> std::sync::Arc<crate::LfgBoard> {
        std::sync::Arc::new(self.0.lfg_board.clone())
    }

    fn lfg_join(&mut self, area_id: u32) -> bool {
        record(&mut self.0, MockEvent::LfgJoin { area_id });
        true
    }

    fn lfg_leave(&mut self) -> bool {
        record(&mut self.0, MockEvent::LfgLeave);
        true
    }

    fn invite_to_group(&mut self, target_guid: UnitHandle) -> bool {
        record(&mut self.0, MockEvent::InviteToGroup(target_guid));
        true
    }

    fn join_group_of(&mut self, leader: UnitHandle, convert_to_raid: bool) -> bool {
        record(
            &mut self.0,
            MockEvent::JoinGroupOf {
                leader,
                convert_to_raid,
            },
        );
        true
    }

    fn request_group_need(&mut self, need: crate::GroupNeedRequest) -> bool {
        record(&mut self.0, MockEvent::RequestGroupNeed { need });
        true
    }

    fn meeting_stone_summon(&mut self, summonee: UnitHandle) -> bool {
        if !self.0.stone_in_reach {
            return false;
        }
        record(&mut self.0, MockEvent::MeetingStoneSummon { summonee });
        true
    }

    fn player_party(&self, player: UnitHandle) -> Option<crate::PartyView> {
        self.0.parties.get(&player).cloned()
    }

    fn unit_spec_tab(&self, unit: UnitHandle) -> Option<u32> {
        self.0.spec_tabs.get(&unit).copied()
    }

    fn unit_is_bot(&self, unit: UnitHandle) -> bool {
        self.0.bot_units.contains(&unit)
    }

    fn accept_summon(&mut self) -> bool {
        if self.0.pending_summoner.take().is_none() {
            return false;
        }
        record(&mut self.0, MockEvent::AcceptSummon);
        true
    }

    fn bot_group_leader(&self) -> Option<UnitHandle> {
        self.0.group_leader
    }

    fn accept_ready_check(&mut self) -> bool {
        record(&mut self.0, MockEvent::AcceptReadyCheck);
        true
    }

    fn destroy_item(&mut self, item_id: ItemId) -> bool {
        record(&mut self.0, MockEvent::DestroyItem { item: item_id });
        true
    }

    fn find_potion_in_bags(&self, category: u8) -> ItemId {
        self.0
            .bag_potions
            .get(usize::from(category))
            .copied()
            .unwrap_or(ItemId(0))
    }

    fn unit_kind(&self, target: UnitHandle) -> u8 {
        self.0.unit_kinds.get(&target).copied().unwrap_or(0)
    }

    fn is_in_battleground(&self) -> bool {
        self.0.in_battleground
    }

    fn bot_in_instance(&self) -> bool {
        self.0.in_instance || self.bot_instance_id() != 0
    }

    fn bot_instance_exit(&self) -> Option<(u32, f32, f32, f32)> {
        self.0.instance_exit
    }

    fn bot_use_hearthstone(&mut self) -> bool {
        if self.0.hearthstone_ready {
            record(&mut self.0, MockEvent::UseHearthstone);
        }
        self.0.hearthstone_ready
    }

    fn find_dispellable_target(&self, dispel_mask: u8) -> Option<(UnitHandle, SpellId)> {
        self.0
            .dispellable_target
            .filter(|&(_, _, bit)| dispel_mask == 0 || dispel_mask & bit != 0)
            .map(|(member, spell, _)| (member, SpellId(spell)))
    }

    fn leave_group(&mut self) -> bool {
        record(&mut self.0, MockEvent::LeaveGroup);
        self.0.leave_group_ok
    }

    fn bot_enter_area_trigger(&mut self, trigger: u32) -> bool {
        record(&mut self.0, MockEvent::EnterAreaTrigger(trigger));
        self.0.enter_area_trigger_ok
    }

    fn unit_is_fleeing(&self, _unit: UnitHandle) -> bool {
        self.0.fleeing_target
    }

    fn say_general(&mut self, msg: &str) -> bool {
        // Model General as the always-available channel (real bots are members of their zone's
        // General), so suggestion broadcasts have a guaranteed delivery in tests.
        record(
            &mut self.0,
            MockEvent::ChannelSay {
                channel: "General".to_owned(),
                msg: msg.to_string(),
            },
        );
        true
    }

    fn whisper(&mut self, target_guid: u64, msg: &str) -> bool {
        record(
            &mut self.0,
            MockEvent::Whisper {
                target: target_guid,
                msg: msg.to_string(),
            },
        );
        true
    }

    fn tell_player(&mut self, target_guid: u64, msg: &str) -> bool {
        record(
            &mut self.0,
            MockEvent::TellPlayer {
                target: target_guid,
                msg: msg.to_string(),
            },
        );
        true
    }

    fn tell_addon(&mut self, target_guid: u64, msg: &str) -> bool {
        record(
            &mut self.0,
            MockEvent::TellAddon {
                target: target_guid,
                msg: msg.to_string(),
            },
        );
        true
    }

    fn use_item(&mut self, item_id: ItemId, target: UnitHandle) -> bool {
        record(
            &mut self.0,
            MockEvent::UseItem {
                item: item_id,
                target,
            },
        );
        true
    }

    fn taunt(&mut self, target: UnitHandle) -> bool {
        record(&mut self.0, MockEvent::Taunt(target));
        true
    }

    /* ── Group ───────────────────────────────────────────────────────── */

    fn group_get_tank(&self) -> Option<UnitHandle> {
        self.0.group_tank
    }

    fn group_get_healer(&self) -> Option<UnitHandle> {
        self.0.group_healer
    }

    fn group_get_role(&self, member: UnitHandle) -> BotRole {
        self.0.group_roles.get(&member).copied().unwrap_or_default()
    }

    /* ── Loot / NPC / quest list-getters ─────────────────────────────── */

    fn get_nearby_lootable(&self, _range: f32) -> UnitList {
        boxed(self.0.nearby_lootable.clone())
    }

    fn get_nearby_npcs(&self, _range: f32, _flags: u32) -> UnitList {
        boxed(self.0.nearby_npcs.clone())
    }

    fn get_nearby_enemies(&self, _range: f32) -> UnitList {
        boxed(self.0.nearby_enemies.clone())
    }

    fn get_nearby_gossip_npcs(&self, _range: f32) -> UnitList {
        boxed(self.0.nearby_gossip_npcs.clone())
    }

    fn get_nearby_gatherables(&self, _range: f32) -> GatherableList {
        boxed(self.0.nearby_gatherables.clone())
    }

    fn get_quest_log(&self) -> QuestLog {
        boxed(self.0.quest_log.clone())
    }

    fn npc_has_available_quest(&self, npc: UnitHandle) -> bool {
        self.0.available_quest_npcs.contains(&npc)
    }

    fn interact_npc(&mut self, npc: UnitHandle) -> bool {
        self.0.available_quest_npcs.contains(&npc)
    }

    fn accept_all_quests(&mut self, npc: UnitHandle) -> bool {
        if self.0.available_quest_npcs.remove(&npc) {
            record(&mut self.0, MockEvent::AcceptAllQuests { npc });
            true
        } else {
            false
        }
    }

    fn get_random_point_nearby(&self, _range: f32) -> Option<BotPosition> {
        self.0.random_point_nearby
    }

    /* ── Spell store / inventory queries ─────────────────────────────── */

    fn get_spell_info(&self, spell_id: u32) -> Option<BotSpellInfo> {
        self.0.spell_info.get(&spell_id).copied()
    }

    fn get_bot_spells(&self) -> BotSpellList {
        boxed(self.0.bot_spells.clone())
    }

    fn get_random_bot_spell_ids(&self) -> BotSpellList {
        boxed(self.0.random_bot_spell_ids.clone())
    }

    fn item_count_in_bags(&self, item_id: ItemId) -> u32 {
        self.0.bag_items.get(&item_id.0).copied().unwrap_or(0)
    }

    fn find_food_drink_in_bags(&self, _category: u32) -> ItemId {
        ItemId(self.0.food_drink_in_bags)
    }

    fn food_drink_count(&self, _category: u32) -> u32 {
        self.0.food_drink_count
    }

    fn vendor_food_drink(&self, _vendor: UnitHandle, _category: u32) -> Option<(u32, u32, u32)> {
        self.0.vendor_food_drink
    }

    fn item_max_stack_size(&self, item_id: ItemId) -> u32 {
        self.0.item_max_stack.get(&item_id.0).copied().unwrap_or(1)
    }

    fn item_prototype_quality(&self, item_id: u32) -> u32 {
        self.0.item_quality.get(&item_id).copied().unwrap_or(0)
    }

    fn get_item_info(&self, item_id: u32) -> Option<(String, u8)> {
        self.0.item_info.get(&item_id).cloned()
    }

    fn bot_get_inventory(&self) -> InventoryList {
        boxed(self.0.inventory_items.clone())
    }

    fn bot_get_equipped(&self) -> InventoryList {
        boxed(self.0.equipped_items.clone())
    }

    fn auto_equip_upgrades(&mut self) -> u32 {
        // Simplified in-memory model of the C++ slot/ilvl logic: a bag item is an
        // upgrade when its quality strictly exceeds the lowest-quality equipped
        // item (or nothing is equipped). Move such items from bags to equipped
        // and return the count.
        let s = &mut self.0;
        let min_equipped_q = s.equipped_items.iter().map(|i| i.quality).min();
        let mut equipped = 0u32;
        let mut i = 0;
        while i < s.inventory_items.len() {
            let is_upgrade = match min_equipped_q {
                Some(m) => s.inventory_items.get(i).is_some_and(|it| it.quality > m),
                None => true,
            };
            if is_upgrade {
                let item = s.inventory_items.remove(i);
                s.equipped_items.push(item);
                equipped += 1;
            } else {
                i += 1;
            }
        }
        equipped
    }

    fn bot_get_bank_items(&self) -> InventoryList {
        boxed(self.0.bank_items.clone())
    }

    fn bot_get_mail_items(&self) -> InventoryList {
        boxed(self.0.mail_items.clone())
    }

    fn bot_empty_bag_slot_count(&self) -> u32 {
        self.0.empty_bag_slots
    }

    /* ── Skills ──────────────────────────────────────────────────────── */

    fn bot_has_skill(&self, skill_id: u32) -> bool {
        // A trained skill (value > 0) — matches the world-core seam, which excludes the value-0
        // "learned but never trained" rows `UpdateTradeSkills` leaves behind.
        self.0.skills.get(&skill_id).is_some_and(|(v, _)| *v > 0)
    }

    fn bot_get_skill_value(&self, skill_id: u32) -> u32 {
        self.0.skills.get(&skill_id).map_or(0, |(v, _)| *v)
    }

    /// Herbalism (182), mining (186) or skinning (393) at a workable value.
    fn has_gathering_skill(&self) -> bool {
        [182, 186, 393]
            .iter()
            .any(|id| self.0.skills.get(id).is_some_and(|(v, _)| *v > 0))
    }

    fn bot_get_learned_skills(&self) -> SkillList {
        let v: Vec<BotSkillEntry> = self
            .0
            .skills
            .iter()
            .map(|(&skill_id, &(value, max))| BotSkillEntry {
                skill_id,
                value,
                max,
            })
            .collect();
        boxed(v)
    }

    /* ── Talents ─────────────────────────────────────────────────────── */

    fn get_class_talents(&self, spec_no: u8) -> TalentList {
        let v = self
            .0
            .class_talents
            .get(&spec_no)
            .cloned()
            .unwrap_or_default();
        boxed(v)
    }

    fn bot_free_talent_points(&self) -> u32 {
        self.0.free_talent_points
    }

    fn bot_get_spec_tab(&self) -> Option<u32> {
        Some(self.0.spec_tab)
    }

    fn bot_pick_spec_no(&mut self, incremental: bool) -> u32 {
        let spec = self.0.spec_tab;
        record(&mut self.0, MockEvent::PickSpecNo { incremental });
        spec
    }

    /* ── Taxi ────────────────────────────────────────────────────────── */

    fn get_overworld_taxi_nodes(&self, team: u8) -> TaxiNodeList {
        let v = self.0.taxi_nodes.get(&team).cloned().unwrap_or_default();
        boxed(v)
    }

    /* ── Reputation ──────────────────────────────────────────────────── */

    fn bot_get_reputation_list(&self) -> ReputationList {
        let v: Vec<BotReputationEntry> = self.0.reputations.values().copied().collect();
        boxed(v)
    }

    fn reputation_rank(&self, faction_id: u32) -> u8 {
        self.0
            .reputation_rank
            .get(&faction_id)
            .copied()
            .unwrap_or(3)
    }

    /* ── Travel ──────────────────────────────────────────────────────── */

    fn find_travel_dests(
        &self,
        _purpose_flags: u32,
        _max_range: f32,
        _max_results: u32,
    ) -> TravelDestList {
        boxed(self.0.travel_dests.clone())
    }

    /* ── Random ──────────────────────────────────────────────────────── */

    fn random_u32(&self, min: u32, _max: u32) -> u32 {
        // `random_u32` is a `&self` reader everywhere (including BT
        // conditions), mirroring the native host's global RNG — so the
        // scripted test sequence advances behind a `RefCell`, the legitimate
        // interior-mutability analog of a `&self`-advancing generator.
        if let Some(v) = self.0.rng_seq.borrow_mut().pop_front() {
            v
        } else if self.0.rng_default != 0 {
            self.0.rng_default
        } else {
            min
        }
    }

    /* ── Factory pickers ─────────────────────────────────────────────── */

    fn factory_pick_potion_for_level(&self, level: u32, effect: u32) -> ItemId {
        self.0
            .potion_picks
            .get(&(level, effect))
            .copied()
            .unwrap_or(ItemId::NONE)
    }

    fn factory_pick_food_for_level(&self, level: u32, category: u32) -> ItemId {
        self.0
            .food_picks
            .get(&(level, category))
            .copied()
            .unwrap_or(ItemId::NONE)
    }

    fn factory_pick_trade_for_level(&self, level: u32) -> u32 {
        self.0.trade_picks.get(&level).copied().unwrap_or(0)
    }

    fn factory_pick_ammo_for_level(&self, level: u32, ammo_subclass: u32) -> u32 {
        self.0
            .ammo_picks
            .get(&(level, ammo_subclass))
            .copied()
            .unwrap_or(0)
    }

    /* ── Ammo ────────────────────────────────────────────────────────── */

    fn bot_equipped_ranged_subclass(&self) -> u32 {
        self.0.equipped_ranged_subclass
    }
    fn bot_ranged_weapon_broken(&self) -> bool {
        self.0.ranged_weapon_broken
    }

    fn bot_current_ammo_id(&self) -> u32 {
        self.0.current_ammo_id
    }

    fn bot_set_ammo(&mut self, item_id: u32) {
        self.0.current_ammo_id = item_id;
        record(&mut self.0, MockEvent::SetAmmo(item_id));
    }

    /* ── Mail ────────────────────────────────────────────────────────── */

    fn bot_mail_summary(&self) -> BotMailSummary {
        let s = &self.0;
        let mails_with_items = u32::try_from(s.mail_items.len()).unwrap_or(u32::MAX);
        BotMailSummary {
            total_mails: mails_with_items,
            mails_with_money: 0,
            mails_with_items,
            total_money: 0,
        }
    }

    /* ── Mutators that record + mutate state ─────────────────────────── */

    fn bot_learn_spell(&mut self, spell_id: u32) {
        self.0.knows_spell.insert(spell_id);
        record(&mut self.0, MockEvent::LearnSpell(spell_id));
    }

    fn bot_remove_spell(&mut self, spell_id: u32) {
        self.0.knows_spell.remove(&spell_id);
        record(&mut self.0, MockEvent::RemoveSpell(spell_id));
    }

    fn bot_learn_default_spells(&mut self) {
        record(&mut self.0, MockEvent::LearnDefaultSpells);
    }

    fn bot_learn_class_level_spells(&mut self, include_quest_rewards: bool) {
        record(
            &mut self.0,
            MockEvent::LearnClassLevelSpells {
                include_quest_rewards,
            },
        );
    }

    fn bot_reset_spells(&mut self) {
        self.0.knows_spell.clear();
        record(&mut self.0, MockEvent::ResetSpells);
    }

    fn bot_set_skill(&mut self, skill_id: u32, value: u32, max: u32) {
        self.0.skills.insert(skill_id, (value, max));
        record(
            &mut self.0,
            MockEvent::SetSkill {
                skill: skill_id,
                value,
                max,
            },
        );
    }

    fn bot_clear_skill(&mut self, skill_id: u32) {
        self.0.skills.remove(&skill_id);
        record(&mut self.0, MockEvent::ClearSkill(skill_id));
    }

    fn bot_update_skills_for_level(&mut self) {
        record(&mut self.0, MockEvent::UpdateSkillsForLevel);
    }

    fn bot_cheat_mask(&self) -> u32 {
        self.0.cheat_mask
    }

    fn bot_save_to_db_if_not_busy(&mut self) {
        record(&mut self.0, MockEvent::SaveToDbIfNotBusy);
    }

    fn bot_resurrect_full(&mut self) {
        record(&mut self.0, MockEvent::ResurrectFull);
    }

    fn bot_combat_stop(&mut self) {
        record(&mut self.0, MockEvent::CombatStop);
    }

    fn bot_set_level_and_reset_xp(&mut self, level: u32) {
        record(&mut self.0, MockEvent::SetLevelAndResetXp(level));
    }

    fn bot_set_player_flag(&mut self, flag: u32, set: bool) {
        record(&mut self.0, MockEvent::SetPlayerFlag { flag, set });
    }

    fn factory_config_disable_random_levels(&self) -> bool {
        self.0.disable_random_levels
    }

    fn factory_config_random_bot_show_helmet(&self) -> bool {
        self.0.random_bot_show_helmet
    }

    fn factory_config_random_bot_show_cloak(&self) -> bool {
        self.0.random_bot_show_cloak
    }

    fn factory_is_random_bot(&self) -> bool {
        self.0.is_random_bot
    }

    fn self_is_owned_character(&self) -> bool {
        self.0.self_is_owned_character
    }

    fn factory_has_real_player_master(&self) -> bool {
        self.0.has_real_player_master
    }

    fn factory_group_has_real_player(&self) -> bool {
        self.0.group_has_real_player
    }

    fn travel_route_exists(&self, _map: u32) -> bool {
        self.0.travel_route_exists
    }

    fn factory_is_in_real_guild(&self) -> bool {
        self.0.is_in_real_guild
    }

    fn factory_config_min_enchanting_bot_level(&self) -> u32 {
        self.0.min_enchanting_bot_level
    }

    fn factory_load_enchant_container(&mut self) {
        record(&mut self.0, MockEvent::LoadEnchantContainer);
    }

    fn bot_reset_talents(&mut self) {
        record(&mut self.0, MockEvent::ResetTalents);
    }

    fn bot_learn_quest_rewarded_spells(&mut self) {
        record(&mut self.0, MockEvent::LearnQuestRewardedSpells);
    }

    fn bot_get_money(&self) -> u32 {
        self.0.money
    }

    fn vendor_item_price(&self, _vendor: UnitHandle, item_id: u32) -> Option<u32> {
        self.0.vendor_prices.get(&item_id).copied()
    }

    fn buy_from_vendor(&mut self, item_id: u32, qty: u32) -> bool {
        record(&mut self.0, MockEvent::BuyFromVendor { item: item_id, qty });
        true
    }

    fn bot_set_money(&mut self, amount: u32) {
        self.0.money = amount;
        record(&mut self.0, MockEvent::SetMoney(amount));
    }

    fn factory_init_all_gems(&mut self) {
        record(&mut self.0, MockEvent::InitAllGems);
    }

    fn factory_enchant_all_equipment(&mut self) {
        record(&mut self.0, MockEvent::EnchantAllEquipment);
    }

    fn quest_is_eligible_for_bot(&self, quest_id: u32) -> bool {
        self.0.eligible_quests.contains(&quest_id)
    }

    fn bot_reward_quest_complete(&mut self, quest_id: u32) {
        record(&mut self.0, MockEvent::RewardQuestComplete(quest_id));
    }

    fn bot_get_account_id(&self) -> u32 {
        self.0.account_id
    }

    fn factory_bot_guild_id(&self) -> u32 {
        self.0.bot_guild_id
    }

    fn factory_query_guild_summary(&self, guild_id: u32) -> Option<crate::GuildSummary> {
        self.0.guild_summaries.get(&guild_id).cloned()
    }

    fn factory_guild_add_member(&mut self, guild_id: u32, rank: u32) -> bool {
        // Mirror the FFI contract: an unknown guild id is a failure.
        if !self.0.guild_summaries.contains_key(&guild_id) {
            return false;
        }
        // Flip the bot's guild id so a follow-up `factory_bot_guild_id`
        // call sees the join — matches the C++ side where `AddMember`
        // updates `Player::m_guildId` synchronously.
        {
            let s = &mut self.0;
            s.bot_guild_id = guild_id;
            if let Some(summary) = s.guild_summaries.get_mut(&guild_id) {
                summary.member_size = summary.member_size.saturating_add(1);
            }
        }
        record(&mut self.0, MockEvent::GuildAddMember { guild_id, rank });
        true
    }

    fn factory_get_guild_rank_name(&self, guild_id: u32, rank: u32) -> Option<String> {
        self.0.guild_rank_names.get(&(guild_id, rank)).cloned()
    }

    fn factory_kv_get_u32(&self, key: &str) -> u32 {
        self.0.kv.get(key).copied().unwrap_or(0)
    }

    fn factory_kv_set_u32(&mut self, key: &str, value: u32) {
        self.0.kv.insert(key.to_string(), value);
        record(
            &mut self.0,
            MockEvent::FactoryKvSet {
                key: key.to_string(),
                value,
            },
        );
    }

    fn factory_learn_tradeskill_recipes(&mut self) {
        record(&mut self.0, MockEvent::LearnTradeskillRecipes);
    }

    fn factory_bot_guid_low(&self) -> u32 {
        self.0.bot_guid_low
    }

    fn equip_item(&mut self, item_id: ItemId) -> bool {
        let Some(slot) = self.0.equippable.remove(&item_id.raw()) else {
            return false;
        };
        if let Some(old) = self.0.equipped_item_in_slot.insert(slot, item_id.raw()) {
            self.0.equippable.insert(old, slot);
        }
        record(&mut self.0, MockEvent::EquipItem(item_id.raw()));
        true
    }

    fn factory_bot_equipped_item_in_slot(&self, slot: u8) -> u32 {
        self.0
            .equipped_item_in_slot
            .get(&slot)
            .copied()
            .unwrap_or(0)
    }

    fn factory_destroy_all_equipped_items(&mut self) {
        self.0.equipped_item_in_slot.clear();
        record(&mut self.0, MockEvent::DestroyAllEquippedItems);
    }

    fn factory_equip_new_item_in_slot(
        &mut self,
        slot: u8,
        item_id: u32,
        random_enchant_id: u32,
        apply_enchants: bool,
    ) -> bool {
        self.0.equipped_item_in_slot.insert(slot, item_id);
        record(
            &mut self.0,
            MockEvent::EquipNewItemInSlot {
                slot,
                item: item_id,
                random_enchant: random_enchant_id,
                apply_enchants,
            },
        );
        true
    }

    fn factory_init_stats_for_level_and_update(&mut self) {
        record(&mut self.0, MockEvent::InitStatsForLevelAndUpdate);
    }

    fn factory_master_equip_gear_score(&self) -> Option<u32> {
        self.0.master_equip_gear_score
    }

    fn factory_tell_master(&mut self, msg: &str) {
        record(&mut self.0, MockEvent::TellMaster(msg.to_string()));
    }

    fn factory_bot_has_pet(&self) -> bool {
        self.0.pet_entry != 0
    }

    fn factory_pet_entry(&self) -> u32 {
        self.0.pet_entry
    }

    fn factory_pet_family(&self) -> u32 {
        self.0.pet_family
    }

    fn factory_pet_level(&self) -> u32 {
        self.0.pet_level
    }

    fn factory_pet_has_spell(&self, spell_id: u32) -> bool {
        self.0.pet_spells.contains(&spell_id)
    }

    fn factory_pet_autocast_candidate_spells(&self) -> BotSpellList {
        let s = &self.0;
        let candidates = s.pet_autocast_candidates.clone();
        OwnedList::from_boxed_slice(candidates.into_boxed_slice())
    }

    fn factory_tameable_creatures_for_bot_level(&self) -> BotSpellList {
        let s = &self.0;
        let ids: Vec<u32> = s.tameable_creatures.iter().map(|c| c.entry).collect();
        OwnedList::from_boxed_slice(ids.into_boxed_slice())
    }

    fn factory_create_hunter_pet(&mut self, creature_entry: u32) -> bool {
        let s = &mut self.0;
        let Some(creature) = s
            .tameable_creatures
            .iter()
            .find(|c| c.entry == creature_entry)
            .copied()
        else {
            return false;
        };
        s.pet_entry = creature.entry;
        s.pet_family = creature.family;
        // InitPet sets the pet level to the bot level right before
        // refreshing stats — mirror that here so the subsequent spell
        // dispatch in `init_pet_spells` sees a non-zero level.
        s.pet_level = u32::from(s.world_snap.self_.level);
        s.pet_is_alive = true;
        record(&mut self.0, MockEvent::CreateHunterPet(creature_entry));
        true
    }

    fn factory_pet_refresh_stats(&mut self) {
        {
            let s = &mut self.0;
            if s.pet_entry != 0 {
                s.pet_level = u32::from(s.world_snap.self_.level);
                s.pet_is_alive = true;
            }
        }
        record(&mut self.0, MockEvent::PetRefreshStats);
    }

    fn factory_pet_learn_spell(&mut self, spell_id: u32) {
        {
            let s = &mut self.0;
            if s.pet_entry != 0 {
                s.pet_spells.insert(spell_id);
            }
        }
        record(&mut self.0, MockEvent::PetLearnSpell(spell_id));
    }

    fn factory_pet_toggle_autocast(&mut self, spell_id: u32, enable: bool) {
        {
            let s = &mut self.0;
            if s.pet_entry != 0 {
                s.pet_autocast.insert(spell_id, enable);
            }
        }
        record(
            &mut self.0,
            MockEvent::PetToggleAutocast {
                spell: spell_id,
                enable,
            },
        );
    }

    fn factory_pet_force_dismiss(&mut self) {
        {
            let s = &mut self.0;
            s.pet_is_alive = false;
        }
        record(&mut self.0, MockEvent::PetForceDismiss);
    }

    fn bot_set_reputation(&mut self, faction_id: u32, value: i32) -> bool {
        let s = &mut self.0;
        s.reputations.insert(
            faction_id,
            BotReputationEntry {
                faction_id,
                value,
                standing: 0,
            },
        );
        record(
            &mut self.0,
            MockEvent::SetReputation {
                faction: faction_id,
                value,
            },
        );
        true
    }

    fn bot_set_taxi_node(&mut self, node_index: u32) {
        record(&mut self.0, MockEvent::SetTaxiNode(node_index));
    }

    fn bot_update_free_talent_points(&mut self) {
        // Mirrors a learned-rank decrement: each call shaves one point off the
        // budget, saturating at zero. Tests that drive the talent allocator
        // rely on this so the inner loop terminates.
        {
            let s = &mut self.0;
            s.free_talent_points = s.free_talent_points.saturating_sub(1);
        }
        record(&mut self.0, MockEvent::UpdateFreeTalentPoints);
    }

    fn bot_remove_all_auras(&mut self) {
        self.0.auras.clear();
        record(&mut self.0, MockEvent::RemoveAllAuras);
    }

    fn remove_aura(&mut self, spell_id: SpellId) {
        for v in self.0.auras.values_mut() {
            v.retain(|a| a.spell_id != spell_id.0);
        }
        record(&mut self.0, MockEvent::RemoveAura(spell_id));
    }

    fn bot_reset_all_quests(&mut self) {
        self.0.quest_log.clear();
        record(&mut self.0, MockEvent::ResetAllQuests);
    }

    fn inventory_destroy_equipped_and_bags(&mut self) {
        let s = &mut self.0;
        s.equipped_items.clear();
        s.inventory_items.clear();
        s.bag_items.clear();
        record(&mut self.0, MockEvent::DestroyEquippedAndBags);
    }

    fn inventory_destroy_all(&mut self) {
        let s = &mut self.0;
        s.equipped_items.clear();
        s.inventory_items.clear();
        s.bag_items.clear();
        s.bank_items.clear();
        record(&mut self.0, MockEvent::DestroyAll);
    }

    fn inventory_add_item(&mut self, item_id: ItemId, count: u32) -> u32 {
        *self.0.bag_items.entry(item_id.0).or_insert(0) += count;
        record(
            &mut self.0,
            MockEvent::InventoryAddItem {
                item: item_id,
                count,
            },
        );
        count
    }

    fn bot_store_new_in_best_slots(&mut self, item_id: ItemId, count: u32) -> bool {
        *self.0.bag_items.entry(item_id.0).or_insert(0) += count;
        record(
            &mut self.0,
            MockEvent::StoreInBestSlots {
                item: item_id,
                count,
            },
        );
        true
    }

    /* ── Log files ───────────────────────────────────────────────────── */

    fn bot_write_log_file(&self, name: &str, body: &str) -> bool {
        // Log files are external I/O, not game state — `&self`, with the
        // in-memory simulation behind a `RefCell` (the legitimate interior
        // mutability analog of writing to the host's log directory).
        self.0
            .log_files
            .borrow_mut()
            .insert(name.to_string(), body.to_string());
        true
    }

    fn bot_read_log_file(&self, name: &str) -> Option<String> {
        self.0.log_files.borrow().get(name).cloned()
    }

    /* ── Auction House ───────────────────────────────────────────────── */

    fn ah_house_listings(&self, _house: u8, max_price: u32) -> Vec<crate::BotAhListing> {
        let mut out: Vec<crate::BotAhListing> = self
            .0
            .ah_house_listings
            .iter()
            .copied()
            .filter(|l| l.buyout > 0 && l.buyout <= max_price)
            .collect();
        out.sort_by_key(|l| l.buyout);
        out
    }

    fn auction_buy(&mut self, auction_id: u32, buyout: u32) -> bool {
        if !self.0.auction_buy_result || self.0.money < buyout {
            return false;
        }
        self.0.money -= buyout;
        self.0
            .ah_house_listings
            .retain(|l| l.auction_id != auction_id);
        record(&mut self.0, MockEvent::AuctionBuy { auction_id, buyout });
        true
    }
}

/* ── Tests ───────────────────────────────────────────────────────────────── */

#[cfg(test)]
mod tests {
    // Exact-value asserts on f32 returns (distances/progress) are intentional.
    #![expect(clippy::float_cmp)]
    use super::*;

    #[test]
    fn default_world_basic_queries() {
        let w = MockWorld::default();
        assert!(w.has_los(0));
        assert!(w.can_reach(0.0, 0.0, 0.0));
        assert!(w.can_cast(SpellId(123), 0));
        assert_eq!(w.spell_cooldown_ms(SpellId(123)), 0);
        assert_eq!(w.unit_distance(0), 0.0);
        assert!(w.events().is_empty());
    }

    #[test]
    fn cast_spell_records_event() {
        let mut w = MockWorld::default();
        assert!(w.cast_spell(SpellId(133), 42));
        assert_eq!(w.events().len(), 1);
        assert_eq!(
            w.last_event(),
            Some(MockEvent::CastSpell {
                spell: SpellId(133),
                target: 42
            })
        );
        w.clear_events();
        assert!(w.events().is_empty());
    }

    #[test]
    fn auto_equip_upgrades_moves_higher_quality_bag_items() {
        // Equipped: a white (q1). Bags: a green (q2, upgrade) and a grey (q0, not).
        let equipped = vec![BotInventoryItem {
            item_id: 10,
            quality: 1,
            ..Default::default()
        }];
        let bags = vec![
            BotInventoryItem {
                item_id: 20,
                quality: 2,
                ..Default::default()
            },
            BotInventoryItem {
                item_id: 30,
                quality: 0,
                ..Default::default()
            },
        ];
        let mut w = MockWorld::builder()
            .equipped_items(equipped)
            .inventory_items(bags)
            .build();
        // Only the green is a proper upgrade over the white.
        assert_eq!(w.auto_equip_upgrades(), 1);
        // The green is now equipped; the grey stays in bags.
        assert!(w.bot_get_equipped().iter().any(|i| i.item_id == 20));
        assert!(w.bot_get_inventory().iter().all(|i| i.item_id != 20));
        assert!(w.bot_get_inventory().iter().any(|i| i.item_id == 30));
    }

    #[test]
    fn builder_sets_knows_spell() {
        let w = MockWorld::builder().knows_spell(133).build();
        assert!(w.knows_spell(SpellId(133)));
        assert!(!w.knows_spell(SpellId(134)));
    }

    #[test]
    fn aura_lookups() {
        let aura = BotAuraInfo {
            spell_id: 1459,
            duration_ms: 60_000,
            max_duration_ms: 60_000,
            stacks: 1,
            is_mine: true,
            is_harmful: false,
            is_passive: false,
        };
        let w = MockWorld::builder().aura(7, aura).build();
        assert!(w.has_aura(7, SpellId(1459)));
        assert!(!w.has_aura(7, SpellId(1)));
        assert_eq!(w.get_auras(7).len(), 1);
        assert_eq!(w.get_auras(99).len(), 0);
    }

    #[test]
    fn bag_items_round_trip() {
        let w = MockWorld::builder().item_in_bags(6948, 1).build();
        assert_eq!(w.bot_item_count(ItemId(6948)), 1);
        assert_eq!(w.item_count_in_bags(ItemId(6948)), 1);
        assert!(w.has_item(ItemId(6948)));
    }

    #[test]
    fn learn_spell_mutates_and_records() {
        let mut w = MockWorld::default();
        w.bot_learn_spell(133);
        assert!(w.knows_spell(SpellId(133)));
        assert_eq!(w.last_event(), Some(MockEvent::LearnSpell(133)));
    }

    #[test]
    fn skill_set_and_get() {
        let mut w = MockWorld::default();
        w.bot_set_skill(164, 300, 300); // blacksmithing 300/300
        assert!(w.bot_has_skill(164));
        assert_eq!(w.bot_get_skill_value(164), 300);
        let skills = w.bot_get_learned_skills();
        assert_eq!(skills.len(), 1);
    }

    #[test]
    fn cooldown_decays_on_tick() {
        let mut w = MockWorld::builder().spell_cooldown(133, 1500).build();
        assert_eq!(w.spell_cooldown_ms(SpellId(133)), 1500);
        assert!(!w.can_cast(SpellId(133), 0));
        w.tick(1000);
        assert_eq!(w.spell_cooldown_ms(SpellId(133)), 500);
        w.tick(1000);
        assert_eq!(w.spell_cooldown_ms(SpellId(133)), 0);
        assert!(w.can_cast(SpellId(133), 0));
    }

    #[test]
    fn rng_seq_then_default() {
        let w = MockWorld::builder()
            .random_seq(vec![10, 20])
            .random_default(99)
            .build();
        assert_eq!(w.random_u32(0, 100), 10);
        assert_eq!(w.random_u32(0, 100), 20);
        assert_eq!(w.random_u32(0, 100), 99);
    }

    #[test]
    fn log_file_round_trip() {
        let w = MockWorld::default();
        assert!(w.bot_write_log_file("rtsc.log", "hello"));
        assert_eq!(w.bot_read_log_file("rtsc.log").as_deref(), Some("hello"));
    }
}
