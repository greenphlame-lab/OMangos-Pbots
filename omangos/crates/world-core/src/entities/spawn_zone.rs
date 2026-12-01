//! Startup regeneration of the spawn zone/area lookup tables (`Spawns.ZoneArea`).
//!
//! `vanilla.creature_zone` and `vanilla.gameobject_zone` hold one row per static spawn: the zone,
//! the area and the WMO group it stands in. Nothing in the server reads them back — they exist so
//! the content tooling and plain SQL can answer area questions ("every spawn in Duskwood",
//! "everything inside the Deadmines") without a terrain and vmap stack of their own. The pass
//! truncates both tables and rewrites them whole, which is why it is gated behind `Spawns.ZoneArea`
//! (off by default) and run for one boot after the spawn data or the extracted map data changes.
//!
//! Both tables are **content** tables, already part of the transpiled world schema — created in
//! `crates/db/migrations/vanilla/0001_initial_schema.sql` (`:658`, `:1208`) and given their
//! `wmogroupid` column by `0007_classicdb_4833_cls_rework.sql`, which carries upstream's
//! `z2831_01_mangos_wmogroupgen.sql`. This module writes them; it does not define them, and there is
//! no character migration for them. Their columns are upstream's, lowercased by the transpiler:
//! `Guid`/`ZoneId`/`AreaId`/`WmoGroupId` -> `guid`/`zoneid`/`areaid`/`wmogroupid`.
//!
//! Each spawn is resolved by exactly one probe, [`crate::world::zone_area_at_parts`], which is this
//! port's `TerrainInfo::GetZoneAndAreaId(zone, area, x, y, z, &wmoGroupId)`. Creature spawns are
//! probed at their `position_z`; gameobject spawns at `position_z + 1` — upstream's offset, kept
//! because it is load-bearing (a gameobject's stored Z sits on the surface it was placed against, so
//! probing exactly at it can land the ray on the wrong side of that surface).
//!
//! **Upstream's defect is deliberately not reproduced.** `ObjectMgr::GenerateZoneAndAreaIds` flushes
//! only whole batches of 100 tuples and never flushes either loop's remainder, so the tail of both
//! tables is silently dropped; and it resets neither the counter nor the accumulated tuple string
//! between the creature loop and the gameobject loop, so whatever creature tuples were left over get
//! written into `gameobject_zone` under the gameobject INSERT. This port writes every row, each to
//! its own table. Filed as U29 in `docs/porting/UPSTREAM_BUGS.md`.
//!
//! Every statement here is a runtime `sqlx::query` (the `.sqlx` offline cache is frozen), so none of
//! them is type-checked at compile time — the `*decodes_against_the_live_schema` test at the foot of
//! this file is what pins the column types they bind and decode.
//!
//! upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::GenerateZoneAndAreaIds` (:6067),
//! called from classic/src/game/World/World.cpp `World::SetInitialWorldSettings` (:1077) under
//! `CONFIG_BOOL_REGEN_ZONE_AREA_ON_STARTUP` ("Spawns.ZoneArea", :840)

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use db::PgPool;

/// How many resolved tuples go into one INSERT.
///
/// Upstream flushes every 100 tuples. The batch size is an implementation detail — completeness is
/// not — and a Postgres array-unnest INSERT is happiest with a much larger one.
const INSERT_BATCH: usize = 10_000;

/// One spawn awaiting resolution: its guid and the position the probe is taken at.
struct Spawn {
    /// `creature.guid` / `gameobject.guid` — a `bigint` in this schema, so it is carried as `i64`.
    guid: i64,
    /// The spawn's world X.
    x: f32,
    /// The spawn's world Y.
    y: f32,
    /// The spawn's stored Z, before the pass adds its probe offset.
    z: f32,
}

/// A resolved spawn, ready to be written to the lookup table.
struct Resolved {
    /// The spawn's guid, verbatim.
    guid: i64,
    /// `AreaTable.dbc` zone id (an area's `zone` parent, or the area itself).
    zone_id: i32,
    /// `AreaTable.dbc` area id, `0` when the point resolves to no area at all.
    area_id: i32,
    /// `WMOAreaTable.dbc` group id, `0` when the point is not inside a named building.
    wmo_group_id: i32,
}

/// One arm of the pass: the statements it runs and the height it probes at.
///
/// The two arms of upstream's function differ in exactly three things — the table read, the table
/// written, and the probe height — so they are data here rather than a copy-pasted second loop.
/// That is also what makes it structurally impossible to repeat upstream's cross-contamination of
/// `gameobject_zone` with leftover creature tuples.
///
/// Every statement is a whole `&'static str` rather than one base with the table name interpolated
/// into it: sqlx 0.9 accepts only `SqlSafeStr` (`&'static str`) for `query`/`query_as`/`query_scalar`
/// precisely so a statement can never be assembled out of runtime data. The same constraint is why
/// [`crate::entities::deleted_characters`] spells its three search forms out in full.
#[derive(Debug, Clone, Copy)]
struct Pass {
    /// The lookup table this arm rewrites — for the log lines only, never for a statement.
    table: &'static str,
    /// Empties the lookup table before the rewrite. upstream: `TRUNCATE creature_zone`.
    truncate: &'static str,
    /// Every map that has a spawn of this kind, so terrain and navigation data is opened once per map.
    maps: &'static str,
    /// One map's spawns: the guid and the position the probe is taken at.
    spawns: &'static str,
    /// Writes one batch of resolved spawns.
    insert: &'static str,
    /// Added to the spawn's stored `position_z` before probing.
    z_offset: f32,
}

/// `vanilla.creature` -> `vanilla.creature_zone`, probed at the spawn's stored `position_z`.
///
/// upstream: `info->GetZoneAndAreaId(zoneId, areaId, creature.posX, creature.posY, creature.posZ,
/// &wmoGroupId)` + `INSERT INTO creature_zone(Guid, ZoneId, AreaId, WmoGroupId)`
const CREATURES: Pass = Pass {
    table: "vanilla.creature_zone",
    truncate: "TRUNCATE vanilla.creature_zone",
    maps: "SELECT DISTINCT map FROM vanilla.creature ORDER BY map",
    spawns: "SELECT guid, position_x::real, position_y::real, position_z::real \
             FROM vanilla.creature WHERE map = $1 ORDER BY guid",
    insert: "INSERT INTO vanilla.creature_zone (guid, zoneid, areaid, wmogroupid) \
             SELECT * FROM UNNEST($1::int8[], $2::int4[], $3::int4[], $4::int4[])",
    z_offset: 0.0,
};

/// `vanilla.gameobject` -> `vanilla.gameobject_zone`, probed one yard above the stored `position_z`.
///
/// upstream: `info->GetZoneAndAreaId(zoneId, areaId, go.posX, go.posY, go.posZ + 1, &wmoGroupId)` +
/// `INSERT INTO gameobject_zone(Guid, ZoneId, AreaId, WmoGroupId)`
const GAMEOBJECTS: Pass = Pass {
    table: "vanilla.gameobject_zone",
    truncate: "TRUNCATE vanilla.gameobject_zone",
    maps: "SELECT DISTINCT map FROM vanilla.gameobject ORDER BY map",
    spawns: "SELECT guid, position_x::real, position_y::real, position_z::real \
             FROM vanilla.gameobject WHERE map = $1 ORDER BY guid",
    insert: "INSERT INTO vanilla.gameobject_zone (guid, zoneid, areaid, wmogroupid) \
             SELECT * FROM UNNEST($1::int8[], $2::int4[], $3::int4[], $4::int4[])",
    z_offset: 1.0,
};

/// Rebuilds `vanilla.creature_zone` and `vanilla.gameobject_zone` from the static spawn tables,
/// returning `(creature rows written, gameobject rows written)`.
///
/// Both tables are truncated first and then written in full — every spawn in the source table gets a
/// row, on every map, whether or not that map has navigation data (a map without it answers from the
/// terrain area grid alone, with a WMO group of 0, exactly as the live server's area lookup does).
///
/// This takes minutes and reads a large amount of navigation data, so it logs its progress per map.
///
/// # Errors
/// Returns the underlying [`sqlx::Error`] if any of the reads or writes fails. A map whose
/// navigation data is missing or unreadable is not an error — it is logged and resolved from the
/// terrain grid.
///
/// # Panics
/// Panics if a per-map resolve task panics (the blocking pass owns no shared state, so it can only
/// do so if the terrain or navigation layer does).
///
/// upstream: classic/src/game/Globals/ObjectMgr.cpp `ObjectMgr::GenerateZoneAndAreaIds`
pub async fn regenerate_zone_and_area_ids(
    pool: &PgPool,
    dbc: &Arc<dbc::Dbc>,
    data_dir: &Path,
) -> Result<(u64, u64), sqlx::Error> {
    let creatures = regenerate_one(pool, dbc, data_dir, CREATURES).await?;
    let gameobjects = regenerate_one(pool, dbc, data_dir, GAMEOBJECTS).await?;
    Ok((creatures, gameobjects))
}

/// One arm of the pass: truncate the lookup table, then resolve and write every spawn of its source
/// table, map by map.
async fn regenerate_one(
    pool: &PgPool,
    dbc: &Arc<dbc::Dbc>,
    data_dir: &Path,
    pass: Pass,
) -> Result<u64, sqlx::Error> {
    let started = Instant::now();
    sqlx::query(pass.truncate).execute(pool).await?;

    let maps: Vec<i32> = sqlx::query_scalar(pass.maps).fetch_all(pool).await?;
    tracing::info!(
        table = pass.table,
        maps = maps.len(),
        "regenerating the spawn zone/area lookup"
    );

    let mut written: u64 = 0;
    for map in maps {
        let Ok(map_id) = u32::try_from(map) else {
            tracing::warn!(
                table = pass.table,
                map,
                "skipping the spawns on a negative map id"
            );
            continue;
        };

        let spawns: Vec<Spawn> = sqlx::query_as(pass.spawns)
            .bind(map)
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|(guid, x, y, z): (i64, f32, f32, f32)| Spawn { guid, x, y, z })
            .collect();
        if spawns.is_empty() {
            continue;
        }

        // The probe blocks: a navigation tile is deserialized inline (tens of ms each), and the
        // terrain grid is read from disk. That cannot run on an async worker.
        let spawn_count = spawns.len();
        let dbc = dbc.clone();
        let data_dir = data_dir.to_path_buf();
        let resolved =
            tokio::task::spawn_blocking(move || resolve_map(&dbc, &data_dir, map_id, pass, spawns))
                .await
                .expect("the spawn zone/area resolve task");

        written += insert_resolved(pool, pass, &resolved).await?;
        tracing::info!(
            table = pass.table,
            map_id,
            spawns = spawn_count,
            written,
            "resolved a map's spawns"
        );
    }

    tracing::info!(
        table = pass.table,
        rows = written,
        elapsed_secs = started.elapsed().as_secs(),
        "spawn zone/area lookup rebuilt"
    );
    Ok(written)
}

/// Resolves every spawn on one map. Blocking: this is the terrain + navigation probe pass.
///
/// Upstream keeps every grid it touches loaded for the whole pass, which for a continent is a large
/// amount of collision geometry on this port's all-Rust stack. Instead the spawns are grouped by the
/// ADT tile that answers their probe and each tile is made resident on its own, replacing the
/// previous one. That is exact rather than approximate: [`nav::NavMap::area_info`] looks the point up
/// in the tile containing it and in no other, so a neighbouring tile could not have changed the
/// answer. `debug_reload_window(centre, 0)` is the primitive that does it — it drops every resident
/// tile, builds the one tile containing `centre` synchronously, and freezes the map's lazy loader
/// (`all_loaded`), which is also what keeps the *first* probe of each tile from answering against a
/// tile the background builder has not delivered yet.
///
/// Grouping by tile is the only thing world-core wants `nav-geom` itself for: `nav_geom::tile_of` is
/// the same `(x, y) -> ADT` mapping the nav map keys its resident set by, and duplicating that
/// formula here would let the two drift apart silently.
fn resolve_map(
    dbc: &dbc::Dbc,
    data_dir: &Path,
    map_id: u32,
    pass: Pass,
    mut spawns: Vec<Spawn>,
) -> Vec<Resolved> {
    // A map absent from `Map.dbc`, or with no nav artifacts, resolves from the terrain area grid
    // alone (WMO group 0) rather than being skipped — that is the same fail-open answer the running
    // server's area lookup gives, and every spawn still gets its row.
    let mut nav = dbc.map_internal_name(map_id).and_then(|name| {
        match nav::NavMap::load(&data_dir.join("nav"), name) {
            Ok(map) => Some(map),
            Err(err) => {
                tracing::warn!(
                    map_id,
                    name,
                    ?err,
                    "no navigation data for this map; resolving its spawns from the terrain grid"
                );
                None
            }
        }
    });
    let mut height = terrain::HeightMap::new(data_dir.join("maps"), map_id);

    spawns.sort_unstable_by_key(|spawn| nav_geom::tile_of(spawn.x, spawn.y));
    let mut window: Option<(i32, i32)> = None;
    let mut resolved = Vec::with_capacity(spawns.len());
    for spawn in spawns {
        let tile = nav_geom::tile_of(spawn.x, spawn.y);
        if window != Some(tile)
            && let Some(nav) = nav.as_mut()
        {
            nav.debug_reload_window((spawn.x, spawn.y), 0);
            window = Some(tile);
        }
        let (zone, area, wmo_group_id) = crate::world::zone_area_at_parts(
            nav.as_mut(),
            &mut height,
            dbc,
            map_id,
            spawn.x,
            spawn.y,
            spawn.z + pass.z_offset,
        );
        resolved.push(Resolved {
            guid: spawn.guid,
            zone_id: i32::from_ne_bytes(zone.to_ne_bytes()),
            area_id: i32::from_ne_bytes(area.to_ne_bytes()),
            wmo_group_id,
        });
    }
    resolved
}

/// Writes resolved spawns to their lookup table in batches, returning how many rows landed.
async fn insert_resolved(
    pool: &PgPool,
    pass: Pass,
    resolved: &[Resolved],
) -> Result<u64, sqlx::Error> {
    let mut written: u64 = 0;
    for batch in resolved.chunks(INSERT_BATCH) {
        let guids: Vec<i64> = batch.iter().map(|row| row.guid).collect();
        let zones: Vec<i32> = batch.iter().map(|row| row.zone_id).collect();
        let areas: Vec<i32> = batch.iter().map(|row| row.area_id).collect();
        let groups: Vec<i32> = batch.iter().map(|row| row.wmo_group_id).collect();
        written += sqlx::query(pass.insert)
            .bind(&guids)
            .bind(&zones)
            .bind(&areas)
            .bind(&groups)
            .execute(pool)
            .await?
            .rows_affected();
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{CREATURES, GAMEOBJECTS, regenerate_zone_and_area_ids};

    /// The two arms address different tables and probe at different heights, and every statement
    /// names its own table outright. Upstream's second loop is a copy of the first with the table
    /// names swapped, and it forgets to reset the accumulated tuples between them, which is exactly
    /// how creature rows end up in `gameobject_zone`.
    #[test]
    fn each_spawn_kind_owns_its_own_tables_and_probe_height() {
        assert_eq!(CREATURES.table, "vanilla.creature_zone");
        assert_eq!(GAMEOBJECTS.table, "vanilla.gameobject_zone");
        assert_ne!(CREATURES.table, GAMEOBJECTS.table);

        for (pass, source, target) in [
            (CREATURES, "vanilla.creature", "vanilla.creature_zone"),
            (GAMEOBJECTS, "vanilla.gameobject", "vanilla.gameobject_zone"),
        ] {
            assert_eq!(pass.truncate, format!("TRUNCATE {target}"));
            assert!(pass.maps.contains(&format!(" FROM {source} ")));
            assert!(
                pass.spawns
                    .contains(&format!("FROM {source} WHERE map = $1"))
            );
            assert!(pass.insert.starts_with(&format!(
                "INSERT INTO {target} (guid, zoneid, areaid, wmogroupid)"
            )));
        }

        // upstream: creatures probe at `posZ`, gameobjects at `posZ + 1`.
        assert!((CREATURES.z_offset - 0.0).abs() < f32::EPSILON);
        assert!((GAMEOBJECTS.z_offset - 1.0).abs() < f32::EPSILON);
    }

    /// Connects to the dev realm.
    async fn dev_pool() -> anyhow::Result<db::PgPool> {
        Ok(db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?)
    }

    /// The column types every bind and decode in this module assumes, plus a round trip through a
    /// guid that does not fit in an `i32`.
    ///
    /// Nothing here is compile-time checked: every statement is a runtime `sqlx::query`. A `guid`
    /// narrowed to `integer`, or a `wmogroupid` widened to an unsigned type, is invisible to
    /// `cargo check`, clippy and the whole unit suite — and the source columns matter just as much,
    /// because the loader decodes `creature.guid` as `i64` and its positions as `f32` through a
    /// `::real` cast. The lookup tables are transpiled content, so their column names carry no
    /// underscores (`zoneid`, not `zone_id`) and `wmogroupid` — bolted on later by upstream's
    /// `z2831_01_mangos_wmogroupgen.sql` — is nullable where the other three are not. The pass
    /// always binds all four, so it never writes the NULL that column would accept.
    ///
    /// Destructive only on the two rows it inserts, both of which it removes on the way out. It
    /// never truncates: the real pass does that, and this runs against the shared dev database.
    /// Named to be collected by `just check-db`.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn the_spawn_zone_lookup_decodes_against_the_live_schema() -> anyhow::Result<()> {
        let pool = dev_pool().await?;

        for table in ["creature_zone", "gameobject_zone"] {
            let types: Vec<(String, String, String)> = sqlx::query_as(
                "SELECT column_name::text, data_type::text, is_nullable::text
                 FROM information_schema.columns
                 WHERE table_schema = 'vanilla' AND table_name = $1
                 ORDER BY column_name",
            )
            .bind(table)
            .fetch_all(&pool)
            .await?;
            assert_eq!(
                types,
                vec![
                    ("areaid".to_owned(), "integer".to_owned(), "NO".to_owned()),
                    ("guid".to_owned(), "bigint".to_owned(), "NO".to_owned()),
                    (
                        "wmogroupid".to_owned(),
                        "integer".to_owned(),
                        "YES".to_owned()
                    ),
                    ("zoneid".to_owned(), "integer".to_owned(), "NO".to_owned()),
                ],
                "{table} is bound as (i64, i32, i32, i32)"
            );
        }

        // The source columns the per-map read decodes: a `bigint` guid and `numeric` positions cast
        // to `real`, on an `integer` map id.
        for table in ["creature", "gameobject"] {
            let types: Vec<(String, String)> = sqlx::query_as(
                "SELECT column_name::text, data_type::text FROM information_schema.columns
                 WHERE table_schema = 'vanilla' AND table_name = $1
                   AND column_name IN ('guid', 'map', 'position_x', 'position_y', 'position_z')
                 ORDER BY column_name",
            )
            .bind(table)
            .fetch_all(&pool)
            .await?;
            assert_eq!(
                types,
                vec![
                    ("guid".to_owned(), "bigint".to_owned()),
                    ("map".to_owned(), "integer".to_owned()),
                    ("position_x".to_owned(), "numeric".to_owned()),
                    ("position_y".to_owned(), "numeric".to_owned()),
                    ("position_z".to_owned(), "numeric".to_owned()),
                ],
                "{table} spawns are read as (i64, f32, f32, f32) on an i32 map"
            );
        }

        // A guid past `i32::MAX` survives the write and the read back — the whole point of the
        // `bigint` key — and so does a negative WMO group id.
        let guid = 9_000_000_001_i64;
        for (table, delete, insert, read) in [
            (
                "vanilla.creature_zone",
                "DELETE FROM vanilla.creature_zone WHERE guid = $1",
                CREATURES.insert,
                "SELECT guid, zoneid, areaid, wmogroupid FROM vanilla.creature_zone WHERE guid = $1",
            ),
            (
                "vanilla.gameobject_zone",
                "DELETE FROM vanilla.gameobject_zone WHERE guid = $1",
                GAMEOBJECTS.insert,
                "SELECT guid, zoneid, areaid, wmogroupid FROM vanilla.gameobject_zone \
                 WHERE guid = $1",
            ),
        ] {
            sqlx::query(delete).bind(guid).execute(&pool).await?;
            let written = sqlx::query(insert)
                .bind(vec![guid])
                .bind(vec![1_497_i32])
                .bind(vec![1_519_i32])
                .bind(vec![-1_i32])
                .execute(&pool)
                .await?
                .rows_affected();
            assert_eq!(written, 1);

            let row: (i64, i32, i32, i32) =
                sqlx::query_as(read).bind(guid).fetch_one(&pool).await?;
            assert_eq!(
                row,
                (guid, 1_497, 1_519, -1),
                "{table} round-trips a bigint guid and a negative WMO group id"
            );

            sqlx::query(delete).bind(guid).execute(&pool).await?;
        }
        Ok(())
    }

    /// The pass itself, end to end on the real content: it must leave exactly one row per spawn in
    /// each table — no map skipped, no batch remainder dropped, and no creature guid in
    /// `gameobject_zone` (upstream drops both tails and leaks the creature remainder into the
    /// gameobject table; see U29).
    ///
    /// Destructive: it truncates and rewrites both lookup tables, which is what the pass does. Both
    /// are pure derived data, so that is safe in itself — but it also takes minutes and needs the
    /// extracted `data/` tree, so it stays ignored and is run by hand.
    #[tokio::test]
    #[ignore = "destructive (truncates both lookup tables); needs Postgres with imported content \
                and an extracted data/ tree"]
    async fn the_pass_writes_one_row_per_spawn() -> anyhow::Result<()> {
        let pool = dev_pool().await?;
        let data_dir =
            PathBuf::from(std::env::var("OMANGOS_DATA_DIR").unwrap_or_else(|_| "data".to_owned()));
        let dbc = std::sync::Arc::new(dbc::Dbc::load(data_dir.join("dbc"))?);

        let (creatures, gameobjects) = regenerate_zone_and_area_ids(&pool, &dbc, &data_dir).await?;

        let expected_creatures: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM vanilla.creature")
            .fetch_one(&pool)
            .await?;
        let expected_gameobjects: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM vanilla.gameobject")
                .fetch_one(&pool)
                .await?;
        assert_eq!(
            (i64::try_from(creatures)?, i64::try_from(gameobjects)?),
            (expected_creatures, expected_gameobjects),
            "every spawn is written; neither table's tail is dropped"
        );

        let stored_creatures: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM vanilla.creature_zone")
                .fetch_one(&pool)
                .await?;
        let stored_gameobjects: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM vanilla.gameobject_zone")
                .fetch_one(&pool)
                .await?;
        assert_eq!(
            (stored_creatures, stored_gameobjects),
            (expected_creatures, expected_gameobjects)
        );

        let strays: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM vanilla.gameobject_zone gz \
             WHERE NOT EXISTS (SELECT 1 FROM vanilla.gameobject g WHERE g.guid = gz.guid)",
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            strays, 0,
            "no creature tuple leaks into the gameobject table"
        );
        Ok(())
    }
}
