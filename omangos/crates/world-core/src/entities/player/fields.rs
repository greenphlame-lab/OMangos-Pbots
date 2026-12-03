//! Character misc-field persistence — the per-character single-field writes plus the action-bar
//! load. Grouped from the by-direction `entities.rs` load/save split (formerly `player_save.rs`).
//! Byte-identical.
//!
//! Position/death-state/timers, action-bar/drunk/taxi, progress/played/money/faction/talent-reset/
//! cinematic, rest/home/bank/explored-zones, and the level-up data read. Pure persistence.

use db::PgPool;

use crate::entities::{
    ActionButton, FRESH_INSTANCE, LoadError, Player, Position, Stats, byte, count, count_i64,
    count16, persistent_player_flags,
};

/// Rewrites an OFFLINE character's saved position: where they will stand at their next login.
///
/// The transport reference and the in-progress flight path are cleared with it — landing somewhere
/// else while still bolted to a deck (or mid-taxi) is how a character comes back stuck. Upstream
/// clears `transguid`/`trans_x`/`trans_y`/`trans_z` and `taxi_path` but deliberately leaves the
/// transport ORIENTATION alone, so `aboard_orientation` is untouched here too.
///
/// upstream: classic/src/game/Entities/Player.cpp [`Player::SavePositionInDB`] (:16530)
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_offline_position(
    pool: &PgPool,
    counter: u32,
    position: Position,
) -> Result<(), LoadError> {
    sqlx::query(
        "UPDATE vanilla.character \
         SET position_x = $1, position_y = $2, position_z = $3, orientation = $4, \
             map = $5, zone = $6, \
             aboard_x = 0, aboard_y = 0, aboard_z = 0, aboard_transport = 0, taxi_path = '' \
         WHERE guid = $7",
    )
    .bind(position.x)
    .bind(position.y)
    .bind(position.z)
    .bind(position.orientation)
    .bind(i32::try_from(position.map).unwrap_or(0))
    .bind(i32::try_from(position.zone).unwrap_or(0))
    .bind(i32::try_from(counter).unwrap_or(0))
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists a player's current position back to `vanilla.character` (on logout / leaving a map).
///
/// # Errors
/// Returns [`LoadError`] if the query fails or a coordinate id is out of range.
pub async fn save_position(pool: &PgPool, player: &Player) -> Result<(), LoadError> {
    let guid = i32::try_from(player.guid.counter()).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(player.guid.counter()),
        source,
    })?;
    let map = i32::try_from(player.position.map).map_err(|source| LoadError::OutOfRange {
        field: "map",
        value: i64::from(player.position.map),
        source,
    })?;
    let zone = i32::try_from(player.position.zone).map_err(|source| LoadError::OutOfRange {
        field: "zone",
        value: i64::from(player.position.zone),
        source,
    })?;
    // The deck reference rides along (upstream: SaveToDB's transguid + trans_x/y/z/o);
    // 0 = not aboard.
    // An elevator rider saves the elevator's spawn counter, `m_transport->GetGUIDLow()`.
    let (aboard_transport, aboard_x, aboard_y, aboard_z, aboard_orientation) = player
        .aboard
        .or_else(|| {
            player
                .elevator
                .map(|(guid, x, y, z, orientation)| (guid.counter(), x, y, z, orientation))
        })
        .map_or((0, 0.0, 0.0, 0.0, 0.0), |(entry, x, y, z, orientation)| {
            (
                i32::try_from(entry).unwrap_or_default(),
                x,
                y,
                z,
                orientation,
            )
        });
    // The instance the character is in, so a logout inside a dungeon/raid returns to the same
    // copy on relogin (0 = the continent). The FRESH_INSTANCE sentinel is a transient
    // login-time request, never a real copy, so it is never persisted. upstream: SaveToDB's
    // `instance` column (GetInstanceId).
    let instance = i32::try_from(
        player
            .instance_id
            .filter(|&id| id != FRESH_INSTANCE)
            .unwrap_or(0),
    )
    .unwrap_or(0);
    sqlx::query!(
        "UPDATE vanilla.character \
         SET map = $1, zone = $2, position_x = $3, position_y = $4, position_z = $5, orientation = $6, \
             aboard_transport = $7, aboard_x = $8, aboard_y = $9, aboard_z = $10, aboard_orientation = $11, \
             instance = $13 \
         WHERE guid = $12",
        map,
        zone,
        player.position.x,
        player.position.y,
        player.position.z,
        player.position.orientation,
        aboard_transport,
        aboard_x,
        aboard_y,
        aboard_z,
        aboard_orientation,
        guid,
        instance,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists the death-relevant snapshot: vitals, player flags (the ghost bit), and where
/// the corpse lies — written at death, release, reclaim, and resurrect, so a relog lands
/// in the same state.
///
/// upstream: `Player::SaveToDB` (health/power/playerFlags) + the corpse table.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_death_state(
    pool: &PgPool,
    counter: u32,
    health: u32,
    power: u32,
    player_flags: u32,
    corpse: Option<(u32, f32, f32, f32)>,
) -> Result<(), LoadError> {
    let guid = i32::try_from(counter).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(counter),
        source,
    })?;
    let (corpse_map, corpse_x, corpse_y, corpse_z) = match corpse {
        Some((map, x, y, z)) => (Some(i32::try_from(map).unwrap_or_default()), x, y, z),
        None => (None, 0.0, 0.0, 0.0),
    };
    let persisted_flags = persistent_player_flags(player_flags);
    sqlx::query!(
        "UPDATE vanilla.character \
         SET health = $1, power = $2, player_flags = $3, \
             corpse_map = $4, corpse_x = $5, corpse_y = $6, corpse_z = $7 \
         WHERE guid = $8",
        i32::try_from(health).unwrap_or(i32::MAX),
        i32::try_from(power).unwrap_or(i32::MAX),
        i32::from_ne_bytes(persisted_flags.to_ne_bytes()),
        corpse_map,
        corpse_x,
        corpse_y,
        corpse_z,
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists the escalating death-expire window. upstream: the `death_expire_time` save in
/// `Player::SaveToDB`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_death_expire(
    pool: &PgPool,
    counter: u32,
    death_expire_time: i64,
) -> Result<(), LoadError> {
    let guid = i32::try_from(counter).unwrap_or(0);
    sqlx::query!(
        "UPDATE vanilla.character SET death_expire_time = $1 WHERE guid = $2",
        death_expire_time,
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists the battleground entry point — where the character stood when they were ported into a
/// battleground — so the exit portal returns a *relogged* participant there instead of falling
/// through to the home bind. `None` deletes the row (the entry point was consumed by the leave).
///
/// The statements are runtime `sqlx::query`, not the checked macros: `character_battleground_data`
/// is new in migration 0079 and the checked-in offline `.sqlx` cache cannot be regenerated here.
///
/// Upstream defers the write to `Player::SaveToDB` → `_SaveBGData` under an `m_bgData.m_needSave`
/// dirty flag; this port writes at the two points that move the value instead (porting in, and
/// leaving), which is the same row for the same state with no per-save cost for the ~all players
/// who have no entry point.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_SaveBGData` (:19973)
///
/// # Errors
/// Returns [`LoadError`] if the delete or insert fails.
pub async fn save_bg_entry_point(
    pool: &PgPool,
    counter: u32,
    entry: Option<Position>,
) -> Result<(), LoadError> {
    let guid = i32::try_from(counter).unwrap_or(0);
    let Some(entry) = entry else {
        // upstream: `_SaveBGData`'s unconditional `DELETE FROM character_battleground_data`, with no
        // insert behind it when there is no battleground instance.
        sqlx::query("DELETE FROM vanilla.character_battleground_data WHERE character_guid = $1")
            .bind(guid)
            .execute(pool)
            .await?;
        return Ok(());
    };
    sqlx::query(
        "INSERT INTO vanilla.character_battleground_data \
             (character_guid, join_map, join_zone, join_x, join_y, join_z, join_o) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (character_guid) DO UPDATE SET \
             join_map = EXCLUDED.join_map, join_zone = EXCLUDED.join_zone, \
             join_x = EXCLUDED.join_x, join_y = EXCLUDED.join_y, join_z = EXCLUDED.join_z, \
             join_o = EXCLUDED.join_o",
    )
    .bind(guid)
    .bind(i32::try_from(entry.map).unwrap_or(0))
    .bind(i32::try_from(entry.zone).unwrap_or(0))
    .bind(entry.x)
    .bind(entry.y)
    .bind(entry.z)
    .bind(entry.orientation)
    .execute(pool)
    .await?;
    Ok(())
}

/// Reads back the persisted battleground entry point, or `None` when the character holds none.
/// upstream: classic/src/game/Entities/Player.cpp `Player::_LoadBGData` (:14111)
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_bg_entry_point(
    pool: &PgPool,
    counter: u32,
) -> Result<Option<Position>, LoadError> {
    let guid = i32::try_from(counter).unwrap_or(0);
    let row = sqlx::query_as::<_, (i32, i32, f32, f32, f32, f32)>(
        "SELECT join_map, join_zone, join_x, join_y, join_z, join_o \
         FROM vanilla.character_battleground_data WHERE character_guid = $1",
    )
    .bind(guid)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(map, zone, x, y, z, orientation)| Position {
        map: map.unsigned_abs(),
        zone: zone.unsigned_abs(),
        x,
        y,
        z,
        orientation,
    }))
}

/// Persists the multiple-action-bar toggle byte (`PLAYER_FIELD_BYTES` byte 2) so the client's bar
/// layout survives a relog. upstream: the `PLAYER_FIELD_BYTES` save in `Player::SaveToDB`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_action_bar(pool: &PgPool, counter: u32, action_bar: u8) -> Result<(), LoadError> {
    let guid = i32::try_from(counter).unwrap_or(0);
    sqlx::query!(
        "UPDATE vanilla.character SET action_bar = $1 WHERE guid = $2",
        i16::from(action_bar),
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists the inebriation level so it survives a relog (then sobers by the offline elapsed time on
/// the next load). upstream: `Player::SaveToDB`'s `drunk` column.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_drunk(pool: &PgPool, counter: u32, drunk: u16) -> Result<(), LoadError> {
    let guid = i32::try_from(counter).unwrap_or(0);
    sqlx::query!(
        "UPDATE vanilla.character SET drunk = $1 WHERE guid = $2",
        i32::from(drunk),
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists the ammo stack loaded in the ranged weapon, so a relogging hunter keeps its selection
/// (and the ranged paperdoll's ammo DPS) instead of shooting bare-quivered until it re-picks one.
/// upstream: `Player::SaveToDB`'s `ammoId` column
/// (`uberInsert.addUInt32(GetUInt32Value(PLAYER_AMMO_ID))`, Player.cpp:15895).
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_ammo_id(pool: &PgPool, counter: u32, ammo: u32) -> Result<(), LoadError> {
    let guid = i32::try_from(counter).unwrap_or(0);
    sqlx::query!(
        "UPDATE vanilla.character SET ammo_id = $1 WHERE guid = $2",
        i32::try_from(ammo).unwrap_or(0),
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists the discovered flight nodes (eight LE u32 words).
/// upstream: `Player::SaveToDB`'s taximask column.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_taximask(
    pool: &PgPool,
    counter: u32,
    taximask: &[u32; 8],
) -> Result<(), LoadError> {
    let guid = i32::try_from(counter).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(counter),
        source,
    })?;
    let mut bytes = Vec::with_capacity(32);
    for word in taximask {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    sqlx::query!(
        "UPDATE vanilla.character SET taximask = $1 WHERE guid = $2",
        bytes,
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists (or clears, with an empty string) an in-progress taxi flight, already serialised in the
/// `resumenode#pathid#pathid…` format by [`crate::taxi::save_flight`].
/// upstream: `Player::SaveToDB`'s `taxi_path` column (`Taxi::Tracker::Save`).
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_taxi_path(pool: &PgPool, counter: u32, path: &str) -> Result<(), LoadError> {
    let guid = i32::try_from(counter).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(counter),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.character SET taxi_path = $1 WHERE guid = $2",
        path,
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists a character's level and experience.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_progress(pool: &PgPool, guid: u32, level: u8, xp: u32) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.character SET level = $1, xp = $2 WHERE guid = $3",
        i16::from(level),
        i32::try_from(xp).unwrap_or(0),
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists the played-time totals (seconds). upstream: the `totaltime`/`leveltime` save in
/// `Player::SaveToDB`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_played(
    pool: &PgPool,
    guid: u32,
    total: u32,
    level: u32,
) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).unwrap_or(0);
    sqlx::query!(
        "UPDATE vanilla.character SET total_played = $1, level_played = $2 WHERE guid = $3",
        i32::try_from(total).unwrap_or(i32::MAX),
        i32::try_from(level).unwrap_or(i32::MAX),
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists a character's carried money.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_money(pool: &PgPool, guid: u32, money: u32) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.character SET money = $1 WHERE guid = $2",
        i64::from(money),
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists a character's talent-reset cost state (the last cost paid + its unix timestamp).
/// upstream: the `m_resetTalentsCost`/`m_resetTalentsTime` save.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_talent_reset(
    pool: &PgPool,
    guid: u32,
    cost: u32,
    time: i64,
) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.character SET reset_talents_cost = $1, reset_talents_time = $2 \
         WHERE guid = $3",
        i32::try_from(cost).unwrap_or(i32::MAX),
        time,
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Marks a character's race intro cinematic as shown, so it never plays again.
/// upstream: `Player::setCinematic(1)` persisted on the character row.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_cinematic_shown(pool: &PgPool, guid: u32) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.character SET cinematic = 1 WHERE guid = $1",
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Sets `flag` in a character's `at_login` bitmask, whether or not they are online — the action is
/// taken by the *next* login. Used for the battleground deserter bit, which is armed by a match the
/// player is no longer in.
///
/// Runtime query (not the cached `query!` set) so the crate builds without a live DB, and so the
/// mask can be OR-ed in place rather than read-modify-written across two round trips.
///
/// upstream: classic/src/game/BattleGround/BattleGround.cpp `BattleGround::Update` —
/// `UPDATE characters SET at_login = at_login | '%u' WHERE guid = '%u'`
///
/// # Errors
/// Returns [`LoadError`] if the update fails or the guid is out of range.
pub async fn add_at_login_flag(pool: &PgPool, guid: u32, flag: u32) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query(
        "UPDATE vanilla.character SET at_login_flags = at_login_flags | $2 WHERE guid = $1",
    )
    .bind(guid)
    .bind(i32::from_ne_bytes(flag.to_ne_bytes()))
    .execute(pool)
    .await?;
    Ok(())
}

/// Sets `flag` in the `at_login` bitmask of EVERY character on the realm that does not already
/// carry it — `.reset all <spells|talents>`. Returns how many rows were armed.
///
/// The `WHERE (at_login & flag) = 0` filter is upstream's and is what keeps the statement idempotent
/// (and cheap to repeat): a character already waiting on the reset is not rewritten.
///
/// Runtime query, for the same reason as [`add_at_login_flag`].
///
/// upstream: classic/src/game/Chat/Level3.cpp `ChatHandler::HandleResetAllCommand` —
/// `UPDATE characters SET at_login = at_login | '%u' WHERE (at_login & '%u') = '0'`
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn add_at_login_flag_for_all(pool: &PgPool, flag: u32) -> Result<u64, LoadError> {
    let flag = i32::from_ne_bytes(flag.to_ne_bytes());
    let done = sqlx::query(
        "UPDATE vanilla.character SET at_login_flags = at_login_flags | $1 \
         WHERE (at_login_flags & $1) = 0",
    )
    .bind(flag)
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// Clears `flag` from a character's `at_login` bitmask once the login-time action it requested has
/// been taken, so it never fires twice.
///
/// Runtime query, for the same reason as [`add_at_login_flag`].
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::RemoveAtLoginFlag(flag, true)` — the
/// `UPDATE characters set at_login = at_login & ~ ...` it runs when asked to persist.
///
/// # Errors
/// Returns [`LoadError`] if the update fails or the guid is out of range.
pub async fn clear_at_login_flag(pool: &PgPool, guid: u32, flag: u32) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query(
        "UPDATE vanilla.character SET at_login_flags = at_login_flags & ~$2 WHERE guid = $1",
    )
    .bind(guid)
    .bind(i32::from_ne_bytes(flag.to_ne_bytes()))
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists the rest state at logout (the offline accrual reads it back).
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_rest(
    pool: &PgPool,
    guid: u32,
    rest_bonus: f32,
    rest_source: u8,
    rest_trigger: u32,
) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.character SET rest_bonus = $1, rest_source = $2, rest_trigger = $3, \
                logout_time = $4 WHERE guid = $5",
        rest_bonus,
        i16::from(rest_source),
        i32::try_from(rest_trigger).unwrap_or(0),
        jiff::Timestamp::now().as_second(),
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists the innkeeper home bind.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_home(pool: &PgPool, guid: u32, home: &Position) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.character SET home_map = $1, home_zone = $2, home_x = $3, home_y = $4, \
                home_z = $5 WHERE guid = $6",
        i32::try_from(home.map).unwrap_or(0),
        i32::try_from(home.zone).unwrap_or(0),
        home.x,
        home.y,
        home.z,
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists the purchased bank bag slot count.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_bank_bag_slots(pool: &PgPool, guid: u32, slots: u8) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.character SET bank_bag_slots = $1 WHERE guid = $2",
        i16::from(slots),
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Persists the explored-areas bitmask.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_explored_zones(
    pool: &PgPool,
    guid: u32,
    words: [u32; 64],
) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    sqlx::query!(
        "UPDATE vanilla.character SET explored_zones = $1 WHERE guid = $2",
        bytes,
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Loads the stat block for a level-up: attributes, base vitals, and the next level requirement.
///
/// # Errors
/// Returns [`LoadError`] if a query fails or the stats rows are missing.
pub async fn level_up_data(
    pool: &PgPool,
    race: u8,
    class: u8,
    level: u8,
) -> Result<(Stats, u32, u32, u32), LoadError> {
    let vitals = sqlx::query!(
        "SELECT basehp, basemana FROM vanilla.player_classlevelstats WHERE class = $1 AND level = $2",
        i16::from(class),
        i16::from(level),
    )
    .fetch_optional(pool)
    .await?
    .ok_or(LoadError::MissingStats {
        table: "player_classlevelstats",
        race,
        class,
        level,
    })?;
    let attrs = sqlx::query!(
        "SELECT str, agi, sta, inte, spi FROM vanilla.player_levelstats \
         WHERE race = $1 AND class = $2 AND level = $3",
        i16::from(race),
        i16::from(class),
        i16::from(level),
    )
    .fetch_optional(pool)
    .await?
    .ok_or(LoadError::MissingStats {
        table: "player_levelstats",
        race,
        class,
        level,
    })?;
    let next = sqlx::query_scalar!(
        "SELECT xp_for_next_level FROM vanilla.player_xp_for_level WHERE lvl = $1",
        i64::from(level),
    )
    .fetch_optional(pool)
    .await?
    .map_or(0, |xp| count_i64(xp, "xp_for_next_level").unwrap_or(0));
    Ok((
        Stats {
            strength: count16(attrs.str, "str")?,
            agility: count16(attrs.agi, "agi")?,
            stamina: count16(attrs.sta, "sta")?,
            intellect: count16(attrs.inte, "inte")?,
            spirit: count16(attrs.spi, "spi")?,
        },
        count(vitals.basehp, "basehp")?,
        count(vitals.basemana, "basemana")?,
        next,
    ))
}

/// Loads a character's action-bar buttons.
pub(crate) async fn load_actions(pool: &PgPool, guid: i32) -> Result<Vec<ActionButton>, LoadError> {
    let rows = sqlx::query!(
        "SELECT button, action, type FROM vanilla.character_action WHERE character_guid = $1",
        guid,
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(ActionButton {
                button: byte(row.button, "button")?,
                action: count(row.action, "action")?,
                kind: byte(row.r#type, "action type")?,
            })
        })
        .collect()
}

/// The paperdoll snapshot `PlayerSave.Stats.*` publishes to `vanilla.character_stats` for an
/// external armory. Nothing in the server ever reads it back.
///
/// The values are the ones the character's own update block carries — the same
/// `equipped_stats()` / `equipped_resistances()` / [`crate::update::player_combat_percentages`] /
/// attack-power helpers `create_player` writes into `UNIT_FIELD_STAT*`,
/// `UNIT_FIELD_RESISTANCES*`, `PLAYER_*_PERCENTAGE` and `UNIT_FIELD_*ATTACK_POWER`. That is
/// deliberate: upstream's `_SaveStats` is a straight readout of exactly those fields
/// (`GetStat`, `GetResistance`, `GetFloatValue(PLAYER_BLOCK_PERCENTAGE)`, …), so the snapshot must
/// agree with what the client's character sheet shows, whatever that is.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_SaveStats` (:16283)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterStats {
    /// `UNIT_FIELD_MAXHEALTH`.
    pub max_health: u32,
    /// `GetMaxPower(Powers(i))` for `i in 0..MAX_POWERS` — mana, rage, focus, energy, happiness. A
    /// class only has one of them; the rest read 0.
    pub max_power: [u32; 5],
    /// Strength, agility, stamina, intellect, spirit (`UNIT_FIELD_STAT0..4`).
    pub stats: [u32; 5],
    /// `UNIT_FIELD_RESISTANCES[SPELL_SCHOOL_NORMAL]` — armour.
    pub armor: u32,
    /// Holy, fire, nature, frost, shadow, arcane (`UNIT_FIELD_RESISTANCES[1..7]`).
    pub resistances: [u32; 6],
    /// `PLAYER_BLOCK_PERCENTAGE`.
    pub block_pct: f32,
    /// `PLAYER_DODGE_PERCENTAGE`.
    pub dodge_pct: f32,
    /// `PLAYER_PARRY_PERCENTAGE`.
    pub parry_pct: f32,
    /// `PLAYER_CRIT_PERCENTAGE`.
    pub crit_pct: f32,
    /// `PLAYER_RANGED_CRIT_PERCENTAGE`.
    pub ranged_crit_pct: f32,
    /// `UNIT_FIELD_ATTACK_POWER`.
    pub attack_power: u32,
    /// `UNIT_FIELD_RANGED_ATTACK_POWER`.
    pub ranged_attack_power: u32,
}

impl CharacterStats {
    /// Reads the snapshot off a live character.
    ///
    /// The armour term is `create_player`'s own (`agility * 2 + gear armour`), not a second
    /// spelling of it — a divergence between the saved snapshot and the client's own armour value
    /// would be exactly the bug this table exists to avoid.
    ///
    /// upstream: `Player::_SaveStats`'s three loops plus its seven single reads.
    #[must_use]
    pub fn of(player: &Player) -> Self {
        let eff = player.equipped_stats();
        let gear_armor: u32 = player.active_equipped_items().map(|item| item.armor).sum();
        let resist = player.equipped_resistances();
        let pcts = crate::update::player_combat_percentages(player);
        Self {
            max_health: player.max_health,
            // upstream: `for (int i = 0; i < MAX_POWERS; ++i) stmt.addUInt32(GetMaxPower(Powers(i)))`
            // — `MAX_POWERS` is 5 in classic (Globals/SharedDefines.h:159).
            max_power: [
                player.max_power_of(0),
                player.max_power_of(1),
                player.max_power_of(2),
                player.max_power_of(3),
                player.max_power_of(4),
            ],
            stats: [
                eff.strength,
                eff.agility,
                eff.stamina,
                eff.intellect,
                eff.spirit,
            ],
            armor: eff.agility * 2 + gear_armor,
            resistances: resist,
            block_pct: pcts.block,
            dodge_pct: pcts.dodge,
            parry_pct: pcts.parry,
            crit_pct: pcts.melee_crit,
            ranged_crit_pct: pcts.ranged_crit,
            // upstream stores both attack powers with `addUInt32` off the integer unit fields; the
            // port carries them as the `f32` the update block sends, so truncate the same way the
            // field write does.
            attack_power: attack_power_field(crate::update::player_melee_attack_power(player)),
            ranged_attack_power: attack_power_field(crate::update::player_ranged_attack_power(
                player,
            )),
        }
    }
}

/// Truncates an attack-power value to the unsigned integer `character_stats` stores, clamping a
/// negative (a heavy stat debuff can drive it below zero) to 0 the way `addUInt32` of a signed
/// field would not — the column is unsigned, so 0 is the only honest floor.
fn attack_power_field(value: f32) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "attack power is a small non-negative magnitude; the clamp is explicit"
    )]
    let truncated = value.max(0.0) as u32;
    truncated
}

/// Whether the armory snapshot should be written for a character at `level`.
///
/// upstream: `_SaveStats`'s opening guard —
/// `if (!getConfig(MIN_LEVEL_STAT_SAVE) || GetLevel() < getConfig(MIN_LEVEL_STAT_SAVE)) return;`
/// A configured 0 disables the table entirely; that is why it is not simply `level >= min_level`.
#[must_use]
pub fn stats_snapshot_wanted(level: u8, stats_min_level: u32) -> bool {
    stats_min_level != 0 && u32::from(level) >= stats_min_level
}

/// Replaces a character's `vanilla.character_stats` row with `stats`.
///
/// Upstream's shape exactly: a DELETE followed by an INSERT, never an upsert — the row is a whole
/// snapshot, and the primary key makes the pair idempotent.
///
/// A runtime query, not the checked macro (`.sqlx` is frozen), so nothing offline verifies the 27
/// binds against the column types; `the_character_stats_writer_decodes_against_the_live_schema`
/// is what pins them.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::_SaveStats` (:16283)
///
/// # Errors
/// Returns [`LoadError`] if either statement fails.
pub async fn save_stats(pool: &PgPool, guid: u32, stats: &CharacterStats) -> Result<(), LoadError> {
    let guid = i32::from_ne_bytes(guid.to_ne_bytes());
    sqlx::query("DELETE FROM vanilla.character_stats WHERE guid = $1")
        .bind(guid)
        .execute(pool)
        .await?;
    // `max_power6`/`max_power7` are left at their column default of 0: classic's `MAX_POWERS` is 5,
    // so upstream's INSERT does not list them either.
    sqlx::query(
        "INSERT INTO vanilla.character_stats \
         (guid, max_health, max_power1, max_power2, max_power3, max_power4, max_power5, \
          strength, agility, stamina, intellect, spirit, armor, \
          res_holy, res_fire, res_nature, res_frost, res_shadow, res_arcane, \
          block_pct, dodge_pct, parry_pct, crit_pct, ranged_crit_pct, \
          attack_power, ranged_attack_power) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
                 $18, $19, $20, $21, $22, $23, $24, $25, $26)",
    )
    .bind(guid)
    .bind(unsigned(stats.max_health))
    .bind(unsigned(stats.max_power[0]))
    .bind(unsigned(stats.max_power[1]))
    .bind(unsigned(stats.max_power[2]))
    .bind(unsigned(stats.max_power[3]))
    .bind(unsigned(stats.max_power[4]))
    .bind(unsigned(stats.stats[0]))
    .bind(unsigned(stats.stats[1]))
    .bind(unsigned(stats.stats[2]))
    .bind(unsigned(stats.stats[3]))
    .bind(unsigned(stats.stats[4]))
    .bind(unsigned(stats.armor))
    .bind(unsigned(stats.resistances[0]))
    .bind(unsigned(stats.resistances[1]))
    .bind(unsigned(stats.resistances[2]))
    .bind(unsigned(stats.resistances[3]))
    .bind(unsigned(stats.resistances[4]))
    .bind(unsigned(stats.resistances[5]))
    .bind(stats.block_pct)
    .bind(stats.dodge_pct)
    .bind(stats.parry_pct)
    .bind(stats.crit_pct)
    .bind(stats.ranged_crit_pct)
    .bind(unsigned(stats.attack_power))
    .bind(unsigned(stats.ranged_attack_power))
    .execute(pool)
    .await?;
    Ok(())
}

/// A `u32` column value as the `integer` Postgres stores it: the bit pattern, so a value past
/// `i32::MAX` round-trips instead of failing the bind.
fn unsigned(value: u32) -> i32 {
    i32::from_ne_bytes(value.to_ne_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `at_login` writers are runtime `sqlx::query`, not the checked macro, so nothing offline
    /// verifies that `vanilla.character.guid` and `.at_login_flags` really are `integer` and that
    /// the `i32` binds encode against them. Get that wrong and the statements raise no Rust error at
    /// all: `.character rename` and every deferred `.reset` leaf would report success and arm
    /// nothing, and the login-side clear would leave the bit set so its action repeated at every
    /// login forever.
    ///
    /// Read-only by construction. The two per-guid statements are executed for real — that is what
    /// exercises the bind encoding — but against a sentinel guid above `MAX(guid)`, so they match no
    /// row and change nothing. [`add_at_login_flag_for_all`] is deliberately NOT executed: it has no
    /// `WHERE guid`, so running it would arm the flag on every character on the realm. Its binds are
    /// the same `i32`-against-`integer` shape the other two prove.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn every_at_login_flag_query_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // The column types every bind below assumes. A widening to `bigint` is what this catches.
        let types: Vec<(String, String)> = sqlx::query_as(
            "SELECT column_name::text, data_type::text FROM information_schema.columns
             WHERE table_schema = 'vanilla' AND table_name = 'character'
               AND column_name IN ('guid', 'at_login_flags')
             ORDER BY column_name",
        )
        .fetch_all(&pool)
        .await?;
        assert_eq!(
            types,
            vec![
                ("at_login_flags".to_owned(), "integer".to_owned()),
                ("guid".to_owned(), "integer".to_owned()),
            ],
            "the at_login writers bind i32 for both the guid and the mask"
        );

        // `at_login_flags` must also DECODE as i32 on the way out — the character load reads it
        // through the checked macro, but a widened column would break that too, and reading it here
        // fails loudly rather than at a player's next login.
        let live: Vec<i32> =
            sqlx::query_scalar("SELECT at_login_flags FROM vanilla.character LIMIT 64")
                .fetch_all(&pool)
                .await?;
        assert!(
            !live.is_empty(),
            "the live realm has characters; an empty read means the column no longer decodes"
        );

        // A guid past the end of the table: the statements run, bind, plan and touch nothing.
        let sentinel: i32 =
            sqlx::query_scalar("SELECT COALESCE(MAX(guid), 0) + 1000 FROM vanilla.character")
                .fetch_one(&pool)
                .await?;
        let sentinel = u32::from_ne_bytes(sentinel.to_ne_bytes());
        add_at_login_flag(&pool, sentinel, crate::entities::AT_LOGIN_RENAME).await?;
        clear_at_login_flag(&pool, sentinel, crate::entities::AT_LOGIN_RENAME).await?;

        // And nothing was written: the sentinel still has no row.
        let rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM vanilla.character WHERE guid = $1")
                .bind(i32::from_ne_bytes(sentinel.to_ne_bytes()))
                .fetch_one(&pool)
                .await?;
        assert_eq!(
            rows, 0,
            "the guard must not create or touch a character row"
        );
        Ok(())
    }

    /// The `character_stats` writer binds 26 values through a runtime `sqlx::query`, so nothing
    /// offline checks that the 21 integer columns really are `integer` and the 5 percentages
    /// really are `real`. A widening (or a `real` silently becoming `double precision`) is
    /// invisible to `cargo check`, clippy and the whole unit suite — and the failure mode is a
    /// silently-empty armory table, which nothing in the server ever reads back to notice.
    ///
    /// Also pins the DELETE + INSERT pair as idempotent: a second save of the same character must
    /// replace the row, not raise a primary-key violation.
    ///
    /// Destructive only on the one scratch character it inserts and removes.
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_character_stats_writer_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Every percentage column must be `real` (an `f32` bind) and every other column `integer`.
        let floats: Vec<String> = sqlx::query_scalar(
            "SELECT column_name::text FROM information_schema.columns
             WHERE table_schema = 'vanilla' AND table_name = 'character_stats'
               AND data_type <> 'integer'
             ORDER BY column_name",
        )
        .fetch_all(&pool)
        .await?;
        assert_eq!(
            floats,
            vec![
                "block_pct".to_owned(),
                "crit_pct".to_owned(),
                "dodge_pct".to_owned(),
                "parry_pct".to_owned(),
                "ranged_crit_pct".to_owned(),
            ],
            "only the five percentages are non-integer, and they take the f32 binds"
        );
        let real_widths: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT data_type::text FROM information_schema.columns
             WHERE table_schema = 'vanilla' AND table_name = 'character_stats'
               AND data_type <> 'integer'",
        )
        .fetch_all(&pool)
        .await?;
        assert_eq!(
            real_widths,
            vec!["real".to_owned()],
            "a widening to double precision would silently mis-bind every percentage"
        );

        // A scratch character to hang the row off (the table's guid is a FK with ON DELETE CASCADE).
        let guid: i32 = sqlx::query_scalar(
            "INSERT INTO vanilla.character \
             (account_id, name, race, class, gender, skin, face, hair_style, hair_color, \
              facial_hair, level, map, zone, position_x, position_y, position_z, orientation) \
             VALUES (2000000003, 'Omgstatstest', 1, 1, 0, 0, 0, 0, 0, 0, 60, 0, 12, 0, 0, 0, 0) \
             RETURNING guid",
        )
        .fetch_one(&pool)
        .await?;
        let guid = u32::from_ne_bytes(guid.to_ne_bytes());

        let stats = CharacterStats {
            max_health: 4123,
            max_power: [3200, 0, 0, 0, 0],
            stats: [61, 45, 78, 120, 110],
            armor: 1290,
            resistances: [10, 20, 30, 40, 50, 60],
            block_pct: 5.5,
            dodge_pct: 4.25,
            parry_pct: 0.0,
            crit_pct: 12.5,
            ranged_crit_pct: 3.75,
            attack_power: 240,
            ranged_attack_power: 130,
        };
        save_stats(&pool, guid, &stats).await?;
        // Idempotent: the DELETE + INSERT pair replaces, never collides.
        save_stats(&pool, guid, &stats).await?;

        let (max_health, mana, armor, block, ap): (i32, i32, i32, f32, i32) = sqlx::query_as(
            "SELECT max_health, max_power1, armor, block_pct, attack_power \
             FROM vanilla.character_stats WHERE guid = $1",
        )
        .bind(i32::from_ne_bytes(guid.to_ne_bytes()))
        .fetch_one(&pool)
        .await?;
        assert_eq!((max_health, mana, armor, ap), (4123, 3200, 1290, 240));
        assert!((block - 5.5).abs() < f32::EPSILON);

        // The unwritten sixth and seventh power slots keep their column default.
        let (p6, p7): (i32, i32) = sqlx::query_as(
            "SELECT max_power6, max_power7 FROM vanilla.character_stats WHERE guid = $1",
        )
        .bind(i32::from_ne_bytes(guid.to_ne_bytes()))
        .fetch_one(&pool)
        .await?;
        assert_eq!((p6, p7), (0, 0), "classic MAX_POWERS is 5; 6 and 7 stay 0");

        // Removing the character cascades the snapshot away with it.
        sqlx::query("DELETE FROM vanilla.character WHERE guid = $1")
            .bind(i32::from_ne_bytes(guid.to_ne_bytes()))
            .execute(&pool)
            .await?;
        let left: i64 =
            sqlx::query_scalar("SELECT count(*) FROM vanilla.character_stats WHERE guid = $1")
                .bind(i32::from_ne_bytes(guid.to_ne_bytes()))
                .fetch_one(&pool)
                .await?;
        assert_eq!(left, 0, "the snapshot must not outlive the character");
        Ok(())
    }
}
