//! Per-map wander state, extracted from [`MapState`](super::MapState).
//!
//! The random-movement (wander) bookkeeping — each wandering creature's wander state, the transient
//! confused-wander overrides, and the formation wander-follower slots — grouped into one owned
//! sub-struct. Pure data grouping; the wander tick and movement handlers stay on `MapState`.
//! Byte-identical — the fields and their docs move verbatim.

use std::collections::HashMap;

use shared::ObjectGuid;
use tokio::time::Instant;

use crate::entities::Position;

/// A map's random-movement (wander) state.
#[derive(Default)]
pub(crate) struct WanderState {
    /// Wander state for each random-movement creature, advanced on every tick.
    pub(crate) units: HashMap<ObjectGuid, Wander>,
    /// Creatures whose [`units`](Self::units) entry is a transient confused-wander we injected (so a
    /// natural wanderer's spawn-point leg can be restored when confusion clears). upstream: the
    /// motion-master push/pop around `MoveConfused`.
    pub(crate) confused: HashMap<ObjectGuid, Option<Wander>>,
    /// The followers of a formation, keyed by their leader: wandering or walking, it sends them
    /// along beside each leg it runs.
    pub(crate) followers: HashMap<ObjectGuid, WanderFormation>,
    /// Wanders a dbscript `SCRIPT_COMMAND_MOVEMENT` pushed OVER the creature's own movement: when it
    /// expires (a timed wander) the creature's earlier wander, if any, comes back and its suspended
    /// motion-master mode resumes. upstream: `MotionMaster::MoveRandomAroundPoint` → `Mutate(new
    /// TimedWanderMovementGenerator(..))`, whose `Update` returns false once `m_durationTimer`
    /// passes, popping back to the generator beneath.
    pub(crate) scripted: HashMap<ObjectGuid, ScriptedWander>,
}

/// A wander a dbscript pushed over a creature's own movement.
pub(crate) struct ScriptedWander {
    /// When the wander ends (`None` = it never does on its own).
    pub(crate) expires_at: Option<Instant>,
    /// The creature's own wander the scripted one replaced, restored when it ends.
    pub(crate) previous: Option<Wander>,
    /// Whether an idle generator was pushed onto the creature's motion master to suspend the mode
    /// beneath (a patrol), so the expiry pops it.
    pub(crate) suspends_master: bool,
}

pub(crate) struct Wander {
    /// The spawn point the creature roams around.
    pub(crate) origin: Position,
    /// Maximum distance from `origin`, in yards.
    pub(crate) radius: f32,
    /// When the creature should pick and start its next leg.
    pub(crate) next_move_at: Instant,
    /// Legs remaining in the current burst before the long pause. upstream: `i_nextMoveCount` —
    /// a calm wanderer strings 1–3 legs together, a confused one re-picks every single leg.
    pub(crate) moves_left: u8,
    /// A confused (vs calm) wanderer: tight 2.5-yd radius and a twitchy 0.5–1.5 s re-pick cadence.
    /// upstream: `ConfusedMovementGenerator` vs `WanderMovementGenerator`.
    pub(crate) confused: bool,
    /// The wander's own gait: every leg walks unless the wander was started to run (a
    /// `SCRIPT_COMMAND_MOVEMENT` RANDOM whose `dataint` is set). It is the generator's, not the
    /// creature's out-of-combat walk/run state. upstream: `AbstractRandomMovementGenerator::i_walk`
    /// (the ctor's `walk = true` default, `MoveRandomAroundPoint(..., textId[0] == 0)`).
    pub(crate) walk: bool,
}

/// A formation leader's followers and the formation options their slot paths read.
/// upstream: `FormationData` (the shape and options) + each follower's `FormationSlotData`.
#[derive(Clone, Default)]
pub(crate) struct WanderFormation {
    /// The formation's shape is `SPAWN_GROUP_FORMATION_TYPE_RANDOM`, which softens a follower's
    /// turn by a twentieth instead of a fifth. upstream: `FormationData::GetCurrentShape`.
    pub(crate) random_shape: bool,
    /// Followers route each slot step over the navmesh (no
    /// `SPAWN_GROUP_FORMATION_OPTION_FOLLOWERS_WILL_NOT_PATHFIND_TO_LOCATION`).
    /// upstream: `FormationData::CanUseMMap`.
    pub(crate) uses_mmap: bool,
    /// One entry per living follower slot.
    pub(crate) slots: Vec<WanderSlot>,
}

/// One follower's slot in a formation.
#[derive(Clone, Copy)]
pub(crate) struct WanderSlot {
    /// The follower.
    pub(crate) follower: ObjectGuid,
    /// The slot's angle off the leader's heading. upstream: `FormationSlotData::GetAngle`.
    pub(crate) angle: f32,
    /// The slot's distance from the leader. upstream: `FormationSlotData::GetDistance`.
    pub(crate) dist: f32,
    /// The heading the follower's last slot step took, for softening its next turn.
    /// upstream: `FormationMovementGenerator::m_lastAngle` (starts at `0`).
    pub(crate) last_angle: f32,
}

/// `SPAWN_GROUP_FORMATION_OPTION_FOLLOWERS_WILL_NOT_PATHFIND_TO_LOCATION`: a formation whose
/// followers step straight to each slot instead of routing over the navmesh.
/// upstream: classic/src/game/Maps/SpawnGroupDefines.h (`= 0x01`)
const FORMATION_OPTION_FOLLOWERS_WILL_NOT_PATHFIND: u32 = 0x01;

/// `SPAWN_GROUP_FORMATION_TYPE_RANDOM`. upstream: classic/src/game/Maps/SpawnGroupDefines.h.
const FORMATION_TYPE_RANDOM: u32 = 0;

impl WanderFormation {
    /// The formation took shape `shape` (`SpawnGroupFormationType`).
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `FormationData::SwitchFormation` (:810-819)
    pub(crate) const fn set_shape(&mut self, shape: u32) {
        self.random_shape = shape == FORMATION_TYPE_RANDOM;
    }

    /// `slots` are who follows now: a follower that stays keeps the heading of its last step.
    pub(crate) fn seat(&mut self, slots: impl Iterator<Item = WanderSlot>) {
        let held = std::mem::take(&mut self.slots);
        self.slots = slots
            .map(|mut slot| {
                if let Some(kept) = held.iter().find(|kept| kept.follower == slot.follower) {
                    slot.last_angle = kept.last_angle;
                }
                slot
            })
            .collect();
    }

    /// The followers of a formation of `shape` (`SpawnGroupFormationType`) with `options`
    /// (`spawn_group_formation.formationoptions`).
    pub(crate) const fn new(shape: u32, options: u32, slots: Vec<WanderSlot>) -> Self {
        Self {
            random_shape: shape == FORMATION_TYPE_RANDOM,
            uses_mmap: options & FORMATION_OPTION_FOLLOWERS_WILL_NOT_PATHFIND == 0,
            slots,
        }
    }
}

impl WanderSlot {
    /// A fresh slot (no turn taken yet).
    pub(crate) const fn new(follower: ObjectGuid, angle: f32, dist: f32) -> Self {
        Self {
            follower,
            angle,
            dist,
            last_angle: 0.0,
        }
    }
}
