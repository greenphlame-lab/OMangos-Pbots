//! AHbot pricing — a faithful port of the C++ `ahbot::PricingStrategy`.
//!
//! upstream: `playerbots/ahbot/PricingStrategy.cpp`.
//!
//! The per-item price is a vendor-derived default scaled by a chain of multipliers — rarity, item
//! level, quality, the rolling per-category supply multiplier, the history-derived category and item
//! demand multipliers, and the global config scalar — then bucketed by [`round_price`]. The sell side
//! short-circuits to the remembered market price when one exists; the buy side never does and looks
//! 12 hours back for its demand sample. The market/demand reads go through the [`AhbotStore`].

use playerbot_world::AhbotStore;

use super::AhbotItem;
use super::config::AhbotTickConfig;
use crate::itempool::rarity::quality;

/// The buy side samples demand as of 12 hours ago. upstream: `GetBuyPrice`'s `time(0) - 3600 * 12`.
const BUY_DEMAND_LOOKBACK_S: i64 = 3600 * 12;

/// Bucket a raw price into the coarse copper denominations the AH uses. upstream:
/// `PricingStrategy::RoundPrice`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "price is a non-negative copper amount floored to u32, matching the C++ cast"
)]
pub fn round_price(price: f64) -> u32 {
    if price < 100.0 {
        return price.max(0.0) as u32;
    }
    if price < 10_000.0 {
        return (price / 100.0) as u32 * 100;
    }
    if price < 100_000.0 {
        return (price / 1_000.0) as u32 * 1_000;
    }
    (price / 10_000.0) as u32 * 10_000
}

/// The rarity price factor for a drop rarity `x`. Rarer items (lower `x`) cost more. upstream:
/// `PricingStrategy::GetRarityPriceMultiplier`.
#[must_use]
pub fn rarity_multiplier(item_rarity: f32) -> f64 {
    let x = f64::from(item_rarity);
    if x < 0.001 {
        return 1.0;
    }
    0.75 + ((140.0 - x) / 50.0).exp() / 6.0
}

/// The item-level price factor. upstream: `PricingStrategy::GetLevelPriceMultiplier`.
#[must_use]
pub fn level_multiplier(item_level: u32) -> f64 {
    let x = 0.1 + f64::from(item_level);
    0.5 + (x / 60.0).exp() / 2.0
}

/// The quality price factor. upstream: `PricingStrategy::GetQualityMultiplier`.
#[must_use]
pub fn quality_multiplier(item_quality: u32, price_quality_multiplier: f64) -> f64 {
    if item_quality == quality::POOR {
        return 1.0;
    }
    f64::from(item_quality).sqrt() * price_quality_multiplier
}

/// The vendor-derived base buy price. upstream: `PricingStrategy::GetDefaultBuyPrice`. The quest-item
/// level is resolved into [`AhbotItem::default_level`] at bag-build (the C++ `quest_template` lookup),
/// so this is the pure arithmetic.
#[must_use]
pub fn default_buy_price(item: &AhbotItem, default_min_price: u32) -> u32 {
    let mut price = item.sell_price;
    let buy = u32::try_from(item.buy_price).unwrap_or(0);
    if buy != 0 {
        price = price.max(buy / 4);
    }
    price = price.saturating_mul(2);
    if price == 0 {
        price = default_min_price
            .saturating_mul(item.default_level)
            .saturating_mul(item.default_level)
            / 40;
    }
    price.max(1)
}

/// The vendor-derived base sell price (`buy * 4 / 3`). upstream: `GetDefaultSellPrice`.
#[must_use]
pub fn default_sell_price(item: &AhbotItem, default_min_price: u32) -> u32 {
    default_buy_price(item, default_min_price) * 4 / 3
}

/// The per-item price the AHbot lists `item` at. Short-circuits to the remembered market price when
/// one exists. upstream: `PricingStrategy::GetSellPrice` (with `ignoreMarket = false`).
#[expect(
    clippy::too_many_arguments,
    reason = "mirrors GetSellPrice's multiplier chain"
)]
#[must_use]
pub fn sell_price(
    item: &AhbotItem,
    item_id: u32,
    demand_key: &str,
    house: u8,
    now: i64,
    supply_multiplier: f64,
    cfg: &AhbotTickConfig,
    store: &dyn AhbotStore,
) -> u32 {
    let market = store.market_price(item_id, house);
    if market > 0 {
        return market;
    }
    let price = f64::from(default_sell_price(item, cfg.default_min_price))
        * supply_multiplier
        * rarity_multiplier(item.rarity)
        * level_multiplier(item.item_level)
        * store.category_price_multiplier(demand_key, now, house)
        * store.item_price_multiplier(item_id, now, house)
        * quality_multiplier(item.quality, cfg.price_quality_multiplier)
        * cfg.price_multiplier;
    round_price(price)
}

/// The per-item price the AHbot will pay for `item`. No market short-circuit; demand is sampled 12h
/// back. upstream: `PricingStrategy::GetBuyPrice`. (The supply multiplier is keyed by the base name
/// in `GetBuyPrice`, which never matches the display-name supply keys, so it is effectively 1.0 —
/// reproduced here by omitting it.)
#[must_use]
pub fn buy_price(
    item: &AhbotItem,
    item_id: u32,
    demand_key: &str,
    house: u8,
    now: i64,
    cfg: &AhbotTickConfig,
    store: &dyn AhbotStore,
) -> u32 {
    let until = now - BUY_DEMAND_LOOKBACK_S;
    let price = f64::from(default_buy_price(item, cfg.default_min_price))
        * rarity_multiplier(item.rarity)
        * level_multiplier(item.item_level)
        * store.category_price_multiplier(demand_key, until, house)
        * store.item_price_multiplier(item_id, until, house)
        * quality_multiplier(item.quality, cfg.price_quality_multiplier)
        * cfg.price_multiplier;
    round_price(price)
}

#[cfg(test)]
mod tests {
    use super::*;
    use playerbot_world::MockAhbotStore;

    fn item(sell: u32, buy: i32, level: u32, quality_v: u32) -> AhbotItem {
        AhbotItem {
            class_id: 0,
            quality: quality_v,
            item_level: level,
            default_level: level,
            sell_price: sell,
            buy_price: buy,
            max_stack: 1,
            rarity: 0.0,
        }
    }

    #[test]
    fn round_price_floors_into_magnitude_buckets() {
        assert_eq!(round_price(42.9), 42);
        assert_eq!(round_price(4299.0), 4200);
        assert_eq!(round_price(42_999.0), 42_000);
        assert_eq!(round_price(429_999.0), 420_000);
    }

    #[test]
    fn default_buy_price_prefers_sell_then_doubles() {
        // max(sell=50, buy/4=100) = 100, doubled = 200.
        assert_eq!(default_buy_price(&item(50, 400, 0, 1), 20), 200);
    }

    #[test]
    fn default_buy_price_falls_back_to_level_curve() {
        // No vendor price: default_min_price * level^2 / 40 = 20 * 1600 / 40 = 800.
        assert_eq!(default_buy_price(&item(0, 0, 40, 1), 20), 800);
    }

    #[test]
    fn sell_short_circuits_to_remembered_market_price() {
        let store = MockAhbotStore::new();
        store.set_market_price(2589, 0, 1234);
        let cfg = AhbotTickConfig::default();
        assert_eq!(
            sell_price(
                &item(1000, 0, 30, 2),
                2589,
                "trade",
                0,
                100,
                1.0,
                &cfg,
                &store
            ),
            1234
        );
    }

    #[test]
    fn sell_exceeds_buy_without_market_or_history() {
        let store = MockAhbotStore::new();
        let cfg = AhbotTickConfig::default();
        let it = item(1000, 0, 30, 2);
        let sell = sell_price(&it, 2589, "trade", 0, 100, 1.0, &cfg, &store);
        let buy = buy_price(&it, 2589, "trade", 0, 100, &cfg, &store);
        assert!(sell >= buy);
    }
}
