//! Per-bot hazard memory for the dungeon hazard-avoidance behaviours.
//!
//! upstream: `StoredHazardsValue` / `AddHazardValue` / `HazardsValue` in
//! `PlayerBots/playerbot/strategy/values/HazardsValue.{h,cpp}`.
//!
//! The `CloseToHazardTrigger` family caches *every* hazard it can see (a lava-bomb gameobject, a
//! void-zone creature, …) into this store with an expiration, so the bot keeps avoiding a hazard for
//! its whole duration even after the source despawns or it walks out of range. `MoveAwayFromHazard`
//! (and `GeneratePathAvoidingHazards`) then consume the live, non-expired set.
//!
//! Like [`crate::engine::threat_log::ThreatLog`], the behaviour tree is stateless and shared between
//! bots, so the hazard list lives on the bot ([`crate::bot::state::BotState`]) and is reached through
//! [`crate::engine::context::TickContext::hazards`].

/// What a stored hazard is keyed by, for the add/refresh dedup. upstream: `Hazard::operator==`
/// (compares the guid when set, otherwise the position).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HazardKey {
    /// A gameobject or creature hazard, keyed by its object guid.
    Object(u64),
    /// A position-only hazard (no source object); deduped by proximity in [`HazardStore::add_position`].
    Position,
}

/// One remembered hazard: where it is (the last seen position of its source), how wide it is, and
/// when the memory of it expires. upstream: `Hazard`.
#[derive(Debug, Clone, Copy)]
struct Hazard {
    key: HazardKey,
    x: f32,
    y: f32,
    z: f32,
    radius: f32,
    expires_at_ms: u64,
}

/// A live hazard for the current tick — its position and radius. upstream: `HazardPosition`
/// (`std::pair<WorldPosition, float>`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HazardPosition {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub radius: f32,
}

/// The bot's remembered hazards. upstream: `StoredHazardsValue` (the per-bot list) together with
/// `AddHazardValue` (the writer) and `HazardsValue` (the live-list reader).
#[derive(Debug, Default)]
pub struct HazardStore {
    hazards: Vec<Hazard>,
}

impl HazardStore {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add — or refresh, if already stored under the same guid — a gameobject/creature hazard last
    /// seen at `(x, y, z)`, of `radius`, remembered until `expires_at_ms`. upstream:
    /// `AddHazardValue::Set` with a guid `Hazard` (dedup via `Hazard::operator==` by guid).
    pub fn add_object(
        &mut self,
        guid: u64,
        x: f32,
        y: f32,
        z: f32,
        radius: f32,
        expires_at_ms: u64,
    ) {
        if let Some(existing) = self
            .hazards
            .iter_mut()
            .find(|h| h.key == HazardKey::Object(guid))
        {
            existing.x = x;
            existing.y = y;
            existing.z = z;
            existing.radius = radius;
            existing.expires_at_ms = expires_at_ms;
        } else {
            self.hazards.push(Hazard {
                key: HazardKey::Object(guid),
                x,
                y,
                z,
                radius,
                expires_at_ms,
            });
        }
    }

    /// Add — or refresh, if one is already stored within ~1 yard — a position-only hazard. upstream:
    /// `AddHazardValue::Set` with a `WorldPosition` `Hazard` (dedup via `operator==` by position).
    pub fn add_position(&mut self, x: f32, y: f32, z: f32, radius: f32, expires_at_ms: u64) {
        if let Some(existing) = self
            .hazards
            .iter_mut()
            .find(|h| matches!(h.key, HazardKey::Position) && (h.x - x).hypot(h.y - y) < 1.0)
        {
            existing.x = x;
            existing.y = y;
            existing.z = z;
            existing.radius = radius;
            existing.expires_at_ms = expires_at_ms;
        } else {
            self.hazards.push(Hazard {
                key: HazardKey::Position,
                x,
                y,
                z,
                radius,
                expires_at_ms,
            });
        }
    }

    /// The live hazards at `now_ms`, dropping (and pruning from the store) any that have expired.
    /// upstream: `HazardsValue::Calculate` — it walks the stored hazards, removes the invalid/expired
    /// ones, and returns each survivor's position + radius.
    pub fn live(&mut self, now_ms: u64) -> Vec<HazardPosition> {
        self.hazards.retain(|h| h.expires_at_ms > now_ms);
        self.hazards
            .iter()
            .map(|h| HazardPosition {
                x: h.x,
                y: h.y,
                z: h.z,
                radius: h.radius,
            })
            .collect()
    }

    /// Whether any hazards are currently stored (before expiry pruning).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.hazards.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_object_hazard_is_deduped_and_refreshed_by_guid() {
        // Arrange
        let mut store = HazardStore::new();
        // Act: the same lava-bomb guid registered twice, the second time moved + extended.
        store.add_object(7, 0.0, 0.0, 0.0, 5.0, 1_000);
        store.add_object(7, 3.0, 0.0, 0.0, 5.0, 2_000);
        // Assert: one hazard, at the refreshed position.
        let live = store.live(0);
        assert_eq!(live.len(), 1);
        assert!((live.first().expect("one hazard").x - 3.0).abs() < f32::EPSILON);
    }

    #[test]
    fn expired_hazards_are_dropped() {
        // Arrange: two hazards, one expiring at 1000ms, one at 3000ms.
        let mut store = HazardStore::new();
        store.add_object(1, 0.0, 0.0, 0.0, 5.0, 1_000);
        store.add_object(2, 10.0, 0.0, 0.0, 5.0, 3_000);
        // Act/Assert: at 2000ms only the second survives, and the first is pruned from the store.
        let live = store.live(2_000);
        assert_eq!(live.len(), 1);
        assert!((live.first().expect("one hazard").x - 10.0).abs() < f32::EPSILON);
        assert!(!store.is_empty());
        // Both expired by 4000ms.
        assert!(store.live(4_000).is_empty());
        assert!(store.is_empty());
    }

    #[test]
    fn position_hazards_dedup_by_proximity() {
        // Arrange/Act: two near-identical position hazards collapse, a far one stays.
        let mut store = HazardStore::new();
        store.add_position(0.0, 0.0, 0.0, 5.0, 1_000);
        store.add_position(0.5, 0.0, 0.0, 5.0, 1_000);
        store.add_position(20.0, 0.0, 0.0, 5.0, 1_000);
        // Assert
        assert_eq!(store.live(0).len(), 2);
    }
}
