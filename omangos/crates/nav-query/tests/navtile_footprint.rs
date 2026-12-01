//! Real-data footprint report for the terrain navmesh build: extract a few representative tiles from
//! a 1.12 client, generate them exactly as `extractor nav` does, flatten them into the runtime
//! `.navtile` form, and report polygon / detail-triangle counts and the on-disk size (which is also
//! the resident size: the runtime maps the file and reads it in place).
//!
//! `#[ignore]`d — it needs a client install:
//!
//! ```text
//! OMANGOS_CLIENT_DIR=/path/to/WoW/Data \
//!   cargo test -p nav-query --test navtile_footprint -- --ignored --nocapture
//! ```
#![expect(
    clippy::disallowed_macros,
    reason = "a real-data diagnostic that reports its measurements via eprintln"
)]

use std::path::PathBuf;

use nav_query::NavMesh;

/// `(map, map id, tile)`: an Azeroth city-edge tile, an Azeroth tile carrying a per-tile generator
/// override, a Kalimdor city tile, a WMO-only instance tile carrying a per-tile override, a
/// Searing Gorge tile with ADT lava, and a Molten Core tile with WMO lava.
const TILES: [(&str, u32, (i32, i32)); 6] = [
    ("Azeroth", 0, (49, 31)),
    ("Azeroth", 0, (53, 36)),
    ("Kalimdor", 1, (29, 40)),
    ("DireMaul", 429, (32, 30)),
    ("Azeroth", 0, (44, 34)),
    ("MoltenCore", 409, (29, 32)),
];

/// The horizontal area the detail mesh covers — the walkable surface, so a coarser build that kept
/// its coverage reads the same here.
fn walkable_area(detail: &rerecast::DetailNavmesh) -> f32 {
    let mut area = 0.0;
    for mesh in &detail.meshes {
        let base_vertex = mesh.base_vertex_index as usize;
        let first = mesh.base_triangle_index as usize;
        for tri in detail
            .triangles
            .iter()
            .skip(first)
            .take(mesh.triangle_count as usize)
        {
            let corner = |i: u8| detail.vertices.get(base_vertex + usize::from(i)).copied();
            let (Some(a), Some(b), Some(c)) = (corner(tri[0]), corner(tri[1]), corner(tri[2]))
            else {
                continue;
            };
            area += ((b.x - a.x) * (c.z - a.z) - (c.x - a.x) * (b.z - a.z)).abs() * 0.5;
        }
    }
    area
}

#[test]
#[ignore = "needs a client install (OMANGOS_CLIENT_DIR)"]
fn report_representative_tile_footprints() {
    let client = PathBuf::from(
        std::env::var("OMANGOS_CLIENT_DIR").expect("set OMANGOS_CLIENT_DIR to the client Data dir"),
    );
    let mut extractor = nav_geom::GeometryExtractor::open(&client).expect("open client");
    let generator = nav_build::GeneratorConfig::upstream();
    for (map, map_id, tile) in TILES {
        let geometry = extractor
            .extract_tile(map, tile)
            .expect("extract")
            .expect("tile present");
        let config = generator.tile_config(map_id, tile).expect("tile config");
        let started = std::time::Instant::now();
        let mesh = nav_build::generate_navmesh(&geometry, &config).expect("generate navmesh");
        let elapsed = started.elapsed();
        let polygons = mesh.polygon_count();
        let detail_tris: usize = mesh
            .submeshes
            .iter()
            .map(|s| s.detail.triangles.len())
            .sum();
        let walkable: f32 = mesh
            .submeshes
            .iter()
            .map(|s| walkable_area(&s.detail))
            .sum();
        let with_area = |area: u8| -> usize {
            mesh.submeshes
                .iter()
                .map(|s| s.poly.areas.iter().filter(|a| a.0 == area).count())
                .sum()
        };
        let (water, magma_slime) = (
            with_area(nav_build::NAV_AREA_WATER),
            with_area(nav_build::NAV_AREA_MAGMA_SLIME),
        );
        let bytes = NavMesh::from_tile(mesh, tile).to_bytes().expect("flatten");
        eprintln!(
            "{map} {:02}_{:02}: {polygons} polygons ({water} water, {magma_slime} magma/slime), \
             {detail_tris} detail tris, {walkable:.0} yd² walkable, {} bytes on disk \
             (gen {elapsed:?})",
            tile.0,
            tile.1,
            bytes.len(),
        );
    }
}
