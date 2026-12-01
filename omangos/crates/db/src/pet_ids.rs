//! Server-side allocator for pet numbers.
//!
//! Like item GUIDs (see [`crate::item_ids`]), a pet's number is owned by the world process in memory
//! rather than minted by Postgres. In CMaNGOS `ObjectMgr::GeneratePetNumber` keeps a counter seeded
//! from the pet table at startup; we mirror that with an `AtomicU32` instead of the old
//! `pet_number_seq` round-trip, so the number is known synchronously and the row write can be
//! fire-and-forget.
//!
//! The world is a **single process**, so this `AtomicU32` is the sole allocator. A crash between
//! [`allocate`] and the row INSERT just leaves a harmless gap; [`seed_from_db`] re-seeds above the
//! persisted `MAX` on restart, so the skipped number is never reused.
//!
//! upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::GeneratePetNumber` / `m_hiPetNumber`]

use std::sync::atomic::{AtomicU32, Ordering};

use sqlx::PgPool;

/// The next pet number to hand out. `0` is the unseeded sentinel; [`seed_from_db`] raises it above
/// the persisted maximum before any pet is saved.
static NEXT_PET_NUMBER: AtomicU32 = AtomicU32::new(0);

/// How close to `u32::MAX` the allocator may climb before logging an exhaustion warning. Pet numbers
/// are a `u32`; a realistic realm never approaches this, so reaching it signals a leak.
const EXHAUSTION_MARGIN: u32 = 1024;

/// Hands out the next unused pet number.
///
/// Monotonic and lock-free: a relaxed `fetch_add` suffices because each caller only needs a value
/// distinct from every other caller's. A returned `0` means [`seed_from_db`] never ran (a pet was
/// saved before startup seeding); a value within [`EXHAUSTION_MARGIN`] of `u32::MAX` means the space
/// is nearly exhausted. Both are logged at `error` rather than panicking.
#[must_use]
pub fn allocate() -> u32 {
    let number = NEXT_PET_NUMBER.fetch_add(1, Ordering::Relaxed);
    if number == 0 {
        tracing::error!(
            "pet number allocator handed out 0: seed_from_db was not run before pet creation"
        );
    } else if number >= u32::MAX - EXHAUSTION_MARGIN {
        tracing::error!(number, "pet number space is nearly exhausted");
    }
    number
}

/// Sets the next number the allocator will hand out. Used by [`seed_from_db`]; exposed for tests.
pub fn seed(next_number: u32) {
    NEXT_PET_NUMBER.store(next_number, Ordering::Relaxed);
}

/// Seeds the allocator from the persisted pet table: the next number is `MAX(pet_number) + 1`.
///
/// Must run **once at startup**, after migrations and before any pet is saved; otherwise [`allocate`]
/// hands out `0`. Seeding above the current `MAX` keeps fresh numbers from aliasing a surviving row.
///
/// # Errors
/// Returns the `sqlx` error if the `MAX(pet_number)` query fails.
pub async fn seed_from_db(pool: &PgPool) -> Result<(), sqlx::Error> {
    let max: i32 = sqlx::query_scalar!(
        "SELECT COALESCE(MAX(pet_number), 0) AS \"max!\" FROM vanilla.character_pet"
    )
    .fetch_one(pool)
    .await?;
    // `max` is a non-negative existing number; clamp the (impossible) negative case to 0 so the next
    // number is at worst 1, never wrapping.
    let next = u32::try_from(max).unwrap_or(0).saturating_add(1);
    seed(next);
    tracing::info!(
        next_pet_number = next,
        "seeded pet number allocator from DB"
    );
    Ok(())
}
