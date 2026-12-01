//! WMO liquid volumes — the `MLIQ` heightfield a building group carries, and the placed form the
//! runtime evaluates.
//!
//! A WMO-only instance (Molten Core, Blackrock Depths, Gnomeregan, Blackfathom Deeps, the Sunken
//! Temple) has no ADT at all, so its lava, slime and water exist **only** here: the reference reads
//! them from the group file's `MLIQ` chunk into a [`WmoLiquid`], hangs it off the `GroupModel`, and
//! `TerrainInfo::getLiquidStatus` consults the vmap *before* the `GridMap` layer.
//!
//! The reference keeps the grid in the model's own coordinate space and transforms the query point
//! into it ([`ModelInstance::GetLiquidLevel`]); our tile is one flat world-space soup, so the
//! placement's world→model matrix is stored alongside the grid and the same transform happens at
//! query time. That is the reference's arithmetic exactly, not an approximation of it.
//!
//! upstream: classic/src/game/vmap/WorldModel.h [`WmoLiquid`] +
//! classic/src/game/vmap/ModelInstance.cpp [`ModelInstance::GetLiquidLevel`]

use glam::{Mat4, Vec3};

/// One liquid tile is `533.333 / 128` yards on a side — the constant the reference divides by, kept
/// to its exact literal (it is fractionally coarser than our [`ADT_SIZE`](crate::ADT_SIZE)`/128`).
///
/// upstream: classic/src/game/vmap/VMapDefinitions.h `LIQUID_TILE_SIZE`
pub const LIQUID_TILE_SIZE: f32 = 533.333 / 128.0;

/// Sentinel [`CollisionTile::wmo_liquids`](crate::CollisionTile::wmo_liquids) index: this WMO group
/// carries no liquid (`GroupModel::iLiquid == nullptr`).
pub const NO_WMO_LIQUID: u32 = u32::MAX;

/// A tile flag whose low nibble is `0x0F` marks a liquid tile that is **not** rendered/used.
///
/// upstream: classic/src/game/vmap/WorldModel.cpp `WmoLiquid::GetLiquidHeight`
/// ("checking for 0x08 *might* be enough, but disabled tiles always are 0x?F")
const TILE_DISABLED: u8 = 0x0F;

/// One WMO group's `MLIQ` liquid heightfield, in the **model's** coordinate space.
///
/// Field-for-field the reference's `WmoLiquid`: a `tiles_x × tiles_y` grid of tile flags over a
/// `(tiles_x + 1) × (tiles_y + 1)` height lattice anchored at [`corner`](Self::corner), plus the
/// resolved `LiquidType.dbc` entry the extractor folded the raw `MOGP.liquidType` into.
///
/// upstream: classic/src/game/vmap/WorldModel.h [`WmoLiquid`]
#[derive(Debug, Clone, PartialEq)]
pub struct WmoLiquidGrid {
    /// Tiles along the model-space X axis (`WmoLiquid::iTilesX`).
    pub tiles_x: u32,
    /// Tiles along the model-space Y axis (`WmoLiquid::iTilesY`).
    pub tiles_y: u32,
    /// The grid's lower corner in model space (`WmoLiquid::iCorner`).
    pub corner: Vec3,
    /// The `LiquidType.dbc` entry this volume is (`WmoLiquid::iType`); `0` means the extractor could
    /// not resolve one.
    pub liquid_type: u32,
    /// `(tiles_x + 1) * (tiles_y + 1)` heights, row-major with row stride `tiles_x + 1`
    /// (`WmoLiquid::iHeight`).
    pub heights: Vec<f32>,
    /// `tiles_x * tiles_y` per-tile flags (`WmoLiquid::iFlags`).
    pub flags: Vec<u8>,
}

impl WmoLiquidGrid {
    /// Vertices per height row — the reference's `rowOffset`.
    #[must_use]
    pub const fn row_stride(&self) -> u32 {
        self.tiles_x + 1
    }

    /// Whether the two arrays match the declared grid extent. A malformed volume is dropped rather
    /// than indexed into.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        let tiles = (self.tiles_x as usize).saturating_mul(self.tiles_y as usize);
        let verts = (self.tiles_x as usize + 1).saturating_mul(self.tiles_y as usize + 1);
        tiles > 0 && self.flags.len() == tiles && self.heights.len() == verts
    }

    /// The liquid surface height at a **model-space** point, or `None` when the point is outside the
    /// grid or over a disabled tile.
    ///
    /// The tile is tessellated into the same two triangles the reference picks between with
    /// `dx > dy`, and the height is the plane through the chosen triangle's corners. Only the XY of
    /// `pos` is read; its Z is irrelevant here (the caller re-adds it).
    ///
    /// upstream: classic/src/game/vmap/WorldModel.cpp [`WmoLiquid::GetLiquidHeight`]
    #[must_use]
    #[expect(
        clippy::similar_names,
        reason = "`tx_f`/`ty_f` are the reference's own names for the two axis offsets"
    )]
    pub fn height_at(&self, pos: Vec3) -> Option<f32> {
        let tx_f = (pos.x - self.corner.x) / LIQUID_TILE_SIZE;
        let ty_f = (pos.y - self.corner.y) / LIQUID_TILE_SIZE;
        // A non-finite offset would make the truncating cast meaningless (and `dx`/`dy` NaN); the
        // reference cannot produce one from its float grid, and neither can we — bail rather than
        // return a NaN surface height a caller would compare against.
        if !tx_f.is_finite() || !ty_f.is_finite() || tx_f < 0.0 || ty_f < 0.0 {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "both offsets are finite and >= 0 here; the cast is the reference's uint32() \
                      truncation, and an out-of-grid value is rejected by the bounds check below"
        )]
        let (tx, ty) = (tx_f as u32, ty_f as u32);
        if tx >= self.tiles_x || ty >= self.tiles_y {
            return None;
        }

        // A disabled tile carries no liquid at all.
        let flag = *self.flags.get((tx + ty * self.tiles_x) as usize)?;
        if flag & TILE_DISABLED == TILE_DISABLED {
            return None;
        }

        #[expect(
            clippy::cast_precision_loss,
            reason = "tile indices are small grid counts, exactly representable in f32"
        )]
        let (dx, dy) = (tx_f - tx as f32, ty_f - ty as f32);
        let row = self.row_stride();
        let height = |x: u32, y: u32| self.heights.get((x + y * row) as usize).copied();
        let base = height(tx, ty)?;
        // Tile tessellated into two triangles; `dx > dy` picks the lower-right one.
        let (slope_x, slope_y) = if dx > dy {
            (
                height(tx + 1, ty)? - base,
                height(tx + 1, ty + 1)? - height(tx + 1, ty)?,
            )
        } else {
            (
                height(tx + 1, ty + 1)? - height(tx, ty + 1)?,
                height(tx, ty + 1)? - base,
            )
        };
        Some(base + dx * slope_x + dy * slope_y)
    }

    /// The navmesh liquid this grid is, from its `LiquidType.dbc` entry: water and ocean are
    /// [`NavLiquid::Water`], magma and slime [`NavLiquid::MagmaSlime`].
    ///
    /// The reference switches on `liquid->GetType() & 3` as if the type were the zero-based
    /// `MOGP` index, but the vmap extractor stores the one-based DBC entry, so its ocean (entry 2)
    /// is pathed as magma and its slime (entry 4) as water. Here the entry is read as an entry
    /// (`UPSTREAM_BUGS.md` (A WMO's ocean is pathed as magma and its slime as water)): entries
    /// 1-20 cycle water, ocean, magma, slime (`LiquidType.dbc` `Type` = `(entry - 1) & 3`, the
    /// extractor's own normalisation), and 21 is Naxxramas' slime. An unresolved entry (`0`) is
    /// water, as the reference makes it.
    ///
    /// upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::loadVMap`
    /// ("convert liquid type to `NavTerrain`"); the entries from
    /// `classic/contrib/vmap_extractor/vmapextract/wmo.cpp` `WMOGroup::ConvertToVMAPGroupWmo`
    #[must_use]
    pub const fn nav_liquid(&self) -> NavLiquid {
        /// `LiquidType.dbc` entry 21, "Naxxramas - Slime".
        const NAXXRAMAS_SLIME: u32 = 21;
        match self.liquid_type {
            0 => NavLiquid::Water,
            NAXXRAMAS_SLIME => NavLiquid::MagmaSlime,
            entry => match (entry - 1) & 3 {
                0 | 1 => NavLiquid::Water,
                _ => NavLiquid::MagmaSlime,
            },
        }
    }
}

/// The two kinds of liquid surface a navmesh carries: `NAV_AREA_WATER` and `NAV_AREA_MAGMA_SLIME`
/// ("don't need to differentiate between them").
///
/// upstream: classic/src/game/MotionGenerators/MoveMapSharedDefines.h `NavArea`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavLiquid {
    /// Water or ocean (`NAV_AREA_WATER`).
    Water,
    /// Magma or slime (`NAV_AREA_MAGMA_SLIME`).
    MagmaSlime,
}

/// A [`WmoLiquidGrid`] as **placed** in the world: the grid plus the world→model transform of the
/// placement that put it there, and the index of the group it belongs to.
///
/// The reference has no such object because it never flattens a model into world space — it keeps
/// the `WmoLiquid` on the `GroupModel` and the placement on the `ModelInstance`, and
/// `ModelInstance::GetLiquidLevel` bridges the two with `iInvRot * (p - iPos) * iInvScale`. A tile
/// of ours is a flat world-space soup, so the bridge has to be stored per placed group.
///
/// upstream: classic/src/game/vmap/ModelInstance.cpp [`ModelInstance::GetLiquidLevel`]
#[derive(Debug, Clone, PartialEq)]
pub struct WmoLiquidVolume {
    /// Index into [`CollisionTile::wmo_groups`](crate::CollisionTile::wmo_groups) of the group whose
    /// liquid this is — the reference's `LocationInfo::hitModel`, which is what
    /// `VMapManager2::GetLiquidLevel` reads the liquid off.
    pub group: u32,
    /// The model-space heightfield.
    pub grid: WmoLiquidGrid,
    /// World → model transform: the inverse of the placement matrix that put this model in the tile.
    /// The reference's `iInvRot` / `iPos` / `iInvScale` folded into one matrix.
    pub world_to_model: Mat4,
}

impl WmoLiquidVolume {
    /// The world-space liquid surface height above/below `world`, or `None` when this volume has no
    /// liquid over that XY.
    ///
    /// The reference computes the surface in model space and lifts it back with
    /// `(zLevel - pModel.z) * iScale + p.z` — deliberately a *local*-Z answer, because the heightfield
    /// only exists along the model's own Z ("with increasing tilt, liquid calculation gets
    /// increasingly wrong…not my fault, really :p"). A WMO spawn's `iScale` is always 1, so the
    /// factor drops out and the lift is exactly `zLevel - pModel.z + p.z`.
    ///
    /// upstream: classic/src/game/vmap/ModelInstance.cpp [`ModelInstance::GetLiquidLevel`]
    #[must_use]
    pub fn level_at(&self, world: Vec3) -> Option<f32> {
        let model = self.world_to_model.transform_point3(world);
        let surface = self.grid.height_at(model)?;
        Some(surface - model.z + world.z)
    }

    /// The liquid surface as world-space triangles for the navmesh build: two per enabled liquid
    /// tile (a tile flagged `0x?F` has none), the lattice placed by the placement transform, wound
    /// to face up.
    ///
    /// upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::loadVMap` (the
    /// "now handle liquid data" block: `vert * rotation * scale + position`, a top and a bottom
    /// triangle per tile with `(flags[x + y * tilesX] & 0x0f) != 0x0f`)
    #[must_use]
    pub fn surface_triangles(&self) -> Vec<[Vec3; 3]> {
        let grid = &self.grid;
        if !grid.is_well_formed() {
            return Vec::new();
        }
        let model_to_world = self.world_to_model.inverse();
        let row = grid.row_stride();
        let vertex = |x: u32, y: u32| -> Option<Vec3> {
            let height = *grid.heights.get((x + y * row) as usize)?;
            #[expect(
                clippy::cast_precision_loss,
                reason = "lattice indices are small grid counts, exactly representable in f32"
            )]
            let model = Vec3::new(
                grid.corner.x + x as f32 * crate::ADT_SIZE / 128.0,
                grid.corner.y + y as f32 * crate::ADT_SIZE / 128.0,
                height,
            );
            Some(model_to_world.transform_point3(model))
        };
        let mut out = Vec::new();
        for y in 0..grid.tiles_y {
            for x in 0..grid.tiles_x {
                let enabled = grid
                    .flags
                    .get((x + y * grid.tiles_x) as usize)
                    .is_some_and(|f| f & TILE_DISABLED != TILE_DISABLED);
                if !enabled {
                    continue;
                }
                let corners = (
                    vertex(x, y),
                    vertex(x + 1, y),
                    vertex(x + 1, y + 1),
                    vertex(x, y + 1),
                );
                let (Some(a), Some(b), Some(c), Some(d)) = corners else {
                    continue;
                };
                // Model +x and +y are a right-handed pair, so a, b, c and a, c, d face +z.
                out.push([a, b, c]);
                out.push([a, c, d]);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use glam::{Mat4, Vec3};

    use super::{LIQUID_TILE_SIZE, NavLiquid, WmoLiquidGrid, WmoLiquidVolume};

    /// A 2×2-tile grid whose 3×3 height lattice slopes from 10 up to 12 along +x, flat in y, with
    /// the far tile disabled.
    fn grid() -> WmoLiquidGrid {
        WmoLiquidGrid {
            tiles_x: 2,
            tiles_y: 2,
            corner: Vec3::new(0.0, 0.0, 0.0),
            liquid_type: 3, // magma
            // Row stride 3; height = 10 + x.
            heights: vec![10.0, 11.0, 12.0, 10.0, 11.0, 12.0, 10.0, 11.0, 12.0],
            flags: vec![0x00, 0x00, 0x00, 0x0F],
        }
    }

    #[test]
    fn well_formed_requires_both_arrays_to_match_the_extent() {
        assert!(grid().is_well_formed());
        let mut short = grid();
        short.flags.pop();
        assert!(!short.is_well_formed());
        let mut no_heights = grid();
        no_heights.heights.pop();
        assert!(!no_heights.is_well_formed());
    }

    /// The bilinear/two-triangle interpolation the reference does, sampled at a tile corner and at a
    /// tile centre.
    #[test]
    fn height_interpolates_across_the_tile() {
        let g = grid();
        // Exactly on the (0,0) lattice point.
        assert!((g.height_at(Vec3::ZERO).expect("in grid") - 10.0).abs() < 1e-4);
        // Half a tile along +x: halfway between 10 and 11.
        let mid = g
            .height_at(Vec3::new(LIQUID_TILE_SIZE * 0.5, 0.0, 0.0))
            .expect("in grid");
        assert!((mid - 10.5).abs() < 1e-3, "mid = {mid}");
        // One whole tile along +x lands on the next lattice point.
        let next = g
            .height_at(Vec3::new(LIQUID_TILE_SIZE, 0.0, 0.0))
            .expect("in grid");
        assert!((next - 11.0).abs() < 1e-3, "next = {next}");
    }

    /// Outside the grid, and over a `0x?F` tile, there is no liquid — the two rejections
    /// `GetLiquidHeight` makes before it interpolates.
    #[test]
    fn outside_the_grid_and_disabled_tiles_have_no_liquid() {
        let g = grid();
        assert_eq!(g.height_at(Vec3::new(-1.0, 0.0, 0.0)), None, "before x");
        assert_eq!(g.height_at(Vec3::new(0.0, -1.0, 0.0)), None, "before y");
        assert_eq!(
            g.height_at(Vec3::new(LIQUID_TILE_SIZE * 2.5, 0.0, 0.0)),
            None,
            "past the last tile in x"
        );
        // Tile (1,1) is flagged 0x0F.
        assert_eq!(
            g.height_at(Vec3::new(
                LIQUID_TILE_SIZE * 1.5,
                LIQUID_TILE_SIZE * 1.5,
                0.0
            )),
            None,
            "disabled tile"
        );
    }

    /// The placement transform is undone before the grid is indexed, and the surface comes back in
    /// world Z: a volume translated by `(100, 200, 5)` answers `10 + 5` at the translated origin.
    #[test]
    fn placement_transform_is_undone_and_the_surface_lifted_back() {
        let placement = Mat4::from_translation(Vec3::new(100.0, 200.0, 5.0));
        let volume = WmoLiquidVolume {
            group: 0,
            grid: grid(),
            world_to_model: placement.inverse(),
        };
        // World (100, 200, z) is model (0, 0, z - 5): the grid's origin, surface 10 in model Z,
        // which is 15 in world Z.
        for probe_z in [-50.0_f32, 0.0, 5.0, 40.0] {
            let level = volume
                .level_at(Vec3::new(100.0, 200.0, probe_z))
                .expect("over the volume");
            assert!(
                (level - 15.0).abs() < 1e-3,
                "level {level} != 15 for probe z {probe_z}"
            );
        }
        // Well away from the building there is no liquid.
        assert_eq!(volume.level_at(Vec3::new(0.0, 0.0, 0.0)), None);
    }

    /// A yaw-rotated placement still indexes the grid along the *model's* axes, so a point that is
    /// due +y in the world is due -x in the model.
    #[test]
    fn a_rotated_placement_indexes_along_the_model_axes() {
        // 90° about Z maps model +x to world +y.
        let placement = Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let volume = WmoLiquidVolume {
            group: 0,
            grid: grid(),
            world_to_model: placement.inverse(),
        };
        // The inverse maps world (x, y) to model (y, -x), so world (-t/2, t/2) is model (t/2, t/2):
        // the middle of tile (0,0), where the height slopes only along x — surface 10.5.
        let half = LIQUID_TILE_SIZE * 0.5;
        let level = volume
            .level_at(Vec3::new(-half, half, 0.0))
            .expect("over the volume");
        assert!((level - 10.5).abs() < 1e-3, "level = {level}");
        // Mirroring the probe across world x puts it at model (t/2, -t/2) — off the grid's -y edge.
        assert_eq!(volume.level_at(Vec3::new(half, half, 0.0)), None);
    }

    /// The navmesh liquid of each `LiquidType.dbc` entry the vmap extractor writes: water and ocean
    /// are water, magma and slime (Naxxramas' included) are magma/slime. The reference's
    /// `GetType() & 3` made ocean magma and slime water (`UPSTREAM_BUGS.md` (A WMO's ocean is pathed
    /// as magma and its slime as water)).
    #[test]
    fn liquid_entries_map_to_their_nav_liquid() {
        let of = |liquid_type: u32| {
            WmoLiquidGrid {
                liquid_type,
                ..grid()
            }
            .nav_liquid()
        };
        assert_eq!(of(0), NavLiquid::Water, "unresolved");
        assert_eq!(of(1), NavLiquid::Water, "water");
        assert_eq!(of(2), NavLiquid::Water, "ocean");
        assert_eq!(of(3), NavLiquid::MagmaSlime, "magma");
        assert_eq!(of(4), NavLiquid::MagmaSlime, "slime");
        assert_eq!(of(21), NavLiquid::MagmaSlime, "Naxxramas slime");
    }

    /// The surface is two triangles per enabled tile, on the height lattice, placed in the world
    /// and facing up; the disabled tile has none.
    /// upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::loadVMap`
    #[test]
    fn the_surface_is_two_upward_triangles_per_enabled_tile() {
        let volume = WmoLiquidVolume {
            group: 0,
            grid: grid(),
            world_to_model: Mat4::from_translation(Vec3::new(100.0, 200.0, 5.0)).inverse(),
        };
        let tris = volume.surface_triangles();
        assert_eq!(tris.len(), 3 * 2, "tile (1,1) is disabled");
        for [a, b, c] in &tris {
            assert!((*b - *a).cross(*c - *a).z > 0.0, "faces up");
            for v in [a, b, c] {
                // Height 10 + model x, lifted by the placement's 5.
                let model_x = (v.x - 100.0) / LIQUID_TILE_SIZE;
                assert!((v.z - (15.0 + model_x)).abs() < 1e-3, "{v:?}");
            }
        }
        // Nothing over the disabled tile's centre.
        let centre = Vec3::new(
            100.0 + LIQUID_TILE_SIZE * 1.5,
            200.0 + LIQUID_TILE_SIZE * 1.5,
            0.0,
        );
        let covers = |[a, b, c]: &[Vec3; 3]| {
            let (lo, hi) = (a.min(*b).min(*c), a.max(*b).max(*c));
            centre.x > lo.x && centre.x < hi.x && centre.y > lo.y && centre.y < hi.y
        };
        assert!(!tris.iter().any(covers));
    }
}
