//! Server-side allocators for GM-spawned creature and gameobject GUIDs.
//!
//! `.npc add` / `.gobject add` append a row to `vanilla.creature` / `vanilla.gameobject` with a fresh
//! GUID. The old path minted it with `INSERT ... SELECT MAX(guid)+1 ... RETURNING guid`, which both
//! round-trips and **races**: two concurrent spawns read the same `MAX` and collide on the primary
//! key. These in-memory counters (seeded from each table's `MAX` at startup, like [`crate::item_ids`])
//! hand out a unique GUID synchronously and lock-free, so the INSERT can supply it explicitly.
//!
//! Creature and gameobject GUIDs are independent spaces (distinct `HighGuid`s upstream), so each gets
//! its own counter. The world is a single process, so these are the sole allocators.
//!
//! upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::GenerateStaticCreatureLowGuid` /
//! `GenerateStaticGameObjectLowGuid`].

use std::sync::atomic::{AtomicU32, Ordering};

use sqlx::PgPool;

static NEXT_CREATURE_GUID: AtomicU32 = AtomicU32::new(0);
static NEXT_GAMEOBJECT_GUID: AtomicU32 = AtomicU32::new(0);

/// How close to `u32::MAX` a counter may climb before logging an exhaustion warning.
const EXHAUSTION_MARGIN: u32 = 1024;

fn next(counter: &AtomicU32, kind: &'static str) -> u32 {
    let guid = counter.fetch_add(1, Ordering::Relaxed);
    if guid == 0 {
        tracing::error!(
            kind,
            "spawn GUID allocator handed out 0: seed_from_db was not run"
        );
    } else if guid >= u32::MAX - EXHAUSTION_MARGIN {
        tracing::error!(kind, guid, "spawn GUID space is nearly exhausted");
    }
    guid
}

/// Hands out the next unused creature spawn GUID.
#[must_use]
pub fn allocate_creature() -> u32 {
    next(&NEXT_CREATURE_GUID, "creature")
}

/// Hands out the next unused gameobject spawn GUID.
#[must_use]
pub fn allocate_gameobject() -> u32 {
    next(&NEXT_GAMEOBJECT_GUID, "gameobject")
}

/// Sets the next GUIDs the creature and gameobject counters will hand out. Used by [`seed_from_db`];
/// exposed for tests.
pub fn seed(next_creature: u32, next_gameobject: u32) {
    NEXT_CREATURE_GUID.store(next_creature, Ordering::Relaxed);
    NEXT_GAMEOBJECT_GUID.store(next_gameobject, Ordering::Relaxed);
}

/// Seeds both counters from their tables' current `MAX(guid) + 1`.
///
/// Must run **once at startup**, after migrations and before any `.npc add` / `.gobject add`;
/// otherwise [`allocate_creature`] / [`allocate_gameobject`] hand out `0`. Seeding above the current
/// `MAX` keeps fresh GUIDs from aliasing a statically-imported or surviving dynamic spawn.
///
/// # Errors
/// Returns the `sqlx` error if either `MAX(guid)` query fails.
pub async fn seed_from_db(pool: &PgPool) -> Result<(), sqlx::Error> {
    // `MAX(guid)` on the content tables comes back as `i64` (their `guid` is wider than
    // item_instance's `integer`); clamp into the `u32` GUID space.
    let creature_max: i64 =
        sqlx::query_scalar!("SELECT COALESCE(MAX(guid), 0) AS \"max!\" FROM vanilla.creature")
            .fetch_one(pool)
            .await?;
    let gameobject_max: i64 =
        sqlx::query_scalar!("SELECT COALESCE(MAX(guid), 0) AS \"max!\" FROM vanilla.gameobject")
            .fetch_one(pool)
            .await?;
    let next_creature = u32::try_from(creature_max).unwrap_or(0).saturating_add(1);
    let next_gameobject = u32::try_from(gameobject_max).unwrap_or(0).saturating_add(1);
    seed(next_creature, next_gameobject);
    tracing::info!(
        next_creature,
        next_gameobject,
        "seeded spawn GUID allocators from DB"
    );
    Ok(())
}
