//! Cash out: a bot whose gear is broken and who can't pay a full repair sells the loot in its bags at
//! the nearest vendor, so the repair that follows (the `repair` behaviour, just below) has money to
//! spend. Before this, the vendor errand only sold grey junk, so a broke bot reached a repairer, could
//! not pay, and went back out on broken gear (old Silvermoon's Cavol death spiral).
//!
//! "Broken" is Silvermoon's: the main-hand weapon at zero durability counts three, any other worn
//! item at zero counts one, and three or more is broken. What it sells is what it can spare: anything
//! a vendor buys except quest items, profession tools, rare or better gear, and what the bot still
//! uses (food, drink, potions, ammo, kept items and equip upgrades).
//!
//! upstream: greenbots `playerbot/silvermoon/Recovery.cpp` `[SilvermoonRecoveryTick]` (the `cashOut`
//! state), `[SilvermoonBagSellValue]`; `RequestGoalAction.cpp` (cash-out vendor/repair trip)

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt, NPC_FLAG_VENDOR, Setting, approach_and_interact};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::item_usage::ItemUsage;
use playerbot_world::{ItemId, World};

/// Equipment slots `0..=18` (head through tabard). upstream: `EQUIPMENT_SLOT_START..END`.
const EQUIPMENT_SLOTS: u8 = 19;
/// `EQUIPMENT_SLOT_MAINHAND`. upstream: `broken += slot == EQUIPMENT_SLOT_MAINHAND ? 3 : 1`.
const SLOT_MAIN_HAND: u8 = 15;
/// The broken score at which a broke bot leaves the field for a cash-out town trip: main hand at
/// 0 durability (3), or 3+ worn pieces at 0 durability. upstream: `broken >= 3`.
const BROKEN_TRIP_SCORE: u32 = 3;
/// The broken score at which a broke bot already near a vendor keeps cashing out spare loot: any
/// single worn piece at 0 durability until it can afford a full repair.
const BROKEN_SELL_SCORE: u32 = 1;
/// How far the bot looks for a vendor when cashing out. Matches `sell_in_passing::TIGHT_RANGE`
/// so a broke bot that hearths to an inn or walks into a village immediately spots the local vendor.
const VENDOR_RANGE: f32 = 150.0;
/// `ITEM_CLASS_CONSUMABLE`, `ITEM_CLASS_CONTAINER`, `ITEM_CLASS_REAGENT`, `ITEM_CLASS_AMMO`,
/// `ITEM_CLASS_TRADE_GOODS`, `ITEM_CLASS_RECIPE`, `ITEM_CLASS_MISC`.
const ITEM_CLASS_CONSUMABLE: u32 = 0;
const ITEM_CLASS_CONTAINER: u32 = 1;
const ITEM_CLASS_REAGENT: u32 = 5;
const ITEM_CLASS_AMMO: u32 = 6;
const ITEM_CLASS_TRADE_GOODS: u32 = 7;
const ITEM_CLASS_RECIPE: u32 = 9;
const ITEM_CLASS_MISC: u32 = 15;
/// `ITEM_CLASS_WEAPON` / `ITEM_SUBCLASS_WEAPON_FISHING_POLE`.
const ITEM_CLASS_WEAPON: u32 = 2;
const SUBCLASS_FISHING_POLE: u32 = 20;
/// `ITEM_CLASS_QUEST`, `ITEM_CLASS_QUIVER`, `ITEM_CLASS_KEY`.
const ITEM_CLASS_QUIVER: u32 = 11;
const ITEM_CLASS_QUEST: u32 = 12;
const ITEM_CLASS_KEY: u32 = 13;
/// How long (ms) cash-out stays suppressed after checking bags and finding nothing sellable.
const CASH_OUT_FUTILE_MS: u64 = 30 * 60 * 1_000;
/// `BIND_QUEST_ITEM`.
const BIND_QUEST: u32 = 4;
/// `ITEM_QUALITY_EPIC`: epic and better gear is never cashed out; unequippable `BoE` blues
/// (`ItemUsage::None` / `Ah` / `BadEquip`) may be cashed out when broke with broken gear.
const QUALITY_EPIC: u32 = 4;
/// Hearthstone and Soul Shard are never cashed out.
const ITEM_HEARTHSTONE: u32 = 6948;
const ITEM_SOUL_SHARD: u32 = 6265;

/// The `cash_out` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "cash_out",
        // Above `sell_in_passing` (71), `destroy_junk` (65), `rpg_bank` (67) and `post_auctions`
        // (64): a broke bot with broken gear cashes out for repairs first before other town errands
        // or junk-destroying can preempt it.
        placements: &[(Tree::Maintenance, 72)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "cash_out",
                handler: cash_out,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
            .when(Bt::SettingEnabled(Setting::AutoVendor))
            .every(10_000)
        },
    }
}

/// Whether gear this broken, with this much money, should cash out at a nearby vendor: any broken
/// worn piece while short of a full repair reserve. `broken_slots` lists the equipped slots at
/// zero durability.
pub(crate) fn cash_out_due(broken_slots: &[u8], money: u32, repair_reserve: u32) -> bool {
    let score: u32 = broken_slots
        .iter()
        .map(|&slot| if slot == SLOT_MAIN_HAND { 3 } else { 1 })
        .sum();
    score >= BROKEN_SELL_SCORE && money < repair_reserve
}

/// Whether a bag item may be sold to cash out. upstream: `SilvermoonBagSellValue`'s filter, plus the
/// bot's own item usage so it keeps what it still eats, drinks, shoots or wears.
pub(crate) fn sellable_for_cash(
    item_id: u32,
    proto: &playerbot_world::BotItemPrototype,
    usage: ItemUsage,
) -> bool {
    if proto.sell_price == 0
        || proto.start_quest != 0
        || proto.class_id == ITEM_CLASS_QUEST
        || proto.class_id == ITEM_CLASS_QUIVER
        || proto.class_id == ITEM_CLASS_KEY
        || proto.bonding == BIND_QUEST
        || proto.quality >= QUALITY_EPIC
        || (proto.class_id == ITEM_CLASS_WEAPON && proto.sub_class == SUBCLASS_FISHING_POLE)
        || crate::item_usage::is_item_needed_for_skill(item_id, |_| true)
    {
        return false;
    }
    // Hoarded white/green trade goods (cloth, meat, herbs, ore, gems), spare non-upgrade bags
    // (handled by caller's `smallest_bag` check), and vendorable misc junk (e.g. unopened clams)
    // tagged `ItemUsage::Keep` are still cashed out when broke with broken gear — repairing
    // broken weapons/armor beats hoarding mats. Active quest items (`ItemUsage::Quest`) remain
    // protected.
    if usage == ItemUsage::Keep
        && matches!(
            proto.class_id,
            ITEM_CLASS_TRADE_GOODS | ITEM_CLASS_CONTAINER | ITEM_CLASS_MISC
        )
    {
        return true;
    }
    !matches!(
        usage,
        ItemUsage::Equip
            | ItemUsage::BrokenEquip
            | ItemUsage::Quest
            | ItemUsage::Use
            | ItemUsage::Keep
            | ItemUsage::Ammo
            | ItemUsage::ForceNeed
            | ItemUsage::ForceGreed
            | ItemUsage::GuildTask
    )
}

/// Whether `cash_out` recently found nothing sellable in bags and is on cooldown.
pub(crate) fn cash_out_futile(bb: &crate::engine::blackboard::Blackboard, now_ms: u64) -> bool {
    bb.get_u64(crate::engine::blackboard::Key::CashOutFutileUntilMs)
        .is_some_and(|until| now_ms < until)
}

/// Whether the bot's worn gear meets the trip-trigger threshold (main hand at 0 durability, or 3+
/// worn pieces at 0 durability) so a single broken bracer does not pull a bot out of the field.
pub(crate) fn has_cash_out_broken_gear<W: World + ?Sized>(world: &W) -> bool {
    let score: u32 = (0..EQUIPMENT_SLOTS)
        .filter(|&slot| world.factory_bot_equipped_item_broken(slot))
        .map(|slot| if slot == SLOT_MAIN_HAND { 3 } else { 1 })
        .sum();
    score >= BROKEN_TRIP_SCORE
}

/// Fast, context-free estimate of the copper a bot can raise right now by cashing out its bags.
/// Mirrors [`sellable_for_cash`] without requiring a full `TickContext`, so `bot::purpose`,
/// `bot::policy` and `travel_select` can see green `BoE` gear, trade goods, ore, herbs and spare
/// bags — not only grey junk (`has_sellable_items`).
pub(crate) fn cash_out_bag_value<W: World + ?Sized>(world: &W) -> u32 {
    let smallest_bag = world.bot_smallest_bag_size();
    let mut total = 0u32;
    for item in &world.bot_get_inventory() {
        if item.item_id == ITEM_HEARTHSTONE || item.item_id == ITEM_SOUL_SHARD {
            continue;
        }
        let Some(proto) = crate::itempool::host::prototype(item.item_id) else {
            continue;
        };
        if proto.sell_price == 0
            || proto.start_quest != 0
            || proto.class_id == ITEM_CLASS_QUEST
            || proto.class_id == ITEM_CLASS_CONSUMABLE
            || proto.class_id == ITEM_CLASS_REAGENT
            || proto.class_id == ITEM_CLASS_AMMO
            || proto.class_id == ITEM_CLASS_RECIPE
            || proto.class_id == ITEM_CLASS_QUIVER
            || proto.class_id == ITEM_CLASS_KEY
            || proto.bonding == BIND_QUEST
            || proto.quality >= QUALITY_EPIC
            || (proto.class_id == ITEM_CLASS_WEAPON && proto.sub_class == SUBCLASS_FISHING_POLE)
            || (proto.class_id == ITEM_CLASS_CONTAINER && proto.container_slots > smallest_bag)
            || crate::item_usage::is_item_needed_for_skill(item.item_id, |_| true)
        {
            continue;
        }
        total = total.saturating_add(proto.sell_price.saturating_mul(item.count.max(1)));
    }
    total
}

/// Whether a broke bot with broken gear already carries enough sellable bag loot to cover at least
/// one repair piece, making an immediate vendor cash-out trip worthwhile (without waiting for 10
/// kills bare-fisted or 80% full bags).
pub(crate) fn cash_out_worth_trip<W: World + ?Sized>(
    world: &W,
    bb: &crate::engine::blackboard::Blackboard,
    now_ms: u64,
) -> bool {
    use crate::engine::blackboard::Key;
    if cash_out_futile(bb, now_ms)
        || !has_cash_out_broken_gear(world)
        || !crate::bot::policy::broke_with_broken_gear(world, bb, now_ms)
    {
        return false;
    }
    if bb
        .get_u64(Key::ServiceFutileUntilMs)
        .is_some_and(|until| now_ms < until)
    {
        return false;
    }
    let value = cash_out_bag_value(world);
    if value == 0 {
        return false;
    }
    let least = match world.bot_cheapest_repair() {
        0 => world.bot_repair_bill(),
        cheapest => cheapest,
    };
    value >= least.max(1)
}

/// Sell the bag loot the bot can spare at the nearest vendor when it is cashing out.
fn cash_out<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let broken: Vec<u8> = (0..EQUIPMENT_SLOTS)
        .filter(|&slot| ctx.interface.factory_bot_equipped_item_broken(slot))
        .collect();
    let money = ctx.interface.bot_get_money();
    let reserve = ctx.interface.bot_max_repair_cost();
    if !cash_out_due(&broken, money, reserve) {
        return BtResult::Failure;
    }
    let smallest_bag = ctx.interface.bot_smallest_bag_size();
    let inventory = ctx.interface.bot_get_inventory();
    let to_sell: Vec<(u32, u32)> = inventory
        .iter()
        .filter_map(|item| {
            let proto = crate::itempool::host::prototype(item.item_id)?;
            if proto.class_id == ITEM_CLASS_CONTAINER && proto.container_slots > smallest_bag {
                return None;
            }
            let usage = crate::item_usage::query_item_usage(ctx, item.item_id);
            sellable_for_cash(item.item_id, &proto, usage).then(|| {
                (
                    item.item_id,
                    proto.sell_price.saturating_mul(item.count.max(1)),
                )
            })
        })
        .collect();
    if to_sell.is_empty() {
        ctx.blackboard.set(
            crate::engine::blackboard::Key::CashOutFutileUntilMs,
            crate::engine::blackboard::Value::U64(
                ctx.server_time_ms.saturating_add(CASH_OUT_FUTILE_MS),
            ),
        );
        return BtResult::Failure;
    }
    let vendors = ctx.interface.get_nearby_npcs(VENDOR_RANGE, NPC_FLAG_VENDOR);
    let Some(vendor) = crate::engine::bt::first_reachable_npc(ctx, &vendors) else {
        return BtResult::Failure;
    };
    approach_and_interact(ctx, vendor, move |ctx| {
        let mut value = 0u32;
        for (item_id, worth) in to_sell {
            if ctx.interface.sell_item(ItemId(item_id)) {
                value = value.saturating_add(worth);
            }
        }
        if value == 0 {
            ctx.blackboard.set(
                crate::engine::blackboard::Key::CashOutFutileUntilMs,
                crate::engine::blackboard::Value::U64(
                    ctx.server_time_ms.saturating_add(CASH_OUT_FUTILE_MS),
                ),
            );
            return BtResult::Failure;
        }
        // Finish a selling trip right at the village vendor along the route (e.g. Bloodhoof or
        // Camp Taurajo) instead of continuing back to Thunder Bluff.
        crate::travel::planner::clear_travel_dest(ctx.blackboard);
        ctx.monitor(format_args!(
            "CASH OUT: broken gear, {money} copper of {reserve} for repairs; sold loot for ~{value}"
        ));
        BtResult::Success
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use playerbot_world::BotItemPrototype;

    fn proto(class_id: u32, quality: u32, sell_price: u32) -> BotItemPrototype {
        BotItemPrototype {
            class_id,
            quality,
            sell_price,
            ..BotItemPrototype::default()
        }
    }

    #[test]
    fn a_broken_weapon_alone_is_a_cash_out_when_broke() {
        assert!(cash_out_due(&[SLOT_MAIN_HAND], 10, 500));
        assert!(!cash_out_due(&[SLOT_MAIN_HAND], 500, 500));
    }

    #[test]
    fn any_broken_piece_triggers_cash_out_when_broke() {
        assert!(!cash_out_due(&[], 0, 500));
        assert!(cash_out_due(&[0], 0, 500));
        assert!(cash_out_due(&[0, 4], 0, 500));
        assert!(!cash_out_due(&[0, 4], 500, 500));
    }

    #[test]
    fn loot_sells_but_quest_items_tools_and_epics_do_not() {
        // Trade goods (cloth, meat, gems), unequippable blues, spare bags and clams sell.
        assert!(sellable_for_cash(2589, &proto(7, 1, 13), ItemUsage::None));
        assert!(sellable_for_cash(2589, &proto(7, 1, 13), ItemUsage::Ah));
        assert!(sellable_for_cash(1081, &proto(7, 1, 50), ItemUsage::Keep));
        assert!(sellable_for_cash(1210, &proto(7, 2, 250), ItemUsage::Skill));
        assert!(sellable_for_cash(12989, &proto(2, 3, 2900), ItemUsage::Ah));
        assert!(sellable_for_cash(5576, &proto(1, 1, 2500), ItemUsage::Keep));
        assert!(sellable_for_cash(5524, &proto(15, 1, 30), ItemUsage::Keep));
        // Active quest items, equippable blues, epics, mining picks, quivers, keys, unsellables: kept.
        assert!(!sellable_for_cash(
            1,
            &proto(ITEM_CLASS_QUEST, 1, 10),
            ItemUsage::None
        ));
        assert!(!sellable_for_cash(1081, &proto(7, 1, 50), ItemUsage::Quest));
        assert!(!sellable_for_cash(
            11362,
            &proto(ITEM_CLASS_QUIVER, 1, 250),
            ItemUsage::None
        ));
        assert!(!sellable_for_cash(
            5020,
            &proto(ITEM_CLASS_KEY, 1, 3),
            ItemUsage::None
        ));
        assert!(!sellable_for_cash(
            12989,
            &proto(2, 3, 2900),
            ItemUsage::Equip
        ));
        assert!(!sellable_for_cash(
            1,
            &proto(4, QUALITY_EPIC, 500),
            ItemUsage::None
        ));
        assert!(!sellable_for_cash(2901, &proto(2, 1, 20), ItemUsage::None));
        assert!(!sellable_for_cash(1, &proto(7, 1, 0), ItemUsage::None));
    }

    #[test]
    fn what_the_bot_still_uses_is_kept() {
        let food = proto(0, 1, 5);
        assert!(!sellable_for_cash(4540, &food, ItemUsage::Use));
        assert!(!sellable_for_cash(1, &proto(4, 2, 300), ItemUsage::Equip));
        assert!(!sellable_for_cash(
            7298,
            &proto(2, 2, 468),
            ItemUsage::BrokenEquip
        ));
        assert!(sellable_for_cash(1, &proto(4, 2, 300), ItemUsage::BadEquip));
    }
}
