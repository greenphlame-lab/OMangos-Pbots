//! A game-object model's navmesh — a transport deck — built by `nav_build::generate_model_navmesh`
//! and queried in the model's own frame, as upstream's `PathFinder` queries
//! `MMapManager::GetModelNavMeshQuery(displayId)` for a passenger.

use nav_build::generate_model_navmesh;
use nav_geom::GameObjectMesh;
use nav_query::PolyNavMesh;

/// Two triangles of an axis-aligned rectangle at height `z`, wound counter-clockwise seen from
/// above, so the face points up (a floor).
fn floor(x0: f32, y0: f32, x1: f32, y1: f32, z: f32) -> [[(f32, f32, f32); 3]; 2] {
    [
        [(x0, y0, z), (x1, y0, z), (x1, y1, z)],
        [(x0, y0, z), (x1, y1, z), (x0, y1, z)],
    ]
}

/// The four vertical sides and the top of a box — a bulkhead standing on the deck.
fn wall(x0: f32, y0: f32, x1: f32, y1: f32, h: f32) -> Vec<[(f32, f32, f32); 3]> {
    let mut tris = Vec::new();
    let quad = |a: (f32, f32, f32), b: (f32, f32, f32), c: (f32, f32, f32), d: (f32, f32, f32)| {
        [[a, b, c], [a, c, d]]
    };
    tris.extend(quad((x0, y0, 0.0), (x1, y0, 0.0), (x1, y0, h), (x0, y0, h)));
    tris.extend(quad((x1, y0, 0.0), (x1, y1, 0.0), (x1, y1, h), (x1, y0, h)));
    tris.extend(quad((x1, y1, 0.0), (x0, y1, 0.0), (x0, y1, h), (x1, y1, h)));
    tris.extend(quad((x0, y1, 0.0), (x0, y0, 0.0), (x0, y0, h), (x0, y1, h)));
    tris.extend(floor(x0, y0, x1, y1, h));
    tris
}

/// A 30 × 20 yd deck with a bulkhead across it from the port rail to 4 yd short of the starboard
/// one, leaving a single gap at `y > 6`.
fn deck() -> GameObjectMesh {
    let mut tris: Vec<[(f32, f32, f32); 3]> = floor(-15.0, -10.0, 15.0, 10.0, 0.0).to_vec();
    tris.extend(wall(-1.0, -10.0, 1.0, 6.0, 4.0));
    GameObjectMesh::from_triangles(&tris)
}

#[test]
fn a_passenger_path_on_a_deck_walks_around_the_bulkhead() {
    let tile = generate_model_navmesh(&deck()).expect("the deck is walkable");
    let mesh = PolyNavMesh::from_model_tile(tile);
    let path = mesh
        .find_path((-8.0, 0.0, 0.0), (8.0, 0.0, 0.0))
        .expect("both sides of the bulkhead are one deck");
    assert!(
        path.len() > 2,
        "the straight line runs through the bulkhead, so the route must turn: {path:?}"
    );
    assert!(
        path.iter().any(|p| p.1 > 6.0),
        "the only way across is the gap at y > 6: {path:?}"
    );
    for p in &path {
        assert!(p.2.abs() < 0.6, "the route stays on the deck: {path:?}");
    }
}

#[test]
fn a_model_navmesh_round_trips_through_its_artifact() {
    let tile = generate_model_navmesh(&deck()).expect("the deck is walkable");
    let mesh = PolyNavMesh::from_model_tile(tile);
    let bytes = mesh.to_bytes().expect("encode");
    let back = PolyNavMesh::from_model_bytes(&bytes).expect("a model mesh has no ADT origin check");
    assert_eq!(back.poly_count(), mesh.poly_count());
    assert_eq!(
        back.find_path((-8.0, 0.0, 0.0), (8.0, 0.0, 0.0)),
        mesh.find_path((-8.0, 0.0, 0.0), (8.0, 0.0, 0.0))
    );
}

#[test]
fn a_floor_facing_down_is_not_walkable() {
    // The model artifact's winding is handed to Recast as-is: a face whose normal points down is a
    // ceiling, never a floor.
    let down: Vec<[(f32, f32, f32); 3]> = floor(-6.0, -6.0, 6.0, 6.0, 0.0)
        .iter()
        .map(|t| [t[2], t[1], t[0]])
        .collect();
    assert!(generate_model_navmesh(&GameObjectMesh::from_triangles(&down)).is_err());
    let up = floor(-6.0, -6.0, 6.0, 6.0, 0.0);
    let mesh = PolyNavMesh::from_model_tile(
        generate_model_navmesh(&GameObjectMesh::from_triangles(&up)).expect("a floor"),
    );
    assert!(mesh.height_at(0.0, 0.0, 0.0).is_some());
}

/// A lower deck, a 55° ramp rising 2.86 yd over 2 yd, and an upper deck: the ramp is the only way
/// between the two.
fn ramped_decks() -> GameObjectMesh {
    let rise = 2.0 * 55.0_f32.to_radians().tan();
    let mut tris: Vec<[(f32, f32, f32); 3]> = floor(-20.0, -8.0, 0.0, 8.0, 0.0).to_vec();
    tris.extend([
        [(0.0, -8.0, 0.0), (2.0, -8.0, rise), (2.0, 8.0, rise)],
        [(0.0, -8.0, 0.0), (2.0, 8.0, rise), (0.0, 8.0, 0.0)],
    ]);
    tris.extend(floor(2.0, -8.0, 22.0, 8.0, rise));
    GameObjectMesh::from_triangles(&tris)
}

/// Upstream locates each end of a passenger's path with `findNearestPoly` in a 5-yard box, so a
/// passenger standing in the deck's unwalkable outer band (the 5-cell border and the agent radius)
/// still gets a route, starting where it stands.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::getPolyByLocation`
/// (`NearPolySearchBound` 5 yd)
#[test]
fn a_passenger_in_the_decks_outer_band_is_routed() {
    let mesh = PolyNavMesh::from_model_tile(generate_model_navmesh(&deck()).expect("a deck"));
    let (start, goal) = ((-14.6, 0.0, 0.0), (8.0, 0.0, 0.0));
    assert!(
        mesh.height_at(start.0, start.1, start.2).is_none(),
        "the start is off the walkable surface"
    );
    let path = mesh
        .find_path_filtered(start, goal, nav_query::PathFilter::PLAYER)
        .expect("a start within 5 yd of the deck is located on it");
    assert_eq!(
        path.first(),
        Some(&start),
        "the route starts where the passenger stands"
    );
    assert!(
        path.iter().any(|p| p.1 > 6.0),
        "and still goes round the bulkhead: {path:?}"
    );
}

/// A goal the passenger cannot reach — the top of a platform with no way up — gives the partial
/// route `findPath` returns: across the deck to the foot of the platform, not the straight line
/// through its wall.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
/// (`PATHFIND_INCOMPLETE`); upstream(dep): Detour `dtNavMeshQuery::findPath` (`DT_PARTIAL_RESULT`)
#[test]
fn an_unreachable_goal_gives_a_partial_route() {
    let mut tris: Vec<[(f32, f32, f32); 3]> = floor(-20.0, -15.0, 20.0, 15.0, 0.0).to_vec();
    tris.extend(wall(2.0, -7.0, 16.0, 7.0, 3.0));
    let mesh = PolyNavMesh::from_model_tile(
        generate_model_navmesh(&GameObjectMesh::from_triangles(&tris)).expect("a deck"),
    );
    let goal = (4.0, 0.0, 3.0);
    assert!(
        mesh.height_at(goal.0, goal.1, goal.2).is_some(),
        "the platform top is walkable"
    );
    let path = mesh
        .find_path_filtered((-15.0, 0.0, 0.0), goal, nav_query::PathFilter::PLAYER)
        .expect("a partial route, not the shortcut");
    let last = *path.last().expect("points");
    assert!(last.2.abs() < 0.6, "it ends on the deck: {path:?}");
    // `findPath` keeps the node whose portal is nearest the goal; the route ends on that polygon
    // at its point nearest the goal, at the platform's foot.
    let (dx, dy) = (
        (2.0 - last.0).max(last.0 - 16.0).max(0.0),
        (-7.0 - last.1).max(last.1 - 7.0).max(0.0),
    );
    assert!(dx.hypot(dy) < 2.0, "at the foot of the platform: {path:?}");
}

/// A playerbot keeps off steep slopes, a creature does not: across a 55° ramp the creature reaches
/// the upper deck, the bot's route stops at the foot of the ramp.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::createFilter`
/// (`excludeFlags |= (NAV_MAGMA_SLIME | NAV_GROUND_STEEP)` for a bot); MapBuilder.cpp
/// `rcModAlmostUnwalkableTriangles` (50° to 60° is `NAV_AREA_GROUND_STEEP`)
#[test]
fn a_playerbot_keeps_off_a_steep_ramp_a_creature_climbs() {
    let mesh = PolyNavMesh::from_model_tile(
        generate_model_navmesh(&ramped_decks()).expect("the decks are walkable"),
    );
    let rise = 2.0 * 55.0_f32.to_radians().tan();
    let (start, goal) = ((-10.0, 0.0, 0.0), (12.0, 0.0, rise));
    let creature = mesh
        .find_path_filtered(start, goal, nav_query::PathFilter::creature(true, true))
        .expect("a creature route");
    let last = *creature.last().expect("points");
    assert!(
        (last.0 - goal.0).abs() < 0.5 && (last.2 - rise).abs() < 0.6,
        "the creature climbs the ramp: {creature:?}"
    );
    let bot = mesh
        .find_path_filtered(start, goal, nav_query::PathFilter::PLAYERBOT)
        .expect("a partial bot route");
    let last = *bot.last().expect("points");
    assert!(
        last.0 < 1.0 && last.2 < rise - 1.0,
        "the bot stops at the foot of the ramp: {bot:?}"
    );
}

/// The transport model artifact to exercise: `OMANGOS_NAV_DIR/gameobject_models.navgo` when that
/// variable is set, else the repository's own `data/nav` if it has been extracted.
fn real_models() -> Option<nav_geom::GameObjectModels> {
    let path = match std::env::var("OMANGOS_NAV_DIR") {
        Ok(dir) => std::path::PathBuf::from(dir).join("gameobject_models.navgo"),
        Err(_) => std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .map(|dir| dir.join("data/nav/gameobject_models.navgo"))
            .find(|path| path.is_file())?,
    };
    let bytes = std::fs::read(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    Some(nav_geom::GameObjectModels::decode(&bytes).expect("decode the model artifact"))
}

/// The real transport models give upstream's polygon, vertex and detail-triangle counts, and a
/// point on a deck the model holds is located on the navmesh at that point's height.
///
/// The counts are upstream `MoveMapGen --buildGameObjects` output over the same models, which is
/// what the model frame `(y, z, x)` reproduces: the terrain frame `(-y, z, -x)` gave the ship 136
/// polygons, 289 vertices and 428 detail triangles.
///
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::buildGameObject`,
/// TerrainBuilder.cpp `TerrainBuilder::copyVertices`
#[test]
#[expect(
    clippy::disallowed_macros,
    reason = "the no-data branch must say out loud that it verified nothing"
)]
fn real_transport_models_match_upstreams_navmeshes() {
    let Some(models) = real_models() else {
        eprintln!(
            "SKIP {}: no data/nav/gameobject_models.navgo under any ancestor of {}, and \
             OMANGOS_NAV_DIR unset. NOTHING ABOUT THE TRANSPORT NAVMESHES WAS VERIFIED BY THIS RUN.",
            module_path!(),
            env!("CARGO_MANIFEST_DIR"),
        );
        return;
    };
    // (display, polygons, vertices, detail triangles, steep polygons) from upstream's generator.
    for (display, polys, verts, tris, steep) in [
        (3015, 148, 291, 401, 8),
        (3031, 91, 193, 312, 16),
        (852, 5, 10, 8, 0),
    ] {
        let model = models.get(display).expect("a transport model");
        let tile = generate_model_navmesh(model).expect("a walkable deck");
        let sub = tile.submeshes.first().expect("one sub-mesh");
        let got = (
            sub.poly.polygon_count(),
            sub.poly.vertices.len(),
            sub.detail.triangles.len(),
            sub.poly.areas.iter().filter(|area| area.0 == 10).count(),
        );
        assert_eq!(got, (polys, verts, tris, steep), "display {display}");

        // The walkable surface the server queries lies on the model: the centre of each of its
        // detail triangles is over one of the model's own (non-vertical) triangles, within the
        // voxel rounding of its height (the surface rides up to about a yard above the model's).
        // Half a turn out of place, most of the surface floats over nothing or far off it.
        let mesh = PolyNavMesh::from_model_tile(tile);
        let model_tris: Vec<[glam::Vec3; 3]> = model
            .tris
            .iter()
            .map(|tri| tri.map(|i| model.verts.get(i as usize).copied().expect("a vertex")))
            .filter(|[a, b, c]| (*b - *a).cross(*c - *a).z.abs() > 1e-4)
            .collect();
        let on_model = |p: glam::Vec3| {
            model_tris.iter().any(|&[a, b, c]| {
                let (v0, v1, v2) = (b - a, c - a, p - a);
                let den = v0.x * v1.y - v1.x * v0.y;
                let u = (v2.x * v1.y - v1.x * v2.y) / den;
                let v = (v0.x * v2.y - v2.x * v0.y) / den;
                let inside = u >= -1e-3 && v >= -1e-3 && u + v <= 1.0 + 1e-3;
                inside && (a.z + u * v0.z + v * v1.z - p.z).abs() < 1.5
            })
        };
        let surface = mesh.debug_surface();
        let floating = surface
            .iter()
            .filter(|tri| !on_model((tri.verts[0] + tri.verts[1] + tri.verts[2]) / 3.0))
            .count();
        assert_eq!(
            floating,
            0,
            "display {display}: navmesh triangles off the model, of {}",
            surface.len()
        );
    }
}
