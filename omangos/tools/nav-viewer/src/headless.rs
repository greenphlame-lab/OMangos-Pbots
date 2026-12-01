//! A windowless smoke probe (`--headless`): loads a region, extracts the scene, and exercises the
//! exact queries the GUI drives — `reachable_from`, `height_at`, `find_path` / `find_path_smooth` —
//! logging the results. It needs no GPU or display, so it doubles as a CI-able sanity check that the
//! debug accessors and the nav facade agree on real artifacts.

use std::path::Path;

use anyhow::{Context, Result};
use nav::NavMap;
use nav_query::PolyNavMesh;

use crate::scene::Scene;

/// Probes one game-object model's navmesh — a transport deck or an elevator car, `display_id`'s
/// `gameobjects/go<display>.navtile` under `nav_dir` — in the model's own frame, the frame a
/// passenger's path is asked in: its walkable surface, its largest connected walkable area (the main
/// deck of a ship, the floor of a car), and a path between that area's two surface points farthest
/// apart along the model's long axis.
///
/// # Errors
/// Fails when the artifact is missing or unreadable.
pub fn probe_model(nav_dir: &Path, display_id: u32) -> Result<()> {
    let path = nav_build::model_navmesh_path(nav_dir, display_id);
    let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let mesh = PolyNavMesh::from_model_bytes(&bytes)
        .with_context(|| format!("decoding {}", path.display()))?;
    let surface = mesh.debug_surface();
    tracing::info!(
        display_id,
        polygons = mesh.poly_count(),
        triangles = surface.len(),
        "model navmesh loaded"
    );
    // The largest connected component, by polygon count.
    let mut best: Option<Vec<bool>> = None;
    for seed in surface.iter().map(|t| t.poly) {
        if best
            .as_ref()
            .is_some_and(|mask| mask.get(seed as usize) == Some(&true))
        {
            continue;
        }
        let mask = mesh.reachable_from(seed);
        let count = |m: &Vec<bool>| m.iter().filter(|&&b| b).count();
        if best.as_ref().is_none_or(|b| count(&mask) > count(b)) {
            best = Some(mask);
        }
    }
    let Some(component) = best else {
        tracing::warn!(display_id, "model navmesh has no walkable surface");
        return Ok(());
    };
    let centroids: Vec<(f32, f32, f32)> = surface
        .iter()
        .filter(|t| component.get(t.poly as usize) == Some(&true))
        .map(|t| {
            let c = (t.verts[0] + t.verts[1] + t.verts[2]) / 3.0;
            (c.x, c.y, c.z)
        })
        .collect();
    tracing::info!(
        polygons = component.iter().filter(|&&b| b).count(),
        "largest connected walkable area"
    );
    let (Some(lo), Some(hi)) = (
        centroids.iter().copied().min_by(|a, b| a.0.total_cmp(&b.0)),
        centroids.iter().copied().max_by(|a, b| a.0.total_cmp(&b.0)),
    ) else {
        return Ok(());
    };
    let path = mesh.find_path_smooth(lo, hi);
    let z_span = path.as_ref().map(|p| {
        p.iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), q| {
                (a.min(q.2), b.max(q.2))
            })
    });
    tracing::info!(
        from = ?lo,
        to = ?hi,
        points = ?path.as_ref().map(Vec::len),
        ?z_span,
        "find_path_smooth across the largest area"
    );
    Ok(())
}

/// What one headless overlay frame drew.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayStats {
    /// Snapshots carrying a spatial section.
    pub bots: usize,
    /// World-space primitives built.
    pub prims: usize,
    /// Screen-space shapes that landed in front of the camera.
    pub shapes: usize,
    /// Labels that landed in front of the camera.
    pub labels: usize,
}

/// The viewport the headless overlay frame is projected into (the GUI's default window size).
const HEADLESS_VIEWPORT: (f32, f32) = (1280.0, 820.0);

/// Renders one live-overlay frame (design D32) from recorded `snapshots` — the GUI's exact
/// build → project path, minus the GPU: the camera frames every bot, and the frame must draw.
///
/// # Errors
/// Fails when no snapshot carries a spatial section, or when nothing projects onto the viewport.
pub fn render_overlay(snapshots: &[admin_proto::v1::BotBrainSnapshot]) -> Result<OverlayStats> {
    use crate::overlay;
    let refs: Vec<&admin_proto::v1::BotBrainSnapshot> = snapshots.iter().collect();
    let (center, radius) = overlay::bounds(&refs)
        .context("no snapshot in the fixture carries a spatial section (BotSection::Spatial)")?;
    let camera = crate::camera::FlyCamera::framing(center, radius);
    let prims = overlay::build(
        &refs,
        refs.first().map(|s| s.handle),
        overlay::Options::default(),
    );
    let rect = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(HEADLESS_VIEWPORT.0, HEADLESS_VIEWPORT.1),
    );
    let frame = overlay::project(&prims, &camera, rect);
    let stats = OverlayStats {
        bots: refs.iter().filter(|s| s.spatial.is_some()).count(),
        prims: prims.len(),
        shapes: frame.shapes.len(),
        labels: frame.labels.len(),
    };
    tracing::info!(?stats, ?center, radius, "headless overlay frame");
    anyhow::ensure!(stats.shapes > 0, "the overlay frame drew nothing");
    Ok(stats)
}

/// What one headless route-overlay frame drew (`--route --headless`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteStats {
    pub packs: usize,
    /// Packs the plan clears.
    pub cleared: usize,
    pub bosses: usize,
    pub path_points: usize,
    /// Packs carrying an authored-override or edit label.
    pub labelled: usize,
    /// World-space primitives built.
    pub prims: usize,
    /// Screen-space shapes / labels that landed in front of the camera.
    pub shapes: usize,
    pub labels: usize,
    /// Collision triangles loaded, drawn with backface culling from the framing camera, and drawn
    /// under a height clip halfway up the loaded geometry.
    pub solids: usize,
    pub solids_culled_view: usize,
    pub solids_clipped_view: usize,
}

/// Renders one route-overlay frame — the GUI's exact model → prims → project path, minus the GPU —
/// with the camera framing the route, and counts what the view filters leave of `solids`.
///
/// # Errors
/// Fails when the route has no packs or the frame draws nothing.
pub fn render_route(
    editor: &crate::route::RouteEditor,
    solids: &[crate::scene::SolidTri],
) -> Result<RouteStats> {
    use crate::route;
    use crate::scene::ViewFilter;
    let model = editor.overlay();
    anyhow::ensure!(!model.packs.is_empty(), "the route has no packs");
    let (center, radius) = route::bounds(&model);
    let camera = crate::camera::FlyCamera::framing(center, radius);
    let prims = route::prims(&model, Some(0), route::DrawOptions::default());
    let rect = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(HEADLESS_VIEWPORT.0, HEADLESS_VIEWPORT.1),
    );
    let frame = crate::overlay::project(&prims, &camera, rect);
    let (z_lo, z_hi) = solids
        .iter()
        .flat_map(|t| t.verts)
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
            (lo.min(v.z), hi.max(v.z))
        });
    let stats = RouteStats {
        packs: model.packs.len(),
        cleared: model.packs.iter().filter(|p| p.status.cleared()).count(),
        bosses: model.packs.iter().filter(|p| p.boss.is_some()).count(),
        path_points: model.path.len(),
        labelled: model.packs.iter().filter(|p| !p.labels.is_empty()).count(),
        prims: prims.len(),
        shapes: frame.shapes.len(),
        labels: frame.labels.len(),
        solids: solids.len(),
        solids_culled_view: ViewFilter {
            cull_back: true,
            clip_z: None,
        }
        .count_solids(solids, camera.pos),
        solids_clipped_view: ViewFilter {
            cull_back: false,
            clip_z: Some(f32::midpoint(z_lo, z_hi)),
        }
        .count_solids(solids, camera.pos),
    };
    tracing::info!(
        ?stats,
        path_from_file = model.path_from_file,
        stale_edits = editor.stale.len(),
        "headless route frame"
    );
    anyhow::ensure!(stats.shapes > 0, "the route frame drew nothing");
    Ok(stats)
}

/// Runs the probe against the already-loaded `nav` and extracted `scene`.
pub fn probe(nav: &mut NavMap, scene: &Scene) {
    tracing::info!(
        triangles = scene.tris.len(),
        border = scene.border.len(),
        seams = scene.seams.len(),
        "scene extracted"
    );
    let Some(first) = scene.tris.first() else {
        tracing::warn!("no triangles loaded — nothing to probe");
        return;
    };

    // A guaranteed on-mesh point: the centroid of a real detail triangle.
    let centroid = (first.verts[0] + first.verts[1] + first.verts[2]) / 3.0;
    let seed = (centroid.x, centroid.y, centroid.z);
    tracing::info!(?seed, tile = ?first.tile, "seed on-mesh point");

    // Reachability flood from the seed's polygon — the GUI's "Reach" colouring in numbers.
    if let Some((_, mesh)) = nav.debug_resident_tiles().find(|(k, _)| *k == first.tile)
        && let Some(poly) = mesh.poly_at(seed)
    {
        let mask = mesh.reachable_from(poly);
        let reachable = mask.iter().filter(|&&b| b).count();
        tracing::info!(
            reachable,
            total = mask.len(),
            "reachable_from seed polygon (intra-tile)"
        );
    }

    tracing::info!(height = ?nav.height_at(seed.0, seed.1, seed.2), "height_at seed");

    // Sample find_path to on-mesh targets at growing radii — the core "can it route" question.
    for radius in [30.0_f32, 120.0, 400.0] {
        let Some(target) = nav.random_point_around(seed, radius) else {
            tracing::info!(radius, "no on-mesh target sampled");
            continue;
        };
        let path = nav.find_path(seed, target).map(|p| p.len());
        let smooth = nav.find_path_smooth(seed, target).map(|p| p.len());
        tracing::info!(radius, ?target, ?path, ?smooth, "find_path sample");
    }
}

#[cfg(test)]
mod tests {
    /// The checked-in fixture CI renders with `nav-viewer --headless --fixture …` is exactly the
    /// in-code [`crate::overlay::tests::fixture`]. Re-bless after changing either with
    /// `NAV_VIEWER_BLESS=1 cargo nextest run -p nav-viewer checked_in`.
    #[test]
    fn the_checked_in_fixture_matches_and_renders() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/live-overlay.pb");
        let snaps = crate::overlay::tests::fixture();
        if std::env::var("NAV_VIEWER_BLESS").is_ok() {
            let refs: Vec<_> = snaps.iter().collect();
            crate::fixture::save(&path, &refs).expect("fixture blessed");
        }
        let loaded = crate::fixture::load(&path).expect("the checked-in fixture loads");
        assert_eq!(
            loaded, snaps,
            "stale fixture — re-bless it (see the doc comment)"
        );
        super::render_overlay(&loaded).expect("the checked-in fixture draws");
    }

    /// A floor at Z 0 (front up) and a ceiling over it at Z 5 (front down), wound the way the
    /// extracted collision geometry is.
    fn room() -> Vec<crate::scene::SolidTri> {
        use glam::Vec3;
        let tri = |verts| crate::scene::SolidTri {
            verts,
            tag: nav_geom::TriTag::WMO.indoor(),
        };
        let (a, b, c) = (
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(50.0, 0.0, 0.0),
            Vec3::new(0.0, 50.0, 0.0),
        );
        let up = Vec3::Z * 5.0;
        vec![tri([a, b, c]), tri([a + up, c + up, b + up])]
    }

    #[test]
    fn a_route_renders_a_headless_frame_and_the_view_filters_hide_the_ceiling() {
        let editor = crate::route::RouteEditor::new(
            playerbot::dungeon_route::parse(crate::route::tests::ROUTE).expect("valid route"),
            crate::route::tests::authored(),
            Vec::new(),
            std::path::PathBuf::new(),
            std::path::PathBuf::new(),
        );
        let stats = super::render_route(&editor, &room()).expect("the frame draws");
        assert_eq!(stats.packs, 4);
        assert_eq!(stats.cleared, 2);
        assert_eq!(stats.bosses, 2);
        assert_eq!(stats.path_points, 3);
        assert_eq!(stats.labelled, 3, "packs 1, 3 and 4 carry override labels");
        assert!(stats.shapes >= 10, "{stats:?}");
        assert!(stats.labels >= 4, "{stats:?}");
        assert_eq!(stats.solids, 2);
        assert_eq!(
            stats.solids_culled_view, 1,
            "from above, the ceiling shows its back"
        );
        assert_eq!(
            stats.solids_clipped_view, 1,
            "a clip halfway up hides the ceiling"
        );
    }

    #[test]
    fn a_recorded_fixture_renders_a_headless_overlay_frame() {
        let snaps = crate::overlay::tests::fixture();
        let refs: Vec<_> = snaps.iter().collect();
        let dir = std::env::temp_dir().join(format!("nav-viewer-fixture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("bots.pb");
        crate::fixture::save(&path, &refs).expect("fixture written");
        let loaded = crate::fixture::load(&path).expect("fixture read");
        std::fs::remove_dir_all(&dir).expect("temp dir removed");

        let stats = super::render_overlay(&loaded).expect("the frame draws");
        assert_eq!(stats.bots, 2);
        assert!(stats.shapes >= 10, "{stats:?}");
        assert!(stats.labels >= 2, "{stats:?}");

        let mut bare = loaded;
        for snap in &mut bare {
            snap.spatial = None;
        }
        assert!(
            super::render_overlay(&bare).is_err(),
            "a fixture without the spatial section is rejected"
        );
    }
}
