//! A Detour-style polygon-corridor query over the **coarse** `rerecast::PolygonNavmesh` already
//! stored in every `.navtile` (ADR 0014), replacing the polyanya any-angle query over the fine
//! detail mesh.
//!
//! One [`PolyNavMesh`] covers one ADT. It flattens the tile's per-sub-tile coarse polygon meshes into
//! a single **world-space polygon graph** (server frame): each polygon keeps its vertex ring and a
//! per-edge neighbour link. Links within one sub-tile come straight from `polygon_neighbors`;
//! cross-sub-tile links are computed at load by edge overlap (`connect_ext_links`, S2). Pathing is a
//! bounded A\* over this graph (`find_path`, S3) yielding a polygon corridor, string-pulled by the
//! funnel; height along the path is sampled from each corridor polygon's **detail** sub-mesh (the
//! detail mesh is a height source only).
//!
//! Frames. Generation applies namigator's server→Recast swap `(x, y, z) → (-y, z, -x)` (see
//! `nav_build::navmesh`). Everything here is converted back to the **server frame** at load, so the
//! graph, the funnel, and every returned point are in server `(x, y, z)` — the facade's `NavPoint`.
//! Point location and the funnel work in the server `(x, y)` plane; `z` is re-attached from the detail
//! mesh.
//!
//! upstream(dep): Detour `DetourNavMesh`/`DetourNavMeshQuery` (Recast's query half); the coarse mesh is
//! Recast `rcPolyMesh` + `rcPolyMeshDetail`, exactly the input Detour's `dtCreateNavMeshData` consumes.
#![expect(
    clippy::indexing_slicing,
    reason = "polygon/vertex/edge indices are built from and bounded by the mesh's own flat vectors"
)]
// ADR 0013 carve-out (sanctioned scoped exception): the on-disk `.navtile` format is the flattened
// `PolyNavMesh` archived with rkyv, deserialized in one bulk pass at load instead of postcard's
// per-element walk — the nav-load hot path (~20% of steady-state CPU). rkyv's `Archive`/`Serialize`/
// `Deserialize` derives emit macro-generated `unsafe impl` marker/validation plumbing (no hand-written
// unsafe anywhere in this file), which the workspace `unsafe_code = "deny"` would otherwise reject.
#![expect(
    unsafe_code,
    reason = "rkyv archive derives for the navmesh on-disk format emit vetted marker/validation impls"
)]

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use foldhash::fast::RandomState;
use glam::{U16Vec3, Vec2, Vec3};
use memmap2::Mmap;
use parking_lot::Mutex;
use rand::Rng as _;
use rerecast::{DetailNavmesh, PolygonNavmesh};

use nav_build::{
    NAV_FORMAT_MAGIC, NAV_FORMAT_VERSION, NavmeshTile, SUBTILE_SIZE, nav_format_readable,
};
use nav_geom::ADT_SIZE;

/// `.navtile` header length: 4-byte magic + 2-byte LE version + kind byte (+ from v7 the agent
/// climb at [`NAVTILE_CLIMB_AT`]), zero-padded to 16. The
/// 16-byte pad keeps the rkyv archive body 16-aligned — an mmap base is page-aligned, so a body at
/// file offset 16 lands 16-aligned in the mapping, letting a future zero-copy `rkyv::access` load read
/// the archive in place with no re-extract (the archived types need alignment ≤ 16).
const NAVTILE_HEADER_LEN: usize = 16;

/// Artifact-kind byte distinguishing the flattened-`PolyNavMesh` navtile from the (retired) raw
/// sub-mesh navtile and the collision `.navbvh`.
const KIND_POLYNAV: u8 = 3;

/// The first format version whose navtile header carries the tile's agent climb (yards, `f32` LE at
/// [`NAVTILE_CLIMB_AT`]). An older tile has zero padding there and is read with the caller's default.
const NAVTILE_CLIMB_SINCE: u16 = 7;
/// Where in the navtile header the agent climb sits.
const NAVTILE_CLIMB_AT: usize = 8;

/// Checks a flattened navtile's header and returns the agent climb it carries: the one written into
/// it (a v7+ tile) or `default` (a v6 tile, which predates the field).
///
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::buildMoveMapTile`
/// (`params.walkableClimb`, written into the Detour tile's `dtMeshHeader::walkableClimb`)
#[expect(
    clippy::indexing_slicing,
    reason = "`header` is the length-checked first NAVTILE_HEADER_LEN bytes; indices below are < 16"
)]
fn navtile_header_climb(bytes: &[u8], default: f32) -> Result<f32, QueryError> {
    let header = bytes
        .get(..NAVTILE_HEADER_LEN)
        .ok_or_else(|| QueryError::Format("truncated navtile header".to_owned()))?;
    if header.get(..4) != Some(NAV_FORMAT_MAGIC.as_slice()) {
        return Err(QueryError::Format("bad navtile magic".to_owned()));
    }
    let version = u16::from_le_bytes([header[4], header[5]]);
    if !nav_format_readable(version) {
        return Err(QueryError::Format(format!(
            "navtile version {version} != {NAV_FORMAT_VERSION}; re-extract nav data"
        )));
    }
    if header[6] != KIND_POLYNAV {
        return Err(QueryError::Format("not a flattened navtile".to_owned()));
    }
    if version < NAVTILE_CLIMB_SINCE {
        return Ok(default);
    }
    let at = NAVTILE_CLIMB_AT;
    let climb = f32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]);
    if !climb.is_finite() || climb < 0.0 {
        return Err(QueryError::Format(format!(
            "navtile agent climb {climb} is not a height"
        )));
    }
    Ok(climb)
}

use crate::{NavPoint, QueryError};

/// A polygon handle: an index into [`PolyNavMesh::polys`]. Public only so the read-only
/// `debug_*` accessors (consumed by the `nav-viewer` tool) can name it.
pub type PolyRef = u32;

/// One walkable detail-mesh triangle in the **server frame**, tagged with the coarse polygon it
/// belongs to and that polygon's Recast area id. Purely read-only geometry for the `nav-viewer`
/// inspector — see [`PolyNavMesh::debug_surface`]. Not part of the runtime query surface.
#[doc(hidden)]
pub struct DebugTri {
    /// The triangle's three server-frame `(x north, y west, z up)` corners.
    pub verts: [Vec3; 3],
    /// The coarse polygon this detail triangle refines (a [`reachable_from`](PolyNavMesh::reachable_from) index).
    pub poly: PolyRef,
    /// The coarse polygon's Recast `AreaType` id.
    pub area: u8,
}

/// Sentinel for a per-edge link that has no neighbouring polygon (a solid border or an as-yet
/// unstitched sub-tile seam). Matches Detour's `0` "no link" in spirit (we use `u32::MAX` so real
/// refs stay dense from 0).
pub(crate) const NO_LINK: PolyRef = u32::MAX;

/// The high bit `rerecast` sets on `polygon_neighbors` for a heightfield-boundary (portal) edge
/// (`RegionId::BORDER_REGION = 0x8000`). A real neighbour index is always `< 0x8000` (a sub-tile has
/// far fewer than 32768 polygons), so any edge whose neighbour value has this bit set is a border/seam
/// edge, not an internal connection. upstream(dep): Recast `rcBuildPolyMesh` portal-edge marking.
const BORDER_FLAG: u16 = 0x8000;

/// Point-location grid resolution: an `ADT_GRID_DIM`² grid of square cells over one ADT (~33 yd
/// cells at 16). Coarse enough to stay small, fine enough that a cell holds only a handful of the
/// ADT's polygons. upstream(dep): Detour per-tile `dtBVNode` tree (we use a uniform grid — the ADT is
/// small and the polygon AABBs are tiny).
const ADT_GRID_DIM: usize = 16;

/// Epsilon (yards) for the point-in-convex-polygon / point-in-triangle sign tests, absorbing the
/// `f32` rounding of the cell-space→world conversion so a point exactly on an edge counts as inside.
const CONTAIN_EPS: f32 = 1e-3;

/// How many random samples [`PolyNavMesh::random_point_around`] draws before giving up.
const RANDOM_SAMPLES: u32 = 40;

/// One sub-tile's detail mesh, kept whole (in Recast world space, as decoded) purely as the height
/// source for its polygons. `meshes[i]` is the detail sub-mesh of the sub-tile's coarse polygon `i`.
#[derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
struct SubData {
    detail: DetailNavmesh,
    /// The sub-tile's `(sub_x, sub_y)` grid position within the ADT — needed to place its seam lines
    /// for `connect_ext_links`.
    pos: (u8, u8),
}

/// A directed link from one polygon to a neighbour, across one of the source polygon's edges. Intra-
/// sub-tile links come from `polygon_neighbors`; cross-sub-tile (seam) links are added by
/// `connect_ext_links`, which also records the overlap **portal** the funnel must cross.
/// upstream(dep): Detour `dtLink`.
#[derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
struct Link {
    /// The neighbouring polygon.
    neighbor: PolyRef,
    /// The edge index (in the source polygon's ring) this link crosses.
    edge: u32,
    /// The server-frame `(x, y)` portal segment the funnel crosses. `None` for an intra-sub-tile link
    /// (the whole shared edge is the portal — derived from the edge's ring vertices); `Some` for a
    /// seam link (the sub-edge overlap interval, which may be shorter than either polygon's edge).
    portal: Option<[Vec2; 2]>,
}

/// One coarse walkable polygon in the flattened world-space graph.
#[derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
struct Poly {
    /// The sub-tile this polygon belongs to (index into [`PolyNavMesh::subs`]).
    sub: u32,
    /// The polygon's index **within that sub-tile's** `PolygonNavmesh` — the key into its detail
    /// sub-mesh (`DetailNavmesh::meshes[local]`).
    local: u32,
    /// Offset of this polygon's edges in [`PolyNavMesh::ring`].
    first: u32,
    /// Number of edges (== vertices; the ring is closed and convex).
    count: u32,
    /// Server-frame `(x, y)` centroid — the A\* heuristic anchor and the funnel's travel direction.
    center: Vec2,
    /// Server-frame `(x, y)` bounding box, for the point-location grid and quick rejection.
    bmin: Vec2,
    bmax: Vec2,
    /// The Recast area id (`AreaType`), driving the A\* per-polygon cost multiplier.
    area: u8,
}

/// A uniform point-location grid over one ADT's server-frame `(x, y)` extent. Each cell holds the
/// polygons whose AABB overlaps it. upstream(dep): Detour `dtNavMesh::queryPolygonsInTile` (`BVTree`).
#[derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
struct Grid {
    /// The ADT's high corner in the server frame (both axes decrease with in-ADT offset).
    origin: (f32, f32),
    /// `ADT_GRID_DIM`² cells, row-major by `(ix, iy)`; each is a list of overlapping [`PolyRef`]s.
    cells: Vec<Vec<PolyRef>>,
}

/// The clamped grid index of server coordinate `v` along an axis whose high corner is `hi` (server
/// coordinates decrease with grid index).
fn grid_index(hi: f32, v: f32) -> usize {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "the clamped quotient is a small in-grid index; ADT_GRID_DIM is 16"
    )]
    let t = (((hi - v) / ADT_SIZE * ADT_GRID_DIM as f32).floor().max(0.0) as usize)
        .min(ADT_GRID_DIM - 1);
    t
}

impl Grid {
    /// The polygons whose grid cell contains server `(x, y)`.
    fn at(&self, x: f32, y: f32) -> &[PolyRef] {
        let ix = grid_index(self.origin.0, x);
        let iy = grid_index(self.origin.1, y);
        &self.cells[ix * ADT_GRID_DIM + iy]
    }
}

/// One ADT's Detour-style navigation mesh: a flattened world-space coarse polygon graph plus the
/// per-sub-tile detail meshes used for height.
#[derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
pub struct PolyNavMesh {
    subs: Vec<SubData>,
    polys: Vec<Poly>,
    /// Per-edge start vertex, server-frame `(x, y)`. Polygon `p`'s ring is
    /// `ring[p.first .. p.first + p.count]`; edge `e` runs from `ring[first+e]` to the next (wrapping).
    ring: Vec<Vec2>,
    /// Per-ring-vertex coarse Z (server frame), parallel to [`ring`](Self::ring). A robust height for
    /// a polygon even where its detail mesh doesn't cover a query point — used as the seam gate's
    /// fallback so a platform stacked far above a boundary can't weld a vertical jump to the ground.
    ring_z: Vec<f32>,
    /// Per-polygon outgoing links (parallel to [`polys`](Self::polys)). Intra-sub-tile links are
    /// built at load from `polygon_neighbors`; `connect_ext_links` appends the cross-sub-tile seam
    /// links. A single edge may carry several links (a T-junction seam where one polygon's edge abuts
    /// several of the neighbour's), so this is a list, not a per-edge slot. upstream(dep): Detour
    /// `dtPoly::firstLink` + the `dtLink` pool.
    adjacency: Vec<Vec<Link>>,
    /// `(sub_x, sub_y)` → sub-tile index, for seam-neighbour lookup in `connect_ext_links`.
    by_pos: HashMap<(u8, u8), u32>,
    /// The ADT's high corner in the server frame.
    origin: (f32, f32),
    grid: Grid,
    /// The ADT's OUTER perimeter edges (edges with no link of any kind), computed once after
    /// `connect_ext_links`. A [`TileSet`] matches these against neighbouring tiles' perimeters to
    /// stitch ADTs; caching avoids rescanning every polygon on each cross-ADT query.
    border_edges: Vec<BorderEdge>,
    /// The agent climb (yards) the tile was built with — Detour's per-tile
    /// `dtMeshHeader::walkableClimb`, which locating a route's ends scores a polygon below or above
    /// the point by. Kept in the navtile HEADER, not the archive, so the archive layout (and the
    /// zero-copy [`MeshHandle`] reading it) is the same for a tile written before the field.
    /// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::buildMoveMapTile`
    /// (`params.walkableClimb = config.walkableClimb * config.ch`)
    #[rkyv(with = rkyv::with::Skip)]
    climb: f32,
}

/// The frame a tile handed to [`PolyNavMesh::flatten`] was built in.
#[derive(Clone, Copy)]
enum TileFrame {
    /// An ADT tile in the terrain frame, Recast `(-y, z, -x)` of the server point; the ADT's high
    /// corner in the server frame.
    Adt((f32, f32)),
    /// A game-object model tile in upstream's model frame, Recast `(y, z, x)` of the model point.
    /// upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::copyVertices`
    Model,
}

impl TileFrame {
    /// The default generator config's agent climb for a tile of this frame; the build hands a tile
    /// its own with [`PolyNavMesh::with_agent_climb`].
    fn default_climb(self) -> f32 {
        match self {
            Self::Adt(_) => nav_build::TERRAIN_AGENT_CLIMB,
            Self::Model => nav_build::MODEL_AGENT_CLIMB,
        }
    }

    /// A coarse vertex already read through the terrain frame ([`coarse_vertex_server`]) as the
    /// server point it is: a model's is half a turn out, `(-x, -y, z)`.
    fn coarse_server(self, v: Vec3) -> Vec3 {
        match self {
            Self::Adt(_) => v,
            Self::Model => Vec3::new(-v.x, -v.y, v.z),
        }
    }

    /// The detail mesh with its vertices in the terrain frame every query reads: a model's turned
    /// by `(-x, y, -z)`.
    fn terrain_detail(self, mut detail: DetailNavmesh) -> DetailNavmesh {
        if matches!(self, Self::Model) {
            for v in &mut detail.vertices {
                *v = Vec3::new(-v.x, v.y, -v.z);
            }
        }
        detail
    }
}

/// Recast world point (Recast frame, Y up) → server frame `(x north, y west, z up)`. The inverse of
/// generation's `(x, y, z) → (-y, z, -x)`. upstream(dep): namigator `Recast::VertexToRecast` (inverse).
fn recast_to_server(r: Vec3) -> Vec3 {
    Vec3::new(-r.z, -r.x, r.y)
}

/// A coarse-mesh cell-space vertex → server frame, via the polygon mesh's AABB + cell size.
/// upstream(dep): Recast `rcPolyMesh` vertex→world (`orig + v * cs/ch`), then the Recast→server swap.
fn coarse_vertex_server(pm: &PolygonNavmesh, v: U16Vec3) -> Vec3 {
    let min = pm.aabb.min;
    recast_to_server(Vec3::new(
        min.x + f32::from(v.x) * pm.cell_size,
        min.y + f32::from(v.y) * pm.cell_height,
        min.z + f32::from(v.z) * pm.cell_size,
    ))
}

// ── `MeshView`: the read-only query surface, abstracted over owned vs archived storage ───────────
//
// Every runtime query (point location, height, corridor A\*, funnel, cross-tile stitch) is a generic
// free function over a [`MeshView`], so the exact same algorithm serves both the owned [`PolyNavMesh`]
// (build + tests) and, in the zero-copy loader, `ArchivedPolyNavMesh` queried in place over an mmap —
// with no per-tile deserialize. The trait hands back small by-value "view" structs (scalar fields
// already decoded to native endian) so the archived impl can convert `rkyv::rend::*_le` fields with
// `.to_native()` while the owned impl just copies. Bulk geometry the archived form stores identically
// to the owned one (glam `Vec2`/`Vec3` and `[u8; 3]` archive as `Self`) is handed back as plain slices.

/// One coarse polygon, scalar fields decoded to native endian. The by-value analogue of [`Poly`].
#[derive(Clone, Copy)]
pub struct PolyView {
    /// The sub-tile this polygon belongs to (index into the mesh's sub-tiles).
    pub sub: u32,
    /// The polygon's index within that sub-tile — the key into its detail sub-mesh.
    pub local: u32,
    /// Offset of this polygon's edges in the mesh ring ([`MeshView::ring`]).
    pub first: u32,
    /// Number of edges (== vertices; the ring is closed and convex).
    pub count: u32,
    /// Server-frame `(x, y)` centroid.
    pub center: Vec2,
    /// Server-frame `(x, y)` bounding box.
    pub bmin: Vec2,
    /// Server-frame `(x, y)` bounding box.
    pub bmax: Vec2,
    /// The Recast area id (`AreaType`) — read only by the `nav-viewer` `debug_surface` accessor.
    pub area: u8,
}

/// One directed adjacency link, decoded to native endian. The by-value analogue of [`Link`].
#[derive(Clone, Copy)]
pub struct LinkView {
    /// The neighbouring polygon.
    pub neighbor: PolyRef,
    /// The edge index (in the source polygon's ring) this link crosses.
    pub edge: u32,
    /// The server-frame `(x, y)` portal segment the funnel crosses, or `None` for an intra-sub-tile
    /// link (the whole shared edge is the portal).
    pub portal: Option<[Vec2; 2]>,
}

/// The location of one polygon's detail sub-mesh within its sub-tile's flat detail arrays.
#[derive(Clone, Copy)]
pub struct SubMeshView {
    /// Offset of this sub-mesh's first vertex in the sub-tile's detail vertex array.
    pub base_vertex: usize,
    /// Offset of this sub-mesh's first triangle in the sub-tile's detail triangle array.
    pub base_tri: usize,
    /// Number of detail triangles in this sub-mesh.
    pub tri_count: usize,
}

/// One perimeter/seam edge, decoded to native endian. The by-value analogue of [`BorderEdge`]; the
/// currency the seam matcher ([`match_seam`], [`TileSet::stitch`]) works in, so build-time (owned) and
/// runtime (archived) both feed it the same shape.
#[derive(Clone, Copy)]
pub struct BorderEdgeView {
    /// The owning polygon.
    pub poly: PolyRef,
    /// The edge index in that polygon's ring.
    pub edge: u32,
    /// Server-frame `(x, y)` endpoints.
    pub a: Vec2,
    /// Server-frame `(x, y)` endpoints.
    pub b: Vec2,
    /// Coarse vertex heights at `a` and `b` (Detour's `overlapSlabs` seam-match input).
    pub az: f32,
    /// Coarse vertex heights at `a` and `b` (Detour's `overlapSlabs` seam-match input).
    pub bz: f32,
}

/// The read-only accessors every navmesh query needs, abstracted over owned ([`PolyNavMesh`]) vs
/// archived (`ArchivedPolyNavMesh`, in the mmap loader) storage. Build-time mutation
/// ([`PolyNavMesh::from_tile`] and friends) stays on the owned type; only the query surface goes
/// through this trait. `pub` because the generic [`TileSet`] carries the bound across the crate
/// boundary into `nav`'s backend.
pub trait MeshView {
    /// The number of coarse polygons in the graph.
    fn poly_count(&self) -> usize;
    /// Polygon `p`'s scalar fields (native endian).
    fn poly(&self, p: PolyRef) -> PolyView;
    /// The whole per-edge ring vertex array; polygon `p`'s ring is `ring()[first..first + count]`.
    fn ring(&self) -> &[Vec2];
    /// The coarse height of ring vertex `i` (parallel to [`ring`](Self::ring)).
    fn ring_z(&self, i: usize) -> f32;
    /// Polygon `p`'s outgoing adjacency links.
    fn adjacency(&self, p: PolyRef) -> impl Iterator<Item = LinkView> + '_;
    /// The polygons whose point-location grid cell contains server `(x, y)`.
    fn grid_cell(&self, x: f32, y: f32) -> impl Iterator<Item = PolyRef> + '_;
    /// Where polygon (`sub`, `local`)'s detail sub-mesh lives, or `None` if the sub-tile has none.
    fn sub_mesh(&self, sub: u32, local: u32) -> Option<SubMeshView>;
    /// Sub-tile `sub`'s detail vertices (Recast world space, as decoded).
    fn detail_vertices(&self, sub: u32) -> &[Vec3];
    /// Sub-tile `sub`'s detail triangles (local vertex indices into [`detail_vertices`](Self::detail_vertices)).
    fn detail_triangles(&self, sub: u32) -> &[[u8; 3]];
    /// This tile's OUTER perimeter edges, for [`TileSet`] stitching.
    fn border_edges(&self) -> impl Iterator<Item = BorderEdgeView> + '_;
}

impl MeshView for PolyNavMesh {
    fn poly_count(&self) -> usize {
        self.polys.len()
    }

    fn poly(&self, p: PolyRef) -> PolyView {
        let poly = &self.polys[p as usize];
        PolyView {
            sub: poly.sub,
            local: poly.local,
            first: poly.first,
            count: poly.count,
            center: poly.center,
            bmin: poly.bmin,
            bmax: poly.bmax,
            area: poly.area,
        }
    }

    fn ring(&self) -> &[Vec2] {
        &self.ring
    }

    fn ring_z(&self, i: usize) -> f32 {
        self.ring_z[i]
    }

    fn adjacency(&self, p: PolyRef) -> impl Iterator<Item = LinkView> + '_ {
        self.adjacency[p as usize].iter().map(|l| LinkView {
            neighbor: l.neighbor,
            edge: l.edge,
            portal: l.portal,
        })
    }

    fn grid_cell(&self, x: f32, y: f32) -> impl Iterator<Item = PolyRef> + '_ {
        self.grid.at(x, y).iter().copied()
    }

    fn sub_mesh(&self, sub: u32, local: u32) -> Option<SubMeshView> {
        let m = self.subs[sub as usize].detail.meshes.get(local as usize)?;
        Some(SubMeshView {
            base_vertex: m.base_vertex_index as usize,
            base_tri: m.base_triangle_index as usize,
            tri_count: m.triangle_count as usize,
        })
    }

    fn detail_vertices(&self, sub: u32) -> &[Vec3] {
        &self.subs[sub as usize].detail.vertices
    }

    fn detail_triangles(&self, sub: u32) -> &[[u8; 3]] {
        &self.subs[sub as usize].detail.triangles
    }

    fn border_edges(&self) -> impl Iterator<Item = BorderEdgeView> + '_ {
        self.border_edges.iter().map(|edge| BorderEdgeView {
            poly: edge.poly,
            edge: edge.edge,
            a: edge.a,
            b: edge.b,
            az: edge.az,
            bz: edge.bz,
        })
    }
}

// The zero-copy half: the exact same query surface over the rkyv **archive**, read in place from an
// mmap with no deserialize (see [`MeshHandle`]). Bulk geometry (`ring`, detail `vertices`/`triangles`)
// is byte-identical to the owned form (glam `Vec2`/`Vec3` and `[u8; 3]` archive as `Self`), so it is
// handed back as plain slices; scalar fields are `rkyv::rend::*_le`, decoded with `.to_native()`.
impl MeshView for ArchivedPolyNavMesh {
    fn poly_count(&self) -> usize {
        self.polys.len()
    }

    fn poly(&self, p: PolyRef) -> PolyView {
        let poly = &self.polys[p as usize];
        PolyView {
            sub: poly.sub.to_native(),
            local: poly.local.to_native(),
            first: poly.first.to_native(),
            count: poly.count.to_native(),
            center: poly.center,
            bmin: poly.bmin,
            bmax: poly.bmax,
            area: poly.area,
        }
    }

    fn ring(&self) -> &[Vec2] {
        &self.ring
    }

    fn ring_z(&self, i: usize) -> f32 {
        self.ring_z[i].to_native()
    }

    fn adjacency(&self, p: PolyRef) -> impl Iterator<Item = LinkView> + '_ {
        self.adjacency[p as usize].iter().map(|l| LinkView {
            neighbor: l.neighbor.to_native(),
            edge: l.edge.to_native(),
            portal: l.portal.as_ref().copied(),
        })
    }

    fn grid_cell(&self, x: f32, y: f32) -> impl Iterator<Item = PolyRef> + '_ {
        let ix = grid_index(self.grid.origin.0.to_native(), x);
        let iy = grid_index(self.grid.origin.1.to_native(), y);
        self.grid.cells[ix * ADT_GRID_DIM + iy]
            .iter()
            .map(|r| r.to_native())
    }

    fn sub_mesh(&self, sub: u32, local: u32) -> Option<SubMeshView> {
        let m = self.subs[sub as usize].detail.meshes.get(local as usize)?;
        Some(SubMeshView {
            base_vertex: m.base_vertex_index.to_native() as usize,
            base_tri: m.base_triangle_index.to_native() as usize,
            tri_count: m.triangle_count.to_native() as usize,
        })
    }

    fn detail_vertices(&self, sub: u32) -> &[Vec3] {
        &self.subs[sub as usize].detail.vertices
    }

    fn detail_triangles(&self, sub: u32) -> &[[u8; 3]] {
        &self.subs[sub as usize].detail.triangles
    }

    fn border_edges(&self) -> impl Iterator<Item = BorderEdgeView> + '_ {
        self.border_edges.iter().map(|edge| BorderEdgeView {
            poly: edge.poly.to_native(),
            edge: edge.edge.to_native(),
            a: edge.a,
            b: edge.b,
            az: edge.az.to_native(),
            bz: edge.bz.to_native(),
        })
    }
}

/// The server-frame `(x, y)` vertices of polygon `p`'s ring.
fn poly_ring<M: MeshView>(m: &M, p: PolyRef) -> &[Vec2] {
    let poly = m.poly(p);
    &m.ring()[poly.first as usize..(poly.first + poly.count) as usize]
}

/// Whether server `(x, y)` lies inside convex polygon `p`'s `(x, y)` footprint. Winding-agnostic:
/// the point is inside iff it is on the same side of every directed edge (all cross products share
/// a sign), within [`CONTAIN_EPS`].
#[expect(
    clippy::many_single_char_names,
    reason = "a/b are the edge endpoints and x/y the query point — the natural geometry names"
)]
fn point_in_poly<M: MeshView>(m: &M, p: PolyRef, x: f32, y: f32) -> bool {
    let ring = poly_ring(m, p);
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let (mut saw_pos, mut saw_neg) = (false, false);
    for i in 0..n {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        let cross = (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x);
        if cross > CONTAIN_EPS {
            saw_pos = true;
        } else if cross < -CONTAIN_EPS {
            saw_neg = true;
        }
        if saw_pos && saw_neg {
            return false;
        }
    }
    true
}

/// The detail-mesh height of polygon `p` at server `(x, y)` — barycentric over the containing detail
/// triangle — or `None` when no detail triangle covers `(x, y)`. upstream(dep): Detour
/// `dtNavMeshQuery::getPolyHeight` / `closestPointOnDetailEdges`.
fn poly_height<M: MeshView>(m: &M, p: PolyRef, x: f32, y: f32) -> Option<f32> {
    let poly = m.poly(p);
    let sm = m.sub_mesh(poly.sub, poly.local)?;
    let verts = m.detail_vertices(poly.sub);
    let tris = m.detail_triangles(poly.sub);
    let vert = |i: u8| recast_to_server(verts[sm.base_vertex + i as usize]);
    for tri in tris.iter().skip(sm.base_tri).take(sm.tri_count) {
        if let Some(h) = tri_height(vert(tri[0]), vert(tri[1]), vert(tri[2]), x, y) {
            return Some(h);
        }
    }
    None
}

/// The polygon containing server `(x, y)` nearest `hint_z` in height, else the nearest polygon whose
/// footprint contains `(x, y)`. `None` when no polygon covers `(x, y)`. upstream(dep): Detour
/// `dtNavMeshQuery::findNearestPoly` (restricted to the containing polygon).
fn nearest_poly<M: MeshView>(m: &M, x: f32, y: f32, hint_z: f32) -> Option<PolyRef> {
    let mut best: Option<(PolyRef, f32)> = None;
    for p in m.grid_cell(x, y) {
        let poly = m.poly(p);
        if x < poly.bmin.x - CONTAIN_EPS
            || x > poly.bmax.x + CONTAIN_EPS
            || y < poly.bmin.y - CONTAIN_EPS
            || y > poly.bmax.y + CONTAIN_EPS
            || !point_in_poly(m, p, x, y)
        {
            continue;
        }
        // Prefer the vertically-nearest surface (a point under an overpass resolves to the floor it
        // sits on). Fall back to 0 vertical error when the detail mesh has no sample here.
        let dz = poly_height(m, p, x, y).map_or(0.0, |h| (h - hint_z).abs());
        if best.is_none_or(|(_, bd)| dz < bd) {
            best = Some((p, dz));
        }
    }
    best.map(|(p, _)| p)
}

/// The mesh height at server `(x, y)` nearest `hint_z`, or `None` off-mesh.
fn height_at<M: MeshView>(m: &M, x: f32, y: f32, hint_z: f32) -> Option<f32> {
    let mut best: Option<f32> = None;
    for p in m.grid_cell(x, y) {
        if !point_in_poly(m, p, x, y) {
            continue;
        }
        if let Some(h) = poly_height(m, p, x, y)
            && best.is_none_or(|b: f32| (h - hint_z).abs() < (b - hint_z).abs())
        {
            best = Some(h);
        }
    }
    best
}

/// Whether server `(x, y)` lies on any polygon's walkable footprint.
fn contains<M: MeshView>(m: &M, point: NavPoint) -> bool {
    m.grid_cell(point.0, point.1)
        .any(|p| point_in_poly(m, p, point.0, point.1))
}

/// A random walkable point within `radius` of `center`, or `None` if none of the samples land on the
/// mesh. Samples uniformly over the disk and keeps the first on-mesh hit.
fn random_point_around<M: MeshView>(m: &M, center: NavPoint, radius: f32) -> Option<NavPoint> {
    let mut rng = rand::rng();
    for _ in 0..RANDOM_SAMPLES {
        let angle = rng.random_range(0.0..std::f32::consts::TAU);
        // sqrt for a uniform distribution over the disk (not clustered at the centre).
        let r = radius * rng.random_range(0.0f32..1.0).sqrt();
        let (x, y) = (center.0 + r * angle.cos(), center.1 + r * angle.sin());
        if let Some(z) = height_at(m, x, y, center.2) {
            return Some((x, y, z));
        }
    }
    None
}

// ── Read-only tooling accessors (the `nav-viewer` inspector) ─────────────────────────────────────
// Generic over storage so the inspector renders exactly what the runtime queries — the owned mesh in
// tests, the mmapped archive in a live map.

/// The full walkable surface as server-frame detail triangles, each tagged with its coarse polygon
/// and area. This is the exact triangulation [`poly_height`] samples, so what the viewer draws is
/// what the server queries.
fn debug_surface<M: MeshView>(m: &M) -> Vec<DebugTri> {
    let mut out = Vec::new();
    for pi in 0..m.poly_count() {
        let pr = PolyRef::try_from(pi).unwrap_or(NO_LINK);
        let poly = m.poly(pr);
        let Some(sm) = m.sub_mesh(poly.sub, poly.local) else {
            continue;
        };
        let verts = m.detail_vertices(poly.sub);
        let tris = m.detail_triangles(poly.sub);
        let vert = |i: u8| recast_to_server(verts[sm.base_vertex + i as usize]);
        for tri in tris.iter().skip(sm.base_tri).take(sm.tri_count) {
            out.push(DebugTri {
                verts: [vert(tri[0]), vert(tri[1]), vert(tri[2])],
                poly: pr,
                area: poly.area,
            });
        }
    }
    out
}

/// The ADT's OUTER perimeter edges (no link of any kind) as server-frame segments, Z lifted from the
/// owner polygon's detail mesh. Rendering these reveals holes and unstitched ADT seams — a leg that
/// dies at a border edge is a stitching gap, not a query bug.
fn debug_border_edges<M: MeshView>(m: &M) -> Vec<[Vec3; 2]> {
    m.border_edges()
        .map(|edge| {
            let za = poly_height(m, edge.poly, edge.a.x, edge.a.y).unwrap_or(0.0);
            let zb = poly_height(m, edge.poly, edge.b.x, edge.b.y).unwrap_or(0.0);
            [
                Vec3::new(edge.a.x, edge.a.y, za),
                Vec3::new(edge.b.x, edge.b.y, zb),
            ]
        })
        .collect()
}

/// The cross-sub-tile seam portals (the overlap intervals `connect_ext_links` records) as server-frame
/// segments, Z lifted from the owning polygon. Rendering them shows where the independently-
/// triangulated sub-tiles actually stitched.
fn debug_seam_portals<M: MeshView>(m: &M) -> Vec<[Vec3; 2]> {
    let mut out = Vec::new();
    for p in 0..m.poly_count() {
        let pr = PolyRef::try_from(p).unwrap_or(NO_LINK);
        for link in m.adjacency(pr) {
            if let Some(portal) = link.portal {
                let za = poly_height(m, pr, portal[0].x, portal[0].y).unwrap_or(0.0);
                let zb = poly_height(m, pr, portal[1].x, portal[1].y).unwrap_or(0.0);
                out.push([
                    Vec3::new(portal[0].x, portal[0].y, za),
                    Vec3::new(portal[1].x, portal[1].y, zb),
                ]);
            }
        }
    }
    out
}

/// A per-polygon reachability mask: BFS over the link graph from `seed`, `true` where a polygon is
/// walk-connected to it. This is the flood that makes disconnected islands (the Orgrimmar inn crevice,
/// a sealed instance room) visible. Intra-ADT only — cross-ADT reachability is a [`TileSet`] concern.
fn reachable_from<M: MeshView>(m: &M, seed: PolyRef) -> Vec<bool> {
    let mut visited = vec![false; m.poly_count()];
    let Some(slot) = visited.get_mut(seed as usize) else {
        return visited;
    };
    *slot = true;
    let mut stack = vec![seed];
    while let Some(p) = stack.pop() {
        for link in m.adjacency(p) {
            if let Some(s) = visited.get_mut(link.neighbor as usize)
                && !*s
            {
                *s = true;
                stack.push(link.neighbor);
            }
        }
    }
    visited
}

impl PolyNavMesh {
    /// Loads a flattened navmesh from its `.navtile` payload for ADT tile `adt`. The expensive
    /// per-sub-tile flattening ([`from_tile`](Self::from_tile)) now runs once at build time and its
    /// result is archived, so load is a single bulk rkyv deserialize rather than postcard's
    /// per-element walk plus a re-flatten — this is the nav-load hot path.
    ///
    /// # Errors
    /// Returns [`QueryError::Format`] if the header is wrong, the archive is malformed, or the baked
    /// origin does not match `adt` (a stale / mismatched tile file).
    #[expect(
        clippy::cast_precision_loss,
        reason = "ADT tile indices are small integers (0..=63), exactly representable in f32"
    )]
    pub fn from_bytes(bytes: &[u8], adt: (i32, i32)) -> Result<Self, QueryError> {
        let mut mesh = Self::decode_archive(bytes)?;
        mesh.climb = navtile_header_climb(bytes, nav_build::TERRAIN_AGENT_CLIMB)?;
        // Cheap wrong-tile guard: the origin baked at build must match the tile the loader asked for.
        // Compared with a coarse tolerance, never exact float equality.
        let expected = (
            (32 - adt.0) as f32 * ADT_SIZE,
            (32 - adt.1) as f32 * ADT_SIZE,
        );
        if (mesh.origin.0 - expected.0).abs() + (mesh.origin.1 - expected.1).abs() > 1.0 {
            return Err(QueryError::Format(format!(
                "navtile origin {:?} != expected {expected:?} for adt {adt:?}",
                mesh.origin
            )));
        }
        Ok(mesh)
    }

    /// Loads a game-object model's navmesh (a transport deck, an elevator car) from the bytes
    /// [`to_bytes`](Self::to_bytes) wrote for a [`from_model_tile`](Self::from_model_tile) mesh. A
    /// model mesh sits in the model's own frame, not on the ADT grid, so there is no tile origin to
    /// check it against.
    ///
    /// # Errors
    /// Returns [`QueryError::Format`] if the header is wrong or the archive is malformed.
    ///
    /// upstream: classic/src/game/MotionGenerators/MoveMap.cpp `MMapManager::loadGameObject`
    pub fn from_model_bytes(bytes: &[u8]) -> Result<Self, QueryError> {
        let mut mesh = Self::decode_archive(bytes)?;
        mesh.climb = navtile_header_climb(bytes, nav_build::MODEL_AGENT_CLIMB)?;
        Ok(mesh)
    }

    /// The header check and rkyv decode shared by [`from_bytes`](Self::from_bytes) and
    /// [`from_model_bytes`](Self::from_model_bytes).
    #[expect(
        clippy::indexing_slicing,
        reason = "`header` is the length-checked first NAVTILE_HEADER_LEN bytes; indices below are < 16"
    )]
    fn decode_archive(bytes: &[u8]) -> Result<Self, QueryError> {
        navtile_header_climb(bytes, 0.0)?;
        // The Stage-1 load deserializes into an owned mesh, so it copies the body into an `AlignedVec`
        // first (a file read into a `Vec` has no alignment guarantee). One bulk memcpy — trivial next
        // to the per-element decode it replaces; the header pad makes a future in-place mmap load skip
        // even this copy.
        let mut aligned = rkyv::util::AlignedVec::<16>::new();
        aligned.extend_from_slice(&bytes[NAVTILE_HEADER_LEN..]);
        let mesh = rkyv::from_bytes::<Self, rkyv::rancor::Error>(&aligned)
            .map_err(|err| QueryError::Format(format!("navtile rkyv decode: {err}")))?;
        Ok(mesh)
    }

    /// Serializes this (already-flattened) navmesh to the `.navtile` byte format: the shared nav
    /// header then the rkyv archive of `self`. Written once at build time by the extractor (via
    /// [`from_tile`](Self::from_tile)); the runtime reads it back with [`from_bytes`](Self::from_bytes).
    ///
    /// # Errors
    /// Returns [`QueryError::Format`] if rkyv serialization fails.
    pub fn to_bytes(&self) -> Result<Vec<u8>, QueryError> {
        let body = rkyv::to_bytes::<rkyv::rancor::Error>(self)
            .map_err(|err| QueryError::Format(format!("navtile rkyv encode: {err}")))?;
        let mut out = Vec::with_capacity(NAVTILE_HEADER_LEN + body.len());
        out.extend_from_slice(&NAV_FORMAT_MAGIC);
        out.extend_from_slice(&NAV_FORMAT_VERSION.to_le_bytes());
        out.push(KIND_POLYNAV);
        out.resize(NAVTILE_CLIMB_AT, 0);
        out.extend_from_slice(&self.climb.to_le_bytes());
        out.resize(NAVTILE_HEADER_LEN, 0); // zero-pad to a 16-aligned body (mmap-ready)
        out.extend_from_slice(&body);
        Ok(out)
    }

    /// Builds the navmesh from an already-decoded tile for ADT tile `adt`.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "ADT tile indices are small integers (0..=63), exactly representable in f32"
    )]
    pub fn from_tile(tile: NavmeshTile, adt: (i32, i32)) -> Self {
        let origin = (
            (32 - adt.0) as f32 * ADT_SIZE,
            (32 - adt.1) as f32 * ADT_SIZE,
        );
        Self::flatten(tile, TileFrame::Adt(origin))
    }

    /// Builds the navmesh of a game-object model (a transport deck, an elevator car) from its
    /// generated single-sub-mesh tile (`nav_build::generate_model_navmesh`). The mesh stays in the
    /// model's own frame — the frame a passenger's transport offset is written in — so its
    /// point-location grid is anchored at the walkable surface's own high corner rather than an ADT's.
    ///
    /// A model tile is built in upstream's model frame, Recast `(y, z, x)` of the model point, half
    /// a turn about the vertical from the terrain frame every query reads (`(-y, z, -x)`). Its
    /// vertices are turned back here: the detail vertices by `(-x, y, -z)` in the Recast frame, the
    /// coarse ones by `(-x, -y, z)` once in the server frame.
    ///
    /// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::buildGameObject`
    /// (`dtCreateNavMeshData` over the one model tile), TerrainBuilder.cpp
    /// `TerrainBuilder::copyVertices`
    #[must_use]
    pub fn from_model_tile(tile: NavmeshTile) -> Self {
        Self::flatten(tile, TileFrame::Model)
    }

    /// Flattens a tile's sub-meshes into the world-space polygon graph. For an ADT tile the grid's
    /// high corner is the ADT's; a model mesh belongs to no ADT, so it takes the polygons' own
    /// `(x, y)` maximum, and its vertices are turned from the model frame into the terrain frame.
    fn flatten(tile: NavmeshTile, frame: TileFrame) -> Self {
        let mut subs: Vec<SubData> = Vec::with_capacity(tile.submeshes.len());
        let mut by_pos: HashMap<(u8, u8), u32> = HashMap::with_capacity(tile.submeshes.len());
        let mut polys: Vec<Poly> = Vec::new();
        let mut ring: Vec<Vec2> = Vec::new();
        let mut ring_z: Vec<f32> = Vec::new();
        let mut adjacency: Vec<Vec<Link>> = Vec::new();

        for (si, sub) in tile.submeshes.into_iter().enumerate() {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "sub-tile count is <= SUBTILES_PER_ADT² = 16"
            )]
            let si = si as u32;
            let pm = &sub.poly;
            let nvp = pm.max_vertices_per_polygon as usize;
            let np = pm.polygon_count();
            let base = PolyRef::try_from(polys.len()).unwrap_or(NO_LINK);
            by_pos.insert(sub.sub, si);

            // A sub-tile's polygons are dense (Recast never emits a coarse polygon with <3 verts), so
            // the global ref of local polygon `lp` is exactly `base + lp` — no skip/remap table needed.
            for lp in 0..np {
                let vslice = &pm.polygons[lp * nvp..lp * nvp + nvp];
                let nslice = &pm.polygon_neighbors[lp * nvp..lp * nvp + nvp];
                let first = PolyRef::try_from(ring.len()).unwrap_or(0);
                let (mut bmin, mut bmax) =
                    (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
                let mut centroid = Vec2::ZERO;
                let mut links: Vec<Link> = Vec::new();
                let mut count = 0u32;
                for slot in 0..nvp {
                    if vslice[slot] == PolygonNavmesh::NO_INDEX {
                        break;
                    }
                    let v = frame.coarse_server(coarse_vertex_server(
                        pm,
                        pm.vertices[vslice[slot] as usize],
                    ));
                    let xy = Vec2::new(v.x, v.y);
                    ring.push(xy);
                    ring_z.push(v.z);
                    // A neighbour value with the border flag set (or the 0xffff no-connection) is a
                    // wall or an as-yet-unstitched seam edge; a value below it is a real intra-sub-tile
                    // link (the whole shared edge is the portal, so `portal: None`).
                    let nb = nslice[slot];
                    if nb & BORDER_FLAG == 0 {
                        links.push(Link {
                            neighbor: base + PolyRef::from(nb),
                            edge: count,
                            portal: None,
                        });
                    }
                    bmin = bmin.min(xy);
                    bmax = bmax.max(xy);
                    centroid += xy;
                    count += 1;
                }
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "a coarse polygon has 3..=6 vertices"
                )]
                let center = centroid / count as f32;
                polys.push(Poly {
                    sub: si,
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "a sub-tile's polygon count is far below u32::MAX"
                    )]
                    local: lp as u32,
                    first,
                    count,
                    center,
                    bmin,
                    bmax,
                    area: pm.areas.get(lp).map_or(0, |a| a.0),
                });
                adjacency.push(links);
            }
            subs.push(SubData {
                detail: frame.terrain_detail(sub.detail),
                pos: sub.sub,
            });
        }

        let origin = match frame {
            TileFrame::Adt(origin) => origin,
            TileFrame::Model => polys
                .iter()
                .fold((f32::NEG_INFINITY, f32::NEG_INFINITY), |hi, p| {
                    (hi.0.max(p.bmax.x), hi.1.max(p.bmax.y))
                }),
        };
        let grid = build_grid(&polys, origin);
        let mut mesh = Self {
            subs,
            polys,
            ring,
            ring_z,
            adjacency,
            by_pos,
            origin,
            grid,
            border_edges: Vec::new(),
            climb: frame.default_climb(),
        };
        mesh.connect_ext_links();
        mesh.border_edges = mesh.compute_border_edges();
        mesh
    }

    /// The number of coarse polygons in the graph (a coverage proxy for tests).
    #[must_use]
    pub fn poly_count(&self) -> usize {
        self.polys.len()
    }

    /// This mesh, recording that its tile was built with an agent climb of `climb` yards (its
    /// generator config's `walkableClimb`), which [`to_bytes`](Self::to_bytes) writes into the
    /// navtile.
    ///
    /// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::buildMoveMapTile`
    /// (`params.walkableClimb = config.walkableClimb * config.ch`)
    #[must_use]
    pub fn with_agent_climb(mut self, climb: f32) -> Self {
        self.climb = climb;
        self
    }

    /// The agent climb (yards) the tile was built with: Detour's `dtMeshHeader::walkableClimb`.
    #[must_use]
    pub fn agent_climb(&self) -> f32 {
        self.climb
    }

    /// The coarse vertex heights of polygon `p`'s ring (parallel to the ring vertices) — the seam
    /// matcher carries these onto its [`BorderEdge`]s for the height-overlap test. Build-time only, so
    /// it stays a concrete owned method (the archived query surface never reads `ring_z`).
    fn poly_ring_z(&self, p: PolyRef) -> &[f32] {
        let poly = &self.polys[p as usize];
        &self.ring_z[poly.first as usize..(poly.first + poly.count) as usize]
    }

    /// The mesh height at server `(x, y)` nearest `hint_z`, or `None` off-mesh.
    #[must_use]
    pub fn height_at(&self, x: f32, y: f32, hint_z: f32) -> Option<f32> {
        height_at(self, x, y, hint_z)
    }

    /// Whether server `(x, y)` lies on any polygon's walkable footprint.
    #[must_use]
    pub fn contains(&self, point: NavPoint) -> bool {
        contains(self, point)
    }

    /// A random walkable point within `radius` of `center`, or `None` if none of the samples land on
    /// the mesh. Samples uniformly over the disk and keeps the first on-mesh hit.
    #[must_use]
    pub fn random_point_around(&self, center: NavPoint, radius: f32) -> Option<NavPoint> {
        random_point_around(self, center, radius)
    }

    /// Links coarse-polygon border edges lying on a shared sub-tile seam to the overlapping border
    /// edge of the neighbouring sub-tile, recording the overlap interval as the funnel's portal.
    ///
    /// The 8×8 sub-tiles are triangulated independently, so two meshes meeting along a seam do **not**
    /// share vertices (the T-junction problem that defeated polyanya's vertex-stitch). Instead we match
    /// by **edge overlap**: a border edge sitting on a seam line is linked to every border edge of the
    /// neighbour sub-tile that lies on the same line and overlaps it, and the shared sub-segment becomes
    /// the portal. Each internal seam is visited once (each sub-tile's east + south side).
    /// upstream(dep): Detour `dtNavMesh::connectExtLinks` / `findConnectingPolys`.
    fn connect_ext_links(&mut self) {
        // Collect each sub-tile's border edges once (an edge with no intra-sub-tile link).
        let mut border: Vec<Vec<BorderEdgeView>> =
            (0..self.subs.len()).map(|_| Vec::new()).collect();
        for p in 0..self.polys.len() {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "polygon count per ADT is far below u32::MAX"
            )]
            let pr = p as PolyRef;
            let poly = &self.polys[p];
            for edge in 0..poly.count {
                if self.adjacency[p]
                    .iter()
                    .any(|l| l.portal.is_none() && l.edge == edge)
                {
                    continue; // has an intra-sub-tile neighbour across this edge — not a border.
                }
                let r = poly_ring(self, pr);
                let rz = self.poly_ring_z(pr);
                let n = r.len();
                let a = r[edge as usize];
                let b = r[(edge as usize + 1) % n];
                border[poly.sub as usize].push(BorderEdgeView {
                    poly: pr,
                    edge,
                    a,
                    b,
                    az: rz[edge as usize],
                    bz: rz[(edge as usize + 1) % n],
                });
            }
        }

        let (ox, oy) = self.origin;
        let seam = SUBTILE_SIZE;
        let positions: Vec<(u8, u8)> = self.subs.iter().map(|s| s.pos).collect();
        let mut new_links: Vec<(PolyRef, Link)> = Vec::new();
        for (si, &(sx, sy)) in positions.iter().enumerate() {
            let east_seam_x = ox - f32::from(sx) * seam - seam;
            let south_seam_y = oy - f32::from(sy) * seam - seam;
            // East seam, shared with (sx+1, sy) at server x = east_seam_x (along y).
            if let Some(&nb) = self.by_pos.get(&(sx + 1, sy)) {
                match_seam(
                    Axis::X,
                    east_seam_x,
                    &border[si],
                    &border[nb as usize],
                    &mut new_links,
                );
            }
            // South seam, shared with (sx, sy+1) at server y = south_seam_y (along x).
            if let Some(&nb) = self.by_pos.get(&(sx, sy + 1)) {
                match_seam(
                    Axis::Y,
                    south_seam_y,
                    &border[si],
                    &border[nb as usize],
                    &mut new_links,
                );
            }
        }
        // `match_seam` already enforced Detour's height-overlap rule (`overlapSlabs`) on the edge
        // vertex heights, so every link here is between surfaces on the same level — no post-hoc gate.
        for (owner, link) in new_links {
            self.adjacency[owner as usize].push(link);
        }
    }

    /// The total number of cross-sub-tile seam links (a test/coverage probe).
    #[must_use]
    pub fn ext_link_count(&self) -> usize {
        self.adjacency
            .iter()
            .flatten()
            .filter(|l| l.portal.is_some())
            .count()
    }

    /// The full walkable surface as server-frame detail triangles (see [`debug_surface`]). Read-only
    /// tooling accessor.
    #[doc(hidden)]
    #[must_use]
    pub fn debug_surface(&self) -> Vec<DebugTri> {
        debug_surface(self)
    }

    /// The ADT's OUTER perimeter edges as server-frame segments (see [`debug_border_edges`]).
    /// Read-only tooling accessor.
    #[doc(hidden)]
    #[must_use]
    pub fn debug_border_edges(&self) -> Vec<[Vec3; 2]> {
        debug_border_edges(self)
    }

    /// The cross-sub-tile seam portals as server-frame segments (see [`debug_seam_portals`]).
    /// Read-only tooling accessor.
    #[doc(hidden)]
    #[must_use]
    pub fn debug_seam_portals(&self) -> Vec<[Vec3; 2]> {
        debug_seam_portals(self)
    }

    /// A per-polygon reachability mask (see [`reachable_from`]). Read-only tooling accessor.
    #[doc(hidden)]
    #[must_use]
    pub fn reachable_from(&self, seed: PolyRef) -> Vec<bool> {
        reachable_from(self, seed)
    }

    /// The coarse polygon under server point `p` (nearest in height to `p.2`), for click-picking a
    /// flood seed. Read-only tooling accessor.
    #[doc(hidden)]
    #[must_use]
    pub fn poly_at(&self, p: NavPoint) -> Option<PolyRef> {
        nearest_poly(self, p.0, p.1, p.2)
    }

    /// Computes this tile's OUTER border edges: edges with no link of any kind — the ADT perimeter
    /// that faces neighbouring ADTs (intra-sub-tile seams already carry links from
    /// `connect_ext_links`). Run once at load; the result is cached in [`border_edges`](Self::border_edges).
    /// A [`TileSet`] matches these against an adjacent tile's perimeter to stitch the two ADTs, exactly
    /// as `connect_ext_links` stitches sub-tiles inside one ADT. upstream(dep): the border edges
    /// Detour's `connectExtLinks` walks per tile side.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "polygon/edge counts per ADT are far below u32::MAX"
    )]
    fn compute_border_edges(&self) -> Vec<BorderEdge> {
        let mut out = Vec::new();
        for p in 0..self.polys.len() {
            let pr = p as PolyRef;
            let ring = poly_ring(self, pr);
            let ring_z = self.poly_ring_z(pr);
            let n = ring.len();
            for edge in 0..n {
                if self.adjacency[p].iter().any(|l| l.edge == edge as u32) {
                    continue; // already linked (intra-sub-tile neighbour or internal seam).
                }
                out.push(BorderEdge {
                    poly: pr,
                    edge: edge as u32,
                    a: ring[edge],
                    b: ring[(edge + 1) % n],
                    az: ring_z[edge],
                    bz: ring_z[(edge + 1) % n],
                });
            }
        }
        out
    }
}

/// Node-pool ceiling for one A\* search — the fixed budget that bounds a query. This is a **ceiling,
/// not a per-query cost**: a short path terminates in tens–hundreds of nodes regardless; only a long
/// cross-ADT-diagonal leg approaches it. Detour's default is 2048, but our per-ADT graph is a single
/// large mesh (≈62k polygons on a dense ADT, vs Detour's small per-tile graphs), so a bigger pool is
/// needed to route the longest intra-ADT legs. Measured on real Kalimdor tiles: routing completeness
/// climbs from ~56% (4096) to a plateau of ~81% at 16384 on the densest 30k-polygon ADT (the residue
/// is genuinely disconnected terrain — separate landmasses / water). On exhaustion the search returns
/// the best partial corridor (the facade then straight-legs). upstream(dep): Detour
/// `dtNavMeshQuery::init` node-pool sizing.
const MAX_NODES: usize = 65_536;
/// A\* heuristic weight (`< 1` keeps it admissible). upstream(dep): Detour `H_SCALE`.
const H_SCALE: f32 = 0.999;
/// Cost per yard CLIMBED in the corridor A* (uphill only). The base cost was pure 2D, so dropping onto
/// a buried surface and climbing back was free — the pathfinder took it as a shortcut ("dives under the
/// WMO"). A bot can freely fall/jump DOWN, so descent is not penalized (a down shortcut is valid); but
/// climbing costs, so a route that must climb back UP out of a buried pocket loses to a flat route on
/// the real surface when one exists. A genuine ramp (zeppelin tower — no flat alternative) is still
/// taken because A* has no cheaper option.
const VERT_UP_WEIGHT: f32 = 0.0;
/// Cost per yard DESCENDED — near-free: a bot can drop down, so a downward shortcut stays cheap. A hair
/// above zero only so two otherwise-equal routes prefer the flatter one.
const VERT_DOWN_WEIGHT: f32 = 0.0;
/// Whether the corridor A\* applies a vertical (level-change) penalty at all. When both weights are
/// zero the penalty is a no-op, so the per-neighbour `poly_height` sample it needs (a detail-triangle
/// barycentric loop, run for every expanded edge — a large slice of the A\* cost) is pure waste; this
/// compile-time flag lets the optimiser drop it entirely. Flip a weight non-zero and it reactivates.
const VERT_PENALTY: bool = VERT_UP_WEIGHT != 0.0 || VERT_DOWN_WEIGHT != 0.0;
/// Spacing (yards) between samples when densifying a path for `find_path_smooth`.
const SMOOTH_STEP: f32 = 3.0;
/// Hard ceiling on the number of densified samples per corridor segment. A real corridor segment
/// spans at most a couple of ADTs (well under ~2000 yd → ~700 samples), so this never clips a
/// legitimate path. It exists purely as a safety fuse: if a corrupt navmesh yields a segment endpoint
/// at a non-finite or absurd coordinate, `(len / SMOOTH_STEP) as u32` saturates toward `u32::MAX`
/// (≈4.29 billion) and the densify loop would push billions of points — tens of GB in a single call,
/// OOM-killing the server. Clamping degrades such a segment to its endpoints instead of crashing.
const MAX_SMOOTH_STEPS: u32 = 4096;
/// Sentinel parent for the A\* start node.
const NO_PARENT: u32 = u32::MAX;

/// Walks an A\* parent chain from `last_best` back to the root, returning the node indices
/// best-first (root → `last_best`). Returns `None` if the chain runs longer than `node_count`
/// hops — impossible for an acyclic chain (each node appears at most once), so a longer walk
/// proves the re-parenting in the expansion loop formed a **cycle** in the parent links (the same
/// Detour `getPathToNode` failure class: updating a re-visited node's parent can point it at its
/// own descendant, because node costs are measured from portal midpoints that move on re-parent).
/// Without this bound the walk pushes indices forever — the 2026-08-03 production OOM was exactly
/// this loop growing a corridor Vec to 16 GiB and aborting on its doubling to 32 GiB.
/// Rejects a route whose endpoints carry a non-finite coordinate (a corrupt entity position or nav
/// artifact). NaN poisons every cost comparison in the A\* — `total >= best` is false for NaN, so
/// re-parenting churns unconditionally — and a NaN goal makes the heuristic meaningless. Warn and
/// fail the path; the caller straight-legs, same as any unreachable goal.
fn route_endpoints_finite(from: NavPoint, to: NavPoint) -> bool {
    let finite = [from.0, from.1, from.2, to.0, to.1, to.2]
        .iter()
        .all(|c| c.is_finite());
    if !finite {
        tracing::warn!(?from, ?to, "nav route rejected: non-finite endpoint");
    }
    finite
}

fn collect_parent_chain(
    parent_of: impl Fn(u32) -> u32,
    last_best: u32,
    node_count: usize,
) -> Option<Vec<u32>> {
    let mut chain = vec![last_best];
    while let Some(&node) = chain.last() {
        let parent = parent_of(node);
        if parent == NO_PARENT {
            break;
        }
        if chain.len() > node_count {
            return None; // cycle — see the doc comment
        }
        chain.push(parent);
    }
    chain.reverse();
    Some(chain)
}

/// One A\* search node (Detour `dtNode`): a polygon, the cost to reach it, and the parent it was
/// reached from. `pos` is the midpoint of the portal crossed to enter — the point costs are measured
/// from, so the search optimises portal-to-portal distance (Detour's cost model).
struct Node {
    poly: PolyRef,
    pos: Vec2,
    /// Detail-mesh height at [`pos`](Self::pos) on this polygon — the vertical coordinate the cost
    /// uses so a level-change (dropping to a buried surface) is penalized.
    z: f32,
    cost: f32,
    total: f32,
    parent: u32,
    closed: bool,
}

/// A binary-heap frontier entry, ordered so [`BinaryHeap`](std::collections::BinaryHeap) (a max-heap)
/// yields the **smallest** total cost first.
struct HeapItem {
    total: f32,
    node: u32,
}
impl PartialEq for HeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.node == other.node && self.total.total_cmp(&other.total) == std::cmp::Ordering::Equal
    }
}
impl Eq for HeapItem {}
impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other
            .total
            .total_cmp(&self.total)
            .then_with(|| self.node.cmp(&other.node))
    }
}
impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PolyNavMesh {
    /// The walkable path from `from` to `to` as string-pulled corner waypoints, or `None` when there
    /// is no route within this ADT (the facade straight-legs on `None`). upstream(dep): Detour
    /// `findPath` → `findStraightPath`.
    #[must_use]
    pub fn find_path(&self, from: NavPoint, to: NavPoint) -> Option<Vec<NavPoint>> {
        find_path(self, from, to)
    }

    /// Like [`find_path`](Self::find_path) but a dense, surface-hugging path: each straight-path
    /// segment is subdivided at ~[`SMOOTH_STEP`]-yard spacing with height re-sampled per point, so a
    /// mover follows the terrain instead of cutting a chord across it.
    #[must_use]
    pub fn find_path_smooth(&self, from: NavPoint, to: NavPoint) -> Option<Vec<NavPoint>> {
        find_path_smooth(self, from, to)
    }

    /// The reference `PathFinder`'s route across this mesh for a mover whose polygon filter is
    /// `filter`, as dense surface-hugging points. Unlike [`find_path_smooth`](Self::find_path_smooth)
    /// it does not need both ends on a polygon:
    ///
    /// - each end is located by `findNearestPoly` within a 5-yard box, then a 10-yard one, on the
    ///   polygons the filter admits;
    /// - an end more than 7 yards from its polygon makes the route INCOMPLETE: the goal moves to the
    ///   closest point of the goal polygon;
    /// - start and goal on one polygon is the straight leg between them;
    /// - a goal the filter's polygons cannot reach is a partial route to the point of the last
    ///   polygon reached nearest the goal (`findPath`'s best node, `findStraightPath`'s end clamp).
    ///
    /// `None` only when an end has no polygon in reach, or the corridor search fails outright —
    /// upstream's `BuildShortcut` + `PATHFIND_NOPATH`.
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
    /// (:386-790) and `PathFinder::getPolyByLocation` (:337-384, `NearPolySearchBound` /
    /// `FarPolySearchBound`, PathFinder.h:58-59); upstream(dep): Detour
    /// `dtNavMeshQuery::findNearestPoly` / `findPath` / `findStraightPath`
    #[must_use]
    pub fn find_path_filtered(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
    ) -> Option<Vec<NavPoint>> {
        self.route_filtered(from, to, filter)
            .map(|route| route.points)
    }

    /// [`find_path_filtered`](Self::find_path_filtered) with the route's [`FilteredRoute::complete`]
    /// verdict — upstream's `PATHFIND_NORMAL` against `PATHFIND_INCOMPLETE`.
    #[must_use]
    pub fn route_filtered(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
    ) -> Option<FilteredRoute> {
        self.route_filtered_avoiding(from, to, filter, &[])
    }

    /// [`route_filtered`](Self::route_filtered) with the polygons `zones` touch made dearer to cross
    /// ([`AvoidZone`]): the route bends around them when it can. No zones is exactly
    /// [`route_filtered`](Self::route_filtered).
    #[must_use]
    pub fn route_filtered_avoiding(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
        zones: &[AvoidZone],
    ) -> Option<FilteredRoute> {
        route_filtered(self, from, to, filter, zones, self.climb)
    }
}

/// A route the reference `PathFinder` builds under a mover's filter, with its path type.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath` — the
/// `m_type` it settles on once both ends have a polygon (`PATHFIND_NOPATH` is the `None` around
/// this)
#[derive(Debug, Clone, PartialEq)]
pub struct FilteredRoute {
    /// The dense surface-hugging points, from the start to where the route ends.
    pub points: Vec<NavPoint>,
    /// `PATHFIND_NORMAL`: the corridor reached the goal polygon and neither end lay more than
    /// `farFromPoly`'s 7 yards off its polygon. `false` is `PATHFIND_INCOMPLETE` — a partial route
    /// toward a goal out of reach, or one whose goal was pulled onto the goal polygon.
    pub complete: bool,
    /// The end `farFromPoly`'s shortcut arm tests, when an end lay more than 7 yards off its
    /// polygon: the start when it did, else the goal. The caller decides from it whether the mover
    /// swims (that end under water) or flies (not) the straight line instead
    /// (`PATHFIND_NORMAL | PATHFIND_NOT_USING_PATH`); otherwise the route stands, INCOMPLETE.
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
    /// (`Vector3 p = (distToStartPoly > 7.0f) ? startPos : endPos;`)
    pub far_end: Option<RouteEnd>,
}

/// One end of a route. upstream: `PathFinder`'s `startPos` / `endPos`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteEnd {
    /// Where the route starts.
    Start,
    /// The goal the route was asked for.
    Goal,
}

/// The end `farFromPoly` names from each end's distance to its polygon: the start when it lies
/// further than [`FAR_FROM_POLY`] off, else the goal when it does, else neither.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
/// (`bool farFromPoly = (distToStartPoly > 7.0f || distToEndPoly > 7.0f);`)
fn far_end(start_dist: f32, end_dist: f32) -> Option<RouteEnd> {
    if start_dist > FAR_FROM_POLY {
        Some(RouteEnd::Start)
    } else if end_dist > FAR_FROM_POLY {
        Some(RouteEnd::Goal)
    } else {
        None
    }
}

/// Detour's `dtQueryFilter`, by the polygon flags the reference derives from each polygon's area:
/// a polygon passes when its flags meet `include` and miss `exclude`.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::createFilter` (:1030-1063)
/// over the flags `MapBuilder::buildGameObject` gives each area (:326-335); upstream(dep): Detour
/// `dtQueryFilter::passFilter`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathFilter {
    /// The `NavTerrainFlag`s a polygon needs one of.
    pub include: u16,
    /// The `NavTerrainFlag`s a polygon must have none of.
    pub exclude: u16,
}

impl PathFilter {
    /// `NAV_GROUND`. upstream: classic/src/game/MotionGenerators/MoveMapSharedDefines.h
    pub const GROUND: u16 = 1;
    /// `NAV_GROUND_STEEP`: 50° to 60° slopes.
    pub const GROUND_STEEP: u16 = 2;
    /// `NAV_WATER`.
    pub const WATER: u16 = 4;
    /// `NAV_MAGMA_SLIME`.
    pub const MAGMA_SLIME: u16 = 8;

    /// A playerbot's filter: ground and water, never a steep slope, magma or slime — "perfect
    /// support not possible, just stay 'safe'".
    pub const PLAYERBOT: Self = Self {
        include: Self::GROUND | Self::WATER,
        exclude: Self::MAGMA_SLIME | Self::GROUND_STEEP,
    };
    /// A player's own filter: ground, water and steep slopes, never magma or slime.
    pub const PLAYER: Self = Self {
        include: Self::GROUND | Self::WATER | Self::GROUND_STEEP,
        exclude: Self::MAGMA_SLIME,
    };

    /// A creature's filter: ground and steep slopes if it can walk, water, magma and slime if it
    /// can swim ("creatures don't take environmental damage").
    #[must_use]
    pub const fn creature(can_walk: bool, can_swim: bool) -> Self {
        let mut include = 0;
        if can_walk {
            include |= Self::GROUND | Self::GROUND_STEEP;
        }
        if can_swim {
            include |= Self::WATER | Self::MAGMA_SLIME;
        }
        Self {
            include,
            exclude: 0,
        }
    }

    /// The flags a polygon of Recast area `area` carries: `1 << (NAV_AREA_MAX_VALUE - area)` for
    /// the four nav areas, `NAV_GROUND` for any other walkable area.
    /// upstream: classic/contrib/mmap/src/MapBuilder.cpp `buildGameObject` (:326-335)
    #[must_use]
    pub const fn area_flags(area: u8) -> u16 {
        /// `NAV_AREA_MIN_VALUE` / `NAV_AREA_MAX_VALUE` (`NAV_AREA_MAGMA_SLIME`, `NAV_AREA_GROUND`).
        const MIN: u8 = 8;
        const MAX: u8 = 11;
        let area = area & 0x3F;
        if area == 0 {
            0
        } else if area >= MIN && area <= MAX {
            1 << (MAX - area)
        } else {
            Self::GROUND
        }
    }

    /// Whether a polygon of Recast area `area` passes. upstream(dep): Detour
    /// `dtQueryFilter::passFilter` — `(flags & include) && !(flags & exclude)`.
    #[must_use]
    pub const fn passes(self, area: u8) -> bool {
        let flags = Self::area_flags(area);
        flags & self.include != 0 && flags & self.exclude == 0
    }
}

/// A circle a route should keep out of: every polygon it touches costs `cost` × its traversal
/// distance in the corridor search, so the A\* walks around it when a cheaper way exists and still
/// crosses it (finite cost) when none does.
///
/// This is the reference's `PathFinder::setArea` — it re-marks the polygons around a point with a
/// custom Recast area — paired with the per-area cost its filter gives that area
/// (`setAreaCost`); the playerbots mark hostile mobs' surroundings this way so a bot's path skirts
/// their aggro.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::setArea` (:183) and
/// `PathFinder::createFilter`'s `setAreaCost(12, 5.0f)` / `setAreaCost(13, 20.0f)` (:1045-1046);
/// upstream(dep): Detour `dtQueryFilter::getCost` (`dist * m_areaCost[curPoly->getArea()]`)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AvoidZone {
    /// Server-frame centre x.
    pub x: f32,
    /// Server-frame centre y.
    pub y: f32,
    /// Radius in yards: a polygon any part of which lies within it is marked.
    pub radius: f32,
    /// The traversal-cost multiplier of a marked polygon (`>= 1`; Detour's area cost).
    pub cost: f32,
}

/// The traversal-cost multiplier of polygon `ring` under `zones`: the dearest zone the polygon
/// touches, or `1.0` (Detour's default area cost) when it touches none. A zone that is not finite or
/// not above `1.0` never changes anything.
fn zone_cost(ring: &[Vec2], zones: &[AvoidZone]) -> f32 {
    let mut best = 1.0_f32;
    for zone in zones {
        if !(zone.cost > best && zone.radius > 0.0 && zone.cost.is_finite()) {
            continue;
        }
        if ring_touches_circle(ring, Vec2::new(zone.x, zone.y), zone.radius) {
            best = zone.cost;
        }
    }
    best
}

/// Whether convex polygon `ring` (server `(x, y)`) and the circle at `center` of `radius` overlap:
/// the centre lies inside the ring, or some edge passes within `radius` of it.
fn ring_touches_circle(ring: &[Vec2], center: Vec2, radius: f32) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let r_sq = radius * radius;
    let (mut saw_pos, mut saw_neg) = (false, false);
    for i in 0..n {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        let ab = b - a;
        let len_sq = ab.length_squared();
        let t = if len_sq > 0.0 {
            ((center - a).dot(ab) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if (a + ab * t).distance_squared(center) <= r_sq {
            return true;
        }
        let cross = ab.x * (center.y - a.y) - ab.y * (center.x - a.x);
        if cross > 0.0 {
            saw_pos = true;
        } else if cross < 0.0 {
            saw_neg = true;
        }
    }
    // No edge within the radius: they overlap only if the centre is inside the ring.
    !(saw_pos && saw_neg)
}

/// The walkable path from `from` to `to` as string-pulled corner waypoints, or `None` when there is
/// no route (see [`PolyNavMesh::find_path`]).
fn find_path<M: MeshView>(m: &M, from: NavPoint, to: NavPoint) -> Option<Vec<NavPoint>> {
    let (corners, _corridor) = route(m, from, to)?;
    (corners.len() >= 2).then_some(corners)
}

/// The number of intermediate densify samples for a corridor segment of planar length `len`, hard-
/// capped by [`MAX_SMOOTH_STEPS`]. The raw `(len / SMOOTH_STEP) as u32` cast **saturates** (a
/// non-finite `len` from a corrupt navmesh coordinate → `u32::MAX` for `+inf`, `0` for `NaN`), so an
/// implausible segment would otherwise make the densify loop push billions of points (tens of GB in
/// one call → OOM). Clamping degrades that segment to its endpoints and logs the offenders once so the
/// bad tile can be located. `a`/`b` are the segment endpoints, for the diagnostic only.
fn smooth_steps(len: f32, a: NavPoint, b: NavPoint) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the float→u32 cast saturates (+inf→u32::MAX, NaN→0); the result is then hard-capped"
    )]
    let raw = (len / SMOOTH_STEP).floor() as u32;
    if raw > MAX_SMOOTH_STEPS {
        tracing::warn!(
            len,
            a = ?a,
            b = ?b,
            cap = MAX_SMOOTH_STEPS,
            "find_path_smooth: implausible corridor segment length — clamping densify (corrupt navmesh coordinate?)"
        );
        return MAX_SMOOTH_STEPS;
    }
    raw
}

/// A dense, surface-hugging path (see [`PolyNavMesh::find_path_smooth`]).
fn find_path_smooth<M: MeshView>(m: &M, from: NavPoint, to: NavPoint) -> Option<Vec<NavPoint>> {
    let (corners, corridor) = route(m, from, to)?;
    if corners.len() < 2 {
        return None;
    }
    Some(densify(m, &corners, &corridor))
}

/// Subdivides each corner-to-corner segment at ~[`SMOOTH_STEP`]-yard spacing, re-sampling the height
/// of every inner point on `corridor`'s surface.
#[expect(
    clippy::many_single_char_names,
    reason = "a/b are the segment ends, dx/dy the deltas, x/y the sampled point, the natural names"
)]
fn densify<M: MeshView>(m: &M, corners: &[NavPoint], corridor: &[PolyRef]) -> Vec<NavPoint> {
    let mut dense: Vec<NavPoint> = Vec::with_capacity(corners.len() * 4);
    dense.push(corners[0]);
    for pair in corners.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = dx.hypot(dy);
        let steps = smooth_steps(len, a, b);
        let mut last_z = a.2;
        for step in 1..steps {
            #[expect(
                clippy::cast_precision_loss,
                reason = "step and steps are small sample counts"
            )]
            let t = step as f32 / steps as f32;
            let (x, y) = (a.0 + dx * t, a.1 + dy * t);
            let z = corridor_height(m, corridor, x, y, last_z);
            last_z = z;
            dense.push((x, y, z));
        }
        dense.push(b);
    }
    dense
}

/// upstream: classic/src/game/MotionGenerators/PathFinder.h `NearPolySearchBound`: the half-size of
/// the box `getPolyByLocation` first searches for a path end's polygon.
const NEAR_POLY_SEARCH: f32 = 5.0;
/// upstream: classic/src/game/MotionGenerators/PathFinder.h `FarPolySearchBound`: the larger box it
/// falls back to.
const FAR_POLY_SEARCH: f32 = 10.0;
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
/// (`farFromPoly`, "we may need a better number here"): an end further than this from its polygon
/// makes the route INCOMPLETE.
const FAR_FROM_POLY: f32 = 7.0;

/// Where the segment `p0`→`p1` leaves the convex polygon `ring`: the exit parameter `tmax` along
/// the segment and the ring edge it leaves through, `None` for the edge when `p1` lies inside.
/// `None` overall when the segment misses the polygon. Winding-agnostic: a clockwise ring is read
/// as its counter-clockwise mirror.
///
/// upstream(dep): Detour `dtIntersectSegmentPoly2D`
fn intersect_segment_poly_2d(p0: Vec2, p1: Vec2, ring: &[Vec2]) -> Option<(f32, Option<usize>)> {
    const EPS: f32 = 1e-8;
    let n = ring.len();
    if n < 3 {
        return None;
    }
    // Detour's polygons wind counter-clockwise; the inside is then left of each edge.
    let area: f32 = (0..n).map(|i| ring[i].perp_dot(ring[(i + 1) % n])).sum();
    let sign = if area < 0.0 { -1.0 } else { 1.0 };
    let (mut tmin, mut tmax) = (0.0_f32, 1.0_f32);
    let mut seg_max = None;
    let dir = p1 - p0;
    for j in 0..n {
        let i = (j + 1) % n;
        let edge = ring[i] - ring[j];
        let diff = p0 - ring[j];
        // How far inside this edge the start is, and how fast the ray moves inward.
        let num = sign * edge.perp_dot(diff);
        let rate = sign * edge.perp_dot(dir);
        if rate.abs() < EPS {
            // Parallel to this edge: outside it misses the polygon altogether.
            if num < 0.0 {
                return None;
            }
            continue;
        }
        let t = -num / rate;
        if rate > 0.0 {
            // Entering across this edge.
            if t > tmin {
                tmin = t;
                if tmin > tmax {
                    return None;
                }
            }
        } else if t < tmax {
            // Leaving across this edge.
            tmax = t;
            seg_max = Some(j);
            if tmax < tmin {
                return None;
            }
        }
    }
    Some((tmax, seg_max))
}

/// The distance from `q` to the segment `a`–`b`.
fn distance_to_segment(q: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    let t = if len2 > 0.0 {
        ((q - a).dot(ab) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    q.distance(a + ab * t)
}

/// `dtNavMeshQuery::closestPointOnPoly`: the point of polygon `p` nearest `point`, and whether
/// `point` lies over the polygon. Over it, the point keeps its `(x, y)` and takes the surface
/// height; beside it, it is the nearest point of the polygon's boundary, its height interpolated
/// along that edge.
#[expect(
    clippy::many_single_char_names,
    reason = "p is the polygon, i/j an edge's two ring indices and a/b its ends, the natural names"
)]
fn closest_point_on_poly<M: MeshView>(m: &M, p: PolyRef, point: Vec3) -> (Vec3, bool) {
    if point_in_poly(m, p, point.x, point.y) {
        let z = poly_height(m, p, point.x, point.y).unwrap_or(point.z);
        return (Vec3::new(point.x, point.y, z), true);
    }
    let poly = m.poly(p);
    let ring = poly_ring(m, p);
    let target = Vec2::new(point.x, point.y);
    let mut best = (Vec3::new(point.x, point.y, point.z), f32::INFINITY);
    for i in 0..ring.len() {
        let j = (i + 1) % ring.len();
        let (a, b) = (ring[i], ring[j]);
        let ab = b - a;
        let len2 = ab.length_squared();
        let t = if len2 > 0.0 {
            ((target - a).dot(ab) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let xy = a + ab * t;
        let d = xy.distance_squared(target);
        if d < best.1 {
            let (za, zb) = (
                m.ring_z(poly.first as usize + i),
                m.ring_z(poly.first as usize + j),
            );
            best = (Vec3::new(xy.x, xy.y, za + (zb - za) * t), d);
        }
    }
    (best.0, false)
}

/// `dtNavMeshQuery::closestPointOnPolyBoundary`: `point` itself when it lies over polygon `p`
/// (height untouched), else the nearest point of the polygon's boundary, its height interpolated
/// along that edge.
///
/// upstream(dep): Detour `dtNavMeshQuery::closestPointOnPolyBoundary`
fn closest_point_on_poly_boundary<M: MeshView>(m: &M, p: PolyRef, point: Vec3) -> Vec3 {
    if point_in_poly(m, p, point.x, point.y) {
        point
    } else {
        closest_point_on_poly(m, p, point).0
    }
}

/// `dtNavMeshQuery::findNearestPoly` over one mesh: among the polygons `passable` admits whose
/// bounds meet the cube of half-size `extent` round `at`, the best one, the closest point on it,
/// and its score. Over a polygon the score is the vertical gap less the agent's `climb`, squared
/// (0 within the climb); beside one, the squared full distance.
///
/// The candidates come from the point-location grid cells under the box's four corners: a grid
/// cell (a sixteenth of an ADT, 33 yd) is wider than the largest box (20 yd), so those cells hold
/// every polygon the box can meet.
///
/// upstream(dep): Detour `dtNavMeshQuery::findNearestPoly` (`dtFindNearestPolyQuery::process`)
fn nearest_poly_in_box<M: MeshView>(
    m: &M,
    point: Vec3,
    extent: f32,
    climb: f32,
    passable: &impl Fn(PolyRef) -> bool,
) -> Option<(PolyRef, Vec3, f32)> {
    let mut candidates: Vec<PolyRef> = Vec::new();
    for (dx, dy) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
        candidates.extend(m.grid_cell(point.x + dx * extent, point.y + dy * extent));
    }
    candidates.sort_unstable();
    candidates.dedup();
    let mut best: Option<(PolyRef, Vec3, f32)> = None;
    for p in candidates {
        let poly = m.poly(p);
        if point.x + extent < poly.bmin.x
            || point.x - extent > poly.bmax.x
            || point.y + extent < poly.bmin.y
            || point.y - extent > poly.bmax.y
            || !passable(p)
        {
            continue;
        }
        let (zmin, zmax) = (poly.first..poly.first + poly.count)
            .map(|i| m.ring_z(i as usize))
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), z| {
                (lo.min(z), hi.max(z))
            });
        if point.z + extent < zmin || point.z - extent > zmax {
            continue;
        }
        let (closest, over) = closest_point_on_poly(m, p, point);
        let diff = point - closest;
        let score = if over {
            let d = diff.z.abs() - climb;
            if d > 0.0 { d * d } else { 0.0 }
        } else {
            diff.length_squared()
        };
        if best.is_none_or(|(_, _, s)| score < s) {
            best = Some((p, closest, score));
        }
    }
    best
}

/// The reference `PathFinder`'s route across one mesh (see [`PolyNavMesh::find_path_filtered`]),
/// `climb` being the mesh's agent climb.
fn route_filtered<M: MeshView>(
    m: &M,
    from: NavPoint,
    to: NavPoint,
    filter: PathFilter,
    zones: &[AvoidZone],
    climb: f32,
) -> Option<FilteredRoute> {
    if !route_endpoints_finite(from, to) {
        return None;
    }
    let passable = |p: PolyRef| filter.passes(m.poly(p).area);
    let area_cost = |p: PolyRef| {
        if zones.is_empty() {
            1.0
        } else {
            zone_cost(poly_ring(m, p), zones)
        }
    };
    // upstream: `PathFinder::getPolyByLocation` — the near box, then the far one.
    let locate = |at: NavPoint| {
        let point = Vec3::new(at.0, at.1, at.2);
        nearest_poly_in_box(m, point, NEAR_POLY_SEARCH, climb, &passable)
            .or_else(|| nearest_poly_in_box(m, point, FAR_POLY_SEARCH, climb, &passable))
            .map(|(p, closest, _)| (p, closest, closest.distance(point)))
    };
    let (start, _, start_dist) = locate(from)?;
    let (end, end_closest, end_dist) = locate(to)?;
    // `farFromPoly`: the goal is pulled onto the goal polygon, and the route is INCOMPLETE.
    let far_end = far_end(start_dist, end_dist);
    let far_from_poly = far_end.is_some();
    let goal = if far_from_poly {
        (end_closest.x, end_closest.y, end_closest.z)
    } else {
        to
    };
    // "start and end are on same polygon — just need to move in straight line".
    if start == end {
        return Some(FilteredRoute {
            points: vec![from, goal],
            complete: !far_from_poly,
            far_end,
        });
    }
    let (from_xy, goal_xy) = (Vec2::new(from.0, from.1), Vec2::new(goal.0, goal.1));
    let (corridor, reached) = corridor(m, start, end, from_xy, goal_xy, passable, area_cost);
    let last = *corridor.last()?;
    // The route ends where `findSmoothPath` steers to: the goal clamped onto the corridor's last
    // polygon's boundary — the goal polygon's when the corridor reached it, the polygon nearest the
    // goal on a partial one. A goal located beside its polygon (within the search box) thus ends the
    // route on that polygon's edge, not on the goal itself.
    // upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::findSmoothPath`
    // (`closestPointOnPolyBoundary(m_smoothPathPolyRefs[npolys - 1], endPos, targetPos)`)
    let goal = {
        let p = closest_point_on_poly_boundary(m, last, Vec3::new(goal.0, goal.1, goal.2));
        (p.x, p.y, p.z)
    };
    let goal_xy = Vec2::new(goal.0, goal.1);
    let corners = straight_path(m, &corridor, from_xy, goal_xy);
    let corners = reattach_heights(m, &corners, &corridor, from.2, goal.2);
    let complete = reached && !far_from_poly;
    if corners.len() < 2 {
        return Some(FilteredRoute {
            points: vec![from, goal],
            complete,
            far_end,
        });
    }
    Some(FilteredRoute {
        points: densify(m, &corners, &corridor),
        complete,
        far_end,
    })
}

/// Runs the A\* corridor search and funnel, returning the corner waypoints (with heights) AND the
/// polygon corridor (the smooth densifier samples height within it), or `None` when the goal
/// polygon is not reached within the node budget.
fn route<M: MeshView>(
    m: &M,
    from: NavPoint,
    to: NavPoint,
) -> Option<(Vec<NavPoint>, Vec<PolyRef>)> {
    if !route_endpoints_finite(from, to) {
        return None;
    }
    let start = nearest_poly(m, from.0, from.1, from.2)?;
    let end = nearest_poly(m, to.0, to.1, to.2)?;
    let from_xy = Vec2::new(from.0, from.1);
    let to_xy = Vec2::new(to.0, to.1);
    let (corridor, reached) = corridor(m, start, end, from_xy, to_xy, |_| true, |_| 1.0);
    if !reached {
        return None; // partial route — let the facade straight-leg toward the goal.
    }
    let corners = straight_path(m, &corridor, from_xy, to_xy);
    let with_heights = reattach_heights(m, &corners, &corridor, from.2, to.2);
    Some((with_heights, corridor))
}

/// Maximum 2D distance (yards) from a funnel corner or smooth sample to search the corridor's own
/// polygon boundaries when `point_in_poly` misses by floating-point edge rounding or a tiny seam.
const CORRIDOR_NEAR_XY: f32 = 2.0;
/// Maximum vertical jump (yards) allowed if `corridor_height` falls back outside the corridor to
/// the global mesh — prevents a 1-millimeter edge miss inside a multi-layer city (Ironforge's
/// mountain roof 200-330 yd overhead, or the Great Forge lava pit 79 yd below) from spiking the
/// waypoint into the sky or underground.
const CORRIDOR_FALLBACK_MAX_DZ: f32 = 4.0;

/// Height at `(x, y)` restricted to `corridor`'s polygons — so the smooth densifier follows the
/// corridor's surface instead of snapping to a stacked buried layer or overhead roof.
fn corridor_height<M: MeshView>(m: &M, corridor: &[PolyRef], x: f32, y: f32, hint_z: f32) -> f32 {
    let mut best: Option<f32> = None;
    let mut best_dz = f32::MAX;
    for &p in corridor {
        if point_in_poly(m, p, x, y)
            && let Some(h) = poly_height(m, p, x, y)
        {
            let dz = (h - hint_z).abs();
            if dz < best_dz {
                best_dz = dz;
                best = Some(h);
            }
        }
    }
    if let Some(h) = best {
        return h;
    }
    // Silvermoon: funnel corners sit directly on corridor polygon vertices/edges where strict
    // `point_in_poly` can miss by float epsilon, and smooth chords can graze a sub-tile seam. Clamp
    // to the nearest polygon IN THE CORRIDOR before ever consulting the global tile, so Ironforge's
    // mountain roof (200-330 yd up) or Great Forge pit (79 yd down) can never hijack a waypoint.
    let query = Vec3::new(x, y, hint_z);
    let max_xy_sq = CORRIDOR_NEAR_XY * CORRIDOR_NEAR_XY;
    let mut near_best: Option<(f32, f32, f32)> = None; // (xy_dist_sq, dz, z)
    for &p in corridor {
        let poly = m.poly(p);
        if x + CORRIDOR_NEAR_XY < poly.bmin.x
            || x - CORRIDOR_NEAR_XY > poly.bmax.x
            || y + CORRIDOR_NEAR_XY < poly.bmin.y
            || y - CORRIDOR_NEAR_XY > poly.bmax.y
        {
            continue;
        }
        let (closest, _) = closest_point_on_poly(m, p, query);
        let xy_sq = (closest.x - x).powi(2) + (closest.y - y).powi(2);
        if xy_sq > max_xy_sq {
            continue;
        }
        let dz = (closest.z - hint_z).abs();
        if near_best.is_none_or(|(b_xy, b_dz, _)| {
            xy_sq < b_xy - 1e-4 || ((xy_sq - b_xy).abs() <= 1e-4 && dz < b_dz)
        }) {
            near_best = Some((xy_sq, dz, closest.z));
        }
    }
    if let Some((_, _, z)) = near_best {
        return z;
    }
    height_at(m, x, y, hint_z)
        .filter(|&h| (h - hint_z).abs() <= CORRIDOR_FALLBACK_MAX_DZ)
        .unwrap_or(hint_z)
}

/// Bounded A\* over the polygon adjacency graph from `start` to `end`, returning the polygon
/// corridor and whether `end` was actually reached (`false` = best partial to the closest node,
/// on node-pool exhaustion or a disconnected goal). Cost is portal-to-portal distance; the
/// heuristic is straight-line to the goal. upstream(dep): Detour `dtNavMeshQuery::findPath`.
#[expect(
    clippy::too_many_lines,
    reason = "Detour's findPath expansion loop is one cohesive algorithm; splitting it obscures it"
)]
fn corridor<M: MeshView>(
    m: &M,
    start: PolyRef,
    end: PolyRef,
    from_xy: Vec2,
    to_xy: Vec2,
    passable: impl Fn(PolyRef) -> bool,
    area_cost: impl Fn(PolyRef) -> f32,
) -> (Vec<PolyRef>, bool) {
    if start == end {
        return (vec![start], true);
    }
    let mut nodes: Vec<Node> = Vec::with_capacity(MAX_NODES.min(256));
    // `foldhash`, not the std `SipHash`: `index` is the A\* open/closed dedup map, get + insert on
    // every expanded polygon (a `PolyRef` = server-minted `u32`) — a per-path hot loop where SipHash
    // shows up in the flamegraph. Order never matters here (lookup by key only). Same reason the
    // world-core per-tick maps dropped SipHash.
    let mut index: HashMap<PolyRef, u32, RandomState> = HashMap::default();
    let mut heap: std::collections::BinaryHeap<HeapItem> = std::collections::BinaryHeap::new();

    nodes.push(Node {
        poly: start,
        pos: from_xy,
        z: if VERT_PENALTY {
            poly_height(m, start, from_xy.x, from_xy.y).unwrap_or(0.0)
        } else {
            0.0
        },
        cost: 0.0,
        total: from_xy.distance(to_xy) * H_SCALE,
        parent: NO_PARENT,
        closed: false,
    });
    index.insert(start, 0);
    heap.push(HeapItem {
        total: nodes[0].total,
        node: 0,
    });

    let mut last_best = 0u32;
    let mut last_best_cost = nodes[0].total;
    let mut reached = false;

    while let Some(HeapItem { node: cur, total }) = heap.pop() {
        if total > nodes[cur as usize].total {
            continue; // a stale heap entry superseded by a cheaper relaxation.
        }
        let cur_poly = nodes[cur as usize].poly;
        if cur_poly == end {
            last_best = cur;
            reached = true;
            break;
        }
        nodes[cur as usize].closed = true;
        let cur_pos = nodes[cur as usize].pos;
        let cur_cost = nodes[cur as usize].cost;
        let cur_z = nodes[cur as usize].z;
        let cur_area_cost = area_cost(cur_poly);

        for link in m.adjacency(cur_poly) {
            let nb = link.neighbor;
            // upstream(dep): Detour `findPath`'s `if (!filter->passFilter(...)) continue;`.
            if !passable(nb) {
                continue;
            }
            let portal = link_portal(m, cur_poly, &link);
            let mid = (portal[0] + portal[1]) * 0.5;
            // Vertical penalty: the neighbour's detail height at the portal vs the current height.
            // Dropping to a buried surface and back thus costs `VERT_WEIGHT ×` the two level
            // changes, so a flat route on the real surface wins when it exists. Skipped wholesale
            // when the penalty is disabled ([`VERT_PENALTY`]) — the `poly_height` sample is the
            // dominant per-edge cost, and with zero weights `vpen` is identically 0.
            let (mid_z, vpen) = if VERT_PENALTY {
                let mid_z = poly_height(m, nb, mid.x, mid.y).unwrap_or(cur_z);
                let dz = mid_z - cur_z;
                let vpen = if dz >= 0.0 {
                    VERT_UP_WEIGHT * dz
                } else {
                    VERT_DOWN_WEIGHT * -dz
                };
                (mid_z, vpen)
            } else {
                (cur_z, 0.0)
            };
            // upstream(dep): Detour `dtQueryFilter::getCost` — the leg across the current polygon
            // weighted by its area cost (an avoid zone's, else 1); the goal leg by the goal's.
            let step = cur_pos.distance(mid) * cur_area_cost + vpen;
            let (cost, heuristic) = if nb == end {
                (cur_cost + step + mid.distance(to_xy) * area_cost(nb), 0.0)
            } else {
                (cur_cost + step, mid.distance(to_xy) * H_SCALE)
            };
            let total = cost + heuristic;

            let ni = if let Some(ni) = index.get(&nb).copied() {
                if total >= nodes[ni as usize].total {
                    continue; // no improvement over the existing (open or closed) node.
                }
                let node = &mut nodes[ni as usize];
                node.pos = mid;
                node.z = mid_z;
                node.cost = cost;
                node.total = total;
                node.parent = cur;
                node.closed = false;
                ni
            } else {
                if nodes.len() >= MAX_NODES {
                    continue; // node pool exhausted — keep the best partial.
                }
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "node count is capped at MAX_NODES"
                )]
                let ni = nodes.len() as u32;
                nodes.push(Node {
                    poly: nb,
                    pos: mid,
                    z: mid_z,
                    cost,
                    total,
                    parent: cur,
                    closed: false,
                });
                index.insert(nb, ni);
                ni
            };
            heap.push(HeapItem { total, node: ni });
            if heuristic < last_best_cost {
                last_best_cost = heuristic;
                last_best = ni;
            }
        }
    }

    let Some(chain) = collect_parent_chain(|n| nodes[n as usize].parent, last_best, nodes.len())
    else {
        tracing::warn!(
            nodes = nodes.len(),
            "nav corridor parent chain cycled — failing the path instead of growing forever"
        );
        return (Vec::new(), false);
    };
    let corridor = chain.into_iter().map(|n| nodes[n as usize].poly).collect();
    (corridor, reached)
}

/// The portal segment (server-frame `(x, y)`) a link crosses: the stored overlap interval for a
/// seam link, else the source polygon's shared edge.
fn link_portal<M: MeshView>(m: &M, poly: PolyRef, link: &LinkView) -> [Vec2; 2] {
    link.portal.unwrap_or_else(|| {
        let ring = poly_ring(m, poly);
        let a = ring[link.edge as usize];
        let b = ring[(link.edge as usize + 1) % ring.len()];
        [a, b]
    })
}

/// The Simple Stupid Funnel string-pull over the corridor's portals: the shortest polyline inside
/// the corridor from `from` to `to`, as server-frame `(x, y)` corners. upstream(dep): Detour
/// `dtNavMeshQuery::findStraightPath` (Mikko Mononen's funnel).
#[expect(
    clippy::many_single_char_names,
    reason = "a/b are the corridor step polygons, p/q the portal endpoints — the natural funnel names"
)]
fn straight_path<M: MeshView>(m: &M, corridor: &[PolyRef], from: Vec2, to: Vec2) -> Vec<Vec2> {
    // Build the left/right portal list: a degenerate portal at the start, one per corridor step
    // (oriented by travel direction), and a degenerate portal at the goal.
    let mut portals: Vec<(Vec2, Vec2)> = Vec::with_capacity(corridor.len() + 1);
    portals.push((from, from));
    for pair in corridor.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let link = m
            .adjacency(a)
            .find(|l| l.neighbor == b)
            .expect("a corridor step always crosses a real link between its polygons");
        let [p, q] = link_portal(m, a, &link);
        // Orient p/q into the funnel's (left, right) slots relative to travel a→b. Mononen's SSF
        // convention puts the wall on the *right* of travel into the `left` slot (its `triarea2`
        // sign flips the intuitive labelling), so the `left` slot takes the endpoint on the right
        // of the travel direction between the polygon centres (`perp_dot < 0`).
        let dir = m.poly(b).center - m.poly(a).center;
        if dir.perp_dot(p - q) < 0.0 {
            portals.push((p, q));
        } else {
            portals.push((q, p));
        }
    }
    portals.push((to, to));

    funnel(&portals)
}

/// Re-attaches heights to a list of server `(x, y)` corners, sampling the detail mesh at each
/// (nearest the running height), keeping the given endpoint heights.
fn reattach_heights<M: MeshView>(
    m: &M,
    corners: &[Vec2],
    corridor: &[PolyRef],
    start_z: f32,
    end_z: f32,
) -> Vec<NavPoint> {
    let mut out: Vec<NavPoint> = Vec::with_capacity(corners.len());
    let mut last = start_z;
    let n = corners.len();
    for (i, p) in corners.iter().enumerate() {
        let z = if i == 0 {
            start_z
        } else {
            let hint = if i == n - 1 { end_z } else { last };
            // Sample the corridor's own surface, not the global nearest one — where a floor polygon
            // has a gap, `height_at` would grab the buried surface below and the corner would dip
            // under the city.
            corridor_height(m, corridor, p.x, p.y, hint)
        };
        last = z;
        out.push((p.x, p.y, z));
    }
    out
}

/// The Simple Stupid Funnel algorithm over a left/right portal list (endpoints as degenerate
/// portals), yielding the corner waypoints. upstream(dep): Detour `dtNavMeshQuery::findStraightPath`.
fn funnel(portals: &[(Vec2, Vec2)]) -> Vec<Vec2> {
    let mut pts: Vec<Vec2> = Vec::new();
    if portals.is_empty() {
        return pts;
    }
    let (mut apex, mut portal_left, mut portal_right) = (portals[0].0, portals[0].0, portals[0].1);
    let (mut left_i, mut right_i) = (0usize, 0usize);
    pts.push(apex);

    let mut i = 1;
    while i < portals.len() {
        let (left, right) = portals[i];
        // Update the right vertex.
        if tri_area2(apex, portal_right, right) <= 0.0 {
            if vequal(apex, portal_right) || tri_area2(apex, portal_left, right) > 0.0 {
                portal_right = right;
                right_i = i;
            } else {
                // Right crossed left — the left vertex is a corner. Restart the funnel from it
                // (`apex` becomes `portal_left`, and the right side collapses onto the new apex).
                pts.push(portal_left);
                apex = portal_left;
                portal_right = apex;
                right_i = left_i;
                i = left_i + 1;
                continue;
            }
        }
        // Update the left vertex.
        if tri_area2(apex, portal_left, left) >= 0.0 {
            if vequal(apex, portal_left) || tri_area2(apex, portal_right, left) < 0.0 {
                portal_left = left;
                left_i = i;
            } else {
                // Left crossed right — the right vertex is a corner. Restart the funnel from it
                // (`apex` becomes `portal_right`, and the left side collapses onto the new apex).
                pts.push(portal_right);
                apex = portal_right;
                portal_left = apex;
                left_i = right_i;
                i = right_i + 1;
                continue;
            }
        }
        i += 1;
    }
    // Append the goal.
    let goal = portals[portals.len() - 1].0;
    if pts.last().is_none_or(|&last| !vequal(last, goal)) {
        pts.push(goal);
    }
    pts
}

/// Twice the signed area of triangle `abc` (positive iff `c` is left of `a→b`).
fn tri_area2(a: Vec2, b: Vec2, c: Vec2) -> f32 {
    (b - a).perp_dot(c - a)
}

/// Whether two points coincide within the funnel's tolerance.
fn vequal(a: Vec2, b: Vec2) -> bool {
    a.distance_squared(b) < 1e-6
}

/// Which server axis is constant along a seam.
#[derive(Clone, Copy)]
enum Axis {
    /// Seam at constant server x (east/west); sub-tiles overlap along y.
    X,
    /// Seam at constant server y (north/south); sub-tiles overlap along x.
    Y,
}

/// A candidate seam edge: a polygon border edge with its server-frame endpoints.
#[derive(rkyv::Archive, rkyv::Serialize, rkyv::Deserialize)]
struct BorderEdge {
    poly: PolyRef,
    edge: u32,
    a: Vec2,
    b: Vec2,
    /// Coarse vertex heights at `a` and `b` — Detour matches seam edges on these (its `overlapSlabs`),
    /// so a buried surface never welds to the floor above it however they overlap in XY.
    az: f32,
    bz: f32,
}

/// Tolerance (yards) for "this edge lies on the seam line": the coarse-mesh boundary lands within a
/// couple of Recast cells (`cell_size ≈ 0.3 yd`) of the exact seam, and the two independently-built
/// sub-tiles quantize it slightly differently.
const SEAM_EPS: f32 = 0.6;
/// Minimum along-seam overlap (yards) for two border edges to be linked — filters mere corner touches.
const MIN_OVERLAP: f32 = 0.25;
/// Agent climb (yards), matching nav-build `WALKABLE_CLIMB`. Two seam edges link only if their heights
/// across the overlap differ by at most `2 * SEAM_CLIMB` (or cross) — Detour's `overlapSlabs` rule,
/// `threshold = (walkableClimb * 2)²`. This is what keeps a buried floor (Z9) from welding to the
/// city floor (Z26) above it: 17yd ≫ 2yd, so they are simply never the same edge. No detail-mesh read,
/// no fudge tolerance — just the coarse edge vertex heights, exactly as `dtNavMesh` connects tiles.
const SEAM_CLIMB: f32 = 1.0;

/// Detour `overlapSlabs`: do the two seam edges (each a height profile `z(t)` over the along-seam
/// coordinate) overlap vertically across `[lo, hi]` within a step? True if they cross or their gap at
/// either end is within `2 * SEAM_CLIMB`. `a_*z`/`b_*z` are the two edges' interpolated heights at
/// `lo` and `hi`.
fn slabs_overlap_z(a_lo_z: f32, a_hi_z: f32, b_lo_z: f32, b_hi_z: f32) -> bool {
    let dmin = b_lo_z - a_lo_z;
    let dmax = b_hi_z - a_hi_z;
    if dmin * dmax < 0.0 {
        return true; // the profiles cross within the overlap
    }
    let threshold = (SEAM_CLIMB * 2.0).powi(2);
    dmin * dmin <= threshold || dmax * dmax <= threshold
}

/// Edge `e`'s coarse height interpolated at along-seam coordinate `t` (its endpoint heights `az`/`bz`
/// carried on the along-seam axis). Used to evaluate [`slabs_overlap_z`] at an overlap's ends.
fn edge_z_at(edge: &BorderEdgeView, axis: Axis, t: f32) -> f32 {
    let (along_a, along_b) = match axis {
        Axis::X => (edge.a.y, edge.b.y),
        Axis::Y => (edge.a.x, edge.b.x),
    };
    let d = along_b - along_a;
    if d.abs() < 1e-6 {
        return edge.az.min(edge.bz);
    }
    let f = ((t - along_a) / d).clamp(0.0, 1.0);
    edge.az + (edge.bz - edge.az) * f
}

/// The along-seam interval `[lo, hi]` of edge `e` for a seam of the given `axis`, or `None` when the
/// edge does not lie on `seam_coord` (both endpoints within [`SEAM_EPS`] of the seam line).
fn seam_interval(axis: Axis, seam_coord: f32, edge: &BorderEdgeView) -> Option<(f32, f32)> {
    let (perp_a, perp_b, along_a, along_b) = match axis {
        Axis::X => (edge.a.x, edge.b.x, edge.a.y, edge.b.y),
        Axis::Y => (edge.a.y, edge.b.y, edge.a.x, edge.b.x),
    };
    if (perp_a - seam_coord).abs() > SEAM_EPS || (perp_b - seam_coord).abs() > SEAM_EPS {
        return None;
    }
    Some((along_a.min(along_b), along_a.max(along_b)))
}

/// Matches border edges of two adjacent sub-tiles lying on a shared seam and appends bidirectional
/// seam links (with the overlap sub-segment as each side's portal) to `out`.
fn match_seam(
    axis: Axis,
    seam_coord: f32,
    a_edges: &[BorderEdgeView],
    b_edges: &[BorderEdgeView],
    out: &mut Vec<(PolyRef, Link)>,
) {
    let on_seam = |edges: &[BorderEdgeView]| -> Vec<(usize, f32, f32)> {
        edges
            .iter()
            .enumerate()
            .filter_map(|(i, edge)| {
                seam_interval(axis, seam_coord, edge).map(|(lo, hi)| (i, lo, hi))
            })
            .collect()
    };
    let a_on = on_seam(a_edges);
    let b_on = on_seam(b_edges);
    for &(ai, a_lo, a_hi) in &a_on {
        for &(bi, b_lo, b_hi) in &b_on {
            let lo = a_lo.max(b_lo);
            let hi = a_hi.min(b_hi);
            if hi - lo < MIN_OVERLAP {
                continue;
            }
            let (ae, be) = (&a_edges[ai], &b_edges[bi]);
            // Detour `overlapSlabs`: the two edges must also overlap in HEIGHT across [lo, hi], else a
            // buried surface would weld to the floor above it wherever they line up in XY.
            if !slabs_overlap_z(
                edge_z_at(ae, axis, lo),
                edge_z_at(ae, axis, hi),
                edge_z_at(be, axis, lo),
                edge_z_at(be, axis, hi),
            ) {
                continue;
            }
            let portal = match axis {
                Axis::X => [Vec2::new(seam_coord, lo), Vec2::new(seam_coord, hi)],
                Axis::Y => [Vec2::new(lo, seam_coord), Vec2::new(hi, seam_coord)],
            };
            out.push((
                ae.poly,
                Link {
                    neighbor: be.poly,
                    edge: ae.edge,
                    portal: Some(portal),
                },
            ));
            out.push((
                be.poly,
                Link {
                    neighbor: ae.poly,
                    edge: be.edge,
                    portal: Some(portal),
                },
            ));
        }
    }
}

/// Bins every polygon into the point-location grid by its `(x, y)` AABB.
fn build_grid(polys: &[Poly], origin: (f32, f32)) -> Grid {
    let mut cells: Vec<Vec<PolyRef>> = vec![Vec::new(); ADT_GRID_DIM * ADT_GRID_DIM];
    for (i, poly) in polys.iter().enumerate() {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "polygon count per ADT is far below u32::MAX"
        )]
        let poly_ref = i as PolyRef;
        // Server coords decrease with grid index, so the high (max) corner maps to the low index.
        let (ix0, ix1) = (
            grid_index(origin.0, poly.bmax.x),
            grid_index(origin.0, poly.bmin.x),
        );
        let (iy0, iy1) = (
            grid_index(origin.1, poly.bmax.y),
            grid_index(origin.1, poly.bmin.y),
        );
        for ix in ix0..=ix1 {
            for iy in iy0..=iy1 {
                cells[ix * ADT_GRID_DIM + iy].push(poly_ref);
            }
        }
    }
    Grid { origin, cells }
}

/// Barycentric height of server `(x, y)` over a detail triangle, or `None` when `(x, y)` is outside
/// it. `a`/`b`/`c` are server-frame `(x, y, height)`.
#[expect(
    clippy::many_single_char_names,
    reason = "a/b/c are the triangle corners and u/v/w the barycentric weights — standard names"
)]
fn tri_height(a: Vec3, b: Vec3, c: Vec3, x: f32, y: f32) -> Option<f32> {
    let (v0x, v0y) = (b.x - a.x, b.y - a.y);
    let (v1x, v1y) = (c.x - a.x, c.y - a.y);
    let (v2x, v2y) = (x - a.x, y - a.y);
    let den = v0x * v1y - v1x * v0y;
    if den.abs() < f32::EPSILON {
        return None;
    }
    let v = (v2x * v1y - v1x * v2y) / den;
    let w = (v0x * v2y - v2x * v0y) / den;
    let u = 1.0 - v - w;
    let eps = CONTAIN_EPS;
    (u >= -eps && v >= -eps && w >= -eps).then_some(u * a.z + v * b.z + w * c.z)
}

// ── Cross-ADT multi-tile pathfinding ────────────────────────────────────────

/// The ADT high corner (server frame) for ADT key `k` — the same `origin` [`PolyNavMesh::from_tile`]
/// derives, so the shared-seam coordinate between two ADTs can be placed from their keys alone.
#[expect(
    clippy::cast_precision_loss,
    reason = "ADT tile indices are small integers (0..=63), exactly representable in f32"
)]
fn adt_origin(k: (i32, i32)) -> (f32, f32) {
    ((32 - k.0) as f32 * ADT_SIZE, (32 - k.1) as f32 * ADT_SIZE)
}

/// A boundary link crossing a shared ADT seam: the neighbouring tile slot + polygon, and the overlap
/// portal the funnel crosses. The multi-tile analogue of an intra-mesh seam [`Link`].
struct XLink {
    to_slot: usize,
    to_poly: PolyRef,
    portal: [Vec2; 2],
}

/// One search node for the cross-tile A\* — a `(tile slot, polygon)` pair plus the Detour cost model
/// fields. Mirrors [`Node`] but keyed globally across tiles.
/// A cross-tile polygon corridor: the `(tile slot, polygon)` sequence a route threads through.
type TileCorridor = Vec<(usize, PolyRef)>;

struct MNode {
    key: (usize, PolyRef),
    pos: Vec2,
    /// Detail height at [`pos`](Self::pos) — for the asymmetric vertical cost (free down, costly up),
    /// same as single-tile [`Node`].
    z: f32,
    cost: f32,
    total: f32,
    parent: u32,
    closed: bool,
}

/// A read-only planner over several resident ADT tiles, linked along their shared ADT boundaries so a
/// corridor + funnel can cross ADT seams — the multi-tile analogue of [`PolyNavMesh::connect_ext_links`].
/// It borrows each tile's [`PolyNavMesh`] (no merge/copy — resident memory stays the per-tile `Arc`
/// set) and computes the boundary links once at construction by the same edge-overlap match sub-tile
/// seams use. A single-tile set degenerates to the ordinary in-tile query. upstream(dep): Detour's
/// `dtNavMeshQuery` spanning tiles connected by `dtNavMesh::connectExtLinks`.
pub struct TileSet<'a, M: MeshView = PolyNavMesh> {
    /// The resident tiles, each with its ADT key and the agent climb (yards) it was built with; the
    /// index into this vec is the "slot".
    tiles: Vec<(&'a M, (i32, i32), f32)>,
    /// Boundary links out of each `(slot, poly)` that owns one. `foldhash` (not `SipHash`): looked up
    /// per neighbour in the cross-tile A\*.
    xlinks: HashMap<(usize, PolyRef), Vec<XLink>, RandomState>,
}

impl<'a, M: MeshView> TileSet<'a, M> {
    /// Builds a planner over `tiles` (each an already-loaded ADT mesh with its key and its agent
    /// climb — [`PolyNavMesh::agent_climb`] / [`MeshHandle::agent_climb`]), stitching every adjacent
    /// pair along their shared boundary.
    #[must_use]
    pub fn new(tiles: Vec<(&'a M, (i32, i32), f32)>) -> Self {
        let mut slot_of: HashMap<(i32, i32), usize> = HashMap::with_capacity(tiles.len());
        for (slot, &(_, key, _)) in tiles.iter().enumerate() {
            slot_of.insert(key, slot);
        }
        let mut xlinks: HashMap<(usize, PolyRef), Vec<XLink>, RandomState> = HashMap::default();
        // Each tile's outer perimeter edges were computed once at load; snapshot them as views (the
        // archived form has no owned slice to borrow).
        let borders: Vec<Vec<BorderEdgeView>> = tiles
            .iter()
            .map(|(m, _, _)| m.border_edges().collect())
            .collect();
        // Stitch each tile to its east (key.0+1) and south (key.1+1) neighbour, if resident. Every
        // internal ADT boundary is visited exactly once this way (both link directions are added).
        for (a_slot, &(_, key, _)) in tiles.iter().enumerate() {
            let (ox, oy) = adt_origin(key);
            // East neighbour shares the server-x line at this ADT's low-x edge.
            if let Some(&b_slot) = slot_of.get(&(key.0 + 1, key.1)) {
                Self::stitch(
                    Axis::X,
                    ox - ADT_SIZE,
                    a_slot,
                    &borders[a_slot],
                    b_slot,
                    &borders[b_slot],
                    &mut xlinks,
                );
            }
            // South neighbour shares the server-y line at this ADT's low-y edge.
            if let Some(&b_slot) = slot_of.get(&(key.0, key.1 + 1)) {
                Self::stitch(
                    Axis::Y,
                    oy - ADT_SIZE,
                    a_slot,
                    &borders[a_slot],
                    b_slot,
                    &borders[b_slot],
                    &mut xlinks,
                );
            }
        }
        Self { tiles, xlinks }
    }

    /// Matches the two tiles' border edges lying on the shared seam and records bidirectional boundary
    /// links (overlap sub-segment as the portal). Same rule as `match_seam`: along-seam overlap AND
    /// Detour height-overlap (`overlapSlabs`) on the edge vertex heights, so a buried surface on one
    /// ADT never welds to the floor on the other.
    fn stitch(
        axis: Axis,
        seam_coord: f32,
        a_slot: usize,
        a_edges: &[BorderEdgeView],
        b_slot: usize,
        b_edges: &[BorderEdgeView],
        out: &mut HashMap<(usize, PolyRef), Vec<XLink>, RandomState>,
    ) {
        let on_seam = |edges: &[BorderEdgeView]| -> Vec<(usize, f32, f32)> {
            edges
                .iter()
                .enumerate()
                .filter_map(|(i, edge)| {
                    seam_interval(axis, seam_coord, edge).map(|(lo, hi)| (i, lo, hi))
                })
                .collect()
        };
        let a_on = on_seam(a_edges);
        let b_on = on_seam(b_edges);
        for &(ai, a_lo, a_hi) in &a_on {
            for &(bi, b_lo, b_hi) in &b_on {
                let lo = a_lo.max(b_lo);
                let hi = a_hi.min(b_hi);
                if hi - lo < MIN_OVERLAP {
                    continue;
                }
                let (ae, be) = (&a_edges[ai], &b_edges[bi]);
                // Detour `overlapSlabs`, exactly as `match_seam`: the two ADT-boundary edges must
                // overlap in HEIGHT (edge vertex heights) too, so a buried surface on one tile never
                // welds to the floor on the other. No detail-mesh read, no tuned tolerance.
                if !slabs_overlap_z(
                    edge_z_at(ae, axis, lo),
                    edge_z_at(ae, axis, hi),
                    edge_z_at(be, axis, lo),
                    edge_z_at(be, axis, hi),
                ) {
                    continue;
                }
                let portal = match axis {
                    Axis::X => [Vec2::new(seam_coord, lo), Vec2::new(seam_coord, hi)],
                    Axis::Y => [Vec2::new(lo, seam_coord), Vec2::new(hi, seam_coord)],
                };
                out.entry((a_slot, ae.poly)).or_default().push(XLink {
                    to_slot: b_slot,
                    to_poly: be.poly,
                    portal,
                });
                out.entry((b_slot, be.poly)).or_default().push(XLink {
                    to_slot: a_slot,
                    to_poly: ae.poly,
                    portal,
                });
            }
        }
    }

    /// The slot whose ADT contains server `(x, y)`, if resident.
    fn slot_at(&self, x: f32, y: f32) -> Option<usize> {
        self.tiles
            .iter()
            .position(|&(m, _, _)| contains(m, (x, y, 0.0)))
    }

    /// The walkable path from `from` to `to` as string-pulled corners across all resident tiles, or
    /// `None` when there is no cross-tile route. upstream(dep): Detour `findPath` → `findStraightPath`
    /// over connected tiles.
    #[must_use]
    pub fn find_path(&self, from: NavPoint, to: NavPoint) -> Option<Vec<NavPoint>> {
        let (corners, _corridor) = self.route(from, to)?;
        (corners.len() >= 2).then_some(corners)
    }

    /// Like [`find_path`](Self::find_path) but a dense, surface-hugging path (see
    /// [`PolyNavMesh::find_path_smooth`]).
    #[must_use]
    pub fn find_path_smooth(&self, from: NavPoint, to: NavPoint) -> Option<Vec<NavPoint>> {
        let (corners, corridor) = self.route(from, to)?;
        if corners.len() < 2 {
            return None;
        }
        Some(self.densify(&corners, &corridor))
    }

    /// The reference `PathFinder`'s route across the resident tiles for a mover whose polygon
    /// filter is `filter`, as dense surface-hugging points: each end is located by
    /// `findNearestPoly` within the 5-yard box, then the 10-yard one, over every tile of the set;
    /// an end more than 7 yards off its polygon pulls the goal onto the goal polygon; one polygon is
    /// the straight leg; a goal out of the filter's reach is the partial route to the polygon
    /// nearest it, ending at that polygon's point nearest the goal. `None` only when an end has no
    /// polygon in reach, or the corridor search fails outright (upstream's `BuildShortcut`).
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
    /// (:386-790) and `PathFinder::getPolyByLocation` (:337-384); upstream(dep): Detour
    /// `dtNavMeshQuery::findNearestPoly` / `findPath` / `findStraightPath` over connected tiles
    #[must_use]
    pub fn find_path_filtered(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
    ) -> Option<Vec<NavPoint>> {
        self.route_filtered(from, to, filter)
            .map(|route| route.points)
    }

    /// [`find_path_filtered`](Self::find_path_filtered) with the route's [`FilteredRoute::complete`]
    /// verdict — upstream's `PATHFIND_NORMAL` against `PATHFIND_INCOMPLETE`.
    #[must_use]
    pub fn route_filtered(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
    ) -> Option<FilteredRoute> {
        self.route_filtered_avoiding(from, to, filter, &[])
    }

    /// [`route_filtered`](Self::route_filtered) around `zones` (see
    /// [`PolyNavMesh::route_filtered_avoiding`]).
    #[must_use]
    pub fn route_filtered_avoiding(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
        zones: &[AvoidZone],
    ) -> Option<FilteredRoute> {
        if !route_endpoints_finite(from, to) {
            return None;
        }
        let passable = |(slot, p): (usize, PolyRef)| filter.passes(self.tiles[slot].0.poly(p).area);
        let (start, _, start_dist) = self.locate(from, filter)?;
        let (end, end_closest, end_dist) = self.locate(to, filter)?;
        // `farFromPoly`: the goal is pulled onto the goal polygon, and the route is INCOMPLETE.
        let far_end = far_end(start_dist, end_dist);
        let far_from_poly = far_end.is_some();
        let goal = if far_from_poly {
            (end_closest.x, end_closest.y, end_closest.z)
        } else {
            to
        };
        // "start and end are on same polygon — just need to move in straight line".
        if start == end {
            return Some(FilteredRoute {
                points: vec![from, goal],
                complete: !far_from_poly,
                far_end,
            });
        }
        let (from_xy, goal_xy) = (Vec2::new(from.0, from.1), Vec2::new(goal.0, goal.1));
        let area_cost = |(slot, p): (usize, PolyRef)| {
            if zones.is_empty() {
                1.0
            } else {
                zone_cost(poly_ring(self.tiles[slot].0, p), zones)
            }
        };
        let (corridor, reached) = self.corridor(start, end, from_xy, goal_xy, passable, area_cost);
        let &(last_slot, last) = corridor.last()?;
        // A partial corridor ends on the polygon nearest the goal; `findStraightPath` clamps the
        // goal onto it.
        let goal = if reached {
            goal
        } else {
            let p = closest_point_on_poly(
                self.tiles[last_slot].0,
                last,
                Vec3::new(goal.0, goal.1, goal.2),
            )
            .0;
            (p.x, p.y, p.z)
        };
        let goal_xy = Vec2::new(goal.0, goal.1);
        let corners = self.straight_path(&corridor, from_xy, goal_xy);
        let corners = self.reattach(&corners, &corridor, from.2, goal.2);
        let complete = reached && !far_from_poly;
        if corners.len() < 2 {
            return Some(FilteredRoute {
                points: vec![from, goal],
                complete,
                far_end,
            });
        }
        Some(FilteredRoute {
            points: self.densify(&corners, &corridor),
            complete,
            far_end,
        })
    }

    /// Subdivides each corner-to-corner segment at ~[`SMOOTH_STEP`]-yard spacing, re-sampling the
    /// height of every inner point on the cross-tile `corridor`'s surface.
    #[expect(
        clippy::many_single_char_names,
        reason = "a/b segment ends, dx/dy deltas, x/y the sample — matching find_path_smooth"
    )]
    fn densify(&self, corners: &[NavPoint], corridor: &[(usize, PolyRef)]) -> Vec<NavPoint> {
        let mut dense: Vec<NavPoint> = Vec::with_capacity(corners.len() * 4);
        dense.push(corners[0]);
        for pair in corners.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len = dx.hypot(dy);
            let steps = smooth_steps(len, a, b);
            let mut last_z = a.2;
            for step in 1..steps {
                #[expect(clippy::cast_precision_loss, reason = "small sample counts")]
                let t = step as f32 / steps as f32;
                let (x, y) = (a.0 + dx * t, a.1 + dy * t);
                // Constrain to the corridor, not the global nearest surface (kills the dip-to-buried).
                let z = self.corridor_height(corridor, x, y, last_z);
                last_z = z;
                dense.push((x, y, z));
            }
            dense.push(b);
        }
        dense
    }

    /// The mesh height at server `(x, y)` nearest `hint_z`, sampled from whichever resident tile owns
    /// the point.
    fn height_at_any(&self, x: f32, y: f32, hint_z: f32) -> Option<f32> {
        let mut best: Option<f32> = None;
        for &(m, _, _) in &self.tiles {
            if let Some(h) = height_at(m, x, y, hint_z)
                && best.is_none_or(|b: f32| (h - hint_z).abs() < (b - hint_z).abs())
            {
                best = Some(h);
            }
        }
        best
    }

    /// A\* corridor + funnel across tiles, returning corner waypoints with heights AND the polygon
    /// corridor they were pulled through (the smooth densifier samples height within it), or `None`
    /// when the goal polygon is not reached within the node budget.
    fn route(&self, from: NavPoint, to: NavPoint) -> Option<(Vec<NavPoint>, TileCorridor)> {
        if !route_endpoints_finite(from, to) {
            return None;
        }
        let from_slot = self.slot_at(from.0, from.1)?;
        let to_slot = self.slot_at(to.0, to.1)?;
        let start = (
            from_slot,
            nearest_poly(self.tiles[from_slot].0, from.0, from.1, from.2)?,
        );
        let end = (
            to_slot,
            nearest_poly(self.tiles[to_slot].0, to.0, to.1, to.2)?,
        );
        let from_xy = Vec2::new(from.0, from.1);
        let to_xy = Vec2::new(to.0, to.1);
        let (corridor, reached) = self.corridor(start, end, from_xy, to_xy, |_| true, |_| 1.0);
        if !reached {
            return None; // partial — let the facade straight-leg toward the goal.
        }
        let corners = self.straight_path(&corridor, from_xy, to_xy);
        let with_heights = self.reattach(&corners, &corridor, from.2, to.2);
        Some((with_heights, corridor))
    }

    /// Height at `(x, y)` restricted to the cross-tile `corridor` polygons — so the smooth densifier
    /// follows the corridor's surface instead of snapping to a stacked buried layer or overhead roof.
    fn corridor_height(&self, corridor: &[(usize, PolyRef)], x: f32, y: f32, hint_z: f32) -> f32 {
        let mut best: Option<f32> = None;
        let mut best_dz = f32::MAX;
        for &(slot, p) in corridor {
            let mesh = self.tiles[slot].0;
            if point_in_poly(mesh, p, x, y)
                && let Some(h) = poly_height(mesh, p, x, y)
            {
                let dz = (h - hint_z).abs();
                if dz < best_dz {
                    best_dz = dz;
                    best = Some(h);
                }
            }
        }
        if let Some(h) = best {
            return h;
        }
        // Silvermoon: same corridor-boundary guard as single-tile `corridor_height` — stay on the
        // corridor's own polygons before ever falling back to a capped global sample.
        let query = Vec3::new(x, y, hint_z);
        let max_xy_sq = CORRIDOR_NEAR_XY * CORRIDOR_NEAR_XY;
        let mut near_best: Option<(f32, f32, f32)> = None;
        for &(slot, p) in corridor {
            let mesh = self.tiles[slot].0;
            let poly = mesh.poly(p);
            if x + CORRIDOR_NEAR_XY < poly.bmin.x
                || x - CORRIDOR_NEAR_XY > poly.bmax.x
                || y + CORRIDOR_NEAR_XY < poly.bmin.y
                || y - CORRIDOR_NEAR_XY > poly.bmax.y
            {
                continue;
            }
            let (closest, _) = closest_point_on_poly(mesh, p, query);
            let xy_sq = (closest.x - x).powi(2) + (closest.y - y).powi(2);
            if xy_sq > max_xy_sq {
                continue;
            }
            let dz = (closest.z - hint_z).abs();
            if near_best.is_none_or(|(b_xy, b_dz, _)| {
                xy_sq < b_xy - 1e-4 || ((xy_sq - b_xy).abs() <= 1e-4 && dz < b_dz)
            }) {
                near_best = Some((xy_sq, dz, closest.z));
            }
        }
        if let Some((_, _, z)) = near_best {
            return z;
        }
        self.height_at_any(x, y, hint_z)
            .filter(|&h| (h - hint_z).abs() <= CORRIDOR_FALLBACK_MAX_DZ)
            .unwrap_or(hint_z)
    }

    /// The polygon an end of a route is located on, with the polygon's point nearest it and that
    /// point's distance from it: the nearest polygon `filter` admits within the 5-yard box, else the
    /// 10-yard one.
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::getPolyByLocation`
    /// (:337-384)
    fn locate(&self, at: NavPoint, filter: PathFilter) -> Option<((usize, PolyRef), Vec3, f32)> {
        let point = Vec3::new(at.0, at.1, at.2);
        let in_box = |extent: f32| {
            let mut best: Option<((usize, PolyRef), Vec3, f32)> = None;
            // Each tile scores by its own header's climb, as Detour's `findNearestPoly` reads
            // `tile->header->walkableClimb` per tile.
            for (slot, &(mesh, _, climb)) in self.tiles.iter().enumerate() {
                let found = nearest_poly_in_box(mesh, point, extent, climb, &|p| {
                    filter.passes(mesh.poly(p).area)
                });
                if let Some((p, closest, score)) = found
                    && best.is_none_or(|(_, _, s)| score < s)
                {
                    best = Some(((slot, p), closest, score));
                }
            }
            best
        };
        in_box(NEAR_POLY_SEARCH)
            .or_else(|| in_box(FAR_POLY_SEARCH))
            .map(|(key, closest, _)| (key, closest, closest.distance(point)))
    }

    /// Casts a ray along the mesh surface from `from` (on polygon `start`) toward `to`, polygon by
    /// polygon, crossing only into polygons `filter` admits. Returns the hit parameter — the
    /// fraction of `from`→`to` reached before a wall (an edge with no admitted polygon beyond it)
    /// stopped the ray, `None` when the ray reaches `to` — and the polygons it crossed.
    ///
    /// upstream(dep): Detour `dtNavMeshQuery::raycast` (`t = FLT_MAX` when nothing is hit)
    fn raycast(
        &self,
        start: (usize, PolyRef),
        from: Vec2,
        to: Vec2,
        filter: PathFilter,
    ) -> (Option<f32>, TileCorridor) {
        /// How far the ray's exit point may sit off a portal and still cross it.
        const PORTAL_EPS: f32 = 0.01;
        let dir = to - from;
        let mut cur = start;
        let mut hit_t = 0.0_f32;
        let mut path: TileCorridor = Vec::new();
        let budget = self
            .tiles
            .iter()
            .map(|(mesh, _, _)| mesh.poly_count())
            .sum::<usize>()
            + 1;
        for _ in 0..budget {
            let (slot, poly) = cur;
            let mesh = self.tiles[slot].0;
            // "Could not hit the polygon, keep the old t and report hit."
            let Some((tmax, exit_edge)) =
                intersect_segment_poly_2d(from, to, poly_ring(mesh, poly))
            else {
                return (Some(hit_t), path);
            };
            hit_t = hit_t.max(tmax);
            path.push(cur);
            // "Ray end is completely inside the polygon."
            let Some(edge) = exit_edge else {
                return (None, path);
            };
            let ring = poly_ring(mesh, poly);
            let (ea, eb) = (ring[edge], ring[(edge + 1) % ring.len()]);
            let exit = from + dir * tmax;
            let on_edge = |q: Vec2| distance_to_segment(q, ea, eb) <= PORTAL_EPS;
            let next = self
                .neighbors(slot, poly)
                .into_iter()
                .find(|&((ns, np), [p, q])| {
                    on_edge(p)
                        && on_edge(q)
                        && distance_to_segment(exit, p, q) <= PORTAL_EPS
                        && filter.passes(self.tiles[ns].0.poly(np).area)
                });
            let Some((next, _)) = next else {
                // A wall: no admitted polygon across the edge the ray leaves through.
                return (Some(hit_t), path);
            };
            cur = next;
        }
        (Some(hit_t), path)
    }

    /// The reference `PathFinder`'s STRAIGHT-LINE route (`calculate(.., straightLine = true)`) for a
    /// mover whose polygon filter is `filter` and whose collision width is `collision_width`: the
    /// ends are located as [`route_filtered`](Self::route_filtered) locates them, then a ray is cast
    /// along the mesh from the start toward the goal instead of searching a corridor.
    ///
    /// - The ray reaching the goal is the straight leg to it, `PATHFIND_NORMAL` when it ends on the
    ///   goal polygon (and neither end is far from its polygon), `PATHFIND_INCOMPLETE` otherwise.
    /// - A ray stopped by a wall is the leg to the hit point, backed off by the mover's collision
    ///   width and grounded on its polygon, `PATHFIND_INCOMPLETE`. A hit within a tenth of the way, a
    ///   hit point on no polygon, or one on the start itself is no route.
    ///
    /// `None` is `PATHFIND_NOPATH`.
    ///
    /// Upstream backs the hit off by `hit - GetCollisionWidth()`, subtracting YARDS from Detour's
    /// hit FRACTION; here the width is taken as the fraction of the ray it is, see
    /// `UPSTREAM_BUGS.md` (Straight-line path backs a ray fraction off by a width in yards).
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
    /// (:414-517, :693-760 the `m_straightLine` raycast, :786-789)
    #[must_use]
    pub fn route_straight_filtered(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
        collision_width: f32,
    ) -> Option<FilteredRoute> {
        /// `if (hit < 0.1f)` — a wall this close in leaves no route.
        const MIN_HIT: f32 = 0.1;
        if !route_endpoints_finite(from, to) {
            return None;
        }
        let (start, _, start_dist) = self.locate(from, filter)?;
        let (end, end_closest, end_dist) = self.locate(to, filter)?;
        let far_end = far_end(start_dist, end_dist);
        let far_from_poly = far_end.is_some();
        let goal = if far_from_poly {
            (end_closest.x, end_closest.y, end_closest.z)
        } else {
            to
        };
        if start == end {
            return Some(FilteredRoute {
                points: vec![from, goal],
                complete: !far_from_poly,
                far_end,
            });
        }
        let (from_xy, goal_xy) = (Vec2::new(from.0, from.1), Vec2::new(goal.0, goal.1));
        let (hit, corridor) = self.raycast(start, from_xy, goal_xy, filter);
        let Some(hit) = hit else {
            return Some(FilteredRoute {
                points: vec![from, goal],
                complete: corridor.last() == Some(&end) && !far_from_poly,
                far_end,
            });
        };
        let length = from_xy.distance(goal_xy);
        let hit = if length > 0.0 {
            hit - collision_width / length
        } else {
            hit
        };
        if hit < MIN_HIT {
            return None;
        }
        let at = Vec3::new(from.0, from.1, from.2).lerp(Vec3::new(goal.0, goal.1, goal.2), hit);
        let ((slot, poly), _, _) = self.locate((at.x, at.y, at.z), filter)?;
        let z = poly_height(self.tiles[slot].0, poly, at.x, at.y).unwrap_or(at.z);
        let at = Vec3::new(at.x, at.y, z);
        if Vec3::new(from.0, from.1, from.2).distance_squared(at) <= 0.01 {
            return None;
        }
        Some(FilteredRoute {
            points: vec![from, (at.x, at.y, at.z)],
            complete: false,
            far_end,
        })
    }

    /// The neighbours of `(slot, poly)` as `(neighbour key, portal)` — intra-tile links plus this
    /// tile-set's cross-ADT boundary links.
    fn neighbors(&self, slot: usize, poly: PolyRef) -> Vec<((usize, PolyRef), [Vec2; 2])> {
        let mesh = self.tiles[slot].0;
        let mut out: Vec<((usize, PolyRef), [Vec2; 2])> = mesh
            .adjacency(poly)
            .map(|link| ((slot, link.neighbor), link_portal(mesh, poly, &link)))
            .collect();
        if let Some(xs) = self.xlinks.get(&(slot, poly)) {
            out.extend(xs.iter().map(|xl| ((xl.to_slot, xl.to_poly), xl.portal)));
        }
        out
    }

    /// Bounded A\* over the multi-tile polygon graph (see [`PolyNavMesh::corridor`]).
    #[expect(
        clippy::too_many_lines,
        reason = "Detour's findPath expansion loop is one cohesive algorithm; splitting it obscures it"
    )]
    fn corridor(
        &self,
        start: (usize, PolyRef),
        end: (usize, PolyRef),
        from_xy: Vec2,
        to_xy: Vec2,
        passable: impl Fn((usize, PolyRef)) -> bool,
        area_cost: impl Fn((usize, PolyRef)) -> f32,
    ) -> (Vec<(usize, PolyRef)>, bool) {
        if start == end {
            return (vec![start], true);
        }
        let mut nodes: Vec<MNode> = Vec::with_capacity(MAX_NODES.min(256));
        // `foldhash` for the A\* dedup map (get + insert per expanded `(slot, poly)`), same as the
        // single-tile [`corridor`].
        let mut index: HashMap<(usize, PolyRef), u32, RandomState> = HashMap::default();
        let mut heap: std::collections::BinaryHeap<HeapItem> = std::collections::BinaryHeap::new();
        nodes.push(MNode {
            key: start,
            pos: from_xy,
            z: poly_height(self.tiles[start.0].0, start.1, from_xy.x, from_xy.y).unwrap_or(0.0),
            cost: 0.0,
            total: from_xy.distance(to_xy) * H_SCALE,
            parent: NO_PARENT,
            closed: false,
        });
        index.insert(start, 0);
        heap.push(HeapItem {
            total: nodes[0].total,
            node: 0,
        });
        let mut last_best = 0u32;
        let mut last_best_cost = nodes[0].total;
        let mut reached = false;
        while let Some(HeapItem { node: cur, total }) = heap.pop() {
            if total > nodes[cur as usize].total {
                continue;
            }
            let cur_key = nodes[cur as usize].key;
            if cur_key == end {
                last_best = cur;
                reached = true;
                break;
            }
            nodes[cur as usize].closed = true;
            let cur_pos = nodes[cur as usize].pos;
            let cur_cost = nodes[cur as usize].cost;
            let cur_z = nodes[cur as usize].z;
            let cur_area_cost = area_cost(cur_key);
            for (nb, portal) in self.neighbors(cur_key.0, cur_key.1) {
                // upstream(dep): Detour `findPath`'s `if (!filter->passFilter(...)) continue;`.
                if !passable(nb) {
                    continue;
                }
                let mid = (portal[0] + portal[1]) * 0.5;
                // Asymmetric vertical cost (free down, costly up), same as single-tile: a route that
                // dips low and climbs a wall/ledge back up loses to one that walks around at grade.
                let mid_z = poly_height(self.tiles[nb.0].0, nb.1, mid.x, mid.y).unwrap_or(cur_z);
                let dz = mid_z - cur_z;
                let vpen = if dz >= 0.0 {
                    VERT_UP_WEIGHT * dz
                } else {
                    VERT_DOWN_WEIGHT * -dz
                };
                // Detour's area-cost weighting, as in the single-tile search.
                let step = cur_pos.distance(mid) * cur_area_cost + vpen;
                let (cost, heuristic) = if nb == end {
                    (cur_cost + step + mid.distance(to_xy) * area_cost(nb), 0.0)
                } else {
                    (cur_cost + step, mid.distance(to_xy) * H_SCALE)
                };
                let total = cost + heuristic;
                let ni = if let Some(ni) = index.get(&nb).copied() {
                    if total >= nodes[ni as usize].total {
                        continue;
                    }
                    let node = &mut nodes[ni as usize];
                    node.pos = mid;
                    node.z = mid_z;
                    node.cost = cost;
                    node.total = total;
                    node.parent = cur;
                    node.closed = false;
                    ni
                } else {
                    if nodes.len() >= MAX_NODES {
                        continue;
                    }
                    #[expect(clippy::cast_possible_truncation, reason = "capped at MAX_NODES")]
                    let ni = nodes.len() as u32;
                    nodes.push(MNode {
                        key: nb,
                        pos: mid,
                        z: mid_z,
                        cost,
                        total,
                        parent: cur,
                        closed: false,
                    });
                    index.insert(nb, ni);
                    ni
                };
                heap.push(HeapItem { total, node: ni });
                if heuristic < last_best_cost {
                    last_best_cost = heuristic;
                    last_best = ni;
                }
            }
        }
        let Some(chain) =
            collect_parent_chain(|n| nodes[n as usize].parent, last_best, nodes.len())
        else {
            tracing::warn!(
                nodes = nodes.len(),
                "nav tile-set corridor parent chain cycled — failing the path instead of growing forever"
            );
            return (Vec::new(), false);
        };
        let corridor = chain.into_iter().map(|n| nodes[n as usize].key).collect();
        (corridor, reached)
    }

    /// The funnel string-pull over a cross-tile corridor (see [`PolyNavMesh::straight_path`]).
    fn straight_path(&self, corridor: &[(usize, PolyRef)], from: Vec2, to: Vec2) -> Vec<Vec2> {
        let mut portals: Vec<(Vec2, Vec2)> = Vec::with_capacity(corridor.len() + 1);
        portals.push((from, from));
        for pair in corridor.windows(2) {
            let ((sa, a), (sb, b)) = (pair[0], pair[1]);
            let [p, q] = self.step_portal(sa, a, sb, b);
            let ca = self.tiles[sa].0.poly(a).center;
            let cb = self.tiles[sb].0.poly(b).center;
            let dir = cb - ca;
            if dir.perp_dot(p - q) < 0.0 {
                portals.push((p, q));
            } else {
                portals.push((q, p));
            }
        }
        portals.push((to, to));
        funnel(&portals)
    }

    /// The portal segment crossed stepping from `(sa, a)` to `(sb, b)` — an intra-tile link when the
    /// slots match, otherwise the boundary link between the two tiles.
    fn step_portal(&self, sa: usize, a: PolyRef, sb: usize, b: PolyRef) -> [Vec2; 2] {
        if sa == sb {
            let mesh = self.tiles[sa].0;
            let link = mesh
                .adjacency(a)
                .find(|l| l.neighbor == b)
                .expect("a same-tile corridor step crosses a real intra-tile link");
            link_portal(mesh, a, &link)
        } else {
            self.xlinks
                .get(&(sa, a))
                .and_then(|xs| {
                    xs.iter()
                        .find(|xl| xl.to_slot == sb && xl.to_poly == b)
                        .map(|xl| xl.portal)
                })
                .expect("a cross-tile corridor step crosses a real boundary link")
        }
    }

    /// Re-attaches heights to server `(x, y)` corners, sampling the CORRIDOR's surface (not the global
    /// nearest) so a corner over a floor-polygon gap doesn't dip to the buried surface below.
    fn reattach(
        &self,
        corners: &[Vec2],
        corridor: &[(usize, PolyRef)],
        start_z: f32,
        end_z: f32,
    ) -> Vec<NavPoint> {
        let mut out: Vec<NavPoint> = Vec::with_capacity(corners.len());
        let mut last = start_z;
        let n = corners.len();
        for (i, p) in corners.iter().enumerate() {
            let z = if i == 0 {
                start_z
            } else {
                let hint = if i == n - 1 { end_z } else { last };
                self.corridor_height(corridor, p.x, p.y, hint)
            };
            last = z;
            out.push((p.x, p.y, z));
        }
        out
    }
}

// ── Zero-copy runtime holder ─────────────────────────────────────────────────────────────────────

/// A memory-mapped `.navtile`, queried in place over its rkyv archive — the zero-copy runtime holder
/// (docs/design/nav-zero-copy-mmap.md). Loading is a page-table map (no read, no allocation, no
/// deserialize); each query recomputes `&ArchivedPolyNavMesh` from the mapped bytes — an O(1) pointer
/// to the archive root — and runs the ordinary generic query over it. This replaces the per-tile
/// [`PolyNavMesh::from_bytes`] deserialize (the nav-load hot path, ~5-7% of steady-state CPU, more
/// under travel or a small resident-tile cap) with nothing.
pub struct MeshHandle {
    /// The mapped file: the 16-byte nav header then the 16-aligned rkyv archive body. Owned so the
    /// borrowed archive stays valid for the handle's lifetime.
    mmap: Mmap,
    /// The agent climb (yards) the tile was built with, from its header — see
    /// [`PolyNavMesh::agent_climb`].
    climb: f32,
}

/// `(path, adt)` pairs whose archive has passed full bytecheck validation once in this process. A
/// `.navtile` is an immutable build artifact, so a later re-open of the same tile (after it was evicted
/// and made resident again) can trust that validation and skip the O(archive) bytecheck — otherwise
/// travel/eviction churn re-pays it on every reload (the residual nav-load cost in the flamegraph).
/// The `adt` is part of the key so the wrong-tile origin guard still fires for a path opened as a
/// different tile; first open of each pair still validates in full.
static VALIDATED: OnceLock<Mutex<ValidatedTiles>> = OnceLock::new();

/// The set of `(path, adt)` tiles [`MeshHandle::open`] has already bytecheck-validated this run.
type ValidatedTiles = HashSet<(PathBuf, (i32, i32))>;

impl MeshHandle {
    /// Maps the `.navtile` at `path` and validates it for ADT tile `adt`. The archive is bytecheck-
    /// validated the first time each path is opened — the same check [`PolyNavMesh::from_bytes`] runs —
    /// so every query can then use the O(1) unchecked root access soundly; the origin baked at build
    /// must match `adt`. Re-opens of an already-validated (immutable) path skip the full bytecheck and
    /// only re-verify the cheap header.
    ///
    /// # Errors
    /// Returns [`QueryError::Load`] if the file cannot be opened/mapped, or [`QueryError::Format`] if
    /// the header/archive is malformed or the baked origin does not match `adt` (a stale/wrong tile).
    pub fn open(path: &Path, adt: (i32, i32)) -> Result<Self, QueryError> {
        let file = File::open(path)
            .map_err(|err| QueryError::Load(format!("open {}: {err}", path.display())))?;
        // SAFETY: a `.navtile` is a read-only build artifact; we only read the mapping and never mutate
        // the file underneath it, so the mapped bytes are effectively immutable for the map's lifetime.
        let mmap = unsafe { Mmap::map(&file) }
            .map_err(|err| QueryError::Load(format!("mmap {}: {err}", path.display())))?;
        let climb = navtile_header_climb(&mmap, nav_build::TERRAIN_AGENT_CLIMB)?;
        let handle = Self { mmap, climb };
        let key = (path.to_path_buf(), adt);
        let validated = VALIDATED.get_or_init(|| Mutex::new(HashSet::new()));
        let already = validated.lock().contains(&key);
        if already {
            // Immutable artifact, already bytecheck-validated this run: re-verify only the cheap header
            // (rejects a truncated/replaced file) and trust the earlier validation for the archive.
            handle.body()?;
        } else {
            handle.validate(adt)?;
            validated.lock().insert(key);
        }
        Ok(handle)
    }

    /// The archive body — the mapped bytes past the 16-byte header — after checking magic/version/kind.
    #[expect(
        clippy::indexing_slicing,
        reason = "the header check proved the mapping holds at least NAVTILE_HEADER_LEN bytes"
    )]
    fn body(&self) -> Result<&[u8], QueryError> {
        navtile_header_climb(&self.mmap, self.climb)?;
        Ok(&self.mmap[NAVTILE_HEADER_LEN..])
    }

    /// Bytecheck-validates the mapped archive and enforces the wrong-tile guard. Run once at [`open`],
    /// so the per-query [`mesh`](Self::mesh) can skip both.
    #[expect(
        clippy::cast_precision_loss,
        reason = "ADT tile indices are small integers (0..=63), exactly representable in f32"
    )]
    fn validate(&self, adt: (i32, i32)) -> Result<(), QueryError> {
        let body = self.body()?;
        let mesh = rkyv::access::<ArchivedPolyNavMesh, rkyv::rancor::Error>(body)
            .map_err(|err| QueryError::Format(format!("navtile rkyv validate: {err}")))?;
        let expected = (
            (32 - adt.0) as f32 * ADT_SIZE,
            (32 - adt.1) as f32 * ADT_SIZE,
        );
        let origin = (mesh.origin.0.to_native(), mesh.origin.1.to_native());
        if (origin.0 - expected.0).abs() + (origin.1 - expected.1).abs() > 1.0 {
            return Err(QueryError::Format(format!(
                "navtile origin {origin:?} != expected {expected:?} for adt {adt:?}"
            )));
        }
        Ok(())
    }

    /// The archive root, re-derived from the mapped bytes each call — O(1) (a pointer to the archive
    /// root at the fixed tail offset, no traversal). Public so the runtime can gather several handles'
    /// meshes into a [`TileSet`] for cross-ADT routing.
    #[doc(hidden)]
    #[must_use]
    pub fn mesh(&self) -> &ArchivedPolyNavMesh {
        self.archive()
    }

    /// The agent climb (yards) the tile was built with — see [`PolyNavMesh::agent_climb`]. A tile
    /// written before the header carried it answers the default config's.
    #[must_use]
    pub fn agent_climb(&self) -> f32 {
        self.climb
    }

    /// The archive root (see [`mesh`](Self::mesh)).
    fn archive(&self) -> &ArchivedPolyNavMesh {
        // The body starts at the fixed 16-byte header offset; `open` validated the header and the whole
        // archive and the mmap is immutable, so no re-check is needed on the hot path.
        let body = &self.mmap[NAVTILE_HEADER_LEN..];
        // SAFETY: these exact bytes passed bytecheck validation in `validate` at `open`; the mmap is
        // immutable for the handle's lifetime and the body is 16-aligned (page-aligned base + 16-byte
        // header), so the archive root is well-formed and correctly aligned for zero-copy access.
        unsafe { rkyv::access_unchecked::<ArchivedPolyNavMesh>(body) }
    }

    /// The walkable path from `from` to `to` (see [`PolyNavMesh::find_path`]). `None` with no route.
    #[must_use]
    pub fn find_path(&self, from: NavPoint, to: NavPoint) -> Option<Vec<NavPoint>> {
        find_path(self.mesh(), from, to)
    }

    /// A dense, surface-hugging path (see [`PolyNavMesh::find_path_smooth`]). `None` with no route.
    #[must_use]
    pub fn find_path_smooth(&self, from: NavPoint, to: NavPoint) -> Option<Vec<NavPoint>> {
        find_path_smooth(self.mesh(), from, to)
    }

    /// The reference `PathFinder`'s route across this terrain tile for a mover whose polygon filter
    /// is `filter`: ends located within the search boxes, a partial route when the goal is out of
    /// reach (see [`PolyNavMesh::find_path_filtered`]).
    #[must_use]
    pub fn find_path_filtered(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
    ) -> Option<Vec<NavPoint>> {
        self.route_filtered(from, to, filter)
            .map(|route| route.points)
    }

    /// [`find_path_filtered`](Self::find_path_filtered) with the route's [`FilteredRoute::complete`]
    /// verdict — upstream's `PATHFIND_NORMAL` against `PATHFIND_INCOMPLETE`.
    #[must_use]
    pub fn route_filtered(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
    ) -> Option<FilteredRoute> {
        self.route_filtered_avoiding(from, to, filter, &[])
    }

    /// [`route_filtered`](Self::route_filtered) around `zones` (see
    /// [`PolyNavMesh::route_filtered_avoiding`]).
    #[must_use]
    pub fn route_filtered_avoiding(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
        zones: &[AvoidZone],
    ) -> Option<FilteredRoute> {
        route_filtered(self.mesh(), from, to, filter, zones, self.climb)
    }

    /// The mesh height at server `(x, y)` nearest `hint_z`, or `None` off-mesh.
    #[must_use]
    pub fn height_at(&self, x: f32, y: f32, hint_z: f32) -> Option<f32> {
        height_at(self.mesh(), x, y, hint_z)
    }

    /// Whether server `(x, y)` lies on any polygon's walkable footprint.
    #[must_use]
    pub fn contains(&self, point: NavPoint) -> bool {
        contains(self.mesh(), point)
    }

    /// A random walkable point within `radius` of `center`, or `None` off-mesh.
    #[must_use]
    pub fn random_point_around(&self, center: NavPoint, radius: f32) -> Option<NavPoint> {
        random_point_around(self.mesh(), center, radius)
    }

    /// The number of coarse polygons in the graph. Read-only tooling accessor.
    #[doc(hidden)]
    #[must_use]
    pub fn poly_count(&self) -> usize {
        self.mesh().poly_count()
    }

    /// The full walkable surface as server-frame detail triangles. Read-only tooling accessor.
    #[doc(hidden)]
    #[must_use]
    pub fn debug_surface(&self) -> Vec<DebugTri> {
        debug_surface(self.mesh())
    }

    /// The ADT's OUTER perimeter edges as server-frame segments. Read-only tooling accessor.
    #[doc(hidden)]
    #[must_use]
    pub fn debug_border_edges(&self) -> Vec<[Vec3; 2]> {
        debug_border_edges(self.mesh())
    }

    /// The cross-sub-tile seam portals as server-frame segments. Read-only tooling accessor.
    #[doc(hidden)]
    #[must_use]
    pub fn debug_seam_portals(&self) -> Vec<[Vec3; 2]> {
        debug_seam_portals(self.mesh())
    }

    /// A per-polygon reachability mask (BFS from `seed`). Read-only tooling accessor.
    #[doc(hidden)]
    #[must_use]
    pub fn reachable_from(&self, seed: PolyRef) -> Vec<bool> {
        reachable_from(self.mesh(), seed)
    }

    /// The coarse polygon under server point `p` (nearest in height to `p.2`). Read-only tooling accessor.
    #[doc(hidden)]
    #[must_use]
    pub fn poly_at(&self, p: NavPoint) -> Option<PolyRef> {
        nearest_poly(self.mesh(), p.0, p.1, p.2)
    }
}

#[cfg(test)]
mod tests {
    use glam::{U16Vec3, Vec3};
    use rerecast::{Aabb3d, AreaType, DetailNavmesh, PolygonNavmesh, SubMesh as DetailSubMesh};

    use nav_build::{NavmeshTile, SUBTILE_SIZE, SubMesh};

    use super::{
        NO_PARENT, PolyNavMesh, collect_parent_chain, recast_to_server, route_endpoints_finite,
    };

    /// An acyclic parent chain walks to the root, best-first; a cycled chain (the Detour
    /// `getPathToNode` failure that OOM'd production on 2026-08-03) is detected and refused
    /// instead of growing without bound.
    #[test]
    fn parent_chain_walks_acyclic_and_refuses_cycles() {
        // parents: 0 is the root; 1 -> 0; 2 -> 1.
        let parents = [NO_PARENT, 0, 1];
        let chain = collect_parent_chain(|n| parents[n as usize], 2, parents.len());
        assert_eq!(chain, Some(vec![0, 1, 2]));

        // 2 -> 1 -> 2: a re-parenting cycle. Must be None, not an infinite loop.
        let cycled = [NO_PARENT, 2, 1];
        assert_eq!(
            collect_parent_chain(|n| cycled[n as usize], 2, cycled.len()),
            None
        );
        // A self-parent (tightest cycle) is refused too.
        let selfie = [0];
        assert_eq!(
            collect_parent_chain(|n| selfie[n as usize], 0, selfie.len()),
            None
        );
    }

    /// Non-finite route endpoints are rejected before any search runs.
    #[test]
    fn non_finite_route_endpoints_are_rejected() {
        assert!(route_endpoints_finite((0.0, 1.0, 2.0), (3.0, 4.0, 5.0)));
        assert!(!route_endpoints_finite(
            (f32::NAN, 1.0, 2.0),
            (3.0, 4.0, 5.0)
        ));
        assert!(!route_endpoints_finite(
            (0.0, 1.0, 2.0),
            (3.0, f32::INFINITY, 5.0)
        ));
    }

    /// A single-sub-tile tile holding one axis-aligned unit-ish square polygon at a known Recast-space
    /// footprint, sloped in height so barycentric interpolation is observable. The square spans cell
    /// `x,z ∈ [0, 10]` at `cell_size = 1`, with corner heights set via the detail mesh.
    fn one_square_tile() -> NavmeshTile {
        // Recast-space square corners (CCW on XZ): (0,0),(10,0),(10,10),(0,10) in cells.
        let poly = PolygonNavmesh {
            vertices: vec![
                U16Vec3::new(0, 0, 0),
                U16Vec3::new(10, 0, 0),
                U16Vec3::new(10, 0, 10),
                U16Vec3::new(0, 0, 10),
            ],
            // nvp = 6: four verts then NO_INDEX padding; all edges are borders (no neighbours).
            polygons: vec![
                0,
                1,
                2,
                3,
                PolygonNavmesh::NO_INDEX,
                PolygonNavmesh::NO_INDEX,
            ],
            polygon_neighbors: vec![PolygonNavmesh::NO_CONNECTION; 6],
            flags: vec![0],
            regions: vec![rerecast::RegionId::default()],
            areas: vec![AreaType(63)],
            max_vertices_per_polygon: 6,
            aabb: Aabb3d {
                min: Vec3::new(0.0, 0.0, 0.0),
                max: Vec3::new(10.0, 10.0, 10.0),
            },
            cell_size: 1.0,
            cell_height: 1.0,
            border_size: 0,
            max_edge_error: 0.0,
        };
        // Detail mesh: the same square as two triangles, in Recast **world** space (Vec3), with a
        // height ramp along Recast +x (z-height = x). Winding matches the coarse poly.
        let detail = DetailNavmesh {
            meshes: vec![DetailSubMesh {
                base_vertex_index: 0,
                vertex_count: 4,
                base_triangle_index: 0,
                triangle_count: 2,
            }],
            vertices: vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(10.0, 10.0, 0.0),
                Vec3::new(10.0, 10.0, 10.0),
                Vec3::new(0.0, 0.0, 10.0),
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
            triangle_flags: vec![0, 0],
        };
        NavmeshTile {
            submeshes: vec![SubMesh {
                sub: (0, 0),
                poly,
                detail,
            }],
        }
    }

    #[test]
    fn loads_one_polygon_from_a_tile() {
        let mesh = PolyNavMesh::from_tile(one_square_tile(), (32, 32));
        assert_eq!(mesh.poly_count(), 1);
    }

    #[test]
    fn point_location_inside_and_outside_the_square() {
        let mesh = PolyNavMesh::from_tile(one_square_tile(), (32, 32));
        // The Recast square (x,z ∈ [0,10]) maps to server (x=-z, y=-x) ∈ [-10, 0]².
        let inside = recast_to_server(Vec3::new(5.0, 0.0, 5.0));
        assert!(mesh.contains((inside.x, inside.y, 0.0)));
        assert!(super::nearest_poly(&mesh, inside.x, inside.y, 0.0).is_some());
        // Well outside the footprint.
        assert!(!mesh.contains((inside.x + 100.0, inside.y, 0.0)));
        assert!(super::nearest_poly(&mesh, inside.x + 100.0, inside.y, 0.0).is_none());
    }

    #[test]
    fn height_interpolates_over_the_detail_ramp() {
        let mesh = PolyNavMesh::from_tile(one_square_tile(), (32, 32));
        // Detail height = Recast x. At Recast x = 2.5 the surface is 2.5; at x = 7.5 it is 7.5.
        for rx in [2.5f32, 5.0, 7.5] {
            let s = recast_to_server(Vec3::new(rx, 0.0, 5.0));
            let h = mesh.height_at(s.x, s.y, 0.0).expect("on-mesh height");
            assert!((h - rx).abs() < 1e-3, "height at recast x={rx} was {h}");
        }
    }

    /// A sub-tile-sized flat square placed at `aabb_min` (Recast frame), one Recast cell = one
    /// sub-tile (`cell_size = SUBTILE_SIZE`), so its server footprint is exactly the inner rect of its
    /// `(sub_x, sub_y)` grid cell — letting a two-square tile exercise seam stitching with exact
    /// (un-truncated) vertex coordinates.
    fn unit_sub(sub: (u8, u8), aabb_min: Vec3) -> SubMesh {
        let s = SUBTILE_SIZE;
        let poly = PolygonNavmesh {
            vertices: vec![
                U16Vec3::new(0, 0, 0),
                U16Vec3::new(1, 0, 0),
                U16Vec3::new(1, 0, 1),
                U16Vec3::new(0, 0, 1),
            ],
            polygons: vec![
                0,
                1,
                2,
                3,
                PolygonNavmesh::NO_INDEX,
                PolygonNavmesh::NO_INDEX,
            ],
            polygon_neighbors: vec![PolygonNavmesh::NO_CONNECTION; 6],
            flags: vec![0],
            regions: vec![rerecast::RegionId::default()],
            areas: vec![AreaType(63)],
            max_vertices_per_polygon: 6,
            aabb: Aabb3d {
                min: aabb_min,
                max: aabb_min + Vec3::new(s, s, s),
            },
            cell_size: s,
            cell_height: s,
            border_size: 0,
            max_edge_error: 0.0,
        };
        let world =
            |cx: f32, cz: f32| Vec3::new(aabb_min.x + cx * s, aabb_min.y, aabb_min.z + cz * s);
        let detail = DetailNavmesh {
            meshes: vec![DetailSubMesh {
                base_vertex_index: 0,
                vertex_count: 4,
                base_triangle_index: 0,
                triangle_count: 2,
            }],
            vertices: vec![
                world(0.0, 0.0),
                world(1.0, 0.0),
                world(1.0, 1.0),
                world(0.0, 1.0),
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
            triangle_flags: vec![0, 0],
        };
        SubMesh { sub, poly, detail }
    }

    #[test]
    fn ext_links_stitch_adjacent_sub_tiles_by_edge_overlap() {
        // Sub-tiles (0,0) and (1,0) of ADT (32,32) (origin at server (0,0)): their server footprints
        // abut along the seam at x = -SUBTILE_SIZE. (1,0) sits one sub-tile further out (its Recast
        // aabb.min.z is one sub-tile deeper), so the two independently-built squares share that seam.
        let tile = NavmeshTile {
            submeshes: vec![
                unit_sub((0, 0), Vec3::new(0.0, 0.0, 0.0)),
                unit_sub((1, 0), Vec3::new(0.0, 0.0, SUBTILE_SIZE)),
            ],
        };
        let mesh = PolyNavMesh::from_tile(tile, (32, 32));
        assert_eq!(mesh.poly_count(), 2);
        // The shared seam yields one bidirectional link (one entry on each polygon's adjacency).
        assert_eq!(
            mesh.ext_link_count(),
            2,
            "the two abutting sub-tiles must be stitched across their shared seam"
        );
        // The recorded portal spans the full shared seam (server y ∈ [-SUBTILE_SIZE, 0] at x = -S).
        let portal = mesh
            .adjacency
            .iter()
            .flatten()
            .find_map(|l| l.portal)
            .expect("a seam portal");
        for p in portal {
            assert!(
                (p.x + SUBTILE_SIZE).abs() < 1e-2,
                "portal endpoints lie on the seam line x = -SUBTILE_SIZE, got {p:?}"
            );
        }
        let (ylo, yhi) = (portal[0].y.min(portal[1].y), portal[0].y.max(portal[1].y));
        assert!(
            (ylo + SUBTILE_SIZE).abs() < 1e-2 && yhi.abs() < 1e-2,
            "portal should span the full shared seam, got y ∈ [{ylo}, {yhi}]"
        );
    }

    #[test]
    fn flattened_navtile_round_trips_through_rkyv() {
        // A real two-sub-tile tile with a stitched seam exercises the whole archived graph: polys,
        // ring, adjacency (including an ext link carrying a portal), by_pos, grid, border edges, and a
        // detail sub-mesh — the runtime `.navtile` payload end to end.
        let tile = NavmeshTile {
            submeshes: vec![
                unit_sub((0, 0), Vec3::new(0.0, 0.0, 0.0)),
                unit_sub((1, 0), Vec3::new(0.0, 0.0, SUBTILE_SIZE)),
            ],
        };
        let adt = (32, 32);
        let built = PolyNavMesh::from_tile(tile, adt);
        let bytes = built.to_bytes().expect("encode navtile");

        // Loading the archive reproduces the flattened graph exactly.
        let loaded = PolyNavMesh::from_bytes(&bytes, adt).expect("decode navtile");
        assert_eq!(loaded.poly_count(), built.poly_count());
        assert_eq!(loaded.ext_link_count(), built.ext_link_count());
        assert_eq!(loaded.ring.len(), built.ring.len());
        assert_eq!(loaded.border_edges.len(), built.border_edges.len());
        assert_eq!(
            loaded.adjacency.iter().map(Vec::len).sum::<usize>(),
            built.adjacency.iter().map(Vec::len).sum::<usize>(),
        );

        // Guards: the wrong tile (baked origin mismatch) and a corrupt header are rejected, not misread.
        assert!(PolyNavMesh::from_bytes(&bytes, (10, 10)).is_err());
        let mut corrupt = bytes.clone();
        corrupt[0] ^= 0xFF;
        assert!(PolyNavMesh::from_bytes(&corrupt, adt).is_err());
    }

    /// The zero-copy [`MeshHandle`]: mmapping a `.navtile` and querying the archive in place answers
    /// **identically** to the owned mesh — the whole point of increment 2 (no deserialize, same
    /// results). Also checks the origin + header guards fire at `open`.
    #[test]
    fn mmap_handle_matches_the_owned_query() {
        use super::MeshHandle;
        let tile = NavmeshTile {
            submeshes: vec![
                unit_sub((0, 0), Vec3::new(0.0, 0.0, 0.0)),
                unit_sub((1, 0), Vec3::new(0.0, 0.0, SUBTILE_SIZE)),
            ],
        };
        let adt = (32, 32);
        let owned = PolyNavMesh::from_tile(tile, adt);
        let bytes = owned.to_bytes().expect("encode navtile");

        let dir = std::env::temp_dir().join(format!("navq-mmap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("32_32.navtile");
        std::fs::write(&path, &bytes).expect("write navtile");

        let handle = MeshHandle::open(&path, adt).expect("mmap-open navtile");
        assert_eq!(handle.poly_count(), owned.poly_count());

        // A route across the stitched seam must match the owned mesh's route byte-for-byte (the query
        // is deterministic and the archived scalars are bit-identical to the owned ones).
        let (fx, fy) = sub_center(0, 0);
        let (tx, ty) = sub_center(1, 0);
        let owned_path = owned
            .find_path((fx, fy, 0.0), (tx, ty, 0.0))
            .expect("owned route");
        let mmap_path = handle
            .find_path((fx, fy, 0.0), (tx, ty, 0.0))
            .expect("mmap route");
        assert_eq!(
            owned_path, mmap_path,
            "the mmapped archive must answer identically to the owned mesh"
        );
        assert_eq!(handle.debug_surface().len(), owned.debug_surface().len());

        // Re-opening the same (path, adt) hits the validated-path cache (skips the bytecheck, cheap
        // header re-check only) and still answers identically.
        let reopened = MeshHandle::open(&path, adt).expect("re-open cached navtile");
        assert_eq!(reopened.poly_count(), owned.poly_count());
        assert_eq!(
            reopened.find_path((fx, fy, 0.0), (tx, ty, 0.0)),
            Some(mmap_path)
        );

        // Guards: wrong tile (origin mismatch) and a corrupt header are rejected at open — the origin
        // guard still fires because the validated-path cache is keyed on (path, adt).
        assert!(MeshHandle::open(&path, (10, 10)).is_err());
        let cpath = dir.join("corrupt.navtile");
        let mut corrupt = bytes;
        corrupt[0] ^= 0xFF;
        std::fs::write(&cpath, &corrupt).expect("write corrupt");
        assert!(MeshHandle::open(&cpath, adt).is_err());

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A tile's navtile carries the agent climb it was built with, and both readers (the owned load
    /// and the zero-copy mmap) hand it back; a tile written at v6, before the header carried it, still
    /// reads, with the default config's climb. An older version is still refused.
    ///
    /// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::buildMoveMapTile`
    /// (`params.walkableClimb`)
    #[test]
    fn a_navtile_carries_its_agent_climb_and_a_v6_tile_still_reads() {
        use super::{MeshHandle, NAVTILE_CLIMB_AT};
        let adt = (32, 32);
        let climb = nav_build::BASE_UNIT_DIM * 7.0;
        let bytes = PolyNavMesh::from_tile(one_square_tile(), adt)
            .with_agent_climb(climb)
            .to_bytes()
            .expect("encode");
        let loaded = PolyNavMesh::from_bytes(&bytes, adt).expect("decode");
        assert!((loaded.agent_climb() - climb).abs() < f32::EPSILON);

        let mut v6 = bytes.clone();
        v6[4..6].copy_from_slice(&6u16.to_le_bytes());
        v6[NAVTILE_CLIMB_AT..NAVTILE_CLIMB_AT + 4].fill(0);
        let old = PolyNavMesh::from_bytes(&v6, adt).expect("a v6 navtile still decodes");
        assert!((old.agent_climb() - nav_build::TERRAIN_AGENT_CLIMB).abs() < f32::EPSILON);
        assert_eq!(old.poly_count(), loaded.poly_count());

        let dir = std::env::temp_dir().join(format!("navq-climb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let (new_path, old_path) = (dir.join("v7.navtile"), dir.join("v6.navtile"));
        std::fs::write(&new_path, &bytes).expect("write v7");
        std::fs::write(&old_path, &v6).expect("write v6");
        let handle = MeshHandle::open(&new_path, adt).expect("mmap-open v7");
        assert!((handle.agent_climb() - climb).abs() < f32::EPSILON);
        let handle = MeshHandle::open(&old_path, adt).expect("mmap-open v6");
        assert!((handle.agent_climb() - nav_build::TERRAIN_AGENT_CLIMB).abs() < f32::EPSILON);

        let mut v5 = v6;
        v5[4..6].copy_from_slice(&5u16.to_le_bytes());
        assert!(PolyNavMesh::from_bytes(&v5, adt).is_err());
        let v5_path = dir.join("v5.navtile");
        std::fs::write(&v5_path, &v5).expect("write v5");
        assert!(MeshHandle::open(&v5_path, adt).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A route's start is located by the tile's OWN agent climb. The start hangs 2.4 yards over a
    /// lower floor and half a yard beside a higher one it has no link to: Detour scores the lower
    /// floor by how far the point is above it BEYOND the climb, so under the default 4-cell climb
    /// (1.07 yd) the higher floor is nearer and the route to the lower floor's centre cannot be
    /// completed, while a tile built with a 7-cell climb (1.87 yd, Azeroth `36_53`'s) puts the start on
    /// the lower floor and completes it — through the owned mesh, the mmap and a tile set alike.
    ///
    /// upstream(dep): Detour `dtNavMeshQuery::findNearestPoly` (`tile->header->walkableClimb`)
    #[test]
    fn a_routes_start_is_located_by_the_tiles_own_agent_climb() {
        use super::{FilteredRoute, MeshHandle, PathFilter, TileSet};
        let adt = (32, 32);
        let s = SUBTILE_SIZE;
        let tile = || NavmeshTile {
            submeshes: vec![
                unit_sub((0, 0), Vec3::new(0.0, 0.0, 0.0)),
                unit_sub((1, 0), Vec3::new(0.0, 3.0, s)),
            ],
        };
        let start = recast_to_server(Vec3::new(s / 2.0, 2.4, s - 0.5));
        let goal = recast_to_server(Vec3::new(s / 2.0, 0.0, s / 2.0));
        let (start, goal) = ((start.x, start.y, start.z), (goal.x, goal.y, goal.z));
        let dir = std::env::temp_dir().join(format!("navq-locate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        for (cells, completes) in [(4.0, false), (7.0, true)] {
            let mesh = PolyNavMesh::from_tile(tile(), adt)
                .with_agent_climb(nav_build::BASE_UNIT_DIM * cells);
            assert_eq!(mesh.ext_link_count(), 0, "the two floors are not linked");
            let route = |r: Option<FilteredRoute>| r.expect("both ends locate").complete;
            assert_eq!(
                route(mesh.route_filtered(start, goal, PathFilter::PLAYERBOT)),
                completes,
                "owned mesh, {cells} cells"
            );
            let path = dir.join(format!("{cells}.navtile"));
            std::fs::write(&path, mesh.to_bytes().expect("encode")).expect("write");
            let handle = MeshHandle::open(&path, adt).expect("mmap-open");
            assert_eq!(
                route(handle.route_filtered(start, goal, PathFilter::PLAYERBOT)),
                completes,
                "mmap, {cells} cells"
            );
            let set = TileSet::new(vec![(handle.mesh(), adt, handle.agent_climb())]);
            assert_eq!(
                route(set.route_filtered(start, goal, PathFilter::PLAYERBOT)),
                completes,
                "tile set, {cells} cells"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A tile with two sub-tiles that do **not** share a seam (diagonal neighbours) gets no ext links.
    #[test]
    fn non_adjacent_sub_tiles_are_not_stitched() {
        let tile = NavmeshTile {
            submeshes: vec![
                unit_sub((0, 0), Vec3::new(0.0, 0.0, 0.0)),
                unit_sub((1, 1), Vec3::new(SUBTILE_SIZE, 0.0, SUBTILE_SIZE)),
            ],
        };
        let mesh = PolyNavMesh::from_tile(tile, (32, 32));
        assert_eq!(mesh.ext_link_count(), 0);
    }

    #[test]
    fn debug_surface_emits_every_detail_triangle() {
        // Two stitched sub-tiles, each a 2-triangle square → four detail triangles total.
        let tile = NavmeshTile {
            submeshes: vec![
                unit_sub((0, 0), Vec3::new(0.0, 0.0, 0.0)),
                unit_sub((1, 0), Vec3::new(0.0, 0.0, SUBTILE_SIZE)),
            ],
        };
        let mesh = PolyNavMesh::from_tile(tile, (32, 32));
        let tris = mesh.debug_surface();
        assert_eq!(tris.len(), 4, "one DebugTri per detail triangle");
        // Every triangle is tagged with a real polygon and carries the fixture's area id (63).
        for t in &tris {
            assert!((t.poly as usize) < mesh.poly_count());
            assert_eq!(t.area, 63);
        }
    }

    #[test]
    fn reachable_from_partitions_disconnected_islands() {
        // Diagonal (non-seam-sharing) sub-tiles: two polygons with no link between them.
        let tile = NavmeshTile {
            submeshes: vec![
                unit_sub((0, 0), Vec3::new(0.0, 0.0, 0.0)),
                unit_sub((1, 1), Vec3::new(SUBTILE_SIZE, 0.0, SUBTILE_SIZE)),
            ],
        };
        let mesh = PolyNavMesh::from_tile(tile, (32, 32));
        assert_eq!(mesh.ext_link_count(), 0, "precondition: two islands");
        let reach = mesh.reachable_from(0);
        assert_eq!(reach.len(), mesh.poly_count());
        assert_eq!(
            reach.iter().filter(|&&r| r).count(),
            1,
            "the flood must not cross to the disconnected island"
        );
        assert!(reach[0], "the seed polygon is reachable from itself");
    }

    /// The centre `(x, y)` of sub-tile `(sx, sy)` in ADT `(32, 32)` (origin at server `(0, 0)`).
    fn sub_center(sx: u8, sy: u8) -> (f32, f32) {
        let s = SUBTILE_SIZE;
        (-(f32::from(sx) + 0.5) * s, -(f32::from(sy) + 0.5) * s)
    }

    #[test]
    fn find_path_routes_across_a_seam() {
        let tile = NavmeshTile {
            submeshes: vec![
                unit_sub((0, 0), Vec3::new(0.0, 0.0, 0.0)),
                unit_sub((1, 0), Vec3::new(0.0, 0.0, SUBTILE_SIZE)),
            ],
        };
        let mesh = PolyNavMesh::from_tile(tile, (32, 32));
        let (fx, fy) = sub_center(0, 0);
        let (tx, ty) = sub_center(1, 0);
        let path = mesh
            .find_path((fx, fy, 0.0), (tx, ty, 0.0))
            .expect("a route across the shared seam");
        assert!(path.len() >= 2);
        let first = path[0];
        let last = path[path.len() - 1];
        assert!((first.0 - fx).hypot(first.1 - fy) < 1e-2, "starts at from");
        assert!((last.0 - tx).hypot(last.1 - ty) < 1.0, "ends at to");
        // Every waypoint stays on the walkable mesh (the funnel never leaves the corridor).
        for p in &path {
            assert!(mesh.contains(*p), "waypoint {p:?} is off-mesh");
        }
    }

    /// A [`TileSet`] stitches two adjacent ADTs and routes a corridor across their shared boundary —
    /// the cross-ADT analogue of `find_path_routes_across_a_seam`. Each ADT alone cannot cross its own
    /// boundary (returns `None`); stitched, the set finds the route.
    #[test]
    fn tileset_routes_across_an_adt_boundary() {
        use super::{ADT_SIZE, TileSet};
        let s = SUBTILE_SIZE;
        // ADT (32,32) has origin at server (0,0); its far low-x edge is the boundary at x = -ADT_SIZE.
        // Place a square hugging that edge: server x ∈ [-ADT_SIZE, -ADT_SIZE + s], y ∈ [-s, 0].
        let a_tile = NavmeshTile {
            submeshes: vec![unit_sub((0, 0), Vec3::new(0.0, 0.0, ADT_SIZE - s))],
        };
        // ADT (33,32) sits just across that boundary; its mirror square spans x ∈ [-ADT_SIZE - s,
        // -ADT_SIZE], y ∈ [-s, 0], so the two squares abut along x = -ADT_SIZE.
        let b_tile = NavmeshTile {
            submeshes: vec![unit_sub((0, 0), Vec3::new(0.0, 0.0, ADT_SIZE))],
        };
        let a = PolyNavMesh::from_tile(a_tile, (32, 32));
        let b = PolyNavMesh::from_tile(b_tile, (33, 32));

        let from = (-ADT_SIZE + s * 0.5, -s * 0.5, 0.0);
        let to = (-ADT_SIZE - s * 0.5, -s * 0.5, 0.0);

        // Neither ADT alone can route to a point in the other.
        assert_eq!(
            a.find_path(from, to),
            None,
            "one ADT cannot route across its own boundary"
        );

        // Stitched into a TileSet, the query routes across the shared boundary.
        let set = TileSet::new(vec![
            (&a, (32, 32), a.agent_climb()),
            (&b, (33, 32), b.agent_climb()),
        ]);
        let path = set
            .find_path(from, to)
            .expect("a route across the shared ADT boundary");
        assert!(path.len() >= 2);
        let last = path[path.len() - 1];
        assert!(
            (path[0].0 - from.0).hypot(path[0].1 - from.1) < 1e-2,
            "starts at from"
        );
        assert!((last.0 - to.0).hypot(last.1 - to.1) < 1.0, "ends at to");
    }

    #[test]
    fn find_path_to_disconnected_goal_returns_none() {
        // Diagonal (unstitched) sub-tiles: no corridor connects them.
        let tile = NavmeshTile {
            submeshes: vec![
                unit_sub((0, 0), Vec3::new(0.0, 0.0, 0.0)),
                unit_sub((1, 1), Vec3::new(SUBTILE_SIZE, 0.0, SUBTILE_SIZE)),
            ],
        };
        let mesh = PolyNavMesh::from_tile(tile, (32, 32));
        let (fx, fy) = sub_center(0, 0);
        let (tx, ty) = sub_center(1, 1);
        assert_eq!(mesh.find_path((fx, fy, 0.0), (tx, ty, 0.0)), None);
    }

    #[test]
    fn same_polygon_path_is_a_direct_segment() {
        let mesh = PolyNavMesh::from_tile(one_square_tile(), (32, 32));
        let a = recast_to_server(Vec3::new(3.0, 0.0, 3.0));
        let b = recast_to_server(Vec3::new(7.0, 0.0, 7.0));
        let path = mesh
            .find_path((a.x, a.y, 0.0), (b.x, b.y, 0.0))
            .expect("both points share one polygon");
        assert_eq!(path.len(), 2, "a within-polygon path is just its endpoints");
    }

    /// The funnel pulls the path onto the inside corner of a bend: a start, a gate lying entirely to
    /// one side of the straight line, and a goal that forces the path through the gate's near endpoint.
    #[test]
    fn funnel_pulls_the_inside_corner() {
        use glam::Vec2;

        // Gate at x = 1 spanning y ∈ [1, 2] (north of the y = 0 straight line). Travel is +x, so the
        // funnel's `left` slot takes the geometric-right (lower) endpoint (1, 1).
        let portals = vec![
            (Vec2::new(0.0, 0.0), Vec2::new(0.0, 0.0)),
            (Vec2::new(1.0, 1.0), Vec2::new(1.0, 2.0)),
            (Vec2::new(2.0, 0.0), Vec2::new(2.0, 0.0)),
        ];
        let corners = super::funnel(&portals);
        assert_eq!(corners.len(), 3, "start, inside corner, goal");
        assert!(
            (corners[1] - Vec2::new(1.0, 1.0)).length() < 1e-3,
            "the path hugs the near gate endpoint, got {:?}",
            corners[1]
        );
    }

    #[test]
    fn funnel_of_a_straight_tube_is_just_the_endpoints() {
        use glam::Vec2;
        let portals = vec![
            (Vec2::new(0.0, 0.0), Vec2::new(0.0, 0.0)),
            (Vec2::new(1.0, 1.0), Vec2::new(1.0, -1.0)),
            (Vec2::new(2.0, 1.0), Vec2::new(2.0, -1.0)),
            (Vec2::new(3.0, 0.0), Vec2::new(3.0, 0.0)),
        ];
        let corners = super::funnel(&portals);
        assert_eq!(
            corners.len(),
            2,
            "a straight corridor pulls to a single segment"
        );
    }

    /// A 3×3 grid of one-square sub-tiles of ADT (32, 32), every edge-adjacent pair stitched.
    fn grid_mesh() -> PolyNavMesh {
        let s = SUBTILE_SIZE;
        let mut submeshes = Vec::new();
        for sx in 0..3u8 {
            for sy in 0..3u8 {
                let min = Vec3::new(f32::from(sy) * s, 0.0, f32::from(sx) * s);
                submeshes.push(unit_sub((sx, sy), min));
            }
        }
        PolyNavMesh::from_tile(NavmeshTile { submeshes }, (32, 32))
    }

    /// Whether any segment of `path` comes within `radius` of `center`.
    fn path_enters(path: &[super::NavPoint], center: (f32, f32), radius: f32) -> bool {
        let centre = glam::Vec2::new(center.0, center.1);
        path.windows(2).any(|pair| {
            let start = glam::Vec2::new(pair[0].0, pair[0].1);
            let seg = glam::Vec2::new(pair[1].0, pair[1].1) - start;
            let along = if seg.length_squared() > 0.0 {
                ((centre - start).dot(seg) / seg.length_squared()).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (start + seg * along).distance(centre) < radius
        })
    }

    /// An avoid zone on the straight line makes the route bend round the polygon it touches — the
    /// reference `PathFinder::setArea` + `setAreaCost` — and with no zone the same query walks
    /// straight through. The live capture: bots walking to their next quest spot were jumped by the
    /// mobs on the way, because the avoid zones were dropped on the floor.
    #[test]
    fn an_avoid_zone_bends_the_route_round_it() {
        use super::{AvoidZone, PathFilter};
        let mesh = grid_mesh();
        let (fx, fy) = sub_center(0, 0);
        let (tx, ty) = sub_center(2, 0);
        let mob = sub_center(1, 0);
        let from = (fx, fy, 0.0);
        let to = (tx, ty, 0.0);

        let plain = mesh
            .route_filtered(from, to, PathFilter::PLAYERBOT)
            .expect("a straight route");
        assert!(
            path_enters(&plain.points, mob, 10.0),
            "without a zone the route runs past the mob"
        );

        let zones = [AvoidZone {
            x: mob.0,
            y: mob.1,
            radius: 10.0,
            cost: 20.0,
        }];
        let around = mesh
            .route_filtered_avoiding(from, to, PathFilter::PLAYERBOT, &zones)
            .expect("a route around the zone");
        assert!(around.complete, "it still reaches the goal");
        assert!(
            !path_enters(&around.points, mob, SUBTILE_SIZE * 0.5),
            "the route keeps out of the zone's polygon: {:?}",
            around.points
        );
        let last = around.points[around.points.len() - 1];
        assert!((last.0 - tx).hypot(last.1 - ty) < 1.0, "ends at the goal");

        // The cross-tile planner weighs the zone the same way.
        let set = super::TileSet::new(vec![(&mesh, (32, 32), mesh.agent_climb())]);
        let stitched = set
            .route_filtered_avoiding(from, to, PathFilter::PLAYERBOT, &zones)
            .expect("a stitched route around the zone");
        assert!(
            !path_enters(&stitched.points, mob, SUBTILE_SIZE * 0.5),
            "the tile-set route keeps out of the zone's polygon: {:?}",
            stitched.points
        );
        let straight = set
            .route_filtered(from, to, PathFilter::PLAYERBOT)
            .expect("a stitched straight route");
        assert!(path_enters(&straight.points, mob, 10.0));
    }

    /// A zone with no cheaper way round is still crossed (finite cost), and a cost of `1` is no zone.
    #[test]
    fn an_avoid_zone_with_no_way_round_is_crossed() {
        use super::{AvoidZone, PathFilter};
        let tile = NavmeshTile {
            submeshes: vec![
                unit_sub((0, 0), Vec3::new(0.0, 0.0, 0.0)),
                unit_sub((1, 0), Vec3::new(0.0, 0.0, SUBTILE_SIZE)),
                unit_sub((2, 0), Vec3::new(0.0, 0.0, SUBTILE_SIZE * 2.0)),
            ],
        };
        let mesh = PolyNavMesh::from_tile(tile, (32, 32));
        let (fx, fy) = sub_center(0, 0);
        let (tx, ty) = sub_center(2, 0);
        let mob = sub_center(1, 0);
        let zones = [AvoidZone {
            x: mob.0,
            y: mob.1,
            radius: 10.0,
            cost: 20.0,
        }];
        let route = mesh
            .route_filtered_avoiding((fx, fy, 0.0), (tx, ty, 0.0), PathFilter::PLAYERBOT, &zones)
            .expect("the only corridor");
        assert!(route.complete);
        let neutral = [AvoidZone {
            cost: 1.0,
            ..zones[0]
        }];
        assert_eq!(
            mesh.route_filtered_avoiding(
                (fx, fy, 0.0),
                (tx, ty, 0.0),
                PathFilter::PLAYERBOT,
                &neutral
            ),
            mesh.route_filtered((fx, fy, 0.0), (tx, ty, 0.0), PathFilter::PLAYERBOT),
        );
    }

    /// The densify step count is hard-capped: a corrupt navmesh coordinate (a non-finite or absurd
    /// segment length) must NOT turn `(len / SMOOTH_STEP) as u32` into a ~4-billion-iteration loop that
    /// allocates tens of GB and OOM-kills the server. A normal segment is unaffected.
    #[test]
    fn smooth_steps_clamps_an_absurd_segment_instead_of_ooming() {
        use super::{MAX_SMOOTH_STEPS, smooth_steps};
        let p = (0.0, 0.0, 0.0);
        // Normal short segment: exact (30 yd / 3 yd = 10 samples).
        assert_eq!(smooth_steps(30.0, p, (30.0, 0.0, 0.0)), 10);
        // The failure modes that produced the 64 GB OOM: +inf saturates the cast to u32::MAX, an
        // absurd finite length overflows it — both must clamp to the ceiling, never explode.
        assert_eq!(
            smooth_steps(f32::INFINITY, p, (1.0, 0.0, 0.0)),
            MAX_SMOOTH_STEPS
        );
        assert_eq!(smooth_steps(1e30, p, (1.0, 0.0, 0.0)), MAX_SMOOTH_STEPS);
        // NaN saturates the cast to 0 (a degenerate segment), which is already safe.
        assert_eq!(smooth_steps(f32::NAN, p, (1.0, 0.0, 0.0)), 0);
    }

    /// Silvermoon: when a corridor point grazes the edge of a floor polygon beneath a much higher
    /// surface (like Ironforge's mountain top 200+ yd over the city floor), `corridor_height` must
    /// stay on the corridor's own surface instead of snapping up onto the roof.
    #[test]
    fn corridor_height_does_not_spike_onto_an_overhead_roof_at_poly_edge() {
        let floor_sub = unit_sub((0, 0), Vec3::new(0.0, 0.0, 0.0));
        let roof_sub = unit_sub((0, 0), Vec3::new(0.0, 200.0, 0.0));
        let tile = NavmeshTile {
            submeshes: vec![floor_sub, roof_sub],
        };
        let mesh = PolyNavMesh::from_tile(tile, (32, 32));
        let (cx, cy) = sub_center(0, 0);
        // Query just outside the floor polygon's edge (within `CORRIDOR_NEAR_XY`), passing only
        // the floor polygon as the corridor.
        let floor_poly = super::nearest_poly(&mesh, cx, cy, 0.0).expect("floor polygon exists");
        let edge_x = cx - SUBTILE_SIZE * 0.5 - 0.1;
        let z = super::corridor_height(&mesh, &[floor_poly], edge_x, cy, 0.0);
        assert!(
            z.abs() < 5.0,
            "corridor_height must stay near floor z=0 instead of jumping to roof z=200, got {z}"
        );

        let set = super::TileSet::new(vec![(&mesh, (32, 32), mesh.agent_climb())]);
        let set_z = set.corridor_height(&[(0, floor_poly)], edge_x, cy, 0.0);
        assert!(
            set_z.abs() < 5.0,
            "TileSet::corridor_height must stay near floor z=0, got {set_z}"
        );
    }
}
