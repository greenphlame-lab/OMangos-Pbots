//! Cross-sub-tile stitching: a terrain surface spanning several 2×2-chunk sub-tiles must generate
//! multiple sub-meshes, and paths between points in *different* sub-tiles must cross the seams.
//!
//! This is the decisive check for the Detour-style ext-link design (ADR 0014): each sub-tile is an
//! independent coarse-polygon mesh, so a cross-sub-tile path exists only if `connect_ext_links`
//! stitched them by edge overlap; a found, endpoint-reaching path proves the crossing works. The
//! surface is gently sloped (not flat) so the surface-hugging `find_path_smooth` inserts intermediate
//! points rather than collapsing to a single endpoint. Synthetic (no client data), so it runs by
//! default.
#![expect(
    clippy::indexing_slicing,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "test builds a known-shape synthetic grid and asserts over its own probes"
)]

use glam::Vec3;
use nav_geom::{CollisionTile, TriTag};
use nav_query::NavMesh;

/// Tile (32, 32) has its high corner at world origin, so server x,y in (-533.33, 0].
const ADT: (i32, i32) = (32, 32);

/// A gently rolling height so triangle normals tilt (exercising the surface-hugging smooth path);
/// small enough to stay well under the 50° walkable slope.
fn terrain_z(x: f32, y: f32) -> f32 {
    1.5 * (x * 0.06).sin() + 1.5 * (y * 0.06).sin()
}

/// Builds a terrain surface over the given server-space rectangle, at `step`-yard quads, wound so
/// the triangle normals face up (walkable).
fn terrain(x0: f32, x1: f32, y0: f32, y1: f32, step: f32) -> CollisionTile {
    let mut tile = CollisionTile::empty(ADT);
    let nx = ((x1 - x0) / step).round() as i32;
    let ny = ((y1 - y0) / step).round() as i32;
    let v = |x: f32, y: f32| Vec3::new(x, y, terrain_z(x, y));
    for i in 0..nx {
        for j in 0..ny {
            let x = x0 + i as f32 * step;
            let y = y0 + j as f32 * step;
            // CCW from above → +z normal → maps to Recast +y (up) → walkable.
            tile.push_triangle(
                v(x, y),
                v(x + step, y),
                v(x + step, y + step),
                TriTag::TERRAIN,
            );
            tile.push_triangle(
                v(x, y),
                v(x + step, y + step),
                v(x, y + step),
                TriTag::TERRAIN,
            );
        }
    }
    tile
}

#[test]
fn path_crosses_sub_tile_seams() {
    // A surface wide enough to span sub-tiles in both axes (seams at x = -66.67, -133.3; y = -66.67).
    let tile = terrain(-200.0, -6.0, -140.0, -6.0, 4.0);
    let mesh_tile = nav_build::generate_navmesh(&tile, &nav_build::TileBuildConfig::default())
        .expect("generate navmesh");
    assert!(
        mesh_tile.subtile_count() >= 4,
        "a surface spanning ~3×2 sub-tiles should yield several sub-meshes, got {}",
        mesh_tile.subtile_count()
    );

    let nav = NavMesh::from_tile(mesh_tile, ADT);

    // Endpoints in different sub-tiles along both axes (sx 2→0 and sy 1→0): a found path must cross
    // an x-seam and a y-seam. Placed at sub-tile centres, comfortably on-mesh.
    let from = (-166.0, -100.0, terrain_z(-166.0, -100.0) + 0.5);
    let to = (-33.0, -33.0, terrain_z(-33.0, -33.0) + 0.5);
    assert!(nav.contains(from), "start must be on the mesh");
    assert!(nav.contains(to), "end must be on the mesh");

    // Sparse path: exists only if the portal graph connects the sub-tiles; must reach the destination.
    let path = nav
        .find_path(from, to)
        .expect("the portal graph must route across sub-tile seams");
    let last = *path.last().expect("non-empty path");
    let reached = (last.0 - to.0).hypot(last.1 - to.1);
    assert!(
        reached < 5.0,
        "path must reach the destination, off by {reached:.2} yd"
    );

    // Dense surface-hugging path across the seams: continuous (no single step jumps a whole
    // sub-tile, which would betray a disconnect papered over by a straight-leg).
    let dense = nav
        .find_path_smooth(from, to)
        .expect("smooth path across seams");
    assert!(dense.len() >= 2, "smooth path should have interior points");
    for w in dense.windows(2) {
        let d = (w[0].0 - w[1].0).hypot(w[0].1 - w[1].1);
        assert!(
            d < 60.0,
            "dense path has a {d:.1} yd gap — seam not connected"
        );
    }

    // Heights resolve across sub-tiles and track the terrain surface.
    let (hx, hy) = (-100.0, -80.0);
    let h = nav
        .height_at(hx, hy, terrain_z(hx, hy))
        .expect("height on the surface");
    let err = (h - terrain_z(hx, hy)).abs();
    assert!(
        err < 1.5,
        "sub-tile height should track terrain, off by {err:.2} yd"
    );
}
