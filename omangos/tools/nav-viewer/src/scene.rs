//! CPU-side geometry extracted once from a [`nav::NavMap`]: the walkable surface as triangles (tagged
//! with the tile + polygon they came from, for picking and reachability), the ADT border and seam
//! segments, and the loaded bounding box the camera frames.
//!
//! Everything is in the **server frame** `(x north, y west, z up)` — the same coordinates the nav
//! queries speak, so a picked point feeds straight back into `find_path` / `reachable_from` with no
//! conversion. The renderer treats server coordinates as world coordinates with `+Z` up.

use std::path::Path;

use glam::Vec3;
use nav::NavMap;
use nav_geom::TriTag;
use nav_query::PolyRef;

/// One walkable detail triangle, tagged with the tile and coarse polygon it belongs to so a ray hit
/// can be turned into a reachability seed.
pub struct Tri {
    /// Server-frame corners.
    pub verts: [Vec3; 3],
    /// The ADT tile `(x, y)` this triangle lives in.
    pub tile: (i32, i32),
    /// The coarse polygon within that tile (index into its `PolyNavMesh`).
    pub poly: PolyRef,
}

/// One collision triangle from a tile's `.navbvh` (the geometry line of sight rays against): a
/// WMO wall, floor or ceiling, a doodad, or the terrain.
pub struct SolidTri {
    /// Server-frame corners, in the file's winding.
    pub verts: [Vec3; 3],
    pub tag: TriTag,
}

/// Whether the walkable surface's front is its counter-clockwise side (server frame, `+Z` up).
/// Measured on the extracted Deadmines navmesh: every one of its 238 027 walkable triangles is
/// counter-clockwise seen from above.
pub const NAV_FRONT_CCW: bool = true;
/// The same for the collision geometry. Measured on the extracted Deadmines `.navbvh`s: of the
/// level WMO triangles lying just under the walkable surface (its floors), 7 360 are
/// counter-clockwise from above and 626 clockwise — a floor's front faces up, into the room, so a
/// ceiling seen from above shows its back and backface culling hides it.
pub const SOLID_FRONT_CCW: bool = true;

/// What the viewport hides: back faces (a ceiling seen from above) and everything above a Z.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ViewFilter {
    /// Hide triangles whose back faces the camera.
    pub cull_back: bool,
    /// Hide everything above this Z.
    pub clip_z: Option<f32>,
}

impl ViewFilter {
    /// Whether the counter-clockwise side of triangle `verts` faces `eye`.
    #[must_use]
    pub fn ccw_faces(verts: [Vec3; 3], eye: Vec3) -> bool {
        let n = (verts[1] - verts[0]).cross(verts[2] - verts[0]);
        n.dot(eye - verts[0]) > 0.0
    }

    /// Whether point `hit` on triangle `verts` (front = counter-clockwise when `ccw_front`) is drawn
    /// for a camera at `eye`: the CPU twin of the pipeline's culling and the shader's clip, so a
    /// click never lands on something hidden.
    #[must_use]
    pub fn shows(self, verts: [Vec3; 3], ccw_front: bool, hit: Vec3, eye: Vec3) -> bool {
        let culled = self.cull_back && Self::ccw_faces(verts, eye) != ccw_front;
        let clipped = self.clip_z.is_some_and(|z| hit.z > z);
        !culled && !clipped
    }

    /// How many of `solids` show at least one corner for a camera at `eye` (what the headless
    /// probe reports).
    #[must_use]
    pub fn count_solids(self, solids: &[SolidTri], eye: Vec3) -> usize {
        solids
            .iter()
            .filter(|t| {
                t.verts
                    .iter()
                    .any(|&v| self.shows(t.verts, SOLID_FRONT_CCW, v, eye))
            })
            .count()
    }
}

/// Reads the collision triangles of every tile in `tiles` from `nav_dir`'s `.navbvh` artifacts
/// (a tile without one has none).
#[must_use]
pub fn load_solids(
    nav_dir: &Path,
    map_name: &str,
    tiles: impl IntoIterator<Item = (i32, i32)>,
) -> Vec<SolidTri> {
    let mut out = Vec::new();
    for key in tiles {
        let path = nav_build::tile_path(nav_dir, map_name, key, nav_build::TileArtifact::Bvh);
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let data = match nav_build::decode_collision(&bytes) {
            Ok(data) => data,
            Err(err) => {
                tracing::warn!(?key, %err, "unreadable .navbvh; its collision geometry is not drawn");
                continue;
            }
        };
        let vert = |i: u32| {
            data.verts
                .get(i as usize)
                .map(|v| Vec3::new(v[0], v[1], v[2]))
        };
        for (tri, &tag) in data.tris.iter().zip(&data.tags) {
            if let (Some(a), Some(b), Some(c)) = (vert(tri[0]), vert(tri[1]), vert(tri[2])) {
                out.push(SolidTri {
                    verts: [a, b, c],
                    tag: TriTag::from_bits(tag),
                });
            }
        }
    }
    out
}

/// The interleaved `[pos.xyz, color.rgb]` vertex array for the collision geometry, coloured by
/// kind: indoor WMO slate, outdoor WMO grey, doodads brown, terrain olive.
#[must_use]
pub fn solid_vertex_data(solids: &[SolidTri]) -> Vec<f32> {
    let mut out = Vec::with_capacity(solids.len() * 3 * 6);
    for t in solids {
        let color = if t.tag.is_m2() {
            [0.45, 0.36, 0.28]
        } else if t.tag.is_terrain() {
            [0.36, 0.40, 0.27]
        } else if t.tag.is_indoor() {
            [0.40, 0.43, 0.52]
        } else {
            [0.47, 0.47, 0.47]
        };
        for v in t.verts {
            out.extend_from_slice(&[v.x, v.y, v.z, color[0], color[1], color[2]]);
        }
    }
    out
}

/// How the surface is coloured.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    /// By Recast area id (walkable vs. special areas).
    Area,
    /// By absolute Z height (a blue→red ramp), to read vertical relief and spot under-floor polys.
    Height,
    /// By reachability from the last-picked seed polygon (green = reachable, red = island).
    Reachability,
}

/// The extracted, owned geometry for one loaded region.
pub struct Scene {
    /// Every walkable triangle (picking + recolour source).
    pub tris: Vec<Tri>,
    /// ADT perimeter / hole edges as server-frame segments.
    pub border: Vec<[Vec3; 2]>,
    /// Cross-sub-tile seam portals as server-frame segments.
    pub seams: Vec<[Vec3; 2]>,
    /// Loaded bounding box.
    pub aabb_min: Vec3,
    pub aabb_max: Vec3,
    /// Min/max Z, cached for the height colour ramp.
    pub z_min: f32,
    pub z_max: f32,
}

impl Scene {
    /// Pulls the surface, border edges and seam portals out of every resident tile of `nav`.
    #[must_use]
    pub fn extract(nav: &NavMap) -> Self {
        let mut tris = Vec::new();
        let mut border = Vec::new();
        let mut seams = Vec::new();
        let (mut aabb_min, mut aabb_max) =
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));

        for (tile, mesh) in nav.debug_resident_tiles() {
            for t in mesh.debug_surface() {
                for v in t.verts {
                    aabb_min = aabb_min.min(v);
                    aabb_max = aabb_max.max(v);
                }
                tris.push(Tri {
                    verts: t.verts,
                    tile,
                    poly: t.poly,
                });
            }
            border.extend(mesh.debug_border_edges());
            seams.extend(mesh.debug_seam_portals());
        }

        // A region with no nav data leaves the AABB inverted; collapse it to the origin so the camera
        // math stays finite.
        if !aabb_min.is_finite() {
            aabb_min = Vec3::ZERO;
            aabb_max = Vec3::ZERO;
        }
        Scene {
            tris,
            border,
            seams,
            aabb_min,
            aabb_max,
            z_min: aabb_min.z,
            z_max: aabb_max.z,
        }
    }

    /// The centre of the loaded box.
    #[must_use]
    pub fn center(&self) -> Vec3 {
        (self.aabb_min + self.aabb_max) * 0.5
    }

    /// The bounding-sphere radius of the loaded box (>=1 so the camera never degenerates).
    #[must_use]
    pub fn radius(&self) -> f32 {
        ((self.aabb_max - self.aabb_min) * 0.5).length().max(1.0)
    }

    /// Builds the interleaved `[pos.xyz, color.rgb]` vertex array for the current colour `mode`.
    /// `reach` is the per-triangle reachability flag used only in [`ColorMode::Reachability`];
    /// `None` there paints everything the neutral "no seed" grey.
    #[must_use]
    pub fn vertex_data(&self, mode: ColorMode, reach: Option<&[bool]>) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.tris.len() * 3 * 6);
        for (i, t) in self.tris.iter().enumerate() {
            let color = match mode {
                ColorMode::Area => area_color(t.poly),
                ColorMode::Height => {
                    let z = (t.verts[0].z + t.verts[1].z + t.verts[2].z) / 3.0;
                    height_color(z, self.z_min, self.z_max)
                }
                ColorMode::Reachability => match reach {
                    None => [0.55, 0.55, 0.6],
                    Some(mask) => {
                        if mask.get(i).copied().unwrap_or(false) {
                            [0.2, 0.75, 0.3]
                        } else {
                            [0.8, 0.25, 0.22]
                        }
                    }
                },
            };
            for v in t.verts {
                out.extend_from_slice(&[v.x, v.y, v.z, color[0], color[1], color[2]]);
            }
        }
        out
    }
}

/// A stable pseudo-random pastel keyed on the polygon id, so adjacent polygons read as distinct
/// facets under the area colour mode without needing a real area→colour table.
#[expect(
    clippy::cast_precision_loss,
    reason = "only the top 24 hash bits are used — exactly representable in f32"
)]
fn area_color(poly: PolyRef) -> [f32; 3] {
    // A cheap integer hash → hue; kept deterministic (no RNG) so a polygon keeps its colour.
    let h = poly.wrapping_mul(2_654_435_761);
    let hue = (h >> 8) as f32 / 16_777_216.0; // 0..1 from the top 24 bits
    hsv(hue, 0.45, 0.85)
}

/// Blue (low) → cyan → green → yellow → red (high) over `[lo, hi]`.
fn height_color(z: f32, lo: f32, hi: f32) -> [f32; 3] {
    let t = if hi > lo {
        ((z - lo) / (hi - lo)).clamp(0.0, 1.0)
    } else {
        0.5
    };
    hsv((1.0 - t) * 0.66, 0.7, 0.9)
}

/// Minimal HSV→RGB (all in `0..1`).
#[expect(
    clippy::many_single_char_names,
    reason = "h/s/v and the i/f/p/q/t sector terms are the canonical HSV→RGB names"
)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the sector index is 0..6 by construction"
)]
fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let i = (h * 6.0).floor();
    let f = h * 6.0 - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match (i as i32).rem_euclid(6) {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}
