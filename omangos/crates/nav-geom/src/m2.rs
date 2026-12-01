//! M2 doodad collision geometry: parse the vanilla bounding-collision mesh straight from the file.
//!
//! We read the M2 header exactly as namigator does — for classic models (version 256/257) the
//! collision arrays are described by four `u32`s at header offset `0xEC`: `indexCount`,
//! `indicesPosition`, `vertexCount`, `verticesPosition`. Vertices are `C3Vector` triples (12 bytes);
//! indices are `u16` (three per triangle). Every doodad triangle is collidable but tagged M2 so it
//! never blocks line of sight (`ignoreM2Model`). Parsing this directly (rather than via a full M2
//! crate) keeps the heavy texture/image dependency out of the server build and matches namigator's
//! fixed-offset reads.
//!
//! upstream(dep): `parser/Doodad/Doodad.cpp` (collision arrays at `0xEC`, v256/257).

use glam::Vec3;

use crate::model::ModelGeometry;
use crate::{GeomError, NO_WMO_GROUP, TriTag};

/// The classic M2 magic (`MD20`, little-endian chunk tag).
const M2_MAGIC: &[u8; 4] = b"MD20";
/// Header offset of the collision-array descriptors for classic models (version 256/257).
const CLASSIC_COLLISION_OFFSET: usize = 0xEC;
/// Bytes per collision vertex (a `C3Vector`).
const VERTEX_STRIDE: usize = 12;

/// Reads a little-endian `u32` at `offset`, or `None` if out of range.
fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}

/// Decodes an M2's collision mesh into model-local geometry, or `None` if it is not a classic model
/// or carries no collision geometry (many decorative doodads do not).
pub(crate) fn decode(bytes: &[u8]) -> Result<Option<ModelGeometry>, GeomError> {
    if bytes.get(0..4) != Some(M2_MAGIC.as_slice()) {
        // Not an MD20 model (e.g. an MD21-chunked file) — nothing to extract for 1.12.
        return Ok(None);
    }
    let version = read_u32(bytes, 4).unwrap_or(0);
    if version != 256 && version != 257 {
        return Ok(None);
    }

    // Collision-array descriptors at 0xEC: index count/offset, then vertex count/offset.
    let (Some(index_count), Some(indices_pos), Some(vertex_count), Some(vertices_pos)) = (
        read_u32(bytes, CLASSIC_COLLISION_OFFSET),
        read_u32(bytes, CLASSIC_COLLISION_OFFSET + 4),
        read_u32(bytes, CLASSIC_COLLISION_OFFSET + 8),
        read_u32(bytes, CLASSIC_COLLISION_OFFSET + 12),
    ) else {
        return Ok(None);
    };
    let (index_count, vertex_count) = (index_count as usize, vertex_count as usize);
    if vertex_count == 0 || index_count < 3 {
        return Ok(None);
    }

    // Vertices: `vertex_count` C3Vectors at `vertices_pos`.
    let vstart = vertices_pos as usize;
    let vend = vstart
        .checked_add(vertex_count * VERTEX_STRIDE)
        .ok_or_else(|| m2_err("vertex array overflow"))?;
    let Some(vbytes) = bytes.get(vstart..vend) else {
        return Ok(None);
    };
    let verts: Vec<Vec3> = vbytes
        .as_chunks::<VERTEX_STRIDE>()
        .0
        .iter()
        .map(|&[x0, x1, x2, x3, y0, y1, y2, y3, z0, z1, z2, z3]| {
            Vec3::new(
                f32::from_le_bytes([x0, x1, x2, x3]),
                f32::from_le_bytes([y0, y1, y2, y3]),
                f32::from_le_bytes([z0, z1, z2, z3]),
            )
        })
        .collect();

    // Indices: `index_count` u16s at `indices_pos`.
    let istart = indices_pos as usize;
    let iend = istart
        .checked_add(index_count * 2)
        .ok_or_else(|| m2_err("index array overflow"))?;
    let Some(ibytes) = bytes.get(istart..iend) else {
        return Ok(None);
    };

    let mut geom = ModelGeometry::new();
    geom.verts = verts;
    for &[a0, a1, b0, b1, c0, c1] in ibytes.as_chunks::<{ 2 * 3 }>().0 {
        let (a, b, c) = (
            u16::from_le_bytes([a0, a1]) as usize,
            u16::from_le_bytes([b0, b1]) as usize,
            u16::from_le_bytes([c0, c1]) as usize,
        );
        if a >= vertex_count || b >= vertex_count || c >= vertex_count {
            continue;
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "indices < vertex_count < u32::MAX"
        )]
        geom.tris.push([a as u32, b as u32, c as u32]);
        geom.tags.push(TriTag::M2);
        // "M2 files don't contain area info, only WMO files" — `ModelInstance::intersectPoint`
        // returns before ever reaching the group probe when `flags & MOD_M2`.
        geom.tri_groups.push(NO_WMO_GROUP);
    }
    Ok((!geom.is_empty()).then_some(geom))
}

/// Normalises an ADT model reference to its on-disk `.m2` path: the MMDX table stores `.mdx`/`.mdl`
/// extensions in 1.12, but the files are `.m2`.
pub(crate) fn normalize_path(model_ref: &str) -> String {
    let lower = model_ref.to_ascii_lowercase();
    if let Some(stem) = lower
        .strip_suffix(".mdx")
        .or_else(|| lower.strip_suffix(".mdl"))
    {
        // Preserve the original casing of the stem (MPQ lookups are case-insensitive anyway).
        return format!("{}.m2", &model_ref[..stem.len()]);
    }
    model_ref.to_owned()
}

fn m2_err(detail: &str) -> GeomError {
    GeomError::Parse {
        kind: "M2",
        detail: detail.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_path;

    #[test]
    fn normalize_swaps_mdx_and_mdl_for_m2() {
        assert_eq!(normalize_path(r"World\Foo\Bar.mdx"), r"World\Foo\Bar.m2");
        assert_eq!(normalize_path(r"World\Foo\Bar.MDX"), r"World\Foo\Bar.m2");
        assert_eq!(normalize_path(r"World\Foo\Bar.mdl"), r"World\Foo\Bar.m2");
        assert_eq!(normalize_path(r"World\Foo\Bar.m2"), r"World\Foo\Bar.m2");
    }
}
