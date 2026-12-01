//! Character spell-cooldown persistence (`character_spell_cooldown`) — load/save. Grouped from the by-direction `entities.rs` load/save split. Byte-identical.
//!
//! Both statements are **runtime** `sqlx::query`s: they read and write migration 0093's `item` and
//! `spell_category` columns, and a checked macro over them would need the frozen `.sqlx` cache
//! regenerated against a database carrying that migration. Both new columns are `integer`, read
//! as `i32` like the `spell`/`category` beside them.

use db::PgPool;
use sqlx::Row as _;

use crate::entities::{LoadError, StoredCooldown};

/// Loads a character's persisted spell + category cooldowns. upstream: `Player::_LoadSpellCooldowns`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a value is out of range.
pub async fn load_cooldowns(
    pool: &PgPool,
    guid_low: i32,
) -> Result<Vec<StoredCooldown>, LoadError> {
    let rows = sqlx::query(
        "SELECT spell, category, expire_unix, item, spell_category \
         FROM vanilla.character_spell_cooldown WHERE character_guid = $1",
    )
    .bind(guid_low)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            let spell: i32 = row.try_get("spell")?;
            let category: i32 = row.try_get("category")?;
            let item: i32 = row.try_get("item")?;
            let spell_category: i32 = row.try_get("spell_category")?;
            Ok(StoredCooldown {
                spell: spell.unsigned_abs(),
                category: category.unsigned_abs(),
                expire_unix: row.try_get("expire_unix")?,
                item: item.unsigned_abs(),
                spell_category: spell_category.unsigned_abs(),
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map_err(LoadError::from)
}

/// Replaces a character's persisted cooldowns with the live set (called on logout / map transfer).
/// upstream: `Player::_SaveSpellCooldowns`.
///
/// # Errors
/// Returns [`LoadError`] if a query fails.
pub async fn save_cooldowns(
    pool: &PgPool,
    guid: u32,
    cooldowns: &[StoredCooldown],
) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "DELETE FROM vanilla.character_spell_cooldown WHERE character_guid = $1",
        guid,
    )
    .execute(&mut *tx)
    .await?;
    for cd in cooldowns {
        sqlx::query(
            "INSERT INTO vanilla.character_spell_cooldown \
             (character_guid, spell, category, expire_unix, item, spell_category) \
             VALUES ($1, $2, $3, $4, $5, $6) \
             ON CONFLICT (character_guid, spell, category) DO NOTHING",
        )
        .bind(guid)
        .bind(i32::try_from(cd.spell).unwrap_or(0))
        .bind(i32::try_from(cd.category).unwrap_or(0))
        .bind(cd.expire_unix)
        .bind(i32::try_from(cd.item).unwrap_or(0))
        .bind(i32::try_from(cd.spell_category).unwrap_or(0))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}
