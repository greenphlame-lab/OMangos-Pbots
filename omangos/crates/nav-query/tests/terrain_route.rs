//! The reference `PathFinder`'s route over generated TERRAIN tiles: the terrain build marks 50-60°
//! slopes `NAV_AREA_GROUND_STEEP`, and the filtered query locates each end within the search boxes,
//! honours the mover's filter, and gives a partial route toward a goal out of reach — over one ADT
//! and across an ADT seam. Synthetic geometry, so it runs by default.
#![expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "the tests build known-shape synthetic terrain and assert over their own probes"
)]

use glam::Vec3;
use nav_build::{TileBuildConfig, generate_navmesh};
use nav_geom::{CollisionTile, NavLiquid, TriTag};
use nav_query::{NavMesh, PathFilter, TileSet};

/// Tile (32, 32) has its high corner at the world origin: server x, y in (-533.33, 0].
const ADT: (i32, i32) = (32, 32);

/// Two triangles of the rectangle `x0..x1` × `y0..y1`, its corners at the heights `z(x, y)`,
/// wound counter-clockwise seen from above (facing up).
fn quad(tile: &mut CollisionTile, x0: f32, y0: f32, x1: f32, y1: f32, z: impl Fn(f32, f32) -> f32) {
    let v = |x: f32, y: f32| Vec3::new(x, y, z(x, y));
    tile.push_triangle(v(x0, y0), v(x1, y0), v(x1, y1), TriTag::TERRAIN);
    tile.push_triangle(v(x0, y0), v(x1, y1), v(x0, y1), TriTag::TERRAIN);
}

/// A flat floor over the rectangle at height `z`, in 4-yard quads.
fn floor(tile: &mut CollisionTile, x0: f32, y0: f32, x1: f32, y1: f32, z: f32) {
    let (nx, ny) = (
        ((x1 - x0) / 4.0).ceil() as i32,
        ((y1 - y0) / 4.0).ceil() as i32,
    );
    for i in 0..nx {
        for j in 0..ny {
            let (ax, ay) = (x0 + i as f32 * 4.0, y0 + j as f32 * 4.0);
            quad(
                tile,
                ax,
                ay,
                (ax + 4.0).min(x1),
                (ay + 4.0).min(y1),
                |_, _| z,
            );
        }
    }
}

/// The four sides and top of a block standing on the floor: a platform with no way up.
fn block(tile: &mut CollisionTile, x0: f32, y0: f32, x1: f32, y1: f32, h: f32) {
    let v = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
    let mut side = |a: Vec3, b: Vec3| {
        let (c, d) = (Vec3::new(b.x, b.y, h), Vec3::new(a.x, a.y, h));
        tile.push_triangle(a, b, c, TriTag::TERRAIN);
        tile.push_triangle(a, c, d, TriTag::TERRAIN);
    };
    side(v(x0, y0, 0.0), v(x1, y0, 0.0));
    side(v(x1, y0, 0.0), v(x1, y1, 0.0));
    side(v(x1, y1, 0.0), v(x0, y1, 0.0));
    side(v(x0, y1, 0.0), v(x0, y0, 0.0));
    floor(tile, x0, y0, x1, y1, h);
}

/// The rise of the 55° ramp, over its 4-yard run.
fn ramp_rise() -> f32 {
    4.0 * 55.0_f32.to_radians().tan()
}

/// A lower floor (x -60..-30), a 55° ramp up the x axis (x -30..-26) and an upper floor beyond it
/// (x -26..-6): the ramp is the only way between the floors.
fn ramped_floors() -> CollisionTile {
    let rise = ramp_rise();
    let mut tile = CollisionTile::empty(ADT);
    floor(&mut tile, -60.0, -30.0, -30.0, -10.0, 0.0);
    for j in 0..5 {
        let (y0, y1) = (-30.0 + j as f32 * 4.0, -26.0 + j as f32 * 4.0);
        quad(&mut tile, -30.0, y0, -26.0, y1, |x, _| {
            (x + 30.0) / 4.0 * rise
        });
    }
    floor(&mut tile, -26.0, -30.0, -6.0, -10.0, rise);
    tile
}

/// One ADT's navmesh over `tile`, as the tile set the facade queries.
fn mesh(tile: &CollisionTile) -> NavMesh {
    NavMesh::from_tile(
        generate_navmesh(tile, &TileBuildConfig::default()).expect("walkable terrain"),
        ADT,
    )
}

/// A 55° slope is walkable terrain, marked steep: upstream walks up to 60° and marks 50° to 60°
/// `NAV_AREA_GROUND_STEEP`.
///
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `getDefaultConfig` (`walkableSlopeAngle` 60),
/// `buildCommonTile` (`rcModAlmostUnwalkableTriangles(m_rcContext, 50.0f, ...)`)
#[test]
fn a_55_degree_terrain_slope_is_walkable_and_steep() {
    let mesh = mesh(&ramped_floors());
    let areas: Vec<u8> = mesh.debug_surface().iter().map(|tri| tri.area).collect();
    assert!(
        areas.contains(&nav_build::NAV_AREA_GROUND_STEEP),
        "the ramp is walkable and steep: {areas:?}"
    );
    assert!(
        areas.contains(&nav_build::NAV_AREA_GROUND),
        "the floors are ordinary ground"
    );
}

/// A creature climbs the steep ramp to the upper floor; a playerbot's route stops at its foot.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::createFilter`
/// (`excludeFlags |= (NAV_MAGMA_SLIME | NAV_GROUND_STEEP)` for a bot)
#[test]
fn a_playerbot_keeps_off_a_steep_terrain_ramp_a_creature_climbs() {
    let mesh = mesh(&ramped_floors());
    let set = TileSet::new(vec![(&mesh, ADT, mesh.agent_climb())]);
    let rise = ramp_rise();
    let (start, goal) = ((-50.0, -20.0, 0.0), (-12.0, -20.0, rise));
    let creature = set
        .find_path_filtered(start, goal, PathFilter::creature(true, true))
        .expect("a creature route");
    let last = *creature.last().expect("points");
    assert!(
        (last.0 - goal.0).abs() < 0.5 && (last.2 - rise).abs() < 0.8,
        "the creature reaches the upper floor: {creature:?}"
    );
    let bot = set
        .find_path_filtered(start, goal, PathFilter::PLAYERBOT)
        .expect("a partial bot route");
    let last = *bot.last().expect("points");
    assert!(
        last.0 < -28.0 && last.2 < 2.0,
        "the bot stops at the foot of the ramp: {bot:?}"
    );
}

/// A goal on a platform with no way up gives `findPath`'s partial route: across the floor to the
/// platform's foot. The platform's top is 24 yards on a side, wider than the generator's minimum
/// region (60² cells, 16 yards on a side), so it keeps its polygons. The old point-in-polygon query gave no route at all, so the mover walked the
/// straight line or held.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
/// (`PATHFIND_INCOMPLETE`); upstream(dep): Detour `dtNavMeshQuery::findPath` (`DT_PARTIAL_RESULT`)
#[test]
fn an_unreachable_terrain_goal_gives_a_partial_route() {
    let mut tile = CollisionTile::empty(ADT);
    floor(&mut tile, -80.0, -40.0, -6.0, -6.0, 0.0);
    block(&mut tile, -34.0, -34.0, -10.0, -10.0, 3.0);
    let mesh = mesh(&tile);
    let set = TileSet::new(vec![(&mesh, ADT, mesh.agent_climb())]);
    let (start, goal) = ((-70.0, -22.0, 0.0), (-12.0, -22.0, 3.0));
    assert!(
        mesh.height_at(goal.0, goal.1, goal.2)
            .is_some_and(|h| (h - 3.0).abs() < 0.8),
        "the platform top is walkable"
    );
    assert_eq!(
        set.find_path_smooth(start, goal),
        None,
        "the complete-only query has no route to it"
    );
    let path = set
        .find_path_filtered(start, goal, PathFilter::PLAYER)
        .expect("a partial route");
    let last = *path.last().expect("points");
    assert!(last.2.abs() < 0.8, "it ends on the floor: {path:?}");
    let (dx, dy) = (
        (-34.0 - last.0).max(last.0 + 10.0).max(0.0),
        (-34.0 - last.1).max(last.1 + 10.0).max(0.0),
    );
    assert!(dx.hypot(dy) < 2.0, "at the foot of the platform: {path:?}");
}

/// An end off the walkable surface, within the 5-yard box of it, is located on the nearest polygon:
/// the route starts where the mover stands and still reaches the goal.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::getPolyByLocation`
/// (`NearPolySearchBound`)
#[test]
fn an_end_beside_the_terrain_mesh_is_located_within_the_search_box() {
    let mut tile = CollisionTile::empty(ADT);
    floor(&mut tile, -80.0, -40.0, -10.0, -10.0, 0.0);
    let mesh = mesh(&tile);
    let set = TileSet::new(vec![(&mesh, ADT, mesh.agent_climb())]);
    // Two yards past the floor's edge.
    let (start, goal) = ((-8.0, -25.0, 0.0), (-60.0, -25.0, 0.0));
    assert!(mesh.height_at(start.0, start.1, start.2).is_none());
    assert_eq!(set.find_path_smooth(start, goal), None);
    let path = set
        .find_path_filtered(start, goal, PathFilter::PLAYER)
        .expect("the start is located on the floor");
    assert_eq!(path.first(), Some(&start));
    let last = *path.last().expect("points");
    assert!((last.0 - goal.0).abs() < 0.1 && (last.1 - goal.1).abs() < 0.1);
}

/// The partial route works across an ADT seam: a goal on a platform in the next ADT ends at the
/// platform's foot there.
#[test]
fn a_partial_terrain_route_crosses_an_adt_seam() {
    const EAST: (i32, i32) = (33, 32);
    // The seam between ADT (32, 32) and (33, 32) is the line x = -533.33.
    let seam = -533.333_3;
    let mut west = CollisionTile::empty(ADT);
    let mut east = CollisionTile::empty(EAST);
    for tile in [&mut west, &mut east] {
        floor(tile, seam - 60.0, -40.0, seam + 40.0, -6.0, 0.0);
        block(tile, seam - 44.0, -34.0, seam - 20.0, -10.0, 3.0);
    }
    let west_mesh = NavMesh::from_tile(
        generate_navmesh(&west, &TileBuildConfig::default()).expect("west"),
        ADT,
    );
    let east_mesh = NavMesh::from_tile(
        generate_navmesh(&east, &TileBuildConfig::default()).expect("east"),
        EAST,
    );
    let set = TileSet::new(vec![
        (&west_mesh, ADT, west_mesh.agent_climb()),
        (&east_mesh, EAST, east_mesh.agent_climb()),
    ]);
    let (start, goal) = ((seam + 30.0, -22.0, 0.0), (seam - 22.0, -22.0, 3.0));
    let path = set
        .find_path_filtered(start, goal, PathFilter::PLAYER)
        .expect("a partial route across the seam");
    let last = *path.last().expect("points");
    assert!(last.2.abs() < 0.8, "it ends on the floor: {path:?}");
    let (dx, dy) = (
        (seam - 44.0 - last.0).max(last.0 - (seam - 20.0)).max(0.0),
        (-34.0 - last.1).max(last.1 + 10.0).max(0.0),
    );
    assert!(
        last.0 < seam && dx.hypot(dy) < 2.0,
        "at the platform's foot, past the seam: {path:?}"
    );
}

/// A lake: dry ground at z 0 around a 60-yard basin sunk to z -6 under a water surface at z 0.
fn lake() -> CollisionTile {
    let mut tile = CollisionTile::empty(ADT);
    floor(&mut tile, -120.0, -120.0, -90.0, -10.0, 0.0);
    floor(&mut tile, -30.0, -120.0, -10.0, -10.0, 0.0);
    floor(&mut tile, -90.0, -120.0, -30.0, -90.0, 0.0);
    floor(&mut tile, -90.0, -30.0, -30.0, -10.0, 0.0);
    floor(&mut tile, -90.0, -90.0, -30.0, -30.0, -6.0);
    let v = |x: f32, y: f32| Vec3::new(x, y, 0.0);
    let (x0, y0, x1, y1) = (-90.0, -90.0, -30.0, -30.0);
    tile.push_liquid_triangle(v(x0, y0), v(x1, y0), v(x1, y1), NavLiquid::Water);
    tile.push_liquid_triangle(v(x0, y0), v(x1, y1), v(x0, y1), NavLiquid::Water);
    tile
}

/// The water surface is navmesh a swim-only creature's filter (`NAV_WATER | NAV_MAGMA_SLIME`)
/// finds: it routes across the lake, where without liquid polygons it found no polygon at all.
/// A walk-only creature's filter rejects that surface and walks the lake bed under it.
///
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `buildCommonTile` (the liquid rasterization),
/// classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::createFilter`
#[test]
fn a_swim_only_creature_routes_over_the_water_surface() {
    let mesh = mesh(&lake());
    let set = TileSet::new(vec![(&mesh, ADT, mesh.agent_climb())]);
    // Both ends 15 yards from the shore, beyond the 10-yard polygon search box.
    let (start, goal) = ((-75.0, -60.0, 0.0), (-45.0, -60.0, 0.0));
    let swimmer = set
        .find_path_filtered(start, goal, PathFilter::creature(false, true))
        .expect("a route over the water");
    let last = *swimmer.last().expect("points");
    assert!(
        (last.0 - goal.0).abs() < 0.5 && (last.1 - goal.1).abs() < 0.5 && last.2.abs() < 1.0,
        "the swimmer crosses on the surface: {swimmer:?}"
    );
    // The surface and the bed under it are both navmesh; the walker is located on the bed.
    assert!(
        mesh.height_at(-60.0, -60.0, 0.0)
            .is_some_and(|h| h.abs() < 1.0)
    );
    assert!(
        mesh.height_at(-60.0, -60.0, -6.0)
            .is_some_and(|h| (h + 6.0).abs() < 1.0)
    );
    assert!(
        set.find_path_filtered(start, goal, PathFilter::creature(true, false))
            .is_some(),
        "a route along the lake bed"
    );
}

/// The route carries its path type: a goal reached is `PATHFIND_NORMAL`, a partial route toward a
/// goal on a platform with no way up is `PATHFIND_INCOMPLETE`, and so is a reached goal more than
/// 7 yards off its polygon (`farFromPoly`).
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
/// (:497-501 `farFromPoly`, :517 one polygon, :786-789 the corridor's last polygon)
#[test]
fn a_filtered_terrain_route_reports_whether_it_is_complete() {
    let mut tile = CollisionTile::empty(ADT);
    floor(&mut tile, -80.0, -40.0, -6.0, -6.0, 0.0);
    // 24 x 24 yd: a smaller platform falls under upstream's minRegionArea (60^2 cells) and is
    // culled, so its goal would land on the floor.
    block(&mut tile, -34.0, -34.0, -10.0, -10.0, 3.0);
    let mesh = mesh(&tile);
    let set = TileSet::new(vec![(&mesh, ADT, mesh.agent_climb())]);
    let start = (-70.0, -23.0, 0.0);
    let reached = set
        .route_filtered(start, (-70.0, -10.0, 0.0), PathFilter::PLAYER)
        .expect("a route across the floor");
    assert!(reached.complete, "the floor goal is reached: {reached:?}");
    let partial = set
        .route_filtered(start, (-18.0, -23.0, 3.0), PathFilter::PLAYER)
        .expect("a partial route");
    assert!(!partial.complete, "the platform goal is not: {partial:?}");
    // Eight yards above the floor: located in the 10-yard box, but further than 7 yards off it.
    let far = set
        .route_filtered(start, (-60.0, -23.0, 8.0), PathFilter::PLAYER)
        .expect("the goal is located on the floor");
    assert!(!far.complete, "an end far from its polygon: {far:?}");
}

/// The straight-line route casts a ray along the mesh rather than searching a corridor: across
/// open floor it is the straight leg to the goal, complete and at the goal's own height; into a
/// block standing on the floor it stops at the block's foot, backed off by the mover's collision
/// width, incomplete — where the corridor search walks around the block to the goal.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
/// (:693-760, the `m_straightLine` raycast); upstream(dep): Detour `dtNavMeshQuery::raycast`
#[test]
fn a_straight_line_route_stops_where_the_ray_meets_a_wall() {
    let mut tile = CollisionTile::empty(ADT);
    floor(&mut tile, -80.0, -40.0, -6.0, -6.0, 0.0);
    block(&mut tile, -30.0, -30.0, -16.0, -16.0, 3.0);
    let mesh = mesh(&tile);
    let set = TileSet::new(vec![(&mesh, ADT, mesh.agent_climb())]);
    let width = 0.5;

    let open = set
        .route_straight_filtered(
            (-70.0, -23.0, 0.0),
            (-45.0, -23.0, 0.2),
            PathFilter::PLAYER,
            width,
        )
        .expect("a clear ray");
    assert!(open.complete, "the ray reaches the goal: {open:?}");
    assert_eq!(open.points.last(), Some(&(-45.0, -23.0, 0.2)));

    let (start, goal) = ((-45.0, -23.0, 0.0), (-10.0, -23.0, 0.0));
    let walled = set
        .route_straight_filtered(start, goal, PathFilter::PLAYER, width)
        .expect("a ray stopped short of the block");
    assert!(
        !walled.complete,
        "the wall leaves it incomplete: {walled:?}"
    );
    let last = *walled.points.last().expect("points");
    assert!(
        last.0 < -30.0 && last.0 > -34.0 && last.2.abs() < 0.8,
        "it stops on the floor at the block's foot: {walled:?}"
    );
    let around = set
        .route_filtered(start, goal, PathFilter::PLAYER)
        .expect("the corridor search");
    assert!(around.complete, "the corridor walks around the block");
}

/// The straight-line ray crosses an ADT seam over its boundary links.
#[test]
fn a_straight_line_route_crosses_an_adt_seam() {
    const EAST: (i32, i32) = (33, 32);
    let seam = -533.333_3;
    let mut west = CollisionTile::empty(ADT);
    let mut east = CollisionTile::empty(EAST);
    for tile in [&mut west, &mut east] {
        floor(tile, seam - 60.0, -40.0, seam + 40.0, -6.0, 0.0);
    }
    let west_mesh = NavMesh::from_tile(
        generate_navmesh(&west, &TileBuildConfig::default()).expect("west"),
        ADT,
    );
    let east_mesh = NavMesh::from_tile(
        generate_navmesh(&east, &TileBuildConfig::default()).expect("east"),
        EAST,
    );
    let set = TileSet::new(vec![
        (&west_mesh, ADT, west_mesh.agent_climb()),
        (&east_mesh, EAST, east_mesh.agent_climb()),
    ]);
    let goal = (seam - 30.0, -23.0, 0.0);
    let route = set
        .route_straight_filtered((seam + 30.0, -23.0, 0.0), goal, PathFilter::PLAYER, 0.5)
        .expect("a ray across the seam");
    assert!(route.complete, "the ray crosses the seam: {route:?}");
    assert_eq!(route.points.last(), Some(&goal));
}
