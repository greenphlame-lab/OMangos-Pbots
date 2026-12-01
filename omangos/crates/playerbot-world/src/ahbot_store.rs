//! `AhbotStore` — the persistent market-memory the standalone AuctionHouseBot reads and writes.
//!
//! Backs the history-dependent halves of the C++ `ahbot` module: market-price memory
//! (`ahbot_price`), dynamic supply/demand multipliers and the buy/sell throttles + answer-count cap +
//! negotiation-mail dedup (`ahbot_history`), and the rolling per-category supply multiplier
//! (`ahbot_category`). Split into its own trait (rather than swelling [`RandomMgrWorld`]) because the
//! surface is large and self-contained; [`RandomMgrWorld::ahbot_store`](crate::RandomMgrWorld::ahbot_store)
//! hands the AHbot loop a `&dyn AhbotStore`. The production impl lives in `playerbot-host`;
//! [`MockAhbotStore`] (feature `mock`) is a configurable in-memory stub for the AHbot unit tests.
//!
//! Every method takes the wall-clock (`now`/`until`) explicitly so the AHbot loop stays deterministic
//! under test.

/// `won` discriminants stored in `ahbot_history`. Values 0–3 are real market-event records; 4–6 are
/// throttle / dedup markers whose `buy_time` is the next-allowed time. upstream: the `AHBOT_WON_*`
/// macros.
pub mod won {
    /// A bot auction expired unsold.
    pub const EXPIRE: u8 = 0;
    /// A player won (bought) a bot auction — income to the AHbot.
    pub const PLAYER: u8 = 1;
    /// The AHbot won (bought) a player auction — outlay by the AHbot.
    pub const SELF_BUY: u8 = 2;
    /// The AHbot placed a (non-winning) bid on a player auction.
    pub const BID: u8 = 3;
    /// Buy-throttle marker: the next time the AHbot may bid on this key.
    pub const BUY_DELAY: u8 = 4;
    /// Sell-throttle marker: the next time the AHbot may re-list this key.
    pub const SELL_DELAY: u8 = 5;
    /// Negotiation-mail dedup marker.
    pub const SEND_MAIL: u8 = 6;
}

/// One market-event row to append to `ahbot_history`. upstream: the `INSERT INTO ahbot_history` in
/// `AhBot::AddToHistory`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AhbotHistoryRow {
    /// Unix seconds the event happened.
    pub buy_time: i64,
    /// Item template entry.
    pub item_id: u32,
    /// The winning/placed bid.
    pub bid: u32,
    /// The listing buyout.
    pub buyout: u32,
    /// `won` discriminant (see [`won`]).
    pub won: u8,
    /// Category display name.
    pub category: String,
    /// Auction-house pool code (0/1/2).
    pub house: u8,
}

/// One `ahbot_category` row: the rolling per-category supply multiplier. upstream: the `ahbot_category`
/// table rows `CheckCategoryMultipliers` reads/writes.
#[derive(Clone, Debug, PartialEq)]
pub struct AhbotCategoryRow {
    /// Category display name.
    pub category: String,
    /// Supply price multiplier.
    pub multiplier: f64,
    /// Per-cell auction cap snapshot.
    pub max_auction_count: u32,
    /// Unix seconds the multiplier expires and is re-rolled.
    pub expire_time: i64,
}

/// Persistent AHbot market memory. See the module docs.
pub trait AhbotStore: Send + Sync {
    /// The remembered market price per item for a house (0 = none). Rounded. upstream:
    /// `PricingStrategy::GetMarketPrice`.
    fn market_price(&self, item: u32, house: u8) -> u32;

    /// Fold `price` into the remembered market price (running average). upstream:
    /// `AhBot::updateMarketPrice`.
    fn update_market_price(&self, item: u32, price: u32, house: u8);

    /// The category demand multiplier: `1.0 + (# distinct 5-day buckets of player-won sales of this
    /// category at/under `until`)`. upstream: `PricingStrategy::GetCategoryPriceMultiplier`.
    fn category_price_multiplier(&self, category: &str, until: i64, house: u8) -> f64;

    /// The item demand multiplier, the per-item analogue of
    /// [`category_price_multiplier`](Self::category_price_multiplier). upstream:
    /// `PricingStrategy::GetItemPriceMultiplier`.
    fn item_price_multiplier(&self, item: u32, until: i64, house: u8) -> f64;

    /// The AHbot's spendable money for a house: `always_available + passive regen since the last
    /// purchase + (player-paid − bot-spent) − the bot's currently-escrowed bids`. Never negative.
    /// upstream: `AhBot::GetAvailableMoney` (the active-bid sum is supplied by the caller from the
    /// live scrape).
    fn available_money(
        &self,
        house: u8,
        always_available: u32,
        active_bot_bids: u64,
        now: i64,
    ) -> i64;

    /// How many times the AHbot has bought/bid this item in `house` within the last `within` seconds.
    /// upstream: `AhBot::GetAnswerCount` (`won` in {2,3}).
    fn answer_count(&self, item: u32, house: u8, within: u32, now: i64) -> u32;

    /// Read a throttle/dedup marker's next-allowed time (0 = unset). `namespace` is the marker key
    /// space (a category name, `"item"`, or `"entry"`). upstream: `AhBot::GetTime`.
    fn get_time(&self, namespace: &str, id: u32, house: u8, kind: u8) -> i64;

    /// Set a throttle/dedup marker (replaces any existing marker for the key). upstream:
    /// `AhBot::SetTime`.
    fn set_time(&self, namespace: &str, id: u32, house: u8, kind: u8, value: i64);

    /// Append a market-event row. upstream: the history insert in `AhBot::AddToHistory`.
    fn add_history(&self, row: &AhbotHistoryRow);

    /// Drop the buy-delay markers for an item after it is answered, so a fresh delay is rolled next
    /// pass. upstream: the `DELETE FROM ahbot_history WHERE item=? AND won=4` at the end of `Answer`.
    fn clear_buy_delay(&self, item: u32, house: u8);

    /// Load every `ahbot_category` row. upstream: the read in `AhBot::CheckCategoryMultipliers`.
    fn load_category_rows(&self) -> Vec<AhbotCategoryRow>;

    /// Replace the whole `ahbot_category` table with `rows`. upstream: the `DELETE` + per-category
    /// `INSERT` in `AhBot::CheckCategoryMultipliers`.
    fn replace_category_rows(&self, rows: &[AhbotCategoryRow]);

    /// Delete market-event rows older than `before` (unix seconds). upstream: `AhBot::CleanupHistory`.
    fn cleanup_history(&self, before: i64);

    /// Reset the AHbot's persisted market memory for the `/ahbot expire` admin command: clear the
    /// rolling per-category supply multipliers (so the next pass re-rolls them) and shift every
    /// market-history row back one day (so remembered events are aged out faster). upstream: the
    /// `DELETE FROM ahbot_category` + `UPDATE ahbot_history SET buytime = buytime - 3600 * 24` in
    /// `AhBot::HandleCommand`'s `expire` branch.
    fn expire_history(&self);
}

#[cfg(any(test, feature = "mock"))]
pub use mock_impl::MockAhbotStore;

#[cfg(any(test, feature = "mock"))]
mod mock_impl {
    use std::collections::HashMap;

    use parking_lot::Mutex;

    use super::{AhbotCategoryRow, AhbotHistoryRow, AhbotStore};

    /// A configurable in-memory [`AhbotStore`] for the AHbot unit tests. Reads return neutral
    /// "no-history" defaults (market price 0, multipliers 1.0, answer count 0, markers 0) unless a
    /// test seeds them; writes are recorded for assertions.
    #[derive(Default)]
    pub struct MockAhbotStore {
        inner: Mutex<State>,
    }

    #[derive(Default)]
    struct State {
        market_prices: HashMap<(u32, u8), u32>,
        category_mult: HashMap<String, f64>,
        item_mult: HashMap<u32, f64>,
        answer_counts: HashMap<u32, u32>,
        times: HashMap<(String, u32, u8, u8), i64>,
        category_rows: Vec<AhbotCategoryRow>,
        // Recorded writes.
        market_updates: Vec<(u32, u32, u8)>,
        time_sets: Vec<(String, u32, u8, u8, i64)>,
        history: Vec<AhbotHistoryRow>,
        category_replacements: Vec<Vec<AhbotCategoryRow>>,
    }

    impl MockAhbotStore {
        #[must_use]
        pub fn new() -> Self {
            Self::default()
        }

        pub fn set_market_price(&self, item: u32, house: u8, price: u32) {
            self.inner.lock().market_prices.insert((item, house), price);
        }
        pub fn set_category_multiplier(&self, category: &str, mult: f64) {
            self.inner
                .lock()
                .category_mult
                .insert(category.to_owned(), mult);
        }
        pub fn set_item_multiplier(&self, item: u32, mult: f64) {
            self.inner.lock().item_mult.insert(item, mult);
        }
        pub fn set_answer_count(&self, item: u32, count: u32) {
            self.inner.lock().answer_counts.insert(item, count);
        }
        pub fn set_time_marker(&self, namespace: &str, id: u32, house: u8, kind: u8, value: i64) {
            self.inner
                .lock()
                .times
                .insert((namespace.to_owned(), id, house, kind), value);
        }
        pub fn set_category_rows(&self, rows: Vec<AhbotCategoryRow>) {
            self.inner.lock().category_rows = rows;
        }

        #[must_use]
        pub fn market_updates(&self) -> Vec<(u32, u32, u8)> {
            self.inner.lock().market_updates.clone()
        }
        #[must_use]
        pub fn history(&self) -> Vec<AhbotHistoryRow> {
            self.inner.lock().history.clone()
        }
        #[must_use]
        pub fn time_sets(&self) -> Vec<(String, u32, u8, u8, i64)> {
            self.inner.lock().time_sets.clone()
        }
        #[must_use]
        pub fn category_replacements(&self) -> Vec<Vec<AhbotCategoryRow>> {
            self.inner.lock().category_replacements.clone()
        }
    }

    impl AhbotStore for MockAhbotStore {
        fn market_price(&self, item: u32, house: u8) -> u32 {
            self.inner
                .lock()
                .market_prices
                .get(&(item, house))
                .copied()
                .unwrap_or(0)
        }
        fn update_market_price(&self, item: u32, price: u32, house: u8) {
            let mut g = self.inner.lock();
            g.market_updates.push((item, price, house));
            g.market_prices.insert((item, house), price);
        }
        fn category_price_multiplier(&self, category: &str, _until: i64, _house: u8) -> f64 {
            self.inner
                .lock()
                .category_mult
                .get(category)
                .copied()
                .unwrap_or(1.0)
        }
        fn item_price_multiplier(&self, item: u32, _until: i64, _house: u8) -> f64 {
            self.inner
                .lock()
                .item_mult
                .get(&item)
                .copied()
                .unwrap_or(1.0)
        }
        fn available_money(
            &self,
            _house: u8,
            always_available: u32,
            active_bot_bids: u64,
            _now: i64,
        ) -> i64 {
            // Neutral no-history result: the flat budget minus what is already escrowed.
            (i64::from(always_available) - i64::try_from(active_bot_bids).unwrap_or(i64::MAX))
                .max(0)
        }
        fn answer_count(&self, item: u32, _house: u8, _within: u32, _now: i64) -> u32 {
            self.inner
                .lock()
                .answer_counts
                .get(&item)
                .copied()
                .unwrap_or(0)
        }
        fn get_time(&self, namespace: &str, id: u32, house: u8, kind: u8) -> i64 {
            self.inner
                .lock()
                .times
                .get(&(namespace.to_owned(), id, house, kind))
                .copied()
                .unwrap_or(0)
        }
        fn set_time(&self, namespace: &str, id: u32, house: u8, kind: u8, value: i64) {
            let mut g = self.inner.lock();
            g.time_sets
                .push((namespace.to_owned(), id, house, kind, value));
            g.times
                .insert((namespace.to_owned(), id, house, kind), value);
        }
        fn add_history(&self, row: &AhbotHistoryRow) {
            self.inner.lock().history.push(row.clone());
        }
        fn clear_buy_delay(&self, item: u32, house: u8) {
            self.inner.lock().times.remove(&(
                "item".to_owned(),
                item,
                house,
                super::won::BUY_DELAY,
            ));
        }
        fn load_category_rows(&self) -> Vec<AhbotCategoryRow> {
            self.inner.lock().category_rows.clone()
        }
        fn replace_category_rows(&self, rows: &[AhbotCategoryRow]) {
            let mut g = self.inner.lock();
            g.category_replacements.push(rows.to_vec());
            g.category_rows = rows.to_vec();
        }
        fn cleanup_history(&self, before: i64) {
            self.inner.lock().history.retain(|r| r.buy_time >= before);
        }
        fn expire_history(&self) {
            let mut g = self.inner.lock();
            g.category_rows.clear();
            for row in &mut g.history {
                row.buy_time -= 3600 * 24;
            }
        }
    }
}
