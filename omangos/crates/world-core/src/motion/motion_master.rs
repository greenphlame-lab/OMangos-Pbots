//! The per-unit movement arbiter: a stack of typed [`MovementGenerator`]s that owns the single
//! [`MoveSpline`] cursor, with exactly one generator (`top()`) driving the unit at a time. This is
//! the Rust port of CMaNGOS' `MotionMaster` — the piece whose absence let ~8 independent OMaNGOS
//! subsystems write one unit's position with no arbiter (the "snapping / yo-yo / glitch around"
//! class; see ADR 0011 and the parity audit reports 04/11).
//!
//! Design: generators are **pure decision functions**. Each tick the world builds a read-only
//! [`MotionCtx`] (owner transform, optional resolved target snapshot, the in-flight leg's state)
//! and calls [`MotionMaster::decide`], which ticks only `top()` and returns a [`MotionAction`] —
//! "(re)launch a leg to D", "snap to P", "I'm done (pop me)", or "idle". The world performs the
//! navmesh pathing + packet IO the action implies, then calls [`MotionMaster::advance`] to step the
//! owned spline. Keeping nav/IO in the world and logic/spline here matches the house "map-owned
//! state + channels, no `Arc<Mutex>`" rule and makes the generators unit-testable without a map.
//!
//! upstream: `classic/src/game/MotionGenerators/MotionMaster.{h,cpp}` (the generator stack) +
//! `MovementGenerator.h` (the Initialize/Reset/Interrupt/Finalize generator contract). This stage
//! ports the [`IdleMovementGenerator`], [`PointMovementGenerator`] and `FollowMovementGenerator`;
//! Chase/Fleeing/Waypoint land in later stages (ADR 0011 S4/S5).

use std::time::Duration;

use rand::Rng;
use shared::ObjectGuid;
// The whole world tick is tokio-timed; the master shares that clock so paused-time tests advance the
// spline/poll cadence identically to the rest of the server. The generators stay pure (they touch no
// map/IO) — using a tokio `Instant` is just the shared monotonic clock, not a runtime dependency.
use tokio::time::Instant;

use super::move_spline::{Facing, Location, MoveSpline, UpdateResult};
use super::spline::Vec3;

/// Base run speed in yards/second. upstream: `baseMoveSpeed[MOVE_RUN]` (Unit.cpp). Mirrors
/// [`crate::update::RUN_SPEED`]; redefined here so the generator math is self-contained.
const RUN_SPEED: f32 = 7.0;

/// Base walk speed in yards/second. upstream: `baseMoveSpeed[MOVE_WALK]` (Unit.cpp). Mirrors
/// [`crate::update::WALK_SPEED`]; the floor of a follower's catch-up speed.
const WALK_SPEED: f32 = 2.5;

/// The launch velocity that means "the unit's own speed for this gait": the world resolves it at
/// launch from the unit's live walk or run speed (template multipliers and speed auras included).
/// Generators whose upstream counterpart never sets a velocity (waypoint, path, wander, confused)
/// launch with it. upstream: classic/src/game/Movement/MoveSplineInit.cpp `MoveSplineInit::Launch`
/// (`if (args.velocity == 0.f) args.velocity = unit.GetSpeed(SelectSpeedType(moveFlags))`).
pub const UNIT_SPEED: f32 = 0.0;

/// Which generator is on top — for introspection/tests and the world's per-kind handling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeneratorKind {
    /// The stack floor: stand still. upstream: `IdleMovementGenerator` (`si_idleMovement`).
    Idle,
    /// A one-shot move to a fixed point. upstream: `PointMovementGenerator`.
    Point,
    /// Continuous offset trailing of a target. upstream: `FollowMovementGenerator`.
    Follow,
    /// Combat pursuit of a victim, aiming at its CURRENT position (no prediction). upstream:
    /// `ChaseMovementGenerator`.
    Chase,
    /// Continuous run-away fleeing while feared / assist-fleeing. upstream: `FleeingMovementGenerator`
    /// (+ `PanicMovementGenerator` for the timed assist flee).
    Fleeing,
    /// Autonomous waypoint locomotion: walk a fixed path node→node, pausing per node, wrapping
    /// cyclically (a `creature_movement` patrol). upstream: `WaypointMovementGenerator<Creature>`.
    Waypoint,
    /// Origin-anchored random movement: calm spawn-point wander (1–3 leg bursts then a long pause)
    /// or twitchy confused stagger (a 2.5-yd re-pick every 0.5–1.5 s). upstream:
    /// `WanderMovementGenerator` / `ConfusedMovementGenerator` (both `AbstractRandomMovementGenerator`).
    Random,
    /// A fixed path FLOWN rather than walked — `MovementType` 3 (`PATH_MOTION_TYPE`): sharks,
    /// drakes, the Brood of Nozdormu. One cyclic spline when the path has no waits, flown in pieces
    /// when it does. upstream: `FixedPathMovementGenerator` (the `Creature&` constructor: cyclic,
    /// flying).
    FixedPath,
    /// A corpse dropping out of the air to the ground under it. upstream: `FallMovementGenerator`.
    Fall,
    /// An evading creature running back to its reset point: a routed leg at its own run speed
    /// that ends facing the spawn orientation, finishing when the spline does. upstream:
    /// `HomeMovementGenerator<Creature>` (`HOME_MOTION_TYPE`).
    Home,
    /// A pet told to stay holding its stay point: one run there, then standing on it for as long
    /// as it is on the stack — its presence is the pet's `UNIT_STAT_STAY`. upstream:
    /// `StayMovementGenerator` (`STAY_MOTION_TYPE`).
    Stay,
}

/// A position + facing the generator reads/produces. upstream: `Movement::Location`.
pub type Transform = Location;

/// The live pose of the transport a passenger mover stands on — the frame its transport-local
/// splines are laid out in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeckPose {
    /// World position of the transport.
    pub x: f32,
    /// World position of the transport.
    pub y: f32,
    /// World position of the transport.
    pub z: f32,
    /// The transport's facing.
    pub orientation: f32,
}

impl DeckPose {
    /// A deck-local location carried into the world by this deck.
    /// upstream: `GenericTransport::CalculatePassengerPosition`.
    #[must_use]
    pub fn to_world(self, local: Location) -> Location {
        let (x, y, z, orientation) = crate::transports::passenger_position(
            (self.x, self.y, self.z, self.orientation),
            (
                local.point.x,
                local.point.y,
                local.point.z,
                local.orientation,
            ),
        );
        Location {
            point: Vec3::new(x, y, z),
            orientation,
        }
    }

    /// A world location in this deck's local frame — the inverse of [`DeckPose::to_world`].
    /// upstream: `GenericTransport::CalculatePassengerOffset`.
    #[must_use]
    pub fn to_local(self, world: Location) -> Location {
        let (x, y, z, orientation) = crate::transports::passenger_offset(
            (self.x, self.y, self.z, self.orientation),
            (
                world.point.x,
                world.point.y,
                world.point.z,
                world.orientation,
            ),
        );
        Location {
            point: Vec3::new(x, y, z),
            orientation,
        }
    }
}

/// What the world tells a generator about the unit it is following/chasing this tick. Resolved by
/// the world before [`MotionMaster::decide`] (the generator names its target via
/// [`MovementGenerator::target`]).
#[derive(Clone, Copy, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per independent per-tick read the generator makes off i_target; \
              folding them into enums would invent states upstream does not have"
)]
pub struct TargetSnapshot {
    /// The target no longer exists (despawned / left the map). upstream: `!i_target.isValid()`.
    pub gone: bool,
    /// The target's current transform.
    pub at: Transform,
    /// The target is moving this tick (server spline in flight, or it relocated since last poll).
    /// upstream: `m_targetMoving` (the movement-flag read, approximated by relocation).
    pub moving: bool,
    /// The target is in WALK gait this tick (its `MOVEFLAG_WALK_MODE`), so a follower matches it and
    /// walks instead of running. upstream: `FollowMovementGenerator::EnableWalking` = `i_target->
    /// IsWalking()`.
    pub walking: bool,
    /// The endpoint of the segment the target's own spline is currently traversing, when it is a
    /// server-driven mover. upstream: `i_target->movespline->CurrentDestination()`.
    pub current_destination: Option<Vec3>,
    /// The target's run speed (yd/s) for the moving-player velocity lookahead. upstream:
    /// `i_target->GetSpeedInMotion()`.
    pub run_speed: f32,
    /// The target is itself running a random-wander generator, which doubles a follower's
    /// recalculate band — a wandering master jitters, and reacting to every jitter would relaunch
    /// the follower's leg constantly. upstream: `FollowMovementGenerator::GetDynamicTargetDistance`
    /// (`i_target->GetMotionMaster()->GetCurrentMovementGeneratorType() == RANDOM_MOTION_TYPE`).
    pub wandering: bool,
}

/// Where an offset (caster) chase must stop along its routed path: the first node no further than
/// `dist` yards from `at`, from which `at` is in line of sight. Upstream builds the SAME
/// melee-bound path a melee chase builds and then cuts it here, rather than aiming at a shorter
/// destination — which is why a caster with no such node on its route walks all the way in instead
/// of parking somewhere it cannot cast from.
///
/// upstream: `ChaseMovementGenerator::CutPath` — `dist = i_offset * CHASE_MOVE_CLOSER_FACTOR +
/// GetCombinedCombatReach(owner, false) * CHASE_DEFAULT_RANGE_FACTOR`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathCut {
    /// The chased victim's position — both the range anchor and the eye the sight test runs from.
    pub at: Vec3,
    /// How close to `at` a node must be to end the approach (yards).
    pub dist: f32,
}

/// The world-resolved chase geometry a [`ChaseGenerator`] cannot compute on its own (it touches no
/// map): the contact point to run to, the relaunch band, and the in-melee backpedal/fan-out points.
/// Populated only when the active generator is a [`ChaseGenerator`]. upstream: the world-side calls
/// `ChaseMovementGenerator` makes into the map — `_getLocation` (`GetNearPoint`),
/// `GetDynamicTargetDistance`, `Backpedal`/`FanOut` (`GetNearPoint`).
#[derive(Clone, Copy, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one answer per independent world test the chase reads (in melee, owner within reach, walking, too close), not a state machine"
)]
pub struct ChaseInput {
    /// The contact point: `CHASE_DEFAULT_RANGE_FACTOR` (0.5) × combined melee reach from the target
    /// toward the owner, ground-snapped. upstream: `_getLocation` →
    /// `GetDynamicTargetDistance(forRangeCheck=false)` = `0.5 * GetCombinedCombatReach(true)`.
    pub contact: Vec3,
    /// The relaunch threshold (yards): combined melee reach (floored at `ATTACK_DISTANCE`). The
    /// in-flight leg is relaunched when the target strays farther than this from the leg's final
    /// destination. upstream: `RequiresNewPosition` with `GetDynamicTargetDistance(forRangeCheck=true)`
    /// = `i_offset + GetCombinedCombatReach(true)` (`i_offset` == 0, `m_moveFurther` == false → a
    /// bare `> dist²` test, no hysteresis band).
    pub recheck_dist: f32,
    /// Whether the owner is within combined melee reach of the target — the "reached" approximation
    /// gating backpedal/fan-out. upstream: `i_targetReached`.
    pub in_melee: bool,
    /// Whether the owner's own position is within combat reach of the target — what a relaunch
    /// that does not move it falls back on for its reachability. upstream:
    /// `IsReachablePositionToTarget(owner, owner.GetPosition…, *i_target)` in
    /// `HandleTargetedMovement`.
    pub owner_reaches: bool,
    /// The chase-leg run speed (yd/s), already wounded-slowed and gait-resolved. upstream:
    /// `GetSpeed` / `SetCombatSlowed`.
    pub run_speed: f32,
    /// Walk (vs run) chase gait. upstream: `ChaseMovementGenerator::EnableWalking` (`m_walk`).
    pub walk: bool,
    /// The target's player-controlled victim crept inside the owner's model → step back out.
    /// upstream: `Backpedal` too-close test (`< targetDist² * 0.33`).
    pub too_close: bool,
    /// The backpedal contact point (valid when `too_close`). upstream: `Backpedal`'s `GetNearPoint`.
    pub backpedal: Vec3,
    /// A fan-out contact point when a stationary sibling attacker is stacked within 1 yd of the
    /// owner; `None` otherwise. upstream: `FanOut`'s `GetNearPoint`.
    pub fanout: Option<Vec3>,
    /// Absolute angle to face the target on arrival. upstream: `DispatchSplineToPosition`'s
    /// `init.SetFacing(i_target)`.
    pub face: f32,
    /// Where the approach must stop when the owner holds a ranged-mode offset; `None` for a melee
    /// chase, which runs its whole route to [`contact`](Self::contact). Only the chase relaunch
    /// carries it — backpedal, fan-out and distancing legs all pass `cutPath = false` upstream.
    pub cut: Option<PathCut>,
}

/// The world-resolved flee geometry a [`FleeGenerator`] cannot compute on its own: the freshly
/// sampled run-away destination for this tick, the owner's run speed, and whether the fear/flee
/// window has closed. The world resolves a candidate `dest` (away from the fear source / nearest
/// threat) each tick; the *generator* decides WHEN to commit one as a fresh leg (the 0.5–1.5 s
/// repick cadence). Populated only while `top()` is [`GeneratorKind::Fleeing`]. upstream: the
/// per-`_setLocation` inputs of `FleeingMovementGenerator` (the fear-origin anchor + the run gait),
/// which only the owner's map can evaluate.
#[derive(Clone, Copy, Debug)]
pub struct FleeInput {
    /// Where to run this repick — a ground-snapped point away from the fear source / nearest threat.
    /// upstream: `FleeingMovementGenerator::_setLocation`'s random point about the fear origin within
    /// the quiet-range-scaled radius.
    pub dest: Vec3,
    /// The owner's run speed (yd/s). upstream: the `i_walk = false` run gait.
    pub run_speed: f32,
    /// The fear/flee window has closed (the fear aura faded and any assist-flee timer elapsed): the
    /// generator finishes so the suspended chase/primary beneath resumes. upstream: the
    /// `PanicMovementGenerator` `m_fleeingTimer` / the fear aura driving `MoveFleeing` having ended.
    pub done: bool,
}

/// The world-resolved per-tick geometry a [`RandomGenerator`] cannot compute on its own: a freshly
/// sampled random point within the wander radius of the FIXED origin (the spawn anchor for calm
/// wander, the confuse origin for confused movement — sampled around the anchor, NEVER the live
/// position, which is the M8 confused-drift fix), the walk/run gait, and whether the wander/confuse
/// window has closed. The world samples a candidate `dest` each tick; the *generator* decides WHEN
/// to commit one as a fresh leg (the burst/pause cadence, or the twitchy confused re-pick).
/// Populated only while `top()` is [`GeneratorKind::Random`]. upstream: the per-`_setLocation`
/// inputs of `AbstractRandomMovementGenerator` (`WanderMovementGenerator` / `ConfusedMovementGenerator`)
/// — the origin-anchored random point + the walk gait, which only the owner's map can evaluate.
#[derive(Clone, Copy, Debug)]
pub struct WanderInput {
    /// The freshly sampled, ground-snapped random point within the radius of the FIXED origin.
    /// upstream: `AbstractRandomMovementGenerator::_setLocation`'s `ComputePathToRandomPoint`
    /// about `(i_x, i_y, i_z)` within `i_radius`.
    pub dest: Vec3,
    /// Walk (vs run) gait. upstream: `MoveSplineInit::SetWalk(i_walk)` (calm wander and confused
    /// both default `i_walk = true`; a `CREATURE_EXTRA_FLAG_RUN_DURING_WANDER` creature runs).
    pub walk: bool,
    /// The wander/confuse window has closed (the confuse aura faded, or the unit was stunned/rooted/
    /// killed): the generator finishes so the stack resumes the suspended mode beneath. upstream: the
    /// random generator's `Update` returning false / the CC aura driving `MoveConfused` having ended.
    pub done: bool,
}

/// The read-only per-tick snapshot a generator decides from. Built by the world.
#[derive(Clone, Copy, Debug)]
pub struct MotionCtx {
    /// Now (for poll cadence). upstream: the `time_diff` accumulator behind `i_recheckDistance`.
    pub now: Instant,
    /// The owner's current transform.
    pub owner: Transform,
    /// The owner is player-controlled (a bot/player) vs a creature pet — sets the follow poll
    /// multiplier. upstream: `owner.HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_PLAYER_CONTROLLED)`.
    pub owner_is_player: bool,
    /// The owner's run-speed rate, scaling both launch velocity and the poll cadence. upstream:
    /// `owner.GetSpeedRateInMotion()`.
    pub owner_speed_rate: f32,
    /// The owner's bounding radius (`DEFAULT_WORLD_OBJECT_SIZE` 0.389 for a player), which sets the
    /// width of a follower's recalculate band. upstream: `owner.GetObjectBoundingRadius()`.
    pub owner_bounding_radius: f32,
    /// The bounding radius of `top()`'s target; 0 when it names none. upstream:
    /// `i_target->GetObjectBoundingRadius()`.
    pub target_bounding_radius: f32,
    /// A leg is currently in flight (the owned spline has not finalised).
    pub has_spline: bool,
    /// The in-flight leg's final destination, if any — for `RequiresNewPosition`'s heel test.
    pub spline_final: Option<Vec3>,
    /// The resolved snapshot of `top()`'s target, when it named one.
    pub target: Option<TargetSnapshot>,
    /// The world-resolved chase geometry, populated only when `top()` is a [`ChaseGenerator`].
    pub chase: Option<ChaseInput>,
    /// The world-resolved flee geometry, populated only while `top()` is a [`FleeGenerator`].
    pub flee: Option<FleeInput>,
    /// The world-resolved random-wander geometry, populated only while `top()` is a
    /// [`RandomGenerator`] (calm spawn-point wander or confused stagger).
    pub wander: Option<WanderInput>,
}

/// What the active generator wants the world to do this tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MotionAction {
    /// Nothing new — keep advancing any in-flight leg. upstream: a poll that did not `RequiresNewPosition`.
    Idle,
    /// (Re)issue a leg to `dest` at `speed` (yd/s). The world navmesh-routes it, builds the spline
    /// and broadcasts. upstream: `MoveSplineInit::Launch` after `_setLocation`.
    LaunchTo {
        /// World-space destination (the heel point for follow, the order point for point-move).
        dest: Vec3,
        /// Build speed in yards/second.
        speed: f32,
        /// Walk (vs run) gait for the wire flag.
        walk: bool,
        /// Arrival facing.
        facing: Facing,
        /// Truncate the routed path at the first node that is both in range of, and in sight of,
        /// the chased victim — the offset (caster) chase's "run at the victim but stop where you
        /// can cast". `None` on every other leg, which walks its route whole.
        /// upstream: `DispatchSplineToPosition`'s `cutPath` argument → `ChaseMovementGenerator::CutPath`.
        cut: Option<PathCut>,
        /// The chased victim the routed leg must end within combat reach of, or the world refuses
        /// to launch it (no spline, the creature stays put and reads as unreachable). Only the chase
        /// relaunch toward a moved victim checks; every other leg is `None`.
        /// upstream: `DispatchSplineToPosition`'s `checkReachable` argument
        /// (`IsReachablePositionToTarget` on the path's last point → `m_reachable = false; return
        /// false;`).
        reach_check: Option<ObjectGuid>,
    },
    /// (Re)issue this generator's fixed path as a FLYING spline starting from the unit's current
    /// position. The points themselves are owned by the generator and read back through
    /// [`MotionMaster::fixed_path`] — they are a `Vec`, so they cannot ride in this `Copy` action.
    /// The world flies them directly, with no navmesh routing: a `PATH_MOTION_TYPE` mover is
    /// airborne by construction (`m_flying = true`, so `Move` takes the `SetFly()` branch and never
    /// touches the ground path). upstream: `FixedPathMovementGenerator::Move` —
    /// `init.MovebyPath(m_spline); init.SetFly(); [init.SetCyclic();] init.Launch()`.
    LaunchFixedPath {
        /// Fly the points (a Catmull-Rom flying spline) rather than walk them (a linear spline from
        /// the unit's position through the nodes, still off the navmesh). upstream:
        /// `FixedPathMovementGenerator::Move` — `if (m_flying) init.SetFly(); else { /* non
        /// catmullrom */ ... }`.
        flying: bool,
        /// Build speed in yards/second.
        speed: f32,
        /// Walk (vs run) gait for the wire flag.
        walk: bool,
        /// Fly the points as one closed loop (`init.SetCyclic()`) rather than an open leg.
        cyclic: bool,
        /// Arrival facing (open legs only; a cyclic launch never carries one — upstream's
        /// `m_orientation` stays `nullopt` on the cyclic branch).
        facing: Facing,
    },
    /// Puts the unit at `at` facing `orientation`, with no travel. upstream: `Unit::NearTeleportTo`.
    NearTeleport {
        /// World-space destination.
        at: Vec3,
        /// Facing on arrival.
        orientation: f32,
    },
    /// This generator has finished; the world pops it and resumes the one beneath. upstream: a
    /// generator's `Update` returning `false` → `MovementExpired`.
    Done,
}

/// What became of the leg a generator's [`MotionAction::LaunchTo`] asked for, reported back once the
/// world has routed it — the generator touches no map, so it learns its dispatch's result here.
/// upstream: the return of `ChaseMovementGenerator::DispatchSplineToPosition` /
/// `FollowMovementGenerator::Move`, and the `PathFinder::getPathType()` their `i_path` keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegOutcome {
    /// The leg flies. `normal`: its path is `PATHFIND_NORMAL` (with or without
    /// `PATHFIND_NOT_USING_PATH`), not `PATHFIND_INCOMPLETE` or `PATHFIND_NOPATH`.
    Launched {
        /// The path type carries `PATHFIND_NORMAL`.
        normal: bool,
    },
    /// The chase relaunch's route ends out of combat reach of its victim, so it does not fly.
    /// upstream: `DispatchSplineToPosition`'s `checkReachable` (`m_reachable = false; return false;`).
    OutOfReach,
    /// No route: nothing flies (`PATHFIND_NOPATH`). For the chase relaunch, `owner_reaches` is
    /// whether the owner's own position is within combat reach of its victim (`None` on every
    /// other leg). upstream: `DispatchSplineToPosition`'s `if (getPathType() & PATHFIND_NOPATH)
    /// return false;`, then `HandleTargetedMovement`'s `IsReachablePositionToTarget` fallback.
    NoPath {
        /// The owner, where it stands, is within combat reach of the chased victim.
        owner_reaches: Option<bool>,
    },
}

/// One movement mode. Pure: it reads [`MotionCtx`] and mutates only its own state. upstream:
/// `MovementGenerator` (Initialize/Reset/Interrupt/Finalize collapse into construction + `decide` +
/// the world's pop, since the generator holds no map handle).
pub trait MovementGenerator: Send + Sync {
    /// Which mode this is.
    fn kind(&self) -> GeneratorKind;
    /// The unit this generator tracks (so the world resolves a [`TargetSnapshot`]); `None` for
    /// untargeted modes (idle, point).
    fn target(&self) -> Option<ObjectGuid> {
        None
    }
    /// The fixed world point this generator was launched toward — the REQUESTED destination, not the
    /// nav-snapped spline endpoint. Only [`PointGenerator`] carries one (`None` for every targeted /
    /// idle mode). Used to dedup a re-issued `move_to` against the leg already in flight: the bot brain
    /// re-issues the same travel destination every tick, and the leg's spline ENDS at the mesh-snapped
    /// route endpoint (which can sit several yards off the raw request through crevice-y city meshes),
    /// so deduping on the spline end relaunched the leg every tick — stutter/teleport on the client and
    /// a redundant `find_path` each tick. Deduping on the request instead keeps the in-flight leg.
    fn point_dest(&self) -> Option<Vec3> {
        None
    }
    /// The points this generator wants flown next — the whole ring on the cyclic arm, the current
    /// leg's node on the delay-split one. `None` for every mode but [`FixedPathGenerator`]. Read
    /// alongside [`MotionAction::LaunchFixedPath`], which cannot carry them (the action is `Copy`).
    /// upstream: `AbstractPathMovementGenerator::m_spline`.
    fn fixed_path(&self) -> Option<&[Vec3]> {
        None
    }
    /// Where an evading creature runs home to when this is its default movement, if the mode keeps
    /// one of its own. `None` (every mode but [`WaypointGenerator`]) defers to the creature's
    /// combat start position. upstream: `MovementGenerator::GetResetPosition` (`false` by default).
    fn reset_position(&self) -> Option<Transform> {
        None
    }
    /// Whether the generator wants to RESOLVE geometry + decide on this tick, vs. let the in-flight
    /// leg keep advancing. The world ticks locomotion at a high rate (the `MoveSpline` cursor must
    /// advance smoothly every frame), but the expensive per-tick path/contact resolve is only needed
    /// when `decide` would actually act — i.e. when the generator's recheck/poll timer is due. On a
    /// non-due tick the world skips the resolve entirely and just advances the spline. Default `true`
    /// (cheap generators always resolve). upstream: `MoveSpline` advances every world frame while
    /// pathfinding runs only on `i_recheckDistance` (chase) / the follow poll.
    fn poll_due(&self, _now: Instant) -> bool {
        true
    }
    /// Decide this tick's action from the read-only context.
    fn decide(&mut self, ctx: &MotionCtx) -> MotionAction;
    /// In-place re-issue hook for a re-called follow. The bot brain re-issues `follow` every tick
    /// (the formation-follow BT leaf), so the seam must be idempotent: if the active generator is
    /// already a follow, update its offset/target *without* resetting the poll cadence rather than
    /// pushing a fresh generator (which would relaunch the spline every tick = stutter). The default
    /// returns `false` ("I am not a follow — replace me"); [`FollowGenerator`] overrides it to
    /// absorb the re-issue and return `true`. upstream: `MotionMaster::MoveFollow` mutating an
    /// existing `FollowMovementGenerator` instead of stacking a new one.
    fn retarget_follow(&mut self, _target: ObjectGuid, _dist: f32, _angle: f32) -> bool {
        false
    }
    /// The `(target, dist, angle)` a follow generator trails at; `None` for every other mode.
    /// upstream: `FollowMovementGenerator::GetCurrentTarget` / `i_offset` / `i_angle`.
    fn follow_params(&self) -> Option<(ObjectGuid, f32, f32)> {
        None
    }
    /// A follow generator's slot changed: its next poll comes at once and goes to the slot even if
    /// the target has not moved. No-op for every other mode. upstream:
    /// `FormationSlotData::GetRecomputePosition`, read by
    /// `FormationMovementGenerator::HandleTargetedMovement` (:1432-1436).
    fn recompute_slot(&mut self) {}
    /// A follow's next look at its target waits for `at`, while a leg launched for it from outside
    /// runs out. Every other mode has no such look to put off. upstream:
    /// `FormationMovementGenerator::_setLocation` (:1482, `i_recheckDistance.Reset(nextUpdate)`)
    fn hold_poll_until(&mut self, _at: Instant) {}
    /// Whether a follow's heel is a formation slot. Every other mode has none.
    fn set_formation_slot(&mut self, _slot: bool) {}
    /// The node positions a waypoint walker walks; `None` for every other mode.
    fn node_positions(&self) -> Option<Vec<Vec3>> {
        None
    }
    /// In-place victim switch for a chase generator. When a taunt or threat change repoints the
    /// attacker at a new victim while the chase is already the active mover, the world updates the
    /// generator's target instead of popping and re-pushing — re-aiming at the new victim on the
    /// next poll. The default returns `false` ("I am not a chase — leave me"); [`ChaseGenerator`]
    /// overrides it. upstream: `ChaseMovementGenerator::_lostTarget` (victim switch) + a fresh
    /// `MoveChase` mutating the live generator.
    fn retarget_chase(&mut self, _target: ObjectGuid) -> bool {
        false
    }
    /// Drain the just-reached waypoint node id the world must fire `MovementInform`/script hooks
    /// for, clearing it so it fires exactly once. `None` for every non-waypoint mode (and for a
    /// waypoint tick that did not just arrive). The arrival is surfaced (not acted on) here because
    /// the hook is world IO; the generator stays pure. upstream: `WaypointMovementGenerator::
    /// OnArrived` → `InformAI(WAYPOINT_MOTION_TYPE, i_currentNode)` + `ScriptsStart`.
    fn take_arrival(&mut self) -> Option<u32> {
        None
    }
    /// The world dropped this generator's in-flight leg for a non-arrival reason (a chase popped
    /// off the top, or a script paused the waypoint walk): resume by re-walking the current target
    /// WITHOUT firing a spurious arrival. The default is a no-op (follow/chase/point/flee re-decide
    /// from scratch); [`WaypointGenerator`] overrides it to re-launch its current node. upstream:
    /// `WaypointMovementGenerator::Interrupt` (save `m_resetPoint`) + `Reset` (re-`SendNextWayPointPath`).
    fn interrupted(&mut self) {}
    /// The fixed point a flee mills around, captured when it began. `None` for every mode but
    /// [`FleeGenerator`]. upstream: `FleeingMovementGenerator`'s `i_x/i_y/i_z`.
    fn flee_anchor(&self) -> Option<Vec3> {
        None
    }
    /// Ask this generator to run a one-shot *distancing* leg to `dest` — the caster AI backing out
    /// of a victim's melee band after rooting/stunning it. Returns whether the request was taken
    /// (only a [`ChaseGenerator`] takes one; every other mode declines). The world resolves the
    /// destination because the generator touches no map. upstream:
    /// `MotionMaster::DistanceYourself` → `ChaseMovementGenerator::DistanceYourself`
    /// (`GetNearPoint` + `DispatchSplineToPosition`, then `m_currentMode = CHASE_MODE_DISTANCING`).
    fn distance_yourself(&mut self, _dest: Vec3) -> bool {
        false
    }
    /// Whether a distancing leg is in flight right now. upstream:
    /// `m_currentMode == CHASE_MODE_DISTANCING`.
    fn is_distancing(&self) -> bool {
        false
    }
    /// Drain the "the distancing leg just ended" latch, clearing it so the AI hook fires exactly
    /// once. Set when the leg finalises, when the world reports a movement failure, and when the
    /// generator finishes with a leg still running — the three upstream paths into
    /// `DistancingEnded`. Surfaced (not acted on) here because the hook is AI state; the generator
    /// stays pure. upstream: `HandleFinalizedMovement` / `HandleMovementFailure` / `Finalize`, all
    /// calling `owner.AI()->DistancingEnded()`.
    fn take_distancing_ended(&mut self) -> bool {
        false
    }
    /// The one-shot "the chase arrived" latch: the victim the owner must now face if it does not
    /// already. `None` for every mode but a chase. upstream: the direct `owner.SetInFront(target)`
    /// call in `ChaseMovementGenerator::HandleFinalizedMovement`, which a map-free generator cannot
    /// make.
    fn take_arrival_facing(&mut self) -> Option<ObjectGuid> {
        None
    }
    /// Whether this generator can reach what it is after. Every mode but a chase or a follow
    /// answers the base `true`. upstream: `MovementGenerator::IsReachable`.
    fn is_reachable(&self) -> bool {
        true
    }
    /// The world routed the leg this generator's last `LaunchTo` asked for: record the outcome.
    /// `in_flight` is whether a leg is flying once it has (the new one, or an older one a refused
    /// dispatch left running). A no-op for every mode but a chase or a follow.
    fn leg_planned(&mut self, _outcome: LegOutcome, _in_flight: bool) {}
}

/// The stack floor: stand still and never finish. upstream: `IdleMovementGenerator`.
#[derive(Debug, Default)]
pub struct IdleGenerator;

impl MovementGenerator for IdleGenerator {
    fn kind(&self) -> GeneratorKind {
        GeneratorKind::Idle
    }
    fn decide(&mut self, _ctx: &MotionCtx) -> MotionAction {
        MotionAction::Idle
    }
}

/// A one-shot move to a fixed point: launch once, idle while travelling, finish on arrival.
/// upstream: `PointMovementGenerator` (`MoveTo`/`MovePoint`).
#[derive(Debug)]
pub struct PointGenerator {
    dest: Vec3,
    speed: f32,
    walk: bool,
    facing: Facing,
    launched: bool,
}

impl PointGenerator {
    /// A run/walk move to `dest` at `speed` yd/s.
    #[must_use]
    pub fn new(dest: Vec3, speed: f32, walk: bool, facing: Facing) -> Self {
        Self {
            dest,
            speed,
            walk,
            facing,
            launched: false,
        }
    }

    /// A point generator for a leg the world has *already* launched and installed (the bot
    /// `move_to`/`bot_move_avoiding_mobs` seam builds the avoid-aware nav path and broadcasts
    /// synchronously, then hands the spline to the master). Skips the initial `LaunchTo`: it idles
    /// while the leg is in flight and pops the instant the spline finishes. upstream:
    /// `PointMovementGenerator` constructed for an already-issued `MovePoint`.
    #[must_use]
    pub fn launched(dest: Vec3, speed: f32, walk: bool, facing: Facing) -> Self {
        Self {
            dest,
            speed,
            walk,
            facing,
            launched: true,
        }
    }
}

impl MovementGenerator for PointGenerator {
    fn kind(&self) -> GeneratorKind {
        GeneratorKind::Point
    }
    fn point_dest(&self) -> Option<Vec3> {
        Some(self.dest)
    }
    fn decide(&mut self, ctx: &MotionCtx) -> MotionAction {
        if !self.launched {
            self.launched = true;
            return MotionAction::LaunchTo {
                dest: self.dest,
                speed: self.speed,
                walk: self.walk,
                facing: self.facing,
                cut: None,
                reach_check: None,
            };
        }
        // Travelling → idle; the leg finished (no spline) → arrived, pop.
        if ctx.has_spline {
            MotionAction::Idle
        } else {
            MotionAction::Done
        }
    }
    /// A leg taken away (a stun, a root) runs again from where the unit stands once it can move.
    /// upstream: `PointMovementGenerator::Interrupt` clears `UNIT_STAT_ROAMING_MOVE`, and `Update`
    /// re-`Initialize`s the move when that state is clear.
    fn interrupted(&mut self) {
        self.launched = false;
    }
}

/// An evading creature's run home: ONE routed leg to the reset point, at the creature's own run
/// speed, arriving on the reset orientation; it finishes the moment that spline does (`arrived`),
/// which is when the world fires the reached-home events. Interrupted (another mode pushed over it
/// and popped again), it relaunches the leg from wherever it now stands.
///
/// The no-route case is the world's: a path that is a bare shortcut (no navmesh route, or no mesh
/// at all) is flown at velocity 400 there, because the velocity depends on the route this pure
/// generator never sees.
///
/// upstream: classic/src/game/MotionGenerators/HomeMovementGenerator.cpp
/// `HomeMovementGenerator<Creature>::_setTargetLocation` (`MovebyPath`, `SetWalk(!runHome)`,
/// `SetFacing(pos.o)`, `SetVelocity(400)` on `PATHFIND_NOPATH | PATHFIND_SHORTCUT`) and `Update`
/// (`arrived = movespline->Finalized(); return !arrived;`)
#[derive(Debug)]
pub struct HomeGenerator {
    dest: Vec3,
    orientation: f32,
    launched: bool,
}

impl HomeGenerator {
    /// A run home to `dest`, ending facing `orientation`.
    #[must_use]
    pub fn new(dest: Vec3, orientation: f32) -> Self {
        Self {
            dest,
            orientation,
            launched: false,
        }
    }
}

impl MovementGenerator for HomeGenerator {
    fn kind(&self) -> GeneratorKind {
        GeneratorKind::Home
    }
    fn point_dest(&self) -> Option<Vec3> {
        Some(self.dest)
    }
    fn decide(&mut self, ctx: &MotionCtx) -> MotionAction {
        if !self.launched {
            self.launched = true;
            return MotionAction::LaunchTo {
                dest: self.dest,
                speed: UNIT_SPEED,
                // `runHome` is true for every combat evade.
                walk: false,
                facing: Facing::Angle(self.orientation),
                cut: None,
                reach_check: None,
            };
        }
        if ctx.has_spline {
            MotionAction::Idle
        } else {
            MotionAction::Done
        }
    }
    fn interrupted(&mut self) {
        self.launched = false;
    }
}

/// A pet told to stay: one leg to its stay point, run, ending on the stay orientation when one was
/// given; then it stands there and never finishes. Interrupted — a chase pushed over it and popped
/// again when the fight ends — it relaunches the leg from wherever the pet now stands, which is
/// how a staying pet walks back to its spot after a fight.
///
/// upstream: classic/src/game/MotionGenerators/PointMovementGenerator.h `StayMovementGenerator`
/// (:81-98: a `PointMovementGenerator(0, x, y, z, o, true, FORCED_MOVEMENT_RUN)`) and
/// classic/src/game/MotionGenerators/PointMovementGenerator.cpp (:188-215 — `Update` always
/// answers `true`, `Interrupt` clears `m_arrived`, and the base `Reset` re-runs `Initialize`;
/// `PointMovementGenerator::Move` sets the facing only for `m_o != 0.f`)
#[derive(Debug)]
pub struct StayGenerator {
    dest: Vec3,
    orientation: f32,
    launched: bool,
}

impl StayGenerator {
    /// Stay at `dest`, facing `orientation` on arrival (`0` keeps the travel facing).
    #[must_use]
    pub fn new(dest: Vec3, orientation: f32) -> Self {
        Self {
            dest,
            orientation,
            launched: false,
        }
    }
}

impl MovementGenerator for StayGenerator {
    fn kind(&self) -> GeneratorKind {
        GeneratorKind::Stay
    }
    fn point_dest(&self) -> Option<Vec3> {
        Some(self.dest)
    }
    fn decide(&mut self, _ctx: &MotionCtx) -> MotionAction {
        if self.launched {
            return MotionAction::Idle;
        }
        self.launched = true;
        MotionAction::LaunchTo {
            dest: self.dest,
            speed: UNIT_SPEED,
            // `FORCED_MOVEMENT_RUN` → `init.SetWalk(false)`.
            walk: false,
            facing: if self.orientation == 0.0 {
                Facing::Tangent
            } else {
                Facing::Angle(self.orientation)
            },
            cut: None,
            reach_check: None,
        }
    }
    fn interrupted(&mut self) {
        self.launched = false;
    }
}

/// How far a follower may fall behind its formation master before it stops looking for its slot and
/// runs to the master itself: three times its slot distance, 100 yards at most. `dist` is that slot
/// distance. upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `FormationMovementGenerator::FormationMovementGenerator` (:1165, `m_moveToMasterDistance`)
#[must_use]
pub fn formation_run_range(dist: f32) -> f32 {
    (dist * 3.0).min(100.0)
}

/// How far a follower may fall behind its formation master before it is put at the master: five
/// times its slot distance, 200 yards at least. upstream:
/// classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `FormationMovementGenerator::FormationMovementGenerator` (:1164, `m_tpDistance`)
#[must_use]
fn formation_teleport_range(dist: f32) -> f32 {
    (dist * 5.0).max(200.0)
}

/// Continuous offset trailing of a target, aiming where the target is HEADED (prediction) and
/// re-issuing only on the poll when the target actually moved past the band — the faithful follow
/// motion law. Outside a formation it NEVER teleports the follower: a far target is always WALKED to
/// (the world paths the leg), exactly as `FollowMovementGenerator::Move` always `PathFinder`-paths +
/// `MoveSplineInit`-launches; long-distance catch-up across the world is the bot brain's travel job,
/// not this generator's. A formation slot has `HandleMasterDistanceCheck` over all of that.
/// upstream: `FollowMovementGenerator` + `TargetedMovementGeneratorMedium::Update` (`_getLocation`,
/// `RequiresNewPosition`, `_getPollRate`).
#[derive(Debug)]
pub struct FollowGenerator {
    target: ObjectGuid,
    /// Offset distance. upstream: `PET_FOLLOW_DIST` / the formation slot distance.
    dist: f32,
    /// Offset angle off the target's facing. upstream: `PET_FOLLOW_ANGLE`.
    angle: f32,
    /// The target's position at the previous poll (relocation test). upstream: `i_lastTargetPos`.
    last_target_pos: Option<Vec3>,
    /// When the next reposition poll is due. upstream: `i_recheckDistance`.
    next_poll: Option<Instant>,
    /// Whether the last path this follow built is `PATHFIND_NORMAL`; `None` before it has built
    /// one. upstream: `i_path` (null until the first `Move`) and its `getPathType()`.
    path_normal: Option<bool>,
    /// The next poll goes to the heel even if the target has not moved. upstream:
    /// `FormationSlotData::m_recomputePosition`.
    recompute: bool,
    /// The heel is a formation slot: the follower walks to it at its own walk speed and takes the
    /// master's facing there, where a pet matches its master's gait. upstream:
    /// `FormationMovementGenerator::BuildPath` (:1236-1248, the finalized-master branch) and
    /// `_setLocation` (:1471-1477).
    formation_slot: bool,
}

impl FollowGenerator {
    /// upstream: `FOLLOW_RECALCULATE_RANGE` (2.5) — the dynamic-distance BASE the owner→target gap
    /// must clear before a repath.
    const RECALCULATE_RANGE: f32 = 2.5;
    /// upstream: `FOLLOW_DIST_GAP_FOR_DIST_FACTOR` (1.0) — the follow offset widens the band only
    /// when it is STRICTLY larger than this, which is why `PET_FOLLOW_DIST` (exactly 1.0) does not.
    const DIST_GAP_FOR_DIST_FACTOR: f32 = 1.0;
    /// A sub-this position delta counts as "did not move" (jitter guard for the exact C++ `!=`).
    const MOVE_EPSILON: f32 = 0.05;

    /// Trail `target` at `dist` yards, `angle` off its facing.
    #[must_use]
    pub fn new(target: ObjectGuid, dist: f32, angle: f32) -> Self {
        Self {
            target,
            dist,
            angle,
            last_target_pos: None,
            next_poll: None,
            path_normal: None,
            recompute: false,
            formation_slot: false,
        }
    }

    /// The reposition poll interval. upstream: `_getPollRate` = `min(max(rate, rate·mult), max)`
    /// with `rate = 400 ms × speed-rate`, `max = 800 ms × speed-rate`, `mult = 1` for a
    /// player-controlled follower else `2`.
    fn poll(owner_is_player: bool, speed_rate: f32) -> Duration {
        let rate = 400.0 * speed_rate;
        let mult = if owner_is_player { 1.0 } else { 2.0 };
        let ms = (rate * mult).min(800.0 * speed_rate).max(rate).max(1.0);
        // ms is a small positive count of milliseconds; the cast cannot truncate meaningfully.
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Duration::from_millis(ms as u64)
    }

    /// What a formation follower does about its master instead of its slot, if it has lost it: past
    /// the teleport range it is put at the master and looks for its slot from there; past the run
    /// range it runs at the master's own position, taking the master's facing, and does not look
    /// again until half the run is behind it. A poll stands in for `i_recheckDistance` there, which
    /// is also what holds `m_headingToMaster`: nothing moves this follower until that poll falls due.
    ///
    /// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
    /// `FormationMovementGenerator::HandleMasterDistanceCheck` (:1351-1394)
    fn master_distance_check(
        &mut self,
        ctx: &MotionCtx,
        target: &TargetSnapshot,
    ) -> Option<MotionAction> {
        let (owner, master) = (ctx.owner.point, target.at.point);
        let apart = (owner.x - master.x)
            .hypot(owner.y - master.y)
            .hypot(owner.z - master.z)
            - ctx.owner_bounding_radius
            - ctx.target_bounding_radius;
        if apart > formation_teleport_range(self.dist) {
            self.recompute = true;
            return Some(MotionAction::NearTeleport {
                at: master,
                orientation: target.at.orientation,
            });
        }
        if apart > formation_run_range(self.dist) {
            let run_speed = (RUN_SPEED * ctx.owner_speed_rate).max(0.1);
            self.next_poll = Some(ctx.now + Duration::from_secs_f32(apart / run_speed / 2.0));
            return Some(MotionAction::LaunchTo {
                dest: master,
                speed: UNIT_SPEED,
                walk: false,
                facing: Facing::Angle(target.at.orientation),
                cut: None,
                reach_check: None,
            });
        }
        None
    }
}

impl MovementGenerator for FollowGenerator {
    fn kind(&self) -> GeneratorKind {
        GeneratorKind::Follow
    }
    fn target(&self) -> Option<ObjectGuid> {
        Some(self.target)
    }
    fn poll_due(&self, now: Instant) -> bool {
        // Re-aim only when the follow poll is due; between polls the in-flight leg just advances.
        self.next_poll.is_none_or(|due| now >= due)
    }

    fn decide(&mut self, ctx: &MotionCtx) -> MotionAction {
        // The target vanished → finish so the stack resumes the mode beneath.
        let Some(target) = ctx.target else {
            return MotionAction::Done;
        };
        if target.gone {
            return MotionAction::Done;
        }
        // Hold until the poll is due. upstream: `i_recheckDistance.Passed()`.
        if self.next_poll.is_some_and(|due| ctx.now < due) {
            return MotionAction::Idle;
        }
        self.next_poll = Some(ctx.now + Self::poll(ctx.owner_is_player, ctx.owner_speed_rate));
        if self.formation_slot
            && let Some(far) = self.master_distance_check(ctx, &target)
        {
            return far;
        }

        let gap = horizontal_distance(ctx.owner.point, target.at.point);

        // `movingNow`: the target is moving if it runs a server spline OR relocated since last poll.
        // Capture the PREVIOUS poll's position before overwriting it — the relocation drives both the
        // move test and the velocity lead below.
        let prev_target_pos = self.last_target_pos;
        let moved_since_poll = prev_target_pos.is_some_and(|p| {
            (p.x - target.at.point.x).hypot(p.y - target.at.point.y) > Self::MOVE_EPSILON
                || (p.z - target.at.point.z).abs() > Self::MOVE_EPSILON
        });
        self.last_target_pos = Some(target.at.point);

        // The aim point — where the target is HEADED (upstream `_getLocation`):
        //  - a server-driven target: the endpoint of the segment it is currently traversing;
        //  - a moving target: a velocity lead along its OBSERVED motion vector (last poll's
        //    displacement, capped at one run-speed step);
        //  - a stationary target: its current position.
        // CRUCIAL: lead along the MOTION direction (prev→now), NOT the target's facing
        // (`orientation`). A player's facing swings freely with mouselook independent of where it is
        // moving, so a facing-based lead flings the aim — and the heel — sideways/backward each poll,
        // which is the visible "rollback / snap" jitter. The motion vector is stable under turning.
        // upstream: `_getLocation` predicting along `m_movementInfo.GetOrientationInMotion()` at
        // `GetSpeedInMotion()` (the motion direction + actual speed), not the unit's facing.
        // The heel ANGLE still uses the target's CURRENT orientation (`angle = to + GetAngle()`) so
        // the bot trails BEHIND the master's back — only the heel BASE is this aim point.
        // The lead is applied ONLY while the master is CURRENTLY moving (`target.moving` =
        // `m_targetMoving`), NOT merely because it relocated since the last poll. Gating on the live
        // flag drops the lead the instant the master stops, so the very next re-issue aims at the
        // master's actual position and the follower settles onto its exact heel instead of coasting a
        // lead-length PAST it (which parked ranged followers in front of a stopped master). upstream:
        // `FollowMovementGenerator::_getLocation` predicts only under `movingNow`.
        let aim = if let Some(dest) = target.current_destination {
            dest
        } else if let Some(prev) = prev_target_pos.filter(|_| target.moving) {
            let (dx, dy) = (target.at.point.x - prev.x, target.at.point.y - prev.y);
            let mag = dx.hypot(dy);
            if mag > Self::MOVE_EPSILON {
                // Lead one observed step ahead, capped so a long poll interval can't over-shoot.
                let lead = mag.min(target.run_speed.max(0.0));
                Vec3::new(
                    (dx / mag).mul_add(lead, target.at.point.x),
                    (dy / mag).mul_add(lead, target.at.point.y),
                    target.at.point.z,
                )
            } else {
                target.at.point
            }
        } else {
            target.at.point
        };

        // Re-issue gating (`targetRelocation`): the target moved at all this poll, OR the owner has
        // drifted past the dynamic target distance (measured owner→target = `RequiresNewPosition`'s
        // `i_target->GetDistance(actualPos)`, NOT target→heel). The threshold is
        // `GetDynamicTargetDistance(forRangeCheck=true)`, written out term by term:
        //   `(2.5 - targetBR) + FOLLOW_RECALCULATE_FACTOR × (ownerBR + targetBR)`
        // — and because that factor is exactly 1.0 the target radius CANCELS, leaving `2.5 + ownerBR`.
        // The follow offset joins only when it is strictly greater than the 1.0 gap factor (so
        // `PET_FOLLOW_DIST`, exactly 1.0, does not widen a pet's band), and the whole band DOUBLES
        // while the master runs a random-wander generator, so a follower does not relaunch its leg
        // on every jitter of a wandering master. upstream:
        // `FollowMovementGenerator::GetDynamicTargetDistance` + `RequiresNewPosition`.
        let mut recalc_band = Self::RECALCULATE_RANGE + ctx.owner_bounding_radius;
        if self.dist > Self::DIST_GAP_FOR_DIST_FACTOR {
            recalc_band += self.dist;
        }
        if target.wandering {
            recalc_band *= 2.0;
        }
        let owner_far = gap > recalc_band;
        if !(moved_since_poll || owner_far || std::mem::take(&mut self.recompute)) {
            return MotionAction::Idle;
        }

        let (hx, hy) = heel_point(aim.x, aim.y, target.at.orientation, self.dist, self.angle);
        // Skip a re-issue that would not move us. upstream: the `GetDistance(x,y,z) > 0.3` guard.
        if (ctx.owner.point.x - hx).hypot(ctx.owner.point.y - hy) <= 0.3 {
            return MotionAction::Idle;
        }
        // Launch speed + gait. upstream: `FollowMovementGenerator::GetSpeed` + `EnableWalking`
        // (`i_target->IsWalking()`).
        //  - A formation slot is walked to, near or far: `BuildPath` has neither a run nor a boost,
        //    and a follower too far behind for that has run to the master above.
        //  - Behind the recalc band (`owner_far` = `IsBoostAllowed`'s `RequiresNewPosition`): RUN and
        //    apply the catch-up boost `clamp(runBase + gap/runBase, walk, 40)`, regardless of the
        //    master's gait — the follower must recover the ~1-poll latency it loses each re-issue or it
        //    perpetually trails and stop-start stutters (the "slower / speedhack" vs C++). The boost
        //    overrides gait because catching up is a run.
        //  - Caught up and the master is WALKING: match its gait — walk flag + walk speed.
        //  - Caught up and the master is running: the follower's own run rate, no boost.
        let run_base = (RUN_SPEED * ctx.owner_speed_rate).max(0.1);
        let (speed, walk) = if self.formation_slot {
            (UNIT_SPEED, true)
        } else if owner_far {
            // Silvermoon: keep player-bot catch-up boost modest (<= 1.15x base run speed) so
            // following bots catch up smoothly without crossing the 1.12 client's sprint-animation
            // threshold while on foot; pets/creatures keep upstream's 40 yd/s ceiling.
            let max_boost = if ctx.owner_is_player {
                (run_base * 1.15).max(WALK_SPEED)
            } else {
                40.0
            };
            (
                (run_base + gap / run_base).clamp(WALK_SPEED, max_boost),
                false,
            )
        } else if target.walking {
            (WALK_SPEED, true)
        } else {
            (run_base, false)
        };
        let facing = if self.formation_slot {
            Facing::Angle(target.at.orientation)
        } else {
            Facing::Tangent
        };
        MotionAction::LaunchTo {
            dest: Vec3::new(hx, hy, aim.z),
            speed,
            walk,
            facing,
            cut: None,
            reach_check: None,
        }
    }

    /// Absorb a re-issued follow in place. Re-targeting onto a *different* unit resets the poll
    /// state (no prior position, re-aim immediately); re-issuing the same target only refreshes the
    /// offset/angle (a formation slot that drifts per tick) while preserving the recheck cadence so
    /// the spline is not relaunched every tick. upstream: `MoveFollow` updating the live generator.
    fn retarget_follow(&mut self, target: ObjectGuid, dist: f32, angle: f32) -> bool {
        if self.target != target {
            self.target = target;
            self.last_target_pos = None;
            self.next_poll = None;
            self.path_normal = None;
        }
        self.dist = dist;
        self.angle = angle;
        true
    }

    fn follow_params(&self) -> Option<(ObjectGuid, f32, f32)> {
        Some((self.target, self.dist, self.angle))
    }

    fn recompute_slot(&mut self) {
        self.next_poll = None;
        self.recompute = true;
    }

    fn hold_poll_until(&mut self, at: Instant) {
        self.next_poll = Some(at);
    }

    fn set_formation_slot(&mut self, slot: bool) {
        self.formation_slot = slot;
    }

    /// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
    /// `TargetedMovementGeneratorMedium::IsReachable` (`i_path ? i_path->getPathType() &
    /// PATHFIND_NORMAL : true`)
    fn is_reachable(&self) -> bool {
        self.path_normal.unwrap_or(true)
    }

    /// The path `Move` calculated stays the follow's `i_path` whether or not a spline flew on it.
    /// upstream: `FollowMovementGenerator::Move` (`i_path->calculate(x, y, z)`)
    fn leg_planned(&mut self, outcome: LegOutcome, _in_flight: bool) {
        self.path_normal = Some(matches!(outcome, LegOutcome::Launched { normal: true }));
    }
}

/// Combat pursuit of a victim, aiming at the victim's CURRENT position (NO prediction — unlike
/// follow), launching ONE leg and relaunching only when the target leaves the dynamic offset band
/// (throttled by the 250 ms recheck), and — once in melee — backpedalling or fanning out on the 2 s
/// closeness/fanning debounce. The world resolves the geometry it cannot ([`ChaseInput`]); this
/// generator owns the timers and the launch/idle decision. upstream: `ChaseMovementGenerator` +
/// `TargetedMovementGeneratorMedium::Update` (`HandleTargetedMovement`, `RequiresNewPosition`,
/// `i_recheckDistance`, `m_closenessAndFanningTimer`).
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per upstream `ChaseMovementGenerator` member — the distancing mode, its ended latch, `i_targetReached` and `m_reachable` are independent switches there"
)]
pub struct ChaseGenerator {
    /// The victim being pursued. upstream: `i_target`.
    target: ObjectGuid,
    /// When the next reposition poll is due — the relaunch/backpedal throttle. upstream:
    /// `i_recheckDistance` (reset to 250 ms each pass).
    recheck: Option<Instant>,
    /// The closeness/fanning debounce: `Some(expiry)` while armed; a reposition is eligible once
    /// `now >= expiry`. Disarmed (`None`) on a chase relaunch, re-armed on melee contact and after
    /// each reposition. upstream: `m_closenessAndFanningTimer` / `m_closenessExpired`.
    closeness: Option<Instant>,
    /// A distancing destination the AI asked for and this generator has not launched yet.
    /// upstream: the call into `ChaseMovementGenerator::DistanceYourself`, which dispatches its
    /// spline inline (this port defers it by one locomotion tick, since only the world builds legs).
    pending_distance: Option<Vec3>,
    /// A distancing leg is in flight: it owns the generator until it finalises — no relaunch, no
    /// backpedal, no fan-out. upstream: `m_currentMode == CHASE_MODE_DISTANCING`.
    distancing: bool,
    /// The one-shot "the distancing leg ended" latch the world drains to run the AI hook. upstream:
    /// the direct `owner.AI()->DistancingEnded()` calls, which a map-free generator cannot make.
    distancing_ended: bool,
    /// The last leg dispatched has been counted as arrived. upstream: `i_targetReached`.
    target_reached: bool,
    /// The leg just counted as arrived: the world turns the owner to face the victim. Drained by
    /// [`MovementGenerator::take_arrival_facing`].
    arrival_facing: bool,
    /// What the last relaunch decided about reaching the victim; only read once arrived.
    /// upstream: `m_reachable`.
    reachable: bool,
    /// This generator has run a chase leg of its own toward the victim. Until it has, standing in
    /// melee never arms the closeness debounce, so a creature that never moved to reach its victim
    /// never backpedals or fans out.
    ///
    /// NAMED DIVERGENCE: upstream's `HandleFinalizedMovement` also fires for an owner that never
    /// moved (`movespline->Finalized()` is true for a unit with no spline), so a creature the victim
    /// came to — a Warrior's Charge lands at the creature's own combat reach, inside the 0.33 ×
    /// reach² "too close" test — steps back two seconds after its stun ends. The server owner wants
    /// a charged creature to hold its ground and fight (S, 2026-12-05).
    approached: bool,
}

impl ChaseGenerator {
    /// upstream: the chase generator's `i_recheckDistance.Reset(250)`.
    const RECHECK_INTERVAL: Duration = Duration::from_millis(250);
    /// upstream: `CHASE_CLOSENESS_TIMER` (2000 ms).
    const CLOSENESS_TIMER: Duration = Duration::from_secs(2);
    /// Walk-gait velocity for the backpedal/fan-out legs (`DispatchSplineToPosition(walk=true)`),
    /// and for a walking chase. upstream: `baseMoveSpeed[MOVE_WALK]`; mirrors
    /// [`crate::update::WALK_SPEED`].
    const WALK_SPEED: f32 = 2.5;
    /// A relaunch that would move the owner less than this (squared 3D yards) is skipped. upstream:
    /// `owner.GetDistance(x, y, z, DIST_CALC_NONE) > 0.3f` (the `DIST_CALC_NONE` distance is squared).
    const RELAUNCH_EPSILON_SQ: f32 = 0.3;

    /// Pursue `target`.
    #[must_use]
    pub fn new(target: ObjectGuid) -> Self {
        Self {
            target,
            recheck: None,
            closeness: None,
            pending_distance: None,
            distancing: false,
            distancing_ended: false,
            target_reached: false,
            arrival_facing: false,
            reachable: true,
            approached: false,
        }
    }
}

impl MovementGenerator for ChaseGenerator {
    fn kind(&self) -> GeneratorKind {
        GeneratorKind::Chase
    }
    fn target(&self) -> Option<ObjectGuid> {
        Some(self.target)
    }
    fn poll_due(&self, now: Instant) -> bool {
        // Relaunch/reposition only when the 250 ms recheck is due; the leg advances between rechecks.
        // A distancing request bypasses the throttle: upstream dispatches its spline inline from the
        // AI call, so making it wait out a recheck would be a fresh delay of up to 250 ms.
        self.pending_distance.is_some() || self.recheck.is_none_or(|due| now >= due)
    }
    fn decide(&mut self, ctx: &MotionCtx) -> MotionAction {
        let action = self.handle_targeted_movement(ctx);
        // `if (owner.movespline->Finalized() && !i_targetReached) HandleFinalizedMovement(owner);`
        // runs every frame after the targeted handling: a chase with no leg in flight that has not
        // yet counted its last one as arrived does so now, and arriving clears reachability ("if
        // it's unreachable it will reset on next update"). A leg just asked for is the world's to
        // launch, and a finished generator arrives nowhere.
        // upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
        // `TargetedMovementGeneratorMedium::Update` (:97-98), `ChaseMovementGenerator::
        // HandleFinalizedMovement` (`i_targetReached = true`, `m_reachable = true`)
        if !ctx.has_spline
            && !self.target_reached
            && !matches!(action, MotionAction::LaunchTo { .. } | MotionAction::Done)
        {
            self.target_reached = true;
            self.reachable = true;
            // `if (!owner.HasInArc(i_target.getTarget(), 0.01f)) owner.SetInFront(...)`.
            self.arrival_facing = true;
        }
        action
    }

    /// Absorb a victim switch in place (taunt / threat change), re-aiming at the new target on the
    /// next poll. upstream: a fresh `MoveChase` mutating the live `ChaseMovementGenerator`.
    fn retarget_chase(&mut self, target: ObjectGuid) -> bool {
        if self.target != target {
            self.target = target;
            self.recheck = None;
            self.closeness = None;
            // A fresh generator's `i_targetReached(false)` / `m_reachable(true)`.
            self.target_reached = false;
            self.reachable = true;
        }
        true
    }

    /// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
    /// `ChaseMovementGenerator::IsReachable` (`!i_targetReached || m_reachable`)
    fn is_reachable(&self) -> bool {
        !self.target_reached || self.reachable
    }

    /// A leg that flies (relaunch, backpedal, fan-out or distancing alike) leaves the chase
    /// travelling and reachable; a relaunch refused for ending out of reach marks it unreachable;
    /// a relaunch with no route at all leaves it unreachable only where the owner's own position
    /// is out of reach, and keeps an earlier "unreachable".
    ///
    /// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
    /// `ChaseMovementGenerator::DispatchSplineToPosition` (`m_reachable = false; return false;` /
    /// `m_reachable = true; return true;`) and its callers' `i_targetReached = false`, plus
    /// `HandleTargetedMovement`'s `if (m_reachable == false) return;` /
    /// `if (!IsReachablePositionToTarget(...)) m_reachable = false;`
    ///
    /// A refused dispatch with no older leg still flying is followed, in the same frame, by the
    /// arrival `Update` runs after `HandleTargetedMovement` — which clears reachability again for
    /// a chase not yet counted as arrived, so only the NEXT refused relaunch leaves it standing
    /// unreachable. upstream: `TargetedMovementGeneratorMedium::Update` (:95-98).
    fn leg_planned(&mut self, outcome: LegOutcome, in_flight: bool) {
        match outcome {
            LegOutcome::Launched { .. } => {
                self.target_reached = false;
                self.reachable = true;
                return;
            }
            LegOutcome::OutOfReach
            | LegOutcome::NoPath {
                owner_reaches: Some(false),
            } => self.reachable = false,
            LegOutcome::NoPath { .. } => {}
        }
        if !in_flight && !self.target_reached {
            self.target_reached = true;
            self.reachable = true;
        }
    }

    fn distance_yourself(&mut self, dest: Vec3) -> bool {
        self.pending_distance = Some(dest);
        true
    }

    fn is_distancing(&self) -> bool {
        self.distancing || self.pending_distance.is_some()
    }

    fn take_distancing_ended(&mut self) -> bool {
        std::mem::take(&mut self.distancing_ended)
    }

    fn take_arrival_facing(&mut self) -> Option<ObjectGuid> {
        std::mem::take(&mut self.arrival_facing).then_some(self.target)
    }

    /// The world dropped the in-flight leg without the generator arriving — a root, a stun, or a
    /// script freezing the chaser. A distancing leg cut short ends here, which is what
    /// `HandleMovementFailure` does before resetting the mode.
    /// upstream: `ChaseMovementGenerator::HandleMovementFailure`.
    fn interrupted(&mut self) {
        self.end_distancing();
    }
}

impl ChaseGenerator {
    /// The chase's per-frame decision short of arrival: finish on a vanished victim, run out a
    /// distancing leg, and on the 250 ms recheck relaunch, backpedal or fan out.
    /// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
    /// `ChaseMovementGenerator::HandleTargetedMovement`
    fn handle_targeted_movement(&mut self, ctx: &MotionCtx) -> MotionAction {
        // The victim vanished → finish so the stack resumes the suspended follow/idle beneath. A
        // distancing leg still running when the generator finishes ends here, exactly as
        // `ChaseMovementGenerator::Finalize` calls `DistancingEnded` on the way out.
        let Some(target) = ctx.target else {
            return self.finish();
        };
        if target.gone {
            return self.finish();
        }
        // A distancing leg owns the generator until its spline finalises: no relaunch band, no
        // backpedal, no fan-out. On finalisation the AI hook is latched for the world and the
        // closeness debounce is (re-)armed, which is what `HandleFinalizedMovement` does for every
        // mode before switching back to `CHASE_MODE_NORMAL`. This sits above the recheck throttle
        // because upstream runs `HandleFinalizedMovement` every frame, not every 250 ms.
        // upstream: the `m_currentMode != CHASE_MODE_DISTANCING` guard around `RequiresNewPosition`
        // + `HandleFinalizedMovement`'s `CHASE_MODE_DISTANCING` arm.
        if self.distancing {
            if ctx.has_spline {
                return MotionAction::Idle;
            }
            self.distancing = false;
            self.distancing_ended = true;
            self.closeness = Some(ctx.now + Self::CLOSENESS_TIMER);
            self.recheck = Some(ctx.now + Self::RECHECK_INTERVAL);
            return MotionAction::Idle;
        }
        // No world geometry this tick (combat ended without a pop, or a non-chase tick) — hold the
        // in-flight leg rather than move blindly. The world's `end_attack`/`evade` pop is the normal
        // exit; this is only a defensive idle.
        let Some(chase) = ctx.chase else {
            return MotionAction::Idle;
        };

        // A distancing request the AI raised: run away from the victim at the chase gait, facing the
        // direction of travel — `DistanceYourself`'s `DispatchSplineToPosition(…, walk = false,
        // cutPath = false)` passes `target = false`, so NO arrival facing is set.
        // upstream: `ChaseMovementGenerator::DistanceYourself`.
        if let Some(dest) = self.pending_distance.take() {
            self.distancing = true;
            self.closeness = None;
            return MotionAction::LaunchTo {
                dest,
                speed: chase.run_speed,
                walk: false,
                facing: Facing::Tangent,
                // `DistanceYourself`'s dispatch passes `cutPath = false`: the leg runs its whole
                // length out of the melee band.
                cut: None,
                reach_check: None,
            };
        }

        // Recheck throttle: hold relaunch/reposition decisions until the 250 ms poll is due. The
        // owned leg keeps advancing meanwhile (the world's `advance`). upstream:
        // `if (!i_recheckDistance.Passed()) return;` then `i_recheckDistance.Reset(250)`.
        if self.recheck.is_some_and(|due| ctx.now < due) {
            return MotionAction::Idle;
        }
        self.recheck = Some(ctx.now + Self::RECHECK_INTERVAL);

        // `RequiresNewPosition`: the in-flight leg's final destination (or the owner's current
        // position when no leg is in flight) has drifted farther than the dynamic target distance
        // from the victim. i_offset == 0 and m_moveFurther == false → a bare `sqDist > dist²` test
        // with no hysteresis band (the implicit band is the gap between the 0.5× contact and this
        // 1.0× relaunch threshold). upstream: `RequiresNewPosition` (chase override).
        let dest = ctx.spline_final.unwrap_or(ctx.owner.point);
        let target_moved =
            distance_sq_3d(target.at.point, dest) > chase.recheck_dist * chase.recheck_dist;

        if target_moved {
            // Relaunch the chase leg to the fresh contact point — unless the owner is already there
            // (the no-op guard). A relaunch disarms the closeness debounce (re-armed on the next
            // melee contact). upstream: the `targetMoved` dispatch (`m_closenessAndFanningTimer = 0`).
            if distance_sq_3d(ctx.owner.point, chase.contact) > Self::RELAUNCH_EPSILON_SQ {
                self.closeness = None;
                self.approached = true;
                return MotionAction::LaunchTo {
                    dest: chase.contact,
                    speed: chase.run_speed,
                    walk: chase.walk,
                    // `init.SetFacing(i_target.getTarget())`: the leg ends facing the victim, which
                    // every observing client turns to on arrival wherever it has moved meanwhile.
                    // upstream: `ChaseMovementGenerator::DispatchSplineToPosition` (`target = true`).
                    facing: Facing::Target(self.target),
                    // The ONE leg upstream cuts: the chase relaunch runs at the melee contact
                    // point and the caster's offset stops it short along the way.
                    cut: chase.cut,
                    reach_check: Some(self.target),
                };
            }
            // Nothing to dispatch: the owner's own position decides. upstream: the
            // `IsReachablePositionToTarget(owner, owner.GetPosition…)` fall-through.
            if !chase.owner_reaches {
                self.reachable = false;
            }
            return MotionAction::Idle;
        }
        // upstream: `else if (!targetMoved) m_reachable = true;`
        self.reachable = true;

        // Target did not move past the band. Once in melee (the `i_targetReached` approximation) and
        // the closeness debounce has expired, step back out of a player victim's model (backpedal)
        // or fan out from a stacked sibling. The world pre-gates both on the per-creature enable
        // flags and the player-victim restriction (`too_close`/`fanout` are cleared otherwise).
        // upstream: `HandleTargetedMovement`'s `i_targetReached` branch → `Backpedal`/`FanOut`.
        if chase.in_melee {
            match self.closeness {
                None => {
                    // First melee contact after an approach of its own: arm the debounce, reposition
                    // no earlier than 2 s from now. A chaser that never moved stays put (see
                    // `approached`).
                    if self.approached {
                        self.closeness = Some(ctx.now + Self::CLOSENESS_TIMER);
                    }
                }
                Some(expiry) if ctx.now < expiry => {}
                Some(_) => {
                    // Debounce expired. `Backpedal`'s entry re-arms the timer regardless of whether
                    // it dispatches, so re-arm here in every branch. upstream: `Backpedal` setting
                    // `m_closenessAndFanningTimer = CHASE_CLOSENESS_TIMER` before its too-close test.
                    let repose = if chase.too_close {
                        Some(chase.backpedal)
                    } else {
                        chase.fanout
                    };
                    self.closeness = Some(ctx.now + Self::CLOSENESS_TIMER);
                    if let Some(dest) = repose {
                        return MotionAction::LaunchTo {
                            dest,
                            speed: Self::WALK_SPEED,
                            walk: true,
                            facing: Facing::Angle(chase.face),
                            // `Backpedal`/`FanOut` both dispatch with `cutPath = false`.
                            cut: None,
                            reach_check: None,
                        };
                    }
                }
            }
        }
        MotionAction::Idle
    }

    /// The generator is finishing (the victim vanished). A distancing leg still in flight ends with
    /// it. upstream: `ChaseMovementGenerator::Finalize`'s `CHASE_MODE_DISTANCING` cleanup.
    fn finish(&mut self) -> MotionAction {
        self.end_distancing();
        MotionAction::Done
    }

    /// Abandon any distancing — one in flight OR one requested but not yet launched — and latch the
    /// AI hook for it. The pending case matters because the AI raises `DistancingStarted` (and with
    /// it the combat-script suspension) the moment the request is accepted, one locomotion tick
    /// before the leg exists; a freeze landing in that window would otherwise strand the caster.
    fn end_distancing(&mut self) {
        if self.distancing || self.pending_distance.is_some() {
            self.distancing_ended = true;
        }
        self.distancing = false;
        self.pending_distance = None;
    }
}

/// Continuous run-away fleeing: while feared / assist-fleeing, commit a fresh run-away leg every
/// 0.5–1.5 s (each to a destination the world samples away from the fear source), then finish the
/// instant the fear window closes so the stack resumes the suspended mode beneath. This is the
/// faithful *continuous-repick* fear motion — NOT a single 20 yd hop then a 7 s freeze (parity
/// report 07 D1). The leg gait is run (`i_walk = false`). upstream: `FleeingMovementGenerator`
/// (+ `PanicMovementGenerator` for the timed assist flee) over
/// `AbstractRandomMovementGenerator::Update`'s `urand(500, 1500)` re-pick loop.
#[derive(Debug)]
pub struct FleeGenerator {
    /// The unit whose fear drove this flee (the fear caster / fled-from victim), captured at flee
    /// start like `FleeingMovementGenerator`'s `i_x/i_y/i_z` source. Surfaced as the generator's
    /// [`MovementGenerator::target`] so the world resolves its live position as the run-away anchor;
    /// `None` for an anchorless fear (the world then flees from the nearest threat). upstream: the
    /// `Unit const& source` the `FleeingMovementGenerator` ctor records into `i_x/i_y/i_z`.
    source: Option<ObjectGuid>,
    /// The FIXED point the flee mills around: where the fear source stood when the flee began
    /// (the unit itself for a source-less flee), captured once and never re-read from the source's
    /// live position. upstream: the ctor's `source.GetPosition(i_x, i_y, i_z)`.
    anchor: Vec3,
    /// Whether the first leg has been committed (the first decide launches immediately).
    launched: bool,
    /// When the next repick may commit a fresh leg — armed (to a random 0.5–1.5 s) only once the
    /// current leg has *finished*, so successive flee legs never overlap. upstream: `i_nextMoveTimer`,
    /// which `AbstractRandomMovementGenerator::Update` advances only while `movespline->Finalized()`.
    next_repick: Option<Instant>,
}

impl FleeGenerator {
    /// The re-pick interval bounds. upstream: the `FleeingMovementGenerator` ctor's
    /// `AbstractRandomMovementGenerator(.., 500, 1500)` `urand(i_nextMoveDelayMin, i_nextMoveDelayMax)`.
    const REPICK_MS_MIN: u64 = 500;
    const REPICK_MS_MAX: u64 = 1500;

    /// A flee from `source` (the fear caster / fled-from victim; `None` = the unit itself), milling
    /// around `anchor` — where that source stood when the flee began.
    #[must_use]
    pub fn new(source: Option<ObjectGuid>, anchor: Vec3) -> Self {
        Self {
            source,
            anchor,
            launched: false,
            next_repick: None,
        }
    }

    /// The post-leg pause before the next repick. upstream: `i_nextMoveTimer.Reset(urand(500, 1500))`.
    fn repick_delay() -> Duration {
        Duration::from_millis(rand::rng().random_range(Self::REPICK_MS_MIN..=Self::REPICK_MS_MAX))
    }
}

impl MovementGenerator for FleeGenerator {
    fn kind(&self) -> GeneratorKind {
        GeneratorKind::Fleeing
    }
    fn target(&self) -> Option<ObjectGuid> {
        self.source
    }
    fn flee_anchor(&self) -> Option<Vec3> {
        Some(self.anchor)
    }
    fn decide(&mut self, ctx: &MotionCtx) -> MotionAction {
        // No flee geometry, or the fear/flee window closed → finish so the stack resumes the
        // suspended mode. upstream: `FleeingMovementGenerator`/`PanicMovementGenerator::Update`
        // returning false (the fear aura ended / `m_fleeingTimer` passed).
        let Some(flee) = ctx.flee else {
            return MotionAction::Done;
        };
        if flee.done {
            return MotionAction::Done;
        }
        // A leg is in flight: keep running it. The repick timer only counts down once the leg
        // FINISHES — upstream advances `i_nextMoveTimer` solely while `movespline->Finalized()`.
        if ctx.has_spline {
            self.next_repick = None;
            return MotionAction::Idle;
        }
        // The first leg launches immediately; afterwards a finished leg starts the post-leg pause,
        // and only the elapsed pause commits the next repick. upstream: the `Finalized()` →
        // `i_nextMoveTimer.Passed()` → `_setLocation` cadence.
        if self.launched {
            match self.next_repick {
                None => {
                    self.next_repick = Some(ctx.now + Self::repick_delay());
                    return MotionAction::Idle;
                }
                Some(due) if ctx.now < due => return MotionAction::Idle,
                Some(_) => self.next_repick = None,
            }
        } else {
            self.launched = true;
        }
        MotionAction::LaunchTo {
            dest: flee.dest,
            speed: flee.run_speed.max(0.1),
            walk: false,
            facing: Facing::Tangent,
            cut: None,
            reach_check: None,
        }
    }
}

/// A fixed path FLOWN rather than walked — the `MovementType` 3 (`PATH_MOTION_TYPE`) mover: sharks,
/// drakes, the Brood of Nozdormu, the soarers.
///
/// It has two arms, and which one is in play is decided entirely by whether any node carries a wait:
///
/// * **Cyclic** (no waits anywhere). The whole path is ONE flying, cyclic `MoveSpline` launched
///   once: the client is handed the entire ring in a single `SMSG_MONSTER_MOVE` (Catmull-Rom,
///   `Cyclic | Enter_Cycle`) and flies it unaided from then on. This is deliberately NOT a
///   [`WaypointGenerator`] with a cyclic wrap — a per-node leg chain would turn a shark's smooth
///   circuit into a stuttering polyline and re-broadcast dozens of packets per lap for a mover the
///   client can animate for free.
/// * **Delay-split** (any node has a wait). A path that has to stop somewhere cannot be one
///   uninterrupted spline, so upstream clears `m_cyclic` in the constructor and flies the path in
///   pieces instead, honouring each wait and restarting at the end. The port walks it one node per
///   leg (the same granularity choice [`WaypointGenerator`] makes), still flying, still off the
///   navmesh.
///
/// On the cyclic arm the generator asks the world to re-launch the whole ring whenever no spline is
/// in flight — the first tick, and after any interruption (combat pushing a chase over it, a script
/// pause) dropped the leg. A cyclic spline never finalises on its own, so "no spline" really does
/// mean "it was taken away", exactly the `movespline->Finalized()` "stopped movement evidence"
/// re-`Initialize` in `AbstractPathMovementGenerator::Update`.
///
/// upstream: `classic/src/game/MotionGenerators/PathMovementGenerator.{h,cpp}`
/// [`FixedPathMovementGenerator`] (the `FixedPathMovementGenerator(Creature&)` constructor —
/// `cyclic = true`, `m_flying = true`, `m_speed = 0`) + `AbstractPathMovementGenerator`.
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "upstream's own generator state: `m_cyclic`, `m_flying`, the walk gait and the \
              first-launch latch are independent switches, not one mode"
)]
pub struct FixedPathGenerator {
    /// The path's nodes, in order. The unit's live position is prepended by the world at launch
    /// (upstream's `m_spline[0]` placeholder that `MoveSplineInit::Launch` overwrites with
    /// `real_position`), so this holds only the authored waypoints. upstream: `m_path` / `m_spline`.
    nodes: Vec<WaypointNode>,
    /// Whether the path is flown as ONE closed loop. Set by the `PATH_MOTION_TYPE` factory and
    /// CLEARED by any node carrying a delay: a path that has to stop somewhere cannot be a single
    /// uninterrupted spline, so upstream falls back to flying it in pieces and restarting at the
    /// end. upstream: `AbstractPathMovementGenerator`'s `WaypointPath` constructor —
    /// `for (auto& data : m_path) if (data.second.delay) { m_cyclic = false; break; }`.
    cyclic: bool,
    /// Flight speed in yards/second. upstream: the unit's own speed (`m_speed == 0` → `Launch`
    /// resolves `unit.GetSpeed(...)`).
    speed: f32,
    /// Walk (vs run) gait. upstream: `init.SetWalk(!unit.hasUnitState(UNIT_STAT_RUNNING))`.
    walk: bool,
    /// Flown (vs walked) — every `PATH_MOTION_TYPE` default mover flies; a scripted `MovePath`
    /// flies only when the script asks. upstream: `m_flying`.
    flying: bool,
    /// The path handed to the world for the next launch: the whole ring on the cyclic arm, the one
    /// node the current leg targets on the delay-split arm. Owned here because
    /// [`MotionAction`] is `Copy` and cannot carry it.
    launch: Vec<Vec3>,
    /// Delay-split arm: the node the current/next leg targets. upstream: `m_pathIndex`.
    index: usize,
    /// Delay-split arm: pausing at a node until this instant. upstream: `m_timer`.
    wait_until: Option<Instant>,
    /// Delay-split arm: the just-reached node, surfaced once for the world's arrival hooks.
    /// upstream: `AbstractPathMovementGenerator::MovementInform`.
    arrived: Option<usize>,
    /// Delay-split arm: whether the first leg has been launched.
    started: bool,
    /// What running off the last node does: restart at node 0 (the default movement), or finish
    /// the generator so the mode beneath resumes (a scripted one-shot path).
    end: PathEnd,
}

/// What a [`FixedPathGenerator`] does at the end of its path.
///
/// upstream: `AbstractPathMovementGenerator::Update` returns false at `m_pathIndex >=
/// m_path.size()`, popping the generator; only the `PATH_MOTION_TYPE` DEFAULT movement is then
/// rebuilt from the top by `MotionMaster::Initialize`, while a `MovePath` pushed over another mode
/// simply ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathEnd {
    /// Start again from node 0.
    Restart,
    /// Finish, so the mode beneath resumes.
    Finish,
}

impl FixedPathGenerator {
    /// A flyer over `nodes` (≥ 2) at `speed` yd/s. Any node carrying a wait puts the generator on
    /// the delay-split arm; otherwise the whole path is flown as one cyclic spline.
    #[must_use]
    pub fn new(nodes: Vec<WaypointNode>, speed: f32, walk: bool) -> Self {
        let cyclic = nodes.iter().all(|node| node.wait == Duration::ZERO);
        let launch = if cyclic {
            nodes.iter().map(|node| node.pos).collect()
        } else {
            Vec::new()
        };
        Self {
            nodes,
            cyclic,
            speed: speed.max(UNIT_SPEED),
            walk,
            flying: true,
            launch,
            index: 0,
            wait_until: None,
            arrived: None,
            started: false,
            end: PathEnd::Restart,
        }
    }

    /// A scripted walk (or, `flying`, flight) over `nodes` (≥ 2) at `speed` yd/s (`UNIT_SPEED` = the
    /// unit's own). Not `cyclic`, it goes node by node and finishes at the last node so the mode
    /// beneath resumes; `cyclic`, it loops like a default path mover (one ring while no node waits,
    /// node by node otherwise). upstream: `MotionMaster::MovePath(pathId, origin, forcedMovement,
    /// flying, speed, cyclic, guid)` (`SCRIPT_COMMAND_MOVEMENT` `PATH_MOTION_TYPE`) →
    /// `FixedPathMovementGenerator`.
    #[must_use]
    pub fn scripted(
        nodes: Vec<WaypointNode>,
        speed: f32,
        walk: bool,
        flying: bool,
        cyclic: bool,
    ) -> Self {
        if cyclic {
            return Self {
                flying,
                ..Self::new(nodes, speed, walk)
            };
        }
        Self {
            nodes,
            cyclic: false,
            speed: speed.max(UNIT_SPEED),
            walk,
            flying,
            launch: Vec::new(),
            index: 0,
            wait_until: None,
            arrived: None,
            started: false,
            end: PathEnd::Finish,
        }
    }

    /// Build the delay-split arm's leg to the node at `self.index`.
    ///
    /// The stored facing is applied only at a node the flyer actually STOPS at — a node with a
    /// delay, or the path's last node. That is exactly where upstream's chunked spline ends, and
    /// `m_orientation` is read from the node that ended the chunk (`if (node.delay ||
    /// std::next(itr, 1) == m_path.end())`), never from a pass-through one.
    ///
    /// The angle is wrapped to `[0, 2π)` as `MoveSplineInit::SetFacing` does.
    ///
    /// upstream: `AbstractPathMovementGenerator::Initialize`'s non-cyclic branch +
    /// `FixedPathMovementGenerator::Move` (`if (m_orientation) init.SetFacing(*m_orientation)`).
    fn launch_leg(&mut self) -> MotionAction {
        let Some(node) = self.nodes.get(self.index) else {
            return MotionAction::Done;
        };
        let chunk_end = node.wait > Duration::ZERO || self.index + 1 == self.nodes.len();
        let facing = match node.orientation {
            Some(angle) if chunk_end => Facing::Angle(angle.rem_euclid(std::f32::consts::TAU)),
            _ => Facing::Tangent,
        };
        self.launch = vec![node.pos];
        MotionAction::LaunchFixedPath {
            flying: self.flying,
            speed: self.speed,
            walk: self.walk,
            cyclic: false,
            facing,
        }
    }
}

impl MovementGenerator for FixedPathGenerator {
    fn kind(&self) -> GeneratorKind {
        GeneratorKind::FixedPath
    }

    fn fixed_path(&self) -> Option<&[Vec3]> {
        Some(&self.launch)
    }

    fn take_arrival(&mut self) -> Option<u32> {
        self.arrived
            .take()
            .map(|i| u32::try_from(i).unwrap_or(u32::MAX))
    }

    fn decide(&mut self, ctx: &MotionCtx) -> MotionAction {
        // A path needs at least two nodes: on the cyclic arm, with the launch position prepended,
        // that is the three controls the cyclic Catmull-Rom padding needs to close the loop at the
        // FIRST node rather than back at the spawn spot.
        if self.nodes.len() < 2 {
            return MotionAction::Done;
        }
        if self.cyclic {
            // A cyclic spline never finalises on its own, so "no spline" means it was taken away
            // (combat pushed a chase over this generator, a script paused it) — re-issue the ring.
            // upstream: `AbstractPathMovementGenerator::Update`'s "stopped movement evidence"
            // re-`Initialize`.
            if ctx.has_spline {
                return MotionAction::Idle;
            }
            return MotionAction::LaunchFixedPath {
                flying: self.flying,
                speed: self.speed,
                walk: self.walk,
                cyclic: true,
                facing: Facing::Tangent,
            };
        }
        // --- the delay-split arm ---
        // Pausing at a node. upstream: `m_timer` not passed → `Update` returns true without moving.
        if let Some(until) = self.wait_until {
            if ctx.now < until {
                return MotionAction::Idle;
            }
            self.wait_until = None;
            return self.launch_leg();
        }
        if ctx.has_spline {
            return MotionAction::Idle;
        }
        if !self.started {
            self.started = true;
            return self.launch_leg();
        }
        // Arrival: surface the node for the world's inform/script hooks, then either hold its wait
        // or fly on. Running off the end restarts the path at node 0 — upstream's generator returns
        // false there, `MovementExpired` empties the stack, and `MotionMaster::Initialize` builds a
        // fresh `FixedPathMovementGenerator` from the top.
        // upstream: `AbstractPathMovementGenerator::Update` (`MovementInform` + `m_timer` +
        // the `m_pathIndex >= m_path.size()` return-false) + `MotionMaster::UpdateMotion`.
        let wait = self
            .nodes
            .get(self.index)
            .map_or(Duration::ZERO, |n| n.wait);
        self.arrived = Some(self.index);
        if self.end == PathEnd::Finish && self.index + 1 == self.nodes.len() {
            return MotionAction::Done;
        }
        self.index = (self.index + 1) % self.nodes.len();
        if wait > Duration::ZERO {
            self.wait_until = Some(ctx.now + wait);
            return MotionAction::Idle;
        }
        self.launch_leg()
    }
}

/// A corpse dropping out of the air onto the ground beneath it. The world builds and installs the
/// falling spline when it pushes this (the drop height and the ground it lands on are map queries
/// the pure generator cannot make), so the generator only holds the unit until the drop finishes.
///
/// upstream: `classic/src/game/MotionGenerators/WrapperMovementGenerator.h`
/// [`FallMovementGenerator`] over `EffectMovementGenerator` (a wrapper around an already-launched
/// `MoveSplineInit`, whose `Update` is `!owner.movespline->Finalized()`), pushed by
/// `MotionMaster::MoveFall`.
#[derive(Debug, Default)]
pub struct FallGenerator;

impl MovementGenerator for FallGenerator {
    fn kind(&self) -> GeneratorKind {
        GeneratorKind::Fall
    }

    fn decide(&mut self, ctx: &MotionCtx) -> MotionAction {
        if ctx.has_spline {
            MotionAction::Idle
        } else {
            MotionAction::Done
        }
    }
}

/// One node on a [`WaypointGenerator`] path: where to stand and how long to pause on arrival.
/// upstream: `WaypointNode` (`creature_movement.position*` + the `WaitTime` `delay`).
#[derive(Clone, Copy, Debug)]
pub struct WaypointNode {
    /// The node's world position. upstream: `WaypointNode::{x,y,z}`.
    pub pos: Vec3,
    /// How long to pause AT this node on arrival before launching the next leg. upstream:
    /// `WaypointNode::delay` driving `Stop(node.delay)` in `OnArrived`.
    pub wait: Duration,
    /// The facing to hold on arrival, `None` for "keep the travel heading". Applied only when
    /// [`wait`](Self::wait) is non-zero — see [`WaypointGenerator::launch`].
    /// upstream: `WaypointNode::orientation`.
    pub orientation: Option<f32>,
}

/// How the cursor leaves the last node of the path.
///
/// upstream: the three `SwitchToNextNode` overrides — `WaypointMovementGenerator`'s wrap to
/// `begin()`, `LinearWPMovementGenerator`'s there-and-back bounce, and a one-shot path expiring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaypointWrap {
    /// Wrap `end()` → `begin()` and keep walking forever — `MovementType` 2 (`WAYPOINT_MOTION_TYPE`).
    /// upstream: `WaypointMovementGenerator::SwitchToNextNode`.
    Cyclic,
    /// Bounce at each end and walk the path back the other way — `MovementType` 4
    /// (`LINEAR_WP_MOTION_TYPE`). upstream: `LinearWPMovementGenerator::SwitchToNextNode`.
    Linear,
    /// Finish at the last node (an escort / scripted one-shot path). upstream: the generator's
    /// `Update` returning false at the end.
    OneShot,
}

/// Autonomous waypoint locomotion: walk a fixed path node→node, pausing each node for its per-node
/// wait, then wrapping cyclically (a `creature_movement` patrol), bouncing there-and-back (a linear
/// path) or finishing at the end per its [`WaypointWrap`]. The generator OWNS its node list, cursor
/// and wait timer and stays pure: the world performs
/// the navmesh leg build/broadcast each `LaunchTo` implies and fires the arrival `MovementInform`/
/// script hooks the generator surfaces through [`WaypointGenerator::take_arrival`]. A combat aggro
/// pushes a [`ChaseGenerator`] OVER this one (suspending it); the post-combat pop resumes it from its
/// current node via [`MovementGenerator::interrupted`]. upstream: `WaypointMovementGenerator<Creature>`
/// (`SendNextWayPointPath`/`OnArrived`/`Stop`, the cyclic `SwitchToNextNode`, `Interrupt`/`Reset`).
// The five flags are independent locomotion facts (config gait/cyclicity + the start/relaunch/done
// cursor state), not a state machine that would read better as one enum — the C++ generator likewise
// tracks them as separate fields/unit-states.
#[expect(clippy::struct_excessive_bools)]
#[derive(Debug)]
pub struct WaypointGenerator {
    /// The path nodes, in order. upstream: `i_path`.
    nodes: Vec<WaypointNode>,
    /// How the cursor leaves the last node. upstream: the `SwitchToNextNode` override in play.
    wrap: WaypointWrap,
    /// [`WaypointWrap::Linear`] only: the cursor is walking the path backwards (the return half of
    /// the there-and-back). upstream: `LinearWPMovementGenerator::m_driveWayBack`.
    drive_way_back: bool,
    /// Leg build speed (yd/s) — the resolved out-of-combat gait. upstream: `creature.GetSpeed`.
    speed: f32,
    /// Walk (vs run) gait for the wire flag. upstream: `SetWalk(!hasUnitState(UNIT_STAT_RUNNING))`.
    walk: bool,
    /// The node the current/next leg targets (and where the cursor sits after arrival). upstream:
    /// `i_currentNode` / `m_currentWaypointNode`.
    index: usize,
    /// The first leg has been launched. upstream: the initial `SendNextWayPointPath` in `Initialize`.
    started: bool,
    /// A pop/pause dropped the in-flight leg: re-walk the current node WITHOUT firing an arrival.
    /// upstream: `Reset` re-issuing `SendNextWayPointPath` from the saved `m_resetPoint`.
    relaunch: bool,
    /// Pausing at a node until this instant. upstream: `i_nextMoveTime` while `Stopped()`.
    wait_until: Option<Instant>,
    /// The just-reached node index, surfaced once to the world for its arrival hooks. upstream: the
    /// `OnArrived` `InformAI`/`ScriptsStart` dispatch.
    arrived: Option<usize>,
    /// A one-shot path has finished. upstream: the linear generator's `Update` returning false.
    done: bool,
    /// Where the walker last stood still on its path — where it started the path, or the node it
    /// last reached — with its facing then. upstream: `m_resetPoint`, saved after the first
    /// `SendNextWayPointPath` (:133) and on every `OnArrived` (:207).
    reset_point: Option<Transform>,
    /// A leg is in flight (launched, not yet arrived). upstream: `UNIT_STAT_ROAMING_MOVE`.
    moving: bool,
    /// The walker was interrupted mid-leg, so its reset point is where it stood at that moment —
    /// the spot its fight started from, which the world holds. upstream: `Interrupt`'s
    /// `if (creature.hasUnitState(UNIT_STAT_ROAMING_MOVE)) m_resetPoint = creature.GetPosition()`.
    reset_mid_leg: bool,
}

impl WaypointGenerator {
    /// A waypoint walker over `nodes`, starting toward `start_index`, at the resolved `speed`/`walk`
    /// gait, leaving the last node per `wrap`.
    #[must_use]
    pub fn new(
        nodes: Vec<WaypointNode>,
        start_index: usize,
        wrap: WaypointWrap,
        speed: f32,
        walk: bool,
    ) -> Self {
        Self {
            nodes,
            wrap,
            drive_way_back: false,
            speed: speed.max(UNIT_SPEED),
            walk,
            index: start_index,
            started: false,
            relaunch: false,
            wait_until: None,
            arrived: None,
            done: false,
            reset_point: None,
            moving: false,
            reset_mid_leg: false,
        }
    }

    /// The node to walk after arriving at `index`, advancing the direction state a `Linear` path
    /// keeps. `None` finishes the path.
    ///
    /// `Cyclic` is `++nodeItr; if (nodeItr == end) nodeItr = begin`. `Linear` bounces WITHOUT
    /// repeating the endpoint — at the last node it steps *back* to `len - 2` and flips into the
    /// return half, and at node 0 it flips back and steps forward to 1 — so a there-and-back lap
    /// visits the two endpoints once each per traversal, not twice. A single-node path has nowhere
    /// to bounce to, so every wrap mode holds it at 0 (upstream's `--nodeItr` off `begin()` is
    /// undefined there; the port keeps the cursor put and lets the node's forced delay re-fire it).
    ///
    /// upstream: `WaypointMovementGenerator::SwitchToNextNode` (:163-171) and
    /// `LinearWPMovementGenerator::SwitchToNextNode` (:617-647).
    fn next_node(&mut self) -> Option<usize> {
        let len = self.nodes.len();
        if len == 0 {
            return None;
        }
        if len == 1 {
            return match self.wrap {
                WaypointWrap::OneShot => None,
                WaypointWrap::Cyclic | WaypointWrap::Linear => Some(0),
            };
        }
        match self.wrap {
            WaypointWrap::Cyclic => Some((self.index + 1) % len),
            WaypointWrap::OneShot => (self.index + 1 < len).then(|| self.index + 1),
            WaypointWrap::Linear => {
                if self.drive_way_back {
                    if self.index == 0 {
                        self.drive_way_back = false;
                        Some(1)
                    } else {
                        Some(self.index - 1)
                    }
                } else if self.index + 1 >= len {
                    self.drive_way_back = true;
                    Some(len - 2)
                } else {
                    Some(self.index + 1)
                }
            }
        }
    }

    /// Build the `LaunchTo` for the current `index` node (or finish if the cursor is out of range).
    ///
    /// **The destination node's stored facing is applied ONLY when that node also carries a wait.**
    /// Upstream turns a creature at a node it actually stops at, never at a pass-through one:
    /// `SendNextWayPointPath` merges consecutive zero-delay nodes into a single spline, so the
    /// `nextNode` the facing is read from always carries a delay by construction. The port walks
    /// one leg per node, so it reproduces that decision with the predicate directly — and it is the
    /// single easiest part of this to get wrong, because dropping the `wait` term looks harmless
    /// and would turn 31,449 stored facings into applied ones where upstream applies 1,283.
    ///
    /// `self.index` is the DESTINATION, not the node just left (the cursor advances before
    /// `launch`), so `node.wait` here is upstream's `nextNode->delay`.
    ///
    /// The angle is wrapped to `[0, 2π)` as `MoveSplineInit::SetFacing` does; 10 live
    /// `creature_movement` rows carry an out-of-range orientation.
    ///
    /// upstream: classic/src/game/MotionGenerators/WaypointMovementGenerator.cpp
    /// `SendNextWayPointPath` (:396-399) — `if (nextNode->orientation && nextNode->delay != 0)
    /// init.SetFacing(*nextNode->orientation);` + Movement/MoveSplineInit.cpp:186-190 (the wrap)
    fn launch(&mut self) -> MotionAction {
        if let Some(node) = self.nodes.get(self.index) {
            let facing = match node.orientation {
                Some(angle) if node.wait > Duration::ZERO => {
                    Facing::Angle(angle.rem_euclid(std::f32::consts::TAU))
                }
                _ => Facing::Tangent,
            };
            self.moving = true;
            MotionAction::LaunchTo {
                dest: node.pos,
                speed: self.speed,
                walk: self.walk,
                facing,
                cut: None,
                reach_check: None,
            }
        } else {
            self.done = true;
            MotionAction::Done
        }
    }
}

impl MovementGenerator for WaypointGenerator {
    fn kind(&self) -> GeneratorKind {
        GeneratorKind::Waypoint
    }

    fn node_positions(&self) -> Option<Vec<Vec3>> {
        Some(self.nodes.iter().map(|node| node.pos).collect())
    }

    fn decide(&mut self, ctx: &MotionCtx) -> MotionAction {
        if self.done || self.nodes.is_empty() {
            return MotionAction::Done;
        }
        // Pausing at a node: hold until the per-node wait elapses, then launch the next leg.
        // upstream: `Stopped()` (i_nextMoveTime not passed) → `CanMove` → `SendNextWayPointPath`.
        if let Some(until) = self.wait_until {
            if ctx.now < until {
                return MotionAction::Idle;
            }
            self.wait_until = None;
            self.relaunch = false;
            return self.launch();
        }
        // A leg is in flight — let the world keep advancing it. upstream: movespline not finalized.
        if ctx.has_spline {
            return MotionAction::Idle;
        }
        // Resume after an interrupt (a chase popped / a pause dropped the leg): re-walk the current
        // node, NO arrival. upstream: `Reset` re-issuing `SendNextWayPointPath` (no `OnArrived`).
        if self.relaunch {
            self.relaunch = false;
            return self.launch();
        }
        // The first leg. upstream: the initial `SendNextWayPointPath`, then `m_resetPoint =
        // u.GetPosition()` — the spot the path starts from.
        if !self.started {
            self.started = true;
            self.reset_point = Some(ctx.owner);
            return self.launch();
        }
        // Natural arrival at `index`: surface it for the world's inform/script hooks, then advance
        // the cursor and either pause this node's wait or launch the next leg. upstream: movespline
        // finalized → `OnArrived` (`InformAI` + `ScriptsStart`) → `SwitchToNextNode` → `Stop(delay)`.
        let Some(node) = self.nodes.get(self.index) else {
            self.done = true;
            return MotionAction::Done;
        };
        let wait = node.wait;
        self.arrived = Some(self.index);
        // upstream: `OnArrived` — "save position and orientation in case of GetResetPosition()".
        self.moving = false;
        self.reset_mid_leg = false;
        self.reset_point = Some(ctx.owner);
        match self.next_node() {
            None => {
                self.done = true;
                MotionAction::Done
            }
            Some(next) => {
                self.index = next;
                if wait > Duration::ZERO {
                    self.wait_until = Some(ctx.now + wait);
                    MotionAction::Idle
                } else {
                    self.launch()
                }
            }
        }
    }

    fn take_arrival(&mut self) -> Option<u32> {
        // The array index fits a u32 for any real path; clamp defensively rather than wrap.
        self.arrived
            .take()
            .map(|i| u32::try_from(i).unwrap_or(u32::MAX))
    }

    fn interrupted(&mut self) {
        self.relaunch = true;
        if self.moving {
            self.moving = false;
            self.reset_mid_leg = true;
        }
    }

    /// upstream: `WaypointMovementGenerator<Creature>::GetResetPosition` (:515-523), which returns
    /// `m_resetPoint` unconditionally.
    fn reset_position(&self) -> Option<Transform> {
        if self.reset_mid_leg {
            None
        } else {
            self.reset_point
        }
    }
}

/// Origin-anchored random movement: the faithful port of `WanderMovementGenerator` (calm
/// spawn-point wander) and `ConfusedMovementGenerator` (confused stagger), which in CMaNGOS Classic
/// are the same `AbstractRandomMovementGenerator` differing only by their `_setLocation` radius,
/// re-pick cadence and burst count. Each finished leg either re-launches IMMEDIATELY (still inside
/// the current burst) or, when the burst is spent, serves a randomised pause before rolling a fresh
/// `urand(1, moves_max)` burst — the world resampling `WanderInput::dest` within the radius of the
/// FIXED origin each tick. Calm wander strings 1–3 walk legs then pauses 3–10 s; confused re-picks a
/// single 2.5-yd leg every 0.5–1.5 s anchored at the confuse origin (the M8 no-drift anchor). The
/// generator owns the cadence/burst timers and the launch/idle/finish decision; the world owns the
/// radius-contained sampling and the nav/IO. upstream: `AbstractRandomMovementGenerator::Update`
/// (the `i_nextMoveTimer` / `i_nextMoveCount` burst loop over `_setLocation`).
#[derive(Debug)]
pub struct RandomGenerator {
    /// Confused stagger (vs calm wander) — surfaced so the world's CC handling can tell the two
    /// apart even though both report [`GeneratorKind::Random`]. upstream: `CONFUSED_MOTION_TYPE` vs
    /// `RANDOM_MOTION_TYPE`.
    confused: bool,
    /// The post-burst pause bounds (ms). upstream: the ctor's `(delayMin, delayMax)` — `(3000, 10000)`
    /// calm, `(500, 1500)` confused.
    pause_min_ms: u64,
    pause_max_ms: u64,
    /// The maximum legs strung back-to-back before a pause. upstream: `i_nextMoveCountMax` — `3` for
    /// `WanderMovementGenerator`, `1` (the default) for `ConfusedMovementGenerator`.
    moves_max: u8,
    /// Legs remaining in the current burst; `1` is the last leg, which arms the post-burst pause.
    /// Seeded to `1` so the very first leg launches at once and a pause follows it (matching the
    /// `i_nextMoveCount(1)` / `i_nextMoveTimer(0)` ctor seed). upstream: `i_nextMoveCount`.
    moves_left: u8,
    /// Whether the first leg has been committed (the first decide launches immediately).
    launched: bool,
    /// When the next leg may commit — armed (to a random pause) only once the current leg has
    /// FINISHED and the burst is spent, so the leg's flight time never counts toward the pause.
    /// upstream: `i_nextMoveTimer`, which `AbstractRandomMovementGenerator::Update` advances only
    /// while `movespline->Finalized()`.
    next_move: Option<Instant>,
}

impl RandomGenerator {
    /// Calm spawn-point wander: 1–3 walk legs back-to-back, then a 3–10 s pause. upstream:
    /// `WanderMovementGenerator` (`AbstractRandomMovementGenerator(.., 3000, 10000, 3)`).
    #[must_use]
    pub fn wander() -> Self {
        Self::new(false, 3_000, 10_000, 3)
    }

    /// Confused stagger: a single 2.5-yd leg re-picked every 0.5–1.5 s, anchored at the FIXED
    /// confuse origin. upstream: `ConfusedMovementGenerator`
    /// (`AbstractRandomMovementGenerator(UNIT_STAT_CONFUSED, .., 500, 1500)` — `moves_max` default 1).
    #[must_use]
    pub fn confused() -> Self {
        Self::new(true, 500, 1_500, 1)
    }

    fn new(confused: bool, pause_min_ms: u64, pause_max_ms: u64, moves_max: u8) -> Self {
        Self {
            confused,
            pause_min_ms,
            pause_max_ms,
            moves_max,
            moves_left: 1,
            launched: false,
            next_move: None,
        }
    }

    /// Whether this is the confused stagger (vs calm wander). upstream: the `CONFUSED_MOTION_TYPE`
    /// generator-type discriminant.
    #[must_use]
    pub fn is_confused(&self) -> bool {
        self.confused
    }

    /// The post-burst pause before the next burst. upstream: `i_nextMoveTimer.Reset(urand(min, max))`.
    fn pause(&self) -> Duration {
        Duration::from_millis(rand::rng().random_range(self.pause_min_ms..=self.pause_max_ms))
    }
}

impl MovementGenerator for RandomGenerator {
    fn kind(&self) -> GeneratorKind {
        GeneratorKind::Random
    }
    fn decide(&mut self, ctx: &MotionCtx) -> MotionAction {
        // No wander geometry, or the wander/confuse window closed → finish so the stack resumes the
        // suspended mode. upstream: `AbstractRandomMovementGenerator::Update` returning false.
        let Some(wander) = ctx.wander else {
            return MotionAction::Done;
        };
        if wander.done {
            return MotionAction::Done;
        }
        // A leg is in flight: keep running it. The next-move timer only counts down once the leg
        // FINISHES — upstream advances `i_nextMoveTimer` solely while `movespline->Finalized()`.
        if ctx.has_spline {
            self.next_move = None;
            return MotionAction::Idle;
        }
        // The first leg launches immediately. Afterwards a finished leg either re-launches at once
        // (still mid-burst, `moves_left > 1`) or, on the burst's last leg, serves the post-burst
        // pause and then rolls a fresh `urand(1, moves_max)` burst. upstream: the `Finalized()` →
        // `i_nextMoveTimer.Passed()` → `_setLocation` cadence with the `i_nextMoveCount` decay.
        if self.launched {
            if self.moves_left > 1 {
                // Mid-burst: re-launch immediately (no pause), spending one leg of the burst.
                self.moves_left -= 1;
            } else {
                match self.next_move {
                    None => {
                        self.next_move = Some(ctx.now + self.pause());
                        return MotionAction::Idle;
                    }
                    Some(due) if ctx.now < due => return MotionAction::Idle,
                    Some(_) => {
                        self.next_move = None;
                        self.moves_left = rand::rng().random_range(1..=self.moves_max);
                    }
                }
            }
        } else {
            self.launched = true;
        }
        // No velocity is set: the leg runs at the unit's own walk or run speed, which the world
        // resolves at launch. upstream: `AbstractRandomMovementGenerator::_setLocation` (no
        // `SetVelocity`) → `MoveSplineInit::Launch`'s `unit.GetSpeed(SelectSpeedType(moveFlags))`.
        MotionAction::LaunchTo {
            dest: wander.dest,
            speed: UNIT_SPEED,
            walk: wander.walk,
            facing: Facing::Tangent,
            cut: None,
            reach_check: None,
        }
    }
}

/// The owned spline plus the generator stack. Exactly one generator (`top`) drives the unit; the
/// stack is the memory that resumes the mode beneath when the top finishes. upstream: `MotionMaster`
/// (`std::stack<MovementGenerator*>` + the single `movespline`).
pub struct MotionMaster {
    /// The generator stack; index 0 is always the idle floor. upstream: the stack (idle at bottom).
    stack: Vec<Box<dyn MovementGenerator>>,
    /// The single in-flight cursor every generator drives. upstream: `m_owner->movespline`.
    spline: Option<MoveSpline>,
    /// When the cursor was last advanced (per-tick `update` step). upstream: the `Unit::Update` diff.
    last_advanced: Instant,
    /// How many generators at the bottom of the stack are the unit's DEFAULT movement (the idle
    /// floor plus the primary [`set_primary`](Self::set_primary) installed); everything above them
    /// is a transient [`push`](Self::push)ed over it. upstream: the default generator
    /// `MotionMaster::Clear(true, false)` keeps.
    base: usize,
    /// The unit's `MOVEFLAG_WALK_MODE` as last written — by a spline launch (which sets it from the
    /// leg's gait) or by `Creature::SetWalk` — or `None` when neither has happened since the master
    /// was built, in which case the unit's default gait stands. upstream: the walk bit of
    /// `Unit::m_movementInfo`, written by `MoveSplineInit::Launch` and `Creature::SetWalk`.
    walk_mode: Option<bool>,
    /// The deck the unit stands on, refreshed every tick while it is a transport passenger: a
    /// transport-local leg's locations are carried by it into the world. upstream:
    /// `Unit::GetTransport()`, read by `Unit::UpdateSplinePosition`.
    deck: Option<DeckPose>,
    /// The deck-local location of the last [`MotionMaster::advance`] of a transport-local leg — the
    /// passenger's new transport offset. upstream: `m_movementInfo.UpdateTransportData(pos)`.
    last_local: Option<Location>,
}

impl MotionMaster {
    /// A fresh master with only the idle floor. upstream: `MotionMaster::Initialize` seeding the
    /// default/idle generator.
    #[must_use]
    pub fn new(now: Instant) -> Self {
        Self {
            stack: vec![Box::new(IdleGenerator)],
            spline: None,
            last_advanced: now,
            base: 1,
            walk_mode: None,
            deck: None,
            last_local: None,
        }
    }

    /// Refreshes the deck the unit stands on (`None` once it is no passenger). A transport-local leg
    /// whose deck is gone has no frame left to mean anything in, so it is dropped.
    pub fn set_deck(&mut self, deck: Option<DeckPose>) {
        if deck.is_none()
            && self
                .spline
                .as_ref()
                .is_some_and(MoveSpline::is_on_transport)
        {
            self.spline = None;
        }
        self.deck = deck;
    }

    /// Whether a transport-local leg is in flight.
    #[must_use]
    pub fn has_deck_spline(&self) -> bool {
        self.spline
            .as_ref()
            .is_some_and(|s| s.is_on_transport() && !s.finalized())
    }

    /// The deck-local location the last advance of a transport-local leg reached, if that is what
    /// the last advance was.
    #[must_use]
    pub fn last_local(&self) -> Option<Location> {
        self.last_local
    }

    /// `loc`, produced by `spline`, as a world location: a transport-local leg's is carried by the
    /// live deck. upstream: `Unit::UpdateSplinePosition` (`transport->CalculatePassengerPosition`).
    fn to_world(&self, spline: &MoveSpline, loc: Location) -> Location {
        match self.deck {
            Some(deck) if spline.is_on_transport() => deck.to_world(loc),
            _ => loc,
        }
    }

    /// [`Self::to_world`] for a bare point.
    fn point_to_world(&self, spline: &MoveSpline, point: Vec3) -> Vec3 {
        self.to_world(
            spline,
            Location {
                point,
                orientation: 0.0,
            },
        )
        .point
    }

    /// The `MOVEFLAG_WALK_MODE` last written (see the field), `None` if none since construction.
    #[must_use]
    pub fn walk_mode(&self) -> Option<bool> {
        self.walk_mode
    }

    /// Records a `Creature::SetWalk` flip of the walk flag.
    pub fn set_walk_mode(&mut self, walk: bool) {
        self.walk_mode = Some(walk);
    }

    /// Forgets the written walk flag, so the unit's default gait stands again — a fresh life.
    pub fn clear_walk_mode(&mut self) {
        self.walk_mode = None;
    }

    /// Drop every transient generator pushed over the default movement, keeping the idle floor and
    /// the primary mode, and resume that mode. A no-op when nothing is pushed.
    /// upstream: `MotionMaster::Clear()` (`reset = true, all = false`) — `DirectClean(true, false)`
    /// pops down to the default generator and `Reset`s it.
    pub fn clear_transients(&mut self) {
        if self.stack.len() > self.base {
            self.stack.truncate(self.base);
            self.spline = None;
            if let Some(top) = self.stack.last_mut() {
                top.interrupted();
            }
        }
    }

    /// Where the DEFAULT movement (the generator `clear_transients` leaves on top) would send an
    /// evading owner home to, if it keeps a reset point of its own.
    /// upstream: `HomeMovementGenerator<Creature>::_setTargetLocation`'s
    /// `GetMotionMaster()->top()->GetResetPosition(...)`, read after `MoveTargetedHome`'s `Clear(false)`.
    #[must_use]
    pub fn default_reset_position(&self) -> Option<Transform> {
        self.stack
            .get(self.base.saturating_sub(1))
            .and_then(|generator| generator.reset_position())
    }

    /// Whether a generator of `kind` is anywhere on the stack — the `UNIT_STAT_*` a generator
    /// raises in `Initialize` and drops only in `Finalize` (`UNIT_STAT_STAY`), which a mode pushed
    /// over it does not take away.
    #[must_use]
    pub fn holds(&self, kind: GeneratorKind) -> bool {
        self.stack.iter().any(|generator| generator.kind() == kind)
    }

    /// The kind on top.
    #[must_use]
    pub fn top_kind(&self) -> GeneratorKind {
        self.stack.last().map_or(GeneratorKind::Idle, |g| g.kind())
    }

    /// The fixed point `top()` flees around, when it is a [`FleeGenerator`].
    #[must_use]
    pub fn flee_anchor(&self) -> Option<Vec3> {
        self.stack.last().and_then(|g| g.flee_anchor())
    }

    /// The target `top()` tracks, if any (so the world resolves its snapshot).
    #[must_use]
    pub fn target(&self) -> Option<ObjectGuid> {
        self.stack.last().and_then(|g| g.target())
    }

    /// Whether `top()` wants to resolve geometry + decide this tick (its recheck/poll timer is due),
    /// as opposed to just advancing the in-flight leg. The world uses this to skip the expensive
    /// per-tick path/contact resolve on non-due ticks so locomotion can advance at the high loop
    /// rate without re-pathing at that rate. An empty stack (idle floor) reports due (cheap no-op).
    #[must_use]
    pub fn poll_due(&self, now: Instant) -> bool {
        self.stack.last().is_none_or(|g| g.poll_due(now))
    }

    /// Replace the whole non-idle stack with `gen` (clear back to the idle floor, then push). This is
    /// the bot-seam primary-mode set: `follow`/`move_to` choose the single active mode, so they do
    /// not stack on each other (which is exactly the case-C double-mover the port suffered). Pushing
    /// a transient mode (chase on aggro) over the primary lands in a later stage. upstream:
    /// `MotionMaster::Clear(false,true)` + `Mutate` for the primary generator.
    pub fn set_primary(&mut self, generator: Box<dyn MovementGenerator>) {
        self.stack.truncate(1);
        self.stack.push(generator);
        self.base = 2;
    }

    /// Push a transient mode (chase on aggro, fleeing on fear) ON TOP of the current generator
    /// without disturbing it: the generator beneath is suspended, its in-flight leg dropped, and a
    /// later [`MotionMaster::pop`] resumes it exactly where the stack remembers it. Unlike
    /// [`MotionMaster::set_primary`] this keeps the layer beneath, so combat-end / fear-end is a
    /// clean single pop with no external code re-adding the primary. upstream: `MotionMaster::Mutate`
    /// (`top()->Interrupt(owner); push(m)`).
    pub fn push(&mut self, generator: Box<dyn MovementGenerator>) {
        self.stack.push(generator);
        self.spline = None;
    }

    /// Set the primary mode to follow `target` at `(dist, angle)`, idempotently: if the active
    /// generator is already a follow it absorbs the re-issue in place (preserving its poll cadence);
    /// otherwise a fresh [`FollowGenerator`] replaces the primary. The bot brain re-issues `follow`
    /// every tick, so this is what keeps the follow leg from being relaunched (and the
    /// 400–800 ms poll honoured) on each re-call. upstream: `MotionMaster::MoveFollow`.
    pub fn set_follow(&mut self, target: ObjectGuid, dist: f32, angle: f32) {
        if let Some(top) = self.stack.last_mut()
            && top.retarget_follow(target, dist, angle)
        {
            top.set_formation_slot(false);
            return;
        }
        self.set_primary(Box::new(FollowGenerator::new(target, dist, angle)));
    }

    /// Makes following `target` from a formation slot the default movement, and leaves anything
    /// pushed over it where it is: a fighting follower chases on and takes the slot when the fight
    /// is over. The slot is walked to at the next poll.
    ///
    /// Upstream's call clears the stack instead: `UPSTREAM_BUGS.md` (A formation event takes a
    /// follower out of its fight or its charm).
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `FormationData::SetFollowersMaster` (:795-799)
    /// → classic/src/game/MotionGenerators/MotionMaster.cpp `MotionMaster::MoveInFormation` (:368)
    pub fn set_formation_follow(&mut self, target: ObjectGuid, dist: f32, angle: f32) {
        if self.stack.len() <= self.base {
            self.set_follow(target, dist, angle);
        } else if self.base < 2 {
            let follow = FollowGenerator::new(target, dist, angle);
            self.stack.insert(1, Box::new(follow));
            self.base = 2;
        } else if let Some(default) = self.stack.get_mut(self.base - 1)
            && !default.retarget_follow(target, dist, angle)
        {
            *default = Box::new(FollowGenerator::new(target, dist, angle));
        }
        if let Some(default) = self.stack.get_mut(self.base - 1) {
            default.set_formation_slot(true);
            default.recompute_slot();
        }
    }

    /// Takes the default movement out from under whatever is pushed over it, leaving the idle floor:
    /// what a formation follower has left when it takes the lead of a script's formation.
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `FormationData::TrySetNewMaster` (:968-969,
    /// "will start master movement only if its not dynamic formation")
    pub fn clear_default(&mut self) {
        if self.base > 1 {
            let on_top = self.stack.len() == self.base;
            self.stack.remove(self.base - 1);
            self.base = 1;
            if on_top {
                self.spline = None;
            }
        }
    }

    /// Moves the formation slot a follow of `target` trails at, wherever on the stack it is. A unit
    /// with no such follow is left alone. upstream: `FormationData::FixSlotsPositions` (:1541), which
    /// only writes the slots and raises `GetRecomputePosition`.
    pub fn reposition_follow(&mut self, target: ObjectGuid, dist: f32, angle: f32) {
        let follows_target = |generator: &&mut Box<dyn MovementGenerator>| {
            generator
                .follow_params()
                .is_some_and(|(held, ..)| held == target)
        };
        if let Some(follow) = self.stack.iter_mut().rev().find(follows_target) {
            follow.retarget_follow(target, dist, angle);
            follow.recompute_slot();
        }
    }

    /// Set the primary mode to chase `target`, idempotently — the bot-seam counterpart to
    /// [`set_follow`](Self::set_follow) for a player-bot's melee combat pursuit. A creature installs
    /// its chase with [`push`](Self::push) (a transient over its patrol/idle); a player-bot has no
    /// server-driven combat mover, so its brain re-issues chase every combat tick and this must
    /// absorb the re-issue in place: if the active generator is already a chase it retargets the
    /// victim without relaunching the leg (preserving the 250 ms recheck cadence), otherwise a fresh
    /// [`ChaseGenerator`] replaces the primary. The geometry (melee contact, backpedal, fan-out) is
    /// resolved by the world from the chaser's live melee victim, identically to a creature chase.
    /// upstream: `MotionMaster::MoveChase` mutating an existing `ChaseMovementGenerator`.
    pub fn set_chase(&mut self, target: ObjectGuid) {
        if let Some(top) = self.stack.last_mut()
            && top.retarget_chase(target)
        {
            return;
        }
        self.set_primary(Box::new(ChaseGenerator::new(target)));
    }

    /// Whether something is pushed over the default movement: a fight, a flee, a script's move.
    #[must_use]
    pub fn has_transient(&self) -> bool {
        self.stack.len() > self.base
    }

    /// The active follow's next look at its target waits for `at`. See
    /// [`MovementGenerator::hold_poll_until`].
    pub fn hold_follow_until(&mut self, at: Instant) {
        if let Some(top) = self.stack.last_mut() {
            top.hold_poll_until(at);
        }
    }

    /// The node positions of the waypoint walker in this stack, if there is one.
    #[must_use]
    pub fn waypoint_positions(&self) -> Option<Vec<Vec3>> {
        self.stack
            .iter()
            .rev()
            .find_map(|generator| generator.node_positions())
    }

    /// Switch the active chase generator's victim in place (a taunt / threat change). No-op unless
    /// `top()` is a chase. upstream: `MoveChase` mutating the live `ChaseMovementGenerator`.
    pub fn retarget_chase(&mut self, target: ObjectGuid) {
        if let Some(top) = self.stack.last_mut() {
            top.retarget_chase(target);
        }
    }

    /// Drop back to the idle floor (and any in-flight leg). upstream: `MotionMaster::Clear` →
    /// idle floor.
    pub fn clear(&mut self) {
        self.stack.truncate(1);
        self.spline = None;
        self.base = 1;
    }

    /// Pop the top generator (never below the idle floor); drop the in-flight leg it owned and
    /// resume the mode beneath, telling it its leg was dropped so a waypoint walker re-walks its
    /// current node (a no-op for the other modes, which re-decide from scratch). upstream:
    /// `MovementExpired` → `pop` + resume `top()->Reset`.
    pub fn pop(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
            self.base = self.base.min(self.stack.len());
            self.spline = None;
            if let Some(top) = self.stack.last_mut() {
                top.interrupted();
            }
        }
    }

    /// Suspend the active generator in place for combat / a scripted pause: drop its in-flight leg
    /// and tell it (so a waypoint walker resumes its current node, not a spurious next one) without
    /// changing the stack. upstream: `WaypointMovementGenerator::Interrupt` (`InterruptMoving` +
    /// `clearUnitState(ROAMING_MOVE)`).
    pub fn interrupt(&mut self) {
        self.spline = None;
        if let Some(top) = self.stack.last_mut() {
            top.interrupted();
        }
    }

    /// Drain the just-reached waypoint node id the world must fire arrival hooks for (clearing it so
    /// it fires once); `None` unless `top()` is a [`WaypointGenerator`] that just arrived. upstream:
    /// `WaypointMovementGenerator::OnArrived`'s `InformAI`/`ScriptsStart`.
    pub fn take_waypoint_arrival(&mut self) -> Option<u32> {
        self.stack.last_mut().and_then(|g| g.take_arrival())
    }

    /// Ask `top()` to run a distancing leg to `dest`; `false` when the active mode is not a chase
    /// (upstream's `DistanceYourself` likewise only reaches a `ChaseMovementGenerator`).
    /// upstream: `MotionMaster::DistanceYourself`.
    pub fn distance_yourself(&mut self, dest: Vec3) -> bool {
        self.stack
            .last_mut()
            .is_some_and(|g| g.distance_yourself(dest))
    }

    /// Whether `top()` is running (or about to run) a distancing leg. upstream:
    /// `m_currentMode == CHASE_MODE_DISTANCING`.
    #[must_use]
    pub fn is_distancing(&self) -> bool {
        self.stack.last().is_some_and(|g| g.is_distancing())
    }

    /// Drain the "the distancing leg ended" latch so the world fires `DistancingEnded` once.
    /// upstream: the `owner.AI()->DistancingEnded()` calls inside the chase generator.
    pub fn take_distancing_ended(&mut self) -> bool {
        self.stack
            .last_mut()
            .is_some_and(|g| g.take_distancing_ended())
    }

    /// Drain `top()`'s "the chase arrived" latch: the victim to face, if any.
    pub fn take_arrival_facing(&mut self) -> Option<ObjectGuid> {
        self.stack.last_mut().and_then(|g| g.take_arrival_facing())
    }

    /// Tick `top()` and return its action. upstream: `UpdateMotion` → `top()->Update`.
    pub fn decide(&mut self, ctx: &MotionCtx) -> MotionAction {
        match self.stack.last_mut() {
            Some(top) => top.decide(ctx),
            None => MotionAction::Idle,
        }
    }

    /// Hand `top()` what became of the leg its last `LaunchTo` asked for, with whether a leg is
    /// in flight (an older one a refused dispatch left running).
    pub fn leg_planned(&mut self, outcome: LegOutcome) {
        let in_flight = self.has_spline();
        if let Some(top) = self.stack.last_mut() {
            top.leg_planned(outcome, in_flight);
        }
    }

    /// Whether `top()` can reach what it is after. upstream: `GetMotionMaster()->GetCurrent()->
    /// IsReachable()`.
    #[must_use]
    pub fn is_reachable(&self) -> bool {
        self.stack.last().is_none_or(|top| top.is_reachable())
    }

    /// Install a freshly-built leg as the in-flight cursor (the world built it from a `LaunchTo`).
    pub fn set_spline(&mut self, spline: MoveSpline, now: Instant) {
        // upstream: `MoveSplineInit::Launch` — `if (args.flags.runmode) moveFlags &=
        // ~MOVEFLAG_WALK_MODE; else moveFlags |= MOVEFLAG_WALK_MODE;`
        self.walk_mode = Some(spline.is_walk());
        self.spline = Some(spline);
        self.last_advanced = now;
    }

    /// Drop the in-flight leg (snap / stop).
    pub fn clear_spline(&mut self) {
        self.spline = None;
    }

    /// Whether a leg is in flight.
    #[must_use]
    pub fn has_spline(&self) -> bool {
        self.spline.as_ref().is_some_and(|s| !s.finalized())
    }

    /// How far (yards) the unit has walked of the in-flight leg, if one is in flight.
    #[must_use]
    pub fn spline_travelled_yards(&self) -> Option<f32> {
        self.spline
            .as_ref()
            .filter(|s| !s.finalized())
            .map(MoveSpline::travelled_yards)
    }

    /// The in-flight leg's final destination, if any.
    #[must_use]
    pub fn spline_final(&self) -> Option<Vec3> {
        let spline = self.spline.as_ref()?;
        Some(self.point_to_world(spline, spline.final_destination()))
    }

    /// The REQUESTED destination of the active point move (the raw `move_to` target, not the
    /// nav-snapped spline endpoint), or `None` when the top generator is not a point move. Lets the
    /// `move_to` seam dedup a re-issue against what the in-flight leg was actually asked for.
    #[must_use]
    pub fn point_dest(&self) -> Option<Vec3> {
        self.stack.last().and_then(|g| g.point_dest())
    }

    /// The `(target, dist, angle)` the active generator follows at, when it is a follow.
    #[must_use]
    pub fn follow_params(&self) -> Option<(ObjectGuid, f32, f32)> {
        self.stack.last().and_then(|g| g.follow_params())
    }

    /// The points `top()` wants flown next, when it is a [`FixedPathGenerator`]; `None` otherwise.
    /// The world reads them to service a [`MotionAction::LaunchFixedPath`].
    #[must_use]
    pub fn fixed_path(&self) -> Option<&[Vec3]> {
        self.stack.last().and_then(|g| g.fixed_path())
    }

    /// The in-flight cyclic ring rotated to start at the node the cursor is heading toward, for
    /// re-issuing a part-way-round loop to a newly-sighting observer. `None` unless a cyclic leg is
    /// in flight. upstream: `AbstractPathMovementGenerator::Initialize`'s cyclic rebuild.
    #[must_use]
    pub fn cycle_from_cursor(&self) -> Option<Vec<Vec3>> {
        let spline = self.spline.as_ref()?;
        Some(
            spline
                .cycle_from_cursor()?
                .into_iter()
                .map(|point| self.point_to_world(spline, point))
                .collect(),
        )
    }

    /// The endpoint of the segment the in-flight leg is currently traversing — the aim point a
    /// follower predicts when *this* unit is the (server-driven) leader being followed. `None` when
    /// no leg is in flight. upstream: `i_target->movespline->CurrentDestination()`.
    #[must_use]
    pub fn spline_current_destination(&self) -> Option<Vec3> {
        let spline = self.spline.as_ref().filter(|s| !s.finalized())?;
        Some(self.point_to_world(spline, spline.current_destination()))
    }

    // There is deliberately no `is_active()` — `has_spline() || top_kind() != Idle` — here. It read
    // as the "is it moving?" predicate and was used as one, but a mode being installed is not
    // motion: upstream's `Unit::IsMoving()` is a movement-FLAG test, and `MoveSplineInit::Launch`
    // sets those flags on a leg starting while `Unit::UpdateSplineMovement`'s `DisableSpline()`
    // clears them the instant it finalizes. A chasing creature standing at its contact point is
    // therefore NOT moving, however much combat AI is on its stack — so ask [`Self::has_spline`].
    // Its complement, [`Self::is_idle`], is the pruning question and is a different one.
    // upstream: classic/src/game/Entities/Unit.h `Unit::IsMoving` (:1785)

    /// Whether the master has fallen all the way back to its idle floor with no leg in flight — the
    /// world prunes such an entry so the map does not accumulate inert masters.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        !self.has_spline() && self.top_kind() == GeneratorKind::Idle
    }

    /// The remaining route of the in-flight leg (for resyncing a newly-sighted observer).
    #[must_use]
    pub fn remaining_path(&self) -> Option<Vec<Vec3>> {
        let spline = self.spline.as_ref()?;
        Some(
            spline
                .remaining_path()?
                .into_iter()
                .map(|point| self.point_to_world(spline, point))
                .collect(),
        )
    }

    /// The remaining route of the in-flight leg in the frame it was launched in — deck-local for a
    /// transport-local leg — with whether it is transport-local, for re-sending the leg as the
    /// mover's own `SMSG_MONSTER_MOVE(_TRANSPORT)`.
    #[must_use]
    pub fn remaining_path_in_frame(&self) -> Option<(Vec<Vec3>, bool)> {
        let spline = self.spline.as_ref()?;
        Some((spline.remaining_path()?, spline.is_on_transport()))
    }

    /// The in-flight leg's build speed, if any.
    #[must_use]
    pub fn spline_speed(&self) -> Option<f32> {
        self.spline.as_ref().map(MoveSpline::speed)
    }

    /// Whether the in-flight leg was built in WALK gait, if any. upstream: `splineflags.runmode`.
    #[must_use]
    pub fn spline_is_walk(&self) -> Option<bool> {
        self.spline.as_ref().map(MoveSpline::is_walk)
    }

    /// The mover's CURRENT (last-advanced) spline location while a leg is in flight, else `None`. Used
    /// to place a newly-sighting observer's CREATE at the unit's live spline position — the same point
    /// [`remaining_path`](Self::remaining_path) starts from — instead of its possibly-staler stored
    /// position, so the observer resumes the walk without a catch-up blink. upstream: `WriteCreate`
    /// emitting the spline at `movespline.ComputePosition()`.
    #[must_use]
    pub fn current_location(&self) -> Option<Location> {
        let spline = self.spline.as_ref().filter(|s| !s.finalized())?;
        Some(self.to_world(spline, spline.current_location()))
    }

    /// The unit's exact interpolated transform at `now`: the in-flight cursor projected forward from
    /// its last step to `now`, without mutating it. `None` when no leg is in flight. A re-issued leg
    /// starts here — not from the last discretely-stepped server position, which lags by up to a tick
    /// — so the re-broadcast spline begins where the client currently renders the unit and never
    /// snaps backward. upstream: `MoveSplineInit::Launch` — `real_position = movespline.ComputePosition()`.
    #[must_use]
    pub fn interpolated_transform(&self, now: Instant) -> Option<Transform> {
        let spline = self.spline.as_ref().filter(|s| !s.finalized())?;
        // diff_ms is bounded by the tick period; the cast cannot meaningfully truncate.
        #[expect(clippy::cast_possible_truncation)]
        let diff_ms = now
            .saturating_duration_since(self.last_advanced)
            .as_millis() as u32;
        Some(self.to_world(spline, spline.location_at(diff_ms)))
    }

    /// Advance the in-flight cursor to `now` and return the live transform plus whether it arrived
    /// this step. `None` when no leg is in flight. On arrival the leg is cleared (the next `decide`
    /// sees `has_spline == false`, so a point generator finishes and a follow generator re-aims).
    /// upstream: `Unit::Update` stepping `movespline` + `_Finalize`.
    pub fn advance(&mut self, now: Instant) -> Option<(Transform, bool)> {
        let spline = self.spline.as_mut()?;
        // diff_ms is bounded by the tick period; the cast cannot meaningfully truncate.
        #[expect(clippy::cast_possible_truncation)]
        let diff_ms = now
            .saturating_duration_since(self.last_advanced)
            .as_millis() as u32;
        self.last_advanced = now;
        let arrived = spline.update(diff_ms) == UpdateResult::Arrived;
        let local = spline.current_location();
        let on_transport = spline.is_on_transport();
        let loc = match self.deck {
            Some(deck) if on_transport => deck.to_world(local),
            _ => local,
        };
        self.last_local = on_transport.then_some(local);
        if arrived {
            self.spline = None;
        }
        Some((loc, arrived))
    }
}

/// The heel point: `dist` yards from `(tx,ty)` at `target_o + angle`. upstream:
/// `Object::GetNearPoint2dAt` (`pos + dist·(cos,sin)(o+angle)`).
fn heel_point(tx: f32, ty: f32, target_o: f32, dist: f32, angle: f32) -> (f32, f32) {
    let a = target_o + angle;
    (dist.mul_add(a.cos(), tx), dist.mul_add(a.sin(), ty))
}

/// Horizontal (XY) distance between two points.
fn horizontal_distance(a: Vec3, b: Vec3) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}

/// Squared 3D distance between two points — what the chase generator compares against the squared
/// dynamic target distance. upstream: `WorldObject::GetDistance(x, y, z, DIST_CALC_NONE)`.
fn distance_sq_3d(a: Vec3, b: Vec3) -> f32 {
    let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
    dx.mul_add(dx, dy.mul_add(dy, dz * dz))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::Instant;

    use shared::{HighGuid, ObjectGuid};

    use super::super::move_spline::{Facing, Location, MoveSpline};
    use super::super::spline::{EvaluationMode, Vec3};
    use super::{
        ChaseGenerator, ChaseInput, FleeGenerator, FleeInput, FollowGenerator, GeneratorKind,
        MotionAction, MotionCtx, MotionMaster, MovementGenerator, PointGenerator, RUN_SPEED,
        RandomGenerator, TargetSnapshot, UNIT_SPEED, WALK_SPEED, WanderInput, WaypointGenerator,
        WaypointNode, WaypointWrap,
    };

    fn loc(x: f32, y: f32, o: f32) -> Location {
        Location {
            point: Vec3::new(x, y, 0.0),
            orientation: o,
        }
    }

    fn base_ctx(now: Instant, owner: Location) -> MotionCtx {
        MotionCtx {
            now,
            owner,
            owner_is_player: true,
            owner_speed_rate: 1.0,
            // `DEFAULT_WORLD_OBJECT_SIZE` — a player's bounding radius.
            owner_bounding_radius: 0.389,
            target_bounding_radius: 0.0,
            has_spline: false,
            spline_final: None,
            target: None,
            chase: None,
            flee: None,
            wander: None,
        }
    }

    #[test]
    fn a_fresh_master_idles_on_its_floor() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        assert_eq!(mm.top_kind(), GeneratorKind::Idle);
        assert_eq!(
            mm.decide(&base_ctx(now, loc(0.0, 0.0, 0.0))),
            MotionAction::Idle
        );
        assert!(mm.target().is_none());
    }

    #[test]
    fn a_point_generator_launches_once_then_finishes_on_arrival() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        mm.set_primary(Box::new(PointGenerator::new(
            Vec3::new(10.0, 0.0, 0.0),
            7.0,
            false,
            Facing::Tangent,
        )));
        assert_eq!(mm.top_kind(), GeneratorKind::Point);

        // First decide → launch to the point.
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        assert_eq!(
            mm.decide(&ctx),
            MotionAction::LaunchTo {
                dest: Vec3::new(10.0, 0.0, 0.0),
                speed: 7.0,
                walk: false,
                facing: Facing::Tangent,
                cut: None,
                reach_check: None,
            }
        );

        // While a leg is in flight → idle.
        ctx.has_spline = true;
        assert_eq!(mm.decide(&ctx), MotionAction::Idle);

        // Leg finished (no spline) → arrived → Done.
        ctx.has_spline = false;
        assert_eq!(mm.decide(&ctx), MotionAction::Done);
    }

    #[test]
    fn point_dest_reports_the_request_not_the_snapped_spline_end() {
        // The `move_to` dedup relies on this: a re-issue toward the same REQUESTED point must keep the
        // in-flight leg. The leg's spline ends at the nav-snapped corridor point, which can sit yards
        // off the raw request — so `point_dest` must return the request, never the spline endpoint.
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        let requested = Vec3::new(100.0, 0.0, 0.0);
        mm.set_primary(Box::new(PointGenerator::launched(
            requested,
            7.0,
            false,
            Facing::Tangent,
        )));
        // The actual leg the nav planner produced ends 5yd short of the request (mesh snap).
        let snapped_end = Vec3::new(95.0, 0.0, 0.0);
        mm.set_spline(
            MoveSpline::init(
                &[Vec3::new(0.0, 0.0, 0.0), snapped_end],
                EvaluationMode::Linear,
                7.0,
                Facing::Tangent,
                false,
            ),
            now,
        );

        assert_eq!(mm.point_dest(), Some(requested), "reports the request");
        assert!(
            mm.spline_final()
                .is_some_and(|e| (e.x - snapped_end.x).abs() < 0.01),
            "the spline itself ends at the snapped point"
        );
        // The dedup would fail if it compared the request against the 5yd-off spline end.
        let end = mm.spline_final().expect("in flight");
        assert!((end.x - requested.x).powi(2) + (end.y - requested.y).powi(2) > 4.0);

        // Non-point modes carry no requested point.
        mm.set_primary(Box::new(FollowGenerator::new(
            ObjectGuid::from_high_counter(HighGuid::Player, 7),
            1.0,
            std::f32::consts::FRAC_PI_2,
        )));
        assert!(mm.point_dest().is_none(), "follow has no point dest");
        assert!(
            MotionMaster::new(now).point_dest().is_none(),
            "idle has no point dest"
        );
    }

    #[test]
    fn set_primary_replaces_rather_than_stacks() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        mm.set_primary(Box::new(PointGenerator::new(
            Vec3::new(1.0, 0.0, 0.0),
            7.0,
            false,
            Facing::Tangent,
        )));
        mm.set_primary(Box::new(FollowGenerator::new(
            target,
            1.0,
            std::f32::consts::FRAC_PI_2,
        )));
        // Replaced, not stacked: popping returns to idle, not to the point.
        assert_eq!(mm.top_kind(), GeneratorKind::Follow);
        assert_eq!(mm.target(), Some(target));
        mm.pop();
        assert_eq!(mm.top_kind(), GeneratorKind::Idle);
    }

    #[test]
    fn follow_finishes_when_the_target_is_gone() {
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut follower = FollowGenerator::new(target, 1.0, std::f32::consts::FRAC_PI_2);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: true,
            at: loc(5.0, 0.0, 0.0),
            moving: false,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        assert_eq!(follower.decide(&ctx), MotionAction::Done);
    }

    #[test]
    fn follow_walks_to_a_far_target_and_never_teleports() {
        // A distant target must be WALKED to (LaunchTo), never teleported — `FollowMovementGenerator`
        // always paths + launches a spline; long-distance catch-up is the brain's travel job.
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut follower = FollowGenerator::new(target, 1.0, std::f32::consts::FRAC_PI_2);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(100.0, 0.0, 0.0), // 100 yd away — no longer a teleport trigger
            moving: false,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        assert!(
            matches!(follower.decide(&ctx), MotionAction::LaunchTo { .. }),
            "a far follow target must be walked to, not snapped"
        );
    }

    #[test]
    fn follow_holds_until_the_poll_is_due_then_re_aims_at_a_moved_target() {
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut follower = FollowGenerator::new(target, 1.0, std::f32::consts::FRAC_PI_2);

        // First poll: target at (5,0), stationary, owner ~1yd behind. Records last_target_pos,
        // launches a heel leg (owner is >0.3 from the heel).
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(5.0, 0.0, 0.0),
            moving: false,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        assert!(matches!(
            follower.decide(&ctx),
            MotionAction::LaunchTo { .. }
        ));

        // Immediately after: poll not due → idle even though we could re-aim.
        assert_eq!(follower.decide(&ctx), MotionAction::Idle);

        // The owner has since reached its heel (1 yd behind the target). Past the poll, the target
        // has not moved and the owner is within the band → idle (no churn).
        ctx.owner = loc(5.0, 1.0, 0.0);
        ctx.now = now + Duration::from_millis(500);
        assert_eq!(follower.decide(&ctx), MotionAction::Idle);

        // Past the next poll, the target moved → re-aim.
        ctx.now = now + Duration::from_secs(1);
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(9.0, 0.0, 0.0),
            moving: true,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        assert!(matches!(
            follower.decide(&ctx),
            MotionAction::LaunchTo { .. }
        ));
    }

    #[test]
    fn follow_leads_along_motion_not_facing_so_a_turning_master_never_launches_backward() {
        // The rollback regression: a master moving straight +x while FACING backward (-x, e.g. a
        // mouselook spin) must lead the aim along its MOTION (+x), not its facing. A facing-based
        // lead would put the aim ~7 yd at -x of the master → a heel behind the owner → a backward
        // `LaunchTo` (the visible rollback). Trail directly behind (angle = π).
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut follower = FollowGenerator::new(target, 1.0, std::f32::consts::PI);

        // First poll: master at (5,0) facing +x; records last_target_pos and launches.
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(5.0, 0.0, 0.0),
            moving: false,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        assert!(matches!(
            follower.decide(&ctx),
            MotionAction::LaunchTo { .. }
        ));

        // Next poll: master advanced straight to (8,0) but is now FACING -x (π). Owner is at (7,0),
        // just behind. The lead must follow the +x motion → aim ahead of the master → dest ahead of
        // the owner. The old facing-based lead would aim near (1,0) → dest behind the owner.
        ctx.now = now + Duration::from_secs(1);
        ctx.owner = loc(7.0, 0.0, 0.0);
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(8.0, 0.0, std::f32::consts::PI),
            moving: true,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        match follower.decide(&ctx) {
            MotionAction::LaunchTo { dest, .. } => assert!(
                dest.x > ctx.owner.point.x,
                "follow must lead along motion (ahead of the owner), never launch backward; got dest.x={}",
                dest.x
            ),
            other => panic!("expected a forward LaunchTo, got {other:?}"),
        }
    }

    #[test]
    fn the_owner_drift_band_is_additive_recalculate_range_plus_offset() {
        // The drift trigger uses `RECALCULATE_RANGE + dist` (additive), not `max(RECALCULATE_RANGE,
        // dist)`. With a 3 yd follow offset the band is 2.5 + 3 = 5.5: a stationary target with the
        // owner 4 yd away (inside 5.5, but OUTSIDE the old `max(2.5, 3) = 3`) must NOT re-issue.
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut follower = FollowGenerator::new(target, 3.0, std::f32::consts::FRAC_PI_2);

        // First poll: record the target position and launch the initial heel leg.
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(10.0, 0.0, 0.0),
            moving: false,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        assert!(matches!(
            follower.decide(&ctx),
            MotionAction::LaunchTo { .. }
        ));

        // Past the poll, the target has NOT moved and the owner sits 4 yd from it (gap 4 < band 5.5).
        // Additive band → idle; the old `max(2.5, 3)=3` band would have re-issued here.
        ctx.now = now + Duration::from_secs(1);
        ctx.owner = loc(6.0, 0.0, 0.0); // 4 yd from the target at (10,0)
        assert_eq!(follower.decide(&ctx), MotionAction::Idle);

        // Drift past the additive band (gap 6 > 5.5) → re-issue.
        ctx.now = now + Duration::from_secs(2);
        ctx.owner = loc(4.0, 0.0, 0.0); // 6 yd from the target
        assert!(matches!(
            follower.decide(&ctx),
            MotionAction::LaunchTo { .. }
        ));
    }

    /// `GetDynamicTargetDistance(forRangeCheck=true)` is
    /// `(2.5 - targetBR) + 1.0 × (ownerBR + targetBR)` — the target radius cancels exactly, leaving
    /// `2.5 + ownerBR`. The follow offset is added only when it is STRICTLY greater than
    /// `FOLLOW_DIST_GAP_FOR_DIST_FACTOR` (1.0), so `PET_FOLLOW_DIST`, which is exactly 1.0, does
    /// NOT widen the band; and the whole thing DOUBLES while the target runs a random-wander
    /// generator, so a follower does not relaunch on every jitter of a wandering master.
    /// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
    /// `FollowMovementGenerator::GetDynamicTargetDistance` (:1065-1080) + the constants at :1056-1063
    #[test]
    fn the_follow_recalc_band_is_the_owner_radius_not_the_follow_offset() {
        /// `PET_FOLLOW_DIST` — exactly the gap factor, so strictly-greater excludes it.
        const PET_FOLLOW_DIST: f32 = 1.0;
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);

        // Arrange — a pet at PET_FOLLOW_DIST. Band = 2.5 + 0.389 = 2.889, NOT 2.5 + 1.0 = 3.5.
        let mut follower =
            FollowGenerator::new(target, PET_FOLLOW_DIST, std::f32::consts::FRAC_PI_2);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(10.0, 0.0, 0.0),
            moving: false,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        assert!(matches!(
            follower.decide(&ctx),
            MotionAction::LaunchTo { .. }
        ));

        // Act / Assert — the master has NOT moved, so only the owner-drift arm can re-issue. A gap
        // of 3.0 clears 2.889 but not the old 3.5.
        ctx.now = now + Duration::from_secs(1);
        ctx.owner = loc(7.0, 0.0, 0.0);
        assert!(
            matches!(follower.decide(&ctx), MotionAction::LaunchTo { .. }),
            "a 3.0 yd gap is past a pet's 2.889 yd band"
        );

        // A wandering master doubles the band to 5.778, so the same gap holds station.
        let mut wanderer =
            FollowGenerator::new(target, PET_FOLLOW_DIST, std::f32::consts::FRAC_PI_2);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(10.0, 0.0, 0.0),
            moving: false,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: true,
        });
        assert!(matches!(
            wanderer.decide(&ctx),
            MotionAction::LaunchTo { .. }
        ));
        ctx.now = now + Duration::from_secs(1);
        ctx.owner = loc(7.0, 0.0, 0.0);
        assert_eq!(
            wanderer.decide(&ctx),
            MotionAction::Idle,
            "a wandering master doubles the band, so 3.0 yd is still inside it"
        );
    }

    #[test]
    fn a_follower_past_the_recalc_band_launches_with_a_catch_up_boost() {
        // upstream: `FollowMovementGenerator::GetSpeed`. A follower that has fallen past the dynamic
        // recalc band boosts `clamp(base + gap/base, walk, 40)` so it can recover the per-poll latency
        // gap; inside the band it launches at the plain base run rate. Without the boost the bot trails
        // at exactly the master's pace forever — the "slower / stop-start speedhack" regression vs C++.
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        // dist 2 → recalc band = RECALCULATE_RANGE + dist = 2.5 + 2 = 4.5. owner_speed_rate defaults
        // to 1.0 in `base_ctx`, so base == RUN_SPEED.
        let mut follower = FollowGenerator::new(target, 2.0, std::f32::consts::FRAC_PI_2);

        // Seed poll: launch the initial leg and record the target position.
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(10.0, 0.0, 0.0),
            moving: false,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        assert!(matches!(
            follower.decide(&ctx),
            MotionAction::LaunchTo { .. }
        ));

        // Inside the band (gap 2 < 4.5) with the master stepping forward: re-issue at the BASE rate.
        ctx.now = now + Duration::from_secs(1);
        ctx.owner = loc(9.0, 0.0, 0.0);
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(11.0, 0.0, 0.0),
            moving: true,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        match follower.decide(&ctx) {
            MotionAction::LaunchTo { speed, .. } => assert!(
                (speed - RUN_SPEED).abs() < 1e-3,
                "inside the recalc band must launch at the base run rate, got {speed}"
            ),
            other => panic!("expected a base-rate LaunchTo, got {other:?}"),
        }

        // Fallen behind PAST the band (gap 7 > 4.5): boost = base + gap/base = 7 + 7/7 = 8, capped 40.
        ctx.now = now + Duration::from_secs(2);
        ctx.owner = loc(5.0, 0.0, 0.0);
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(12.0, 0.0, 0.0),
            moving: true,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        match follower.decide(&ctx) {
            MotionAction::LaunchTo { speed, .. } => {
                assert!(
                    speed > RUN_SPEED + 0.5,
                    "a follower behind the band must boost above the base rate, got {speed}"
                );
                assert!(
                    speed <= 40.0,
                    "the catch-up boost is capped at 40, got {speed}"
                );
            }
            other => panic!("expected a boosted LaunchTo, got {other:?}"),
        }
    }

    #[test]
    fn a_stopped_master_drops_the_lead_so_the_follower_does_not_overshoot() {
        // upstream: `FollowMovementGenerator::_getLocation` predicts (leads) ONLY under `movingNow`.
        // When the master stops, the lead must drop the SAME poll even though it relocated since the
        // last poll, so the follower aims at the master's ACTUAL position and settles on its heel —
        // not a lead-length PAST it (which parked ranged followers in front of a stopped master).
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut follower = FollowGenerator::new(target, 2.0, 0.0);

        // Seed poll: master moving at the origin, follower far enough behind to launch and record the
        // target position (establishing `prev_target_pos` for the next poll).
        let mut ctx = base_ctx(now, loc(-10.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(0.0, 0.0, 0.0),
            moving: true,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        assert!(matches!(
            follower.decide(&ctx),
            MotionAction::LaunchTo { .. }
        ));

        // Next poll: the master RELOCATED far (to x=10) but is now STOPPED. Were the lead gated on
        // relocation it would fire a ~7 yd lead → heel near x=15 (ahead). Gated on the live `moving`
        // flag it drops, so the heel sits within `dist` of the master's actual x=10 (well under 13).
        ctx.now = now + Duration::from_secs(1);
        ctx.owner = loc(5.0, 0.0, 0.0);
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(10.0, 0.0, 0.0),
            moving: false,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        match follower.decide(&ctx) {
            MotionAction::LaunchTo { dest, .. } => assert!(
                dest.x < 13.0,
                "a stopped master must drop the lead so the heel sits by its actual position (x≈10), \
                 not a lead-length ahead; got dest.x={}",
                dest.x
            ),
            other => panic!("expected a corrective LaunchTo to the un-led heel, got {other:?}"),
        }
    }

    #[test]
    fn a_caught_up_follower_matches_the_master_walk_gait() {
        // upstream: `FollowMovementGenerator::EnableWalking` = `i_target->IsWalking()`. A caught-up
        // follower walks (walk flag + walk speed) when the master walks; only a follower behind the
        // band runs/boosts to catch up regardless of gait.
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut follower = FollowGenerator::new(target, 2.0, 0.0);

        // Seed poll far behind so it launches and records the target position.
        let mut ctx = base_ctx(now, loc(-10.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(0.0, 0.0, 0.0),
            moving: true,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        assert!(matches!(
            follower.decide(&ctx),
            MotionAction::LaunchTo { .. }
        ));

        // Next poll: the master took a small WALK step (moved, inside the band) → the caught-up
        // follower matches its gait: walk flag set and launched at walk speed, not run.
        ctx.now = now + Duration::from_secs(1);
        ctx.owner = loc(-1.5, 0.0, 0.0);
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(0.5, 0.0, 0.0),
            moving: true,
            walking: true,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        match follower.decide(&ctx) {
            MotionAction::LaunchTo { walk, speed, .. } => {
                assert!(walk, "a caught-up follower must walk when the master walks");
                assert!(
                    (speed - WALK_SPEED).abs() < 1e-3,
                    "walk gait launches at walk speed, got {speed}"
                );
            }
            other => panic!("expected a walking LaunchTo, got {other:?}"),
        }
    }

    #[test]
    fn advance_steps_the_owned_spline_and_clears_it_on_arrival() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        let spline = MoveSpline::init(
            &[Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0)],
            EvaluationMode::Linear,
            5.0, // 10 yd / 5 yd/s = 2 s
            Facing::Tangent,
            false,
        );
        mm.set_spline(spline, now);
        assert!(mm.has_spline());

        // Halfway.
        let (mid, arrived) = mm.advance(now + Duration::from_secs(1)).expect("in flight");
        assert!(!arrived);
        assert!((mid.point.x - 5.0).abs() < 0.1, "got {:?}", mid.point);

        // Past the end → arrived and the leg is cleared.
        let (end, arrived) = mm
            .advance(now + Duration::from_millis(2100))
            .expect("final step");
        assert!(arrived);
        assert!((end.point.x - 10.0).abs() < 0.1);
        assert!(!mm.has_spline());
        assert!(mm.advance(now + Duration::from_secs(3)).is_none());
    }

    #[test]
    fn interpolated_transform_projects_the_in_flight_cursor_to_now() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        mm.set_spline(
            MoveSpline::init(
                &[Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0)],
                EvaluationMode::Linear,
                5.0, // 10 yd / 5 yd/s = 2 s
                Facing::Tangent,
                false,
            ),
            now,
        );
        // Step the cursor to 1 s in (5 yd); `last_advanced` becomes `now + 1 s`.
        mm.advance(now + Duration::from_secs(1)).expect("in flight");

        // A re-issue at `now + 1.5 s` must start 0.5 s further along (7.5 yd) — exactly where the
        // client renders the unit — not the last stepped 5 yd. This is the ComputePosition parity
        // that keeps a re-broadcast spline from snapping backward.
        let at = mm
            .interpolated_transform(now + Duration::from_millis(1500))
            .expect("a leg is in flight");
        assert!((at.point.x - 7.5).abs() < 0.1, "got {:?}", at.point);

        // No leg in flight → nothing to interpolate.
        let idle = MotionMaster::new(now);
        assert!(idle.interpolated_transform(now).is_none());
    }

    #[test]
    fn set_follow_is_idempotent_for_the_same_target() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        let leader = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(5.0, 0.0, 0.0),
            moving: false,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });

        // First follow: a poll is due → launch a heel leg, arming the recheck timer.
        mm.set_follow(leader, 1.0, std::f32::consts::FRAC_PI_2);
        assert_eq!(mm.top_kind(), GeneratorKind::Follow);
        assert!(matches!(mm.decide(&ctx), MotionAction::LaunchTo { .. }));

        // Re-issuing the SAME follow (the per-tick brain re-call) must NOT reset the poll cadence:
        // the recheck is not yet due, so the next decide idles instead of relaunching.
        mm.set_follow(leader, 1.0, std::f32::consts::FRAC_PI_2);
        assert_eq!(mm.top_kind(), GeneratorKind::Follow);
        assert_eq!(mm.target(), Some(leader));
        assert_eq!(mm.decide(&ctx), MotionAction::Idle);
    }

    /// A formation slot's follow takes the default's place under a chase, and shows when it pops.
    ///
    /// upstream: classic/src/game/Maps/SpawnGroup.cpp `FormationData::SetFollowersMaster` (:795-799)
    #[test]
    fn a_formation_follow_waits_under_what_is_pushed_over_the_default() {
        let now = Instant::now();
        let leader = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let victim = ObjectGuid::from_high_counter(HighGuid::Player, 8);
        for over_a_default in [false, true] {
            let mut mm = MotionMaster::new(now);
            if over_a_default {
                mm.set_follow(victim, 1.0, 0.0);
            }
            mm.push(Box::new(ChaseGenerator::new(victim)));

            mm.set_formation_follow(leader, 3.0, 1.0);

            assert_eq!(mm.top_kind(), GeneratorKind::Chase);
            mm.pop();
            assert_eq!(mm.follow_params(), Some((leader, 3.0, 1.0)));
        }
    }

    /// A slot that moved is walked to though the master has not stirred and the follower stands
    /// inside the band a plain follow would idle in.
    ///
    /// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
    /// `FormationMovementGenerator::HandleTargetedMovement` (:1432-1436)
    #[test]
    fn a_moved_formation_slot_is_walked_to_with_the_master_standing_still() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        let leader = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut ctx = base_ctx(now, loc(4.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(0.0, 0.0, 0.0),
            moving: false,
            walking: true,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        mm.set_formation_follow(leader, 3.0, 0.0);
        assert!(matches!(mm.decide(&ctx), MotionAction::LaunchTo { .. }));
        ctx.owner = loc(3.0, 0.0, 0.0);
        ctx.now = now + Duration::from_secs(5);
        assert_eq!(mm.decide(&ctx), MotionAction::Idle, "on its slot");

        mm.reposition_follow(leader, 3.0, std::f32::consts::PI);

        assert!(matches!(mm.decide(&ctx), MotionAction::LaunchTo { .. }));
        ctx.owner = loc(-3.0, 0.0, 0.0);
        assert_eq!(mm.decide(&ctx), MotionAction::Idle, "the slot is taken");
    }

    /// A follower that lost its master does not walk back to its slot: past three times its slot
    /// distance it runs to the master itself, facing as the master does, and the master's own
    /// position is what it aims for.
    ///
    /// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
    /// `FormationMovementGenerator::HandleMasterDistanceCheck` (:1366-1382)
    #[test]
    fn a_follower_past_its_run_range_runs_to_the_master() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        let leader = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut ctx = base_ctx(now, loc(20.0, 0.0, 0.0));
        ctx.owner_bounding_radius = 0.0;
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(0.0, 0.0, 1.5),
            moving: false,
            walking: true,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        mm.set_formation_follow(leader, 3.0, 0.0);

        let action = mm.decide(&ctx);

        assert_eq!(
            action,
            MotionAction::LaunchTo {
                dest: Vec3::new(0.0, 0.0, 0.0),
                speed: UNIT_SPEED,
                walk: false,
                facing: Facing::Angle(1.5),
                cut: None,
                reach_check: None,
            }
        );
        // Half the run later it looks again; until then it just runs.
        ctx.now = now + Duration::from_millis(100);
        assert_eq!(mm.decide(&ctx), MotionAction::Idle);
    }

    /// Past the larger of five times the slot distance and 200 yards it is put at the master.
    ///
    /// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
    /// `FormationMovementGenerator::HandleMasterDistanceCheck` (:1357-1365)
    #[test]
    fn a_follower_past_its_teleport_range_is_put_at_the_master() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        let leader = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut ctx = base_ctx(now, loc(250.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(0.0, 0.0, 1.5),
            moving: false,
            walking: true,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        mm.set_formation_follow(leader, 3.0, 0.0);

        assert_eq!(
            mm.decide(&ctx),
            MotionAction::NearTeleport {
                at: Vec3::new(0.0, 0.0, 0.0),
                orientation: 1.5,
            }
        );
    }

    /// Inside the run range a slot is walked to, however far behind the follower is: there is no
    /// run and no catch-up boost in `FormationMovementGenerator`. A pet's follow keeps both.
    ///
    /// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
    /// `FormationMovementGenerator::BuildPath` (:1234-1249)
    #[test]
    fn a_follower_inside_its_run_range_walks_to_its_slot() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        let leader = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut ctx = base_ctx(now, loc(8.0, 0.0, 0.0));
        ctx.owner_bounding_radius = 0.0;
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(0.0, 0.0, 0.0),
            moving: false,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });
        mm.set_formation_follow(leader, 3.0, 0.0);

        assert!(matches!(
            mm.decide(&ctx),
            MotionAction::LaunchTo { walk: true, .. }
        ));
    }

    #[test]
    fn set_follow_onto_a_new_target_re_aims_immediately() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        let first = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let second = ObjectGuid::from_high_counter(HighGuid::Player, 9);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: false,
            at: loc(5.0, 0.0, 0.0),
            moving: false,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        });

        mm.set_follow(first, 1.0, std::f32::consts::FRAC_PI_2);
        assert!(matches!(mm.decide(&ctx), MotionAction::LaunchTo { .. }));
        // Same-target re-issue would idle (poll not due)…
        mm.set_follow(first, 1.0, std::f32::consts::FRAC_PI_2);
        assert_eq!(mm.decide(&ctx), MotionAction::Idle);
        // …but switching to a NEW target resets the poll state → re-aim immediately.
        mm.set_follow(second, 1.0, std::f32::consts::FRAC_PI_2);
        assert_eq!(mm.target(), Some(second));
        assert!(matches!(mm.decide(&ctx), MotionAction::LaunchTo { .. }));
    }

    fn target_at(x: f32, y: f32) -> TargetSnapshot {
        TargetSnapshot {
            gone: false,
            at: loc(x, y, 0.0),
            moving: false,
            walking: false,
            current_destination: None,
            run_speed: 7.0,
            wandering: false,
        }
    }

    fn chase_input(contact: Vec3, recheck_dist: f32, in_melee: bool) -> ChaseInput {
        ChaseInput {
            contact,
            recheck_dist,
            in_melee,
            owner_reaches: true,
            run_speed: 7.0,
            walk: false,
            too_close: false,
            backpedal: Vec3::new(0.0, 0.0, 0.0),
            fanout: None,
            face: 0.0,
            cut: None,
        }
    }

    #[test]
    fn set_chase_installs_a_primary_chase_and_absorbs_the_per_tick_re_issue() {
        // The bot-seam counterpart of `set_follow_reissue`: a player-bot's combat BT re-issues chase
        // every tick, so `set_chase` must install a `Chase` primary and then absorb the re-issue in
        // place (retarget the live generator, not relaunch the leg), preserving the 250 ms recheck.
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        let victim = ObjectGuid::from_high_counter(HighGuid::Unit, 11);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(target_at(10.0, 0.0));
        ctx.chase = Some(chase_input(Vec3::new(7.5, 0.0, 0.0), 5.0, false));

        // First chase: a Chase generator becomes the primary and, being out of band, launches.
        mm.set_chase(victim);
        assert_eq!(mm.top_kind(), GeneratorKind::Chase);
        assert_eq!(mm.target(), Some(victim));
        assert!(matches!(mm.decide(&ctx), MotionAction::LaunchTo { .. }));

        // Re-issuing the SAME chase (the per-tick re-call) retargets in place and does NOT reset the
        // recheck cadence: 200 ms later, inside the 250 ms recheck, the next decide idles.
        mm.set_chase(victim);
        assert_eq!(mm.top_kind(), GeneratorKind::Chase);
        ctx.has_spline = true;
        ctx.spline_final = Some(Vec3::new(7.5, 0.0, 0.0));
        ctx.now = now + Duration::from_millis(200);
        assert_eq!(mm.decide(&ctx), MotionAction::Idle);
    }

    #[test]
    fn set_chase_replaces_a_follow_primary() {
        // A bot leaving follow mode for combat: the follow primary is replaced by a chase primary
        // (not stacked), so the two movers can never both drive the spline (the bot-seam invariant).
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        let leader = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let victim = ObjectGuid::from_high_counter(HighGuid::Unit, 11);
        mm.set_follow(leader, 1.0, std::f32::consts::FRAC_PI_2);
        assert_eq!(mm.top_kind(), GeneratorKind::Follow);
        mm.set_chase(victim);
        assert_eq!(mm.top_kind(), GeneratorKind::Chase);
        assert_eq!(mm.target(), Some(victim));
    }

    #[test]
    fn chase_finishes_when_the_victim_is_gone() {
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut chaser = ChaseGenerator::new(target);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(TargetSnapshot {
            gone: true,
            ..target_at(5.0, 0.0)
        });
        assert_eq!(chaser.decide(&ctx), MotionAction::Done);
    }

    #[test]
    fn chase_launches_to_the_contact_point_when_the_victim_is_out_of_band() {
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut chaser = ChaseGenerator::new(target);
        // Victim 10 yd away; relaunch band 5 yd → out of band → launch to the contact point.
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(target_at(10.0, 0.0));
        ctx.chase = Some(chase_input(Vec3::new(7.5, 0.0, 0.0), 5.0, false));
        match chaser.decide(&ctx) {
            MotionAction::LaunchTo { dest, .. } => assert!((dest.x - 7.5).abs() < 1e-3),
            other => panic!("expected launch, got {other:?}"),
        }
    }

    #[test]
    fn chase_holds_to_the_recheck_cadence_before_relaunching() {
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut chaser = ChaseGenerator::new(target);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(target_at(10.0, 0.0));
        ctx.chase = Some(chase_input(Vec3::new(7.5, 0.0, 0.0), 5.0, false));
        assert!(matches!(chaser.decide(&ctx), MotionAction::LaunchTo { .. }));
        // A leg is now in flight at its contact destination; the recheck (250 ms) has not elapsed,
        // so even though the victim is still out of band we hold rather than relaunch.
        ctx.has_spline = true;
        ctx.spline_final = Some(Vec3::new(7.5, 0.0, 0.0));
        ctx.now = now + Duration::from_millis(200);
        assert_eq!(chaser.decide(&ctx), MotionAction::Idle);
    }

    /// A chase leg ends facing its victim (upstream's `SetFacing(target)` on the dispatch), and the
    /// leg's arrival raises the one-shot "face the victim" latch the world turns the owner by
    /// (`HandleFinalizedMovement`'s `SetInFront`) — once per arrival, not every frame after.
    #[test]
    fn a_chase_leg_faces_its_victim_and_arriving_turns_the_owner_to_it_once() {
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut chaser = ChaseGenerator::new(target);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(target_at(10.0, 0.0));
        ctx.chase = Some(chase_input(Vec3::new(7.5, 0.0, 0.0), 5.0, false));
        match chaser.decide(&ctx) {
            MotionAction::LaunchTo { facing, .. } => {
                assert_eq!(facing, Facing::Target(target), "the leg faces the victim");
            }
            other => panic!("expected the chase leg, got {other:?}"),
        }
        assert_eq!(chaser.take_arrival_facing(), None, "not arrived yet");
        // The leg finished (no spline in flight), in band: arrived.
        ctx.has_spline = false;
        ctx.owner = loc(7.5, 0.0, 0.0);
        ctx.now = now + Duration::from_millis(100);
        ctx.chase = Some(chase_input(Vec3::new(7.5, 0.0, 0.0), 5.0, true));
        let _ = chaser.decide(&ctx);
        assert_eq!(chaser.take_arrival_facing(), Some(target));
        let _ = chaser.decide(&ctx);
        assert_eq!(chaser.take_arrival_facing(), None, "once per arrival");
    }

    #[test]
    fn chase_relaunches_when_the_victim_leaves_the_band_past_the_recheck() {
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut chaser = ChaseGenerator::new(target);
        // First poll: launch to the contact point and arm the recheck.
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(target_at(10.0, 0.0));
        ctx.chase = Some(chase_input(Vec3::new(7.5, 0.0, 0.0), 5.0, false));
        assert!(matches!(chaser.decide(&ctx), MotionAction::LaunchTo { .. }));

        // The leg is in flight to (7.5,0). Past the recheck, the victim has barely moved — the
        // leg's final destination is still within the 5 yd band of the victim → hold (no relaunch).
        ctx.has_spline = true;
        ctx.spline_final = Some(Vec3::new(7.5, 0.0, 0.0));
        ctx.now = now + Duration::from_millis(300);
        ctx.target = Some(target_at(9.0, 0.0)); // |9-7.5| = 1.5 < 5
        assert_eq!(chaser.decide(&ctx), MotionAction::Idle);

        // The victim sprinted away: the leg's destination is now > 5 yd from it → relaunch.
        ctx.now = now + Duration::from_millis(600);
        ctx.target = Some(target_at(20.0, 0.0)); // |20-7.5| = 12.5 > 5
        ctx.chase = Some(chase_input(Vec3::new(17.5, 0.0, 0.0), 5.0, false));
        assert!(matches!(chaser.decide(&ctx), MotionAction::LaunchTo { .. }));
    }

    #[test]
    fn a_distancing_request_launches_a_running_untargeted_leg_and_suspends_the_relaunch_band() {
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut chaser = ChaseGenerator::new(target);
        // In melee with the victim, in-band — a normal poll would idle (or backpedal later).
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(target_at(2.0, 0.0));
        ctx.chase = Some(chase_input(Vec3::new(1.0, 0.0, 0.0), 5.0, true));
        assert_eq!(chaser.decide(&ctx), MotionAction::Idle);

        // The caster AI asks to distance itself: the request bypasses the 250 ms recheck throttle
        // (upstream dispatches the spline inline), runs rather than walks, and sets NO arrival
        // facing — `DistanceYourself` passes `target = false` to `DispatchSplineToPosition`.
        assert!(chaser.distance_yourself(Vec3::new(-8.0, 0.0, 0.0)));
        assert!(
            chaser.poll_due(now),
            "a pending distancing bypasses the throttle"
        );
        match chaser.decide(&ctx) {
            MotionAction::LaunchTo {
                dest,
                speed,
                walk,
                facing,
                cut,
                reach_check: _,
            } => {
                assert!((dest.x + 8.0).abs() < 1e-3, "runs to the requested point");
                assert_eq!(cut, None, "a distancing leg is never truncated");
                assert!((speed - 7.0).abs() < 1e-3, "chase gait, not the walk gait");
                assert!(!walk, "the distancing leg runs");
                assert_eq!(facing, Facing::Tangent, "no arrival facing is set");
            }
            other => panic!("expected a distancing launch, got {other:?}"),
        }
        assert!(chaser.is_distancing());

        // While it is in flight the victim sprinting out of the band must NOT relaunch the chase:
        // upstream skips `RequiresNewPosition` entirely in `CHASE_MODE_DISTANCING`.
        ctx.has_spline = true;
        ctx.spline_final = Some(Vec3::new(-8.0, 0.0, 0.0));
        ctx.now = now + Duration::from_millis(600);
        ctx.target = Some(target_at(40.0, 0.0));
        ctx.chase = Some(chase_input(Vec3::new(37.5, 0.0, 0.0), 5.0, false));
        assert_eq!(chaser.decide(&ctx), MotionAction::Idle);
        assert!(
            chaser.is_distancing(),
            "still distancing while the leg flies"
        );
        assert!(!chaser.take_distancing_ended(), "not ended yet");
    }

    #[test]
    fn the_distancing_leg_ending_latches_the_ai_hook_exactly_once() {
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut chaser = ChaseGenerator::new(target);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(target_at(2.0, 0.0));
        ctx.chase = Some(chase_input(Vec3::new(1.0, 0.0, 0.0), 5.0, true));
        chaser.distance_yourself(Vec3::new(-8.0, 0.0, 0.0));
        assert!(matches!(chaser.decide(&ctx), MotionAction::LaunchTo { .. }));

        // The spline finalised (no leg in flight): `HandleFinalizedMovement`'s DISTANCING arm ends
        // the mode and hands the AI its one `DistancingEnded`.
        ctx.now = now + Duration::from_millis(1500);
        ctx.has_spline = false;
        assert_eq!(chaser.decide(&ctx), MotionAction::Idle);
        assert!(!chaser.is_distancing(), "mode is back to normal");
        assert!(chaser.take_distancing_ended(), "the hook fires");
        assert!(!chaser.take_distancing_ended(), "and fires exactly once");
    }

    #[test]
    fn a_distancing_leg_cut_short_or_orphaned_still_ends_the_mode() {
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(target_at(2.0, 0.0));
        ctx.chase = Some(chase_input(Vec3::new(1.0, 0.0, 0.0), 5.0, true));

        // `HandleMovementFailure`: the world took the leg away (root/stun/script freeze).
        let mut frozen = ChaseGenerator::new(target);
        frozen.distance_yourself(Vec3::new(-8.0, 0.0, 0.0));
        assert!(matches!(frozen.decide(&ctx), MotionAction::LaunchTo { .. }));
        frozen.interrupted();
        assert!(!frozen.is_distancing());
        assert!(frozen.take_distancing_ended(), "a cut-short leg still ends");

        // The window between the AI accepting the request and the generator launching it: the AI
        // has ALREADY raised `DistancingStarted` (and with it the combat-script suspension), so a
        // freeze landing here must still hand back `DistancingEnded` or the caster is stranded.
        let mut unlaunched = ChaseGenerator::new(target);
        unlaunched.distance_yourself(Vec3::new(-8.0, 0.0, 0.0));
        assert!(
            unlaunched.is_distancing(),
            "a pending request counts as distancing"
        );
        unlaunched.interrupted();
        assert!(!unlaunched.is_distancing());
        assert!(
            unlaunched.take_distancing_ended(),
            "a request dropped before it launched still ends"
        );

        // `Finalize`: the generator finishes (victim gone) with the leg still running.
        let mut orphaned = ChaseGenerator::new(target);
        orphaned.distance_yourself(Vec3::new(-8.0, 0.0, 0.0));
        assert!(matches!(
            orphaned.decide(&ctx),
            MotionAction::LaunchTo { .. }
        ));
        ctx.target = Some(TargetSnapshot {
            gone: true,
            ..target_at(2.0, 0.0)
        });
        assert_eq!(orphaned.decide(&ctx), MotionAction::Done);
        assert!(orphaned.take_distancing_ended(), "a popped leg still ends");
    }

    #[test]
    fn chase_backpedals_only_after_the_closeness_debounce_expires() {
        let start = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut chaser = ChaseGenerator::new(target);
        // The chaser runs in from 10 yd first: only a creature that approached its victim itself
        // ever backpedals.
        let mut approach = base_ctx(start, loc(0.0, 0.0, 0.0));
        approach.target = Some(target_at(10.0, 0.0));
        approach.chase = Some(chase_input(Vec3::new(7.5, 0.0, 0.0), 5.0, false));
        assert!(matches!(
            chaser.decide(&approach),
            MotionAction::LaunchTo { .. }
        ));
        let now = start + Duration::from_millis(300);
        // In melee, victim within band (not moved), a too-close backpedal point supplied.
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(target_at(2.0, 0.0)); // |target - owner(dest)| = 2 < 5 → not moved
        let mut chase = chase_input(Vec3::new(2.5, 0.0, 0.0), 5.0, true);
        chase.too_close = true;
        chase.backpedal = Vec3::new(-1.5, 0.0, 0.0);
        ctx.chase = Some(chase);

        // First melee tick: the debounce arms, no reposition.
        assert_eq!(chaser.decide(&ctx), MotionAction::Idle);
        // Past the recheck but before the 2 s closeness debounce: still holding.
        ctx.now = now + Duration::from_millis(500);
        assert_eq!(chaser.decide(&ctx), MotionAction::Idle);
        // Past the debounce: step back out of the victim's model.
        ctx.now = now + Duration::from_millis(2100);
        match chaser.decide(&ctx) {
            MotionAction::LaunchTo { dest, walk, .. } => {
                assert!(walk, "a backpedal leg walks");
                assert!((dest.x + 1.5).abs() < 1e-3);
            }
            other => panic!("expected backpedal launch, got {other:?}"),
        }
    }

    /// A Warrior charges a creature: the victim arrives at the creature's own combat reach, inside
    /// the too-close test, and the creature — stunned, then free — never ran a leg of its own. It
    /// must stand and fight where it was charged, not step back two seconds later.
    #[test]
    fn a_creature_that_never_moved_holds_its_ground_however_close_its_victim_stands() {
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut chaser = ChaseGenerator::new(target);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(target_at(1.5, 0.0));
        let mut chase = chase_input(Vec3::new(1.5, 0.0, 0.0), 5.0, true);
        chase.too_close = true;
        chase.backpedal = Vec3::new(-0.75, 0.0, 0.0);
        ctx.chase = Some(chase);
        for ms in [0_u64, 500, 2100, 4300, 8000] {
            ctx.now = now + Duration::from_millis(ms);
            assert_eq!(
                chaser.decide(&ctx),
                MotionAction::Idle,
                "a charged creature stays put at {ms} ms"
            );
        }
    }

    #[test]
    fn chase_idles_in_melee_with_nothing_to_reposition_for() {
        let now = Instant::now();
        let target = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let mut chaser = ChaseGenerator::new(target);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(target_at(2.0, 0.0));
        // In melee, not too close, no fan-out collider → never repositions.
        ctx.chase = Some(chase_input(Vec3::new(2.5, 0.0, 0.0), 5.0, true));
        assert_eq!(chaser.decide(&ctx), MotionAction::Idle); // arm debounce
        ctx.now = now + Duration::from_millis(2100);
        assert_eq!(chaser.decide(&ctx), MotionAction::Idle); // expired, but nothing to do
    }

    #[test]
    fn chase_retarget_resets_the_recheck_and_closeness_timers() {
        let now = Instant::now();
        let first = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        let second = ObjectGuid::from_high_counter(HighGuid::Player, 9);
        let mut chaser = ChaseGenerator::new(first);
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.target = Some(target_at(10.0, 0.0));
        ctx.chase = Some(chase_input(Vec3::new(7.5, 0.0, 0.0), 5.0, false));
        assert!(matches!(chaser.decide(&ctx), MotionAction::LaunchTo { .. }));
        // Within the recheck the same out-of-band context idles (the poll is not due)…
        ctx.now = now + Duration::from_millis(100);
        assert_eq!(chaser.decide(&ctx), MotionAction::Idle);
        // …but a victim switch clears the recheck → it re-aims immediately at the new target.
        assert!(chaser.retarget_chase(second));
        assert_eq!(chaser.target(), Some(second));
        assert!(matches!(chaser.decide(&ctx), MotionAction::LaunchTo { .. }));
    }

    #[test]
    fn a_launched_point_idles_in_flight_and_pops_on_arrival() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        // The world already built + installed the leg: no initial LaunchTo, just idle then pop.
        mm.set_primary(Box::new(PointGenerator::launched(
            Vec3::new(10.0, 0.0, 0.0),
            7.0,
            false,
            Facing::Tangent,
        )));
        assert!(!mm.is_idle());
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.has_spline = true;
        assert_eq!(mm.decide(&ctx), MotionAction::Idle);
        ctx.has_spline = false;
        assert_eq!(mm.decide(&ctx), MotionAction::Done);
    }

    fn flee_input(dest: Vec3, done: bool) -> FleeInput {
        FleeInput {
            dest,
            run_speed: 7.0,
            done,
        }
    }

    #[test]
    fn flee_launches_a_run_away_leg_immediately() {
        let now = Instant::now();
        let mut flee = FleeGenerator::new(None, Vec3::new(0.0, 0.0, 0.0));
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.flee = Some(flee_input(Vec3::new(20.0, 0.0, 0.0), false));
        // The first decide commits a run leg (run gait, tangent facing) toward the sampled point —
        // not a deferred hop. upstream: the first `Update` finalising the seed `i_nextMoveTimer(0)`.
        assert_eq!(
            flee.decide(&ctx),
            MotionAction::LaunchTo {
                dest: Vec3::new(20.0, 0.0, 0.0),
                speed: 7.0,
                walk: false,
                facing: Facing::Tangent,
                cut: None,
                reach_check: None,
            }
        );
    }

    #[test]
    fn flee_repicks_a_fresh_leg_after_the_post_leg_pause() {
        let now = Instant::now();
        let mut flee = FleeGenerator::new(None, Vec3::new(0.0, 0.0, 0.0));
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.flee = Some(flee_input(Vec3::new(20.0, 0.0, 0.0), false));

        // Leg 1 launches immediately.
        assert!(matches!(flee.decide(&ctx), MotionAction::LaunchTo { .. }));

        // While the leg is in flight → keep running it (no overlap re-pick).
        ctx.has_spline = true;
        assert_eq!(flee.decide(&ctx), MotionAction::Idle);

        // The leg finished: the post-leg pause arms but has not elapsed → idle.
        ctx.has_spline = false;
        assert_eq!(flee.decide(&ctx), MotionAction::Idle);
        // Below the 500 ms pause floor → still idling (the repick timer only counts down now).
        ctx.now = now + Duration::from_millis(400);
        assert_eq!(flee.decide(&ctx), MotionAction::Idle);
        // Past the 1500 ms pause ceiling → a fresh leg is committed regardless of the random draw.
        ctx.now = now + Duration::from_millis(1500);
        assert!(matches!(flee.decide(&ctx), MotionAction::LaunchTo { .. }));
    }

    #[test]
    fn flee_finishes_when_the_fear_window_closes() {
        let now = Instant::now();
        let mut flee = FleeGenerator::new(None, Vec3::new(0.0, 0.0, 0.0));
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));

        // The world reporting the window closed (fear faded / assist timer elapsed) → Done.
        ctx.flee = Some(flee_input(Vec3::new(20.0, 0.0, 0.0), true));
        assert_eq!(flee.decide(&ctx), MotionAction::Done);

        // No flee geometry at all (the world stopped resolving it) → Done as well.
        ctx.flee = None;
        assert_eq!(flee.decide(&ctx), MotionAction::Done);
    }

    #[test]
    fn flee_pushed_over_a_primary_resumes_it_on_done() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        let leader = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        // A creature trailing a leader gets feared: the flee is pushed ON TOP, suspending the follow.
        mm.set_follow(leader, 1.0, std::f32::consts::FRAC_PI_2);
        mm.push(Box::new(FleeGenerator::new(None, Vec3::new(0.0, 0.0, 0.0))));
        assert_eq!(mm.top_kind(), GeneratorKind::Fleeing);

        // The fear ends → the flee finishes → a single pop resumes the suspended follow beneath.
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.flee = Some(flee_input(Vec3::new(20.0, 0.0, 0.0), true));
        assert_eq!(mm.decide(&ctx), MotionAction::Done);
        mm.pop();
        assert_eq!(mm.top_kind(), GeneratorKind::Follow);
    }

    fn wp(x: f32, wait_ms: u64) -> WaypointNode {
        WaypointNode {
            orientation: None,
            pos: Vec3::new(x, 0.0, 0.0),
            wait: Duration::from_millis(wait_ms),
        }
    }

    /// PIN. A waypoint node's stored facing is applied on arrival — but ONLY at a node the creature
    /// actually stops at. Upstream's gate is `if (nextNode->orientation && nextNode->delay != 0)`,
    /// and the `delay` half is the one that is easy to drop: it looks harmless and it is the biggest
    /// filter in the whole feature. Measured live, 31,449 `creature_movement` rows carry a real
    /// facing but only **1,283** also carry a non-zero `WaitTime`, so dropping it would apply ~24x
    /// too many facings.
    ///
    /// The sentinel half matters as much: a stored `0.0` is a REAL east-facing (21,932 rows) while
    /// `100.0` means "none" (22,020 rows), which is why the field is an `Option` and not a float.
    ///
    /// Mutation-checked: dropping the `node.wait > ZERO` term fails the pass-through assert, and
    /// dropping the whole facing arm fails the stop-node assert.
    ///
    /// upstream: classic/src/game/MotionGenerators/WaypointMovementGenerator.cpp
    /// `SendNextWayPointPath` (:396-399)
    #[test]
    fn a_waypoint_facing_applies_only_where_the_creature_stops() {
        let facing_of = |orientation, wait_ms| {
            let node = WaypointNode {
                pos: Vec3::new(1.0, 0.0, 0.0),
                wait: Duration::from_millis(wait_ms),
                orientation,
            };
            let mut walker =
                WaypointGenerator::new(vec![node], 0, WaypointWrap::OneShot, 7.0, true);
            match walker.launch() {
                MotionAction::LaunchTo { facing, .. } => facing,
                other => panic!("expected a launch, got {other:?}"),
            }
        };

        // A node with a facing AND a wait turns the creature.
        assert!(
            matches!(facing_of(Some(1.5), 5_000), Facing::Angle(a) if (a - 1.5).abs() < 1e-6),
            "a stop node applies its stored facing"
        );
        // The same facing at a PASS-THROUGH node does not.
        assert!(
            matches!(facing_of(Some(1.5), 0), Facing::Tangent),
            "a zero-wait node keeps the travel heading — upstream's `delay != 0`"
        );
        // A real east-facing 0.0 is a facing, not an absence.
        assert!(
            matches!(facing_of(Some(0.0), 5_000), Facing::Angle(a) if a.abs() < 1e-6),
            "0.0 is a real east-facing, not `None`"
        );
        // The sentinel never reaches here — the loader maps it to `None`.
        assert!(
            matches!(facing_of(None, 5_000), Facing::Tangent),
            "no stored facing means the travel heading"
        );
        // Out-of-range angles wrap to [0, 2pi), as `MoveSplineInit::SetFacing` does.
        assert!(
            matches!(
                facing_of(Some(-std::f32::consts::FRAC_PI_2), 5_000),
                Facing::Angle(a) if (a - (std::f32::consts::TAU - std::f32::consts::FRAC_PI_2)).abs() < 1e-5
            ),
            "a negative angle wraps rather than reaching the wire"
        );
    }

    fn launch_dest(action: MotionAction) -> Vec3 {
        match action {
            MotionAction::LaunchTo { dest, .. } => dest,
            other => panic!("expected LaunchTo, got {other:?}"),
        }
    }

    #[test]
    fn waypoint_walks_node_to_node_launching_each_leg_in_order() {
        let now = Instant::now();
        // Driven from an explicit mid-path cursor (node 1) — the generator walks from wherever the
        // caller seeds it; the patrol seam's own start index is node 0.
        let mut wg = WaypointGenerator::new(
            vec![wp(0.0, 0), wp(10.0, 0), wp(20.0, 0)],
            1,
            WaypointWrap::Cyclic,
            7.0,
            false,
        );
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        assert_eq!(wg.kind(), GeneratorKind::Waypoint);

        // First decide launches the leg to node 1; no arrival yet.
        assert!((launch_dest(wg.decide(&ctx)).x - 10.0).abs() < 1e-3);
        assert_eq!(wg.take_arrival(), None);
        // In flight → idle.
        ctx.has_spline = true;
        assert_eq!(wg.decide(&ctx), MotionAction::Idle);
        // Leg finished: arrive at node 1 (surfaced for the world's hooks) and launch to node 2.
        ctx.has_spline = false;
        assert!((launch_dest(wg.decide(&ctx)).x - 20.0).abs() < 1e-3);
        assert_eq!(wg.take_arrival(), Some(1));
    }

    #[test]
    fn waypoint_pauses_for_a_per_node_wait_before_the_next_leg() {
        let now = Instant::now();
        // Node 1 carries a 500 ms wait; node 0 none.
        let mut wg = WaypointGenerator::new(
            vec![wp(0.0, 0), wp(10.0, 500)],
            1,
            WaypointWrap::Cyclic,
            7.0,
            false,
        );
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));

        assert!(matches!(wg.decide(&ctx), MotionAction::LaunchTo { .. })); // → node 1
        ctx.has_spline = true;
        assert_eq!(wg.decide(&ctx), MotionAction::Idle);
        // Arrived at node 1: it has a wait, so the generator pauses (Idle) rather than launching,
        // and the arrival is still surfaced for the hooks.
        ctx.has_spline = false;
        assert_eq!(wg.decide(&ctx), MotionAction::Idle);
        assert_eq!(wg.take_arrival(), Some(1));
        // Within the wait → still paused.
        ctx.now = now + Duration::from_millis(300);
        assert_eq!(wg.decide(&ctx), MotionAction::Idle);
        assert_eq!(wg.take_arrival(), None);
        // Past the wait → launch the next leg (back to node 0, cyclic).
        ctx.now = now + Duration::from_millis(600);
        assert!((launch_dest(wg.decide(&ctx)).x - 0.0).abs() < 1e-3);
    }

    #[test]
    fn waypoint_wraps_cyclically_firing_the_wrap_node_arrival() {
        let now = Instant::now();
        let mut wg = WaypointGenerator::new(
            vec![wp(0.0, 0), wp(10.0, 0)],
            1,
            WaypointWrap::Cyclic,
            7.0,
            false,
        );
        let ctx = base_ctx(now, loc(0.0, 0.0, 0.0));

        assert!((launch_dest(wg.decide(&ctx)).x - 10.0).abs() < 1e-3); // launch → 1
        // Arrive at 1 → launch to 0 (wrap).
        assert!((launch_dest(wg.decide(&ctx)).x - 0.0).abs() < 1e-3);
        assert_eq!(wg.take_arrival(), Some(1));
        // Arrive at 0 (the wrap node fires its arrival) → launch to 1 again.
        assert!((launch_dest(wg.decide(&ctx)).x - 10.0).abs() < 1e-3);
        assert_eq!(wg.take_arrival(), Some(0));
    }

    #[test]
    fn waypoint_one_shot_finishes_at_the_end() {
        let now = Instant::now();
        // A non-cyclic (escort-style) path: node 0 → 1 → 2, then done.
        let mut wg = WaypointGenerator::new(
            vec![wp(0.0, 0), wp(10.0, 0), wp(20.0, 0)],
            1,
            WaypointWrap::OneShot,
            7.0,
            false,
        );
        let ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        assert!((launch_dest(wg.decide(&ctx)).x - 10.0).abs() < 1e-3); // → 1
        assert!((launch_dest(wg.decide(&ctx)).x - 20.0).abs() < 1e-3); // arrive 1 → 2
        assert_eq!(wg.take_arrival(), Some(1));
        // Arrive at the last node → finished.
        assert_eq!(wg.decide(&ctx), MotionAction::Done);
        assert_eq!(wg.take_arrival(), Some(2));
    }

    /// A patrol keeps its own reset point: where it started the path, then the node it last
    /// reached (with its facing there). Interrupted mid-leg, the reset point is where it stood at
    /// the interrupt — the fight's start spot, which the world holds — so the generator defers.
    ///
    /// upstream: classic/src/game/MotionGenerators/WaypointMovementGenerator.cpp
    /// `InitializeWaypointPath` (:133), `OnArrived` (:207), `Interrupt` (:142-150) and
    /// `GetResetPosition` (:515-523)
    #[test]
    fn a_patrol_resets_to_where_it_last_stood_on_its_path() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        mm.set_primary(Box::new(WaypointGenerator::new(
            vec![wp(0.0, 0), wp(10.0, 500), wp(20.0, 0)],
            1,
            WaypointWrap::Cyclic,
            7.0,
            false,
        )));
        assert_eq!(mm.default_reset_position(), None, "not started yet");
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.25));
        assert!(matches!(mm.decide(&ctx), MotionAction::LaunchTo { .. }));
        assert_eq!(
            mm.default_reset_position(),
            Some(loc(0.0, 0.0, 0.25)),
            "the path's start"
        );
        // Arrive at node 1 (a stop node) facing 1.5.
        ctx.owner = loc(10.0, 0.0, 1.5);
        assert_eq!(mm.decide(&ctx), MotionAction::Idle);
        assert_eq!(mm.default_reset_position(), Some(loc(10.0, 0.0, 1.5)));
        // Aggro while paused: the node stays the reset point.
        let victim = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        mm.push(Box::new(ChaseGenerator::new(victim)));
        assert_eq!(mm.default_reset_position(), Some(loc(10.0, 0.0, 1.5)));
        mm.pop();
        // Leave for node 2, and get engaged mid-leg: defer to the fight's start spot.
        ctx.now = now + Duration::from_millis(600);
        assert!(matches!(mm.decide(&ctx), MotionAction::LaunchTo { .. }));
        mm.push(Box::new(ChaseGenerator::new(victim)));
        mm.clear_transients();
        assert_eq!(mm.default_reset_position(), None);
    }

    #[test]
    fn waypoint_resumes_its_current_node_after_a_chase_pops() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        mm.set_primary(Box::new(WaypointGenerator::new(
            vec![wp(0.0, 0), wp(10.0, 0), wp(20.0, 0)],
            1,
            WaypointWrap::Cyclic,
            7.0,
            false,
        )));
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        // Heading to node 1.
        assert!((launch_dest(mm.decide(&ctx)).x - 10.0).abs() < 1e-3);

        // Aggro: a chase is pushed ON TOP, suspending the waypoint walk.
        let victim = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        mm.push(Box::new(ChaseGenerator::new(victim)));
        assert_eq!(mm.top_kind(), GeneratorKind::Chase);

        // Combat ends: pop the chase → the waypoint resumes and RE-walks node 1 (its interrupted
        // target), without advancing the cursor or firing a spurious arrival.
        mm.pop();
        assert_eq!(mm.top_kind(), GeneratorKind::Waypoint);
        ctx.has_spline = false;
        assert!((launch_dest(mm.decide(&ctx)).x - 10.0).abs() < 1e-3);
        assert_eq!(mm.take_waypoint_arrival(), None);
        // The next natural arrival is node 1 (not skipped to 2).
        assert!((launch_dest(mm.decide(&ctx)).x - 20.0).abs() < 1e-3);
        assert_eq!(mm.take_waypoint_arrival(), Some(1));
    }

    #[test]
    fn waypoint_interrupt_makes_it_relaunch_without_advancing() {
        let now = Instant::now();
        let mut wg = WaypointGenerator::new(
            vec![wp(0.0, 0), wp(10.0, 0)],
            1,
            WaypointWrap::Cyclic,
            7.0,
            false,
        );
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        assert!(matches!(wg.decide(&ctx), MotionAction::LaunchTo { .. })); // → node 1
        ctx.has_spline = true;
        assert_eq!(wg.decide(&ctx), MotionAction::Idle);
        // A scripted pause drops the leg.
        wg.interrupted();
        ctx.has_spline = false;
        // On resume it re-walks node 1 (same target) and fires no arrival.
        assert!((launch_dest(wg.decide(&ctx)).x - 10.0).abs() < 1e-3);
        assert_eq!(wg.take_arrival(), None);
    }

    /// Drives `wg` for `legs` launches from a standing start, returning the `(dest.x, arrival)` seen
    /// at each step. Each `decide` here either launches or finishes, because every node in these
    /// fixtures is wait-free — which is exactly what makes a full circuit cheap to assert.
    fn circuit(
        wg: &mut WaypointGenerator,
        ctx: &MotionCtx,
        legs: usize,
    ) -> Vec<(Option<f32>, Option<u32>)> {
        (0..legs)
            .map(|_| {
                let dest = match wg.decide(ctx) {
                    MotionAction::LaunchTo { dest, .. } => Some(dest.x),
                    MotionAction::Done => None,
                    other @ (MotionAction::Idle
                    | MotionAction::LaunchFixedPath { .. }
                    | MotionAction::NearTeleport { .. }) => {
                        panic!("expected LaunchTo or Done, got {other:?}")
                    }
                };
                (dest, wg.take_arrival())
            })
            .collect()
    }

    /// PIN. A cyclic patrol's FIRST leg targets node 0, not node 1 — so node 0's arrival hooks
    /// (`dbscripts_on_creature_movement` + `MovementInform`) fire on the very first lap.
    ///
    /// Upstream seeds `i_currentNode = i_path->begin()` with `m_lastReachedWaypoint = 0` and sends
    /// the path straight to that first node, so `OnArrived`'s `m_lastReachedWaypoint == i_currentNode`
    /// guard passes there. Seeding the cursor at node 1 instead — on the plausible-sounding theory
    /// that a creature spawns "≈ node 0" — silently swallows the first node's script for a whole
    /// lap, and forever on a one-shot path. 381 `creature_movement` + 127
    /// `creature_movement_template` + 33 `waypoint_path` rows carry a `scriptid` on `point = 1`.
    ///
    /// Drives two full laps so the wrap-around is pinned too, not just the opening leg.
    ///
    /// upstream: `WaypointMovementGenerator::InitializeWaypointPath` (:120-131) + `OnArrived` (:176).
    #[test]
    fn a_cyclic_patrol_starts_at_node_zero_and_laps_every_node_in_order() {
        let now = Instant::now();
        let mut wg = WaypointGenerator::new(
            vec![wp(0.0, 0), wp(10.0, 0), wp(20.0, 0)],
            0,
            WaypointWrap::Cyclic,
            7.0,
            false,
        );
        let ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        // Leg 1 walks to node 0 (no arrival yet). Then each arrival launches the successor, and
        // after node 2 the cursor wraps back to node 0 — a second identical lap.
        assert_eq!(
            circuit(&mut wg, &ctx, 7),
            vec![
                (Some(0.0), None),     // → node 0
                (Some(10.0), Some(0)), // arrive 0 (fires its script) → node 1
                (Some(20.0), Some(1)), // arrive 1 → node 2
                (Some(0.0), Some(2)),  // arrive 2 → wrap to node 0
                (Some(10.0), Some(0)), // arrive 0 again → node 1
                (Some(20.0), Some(1)), // arrive 1 → node 2
                (Some(0.0), Some(2)),  // arrive 2 → wrap again
            ],
            "a cyclic patrol walks 0,1,2,0,1,2… firing every node's arrival, node 0 included"
        );
    }

    /// PIN. `MovementType` 4 walks its path THERE AND BACK, bouncing at each end without repeating
    /// the endpoint — not looping like `MovementType` 2 and not stopping at the end.
    ///
    /// Upstream's bounce steps *back* off the last node (`--nodeItr`, then `m_driveWayBack = true`)
    /// and steps *forward* off node 0 (`m_driveWayBack = false`, then `++nodeItr`), so each endpoint
    /// is visited once per traversal. Wrapping instead (the cyclic rule) would teleport the creature
    /// from the far end of its route back to the near end every lap.
    ///
    /// Drives a full there-and-back circuit plus the start of the next one, so both bounces are
    /// pinned.
    ///
    /// upstream: `LinearWPMovementGenerator::SwitchToNextNode` (:617-647).
    #[test]
    fn a_linear_path_walks_there_and_back_bouncing_at_both_ends() {
        let now = Instant::now();
        let mut wg = WaypointGenerator::new(
            vec![wp(0.0, 0), wp(10.0, 0), wp(20.0, 0)],
            0,
            WaypointWrap::Linear,
            7.0,
            false,
        );
        let ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        assert_eq!(
            circuit(&mut wg, &ctx, 7),
            vec![
                (Some(0.0), None),     // → node 0
                (Some(10.0), Some(0)), // arrive 0 → node 1
                (Some(20.0), Some(1)), // arrive 1 → node 2 (the far end)
                (Some(10.0), Some(2)), // arrive 2 → BOUNCE back to node 1, not wrap to node 0
                (Some(0.0), Some(1)),  // arrive 1 → node 0 (the near end)
                (Some(10.0), Some(0)), // arrive 0 → BOUNCE forward to node 1 again
                (Some(20.0), Some(1)), // arrive 1 → node 2, the next outbound half
            ],
            "a linear path walks 0,1,2,1,0,1,2… — each endpoint visited once per traversal"
        );
    }

    /// PIN. A one-shot path still finishes at its last node rather than bouncing or wrapping, and
    /// it too starts at node 0 so a scripted first point fires.
    #[test]
    fn a_one_shot_path_starts_at_node_zero_and_finishes_at_the_last_node() {
        let now = Instant::now();
        let mut wg = WaypointGenerator::new(
            vec![wp(0.0, 0), wp(10.0, 0)],
            0,
            WaypointWrap::OneShot,
            7.0,
            false,
        );
        let ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        assert_eq!(
            circuit(&mut wg, &ctx, 3),
            vec![
                (Some(0.0), None),     // → node 0
                (Some(10.0), Some(0)), // arrive 0 (its script fires — it never would if we started at 1)
                (None, Some(1)),       // arrive 1, the last node → Done
            ],
            "a one-shot path walks 0,1 then finishes"
        );
    }

    /// PIN. A single-node path is a real, repeating path — not a no-op.
    ///
    /// Upstream keeps a one-node path, and re-zeroes `m_lastReachedWaypoint` on every send when
    /// `i_path->size() == 1` so the lone node's `OnArrived` fires again and again; the seam pairs
    /// that with the forced 5 s delay so it is a slow heartbeat rather than a per-tick storm. 157
    /// `creature_movement` guids + 22 `creature_movement_template` `(entry, path)` pairs in this
    /// classic-db are single-node paths, used purely as repeating script drivers.
    ///
    /// upstream: `SendNextWayPointPath` (:413-414) + `LoadPath` (:70-83).
    #[test]
    fn a_single_node_path_re_fires_its_only_node_forever() {
        let now = Instant::now();
        let mut wg = WaypointGenerator::new(vec![wp(0.0, 0)], 0, WaypointWrap::Cyclic, 7.0, false);
        let ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        assert_eq!(
            circuit(&mut wg, &ctx, 4),
            vec![
                (Some(0.0), None),
                (Some(0.0), Some(0)),
                (Some(0.0), Some(0)),
                (Some(0.0), Some(0))
            ],
            "the lone node is re-walked and re-fires its arrival on every pass"
        );
        // A single-node LINEAR path has nowhere to bounce to, so it holds the same way rather than
        // running the cursor off either end.
        let mut linear =
            WaypointGenerator::new(vec![wp(0.0, 0)], 0, WaypointWrap::Linear, 7.0, false);
        assert_eq!(
            circuit(&mut linear, &ctx, 3),
            vec![
                (Some(0.0), None),
                (Some(0.0), Some(0)),
                (Some(0.0), Some(0))
            ],
            "a single-node linear path holds its only node instead of bouncing off the ends"
        );
    }

    fn wander_input(dest: Vec3, walk: bool) -> WanderInput {
        WanderInput {
            dest,
            walk,
            done: false,
        }
    }

    #[test]
    fn calm_wander_launches_its_first_leg_immediately() {
        let now = Instant::now();
        let mut wander = RandomGenerator::wander();
        assert!(!wander.is_confused());
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.wander = Some(wander_input(Vec3::new(3.0, 0.0, 0.0), true));
        // The first decide commits a walk leg at once (the `i_nextMoveTimer(0)` seed), at walk gait.
        assert_eq!(
            wander.decide(&ctx),
            MotionAction::LaunchTo {
                dest: Vec3::new(3.0, 0.0, 0.0),
                // No velocity: the world launches it at the unit's own walk speed.
                speed: UNIT_SPEED,
                walk: true,
                facing: Facing::Tangent,
                cut: None,
                reach_check: None,
            }
        );
    }

    #[test]
    fn calm_wander_pauses_3_to_10s_after_a_lone_first_leg() {
        let now = Instant::now();
        let mut wander = RandomGenerator::wander();
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.wander = Some(wander_input(Vec3::new(3.0, 0.0, 0.0), true));

        // Leg 1 launches immediately (the seeded burst of 1).
        assert!(matches!(wander.decide(&ctx), MotionAction::LaunchTo { .. }));
        // In flight → keep running it (no overlapping re-pick).
        ctx.has_spline = true;
        assert_eq!(wander.decide(&ctx), MotionAction::Idle);
        // Finished → the post-burst pause arms but has not elapsed → idle.
        ctx.has_spline = false;
        assert_eq!(wander.decide(&ctx), MotionAction::Idle);
        // Below the 3 s pause floor → still idling (the pause counts only finalized time).
        ctx.now = now + Duration::from_millis(2_900);
        assert_eq!(wander.decide(&ctx), MotionAction::Idle);
        // Past the 10 s pause ceiling → a fresh burst is committed regardless of the random draw.
        ctx.now = now + Duration::from_secs(10);
        assert!(matches!(wander.decide(&ctx), MotionAction::LaunchTo { .. }));
    }

    #[test]
    fn calm_wander_strings_burst_legs_back_to_back_without_a_pause() {
        let now = Instant::now();
        let mut wander = RandomGenerator::wander();
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.wander = Some(wander_input(Vec3::new(3.0, 0.0, 0.0), true));

        // First leg launches; force a 2-leg burst remaining (white-box: a rolled `urand(1,3)` == 2,
        // the `i_nextMoveCount` decay path).
        assert!(matches!(wander.decide(&ctx), MotionAction::LaunchTo { .. }));
        wander.moves_left = 2;

        // Leg in flight → idle.
        ctx.has_spline = true;
        assert_eq!(wander.decide(&ctx), MotionAction::Idle);
        // Finished mid-burst → re-launch IMMEDIATELY (no pause), even at the same instant — the
        // burst legs are strung back-to-back. upstream: the `if (i_nextMoveCount > 1) --count` arm
        // leaving the timer passed.
        ctx.has_spline = false;
        assert!(matches!(wander.decide(&ctx), MotionAction::LaunchTo { .. }));
        // The burst is now spent (moves_left back to 1) → the next finished leg serves a pause.
        ctx.has_spline = true;
        assert_eq!(wander.decide(&ctx), MotionAction::Idle);
        ctx.has_spline = false;
        assert_eq!(wander.decide(&ctx), MotionAction::Idle);
    }

    #[test]
    fn confused_re_picks_a_single_leg_after_each_twitchy_pause() {
        let now = Instant::now();
        let mut confused = RandomGenerator::confused();
        assert!(confused.is_confused());
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.wander = Some(wander_input(Vec3::new(2.0, 0.0, 0.0), true));

        // First stagger leg launches at walk gait.
        assert_eq!(
            confused.decide(&ctx),
            MotionAction::LaunchTo {
                dest: Vec3::new(2.0, 0.0, 0.0),
                // No velocity: the world launches it at the unit's own walk speed.
                speed: UNIT_SPEED,
                walk: true,
                facing: Facing::Tangent,
                cut: None,
                reach_check: None,
            }
        );
        // In flight → idle.
        ctx.has_spline = true;
        assert_eq!(confused.decide(&ctx), MotionAction::Idle);
        // Finished → the twitchy pause arms (burst is always 1 for confused) → idle.
        ctx.has_spline = false;
        assert_eq!(confused.decide(&ctx), MotionAction::Idle);
        // Below the 500 ms floor → still idling.
        ctx.now = now + Duration::from_millis(400);
        assert_eq!(confused.decide(&ctx), MotionAction::Idle);
        // Past the 1500 ms ceiling → re-pick a fresh single leg.
        ctx.now = now + Duration::from_millis(1_500);
        assert!(matches!(
            confused.decide(&ctx),
            MotionAction::LaunchTo { .. }
        ));
    }

    #[test]
    fn random_finishes_when_the_window_closes() {
        let now = Instant::now();
        let mut confused = RandomGenerator::confused();
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));

        // The world reporting the confuse/wander window closed → Done.
        ctx.wander = Some(WanderInput {
            dest: Vec3::new(2.0, 0.0, 0.0),
            walk: true,
            done: true,
        });
        assert_eq!(confused.decide(&ctx), MotionAction::Done);

        // No wander geometry at all (the world stopped resolving it) → Done as well.
        ctx.wander = None;
        assert_eq!(confused.decide(&ctx), MotionAction::Done);
    }

    #[test]
    fn confused_pushed_over_a_primary_resumes_it_on_done() {
        let now = Instant::now();
        let mut mm = MotionMaster::new(now);
        let leader = ObjectGuid::from_high_counter(HighGuid::Player, 7);
        // A creature trailing a leader is confused: the confused stagger is pushed ON TOP, suspending
        // the follow; the fixed-origin anchor is the world's job (the generator only reads `dest`).
        mm.set_follow(leader, 1.0, std::f32::consts::FRAC_PI_2);
        mm.push(Box::new(RandomGenerator::confused()));
        assert_eq!(mm.top_kind(), GeneratorKind::Random);

        // The confuse lifts → the generator finishes → a single pop resumes the suspended follow.
        let mut ctx = base_ctx(now, loc(0.0, 0.0, 0.0));
        ctx.wander = Some(WanderInput {
            dest: Vec3::new(2.0, 0.0, 0.0),
            walk: true,
            done: true,
        });
        assert_eq!(mm.decide(&ctx), MotionAction::Done);
        mm.pop();
        assert_eq!(mm.top_kind(), GeneratorKind::Follow);
    }
}
