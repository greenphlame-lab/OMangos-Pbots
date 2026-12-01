//! Line-of-sight cache primitives, relocated verbatim from [`super`](super).
//!
//! The per-pair cached `LoS` result, the cache size cap, and the environment kill-switch. The cache
//! map itself and its lookups stay on `MapState`. Byte-identical moves — bodies, doc comments, and
//! `upstream:` provenance tags are carried unchanged; cross-accessed fields widened to `pub(crate)`.

/// A cached line-of-sight result, valid only while both endpoints sit at the positions it was
/// computed for (`LoS` over loaded static geometry is a pure function of the two points and the
/// caller's `ignoreM2Model`, which is part of the key). Positions are compared exactly: a unit that
/// did not move keeps byte-identical coordinates across ticks, so a stale entry can never be served —
/// a moved endpoint simply misses and recomputes.
#[derive(Clone, Copy)]
pub(crate) struct LosCacheEntry {
    pub(crate) a: (f32, f32, f32),
    pub(crate) b: (f32, f32, f32),
    pub(crate) visible: bool,
}

/// Hard cap on the `LoS` cache; cleared wholesale when exceeded so memory stays bounded regardless of
/// how many distinct unit pairs churn through combat (despawned pairs are never matched again).
pub(crate) const LOS_CACHE_CAP: usize = 8192;

/// `LoS` cache kill-switch for measurement / bisecting a suspected `LoS` regression: set
/// `OMANGOS_LOS_CACHE=0` to always recompute. Read once.
pub(crate) fn los_cache_enabled() -> bool {
    use std::sync::OnceLock;
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("OMANGOS_LOS_CACHE").as_deref() != Ok("0"))
}
