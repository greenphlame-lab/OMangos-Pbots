//! Player-corpse persistence, extracted from [`super`](super) (the `entities.rs` monolith split).
//!
//! The corpse database layer: worn-gear snapshot encode/decode, the resurrectable-lifetime staleness
//! check, the `StoredCorpse` DB row, and save/delete/load of corpses (per map + the stale sweep).
//! Pure persistence — the live `PlayerCorpse` entity type stays in `entities.rs`. Byte-identical: the
//! items move verbatim from `entities.rs`.

use db::PgPool;

use super::{Appearance, LoadError, Position};

/// Encodes a corpse's worn-gear snapshot as little-endian `(slot: u8, value: u32)` pairs for the
/// `corpse.equipment` bytea, where `value = display_id | (inventory_type << 24)`. The inverse of
/// [`decode_corpse_equipment`]. upstream: the `corpse.equipmentCache` string in `Corpse::SaveToDB`
/// (we pack bytes rather than space-separated text).
#[must_use]
pub fn encode_corpse_equipment(equipment: &[(u8, u32)]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(equipment.len() * 5);
    for &(slot, value) in equipment {
        bytes.push(slot);
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// Decodes the `corpse.equipment` bytea back into `(slot, value)` pairs. A trailing partial record
/// (corrupt row) is ignored. The inverse of [`encode_corpse_equipment`].
#[must_use]
pub fn decode_corpse_equipment(bytes: &[u8]) -> Vec<(u8, u32)> {
    bytes
        .as_chunks::<5>()
        .0
        .iter()
        .map(|&[slot, b0, b1, b2, b3]| (slot, u32::from_le_bytes([b0, b1, b2, b3])))
        .collect()
}

/// How long an unreclaimed resurrectable corpse lingers before the sweep turns it to bones (unix
/// seconds). upstream: `Corpse::IsExpired` (`m_time < t - 3 * DAY`).
pub const CORPSE_RESURRECTABLE_LIFETIME_SECS: i64 = 3 * 24 * 3600;

/// Whether a resurrectable corpse that died at `death_time` is stale enough to convert to bones as of
/// `now` (both unix seconds): its body has lingered past [`CORPSE_RESURRECTABLE_LIFETIME_SECS`]. The
/// owner-offline check is applied separately by the sweep. upstream: `Corpse::IsExpired` for a
/// `CORPSE_RESURRECTABLE_*` body.
#[must_use]
pub fn corpse_is_stale(death_time: i64, now: i64) -> bool {
    now - death_time >= CORPSE_RESURRECTABLE_LIFETIME_SECS
}

/// One persisted player corpse, as the `corpse` table stores it. The world converts this to/from its
/// in-memory `PlayerCorpse` (which adds the corpse object guid, minted at load). upstream: the row
/// `Corpse::SaveToDB` writes / `Corpse::LoadFromDB` reads.
#[derive(Debug, Clone)]
pub struct StoredCorpse {
    /// The dead character's low guid (the owner; the table's primary key).
    pub owner: u32,
    /// Map / instance the body lies on.
    pub map: u32,
    /// Instance copy id (0 on the open world).
    pub instance: u32,
    /// Death position + facing.
    pub position: Position,
    /// Unix-second time of death (drives the stale-corpse sweep).
    pub death_time: i64,
    /// Native display model.
    pub display_id: u32,
    /// Race id.
    pub race: u8,
    /// Gender.
    pub gender: u8,
    /// Cosmetic appearance bytes.
    pub appearance: Appearance,
    /// Worn gear `(slot, display_id | inventory_type << 24)`.
    pub equipment: Vec<(u8, u32)>,
    /// The dead player's guild id (`CORPSE_FIELD_GUILD`); `0` when guildless.
    pub guild_id: u32,
    /// `CORPSE_FIELD_FLAGS`.
    pub flags: u32,
    /// `CORPSE_FIELD_DYNAMIC_FLAGS`.
    pub dynamic_flags: u32,
    /// PvP rank slot at death, for the insignia loot.
    pub rank_snapshot: u8,
}

/// Inserts or replaces the persisted corpse for `corpse.owner`. One corpse per player (a fresh death
/// overwrites the previous body). upstream: `Corpse::SaveToDB` (which `DELETE`s then `INSERT`s).
///
/// # Errors
/// Returns [`LoadError`] if the upsert fails.
pub async fn save_corpse(pool: &PgPool, corpse: &StoredCorpse) -> Result<(), LoadError> {
    let equipment = encode_corpse_equipment(&corpse.equipment);
    sqlx::query!(
        "INSERT INTO vanilla.corpse \
             (owner_guid, map, instance, position_x, position_y, position_z, orientation, zone, \
              death_time, display_id, race, gender, skin, face, hair_style, hair_color, \
              facial_hair, flags, dynamic_flags, rank_snapshot, equipment, guild_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, \
                 $19, $20, $21, $22) \
         ON CONFLICT (owner_guid) DO UPDATE SET \
             map = EXCLUDED.map, instance = EXCLUDED.instance, position_x = EXCLUDED.position_x, \
             position_y = EXCLUDED.position_y, position_z = EXCLUDED.position_z, \
             orientation = EXCLUDED.orientation, zone = EXCLUDED.zone, \
             death_time = EXCLUDED.death_time, display_id = EXCLUDED.display_id, \
             race = EXCLUDED.race, gender = EXCLUDED.gender, skin = EXCLUDED.skin, \
             face = EXCLUDED.face, hair_style = EXCLUDED.hair_style, \
             hair_color = EXCLUDED.hair_color, facial_hair = EXCLUDED.facial_hair, \
             flags = EXCLUDED.flags, dynamic_flags = EXCLUDED.dynamic_flags, \
             rank_snapshot = EXCLUDED.rank_snapshot, equipment = EXCLUDED.equipment, \
             guild_id = EXCLUDED.guild_id",
        i32::try_from(corpse.owner).unwrap_or(0),
        i32::try_from(corpse.map).unwrap_or(0),
        i32::try_from(corpse.instance).unwrap_or(0),
        corpse.position.x,
        corpse.position.y,
        corpse.position.z,
        corpse.position.orientation,
        i32::try_from(corpse.position.zone).unwrap_or(0),
        corpse.death_time,
        i32::try_from(corpse.display_id).unwrap_or(0),
        i16::from(corpse.race),
        i16::from(corpse.gender),
        i16::from(corpse.appearance.skin),
        i16::from(corpse.appearance.face),
        i16::from(corpse.appearance.hair_style),
        i16::from(corpse.appearance.hair_color),
        i16::from(corpse.appearance.facial_hair),
        i32::from_ne_bytes(corpse.flags.to_ne_bytes()),
        i32::from_ne_bytes(corpse.dynamic_flags.to_ne_bytes()),
        i16::from(corpse.rank_snapshot),
        equipment,
        i32::try_from(corpse.guild_id).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes the persisted corpse for `owner` (on reclaim, resurrection, or conversion to bones — bones
/// are never persisted). upstream: `Corpse::DeleteFromDB`.
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete_corpse(pool: &PgPool, owner: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "DELETE FROM vanilla.corpse WHERE owner_guid = $1",
        i32::try_from(owner).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Loads every persisted corpse on `(map, instance)`, so a freshly started map shows the bodies of
/// players who died there and have since logged off. upstream: `ObjectAccessor::Update`'s corpse load
/// at map create (`Corpse::LoadFromDB`).
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_corpses_for_map(
    pool: &PgPool,
    map: u32,
    instance: u32,
) -> Result<Vec<StoredCorpse>, LoadError> {
    let rows = sqlx::query!(
        "SELECT owner_guid, map, instance, position_x, position_y, position_z, orientation, zone, \
                death_time, display_id, race, gender, skin, face, hair_style, hair_color, \
                facial_hair, flags, dynamic_flags, rank_snapshot, equipment, guild_id \
         FROM vanilla.corpse WHERE map = $1 AND instance = $2",
        i32::try_from(map).unwrap_or(0),
        i32::try_from(instance).unwrap_or(0),
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| StoredCorpse {
            owner: u32::try_from(row.owner_guid).unwrap_or(0),
            map: u32::try_from(row.map).unwrap_or(0),
            instance: u32::try_from(row.instance).unwrap_or(0),
            position: Position {
                map: u32::try_from(row.map).unwrap_or(0),
                zone: u32::try_from(row.zone).unwrap_or(0),
                x: row.position_x,
                y: row.position_y,
                z: row.position_z,
                orientation: row.orientation,
            },
            death_time: row.death_time,
            display_id: u32::try_from(row.display_id).unwrap_or(0),
            race: u8::try_from(row.race).unwrap_or(0),
            gender: u8::try_from(row.gender).unwrap_or(0),
            appearance: Appearance {
                skin: u8::try_from(row.skin).unwrap_or(0),
                face: u8::try_from(row.face).unwrap_or(0),
                hair_style: u8::try_from(row.hair_style).unwrap_or(0),
                hair_color: u8::try_from(row.hair_color).unwrap_or(0),
                facial_hair: u8::try_from(row.facial_hair).unwrap_or(0),
            },
            equipment: decode_corpse_equipment(&row.equipment),
            guild_id: u32::try_from(row.guild_id).unwrap_or(0),
            flags: u32::from_ne_bytes(row.flags.to_ne_bytes()),
            dynamic_flags: u32::from_ne_bytes(row.dynamic_flags.to_ne_bytes()),
            rank_snapshot: u8::try_from(row.rank_snapshot).unwrap_or(0),
        })
        .collect())
}

/// Loads persisted resurrectable corpses whose death is older than `cutoff` (unix seconds) — the
/// stale set the periodic sweep converts to bones / reaps. upstream: `Corpse::IsExpired` (3 days for a
/// resurrectable body) feeding `ObjectAccessor::RemoveOldCorpses`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_stale_corpses(
    pool: &PgPool,
    cutoff: i64,
) -> Result<Vec<StoredCorpse>, LoadError> {
    let rows = sqlx::query!(
        "SELECT owner_guid, map, instance, position_x, position_y, position_z, orientation, zone, \
                death_time, display_id, race, gender, skin, face, hair_style, hair_color, \
                facial_hair, flags, dynamic_flags, rank_snapshot, equipment, guild_id \
         FROM vanilla.corpse WHERE death_time < $1",
        cutoff,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| StoredCorpse {
            owner: u32::try_from(row.owner_guid).unwrap_or(0),
            map: u32::try_from(row.map).unwrap_or(0),
            instance: u32::try_from(row.instance).unwrap_or(0),
            position: Position {
                map: u32::try_from(row.map).unwrap_or(0),
                zone: u32::try_from(row.zone).unwrap_or(0),
                x: row.position_x,
                y: row.position_y,
                z: row.position_z,
                orientation: row.orientation,
            },
            death_time: row.death_time,
            display_id: u32::try_from(row.display_id).unwrap_or(0),
            race: u8::try_from(row.race).unwrap_or(0),
            gender: u8::try_from(row.gender).unwrap_or(0),
            appearance: Appearance {
                skin: u8::try_from(row.skin).unwrap_or(0),
                face: u8::try_from(row.face).unwrap_or(0),
                hair_style: u8::try_from(row.hair_style).unwrap_or(0),
                hair_color: u8::try_from(row.hair_color).unwrap_or(0),
                facial_hair: u8::try_from(row.facial_hair).unwrap_or(0),
            },
            equipment: decode_corpse_equipment(&row.equipment),
            guild_id: u32::try_from(row.guild_id).unwrap_or(0),
            flags: u32::from_ne_bytes(row.flags.to_ne_bytes()),
            dynamic_flags: u32::from_ne_bytes(row.dynamic_flags.to_ne_bytes()),
            rank_snapshot: u8::try_from(row.rank_snapshot).unwrap_or(0),
        })
        .collect())
}
