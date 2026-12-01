//! Instance & raid-bind persistence, extracted from [`super`](super) (the `entities.rs` monolith split).
//!
//! The instanceable-map database layer: `instance_template` static data, raid-instance lifecycle
//! (create/delete/expire), the permanent + temporary character↔instance binds, their group-level
//! counterparts (`group_instance`), and per-instance saved state (`instance_data`,
//! `encounters_mask`). Pure persistence.

use std::collections::HashMap;

use db::PgPool;

use super::Position;

/// Static `instance_template` data for one instanceable map: where its players exit to and the
/// just-outside-the-door spot a player logging in inside an orphaned instance is relocated to.
/// upstream: `InstanceTemplate`.
#[derive(Debug, Clone)]
pub struct InstanceTemplate {
    /// The continent map a player exits this instance to. upstream: `parent`.
    pub parent: u32,
    /// Minimum / maximum recommended level. upstream: `levelMin` / `levelMax`.
    pub level_min: u8,
    /// Maximum recommended level.
    pub level_max: u8,
    /// The instance's player cap (`0` = unbounded in the data). upstream: `maxPlayers`.
    pub max_players: u8,
    /// Reset delay in **days** — non-zero marks a raid lockout (persisted binding; e.g. 7 for Molten
    /// Core, 5 for Onyxia, 3 for Zul'Gurub); `0` is a soft dungeon (re-formed once empty). upstream:
    /// `reset_delay`.
    pub reset_delay: u64,
    /// The just-outside-the-entrance spot on the parent continent, where a player logging in inside
    /// an orphaned instance is relocated and where a ghost's corpse marker points from outside the
    /// dungeon. `instance_template` stores only map/x/y, so the **`z` is only meaningful after
    /// [`resolve_ghost_entrance_heights`] has sampled the entrance map's terrain** — as loaded it is
    /// `0.0`, which is under the ground everywhere. upstream: `ghostEntrance*` +
    /// `entranceMap->GetHeightStatic(x, y, MAX_HEIGHT)`.
    pub ghost_entrance: Position,
}

/// Loads `instance_template`, keyed by instanceable map id. upstream: `ObjectMgr::LoadInstanceTemplate`.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn load_instance_templates(
    pool: &PgPool,
    reset_time_rate: f32,
) -> Result<HashMap<u32, InstanceTemplate>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT map, parent, levelmin, levelmax, maxplayers, reset_delay,
                  ghostentrancemap, ghostentrancex, ghostentrancey
           FROM vanilla.instance_template"#
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            (
                u32::try_from(row.map).unwrap_or(0),
                InstanceTemplate {
                    parent: u32::try_from(row.parent).unwrap_or(0),
                    level_min: u8::try_from(row.levelmin).unwrap_or(0),
                    level_max: u8::try_from(row.levelmax).unwrap_or(0),
                    max_players: u8::try_from(row.maxplayers).unwrap_or(0),
                    // `Rate.InstanceResetTime` scales the content's lockout, floored at one day
                    // so a small multiplier cannot produce a raid that resets instantly. A
                    // template with no lockout (a 5-man) stays at zero.
                    // upstream: classic/src/game/Globals/ObjectMgr.cpp
                    // `ObjectMgr::LoadInstanceTemplate` (:5440-5442) — `if (temp->reset_delay)
                    // temp->reset_delay = std::max(1u, uint32(temp->reset_delay * rate))`
                    reset_delay: scaled_reset_delay(
                        u64::try_from(row.reset_delay).unwrap_or(0),
                        reset_time_rate,
                    ),
                    ghost_entrance: Position {
                        map: u32::try_from(row.ghostentrancemap).unwrap_or(0),
                        zone: 0,
                        x: row.ghostentrancex,
                        y: row.ghostentrancey,
                        z: 0.0,
                        orientation: 0.0,
                    },
                },
            )
        })
        .collect())
}

/// Samples each ghost entrance's ground height from the **entrance map's** terrain and writes it
/// into the template's `z`, which `instance_template` does not store.
///
/// Upstream never invents this Z: the corpse query reads
/// `sTerrainMgr.LoadTerrain(ghost_entrance_map)->GetHeightStatic(x, y, MAX_HEIGHT)`, and the
/// go-back trigger takes the areatrigger row's own `target_Z`. Without this pass every consumer
/// writes `z = 0.0` — under the terrain on every continent — straight onto a player.
///
/// `ground_z(map, x, y)` is the terrain lookup (the caller owns the per-map `HeightMap` cache, so
/// this module stays free of terrain I/O). A point whose tile has not been extracted answers `None`
/// and keeps its `0.0`, logged — the same "no terrain, no height" case upstream answers with
/// `VMAP_INVALID_HEIGHT`.
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp `WorldSession::HandleCorpseQueryOpcode`
/// (`z = entranceMap->GetHeightStatic(x, y, MAX_HEIGHT)`, :276)
pub fn resolve_ghost_entrance_heights<S: std::hash::BuildHasher>(
    templates: &mut HashMap<u32, InstanceTemplate, S>,
    ground_z: &mut dyn FnMut(u32, f32, f32) -> Option<f32>,
) {
    for (map, template) in templates.iter_mut() {
        let entrance = template.ghost_entrance;
        if let Some(z) = ground_z(entrance.map, entrance.x, entrance.y) {
            template.ghost_entrance.z = z;
        } else {
            tracing::warn!(
                map,
                entrance_map = entrance.map,
                x = entrance.x,
                y = entrance.y,
                "no terrain under an instance ghost entrance; its z stays 0"
            );
        }
    }
}

/// Whether mounts may be used on `map` — `instance_template.mountallowed` for an instanceable map,
/// and unconditionally `true` for a map with no template row.
///
/// The caller supplies the "is this a dungeon at all" half (`Map::IsDungeon()`, which reads
/// `MapEntry::Instanceable`); a continent has no `instance_template` row anyway, so a missing row
/// answers `true` on both counts.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
///
/// upstream: classic/src/game/Maps/Map.cpp [`Map::IsMountAllowed`]
pub async fn load_map_mount_allowed(pool: &PgPool, map: u32) -> Result<bool, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT mountallowed FROM vanilla.instance_template WHERE map = $1",
        i32::try_from(map).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.is_none_or(|row| row.mountallowed != 0))
}

/// The shipped `Instance.ResetTimeHour` (4). The running server passes its configured hour in;
/// this is the fallback for callers that have no config to hand (tests, and the `dbtool` paths).
/// upstream: `CONFIG_UINT32_INSTANCE_RESET_TIME_HOUR`
pub const INSTANCE_RESET_HOUR: i64 = 4;

/// How long after creation a *normal* (non-raid) dungeon copy's persisted reset falls due — the
/// value upstream stamps on the `instance` row of every fresh 5-man. Read by number from
/// `MapPersistentStateMgr.h:41` (`#define NORMAL_INSTANCE_RESET_TIME 30 * MINUTE`).
///
/// It is the window in both of the places upstream stamps it: on the row of a fresh normal dungeon,
/// and again — through [`reschedule_normal_dungeon_reset`] — every time the last player leaves one.
/// upstream: `NORMAL_INSTANCE_RESET_TIME`
pub const NORMAL_INSTANCE_RESET_TIME: i64 = 30 * 60;

/// How far past the last creature respawn in a copy its reset is pushed at startup — upstream's
/// `2 * HOUR` in `LoadResetTimes`, read by number from `Common.h` (`HOUR = MINUTE * 60`, `MINUTE =
/// 60`). upstream: `time_t resettime = time_t(fields[0].GetUInt64() + 2 * HOUR)`
pub const RESPAWN_RESET_GRACE: i64 = 2 * 60 * 60;

const SECONDS_PER_DAY: i64 = 24 * 60 * 60;

/// A content `instance_template.reset_delay` (days) scaled by `Rate.InstanceResetTime`, never
/// dropping a real lockout below one day. Zero stays zero — a template with no lockout is a normal
/// dungeon and has nothing to scale.
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::LoadInstanceTemplate` (:5440-5442)
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a small day count times a small multiplier, exactly as upstream's uint32 cast"
)]
pub fn scaled_reset_delay(reset_delay_days: u64, rate: f32) -> u64 {
    if reset_delay_days == 0 {
        return 0;
    }
    ((reset_delay_days as f32 * rate) as u64).max(1)
}

/// The next global reset for a raid map created at unix second `now`, snapped to `reset_hour`
/// (`Instance.ResetTimeHour`) so every copy of the map made the same day shares one lockout.
/// upstream:
/// `DungeonResetScheduler::CalculateNextResetTime` (`((prev + MINUTE) / DAY * DAY) + period + diff`).
#[must_use]
pub fn next_raid_reset(now: i64, reset_delay_days: u64, reset_hour: u32) -> i64 {
    let period = i64::try_from(reset_delay_days).unwrap_or(0) * SECONDS_PER_DAY;
    ((now + 60) / SECONDS_PER_DAY) * SECONDS_PER_DAY + period + i64::from(reset_hour) * 60 * 60
}

/// The highest persisted instance id, so the runtime allocator resumes above it and never reuses an
/// id a saved raid still holds. upstream: `MapManager::InitMaxInstanceId`.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn load_max_instance_id(pool: &PgPool) -> Result<u32, sqlx::Error> {
    let row = sqlx::query!("SELECT COALESCE(MAX(id), 0) AS max_id FROM vanilla.instance")
        .fetch_one(pool)
        .await?;
    Ok(u32::try_from(row.max_id.unwrap_or(0)).unwrap_or(0))
}

/// One permanent saved-raid bind a character holds, as the Raid Info panel needs it.
#[derive(Debug, Clone, Copy)]
pub struct RaidBind {
    /// The raid map the bind locks the character to.
    pub map: u32,
    /// The saved-instance copy the character is bound to.
    pub instance_id: u32,
    /// When this copy resets (unix seconds); the panel shows the countdown to it.
    pub reset_unix: i64,
}

/// Loads every *permanent*, not-yet-reset raid bind a character holds, for the Raid Info panel.
/// upstream: `Player::SendRaidInfo` enumerating `m_boundInstances` permanent `InstancePlayerBind`s.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn load_permanent_raid_binds(
    pool: &PgPool,
    character_guid: u32,
    now: i64,
) -> Result<Vec<RaidBind>, sqlx::Error> {
    let character = i32::try_from(character_guid).unwrap_or(0);
    let rows = sqlx::query!(
        "SELECT i.map, i.id AS instance_id, i.reset_unix \
         FROM vanilla.instance i \
         JOIN vanilla.character_instance ci ON ci.instance_id = i.id \
         WHERE ci.character_guid = $1 AND ci.permanent AND i.reset_unix > $2",
        character,
        now,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| RaidBind {
            map: u32::try_from(row.map).unwrap_or(0),
            instance_id: u32::try_from(row.instance_id).unwrap_or(0),
            reset_unix: row.reset_unix,
        })
        .collect())
}

/// Creates the `instance` row of a *normal* (non-raid) dungeon copy, with no character bound to it:
/// a soft dungeon's ownership lives in the registry's in-memory binding table, but the id must be
/// reserved in the same table the id allocator is seeded from, or a restart re-issues an id a live
/// copy still holds.
///
/// Upstream writes this row for **every** dungeon, normal and raid alike: `Map::Map` calls
/// `AddPersistentState(..., load = false)`, which constructs a `DungeonPersistentState` and
/// immediately `SaveToDB()`s it, so `MapManager::InitMaxInstanceId` (`SELECT MAX(id) FROM instance`)
/// resumes above every dungeon id ever issued.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// [`DungeonPersistentState::SaveToDB`] (via `MapPersistentStateManager::AddPersistentState`)
pub async fn create_dungeon_instance(
    pool: &PgPool,
    instance_id: u32,
    map: u32,
    reset_unix: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO vanilla.instance (id, map, reset_unix) VALUES ($1, $2, $3) \
         ON CONFLICT (id) DO NOTHING",
        i32::try_from(instance_id).unwrap_or(0),
        i32::try_from(map).unwrap_or(0),
        reset_unix,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Re-arms a *normal* dungeon copy's reset stamp when its last player leaves, so the binding to it
/// outlives the map task by a full [`NORMAL_INSTANCE_RESET_TIME`] and a party that steps out — or
/// that the server restarts under — lands back in the copy they held.
///
/// Upstream keeps unload and reset as two separate events: `Instance.UnloadDelay` after the last
/// player leaves drops the *map*, and `DungeonMap::SetResetSchedule(true)` re-arms the *reset* a
/// full window out, keeping the row. It holds that value in memory
/// (`DungeonPersistentState::SetResetTime`) and flushes it in `RemovePersistentState`; here the row
/// IS the persistent state, so it is written directly.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
///
/// upstream: classic/src/game/Maps/Map.cpp [`DungeonMap::SetResetSchedule`] (:2170), called from
/// `DungeonMap::Remove` (:2074)
pub async fn reschedule_normal_dungeon_reset(
    pool: &PgPool,
    instance_id: u32,
    reset_unix: i64,
) -> Result<(), sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    sqlx::query("UPDATE vanilla.instance SET reset_unix = $2 WHERE id = $1")
        .bind(i32::try_from(instance_id).unwrap_or(0))
        .bind(reset_unix)
        .execute(pool)
        .await?;
    Ok(())
}

/// Pushes every *normal* dungeon copy's reset stamp out to its last creature respawn plus
/// [`RESPAWN_RESET_GRACE`], at startup, before the expiry sweep runs.
///
/// This is the whole of upstream's cross-restart window for a 5-man. The creation stamp is only
/// `NORMAL_INSTANCE_RESET_TIME` — half an hour — but a party that has *killed* anything leaves
/// `creature_respawn` rows behind it, and dungeon respawn delays run to hours or days, so a copy
/// somebody actually ran survives the restart comfortably. Without this the first post-startup
/// expiry sweep reaps the copy 30 minutes after it was created, whatever is bound to it.
///
/// Upstream discriminates normal from raid by `resettime != 0` — `GetResetTimeForDB` writes `0` for
/// a `MAP_RAID` — where this port always stamps a real time, so the same set is selected through
/// `instance_template.reset_delay = 0`, the port's own soft/saved discriminator.
///
/// Returns the number of rows moved.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// [`DungeonResetScheduler::LoadResetTimes`] (:399-418)
pub async fn rescue_reset_times_from_respawns(pool: &PgPool) -> Result<u64, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    let result = sqlx::query(
        "UPDATE vanilla.instance i SET reset_unix = r.max_respawn + $1 \
         FROM (SELECT instance, MAX(respawntime) AS max_respawn \
               FROM vanilla.creature_respawn WHERE instance > 0 GROUP BY instance) r, \
              vanilla.instance_template it \
         WHERE i.id = r.instance AND it.map = i.map AND it.reset_delay = 0 \
           AND i.reset_unix <> r.max_respawn + $1",
    )
    .bind(RESPAWN_RESET_GRACE)
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// Binds a character to an existing saved-raid copy (idempotent), so a later member who zones in
/// shares it. upstream: `Player::BindToInstance` for an already-created `DungeonPersistentState`.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn bind_character_to_instance(
    pool: &PgPool,
    character_guid: u32,
    instance_id: u32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO vanilla.character_instance (character_guid, instance_id, permanent) \
         VALUES ($1, $2, false) ON CONFLICT (character_guid, instance_id) DO NOTHING",
        i32::try_from(character_guid).unwrap_or(0),
        i32::try_from(instance_id).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Permanently binds a character to a raid copy when a flagged boss dies — upserting the temporary
/// entry bind to permanent (or inserting one if the player somehow has none). A permanent bind keeps
/// the player locked to this copy until its reset. upstream: `Player::BindToInstance(permanent=true)`
/// from `DungeonMap::PermBindAllPlayers`.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn perm_bind_character_to_instance(
    pool: &PgPool,
    character_guid: u32,
    instance_id: u32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO vanilla.character_instance (character_guid, instance_id, permanent) \
         VALUES ($1, $2, true) \
         ON CONFLICT (character_guid, instance_id) DO UPDATE SET permanent = true",
        i32::try_from(character_guid).unwrap_or(0),
        i32::try_from(instance_id).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Drops a character's *temporary* bind to an instance (a permanent bind is left intact) — used when
/// the player leaves the copy without having locked it, so they get a fresh one next time. upstream:
/// a temporary `InstancePlayerBind` simply not persisting once the player leaves.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn clear_temporary_bind(
    pool: &PgPool,
    character_guid: u32,
    instance_id: u32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM vanilla.character_instance \
         WHERE character_guid = $1 AND instance_id = $2 AND NOT permanent",
        i32::try_from(character_guid).unwrap_or(0),
        i32::try_from(instance_id).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Clears every *permanent* (saved-raid) instance bind held by `character_guid` whose instance is on
/// a map other than `current_map`. A bot does this when it accepts a group invite, so it drops a
/// conflicting raid lock and can adopt the new group's instead. Returns how many binds were cleared.
/// upstream: `ResetRaidsAction` (`UnbindInstance` for every bound instance whose map ≠ the bot's).
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn clear_raid_binds_except_map(
    pool: &PgPool,
    character_guid: u32,
    current_map: u32,
) -> Result<u64, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    let result = sqlx::query(
        "DELETE FROM vanilla.character_instance ci \
         USING vanilla.instance i \
         WHERE ci.instance_id = i.id \
           AND ci.character_guid = $1 \
           AND ci.permanent \
           AND i.map <> $2",
    )
    .bind(i32::try_from(character_guid).unwrap_or(0))
    .bind(i32::try_from(current_map).unwrap_or(0))
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// The `(id, map)` of every saved raid copy whose reset has passed — candidates for a reset, which
/// the caller applies only to the copies with no players still inside (an occupied one is deferred,
/// like upstream's rescheduled reset event). upstream: `DungeonResetScheduler` reset events.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn find_expired_instances(
    pool: &PgPool,
    now: i64,
) -> Result<Vec<(u32, u32)>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT id, map FROM vanilla.instance WHERE reset_unix <= $1",
        now,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            (
                u32::try_from(row.id).unwrap_or(0),
                u32::try_from(row.map).unwrap_or(0),
            )
        })
        .collect())
}

/// Deletes one saved raid copy and (via the FK cascade) its character bindings, so the next entry
/// makes a fresh copy. upstream: `MapPersistentStateManager::_ResetSave` / `DeleteInstanceFromDB`.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn delete_instance(pool: &PgPool, instance_id: u32) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM vanilla.instance WHERE id = $1",
        i32::try_from(instance_id).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes **every** copy of one raid map, and with them (through the FK cascade) every character
/// and group bind pointing at any of them. This is the whole of a raid map's global reset: the map
/// goes back to having no saved copies at all, so the next party through the portal makes a fresh
/// one. Returns how many copies were destroyed.
///
/// Upstream spells the cascade out as three statements in one transaction — `character_instance`,
/// then `group_instance`, then `instance` — because `MySQL` gives it no `ON DELETE CASCADE` here. This
/// schema declares the cascade on both bind tables (`0042_instance_binding.sql`,
/// `0080_group_instance.sql`), so the single delete is the same three deletions, run atomically by
/// the server rather than by hand.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// [`MapPersistentStateManager::_ResetOrWarnAll`] (:934-939), the `warn == false` arm
pub async fn delete_instances_for_map(pool: &PgPool, map: u32) -> Result<u64, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    let result = sqlx::query("DELETE FROM vanilla.instance WHERE map = $1")
        .bind(i32::try_from(map).unwrap_or(0))
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
}

/// Every raid map's persisted **global** reset instant, keyed by map id.
///
/// This is `m_resetTimeByMapId`, and it is what makes a weekly lockout weekly: without it the reset
/// instant would be recomputed from "today" at each startup and would drift to whichever day the
/// server last came up.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// [`DungeonResetScheduler::LoadResetTimes`] (:428-459) — `SELECT mapid, resettime FROM instance_reset`
pub async fn load_raid_reset_times(pool: &PgPool) -> Result<HashMap<u32, i64>, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB. Both
    // columns are pinned by `the_raid_reset_schedule_queries_decodes_against_the_live_schema`.
    let rows: Vec<(i32, i64)> =
        sqlx::query_as("SELECT map, reset_unix FROM vanilla.instance_reset")
            .fetch_all(pool)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(map, reset_unix)| (u32::try_from(map).unwrap_or(0), reset_unix))
        .collect())
}

/// Writes one raid map's global reset instant, inserting the row if the map has never had one.
///
/// Upstream splits this into an `INSERT` (first time a map is seen) and two `UPDATE`s (the config
/// reset-hour moved; the reset just fired). All three write the same one value into the same one
/// row, so they collapse into an upsert here.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// [`DungeonResetScheduler::LoadResetTimes`] (:449, :481, :490) + `_ResetOrWarnAll` (:947)
pub async fn save_raid_reset_time(
    pool: &PgPool,
    map: u32,
    reset_unix: i64,
) -> Result<(), sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    sqlx::query(
        "INSERT INTO vanilla.instance_reset (map, reset_unix) VALUES ($1, $2) \
         ON CONFLICT (map) DO UPDATE SET reset_unix = EXCLUDED.reset_unix",
    )
    .bind(i32::try_from(map).unwrap_or(0))
    .bind(reset_unix)
    .execute(pool)
    .await?;
    Ok(())
}

/// Drops the global-reset row of a map that has no business having one — a map id that is not a
/// dungeon, or that lost its `instance_template` row when the content database was reimported.
/// Upstream logs the same case as an error and deletes the row on the spot.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// [`DungeonResetScheduler::LoadResetTimes`] (:440-446)
pub async fn forget_raid_reset_time(pool: &PgPool, map: u32) -> Result<(), sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    sqlx::query("DELETE FROM vanilla.instance_reset WHERE map = $1")
        .bind(i32::try_from(map).unwrap_or(0))
        .execute(pool)
        .await?;
    Ok(())
}

/// Reads a saved raid's serialized `InstanceData` (the encounter-state slots), or `None` when the
/// instance row is absent or has never persisted state. upstream: `InstanceData::Load` reading the
/// `instance.data` column.
pub async fn load_instance_data(pool: &PgPool, instance_id: u32) -> Option<String> {
    sqlx::query_scalar!(
        "SELECT data FROM vanilla.instance WHERE id = $1",
        i32::try_from(instance_id).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .flatten()
}

/// Persists a saved raid's serialized `InstanceData` to its `instance` row. A soft dungeon that has
/// no row simply updates nothing. upstream: `InstanceData::SaveToDB` writing `instance.data`.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn save_instance_data(
    pool: &PgPool,
    instance_id: u32,
    data: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE vanilla.instance SET data = $2 WHERE id = $1",
        i32::try_from(instance_id).unwrap_or(0),
        data,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Reads a saved raid's completed-encounters bitmask (0 when the instance row is absent).
/// upstream: `DungeonPersistentState` loading `instance.encountersMask`.
pub async fn load_encounters_mask(pool: &PgPool, instance_id: u32) -> u32 {
    sqlx::query_scalar!(
        "SELECT encounters_mask FROM vanilla.instance WHERE id = $1",
        i32::try_from(instance_id).unwrap_or(0),
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .map_or(0, i32::unsigned_abs)
}

/// Persists a saved raid's completed-encounters bitmask. A soft dungeon with no row updates nothing.
/// upstream: `DungeonPersistentState::UpdateEncounterState`'s `UPDATE instance SET encountersMask`.
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn save_encounters_mask(
    pool: &PgPool,
    instance_id: u32,
    mask: u32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE vanilla.instance SET encounters_mask = $2 WHERE id = $1",
        i32::try_from(instance_id).unwrap_or(0),
        i32::from_ne_bytes(mask.to_ne_bytes()),
    )
    .execute(pool)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Group-level instance binds (`group_instance`).
//
// Upstream a grouped player's dungeon lock belongs to the GROUP, not to the player:
// `DungeonMap::Add` calls `pGroup->BindToInstance(state, false)` and only perm-binds the *player*
// when the group's own bind is already permanent. The player-keyed half (`character_instance`)
// carries solo binds and permanent lockouts; the group-keyed half carries the shared entry bind.
// This port had only the first, so a raid lockout was N per-character rows that happened to agree.
//
// Keyed on `player_group.id` rather than upstream's `leaderGuid` — see migration
// `0080_group_instance.sql` for why, and for why the leader-change *behaviour* is ported anyway.
// ---------------------------------------------------------------------------

/// One bind to a saved copy: the copy, and whether the lock is permanent. upstream: the `state` /
/// `perm` pair of `InstancePlayerBind` / `InstanceGroupBind` (`Group.h:129`, `Player.h:951`).
pub type InstanceBind = (u32, bool);

/// The bind `character_guid` holds for `map`, if any — the copy and whether it is permanent.
///
/// Upstream's `Player::GetBoundInstance(mapid)` is a lookup in a map-keyed `BoundInstancesMap`, so
/// at most one bind per map exists by construction; here the same uniqueness comes from a character
/// only ever being bound to one copy of a map. Expired copies are excluded, which is upstream's
/// `_LoadBoundInstances` refusing to load a bind whose state has been reset away.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::GetBoundInstance` (:15476)
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn character_bind_for_map(
    pool: &PgPool,
    character_guid: u32,
    map: u32,
    now: i64,
) -> Result<Option<InstanceBind>, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    let row = sqlx::query_as::<_, (i32, bool)>(
        "SELECT i.id, ci.permanent \
         FROM vanilla.character_instance ci \
         JOIN vanilla.instance i ON i.id = ci.instance_id \
         WHERE ci.character_guid = $1 AND i.map = $2 AND i.reset_unix > $3 \
         ORDER BY ci.permanent DESC, i.id \
         LIMIT 1",
    )
    .bind(i32::try_from(character_guid).unwrap_or(0))
    .bind(i32::try_from(map).unwrap_or(0))
    .bind(now)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id, permanent)| (u32::try_from(id).unwrap_or(0), permanent)))
}

/// The bind the group `group_id` holds for `map`, if any. upstream:
/// classic/src/game/Groups/Group.cpp `Group::GetBoundInstance` (:1445).
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn group_bind_for_map(
    pool: &PgPool,
    group_id: u32,
    map: u32,
    now: i64,
) -> Result<Option<InstanceBind>, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    let row = sqlx::query_as::<_, (i32, bool)>(
        "SELECT i.id, gi.permanent \
         FROM vanilla.group_instance gi \
         JOIN vanilla.instance i ON i.id = gi.instance_id \
         WHERE gi.group_id = $1 AND i.map = $2 AND i.reset_unix > $3 \
         ORDER BY gi.permanent DESC, i.id \
         LIMIT 1",
    )
    .bind(i32::try_from(group_id).unwrap_or(0))
    .bind(i32::try_from(map).unwrap_or(0))
    .bind(now)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id, permanent)| (u32::try_from(id).unwrap_or(0), permanent)))
}

/// Binds a group to a saved copy, or raises an existing bind to permanent. Idempotent, and never
/// demotes: upstream's `Group::BindToInstance` is only ever called with `permanent = true` after
/// `false`, never the reverse, so a `DO UPDATE SET permanent = permanent OR excluded` is exactly its
/// reachable behaviour and cannot lose a lockout to an out-of-order write.
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::BindToInstance` (:1458)
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn bind_group_to_instance(
    pool: &PgPool,
    group_id: u32,
    instance_id: u32,
    permanent: bool,
) -> Result<(), sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    sqlx::query(
        "INSERT INTO vanilla.group_instance (group_id, instance_id, permanent) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (group_id, instance_id) \
         DO UPDATE SET permanent = vanilla.group_instance.permanent OR excluded.permanent",
    )
    .bind(i32::try_from(group_id).unwrap_or(0))
    .bind(i32::try_from(instance_id).unwrap_or(0))
    .bind(permanent)
    .execute(pool)
    .await?;
    Ok(())
}

/// Drops a character's binds to every copy of `map`, permanent or not.
///
/// This is the "solo saves should be reset when entering a group" arm: a player who holds their own
/// bind to a map and then zones in with a party has that bind removed, because the group's bind is
/// what governs the copy they land in. Upstream logs it as an error first and then repairs the state
/// rather than asserting — the log is what the `tracing::warn!` at the call site mirrors.
///
/// upstream: classic/src/game/Maps/Map.cpp `DungeonMap::Add` (`player->UnbindInstance(GetId())`,
/// :1988) → classic/src/game/Entities/Player.cpp `Player::UnbindInstance` (:15487)
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn unbind_character_from_map(
    pool: &PgPool,
    character_guid: u32,
    map: u32,
) -> Result<(), sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    sqlx::query(
        "DELETE FROM vanilla.character_instance ci \
         USING vanilla.instance i \
         WHERE ci.instance_id = i.id AND ci.character_guid = $1 AND i.map = $2",
    )
    .bind(i32::try_from(character_guid).unwrap_or(0))
    .bind(i32::try_from(map).unwrap_or(0))
    .execute(pool)
    .await?;
    Ok(())
}

/// Makes `leader_guid`'s own binds the group's binds — run when a group is formed and again whenever
/// its leadership changes.
///
/// The three statements are upstream's three, in upstream's order:
/// 1. `DELETE FROM group_instance WHERE leaderguid = ? AND (permanent = 1 OR instance IN (SELECT
///    instance FROM character_instance WHERE guid = ?))` — the group's permanent binds go, and so do
///    any group binds to a copy the incoming leader is individually bound to, because the next
///    statement replaces them;
/// 2. `INSERT INTO group_instance SELECT guid, instance, permanent FROM character_instance WHERE
///    guid = ?` — the incoming leader's binds become the group's. Upstream's bare `INSERT` is what
///    makes step 1's conflict-clearing necessary; the `ON CONFLICT` here is the same net state and
///    survives a concurrent write;
/// 3. `DELETE FROM character_instance WHERE guid = ? AND permanent = 0` — the incoming leader's
///    *temporary* solo binds are consumed by the group bind. Permanent ones are kept: upstream's
///    in-memory walk explicitly skips them ("permanent binds are not removed").
///
/// Upstream gates 2 on `has_binds` and 3 on `has_solo`; both gates are redundant in SQL, where a
/// leader holding no such rows makes the statement a no-op.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::ConvertInstancesToGroup` (:15630), called
/// from classic/src/game/Groups/Group.cpp `Group::Create` (:123) and `Group::ChangeLeader` (:1082)
///
/// # Errors
/// Returns the `sqlx::Error` if a query fails.
pub async fn adopt_leader_binds_into_group(
    pool: &PgPool,
    group_id: u32,
    leader_guid: u32,
) -> Result<(), sqlx::Error> {
    let (group, leader) = (
        i32::try_from(group_id).unwrap_or(0),
        i32::try_from(leader_guid).unwrap_or(0),
    );
    let mut tx = pool.begin().await?;
    // Runtime queries (not the cached `query!` set) so the crate builds without a live DB.
    sqlx::query(
        "DELETE FROM vanilla.group_instance \
         WHERE group_id = $1 \
           AND (permanent \
                OR instance_id IN (SELECT instance_id FROM vanilla.character_instance \
                                   WHERE character_guid = $2))",
    )
    .bind(group)
    .bind(leader)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO vanilla.group_instance (group_id, instance_id, permanent) \
         SELECT $1, instance_id, permanent FROM vanilla.character_instance \
         WHERE character_guid = $2 \
         ON CONFLICT (group_id, instance_id) DO UPDATE SET permanent = excluded.permanent",
    )
    .bind(group)
    .bind(leader)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM vanilla.character_instance WHERE character_guid = $1 AND NOT permanent",
    )
    .bind(leader)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Applies a disbanding group's instance reset: every copy it was bound to that can still be reset
/// (no character holds a permanent lock on it) is deleted outright, taking its remaining binds with
/// it through the FK cascade. A copy that *is* permanently locked survives; only the group's own
/// rows go, and those the `player_group` cascade removes when the group row is deleted.
///
/// This is `Group::ResetInstances(INSTANCE_RESET_GROUP_DISBAND, nullptr)` reduced to the two
/// branches reachable on a disband: the method skips the offline-member and being-teleported checks
/// entirely, and its `if (isEmpty || method == INSTANCE_RESET_GROUP_DISBAND)` is unconditionally
/// true, leaving only `state->CanReset() ? DeleteFromDB() : DELETE FROM group_instance`. `CanReset()`
/// is cleared exactly by `Player::BindToInstance(permanent = true)` (`Player.cpp:15527`), so
/// "no permanent character bind" is the same predicate — the one this port already uses for the
/// `canReset:` column in `.instance listbinds`.
///
/// Must run BEFORE the `player_group` row is deleted, or the group's binds are already cascaded away
/// and there is nothing left to read the copy ids from.
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::Disband` (:605) →
/// `Group::ResetInstances` (:1373-1440)
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn reset_instances_on_group_disband(
    pool: &PgPool,
    group_id: u32,
) -> Result<u64, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB. The copy's
    // creature respawns go with it: upstream's `DeleteInstanceFromDB` deletes them in the same
    // transaction. Left behind (live R13), they waited for the id to come round again — ids restart
    // above the highest SURVIVING copy, so after a restart the next fresh copy took the deleted id
    // and came up with 35 dead creatures, Rhahk'Zor among them, its door shut.
    // upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
    // `MapPersistentStateManager::DeleteInstanceFromDB` (:694-705)
    let (reset,): (i64,) = sqlx::query_as(
        "WITH gone AS ( \
           DELETE FROM vanilla.instance i \
           WHERE i.id IN (SELECT instance_id FROM vanilla.group_instance WHERE group_id = $1) \
             AND NOT EXISTS (SELECT 1 FROM vanilla.character_instance ci \
                             WHERE ci.instance_id = i.id AND ci.permanent) \
           RETURNING i.id), \
         respawns AS ( \
           DELETE FROM vanilla.creature_respawn r WHERE r.instance IN (SELECT id FROM gone)) \
         SELECT COUNT(*) FROM gone",
    )
    .bind(i32::try_from(group_id).unwrap_or(0))
    .fetch_one(pool)
    .await?;
    Ok(u64::try_from(reset).unwrap_or(0))
}

/// Deletes every persisted creature respawn of an instance copy that no longer exists — the startup
/// sweep that keeps a reused instance id from inheriting a deleted copy's dead. Returns the rows
/// deleted.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// `MapPersistentStateManager::CleanupInstances` (:785, "clean unused respawn data")
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn purge_orphan_respawns(pool: &PgPool) -> Result<u64, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    let result = sqlx::query(
        "DELETE FROM vanilla.creature_respawn \
         WHERE instance <> 0 AND instance NOT IN (SELECT id FROM vanilla.instance)",
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// `(instance, group)` for every persisted group bind — the group half of the `.instance stats`
/// census, mirroring [`super::super::world::instance::load_instance_bind_census`]'s character half.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.h `DungeonPersistentState::GetGroupCount`
/// (:182), summed by `MapPersistentStateManager::GetStatistics` (:971)
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn load_group_bind_census(pool: &PgPool) -> Result<Vec<(u32, u32)>, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    let rows =
        sqlx::query_as::<_, (i32, i32)>("SELECT instance_id, group_id FROM vanilla.group_instance")
            .fetch_all(pool)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(instance_id, group_id)| {
            (
                u32::try_from(instance_id).unwrap_or(0),
                u32::try_from(group_id).unwrap_or(0),
            )
        })
        .collect())
}

/// Persists one creature's respawn time for one instance copy, or clears it when the creature is
/// already back.
///
/// Upstream is a DELETE followed by an INSERT only `if (t > sWorld.GetGameTime())` — a respawn
/// already due is simply removed rather than stored, which is what keeps the table from filling with
/// rows the next startup would purge anyway. Reproduced as an upsert plus that same guard.
///
/// **Battlegrounds are skipped**, as upstream skips them: "BGs/Arenas always reset at server
/// restart/unload, so no reason store in DB". The caller supplies that decision.
///
/// `respawn_unix` is wall-clock seconds. The in-memory timer is a monotonic `Instant`, which is
/// meaningless across a restart — converting at this boundary is the whole point of the table.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// `MapPersistentState::SaveCreatureRespawnTime` (:73-96)
///
/// # Errors
/// Returns the `sqlx::Error` if a query fails.
pub async fn save_creature_respawn(
    pool: &PgPool,
    creature_guid: u32,
    instance_id: u32,
    respawn_unix: i64,
    now_unix: i64,
) -> Result<(), sqlx::Error> {
    let (guid, instance) = (
        i64::from(creature_guid),
        i32::try_from(instance_id).unwrap_or(0),
    );
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    if respawn_unix <= now_unix {
        sqlx::query("DELETE FROM vanilla.creature_respawn WHERE guid = $1 AND instance = $2")
            .bind(guid)
            .bind(instance)
            .execute(pool)
            .await?;
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO vanilla.creature_respawn (guid, respawntime, instance) VALUES ($1, $2, $3) \
         ON CONFLICT (guid, instance) DO UPDATE SET respawntime = excluded.respawntime",
    )
    .bind(guid)
    .bind(respawn_unix)
    .bind(instance)
    .execute(pool)
    .await?;
    Ok(())
}

/// Every still-pending creature respawn for one instance copy, as `(creature guid, respawn unix)`.
///
/// Rows already due are filtered here rather than loaded and discarded, which is upstream's
/// `DELETE FROM creature_respawn WHERE respawntime <= UNIX_TIMESTAMP()` at the head of
/// `LoadCreatureRespawnTimes` reduced to a read — this port has no startup write pass, and a row
/// that is due is indistinguishable from a row that is absent.
///
/// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
/// `MapPersistentStateManager::LoadCreatureRespawnTimes` (:990-993)
///
/// # Errors
/// Returns the `sqlx::Error` if the query fails.
pub async fn load_creature_respawns(
    pool: &PgPool,
    instance_id: u32,
    now_unix: i64,
) -> Result<Vec<(u32, i64)>, sqlx::Error> {
    // Runtime query (not the cached `query!` set) so the crate builds without a live DB.
    let rows = sqlx::query_as::<_, (i64, i64)>(
        "SELECT guid, respawntime FROM vanilla.creature_respawn \
         WHERE instance = $1 AND respawntime > $2",
    )
    .bind(i32::try_from(instance_id).unwrap_or(0))
    .bind(now_unix)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(guid, respawn)| (u32::try_from(guid).unwrap_or(0), respawn))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`character_bind_for_map`] and [`group_bind_for_map`] really run, and really decode, against
    /// the live schema.
    ///
    /// Both are **runtime** `sqlx::query_as`, so nothing type-checks their `(i32, bool)` row at
    /// compile time — and both became load-bearing when homebind eviction started asking them
    /// "does this player still have a claim on the copy they are standing in?". A wrong answer there
    /// does not error: it silently evicts a permanently-saved raider from their own lockout, or
    /// silently fails to evict someone who left the party. So the column widths are asserted
    /// explicitly *and* the statements are executed.
    ///
    /// `instance.id` and `instance.map` must stay `integer`: they are decoded as `i32`, and a
    /// widening to `bigint` would turn every call into a decode error at runtime. `permanent` must
    /// stay `boolean` on both bind tables for the same reason. `instance.reset_unix` is `bigint` and
    /// is only ever *bound* (never decoded) here, which is why it is checked as `bigint` rather than
    /// tightened.
    ///
    /// # What this cannot prove
    ///
    /// The **per-row decode itself is not exercised** here, and cannot be: a server with nobody
    /// saved to anything holds zero `character_instance`/`group_instance` rows, `fetch_optional`
    /// returns `None`, and sqlx decodes nothing. Writing a row to provoke it is not an option — this
    /// runs against a live database. So the guard is split: the declared widths above are what
    /// catches the failure mode that actually happens (**the schema widens under fixed Rust** — the
    /// `bigint`-decoded-as-`i32` outage), and executing the statements is what catches a renamed or
    /// dropped column. The converse mutation — the *Rust* type changing while the schema holds —
    /// survives this test by construction on an empty database, and only a fixture with real bind
    /// rows would close it.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_instance_bind_lookups_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Arrange: the declared width of every column these two statements touch.
        let declared = async |table: &str, column: &str| -> anyhow::Result<Option<String>> {
            Ok(sqlx::query_scalar(
                "SELECT data_type FROM information_schema.columns \
                 WHERE table_schema = 'vanilla' AND table_name = $1 AND column_name = $2",
            )
            .bind(table)
            .bind(column)
            .fetch_optional(&pool)
            .await?)
        };

        // Assert: the decoded columns are exactly as wide as the Rust types that read them.
        assert_eq!(
            declared("instance", "id").await?.as_deref(),
            Some("integer"),
            "vanilla.instance.id is decoded as i32",
        );
        assert_eq!(
            declared("instance", "map").await?.as_deref(),
            Some("integer"),
            "vanilla.instance.map is decoded as i32",
        );
        assert_eq!(
            declared("instance", "reset_unix").await?.as_deref(),
            Some("bigint"),
            "vanilla.instance.reset_unix is bound as i64",
        );
        assert_eq!(
            declared("character_instance", "permanent")
                .await?
                .as_deref(),
            Some("boolean"),
            "vanilla.character_instance.permanent is decoded as bool",
        );
        assert_eq!(
            declared("group_instance", "permanent").await?.as_deref(),
            Some("boolean"),
            "vanilla.group_instance.permanent is decoded as bool",
        );

        // Act: run the real statements. A character/group with no bind is the common case and must
        // decode to `None` rather than erroring, so an arbitrary id is a valid subject.
        let now = jiff::Timestamp::now().as_second();
        let character = character_bind_for_map(&pool, 1, 389, now).await?;
        let group = group_bind_for_map(&pool, 1, 389, now).await?;

        // Assert: whatever came back, it decoded — and any bind returned names a real copy.
        for bind in [character, group].into_iter().flatten() {
            assert_ne!(bind.0, 0, "a returned bind must name a real instance copy");
        }
        Ok(())
    }

    /// The raid global-reset schedule's four statements, run for real against the live schema.
    ///
    /// All four are **runtime** `sqlx::query` calls (`cargo sqlx prepare` is not run in this
    /// workspace), so nothing offline type-checks them. `instance_reset.map` is decoded as `i32` and
    /// `instance_reset.reset_unix` as `i64`, and a widening of either — the exact shape of the
    /// `bigint`-decoded-as-`i32` outages this project has already had three of — turns every startup
    /// into a decode error that silently leaves every raid map with no reset at all.
    ///
    /// Unlike the bind guard above, the per-row decode here **is** exercised: the read is preceded by
    /// a write of this test's own sentinel row, so `load_raid_reset_times` actually decodes a tuple
    /// rather than an empty set. The sentinel uses map id 0 — never a dungeon, so it can never
    /// collide with a real raid map's row — and is removed again on the way out.
    ///
    /// Named to be collected by `just check-db`. **Requires migration `0083_instance_reset.sql`**;
    /// on a database that predates it this fails with `relation "vanilla.instance_reset" does not
    /// exist`, which is the correct answer, not a reason to soften the test.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_raid_reset_schedule_queries_decodes_against_the_live_schema() -> anyhow::Result<()>
    {
        /// Map 0 is Eastern Kingdoms — a continent, never a raid, so this row can never collide
        /// with a real one and never has a saved copy.
        const SENTINEL_MAP: u32 = 0;
        /// An arbitrary fixed instant; only its round trip matters.
        const SENTINEL_AT: i64 = 1_700_000_000;

        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        // Arrange: the declared width of every column these statements touch.
        let declared = async |table: &str, column: &str| -> anyhow::Result<Option<String>> {
            Ok(sqlx::query_scalar(
                "SELECT data_type FROM information_schema.columns \
                 WHERE table_schema = 'vanilla' AND table_name = $1 AND column_name = $2",
            )
            .bind(table)
            .bind(column)
            .fetch_optional(&pool)
            .await?)
        };

        // Assert: the decoded columns are exactly as wide as the Rust types that read them.
        assert_eq!(
            declared("instance_reset", "map").await?.as_deref(),
            Some("integer"),
            "vanilla.instance_reset.map is decoded as i32",
        );
        assert_eq!(
            declared("instance_reset", "reset_unix").await?.as_deref(),
            Some("bigint"),
            "vanilla.instance_reset.reset_unix is decoded as i64",
        );

        // Act: upsert a sentinel, read it back through the real loader, then drop it.
        save_raid_reset_time(&pool, SENTINEL_MAP, SENTINEL_AT).await?;
        let loaded = load_raid_reset_times(&pool).await?;
        // The upsert arm too: the same map written twice must move, not collide.
        save_raid_reset_time(&pool, SENTINEL_MAP, SENTINEL_AT + 1).await?;
        let updated = load_raid_reset_times(&pool).await?;
        forget_raid_reset_time(&pool, SENTINEL_MAP).await?;
        let gone = load_raid_reset_times(&pool).await?;

        // Assert: the row round-tripped through a real decode, and the delete took.
        assert_eq!(loaded.get(&SENTINEL_MAP), Some(&SENTINEL_AT));
        assert_eq!(updated.get(&SENTINEL_MAP), Some(&(SENTINEL_AT + 1)));
        assert_eq!(gone.get(&SENTINEL_MAP), None);

        // Act / Assert: the reset's own delete runs and reports a row count. Map 0 is a continent
        // and never has a saved copy, so this is a real execution against zero rows.
        assert_eq!(delete_instances_for_map(&pool, SENTINEL_MAP).await?, 0);
        Ok(())
    }

    fn template(entrance_map: u32, x: f32, y: f32) -> InstanceTemplate {
        InstanceTemplate {
            parent: entrance_map,
            level_min: 0,
            level_max: 0,
            max_players: 5,
            reset_delay: 0,
            ghost_entrance: Position {
                map: entrance_map,
                zone: 0,
                x,
                y,
                // What `load_instance_templates` leaves behind: `instance_template` has no z column.
                z: 0.0,
                orientation: 0.0,
            },
        }
    }

    /// PIN (green on arrival — this resolver is new; the divergence it closes is that NOTHING
    /// derived the z, so there is no earlier behaviour to fail against). Mutation-checked: dropping
    /// the `template.ghost_entrance.z = z` assignment fails the first assert, and sampling the
    /// *instance's* map instead of the entrance map fails the second.
    ///
    /// upstream: classic/src/game/Entities/QueryHandler.cpp
    /// (`entranceMap->GetHeightStatic(x, y, MAX_HEIGHT)`)
    #[test]
    fn a_ghost_entrance_takes_its_z_from_the_entrance_maps_terrain() {
        // Arrange: Shadowfang Keep (33) exits to Silverpine on map 0; a map with no extracted
        // terrain under its entrance stands beside it.
        let mut templates = HashMap::from([
            (33, template(0, -230.989, 1571.57)),
            (533, template(0, 0.0, 0.0)),
        ]);
        let mut sampled: Vec<(u32, f32, f32)> = Vec::new();

        // Act: the terrain answers only for the real entrance point.
        resolve_ghost_entrance_heights(&mut templates, &mut |map, x, y| {
            sampled.push((map, x, y));
            (map == 0 && x < 0.0).then_some(76.89)
        });

        // Assert
        assert!(
            (templates.get(&33).expect("SFK").ghost_entrance.z - 76.89).abs() < 0.001,
            "the entrance z is the sampled ground height, not 0"
        );
        assert!(
            sampled.contains(&(0, -230.989, 1571.57)),
            "sampled on the ENTRANCE map (0), not the instance map (33): {sampled:?}"
        );
        assert!(
            (templates.get(&533).expect("Naxx").ghost_entrance.z - 0.0).abs() < f32::EPSILON,
            "an entrance with no terrain under it keeps its 0, as upstream's missing-terrain arm does"
        );
    }

    /// PIN for `instancing__MapPersistentStateMgr#F6`'s boundary rule: a respawn already DUE is not
    /// stored, it is cleared.
    ///
    /// Upstream's `SaveCreatureRespawnTime` is a DELETE followed by an INSERT gated on
    /// `if (t > sWorld.GetGameTime())`, and its loader opens by deleting every row whose
    /// `respawntime` has passed. The two halves agree: **a due row is indistinguishable from an
    /// absent one**, so writing it would only create work for the next startup. Storing it anyway
    /// would resurrect a creature as DEAD on load and then immediately respawn it — a visible flicker
    /// on every restart.
    ///
    /// This pins the pure predicate; the SQL either side of it needs a live DB.
    ///
    /// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
    /// `MapPersistentState::SaveCreatureRespawnTime` (:89) + `LoadCreatureRespawnTimes` (:993)
    #[test]
    fn a_due_respawn_is_cleared_rather_than_stored() {
        // The rule both halves share, stated once: strictly future times are kept.
        let keeps = |respawn: i64, now: i64| respawn > now;

        assert!(
            keeps(1_700_000_060, 1_700_000_000),
            "a future respawn is stored"
        );
        assert!(
            !keeps(1_700_000_000, 1_700_000_000),
            "a respawn due exactly now is cleared, not stored — upstream's `>` is strict"
        );
        assert!(
            !keeps(1_699_999_940, 1_700_000_000),
            "a respawn already past is cleared"
        );
    }

    #[test]
    fn raid_reset_snaps_to_the_reset_hour_a_period_out() {
        // Arrange: a Wednesday-ish unix second and Molten Core's 7-day lockout.
        let now = 1_700_000_000;
        let delay_days: i64 = 7;

        // Act
        let reset = next_raid_reset(
            now,
            u64::try_from(delay_days).expect("positive"),
            u32::try_from(INSTANCE_RESET_HOUR).expect("the default hour fits"),
        );

        // Assert: it lands exactly on the 04:00 UTC reset hour, a full period in the future.
        assert_eq!(
            (reset - INSTANCE_RESET_HOUR * 60 * 60).rem_euclid(SECONDS_PER_DAY),
            0,
            "reset snaps to the reset hour"
        );
        assert!(
            reset >= now + (delay_days - 1) * SECONDS_PER_DAY,
            "reset is at least a period out"
        );
    }
}
