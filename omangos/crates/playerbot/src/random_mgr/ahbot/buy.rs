//! The AHbot buy phase — a port of `AhBot::Answer`.
//!
//! upstream: `playerbots/ahbot/AhBot.cpp`.
//!
//! Scan the live player listings cheapest-first and bid on (or buy out) the in-category ones whose
//! price sits within the AHbot's per-item ceiling, its money budget, the per-item answer-count cap,
//! and the per-item/category buy-throttle, skipping anything a competitor already lists cheaper.
//! Overpriced listings instead get a price-negotiation mail (deduped per listing). A buyout is
//! resolved immediately by the host; a plain bid is escrowed and settles through the auction sweep.

use playerbot_world::{AhbotBid, AhbotHistoryRow, AhbotStore, won};

use super::config::AhbotTickConfig;
use super::pricing;
use super::{AvailableBag, EnrichedListing, mail::Negotiation};

/// The inputs to one house's buy pass.
pub struct Plan<'a> {
    /// The target pool code (0/1/2).
    pub house: u8,
    /// This house's live auctions (enriched with their cells).
    pub listings: &'a [EnrichedListing],
    /// The available-items bag.
    pub bag: &'a AvailableBag,
    /// The AHbot owner-guid pool (its own listings are skipped; it bids as one of these).
    pub owners: &'a [u32],
    /// AHbot config.
    pub cfg: &'a AhbotTickConfig,
    /// Persistent market memory.
    pub store: &'a dyn AhbotStore,
    /// Wall-clock (unix seconds).
    pub now: i64,
    /// The house's spendable budget for this pass.
    pub available_money: i64,
    /// Injected RNG.
    pub urand: &'a mut dyn FnMut(u32, u32) -> u32,
}

/// What the buy pass decided: the bids/buyouts to dispatch and the negotiation mails to send.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Bids/buyouts to dispatch (a buyout carries `is_buyout = true`).
    pub bids: Vec<AhbotBid>,
    /// Price-negotiation mails to deliver to overpriced sellers.
    pub mails: Vec<Negotiation>,
}

/// Plan the bids/buyouts (and negotiation mails) for one house this pass. upstream: `AhBot::Answer`.
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "a direct port of the long AhBot::Answer candidate loop"
)]
pub fn plan(p: Plan) -> Outcome {
    let Plan {
        house,
        listings,
        bag,
        owners,
        cfg,
        store,
        now,
        available_money,
        urand,
    } = p;
    let mut outcome = Outcome::default();
    if owners.is_empty() {
        return outcome;
    }

    let mut candidates: Vec<&EnrichedListing> = listings
        .iter()
        .filter(|l| {
            let row = &l.row;
            !owners.contains(&row.owner)
                && !owners.contains(&row.bidder)
                && !l.cells.is_empty()
                && row.item_count > 0
                && bag
                    .items
                    .get(&row.item_entry)
                    .is_some_and(|i| i.buy_price > 0)
        })
        .collect();
    candidates.sort_by_key(|l| (l.row.start_bid, l.row.buyout));

    let mut money = available_money;
    for listing in candidates {
        let row = &listing.row;
        let Some(item) = bag.items.get(&row.item_entry) else {
            continue;
        };
        let Some(&cell) = listing.cells.first() else {
            continue;
        };
        let price = pricing::buy_price(
            item,
            row.item_entry,
            cell.demand_key(),
            house,
            now,
            cfg,
            store,
        );
        if price == 0 {
            continue;
        }

        // Per-item answer-count cap. upstream: `GetAnswerCount` vs `GetMaxAllowedItemAuctionCount`.
        let max_answer = cell.category.default_max_item_count();
        if max_answer > 0
            && store.answer_count(row.item_entry, house, cfg.item_buy_max_interval, now)
                > max_answer
        {
            continue;
        }

        let count = u64::from(row.item_count);
        let bid_price = count * u64::from(price);
        let buyout_ceiling = count * u64::from(urand(price, price.saturating_mul(4) / 3));
        let cur_price = if row.current_bid != 0 {
            u64::from(row.current_bid)
        } else if row.start_bid != 0 {
            u64::from(row.start_bid)
        } else {
            u64::from(row.buyout)
        };

        // Too expensive → propose a lower price by mail instead of bidding.
        if cur_price > buyout_ceiling {
            super::mail::check_send(
                &mut outcome.mails,
                store,
                listings,
                row,
                buyout_ceiling,
                house,
                now,
                cfg,
            );
            continue;
        }
        if money < i64::try_from(cur_price).unwrap_or(i64::MAX) {
            continue;
        }

        // Skip / negotiate when a competitor already lists this item cheaper. upstream: `FindMinPrice`.
        let (min_bid, min_buyout) = find_min_price(listings, row);
        if min_bid != 0 && row.current_bid != 0 && min_bid < u64::from(row.current_bid) {
            continue;
        }
        if min_bid != 0 && row.start_bid != 0 && min_bid < u64::from(row.start_bid) {
            super::mail::check_send(
                &mut outcome.mails,
                store,
                listings,
                row,
                min_bid,
                house,
                now,
                cfg,
            );
            continue;
        }

        // Buy-throttle: spread bids over time per item/category/auction. upstream: `GetBuyTime`.
        let price_level = ratio(cur_price, buyout_ceiling);
        if now
            < get_buy_time(
                store,
                cell,
                row,
                house,
                now,
                price_level,
                item.rarity,
                cfg,
                urand,
            )
        {
            continue;
        }

        let Some(&bidder) = owners.get(super::random_index(owners.len(), urand).unwrap_or(0))
        else {
            continue;
        };

        let inc_max = u32::try_from(1 + bid_price / 10).unwrap_or(u32::MAX).max(1);
        let mut bid = cur_price + u64::from(urand(1, inc_max));
        money -= i64::try_from(cur_price).unwrap_or(i64::MAX);

        // Remember the observed buyout-per-item as the new market price. upstream: `updateMarketPrice`.
        store.update_market_price(row.item_entry, row.buyout / row.item_count.max(1), house);

        // Buyout vs. plain bid against the listing's actual buyout. upstream: the `entry->buyout &&
        // (bid >= buyout || 100*(buyout-bid)/price < 25) && !(minBuyout < buyout)` test.
        let row_buyout = u64::from(row.buyout);
        let mut is_buyout = false;
        if row_buyout != 0 {
            let close = bid >= row_buyout
                || (row_buyout > bid && 100 * (row_buyout - bid) / u64::from(price) < 25);
            let undercut = min_buyout != 0 && min_buyout < row_buyout;
            if close && !undercut {
                bid = row_buyout;
                is_buyout = true;
            }
        }

        let bid_u = u32::try_from(bid).unwrap_or(u32::MAX);
        store.add_history(&AhbotHistoryRow {
            buy_time: now,
            item_id: row.item_entry,
            bid: bid_u,
            buyout: row.buyout,
            won: if is_buyout { won::SELF_BUY } else { won::BID },
            category: cell.demand_key().to_owned(),
            house,
        });
        // A fresh buy-delay is rolled next pass. upstream: the `DELETE ... won = 4` at the loop end.
        store.clear_buy_delay(row.item_entry, house);

        outcome.bids.push(AhbotBid {
            auction_id: row.id,
            bid: bid_u,
            bidder,
            is_buyout,
        });
    }

    outcome
}

/// The next time the AHbot may bid on this listing, advancing the per-item/category/auction buy-delay
/// markers. upstream: `AhBot::GetBuyTime`.
#[expect(clippy::too_many_arguments, reason = "mirrors GetBuyTime's inputs")]
fn get_buy_time(
    store: &dyn AhbotStore,
    cell: super::categories::Cell,
    row: &playerbot_world::AhListingRow,
    house: u8,
    now: i64,
    price_level: f64,
    rarity_input: f32,
    cfg: &AhbotTickConfig,
    urand: &mut dyn FnMut(u32, u32) -> u32,
) -> i64 {
    let entry_time = store.get_time("entry", row.id, house, won::BUY_DELAY);
    if entry_time > now {
        return entry_time;
    }
    let result = entry_time;
    let cat = cell.demand_key();
    let mut category_time = store.get_time(cat, 0, house, won::BUY_DELAY).max(now);
    let mut item_time = store
        .get_time("item", row.item_entry, house, won::BUY_DELAY)
        .max(now);
    let rarity = pricing::rarity_multiplier(rarity_input).max(f64::MIN_POSITIVE);
    category_time += scaled(
        urand(cfg.item_buy_min_interval, cfg.item_buy_max_interval),
        price_level,
    );
    item_time += scaled(
        urand(cfg.item_buy_min_interval, cfg.item_buy_max_interval),
        price_level / rarity,
    );
    let new_entry = category_time.max(item_time);
    store.set_time(cat, 0, house, won::BUY_DELAY, category_time);
    store.set_time("item", row.item_entry, house, won::BUY_DELAY, item_time);
    store.set_time("entry", row.id, house, won::BUY_DELAY, new_entry);
    if result != 0 { result } else { new_entry }
}

/// `seconds * factor` as `i64` (the throttle jitter scaling). upstream: the `urand(...) * priceLevel`
/// terms.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a bounded positive interval scaled by a small factor, floored as upstream"
)]
fn scaled(seconds: u32, factor: f64) -> i64 {
    (f64::from(seconds) * factor.max(0.0)) as i64
}

/// `a / b` as `f64` (0 when `b == 0`).
#[expect(
    clippy::cast_precision_loss,
    reason = "copper amounts; the ratio only gates timing"
)]
fn ratio(a: u64, b: u64) -> f64 {
    if b == 0 { 0.0 } else { a as f64 / b as f64 }
}

/// The lowest competing bid and buyout for `target`'s item, scaled to `target`'s stack, across other
/// owners' listings (0 = no competitor). upstream: `AhBot::FindMinPrice` (deterministic min-of-nonzero
/// rather than the iteration-order-dependent original).
fn find_min_price(
    listings: &[EnrichedListing],
    target: &playerbot_world::AhListingRow,
) -> (u64, u64) {
    let mut min_bid = 0u64;
    let mut min_buyout = 0u64;
    let target_count = u64::from(target.item_count);
    for other in listings {
        let row = &other.row;
        if row.item_entry != target.item_entry || row.owner == target.owner || row.item_count == 0 {
            continue;
        }
        let scale = |v: u32| u64::from(v) / u64::from(row.item_count) * target_count;
        let effective = {
            let live = scale(row.current_bid);
            if live != 0 {
                live
            } else {
                scale(row.start_bid)
            }
        };
        let buyout = scale(row.buyout);
        if effective != 0 {
            min_bid = min_nonzero(min_bid, effective);
        }
        if buyout != 0 {
            min_buyout = min_nonzero(min_buyout, buyout);
        }
    }
    (min_bid, min_buyout)
}

fn min_nonzero(current: u64, candidate: u64) -> u64 {
    if current == 0 {
        candidate
    } else {
        current.min(candidate)
    }
}

#[cfg(test)]
mod tests {
    // Assertions index fixtures whose length is checked first.
    #![expect(clippy::indexing_slicing)]
    use super::*;
    use crate::random_mgr::ahbot::categories::{Category, Cell};
    use crate::random_mgr::ahbot::{AhbotItem, SYSTEM_CHARACTER_GUID};
    use playerbot_world::{AhListingRow, MockAhbotStore};

    fn min_rng(lo: u32, _hi: u32) -> u32 {
        lo
    }

    fn cfg() -> AhbotTickConfig {
        AhbotTickConfig {
            enabled: true,
            ..AhbotTickConfig::default()
        }
    }

    fn bag_with(item_id: u32, buy_price: i32) -> AvailableBag {
        let cell = Cell {
            category: Category::Trade,
            quality: 1,
        };
        let mut bag = AvailableBag::default();
        bag.by_cell.insert(cell, vec![item_id]);
        bag.items.insert(
            item_id,
            AhbotItem {
                class_id: 7,
                quality: 1,
                item_level: 10,
                default_level: 10,
                sell_price: 1000,
                buy_price,
                max_stack: 1,
                rarity: 0.0,
            },
        );
        bag
    }

    fn listing(id: u32, item: u32, owner: u32, start_bid: u32, buyout: u32) -> EnrichedListing {
        EnrichedListing {
            row: AhListingRow {
                id,
                house: 0,
                item_entry: item,
                item_count: 1,
                owner,
                start_bid,
                current_bid: 0,
                buyout,
                bidder: 0,
            },
            cells: vec![Cell {
                category: Category::Trade,
                quality: 1,
            }],
        }
    }

    fn run(listings: &[EnrichedListing], bag: &AvailableBag, store: &MockAhbotStore) -> Outcome {
        let mut rng = min_rng;
        plan(Plan {
            house: 0,
            listings,
            bag,
            owners: &[SYSTEM_CHARACTER_GUID],
            cfg: &cfg(),
            store,
            now: 100_000,
            available_money: 1_000_000,
            urand: &mut rng,
        })
    }

    /// A store whose auction-1 buy-delay has already elapsed, so the buy-throttle lets a bid through.
    fn unthrottled_store() -> MockAhbotStore {
        let store = MockAhbotStore::new();
        store.set_time_marker("entry", 1, 0, won::BUY_DELAY, 1);
        store
    }

    #[test]
    fn bids_on_a_cheap_player_listing() {
        let bag = bag_with(2589, 4000); // high buy ceiling
        let listings = vec![listing(1, 2589, 7, 10, 100_000)];
        let out = run(&listings, &bag, &unthrottled_store());
        assert_eq!(out.bids.len(), 1);
        assert_eq!(out.bids[0].auction_id, 1);
        assert!(!out.bids[0].is_buyout);
    }

    #[test]
    fn defers_on_first_sight_then_bids_after_the_delay() {
        // First encounter sets the auction's buy-delay; with no past marker the bid is deferred.
        let bag = bag_with(2589, 4000);
        let listings = vec![listing(1, 2589, 7, 10, 100_000)];
        let out = run(&listings, &bag, &MockAhbotStore::new());
        assert!(out.bids.is_empty());
    }

    #[test]
    fn skips_the_ahbots_own_listings() {
        let bag = bag_with(2589, 4000);
        let listings = vec![listing(1, 2589, SYSTEM_CHARACTER_GUID, 10, 100_000)];
        let out = run(&listings, &bag, &MockAhbotStore::new());
        assert!(out.bids.is_empty());
    }

    #[test]
    fn buys_out_when_the_buyout_is_within_reach() {
        let bag = bag_with(2589, 4000);
        let listings = vec![listing(1, 2589, 7, 40, 50)];
        let out = run(&listings, &bag, &unthrottled_store());
        assert_eq!(out.bids.len(), 1);
        assert!(out.bids[0].is_buyout);
        assert_eq!(out.bids[0].bid, 50);
    }

    #[test]
    fn overpriced_listing_gets_a_negotiation_mail_not_a_bid() {
        let bag = bag_with(2589, 10); // tiny buy ceiling
        let listings = vec![listing(1, 2589, 7, 5000, 9000)];
        let out = run(&listings, &bag, &MockAhbotStore::new());
        assert!(out.bids.is_empty());
        assert_eq!(out.mails.len(), 1);
        assert_eq!(out.mails[0].receiver, 7);
    }

    #[test]
    fn answer_count_cap_blocks_further_buys() {
        let bag = bag_with(2589, 4000);
        let store = MockAhbotStore::new();
        // Trade's per-item cap is 5; seed the answer count above it.
        store.set_answer_count(2589, 6);
        let listings = vec![listing(1, 2589, 7, 10, 100_000)];
        let out = run(&listings, &bag, &store);
        assert!(out.bids.is_empty());
    }

    #[test]
    fn buy_throttle_defers_when_a_future_delay_is_set() {
        let bag = bag_with(2589, 4000);
        let store = MockAhbotStore::new();
        store.set_time_marker("entry", 1, 0, won::BUY_DELAY, 999_999_999);
        let listings = vec![listing(1, 2589, 7, 10, 100_000)];
        let out = run(&listings, &bag, &store);
        assert!(out.bids.is_empty());
    }
}
