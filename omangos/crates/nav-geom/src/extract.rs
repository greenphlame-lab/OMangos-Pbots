//! The collision-geometry extractor: opens the client MPQ chain and assembles a [`CollisionTile`]
//! per ADT from terrain (+ WMO/M2 in later milestones).

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io::Cursor;
use std::path::Path;

use glam::Vec3;
use wow_dbc::DbcTable;
use wow_dbc::vanilla_tables::game_object_display_info::GameObjectDisplayInfo;
use wow_mpq::PatchChain;

use crate::gomodels::{GameObjectMesh, GameObjectModels};
use crate::model::ModelGeometry;
use crate::{CollisionTile, GeomError, coords, m2, terrain, tile_of, wdt, wmo};

/// The client MPQs the nav extractor reads, with patch-chain priorities (higher overrides lower).
/// Base archives at 0 (no overlap between them); the official patches on top. Missing archives are
/// skipped — a minimal install may lack some.
const NAV_ARCHIVES: &[(&str, i32)] = &[
    ("base.MPQ", 0),
    ("dbc.MPQ", 0),
    ("terrain.MPQ", 0),
    ("model.MPQ", 0),
    ("wmo.MPQ", 0),
    ("texture.MPQ", 0),
    ("misc.MPQ", 0),
    ("patch.MPQ", 100),
    ("patch-2.MPQ", 200),
];

impl From<wow_mpq::Error> for GeomError {
    fn from(err: wow_mpq::Error) -> Self {
        GeomError::Io(err.to_string())
    }
}

/// Reads 1.12.1 collision geometry out of a client install.
///
/// Owns the MPQ patch chain, so tile extraction is `&mut self` (the chain caches per-archive
/// state). One extractor serves a whole build run across maps and tiles.
pub struct GeometryExtractor {
    chain: PatchChain,
    /// Decoded model-local collision geometry, keyed by resolved file path. `None` records a file
    /// that is missing or carries no collision geometry, so it is not retried.
    wmo_cache: HashMap<String, Option<ModelGeometry>>,
    m2_cache: HashMap<String, Option<ModelGeometry>>,
    /// Per-map kind (terrain vs. global-WMO), parsed from the `.wdt` once and cached so every tile of
    /// a map does not re-read it.
    map_kind: HashMap<String, MapKind>,
    /// For a WMO-based map, the global WMO's collision geometry pre-bucketed into per-ADT
    /// [`CollisionTile`]s (a triangle appears in every tile its footprint overlaps). Built once on the
    /// first tile request for that map.
    wmo_map_tiles: HashMap<String, HashMap<(i32, i32), CollisionTile>>,
}

/// Whether a map is surfaced by per-tile ADTs or by a single global WMO.
enum MapKind {
    Terrain,
    GlobalWmo,
}

impl GeometryExtractor {
    /// Opens the client `Data` directory's MPQ chain.
    ///
    /// # Errors
    /// Returns [`GeomError`] if none of the expected archives could be opened.
    pub fn open(data_dir: &Path) -> Result<Self, GeomError> {
        let mut chain = PatchChain::new();
        let mut added = 0u32;
        for (name, priority) in NAV_ARCHIVES {
            let path = data_dir.join(name);
            if !path.exists() {
                continue;
            }
            chain.add_archive(&path, *priority)?;
            added += 1;
        }
        if added == 0 {
            return Err(GeomError::Io(format!(
                "no client MPQ archives found under {}",
                data_dir.display()
            )));
        }
        Ok(Self {
            chain,
            wmo_cache: HashMap::new(),
            m2_cache: HashMap::new(),
            map_kind: HashMap::new(),
            wmo_map_tiles: HashMap::new(),
        })
    }

    /// Extracts the collision geometry for one ADT tile of `map_name` (the `Map.dbc` internal name,
    /// e.g. `"Azeroth"`), keyed as [`tile_of`](crate::tile_of) `(world_x_block, world_y_block)`.
    ///
    /// Returns `None` when the tile has no ADT file (open water / off-map), matching how the server
    /// tolerates missing tiles.
    ///
    /// # Errors
    /// Returns [`GeomError`] if the ADT is present but cannot be parsed.
    pub fn extract_tile(
        &mut self,
        map_name: &str,
        tile: (i32, i32),
    ) -> Result<Option<CollisionTile>, GeomError> {
        // A WMO-based map (dungeon/raid with no ADTs) is served from the global WMO, pre-bucketed into
        // per-tile geometry on first request. A terrain map falls through to the ADT reader.
        if self.is_global_wmo_map(map_name)? {
            return Ok(self
                .wmo_map_tiles
                .get(map_name)
                .and_then(|tiles| tiles.get(&tile))
                .cloned());
        }

        let Some(bytes) = self.read_adt(map_name, tile)? else {
            return Ok(None);
        };
        let parsed =
            wow_adt::parse_adt(&mut Cursor::new(bytes)).map_err(|err| GeomError::Parse {
                kind: "ADT",
                detail: err.to_string(),
            })?;
        let wow_adt::ParsedAdt::Root(root) = parsed else {
            return Err(GeomError::Parse {
                kind: "ADT",
                detail: "not a monolithic vanilla root ADT".to_owned(),
            });
        };

        let mut out = CollisionTile::empty(tile);
        terrain::add_terrain(&mut out, &root, terrain::Portion::Entire)?;
        // A tile with a surface of its own also takes each neighbour's edge strip, terrain and
        // liquid, so its border sub-tiles voxelize the ground across the ADT edge. A neighbour with
        // no ADT, or one that does not parse, lends nothing (upstream's `loadMap` returning false).
        if !out.tris.is_empty() || !out.liquid_tris.is_empty() {
            for (key, portion) in terrain::Portion::neighbours(tile) {
                self.add_neighbour_strip(&mut out, map_name, key, portion)?;
            }
        }
        self.add_wmos(&mut out, &root);
        self.add_doodads(&mut out, &root);
        Ok(Some(out))
    }

    /// Appends the `portion` of neighbour ADT `key`'s terrain and liquid into `tile`. A key off the
    /// 64×64 grid, a missing ADT and one that does not parse lend nothing.
    ///
    /// upstream: classic/contrib/mmap/src/TerrainBuilder.cpp `TerrainBuilder::loadMap` (the
    /// `Spot portion` overload, for `LEFT` / `RIGHT` / `TOP` / `BOTTOM`)
    fn add_neighbour_strip(
        &mut self,
        tile: &mut CollisionTile,
        map_name: &str,
        key: (i32, i32),
        portion: terrain::Portion,
    ) -> Result<(), GeomError> {
        if !(0..64).contains(&key.0) || !(0..64).contains(&key.1) {
            return Ok(());
        }
        let Some(bytes) = self.read_adt(map_name, key)? else {
            return Ok(());
        };
        let root = match wow_adt::parse_adt(&mut Cursor::new(bytes)) {
            Ok(wow_adt::ParsedAdt::Root(root)) => root,
            Ok(_) => return Ok(()),
            Err(err) => {
                tracing::debug!(?key, %err, "neighbour ADT does not parse; it lends no edge strip");
                return Ok(());
            }
        };
        if let Err(err) = terrain::add_terrain(tile, &root, portion) {
            tracing::debug!(?key, %err, "neighbour ADT terrain unreadable; it lends no edge strip");
        }
        Ok(())
    }

    /// Appends every placed WMO's collision geometry into `tile`.
    fn add_wmos(&mut self, tile: &mut CollisionTile, root: &wow_adt::RootAdt) {
        for placement in &root.wmo_placements {
            let Some(model_ref) = root.wmos.get(placement.name_id as usize) else {
                continue;
            };
            let path = model_ref.clone();
            if !self.wmo_cache.contains_key(&path) {
                let geom = self.load_wmo(&path);
                self.wmo_cache.insert(path.clone(), geom);
            }
            if let Some(Some(geom)) = self.wmo_cache.get(&path) {
                let matrix = coords::wmo_transform(
                    placement.position,
                    placement.rotation,
                    placement.unique_id,
                );
                // `MODF.nameSet` is the reference's `ModelSpawn::adtId`, written per spawn.
                geom.append_transformed(tile, &matrix, u32::from(placement.name_set));
            }
        }
    }

    /// Appends every placed M2 doodad's collision geometry into `tile`.
    fn add_doodads(&mut self, tile: &mut CollisionTile, root: &wow_adt::RootAdt) {
        for placement in &root.doodad_placements {
            let Some(model_ref) = root.models.get(placement.name_id as usize) else {
                continue;
            };
            let path = m2::normalize_path(model_ref);
            if !self.m2_cache.contains_key(&path) {
                let geom = self.load_m2(&path);
                self.m2_cache.insert(path.clone(), geom);
            }
            if let Some(Some(geom)) = self.m2_cache.get(&path) {
                let matrix = coords::doodad_transform(
                    placement.position,
                    placement.rotation,
                    placement.scale,
                );
                // A doodad has no WMO group at all, so its name set is irrelevant — the reference's
                // model spawns likewise write `adtId = 0` ("not used for models").
                geom.append_transformed(tile, &matrix, 0);
            }
        }
    }

    /// Whether `map_name` is a WMO-based map (global WMO, no ADTs). Parses the `.wdt` once and caches
    /// the result; for a WMO-based map it also builds the per-tile geometry the first time.
    ///
    /// A map with no readable/parseable `.wdt` is treated as terrain (the ADT reader then finds no
    /// tiles), preserving the prior behaviour for odd/empty map slots.
    fn is_global_wmo_map(&mut self, map_name: &str) -> Result<bool, GeomError> {
        if let Some(kind) = self.map_kind.get(map_name) {
            return Ok(matches!(kind, MapKind::GlobalWmo));
        }

        let wdt_path = format!(r"World\Maps\{map_name}\{map_name}.wdt");
        let global_wmo = if self.chain.contains_file(&wdt_path) {
            let bytes = self.chain.read_file(&wdt_path)?;
            let parsed = wdt::parse_wdt(&bytes)?;
            if parsed.has_terrain {
                None
            } else {
                parsed.global_wmo
            }
        } else {
            None
        };

        let kind = match global_wmo {
            Some(gwmo) => {
                let tiles = self.build_global_wmo_tiles(&gwmo);
                tracing::info!(
                    map = %map_name,
                    wmo = %gwmo.name,
                    tiles = tiles.len(),
                    "WMO-based map: built global-WMO nav tiles"
                );
                self.wmo_map_tiles.insert(map_name.to_owned(), tiles);
                MapKind::GlobalWmo
            }
            None => MapKind::Terrain,
        };
        let is_wmo = matches!(kind, MapKind::GlobalWmo);
        self.map_kind.insert(map_name.to_owned(), kind);
        Ok(is_wmo)
    }

    /// Loads the global WMO, transforms it to world space once, and buckets its triangles into per-ADT
    /// [`CollisionTile`]s. A triangle is added to every tile whose footprint its XY bounds overlap, so
    /// a WMO spanning many ADTs is split exactly like a multi-ADT building would be, and each tile's
    /// navmesh generation sees its own portion.
    #[expect(
        clippy::indexing_slicing,
        reason = "tri indices come from `world`'s own push_triangle invariant, in range of its verts"
    )]
    fn build_global_wmo_tiles(
        &mut self,
        gwmo: &wdt::GlobalWmo,
    ) -> HashMap<(i32, i32), CollisionTile> {
        let mut tiles: HashMap<(i32, i32), CollisionTile> = HashMap::new();
        let Some(geom) = self.load_wmo(&gwmo.name) else {
            tracing::warn!(wmo = %gwmo.name, "global WMO missing or empty; map has no nav");
            return tiles;
        };
        // Transform to world (server) space once via the same placement math ADT WMOs use; the
        // `unique_id == GLOBAL_WMO_UNIQUE_ID` selects the no-mid-flip translation.
        let matrix = coords::wmo_transform(gwmo.position, gwmo.rotation, gwmo.unique_id);
        let mut world = CollisionTile::empty((0, 0));
        geom.append_transformed(&mut world, &matrix, gwmo.name_set);

        // Each group's liquid volume, keyed by the world-space group index, so a group interned into
        // a tile can bring its liquid with it.
        let world_liquids: HashMap<u32, &crate::WmoLiquidVolume> = world
            .wmo_liquids
            .iter()
            .map(|volume| (volume.group, volume))
            .collect();
        // A triangle lands in several tiles, so each tile needs its own copy of the group entry the
        // triangle points at; `per_tile_group` interns the world-space entry once per tile.
        let mut per_tile_group: HashMap<((i32, i32), u32), u32> = HashMap::new();
        for (index, (tri, &tag)) in world.tris.iter().zip(&world.tags).enumerate() {
            let [a, b, c] = tri.map(|i| world.verts[i as usize]);
            let world_group = world
                .tri_groups
                .get(index)
                .copied()
                .unwrap_or(crate::NO_WMO_GROUP);
            for key in tiles_overlapping(a, b, c) {
                let tile = tiles
                    .entry(key)
                    .or_insert_with(|| CollisionTile::empty(key));
                let group = match world.wmo_groups.get(world_group as usize) {
                    Some(&area) => match per_tile_group.entry((key, world_group)) {
                        Entry::Occupied(seen) => *seen.get(),
                        Entry::Vacant(slot) => {
                            let interned = tile.add_wmo_group(area);
                            if let Some(volume) = world_liquids.get(&world_group)
                                && interned != crate::NO_WMO_GROUP
                            {
                                tile.wmo_liquids.push(crate::WmoLiquidVolume {
                                    group: interned,
                                    ..(*volume).clone()
                                });
                            }
                            *slot.insert(interned)
                        }
                    },
                    None => crate::NO_WMO_GROUP,
                };
                tile.push_wmo_triangle(a, b, c, tag, group);
            }
        }
        tiles
    }

    /// Reads and decodes a WMO (root + its group files) into model-local collision geometry.
    /// Returns `None` when the file is missing or has no collision triangles (not retried).
    fn load_wmo(&mut self, path: &str) -> Option<ModelGeometry> {
        let root_bytes = match self.chain.read_file(path) {
            Ok(bytes) => bytes,
            Err(err) => {
                tracing::debug!(%path, %err, "WMO root not readable");
                return None;
            }
        };
        let root = match wmo::root_info(&root_bytes) {
            Ok(root) => root,
            Err(err) => {
                tracing::debug!(%path, %err, "WMO root not parseable");
                return None;
            }
        };
        let mut geom = ModelGeometry::new();
        for index in 0..root.groups {
            let group_path = wmo::group_path(path, index);
            let Ok(bytes) = self.chain.read_file(&group_path) else {
                continue;
            };
            if let Err(err) =
                wmo::add_group(&mut geom, bytes, root.root_wmo_id, root.flags, &group_path)
            {
                tracing::debug!(path = %group_path, %err, "WMO group not parseable");
            }
        }
        (!geom.is_empty()).then_some(geom)
    }

    /// Reads and decodes an M2 doodad's collision mesh. `None` when missing or non-collidable.
    fn load_m2(&mut self, path: &str) -> Option<ModelGeometry> {
        let bytes = match self.chain.read_file(path) {
            Ok(bytes) => bytes,
            Err(err) => {
                tracing::debug!(%path, %err, "M2 not readable");
                return None;
            }
        };
        match m2::decode(&bytes) {
            Ok(geom) => geom,
            Err(err) => {
                tracing::debug!(%path, %err, "M2 not parseable");
                None
            }
        }
    }

    /// Extracts every collidable game-object display model from the client.
    ///
    /// A `GameObjectDisplayInfo` row is kept only when its model file loads *and* carries collision
    /// geometry with non-degenerate bounds — the reference's `ExtractSingleModel`/`ExtractSingleWmo`
    /// returning false, and `GameObjectModel::initialize`'s "ignore models with no bounds", are the
    /// same two rejections. Anything dropped here has no `m_model` at runtime and never occludes.
    ///
    /// The kept triangles carry no `M2`/`WMO` distinction on purpose. `WorldModel::IntersectRay`
    /// skips a model when `ignoreM2Model && (modelFlags & MOD_M2)`, but `modelFlags` is *only* ever
    /// set from static map spawn data (`StaticMapTree::LoadMapTile`); a model acquired for a game
    /// object keeps the constructor's `modelFlags = 0`. So a game object's model blocks line of
    /// sight even where the identical doodad placed by the map file does not — which is precisely
    /// what makes Sapphiron's ice blocks shelter the raid.
    ///
    /// # Errors
    /// Returns [`GeomError`] if `GameObjectDisplayInfo.dbc` cannot be read or parsed.
    ///
    /// upstream: `classic/contrib/vmap_extractor/vmapextract/gameobject_extract.cpp`
    /// `ExtractGameobjectModels`
    pub fn gameobject_models(&mut self) -> Result<GameObjectModels, GeomError> {
        let bytes = self
            .chain
            .read_file(r"DBFilesClient\GameObjectDisplayInfo.dbc")?;
        let table = GameObjectDisplayInfo::read(&mut Cursor::new(bytes))
            .map_err(|err| GeomError::Io(format!("parsing GameObjectDisplayInfo.dbc: {err}")))?;

        let mut models = GameObjectModels::default();
        // Model path → the mesh index already stored for it, so the hundreds of display rows that
        // share a model share one mesh (the reference's refcounted `acquireModelInstance`).
        let mut seen: HashMap<String, u32> = HashMap::new();
        for row in &table.rows {
            let reference = row.model_name.replace('/', "\\");
            // "if (path.length() < 4) continue;" — no room for an extension.
            if reference.len() < 4 {
                continue;
            }
            let is_wmo = reference.to_ascii_lowercase().ends_with(".wmo");
            let path = if is_wmo {
                reference
            } else {
                m2::normalize_path(&reference)
            };
            if let Some(&index) = seen.get(&path) {
                models.bind_display(row.id.id, index);
                continue;
            }
            let geom = if is_wmo {
                self.load_wmo(&path)
            } else {
                self.load_m2(&path)
            };
            let Some(geom) = geom else {
                continue;
            };
            let mesh = GameObjectMesh {
                verts: geom.verts,
                tris: geom.tris,
            };
            // upstream: `GameObjectModel::initialize`'s `mdl_box == G3D::AABox::zero()` guard.
            if mesh.bounds().is_none_or(|(lo, hi)| lo == hi) {
                continue;
            }
            let Some(index) = models.push_mesh(mesh) else {
                break;
            };
            seen.insert(path, index);
            models.bind_display(row.id.id, index);
        }
        tracing::info!(
            displays = models.display_count(),
            meshes = models.mesh_count(),
            "extracted gameobject collision models"
        );
        Ok(models)
    }

    /// Reads a tile's ADT bytes, or `None` if the file is absent.
    ///
    /// The on-disk ADT filename is `<map>_<A>_<B>.adt` with `A = world_y_block` and
    /// `B = world_x_block` — the transposition relative to the `tile_of` key `(x_block, y_block)`
    /// (see `coords`). Validated end-to-end against `crates/terrain` in the extractor test.
    fn read_adt(&mut self, map_name: &str, tile: (i32, i32)) -> Result<Option<Vec<u8>>, GeomError> {
        let (x_block, y_block) = tile;
        let path = format!(r"World\Maps\{map_name}\{map_name}_{y_block}_{x_block}.adt");
        if !self.chain.contains_file(&path) {
            return Ok(None);
        }
        Ok(Some(self.chain.read_file(&path)?))
    }
}

/// The ADT tiles whose footprint a triangle's XY bounds overlap, clamped to the 64×64 grid. A triangle
/// straddling a tile boundary is returned for both tiles (each tile's navmesh voxelises its own part).
#[expect(
    clippy::similar_names,
    reason = "tx/ty lo/hi are the clearest names for paired grid-index bounds"
)]
fn tiles_overlapping(a: Vec3, b: Vec3, c: Vec3) -> Vec<(i32, i32)> {
    let min_x = a.x.min(b.x).min(c.x);
    let max_x = a.x.max(b.x).max(c.x);
    let min_y = a.y.min(b.y).min(c.y);
    let max_y = a.y.max(b.y).max(c.y);
    // `tile_of` decreases as the world coordinate increases, so the min/max coordinates give the
    // extreme tile indices in either order; normalise with min/max and clamp to the valid grid.
    let corner_lo = tile_of(min_x, min_y);
    let corner_hi = tile_of(max_x, max_y);
    let clamp = |v: i32| v.clamp(0, 63);
    let (tx_lo, tx_hi) = (
        clamp(corner_lo.0.min(corner_hi.0)),
        clamp(corner_lo.0.max(corner_hi.0)),
    );
    let (ty_lo, ty_hi) = (
        clamp(corner_lo.1.min(corner_hi.1)),
        clamp(corner_lo.1.max(corner_hi.1)),
    );
    let mut out = Vec::new();
    for tx in tx_lo..=tx_hi {
        for ty in ty_lo..=ty_hi {
            out.push((tx, ty));
        }
    }
    out
}
