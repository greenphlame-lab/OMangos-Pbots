//! Reading one instance map's spawns, links, bosses and entrance from the content DB.
//!
//! Read-only `SELECT`s against the world content schema (`vanilla` by default). Runtime-built
//! queries (no `sqlx` macros): this is an offline tool pointed at whatever DB the developer names,
//! so it carries no offline query cache. Every query is wrapped in `AssertSqlSafe` because the
//! only thing interpolated into it is the schema name, which [`load`] first checks is a plain
//! lowercase identifier; every value is a bound parameter.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};
use sqlx::{PgPool, Row};

use route_gen::{BossTag, Point, Spawn, aggro_radius, assist_radius};

/// `CREATURE_TYPE_CRITTER`: rats and the like, never part of a pull.
// upstream: classic/src/game/Globals/SharedDefines.h [CreatureType]
const CREATURE_TYPE_CRITTER: i32 = 8;

/// Unit flags that make a spawn no pull at all: `UNIT_FLAG_SPAWNING` (not attackable),
/// `UNIT_FLAG_IMMUNE_TO_PLAYER`, `UNIT_FLAG_UNINTERACTIBLE`.
// upstream: classic/src/game/Entities/Unit.h [UnitFlags]
const UNPULLABLE_FLAGS: i64 = 0x0000_0002 | 0x0000_0100 | 0x0200_0000;

/// `FLAG_AGGRO_ON_AGGRO | FLAG_TO_AGGRO_ON_AGGRO`: a link that makes linked creatures fight
/// together. The other linking flags (respawn, despawn, follow) do not bring a creature into a pull.
// upstream: classic/src/game/Entities/CreatureLinkingMgr.h [CreatureLinkingFlags]
const AGGRO_LINK_FLAGS: i32 = 0x0001 | 0x0002;

/// `SPAWN_GROUP_CREATURE`.
// upstream: classic/src/game/Maps/SpawnGroupDefines.h [SpawnGroupType]
const SPAWN_GROUP_CREATURE: i32 = 0;

/// The summon effects (`SPELL_EFFECT_SUMMON`, `_SUMMON_WILD`, `_SUMMON_GUARDIAN`) through which a
/// spawned creature can start an encounter whose credit creature is not itself spawned (Sneed's
/// Shredder ejects Sneed on death).
// upstream: classic/src/game/Globals/SharedDefines.h [SpellEffects]
const SUMMON_EFFECTS: [i32; 3] = [28, 41, 42];

/// What the generator needs from the content DB about one map.
pub struct MapContent {
    pub spawns: Vec<Spawn>,
    pub links: Vec<(u32, u32)>,
    pub entrance: Point,
    /// Spawns left out, with why, for the run's log.
    pub excluded: Vec<(u32, &'static str)>,
}

fn guid(v: i64) -> Result<u32> {
    u32::try_from(v).with_context(|| format!("guid {v} out of range"))
}

/// Loads `map_id`'s content from `schema` (an identifier, checked here).
///
/// # Errors
/// Fails on a query error, an invalid schema name, or a map with no entrance trigger.
pub async fn load(pool: &PgPool, schema: &str, map_id: u32) -> Result<MapContent> {
    if schema.is_empty() || !schema.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
        bail!("schema {schema:?} is not a plain lowercase identifier");
    }
    let map = i32::try_from(map_id).context("map id out of range")?;

    // Spawns. A random-entry spawn (`creature.id` 0) takes its lowest `creature_spawn_entry`, so the
    // name/radii are stable between runs. `spawnMask` 0 marks a spawn only a script summons (the
    // Deadmines' post-boss patrols): it is not in the instance when the group zones in.
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT c.guid, e.entry, btrim(t.name) AS name, \
                c.position_x::float4 AS x, c.position_y::float4 AS y, c.position_z::float4 AS z, \
                c.movementtype::int4 AS movementtype, c.spawnmask::int4 AS spawnmask, \
                t.detection, t.callforhelp, t.creaturetype::int4 AS creaturetype, t.unitflags \
           FROM {schema}.creature c \
           CROSS JOIN LATERAL (SELECT COALESCE(NULLIF(c.id, 0), \
                (SELECT min(se.entry) FROM {schema}.creature_spawn_entry se WHERE se.guid = c.guid)) \
                AS entry) e \
           JOIN {schema}.creature_template t ON t.entry = e.entry \
          WHERE c.map = $1 \
          ORDER BY c.guid"
    )))
    .bind(map)
    .fetch_all(pool)
    .await
    .context("reading the map's creature spawns")?;

    let mut spawns = Vec::with_capacity(rows.len());
    let mut excluded = Vec::new();
    for row in rows {
        let g = guid(row.try_get("guid")?)?;
        let creature_type: i32 = row.try_get("creaturetype")?;
        let unit_flags: i64 = row.try_get("unitflags")?;
        let spawn_mask: i32 = row.try_get("spawnmask")?;
        if spawn_mask == 0 {
            excluded.push((g, "spawnMask 0: summoned by a script, not present on entry"));
            continue;
        }
        if creature_type == CREATURE_TYPE_CRITTER {
            excluded.push((g, "critter"));
            continue;
        }
        if unit_flags & UNPULLABLE_FLAGS != 0 {
            excluded.push((g, "not attackable by players"));
            continue;
        }
        let detection: i64 = row.try_get("detection")?;
        let call_for_help: i64 = row.try_get("callforhelp")?;
        let movement: i32 = row.try_get("movementtype")?;
        spawns.push(Spawn {
            guid: g,
            entry: u32::try_from(row.try_get::<i32, _>("entry")?).context("entry")?,
            name: row.try_get("name")?,
            pos: Point {
                x: row.try_get("x")?,
                y: row.try_get("y")?,
                z: row.try_get("z")?,
            },
            aggro: aggro_radius(u32::try_from(detection).unwrap_or(0)),
            assist: assist_radius(u32::try_from(call_for_help).unwrap_or(0)),
            patrol: movement == 2,
            boss: None,
        });
    }
    let present: BTreeSet<u32> = spawns.iter().map(|s| s.guid).collect();

    let links = load_links(pool, schema, map, &spawns, &present).await?;
    tag_bosses(pool, schema, &mut spawns).await?;

    let entrance = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT target_position_x AS x, target_position_y AS y, target_position_z AS z \
           FROM {schema}.areatrigger_teleport WHERE target_map = $1 ORDER BY id LIMIT 1"
    )))
    .bind(map)
    .fetch_optional(pool)
    .await
    .context("reading the map's entrance trigger")?
    .with_context(|| format!("no areatrigger_teleport targets map {map_id}: no entrance"))?;
    let entrance = Point {
        x: entrance.try_get("x")?,
        y: entrance.try_get("y")?,
        z: entrance.try_get("z")?,
    };

    Ok(MapContent {
        spawns,
        links,
        entrance,
        excluded,
    })
}

/// The content's pack bonds among `spawns`: per-guid aggro links, per-entry aggro links resolved
/// the way the reference resolves them, and creature spawn groups.
async fn load_links(
    pool: &PgPool,
    schema: &str,
    map: i32,
    spawns: &[Spawn],
    present: &BTreeSet<u32>,
) -> Result<Vec<(u32, u32)>> {
    let mut links = BTreeSet::new();

    // upstream: classic/src/game/Entities/CreatureLinkingMgr.cpp [CreatureLinkingMgr::LoadFromDB]
    for row in sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT l.guid, l.master_guid, l.flag FROM {schema}.creature_linking l \
           JOIN {schema}.creature c ON c.guid = l.guid WHERE c.map = $1"
    )))
    .bind(map)
    .fetch_all(pool)
    .await
    .context("reading creature_linking")?
    {
        let flag: i32 = row.try_get("flag")?;
        let (a, b) = (
            guid(row.try_get("guid")?)?,
            guid(row.try_get("master_guid")?)?,
        );
        if flag & AGGRO_LINK_FLAGS != 0 && present.contains(&a) && present.contains(&b) {
            links.insert((a.min(b), a.max(b)));
        }
    }

    // A per-entry link binds a slave to the masters of `master_entry` within `search_range` (2D,
    // strict); a range of 0 is map-wide with a unique master, taken here as the nearest one.
    // upstream: classic/src/game/Entities/CreatureLinkingMgr.cpp [CreatureLinkingHolder::IsSlaveInRangeOfMaster]
    for row in sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT entry, master_entry, flag, search_range FROM {schema}.creature_linking_template \
          WHERE map = $1 ORDER BY entry, master_entry"
    )))
    .bind(map)
    .fetch_all(pool)
    .await
    .context("reading creature_linking_template")?
    {
        let flag: i32 = row.try_get("flag")?;
        if flag & AGGRO_LINK_FLAGS == 0 {
            continue;
        }
        let entry = u32::try_from(row.try_get::<i32, _>("entry")?).unwrap_or(0);
        let master = u32::try_from(row.try_get::<i32, _>("master_entry")?).unwrap_or(0);
        let range = f32::from(u16::try_from(row.try_get::<i32, _>("search_range")?).unwrap_or(0));
        for slave in spawns.iter().filter(|s| s.entry == entry) {
            let masters = spawns
                .iter()
                .filter(|m| m.entry == master && m.guid != slave.guid)
                .map(|m| {
                    let d2 = (m.pos.x - slave.pos.x).powi(2) + (m.pos.y - slave.pos.y).powi(2);
                    (d2, m.guid)
                });
            if range > 0.0 {
                for (d2, m) in masters {
                    if d2 < range * range {
                        links.insert((slave.guid.min(m), slave.guid.max(m)));
                    }
                }
            } else if let Some((_, m)) =
                masters.min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            {
                links.insert((slave.guid.min(m), slave.guid.max(m)));
            }
        }
    }

    // A creature spawn group spawns, and is meant to be fought, together.
    let mut groups: BTreeMap<i32, Vec<u32>> = BTreeMap::new();
    for row in sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT s.id, s.guid FROM {schema}.spawn_group_spawn s \
           JOIN {schema}.spawn_group g ON g.id = s.id \
           JOIN {schema}.creature c ON c.guid = s.guid \
          WHERE g.type = $2 AND c.map = $1 ORDER BY s.id, s.guid"
    )))
    .bind(map)
    .bind(SPAWN_GROUP_CREATURE)
    .fetch_all(pool)
    .await
    .context("reading spawn groups")?
    {
        let g = guid(i64::from(row.try_get::<i32, _>("guid")?))?;
        if present.contains(&g) {
            groups.entry(row.try_get("id")?).or_default().push(g);
        }
    }
    for members in groups.values() {
        for pair in members.windows(2) {
            if let [a, b] = pair {
                links.insert((*a.min(b), *a.max(b)));
            }
        }
    }

    Ok(links.into_iter().collect())
}

/// Tags the boss spawns: each `instance_encounters` kill credit (`creditType` 0) whose creature
/// spawns on the map, or — when it does not — the spawn whose template spell summons it.
/// A boss's `order` is its encounter's `instance_encounters.entry`.
async fn tag_bosses(pool: &PgPool, schema: &str, spawns: &mut [Spawn]) -> Result<()> {
    let entries: BTreeSet<u32> = spawns.iter().map(|s| s.entry).collect();
    let encounters = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT e.entry, e.creditentry, btrim(t.name) AS name \
           FROM {schema}.instance_encounters e \
           JOIN {schema}.creature_template t ON t.entry = e.creditentry \
          WHERE e.credittype = 0 ORDER BY e.entry"
    )))
    .fetch_all(pool)
    .await
    .context("reading instance_encounters")?;

    // Every summon spell's (spell, summoned entry) pair, for the credit creatures that spawn later.
    let mut summoned_by: BTreeMap<u32, Vec<u32>> = BTreeMap::new(); // creature entry -> spells
    for row in sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT id, effect1::int4 AS e1, effectmiscvalue1::int4 AS m1, \
                effect2::int4 AS e2, effectmiscvalue2::int4 AS m2, \
                effect3::int4 AS e3, effectmiscvalue3::int4 AS m3 \
           FROM {schema}.spell_template \
          WHERE effect1 IN (28, 41, 42) OR effect2 IN (28, 41, 42) OR effect3 IN (28, 41, 42)"
    )))
    .fetch_all(pool)
    .await
    .context("reading summon spells")?
    {
        let spell = u32::try_from(row.try_get::<i64, _>("id")?).unwrap_or(0);
        for (effect_col, misc_col) in [("e1", "m1"), ("e2", "m2"), ("e3", "m3")] {
            let effect: i32 = row.try_get(effect_col)?;
            let misc: i32 = row.try_get(misc_col)?;
            if SUMMON_EFFECTS.contains(&effect)
                && let Ok(target) = u32::try_from(misc)
            {
                summoned_by.entry(target).or_default().push(spell);
            }
        }
    }
    let template_spells = template_spells(pool, schema, &entries).await?;

    for row in encounters {
        let order = u32::try_from(row.try_get::<i64, _>("entry")?).unwrap_or(u32::MAX);
        let credit = u32::try_from(row.try_get::<i64, _>("creditentry")?).unwrap_or(0);
        let name: String = row.try_get("name")?;
        if entries.contains(&credit) {
            for s in spawns.iter_mut().filter(|s| s.entry == credit) {
                s.boss = Some(BossTag {
                    name: name.clone(),
                    order,
                });
            }
            continue;
        }
        // `instance_encounters` names no map, so an encounter whose credit creature neither spawns
        // here nor is summoned by a spawn here belongs to another map (or is one the dungeon's
        // overrides must place by hand); either way there is nothing to tag.
        let spells = summoned_by.get(&credit).cloned().unwrap_or_default();
        let summoners: BTreeSet<u32> = template_spells
            .iter()
            .filter(|(_, list)| list.iter().any(|sp| spells.contains(sp)))
            .map(|(entry, _)| *entry)
            .collect();
        for s in spawns.iter_mut().filter(|s| summoners.contains(&s.entry)) {
            tracing::info!(
                guid = s.guid,
                spawn = %s.name,
                encounter = %name,
                "boss encounter starts from a spawn that summons its credit creature"
            );
            s.boss = Some(BossTag {
                name: s.name.clone(),
                order,
            });
        }
    }
    Ok(())
}

/// `creature_template_spells` per entry, for the entries spawned on the map.
async fn template_spells(
    pool: &PgPool,
    schema: &str,
    entries: &BTreeSet<u32>,
) -> Result<BTreeMap<u32, Vec<u32>>> {
    let ids: Vec<i32> = entries
        .iter()
        .filter_map(|&entry| i32::try_from(entry).ok())
        .collect();
    let mut out: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for row in sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT entry, ARRAY[spell1, spell2, spell3, spell4, spell5, spell6, spell7, spell8, \
                spell9, spell10]::int4[] AS spells \
           FROM {schema}.creature_template_spells WHERE entry = ANY($1) ORDER BY entry, setid"
    )))
    .bind(&ids)
    .fetch_all(pool)
    .await
    .context("reading creature_template_spells")?
    {
        let entry = u32::try_from(row.try_get::<i32, _>("entry")?).unwrap_or(0);
        let spells: Vec<i32> = row.try_get("spells")?;
        out.entry(entry).or_default().extend(
            spells
                .into_iter()
                .filter_map(|s| u32::try_from(s).ok())
                .filter(|&s| s != 0),
        );
    }
    Ok(out)
}
