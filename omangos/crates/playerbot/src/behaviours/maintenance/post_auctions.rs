//! Post auctions: a bot at an auctioneer (within 30 yards) lists what its item usage says belongs on
//! the auction house, on an 8-hour auction priced for the bots who will buy it, paying the deposit
//! as a player would. Old Silvermoon's listing rules on top of the stock ones:
//!
//! - vendor goods, greys, and whites other than trade goods and recipes are never listed (half of
//!   all listings used to expire unsold and lose their deposit);
//! - nothing is listed while the faction's house already holds 3 or more listings of the item;
//! - green and blue weapons and armour are priced at 1.75x and 2.25x their vendor price, so the bots
//!   of that level can afford them; everything else at the stock bot price, 75-100% of it;
//! - never below 115% of the vendor price, the starting bid at 95% of the buyout;
//! - the deposit may come from the free AH money or, failing that, from a purse holding 3 times it.
//!
//! After each listing the stock random stop may end the visit, except on an auction house trip
//! (`travel_select`'s AH need: 6 or more stacks to list), where the bot lists all it can. A
//! player's own characters don't post here: on Silvermoon their "AH trip at" and item rules decide,
//! and policies are not ported yet.
//!
//! upstream: playerbot `strategy/actions/AhAction.cpp` `[AhAction::ExecuteCommand]` ("vendor"),
//! `[AhAction::PostItem]`; greenbots `strategy/values/ItemUsageValue.cpp`
//! `[IsMoreProfitableToSellToAHThanToVendor]`, `[GetBotSellPrice]`, `[GetAhDepositCost]`

use crate::budget::NeedMoneyFor;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt, Setting, approach_and_interact};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::item_usage::{self, ItemUsage};
use crate::itempool::host as itempool;
use playerbot_world::{BotItemPrototype, World};

/// How far the bot looks for an auctioneer to post at.
const AUCTIONEER_RANGE: f32 = 30.0;
/// Listings of one item the faction house may already hold before a bot adds another.
/// upstream: `++sameItem >= 3`.
const MAX_SAME_LISTINGS: usize = 3;
/// `ITEM_QUALITY_POOR` / `NORMAL` / `UNCOMMON` / `RARE`.
const POOR: u32 = 0;
const NORMAL: u32 = 1;
const UNCOMMON: u32 = 2;
const RARE: u32 = 3;
/// `ITEM_CLASS_WEAPON` / `ARMOR` / `TRADE_GOODS` / `RECIPE`.
const CLASS_WEAPON: u32 = 2;
const CLASS_ARMOR: u32 = 4;
const CLASS_TRADE_GOODS: u32 = 7;
const CLASS_RECIPE: u32 = 9;
/// `BIND_WHEN_PICKED_UP`.
const BIND_ON_PICKUP: u32 = 1;

/// The `post_auctions` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "post_auctions",
        // Just after the weapon errand (63): another errand at a town NPC, ahead of the vendor
        // passes (69-71) so auctionable loot is listed before anything else looks at it.
        placements: &[(Tree::Maintenance, 64)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "post_auctions",
                handler: post_auctions,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
            .when(Bt::OnTaxi.not())
            .when(Bt::SettingEnabled(Setting::AutoVendor))
            .every(60_000)
        },
    }
}

/// Old Silvermoon's gate on what may be listed at all: no bind-on-pickup, no vendor goods, no
/// greys, whites only as trade goods or recipes, and fewer than 3 listings of it at the house.
/// upstream: the Silvermoon block at the top of `IsMoreProfitableToSellToAHThanToVendor`.
pub(crate) fn listable(proto: &BotItemPrototype, sold_by_vendor: bool, listings: usize) -> bool {
    if sold_by_vendor || proto.quality == POOR || proto.bonding == BIND_ON_PICKUP {
        return false;
    }
    if proto.quality == NORMAL
        && proto.class_id != CLASS_TRADE_GOODS
        && proto.class_id != CLASS_RECIPE
    {
        return false;
    }
    listings < MAX_SAME_LISTINGS
}

/// The per-item price before the 75-100% roll: green and blue weapons and armour at 1.75x / 2.25x
/// their vendor price, everything else at the stock bot price (`stock`). upstream: Silvermoon's
/// `GetBotSellPrice` (1.8.25).
pub(crate) fn base_price(proto: &BotItemPrototype, stock: u32) -> u32 {
    let gear = proto.class_id == CLASS_WEAPON || proto.class_id == CLASS_ARMOR;
    if gear && proto.sell_price > 0 && (proto.quality == UNCOMMON || proto.quality == RARE) {
        let pct = if proto.quality == RARE { 225 } else { 175 };
        return u32::try_from(u64::from(proto.sell_price) * pct / 100).unwrap_or(u32::MAX);
    }
    stock
}

/// `(start bid, buyout)` for a stack of `count` at `per_item`, the buyout floored at 115% of the
/// vendor price plus one copper and the bid at 95% of it. upstream: Silvermoon's floor in
/// `AhAction::PostItem`.
pub(crate) fn listing(per_item: u32, sell_price: u32, count: u32) -> (u32, u32) {
    let asked = u64::from(per_item.max(1)) * u64::from(count);
    let floor = u64::from(sell_price) * u64::from(count) * 115 / 100 + 1;
    let buyout = asked.max(floor).min(u64::from(u32::MAX));
    let bid = (buyout * 95 / 100).max(1);
    (
        u32::try_from(bid).unwrap_or(u32::MAX),
        u32::try_from(buyout).unwrap_or(u32::MAX),
    )
}

/// The deposit an 8-hour listing costs at a faction house: 15% of the vendor price per 2 hours.
/// upstream: Silvermoon's `GetAhDepositCost` (1.8.25).
pub(crate) fn deposit(sell_price: u32, count: u32) -> u32 {
    u32::try_from(u64::from(sell_price) * u64::from(count) * 4 * 15 / 100).unwrap_or(u32::MAX)
}

/// Whether the bot can pay `deposit`: from its free AH money, or from a purse holding 3 times it.
/// upstream: Silvermoon 1.8 in `AhAction::ExecuteCommand`.
pub(crate) fn affordable(deposit: u32, free_money: u32, money: u32) -> bool {
    deposit <= free_money || u64::from(money) >= u64::from(deposit) * 3
}

/// Stacks a random bot would list at its faction's house now: item usage says AH, not soulbound,
/// and [`listable`] (counting the stacks before it, so a fourth of an item doesn't count). 0 for a
/// player's own character, which doesn't post. upstream: Silvermoon's `"inventory items", "usage
/// AH"` count in `RequestGoalAction::Execute`.
pub(crate) fn auction_stacks<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> usize {
    if ctx.interface.self_is_owned_character() {
        return 0;
    }
    let house = ctx.interface.unit_team(ctx.bot_handle);
    let stacks: Vec<(u32, bool)> = ctx
        .interface
        .bot_get_inventory()
        .iter()
        .map(|item| (item.item_id, item.soulbound != 0))
        .collect();
    let mut added: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
    let mut count = 0;
    for (item, soulbound) in stacks {
        if soulbound || item_usage::query_item_usage(ctx, item) != ItemUsage::Ah {
            continue;
        }
        let Some(proto) = itempool::prototype(item) else {
            continue;
        };
        let listings =
            ctx.interface.ah_listings_of(item, house) + added.get(&item).copied().unwrap_or(0);
        if listable(&proto, itempool::is_item_sold_by_any_vendor(item), listings) {
            *added.entry(item).or_default() += 1;
            count += 1;
        }
    }
    count
}

/// Counts the stacks to list into [`Key::AhStacks`](crate::engine::blackboard::Key::AhStacks)
/// wherever the bot is, so a loaded bot out questing is called to town for them.
fn record_load<W: World + 'static>(ctx: &mut TickContext<'_, W>) {
    let load = u32::try_from(auction_stacks(ctx)).unwrap_or(u32::MAX);
    ctx.blackboard.set(
        crate::engine::blackboard::Key::AhStacks,
        crate::engine::blackboard::Value::U32(load),
    );
}

/// Whether the bot is on an auction house trip it hasn't finished.
pub(crate) fn on_ah_trip<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    ctx.blackboard
        .get_u64(crate::engine::blackboard::Key::AhTripUntilMs)
        .is_some_and(|until| ctx.server_time_ms < until)
}

/// One listing the bot will make.
#[derive(Clone, Copy, Debug)]
struct Post {
    item: u32,
    count: u32,
    bid: u32,
    buyout: u32,
}

/// At the auctioneer with nothing it may or can list: the visit is over. A trip that got here says
/// so, or the trip log reads as if it never arrived.
fn nothing_to_post<W: World + 'static>(ctx: &mut TickContext<'_, W>, trip: bool) {
    if trip {
        crate::log_info!(
            "AUCTION: bot {} reached the auction house with nothing to list (money {})",
            ctx.bot_handle,
            ctx.interface.bot_get_money()
        );
    }
    ctx.blackboard
        .clear(crate::engine::blackboard::Key::AhTripUntilMs);
}

/// List auctionable loot at an auctioneer in reach.
fn post_auctions<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    post_auctions_for(ctx, None)
}

/// [`post_auctions`], for a requester when an `ah vendor` command ordered it: a player's own
/// character posts too (it was told to), and each listing is reported to the requester. upstream:
/// `AhAction::ExecuteCommand` ("vendor") → `AhAction::PostItem` ("Posting … for … to the AH").
pub(crate) fn post_auctions_for<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    requester: Option<u64>,
) -> BtResult {
    if requester.is_none() && ctx.interface.self_is_owned_character() {
        return BtResult::Failure;
    }
    record_load(ctx);
    let Some(&auctioneer) = ctx
        .interface
        .get_nearby_npcs(AUCTIONEER_RANGE, crate::npc_flags::AUCTIONEER)
        .iter()
        .next()
    else {
        return BtResult::Failure;
    };
    let me = ctx.bot_handle;
    let house = ctx.interface.unit_team(me);
    let multiplier = f64::from(ctx.interface.bot_sell_multiplier()) / 100.0;
    let free_money = item_usage::query_free_money_for(ctx, NeedMoneyFor::Ah);
    let mut money = ctx.interface.bot_get_money();
    let stacks: Vec<(u32, u32, bool)> = ctx
        .interface
        .bot_get_inventory()
        .iter()
        .map(|item| (item.item_id, item.count.max(1), item.soulbound != 0))
        .collect();
    let mut added: std::collections::HashMap<u32, usize> = std::collections::HashMap::new();
    let mut posts: Vec<Post> = Vec::new();
    let trip = on_ah_trip(ctx);
    for (index, &(item, count, soulbound)) in stacks.iter().enumerate() {
        if soulbound || item_usage::query_item_usage(ctx, item) != ItemUsage::Ah {
            continue;
        }
        let Some(proto) = itempool::prototype(item) else {
            continue;
        };
        let sold_by_vendor = itempool::is_item_sold_by_any_vendor(item);
        let listings =
            ctx.interface.ah_listings_of(item, house) + added.get(&item).copied().unwrap_or(0);
        if !listable(&proto, sold_by_vendor, listings) {
            continue;
        }
        let cost = deposit(proto.sell_price, count);
        if !affordable(cost, free_money, money) {
            continue;
        }
        let base_value = item_usage::item_base_value_with_reagents(
            &proto,
            itempool::item_rarity(item),
            sold_by_vendor,
        );
        let stock = item_usage::get_bot_sell_price(&proto, base_value, multiplier);
        let per_item = u32::try_from(
            u64::from(base_price(&proto, stock)) * u64::from(ctx.interface.random_u32(75, 100))
                / 100,
        )
        .unwrap_or(u32::MAX);
        let (bid, buyout) = listing(per_item, proto.sell_price, count);
        posts.push(Post {
            item,
            count,
            bid,
            buyout,
        });
        *added.entry(item).or_default() += 1;
        money = money.saturating_sub(cost);
        // The stock random stop: each listing may end the visit, less likely with more left. A bot
        // that came here on purpose lists everything.
        // upstream: `!urand(0, 5 + (items.size() - postedItems) / 10)`.
        let left = u32::try_from(stacks.len() - index - 1).unwrap_or(u32::MAX);
        if !trip && ctx.interface.random_u32(0, 5 + left / 10) == 0 {
            break;
        }
    }
    if posts.is_empty() {
        nothing_to_post(ctx, trip);
        return BtResult::Failure;
    }
    approach_and_interact(ctx, auctioneer, move |ctx| {
        let mut listed = 0u32;
        for post in &posts {
            if ctx.interface.auction_post(post.item, post.bid, post.buyout) {
                listed += 1;
                super::ah_command::tell_posting(ctx, requester, post.item, post.count, post.buyout);
                ctx.monitor(format_args!(
                    "AUCTION: listing {} x item {} for {} copper (bid {})",
                    post.count, post.item, post.buyout, post.bid
                ));
            }
        }
        // Posted (or nothing would go up): the trip is over either way.
        ctx.blackboard
            .clear(crate::engine::blackboard::Key::AhTripUntilMs);
        crate::log_info!(
            "AUCTION: bot {} listed {listed} of {} stacks",
            ctx.bot_handle,
            posts.len()
        );
        if listed == 0 {
            BtResult::Failure
        } else {
            BtResult::Success
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proto(quality: u32, class_id: u32, sell_price: u32) -> BotItemPrototype {
        BotItemPrototype {
            item_id: 1,
            quality,
            class_id,
            sell_price,
            ..Default::default()
        }
    }

    #[test]
    fn only_items_that_sell_are_listed() {
        // Greens, white trade goods and recipes go up; greys, other whites and vendor goods don't.
        assert!(listable(&proto(UNCOMMON, CLASS_ARMOR, 100), false, 0));
        assert!(listable(&proto(NORMAL, CLASS_TRADE_GOODS, 10), false, 0));
        assert!(listable(&proto(NORMAL, CLASS_RECIPE, 10), false, 0));
        assert!(!listable(&proto(POOR, CLASS_TRADE_GOODS, 10), false, 0));
        assert!(!listable(&proto(NORMAL, CLASS_WEAPON, 10), false, 0));
        assert!(!listable(&proto(UNCOMMON, CLASS_ARMOR, 100), true, 0));
        let mut bop = proto(RARE, CLASS_WEAPON, 100);
        bop.bonding = BIND_ON_PICKUP;
        assert!(!listable(&bop, false, 0));
        // Three listings of it already at the house: wait.
        assert!(listable(&proto(UNCOMMON, CLASS_ARMOR, 100), false, 2));
        assert!(!listable(&proto(UNCOMMON, CLASS_ARMOR, 100), false, 3));
    }

    #[test]
    fn green_and_blue_gear_is_priced_for_the_bots_who_buy_it() {
        assert_eq!(base_price(&proto(UNCOMMON, CLASS_WEAPON, 400), 5_000), 700);
        assert_eq!(base_price(&proto(RARE, CLASS_ARMOR, 400), 5_000), 900);
        assert_eq!(
            base_price(&proto(UNCOMMON, CLASS_TRADE_GOODS, 400), 5_000),
            5_000
        );
    }

    #[test]
    fn a_listing_never_asks_less_than_the_vendor_pays() {
        // Price over the floor: buyout as asked, bid 95% of it.
        assert_eq!(listing(1_000, 100, 2), (1_900, 2_000));
        // Under the floor: 115% of the vendor price plus a copper.
        assert_eq!(listing(50, 100, 2), (219, 231));
    }

    #[test]
    fn the_deposit_comes_from_free_money_or_a_purse_three_times_it() {
        assert_eq!(deposit(100, 2), 120);
        assert!(affordable(120, 200, 0));
        assert!(affordable(120, 0, 360));
        assert!(!affordable(120, 0, 359));
    }
}
