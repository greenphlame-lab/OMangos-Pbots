//! Offline navmesh generation and the on-disk tile format for the pure-Rust nav stack.
//!
//! The second of namigator's three folded jobs. Given a [`nav_geom::CollisionTile`] per ADT, this
//! crate will (M2/M3):
//!   - build a `parry3d` collision BVH over the triangle soup → `.navbvh` (line-of-sight/indoor),
//!   - run `rerecast` to voxelize the walkable surface into a polygon + detail navmesh → `.navtile`,
//!   - fold the per-chunk area ids → `.navarea`,
//!
//! all serialized under a per-map directory that the server loads on demand — replacing namigator's
//! `Nav/<map>/*.nav` + `BVH/*.bvh`.
//!
//! This module (M0) fixes the format identity (magic/version) and the on-disk path layout shared by
//! the builder and the runtime loader; generation is filled in per milestone.
//!
//! upstream(dep): namigator `MapBuilder` (`MeshBuilder`/`BVHConstructor`) + the `.nav`/`.bvh` layout.

#![warn(missing_docs)]

use std::path::{Path, PathBuf};

mod collision;
mod config;
mod navmesh;
mod pipeline;

pub use collision::{
    CollisionData, build_bvh, decode_collision, decode_collision_bvh, encode_collision,
    m2_triangle_count,
};
pub use config::{BASE_UNIT_DIM, GeneratorConfig, TileBuildConfig, VERTEX_PER_TILE};
pub use navmesh::{
    MODEL_AGENT_CLIMB, NAV_AREA_GROUND, NAV_AREA_GROUND_STEEP, NAV_AREA_MAGMA_SLIME,
    NAV_AREA_WATER, NavmeshTile, SUBTILE_SIZE, SUBTILES_PER_ADT, SubMesh, TERRAIN_AGENT_CLIMB,
    TRANSPORT_MODEL_DISPLAYS, decode_navmesh, encode_navmesh, generate_model_navmesh,
    generate_navmesh,
};
pub use pipeline::{MeshEncoder, NavBuildMap, build_nav_data, build_tile};

/// Magic prefixing every pure-Rust nav artifact — `OMaNGOS NaV`, format epoch 1.
pub const NAV_FORMAT_MAGIC: [u8; 4] = *b"ONV1";

/// On-disk format version; bump on any incompatible layout change so a stale cache is rejected
/// rather than misread. v2 stored a navmesh tile as a postcard vector of per-sub-tile meshes; v3 moved
/// to the already-flattened `PolyNavMesh` as an rkyv archive (flatten at build time — see
/// `nav_query::PolyNavMesh::{from_tile,to_bytes}`); v4 also stores the collision `.navbvh` BVH trailer
/// as an rkyv archive (was postcard — see `collision`); v5 adds the per-tile WMO group table and the
/// per-triangle group index the `WMOAreaTable.dbc` area probe reads (`nav_geom::WmoGroupArea`); v6
/// adds those groups' `MLIQ` liquid volumes (`nav_geom::WmoLiquidVolume`), without which a WMO-only
/// instance has no lava, slime or water at all; v7 writes the tile's Recast `walkableClimb` (yards)
/// into the flattened navtile's header — Detour's per-tile `dtMeshHeader::walkableClimb`, which
/// `findNearestPoly` scores a polygon below or above the point by. Every other artifact's layout
/// is unchanged from v6, so v6 tiles are still read ([`NAV_FORMAT_VERSION_MIN`]): a v6 navtile
/// carries no climb and is queried with the default config's ([`TERRAIN_AGENT_CLIMB`]). Older tiles
/// must be re-extracted.
pub const NAV_FORMAT_VERSION: u16 = 7;

/// The oldest on-disk version still read (see [`NAV_FORMAT_VERSION`]).
pub const NAV_FORMAT_VERSION_MIN: u16 = 6;

/// Whether an artifact written at `version` is still read.
#[must_use]
pub const fn nav_format_readable(version: u16) -> bool {
    version >= NAV_FORMAT_VERSION_MIN && version <= NAV_FORMAT_VERSION
}

/// The kind of per-tile artifact, selecting its file extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileArtifact {
    /// The rerecast polygon + detail navmesh for pathing (`.navtile`).
    Mesh,
    /// The parry3d collision BVH + per-triangle tags for line of sight (`.navbvh`).
    Bvh,
    /// The per-chunk area-id grid (`.navarea`).
    Area,
}

impl TileArtifact {
    /// The file extension for this artifact kind (without the dot).
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Mesh => "navtile",
            Self::Bvh => "navbvh",
            Self::Area => "navarea",
        }
    }
}

/// The directory holding one map's pure-Rust nav artifacts, under a `rnav/` root kept separate from
/// namigator's `Nav/` so both backends' data can coexist on disk during the migration.
#[must_use]
pub fn map_dir(nav_root: &Path, map_name: &str) -> PathBuf {
    nav_root.join("rnav").join(map_name)
}

/// The path of one tile artifact: `<nav_root>/rnav/<map>/<xx>_<yy>.<ext>`, with the ADT indices
/// zero-padded to two digits exactly as namigator names its `.nav` tiles.
#[must_use]
pub fn tile_path(
    nav_root: &Path,
    map_name: &str,
    tile: (i32, i32),
    artifact: TileArtifact,
) -> PathBuf {
    map_dir(nav_root, map_name).join(format!(
        "{:02}_{:02}.{}",
        tile.0,
        tile.1,
        artifact.extension()
    ))
}

/// The path of one game-object model's navmesh — a transport deck or an elevator car, keyed by its
/// `GameObjectDisplayInfo` id: `<nav_root>/gameobjects/go<display:04>.navtile`, beside the model
/// artifact and outside every `rnav/<map>` directory. Map-independent, like the model it is built
/// from, and named as the reference names its `mmaps/go%04u.mmtile`.
/// upstream: classic/src/game/MotionGenerators/MoveMap.cpp `GO_FILE_NAME_FORMAT`
#[must_use]
pub fn model_navmesh_path(nav_root: &Path, display_id: u32) -> PathBuf {
    nav_root.join("gameobjects").join(format!(
        "go{display_id:04}.{}",
        TileArtifact::Mesh.extension()
    ))
}

/// Failures generating or serializing nav artifacts.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum BuildError {
    /// Assembling the source geometry failed.
    #[error(transparent)]
    Geom(#[from] nav_geom::GeomError),
    /// Writing an artifact to disk failed.
    #[error("writing nav artifact: {0}")]
    Io(String),
    /// Navmesh generation rejected the input geometry.
    #[error("navmesh generation: {0}")]
    Generate(String),
    /// The generator config file is malformed.
    #[error("mmap generator config: {0}")]
    Config(String),
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{TileArtifact, map_dir, tile_path};

    #[test]
    fn tile_paths_are_zero_padded_under_the_map_dir() {
        let root = Path::new("/data/nav");
        assert_eq!(
            map_dir(root, "Azeroth"),
            Path::new("/data/nav/rnav/Azeroth")
        );
        assert_eq!(
            tile_path(root, "Azeroth", (3, 54), TileArtifact::Mesh),
            Path::new("/data/nav/rnav/Azeroth/03_54.navtile")
        );
        assert_eq!(
            tile_path(root, "Kalimdor", (32, 32), TileArtifact::Bvh),
            Path::new("/data/nav/rnav/Kalimdor/32_32.navbvh")
        );
    }

    #[test]
    fn model_navmeshes_are_named_by_zero_padded_display_id() {
        let root = Path::new("/data/nav");
        assert_eq!(
            super::model_navmesh_path(root, 360),
            Path::new("/data/nav/gameobjects/go0360.navtile")
        );
        assert_eq!(
            super::model_navmesh_path(root, 3031),
            Path::new("/data/nav/gameobjects/go3031.navtile")
        );
    }

    #[test]
    fn artifact_extensions_are_distinct() {
        assert_ne!(
            TileArtifact::Mesh.extension(),
            TileArtifact::Bvh.extension()
        );
        assert_ne!(
            TileArtifact::Bvh.extension(),
            TileArtifact::Area.extension()
        );
    }
}
