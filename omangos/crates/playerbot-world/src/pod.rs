//! Plain-old-data types that cross the playerbot `World` seam — the snapshot,
//! query-result, and reference-row structs the behaviour-tree AI is built
//! around.
//!
//! Idiomatic native Rust: no `#[repr(C)]`, fixed-size C string buffers modelled
//! as `String`, and fixed-cardinality game data (spell effects, raid roster)
//! kept as arrays. See `docs/porting/PLAYERBOTS.md`.

pub const PLAYERBOT_HOLDER_EMPTY: u32 = 0;
pub const PLAYERBOT_HOLDER_SENT: u32 = 1;
pub const PLAYERBOT_HOLDER_RECEIVED: u32 = 2;
pub const PLAYERBOT_QUEST_SATISFIES_CLASS: u32 = 1;
pub const PLAYERBOT_QUEST_SATISFIES_RACE: u32 = 2;
pub const PLAYERBOT_QUEST_SATISFIES_LEVEL: u32 = 4;
pub const PLAYERBOT_QUEST_IS_ACTIVE: u32 = 8;
pub const PLAYERBOT_QUEST_IS_COMPLETED: u32 = 16;
pub const PLAYERBOT_QUEST_IS_REWARDED: u32 = 32;
pub const PLAYERBOT_ARENA_TYPE_2V2: u32 = 2;
pub const PLAYERBOT_ARENA_TYPE_3V3: u32 = 3;
pub const PLAYERBOT_ARENA_TYPE_5V5: u32 = 5;
pub const PLAYERBOT_STATS_FLAG_ACTIVE: u32 = 1;
pub const PLAYERBOT_STATS_FLAG_DEAD: u32 = 2;
pub const PLAYERBOT_STATS_FLAG_COMBAT: u32 = 4;
pub const PLAYERBOT_STATS_FLAG_TAXI: u32 = 8;
pub const PLAYERBOT_STATS_FLAG_MOVING: u32 = 16;
pub const PLAYERBOT_STATS_FLAG_MOUNTED: u32 = 32;
pub const PLAYERBOT_STATS_FLAG_AFK: u32 = 64;
pub type BotHandle = u64;
pub type UnitHandle = u64;
#[derive(Debug, Default, Copy, Clone)]
pub struct BotPosition {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub o: f32,
    pub map_id: u32,
}
/// The bot's live core travel route, for the inspection overlay (design D32). Backs
/// [`World::travel_route`](crate::World::travel_route). `bot-debug` builds only.
#[cfg(feature = "bot-debug")]
#[derive(Debug, Default, Clone, PartialEq)]
pub struct BotTravelRoute {
    /// The destination map.
    pub dest_map: u32,
    /// The destination world position.
    pub dest: (f32, f32, f32),
    /// The point each planned leg heads for, in leg order.
    pub waypoints: Vec<(f32, f32, f32)>,
    /// Index of the leg being executed (into `waypoints`).
    pub leg: usize,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotAuraInfo {
    pub spell_id: u32,
    pub duration_ms: u32,
    pub max_duration_ms: u32,
    pub stacks: u8,
    pub is_mine: bool,
    pub is_harmful: bool,
    pub is_passive: bool,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotThreatEntry {
    pub unit: UnitHandle,
    pub threat: f32,
    pub is_online: bool,
    pub is_taunted: bool,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotSafePosition {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub found: bool,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotQuestInfo {
    pub quest_id: u32,
    pub complete: bool,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotTaxiNode {
    pub index: u32,
    pub map_id: u32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotTalentEntry {
    pub row: u32,
    pub rank_ids: [u32; 5],
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotReputationEntry {
    pub faction_id: u32,
    pub value: i32,
    pub standing: u8,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotSkillEntry {
    pub skill_id: u32,
    pub value: u32,
    pub max: u32,
}
#[derive(Debug, Default, Copy, Clone, PartialEq, Eq)]
pub struct BotAhListing {
    pub auction_id: u32,
    pub item_id: u32,
    pub count: u32,
    pub buyout: u32,
    pub owner: u32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotMailSummary {
    pub total_mails: u32,
    pub mails_with_money: u32,
    pub mails_with_items: u32,
    pub total_money: u32,
}
#[derive(Debug, Default, Clone)]
pub struct BotInventoryItem {
    pub item_id: u32,
    pub count: u32,
    pub enchant_id: u32,
    pub random_property: i32,
    pub suffix_factor: u32,
    pub quality: u8,
    pub soulbound: u8,
    pub mail_index: u32,
    pub name: String,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotDispelTarget {
    pub unit: UnitHandle,
    pub spell_id: u32,
    pub found: bool,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotTravelDest {
    pub entry: i32,
    pub quest_id: u32,
    pub purpose: u32,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// For a gather-node destination, the gathering skill value the node requires (herbalism /
    /// mining); `0` for every non-gather destination. Lets the consumer route a bot only to nodes
    /// its skill can actually work — a skill-1 herbalist to starter-zone herbs, not level-appropriate
    /// (but skill-inappropriate) ones. Character level and gathering skill are decoupled, so this is
    /// the correct band, not the creature-level band.
    pub required_skill: u16,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotSpellInfo {
    pub id: u32,
    pub is_valid: bool,
    pub is_passive: bool,
    pub attributes: u32,
    pub attributes_ex: u32,
    /// `SpellEntry::AttributesEx2`, carried for `SPELL_ATTR_EX2_ALLOW_WHILE_NOT_SHAPESHIFTED`
    /// (`0x0008_0000`) — the bit that keeps the 244 live rows naming a form in [`Self::stances`]
    /// (Renew, Thorns, Power Word: Fortitude …) castable out of form anyway.
    pub attributes_ex2: u32,
    /// `SpellEntry::Stances` — the shapeshift forms the spell may be cast in, as a bitmask where
    /// form `n` is bit `n - 1`; `0` means "no form requirement".
    pub stances: u32,
    /// `SpellEntry::StancesNot` — the forms it may *not* be cast in, same encoding, tested first.
    pub stances_not: u32,
    pub spell_level: u32,
    pub base_level: u32,
    pub max_level: u32,
    pub spell_family_name: u32,
    pub effect: [u32; 3],
    pub effect_item_type: [u32; 3],
    pub effect_misc_value: [i32; 3],
    pub effect_apply_aura_name: [u32; 3],
    pub totem: [u32; 2],
    pub reagent: [i32; 8],
    pub reagent_count: [u32; 8],
    pub equipped_item_class: i32,
    pub equipped_item_subclass_mask: i32,
    pub equipped_item_inventory_type_mask: i32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotCandidateInfo {
    pub account_id: u32,
    pub guid: u32,
    pub race: u8,
    pub cls: u8,
    pub level: u32,
    pub is_online: bool,
    pub total_played_time: u32,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub o: f32,
    pub guild_id: u32,
    pub group_id: u32,
    /// The bot is on Silvermoon's priority list (an owner-0 `priority` row in
    /// `ai_playerbot_random_bots` with a non-zero value): the login manager seats these first.
    pub priority: bool,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotRealPlayerInfo {
    pub guid: u32,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub group_id: u32,
    pub guild_id: u32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotItemProtoStat {
    pub stat_type: u32,
    pub stat_value: i32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotItemProtoDamage {
    pub damage_min: f32,
    pub damage_max: f32,
    pub damage_type: u32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotItemProtoSocket {
    pub color: u32,
    pub content: u32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotItemProtoSpellRef {
    pub spell_id: i32,
    pub spell_trigger: u32,
    pub spell_charges: i32,
    pub spell_ppm_rate: f32,
    pub spell_cooldown: i32,
    pub spell_category: u32,
    pub spell_category_cooldown: i32,
}
#[derive(Debug, Default, Clone)]
pub struct BotItemPrototype {
    pub item_id: u32,
    pub class_id: u32,
    pub sub_class: u32,
    pub unk0: i32,
    pub quality: u32,
    pub flags: u32,
    pub flags2: u32,
    pub buy_count: u32,
    pub buy_price: i32,
    pub sell_price: u32,
    pub inventory_type: u32,
    pub allowable_class: i32,
    pub allowable_race: i32,
    pub item_level: u32,
    pub required_level: u32,
    pub required_skill: u32,
    pub required_skill_rank: u32,
    pub required_spell: u32,
    pub required_honor_rank: u32,
    pub required_city_rank: u32,
    pub required_reputation_faction: u32,
    pub required_reputation_rank: u32,
    pub max_count: u32,
    pub stackable: u32,
    pub container_slots: u32,
    pub stats_count: u32,
    pub scaling_stat_distribution: u32,
    pub scaling_stat_value: u32,
    pub armor: u32,
    pub holy_res: u32,
    pub fire_res: u32,
    pub nature_res: u32,
    pub frost_res: u32,
    pub shadow_res: u32,
    pub arcane_res: u32,
    pub delay: u32,
    pub ammo_type: u32,
    pub ranged_mod_range: f32,
    pub bonding: u32,
    pub page_text: i32,
    pub lang: u32,
    pub page_material: u32,
    pub start_quest: u32,
    pub lock_id: u32,
    pub material: i32,
    pub sheath: u32,
    pub random_property: i32,
    pub random_suffix: i32,
    pub block: u32,
    pub itemset: u32,
    pub max_durability: u32,
    pub area: u32,
    pub map: i32,
    pub bag_family: u32,
    pub totem_category: u32,
    pub socket_bonus: i32,
    pub gem_properties: u32,
    pub required_disenchant_skill: i32,
    /// `item_template.DisenchantID` — the disenchant loot template, `0` when the item cannot be
    /// disenchanted.
    pub disenchant_id: u32,
    pub armor_damage_modifier: f32,
    pub duration: u32,
    pub item_limit_category: u32,
    pub holiday_id: u32,
    pub name: String,
    pub stats: [BotItemProtoStat; 10],
    pub damages: [BotItemProtoDamage; 5],
    pub sockets: [BotItemProtoSocket; 3],
    pub spells: [BotItemProtoSpellRef; 5],
}
#[derive(Debug, Default, Clone)]
pub struct BotSpellEntryInfo {
    pub id: u32,
    pub effect: [u32; 3],
    pub effect_apply_aura_name: [u32; 3],
    pub effect_base_points: [i32; 3],
    pub effect_misc_value: [i32; 3],
    pub effect_misc_value_b: [i32; 3],
    pub effect_die_sides: [u32; 3],
    /// `spell_template.EffectTriggerSpell` per effect — learn-spell wrappers carry the taught spell
    /// here (used to resolve a recipe item's crafted spell).
    pub effect_trigger_spell: [u32; 3],
    /// `spell_template.EffectItemType` per effect — the item id a `CREATE_ITEM` effect produces
    /// (used to identify the crafted item of a craft spell).
    pub effect_item_type: [u32; 3],
    /// `spell_template.Reagent` — the item ids a craft/enchant spell consumes (`MAX_SPELL_REAGENTS`).
    pub reagent: [u32; 8],
    /// `spell_template.ReagentCount` — the count of each [`Self::reagent`] consumed.
    pub reagent_count: [u32; 8],
    pub duration_ms: i32,
    pub recovery_time_ms: u32,
    pub proc_chance: i32,
    pub school_mask: u32,
    /// `spell_template.RequiresSpellFocus` — the `GameObject` spell-focus id a craft spell needs
    /// (anvil, forge, …), or `0` for none. A craft spell with a focus can only be cast at the
    /// matching focus object, so an idle bot away from a crafting station skips focus-required crafts.
    pub requires_spell_focus: u32,
    pub name: String,
}

/// A group loot roll awaiting the bot's vote: which corpse/object window it belongs to and the item
/// being rolled, so the bot can classify the item and vote per roll. upstream: an entry of
/// `LootRollMap` resolved to its `LootItem`.
#[derive(Debug, Default, Clone, Copy)]
pub struct BotPendingRoll {
    /// The looted creature/object guid the roll window belongs to.
    pub corpse_guid: u64,
    /// The roll's slot within that loot window.
    pub slot: u8,
    /// The item id being rolled for.
    pub item_id: u32,
}

/// One takeable item in the bot's currently-open loot window: its slot index plus the item id and
/// stack count, so the bot can decide (via the item brain + loot strategy) whether to take it.
/// upstream: a `LootItem` of the open `Loot` enumerated by `StoreLootAction::Execute`.
#[derive(Debug, Default, Clone, Copy)]
pub struct BotLootSlot {
    /// The item's slot index within the open loot window.
    pub slot: u8,
    /// The item id on offer.
    pub item_id: u32,
    /// The stack count on offer.
    pub count: u32,
}

/// One `(crafting skill, reagent item)` pairing — a row of the bot valuation's reagent-by-skill map,
/// built by joining `SkillLineAbility` (skill → spell) with each spell's reagents. A skill's full
/// reagent set is every row sharing its `skill_id`. upstream: the entries of
/// `ItemUsageValue::m_reagentItemIdsForCraftingSkills`.
#[derive(Debug, Default, Clone, Copy)]
pub struct BotCraftingReagentRow {
    /// The crafting `SkillLine` id.
    pub skill_id: u32,
    /// An item id that a spell of that skill consumes as a reagent.
    pub reagent_item_id: u32,
}

/// One `(crafted item, reagent item, count)` triple — a row of the bot valuation's
/// craftable-item → reagents map, built by walking every `SkillLineAbility` spell's `CREATE_ITEM`
/// effect and pairing the crafted item with that spell's reagents. A crafted item's full reagent
/// list is every row sharing its `crafted_item_id`. upstream: the entries of
/// `ItemUsageValue::m_craftingReagentItemIdsForCraftableItem`.
#[derive(Debug, Default, Clone, Copy)]
pub struct BotCraftableReagentRow {
    /// The item id produced by a `CREATE_ITEM` craft spell.
    pub crafted_item_id: u32,
    /// An item id that craft spell consumes as a reagent.
    pub reagent_item_id: u32,
    /// How many of `reagent_item_id` the craft consumes.
    pub reagent_count: u32,
}

/// One `(crafting skill, crafted item)` pairing — a row of the AHbot's craft-by-skill map, built by
/// joining `SkillLineAbility` (skill → spell) with each spell's `CREATE_ITEM` effect output. A
/// skill's full crafted-item set is every row sharing its `skill_id`. upstream: the
/// `IsCraftedBySpell` (non-reagent branch) scan in `ahbot::TradeSkill::ContainsInternal`.
#[derive(Debug, Default, Clone, Copy)]
pub struct BotCraftSkillItemRow {
    /// The crafting `SkillLine` id.
    pub skill_id: u32,
    /// An item id a spell of that skill creates (`SPELL_EFFECT_CREATE_ITEM` output).
    pub item_id: u32,
}

/// A pending incoming trade the bot should react to — a real (non-bot) player opened the trade and
/// pressed Accept. The bot weighs `trader_money` against its own `bot_money` (a money-only gold gift
/// when `has_items` is false) and, if fair, accepts and folds the surplus into its persistent
/// trade-familiarity discount with that player. upstream: the `TRADE_STATUS_TRADE_ACCEPT` branch of
/// `TradeStatusAction::Execute`.
#[derive(Debug, Default, Clone, Copy)]
pub struct BotTradeOffer {
    /// The real player who opened the trade and accepted.
    pub trader: u64,
    /// The gold the trader put up.
    pub trader_money: u32,
    /// The gold the bot itself put up (normally `0` — bots don't auto-offer gold).
    pub bot_money: u32,
    /// Whether either side placed an item in a traded slot (the hire-discount reaction is gold-only).
    pub has_items: bool,
}

/// The map-side inputs to `LeaveFarAwayAction::isUseful` (and the `leader is afk` trigger) that the
/// per-bot tick can't derive on its own: group-member safety, and the group leader's AFK flag /
/// level / guild. `None` from the seam means the bot isn't in a group or the group has no leader (an
/// early `isUseful` false). upstream: `LeaveFarAwayAction::isUseful` + `LeaderIsAfkTrigger`.
#[derive(Debug, Default, Clone, Copy)]
pub struct BotLeaveFarAwayFacts {
    /// Every group member (the bot included) is "safe" — on the bot's map+instance and not mid-
    /// teleport. upstream: `for member in group: if !ai->IsSafe(member) return false`.
    pub all_members_safe: bool,
    /// The group leader (`== GetGroupMaster()` for an autonomous bot) is flagged AFK. upstream:
    /// `LeaderIsAfkTrigger`: `leader->isAFK()`.
    pub leader_is_afk: bool,
    /// The group leader's level (`0` when the leader is on another map and unreadable — `isUseful`'s
    /// member-safety check already fails in that case). upstream: `groupMaster->GetLevel()`.
    pub leader_level: u8,
    /// The group leader's guild id (`0` = no guild / unreadable). upstream: `groupMaster->GetGuildId()`.
    pub leader_guild_id: u32,
}

/// One `(dropped item, source entry)` pair of the guild-task drop map: a source the item can be
/// obtained from. `source_entry` is signed — positive is a creature entry (a mob drop), negative is
/// a gameobject entry negated (a gather node / chest). One item emits one row per distinct source.
/// upstream: the entries of `DropMapValue::Calculate` (`DropMap`), read as the `"item drop list"`.
#[derive(Debug, Default, Clone, Copy)]
pub struct BotItemDropRow {
    /// The dropped item id.
    pub item_id: u32,
    /// The source: `+creature_entry` (mob) or `-gameobject_entry` (gather node / chest).
    pub source_entry: i32,
}

#[derive(Debug, Default, Clone)]
pub struct BotWeightScaleRow {
    pub id: u32,
    pub class_id: u32,
    pub name: String,
}
#[derive(Debug, Default, Clone)]
pub struct BotWeightScaleStatRow {
    pub scale_id: u32,
    pub stat: String,
    pub weight: i32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotQuestItemRow {
    pub item_id: u32,
    pub quest_id: u32,
    pub min_level: u32,
    pub required_classes: u32,
    pub required_races: u32,
    pub zone_or_sort: u32,
    pub reward_rep_faction: u32,
    pub reward_rep_value: i32,
    pub is_choice: bool,
    /// Whether the quest is repeatable (turn-in-again). upstream: `Quest::IsRepeatable`
    /// (`QUEST_SPECIAL_FLAG_REPEATABLE`). Drives the guild-task repeatable-reward index.
    pub repeatable: bool,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotVendorItemRow {
    pub vendor_entry: u32,
    pub item_id: u32,
    pub vendor_faction_template: u32,
    pub vendor_faction: u32,
    pub required_reputation_rank: u32,
    pub required_reputation_faction: u32,
    pub condition_id: u32,
    /// Whether this vendor stocks the item with a limited per-restock max (`npc_vendor.maxcount > 0`).
    /// upstream: `m_itemIdsSoldByAnyVendorsWithLimitedMaxCount`.
    pub limited_max_count: bool,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotItemEnchantmentRow {
    pub entry: u32,
    pub ench: u32,
    pub chance: f32,
}
#[derive(Debug, Default, Clone)]
pub struct BotEnchantInfo {
    pub id: u32,
    pub type_: [u32; 3],
    pub amount: [i32; 3],
    pub spell_id: [u32; 3],
    pub description: String,
    pub is_valid: bool,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotItemRarityRow {
    pub item_id: u32,
    pub rarity: f32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotEquipCacheRow {
    pub clazz: u32,
    pub spec: u32,
    pub level: u32,
    pub slot: u32,
    pub quality: u32,
    pub item_id: u32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotRandomCacheRow {
    pub level_bucket: u32,
    pub kind: u32,
    pub item_id: u32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotGemPropertiesRow {
    pub id: u32,
    pub spell_item_enchantment: u32,
    pub color: u32,
    pub required_skill_id: u32,
    pub required_skill_value: u32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotPlayerItemCtx {
    pub guid_low: u32,
    pub level: u32,
    pub class_id: u32,
    pub race_id: u32,
    pub team: u32,
    pub pvp_rank: u32,
    pub map_id: u32,
    pub in_world: bool,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotDeleteEventState {
    pub scheduled: bool,
    pub delete_friends: bool,
}
#[derive(Debug, Default, Clone)]
pub struct BotNamePoolRow {
    pub gender_index: u8,
    pub name: String,
    pub is_taken: bool,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotCharAppearance {
    pub skin_color: u8,
    pub face_id: u8,
    pub face_color: u8,
    pub hair_style: u8,
    pub hair_color: u8,
    pub facial_hair: u8,
    pub success: bool,
}
#[derive(Debug, Default, Clone)]
pub struct BotCreateParams {
    pub account_id: u32,
    pub race: u8,
    pub cls: u8,
    pub gender: u8,
    pub name: String,
    pub skin_color: u8,
    pub face_id: u8,
    pub face_color: u8,
    pub hair_style: u8,
    pub hair_color: u8,
    pub facial_hair: u8,
}
#[derive(Debug, Default, Clone)]
pub struct BotPlayerSnapshot {
    pub in_world: bool,
    pub level: u8,
    pub guild_id: u32,
    pub team: u32,
    pub name: String,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotCharacterAccount {
    pub account_id: u32,
    pub guid_low: u32,
}
#[derive(Debug, Default, Clone)]
pub struct BotEventRow {
    pub bot: u32,
    pub event: String,
    pub value: u32,
    pub last_change_time: u32,
    pub valid_in: u32,
    pub data: String,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotWorldDiffSample {
    pub current_diff_ms: f32,
    pub average_diff_ms: f32,
    pub max_diff_ms: f32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotTeleportRow {
    pub level: u32,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
}
#[derive(Debug, Default, Clone)]
pub struct BotNamedLocationRow {
    pub name: String,
    pub map_id: u32,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub orientation: f32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotBgQueueEntry {
    pub queue_type: u32,
    pub bracket_id: u32,
    pub team_id: u32,
    pub is_bot: bool,
    pub level: u32,
    pub map_id: u32,
    pub arena_rating: u32,
    pub arena_type: u8,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotLfgQueueEntry {
    pub team_id: u8,
    pub dungeon_id: u32,
    pub role_mask: u32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotAhMirrorRow {
    pub item_id: u32,
    pub buyout: u32,
    pub count: u32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotRealPlayerLevel {
    pub level: u32,
    pub total_time: u32,
}
#[derive(Debug, Default, Copy, Clone)]
pub struct BotStatsRow {
    pub guid: u32,
    pub race: u8,
    pub class_id: u8,
    pub team: u8,
    pub level: u32,
    pub flags: u32,
}

/// A pet's reaction stance — what it engages on its own. upstream: `ReactStates`
/// (`REACT_PASSIVE` 0 / `REACT_DEFENSIVE` 1 / `REACT_AGGRESSIVE` 2).
#[derive(Debug, Default, Copy, Clone, PartialEq, Eq)]
pub enum PetReactState {
    /// Never engages unbidden.
    Passive,
    /// Answers attacks on itself and its owner (a new pet's stance).
    #[default]
    Defensive,
    /// Engages any hostile it sees.
    Aggressive,
}

impl PetReactState {
    /// The stance for its server value; anything above aggressive clamps to aggressive.
    #[must_use]
    pub const fn from_raw(raw: u8) -> Self {
        match raw {
            0 => Self::Passive,
            1 => Self::Defensive,
            _ => Self::Aggressive,
        }
    }

    /// The stance's server value.
    #[must_use]
    pub const fn raw(self) -> u8 {
        match self {
            Self::Passive => 0,
            Self::Defensive => 1,
            Self::Aggressive => 2,
        }
    }
}

/// A dungeon meeting stone: the dungeon it queues for, the levels it serves, and where it stands.
/// upstream: classic/src/game/LFG/LFGQueue.h `MeetingStoneInfo` (built by `LoadMeetingStones`).
#[derive(Debug, Clone, PartialEq)]
pub struct MeetingStone {
    /// The stone's `meetingstone.areaID` — the dungeon area the queue matches on.
    pub area_id: u32,
    /// `meetingstone.minLevel` (`0` = no floor).
    pub min_level: u32,
    /// `meetingstone.maxLevel` (`0` = no cap).
    pub max_level: u32,
    /// The dungeon's area name (`AreaTable.dbc`), e.g. "The Deadmines".
    pub name: String,
    /// The map the stone is spawned on.
    pub map_id: u32,
    /// Spawn x.
    pub x: f32,
    /// Spawn y.
    pub y: f32,
    /// Spawn z.
    pub z: f32,
    /// Whether the stone is spawned anywhere (a few templates never are; their map and position
    /// are then zero, as upstream's `LoadMeetingStones` leaves them).
    pub spawned: bool,
}

impl MeetingStone {
    /// Whether the stone serves a player of `level`: inside `minLevel..=maxLevel`, a `0` bound being
    /// no bound. upstream: `LFGQueue::GetDungeonsForPlayer`.
    #[must_use]
    pub fn serves_level(&self, level: u32) -> bool {
        (self.max_level == 0 || self.max_level >= level)
            && (self.min_level == 0 || self.min_level <= level)
    }

    /// Whether `typed` names this stone's dungeon: a case-insensitive match against the start of
    /// the area name, with or without its leading "The" ("deadmines" → "The Deadmines").
    #[must_use]
    pub fn is_named(&self, typed: &str) -> bool {
        let wanted = typed.trim().to_lowercase();
        let wanted = wanted.strip_prefix("the ").unwrap_or(&wanted);
        let name = self.name.to_lowercase();
        let name = name.strip_prefix("the ").unwrap_or(&name);
        !wanted.is_empty() && name.starts_with(wanted)
    }
}

/// A dungeon a human waits for in the meeting-stone queue, with the continent of their closest
/// graveyard. upstream: one `RandomPlayerbotMgr::LfgDungeons[team]` entry
/// (`(zoneId << 16) | areaId`, the zone being the graveyard `JoinLFG` resolves a map from).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LfgWanted {
    /// The queued area (`meetingstone.areaID`).
    pub area_id: u32,
    /// The map of the human's closest graveyard.
    pub grave_map_id: u32,
}

/// One player waiting in the meeting-stone queue. upstream: `LFGPlayerQueueInfo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LfgQueued {
    /// The area queued for.
    pub area_id: u32,
    /// Time waited solo, ms (`0` in a queued group).
    pub time_in_lfg_ms: u32,
    /// Queued as a group member.
    pub grouped: bool,
}

/// The random-bot manager's last read of the meeting-stone queue, published for the bots: the
/// dungeons humans wait for per side, and who is queued. Refreshed every `CheckLfgQueue` pass.
/// upstream: `RandomPlayerbotMgr::LfgDungeons` + the `LFGQueue::IsPlayerInQueue` reads.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LfgBoard {
    /// Per team (`0` Alliance, `1` Horde): the dungeons its humans wait for.
    pub wanted: [Vec<LfgWanted>; 2],
    /// Every queued player by low guid.
    pub queued: std::collections::BTreeMap<u32, LfgQueued>,
}

impl LfgBoard {
    /// The dungeons `team`'s humans wait for (empty for an unknown team).
    #[must_use]
    pub fn wanted_for(&self, team: u8) -> &[LfgWanted] {
        self.wanted
            .get(usize::from(team))
            .map_or(&[], Vec::as_slice)
    }
}

/// A player's party as the get-a-group words read it (design D26).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyView {
    /// The leader.
    pub leader: UnitHandle,
    /// Every member, the player included.
    pub members: Vec<UnitHandle>,
    /// Whether it is a raid.
    pub is_raid: bool,
}

impl PartyView {
    /// Whether the party has no free slot (5 for a party, 40 for a raid). upstream: `Group::IsFull`.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.members.len() >= if self.is_raid { 40 } else { 5 }
    }
}

/// A role a human's group lacks that no online bot could fill, for the population manager to log
/// in a bot for (design D26 "spawn on demand"). The host adds where the human stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupNeedRequest {
    /// The human asking.
    pub human: UnitHandle,
    /// The LFG role bit wanted.
    pub role: u8,
    /// Lowest level that fits.
    pub min_level: u32,
    /// Highest level that fits.
    pub max_level: u32,
    /// The dungeon named (`meetingstone.areaID`), `0` for none.
    pub area_id: u32,
}
