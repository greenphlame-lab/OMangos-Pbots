//! Buy bigger bags: a bot with an empty bag slot buys the biggest plain vendor bag (10, 8 or 6
//! slots) it can afford with half its spending money (never the money its full repair would cost),
//! from a vendor within 30 yards that sells it, at the vendor's price. The bag lands in the
//! backpack, and `equip_bigger_bags` puts it on.
//!
//! The rules are Silvermoon's. Not ported yet: replacing the smallest bag when every bag slot is
//! full (moving its contents and selling it), and the brain's trip to a bag vendor (at most one an
//! hour). A player's own characters don't buy here: on Silvermoon their "buy bigger bags" policy
//! decides, and policies are not ported yet.
//!
//! upstream: greenbots `playerbot/silvermoon/SilvermoonMgr.cpp` `[SilvermoonBagWanted]`,
//! `[SilvermoonBuyBag]`; `playerbot/strategy/silvermoon/Policies.cpp` `[SilvermoonUpgradeBudget]`

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt, NPC_FLAG_VENDOR, Setting, approach_and_interact};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// Heavy Brown Bag (10), Brown Leather Satchel (8), Small Brown Pouch (6): `(item, slots)`, biggest
/// first. upstream: `silvermoonBags`.
const BAGS: [(u32, u8); 3] = [(4497, 10), (4498, 8), (4496, 6)];
/// How far the bot looks for a vendor selling one. upstream: `SilvermoonVendorSelling(bot, entry, 30.0f)`.
const VENDOR_RANGE: f32 = 30.0;
/// Share of spending money a bag may cost. upstream: `SilvermoonUpgradeBudget(bot, 50)`.
const BUDGET_PCT: u32 = 50;

/// The `buy_bag` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "buy_bag",
        // Just after the supplies restock (61): another "spend your own money at a vendor" errand.
        placements: &[(Tree::Maintenance, 62)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "buy_bag",
                handler: buy_bag,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
            .when(Bt::OnTaxi.not())
            .when(Bt::SettingEnabled(Setting::AutoVendor))
            .every(300_000)
        },
    }
}

/// Copper a bag may cost: half of what is left over a full repair. upstream: `SilvermoonUpgradeBudget`
/// with `SilvermoonSpendable` (money above a full repair).
pub(crate) fn bag_budget(money: u32, repair_cost: u32) -> u32 {
    let spendable = u64::from(money.saturating_sub(repair_cost));
    u32::try_from(spendable * u64::from(BUDGET_PCT) / 100).unwrap_or(u32::MAX)
}

/// The bag to buy from what a vendor charges (`price(item)`, `None` = not sold there): the biggest
/// one within `budget`, when a bag slot is empty and no spare bag already waits in the backpack.
/// upstream: `SilvermoonBagWanted` (the empty-slot half).
pub(crate) fn bag_wanted(
    empty_slots: u8,
    spare_bags: u8,
    budget: u32,
    price: impl Fn(u32) -> Option<u32>,
) -> Option<(u32, u32)> {
    if empty_slots == 0 || spare_bags > 0 {
        return None;
    }
    BAGS.iter()
        .find_map(|&(item, _)| price(item).filter(|&p| p <= budget).map(|p| (item, p)))
}

/// Buy a bag at a vendor in reach.
fn buy_bag<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.interface.self_is_owned_character() {
        return BtResult::Failure;
    }
    let (empty_slots, _smallest, spare_bags) = ctx.interface.bag_slots();
    if empty_slots == 0 || spare_bags > 0 {
        return BtResult::Failure;
    }
    let budget = bag_budget(
        ctx.interface.bot_get_money(),
        ctx.interface.bot_max_repair_cost(),
    );
    let vendors: Vec<u64> = ctx
        .interface
        .get_nearby_npcs(VENDOR_RANGE, NPC_FLAG_VENDOR)
        .iter()
        .copied()
        .collect();
    for vendor in vendors {
        if crate::engine::bt::npc_blacklisted(ctx, vendor) {
            continue;
        }
        let Some((item, price)) = bag_wanted(empty_slots, spare_bags, budget, |item| {
            ctx.interface.vendor_item_price(vendor, item)
        }) else {
            continue;
        };
        return approach_and_interact(ctx, vendor, move |ctx| {
            if !ctx.interface.buy_from_vendor(item, 1) {
                return BtResult::Failure;
            }
            ctx.monitor(format_args!(
                "BAG: bought a bag (item {item}) for {price} copper"
            ));
            BtResult::Success
        });
    }
    BtResult::Failure
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_is_half_of_what_a_repair_leaves() {
        assert_eq!(bag_budget(10_000, 2_000), 4_000);
        assert_eq!(bag_budget(1_000, 2_000), 0);
    }

    #[test]
    fn the_biggest_affordable_bag_is_bought_for_an_empty_slot() {
        let all = |item: u32| match item {
            4497 => Some(2_000),
            4498 => Some(1_000),
            4496 => Some(500),
            _ => None,
        };
        assert_eq!(bag_wanted(1, 0, 5_000, all), Some((4497, 2_000)));
        assert_eq!(bag_wanted(1, 0, 1_500, all), Some((4498, 1_000)));
        assert_eq!(bag_wanted(1, 0, 100, all), None);
        // No empty slot, or a bag already waiting in the backpack.
        assert_eq!(bag_wanted(0, 0, 5_000, all), None);
        assert_eq!(bag_wanted(1, 1, 5_000, all), None);
        // Only what this vendor sells.
        assert_eq!(
            bag_wanted(1, 0, 5_000, |item| (item == 4496).then_some(500)),
            Some((4496, 500))
        );
    }
}
