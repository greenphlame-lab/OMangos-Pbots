//! Per-map game-event creature-override data, extracted from [`MapState`](super::MapState).
//!
//! The `game_event_creature_data` override tables a map loads — the per-event override rows (and
//! their reverse index by spawn counter), the preloaded entry-swap variants, and the currently-applied
//! overrides with what they displaced — grouped into one owned sub-struct. Distinct from the live
//! game-event *application* state in [`GameEventState`](super::GameEventState); this is the
//! creature-override data those events consult. Pure data grouping; the event handlers stay on
//! `MapState`. Byte-identical — the fields and their docs move verbatim.

use std::collections::HashMap;

use super::EventOverride;
use crate::entities::Creature;
use crate::game_events::EventCreatureData;

/// A map's game-event creature-override data.
#[derive(Default)]
pub(crate) struct EventCreatureState {
    /// Event-time creature overrides on this map, by event (`game_event_creature_data`).
    pub(crate) data: HashMap<u16, Vec<(u32, EventCreatureData)>>,
    /// Entry-swap variants preloaded per `(spawn counter, event)`.
    pub(crate) variants: HashMap<(u32, u16), Creature>,
    /// Reverse index of [`data`](Self::data): spawn counter → its override rows.
    pub(crate) data_by_counter: HashMap<u32, Vec<(u16, EventCreatureData)>>,
    /// Overrides currently applied, with what they displaced (for the event-end restore).
    pub(crate) overridden: HashMap<u32, EventOverride>,
}
