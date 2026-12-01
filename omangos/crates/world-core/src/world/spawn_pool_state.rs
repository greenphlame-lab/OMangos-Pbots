//! Per-map spawn-pool state, extracted from [`MapState`](super::MapState).
//!
//! This map's spawn pools (mutually-exclusive spawn sets) — the static pool definitions and the live
//! "which members are currently out" state — grouped into one owned sub-struct. Pure data grouping;
//! the pool-roll handlers stay on `MapState`. Byte-identical — the fields and their docs move
//! verbatim. (Distinct from the `pool: PgPool` DB handle, which stays flat.)

use crate::pools::{PoolState, PoolStore};

/// A map's spawn-pool state.
#[derive(Default)]
pub(crate) struct SpawnPoolState {
    /// This map's spawn pools (mutually-exclusive spawn sets).
    pub(crate) store: PoolStore,
    /// Which pool members are currently out, per pool.
    pub(crate) state: PoolState,
}
