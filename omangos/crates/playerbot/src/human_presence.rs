//! Process-wide human-presence registry: where the real humans stand, per overworld map.
//!
//! Each per-map bot host publishes the live positions of the real (sessioned, non-bot) humans on its
//! map every reclassify sweep (~1s); a map with no humans clears its entry. The random-relocation
//! draw (`RandomMgrWorld` teleports an operator asks for) reads it to refuse any destination on a
//! human's screen — including a cross-continent arrival next to a player on the far map, which the
//! world-side teleport gate (same-map only) cannot see.
//!
//! Where bots are PLACED around humans is the population model's job
//! (`crate::login::population`, design D19-D22), which reads the registry directory directly; the
//! old env-var "human gravity" that steered a share of random relocations toward players is gone.
//!
//! Positions only; no identity is stored. The registry mirrors the `OnceLock` process-wide pattern of
//! [`crate::engine::group_registry`].

use std::collections::HashMap;
use std::sync::OnceLock;

use parking_lot::RwLock;

/// One human's world position as `(map_id, x, y, z)`.
pub type HumanPos = (u32, f32, f32, f32);

/// The real humans on one map, as `(x, y, z)` each.
type MapHumans = Vec<(f32, f32, f32)>;

/// The registry: `map_id` → the humans currently on that (overworld) map.
type Registry = RwLock<HashMap<u32, MapHumans>>;

static REGISTRY: OnceLock<Registry> = OnceLock::new();

fn registry() -> &'static Registry {
    REGISTRY.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Publish the real humans currently on `map_id`, overwriting the map's prior entry. An empty slice
/// clears the map (so a map that loses its last human stops attracting bots). Called once per
/// reclassify sweep by the map's bot host.
pub fn publish(map_id: u32, humans: &[(f32, f32, f32)]) {
    let mut reg = registry().write();
    if humans.is_empty() {
        reg.remove(&map_id);
    } else {
        reg.insert(map_id, humans.to_vec());
    }
}

/// The real humans currently on `map_id` (empty if none). Used by the relocation draw to refuse a
/// destination on a human's screen.
#[must_use]
pub fn on_map(map_id: u32) -> Vec<(f32, f32, f32)> {
    registry().read().get(&map_id).cloned().unwrap_or_default()
}

/// A flat snapshot of every known human position across all maps as `(map_id, x, y, z)`. `None`-free;
/// empty when no humans are online anywhere.
#[must_use]
pub fn snapshot() -> Vec<HumanPos> {
    registry()
        .read()
        .iter()
        .flat_map(|(&map, positions)| positions.iter().map(move |&(x, y, z)| (map, x, y, z)))
        .collect()
}

/// Whether any real human is currently registered anywhere — a cheap gate for the (common)
/// no-humans-online case.
#[must_use]
pub fn any_humans() -> bool {
    registry()
        .read()
        .values()
        .any(|positions| !positions.is_empty())
}

/// The registry of the zones humans stand in: `map_id` → one zone id per human on that map.
static ZONES: OnceLock<RwLock<HashMap<u32, Vec<u32>>>> = OnceLock::new();

fn zones() -> &'static RwLock<HashMap<u32, Vec<u32>>> {
    ZONES.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Publish the zone of every real human on `map_id` (one entry per human; empty clears the map).
/// Called with [`publish`] each sweep. Bot channel chatter reads it: General / Trade / LFG lines only
/// go out in a zone a human is in (design D24).
pub fn publish_zones(map_id: u32, human_zones: &[u32]) {
    let mut reg = zones().write();
    if human_zones.is_empty() {
        reg.remove(&map_id);
    } else {
        reg.insert(map_id, human_zones.to_vec());
    }
}

/// Whether a real human currently stands in `zone_id` (any map).
#[must_use]
pub fn zone_has_human(zone_id: u32) -> bool {
    zone_id != 0
        && zones()
            .read()
            .values()
            .any(|zones| zones.contains(&zone_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zone_counts_as_peopled_only_while_a_human_is_published_in_it() {
        publish_zones(4101, &[12, 12, 40]);
        assert!(zone_has_human(12));
        assert!(zone_has_human(40));
        assert!(!zone_has_human(41));
        publish_zones(4101, &[]);
        assert!(
            !zone_has_human(40),
            "an empty publish clears the map's zones"
        );
        assert!(!zone_has_human(0), "the unknown zone is never peopled");
    }

    // The registry is process-wide; each test uses a distinct map_id so parallel tests don't collide.
    #[test]
    fn publish_then_read_back_on_map() {
        publish(4001, &[(1.0, 2.0, 3.0), (4.0, 5.0, 6.0)]);
        let humans = on_map(4001);
        assert_eq!(humans.len(), 2);
        assert!(humans.contains(&(1.0, 2.0, 3.0)));
    }

    #[test]
    fn empty_publish_clears_the_map_entry() {
        publish(4002, &[(1.0, 2.0, 3.0)]);
        assert!(!on_map(4002).is_empty());
        publish(4002, &[]);
        assert!(on_map(4002).is_empty(), "an empty publish clears the map");
    }

    #[test]
    fn snapshot_flattens_positions_with_their_map_id() {
        publish(4003, &[(7.0, 8.0, 9.0)]);
        let snap = snapshot();
        assert!(snap.contains(&(4003, 7.0, 8.0, 9.0)));
        assert!(any_humans());
    }

    #[test]
    fn republish_overwrites_rather_than_appends() {
        publish(4004, &[(1.0, 1.0, 1.0), (2.0, 2.0, 2.0)]);
        publish(4004, &[(9.0, 9.0, 9.0)]);
        assert_eq!(on_map(4004), vec![(9.0, 9.0, 9.0)]);
    }
}
