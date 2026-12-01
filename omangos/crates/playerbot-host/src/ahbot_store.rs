//! The native [`AhbotStore`] — the AHbot's market-memory backed by the `ai_playerbot_ahbot_*` tables.
//!
//! Every method blocks the calling (random-bot manager) thread on the DB through
//! [`rt_bridge::block_anywhere`](crate::rt_bridge); the AHbot runs on its own ~15-min cadence, so the
//! blocking is off the world hot path. Ports the `CharacterDatabase` queries in `AhBot` /
//! `PricingStrategy` one-for-one against the hand-designed Postgres tables (migration 0070).

use playerbot_world::{AhbotCategoryRow, AhbotHistoryRow, AhbotStore, won};
use sqlx::PgPool;

/// Round a raw price into the coarse AH denominations. Delegates to the ported `PricingStrategy`
/// rounding so the host and the in-crate pricing agree. upstream: `PricingStrategy::RoundPrice`.
fn round_price(price: f64) -> u32 {
    playerbot::random_mgr::ahbot::pricing::round_price(price)
}

/// The native AHbot market-memory store.
pub struct NativeAhbotStore {
    pool: PgPool,
    rt: tokio::runtime::Handle,
}

impl NativeAhbotStore {
    /// Build the store over the characters DB pool and a runtime handle.
    #[must_use]
    pub fn new(pool: PgPool, rt: tokio::runtime::Handle) -> Self {
        Self { pool, rt }
    }

    fn block<F, T>(&self, fut: F) -> T
    where
        F: std::future::Future<Output = T>,
    {
        crate::rt_bridge::block_anywhere(&self.rt, fut)
    }
}

impl AhbotStore for NativeAhbotStore {
    fn market_price(&self, item: u32, house: u8) -> u32 {
        let price = self
            .block(async {
                sqlx::query!(
                    "SELECT price FROM vanilla.ai_playerbot_ahbot_price \
                     WHERE item_id = $1 AND auction_house = $2",
                    i32::try_from(item).unwrap_or(0),
                    i16::from(house),
                )
                .fetch_optional(&self.pool)
                .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, item, "reading AHbot market price");
                None
            });
        price.map_or(0, |row| round_price(row.price))
    }

    fn update_market_price(&self, item: u32, price: u32, house: u8) {
        let result = self.block(async {
            let item_i = i32::try_from(item).unwrap_or(0);
            let house_i = i16::from(house);
            let existing = sqlx::query!(
                "SELECT price FROM vanilla.ai_playerbot_ahbot_price \
                 WHERE item_id = $1 AND auction_house = $2",
                item_i,
                house_i,
            )
            .fetch_optional(&self.pool)
            .await?;
            // Running average toward the new observation, matching `updateMarketPrice`.
            let merged = match existing {
                Some(row) if row.price > 0.0 => f64::midpoint(row.price, f64::from(price)),
                _ => f64::from(price),
            };
            let mut tx = self.pool.begin().await?;
            sqlx::query!(
                "DELETE FROM vanilla.ai_playerbot_ahbot_price \
                 WHERE item_id = $1 AND auction_house = $2",
                item_i,
                house_i,
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query!(
                "INSERT INTO vanilla.ai_playerbot_ahbot_price (item_id, price, auction_house) \
                 VALUES ($1, $2, $3)",
                item_i,
                merged,
                house_i,
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await
        });
        if let Err(err) = result {
            tracing::error!(?err, item, "updating AHbot market price");
        }
    }

    fn category_price_multiplier(&self, category: &str, until: i64, house: u8) -> f64 {
        let count = self
            .block(async {
                sqlx::query_scalar!(
                    r#"SELECT count(*) AS "c!" FROM (
                         SELECT buy_time / (3600 * 24 * 5) AS bucket
                         FROM vanilla.ai_playerbot_ahbot_history
                         WHERE category = $1 AND won = 1 AND buy_time <= $2 AND auction_house = $3
                         GROUP BY bucket
                       ) q"#,
                    category,
                    until,
                    i16::from(house),
                )
                .fetch_one(&self.pool)
                .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, "AHbot category demand multiplier");
                0
            });
        1.0 + count_to_f64(count)
    }

    fn item_price_multiplier(&self, item: u32, until: i64, house: u8) -> f64 {
        let count = self
            .block(async {
                sqlx::query_scalar!(
                    r#"SELECT count(*) AS "c!" FROM (
                         SELECT buy_time / (3600 * 24 * 5) AS bucket
                         FROM vanilla.ai_playerbot_ahbot_history
                         WHERE item_id = $1 AND won = 1 AND buy_time <= $2 AND auction_house = $3
                         GROUP BY bucket
                       ) q"#,
                    i32::try_from(item).unwrap_or(0),
                    until,
                    i16::from(house),
                )
                .fetch_one(&self.pool)
                .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, item, "AHbot item demand multiplier");
                0
            });
        1.0 + count_to_f64(count)
    }

    fn available_money(
        &self,
        house: u8,
        always_available: u32,
        active_bot_bids: u64,
        now: i64,
    ) -> i64 {
        let house_i = i16::from(house);
        let result = self.block(async {
            let rows = sqlx::query!(
                r#"SELECT won AS "won!", COALESCE(SUM(bid), 0) AS "total!"
                   FROM vanilla.ai_playerbot_ahbot_history
                   WHERE auction_house = $1 AND won IN (1, 2)
                   GROUP BY won"#,
                house_i,
            )
            .fetch_all(&self.pool)
            .await?;
            let last_buy = sqlx::query_scalar!(
                r#"SELECT COALESCE(MAX(buy_time), 0) AS "t!"
                   FROM vanilla.ai_playerbot_ahbot_history
                   WHERE auction_house = $1 AND won = 2"#,
                house_i,
            )
            .fetch_one(&self.pool)
            .await?;
            Ok::<_, sqlx::Error>((rows, last_buy))
        });
        let (rows, last_buy) = match result {
            Ok(v) => v,
            Err(err) => {
                tracing::error!(?err, "AHbot available money");
                // Fall back to the flat budget minus escrow.
                return (i64::from(always_available)
                    - i64::try_from(active_bot_bids).unwrap_or(i64::MAX))
                .max(0);
            }
        };
        let mut player_won = 0i64;
        let mut self_spent = 0i64;
        for row in rows {
            match u8::try_from(row.won).unwrap_or(0) {
                won::PLAYER => player_won = row.total,
                won::SELF_BUY => self_spent = row.total,
                _ => {}
            }
        }
        let mut money = i64::from(always_available);
        if last_buy > 0 && now > last_buy {
            money += (now - last_buy) / (3600 * 24) * i64::from(always_available);
        }
        money -= i64::try_from(active_bot_bids).unwrap_or(i64::MAX);
        money += player_won - self_spent;
        money.max(0)
    }

    fn answer_count(&self, item: u32, house: u8, within: u32, now: i64) -> u32 {
        let count = self
            .block(async {
                sqlx::query_scalar!(
                    r#"SELECT count(*) AS "c!" FROM vanilla.ai_playerbot_ahbot_history
                       WHERE item_id = $1 AND won IN (2, 3) AND auction_house = $2 AND buy_time > $3"#,
                    i32::try_from(item).unwrap_or(0),
                    i16::from(house),
                    now - i64::from(within),
                )
                .fetch_one(&self.pool)
                .await
            })
            .unwrap_or_else(|err| {
                tracing::error!(?err, item, "AHbot answer count");
                0
            });
        u32::try_from(count).unwrap_or(0)
    }

    fn get_time(&self, namespace: &str, id: u32, house: u8, kind: u8) -> i64 {
        self.block(async {
            sqlx::query_scalar!(
                r#"SELECT COALESCE(MAX(buy_time), 0) AS "t!"
                   FROM vanilla.ai_playerbot_ahbot_history
                   WHERE item_id = $1 AND won = $2 AND auction_house = $3 AND category = $4"#,
                i32::try_from(id).unwrap_or(0),
                i16::from(kind),
                i16::from(house),
                namespace,
            )
            .fetch_one(&self.pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, namespace, "AHbot get_time");
            0
        })
    }

    fn set_time(&self, namespace: &str, id: u32, house: u8, kind: u8, value: i64) {
        let result = self.block(async {
            let id_i = i32::try_from(id).unwrap_or(0);
            let kind_i = i16::from(kind);
            let house_i = i16::from(house);
            let mut tx = self.pool.begin().await?;
            sqlx::query!(
                "DELETE FROM vanilla.ai_playerbot_ahbot_history \
                 WHERE item_id = $1 AND won = $2 AND auction_house = $3 AND category = $4",
                id_i,
                kind_i,
                house_i,
                namespace,
            )
            .execute(&mut *tx)
            .await?;
            sqlx::query!(
                "INSERT INTO vanilla.ai_playerbot_ahbot_history \
                     (buy_time, item_id, bid, buyout, won, category, auction_house) \
                 VALUES ($1, $2, 0, 0, $3, $4, $5)",
                value,
                id_i,
                kind_i,
                namespace,
                house_i,
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await
        });
        if let Err(err) = result {
            tracing::error!(?err, namespace, "AHbot set_time");
        }
    }

    fn add_history(&self, row: &AhbotHistoryRow) {
        let result = self.block(async {
            sqlx::query!(
                "INSERT INTO vanilla.ai_playerbot_ahbot_history \
                     (buy_time, item_id, bid, buyout, won, category, auction_house) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
                row.buy_time,
                i32::try_from(row.item_id).unwrap_or(0),
                i32::try_from(row.bid).unwrap_or(0),
                i32::try_from(row.buyout).unwrap_or(0),
                i16::from(row.won),
                row.category,
                i16::from(row.house),
            )
            .execute(&self.pool)
            .await
        });
        if let Err(err) = result {
            tracing::error!(?err, "AHbot add_history");
        }
    }

    fn clear_buy_delay(&self, item: u32, house: u8) {
        let result = self.block(async {
            sqlx::query!(
                "DELETE FROM vanilla.ai_playerbot_ahbot_history \
                 WHERE item_id = $1 AND won = $2 AND auction_house = $3",
                i32::try_from(item).unwrap_or(0),
                i16::from(won::BUY_DELAY),
                i16::from(house),
            )
            .execute(&self.pool)
            .await
        });
        if let Err(err) = result {
            tracing::error!(?err, item, "AHbot clear_buy_delay");
        }
    }

    fn load_category_rows(&self) -> Vec<AhbotCategoryRow> {
        self.block(async {
            sqlx::query!(
                "SELECT category, multiplier, max_auction_count, expire_time \
                 FROM vanilla.ai_playerbot_ahbot_category",
            )
            .fetch_all(&self.pool)
            .await
        })
        .map_or_else(
            |err| {
                tracing::error!(?err, "loading AHbot category multipliers");
                Vec::new()
            },
            |rows| {
                rows.into_iter()
                    .map(|r| AhbotCategoryRow {
                        category: r.category,
                        multiplier: r.multiplier,
                        max_auction_count: u32::try_from(r.max_auction_count).unwrap_or(0),
                        expire_time: r.expire_time,
                    })
                    .collect()
            },
        )
    }

    fn replace_category_rows(&self, rows: &[AhbotCategoryRow]) {
        let result = self.block(async {
            let mut tx = self.pool.begin().await?;
            sqlx::query!("DELETE FROM vanilla.ai_playerbot_ahbot_category")
                .execute(&mut *tx)
                .await?;
            for row in rows {
                sqlx::query!(
                    "INSERT INTO vanilla.ai_playerbot_ahbot_category \
                         (category, multiplier, max_auction_count, expire_time) \
                     VALUES ($1, $2, $3, $4)",
                    row.category,
                    row.multiplier,
                    i32::try_from(row.max_auction_count).unwrap_or(0),
                    row.expire_time,
                )
                .execute(&mut *tx)
                .await?;
            }
            tx.commit().await
        });
        if let Err(err) = result {
            tracing::error!(?err, "replacing AHbot category multipliers");
        }
    }

    fn cleanup_history(&self, before: i64) {
        let result = self.block(async {
            sqlx::query!(
                "DELETE FROM vanilla.ai_playerbot_ahbot_history WHERE buy_time < $1",
                before,
            )
            .execute(&self.pool)
            .await
        });
        if let Err(err) = result {
            tracing::error!(?err, "AHbot history cleanup");
        }
    }

    fn expire_history(&self) {
        // The `/ahbot expire` reset: drop the per-category supply multipliers and age every history
        // row back a day, in one transaction. upstream: the `DELETE FROM ahbot_category` +
        // `UPDATE ahbot_history SET buytime = buytime - 3600 * 24` in `AhBot::HandleCommand`.
        let result = self.block(async {
            let mut tx = self.pool.begin().await?;
            sqlx::query!("DELETE FROM vanilla.ai_playerbot_ahbot_category")
                .execute(&mut *tx)
                .await?;
            sqlx::query!(
                "UPDATE vanilla.ai_playerbot_ahbot_history SET buy_time = buy_time - 3600 * 24"
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await
        });
        if let Err(err) = result {
            tracing::error!(?err, "AHbot expire_history");
        }
    }
}

/// A SQL `count(*)` (`i64`, always ≥ 0) as the `f64` the multiplier math wants.
#[expect(
    clippy::cast_precision_loss,
    reason = "a small bounded bucket count; precision loss is irrelevant"
)]
fn count_to_f64(count: i64) -> f64 {
    count.max(0) as f64
}
