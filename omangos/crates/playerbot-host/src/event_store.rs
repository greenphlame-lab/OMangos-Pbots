//! The random-bot manager's persistent event store — the DB side of the
//! `ai_playerbot_random_bots` key-value table (`owner = 0` rows).
//!
//! `RandomPlayerbotMgr` keeps one row per `(bot, event)` to drive every timed
//! decision it makes — `add`/`remove`/`randomize`/`logout`/`login` cooldowns,
//! the per-bot level and `bot_count`, and so on. [`NativeRandomMgrWorld`] (the
//! manager's `RandomMgrWorld` impl, Phase G2) delegates its event-KV methods
//! here. The synchronous methods drive the async pool through a Tokio handle, so
//! they must be called off a Tokio worker (the dedicated bot-manager thread).
//!
//! upstream: classic/src/modules/Bots `RandomPlayerbotMgr::GetValue`/`SetValue`
//! + the `ai_playerbot_random_bots` table (migration `characters/0048`).

use playerbot_world::EventRow;
use sqlx::PgPool;

/// One persisted `(bot, event)` row as the DB stores it (all numerics widen to
/// `bigint`); mapped to/from [`EventRow`]'s `u32` form at the boundary.
#[derive(sqlx::FromRow)]
struct EventDbRow {
    bot: i64,
    event: String,
    value: i64,
    last_change_time: i64,
    valid_in: i64,
    data: String,
}

impl From<EventDbRow> for EventRow {
    fn from(row: EventDbRow) -> Self {
        Self {
            bot: u32::try_from(row.bot).unwrap_or(0),
            event: row.event,
            value: u32::try_from(row.value).unwrap_or(0),
            last_change_time: u32::try_from(row.last_change_time).unwrap_or(0),
            valid_in: u32::try_from(row.valid_in).unwrap_or(0),
            data: row.data,
        }
    }
}

/// The manager's `ai_playerbot_random_bots` event store (manager-owned rows are
/// `owner = 0`). Holds the DB pool and a Tokio handle to drive the async queries
/// from the synchronous [`crate::random_mgr_world`] seam.
pub struct EventStore {
    pool: PgPool,
    rt: tokio::runtime::Handle,
}

impl EventStore {
    /// Build the store over `pool` (the `vanilla`-schema DB) and the runtime `rt`
    /// used to drive its async queries from the synchronous manager seam.
    #[must_use]
    pub fn new(pool: PgPool, rt: tokio::runtime::Handle) -> Self {
        Self { pool, rt }
    }

    /// Every manager event row. upstream: the full `ai_playerbot_random_bots`
    /// scan in `RandomPlayerbotMgr::Init`.
    #[must_use]
    pub fn query_all_events(&self) -> Vec<EventRow> {
        crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_as::<_, EventDbRow>(
                "SELECT bot, event, value, last_change_time, valid_in, data \
                 FROM vanilla.ai_playerbot_random_bots WHERE owner = 0",
            )
            .fetch_all(&self.pool)
            .await
        })
        .map_or_else(
            |err| {
                tracing::error!(?err, "loading random-bot events");
                Vec::new()
            },
            |rows| rows.into_iter().map(EventRow::from).collect(),
        )
    }

    /// Every event row for one bot.
    #[must_use]
    pub fn query_events_for_bot(&self, bot: u32) -> Vec<EventRow> {
        crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query_as::<_, EventDbRow>(
                "SELECT bot, event, value, last_change_time, valid_in, data \
                 FROM vanilla.ai_playerbot_random_bots WHERE owner = 0 AND bot = $1",
            )
            .bind(i64::from(bot))
            .fetch_all(&self.pool)
            .await
        })
        .map_or_else(
            |err| {
                tracing::error!(?err, bot, "loading random-bot events for a bot");
                Vec::new()
            },
            |rows| rows.into_iter().map(EventRow::from).collect(),
        )
    }

    /// Insert or update one event row. upstream: `RandomPlayerbotMgr::SetValue`'s
    /// `REPLACE INTO`.
    pub fn upsert_event(&self, row: &EventRow) {
        let result = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query(
                "INSERT INTO vanilla.ai_playerbot_random_bots \
                     (owner, bot, event, value, last_change_time, valid_in, data) \
                 VALUES (0, $1, $2, $3, $4, $5, $6) \
                 ON CONFLICT (owner, bot, event) DO UPDATE SET \
                     value = EXCLUDED.value, \
                     last_change_time = EXCLUDED.last_change_time, \
                     valid_in = EXCLUDED.valid_in, \
                     data = EXCLUDED.data",
            )
            .bind(i64::from(row.bot))
            .bind(&row.event)
            .bind(i64::from(row.value))
            .bind(i64::from(row.last_change_time))
            .bind(i64::from(row.valid_in))
            .bind(&row.data)
            .execute(&self.pool)
            .await
        });
        if let Err(err) = result {
            tracing::error!(
                ?err,
                bot = row.bot,
                event = row.event,
                "writing random-bot event"
            );
        }
    }

    /// Delete one `(bot, event)` row.
    pub fn delete_event(&self, bot: u32, event: &str) {
        let result = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query(
                "DELETE FROM vanilla.ai_playerbot_random_bots \
                 WHERE owner = 0 AND bot = $1 AND event = $2",
            )
            .bind(i64::from(bot))
            .bind(event)
            .execute(&self.pool)
            .await
        });
        if let Err(err) = result {
            tracing::error!(?err, bot, event, "deleting random-bot event");
        }
    }

    /// Delete every event row for one bot. upstream: `Remove(bot)`.
    pub fn delete_all_events_for_bot(&self, bot: u32) {
        let result = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query("DELETE FROM vanilla.ai_playerbot_random_bots WHERE owner = 0 AND bot = $1")
                .bind(i64::from(bot))
                .execute(&self.pool)
                .await
        });
        if let Err(err) = result {
            tracing::error!(?err, bot, "deleting all random-bot events for a bot");
        }
    }

    /// Wipe every manager event row. upstream: the console `reset` command.
    pub fn delete_all_events(&self) {
        let result = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query("DELETE FROM vanilla.ai_playerbot_random_bots WHERE owner = 0")
                .execute(&self.pool)
                .await
        });
        if let Err(err) = result {
            tracing::error!(?err, "wiping random-bot events");
        }
    }

    /// Add `delta_seconds` to every bot row's `last_change_time`. upstream:
    /// `RandomPlayerbotMgr::SyncEventTimers`.
    pub fn bump_event_times(&self, delta_seconds: u32) {
        let result = crate::rt_bridge::block_anywhere(&self.rt, async {
            sqlx::query(
                "UPDATE vanilla.ai_playerbot_random_bots \
                 SET last_change_time = last_change_time + $1 \
                 WHERE owner = 0 AND bot <> 0",
            )
            .bind(i64::from(delta_seconds))
            .execute(&self.pool)
            .await
        });
        if let Err(err) = result {
            tracing::error!(?err, delta_seconds, "bumping random-bot event timers");
        }
    }
}
