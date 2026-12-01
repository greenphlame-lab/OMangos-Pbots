//! The movement-map generator's Recast configuration: upstream's defaults, merged with the per-map
//! and per-tile overrides of the generator's JSON config file.
//!
//! The reference generator (`MoveMapGen --configInputPath config.json`) reads a JSON object keyed by
//! map id; each map entry holds plain values that override the defaults for every tile of the map,
//! and objects keyed by tile that override them again for one tile. A tile's config is the defaults,
//! JSON-merge-patched with its map's entry, then with its tile's entry, with every object member then
//! dropped, read field by field into the `rcConfig` (integer fields truncated, the two region areas
//! squared, the cell size and height fixed at [`BASE_UNIT_DIM`]).
//!
//! The file the reference's extraction scripts pass is shipped here verbatim
//! (`mmap_config.json`, from `contrib/extractor_scripts/config.json`) and is what
//! [`GeneratorConfig::upstream`] reads; `extractor nav --mmap-config <file>` replaces it.
//!
//! upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::getDefaultConfig`,
//! `MapBuilder::getMapIdConfig`, `MapBuilder::getTileConfig`, `from_json(const json&, rcConfig&)`

use serde_json::{Map, Value};

use crate::BuildError;

/// The cell size and cell height of every generated heightfield, in yards. It divides an ADT
/// (`533.333 / 0.2666666` = 2000 cells).
/// upstream: classic/contrib/mmap/src/MapBuilder.h `BASE_UNIT_DIM`
pub const BASE_UNIT_DIM: f32 = 0.266_666_6;

/// The reference's tile edge in cells; the default `maxEdgeLen` is one more.
/// upstream: classic/contrib/mmap/src/MapBuilder.h `VERTEX_PER_TILE`
pub const VERTEX_PER_TILE: u16 = 80;

/// The generator config the reference's extraction scripts build with
/// (`MoveMapGen.sh`: `--configInputPath config.json`).
/// upstream: `classic/contrib/extractor_scripts/config.json`
const UPSTREAM_CONFIG: &str = include_str!("../mmap_config.json");

/// The ADT grid is 64 tiles on a side; a tile index is `0..64`.
const ADT_GRID: u32 = 64;

/// One tile's Recast build parameters, in cells of [`BASE_UNIT_DIM`] except where noted.
///
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `from_json(const json&, rcConfig&)`
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileBuildConfig {
    /// The non-navigable border around each heightfield, in cells (`borderSize`).
    pub border_size: u16,
    /// The detail mesh's sample spacing, in yards (`detailSampleDist`).
    pub detail_sample_dist: f32,
    /// The detail mesh's maximum height error, in yards (`detailSampleMaxError`).
    pub detail_sample_max_error: f32,
    /// The longest contour edge, in cells (`maxEdgeLen`).
    pub max_edge_len: u16,
    /// The contour simplification tolerance, in cells (`maxSimplificationError`).
    pub max_simplification_error: f32,
    /// The smallest region kept, in cells² — the config's `minRegionArea` squared.
    pub min_region_area: u16,
    /// The size below which regions merge, in cells² — the config's `mergeRegionArea` squared.
    pub merge_region_area: u16,
    /// The step an agent climbs, in cells (`walkableClimb`).
    pub walkable_climb: u16,
    /// The headroom an agent needs, in cells (`walkableHeight`).
    pub walkable_height: u16,
    /// The agent radius the walkable area is eroded by, in cells (`walkableRadius`).
    pub walkable_radius: u16,
    /// The steepest walkable slope, in degrees (`walkableSlopeAngle`).
    pub walkable_slope_angle: f32,
}

impl Default for TileBuildConfig {
    /// The reference's defaults: `getDefaultConfig` read through `from_json`.
    fn default() -> Self {
        Self::from_object(&default_config())
            .expect("the reference's default config holds every field, each in range")
    }
}

impl TileBuildConfig {
    /// The step an agent climbs in yards: the navmesh tile header's `walkableClimb`
    /// (`BASE_UNIT_DIM * config.walkableClimb`), which a path end's polygon search forgives.
    /// upstream: classic/contrib/mmap/src/MapBuilder.cpp `buildMoveMapTile` (`params.walkableClimb`)
    #[must_use]
    pub fn walkable_climb_yards(&self) -> f32 {
        BASE_UNIT_DIM * f32::from(self.walkable_climb)
    }

    /// Reads a merged config object field by field, as the reference's `from_json` does: the integer
    /// fields truncated toward zero (`get<int>()` of a JSON float), the two region areas squared
    /// (`rcSqr`). `liquidFlagMergeThreshold` is read by nothing in the reference's Recast, so it is
    /// not read here either.
    fn from_object(config: &Map<String, Value>) -> Result<Self, BuildError> {
        let float = |key: &str| -> Result<f32, BuildError> {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the reference reads every float field with `get<float>()`"
            )]
            config
                .get(key)
                .and_then(Value::as_f64)
                .map(|v| v as f32)
                .ok_or_else(|| config_error(&format!("`{key}` is missing or not a number")))
        };
        let int = |key: &str| -> Result<i64, BuildError> {
            let value = config
                .get(key)
                .ok_or_else(|| config_error(&format!("`{key}` is missing")))?;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "`get<int>()` of a JSON float truncates toward zero; out-of-range values \
                          are rejected by the u16 conversion below"
            )]
            value
                .as_i64()
                .or_else(|| value.as_f64().map(|v| v.trunc() as i64))
                .ok_or_else(|| config_error(&format!("`{key}` is not a number")))
        };
        let cells = |key: &str, value: i64| -> Result<u16, BuildError> {
            u16::try_from(value).map_err(|err| config_error(&format!("`{key}` = {value}: {err}")))
        };
        let field = |key: &str| -> Result<u16, BuildError> { cells(key, int(key)?) };
        let area = |key: &str| -> Result<u16, BuildError> {
            let side = int(key)?;
            cells(key, side.saturating_mul(side))
        };
        Ok(Self {
            border_size: field("borderSize")?,
            detail_sample_dist: float("detailSampleDist")?,
            detail_sample_max_error: float("detailSampleMaxError")?,
            max_edge_len: field("maxEdgeLen")?,
            max_simplification_error: float("maxSimplificationError")?,
            min_region_area: area("minRegionArea")?,
            merge_region_area: area("mergeRegionArea")?,
            walkable_climb: field("walkableClimb")?,
            walkable_height: field("walkableHeight")?,
            walkable_radius: field("walkableRadius")?,
            walkable_slope_angle: float("walkableSlopeAngle")?,
        })
    }
}

/// The generator's JSON config: per-map entries keyed by map id, each optionally holding per-tile
/// entries.
#[derive(Debug, Clone, PartialEq)]
pub struct GeneratorConfig {
    maps: Map<String, Value>,
}

impl GeneratorConfig {
    /// The config the reference's extraction scripts build with.
    ///
    /// # Panics
    /// Never in practice: the shipped file is the reference's own valid config, which
    /// `the_shipped_config_parses` pins.
    #[must_use]
    pub fn upstream() -> Self {
        Self::from_json(UPSTREAM_CONFIG)
            .expect("the shipped mmap_config.json is the reference's valid config file")
    }

    /// A config with no overrides — every tile builds with the defaults, as the reference does when
    /// its config file cannot be opened.
    #[must_use]
    pub fn defaults_only() -> Self {
        Self { maps: Map::new() }
    }

    /// Parses a generator config file.
    ///
    /// A tile key is the tile's two indices written back to back (`"3653"`), which the reference
    /// matches by building that string for each tile. Written that way, `"123"` names both tile
    /// (1, 23) and tile (12, 3), and the reference applies it to both (`UPSTREAM_BUGS.md` (A per-tile
    /// mmap config key can name two tiles)). Here such a key is rejected; the tile is written
    /// `"12,3"` instead, which is also accepted for every other tile.
    ///
    /// # Errors
    /// Returns [`BuildError::Config`] when the text is not a JSON object or holds an ambiguous tile
    /// key.
    pub fn from_json(text: &str) -> Result<Self, BuildError> {
        let value: Value = serde_json::from_str(text)
            .map_err(|err| config_error(&format!("not valid JSON: {err}")))?;
        let Value::Object(maps) = value else {
            return Err(config_error("the config is not a JSON object"));
        };
        for (map, entry) in &maps {
            let Value::Object(entry) = entry else {
                continue;
            };
            for (key, tile) in entry {
                if tile.is_object() && tiles_named_by_concatenation(key).len() > 1 {
                    return Err(config_error(&format!(
                        "map {map}: tile key \"{key}\" names more than one tile; write it as \
                         \"<tileX>,<tileY>\""
                    )));
                }
            }
        }
        Ok(Self { maps })
    }

    /// One tile's build config: the defaults, patched with the map's entry, then with the tile's.
    ///
    /// `tile` is the ADT key `(x_block, y_block)` (`nav_geom::tile_of`). The reference names a tile
    /// by its ADT file `<map>_<tileX>_<tileY>.adt`, so its `tileX` is our `y_block` and its `tileY`
    /// our `x_block`: Azeroth `"3653"` is ADT `Azeroth_36_53`, key `(53, 36)`.
    ///
    /// # Errors
    /// Returns [`BuildError::Config`] when a field is missing, not a number, or out of range.
    ///
    /// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::getTileConfig`
    pub fn tile_config(
        &self,
        map_id: u32,
        tile: (i32, i32),
    ) -> Result<TileBuildConfig, BuildError> {
        let mut config = self.map_config(map_id);
        let (tile_x, tile_y) = (tile.1, tile.0);
        let concatenated = format!("{tile_x}{tile_y}");
        let explicit = format!("{tile_x},{tile_y}");
        for key in [concatenated, explicit] {
            if let Some(patch) = config.get(&key).cloned() {
                merge_patch(&mut config, &patch);
            }
        }
        let Value::Object(mut fields) = config else {
            return Err(config_error("the merged config is not an object"));
        };
        fields.retain(|_, value| !value.is_object());
        TileBuildConfig::from_object(&fields)
            .map_err(|err| config_error(&format!("map {map_id} tile {tile_x},{tile_y}: {err}")))
    }

    /// The map's config: the defaults patched with the map's entry, its tile entries still inside.
    /// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::getMapIdConfig`
    fn map_config(&self, map_id: u32) -> Value {
        let mut config = Value::Object(default_config());
        if let Some(patch) = self.maps.get(&map_id.to_string()) {
            merge_patch(&mut config, patch);
        }
        config
    }
}

/// The reference's default config object.
/// upstream: classic/contrib/mmap/src/MapBuilder.cpp `MapBuilder::getDefaultConfig`
fn default_config() -> Map<String, Value> {
    let mut config = Map::new();
    let mut set = |key: &str, value: Value| {
        config.insert(key.to_owned(), value);
    };
    set("borderSize", Value::from(5));
    set("detailSampleDist", Value::from(BASE_UNIT_DIM * 16.0));
    set("detailSampleMaxError", Value::from(BASE_UNIT_DIM));
    set("maxEdgeLen", Value::from(VERTEX_PER_TILE + 1));
    set("maxSimplificationError", Value::from(1.8_f32));
    set("mergeRegionArea", Value::from(50));
    set("minRegionArea", Value::from(60));
    set("walkableClimb", Value::from(4));
    set("walkableHeight", Value::from(6));
    set("walkableRadius", Value::from(2));
    set("walkableSlopeAngle", Value::from(60.0_f32));
    set("liquidFlagMergeThreshold", Value::from(0.0_f32));
    config
}

/// JSON Merge Patch (RFC 7396), as `nlohmann::json::merge_patch` applies it: an object patch merges
/// member by member, a `null` member removes the target's, anything else replaces the target.
fn merge_patch(target: &mut Value, patch: &Value) {
    let Value::Object(patch) = patch else {
        target.clone_from(patch);
        return;
    };
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    if let Value::Object(target) = target {
        for (key, value) in patch {
            if value.is_null() {
                target.remove(key);
            } else {
                merge_patch(target.entry(key.clone()).or_insert(Value::Null), value);
            }
        }
    }
}

/// Every in-grid tile `(tileX, tileY)` whose indices, written back to back as the reference writes
/// them (`std::to_string(tileX) + std::to_string(tileY)`), spell `key`.
fn tiles_named_by_concatenation(key: &str) -> Vec<(u32, u32)> {
    let index = |digits: &str| -> Option<u32> {
        let canonical = !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && (digits == "0" || !digits.starts_with('0'));
        canonical
            .then(|| digits.parse::<u32>().ok())
            .flatten()
            .filter(|&i| i < ADT_GRID)
    };
    (1..key.len())
        .filter_map(|split| {
            let (x, y) = (key.get(..split)?, key.get(split..)?);
            Some((index(x)?, index(y)?))
        })
        .collect()
}

fn config_error(detail: &str) -> BuildError {
    BuildError::Config(detail.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{GeneratorConfig, TileBuildConfig, tiles_named_by_concatenation};

    /// `getDefaultConfig` through `from_json`: the two region areas squared.
    #[test]
    fn defaults_are_the_reference_defaults() {
        let config = TileBuildConfig::default();
        assert_eq!(config.border_size, 5);
        assert_eq!(config.max_edge_len, 81);
        assert_eq!(config.min_region_area, 60 * 60);
        assert_eq!(config.merge_region_area, 50 * 50);
        assert_eq!(config.walkable_climb, 4);
        assert_eq!(config.walkable_height, 6);
        assert_eq!(config.walkable_radius, 2);
        assert!((config.walkable_slope_angle - 60.0).abs() < 1e-6);
        assert!((config.max_simplification_error - 1.8).abs() < 1e-6);
        assert!((config.detail_sample_dist - super::BASE_UNIT_DIM * 16.0).abs() < 1e-5);
        assert!((config.detail_sample_max_error - super::BASE_UNIT_DIM).abs() < 1e-6);
    }

    /// A tile with no entry builds with its map's config; a map with no entry with the defaults.
    #[test]
    fn a_map_entry_overrides_every_tile_of_the_map() {
        let config = GeneratorConfig::upstream();
        // Map 545 sets plain values for the whole map.
        let tile = config.tile_config(545, (10, 20)).expect("map 545");
        assert!((tile.walkable_slope_angle - 70.0).abs() < 1e-6);
        assert_eq!(tile.walkable_radius, 1);
        assert_eq!(tile.walkable_height, 5);
        assert_eq!(tile.min_region_area, 30 * 30);
        assert_eq!(tile.merge_region_area, 10 * 10);
        assert!((tile.max_simplification_error - 2.1).abs() < 1e-6);
        // `walkableClimb` 4.5 is read with `get<int>()`.
        assert_eq!(tile.walkable_climb, 4);
        // Map 1 has no entry at all.
        assert_eq!(
            config.tile_config(1, (29, 40)).expect("map 1"),
            TileBuildConfig::default()
        );
    }

    /// Azeroth's `"3653"` entry is ADT `Azeroth_36_53`, our `(53, 36)` — the tile of the creature
    /// its note names (guid 1000403 at -11405, -2156) — and only that tile.
    #[test]
    fn a_tile_entry_overrides_only_its_tile() {
        let config = GeneratorConfig::upstream();
        let tile = config.tile_config(0, (53, 36)).expect("Azeroth 36_53");
        // 7.9 truncated, as `get<int>()` reads it.
        assert_eq!(tile.walkable_climb, 7);
        assert!((tile.max_simplification_error - 1.0).abs() < 1e-6);
        assert!((tile.detail_sample_dist - 0.5).abs() < 1e-6);
        assert!((tile.walkable_slope_angle - 60.0).abs() < 1e-6);
        // The transposed tile, and a neighbour, keep the defaults.
        for other in [(36, 53), (53, 37)] {
            assert_eq!(
                config.tile_config(0, other).expect("Azeroth"),
                TileBuildConfig::default(),
                "{other:?}"
            );
        }
        // Dire Maul's `"3032"` is the tile of creature 11496 (-38, 812): our (32, 30).
        assert_eq!(
            config
                .tile_config(429, (32, 30))
                .expect("Dire Maul")
                .walkable_climb,
            5
        );
        // `walkableRadius` 0.99 reads as 0.
        assert_eq!(
            config
                .tile_config(562, (0, 0))
                .expect("map 562")
                .walkable_radius,
            0
        );
    }

    /// A `null` member removes the default it patches, which then fails to read, as `from_json`'s
    /// `j["key"].get<…>()` does on a missing key.
    #[test]
    fn a_null_member_removes_the_field() {
        let config =
            GeneratorConfig::from_json(r#"{"7": {"walkableClimb": null}}"#).expect("parse");
        assert!(config.tile_config(7, (1, 1)).is_err());
        assert!(config.tile_config(8, (1, 1)).is_ok());
    }

    /// `UPSTREAM_BUGS.md` (A per-tile mmap config key can name two tiles): `"123"` is both (1, 23) and
    /// (12, 3), so it is refused; `"12,3"` names one tile.
    #[test]
    fn an_ambiguous_tile_key_is_refused_and_the_explicit_form_accepted() {
        assert_eq!(tiles_named_by_concatenation("123"), vec![(1, 23), (12, 3)]);
        assert_eq!(tiles_named_by_concatenation("3653"), vec![(36, 53)]);
        assert!(GeneratorConfig::from_json(r#"{"0": {"123": {"walkableClimb": 6}}}"#).is_err());
        let config = GeneratorConfig::from_json(r#"{"0": {"12,3": {"walkableClimb": 6}}}"#)
            .expect("explicit key");
        // Reference tileX 12, tileY 3 is ADT `_12_3`: our (3, 12).
        assert_eq!(
            config.tile_config(0, (3, 12)).expect("tile").walkable_climb,
            6
        );
        assert_eq!(
            config.tile_config(0, (23, 1)).expect("tile").walkable_climb,
            4
        );
    }

    /// The reference's own config file parses (its duplicated `_Info` notes included).
    #[test]
    fn the_shipped_config_parses() {
        assert_ne!(
            GeneratorConfig::upstream(),
            GeneratorConfig::defaults_only()
        );
    }
}
