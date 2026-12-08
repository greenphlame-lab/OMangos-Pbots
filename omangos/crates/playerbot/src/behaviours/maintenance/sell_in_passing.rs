//! Sell in passing: a free bot near a vendor walks over and sells what it can spare, so loot turns
//! into money instead of sitting in its bags. Old Silvermoon's bots carried more vendor value in
//! their bags than cash in their pockets until this ran.
//!
//! The rules are Silvermoon's. Within 30 yards of a vendor (150 when it is short of money or its bags
//! are three quarters full) a bot sells: grey items; what its item rules already say to vendor; items
//! meant for the auction house whose deposit it cannot pay; and, when short of money or space, white
//! and green items of no use to it. Blues and better, quest items, tools, bags, soul shards, what it
//! will equip and what its professions use are kept. "Short of money" is under level² × 20 copper.
//! It runs for wild solo bots only (no group, no master), every two minutes, out of combat.
//!
//! upstream: greenbots `playerbot/silvermoon/SilvermoonMgr.cpp` `[SilvermoonSellInPassing]`

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt, NPC_FLAG_VENDOR, Setting, approach_and_interact};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::item_usage::ItemUsage;
use playerbot_world::{ItemId, World};

/// How far a bot looks for a vendor it is passing.
const PASSING_RANGE: f32 = 30.0;
/// How far it looks when short of money or bag space. upstream: 1.8.24's 150-yard vendor walk.
const TIGHT_RANGE: f32 = 150.0;
/// Bags this full (used percent) count as full. upstream: `freeSlots * 4 < slots`.
const FULL_BAGS_PCT: u8 = 75;
/// `ITEM_CLASS_CONTAINER`, `ITEM_CLASS_WEAPON`, `ITEM_CLASS_QUEST`.
const ITEM_CLASS_CONTAINER: u32 = 1;
const ITEM_CLASS_WEAPON: u32 = 2;
const ITEM_CLASS_QUEST: u32 = 12;
/// `ITEM_SUBCLASS_WEAPON_FISHING_POLE`.
const SUBCLASS_FISHING_POLE: u32 = 20;
/// `BIND_QUEST_ITEM`.
const BIND_QUEST: u32 = 4;
/// `ITEM_QUALITY_POOR`, `ITEM_QUALITY_UNCOMMON`, `ITEM_QUALITY_RARE`.
const QUALITY_POOR: u32 = 0;
const QUALITY_UNCOMMON: u32 = 2;
const QUALITY_RARE: u32 = 3;
/// Never sold: Hearthstone, Mining Pick, Skinning Knife, Blacksmith Hammer, Arclight Spanner, Runed
/// Copper Rod, Soul Shard. upstream: the item-id list in `SilvermoonSellInPassing`.
const KEPT_ITEMS: [u32; 7] = [6948, 2901, 7005, 5956, 6219, 6218, 6265];

/// The `sell_in_passing` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "sell_in_passing",
        // Just ahead of the stock grey-only vendor errand (70): it sells everything that one would.
        placements: &[(Tree::Maintenance, 71)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "sell_in_passing",
                handler: sell_in_passing,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
            .when(Bt::SettingEnabled(Setting::AutoVendor))
            // upstream: every two minutes.
            .every(120_000)
        },
    }
}

/// Short of money: under level² × 20 copper. upstream: `GetMoney() < level * level * 20`.
pub(crate) fn short_of_money(money: u32, level: u32) -> bool {
    money < level.saturating_mul(level).saturating_mul(20)
}

/// What one bag item is: its prototype fields that matter here.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SellItem {
    pub item_id: u32,
    pub count: u32,
    pub class_id: u32,
    pub sub_class: u32,
    pub quality: u32,
    pub bonding: u32,
    pub sell_price: u32,
}

/// Whether a bag item is sold in passing. `tight` is short of money or bags three quarters full.
/// upstream: the item filter of `SilvermoonSellInPassing`.
pub(crate) fn sell_in_passing_item(
    item: SellItem,
    usage: ItemUsage,
    money: u32,
    tight: bool,
) -> bool {
    if item.sell_price == 0
        || item.class_id == ITEM_CLASS_QUEST
        || item.bonding == BIND_QUEST
        || item.class_id == ITEM_CLASS_CONTAINER
        || item.quality >= QUALITY_RARE
        || KEPT_ITEMS.contains(&item.item_id)
        || (item.class_id == ITEM_CLASS_WEAPON && item.sub_class == SUBCLASS_FISHING_POLE)
    {
        return false;
    }
    if item.quality == QUALITY_POOR {
        return true;
    }
    match usage {
        ItemUsage::Vendor => true,
        ItemUsage::Ah | ItemUsage::BrokenAh => {
            crate::item_usage::ah_deposit_cost(item.sell_price, item.count.max(1)) > money
        }
        ItemUsage::None | ItemUsage::BadEquip => tight && item.quality <= QUALITY_UNCOMMON,
        _ => false,
    }
}

/// Sell what the bot can spare at a vendor it is passing.
fn sell_in_passing<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.self_on_taxi()
        || (!crate::world::wild::is_wild_solo(&*ctx.interface, ctx.master_guid, ctx.bot_handle)
            && !crate::engine::bt::is_self_bot(ctx))
    {
        return BtResult::Failure;
    }
    let money = ctx.interface.bot_get_money();
    let broke = short_of_money(money, u32::from(ctx.self_level()));
    let full = ctx.interface.bot_bag_space_pct() > FULL_BAGS_PCT;
    let tight = broke || full;
    let range = if tight { TIGHT_RANGE } else { PASSING_RANGE };
    let vendors = ctx.interface.get_nearby_npcs(range, NPC_FLAG_VENDOR);
    let Some(vendor) = crate::engine::bt::first_reachable_npc(ctx, &vendors) else {
        return BtResult::Failure;
    };
    let inventory = ctx.interface.bot_get_inventory();
    let to_sell: Vec<(u32, u32)> = inventory
        .iter()
        .filter_map(|bag_item| {
            let proto = crate::itempool::host::prototype(bag_item.item_id)?;
            let item = SellItem {
                item_id: bag_item.item_id,
                count: bag_item.count,
                class_id: proto.class_id,
                sub_class: proto.sub_class,
                quality: proto.quality,
                bonding: proto.bonding,
                sell_price: proto.sell_price,
            };
            let usage = if item.quality == QUALITY_POOR {
                ItemUsage::None
            } else {
                crate::item_usage::query_item_usage(ctx, item.item_id)
            };
            sell_in_passing_item(item, usage, money, tight).then(|| {
                (
                    item.item_id,
                    item.sell_price.saturating_mul(item.count.max(1)),
                )
            })
        })
        .collect();
    if to_sell.is_empty() {
        return BtResult::Failure;
    }
    approach_and_interact(ctx, vendor, move |ctx| {
        let mut value = 0u32;
        let mut sold = 0u32;
        for (item_id, worth) in to_sell {
            if ctx.interface.sell_item(ItemId(item_id)) {
                value = value.saturating_add(worth);
                sold += 1;
            }
        }
        if sold == 0 {
            return BtResult::Failure;
        }
        let why = if broke {
            "short of money"
        } else if full {
            "bags nearly full"
        } else {
            "junk"
        };
        ctx.monitor(format_args!(
            "SOLD IN PASSING: {sold} items for ~{value} copper ({why})"
        ));
        BtResult::Success
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(class_id: u32, quality: u32, sell_price: u32) -> SellItem {
        SellItem {
            item_id: 1,
            count: 1,
            class_id,
            sub_class: 0,
            quality,
            bonding: 0,
            sell_price,
        }
    }

    #[test]
    fn greys_always_sell_and_blues_never_do() {
        assert!(sell_in_passing_item(
            item(15, QUALITY_POOR, 5),
            ItemUsage::None,
            10_000,
            false
        ));
        assert!(!sell_in_passing_item(
            item(4, QUALITY_RARE, 500),
            ItemUsage::None,
            0,
            true
        ));
    }

    #[test]
    fn quest_items_bags_and_tools_are_kept() {
        assert!(!sell_in_passing_item(
            item(ITEM_CLASS_QUEST, 1, 10),
            ItemUsage::Vendor,
            0,
            true
        ));
        assert!(!sell_in_passing_item(
            item(ITEM_CLASS_CONTAINER, 1, 10),
            ItemUsage::Vendor,
            0,
            true
        ));
        let mut pick = item(2, 1, 20);
        pick.item_id = 2901;
        assert!(!sell_in_passing_item(pick, ItemUsage::Vendor, 0, true));
    }

    #[test]
    fn unused_whites_and_greens_sell_only_when_tight() {
        let green = item(4, QUALITY_UNCOMMON, 300);
        assert!(!sell_in_passing_item(
            green,
            ItemUsage::BadEquip,
            100_000,
            false
        ));
        assert!(sell_in_passing_item(green, ItemUsage::BadEquip, 100, true));
        assert!(!sell_in_passing_item(green, ItemUsage::Equip, 100, true));
    }

    #[test]
    fn auction_items_sell_when_the_deposit_is_out_of_reach() {
        let cloth = item(7, 1, 100);
        assert!(sell_in_passing_item(cloth, ItemUsage::Ah, 50, false));
        assert!(!sell_in_passing_item(cloth, ItemUsage::Ah, 10_000, false));
    }

    #[test]
    fn short_of_money_scales_with_level_squared() {
        assert!(short_of_money(1_999, 10));
        assert!(!short_of_money(2_000, 10));
    }
}
