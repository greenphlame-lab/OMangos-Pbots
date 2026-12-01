//! Server-side allocator for auction-listing ids.
//!
//! `vanilla.auction.id` was a Postgres `GENERATED ... AS IDENTITY` column, so listing a new auction
//! had to round-trip the INSERT to learn the id. CMaNGOS instead mints the id in memory
//! (`AuctionHouseObject::AddAuction` calls `sObjectMgr.GenerateAuctionID`, an in-process counter), so
//! the listing exists synchronously and the row write can be fire-and-forget. We mirror that here:
//! an `AtomicU32` seeded from `MAX(id)` at startup hands out the next id; the INSERT supplies it
//! explicitly.
//!
//! The world is a **single process**, so this counter is the *sole* allocator — no cross-process
//! race, no DB sequence. A crash between [`allocate`] and the row INSERT leaves a harmless gap;
//! [`seed_from_db`] re-seeds above the persisted `MAX` on restart, so the skipped id is never reused.
//!
//! upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::GenerateAuctionID` / `m_AuctionId`]

use std::sync::atomic::{AtomicU32, Ordering};

use sqlx::PgPool;

/// The next auction id to hand out. Starts at `0` (the unseeded sentinel); [`seed_from_db`] must
/// raise it above the persisted maximum before any auction is listed.
static NEXT_AUCTION_ID: AtomicU32 = AtomicU32::new(0);

/// How close to `u32::MAX` the allocator may climb before logging an exhaustion warning.
const EXHAUSTION_MARGIN: u32 = 1024;

/// Hands out the next unused auction id.
///
/// Monotonic and lock-free: a relaxed `fetch_add` suffices because each caller only needs a value
/// distinct from every other caller's. A returned `0` means the allocator was never
/// [`seed_from_db`]-ed (programmer error: a listing ran before startup seeding); a value within
/// [`EXHAUSTION_MARGIN`] of `u32::MAX` means the id space is nearly exhausted. Both are logged at
/// `error` rather than panicking.
#[must_use]
pub fn allocate() -> u32 {
    let id = NEXT_AUCTION_ID.fetch_add(1, Ordering::Relaxed);
    if id == 0 {
        tracing::error!(
            "auction id allocator handed out 0: seed_from_db was not run before listing"
        );
    } else if id >= u32::MAX - EXHAUSTION_MARGIN {
        tracing::error!(id, "auction id space is nearly exhausted");
    }
    id
}

/// Sets the next id the allocator will hand out. Used by [`seed_from_db`]; exposed for tests that
/// need a deterministic starting point.
pub fn seed(next_id: u32) {
    NEXT_AUCTION_ID.store(next_id, Ordering::Relaxed);
}

/// Seeds the allocator from the persisted auction table: the next id is `MAX(id) + 1`.
///
/// Must run **once at startup**, after migrations and before any code path can list an auction;
/// otherwise [`allocate`] hands out `0` and collides with existing rows. Seeding above the current
/// `MAX` guarantees fresh ids never alias a row that survived a restart.
///
/// # Errors
/// Returns the `sqlx` error if the `MAX(id)` query fails.
pub async fn seed_from_db(pool: &PgPool) -> Result<(), sqlx::Error> {
    let max: i32 =
        sqlx::query_scalar!("SELECT COALESCE(MAX(id), 0) AS \"max!\" FROM vanilla.auction")
            .fetch_one(pool)
            .await?;
    // `max` is a non-negative id; clamp the (impossible) negative case to 0 so the next id is at
    // worst 1, never wrapping.
    let next = u32::try_from(max).unwrap_or(0).saturating_add(1);
    seed(next);
    tracing::info!(
        next_auction_id = next,
        "seeded auction id allocator from DB"
    );
    Ok(())
}
