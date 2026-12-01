//! Real-data validation for navmesh generation (M3): extract an Azeroth tile, generate its navmesh,
//! and check coverage + round-trip. `#[ignore]`d — needs a client install.
//!
//! ```text
//! OMANGOS_CLIENT_DIR=/path/to/WoW/Data \
//!   cargo test -p nav-build --test real_navmesh -- --ignored --nocapture
//! ```
#![expect(
    clippy::disallowed_macros,
    clippy::indexing_slicing,
    reason = "an ignored real-data diagnostic using eprintln; submeshes[0] follows a non-empty assert"
)]

use std::path::PathBuf;

const MAP_NAME: &str = "Azeroth";
const TILE: (i32, i32) = (54, 30);

#[test]
#[ignore = "needs a client install (OMANGOS_CLIENT_DIR)"]
fn build_tile_writes_loadable_artifacts() {
    let Some(client) = std::env::var("OMANGOS_CLIENT_DIR")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.exists())
    else {
        eprintln!("skipping: set OMANGOS_CLIENT_DIR to the client Data dir");
        return;
    };
    let out = std::env::temp_dir().join(format!("navbuild-{}", std::process::id()));
    let mut extractor = nav_geom::GeometryExtractor::open(&client).expect("open client");
    std::fs::create_dir_all(nav_build::map_dir(&out, MAP_NAME).as_path()).expect("mkdir");

    // `nav-build` writes the *raw* per-sub-tile navtile (it cannot reach `nav-query`'s flatten); the
    // flattened runtime format is round-tripped by nav-query's own tests. This still checks the
    // build-loop write path end-to-end against real client geometry.
    let map = nav_build::NavBuildMap {
        id: 0,
        name: MAP_NAME,
    };
    let wrote = nav_build::build_tile(
        &mut extractor,
        &out,
        map,
        TILE,
        &nav_build::GeneratorConfig::upstream(),
        |tile, _adt, _climb| nav_build::encode_navmesh(&tile),
    )
    .expect("build tile");
    assert!(wrote, "tile {TILE:?} should have geometry");

    // Both artifacts are on disk and decode through the real formats.
    let bvh = std::fs::read(nav_build::tile_path(
        &out,
        MAP_NAME,
        TILE,
        nav_build::TileArtifact::Bvh,
    ))
    .expect("read .navbvh");
    let collision = nav_build::decode_collision(&bvh).expect("decode collision");
    assert!(collision.tris.len() > 10_000, "expected dense collision");

    let mesh = std::fs::read(nav_build::tile_path(
        &out,
        MAP_NAME,
        TILE,
        nav_build::TileArtifact::Mesh,
    ))
    .expect("read .navtile");
    let navmesh = nav_build::decode_navmesh(&mesh).expect("decode navmesh");
    assert!(navmesh.polygon_count() > 100, "expected a covered navmesh");
    eprintln!(
        "build_tile wrote {} collision-tris + {} navmesh-polys",
        collision.tris.len(),
        navmesh.polygon_count()
    );

    std::fs::remove_dir_all(&out).ok();
}

#[test]
#[ignore = "needs a client install (OMANGOS_CLIENT_DIR)"]
fn generates_a_covered_navmesh_for_a_real_tile() {
    let Some(client) = std::env::var("OMANGOS_CLIENT_DIR")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.exists())
    else {
        eprintln!("skipping: set OMANGOS_CLIENT_DIR to the client Data dir");
        return;
    };

    let mut extractor = nav_geom::GeometryExtractor::open(&client).expect("open client");
    let tile = extractor
        .extract_tile(MAP_NAME, TILE)
        .expect("extract")
        .expect("tile present");
    eprintln!("collision: {} triangles", tile.triangle_count());

    let started = std::time::Instant::now();
    let config = nav_build::GeneratorConfig::upstream()
        .tile_config(0, TILE)
        .expect("Azeroth tile config");
    let mesh = nav_build::generate_navmesh(&tile, &config).expect("generate navmesh");
    let detail_verts: usize = mesh.submeshes.iter().map(|s| s.detail.vertices.len()).sum();
    let detail_tris: usize = mesh
        .submeshes
        .iter()
        .map(|s| s.detail.triangles.len())
        .sum();
    eprintln!(
        "navmesh: {} sub-tiles, {} polygons, {detail_verts} detail-verts, {detail_tris} detail-tris (gen {:?})",
        mesh.subtile_count(),
        mesh.polygon_count(),
        started.elapsed()
    );

    // A populated continental ADT covers many sub-tiles, each tessellated into walkable polygons.
    assert!(
        mesh.subtile_count() > 1,
        "a populated ADT should span multiple sub-tiles, got {}",
        mesh.subtile_count()
    );
    assert!(
        mesh.polygon_count() > 100,
        "expected a well-covered navmesh, got {} polygons",
        mesh.polygon_count()
    );
    assert!(
        detail_verts > 0,
        "detail meshes should carry within-polygon height samples"
    );

    // Round-trips through the .navtile byte format.
    let bytes = nav_build::encode_navmesh(&mesh).expect("encode");
    eprintln!("navtile: {} bytes", bytes.len());
    let back = nav_build::decode_navmesh(&bytes).expect("decode");
    assert_eq!(back.subtile_count(), mesh.subtile_count());
    assert_eq!(back.polygon_count(), mesh.polygon_count());
    assert_eq!(back.submeshes[0].poly, mesh.submeshes[0].poly);
}
