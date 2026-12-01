//! Character aura persistence (`character_aura`) — load/save/delete + remaining-duration update. Grouped from the by-direction `entities.rs` load/save split.
//!
//! Runtime queries, not the checked macros: `.sqlx` is frozen, and the holder-state columns
//! (migrations 0091 and 0092) post-date it.

use db::PgPool;
use sqlx::Row as _;

use crate::auras::HolderState;
use crate::entities::{AuraSnapshot, LoadError, StoredAura};

/// Reads the five holder-state columns of a `character_aura` row: `None` when the row predates
/// them (all NULL), else the saved stacks, charges and per-slot amounts.
fn holder_state_of(row: &sqlx::postgres::PgRow) -> Result<Option<HolderState>, sqlx::Error> {
    let stacks: Option<i32> = row.try_get("stacks")?;
    let charges: Option<i32> = row.try_get("charges")?;
    let amounts: [Option<i32>; 3] = [
        row.try_get("amount1")?,
        row.try_get("amount2")?,
        row.try_get("amount3")?,
    ];
    // NULL on a row saved before migration 0092: an unknown maximum restores no tick position.
    let max_duration_ms: Option<i32> = row.try_get("max_duration_ms")?;
    let (Some(stacks), Some(charges)) = (stacks, charges) else {
        return Ok(None);
    };
    Ok(Some(HolderState {
        stacks: stacks.unsigned_abs(),
        charges: charges.unsigned_abs(),
        amounts: amounts.map(|amount| amount.unwrap_or(0)),
        max_duration_ms: max_duration_ms.unwrap_or(0),
    }))
}

/// The bind values of a holder state: `stacks`, `charges`, `amount1..3`, `max_duration_ms`.
fn holder_state_binds(state: HolderState) -> (i32, i32, [i32; 3], i32) {
    (
        i32::try_from(state.stacks).unwrap_or(i32::MAX),
        i32::try_from(state.charges).unwrap_or(i32::MAX),
        state.amounts,
        state.max_duration_ms,
    )
}

/// Loads a character's persisted auras (the buffs/debuffs the `character_aura` table holds, with
/// their rolled effect values, remaining durations and live holder state). Reused both at login and
/// when a far teleport carries the player to another map (the survivors are re-applied on arrival).
/// upstream: the `character_aura` half of `Player::_LoadAuras`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a value is out of range.
pub async fn load_stored_auras(pool: &PgPool, guid_low: i32) -> Result<Vec<StoredAura>, LoadError> {
    let rows = sqlx::query(
        "SELECT spell, caster_guid, rolled1, rolled2, rolled3, remaining_ms, \
                stacks, charges, amount1, amount2, amount3, max_duration_ms, effect_mask \
         FROM vanilla.character_aura WHERE character_guid = $1",
    )
    .bind(guid_low)
    .fetch_all(pool)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        // NULL on a row saved before migration 0095: every slot, as the holder was then built.
        let effect_mask = row.try_get::<Option<i16>, _>("effect_mask")?.map_or(
            crate::spells::ALL_EFFECTS,
            |mask| {
                u8::try_from(mask).unwrap_or(crate::spells::ALL_EFFECTS)
                    & crate::spells::ALL_EFFECTS
            },
        );
        out.push(StoredAura {
            effect_mask,
            spell: row.try_get::<i32, _>("spell")?.unsigned_abs(),
            caster: u64::from_ne_bytes(row.try_get::<i64, _>("caster_guid")?.to_ne_bytes()),
            rolled: [
                row.try_get::<i32, _>("rolled1")?.cast_unsigned(),
                row.try_get::<i32, _>("rolled2")?.cast_unsigned(),
                row.try_get::<i32, _>("rolled3")?.cast_unsigned(),
            ],
            // Signed straight through: `-1` is upstream's permanent sentinel and must not be
            // flattened onto `0` (an elapsed countdown), which is what
            // `SpellAuraHolder::SetLoadedState` keys permanence off.
            remaining_ms: row.try_get("remaining_ms")?,
            loaded: holder_state_of(&row)?,
        });
    }
    Ok(out)
}

/// Upserts one active aura (applied or refreshed).
///
/// Rows are identified per HOLDER — `(character_guid, spell, caster_guid)` — because a player can
/// carry one holder of a cross-caster-stackable spell PER CASTER, and upstream writes one row per
/// holder. Keyed on the spell alone the second caster's application overwrote the first caster's
/// row instead of persisting beside it. upstream: classic/src/game/Entities/Player.cpp
/// `Player::_SaveAuras` (one `REPLACE INTO character_aura` per `SpellAuraHolder`, over a table keyed
/// `(guid, caster_guid, item_guid, spell)`).
///
/// `remaining_ms` is the duration the holder was applied with. A freshly applied holder only has
/// **no** countdown when it is permanent, so a `0` here is stored as upstream's `-1` sentinel rather
/// than as an already-elapsed `0`; the ambiguity `0` would otherwise carry is the one
/// [`StoredAura::remaining_ms`] exists to remove. (A degenerate holder whose `SpellDuration.dbc`
/// index has no row is also applied with `0` and is *not* permanent, but the expiry sweep drops it
/// and [`delete_aura`] takes its row with it long before any reload.)
///
/// `state` is the holder as it stands after the application — its stack count, charges and
/// per-slot amounts — so a stacking re-application writes the new count. `effect_mask` is the
/// slots the holder was built from (upstream's `effIndexMask`).
///
/// [`StoredAura::remaining_ms`]: crate::entities::StoredAura::remaining_ms
///
/// # Errors
/// Returns [`LoadError`] if the upsert fails.
#[expect(
    clippy::too_many_arguments,
    reason = "one bind per character_aura column the holder writes"
)]
pub async fn save_aura(
    pool: &PgPool,
    guid: u32,
    spell: u32,
    caster: u64,
    rolled: [u32; 3],
    remaining_ms: u32,
    state: HolderState,
    effect_mask: u8,
) -> Result<(), LoadError> {
    let remaining_ms = match i32::try_from(remaining_ms) {
        Ok(0) => StoredAura::PERMANENT,
        Ok(left) => left,
        // Beyond 24 days of countdown; no vanilla aura reaches it, and clamping keeps it finite.
        Err(_) => i32::MAX,
    };
    let (stacks, charges, [amount1, amount2, amount3], max_duration_ms) = holder_state_binds(state);
    sqlx::query(
        "INSERT INTO vanilla.character_aura \
             (character_guid, spell, caster_guid, rolled1, rolled2, rolled3, remaining_ms, \
              stacks, charges, amount1, amount2, amount3, max_duration_ms, effect_mask) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) \
         ON CONFLICT (character_guid, spell, caster_guid) DO UPDATE \
         SET rolled1 = $4, rolled2 = $5, rolled3 = $6, remaining_ms = $7, \
             stacks = $8, charges = $9, amount1 = $10, amount2 = $11, amount3 = $12, \
             max_duration_ms = $13, effect_mask = $14",
    )
    .bind(i32::try_from(guid).unwrap_or(0))
    .bind(i32::try_from(spell).unwrap_or(0))
    .bind(i64::from_ne_bytes(caster.to_ne_bytes()))
    .bind(rolled[0].cast_signed())
    .bind(rolled[1].cast_signed())
    .bind(rolled[2].cast_signed())
    .bind(remaining_ms)
    .bind(stacks)
    .bind(charges)
    .bind(amount1)
    .bind(amount2)
    .bind(amount3)
    .bind(max_duration_ms)
    .bind(i16::from(effect_mask))
    .execute(pool)
    .await?;
    Ok(())
}

/// Removes one ended aura's row (worn off, interrupted, or cancelled) — `caster`'s holder only, so
/// another caster's copy of the same spell keeps its row. upstream:
/// `Player::_SaveAuras`'s per-holder `character_aura` rows.
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete_aura(
    pool: &PgPool,
    guid: u32,
    spell: u32,
    caster: u64,
) -> Result<(), LoadError> {
    sqlx::query(
        "DELETE FROM vanilla.character_aura \
         WHERE character_guid = $1 AND spell = $2 AND caster_guid = $3",
    )
    .bind(i32::try_from(guid).unwrap_or(0))
    .bind(i32::try_from(spell).unwrap_or(0))
    .bind(i64::from_ne_bytes(caster.to_ne_bytes()))
    .execute(pool)
    .await?;
    Ok(())
}

/// Updates the time left and the live state of a player's auras (the periodic save and the
/// map-leave snapshot). The caster identifies WHICH holder of the spell a row belongs to, and the
/// countdown is signed: [`StoredAura::PERMANENT`] for a holder with no deadline, `0` for one whose
/// deadline has already passed. upstream stores the same `GetAuraDuration()` value in the same
/// signed column, beside the holder's `stackcount`, `remaincharges` and `basepoints0..2`.
/// upstream: classic/src/game/Entities/Player.cpp `Player::_SaveAuras`.
///
/// # Errors
/// Returns [`LoadError`] if an update fails.
pub async fn save_aura_remaining(
    pool: &PgPool,
    guid: u32,
    snapshot: &[AuraSnapshot],
) -> Result<(), LoadError> {
    for holder in snapshot {
        let (stacks, charges, [amount1, amount2, amount3], max_duration_ms) =
            holder_state_binds(holder.state);
        sqlx::query(
            "UPDATE vanilla.character_aura \
             SET remaining_ms = $3, stacks = $5, charges = $6, \
                 amount1 = $7, amount2 = $8, amount3 = $9, max_duration_ms = $10 \
             WHERE character_guid = $1 AND spell = $2 AND caster_guid = $4",
        )
        .bind(i32::try_from(guid).unwrap_or(0))
        .bind(i32::try_from(holder.spell).unwrap_or(0))
        .bind(holder.remaining_ms)
        .bind(i64::from_ne_bytes(holder.caster.to_ne_bytes()))
        .bind(stacks)
        .bind(charges)
        .bind(amount1)
        .bind(amount2)
        .bind(amount3)
        .bind(max_duration_ms)
        .execute(pool)
        .await?;
    }
    Ok(())
}
