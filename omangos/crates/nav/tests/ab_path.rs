//! Real-data validation for the nav pathing layer: extract + generate a real tile's sub-tiled
//! navmesh, then check navmesh heights against the terrain ground truth and portal-graph path
//! reachability between on-mesh points. `#[ignore]`d — needs a client install + extracted maps.
//!
//! ```text
//! OMANGOS_CLIENT_DIR=/path/to/WoW/Data \
//! OMANGOS_MAPS_DIR=/path/to/omangos/data/maps \
//!   cargo test -p nav --test ab_path -- --ignored --nocapture
//! ```
#![expect(
    clippy::disallowed_macros,
    clippy::cast_precision_loss,
    clippy::too_many_lines,
    clippy::indexing_slicing,
    reason = "an ignored real-data diagnostic using eprintln reporting over our own probe vector"
)]

use std::path::PathBuf;

use nav_query::NavMesh;

const MAP_NAME: &str = "Azeroth";
const MAP_ID: u32 = 0;
const TILE: (i32, i32) = (54, 30);
const SAMPLES: usize = 800;

fn env_dir(key: &str) -> Option<PathBuf> {
    std::env::var(key)
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.exists())
}

struct Rng(u64);
impl Rng {
    fn f32(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f32()
    }
}

#[test]
#[ignore = "needs a client install (OMANGOS_CLIENT_DIR) + extracted maps (OMANGOS_MAPS_DIR)"]
fn navmesh_heights_and_paths_agree() {
    let (Some(client), Some(maps)) = (env_dir("OMANGOS_CLIENT_DIR"), env_dir("OMANGOS_MAPS_DIR"))
    else {
        eprintln!("skipping: set OMANGOS_CLIENT_DIR and OMANGOS_MAPS_DIR");
        return;
    };

    // Rust side: extract, generate the navmesh, build the Detour-style query mesh.
    let mut extractor = nav_geom::GeometryExtractor::open(&client).expect("open client");
    let tile = extractor
        .extract_tile(MAP_NAME, TILE)
        .expect("extract")
        .expect("tile present");
    let config = nav_build::GeneratorConfig::upstream()
        .tile_config(0, TILE)
        .expect("Azeroth tile config");
    let mesh_tile = nav_build::generate_navmesh(&tile, &config).expect("generate navmesh");
    eprintln!(
        "navmesh: {} polygons across {} sub-tiles",
        mesh_tile.polygon_count(),
        mesh_tile.subtile_count()
    );
    let rust = NavMesh::from_tile(mesh_tile, TILE);

    let mut height = terrain::HeightMap::new(&maps, MAP_ID);

    let adt = 533.333_3_f32;
    let (xb, yb) = (TILE.0 as f32, TILE.1 as f32);
    let (x_lo, x_hi) = (adt * (31.0 - xb), adt * (32.0 - xb));
    let (y_lo, y_hi) = (adt * (31.0 - yb), adt * (32.0 - yb));

    // 1) Navmesh height vs terrain ground truth (validates the server↔Recast frame + the mesh).
    let mut rng = Rng(0xFACE_FEED_1234_5678);
    let (mut on_mesh, mut height_ok, mut worst) = (0u32, 0u32, 0.0f32);
    let mut probes = Vec::new();
    for _ in 0..SAMPLES {
        let (x, y) = (
            rng.range(x_lo + 15.0, x_hi - 15.0),
            rng.range(y_lo + 15.0, y_hi - 15.0),
        );
        let Some(gt) = height.height_at(x, y) else {
            continue;
        };
        probes.push((x, y, gt));
        if let Some(h) = rust.height_at(x, y, gt) {
            on_mesh += 1;
            let err = (h - gt).abs();
            worst = worst.max(err);
            // Navmesh sits on the walkable surface: within the detail-sample error + a small margin.
            if err < 1.5 {
                height_ok += 1;
            }
        }
    }
    assert!(
        probes.len() > 150,
        "expected many terrain probes, got {}",
        probes.len()
    );
    let cover = 100.0 * f64::from(on_mesh) / probes.len() as f64;
    let acc = if on_mesh == 0 {
        0.0
    } else {
        100.0 * f64::from(height_ok) / f64::from(on_mesh)
    };
    eprintln!(
        "height: {on_mesh}/{} on-mesh ({cover:.0}% coverage); {acc:.1}% within 1.5yd of terrain (worst {worst:.2})",
        probes.len()
    );
    assert!(
        cover > 50.0,
        "navmesh should cover most walkable terrain, got {cover:.0}%"
    );
    // The remainder are legitimately on WMO floors (elevated above the terrain ground truth) or on
    // steep detail-mesh edges; ≥90% within 1.5yd confirms the server↔Recast frame is correct (a
    // wrong frame would track terrain ~0% of the time).
    assert!(
        acc >= 90.0,
        "on-mesh heights should track terrain, got {acc:.1}%"
    );

    // 2) Corridor path reachability + sanity, between on-mesh point pairs in this tile.
    let (mut pairs, mut rust_paths, mut endpoint_ok) = (0, 0, 0u32);
    for i in 0..probes.len() {
        let a = probes[i];
        let b = probes[(i * 7 + 3) % probes.len()];
        // Only consider pairs that are actually on the navmesh (else both trivially fail).
        if !rust.contains((a.0, a.1, a.2)) || !rust.contains((b.0, b.1, b.2)) {
            continue;
        }
        pairs += 1;
        let from = (a.0, a.1, a.2 + 0.5);
        let to = (b.0, b.1, b.2 + 0.5);
        let rust_path = rust.find_path(from, to);
        if rust_path.is_some() {
            rust_paths += 1;
        }
        // Sanity: a returned path ends near the requested destination.
        if let Some(p) = &rust_path {
            let last = p.last().copied().unwrap_or(from);
            let d = (last.0 - to.0).hypot(last.1 - to.1);
            if d < 5.0 {
                endpoint_ok += 1;
            }
        }
        if pairs >= 60 {
            break;
        }
    }
    eprintln!(
        "paths: {pairs} on-mesh pairs; routed {rust_paths}, endpoint-ok {endpoint_ok}/{rust_paths}"
    );
    assert!(
        pairs >= 1,
        "expected at least one on-mesh pair, got {pairs}"
    );
    // The coarse corridor A* routes most on-mesh pairs, and every returned path must terminate at
    // its destination (a partial/unreachable route returns `None`, so the facade straight-legs). The
    // routable fraction is bounded by the tile's real connectivity — an ADT split by water or cliffs
    // has genuinely unreachable pairs — so this is a floor, not a target; cross-ADT paths are still
    // unstitched.
    assert!(
        rust_paths * 100 >= pairs * 60,
        "the coarse corridor should route most on-mesh pairs, got {rust_paths}/{pairs}"
    );
    assert!(
        endpoint_ok == rust_paths,
        "every path must terminate at its destination ({endpoint_ok}/{rust_paths})"
    );
}
