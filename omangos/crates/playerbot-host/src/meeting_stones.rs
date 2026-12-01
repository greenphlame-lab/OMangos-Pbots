//! The dungeon meeting stones, for the bots' LFG join, the `need <role> for <dungeon>` lookup and
//! the meet-up at a dungeon's stone (design D26).
//!
//! Every `GAMEOBJECT_TYPE_MEETINGSTONE` template whose `meetingstone.areaID` names a real area is a
//! stone: its level band, its dungeon's name, and where its first spawn stands. Loaded once at world
//! boot (the in-map bot tick has no DB pool) and read lock-free.
//!
//! upstream: classic/src/game/LFG/LFGQueue.cpp `LFGQueue::LoadMeetingStones` (`ENABLE_PLAYERBOTS`).

use std::sync::{Arc, OnceLock};

use playerbot_world::MeetingStone;
use sqlx::PgPool;

/// `GAMEOBJECT_TYPE_MEETINGSTONE`. upstream: `SharedDefines.h` `GameobjectTypes`.
const GAMEOBJECT_TYPE_MEETINGSTONE: i16 = 23;

/// One meeting-stone template with its first spawn (none for a template never spawned).
#[derive(sqlx::FromRow)]
struct StoneRow {
    min_level: i64,
    max_level: i64,
    area: i64,
    map: Option<i32>,
    x: Option<f32>,
    y: Option<f32>,
    z: Option<f32>,
}

/// The stone table, set once at boot.
static STONES: OnceLock<Arc<[MeetingStone]>> = OnceLock::new();

/// Load every meeting stone and install the table. Call once at world boot, off a Tokio worker
/// (the query runs through `rt`). A second call is ignored.
pub fn load_and_install(pool: &PgPool, dbc: &dbc::Dbc, rt: &tokio::runtime::Handle) {
    // One row per template: its band and area, and its lowest-guid spawn (none for a template that
    // is never spawned). upstream: `FindGOData` returns the first spawn of the entry.
    let rows: Vec<StoneRow> = rt
        .block_on(async {
            sqlx::query_as(
                "SELECT DISTINCT ON (t.entry) t.data0::bigint AS min_level, \
                 t.data1::bigint AS max_level, t.data2::bigint AS area, g.map::int AS map, \
                 g.position_x::real AS x, g.position_y::real AS y, g.position_z::real AS z \
                 FROM vanilla.gameobject_template t \
                 LEFT JOIN vanilla.gameobject g ON g.id = t.entry \
                 WHERE t.type = $1 ORDER BY t.entry, g.guid",
            )
            .bind(GAMEOBJECT_TYPE_MEETINGSTONE)
            .fetch_all(pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, "loading the meeting stones");
            Vec::new()
        });
    let stones: Vec<MeetingStone> = rows
        .into_iter()
        .filter_map(|row| {
            let StoneRow {
                min_level: min,
                max_level: max,
                area,
                map,
                x,
                y,
                z,
            } = row;
            let area_id = u32::try_from(area).ok()?;
            // upstream: `if (area)` — a stone naming no area is not a stone.
            let name = dbc.area_name(area_id)?.to_owned();
            Some(MeetingStone {
                area_id,
                min_level: u32::try_from(min).unwrap_or(0),
                max_level: u32::try_from(max).unwrap_or(0),
                name,
                map_id: map.and_then(|m| u32::try_from(m).ok()).unwrap_or(0),
                x: x.unwrap_or(0.0),
                y: y.unwrap_or(0.0),
                z: z.unwrap_or(0.0),
                spawned: map.is_some(),
            })
        })
        .collect();
    let count = stones.len();
    if STONES.set(Arc::from(stones)).is_err() {
        tracing::warn!("meeting stones already installed; ignoring");
    } else {
        tracing::info!(stones = count, "loaded the meeting stones");
    }
}

/// The meeting stones (empty until [`load_and_install`]).
#[must_use]
pub fn all() -> Arc<[MeetingStone]> {
    STONES
        .get()
        .map_or_else(|| Arc::from(Vec::new()), Arc::clone)
}
