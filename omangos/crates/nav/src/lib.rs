//! Facade over one map's navigation data: navmesh paths, line of sight, and mesh heights.
//!
//! The public surface — [`NavMap`], [`NavError`], [`NavPoint`], and `build_nav_data` — is the seam
//! the rest of the server depends on (`crates/world-core` for runtime queries, `tools/extractor` for
//! the offline build). It is backed by the all-Rust nav stack (`nav-geom` geometry extraction +
//! `nav-build` navmesh/BVH generation + `nav-query` Detour-style polygon-corridor pathing / parry3d
//! line of sight), which replaced the vendored C++ namigator (ADR 0013 supersedes ADR 0005; the query
//! layer is ADR 0014). See [`backend_rust`].
//!
//! Alongside the per-tile artifacts, the build writes one map-independent
//! [`GAMEOBJECT_MODELS_FILE`]: the collision mesh of every `GameObjectDisplayInfo` model, which the
//! runtime places into a per-map **dynamic** tree as game objects spawn (doors, summoned ice
//! blocks). Line of sight is then `static && dynamic`, exactly as `Map::IsInLineOfSight` composes it.
//! Because it is map-independent it also has a standalone entry point,
//! [`build_gameobject_models`] (`bin/extractor gameobject-models`), so a data root whose navmeshes
//! are already built can gain or refresh it without rebuilding any of them.
//!
//! The data is produced offline by `bin/extractor nav`; the server only ever reads the generated
//! `data/nav` artifacts. Each map task owns its [`NavMap`] and loads ADT tiles lazily around
//! players — single-threaded mutable access, per ADR 0001.

#![warn(missing_docs)]

/// A point on the navigation mesh — world `(x, y, z)`.
pub type NavPoint = (f32, f32, f32);

mod backend_rust;
pub use backend_rust::{
    GAMEOBJECT_MODELS_FILE, IGNORE_M2, LosView, M2_BLOCKS, ModelArtifact, NavError, NavMap,
    RandomMover, build_gameobject_models, build_gameobject_navmeshes, build_nav_data,
};
// The payload of the `WMOAreaTable.dbc` area probe (`NavMap::area_info` / `LosView::area_info`):
// world-core pairs the triple with the DBC to resolve a building interior's area id.
pub use nav_geom::{LIQUID_TILE_SIZE, WmoGroupArea, WmoLiquidGrid, WmoLiquidVolume};
// The offline build's inputs: the map being built and the reference generator's per-map / per-tile
// Recast config (`extractor nav --mmap-config`).
pub use nav_build::{GeneratorConfig, NavBuildMap};
// The payload of the WMO liquid probe (`NavMap::liquid_level`): world-core pairs the
// `LiquidType.dbc` entry with the DBC to get the liquid's flag bits, exactly as
// `TerrainInfo::getLiquidStatus` does.
pub use nav_query::{AreaInfo, AvoidZone, FilteredRoute, LiquidInfo, PathFilter, RouteEnd};
