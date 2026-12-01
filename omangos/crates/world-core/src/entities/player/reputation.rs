//! Character reputation persistence (`character_reputation`) — load + save standings/flags/watched-faction. Grouped from the by-direction `entities.rs` load/save split. Byte-identical.

use std::collections::HashMap;

use db::PgPool;

use crate::entities::LoadError;

/// Loads a character's earned reputations and any persisted faction-state flags (At-War/Inactive).
pub(crate) async fn load_reputations(
    pool: &PgPool,
    guid: i32,
) -> Result<(HashMap<u32, i32>, HashMap<u32, u8>), LoadError> {
    let rows = sqlx::query!(
        "SELECT faction, standing, flags FROM vanilla.character_reputation WHERE character_guid = $1",
        guid,
    )
    .fetch_all(pool)
    .await?;
    let mut standings = HashMap::new();
    let mut flags = HashMap::new();
    for row in rows {
        let faction = row.faction.unsigned_abs();
        standings.insert(faction, row.standing);
        if let Some(f) = row.flags {
            flags.insert(faction, u8::try_from(f).unwrap_or(0));
        }
    }
    Ok((standings, flags))
}

/// Persists one faction's earned standing.
///
/// # Errors
/// Returns [`LoadError`] if the upsert fails.
pub async fn save_reputation(
    pool: &PgPool,
    guid: u32,
    faction: u32,
    standing: i32,
) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query!(
        "INSERT INTO vanilla.character_reputation (character_guid, faction, standing) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (character_guid, faction) DO UPDATE SET standing = $3",
        guid,
        i32::try_from(faction).unwrap_or(0),
        standing,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists one faction's live At-War/Inactive flags. Upserts the row (a faction can be flagged
/// without an earned-standing change). upstream: `ReputationMgr::SaveToDB`'s `flags` column.
///
/// # Errors
/// Returns [`LoadError`] if the upsert fails.
pub async fn save_reputation_flags(
    pool: &PgPool,
    guid: u32,
    faction: u32,
    flags: u8,
) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query!(
        "INSERT INTO vanilla.character_reputation (character_guid, faction, standing, flags) \
         VALUES ($1, $2, 0, $3) \
         ON CONFLICT (character_guid, faction) DO UPDATE SET flags = $3",
        guid,
        i32::try_from(faction).unwrap_or(0),
        i16::from(flags),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists the watched-faction pin. upstream: the `watchedFaction` save in `Player::SaveToDB`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_watched_faction(pool: &PgPool, guid: u32, faction: i32) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).unwrap_or(0);
    sqlx::query!(
        "UPDATE vanilla.character SET watched_faction = $1 WHERE guid = $2",
        faction,
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}
