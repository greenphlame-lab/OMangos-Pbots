//! WMO (building) collision geometry: decode a root + its group files into model-local triangles.
//!
//! We keep a triangle iff namigator would — `!((MOPY.flags & 0x04) && material_id != 0xFF)` — and
//! tag it WMO, plus an indoor marker when its group is an indoor group (MOGP flag `0x8000` marks an
//! OUTDOOR group, so its *absence* means indoor). The placement transform is applied later.
//!
//! upstream(dep): `parser/Wmo/Wmo.cpp` (MOPY keep rule + `FaceIndoor`),
//! `parser/Wmo/GroupFile/WmoGroupFile.cpp` (group flags).

use std::io::Cursor;

use glam::Vec3;
use wow_wmo::ParsedWmo;
use wow_wmo::group_parser::WmoGroup;

use crate::liquid::WmoLiquidGrid;
use crate::model::ModelGeometry;
use crate::{GeomError, NO_WMO_GROUP, TriTag, WmoGroupArea};

/// MOGP flag `0x8000`: the group is OUTDOOR. Its absence means the group is indoor.
const MOGP_OUTDOOR: u32 = 0x8000;
/// MOGP flag `0x80000`: the group's water is *ocean* rather than lake — the reference's `case 0`
/// liquid remap picks entry 2 over entry 1 on it.
const MOGP_OCEAN: u32 = 0x0008_0000;
/// `MOHD.flags` bit `0x4`: `MOGP.liquidType` is already a `LiquidType.dbc` entry rather than a
/// zero-based liquid index that needs `+ 1`.
const MOHD_LIQUID_IS_DBC_ENTRY: u32 = 0x4;
/// The `MOGP` chunk is a *container*: a fixed header followed by the group's sub-chunks. The
/// reference walks the group file by forcing `MOGP`'s advertised size to this so the walk steps over
/// the header and lands on `MOPY`/`MOVI`/`MOVT`/`MLIQ`.
///
/// upstream: `classic/contrib/vmap_extractor/vmapextract/wmo.cpp` `WMOGroup::open` (`size = 68`)
const MOGP_HEADER_LEN: usize = 68;
/// Byte offset of `MOGP.liquidType` within the `MOGP` header: past `groupName`, `descGroupName`,
/// `mogpFlags`, two bounding-box corners, `moprIdx`, `moprNItems`, `nBatchA/B`, `nBatchC`, `fogIdx`.
const MOGP_LIQUID_TYPE_OFF: usize = 52;
/// `MLIQ`'s fixed header: `xverts`, `yverts`, `xtiles`, `ytiles` (`u32`), the corner (3×`f32`), and
/// a `short` type — `0x1E` bytes, exactly the reference's `f.read(hlq, 0x1E)`.
const MLIQ_HEADER_LEN: usize = 0x1E;
/// One `WMOLiquidVert`: two `u16`s we do not need, then the `f32` height at offset 4.
const MLIQ_VERT_STRIDE: usize = 8;
/// Byte offset of the height within a `WMOLiquidVert`.
const MLIQ_VERT_HEIGHT_OFF: usize = 4;
/// MOPY flag `0x04`: a render/detail triangle (non-collision) unless it is a collision-only face.
const MOPY_DETAIL: u8 = 0x04;
/// A `material_id` of `0xFF` marks a non-rendered collision-only face (always kept).
const MOPY_COLLISION_ONLY: u8 = 0xFF;

/// A root WMO's header fields the tile assembly needs: how many group files to read, and the
/// `RootWMOID` every one of its groups keys `WMOAreaTable.dbc` by.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WmoRootInfo {
    /// `MOHD.nGroups` — how many `<base>_NNN.wmo` group files this root has.
    pub groups: u32,
    /// `MOHD.RootWMOID` — the reference's `WorldModel::RootWMOID`, `getAreaInfo`'s `rootId`.
    pub root_wmo_id: u32,
    /// `MOHD.flags`. Only bit [`MOHD_LIQUID_IS_DBC_ENTRY`] is read, by the liquid-type resolution.
    pub flags: u32,
}

/// Parses a root WMO's bytes and returns its group count and `RootWMOID`, or an error if it is not a
/// root file.
///
/// Some Blizzard root WMOs (e.g. Blackfathom Deeps) carry a non-UTF-8 byte in a name chunk that the
/// strict `wow_wmo` root parser rejects. Both fields we need live in `MOHD` as plain `u32`s, so on a
/// parse failure we read them directly rather than lose the whole map's nav.
///
/// upstream: `classic/contrib/vmap_extractor/vmapextract/wmo.cpp` `WMORoot::open` (`MOHD`)
pub(crate) fn root_info(root_bytes: &[u8]) -> Result<WmoRootInfo, GeomError> {
    match wow_wmo::parse_wmo(&mut Cursor::new(root_bytes)) {
        Ok(ParsedWmo::Root(root)) => Ok(WmoRootInfo {
            groups: root.n_groups,
            root_wmo_id: root.wmo_id,
            // `wow_wmo` narrows `MOHD.flags` to a `u16`; read the real `u32` straight from the
            // chunk so the liquid-type resolution sees exactly the field the reference does.
            flags: mohd_info(root_bytes).map_or_else(|| u32::from(root.flags), |mohd| mohd.flags),
        }),
        Ok(ParsedWmo::Group(_)) => Err(GeomError::Parse {
            kind: "WMO",
            detail: "expected a root WMO, got a group file".to_owned(),
        }),
        Err(err) => mohd_info(root_bytes).ok_or_else(|| wmo_err(err)),
    }
}

/// Reads `MOHD.nGroups` and `MOHD.RootWMOID` straight from a root WMO's bytes, bypassing the strict
/// string parsing. `WoW` stores chunk tags reversed on disk (`MOHD` as `DHOM`).
fn mohd_info(bytes: &[u8]) -> Option<WmoRootInfo> {
    let want = *b"DHOM";
    let mut pos = 0usize;
    while pos + 8 <= bytes.len() {
        let tag: [u8; 4] = bytes.get(pos..pos + 4)?.try_into().ok()?;
        let size = read_u32_le(bytes, pos + 4)? as usize;
        let data_start = pos + 8;
        let data_end = data_start.checked_add(size)?;
        if tag == want {
            // MOHD layout: nTextures, nGroups, nPortals, nLights, nDoodadNames, nDoodadDefs,
            // nDoodadSets, ambientColor, RootWMOID — all `u32`, so nGroups is at data offset 4 and
            // RootWMOID at 32; the two bounding-box corners follow, putting `flags` at 60.
            return Some(WmoRootInfo {
                groups: read_u32_le(bytes, data_start + 4)?,
                root_wmo_id: read_u32_le(bytes, data_start + 32)?,
                flags: read_u32_le(bytes, data_start + 60)?,
            });
        }
        pos = data_end;
    }
    None
}

/// A little-endian `u32` at `off`, or `None` if it would read past the end.
fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    let b: [u8; 4] = bytes.get(off..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(b))
}

/// A little-endian `f32` at `off`, or `None` if it would read past the end.
fn read_f32_le(bytes: &[u8], off: usize) -> Option<f32> {
    read_u32_le(bytes, off).map(f32::from_bits)
}

/// Decodes one WMO group's collision triangles into `geom` (model-local space), recording the
/// group's `WMOAreaTable` key against `root_wmo_id` and its `MLIQ` liquid volume, if any.
///
/// `root_flags` is the owning root's `MOHD.flags` and `group_path` its group-file path; both feed the
/// reference's liquid-type resolution, which is not derivable from the `MLIQ` chunk alone.
pub(crate) fn add_group(
    geom: &mut ModelGeometry,
    group_bytes: Vec<u8>,
    root_wmo_id: u32,
    root_flags: u32,
    group_path: &str,
) -> Result<(), GeomError> {
    let liquid = group_liquid(&group_bytes, root_flags, group_path);
    let group = match wow_wmo::parse_wmo(&mut Cursor::new(group_bytes)).map_err(wmo_err)? {
        ParsedWmo::Group(group) => group,
        ParsedWmo::Root(_) => {
            return Err(GeomError::Parse {
                kind: "WMO",
                detail: "expected a group WMO, got a root file".to_owned(),
            });
        }
    };
    append_group(geom, &group, root_wmo_id, liquid);
    Ok(())
}

/// The `MLIQ` liquid volume of one group file, in model space, or `None` when the group has none (or
/// carries a malformed chunk).
///
/// `wow_wmo`'s own `MliqHeader` describes a *later* client's layout (it has no `xverts`/`yverts` and
/// no corner Z), and its group parser never reads the vertex or tile-flag arrays at all, so the
/// chunk is walked here directly — the same approach [`mohd_info`] already takes for `MOHD`.
///
/// upstream: `classic/contrib/vmap_extractor/vmapextract/wmo.cpp` `WMOGroup::open` (`MLIQ`) +
/// `WMOGroup::ConvertToVMAPGroupWmo` (the liquid-type resolution)
fn group_liquid(bytes: &[u8], root_flags: u32, group_path: &str) -> Option<WmoLiquidGrid> {
    let chunks = group_chunks(bytes);
    let raw = chunks.mliq?;

    let x_verts = read_u32_le(raw, 0)? as usize;
    let y_verts = read_u32_le(raw, 4)? as usize;
    let tiles_x = read_u32_le(raw, 8)?;
    let tiles_y = read_u32_le(raw, 12)?;
    let corner = Vec3::new(
        read_f32_le(raw, 16)?,
        read_f32_le(raw, 20)?,
        read_f32_le(raw, 24)?,
    );

    // The reference stores `(iTilesX + 1) * (iTilesY + 1)` heights and reads `xverts * yverts` of
    // them; a chunk where those disagree would leave `GetLiquidHeight` indexing past the array.
    let tiles = (tiles_x as usize).checked_mul(tiles_y as usize)?;
    let verts = x_verts.checked_mul(y_verts)?;
    if tiles == 0 || x_verts != tiles_x as usize + 1 || y_verts != tiles_y as usize + 1 {
        return None;
    }

    let heights_at = MLIQ_HEADER_LEN;
    let flags_at = heights_at.checked_add(verts.checked_mul(MLIQ_VERT_STRIDE)?)?;
    let end = flags_at.checked_add(tiles)?;
    if end > raw.len() {
        return None;
    }
    let heights = (0..verts)
        .map(|i| {
            read_f32_le(
                raw,
                heights_at + i * MLIQ_VERT_STRIDE + MLIQ_VERT_HEIGHT_OFF,
            )
        })
        .collect::<Option<Vec<f32>>>()?;
    let flags = raw.get(flags_at..end)?.to_vec();

    let liquid_type = liquid_entry(
        root_flags,
        chunks.mogp_flags,
        chunks.liquid_type,
        &flags,
        group_path,
    );
    Some(WmoLiquidGrid {
        tiles_x,
        tiles_y,
        corner,
        liquid_type,
        heights,
        flags,
    })
}

/// The two `MOGP` header fields and the `MLIQ` payload a group's liquid needs.
#[derive(Debug, Default)]
struct GroupChunks<'a> {
    /// `MOGP.mogpFlags`.
    mogp_flags: u32,
    /// `MOGP.liquidType` — the raw client field, *before* the reference's remap.
    liquid_type: u32,
    /// The `MLIQ` chunk's payload, when the group has one.
    mliq: Option<&'a [u8]>,
}

/// Walks a group file's chunks (`WoW` stores tags reversed on disk, so `MOGP` appears as `PGOM`),
/// stopping at the first malformed length rather than erroring — a partially-readable group still
/// yields its geometry through `wow_wmo`.
fn group_chunks(bytes: &[u8]) -> GroupChunks<'_> {
    let mut out = GroupChunks::default();
    let mut pos = 0usize;
    while pos + 8 <= bytes.len() {
        let Some(tag) = bytes
            .get(pos..pos + 4)
            .and_then(|t| <[u8; 4]>::try_from(t).ok())
        else {
            break;
        };
        let Some(size) = read_u32_le(bytes, pos + 4).map(|s| s as usize) else {
            break;
        };
        let is_mogp = tag == *b"PGOM";
        // MOGP's advertised size covers the whole group; force it to the header so the walk descends
        // into the sub-chunks, exactly as the reference does.
        let size = if is_mogp { MOGP_HEADER_LEN } else { size };
        let data_start = pos + 8;
        let Some(data_end) = data_start
            .checked_add(size)
            .filter(|&end| end <= bytes.len())
        else {
            break;
        };
        if is_mogp {
            out.mogp_flags = read_u32_le(bytes, data_start + 8).unwrap_or(0);
            out.liquid_type = read_u32_le(bytes, data_start + MOGP_LIQUID_TYPE_OFF).unwrap_or(0);
        } else if tag == *b"QILM" {
            out.mliq = bytes.get(data_start..data_end);
        }
        pos = data_end;
    }
    out
}

/// The `LiquidType.dbc` entry a group's liquid actually is, from the raw `MOGP.liquidType`.
///
/// Ported statement-for-statement from the reference (which credits wowdev.wiki): a root flagged
/// `0x4` already stores a DBC entry; otherwise the field is a zero-based index needing `+ 1`, with
/// `15` meaning "none". An unresolved entry is then recovered from the first tile flag whose low
/// nibble is not `15`. Finally an entry below 21 is normalised by its low two bits — water (ocean
/// when the group is flagged `0x80000`), ocean, magma, slime — with `Stratholme_raid`'s slime
/// promoted to Naxxramas' entry 21.
///
/// upstream: `classic/contrib/vmap_extractor/vmapextract/wmo.cpp`
/// `WMOGroup::ConvertToVMAPGroupWmo` (the `//------LIQU------` block)
fn liquid_entry(
    root_flags: u32,
    mogp_flags: u32,
    raw_type: u32,
    tile_flags: &[u8],
    group_path: &str,
) -> u32 {
    let mut entry = if root_flags & MOHD_LIQUID_IS_DBC_ENTRY != 0 {
        raw_type
    } else if raw_type == 15 {
        0
    } else {
        // `wrapping_add` is the C `+ 1` on a `uint32` exactly; a real `MOGP.liquidType` is a small
        // index, but a corrupt chunk must not panic the extractor.
        raw_type.wrapping_add(1)
    };

    if entry == 0 {
        // The first tile that is not "disabled" names the liquid.
        entry = tile_flags
            .iter()
            .map(|f| f & 0x0F)
            .find(|&f| f != 15)
            .map_or(0, |f| u32::from(f) + 1);
    }

    if entry != 0 && entry < 21 {
        entry = match (entry - 1) & 3 {
            0 => u32::from(mogp_flags & MOGP_OCEAN != 0) + 1,
            1 => 2, // ocean
            2 => 3, // magma
            // Naxxramas reuses the Stratholme raid WMO and its slime is a distinct DBC entry; the
            // reference matches on the group file's path, which is ours verbatim from the MPQ.
            _ if group_path.contains("Stratholme_raid") => 21,
            _ => 4, // normal slime
        };
    }
    entry
}

/// The `MOGP` header field the reference calls `groupWMOID` and `wow_wmo` calls `area_table_id`: the
/// `u32` right after `liquidType`, which `WMOAreaTableEntry::groupId` is an `int32` view of (the
/// client's root-level rows store `0xFFFFFFFF`, i.e. `-1`).
#[expect(
    clippy::cast_possible_wrap,
    reason = "the reference reads this same field into an int32; -1 rows are real DBC data"
)]
fn group_wmo_id(group: &WmoGroup) -> i32 {
    group.area_table_id as i32
}

fn append_group(
    geom: &mut ModelGeometry,
    group: &WmoGroup,
    root_wmo_id: u32,
    liquid: Option<WmoLiquidGrid>,
) {
    let tag = if group.flags & MOGP_OUTDOOR == 0 {
        TriTag::WMO.indoor()
    } else {
        TriTag::WMO
    };
    // `name_set_id` belongs to the placement, not the model file; the tile append stamps it in.
    let group_index = u32::try_from(geom.groups.len()).unwrap_or(NO_WMO_GROUP);
    if group_index != NO_WMO_GROUP {
        geom.groups.push(WmoGroupArea {
            root_wmo_id,
            name_set_id: 0,
            group_wmo_id: group_wmo_id(group),
            mogp_flags: group.flags,
        });
        // A malformed grid is dropped rather than carried: `GetLiquidHeight` indexes it unchecked.
        geom.group_liquids
            .push(liquid.filter(WmoLiquidGrid::is_well_formed));
    }
    let base = u32::try_from(geom.verts.len()).unwrap_or(u32::MAX);
    geom.verts.extend(
        group
            .vertex_positions
            .iter()
            .map(|v| Vec3::new(v.x, v.y, v.z)),
    );
    for (&[i0, i1, i2], mopy) in group
        .vertex_indices
        .as_chunks::<3>()
        .0
        .iter()
        .zip(&group.material_info)
    {
        // Skip render-only detail faces; keep collision faces and collision-only (`0xFF`) faces.
        if mopy.flags & MOPY_DETAIL != 0 && mopy.material_id != MOPY_COLLISION_ONLY {
            continue;
        }
        geom.tris.push([
            base + u32::from(i0),
            base + u32::from(i1),
            base + u32::from(i2),
        ]);
        geom.tags.push(tag);
        geom.tri_groups.push(group_index);
    }
}

fn wmo_err(err: impl core::fmt::Display) -> GeomError {
    GeomError::Parse {
        kind: "WMO",
        detail: err.to_string(),
    }
}

/// The group file path for a root WMO path and group index: `<base>_NNN.wmo` (3-digit, 0-based).
pub(crate) fn group_path(root_path: &str, index: u32) -> String {
    let base = root_path
        .strip_suffix(".wmo")
        .or_else(|| root_path.strip_suffix(".WMO"))
        .unwrap_or(root_path);
    format!("{base}_{index:03}.wmo")
}

#[cfg(test)]
mod tests {
    use super::{
        MOGP_HEADER_LEN, MOGP_LIQUID_TYPE_OFF, group_liquid, group_path, liquid_entry, mohd_info,
    };

    /// `MOHD` is nine `u32`s before the bounding box, so `nGroups` sits at data offset 4 and
    /// `RootWMOID` — the `WMOAreaTable.dbc` `wmo_id` every one of the model's groups keys by — at 32.
    /// A wrong offset here silently keys every building interior by a neighbouring count field, and
    /// the DBC lookup would then quietly find nothing and fall back to the terrain grid.
    ///
    /// upstream: `classic/contrib/vmap_extractor/vmapextract/wmo.cpp` `WMORoot::open`
    #[test]
    fn mohd_reads_the_group_count_and_root_wmo_id_at_their_offsets() {
        // MOHD payload: nTextures, nGroups, nPortals, nLights, nDoodadNames, nDoodadDefs,
        // nDoodadSets, ambientColor, RootWMOID, then the bounds and flags.
        let fields: [u32; 9] = [7, 186, 2, 3, 4, 5, 6, 0xFF00_FF00, 208];
        let mut payload = Vec::new();
        for f in fields {
            payload.extend_from_slice(&f.to_le_bytes());
        }
        payload.extend_from_slice(&[0u8; 28]); // bbcorn1 + bbcorn2 + flags

        // `WoW` writes chunk tags reversed on disk, so `MOHD` appears as `DHOM`.
        let mut bytes = b"DHOM".to_vec();
        bytes.extend_from_slice(&u32::try_from(payload.len()).expect("small").to_le_bytes());
        bytes.extend_from_slice(&payload);

        let root = mohd_info(&bytes).expect("MOHD found");
        assert_eq!(root.groups, 186, "Ironforge's group count");
        assert_eq!(root.root_wmo_id, 208, "Ironforge's RootWMOID");
    }

    #[test]
    fn mohd_info_is_none_without_the_chunk() {
        assert!(mohd_info(b"nothing here at all").is_none());
    }

    /// Writes a little-endian `u32` at `off`, so the fixture builders never index a slice.
    fn write_u32(buf: &mut [u8], off: usize, value: u32) {
        if let Some(slot) = buf.get_mut(off..off + 4) {
            slot.copy_from_slice(&value.to_le_bytes());
        }
    }

    /// A synthetic group file: a `MOGP` header carrying `mogp_flags`/`liquid_type`, then an `MLIQ`
    /// chunk over a `tiles_x × tiles_y` grid whose heights count up from 0.
    fn group_file(mogp_flags: u32, liquid_type: u32, tiles_x: u32, tiles_y: u32) -> Vec<u8> {
        let mut mogp = vec![0u8; MOGP_HEADER_LEN];
        write_u32(&mut mogp, 8, mogp_flags);
        write_u32(&mut mogp, MOGP_LIQUID_TYPE_OFF, liquid_type);

        let (x_verts, y_verts) = (tiles_x + 1, tiles_y + 1);
        let mut mliq = Vec::new();
        for field in [x_verts, y_verts, tiles_x, tiles_y] {
            mliq.extend_from_slice(&field.to_le_bytes());
        }
        for corner in [1.0f32, 2.0, 3.0] {
            mliq.extend_from_slice(&corner.to_le_bytes());
        }
        mliq.extend_from_slice(&(-1i16).to_le_bytes()); // the raw `type` field, which we overwrite
        for i in 0..x_verts * y_verts {
            mliq.extend_from_slice(&[0u8; 4]); // the two unused u16s
            #[expect(clippy::cast_precision_loss, reason = "small test grid")]
            mliq.extend_from_slice(&(i as f32).to_le_bytes());
        }
        mliq.extend(std::iter::repeat_n(0u8, (tiles_x * tiles_y) as usize));

        // `WoW` writes chunk tags reversed on disk. MOGP's advertised size covers the whole group.
        let mut out = b"PGOM".to_vec();
        let rest = u32::try_from(mogp.len() + 8 + mliq.len()).expect("small");
        out.extend_from_slice(&rest.to_le_bytes());
        out.extend_from_slice(&mogp);
        out.extend_from_slice(b"QILM");
        out.extend_from_slice(&u32::try_from(mliq.len()).expect("small").to_le_bytes());
        out.extend_from_slice(&mliq);
        out
    }

    /// The `MLIQ` chunk is found by descending through `MOGP` (whose advertised size covers the
    /// whole group, so the walk must force it to the 68-byte header), and its header, height lattice
    /// and tile-flag array are read at the offsets the reference reads them at.
    ///
    /// A wrong offset here silently yields either no liquid at all or a grid anchored in the wrong
    /// place — in both cases a Molten Core lava pool that never reports lava.
    ///
    /// upstream: `classic/contrib/vmap_extractor/vmapextract/wmo.cpp` `WMOGroup::open`
    #[test]
    fn mliq_is_read_through_the_mogp_container_at_the_reference_offsets() {
        // liquidType 2 with root flag 4 clear -> entry 3 -> `(3 - 1) & 3 == 2` -> magma.
        let bytes = group_file(0, 2, 3, 2);
        let grid = group_liquid(&bytes, 0, "Whatever.wmo").expect("MLIQ found");
        assert_eq!((grid.tiles_x, grid.tiles_y), (3, 2));
        assert_eq!(grid.corner, glam::Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(grid.heights.len(), 4 * 3, "(tiles + 1) per axis");
        assert_eq!(grid.flags.len(), 3 * 2);
        assert!(grid.is_well_formed());
        // Heights count up from 0 in file order, so the lattice was read at stride 8 offset 4.
        assert_eq!(grid.heights.first().copied(), Some(0.0));
        assert_eq!(grid.heights.last().copied(), Some(11.0));
        assert_eq!(grid.liquid_type, 3, "magma");
    }

    /// A group with no `MLIQ` chunk carries no liquid — the reference's null `iLiquid`.
    #[test]
    fn a_group_without_mliq_has_no_liquid() {
        let mogp = vec![0u8; MOGP_HEADER_LEN];
        let mut bytes = b"PGOM".to_vec();
        bytes.extend_from_slice(&u32::try_from(mogp.len()).expect("small").to_le_bytes());
        bytes.extend_from_slice(&mogp);
        assert!(group_liquid(&bytes, 0, "Whatever.wmo").is_none());
    }

    /// The reference's liquid-entry resolution, arm by arm. Getting this wrong does not lose the
    /// liquid, it *mislabels* it — reporting water where the client shows lava, so a raid walks into
    /// Molten Core and takes no damage.
    ///
    /// upstream: `classic/contrib/vmap_extractor/vmapextract/wmo.cpp`
    /// `WMOGroup::ConvertToVMAPGroupWmo`
    #[test]
    fn liquid_entry_follows_the_reference_remap() {
        const OCEAN_GROUP: u32 = 0x0008_0000;
        let none = &[0x0Fu8, 0x0F];
        // Root flag 0x4 set: `liquidType` is already a DBC entry and is used verbatim... but an
        // entry below 21 is still normalised by its low two bits, so 3 stays magma.
        assert_eq!(liquid_entry(0x4, 0, 3, none, "x"), 3, "magma, verbatim");
        // Root flag clear: the field is a zero-based index, so +1 — 2 becomes 3, magma.
        assert_eq!(liquid_entry(0, 0, 2, none, "x"), 3, "index + 1");
        // 15 means "none", and with every tile disabled nothing recovers it.
        assert_eq!(liquid_entry(0, 0, 15, none, "x"), 0, "no liquid");
        // …but a tile whose low nibble is not 15 names the liquid: nibble 2 -> entry 3 -> magma.
        assert_eq!(liquid_entry(0, 0, 15, &[0x0F, 0x2A], "x"), 3, "from a tile");
        // `(entry - 1) & 3 == 0` is water, or ocean when the group is flagged 0x80000.
        assert_eq!(liquid_entry(0, 0, 0, none, "x"), 1, "water");
        assert_eq!(liquid_entry(0, OCEAN_GROUP, 0, none, "x"), 2, "ocean");
        assert_eq!(liquid_entry(0, 0, 1, none, "x"), 2, "ocean by index");
        // Slime, and Naxxramas' distinct slime entry keyed off the group file's path.
        assert_eq!(liquid_entry(0, 0, 3, none, "Foo.wmo"), 4, "slime");
        assert_eq!(
            liquid_entry(0, 0, 3, none, r"World\wmo\Stratholme_raid\x_000.wmo"),
            21,
            "Naxxramas slime"
        );
        // 21 and above are left alone (the `entry < 21` guard).
        assert_eq!(liquid_entry(0x4, 0, 21, none, "x"), 21);
    }

    #[test]
    fn group_paths_are_three_digit_zero_based() {
        assert_eq!(
            group_path(r"World\wmo\Dungeon\Ironforge.wmo", 0),
            r"World\wmo\Dungeon\Ironforge_000.wmo"
        );
        assert_eq!(
            group_path(r"World\wmo\Dungeon\Ironforge.WMO", 185),
            r"World\wmo\Dungeon\Ironforge_185.wmo"
        );
    }
}
