//! ADT terrain and liquid surface → world-space triangles.
//!
//! Each MCNK chunk carries a 145-entry `MCVT` height field: a 9×9 grid of outer vertices plus an
//! 8×8 grid of cell-centre vertices, row-interleaved (9 outer then 8 inner per row). We place every
//! vertex exactly as namigator does — from the chunk's world-space header offset, decreasing along
//! −X (rows) and −Y (columns), height `offset.Z + MCVT[i]` — then triangulate each of the 8×8 cells
//! as a 4-triangle fan around its centre vertex, skipping cells masked by the low-res hole field.
//!
//! A chunk's `MCLQ` liquid is the reference's `.map` liquid layer: per-quad presence from the tile
//! flags (`0x0F` = none, bit 7 = deep), the liquid kind from the `MCNK` flags, and a 9×9 surface
//! height lattice. Per terrain quad, the reference's movement-map generator then keeps the terrain,
//! the liquid, or both: deep water drops both ("players should not be here, so logically neither
//! should creatures"), a hole drops the terrain, and a liquid triangle wholly under its half of the
//! quad's terrain is dropped. The liquid triangles it keeps go to the navmesh build with their
//! `NAV_AREA_WATER` / `NAV_AREA_MAGMA_SLIME` kind.
//!
//! upstream(dep): `parser/Adt/Chunks/MCNK.cpp` (terrain vertex placement) + `MapBuilder/MeshBuilder`
//! (tessellation). Height base matches `crates/terrain`'s `place_chunk` (`position[2]` + `MCVT`).
//! upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::loadMap` (the quad
//! selection), classic/contrib/extractor/System.cpp `ConvertADT` ("Get from MCLQ chunk", the liquid
//! layer it reads)

use glam::Vec3;

use crate::coords::QUAD;
use crate::{CollisionTile, GeomError, NavLiquid, TriTag};

/// Liquid quads (and terrain quads) per tile side.
const QUADS: usize = 128;
/// Liquid lattice vertices per tile side.
const LATTICE: usize = QUADS + 1;
/// Chunks per tile side.
const CHUNKS: usize = 16;

/// The height of a liquid lattice vertex that carries no liquid.
/// upstream: classic/contrib/mmap/src/TerrainBuilder.h `INVALID_MAP_LIQ_HEIGHT` (the extractor's
/// `CONF_use_minHeight`)
const INVALID_LIQUID_HEIGHT: f32 = -500.0;
/// Heights above this are not liquid either.
/// upstream: classic/contrib/mmap/src/TerrainBuilder.h `INVALID_MAP_LIQ_HEIGHT_MAX`
const INVALID_LIQUID_HEIGHT_MAX: f32 = 5000.0;

/// A liquid quad whose tile flags are this carries no liquid.
const MCLQ_NO_LIQUID: u8 = 0x0F;
/// Tile-flag bit of a deep ("fatigue") liquid quad.
const MCLQ_DEEP: u8 = 0x80;

// The `.map` liquid kind bits of a chunk. upstream: classic/src/game/Maps/GridMapDefines.h
// `MAP_LIQUID_TYPE_*`; the slime bit is read from `MCNK` flag 0x20 as `crates/terrain`'s `.map`
// extractor reads it.
const LIQUID_MAGMA: u8 = 0x01;
const LIQUID_OCEAN: u8 = 0x02;
const LIQUID_SLIME: u8 = 0x04;
const LIQUID_WATER: u8 = 0x08;
const LIQUID_DEEP_WATER: u8 = 0x10;

/// One chunk's `MCLQ`: the 9×9 surface heights and the 8×8 quad flags.
pub(crate) struct ChunkLiquid {
    /// Row-major 9×9 surface heights (row along −X, column along −Y).
    pub heights: [f32; 81],
    /// Row-major 8×8 quad flags.
    pub tile_flags: [u8; 64],
}

/// One MCNK chunk's surface inputs, lifted out of the parser types.
pub(crate) struct ChunkSurface {
    /// `(index_y, index_x)`: the chunk's row (along −X) and column (along −Y) in the tile.
    pub chunk: (usize, usize),
    /// The chunk's world-space corner (`MCNK` header position).
    pub offset: [f32; 3],
    /// The 145 `MCVT` heights, or `None` for a chunk with no terrain surface.
    pub heights: Option<Vec<f32>>,
    /// The low-res hole mask, `holes[hole_y][hole_x]` for the 4×4 hole cells.
    pub holes: [[bool; 4]; 4],
    /// The `MCNK` header flags (the liquid kind bits).
    pub flags: u32,
    /// The chunk's liquid, if it has an `MCLQ`.
    pub liquid: Option<ChunkLiquid>,
}

impl ChunkSurface {
    /// Outer vertex `(r, c)` in `0..=8` (upstream MCNK.cpp: X = offset.X − r·q, Y = offset.Y − c·q,
    /// Z = offset.Z + height; outer verts have no half-quad inner offset).
    #[expect(
        clippy::cast_precision_loss,
        clippy::indexing_slicing,
        reason = "grid offsets are 0..=8; the heights are length-checked to 145 on construction"
    )]
    fn outer(&self, heights: &[f32], r: usize, c: usize) -> Vec3 {
        Vec3::new(
            self.offset[0] - r as f32 * QUAD,
            self.offset[1] - c as f32 * QUAD,
            self.offset[2] + heights[r * 17 + c],
        )
    }

    /// Centre vertex of cell `(r, c)` in `0..8`, half a quad into the cell: `heights[r*17+9+c]`.
    #[expect(
        clippy::cast_precision_loss,
        clippy::indexing_slicing,
        reason = "grid offsets are 0..8; the heights are length-checked to 145 on construction"
    )]
    fn centre(&self, heights: &[f32], r: usize, c: usize) -> Vec3 {
        Vec3::new(
            self.offset[0] - (r as f32 + 0.5) * QUAD,
            self.offset[1] - (c as f32 + 0.5) * QUAD,
            self.offset[2] + heights[r * 17 + 9 + c],
        )
    }

    /// The world XY of local lattice point `(r, c)` in `0..=8`.
    #[expect(clippy::cast_precision_loss, reason = "grid offsets are 0..=8")]
    fn lattice_xy(&self, r: usize, c: usize) -> (f32, f32) {
        (
            self.offset[0] - r as f32 * QUAD,
            self.offset[1] - c as f32 * QUAD,
        )
    }

    /// The `.map` liquid kind bits of this chunk.
    /// upstream: classic/contrib/extractor/System.cpp `ConvertADT` (`c_flag & (1 << 2)` water,
    /// `(1 << 3)` ocean, `(1 << 4)` magma)
    fn liquid_kind(&self) -> u8 {
        let mut kind = 0;
        if self.flags & 0x04 != 0 {
            kind |= LIQUID_WATER;
        }
        if self.flags & 0x08 != 0 {
            kind |= LIQUID_OCEAN;
        }
        if self.flags & 0x10 != 0 {
            kind |= LIQUID_MAGMA;
        }
        if self.flags & 0x20 != 0 {
            kind |= LIQUID_SLIME;
        }
        kind
    }
}

/// Which of an ADT's terrain quads a tile's geometry takes from it: all of them from the tile's own
/// ADT, and from each of its four neighbours the one strip of quads along the shared edge, so a
/// sub-tile at the ADT's edge voxelizes the ground just beyond it into its border band.
///
/// Rows run along −X and columns along −Y, so the neighbour one step up in the key's first index
/// (lower X) lends its first row, the one a step down its last; likewise the second index and the
/// columns.
///
/// upstream: classic/contrib/mmap/src/TerrainBuilder.h `Spot` and TerrainBuilder.cpp
/// `TerrainBuilder::getLoopVars` (`ENTIRE`, `LEFT`, `RIGHT`, `TOP`, `BOTTOM`)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Portion {
    /// Every quad: the tile's own ADT. upstream: `ENTIRE`
    Entire,
    /// The first quad row, the ADT's high-X edge. upstream: `LEFT` (the first column of the
    /// reference's X-major grid)
    FirstRow,
    /// The last quad row, the ADT's low-X edge. upstream: `RIGHT`
    LastRow,
    /// The first quad column, the ADT's high-Y edge. upstream: `TOP`
    FirstCol,
    /// The last quad column, the ADT's low-Y edge. upstream: `BOTTOM`
    LastCol,
}

impl Portion {
    /// The four neighbours of ADT `tile` and the strip each lends it, in the reference's order.
    ///
    /// upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::loadMap` (the
    /// four-call overload: `tileX + 1, LEFT`, `tileX - 1, RIGHT`, `tileY + 1, TOP`, `tileY - 1,
    /// BOTTOM`)
    pub(crate) fn neighbours(tile: (i32, i32)) -> [((i32, i32), Self); 4] {
        let (a, b) = tile;
        [
            ((a + 1, b), Self::FirstRow),
            ((a - 1, b), Self::LastRow),
            ((a, b + 1), Self::FirstCol),
            ((a, b - 1), Self::LastCol),
        ]
    }

    /// Whether quad `(row, col)` of the ADT is in this portion.
    fn takes(self, row: usize, col: usize) -> bool {
        match self {
            Self::Entire => true,
            Self::FirstRow => row == 0,
            Self::LastRow => row == QUADS - 1,
            Self::FirstCol => col == 0,
            Self::LastCol => col == QUADS - 1,
        }
    }
}

/// Appends the `portion` of `root`'s terrain surface into `tile` (and its liquid surface). The
/// tile's own ADT ([`Portion::Entire`]) also fills the per-chunk area grid; a neighbour's strip
/// lends geometry only.
pub(crate) fn add_terrain(
    tile: &mut CollisionTile,
    root: &wow_adt::RootAdt,
    portion: Portion,
) -> Result<(), GeomError> {
    let mut chunks = Vec::with_capacity(root.mcnk_chunks.len());
    for chunk in &root.mcnk_chunks {
        let header = &chunk.header;
        let heights = match chunk.heights.as_ref() {
            // A chunk with no MCVT contributes no surface (rare; treat as absent, not an error).
            None => None,
            Some(mcvt) if mcvt.heights.len() == 145 => Some(mcvt.heights.clone()),
            Some(mcvt) => {
                return Err(GeomError::Parse {
                    kind: "ADT/MCVT",
                    detail: format!(
                        "chunk ({}, {}) has {} heights, expected 145",
                        header.index_x,
                        header.index_y,
                        mcvt.heights.len()
                    ),
                });
            }
        };
        // Fill this chunk's area id: chunk along world X = index_y, along world Y = index_x.
        if portion == Portion::Entire {
            tile.areas.set(
                header.index_y as usize,
                header.index_x as usize,
                header.area_id,
            );
        }
        let mut holes = [[false; 4]; 4];
        for (hy, row) in holes.iter_mut().enumerate() {
            for (hx, hole) in row.iter_mut().enumerate() {
                *hole = header.is_hole_low_res(hx, hy);
            }
        }
        let liquid = chunk.liquid.as_ref().and_then(|mclq| {
            if mclq.vertices.len() < 81 {
                return None;
            }
            let mut heights = [0.0; 81];
            for (slot, vertex) in heights.iter_mut().zip(&mclq.vertices) {
                *slot = vertex.height;
            }
            Some(ChunkLiquid {
                heights,
                tile_flags: mclq.tile_flags,
            })
        });
        chunks.push(ChunkSurface {
            chunk: (header.index_y as usize, header.index_x as usize),
            offset: header.position,
            heights,
            holes,
            flags: header.flags.value,
            liquid,
        });
    }
    tessellate(tile, &chunks, portion);
    Ok(())
}

/// The tile's `.map` liquid layer: the 129×129 surface lattice (invalid where no liquid is), and
/// each chunk's kind bits.
struct LiquidLayer {
    level: Vec<f32>,
    cells: [u8; CHUNKS * CHUNKS],
    /// Whether the tile has a liquid section at all (some chunk's kind is non-zero).
    present: bool,
}

/// Builds the tile's liquid layer as the reference's extractor writes it into the `.map`: per-quad
/// presence and deep bits from each `MCLQ`, kind bits from each chunk's flags, the lattice written
/// chunk by chunk (a later chunk's shared edge wins), then every lattice point of a quad with no
/// liquid, and every point outside the box around the liquid quads, made invalid.
///
/// upstream: classic/contrib/extractor/System.cpp `ConvertADT` ("Get from MCLQ chunk", "Pack liquid
/// data"), read back by classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::loadMap`
#[expect(
    clippy::indexing_slicing,
    reason = "lattice / quad / cell indices are bounded by the fixed 129/128/16 grid sizes"
)]
fn liquid_layer(chunks: &[&ChunkSurface]) -> LiquidLayer {
    let mut level = vec![INVALID_LIQUID_HEIGHT; LATTICE * LATTICE];
    let mut written = vec![false; LATTICE * LATTICE];
    let mut show = vec![false; QUADS * QUADS];
    let mut cells = [0u8; CHUNKS * CHUNKS];
    for chunk in chunks {
        let Some(liquid) = &chunk.liquid else {
            continue;
        };
        let (ci, cj) = chunk.chunk;
        let (row0, col0) = (ci * 8, cj * 8);
        let cell = &mut cells[ci * CHUNKS + cj];
        for y in 0..8 {
            for x in 0..8 {
                let flags = liquid.tile_flags[y * 8 + x];
                if flags != MCLQ_NO_LIQUID {
                    show[(row0 + y) * QUADS + col0 + x] = true;
                    if flags & MCLQ_DEEP != 0 {
                        *cell |= LIQUID_DEEP_WATER;
                    }
                }
            }
        }
        *cell |= chunk.liquid_kind();
        for y in 0..=8 {
            for x in 0..=8 {
                let at = (row0 + y) * LATTICE + col0 + x;
                level[at] = liquid.heights[y * 9 + x];
                written[at] = true;
            }
        }
    }

    // The box around the liquid quads; the lattice it stores spans one point further each way.
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (QUADS, QUADS, 0, 0);
    let mut any_shown = false;
    for y in 0..QUADS {
        for x in 0..QUADS {
            if show[y * QUADS + x] {
                any_shown = true;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
    }
    for y in 0..LATTICE {
        for x in 0..LATTICE {
            let at = y * LATTICE + x;
            let in_box =
                any_shown && (min_y..=max_y + 1).contains(&y) && (min_x..=max_x + 1).contains(&x);
            let valid = if y < QUADS && x < QUADS {
                show[y * QUADS + x]
            } else {
                written[at] && in_box
            };
            if !valid {
                level[at] = INVALID_LIQUID_HEIGHT;
            }
        }
    }
    LiquidLayer {
        level,
        cells,
        present: cells.iter().any(|&kind| kind != 0),
    }
}

/// Whether a lattice height is liquid at all.
fn valid_level(height: f32) -> bool {
    // upstream: `h != INVALID_MAP_LIQ_HEIGHT && h < INVALID_MAP_LIQ_HEIGHT_MAX`
    #[expect(
        clippy::float_cmp_const,
        reason = "the invalid height is an exact sentinel the layer writes"
    )]
    let sentinel = height == INVALID_LIQUID_HEIGHT;
    !sentinel && height < INVALID_LIQUID_HEIGHT_MAX
}

/// A terrain quad's fan as its two halves of two triangles each: the top and right triangles, then
/// the left and bottom ones.
type QuadHalves = [[[Vec3; 3]; 2]; 2];

/// The four-triangle fan of quad `(r, c)` of a chunk, wound so the surface normal points +Z (up) in
/// the server frame — required for rerecast walkable detection. Verified in the extractor test.
fn terrain_quad(
    chunk: &ChunkSurface,
    heights: &[f32],
    quad_row: usize,
    quad_col: usize,
) -> QuadHalves {
    let top_left = chunk.outer(heights, quad_row, quad_col);
    let top_right = chunk.outer(heights, quad_row, quad_col + 1);
    let bottom_left = chunk.outer(heights, quad_row + 1, quad_col);
    let bottom_right = chunk.outer(heights, quad_row + 1, quad_col + 1);
    let centre = chunk.centre(heights, quad_row, quad_col);
    [
        [
            [top_left, centre, top_right],
            [top_right, centre, bottom_right],
        ],
        [
            [bottom_left, centre, top_left],
            [bottom_right, centre, bottom_left],
        ],
    ]
}

/// The navmesh liquid of a chunk's kind bits, or `None` for no liquid; `deep` when the chunk is deep
/// water, which keeps neither surface.
fn liquid_of(kind: u8) -> (Option<NavLiquid>, bool) {
    if kind & LIQUID_DEEP_WATER != 0 {
        // "players should not be here, so logically neither should creatures"
        (None, true)
    } else if kind & (LIQUID_WATER | LIQUID_OCEAN) != 0 {
        (Some(NavLiquid::Water), false)
    } else if kind & (LIQUID_MAGMA | LIQUID_SLIME) != 0 {
        (Some(NavLiquid::MagmaSlime), false)
    } else {
        (None, false)
    }
}

/// "while extracting ADT data we are losing right-bottom vertices": a liquid triangle with one or
/// two invalid corners gives them the average of its valid ones (in `level`, as stored in `stored`);
/// with none valid it is no liquid. Returns whether the triangle is liquid.
#[expect(
    clippy::indexing_slicing,
    reason = "the corners are in-range lattice indices"
)]
fn patch_liquid_corners(stored: &[f32], level: &mut [f32], corners: &[usize; 3]) -> bool {
    let valid: Vec<f32> = corners
        .iter()
        .map(|&at| stored[at])
        .filter(|&h| valid_level(h))
        .collect();
    if valid.is_empty() {
        return false;
    }
    if valid.len() < 3 {
        #[expect(clippy::cast_precision_loss, reason = "one or two corners")]
        let average = valid.iter().sum::<f32>() / valid.len() as f32;
        for &at in corners {
            if !valid_level(level[at]) {
                level[at] = average;
            }
        }
    }
    true
}

/// Pushes the terrain triangles of every quad in `portion` and the liquid triangles the reference's
/// per-quad selection keeps there.
///
/// upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::loadMap` (the "figure
/// out which parts to keep" loop over `getLoopVars(portion)`)
#[expect(
    clippy::indexing_slicing,
    reason = "lattice / cell indices are bounded by the fixed 129/16 grid sizes"
)]
fn tessellate(tile: &mut CollisionTile, chunks: &[ChunkSurface], portion: Portion) {
    let mut ordered: Vec<&ChunkSurface> = chunks.iter().collect();
    ordered.sort_by_key(|chunk| chunk.chunk);
    let mut by_cell: [Option<&ChunkSurface>; CHUNKS * CHUNKS] = [None; CHUNKS * CHUNKS];
    for &chunk in &ordered {
        if chunk.chunk.0 < CHUNKS && chunk.chunk.1 < CHUNKS {
            by_cell[chunk.chunk.0 * CHUNKS + chunk.chunk.1] = Some(chunk);
        }
    }
    let LiquidLayer {
        mut level,
        cells,
        present,
    } = liquid_layer(&ordered);
    // The validity test reads the layer as stored; the averaging rewrites `level`.
    let stored = level.clone();

    for row in 0..QUADS {
        for col in 0..QUADS {
            if !portion.takes(row, col) {
                continue;
            }
            let Some(chunk) = by_cell[(row / 8) * CHUNKS + col / 8] else {
                continue;
            };
            let (quad_row, quad_col) = (row % 8, col % 8);
            // The quad's two halves: its top-right liquid triangle with the terrain fan's top and
            // right triangles, its bottom-left liquid triangle with the left and bottom ones.
            let lattice = |down: usize, across: usize| (row + down) * LATTICE + col + across;
            let halves = [
                [lattice(0, 0), lattice(0, 1), lattice(1, 1)],
                [lattice(0, 0), lattice(1, 1), lattice(1, 0)],
            ];
            let terrain = chunk
                .heights
                .as_deref()
                .map(|heights| terrain_quad(chunk, heights, quad_row, quad_col));
            let hole = chunk.holes[quad_row / 2][quad_col / 2];
            let (kind, deep) = if present {
                liquid_of(cells[(row / 8) * CHUNKS + col / 8])
            } else {
                (None, false)
            };

            for (half, corners) in halves.iter().enumerate() {
                let mut liquid =
                    kind.filter(|_| patch_liquid_corners(&stored, &mut level, corners));
                let terrain_half = terrain
                    .as_ref()
                    .and_then(|quad| quad.get(half))
                    .filter(|_| !deep && !hole);
                // One surface kind per quad: a liquid triangle wholly under the terrain goes.
                if let (Some(_), Some(tris)) = (liquid, terrain_half) {
                    let max_liquid = corners
                        .iter()
                        .map(|&at| level[at])
                        .fold(f32::NEG_INFINITY, f32::max);
                    let min_terrain = tris
                        .iter()
                        .flatten()
                        .map(|v| v.z)
                        .fold(f32::INFINITY, f32::min);
                    if min_terrain > max_liquid {
                        liquid = None;
                    }
                }

                if let Some(liquid) = liquid {
                    let point = |at: usize| {
                        let local_row = at / LATTICE - row + quad_row;
                        let local_col = at % LATTICE - col + quad_col;
                        let (x, y) = chunk.lattice_xy(local_row, local_col);
                        Vec3::new(x, y, level[at])
                    };
                    let [first, second, third] = corners.map(point);
                    // The lattice triangles as listed face down in the server frame; push them
                    // reversed so they face up like the terrain.
                    tile.push_liquid_triangle(first, third, second, liquid);
                }
                for &[a, b, c] in terrain_half.into_iter().flatten() {
                    tile.push_triangle(a, b, c, TriTag::TERRAIN);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ChunkLiquid, ChunkSurface, Portion, tessellate};
    use crate::{CollisionTile, NavLiquid};

    /// The `MCLQ` flags of quad `(quad_row, quad_col)` of a fixture chunk.
    type QuadFlags = fn(usize, usize) -> u8;

    /// A flat chunk at row/column `chunk` of ADT (32, 32) at height `ground`, with liquid at
    /// `surface` over every quad flagged `flags(quad_row, quad_col)` (`0x0F` = none).
    fn chunk(
        chunk: (usize, usize),
        ground: f32,
        mcnk_flags: u32,
        liquid: Option<(f32, QuadFlags)>,
    ) -> ChunkSurface {
        #[expect(clippy::cast_precision_loss, reason = "chunk indices are 0..16")]
        let offset = [
            -(chunk.0 as f32) * crate::CHUNK_SIZE,
            -(chunk.1 as f32) * crate::CHUNK_SIZE,
            ground,
        ];
        ChunkSurface {
            chunk,
            offset,
            heights: Some(vec![0.0; 145]),
            holes: [[false; 4]; 4],
            flags: mcnk_flags,
            liquid: liquid.map(|(surface, flags)| {
                let mut tile_flags = [0u8; 64];
                for (i, f) in tile_flags.iter_mut().enumerate() {
                    *f = flags(i / 8, i % 8);
                }
                ChunkLiquid {
                    heights: [surface; 81],
                    tile_flags,
                }
            }),
        }
    }

    fn build(chunks: &[ChunkSurface]) -> CollisionTile {
        let mut tile = CollisionTile::empty((32, 32));
        tessellate(&mut tile, chunks, Portion::Entire);
        tile
    }

    /// A river chunk's liquid quads over sunk ground become water triangles, and the terrain
    /// under them stays.
    /// upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::loadMap`
    #[test]
    fn river_quads_over_lower_ground_are_water() {
        let tile = build(&[chunk((0, 0), -5.0, 0x04, Some((0.0, |_, _| 0x00)))]);
        assert_eq!(tile.liquid_tris.len(), 8 * 8 * 2, "two per liquid quad");
        assert!(tile.liquid_kinds.iter().all(|&k| k == NavLiquid::Water));
        assert!(tile.liquid_tris.iter().flatten().all(|v| v.z == 0.0));
        assert_eq!(tile.tris.len(), 8 * 8 * 4, "the river bed stays");
        // Facing up, like the terrain.
        for [a, b, c] in &tile.liquid_tris {
            assert!((*b - *a).cross(*c - *a).z > 0.0);
        }
    }

    /// Only the flagged quads are liquid; the edge of the chunk's lattice borrows the average of
    /// a triangle's valid corners rather than going without.
    #[test]
    fn only_flagged_quads_carry_liquid() {
        // The left half of the chunk's quads is liquid.
        let tile = build(&[chunk(
            (0, 0),
            -5.0,
            0x04,
            Some((0.0, |_, col| if col < 4 { 0x00 } else { 0x0F })),
        )]);
        assert_eq!(tile.liquid_tris.len(), 8 * 4 * 2);
        assert!(tile.liquid_tris.iter().flatten().all(|v| v.z == 0.0));
    }

    /// Magma and slime are one nav liquid.
    #[test]
    fn magma_and_slime_are_magma_slime() {
        for flags in [0x10, 0x20] {
            let tile = build(&[chunk((0, 0), -5.0, flags, Some((0.0, |_, _| 0x00)))]);
            assert!(!tile.liquid_kinds.is_empty());
            assert!(
                tile.liquid_kinds
                    .iter()
                    .all(|&k| k == NavLiquid::MagmaSlime),
                "{flags:#x}"
            );
        }
    }

    /// Deep water keeps neither the liquid nor the terrain of its whole chunk.
    #[test]
    fn deep_water_drops_terrain_and_liquid() {
        let tile = build(&[
            chunk(
                (0, 0),
                -50.0,
                0x08,
                Some((
                    0.0,
                    |row, col| if (row, col) == (3, 3) { 0x80 } else { 0x00 },
                )),
            ),
            chunk((0, 1), 5.0, 0, None),
        ]);
        assert!(tile.liquid_tris.is_empty());
        assert_eq!(tile.tris.len(), 8 * 8 * 4, "only the dry chunk's terrain");
    }

    /// Liquid wholly under the terrain of its half-quad is dropped; the terrain stays.
    #[test]
    fn liquid_under_the_terrain_is_dropped() {
        let tile = build(&[chunk((0, 0), 5.0, 0x04, Some((0.0, |_, _| 0x00)))]);
        assert!(tile.liquid_tris.is_empty());
        assert_eq!(tile.tris.len(), 8 * 8 * 4);
    }

    /// A neighbour lends only its strip of quads along the shared edge, terrain and liquid alike:
    /// the first row or column of chunk (0, 0) is eight quads, and the last row or column of the
    /// ADT is not in that chunk at all.
    /// upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::getLoopVars`
    #[test]
    fn a_neighbour_lends_only_its_edge_strip() {
        let river = || chunk((0, 0), -5.0, 0x04, Some((0.0, |_, _| 0x00)));
        for (portion, quads) in [
            (Portion::Entire, 64),
            (Portion::FirstRow, 8),
            (Portion::FirstCol, 8),
            (Portion::LastRow, 0),
            (Portion::LastCol, 0),
        ] {
            let mut tile = CollisionTile::empty((32, 32));
            tessellate(&mut tile, &[river()], portion);
            assert_eq!(tile.tris.len(), quads * 4, "{portion:?} terrain");
            assert_eq!(tile.liquid_tris.len(), quads * 2, "{portion:?} liquid");
        }
        let mut tile = CollisionTile::empty((32, 32));
        tessellate(&mut tile, &[river()], Portion::FirstRow);
        assert!(
            tile.verts.iter().all(|v| v.x >= -crate::coords::QUAD),
            "the first row is the ADT's high-X edge"
        );
    }

    /// Each neighbour lends the strip that touches the tile: the one a step on in the key's first
    /// index (toward lower X) its first row, the one a step back its last; likewise the columns.
    /// upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::loadMap` (`tileX + 1,
    /// LEFT`, `tileX - 1, RIGHT`, `tileY + 1, TOP`, `tileY - 1, BOTTOM`)
    #[test]
    fn each_neighbour_lends_the_strip_that_touches_the_tile() {
        assert_eq!(
            Portion::neighbours((32, 40)),
            [
                ((33, 40), Portion::FirstRow),
                ((31, 40), Portion::LastRow),
                ((32, 41), Portion::FirstCol),
                ((32, 39), Portion::LastCol),
            ]
        );
    }

    /// A tile with no liquid kind anywhere has no liquid section: flagged quads alone make none.
    #[test]
    fn no_kind_no_liquid() {
        let tile = build(&[chunk((0, 0), -5.0, 0, Some((0.0, |_, _| 0x00)))]);
        assert!(tile.liquid_tris.is_empty());
    }
}
