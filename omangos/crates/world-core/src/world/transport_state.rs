//! Per-map transport & taxi state, extracted from [`MapState`](super::MapState).
//!
//! The boat/zeppelin timetable (shared read-only), this map's per-route view of it, who is standing
//! on which transport, and the in-flight taxi riders — grouped into one owned sub-struct. Pure data
//! grouping; the transport tick and taxi handlers stay on `MapState`. Byte-identical — the fields and
//! their docs move verbatim.

use std::collections::HashMap;
use std::sync::Arc;

use shared::ObjectGuid;

use super::taxi_state::{AboardOffset, TaxiFlight};
use crate::transports::{self, TransportSchedule};

/// A map's transport & taxi state: the shared timetable plus this map's live transports, riders, and
/// in-flight taxi legs.
pub(crate) struct TransportState {
    /// The world's boat/zeppelin timetable (shared epoch — see [`TransportSchedule`]).
    pub(crate) schedule: Arc<TransportSchedule>,
    /// Per-route view of the timetable on this map: clock cursor, last position, shown?
    pub(crate) live_transports: HashMap<u32, LiveTransport>,
    /// Who stands on which transport (deck-local offsets from `ONTRANSPORT` movement).
    pub(crate) aboard: HashMap<ObjectGuid, AboardOffset>,
    /// The creatures riding a boat or zeppelin — a pet or companion that boarded with its owner —
    /// with their deck-local offset. upstream: the creature members of `Transport::m_passengers`
    /// (`GenericTransport::AddPetToTransport`) and their `m_movementInfo` transport data.
    pub(crate) creature_aboard: HashMap<ObjectGuid, AboardOffset>,
    /// Who stands on which elevator (a `GAMEOBJECT_TYPE_TRANSPORT`), with the platform-local
    /// offset its latest `ONTRANSPORT` movement reported. upstream: the elevator's
    /// `GenericTransport::m_passengers` and each passenger's `m_movementInfo` transport offset.
    pub(crate) elevator_riders: HashMap<ObjectGuid, ElevatorRider>,
    /// Each elevator's spawn position, the origin its animation path is laid out from.
    /// upstream: `GameObject::m_stationaryPosition`, set once by `GameObject::Create`.
    pub(crate) elevator_spawns: HashMap<ObjectGuid, (f32, f32, f32)>,
    /// In-flight taxi riders: the remaining node chain and the current leg's clock.
    pub(crate) taxi_flights: HashMap<ObjectGuid, TaxiFlight>,
    /// The taximask of every walk-up flight node, computed once on first use from `TaxiNodes.dbc`,
    /// `TaxiPath.dbc` and the spell store (see [`dbc::Dbc::taxi_network_mask`]). Only a taxi
    /// cheater's flight map ever asks for it, so it stays uncomputed on a map nobody cheats on.
    /// upstream: `sTaxiNodesMask`, built once in `LoadDBCStores`.
    pub(crate) taxi_network_mask: std::sync::OnceLock<[u32; 8]>,
}

impl TransportState {
    /// Builds the transport state around the shared timetable; the live views start empty.
    pub(crate) fn new(schedule: Arc<TransportSchedule>) -> Self {
        Self {
            schedule,
            live_transports: HashMap::new(),
            aboard: HashMap::new(),
            creature_aboard: HashMap::new(),
            elevator_riders: HashMap::new(),
            elevator_spawns: HashMap::new(),
            taxi_flights: HashMap::new(),
            taxi_network_mask: std::sync::OnceLock::new(),
        }
    }
}

/// One transport route as this map sees it: the keyframe clock cursor, the last server-side
/// position, and whether this map's players currently have the object.
#[derive(Debug, Default)]
pub(crate) struct LiveTransport {
    pub(crate) clock: transports::TransportClock,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) z: f32,
    pub(crate) orientation: f32,
    pub(crate) visible: bool,
}

/// A passenger of an elevator: the platform and the offset on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ElevatorRider {
    /// The elevator gameobject.
    pub(crate) elevator: ObjectGuid,
    /// Platform-local offset (`MovementInfo::t_pos`).
    pub(crate) x: f32,
    /// Platform-local offset.
    pub(crate) y: f32,
    /// Platform-local offset.
    pub(crate) z: f32,
    /// Platform-local facing (`t_pos.o`).
    pub(crate) orientation: f32,
    /// Bot auto-disembark target `(target_z, (exit_x, exit_y, exit_z))` recorded when a bot boards
    /// a city elevator so `update_elevators` steps it off on arrival even if its AI brain switches
    /// purpose mid-ride. `None` for human riders and pets.
    pub(crate) bot_exit: Option<(f32, (f32, f32, f32))>,
}
