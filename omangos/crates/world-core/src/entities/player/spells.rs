//! Character spell persistence (`character_spell`) — load/save/delete + active-flag toggle. Grouped
//! from the by-direction `entities.rs` load/save split. Byte-identical.

use std::collections::HashSet;

use db::PgPool;

use crate::entities::{LoadError, count};

/// Loads a character's known spells as `(all, disabled)`: every learned spell stays in the book; the
/// `active = false` (superseded) rows are also returned so the spellbook can omit them from
/// `SMSG_INITIAL_SPELLS`. Also merges any race/class starter spells from `playercreateinfo_spell`
/// that are absent from `character_spell` (such as the universal `Opening` / `Closing` lock spells
/// `3365` / `6477` / `6478` / `22810`, which CMaNGOS grants on login via `learnDefaultSpells()`
/// without necessarily persisting them to `character_spell`).
///
/// upstream: `Player::_LoadSpells` + `Player::learnDefaultSpells`
pub(crate) async fn load_spells(
    pool: &PgPool,
    guid: i32,
    race: i16,
    class: i16,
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
    let default_rows: Vec<i32> = sqlx::query_scalar(
        "SELECT spell FROM vanilla.playercreateinfo_spell WHERE race = $1 AND class = $2",
    )
    .bind(race)
    .bind(class)
    .fetch_all(pool)
    .await?;
    let defaults = default_rows
        .into_iter()
        .map(|spell| count(spell, "playercreateinfo_spell.spell"))
        .collect::<Result<Vec<u32>, _>>()?;
    merge_default_spells(&mut all, defaults);
    Ok((all, disabled))
}

/// Folds `defaults` (from `playercreateinfo_spell`) into a character's loaded spell list without
/// duplicating any spell already present (active or disabled/superseded) and keeping `all` sorted.
fn merge_default_spells(all: &mut Vec<u32>, defaults: impl IntoIterator<Item = u32>) {
    let mut known: HashSet<u32> = all.iter().copied().collect();
    let mut added = false;
    for spell in defaults {
        if known.insert(spell) {
            all.push(spell);
            added = true;
        }
    }
    if added {
        all.sort_unstable();
    }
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

#[cfg(test)]
mod tests {
    use super::merge_default_spells;

    #[test]
    fn merge_default_spells_adds_missing_opening_spells_without_duplicating_known() {
        let mut known = vec![78, 2457, 2575];
        merge_default_spells(&mut known, [78, 3365, 6478, 22810, 6478]);
        assert_eq!(known, vec![78, 2457, 2575, 3365, 6478, 22810]);
    }

    #[test]
    fn merge_default_spells_keeps_already_loaded_superseded_spell_untouched() {
        let mut known = vec![78, 284];
        merge_default_spells(&mut known, [78, 6603]);
        assert_eq!(known, vec![78, 284, 6603]);
    }
}
