//! Real-data validation of the Detour-style query (ADR 0014) against terrain ground truth, loading a
//! **pre-generated** `.navtile` from disk (so it needs no client install — only extracted maps +
//! generated nav data). Reuses the `ab_path` methodology: navmesh height vs terrain, and route
//! reachability + endpoint termination between on-mesh points.
//!
//! Both of its inputs — `data/maps` and `data/nav` — are things this repository produces, so it
//! **runs by default** whenever they have been extracted; it is no longer `#[ignore]`d behind env
//! vars that had to be remembered, and it no longer returns a green PASS having checked nothing when
//! they were forgotten.
//!
//! ```text
//! OMANGOS_NAVTILE=data/nav/rnav/Kalimdor/34_31.navtile \
//! OMANGOS_MAPS_DIR=data/maps OMANGOS_MAP_ID=1 \
//!   cargo test -p nav --test navmesh_ground_truth -- --nocapture
//! ```
#![expect(
    clippy::disallowed_macros,
    clippy::cast_precision_loss,
    clippy::indexing_slicing,
    reason = "a real-data diagnostic reporting via eprintln over a coordinate sweep + probe vector"
)]

use std::path::{Path, PathBuf};

use nav_query::NavMesh;

const ADT_SIZE: f32 = 533.333_3;
const SAMPLES: usize = 1600;

/// An explicitly-set path override. A set-but-missing path is a **failure**, not a skip: silently
/// treating a typo as "no data available" is how a real-data test comes back green having read
/// nothing.
fn env_dir(key: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var(key).ok()?);
    assert!(path.exists(), "{key}={} does not exist", path.display());
    Some(path)
}

/// The workspace root — the ancestor of this package that carries the `Cargo.toml` and a populated
/// `data/nav/rnav`. An integration test's working directory is its *package* root (`crates/nav`), so
/// a bare relative `"data/nav"` would resolve to `crates/nav/data/nav` and never exist.
fn workspace_root() -> Option<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|dir| dir.join("Cargo.toml").is_file() && dir.join("data/nav/rnav").is_dir())
        .map(Path::to_path_buf)
}

/// The tile the coverage/accuracy thresholds below are calibrated against, with its map id: Elwynn
/// Forest around Goldshire, open and well-covered terrain present in any complete extraction.
const DEFAULT_TILE: (&str, &str, u32) = ("Azeroth", "49_31.navtile", 0);

fn tile_key(path: &Path) -> Option<(i32, i32)> {
    let stem = path.file_stem()?.to_str()?;
    let (x, y) = stem.split_once('_')?;
    Some((x.parse().ok()?, y.parse().ok()?))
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

/// The tile, extracted-maps directory and map id to check: explicit overrides where given, else this
/// repository's own extracted data. `None` when neither is available.
fn inputs() -> Option<(PathBuf, PathBuf, u32)> {
    let root = workspace_root();
    let navtile = env_dir("OMANGOS_NAVTILE").or_else(|| {
        let path = root
            .as_ref()?
            .join("data/nav/rnav")
            .join(DEFAULT_TILE.0)
            .join(DEFAULT_TILE.1);
        path.is_file().then_some(path)
    })?;
    let maps = env_dir("OMANGOS_MAPS_DIR").or_else(|| {
        let path = root.as_ref()?.join("data/maps");
        path.is_dir().then_some(path)
    })?;
    // The map id must match the tile: terrain ground truth is read per map, so a mismatched id would
    // compare the navmesh against a different world's heights and fail for a reason that has nothing
    // to do with the navmesh. Defaulting it is therefore only safe for the built-in default tile —
    // an explicitly chosen tile must name its own map.
    let map_id = if let Ok(raw) = std::env::var("OMANGOS_MAP_ID") {
        raw.parse().expect("OMANGOS_MAP_ID is a map id")
    } else {
        assert!(
            std::env::var("OMANGOS_NAVTILE").is_err(),
            "OMANGOS_NAVTILE selects a tile, so OMANGOS_MAP_ID must name the map it belongs to"
        );
        DEFAULT_TILE.2
    };
    Some((navtile, maps, map_id))
}

#[test]
fn navmesh_heights_track_terrain_and_paths_reach() {
    let Some((navtile, maps, map_id)) = inputs() else {
        // Nothing extracted here. Say what was NOT checked — a quiet return is indistinguishable
        // from a pass, and that ambiguity is what this file's `#[ignore]` used to hide.
        eprintln!(
            "SKIP {}: need extracted maps (data/maps or OMANGOS_MAPS_DIR) and a generated tile \
             (data/nav/rnav/{}/{} or OMANGOS_NAVTILE). NAVMESH HEIGHT AND PATH REACHABILITY WERE \
             NOT VERIFIED BY THIS RUN.",
            module_path!(),
            DEFAULT_TILE.0,
            DEFAULT_TILE.1,
        );
        return;
    };
    eprintln!("exercising {} against map {map_id}", navtile.display());
    let key = tile_key(&navtile).expect("navtile path is <xx>_<yy>.navtile");
    let bytes =
        std::fs::read(&navtile).unwrap_or_else(|err| panic!("read {}: {err}", navtile.display()));
    let rust = NavMesh::from_bytes(&bytes, key).expect("decode navmesh");
    let mut height = terrain::HeightMap::new(&maps, map_id);

    let (xb, yb) = (key.0 as f32, key.1 as f32);
    let (x_lo, x_hi) = (ADT_SIZE * (31.0 - xb), ADT_SIZE * (32.0 - xb));
    let (y_lo, y_hi) = (ADT_SIZE * (31.0 - yb), ADT_SIZE * (32.0 - yb));

    // 1) Navmesh height vs terrain ground truth (validates the server↔Recast frame + the sampler).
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
            if err < 1.5 {
                height_ok += 1;
            }
        }
    }
    assert!(
        probes.len() > 300,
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
    // On-mesh heights track terrain (the rest are legitimately on WMO floors above the terrain
    // ground truth, or on steep detail-mesh edges). A wrong frame would track ~0%.
    assert!(
        acc >= 90.0,
        "on-mesh heights should track terrain, got {acc:.1}%"
    );

    // 2) Route reachability + endpoint termination between on-mesh point pairs.
    let (mut pairs, mut routed, mut endpoint_ok) = (0u32, 0u32, 0u32);
    for i in 0..probes.len() {
        let a = probes[i];
        let b = probes[(i * 7 + 3) % probes.len()];
        if !rust.contains((a.0, a.1, a.2)) || !rust.contains((b.0, b.1, b.2)) {
            continue;
        }
        pairs += 1;
        let (from, to) = ((a.0, a.1, a.2 + 0.5), (b.0, b.1, b.2 + 0.5));
        if let Some(path) = rust.find_path(from, to) {
            routed += 1;
            let last = path[path.len() - 1];
            if (last.0 - to.0).hypot(last.1 - to.1) < 5.0 {
                endpoint_ok += 1;
            }
        }
        if pairs >= 200 {
            break;
        }
    }
    eprintln!("paths: {pairs} on-mesh pairs; routed {routed}, endpoint-ok {endpoint_ok}/{routed}");
    assert!(
        pairs >= 1,
        "expected at least one on-mesh pair, got {pairs}"
    );
    assert_eq!(
        endpoint_ok, routed,
        "every returned path must terminate at its destination ({endpoint_ok}/{routed})"
    );
}
