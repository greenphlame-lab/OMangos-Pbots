//! The all-Rust navigation backend (`nav-geom` + `nav-build` + `nav-query`) — the sole backend
//! behind the frozen [`crate`] facade (ADR 0013 + ADR 0014, superseding namigator/ADR 0005). Queries
//! that have no resident data preserve the facade's documented fallback (line of sight fails open,
//! paths return `None`) — the genuine degenerate case, not a stub.
//!
//! Per-tile artifacts, each shared across map tasks via a `Weak`-held `Arc` cache:
//!   - `.navbvh` → `parry3d` collision BVH → `line_of_sight` / `line_of_sight_loaded` / `is_indoors`.
//!   - `.navtile` → Detour-style coarse-polygon navmesh → `find_path*` / `height_at` / `random_point*`.
//!
//! `find_path*` answer within a single ADT (its sub-tiles joined by edge-overlap ext-links in
//! `nav-query`) and, for endpoints in different ADTs, across the tiles between them via a
//! [`nav_query::TileSet`] that stitches adjacent ADTs the same way (bounded to a small neighbourhood,
//! [`CROSS_ADT_SPAN`]). `area_info` answers the `WMOAreaTable.dbc` probe over the same tiles.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, OnceLock, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nav_build::{GeneratorConfig, NavBuildMap, TileArtifact};
use nav_geom::{ADT_SIZE, GameObjectMesh, GameObjectModels, tile_of};
use nav_query::{
    ArchivedPolyNavMesh, AreaInfo, AvoidZone, CollisionBvh, DynModel, DynamicModels, FilteredRoute,
    LiquidInfo, MeshHandle, NavMesh, PathFilter, TileSet,
};
use parking_lot::Mutex;
use rand::Rng;
use rayon::prelude::*;

use crate::NavPoint;

/// Cache key for a shared tile artifact: the nav directory, map name, and ADT tile.
type TileKey = (PathBuf, String, (i32, i32));

/// Process-global cache of loaded collision BVHs, shared across every map task (including the many
/// instances of the same dungeon/BG). The BVH is immutable after build, so instances share one copy
/// via `Arc`; the cache holds only a `Weak`, so the memory is freed once the last instance unloads.
/// The lock is taken only when a tile is loaded (off the hot path, and rarely), never per query.
static BVH_CACHE: OnceLock<Mutex<HashMap<TileKey, Weak<CollisionBvh>>>> = OnceLock::new();

/// Fetches a tile's collision BVH from the shared cache, loading + inserting it if absent. Returns
/// `None` when the tile has no artifact on disk.
fn shared_bvh(nav_dir: &Path, map_name: &str, key: (i32, i32)) -> Option<Arc<CollisionBvh>> {
    let cache = BVH_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let cache_key: TileKey = (nav_dir.to_path_buf(), map_name.to_owned(), key);

    // Fast path: another instance already loaded this tile and still holds it.
    if let Some(bvh) = cache.lock().get(&cache_key).and_then(Weak::upgrade) {
        return Some(bvh);
    }

    // Load off-lock (disk I/O), then insert with a double-check so concurrent loaders converge on a
    // single shared copy.
    let bvh = load_bvh_from_disk(nav_dir, map_name, key)?;
    let mut guard = cache.lock();
    if let Some(existing) = guard.get(&cache_key).and_then(Weak::upgrade) {
        return Some(existing);
    }
    let arc = Arc::new(bvh);
    guard.insert(cache_key, Arc::downgrade(&arc));
    Some(arc)
}

/// Reads and parses one tile's `.navbvh` from disk, or `None` when absent/unparseable.
fn load_bvh_from_disk(nav_dir: &Path, map_name: &str, key: (i32, i32)) -> Option<CollisionBvh> {
    let path = nav_build::tile_path(nav_dir, map_name, key, TileArtifact::Bvh);
    let bytes = std::fs::read(&path).ok()?;
    match CollisionBvh::from_bytes(&bytes) {
        Ok(bvh) => Some(bvh),
        Err(err) => {
            tracing::warn!(?key, %err, "could not parse nav BVH tile");
            None
        }
    }
}

/// The file the offline nav build writes every collidable game-object display model into, under the
/// nav data directory. Replaces the reference's `vmaps/GameObjectModels.dtree` plus its per-model
/// `.vmo` files.
pub const GAMEOBJECT_MODELS_FILE: &str = "gameobject_models.navgo";

/// Process-global game-object display models, read from [`GAMEOBJECT_MODELS_FILE`] once per nav
/// directory and shared by every map task. Immutable after load, so an `Arc` per map is free.
///
/// A missing file yields an empty set: no game object then has a model, which is exactly the
/// reference's state when `GameObjectModels.dtree` is absent (`LoadGameObjectModelList` returns
/// early and `model_list` stays empty). Every dynamic line-of-sight query is then clear, i.e. the
/// nav stack's documented fail-open.
static GO_MODEL_CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<GameObjectModelStore>>>> =
    OnceLock::new();

/// The display models one nav directory offers, each turned into a query-ready [`DynModel`] the
/// first time a game object of that display is placed.
///
/// upstream: classic/src/game/vmap/GameObjectModel.cpp `model_list` +
/// `VMapManager2::acquireModelInstance`
pub struct GameObjectModelStore {
    meshes: GameObjectModels,
    /// Built models by display id. `None` records a display whose mesh could not be turned into a
    /// BVH, so it is not retried.
    built: Mutex<HashMap<u32, Option<Arc<DynModel>>>>,
    /// The nav directory the per-display model navmeshes are read from, `None` for a fixture store
    /// (which reads nothing from disk).
    nav_dir: Option<PathBuf>,
    /// Loaded model navmeshes (transport decks, elevator cars) by display id. `None` records a
    /// display with no navmesh artifact, so its file is not probed again. upstream:
    /// classic/src/game/MotionGenerators/MoveMap.h `MMapManager::m_loadedModels`
    navmeshes: Mutex<HashMap<u32, Option<Arc<NavMesh>>>>,
}

impl GameObjectModelStore {
    /// The navmesh of `display_id`'s model — the deck a passenger of that transport paths on — read
    /// from its artifact the first time it is asked for. `None` when the display has none, which is
    /// upstream's `GetModelNavMeshQuery` returning `nullptr` (the path then shortcuts).
    ///
    /// upstream: classic/src/game/MotionGenerators/MoveMap.cpp `MMapManager::GetModelNavMeshQuery`
    /// (over what `loadAllGameObjectModels` → `loadGameObject` read at startup)
    fn navmesh(&self, display_id: u32) -> Option<Arc<NavMesh>> {
        if let Some(hit) = self.navmeshes.lock().get(&display_id) {
            return hit.clone();
        }
        let loaded = self
            .nav_dir
            .as_deref()
            .and_then(|nav_dir| load_model_navmesh(nav_dir, display_id))
            .map(Arc::new);
        self.navmeshes.lock().insert(display_id, loaded.clone());
        loaded
    }

    /// The query-ready model for `display_id`, building (and caching) it on first use. `None` when
    /// that display has no collidable model — the reference's "no `m_model`", i.e. no occlusion.
    fn model(&self, display_id: u32) -> Option<Arc<DynModel>> {
        if let Some(hit) = self.built.lock().get(&display_id) {
            return hit.clone();
        }
        let built = self
            .meshes
            .get(display_id)
            .and_then(DynModel::new)
            .map(Arc::new);
        self.built.lock().insert(display_id, built.clone());
        built
    }

    /// A store offering no models at all — the state of a nav directory with no artifact, and what
    /// the [`NavMap::from_occluders`] fixture starts from.
    fn empty() -> Self {
        Self {
            meshes: GameObjectModels::default(),
            built: Mutex::new(HashMap::new()),
            nav_dir: None,
            navmeshes: Mutex::new(HashMap::new()),
        }
    }

    /// Test/fixture seam: registers `mesh` under `display_id`, replacing whatever was there.
    fn install(&mut self, display_id: u32, mesh: &GameObjectMesh) {
        let built = DynModel::new(mesh).map(Arc::new);
        self.built.lock().insert(display_id, built);
    }

    /// Test/fixture seam: registers `navmesh` as `display_id`'s model navmesh.
    fn install_navmesh(&mut self, display_id: u32, navmesh: NavMesh) {
        self.navmeshes
            .lock()
            .insert(display_id, Some(Arc::new(navmesh)));
    }
}

/// Reads one display's model navmesh artifact, or `None` when it is absent or unreadable.
/// upstream: classic/src/game/MotionGenerators/MoveMap.cpp `MMapManager::loadGameObject`
fn load_model_navmesh(nav_dir: &Path, display_id: u32) -> Option<NavMesh> {
    let path = nav_build::model_navmesh_path(nav_dir, display_id);
    // Not an error: only the transport models have one (upstream: `DEBUG_LOG` "Could not open").
    let bytes = std::fs::read(&path).ok()?;
    match NavMesh::from_model_bytes(&bytes) {
        Ok(mesh) => {
            tracing::debug!(display_id, path = %path.display(), "loaded gameobject model navmesh");
            Some(mesh)
        }
        Err(err) => {
            tracing::error!(display_id, path = %path.display(), %err, "gameobject model navmesh unreadable");
            None
        }
    }
}

/// Loads (or reuses) the game-object display models under `nav_dir`.
fn shared_gameobject_models(nav_dir: &Path) -> Arc<GameObjectModelStore> {
    let cache = GO_MODEL_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(store) = cache.lock().get(nav_dir) {
        return Arc::clone(store);
    }
    let path = nav_dir.join(GAMEOBJECT_MODELS_FILE);
    let meshes = match std::fs::read(&path) {
        Ok(bytes) => match GameObjectModels::decode(&bytes) {
            Ok(models) => {
                tracing::info!(
                    displays = models.display_count(),
                    path = %path.display(),
                    "loaded gameobject collision models"
                );
                models
            }
            Err(err) => {
                tracing::warn!(path = %path.display(), %err, "gameobject model artifact unreadable");
                GameObjectModels::default()
            }
        },
        // Not an error: a nav directory built before this artifact existed simply has no dynamic
        // game-object collision, which is the pre-existing behaviour.
        Err(_) => GameObjectModels::default(),
    };
    let store = Arc::new(GameObjectModelStore {
        meshes,
        built: Mutex::new(HashMap::new()),
        nav_dir: Some(nav_dir.to_path_buf()),
        navmeshes: Mutex::new(HashMap::new()),
    });
    // Double-checked: a concurrent loader may have won the race while we read the file off-lock;
    // whoever inserted first is the copy everyone shares.
    Arc::clone(cache.lock().entry(nav_dir.to_path_buf()).or_insert(store))
}

/// Process-global cache of loaded navmeshes, shared across map tasks exactly like [`BVH_CACHE`]. Each
/// entry is a [`MeshHandle`] — a memory-mapped `.navtile` queried in place over its rkyv archive, so
/// residenting a tile is a page-table map with no deserialize (ADR 0014; see
/// `docs/design/nav-zero-copy-mmap.md`). The `Arc`/`Weak` sharing is unchanged from the owned form.
static MESH_CACHE: OnceLock<Mutex<HashMap<TileKey, Weak<MeshHandle>>>> = OnceLock::new();

/// Fetches a tile's navmesh from the shared cache, loading + inserting it if absent.
fn shared_mesh(nav_dir: &Path, map_name: &str, key: (i32, i32)) -> Option<Arc<MeshHandle>> {
    let cache = MESH_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let cache_key: TileKey = (nav_dir.to_path_buf(), map_name.to_owned(), key);
    if let Some(mesh) = cache.lock().get(&cache_key).and_then(Weak::upgrade) {
        return Some(mesh);
    }
    let mesh = load_mesh_from_disk(nav_dir, map_name, key)?;
    let mut guard = cache.lock();
    if let Some(existing) = guard.get(&cache_key).and_then(Weak::upgrade) {
        return Some(existing);
    }
    let arc = Arc::new(mesh);
    guard.insert(cache_key, Arc::downgrade(&arc));
    Some(arc)
}

/// Memory-maps one tile's `.navtile` from disk, or `None` when absent/unparseable. The archive is
/// validated once here (bytecheck + origin guard, in [`MeshHandle::open`]); queries then read it in
/// place with no per-tile deserialize — the whole point of the zero-copy load.
fn load_mesh_from_disk(nav_dir: &Path, map_name: &str, key: (i32, i32)) -> Option<MeshHandle> {
    let path = nav_build::tile_path(nav_dir, map_name, key, TileArtifact::Mesh);
    if !path.exists() {
        return None; // a tile with no navmesh artifact is not an error.
    }
    match MeshHandle::open(&path, key) {
        Ok(mesh) => Some(mesh),
        Err(err) => {
            tracing::warn!(?key, %err, "could not map navmesh tile");
            None
        }
    }
}

/// Resolves one tile's artifacts, sharing them with any other map task that has the tile loaded
/// (see [`shared_bvh`]/[`shared_mesh`]). A missing file is not an error — the tile simply has no nav
/// data of that kind. Free-standing (not a method) so the background builder thread can call it
/// without borrowing the `NavMap`.
fn build_tile(nav_dir: &Path, map_name: &str, key: (i32, i32)) -> TileData {
    TileData {
        bvh: shared_bvh(nav_dir, map_name, key),
        mesh: shared_mesh(nav_dir, map_name, key),
    }
}

/// Failures loading or querying pure-Rust navigation data.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum NavError {
    /// Assembling collision geometry failed.
    #[error(transparent)]
    Geom(#[from] nav_geom::GeomError),
    /// Loading or answering a query against a nav artifact failed.
    #[error(transparent)]
    Query(#[from] nav_query::QueryError),
    /// Generating nav artifacts failed.
    #[error(transparent)]
    Build(#[from] nav_build::BuildError),
}

/// One resident ADT tile's navigation data — each artifact shared (`Arc`) with every other map task
/// that has the same tile loaded. `None` when the tile has no corresponding artifact.
struct TileData {
    bvh: Option<Arc<CollisionBvh>>,
    mesh: Option<Arc<MeshHandle>>,
}

/// A resident tile plus the last time a query touched it, for idle/LRU eviction.
struct Resident {
    data: TileData,
    last_touch: Instant,
}

/// The "unbounded" downward height search the reference falls back to when its bounded pass finds no
/// floor. Larger than any legal map height span, so it is effectively "as far as it takes".
/// upstream: classic/src/game/Maps/GridMap.cpp `TerrainInfo::GetHeightStatic` (its `10000.0f` retry)
const UNBOUNDED_HEIGHT_SEARCH: f32 = 10_000.0;

/// The reference probes for a floor from two yards above the query Z, so a mover standing exactly on
/// the surface still casts down onto it.
/// upstream: classic/src/game/Maps/GridMap.cpp `TerrainInfo::GetHeightStatic` (`float z2 = z + 2.f;`)
const HEIGHT_PROBE_LIFT: f32 = 2.0;

/// The default search distance for a height near a location.
/// upstream: classic/src/game/Maps/GridDefines.h `DEFAULT_HEIGHT_SEARCH`
const DEFAULT_HEIGHT_SEARCH: f32 = 10.0;

/// How far below the probe a swimmer's height query searches the static vmap: "default search
/// distance to case detection water level".
/// upstream: classic/src/game/Maps/GridDefines.h `DEFAULT_WATER_SEARCH`
const DEFAULT_WATER_SEARCH: f32 = 50.0;

/// The height value the reference assigns an unknown height (`<= INVALID_HEIGHT` tests it).
/// upstream: classic/src/game/Maps/GridDefines.h `INVALID_HEIGHT_VALUE`
const INVALID_HEIGHT_VALUE: f32 = -200_000.0;

/// How far above or below its anchor a vmap surface is still sought upward: a probe more than this
/// far under the terrain looks up for a model surface between them.
/// upstream: classic/src/game/Maps/GridMap.cpp `TerrainInfo::GetHeightStatic`
/// (`std::abs(z2 - mapHeight) > 30.f`)
const UPWARD_VMAP_SEARCH_GAP: f32 = 30.0;

/// `TerrainInfo::GetHeightStatic` with vmaps on: the `.map` grid height `map_height` reconciled with
/// the vmap height `vmap(from_z, max_search)` (a ray down from `from_z`, or up for a negative
/// `max_search`). The vmap is searched from two yards above `z` — at least as far down as the grid
/// surface, then without limit, then upward when the probe is buried well under the terrain, then
/// from just above the terrain — and wins over the grid when the probe is under the terrain or the
/// model surface lies above it. `None` is `INVALID_HEIGHT`.
///
/// upstream: classic/src/game/Maps/GridMap.cpp `TerrainInfo::GetHeightStatic` (:828-885)
fn height_static(
    map_height: Option<f32>,
    z: f32,
    max_search: f32,
    vmap: impl Fn(f32, f32) -> Option<f32>,
) -> Option<f32> {
    let z2 = z + HEIGHT_PROBE_LIFT;
    // "search vmap height at least until mapHeight point", a yard past it.
    let max_search = match map_height {
        Some(map) if z2 - map > max_search => z2 - map + 1.0,
        _ => max_search,
    };
    let vmap_height = vmap(z2, max_search)
        // "if not found in expected range, look for infinity range"
        .or_else(|| vmap(z2, UNBOUNDED_HEIGHT_SEARCH))
        // "look upwards"
        .or_else(|| {
            map_height
                .filter(|&map| map > z2 && (z2 - map).abs() > UPWARD_VMAP_SEARCH_GAP)
                .and_then(|_| vmap(z2, -max_search))
        })
        // "still not found, look near terrain height"
        .or_else(|| {
            map_height
                .filter(|&map| z2 < map)
                .and_then(|map| vmap(map + HEIGHT_PROBE_LIFT, DEFAULT_HEIGHT_SEARCH))
        });
    match (vmap_height, map_height) {
        // "we are already under the surface or vmap height above map height"
        (Some(vmap), Some(map)) => Some(if z < map || vmap > map { vmap } else { map }),
        (Some(vmap), None) => Some(vmap),
        (None, map) => map,
    }
}

/// The static half of `Map::GetHeightInRange`: the `.map` grid height `map_height` and the vmap
/// height `vmap_height` are each a candidate only within `max_search` of `z`; with both, the higher
/// wins unless the grid lies nearer `z`. `None` when neither is in range.
///
/// The reference measures each distance as `fabs(fabs(z) - fabs(height))`, which folds a surface on
/// the far side of `z = 0` onto its mirror image — at `z = 3` a floor at `-3` reads as distance 0.
/// The true vertical distance is used here; see `UPSTREAM_BUGS.md` (`GetHeightInRange` measures the
/// distance between absolute heights).
///
/// upstream: classic/src/game/Maps/Map.cpp `Map::GetHeightInRange` (:2721-2751)
fn height_in_range(
    z: f32,
    map_height: Option<f32>,
    vmap_height: Option<f32>,
    max_search: f32,
) -> Option<f32> {
    let near = |height: Option<f32>| height.filter(|&h| (z - h).abs() < max_search);
    match (near(vmap_height), near(map_height)) {
        // "well we simply have to take the highest as normally there we cannot be on top of cavern
        // is maxSearchDist is not too big"
        (Some(vmap), Some(map)) => Some(if vmap > map || (map - z).abs() > (vmap - z).abs() {
            vmap
        } else {
            map
        }),
        (Some(vmap), None) => Some(vmap),
        (None, map) => map,
    }
}

/// The vertical window a ground wander candidate's surface must fall inside.
/// upstream: classic/src/game/Maps/Map.cpp `Map::GetHeightInRange` (`maxSearchDist = 4.0f`)
const HEIGHT_IN_RANGE_SEARCH: f32 = 4.0;

/// Steepest slope a ground wander leg may climb, in radians — 50°, "max seem best value for walkable
/// slope".
/// upstream: classic/src/game/Maps/Map.cpp `Map::GetReachableRandomPointOnGround` (`MAX_SLOPE_IN_RADIAN`)
const MAX_SLOPE_IN_RADIAN: f32 = 50.0 / 180.0 * std::f32::consts::PI;

/// Fraction of the radius the air/underwater sampling cylinder reaches below the mover — "0.7 to have
/// a bit a flat cylinder".
/// upstream: classic/src/game/Maps/Map.cpp `Map::GetRandomPointInTheAir`
const CYLINDER_HALF_HEIGHT: f32 = 0.7;

/// Clearance kept above the ground by an air point, so the mover does not land.
/// upstream: classic/src/game/Maps/Map.cpp `Map::GetRandomPointInTheAir` (`ground + 2.5f`)
const AIR_GROUND_CLEARANCE: f32 = 2.5;

/// Clearance kept above the ground by an underwater point, so the mover does not sink through it.
/// upstream: classic/src/game/Maps/Map.cpp `Map::GetRandomPointUnderWater` (`ground + 0.5f`)
const WATER_GROUND_CLEARANCE: f32 = 0.5;

/// How far below the liquid surface an underwater point must stay to count as submerged rather than
/// bobbing on (or just above) it.
/// upstream: classic/src/game/Maps/Map.cpp `Map::GetRandomPointUnderWater` (`liquid_status.level - 2.0f`)
const SUBMERGED_MARGIN: f32 = 2.0;

/// Minimum radius a random-position request is widened to.
/// upstream: classic/src/game/Maps/Map.cpp `Map::GetReachableRandomPosition` (`if (radius < 1.0f)`)
const MIN_RANDOM_RADIUS: f32 = 1.0;

/// Pull-back applied to the ground branch's wall clamp, so the candidate stops short of the obstacle.
/// upstream: classic/src/game/Maps/Map.cpp `Map::GetReachableRandomPointOnGround` (`-0.5f`)
const GROUND_HIT_PULLBACK: f32 = -0.5;

/// The ground branch casts its wall clamp a yard above the origin's Z, clearing the deck it stands on.
/// upstream: classic/src/game/Maps/Map.cpp `Map::GetReachableRandomPointOnGround` (`z + 1.0f`)
const GROUND_HIT_LIFT: f32 = 1.0;

/// One drawn polar offset — the two `rand_norm_f()` draws every random-position branch of the
/// reference opens with, hoisted into a value so the branch bodies stay pure (and testable at a fixed
/// direction).
/// upstream: classic/src/game/Maps/Map.cpp `Map::GetReachableRandomPointOnGround` (the `angle`/`range` pair)
#[derive(Clone, Copy, Debug)]
struct DiskSample {
    /// Direction from the origin, radians.
    angle: f32,
    /// Distance from the origin, yards.
    range: f32,
}

impl DiskSample {
    /// Draws a sample: a uniform angle, and a range that is `radius` scaled by a uniform fraction when
    /// `random_range` (else the full `radius`).
    ///
    /// The fraction is applied to the radius **directly**, not to its square root, so the distribution
    /// is not area-uniform — points cluster toward the centre. That is the reference's arithmetic and
    /// it sets how tightly a wanderer hugs its spawn, so it is kept as-is rather than "corrected".
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetReachableRandomPointOnGround`
    fn draw(radius: f32, random_range: bool) -> Self {
        let mut rng = rand::rng();
        let fraction = if random_range {
            rng.random_range(0.0f32..1.0)
        } else {
            1.0
        };
        Self {
            angle: rng.random_range(0.0f32..std::f32::consts::TAU),
            range: fraction * radius,
        }
    }

    /// A fixed sample, so a test can pin one direction instead of fighting the RNG.
    #[cfg(test)]
    fn at(angle: f32, range: f32) -> Self {
        Self { angle, range }
    }

    /// The sampled offset applied to `origin`'s X/Y.
    fn offset(self, origin: NavPoint) -> (f32, f32) {
        (
            origin.0 + self.range * self.angle.cos(),
            origin.1 + self.range * self.angle.sin(),
        )
    }
}

/// The mover facts [`NavMap::reachable_random_point`] branches on, gathered by the caller so the
/// fly/swim/liquid predicate itself is spelled exactly once — inside this crate.
/// upstream: classic/src/game/Maps/Map.cpp `Map::GetReachableRandomPosition` (its `isFlying`/`isSwimming` locals)
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RandomMover {
    /// `Unit::IsFlying()` — the mover is airborne, so the leg is generated in the air.
    pub is_flying: bool,
    /// `IsSwimming()` — `MOVEFLAG_SWIMMING` on the mover's live movement flags, for a creature and a
    /// player alike. The reference never assigns it for a player, leaving its
    /// `bool isSwimming = true;` initialiser standing, so a player merely wading takes the
    /// underwater branch; a caller passing a player passes the player's own flag instead —
    /// `UPSTREAM_BUGS.md` (A wading player is treated as swimming for a random point).
    pub is_swimming: bool,
    /// The liquid surface height at the origin (`GridMapLiquidData::level`) when the origin's liquid
    /// status carries `LIQUID_MAP_IN_WATER` or `LIQUID_MAP_UNDER_WATER`; `None` when the mover is dry,
    /// merely walking the surface, or off-map. This crate holds no terrain grid, so the caller reads it
    /// from `terrain::HeightMap::liquid_status`.
    pub liquid_level: Option<f32>,
}

/// `ignoreM2Model = true`: M2 doodads (trees, crates, tent poles) are transparent to this ray, so
/// only WMO geometry can block it. Roughly half of the reference's line-of-sight call sites opt in —
/// chase/`CutPath`, the aggro `DetectOrAttack` scan, `Spell::CheckCast` and `Spell::CheckTarget`,
/// guard assist, pet path validation.
///
/// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp `IGNORE_M2`
pub const IGNORE_M2: bool = true;

/// `ignoreM2Model = false`: M2 doodads occlude. This is the **default** of
/// `WorldObject::IsWithinLOS` / `IsWithinLOSInMap` and therefore what every call site that names no
/// value gets — `CheckForHelp`/`CallForHelp`, the persistent-area-aura (dynamic object) target
/// filter, `Unit::IsVisibleForOrDetect`'s stealth check, fishing-bobber placement, `EventAI` and the
/// `ScriptDevAI` `MoveInLineOfSight` overrides.
///
/// upstream: classic/src/game/Entities/Object.h `WorldObject::IsWithinLOS` (`bool ignoreM2Model = false`)
pub const M2_BLOCKS: bool = false;

/// A `Sync`, read-only slice of a [`NavMap`]'s resident tile geometry: line of sight,
/// walkable-point sampling, and path planning with **no tile loading** and no mutation. It borrows
/// only the resident tiles (whose `Arc<CollisionBvh>` / `Arc<MeshHandle>` are `Sync`), leaving
/// behind the `!Sync` builder channels — so it can cross a `thread::scope` barrier into the parallel
/// bot-decide phase. Every query fails open (`LoS` clear, no point, no route) where a needed tile
/// isn't resident, matching the owning [`NavMap`]'s `find_path*` / `*_loaded` / `*_resident`
/// methods, which now delegate here (the owner adds only the `&mut` tile loading in front).
#[derive(Clone, Copy)]
pub struct LosView<'a> {
    /// The owning map's resident tiles, or `None` for a map with no nav data — a view that answers
    /// every query with the fail-open result (`LoS` clear, no walkable point).
    tiles: Option<&'a HashMap<(i32, i32), Resident>>,
    /// The owning map's placed game-object models. Unlike the tiles this is never absent: an empty
    /// tree simply blocks nothing.
    dynamic: Option<&'a DynamicModels>,
}

// The view must be `Sync` to be lent to the scoped decide workers; assert it (and thus that the
// resident geometry it borrows is `Sync`) at compile time so a future `!Sync` field can't slip in.
const _: fn() = || {
    fn assert_sync<T: Sync>() {}
    assert_sync::<LosView<'static>>();
};

impl<'a> LosView<'a> {
    /// A view with no resident geometry: `LoS` always clear, no walkable points. Matches a map with no
    /// nav data (the documented fail-open path), so the decide phase can hold a view unconditionally.
    #[must_use]
    pub fn empty() -> LosView<'static> {
        LosView {
            tiles: None,
            dynamic: None,
        }
    }

    /// Whether an unobstructed straight line connects `from` and `to`: the **static** resident tile
    /// geometry AND the map's **dynamic** game-object models, in that order.
    ///
    /// That is the reference's composition exactly — `Map::IsInLineOfSight` is
    /// `VMapManager::isInLineOfSight(...) && m_dyn_tree.isInLineOfSight(...)`, with the static term
    /// first because it short-circuits and is the cheaper one. The static half is blocked only if a
    /// resident tile's BVH blocks it (otherwise clear — fail open); the dynamic half is blocked only
    /// by a placed, collision-enabled model.
    ///
    /// `ignore_m2` is the reference's `ignoreM2Model`, threaded through unchanged: set it and M2
    /// doodads are transparent, leave it clear (the reference's *default*) and they occlude. Pass
    /// whichever value the upstream call site this query stands in for passes — [`IGNORE_M2`] and
    /// [`M2_BLOCKS`] name the two.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::IsInLineOfSight`
    #[must_use]
    pub fn line_of_sight(&self, from: NavPoint, to: NavPoint, ignore_m2: bool) -> bool {
        self.static_line_of_sight(from, to, ignore_m2) && self.dynamic_line_of_sight(from, to)
    }

    /// The static half of [`line_of_sight`](Self::line_of_sight) — resident tile geometry only.
    fn static_line_of_sight(&self, from: NavPoint, to: NavPoint, ignore_m2: bool) -> bool {
        let Some(tiles) = self.tiles else {
            return true;
        };
        // A short segment touches at most its two endpoint tiles; test each resident one.
        let (a, b) = (tile_of(from.0, from.1), tile_of(to.0, to.1));
        let keys: &[(i32, i32)] = if a == b { &[a] } else { &[a, b] };
        for key in keys {
            if let Some(Resident {
                data: TileData { bvh: Some(bvh), .. },
                ..
            }) = tiles.get(key)
                && !bvh.line_of_sight(from, to, ignore_m2)
            {
                return false;
            }
        }
        true
    }

    /// The dynamic half of [`line_of_sight`](Self::line_of_sight) — placed game-object models only.
    ///
    /// Takes no `ignore_m2`, and that is **faithful**, not a gap. The reference threads
    /// `ignoreM2Model` all the way down to `WorldModel::IntersectRay`, but the `MOD_M2` bit it tests
    /// there lives in `WorldModel::modelFlags`, which:
    ///
    /// * defaults to `0` (`WorldModel(): RootWMOID(0), modelFlags(0) {}`),
    /// * is **not** stored in the `.vmo` — `writeFile`/`readFile` carry only `RootWMOID`, and
    /// * has exactly one writer, `StaticMapTree::LoadMapTile`'s `model->setModelFlags(spawn.flags)`,
    ///   fed from *static map spawn* records.
    ///
    /// `GameObjectModel::initialize` acquires its model and never sets the flag, so a game object's
    /// `IntersectRay` sees `modelFlags == 0` and `ignoreM2Model && (0 & MOD_M2)` is always false.
    /// Upstream's dynamic tree blocks unconditionally too — which is what makes Sapphiron's ice
    /// blocks shelter the raid from a `Frost Breath` cast that ignores doodads.
    ///
    /// Emitting an M2 flag into `gameobject_models.navgo` and honouring it here would therefore make
    /// us *diverge*: doors and ice blocks would stop blocking the chase and pet-follow paths that
    /// pass `ignoreM2Model = true`. (Upstream's shared-`WorldModel` aliasing makes its own behaviour
    /// load-order dependent in one direction — filed as `UPSTREAM_BUGS.md` U19 — but the
    /// deterministic baseline, and the one reproduced here, is "blocks".)
    ///
    /// upstream: classic/src/game/vmap/DynamicTree.cpp `DynamicMapTree::isInLineOfSight` →
    /// classic/src/game/vmap/GameObjectModel.cpp `GameObjectModel::intersectRay` →
    /// classic/src/game/vmap/WorldModel.cpp `WorldModel::IntersectRay`
    fn dynamic_line_of_sight(&self, from: NavPoint, to: NavPoint) -> bool {
        self.dynamic
            .is_none_or(|models| models.line_of_sight(from, to))
    }

    /// The `WMOAreaTable.dbc` key of the building interior `point` sits in, using **resident tiles
    /// only** — `None` when the containing tile is not resident, no WMO surface is below the point,
    /// or the view holds no geometry. The read-only, resident half of [`NavMap::area_info`], for the
    /// `&self` bot-decide phase.
    ///
    /// upstream: classic/src/game/vmap/VMapManager2.cpp `VMapManager2::getAreaInfo`
    #[must_use]
    pub fn area_info(&self, point: NavPoint) -> Option<AreaInfo> {
        match self.tiles?.get(&tile_of(point.0, point.1)) {
            Some(Resident {
                data: TileData { bvh: Some(bvh), .. },
                ..
            }) => bvh.area_info(point),
            _ => None,
        }
    }

    /// Whether `point` is inside a building (under a WMO roof), using **resident tiles only** —
    /// `None` when the containing tile is not resident or the view holds no geometry. The read-only,
    /// resident half of [`NavMap::is_indoors`], for the `&self` bot-decide phase.
    #[must_use]
    pub fn is_indoors(&self, point: NavPoint) -> Option<bool> {
        match self.tiles?.get(&tile_of(point.0, point.1)) {
            Some(Resident {
                data: TileData { bvh: Some(bvh), .. },
                ..
            }) => bvh.is_indoors(point),
            _ => None,
        }
    }

    /// The liquid the WMO group below `point` carries, using **resident tiles only**. The read-only,
    /// resident half of [`NavMap::liquid_level`].
    ///
    /// upstream: classic/src/game/vmap/VMapManager2.cpp `VMapManager2::GetLiquidLevel`
    #[must_use]
    pub fn liquid_level(&self, point: NavPoint) -> Option<LiquidInfo> {
        match self.tiles?.get(&tile_of(point.0, point.1)) {
            Some(Resident {
                data: TileData { bvh: Some(bvh), .. },
                ..
            }) => bvh.liquid_level(point),
            _ => None,
        }
    }

    /// A random walkable point within `radius` of `center` using only resident tiles, or `None` when
    /// the containing tile's navmesh isn't resident.
    #[must_use]
    pub fn random_point(&self, center: NavPoint, radius: f32) -> Option<NavPoint> {
        self.tiles?
            .get(&tile_of(center.0, center.1))?
            .data
            .mesh
            .as_deref()?
            .random_point_around(center, radius)
    }

    /// The mesh surface height at `(x, y)` nearest `hint_z`, using **resident tiles only** — `None`
    /// when the containing tile isn't resident or the point is off-mesh. The read-only, resident half
    /// of [`NavMap::height_at`] (the owner adds `&mut` tile loading in front); used to ground a
    /// straight-line leg's endpoint so a follow heel doesn't float above the surface. Fails open
    /// (caller keeps its requested Z) exactly like the owning method before a tile arrives.
    #[must_use]
    pub fn height_at(&self, x: f32, y: f32, hint_z: f32) -> Option<f32> {
        self.tiles?
            .get(&tile_of(x, y))?
            .data
            .mesh
            .as_deref()?
            .height_at(x, y, hint_z)
    }

    /// The nearest placed-model (WMO or M2) surface below `(x, y, z)` within `max_search` — above
    /// it for a negative `max_search` — over the **resident** tile's static geometry, or `None`
    /// (no model there, or the tile not resident). The reference's `VMapManager2::getHeight`.
    ///
    /// upstream: classic/src/game/vmap/VMapManager2.cpp `VMapManager2::getHeight` →
    /// classic/src/game/vmap/MapTree.cpp `StaticMapTree::getHeight`
    #[must_use]
    pub fn vmap_height(&self, x: f32, y: f32, z: f32, max_search: f32) -> Option<f32> {
        self.bvh_at(x, y)?.vmap_height((x, y, z), max_search)
    }

    /// Whether the static models (vmap) under `(x, y)` are resident, so a height read there sees
    /// city floors, caves and bridges and not only the `.map` grid. Silvermoon: with the tile not
    /// (yet, or no longer) resident, a height read falls back to the grid alone, which inside
    /// Ironforge is the mountain top 150 yards above the city floor.
    #[must_use]
    pub fn vmap_resident(&self, x: f32, y: f32) -> bool {
        self.bvh_at(x, y).is_some()
    }

    /// The nearest placed game-object model surface below `(x, y, z)` within `max_search`, or
    /// `None`. upstream: classic/src/game/vmap/DynamicTree.cpp `DynamicMapTree::getHeight`
    #[must_use]
    pub fn dynamic_height(&self, x: f32, y: f32, z: f32, max_search: f32) -> Option<f32> {
        self.dynamic?.height((x, y, z), max_search)
    }

    /// The reference's `Map::GetHeight(x, y, z)` (the non-swimming `DEFAULT_HEIGHT_SEARCH`):
    /// `TerrainInfo::GetHeightStatic` — the `.map` grid height `map_height` reconciled against the
    /// static vmap ray from two yards above `z` — then raised to any game-object model surface the
    /// dynamic tree finds over it. `None` is `INVALID_HEIGHT`: neither the grid nor any model
    /// answers. Resident tiles only; a tile not yet resident answers from the grid alone.
    ///
    /// Cost: two to five vertical ray casts against one tile's model BVH (most return on the
    /// first), plus one against the placed game objects' broadphase cell.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetHeight` (:2758-2765) over
    /// classic/src/game/Maps/GridMap.cpp `TerrainInfo::GetHeightStatic` (:828-885)
    #[must_use]
    pub fn get_height(&self, x: f32, y: f32, z: f32, map_height: Option<f32>) -> Option<f32> {
        self.get_height_swim(x, y, z, map_height, false)
    }

    /// The reference's `Map::GetHeight(x, y, z, swim)`: [`get_height`](Self::get_height), whose
    /// static vmap search reaches `DEFAULT_WATER_SEARCH` (50 yards) below the probe for a swimmer
    /// and `DEFAULT_HEIGHT_SEARCH` (10) otherwise.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetHeight` (:2758-2765, `swim ?
    /// DEFAULT_WATER_SEARCH : DEFAULT_HEIGHT_SEARCH`)
    #[must_use]
    pub fn get_height_swim(
        &self,
        x: f32,
        y: f32,
        z: f32,
        map_height: Option<f32>,
        swim: bool,
    ) -> Option<f32> {
        let search = if swim {
            DEFAULT_WATER_SEARCH
        } else {
            DEFAULT_HEIGHT_SEARCH
        };
        let static_height = height_static(map_height, z, search, |from, max| {
            self.vmap_height(x, y, from, max)
        });
        // "Get Dynamic Height around static Height (if valid)": from two yards above the higher of
        // `z` and the static height, down to the static height — unbounded when there is none.
        let base = static_height.unwrap_or(INVALID_HEIGHT_VALUE);
        let dyn_search_height = 2.0 + if z < base { base } else { z };
        let dynamic = self.dynamic_height(x, y, dyn_search_height, dyn_search_height - base);
        match (static_height, dynamic) {
            (Some(fixed), Some(placed)) => Some(fixed.max(placed)),
            (fixed, placed) => fixed.or(placed),
        }
    }

    /// The reference's `Map::GetHeightInRange(x, y, z&, maxSearchDist)` over the `.map` grid height
    /// `map_height`, the resident tile's static models and the placed game objects: a surface within
    /// `max_search` of `z`, or `None` (the reference's `false`, which leaves `z` alone). Each of the
    /// grid and the vmap is a candidate only within the window, measured as the true vertical
    /// distance (`UPSTREAM_BUGS.md`: `GetHeightInRange` measures the distance between absolute
    /// heights); the higher wins unless the grid is the nearer, then any placed game-object surface
    /// over it raises it.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetHeightInRange` (:2703-2756)
    #[must_use]
    pub fn height_in_range(
        &self,
        x: f32,
        y: f32,
        z: f32,
        max_search: f32,
        map_height: Option<f32>,
    ) -> Option<f32> {
        self.height_in_range_over(x, y, z, max_search, &mut |_, _| map_height)
    }

    /// The walkable path from `from` to `to` over **resident tiles only**, or `None` when there is no
    /// route — including when a tile the query needs isn't resident (fail open → the caller
    /// straight-legs, exactly as the owning [`NavMap::find_path`] does before its tile arrives). This
    /// is the read-only planning half of [`NavMap::find_path`]; the owner adds only the `&mut` tile
    /// loading in front and then delegates here.
    #[must_use]
    pub fn find_path(&self, from: NavPoint, to: NavPoint) -> Option<Vec<NavPoint>> {
        self.plan(from, to, Plan::Corners)
    }

    /// Like [`find_path`](Self::find_path) but a dense, surface-hugging path; the resident-only half
    /// of [`NavMap::find_path_smooth`]. `None` with no route (or a needed tile not resident).
    #[must_use]
    pub fn find_path_smooth(&self, from: NavPoint, to: NavPoint) -> Option<Vec<NavPoint>> {
        self.plan(from, to, Plan::Smooth)
    }

    /// The reference `PathFinder`'s route over the **resident tiles only** for a mover whose
    /// polygon filter is `filter`, as dense surface-hugging points. Unlike
    /// [`find_path_smooth`](Self::find_path_smooth), each end is located on the nearest polygon
    /// within the search boxes and a goal out of reach gives the partial route toward it (see
    /// [`nav_query::TileSet::find_path_filtered`]). `None` when an end has no polygon in reach, or a
    /// needed tile is not resident (fail open).
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
    #[must_use]
    pub fn find_path_filtered(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
    ) -> Option<Vec<NavPoint>> {
        self.plan(from, to, Plan::Filtered(filter))
    }

    /// [`find_path_filtered`](Self::find_path_filtered) with the route's path type: whether it is
    /// `PATHFIND_NORMAL` (complete) or `PATHFIND_INCOMPLETE`. `None` is `PATHFIND_NOPATH` — or a
    /// needed tile not resident (fail open is the caller's call).
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::calculate` →
    /// `BuildPolyPath`, then `getPathType()`
    #[must_use]
    pub fn route_filtered(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
    ) -> Option<FilteredRoute> {
        self.route_with_pad(
            from,
            to,
            |handle| handle.route_filtered(from, to, filter),
            |set| set.route_filtered(from, to, filter),
        )
    }

    /// [`route_filtered`](Self::route_filtered) with the polygons `zones` touch made dearer to cross,
    /// so the route bends around them when it can (the reference's `PathFinder::setArea` +
    /// `setAreaCost`; see [`AvoidZone`]). No zones is exactly
    /// [`route_filtered`](Self::route_filtered).
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::setArea` /
    /// `PathFinder::createFilter` (`setAreaCost(12, 5.0f)`, `setAreaCost(13, 20.0f)`)
    #[must_use]
    pub fn route_filtered_avoiding(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
        zones: &[AvoidZone],
    ) -> Option<FilteredRoute> {
        self.route_with_pad(
            from,
            to,
            |handle| handle.route_filtered_avoiding(from, to, filter, zones),
            |set| set.route_filtered_avoiding(from, to, filter, zones),
        )
    }

    /// Whether a `from`→`to` route query is answered by resident navmesh tiles, so a `None` from
    /// [`route_filtered`](Self::route_filtered) is a real `PATHFIND_NOPATH` (an end with no polygon
    /// in reach) and not a missing tile failing open — the reference's mmaps-disabled
    /// `BuildShortcut`.
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::calculate`
    /// (`if (!m_navMesh || !m_navMeshQuery || ... || !HaveTile(start) || !HaveTile(dest))
    /// { BuildShortcut(); ... }` against `BuildPolyPath`)
    #[must_use]
    pub fn routes_over_mesh(&self, from: NavPoint, to: NavPoint) -> bool {
        self.plan_with(from, to, |_| Some(()), |_| Some(()))
            .is_some()
    }

    /// The reference `PathFinder`'s STRAIGHT-LINE route over the resident tiles for a mover whose
    /// polygon filter is `filter` and whose collision width is `collision_width`: a ray cast along
    /// the mesh toward the goal, stopped (and backed off) by the first wall (see
    /// [`nav_query::TileSet::route_straight_filtered`]). `None` is `PATHFIND_NOPATH`, or a needed
    /// tile not resident.
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::calculate`
    /// (`straightLine = true`) → `BuildPolyPath`
    #[must_use]
    pub fn route_straight_filtered(
        &self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
        collision_width: f32,
    ) -> Option<FilteredRoute> {
        self.plan_with(
            from,
            to,
            |handle| {
                TileSet::new(vec![(
                    handle.mesh(),
                    tile_of(from.0, from.1),
                    handle.agent_climb(),
                )])
                .route_straight_filtered(from, to, filter, collision_width)
            },
            |set| set.route_straight_filtered(from, to, filter, collision_width),
        )
    }

    /// Plans a route over the resident tiles, `plan` selecting the string-pulled corners, the dense
    /// surface-hugging variant, or the reference `PathFinder`'s filtered (and possibly partial)
    /// route.
    /// Same-tile queries run on that one resident tile; cross-ADT queries stitch the resident tiles in
    /// the bounded [`CROSS_ADT_SPAN`] rectangle into a [`TileSet`] — the exact read-only planning the
    /// owning [`NavMap::find_path`] used to run inline. Any needed tile not resident → `None` (fail
    /// open), matching the owner before the background builder delivers it.
    /// upstream(dep): Detour `dtNavMeshQuery` over one / several connected tiles.
    fn plan(self, from: NavPoint, to: NavPoint, plan: Plan) -> Option<Vec<NavPoint>> {
        self.plan_with(
            from,
            to,
            |handle| match plan {
                Plan::Corners => handle.find_path(from, to),
                Plan::Smooth => handle.find_path_smooth(from, to),
                Plan::Filtered(filter) => handle.find_path_filtered(from, to, filter),
            },
            |set| match plan {
                Plan::Corners => set.find_path(from, to),
                Plan::Smooth => set.find_path_smooth(from, to),
                Plan::Filtered(filter) => set.find_path_filtered(from, to, filter),
            },
        )
    }

    /// The tile gathering behind every resident route query: `single` answers a same-tile query on
    /// that one resident tile, `stitched` a cross-ADT one over the [`TileSet`] of the resident tiles
    /// in the bounded [`CROSS_ADT_SPAN`] rectangle. `None` when a needed tile is not resident.
    fn plan_with<T>(
        self,
        from: NavPoint,
        to: NavPoint,
        single: impl FnOnce(&MeshHandle) -> Option<T>,
        stitched: impl FnOnce(&TileSet<'_, ArchivedPolyNavMesh>) -> Option<T>,
    ) -> Option<T> {
        let tiles = self.tiles?;
        let a = tile_of(from.0, from.1);
        let b = tile_of(to.0, to.1);

        // Same-tile: the one resident tile answers directly, or `None` if it isn't resident.
        if a == b {
            let handle = tiles.get(&a).and_then(|res| res.data.mesh.as_deref())?;
            return single(handle);
        }

        // Cross-ADT: bounded to a small neighbourhood — a far target fails open (straight-leg) rather
        // than needing a wide band of big tiles resident for one query.
        if (a.0 - b.0).abs() + (a.1 - b.1).abs() > CROSS_ADT_SPAN {
            return None;
        }
        let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
        let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
        // Plan over the archive in place: each resident tile hands the `TileSet` its
        // `&ArchivedPolyNavMesh` (borrowed from the mmap), no deserialize.
        let mut set_tiles = Vec::new();
        for kx in x0..=x1 {
            for ky in y0..=y1 {
                if let Some(handle) = tiles
                    .get(&(kx, ky))
                    .and_then(|res| res.data.mesh.as_deref())
                {
                    set_tiles.push((handle.mesh(), (kx, ky), handle.agent_climb()));
                }
            }
        }
        // Both endpoint tiles must be resident for a route to exist; otherwise fail open until they
        // arrive.
        if !set_tiles.iter().any(|&(_, k, _)| k == a) || !set_tiles.iter().any(|&(_, k, _)| k == b)
        {
            return None;
        }
        let set = TileSet::new(set_tiles);
        stitched(&set)
    }

    /// Silvermoon: runs `plan_with` on the tight tile rectangle first (zero overhead on the fast
    /// path); when that returns `None` or an INCOMPLETE route (e.g. leaving south Ironforge in tile
    /// `(41, 34)` for a south Dun Morogh target in `(42, 34)` where the Front Gate sits one tile
    /// north in `(41, 33)`), retries once over the 1-tile-padded resident neighbourhood so the
    /// corridor can detour out through the real exit instead of dead-ending at the wall.
    fn route_with_pad(
        self,
        from: NavPoint,
        to: NavPoint,
        single: impl FnOnce(&MeshHandle) -> Option<FilteredRoute>,
        stitched: impl Fn(&TileSet<'_, ArchivedPolyNavMesh>) -> Option<FilteredRoute>,
    ) -> Option<FilteredRoute> {
        let tight = self.plan_with(from, to, single, &stitched);
        if tight.as_ref().is_some_and(|route| route.complete) {
            return tight;
        }
        let tiles = self.tiles?;
        let a = tile_of(from.0, from.1);
        let b = tile_of(to.0, to.1);
        if (a.0 - b.0).abs() + (a.1 - b.1).abs() > CROSS_ADT_SPAN {
            return tight;
        }
        let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
        let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
        let mut tight_count = 0usize;
        let mut padded_tiles = Vec::new();
        for kx in (x0 - 1)..=(x1 + 1) {
            for ky in (y0 - 1)..=(y1 + 1) {
                if let Some(handle) = tiles
                    .get(&(kx, ky))
                    .and_then(|res| res.data.mesh.as_deref())
                {
                    if (x0..=x1).contains(&kx) && (y0..=y1).contains(&ky) {
                        tight_count += 1;
                    }
                    padded_tiles.push((handle.mesh(), (kx, ky), handle.agent_climb()));
                }
            }
        }
        if padded_tiles.len() <= tight_count
            || !padded_tiles.iter().any(|&(_, k, _)| k == a)
            || !padded_tiles.iter().any(|&(_, k, _)| k == b)
        {
            return tight;
        }
        let set = TileSet::new(padded_tiles);
        let padded = stitched(&set);
        match (tight, padded) {
            (_, Some(p)) if p.complete => Some(p),
            (None, p) => p,
            (Some(t), Some(p)) => {
                let end_dist_sq = |route: &FilteredRoute| {
                    route.points.last().map_or(f32::INFINITY, |&(x, y, _)| {
                        (x - to.0).powi(2) + (y - to.1).powi(2)
                    })
                };
                if end_dist_sq(&p) < end_dist_sq(&t) {
                    Some(p)
                } else {
                    Some(t)
                }
            }
            (Some(t), None) => Some(t),
        }
    }

    /// The resident collision BVH for ADT `key`, if that tile is resident and has one.
    fn bvh_key(self, key: (i32, i32)) -> Option<&'a CollisionBvh> {
        self.tiles?.get(&key)?.data.bvh.as_deref()
    }

    /// The resident collision BVH covering `(x, y)`, if any.
    fn bvh_at(self, x: f32, y: f32) -> Option<&'a CollisionBvh> {
        self.bvh_key(tile_of(x, y))
    }

    /// Where a straight move `from`→`to` first meets an obstacle, or `None` when the leg is clear — in
    /// which case the caller keeps its own destination, exactly as the reference leaves `dest`
    /// untouched and returns `false`. A negative `modify_dist` pulls the hit point back toward the
    /// source (so a charge stops short of the wall), collapsing to the source when the obstacle is
    /// nearer than the pull-back.
    ///
    /// Resident-only, and — like [`line_of_sight`](Self::line_of_sight) — tested against the endpoint
    /// tiles; a tile that is not resident simply cannot block (fail open). The reference casts its
    /// static tree first, clamps the destination, then re-casts its **dynamic** tree against the
    /// already-clamped destination ("if static check has an hit, then we can calculate only to this
    /// closer point"). Chaining the endpoint tiles and then the game-object models the same way
    /// yields the nearest hit.
    ///
    /// Cost: one ray cast per endpoint tile (microseconds), the same shape as a line-of-sight query.
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetHitPosition`
    #[must_use]
    pub fn hit_position(&self, from: NavPoint, to: NavPoint, modify_dist: f32) -> Option<NavPoint> {
        let (a, b) = (tile_of(from.0, from.1), tile_of(to.0, to.1));
        let keys: &[(i32, i32)] = if a == b { &[a] } else { &[a, b] };
        let mut dest = to;
        let mut hit = false;
        for &key in keys {
            if let Some(bvh) = self.bvh_key(key)
                && let Some(clamped) = bvh.object_hit_position(from, dest, modify_dist)
            {
                dest = clamped;
                hit = true;
            }
        }
        // "at second all dynamic objects": the placed game-object models, cast only as far as the
        // static clamp already reached.
        if let Some(models) = self.dynamic
            && let Some(clamped) = models.hit_position(from, dest, modify_dist)
        {
            dest = clamped;
            hit = true;
        }
        hit.then_some(dest)
    }

    /// The ground height at `(x, y)` nearest `z` — the surface an air/underwater cylinder is measured
    /// against — or `None`, the reference's `ground > INVALID_HEIGHT` failure. It is exactly
    /// `Map::GetHeight(x, y, z)` (the non-swimming search): the `.map` grid height `terrain(x, y)`
    /// reconciled with the static vmap and raised to any placed game object, as
    /// [`get_height`](Self::get_height) answers it. The tile's collision BVH holds only the placed
    /// models (the offline build strips the terrain), so the grid is what answers open ground.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetHeight` (`GetRandomPointInTheAir` /
    /// `GetRandomPointUnderWater` call it with `swim = false`)
    fn ground_height(
        self,
        x: f32,
        y: f32,
        z: f32,
        terrain: &mut dyn FnMut(f32, f32) -> Option<f32>,
    ) -> Option<f32> {
        self.get_height(x, y, z, terrain(x, y))
    }

    /// A surface height within `max_search` of `z`, or `None` — the reference's "find an height within
    /// a reasonable range of provided Z. This method may fail so we have to handle that case". The
    /// `.map` grid height `terrain(x, y)` and the static vmap ray from two yards above `z` are each
    /// kept only when within `max_search` of `z`; when both are, the higher wins unless the grid is
    /// the nearer ("as normally there we cannot be on top of cavern"). The result is then raised to
    /// any placed game-object surface found from a yard above it.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetHeightInRange` (:2703-2756)
    fn height_in_range_over(
        self,
        x: f32,
        y: f32,
        z: f32,
        max_search: f32,
        terrain: &mut dyn FnMut(f32, f32) -> Option<f32>,
    ) -> Option<f32> {
        // "pure vmap search"
        let vmap = self.vmap_height(x, y, z + HEIGHT_PROBE_LIFT, max_search + HEIGHT_PROBE_LIFT);
        // "find raw height from .map file on X,Y coordinates"
        let height = height_in_range(z, terrain(x, y), vmap, max_search)?;
        Some(
            self.dynamic_height(x, y, height + 1.0, max_search)
                .map_or(height, |placed| placed.max(height)),
        )
    }

    /// A random point in the air within the sampled offset of `origin`, or `None` when no ground is
    /// known below it. The point stays inside a flat cylinder reaching `0.7 * radius` below the mover,
    /// and is lifted clear of the ground when that floor would sink into it, so the mover never lands.
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetRandomPointInTheAir`
    fn random_point_in_the_air(
        self,
        origin: NavPoint,
        radius: f32,
        sample: DiskSample,
        terrain: &mut dyn FnMut(f32, f32) -> Option<f32>,
    ) -> Option<NavPoint> {
        let (x, y) = sample.offset(origin);
        // The code considers a cylinder instead of a sphere for the possible Z.
        let ground = self.ground_height(x, y, origin.2, terrain)?;
        let mut min_z = origin.2 - CYLINDER_HALF_HEIGHT * radius;
        if min_z < ground {
            min_z = ground + AIR_GROUND_CLEARANCE;
        }
        // The reference also computes `max_z = max(z + 0.7 * radius, min_z)` and never reads it.
        // That dead store changes nothing: the Z chosen below is `max(min_z, z)`, which can never
        // exceed `max_z`, so clamping to it would be a no-op.
        Some((x, y, if min_z > origin.2 { min_z } else { origin.2 }))
    }

    /// A random point under water within the sampled offset of `origin`, or `None` when no ground is
    /// known below it or the column between the floor and `liquid_level - 2` is too thin to fit the
    /// mover.
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetRandomPointUnderWater`
    fn random_point_under_water(
        self,
        origin: NavPoint,
        radius: f32,
        liquid_level: f32,
        sample: DiskSample,
        terrain: &mut dyn FnMut(f32, f32) -> Option<f32>,
    ) -> Option<NavPoint> {
        let (x, y) = sample.offset(origin);
        let ground = self.ground_height(x, y, origin.2, terrain)?;
        let mut min_z = origin.2 - CYLINDER_HALF_HEIGHT * radius;
        if min_z < ground {
            min_z = ground + WATER_GROUND_CLEARANCE; // get some space to prevent under map
        }
        // If there is not enough space to fit the creature, better to return from here.
        if min_z > liquid_level - SUBMERGED_MARGIN {
            return None;
        }
        // Mobs under water do not move along the Z axis, so the reference's `max_z` clamp is commented
        // out there and correspondingly absent here.
        Some((x, y, if min_z > origin.2 { min_z } else { origin.2 }))
    }

    /// A random reachable point on the ground at the sampled offset from `origin`, or `None` when the
    /// candidate has no surface within four yards of the origin's Z, or the climb to it is steeper than
    /// 50°.
    ///
    /// Unlike [`random_point`](Self::random_point) — which resamples the navmesh until it lands — this
    /// is the reference's shape exactly: ONE sample, clamped at the first wall between origin and
    /// candidate, then accepted or rejected outright. Callers retry, as the reference's do.
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetReachableRandomPointOnGround`
    fn reachable_random_point_on_ground(
        self,
        origin: NavPoint,
        sample: DiskSample,
        terrain: &mut dyn FnMut(f32, f32) -> Option<f32>,
    ) -> Option<NavPoint> {
        let (x, y) = sample.offset(origin);
        // Clamp the candidate at the first wall between the two, cast a yard up so it clears the deck.
        // The reference throws the clamped Z away immediately (`i_z = z;`), keeping only X/Y.
        let src = (origin.0, origin.1, origin.2 + GROUND_HIT_LIFT);
        let dest = (x, y, origin.2 + GROUND_HIT_LIFT);
        let (x, y) = match self.hit_position(src, dest, GROUND_HIT_PULLBACK) {
            Some(clamped) => (clamped.0, clamped.1),
            None => (x, y),
        };
        let z = self.height_in_range_over(x, y, origin.2, HEIGHT_IN_RANGE_SEARCH, terrain)?;

        // Here we have a valid position, but the point can have a big Z in some cases, so check the
        // angle between the two points: the triangle whose legs are the horizontal and vertical deltas.
        // The reference measures the horizontal leg with the X delta alone (`fabs(x - i_x)`), which
        // rejects every candidate due north or south of the origin and inflates the slope of every
        // near-north/south one. The full 2-D distance is used here; see UPSTREAM_BUGS.md (random
        // ground points due north or south of the origin are always rejected).
        let ab = (origin.0 - x).hypot(origin.1 - y);
        let ac = (origin.2 - z).abs();
        if ab > 0.0 && (ac / ab).atan() < MAX_SLOPE_IN_RADIAN {
            return Some((x, y, z));
        }
        None
    }

    /// A random position within `radius` of `origin` for `mover`, dispatched exactly as the reference
    /// does: an airborne mover gets an air point, a swimmer standing in water a submerged one, and
    /// everything else a reachable ground point. `radius` is widened to at least one yard.
    ///
    /// `None` when the single sample the reference draws finds nothing usable (no ground below, too
    /// thin a water column, too steep a climb) — callers retry, as the reference's do.
    ///
    /// `terrain` is the `.map` grid height at an `(x, y)` (`GridMap::getHeight`, `None` off the
    /// grid): this crate holds no terrain grid, and the collision tiles hold only placed models, so
    /// the caller lends it for the sampled point's height reconciliation.
    ///
    /// Resident-only: a sample that lands in a tile which is not resident is answered by the grid
    /// alone, as the reference answers with vmaps off. The owning
    /// [`NavMap::reachable_random_point`] loads the origin's neighbourhood first.
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetReachableRandomPosition`
    #[must_use]
    pub fn reachable_random_point(
        &self,
        origin: NavPoint,
        radius: f32,
        mover: RandomMover,
        random_range: bool,
        mut terrain: impl FnMut(f32, f32) -> Option<f32>,
    ) -> Option<NavPoint> {
        // Define 1 as the minimum radius for a random position.
        let radius = if radius < MIN_RANDOM_RADIUS {
            MIN_RANDOM_RADIUS
        } else {
            radius
        };
        let sample = DiskSample::draw(radius, random_range);
        if mover.is_flying {
            return self.random_point_in_the_air(origin, radius, sample, &mut terrain);
        }
        match mover.liquid_level {
            Some(level) if mover.is_swimming => {
                self.random_point_under_water(origin, radius, level, sample, &mut terrain)
            }
            _ => self.reachable_random_point_on_ground(origin, sample, &mut terrain),
        }
    }
}

/// Soft target for resident ADT tiles per map. The eviction pass ([`evict_to_cap`](NavMap::evict_to_cap))
/// trims *idle* tiles back toward this, but NEVER evicts a tile in the live working set (touched within
/// [`EVICT_GRACE`]) — evicting a tile that is about to be re-queried just forces an immediate rebuild,
/// and with a whole continent's worth of movers that reload runs back-to-back and pegs the per-map
/// builder thread at 100% (the "nav-build-<Map> at 99% with the world barely populated" burn). So the
/// resident set is allowed to grow to the ACTIVE working set (bounded by [`resident_tile_hard_cap`]);
/// the distance/idle sweep ([`evict_idle`](NavMap::evict_idle)) reclaims tiles once movement leaves them.
const RESIDENT_TILE_CAP: usize = 48;

/// Default absolute ceiling on resident tiles per map — the memory backstop. Above this, eviction
/// drops the least-recently-used tile REGARDLESS of recency, so a pathological fan-out can never grow
/// unbounded. A resident continental ADT is heavy (its collision geometry + BVH + detail-height mesh
/// run ~15-25 MB), so this default keeps ONE busy map to roughly 2-3 GB — sized for a modest
/// (8-16 GB) host. A map whose *active working set* is smaller uses proportionally less; only a very
/// spread-out population (hundreds of bots roaming a whole continent) reaches the ceiling, and there
/// the least-recently-used overflow is trimmed (a little builder churn) rather than the whole set
/// thrashing. Large deployments with RAM to spare raise it via [`RESIDENT_TILE_HARD_CAP_ENV`].
const RESIDENT_TILE_HARD_CAP_DEFAULT: usize = 128;

/// Env override for [`RESIDENT_TILE_HARD_CAP_DEFAULT`] — the per-map resident-tile ceiling. Operators
/// trade memory for builder CPU: raise it (a 64 GB host serving a continent-wide bot population sets
/// e.g. 320 for zero reload churn), or lower it on a tiny host. Parsed once; an unset/invalid value
/// falls back to the default.
const RESIDENT_TILE_HARD_CAP_ENV: &str = "OMANGOS_NAV_MAX_RESIDENT_TILES";

/// The effective per-map resident-tile ceiling: [`RESIDENT_TILE_HARD_CAP_ENV`] if set to a value at
/// least [`RESIDENT_TILE_CAP`], else [`RESIDENT_TILE_HARD_CAP_DEFAULT`]. Read once and cached.
fn resident_tile_hard_cap() -> usize {
    static CAP: OnceLock<usize> = OnceLock::new();
    *CAP.get_or_init(|| {
        std::env::var(RESIDENT_TILE_HARD_CAP_ENV)
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n >= RESIDENT_TILE_CAP)
            .unwrap_or(RESIDENT_TILE_HARD_CAP_DEFAULT)
    })
}

/// A tile touched within this window is part of the live working set: some mover is pathing/​LoS-ing
/// through it right now, so evicting it would trigger an instant rebuild (thrash). [`evict_to_cap`]
/// keeps such tiles resident even past the soft cap. Comfortably longer than a movement re-path
/// interval so a tile a bot crosses every few hundred ms is never dropped mid-traversal.
const EVICT_GRACE: Duration = Duration::from_secs(4);

/// The largest ADT Manhattan span a single cross-ADT query will stitch. Real follow / chase /
/// `move_to` legs are short — at most an adjacent-seam crossing — so this only needs to cover a small
/// neighbourhood; a far wander target beyond it fails open (straight-leg) rather than requesting and
/// holding a wide band of big tiles resident for one query. Keeps the stitched rectangle (≤ this per
/// axis) well under [`RESIDENT_TILE_CAP`].
const CROSS_ADT_SPAN: i32 = 4;

/// A request to the background builder: build the tile at this ADT key.
type BuildRequest = (i32, i32);
/// A finished build handed back to the map thread: the key and its resolved artifacts.
type BuildResult = ((i32, i32), TileData);

/// Handle to this map's background tile-builder thread. The navmesh now loads as a zero-copy mmap
/// (~free — no read, no deserialize), but its pre-built collision BVH still deserializes (~12 ms),
/// enough to want off the map tick thread, so [`ensure_loaded`](NavMap::ensure_loaded) posts a request
/// here and the thread loads off-thread; the map fails open (straight legs / visible `LoS`) until the
/// tile arrives. Map-owned state joined by channels — no shared locks (ADR 0001). (A legacy
/// geometry-only `.navbvh` instead *rebuilds* the BVH at ~220 ms — see `nav_build::encode_collision`;
/// regenerate such tiles to avoid it.)
struct Builder {
    /// Requests to build a tile. Dropping this (in [`NavMap`]'s `Drop`) ends the builder loop.
    req: Sender<BuildRequest>,
    /// Finished tiles, drained on the map thread by [`drain_built`](NavMap::drain_built).
    done: Receiver<BuildResult>,
    /// The builder thread, joined on drop so it never outlives the map.
    handle: Option<JoinHandle<()>>,
}

/// One map's navigation mesh and line-of-sight geometry, pure-Rust backend.
///
/// Tiles load lazily and asynchronously: the map thread only ever *requests* a tile (off-thread
/// build) and *drains* finished ones, then evicts to track the active area (tiles near players /
/// recently queried) instead of holding the whole world resident. Resident memory therefore follows
/// player activity, matching the mmap'd-tile behaviour the C++ oracle got for free.
pub struct NavMap {
    nav_dir: PathBuf,
    map_name: String,
    /// Resident tiles, keyed as [`nav_geom::tile_of`] — identical to the namigator backend's dedupe.
    tiles: HashMap<(i32, i32), Resident>,
    /// Tiles whose build the [`Builder`] is currently running, so a burst of queries against the
    /// same cold tile posts exactly one request.
    pending: HashSet<(i32, i32)>,
    /// The background builder thread + its channels.
    builder: Builder,
    /// Every available tile has been preloaded synchronously (via [`load_all`](Self::load_all)); a
    /// test-only eager path that disables the async request/evict machinery.
    all_loaded: bool,
    /// The placed game-object models on this map — the reference's `Map::m_dyn_tree`. Map-owned and
    /// mutated only from the map thread, like every other field here.
    dynamic: DynamicModels,
    /// The display models this nav directory offers, shared with every other map task.
    go_models: Arc<GameObjectModelStore>,
}

impl NavMap {
    /// Opens the generated navigation data for `map_name` under `nav_dir`.
    ///
    /// Cheap and non-blocking: no tiles are read here (only the map directory is listed). It spawns
    /// the background builder thread and returns immediately; tiles are built on demand as
    /// [`ensure_loaded`](Self::ensure_loaded) requests them. Until a requested tile arrives, queries
    /// fail open (the documented no-data path).
    ///
    /// A map directory with **no** tile artifacts is not an error — ADR 0005's fail-open means the
    /// server still runs, on straight legs and visible line of sight. It is, however, indistinguishable
    /// at runtime from a healthy map that has simply not been queried yet, so it is reported at `WARN`
    /// with the **absolute** resolved directory. Without that, a mistyped or wrongly-rooted `data_dir`
    /// (a relative path resolved against the wrong working directory is the classic case) produces a
    /// server whose navigation is entirely inert and completely silent about it.
    ///
    /// # Errors
    /// Returns [`NavError`] if the data is present but unreadable.
    ///
    /// # Panics
    /// Panics if the OS refuses to spawn the background builder thread.
    pub fn load(nav_dir: &Path, map_name: &str) -> Result<Self, NavError> {
        let map_dir = nav_build::map_dir(nav_dir, map_name);
        // Report the absolute path: the whole point is to expose a directory that resolved somewhere
        // other than the operator expected, which a relative rendering would hide.
        let shown = std::path::absolute(&map_dir).unwrap_or_else(|_| map_dir.clone());
        let tiles_on_disk = tile_keys_on_disk(nav_dir, map_name).len();
        if tiles_on_disk == 0 {
            tracing::warn!(
                map = map_name,
                dir = %shown.display(),
                "no nav tile artifacts for this map: every path, line-of-sight and mesh-height query \
                 will fail open (straight legs, visible sight, terrain-height fallback). Check the \
                 data directory, or build the map with `extractor nav`."
            );
        } else {
            tracing::debug!(
                map = map_name,
                tiles = tiles_on_disk,
                dir = %shown.display(),
                "nav tile artifacts available; tiles load on demand"
            );
        }

        let (req_tx, req_rx) = std::sync::mpsc::channel::<BuildRequest>();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<BuildResult>();
        let nd = nav_dir.to_path_buf();
        let mn = map_name.to_owned();
        // The builder blocks on `recv`, builds each requested tile off the map thread, and hands it
        // back. It ends when the request sender drops (map dropped) — recv then returns `Err`.
        let handle = std::thread::Builder::new()
            .name(format!("nav-build-{mn}"))
            .spawn(move || {
                while let Ok(key) = req_rx.recv() {
                    let data = build_tile(&nd, &mn, key);
                    if done_tx.send((key, data)).is_err() {
                        break; // map dropped its receiver; nothing left to serve.
                    }
                }
            })
            .expect("spawn nav builder thread");
        Ok(Self {
            nav_dir: nav_dir.to_path_buf(),
            map_name: map_name.to_owned(),
            tiles: HashMap::new(),
            pending: HashSet::new(),
            builder: Builder {
                req: req_tx,
                done: done_rx,
                handle: Some(handle),
            },
            all_loaded: false,
            dynamic: DynamicModels::new(),
            go_models: shared_gameobject_models(nav_dir),
        })
    }

    /// Builds a map whose navigation data is exactly the given line-of-sight occluders — the fixture
    /// seam for tests (here and in `world-core`) that must tell a **blocked** line of sight apart
    /// from the fail-open answer a map with no nav data gives. Without it a line-of-sight conjunct
    /// is indistinguishable in a harness, so a test written against it passes whether the conjunct
    /// is there or not.
    ///
    /// Each triangle is tagged WMO — the geometry class that blocks line of sight whatever
    /// `ignore_m2` the query passes — and filed into every ADT tile one of its vertices falls in, so
    /// a wall straddling a tile boundary still occludes from either side. There is no navmesh, so
    /// paths, heights and random points answer `None` exactly as they do for a tile carrying only a
    /// `.navbvh`. No builder thread is spawned and the map is marked fully loaded, so nothing can
    /// request or evict the fixture out from under a test.
    ///
    /// Use [`from_doodads`](Self::from_doodads) for geometry that must answer to the reference's
    /// `ignoreM2Model` switch instead.
    #[must_use]
    pub fn from_occluders(map_name: &str, occluders: &[[NavPoint; 3]]) -> Self {
        Self::from_tagged_occluders(map_name, occluders, nav_geom::TriTag::WMO, None, None)
    }

    /// [`from_occluders`](Self::from_occluders) with every triangle tagged as an **M2 doodad**: this
    /// geometry occludes only for a query that leaves `ignore_m2` clear ([`M2_BLOCKS`], the
    /// reference's default) and is transparent to one that sets it ([`IGNORE_M2`]). The fixture seam
    /// for pinning that the `ignoreM2Model` parameter is actually honoured.
    #[must_use]
    pub fn from_doodads(map_name: &str, occluders: &[[NavPoint; 3]]) -> Self {
        Self::from_tagged_occluders(map_name, occluders, nav_geom::TriTag::M2, None, None)
    }

    /// [`from_occluders`](Self::from_occluders) with every triangle tagged as belonging to an
    /// **indoor** WMO group, so [`is_indoors`](Self::is_indoors) answers `true` for any point
    /// standing above the geometry.
    ///
    /// The fixture seam for the rules that key off being under a roof — the `ONLY_OUTDOORS` cast
    /// refusal and the mount/Travel-Form aura strip — neither of which a test can otherwise reach,
    /// because `nav: None` and plain outdoor geometry both answer "not indoors".
    #[must_use]
    pub fn from_indoor_occluders(map_name: &str, occluders: &[[NavPoint; 3]]) -> Self {
        Self::from_tagged_occluders(
            map_name,
            occluders,
            nav_geom::TriTag::WMO.indoor(),
            None,
            None,
        )
    }

    /// [`from_occluders`](Self::from_occluders) with every triangle additionally recorded as
    /// belonging to one WMO group, so [`area_info`](Self::area_info) answers `group` over it.
    ///
    /// The fixture seam for pinning that a point inside a building resolves to the building's own
    /// `WMOAreaTable.dbc` area rather than the flat ADT area grid underneath it — the Ironforge case,
    /// which no synthetic map can reproduce from geometry alone because the association between a
    /// triangle and its group is exactly what the artifact stores.
    #[must_use]
    pub fn from_wmo_group(
        map_name: &str,
        occluders: &[[NavPoint; 3]],
        group: nav_geom::WmoGroupArea,
    ) -> Self {
        Self::from_tagged_occluders(
            map_name,
            occluders,
            nav_geom::TriTag::WMO,
            Some(group),
            None,
        )
    }

    /// [`from_wmo_group`](Self::from_wmo_group) with an `MLIQ` liquid volume hung off that group, so
    /// [`liquid_level`](Self::liquid_level) answers over it.
    ///
    /// The fixture seam for the WMO-only instances — Molten Core, Blackrock Depths, Gnomeregan,
    /// Blackfathom Deeps, the Sunken Temple — whose lava, slime and water exist *only* in the vmap
    /// and not in any `.map` liquid grid. `world_to_model` is identity, i.e. the caller gives the
    /// grid in world coordinates.
    #[must_use]
    pub fn from_wmo_liquid(
        map_name: &str,
        occluders: &[[NavPoint; 3]],
        group: nav_geom::WmoGroupArea,
        grid: &nav_geom::WmoLiquidGrid,
    ) -> Self {
        Self::from_tagged_occluders(
            map_name,
            occluders,
            nav_geom::TriTag::WMO,
            Some(group),
            Some(grid),
        )
    }

    /// Builds a map whose navigation data is exactly the TERRAIN navmesh the offline build generates
    /// from `tiles` — the fixture seam for tests (here and in `world-core`) that must route over a
    /// real walkable surface: a floor, a ledge with no way up, a steep ramp. The tiles are written as
    /// `.navtile` artifacts under `dir` (which the caller owns and may delete once this returns: the
    /// meshes are mapped) and made resident, each with the collision BVH of its placed models (the
    /// WMO and M2 triangles, exactly what the build's `.navbvh` keeps) — so a tile of terrain alone
    /// has none, and line of sight over it fails open. No builder thread is spawned and the map is
    /// marked fully loaded, so nothing can request or evict the fixture out from under a test.
    ///
    /// # Errors
    /// Returns [`NavError`] if a tile yields no navmesh or its artifact cannot be written or mapped.
    pub fn from_terrain(
        dir: &Path,
        map_name: &str,
        tiles: &[nav_geom::CollisionTile],
    ) -> Result<Self, NavError> {
        let mut map = Self::from_occluders(map_name, &[]);
        let now = Instant::now();
        let config = nav_build::TileBuildConfig::default();
        for tile in tiles {
            let key = tile.tile;
            let bytes = NavMesh::from_tile(nav_build::generate_navmesh(tile, &config)?, key)
                .with_agent_climb(config.walkable_climb_yards())
                .to_bytes()?;
            let path = nav_build::tile_path(dir, map_name, key, TileArtifact::Mesh);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|err| {
                    nav_query::QueryError::Load(format!("{}: {err}", parent.display()))
                })?;
            }
            std::fs::write(&path, bytes)
                .map_err(|err| nav_query::QueryError::Load(format!("{}: {err}", path.display())))?;
            let mesh = MeshHandle::open(&path, key)?;
            // The collision BVH the offline build writes beside the mesh: the tile's placed models
            // (WMO + M2) only, and none for a tile without any.
            let models = tile.query_geometry();
            let bvh = if models.tris.is_empty() {
                None
            } else {
                Some(Arc::new(CollisionBvh::from_bytes(
                    &nav_build::encode_collision(&models),
                )?))
            };
            map.tiles.insert(
                key,
                Resident {
                    data: TileData {
                        bvh,
                        mesh: Some(Arc::new(mesh)),
                    },
                    last_touch: now,
                },
            );
        }
        Ok(map)
    }

    fn from_tagged_occluders(
        map_name: &str,
        occluders: &[[NavPoint; 3]],
        tag: nav_geom::TriTag,
        group: Option<nav_geom::WmoGroupArea>,
        liquid: Option<&nav_geom::WmoLiquidGrid>,
    ) -> Self {
        let mut per_tile: HashMap<(i32, i32), Vec<[NavPoint; 3]>> = HashMap::new();
        for tri in occluders {
            let keys: HashSet<(i32, i32)> = tri.iter().map(|v| tile_of(v.0, v.1)).collect();
            for key in keys {
                per_tile.entry(key).or_default().push(*tri);
            }
        }

        let now = Instant::now();
        let tiles = per_tile
            .into_iter()
            .map(|(key, tris)| {
                let mut data = nav_build::CollisionData::default();
                // A tile carries the group table only when one was supplied; index 0 is then the
                // single group every triangle belongs to, and `NO_WMO_GROUP` otherwise.
                let group_index = match group {
                    Some(area) => {
                        data.groups.push(area);
                        0
                    }
                    None => nav_geom::NO_WMO_GROUP,
                };
                if let (Some(grid), false) =
                    (liquid.as_ref(), group_index == nav_geom::NO_WMO_GROUP)
                {
                    data.liquids.push(nav_geom::WmoLiquidVolume {
                        group: group_index,
                        grid: (*grid).clone(),
                        world_to_model: glam::Mat4::IDENTITY,
                    });
                }
                // Vertices are appended three at a time, so the next triangle's base index is just a
                // running count — no length cast, and the winding order the caller gave is kept.
                let mut base: u32 = 0;
                for tri in tris {
                    data.verts.extend(tri.iter().map(|v| [v.0, v.1, v.2]));
                    data.tris.push([base, base + 1, base + 2]);
                    data.tags.push(tag.bits());
                    data.tri_groups.push(group_index);
                    base += 3;
                }
                let resident = Resident {
                    data: TileData {
                        bvh: Some(Arc::new(CollisionBvh::from_data(&data))),
                        mesh: None,
                    },
                    last_touch: now,
                };
                (key, resident)
            })
            .collect();

        // A builder with both counterparts already dropped: requests fail (nothing is ever
        // requested — `all_loaded` short-circuits `ensure_key`) and the drain loop ends at once.
        let (req, _) = std::sync::mpsc::channel::<BuildRequest>();
        let (_, done) = std::sync::mpsc::channel::<BuildResult>();
        Self {
            nav_dir: PathBuf::new(),
            map_name: map_name.to_owned(),
            tiles,
            pending: HashSet::new(),
            builder: Builder {
                req,
                done,
                handle: None,
            },
            all_loaded: true,
            dynamic: DynamicModels::new(),
            go_models: Arc::new(GameObjectModelStore::empty()),
        }
    }

    /// Preloads every available ADT tile for this map, returning the count of tiles with nav data.
    ///
    /// # Errors
    /// Returns [`NavError`] if the bulk load fails. Missing artifacts are not an error (a map may
    /// have no nav data yet); individual unreadable tiles are logged and skipped.
    pub fn load_all(&mut self) -> Result<u32, NavError> {
        // Load every not-yet-resident ADT that has a nav artifact on disk.
        let keys: Vec<(i32, i32)> = self
            .available_tiles()
            .into_iter()
            .filter(|key| !self.tiles.contains_key(key))
            .collect();

        // Load every tile's artifacts in parallel: each `build_tile` deserializes the `.navbvh` BVH
        // (the `.navtile` navmesh is now a zero-copy mmap), so a whole continent is seconds
        // single-threaded. rayon spreads this one-time warmup across cores. Capture only the path/name
        // (both `Sync`), not `&self` — the builder's `Receiver` is `!Sync`.
        let (nav_dir, map_name) = (&self.nav_dir, &self.map_name);
        let built: Vec<((i32, i32), TileData)> = keys
            .par_iter()
            .map(|&key| (key, build_tile(nav_dir, map_name, key)))
            .collect();

        let mut count = 0u32;
        let now = Instant::now();
        for (key, data) in built {
            if data.bvh.is_some() || data.mesh.is_some() {
                count += 1;
            }
            self.tiles.insert(
                key,
                Resident {
                    data,
                    last_touch: now,
                },
            );
        }
        self.all_loaded = true;
        Ok(count)
    }

    /// Ensures the ADT tile containing world `(x, y)` is being loaded; call before querying around a
    /// position.
    ///
    /// Never loads inline (an ADT costs tens of ms — it must not run on the map tick thread). It drains
    /// any tiles the background builder has finished, then, for the target tile: if resident, marks
    /// it recently used; otherwise, if not already building, posts a build request. Until the tile
    /// arrives the caller's query fails open against whatever is resident.
    pub fn ensure_loaded(&mut self, x: f32, y: f32) {
        self.drain_built();
        self.ensure_key(tile_of(x, y));
    }

    /// Ensures the ADT tile `key` is being loaded (resident → refresh its touch time; not building →
    /// post a build). Does NOT drain — the caller drains once before a batch of keys (see
    /// [`cross_tile_route`](Self::cross_tile_route)).
    fn ensure_key(&mut self, key: (i32, i32)) {
        if self.all_loaded {
            return; // eager test path: every tile is already resident.
        }
        if let Some(res) = self.tiles.get_mut(&key) {
            res.last_touch = Instant::now();
            return;
        }
        if self.pending.contains(&key) {
            return; // build already in flight.
        }
        self.request(key);
    }

    /// Posts a build request for `key`, marking it pending so concurrent queries don't re-request.
    fn request(&mut self, key: (i32, i32)) {
        if self.builder.req.send(key).is_ok() {
            self.pending.insert(key);
        }
    }

    /// Drains every tile the background builder has finished into the resident set, then evicts back
    /// down to [`RESIDENT_TILE_CAP`]. Cheap and non-blocking (a `try_recv` loop).
    ///
    /// Each arrival is logged at `debug`. This is the one point where a map goes from answering
    /// nothing to answering from real geometry, and until it happens every query takes the same
    /// fail-open path a map with no data at all takes — so "did any tile ever land?" is otherwise
    /// unanswerable from outside the process, and a nav stack that silently loads nothing looks
    /// exactly like one that is merely idle. Volume is one line per tile load, not per query.
    fn drain_built(&mut self) {
        while let Ok((key, data)) = self.builder.done.try_recv() {
            self.pending.remove(&key);
            tracing::debug!(
                map = %self.map_name,
                tile = ?key,
                mesh = data.mesh.is_some(),
                bvh = data.bvh.is_some(),
                "nav tile resident"
            );
            self.tiles.insert(
                key,
                Resident {
                    data,
                    last_touch: Instant::now(),
                },
            );
        }
        // The eager `load_all` test path deliberately holds every tile; only the lazy runtime path
        // is capped.
        if !self.all_loaded {
            self.evict_to_cap();
        }
    }

    /// Trims resident tiles back toward [`RESIDENT_TILE_CAP`], evicting least-recently-touched first —
    /// but ONLY tiles idle beyond [`EVICT_GRACE`]. A tile in the live working set (touched within the
    /// grace window) is kept even past the soft cap, because evicting a tile a mover is actively pathing
    /// through would force an immediate rebuild — the reload thrash that pegs the builder thread. Above
    /// [`resident_tile_hard_cap`] the least-recently-used tile is dropped regardless of recency, as an
    /// absolute memory backstop. Dropping a tile's `Arc`s frees the shared navmesh/BVH once no other map
    /// task holds them (the process caches keep only a `Weak`), so eviction genuinely returns memory.
    fn evict_to_cap(&mut self) {
        // Memory backstop: force LRU eviction above the hard ceiling, recency notwithstanding.
        let hard_cap = resident_tile_hard_cap();
        while self.tiles.len() > hard_cap {
            let Some(victim) = self
                .tiles
                .iter()
                .min_by_key(|(_, r)| r.last_touch)
                .map(|(&k, _)| k)
            else {
                break;
            };
            self.tiles.remove(&victim);
        }
        // Soft trim: reclaim only idle tiles; stop as soon as the least-recently-used tile is still hot
        // (the whole resident set is the active working set — evicting any of it would just thrash).
        let now = Instant::now();
        while self.tiles.len() > RESIDENT_TILE_CAP {
            let Some((victim, last_touch)) = self
                .tiles
                .iter()
                .min_by_key(|(_, r)| r.last_touch)
                .map(|(&k, r)| (k, r.last_touch))
            else {
                break;
            };
            if now.duration_since(last_touch) < EVICT_GRACE {
                break; // LRU tile is still in use → everything resident is hot; keep it all.
            }
            self.tiles.remove(&victim);
        }
    }

    /// Proactively evicts tiles that are both idle (untouched for longer than `max_idle`) and far
    /// from every position in `centers` (beyond `keep_radius` yards of any). This is the
    /// player-tracking half of the residency policy: called periodically by the map loop with the
    /// live human-player positions, it reclaims tiles a bot pathed across and left behind, keeping
    /// resident memory tracking the active area rather than the high-water mark.
    ///
    /// A recently-touched tile is always kept (a bot may be mid-path on it), so this never fights an
    /// active query. With no `centers` (e.g. a bot-only map with no logged-in humans) every idle
    /// tile is far from "all zero" players, so idle tiles are reclaimed on the timer alone.
    pub fn evict_idle(&mut self, centers: &[(f32, f32)], keep_radius: f32, max_idle: Duration) {
        let now = Instant::now();
        let keep_sq = keep_radius * keep_radius;
        self.tiles.retain(|&(tx, ty), res| {
            if now.duration_since(res.last_touch) <= max_idle {
                return true; // hot: an active path may still be walking it.
            }
            let (cx, cy) = tile_center(tx, ty);
            centers.iter().any(|&(px, py)| {
                let (dx, dy) = (px - cx, py - cy);
                dx * dx + dy * dy <= keep_sq
            })
        });
    }

    /// The resident navmesh handle for the tile containing `(x, y)`, if any.
    fn tile_mesh(&self, x: f32, y: f32) -> Option<&MeshHandle> {
        self.tiles
            .get(&tile_of(x, y))
            .and_then(|t| t.data.mesh.as_deref())
    }

    /// The walkable path from `from` to `to`, or `None` when there is no route. Loads the tiles the
    /// query needs (`&mut`), then delegates the read-only planning to the resident-only
    /// [`LosView::find_path`] — so the loaded query is byte-identical to the resident view for the
    /// same tiles, one implementation. The facade straight-legs on `None`.
    pub fn find_path(&mut self, from: NavPoint, to: NavPoint) -> Option<Vec<NavPoint>> {
        self.warm_path(from, to);
        self.los_view().find_path(from, to)
    }

    /// Like [`find_path`](Self::find_path) but a dense, surface-hugging path. `None` with no route.
    pub fn find_path_smooth(&mut self, from: NavPoint, to: NavPoint) -> Option<Vec<NavPoint>> {
        self.warm_path(from, to);
        self.los_view().find_path_smooth(from, to)
    }

    /// The reference `PathFinder`'s route for a mover whose polygon filter is `filter`: loads the
    /// tiles the query needs, then plans over the resident view
    /// ([`LosView::find_path_filtered`]) — ends located within the search boxes, a partial route
    /// toward a goal out of reach.
    pub fn find_path_filtered(
        &mut self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
    ) -> Option<Vec<NavPoint>> {
        self.warm_path(from, to);
        self.los_view().find_path_filtered(from, to, filter)
    }

    /// The reference `PathFinder`'s straight-line route ([`LosView::route_straight_filtered`]):
    /// loads the tiles the query needs, then casts over the resident view.
    pub fn route_straight_filtered(
        &mut self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
        collision_width: f32,
    ) -> Option<FilteredRoute> {
        self.warm_path(from, to);
        self.los_view()
            .route_straight_filtered(from, to, filter, collision_width)
    }

    /// [`find_path_filtered`](Self::find_path_filtered) with the route's path type
    /// ([`LosView::route_filtered`]): loads the tiles the query needs, then plans over the resident
    /// view.
    pub fn route_filtered(
        &mut self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
    ) -> Option<FilteredRoute> {
        self.warm_path(from, to);
        let route = self.los_view().route_filtered(from, to, filter);
        if route.as_ref().is_none_or(|r| !r.complete) {
            self.warm_path_padded(from, to);
        }
        route
    }

    /// Requests (off-thread) every tile a `from`→`to` path query needs, so the subsequent resident-only
    /// [`LosView`] plan sees them once the builder delivers. This is the `&mut` tile-loading half of
    /// [`find_path`](Self::find_path); the actual planning is read-only and lives on the view. The
    /// batched movement leg planner calls this directly on the map thread to warm a leg's corridor
    /// before routing it read-only over the [`LosView`], so a held (not-yet-resident) leg still streams
    /// its tiles and is not stuck — identical to what `find_path` posts.
    ///
    /// Same-tile: just that ADT. Cross-ADT: every tile in the inclusive [`CROSS_ADT_SPAN`]-bounded
    /// rectangle between the endpoints (one drain up front, then request each) — a far target beyond
    /// the span requests nothing, since the view will fail open (straight-leg) rather than hold a wide
    /// band of big tiles resident for one query. Requesting is idempotent, so until the tiles arrive
    /// the view plans over whatever is resident and fails open, exactly as before.
    pub fn warm_path(&mut self, from: NavPoint, to: NavPoint) {
        let a = tile_of(from.0, from.1);
        let b = tile_of(to.0, to.1);
        if a == b {
            self.ensure_loaded(from.0, from.1);
            return;
        }
        if (a.0 - b.0).abs() + (a.1 - b.1).abs() > CROSS_ADT_SPAN {
            return; // beyond the stitch bound: the view fails open, so load nothing.
        }
        let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
        let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
        // Request every ADT in the inclusive rectangle (one drain up front).
        self.drain_built();
        for kx in x0..=x1 {
            for ky in y0..=y1 {
                self.ensure_key((kx, ky));
            }
        }
    }

    /// Requests the 1-tile-padded neighbourhood around `from`→`to` when a tight route came back
    /// incomplete, so a U-shaped detour across a tile seam (e.g. exiting Ironforge's Front Gate)
    /// streams its detour tile for the next query.
    fn warm_path_padded(&mut self, from: NavPoint, to: NavPoint) {
        let a = tile_of(from.0, from.1);
        let b = tile_of(to.0, to.1);
        if (a.0 - b.0).abs() + (a.1 - b.1).abs() > CROSS_ADT_SPAN {
            return;
        }
        let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
        let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
        self.drain_built();
        for kx in (x0 - 1)..=(x1 + 1) {
            for ky in (y0 - 1)..=(y1 + 1) {
                self.ensure_key((kx, ky));
            }
        }
    }

    /// [`route_filtered`](Self::route_filtered) biased away from avoid `zones`
    /// ([`LosView::route_filtered_avoiding`]): loads the tiles the query needs, then plans over the
    /// resident view, every polygon a zone touches costing that zone's multiplier to cross.
    pub fn route_filtered_avoiding(
        &mut self,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
        zones: &[AvoidZone],
    ) -> Option<FilteredRoute> {
        self.warm_path(from, to);
        let route = self
            .los_view()
            .route_filtered_avoiding(from, to, filter, zones);
        if route.as_ref().is_none_or(|r| !r.complete) {
            self.warm_path_padded(from, to);
        }
        route
    }

    /// Whether an unobstructed straight line connects `from` and `to`. Loads the endpoints' tiles,
    /// then fails open against whatever is resident. `ignore_m2` is the reference's `ignoreM2Model`
    /// ([`IGNORE_M2`] / [`M2_BLOCKS`]).
    pub fn line_of_sight(&mut self, from: NavPoint, to: NavPoint, ignore_m2: bool) -> bool {
        self.ensure_loaded(from.0, from.1);
        self.ensure_loaded(to.0, to.1);
        self.line_of_sight_loaded(from, to, ignore_m2)
    }

    /// Read-only line of sight without loading tiles. Blocked only if a resident tile's BVH blocks
    /// it; otherwise clear (fail open) — matching the facade's treatment of missing data.
    #[must_use]
    pub fn line_of_sight_loaded(&self, from: NavPoint, to: NavPoint, ignore_m2: bool) -> bool {
        self.los_view().line_of_sight(from, to, ignore_m2)
    }

    /// Whether the ADT tile containing `(x, y)` is currently resident in memory. Callers that
    /// memoise [`line_of_sight_loaded`](Self::line_of_sight_loaded) must skip caching when either
    /// endpoint's tile is not resident yet, so a fail-open `true` is not pinned after the tile
    /// finishes loading.
    #[must_use]
    pub fn is_tile_resident(&self, x: f32, y: f32) -> bool {
        self.tiles.contains_key(&tile_of(x, y))
    }

    /// The mesh height at `(x, y)` nearest `hint_z`, or `None` off-mesh.
    pub fn height_at(&mut self, x: f32, y: f32, hint_z: f32) -> Option<f32> {
        self.ensure_loaded(x, y);
        self.tile_mesh(x, y)?.height_at(x, y, hint_z)
    }

    /// [`LosView::get_height`] after requesting the tile under `(x, y)`: the reference's
    /// `Map::GetHeight` over the `.map` grid height `map_height`, this map's static models and its
    /// placed game objects.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetHeight`
    pub fn get_height(&mut self, x: f32, y: f32, z: f32, map_height: Option<f32>) -> Option<f32> {
        self.ensure_loaded(x, y);
        self.los_view().get_height(x, y, z, map_height)
    }

    /// [`LosView::height_in_range`] after requesting the tile under `(x, y)`: the reference's
    /// `Map::GetHeightInRange` over the `.map` grid height `map_height`, this map's static models and
    /// its placed game objects.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetHeightInRange`
    pub fn height_in_range(
        &mut self,
        x: f32,
        y: f32,
        z: f32,
        max_search: f32,
        map_height: Option<f32>,
    ) -> Option<f32> {
        self.ensure_loaded(x, y);
        self.los_view()
            .height_in_range(x, y, z, max_search, map_height)
    }

    /// A random walkable point within `radius` of `center`, or `None` off-mesh.
    pub fn random_point_around(&mut self, center: NavPoint, radius: f32) -> Option<NavPoint> {
        self.ensure_loaded(center.0, center.1);
        self.tile_mesh(center.0, center.1)?
            .random_point_around(center, radius)
    }

    /// A random walkable point within `radius` of `center` using only resident tiles. `None` when
    /// nothing is resident.
    #[must_use]
    pub fn random_point_around_resident(&self, center: NavPoint, radius: f32) -> Option<NavPoint> {
        self.los_view().random_point(center, radius)
    }

    /// Where a straight move `from`→`to` first meets an obstacle, or `None` when the leg is clear (the
    /// caller then keeps its own destination). Loads the endpoints' tiles, then delegates the read-only
    /// cast to [`LosView::hit_position`] — one implementation, as with `find_path`.
    ///
    /// This is what a server-driven forced move (charge, blink, knock-back landing) clamps against so
    /// it stops at the first wall instead of ending inside it.
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetHitPosition`
    pub fn hit_position(
        &mut self,
        from: NavPoint,
        to: NavPoint,
        modify_dist: f32,
    ) -> Option<NavPoint> {
        self.ensure_loaded(from.0, from.1);
        self.ensure_loaded(to.0, to.1);
        self.los_view().hit_position(from, to, modify_dist)
    }

    /// A random position within `radius` of `origin` for `mover` — air, underwater or ground per the
    /// mover's state. `None` when the single sample the reference draws finds nothing usable; callers
    /// retry, as the reference's do.
    ///
    /// Loads the origin's tile plus the four cardinal extremes of the sampling disk, so a mover near an
    /// ADT seam can still be handed a point across it (five hash lookups, requesting at most a couple
    /// of neighbour tiles the mover is about to need anyway). The read-only branch itself is
    /// [`LosView::reachable_random_point`], with `terrain` the `.map` grid height at an `(x, y)`.
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetReachableRandomPosition`
    pub fn reachable_random_point(
        &mut self,
        origin: NavPoint,
        radius: f32,
        mover: RandomMover,
        random_range: bool,
        terrain: impl FnMut(f32, f32) -> Option<f32>,
    ) -> Option<NavPoint> {
        let reach = if radius < MIN_RANDOM_RADIUS {
            MIN_RANDOM_RADIUS
        } else {
            radius
        };
        self.ensure_loaded(origin.0, origin.1);
        for (dx, dy) in [(reach, 0.0), (-reach, 0.0), (0.0, reach), (0.0, -reach)] {
            self.ensure_loaded(origin.0 + dx, origin.1 + dy);
        }
        self.los_view()
            .reachable_random_point(origin, radius, mover, random_range, terrain)
    }

    /// A `Sync`, read-only line-of-sight / walkable-point view over this map's currently-resident
    /// tiles. The bot-decide phase runs off the map thread over a borrowed `&MapData` that carries no
    /// nav; this hands those workers the resident tile geometry (`Arc<CollisionBvh>` / mesh handles,
    /// all `Sync`) so they can do real `LoS` and flee/safe-point sampling. The `!Sync` builder channels
    /// are left behind, so the view is `Sync`. Fails open exactly like the owning `NavMap` methods.
    #[must_use]
    pub fn los_view(&self) -> LosView<'_> {
        LosView {
            tiles: Some(&self.tiles),
            dynamic: Some(&self.dynamic),
        }
    }

    /// Places `display_id`'s collision model at `position` (yaw `orientation` radians, uniform
    /// `scale`), keyed by the owning game object's raw guid, with collision `enabled`. Returns
    /// whether a model was placed — `false` for a display with no collidable model, which is the
    /// reference's `GameObjectModel::construct` returning `nullptr` (the game object then simply has
    /// no `m_model` and never occludes).
    ///
    /// Re-placing an existing key relocates it.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::AddToWorld` /
    /// `UpdateModelPosition` → classic/src/game/Maps/Map.cpp `Map::InsertGameObjectModel`
    pub fn insert_gameobject_model(
        &mut self,
        key: u64,
        display_id: u32,
        position: NavPoint,
        orientation: f32,
        scale: f32,
        enabled: bool,
    ) -> bool {
        let Some(model) = self.go_models.model(display_id) else {
            self.dynamic.remove(key);
            return false;
        };
        self.dynamic
            .insert(key, model, position, orientation, scale, enabled);
        true
    }

    /// Removes a game object's placed model, if it had one.
    /// upstream: classic/src/game/Maps/Map.cpp `Map::RemoveGameObjectModel`
    pub fn remove_gameobject_model(&mut self, key: u64) {
        self.dynamic.remove(key);
    }

    /// Turns a placed model's collision on or off without removing it — a door opening stops
    /// occluding, a door closing starts again. Returns whether a placement was found.
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::UpdateCollisionState`
    pub fn set_gameobject_collision(&mut self, key: u64, enabled: bool) -> bool {
        self.dynamic.set_collision_enabled(key, enabled)
    }

    /// Whether a game object currently has a placed model.
    /// upstream: classic/src/game/Maps/Map.cpp `Map::ContainsGameObjectModel`
    #[must_use]
    pub fn contains_gameobject_model(&self, key: u64) -> bool {
        self.dynamic.contains(key)
    }

    /// How many game-object models are currently placed on this map.
    #[must_use]
    pub fn gameobject_model_count(&self) -> usize {
        self.dynamic.len()
    }

    /// Fixture seam: gives this map a collision model for `display_id` built from the given
    /// model-space triangles, so a test can place a game object and see it occlude without a client
    /// install. The counterpart of [`from_occluders`](Self::from_occluders) for the dynamic tree;
    /// only meaningful on a map built by it, whose model store starts empty.
    pub fn install_gameobject_model(&mut self, display_id: u32, triangles: &[[NavPoint; 3]]) {
        let mesh = &GameObjectMesh::from_triangles(triangles);
        // The store is shared by `Arc`; a fixture map owns its own, so this is the only writer.
        if let Some(store) = Arc::get_mut(&mut self.go_models) {
            store.install(display_id, mesh);
        } else {
            tracing::warn!(
                display_id,
                "refusing to install a fixture gameobject model into a shared store"
            );
        }
    }

    /// The walkable path across `display_id`'s model — a transport deck or an elevator car — from
    /// `from` to `to`, both in the model's own frame (a passenger's transport offset), as dense
    /// surface-hugging points, for a mover whose polygon filter is `filter`. An end off the deck
    /// is located within the reference's search boxes and a goal the mover cannot reach gives a
    /// partial route ([`NavMesh::find_path_filtered`]). `None` when the display has no model navmesh
    /// or an end has no polygon in reach; the caller then takes the straight line, upstream's
    /// `BuildShortcut`.
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::SetCurrentNavMesh`
    /// (`m_navMeshQuery = mmap->GetModelNavMeshQuery(transport->GetDisplayId())`) →
    /// `PathFinder::BuildPolyPath`
    #[must_use]
    pub fn find_model_path(
        &self,
        display_id: u32,
        from: NavPoint,
        to: NavPoint,
        filter: PathFilter,
    ) -> Option<Vec<NavPoint>> {
        self.go_models
            .navmesh(display_id)?
            .find_path_filtered(from, to, filter)
    }

    /// Fixture seam: gives this map a navmesh for `display_id`'s model, generated from the given
    /// model-space triangles exactly as the offline build generates a transport's, so a test can
    /// walk a passenger across a deck without a client install. Only meaningful on a map built by
    /// [`from_occluders`](Self::from_occluders), whose model store starts empty.
    ///
    /// # Errors
    /// Returns [`NavError::Build`] when the triangles yield no walkable polygon.
    pub fn install_gameobject_navmesh(
        &mut self,
        display_id: u32,
        triangles: &[[NavPoint; 3]],
    ) -> Result<(), NavError> {
        let tile = nav_build::generate_model_navmesh(&GameObjectMesh::from_triangles(triangles))?;
        let mesh = NavMesh::from_model_tile(tile);
        if let Some(store) = Arc::get_mut(&mut self.go_models) {
            store.install_navmesh(display_id, mesh);
        } else {
            tracing::warn!(
                display_id,
                "refusing to install a fixture gameobject navmesh into a shared store"
            );
        }
        Ok(())
    }

    /// The `WMOAreaTable.dbc` key of the building interior `point` sits in, or `None` when no WMO
    /// surface is below it (open terrain, or no nav data for the tile — the ADR 0005 fail-open path).
    ///
    /// This is the whole of `VMapManager2::getAreaInfo` on our side: it loads the containing tile and
    /// runs the collision BVH's downward probe. The caller pairs the returned triple with
    /// `WMOAreaTable.dbc` to get an area id, and compares
    /// [`ground_z`](nav_query::AreaInfo::ground_z) against the terrain grid — the "is there terrain
    /// between the player and the building?" guard `TerrainInfo::GetAreaInfo` adds on top.
    ///
    /// upstream: classic/src/game/vmap/VMapManager2.cpp `VMapManager2::getAreaInfo`
    pub fn area_info(&mut self, point: NavPoint) -> Option<AreaInfo> {
        self.ensure_loaded(point.0, point.1);
        self.area_info_resident(point)
    }

    /// [`area_info`](Self::area_info) over **already-resident tiles only**: it never requests a tile
    /// build, so a point in an unloaded ADT simply answers `None`.
    ///
    /// For bulk sweeps over points scattered across a whole map — a GM spawn listing bucketing
    /// thousands of rows by area — where the loading form would enqueue every ADT of a continent for
    /// a read whose answer is a display convenience.
    #[must_use]
    pub fn area_info_resident(&self, point: NavPoint) -> Option<AreaInfo> {
        match self.tiles.get(&tile_of(point.0, point.1)) {
            Some(Resident {
                data: TileData { bvh: Some(bvh), .. },
                ..
            }) => bvh.area_info(point),
            _ => None,
        }
    }

    /// The liquid the WMO group below `point` carries — lava in Molten Core, slime in Gnomeregan,
    /// the water of every WMO-only instance — or `None` when no building surface is below it (open
    /// terrain, or no nav data for the tile, the ADR 0005 fail-open path, in which case the caller
    /// answers from the `.map` liquid grid alone exactly as it did before nav existed).
    ///
    /// This is the whole of `VMapManager2::GetLiquidLevel` on our side: load the containing tile and
    /// run the collision BVH's downward probe. The caller applies the reference's `ReqLiquidType`
    /// mask, the `LiquidType.dbc` flag lookup, and the level-vs-floor geometry.
    ///
    /// upstream: classic/src/game/vmap/VMapManager2.cpp `VMapManager2::GetLiquidLevel`
    pub fn liquid_level(&mut self, point: NavPoint) -> Option<LiquidInfo> {
        self.ensure_loaded(point.0, point.1);
        self.liquid_level_resident(point)
    }

    /// [`liquid_level`](Self::liquid_level) over **already-resident tiles only**: it never requests a
    /// tile build, so a point in an unloaded ADT simply answers `None`.
    #[must_use]
    pub fn liquid_level_resident(&self, point: NavPoint) -> Option<LiquidInfo> {
        match self.tiles.get(&tile_of(point.0, point.1)) {
            Some(Resident {
                data: TileData { bvh: Some(bvh), .. },
                ..
            }) => bvh.liquid_level(point),
            _ => None,
        }
    }

    /// Whether `point` is inside an indoor WMO group; `None` if it cannot be determined (no BVH
    /// resident for the tile).
    pub fn is_indoors(&mut self, point: NavPoint) -> Option<bool> {
        self.ensure_loaded(point.0, point.1);
        let key = tile_of(point.0, point.1);
        match self.tiles.get(&key) {
            Some(Resident {
                data: TileData { bvh: Some(bvh), .. },
                ..
            }) => bvh.is_indoors(point),
            _ => None,
        }
    }

    /// Borrows every resident tile's navmesh handle keyed by ADT `(x, y)`, for the `nav-viewer`
    /// inspector to render exactly the meshes this map answers queries against. Read-only tooling
    /// accessor.
    #[doc(hidden)]
    pub fn debug_resident_tiles(&self) -> impl Iterator<Item = ((i32, i32), &MeshHandle)> {
        self.tiles
            .iter()
            .filter_map(|(&key, res)| res.data.mesh.as_deref().map(|mesh| (key, mesh)))
    }

    /// The ADT keys `(x, y)` that have a nav artifact on disk for this map (each ADT writes a `.navbvh`
    /// and/or `.navtile`), whether or not they are currently resident. The `nav-viewer` uses this to
    /// draw a top-down map of loadable regions without paying to build any tile. Read-only accessor.
    #[doc(hidden)]
    #[must_use]
    pub fn available_tiles(&self) -> Vec<(i32, i32)> {
        tile_keys_on_disk(&self.nav_dir, &self.map_name)
    }

    /// Drops every resident tile and loads a fresh window around `center` — the re-windowing primitive
    /// behind the viewer's click-to-load map, so hopping across a continent keeps only one bounded
    /// window resident instead of accumulating the whole map. Read-only tooling accessor.
    #[doc(hidden)]
    pub fn debug_reload_window(&mut self, center: (f32, f32), adt_radius: i32) -> u32 {
        self.tiles.clear();
        self.all_loaded = false;
        self.load_window(center, adt_radius)
    }

    /// Synchronously loads the square of ADT tiles within `adt_radius` of the tile containing
    /// `center`, returning the number that had nav data. Bypasses the async builder (the viewer wants
    /// a bounded region resident up front) and freezes eviction so the window stays put — the offline
    /// analogue of [`load_all`](Self::load_all) for a continent where loading every tile is too heavy.
    /// Read-only tooling accessor.
    #[doc(hidden)]
    pub fn load_window(&mut self, center: (f32, f32), adt_radius: i32) -> u32 {
        let (cx, cy) = tile_of(center.0, center.1);
        let mut keys: Vec<(i32, i32)> = Vec::new();
        for kx in (cx - adt_radius)..=(cx + adt_radius) {
            for ky in (cy - adt_radius)..=(cy + adt_radius) {
                if !self.tiles.contains_key(&(kx, ky)) {
                    keys.push((kx, ky));
                }
            }
        }
        let (nav_dir, map_name) = (&self.nav_dir, &self.map_name);
        let built: Vec<((i32, i32), TileData)> = keys
            .par_iter()
            .map(|&key| (key, build_tile(nav_dir, map_name, key)))
            .collect();
        let now = Instant::now();
        let mut count = 0u32;
        for (key, data) in built {
            if data.bvh.is_some() || data.mesh.is_some() {
                count += 1;
            }
            self.tiles.insert(
                key,
                Resident {
                    data,
                    last_touch: now,
                },
            );
        }
        // Hold the window resident: with `all_loaded` set, queries never request or evict tiles, so a
        // path outside the loaded window simply fails open (there is nothing more to render anyway).
        self.all_loaded = true;
        count
    }
}

/// The world-frame centre of ADT tile `(tx, ty)`. Tile indices decrease as the world coordinate
/// increases (`WoW`'s grid origin is at the map's high corner), so the high corner of the tile is
/// `(32 - t) * ADT_SIZE` and its centre is half an ADT further in. Inverse of [`nav_geom::tile_of`].
fn tile_center(tx: i32, ty: i32) -> (f32, f32) {
    #[expect(
        clippy::cast_precision_loss,
        reason = "ADT tile indices are small integers, exactly representable in f32"
    )]
    let corner = |t: i32| (32 - t) as f32 * ADT_SIZE;
    (corner(tx) - ADT_SIZE * 0.5, corner(ty) - ADT_SIZE * 0.5)
}

impl Drop for NavMap {
    fn drop(&mut self) {
        // End the builder loop by dropping the request sender (replace it with a throwaway so the
        // real one drops now), then join so the thread never outlives the map.
        let (dead, _) = std::sync::mpsc::channel();
        drop(std::mem::replace(&mut self.builder.req, dead));
        if let Some(handle) = self.builder.handle.take() {
            let _ = handle.join();
        }
    }
}

/// The ADT keys that have a `.navtile` and/or `.navbvh` under `<nav_dir>/rnav/<map_name>/`, whether
/// or not any of them is resident. Free-standing so [`NavMap::load`] can size up a map's data before
/// it owns a `NavMap`.
fn tile_keys_on_disk(nav_dir: &Path, map_name: &str) -> Vec<(i32, i32)> {
    let dir = nav_build::map_dir(nav_dir, map_name);
    let mut keys: Vec<(i32, i32)> = Vec::new();
    let mut seen = HashSet::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let is_nav_artifact = path.extension().is_some_and(|ext| {
                ext == TileArtifact::Bvh.extension() || ext == TileArtifact::Mesh.extension()
            });
            if is_nav_artifact
                && let Some(key) = tile_key_from_stem(&path)
                && seen.insert(key)
            {
                keys.push(key);
            }
        }
    }
    keys
}

/// Parses the `(x, y)` ADT key out of a `<xx>_<yy>.<ext>` artifact path.
fn tile_key_from_stem(path: &Path) -> Option<(i32, i32)> {
    let stem = path.file_stem()?.to_str()?;
    let (x, y) = stem.split_once('_')?;
    Some((x.parse().ok()?, y.parse().ok()?))
}

/// Builds the navigation artifacts for one map — the offline `bin/extractor nav` step.
///
/// `data_dir` is the client's `Data` directory; `output_dir` receives the per-tile `.navbvh` +
/// `.navtile` artifacts. Each tile is built under its config from `generator` — the reference
/// generator's per-map / per-tile Recast overrides, keyed by the map's `Map.dbc` id.
///
/// # Errors
/// Returns [`NavError`] if the build fails.
pub fn build_nav_data(
    data_dir: &Path,
    output_dir: &Path,
    map: NavBuildMap<'_>,
    generator: &GeneratorConfig,
    threads: u32,
) -> Result<(), NavError> {
    // Map-independent, so it is written once and skipped on every later map of the same run.
    build_gameobject_models(data_dir, output_dir, ModelArtifact::KeepExisting)?;
    nav_build::build_nav_data(
        data_dir,
        output_dir,
        map,
        generator,
        threads,
        encode_flattened_mesh,
    )?;
    Ok(())
}

/// What [`build_gameobject_models`] does with an artifact that is already on disk.
///
/// The distinction is the reference's two callers: the vmap extractor's `main` runs
/// `ExtractGameobjectModels()` once per invocation and truncates its output every time, whereas the
/// per-map nav build here would otherwise redo that map-independent work for all ~40 maps of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelArtifact {
    /// Leave an existing artifact alone — the per-map nav build's form, so only the first map of a
    /// run pays for it.
    KeepExisting,
    /// Re-extract and overwrite unconditionally — the dedicated extractor pass's form, which is what
    /// an operator re-running after a client patch needs.
    Regenerate,
}

/// Writes [`GAMEOBJECT_MODELS_FILE`] under `output_dir`: every `GameObjectDisplayInfo` model that
/// carries collision geometry, so the server can occlude with the game objects it spawns.
///
/// This is map-independent — it reads no map data at all and touches nothing under `rnav/` — so it
/// is safe to run against a data root whose navmeshes are already built. `mode` decides whether an
/// artifact already on disk is kept or replaced.
///
/// # Errors
/// Returns [`NavError`] if the client data cannot be read or the artifact cannot be written.
///
/// upstream: `classic/contrib/vmap_extractor/vmapextract/vmapexport.cpp` (its
/// `ExtractGameobjectModels()` call)
pub fn build_gameobject_models(
    data_dir: &Path,
    output_dir: &Path,
    mode: ModelArtifact,
) -> Result<(), NavError> {
    let path = output_dir.join(GAMEOBJECT_MODELS_FILE);
    if mode == ModelArtifact::KeepExisting && path.exists() {
        // A data root built before the transport navmeshes existed gains them here too.
        build_gameobject_navmeshes(output_dir, mode)?;
        return Ok(());
    }
    let mut extractor = nav_geom::GeometryExtractor::open(data_dir)?;
    let models = extractor.gameobject_models()?;
    std::fs::create_dir_all(output_dir)
        .map_err(|err| NavError::Query(nav_query::QueryError::Load(err.to_string())))?;
    std::fs::write(&path, models.encode())
        .map_err(|err| NavError::Query(nav_query::QueryError::Load(err.to_string())))?;
    tracing::info!(
        displays = models.display_count(),
        path = %path.display(),
        "wrote gameobject collision models"
    );
    // The transport navmeshes are generated from these models, so fresh models mean fresh meshes.
    build_gameobject_navmeshes(output_dir, ModelArtifact::Regenerate)?;
    Ok(())
}

/// Writes the navmesh of every transport model — the boats, the zeppelin and the elevators of
/// [`nav_build::TRANSPORT_MODEL_DISPLAYS`] — to [`nav_build::model_navmesh_path`] under `nav_dir`,
/// generated from the [`GAMEOBJECT_MODELS_FILE`] already there. Returns how many were written.
///
/// Needs no client data and touches nothing under `rnav/`, so it can run against a populated data
/// root. A model the artifact lacks, or one with no walkable surface, is logged and skipped, as
/// upstream's generator prints and moves on; the server then shortcuts on that transport.
///
/// # Errors
/// Returns [`NavError`] if the model artifact is missing or unreadable, or a navmesh cannot be
/// written.
///
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::buildTransports` (the
/// `MoveMapGen --buildGameObjects` pass)
pub fn build_gameobject_navmeshes(nav_dir: &Path, mode: ModelArtifact) -> Result<usize, NavError> {
    let io = |err: std::io::Error| NavError::Query(nav_query::QueryError::Load(err.to_string()));
    let models = GameObjectModels::decode(
        &std::fs::read(nav_dir.join(GAMEOBJECT_MODELS_FILE)).map_err(io)?,
    )?;
    let mut written = 0;
    for (display_id, model_display) in nav_build::TRANSPORT_MODEL_DISPLAYS {
        let path = nav_build::model_navmesh_path(nav_dir, display_id);
        if mode == ModelArtifact::KeepExisting && path.exists() {
            continue;
        }
        let Some(model) = models.get(model_display) else {
            // 7087 is not in the 1.12 client; upstream's generator prints "Unable to open file".
            tracing::info!(
                display_id,
                model_display,
                "transport model not in the model artifact; no navmesh"
            );
            continue;
        };
        let tile = match nav_build::generate_model_navmesh(model) {
            Ok(tile) => tile,
            Err(err) => {
                tracing::warn!(display_id, %err, "transport model navmesh not built");
                continue;
            }
        };
        let mesh = NavMesh::from_model_tile(tile);
        let bytes = mesh.to_bytes()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        std::fs::write(&path, bytes).map_err(io)?;
        tracing::info!(
            display_id,
            polygons = mesh.poly_count(),
            path = %path.display(),
            "wrote transport model navmesh"
        );
        written += 1;
    }
    Ok(written)
}

/// Encodes a generated navmesh tile into the runtime `.navtile`: flatten it into the world-space
/// `PolyNavMesh` query graph once here at build time, then rkyv-archive it (16-aligned body) so the
/// runtime maps it and queries the archive in place — no load-time deserialize at all. Handed to
/// `nav_build`'s build loop as its [`MeshEncoder`](nav_build::MeshEncoder), which cannot reach
/// `nav-query` itself (the crate cycle).
fn encode_flattened_mesh(
    tile: nav_build::NavmeshTile,
    adt: (i32, i32),
    climb: f32,
) -> Result<Vec<u8>, nav_build::BuildError> {
    NavMesh::from_tile(tile, adt)
        .with_agent_climb(climb)
        .to_bytes()
        .map_err(|err| nav_build::BuildError::Generate(err.to_string()))
}

#[cfg(test)]
impl NavMap {
    /// Test-only: requests the tile at `(x, y)` and blocks until the background builder has made it
    /// resident (or a short timeout elapses). Lets synchronous tests exercise the real async
    /// request/drain path instead of a bypass.
    fn ensure_loaded_blocking(&mut self, x: f32, y: f32) {
        let key = tile_of(x, y);
        for _ in 0..200 {
            self.ensure_loaded(x, y);
            if self.tiles.contains_key(&key) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Test-only: inserts a synthetic (empty-data) resident tile whose `last_touch` is `age` in the
    /// past, so `evict_to_cap`'s recency logic can be exercised without the builder thread or disk.
    fn insert_aged_tile(&mut self, key: (i32, i32), age: Duration) {
        let last_touch = Instant::now().checked_sub(age).unwrap_or_else(Instant::now);
        self.tiles.insert(
            key,
            Resident {
                data: TileData {
                    bvh: None,
                    mesh: None,
                },
                last_touch,
            },
        );
    }
}

/// Which route [`LosView::plan`] answers.
#[derive(Clone, Copy)]
enum Plan {
    /// The string-pulled corners ([`LosView::find_path`]).
    Corners,
    /// The dense surface-hugging path ([`LosView::find_path_smooth`]).
    Smooth,
    /// The reference `PathFinder`'s route under a mover's filter ([`LosView::find_path_filtered`]).
    Filtered(PathFilter),
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use nav_build::{NavmeshTile, SubMesh, TileArtifact, encode_collision, tile_path};
    use nav_geom::{CollisionTile, TriTag};
    use nav_query::NavMesh;

    use super::{DiskSample, IGNORE_M2, M2_BLOCKS, NavMap, RandomMover};

    #[test]
    fn empty_map_degrades_open() {
        let mut map = NavMap::load(Path::new("/nonexistent"), "Azeroth").expect("empty map opens");
        assert!(map.line_of_sight((0.0, 0.0, 0.0), (10.0, 10.0, 5.0), IGNORE_M2));
        assert!(map.line_of_sight_loaded((0.0, 0.0, 0.0), (10.0, 10.0, 5.0), IGNORE_M2));
        assert_eq!(map.find_path((0.0, 0.0, 0.0), (10.0, 10.0, 0.0)), None);
        assert_eq!(map.is_indoors((0.0, 0.0, 0.0)), None);
        assert_eq!(map.load_all().expect("load_all"), 0);
    }

    /// The fixture seam itself: a hand-built wall must occlude, and the same map without it must
    /// not. Anything asserting on a line-of-sight conjunct elsewhere in the workspace relies on
    /// this — a `from_occluders` map that failed open would make such a test green either way.
    #[test]
    fn an_occluder_fixture_blocks_line_of_sight_where_an_empty_one_does_not() {
        // A wall quad spanning the segment's midpoint at x = 5.
        let wall = [
            [(5.0, -5.0, -5.0), (5.0, 5.0, -5.0), (5.0, 5.0, 10.0)],
            [(5.0, -5.0, -5.0), (5.0, 5.0, 10.0), (5.0, -5.0, 10.0)],
        ];
        let walled = NavMap::from_occluders("Azeroth", &wall);
        assert!(
            !walled.line_of_sight_loaded((0.0, 0.0, 0.0), (10.0, 0.0, 0.0), IGNORE_M2),
            "a segment crossing the wall is blocked"
        );
        assert!(
            walled.line_of_sight_loaded((0.0, 0.0, 0.0), (1.0, 0.0, 0.0), IGNORE_M2),
            "a segment stopping short of the wall is clear"
        );
        assert!(
            NavMap::from_occluders("Azeroth", &[]).line_of_sight_loaded(
                (0.0, 0.0, 0.0),
                (10.0, 0.0, 0.0),
                IGNORE_M2
            ),
            "the same fixture with no occluders leaves the line clear"
        );
    }

    /// The `ignoreM2Model` parameter, end to end through the facade: a pair of points separated
    /// **only** by an M2 doodad is blocked for a query that leaves `ignore_m2` clear (the reference's
    /// default, [`M2_BLOCKS`]) and clear for one that sets it ([`IGNORE_M2`]). A WMO wall blocks
    /// either way, so the M2 arm is the only thing this can be measuring.
    ///
    /// upstream: classic/src/game/vmap/VMapManager2.cpp `VMapManager2::isInLineOfSight` →
    /// classic/src/game/vmap/WorldModel.cpp `WorldModel::IntersectRay`
    #[test]
    fn a_doodad_blocks_line_of_sight_only_when_m2_is_not_ignored() {
        // The same quad, once as a doodad and once as a building.
        let panel = [
            [(5.0, -5.0, -5.0), (5.0, 5.0, -5.0), (5.0, 5.0, 10.0)],
            [(5.0, -5.0, -5.0), (5.0, 5.0, 10.0), (5.0, -5.0, 10.0)],
        ];
        let (from, to) = ((0.0, 0.0, 0.0), (10.0, 0.0, 0.0));

        let doodads = NavMap::from_doodads("Azeroth", &panel);
        assert!(
            !doodads.line_of_sight_loaded(from, to, M2_BLOCKS),
            "ignoreM2Model = false: the doodad occludes"
        );
        assert!(
            doodads.line_of_sight_loaded(from, to, IGNORE_M2),
            "ignoreM2Model = true: the doodad is transparent"
        );

        // A WMO in the same place is opaque under both settings — the control.
        let walled = NavMap::from_occluders("Azeroth", &panel);
        assert!(!walled.line_of_sight_loaded(from, to, M2_BLOCKS));
        assert!(!walled.line_of_sight_loaded(from, to, IGNORE_M2));

        // …and the `&mut` tile-loading entry point composes the same way.
        let mut doodads = NavMap::from_doodads("Azeroth", &panel);
        assert!(!doodads.line_of_sight(from, to, M2_BLOCKS));
        assert!(doodads.line_of_sight(from, to, IGNORE_M2));
    }

    /// A four-sided pillar in model space, ±2 yards across and 25 yards tall — the shape of
    /// Sapphiron's ice block (`World\Goober\G_IceBlock.m2`: 20 collision vertices spanning
    /// x ∈ [-2.13, 1.60], y ∈ [-1.86, 1.70], z ∈ [-4.82, 24.11]).
    fn pillar() -> Vec<[crate::NavPoint; 3]> {
        let (h, lo, hi) = (2.0_f32, -1.0_f32, 24.0_f32);
        let corners = [(-h, -h), (h, -h), (h, h), (-h, h)];
        let mut tris = Vec::new();
        for i in 0..4 {
            #[expect(
                clippy::indexing_slicing,
                reason = "four corners, indices taken modulo four"
            )]
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            tris.push([(a.0, a.1, lo), (b.0, b.1, lo), (b.0, b.1, hi)]);
            tris.push([(a.0, a.1, lo), (b.0, b.1, hi), (a.0, a.1, hi)]);
        }
        tris
    }

    /// `Map::IsInLineOfSight` is `static && dynamic`: a placed game-object model occludes even where
    /// the map's own geometry does not, and stops occluding the moment it is removed. This is the
    /// engine half of Sapphiron's ice-block shelter.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::IsInLineOfSight`
    /// (`VMapManager::isInLineOfSight(...) && m_dyn_tree.isInLineOfSight(...)`)
    #[test]
    fn a_placed_gameobject_model_occludes_where_the_static_geometry_does_not() {
        /// Any display id; the fixture binds the mesh to it.
        const ICE_BLOCK_DISPLAY: u32 = 6752;
        /// The summoned object's guid, as the raw key the map tracks it by.
        const BLOCK_GUID: u64 = 0x0F00_0000_0000_0001;

        // No static occluders at all: every static answer is "clear".
        let mut map = NavMap::from_occluders("Naxxramas", &[]);
        map.install_gameobject_model(ICE_BLOCK_DISPLAY, &pillar());
        assert!(map.line_of_sight_loaded((0.0, 0.0, 2.0), (20.0, 0.0, 2.0), IGNORE_M2));

        assert!(
            map.insert_gameobject_model(
                BLOCK_GUID,
                ICE_BLOCK_DISPLAY,
                (10.0, 0.0, 0.0),
                0.0,
                1.0,
                true
            ),
            "the display has a collidable model"
        );
        assert!(map.contains_gameobject_model(BLOCK_GUID));
        assert!(
            !map.line_of_sight_loaded((0.0, 0.0, 2.0), (20.0, 0.0, 2.0), IGNORE_M2),
            "the placed block occludes the line through it"
        );
        assert!(
            map.line_of_sight_loaded((0.0, 12.0, 2.0), (20.0, 12.0, 2.0), IGNORE_M2),
            "a line beside it is still clear"
        );
        // …and the mutable, tile-loading entry point composes the same way.
        assert!(!map.line_of_sight((0.0, 0.0, 2.0), (20.0, 0.0, 2.0), IGNORE_M2));

        // An opened door stops occluding without leaving the tree.
        assert!(map.set_gameobject_collision(BLOCK_GUID, false));
        assert!(map.line_of_sight_loaded((0.0, 0.0, 2.0), (20.0, 0.0, 2.0), IGNORE_M2));
        assert!(map.set_gameobject_collision(BLOCK_GUID, true));

        map.remove_gameobject_model(BLOCK_GUID);
        assert!(!map.contains_gameobject_model(BLOCK_GUID));
        assert_eq!(map.gameobject_model_count(), 0);
        assert!(map.line_of_sight_loaded((0.0, 0.0, 2.0), (20.0, 0.0, 2.0), IGNORE_M2));
    }

    /// A display with no collidable model places nothing — the reference's
    /// `GameObjectModel::construct` returning `nullptr`, which leaves the game object with no
    /// `m_model` at all.
    #[test]
    fn a_display_with_no_model_places_nothing() {
        let mut map = NavMap::from_occluders("Naxxramas", &[]);
        assert!(!map.insert_gameobject_model(1234, 4321, (0.0, 0.0, 0.0), 0.0, 1.0, true));
        assert_eq!(map.gameobject_model_count(), 0);
        assert!(map.line_of_sight_loaded((-10.0, 0.0, 2.0), (10.0, 0.0, 2.0), IGNORE_M2));
    }

    /// A static wall and a dynamic block are `AND`ed, not substituted: with the static wall present
    /// the line is blocked whether or not a block is placed, and a placed block blocks a line the
    /// static geometry leaves open.
    #[test]
    fn the_static_and_dynamic_halves_are_anded() {
        let wall = [
            [(5.0, -5.0, -5.0), (5.0, 5.0, -5.0), (5.0, 5.0, 10.0)],
            [(5.0, -5.0, -5.0), (5.0, 5.0, 10.0), (5.0, -5.0, 10.0)],
        ];
        let mut map = NavMap::from_occluders("Naxxramas", &wall);
        map.install_gameobject_model(7, &pillar());
        // Through the wall: blocked by the static half alone.
        assert!(!map.line_of_sight_loaded((0.0, 0.0, 2.0), (10.0, 0.0, 2.0), IGNORE_M2));
        // Past the wall's edge (y = 20): static-clear, and clear overall until a block is placed.
        assert!(map.line_of_sight_loaded((0.0, 20.0, 2.0), (20.0, 20.0, 2.0), IGNORE_M2));
        map.insert_gameobject_model(1, 7, (10.0, 20.0, 0.0), 0.0, 1.0, true);
        assert!(!map.line_of_sight_loaded((0.0, 20.0, 2.0), (20.0, 20.0, 2.0), IGNORE_M2));
    }

    #[test]
    fn loads_a_bvh_tile_from_disk_and_blocks_los() {
        // Build a one-wall tile, write it as a .navbvh, then load through the facade.
        let dir = std::env::temp_dir().join(format!("navq-{}", std::process::id()));
        let key = (54, 30);
        let path = tile_path(&dir, "Azeroth", key, TileArtifact::Bvh);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");

        let mut tile = CollisionTile::empty(key);
        // A wall at a point inside tile (54,30): world X in (-12266,-11733], Y in (533,1067].
        let (wx, wy) = (-11800.0f32, 800.0f32);
        assert_eq!(nav_geom::tile_of(wx, wy), key);
        tile.push_triangle(
            v(wx, wy - 10.0, 0.0),
            v(wx, wy + 10.0, 0.0),
            v(wx, wy + 10.0, 20.0),
            TriTag::WMO,
        );
        tile.push_triangle(
            v(wx, wy - 10.0, 0.0),
            v(wx, wy + 10.0, 20.0),
            v(wx, wy - 10.0, 20.0),
            TriTag::WMO,
        );
        std::fs::write(&path, encode_collision(&tile)).expect("write");

        let mut map = NavMap::load(&dir, "Azeroth").expect("load");
        // Drive the async build to completion so the tile is resident before we assert on it.
        map.ensure_loaded_blocking(wx, wy);
        // A segment straddling the wall inside this tile is blocked.
        assert!(!map.line_of_sight((wx - 5.0, wy, 5.0), (wx + 5.0, wy, 5.0), IGNORE_M2));
        // A parallel segment away from the wall is clear.
        assert!(map.line_of_sight(
            (wx - 5.0, wy + 50.0, 5.0),
            (wx + 5.0, wy + 50.0, 5.0),
            IGNORE_M2
        ));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn instances_share_one_bvh_copy() {
        // Two NavMaps for the same map/tile stand in for two instances of the same dungeon.
        let dir = std::env::temp_dir().join(format!("navq-share-{}", std::process::id()));
        let key = (54, 30);
        let path = tile_path(&dir, "Azeroth", key, TileArtifact::Bvh);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        let (wx, wy) = (-11800.0f32, 800.0f32);
        let mut tile = CollisionTile::empty(key);
        tile.push_triangle(
            v(wx, wy, 0.0),
            v(wx, wy + 1.0, 0.0),
            v(wx, wy, 1.0),
            TriTag::WMO,
        );
        std::fs::write(&path, encode_collision(&tile)).expect("write");

        let mut a = NavMap::load(&dir, "Azeroth").expect("load a");
        let mut b = NavMap::load(&dir, "Azeroth").expect("load b");
        a.ensure_loaded_blocking(wx, wy);
        b.ensure_loaded_blocking(wx, wy);
        let arc_a = a
            .tiles
            .get(&key)
            .and_then(|t| t.data.bvh.clone())
            .expect("a has bvh");
        let arc_b = b
            .tiles
            .get(&key)
            .and_then(|t| t.data.bvh.clone())
            .expect("b has bvh");
        assert!(
            super::Arc::ptr_eq(&arc_a, &arc_b),
            "both instances must share a single BVH allocation"
        );

        // Dropping every strong reference frees the shared copy (the cache holds only a Weak).
        drop((a, b, arc_a, arc_b));
        let alive = super::BVH_CACHE.get().and_then(|c| {
            c.lock()
                .get(&(dir.clone(), "Azeroth".to_owned(), key))
                .and_then(super::Weak::upgrade)
        });
        assert!(
            alive.is_none(),
            "the shared BVH must be freed once all instances drop it"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    fn v(x: f32, y: f32, z: f32) -> glam::Vec3 {
        glam::Vec3::new(x, y, z)
    }

    #[test]
    fn eviction_keeps_the_hot_working_set_but_reclaims_idle_tiles() {
        use super::{EVICT_GRACE, RESIDENT_TILE_CAP, resident_tile_hard_cap};
        use std::time::Duration;

        let hard_cap = resident_tile_hard_cap();
        let mut map = NavMap::load(Path::new("/nonexistent"), "Azeroth").expect("map opens");

        // 1. A working set well above the soft cap, all recently touched → NONE evicted (evicting a hot
        //    tile is exactly the reload thrash that pegs the builder). Below the hard cap.
        let hot = RESIDENT_TILE_CAP * 2;
        assert!(hot < hard_cap);
        for i in 0..hot {
            map.insert_aged_tile(
                (i32::try_from(i).expect("small"), 0),
                Duration::from_millis(0),
            );
        }
        map.evict_to_cap();
        assert_eq!(
            map.tiles.len(),
            hot,
            "recently-touched tiles above the soft cap must be kept, not thrashed"
        );

        // 2. Now age them all past the grace window → the soft trim reclaims down to the soft cap.
        for r in map.tiles.values_mut() {
            r.last_touch = super::Instant::now()
                .checked_sub(EVICT_GRACE + Duration::from_secs(1))
                .expect("time in range");
        }
        map.evict_to_cap();
        assert_eq!(
            map.tiles.len(),
            RESIDENT_TILE_CAP,
            "idle tiles above the soft cap are reclaimed"
        );

        // 3. The hard ceiling is an absolute backstop: even an all-hot set is force-trimmed to it.
        map.tiles.clear();
        for i in 0..(hard_cap + 25) {
            map.insert_aged_tile(
                (i32::try_from(i).expect("small"), 1),
                Duration::from_millis(0),
            );
        }
        map.evict_to_cap();
        assert_eq!(
            map.tiles.len(),
            hard_cap,
            "the hard ceiling caps resident memory regardless of recency"
        );
    }

    /// A single-polygon `.navtile` for ADT `key`: one flat-ish 10×10-cell square (Recast `x,z ∈
    /// [0,10]` at `cell_size = 1`, height ramped along Recast +x so it isn't degenerate), flattened by
    /// [`NavMesh::from_tile`] and written in the runtime `.navtile` byte format. Mirrors the nav-query
    /// `one_square_tile` fixture so a resident-tile path query has something real to route on, without
    /// paying a full extraction. Its server footprint (`x = -z`, `y = -x`) is `[-10, 0]²` for ADT
    /// `(32, 32)` (that ADT's high corner is the map origin).
    fn write_square_navtile(dir: &Path, map_name: &str, key: (i32, i32)) {
        use glam::{U16Vec3, Vec3};
        use rerecast::{Aabb3d, AreaType, DetailNavmesh, PolygonNavmesh, SubMesh as DetailSubMesh};

        let poly = PolygonNavmesh {
            vertices: vec![
                U16Vec3::new(0, 0, 0),
                U16Vec3::new(10, 0, 0),
                U16Vec3::new(10, 0, 10),
                U16Vec3::new(0, 0, 10),
            ],
            polygons: vec![
                0,
                1,
                2,
                3,
                PolygonNavmesh::NO_INDEX,
                PolygonNavmesh::NO_INDEX,
            ],
            polygon_neighbors: vec![PolygonNavmesh::NO_CONNECTION; 6],
            flags: vec![0],
            regions: vec![rerecast::RegionId::default()],
            areas: vec![AreaType(63)],
            max_vertices_per_polygon: 6,
            aabb: Aabb3d {
                min: Vec3::new(0.0, 0.0, 0.0),
                max: Vec3::new(10.0, 10.0, 10.0),
            },
            cell_size: 1.0,
            cell_height: 1.0,
            border_size: 0,
            max_edge_error: 0.0,
        };
        let detail = DetailNavmesh {
            meshes: vec![DetailSubMesh {
                base_vertex_index: 0,
                vertex_count: 4,
                base_triangle_index: 0,
                triangle_count: 2,
            }],
            vertices: vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(10.0, 10.0, 0.0),
                Vec3::new(10.0, 10.0, 10.0),
                Vec3::new(0.0, 0.0, 10.0),
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
            triangle_flags: vec![0, 0],
        };
        let tile = NavmeshTile {
            submeshes: vec![SubMesh {
                sub: (0, 0),
                poly,
                detail,
            }],
        };
        let bytes = NavMesh::from_tile(tile, key)
            .to_bytes()
            .expect("encode navtile");
        let path = tile_path(dir, map_name, key, TileArtifact::Mesh);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, bytes).expect("write navtile");
    }

    /// A movement leg toward a goal the mover cannot reach — the top of a block with no way up —
    /// is the reference `PathFinder`'s partial route to the block's foot, from the owning map and
    /// the resident view alike; the complete-only query has no route at all.
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
    /// (`PATHFIND_INCOMPLETE`)
    #[test]
    fn a_filtered_route_to_an_unreachable_goal_is_partial() {
        let dir = std::env::temp_dir().join(format!("navq-partial-{}", std::process::id()));
        let key = (32, 32);
        let mut tile = CollisionTile::empty(key);
        let v = |x: f32, y: f32, z: f32| glam::Vec3::new(x, y, z);
        let mut quad = |a: glam::Vec3, b: glam::Vec3, c: glam::Vec3, d: glam::Vec3| {
            tile.push_triangle(a, b, c, TriTag::TERRAIN);
            tile.push_triangle(a, c, d, TriTag::TERRAIN);
        };
        // A floor over x -80..-6, y -40..-6, in 4-yard quads, and a 3-yard block on it whose top is
        // wider than the generator's minimum region (60² cells, 16 yards on a side).
        for i in 0..19 {
            for j in 0..9 {
                #[expect(clippy::cast_precision_loss, reason = "small quad indices")]
                let (x, y) = (-80.0 + i as f32 * 4.0, -40.0 + j as f32 * 4.0);
                let (x1, y1) = ((x + 4.0_f32).min(-6.0), (y + 4.0_f32).min(-6.0));
                quad(v(x, y, 0.0), v(x1, y, 0.0), v(x1, y1, 0.0), v(x, y1, 0.0));
            }
        }
        let (x0, y0, x1, y1, h) = (-34.0, -34.0, -10.0, -10.0, 3.0);
        quad(v(x0, y0, 0.0), v(x1, y0, 0.0), v(x1, y0, h), v(x0, y0, h));
        quad(v(x1, y0, 0.0), v(x1, y1, 0.0), v(x1, y1, h), v(x1, y0, h));
        quad(v(x1, y1, 0.0), v(x0, y1, 0.0), v(x0, y1, h), v(x1, y1, h));
        quad(v(x0, y1, 0.0), v(x0, y0, 0.0), v(x0, y0, h), v(x0, y1, h));
        quad(v(x0, y0, h), v(x1, y0, h), v(x1, y1, h), v(x0, y1, h));
        let mesh = nav_build::generate_navmesh(&tile, &nav_build::TileBuildConfig::default())
            .expect("walkable terrain");
        let bytes = NavMesh::from_tile(mesh, key)
            .to_bytes()
            .expect("encode navtile");
        let path = tile_path(&dir, "Azeroth", key, TileArtifact::Mesh);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, bytes).expect("write navtile");

        let mut map = NavMap::load(&dir, "Azeroth").expect("load");
        let (start, goal) = ((-70.0, -23.0, 0.0), (-12.0, -22.0, 3.0));
        map.ensure_loaded_blocking(start.0, start.1);
        assert_eq!(map.find_path_smooth(start, goal), None);
        let owner = map
            .find_path_filtered(start, goal, super::PathFilter::PLAYER)
            .expect("a partial route");
        let view = map
            .los_view()
            .find_path_filtered(start, goal, super::PathFilter::PLAYER);
        assert_eq!(view.as_ref(), Some(&owner), "the view plans the same route");
        let last = *owner.last().expect("points");
        assert!(last.2.abs() < 0.8, "it ends on the floor: {owner:?}");
        assert!(
            last.0 > x1 && last.0 < x1 + 2.0,
            "at the block's foot: {owner:?}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn resident_view_find_path_matches_the_owning_map_and_fails_open_off_tile() {
        // The resident-only `LosView::find_path_smooth` must be byte-identical to the owning
        // `NavMap::find_path_smooth` for resident endpoints (they now share one implementation), and
        // fail open (`None`) where the query's tile isn't resident — the whole point of the view the
        // parallel decider will hold.
        let dir = std::env::temp_dir().join(format!("navq-path-{}", std::process::id()));
        let key = (32, 32); // its high corner is the map origin, so the square footprint is [-10, 0]².
        write_square_navtile(&dir, "Azeroth", key);

        let mut map = NavMap::load(&dir, "Azeroth").expect("load");
        // Two on-mesh endpoints inside the square (server [-10, 0]²), both in the same resident ADT.
        let a = (-3.0f32, -3.0f32, 5.0f32);
        let b = (-7.0f32, -7.0f32, 5.0f32);
        assert_eq!(nav_geom::tile_of(a.0, a.1), key);
        assert_eq!(nav_geom::tile_of(b.0, b.1), key);
        map.ensure_loaded_blocking(a.0, a.1);

        // Resident endpoints: the owning `&mut` query and the read-only view return the SAME route.
        let owner_route = map.find_path_smooth(a, b);
        let view_route = map.los_view().find_path_smooth(a, b);
        assert!(
            owner_route.is_some(),
            "a route between two on-mesh points in a resident tile must exist"
        );
        assert_eq!(
            owner_route, view_route,
            "the resident-only view must return exactly the owning map's route"
        );

        // A tile that was never made resident: the view fails open (straight-leg), it does not load.
        let far = (11_500.0f32, 11_500.0f32, 0.0f32);
        assert_ne!(nav_geom::tile_of(far.0, far.1), key);
        assert_eq!(
            map.los_view()
                .find_path_smooth(far, (far.0 + 10.0, far.1 + 10.0, far.2)),
            None,
            "a query whose tile isn't resident must fail open, not panic or block"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The world frame of the collision fixture below: a flat terrain floor at `z = 0` around
    /// `(FX, FY)` and a WMO wall 40 yards east of it, all inside ADT `(54, 30)`.
    const FX: f32 = -11_800.0;
    const FY: f32 = 800.0;
    /// East offset of the fixture wall from `(FX, FY)`.
    const WALL_DX: f32 = 40.0;

    /// Writes a `.navbvh` for ADT `(54, 30)`: a 160×160-yard terrain floor at `z = 0` centred on
    /// `(FX, FY)`, plus a 20-yard-tall WMO wall at `x = FX + WALL_DX`. Terrain gives the height probes
    /// a real ground; the wall gives the hit-position query something to clamp against.
    fn write_floor_and_wall_bvh(dir: &Path) -> (i32, i32) {
        let key = (54, 30);
        assert_eq!(nav_geom::tile_of(FX, FY), key);
        let mut tile = CollisionTile::empty(key);
        let mut quad = |c: [[f32; 3]; 4], tag: TriTag| {
            let p = |q: [f32; 3]| v(q[0], q[1], q[2]);
            tile.push_triangle(p(c[0]), p(c[1]), p(c[2]), tag);
            tile.push_triangle(p(c[0]), p(c[2]), p(c[3]), tag);
        };
        quad(
            [
                [FX - 80.0, FY - 80.0, 0.0],
                [FX + 80.0, FY - 80.0, 0.0],
                [FX + 80.0, FY + 80.0, 0.0],
                [FX - 80.0, FY + 80.0, 0.0],
            ],
            TriTag::TERRAIN,
        );
        quad(
            [
                [FX + WALL_DX, FY - 20.0, 0.0],
                [FX + WALL_DX, FY + 20.0, 0.0],
                [FX + WALL_DX, FY + 20.0, 20.0],
                [FX + WALL_DX, FY - 20.0, 20.0],
            ],
            TriTag::WMO,
        );
        let path = tile_path(dir, "Azeroth", key, TileArtifact::Bvh);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        // What the offline build writes: `query_geometry` drops the terrain, which the `.map` grid
        // answers instead (nav-build `pipeline.rs`).
        std::fs::write(&path, encode_collision(&tile.query_geometry())).expect("write");
        key
    }

    /// The fixture's `.map` grid: flat ground at `z = 0` everywhere, the terrain the `.navbvh` no
    /// longer carries.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "stands in for `HeightMap::height_at`, which answers `None` off the grid"
    )]
    fn flat_grid(_x: f32, _y: f32) -> Option<f32> {
        Some(0.0)
    }

    /// The samplers read the ground from the `.map` grid the caller lends, not from the collision
    /// tile (which the offline build ships without terrain): with no grid there is no ground, so an
    /// air point over open terrain fails exactly as the reference's `ground > INVALID_HEIGHT` does.
    #[test]
    fn random_point_ground_comes_from_the_map_grid() {
        let dir = std::env::temp_dir().join(format!("navq-grid-{}", std::process::id()));
        write_floor_and_wall_bvh(&dir);
        let mut map = NavMap::load(&dir, "Azeroth").expect("load");
        map.ensure_loaded_blocking(FX, FY);
        let flying = RandomMover {
            is_flying: true,
            ..RandomMover::default()
        };
        assert_eq!(
            map.reachable_random_point((FX, FY, 1.0), 10.0, flying, true, |_, _| None),
            None,
            "no grid and no model under the point: no ground"
        );
        // A grid at z = 6 under the mover: the cylinder floor sinks below it, so Z is lifted to 8.5.
        let p = map
            .reachable_random_point((FX, FY, 1.0), 10.0, flying, true, |_, _| Some(6.0))
            .expect("the grid answers the ground");
        assert!((p.2 - 8.5).abs() < 1e-3, "z {} should be grid + 2.5", p.2);

        std::fs::remove_dir_all(&dir).ok();
    }

    /// `Map::GetHeightInRange` keeps each of the grid and vmap heights only within the search window
    /// of `z`, prefers the higher when both are in it unless the grid is nearer, and fails when
    /// neither is — measuring the true vertical distance, not the reference's distance between
    /// absolute heights (`UPSTREAM_BUGS.md`, `GetHeightInRange` measures the distance between absolute
    /// heights).
    #[test]
    fn height_in_range_reconciles_grid_and_vmap_within_the_window() {
        // Only the grid in range.
        assert_eq!(super::height_in_range(1.0, Some(0.0), None, 4.0), Some(0.0));
        // Only the vmap in range (the grid is a cavern floor far below).
        assert_eq!(
            super::height_in_range(1.0, Some(-30.0), Some(2.0), 4.0),
            Some(2.0)
        );
        // Both in range: a bridge deck above the grid wins.
        assert_eq!(
            super::height_in_range(1.0, Some(0.0), Some(2.5), 4.0),
            Some(2.5)
        );
        // Both in range, vmap below the grid but nearer `z`: the vmap still wins.
        assert_eq!(
            super::height_in_range(-0.5, Some(0.0), Some(-0.6), 4.0),
            Some(-0.6)
        );
        // Both in range, grid higher and nearer: the grid.
        assert_eq!(
            super::height_in_range(1.0, Some(0.5), Some(-2.0), 4.0),
            Some(0.5)
        );
        // Neither in range.
        assert_eq!(super::height_in_range(1.0, Some(10.0), None, 4.0), None);
        // A surface mirrored across z = 0 is six yards away, not zero.
        assert_eq!(super::height_in_range(3.0, Some(-3.0), None, 4.0), None);
        assert_eq!(super::height_in_range(3.0, None, Some(-3.0), 4.0), None);
    }

    /// `Map::GetHitPosition` clamps a leg at the first obstacle and reports "nothing hit" by leaving
    /// the caller's destination alone.
    #[test]
    fn hit_position_clamps_a_leg_at_the_first_wall() {
        let dir = std::env::temp_dir().join(format!("navq-hit-{}", std::process::id()));
        write_floor_and_wall_bvh(&dir);
        let mut map = NavMap::load(&dir, "Azeroth").expect("load");
        map.ensure_loaded_blocking(FX, FY);

        let src = (FX, FY, 5.0);
        let hit = map
            .hit_position(src, (FX + 60.0, FY, 5.0), -0.5)
            .expect("the wall is hit");
        assert!(
            (hit.0 - (FX + WALL_DX - 0.5)).abs() < 1e-2,
            "clamped x {} should sit half a yard short of the wall",
            hit.0
        );
        // Westward: nothing in the way, so the caller keeps its own destination.
        assert_eq!(map.hit_position(src, (FX - 60.0, FY, 5.0), -0.5), None);
        // Over the terrain floor: terrain is not vmap geometry and never blocks.
        assert_eq!(
            map.hit_position((FX - 10.0, FY, 1.0), (FX + 10.0, FY, 0.5), -0.5),
            None
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// `Map::GetRandomPointInTheAir` keeps the mover airborne: the sampled point stays in the
    /// `0.7 * radius` cylinder and is lifted 2.5 yards clear of the ground when the cylinder floor
    /// would sink below it.
    #[test]
    fn air_random_point_keeps_clear_of_the_ground() {
        let dir = std::env::temp_dir().join(format!("navq-air-{}", std::process::id()));
        write_floor_and_wall_bvh(&dir);
        let mut map = NavMap::load(&dir, "Azeroth").expect("load");
        map.ensure_loaded_blocking(FX, FY);
        let flying = RandomMover {
            is_flying: true,
            ..RandomMover::default()
        };

        // High above the floor: the cylinder floor (30 - 7) clears the ground, so Z is unchanged.
        let p = map
            .reachable_random_point((FX, FY, 30.0), 10.0, flying, true, flat_grid)
            .expect("an air point exists over the floor");
        assert!((p.2 - 30.0).abs() < 1e-3, "z {} should stay at 30", p.2);
        assert!(
            (p.0 - FX).hypot(p.1 - FY) <= 10.0 + 1e-3,
            "the point must stay inside the radius"
        );
        // Just off the deck: the cylinder floor sinks below the ground, so Z is lifted to ground+2.5.
        let p = map
            .reachable_random_point((FX, FY, 1.0), 10.0, flying, true, flat_grid)
            .expect("an air point exists over the floor");
        assert!(
            (p.2 - 2.5).abs() < 1e-3,
            "z {} should be lifted to 2.5",
            p.2
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// `Map::GetRandomPointUnderWater` keeps the mover submerged, and refuses when the water column
    /// between the ground and two yards below the surface is too thin to hold it.
    #[test]
    fn underwater_random_point_needs_a_water_column() {
        let dir = std::env::temp_dir().join(format!("navq-water-{}", std::process::id()));
        write_floor_and_wall_bvh(&dir);
        let mut map = NavMap::load(&dir, "Azeroth").expect("load");
        map.ensure_loaded_blocking(FX, FY);

        let deep = RandomMover {
            is_swimming: true,
            liquid_level: Some(20.0),
            ..RandomMover::default()
        };
        let p = map
            .reachable_random_point((FX, FY, 1.0), 10.0, deep, true, flat_grid)
            .expect("a submerged point exists");
        assert!((p.2 - 1.0).abs() < 1e-3, "z {} should stay at 1.0", p.2);

        // A puddle: ground + 0.5 is above (level - 2), so there is no room.
        let shallow = RandomMover {
            is_swimming: true,
            liquid_level: Some(0.4),
            ..RandomMover::default()
        };
        assert_eq!(
            map.reachable_random_point((FX, FY, 1.0), 10.0, shallow, true, flat_grid),
            None
        );

        // The same puddle under a mover that is wading, not swimming — what a player passes with
        // its own `MOVEFLAG_SWIMMING` clear — takes the ground branch and finds a point. Upstream
        // treats every player in water as swimming and refuses here; see `UPSTREAM_BUGS.md` (A
        // wading player is treated as swimming for a random point). The wader stands on the floor:
        // from a yard above it, a draw within 0.84 yd is steeper than the 50 degree slope gate and is
        // rightly refused, which made this assertion fail on some draws.
        let wading = RandomMover {
            is_swimming: false,
            liquid_level: Some(0.4),
            ..RandomMover::default()
        };
        assert!(
            map.reachable_random_point((FX, FY, 0.0), 10.0, wading, true, flat_grid)
                .is_some(),
            "a wader walks the puddle's floor"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// The ground branch's slope gate measures the horizontal leg as the full 2-D distance, so a
    /// flat candidate due north of the origin is accepted. Upstream measures the X delta alone and
    /// rejects it (`ab == 0`); fixed here, see `UPSTREAM_BUGS.md` (random ground points due north
    /// or south of the origin are always rejected).
    #[test]
    fn ground_random_point_accepts_a_due_north_candidate() {
        use std::f32::consts::FRAC_PI_2;

        let dir = std::env::temp_dir().join(format!("navq-ground-{}", std::process::id()));
        write_floor_and_wall_bvh(&dir);
        let mut map = NavMap::load(&dir, "Azeroth").expect("load");
        map.ensure_loaded_blocking(FX, FY);
        let view = map.los_view();
        let origin = (FX, FY, 0.0);

        // Due east: a flat floor, so the slope is 0 and the point is accepted.
        let east = view
            .reachable_random_point_on_ground(origin, DiskSample::at(0.0, 8.0), &mut flat_grid)
            .expect("a flat eastward candidate is reachable");
        assert!((east.0 - (FX + 8.0)).abs() < 1e-2);
        assert!(
            (east.2 - 0.0).abs() < 1e-2,
            "z {} should be the floor",
            east.2
        );

        // Due north: the same flat floor, eight yards up the Y axis, is just as walkable.
        let north = view
            .reachable_random_point_on_ground(
                origin,
                DiskSample::at(FRAC_PI_2, 8.0),
                &mut flat_grid,
            )
            .expect("a flat northward candidate is reachable");
        assert!((north.1 - (FY + 8.0)).abs() < 1e-2);
        assert!(
            (north.2 - 0.0).abs() < 1e-2,
            "z {} should be the floor",
            north.2
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// A deck in the model frame: a 30 × 20 floor and a bulkhead at x 3..5 leaving one gap at y > 6.
    fn bulkhead_deck() -> Vec<[(f32, f32, f32); 3]> {
        let floor = |x0: f32, y0: f32, x1: f32, y1: f32, z: f32| {
            [
                [(x0, y0, z), (x1, y0, z), (x1, y1, z)],
                [(x0, y0, z), (x1, y1, z), (x0, y1, z)],
            ]
        };
        let mut tris = floor(-15.0, -10.0, 15.0, 10.0, 0.0).to_vec();
        let (x0, y0, x1, y1, h) = (3.0, -10.0, 5.0, 6.0, 4.0);
        let quad = |a, b, c, d| [[a, b, c], [a, c, d]];
        tris.extend(quad((x0, y0, 0.0), (x1, y0, 0.0), (x1, y0, h), (x0, y0, h)));
        tris.extend(quad((x1, y0, 0.0), (x1, y1, 0.0), (x1, y1, h), (x1, y0, h)));
        tris.extend(quad((x1, y1, 0.0), (x0, y1, 0.0), (x0, y1, h), (x1, y1, h)));
        tris.extend(quad((x0, y1, 0.0), (x0, y0, 0.0), (x0, y0, h), (x0, y1, h)));
        tris.extend(floor(x0, y0, x1, y1, h));
        tris
    }

    /// The offline pass writes a navmesh for each transport model in the model artifact, and a map
    /// loaded from that nav directory reads it by display id and routes a passenger across it in
    /// the model's frame — the reference's `MoveMapGen --buildGameObjects` →
    /// `loadAllGameObjectModels` → `GetModelNavMeshQuery`. A display with no artifact has none.
    #[test]
    fn a_transport_model_navmesh_is_built_offline_and_queried_by_display_id() {
        let dir = std::env::temp_dir().join(format!("navq-gonav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        // A model artifact holding one mesh, bound to the boat display 3015 (layout per
        // `GameObjectModels::encode`).
        let mesh = nav_geom::GameObjectMesh::from_triangles(&bulkhead_deck());
        let mut navgo = b"OMGOMDL1".to_vec();
        let word = |out: &mut Vec<u8>, w: u32| out.extend_from_slice(&w.to_le_bytes());
        word(&mut navgo, 1);
        word(&mut navgo, u32::try_from(mesh.verts.len()).expect("small"));
        word(&mut navgo, u32::try_from(mesh.tris.len()).expect("small"));
        for v in &mesh.verts {
            for c in [v.x, v.y, v.z] {
                navgo.extend_from_slice(&c.to_le_bytes());
            }
        }
        for t in &mesh.tris {
            for &i in t {
                word(&mut navgo, i);
            }
        }
        word(&mut navgo, 1);
        word(&mut navgo, 3015);
        word(&mut navgo, 0);
        std::fs::write(dir.join(super::GAMEOBJECT_MODELS_FILE), navgo).expect("write");

        let written = super::build_gameobject_navmeshes(&dir, super::ModelArtifact::Regenerate)
            .expect("the model artifact reads");
        assert_eq!(written, 1, "only the boat's model is in the artifact");
        assert!(nav_build::model_navmesh_path(&dir, 3015).exists());

        let map = NavMap::load(&dir, "Nowhere").expect("load");
        let route = map
            .find_model_path(
                3015,
                (1.0, 0.0, 0.0),
                (8.0, 0.0, 0.0),
                super::PathFilter::PLAYER,
            )
            .expect("one deck");
        assert!(
            route.iter().any(|p| p.1 > 6.0),
            "routed through the gap: {route:?}"
        );
        assert_eq!(
            map.find_model_path(
                3031,
                (1.0, 0.0, 0.0),
                (8.0, 0.0, 0.0),
                super::PathFilter::PLAYER
            ),
            None,
            "a display with no model navmesh has no route"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}
