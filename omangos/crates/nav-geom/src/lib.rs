//! 1.12.1 client collision-geometry assembly for the pure-Rust nav stack.
//!
//! namigator folds three jobs into one C++ library; this crate owns the first — turning the
//! client's ADT terrain, WMO buildings, and M2 doodads into a world-space collision trimesh per
//! ADT tile, plus the per-chunk area-id grid. The generation (`nav-build`) and query (`nav-query`)
//! crates consume [`CollisionTile`].
//!
//! This module (M0) defines the data types and the ADT tiling math shared across the stack; the
//! extractor that fills a [`CollisionTile`] from the client MPQs is added in M1.
//!
//! upstream(dep): namigator `MapBuilder`/`parser` (ADT/WMO/M2 readers + placement transforms).

#![warn(missing_docs)]

use glam::Vec3;

mod coords;
mod extract;
mod gomodels;
mod liquid;
mod m2;
mod model;
mod terrain;
mod wdt;
mod wmo;

pub use coords::{MID, QUAD};
pub use extract::GeometryExtractor;
pub use gomodels::{GameObjectMesh, GameObjectModels};
pub use liquid::{LIQUID_TILE_SIZE, NO_WMO_LIQUID, NavLiquid, WmoLiquidGrid, WmoLiquidVolume};

/// One ADT tile is 533 1/3 yards on a side; 16 MCNK chunks, 8 terrain quads per chunk.
///
/// Matches `nav::NavMap::ensure_loaded`'s constant so the pure-Rust tile cache keys line up with
/// the namigator facade's dedupe.
pub const ADT_SIZE: f32 = 533.333_3;

/// MCNK chunks per ADT side.
pub const CHUNKS_PER_ADT: usize = 16;

/// One MCNK chunk is `ADT_SIZE / 16` yards on a side (16 = [`CHUNKS_PER_ADT`]).
pub const CHUNK_SIZE: f32 = ADT_SIZE / 16.0;

/// The ADT tile coordinate `(tile_x, tile_y)` containing world `(x, y)`.
///
/// Derived exactly as `nav::NavMap::ensure_loaded` (and namigator) do — `32 - world / ADT_SIZE`,
/// floored — so a tile loaded here is keyed identically to the facade's `loaded` set.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "ADT indices are small integers by construction (0..=63)"
)]
pub fn tile_of(x: f32, y: f32) -> (i32, i32) {
    (
        (32.0 - (x / ADT_SIZE)).floor() as i32,
        (32.0 - (y / ADT_SIZE)).floor() as i32,
    )
}

/// The server-frame centre `(x, y)` of ADT tile `(tx, ty)` — the inverse of [`tile_of`]. Tile indices
/// decrease as the world coordinate increases (`WoW`'s grid origin is at the map's high corner), so
/// the tile's high corner is `(32 - t) * ADT_SIZE` and its centre is half an ADT further in.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    reason = "ADT tile indices are small integers, exactly representable in f32"
)]
pub fn tile_center(tx: i32, ty: i32) -> (f32, f32) {
    let corner = |t: i32| (32 - t) as f32 * ADT_SIZE;
    (corner(tx) - ADT_SIZE * 0.5, corner(ty) - ADT_SIZE * 0.5)
}

/// Per-triangle collision tag: the source class in the low bits plus an indoor marker bit.
///
/// One byte per triangle, indexed by triangle id — the design's `Vec<u8>` tag array. The query
/// layer reads this in the line-of-sight narrow phase to skip M2 doodads (`ignoreM2Model`) and to answer
/// `is_indoors` from the indoor bit, without any extra spatial structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TriTag(u8);

impl TriTag {
    /// Walkable/blocking terrain (ADT MCVT surface).
    pub const TERRAIN: Self = Self(0);
    /// A WMO (building) triangle — blocks line of sight whatever `ignoreM2Model` the query passes.
    pub const WMO: Self = Self(1);
    /// An M2 doodad triangle — blocks line of sight unless the query sets the reference's
    /// `ignoreM2Model` (`WorldModel::IntersectRay`'s `modelFlags & MOD_M2` skip).
    pub const M2: Self = Self(2);

    /// Bit OR-ed into a triangle that belongs to an indoor WMO group.
    const INDOOR_BIT: u8 = 0x80;
    const CLASS_MASK: u8 = 0x0F;

    /// Marks this triangle as belonging to an indoor WMO group.
    #[must_use]
    pub const fn indoor(self) -> Self {
        Self(self.0 | Self::INDOOR_BIT)
    }

    /// Whether this triangle is inside an indoor WMO group.
    #[must_use]
    pub const fn is_indoor(self) -> bool {
        self.0 & Self::INDOOR_BIT != 0
    }

    /// Whether this is an M2 doodad triangle (skipped by a line-of-sight cast that sets
    /// `ignoreM2Model`).
    #[must_use]
    pub const fn is_m2(self) -> bool {
        self.0 & Self::CLASS_MASK == Self::M2.0
    }

    /// Whether this is a terrain triangle.
    #[must_use]
    pub const fn is_terrain(self) -> bool {
        self.0 & Self::CLASS_MASK == Self::TERRAIN.0
    }

    /// Whether this is a WMO (building) triangle.
    #[must_use]
    pub const fn is_wmo(self) -> bool {
        self.0 & Self::CLASS_MASK == Self::WMO.0
    }

    /// The raw byte, for serialization alongside the collision mesh.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Reconstructs a tag from its raw byte.
    #[must_use]
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }
}

/// Sentinel [`CollisionTile::tri_groups`] entry: this triangle belongs to no WMO group (terrain, or
/// an M2 doodad — `ModelInstance::intersectPoint` bails on `MOD_M2` because "M2 files don't contain
/// area info, only WMO files").
pub const NO_WMO_GROUP: u32 = u32::MAX;

/// The `WMOAreaTable.dbc` key of one placed WMO group, plus that group's `MOGP` flags.
///
/// This is the payload the reference's `VMapManager2::getAreaInfo` yields — `flags`, `adtId`,
/// `rootId`, `groupId` — sourced from the same three client fields:
///
/// | field                        | client source                       | `WMOAreaTable.dbc` column |
/// |------------------------------|-------------------------------------|---------------------------|
/// | [`root_wmo_id`](Self::root_wmo_id)   | the root WMO's `MOHD.RootWMOID`      | `wmo_id` (`m_WMOID`)      |
/// | [`name_set_id`](Self::name_set_id)   | the ADT/WDT `MODF.nameSet` of the placement | `name_set_id` (`m_NameSetID`) |
/// | [`group_wmo_id`](Self::group_wmo_id) | the group file's `MOGP.groupWMOID`   | `wmo_group_id` (`m_WMOGroupID`) |
///
/// `group_wmo_id` is signed because the client stores `0xFFFFFFFF` for a root-level ("whole
/// building") row and the reference reads it back into an `int32` — the DBC genuinely holds `-1`
/// rows.
///
/// upstream: classic/src/game/vmap/WorldModel.h [`GroupModel`] (`iMogpFlags`, `iGroupWMOID`) +
/// classic/src/game/vmap/ModelInstance.h [`ModelSpawn`] (`adtId`) + `WorldModel::RootWMOID`
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WmoGroupArea {
    /// The root WMO's `MOHD.RootWMOID` — the reference's `rootId`.
    pub root_wmo_id: u32,
    /// The placement's `MODF.nameSet` — the reference's `adtId`.
    pub name_set_id: u32,
    /// The group's `MOGP.groupWMOID` — the reference's `groupId`.
    pub group_wmo_id: i32,
    /// The group's `MOGP` flags; bit `0x8000` marks an OUTDOOR group (`IsOutdoorWMO`).
    pub mogp_flags: u32,
}

/// The area id at each MCNK chunk of one ADT tile, as read from the ADT's `MCNK` headers.
///
/// Row-major over `CHUNKS_PER_ADT × CHUNKS_PER_ADT` chunks, indexed `chunk_x * 16 + chunk_y`
/// where the axes match [`tile_of`] (x → first, y → second). `0` means "unknown" (chunk not
/// present).
#[derive(Debug, Clone)]
pub struct AreaGrid {
    tile: (i32, i32),
    chunks: Box<[u32; CHUNKS_PER_ADT * CHUNKS_PER_ADT]>,
}

impl AreaGrid {
    /// An empty grid (all chunks unknown) for the given ADT tile.
    #[must_use]
    pub fn empty(tile: (i32, i32)) -> Self {
        Self {
            tile,
            chunks: Box::new([0; CHUNKS_PER_ADT * CHUNKS_PER_ADT]),
        }
    }

    /// The ADT tile this grid covers.
    #[must_use]
    pub fn tile(&self) -> (i32, i32) {
        self.tile
    }

    /// Sets the area id for chunk `(chunk_x, chunk_y)` (both `0..16`); out-of-range is ignored.
    pub fn set(&mut self, chunk_x: usize, chunk_y: usize, area_id: u32) {
        if chunk_x < CHUNKS_PER_ADT
            && chunk_y < CHUNKS_PER_ADT
            && let Some(slot) = self.chunks.get_mut(chunk_x * CHUNKS_PER_ADT + chunk_y)
        {
            *slot = area_id;
        }
    }

    /// The area id at world `(x, y)`, or `None` when the containing chunk is unknown or the point
    /// is outside this tile.
    #[must_use]
    pub fn lookup(&self, x: f32, y: f32) -> Option<u32> {
        if tile_of(x, y) != self.tile {
            return None;
        }
        // Offset from the tile's high corner (coordinates decrease with chunk index), in chunks.
        #[expect(
            clippy::cast_precision_loss,
            reason = "ADT tile indices are small integers (0..=63), exactly representable in f32"
        )]
        let (origin_x, origin_y) = (
            (32 - self.tile.0) as f32 * ADT_SIZE,
            (32 - self.tile.1) as f32 * ADT_SIZE,
        );
        let (rel_x, rel_y) = (origin_x - x, origin_y - y);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "rel_* are within [0, ADT_SIZE) for an in-tile point, so the index is 0..16"
        )]
        let (cx, cy) = ((rel_x / CHUNK_SIZE) as usize, (rel_y / CHUNK_SIZE) as usize);
        self.chunks
            .get(cx.min(CHUNKS_PER_ADT - 1) * CHUNKS_PER_ADT + cy.min(CHUNKS_PER_ADT - 1))
            .copied()
            .filter(|&a| a != 0)
    }
}

/// One ADT tile's collision geometry: a world-space triangle soup with per-triangle tags plus the
/// area grid. The unit of extraction, generation, and lazy runtime loading.
#[derive(Debug, Clone)]
pub struct CollisionTile {
    /// The ADT tile coordinate, per [`tile_of`].
    pub tile: (i32, i32),
    /// World-space vertices.
    pub verts: Vec<Vec3>,
    /// Triangles as indices into [`verts`](Self::verts).
    pub tris: Vec<[u32; 3]>,
    /// Per-triangle tags; `tags.len() == tris.len()`.
    pub tags: Vec<TriTag>,
    /// Every placed WMO group whose triangles this tile carries, in placement order. Indexed by
    /// [`tri_groups`](Self::tri_groups).
    pub wmo_groups: Vec<WmoGroupArea>,
    /// Per-triangle index into [`wmo_groups`](Self::wmo_groups), or [`NO_WMO_GROUP`];
    /// `tri_groups.len() == tris.len()`.
    pub tri_groups: Vec<u32>,
    /// The `MLIQ` liquid volumes of the placed WMO groups in this tile, each naming the
    /// [`wmo_groups`](Self::wmo_groups) index it belongs to. A group with no liquid has no entry —
    /// most do not, so this stays empty for the overwhelming majority of tiles.
    ///
    /// upstream: classic/src/game/vmap/WorldModel.h `GroupModel::iLiquid`
    pub wmo_liquids: Vec<WmoLiquidVolume>,
    /// The ADT liquid surface the navmesh build rasterizes: world-space triangles, two per liquid
    /// quad the terrain selection kept (see `terrain`), each with its [`NavLiquid`] in
    /// [`liquid_kinds`](Self::liquid_kinds). Not part of the collision soup.
    ///
    /// upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `MeshData::liquidVerts` /
    /// `liquidTris` / `liquidType`
    pub liquid_tris: Vec<[Vec3; 3]>,
    /// The [`NavLiquid`] of each [`liquid_tris`](Self::liquid_tris) entry.
    pub liquid_kinds: Vec<NavLiquid>,
    /// Per-chunk area ids for this tile.
    pub areas: AreaGrid,
}

impl CollisionTile {
    /// An empty tile (no geometry) for the given ADT coordinate.
    #[must_use]
    pub fn empty(tile: (i32, i32)) -> Self {
        Self {
            tile,
            verts: Vec::new(),
            tris: Vec::new(),
            tags: Vec::new(),
            wmo_groups: Vec::new(),
            tri_groups: Vec::new(),
            wmo_liquids: Vec::new(),
            liquid_tris: Vec::new(),
            liquid_kinds: Vec::new(),
            areas: AreaGrid::empty(tile),
        }
    }

    /// Appends one ADT liquid-surface triangle of kind `kind` for the navmesh build.
    pub fn push_liquid_triangle(&mut self, a: Vec3, b: Vec3, c: Vec3, kind: NavLiquid) {
        self.liquid_tris.push([a, b, c]);
        self.liquid_kinds.push(kind);
    }

    /// Every liquid-surface triangle the navmesh build rasterizes, with its kind: the ADT liquid,
    /// then each placed WMO group's `MLIQ` surface.
    ///
    /// upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::loadMap` +
    /// `TerrainBuilder::loadVMap` (both append to `MeshData::liquidTris`)
    #[must_use]
    pub fn liquid_surface(&self) -> Vec<([Vec3; 3], NavLiquid)> {
        let mut out: Vec<([Vec3; 3], NavLiquid)> = self
            .liquid_tris
            .iter()
            .copied()
            .zip(self.liquid_kinds.iter().copied())
            .collect();
        for volume in &self.wmo_liquids {
            let kind = volume.grid.nav_liquid();
            out.extend(
                volume
                    .surface_triangles()
                    .into_iter()
                    .map(|tri| (tri, kind)),
            );
        }
        out
    }

    /// Appends one triangle with its tag, pushing three fresh vertices. Vertices are not
    /// deduplicated — the collision consumers (parry3d BVH, rerecast voxelizer) do not require a
    /// welded mesh, and per-triangle vertices keep the tag/triangle indices trivially aligned.
    ///
    /// The triangle carries no WMO group ([`NO_WMO_GROUP`]) — terrain and M2 doodads, neither of
    /// which the reference's area probe reads. Use [`push_wmo_triangle`](Self::push_wmo_triangle)
    /// for building geometry.
    pub fn push_triangle(&mut self, a: Vec3, b: Vec3, c: Vec3, tag: TriTag) {
        self.push_wmo_triangle(a, b, c, tag, NO_WMO_GROUP);
    }

    /// Appends one triangle with its tag and the [`wmo_groups`](Self::wmo_groups) index of the WMO
    /// group it belongs to (or [`NO_WMO_GROUP`]).
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a tile's vertex count is far below u32::MAX (~10^6 at most)"
    )]
    pub fn push_wmo_triangle(&mut self, a: Vec3, b: Vec3, c: Vec3, tag: TriTag, group: u32) {
        let base = self.verts.len() as u32;
        self.verts.push(a);
        self.verts.push(b);
        self.verts.push(c);
        self.tris.push([base, base + 1, base + 2]);
        self.tags.push(tag);
        self.tri_groups.push(group);
    }

    /// Appends `group` to this tile's WMO group table and returns its index, or [`NO_WMO_GROUP`]
    /// past `u32::MAX - 1` groups (which no real tile approaches).
    pub fn add_wmo_group(&mut self, group: WmoGroupArea) -> u32 {
        let index = u32::try_from(self.wmo_groups.len()).unwrap_or(NO_WMO_GROUP);
        if index == NO_WMO_GROUP {
            return NO_WMO_GROUP;
        }
        self.wmo_groups.push(group);
        index
    }

    /// The subset of this tile's geometry the runtime collision queries actually consult: WMO and M2
    /// triangles, i.e. everything that is **not** terrain.
    ///
    /// Line of sight rays against WMO only and `is_indoors` probes WMO+M2 (both ignore terrain — the
    /// game's VMAP model never occludes sight with the ground). Terrain is needed only in-process to
    /// voxelise the walkable navmesh, so it must not be persisted into the `.navbvh`: a whole ADT of
    /// terrain is ~65k triangles that would build a multi-MB BVH no query ever traverses. Filtering
    /// it out here shrinks a typical open-wilderness tile's collision artifact to empty. Vertices are
    /// per-triangle (never welded), so kept triangles carry their own three vertices cleanly.
    #[must_use]
    #[expect(
        clippy::indexing_slicing,
        reason = "triangle vertex indices are an extractor invariant, in range of `verts`"
    )]
    pub fn query_geometry(&self) -> Self {
        let mut out = Self::empty(self.tile);
        // The group table is carried across whole: every entry belongs to a WMO group, and WMO
        // triangles all survive the filter, so no entry is orphaned and the indices stay valid.
        // The liquid volumes ride along for the same reason — they index `wmo_groups`, which is
        // copied unchanged, so their `group` fields stay correct.
        out.wmo_groups.clone_from(&self.wmo_groups);
        out.wmo_liquids.clone_from(&self.wmo_liquids);
        for (index, (tri, &tag)) in self.tris.iter().zip(&self.tags).enumerate() {
            if tag.is_terrain() {
                continue;
            }
            let [a, b, c] = tri.map(|i| self.verts[i as usize]);
            let group = self.tri_groups.get(index).copied().unwrap_or(NO_WMO_GROUP);
            out.push_wmo_triangle(a, b, c, tag, group);
        }
        out
    }

    /// The number of triangles in this tile.
    #[must_use]
    pub fn triangle_count(&self) -> usize {
        self.tris.len()
    }

    /// Whether the tags and group-index arrays are consistent with the triangle list — an invariant
    /// every extractor output must satisfy before generation.
    #[must_use]
    pub fn tags_consistent(&self) -> bool {
        self.tags.len() == self.tris.len() && self.tri_groups.len() == self.tris.len()
    }
}

/// Failures assembling collision geometry from the client data.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GeomError {
    /// An MPQ archive or file could not be read.
    #[error("reading client data: {0}")]
    Io(String),
    /// A chunk parser rejected malformed data.
    #[error("parsing {kind}: {detail}")]
    Parse {
        /// The chunk/file kind being parsed (e.g. `"ADT"`, `"WMO"`, `"M2"`).
        kind: &'static str,
        /// What went wrong.
        detail: String,
    },
}

#[cfg(test)]
mod tests {
    use super::{ADT_SIZE, AreaGrid, CollisionTile, TriTag, tile_of};

    #[test]
    fn tile_of_matches_the_facade_keying() {
        // Origin (world 0,0) sits exactly on a tile seam and rounds to (32, 32).
        assert_eq!(tile_of(0.0, 0.0), (32, 32));
        // A point one ADT further along an axis lowers that index by exactly one (coordinates
        // decrease as the tile index rises).
        let base = tile_of(-100.0, -100.0);
        assert_eq!(tile_of(-100.0 - ADT_SIZE, -100.0).0, base.0 + 1);
        assert_eq!(tile_of(-100.0, -100.0 - ADT_SIZE).1, base.1 + 1);
    }

    #[test]
    fn tri_tag_indoor_and_class_bits_are_independent() {
        let wmo_indoor = TriTag::WMO.indoor();
        assert!(wmo_indoor.is_indoor());
        assert!(!wmo_indoor.is_m2());
        assert_eq!(TriTag::from_bits(wmo_indoor.bits()), wmo_indoor);

        assert!(TriTag::M2.is_m2());
        assert!(!TriTag::M2.is_indoor());
        assert!(!TriTag::TERRAIN.is_indoor());
    }

    #[test]
    fn area_grid_lookup_finds_the_containing_chunk() {
        // Tile (32,32) covers world x,y in (-ADT_SIZE, 0]; chunk (0,0) is its high-corner slice,
        // x,y in (-CHUNK_SIZE, 0].
        let tile = tile_of(-1.0, -1.0);
        assert_eq!(tile, (32, 32));
        let mut grid = AreaGrid::empty(tile);
        grid.set(0, 0, 1519);
        // A point in the high-corner chunk resolves to its area.
        assert_eq!(grid.lookup(-1.0, -1.0), Some(1519));
        // An in-tile point in an unset chunk reads as unknown.
        assert_eq!(grid.lookup(-500.0, -500.0), None);
        // A point outside the tile is None.
        assert_eq!(grid.lookup(100.0, 100.0), None);
    }

    #[test]
    fn empty_tile_is_tag_consistent() {
        let tile = CollisionTile::empty((32, 32));
        assert!(tile.tags_consistent());
        assert_eq!(tile.triangle_count(), 0);
    }

    #[test]
    fn query_geometry_keeps_only_wmo_and_m2() {
        use glam::Vec3;
        let v = |x: f32| Vec3::new(x, 0.0, 0.0);
        let mut tile = CollisionTile::empty((32, 32));
        tile.push_triangle(v(0.0), v(1.0), v(2.0), TriTag::TERRAIN);
        tile.push_triangle(v(3.0), v(4.0), v(5.0), TriTag::WMO);
        tile.push_triangle(v(6.0), v(7.0), v(8.0), TriTag::M2);
        tile.push_triangle(v(9.0), v(10.0), v(11.0), TriTag::WMO.indoor());
        tile.push_triangle(v(12.0), v(13.0), v(14.0), TriTag::TERRAIN);

        let q = tile.query_geometry();
        // Terrain dropped; WMO (incl. indoor) and M2 kept, in order.
        assert_eq!(q.tris.len(), 3);
        assert!(q.tags_consistent());
        assert!(q.tags.iter().all(|t| !t.is_terrain()));
        assert!(q.tags.iter().any(|t| t.is_indoor()));
        // Per-triangle verts: kept triangles carry exactly their own three vertices.
        assert_eq!(q.verts.len(), 9);
        // The first kept triangle is the original WMO one (its first vertex was x=3.0). Vertices are
        // copied verbatim, so compare bit-exact (avoids a lossy float compare).
        let first = q
            .tris
            .first()
            .and_then(|t| q.verts.get(t[0] as usize))
            .expect("first vertex");
        assert_eq!(first.x.to_bits(), 3.0f32.to_bits());
    }
}
