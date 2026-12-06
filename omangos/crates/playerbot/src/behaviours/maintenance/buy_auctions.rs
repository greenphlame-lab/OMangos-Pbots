//! Buy auctions: a bot within 30 yards of an auctioneer browses its faction's house snapshot and
//! buys real upgrades, quest items, learnable recipes, crafting materials, or useful consumables it
//! can afford — paying real copper out of its purse via the atomic auction-house buyout path, with
//! items delivered to its mailbox (where `mail_in_passing` collects them and the equipment pass
//! puts upgrades on) and proceeds minus the 5% AH cut mailed to the seller (bot or human player).
//!
//! Spending and price-sanity rules:
//!
//! - a player's own characters don't buy here (their policies aren't ported yet);
//! - never touch the copper needed for a full repair plus a 5-silver travel/taxi reserve, and
//!   spend at most 60% of the surplus above that reserve on a visit;
//! - skip poor (grey) items and anything whose buyout exceeds a fair market ceiling (rejecting
//!   scam/overpriced listings while accepting both 1.75x–2.25x bot listings and fairly priced
//!   player listings; vendor-sold items are only bought if priced at or below vendor price);
//! - prioritise real gear/bag upgrades (`Equip`), then quest items and learnable recipes, then
//!   profession materials (`Skill`), then useful consumables (`Use`);
//! - buy at most 2 distinct listings per visit, and never two equip upgrades for the same slot on
//!   one visit before the first arrives by mail.
//!
//! upstream: playerbot `strategy/actions/AhAction.cpp` / Silvermoon Brain slice 14 (AH buying in
//! passing).

use std::collections::HashSet;

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt, Setting, approach_and_interact};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::item_usage::{self, ItemUsage};
use crate::itempool::host as itempool;
use playerbot_world::{BotAhListing, BotItemPrototype, ItemId, World};

/// How far the bot looks for an auctioneer to browse at (matches `post_auctions`).
const AUCTIONEER_RANGE: f32 = 30.0;
/// Copper kept on top of a full repair so a bot never spends its last flight-master fare.
const MIN_RESERVE_COPPER: u32 = 500;
/// Share of surplus copper above repairs + reserve a bot may spend on an AH visit.
const BUDGET_PCT: u32 = 60;
/// Maximum listings a bot buys in a single auctioneer visit.
const MAX_BUYS_PER_VISIT: usize = 2;
/// `ITEM_QUALITY_POOR` / `UNCOMMON` / `RARE` / `EPIC`.
const POOR: u32 = 0;
const UNCOMMON: u32 = 2;
const RARE: u32 = 3;
const EPIC: u32 = 4;
/// `ITEM_CLASS_RECIPE`.
const CLASS_RECIPE: u32 = 9;
/// Minimum per-item fair ceiling (copper) for zero-sell-price quest/craft items.
const MIN_NON_VENDOR_FAIR_COPPER: u32 = 25;

/// The `buy_auctions` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "buy_auctions",
        // Right above `destroy_junk` (65) and `post_auctions` (64), below `mail_in_passing` (69):
        // on an AH visit a bot collects waiting sale gold first, browses/buys upgrades next, and
        // then posts its own listings (which clears `AhTripUntilMs` once done).
        placements: &[(Tree::Maintenance, 66)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "buy_auctions",
                handler: buy_auctions,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
            .when(Bt::OnTaxi.not())
            .when(Bt::SettingEnabled(Setting::AutoVendor))
            .every(120_000)
        },
    }
}

/// Copper a bot may spend on AH purchases during one visit: 60% of what remains above a full
/// repair plus [`MIN_RESERVE_COPPER`].
#[must_use]
pub(crate) fn buy_budget(money: u32, repair_cost: u32) -> u32 {
    let reserve = repair_cost.saturating_add(MIN_RESERVE_COPPER);
    let spendable = u64::from(money.saturating_sub(reserve));
    u32::try_from(spendable * u64::from(BUDGET_PCT) / 100).unwrap_or(u32::MAX)
}

/// Priority tier for an AH purchase (`Some(0)` highest, `None` = do not buy).
#[must_use]
pub(crate) fn buy_tier(proto: &BotItemPrototype, usage: ItemUsage) -> Option<u8> {
    if proto.quality == POOR {
        return None;
    }
    match usage {
        ItemUsage::Equip => Some(0),
        ItemUsage::Quest => Some(1),
        ItemUsage::Skill | ItemUsage::Use if proto.class_id == CLASS_RECIPE => Some(1),
        ItemUsage::Skill => Some(2),
        ItemUsage::Use => Some(3),
        _ => None,
    }
}

/// Maximum buyout (copper) a bot will pay for `count` of `proto`, protecting bots from scam or
/// wildly overpriced auctions while accepting both bot listings (1.75x–2.25x vendor price) and
/// reasonably priced human listings.
#[must_use]
pub(crate) fn max_fair_price(
    proto: &BotItemPrototype,
    count: u32,
    base_value: u32,
    sold_by_vendor: bool,
    usage: ItemUsage,
) -> u32 {
    let qty = u64::from(count.max(1));
    let buy = u64::try_from(proto.buy_price).unwrap_or(0);
    // Never overpay on the AH for an item a vendor sells directly; bargains at or below vendor
    // buy price are still fair game.
    if sold_by_vendor && buy > 0 {
        return u32::try_from(buy.saturating_mul(qty)).unwrap_or(u32::MAX);
    }
    let sell = u64::from(proto.sell_price);
    let base = u64::from(base_value);
    let per_item = match usage {
        ItemUsage::Equip => {
            let sell_mult = match proto.quality {
                q if q >= EPIC => 600,
                RARE => 450,
                UNCOMMON => 350,
                _ => 200,
            };
            let from_sell = sell.saturating_mul(sell_mult) / 100;
            let from_base = base.saturating_mul(200) / 100;
            from_sell
                .max(from_base)
                .max(buy)
                .max(u64::from(MIN_NON_VENDOR_FAIR_COPPER))
        }
        ItemUsage::Quest | ItemUsage::Skill | ItemUsage::Use => {
            let from_sell = sell.saturating_mul(500) / 100;
            let from_base = base.saturating_mul(250) / 100;
            from_sell
                .max(from_base)
                .max(u64::from(MIN_NON_VENDOR_FAIR_COPPER))
        }
        _ => return 0,
    };
    u32::try_from(per_item.saturating_mul(qty)).unwrap_or(u32::MAX)
}

/// One scored auction listing the bot wants to buy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Candidate {
    auction_id: u32,
    item_id: u32,
    count: u32,
    buyout: u32,
    tier: u8,
    /// Non-zero for `Equip` picks so we don't buy two upgrades for the same gear slot at once.
    equip_inv_type: u32,
}

/// Select up to [`MAX_BUYS_PER_VISIT`] non-overlapping listings from `candidates` within `budget`,
/// highest priority tier first and cheapest buyout first within a tier.
fn pick_purchases(mut candidates: Vec<Candidate>, mut budget: u32) -> Vec<Candidate> {
    candidates.sort_by_key(|c| (c.tier, c.buyout, c.auction_id));
    let mut picks = Vec::new();
    let mut seen_items = HashSet::new();
    let mut seen_slots = HashSet::new();
    for cand in candidates {
        if picks.len() >= MAX_BUYS_PER_VISIT {
            break;
        }
        if cand.buyout == 0 || cand.buyout > budget {
            continue;
        }
        if !seen_items.insert(cand.item_id) {
            continue;
        }
        if cand.equip_inv_type != 0 && !seen_slots.insert(cand.equip_inv_type) {
            continue;
        }
        budget = budget.saturating_sub(cand.buyout);
        picks.push(cand);
    }
    picks
}

/// Evaluate one live AH listing against this bot's needs and fair-price cap.
fn evaluate_listing<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    listing: BotAhListing,
) -> Option<Candidate> {
    let proto = itempool::prototype(listing.item_id)?;
    let usage = item_usage::query_item_usage(ctx, listing.item_id);
    let tier = buy_tier(&proto, usage)?;
    // Don't buy a duplicate equip upgrade the bot already carries in its bags.
    if usage == ItemUsage::Equip && ctx.interface.item_count_in_bags(ItemId(listing.item_id)) > 0 {
        return None;
    }
    let sold_by_vendor = itempool::is_item_sold_by_any_vendor(listing.item_id);
    let base_value = item_usage::item_base_value_with_reagents(
        &proto,
        itempool::item_rarity(listing.item_id),
        sold_by_vendor,
    );
    let fair = max_fair_price(&proto, listing.count, base_value, sold_by_vendor, usage);
    if listing.buyout > fair {
        return None;
    }
    Some(Candidate {
        auction_id: listing.auction_id,
        item_id: listing.item_id,
        count: listing.count.max(1),
        buyout: listing.buyout,
        tier,
        equip_inv_type: if usage == ItemUsage::Equip {
            proto.inventory_type
        } else {
            0
        },
    })
}

/// Browse the faction auction house and buy affordable upgrades, quest items, recipes, or mats.
fn buy_auctions<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    buy_auctions_for(ctx, None)
}

/// [`buy_auctions`], for a requester when an `ah bid vendor` command ordered it: a player's own
/// character buys too (it was told to), and each purchase is reported to the requester. upstream:
/// `AhBidAction::ExecuteCommand` ("vendor") → `AhBidAction::BidItem` ("Buying out … for … on the
/// AH"; the bots here always buy out, they never leave a bid).
pub(crate) fn buy_auctions_for<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    requester: Option<u64>,
) -> BtResult {
    if requester.is_none() && ctx.interface.self_is_owned_character() {
        return BtResult::Failure;
    }
    let Some(&auctioneer) = ctx
        .interface
        .get_nearby_npcs(AUCTIONEER_RANGE, crate::npc_flags::AUCTIONEER)
        .iter()
        .next()
    else {
        return BtResult::Failure;
    };
    let budget = buy_budget(
        ctx.interface.bot_get_money(),
        ctx.interface.bot_max_repair_cost(),
    );
    if budget == 0 {
        return BtResult::Failure;
    }
    let house = ctx.interface.unit_team(ctx.bot_handle);
    let listings = ctx.interface.ah_house_listings(house, budget);
    if listings.is_empty() {
        return BtResult::Failure;
    }
    let mut candidates = Vec::new();
    for listing in listings {
        if let Some(cand) = evaluate_listing(ctx, listing) {
            candidates.push(cand);
        }
    }
    let picks = pick_purchases(candidates, budget);
    if picks.is_empty() {
        return BtResult::Failure;
    }
    approach_and_interact(ctx, auctioneer, move |ctx| {
        let mut bought = 0u32;
        for pick in &picks {
            if ctx.interface.auction_buy(pick.auction_id, pick.buyout) {
                bought += 1;
                super::ah_command::tell_buyout(
                    ctx,
                    requester,
                    pick.item_id,
                    pick.count,
                    pick.buyout,
                );
                ctx.monitor(format_args!(
                    "AUCTION: bought {} x item {} (auction {}) for {} copper",
                    pick.count, pick.item_id, pick.auction_id, pick.buyout
                ));
            }
        }
        crate::log_info!(
            "AUCTION: bot {} bought {bought} of {} listings",
            ctx.bot_handle,
            picks.len()
        );
        if bought == 0 {
            BtResult::Failure
        } else {
            BtResult::Success
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{MockEvent, MockWorld};

    fn proto(quality: u32, class_id: u32, sell_price: u32, buy_price: i32) -> BotItemPrototype {
        BotItemPrototype {
            item_id: 1,
            quality,
            class_id,
            sell_price,
            buy_price,
            ..Default::default()
        }
    }

    #[test]
    fn budget_reserves_repairs_and_travel_fare() {
        // 10_000c with 2_000c repairs + 500c reserve -> 7_500c surplus -> 60% = 4_500c.
        assert_eq!(buy_budget(10_000, 2_000), 4_500);
        // Not enough above repairs + reserve -> 0.
        assert_eq!(buy_budget(2_400, 2_000), 0);
        assert_eq!(buy_budget(500, 0), 0);
    }

    #[test]
    fn fair_price_accepts_reasonable_listings_and_rejects_scams() {
        // Uncommon gear with 400c sell price: 3.5x cap = 1_400c, buy_price 1_600c (accepts 700c
        // bot listing & 1_200c player listing, rejects 50_000c scam).
        let green = proto(UNCOMMON, 4, 400, 1_600);
        let cap = max_fair_price(&green, 1, 500, false, ItemUsage::Equip);
        assert_eq!(cap, 1_600);
        assert!(700 <= cap);
        assert!(1_200 <= cap);
        assert!(50_000 > cap);

        // Rare gear with 1_000c sell price: 4.5x cap = 4_500c.
        let blue = proto(RARE, 2, 1_000, 4_000);
        assert_eq!(
            max_fair_price(&blue, 1, 1_500, false, ItemUsage::Equip),
            4_500
        );

        // Vendor-sold consumable: never pay more than vendor buy price.
        let bread = proto(1, 0, 5, 25);
        assert_eq!(max_fair_price(&bread, 5, 100, true, ItemUsage::Use), 125);

        // Trade goods stack of 10 with base_value 40c: 2.5x * 10 = 1_000c.
        let ore = proto(1, 7, 10, 40);
        assert_eq!(max_fair_price(&ore, 10, 40, false, ItemUsage::Skill), 1_000);
    }

    #[test]
    fn picks_prioritise_equip_and_avoid_duplicate_slots_or_items() {
        let picks = pick_purchases(
            vec![
                Candidate {
                    auction_id: 1,
                    item_id: 200,
                    count: 5,
                    buyout: 200,
                    tier: 2,
                    equip_inv_type: 0,
                },
                Candidate {
                    auction_id: 2,
                    item_id: 100,
                    count: 1,
                    buyout: 800,
                    tier: 0,
                    equip_inv_type: 5, // chest
                },
                Candidate {
                    auction_id: 3,
                    item_id: 101,
                    count: 1,
                    buyout: 900,
                    tier: 0,
                    equip_inv_type: 5, // second chest — skipped
                },
                Candidate {
                    auction_id: 4,
                    item_id: 300,
                    count: 1,
                    buyout: 500,
                    tier: 1,
                    equip_inv_type: 0,
                },
            ],
            2_000,
        );
        assert_eq!(picks.len(), 2);
        assert_eq!(picks.first().map(|p| p.auction_id), Some(2));
        assert_eq!(picks.get(1).map(|p| p.auction_id), Some(4));
    }

    #[test]
    fn buy_tier_filters_out_junk_and_ranks_useful_items() {
        let grey = proto(POOR, 4, 10, 40);
        let green = proto(UNCOMMON, 4, 100, 400);
        let recipe = proto(1, CLASS_RECIPE, 50, 200);
        assert_eq!(buy_tier(&grey, ItemUsage::Equip), None);
        assert_eq!(buy_tier(&green, ItemUsage::Equip), Some(0));
        assert_eq!(buy_tier(&green, ItemUsage::Quest), Some(1));
        assert_eq!(buy_tier(&recipe, ItemUsage::Skill), Some(1));
        assert_eq!(buy_tier(&green, ItemUsage::Skill), Some(2));
        assert_eq!(buy_tier(&green, ItemUsage::Use), Some(3));
        assert_eq!(buy_tier(&green, ItemUsage::Ah), None);
        assert_eq!(buy_tier(&green, ItemUsage::Vendor), None);
    }

    #[test]
    fn skips_bots_without_surplus_or_auctioneer() {
        let mut owned = TestCtxOwned::new();
        owned.interface = MockWorld::builder()
            .money(400)
            .nearby_npcs(vec![900])
            .build()
            .with_ah_house_listing(BotAhListing {
                auction_id: 77,
                item_id: 9999,
                count: 1,
                buyout: 100,
                owner: 42,
            });
        {
            let mut ctx = owned.ctx();
            assert_eq!(buy_auctions(&mut ctx), BtResult::Failure);
        }
        assert!(owned.interface.events().is_empty());
    }

    #[test]
    fn mock_auction_buy_records_event_and_deducts_copper() {
        let mut world = MockWorld::builder()
            .money(5_000)
            .build()
            .with_ah_house_listing(BotAhListing {
                auction_id: 55,
                item_id: 1234,
                count: 1,
                buyout: 1_200,
                owner: 88,
            });
        assert_eq!(world.ah_house_listings(0, 2_000).len(), 1);
        assert!(world.auction_buy(55, 1_200));
        assert_eq!(world.bot_get_money(), 3_800);
        assert!(world.ah_house_listings(0, 2_000).is_empty());
        assert_eq!(
            world.last_event(),
            Some(MockEvent::AuctionBuy {
                auction_id: 55,
                buyout: 1_200,
            })
        );
    }
}
