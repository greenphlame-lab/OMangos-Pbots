//! Hand-placed fishing-spot index for the bot fishing strategy.
//!
//! The fishing behaviour-tree leaf asks the `World` for the
//! [`nearest_fishing_spot`](playerbot_world::World::nearest_fishing_spot) — the
//! open-water points the fishing spell accepts (it rejects a cast aimed at dry
//! land). Those points are the `FISH_LOCATION_*` rows of
//! `ai_playerbot_named_location`; upstream serves them through a DB query per
//! lookup. Here they are loaded once at world boot into a per-map index and
//! scanned in memory, so the in-map bot tick (which has no DB pool) can answer
//! the query cheaply.
//!
//! upstream: classic/src/modules/Bots `BotBridge.cpp` (the
//! `name LIKE 'FISH_LOCATION%'` query behind the fishing strategy's spot lookup).

use std::collections::HashMap;
use std::sync::OnceLock;

use sqlx::PgPool;

/// Per-map fishing points (`map_id -> [(x, y, z); …]`), set once at boot.
static SPOTS: OnceLock<HashMap<u32, Vec<[f32; 3]>>> = OnceLock::new();

/// Install the fishing-spot index. A second call is ignored (the data is static).
fn install(spots: HashMap<u32, Vec<[f32; 3]>>) {
    let total: usize = spots.values().map(Vec::len).sum();
    if SPOTS.set(spots).is_err() {
        tracing::warn!("fishing spots already installed; ignoring");
    } else {
        tracing::info!(spots = total, "loaded bot fishing spots");
    }
}

/// Load every `FISH_LOCATION_*` point from `ai_playerbot_named_location` and install the per-map
/// index. Call once at world boot, before bots tick. Runs the query synchronously via `rt`, so it
/// must be called off a Tokio worker — the world boot path qualifies.
pub fn load_and_install(pool: &PgPool, rt: &tokio::runtime::Handle) {
    let rows: Vec<(i32, f32, f32, f32)> = rt
        .block_on(async {
            sqlx::query_as::<_, (i32, f32, f32, f32)>(
                "SELECT map_id, position_x, position_y, position_z \
                 FROM vanilla.ai_playerbot_named_location WHERE name LIKE 'FISH_LOCATION%'",
            )
            .fetch_all(pool)
            .await
        })
        .unwrap_or_else(|err| {
            tracing::error!(?err, "loading bot fishing spots");
            Vec::new()
        });
    let mut by_map: HashMap<u32, Vec<[f32; 3]>> = HashMap::new();
    for (map_id, x, y, z) in rows {
        if let Ok(map_id) = u32::try_from(map_id) {
            by_map.entry(map_id).or_default().push([x, y, z]);
        }
    }
    install(by_map);
}

/// The fishing point on `map` nearest to `(x, y, z)` within `max_range` yards, or `None` when the
/// index is unloaded, the map has no points, or none are in range. A linear scan over the map's
/// points: the fishing leaf calls this only when choosing where to fish (not every tick), and a
/// map's point count is small enough that a scan beats the complexity of a spatial index.
#[must_use]
pub fn nearest(map: u32, x: f32, y: f32, z: f32, max_range: f32) -> Option<[f32; 3]> {
    nearest_in(SPOTS.get()?.get(&map)?, x, y, z, max_range)
}

/// The point of `points` nearest to `(x, y, z)` within `max_range`, or `None` if none qualify.
/// Factored out of [`nearest`] so the scan can be tested without the global store.
fn nearest_in(points: &[[f32; 3]], x: f32, y: f32, z: f32, max_range: f32) -> Option<[f32; 3]> {
    let max_sq = max_range * max_range;
    points
        .iter()
        .map(|p| {
            let (dx, dy, dz) = (p[0] - x, p[1] - y, p[2] - z);
            (dx.mul_add(dx, dy.mul_add(dy, dz * dz)), *p)
        })
        .filter(|(dist_sq, _)| *dist_sq <= max_sq)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, point)| point)
}

#[cfg(test)]
mod tests {
    use super::nearest_in;

    #[test]
    fn picks_the_closest_point_in_range() {
        // Arrange
        let points = [[10.0, 0.0, 0.0], [3.0, 0.0, 0.0], [0.0, 8.0, 0.0]];

        // Act
        let nearest = nearest_in(&points, 0.0, 0.0, 0.0, 100.0);

        // Assert
        assert_eq!(nearest, Some([3.0, 0.0, 0.0]));
    }

    #[test]
    fn returns_none_when_all_points_are_out_of_range() {
        // Arrange: the nearest point is 3 yd away, but the range is 2.
        let points = [[3.0, 0.0, 0.0]];

        // Act / Assert
        assert_eq!(nearest_in(&points, 0.0, 0.0, 0.0, 2.0), None);
        assert_eq!(nearest_in(&[], 0.0, 0.0, 0.0, 100.0), None);
    }
}
