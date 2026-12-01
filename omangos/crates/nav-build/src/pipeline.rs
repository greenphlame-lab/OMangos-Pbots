//! The offline build: extract each ADT's collision geometry and write its `.navbvh` (collision BVH
//! source) + `.navtile` (navmesh) artifacts. This is what `bin/extractor nav` drives once the
//! pure-Rust backend is the default.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use nav_geom::GeometryExtractor;

use crate::{
    BuildError, GeneratorConfig, NavmeshTile, TileArtifact, encode_collision, generate_navmesh,
    map_dir, tile_path,
};

/// Encodes a generated navmesh tile (for ADT key `(i32, i32)`, built with an agent climb of the
/// given yards — its config's `walkableClimb`) into its `.navtile` bytes. Injected so the offline
/// build can produce the runtime's *flattened* format without `nav-build` depending on `nav-query`
/// (which owns the flatten): the `nav` facade passes an encoder that runs `PolyNavMesh::from_tile` +
/// `to_bytes`, while `nav-build`'s own tests pass the raw `encode_navmesh`.
///
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::buildMoveMapTile`
/// (`params.walkableClimb = config.walkableClimb * config.ch`)
pub type MeshEncoder = fn(NavmeshTile, (i32, i32), f32) -> Result<Vec<u8>, BuildError>;

/// The ADT tile grid is 64×64 (`Common.hpp` `Adts`).
const ADT_GRID: i32 = 64;

/// Total tiles in a map's ADT grid.
const TILE_COUNT: usize = (ADT_GRID as usize) * (ADT_GRID as usize);

/// The map a nav build is for: its `Map.dbc` id (the key of the generator config) and internal
/// name (the directory its ADTs and artifacts live in).
#[derive(Debug, Clone, Copy)]
pub struct NavBuildMap<'a> {
    /// The `Map.dbc` id.
    pub id: u32,
    /// The `Map.dbc` internal name, e.g. `"Azeroth"`.
    pub name: &'a str,
}

/// Builds one tile's artifacts, returning `true` if it had geometry (and files were written).
///
/// A tile with no ADT (open water / off-map) writes nothing. The collision BVH is always written
/// when there is geometry; the navmesh is skipped (with a warning) if generation fails, leaving the
/// tile with line-of-sight only. The navmesh is built under the tile's generator config.
///
/// # Errors
/// Returns [`BuildError`] if extraction or writing fails, or the tile's config cannot be read.
pub fn build_tile(
    extractor: &mut GeometryExtractor,
    output_dir: &Path,
    map: NavBuildMap<'_>,
    tile: (i32, i32),
    generator: &GeneratorConfig,
    encode_mesh: MeshEncoder,
) -> Result<bool, BuildError> {
    let map_name = map.name;
    let config = generator.tile_config(map.id, tile)?;
    let Some(collision) = extractor.extract_tile(map_name, tile)? else {
        return Ok(false);
    };
    if collision.tris.is_empty()
        && collision.liquid_tris.is_empty()
        && collision.wmo_liquids.is_empty()
    {
        return Ok(false);
    }

    // The runtime `.navbvh` carries only the geometry the collision queries consult (WMO + M2);
    // terrain is dropped — it is ~65k triangles per ADT that no line-of-sight / indoor query ever
    // traverses, and persisting it dominated resident memory. The full terrain-inclusive collision
    // still feeds navmesh generation below. An open-wilderness tile has no such geometry, so no
    // `.navbvh` is written at all: the runtime then finds no collision for the tile and correctly
    // fails line of sight open, exactly as if the file were an empty BVH.
    let query_geometry = collision.query_geometry();
    if !query_geometry.tris.is_empty() {
        let bvh_path = tile_path(output_dir, map_name, tile, TileArtifact::Bvh);
        std::fs::write(&bvh_path, encode_collision(&query_geometry))
            .map_err(|err| BuildError::Io(format!("{}: {err}", bvh_path.display())))?;
    }

    match generate_navmesh(&collision, &config) {
        Ok(navmesh) => {
            let mesh_path = tile_path(output_dir, map_name, tile, TileArtifact::Mesh);
            let climb = config.walkable_climb_yards();
            std::fs::write(&mesh_path, encode_mesh(navmesh, tile, climb)?)
                .map_err(|err| BuildError::Io(format!("{}: {err}", mesh_path.display())))?;
        }
        Err(err) => {
            tracing::warn!(?tile, %err, "navmesh generation failed; tile keeps line-of-sight only");
        }
    }
    Ok(true)
}

/// Builds all navigation artifacts for one map: `.navbvh` + `.navtile` per populated ADT tile.
///
/// `data_dir` is the client's `Data` directory; `output_dir` receives `rnav/<map>/`. Each tile is
/// built under its config from `generator`.
///
/// The 64×64 tile grid is built across `threads` worker threads, each work-stealing tiles from a
/// shared counter. Every worker owns its own [`GeometryExtractor`] — the MPQ chain and WMO/M2
/// caches are `!Sync`, and a per-worker cache also keeps the heavy dense-city tiles (5–10 s each)
/// from serialising behind one core, which was the extraction's long pole. Peak memory scales with
/// `threads` (each worker caches this map's model set), so the caller bounds it: the extractor CLI
/// builds one map per child process and passes `--threads` straight through.
///
/// # Errors
/// Returns [`BuildError`] if the client data cannot be opened or a worker panics.
pub fn build_nav_data(
    data_dir: &Path,
    output_dir: &Path,
    map: NavBuildMap<'_>,
    generator: &GeneratorConfig,
    threads: u32,
    encode_mesh: MeshEncoder,
) -> Result<(), BuildError> {
    let map_name = map.name;
    let dir = map_dir(output_dir, map_name);
    std::fs::create_dir_all(&dir)
        .map_err(|err| BuildError::Io(format!("{}: {err}", dir.display())))?;

    let worker_count = (threads.max(1) as usize).min(TILE_COUNT);
    // Shared cursor over the flat 0..TILE_COUNT grid; workers claim the next tile with a single
    // atomic increment, so a slow dense tile on one worker never stalls the others.
    let next = AtomicUsize::new(0);

    let built = std::thread::scope(|scope| -> Result<u32, BuildError> {
        let handles: Vec<_> = (0..worker_count)
            .map(|_| {
                scope.spawn(|| -> Result<u32, BuildError> {
                    let mut extractor = GeometryExtractor::open(data_dir)?;
                    let mut built = 0u32;
                    loop {
                        let idx = next.fetch_add(1, Ordering::Relaxed);
                        if idx >= TILE_COUNT {
                            break;
                        }
                        // idx < TILE_COUNT (4096), so both indices are < 64 and always fit i32; the
                        // saturating fallback is unreachable but keeps this panic-free (an out-of-
                        // grid tile would just read a nonexistent ADT and skip).
                        let grid = ADT_GRID as usize;
                        let x = i32::try_from(idx / grid).unwrap_or(ADT_GRID);
                        let y = i32::try_from(idx % grid).unwrap_or(ADT_GRID);
                        // A single malformed/empty ADT (e.g. a 0-byte file some map slots
                        // reference) must not abort the whole map — log and skip it, as namigator
                        // does.
                        match build_tile(
                            &mut extractor,
                            output_dir,
                            map,
                            (x, y),
                            generator,
                            encode_mesh,
                        ) {
                            Ok(true) => built += 1,
                            Ok(false) => {}
                            Err(err) => {
                                tracing::warn!(map = %map_name, x, y, %err, "skipping tile that failed to build");
                            }
                        }
                    }
                    Ok(built)
                })
            })
            .collect();
        let mut total = 0u32;
        for handle in handles {
            total += handle.join().map_err(|_panic| {
                BuildError::Io(format!("nav build worker panicked for {map_name}"))
            })??;
        }
        Ok(total)
    })?;

    tracing::info!(map = %map_name, tiles = built, threads = worker_count, "built pure-Rust navigation data");
    Ok(())
}
