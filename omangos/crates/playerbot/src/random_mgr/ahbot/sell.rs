//! The AHbot sell phase — a port of `AhBot::AddAuctions` / `AhBot::AddAuction`.
//!
//! upstream: `playerbots/ahbot/AhBot.cpp`.
//!
//! For each `(category, quality)` cell, top the house up to the per-cell auction cap by posting
//! randomly chosen available items at randomized stack sizes and prices — but only once each item's
//! sell-throttle has elapsed (and not so long ago that it is stale). The per-item price comes from
//! [`pricing`], short-circuiting to the remembered market price, and posting nudges that market price.

use std::collections::HashMap;

use playerbot_world::{AhbotPost, AhbotStore, won};

use super::categories::Cell;
use super::config::AhbotTickConfig;
use super::pricing::{self, round_price};
use super::{AhbotItem, AvailableBag, EnrichedListing};

/// The inputs to one house's sell pass. Bundled to keep the call free of a long argument list.
pub struct Plan<'a> {
    /// The target pool code (0/1/2).
    pub house: u8,
    /// This house's live auctions (enriched with their cells).
    pub listings: &'a [EnrichedListing],
    /// The available-items bag.
    pub bag: &'a AvailableBag,
    /// The AHbot owner-guid pool.
    pub owners: &'a [u32],
    /// AHbot config.
    pub cfg: &'a AhbotTickConfig,
    /// Persistent market memory.
    pub store: &'a dyn AhbotStore,
    /// Display-name → supply multiplier (this pass's `CheckCategoryMultipliers`).
    pub supply: &'a HashMap<String, f64>,
    /// Wall-clock (unix seconds).
    pub now: i64,
    /// Injected RNG.
    pub urand: &'a mut dyn FnMut(u32, u32) -> u32,
}

/// Plan the new auctions to post in `p.house` this pass. upstream: the per-category `AddAuctions` loop.
#[must_use]
pub fn plan(p: Plan) -> Vec<AhbotPost> {
    let Plan {
        house,
        listings,
        bag,
        owners,
        cfg,
        store,
        supply,
        now,
        urand,
    } = p;
    if owners.is_empty() {
        return Vec::new();
    }

    // In-auction counts measured from the live scrape. upstream: `InAuctionItemsBag::GetCount`.
    let mut cell_count: HashMap<Cell, u32> = HashMap::new();
    let mut item_count: HashMap<(Cell, u32), u32> = HashMap::new();
    for listing in listings {
        for &cell in &listing.cells {
            *cell_count.entry(cell).or_default() += 1;
            *item_count
                .entry((cell, listing.row.item_entry))
                .or_default() += 1;
        }
    }

    let max_count = cfg.max_auction_count;
    let mut posts = Vec::new();

    for (&cell, available) in &bag.by_cell {
        if available.is_empty() || cell_count.get(&cell).copied().unwrap_or(0) >= max_count {
            continue;
        }
        let max_items = cell.category.default_max_item_count();

        // upstream: `for (i = 0; i <= maxAllowedAuctionCount && size > 0 && count < max; ++i)`.
        for _ in 0..=max_count {
            if cell_count.get(&cell).copied().unwrap_or(0) >= max_count {
                break;
            }
            let Some(pick) = super::random_index(available.len(), urand) else {
                continue;
            };
            let Some(&item_id) = available.get(pick) else {
                continue;
            };
            let Some(item) = bag.items.get(&item_id) else {
                continue;
            };
            if max_items > 0 && item_count.get(&(cell, item_id)).copied().unwrap_or(0) >= max_items
            {
                continue;
            }

            // Sell-throttle: only list once the item's sell-delay has elapsed and is not stale.
            // upstream: the `GetSellTime` gate in `AddAuctions`.
            let sell_time = get_sell_time(store, cell, item_id, item, house, now, cfg, urand);
            let age = now - sell_time;
            if age < 0 || age > i64::from(cfg.max_sell_interval) {
                continue;
            }

            let Some(post) = build_post(
                house, cell, item_id, item, owners, cfg, store, supply, now, urand,
            ) else {
                continue;
            };
            *cell_count.entry(cell).or_default() += 1;
            *item_count.entry((cell, item_id)).or_default() += 1;
            posts.push(post);
        }
    }

    posts
}

/// The next time `item` may be re-listed, advancing (and persisting) the per-item and per-category
/// sell-delay markers. upstream: `AhBot::GetSellTime`.
#[expect(clippy::too_many_arguments, reason = "mirrors GetSellTime's inputs")]
fn get_sell_time(
    store: &dyn AhbotStore,
    cell: Cell,
    item_id: u32,
    item: &AhbotItem,
    house: u8,
    now: i64,
    cfg: &AhbotTickConfig,
    urand: &mut dyn FnMut(u32, u32) -> u32,
) -> i64 {
    let item_time = store
        .get_time("item", item_id, house, won::SELL_DELAY)
        .max(store.get_time("item", item_id, house, won::BUY_DELAY));
    if item_time > now {
        return item_time;
    }
    let result = item_time;
    let cat = cell.display_name();
    let mut category_time = store
        .get_time(&cat, 0, house, won::SELL_DELAY)
        .max(store.get_time(&cat, 0, house, won::BUY_DELAY))
        .max(now);
    let mut next_item = now;
    let rarity = pricing::rarity_multiplier(item.rarity);
    category_time += i64::from(urand(
        cfg.item_sell_min_interval,
        cfg.item_sell_max_interval,
    ));
    next_item += jitter_scaled(
        urand(cfg.item_sell_min_interval, cfg.item_sell_max_interval),
        rarity,
    );
    next_item = next_item.max(category_time);
    store.set_time(&cat, 0, house, won::SELL_DELAY, category_time);
    store.set_time("item", item_id, house, won::SELL_DELAY, next_item);
    if result != 0 { result } else { next_item }
}

/// `seconds * factor` as `i64`, for the rarity-scaled throttle jitter. upstream: the
/// `urand(...) * rarity` term.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a bounded positive interval scaled by a small factor, floored to i64 as upstream"
)]
fn jitter_scaled(seconds: u32, factor: f64) -> i64 {
    (f64::from(seconds) * factor.max(0.0)) as i64
}

/// Build one new auction for `item_id`. Returns `None` when the item prices to nothing. upstream:
/// `AhBot::AddAuction`.
#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the upstream AddAuction parameter set"
)]
fn build_post(
    house: u8,
    cell: Cell,
    item_id: u32,
    item: &AhbotItem,
    owners: &[u32],
    cfg: &AhbotTickConfig,
    store: &dyn AhbotStore,
    supply: &HashMap<String, f64>,
    now: i64,
    urand: &mut dyn FnMut(u32, u32) -> u32,
) -> Option<AhbotPost> {
    let owner = *owners.get(super::random_index(owners.len(), urand)?)?;
    let supply_mult = supply.get(&cell.display_name()).copied().unwrap_or(1.0);

    // upstream: GetSellPrice, then updateMarketPrice, then GetSellPrice again (now market-bound).
    let first = pricing::sell_price(
        item,
        item_id,
        cell.demand_key(),
        house,
        now,
        supply_mult,
        cfg,
        store,
    );
    if first == 0 {
        return None;
    }
    store.update_market_price(item_id, first, house);
    let mut price = pricing::sell_price(
        item,
        item_id,
        cell.demand_key(),
        house,
        now,
        supply_mult,
        cfg,
        store,
    );
    if price == 0 {
        return None;
    }

    let rarity_mult = pricing::rarity_multiplier(item.rarity);
    let stack_max = cell
        .category
        .stack_count(item.max_stack, item.quality, rarity_mult);
    let mut stack = urand(1, stack_max.max(1));
    if price > cfg.stack_reduce_price {
        stack /= (price / cfg.stack_reduce_price).max(1);
    }
    let stack = stack.max(1);

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a 0..=100 probability converted to an integer roll bound, as upstream"
    )]
    let under_price_pct = (cfg.under_price_probability * 100.0)
        .round()
        .clamp(0.0, 100.0) as u32;
    if urand(0, 100) <= under_price_pct {
        let roll = urand(100, 200).max(1);
        price = u32::try_from(u64::from(price) * 100 / u64::from(roll)).unwrap_or(price);
    }

    let bid_price = round_price(f64::from(stack) * f64::from(price));
    let buyout_per = urand(price, price.saturating_mul(4) / 3);
    let buyout_price = round_price(f64::from(stack) * f64::from(buyout_per));

    let duration_s = i64::from(urand(8, 24)) * 3600;
    Some(AhbotPost {
        house,
        owner,
        item_entry: item_id,
        item_count: stack,
        start_bid: bid_price,
        buyout: buyout_price,
        expire_time: now + duration_s,
    })
}

#[cfg(test)]
mod tests {
    // Assertions index fixtures whose length is checked first.
    use super::*;
    use crate::random_mgr::ahbot::SYSTEM_CHARACTER_GUID;
    use crate::random_mgr::ahbot::categories::Category;
    use playerbot_world::MockAhbotStore;

    fn cfg() -> AhbotTickConfig {
        AhbotTickConfig {
            enabled: true,
            max_auction_count: 3,
            under_price_probability: 0.0,
            ..AhbotTickConfig::default()
        }
    }

    fn item() -> AhbotItem {
        AhbotItem {
            class_id: 7,
            quality: 1,
            item_level: 10,
            default_level: 10,
            sell_price: 500,
            buy_price: 0,
            max_stack: 1,
            rarity: 0.0,
        }
    }

    fn bag_with(cell: Cell, id: u32) -> AvailableBag {
        let mut bag = AvailableBag::default();
        bag.by_cell.insert(cell, vec![id]);
        bag.items.insert(id, item());
        bag
    }

    /// An RNG that returns the low bound for index/stack picks but a past time for the sell delay so
    /// the throttle lets the item post immediately.
    fn min_rng(lo: u32, _hi: u32) -> u32 {
        lo
    }

    #[test]
    fn posts_once_the_sell_delay_has_elapsed() {
        let cell = Cell {
            category: Category::Trade,
            quality: 1,
        };
        let bag = bag_with(cell, 2589);
        let store = MockAhbotStore::new();
        // Seed the item's sell-delay in the past so `now - sellTime` is in [0, maxSellInterval].
        store.set_time_marker("item", 2589, 0, won::SELL_DELAY, 1000);
        let mut supply = HashMap::new();
        supply.insert(cell.display_name(), 1.0);
        let mut rng = min_rng;
        let posts = plan(Plan {
            house: 0,
            listings: &[],
            bag: &bag,
            owners: &[SYSTEM_CHARACTER_GUID],
            cfg: &cfg(),
            store: &store,
            supply: &supply,
            now: 2000,
            urand: &mut rng,
        });
        // The single item posts once, then its sell-delay is pushed forward (the throttle), so it is
        // not re-posted this pass even though the cell cap is 3.
        assert_eq!(posts.len(), 1);
        assert!(
            posts
                .iter()
                .all(|p| p.item_entry == 2589 && p.start_bid > 0)
        );
    }

    #[test]
    fn skips_when_the_sell_delay_has_not_elapsed() {
        let cell = Cell {
            category: Category::Trade,
            quality: 1,
        };
        let bag = bag_with(cell, 2589);
        let store = MockAhbotStore::new();
        // A future sell-delay → nothing posts this pass.
        store.set_time_marker("item", 2589, 0, won::SELL_DELAY, 9999);
        let mut supply = HashMap::new();
        supply.insert(cell.display_name(), 1.0);
        let mut rng = min_rng;
        let posts = plan(Plan {
            house: 0,
            listings: &[],
            bag: &bag,
            owners: &[SYSTEM_CHARACTER_GUID],
            cfg: &cfg(),
            store: &store,
            supply: &supply,
            now: 2000,
            urand: &mut rng,
        });
        assert!(posts.is_empty());
    }
}
