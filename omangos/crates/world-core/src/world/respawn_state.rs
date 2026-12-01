//! Per-map respawn / despawn / dormancy lifecycle state, extracted from [`MapState`](super::MapState).
//!
//! The bookkeeping for creatures and gameobjects moving through the respawn/despawn/dormant lifecycle
//! — respawn timers, chest despawn timers, objects/creatures awaiting respawn, scripted pending
//! despawns, and the event-inactive dormant spawns held off the world — grouped into one owned
//! sub-struct. Pure data grouping; the respawn/despawn tick and handlers stay on `MapState`.
//! Byte-identical — the fields and their docs move verbatim.

use std::collections::{HashMap, HashSet};

use shared::ObjectGuid;
use tokio::time::Instant;

use crate::entities::{Creature, GameObject};

/// A map's respawn / despawn / dormancy lifecycle state.
#[derive(Default)]
pub(crate) struct RespawnState {
    /// Dead creatures awaiting respawn, mapped to when they come back.
    pub(crate) respawns: HashMap<ObjectGuid, Instant>,
    /// Creatures that just came back and cannot aggro on sight yet, mapped to when they may.
    ///
    /// Coming alive re-arms the AI-notify (the proximity aggro scan) with a *forced* delay of
    /// `CreatureRespawnAggroDelay` rather than the usual relocation delay, so a player standing on
    /// a spawn point when its timer expires gets a moment before the creature notices them. Entries
    /// are dropped as they expire; an absent creature is free to aggro.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetDeathState`'s `JUST_ALIVED` arm —
    /// `ScheduleAINotify(GetTypeId() == TYPEID_UNIT ? CONFIG_UINT32_CREATURE_RESPAWN_AGGRO_DELAY : 0, true)`
    pub(crate) aggro_suspended_until: HashMap<ObjectGuid, Instant>,
    /// When each player's surroundings may next be scanned for aggro.
    ///
    /// Upstream does not scan every tick: a relocation schedules one AI notify
    /// `Visibility.AIRelocationNotifyDelay` ms out, and that notify is what runs the proximity
    /// check. This port scans from the player side instead of the unit side, so the same interval
    /// applies per player. An absent player is due now.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::OnRelocated` →
    /// `ScheduleAINotify(World::GetRelocationAINotifyDelay())`
    pub(crate) next_aggro_scan: HashMap<ObjectGuid, Instant>,
    /// When the creatures may next look around for each other ([`MapState::creature_sight_sweep`]).
    /// The same interval as a player's scan; `None` is due now.
    ///
    /// [`MapState::creature_sight_sweep`]: super::MapState::creature_sight_sweep
    pub(crate) next_creature_sight: Option<Instant>,
    /// `IsHostileTo` by pair of faction templates, read once each. The templates never change, and
    /// a sweep asks the same few pairs thousands of times.
    pub(crate) faction_enmity: HashMap<(u32, u32), bool>,
    /// A partially-looted chest despawns at this time even if abandoned (so its loot is not stuck
    /// forever); it then respawns normally. upstream: `GameObject::SetChestDespawn` (5 min).
    pub(crate) chest_despawns: HashMap<ObjectGuid, Instant>,
    /// An emptied chest whose template carries `chest.chestRestockTime` stays in the world, closed
    /// and unopenable, until this time — then it refills in place instead of ever despawning.
    /// upstream: `GameObject`'s `m_reStockTimer` (the `GO_NOT_READY` / `GO_JUST_DEACTIVATED` chest
    /// arms of `GameObject::Update`).
    pub(crate) chest_restocks: HashMap<ObjectGuid, Instant>,
    /// Used game objects waiting to return, with their respawn time.
    pub(crate) respawning_objects: Vec<(Instant, GameObject)>,
    /// Scripted despawns waiting to fire (`ACTION_T_FORCE_DESPAWN` delays).
    pub(crate) pending_despawns: Vec<(Instant, ObjectGuid)>,
    /// Scripted game-object despawns waiting to fire (`SCRIPT_COMMAND_DESPAWN_GO` delays).
    pub(crate) pending_go_despawns: Vec<(Instant, ObjectGuid)>,
    /// Force-despawned creatures waiting for their respawn timer.
    pub(crate) despawned_creatures: Vec<(Instant, Creature)>,
    /// Loaded spawns currently absent from the world (their event is inactive), by full guid.
    pub(crate) dormant_creatures: HashMap<ObjectGuid, Creature>,
    /// Persisted respawn times, by db counter, for spawns whose grid has not been instantiated
    /// yet — read once at startup and consumed by the grid load that finally creates the creature,
    /// which then comes up DEAD with the remainder of its timer already running.
    ///
    /// Deferred grid loading is exactly why this table has to exist. The respawn row says "spawn
    /// counter N is dead until T"; with every spawn placed at startup that could be applied on the
    /// spot, but now the creature the row names may not be created for hours. Dropping it would
    /// resurrect every persisted dungeon kill on restart.
    ///
    /// upstream: classic/src/game/Maps/MapPersistentStateMgr.cpp
    /// `MapPersistentState::GetCreatureRespawnTime`, read by `Creature::LoadFromDB` — i.e. by the
    /// grid loader, not by a startup pass.
    pub(crate) persisted_creature_respawns: HashMap<u32, Instant>,
    /// Loaded gameobject spawns currently absent from the world, by full guid.
    pub(crate) dormant_objects: HashMap<ObjectGuid, GameObject>,
    /// Script-spawned gameobjects a script raised with `SetRespawnTime(0)`, standing with no
    /// respawn delay at all: being used or looted only resets their loot, and only a forced
    /// despawn (which arms a delay first) takes them down. upstream:
    /// classic/src/game/Entities/GameObject.h `GameObject::SetRespawnTime` (`m_respawnDelay = 0`)
    /// read by `GameObject::Update`'s `GO_JUST_DEACTIVATED` arm (`if (!m_respawnDelay) return;`).
    pub(crate) standing_indefinitely: HashSet<ObjectGuid>,
}
