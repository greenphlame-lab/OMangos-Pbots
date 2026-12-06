//! Item valuation — the faithful port of `ItemUsageValue` (the bot's "what is this
//! item good for" brain).
//!
//! Every item a bot loots, carries, or sees on a vendor/auctioneer is classified
//! into one [`ItemUsage`]; that classification drives equip/keep/need/greed/sell/
//! auction/destroy decisions across the behaviour tree. The classifier rests on
//! the already-ported [`crate::itempool`] (`RandomItemMgr`: stat weights, rarity,
//! equip-for-spec rules, item prototypes) plus live `World` reads of the bot.
//!
//! Ported incrementally, subsystem by subsystem — this module starts with the
//! enums, the [`ItemQualifier`], and the equip classification
//! ([`query_item_usage_for_equip`]); later passes add the skill/craft/consumable/
//! quest/vendor/auction arms of `ItemUsageValue::Calculate`.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/values/ItemUsageValue.{h,cpp}

use playerbot_world::{BotItemPrototype, BotSpellEntryInfo, World};

use crate::engine::context::TickContext;
use crate::itempool::host as itempool;
use crate::itempool::slots;
use crate::num;

/// Why a bot finds an item useful — the result of classifying one item. Drives whether the bot
/// equips, keeps, needs/greeds on a roll, sells, auctions, disenchants, or destroys it. upstream:
/// `enum class ItemUsage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ItemUsage {
    /// No use to the bot — sellable/destroyable junk.
    None = 0,
    /// An equip upgrade for a slot (a higher stat-weight than what is worn, or an empty usable slot
    /// the bot should fill).
    Equip = 1,
    /// Equippable and usable, but not an upgrade over the current item (a sidegrade/worse) — kept as
    /// a fallback, not actively sought.
    BadEquip = 2,
    /// Equippable but currently broken (zero durability) — needs repair before it helps.
    BrokenEquip = 3,
    /// Needed to hand in or progress a quest.
    Quest = 4,
    /// A trade-skill material the bot's professions need (buy more / craft with).
    Skill = 5,
    /// A consumable the bot uses (food, drink, potion, bandage, scroll, …).
    Use = 6,
    /// Reserved for a guild task hand-in. upstream: `ITEM_USAGE_GUILD_TASK`.
    GuildTask = 7,
    /// Worth disenchanting rather than selling (enchanter surplus).
    Disenchant = 8,
    /// Surplus worth more listed on the auction house than vendored.
    Ah = 9,
    /// An auctionable item the bot cannot currently list (e.g. broken) — `ITEM_USAGE_BROKEN_AH`.
    BrokenAh = 10,
    /// Keep in bags — neither equipped nor sold (hearthstone, soul shards under the floor, shared
    /// guild reagents, …).
    Keep = 11,
    /// Sell to a vendor (worth more there than on the AH, or nothing else wants it).
    Vendor = 12,
    /// Ammunition the bot's ranged weapon consumes.
    Ammo = 13,
    /// A player/master force-flagged this item as "need" on rolls. upstream: `ITEM_USAGE_FORCE_NEED`.
    ForceNeed = 14,
    /// A player/master force-flagged this item as "greed" on rolls. upstream: `ITEM_USAGE_FORCE_GREED`.
    ForceGreed = 15,
    /// Not useful yet but soon: gear a few levels off, or a material for a profession the bot has
    /// that it can't use for anything now. Banked, not sold, by a free bot with the `rpg bank`
    /// strategy. upstream: `ITEM_USAGE_BANK`.
    Bank = 16,
}

/// A master-supplied override of an item's normal usage, set via chat (`force item usage`). upstream:
/// `enum class ForceItemUsage`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum ForceItemUsage {
    /// Normal usage — defer to [`ItemUsage`] classification.
    #[default]
    None = 0,
    /// Never sell this item.
    Keep = 1,
    /// Equip it if no other forced item already occupies the slot.
    Equip = 2,
    /// Acquire more and greed for rolls.
    Greed = 3,
    /// Acquire more and need for rolls.
    Need = 4,
    /// Keep in bags, never equip.
    Bag = 5,
}

/// Identifies a specific item *instance variant* for classification and pricing — the item template
/// plus the modifiers that change its value. In vanilla (1.12) that is the permanent enchant and the
/// random-property roll; gems are a later-expansion concept and are intentionally absent. upstream:
/// `ItemQualifier` (the `MANGOSBOT_ZERO` shape).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ItemQualifier {
    /// The item-template entry. `0` means "no item" (the `operator bool` false case).
    pub item_id: u32,
    /// The applied permanent enchant id (`0` for none).
    pub enchant_id: u32,
    /// The random-property roll (`0` for none; negative ids are random suffixes).
    pub random_property_id: i32,
}

impl ItemQualifier {
    /// A bare qualifier for `item_id` with no enchant or random property — the common loot/auction
    /// case where only the template matters.
    #[must_use]
    pub fn new(item_id: u32) -> Self {
        Self {
            item_id,
            enchant_id: 0,
            random_property_id: 0,
        }
    }

    /// Whether this qualifier names an actual item. upstream: `ItemQualifier::operator bool`.
    #[must_use]
    pub fn is_some(self) -> bool {
        self.item_id != 0
    }
}

/// One side of an equip comparison: the item plus the three values that decide an upgrade — its
/// spec-gated stat weight (`0` when the item is unusable, the wrong spec, or has no stats), quality,
/// and item level.
#[derive(Debug, Clone, Copy, Default)]
struct EquipCandidate {
    /// The item-template entry (`0` = an empty target slot).
    item_id: u32,
    /// The bot's live, spec-gated stat weight for this item ([`itempool::live_stat_weight`]).
    weight: u32,
    /// `item_template.quality`.
    quality: u32,
    /// `item_template.item_level`.
    item_level: u32,
    /// `item_template.class` — used to apply the armor-only subclass downgrade gate.
    class_id: u32,
    /// `item_template.subclass` — the armor type (cloth/leather/mail/plate), for the downgrade gate.
    sub_class: u32,
    /// Whether this item is broken (zero durability) — the bot keeps a broken upgrade until repaired
    /// and will replace broken worn gear with anything usable.
    broken: bool,
}

/// Classify how `item_id` rates as gear for the bot right now — a slot upgrade ([`ItemUsage::Equip`]),
/// a usable fallback ([`ItemUsage::BadEquip`]), or not worth equipping ([`ItemUsage::None`]). The
/// faithful core of `ItemUsageValue::QueryItemUsageForEquip`'s general weapon/armor path, gated on
/// `CanUseItem` and read over the bot's live spec and worn gear through [`crate::itempool`].
///
/// Special item classes handled ahead of the general ladder: containers (bigger bag), tabards (the
/// 10%-whim swap), and quivers/ammo pouches (hunter ranged-bag upgrade). `MustEquipForQuest` is a
/// vanilla no-op (its only special-cased item, 39371 / quest 12720, is WotLK-only), so upstream's two
/// must-equip ladder branches never fire here and are omitted. upstream:
/// `ItemUsageValue::QueryItemUsageForEquip`.
#[must_use]
pub fn query_item_usage_for_equip<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    item_id: u32,
) -> ItemUsage {
    let Some(proto) = itempool::prototype(item_id) else {
        return ItemUsage::None;
    };
    // upstream's first gate: an item the bot cannot use/wear is never an equip candidate.
    if !query_can_use_item(ctx, item_id) {
        return ItemUsage::None;
    }
    // Bags: equip a generic bag larger than the bot's smallest worn one. Non-bag containers
    // (quivers/ammo pouches) are a deferred special class. upstream: the CONTAINER branch.
    if proto.class_id == crate::itempool::equip_filter::item_class::CONTAINER {
        const SUBCLASS_GENERIC_BAG: u32 = 0;
        if proto.sub_class != SUBCLASS_GENERIC_BAG
            || ctx.interface.bot_smallest_bag_size() >= proto.container_slots
        {
            return ItemUsage::None;
        }
        return ItemUsage::Equip;
    }
    // Quiver / ammo pouch: a hunter upgrades a worse equipped quiver of the type matching their
    // ranged weapon. upstream: the ITEM_CLASS_QUIVER branch.
    if proto.class_id == crate::itempool::equip_filter::item_class::QUIVER {
        return query_quiver(ctx, &proto);
    }
    let inv_type = u8::try_from(proto.inventory_type).unwrap_or(slots::inv::NON_EQUIP);
    let Some(slot) = equip_target_slot(inv_type) else {
        // Not a general equip slot — quiver/container/tabard/ammo are phase-1c special classes.
        return ItemUsage::None;
    };

    let guid_low = ctx.interface.factory_bot_guid_low();
    let spec = itempool::player_spec_id(guid_low);
    let new = EquipCandidate {
        item_id,
        weight: itempool::live_stat_weight(guid_low, item_id, spec),
        quality: proto.quality,
        item_level: proto.item_level,
        class_id: proto.class_id,
        sub_class: proto.sub_class,
        broken: ctx.interface.bot_item_broken(item_id),
    };

    let old_item = ctx.interface.factory_bot_equipped_item_in_slot(slot);
    let old = if old_item == 0 {
        EquipCandidate::default()
    } else {
        let old_proto = itempool::prototype(old_item);
        EquipCandidate {
            item_id: old_item,
            weight: itempool::live_stat_weight(guid_low, old_item, spec),
            quality: old_proto.as_ref().map_or(0, |p| p.quality),
            item_level: old_proto.as_ref().map_or(0, |p| p.item_level),
            class_id: old_proto.as_ref().map_or(0, |p| p.class_id),
            sub_class: old_proto.map_or(0, |p| p.sub_class),
            broken: ctx.interface.factory_bot_equipped_item_broken(slot),
        }
    };

    // Tabard: a slotted tabard is swapped only on a 10% whim, otherwise kept; a tabard the bot does
    // not own yet is acquired. (An empty tabard slot falls through to the general ladder → BadEquip,
    // matching upstream's `!oldItem` path.) upstream: the INVTYPE_TABARD branch.
    if inv_type == slots::inv::TABARD && old.item_id != 0 {
        let count = ctx
            .interface
            .item_count_in_bags(playerbot_world::ItemId(item_id));
        let max_stack = ctx
            .interface
            .item_max_stack_size(playerbot_world::ItemId(item_id));
        let stacks = num::trunc_f32_u32(current_stacks(count, max_stack));
        let roll = ctx.interface.random_u32(1, 100);
        return classify_tabard(item_id, old.item_id, stacks, roll);
    }

    classify_equip(new, old)
}

/// The tabard special-case of `QueryItemUsageForEquip`, reached when the tabard slot already holds
/// `old_id`. If the bot already owns the new tabard (`current_stacks > 0`) it keeps it and only swaps
/// it in on a 10% roll; otherwise it acquires the new tabard. `roll_1_100` is upstream's
/// `urand(1, 100)`. upstream: the `INVTYPE_TABARD` branch of `QueryItemUsageForEquip`.
fn classify_tabard(new_id: u32, old_id: u32, current_stacks: u32, roll_1_100: u32) -> ItemUsage {
    if current_stacks > 0 {
        if new_id != old_id && roll_1_100 <= 10 {
            return ItemUsage::Equip;
        }
        return ItemUsage::Keep;
    }
    ItemUsage::Equip
}

/// `item_template.subclass` value of an ammo pouch within the QUIVER class (the rest are quivers).
const QUIVER_SUB_AMMO_POUCH: u32 = 3;
/// `item_template.subclass` ranged weapon types (within the WEAPON class).
const WEAPON_SUB_BOW: u32 = 2;
const WEAPON_SUB_GUN: u32 = 3;
const WEAPON_SUB_CROSSBOW: u32 = 18;

/// The quiver / ammo-pouch special-case of `QueryItemUsageForEquip`. Only a hunter with a ranged
/// weapon equipped (`ranged_subclass != u32::MAX`) considers one, and only when its type suits the
/// weapon (ammo pouch → gun; quiver → bow/crossbow); it is then an upgrade over any equipped quiver
/// of lower item level (or equal level + lower quality). `equipped_quivers` is the `(item_level,
/// quality)` of each currently-equipped quiver. upstream: the `ITEM_CLASS_QUIVER` branch.
fn classify_quiver(
    new_sub_class: u32,
    new_item_level: u32,
    new_quality: u32,
    is_hunter: bool,
    ranged_subclass: u32,
    equipped_quivers: &[(u32, u32)],
) -> ItemUsage {
    if !is_hunter || ranged_subclass == u32::MAX {
        return ItemUsage::None;
    }
    let suits_weapon = if new_sub_class == QUIVER_SUB_AMMO_POUCH {
        ranged_subclass == WEAPON_SUB_GUN
    } else {
        ranged_subclass == WEAPON_SUB_BOW || ranged_subclass == WEAPON_SUB_CROSSBOW
    };
    if !suits_weapon {
        return ItemUsage::None;
    }
    for &(item_level, quality) in equipped_quivers {
        if item_level < new_item_level || (item_level == new_item_level && quality < new_quality) {
            return ItemUsage::Equip;
        }
    }
    ItemUsage::None
}

/// The quiver/ammo-pouch equip arm wired to live state: reads the bot's class + equipped ranged
/// weapon, gathers the `(item_level, quality)` of its equipped quivers (filtering the equipped bags
/// to the QUIVER class via the item pool), and runs [`classify_quiver`]. upstream: the
/// `ITEM_CLASS_QUIVER` branch of `QueryItemUsageForEquip`.
fn query_quiver<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    proto: &BotItemPrototype,
) -> ItemUsage {
    use crate::itempool::equip_filter::{class, item_class};

    let is_hunter = ctx.self_class_id() == class::HUNTER;
    let ranged_subclass = ctx.interface.bot_equipped_ranged_subclass();
    let equipped: Vec<(u32, u32)> = ctx
        .interface
        .bot_equipped_bag_item_ids()
        .iter()
        .filter_map(|&id| itempool::prototype(id))
        .filter(|p| p.class_id == item_class::QUIVER)
        .map(|p| (p.item_level, p.quality))
        .collect();
    classify_quiver(
        proto.sub_class,
        proto.item_level,
        proto.quality,
        is_hunter,
        ranged_subclass,
        &equipped,
    )
}

/// The pure upgrade decision over two pre-fetched [`EquipCandidate`]s (both already known usable) —
/// factored out so the faithful comparison ladder is unit-tested without itempool/World setup. A
/// spec-appropriate item (positive stat weight) that wins the comparison is [`ItemUsage::Equip`]; a
/// usable item that is better-but-not-spec-appropriate is [`ItemUsage::BadEquip`] (a fallback the bot
/// keeps until it finds something better); otherwise [`ItemUsage::None`]. `should_equip` is upstream's
/// `statWeight > 0` (the spec gate; `live_stat_weight` already returns 0 off-spec). See
/// [`query_item_usage_for_equip`]. The armor-subclass downgrade gate + broken/quest refinements still
/// need per-item subclass/durability and resolve to the general ladder for now. upstream:
/// `ItemUsageValue::QueryItemUsageForEquip`.
fn classify_equip(new: EquipCandidate, old: EquipCandidate) -> ItemUsage {
    let should_equip = new.weight > 0;
    // Empty target slot: a spec-appropriate item is an upgrade; a usable off-spec one is a fallback.
    if old.item_id == 0 {
        return if should_equip {
            ItemUsage::Equip
        } else {
            ItemUsage::BadEquip
        };
    }
    // Already wearing this exact item.
    if new.item_id == old.item_id {
        return ItemUsage::None;
    }
    // A worn weapon/armor with no stat weight is itself junk the bot may replace freely. (Approximated
    // as `old.weight > 0`; faithful for the weapon/armor general path this handles.)
    let existing_should_equip = old.weight > 0;
    // isBetter ladder: higher stat weight, then quality, then item level; when neither side has a
    // stat weight, fall back to quality-and-item-level. upstream `QueryItemUsageForEquip`.
    let is_better = if new.weight > 0 || old.weight > 0 {
        new.weight > old.weight
            || (new.weight == old.weight && new.quality > old.quality)
            || (new.weight == old.weight
                && new.quality == old.quality
                && new.item_level > old.item_level)
    } else {
        new.quality >= old.quality && new.item_level > old.item_level
    };
    let qualifies = is_better && (should_equip || !existing_should_equip);
    if qualifies {
        // Armor never downgrades its type (no plate→mail→…→cloth): the new piece's subclass must be
        // at least the worn one's. A downgrade falls through to the broken-gear replacement below.
        let armor_downgrade = new.class_id == crate::itempool::equip_filter::item_class::ARMOR
            && new.sub_class < old.sub_class;
        if !armor_downgrade {
            // A broken upgrade is kept until repaired; otherwise equip (or fallback-equip).
            if new.broken && !old.broken {
                return ItemUsage::BrokenEquip;
            }
            return if should_equip {
                ItemUsage::Equip
            } else {
                ItemUsage::BadEquip
            };
        }
    }
    // Replace broken worn gear with anything usable, even when it is not otherwise an upgrade.
    if old.broken && !new.broken {
        return ItemUsage::Equip;
    }
    ItemUsage::None
}

/// The primary equip slot an item of `inventory_type` targets, or `None` when it is not a generally
/// equippable type (bags, quivers, ammo, …). For the double slots (rings, trinkets, main/off-hand)
/// this returns the lower-indexed slot; weighing the second slot is a phase-1c refinement. Reads the
/// viable-slots table that backs `CanEquipItem`. upstream: the `viableSlots` lookup.
fn equip_target_slot(inventory_type: u8) -> Option<u8> {
    let mut target: Option<u8> = None;
    slots::for_each_slot_inv(|equip_slot, inv_type| {
        if inv_type == inventory_type {
            target = Some(target.map_or(equip_slot, |best| best.min(equip_slot)));
        }
    });
    target
}

// ── Pricing (ItemUsageValue's price leaves) ─────────────────────────────────
//
// The auction/vendor price model. Pure over the item prototype plus the bot's drop-rarity
// (`itempool::item_rarity`) and whether any vendor sells the item; the caller supplies both.

/// `item_template.quality` for the poor (grey) tier.
const QUALITY_POOR: u32 = 0;

/// upstream `GetLevelPriceMultiplier` — items scale up in value with their level.
fn level_price_multiplier(item_level: u32) -> f64 {
    let x = 0.1 + f64::from(item_level);
    0.5 + (x / 60.0).exp() / 2.0
}

/// upstream `GetRarityPriceMultiplier` — rarer drops (lower `item_rarity`) are worth more. `rarity`
/// is `RandomItemMgr::GetItemRarity` (`itempool::item_rarity`); below `0.001` it is treated as
/// "unknown" and contributes no premium.
fn rarity_price_multiplier(rarity: f32) -> f64 {
    let x = f64::from(rarity);
    if x < 0.001 {
        return 1.0;
    }
    0.75 + ((140.0 - x) / 50.0).exp() / 6.0
}

/// How many reagent-recursion levels [`item_base_value_with_reagents`] descends — upstream's
/// `GetItemBaseValue` `maxReagentLevel` default.
const ITEM_BASE_VALUE_MAX_REAGENT_LEVEL: u8 = 5;

/// upstream `GetItemBaseValue` — the reference value an item is worth, before the AH sell margin.
/// Grey items are their vendor sell price; vendor-stocked items are their vendor buy price (a bot
/// could rebuy and resell, so the floor is `BuyPrice`); everything else scales `SellPrice` by the
/// rarity and level premiums.
///
/// This is the non-recursive leaf (`maxReagentLevel == 0`): it does not value a craftable item by
/// its reagents. Use [`item_base_value_with_reagents`] for the full upstream behaviour.
#[must_use]
pub fn item_base_value(proto: &BotItemPrototype, rarity: f32, sold_by_any_vendor: bool) -> u32 {
    item_base_value_rec(
        proto,
        rarity,
        sold_by_any_vendor,
        0,
        &|_| Vec::new(),
        &|_| None,
    )
}

/// upstream `GetItemBaseValue` with the reagent recursion live: a craftable item that is neither
/// grey nor vendor-stocked is valued by the summed base value of its reagents (each valued the same
/// way, up to [`ITEM_BASE_VALUE_MAX_REAGENT_LEVEL`] deep), falling back to the `SellPrice`-scaled
/// value when it has no reagents or they sum to zero. Reagent prototypes, rarities, vendor-sold
/// flags, and sub-reagent lists come from the installed item pool.
#[must_use]
pub fn item_base_value_with_reagents(
    proto: &BotItemPrototype,
    rarity: f32,
    sold_by_any_vendor: bool,
) -> u32 {
    item_base_value_rec(
        proto,
        rarity,
        sold_by_any_vendor,
        ITEM_BASE_VALUE_MAX_REAGENT_LEVEL,
        &itempool::all_reagent_item_ids_for_crafting_item,
        &|id| {
            itempool::prototype(id).map(|p| {
                (
                    p,
                    itempool::item_rarity(id),
                    itempool::is_item_sold_by_any_vendor(id),
                )
            })
        },
    )
}

/// The shared `GetItemBaseValue` body. `max_reagent_level` is upstream's recursion budget;
/// `reagents_of(item_id)` yields the `(reagent, count)` craft list and `item_of(item_id)` resolves a
/// reagent's `(prototype, rarity, sold_by_any_vendor)` for the recursion. The leaf
/// ([`item_base_value`]) passes a budget of `0` (so the closures are never called).
fn item_base_value_rec(
    proto: &BotItemPrototype,
    rarity: f32,
    sold_by_any_vendor: bool,
    max_reagent_level: u8,
    reagents_of: &impl Fn(u32) -> Vec<(u32, u32)>,
    item_of: &impl Fn(u32) -> Option<(BotItemPrototype, f32, bool)>,
) -> u32 {
    if proto.quality == QUALITY_POOR {
        return proto.sell_price;
    }
    // A vendor-stocked item can be rebought and resold, so its floor is the vendor buy price; this
    // also short-circuits the recursion for vendor-bought reagents.
    if sold_by_any_vendor {
        return u32::try_from(proto.buy_price).unwrap_or(0);
    }
    if max_reagent_level > 0 {
        let reagents = reagents_of(proto.item_id);
        if !reagents.is_empty() {
            let mut total = 0u32;
            for (reagent_id, count) in reagents {
                if let Some((reagent_proto, reagent_rarity, reagent_sold)) = item_of(reagent_id) {
                    let per = item_base_value_rec(
                        &reagent_proto,
                        reagent_rarity,
                        reagent_sold,
                        max_reagent_level - 1,
                        reagents_of,
                        item_of,
                    );
                    total = total.saturating_add(per.saturating_mul(count));
                }
            }
            if total > 0 {
                return total;
            }
        }
    }
    let factor = rarity_price_multiplier(rarity) * level_price_multiplier(proto.item_level) * 1.5;
    num::truncate_u64_u32(num::scale_u64(u64::from(proto.sell_price), factor))
}

/// upstream `GetBotAHSellMinPrice` — the floor an AH listing should ask (`base × 2.0`).
fn ah_sell_min_price(base_value: u32) -> u32 {
    num::truncate_u64_u32(num::scale_u64(u64::from(base_value), 2.0))
}

/// upstream `GetBotAHSellMaxPrice` — the ceiling an AH listing should ask (`base × 2.5`).
fn ah_sell_max_price(base_value: u32) -> u32 {
    num::truncate_u64_u32(num::scale_u64(u64::from(base_value), 2.5))
}

/// upstream `DesiredPricePerItem` — the buyout-per-item to list a `count`-sized stack at.
///
/// Starts at `price_modifier`'s position (0..100) between the min and max AH price (derived from
/// `base_value`), then — if a rival lists the same stack size — undercuts the lowest rival by
/// `undercut_fraction` (a `frand(0, 0.1)` the caller rolls), and finally floors the result at the
/// min AH price. `lowest_rival_per_item` is the lowest competing buyout-per-item for this exact stack
/// size, excluding the bot's own listings (`None` when there is none).
///
/// The `base_value == 0` branch (price purely from the live AH median) is not modelled: with no base
/// value the min/max are `0` and the result reduces to the rival-undercut (or `0`), which is the same
/// outcome for the items that reach it.
#[must_use]
pub fn desired_price_per_item(
    base_value: u32,
    lowest_rival_per_item: Option<u32>,
    price_modifier: u32,
    undercut_fraction: f32,
) -> u32 {
    let min_ah = ah_sell_min_price(base_value);
    let max_ah = ah_sell_max_price(base_value);
    let span = max_ah.saturating_sub(min_ah);
    let mut desired = min_ah + span.saturating_mul(price_modifier.min(100)) / 100;

    if let Some(lowest) = lowest_rival_per_item
        && lowest > 0
    {
        // undercutByMoney = max(1, lowest × frand(0, 0.1)).
        let undercut =
            num::trunc_f32_u32(num::f32_from_u32(lowest) * undercut_fraction.clamp(0.0, 0.1))
                .max(1);
        desired = if undercut < lowest {
            lowest - undercut
        } else {
            lowest.saturating_sub(1)
        };
    }

    desired.max(min_ah)
}

/// `item_template.bonding` for bind-on-pickup.
const BIND_ON_PICKUP: u32 = 1;

/// `item_template.subclass` values for the consumable class. upstream `enum ItemSubclassConsumable`.
mod consumable_sub {
    pub const CONSUMABLE: u32 = 0;
    pub const POTION: u32 = 1;
    pub const FLASK: u32 = 3;
    pub const SCROLL: u32 = 4;
    pub const FOOD: u32 = 5;
    pub const BANDAGE: u32 = 7;
    pub const CONSUMABLE_OTHER: u32 = 8;
}

/// Whether the bot should buy `proto` from a vendor to flip on the AH. Bind-on-pickup /
/// saturated-market items and ones gated by reputation/honor are skipped; Noggenfogger (2662) is always
/// worth it and the starter copper rod (6217) never; otherwise it is worth buying when the live AH
/// median per item beats 110% of the vendor buy price, when it is limited-stock (non-scroll), or by
/// quality (uncommon+ always; a white recipe book; nothing else). `ah_median` is the live AH median
/// buyout per item (`GetAHMedianBuyoutPricePerItem`, `0` when unknown); `ah_listings_too_cheap` gates
/// a saturated market. The config override item-id lists default empty. upstream:
/// `ItemUsageValue::IsWorthBuyingFromVendorToResellAtAH`.
#[must_use]
pub fn is_worth_buying_from_vendor_to_resell(
    proto: &BotItemPrototype,
    ah_median: u32,
    ah_listings_too_cheap: bool,
    is_limited_supply: bool,
) -> bool {
    use crate::itempool::equip_filter::item_class;
    use crate::itempool::rarity::quality;

    /// Noggenfogger Elixir — a fun consumable that always finds AH buyers.
    const ITEM_NOGGENFOGGER: u32 = 2662;
    /// Runed Copper Rod — the enchanter starter, never worth flipping.
    const ITEM_COPPER_ROD: u32 = 6217;
    /// `ITEM_SUBCLASS_BOOK` (recipe class).
    const RECIPE_BOOK: u32 = 0;

    if proto.bonding == BIND_ON_PICKUP || ah_listings_too_cheap {
        return false;
    }
    if proto.item_id == ITEM_NOGGENFOGGER {
        return true;
    }
    if proto.item_id == ITEM_COPPER_ROD {
        return false;
    }
    if proto.required_reputation_faction > 0
        || proto.required_reputation_rank > 0
        || proto.required_honor_rank > 0
    {
        return false;
    }
    let buy_price = u32::try_from(proto.buy_price).unwrap_or(0);
    if ah_median > num::truncate_u64_u32(num::scale_u64(u64::from(buy_price), 1.1)) {
        return true;
    }
    if is_limited_supply
        && !(proto.class_id == item_class::CONSUMABLE && proto.sub_class == consumable_sub::SCROLL)
    {
        return true;
    }
    // Skill-gated items are not worth speculating on (recipes excepted).
    if proto.required_skill > 0 && proto.class_id != item_class::RECIPE {
        return false;
    }
    match proto.quality {
        quality::NORMAL => proto.class_id == item_class::RECIPE && proto.sub_class == RECIPE_BOOK,
        quality::UNCOMMON
        | quality::RARE
        | quality::EPIC
        | quality::LEGENDARY
        | quality::ARTIFACT => true,
        _ => false,
    }
}

/// upstream `GetBotSellPrice` — the per-item price the bot lists an item at, floored so it never asks
/// less than 110% of the vendor sell price. `sell_multiplier` is the bot's `GetSellMultiplier`
/// (`0.8..2.5`, a per-bot persisted roll).
#[must_use]
pub fn get_bot_sell_price(proto: &BotItemPrototype, base_value: u32, sell_multiplier: f64) -> u32 {
    let from_base =
        num::truncate_u64_u32(num::scale_u64(u64::from(base_value) + 1, sell_multiplier));
    let from_vendor = num::truncate_u64_u32(num::scale_u64(u64::from(proto.sell_price), 1.1));
    from_base.max(from_vendor)
}

/// upstream `AreCurrentAHListingsTooCheap` — true when the lowest live AH listing already sits at (or
/// within 1% of) the minimum acceptable price, so listing more would only pile onto a saturated
/// market. `lowest_ah_listing` is the lowest current buyout among listings of the item, or `None`
/// when there are none (which is also the default when the off-AH listing query is disabled, making
/// this `false`).
#[must_use]
pub fn are_current_ah_listings_too_cheap(base_value: u32, lowest_ah_listing: Option<u32>) -> bool {
    let Some(lowest) = lowest_ah_listing else {
        return false;
    };
    if lowest == 0 {
        return false;
    }
    let min_acceptable = ah_sell_min_price(base_value);
    let margin = num::truncate_u64_u32(num::scale_u64(u64::from(min_acceptable), 0.01));
    lowest <= min_acceptable + margin
}

/// upstream `IsMoreProfitableToSellToAHThanToVendor` — whether the bot should auction an item rather
/// than vendor it, by quality and class over the prototype plus vendor-set membership.
///
/// Two upstream branches are not modelled and documented here rather than faked: the crafting-reagent
/// shortcut (`IsItemUsedToCraftAnything && !sold_by_vendor → true`) waits on the crafting valuation
/// (a later phase) — until then a craft reagent is judged by its quality/class like any other item;
/// and the config item-id override lists (`ahOverVendorItemIds` / `vendorOverAHItemIds`) default empty.
#[must_use]
pub fn is_more_profitable_to_sell_to_ah_than_to_vendor(
    proto: &BotItemPrototype,
    base_value: u32,
    sold_by_vendor: bool,
    sold_with_limited_maxcount: bool,
    ah_listings_too_cheap: bool,
) -> bool {
    use crate::itempool::equip_filter::{armor_sub, item_class};
    use crate::itempool::rarity::quality;

    if proto.bonding == BIND_ON_PICKUP {
        return false;
    }
    if ah_listings_too_cheap {
        return false;
    }
    // Noggenfogger Elixir — a fun consumable that always finds AH buyers.
    if proto.item_id == 2662 {
        return true;
    }
    if proto.class_id == item_class::QUEST {
        return true;
    }
    // Limited-stock vendor items (not scrolls) hold value on the AH.
    if sold_with_limited_maxcount
        && !(proto.class_id == item_class::CONSUMABLE && proto.sub_class == consumable_sub::SCROLL)
    {
        return true;
    }

    match proto.quality {
        quality::NORMAL => match proto.class_id {
            // White weapons / armor / projectiles are trash, except cosmetic (shirt-tier) misc armor
            // that is actually worth something.
            item_class::WEAPON | item_class::PROJECTILE => false,
            item_class::ARMOR => proto.sub_class == armor_sub::MISC && base_value > 10,
            // Most reagents are vendor-stocked; only the non-vendor ones are worth auctioning.
            item_class::REAGENT => !sold_by_vendor,
            item_class::CONSUMABLE => match proto.sub_class {
                consumable_sub::SCROLL => false,
                consumable_sub::CONSUMABLE | consumable_sub::FOOD => !sold_by_vendor,
                _ => true,
            },
            _ => true,
        },
        quality::UNCOMMON
        | quality::RARE
        | quality::EPIC
        | quality::LEGENDARY
        | quality::ARTIFACT => true,
        // POOR (grey) and any unknown quality are worth no more than their vendor price.
        _ => false,
    }
}

/// upstream `GetAhDepositCost` — the bot's (deliberately conservative, ~3×) estimate of the AH
/// deposit for listing a `count`-stack, used to judge whether auctioning clears its costs. In vanilla
/// the listing runs 8h (4 × the 2h deposit block) at a 15% rate tripled, i.e. `sell_price × count ×
/// 1.8`. The server's `Auction.Deposit.Min` / `Rate.Auction.Deposit` are not modelled here (the real
/// charge is applied by `auction_sell`).
pub(crate) fn ah_deposit_cost(sell_price: u32, count: u32) -> u32 {
    // 4 deposit blocks × (15% × 3) = ×1.8.
    num::truncate_u64_u32(u64::from(sell_price) * u64::from(count) * 4 * 45 / 100)
}

// ── Consumable classification (ItemUsageValue's USE-arm predicates) ─────────
//
// Pure classifiers over an item prototype (plus, for the potion checks, a spell-effect lookup the
// caller supplies). Calculate's consumable arm uses them to decide whether a bot should carry a
// given food/drink/potion/bandage. upstream: `ItemUsageValue::Is{HpFoodOrDrink, ManaFoodOrDrink,
// HealingPotion, ManaPotion, Bandage}`.

/// `spell_template.SpellCategory` for solid food (heals over time while seated).
const FOOD_CATEGORY: u32 = 11;
/// `spell_template.SpellCategory` for drink (restores mana over time while seated).
const DRINK_CATEGORY: u32 = 59;

/// Spell effect ids the potion predicates look for.
mod spell_effect {
    /// `SPELL_EFFECT_HEAL` — direct heal (healing potion).
    pub const HEAL: u32 = 10;
    /// `SPELL_EFFECT_ENERGIZE` — restore power (mana potion).
    pub const ENERGIZE: u32 = 30;
}

/// Whether `proto` is a food/drink item carrying a spell in `category` — the shared core of
/// [`is_hp_food_or_drink`] and [`is_mana_food_or_drink`]. Reads the proto spell categories directly
/// (no spell lookup needed). upstream: the body of `IsHpFoodOrDrink` / `IsManaFoodOrDrink`.
fn is_food_or_drink_in_category(proto: &BotItemPrototype, category: u32) -> bool {
    use crate::itempool::equip_filter::item_class;
    if proto.class_id != item_class::CONSUMABLE {
        return false;
    }
    if !matches!(
        proto.sub_class,
        consumable_sub::CONSUMABLE | consumable_sub::FOOD | consumable_sub::CONSUMABLE_OTHER
    ) {
        return false;
    }
    proto.spells.iter().any(|s| s.spell_category == category)
}

/// Whether `proto` is solid food / a drink that restores health (the `food` foodType). upstream:
/// `ItemUsageValue::IsHpFoodOrDrink`.
#[must_use]
pub fn is_hp_food_or_drink(proto: &BotItemPrototype) -> bool {
    is_food_or_drink_in_category(proto, FOOD_CATEGORY)
}

/// Whether `proto` is a drink that restores mana (the `drink` foodType). upstream:
/// `ItemUsageValue::IsManaFoodOrDrink`.
#[must_use]
pub fn is_mana_food_or_drink(proto: &BotItemPrototype) -> bool {
    is_food_or_drink_in_category(proto, DRINK_CATEGORY)
}

/// Whether `proto` is a potion/flask whose any contained spell has the given `effect` — the shared
/// core of [`is_healing_potion`] and [`is_mana_potion`]. `spell` resolves a proto spell id to its
/// entry info (in-process: [`itempool::lookup_spell_entry`]); a `0`/unknown spell id is skipped, as
/// `LookupSpellInfo` returning null is upstream. upstream: the body of `IsHealingPotion` /
/// `IsManaPotion`.
fn is_potion_with_effect(
    proto: &BotItemPrototype,
    effect: u32,
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo>,
) -> bool {
    use crate::itempool::equip_filter::item_class;
    if proto.class_id != item_class::CONSUMABLE {
        return false;
    }
    if !matches!(
        proto.sub_class,
        consumable_sub::CONSUMABLE
            | consumable_sub::POTION
            | consumable_sub::FLASK
            | consumable_sub::CONSUMABLE_OTHER
    ) {
        return false;
    }
    proto.spells.iter().any(|sref| {
        let Ok(spell_id) = u32::try_from(sref.spell_id) else {
            return false;
        };
        if spell_id == 0 {
            return false;
        }
        spell(spell_id).is_some_and(|info| info.effect.contains(&effect))
    })
}

/// Whether `proto` is a healing potion (a potion/flask with a direct-heal spell). `spell` resolves a
/// proto spell id to its entry info. upstream: `ItemUsageValue::IsHealingPotion`.
#[must_use]
pub fn is_healing_potion(
    proto: &BotItemPrototype,
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo>,
) -> bool {
    is_potion_with_effect(proto, spell_effect::HEAL, spell)
}

/// Whether `proto` is a mana potion (a potion/flask with a power-restore spell). `spell` resolves a
/// proto spell id to its entry info. upstream: `ItemUsageValue::IsManaPotion`.
#[must_use]
pub fn is_mana_potion(
    proto: &BotItemPrototype,
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo>,
) -> bool {
    is_potion_with_effect(proto, spell_effect::ENERGIZE, spell)
}

/// Whether `proto` is a bandage (first-aid consumable). upstream: `ItemUsageValue::IsBandage`.
#[must_use]
pub fn is_bandage(proto: &BotItemPrototype) -> bool {
    use crate::itempool::equip_filter::item_class;
    proto.class_id == item_class::CONSUMABLE && proto.sub_class == consumable_sub::BANDAGE
}

// ── Skill tools (ItemUsageValue's SKILL-arm tool predicate) ─────────────────

/// `SkillLine` ids for the professions the SKILL arm recognises.
mod skill {
    pub const FIRST_AID: u32 = 129;
    pub const BLACKSMITHING: u32 = 164;
    pub const LEATHERWORKING: u32 = 165;
    pub const ALCHEMY: u32 = 171;
    pub const HERBALISM: u32 = 182;
    pub const COOKING: u32 = 185;
    pub const MINING: u32 = 186;
    pub const TAILORING: u32 = 197;
    pub const ENGINEERING: u32 = 202;
    pub const ENCHANTING: u32 = 333;
    pub const FISHING: u32 = 356;
    pub const SKINNING: u32 = 393;
}

/// Whether `item_id` is a profession *tool* the bot needs because it has the matching skill — the
/// mining pick, blacksmith hammer, enchanting rods, skinning knife, cooking starters, fishing pole,
/// etc. A bot keeps exactly one of its profession's tools. `has_skill` answers whether the bot has a
/// given `SkillLine` (in-process: the `bot_has_skill` seam). Tool ids that map to no skill the bot
/// has, and any other item, return `false`. upstream: `ItemUsageValue::IsItemNeededForSkill`.
#[must_use]
pub fn is_item_needed_for_skill(item_id: u32, has_skill: impl Fn(u32) -> bool) -> bool {
    match item_id {
        2901 => has_skill(skill::MINING), // Mining Pick
        5956 => has_skill(skill::BLACKSMITHING) || has_skill(skill::ENGINEERING), // Blacksmith Hammer
        6219 => has_skill(skill::ENGINEERING), // Arclight Spanner
        // Enchanting rods (copper / silver / golden / truesilver / arcanite).
        6218 | 6339 | 11130 | 11145 | 16207 => has_skill(skill::ENCHANTING),
        7005 => has_skill(skill::SKINNING), // Skinning Knife
        4470 | 4471 => has_skill(skill::COOKING), // Simple Wood / Flint and Tinder
        6256 => has_skill(skill::FISHING),  // Fishing Rod
        _ => false,
    }
}

/// `item_template.subclass` values for the recipe class (`enum ItemSubclassRecipe`).
mod recipe_sub {
    pub const LEATHERWORKING_PATTERN: u32 = 1;
    pub const TAILORING_PATTERN: u32 = 2;
    pub const ENGINEERING_SCHEMATIC: u32 = 3;
    pub const BLACKSMITHING: u32 = 4;
    pub const COOKING_RECIPE: u32 = 5;
    pub const ALCHEMY_RECIPE: u32 = 6;
    pub const FIRST_AID_MANUAL: u32 = 7;
    pub const ENCHANTING_FORMULA: u32 = 8;
    pub const FISHING_MANUAL: u32 = 9;
}

/// `SPELL_EFFECT_LEARN_SPELL` — a recipe's learn wrapper carries the taught (crafted) spell in its
/// `EffectTriggerSpell`.
const SPELL_EFFECT_LEARN_SPELL: u32 = 36;

/// The craft/gather skills the trade-goods branch of [`is_item_useful_for_skill`] scans, in upstream
/// order. (`JEWELCRAFTING` is TBC+ and absent in vanilla.)
const CRAFT_SKILLS: [u32; 12] = [
    skill::TAILORING,
    skill::LEATHERWORKING,
    skill::ENGINEERING,
    skill::BLACKSMITHING,
    skill::ALCHEMY,
    skill::ENCHANTING,
    skill::FISHING,
    skill::FIRST_AID,
    skill::COOKING,
    skill::MINING,
    skill::SKINNING,
    skill::HERBALISM,
];

/// Whether an item is for the bot's near future, to keep in the bank: gear of an uncommon or
/// better quality, not bind-on-pickup, that the bot can't use yet but will within 10 levels; or a
/// material one of its professions consumes that it has no use for right now. upstream:
/// `ItemUsageValue::IsItemUsefulForFutureEquip` / `IsItemUsefulForFutureCraft`.
pub(crate) fn is_for_the_bank(
    proto: &BotItemPrototype,
    class_id: u8,
    race_id: u8,
    level: u8,
    can_use_now: bool,
    needed_for_craft: bool,
    has_skill: impl Fn(u32) -> bool,
) -> bool {
    use crate::itempool::equip_filter::item_class;
    use crate::itempool::rarity::quality;
    /// `BIND_WHEN_PICKED_UP`.
    const BIND_ON_PICKUP: u32 = 1;
    let level = u32::from(level);
    let class_bit = 1_i32 << (i32::from(class_id).max(1) - 1);
    let race_bit = 1_i32 << (i32::from(race_id).max(1) - 1);
    let future_equip = proto.inventory_type != 0
        && proto.quality >= quality::UNCOMMON
        && proto.bonding != BIND_ON_PICKUP
        && proto.required_level > level
        && proto.required_level <= level + 10
        && !can_use_now
        && proto.allowable_class & class_bit != 0
        && proto.allowable_race & race_bit != 0;
    if future_equip {
        return true;
    }
    matches!(
        proto.class_id,
        item_class::TRADE_GOODS | item_class::MISC | item_class::REAGENT
    ) && proto.quality >= quality::NORMAL
        && !needed_for_craft
        && CRAFT_SKILLS
            .iter()
            .any(|&skill| has_skill(skill) && itempool::is_item_used_by_skill(proto.item_id, skill))
}

/// Resolve the spell a recipe item teaches (the crafted recipe). Recipes commonly store the taught
/// spell directly in proto spell slot 2; otherwise the first slot whose spell is a `LEARN_SPELL`
/// wrapper supplies it through its trigger spell. `spell` resolves a proto spell id to its entry
/// info; a `0` result means no recipe spell (and, faithfully, a spell id the lookup cannot resolve
/// aborts the search at `0`). upstream: `ItemUsageValue::GetRecipeSpell` (the `MANGOSBOT_ZERO` path;
/// the generic-learn slot-1 shortcut is a TBC+ branch, omitted).
#[must_use]
pub fn get_recipe_spell(
    proto: &BotItemPrototype,
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo>,
) -> u32 {
    if let Some(slot2) = proto
        .spells
        .get(2)
        .and_then(|s| u32::try_from(s.spell_id).ok())
        && slot2 != 0
    {
        return slot2;
    }
    for sref in proto.spells.iter().take(4) {
        let Ok(spell_id) = u32::try_from(sref.spell_id) else {
            continue;
        };
        if spell_id == 0 {
            continue;
        }
        let Some(info) = spell(spell_id) else {
            // upstream returns 0 the moment a referenced spell cannot be looked up.
            return 0;
        };
        for (&effect, &trigger) in info.effect.iter().zip(&info.effect_trigger_spell) {
            if effect == SPELL_EFFECT_LEARN_SPELL && trigger != 0 {
                return trigger;
            }
        }
    }
    0
}

/// Whether `proto` is a crafting/gathering material or a learnable recipe useful to one of the bot's
/// professions — the master-path SKILL check. Trade-goods/misc/reagent items are useful when the bot
/// has a skill that consumes them (`is_used_by_skill`, in-process the reagent-by-skill map); a recipe
/// is useful when the bot can use the profession *and does not already know it* (`has_spell` over
/// [`get_recipe_spell`]). `has_skill` / `has_spell` are the bot reads (→ `bot_has_skill` /
/// `bot_has_spell` seams). upstream: `ItemUsageValue::IsItemUsefulForSkill`.
#[must_use]
pub fn is_item_useful_for_skill(
    proto: &BotItemPrototype,
    has_skill: impl Fn(u32) -> bool,
    is_used_by_skill: impl Fn(u32, u32) -> bool,
    has_spell: impl Fn(u32) -> bool,
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo>,
) -> bool {
    use crate::itempool::equip_filter::item_class;
    match proto.class_id {
        item_class::TRADE_GOODS | item_class::MISC | item_class::REAGENT => CRAFT_SKILLS
            .iter()
            .any(|&s| has_skill(s) && is_used_by_skill(proto.item_id, s)),
        item_class::RECIPE => {
            // Already known → not useful.
            if has_spell(get_recipe_spell(proto, spell)) {
                return false;
            }
            match proto.sub_class {
                recipe_sub::LEATHERWORKING_PATTERN => has_skill(skill::LEATHERWORKING),
                recipe_sub::TAILORING_PATTERN => has_skill(skill::TAILORING),
                recipe_sub::ENGINEERING_SCHEMATIC => has_skill(skill::ENGINEERING),
                recipe_sub::BLACKSMITHING => has_skill(skill::BLACKSMITHING),
                recipe_sub::COOKING_RECIPE => has_skill(skill::COOKING),
                recipe_sub::ALCHEMY_RECIPE => has_skill(skill::ALCHEMY),
                recipe_sub::FIRST_AID_MANUAL => has_skill(skill::FIRST_AID),
                recipe_sub::ENCHANTING_FORMULA => has_skill(skill::ENCHANTING),
                recipe_sub::FISHING_MANUAL => has_skill(skill::FISHING),
                // ITEM_SUBCLASS_BOOK and any unknown subclass are not learnable here.
                _ => false,
            }
        }
        _ => false,
    }
}

/// Live entry point for [`is_item_useful_for_skill`]: classify whether `item_id` is useful to one of
/// the bot's professions, reading the bot's skills/spells off `ctx` and the reagent-by-skill map +
/// spell data from [`crate::itempool`]. Returns `false` for an unknown item. upstream:
/// `ItemUsageValue::IsItemUsefulForSkill` (the in-context call site).
#[must_use]
pub fn query_item_useful_for_skill<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    item_id: u32,
) -> bool {
    let Some(proto) = itempool::prototype(item_id) else {
        return false;
    };
    is_item_useful_for_skill(
        &proto,
        |skill| ctx.interface.bot_has_skill(skill),
        itempool::is_item_used_by_skill,
        |spell| ctx.interface.bot_has_spell(spell),
        itempool::lookup_spell_entry,
    )
}

// ── Crafting (CraftValues) — the non-master SKILL arm's "useful craft" check ─
//
// The bot's crafting decisions: which of its known spells create items, whether it has the reagents,
// and whether a craft is worth doing (skill-up or a needed result). These back the non-master path of
// Calculate's SKILL arm via [`is_item_needed_for_usefull_craft`]. Pure over the bot's spell list, the
// spell-entry lookup, the bot's item counts/skills, and — for the result-need test — the item-usage
// classifier itself (supplied as a closure, since it is `calculate`). upstream: `CraftValues.cpp`.

/// `SPELL_EFFECT_CREATE_ITEM` — the effect that crafts an item.
const SPELL_EFFECT_CREATE_ITEM: u32 = 24;

/// Server skill-up chances (0–100) by recipe difficulty colour (`SkillChance.*`). Supplied by the
/// caller from the world config; defaults match `CMaNGOS` (grey gives no skill-up).
#[derive(Debug, Clone, Copy)]
pub struct SkillChances {
    /// `SkillChance.Orange`.
    pub orange: u32,
    /// `SkillChance.Yellow`.
    pub yellow: u32,
    /// `SkillChance.Green`.
    pub green: u32,
    /// `SkillChance.Grey` (normally 0).
    pub grey: u32,
}

impl Default for SkillChances {
    fn default() -> Self {
        Self {
            orange: 100,
            yellow: 75,
            green: 25,
            grey: 0,
        }
    }
}

/// The skill-up chance (×10, as upstream) for a craft at `skill_value` against a recipe's
/// `(gray, green, yellow)` difficulty boundaries. upstream: `CraftValues.cpp::SkillGainChance`.
fn skill_gain_chance(skill_value: u32, gray: u32, green: u32, yellow: u32, c: SkillChances) -> u32 {
    let pct = if skill_value >= gray {
        c.grey
    } else if skill_value >= green {
        c.green
    } else if skill_value >= yellow {
        c.yellow
    } else {
        c.orange
    };
    pct * 10
}

/// Whether crafting a recipe still trains its skill — its skill is below max and the recipe is not
/// yet grey. `skill` is the recipe's `(yellow, gray)` boundaries (from `Dbc::craft_skill_for_spell`,
/// `None` if the spell trains no skill); `skill_value`/`skill_max` are the bot's current/max for that
/// skill. upstream: `ShouldCraftSpellValue::SpellGivesSkillUp`.
#[must_use]
pub fn spell_gives_skill_up(
    skill: Option<(u32, u32)>,
    skill_value: u32,
    skill_max: u32,
    chances: SkillChances,
) -> bool {
    let Some((yellow, gray)) = skill else {
        return false;
    };
    if skill_max <= skill_value {
        return false;
    }
    skill_gain_chance(skill_value, gray, gray.midpoint(yellow), yellow, chances) > 0
}

/// Filter `spell_ids` (the bot's known spells) to those that craft an item — `Effect[0]` is
/// `CREATE_ITEM` and at least one effect produces an item. `spell` resolves a spell id to its entry.
/// upstream: `CraftSpellsValue::Calculate` (a `CREATE_ITEM` spell is never passive, so the passive
/// filter is subsumed by the effect gate).
#[must_use]
pub fn bot_craft_spells(
    spell_ids: &[u32],
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo>,
) -> Vec<u32> {
    spell_ids
        .iter()
        .copied()
        .filter(|&id| {
            spell(id).is_some_and(|info| {
                info.effect.first() == Some(&SPELL_EFFECT_CREATE_ITEM)
                    && info.effect_item_type.iter().any(|&t| t != 0)
            })
        })
        .collect()
}

/// Craft-priority rank for one of a bot's craftable spells, biasing town crafters toward products
/// that feed OTHER professions. A spell whose created item is a trade good or reagent (bolts of
/// cloth, tanned leather, metal bars, sharpening stones, …) ranks `0` (crafted first); everything
/// else — finished gear/consumables for the bot itself — ranks `1`. `product_class_of` returns the
/// item class of an item id (`0` if unknown). Living-world deviation: bias crafting toward the shared
/// economy so a town's crafters mostly produce the intermediate mats the AH and other crafters want.
#[must_use]
pub fn craft_economy_rank(info: &BotSpellEntryInfo, product_class_of: impl Fn(u32) -> u32) -> u8 {
    use crate::itempool::equip_filter::item_class;
    let feeds_other_professions = info
        .effect_item_type
        .into_iter()
        .find(|&item| item != 0)
        .map(product_class_of)
        .is_some_and(|class| matches!(class, item_class::TRADE_GOODS | item_class::REAGENT));
    // `false` (0) sorts before `true` (1), so trade-good/reagent producers craft first.
    u8::from(!feeds_other_professions)
}

/// How many times the bot can cast craft spell `info` with the reagents it holds — the minimum of
/// `held / required` across the spell's reagents, or `0` if any reagent is short. `item_count` gives
/// the bot's held count of an item id; `cheat_item` (the `BotCheatMask::item` cheat) makes reagents
/// free. upstream: `HasReagentsForValue::Calculate`.
#[must_use]
pub fn has_reagents_for(
    info: &BotSpellEntryInfo,
    cheat_item: bool,
    item_count: impl Fn(u32) -> u32,
) -> u32 {
    if cheat_item {
        return 1;
    }
    let mut craft_count = 9999;
    for (&reagent, &required) in info.reagent.iter().zip(&info.reagent_count) {
        if required == 0 || reagent == 0 {
            continue;
        }
        let held = item_count(reagent);
        if held < required {
            return 0;
        }
        craft_count = craft_count.min(held / required);
    }
    craft_count
}

/// Whether the bot should craft `info` now: it either trains a skill (`gives_skill_up`) or produces
/// an item the bot wants. `item_usage_of` classifies a crafted item id (it is `calculate`);
/// `cheat_item` is the `BotCheatMask::item` cheat. upstream: `ShouldCraftSpellValue::Calculate`
/// (the `MANGOSBOT_TWO` `CREATE_ITEM_2` shortcut is later-expansion only and omitted).
#[must_use]
pub fn should_craft_spell(
    gives_skill_up: bool,
    info: &BotSpellEntryInfo,
    cheat_item: bool,
    item_usage_of: impl Fn(u32) -> ItemUsage,
) -> bool {
    if gives_skill_up {
        return true;
    }
    for &item_type in &info.effect_item_type {
        if item_type == 0 {
            continue;
        }
        let need = match item_usage_of(item_type) {
            ItemUsage::Equip
            | ItemUsage::BadEquip
            | ItemUsage::Quest
            | ItemUsage::Use
            | ItemUsage::ForceNeed => true,
            ItemUsage::Skill
            | ItemUsage::Ammo
            | ItemUsage::Disenchant
            | ItemUsage::Ah
            | ItemUsage::BrokenAh
            | ItemUsage::Vendor
            | ItemUsage::ForceGreed => !cheat_item,
            ItemUsage::None
            | ItemUsage::Keep
            | ItemUsage::Bank
            | ItemUsage::BrokenEquip
            | ItemUsage::GuildTask => false,
        };
        if need {
            return true;
        }
    }
    false
}

/// Whether `item_id` is a reagent for a craft the bot should actually do — the non-master SKILL-arm
/// check. For each of the bot's `craft_spells`, the item must be one of its reagents; when
/// `check_all_reagents` is set the bot must also already hold the *other* reagents (so the craft is
/// imminent); and the craft must be worthwhile (`should_craft`, keyed by spell id). `spell` resolves
/// a spell entry; `item_count` gives held counts. upstream:
/// `ItemUsageValue::IsItemNeededForUsefullCraft`.
#[must_use]
pub fn is_item_needed_for_usefull_craft(
    item_id: u32,
    craft_spells: &[u32],
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo>,
    item_count: impl Fn(u32) -> u32,
    check_all_reagents: bool,
    should_craft: impl Fn(u32) -> bool,
) -> bool {
    for &spell_id in craft_spells {
        let Some(info) = spell(spell_id) else {
            continue;
        };
        let mut is_reagent_for = false;
        let mut has_other_reagents = true;
        for (&reagent, &required) in info.reagent.iter().zip(&info.reagent_count) {
            if required == 0 || reagent == 0 {
                continue;
            }
            if reagent == item_id {
                is_reagent_for = true;
            } else if check_all_reagents && item_count(reagent) < required {
                has_other_reagents = false;
            }
        }
        if !is_reagent_for || !has_other_reagents {
            continue;
        }
        if should_craft(spell_id) {
            return true;
        }
    }
    false
}

// ── Quest (ItemUsageValue's QUEST arm) ──────────────────────────────────────

/// The base item a quest's required item is *created from*, so collecting the base also satisfies the
/// objective. A tiny hard-coded table upstream (only one entry); `0` when there is no such mapping.
/// upstream: `ItemUsageValue::ItemCreatedFrom`.
fn item_created_from(want_item_id: u32) -> u32 {
    match want_item_id {
        38631 => 38607, // Runebladed Sword ← Battle-worn Sword
        _ => 0,
    }
}

/// Whether `item_id` is still needed for one of the bot's incomplete quests. `req_items` are the
/// `(required item, required count)` objectives of those quests (from
/// [`World::bot_incomplete_quest_req_items`]); `item_count` gives the bot's held count of an item.
/// With `ignore_inventory` set, an item counts as needed even when the bot already holds enough — the
/// "would a full stack still leave enough?" test Calculate uses to decide whether a quest item is
/// safe to sell. upstream: `ItemUsageValue::IsNeededForQuest`.
#[must_use]
pub fn is_needed_for_quest(
    item_id: u32,
    req_items: &[(u32, u32)],
    item_count: impl Fn(u32) -> u32,
    ignore_inventory: bool,
) -> bool {
    if item_id == 0 {
        return false;
    }
    for &(req_id, req_count) in req_items {
        if req_count == 0 {
            continue;
        }
        if req_id != item_id && item_created_from(req_id) != item_id {
            continue;
        }
        if !ignore_inventory && item_count(item_id) >= req_count {
            continue;
        }
        return true;
    }
    false
}

/// Live entry point for [`is_needed_for_quest`]: read the bot's incomplete-quest objectives and bag
/// counts off `ctx`. upstream: the `IsNeededForQuest(bot, itemId)` call sites in `Calculate`.
#[must_use]
pub fn query_item_needed_for_quest<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    item_id: u32,
    ignore_inventory: bool,
) -> bool {
    let req_items = ctx.interface.bot_incomplete_quest_req_items();
    is_needed_for_quest(
        item_id,
        &req_items,
        |id| {
            ctx.interface
                .item_count_in_bags(playerbot_world::ItemId(id))
        },
        ignore_inventory,
    )
}

// ── Disenchant (ItemUsageValue's DISENCHANT arm) ────────────────────────────

/// Whether an enchanter bot should disenchant `proto` rather than sell it — uncommon-or-better,
/// non-BoP, disenchantable armor/weapon, when the bot has Enchanting. A random bot that already holds
/// the item only disenchants it when it has the trade-skill budget to replace it
/// (`free_money_tradeskill > buy_price`); a freshly-looted item it does not yet hold (`!has_item`) is
/// always disenchanted. Returns `Some(Disenchant)` or `None` to fall through. `free_money_tradeskill`
/// is the bot's `NeedMoneyFor::tradeskill` budget (the `BudgetValues` port). upstream: the DISENCHANT
/// block of `ItemUsageValue::Calculate` (the `MANGOSBOT_ZERO` path — the `RequiredDisenchantSkill`
/// gate is a 2.0+ addition, absent in vanilla).
#[must_use]
pub fn classify_disenchant(
    proto: &BotItemPrototype,
    has_enchanting: bool,
    has_item: bool,
    is_random_bot: bool,
    free_money_tradeskill: u32,
) -> Option<ItemUsage> {
    use crate::itempool::equip_filter::item_class;
    use crate::itempool::rarity::quality;

    let is_gear = proto.class_id == item_class::ARMOR || proto.class_id == item_class::WEAPON;
    if !is_gear
        || proto.bonding == BIND_ON_PICKUP
        || !has_enchanting
        || proto.quality < quality::UNCOMMON
        || proto.disenchant_id == 0
    {
        return None;
    }
    let buy_price = u32::try_from(proto.buy_price).unwrap_or(0);
    if !has_item || !is_random_bot || free_money_tradeskill > buy_price {
        return Some(ItemUsage::Disenchant);
    }
    None
}

// ── Stacks & reagent USE (ItemUsageValue's stack helpers + reagent arm) ──────

/// How many full stacks of an item the bot holds — its bag count divided by the item's max stack
/// size (a fractional count, so a half-full stack reads `0.5`). upstream:
/// `ItemUsageValue::CurrentStacks`.
#[must_use]
pub fn current_stacks(count: u32, max_stack: u32) -> f32 {
    num::f32_from_u32(count) / num::f32_from_u32(max_stack.max(1))
}

/// How many of the bot's known spells consume `item_id` as a reagent — the gate for the reagent USE
/// arm. `spell` resolves a spell id to its entry. upstream: `ItemUsageValue::SpellsUsingItem` (a
/// reagent-consuming spell is never passive, so the passive filter is moot here).
#[must_use]
pub fn spells_using_item(
    item_id: u32,
    spell_ids: &[u32],
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo>,
) -> usize {
    if item_id == 0 {
        return 0;
    }
    spell_ids
        .iter()
        .filter(|&&id| spell(id).is_some_and(|info| info.reagent.contains(&item_id)))
        .count()
}

/// Classify a reagent the bot's spells consume: buy more ([`ItemUsage::Use`]) below one stack, keep
/// what it has below two, otherwise fall through. `count`/`max_stack` are the bot's held count and the
/// item's stack size; `spell_ids` are the bot's known spells. Returns `None` when the item is not a
/// consumed reagent. upstream: the reagent USE block of `ItemUsageValue::Calculate`.
#[must_use]
pub fn classify_reagent_use(
    proto: &BotItemPrototype,
    spell_ids: &[u32],
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo>,
    count: u32,
    max_stack: u32,
) -> Option<ItemUsage> {
    use crate::itempool::equip_filter::item_class;
    if proto.class_id != item_class::REAGENT
        || spells_using_item(proto.item_id, spell_ids, spell) == 0
    {
        return None;
    }
    let stacks = current_stacks(count, max_stack);
    if stacks < 1.0 {
        Some(ItemUsage::Use)
    } else if stacks < 2.0 {
        Some(ItemUsage::Keep)
    } else {
        None
    }
}

/// Live entry point for [`classify_reagent_use`]: read the bot's spells and the item's held/max stack
/// off `ctx`. upstream: the reagent USE block call site in `Calculate`.
#[must_use]
pub fn query_reagent_use<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    item_id: u32,
) -> Option<ItemUsage> {
    let proto = itempool::prototype(item_id)?;
    let spells = ctx.interface.get_bot_spells();
    let count = ctx
        .interface
        .item_count_in_bags(playerbot_world::ItemId(item_id));
    let max_stack = ctx
        .interface
        .item_max_stack_size(playerbot_world::ItemId(item_id));
    classify_reagent_use(
        &proto,
        &spells,
        itempool::lookup_spell_entry,
        count,
        max_stack,
    )
}

// ── CanUseItem (Player::CanUseItem) ─────────────────────────────────────────

/// `SKILL_UNARMED` — the weapon skill everyone trains; the fallback proficiency for any weapon
/// subclass without a dedicated line (fist weapons included, in 1.12).
const SKILL_UNARMED: u32 = 162;

/// The weapon skill line an `(item_class, item_subclass)` weapon needs trained. upstream:
/// `combat::weapon_skill_id` / `Player::GetSkillByProto`.
fn weapon_skill_id(item_class: u32, item_subclass: u32) -> u32 {
    if item_class != 2 {
        return SKILL_UNARMED;
    }
    match item_subclass {
        0 => 44,   // one-handed axe
        1 => 172,  // two-handed axe
        2 => 45,   // bow
        3 => 46,   // gun
        4 => 54,   // one-handed mace
        5 => 160,  // two-handed mace
        6 => 229,  // polearm
        7 => 43,   // one-handed sword
        8 => 55,   // two-handed sword
        10 => 136, // staff
        15 => 173, // dagger
        16 => 176, // thrown
        17 => 253, // spear
        18 => 226, // crossbow
        19 => 228, // wand
        _ => SKILL_UNARMED,
    }
}

/// The proficiency skill an item implicitly requires to be *trained at all* (independent of its
/// explicit `RequiredSkill`): the weapon line for weapons, the armor line for cloth/leather/mail/
/// plate/shield. `None` for items with no proficiency gate (consumables, misc armor, …). upstream:
/// the `required_skill` map in `inventory::usable_by`.
fn required_proficiency_skill(item_class: u32, item_subclass: u32) -> Option<u32> {
    match (item_class, item_subclass) {
        (2, _) => Some(weapon_skill_id(item_class, item_subclass)),
        (4, 1) => Some(415), // cloth
        (4, 2) => Some(414), // leather
        (4, 3) => Some(413), // mail
        (4, 4) => Some(293), // plate
        (4, 6) => Some(433), // shield
        _ => None,
    }
}

/// Whether the bot may use/wear `proto` at all — its class/race allowance, explicit
/// `RequiredSkill`/rank, `RequiredSpell`, `RequiredLevel`, and the implicit weapon/armor proficiency
/// line. The faithful port of `Player::CanUseItem(ItemPrototype)`, pure over the bot's identity and
/// trained skills/spells: `class_id`/`race_id`/`level` are the bot's, `has_skill`/`skill_value` query
/// a `SkillLine`, `has_spell` a known spell. upstream: `Player::CanUseItem` / `inventory::usable_by`.
#[must_use]
pub fn bot_can_use_item(
    proto: &BotItemPrototype,
    class_id: u8,
    race_id: u8,
    level: u8,
    has_skill: impl Fn(u32) -> bool,
    skill_value: impl Fn(u32) -> u32,
    has_spell: impl Fn(u32) -> bool,
) -> bool {
    let class_bit = 1_i32 << (i32::from(class_id) - 1);
    let race_bit = 1_i32 << (i32::from(race_id) - 1);
    if proto.allowable_class & class_bit == 0 || proto.allowable_race & race_bit == 0 {
        return false;
    }
    if proto.required_skill != 0
        && (!has_skill(proto.required_skill)
            || skill_value(proto.required_skill) < proto.required_skill_rank)
    {
        return false;
    }
    if proto.required_spell != 0 && !has_spell(proto.required_spell) {
        return false;
    }
    if proto.required_level > u32::from(level) {
        return false;
    }
    if let Some(skill) = required_proficiency_skill(proto.class_id, proto.sub_class)
        && !has_skill(skill)
    {
        return false;
    }
    true
}

/// Live entry point for [`bot_can_use_item`]: read the bot's class/race/level and trained
/// skills/spells off `ctx`. Returns `false` for an unknown item. upstream: the `bot->CanUseItem`
/// call sites in `Calculate` / `QueryItemUsageForEquip`.
#[must_use]
pub fn query_can_use_item<W: World + 'static>(ctx: &TickContext<'_, W>, item_id: u32) -> bool {
    let Some(proto) = itempool::prototype(item_id) else {
        return false;
    };
    bot_can_use_item(
        &proto,
        ctx.self_class_id(),
        ctx.self_race_id(),
        ctx.self_level(),
        |skill| ctx.interface.bot_has_skill(skill),
        |skill| ctx.interface.bot_get_skill_value(skill),
        |spell| ctx.interface.bot_has_spell(spell),
    )
}

// ── Consumable USE assembly (ItemUsageValue's USE arm) ──────────────────────

/// `POWER_MANA` — the power type a mana-using class has (`HasMana`).
const POWER_MANA: u8 = 0;

/// Which kind of consumable an item is, used to pick the comparison pool for [`better_stacks`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FoodType {
    Food,
    Drink,
    HealingPotion,
    ManaPotion,
    Bandage,
}

/// Whether `proto` is of the given [`FoodType`] (the predicate the matching `inventory items` pool
/// would apply). `spell` resolves a proto spell for the potion checks.
fn matches_food_type(
    proto: &BotItemPrototype,
    food_type: FoodType,
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo>,
) -> bool {
    match food_type {
        FoodType::Food => is_hp_food_or_drink(proto),
        FoodType::Drink => is_mana_food_or_drink(proto),
        FoodType::HealingPotion => is_healing_potion(proto, spell),
        FoodType::ManaPotion => is_mana_potion(proto, spell),
        FoodType::Bandage => is_bandage(proto),
    }
}

/// How many stacks of *better* same-type consumables the bot already holds — same class/subclass, at
/// least the same item level, a different item id, of the same [`FoodType`]. Each matching bag entry
/// contributes the whole-item stack count (mirroring upstream's per-instance `CurrentStacks`).
/// upstream: `ItemUsageValue::BetterStacks`.
#[must_use]
pub fn better_stacks(
    proto: &BotItemPrototype,
    inventory: &[playerbot_world::BotInventoryItem],
    is_same_type: impl Fn(&BotItemPrototype) -> bool,
    proto_lookup: impl Fn(u32) -> Option<BotItemPrototype>,
    item_count: impl Fn(u32) -> u32,
    max_stack: impl Fn(u32) -> u32,
) -> f32 {
    let mut stacks = 0.0;
    for item in inventory {
        let Some(other) = proto_lookup(item.item_id) else {
            continue;
        };
        if !is_same_type(&other)
            || other.class_id != proto.class_id
            || other.sub_class != proto.sub_class
            || other.item_level < proto.item_level
            || other.item_id == proto.item_id
        {
            continue;
        }
        stacks += current_stacks(item_count(other.item_id), max_stack(other.item_id));
    }
    stacks
}

/// Classify a consumable the bot should carry: [`ItemUsage::Use`] to top up to one stack of an
/// appropriate, usable food/drink/potion/bandage, [`ItemUsage::Keep`] below two stacks, else fall
/// through. "Appropriate" means level-suitable and relevant to the bot — food/heal-potions for all,
/// bandages only for non-healers, mana food/potions only for mana users. upstream: the consumable USE
/// block of `ItemUsageValue::Calculate` (`cheat_item` is the `BotCheatMask::item` gate on the block).
#[must_use]
#[expect(clippy::too_many_arguments)] // a faithful 1:1 of Calculate's consumable block inputs
pub fn classify_consumable_use(
    proto: &BotItemPrototype,
    bot_class: u8,
    bot_level: u8,
    has_mana: bool,
    can_use: bool,
    cheat_item: bool,
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo> + Copy,
    inventory: &[playerbot_world::BotInventoryItem],
    proto_lookup: impl Fn(u32) -> Option<BotItemPrototype>,
    item_count: impl Fn(u32) -> u32,
    max_stack: impl Fn(u32) -> u32,
) -> Option<ItemUsage> {
    use crate::itempool::equip_filter::{class, item_class};
    if proto.class_id != item_class::CONSUMABLE || cheat_item {
        return None;
    }

    let is_food = is_hp_food_or_drink(proto);
    let is_drink = is_mana_food_or_drink(proto);
    let is_heal = is_healing_potion(proto, spell);
    let is_mana_pot = is_mana_potion(proto, spell);
    let is_band = is_bandage(proto);

    let food_type = if is_food {
        FoodType::Food
    } else if is_drink {
        FoodType::Drink
    } else if is_heal {
        FoodType::HealingPotion
    } else if is_mana_pot {
        FoodType::ManaPotion
    } else if is_band {
        FoodType::Bandage
    } else {
        return None;
    };

    let has_healing_spells = matches!(
        bot_class,
        class::PALADIN | class::PRIEST | class::DRUID | class::SHAMAN
    );
    let level = u32::from(bot_level);
    // Item-level 1 consumables are mostly level-independent.
    let appropriate_level =
        proto.required_level <= level && (proto.item_level == 1 || proto.item_level >= level);
    let appropriate = appropriate_level
        && (is_food
            || is_heal
            || (is_band && !has_healing_spells)
            || (has_mana && (is_drink || is_mana_pot)));

    if !appropriate || !can_use {
        return None;
    }

    let better = better_stacks(
        proto,
        inventory,
        |other| matches_food_type(other, food_type, spell),
        &proto_lookup,
        &item_count,
        &max_stack,
    );
    if better < 1.0 {
        let total = better + current_stacks(item_count(proto.item_id), max_stack(proto.item_id));
        if total < 1.0 {
            return Some(ItemUsage::Use);
        } else if total < 2.0 {
            return Some(ItemUsage::Keep);
        }
    }
    None
}

/// Live entry point for [`classify_consumable_use`]: read the bot's class/level/power and inventory
/// off `ctx`. upstream: the consumable USE block call site in `Calculate`.
#[must_use]
pub fn query_consumable_use<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    item_id: u32,
) -> Option<ItemUsage> {
    let proto = itempool::prototype(item_id)?;
    let has_mana = ctx.self_power_type() == POWER_MANA;
    let can_use = query_can_use_item(ctx, item_id);
    let inventory = ctx.interface.bot_get_inventory();
    classify_consumable_use(
        &proto,
        ctx.self_class_id(),
        ctx.self_level(),
        has_mana,
        can_use,
        false, // BotCheatMask::item — random bots do not cheat on items
        itempool::lookup_spell_entry,
        &inventory,
        itempool::prototype,
        |id| {
            ctx.interface
                .item_count_in_bags(playerbot_world::ItemId(id))
        },
        |id| {
            ctx.interface
                .item_max_stack_size(playerbot_world::ItemId(id))
        },
    )
}

// ── Keep special cases (ItemUsageValue's KEEP arms) ─────────────────────────

/// Hearthstone — always kept.
const ITEM_HEARTHSTONE: u32 = 6948;
/// Scourgestone (later-expansion hearthstone analog) — always kept.
const ITEM_SCOURGESTONE: u32 = 40582;
/// Soul Shard — warlocks keep up to ten.
const ITEM_SOUL_SHARD: u32 = 6265;
/// The vanilla level cap, for the max-level class-consumable keep.
const MAX_EXPANSION_LEVEL: u32 = 60;

/// The early KEEP cases that short-circuit classification: the hearthstone, and a warlock's soul
/// shards while it holds ten stacks or fewer. `stacks` is the bot's current stack count of the item.
/// upstream: the hearthstone + soul-shard blocks near the top of `ItemUsageValue::Calculate`.
#[must_use]
pub fn classify_early_keep(item_id: u32, bot_class: u8, stacks: f32) -> Option<ItemUsage> {
    use crate::itempool::equip_filter::class;
    if item_id == ITEM_HEARTHSTONE || item_id == ITEM_SCOURGESTONE {
        return Some(ItemUsage::Keep);
    }
    if bot_class == class::WARLOCK && item_id == ITEM_SOUL_SHARD && stacks <= 10.0 {
        return Some(ItemUsage::Keep);
    }
    None
}

/// The late KEEP cases near the end of classification: epics a non-random bot is told to save
/// (`bots_save_epics`), and a max-level bot's own-class consumables (e.g. rogue poisons) within six
/// required levels (classified [`ItemUsage::Use`] upstream). The `allowable_class == class` test is a
/// faithful reproduction of upstream's raw comparison. upstream: the epic-keep + max-level-class-
/// consumable blocks of `ItemUsageValue::Calculate`.
#[must_use]
pub fn classify_late_keep(
    proto: &BotItemPrototype,
    bot_class: u8,
    bot_level: u8,
    is_random_bot: bool,
    bots_save_epics: bool,
) -> Option<ItemUsage> {
    use crate::itempool::equip_filter::item_class;
    use crate::itempool::rarity::quality;

    if proto.quality >= quality::EPIC && bots_save_epics && !is_random_bot {
        return Some(ItemUsage::Keep);
    }

    let level = u32::from(bot_level);
    if proto.class_id == item_class::CONSUMABLE
        && level == MAX_EXPANSION_LEVEL
        && proto.allowable_class == i32::from(bot_class)
        && proto.required_level + 6 >= level
    {
        return Some(ItemUsage::Use);
    }
    None
}

// ── Mount (ItemUsageValue's mount EQUIP arm / MountValue) ────────────────────

/// `SPELL_AURA_MOUNTED` — the aura that marks a spell as a mount.
const SPELL_AURA_MOUNTED: u32 = 78;
/// `SPELL_AURA_MOD_INCREASE_MOUNTED_SPEED` — the ground-mount speed aura.
const SPELL_AURA_MOD_INCREASE_MOUNTED_SPEED: u32 = 32;

/// The mount speed a spell grants — `can_fly` is always `0` on vanilla (no flying mounts). The
/// shapeshift travel forms are hard-coded; otherwise the spell must carry `AURA_MOUNTED` and the
/// speed is the `MOD_INCREASE_MOUNTED_SPEED` aura's base points. upstream:
/// `MountValue::GetSpeed(spellId, canFly)` (the `MANGOSBOT_ZERO` path).
#[must_use]
pub fn mount_speed(
    spell_id: u32,
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo>,
    can_fly: bool,
) -> u32 {
    if can_fly {
        return 0;
    }
    let Some(info) = spell(spell_id) else {
        return 0;
    };
    match spell_id {
        783 | 2645 => return 39, // travel form / ghost wolf
        26656 => return 99,      // Black Qiraji Battle Tank
        _ => {}
    }
    if !info.effect_apply_aura_name.contains(&SPELL_AURA_MOUNTED) {
        return 0;
    }
    for (aura, base) in info
        .effect_apply_aura_name
        .iter()
        .zip(&info.effect_base_points)
    {
        if *aura == SPELL_AURA_MOD_INCREASE_MOUNTED_SPEED {
            return u32::try_from(*base).unwrap_or(0);
        }
    }
    0
}

/// Whether `spell_id` is a mount spell (grants any mount speed). upstream:
/// `MountValue::IsMountSpell`.
#[must_use]
pub fn is_mount_spell(
    spell_id: u32,
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo> + Copy,
) -> bool {
    mount_speed(spell_id, spell, false) > 0 || mount_speed(spell_id, spell, true) > 0
}

/// The mount spell an item teaches, or `0` if it is not a mount item. upstream:
/// `MountValue::GetMountSpell`.
#[must_use]
pub fn get_mount_spell(
    proto: &BotItemPrototype,
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo> + Copy,
) -> u32 {
    for sref in &proto.spells {
        let Ok(spell_id) = u32::try_from(sref.spell_id) else {
            continue;
        };
        if spell_id != 0 && is_mount_spell(spell_id, spell) {
            return spell_id;
        }
    }
    0
}

/// The `(ground_speed, fly_speed)` of every mount the bot owns — its mount items in bags plus its
/// known mount spells. upstream: `MountListValue::Calculate`.
#[must_use]
pub fn bot_mount_list(
    spell_ids: &[u32],
    inventory: &[playerbot_world::BotInventoryItem],
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo> + Copy,
    proto_lookup: impl Fn(u32) -> Option<BotItemPrototype>,
) -> Vec<(u32, u32)> {
    let mut mounts = Vec::new();
    for item in inventory {
        if let Some(proto) = proto_lookup(item.item_id) {
            let mount_spell = get_mount_spell(&proto, spell);
            if mount_spell != 0 {
                mounts.push((
                    mount_speed(mount_spell, spell, false),
                    mount_speed(mount_spell, spell, true),
                ));
            }
        }
    }
    for &spell_id in spell_ids {
        if is_mount_spell(spell_id, spell) {
            mounts.push((
                mount_speed(spell_id, spell, false),
                mount_speed(spell_id, spell, true),
            ));
        }
    }
    mounts
}

/// Classify a mount item: [`ItemUsage::Equip`] when it is the bot's first mount or faster than any it
/// owns, [`ItemUsage::Keep`] when it only matches a mount it already has, else fall through (a better
/// mount is owned). `mount_list` is the bot's owned mounts' `(ground, fly)` speeds. upstream: the
/// mount block of `ItemUsageValue::Calculate`.
#[must_use]
pub fn classify_mount(
    item_mount_spell: u32,
    can_use: bool,
    spell: impl Fn(u32) -> Option<BotSpellEntryInfo> + Copy,
    mount_list: &[(u32, u32)],
) -> Option<ItemUsage> {
    if item_mount_spell == 0 || !can_use {
        return None;
    }
    let new_speed = [
        mount_speed(item_mount_spell, spell, false),
        mount_speed(item_mount_spell, spell, true),
    ];
    if new_speed[0] == 0 && new_speed[1] == 0 {
        return None;
    }
    if mount_list.is_empty() {
        return Some(ItemUsage::Equip);
    }
    let mut has_better = false;
    let mut has_same = false;
    for &(m_ground, m_fly) in mount_list {
        let current = [m_ground, m_fly];
        for (ns, cur) in new_speed.iter().zip(&current) {
            if *ns == 0 {
                continue;
            }
            if cur > ns {
                has_better = true;
            } else if cur == ns {
                has_same = true;
            }
        }
        if has_better {
            break;
        }
    }
    if has_better {
        return None;
    }
    Some(if has_same {
        ItemUsage::Keep
    } else {
        ItemUsage::Equip
    })
}

/// Live entry point for [`classify_mount`]: resolve the item's mount spell and the bot's owned mounts
/// off `ctx`. upstream: the mount block call site in `Calculate`.
#[must_use]
pub fn query_mount<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    item_id: u32,
) -> Option<ItemUsage> {
    let proto = itempool::prototype(item_id)?;
    let item_mount_spell = get_mount_spell(&proto, itempool::lookup_spell_entry);
    if item_mount_spell == 0 {
        return None;
    }
    let can_use = query_can_use_item(ctx, item_id);
    let spells = ctx.interface.get_bot_spells();
    let inventory = ctx.interface.bot_get_inventory();
    let mount_list = bot_mount_list(
        &spells,
        &inventory,
        itempool::lookup_spell_entry,
        itempool::prototype,
    );
    classify_mount(
        item_mount_spell,
        can_use,
        itempool::lookup_spell_entry,
        &mount_list,
    )
}

// ── Ammo (ItemUsageValue's AMMO arm) ────────────────────────────────────────

/// `item_template.subclass` values for ranged weapons and ammo.
mod ammo_sub {
    // weapon subclasses
    pub const WEAPON_BOW: u32 = 2;
    pub const WEAPON_GUN: u32 = 3;
    pub const WEAPON_THROWN: u32 = 16;
    pub const WEAPON_CROSSBOW: u32 = 18;
    // projectile subclasses
    pub const ARROW: u32 = 2;
    pub const BULLET: u32 = 3;
}

/// Whether `proto` is ammo — a projectile (arrow/bullet) or a thrown weapon. upstream: the AMMO
/// block's class/subclass guard.
fn is_ammo(proto: &BotItemPrototype) -> bool {
    use crate::itempool::equip_filter::item_class;
    proto.class_id == item_class::PROJECTILE
        || (proto.class_id == item_class::WEAPON && proto.sub_class == ammo_sub::WEAPON_THROWN)
}

/// Classify ammo for a hunter/rogue/warrior: equip a usable ammo type the bot lacks, top up to the
/// per-class reserve ([`ItemUsage::Ammo`] below the reserve, [`ItemUsage::Keep`] just above), else
/// fall through. `equipped_ranged_subclass` selects the required ammo type; `current_ammo_id` is the
/// loaded ammo; `better_ammo_stacks`/`own_stacks` come from [`better_stacks`]/[`current_stacks`].
/// upstream: the AMMO block of `ItemUsageValue::Calculate`.
#[must_use]
#[expect(clippy::too_many_arguments)] // a faithful 1:1 of Calculate's ammo block inputs
pub fn classify_ammo(
    proto: &BotItemPrototype,
    bot_class: u8,
    can_use: bool,
    equipped_ranged_subclass: u32,
    current_ammo_id: u32,
    has_in_inventory: bool,
    better_ammo_stacks: f32,
    own_stacks: f32,
    cheat_item: bool,
) -> Option<ItemUsage> {
    use crate::itempool::equip_filter::{class, item_class};
    if !is_ammo(proto) || !can_use {
        return None;
    }
    // Only ammo-using melee/ranged classes care, and a hunter only about projectiles (not thrown).
    let class_ok = (bot_class == class::HUNTER && proto.class_id != item_class::WEAPON)
        || bot_class == class::ROGUE
        || bot_class == class::WARRIOR;
    if !class_ok {
        return None;
    }

    // The ammo class/subclass the equipped ranged weapon consumes.
    let (ammo_class, sub_class) = match equipped_ranged_subclass {
        ammo_sub::WEAPON_GUN => (item_class::PROJECTILE, ammo_sub::BULLET),
        ammo_sub::WEAPON_BOW | ammo_sub::WEAPON_CROSSBOW => {
            (item_class::PROJECTILE, ammo_sub::ARROW)
        }
        ammo_sub::WEAPON_THROWN => (item_class::WEAPON, ammo_sub::WEAPON_THROWN),
        _ => (item_class::PROJECTILE, 0),
    };
    if proto.class_id != ammo_class || proto.sub_class != sub_class {
        return None;
    }

    let need_ammo = if cheat_item {
        1.0
    } else if bot_class == class::HUNTER {
        8.0
    } else {
        2.0
    };

    // No ammo loaded: load any of this type the bot already holds.
    if current_ammo_id == 0 && has_in_inventory {
        return Some(ItemUsage::Equip);
    }
    // No better ammo around: load this unless it is already loaded.
    if better_ammo_stacks <= 0.0 && current_ammo_id != proto.item_id {
        return Some(ItemUsage::Equip);
    }
    let total = better_ammo_stacks + own_stacks;
    if total < need_ammo {
        Some(ItemUsage::Ammo)
    } else if total < need_ammo + 1.0 {
        Some(ItemUsage::Keep)
    } else {
        None
    }
}

/// Live entry point for [`classify_ammo`]: read the bot's class, equipped ranged weapon, loaded ammo,
/// and held/better stacks off `ctx`. upstream: the AMMO block call site in `Calculate`.
#[must_use]
pub fn query_ammo<W: World + 'static>(ctx: &TickContext<'_, W>, item_id: u32) -> Option<ItemUsage> {
    let proto = itempool::prototype(item_id)?;
    let can_use = query_can_use_item(ctx, item_id);
    let inventory = ctx.interface.bot_get_inventory();
    let count = ctx
        .interface
        .item_count_in_bags(playerbot_world::ItemId(item_id));
    let max_stack = ctx
        .interface
        .item_max_stack_size(playerbot_world::ItemId(item_id));
    let better = better_stacks(
        &proto,
        &inventory,
        is_ammo,
        itempool::prototype,
        |id| {
            ctx.interface
                .item_count_in_bags(playerbot_world::ItemId(id))
        },
        |id| {
            ctx.interface
                .item_max_stack_size(playerbot_world::ItemId(id))
        },
    );
    classify_ammo(
        &proto,
        ctx.self_class_id(),
        can_use,
        ctx.interface.bot_equipped_ranged_subclass(),
        ctx.interface.bot_current_ammo_id(),
        count > 0,
        better,
        current_stacks(count, max_stack),
        false,
    )
}

// ── Force usage (ItemUsageValue's FORCE arm / ForceItemUsageValue) ───────────

/// Apply a master's forced item usage, the first thing `Calculate` checks. `equip_result` is
/// [`query_item_usage_for_equip`]'s verdict; `can_use`/`is_equippable` gate the forced-equip
/// fallback. Returns `None` for [`ForceItemUsage::None`] (no override — fall through to normal
/// classification). For masterless random bots no force is ever set, so this is a no-op. upstream:
/// the FORCE block at the top of `ItemUsageValue::Calculate`.
#[must_use]
pub fn classify_force(
    force: ForceItemUsage,
    equip_result: ItemUsage,
    can_use: bool,
    is_equippable: bool,
) -> Option<ItemUsage> {
    let is_equip_verdict = matches!(
        equip_result,
        ItemUsage::Equip | ItemUsage::BadEquip | ItemUsage::BrokenEquip
    );
    match force {
        ForceItemUsage::None => None,
        ForceItemUsage::Greed => Some(ItemUsage::ForceGreed),
        ForceItemUsage::Need => Some(ItemUsage::ForceNeed),
        ForceItemUsage::Keep => Some(if is_equip_verdict {
            equip_result
        } else {
            ItemUsage::Keep
        }),
        ForceItemUsage::Equip => Some(if is_equip_verdict {
            equip_result
        } else if can_use && is_equippable {
            ItemUsage::Equip
        } else {
            ItemUsage::Keep
        }),
        ForceItemUsage::Bag => Some(ItemUsage::Keep),
    }
}

// ── Skill orchestration (ItemUsageValue's SKILL arm) ────────────────────────

/// The bot-side inputs of the SKILL arm, so [`classify_skill`] stays a readable decision over plain
/// flags. Each is computed by the caller from the already-ported predicates.
#[derive(Debug, Clone, Copy)]
// Plain 1:1 inputs of Calculate's SKILL block — a bitflags refactor would obscure the mapping.
#[expect(clippy::struct_excessive_bools)]
pub struct SkillArmInputs {
    /// Whether the bot has an active player master (selects the master vs autonomous path).
    pub has_master: bool,
    /// [`query_item_useful_for_skill`] — the item is a useful profession material/recipe.
    pub useful_for_skill: bool,
    /// [`is_item_needed_for_skill`] — the item is a profession tool the bot needs.
    pub needed_for_skill: bool,
    /// [`is_item_needed_for_usefull_craft`] (autonomous path, trade goods) — already evaluated with
    /// `check_all_reagents` = low-bag-space.
    pub needed_for_craft: bool,
    /// Whether the bot already knows the recipe's taught spell (autonomous recipe path).
    pub recipe_known: bool,
    /// Whether the bot can use the recipe (autonomous recipe path).
    pub recipe_can_use: bool,
    /// The bot's current stack count of this item.
    pub stacks: f32,
    /// The `BotCheatMask::item` cheat.
    pub cheat_item: bool,
}

/// Decide a trade-skill item's usage: buy more ([`ItemUsage::Skill`]) below one stack, keep at exactly
/// one, else fall through. With a master, useful materials/tools drive it; autonomously the bot also
/// stocks reagents for crafts it should do and recipes it can learn (buying only one recipe). Returns
/// `None` to continue classification. upstream: the SKILL block of `ItemUsageValue::Calculate`.
#[must_use]
pub fn classify_skill(item_class_id: u32, inputs: SkillArmInputs) -> Option<ItemUsage> {
    use crate::itempool::equip_filter::item_class;

    // The shared "buy to one stack, keep at one" decision for a needed skill item.
    let stock = |stacks: f32| {
        if stacks < 1.0 {
            Some(ItemUsage::Skill)
        } else if stacks <= 1.0 {
            // Exactly one stack (the `== 1` case upstream; `<=` avoids the float-equality lint).
            Some(ItemUsage::Keep)
        } else {
            None
        }
    };

    if inputs.has_master {
        if inputs.useful_for_skill {
            return Some(ItemUsage::Skill);
        }
        if inputs.needed_for_skill {
            return stock(inputs.stacks);
        }
        return None;
    }

    // Autonomous: profession tools first, then craft reagents / learnable recipes.
    if inputs.needed_for_skill {
        return stock(inputs.stacks);
    }
    let need_item = match item_class_id {
        item_class::TRADE_GOODS | item_class::MISC | item_class::REAGENT => {
            !inputs.cheat_item && inputs.needed_for_craft
        }
        item_class::RECIPE => !inputs.recipe_known && inputs.recipe_can_use,
        _ => false,
    };
    if need_item {
        // Only ever buy a single recipe.
        if item_class_id == item_class::RECIPE && inputs.stacks > 0.0 {
            return Some(ItemUsage::Keep);
        }
        return stock(inputs.stacks);
    }
    None
}

// ── Vendor / AH tail (ItemUsageValue's final VENDOR/AH block) ────────────────

/// `item_template.bonding` for bind-on-equip (soulbinds once worn).
const BIND_ON_EQUIP: u32 = 2;

/// The host-supplied inputs of the VENDOR/AH decision — the values the tail needs beyond the item
/// template.
#[derive(Debug, Clone, Copy)]
// Plain 1:1 inputs of Calculate's VENDOR/AH block — a bitflags refactor would obscure the mapping.
#[expect(clippy::struct_excessive_bools)]
pub struct VendorAhInputs {
    /// Whether the bot has an active player master (skips the loot-floor cull).
    pub has_master: bool,
    /// The bot's money.
    pub money: u32,
    /// Bag space *used*, as a percentage (`> 80` ≈ full).
    pub bag_space_pct: u8,
    /// The bot's `free money for AH` budget ([`FreeMoneyForValue`]).
    pub ah_money: u32,
    /// [`is_more_profitable_to_sell_to_ah_than_to_vendor`].
    pub more_profitable_on_ah: bool,
    /// Whether the bot currently holds the item (an unheld drop is assumed AH-able).
    pub has_item: bool,
    /// The held stack count (or `1` for an unheld drop).
    pub count: u32,
    /// Whether the held item is bound (bind-on-equip + soulbound) — cannot be auctioned.
    pub soulbound: bool,
    /// The held item's repair cost (`0` if undamaged / unheld).
    pub repair_cost: u32,
    /// [`item_base_value`] for the AH price model.
    pub base_value: u32,
    /// The bot's per-bot sell multiplier.
    pub sell_multiplier: f64,
}

/// The final VENDOR/AH classification: vendor fodder, an AH listing, a keep-until-repaired
/// [`ItemUsage::BrokenAh`], or [`ItemUsage::None`] (not worth looting). Applies the loot floor
/// (skip items worth under 0.1% of the bot's gold per stack), the AH-budget/bag-space gates, and the
/// deposit / vendor-beat / 0.2%-markup / repair gates. Items with no vendor sell price classify as
/// [`ItemUsage::None`] (the AH-only `manual int` price override is set by the AH posting flow, not
/// consulted here). upstream: the VENDOR/AH block at the end of `ItemUsageValue::Calculate`.
#[must_use]
pub fn classify_vendor_or_ah(proto: &BotItemPrototype, inputs: VendorAhInputs) -> ItemUsage {
    if proto.sell_price == 0 {
        return ItemUsage::None;
    }

    let mut sell_usage = ItemUsage::Vendor;
    // Autonomous bots skip looting items worth under 0.1% of their gold per stack.
    if !inputs.has_master {
        let stackable = proto.stackable.max(1);
        let max_sell_price = proto.sell_price.saturating_mul(stackable);
        if max_sell_price < inputs.money / 1000 {
            sell_usage = ItemUsage::None;
        }
    }

    // No AH budget and bags full → just vendor.
    if inputs.ah_money == 0 && inputs.bag_space_pct > 80 {
        return sell_usage;
    }
    if !inputs.more_profitable_on_ah {
        return sell_usage;
    }

    let count = if inputs.has_item { inputs.count } else { 1 };
    let sell_price = proto.sell_price.saturating_mul(count);
    let deposit = ah_deposit_cost(proto.sell_price, count);
    let ah_price =
        get_bot_sell_price(proto, inputs.base_value, inputs.sell_multiplier).saturating_mul(count);

    if ah_price < deposit {
        return sell_usage; // the deposit exceeds the take
    }
    let net = ah_price - deposit;
    if net < sell_price {
        return sell_usage; // costs more to AH than to vendor
    }
    if net - sell_price < inputs.money / 500 {
        return sell_usage; // markup under 0.2% of gold — not worth the slot
    }
    if deposit > inputs.ah_money && inputs.bag_space_pct > 80 {
        return sell_usage; // cannot afford the deposit with bags full
    }
    if !inputs.has_item {
        return ItemUsage::Ah; // an unseen drop — assume auctionable
    }
    if proto.bonding == BIND_ON_EQUIP && inputs.soulbound {
        return sell_usage; // bound once worn — cannot auction
    }
    if ah_price < proto.sell_price + inputs.repair_cost {
        return sell_usage; // repairing eats the AH profit
    }
    if inputs.repair_cost > 0 {
        return ItemUsage::BrokenAh; // keep until repaired, then auction
    }
    ItemUsage::Ah
}

// ── calculate() — the full classification (ItemUsageValue::Calculate) ────────

/// `SkillLine` id for Enchanting (the disenchant gate).
const SKILL_ENCHANTING: u32 = 333;

/// Live `free money for` ([`crate::budget::free_money_for`]) — reads the bot's class/level/money off
/// `ctx` and supplies each need's cost from the level/class formulas + the repair seam. The needs
/// that require still-unported subsystems (trainer cost for spells/skilltraining/mount, AH-deposit
/// recursion, guild charter) contribute `0`, so `free money for AH` (which reserves only repair+ammo)
/// is exact and `free money for tradeskill` is an upper bound. upstream: `FreeMoneyForValue`.
#[must_use]
pub fn query_free_money_for<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    need: crate::budget::NeedMoneyFor,
) -> u32 {
    use crate::budget::{self, NeedMoneyFor};
    let class = ctx.self_class_id();
    let level = u32::from(ctx.self_level());
    let money = ctx.interface.bot_get_money();
    let has_master = ctx.interface.factory_has_real_player_master();
    let money_needed = |n: NeedMoneyFor| -> u32 {
        if let Some(value) = budget::money_needed_for_formula(n, class, level, false) {
            return value;
        }
        // Trainer types: 0 class / 1 mounts / 2 tradeskills.
        match n {
            NeedMoneyFor::Repair => ctx.interface.bot_max_repair_cost(),
            NeedMoneyFor::Spells => ctx.interface.bot_train_cost(0),
            NeedMoneyFor::SkillTraining => ctx.interface.bot_train_cost(2),
            NeedMoneyFor::Mount => {
                let spells = ctx.interface.get_bot_spells();
                let inventory = ctx.interface.bot_get_inventory();
                let max_ground = bot_mount_list(
                    &spells,
                    &inventory,
                    itempool::lookup_spell_entry,
                    itempool::prototype,
                )
                .iter()
                .map(|&(ground, _)| ground)
                .max()
                .unwrap_or(0);
                budget::money_needed_for_mount(level, max_ground, ctx.interface.bot_train_cost(1))
            }
            // AH-deposit recursion + guild charter remain pending their subsystems.
            _ => 0,
        }
    };
    budget::free_money_for(need, money, has_master, money_needed)
}

/// Whether the bot should craft `spell_id` — [`should_craft_spell`] wired to the live skill-up check
/// and the item-usage recursion (`item_usage_of` is [`query_item_usage`] over the crafted item).
#[must_use]
pub(crate) fn query_should_craft_spell<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    spell_id: u32,
) -> bool {
    let Some(info) = itempool::lookup_spell_entry(spell_id) else {
        return false;
    };
    should_craft_spell(
        ctx.interface.bot_spell_gives_skill_up(spell_id),
        &info,
        false,
        |crafted| query_item_usage(ctx, crafted),
    )
}

thread_local! {
    /// Item ids whose [`query_item_usage`] classification is currently on the stack. A craftable's
    /// reagents recurse back through the SKILL arm's `should_craft_spell`, so a cyclic craft graph
    /// (a product that is itself a reagent feeding back to an ancestor) would recurse forever.
    /// Upstream breaks this with its per-qualifier value cache: `CalculatedValue::Get` stamps
    /// `lastCheckTime` *before* `Calculate`, so a re-entrant request returns the in-progress default
    /// (`ITEM_USAGE_NONE`). This set mirrors that guard.
    static ITEM_USAGE_IN_PROGRESS: core::cell::RefCell<std::collections::HashSet<u32>> =
        core::cell::RefCell::new(std::collections::HashSet::new());
}

/// Removes its item id from [`ITEM_USAGE_IN_PROGRESS`] on drop, so an early return or panic cannot
/// leave the guard stuck.
struct InProgressGuard(u32);

impl Drop for InProgressGuard {
    fn drop(&mut self) {
        ITEM_USAGE_IN_PROGRESS.with(|set| {
            set.borrow_mut().remove(&self.0);
        });
    }
}

/// Classify an item into its single [`ItemUsage`] — the faithful port of `ItemUsageValue::Calculate`,
/// running every arm in upstream order over the bot's live state. This is what the loot/sell/auction/
/// destroy behaviour-tree leaves consult.
///
/// Master-only inputs default off for autonomous random bots: a master's forced usage
/// ([`ForceItemUsageValue`], none set) is a no-op; the guild-share arm is not run (D25).
///
/// Re-entrant classification of an item already on the stack returns [`ItemUsage::None`] — the
/// craftable-reagent recursion through `should_craft_spell` can cycle, and this mirrors how upstream's
/// value cache returns the in-progress default on re-entry (see [`ITEM_USAGE_IN_PROGRESS`]).
/// upstream: `ItemUsageValue::Calculate`.
#[must_use]
pub fn query_item_usage<W: World + 'static>(ctx: &TickContext<'_, W>, item_id: u32) -> ItemUsage {
    let fresh = ITEM_USAGE_IN_PROGRESS.with(|set| set.borrow_mut().insert(item_id));
    if !fresh {
        return ItemUsage::None;
    }
    let _guard = InProgressGuard(item_id);
    query_item_usage_inner(ctx, item_id)
}

// A faithful 1:1 of Calculate's flat arm dispatch; splitting it would obscure the upstream order.
#[expect(clippy::too_many_lines)]
fn query_item_usage_inner<W: World + 'static>(ctx: &TickContext<'_, W>, item_id: u32) -> ItemUsage {
    use crate::budget::NeedMoneyFor;
    use crate::itempool::equip_filter::item_class;

    let Some(proto) = itempool::prototype(item_id) else {
        return ItemUsage::None;
    };

    let class = ctx.self_class_id();
    let level = ctx.self_level();
    let has_master = ctx.interface.factory_has_real_player_master();
    let is_random_bot = ctx.interface.factory_is_random_bot();
    let count = ctx
        .interface
        .item_count_in_bags(playerbot_world::ItemId(item_id));
    let max_stack = ctx
        .interface
        .item_max_stack_size(playerbot_world::ItemId(item_id));
    let stacks = current_stacks(count, max_stack);
    let can_use = query_can_use_item(ctx, item_id);
    let is_equippable = proto.inventory_type != 0; // INVTYPE_NON_EQUIP

    // 1. FORCE — a master's override (no source for autonomous bots → None, skipped).
    let force = ForceItemUsage::None;
    if force != ForceItemUsage::None {
        let equip = query_item_usage_for_equip(ctx, item_id);
        if let Some(usage) = classify_force(force, equip, can_use, is_equippable) {
            return usage;
        }
    }

    // 2. GUILD SHARE — not ported: the guild share list fed the guild chores, which bots no
    //    longer run (D25, `docs/design/bot-autonomy-deletion-list.md` §3).

    // 3. KEEP — hearthstone, warlock soul shards.
    if let Some(usage) = classify_early_keep(item_id, class, stacks) {
        return usage;
    }

    // 4. SKILL — profession materials / tools / recipes.
    let low_bag_space = ctx.interface.bot_bag_space_pct() > 50;
    let needed_for_craft = if !has_master
        && matches!(
            proto.class_id,
            item_class::TRADE_GOODS | item_class::MISC | item_class::REAGENT
        ) {
        let spells = ctx.interface.get_bot_spells();
        let craft_spells = bot_craft_spells(&spells, itempool::lookup_spell_entry);
        is_item_needed_for_usefull_craft(
            item_id,
            &craft_spells,
            itempool::lookup_spell_entry,
            |id| {
                ctx.interface
                    .item_count_in_bags(playerbot_world::ItemId(id))
            },
            low_bag_space,
            |spell_id| query_should_craft_spell(ctx, spell_id),
        )
    } else {
        false
    };
    let skill_inputs = SkillArmInputs {
        has_master,
        useful_for_skill: query_item_useful_for_skill(ctx, item_id),
        needed_for_skill: is_item_needed_for_skill(item_id, |s| ctx.interface.bot_has_skill(s)),
        needed_for_craft,
        recipe_known: ctx
            .interface
            .bot_has_spell(get_recipe_spell(&proto, itempool::lookup_spell_entry)),
        recipe_can_use: can_use,
        stacks,
        cheat_item: false,
    };
    if let Some(usage) = classify_skill(proto.class_id, skill_inputs) {
        return usage;
    }

    // 5. USE — keys, consumables, reagents.
    if proto.class_id == item_class::KEY {
        return ItemUsage::Use;
    }
    if let Some(usage) = query_consumable_use(ctx, item_id) {
        return usage;
    }
    if let Some(usage) = query_reagent_use(ctx, item_id) {
        return usage;
    }

    // 6. MOUNT.
    if let Some(usage) = query_mount(ctx, item_id) {
        return usage;
    }

    // 7. EQUIP.
    let equip = query_item_usage_for_equip(ctx, item_id);
    if equip != ItemUsage::None {
        return equip;
    }

    // 8. DISENCHANT.
    if let Some(usage) = classify_disenchant(
        &proto,
        ctx.interface.bot_has_skill(SKILL_ENCHANTING),
        count > 0,
        is_random_bot,
        query_free_money_for(ctx, NeedMoneyFor::TradeSkill),
    ) {
        return usage;
    }

    // 9. QUEST.
    if query_item_needed_for_quest(ctx, item_id, false) {
        return ItemUsage::Quest;
    }
    if stacks < 2.0 && query_item_needed_for_quest(ctx, item_id, true) {
        return ItemUsage::Keep;
    }

    // 10. AMMO.
    if let Some(usage) = query_ammo(ctx, item_id) {
        return usage;
    }

    // 11. KEEP — epics / max-level class consumables.
    if let Some(usage) = classify_late_keep(&proto, class, level, is_random_bot, false) {
        return usage;
    }

    // 11b. BANK — a free bot keeps items for its near future in the bank (only with `rpg bank`,
    //      the strategy that takes them there).
    let banks = ctx
        .settings
        .strategies
        .get(crate::bot::settings::BotStateKind::NonCombat)
        .contains(crate::bot::settings::StrategyFlags::RPG_BANK);
    if banks
        && !has_master
        && is_random_bot
        && is_for_the_bank(
            &proto,
            class,
            ctx.self_race_id(),
            level,
            can_use,
            needed_for_craft,
            |skill| ctx.interface.bot_has_skill(skill),
        )
    {
        return ItemUsage::Bank;
    }

    // 12. VENDOR / AH.
    let rarity = itempool::item_rarity(item_id);
    let sold_by_vendor = itempool::is_item_sold_by_any_vendor(item_id);
    let base_value = item_base_value_with_reagents(&proto, rarity, sold_by_vendor);
    let inputs = VendorAhInputs {
        has_master,
        money: ctx.interface.bot_get_money(),
        bag_space_pct: ctx.interface.bot_bag_space_pct(),
        ah_money: query_free_money_for(ctx, NeedMoneyFor::Ah),
        more_profitable_on_ah: is_more_profitable_to_sell_to_ah_than_to_vendor(
            &proto,
            base_value,
            sold_by_vendor,
            // Limited-stock vendor membership needs an npc_vendor.maxcount column the itempool does
            // not load; treated as unlimited (a minor AH-favouring refinement).
            false,
            false,
        ),
        has_item: count > 0,
        count: count.max(1),
        // The held item's soulbound/repair state is per-instance and only affects the held-item
        // (non-loot) path; an unseen drop classifies before these are consulted.
        soulbound: false,
        repair_cost: 0,
        base_value,
        sell_multiplier: f64::from(ctx.interface.bot_sell_multiplier()) / 100.0,
    };
    classify_vendor_or_ah(&proto, inputs)
}

// ── Loot roll vote (LootRollAction::CalculateRollVote) ──────────────────────

/// A group loot-roll vote, matching the `CMSG_LOOT_ROLL` wire values. upstream: `enum RollVote`.
pub mod roll_vote {
    /// Pass on the item.
    pub const PASS: u8 = 0;
    /// Roll need (an upgrade / wanted item).
    pub const NEED: u8 = 1;
    /// Roll greed (sellable / usable surplus).
    pub const GREED: u8 = 2;
}

/// How a bot votes on a group loot roll given the item's [`ItemUsage`]: need for an upgrade/wanted
/// item, greed for sellable/usable surplus, pass otherwise. A "bad equip" (usable but no upgrade) is
/// rolled need by an autonomous bot (or when configured to roll bad items with a master), else greed.
/// `can_loot` is the loot-eligibility gate (a `false` always passes). upstream:
/// `LootRollAction::CalculateRollVote` (the vanilla path — disenchant rolls as greed).
#[must_use]
pub fn calculate_roll_vote(
    usage: ItemUsage,
    has_real_player_master: bool,
    roll_bad_items_with_player: bool,
    can_loot: bool,
) -> u8 {
    if !can_loot {
        return roll_vote::PASS;
    }
    match usage {
        ItemUsage::Equip | ItemUsage::GuildTask | ItemUsage::ForceNeed => roll_vote::NEED,
        ItemUsage::Skill
        | ItemUsage::Use
        | ItemUsage::Ah
        | ItemUsage::BrokenAh
        | ItemUsage::Vendor
        | ItemUsage::ForceGreed
        | ItemUsage::Bank
        | ItemUsage::Disenchant => roll_vote::GREED,
        ItemUsage::BadEquip => {
            if roll_bad_items_with_player || !has_real_player_master {
                roll_vote::NEED
            } else {
                roll_vote::GREED
            }
        }
        ItemUsage::None
        | ItemUsage::Keep
        | ItemUsage::BrokenEquip
        | ItemUsage::Quest
        | ItemUsage::Ammo => roll_vote::PASS,
    }
}

// ── Smart destroy priority (SmartDestroyItemAction) ─────────────────────────

/// The order in which a bag-full bot destroys items by [`ItemUsage`], most-expendable first: useless
/// junk, then — when it needs money but cannot sell, quest items (they can't be vendored); otherwise
/// the cheap sellables (vendor / broken-AH / AH); then trade-skill materials and consumables.
/// upstream: the `bestToDestroy` list in `SmartDestroyItemAction::Execute`.
#[must_use]
pub fn destroy_priority(can_sell: bool, should_get_money: bool) -> Vec<ItemUsage> {
    let mut order = vec![ItemUsage::None];
    if !can_sell && should_get_money {
        order.push(ItemUsage::Quest);
    } else {
        order.extend([ItemUsage::Vendor, ItemUsage::BrokenAh, ItemUsage::Ah]);
    }
    order.extend([ItemUsage::Skill, ItemUsage::Use]);
    order
}

// ── Loot strategy filter (LootStrategyValue::CanLoot) ───────────────────────

/// Which item-usage categories a bot's loot strategy picks up. The presets mirror the upstream
/// strategy names. upstream: `LootStrategyValue::Set` / the strategy list in `CanLoot`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Plain 1:1 loot-strategy category toggles — a bitflags refactor would obscure the mapping.
#[expect(clippy::struct_excessive_bools)]
pub struct LootStrategy {
    /// Loot gear upgrades (`equip`).
    pub equip: bool,
    /// Loot quest items (`quest`).
    pub quest: bool,
    /// Loot trade-skill materials (`skill`).
    pub skill: bool,
    /// Loot disenchantables (`disenchant`).
    pub disenchant: bool,
    /// Loot consumables (`use`).
    pub use_items: bool,
    /// Loot sellable surplus — bad-equip / vendor / AH (`vendor`).
    pub vendor: bool,
    /// Loot worthless junk (`trash`).
    pub trash: bool,
}

impl LootStrategy {
    /// `all` — loot everything (the random-bot default). upstream: `Set("all")`.
    #[must_use]
    pub fn all() -> Self {
        Self {
            equip: true,
            quest: true,
            skill: true,
            disenchant: true,
            use_items: true,
            vendor: true,
            trash: true,
        }
    }

    /// `normal` — loot equip/vendor/quest/skill/use, skipping disenchant and trash. upstream:
    /// `Set("normal")`.
    #[must_use]
    pub fn normal() -> Self {
        Self {
            equip: true,
            quest: true,
            skill: true,
            disenchant: false,
            use_items: true,
            vendor: true,
            trash: false,
        }
    }
}

/// Whether the bot should pick up an item of the given [`ItemUsage`] under its loot `strategy`. Ammo,
/// guild-task, and force-rolled items are always looted; everything else is gated by the strategy's
/// category toggles. upstream: `LootStrategyValue::CanLoot`.
#[must_use]
pub fn can_loot(usage: ItemUsage, strategy: LootStrategy) -> bool {
    match usage {
        ItemUsage::Ammo | ItemUsage::GuildTask | ItemUsage::ForceNeed | ItemUsage::ForceGreed => {
            true
        }
        ItemUsage::Equip => strategy.equip,
        ItemUsage::Quest => strategy.quest,
        ItemUsage::Skill => strategy.skill,
        ItemUsage::Disenchant => strategy.disenchant,
        ItemUsage::Use => strategy.use_items,
        // An item for the bank would otherwise be sold, so it is looted as one.
        ItemUsage::BadEquip
        | ItemUsage::Vendor
        | ItemUsage::Ah
        | ItemUsage::BrokenAh
        | ItemUsage::Bank => strategy.vendor,
        ItemUsage::None => strategy.trash,
        ItemUsage::Keep | ItemUsage::BrokenEquip => false,
    }
}

/// The per-item gates `StoreLootAction::IsLootAllowed` applies before the loot-strategy check:
/// `Some(true)`/`Some(false)` for a decided item, `None` to fall through to the strategy. `max_count`
/// is the prototype's `MaxCount`, `count_in_bags` the bot's current holdings, `start_quest` the
/// item's `StartQuest`, and `quest_req_satisfied` whether an active quest already has enough of it.
///
/// The config-driven always-loot / skip-loot lists (default empty) are not consulted, and
/// `SyncQuestWithPlayer` is the upstream default (`false`), so quest-starter items are always looted.
/// upstream: the head of `StoreLootAction::IsLootAllowed`.
fn classify_loot_allowed(
    max_count: u32,
    count_in_bags: u32,
    start_quest: u32,
    quest_req_satisfied: bool,
) -> Option<bool> {
    // Already holding the per-character cap → never loot more.
    if max_count > 0 && count_in_bags >= max_count {
        return Some(false);
    }
    // A quest-starter item is worth looting (SyncQuestWithPlayer defaults off).
    if start_quest != 0 {
        return Some(true);
    }
    // A quest requirement the bot has already filled → stop looting it.
    if quest_req_satisfied {
        return Some(false);
    }
    None
}

/// Whether the bot should pick up `item_id` from an open corpse under its loot `strategy` — the live
/// `StoreLootAction::IsLootAllowed`: the per-item gates ([`classify_loot_allowed`]) then the
/// loot-strategy gate ([`can_loot`]) over the item's [`query_item_usage`] classification. upstream:
/// `StoreLootAction::IsLootAllowed`.
#[must_use]
pub fn query_is_loot_allowed<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    item_id: u32,
    strategy: LootStrategy,
) -> bool {
    let Some(proto) = itempool::prototype(item_id) else {
        return false;
    };
    let count_in_bags = ctx
        .interface
        .item_count_in_bags(playerbot_world::ItemId(item_id));
    let quest_req_satisfied = ctx
        .interface
        .bot_incomplete_quest_req_items()
        .iter()
        .any(|&(req_id, req_count)| req_id == item_id && count_in_bags >= req_count);
    if let Some(decision) = classify_loot_allowed(
        proto.max_count,
        count_in_bags,
        proto.start_quest,
        quest_req_satisfied,
    ) {
        return decision;
    }
    can_loot(query_item_usage(ctx, item_id), strategy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zero_item_id_qualifier_is_empty() {
        // Arrange / Act
        let empty = ItemQualifier::default();
        let linen = ItemQualifier::new(2589);

        // Assert
        assert!(!empty.is_some());
        assert!(linen.is_some());
        assert_eq!(linen.enchant_id, 0);
        assert_eq!(linen.random_property_id, 0);
    }

    #[test]
    fn item_usage_discriminants_match_upstream() {
        // The wire/seam relies on these matching the C++ `enum class ItemUsage` values.
        assert_eq!(ItemUsage::None as u8, 0);
        assert_eq!(ItemUsage::Equip as u8, 1);
        assert_eq!(ItemUsage::Ah as u8, 9);
        assert_eq!(ItemUsage::Vendor as u8, 12);
        assert_eq!(ItemUsage::ForceGreed as u8, 15);
    }

    #[test]
    fn force_usage_defaults_to_none() {
        assert_eq!(ForceItemUsage::default(), ForceItemUsage::None);
    }

    /// A worn item with the given weight/quality/item-level (non-armor class, so the armor downgrade
    /// gate does not apply).
    fn worn(item_id: u32, weight: u32, quality: u32, item_level: u32) -> EquipCandidate {
        EquipCandidate {
            item_id,
            weight,
            quality,
            item_level,
            ..EquipCandidate::default()
        }
    }

    /// A worn armor piece of the given subclass (cloth=1 … plate=4), for the downgrade-gate tests.
    fn worn_armor(item_id: u32, weight: u32, sub_class: u32) -> EquipCandidate {
        EquipCandidate {
            item_id,
            weight,
            quality: 2,
            item_level: 20,
            class_id: crate::itempool::equip_filter::item_class::ARMOR,
            sub_class,
            broken: false,
        }
    }

    /// A candidate with the given item id and broken flag (weight 50, otherwise neutral).
    fn broken_candidate(item_id: u32, broken: bool) -> EquipCandidate {
        EquipCandidate {
            item_id,
            weight: 50,
            quality: 2,
            item_level: 20,
            broken,
            ..EquipCandidate::default()
        }
    }

    #[test]
    fn a_weighted_item_fills_an_empty_slot() {
        // Arrange: empty slot (old item id 0), the new item has a positive spec weight.
        let new = worn(100, 50, 2, 20);
        let empty = worn(0, 0, 0, 0);

        // Act / Assert
        assert_eq!(classify_equip(new, empty), ItemUsage::Equip);
    }

    #[test]
    fn a_usable_off_spec_item_fills_an_empty_slot_as_a_fallback() {
        // A usable-but-unweighted (off-spec) item fills an empty slot as a BadEquip fallback.
        assert_eq!(
            classify_equip(worn(100, 0, 2, 20), worn(0, 0, 0, 0)),
            ItemUsage::BadEquip
        );
    }

    #[test]
    fn a_higher_weight_item_replaces_the_worn_one() {
        assert_eq!(
            classify_equip(worn(100, 80, 2, 20), worn(99, 50, 2, 18)),
            ItemUsage::Equip
        );
    }

    #[test]
    fn a_lower_weight_item_is_not_an_upgrade() {
        assert_eq!(
            classify_equip(worn(100, 30, 2, 20), worn(99, 50, 2, 18)),
            ItemUsage::None
        );
    }

    #[test]
    fn equal_weight_breaks_to_higher_quality() {
        assert_eq!(
            classify_equip(worn(100, 50, 3, 20), worn(99, 50, 2, 20)),
            ItemUsage::Equip
        );
    }

    #[test]
    fn the_currently_worn_item_is_never_its_own_upgrade() {
        assert_eq!(
            classify_equip(worn(100, 80, 3, 25), worn(100, 50, 2, 20)),
            ItemUsage::None
        );
    }

    #[test]
    fn a_better_but_unweighted_item_is_a_fallback_not_an_active_equip() {
        // Both weights 0: a higher quality+ilvl item is "better"; with no spec weight (and the worn
        // item also unweighted) it is the BadEquip fallback, not an active Equip.
        assert_eq!(
            classify_equip(worn(100, 0, 3, 25), worn(99, 0, 2, 20)),
            ItemUsage::BadEquip
        );
    }

    #[test]
    fn an_off_spec_item_never_displaces_weighted_worn_gear() {
        // A higher quality+ilvl but off-spec (no weight) item must not replace properly-weighted gear.
        assert_eq!(
            classify_equip(worn(100, 0, 4, 30), worn(99, 50, 2, 20)),
            ItemUsage::None
        );
    }

    #[test]
    fn a_broken_upgrade_is_kept_until_repaired() {
        // A better-but-broken item over intact worn gear → keep until repaired.
        let new = EquipCandidate {
            weight: 80,
            ..broken_candidate(100, true)
        };
        assert_eq!(
            classify_equip(new, broken_candidate(99, false)),
            ItemUsage::BrokenEquip
        );
    }

    #[test]
    fn broken_worn_gear_is_replaced_by_anything_usable() {
        // Worn item broken, new item intact and merely equal (not better) → equip the replacement.
        let new = broken_candidate(100, false);
        let worn_broken = broken_candidate(99, true);
        assert_eq!(classify_equip(new, worn_broken), ItemUsage::Equip);
    }

    #[test]
    fn armor_never_downgrades_its_type() {
        // A higher-weight mail (subclass 3) must not replace worn plate (subclass 4).
        assert_eq!(
            classify_equip(worn_armor(100, 80, 3), worn_armor(99, 50, 4)),
            ItemUsage::None
        );
        // But upgrading cloth (1) → plate (4) at a higher weight is fine.
        assert_eq!(
            classify_equip(worn_armor(100, 80, 4), worn_armor(99, 50, 1)),
            ItemUsage::Equip
        );
        // Same armor type, higher weight → equip.
        assert_eq!(
            classify_equip(worn_armor(100, 80, 3), worn_armor(99, 50, 3)),
            ItemUsage::Equip
        );
    }

    #[test]
    fn tabard_is_acquired_when_unowned_and_kept_or_swapped_on_a_whim() {
        // Don't own the new tabard yet → acquire it.
        assert_eq!(classify_tabard(200, 100, 0, 50), ItemUsage::Equip);
        // Own it, different from the worn one, lucky 10% roll → swap in.
        assert_eq!(classify_tabard(200, 100, 1, 7), ItemUsage::Equip);
        // Own it, different, but the roll missed → keep it in the bag.
        assert_eq!(classify_tabard(200, 100, 1, 50), ItemUsage::Keep);
        // Own the same tabard already worn → keep (never re-equips itself).
        assert_eq!(classify_tabard(100, 100, 1, 5), ItemUsage::Keep);
    }

    #[test]
    fn quiver_upgrades_only_for_a_hunter_with_a_matching_weapon() {
        // A new quiver (subclass != ammo pouch), ilvl 30, quality 2; equipped quiver is ilvl 20.
        let equipped = [(20u32, 2u32)];

        // Not a hunter → never.
        assert_eq!(
            classify_quiver(2, 30, 2, false, WEAPON_SUB_BOW, &equipped),
            ItemUsage::None
        );
        // Hunter but no ranged weapon equipped → never.
        assert_eq!(
            classify_quiver(2, 30, 2, true, u32::MAX, &equipped),
            ItemUsage::None
        );
        // Hunter with a bow + a quiver, upgrade over the lower-ilvl equipped quiver.
        assert_eq!(
            classify_quiver(2, 30, 2, true, WEAPON_SUB_BOW, &equipped),
            ItemUsage::Equip
        );
        // A quiver does not suit a gun (which wants an ammo pouch).
        assert_eq!(
            classify_quiver(2, 30, 2, true, WEAPON_SUB_GUN, &equipped),
            ItemUsage::None
        );
        // Ammo pouch + gun, but the equipped pouch is already higher ilvl → no upgrade.
        assert_eq!(
            classify_quiver(
                QUIVER_SUB_AMMO_POUCH,
                10,
                2,
                true,
                WEAPON_SUB_GUN,
                &[(20, 2)]
            ),
            ItemUsage::None
        );
        // Ammo pouch + gun, equal ilvl but the equipped pouch is lower quality → upgrade.
        assert_eq!(
            classify_quiver(
                QUIVER_SUB_AMMO_POUCH,
                20,
                3,
                true,
                WEAPON_SUB_GUN,
                &[(20, 2)]
            ),
            ItemUsage::Equip
        );
    }

    #[test]
    fn equip_target_slot_maps_the_common_types() {
        assert_eq!(equip_target_slot(slots::inv::HEAD), Some(slots::slot::HEAD));
        assert_eq!(
            equip_target_slot(slots::inv::CLOAK),
            Some(slots::slot::BACK)
        );
        // A ring targets the lower-indexed finger slot.
        assert_eq!(
            equip_target_slot(slots::inv::FINGER),
            Some(slots::slot::FINGER1)
        );
        // A one-hand weapon targets the main hand.
        assert_eq!(
            equip_target_slot(slots::inv::WEAPON),
            Some(slots::slot::MAINHAND)
        );
    }

    #[test]
    fn equip_target_slot_rejects_non_equippable_types() {
        assert_eq!(equip_target_slot(slots::inv::NON_EQUIP), None);
        assert_eq!(equip_target_slot(slots::inv::BAG), None);
        assert_eq!(equip_target_slot(slots::inv::QUIVER), None);
        assert_eq!(equip_target_slot(slots::inv::AMMO), None);
    }

    /// A minimal prototype carrying only the fields the price model reads.
    fn priced_proto(
        quality: u32,
        item_level: u32,
        sell_price: u32,
        buy_price: i32,
    ) -> BotItemPrototype {
        BotItemPrototype {
            quality,
            item_level,
            sell_price,
            buy_price,
            ..BotItemPrototype::default()
        }
    }

    #[test]
    fn grey_items_are_worth_their_vendor_sell_price() {
        // Arrange: a poor-quality item.
        let grey = priced_proto(QUALITY_POOR, 15, 37, 150);

        // Act / Assert: rarity/level premiums are bypassed for grey.
        assert_eq!(item_base_value(&grey, 0.0, false), 37);
    }

    #[test]
    fn vendor_stocked_items_floor_at_their_buy_price() {
        // A vendor-sold item: base value is the buy price (resale floor), not the scaled sell price.
        let reagent = priced_proto(1, 20, 5, 200);
        assert_eq!(item_base_value(&reagent, 0.0, true), 200);
    }

    #[test]
    fn non_vendor_items_scale_sell_price_by_the_premiums() {
        // A non-grey, non-vendor item is worth more than its raw sell price (premiums all ≥ 1 here).
        let drop = priced_proto(2, 40, 1000, 0);
        let value = item_base_value(&drop, 0.0, false);
        assert!(
            value > 1000,
            "scaled value {value} should exceed the 1000 sell price"
        );
    }

    #[test]
    fn craftable_items_value_by_their_reagents_when_recursion_is_on() {
        // crafted item 100 = 2× reagent 200 (vendor-sold, buy 50) + 1× reagent 201 (grey, sell 10).
        let mut crafted = priced_proto(2, 40, 1000, 0);
        crafted.item_id = 100;
        let reagents = |id: u32| -> Vec<(u32, u32)> {
            if id == 100 {
                vec![(200, 2), (201, 1)]
            } else {
                Vec::new()
            }
        };
        let item_of = |id: u32| -> Option<(BotItemPrototype, f32, bool)> {
            match id {
                200 => Some((priced_proto(1, 20, 5, 50), 0.0, true)), // vendor-sold → buy 50
                201 => Some((priced_proto(QUALITY_POOR, 5, 10, 0), 0.0, false)), // grey → sell 10
                _ => None,
            }
        };

        // 50×2 + 10×1 = 110 — not the scaled 1000 sell price.
        assert_eq!(
            item_base_value_rec(&crafted, 0.0, false, 5, &reagents, &item_of),
            110
        );
    }

    #[test]
    fn the_leaf_ignores_reagents_even_for_a_craftable() {
        let mut crafted = priced_proto(2, 40, 1000, 0);
        crafted.item_id = 100;

        // The 3-arg leaf never recurses: it scales the sell price instead of summing reagents.
        assert!(item_base_value(&crafted, 0.0, false) > 1000);
    }

    #[test]
    fn craftables_without_known_reagents_fall_back_to_the_scaled_sell_price() {
        let mut crafted = priced_proto(2, 40, 1000, 0);
        crafted.item_id = 100;
        let no_reagents = |_: u32| Vec::new();
        let item_of = |_: u32| None;

        let scaled = item_base_value(&crafted, 0.0, false);
        assert_eq!(
            item_base_value_rec(&crafted, 0.0, false, 5, &no_reagents, &item_of),
            scaled
        );
    }

    #[test]
    fn desired_price_interpolates_between_min_and_max_without_rivals() {
        // base 100 → min 200, max 250, span 50.
        assert_eq!(desired_price_per_item(100, None, 0, 0.0), 200);
        assert_eq!(desired_price_per_item(100, None, 100, 0.0), 250);
        assert_eq!(desired_price_per_item(100, None, 50, 0.0), 225);
    }

    #[test]
    fn desired_price_undercuts_a_rival_then_floors_at_min() {
        // base 100 → min 200. A rival above the floor is undercut (by ≥1 at a zero roll).
        assert_eq!(desired_price_per_item(100, Some(500), 50, 0.0), 499);
        // A rival below the min AH price is raised back up to the floor.
        assert_eq!(desired_price_per_item(100, Some(180), 50, 0.0), 200);
        // A 10% roll undercuts the rival by a tenth.
        assert_eq!(desired_price_per_item(100, Some(500), 50, 0.1), 450);
    }

    /// A prototype with the class/quality fields the sell-vs-AH decision reads.
    fn classed_proto(
        item_id: u32,
        quality: u32,
        class_id: u32,
        sub_class: u32,
        bonding: u32,
    ) -> BotItemPrototype {
        BotItemPrototype {
            item_id,
            quality,
            class_id,
            sub_class,
            bonding,
            ..BotItemPrototype::default()
        }
    }

    #[test]
    fn bot_sell_price_floors_at_110_percent_of_vendor() {
        // sell_price 200 → vendor floor 220; base×mult below that is overridden by the floor.
        let proto = priced_proto(2, 20, 200, 0);
        assert_eq!(get_bot_sell_price(&proto, 100, 1.0), 220);
        // A high multiplier beats the vendor floor: (100+1)×2.5 = 252.
        assert_eq!(get_bot_sell_price(&proto, 100, 2.5), 252);
    }

    #[test]
    fn ah_listings_too_cheap_only_when_at_the_floor() {
        // base 100 → min 200, 1% margin = 2.
        assert!(!are_current_ah_listings_too_cheap(100, None));
        assert!(are_current_ah_listings_too_cheap(100, Some(201)));
        assert!(!are_current_ah_listings_too_cheap(100, Some(203)));
    }

    #[test]
    fn vendor_flip_buys_uncommon_plus_and_recipe_books_not_white_junk() {
        use crate::itempool::equip_filter::item_class;
        use crate::itempool::rarity::quality;
        // Uncommon → worth it; white misc → not.
        let green = classed_proto(70, quality::UNCOMMON, item_class::ARMOR, 0, 0);
        assert!(is_worth_buying_from_vendor_to_resell(
            &green, 0, false, false
        ));
        let white = classed_proto(71, quality::NORMAL, item_class::ARMOR, 0, 0);
        assert!(!is_worth_buying_from_vendor_to_resell(
            &white, 0, false, false
        ));
        // A white recipe book is worth stocking.
        let book = classed_proto(72, quality::NORMAL, item_class::RECIPE, 0, 0);
        assert!(is_worth_buying_from_vendor_to_resell(
            &book, 0, false, false
        ));
    }

    #[test]
    fn vendor_flip_skips_bound_saturated_and_gated_items() {
        use crate::itempool::equip_filter::item_class;
        use crate::itempool::rarity::quality;
        // BoP green → no.
        let bop = classed_proto(73, quality::UNCOMMON, item_class::ARMOR, 0, BIND_ON_PICKUP);
        assert!(!is_worth_buying_from_vendor_to_resell(
            &bop, 0, false, false
        ));
        // Saturated market → no.
        let green = classed_proto(74, quality::UNCOMMON, item_class::ARMOR, 0, 0);
        assert!(!is_worth_buying_from_vendor_to_resell(
            &green, 0, true, false
        ));
        // Reputation-gated → no.
        let rep_gated = BotItemPrototype {
            quality: quality::UNCOMMON,
            required_reputation_rank: 3,
            ..BotItemPrototype::default()
        };
        assert!(!is_worth_buying_from_vendor_to_resell(
            &rep_gated, 0, false, false
        ));
    }

    #[test]
    fn vendor_flip_buys_when_the_ah_median_beats_the_buy_price() {
        // A white item the AH median values above 110% of its vendor buy price.
        let item = BotItemPrototype {
            quality: crate::itempool::rarity::quality::NORMAL,
            buy_price: 100,
            ..BotItemPrototype::default()
        };
        // median 200 > 110 → worth it; median 100 < 110 → falls through to quality (white → no).
        assert!(is_worth_buying_from_vendor_to_resell(
            &item, 200, false, false
        ));
        assert!(!is_worth_buying_from_vendor_to_resell(
            &item, 100, false, false
        ));
    }

    #[test]
    fn bind_on_pickup_is_never_worth_auctioning() {
        use crate::itempool::equip_filter::item_class;
        use crate::itempool::rarity::quality;
        let bop_epic = classed_proto(50, quality::EPIC, item_class::ARMOR, 0, BIND_ON_PICKUP);
        assert!(!is_more_profitable_to_sell_to_ah_than_to_vendor(
            &bop_epic, 500, false, false, false
        ));
    }

    #[test]
    fn quest_and_uncommon_plus_items_go_to_the_auction_house() {
        use crate::itempool::equip_filter::item_class;
        use crate::itempool::rarity::quality;
        let quest = classed_proto(60, quality::NORMAL, item_class::QUEST, 0, 0);
        let green = classed_proto(61, quality::UNCOMMON, item_class::WEAPON, 0, 0);
        assert!(is_more_profitable_to_sell_to_ah_than_to_vendor(
            &quest, 5, false, false, false
        ));
        assert!(is_more_profitable_to_sell_to_ah_than_to_vendor(
            &green, 100, false, false, false
        ));
    }

    #[test]
    fn white_trash_is_vendored_not_auctioned() {
        use crate::itempool::equip_filter::item_class;
        use crate::itempool::rarity::quality;
        // White weapon and grey items are vendor fodder.
        let white_weapon = classed_proto(62, quality::NORMAL, item_class::WEAPON, 0, 0);
        let grey = classed_proto(63, quality::POOR, item_class::ARMOR, 0, 0);
        assert!(!is_more_profitable_to_sell_to_ah_than_to_vendor(
            &white_weapon,
            50,
            false,
            false,
            false
        ));
        assert!(!is_more_profitable_to_sell_to_ah_than_to_vendor(
            &grey, 5, false, false, false
        ));
    }

    #[test]
    fn vendor_stocked_white_food_is_not_worth_auctioning() {
        use crate::itempool::equip_filter::item_class;
        use crate::itempool::rarity::quality;
        let food = classed_proto(
            64,
            quality::NORMAL,
            item_class::CONSUMABLE,
            consumable_sub::FOOD,
            0,
        );
        // Sold by a vendor → not worth AH; not sold → worth it.
        assert!(!is_more_profitable_to_sell_to_ah_than_to_vendor(
            &food, 30, true, false, false
        ));
        assert!(is_more_profitable_to_sell_to_ah_than_to_vendor(
            &food, 30, false, false, false
        ));
    }

    #[test]
    fn ah_deposit_is_1_point_8_times_vendor_value() {
        // sell_price 100, 1 stack → 100 × 1.8 = 180; ×3 stack → 540.
        assert_eq!(ah_deposit_cost(100, 1), 180);
        assert_eq!(ah_deposit_cost(100, 3), 540);
    }

    use crate::itempool::equip_filter::item_class;
    use playerbot_world::{BotItemProtoSpellRef, BotSpellEntryInfo};

    /// A consumable prototype of `sub_class` whose proto-spell slots carry `categories`.
    fn consumable(sub_class: u32, categories: &[u32]) -> BotItemPrototype {
        let mut spells = <[BotItemProtoSpellRef; 5]>::default();
        for (slot, &cat) in spells.iter_mut().zip(categories) {
            slot.spell_category = cat;
        }
        BotItemPrototype {
            class_id: item_class::CONSUMABLE,
            sub_class,
            spells,
            ..BotItemPrototype::default()
        }
    }

    /// A consumable prototype of `sub_class` whose proto-spell slots reference `spell_ids`.
    fn consumable_with_spells(sub_class: u32, spell_ids: &[i32]) -> BotItemPrototype {
        let mut spells = <[BotItemProtoSpellRef; 5]>::default();
        for (slot, &id) in spells.iter_mut().zip(spell_ids) {
            slot.spell_id = id;
        }
        BotItemPrototype {
            class_id: item_class::CONSUMABLE,
            sub_class,
            spells,
            ..BotItemPrototype::default()
        }
    }

    /// A spell-entry lookup that gives spell `id` the single `effect`, and nothing else.
    fn lookup_one(id: u32, effect: u32) -> impl Fn(u32) -> Option<BotSpellEntryInfo> {
        move |s| {
            (s == id).then(|| BotSpellEntryInfo {
                id,
                effect: [effect, 0, 0],
                ..BotSpellEntryInfo::default()
            })
        }
    }

    #[test]
    fn food_with_the_food_category_is_hp_food() {
        let bread = consumable(consumable_sub::FOOD, &[FOOD_CATEGORY]);
        assert!(is_hp_food_or_drink(&bread));
        assert!(!is_mana_food_or_drink(&bread));
    }

    #[test]
    fn a_drink_with_the_drink_category_is_mana_food() {
        let water = consumable(consumable_sub::CONSUMABLE, &[DRINK_CATEGORY]);
        assert!(is_mana_food_or_drink(&water));
        assert!(!is_hp_food_or_drink(&water));
    }

    #[test]
    fn an_uncategorised_consumable_is_neither_food_nor_drink() {
        let other = consumable(consumable_sub::FOOD, &[0]);
        assert!(!is_hp_food_or_drink(&other));
        assert!(!is_mana_food_or_drink(&other));
    }

    #[test]
    fn a_potion_with_a_heal_effect_is_a_healing_potion() {
        let potion = consumable_with_spells(consumable_sub::POTION, &[2345]);
        assert!(is_healing_potion(
            &potion,
            lookup_one(2345, spell_effect::HEAL)
        ));
        assert!(!is_mana_potion(
            &potion,
            lookup_one(2345, spell_effect::HEAL)
        ));
    }

    #[test]
    fn a_potion_with_an_energize_effect_is_a_mana_potion() {
        let potion = consumable_with_spells(consumable_sub::POTION, &[2345]);
        assert!(is_mana_potion(
            &potion,
            lookup_one(2345, spell_effect::ENERGIZE)
        ));
        assert!(!is_healing_potion(
            &potion,
            lookup_one(2345, spell_effect::ENERGIZE)
        ));
    }

    #[test]
    fn a_potion_with_an_unknown_spell_is_classified_by_neither() {
        // The proto references a spell id the lookup cannot resolve — skipped, like a null
        // LookupSpellInfo upstream.
        let potion = consumable_with_spells(consumable_sub::POTION, &[2345]);
        assert!(!is_healing_potion(&potion, |_| None));
        assert!(!is_mana_potion(&potion, |_| None));
    }

    #[test]
    fn a_bandage_subclass_is_a_bandage() {
        let bandage = consumable(consumable_sub::BANDAGE, &[]);
        assert!(is_bandage(&bandage));
        assert!(!is_bandage(&consumable(consumable_sub::FOOD, &[])));
    }

    #[test]
    fn non_consumable_items_are_never_food_potions_or_bandages() {
        let weapon = BotItemPrototype {
            class_id: item_class::WEAPON,
            ..BotItemPrototype::default()
        };
        assert!(!is_hp_food_or_drink(&weapon));
        assert!(!is_mana_food_or_drink(&weapon));
        assert!(!is_bandage(&weapon));
        assert!(!is_healing_potion(
            &weapon,
            lookup_one(1, spell_effect::HEAL)
        ));
    }

    #[test]
    fn a_profession_tool_is_needed_only_with_its_skill() {
        // A miner needs the pick; a non-miner does not.
        assert!(is_item_needed_for_skill(2901, |s| s == skill::MINING));
        assert!(!is_item_needed_for_skill(2901, |_| false));
    }

    #[test]
    fn the_blacksmith_hammer_serves_two_skills() {
        // Used by both blacksmithing and engineering — either grants the keep.
        assert!(is_item_needed_for_skill(5956, |s| s == skill::ENGINEERING));
        assert!(is_item_needed_for_skill(5956, |s| s == skill::BLACKSMITHING));
        assert!(!is_item_needed_for_skill(5956, |s| s == skill::MINING));
    }

    #[test]
    fn every_enchanting_rod_keys_off_enchanting() {
        for rod in [6218, 6339, 11130, 11145, 16207] {
            assert!(is_item_needed_for_skill(rod, |s| s == skill::ENCHANTING));
            assert!(!is_item_needed_for_skill(rod, |_| false));
        }
    }

    #[test]
    fn a_non_tool_item_is_never_a_skill_tool() {
        // An ordinary item is never a profession tool, even with every skill.
        assert!(!is_item_needed_for_skill(2589, |_| true));
    }

    /// A prototype of `class_id`/`sub_class` whose proto-spell slots reference `spell_ids`.
    fn proto_with_spells(
        class_id: u32,
        sub_class: u32,
        item_id: u32,
        spell_ids: &[i32],
    ) -> BotItemPrototype {
        let mut spells = <[BotItemProtoSpellRef; 5]>::default();
        for (slot, &id) in spells.iter_mut().zip(spell_ids) {
            slot.spell_id = id;
        }
        BotItemPrototype {
            class_id,
            sub_class,
            item_id,
            spells,
            ..BotItemPrototype::default()
        }
    }

    /// A spell-entry lookup giving spell `id` a `LEARN_SPELL` effect that teaches `trigger`.
    fn learn_lookup(id: u32, trigger: u32) -> impl Fn(u32) -> Option<BotSpellEntryInfo> {
        move |s| {
            (s == id).then(|| BotSpellEntryInfo {
                id,
                effect: [SPELL_EFFECT_LEARN_SPELL, 0, 0],
                effect_trigger_spell: [trigger, 0, 0],
                ..BotSpellEntryInfo::default()
            })
        }
    }

    #[test]
    fn a_recipe_with_a_slot_two_spell_teaches_it_directly() {
        // Spell slot 2 set → returned without any lookup.
        let recipe = proto_with_spells(
            item_class::RECIPE,
            recipe_sub::TAILORING_PATTERN,
            7,
            &[0, 0, 555],
        );
        assert_eq!(get_recipe_spell(&recipe, |_| None), 555);
    }

    #[test]
    fn a_recipe_learn_wrapper_resolves_through_its_trigger() {
        // No slot-2 spell; slot 0 is a LEARN_SPELL wrapper teaching 777.
        let recipe =
            proto_with_spells(item_class::RECIPE, recipe_sub::TAILORING_PATTERN, 7, &[100]);
        assert_eq!(get_recipe_spell(&recipe, learn_lookup(100, 777)), 777);
    }

    #[test]
    fn an_unresolvable_recipe_spell_yields_no_recipe() {
        let recipe =
            proto_with_spells(item_class::RECIPE, recipe_sub::TAILORING_PATTERN, 7, &[100]);
        assert_eq!(get_recipe_spell(&recipe, |_| None), 0);
        // A recipe with no spells at all has no taught spell either.
        let blank = proto_with_spells(item_class::RECIPE, recipe_sub::TAILORING_PATTERN, 7, &[]);
        assert_eq!(get_recipe_spell(&blank, |_| None), 0);
    }

    #[test]
    fn a_reagent_is_useful_only_to_a_skill_that_consumes_it() {
        let cloth = proto_with_spells(item_class::TRADE_GOODS, 0, 2589, &[]);
        // A tailor whose tailoring uses this cloth wants it.
        assert!(is_item_useful_for_skill(
            &cloth,
            |s| s == skill::TAILORING,
            |item, s| item == 2589 && s == skill::TAILORING,
            |_| false,
            |_| None,
        ));
        // Having the skill but it not consuming the item → not useful.
        assert!(!is_item_useful_for_skill(
            &cloth,
            |s| s == skill::TAILORING,
            |_, _| false,
            |_| false,
            |_| None,
        ));
    }

    #[test]
    fn an_unknown_usable_recipe_is_useful_until_learned() {
        let pattern = proto_with_spells(
            item_class::RECIPE,
            recipe_sub::LEATHERWORKING_PATTERN,
            8,
            &[0, 0, 900],
        );
        // Leatherworker who does not know spell 900 → useful.
        assert!(is_item_useful_for_skill(
            &pattern,
            |s| s == skill::LEATHERWORKING,
            |_, _| false,
            |spell| spell != 900,
            |_| None,
        ));
        // Already knows spell 900 → not useful.
        assert!(!is_item_useful_for_skill(
            &pattern,
            |s| s == skill::LEATHERWORKING,
            |_, _| false,
            |spell| spell == 900,
            |_| None,
        ));
        // Not a leatherworker → not useful.
        assert!(!is_item_useful_for_skill(
            &pattern,
            |_| false,
            |_, _| false,
            |_| false,
            |_| None,
        ));
    }

    /// A `CREATE_ITEM` spell that crafts `crafted` from the given `(reagent, count)` list.
    fn craft_spell(crafted: u32, reagents: &[(u32, u32)]) -> BotSpellEntryInfo {
        let mut reagent = [0u32; 8];
        let mut reagent_count = [0u32; 8];
        for ((slot, cnt), &(id, count)) in reagent
            .iter_mut()
            .zip(reagent_count.iter_mut())
            .zip(reagents)
        {
            *slot = id;
            *cnt = count;
        }
        BotSpellEntryInfo {
            effect: [SPELL_EFFECT_CREATE_ITEM, 0, 0],
            effect_item_type: [crafted, 0, 0],
            reagent,
            reagent_count,
            ..BotSpellEntryInfo::default()
        }
    }

    #[test]
    fn a_recipe_below_grey_still_gives_a_skill_up() {
        // Skill 100, recipe yellow 75 / gray 150, max 300 → below gray → trains.
        assert!(spell_gives_skill_up(
            Some((75, 150)),
            100,
            300,
            SkillChances::default()
        ));
        // At/above gray (160 ≥ 150) → grey chance 0 → no skill-up.
        assert!(!spell_gives_skill_up(
            Some((75, 150)),
            160,
            300,
            SkillChances::default()
        ));
        // Skill already maxed → no skill-up.
        assert!(!spell_gives_skill_up(
            Some((75, 150)),
            300,
            300,
            SkillChances::default()
        ));
        // Spell trains no skill → never.
        assert!(!spell_gives_skill_up(None, 0, 0, SkillChances::default()));
    }

    #[test]
    fn craft_economy_rank_puts_other_profession_goods_first() {
        use crate::itempool::equip_filter::item_class;

        // A spell that crafts item 100 (a trade good) ranks before one that crafts 200 (a weapon
        // the bot keeps for itself), so a stable sort by rank crafts the economy good first.
        let trade_good = craft_spell(100, &[]);
        let finished_gear = craft_spell(200, &[]);
        let reagent = craft_spell(300, &[]);
        let class_of = |item: u32| match item {
            100 => item_class::TRADE_GOODS,
            200 => item_class::WEAPON,
            300 => item_class::REAGENT,
            _ => 0,
        };

        assert_eq!(craft_economy_rank(&trade_good, class_of), 0);
        assert_eq!(craft_economy_rank(&reagent, class_of), 0);
        assert_eq!(craft_economy_rank(&finished_gear, class_of), 1);

        // A spell whose product class is unknown is treated as a non-economy good (ranks last).
        let unknown = craft_spell(999, &[]);
        assert_eq!(craft_economy_rank(&unknown, class_of), 1);
    }

    #[test]
    fn bot_craft_spells_keeps_only_item_creators() {
        let create = craft_spell(818, &[(2840, 1)]); // makes an item
        let other = BotSpellEntryInfo {
            effect: [10, 0, 0], // not CREATE_ITEM
            ..BotSpellEntryInfo::default()
        };
        let lookup = move |id: u32| match id {
            10 => Some(create.clone()),
            20 => Some(other.clone()),
            _ => None,
        };
        assert_eq!(bot_craft_spells(&[10, 20, 30], lookup), vec![10]);
    }

    #[test]
    fn has_reagents_for_is_the_limiting_reagent() {
        // Needs 2× item 100 and 1× item 200.
        let spell = craft_spell(818, &[(100, 2), (200, 1)]);
        // Holds 10× 100 and 3× 200 → min(10/2, 3/1) = 3 crafts.
        assert_eq!(
            has_reagents_for(&spell, false, |id| match id {
                100 => 10,
                200 => 3,
                _ => 0,
            }),
            3
        );
        // Short on item 200 → 0 crafts.
        assert_eq!(
            has_reagents_for(&spell, false, |id| if id == 100 { 10 } else { 0 }),
            0
        );
        // The item cheat makes reagents free.
        assert_eq!(has_reagents_for(&spell, true, |_| 0), 1);
    }

    #[test]
    fn should_craft_when_it_trains_or_makes_a_wanted_item() {
        let spell = craft_spell(818, &[(100, 1)]);
        // Trains a skill → craft regardless of the result's usage.
        assert!(should_craft_spell(true, &spell, false, |_| ItemUsage::None));
        // No skill-up, but the result is an equip upgrade → craft.
        assert!(should_craft_spell(false, &spell, false, |_| {
            ItemUsage::Equip
        }));
        // No skill-up and the result is junk → do not craft.
        assert!(!should_craft_spell(false, &spell, false, |_| {
            ItemUsage::None
        }));
        // A vendor-tier result is worth crafting only when not cheating on items.
        assert!(should_craft_spell(false, &spell, false, |_| {
            ItemUsage::Vendor
        }));
        assert!(!should_craft_spell(false, &spell, true, |_| {
            ItemUsage::Vendor
        }));
    }

    #[test]
    fn an_item_is_needed_for_a_craft_it_gates_and_is_worth_doing() {
        let spells = [10u32];
        let spell = craft_spell(818, &[(100, 2), (200, 1)]);
        let lookup = |id: u32| (id == 10).then(|| spell.clone());

        // Item 100 is a reagent, the craft is worth doing → needed.
        assert!(is_item_needed_for_usefull_craft(
            100,
            &spells,
            lookup,
            |_| 99,
            false,
            |_| true,
        ));
        // Same, but the craft is not worth doing → not needed.
        assert!(!is_item_needed_for_usefull_craft(
            100,
            &spells,
            lookup,
            |_| 99,
            false,
            |_| false,
        ));
        // An item that is not a reagent of any craft → not needed.
        assert!(!is_item_needed_for_usefull_craft(
            999,
            &spells,
            lookup,
            |_| 99,
            false,
            |_| true,
        ));
    }

    #[test]
    fn gear_a_few_levels_off_is_for_the_bank() {
        let gear = BotItemPrototype {
            item_id: 1,
            quality: 2,
            inventory_type: 5,
            required_level: 15,
            allowable_class: -1,
            allowable_race: -1,
            ..Default::default()
        };
        let no_skill = |_| false;
        assert!(is_for_the_bank(&gear, 1, 1, 10, false, false, no_skill));
        // Usable now, or more than 10 levels off, or bind-on-pickup: not for the bank.
        assert!(!is_for_the_bank(&gear, 1, 1, 10, true, false, no_skill));
        assert!(!is_for_the_bank(&gear, 1, 1, 4, false, false, no_skill));
        let bop = BotItemPrototype {
            bonding: 1,
            ..gear.clone()
        };
        assert!(!is_for_the_bank(&bop, 1, 1, 10, false, false, no_skill));
    }

    #[test]
    fn check_all_reagents_requires_the_other_reagents_in_hand() {
        let spells = [10u32];
        let spell = craft_spell(818, &[(100, 2), (200, 5)]);
        let lookup = |id: u32| (id == 10).then(|| spell.clone());

        // Asking about item 100 with the OTHER reagent (200) absent → not imminent → not needed.
        assert!(!is_item_needed_for_usefull_craft(
            100,
            &spells,
            lookup,
            |id| if id == 200 { 0 } else { 99 },
            true,
            |_| true,
        ));
        // With the other reagent in hand → needed.
        assert!(is_item_needed_for_usefull_craft(
            100,
            &spells,
            lookup,
            |_| 99,
            true,
            |_| true,
        ));
    }

    #[test]
    fn an_item_is_needed_for_a_quest_until_enough_are_held() {
        // Quest wants 5× item 100.
        let reqs = [(100u32, 5u32)];
        // Holding 2 of 5 → still needed.
        assert!(is_needed_for_quest(100, &reqs, |_| 2, false));
        // Holding all 5 → no longer needed (inventory satisfies it).
        assert!(!is_needed_for_quest(100, &reqs, |_| 5, false));
        // ignore_inventory → needed regardless of how many are held.
        assert!(is_needed_for_quest(100, &reqs, |_| 50, true));
    }

    #[test]
    fn an_item_not_on_any_objective_is_not_a_quest_item() {
        let reqs = [(100u32, 5u32)];
        assert!(!is_needed_for_quest(200, &reqs, |_| 0, false));
        // A zero item id is never a quest item.
        assert!(!is_needed_for_quest(0, &reqs, |_| 0, true));
    }

    #[test]
    fn a_base_item_satisfies_an_objective_for_its_crafted_form() {
        // The objective wants the Runebladed Sword (38631); the Battle-worn Sword (38607) it is made
        // from also counts.
        let reqs = [(38631u32, 1u32)];
        assert!(is_needed_for_quest(38607, &reqs, |_| 0, false));
    }

    /// A disenchantable green weapon/armor with the given bonding and buy price.
    fn disenchantable(bonding: u32, buy_price: i32) -> BotItemPrototype {
        use crate::itempool::rarity::quality;
        BotItemPrototype {
            class_id: item_class::WEAPON,
            quality: quality::UNCOMMON,
            bonding,
            disenchant_id: 42,
            buy_price,
            ..BotItemPrototype::default()
        }
    }

    #[test]
    fn a_fresh_green_is_disenchanted_by_an_enchanter() {
        let green = disenchantable(0, 100);
        // Not yet in bags (has_item = false) → disenchant regardless of budget.
        assert_eq!(
            classify_disenchant(&green, true, false, true, 0),
            Some(ItemUsage::Disenchant)
        );
        // A non-enchanter never disenchants.
        assert_eq!(classify_disenchant(&green, false, false, true, 0), None);
    }

    #[test]
    fn bop_white_and_non_disenchantable_items_are_not_disenchanted() {
        use crate::itempool::rarity::quality;
        // Bind-on-pickup is excluded.
        let bop = disenchantable(BIND_ON_PICKUP, 100);
        assert_eq!(classify_disenchant(&bop, true, false, true, 0), None);
        // White quality is below the uncommon floor.
        let white = BotItemPrototype {
            quality: quality::NORMAL,
            ..disenchantable(0, 100)
        };
        assert_eq!(classify_disenchant(&white, true, false, true, 0), None);
        // No disenchant loot → not disenchantable.
        let no_de = BotItemPrototype {
            disenchant_id: 0,
            ..disenchantable(0, 100)
        };
        assert_eq!(classify_disenchant(&no_de, true, false, true, 0), None);
    }

    #[test]
    fn a_held_item_needs_budget_for_a_random_bot_to_disenchant() {
        let green = disenchantable(0, 100);
        // Random bot already holding it: only disenchants with budget over the buy price.
        assert_eq!(classify_disenchant(&green, true, true, true, 50), None);
        assert_eq!(
            classify_disenchant(&green, true, true, true, 150),
            Some(ItemUsage::Disenchant)
        );
        // A non-random bot disenchants its held green regardless of budget.
        assert_eq!(
            classify_disenchant(&green, true, true, false, 0),
            Some(ItemUsage::Disenchant)
        );
    }

    #[test]
    fn current_stacks_is_count_over_max_stack() {
        assert!((current_stacks(10, 20) - 0.5).abs() < f32::EPSILON);
        assert!((current_stacks(40, 20) - 2.0).abs() < f32::EPSILON);
        // A zero max stack is treated as 1 (never divides by zero).
        assert!((current_stacks(3, 0) - 3.0).abs() < f32::EPSILON);
    }

    #[test]
    fn spells_using_item_counts_consuming_spells() {
        // Spell 10 uses reagent 100; spell 20 uses 200.
        let s10 = craft_spell(0, &[(100, 1)]);
        let s20 = craft_spell(0, &[(200, 1)]);
        let lookup = move |id: u32| match id {
            10 => Some(s10.clone()),
            20 => Some(s20.clone()),
            _ => None,
        };
        assert_eq!(spells_using_item(100, &[10, 20], &lookup), 1);
        assert_eq!(spells_using_item(300, &[10, 20], &lookup), 0);
        // Item id 0 never matches empty reagent slots.
        assert_eq!(spells_using_item(0, &[10, 20], &lookup), 0);
    }

    #[test]
    fn a_consumed_reagent_is_used_up_to_one_stack_then_kept() {
        let reagent = BotItemPrototype {
            item_id: 100,
            class_id: item_class::REAGENT,
            ..BotItemPrototype::default()
        };
        let spell = craft_spell(0, &[(100, 1)]);
        let lookup = |id: u32| (id == 10).then(|| spell.clone());
        // Below one stack (5/20) → buy more (Use).
        assert_eq!(
            classify_reagent_use(&reagent, &[10], lookup, 5, 20),
            Some(ItemUsage::Use)
        );
        // Between one and two stacks (25/20) → keep.
        assert_eq!(
            classify_reagent_use(&reagent, &[10], lookup, 25, 20),
            Some(ItemUsage::Keep)
        );
        // Two or more stacks → fall through.
        assert_eq!(classify_reagent_use(&reagent, &[10], lookup, 40, 20), None);
    }

    #[test]
    fn a_reagent_no_spell_consumes_is_not_a_use_item() {
        let reagent = BotItemPrototype {
            item_id: 999,
            class_id: item_class::REAGENT,
            ..BotItemPrototype::default()
        };
        assert_eq!(classify_reagent_use(&reagent, &[], |_| None, 0, 20), None);
    }

    /// A consumable usable by everyone, with the given requirements.
    fn usable_consumable(
        required_level: u32,
        required_skill: u32,
        required_rank: u32,
    ) -> BotItemPrototype {
        BotItemPrototype {
            class_id: item_class::CONSUMABLE,
            allowable_class: -1,
            allowable_race: -1,
            required_level,
            required_skill,
            required_skill_rank: required_rank,
            ..BotItemPrototype::default()
        }
    }

    #[test]
    fn an_unrestricted_consumable_is_usable() {
        let potion = usable_consumable(0, 0, 0);
        assert!(bot_can_use_item(
            &potion,
            1,
            1,
            60,
            |_| true,
            |_| 300,
            |_| true
        ));
    }

    #[test]
    fn the_wrong_class_or_low_level_cannot_use_it() {
        // Allowed only to class 1 (warrior).
        let warrior_only = BotItemPrototype {
            allowable_class: 1 << (1 - 1),
            ..usable_consumable(0, 0, 0)
        };
        assert!(bot_can_use_item(
            &warrior_only,
            1,
            1,
            60,
            |_| true,
            |_| 0,
            |_| true
        ));
        // A mage (class 8) cannot.
        assert!(!bot_can_use_item(
            &warrior_only,
            8,
            1,
            60,
            |_| true,
            |_| 0,
            |_| true
        ));
        // Level gate.
        let high = usable_consumable(40, 0, 0);
        assert!(!bot_can_use_item(
            &high,
            1,
            1,
            30,
            |_| true,
            |_| 0,
            |_| true
        ));
        assert!(bot_can_use_item(&high, 1, 1, 40, |_| true, |_| 0, |_| true));
    }

    #[test]
    fn a_required_skill_must_be_trained_to_rank() {
        // Needs skill 333 (enchanting) at rank 100.
        let scroll = usable_consumable(0, 333, 100);
        // Not trained → no.
        assert!(!bot_can_use_item(
            &scroll,
            1,
            1,
            60,
            |_| false,
            |_| 0,
            |_| true
        ));
        // Trained but below rank → no.
        assert!(!bot_can_use_item(
            &scroll,
            1,
            1,
            60,
            |s| s == 333,
            |_| 50,
            |_| true
        ));
        // Trained to rank → yes.
        assert!(bot_can_use_item(
            &scroll,
            1,
            1,
            60,
            |s| s == 333,
            |_| 150,
            |_| true
        ));
    }

    #[test]
    fn a_weapon_needs_its_proficiency_trained() {
        use crate::itempool::equip_filter::item_class;
        // A sword (class 2 / subclass 7 → skill 43) usable by all.
        let sword = BotItemPrototype {
            class_id: item_class::WEAPON,
            sub_class: 7,
            allowable_class: -1,
            allowable_race: -1,
            ..BotItemPrototype::default()
        };
        // Knows sword (43) → usable.
        assert!(bot_can_use_item(
            &sword,
            1,
            1,
            60,
            |s| s == 43,
            |_| 0,
            |_| true
        ));
        // Lacks the sword proficiency → not usable.
        assert!(!bot_can_use_item(
            &sword,
            1,
            1,
            60,
            |_| false,
            |_| 0,
            |_| true
        ));
    }

    use crate::itempool::equip_filter::class;
    use playerbot_world::BotInventoryItem;

    /// A level-`lvl` food (HP food category) carried in a `max`-size stack.
    fn food_proto(item_id: u32, lvl: u32) -> BotItemPrototype {
        let mut spells = <[BotItemProtoSpellRef; 5]>::default();
        spells[0].spell_category = FOOD_CATEGORY;
        BotItemPrototype {
            item_id,
            class_id: item_class::CONSUMABLE,
            sub_class: consumable_sub::FOOD,
            item_level: lvl,
            required_level: lvl,
            spells,
            ..BotItemPrototype::default()
        }
    }

    fn drink_proto(item_id: u32, lvl: u32) -> BotItemPrototype {
        let mut spells = <[BotItemProtoSpellRef; 5]>::default();
        spells[0].spell_category = DRINK_CATEGORY;
        BotItemPrototype {
            item_id,
            class_id: item_class::CONSUMABLE,
            sub_class: consumable_sub::FOOD,
            item_level: lvl,
            required_level: lvl,
            spells,
            ..BotItemPrototype::default()
        }
    }

    fn inv(item_id: u32, count: u32) -> BotInventoryItem {
        BotInventoryItem {
            item_id,
            count,
            ..BotInventoryItem::default()
        }
    }

    #[test]
    fn an_appropriate_food_with_none_held_is_bought() {
        let bread = food_proto(117, 5);
        assert_eq!(
            classify_consumable_use(
                &bread,
                class::WARRIOR,
                5,
                false,
                true,
                false,
                |_| None,
                &[],
                |_| None,
                |_| 0,
                |_| 20,
            ),
            Some(ItemUsage::Use)
        );
    }

    #[test]
    fn holding_two_stacks_of_food_means_no_more_is_needed() {
        let bread = food_proto(117, 5);
        // 40 held / 20 max = 2 stacks → fall through.
        assert_eq!(
            classify_consumable_use(
                &bread,
                class::WARRIOR,
                5,
                false,
                true,
                false,
                |_| None,
                &[],
                |_| None,
                |id| if id == 117 { 40 } else { 0 },
                |_| 20,
            ),
            None
        );
    }

    #[test]
    fn a_better_food_already_held_suppresses_the_lesser_one() {
        // Candidate is item-level 5; the bot holds a full stack of a better (ilvl 10) food.
        let bread = food_proto(117, 5);
        let better = food_proto(200, 10);
        let inventory = [inv(200, 20)];
        assert_eq!(
            classify_consumable_use(
                &bread,
                class::WARRIOR,
                5,
                false,
                true,
                false,
                |_| None,
                &inventory,
                move |id| (id == 200).then(|| better.clone()),
                |id| if id == 200 { 20 } else { 0 },
                |_| 20,
            ),
            None
        );
    }

    #[test]
    fn a_mana_drink_only_matters_to_mana_users() {
        let water = drink_proto(159, 5);
        // Warrior (no mana) → not appropriate.
        assert_eq!(
            classify_consumable_use(
                &water,
                class::WARRIOR,
                5,
                false,
                true,
                false,
                |_| None,
                &[],
                |_| None,
                |_| 0,
                |_| 20,
            ),
            None
        );
        // Mage with mana → wants it.
        assert_eq!(
            classify_consumable_use(
                &water,
                class::MAGE,
                5,
                true,
                true,
                false,
                |_| None,
                &[],
                |_| None,
                |_| 0,
                |_| 20,
            ),
            Some(ItemUsage::Use)
        );
    }

    #[test]
    fn bandages_are_only_for_non_healers() {
        let bandage = BotItemPrototype {
            item_id: 1251,
            class_id: item_class::CONSUMABLE,
            sub_class: consumable_sub::BANDAGE,
            item_level: 5,
            required_level: 5,
            ..BotItemPrototype::default()
        };
        // Priest (healer) ignores bandages.
        assert_eq!(
            classify_consumable_use(
                &bandage,
                class::PRIEST,
                5,
                true,
                true,
                false,
                |_| None,
                &[],
                |_| None,
                |_| 0,
                |_| 20,
            ),
            None
        );
        // Rogue (non-healer) carries them.
        assert_eq!(
            classify_consumable_use(
                &bandage,
                class::ROGUE,
                5,
                false,
                true,
                false,
                |_| None,
                &[],
                |_| None,
                |_| 0,
                |_| 20,
            ),
            Some(ItemUsage::Use)
        );
    }

    #[test]
    fn an_unusable_consumable_is_not_a_use_item() {
        let bread = food_proto(117, 5);
        // can_use = false → never USE.
        assert_eq!(
            classify_consumable_use(
                &bread,
                class::WARRIOR,
                5,
                false,
                false,
                false,
                |_| None,
                &[],
                |_| None,
                |_| 0,
                |_| 20,
            ),
            None
        );
    }

    #[test]
    fn the_hearthstone_is_always_kept() {
        assert_eq!(
            classify_early_keep(ITEM_HEARTHSTONE, class::MAGE, 0.0),
            Some(ItemUsage::Keep)
        );
        assert_eq!(
            classify_early_keep(ITEM_SCOURGESTONE, class::WARRIOR, 0.0),
            Some(ItemUsage::Keep)
        );
        assert_eq!(classify_early_keep(2589, class::WARRIOR, 0.0), None);
    }

    #[test]
    fn a_warlock_keeps_up_to_ten_stacks_of_soul_shards() {
        // ≤ 10 stacks → keep.
        assert_eq!(
            classify_early_keep(ITEM_SOUL_SHARD, class::WARLOCK, 8.0),
            Some(ItemUsage::Keep)
        );
        // > 10 stacks → no special keep (sell the surplus).
        assert_eq!(
            classify_early_keep(ITEM_SOUL_SHARD, class::WARLOCK, 12.0),
            None
        );
        // A non-warlock has no soul-shard keep.
        assert_eq!(
            classify_early_keep(ITEM_SOUL_SHARD, class::PRIEST, 1.0),
            None
        );
    }

    #[test]
    fn epics_are_kept_only_when_saved_and_not_a_random_bot() {
        use crate::itempool::rarity::quality;
        let epic = BotItemPrototype {
            quality: quality::EPIC,
            ..BotItemPrototype::default()
        };
        // Saved + not a random bot → keep.
        assert_eq!(
            classify_late_keep(&epic, class::WARRIOR, 60, false, true),
            Some(ItemUsage::Keep)
        );
        // Random bot → not kept (random bots churn epics).
        assert_eq!(
            classify_late_keep(&epic, class::WARRIOR, 60, true, true),
            None
        );
        // Save-epics off → not kept.
        assert_eq!(
            classify_late_keep(&epic, class::WARRIOR, 60, false, false),
            None
        );
    }

    #[test]
    fn a_max_level_class_consumable_is_used() {
        // A rogue poison (allowable_class == ROGUE) at level 60 within six required levels.
        let poison = BotItemPrototype {
            class_id: item_class::CONSUMABLE,
            allowable_class: i32::from(class::ROGUE),
            required_level: 55,
            ..BotItemPrototype::default()
        };
        assert_eq!(
            classify_late_keep(&poison, class::ROGUE, 60, true, false),
            Some(ItemUsage::Use)
        );
        // Below the cap → no special use.
        assert_eq!(
            classify_late_keep(&poison, class::ROGUE, 59, true, false),
            None
        );
    }

    /// A ground-mount spell entry granting `speed`% mounted speed.
    fn mount_spell_info(speed: i32) -> BotSpellEntryInfo {
        BotSpellEntryInfo {
            effect_apply_aura_name: [SPELL_AURA_MOUNTED, SPELL_AURA_MOD_INCREASE_MOUNTED_SPEED, 0],
            effect_base_points: [0, speed, 0],
            ..BotSpellEntryInfo::default()
        }
    }

    #[test]
    fn mount_speed_reads_the_mounted_speed_aura() {
        let lookup = |id: u32| (id == 500).then(|| mount_spell_info(60));
        assert_eq!(mount_speed(500, lookup, false), 60);
        // No flying on vanilla.
        assert_eq!(mount_speed(500, lookup, true), 0);
        // A non-mount spell grants no speed.
        assert_eq!(
            mount_speed(999, |_| Some(BotSpellEntryInfo::default()), false),
            0
        );
        // Hard-coded travel form (requires the spell to exist).
        assert_eq!(
            mount_speed(783, |_| Some(BotSpellEntryInfo::default()), false),
            39
        );
    }

    #[test]
    fn get_mount_spell_finds_the_taught_mount() {
        let mount_item = proto_with_spells(item_class::MISC, 0, 5872, &[0, 500]);
        let lookup = |id: u32| (id == 500).then(|| mount_spell_info(60));
        assert_eq!(get_mount_spell(&mount_item, lookup), 500);
        // A non-mount item teaches no mount spell.
        let plain = proto_with_spells(item_class::MISC, 0, 1, &[999]);
        assert_eq!(get_mount_spell(&plain, |_| None), 0);
    }

    #[test]
    fn the_first_mount_is_equipped_a_slower_one_is_not() {
        let lookup = |id: u32| match id {
            500 => Some(mount_spell_info(60)),
            600 => Some(mount_spell_info(100)),
            _ => None,
        };
        // No mounts owned → equip.
        assert_eq!(
            classify_mount(500, true, lookup, &[]),
            Some(ItemUsage::Equip)
        );
        // Owns a 100% mount; the 60% item is not better → fall through.
        assert_eq!(classify_mount(500, true, lookup, &[(100, 0)]), None);
        // Owns only a 60% mount; the 100% item is better → equip.
        assert_eq!(
            classify_mount(600, true, lookup, &[(60, 0)]),
            Some(ItemUsage::Equip)
        );
        // Owns the same 60% speed → keep (a spare).
        assert_eq!(
            classify_mount(500, true, lookup, &[(60, 0)]),
            Some(ItemUsage::Keep)
        );
        // Cannot use it → not a mount decision.
        assert_eq!(classify_mount(500, false, lookup, &[]), None);
    }

    /// An arrow stack (projectile / arrow subclass).
    fn arrow(item_id: u32) -> BotItemPrototype {
        BotItemPrototype {
            item_id,
            class_id: item_class::PROJECTILE,
            sub_class: ammo_sub::ARROW,
            ..BotItemPrototype::default()
        }
    }

    #[test]
    fn unloaded_ammo_in_bags_is_loaded() {
        let arrows = arrow(2512);
        // Warrior with a bow, no ammo loaded, holds these arrows → equip.
        assert_eq!(
            classify_ammo(
                &arrows,
                class::WARRIOR,
                true,
                ammo_sub::WEAPON_BOW,
                0,
                true,
                0.0,
                0.0,
                false,
            ),
            Some(ItemUsage::Equip)
        );
    }

    #[test]
    fn ammo_is_bought_up_to_the_class_reserve() {
        let arrows = arrow(2512);
        // Loaded arrows, no better, half a stack → below the warrior reserve of 2 → buy.
        assert_eq!(
            classify_ammo(
                &arrows,
                class::WARRIOR,
                true,
                ammo_sub::WEAPON_BOW,
                2512,
                true,
                0.0,
                0.5,
                false,
            ),
            Some(ItemUsage::Ammo)
        );
        // Just above the reserve (2.5 of 2..3) → keep.
        assert_eq!(
            classify_ammo(
                &arrows,
                class::WARRIOR,
                true,
                ammo_sub::WEAPON_BOW,
                2512,
                true,
                0.0,
                2.5,
                false,
            ),
            Some(ItemUsage::Keep)
        );
    }

    #[test]
    fn the_wrong_ammo_type_or_class_is_ignored() {
        let arrows = arrow(2512);
        // A gun needs bullets, not arrows → no match.
        assert_eq!(
            classify_ammo(
                &arrows,
                class::WARRIOR,
                true,
                ammo_sub::WEAPON_GUN,
                0,
                true,
                0.0,
                0.0,
                false,
            ),
            None
        );
        // A mage does not use ammo.
        assert_eq!(
            classify_ammo(
                &arrows,
                class::MAGE,
                true,
                ammo_sub::WEAPON_BOW,
                0,
                true,
                0.0,
                0.0,
                false,
            ),
            None
        );
    }

    #[test]
    fn no_force_falls_through() {
        assert_eq!(
            classify_force(ForceItemUsage::None, ItemUsage::None, true, true),
            None
        );
    }

    #[test]
    fn forced_need_and_greed_win_immediately() {
        assert_eq!(
            classify_force(ForceItemUsage::Need, ItemUsage::None, false, false),
            Some(ItemUsage::ForceNeed)
        );
        assert_eq!(
            classify_force(ForceItemUsage::Greed, ItemUsage::None, false, false),
            Some(ItemUsage::ForceGreed)
        );
    }

    #[test]
    fn forced_keep_yields_the_equip_verdict_or_keep() {
        // An equip-worthy item under force-keep keeps its equip verdict.
        assert_eq!(
            classify_force(ForceItemUsage::Keep, ItemUsage::Equip, true, true),
            Some(ItemUsage::Equip)
        );
        // Otherwise it is kept.
        assert_eq!(
            classify_force(ForceItemUsage::Keep, ItemUsage::None, true, true),
            Some(ItemUsage::Keep)
        );
    }

    #[test]
    fn forced_equip_falls_back_to_equip_only_when_usable() {
        // Equip verdict passes through.
        assert_eq!(
            classify_force(ForceItemUsage::Equip, ItemUsage::BadEquip, true, true),
            Some(ItemUsage::BadEquip)
        );
        // Not an equip verdict but usable + equippable → forced equip.
        assert_eq!(
            classify_force(ForceItemUsage::Equip, ItemUsage::None, true, true),
            Some(ItemUsage::Equip)
        );
        // Usable check fails → kept instead.
        assert_eq!(
            classify_force(ForceItemUsage::Equip, ItemUsage::None, false, true),
            Some(ItemUsage::Keep)
        );
    }

    #[test]
    fn forced_bag_is_kept() {
        assert_eq!(
            classify_force(ForceItemUsage::Bag, ItemUsage::Equip, true, true),
            Some(ItemUsage::Keep)
        );
    }

    /// `SkillArmInputs` with everything off and the given stack count.
    fn skill_inputs(stacks: f32) -> SkillArmInputs {
        SkillArmInputs {
            has_master: false,
            useful_for_skill: false,
            needed_for_skill: false,
            needed_for_craft: false,
            recipe_known: false,
            recipe_can_use: false,
            stacks,
            cheat_item: false,
        }
    }

    #[test]
    fn a_master_bot_stocks_useful_and_needed_skill_items() {
        // Useful profession material → buy.
        let useful = SkillArmInputs {
            has_master: true,
            useful_for_skill: true,
            ..skill_inputs(0.0)
        };
        assert_eq!(
            classify_skill(item_class::TRADE_GOODS, useful),
            Some(ItemUsage::Skill)
        );
        // A needed tool: buy below a stack, keep at one, ignore above.
        let tool = |stacks| SkillArmInputs {
            has_master: true,
            needed_for_skill: true,
            ..skill_inputs(stacks)
        };
        assert_eq!(
            classify_skill(item_class::MISC, tool(0.0)),
            Some(ItemUsage::Skill)
        );
        assert_eq!(
            classify_skill(item_class::MISC, tool(1.0)),
            Some(ItemUsage::Keep)
        );
        assert_eq!(classify_skill(item_class::MISC, tool(2.0)), None);
    }

    #[test]
    fn an_autonomous_bot_stocks_craft_reagents() {
        let reagent = SkillArmInputs {
            needed_for_craft: true,
            ..skill_inputs(0.0)
        };
        assert_eq!(
            classify_skill(item_class::TRADE_GOODS, reagent),
            Some(ItemUsage::Skill)
        );
        // The item cheat suppresses reagent stocking.
        let cheating = SkillArmInputs {
            needed_for_craft: true,
            cheat_item: true,
            ..skill_inputs(0.0)
        };
        assert_eq!(classify_skill(item_class::TRADE_GOODS, cheating), None);
    }

    #[test]
    fn only_one_learnable_recipe_is_bought() {
        let recipe = |stacks| SkillArmInputs {
            recipe_can_use: true,
            recipe_known: false,
            ..skill_inputs(stacks)
        };
        // None held → buy one.
        assert_eq!(
            classify_skill(item_class::RECIPE, recipe(0.0)),
            Some(ItemUsage::Skill)
        );
        // Already holding one → keep, never buy a second.
        assert_eq!(
            classify_skill(item_class::RECIPE, recipe(1.0)),
            Some(ItemUsage::Keep)
        );
        // Already known → not wanted.
        let known = SkillArmInputs {
            recipe_can_use: true,
            recipe_known: true,
            ..skill_inputs(0.0)
        };
        assert_eq!(classify_skill(item_class::RECIPE, known), None);
    }

    #[test]
    fn an_unwanted_skill_item_falls_through() {
        assert_eq!(
            classify_skill(item_class::TRADE_GOODS, skill_inputs(0.0)),
            None
        );
    }

    /// A vendorable item with the given sell price (stackable 1, no bonding).
    fn vendorable(sell_price: u32) -> BotItemPrototype {
        BotItemPrototype {
            sell_price,
            stackable: 1,
            ..BotItemPrototype::default()
        }
    }

    fn vendor_inputs() -> VendorAhInputs {
        VendorAhInputs {
            has_master: false,
            money: 1000,
            bag_space_pct: 50,
            ah_money: 10_000,
            more_profitable_on_ah: true,
            has_item: false,
            count: 1,
            soulbound: false,
            repair_cost: 0,
            base_value: 1000,
            sell_multiplier: 2.0,
        }
    }

    #[test]
    fn a_profitable_unseen_drop_goes_to_the_auction_house() {
        assert_eq!(
            classify_vendor_or_ah(&vendorable(100), vendor_inputs()),
            ItemUsage::Ah
        );
    }

    #[test]
    fn a_valueless_item_is_not_looted() {
        // No vendor price → None.
        assert_eq!(
            classify_vendor_or_ah(&vendorable(0), vendor_inputs()),
            ItemUsage::None
        );
        // A rich bot ignores a cheap item below its loot floor and markup threshold.
        let rich = VendorAhInputs {
            money: 200_000_000,
            ..vendor_inputs()
        };
        assert_eq!(
            classify_vendor_or_ah(&vendorable(100), rich),
            ItemUsage::None
        );
    }

    #[test]
    fn an_item_better_vendored_is_vendored() {
        let vendor = VendorAhInputs {
            more_profitable_on_ah: false,
            ..vendor_inputs()
        };
        assert_eq!(
            classify_vendor_or_ah(&vendorable(100), vendor),
            ItemUsage::Vendor
        );
    }

    #[test]
    fn a_soulbound_boe_cannot_be_auctioned() {
        let boe = BotItemPrototype {
            bonding: BIND_ON_EQUIP,
            ..vendorable(100)
        };
        let held_bound = VendorAhInputs {
            has_item: true,
            soulbound: true,
            ..vendor_inputs()
        };
        assert_eq!(classify_vendor_or_ah(&boe, held_bound), ItemUsage::Vendor);
    }

    #[test]
    fn a_damaged_but_profitable_item_is_kept_for_ah_after_repair() {
        let held_damaged = VendorAhInputs {
            has_item: true,
            repair_cost: 50,
            ..vendor_inputs()
        };
        assert_eq!(
            classify_vendor_or_ah(&vendorable(100), held_damaged),
            ItemUsage::BrokenAh
        );
    }

    #[test]
    fn upgrades_roll_need_surplus_rolls_greed_junk_passes() {
        assert_eq!(
            calculate_roll_vote(ItemUsage::Equip, false, false, true),
            roll_vote::NEED
        );
        assert_eq!(
            calculate_roll_vote(ItemUsage::Vendor, false, false, true),
            roll_vote::GREED
        );
        assert_eq!(
            calculate_roll_vote(ItemUsage::Disenchant, false, false, true),
            roll_vote::GREED
        );
        assert_eq!(
            calculate_roll_vote(ItemUsage::None, false, false, true),
            roll_vote::PASS
        );
    }

    #[test]
    fn a_bad_equip_is_needed_autonomously_but_greeded_under_a_master() {
        // Autonomous bot rolls need on a fallback item.
        assert_eq!(
            calculate_roll_vote(ItemUsage::BadEquip, false, false, true),
            roll_vote::NEED
        );
        // Under a real master (without the roll-bad-items config) it only greeds.
        assert_eq!(
            calculate_roll_vote(ItemUsage::BadEquip, true, false, true),
            roll_vote::GREED
        );
        // ...unless configured to roll bad items with the player.
        assert_eq!(
            calculate_roll_vote(ItemUsage::BadEquip, true, true, true),
            roll_vote::NEED
        );
    }

    #[test]
    fn an_unlootable_item_always_passes() {
        assert_eq!(
            calculate_roll_vote(ItemUsage::Equip, false, false, false),
            roll_vote::PASS
        );
    }

    #[test]
    fn destroy_priority_dumps_junk_first_then_cheap_sellables() {
        // Default (can sell, no money pressure): junk, then vendor/broken-AH/AH, then skill/use.
        assert_eq!(
            destroy_priority(true, false),
            vec![
                ItemUsage::None,
                ItemUsage::Vendor,
                ItemUsage::BrokenAh,
                ItemUsage::Ah,
                ItemUsage::Skill,
                ItemUsage::Use,
            ]
        );
    }

    #[test]
    fn a_broke_bot_that_cannot_sell_dumps_quest_items() {
        // Needs money but can't sell → quest items (unsellable) become expendable instead.
        assert_eq!(
            destroy_priority(false, true),
            vec![
                ItemUsage::None,
                ItemUsage::Quest,
                ItemUsage::Skill,
                ItemUsage::Use,
            ]
        );
    }

    #[test]
    fn the_all_strategy_loots_everything_keep_aside() {
        let all = LootStrategy::all();
        for usage in [
            ItemUsage::Equip,
            ItemUsage::Vendor,
            ItemUsage::None,
            ItemUsage::Quest,
            ItemUsage::Skill,
            ItemUsage::Disenchant,
            ItemUsage::Use,
            ItemUsage::Ah,
        ] {
            assert!(can_loot(usage, all), "all should loot {usage:?}");
        }
        // Keep / broken-equip are never loot-strategy targets.
        assert!(!can_loot(ItemUsage::Keep, all));
    }

    #[test]
    fn the_normal_strategy_skips_trash_and_disenchant() {
        let normal = LootStrategy::normal();
        assert!(!can_loot(ItemUsage::None, normal));
        assert!(!can_loot(ItemUsage::Disenchant, normal));
        assert!(can_loot(ItemUsage::Equip, normal));
        assert!(can_loot(ItemUsage::Vendor, normal));
    }

    #[test]
    fn ammo_and_forced_items_are_always_lootable() {
        // Even under a strategy that toggles nothing on.
        let none = LootStrategy {
            equip: false,
            quest: false,
            skill: false,
            disenchant: false,
            use_items: false,
            vendor: false,
            trash: false,
        };
        assert!(can_loot(ItemUsage::Ammo, none));
        assert!(can_loot(ItemUsage::ForceNeed, none));
        assert!(can_loot(ItemUsage::ForceGreed, none));
        assert!(!can_loot(ItemUsage::Vendor, none));
    }

    #[test]
    fn loot_allowed_gates_maxcount_quest_starter_and_satisfied_quest() {
        // Already at the per-character MaxCount → never loot more.
        assert_eq!(classify_loot_allowed(1, 1, 0, false), Some(false));
        // Under the cap → undecided (falls through to the loot strategy).
        assert_eq!(classify_loot_allowed(5, 2, 0, false), None);
        // A quest-starter item is always looted.
        assert_eq!(classify_loot_allowed(0, 0, 1234, false), Some(true));
        // A quest requirement the bot has already filled → stop looting it.
        assert_eq!(classify_loot_allowed(0, 5, 0, true), Some(false));
        // No special gate applies → fall through.
        assert_eq!(classify_loot_allowed(0, 0, 0, false), None);
    }
}
