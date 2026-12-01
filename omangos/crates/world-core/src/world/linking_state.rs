//! Per-map creature-linking state, extracted from [`MapState`](super::MapState).
//!
//! The creature-link graph on this map (spawn-mates that aggro/evade/die/respawn together) plus the
//! re-entrancy guard that stops a cyclic/diamond link cascade from recursing — grouped into one owned
//! sub-struct. Pure data grouping; the link-relay handlers stay on `MapState`. Byte-identical — the
//! fields and their docs move verbatim.

use std::collections::HashSet;

use crate::linking::LinkingStore;

/// A map's creature-linking state.
#[derive(Default)]
pub(crate) struct LinkingState {
    /// Creature links on this map: spawn-mates that aggro/evade/die/respawn together.
    pub(crate) store: LinkingStore,
    /// Master counters whose slave list is mid-relay, so a cascade (e.g. `DESPAWN_ON_DESPAWN`)
    /// cannot re-enter the same bucket and recurse on a cyclic/diamond link.
    /// upstream: `InfoAndGuids::inUse`.
    pub(crate) in_flight: HashSet<u32>,
}
