//! Character honor persistence, extracted from [`super`](super) (the `entities.rs` monolith split).
//!
//! The honor-system database layer: per-character honor save, the weekly-maintenance standings batch
//! and per-character apply, the dated contribution-point (`character_honor_cp`) log + its history
//! aggregation, and the maintenance-day bookkeeping. Pure persistence — the honor gameplay math lives
//! in `crate::honor`. Byte-identical: the items move verbatim from `entities.rs`.
//!
//! Collectively these are the persistence half of the C++ weekly maintenance — the queries
//! `ObjectMgr::FlushRankPoints` issues inline against `character_honor_cp` / `characters`, and the
//! `NextMaintenanceDate` bookkeeping `World::ServerMaintenanceStart` keeps in `saved_variables`
//! (here: the `vanilla.honor_maintenance` row). Named explicitly because neither C++ symbol appears
//! in a tag anywhere else in the tree, so a symbol sweep otherwise reports both unported when they
//! are in fact split across this module and `World::run_honor_maintenance`.
//!
//! upstream: classic/src/game/Globals/ObjectMgr.cpp [`ObjectMgr::FlushRankPoints`] +
//! classic/src/game/World/World.cpp [`World::ServerMaintenanceStart`]

use db::PgPool;

use super::LoadError;

/// Persists a character's PvP honor aggregates (the stored RP, this-week CP/kills, and lifetime
/// kills). upstream: the honor columns written by `Player::SaveToDB`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn save_honor(
    pool: &PgPool,
    guid: u32,
    honor: &crate::honor::HonorState,
) -> Result<(), LoadError> {
    let guid = i32::try_from(guid).map_err(|source| LoadError::OutOfRange {
        field: "guid",
        value: i64::from(guid),
        source,
    })?;
    sqlx::query!(
        "UPDATE vanilla.character SET stored_honor = $1, this_week_cp = $2, this_week_kills = $3, \
                lifetime_honorable_kills = $4, lifetime_dishonorable_kills = $5, \
                highest_honor_rank = $6 \
         WHERE guid = $7",
        honor.stored_rp,
        honor.this_week_cp,
        i32::try_from(honor.this_week_kills).unwrap_or(i32::MAX),
        i32::try_from(honor.lifetime_hk).unwrap_or(i32::MAX),
        i32::try_from(honor.lifetime_dk).unwrap_or(i32::MAX),
        i16::from(honor.highest_rank),
        guid,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// One character's honor standing for the weekly maintenance.
pub struct HonorStandingRow {
    /// The character's low guid.
    pub guid: u32,
    /// Alliance (else horde) — the standings are computed per team.
    pub alliance: bool,
    /// The stored rank points (the rank input).
    pub stored_rp: f32,
    /// This week's contribution points (the standings sort key).
    pub this_week_cp: f32,
    /// This week's honorable kills (rolled into lifetime at maintenance).
    pub this_week_kills: u32,
    /// Lifetime honorable kills.
    pub lifetime_hk: u32,
}

/// Loads every character's honor standing for the weekly maintenance batch. upstream:
/// `ObjectMgr::LoadStandingList`.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_honor_standings(pool: &PgPool) -> Result<Vec<HonorStandingRow>, LoadError> {
    let rows = sqlx::query!(
        "SELECT guid, race, stored_honor, this_week_cp, this_week_kills, \
                lifetime_honorable_kills FROM vanilla.character",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| HonorStandingRow {
            guid: u32::try_from(row.guid).unwrap_or(0),
            alliance: matches!(row.race, 1 | 3 | 4 | 7),
            stored_rp: row.stored_honor,
            this_week_cp: row.this_week_cp,
            this_week_kills: u32::try_from(row.this_week_kills).unwrap_or(0),
            lifetime_hk: u32::try_from(row.lifetime_honorable_kills).unwrap_or(0),
        })
        .collect())
}

/// Applies one character's weekly maintenance result: the new stored RP + lifetime kills, this week's
/// finishing standing position (1-based, 0 if the character was below the standing-list threshold),
/// and resets the week's contribution + kills. The standing is the value the next inspect reports as
/// the character's "last week standing". upstream: `ObjectMgr::DistributeRankPoints`'s per-character
/// UPDATE, plus the `PLAYER_FIELD_LAST_WEEK_RANK` standing recorded by `Player::UpdateHonor`.
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn apply_honor_maintenance(
    pool: &PgPool,
    guid: u32,
    new_rp: f32,
    new_lifetime_hk: u32,
    standing: u32,
) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.character \
         SET stored_honor = $1, lifetime_honorable_kills = $2, last_week_standing = $3, \
             this_week_cp = 0, this_week_kills = 0 \
         WHERE guid = $4",
        new_rp,
        i32::try_from(new_lifetime_hk).unwrap_or(i32::MAX),
        i32::try_from(standing).unwrap_or(0),
        i32::try_from(guid).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Logs one honor award to the dated contribution log. upstream: the `character_honor_cp` insert in
/// `Player::AddHonorCP`.
///
/// # Errors
/// Returns [`LoadError`] if the insert fails.
#[expect(clippy::too_many_arguments, reason = "one column per honor-cp field")]
pub async fn log_honor_cp(
    pool: &PgPool,
    guid: u32,
    victim_id: u32,
    victim_type: u8,
    honor: f32,
    day: i32,
    is_kill: bool,
    kill_type: u8,
) -> Result<(), LoadError> {
    sqlx::query!(
        "INSERT INTO vanilla.character_honor_cp \
            (character_guid, victim_id, victim_type, honor, cp_day, is_kill, kill_type) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        i32::try_from(guid).unwrap_or(0),
        i32::try_from(victim_id).unwrap_or(0),
        i16::from(victim_type),
        honor,
        day,
        is_kill,
        i16::from(kill_type),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Clears a character's entire dated honor-contribution log — the DB half of a `.reset honor`.
/// upstream: the `DELETE FROM character_honor_cp WHERE guid` in `Player::ResetHonor`.
///
/// # Errors
/// Returns [`LoadError`] if the delete fails.
pub async fn delete_honor_cp(pool: &PgPool, guid: u32) -> Result<(), LoadError> {
    sqlx::query!(
        "DELETE FROM vanilla.character_honor_cp WHERE character_guid = $1",
        i32::try_from(guid).unwrap_or(0),
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// A character's today / yesterday / last-week aggregates from the dated log.
#[derive(Clone, Copy, Default)]
pub struct HonorHistory {
    /// The unix day the `today_*` buckets were taken for.
    pub today_day: i32,
    /// Today's honorable kills. upstream: `today_honorableKills`.
    pub today_hk: u16,
    /// Today's dishonorable kills. upstream: `today_dishonorableKills`.
    pub today_dk: u16,
    /// Today's honorable contribution points.
    pub today_cp: f32,
    /// Yesterday's honorable contribution points.
    pub yesterday_cp: f32,
    /// Yesterday's honorable kills.
    pub yesterday_kills: u32,
    /// Last week's honorable contribution points.
    pub last_week_cp: f32,
    /// Last week's honorable kills.
    pub last_week_kills: u32,
}

/// Aggregates a character's dated honor log into the today / yesterday / last-week UI totals.
/// `today_day` and `week_begin_day` are server-local day numbers ([`crate::honor::local_day_number`]). upstream:
/// `UpdateHonor`'s date buckets — `today_honorableKills` / `today_dishonorableKills` are the
/// `itr->isKill && itr->date == today` entries of each type.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_honor_history(
    pool: &PgPool,
    guid: u32,
    today_day: i32,
    week_begin_day: i32,
) -> Result<HonorHistory, LoadError> {
    let row = sqlx::query!(
        r#"SELECT
             COALESCE(SUM(honor) FILTER (WHERE cp_day = $2), 0)::real AS "yest_cp!",
             COUNT(*) FILTER (WHERE cp_day = $2 AND is_kill) AS "yest_kills!",
             COALESCE(SUM(honor) FILTER (WHERE cp_day >= $3 AND cp_day < $4), 0)::real AS "lw_cp!",
             COUNT(*) FILTER (WHERE cp_day >= $3 AND cp_day < $4 AND is_kill) AS "lw_kills!"
           FROM vanilla.character_honor_cp
           WHERE character_guid = $1 AND kill_type = 1"#,
        i32::try_from(guid).unwrap_or(0),
        today_day - 1,
        week_begin_day - 7,
        week_begin_day,
    )
    .fetch_one(pool)
    .await?;
    // Today's buckets span both kill types, so they are a second (runtime-checked) query rather
    // than a widening of the honorable-only one above — the offline `.sqlx` cache is untouched.
    let today: (i64, i64, f32) = sqlx::query_as(
        "SELECT \
           COUNT(*) FILTER (WHERE kill_type = $3 AND is_kill), \
           COUNT(*) FILTER (WHERE kill_type = $4 AND is_kill), \
           COALESCE(SUM(honor) FILTER (WHERE kill_type = $3), 0)::real \
         FROM vanilla.character_honor_cp WHERE character_guid = $1 AND cp_day = $2",
    )
    .bind(i32::try_from(guid).unwrap_or(0))
    .bind(today_day)
    .bind(i16::from(crate::honor::HONORABLE))
    .bind(i16::from(crate::honor::DISHONORABLE))
    .fetch_one(pool)
    .await?;
    Ok(HonorHistory {
        today_day,
        today_hk: u16::try_from(today.0).unwrap_or(u16::MAX),
        today_dk: u16::try_from(today.1).unwrap_or(u16::MAX),
        today_cp: today.2,
        yesterday_cp: row.yest_cp,
        yesterday_kills: u32::try_from(row.yest_kills).unwrap_or(0),
        last_week_cp: row.lw_cp,
        last_week_kills: u32::try_from(row.lw_kills).unwrap_or(0),
    })
}

/// Today's honorable player kills from a character's dated log, counted per victim — the seed of
/// the repeat-kill falloff ([`crate::honor::TodayVictimKills`]) so a relog or restart does not
/// forgive a farmed victim. upstream: `CalculateTotalKills(victim, today, today)` over `m_honorCP`,
/// which `Player::LoadFromDB` fills from `character_honor_cp`.
///
/// A runtime query (not the compile-time-checked macro), so the offline `.sqlx` cache is untouched.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_today_victim_kills(
    pool: &PgPool,
    guid: u32,
    today_day: i32,
) -> Result<crate::honor::TodayVictimKills, LoadError> {
    /// The `victim_type` the log stores for a player victim (`TYPEID_PLAYER`).
    const VICTIM_TYPE_PLAYER: i16 = 4;
    let rows: Vec<(i32, i64)> = sqlx::query_as(
        "SELECT victim_id, COUNT(*) FROM vanilla.character_honor_cp \
         WHERE character_guid = $1 AND cp_day = $2 AND is_kill AND kill_type = $3 \
           AND victim_type = $4 AND victim_id <> 0 \
         GROUP BY victim_id",
    )
    .bind(i32::try_from(guid).unwrap_or(0))
    .bind(today_day)
    .bind(i16::from(crate::honor::HONORABLE))
    .bind(VICTIM_TYPE_PLAYER)
    .fetch_all(pool)
    .await?;
    Ok(crate::honor::TodayVictimKills {
        day: today_day,
        counts: rows
            .into_iter()
            .filter_map(|(victim, kills)| {
                Some((
                    u32::try_from(victim).ok()?,
                    u32::try_from(kills).unwrap_or(u32::MAX),
                ))
            })
            .collect(),
    })
}

/// The earliest day of the honorable contribution log before `before` (`None` = nothing logged) —
/// how far back an overdue maintenance has to rank. upstream: the `SELECT date FROM
/// character_honor_cp WHERE TYPE = HONORABLE AND date <= dateTop GROUP BY date ORDER BY date DESC`
/// walk at the head of `ObjectMgr::FlushRankPoints`.
///
/// A runtime query (not the compile-time-checked macro), so the offline `.sqlx` cache is untouched;
/// the column types (`cp_day integer`, `kill_type smallint`) are bound explicitly.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn oldest_honor_log_day(pool: &PgPool, before: i32) -> Result<Option<i32>, LoadError> {
    let row: (Option<i32>,) = sqlx::query_as(
        "SELECT MIN(cp_day) FROM vanilla.character_honor_cp WHERE kill_type = $1 AND cp_day < $2",
    )
    .bind(i16::from(crate::honor::HONORABLE))
    .bind(before)
    .fetch_one(pool)
    .await?;
    Ok(row.0)
}

/// Every character's honorable contribution and kill count logged on days `[from, to)`. upstream:
/// `ObjectMgr::LoadStandingList(dateBegin)` — `SUM(honor)` of the `TYPE = HONORABLE` rows and the
/// count of those with a victim.
///
/// A runtime query, as [`oldest_honor_log_day`].
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_week_contributions(
    pool: &PgPool,
    from: i32,
    to: i32,
) -> Result<Vec<crate::honor::WeekContribution>, LoadError> {
    let rows: Vec<(i32, f32, i64)> = sqlx::query_as(
        "SELECT character_guid, COALESCE(SUM(honor), 0)::real, COUNT(*) FILTER (WHERE is_kill)          FROM vanilla.character_honor_cp          WHERE kill_type = $1 AND cp_day >= $2 AND cp_day < $3          GROUP BY character_guid",
    )
    .bind(i16::from(crate::honor::HONORABLE))
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(guid, cp, kills)| {
            Some(crate::honor::WeekContribution {
                guid: u32::try_from(guid).ok()?,
                cp,
                kills: u32::try_from(kills).unwrap_or(u32::MAX),
            })
        })
        .collect())
}

/// Sets a character's running week after a maintenance: the contribution and kills already logged
/// in the new week (a run that was late finds part of the new week behind it). A runtime query, as
/// [`oldest_honor_log_day`].
///
/// # Errors
/// Returns [`LoadError`] if the update fails.
pub async fn set_honor_week(
    pool: &PgPool,
    guid: u32,
    this_week_cp: f32,
    this_week_kills: u32,
) -> Result<(), LoadError> {
    sqlx::query(
        "UPDATE vanilla.character SET this_week_cp = $1, this_week_kills = $2 WHERE guid = $3",
    )
    .bind(this_week_cp)
    .bind(i32::try_from(this_week_kills).unwrap_or(i32::MAX))
    .bind(i32::try_from(guid).unwrap_or(0))
    .execute(pool)
    .await?;
    Ok(())
}

/// The day the weekly honor maintenance last ran (`0` if never), so a restart cannot re-run it.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn load_honor_maintenance_day(pool: &PgPool) -> Result<i32, LoadError> {
    let row = sqlx::query!("SELECT last_run_day FROM vanilla.honor_maintenance WHERE id = 1")
        .fetch_optional(pool)
        .await?;
    Ok(row.map_or(0, |r| r.last_run_day))
}

/// Records the maintenance day the weekly honor maintenance ranked up to, and prunes log entries
/// more than two weeks older.
///
/// # Errors
/// Returns [`LoadError`] if a query fails.
pub async fn finish_honor_maintenance(pool: &PgPool, day: i32) -> Result<(), LoadError> {
    sqlx::query!(
        "UPDATE vanilla.honor_maintenance SET last_run_day = $1 WHERE id = 1",
        day,
    )
    .execute(pool)
    .await?;
    sqlx::query!(
        "DELETE FROM vanilla.character_honor_cp WHERE cp_day < $1",
        day - 14,
    )
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    /// The weekly maintenance's two runtime log queries decode against the live schema
    /// (`cp_day integer`, `honor real`, `kill_type smallint`) and agree with a plain count — a
    /// width mismatch would fail the decode, and a bound of the wrong type would match nothing.
    ///
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_honor_log_queries_decode_against_the_live_schema() -> anyhow::Result<()> {
        let pool = db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?;

        let oldest = super::oldest_honor_log_day(&pool, i32::MAX).await?;
        let everything = super::load_week_contributions(&pool, i32::MIN, i32::MAX).await?;
        let characters: i64 = sqlx::query_scalar(
            "SELECT count(DISTINCT character_guid) FROM vanilla.character_honor_cp \
             WHERE kill_type = 1",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            i64::try_from(everything.len()).unwrap_or(i64::MAX),
            characters,
            "one row per character with an honorable log entry"
        );
        assert_eq!(
            oldest.is_some(),
            characters > 0,
            "an oldest day exists exactly when the log has honorable rows"
        );
        Ok(())
    }
}
