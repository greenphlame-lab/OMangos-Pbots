//! Per-map escort / patrol / formation state, extracted from [`MapState`](super::MapState).
//!
//! The managed-movement relationships a map tracks — in-progress escorts and quest-follows, the
//! server-side patrol schedules with their paused set, and the script-set formation overrides —
//! grouped into one owned sub-struct. Pure data grouping; the escort/patrol/formation ticks and
//! handlers stay on `MapState`. Byte-identical — the fields and their docs move verbatim.

use std::collections::{HashMap, HashSet};

use shared::ObjectGuid;
use tokio::time::Instant;

use crate::entities;

use crate::spawn_groups;

/// A map's escort / patrol / formation movement state.
#[derive(Default)]
pub(crate) struct EscortState {
    /// In-progress escorts, keyed by the escorting creature's guid. upstream: `npc_escortAI` state.
    pub(crate) active: HashMap<ObjectGuid, Escort>,
    /// In-progress quest follows, keyed by the following creature's guid.
    /// upstream: `FollowerAI` state.
    pub(crate) quest_followers: HashMap<ObjectGuid, FollowerQuest>,
    /// Server-side patrol schedules: where each waypoint walker is along its cycle.
    pub(crate) patrols: HashMap<ObjectGuid, Patrol>,
    /// The patrol a one-shot scripted path was pushed over: `guid → the displaced patrol`, put back
    /// in [`patrols`](Self::patrols) when the path ends and its generator pops, so the resumed
    /// walker fires its own nodes' hooks again. upstream: the path generator `Mutate`d over the
    /// waypoint one, each owning its own path.
    pub(crate) suspended_patrols: HashMap<ObjectGuid, Patrol>,
    /// Waypoint walkers a db-script has paused (`SCRIPT_COMMAND_PAUSE_WAYPOINTS`): `tick_patrols`
    /// skips them until they are unpaused. upstream: `MotionMaster::PauseWaypoints`.
    pub(crate) paused: HashSet<ObjectGuid>,
    /// Waypoint walkers paused *for a while* because a player opened their gossip window: a
    /// wandering NPC stands still while you talk to it instead of walking off mid-conversation.
    /// The window is the creature's own `creature_template.interactionpausetimer`, or
    /// `InteractionPauseTimer` when the template leaves it at `-1`. Entries are dropped as they
    /// expire. upstream: `WorldSession::HandleGossipHelloOpcode`'s
    /// `GetMotionMaster()->PauseWaypoints(GetInteractionPauseTimer())`.
    pub(crate) paused_until: HashMap<ObjectGuid, Instant>,
    /// Live formation shape/spread overrides set by a db-script (`SCRIPT_COMMAND_SPAWN_GROUP`
    /// sub-commands 100/101), keyed by spawn-group id; `refresh_group_formation` prefers an
    /// override over the group's static `spawn_group_formation`. upstream:
    /// `FormationData::SwitchFormation` / `SetSpread`.
    pub(crate) formation_overrides: HashMap<u32, spawn_groups::Formation>,
    /// The players charmed into each formation, by spawn-group id, in slot order: their slots run
    /// on past the group's own. A player's is a `SPAWN_GROUP_FORMATION_SLOT_TYPE_PLAYER` slot,
    /// which lasts as long as its charm. upstream: `FormationData::Add(Player*)` /
    /// `FormationData::Remove(Player*)` over `m_slotsMap`.
    pub(crate) formation_players: HashMap<u32, Vec<ObjectGuid>>,
    /// Creatures that gave up their formation slot at an uncharm and hold none until they stand
    /// up again. upstream: `FormationData::Remove(Creature*)` (`SetFormationSlot(nullptr)`).
    pub(crate) formation_left: HashSet<ObjectGuid>,
    /// Groups whose master left its slot in the middle of the group's fight, the lead waiting for
    /// the group to get home. A master that died needs no record: its slot reads empty.
    /// upstream: classic/src/game/Maps/SpawnGroup.h `FormationData::m_masterDied`
    pub(crate) formation_master_left: HashSet<u32>,
}

/// What an in-progress escort is currently doing. upstream: the `STATE_ESCORT_*` bits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EscortPhase {
    /// Waiting the initial 2.5s before the first move. upstream: `MoveWaypoint(..., 2500)`.
    StartDelay,
    /// Walking toward the current waypoint.
    Moving,
    /// Pausing at a reached waypoint for its `waittime`.
    Waiting,
}

/// A native `npc_escortAI` escort in progress: a creature walking its `script_waypoint` path
/// for a player, firing `waypoint_reached` hooks and failing the quest if abandoned.
/// upstream: `npc_escortAI`'s escort state.
pub(crate) struct Escort {
    /// The escorted player; `None` walks the path unattended (no range check).
    /// upstream: `m_playerGuid` (clear for a null-`pPlayer` `Start`).
    pub(crate) player: Option<ObjectGuid>,
    /// The escort quest to fail if abandoned (0 = none). upstream: `m_questForEscort`.
    pub(crate) quest: u32,
    /// The path being walked (the creature entry's `script_waypoint`). upstream: the WP path.
    pub(crate) path: Vec<entities::EscortWaypoint>,
    /// Index into `path` of the waypoint currently targeted.
    pub(crate) index: usize,
    /// Where the current phase completes (arrival or wait end).
    pub(crate) next_at: Instant,
    /// The current phase.
    pub(crate) phase: EscortPhase,
    /// When to next check the player is in range. upstream: `m_playerCheckTimer` (1s).
    pub(crate) player_check_at: Instant,
    /// Whether the escort was fighting last tick (to resume the path on combat end).
    pub(crate) was_in_combat: bool,
    /// A script event holds the walk in place. upstream: `STATE_ESCORT_PAUSED`.
    pub(crate) paused: bool,
    /// The creature's faction before the escort (a script may swap to an escort faction);
    /// restored when the escort ends so the respawn is normal. upstream:
    /// `TEMPFACTION_RESTORE_RESPAWN`.
    pub(crate) original_faction: u32,
    /// The escort stands back up at its spawn on the next tick when its path ends or its player
    /// is lost, instead of waiting out its respawn timer. upstream: `m_canInstantRespawn`.
    pub(crate) instant_respawn: bool,
}

/// How an escort starts: the `npc_escortAI::Start` flags besides the player, quest and path.
/// The default walks and respawns on the creature's normal timer.
///
/// upstream: `classic/src/game/AI/ScriptDevAI/base/escort_ai.cpp` [`npc_escortAI::Start`]
/// (`bool run`, `bool instantRespawn`)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EscortStart {
    /// The escort runs its path rather than walking it (`SetWalk(!run)`); a script can switch
    /// later with `set_escort_run`. upstream: `run` / `m_isRunning`.
    pub run: bool,
    /// The escort respawns at once when its path ends or its player is lost.
    /// upstream: `instantRespawn` / `m_canInstantRespawn`.
    pub instant_respawn: bool,
}

impl EscortStart {
    /// Walks, normal respawn timer.
    pub const WALK: Self = Self {
        run: false,
        instant_respawn: false,
    };
    /// Runs, normal respawn timer.
    pub const RUN: Self = Self {
        run: true,
        instant_respawn: false,
    };
    /// Walks, respawns at once.
    pub const WALK_INSTANT_RESPAWN: Self = Self {
        run: false,
        instant_respawn: true,
    };
    /// Runs, respawns at once.
    pub const RUN_INSTANT_RESPAWN: Self = Self {
        run: true,
        instant_respawn: true,
    };
}

/// A native `FollowerAI` quest follow in progress: a creature trailing its quest player,
/// failing the quest if it dies and despawning when complete or abandoned.
/// upstream: `FollowerAI`'s `m_followState` machine.
#[expect(
    clippy::struct_excessive_bools,
    reason = "one flag per upstream STATE_FOLLOW_* bit (COMPLETE, POSTEVENT, PAUSED, RETURNING)"
)]
pub(crate) struct FollowerQuest {
    /// The followed player. upstream: `m_leaderGuid`.
    pub(crate) leader: ObjectGuid,
    /// The quest to fail if the follower dies (0 = none). upstream: `m_questForFollow`.
    pub(crate) quest: u32,
    /// The follow has served its purpose; despawn unless a post-event holds the creature.
    /// upstream: `STATE_FOLLOW_COMPLETE`.
    pub(crate) complete: bool,
    /// A script-driven finale is running (the script owns the despawn).
    /// upstream: `STATE_FOLLOW_POSTEVENT`.
    pub(crate) post_event: bool,
    /// When to next run the leader-range check. upstream: `m_updateFollowTimer`
    /// (2.5 s initially, 1 s after).
    pub(crate) check_at: Instant,
    /// The creature's faction before the follow, restored when it ends so the respawn is
    /// normal. upstream: `SetFactionTemporary(…, TEMPFACTION_RESTORE_RESPAWN)`.
    pub(crate) original_faction: u32,
    /// A script holds the heel (`SetFollowPaused(true)`). upstream: `STATE_FOLLOW_PAUSED`.
    pub(crate) paused: bool,
    /// Back at the spot its last fight began: the next check re-arms the follow on whoever leads
    /// now. upstream: `STATE_FOLLOW_RETURNING`.
    pub(crate) returning: bool,
}

/// The point id a quest follower's walk back to where its fight began reports on arrival.
/// upstream: `classic/src/game/AI/ScriptDevAI/base/follower_ai.cpp` `POINT_COMBAT_START`
pub(crate) const FOLLOWER_POINT_COMBAT_START: u32 = 0x00FF_FFFF;

/// A unit's patrol metadata: the cyclic point list with its per-node arrival hooks (script id,
/// `MovementInform` point id, Eluna `CreatureReachWp`). The actual locomotion — node cursor, the
/// per-node `WaitTime` pause, cyclic wrap and the combat suspend/resume — lives on the unit's
/// [`MotionMaster`] as a [`WaypointGenerator`]; this struct only carries the path so [`Self::
/// fire_patrol_arrival`] can look an arrived node's hooks up by index, and marks the unit a patroller.
/// upstream: `WaypointMovementGenerator`'s `i_path` (the generator owns the cursor/timing here).
#[derive(Debug)]
pub(crate) struct Patrol {
    /// The cyclic points (followers walk offset copies with scripts stripped).
    pub(crate) path: Vec<entities::Waypoint>,
    /// The DB `point` id of the most recently reached node (0 before the first arrival), read by
    /// `CONDITION_LAST_WAYPOINT` (33). upstream: `WaypointMovementGenerator::m_lastReachedWaypoint`
    /// (`getLastReachedWaypoint`).
    pub(crate) last_reached: u32,
    /// The object each node's `dbscripts_on_creature_movement` script runs against, when the
    /// `SCRIPT_COMMAND_MOVEMENT` that started the path passed one; empty = the walker itself.
    /// upstream: `WaypointMovementGenerator::m_guid` / `AbstractPathMovementGenerator::m_guid`.
    pub(crate) script_target: ObjectGuid,
    /// Where the walker stood when the patrol began, last reached a node, or was last interrupted
    /// mid-leg — what a reset facing turns it back to. upstream: `WaypointMovementGenerator::
    /// m_resetPoint` (set in `InitializeWaypointPath`, `OnArrived` and `Interrupt`).
    pub(crate) reset_point: Option<entities::Position>,
}
