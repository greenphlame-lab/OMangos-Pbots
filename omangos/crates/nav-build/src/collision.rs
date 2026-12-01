//! The `.navbvh` on-disk format: a tile's collision geometry (vertices, triangles, per-triangle
//! tags, the WMO group table, the per-triangle group index and the groups' liquid volumes) **plus
//! its pre-built parry3d BVH**, serialized flat. Little-endian throughout.
//!
//! The group table is what makes `getAreaInfo` answerable: the reference keeps `rootId`/`groupId`/
//! `mogpFlags` on the `WorldModel`/`GroupModel` a hit triangle belongs to, and `adtId` on the
//! `ModelSpawn` that placed it. Our tile is one flat world-space triangle soup, so that association
//! has to be stored explicitly — one [`nav_geom::WmoGroupArea`] per (placement, group) pair, plus a
//! `u32` index per triangle. Terrain and M2 triangles store [`nav_geom::NO_WMO_GROUP`].
//!
//! The liquid table hangs off the same association: the reference keeps a `WmoLiquid` on the
//! `GroupModel` and `VMapManager2::GetLiquidLevel` reads it off whichever group `GetLocationInfo`
//! found below the point. Each [`nav_geom::WmoLiquidVolume`] therefore names its group-table index,
//! and carries the placement's world→model matrix because the heightfield is indexed in *model*
//! space. Almost every tile has none; only WMOs with an `MLIQ` chunk contribute.
//!
//! We persist the built BVH tree, not just the geometry, because the tree build is the dominant cost
//! of loading a tile: `Bvh::from_leaves(Ploc)` over a dense ADT (~340 k triangles) measures ~220 ms,
//! versus ~2 ms to decode the geometry and ~12 ms to deserialize the tree. Rebuilding on every load
//! (and on every re-load after LRU eviction) pegged whole CPUs in production — this is the same
//! reason Detour serializes its BV-tree into `dtMeshTile` rather than rebuilding at runtime. The cost
//! is a larger `.navbvh` file — the tree adds ~1.4× the geometry, so a dense tile grows ~2.4× overall.
//!
//! The BVH is an **rkyv archive** written at a 64-aligned offset after the tags (parry's `BvhNodeWide`
//! is `repr(align(64))`) — a bulk deserialize at load, replacing the old per-node postcard walk. It is
//! optional: an empty tile writes none, and a trailer that fails to deserialize is treated as absent,
//! so the runtime rebuilds the tree from the geometry (the slow path). Decode never errors on a bad
//! trailer. The 64-aligned offset also lets a future in-place mmap load read the archive with no
//! re-extract. A layout change bumps [`NAV_FORMAT_VERSION`], rejecting stale tiles wholesale.

use glam::{Mat4, Vec3};
use nav_geom::{CollisionTile, NO_WMO_GROUP, TriTag, WmoGroupArea, WmoLiquidGrid, WmoLiquidVolume};
use parry3d::bounding_volume::Aabb;
use parry3d::math::Vector;
use parry3d::partitioning::{Bvh, BvhBuildStrategy};

use crate::{BuildError, NAV_FORMAT_MAGIC, NAV_FORMAT_VERSION, nav_format_readable};

/// Discriminates a collision (`.navbvh`) payload from other artifacts sharing the magic/version.
const KIND_COLLISION: u8 = 1;
/// Header length: magic(4) + version(2) + kind(1) + pad(1) + vertex count(4) + triangle count(4)
/// + WMO group count(4) + WMO liquid-volume count(4).
const HEADER_LEN: usize = 24;
/// Bytes per serialized [`WmoGroupArea`]: root id, name set id, group id, MOGP flags.
const GROUP_STRIDE: usize = 16;
/// Fixed part of a serialized [`WmoLiquidVolume`]: group index, liquid type, tiles x/y (4×4), the
/// model-space corner (3×4), and the world→model matrix (16×4). The two variable arrays follow.
const LIQUID_HEADER_STRIDE: usize = 16 + 12 + 64;
/// The rkyv BVH trailer is written at a file offset aligned to this. parry's `BvhNodeWide` is
/// `repr(align(64))`, so the archive needs 64-byte alignment; a page-aligned mmap maps a 64-aligned
/// file offset 64-aligned, letting a future in-place load read the tree with no re-extract.
const BVH_TRAILER_ALIGN: usize = 64;

/// A tile's decoded collision geometry, ready to build a BVH from.
#[derive(Debug, Clone, Default)]
pub struct CollisionData {
    /// World-space vertices as raw `[x, y, z]` (server frame).
    pub verts: Vec<[f32; 3]>,
    /// Triangles as indices into [`verts`](Self::verts).
    pub tris: Vec<[u32; 3]>,
    /// Per-triangle tag bytes ([`TriTag::bits`]); `tris.len()` long.
    pub tags: Vec<u8>,
    /// Every placed WMO group this tile carries triangles of, indexed by
    /// [`tri_groups`](Self::tri_groups).
    pub groups: Vec<WmoGroupArea>,
    /// Per-triangle index into [`groups`](Self::groups), or [`NO_WMO_GROUP`]; `tris.len()` long.
    pub tri_groups: Vec<u32>,
    /// The `MLIQ` liquid volumes of this tile's placed WMO groups, each naming its
    /// [`groups`](Self::groups) index. Empty for the vast majority of tiles.
    pub liquids: Vec<WmoLiquidVolume>,
}

impl CollisionData {
    /// The WMO group a triangle belongs to, or `None` for terrain / an M2 doodad (neither of which
    /// the reference's `getAreaInfo` probe can hit).
    #[must_use]
    pub fn group_of(&self, triangle: usize) -> Option<WmoGroupArea> {
        let index = *self.tri_groups.get(triangle)?;
        self.groups.get(index as usize).copied()
    }

    /// The liquid volume of the WMO group a triangle belongs to, or `None` when that group carries
    /// none — the reference's null `GroupModel::iLiquid`.
    #[must_use]
    pub fn liquid_of(&self, triangle: usize) -> Option<&WmoLiquidVolume> {
        let group = *self.tri_groups.get(triangle)?;
        self.liquids.iter().find(|volume| volume.group == group)
    }
}

/// Serializes a tile's collision geometry **and its pre-built BVH** to the `.navbvh` byte format.
///
/// The BVH build (~220 ms for a dense ADT) runs here, offline in the extractor, so the runtime only
/// deserializes it (~12 ms). An empty tile writes no BVH trailer.
#[must_use]
pub fn encode_collision(tile: &CollisionTile) -> Vec<u8> {
    let mut out = Vec::with_capacity(
        HEADER_LEN
            + tile.verts.len() * 12
            + tile.tris.len() * 17
            + tile.wmo_groups.len() * GROUP_STRIDE,
    );
    out.extend_from_slice(&NAV_FORMAT_MAGIC);
    out.extend_from_slice(&NAV_FORMAT_VERSION.to_le_bytes());
    out.push(KIND_COLLISION);
    out.push(0); // pad
    out.extend_from_slice(&u32_of(tile.verts.len()).to_le_bytes());
    out.extend_from_slice(&u32_of(tile.tris.len()).to_le_bytes());
    out.extend_from_slice(&u32_of(tile.wmo_groups.len()).to_le_bytes());
    out.extend_from_slice(&u32_of(tile.wmo_liquids.len()).to_le_bytes());
    for v in &tile.verts {
        out.extend_from_slice(&v.x.to_le_bytes());
        out.extend_from_slice(&v.y.to_le_bytes());
        out.extend_from_slice(&v.z.to_le_bytes());
    }
    for t in &tile.tris {
        out.extend_from_slice(&t[0].to_le_bytes());
        out.extend_from_slice(&t[1].to_le_bytes());
        out.extend_from_slice(&t[2].to_le_bytes());
    }
    for tag in &tile.tags {
        out.push(tag.bits());
    }
    for group in &tile.wmo_groups {
        out.extend_from_slice(&group.root_wmo_id.to_le_bytes());
        out.extend_from_slice(&group.name_set_id.to_le_bytes());
        out.extend_from_slice(&group.group_wmo_id.to_le_bytes());
        out.extend_from_slice(&group.mogp_flags.to_le_bytes());
    }
    // One index per triangle even when the tile has no groups at all: a fixed stride keeps the
    // decoder's offset arithmetic independent of the geometry's composition.
    for index in tile
        .tri_groups
        .iter()
        .copied()
        .chain(std::iter::repeat(NO_WMO_GROUP))
        .take(tile.tris.len())
    {
        out.extend_from_slice(&index.to_le_bytes());
    }
    // The liquid volumes, each a fixed header (group, type, extent, corner, world→model matrix)
    // followed by its two variable-length arrays. Self-describing, so the decoder walks them without
    // needing a side table of offsets.
    for volume in &tile.wmo_liquids {
        out.extend_from_slice(&volume.group.to_le_bytes());
        out.extend_from_slice(&volume.grid.liquid_type.to_le_bytes());
        out.extend_from_slice(&volume.grid.tiles_x.to_le_bytes());
        out.extend_from_slice(&volume.grid.tiles_y.to_le_bytes());
        for c in volume.grid.corner.to_array() {
            out.extend_from_slice(&c.to_le_bytes());
        }
        for m in volume.world_to_model.to_cols_array() {
            out.extend_from_slice(&m.to_le_bytes());
        }
        for h in &volume.grid.heights {
            out.extend_from_slice(&h.to_le_bytes());
        }
        out.extend_from_slice(&volume.grid.flags);
    }
    // Trailer: the pre-built BVH over these triangles, as an rkyv archive at a 64-aligned offset (see
    // BVH_TRAILER_ALIGN). Skipped for an empty tile (nothing to cast against), so degenerate tiles
    // stay geometry-only. An rkyv encode failure is logged and the trailer dropped — the runtime then
    // rebuilds the tree from the geometry (the slow path), exactly as for a geometry-only tile.
    if !tile.tris.is_empty() {
        let verts: Vec<Vector> = tile
            .verts
            .iter()
            .map(|v| Vector::new(v.x, v.y, v.z))
            .collect();
        let bvh = build_bvh(&verts, &tile.tris);
        match rkyv::to_bytes::<rkyv::rancor::Error>(&bvh) {
            Ok(blob) => {
                out.resize(out.len().next_multiple_of(BVH_TRAILER_ALIGN), 0);
                out.extend_from_slice(&blob);
            }
            Err(err) => tracing::warn!(%err, "BVH rkyv encode failed; tile written geometry-only"),
        }
    }
    out
}

/// Builds the parry3d line-of-sight BVH over `tris` (indices into `verts`). The **canonical** builder:
/// both the extractor ([`encode_collision`]) and the runtime rebuild fallback go through here, so the
/// leaf ids the tree reports are always the triangle indices callers index their tags/verts by.
///
/// `Ploc` is parry's best-quality strategy for ray casting against static geometry (parry docs).
#[must_use]
pub fn build_bvh(verts: &[Vector], tris: &[[u32; 3]]) -> Bvh {
    let aabbs: Vec<Aabb> = tris.iter().map(|&tri| tri_aabb(verts, tri)).collect();
    Bvh::from_leaves(BvhBuildStrategy::Ploc, &aabbs)
}

#[expect(
    clippy::indexing_slicing,
    reason = "triangle indices were range-checked against verts before this is reached"
)]
fn tri_aabb(verts: &[Vector], tri: [u32; 3]) -> Aabb {
    let (a, b, c) = (
        verts[tri[0] as usize],
        verts[tri[1] as usize],
        verts[tri[2] as usize],
    );
    Aabb::new(a.min(b).min(c), a.max(b).max(c))
}

/// Parses a `.navbvh` payload back into collision geometry, ignoring any BVH trailer.
///
/// # Errors
/// Returns [`BuildError::Generate`] if the magic/version/kind mismatch or the buffer is truncated.
pub fn decode_collision(bytes: &[u8]) -> Result<CollisionData, BuildError> {
    decode_geometry(bytes).map(|(data, _)| data)
}

/// Parses a `.navbvh` payload into its geometry **and its pre-built BVH**, when the file carries one.
///
/// Returns `None` for the BVH when the file predates the serialized-tree format (geometry only) or
/// its trailer cannot be deserialized (e.g. a parry layout change); the caller then rebuilds the
/// tree from the geometry via [`build_bvh`]. Decoding never fails on a bad trailer.
///
/// # Errors
/// Returns [`BuildError::Generate`] if the geometry itself is malformed (see [`decode_collision`]).
pub fn decode_collision_bvh(bytes: &[u8]) -> Result<(CollisionData, Option<Bvh>), BuildError> {
    let (data, off) = decode_geometry(bytes)?;
    // The rkyv BVH archive begins at the next 64-aligned offset after the geometry. Copy it into an
    // `AlignedVec` (a file read into a `Vec` has no alignment guarantee) and bulk-deserialize — vastly
    // cheaper than the old per-node postcard walk, and than rebuilding the tree (~220 ms).
    let trailer_off = off.next_multiple_of(BVH_TRAILER_ALIGN);
    let bvh = match bytes.get(trailer_off..) {
        Some(trailer) if !trailer.is_empty() => {
            let mut buf = rkyv::util::AlignedVec::<BVH_TRAILER_ALIGN>::new();
            buf.extend_from_slice(trailer);
            match rkyv::from_bytes::<Bvh, rkyv::rancor::Error>(&buf) {
                Ok(bvh) => Some(bvh),
                Err(err) => {
                    tracing::warn!(%err, "ignoring unreadable .navbvh BVH trailer; rebuilding tree");
                    None
                }
            }
        }
        _ => None,
    };
    Ok((data, bvh))
}

/// Parses the geometry section, returning it and the byte offset just past the tags (where the
/// optional BVH trailer begins).
#[expect(
    clippy::indexing_slicing,
    reason = "`header` is the length-checked first HEADER_LEN bytes; all indices below are < 16"
)]
fn decode_geometry(bytes: &[u8]) -> Result<(CollisionData, usize), BuildError> {
    let header = bytes
        .get(..HEADER_LEN)
        .ok_or_else(|| bad("truncated header"))?;
    if header.get(..4) != Some(NAV_FORMAT_MAGIC.as_slice()) {
        return Err(bad("bad magic"));
    }
    let version = u16::from_le_bytes([header[4], header[5]]);
    if !nav_format_readable(version) {
        return Err(bad("version mismatch"));
    }
    if header[6] != KIND_COLLISION {
        return Err(bad("not a collision artifact"));
    }
    let vert_count = u32::from_le_bytes([header[8], header[9], header[10], header[11]]) as usize;
    let tri_count = u32::from_le_bytes([header[12], header[13], header[14], header[15]]) as usize;
    let group_count = u32::from_le_bytes([header[16], header[17], header[18], header[19]]) as usize;
    let liquid_count =
        u32::from_le_bytes([header[20], header[21], header[22], header[23]]) as usize;

    let mut off = HEADER_LEN;
    let verts = read_vec(bytes, &mut off, vert_count, 12, |c| {
        [read_f32(c, 0), read_f32(c, 4), read_f32(c, 8)]
    })?;
    let tris = read_vec(bytes, &mut off, tri_count, 12, |c| {
        [read_u32(c, 0), read_u32(c, 4), read_u32(c, 8)]
    })?;
    let tags = bytes
        .get(off..off + tri_count)
        .ok_or_else(|| bad("truncated tags"))?
        .to_vec();
    off += tri_count;
    let groups = read_vec(bytes, &mut off, group_count, GROUP_STRIDE, |c| {
        WmoGroupArea {
            root_wmo_id: read_u32(c, 0),
            name_set_id: read_u32(c, 4),
            group_wmo_id: read_i32(c, 8),
            mogp_flags: read_u32(c, 12),
        }
    })?;
    let tri_groups = read_vec(bytes, &mut off, tri_count, 4, |c| read_u32(c, 0))?;
    let mut liquids = Vec::with_capacity(liquid_count.min(1024));
    for _ in 0..liquid_count {
        liquids.push(read_liquid(bytes, &mut off)?);
    }

    // Every triangle index must be in range so the loader can trust the geometry.
    let vc = u32_of(verts.len());
    if tris.iter().any(|t| t.iter().any(|&i| i >= vc)) {
        return Err(bad("triangle index out of range"));
    }
    // Likewise every group index: `group_of` indexes `groups` by it, and an out-of-range entry
    // would silently answer "no group" rather than the group the extractor recorded.
    let gc = u32_of(groups.len());
    if tri_groups.iter().any(|&g| g != NO_WMO_GROUP && g >= gc) {
        return Err(bad("triangle WMO group index out of range"));
    }
    // Likewise every liquid volume's owning group: an out-of-range one would attach lava to no
    // group at all, silently losing it.
    if liquids.iter().any(|volume| volume.group >= gc) {
        return Err(bad("liquid volume WMO group index out of range"));
    }
    Ok((
        CollisionData {
            verts,
            tris,
            tags,
            groups,
            tri_groups,
            liquids,
        },
        off,
    ))
}

/// Reads one serialized [`WmoLiquidVolume`], advancing `off` past it.
fn read_liquid(bytes: &[u8], off: &mut usize) -> Result<WmoLiquidVolume, BuildError> {
    let header = bytes
        .get(
            *off..off
                .checked_add(LIQUID_HEADER_STRIDE)
                .ok_or_else(|| bad("liquid grid extent overflows"))?,
        )
        .ok_or_else(|| bad("truncated liquid header"))?;
    let group = read_u32(header, 0);
    let liquid_type = read_u32(header, 4);
    let tiles_x = read_u32(header, 8);
    let tiles_y = read_u32(header, 12);
    let corner = Vec3::new(
        read_f32(header, 16),
        read_f32(header, 20),
        read_f32(header, 24),
    );
    let mut cols = [0.0_f32; 16];
    for (index, slot) in cols.iter_mut().enumerate() {
        *slot = read_f32(header, 28 + index * 4);
    }
    *off += LIQUID_HEADER_STRIDE;

    // A grid whose extent overflows, or whose arrays are short, would be indexed unchecked by
    // `WmoLiquidGrid::height_at`; reject the file rather than carry it.
    let tiles = (tiles_x as usize)
        .checked_mul(tiles_y as usize)
        .ok_or_else(|| bad("liquid grid extent overflows"))?;
    let verts = (tiles_x as usize + 1)
        .checked_mul(tiles_y as usize + 1)
        .ok_or_else(|| bad("liquid grid extent overflows"))?;
    if tiles == 0 {
        return Err(bad("degenerate liquid grid"));
    }
    let heights = read_vec(bytes, off, verts, 4, |c| read_f32(c, 0))?;
    let end = off
        .checked_add(tiles)
        .ok_or_else(|| bad("liquid grid extent overflows"))?;
    let flags = bytes
        .get(*off..end)
        .ok_or_else(|| bad("truncated liquid tile flags"))?
        .to_vec();
    *off = end;

    Ok(WmoLiquidVolume {
        group,
        grid: WmoLiquidGrid {
            tiles_x,
            tiles_y,
            corner,
            liquid_type,
            heights,
            flags,
        },
        world_to_model: Mat4::from_cols_array(&cols),
    })
}

fn read_vec<T>(
    bytes: &[u8],
    off: &mut usize,
    count: usize,
    stride: usize,
    parse: impl Fn(&[u8]) -> T,
) -> Result<Vec<T>, BuildError> {
    let end = off
        .checked_add(count.checked_mul(stride).ok_or_else(|| bad("overflow"))?)
        .ok_or_else(|| bad("overflow"))?;
    let slice = bytes.get(*off..end).ok_or_else(|| bad("truncated body"))?;
    *off = end;
    Ok(slice.chunks_exact(stride).map(parse).collect())
}

#[expect(
    clippy::indexing_slicing,
    reason = "callers pass offsets within a checked chunk"
)]
fn read_f32(c: &[u8], at: usize) -> f32 {
    f32::from_le_bytes([c[at], c[at + 1], c[at + 2], c[at + 3]])
}

#[expect(
    clippy::indexing_slicing,
    reason = "callers pass offsets within a checked chunk"
)]
fn read_u32(c: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([c[at], c[at + 1], c[at + 2], c[at + 3]])
}

#[expect(
    clippy::indexing_slicing,
    reason = "callers pass offsets within a checked chunk"
)]
fn read_i32(c: &[u8], at: usize) -> i32 {
    i32::from_le_bytes([c[at], c[at + 1], c[at + 2], c[at + 3]])
}

fn u32_of(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn bad(detail: &str) -> BuildError {
    BuildError::Generate(format!("decoding .navbvh: {detail}"))
}

/// Number of triangles tagged M2 in the data (informational; M2 tris never block line of sight).
#[must_use]
pub fn m2_triangle_count(data: &CollisionData) -> usize {
    data.tags
        .iter()
        .filter(|&&b| TriTag::from_bits(b).is_m2())
        .count()
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::indexing_slicing,
        clippy::float_cmp,
        reason = "test asserts over known-shape decoded data with exact (copied, non-arithmetic) values"
    )]
    use nav_geom::{CollisionTile, TriTag};

    use super::{decode_collision, encode_collision};

    #[test]
    fn round_trips_a_small_tile() {
        let mut tile = CollisionTile::empty((32, 32));
        tile.push_triangle(
            glam_vec(0.0, 0.0, 0.0),
            glam_vec(1.0, 0.0, 0.5),
            glam_vec(0.0, 1.0, 0.25),
            TriTag::TERRAIN,
        );
        tile.push_triangle(
            glam_vec(2.0, 2.0, 1.0),
            glam_vec(3.0, 2.0, 1.0),
            glam_vec(2.0, 3.0, 1.0),
            TriTag::M2,
        );
        let bytes = encode_collision(&tile);
        let data = decode_collision(&bytes).expect("decode");
        assert_eq!(data.verts.len(), 6);
        assert_eq!(data.tris.len(), 2);
        assert_eq!(data.tags.len(), 2);
        assert_eq!(super::m2_triangle_count(&data), 1);
        assert_eq!(data.verts[1], [1.0, 0.0, 0.5]);
    }

    #[test]
    fn rejects_corrupt_input() {
        assert!(decode_collision(b"nope").is_err());
        let mut bytes = encode_collision(&CollisionTile::empty((0, 0)));
        bytes[4] = 0xFF; // corrupt the version
        assert!(decode_collision(&bytes).is_err());
    }

    #[test]
    fn embeds_a_prebuilt_bvh_with_one_leaf_per_triangle() {
        let mut tile = CollisionTile::empty((32, 32));
        for x in [0.0_f32, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0] {
            tile.push_triangle(
                glam_vec(x, 0.0, 0.0),
                glam_vec(x + 1.0, 0.0, 0.5),
                glam_vec(x, 1.0, 0.25),
                TriTag::WMO,
            );
        }
        let bytes = super::encode_collision(&tile);
        let (data, bvh) = super::decode_collision_bvh(&bytes).expect("decode");
        assert_eq!(data.tris.len(), 8);
        let bvh = bvh.expect("a non-empty tile carries a prebuilt BVH");
        assert_eq!(bvh.leaf_count() as usize, data.tris.len());
    }

    #[test]
    fn empty_tile_has_no_bvh_trailer() {
        let bytes = super::encode_collision(&CollisionTile::empty((0, 0)));
        let (data, bvh) = super::decode_collision_bvh(&bytes).expect("decode");
        assert!(data.tris.is_empty());
        assert!(bvh.is_none());
    }

    #[test]
    fn geometry_only_file_decodes_with_no_bvh() {
        // Reconstruct the layout without the optional BVH trailer.
        let mut tile = CollisionTile::empty((32, 32));
        tile.push_triangle(
            glam_vec(0.0, 0.0, 0.0),
            glam_vec(1.0, 0.0, 0.5),
            glam_vec(0.0, 1.0, 0.25),
            TriTag::WMO,
        );
        let full = super::encode_collision(&tile);
        let geom_len = super::HEADER_LEN
            + tile.verts.len() * 12
            + tile.tris.len() * 12
            + tile.tris.len()
            + tile.wmo_groups.len() * super::GROUP_STRIDE
            + tile.tris.len() * 4;
        let trimmed = &full[..geom_len];
        let (data, bvh) = super::decode_collision_bvh(trimmed).expect("decode without a trailer");
        assert_eq!(data.tris.len(), 1);
        assert!(
            bvh.is_none(),
            "a trailer-less file carries no tree; the runtime rebuilds"
        );
    }

    /// The WMO group table and per-triangle indices survive a round trip, and a doodad triangle
    /// keeps `NO_WMO_GROUP` — the reference's "M2 files don't contain area info" early return.
    #[test]
    fn round_trips_the_wmo_group_table() {
        use nav_geom::{NO_WMO_GROUP, WmoGroupArea};
        let mut tile = CollisionTile::empty((32, 32));
        let group = tile.add_wmo_group(WmoGroupArea {
            root_wmo_id: 208,
            name_set_id: 0,
            group_wmo_id: 3550,
            mogp_flags: 0x2000,
        });
        // A root-level (`-1`) row, to pin that the group id round-trips as a *signed* value.
        let root_row = tile.add_wmo_group(WmoGroupArea {
            root_wmo_id: 208,
            name_set_id: 0,
            group_wmo_id: -1,
            mogp_flags: 0x8000,
        });
        let v = |x: f32| glam_vec(x, 0.0, 0.0);
        tile.push_wmo_triangle(v(0.0), v(1.0), v(2.0), TriTag::WMO.indoor(), group);
        tile.push_wmo_triangle(v(3.0), v(4.0), v(5.0), TriTag::WMO, root_row);
        tile.push_triangle(v(6.0), v(7.0), v(8.0), TriTag::M2);

        let data = decode_collision(&encode_collision(&tile)).expect("decode");
        assert_eq!(data.groups.len(), 2);
        assert_eq!(data.group_of(0).expect("group 0").group_wmo_id, 3550);
        assert_eq!(data.group_of(1).expect("group 1").group_wmo_id, -1);
        assert_eq!(data.group_of(2), None, "an M2 triangle has no WMO group");
        assert_eq!(data.tri_groups[2], NO_WMO_GROUP);
    }

    /// A group index past the end of the table is rejected at decode rather than silently read as
    /// "no group" — the same contract the vertex-index check has.
    #[test]
    fn rejects_an_out_of_range_group_index() {
        use nav_geom::WmoGroupArea;
        let mut tile = CollisionTile::empty((32, 32));
        let group = tile.add_wmo_group(WmoGroupArea {
            root_wmo_id: 1,
            name_set_id: 0,
            group_wmo_id: 2,
            mogp_flags: 0,
        });
        let v = |x: f32| glam_vec(x, 0.0, 0.0);
        tile.push_wmo_triangle(v(0.0), v(1.0), v(2.0), TriTag::WMO, group);
        let mut bytes = encode_collision(&tile);
        // The single triangle's group index sits right after the one-entry group table.
        let at = super::HEADER_LEN + 3 * 12 + 12 + 1 + super::GROUP_STRIDE;
        bytes[at..at + 4].copy_from_slice(&7u32.to_le_bytes());
        assert!(decode_collision(&bytes).is_err());
    }

    /// A WMO group's `MLIQ` volume survives the round trip whole — extent, corner, `LiquidType.dbc`
    /// entry, every height, every tile flag, and the placement's world→model matrix — and stays
    /// attached to the group it belongs to.
    ///
    /// This is the v5 → v6 payload. Without it a `.navbvh` carries a Molten Core group with no lava
    /// on it, and the runtime has nothing to answer `getLiquidStatus` with.
    #[test]
    fn round_trips_a_wmo_liquid_volume() {
        use glam::{Mat4, Vec3};
        use nav_geom::{WmoGroupArea, WmoLiquidGrid, WmoLiquidVolume};

        let mut tile = CollisionTile::empty((32, 32));
        let group = tile.add_wmo_group(WmoGroupArea {
            root_wmo_id: 1123,
            name_set_id: 0,
            group_wmo_id: 2718,
            mogp_flags: 0x2000,
        });
        let placement = Mat4::from_translation(Vec3::new(12.0, -34.0, 56.0));
        tile.wmo_liquids.push(WmoLiquidVolume {
            group,
            grid: WmoLiquidGrid {
                tiles_x: 2,
                tiles_y: 1,
                corner: Vec3::new(-1.5, 2.5, -3.5),
                liquid_type: 3, // magma
                heights: vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
                flags: vec![0x00, 0x0F],
            },
            world_to_model: placement.inverse(),
        });
        let v = |x: f32| glam_vec(x, 0.0, 0.0);
        tile.push_wmo_triangle(v(0.0), v(1.0), v(2.0), TriTag::WMO.indoor(), group);

        let data = decode_collision(&encode_collision(&tile)).expect("decode");
        assert_eq!(data.liquids.len(), 1);
        let decoded = data
            .liquid_of(0)
            .expect("the triangle's group carries liquid");
        assert_eq!(
            decoded, &tile.wmo_liquids[0],
            "the volume round-trips whole"
        );
        // And it is reachable from the triangle, which is how the runtime finds it.
        assert_eq!(decoded.grid.liquid_type, 3);
    }

    /// A liquid volume naming a group that does not exist is rejected at decode, not silently
    /// dropped — the same contract the vertex- and group-index checks have. A dropped volume is
    /// invisible lava.
    #[test]
    fn rejects_a_liquid_volume_with_an_out_of_range_group() {
        use glam::{Mat4, Vec3};
        use nav_geom::{WmoGroupArea, WmoLiquidGrid, WmoLiquidVolume};

        let mut tile = CollisionTile::empty((32, 32));
        let group = tile.add_wmo_group(WmoGroupArea {
            root_wmo_id: 1,
            name_set_id: 0,
            group_wmo_id: 2,
            mogp_flags: 0,
        });
        tile.wmo_liquids.push(WmoLiquidVolume {
            group: group + 7, // no such group
            grid: WmoLiquidGrid {
                tiles_x: 1,
                tiles_y: 1,
                corner: Vec3::ZERO,
                liquid_type: 1,
                heights: vec![0.0; 4],
                flags: vec![0x00],
            },
            world_to_model: Mat4::IDENTITY,
        });
        let v = |x: f32| glam_vec(x, 0.0, 0.0);
        tile.push_wmo_triangle(v(0.0), v(1.0), v(2.0), TriTag::WMO, group);
        assert!(decode_collision(&encode_collision(&tile)).is_err());
    }

    fn glam_vec(x: f32, y: f32, z: f32) -> glam::Vec3 {
        glam::Vec3::new(x, y, z)
    }
}
