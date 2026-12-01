//! The standalone server-side AuctionHouseBot ("AHbot").
//!
//! upstream: `playerbots/ahbot/AhBot.{h,cpp}`.
//!
//! A server-side economy simulator that keeps the auction house populated and bids on player
//! listings **whether or not any playerbots are logged in**. It is driven by the random-bot manager
//! worker tick ([`crate::random_mgr::update_loop::tick`]) right after the AH price-mirror refresh,
//! self-throttled on [`RandomMgrState::timers`]`.ahbot_check` (the same seed-then-fire cadence as the
//! price mirror). The C++ original ran on its own detached thread every ~15 min; here it is one more
//! cooperative sub-task of the manager loop.
//!
//! Per pass: refresh the rolling per-category supply multipliers, build the available-items bag,
//! scrape every live auction once, then for each faction house run the **buy** phase ([`buy`], =
//! `AhBot::Answer`) then the **sell** phase ([`sell`], = `AhBot::AddAuctions`), and finally prune old
//! history. The history-backed economy (market-price memory, dynamic supply/demand multipliers,
//! history-derived available money, buy/sell throttles, the answer-count cap, negotiation mail) is
//! provided by the [`AhbotStore`]; when the host wires none, the AHbot still runs with neutral
//! market memory.
//!
//! Owner model: the AHbot posts and bids as the single dedicated `AHBot` system character (the C++
//! `AhBot.GUID` configured-guid mode), rather than rotating through random-bot account guids. Both
//! are upstream-supported; the system character keeps the AHbot's conjured stock from entangling with
//! live player-bot inventories.

pub mod buy;
pub mod categories;
pub mod config;
pub mod mail;
pub mod pricing;
pub mod sell;

use std::collections::{HashMap, HashSet};

use playerbot_world::{AhListingRow, AhbotStore, RandomMgrWorld};

pub use config::AhbotTickConfig;

use super::state::RandomMgrState;
use crate::itempool::host as itempool;
use categories::Cell;

/// The dedicated AHbot system character guid that owns its auctions and places its bids. Must match
/// the row seeded by `migrations/characters/0069_ai_playerbot_ahbot.sql`.
pub const SYSTEM_CHARACTER_GUID: u32 = 50_000_000;

/// The three faction auction-house pool codes, matching `auction::HouseType::code`.
const HOUSES: [u8; 3] = [0, 1, 2];

/// A uniformly random valid index into a `len`-element slice using the injected RNG, or `None` when
/// the slice is empty. Centralizes the `usize`↔`u32` conversions so the sell/buy phases stay free of
/// raw casts.
#[must_use]
pub(super) fn random_index(len: usize, urand: &mut dyn FnMut(u32, u32) -> u32) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let hi = u32::try_from(len - 1).unwrap_or(u32::MAX);
    usize::try_from(urand(0, hi)).ok()
}

/// The pricing inputs for one available item, captured once per pass. Prices are computed on demand
/// from these (the C++ recomputes per call), not precomputed. upstream: the `ItemPrototype` fields
/// `PricingStrategy` reads.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AhbotItem {
    /// Item class (`ITEM_CLASS_*`).
    pub class_id: u32,
    /// Item quality (`ITEM_QUALITY_*`).
    pub quality: u32,
    /// Item level (drives the level price multiplier).
    pub item_level: u32,
    /// The level used by the vendorless price fallback: `max(item_level, required_level)`, or the
    /// quest level for quest items. upstream: the `level` in `GetDefaultBuyPrice`.
    pub default_level: u32,
    /// Vendor sell price.
    pub sell_price: u32,
    /// Vendor buy price.
    pub buy_price: i32,
    /// Maximum stack size.
    pub max_stack: u32,
    /// Drop rarity (`GetItemRarity`).
    pub rarity: f32,
}

/// The available-items bag for one pass. upstream: `AvailableItemsBag`.
#[derive(Clone, Debug, Default)]
pub struct AvailableBag {
    /// Item ids the sell phase may post, grouped by `(category, quality)` cell.
    pub by_cell: HashMap<Cell, Vec<u32>>,
    /// Per-item pricing inputs, keyed by item id (presence ⇒ the item passed the filter).
    pub items: HashMap<u32, AhbotItem>,
}

/// A live auction enriched with the `(category, quality)` cells its item belongs to (empty when the
/// item is unavailable). upstream: the `InAuctionItemsBag` categorization.
#[derive(Clone, Debug)]
pub struct EnrichedListing {
    /// The raw auction row.
    pub row: AhListingRow,
    /// The cells the listed item categorizes into (empty = unavailable item).
    pub cells: Vec<Cell>,
}

/// What one AHbot pass did, for the worker's stats log.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct AhbotTickStats {
    /// New auctions posted this pass.
    pub posted: u32,
    /// Player auctions bid on / bought out this pass.
    pub answered: u32,
}

/// Run one AHbot pass if the cadence allows. The first call seeds the timer without scanning. Returns
/// what the pass did, or `None` when skipped/disabled.
pub fn tick(
    state: &mut RandomMgrState,
    world: &dyn RandomMgrWorld,
    cfg: &AhbotTickConfig,
    now_epoch_s: u32,
) -> Option<AhbotTickStats> {
    if !cfg.enabled {
        return None;
    }
    if state.timers.ahbot_check == 0 {
        state.timers.ahbot_check = now_epoch_s;
        return None;
    }
    if now_epoch_s < state.timers.ahbot_check + cfg.update_interval_s {
        return None;
    }
    state.timers.ahbot_check = now_epoch_s;
    // No persistent market memory wired (tests/headless) → the AHbot does nothing: the whole point of
    // the standalone bot is the history-backed economy. The unit tests drive `run` with a store.
    let store = world.ahbot_store()?;
    Some(run(world, store, cfg, now_epoch_s))
}

/// Run one AHbot pass unconditionally (the cadence gate lives in [`tick`]). upstream:
/// `AhBot::ForceUpdate`.
pub fn run(
    world: &dyn RandomMgrWorld,
    store: &dyn AhbotStore,
    cfg: &AhbotTickConfig,
    now_epoch_s: u32,
) -> AhbotTickStats {
    let mut stats = AhbotTickStats::default();

    let owners = world.ahbot_owner_guids();
    if owners.is_empty() {
        // No owner character to attribute auctions to. upstream: the "no bidders available" early-out.
        return stats;
    }

    let unlimited_vendor = world.query_unlimited_vendor_items();
    let bag = build_available_bag(world, cfg, &unlimited_vendor);
    if bag.items.is_empty() {
        // The itempool is not loaded yet (e.g. the manager ticked before content finished loading).
        return stats;
    }

    let now = i64::from(now_epoch_s);
    let mut urand = |lo: u32, hi: u32| world.urand_range(lo, hi);
    let supply = refresh_category_multipliers(store, cfg, now, &mut urand);
    let listings = world.query_auction_listings();

    for house in HOUSES {
        let house_listings: Vec<EnrichedListing> = listings
            .iter()
            .filter(|row| row.house == house)
            .map(|&row| EnrichedListing {
                row,
                cells: categorize_listing(row.item_entry, cfg, &unlimited_vendor),
            })
            .collect();

        // BUY first (= AhBot::Answer), then SELL (= AhBot::AddAuctions), matching the C++ order.
        let active_bids = active_bot_bids(&house_listings, &owners);
        let money = store.available_money(house, cfg.always_available_money, active_bids, now);
        let answered = buy::plan(buy::Plan {
            house,
            listings: &house_listings,
            bag: &bag,
            owners: &owners,
            cfg,
            store,
            now,
            available_money: money,
            urand: &mut urand,
        });
        for bid in &answered.bids {
            world.dispatch_ahbot_bid(bid);
            stats.answered += 1;
        }
        for mail in &answered.mails {
            world.dispatch_ahbot_mail(mail);
        }

        let posts = sell::plan(sell::Plan {
            house,
            listings: &house_listings,
            bag: &bag,
            owners: &owners,
            cfg,
            store,
            supply: &supply,
            now,
            urand: &mut urand,
        });
        for post in &posts {
            world.dispatch_ahbot_post(post);
            stats.posted += 1;
        }
    }

    // Prune market-event rows older than the retention window. upstream: `CleanupHistory`.
    store.cleanup_history(now - i64::from(cfg.history_days) * 86400);

    stats
}

/// The sum of the bids the AHbot already leads in a house — the money it has escrowed. upstream: the
/// `result -= entry->bid` loop in `GetAvailableMoney`.
fn active_bot_bids(listings: &[EnrichedListing], owners: &[u32]) -> u64 {
    listings
        .iter()
        .filter(|l| owners.contains(&l.row.bidder))
        .map(|l| u64::from(l.row.current_bid))
        .sum()
}

/// Build the available-items bag by filtering and categorizing every item prototype. upstream:
/// `AvailableItemsBag::Load`.
fn build_available_bag(
    world: &dyn RandomMgrWorld,
    cfg: &AhbotTickConfig,
    unlimited_vendor: &HashSet<u32>,
) -> AvailableBag {
    use crate::itempool::equip_filter::item_class;
    let mut bag = AvailableBag::default();
    // Faithful coverage caveat: with per-profession `TradeSkill` + consumable subcategories, a trade
    // good / consumable matching no registered subcategory is no longer auctioned (upstream behaves
    // the same — `ItemBag::Add` logs "does not included in any category"). Count those so the
    // deliberate non-coverage is observable rather than reading as a bug.
    let mut uncovered = 0u32;
    itempool::for_each_prototype_with_rarity(|proto, rarity, skills| {
        if !passes_filter(proto, cfg, unlimited_vendor) {
            return;
        }
        let cells = categories::cells_for(proto, skills);
        if cells.is_empty() {
            uncovered += 1;
            return;
        }
        // The vendorless-price fallback level: the quest level for quest items, else max(item, req).
        let default_level = if proto.class_id == item_class::QUEST {
            world.ahbot_quest_item_level(proto.item_id)
        } else {
            proto.item_level.max(proto.required_level)
        };
        for cell in cells {
            bag.by_cell.entry(cell).or_default().push(proto.item_id);
        }
        bag.items.insert(
            proto.item_id,
            AhbotItem {
                class_id: proto.class_id,
                quality: proto.quality,
                item_level: proto.item_level,
                default_level,
                sell_price: proto.sell_price,
                buy_price: proto.buy_price,
                max_stack: proto.stackable.max(1),
                rarity,
            },
        );
    });
    if uncovered > 0 {
        tracing::debug!(
            target: "playerbot::ahbot",
            uncovered,
            cells = bag.by_cell.len(),
            items = bag.items.len(),
            "available bag built — some filter-passing items matched no AHbot subcategory and are \
             intentionally not auctioned (faithful to upstream subcategory coverage)",
        );
    }
    bag
}

/// Refresh the rolling per-cell supply multipliers, re-rolling any that have expired, and return the
/// display-name → multiplier map the sell pricing reads. upstream: `AhBot::CheckCategoryMultipliers`.
fn refresh_category_multipliers(
    store: &dyn AhbotStore,
    cfg: &AhbotTickConfig,
    now: i64,
    urand: &mut dyn FnMut(u32, u32) -> u32,
) -> HashMap<String, f64> {
    use playerbot_world::AhbotCategoryRow;

    let mut existing: HashMap<String, AhbotCategoryRow> = store
        .load_category_rows()
        .into_iter()
        .map(|row| (row.category.clone(), row))
        .collect();

    let mut rows = Vec::new();
    let mut supply = HashMap::new();
    let mut seen = HashSet::new();
    for &category in &categories::ALL {
        for quality in categories::MIN_QUALITY..=categories::MAX_QUALITY {
            let name = Cell { category, quality }.display_name();
            if !seen.insert(name.clone()) {
                continue; // EPIC and LEGENDARY collapse to the same display name.
            }
            let multiplier = match existing.remove(&name) {
                Some(row) if row.expire_time > now && row.multiplier > 0.0 => {
                    let mult = row.multiplier;
                    rows.push(AhbotCategoryRow {
                        category: name.clone(),
                        multiplier: mult,
                        max_auction_count: cfg.max_auction_count,
                        expire_time: row.expire_time,
                    });
                    mult
                }
                _ => {
                    let mult = roll_supply_multiplier(urand);
                    rows.push(AhbotCategoryRow {
                        category: name.clone(),
                        multiplier: mult,
                        max_auction_count: cfg.max_auction_count,
                        expire_time: now + i64::from(urand(4, 7)) * 86400,
                    });
                    mult
                }
            };
            supply.insert(name, multiplier);
        }
    }
    store.replace_category_rows(&rows);
    supply
}

/// Roll a fresh supply multiplier in 1..5, weighted toward the low end. upstream: the `k`/`r` lottery
/// in `CheckCategoryMultipliers`.
fn roll_supply_multiplier(urand: &mut dyn FnMut(u32, u32) -> u32) -> f64 {
    let k = urand(1, 100);
    let r = f64::from(urand(100, 200)) / 100.0;
    if k < 50 {
        r
    } else if k < 80 {
        1.0 + r
    } else if k < 90 {
        2.0 + r
    } else {
        3.0 + r
    }
}

/// The `(category, quality)` cells a live auction's item belongs to, applying the same availability
/// filter as the bag so unavailable items are not counted. upstream: `InAuctionItemsBag::Load`.
fn categorize_listing(
    item_entry: u32,
    cfg: &AhbotTickConfig,
    unlimited_vendor: &HashSet<u32>,
) -> Vec<Cell> {
    let Some(proto) = itempool::prototype(item_entry) else {
        return Vec::new();
    };
    if !passes_filter(&proto, cfg, unlimited_vendor) {
        return Vec::new();
    }
    // Not inside the itempool lock here, so the `TradeSkill` predicates go through the lock-taking
    // host accessor (see `HostSkillMembership`).
    categories::cells_for(&proto, &itempool::HostSkillMembership)
}

/// Whether `proto` is eligible for the AHbot at all. upstream: `ItemBag::Add` + the vendor-unlimited
/// exclusion in `AvailableItemsBag::Load`.
fn passes_filter(
    proto: &playerbot_world::BotItemPrototype,
    cfg: &AhbotTickConfig,
    unlimited_vendor: &HashSet<u32>,
) -> bool {
    use crate::itempool::equip_filter::bonding;

    if proto.bonding == bonding::BIND_WHEN_PICKED_UP || proto.bonding == bonding::BIND_QUEST_ITEM {
        return false;
    }
    if proto.required_level > cfg.max_required_level || proto.item_level > cfg.max_item_level {
        return false;
    }
    if proto.duration > 0 || proto.area != 0 {
        return false;
    }
    if cfg.ignore_item_ids.contains(&proto.item_id) {
        return false;
    }
    let name = proto.name.to_ascii_lowercase();
    if name.contains("qa") || name.contains("test") || name.contains("deprecated") {
        return false;
    }
    if unlimited_vendor.contains(&proto.item_id)
        && !cfg.ignore_vendor_item_ids.contains(&proto.item_id)
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use playerbot_world::{MockAhbotStore, MockRandomMgrEvent, MockRandomMgrWorld};

    fn enabled_cfg() -> AhbotTickConfig {
        AhbotTickConfig {
            enabled: true,
            ..AhbotTickConfig::default()
        }
    }

    #[test]
    fn disabled_does_nothing() {
        let mut state = RandomMgrState::new();
        let world = MockRandomMgrWorld::new();
        let cfg = AhbotTickConfig::default(); // enabled = false
        assert_eq!(tick(&mut state, &world, &cfg, 1000), None);
        assert_eq!(state.timers.ahbot_check, 0);
    }

    #[test]
    fn cadence_seeds_then_skips_without_a_store() {
        // The mock world wires no store, so a fired tick yields None (the AHbot needs market memory).
        let mut state = RandomMgrState::new();
        let world = MockRandomMgrWorld::new();
        let cfg = enabled_cfg();
        assert_eq!(tick(&mut state, &world, &cfg, 1000), None);
        assert_eq!(state.timers.ahbot_check, 1000);
        assert_eq!(
            tick(&mut state, &world, &cfg, 1000 + cfg.update_interval_s - 1),
            None
        );
        assert_eq!(
            tick(&mut state, &world, &cfg, 1000 + cfg.update_interval_s),
            None
        );
    }

    #[test]
    fn run_no_owner_means_no_work() {
        let world = MockRandomMgrWorld::new();
        let store = MockAhbotStore::new();
        let cfg = enabled_cfg();
        assert_eq!(run(&world, &store, &cfg, 5000), AhbotTickStats::default());
        assert!(world.events().is_empty());
    }

    #[test]
    fn run_no_op_when_itempool_unloaded_even_with_owner() {
        let world = MockRandomMgrWorld::new();
        world.set_ahbot_owner_guids(vec![SYSTEM_CHARACTER_GUID]);
        let store = MockAhbotStore::new();
        let cfg = enabled_cfg();
        assert_eq!(run(&world, &store, &cfg, 5000), AhbotTickStats::default());
        assert!(!world.events().iter().any(|e| matches!(
            e,
            MockRandomMgrEvent::AhbotPost(_) | MockRandomMgrEvent::AhbotBid(_)
        )));
    }

    #[test]
    fn supply_multiplier_lottery_stays_in_band() {
        // k<50 path returns r in 1..=2; the highest path returns 3+r in 4..=5.
        let mut low = |_: u32, hi: u32| if hi == 100 { 1 } else { 100 };
        assert!((roll_supply_multiplier(&mut low) - 1.0).abs() < 1e-9);
        let mut high = |lo: u32, hi: u32| if hi == 100 { 99 } else { lo.max(200) };
        let m = roll_supply_multiplier(&mut high);
        assert!((4.0..=5.0).contains(&m), "got {m}");
    }

    #[test]
    fn refresh_keeps_unexpired_and_rerolls_expired() {
        let store = MockAhbotStore::new();
        store.set_category_rows(vec![playerbot_world::AhbotCategoryRow {
            category: "equip.white".to_owned(),
            multiplier: 2.5,
            max_auction_count: 5,
            expire_time: 10_000,
        }]);
        let cfg = AhbotTickConfig::default();
        let mut urand = |lo: u32, _hi: u32| lo;
        let supply = refresh_category_multipliers(&store, &cfg, 5000, &mut urand);
        // The unexpired equip.white row is kept verbatim.
        assert_eq!(supply.get("equip.white").copied(), Some(2.5));
        // Every registered cell got a multiplier and the table was rewritten once. (The broad
        // `trade` base is no longer registered — only its per-profession subcategories are.)
        assert!(supply.contains_key("reagent.green"));
        assert!(supply.contains_key("trade.tailoring.green"));
        assert_eq!(store.category_replacements().len(), 1);
    }

    #[test]
    fn passes_filter_rejects_bop_and_timed_and_vendor_unlimited() {
        use crate::itempool::equip_filter::{bonding, item_class};
        let cfg = AhbotTickConfig::default();
        let unlimited: HashSet<u32> = [4242].into_iter().collect();

        let mut ok = playerbot_world::BotItemPrototype {
            item_id: 100,
            class_id: item_class::TRADE_GOODS,
            quality: 1,
            ..Default::default()
        };
        assert!(passes_filter(&ok, &cfg, &unlimited));
        ok.bonding = bonding::BIND_WHEN_PICKED_UP;
        assert!(!passes_filter(&ok, &cfg, &unlimited));
        ok.bonding = bonding::NO_BIND;
        ok.duration = 3600;
        assert!(!passes_filter(&ok, &cfg, &unlimited));

        let vendor_unlimited = playerbot_world::BotItemPrototype {
            item_id: 4242,
            class_id: item_class::TRADE_GOODS,
            quality: 1,
            ..Default::default()
        };
        assert!(!passes_filter(&vendor_unlimited, &cfg, &unlimited));
    }
}
