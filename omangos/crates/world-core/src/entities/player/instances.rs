//! Character entered-instance persistence (`character_instance`) — load/save the bound-instance map. Grouped from the by-direction `entities.rs` load/save split. Byte-identical.

use std::collections::HashMap;

use db::PgPool;

use crate::entities::LoadError;

/// Loads an account's live new-instance throttle entries (`instance_id` → expiry unix second),
/// dropping any already past `now_unix`. upstream: `Player::_LoadCreatedInstanceTimers`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails or the account id is out of range.
pub async fn load_entered_instances(
    pool: &PgPool,
    account_id: u32,
    now_unix: i64,
) -> Result<HashMap<u32, i64>, LoadError> {
    let account = i32::try_from(account_id).map_err(|source| LoadError::OutOfRange {
        field: "account_id",
        value: i64::from(account_id),
        source,
    })?;
    let rows = sqlx::query!(
        "SELECT instance_id, expire_unix FROM vanilla.account_instances_entered \
         WHERE account_id = $1 AND expire_unix > $2",
        account,
        now_unix,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.instance_id.unsigned_abs(), row.expire_unix))
        .collect())
}

/// Replaces an account's persisted new-instance throttle with the live set (called on leave). The
/// DELETE also clears the rows when the live set is empty. upstream: `Player::_SaveNewInstanceIdTimer`.
///
/// # Errors
/// Returns [`LoadError`] if a query fails or the account id is out of range.
pub async fn save_entered_instances(
    pool: &PgPool,
    account_id: u32,
    entries: &[(u32, i64)],
) -> Result<(), LoadError> {
    let account = i32::try_from(account_id).map_err(|source| LoadError::OutOfRange {
        field: "account_id",
        value: i64::from(account_id),
        source,
    })?;
    let mut tx = pool.begin().await?;
    sqlx::query!(
        "DELETE FROM vanilla.account_instances_entered WHERE account_id = $1",
        account,
    )
    .execute(&mut *tx)
    .await?;
    for &(instance_id, expire_unix) in entries {
        sqlx::query!(
            "INSERT INTO vanilla.account_instances_entered (account_id, instance_id, expire_unix) \
             VALUES ($1, $2, $3) ON CONFLICT (account_id, instance_id) DO NOTHING",
            account,
            i32::try_from(instance_id).unwrap_or(0),
            expire_unix,
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}
