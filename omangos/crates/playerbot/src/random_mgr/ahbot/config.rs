//! The runtime config snapshot the AHbot tick consumes.
//!
//! [`AhbotTickConfig`] is the per-tick slice of [`BotConfig`](crate::config::typed::BotConfig)'s
//! `ahbot` section, packed once per tick by [`TickConfig`](crate::random_mgr::update_loop::TickConfig)
//! so the AHbot loop never reaches into the global config. Defaults mirror the C++ `AhBotConfig`.

use std::collections::HashSet;

/// Per-tick AHbot configuration. upstream: the `AhBotConfig` fields read by `AhBot`/`PricingStrategy`.
#[derive(Clone, Debug, PartialEq)]
pub struct AhbotTickConfig {
    /// Master switch (`AhBot.Enabled`). Off by default — the AHbot injects auctions into the live
    /// economy, so it is opt-in.
    pub enabled: bool,
    /// Seconds between AHbot passes (`AhBot.UpdateIntervalInSeconds`).
    pub update_interval_s: u32,
    /// Items above this item level are never posted or bid on (`AhBot.MaxItemLevel`).
    pub max_item_level: u32,
    /// Items above this required level are never posted or bid on (`AhBot.MaxRequiredLevel`).
    pub max_required_level: u32,
    /// Floor price for items with no vendor value (`AhBot.DefaultMinPrice`).
    pub default_min_price: u32,
    /// Global price scale (`AhBot.PriceMultiplier`).
    pub price_multiplier: f64,
    /// Quality price scale (`AhBot.PriceQualityMultiplier`).
    pub price_quality_multiplier: f64,
    /// Flat budget the buy phase spends per house per pass (`AhBot.AlwaysAvailableMoney`). v1 uses
    /// this as-is; v2 derives it from sale history.
    pub always_available_money: u32,
    /// Maximum live auctions per `(category, quality)` cell per house (`AhBot.MaxAuctionCount.*`).
    pub max_auction_count: u32,
    /// Chance (0.0..=1.0) a new auction is posted below its computed price (`AhBot.UnderPriceProbability`).
    pub under_price_probability: f64,
    /// Above this price, stack sizes are scaled down so a single listing is not absurdly expensive
    /// (`AhBot.StackReducePrice`).
    pub stack_reduce_price: u32,
    /// Minimum seconds between AHbot bids on the same item/category (`AhBot.ItemBuyMinInterval`).
    pub item_buy_min_interval: u32,
    /// Maximum of that buy-throttle jitter, and the answer-count window (`AhBot.ItemBuyMaxInterval`).
    pub item_buy_max_interval: u32,
    /// Minimum seconds between AHbot re-lists of the same item/category (`AhBot.ItemSellMinInterval`).
    pub item_sell_min_interval: u32,
    /// Maximum of that sell-throttle jitter (`AhBot.ItemSellMaxInterval`).
    pub item_sell_max_interval: u32,
    /// An item whose sell-delay elapsed more than this long ago is skipped, not re-listed
    /// (`AhBot.MaxSellInterval`).
    pub max_sell_interval: u32,
    /// Days of market history retained before pruning (`AhBot.History.Days`).
    pub history_days: u32,
    /// Send negotiation mail to players whose listings the AHbot finds overpriced (`AhBot.SendMail`).
    pub send_mail: bool,
    /// Item ids the AHbot never touches (`AhBot.IgnoreItemIds`).
    pub ignore_item_ids: HashSet<u32>,
    /// Vendor item ids exempt from the unlimited-vendor exclusion (`AhBot.IgnoreVendorItemIds`).
    pub ignore_vendor_item_ids: HashSet<u32>,
}

impl Default for AhbotTickConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            update_interval_s: 900,
            max_item_level: 199,
            max_required_level: 80,
            default_min_price: 20,
            price_multiplier: 1.0,
            price_quality_multiplier: 1.0,
            always_available_money: 200_000,
            max_auction_count: 5,
            under_price_probability: 0.05,
            stack_reduce_price: 1_000_000,
            item_buy_min_interval: 600,
            item_buy_max_interval: 7200,
            item_sell_min_interval: 600,
            item_sell_max_interval: 7200,
            max_sell_interval: 28800,
            history_days: 30,
            send_mail: true,
            ignore_item_ids: [49283, 52200, 8494, 6345, 6891, 2460, 37164, 34835]
                .into_iter()
                .collect(),
            ignore_vendor_item_ids: [755, 858, 4592, 4593, 1710, 3827, 2455, 3385]
                .into_iter()
                .collect(),
        }
    }
}
