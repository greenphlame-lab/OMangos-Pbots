//! Server-side allocator for item-instance low GUIDs.
//!
//! In CMaNGOS the world process owns item GUID allocation in memory: `ObjectMgr` keeps an
//! `m_hiItemGuid` counter, seeds it from `MAX(guid)` of the item table at startup, and hands out the
//! next value on each `Item::Create`. We mirror that here rather than letting Postgres mint GUIDs via
//! an identity column, so the server — not the database — is the single source of truth for item
//! identity (the same pattern the guild and group registries already use).
//!
//! The world is a **single process**, so this `AtomicU32` is the *sole* allocator: there is no
//! cross-process race and therefore no need for a DB sequence or advisory lock. A crash between
//! [`allocate`] and the row INSERT simply leaves a harmless gap in the GUID space; on restart
//! [`seed_from_db`] re-seeds above the persisted `MAX`, so the skipped value is never reused and
//! cannot collide.
//!
//! upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::GenerateItemLowGuid` / `m_hiItemGuid`]

use std::sync::atomic::{AtomicU32, Ordering};

use sqlx::PgPool;

/// The next item low GUID to hand out. Starts at `0` (the unseeded sentinel); [`seed_from_db`] must
/// raise it above the persisted maximum before any item is created.
static NEXT_ITEM_GUID: AtomicU32 = AtomicU32::new(0);

/// How close to `u32::MAX` the allocator may climb before we log an exhaustion warning. Item GUIDs
/// are a `u32`; a realistic shard never approaches this, so reaching it signals a leak or runaway.
const EXHAUSTION_MARGIN: u32 = 1024;

/// Hands out the next unused item low GUID.
///
/// Monotonic and lock-free: a relaxed `fetch_add` is sufficient because ordering against other
/// memory is irrelevant — each caller only needs a value distinct from every other caller's.
///
/// A returned `0` means the allocator was never [`seed_from_db`]-ed (programmer error: item
/// creation ran before startup seeding); a value within [`EXHAUSTION_MARGIN`] of `u32::MAX` means
/// the GUID space is nearly exhausted. Both are logged at `error` rather than panicking — the caller
/// gets a GUID either way, but the operator is told the invariant was violated.
#[must_use]
pub fn allocate() -> u32 {
    let guid = NEXT_ITEM_GUID.fetch_add(1, Ordering::Relaxed);
    if guid == 0 {
        tracing::error!(
            "item GUID allocator handed out 0: seed_from_db was not run before item creation"
        );
    } else if guid >= u32::MAX - EXHAUSTION_MARGIN {
        tracing::error!(guid, "item GUID space is nearly exhausted");
    }
    guid
}

/// Sets the next GUID the allocator will hand out.
///
/// Used by [`seed_from_db`]; exposed for tests that need a deterministic starting point.
pub fn seed(next_guid: u32) {
    NEXT_ITEM_GUID.store(next_guid, Ordering::Relaxed);
}

/// Seeds the allocator from the persisted item table: the next GUID is `MAX(item_guid) + 1`.
///
/// This must run **once at startup**, after migrations and before any code path can create an item;
/// otherwise [`allocate`] hands out `0` and collides with existing rows. Seeding above the current
/// `MAX` guarantees fresh GUIDs never alias a row that survived a restart — a crash that left a gap
/// in the sequence is harmless, since the gap is simply skipped.
///
/// # Errors
/// Returns the `sqlx` error if the `MAX(item_guid)` query fails.
pub async fn seed_from_db(pool: &PgPool) -> Result<(), sqlx::Error> {
    let max: i32 = sqlx::query_scalar!(
        "SELECT COALESCE(MAX(item_guid), 0) AS \"max!\" FROM vanilla.item_instance"
    )
    .fetch_one(pool)
    .await?;
    // `max` is a non-negative count of existing rows' GUIDs; clamp the (impossible) negative case to
    // 0 so the next GUID is at worst 1, never wrapping.
    let next = u32::try_from(max).unwrap_or(0).saturating_add(1);
    seed(next);
    tracing::info!(next_item_guid = next, "seeded item GUID allocator from DB");
    Ok(())
}
