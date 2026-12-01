//! Server-side terrain height.
//!
//! upstream: classic/contrib/extractor/System.cpp (`ConvertADT`) + classic/src/game/Maps/GridMap.cpp
//! (`GridMap::getHeightFromFloat`)
//!
//! The client stores terrain as ADT tiles whose `MCNK`/`MCVT` chunks hold a 9×9 + 8×8 height grid per
//! 33⅓-yard cell. `bin/extractor maps` flattens each ADT into the same two grids cmangos's extractor
//! produces — `V9` (129×129 outer vertices) and `V8` (128×128 cell centres) — and writes them as a
//! compact per-tile `.map` artifact. At runtime a map task loads the tiles it needs through
//! [`HeightMap`] and answers ground-Z queries with [`HeightMap::height_at`], using the exact
//! triangle interpolation the cmangos server uses so results match the reference byte-for-byte.
//!
//! Tiles also carry the per-cell area ids (`MCNK.areaid`, 16×16) and the vanilla `MCLQ` liquid
//! layer (per-subcell presence, per-cell kind, and the 129×129 surface heights) — exploration
//! and fishing read those through [`HeightMap::area_at`] and [`HeightMap::liquid_at`]. Holes are
//! still not modelled (ground movement only needs terrain Z).

#![warn(missing_docs)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// One ADT tile spans this many yards on a side (`SIZE_OF_GRIDS`, `1600 / 3`).
const TILE_SIZE: f32 = 533.333_3;
/// Cells per tile axis in the dense grid (`MAP_RESOLUTION`); `V8` is this wide, `V9` one more.
const MAP_RESOLUTION: i32 = 128;
/// Side length of the `V9` outer-vertex grid (one more than the cell count).
const V9_SIDE: usize = 129;
/// Side length of the `V8` cell-centre grid.
const V8_SIDE: usize = 128;
/// Number of `f32`s in a tile's `V9` grid.
const V9_LEN: usize = V9_SIDE * V9_SIDE;
/// Number of `f32`s in a tile's `V8` grid.
const V8_LEN: usize = V8_SIDE * V8_SIDE;
/// Magic at the head of a `.map` height artifact (Mangos Height Tile, version 1: heights only).
const MAGIC_V1: [u8; 4] = *b"MHT1";
/// Version 2 adds the per-cell area ids and the liquid layer.
const MAGIC: [u8; 4] = *b"MHT2";
/// Cells per tile axis in the MCNK grid (areas and liquid kinds are per cell).
const CELL_SIDE: usize = 16;
/// Number of per-cell entries (area ids, liquid kinds).
const CELL_LEN: usize = CELL_SIDE * CELL_SIDE;
/// Bytes in the per-subcell liquid presence bitset (128×128 bits).
const LIQUID_SHOW_LEN: usize = V8_LEN / 8;

// `MAP_LIQUID_TYPE_*` kind bits, matching the cmangos map format.
/// River/lake water.
pub const LIQUID_WATER: u8 = 0x01;
/// Ocean.
pub const LIQUID_OCEAN: u8 = 0x02;
/// Magma (lava).
pub const LIQUID_MAGMA: u8 = 0x04;
/// Slime (e.g. Undercity, the Sludge Fields) — distinct from magma. upstream:
/// `MAP_LIQUID_TYPE_SLIME`.
pub const LIQUID_SLIME: u8 = 0x08;
/// Deep ("dark") water.
pub const LIQUID_DARK: u8 = 0x10;

/// Where a probe sits relative to a liquid surface. upstream: `GridMapLiquidStatus`
/// (`LIQUID_MAP_ABOVE_WATER`/`WATER_WALK`/`IN_WATER`/`UNDER_WATER`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiquidState {
    /// The probe is clear above the surface.
    Above,
    /// The probe is at the surface (water-walking band, within 1 yard below).
    WalkOn,
    /// The probe is in the liquid but its eyes are above the surface.
    In,
    /// The probe is fully submerged (surface more than a collision height above it).
    Under,
}

/// A probe's relationship to the liquid at its position. upstream: `GridMapLiquidData` plus the
/// returned `GridMapLiquidStatus`.
#[derive(Debug, Clone, Copy)]
pub struct LiquidStatus {
    /// The `LIQUID_*` kind bits of the liquid.
    pub kind: u8,
    /// The liquid surface height.
    pub surface: f32,
    /// The ground height beneath the probe.
    pub ground: f32,
    /// Where the probe sits relative to the surface.
    pub state: LiquidState,
    /// The `LiquidType.dbc` entry of the liquid, or `0` where the source names none. A WMO liquid
    /// (`MLIQ`) carries its entry; the `.map` grid stores only kind bits, and the ADT liquids it was
    /// built from (entries 1-3: water, ocean, magma) carry no `SpellId`, so `0` answers every
    /// question asked of them. upstream: `GridMapLiquidData::entry`.
    pub entry: u32,
}

/// The v2 body length: both height grids, area ids, liquid kinds, presence bits, and
/// liquid heights.
const fn body_v2_len() -> usize {
    (V9_LEN + V8_LEN) * 4 + CELL_LEN * 4 + CELL_LEN + LIQUID_SHOW_LEN + V9_LEN * 4
}

/// An error reading a `.map` height tile.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The file could not be read.
    #[error("reading height tile {path}")]
    Io {
        /// The tile path.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The file did not start with the expected [`MAGIC`].
    #[error("{path} is not a height tile (bad magic)")]
    BadMagic {
        /// The tile path.
        path: PathBuf,
    },
    /// The file's body was not the expected `V9 + V8` length.
    #[error("{path} has wrong size: expected {expected} height bytes, found {found}")]
    BadSize {
        /// The tile path.
        path: PathBuf,
        /// Expected number of height bytes.
        expected: usize,
        /// Actual number of height bytes.
        found: usize,
    },
}

/// The height grids for one ADT tile: `V9` outer vertices (129×129) and `V8` cell centres (128×128),
/// both row-major with the first index running along world X (matching cmangos's `GridMap`).
#[derive(Debug, Clone)]
pub struct HeightTile {
    v9: Vec<f32>,
    v8: Vec<f32>,
    /// `AreaTable.dbc` id per 16×16 MCNK cell (0 = unknown).
    areas: Vec<u32>,
    /// `LIQUID_*` kind bits per 16×16 cell (0 = no liquid).
    liquid_kinds: Vec<u8>,
    /// Per-subcell liquid presence, one bit per 128×128 cell (the MCLQ tile flags).
    liquid_show: Vec<u8>,
    /// Liquid surface heights on the 129×129 vertex grid (only meaningful where shown).
    liquid_height: Vec<f32>,
}

/// The liquid layer of one tile, produced by the extractor alongside the height grids.
#[derive(Debug, Clone)]
pub struct LiquidGrids {
    /// `LIQUID_*` kind bits per 16×16 cell.
    pub kinds: Vec<u8>,
    /// Per-subcell presence bitset (128×128 bits, row-major, bit = `row * 128 + col`).
    pub show: Vec<u8>,
    /// Surface heights on the 129×129 vertex grid.
    pub heights: Vec<f32>,
}

impl HeightTile {
    /// Builds a tile from its grids.
    ///
    /// # Errors
    /// Returns [`Error::BadSize`] if any grid has the wrong length.
    pub fn from_grids(
        v9: Vec<f32>,
        v8: Vec<f32>,
        areas: Vec<u32>,
        liquid: LiquidGrids,
    ) -> Result<Self, Error> {
        if v9.len() != V9_LEN
            || v8.len() != V8_LEN
            || areas.len() != CELL_LEN
            || liquid.kinds.len() != CELL_LEN
            || liquid.show.len() != LIQUID_SHOW_LEN
            || liquid.heights.len() != V9_LEN
        {
            return Err(Error::BadSize {
                path: PathBuf::new(),
                expected: V9_LEN + V8_LEN,
                found: v9.len() + v8.len(),
            });
        }
        Ok(Self {
            v9,
            v8,
            areas,
            liquid_kinds: liquid.kinds,
            liquid_show: liquid.show,
            liquid_height: liquid.heights,
        })
    }

    /// Serialises the tile: `MAGIC`, `V9`, `V8`, the 16×16 area ids, the 16×16 liquid kinds,
    /// the liquid presence bitset, and the 129×129 liquid heights.
    ///
    /// # Errors
    /// Propagates any write error from `w`.
    pub fn write<W: Write>(&self, mut w: W) -> std::io::Result<()> {
        w.write_all(&MAGIC)?;
        let mut buf = Vec::with_capacity(body_v2_len());
        for h in self.v9.iter().chain(&self.v8) {
            buf.extend_from_slice(&h.to_le_bytes());
        }
        for area in &self.areas {
            buf.extend_from_slice(&area.to_le_bytes());
        }
        buf.extend_from_slice(&self.liquid_kinds);
        buf.extend_from_slice(&self.liquid_show);
        for h in &self.liquid_height {
            buf.extend_from_slice(&h.to_le_bytes());
        }
        w.write_all(&buf)
    }

    /// Reads a tile previously written by [`HeightTile::write`].
    ///
    /// # Errors
    /// Returns [`Error`] if the stream is unreadable, lacks the magic, or is the wrong length. `path`
    /// is only used to label errors.
    ///
    /// # Panics
    /// Does not panic: `body` is validated to be `(V9_LEN + V8_LEN) * 4` bytes — an exact multiple of
    /// four — so every `chunks_exact(4)` slice converts to `[u8; 4]`.
    pub fn read<R: Read>(mut r: R, path: &Path) -> Result<Self, Error> {
        let io = |source| Error::Io {
            path: path.to_path_buf(),
            source,
        };
        let mut magic = [0u8; 4];
        r.read_exact(&mut magic).map_err(io)?;
        let v2 = magic == MAGIC;
        if !v2 && magic != MAGIC_V1 {
            return Err(Error::BadMagic {
                path: path.to_path_buf(),
            });
        }
        let mut body = Vec::new();
        r.read_to_end(&mut body).map_err(io)?;
        let expected = if v2 {
            body_v2_len()
        } else {
            (V9_LEN + V8_LEN) * 4
        };
        if body.len() != expected {
            return Err(Error::BadSize {
                path: path.to_path_buf(),
                expected,
                found: body.len(),
            });
        }
        let f32s = |bytes: &[u8]| -> Vec<f32> {
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect()
        };
        let heights_len = (V9_LEN + V8_LEN) * 4;
        let heights = f32s(body.get(..heights_len).unwrap_or_default());
        let (v9, v8) = heights.split_at(V9_LEN);
        // A v1 tile (no area/liquid block) degrades to "no area, no liquid".
        let (areas, liquid_kinds, liquid_show, liquid_height) = if v2 {
            let rest = body.get(heights_len..).unwrap_or_default();
            let (area_bytes, rest) = rest.split_at(CELL_LEN * 4);
            let (kind_bytes, rest) = rest.split_at(CELL_LEN);
            let (show_bytes, height_bytes) = rest.split_at(LIQUID_SHOW_LEN);
            let areas: Vec<u32> = area_bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes(*c))
                .collect();
            (
                areas,
                kind_bytes.to_vec(),
                show_bytes.to_vec(),
                f32s(height_bytes),
            )
        } else {
            (
                vec![0; CELL_LEN],
                vec![0; CELL_LEN],
                vec![0; LIQUID_SHOW_LEN],
                vec![0.0; V9_LEN],
            )
        };
        Ok(Self {
            v9: v9.to_vec(),
            v8: v8.to_vec(),
            areas,
            liquid_kinds,
            liquid_show,
            liquid_height,
        })
    }

    /// The area id of the MCNK cell containing grid cell (`x_int`, `y_int`).
    fn area(&self, x_int: usize, y_int: usize) -> u32 {
        self.areas
            .get((x_int / 8) * CELL_SIDE + y_int / 8)
            .copied()
            .unwrap_or(0)
    }

    /// The liquid surface and kind over grid cell (`x_int`, `y_int`), if any.
    fn liquid(&self, x_int: usize, y_int: usize) -> Option<(f32, u8)> {
        let bit = x_int * V8_SIDE + y_int;
        let shown = self
            .liquid_show
            .get(bit / 8)
            .is_some_and(|byte| byte & (1 << (bit % 8)) != 0);
        if !shown {
            return None;
        }
        let kind = self
            .liquid_kinds
            .get((x_int / 8) * CELL_SIDE + y_int / 8)
            .copied()
            .unwrap_or(0);
        let level = self
            .liquid_height
            .get(x_int * V9_SIDE + y_int)
            .copied()
            .unwrap_or(0.0);
        Some((level, kind))
    }

    /// Interpolates the ground height within cell (`x_int`, `y_int`) at fractional offset
    /// (`fx`, `fy`) ∈ \[0, 1).
    ///
    /// Ported verbatim from cmangos `GridMap::getHeightFromFloat`: the cell is split into four
    /// triangles around the centre vertex `V8`, the containing triangle is selected from the
    /// fractional offsets, and the height is the plane through its three corners.
    // Indices are bounded by construction: x_int, y_int < 128, so x_int+1, y_int+1 <= 128 < 129; the
    // largest V9 index is 128*129+128 < V9_LEN and the largest V8 index is 127*128+127 < V8_LEN.
    #[expect(clippy::indexing_slicing)]
    fn interpolated_height(&self, x_int: usize, y_int: usize, fx: f32, fy: f32) -> f32 {
        let v9 = |row: usize, col: usize| self.v9[row * V9_SIDE + col];
        let v8 = |row: usize, col: usize| self.v8[row * V8_SIDE + col];
        let center = 2.0 * v8(x_int, y_int);
        let (a, b, c) = if fx + fy < 1.0 {
            if fx > fy {
                let (h1, h2) = (v9(x_int, y_int), v9(x_int + 1, y_int));
                (h2 - h1, center - h1 - h2, h1)
            } else {
                let (h1, h3) = (v9(x_int, y_int), v9(x_int, y_int + 1));
                (center - h1 - h3, h3 - h1, h1)
            }
        } else if fx > fy {
            let (h2, h4) = (v9(x_int + 1, y_int), v9(x_int + 1, y_int + 1));
            (h2 + h4 - center, h4 - h2, center - h4)
        } else {
            let (h3, h4) = (v9(x_int, y_int + 1), v9(x_int + 1, y_int + 1));
            (h4 - h3, h3 + h4 - center, center - h4)
        };
        a * fx + b * fy + c
    }
}

/// Where a world (x, y) falls in the tile grid: which `.map` tile, which cell, and the fractional
/// offset inside that cell.
struct Located {
    /// First number in the tile filename (`GY_tile`, derived from world Y).
    file_a: u8,
    /// Second number in the tile filename (`GX_tile`, derived from world X).
    file_b: u8,
    /// Cell index along world X within the tile (the `V9`/`V8` first index).
    x_int: usize,
    /// Cell index along world Y within the tile.
    y_int: usize,
    /// Fractional offset within the cell along world X.
    fx: f32,
    /// Fractional offset within the cell along world Y.
    fy: f32,
}

/// Maps a world (x, y) to its tile and cell, or `None` if it lies outside the 64×64 tile map.
///
/// upstream: the `MAP_RESOLUTION * (32 - coord / SIZE_OF_GRIDS)` mapping in `GridMap::getHeightFromFloat`.
// Casts are bounded: gx, gy are clamped to [0, 128*64) so the i32/u8/usize conversions cannot
// truncate or lose sign; the tile divisions land in 0..64 and the cell masks in 0..128.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn locate(world_x: f32, world_y: f32) -> Option<Located> {
    let span = (MAP_RESOLUTION * 64) as f32;
    let gx = MAP_RESOLUTION as f32 * (32.0 - world_x / TILE_SIZE);
    let gy = MAP_RESOLUTION as f32 * (32.0 - world_y / TILE_SIZE);
    if !(0.0..span).contains(&gx) || !(0.0..span).contains(&gy) {
        return None;
    }
    let (gxi, gyi) = (gx.floor(), gy.floor());
    let (fx, fy) = (gx - gxi, gy - gyi);
    let (gxi, gyi) = (gxi as i32, gyi as i32);
    Some(Located {
        file_a: (gyi / MAP_RESOLUTION) as u8,
        file_b: (gxi / MAP_RESOLUTION) as u8,
        x_int: (gxi & (MAP_RESOLUTION - 1)) as usize,
        y_int: (gyi & (MAP_RESOLUTION - 1)) as usize,
        fx,
        fy,
    })
}

/// The tile a world `(x, y)` falls in, as the `(a, b)` pair naming its `.map` artifact, or `None`
/// off the 64×64 tile map.
///
/// The reference reaches the same pair by mirroring an `NGrid` coordinate
/// (`(MAX_NUMBER_OF_GRIDS - 1) - grid_x`) because its grid index and its terrain index run in
/// opposite directions; exposing the world-coordinate mapping instead means a caller holding a
/// grid never has to re-derive that mirror.
///
/// upstream: the `32 - x / SIZE_OF_GRIDS` pair in classic/src/game/Maps/GridMap.cpp
/// `TerrainInfo::GetGrid`
#[must_use]
pub fn tile_of(x: f32, y: f32) -> Option<(u8, u8)> {
    locate(x, y).map(|loc| (loc.file_a, loc.file_b))
}

/// How often the unreferenced-tile collector runs.
///
/// upstream: `const uint32 iCleanUpInterval = 60;` in classic/src/game/Maps/GridMap.cpp
/// `TerrainInfo::TerrainInfo`
const CLEAN_UP_INTERVAL: std::time::Duration = std::time::Duration::from_mins(1);

/// One cached tile: the loaded data (or the memory that the file was missing) and how many grids
/// hold it resident.
///
/// upstream: the `m_GridMaps` / `m_GridMapsLoadAttempted` / `m_GridRef` triple of
/// classic/src/game/Maps/GridMap.h `TerrainInfo`
#[derive(Debug)]
struct Cached {
    /// The tile, or `None` when the file was missing — the reference's null `GridMap*` with
    /// `m_GridMapsLoadAttempted` set, which is what stops a missing tile being retried.
    tile: Option<HeightTile>,
    /// How many grids reference this tile. upstream: `TerrainInfo::m_GridRef`.
    refs: u16,
}

/// A lazily-loaded set of height tiles for one map.
///
/// Construct with [`HeightMap::new`] pointing at the extractor's output, then call
/// [`HeightMap::height_at`]. Tiles are read from disk on first touch and cached; a missing tile is
/// remembered as absent so it is not retried. Intended to be owned by a single map task (no sharing),
/// hence the `&mut self` query.
///
/// **Residency.** A tile is ~200 KiB, and a query for any point on the map pulls one in, so the
/// cache is not left to grow without bound: [`HeightMap::load`] pins the tile a created grid covers,
/// [`HeightMap::unload`] releases it, and [`HeightMap::clean_up_grids`] — driven from the map tick —
/// drops every loaded-but-unreferenced tile once a minute. A tile that only a query ever touched is
/// therefore reclaimed; one a grid holds stays until that grid unloads.
///
/// upstream: classic/src/game/Maps/GridMap.h `TerrainInfo`
#[derive(Debug)]
pub struct HeightMap {
    dir: PathBuf,
    cache: HashMap<(u8, u8), Cached>,
    /// Time accumulated toward the next [`HeightMap::clean_up_grids`] sweep.
    /// upstream: `TerrainInfo::i_timer`, a `ShortIntervalTimer` that counts *up* to its interval.
    clean_up_elapsed: std::time::Duration,
}

impl HeightMap {
    /// Creates a height map reading tiles from `<maps_root>/<map_id>/<a>_<b>.map`.
    #[must_use]
    pub fn new(maps_root: impl AsRef<Path>, map_id: u32) -> Self {
        Self {
            dir: maps_root.as_ref().join(map_id.to_string()),
            cache: HashMap::new(),
            // The reference starts the collector's clock at `urand(20, 40)` seconds purely so that
            // every map's sweep does not land on the same tick; deriving the same 20–40 s spread
            // from the map id staggers them identically and keeps a map task reproducible.
            // upstream: `i_timer.SetCurrent(iRandomStart * 1000)` with `iRandomStart = urand(20, 40)`.
            clean_up_elapsed: std::time::Duration::from_secs(20 + u64::from(map_id % 21)),
        }
    }

    /// Pins the tile at `(a, b)` — the `.map` artifact a newly created grid covers — loading it if
    /// it is not resident yet. Returns whether the tile has data (`false` for a tile that was never
    /// extracted, which is still counted so the miss is not retried).
    ///
    /// upstream: classic/src/game/Maps/GridMap.cpp `TerrainInfo::Load` (`RefGrid` then
    /// `LoadMapAndVMap` when absent), called from `Map::EnsureGridCreated`
    pub fn load(&mut self, a: u8, b: u8) -> bool {
        let dir = &self.dir;
        let entry = self.cache.entry((a, b)).or_insert_with(|| Cached {
            tile: load_tile(dir, a, b),
            refs: 0,
        });
        // The reference's counter is an `int16` it lets grow unchecked; saturating can only ever
        // keep a tile resident that the reference might have freed, never the other way round.
        entry.refs = entry.refs.saturating_add(1);
        entry.tile.is_some()
    }

    /// Releases one pin on the tile at `(a, b)`. The tile is not freed here — the next
    /// [`HeightMap::clean_up_grids`] sweep collects it once nothing references it, which is what
    /// stops a grid that unloads and reloads from re-reading the file every time.
    ///
    /// upstream: classic/src/game/Maps/GridMap.cpp `TerrainInfo::Unload` (`UnrefGrid`), called from
    /// `Map::UnloadGrid`
    pub fn unload(&mut self, a: u8, b: u8) {
        // The reference unrefs only when a `GridMap*` is actually present, and its `UnrefGrid`
        // floors at zero; both are needed so a stray unload cannot drive the count negative.
        if let Some(entry) = self.cache.get_mut(&(a, b))
            && entry.tile.is_some()
        {
            entry.refs = entry.refs.saturating_sub(1);
        }
    }

    /// Advances the collector by `diff` and, once a minute, frees every loaded tile nothing
    /// references. Returns how many tiles this call freed.
    ///
    /// A tile whose file was missing is *not* freed: the reference only collects entries with a
    /// live `GridMap*`, so the "this tile was never extracted" memory survives and the miss is
    /// never re-read from disk.
    ///
    /// upstream: classic/src/game/Maps/GridMap.cpp `TerrainInfo::CleanUpGrids`, driven by
    /// `TerrainManager::Update`
    pub fn clean_up_grids(&mut self, diff: std::time::Duration) -> usize {
        self.clean_up_elapsed = self.clean_up_elapsed.saturating_add(diff);
        if self.clean_up_elapsed < CLEAN_UP_INTERVAL {
            return 0;
        }
        let before = self.cache.len();
        self.cache
            .retain(|_, entry| entry.refs != 0 || entry.tile.is_none());
        // `ShortIntervalTimer::Reset` subtracts one interval rather than zeroing, so a long tick
        // does not lose the overshoot.
        self.clean_up_elapsed -= CLEAN_UP_INTERVAL;
        before - self.cache.len()
    }

    /// How many tiles are resident (loaded data held in the cache). Absent tiles — remembered
    /// misses — do not count.
    #[must_use]
    pub fn resident_tiles(&self) -> usize {
        self.cache
            .values()
            .filter(|entry| entry.tile.is_some())
            .count()
    }

    /// How many grids currently pin the tile at `(a, b)`. upstream: `TerrainInfo::m_GridRef`.
    #[must_use]
    pub fn tile_refs(&self, a: u8, b: u8) -> u16 {
        self.cache.get(&(a, b)).map_or(0, |entry| entry.refs)
    }

    /// The interpolated ground height at world (x, y), or `None` if the position is off the map or
    /// its tile has not been extracted.
    pub fn height_at(&mut self, x: f32, y: f32) -> Option<f32> {
        let loc = locate(x, y)?;
        let tile = self.tile(loc.file_a, loc.file_b)?;
        Some(tile.interpolated_height(loc.x_int, loc.y_int, loc.fx, loc.fy))
    }

    /// [`height_at`](Self::height_at) over ALREADY-RESIDENT tiles only — it never loads a tile, so
    /// it needs only `&self`. `None` also when the tile is not yet cached. For callers holding a
    /// shared borrow (the off-thread movement planner).
    #[must_use]
    pub fn height_at_resident(&self, x: f32, y: f32) -> Option<f32> {
        let loc = locate(x, y)?;
        let tile = self.cache.get(&(loc.file_a, loc.file_b))?.tile.as_ref()?;
        Some(tile.interpolated_height(loc.x_int, loc.y_int, loc.fx, loc.fy))
    }

    /// The `AreaTable.dbc` area id at world (x, y), or `None` when off-map/unknown.
    ///
    /// upstream: `GridMap::getArea` (the map files' per-cell area grid).
    pub fn area_at(&mut self, x: f32, y: f32) -> Option<u32> {
        let loc = locate(x, y)?;
        let tile = self.tile(loc.file_a, loc.file_b)?;
        let area = tile.area(loc.x_int, loc.y_int);
        (area != 0).then_some(area)
    }

    /// The terrain area id under `(x, y)` using only ALREADY-RESIDENT tiles — like
    /// [`area_at`](Self::area_at) but it never loads a tile, so it needs only `&self`.
    /// `None` off-map or when the tile is not yet cached. For callers holding a shared
    /// borrow (a server-side bot's `World` area read).
    #[must_use]
    pub fn area_at_resident(&self, x: f32, y: f32) -> Option<u32> {
        let loc = locate(x, y)?;
        let tile = self.cache.get(&(loc.file_a, loc.file_b))?.tile.as_ref()?;
        let area = tile.area(loc.x_int, loc.y_int);
        (area != 0).then_some(area)
    }

    /// The liquid surface height and `LIQUID_*` kind at world (x, y), or `None` where dry.
    ///
    /// upstream: `GridMap::getLiquidLevel`/`getTerrainType` over the MCLQ-derived grids.
    pub fn liquid_at(&mut self, x: f32, y: f32) -> Option<(f32, u8)> {
        let loc = locate(x, y)?;
        let tile = self.tile(loc.file_a, loc.file_b)?;
        tile.liquid(loc.x_int, loc.y_int)
    }

    /// Classifies a probe point (x, y, z) against the liquid surface: its kind, the surface and
    /// ground heights, and whether the probe is above / walking on / in / under the liquid. Returns
    /// `None` where there is no liquid the probe touches (off-map, dry cell, or the probe is well
    /// below the ground). `collision_height` is the probe's eye height — the surface must rise more
    /// than that above the probe to count as submerged.
    ///
    /// upstream: `GridMap::getLiquidStatus` (the geometric branch; the `.map` stores the kind bits
    /// directly, so the DBC `LiquidType` override has nothing to override and the entry is `0`).
    pub fn liquid_status(
        &mut self,
        x: f32,
        y: f32,
        z: f32,
        collision_height: f32,
    ) -> Option<LiquidStatus> {
        let loc = locate(x, y)?;
        let tile = self.tile(loc.file_a, loc.file_b)?;
        tile_liquid_status(tile, &loc, z, collision_height)
    }

    /// [`liquid_status`](Self::liquid_status) over ALREADY-RESIDENT tiles only — it never loads a
    /// tile, so it needs only `&self`. `None` also when the tile is not yet cached. For callers
    /// holding a shared borrow (a bot's read-only decide pass).
    #[must_use]
    pub fn liquid_status_resident(
        &self,
        x: f32,
        y: f32,
        z: f32,
        collision_height: f32,
    ) -> Option<LiquidStatus> {
        let loc = locate(x, y)?;
        let tile = self.cache.get(&(loc.file_a, loc.file_b))?.tile.as_ref()?;
        tile_liquid_status(tile, &loc, z, collision_height)
    }

    /// Returns the tile (a, b), loading and caching it on first touch.
    fn tile(&mut self, a: u8, b: u8) -> Option<&HeightTile> {
        let dir = &self.dir;
        self.cache
            .entry((a, b))
            .or_insert_with(|| Cached {
                tile: load_tile(dir, a, b),
                refs: 0,
            })
            .tile
            .as_ref()
    }
}

/// The liquid status of a probe at height `z` over the located cell of `tile`: the shared body of
/// [`HeightMap::liquid_status`] and [`HeightMap::liquid_status_resident`].
///
/// upstream: `GridMap::getLiquidStatus`
fn tile_liquid_status(
    tile: &HeightTile,
    loc: &Located,
    z: f32,
    collision_height: f32,
) -> Option<LiquidStatus> {
    let (surface, kind) = tile.liquid(loc.x_int, loc.y_int)?;
    let ground = tile.interpolated_height(loc.x_int, loc.y_int, loc.fx, loc.fy);
    let state = classify_liquid(surface, ground, z, collision_height)?;
    Some(LiquidStatus {
        kind,
        surface,
        ground,
        state,
        entry: 0,
    })
}

/// Classifies a probe `z` against a liquid `surface` and `ground` height, returning where the probe
/// sits or `None` for no water. upstream: the height/delta branch of `GridMap::getLiquidStatus`.
fn classify_liquid(
    surface: f32,
    ground: f32,
    z: f32,
    collision_height: f32,
) -> Option<LiquidState> {
    // No water if the surface is below ground, or the probe is well under the ground. upstream:
    // `liquid_level < ground_level || z < ground_level - 2`.
    if surface < ground || z < ground - 2.0 {
        return None;
    }
    let delta = surface - z;
    Some(if delta > collision_height {
        LiquidState::Under
    } else if delta > 0.0 {
        LiquidState::In
    } else if delta > -1.0 {
        LiquidState::WalkOn
    } else {
        LiquidState::Above
    })
}

/// Tiles per map axis (the 64×64 ADT grid).
const TILES_PER_AXIS: usize = 64;

/// One tile's per-cell area ids, as [`AreaGrid`] holds them.
type TileAreas = Box<[u32; CELL_LEN]>;

/// The area ids of one map's terrain, readable from any thread through a shared borrow.
///
/// [`HeightMap`] is one map task's own: it needs `&mut self` and holds the whole tile. A caller off
/// the map tasks — the bot population planner and the travel index, which must know whose land a
/// spot is before a bot is ever put there — needs only the 16×16 area grid of each tile. This reads
/// just that block of a tile's `.map` file on first touch and keeps it (1 KiB a tile) in a per-tile
/// [`OnceLock`](std::sync::OnceLock), so the map is shared without a lock and a tile is never read
/// twice. A tile that is absent or unreadable is remembered as having no areas.
///
/// The answer is the terrain grid's alone — the WMO override the map task applies
/// (`World::area_at`) is not here, so the inside of a city building reads as the zone around it.
/// That is the same ZONE, which is what the faction of a place is a property of.
///
/// upstream: classic/src/game/Maps/GridMap.cpp `GridMap::getArea`
#[derive(Debug)]
pub struct AreaGrid {
    dir: PathBuf,
    tiles: Box<[std::sync::OnceLock<Option<TileAreas>>]>,
}

impl AreaGrid {
    /// An area grid reading tiles from `<maps_root>/<map_id>/<a>_<b>.map`.
    #[must_use]
    pub fn new(maps_root: impl AsRef<Path>, map_id: u32) -> Self {
        Self {
            dir: maps_root.as_ref().join(map_id.to_string()),
            tiles: (0..TILES_PER_AXIS * TILES_PER_AXIS)
                .map(|_| std::sync::OnceLock::new())
                .collect(),
        }
    }

    /// The `AreaTable.dbc` area id at world (x, y), or `None` off the map, on an unextracted tile, or
    /// in a cell with no area. Same cell as [`HeightMap::area_at`].
    #[must_use]
    pub fn area_at(&self, x: f32, y: f32) -> Option<u32> {
        let loc = locate(x, y)?;
        let slot = self
            .tiles
            .get(usize::from(loc.file_a) * TILES_PER_AXIS + usize::from(loc.file_b))?;
        let areas = slot
            .get_or_init(|| load_tile_areas(&self.dir, loc.file_a, loc.file_b))
            .as_ref()?;
        let area = *areas.get((loc.x_int / 8) * CELL_SIDE + loc.y_int / 8)?;
        (area != 0).then_some(area)
    }
}

/// Reads only the 16×16 area block of `<dir>/<a>_<b>.map`; `None` (logged unless simply absent) when
/// the tile is missing, a heights-only v1 tile, or malformed.
fn load_tile_areas(dir: &Path, a: u8, b: u8) -> Option<TileAreas> {
    let path = dir.join(format!("{a}_{b}.map"));
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "opening height tile for its areas");
            return None;
        }
    };
    match read_tile_areas(file) {
        Ok(areas) => areas,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "reading height tile areas");
            None
        }
    }
}

/// The area block of a `.map` stream laid out as [`HeightTile::write`] writes it: the magic, the
/// heights (skipped), then the 16×16 area ids. `Ok(None)` for a v1 tile, which has no areas.
fn read_tile_areas<R: Read + std::io::Seek>(mut r: R) -> std::io::Result<Option<TileAreas>> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)?;
    if magic != MAGIC {
        return Ok(None);
    }
    let heights = u64::try_from((V9_LEN + V8_LEN) * 4).unwrap_or(u64::MAX);
    r.seek(std::io::SeekFrom::Current(
        i64::try_from(heights).unwrap_or(i64::MAX),
    ))?;
    let mut bytes = [0u8; CELL_LEN * 4];
    r.read_exact(&mut bytes)?;
    let mut areas = Box::new([0u32; CELL_LEN]);
    for (slot, chunk) in areas.iter_mut().zip(bytes.as_chunks::<4>().0) {
        *slot = u32::from_le_bytes(*chunk);
    }
    Ok(Some(areas))
}

/// Reads `<dir>/<a>_<b>.map`, returning `None` (and logging) if it is absent or malformed.
fn load_tile(dir: &Path, a: u8, b: u8) -> Option<HeightTile> {
    let path = dir.join(format!("{a}_{b}.map"));
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "opening height tile");
            return None;
        }
    };
    match HeightTile::read(std::io::BufReader::new(file), &path) {
        Ok(tile) => Some(tile),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "reading height tile");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty liquid layer for height-only fixtures.
    fn empty_liquid() -> LiquidGrids {
        LiquidGrids {
            kinds: vec![0; CELL_LEN],
            show: vec![0; LIQUID_SHOW_LEN],
            heights: vec![0.0; V9_LEN],
        }
    }

    #[test]
    fn the_human_start_resolves_to_the_elwynn_tile() {
        // Arrange: the Human spawn point on map 0.
        let (x, y) = (-8949.95, -132.493);

        // Act
        let loc = locate(x, y).expect("the human start is on the map");

        // Assert: Azeroth_32_48.adt, cell (99, 31) along (X, Y).
        assert_eq!((loc.file_a, loc.file_b), (32, 48));
        assert_eq!((loc.x_int, loc.y_int), (99, 31));
    }

    /// The v2 grids against known ground truth: the Human start sits in Northshire Abbey
    /// (area 9), Elwynn Forest is area 12, Stormwind City 1519, and the Elwynn region holds
    /// plenty of ADT liquid (rivers and lakes; city canal water lives in WMOs and is absent).
    #[test]
    #[ignore = "requires extracted .map tiles (set MANGOS_MAPS_DIR)"]
    fn areas_and_liquid_read_from_v2_tiles() {
        // Arrange
        let dir = std::env::var("MANGOS_MAPS_DIR")
            .expect("set MANGOS_MAPS_DIR to a directory of extracted .map tiles");
        let mut map = HeightMap::new(&dir, 0);

        // Act / Assert: areas.
        assert_eq!(map.area_at(-8949.95, -132.493), Some(9), "Northshire Abbey");
        assert_eq!(map.area_at(-9247.0, 60.0), Some(12), "Elwynn Forest");
        assert_eq!(map.area_at(-8670.0, 595.0), Some(1519), "Stormwind City");

        // Act / Assert: the greater Elwynn box holds river/lake liquid.
        let mut wet = 0;
        for ix in 0..200 {
            for iy in 0..200 {
                #[expect(clippy::cast_precision_loss)]
                let (x, y) = (-10000.0 + ix as f32 * 15.0, -1500.0 + iy as f32 * 15.0);
                if let Some((level, kind)) = map.liquid_at(x, y) {
                    assert!(level.is_finite());
                    assert!(kind != 0);
                    wet += 1;
                }
            }
        }
        assert!(wet > 1000, "Elwynn holds liquid; found {wet} wet samples");
    }

    /// Verifies the whole pipeline against a known-good height. The Human start position on map 0
    /// sits on the ground at Z ≈ 83.53 (cmangos `playercreateinfo`). Point `MANGOS_MAPS_DIR` at the
    /// output of `cargo run -p extractor -- maps --client <client> --out <dir> --map 0` and run with
    /// `cargo nextest run -p terrain --run-ignored all`.
    #[test]
    #[ignore = "requires extracted .map tiles (set MANGOS_MAPS_DIR)"]
    fn the_human_start_sits_on_the_ground() {
        // Arrange
        let dir = std::env::var("MANGOS_MAPS_DIR")
            .expect("set MANGOS_MAPS_DIR to a directory of extracted .map tiles");
        let mut map = HeightMap::new(&dir, 0);

        // Act
        let z = map
            .height_at(-8949.95, -132.493)
            .expect("the human start tile is extracted");

        // Assert: within a quarter-yard of the documented spawn ground height.
        assert!(
            (z - 83.53).abs() < 0.25,
            "human-start ground Z was {z}, expected ~83.53"
        );
    }

    #[test]
    fn positions_outside_the_map_have_no_tile() {
        assert!(locate(f32::MAX, 0.0).is_none());
        assert!(locate(0.0, f32::MIN).is_none());
    }

    #[test]
    fn liquid_classification_tracks_submersion_depth() {
        // Arrange: a pool with its surface at 10.0 over ground at 0.0; a 2-yard collision height.
        let (surface, ground, collision) = (10.0, 0.0, 2.0);

        // Act + Assert: deeper probes climb from above-surface to fully submerged.
        assert_eq!(
            classify_liquid(surface, ground, 11.5, collision),
            Some(LiquidState::Above),
            "clear above the surface"
        );
        assert_eq!(
            classify_liquid(surface, ground, 10.5, collision),
            Some(LiquidState::WalkOn),
            "at the surface (within a yard above)"
        );
        assert_eq!(
            classify_liquid(surface, ground, 9.0, collision),
            Some(LiquidState::In),
            "in the water, eyes above"
        );
        assert_eq!(
            classify_liquid(surface, ground, 5.0, collision),
            Some(LiquidState::Under),
            "fully submerged"
        );
    }

    #[test]
    fn no_liquid_below_ground_or_with_a_dry_surface() {
        // A surface below the ground is not water; a probe well under the ground is not in it.
        assert_eq!(
            classify_liquid(-1.0, 0.0, -0.5, 2.0),
            None,
            "surface under ground"
        );
        assert_eq!(
            classify_liquid(10.0, 0.0, -5.0, 2.0),
            None,
            "probe below ground"
        );
    }

    #[test]
    fn a_flat_tile_returns_its_constant_height() {
        // Arrange: every vertex at 42.0 -> any query inside must interpolate to 42.0.
        let tile = HeightTile::from_grids(
            vec![42.0; V9_LEN],
            vec![42.0; V8_LEN],
            vec![0; CELL_LEN],
            empty_liquid(),
        )
        .expect("uniform grids are the right size");

        // Act / Assert: sample each of the four triangles.
        for (fx, fy) in [(0.1, 0.1), (0.9, 0.1), (0.1, 0.9), (0.7, 0.7)] {
            let h = tile.interpolated_height(64, 64, fx, fy);
            assert!(
                (h - 42.0).abs() < 1e-3,
                "flat height at ({fx}, {fy}) was {h}"
            );
        }
    }

    #[test]
    #[expect(clippy::cast_precision_loss)] // test ramp values; exactness is irrelevant
    fn a_tile_round_trips_through_write_and_read() {
        // Arrange: a recognisable ramp.
        let v9: Vec<f32> = (0..V9_LEN).map(|i| i as f32 * 0.5).collect();
        let v8: Vec<f32> = (0..V8_LEN).map(|i| i as f32 * -0.25).collect();
        let tile = HeightTile::from_grids(v9, v8, vec![0; CELL_LEN], empty_liquid())
            .expect("grids are the right size");

        // Act
        let mut bytes = Vec::new();
        tile.write(&mut bytes)
            .expect("writing to a Vec cannot fail");
        let read = HeightTile::read(bytes.as_slice(), Path::new("test.map"))
            .expect("a freshly written tile reads back");

        // Assert
        assert_eq!(read.v9, tile.v9);
        assert_eq!(read.v8, tile.v8);
    }

    /// The area-only reader skips the heights and returns exactly the area block the full reader
    /// sees, cell for cell — the lookup [`AreaGrid::area_at`] serves off the map tasks.
    #[test]
    fn the_area_block_reads_back_without_the_heights() {
        // Arrange: a distinct id per cell.
        let areas: Vec<u32> = (0..u32::try_from(CELL_LEN).expect("256 fits")).collect();
        let tile = HeightTile::from_grids(
            vec![0.0; V9_LEN],
            vec![0.0; V8_LEN],
            areas.clone(),
            empty_liquid(),
        )
        .expect("grids are the right size");
        let mut bytes = Vec::new();
        tile.write(&mut bytes)
            .expect("writing to a Vec cannot fail");

        // Act
        let read = read_tile_areas(std::io::Cursor::new(bytes))
            .expect("the stream is well-formed")
            .expect("a v2 tile carries areas");

        // Assert
        assert_eq!(read.as_slice(), areas.as_slice());
        assert_eq!(
            Some(tile.area(99, 31)),
            read.get((99 / 8) * CELL_SIDE + 31 / 8).copied(),
            "the cell indexing matches the full tile's"
        );
    }

    /// A heights-only v1 tile has no area block: no area, not an error.
    #[test]
    fn a_v1_tile_has_no_areas() {
        let mut bytes = MAGIC_V1.to_vec();
        bytes.extend(std::iter::repeat_n(0u8, (V9_LEN + V8_LEN) * 4));
        let read = read_tile_areas(std::io::Cursor::new(bytes)).expect("well-formed");
        assert!(read.is_none());
    }

    /// The thread-safe grid answers the same area as the map task's [`HeightMap`] on real tiles.
    #[test]
    #[ignore = "requires extracted .map tiles (set MANGOS_MAPS_DIR)"]
    fn the_area_grid_agrees_with_the_height_map() {
        let dir = std::env::var("MANGOS_MAPS_DIR")
            .expect("set MANGOS_MAPS_DIR to a directory of extracted .map tiles");
        let grid = AreaGrid::new(&dir, 0);
        let mut map = HeightMap::new(&dir, 0);
        for (x, y) in [(-8949.95, -132.493), (-9247.0, 60.0), (-10500.0, 1700.0)] {
            assert_eq!(grid.area_at(x, y), map.area_at(x, y), "{x},{y}");
        }
        assert_eq!(
            grid.area_at(-8949.95, -132.493),
            Some(9),
            "Northshire Abbey"
        );
    }
}
