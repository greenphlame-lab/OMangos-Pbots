//! Graveyard resolution queries, extracted from [`super`](super) (the `entities.rs` monolith split).
//!
//! The `game_graveyard_zone` / `game_worldsafelocs` lookups a death uses: the graveyard linked to
//! the death area/zone/map, an instance's entrance graveyard, the faction default, nearest among an
//! explicit set, and the closest/insert of a zone graveyard link. Persistence plus the one pure
//! decision the reads feed, [`closest_linked_graveyard`] — upstream's area → zone → map tier walk.

use db::PgPool;

use super::LoadError;

/// `game_graveyard_zone.link_kind` 0: `ghost_loc` names an `AreaTable.dbc` area (a sub-area or a
/// zone). upstream: classic/src/game/Globals/GraveyardManager.h `GRAVEYARD_AREALINK`
pub const GRAVEYARD_AREALINK: u32 = 0;
/// `game_graveyard_zone.link_kind` 1: `ghost_loc` names a map id.
/// upstream: classic/src/game/Globals/GraveyardManager.h `GRAVEYARD_MAPLINK`
pub const GRAVEYARD_MAPLINK: u32 = 1;

/// One `game_graveyard_zone` row joined to the `world_safe_locs` position it points at, already
/// narrowed to the death map and to the links the player's team may use.
///
/// upstream: classic/src/game/Globals/GraveyardManager.h `GraveYardData` (the `m_graveyardMap`
/// multimap value, keyed by `GraveyardLinkKey(ghost_loc, link_kind)`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraveyardLink {
    /// The linked location: an area id when `link_kind` is [`GRAVEYARD_AREALINK`], a map id when it
    /// is [`GRAVEYARD_MAPLINK`].
    pub ghost_loc: u32,
    /// [`GRAVEYARD_AREALINK`] or [`GRAVEYARD_MAPLINK`].
    pub link_kind: u32,
    /// `world_safe_locs.x` of the graveyard.
    pub x: f32,
    /// `world_safe_locs.y` of the graveyard.
    pub y: f32,
    /// `world_safe_locs.z` of the graveyard.
    pub z: f32,
}

/// The squared 3D distance from a death position to a graveyard — upstream's same-map ranking
/// metric (the cross-map arms use 2D against the instance entrance instead).
///
/// upstream: classic/src/game/Globals/GraveyardManager.cpp
/// `GraveyardManager::GetClosestGraveyardHelper`'s `dist2` for `mapId == entry->map_id`.
fn link_distance_sq(link: &GraveyardLink, x: f32, y: f32, z: f32) -> f32 {
    (link.x - x) * (link.x - x) + (link.y - y) * (link.y - y) + (link.z - z) * (link.z - z)
}

/// Picks the graveyard a ghost released at (`x`, `y`, `z`) on `map` relocates to, among the
/// same-map `links` its team may use.
///
/// Three *disjoint* candidate sets are searched in decreasing priority — the links of the death
/// `area`, then of the death `zone`, then of the death `map` — and the first non-empty set decides
/// the answer outright: its nearest member wins. A graveyard that is geometrically closer but
/// linked to some other area is never a candidate. `None` means all three sets were empty; upstream
/// logs ``Table `game_graveyard_zone` incomplete`` and falls back to the default team safe-loc,
/// which the caller applies.
///
/// upstream: classic/src/game/Globals/GraveyardManager.cpp
/// `GraveyardManager::GetClosestGraveYard`
#[must_use]
pub fn closest_linked_graveyard(
    links: &[GraveyardLink],
    area: u32,
    zone: u32,
    map: u32,
    x: f32,
    y: f32,
    z: f32,
) -> Option<(f32, f32, f32)> {
    // Upstream guards the area and the zone tier with `!= 0` (an unresolved terrain lookup skips
    // them); the map tier is unguarded, because map 0 is Eastern Kingdoms.
    let tiers = [
        (area != 0).then_some((area, GRAVEYARD_AREALINK)),
        (zone != 0).then_some((zone, GRAVEYARD_AREALINK)),
        Some((map, GRAVEYARD_MAPLINK)),
    ];
    for (loc, kind) in tiers.into_iter().flatten() {
        // `min_by` keeps the first of equally-distant links, matching upstream's strict
        // `dist2 < distNear` walk over the multimap in insertion (table) order.
        let nearest = links
            .iter()
            .filter(|link| link.link_kind == kind && link.ghost_loc == loc)
            .min_by(|a, b| link_distance_sq(a, x, y, z).total_cmp(&link_distance_sq(b, x, y, z)));
        if let Some(link) = nearest {
            return Some((link.x, link.y, link.z));
        }
    }
    None
}

/// The graveyard on `map` a ghost that died at (`x`, `y`, `z`) in `area` (of `zone`) relocates to.
///
/// Only graveyards *linked* to that area, zone or map are candidates, in that order of priority —
/// see [`closest_linked_graveyard`], which owns the selection; this reads the team-eligible link
/// rows for the death map and hands them over. `None` when nothing is linked (the caller then
/// applies the default team safe-loc, as upstream does).
///
/// `restricted` names a graveyard the caller may not currently use (the Eastern Plaguelands link
/// when the player's team does not hold Crownguard); it is excluded from the search. upstream: the
/// runtime `SetGraveYardLinkTeam` override.
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
///
/// upstream: classic/src/game/Globals/GraveyardManager.cpp
/// `GraveyardManager::GetClosestGraveYard`
#[expect(
    clippy::too_many_arguments,
    reason = "upstream's (x, y, z, mapId, team) plus the area/zone tier keys and the EP override"
)]
pub async fn nearest_graveyard(
    pool: &PgPool,
    map: u32,
    area: u32,
    zone: u32,
    x: f32,
    y: f32,
    z: f32,
    alliance: bool,
    restricted: Option<u32>,
) -> Result<Option<(f32, f32, f32)>, LoadError> {
    let map_id = i32::try_from(map).map_err(|source| LoadError::OutOfRange {
        field: "map",
        value: i64::from(map),
        source,
    })?;
    // Faction column in the link table: 0 = any, 469 = alliance, 67 = horde. upstream's skip
    // predicate `data.team != TEAM_BOTH_ALLOWED && data.team != team`.
    let faction: i32 = if alliance { 469 } else { 67 };
    // -1 never matches a real id, so "no restriction" excludes nothing.
    let excluded = restricted
        .and_then(|id| i32::try_from(id).ok())
        .unwrap_or(-1);
    // Every link on the death map this team may use. `ORDER BY g.id` fixes the tie order the way
    // upstream's `std::multimap` does (equivalent keys keep insertion order, i.e. table order).
    let rows = sqlx::query!(
        r#"SELECT g.ghost_loc AS "ghost_loc!", g.link_kind AS "link_kind!",
                  l.x AS "x!", l.y AS "y!", l.z AS "z!"
           FROM vanilla.world_safe_locs l
           JOIN vanilla.game_graveyard_zone g ON g.id = l.id
           WHERE l.map = $1 AND (g.faction = 0 OR g.faction = $2) AND g.id <> $3
           ORDER BY g.id"#,
        i64::from(map_id),
        faction,
        excluded,
    )
    .fetch_all(pool)
    .await?;
    let links: Vec<GraveyardLink> = rows
        .into_iter()
        // A `link_kind` outside {0, 1} is a bad row: upstream skips it at load time with
        // "has record with invalid `link_kind` state, skipped". upstream: World::LoadGraveyardZones.
        .filter_map(|row| {
            let link_kind = u32::try_from(row.link_kind).ok()?;
            if link_kind != GRAVEYARD_AREALINK && link_kind != GRAVEYARD_MAPLINK {
                return None;
            }
            Some(GraveyardLink {
                ghost_loc: u32::try_from(row.ghost_loc).ok()?,
                link_kind,
                x: row.x,
                y: row.y,
                z: row.z,
            })
        })
        .collect();
    Ok(closest_linked_graveyard(&links, area, zone, map, x, y, z))
}

/// Picks the graveyard a ghost released inside a dungeon on `map` goes to, among team-eligible
/// `links` that live on *other* maps — each paired with the map its safe-loc is on.
///
/// The tiers are [`closest_linked_graveyard`]'s (area, then zone, then map; the first tier with a
/// candidate decides), but a cross-map link is ranked by its 2D distance to the instance's ghost
/// `entrance` — `(map, x, y)` from `instance_template` — not to the death position: Scholomance's
/// two Western Plaguelands links go to Caer Darrow, beside the entrance, and never to Chillwind
/// Camp. A link on another map than the entrance's, or any link when the template has no entrance
/// (`0, 0`), is a "far" candidate taken only when no entrance-map link exists, and the last one
/// listed wins, as upstream's overwrite does. The same-map ("near") arm is the caller's on-map
/// search, which already came back empty when this runs.
///
/// upstream: classic/src/game/Globals/GraveyardManager.cpp
/// `GraveyardManager::GetClosestGraveyardHelper` (the `mapId != entry->map_id` arm, :67-98)
#[must_use]
pub fn closest_entrance_graveyard(
    links: &[(GraveyardLink, u32)],
    area: u32,
    zone: u32,
    map: u32,
    entrance: Option<(u32, f32, f32)>,
) -> Option<(f32, f32, f32, u32)> {
    // upstream: `ghost_entrance_x == 0 && ghost_entrance_y == 0` — no coordinates to rank by.
    let entrance = entrance.filter(|&(_, x, y)| x.abs() > f32::EPSILON || y.abs() > f32::EPSILON);
    let tiers = [
        (area != 0).then_some((area, GRAVEYARD_AREALINK)),
        (zone != 0).then_some((zone, GRAVEYARD_AREALINK)),
        Some((map, GRAVEYARD_MAPLINK)),
    ];
    for (loc, kind) in tiers.into_iter().flatten() {
        let mut nearest_entrance: Option<(f32, (f32, f32, f32, u32))> = None;
        let mut far = None;
        for (link, link_map) in links.iter().filter(|(link, link_map)| {
            link.link_kind == kind && link.ghost_loc == loc && *link_map != map
        }) {
            let found = (link.x, link.y, link.z, *link_map);
            match entrance {
                Some((entrance_map, ex, ey)) if entrance_map == *link_map => {
                    let dist2 = (link.x - ex) * (link.x - ex) + (link.y - ey) * (link.y - ey);
                    // Strictly nearer replaces, so the first of equally distant links stays.
                    if nearest_entrance.is_none_or(|(best, _)| dist2 < best) {
                        nearest_entrance = Some((dist2, found));
                    }
                }
                _ => far = Some(found),
            }
        }
        if let Some(found) = nearest_entrance.map(|(_, found)| found).or(far) {
            return Some(found);
        }
    }
    None
}

/// Every team-eligible graveyard link keyed on a dungeon's death `area`, its `zone` or its `map`,
/// wherever the safe-loc lives, paired with that safe-loc's map, in table order — the candidate
/// list [`closest_entrance_graveyard`] ranks. A dungeon's graveyards sit on the parent continent,
/// so [`nearest_graveyard`]'s on-map query finds none of them.
///
/// # Errors
///
/// Returns [`LoadError`] if the query fails.
///
/// upstream: classic/src/game/Globals/GraveyardManager.cpp `GraveyardManager::GetClosestGraveYard`
/// (the three `equal_range` lookups, team-filtered by `GetClosestGraveyardHelper`)
pub async fn instance_graveyard_links(
    pool: &PgPool,
    area: u32,
    zone: u32,
    map: u32,
    alliance: bool,
) -> Result<Vec<(GraveyardLink, u32)>, LoadError> {
    let faction: i32 = if alliance { 469 } else { 67 };
    // `ghost_loc` is an INTEGER column; an id past `i32::MAX` names nothing, and -1 matches no row.
    let key = |id: u32| i32::try_from(id).unwrap_or(-1);
    let (area, zone, map) = (key(area), key(zone), key(map));
    let rows = sqlx::query!(
        r#"SELECT g.ghost_loc AS "ghost_loc!", g.link_kind AS "link_kind!",
                  l.x AS "x!", l.y AS "y!", l.z AS "z!", l.map AS "map!"
           FROM vanilla.world_safe_locs l
           JOIN vanilla.game_graveyard_zone g ON g.id = l.id
           WHERE ((g.link_kind = 0 AND g.ghost_loc IN ($1, $2))
                  OR (g.link_kind = 1 AND g.ghost_loc = $3))
             AND (g.faction = 0 OR g.faction = $4)
           ORDER BY g.id"#,
        area,
        zone,
        map,
        faction,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            Some((
                GraveyardLink {
                    ghost_loc: u32::try_from(row.ghost_loc).ok()?,
                    link_kind: u32::try_from(row.link_kind).ok()?,
                    x: row.x,
                    y: row.y,
                    z: row.z,
                },
                u32::try_from(row.map).ok()?,
            ))
        })
        .collect())
}

/// The default team graveyard (Alliance safe-loc 4 = Northshire, Horde 10 = Razor Hill), the
/// last-resort relocation so a ghost is never left on its corpse when no zone link resolves.
///
/// # Errors
///
/// Returns [`LoadError`] if the query fails.
///
/// upstream: `GraveyardManager::GetClosestGraveYard`'s final default (safe-loc 4 / 10).
pub async fn default_graveyard(
    pool: &PgPool,
    alliance: bool,
) -> Result<Option<(f32, f32, f32, u32)>, LoadError> {
    let id: i64 = if alliance { 4 } else { 10 };
    let row = sqlx::query!(
        r#"SELECT x AS "x!", y AS "y!", z AS "z!", map AS "map!"
           FROM vanilla.world_safe_locs WHERE id = $1"#,
        id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| (row.x, row.y, row.z, u32::try_from(row.map).unwrap_or(0))))
}

/// The nearest of a specific set of `world_safe_locs` graveyards to `(x, y)` on `map`. A
/// battleground resurrects a dying player at the closest graveyard their team currently controls — a
/// dynamic set (their base plus their captured nodes), not the static faction link the generic
/// [`nearest_graveyard`] resolves. Returns `None` when the set is empty or none exist on the map.
///
/// # Errors
/// Returns [`LoadError`] if the read fails.
pub async fn nearest_among_graveyards(
    pool: &PgPool,
    map: u32,
    ids: &[u32],
    x: f32,
    y: f32,
) -> Result<Option<(f32, f32, f32)>, LoadError> {
    let id_list: Vec<i64> = ids.iter().map(|&id| i64::from(id)).collect();
    if id_list.is_empty() {
        return Ok(None);
    }
    let map_id = i32::try_from(map).unwrap_or(0);
    let row = sqlx::query!(
        r#"SELECT l.x AS "x!", l.y AS "y!", l.z AS "z!"
           FROM vanilla.world_safe_locs l
           WHERE l.map = $1 AND l.id = ANY($2)
           ORDER BY (l.x - $3) * (l.x - $3) + (l.y - $4) * (l.y - $4)
           LIMIT 1"#,
        i64::from(map_id),
        &id_list,
        x,
        y,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| (row.x, row.y, row.z)))
}

/// The nearest linked graveyard to `(x, y)` on `map`, as `(world_safe_locs id, x, y, z, faction)`,
/// for `.neargrave`. Ignores faction preference (reports whatever is closest).
///
/// # Errors
/// Returns [`LoadError`] if the query fails.
pub async fn closest_graveyard_link(
    pool: &PgPool,
    map: u32,
    x: f32,
    y: f32,
) -> Result<Option<(u32, f32, f32, f32, u32)>, LoadError> {
    let row = sqlx::query!(
        r#"SELECT l.id AS "id!", l.x AS "x!", l.y AS "y!", l.z AS "z!", g.faction AS "faction!"
           FROM vanilla.world_safe_locs l
           JOIN vanilla.game_graveyard_zone g ON g.id = l.id
           WHERE l.map = $1
           ORDER BY (l.x - $2) * (l.x - $2) + (l.y - $3) * (l.y - $3)
           LIMIT 1"#,
        i64::from(map),
        x,
        y,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|row| {
        (
            u32::try_from(row.id).unwrap_or(0),
            row.x,
            row.y,
            row.z,
            u32::try_from(row.faction).unwrap_or(0),
        )
    }))
}

/// Links graveyard `loc_id` (a `world_safe_locs` id) to `zone` for `faction` (`0` any / `469`
/// alliance / `67` horde), for `.linkgrave`. Returns `false` if the `world_safe_locs` id is unknown
/// or the link already exists.
///
/// # Errors
/// Returns [`LoadError`] if a query fails.
pub async fn add_graveyard_link(
    pool: &PgPool,
    loc_id: u32,
    zone: u32,
    faction: u32,
) -> Result<bool, LoadError> {
    // `world_safe_locs.id` is a bigint; `game_graveyard_zone.id` is an int.
    let loc = i64::from(loc_id);
    let link_id = i32::try_from(loc_id).unwrap_or(-1);
    let zone_id = i32::try_from(zone).unwrap_or(0);
    let faction = i32::try_from(faction).unwrap_or(0);
    let exists = sqlx::query!(
        r#"SELECT EXISTS(SELECT 1 FROM vanilla.world_safe_locs WHERE id = $1) AS "found!""#,
        loc,
    )
    .fetch_one(pool)
    .await?
    .found;
    if !exists {
        return Ok(false);
    }
    let inserted = sqlx::query!(
        "INSERT INTO vanilla.game_graveyard_zone (id, ghost_loc, faction) \
         VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        link_id,
        zone_id,
        faction,
    )
    .execute(pool)
    .await?
    .rows_affected();
    Ok(inserted > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The four Teldrassil links that survive the alliance faction filter on map 1, as
    /// `vanilla.game_graveyard_zone` joined to `vanilla.world_safe_locs` holds them (verified
    /// against the live content DB): Darnassus 90, Dolanaar 91, Aldrassil 93, Rut'theran 129, each
    /// linked to zone 141 and to a handful of Teldrassil sub-areas.
    fn teldrassil_links() -> Vec<GraveyardLink> {
        let darnassus = (10054.3, 2117.12, 1329.63);
        let dolanaar = (9701.25, 945.62, 1291.35);
        let aldrassil = (10384.8, 811.531, 1317.54);
        let ruttheran = (8706.0, 965.0, 13.27);
        [
            (141, darnassus),
            (141, dolanaar),
            (141, aldrassil),
            (141, ruttheran),
            (186, dolanaar),
            (188, aldrassil),
            (266, darnassus),
            (736, dolanaar),
            (702, ruttheran),
        ]
        .into_iter()
        .map(|(ghost_loc, (x, y, z))| GraveyardLink {
            ghost_loc,
            link_kind: GRAVEYARD_AREALINK,
            x,
            y,
            z,
        })
        .collect()
    }

    /// Upstream searches `equal_range(GraveyardLinkKey(areaId, GRAVEYARD_AREALINK))` first, and the
    /// first non-empty tier decides: a death in Wellspring Lake (area 266, linked to Darnassus)
    /// goes to Darnassus even though Aldrassil — a member of the parent zone's own link set — is
    /// barely a third of the distance away.
    #[test]
    fn the_area_tier_wins_outright_over_a_much_closer_zone_link() {
        // Arrange
        let links = teldrassil_links();

        // Act
        let picked = closest_linked_graveyard(&links, 266, 141, 1, 10316.4, 1200.6, 1458.1);

        // Assert: Darnassus, not the nearer Aldrassil.
        assert_eq!(picked, Some((10054.3, 2117.12, 1329.63)));
    }

    /// Falling back to the zone tier ranks that tier by distance, as `GetClosestGraveyardHelper`
    /// does: an unlinked sub-area (0 stands in for "terrain gave no area") lands on the nearest of
    /// zone 141's four links.
    #[test]
    fn the_zone_tier_ranks_its_own_links_by_distance() {
        // Arrange
        let links = teldrassil_links();

        // Act: same position, but no area id resolved.
        let picked = closest_linked_graveyard(&links, 0, 141, 1, 10316.4, 1200.6, 1458.1);

        // Assert: Aldrassil is the nearest member of zone 141's set.
        assert_eq!(picked, Some((10384.8, 811.531, 1317.54)));
    }

    /// A graveyard that is linked to *some* area but not to this death's area, zone or map is not a
    /// candidate at all — upstream never widens the search to "everything on the map".
    #[test]
    fn an_unlinked_death_zone_selects_nothing() {
        // Arrange: Teldrassil's links, but the player died in Lordamere Lake (area 170, its own
        // zone, no `game_graveyard_zone` row) — a different map in truth, and unlinked either way.
        let links = teldrassil_links();

        // Act
        let picked = closest_linked_graveyard(&links, 170, 170, 1, 10316.4, 1200.6, 1458.1);

        // Assert
        assert_eq!(
            picked, None,
            "the caller falls back to the default safe-loc"
        );
    }

    /// The map tier is keyed by `link_kind` 1, so an area link whose `ghost_loc` happens to equal
    /// the map id must not satisfy it (and vice versa). upstream keys the multimap on
    /// `locationId | (linkKind << 31)`, which keeps the two id spaces apart.
    #[test]
    fn the_map_tier_matches_only_map_links() {
        // Arrange: one area link with ghost_loc 1 and one genuine map link for map 1.
        let area_link = GraveyardLink {
            ghost_loc: 1,
            link_kind: GRAVEYARD_AREALINK,
            x: 0.0,
            y: 0.0,
            z: 0.0,
        };
        let map_link = GraveyardLink {
            ghost_loc: 1,
            link_kind: GRAVEYARD_MAPLINK,
            x: 100.0,
            y: 0.0,
            z: 0.0,
        };

        // Act: the death area/zone (141) has no link, so only the map tier can answer.
        let picked = closest_linked_graveyard(&[area_link, map_link], 141, 141, 1, 0.0, 0.0, 0.0);

        // Assert: the map link, not the same-numbered area link that sits at the death position.
        assert_eq!(picked, Some((100.0, 0.0, 0.0)));
    }

    /// The same-map ranking is 3D: two links at the same x/y are separated by z alone.
    /// upstream: `GetClosestGraveyardHelper`'s `+ (entry->z - z) * (entry->z - z)`.
    #[test]
    fn same_map_ranking_includes_the_z_term() {
        // Arrange: same x/y, different heights — the ground-level one is nearer.
        let low = GraveyardLink {
            ghost_loc: 141,
            link_kind: GRAVEYARD_AREALINK,
            x: 0.0,
            y: 0.0,
            z: 10.0,
        };
        let high = GraveyardLink {
            ghost_loc: 141,
            link_kind: GRAVEYARD_AREALINK,
            x: 0.0,
            y: 0.0,
            z: 900.0,
        };

        // Act
        let picked = closest_linked_graveyard(&[high, low], 141, 141, 1, 0.0, 0.0, 0.0);

        // Assert
        assert_eq!(picked, Some((0.0, 0.0, 10.0)));
    }

    async fn content_pool() -> Result<PgPool, anyhow::Error> {
        Ok(db::DbConfig {
            url: "postgres://mangos:mangos@127.0.0.1:5432/mangos".to_owned(),
            search_path: "vanilla".to_owned(),
            ..db::DbConfig::default()
        }
        .connect()
        .await?)
    }

    /// The `world_safe_locs` position of a graveyard, as `nearest_graveyard` returns it.
    async fn safe_loc(pool: &PgPool, id: i64) -> Result<(f32, f32, f32), anyhow::Error> {
        let row = sqlx::query!(
            r#"SELECT x AS "x!", y AS "y!", z AS "z!" FROM vanilla.world_safe_locs WHERE id = $1"#,
            id,
        )
        .fetch_one(pool)
        .await?;
        Ok((row.x, row.y, row.z))
    }

    /// Gnarlpine Hold (`AreaTable.dbc` area 261, parent zone 141 Teldrassil) links to safe-loc 91
    /// (Teldrassil, Dolanaar). The position is a live one: the extracted map-1 area grid resolves
    /// (9040, 1710) to area 261, ground at z 1202.4. Upstream's first tier is
    /// `equal_range(GraveyardLinkKey(areaId, GRAVEYARD_AREALINK))`, so the area link wins outright —
    /// ranking zone 141's own four links by distance instead lands on Rut'theran Village (129),
    /// half a Teldrassil away and a kilometre below.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn a_sub_area_link_beats_a_closer_graveyard_in_the_same_zone() -> Result<(), anyhow::Error>
    {
        let pool = content_pool().await?;
        let dolanaar = safe_loc(&pool, 91).await?;

        let found = nearest_graveyard(&pool, 1, 261, 141, 9040.0, 1710.0, 1202.4, true, None)
            .await
            .map_err(anyhow::Error::from)?;

        assert_eq!(found, Some(dolanaar));
        Ok(())
    }

    /// Ban'ethil Hollow (area 736, parent zone 141) links to safe-loc 91 (Teldrassil, Dolanaar);
    /// the area grid resolves `AreaPOI.dbc` POI 911's position (9864.2, 1557.4) to area 736, ground
    /// at z 1328.3. Darnassus (safe-loc 90) is the nearest member of zone 141's link set from
    /// there, so the zone-ranked answer and the area-linked answer differ.
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn a_sub_area_link_beats_the_nearest_member_of_the_parent_zone_set()
    -> Result<(), anyhow::Error> {
        let pool = content_pool().await?;
        let dolanaar = safe_loc(&pool, 91).await?;

        let found = nearest_graveyard(&pool, 1, 736, 141, 9864.2, 1557.4, 1328.3, true, None)
            .await
            .map_err(anyhow::Error::from)?;

        assert_eq!(found, Some(dolanaar));
        Ok(())
    }

    /// Hyjal (area 616, its own zone — the area grid resolves (4200, -3080) to it) has no
    /// `game_graveyard_zone` row, and there are no `link_kind` 1 rows for map 1 either, so all
    /// three upstream tiers miss. `GetClosestGraveYard` then logs ``Table `game_graveyard_zone`
    /// incomplete`` and returns the default team safe-loc; it does NOT widen the search to the
    /// nearest unlinked graveyard on the map (which would be Felwood's Morlos'Aran, safe-loc 449).
    #[tokio::test]
    #[ignore = "requires a running Postgres with imported content (docker-compose)"]
    async fn an_unlinked_zone_selects_no_graveyard_on_the_map() -> Result<(), anyhow::Error> {
        let pool = content_pool().await?;

        let found = nearest_graveyard(&pool, 1, 616, 616, 4200.0, -3080.0, 1213.5, true, None)
            .await
            .map_err(anyhow::Error::from)?;

        assert_eq!(found, None, "no area, zone or map link covers Hyjal");
        Ok(())
    }

    /// Scholomance (map 289, area 2057) has two neutral links, both on Eastern Kingdoms (map 0):
    /// safe-loc 629 at Chillwind Camp and 869 at Caer Darrow, as the live content DB holds them.
    /// Upstream ranks a dungeon's cross-map links by their 2D distance to the instance's ghost
    /// entrance (1274.8, -2552.6) and picks Caer Darrow, ~146 yd away — not the row that happens
    /// to come first, ~1100 yd off at the Western Plaguelands camp.
    ///
    /// upstream: classic/src/game/Globals/GraveyardManager.cpp
    /// `GraveyardManager::GetClosestGraveyardHelper` (:67-98)
    #[test]
    fn a_dungeon_ghost_goes_to_the_link_nearest_the_instance_entrance() {
        let link = |x, y, z| {
            (
                GraveyardLink {
                    ghost_loc: 2057,
                    link_kind: GRAVEYARD_AREALINK,
                    x,
                    y,
                    z,
                },
                0,
            )
        };
        let chillwind = link(908.323, -1520.29, 61.7);
        let caer_darrow = link(1236.89, -2411.99, 60.6);
        let links = [chillwind, caer_darrow];

        let picked =
            closest_entrance_graveyard(&links, 2057, 2057, 289, Some((0, 1274.8, -2552.6)));

        assert_eq!(picked, Some((1236.89, -2411.99, 60.6, 0)), "Caer Darrow");

        // With no entrance coordinates there is nothing to rank by: upstream's `entryFar`, which
        // every later link overwrites.
        let far = closest_entrance_graveyard(&links, 2057, 2057, 289, Some((0, 0.0, 0.0)));
        assert_eq!(
            far,
            Some((1236.89, -2411.99, 60.6, 0)),
            "the last one listed"
        );
        let reversed = [caer_darrow, chillwind];
        let far = closest_entrance_graveyard(&reversed, 2057, 2057, 289, None);
        assert_eq!(
            far,
            Some((908.323, -1520.29, 61.7, 0)),
            "the last one listed"
        );
    }
}
