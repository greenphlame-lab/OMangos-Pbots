//! Real-data smoke test for the Detour-style [`PolyNavMesh`] loader (ADR 0014, S1): decode an actual
//! `.navtile`, then check that the coarse polygon graph loads with real coverage and that point
//! location + detail-mesh height are self-consistent on it (a point the mesh reports as walkable
//! resolves to a height). Ground-truth height accuracy is covered by the `nav` crate's `ab_path`
//! harness.
//!
//! It **runs by default** against the repository's own `data/nav` artifacts whenever they exist. It
//! used to be `#[ignore]`d *and* to return early — reporting a green PASS — whenever `OMANGOS_NAVTILE`
//! happened to be unset, which meant a run that had proved nothing was indistinguishable from a run
//! that had proved the loader works. That green was cited as evidence the nav stack was healthy. A
//! real-data test now either exercises real data or says out loud that it could not.
//!
//! `OMANGOS_NAVTILE` still selects one specific tile; when it is set and unusable that is a failure,
//! not a skip.
//!
//! ```text
//! OMANGOS_NAVTILE=/path/to/<map>/<xx>_<yy>.navtile \
//!   cargo test -p nav-query --test real_poly_mesh -- --nocapture
//! ```
//!
//! ## Why there is no "fraction of pairs that route" threshold
//!
//! This test used to require that ≥60% of on-mesh probe pairs route, which made it *fail* on dense
//! ADTs — 145/400 on Stormwind (`Azeroth 48_31`, 54k polygons), 60/400 on Nethergarde Keep
//! (`Azeroth 52_38`, 59k polygons). Investigated 2026-08-07: **that is correct behaviour, not a
//! stitching gap.** The routable fraction is not a property of the query layer at all — it is
//! `Σ (component surface share)²` for the tile, and a tile split by real terrain has a low one:
//!
//! - `52_38` is the Blasted Lands / Swamp of Sorrows border at Nethergarde Keep. The plateau
//!   (z ≈ 130) and the marsh below (z ≈ 53) are two coherent halves at 32%/30% of the walkable
//!   surface, divided by one continuous ~80 yd escarpment, plus submerged basins at z ≈ −18.
//! - `48_31` is Stormwind City: streets and interiors hold 37% of the walkable surface, the rest is
//!   roofs, wall walkways, tower tops and the sewers — genuinely unreachable on foot.
//!
//! Three independent checks placed the cause in the terrain, not in `connect_ext_links`:
//! sub-tile seams are *cleaner* than plain interior (see
//! [`sub_tile_seams_do_not_cut_the_mesh`]); walkable coverage shows no dip near a seam; and the rate
//! of "both sides on-mesh at the same level, different components" collapses to ~0 as the sample
//! spacing shrinks below the erosion band (0.000% at 0.25 yd on `48_31`), which is the signature of
//! barriers with real thickness rather than missing links. Across all 44 maps the top component's
//! surface share falls smoothly with polygon count (99.5% under 5k polygons, 43% above 45k) because
//! polygon count *is* terrain complexity.
//!
//! So the threshold below is the tile-independent invariant instead: the corridor search routes
//! **exactly** the pairs whose endpoints share a connected component — no more (a path implies
//! connectivity) and no fewer (the node pool must not give up on a connected pair).
#![expect(
    clippy::disallowed_macros,
    clippy::cast_precision_loss,
    clippy::indexing_slicing,
    reason = "a real-data diagnostic reporting via eprintln over a coordinate sweep + probe vector"
)]

use std::path::{Path, PathBuf};

use nav_query::{PolyNavMesh, PolyRef};

const ADT_SIZE: f32 = 533.333_3;
/// Sweep resolution across one ADT (a `SWEEP`² grid of probe points).
const SWEEP: usize = 96;
/// A `hint_z` above any world geometry, so point location resolves the **top-most** walkable surface.
/// Probing at `z = 0` instead picks whichever stacked layer happens to sit nearest zero — the sewer
/// floor under Stormwind, the bed under swamp water — which is not where anything walks.
const TOP_HINT: f32 = 1.0e5;

/// Parses the `(x, y)` ADT key from a `<xx>_<yy>.navtile` path.
fn tile_key(path: &Path) -> Option<(i32, i32)> {
    let stem = path.file_stem()?.to_str()?;
    let (x, y) = stem.split_once('_')?;
    Some((x.parse().ok()?, y.parse().ok()?))
}

/// The tile the coverage/routing thresholds below are calibrated against: Elwynn Forest around
/// Goldshire — open, walkable, well-connected terrain, present in any complete extraction. The
/// thresholds are inherently tile-dependent (an ADT cut apart by water or cliffs has genuinely
/// unreachable pairs), so the default has to be a *fixed* tile rather than, say, whichever tile is
/// biggest: the biggest tile is the most geometrically fragmented one by construction, and it would
/// make the routing floor meaningless.
const DEFAULT_TILE: (&str, &str) = ("Azeroth", "49_31.navtile");

/// The `.navtile` to exercise: `OMANGOS_NAVTILE` when set, else [`DEFAULT_TILE`] from the
/// repository's own `data/nav` if it has been extracted.
///
/// The workspace root is found by walking up from this package — an integration test's working
/// directory is its *package* root (`crates/nav-query`), so a bare relative `"data/nav"` resolves to
/// `crates/nav-query/data/nav` and never exists.
fn real_tile() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("OMANGOS_NAVTILE") {
        return Some(PathBuf::from(explicit));
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|dir| dir.join("Cargo.toml").is_file() && dir.join("data/nav/rnav").is_dir())?
        .join("data/nav/rnav")
        .join(DEFAULT_TILE.0)
        .join(DEFAULT_TILE.1);
    path.is_file().then_some(path)
}

#[test]
fn loads_a_real_tile_with_consistent_point_location_and_height() {
    let Some(path) = real_tile() else {
        // Genuinely no artifacts anywhere (a fresh clone, CI without an extraction). Announce it —
        // this branch must never be mistaken for "the loader was verified".
        eprintln!(
            "SKIP {}: no data/nav/rnav/{}/{} under any ancestor of {}, and OMANGOS_NAVTILE unset. \
             NOTHING ABOUT THE NAV LOADER WAS VERIFIED BY THIS RUN. Build artifacts with \
             `extractor nav`, or point OMANGOS_NAVTILE at a generated .navtile.",
            module_path!(),
            DEFAULT_TILE.0,
            DEFAULT_TILE.1,
            env!("CARGO_MANIFEST_DIR"),
        );
        return;
    };
    eprintln!("exercising {}", path.display());
    let key = tile_key(&path).expect("navtile path is <xx>_<yy>.navtile");
    let bytes = std::fs::read(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    let mesh = PolyNavMesh::from_bytes(&bytes, key).expect("decode navmesh");
    eprintln!(
        "tile {key:?}: {} coarse polygons, {} cross-sub-tile seam links",
        mesh.poly_count(),
        mesh.ext_link_count()
    );
    assert!(
        mesh.poly_count() > 100,
        "a populated ADT should load a well-covered coarse graph, got {}",
        mesh.poly_count()
    );
    // A populated multi-sub-tile ADT stitches its 8×8 sub-tiles along their shared seams; without any
    // ext links the sub-tiles would be disconnected islands and no cross-sub-tile path could route.
    assert!(
        mesh.ext_link_count() > 50,
        "expected the sub-tiles to be stitched by edge overlap, got {} seam links",
        mesh.ext_link_count()
    );

    // The ADT's server-frame rectangle (both axes decrease with tile index; high corner at the tile).
    let hi_x = (32 - key.0) as f32 * ADT_SIZE;
    let hi_y = (32 - key.1) as f32 * ADT_SIZE;

    // Sweep the ADT: wherever point location reports a walkable footprint, the detail mesh must
    // resolve a height there (contains ⟹ height_at, the S1 self-consistency invariant).
    let (mut on_mesh, mut with_height) = (0u32, 0u32);
    for ix in 0..SWEEP {
        for iy in 0..SWEEP {
            let x = hi_x - (ix as f32 + 0.5) / SWEEP as f32 * ADT_SIZE;
            let y = hi_y - (iy as f32 + 0.5) / SWEEP as f32 * ADT_SIZE;
            if !mesh.contains((x, y, 0.0)) {
                continue;
            }
            on_mesh += 1;
            if mesh.height_at(x, y, 0.0).is_some() {
                with_height += 1;
            }
        }
    }
    eprintln!(
        "sweep: {on_mesh}/{} probes on-mesh, {with_height} with detail height",
        SWEEP * SWEEP
    );
    assert!(on_mesh > 200, "expected broad coverage, got {on_mesh}");
    // Nearly every walkable probe has detail height; a handful may fall in a detail-mesh sliver the
    // coarse footprint covers but the sub-triangulation just misses.
    assert!(
        with_height * 100 >= on_mesh * 98,
        "walkable points should resolve a height: {with_height}/{on_mesh}"
    );

    check_routing_matches_connectivity(&mesh, hi_x, hi_y);
}

/// Routes between probe points taken on the TOP-most walkable surface (each carrying its own height,
/// the way a real query arrives) and checks the results against the ground truth for "is there a
/// route at all" — the connected components of the coarse polygon link graph.
fn check_routing_matches_connectivity(mesh: &PolyNavMesh, hi_x: f32, hi_y: f32) {
    let mut pts: Vec<(f32, f32, f32)> = Vec::new();
    for ix in 0..SWEEP {
        for iy in 0..SWEEP {
            let x = hi_x - (ix as f32 + 0.5) / SWEEP as f32 * ADT_SIZE;
            let y = hi_y - (iy as f32 + 0.5) / SWEEP as f32 * ADT_SIZE;
            if let Some(z) = mesh.height_at(x, y, TOP_HINT) {
                pts.push((x, y, z));
            }
        }
    }
    let comp = components(mesh);
    let (mut pairs, mut routed, mut endpoint_ok, mut connected) = (0u32, 0u32, 0u32, 0u32);
    let mut connected_but_unrouted = 0u32;
    let start = std::time::Instant::now();
    for i in (0..pts.len()).step_by(7) {
        let a = pts[i];
        let b = pts[(i * 13 + 5) % pts.len()];
        let (Some(pa), Some(pb)) = (mesh.poly_at(a), mesh.poly_at(b)) else {
            continue;
        };
        pairs += 1;
        let same_component = comp[pa as usize] == comp[pb as usize];
        if same_component {
            connected += 1;
        }
        if let Some(path) = mesh.find_path(a, b) {
            routed += 1;
            let last = path[path.len() - 1];
            if (last.0 - b.0).hypot(last.1 - b.1) < 3.0 {
                endpoint_ok += 1;
            }
        } else if same_component {
            connected_but_unrouted += 1;
        }
        if pairs >= 400 {
            break;
        }
    }
    eprintln!(
        "paths: {pairs} pairs; walk-connected {connected}, routed {routed}, endpoint-ok \
         {endpoint_ok}/{routed} ({:?} total, {:?}/query)",
        start.elapsed(),
        start.elapsed() / pairs.max(1)
    );
    assert!(pairs > 50, "expected many on-mesh pairs, got {pairs}");
    // Anti-vacuity only. There is deliberately no *fraction* floor: on a tile shattered by real
    // terrain (Kalimdor `49_30` is 5/359) a low connected count is the correct answer, and demanding
    // otherwise is what made this test fail on Stormwind. The default tile routes 347/400.
    assert!(
        connected > 0,
        "no walk-connected pair in {pairs} — routing was never exercised"
    );
    // The invariant, and the reason there is no routable-fraction threshold (see the module docs):
    // the corridor search must succeed on EVERY pair whose endpoints share a connected component. A
    // shortfall means the bounded A* gave up on a route that exists — a node-pool or expansion bug,
    // the failure this test exists to catch — and is independent of how cut-up the tile's terrain is.
    assert_eq!(
        connected_but_unrouted, 0,
        "the corridor A* abandoned {connected_but_unrouted} walk-connected pairs of {connected}"
    );
    // The converse holds by construction (a corridor implies connectivity); assert it so a bogus
    // corridor across unlinked polygons cannot pass either.
    assert_eq!(
        routed, connected,
        "routed pairs must be exactly the walk-connected ones ({routed} vs {connected})"
    );
    assert_eq!(
        endpoint_ok, routed,
        "every returned path must terminate at its destination ({endpoint_ok}/{routed})"
    );
}

/// Connected components of the coarse polygon link graph: `component[p]` is the walk-reachability
/// class of polygon `p`. This is the ground truth a `find_path` result is checked against — a route
/// exists between two points exactly when their polygons share a class.
fn components(mesh: &PolyNavMesh) -> Vec<u32> {
    let mut comp = vec![u32::MAX; mesh.poly_count()];
    let mut next = 0u32;
    for seed in 0..mesh.poly_count() {
        if comp[seed] != u32::MAX {
            continue;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "polygon count per ADT is far below u32::MAX"
        )]
        let reachable = mesh.reachable_from(seed as PolyRef);
        for (p, hit) in reachable.iter().enumerate() {
            if *hit && comp[p] == u32::MAX {
                comp[p] = next;
            }
        }
        next += 1;
    }
    comp
}

/// Scans a straight line at constant `coord` (`axis` = `X` means a line of constant server x),
/// probing the top-most surface [`SEAM_PROBE`] yards either side of it. Returns
/// `(pairs, cut)`: how many probe pairs had both sides on-mesh **at the same level** — which the two
/// surfaces must therefore be walk-connected across — and how many of those were in different
/// components anyway.
fn scan_line(
    mesh: &PolyNavMesh,
    comp: &[u32],
    axis: Axis,
    coord: f32,
    lo: f32,
    hi: f32,
) -> (u32, u32) {
    let (mut pairs, mut cut) = (0u32, 0u32);
    let mut t = lo + 0.5;
    while t < hi {
        let (a, b) = match axis {
            Axis::X => ((coord + SEAM_PROBE, t), (coord - SEAM_PROBE, t)),
            Axis::Y => ((t, coord + SEAM_PROBE), (t, coord - SEAM_PROBE)),
        };
        t += 1.0;
        let (Some(za), Some(zb)) = (
            mesh.height_at(a.0, a.1, TOP_HINT),
            mesh.height_at(b.0, b.1, TOP_HINT),
        ) else {
            continue;
        };
        if (za - zb).abs() > SEAM_LEVEL {
            continue; // a step, a cliff lip or two stacked floors — not required to connect here.
        }
        let (Some(pa), Some(pb)) = (mesh.poly_at((a.0, a.1, za)), mesh.poly_at((b.0, b.1, zb)))
        else {
            continue;
        };
        pairs += 1;
        if comp[pa as usize] != comp[pb as usize] {
            cut += 1;
        }
    }
    (pairs, cut)
}

/// Which server axis is constant along a scan line.
#[derive(Clone, Copy)]
enum Axis {
    /// A line of constant server x.
    X,
    /// A line of constant server y.
    Y,
}

/// How far either side of a scan line to probe. Deliberately **narrower** than the ~0.6 yd band the
/// agent-radius erosion opens around any real obstacle: at a 0.5 yd separation no wall, cliff lip or
/// water edge can fit *between* the two probes, because the mesh would simply be absent at one of
/// them. Anything still reported as cut is therefore a continuous walkable surface with no link
/// across it — a missing link, which is exactly and only what this test is looking for.
///
/// This matters: at ±2 yd, `Azeroth 35_35` shows 6/755 cuts on one seam and 0/741 on the controls,
/// which reads like a stitching leak. Narrowing the probe to ±0.5 yd takes it to 0/1397 — the "cuts"
/// were a real wall that happens to run *along* that seam line. No sub-tile polygon straddles a seam
/// (each sub-tile is meshed independently and clipped to it), so at this separation essentially every
/// on-mesh pair here is a true cross-seam pair.
const SEAM_PROBE: f32 = 0.25;
/// Vertical tolerance for "these two probes are on the same walkable floor".
const SEAM_LEVEL: f32 = 0.5;
/// Sub-tiles per ADT side, matching `nav_build::SUBTILES_PER_ADT`; the internal seams sit at
/// `k * ADT_SIZE / SUBTILES_PER_ADT` from the tile's high corner, for `k` in `1..SUBTILES_PER_ADT`.
const SUBTILES_PER_ADT: usize = 4;

/// The independently-built sub-tile meshes must not leave a walkable surface cut in half along their
/// shared seams: `connect_ext_links` stitches them by edge overlap (ADR 0014, S2), and a T-junction
/// or height-slab bug there would show up as two surfaces that are on-mesh at the same level on
/// either side of a seam yet belong to different connected components.
///
/// Each seam line is paired with a control line half a sub-tile inward, which sees the same terrain
/// but crosses no seam — so a tile that is simply full of walls cannot make the seam number look bad
/// on its own. Combined with the sub-erosion probe separation ([`SEAM_PROBE`]), both come out at zero
/// on every real tile measured 2026-08-07, including the densest: Stormwind (`48_31`), Nethergarde
/// Keep (`52_38`), the 137k-polygon `AhnQiraj 49_28`. A broken stitch puts the seam rate in the tens
/// of percent while the control stays put, so the bound below has three orders of magnitude of
/// headroom over the noise and still catches the regression it exists for.
///
/// This is the test that would have caught the bug the low routing rates on dense ADTs were first
/// suspected to be. They were not that bug — see the module docs.
#[test]
fn sub_tile_seams_do_not_cut_the_mesh() {
    let Some(path) = real_tile() else {
        eprintln!(
            "SKIP {}: no nav artifacts (see the sibling test). NOTHING ABOUT SEAM STITCHING WAS \
             VERIFIED BY THIS RUN.",
            module_path!(),
        );
        return;
    };
    let key = tile_key(&path).expect("navtile path is <xx>_<yy>.navtile");
    let bytes = std::fs::read(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    let mesh = PolyNavMesh::from_bytes(&bytes, key).expect("decode navmesh");
    let comp = components(&mesh);
    let hi_x = (32 - key.0) as f32 * ADT_SIZE;
    let hi_y = (32 - key.1) as f32 * ADT_SIZE;
    let subtile = ADT_SIZE / SUBTILES_PER_ADT as f32;

    let (mut seam_pairs, mut seam_cut, mut ctrl_pairs, mut ctrl_cut) = (0u32, 0u32, 0u32, 0u32);
    for k in 1..SUBTILES_PER_ADT {
        let seam_x = hi_x - k as f32 * subtile;
        let seam_y = hi_y - k as f32 * subtile;
        for (axis, coord, lo, hi) in [
            (Axis::X, seam_x, hi_y - ADT_SIZE, hi_y),
            (Axis::Y, seam_y, hi_x - ADT_SIZE, hi_x),
        ] {
            let (p, c) = scan_line(&mesh, &comp, axis, coord, lo, hi);
            seam_pairs += p;
            seam_cut += c;
            // The control: the same line moved half a sub-tile inward, off any seam.
            let (p, c) = scan_line(&mesh, &comp, axis, coord - subtile / 2.0, lo, hi);
            ctrl_pairs += p;
            ctrl_cut += c;
        }
    }
    let rate = |cut: u32, pairs: u32| f64::from(cut) * 100.0 / f64::from(pairs.max(1));
    eprintln!(
        "tile {key:?}: seam lines {seam_cut}/{seam_pairs} cut ({:.2}%), control lines \
         {ctrl_cut}/{ctrl_pairs} cut ({:.2}%)",
        rate(seam_cut, seam_pairs),
        rate(ctrl_cut, ctrl_pairs),
    );
    // Anti-vacuity: the seams have to actually cross walkable surface for the rate to mean anything.
    // Kept low because a legitimately sparse tile (`Kalimdor 22_39`) puts only ~170 pairs on its
    // seams; the default tile puts 3009 there.
    assert!(
        seam_pairs > 100,
        "expected the seams to cross walkable surface, got {seam_pairs} probe pairs"
    );
    // Seams must be no worse than plain interior, and near-clean in absolute terms. Half a percent
    // of slack absorbs the odd genuinely-zero-thickness boundary (two surfaces meeting at a knife
    // edge) without coming close to what a stitching regression looks like.
    assert!(
        rate(seam_cut, seam_pairs) <= rate(ctrl_cut, ctrl_pairs) + 0.5,
        "sub-tile seams cut the mesh more than plain interior does — ext-link stitching is leaking: \
         seam {seam_cut}/{seam_pairs} vs control {ctrl_cut}/{ctrl_pairs}"
    );
    assert!(
        rate(seam_cut, seam_pairs) <= 0.5,
        "a continuous walkable surface must not be left unlinked across a sub-tile seam: \
         {seam_cut}/{seam_pairs} cut"
    );
}
