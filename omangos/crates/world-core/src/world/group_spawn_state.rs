//! Per-map group-spawn candidate stash, extracted from [`MapState`](super::MapState).
//!
//! The preloaded candidate entities for group-spawned points — pool-drawn creatures and gameobjects
//! (plus stashed corpses so the group can revive any member), keyed by `(db guid, entry)` — grouped
//! into one owned sub-struct. Pure data grouping; the group-spawn handlers stay on `MapState`.
//! Byte-identical — the fields and their docs move verbatim.

use std::collections::HashMap;

use tokio::time::Instant;

use crate::entities::{Creature, GameObject};

/// A map's group-spawn candidate stash (creature + gameobject halves).
#[derive(Default)]
pub(crate) struct GroupSpawnCandidates {
    /// Preloaded creatures for group-spawned points, keyed by `(db guid, entry)` — pool-drawn
    /// candidates from load, plus stashed corpses so the group can revive any member.
    pub(crate) creatures: HashMap<(u32, u32), Creature>,
    /// The game-object counterpart of the candidate stash.
    pub(crate) gameobjects: HashMap<(u32, u32), GameObject>,
    /// Whether each chanced group member is IN this incarnation of its group, by spawn db guid.
    ///
    /// A member's `chance` roll is taken once and then reused for every subsequent selection pass,
    /// so a partial respawn cannot reshuffle which of the chanced members exist — only a full group
    /// wipe re-rolls them, together. Members with `chance = 0` are pre-filled `true` (upstream
    /// "filling redundant entries … so we can stop at start").
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp [`SpawnGroup::m_chosenSpawns`] — written in
    /// `SpawnGroup::Spawn` (:308-330), cleared in `SpawnGroup::RemoveObject` when `m_objects`
    /// empties (:87-99)
    pub(crate) chosen_spawns: HashMap<u32, bool>,
    /// Per spawn group (`spawn_group.id`), the entry each of its spawn points was committed to —
    /// only ever filled on a DUNGEON map, and never cleared, so it lives as long as the instance.
    ///
    /// Once a group's map holds a full `max_count` of points, later selection passes may only
    /// re-use those points: a dungeon pack keeps standing where it first stood instead of drawing a
    /// fresh subset of its member positions every respawn cycle. It does not pin which template a
    /// point stands as — upstream re-assigns that on every pass a point is re-picked.
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp [`SpawnGroup::m_chosenEntries`] — written in
    /// `SpawnGroup::Spawn` (:347-374), read at :383, and deliberately absent from
    /// `SpawnGroup::RemoveObject`'s reset block, which is itself gated on `!m_map.IsDungeon()`
    pub(crate) chosen_entries: HashMap<u32, HashMap<u32, u32>>,
    /// The respawn time of a member its group took out of the world while it was up — a
    /// `SPAWN_GROUP_DESPAWN_ON_COND_FAIL` despawn — keyed by `(is creature, spawn db guid)`. Such a
    /// member has no corpse and no respawn queue entry, so this is the only record of when it may
    /// come back. A member still dead on the map keeps its time in the respawn queue instead.
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `CreatureGroup::Despawn` /
    /// `GameObjectGroup::Despawn` → `SetRespawnDelay(forcedDespawnTime)`, read back through
    /// `MapPersistentState::GetObjectRespawnTime` in `SpawnGroup::Spawn`
    pub(crate) withdrawn_until: HashMap<(bool, u32), Instant>,
}
