//! Runtime navigation queries for the pure-Rust nav stack.
//!
//! The third of namigator's three folded jobs, and the one `crates/nav`'s `backend_rust` `NavMap`
//! is built from:
//!   - pathing (`find_path`, `find_path_smooth`, `height_at`, `random_point_around`) over a
//!     [`NavMesh`] — a Detour-style polygon-corridor query over the coarse `rerecast::PolygonNavmesh`
//!     stored per ADT (ADR 0014; see [`poly_mesh`]),
//!   - line of sight / indoor (`line_of_sight`, `is_indoors`) and the `WMOAreaTable` area probe
//!     (`area_info`) as ray casts against the per-tile `parry3d` collision BVH, skipping M2-tagged
//!     triangles (see [`CollisionBvh`]),
//!   - line of sight against *runtime-spawned* game-object models — doors, summoned ice blocks — in
//!     the map-owned [`DynamicModels`] tree, the reference's `Map::m_dyn_tree` (see [`dyn_tree`]).
//!
//! All coordinates are the server frame `(x, y, z)`; the Recast↔server axis swap is applied once, at
//! navmesh load, inside [`poly_mesh`].

#![warn(missing_docs)]

mod collision_bvh;
mod dyn_tree;
mod poly_mesh;

pub use collision_bvh::{AreaInfo, CollisionBvh, LiquidInfo};
pub use dyn_tree::{DynModel, DynamicModels};
// The Detour-style polygon-corridor query (ADR 0014). `NavMesh` is its facade-facing alias, so
// `crates/nav`'s `backend_rust` and the existing tests need no rename. `MeshHandle` is the zero-copy
// mmap runtime holder the backend actually residents (querying the archive in place).
pub use poly_mesh::{
    AvoidZone, DebugTri, FilteredRoute, MeshHandle, PathFilter, PolyNavMesh,
    PolyNavMesh as NavMesh, PolyRef, RouteEnd, TileSet,
};
// The generic query surface. `TileSet<'a, M>` carries the `M: MeshView` bound into `nav`'s backend,
// so the trait (and the small by-value view structs its accessors return) must be nameable there.
// Hidden from docs — an internal extension point (the owned `PolyNavMesh` and, in the zero-copy
// loader, `ArchivedPolyNavMesh` are the only impls), not part of the curated API.
#[doc(hidden)]
pub use poly_mesh::{
    ArchivedPolyNavMesh, BorderEdgeView, LinkView, MeshView, PolyView, SubMeshView,
};

/// A point in world coordinates, matching `nav::NavPoint`.
pub type NavPoint = (f32, f32, f32);

/// Failures loading nav artifacts or answering a query.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum QueryError {
    /// A tile artifact was missing or unreadable.
    #[error("loading nav artifact: {0}")]
    Load(String),
    /// A tile artifact's magic/version did not match this build.
    #[error("nav artifact format mismatch: {0}")]
    Format(String),
}
