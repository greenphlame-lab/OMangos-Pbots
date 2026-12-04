//! Cross-thread AH price-mirror cell, published by the population manager and read by the in-map
//! bots when pricing items to post on the auction house.
//!
//! upstream: the bot-side `ItemUsageValue` reads the global `sRandomPlayerbotMgr.ahMirror`
//! directly. The Rust port runs `RandomPlayerbotMgr` on its own dedicated thread while the bots tick
//! inside their map tasks, so the manager republishes its mirror into this shared
//! [`ArcSwap`](arc_swap::ArcSwap) after each `RefreshAh` and a bot loads the latest snapshot
//! lock-free — there is no per-tick locking on the read path. Mirrors the singleton shape of
//! [`fishing`](crate::fishing) / [`item_world`](crate::item_world), but `ArcSwap` (not `OnceLock`)
//! because the mirror is republished over the server's lifetime.

use std::sync::{Arc, LazyLock};

use arc_swap::ArcSwap;
use playerbot::random_mgr::ah_mirror::MarketSnapshot;

/// The most recently published market snapshot. Empty until the manager's first `RefreshAh`.
static MARKET: LazyLock<ArcSwap<MarketSnapshot>> =
    LazyLock::new(|| ArcSwap::from_pointee(MarketSnapshot::default()));

/// Publish a fresh `snapshot` of the manager's AH price mirror for the in-map bots to read. Called
/// from the population-manager thread after a `RefreshAh` rebuild (an atomic store; readers see
/// either the old or the new snapshot, never a torn one). Build the snapshot with
/// [`MarketSnapshot::from_mirror`].
pub fn publish(snapshot: MarketSnapshot) {
    MARKET.store(Arc::new(snapshot));
}

/// The latest published market snapshot (empty until the first [`publish`]). A lock-free load: the
/// in-map bot tick calls this when pricing an item to post, then queries the returned snapshot.
#[must_use]
pub fn current() -> Arc<MarketSnapshot> {
    MARKET.load_full()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use playerbot::random_mgr::state::AhMirrorEntry;

    use super::*;

    #[test]
    fn publishes_a_mirror_the_bots_can_price_through() {
        // Arrange: a manager mirror with one rival linen listing at 100 copper.
        let mut mirror: HashMap<u32, Vec<AhMirrorEntry>> = HashMap::new();
        mirror.insert(
            2589,
            vec![AhMirrorEntry {
                auction_id: 1,
                item_id: 2589,
                buyout: 100,
                count: 1,
                owner: 1,
                house: 0,
            }],
        );

        // Act
        publish(MarketSnapshot::from_mirror(&mirror));
        let snapshot = current();

        // Assert: the bot reads the published mirror and undercuts the lowest rival (10% → 90).
        assert!(!snapshot.is_empty());
        assert_eq!(snapshot.undercut_price(2589, 1, 9, 0.1), Some(90));
    }
}
