//! Real-data test for the [`NavMap`] **facade**, as opposed to the nav-query loader underneath it.
//!
//! `nav-query`'s own real-data test proves a `.navtile` decodes and answers queries. It says nothing
//! about the layer the whole server actually calls: `NavMap::load` + `ensure_loaded` + `height_at`,
//! with its background builder thread, its `Arc`/`Weak` tile caches and its LRU eviction in between.
//! Everything on that path fails **open** — a facade that never made a single tile resident would
//! answer exactly like a server with no nav data at all: straight-line paths, visible line of sight,
//! terrain-height fallback, and not one error anywhere. This test is the seam that tells those two
//! apart, by asserting the facade converges on the same answer the direct loader gives for the same
//! tile.
//!
//! It runs by default, against the real `data/nav` artifacts, whenever they exist — it is **not**
//! `#[ignore]`d and it is not gated behind an env var that must be remembered. Set `OMANGOS_NAV_DIR`
//! to point it at another data root.
#![expect(
    clippy::disallowed_macros,
    reason = "the data-absent branch must announce itself on stdout; a test harness has no tracing \
              subscriber, and a mute skip is exactly the failure mode this file exists to prevent"
)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nav::NavMap;

/// How long the facade may take to make a requested tile resident before we call it broken.
/// `ensure_loaded` only *posts* the build; the background thread does the work and a later
/// `ensure_loaded` drains it. A cold continental ADT is tens of ms even in a debug build, so this is
/// orders of magnitude of headroom — it is a hang detector, not a performance budget.
const RESIDENCY_DEADLINE: Duration = Duration::from_secs(30);

/// Polling interval while waiting for the builder thread to deliver.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Locates the nav data root (the directory holding `rnav/`).
///
/// **Not** a bare relative `"data/nav"`: an integration test's working directory is its *package*
/// root (`crates/nav`), not the workspace root, so `"data/nav"` silently resolves to
/// `crates/nav/data/nav`, which never exists. Every query then fails open and the run looks exactly
/// like a broken facade. Walk up from this package to the workspace root instead — the ancestor that
/// has both a `Cargo.toml` and a populated `data/nav/rnav`.
fn nav_data_root() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("OMANGOS_NAV_DIR") {
        let dir = PathBuf::from(dir);
        assert!(
            dir.join("rnav").is_dir(),
            "OMANGOS_NAV_DIR={} has no rnav/ subdirectory",
            dir.display()
        );
        return Some(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|dir| dir.join("Cargo.toml").is_file() && dir.join("data/nav/rnav").is_dir())
        .map(|root| root.join("data/nav"))
}

/// The map name and ADT key of the largest `.navtile` under `root`, preferring `Azeroth` (the
/// eastern-kingdoms continent, always present in a full extraction) and falling back to whichever map
/// offers the biggest tile. Largest = most polygons = most likely to have a walkable point anywhere
/// we probe. Ties break on the path so the choice is deterministic across runs.
fn fattest_tile(root: &Path) -> Option<(String, (i32, i32))> {
    let mut best: Option<(u64, String, (i32, i32))> = None;
    let mut maps: Vec<PathBuf> = std::fs::read_dir(root.join("rnav"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| p.is_dir())
        .collect();
    maps.sort();
    // Probe Azeroth first and stop there if it has any tile at all, so the common case does not walk
    // 15 GB worth of directory entries across 44 maps.
    if let Some(idx) = maps
        .iter()
        .position(|p| p.file_name() == Some("Azeroth".as_ref()))
    {
        maps.swap(0, idx);
        maps.truncate(1);
    }
    for map_dir in maps {
        let Some(map_name) = map_dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Ok(entries) = std::fs::read_dir(&map_dir) else {
            continue;
        };
        let mut tiles: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "navtile"))
            .collect();
        tiles.sort();
        for path in tiles {
            let Ok(size) = std::fs::metadata(&path).map(|m| m.len()) else {
                continue;
            };
            let Some(key) = tile_key(&path) else { continue };
            if best.as_ref().is_none_or(|(seen, ..)| size > *seen) {
                best = Some((size, map_name.to_owned(), key));
            }
        }
    }
    best.map(|(_, map, key)| (map, key))
}

/// Parses the `(x, y)` ADT key from a `<xx>_<yy>.navtile` path.
fn tile_key(path: &Path) -> Option<(i32, i32)> {
    let stem = path.file_stem()?.to_str()?;
    let (x, y) = stem.split_once('_')?;
    Some((x.parse().ok()?, y.parse().ok()?))
}

/// One ADT's side, yards. upstream: classic/src/game/Maps/GridDefines.h `SIZE_OF_GRIDS`
const ADT_SIZE: f32 = 533.333_3;

/// A world `(x, y)` inside ADT `key` that the tile's own mesh reports walkable, plus the height it
/// reports there — the ground truth the facade has to reproduce. Sweeps the ADT rather than trusting
/// a hardcoded landmark, so the test is not tied to one map's geography.
fn on_mesh_probe(mesh: &nav_query::MeshHandle, key: (i32, i32)) -> Option<((f32, f32), f32)> {
    #![expect(
        clippy::cast_precision_loss,
        reason = "ADT indices and a 64-step sweep are small integers, exact in f32"
    )]
    const SWEEP: i32 = 64;
    let hi_x = (32 - key.0) as f32 * ADT_SIZE;
    let hi_y = (32 - key.1) as f32 * ADT_SIZE;
    for ix in 0..SWEEP {
        for iy in 0..SWEEP {
            let x = hi_x - (ix as f32 + 0.5) / SWEEP as f32 * ADT_SIZE;
            let y = hi_y - (iy as f32 + 0.5) / SWEEP as f32 * ADT_SIZE;
            // Hint from well below the world floor so the search takes the nearest layer above it,
            // whatever the terrain's actual elevation here is.
            if let Some(h) = mesh.height_at(x, y, -10_000.0) {
                return Some(((x, y), h));
            }
        }
    }
    None
}

#[test]
fn the_facade_makes_a_requested_tile_resident_and_answers_from_it() {
    let Some(root) = nav_data_root() else {
        // A checkout with no extracted artifacts (CI, a fresh clone) genuinely cannot run this. Say
        // so on stdout — nextest prints it for a skipped-by-absence run — rather than passing mutely.
        eprintln!(
            "SKIP {}: no data/nav/rnav under any ancestor of {} and OMANGOS_NAV_DIR unset; \
             build artifacts with `extractor nav` to exercise the facade against real data",
            module_path!(),
            env!("CARGO_MANIFEST_DIR"),
        );
        return;
    };
    let (map, key) = fattest_tile(&root)
        .unwrap_or_else(|| panic!("{}/rnav exists but holds no .navtile", root.display()));

    // Ground truth: what the tile itself says, loaded directly through nav-query with no facade.
    let path = nav_build::tile_path(&root, &map, key, nav_build::TileArtifact::Mesh);
    let mesh = nav_query::MeshHandle::open(&path, key)
        .unwrap_or_else(|err| panic!("open {}: {err}", path.display()));
    let Some(((px, py), truth)) = on_mesh_probe(&mesh, key) else {
        panic!(
            "{} decoded but reports no walkable point anywhere in the ADT; the artifact is empty, \
             not the facade",
            path.display()
        )
    };

    // The facade, driven exactly as the map loop drives it. `ensure_loaded` only POSTS the build, so
    // the first query after it legitimately fails open; each subsequent call drains what the builder
    // finished. Polling here is the harness standing in for the map's next tick, not a workaround.
    let mut nav = NavMap::load(&root, &map).expect("nav map opens");
    assert!(
        nav.available_tiles().contains(&key),
        "the facade does not see {key:?} on disk under {}, though {} is right there",
        root.display(),
        path.display()
    );

    let deadline = Instant::now() + RESIDENCY_DEADLINE;
    let answer = loop {
        nav.ensure_loaded(px, py);
        if let Some(h) = nav.height_at(px, py, -10_000.0) {
            break h;
        }
        assert!(
            Instant::now() < deadline,
            "the facade never made ADT {key:?} of {map} resident: {RESIDENCY_DEADLINE:?} of \
             ensure_loaded({px:.1}, {py:.1}) still answers off-mesh, while the same tile loaded \
             directly answers {truth:.2}. Every nav query on this map is silently failing open."
        );
        std::thread::sleep(POLL_INTERVAL);
    };

    assert!(
        (answer - truth).abs() < 0.01,
        "the facade answered {answer:.3} where the tile itself says {truth:.3} at \
         ({px:.1}, {py:.1}) on ADT {key:?} of {map}"
    );
    // …and it answered from that tile, not from something else that happened to be resident.
    let resident: Vec<(i32, i32)> = nav.debug_resident_tiles().map(|(k, _)| k).collect();
    assert!(
        resident.contains(&key),
        "ADT {key:?} answered a height but is not among the resident meshes {resident:?}"
    );
}

#[test]
fn a_nav_directory_with_no_artifacts_still_opens_and_fails_open() {
    // ADR 0005: missing nav data is not an error. `load` must succeed and every query must degrade,
    // never panic — this is what keeps a world without `data/nav` runnable. (`NavMap::load` now also
    // logs a WARN naming the absolute directory, which is what makes the degraded state visible.)
    let empty = std::env::temp_dir().join("omangos-nav-facade-absent");
    let mut nav =
        NavMap::load(&empty, "NoSuchMap").expect("an absent nav directory is not an error");
    assert!(nav.available_tiles().is_empty());
    nav.ensure_loaded(0.0, 0.0);
    assert_eq!(nav.height_at(0.0, 0.0, 0.0), None);
    assert_eq!(nav.find_path((0.0, 0.0, 0.0), (10.0, 10.0, 0.0)), None);
    assert!(
        nav.line_of_sight((0.0, 0.0, 0.0), (10.0, 10.0, 0.0), false),
        "with no data, line of sight is clear"
    );
}
