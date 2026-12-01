//! Character spell persistence (`character_spell`) — load/save/delete + active-flag toggle. Grouped
//! from the by-direction `entities.rs` load/save split. Byte-identical.

use db::PgPool;

use crate::entities::{LoadError, count};

/// Loads a character's known spells as `(all, disabled)`: every learned spell stays in the book; the
/// `active = false` (superseded) rows are also returned so the spellbook can omit them from
/// `SMSG_INITIAL_SPELLS`. upstream: `Player::_LoadSpells` (which keeps inactive spells in the map).
pub(crate) async fn load_spells(
    pool: &PgPool,
    guid: i32,
) -> Result<(Vec<u32>, Vec<u32>), LoadError> {
    let rows = sqlx::query!(
        "SELECT spell, active FROM vanilla.character_spell WHERE character_guid = $1 ORDER BY spell",
        guid,
    )
    .fetch_all(pool)
    .await?;
    let mut all = Vec::with_capacity(rows.len());
    let mut disabled = Vec::new();
    for row in rows {
        let spell = count(row.spell, "spell")?;
        all.push(spell);
        if !row.active {
            disabled.push(spell);
        }
    }
    Ok((all, disabled))
}

/// Persists a freshly learned spell.
///
/// # Errors
/// Returns [`LoadError`] if the insert fails.
pub async fn save_spell(pool: &PgPool, guid: u32, spell: u32) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    let spell = i32::try_from(spell).map_err(|source| LoadError::OutOfRange {
        field: "spell",
        value: i64::from(spell),
        source,
    })?;
    sqlx::query!(
        "INSERT INTO vanilla.character_spell (character_guid, spell, active)
         VALUES ($1, $2, true) ON CONFLICT (character_guid, spell) DO NOTHING",
        guid,
        spell,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Removes a learned spell (`.unlearn`).
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete_spell(pool: &PgPool, guid: u32, spell: u32) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query!(
        "DELETE FROM vanilla.character_spell WHERE character_guid = $1 AND spell = $2",
        guid,
        i32::try_from(spell).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Flips a known spell's `active` flag — `false` when a higher rank supersedes it, `true` when it is
/// reactivated (the higher rank was unlearned). upstream: the `PlayerSpell::active` save in
/// `Player::_SaveSpells`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn set_spell_active(
    pool: &PgPool,
    guid: u32,
    spell: u32,
    active: bool,
) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    let spell = i32::try_from(spell).map_err(|source| LoadError::OutOfRange {
        field: "spell",
        value: i64::from(spell),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.character_spell SET active = $3 WHERE character_guid = $1 AND spell = $2",
        guid,
        spell,
        active,
    )
    .execute(pool)
    .await?;
    Ok(())
}
