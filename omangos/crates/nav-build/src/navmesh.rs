//! Navmesh generation: a tile's collision geometry → per-sub-tile `rerecast` polygon + detail
//! navmeshes, and the `.navtile` on-disk format that carries them to the runtime (where the query
//! layer joins the sub-tiles with a portal graph).
//!
//! **Sub-tiling.** The reference generator voxelizes each ADT in 80-cell tiles and merges them into
//! one Detour tile. We voxelize each ADT as a 4×4 grid of 133.33 yd sub-tiles (500 cells + a border
//! each), which keeps every heightfield small and produces per-sub-tile meshes the query layer joins
//! via a portal graph (ADR 0013).
//!
//! rerecast is Recast-convention (Y is up); our geometry is the server frame (Z up). We apply
//! namigator's `VertexToRecast` swap `(x, y, z) → (-y, z, -x)` on the way in, so the generated
//! navmesh is in Recast space — the query layer (`nav-query`'s `poly_mesh`) maps it back to the
//! server frame at load.
//!
//! The Recast parameters are the reference generator's: its default config at `BASE_UNIT_DIM`
//! cells, overridden per map and per tile by its JSON config ([`crate::GeneratorConfig`]). The
//! per-sub-tile heightfield AABB is expanded by the border on each side and clipped back via Recast's
//! `border_size` mechanism, so the kept walkable area reaches the exact sub-tile boundary (no seam
//! erosion) and adjacent sub-tiles meet along a common seam line the portal graph samples.
//!
//! upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::buildMoveMapTile` +
//! `MapBuilder::buildCommonTile`

use std::collections::HashMap;

use glam::{UVec3, Vec3, Vec3A};
use rerecast::{
    Aabb3d, AreaType, BuildContoursFlags, Config, DetailNavmesh, HeightfieldBuilder,
    PolygonNavmesh, TriMesh,
};

use nav_geom::{ADT_SIZE, CollisionTile, GameObjectMesh, NavLiquid};

use crate::{
    BASE_UNIT_DIM, BuildError, NAV_FORMAT_MAGIC, NAV_FORMAT_VERSION, TileBuildConfig,
    VERTEX_PER_TILE,
};

/// Discriminates a navmesh (`.navtile`) payload.
const KIND_NAVMESH: u8 = 2;
/// magic(4) + version(2) + kind(1) + pad(1).
const HEADER_LEN: usize = 8;

/// The terrain agent's climb in yards under the default config (`walkableClimb` 4 cells of
/// `BASE_UNIT_DIM`): the height difference a path end's polygon search forgives over a polygon.
/// upstream(dep): Detour `dtMeshHeader::walkableClimb`, read by `findNearestPoly`; written by
/// classic/contrib/mmap/src/MapBuilder.cpp `buildMoveMapTile` (`params.walkableClimb`)
pub const TERRAIN_AGENT_CLIMB: f32 = BASE_UNIT_DIM * 4.0;

/// Sub-tiles per ADT side. The query layer uses this to place sub-tiles and locate points.
pub const SUBTILES_PER_ADT: u8 = 4;
/// One sub-tile is `ADT_SIZE / 4` yards on a side. Shared with the query layer so its reconstructed
/// seam coordinates match generation exactly.
pub const SUBTILE_SIZE: f32 = ADT_SIZE / SUBTILES_PER_ADT as f32;
/// Inner cell resolution of one sub-tile: `SUBTILE_SIZE / BASE_UNIT_DIM` (500).
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a sub-tile is 500 cells, far inside u16"
)]
const SUBTILE_VOXELS: u16 = (SUBTILE_SIZE / BASE_UNIT_DIM + 0.5) as u16;

/// One generated sub-tile navmesh: the polygon mesh (pathing topology) plus the detail mesh (accurate
/// within-polygon height), both in Recast space, tagged with the sub-tile's grid position within its
/// ADT so the query layer can place and stitch it.
pub struct SubMesh {
    /// The sub-tile position `(sub_x, sub_y)` in the `0..SUBTILES_PER_ADT` grid.
    pub sub: (u8, u8),
    /// The polygon navmesh (coarse walkable polygons).
    pub poly: PolygonNavmesh,
    /// The detail mesh (sub-triangulated height within each polygon).
    pub detail: DetailNavmesh,
}

/// A generated navmesh tile: the sub-tile navmeshes covering one ADT.
pub struct NavmeshTile {
    /// The non-empty sub-tile navmeshes (empty sub-tiles — open water / off-map — are omitted).
    pub submeshes: Vec<SubMesh>,
}

impl NavmeshTile {
    /// The total number of walkable polygons across all sub-tiles — a coverage proxy.
    #[must_use]
    pub fn polygon_count(&self) -> usize {
        self.submeshes.iter().map(|s| s.poly.polygon_count()).sum()
    }

    /// The number of non-empty sub-tiles.
    #[must_use]
    pub fn subtile_count(&self) -> usize {
        self.submeshes.len()
    }
}

/// Generates the navmesh for one tile's collision geometry, one sub-tile at a time, under the
/// tile's generator config ([`crate::GeneratorConfig::tile_config`]).
///
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::buildMoveMapTile`
/// (`config = getTileConfig(mapID, tileX, tileY)`)
///
/// # Errors
/// Returns [`BuildError::Generate`] if the geometry is empty or no sub-tile produced a navmesh.
pub fn generate_navmesh(
    tile: &CollisionTile,
    config: &TileBuildConfig,
) -> Result<NavmeshTile, BuildError> {
    let liquid = tile.liquid_surface();
    if tile.tris.is_empty() && liquid.is_empty() {
        return Err(fail("tile has no collision geometry"));
    }

    // The ADT's high corner in server coordinates (both axes decrease with tile/sub-tile index).
    #[expect(
        clippy::cast_precision_loss,
        reason = "ADT tile indices are small integers (0..=63), exactly representable in f32"
    )]
    let origin_x = (32 - tile.tile.0) as f32 * ADT_SIZE;
    #[expect(
        clippy::cast_precision_loss,
        reason = "ADT tile indices are small integers (0..=63), exactly representable in f32"
    )]
    let origin_y = (32 - tile.tile.1) as f32 * ADT_SIZE;

    let mut submeshes = Vec::new();
    for sx in 0..SUBTILES_PER_ADT {
        for sy in 0..SUBTILES_PER_ADT {
            if let Some(sub) = build_subtile(tile, &liquid, config, origin_x, origin_y, sx, sy) {
                submeshes.push(sub);
            }
        }
    }
    if submeshes.is_empty() {
        return Err(fail("tile has no walkable (terrain/WMO) geometry"));
    }
    Ok(NavmeshTile { submeshes })
}

/// Builds one sub-tile's navmesh, or `None` when it has no walkable geometry or generation fails
/// (the tile then keeps line-of-sight only for that patch — the same degrade as a failed whole tile).
#[expect(
    clippy::similar_names,
    reason = "x/y × lo/hi bound names are the natural, unambiguous naming for a rectangle"
)]
fn build_subtile(
    tile: &CollisionTile,
    liquid: &[([Vec3; 3], NavLiquid)],
    config: &TileBuildConfig,
    origin_x: f32,
    origin_y: f32,
    sx: u8,
    sy: u8,
) -> Option<SubMesh> {
    // Inner (kept) sub-tile bounds in the server frame.
    let inner_x_hi = origin_x - f32::from(sx) * SUBTILE_SIZE;
    let inner_x_lo = inner_x_hi - SUBTILE_SIZE;
    let inner_y_hi = origin_y - f32::from(sy) * SUBTILE_SIZE;
    let inner_y_lo = inner_y_hi - SUBTILE_SIZE;
    // Selection bounds: the inner rect grown by the border band so geometry straddling the seam is
    // voxelized into the border (then clipped back by Recast's `border_size`).
    let pad = f32::from(config.border_size) * BASE_UNIT_DIM;
    let sel_x = (inner_x_lo - pad, inner_x_hi + pad);
    let sel_y = (inner_y_lo - pad, inner_y_hi + pad);

    // Select terrain/WMO triangles overlapping the expanded sub-tile in server XY; re-index them to a
    // compact Recast-space trimesh. M2 doodads are excluded from the walkable surface (their small,
    // cluttered tops otherwise produce degenerate walkable slivers that abort contour triangulation).
    let mut remap: HashMap<u32, u32> = HashMap::new();
    let mut vertices: Vec<Vec3A> = Vec::new();
    let mut indices: Vec<UVec3> = Vec::new();
    let mut z_lo = f32::INFINITY;
    let mut z_hi = f32::NEG_INFINITY;
    for (tri, tag) in tile.tris.iter().zip(&tile.tags) {
        if tag.is_m2() {
            continue;
        }
        let vs = [vert(tile, tri[0]), vert(tile, tri[1]), vert(tile, tri[2])];
        let (tx_lo, tx_hi) = min_max(vs[0].x, vs[1].x, vs[2].x);
        let (ty_lo, ty_hi) = min_max(vs[0].y, vs[1].y, vs[2].y);
        if tx_hi < sel_x.0 || tx_lo > sel_x.1 || ty_hi < sel_y.0 || ty_lo > sel_y.1 {
            continue;
        }
        let mut local = [0u32; 3];
        for (k, &orig) in tri.iter().enumerate() {
            let li = *remap.entry(orig).or_insert_with(|| {
                let v = vert(tile, orig);
                // Server frame (X north, Y west, Z up) → Recast frame (Y up): (-y, z, -x).
                vertices.push(Vec3A::new(-v.y, v.z, -v.x));
                z_lo = z_lo.min(v.z);
                z_hi = z_hi.max(v.z);
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "a sub-tile's vertex count is far below u32::MAX"
                )]
                let idx = (vertices.len() - 1) as u32;
                idx
            });
            #[expect(
                clippy::indexing_slicing,
                reason = "k is 0..3 by the enumerate over a [_; 3]"
            )]
            {
                local[k] = li;
            }
        }
        indices.push(UVec3::new(local[0], local[1], local[2]));
    }

    // The liquid surface overlapping the sub-tile, rasterized after the walkable filters with its
    // own area (it is never slope-cleared). upstream: `buildCommonTile`'s second
    // `rcRasterizeTriangles` over `lVerts`/`lTris`/`lTriFlags`.
    let mut liquid_mesh = TriMesh::default();
    for (tri, kind) in liquid {
        let (tx_lo, tx_hi) = min_max(tri[0].x, tri[1].x, tri[2].x);
        let (ty_lo, ty_hi) = min_max(tri[0].y, tri[1].y, tri[2].y);
        if tx_hi < sel_x.0 || tx_lo > sel_x.1 || ty_hi < sel_y.0 || ty_lo > sel_y.1 {
            continue;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a sub-tile's liquid vertex count is far below u32::MAX"
        )]
        let base = liquid_mesh.vertices.len() as u32;
        for v in tri {
            liquid_mesh.vertices.push(Vec3A::new(-v.y, v.z, -v.x));
            z_lo = z_lo.min(v.z);
            z_hi = z_hi.max(v.z);
        }
        liquid_mesh
            .indices
            .push(UVec3::new(base, base + 1, base + 2));
        liquid_mesh.area_types.push(AreaType(match kind {
            NavLiquid::Water => NAV_AREA_WATER,
            NavLiquid::MagmaSlime => NAV_AREA_MAGMA_SLIME,
        }));
    }
    if indices.is_empty() && liquid_mesh.indices.is_empty() {
        return None;
    }

    // Expanded sub-tile bounds in Recast space (recast.x = -server.y, recast.z = -server.x,
    // recast.y = server.z). The vertical extent is padded to at least one cell so a flat sub-tile
    // still yields a non-degenerate heightfield.
    let aabb = Aabb3d {
        min: Vec3::new(-sel_y.1, z_lo - BASE_UNIT_DIM, -sel_x.1),
        max: Vec3::new(
            -sel_y.0,
            (z_hi + BASE_UNIT_DIM).max(z_lo + BASE_UNIT_DIM),
            -sel_x.0,
        ),
    };

    match run_recast(
        vertices,
        indices,
        &liquid_mesh,
        &subtile_config(config, aabb),
    ) {
        Ok((poly, detail)) => Some(SubMesh {
            sub: (sx, sy),
            poly,
            detail,
        }),
        Err(err) => {
            tracing::debug!(sx, sy, %err, "sub-tile navmesh skipped; keeps line-of-sight only");
            None
        }
    }
}

/// Runs the full rerecast pipeline for one compact Recast-space solid trimesh and its liquid surface
/// (already area-marked) under `config`.
///
/// Each solid triangle is marked as upstream's `buildCommonTile` marks it: `NAV_AREA_GROUND`,
/// cleared to unwalkable above the walkable slope, and `NAV_AREA_GROUND_STEEP` from 50°.
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::buildCommonTile`
fn run_recast(
    vertices: Vec<Vec3A>,
    indices: Vec<UVec3>,
    liquid: &TriMesh,
    config: &Config,
) -> Result<(PolygonNavmesh, DetailNavmesh), BuildError> {
    let area_types = nav_area_types(&vertices, &indices, config.walkable_slope_angle);
    let trimesh = TriMesh {
        vertices,
        indices,
        area_types,
    };
    build_polymesh(&trimesh, liquid, config)
}

/// The Recast pipeline from an area-marked solid triangle mesh and liquid surface to the polygon and
/// detail meshes. The liquid is rasterized after the solid spans are filtered, so the low-height
/// and ledge filters never clear it; the walkable area ids are median-filtered after erosion, as
/// the CMaNGOS mmap generator does.
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `buildCommonTile` / `buildGameObject`
/// (`rcFilterWalkableLowHeightSpans`, then `rcRasterizeTriangles(... lVerts ...)`;
/// `rcErodeWalkableArea`, then `rcMedianFilterWalkableArea`)
fn build_polymesh(
    trimesh: &TriMesh,
    liquid: &TriMesh,
    config: &Config,
) -> Result<(PolygonNavmesh, DetailNavmesh), BuildError> {
    let mut heightfield = HeightfieldBuilder {
        aabb: config.aabb,
        cell_size: config.cell_size,
        cell_height: config.cell_height,
    }
    .build()
    .map_err(|err| fail(&format!("heightfield: {err:?}")))?;

    heightfield
        .rasterize_triangles(trimesh, config.walkable_climb)
        .map_err(|err| fail(&format!("rasterize: {err:?}")))?;
    heightfield.filter_low_hanging_walkable_obstacles(config.walkable_climb);
    heightfield.filter_ledge_spans(config.walkable_height, config.walkable_climb);
    heightfield.filter_walkable_low_height_spans(config.walkable_height);
    if !liquid.indices.is_empty() {
        heightfield
            .rasterize_triangles(liquid, config.walkable_climb)
            .map_err(|err| fail(&format!("rasterize liquid: {err:?}")))?;
    }

    let mut chf = heightfield
        .into_compact(config.walkable_height, config.walkable_climb)
        .map_err(|err| fail(&format!("compact: {err:?}")))?;
    chf.erode_walkable_area(config.walkable_radius);
    chf.median_filter_walkable_area();
    chf.build_distance_field();
    chf.build_regions(
        config.border_size,
        config.min_region_area,
        config.merge_region_area,
    )
    .map_err(|err| fail(&format!("regions: {err:?}")))?;

    let contours = chf.build_contours(
        config.max_simplification_error,
        config.max_edge_len,
        config.contour_flags,
    );
    let poly = contours
        .into_polygon_mesh(config.max_vertices_per_polygon)
        .map_err(|err| fail(&format!("poly mesh: {err:?}")))?;
    if poly.polygon_count() == 0 {
        return Err(fail("no walkable polygons"));
    }
    let detail = DetailNavmesh::new(
        &poly,
        &chf,
        config.detail_sample_dist,
        config.detail_sample_max_error,
    )
    .map_err(|err| fail(&format!("detail mesh: {err:?}")))?;

    Ok((poly, detail))
}

/// The Recast config for one sub-tile: the tile's generator config over a fixed grid of
/// `SUBTILE_VOXELS` inner cells plus its `borderSize` border on every side, as the reference sizes
/// each of its tiles (`tileSize + borderSize * 2`).
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `buildMoveMapTile` (`tileCfg`)
fn subtile_config(config: &TileBuildConfig, aabb: Aabb3d) -> Config {
    let side = SUBTILE_VOXELS.saturating_add(config.border_size.saturating_mul(2));
    recast_config(config, aabb, side, side)
}

/// The model agent's climb in yards, `BASE_UNIT_DIM * walkableClimb` (4 cells).
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `buildGameObject` (`params.walkableClimb`)
pub const MODEL_AGENT_CLIMB: f32 = BASE_UNIT_DIM * 4.0;

/// Every transport model the offline build gives a navmesh: `(display id, the display whose model is
/// read)`. This is the reference generator's own list — the boats and the zeppelin (type-15
/// `GAMEOBJECT_TYPE_MO_TRANSPORT`) and the elevators (type-11 `GAMEOBJECT_TYPE_TRANSPORT`) — with its
/// two exclusions: the Undercity and Ironforge elevator DOORS (462, 562), which have "no model on
/// which to path" (`ObjectMgr::LoadGameobjectInfo` skips the same two when it collects the display
/// ids to load). Display 827 has no model of its own and reuses `Gnomeelevatorcar03` (852's),
/// exactly as upstream does. 7087 (`Transportship_Ne`) is not in the 1.12 client, so, as upstream's
/// generator does on "Unable to open file", it simply gets no mesh.
///
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::buildTransports`
pub const TRANSPORT_MODEL_DISPLAYS: [(u32, u32); 13] = [
    (3015, 3015), // Transportship.wmo
    (3031, 3031), // Transport_Zeppelin.wmo
    (7087, 7087), // Transportship_Ne.wmo
    (360, 360),   // Elevatorcar.m2
    (455, 455),   // Undeadelevator.m2
    (561, 561),   // Ironforgeelevator.m2
    (807, 807),   // Gnomeelevatorcar01.m2
    (808, 808),   // Gnomeelevatorcar02.m2
    (827, 852),   // Gnomeelevatorcar03.m2 ("missing vmap - reusing 03")
    (852, 852),   // Gnomeelevatorcar03.m2
    (1587, 1587), // Gnomehutelevator.m2
    (2454, 2454), // Burningsteppselevator.m2
    (3831, 3831), // Subwaycar.m2
];

/// Generates the navmesh of one game-object model — a transport deck or an elevator car — in the
/// model's own frame, which is the frame a passenger's transport offset is written in.
///
/// The whole model is one heightfield sized to its bounds (no ADT, no sub-tiling), under the
/// reference's `buildGameObject` config: its default config at `BASE_UNIT_DIM` cells, with the
/// detail sample distance raised to six cells and the minimum region area halved. As upstream, the
/// grid is sized from the bare bounds and the 5-cell border is applied inside it, so the outermost
/// ~1.3 yd of the model is never walkable.
///
/// The triangles keep the model artifact's winding, M2 or WMO alike. Upstream reverses every M2's
/// triangles here (`copyIndices(..., isM2)`), but only to undo its vmap extractor, which swaps each
/// M2 triangle's last two indices when it writes the `.vmo` (`Model::ConvertToVMAPModel`); the
/// model artifact carries the client file's own winding, which is what those two swaps hand Recast.
///
/// Every triangle walkable up to 60° is `NAV_AREA_GROUND`, and one of 50° to 60° is
/// `NAV_AREA_GROUND_STEEP` — walkable for a creature, avoided by a playerbot's path filter — and the
/// area ids are median-filtered after erosion, as upstream's `buildCommonTile` does: the regions,
/// and with them the polygons, split along the area boundaries.
///
/// # Errors
/// Returns [`BuildError::Generate`] if the model has no triangles or yields no walkable polygon
/// (upstream's "no solid vertices found" / "No polygons to build on tile!").
///
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::buildGameObject` (+
/// `getDefaultConfig`, `from_json(json, rcConfig)`, `buildCommonTile`,
/// `rcModAlmostUnwalkableTriangles`)
pub fn generate_model_navmesh(mesh: &GameObjectMesh) -> Result<NavmeshTile, BuildError> {
    if mesh.is_empty() {
        return Err(fail("model has no solid vertices"));
    }
    // Model frame (Z up) → Recast frame (Y up) as upstream's `copyVertices` maps it: `(y, z, x)`.
    // That is half a turn about the vertical from the terrain build's `(-y, z, -x)`, and the voxel
    // grid is anchored at the bounds' low corner, so the frame decides which polygons come out.
    // `PolyNavMesh::from_model_tile` turns the result back into the terrain frame its queries read.
    // upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::copyVertices`
    let vertices: Vec<Vec3A> = mesh
        .verts
        .iter()
        .map(|v| Vec3A::new(v.y, v.z, v.x))
        .collect();
    let indices: Vec<UVec3> = mesh
        .tris
        .iter()
        .map(|t| UVec3::new(t[0], t[1], t[2]))
        .collect();
    let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    for v in &vertices {
        lo = lo.min(Vec3::from(*v));
        hi = hi.max(Vec3::from(*v));
    }
    let config = model_config(Aabb3d { min: lo, max: hi });
    let area_types = nav_area_types(&vertices, &indices, config.walkable_slope_angle);
    let trimesh = TriMesh {
        vertices,
        indices,
        area_types,
    };
    let (poly, detail) = build_polymesh(&trimesh, &TriMesh::default(), &config)?;
    Ok(NavmeshTile {
        submeshes: vec![SubMesh {
            sub: (0, 0),
            poly,
            detail,
        }],
    })
}

/// `NAV_AREA_GROUND`: the area id of an ordinary walkable triangle.
/// upstream: classic/src/game/MotionGenerators/MoveMapSharedDefines.h `NavArea`
pub const NAV_AREA_GROUND: u8 = 11;
/// `NAV_AREA_GROUND_STEEP`: a walkable triangle of 50° to 60° — "walkable for mobs, unwalkable for
/// players". upstream: classic/src/game/MotionGenerators/MoveMapSharedDefines.h `NavArea`
pub const NAV_AREA_GROUND_STEEP: u8 = 10;
/// `NAV_AREA_WATER`: a water or ocean surface.
/// upstream: classic/src/game/MotionGenerators/MoveMapSharedDefines.h `NavArea`
pub const NAV_AREA_WATER: u8 = 9;
/// `NAV_AREA_MAGMA_SLIME`: a magma or slime surface ("don't need to differentiate between them").
/// upstream: classic/src/game/MotionGenerators/MoveMapSharedDefines.h `NavArea`
pub const NAV_AREA_MAGMA_SLIME: u8 = 8;
/// The slope from which a walkable triangle is steep. upstream: classic/contrib/mmap/src/MapBuilder.cpp
/// `buildCommonTile` (`rcModAlmostUnwalkableTriangles(m_rcContext, 50.0f, ...)`)
const STEEP_SLOPE_DEG: f32 = 50.0;

/// Each triangle's area id: `NAV_AREA_GROUND` for every triangle walkable under `walkable_slope`,
/// cleared to unwalkable above it, and `NAV_AREA_GROUND_STEEP` for a walkable one whose normal is
/// within 50° to 60° of vertical.
///
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `buildCommonTile` (`memset(triFlags,
/// NAV_AREA_GROUND, ...)`, `rcClearUnwalkableTriangles`) and `rcModAlmostUnwalkableTriangles`
fn nav_area_types(vertices: &[Vec3A], indices: &[UVec3], walkable_slope: f32) -> Vec<AreaType> {
    let walkable_cos = walkable_slope.cos();
    let steep_cos = STEEP_SLOPE_DEG.to_radians().cos();
    indices
        .iter()
        .map(|tri| {
            let corner = |i: u32| vertices.get(i as usize).copied().unwrap_or(Vec3A::ZERO);
            let (a, b, c) = (corner(tri.x), corner(tri.y), corner(tri.z));
            let normal_y = (b - a).cross(c - a).normalize_or_zero().y;
            if normal_y <= walkable_cos {
                AreaType::NOT_WALKABLE
            } else if normal_y <= steep_cos {
                AreaType(NAV_AREA_GROUND_STEEP)
            } else {
                AreaType(NAV_AREA_GROUND)
            }
        })
        .collect()
}

/// The Recast config of a game-object model: the reference's default config, with
/// `buildGameObject`'s two overrides (detail sample distance `cs * 6`, minimum region area halved)
/// and the grid sized to the model's bounds (`rcCalcGridSize`).
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `getDefaultConfig` + `buildGameObject`
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a transport model spans a few dozen yards: a few hundred cells, far inside u16"
)]
fn model_config(aabb: Aabb3d) -> Config {
    let defaults = TileBuildConfig::default();
    let model = TileBuildConfig {
        detail_sample_dist: BASE_UNIT_DIM * 6.0,
        min_region_area: defaults.min_region_area / 2,
        ..defaults
    };
    let cells = |extent: f32| (extent / BASE_UNIT_DIM + 0.5) as u16;
    recast_config(
        &model,
        aabb,
        cells(aabb.max.x - aabb.min.x),
        cells(aabb.max.z - aabb.min.z),
    )
}

/// The Recast config `from_json` builds from a tile config: `BASE_UNIT_DIM` cells, `VERTEX_PER_TILE`
/// tiles, `DT_VERTS_PER_POLYGON` (6) vertices per polygon, over a `width` × `height` grid.
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `from_json(const json&, rcConfig&)`
fn recast_config(config: &TileBuildConfig, aabb: Aabb3d, width: u16, height: u16) -> Config {
    Config {
        width,
        height,
        tile_size: VERTEX_PER_TILE,
        border_size: config.border_size,
        cell_size: BASE_UNIT_DIM,
        cell_height: BASE_UNIT_DIM,
        aabb,
        walkable_slope_angle: config.walkable_slope_angle.to_radians(),
        walkable_height: config.walkable_height,
        walkable_climb: config.walkable_climb,
        walkable_radius: config.walkable_radius,
        max_edge_len: config.max_edge_len,
        max_simplification_error: config.max_simplification_error,
        min_region_area: config.min_region_area,
        merge_region_area: config.merge_region_area,
        max_vertices_per_polygon: 6,
        detail_sample_dist: config.detail_sample_dist,
        detail_sample_max_error: config.detail_sample_max_error,
        contour_flags: BuildContoursFlags::default(),
        area_volumes: Vec::new(),
    }
}

/// Serializes a navmesh tile to the `.navtile` byte format (magic header + postcard sub-tile vector).
///
/// # Errors
/// Returns [`BuildError::Generate`] if serialization fails.
pub fn encode_navmesh(tile: &NavmeshTile) -> Result<Vec<u8>, BuildError> {
    let mut out = Vec::new();
    out.extend_from_slice(&NAV_FORMAT_MAGIC);
    out.extend_from_slice(&NAV_FORMAT_VERSION.to_le_bytes());
    out.push(KIND_NAVMESH);
    out.push(0); // pad
    let body: Vec<(u8, u8, &PolygonNavmesh, &DetailNavmesh)> = tile
        .submeshes
        .iter()
        .map(|s| (s.sub.0, s.sub.1, &s.poly, &s.detail))
        .collect();
    let body =
        postcard::to_allocvec(&body).map_err(|err| fail(&format!("serialize navmesh: {err}")))?;
    out.extend_from_slice(&body);
    Ok(out)
}

/// Parses a `.navtile` payload.
///
/// # Errors
/// Returns [`BuildError::Generate`] on a header or payload mismatch.
#[expect(
    clippy::indexing_slicing,
    reason = "`header` is the length-checked first HEADER_LEN bytes; indices below are < 8"
)]
pub fn decode_navmesh(bytes: &[u8]) -> Result<NavmeshTile, BuildError> {
    let header = bytes
        .get(..HEADER_LEN)
        .ok_or_else(|| fail("truncated header"))?;
    if header.get(..4) != Some(NAV_FORMAT_MAGIC.as_slice()) {
        return Err(fail("bad magic"));
    }
    let version = u16::from_le_bytes([header[4], header[5]]);
    if !crate::nav_format_readable(version) {
        return Err(fail("version mismatch"));
    }
    if header[6] != KIND_NAVMESH {
        return Err(fail("not a navmesh artifact"));
    }
    let body = bytes
        .get(HEADER_LEN..)
        .ok_or_else(|| fail("truncated body"))?;
    let raw = postcard::from_bytes::<Vec<(u8, u8, PolygonNavmesh, DetailNavmesh)>>(body)
        .map_err(|err| fail(&format!("deserialize navmesh: {err}")))?;
    let submeshes = raw
        .into_iter()
        .map(|(sx, sy, poly, detail)| SubMesh {
            sub: (sx, sy),
            poly,
            detail,
        })
        .collect();
    Ok(NavmeshTile { submeshes })
}

/// One server-frame vertex of the collision tile.
#[expect(
    clippy::indexing_slicing,
    reason = "triangle indices are range-checked at extraction / collision decode"
)]
fn vert(tile: &CollisionTile, idx: u32) -> Vec3 {
    tile.verts[idx as usize]
}

/// Minimum and maximum of three values.
fn min_max(a: f32, b: f32, c: f32) -> (f32, f32) {
    (a.min(b).min(c), a.max(b).max(c))
}

fn fail(detail: &str) -> BuildError {
    BuildError::Generate(detail.to_owned())
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::indexing_slicing,
        reason = "the corruption test writes a known in-range header byte"
    )]
    use rerecast::{DetailNavmesh, PolygonNavmesh};

    use nav_geom::GameObjectMesh;

    use super::{
        BASE_UNIT_DIM, NavmeshTile, SubMesh, decode_navmesh, encode_navmesh, generate_model_navmesh,
    };

    fn empty_submesh(sub: (u8, u8)) -> SubMesh {
        // A real navmesh always has nvp = 6; a fully-default PolygonNavmesh has nvp = 0, which would
        // make polygon_count() divide by zero — set a valid nvp for the empty round-trip.
        SubMesh {
            sub,
            poly: PolygonNavmesh {
                max_vertices_per_polygon: 6,
                ..PolygonNavmesh::default()
            },
            detail: DetailNavmesh::default(),
        }
    }

    #[test]
    fn navmesh_round_trips_through_bytes() {
        let tile = NavmeshTile {
            submeshes: vec![empty_submesh((0, 0)), empty_submesh((3, 5))],
        };
        let bytes = encode_navmesh(&tile).expect("encode");
        let back = decode_navmesh(&bytes).expect("decode");
        assert_eq!(back.subtile_count(), 2);
        assert_eq!(back.polygon_count(), tile.polygon_count());
        assert_eq!(back.submeshes[1].sub, (3, 5));
        assert_eq!(back.submeshes[0].poly, tile.submeshes[0].poly);
    }

    #[test]
    fn rejects_corrupt_navmesh() {
        assert!(decode_navmesh(b"short").is_err());
        let mut bytes = encode_navmesh(&NavmeshTile {
            submeshes: vec![empty_submesh((0, 0))],
        })
        .expect("encode");
        bytes[6] = 0xFF; // corrupt the kind byte
        assert!(decode_navmesh(&bytes).is_err());
    }

    /// A flat 40-yard floor in ADT (32, 32), its high corner at the world origin.
    fn flat_floor() -> nav_geom::CollisionTile {
        let mut tile = nav_geom::CollisionTile::empty((32, 32));
        let v = |x: f32, y: f32| glam::Vec3::new(x, y, 5.0);
        let (x0, y0, x1, y1) = (-60.0, -60.0, -20.0, -20.0);
        tile.push_triangle(v(x0, y0), v(x1, y0), v(x1, y1), nav_geom::TriTag::TERRAIN);
        tile.push_triangle(v(x0, y0), v(x1, y1), v(x0, y1), nav_geom::TriTag::TERRAIN);
        tile
    }

    /// Terrain is voxelized as the reference's `buildMoveMapTile` voxelizes it: cells of
    /// `BASE_UNIT_DIM` on all three axes, under its default config.
    /// upstream: classic/contrib/mmap/src/MapBuilder.cpp `from_json` (`cs = ch = BASE_UNIT_DIM`)
    #[test]
    fn terrain_is_voxelized_at_the_reference_cell_size() {
        let tile = super::generate_navmesh(&flat_floor(), &crate::TileBuildConfig::default())
            .expect("a walkable floor");
        let poly = &tile.submeshes.first().expect("one sub-tile").poly;
        assert!(
            (poly.cell_size - 0.266_666_6).abs() < 1e-6
                && (poly.cell_height - 0.266_666_6).abs() < 1e-6,
            "cell size {} / height {}",
            poly.cell_size,
            poly.cell_height
        );
    }

    /// The polygons' area ids across a generated tile.
    fn areas(mesh: &super::NavmeshTile) -> Vec<u8> {
        mesh.submeshes
            .iter()
            .flat_map(|s| s.poly.areas.iter().map(|a| a.0))
            .collect()
    }

    /// A lake: a floor sunk 4 yards under a water surface over its middle, dry ground around it.
    fn lake(kind: nav_geom::NavLiquid) -> nav_geom::CollisionTile {
        let mut tile = nav_geom::CollisionTile::empty((32, 32));
        let v = |x: f32, y: f32, z: f32| glam::Vec3::new(x, y, z);
        let (x0, y0, x1, y1) = (-120.0, -120.0, -20.0, -20.0);
        let (lx0, ly0, lx1, ly1) = (-90.0, -90.0, -50.0, -50.0);
        // Dry ground at z 0 with a sunk floor at z -4 under the lake.
        for (a, b, c, d, z) in [
            (x0, y0, lx0, y1, 0.0),
            (lx1, y0, x1, y1, 0.0),
            (lx0, y0, lx1, ly0, 0.0),
            (lx0, ly1, lx1, y1, 0.0),
            (lx0, ly0, lx1, ly1, -4.0),
        ] {
            tile.push_triangle(
                v(a, b, z),
                v(c, b, z),
                v(c, d, z),
                nav_geom::TriTag::TERRAIN,
            );
            tile.push_triangle(
                v(a, b, z),
                v(c, d, z),
                v(a, d, z),
                nav_geom::TriTag::TERRAIN,
            );
        }
        tile.push_liquid_triangle(v(lx0, ly0, 0.0), v(lx1, ly0, 0.0), v(lx1, ly1, 0.0), kind);
        tile.push_liquid_triangle(v(lx0, ly0, 0.0), v(lx1, ly1, 0.0), v(lx0, ly1, 0.0), kind);
        tile
    }

    /// The liquid surface is rasterized with its own area after the walkable filters, so a lake
    /// becomes `NAV_AREA_WATER` polygons and lava `NAV_AREA_MAGMA_SLIME` ones, beside the ground.
    /// upstream: classic/contrib/mmap/src/MapBuilder.cpp `buildCommonTile`
    /// (`rcRasterizeTriangles(m_rcContext, lVerts, lVertCount, lTris, lTriFlags, ...)`)
    #[test]
    fn a_liquid_surface_carries_its_nav_area() {
        let config = crate::TileBuildConfig::default();
        let water = super::generate_navmesh(&lake(nav_geom::NavLiquid::Water), &config)
            .expect("a walkable tile");
        let water_areas = areas(&water);
        assert!(
            water_areas.contains(&super::NAV_AREA_WATER),
            "{water_areas:?}"
        );
        assert!(
            water_areas.contains(&super::NAV_AREA_GROUND),
            "{water_areas:?}"
        );
        let lava = super::generate_navmesh(&lake(nav_geom::NavLiquid::MagmaSlime), &config)
            .expect("a walkable tile");
        assert!(areas(&lava).contains(&super::NAV_AREA_MAGMA_SLIME));
        assert!(!areas(&lava).contains(&super::NAV_AREA_WATER));
    }

    /// A tile's `walkableSlopeAngle` decides which triangles are walkable: a 61.5° ramp is not under
    /// the default 60°, and is (as steep ground) under map 545's 70°.
    /// upstream: classic/contrib/mmap/src/MapBuilder.cpp `buildCommonTile`
    /// (`rcClearUnwalkableTriangles(m_rcContext, tileCfg.walkableSlopeAngle, ...)`)
    #[test]
    fn the_tile_config_slope_decides_walkability() {
        let mut tile = nav_geom::CollisionTile::empty((32, 32));
        let rise = 61.5_f32.to_radians().tan();
        let v = |x: f32, y: f32| glam::Vec3::new(x, y, 50.0 + (x + 60.0) * rise);
        let (x0, y0, x1, y1) = (-60.0, -60.0, -30.0, -20.0);
        tile.push_triangle(v(x0, y0), v(x1, y0), v(x1, y1), nav_geom::TriTag::TERRAIN);
        tile.push_triangle(v(x0, y0), v(x1, y1), v(x0, y1), nav_geom::TriTag::TERRAIN);

        assert!(
            super::generate_navmesh(&tile, &crate::TileBuildConfig::default()).is_err(),
            "a 61.5° ramp is unwalkable at the default 60°"
        );
        let steep = crate::GeneratorConfig::upstream()
            .tile_config(545, (32, 32))
            .expect("map 545");
        let mesh = super::generate_navmesh(&tile, &steep).expect("walkable at 70°");
        let areas: Vec<u8> = mesh
            .submeshes
            .iter()
            .flat_map(|s| s.poly.areas.iter().map(|a| a.0))
            .collect();
        assert!(!areas.is_empty());
        assert!(
            areas.iter().all(|&a| a == super::NAV_AREA_GROUND_STEEP),
            "{areas:?}"
        );
    }

    /// A model is voxelized in upstream's model frame, Recast `(y, z, x)` of the model point, so the
    /// grid is anchored at the model's low `y`, `z` and `x`. The terrain frame `(-y, z, -x)`
    /// anchors it at the opposite corner and voxelizes different polygons.
    /// upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::copyVertices`
    #[test]
    fn a_model_is_voxelized_in_upstreams_model_frame() {
        // A floor over x 2..32, y -10..20 at z 1.
        let (x0, y0, x1, y1, z) = (2.0, -10.0, 32.0, 20.0, 1.0);
        let mesh = GameObjectMesh::from_triangles(&[
            [(x0, y0, z), (x1, y0, z), (x1, y1, z)],
            [(x0, y0, z), (x1, y1, z), (x0, y1, z)],
        ]);
        let tile = generate_model_navmesh(&mesh).expect("a walkable floor");
        // The polygon mesh starts inside the grid's 5-cell border.
        let border = 5.0 * BASE_UNIT_DIM;
        let min = tile.submeshes.first().expect("one sub-mesh").poly.aabb.min;
        let expected = (y0 + border, z, x0 + border);
        assert!(
            (min.x - expected.0).abs() < 1e-3
                && (min.y - expected.1).abs() < 1e-3
                && (min.z - expected.2).abs() < 1e-3,
            "the grid starts at the model's low y, z and x: {min:?}, expected {expected:?}"
        );
    }
}
