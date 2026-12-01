//! Per-map DB spawn registry, extracted from [`MapState`](super::MapState).
//!
//! The by-db-counter registry of every loaded spawn on this map — the full guid of each loaded
//! creature/gameobject spawn, plus the random-entry candidate lists (`id = 0` spawns re-rolled on
//! each respawn) — grouped into one owned sub-struct. Pure data grouping; the spawn/respawn handlers
//! stay on `MapState`. Byte-identical — the fields and their docs move verbatim.

use std::collections::HashMap;

use shared::ObjectGuid;

use crate::entities::{Creature, GameObject};
use crate::maps::grid::GridPair;

/// A map's DB spawn registry, keyed by db counter.
#[derive(Default)]
pub(crate) struct SpawnRegistry {
    /// Full guid of every loaded creature spawn, by db counter (event tables key by counter).
    pub(crate) creature_guids: HashMap<u32, ObjectGuid>,
    /// Full guid of every loaded gameobject spawn, by db counter.
    pub(crate) gameobject_guids: HashMap<u32, ObjectGuid>,
    /// Random-entry spawns (`creature.id = 0`): every candidate per db counter, re-rolled on
    /// each respawn. upstream: `creature_spawn_entry` via `ObjectMgr::GetRandomCreatureEntry`.
    pub(crate) creature_variants: HashMap<u32, Vec<Creature>>,
    /// Random-entry gameobject spawns. upstream: `gameobject_spawn_entry`.
    pub(crate) gameobject_variants: HashMap<u32, Vec<GameObject>>,
    /// Static creature spawns that have been *built* but not yet *instantiated* into the world,
    /// keyed by the grid they spawn in — the map's own half of upstream's `ObjectMgr` spawn data,
    /// waiting for the grid load that turns it into a live unit.
    ///
    /// This is the port's answer to the one thing the reference gets for free and this server does
    /// not: `Map::EnsureGridLoaded` runs **inside a tick** and must be synchronous, while every
    /// loader here is `async` over Postgres and awaiting one would stall the map task. So the rows
    /// are read once, eagerly, for the whole map (cheap, and it is what `ObjectMgr` does), folded
    /// into finished [`Creature`]s, and parked here; instantiating grid `G` is then a pure
    /// in-memory move out of this map into [`crate::maps::Map`].
    ///
    /// A spawn is in exactly one of four places: here (grid not loaded yet), on the map (live),
    /// [`dormant`](super::RespawnState::dormant_creatures) (its pool/event/instance gate is shut),
    /// or in the respawn queues. The guid is derived from `(entry, db counter)`, so it is the same
    /// value in all four.
    ///
    /// upstream: classic/src/game/Globals/ObjectMgr.h `ObjectMgr::mCreatureDataMap` +
    /// `ObjectMgr::mMapObjectGuids` (the per-cell guid sets
    /// classic/src/game/Grids/ObjectGridLoader.cpp `LoadHelper` instantiates from)
    pub(crate) pending_creatures: HashMap<GridPair, HashMap<ObjectGuid, Creature>>,
    /// Static gameobject spawns awaiting their grid load. The creature store's counterpart — see
    /// [`Self::pending_creatures`] for why this lane exists.
    ///
    /// upstream: `ObjectMgr::mGameObjectDataMap` + the `GameObject` arm of `LoadHelper`
    pub(crate) pending_objects: HashMap<GridPair, HashMap<ObjectGuid, GameObject>>,
    /// The grid each still-pending spawn is parked under, so a subsystem holding only a guid can
    /// reach it without scanning every grid. Kept in step by the `pend_*`/`take_pending_*` pairs
    /// below, which are the only writers.
    pending_grid: HashMap<ObjectGuid, GridPair>,
}

impl SpawnRegistry {
    /// Parks a built creature in `pair`'s pending set, to be instantiated when that grid loads.
    pub(crate) fn pend_creature(&mut self, pair: GridPair, creature: Creature) {
        self.pending_grid.insert(creature.guid, pair);
        self.pending_creatures
            .entry(pair)
            .or_default()
            .insert(creature.guid, creature);
    }

    /// Parks a built gameobject in `pair`'s pending set.
    pub(crate) fn pend_object(&mut self, pair: GridPair, object: GameObject) {
        self.pending_grid.insert(object.guid, pair);
        self.pending_objects
            .entry(pair)
            .or_default()
            .insert(object.guid, object);
    }

    /// Takes every creature waiting on `pair`, leaving the grid's pending set empty.
    pub(crate) fn take_pending_creatures(&mut self, pair: GridPair) -> Vec<Creature> {
        let Some(by_guid) = self.pending_creatures.remove(&pair) else {
            return Vec::new();
        };
        for guid in by_guid.keys() {
            self.pending_grid.remove(guid);
        }
        by_guid.into_values().collect()
    }

    /// Takes every gameobject waiting on `pair`.
    pub(crate) fn take_pending_objects(&mut self, pair: GridPair) -> Vec<GameObject> {
        let Some(by_guid) = self.pending_objects.remove(&pair) else {
            return Vec::new();
        };
        for guid in by_guid.keys() {
            self.pending_grid.remove(guid);
        }
        by_guid.into_values().collect()
    }

    /// Takes one specific creature out of the pending set, if it is still waiting there.
    pub(crate) fn take_pending_creature(&mut self, guid: ObjectGuid) -> Option<Creature> {
        let pair = self.pending_grid.remove(&guid)?;
        let by_guid = self.pending_creatures.get_mut(&pair)?;
        let creature = by_guid.remove(&guid);
        if by_guid.is_empty() {
            self.pending_creatures.remove(&pair);
        }
        creature
    }

    /// Takes one specific gameobject out of the pending set.
    pub(crate) fn take_pending_object(&mut self, guid: ObjectGuid) -> Option<GameObject> {
        let pair = self.pending_grid.remove(&guid)?;
        let by_guid = self.pending_objects.get_mut(&pair)?;
        let object = by_guid.remove(&guid);
        if by_guid.is_empty() {
            self.pending_objects.remove(&pair);
        }
        object
    }

    /// The creature parked for `guid`, if it is still waiting for its grid.
    ///
    /// A read-only counterpart to [`Self::take_pending_creature`], for the callers that need to
    /// know a spawn *exists* without instantiating it. Upstream has no equivalent because it never
    /// needs one: a spawn's data lives in `ObjectMgr` whether or not its grid is resident, so any
    /// subsystem asking about it just reads `sObjectMgr.GetCreatureData(dbGuid)`. This lane is
    /// where that data sits here.
    pub(crate) fn pending_creature(&self, guid: ObjectGuid) -> Option<&Creature> {
        let pair = self.pending_grid.get(&guid)?;
        self.pending_creatures.get(pair)?.get(&guid)
    }

    /// The gameobject parked for `guid`, if it is still waiting for its grid. The gameobject half
    /// of [`Self::pending_creature`].
    pub(crate) fn pending_object(&self, guid: ObjectGuid) -> Option<&GameObject> {
        let pair = self.pending_grid.get(&guid)?;
        self.pending_objects.get(pair)?.get(&guid)
    }

    /// How many static spawns are still waiting for their grid — creatures and gameobjects.
    pub(crate) fn pending_len(&self) -> (usize, usize) {
        (
            self.pending_creatures.values().map(HashMap::len).sum(),
            self.pending_objects.values().map(HashMap::len).sum(),
        )
    }
}
