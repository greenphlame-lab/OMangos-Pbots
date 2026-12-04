//! Auction-house mirror rebuild — ports `RandomPlayerbotMgr::MirrorAh`.
//!
//! The C++ original at `RandomPlayerbotMgr.cpp:3750` walks every
//! `AuctionHouseObject` (the three faction houses), pulls each
//! `AuctionEntry`, and groups them by item template into
//! `ahMirror[item_id] → Vec<AuctionEntry>`. Entries without a buyout
//! price or a zero item count are skipped — the mirror is only used
//! by the AH-trading strategy to cross-reference "is this item already
//! listed and at what price", so rows that can't actually be purchased
//! are useless to the caller.
//!
//! The Rust version pulls the already-flattened rows from
//! [`RandomMgrWorld::query_ah_rows`] (which on the production impl
//! walks the same three houses) and rebuilds [`RandomMgrState::ah_mirror`]
//! in one pass.

use std::collections::HashMap;

use playerbot_world::{AhMirrorRow, RandomMgrWorld};

use super::state::{AhMirrorEntry, RandomMgrState};

/// Minimum seconds between AH price-mirror rebuilds — the mirror is a slowly-changing market
/// reference, so it does not need the 30 s BG/LFG cadence.
pub const AH_MIRROR_INTERVAL_S: u32 = 60;

/// Rebuild the AH mirror if the cadence allows, returning the number of rows mirrored (or `None`
/// when skipped). The first call seeds the timer without scanning, like the BG/LFG checks. upstream:
/// the AH-update-timer gate around `RandomPlayerbotMgr::RefreshAh`.
pub fn refresh_ah_mirror(
    state: &mut RandomMgrState,
    world: &dyn RandomMgrWorld,
    now_epoch_s: u32,
) -> Option<usize> {
    if state.timers.ah_check == 0 {
        state.timers.ah_check = now_epoch_s;
        return None;
    }
    if now_epoch_s < state.timers.ah_check + AH_MIRROR_INTERVAL_S {
        return None;
    }
    state.timers.ah_check = now_epoch_s;
    Some(mirror_ah(state, world))
}

/// Rebuild the AH mirror. Always runs — the C++ caller gates this on
/// the AH update timer, not on a cadence inside the function itself.
/// Returns the number of rows written into the mirror (useful for
/// stats logging).
pub fn mirror_ah(state: &mut RandomMgrState, world: &dyn RandomMgrWorld) -> usize {
    state.ah_mirror.clear();
    let rows = world.query_ah_rows();
    let mut inserted = 0;
    for row in rows {
        if let Some(entry) = into_mirror_entry(&row) {
            state.ah_mirror.entry(row.item_id).or_default().push(entry);
            inserted += 1;
        }
    }
    inserted
}

/// Convert a raw trait row into the Rust [`AhMirrorEntry`] shape.
/// Returns `None` for rows that would be filtered out by the C++
/// `buyout == 0 || itemCount == 0` guards.
#[must_use]
pub fn into_mirror_entry(row: &AhMirrorRow) -> Option<AhMirrorEntry> {
    if row.buyout == 0 || row.count == 0 {
        return None;
    }
    Some(AhMirrorEntry {
        auction_id: row.auction_id,
        item_id: row.item_id,
        buyout: row.buyout,
        count: row.count,
        owner: row.owner,
        house: row.house,
    })
}

/// The undercut buyout-per-item for posting a `count`-sized stack of `item_id` against the manager's
/// own live mirror. See [`undercut_in`] for the rules.
#[must_use]
pub fn undercut_price(
    state: &RandomMgrState,
    item_id: u32,
    count: u32,
    bot_owner: u32,
    undercut_fraction: f32,
) -> Option<u32> {
    undercut_in(
        &state.ah_mirror,
        item_id,
        count,
        bot_owner,
        undercut_fraction,
    )
}

/// The undercut buyout-per-item for posting a `count`-sized stack of `item_id`, given the bot's own
/// guid (`bot_owner`) so it never undercuts itself, and `undercut_fraction` (a random `0.0..0.1` the
/// caller rolls). Returns `None` when no rival listing of that exact stack size exists — pricing an
/// unlisted item needs the item-base-value valuation (not ported). upstream:
/// `ItemUsageValue::DesiredPricePerItem` (the lowest-rival-listing undercut branch).
fn undercut_in(
    mirror: &HashMap<u32, Vec<AhMirrorEntry>>,
    item_id: u32,
    count: u32,
    bot_owner: u32,
    undercut_fraction: f32,
) -> Option<u32> {
    let lowest = mirror
        .get(&item_id)?
        .iter()
        .filter(|entry| entry.count == count && entry.owner != bot_owner)
        .map(|entry| entry.buyout / entry.count.max(1))
        .min()?;
    if lowest == 0 {
        return None;
    }
    // undercutByMoney = max(1, lowest * frand(0, 0.1)).
    let undercut = crate::num::trunc_f32_u32(
        crate::num::f32_from_u32(lowest) * undercut_fraction.clamp(0.0, 0.1),
    )
    .max(1);
    Some(if undercut < lowest {
        lowest - undercut
    } else {
        lowest.saturating_sub(1)
    })
}

/// A point-in-time copy of the manager's AH price mirror, published to the in-map bots so they can
/// price items for posting without reaching across to the population-manager thread.
///
/// upstream: the bot-side `ItemUsageValue` reads the global `sRandomPlayerbotMgr.ahMirror` directly.
/// Here the manager runs on its own thread and the bots tick in their map tasks, so the mirror is
/// republished into a shared cell (the host's `market` module) after each `RefreshAh`, and a bot
/// loads the latest snapshot lock-free.
#[derive(Clone, Debug, Default)]
pub struct MarketSnapshot {
    by_item: HashMap<u32, Vec<AhMirrorEntry>>,
}

impl MarketSnapshot {
    /// Copy the manager's live mirror into a shareable snapshot.
    #[must_use]
    pub fn from_mirror(mirror: &HashMap<u32, Vec<AhMirrorEntry>>) -> Self {
        Self {
            by_item: mirror.clone(),
        }
    }

    /// How many live listings of `item_id` the auction house `house` holds (0 Alliance, 1 Horde,
    /// 2 neutral). upstream: greenbots `IsMoreProfitableToSellToAHThanToVendor`'s Silvermoon
    /// "3 or more unsold listings of the same item" walk over the faction house.
    #[must_use]
    pub fn listings_of(&self, item_id: u32, house: u8) -> usize {
        self.by_item.get(&item_id).map_or(0, |entries| {
            entries.iter().filter(|entry| entry.house == house).count()
        })
    }

    /// All live buyout listings at `house` priced at or below `max_price` (excluding
    /// `exclude_owner`'s own auctions), sorted cheapest-first.
    #[must_use]
    pub fn house_listings(
        &self,
        house: u8,
        exclude_owner: u32,
        max_price: u32,
    ) -> Vec<AhMirrorEntry> {
        let mut out: Vec<AhMirrorEntry> = self
            .by_item
            .values()
            .flatten()
            .filter(|entry| {
                entry.auction_id != 0
                    && entry.house == house
                    && entry.owner != exclude_owner
                    && entry.buyout > 0
                    && entry.buyout <= max_price
            })
            .copied()
            .collect();
        out.sort_by_key(|entry| (entry.buyout, entry.auction_id));
        out
    }

    /// True when no auctions are mirrored — e.g. before the manager's first `RefreshAh`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_item.is_empty()
    }

    /// The undercut buyout-per-item for posting a `count`-sized stack of `item_id`, reading this
    /// snapshot. See [`undercut_in`] for the rules.
    #[must_use]
    pub fn undercut_price(
        &self,
        item_id: u32,
        count: u32,
        bot_owner: u32,
        undercut_fraction: f32,
    ) -> Option<u32> {
        undercut_in(&self.by_item, item_id, count, bot_owner, undercut_fraction)
    }

    /// The lowest buyout-per-item across every live listing of `item_id` (any stack size), or `None`
    /// when nothing is listed. Feeds the AH-saturation gate (`are_current_ah_listings_too_cheap`).
    /// upstream: `GetAHListingLowestBuyoutPricePerItem`.
    #[must_use]
    pub fn lowest_listing(&self, item_id: u32) -> Option<u32> {
        self.by_item
            .get(&item_id)?
            .iter()
            .filter(|entry| entry.count > 0)
            .map(|entry| entry.buyout / entry.count.max(1))
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use playerbot_world::MockRandomMgrWorld;

    #[test]
    fn empty_world_leaves_mirror_empty() {
        let mut state = RandomMgrState::new();
        let world = MockRandomMgrWorld::new();
        let n = mirror_ah(&mut state, &world);
        assert_eq!(n, 0);
        assert!(state.ah_mirror.is_empty());
    }

    #[test]
    fn refresh_seeds_timer_then_rebuilds_after_the_cadence() {
        let mut state = RandomMgrState::new();
        let world = MockRandomMgrWorld::new();
        world.set_ah_rows(vec![AhMirrorRow {
            auction_id: 1,
            item_id: 6948,
            buyout: 100,
            count: 1,
            owner: 1,
            house: 0,
        }]);
        // First call only seeds the timer (no scan), like the BG/LFG checks.
        assert_eq!(refresh_ah_mirror(&mut state, &world, 1000), None);
        assert!(state.ah_mirror.is_empty());
        // Within the cadence: skipped.
        assert_eq!(
            refresh_ah_mirror(&mut state, &world, 1000 + AH_MIRROR_INTERVAL_S - 1),
            None
        );
        // After the cadence: the mirror is rebuilt.
        assert_eq!(
            refresh_ah_mirror(&mut state, &world, 1000 + AH_MIRROR_INTERVAL_S),
            Some(1)
        );
        assert!(state.ah_mirror.contains_key(&6948));
    }

    #[test]
    fn rows_are_grouped_by_item_id() {
        let mut state = RandomMgrState::new();
        let world = MockRandomMgrWorld::new();
        world.set_ah_rows(vec![
            AhMirrorRow {
                auction_id: 1,
                item_id: 6948,
                buyout: 100,
                count: 1,
                owner: 1,
                house: 0,
            },
            AhMirrorRow {
                auction_id: 2,
                item_id: 6948,
                buyout: 150,
                count: 2,
                owner: 1,
                house: 0,
            },
            AhMirrorRow {
                auction_id: 3,
                item_id: 2589,
                buyout: 50,
                count: 20,
                owner: 1,
                house: 0,
            },
        ]);
        let n = mirror_ah(&mut state, &world);
        assert_eq!(n, 3);

        let bag = state.ah_mirror.get(&6948).expect("item 6948 mirrored");
        assert_eq!(bag.len(), 2);
        assert_eq!(bag.first().map(|a| a.buyout), Some(100));
        assert_eq!(bag.get(1).map(|a| a.buyout), Some(150));

        let linen = state.ah_mirror.get(&2589).expect("item 2589 mirrored");
        assert_eq!(linen.len(), 1);
        assert_eq!(linen.first().map(|a| a.count), Some(20));
    }

    #[test]
    fn rows_without_buyout_or_count_are_filtered() {
        let mut state = RandomMgrState::new();
        let world = MockRandomMgrWorld::new();
        world.set_ah_rows(vec![
            AhMirrorRow {
                auction_id: 1,
                item_id: 1,
                buyout: 0,
                count: 5,
                owner: 1,
                house: 0,
            },
            AhMirrorRow {
                auction_id: 2,
                item_id: 2,
                buyout: 100,
                count: 0,
                owner: 1,
                house: 0,
            },
            AhMirrorRow {
                auction_id: 3,
                item_id: 3,
                buyout: 100,
                count: 5,
                owner: 1,
                house: 0,
            },
        ]);
        let n = mirror_ah(&mut state, &world);
        assert_eq!(n, 1);
        assert!(state.ah_mirror.contains_key(&3));
        assert!(!state.ah_mirror.contains_key(&1));
        assert!(!state.ah_mirror.contains_key(&2));
    }

    #[test]
    fn rebuild_drops_previous_contents() {
        let mut state = RandomMgrState::new();
        state.ah_mirror.entry(999).or_default().push(AhMirrorEntry {
            auction_id: 1,
            item_id: 999,
            buyout: 1,
            count: 1,
            owner: 1,
            house: 0,
        });
        let world = MockRandomMgrWorld::new();
        let _ = mirror_ah(&mut state, &world);
        assert!(state.ah_mirror.is_empty());
    }

    #[test]
    fn undercut_prices_below_the_lowest_rival_listing() {
        let mut state = RandomMgrState::new();
        // Two rivals (owners 1 and 2) selling single linen at 100 and 80; the bot is owner 9.
        state.ah_mirror.insert(
            2589,
            vec![
                AhMirrorEntry {
                    auction_id: 1,
                    item_id: 2589,
                    buyout: 100,
                    count: 1,
                    owner: 1,
                    house: 0,
                },
                AhMirrorEntry {
                    auction_id: 2,
                    item_id: 2589,
                    buyout: 80,
                    count: 1,
                    owner: 2,
                    house: 0,
                },
            ],
        );
        // A 10% undercut of the lowest (80) → 72.
        assert_eq!(undercut_price(&state, 2589, 1, 9, 0.1), Some(72));
        // A zero-roll still undercuts by at least 1 copper.
        assert_eq!(undercut_price(&state, 2589, 1, 9, 0.0), Some(79));
    }

    #[test]
    fn undercut_skips_the_bots_own_and_wrong_stack_listings() {
        let mut state = RandomMgrState::new();
        state.ah_mirror.insert(
            2589,
            vec![
                // The bot's own listing — ignored.
                AhMirrorEntry {
                    auction_id: 1,
                    item_id: 2589,
                    buyout: 50,
                    count: 1,
                    owner: 9,
                    house: 0,
                },
                // A different stack size — ignored.
                AhMirrorEntry {
                    auction_id: 2,
                    item_id: 2589,
                    buyout: 60,
                    count: 5,
                    owner: 1,
                    house: 0,
                },
            ],
        );
        // No rival listing of a single linen exists → no mirror price (needs the base valuation).
        assert_eq!(undercut_price(&state, 2589, 1, 9, 0.1), None);
        // An unlisted item likewise yields nothing.
        assert_eq!(undercut_price(&state, 4242, 1, 9, 0.1), None);
    }

    #[test]
    fn market_snapshot_copies_the_mirror_and_prices_through_it() {
        // Arrange: the manager's live mirror has one rival linen listing at 100.
        let mut state = RandomMgrState::new();
        state.ah_mirror.insert(
            2589,
            vec![AhMirrorEntry {
                auction_id: 1,
                item_id: 2589,
                buyout: 100,
                count: 1,
                owner: 1,
                house: 0,
            }],
        );

        // Act: publish-shaped copy.
        let snapshot = MarketSnapshot::from_mirror(&state.ah_mirror);

        // Assert: the snapshot prices identically to the manager-side view (a 10% undercut → 90),
        // and a later mutation of the manager mirror does not bleed into the captured snapshot.
        assert!(!snapshot.is_empty());
        assert_eq!(snapshot.undercut_price(2589, 1, 9, 0.1), Some(90));
        assert_eq!(undercut_price(&state, 2589, 1, 9, 0.1), Some(90));
        state.ah_mirror.clear();
        assert_eq!(snapshot.undercut_price(2589, 1, 9, 0.1), Some(90));
        assert!(MarketSnapshot::default().is_empty());
    }
}
