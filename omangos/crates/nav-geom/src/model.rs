//! Cached, model-local collision geometry (a WMO building or an M2 doodad), transformed into the
//! world tile once per placement.
//!
//! A tile references the same model many times (a forest of one tree, a row of identical houses), so
//! we decode each file's collision mesh once into model-local space and apply the per-placement
//! world matrix on append — mirroring namigator's model cache.

use glam::{Mat4, Vec3};

use crate::liquid::{WmoLiquidGrid, WmoLiquidVolume};
use crate::{CollisionTile, NO_WMO_GROUP, TriTag, WmoGroupArea};

/// One model's collision mesh in its own local space, with a per-triangle tag.
#[derive(Debug, Clone)]
pub(crate) struct ModelGeometry {
    /// Model-local vertices.
    pub verts: Vec<Vec3>,
    /// Triangles as indices into [`verts`](Self::verts).
    pub tris: Vec<[u32; 3]>,
    /// Per-triangle tag (`tris.len()` long).
    pub tags: Vec<TriTag>,
    /// This model's WMO groups, in group-file order. Empty for an M2 doodad. `name_set_id` is left
    /// at `0` here — it belongs to the *placement* (`MODF.nameSet`), so
    /// [`append_transformed`](Self::append_transformed) stamps it on the way into the tile.
    pub groups: Vec<WmoGroupArea>,
    /// Per-triangle index into [`groups`](Self::groups), or [`NO_WMO_GROUP`] (`tris.len()` long).
    pub tri_groups: Vec<u32>,
    /// Each group's `MLIQ` liquid heightfield in model space, parallel to [`groups`](Self::groups)
    /// (`groups.len()` long). `None` for a group with no liquid — the reference's null `iLiquid`.
    pub group_liquids: Vec<Option<WmoLiquidGrid>>,
}

impl ModelGeometry {
    /// An empty mesh.
    pub(crate) fn new() -> Self {
        Self {
            verts: Vec::new(),
            tris: Vec::new(),
            tags: Vec::new(),
            groups: Vec::new(),
            tri_groups: Vec::new(),
            group_liquids: Vec::new(),
        }
    }

    /// Whether this model carries any collision triangles.
    pub(crate) fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }

    /// Appends this mesh into `tile`, transforming every vertex by `matrix` (column-vector `M·v`).
    ///
    /// `name_set_id` is this placement's `MODF.nameSet` — the reference's `ModelSpawn::adtId`, which
    /// it likewise records per *spawn* rather than per model file. Each of the model's groups is
    /// interned into the tile's group table once per placement with that id stamped in, so two
    /// placements of one building under different name sets resolve to different `WMOAreaTable` rows.
    ///
    /// A group's liquid volume is interned alongside it, carrying this placement's world→model
    /// matrix — the reference's `ModelInstance::iInvRot`/`iPos`/`iInvScale`, which is likewise per
    /// spawn while the `WmoLiquid` itself is per model file.
    pub(crate) fn append_transformed(
        &self,
        tile: &mut CollisionTile,
        matrix: &Mat4,
        name_set_id: u32,
    ) {
        let world: Vec<Vec3> = self
            .verts
            .iter()
            .map(|&v| matrix.transform_point3(v))
            .collect();
        // Model group index -> this placement's index in the tile's table.
        let remap: Vec<u32> = self
            .groups
            .iter()
            .map(|&group| {
                tile.add_wmo_group(WmoGroupArea {
                    name_set_id,
                    ..group
                })
            })
            .collect();
        if self.group_liquids.iter().any(Option::is_some) {
            let world_to_model = matrix.inverse();
            for (local, grid) in self.group_liquids.iter().enumerate() {
                let (Some(grid), Some(&group)) = (grid.as_ref(), remap.get(local)) else {
                    continue;
                };
                if group == NO_WMO_GROUP {
                    continue;
                }
                tile.wmo_liquids.push(WmoLiquidVolume {
                    group,
                    grid: grid.clone(),
                    world_to_model,
                });
            }
        }
        for (index, (tri, &tag)) in self.tris.iter().zip(&self.tags).enumerate() {
            let group = self
                .tri_groups
                .get(index)
                .and_then(|&local| remap.get(local as usize))
                .copied()
                .unwrap_or(NO_WMO_GROUP);
            // `tris` index into `verts`, which `world` mirrors 1:1.
            #[expect(clippy::indexing_slicing, reason = "indices come from our own decode")]
            tile.push_wmo_triangle(
                world[tri[0] as usize],
                world[tri[1] as usize],
                world[tri[2] as usize],
                tag,
                group,
            );
        }
    }
}
