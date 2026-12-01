//! GM/runtime spawn-row persistence, extracted from [`super`](super) (the `entities.rs` monolith
//! split).
//!
//! Insert/delete of `creature`/`gameobject` spawn rows for GM `.npc add` / `.gobject add` and their
//! removals, the next-spawn-after positional query, and a gameobject spawn-row update. Pure
//! persistence. Byte-identical: the items move verbatim from `entities.rs`.

use db::PgPool;

use super::LoadError;

/// Inserts a GM-spawned creature row at the position, returning the new spawn guid.
/// upstream: `ChatHandler::HandleNpcAddCommand` (`Creature::Create` + `SaveToDB`).
///
/// # Errors
/// Returns [`LoadError`] if the insert fails.
pub async fn insert_creature_spawn(
    pool: &PgPool,
    map: u32,
    entry: u32,
    position: (f32, f32, f32, f32),
) -> Result<u32, LoadError> {
    // Server-assigned in memory (see `db::spawn_ids`): unique and race-free, unlike the old
    // `SELECT MAX(guid)+1` that two concurrent spawns could read identically and collide on.
    let guid = db::spawn_ids::allocate_creature();
    sqlx::query!(
        "INSERT INTO vanilla.creature (guid, id, map, position_x, position_y, position_z, orientation) \
         VALUES ($1, $2, $3, $4::real, $5::real, $6::real, $7::real)",
        i64::from(guid),
        i32::try_from(entry).unwrap_or(0),
        i32::try_from(map).unwrap_or(0),
        position.0,
        position.1,
        position.2,
        position.3,
    )
    .execute(pool)
    .await?;
    Ok(guid)
}

/// Deletes a creature spawn row (`.npc delete`).
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete_creature_spawn(pool: &PgPool, guid: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "DELETE FROM vanilla.creature WHERE guid = $1",
        i64::from(guid),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Inserts a GM-spawned game-object row at the position, returning the new spawn guid.
/// upstream: `ChatHandler::HandleGameObjectAddCommand`.
///
/// # Errors
/// Returns [`LoadError`] if the insert fails.
pub async fn insert_gameobject_spawn(
    pool: &PgPool,
    map: u32,
    entry: u32,
    position: (f32, f32, f32, f32),
) -> Result<u32, LoadError> {
    // Server-assigned in memory (see `db::spawn_ids`): race-free, unlike the old `SELECT MAX(guid)+1`.
    let guid = db::spawn_ids::allocate_gameobject();
    sqlx::query!(
        "INSERT INTO vanilla.gameobject (guid, id, map, position_x, position_y, position_z, orientation) \
         VALUES ($1, $2, $3, $4::real, $5::real, $6::real, $7::real)",
        i64::from(guid),
        i32::try_from(entry).unwrap_or(0),
        i32::try_from(map).unwrap_or(0),
        position.0,
        position.1,
        position.2,
        position.3,
    )
    .execute(pool)
    .await?;
    Ok(guid)
}

/// Deletes a game-object spawn row (`.gobject delete`).
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete_gameobject_spawn(pool: &PgPool, guid: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "DELETE FROM vanilla.gameobject WHERE guid = $1",
        i64::from(guid),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// A spawn's location, for the `.go creature`/`.go object`/`.go next` teleports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpawnLocation {
    /// The spawn's db guid.
    pub guid: u32,
    /// The continent/instance-template map id.
    pub map: u32,
    /// World position.
    pub x: f32,
    /// World position.
    pub y: f32,
    /// World position.
    pub z: f32,
}

/// The first creature (or, with `gameobject`, game-object) spawn whose db guid is at or after
/// `from_guid`, walking the global spawn list in guid order for `.go next`. upstream:
/// `HandleGoNextCommand`'s forward scan over `sObjectMgr.GetCreatureData`/`GetGOData`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn next_spawn_after(
    pool: &PgPool,
    from_guid: u32,
    gameobject: bool,
) -> Result<Option<SpawnLocation>, LoadError> {
    let from = i64::from(from_guid);
    let location = if gameobject {
        sqlx::query!(
            r#"SELECT guid, map, position_x::real AS "x!", position_y::real AS "y!",
                      position_z::real AS "z!"
               FROM vanilla.gameobject WHERE guid >= $1 ORDER BY guid LIMIT 1"#,
            from,
        )
        .fetch_optional(pool)
        .await?
        .map(|row| SpawnLocation {
            guid: u32::try_from(row.guid).unwrap_or(0),
            map: row.map.unsigned_abs(),
            x: row.x,
            y: row.y,
            z: row.z,
        })
    } else {
        sqlx::query!(
            r#"SELECT guid, map, position_x::real AS "x!", position_y::real AS "y!",
                      position_z::real AS "z!"
               FROM vanilla.creature WHERE guid >= $1 ORDER BY guid LIMIT 1"#,
            from,
        )
        .fetch_optional(pool)
        .await?
        .map(|row| SpawnLocation {
            guid: u32::try_from(row.guid).unwrap_or(0),
            map: row.map.unsigned_abs(),
            x: row.x,
            y: row.y,
            z: row.z,
        })
    };
    Ok(location)
}

/// Persists a game object's new position and orientation after a `.gobject move`/`turn`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn update_gameobject_spawn(
    pool: &PgPool,
    guid: u32,
    position: (f32, f32, f32, f32),
) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.gameobject \
         SET position_x = $2::real, position_y = $3::real, position_z = $4::real, \
             orientation = $5::real \
         WHERE guid = $1",
        i64::from(guid),
        position.0,
        position.1,
        position.2,
        position.3,
    )
    .execute(pool)
    .await?;
    Ok(())
}
