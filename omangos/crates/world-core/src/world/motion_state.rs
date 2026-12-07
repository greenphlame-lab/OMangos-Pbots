//! Per-map active-locomotion state, extracted from [`MapState`](super::MapState).
//!
//! The per-unit movement arbiters and the small tables that drive active locomotion — scripted-move
//! arrivals, pending summon scatter points, follow-movement suppression, and walk-while-chasing —
//! grouped into one owned sub-struct. Pure data grouping; the locomotion tick and movement handlers
//! stay on `MapState`. Byte-identical — the fields and their docs move verbatim. This is the hottest
//! 20 Hz path; field-grouping is layout-only (a `HashMap` lookup at the same offset), so it keeps the
//! same access cost — but a local world-tick p50/p99 profiling checkpoint is owed (cannot run
//! headless).

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use foldhash::fast::RandomState;
use shared::ObjectGuid;
use tokio::time::Instant;
use wire::server::monster_move;

#[cfg(feature = "plugins")]
use super::PendingPluginEvent;
use super::move_audience;
use super::{
    ChaseInput, Facing, FallGenerator, FixedPathGenerator, FleeGenerator, GeneratorKind,
    HUMAN_RENDER_KEEPOUT, LegOutcome, MOVEMENT_ACTIVE_RANGE_SQ, Map, MapState, MotionAction,
    MotionCtx, MotionVec3, Patrol, RandomGenerator, ScriptKind, Vector3d, Wander,
    WaypointGenerator, WaypointNode, WaypointWrap, to_f32_count, transform_of,
};
use crate::auras;
use crate::entities::{self, Entity, Position};
use crate::motion::motion_master::{MotionMaster, UNIT_SPEED};
use crate::update;

/// A map's active-locomotion state.
#[derive(Default)]
pub(crate) struct MotionState {
    /// The per-unit movement arbiter (ADR 0011): one [`MotionMaster`] generator stack per moving
    /// unit, owning that unit's single in-flight `MoveSpline`. This is the one owner that replaced
    /// the old split `following` (follow heel) + `bot_moves` (point/follow legs) maps — folding them
    /// here is what stops two subsystems from writing one unit's position in the same tick (the
    /// "snapping / yo-yo" class; parity reports 04/11). `move_to`/`follow` set the single primary
    /// generator; `MapState::update_motion` ticks `top()` and advances the owned spline. Followers
    /// (pets, captured/escort NPCs) and brain-driven bots share this map. upstream: every `Unit`'s
    /// `MotionMaster`.
    ///
    /// `foldhash`, not the std `SipHash`: this is the hottest 20 Hz map — `update_motion`
    /// `get`/`get_mut`/`contains_key`s it once per mover per tick (`SipHash` on the `ObjectGuid` shows
    /// up in the flamegraph). Same reason the entity grid and per-tick AI maps dropped `SipHash`.
    pub(crate) masters: HashMap<ObjectGuid, MotionMaster, RandomState>,
    /// Creatures whose follow movement is suppressed (`SetFollowMovement(false)`): the follow
    /// relationship is kept but the heel movement is held until it is re-enabled.
    /// upstream: `UNIT_STAT_NO_FOLLOW_MOVEMENT`.
    pub(crate) follow_disabled: HashSet<ObjectGuid, RandomState>,
    /// Scripted moves in flight: `guid → (move_type, point_id, arrival)`. When the clock
    /// passes, the creature's script gets `on_movement_inform`. upstream: the pending
    /// `MovementInform` after `MovePoint`/`MoveWaypoint`.
    pub(crate) arrivals: HashMap<ObjectGuid, (u32, u32, Instant), RandomState>,
    /// The relay script a scripted point move starts when it arrives: `guid → (relay_id, target,
    /// arrival)`. The mover is the relay's source and `target` (empty for none) its target.
    /// upstream: classic/src/game/MotionGenerators/PointMovementGenerator.cpp
    /// `PointMovementGenerator::MovementInform` — `ScriptsStart(SCRIPT_TYPE_RELAY, m_relayId, &unit,
    /// m_guid ? GetWorldObject(m_guid) : nullptr)`.
    pub(crate) relay_arrivals: HashMap<ObjectGuid, (u32, ObjectGuid, Instant), RandomState>,
    /// Scatter destinations for summons not yet on the map: `summon → (x, y, z)`. A
    /// `MapEffect::SummonCreatureScatter` (rolled point) or `MapEffect::SummonCreatureMovePoint`
    /// (exact point) map effect records the move-out point against the summon's
    /// pre-allocated guid; `finish_temp_summon` drains it and sends the creature running there once
    /// the off-task load places it. upstream: the `MovePoint` issued on the just-summoned wave member.
    pub(crate) scatter: HashMap<ObjectGuid, (f32, f32, f32), RandomState>,
    /// Creatures that walk while chasing in combat instead of the default run
    /// (`ACTION_T_SET_WALK` `WALK_CHASE`). upstream: `CreatureEventAI::m_chaseRun == false`.
    pub(crate) walks_chase: HashSet<ObjectGuid, RandomState>,
    /// Each held client's forced-movement order counter: the number the server stamps on the
    /// packets that take movement control away from a client — root, unroot, knockback, the feather
    /// fall / water walk pair — and the number that client echoes back in the matching `…_ACK`.
    ///
    /// It must **advance on every send**. See [`next_move_order`](MotionState::next_move_order) for
    /// what a fixed number costs.
    ///
    /// upstream: `WorldSession::m_orderCounter` + `GetOrderCounter`/`IncrementOrderCounter`
    /// (`classic/src/game/Server/WorldSession.h:416-417`, :840)
    pub(crate) move_order: HashMap<ObjectGuid, u32, RandomState>,
}

impl MotionState {
    /// The next forced-movement order counter for `client`, advancing it.
    ///
    /// Every one of these packets went out stamped `0`. Upstream stamps a counter that rises with
    /// each one, and the client answers with the number it was given — so a server that never moves
    /// the number is repeating itself, and a client with any reason to treat a repeat as a stale
    /// retransmit of an order it has already carried out will drop it on the floor. That is the
    /// shape of report 106: `UNIT_FLAG_STUNNED` arrives in a values update (no counter, always
    /// honoured, and the 1.12 client locks *turning* on it by itself), while the root that should
    /// have pinned the victim in place is ignored — leaving someone who can run in a straight line
    /// but not steer, for the full duration of a stun.
    ///
    /// Per map task, so a map change restarts the sequence. Upstream's lives on the session and
    /// does not; this is the gap left standing, and it is left knowingly — carrying the value
    /// between maps means routing it through the world registry on every zone, and a loading screen
    /// is exactly where a client has least reason to be holding an old order. Worth revisiting if a
    /// stun is ever reported to miss specifically on the first cast after a zone.
    ///
    /// upstream: `WorldSession::GetOrderCounter` / `IncrementOrderCounter`
    pub(crate) fn next_move_order(&mut self, client: ObjectGuid) -> u32 {
        let counter = self.move_order.entry(client).or_default();
        *counter = counter.wrapping_add(1);
        *counter
    }
}

/// The single per-unit movement update: for every unit with a [`MotionMaster`], tick its active
/// generator, perform the nav + IO its [`MotionAction`] implies, then advance the owned spline
/// and write the live position. This collapses the old `advance_bot_moves` + `tick_follows` +
/// `step_follow` into one owner so a unit's position is written exactly ONCE per tick by exactly
/// one generator — the structural fix for the "snapping / yo-yo" class (parity reports 04/11).
/// upstream: `MotionMaster::UpdateMotion` ticking `top()` + `Unit::Update` stepping `movespline`.
#[expect(clippy::too_many_lines)] // one mover's decide → apply-action → advance pipeline reads best inline.
pub(crate) fn update_motion(world: &mut MapState, now: Instant, near_only: bool) {
    world.pull_moving_formation_followers(now);
    let movers: Vec<ObjectGuid> = world.sim.motion_state.masters.keys().copied().collect();
    // Player positions on this map, fetched once: the grid-activation set. Empty (nobody online
    // here) means every mover is "far", so only the slow pass touches them.
    let humans = crate::bot_host::MapAccess::human_player_positions(world);
    // Connected observers whose view must be reconciled because a mover crossed a visibility cell
    // near them this tick (deduped across all movers — one refresh per observer per tick).
    let mut crossed_observers: HashSet<ObjectGuid> = HashSet::new();
    // Legs a mover decided to launch this tick, gathered on the map thread (the interpolated `from`
    // read must stay serial) then routed read-only in the compute pass and broadcast in the apply
    // pass. `deferred_advance` is the parallel list of those movers (with their captured owner
    // transform) to advance after their spline is installed. Both stay in gather (decide) order.
    let mut leg_requests: Vec<super::LegRequest> = Vec::new();
    let mut deferred_advance: Vec<(ObjectGuid, Position)> = Vec::new();
    for guid in movers {
        // Liveness: a mover that left the map drops its master; a dead one stops everything (the
        // death path already broadcast the halt) — both mirror `tick_follows` dropping a dead/
        // gone follower and a teleport/death clearing the in-flight leg. The live position is
        // captured in the SAME lookup (one hash) and reused by the grid-activation scan below.
        let pos = match world
            .sim
            .map
            .get(guid)
            .map(|entity| (entity.health() > 0, entity.position()))
        {
            None => {
                world.sim.motion_state.masters.remove(&guid);
                continue;
            }
            // A corpse keeps exactly ONE mover: the fall a killed flyer was put on, which must
            // finish dropping it onto the ground. Upstream's `CORPSE` creature state still runs the
            // full `Unit::Update` (spline + motion master); only the AI half is gated on `IsAlive`.
            // upstream: `Creature::Update`'s `case CORPSE: Unit::Update(diff)`.
            Some((false, pos)) => {
                if world
                    .sim
                    .motion_state
                    .masters
                    .get(&guid)
                    .map_or(GeneratorKind::Idle, MotionMaster::top_kind)
                    != GeneratorKind::Fall
                {
                    world.sim.motion_state.masters.remove(&guid);
                    continue;
                }
                pos
            }
            Some((true, pos)) => pos,
        };

        // Grid-activation scope. The fast 20 Hz loop (`near_only`) advances only movers a real
        // player can see — the active-cell set — while the 500 ms world tick advances everyone
        // else. A bot grinding offscreen has NO client interpolating its spline, so re-pathing it
        // 20x/s is wasted work that starves the map thread (and the client-packet handling on it);
        // it locomotes on the slow cadence until a player comes near. What a player SEES always
        // moves at the full rate. upstream: `Map` grid activation — only grids near a player are
        // ACTIVE and update every frame; the rest are `NO_UPDATE`.
        let near = humans.iter().any(|&(hx, hy, hz)| {
            let (dx, dy, dz) = (pos.x - hx, pos.y - hy, pos.z - hz);
            dx * dx + dy * dy + dz * dz <= MOVEMENT_ACTIVE_RANGE_SQ
        });
        if near != near_only {
            continue;
        }

        // Combat / heel-suppression gate. A FOLLOW that is in combat (or had `SetFollowMovement`
        // disabled) is suspended: drop its in-flight leg so a stale follow spline cannot keep
        // advancing and clobber the chase (parity case B). On creature aggro a `Chase` is pushed
        // ON TOP of the follow (so `top` is no longer `Follow` and this gate does not fire — the
        // chase drives); a player bot in combat repositions via its brain's point-moves, which are
        // point generators, also not gated here. upstream: aggro `Mutate`-ing Chase over Follow.
        let top = world
            .sim
            .motion_state
            .masters
            .get(&guid)
            .map_or(GeneratorKind::Idle, MotionMaster::top_kind);
        if top == GeneratorKind::Follow
            && (world.sim.melee.state.contains_key(&guid)
                || world.sim.motion_state.follow_disabled.contains(&guid))
        {
            // Halt at the live cursor and tell the client before dropping the leg. Dropping it
            // silently left every observer gliding the bot to the end of the old follow spline
            // while the server held it where combat caught it, so a player who walked up to the
            // bot they saw got "out of range" on every swing (Dec 6 2026: a bot 37 yards from
            // where the client drew it). upstream: `TargetedMovementGeneratorMedium::Interrupt`
            // → `Unit::InterruptMoving` → `StopMoving` (the stop spline is broadcast).
            world.sync_and_halt_mover(guid, now);
            if let Some(mm) = world.sim.motion_state.masters.get_mut(&guid) {
                mm.clear_spline();
            }
            continue;
        }
        // Chase suppression: a rooted / stunned / feared / confused / movement-disabled /
        // combat-scripted chaser holds in place — drop its in-flight leg and skip ticking it,
        // mirroring `ChaseMovementGenerator::Update`'s early `HandleMovementFailure` return on
        // `_hasUnitStateNotMove || IsImmobilizedState`. (A Chase top is otherwise NOT combat-
        // gated — it IS the combat mover.) upstream: the chase Update unit-state gate.
        if top == GeneratorKind::Chase && world.chase_movement_suppressed(guid) {
            // Same InterruptMoving contract as the waypoint gate: a stunned/rooted/scripted
            // chaser must halt at its live cursor and tell the client, or the client keeps
            // gliding the abandoned chase leg and the corpse desyncs. upstream:
            // ChaseMovementGenerator::Update -> HandleMovementFailure -> StopMoving.
            world.sync_and_halt_mover(guid, now);
            let ended = world
                .sim
                .motion_state
                .masters
                .get_mut(&guid)
                .is_some_and(|mm| {
                    // `interrupt` (not a bare `clear_spline`) so the generator learns its leg was
                    // taken away: a chase latches the end of a distancing leg cut short by the
                    // freeze, which is `HandleMovementFailure`'s `DistancingEnded`. It is a no-op
                    // for every other chase state.
                    mm.interrupt();
                    mm.take_distancing_ended()
                });
            if ended {
                super::ranged_mode::distancing_ended(world, guid, now);
            }
            continue;
        }
        // A stunned or rooted follower or point mover holds where it stands — a server-driven player
        // (a bot) included, which the stun's forced root never reaches because it has no client to
        // obey it. The follow re-launches and the point leg resumes once the hold lifts.
        // upstream: `TargetedMovementGeneratorMedium::Update` (`UNIT_STAT_NOT_MOVE` → `StopMoving`)
        // and `PointMovementGenerator::Update` (`UNIT_STAT_CAN_NOT_MOVE` → clear
        // `UNIT_STAT_ROAMING_MOVE`, re-`Initialize` after).
        if matches!(top, GeneratorKind::Follow | GeneratorKind::Point) && world.movement_held(guid)
        {
            world.sync_and_halt_mover(guid, now);
            if let Some(mm) = world.sim.motion_state.masters.get_mut(&guid) {
                mm.interrupt();
            }
            continue;
        }
        // A chaser or follower casting a cast-time or channelled spell stops where it stands for the
        // cast and resumes once it ends. upstream: classic/src/game/MotionGenerators/
        // TargetedMovementGenerator.cpp `TargetedMovementGeneratorMedium::Update` (`if
        // (owner.IsNonMeleeSpellCasted(false, false, true, true)) { ... InterruptMoving(); return
        // true; }`).
        if matches!(top, GeneratorKind::Chase | GeneratorKind::Follow)
            && world.casting_holds_movement(guid)
        {
            world.sync_and_halt_mover(guid, now);
            if let Some(mm) = world.sim.motion_state.masters.get_mut(&guid) {
                mm.clear_spline();
            }
            continue;
        }
        // A bot walking a point leg holds it while it casts a cast-time or channelled spell, and
        // the leg resumes once the cast is over. A bot has no client to cancel the cast when it
        // moves, so without this its brain's positioning move (range, kiting, regrouping) carried
        // it across the ground with the cast bar still running and the spell landed anyway.
        // upstream: classic/src/modules/PlayerBots/playerbot/PlayerbotAI.cpp
        // `PlayerbotAI::CastSpell` (`bot->StopMoving()` before a cast-time spell) and
        // `MovementAction::MoveTo`, which a casting bot never reaches.
        if top == GeneratorKind::Point && world.casting_holds_movement(guid) {
            world.sync_and_halt_mover(guid, now);
            if let Some(mm) = world.sim.motion_state.masters.get_mut(&guid) {
                mm.interrupt();
            }
            continue;
        }
        // A fleeing unit that is stunned, rooted or casting holds where it stands; the flee
        // resumes as soon as it can move again. upstream: `AbstractRandomMovementGenerator::Update`
        // (`if (owner.hasUnitState(UNIT_STAT_NO_FREE_MOVE & ~i_stateActive)) { ...; return true; }`).
        if top == GeneratorKind::Fleeing
            && (world.sim.aura.book.has_kind(guid, auras::AURA_MOD_STUN)
                || world.is_movement_rooted(guid)
                || world.casting_holds_movement(guid))
        {
            world.sync_and_halt_mover(guid, now);
            if let Some(mm) = world.sim.motion_state.masters.get_mut(&guid) {
                mm.clear_spline();
            }
            continue;
        }
        // A random-wandering creature casting a cast-time or channelled spell (e.g. Scarlet Evoker
        // casting Fire Shield III OOC) stops its in-flight walk for the cast.
        if top == GeneratorKind::Random && world.casting_holds_movement(guid) {
            world.sync_and_halt_mover(guid, now);
            if let Some(mm) = world.sim.motion_state.masters.get_mut(&guid) {
                mm.interrupt();
            }
            continue;
        }
        // A waypoint patroller pulled into combat with NO chase pushed over it (a non-melee
        // roamer), or paused by a script, suspends its walk: drop the in-flight leg and tell the
        // generator so it RESUMES its current node (not a spurious next one) once the gate
        // releases. A melee aggro instead pushes a `Chase` ON TOP (top != Waypoint) which drives
        // the spline, and `end_attack`'s pop resumes the waypoint the same way. upstream:
        // `WaypointMovementGenerator::Interrupt` (`InterruptMoving` + `clearUnitState(ROAMING_MOVE)`).
        // A gossip-window pause is the same suspension with a clock on it — it expires on its own
        // rather than waiting for a script to release it.
        // upstream: `MotionMaster::PauseWaypoints(GetInteractionPauseTimer())`.
        let gossip_paused = world
            .sim
            .escort
            .paused_until
            .get(&guid)
            .is_some_and(|&until| now < until);
        if top == GeneratorKind::Waypoint
            && (world.sim.melee.state.contains_key(&guid)
                || world.sim.escort.paused.contains(&guid)
                || gossip_paused
                || world.casting_holds_movement(guid))
        {
            // Snap the server position to the live spline cursor and broadcast a stop THERE
            // before dropping the leg — otherwise the client keeps interpolating the last
            // waypoint spline to its node while the server freezes mid-leg, so this (soon to be a)
            // corpse ends up a full leg away from where the player stands and its loot reads
            // "too far". upstream: WaypointMovementGenerator::Interrupt -> Unit::InterruptMoving.
            let moving = world
                .sim
                .motion_state
                .masters
                .get(&guid)
                .is_some_and(MotionMaster::has_spline);
            world.sync_and_halt_mover(guid, now);
            // `Interrupt` saves the position of a walker it stops mid-leg as its reset point.
            if moving
                && let Some(at) = world.sim.map.get(guid).map(Entity::position)
                && let Some(patrol) = world.sim.escort.patrols.get_mut(&guid)
            {
                patrol.reset_point = Some(at);
            }
            if let Some(mm) = world.sim.motion_state.masters.get_mut(&guid) {
                mm.interrupt();
            }
            continue;
        }

        // Owner transform — read before the recompute gate because it is needed both for the
        // decide context AND for the spline-advance write below; an owner that vanished mid-tick
        // skips straight past (advancing nothing).
        let Some(owner) = world.sim.map.get(guid).map(Entity::position) else {
            continue;
        };
        // A transport passenger's legs live in its deck's frame: hand the master the deck where it
        // stands NOW, before anything reads a location off the leg. upstream: `Unit::GetTransport()`,
        // read live by `Unit::UpdateSplinePosition`.
        world.refresh_mover_deck(guid);
        // One lookup pulls the leg snapshot AND the poll cadence: `poll_due` is a pure `&self` read
        // (no timer reset/arm — the three generator impls just compare against their stored recheck/
        // poll instant), so hoisting it ahead of the `||` gate below is behaviour-identical.
        let (has_spline, spline_final, poll_due) = world
            .sim
            .motion_state
            .masters
            .get(&guid)
            .map_or((false, None, false), |mm| {
                (mm.has_spline(), mm.spline_final(), mm.poll_due(now))
            });
        // Set when this mover launched a leg: its advance is deferred to the apply pass (below) so the
        // freshly-installed spline still advances this tick. All other movers advance inline here.
        let mut launched = false;

        // Faithful recompute cadence: the in-flight leg advances every loop tick (cheap, below),
        // but path/contact geometry is RESOLVED and `decide` is run only when the active
        // generator's recheck/poll timer is due (chase 250 ms, follow 400-800 ms) — or when there
        // is no leg to advance. Mirrors C++ ticking `MoveSpline` every world frame while
        // pathfinding only on `i_recheckDistance` / the follow poll. Without this gate the
        // per-tick chase-contact and follow re-path resolve ran at the full loop rate and
        // saturated the map thread (movement loop p50 ~100-240 ms, only ~2-4 Hz achieved).
        if !has_spline || poll_due {
            // A chase generator's victim is kept in sync with the live combat target (taunt /
            // threat switch) and the world resolves the geometry it cannot compute on its own.
            // This runs before the target snapshot below so it reflects the switched victim.
            let chase: Option<ChaseInput> = if top == GeneratorKind::Chase {
                world
                    .sim
                    .melee
                    .state
                    .get(&guid)
                    .map(|s| s.target)
                    .and_then(|victim| {
                        if world
                            .sim
                            .motion_state
                            .masters
                            .get(&guid)
                            .and_then(MotionMaster::target)
                            != Some(victim)
                            && let Some(mm) = world.sim.motion_state.masters.get_mut(&guid)
                        {
                            mm.retarget_chase(victim);
                        }
                        world.resolve_chase_input(guid, victim)
                    })
            } else {
                None
            };
            let target = world
                .sim
                .motion_state
                .masters
                .get(&guid)
                .and_then(MotionMaster::target)
                .map(|t| world.resolve_target_snapshot(t));
            // A fleeing top needs world-resolved geometry (a fresh run-away point + the
            // open/closed flee window) the pure generator cannot compute.
            let flee = (top == GeneratorKind::Fleeing).then(|| world.resolve_flee_input(guid, now));
            // A confused (Random) top needs a fresh 2.5-yd point sampled around its FIXED confuse
            // origin (the M8 anchor) plus the open/closed confuse window.
            let wander = (top == GeneratorKind::Random).then(|| world.resolve_wander_input(guid));
            let ctx = MotionCtx {
                now,
                owner: transform_of(&owner),
                owner_is_player: guid.is_player(),
                owner_speed_rate: world.run_speed_rate(guid),
                owner_bounding_radius: world.sim.unit_bounding_radius(guid),
                target_bounding_radius: world
                    .sim
                    .motion_state
                    .masters
                    .get(&guid)
                    .and_then(MotionMaster::target)
                    .map_or(0.0, |target| world.sim.unit_bounding_radius(target)),
                has_spline,
                spline_final,
                target,
                chase,
                flee,
                wander,
            };

            // Tick the active generator (skip silently if the mover vanished mid-resolve; the
            // advance below then no-ops on the missing motion entry).
            // Decide THEN drain the arrival in the same `get_mut` (one hash): tuple elements
            // evaluate left-to-right, so `decide` still runs before `take_waypoint_arrival`.
            if let Some((action, arrival)) = world
                .sim
                .motion_state
                .masters
                .get_mut(&guid)
                .map(|mm| (mm.decide(&ctx), mm.take_waypoint_arrival()))
            {
                // The chase generator's distancing leg reached its end (or the generator finished
                // with one in flight): run the AI hook exactly once, which clears the combat-script
                // suspension and puts the caster back into ranged mode.
                // upstream: `ChaseMovementGenerator::HandleFinalizedMovement` /
                // `Finalize` -> `UnitAI::DistancingEnded`.
                if world
                    .sim
                    .motion_state
                    .masters
                    .get_mut(&guid)
                    .is_some_and(MotionMaster::take_distancing_ended)
                {
                    super::ranged_mode::distancing_ended(world, guid, now);
                }
                // The chase arrived: an owner not already facing its victim turns to it.
                // upstream: `ChaseMovementGenerator::HandleFinalizedMovement` —
                // `if (!owner.HasInArc(i_target.getTarget(), 0.01f)) owner.SetInFront(target)`.
                if let Some(victim) = world
                    .sim
                    .motion_state
                    .masters
                    .get_mut(&guid)
                    .and_then(MotionMaster::take_arrival_facing)
                {
                    set_in_front(world, guid, victim);
                }
                // A waypoint walker surfaces the node it just arrived at: fire its
                // `MovementInform`/script/Eluna hooks now — BEFORE the action launches the next
                // leg — matching `OnArrived`'s "hooks then move" ordering. No-op otherwise.
                // upstream: `WaypointMovementGenerator::OnArrived` before `SendNextWayPointPath`.
                if let Some(idx) = arrival {
                    if top == GeneratorKind::FixedPath {
                        fire_path_arrival(world, guid, idx, now);
                    } else {
                        fire_patrol_arrival(world, guid, idx, now);
                    }
                }
                // A hook that replaced the walker's generator (a `MovementInform` that parks it
                // with `MoveIdle` — Nefarian touching down at the end of his fly-in) takes the
                // next leg with it: the leg decided before the hook belongs to a generator that
                // is gone. upstream: `OnArrived` runs `InformAI` before `SendNextWayPointPath`, and
                // a generator the AI popped sends no further path.
                let action = if arrival.is_some()
                    && world
                        .sim
                        .motion_state
                        .masters
                        .get(&guid)
                        .map(MotionMaster::top_kind)
                        != Some(top)
                {
                    MotionAction::Idle
                } else {
                    action
                };

                // A patroller casting a cast-time or channelled spell starts no new leg: it stays
                // on its node and the generator re-walks that leg once the cast is over.
                // upstream: classic/src/game/MotionGenerators/WaypointMovementGenerator.cpp
                // `SendNextWayPointPath` (`if (... || creature.IsNonMeleeSpellCasted(false, false,
                // true, true)) { ... InterruptMoving(); return; }`) and `Update` (`if
                // (creature.IsNonMeleeSpellCasted(...)) return true;`).
                let action = if top == GeneratorKind::Waypoint
                    && matches!(action, MotionAction::LaunchTo { .. })
                    && world.casting_holds_movement(guid)
                {
                    if let Some(mm) = world.sim.motion_state.masters.get_mut(&guid) {
                        mm.interrupt();
                    }
                    MotionAction::Idle
                } else {
                    action
                };
                // Perform the nav + IO the decision implies (generators stay pure: nav/packets here).
                match action {
                    MotionAction::Idle => {}
                    MotionAction::LaunchTo {
                        dest,
                        speed,
                        walk,
                        facing,
                        cut,
                        reach_check,
                    } => {
                        let dest = Vector3d {
                            x: dest.x,
                            y: dest.y,
                            z: dest.z,
                        };
                        // A generator that set no velocity runs at the unit's own live speed for
                        // the leg's gait. upstream: `MoveSplineInit::Launch` (`if (args.velocity ==
                        // 0.f) args.velocity = unit.GetSpeed(SelectSpeedType(moveFlags))`).
                        let speed = if speed > UNIT_SPEED {
                            speed
                        } else {
                            world.unit_spline_speed(guid, walk)
                        };
                        // Start the leg from the unit's EXACT interpolated position at `now` — the
                        // in-flight cursor projected to the dispatch instant — not the last discretely
                        // stepped server position, which lags by up to a tick on-screen. This is
                        // `MoveSplineInit::Launch` reading `ComputePosition()`: the re-broadcast spline
                        // begins where the client currently renders the unit, so it never snaps
                        // backward — the rubber-band that fired on every chase (250 ms) / follow
                        // (400-800 ms) re-issue. With no leg in flight the stored position is already
                        // exact. This interpolated read touches `motion_state.masters`, so it stays on
                        // the map thread (gather); the route it feeds is computed read-only afterwards.
                        // upstream: `MoveSplineInit::Launch` — `real_position =
                        // move_spline.ComputePosition()`.
                        let mut from = owner;
                        if let Some(at) = world
                            .sim
                            .motion_state
                            .masters
                            .get(&guid)
                            .and_then(|mm| mm.interpolated_transform(now))
                        {
                            from.x = at.point.x;
                            from.y = at.point.y;
                            from.z = at.point.z;
                            from.orientation = at.orientation;
                        }
                        let here = Vector3d {
                            x: from.x,
                            y: from.y,
                            z: from.z,
                        };
                        // A transport passenger plans on its deck, not the world navmesh: the leg is
                        // launched serially in the deck's frame (see `apply_leg_timed`) and advanced
                        // inline below, like a fixed path. upstream: `PathFinder` querying the
                        // transport's model navmesh (`GetModelNavMeshQuery`), else `BuildShortcut`.
                        if world.creature_deck(guid).is_some() {
                            let spline =
                                world.apply_leg(guid, &from, &[here, dest], speed, walk, facing);
                            if let Some(mm) = world.sim.motion_state.masters.get_mut(&guid) {
                                mm.set_spline(spline, now);
                                // The deck leg is the straight line, flown whole.
                                mm.leg_planned(LegOutcome::Launched { normal: true });
                            }
                            world.refresh_mover_deck(guid);
                        } else {
                            // Warm the corridor's tiles on the map thread (posting the same tile-loads the
                            // old `launch_leg`'s `find_path` did), so the read-only planner — and, on a
                            // no-route HOLD, next poll's resident route — has them: a held leg is not
                            // stuck. The route itself is computed read-only over the resident `LosView` in
                            // the compute pass. A follow leg never routes around mobs (it trails the master,
                            // not terrain), so the batched leg always has empty avoid. `near` no longer
                            // gates anything (the LoS-fallback raycast is retired; long no-route legs always
                            // hold). upstream: `GeneratePathAvoidingHazards`'s `ensure_loaded`.
                            let _ = near;
                            if let Some(nav) = world.nav.as_mut() {
                                nav.warm_path((here.x, here.y, here.z), (dest.x, dest.y, dest.z));
                            }
                            leg_requests.push(super::LegRequest {
                                guid,
                                from,
                                here,
                                dest,
                                speed,
                                walk,
                                facing,
                                cut,
                                reach_check,
                                // A waypoint generator's destination is a `creature_movement*` node the
                                // content DB placed, so a no-route leg shortcuts to it rather than
                                // holding — see `route_to_path`. The run home never holds either: with
                                // no route it shortcuts, at velocity 400. upstream: `PathFinder::
                                // calculate` → `BuildShortcut`; `HomeMovementGenerator::
                                // _setTargetLocation` (`if (path.getPathType() & (PATHFIND_NOPATH |
                                // PATHFIND_SHORTCUT)) init.SetVelocity(400.f)`).
                                //
                                // A chase leg (relaunch, distancing, backpedal or fan-out) is a
                                // `DispatchSplineToPosition`, which fails on `PATHFIND_NOPATH`.
                                //
                                // A staying pet's run back to its stay point is a
                                // `PointMovementGenerator` leg with `generatePath`, which
                                // shortcuts too. upstream: classic/src/game/MotionGenerators/
                                // PointMovementGenerator.cpp `PointMovementGenerator::Move`
                                // (`init.MoveTo(m_x, m_y, m_z, m_generatePath)`).
                                no_route: match top {
                                    GeneratorKind::Waypoint
                                    | GeneratorKind::Home
                                    | GeneratorKind::Stay => super::NoRouteLeg::Shortcut,
                                    // Never fall back to a straight-line shortcut through solid
                                    // dungeon walls when a chase, flee, or random/confused leg has
                                    // no navmesh route over resident tiles.
                                    GeneratorKind::Chase
                                    | GeneratorKind::Fleeing
                                    | GeneratorKind::Random => super::NoRouteLeg::Fail,
                                    _ => super::NoRouteLeg::ShortStraight,
                                },
                                shortcut_speed: (top == GeneratorKind::Home)
                                    .then_some(super::HOME_SHORTCUT_VELOCITY),
                                ignore_mmap: world.sim.ignore_mmap.contains(&guid),
                                routing: world.mover_routing(guid, here, dest),
                                // Every chase leg is a `DispatchSplineToPosition`, which tries
                                // the straight line first when its gate opens.
                                straight_first: if top == GeneratorKind::Chase {
                                    world.chase_straight_first(guid, here, dest)
                                } else {
                                    None
                                },
                                // A waypoint leg's `PathFinder` ignores normalization; every
                                // other generator's re-grounds its path when the option is on.
                                // upstream: `WaypointMovementGenerator<Creature>::BuildIntPath`
                                // (`PathFinder pathfinder(&creature, true)`).
                                normalize: if top == GeneratorKind::Waypoint {
                                    None
                                } else {
                                    world.normalize_shape(guid)
                                },
                            });
                            // Advance this mover AFTER its planned spline is installed in the apply pass,
                            // preserving the old set_spline → advance adjacency so the freshly-launched leg
                            // still advances this same tick.
                            deferred_advance.push((guid, owner));
                            launched = true;
                        }
                    }
                    // A `PATH_MOTION_TYPE` flyer's path goes out as a FLYING spline — the whole
                    // ring at once when it is cyclic, one node's leg when a wait split it — with no
                    // navmesh routing (it is airborne, and its authored waypoints are the route).
                    // It is issued serially right here rather than through the batched planner,
                    // which exists only to route ground legs.
                    // upstream: `FixedPathMovementGenerator::Move`.
                    MotionAction::LaunchFixedPath {
                        flying,
                        speed,
                        walk,
                        cyclic,
                        facing,
                    } => {
                        let speed = if speed > UNIT_SPEED {
                            speed
                        } else {
                            world.unit_spline_speed(guid, walk)
                        };
                        // Start the leg from the unit's EXACT interpolated position, exactly as the
                        // ground `LaunchTo` arm does. upstream: `MoveSplineInit::Launch` —
                        // `real_position = move_spline.ComputePosition()`.
                        let mut from = owner;
                        if let Some(at) = world
                            .sim
                            .motion_state
                            .masters
                            .get(&guid)
                            .and_then(|mm| mm.interpolated_transform(now))
                        {
                            from.x = at.point.x;
                            from.y = at.point.y;
                            from.z = at.point.z;
                            from.orientation = at.orientation;
                        }
                        let points = world
                            .sim
                            .motion_state
                            .masters
                            .get(&guid)
                            .and_then(MotionMaster::fixed_path)
                            .map(<[MotionVec3]>::to_vec);
                        // A walked (not flown) path is a LINEAR spline from where the unit stands
                        // through the nodes, still taken as authored rather than navmesh-routed.
                        // upstream: `FixedPathMovementGenerator::Move`'s non-flying arm (`/* non
                        // catmullrom */`, `init.Path()[0] = unit position`).
                        if !flying {
                            if let Some(points) = points.filter(|p| !p.is_empty()) {
                                let path: Vec<Vector3d> = std::iter::once(Vector3d {
                                    x: from.x,
                                    y: from.y,
                                    z: from.z,
                                })
                                .chain(points.iter().map(|p| Vector3d {
                                    x: p.x,
                                    y: p.y,
                                    z: p.z,
                                }))
                                .collect();
                                let spline =
                                    world.apply_leg(guid, &from, &path, speed, walk, facing);
                                if let Some(mm) = world.sim.motion_state.masters.get_mut(&guid) {
                                    mm.set_spline(spline, now);
                                }
                                world.refresh_mover_deck(guid);
                            }
                        } else if let Some(points) = points
                            && let Some(spline) = apply_flight_path(
                                world,
                                guid,
                                &from,
                                &points,
                                FlightLaunch {
                                    speed,
                                    walk,
                                    cyclic,
                                    facing,
                                },
                            )
                            && let Some(mm) = world.sim.motion_state.masters.get_mut(&guid)
                        {
                            mm.set_spline(spline, now);
                            world.refresh_mover_deck(guid);
                        }
                    }
                    MotionAction::NearTeleport { at, orientation } => {
                        if world.formation_slot_free(guid) {
                            world.creature_near_teleport(guid, at.x, at.y, at.z, orientation);
                        }
                    }
                    MotionAction::Done => {
                        if let Some(mm) = world.sim.motion_state.masters.get_mut(&guid) {
                            // A finished confused stagger drops its fixed origin so a later
                            // confuse re-arms cleanly (the stop-confuse teardown does the same).
                            let was_confused = mm.top_kind() == GeneratorKind::Random;
                            let was_path = mm.top_kind() == GeneratorKind::FixedPath;
                            let was_home = mm.top_kind() == GeneratorKind::Home;
                            mm.pop();
                            // The run home's spline finished: the creature is home. A creature that
                            // re-aggroed on the way never got there (its chase is driving it).
                            // upstream: `HomeMovementGenerator::Update` (`arrived =
                            // movespline->Finalized()`) → `Finalize` → `TriggerHomeEvents`.
                            if was_home && !world.sim.melee.state.contains_key(&guid) {
                                world.fire_reached_home(guid);
                            }
                            if was_confused {
                                world.sim.confused_origins.remove(&guid);
                            }
                            // A one-shot scripted path hands the patrol it displaced back to the
                            // walker it resumes.
                            if was_path
                                && let Some(patrol) =
                                    world.sim.escort.suspended_patrols.remove(&guid)
                            {
                                world.sim.escort.patrols.insert(guid, patrol);
                            }
                        }
                    }
                }
            }
        }

        // Non-launch movers (Idle / Done / no-recompute) advance their existing spline inline, in
        // decide order, exactly as the old single loop did. A mover that launched a leg defers its
        // advance to the apply pass (after its spline is set), so `set_spline → advance` stays adjacent.
        if !launched {
            advance_and_prune_mover(
                world,
                guid,
                owner,
                near_only,
                &humans,
                &mut crossed_observers,
                now,
            );
        }
    }

    // --- Compute pass (read-only): route every gathered leg over the resident navmesh. The map
    // thread has already warmed the corridors above; this borrows only the `Copy`+`Sync` `LosView`
    // (resident tiles), so it fans out across a scoped worker pool unchanged once parallelised. ---
    let plans = {
        let los = match world.nav.as_ref() {
            Some(nav) => nav.los_view(),
            None => nav::LosView::empty(),
        };
        super::plan_legs_compute(world.sim.resident_terrain(los), &leg_requests)
    };

    // --- Apply pass (serial, &mut): for each non-HOLD plan, broadcast the leg ONCE and install the
    // server-side spline, then advance the mover. Requests, plans and deferred-advance entries are
    // parallel vectors in gather order, so the apply order matches the gather (and the send targets /
    // observers are the leg's own `from`, unchanged). ---
    for ((req, plan), (guid, owner)) in leg_requests.iter().zip(plans).zip(deferred_advance) {
        // A chase relaunch toward a moved victim launches only a leg that ends within combat reach
        // of it; otherwise the creature stays put (any older leg runs on) and its chase reads as
        // unreachable. upstream: `ChaseMovementGenerator::DispatchSplineToPosition`
        // (`checkReachable`: `IsReachablePositionToTarget` on the path's last point → `m_reachable =
        // false; return false;`).
        let (plan, outcome) = match plan {
            Some(plan)
                if !req.reach_check.is_none_or(|victim| {
                    plan.path
                        .last()
                        .is_none_or(|end| world.leg_end_reaches(req.guid, *end, victim))
                }) =>
            {
                (None, LegOutcome::OutOfReach)
            }
            Some(plan) => {
                let normal = plan.normal;
                (Some(plan), LegOutcome::Launched { normal })
            }
            None => (
                None,
                LegOutcome::NoPath {
                    owner_reaches: req
                        .reach_check
                        .map(|victim| world.owner_reaches(req.guid, victim)),
                },
            ),
        };
        // The generator that asked for the leg learns what became of it: a chase its
        // `m_reachable` / `i_targetReached`, a follow its path type. upstream: the return of
        // `DispatchSplineToPosition` / `FollowMovementGenerator::Move`, and `i_path->getPathType()`.
        if let Some(mm) = world.sim.motion_state.masters.get_mut(&req.guid) {
            mm.leg_planned(outcome);
        }
        if let Some(plan) = plan {
            let speed = match req.shortcut_speed {
                Some(fast) if plan.shortcut => fast,
                _ => req.speed,
            };
            let spline =
                world.apply_leg(req.guid, &req.from, &plan.path, speed, req.walk, req.facing);
            if let Some(mm) = world.sim.motion_state.masters.get_mut(&req.guid) {
                mm.set_spline(spline, now);
            }
        }
        advance_and_prune_mover(
            world,
            guid,
            owner,
            near_only,
            &humans,
            &mut crossed_observers,
            now,
        );
    }

    for observer in crossed_observers {
        world.refresh(observer);
    }
}

/// Advances one mover's owned spline to `now`, writes the live position, and prunes the master if it
/// has fallen back to its idle floor. The cell-cross visibility resync mirrors the old
/// `advance_bot_moves`: a relocation that crosses a visibility cell re-runs visibility for the
/// connected observers at both ends, so a STANDING client promptly creates an arriving mover (with its
/// in-flight leg) and destroys a departing one. Factored out of [`update_motion`]'s loop so both the
/// inline non-launch advance and the post-apply launched-mover advance share one body.
/// upstream: `Map::CreatureRelocation` → `UpdateObjectVisibility`.
/// `owner` arrived on its chase: turn it to face `victim` unless it already does (within 0.01 rad).
/// The server-side orientation only — the chase leg ended with the victim as its facing target, so
/// every observing client already turned the model there.
///
/// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `ChaseMovementGenerator::HandleFinalizedMovement` (`if (!owner.HasInArc(target, 0.01f))
/// owner.SetInFront(target)`), classic/src/game/Entities/Unit.cpp `Unit::SetInFront`
/// (`SetOrientation(GetAngle(target))`)
pub(crate) fn set_in_front(world: &mut MapState, owner: ObjectGuid, victim: ObjectGuid) {
    if world.sim.has_in_arc(owner, victim, 0.01) {
        return;
    }
    let (Some(from), Some(to)) = (
        world.sim.map.get(owner).map(Entity::position),
        world.sim.map.get(victim).map(Entity::position),
    ) else {
        return;
    };
    let orientation = (to.y - from.y)
        .atan2(to.x - from.x)
        .rem_euclid(std::f32::consts::TAU);
    world.sim.map.update_position(
        owner,
        Position {
            orientation,
            ..from
        },
    );
}

fn advance_and_prune_mover(
    world: &mut MapState,
    guid: ObjectGuid,
    owner: Position,
    near_only: bool,
    humans: &[(f32, f32, f32)],
    crossed_observers: &mut HashSet<ObjectGuid>,
    now: Instant,
) {
    let stepped = world
        .sim
        .motion_state
        .masters
        .get_mut(&guid)
        .and_then(|mm| mm.advance(now));
    // A transport-local leg moved the passenger on its deck: that is its new transport offset.
    // upstream: `Unit::UpdateSplinePosition` (`m_movementInfo.UpdateTransportData(pos)`).
    if stepped.is_some()
        && let Some(local) = world
            .sim
            .motion_state
            .masters
            .get(&guid)
            .and_then(MotionMaster::last_local)
    {
        world.set_passenger_offset(guid, local);
    }
    if let Some((loc, _arrived)) = stepped {
        // One lookup (`Option<&Entity>` is `Copy`) feeds both the current position and the blink
        // watchdog's is-a-bot check below; the `&mut` `update_position` afterward is a different
        // field and NLL has released this shared borrow by then.
        let entity = world.sim.map.get(guid);
        let current = entity.map_or(owner, Entity::position);
        let next = Position {
            x: loc.point.x,
            y: loc.point.y,
            z: loc.point.z,
            orientation: loc.orientation,
            ..current
        };
        let crossed = !Map::same_cell(&current, &next);
        // BLINK WATCHDOG (diagnostic). A single motion step should never advance a bot more than
        // a walk-step (~0.7yd at 20 Hz, ~7yd on the 500 ms slow tick). A bigger jump WHILE a real
        // player is within render range is a client-visible "blink forward" — log it with the
        // path so the exact code path that produced it is named the next time it happens. Gated
        // hard (managed bot + big jump + human in view) so it stays silent in normal play.
        {
            const BLINK_STEP_YDS: f32 = 10.0;
            let step = (next.x - current.x).hypot(next.y - current.y);
            if step > BLINK_STEP_YDS
                && matches!(entity, Some(Entity::Player(p)) if p.is_bot)
                && humans.iter().any(|&(hx, hy, hz)| {
                    let (dx, dy, dz) = (next.x - hx, next.y - hy, next.z - hz);
                    dx * dx + dy * dy + dz * dz <= HUMAN_RENDER_KEEPOUT * HUMAN_RENDER_KEEPOUT
                })
            {
                tracing::warn!(
                    bot = guid.counter(),
                    step_yds = step,
                    fast_cadence = near_only,
                    from = ?(current.x, current.y, current.z),
                    to = ?(next.x, next.y, next.z),
                    "blink watchdog: bot position jumped within a human's render range"
                );
            }
        }
        // A creature may not be walked into a grid that is not resident. The reference refuses the
        // move (`Map::CreatureCellRelocation` returns false for a non-active unit whose destination
        // grid is unloaded) and sends the creature to its spawn point instead, so a mob that chases
        // something over the edge of the loaded world does not end up standing in a part of the map
        // that holds nothing. Players are exempt — a player *loads* the grid they walk into.
        //
        // In practice this almost never fires for a real chase: a grid within visibility of any
        // player is held loaded by `Map::ActiveObjectsNearGrid`, and a player's own movement loads
        // their grid synchronously, so the creature's destination is already resident whenever the
        // thing it is chasing is a player.
        //
        // upstream: classic/src/game/Maps/Map.cpp `Map::CreatureRelocation` — the
        // `if (CreatureCellRelocation(..)) … else if (!CreatureRespawnRelocation(c))` ladder.
        if matches!(entity, Some(Entity::Creature(_)))
            && !world.creature_cell_relocation(guid, next, now)
        {
            world.creature_respawn_relocation(guid, now);
            return;
        }
        world.sim.map.update_position(guid, next);
        if crossed {
            for observer in world
                .players_near_pos(&current)
                .into_iter()
                .chain(world.players_near_pos(&next))
            {
                if world.sim.sessions.contains_key(&observer) {
                    crossed_observers.insert(observer);
                }
            }
        }
    }

    // Prune a master that has fallen back to its idle floor with no leg — keeps the map from
    // accumulating inert masters (a fresh `move_to`/`follow` re-creates one). One `entry` lookup
    // does the presence check and the removal (the old get + remove hashed the guid twice).
    if let Entry::Occupied(entry) = world.sim.motion_state.masters.entry(guid)
        && entry.get().is_idle()
    {
        entry.remove();
    }
}

/// Fires `on_movement_inform` for each scripted move that has reached its destination.
/// upstream: the deferred `MovementInform` call after a `MovePoint`/`MoveWaypoint`.
pub(crate) fn tick_move_arrivals(world: &mut MapState, now: Instant) {
    let due: Vec<(ObjectGuid, u32, u32)> = world
        .sim
        .motion_state
        .arrivals
        .iter()
        .filter(|(_, (_, _, at))| now >= *at)
        .map(|(&guid, &(move_type, point, _))| (guid, move_type, point))
        .collect();
    for (guid, move_type, point) in due {
        world.sim.motion_state.arrivals.remove(&guid);
        // The `FollowerAI` base hears its own walk back to the fight's start first.
        // upstream: classic/src/game/AI/ScriptDevAI/base/follower_ai.cpp
        // [`FollowerAI::MovementInform`]
        if move_type == crate::scripts::POINT_MOTION_TYPE
            && point == super::escort_state::FOLLOWER_POINT_COMBAT_START
        {
            world.follower_reached_combat_start(guid, now);
        }
        world.dispatch_script(guid, |script, ctx| {
            script.on_movement_inform(ctx, move_type, point);
        });
    }
    // A scripted point move carrying a relay id starts that relay on arrival.
    let relay_due: Vec<(ObjectGuid, u32, ObjectGuid)> = world
        .sim
        .motion_state
        .relay_arrivals
        .iter()
        .filter(|(_, (_, _, at))| now >= *at)
        .map(|(&guid, &(relay, target, _))| (guid, relay, target))
        .collect();
    for (guid, relay, target) in relay_due {
        world.sim.motion_state.relay_arrivals.remove(&guid);
        if world.sim.map.get(guid).is_some() {
            world.start_dbscript(ScriptKind::Relay, relay, guid, target, now);
        }
    }
    // A summon reaching a script-driven point reports to its summoner, not itself.
    let summon_due: Vec<(ObjectGuid, ObjectGuid, u32)> = world
        .sim
        .summons
        .arrivals
        .iter()
        .filter(|(_, (_, _, at))| now >= *at)
        .map(|(&summon, &(summoner, point, _))| (summon, summoner, point))
        .collect();
    for (summon, summoner, point) in summon_due {
        world.sim.summons.arrivals.remove(&summon);
        world.dispatch_script(summoner, |script, ctx| {
            script.summoned_movement_inform(ctx, summon, point);
        });
    }
}

/// Walks `guid` along its `creature_movement` path to the final waypoint and fires a
/// `WAYPOINT_MOTION_TYPE` `on_movement_inform` on arrival (the peon's tree-chop leg).
/// upstream: `MotionMaster::MoveWaypoint` + its `MovementInform`.
pub(crate) fn walk_creature_waypoints(world: &mut MapState, guid: ObjectGuid, now: Instant) {
    let Some(path) = world.sim.paths.waypoint.get(&guid.counter()) else {
        return;
    };
    let Some(&last) = path.last() else {
        return;
    };
    let point = u32::try_from(path.len()).unwrap_or(0);
    world.move_to_point_inform(
        guid,
        (last.x, last.y, last.z),
        crate::scripts::WAYPOINT_MOTION_TYPE,
        point,
        now,
    );
}

/// The path a scripted `MoveWaypoint` / `MovePath` / `MoveLinearWP` of `path_id` walks: with
/// `from_waypoint_path` the shared `waypoint_path` of that id; otherwise path 0 is the creature's
/// default path (`creature_movement`, then `creature_movement_template` 0) and any other id its
/// entry's `creature_movement_template` path. `None` when there is no such (non-empty) path.
///
/// upstream: classic/src/game/MotionGenerators/WaypointMovementGenerator.cpp
/// `WaypointMovementGenerator::LoadPath` (:44-50 — `PATH_NO_PATH` with a non-zero id reads
/// `PATH_FROM_ENTRY`, key `(entry << 8) + pathId`, ids ≥ 0xFF resolving nothing) over
/// classic/src/game/MotionGenerators/WaypointManager.h `GetDefaultPath` / `GetPathFromOrigin`
pub(crate) fn script_path(
    world: &MapState,
    creature: ObjectGuid,
    path_id: u32,
    from_waypoint_path: bool,
) -> Option<Vec<entities::Waypoint>> {
    // `GetEntry()` is the creature's CURRENT entry (an `UpdateEntry` morph changes it), not the
    // one its guid was minted with.
    let entry = match world.sim.map.get(creature) {
        Some(Entity::Creature(c)) => c.entry,
        _ => creature.entry(),
    };
    let path = if from_waypoint_path {
        world.sim.paths.formation.get(&path_id)
    } else if path_id == 0 {
        world
            .sim
            .paths
            .default_path(creature.counter(), entry)
            .map(|(_, _, path)| path)
    } else if path_id < 0xFF {
        world.sim.paths.movement.get(&(entry, path_id))
    } else {
        None
    };
    path.filter(|path| !path.is_empty()).cloned()
}

/// Switches `creature`'s movement generator at runtime: idle parks it, random re-leashes a
/// wander around its current spot (`param` = radius), and waypoint/path/linear-wp stop wandering
/// and walk its path (`param` = path id, `0` = the creature's default path, any other id its
/// entry's `creature_movement_template` path — see [`script_path`]) as a real patrol, so each
/// node's script fires. Used by `ACTION_T_CHANGE_MOVEMENT`; `SCRIPT_COMMAND_MOVEMENT` has its own
/// `MapState::dbscript_movement`. upstream:
/// `MotionMaster::MoveIdle` / `MoveRandomAroundPoint` / `MoveWaypoint` / `MovePath` /
/// `MoveLinearWP`.
pub(crate) fn change_movement_generator(
    world: &mut MapState,
    creature: ObjectGuid,
    movement_type: u32,
    param: u32,
    now: Instant,
) {
    /// `IDLE_MOTION_TYPE`. upstream: MotionMaster.h `MovementGeneratorType`.
    const IDLE: u32 = 0;
    /// `RANDOM_MOTION_TYPE`.
    const RANDOM: u32 = 1;
    /// `WAYPOINT_MOTION_TYPE` / `PATH_MOTION_TYPE` / `LINEAR_WP_MOTION_TYPE` (the path family).
    const WAYPOINT: u32 = 2;
    const LINEAR_WP: u32 = 4;
    match movement_type {
        IDLE => {
            world.sim.wander.units.remove(&creature);
        }
        RANDOM => {
            if let Some(origin) = world.sim.map.get(creature).map(Entity::position) {
                let radius = to_f32_count(param as usize).max(1.0);
                world.sim.wander.units.insert(
                    creature,
                    Wander {
                        origin,
                        radius,
                        next_move_at: now,
                        moves_left: 1,
                        confused: false,
                        walk: true,
                    },
                );
            }
        }
        WAYPOINT..=LINEAR_WP => {
            world.sim.wander.units.remove(&creature);
            if let Some(path) = script_path(world, creature, param, false) {
                start_patrol(world, creature, path, now);
            }
        }
        other => {
            if world
                .sim
                .skip_log
                .ai
                .insert(u8::try_from(other).unwrap_or(u8::MAX))
            {
                tracing::warn!(
                    movement_type = other,
                    "unimplemented EventAI CHANGE_MOVEMENT type skipped (logged once per map)"
                );
            }
        }
    }
}

/// Puts a foreign `creature` back into run mode and restarts its default (per-guid
/// `creature_movement`) waypoint path from the start — the `SetWalk(false)` +
/// `MoveWaypoint(0, …)` an event NPC runs to resume its rounds after a scripted pause. A
/// creature with no waypoint path simply switches to run and holds its ground (nothing to walk).
/// upstream: `Creature::SetWalk(false)` + `MotionMaster::MoveWaypoint(0, …)`.
pub(crate) fn resume_waypoints(world: &mut MapState, creature: ObjectGuid, now: Instant) {
    world.set_creature_ooc_run(creature, true);
    change_movement_generator(
        world,
        creature,
        crate::scripts::WAYPOINT_MOTION_TYPE,
        0,
        now,
    );
}

/// Pushes a [`FleeGenerator`] onto `creature`'s motion master so [`update_motion`] drives
/// the continuous run-away flee (the faithful 0.5–1.5 s repick), suspending whatever mode was
/// active beneath. Idempotent: a creature already fleeing keeps its live generator (a re-armed
/// fear/assist just refreshes the `fleeing_until` clock its caller owns). `SPELL_AURA_PREVENTS_
/// FLEEING` blocks the push entirely. `source` is the fear caster / fled-from victim (the run-away
/// anchor); `None` flees from the nearest threat. upstream: `Unit::SetFleeing` →
/// `MotionMaster::MoveFleeing` / `Creature::DoFleeToGetAssistance` mutating the motion master.
pub(crate) fn push_flee_motion(
    world: &mut MapState,
    creature: ObjectGuid,
    source: Option<ObjectGuid>,
    now: Instant,
) {
    if world
        .sim
        .aura
        .book
        .has_kind(creature, auras::AURA_PREVENTS_FLEEING)
    {
        return;
    }
    // The flee mills around where its source stood when it began — the unit itself for a
    // source-less flee — captured once. upstream: `MotionMaster::MoveFleeing(source ? source :
    // this)` → the `FleeingMovementGenerator` ctor's `source.GetPosition(i_x, i_y, i_z)`.
    let Some(anchor) = source
        .and_then(|guid| world.sim.map.get(guid))
        .or_else(|| world.sim.map.get(creature))
        .map(Entity::position)
    else {
        return;
    };
    if world
        .sim
        .motion_state
        .masters
        .get(&creature)
        .is_some_and(|mm| mm.top_kind() == GeneratorKind::Fleeing)
    {
        return;
    }
    world.sync_and_halt_mover(creature, now);
    let mm = world
        .sim
        .motion_state
        .masters
        .entry(creature)
        .or_insert_with(|| MotionMaster::new(now));
    mm.push(Box::new(FleeGenerator::new(
        source,
        MotionVec3::new(anchor.x, anchor.y, anchor.z),
    )));
}

/// Ends a fear-driven flee: pops the [`FleeGenerator`] (when it is still on top — it may already
/// have finished on its own as the fear faded) and halts the unit where it stands, so a player's
/// client stops running its last flee leg. Idempotent. upstream:
/// `AbstractRandomMovementGenerator::Finalize` (`StopMoving(true)` for a client-controlled unit,
/// `InterruptMoving` otherwise).
pub(crate) fn stop_flee_motion(world: &mut MapState, unit: ObjectGuid) {
    if world
        .sim
        .motion_state
        .masters
        .get(&unit)
        .is_some_and(|mm| mm.top_kind() == GeneratorKind::Fleeing)
    {
        world.sync_and_halt_mover(unit, Instant::now());
        if let Some(mm) = world.sim.motion_state.masters.get_mut(&unit) {
            mm.pop();
        }
    }
}

/// Arms the confused stagger as a [`RandomGenerator`] pushed onto `unit`'s motion master,
/// anchored at a FIXED confuse origin captured once (the M8 no-drift fix). Idempotent: a unit
/// already staggering keeps its live generator + origin. Works for players and creatures alike.
/// upstream: `Unit::SetConfused` → `MotionMaster::MoveConfused` pushing a `ConfusedMovementGenerator`.
pub(crate) fn start_confused_motion(world: &mut MapState, unit: ObjectGuid, now: Instant) {
    if world.sim.confused_origins.contains_key(&unit) {
        return;
    }
    let Some(pos) = world.sim.map.get(unit).map(Entity::position) else {
        return;
    };
    world.sim.confused_origins.insert(unit, pos);
    world.sync_and_halt_mover(unit, now);
    world
        .sim
        .motion_state
        .masters
        .entry(unit)
        .or_insert_with(|| MotionMaster::new(now))
        .push(Box::new(RandomGenerator::confused()));
}

/// Tears down the confused stagger: pops the [`RandomGenerator`] (when it is still on top — it
/// may already have self-finished as the confuse aura faded) and drops the fixed origin.
/// Idempotent. upstream: the motion-master pop after `MoveConfused` ends.
pub(crate) fn stop_confused_motion(world: &mut MapState, unit: ObjectGuid) {
    if world.sim.confused_origins.remove(&unit).is_some()
        && world
            .sim
            .motion_state
            .masters
            .get(&unit)
            .is_some_and(|mm| mm.top_kind() == GeneratorKind::Random)
    {
        world.sync_and_halt_mover(unit, Instant::now());
        if let Some(mm) = world.sim.motion_state.masters.get_mut(&unit) {
            mm.pop();
        }
    }
}

/// A rolled-in replacement (the reference's non-instant `Spawn1Object`).
///
/// On a LOADED grid the member is created there and then, alive and whole: the reference's
/// `Creature::LoadFromDB` builds a fresh creature and adds it to the map, and since nothing saved a
/// respawn time for it, it is not dead. The `SetRespawnDelay`/`SetRespawnTime` that follow only arm
/// its next death. So a placeholder killed at time 0 with a 300 s timer is replaced by its rare at
/// 300 s, not 600 s.
///
/// When the grid it stands in is not resident there is nothing to create: the member is parked
/// under that grid and its return time is recorded, and the grid load creates it — dead with the
/// remainder of the timer running if it has not elapsed, alive if it has. That is the reference's
/// own second branch verbatim: `// for not loaded grid just update respawn time` →
/// `SaveCreatureRespawnTime`, which `Creature::LoadFromDB` reads back at grid load.
///
/// upstream: classic/src/game/Pools/PoolManager.cpp `PoolGroup<Creature>::Spawn1Object` (:446-470)
pub(crate) fn schedule_creature_arrival(world: &mut MapState, counter: u32, now: Instant) {
    let Some(guid) = world.sim.spawns.creature_guids.get(&counter).copied() else {
        return;
    };
    let Some(mut creature) = world.sim.respawn.dormant_creatures.remove(&guid) else {
        return;
    };
    let pair = crate::maps::grid::grid_of(creature.position.x, creature.position.y);
    if !world.sim.grids.is_loaded(pair) {
        let delay = u64::from(creature.respawn_secs.max(1));
        world
            .sim
            .respawn
            .persisted_creature_respawns
            .insert(counter, now + Duration::from_secs(delay));
        world.sim.spawns.pend_creature(pair, creature);
        return;
    }
    // A fresh load: whatever state the parked body was in (it may have lost its last roll as a
    // corpse), the member comes up at full health and power.
    creature.health = creature.max_health;
    creature.mana = creature.max_mana;
    world.return_despawned_creature(creature, now);
}

/// See [`schedule_creature_arrival`]. The gameobject arm has no persisted-respawn table to write
/// into, so a cold grid simply parks the object; the grid load creates it, which is the same end as
/// the reference's `SaveGORespawnTime` once the delay has passed and at worst brings a pool
/// replacement up a respawn delay early on a grid nobody was watching.
pub(crate) fn schedule_gameobject_arrival(world: &mut MapState, counter: u32, now: Instant) {
    let Some(guid) = world.sim.spawns.gameobject_guids.get(&counter).copied() else {
        return;
    };
    let Some(object) = world.sim.respawn.dormant_objects.remove(&guid) else {
        return;
    };
    let delay = u64::from(object.respawn_secs.max(1));
    let pair = crate::maps::grid::grid_of(object.position.x, object.position.y);
    if !world.sim.grids.is_loaded(pair) {
        world.sim.spawns.pend_object(pair, object);
        return;
    }
    world
        .sim
        .respawn
        .respawning_objects
        .push((now + Duration::from_secs(delay), object));
}

/// Handles a creature's death: stop every fight it is part of and schedule its respawn.
/// Halts a creature's in-flight spline where it stands — a corpse must not glide to
/// its chase leg's end. upstream: `Unit::SetDeathState(JUST_DIED)` → `StopMoving`.
pub(crate) fn halt_creature_motion(world: &mut MapState, creature: ObjectGuid) {
    // Only a creature still running a spline needs a stop. A finalized (arrived/idle) mover
    // already holds still, and a spurious stop at its endpoint snaps a client that is still
    // finishing the last leg *forward* into that spot — the "corpse slides fast into a place"
    // death artifact. upstream: `MoveSplineInit::Stop`'s `if (move_spline.Finalized()) return;`.
    if !world
        .sim
        .motion_state
        .masters
        .get(&creature)
        .is_some_and(MotionMaster::has_spline)
    {
        return;
    }
    if let Some(at) = world.sim.map.get(creature).map(Entity::position) {
        // The stop rides the creature's CURRENT interpolated position (the live spline cursor
        // advances it each movement tick) and a fresh per-launch spline id, matching
        // `MoveSplineInit::Stop`'s `real_position = move_spline.ComputePosition()` +
        // `args.splineId = splineCounter++`.
        // A passenger stops at its deck-local position, as a transport move. upstream:
        // `MoveSplineInit::Stop` (`transport->CalculatePassengerOffset(real_position…)`,
        // `SetOpcode(SMSG_MONSTER_MOVE_TRANSPORT)`).
        let deck = world.creature_deck(creature);
        let halt = deck.map_or((at.x, at.y, at.z), |(_, deck)| {
            let local = deck.to_local(crate::motion::move_spline::Location {
                point: MotionVec3::new(at.x, at.y, at.z),
                orientation: at.orientation,
            });
            (local.point.x, local.point.y, local.point.z)
        });
        let (opcode, body) =
            monster_move::stop_body(creature.raw(), halt, update::next_spline_id());
        let Some((opcode, body)) = deck.map_or(Some((opcode, body.clone())), |(transport, _)| {
            monster_move::on_transport(&body, transport.raw())
        }) else {
            return;
        };
        // `MoveSplineInit::Stop` broadcasts with an EMPTY `moverOwner`, exactly like `Launch`.
        for observer in move_audience::who_see_me_move(world, creature, &at, None) {
            world.send_raw(observer, opcode, body.clone());
        }
    }
}

/// `point` (world frame) in `deck`'s local frame. upstream:
/// `GenericTransport::CalculatePassengerOffset`, as `MoveSplineInit::Launch` applies it to every
/// point of a passenger's path.
fn deck_local(deck: &crate::motion::motion_master::DeckPose, point: MotionVec3) -> MotionVec3 {
    deck.to_local(crate::motion::move_spline::Location {
        point,
        orientation: 0.0,
    })
    .point
}

/// Sends a monster-move `body` (its points already in the mover's frame) for `unit`: a plain move,
/// or — for a passenger, `deck` naming its transport — `SMSG_MONSTER_MOVE_TRANSPORT`. Returns
/// whether it went out.
///
/// upstream: classic/src/game/Movement/MoveSplineInit.cpp `MoveSplineInit::Launch` (the
/// `SMSG_MONSTER_MOVE_TRANSPORT` arm, broadcast with an empty `moverOwner`)
fn broadcast_monster_move(
    world: &MapState,
    unit: ObjectGuid,
    at: &Position,
    deck: Option<ObjectGuid>,
    opcode: wire::ServerOpcode,
    body: &[u8],
) -> bool {
    let Some((opcode, body)) = deck.map_or(Some((opcode, body.to_vec())), |transport| {
        monster_move::on_transport(body, transport.raw())
    }) else {
        return false;
    };
    for observer in move_audience::who_see_me_move(world, unit, at, None) {
        world.send_raw(observer, opcode, body.clone());
    }
    true
}

/// The minimum drop before a killed flyer is sent falling: closer than this to the ground and the
/// corpse is already effectively on it, so the fall would be a visual no-op that only costs a
/// packet. upstream: `MotionMaster.cpp`'s anonymous-namespace `g_moveFallMinFallDistance` (0.5f).
const MOVE_FALL_MIN_FALL_DISTANCE: f32 = 0.5;

/// Drops `unit` out of the air onto the ground beneath it: the free-fall spline to every observer
/// plus the matching server-side cursor, under a [`FallGenerator`] that holds the unit until the
/// drop lands. Returns whether a fall was actually started — `false` when no ground height is known
/// under the unit or it is already within [`MOVE_FALL_MIN_FALL_DISTANCE`] of it, which is exactly
/// the `!MoveFall()` arm the caller falls back to standing still on.
///
/// The drop's duration is the free-fall TIME for that elevation
/// ([`crate::motion::util::compute_fall_time`]) — accelerating under gravity and capping at terminal
/// velocity — never `distance / velocity`. The client runs the same curve off the `Falling` spline
/// flag, so any other timing makes the corpse land at a visibly different instant on each side.
///
/// upstream: classic/src/game/MotionGenerators/MotionMaster.cpp `MotionMaster::MoveFall` (:575-596)
pub(crate) fn move_fall(world: &mut MapState, unit: ObjectGuid, now: Instant) -> bool {
    let Some(at) = world.sim.map.get(unit).map(Entity::position) else {
        return false;
    };
    // "use larger distance for vmap height search than in most other cases" — the port's `ground_z`
    // is already the nav/vmap height anchored at the unit's own z. A `None` is upstream's
    // `tz <= INVALID_HEIGHT` bail.
    let Some(ground) = world.ground_z(at.x, at.y, at.z) else {
        return false;
    };
    // Abort too if the ground is very near.
    if (at.z - ground).abs() < MOVE_FALL_MIN_FALL_DISTANCE {
        return false;
    }
    let from = MotionVec3::new(at.x, at.y, at.z);
    let to = MotionVec3::new(at.x, at.y, ground);
    // A passenger falls in its transport's frame: the drop's ends are deck-local on the wire and on
    // the cursor. upstream: `MoveSplineInit::Launch` (`transport->CalculatePassengerOffset`).
    let deck = world.creature_deck(unit);
    let (from, to) = deck.map_or((from, to), |(_, deck)| {
        (deck_local(&deck, from), deck_local(&deck, to))
    });
    let spline = crate::motion::move_spline::MoveSpline::init_fall(from, to);
    let spline = if deck.is_some() {
        spline.on_transport()
    } else {
        spline
    };
    // Non-negative and bounded by the tallest drop in the world; the cast cannot lose sign, and a
    // fractional millisecond is meaningless to the client.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let duration_ms = (spline.duration_s() * 1000.0) as u32;
    let (opcode, body) = monster_move::fall_body(
        unit.raw(),
        update::next_spline_id(),
        duration_ms.max(1),
        &[(from.x, from.y, from.z), (to.x, to.y, to.z)],
    );
    // `MoveSplineInit::Launch` broadcasts with an EMPTY `moverOwner`.
    broadcast_monster_move(
        world,
        unit,
        &at,
        deck.map(|(transport, _)| transport),
        opcode,
        &body,
    );
    let master = world
        .sim
        .motion_state
        .masters
        .entry(unit)
        .or_insert_with(|| MotionMaster::new(now));
    // `SetDeathState(JUST_DIED)` runs `Clear(false, true)` before `MoveFall`, so the fall is the
    // only generator left on the stack.
    master.set_primary(Box::new(FallGenerator));
    master.set_spline(spline, now);
    world.refresh_mover_deck(unit);
    true
}

/// Starts a `MovementType` 3 (`PATH_MOTION_TYPE`) flyer on its path with a [`FixedPathGenerator`]:
/// a wait-free path goes out as ONE cyclic flying spline the client then loops unaided, while a path
/// carrying any wait is flown in pieces with each pause honoured (upstream clears `m_cyclic` the
/// moment a node has a delay).
///
/// upstream: `MotionMaster::Initialize` → `FactorySelector::selectMovementGenerator` picking the
/// `PATH_MOTION_TYPE` factory → `FixedPathMovementGenerator(Creature&)`.
pub(crate) fn start_fixed_path(
    world: &mut MapState,
    guid: ObjectGuid,
    path: &[entities::Waypoint],
    now: Instant,
) {
    // A ring needs two nodes to be a ring; with the launch position prepended that is the three
    // controls the cyclic Catmull-Rom padding needs.
    if path.len() < 2 {
        return;
    }
    let nodes: Vec<WaypointNode> = path
        .iter()
        .map(|wp| WaypointNode {
            pos: MotionVec3::new(wp.x, wp.y, wp.z),
            wait: Duration::from_millis(u64::from(wp.wait_ms)),
            orientation: wp.orientation,
        })
        .collect();
    // `FixedPathMovementGenerator(Creature&)` passes `m_speed = 0`, so `MoveSplineInit::Launch`
    // resolves the unit's own speed; `Move` sets `SetWalk(!hasUnitState(UNIT_STAT_RUNNING))`, which
    // a freshly spawned creature does not carry — so it flies its circuit at walk gait unless the
    // port has it flagged as an out-of-combat runner.
    // No velocity: the leg resolves the creature's own walk/run speed at launch.
    let runs = world.sim.creature_runs_ooc.contains(&guid);
    let speed = UNIT_SPEED;
    world
        .sim
        .motion_state
        .masters
        .entry(guid)
        .or_insert_with(|| MotionMaster::new(now))
        .set_primary(Box::new(FixedPathGenerator::new(nodes, speed, !runs)));
    // The per-node arrival hooks ([`fire_path_arrival`]) read the DB `point` ids and script ids off
    // this row. Only the DELAY-SPLIT arm surfaces arrivals, and that is a known partial: upstream's
    // `AbstractPathMovementGenerator::Update` also fires `MovementInform` on the cyclic arm, walking
    // `m_pathIndex` up to `movespline->currentPathIdx()` each tick. Measured against this classic-db
    // it is inert — all 7 `PATH_MOTION_TYPE` spawns with a `scriptid` also carry a `waittime` (so
    // they are on the delay-split arm), the other 31 have zero `scriptid` rows, and none of the 8
    // templates has a `scriptname` or a movement-inform EventAI row. Recorded in
    // `docs/porting/UPSTREAM_SYNC.md`.
    world.sim.escort.patrols.insert(
        guid,
        Patrol {
            path: path.to_vec(),
            last_reached: 0,
            script_target: ObjectGuid::EMPTY,
            reset_point: world.sim.map.get(guid).map(Entity::position),
        },
    );
}

/// How a scripted `MovePath` flies its path. upstream: `MotionMaster::MovePath`'s `flying`,
/// `speed` and `cyclic` arguments.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ScriptedPath {
    /// Fly the path (`SetFly`, Catmull-Rom) rather than walk it.
    pub(crate) flying: bool,
    /// Loop the path instead of finishing at its last node.
    pub(crate) cyclic: bool,
    /// The script's speed in yd/s; `0` = the unit's own.
    pub(crate) speed: f32,
}

/// Pushes a ONE-SHOT walk over `path` onto `guid`'s motion master, over whatever mode it is in:
/// node by node, each node's `creature_movement*` script and `PATH_MOTION_TYPE` inform firing on
/// arrival, and the generator finishing at the last node so the mode beneath resumes. The patrol
/// it displaces from `escort.patrols` (the arrival hooks' path) is parked in
/// `escort.suspended_patrols` and handed back when the path pops.
///
/// upstream: classic/src/game/MotionGenerators/MotionMaster.cpp `MotionMaster::MovePath(pathId,
/// ...)` → `Mutate(new FixedPathMovementGenerator(..., cyclic))` with `cyclic = false`
pub(crate) fn push_one_shot_path(
    world: &mut MapState,
    guid: ObjectGuid,
    path: &[entities::Waypoint],
    launch: ScriptedPath,
    now: Instant,
) {
    if path.len() < 2 {
        return;
    }
    let nodes: Vec<WaypointNode> = path
        .iter()
        .map(|wp| WaypointNode {
            pos: MotionVec3::new(wp.x, wp.y, wp.z),
            wait: Duration::from_millis(u64::from(wp.wait_ms)),
            orientation: wp.orientation,
        })
        .collect();
    // No velocity: the leg resolves the creature's own walk/run speed at launch.
    let runs = world.sim.creature_runs_ooc.contains(&guid);
    let speed = UNIT_SPEED;
    world
        .sim
        .motion_state
        .masters
        .entry(guid)
        .or_insert_with(|| MotionMaster::new(now))
        .push(Box::new(FixedPathGenerator::scripted(
            nodes,
            if launch.speed > 0.0 {
                launch.speed
            } else {
                speed
            },
            !runs,
            launch.flying,
            launch.cyclic,
        )));
    if let Some(displaced) = world.sim.escort.patrols.insert(
        guid,
        Patrol {
            path: path.to_vec(),
            last_reached: 0,
            script_target: ObjectGuid::EMPTY,
            reset_point: world.sim.map.get(guid).map(Entity::position),
        },
    ) {
        world
            .sim
            .escort
            .suspended_patrols
            .entry(guid)
            .or_insert(displaced);
    }
}

/// How one flying leg is built: the gait, whether the points close into a loop, and the arrival
/// facing. The `MoveSplineInit` settings `FixedPathMovementGenerator::Move` applies before it
/// launches. upstream: `init.SetWalk` / `init.SetCyclic` / `init.SetFacing`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FlightLaunch {
    /// Build speed in yards/second.
    pub(crate) speed: f32,
    /// Walk (vs run) gait for the wire flag.
    pub(crate) walk: bool,
    /// Fly the points as one closed loop rather than an open leg.
    pub(crate) cyclic: bool,
    /// Arrival facing (open legs only — a cyclic launch never carries one).
    pub(crate) facing: Facing,
}

/// Broadcasts one flying path and returns the matching server-side cursor, so the client's
/// animation and the authoritative position stay in lockstep. `from` is the unit's live position,
/// which becomes the spline's entry control.
///
/// A `cyclic` launch flies `points` as one closed loop: the client goes from where it stands into
/// the ring and then loops the ring alone (the `Enter_Cycle` flag erases the entry point after the
/// first lap, and [`crate::motion::move_spline::MoveSpline::update`] does the same server-side).
/// Otherwise it is an ordinary open flying leg that ends on the requested facing.
///
/// No navmesh routing either way: a `PATH_MOTION_TYPE` mover is airborne by construction
/// (`FixedPathMovementGenerator(Creature&)` sets `m_flying = true`, so `Move` takes the `SetFly()`
/// branch and never touches the ground path), and its authored waypoints are already the route.
///
/// upstream: `FixedPathMovementGenerator::Move` (`MovebyPath` + `SetFly` + `SetCyclic` + `Launch`)
/// + `Movement/packet_builder.cpp` (`WriteCommonMonsterMovePart` + `WriteCatmullRomCyclicPath` /
///   `WriteCatmullRomPath`).
pub(crate) fn apply_flight_path(
    world: &mut MapState,
    guid: ObjectGuid,
    from: &crate::entities::Position,
    points: &[MotionVec3],
    leg: FlightLaunch,
) -> Option<crate::motion::move_spline::MoveSpline> {
    // A closed loop needs two nodes plus the entry control; an open leg needs one.
    if points.len() < usize::from(leg.cyclic) + 1 {
        return None;
    }
    let mut controls = Vec::with_capacity(points.len() + 1);
    controls.push(MotionVec3::new(from.x, from.y, from.z));
    controls.extend_from_slice(points);
    // A flyer standing on a transport flies its path in the transport's frame, on the wire and on
    // the cursor. upstream: `MoveSplineInit::Launch` (`transport->CalculatePassengerOffset` per
    // point, `SMSG_MONSTER_MOVE_TRANSPORT`).
    let deck = world.creature_deck(guid);
    if let Some((_, deck)) = deck {
        for control in &mut controls {
            *control = deck_local(&deck, *control);
        }
    }
    let mode = crate::motion::spline::EvaluationMode::CatmullRom;
    let spline = if leg.cyclic {
        crate::motion::move_spline::MoveSpline::init_cyclic(&controls, mode, leg.speed, leg.walk)
    } else {
        crate::motion::move_spline::MoveSpline::init(
            &controls, mode, leg.speed, leg.facing, leg.walk,
        )
    };
    let spline = if deck.is_some() {
        spline.on_transport()
    } else {
        spline
    };
    let duration = update::spline_duration_ms(spline.segment_lengths(), spline.speed());
    let wire_points: Vec<(f32, f32, f32)> = controls
        .get(1..)
        .unwrap_or_default()
        .iter()
        .map(|p| (p.x, p.y, p.z))
        .collect();
    let start = controls
        .first()
        .map_or((from.x, from.y, from.z), |p| (p.x, p.y, p.z));
    let (opcode, body) = if leg.cyclic {
        monster_move::flying_cyclic_body(
            guid.raw(),
            start,
            update::next_spline_id(),
            duration,
            &wire_points,
        )
    } else {
        monster_move::flying_body(
            guid.raw(),
            start,
            update::next_spline_id(),
            duration,
            &wire_points,
        )
    };
    broadcast_monster_move(
        world,
        guid,
        from,
        deck.map(|(transport, _)| transport),
        opcode,
        &body,
    );
    Some(spline)
}

/// Hands ONE observer the cyclic loop `guid` is already part-way round, rebuilt from the mover's
/// live position and the ring rotated to the node it is heading toward — so a client that just
/// gained sight of a flyer joins the circuit where the creature actually is instead of seeing it
/// parked. The server-side cursor is untouched (both sides keep flying the same closed ring at the
/// same speed). No-op unless a cyclic leg is in flight.
///
/// upstream: `AbstractPathMovementGenerator::Initialize`'s cyclic rebuild — `[current position,
/// path[m_pathIndex..], path[..m_pathIndex]]` — which is the same re-issue shape.
pub(crate) fn resend_cyclic_flight(
    world: &MapState,
    observer: ObjectGuid,
    guid: ObjectGuid,
) -> bool {
    let Some(master) = world.sim.motion_state.masters.get(&guid) else {
        return false;
    };
    let (Some(ring), Some(here), Some(speed)) = (
        master.cycle_from_cursor(),
        master.current_location().map(|loc| loc.point),
        master.spline_speed(),
    ) else {
        return false;
    };
    let walk = master.spline_is_walk().unwrap_or(true);
    let mut controls = Vec::with_capacity(ring.len() + 1);
    controls.push(here);
    controls.extend_from_slice(&ring);
    // The master answers in the world frame; a passenger's re-issued loop is deck-local, like its
    // launch. upstream: `MoveSplineInit::Launch` (`SMSG_MONSTER_MOVE_TRANSPORT`).
    let deck = world.creature_deck(guid);
    if let Some((_, deck)) = deck {
        for control in &mut controls {
            *control = deck_local(&deck, *control);
        }
    }
    // The re-issued loop needs the same three controls the launch did.
    if controls.len() < 3 {
        return false;
    }
    let spline = crate::motion::move_spline::MoveSpline::init_cyclic(
        &controls,
        crate::motion::spline::EvaluationMode::CatmullRom,
        speed,
        walk,
    );
    let duration = update::spline_duration_ms(spline.segment_lengths(), spline.speed());
    let points: Vec<(f32, f32, f32)> = controls
        .get(1..)
        .unwrap_or_default()
        .iter()
        .map(|p| (p.x, p.y, p.z))
        .collect();
    let start = controls
        .first()
        .map_or((here.x, here.y, here.z), |p| (p.x, p.y, p.z));
    let (opcode, body) = monster_move::flying_cyclic_body(
        guid.raw(),
        start,
        update::next_spline_id(),
        duration,
        &points,
    );
    let Some((opcode, body)) = deck.map_or(Some((opcode, body.clone())), |(transport, _)| {
        monster_move::on_transport(&body, transport.raw())
    }) else {
        return false;
    };
    world.send_raw(observer, opcode, body);
    true
}

/// Starts a cyclic patrol: the first leg's spline to observers plus the server-side
/// point schedule that keeps the authoritative position and script hooks in step.
/// Each leg sends its own one-shot spline, like the reference — a single cyclic
/// loop packet is not what upstream emits (and the typed crate cannot encode one:
/// it packs every point after the first, where the wire wants full vectors).
///
/// upstream: `WaypointMovementGenerator::Initialize`/`startMove` (one spline per
/// waypoint segment, walk mode).
pub(crate) fn start_patrol(
    world: &mut MapState,
    guid: ObjectGuid,
    path: Vec<entities::Waypoint>,
    now: Instant,
) {
    start_waypoint_walk(world, guid, path, WaypointWrap::Cyclic, now);
}

/// The forced pause a single-node path's only node gets when it authored none. Without it the
/// cursor would re-fire that node's arrival every tick; upstream rewrites the loaded node in place
/// and logs the row as a DB error. upstream: `WaypointMovementGenerator::LoadPath` (:70-83) —
/// "creature %s have only one wp and without any delay. Delay forced to 5 sec!".
const SINGLE_NODE_FORCED_DELAY: Duration = Duration::from_secs(5);

/// Starts a waypoint walk over `path`, leaving the last node per `wrap` (cyclic patrol,
/// there-and-back linear, or a one-shot that finishes).
///
/// The locomotion is a [`WaypointGenerator`] on the unit's [`MotionMaster`]: it walks the single
/// `MoveSpline` node→node so the authoritative position interpolates with the broadcast leg, honours
/// each node's `WaitTime`, fires arrivals the world reads back through [`fire_patrol_arrival`], and
/// suspends cleanly while a Chase is pushed over it on aggro.
///
/// **The first leg targets node 0, not node 1.** Upstream sets `i_currentNode = i_path->begin()`
/// with `m_lastReachedWaypoint = 0` and immediately sends the path to that FIRST node, so the
/// `OnArrived` guard (`m_lastReachedWaypoint == i_currentNode`) passes and node 1's `scriptid` /
/// `MovementInform` fires on the very first lap. Starting at node 1 instead — on the theory that a
/// creature spawns "≈ node 0" — silently skips the first node's arrival hooks for a whole lap, and
/// forever on a one-shot path: 381 `creature_movement` + 127 `creature_movement_template` + 33
/// `waypoint_path` rows in this classic-db carry a `scriptid` on their `point = 1` row.
///
/// upstream: `WaypointMovementGenerator::InitializeWaypointPath` (:92-133) → `SendNextWayPointPath`.
pub(crate) fn start_waypoint_walk(
    world: &mut MapState,
    guid: ObjectGuid,
    path: Vec<entities::Waypoint>,
    wrap: WaypointWrap,
    now: Instant,
) {
    start_waypoint_walk_at(world, guid, path, wrap, None, now);
}

/// [`start_waypoint_walk`] with its cursor moved onto the node whose DB `point` id is
/// `next_point` before the first leg: the walk heads there instead of to the path's first node,
/// and the last reached point reads one before it. `next_point` is taken modulo the node count,
/// and an id the path does not hold leaves the walk starting at its first node.
///
/// upstream: classic/src/game/MotionGenerators/MotionMaster.cpp `MotionMaster::SetNextWaypoint`
/// → classic/src/game/MotionGenerators/WaypointMovementGenerator.cpp
/// `WaypointMovementGenerator<Creature>::SetNextWaypoint` (:587-614)
pub(crate) fn start_waypoint_walk_from(
    world: &mut MapState,
    guid: ObjectGuid,
    path: Vec<entities::Waypoint>,
    wrap: WaypointWrap,
    next_point: u32,
    now: Instant,
) {
    start_waypoint_walk_at(world, guid, path, wrap, Some(next_point), now);
}

fn start_waypoint_walk_at(
    world: &mut MapState,
    guid: ObjectGuid,
    path: Vec<entities::Waypoint>,
    wrap: WaypointWrap,
    next_point: Option<u32>,
    now: Instant,
) {
    if path.is_empty() {
        return;
    }
    // `pointId = uint32(pointId % i_path->size()); i_path->find(pointId)` — the path is keyed by
    // its DB point ids, so the modulo picks an id, not a position.
    let len = u32::try_from(path.len()).unwrap_or(u32::MAX);
    let start = next_point.and_then(|point| {
        let wanted = point % len;
        path.iter()
            .position(|wp| wp.point_id == wanted)
            .map(|index| (index, wanted))
    });
    // `m_lastReachedWaypoint = pointId > 0 ? pointId - 1 : i_path->rbegin()->first`.
    let last_reached = match start {
        Some((_, wanted)) if wanted > 0 => wanted - 1,
        Some(_) => path.last().map_or(0, |wp| wp.point_id),
        None => 0,
    };
    let start_index = start.map_or(0, |(index, _)| index);
    let single = path.len() == 1;
    let nodes: Vec<WaypointNode> = path
        .iter()
        .map(|wp| WaypointNode {
            pos: MotionVec3::new(wp.x, wp.y, wp.z),
            wait: if single && wp.wait_ms == 0 {
                SINGLE_NODE_FORCED_DELAY
            } else {
                Duration::from_millis(u64::from(wp.wait_ms))
            },
            orientation: wp.orientation,
        })
        .collect();
    // No velocity: the leg resolves the creature's own walk/run speed at launch.
    let runs = world.sim.creature_runs_ooc.contains(&guid);
    let speed = UNIT_SPEED;
    world
        .sim
        .motion_state
        .masters
        .entry(guid)
        .or_insert_with(|| MotionMaster::new(now))
        .set_primary(Box::new(WaypointGenerator::new(
            nodes,
            start_index,
            wrap,
            speed,
            !runs,
        )));
    world.sim.escort.patrols.insert(
        guid,
        Patrol {
            path,
            last_reached,
            script_target: ObjectGuid::EMPTY,
            reset_point: world.sim.map.get(guid).map(Entity::position),
        },
    );
}

/// Fires a patroller's arrival hooks for the node it just reached (array index `idx`): the
/// `dbscripts_on_creature_movement` script, the `CreatureScript` `MovementInform`, and the Eluna
/// `CreatureReachWp` event. The [`WaypointGenerator`] on the unit's [`MotionMaster`] owns the
/// locomotion (cursor, per-node `WaitTime`, cyclic wrap) and surfaces the reached index through
/// [`MotionMaster::take_waypoint_arrival`]; [`update_motion`] reads it and calls this BEFORE
/// launching the next leg, matching `OnArrived`'s "hooks then move" ordering. A follower's offset
/// copy carries `point_id == 0`/`script_id == 0` and so stays silent. upstream:
/// `WaypointMovementGenerator::OnArrived` (`ScriptsStart` + `InformAI(WAYPOINT_MOTION_TYPE, id)`).
pub(crate) fn fire_patrol_arrival(world: &mut MapState, guid: ObjectGuid, idx: u32, now: Instant) {
    let Some(patrol) = world.sim.escort.patrols.get_mut(&guid) else {
        return;
    };
    let Some(point) = patrol.path.get(idx as usize).copied() else {
        return;
    };
    // upstream: `m_guid ? GetWorldObject(m_guid) : &creature`.
    let script_target = if patrol.script_target.is_empty() {
        guid
    } else {
        patrol.script_target
    };
    // Record the reached node's DB `point` id for CONDITION_LAST_WAYPOINT (33). upstream:
    // `WaypointMovementGenerator::OnArrived` sets `m_lastReachedWaypoint = node->first`.
    patrol.last_reached = point.point_id;
    // `OnArrived`: "save position and orientation in case of GetResetPosition() call".
    patrol.reset_point = world.sim.map.get(guid).map(Entity::position);
    // upstream Eluna: CREATURE_EVENT_ON_WAYPOINT_REACHED — keyed by entry; the point id is the
    // 0-based node order (the array index).
    #[cfg(feature = "plugins")]
    world
        .sim
        .pending_plugin_events
        .push(PendingPluginEvent::CreatureReachWp {
            entry: guid.entry(),
            guid,
            point: idx,
        });
    if point.script_id != 0 {
        world.start_dbscript(
            ScriptKind::CreatureMovement,
            point.script_id,
            guid,
            script_target,
            now,
        );
    }
    // The point id is the DB `point` value (`WaypointReached(point)`), not the array index.
    if point.point_id != 0 {
        let point_id = point.point_id;
        world.dispatch_script(guid, |script, ctx| {
            script.on_movement_inform(ctx, crate::scripts::WAYPOINT_MOTION_TYPE, point_id);
        });
    }
}

/// Fires a `PATH_MOTION_TYPE` flyer's arrival hooks for the node it just reached (array index
/// `idx`): the `dbscripts_on_creature_movement` script and the `CreatureScript` `MovementInform`.
///
/// Deliberately NOT [`fire_patrol_arrival`], on three counts upstream draws differently for the two
/// generators:
/// * the `MovementInform` `move_type` is `PATH_MOTION_TYPE` (3), not `WAYPOINT_MOTION_TYPE` (2) —
///   `AbstractPathMovementGenerator::MovementInform` passes its own `GetMovementGeneratorType()`;
/// * `CONDITION_LAST_WAYPOINT` reads `MotionMaster::getLastReachedWaypoint`, which scans the stack
///   for a `WAYPOINT_MOTION_TYPE` generator ONLY, so a path mover leaves that condition answering 0;
/// * Eluna's `CREATURE_EVENT_ON_WAYPOINT_REACHED` is hooked in `WaypointMovementGenerator`, so a
///   path mover does not raise it.
///
/// upstream: `classic/src/game/MotionGenerators/PathMovementGenerator.cpp`
/// `AbstractPathMovementGenerator::MovementInform` (:196-225)
pub(crate) fn fire_path_arrival(world: &mut MapState, guid: ObjectGuid, idx: u32, now: Instant) {
    let Some((point, script_target)) = world.sim.escort.patrols.get(&guid).and_then(|patrol| {
        let target = if patrol.script_target.is_empty() {
            guid
        } else {
            patrol.script_target
        };
        patrol.path.get(idx as usize).map(|point| (*point, target))
    }) else {
        return;
    };
    if point.script_id != 0 {
        world.start_dbscript(
            ScriptKind::CreatureMovement,
            point.script_id,
            guid,
            script_target,
            now,
        );
    }
    // upstream reads the node's DB `point` id off the path map key, not the array index.
    if point.point_id != 0 {
        let point_id = point.point_id;
        world.dispatch_script(guid, |script, ctx| {
            script.on_movement_inform(ctx, crate::scripts::PATH_MOTION_TYPE, point_id);
        });
    }
}

/// Halts a creature's in-flight movement where it stands right now: a zero-length monster-move
/// spline the client reads as a stop, plus clearing any pending arrival.
///
/// It stops the MOVEMENT, not the movement generator: a wandering creature keeps its wander, which
/// resumes once whatever stopped it (a stun, a root) lets go. Upstream's `StopMoving` touches only
/// the spline; the generator stack is untouched and `AbstractRandomMovementGenerator::Update` just
/// ticks its timer while the unit cannot move.
///
/// upstream: `Unit::StopMoving` (`movespline` → `ComputePosition()` + `MoveSplineInit::Stop`)
pub(crate) fn stop_creature_movement(world: &mut MapState, unit: ObjectGuid) {
    let had_arrival = world.sim.motion_state.arrivals.remove(&unit).is_some();
    // The stop lands where the unit IS, on its live spline cursor — not where the leg was going.
    // upstream: `MoveSplineInit::Stop`'s `real_position = move_spline.ComputePosition()`.
    if let Some(at) = world
        .sim
        .motion_state
        .masters
        .get(&unit)
        .and_then(|mm| mm.interpolated_transform(Instant::now()))
        && let Some(current) = world.sim.map.get(unit).map(Entity::position)
    {
        world.sim.map.update_position(
            unit,
            Position {
                x: at.point.x,
                y: at.point.y,
                z: at.point.z,
                orientation: at.orientation,
                ..current
            },
        );
        // A passenger halts at a spot of its deck. upstream: `UpdateTransportData` of the stop's
        // `ComputePosition()`.
        if let Some((_, deck)) = world.creature_deck(unit) {
            world.set_passenger_offset(unit, deck.to_local(at));
        }
    }
    // Halt any in-flight leg (a point move so stopped is over; a follow keeps its relationship so
    // it resumes when re-enabled — the `SetFollowMovement(false)` case relies on this). The whole
    // arbiter is dropped only by the explicit stop/teleport/death paths that call `motion.remove`.
    let had_spline = match world.sim.motion_state.masters.get_mut(&unit) {
        Some(mm) => {
            let moving = mm.has_spline();
            mm.clear_spline();
            moving
        }
        None => false,
    };
    // IDEMPOTENT STOP: only broadcast the halt when the unit was ACTUALLY moving. A caller that
    // re-asserts a stop every tick — a Stay-mode bot's `StopMoving` runs ~5x/sec — would otherwise
    // re-send a point-move-to-self spline to every nearby observer on each tick. The client then
    // re-processes "movement" continuously and the model twitches in place: the "bots oscillate like
    // hell while standing still" bug (and needless per-tick packet spam to every observer). When
    // nothing was in motion there is nothing to halt, so send nothing.
    if !(had_arrival || had_spline) {
        return;
    }
    let Some(pos) = world.sim.map.get(unit).map(Entity::position) else {
        return;
    };
    let here = Vector3d {
        x: pos.x,
        y: pos.y,
        z: pos.z,
    };
    // A passenger's stop names its deck-local spot, as a transport move. upstream:
    // `MoveSplineInit::Stop`'s `SMSG_MONSTER_MOVE_TRANSPORT` arm.
    let deck = world.creature_deck(unit);
    let here = deck.map_or(here, |(_, deck)| {
        let local = deck
            .to_local(crate::motion::move_spline::Location {
                point: MotionVec3::new(here.x, here.y, here.z),
                orientation: pos.orientation,
            })
            .point;
        Vector3d {
            x: local.x,
            y: local.y,
            z: local.z,
        }
    });
    let ((opcode, body), _) = update::create_point_move(unit, here, here);
    let Some((opcode, body)) = deck.map_or(Some((opcode, body.clone())), |(transport, _)| {
        monster_move::on_transport(&body, transport.raw())
    }) else {
        return;
    };
    // `StopMoving` runs `MoveSplineInit::Stop`, whose `moverOwner` is empty — so a halted PLAYER
    // (a fear or confuse ending, a mind-controlled body released) is told to stop too. The old
    // `players_near` audience filtered exactly that client out and left it running its last leg.
    for observer in move_audience::who_see_me_move(world, unit, &pos, None) {
        world.send_raw(observer, opcode, body.clone());
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::Instant;

    use super::super::harness::TestMap;
    use super::super::{GeneratorKind, MotionAction, MotionCtx, MotionVec3};
    use super::{SINGLE_NODE_FORCED_DELAY, WaypointWrap, start_waypoint_walk};
    use crate::entities::Waypoint;
    use crate::linking::{self, SpawnCoord};
    use crate::motion::move_spline::Location;
    use shared::ObjectGuid;

    fn node(point_id: u32, x: f32, wait_ms: u32) -> Waypoint {
        Waypoint {
            point_id,
            x,
            y: 0.0,
            z: 0.0,
            orientation: None,
            script_id: 0,
            wait_ms,
        }
    }

    fn ctx_at(now: Instant, x: f32) -> MotionCtx {
        MotionCtx {
            now,
            owner: Location {
                point: MotionVec3::new(x, 0.0, 0.0),
                orientation: 0.0,
            },
            owner_is_player: false,
            owner_speed_rate: 1.0,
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

    /// The destination of the leg the unit's generator wants next, or `None` if it wants no leg.
    fn next_leg(
        map: &mut crate::world::MapState,
        guid: ObjectGuid,
        ctx: &MotionCtx,
    ) -> Option<f32> {
        match map.sim.motion_state.masters.get_mut(&guid)?.decide(ctx) {
            MotionAction::LaunchTo { dest, .. } => Some(dest.x),
            _ => None,
        }
    }

    /// A creature told to ignore the navmesh walks the straight line to its destination, however
    /// far, where an ordinary unrouted leg of that length holds in place. upstream:
    /// classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::calculate` →
    /// `BuildShortcut` when `MMapFactory::IsPathfindingEnabled(map, unit)` refuses a unit whose
    /// `Creature::IsIgnoringMMAP()` is `IGNORED`.
    #[test]
    fn a_creature_ignoring_the_navmesh_walks_the_straight_line() {
        use crate::world::Vector3d;
        let here = Vector3d {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        };
        let dest = Vector3d {
            x: 60.0,
            y: 0.0,
            z: -4.0,
        };
        let request = |ignore_mmap| super::super::LegRequest {
            guid: ObjectGuid::EMPTY,
            from: crate::entities::Position {
                map: 0,
                zone: 0,
                x: 0.0,
                y: 0.0,
                z: 0.0,
                orientation: 0.0,
            },
            here,
            dest,
            speed: 7.0,
            walk: false,
            facing: crate::world::Facing::Tangent,
            cut: None,
            reach_check: None,
            no_route: super::super::NoRouteLeg::ShortStraight,
            shortcut_speed: None,
            ignore_mmap,
            routing: super::super::MoverRouting {
                filter: nav::PathFilter::creature(true, false),
                no_poly_shortcut: false,
                far_start_shortcut: false,
                far_goal_shortcut: false,
            },
            straight_first: None,
            normalize: None,
        };
        let height = terrain::HeightMap::new(std::env::temp_dir(), 0);
        let dbc = dbc::Dbc::empty();
        let terrain = super::super::normalize_z::ResidentTerrain {
            los: nav::LosView::empty(),
            height: &height,
            dbc: &dbc,
        };

        assert!(
            super::super::plan_leg(terrain, &request(false)).is_none(),
            "an unrouted 60 yd leg holds"
        );
        let plan = super::super::plan_leg(terrain, &request(true)).expect("the leg launches");
        assert_eq!(plan.path.len(), 2);
        let end = plan.path.get(1).expect("a two-point leg");
        assert!((end.x - 60.0).abs() < 1e-3 && (end.z + 4.0).abs() < 1e-3);
        assert!(
            !plan.shortcut,
            "a not-using-path leg is no no-route shortcut"
        );
    }

    /// PIN. The patrol seam seeds the generator at node 0, so the first leg a freshly-started
    /// patroller walks is to its FIRST authored waypoint — the one whose `scriptid` upstream fires
    /// on the opening lap. Seeding at node 1 instead skips that node's hooks for a whole lap.
    ///
    /// upstream: `WaypointMovementGenerator::InitializeWaypointPath` → `SendNextWayPointPath`.
    #[tokio::test]
    async fn a_started_patrol_walks_to_its_first_node_not_its_second() {
        let mut fixture = TestMap::new();
        let guid = fixture.spawn_creature(|_| {});
        let now = Instant::now();
        let path = vec![node(1, 10.0, 0), node(2, 20.0, 0), node(3, 30.0, 0)];
        start_waypoint_walk(fixture.map(), guid, path, WaypointWrap::Cyclic, now);

        let ctx = ctx_at(now, 0.0);
        let dest = next_leg(fixture.map(), guid, &ctx).expect("the patrol launches its first leg");
        assert!(
            (dest - 10.0).abs() < 1e-3,
            "the first leg targets node 1 (x=10), not node 2 (x=20); got {dest}"
        );
    }

    /// PIN. A single-node path starts a real walk instead of being dropped on the floor, and its
    /// lone node is given the forced 5 s delay when it authored none — so it becomes a repeating
    /// script heartbeat rather than a per-tick launch storm. 157 `creature_movement` guids and
    /// 22 `creature_movement_template` pairs are single-node paths.
    ///
    /// upstream: `WaypointMovementGenerator::LoadPath` (:70-83) + `SendNextWayPointPath` (:413-414).
    #[tokio::test]
    async fn a_single_node_path_starts_a_walk_and_gets_the_forced_delay() {
        let mut fixture = TestMap::new();
        let guid = fixture.spawn_creature(|_| {});
        let now = Instant::now();
        start_waypoint_walk(
            fixture.map(),
            guid,
            vec![node(1, 10.0, 0)],
            WaypointWrap::Cyclic,
            now,
        );
        assert!(
            fixture.map().sim.escort.patrols.contains_key(&guid),
            "a one-node path is a real path, not a no-op"
        );

        let ctx = ctx_at(now, 0.0);
        assert!(
            next_leg(fixture.map(), guid, &ctx).is_some(),
            "it launches toward its only node"
        );
        // Arriving fires the node, then the forced delay holds it — no immediate relaunch.
        assert!(
            next_leg(fixture.map(), guid, &ctx).is_none(),
            "the forced delay parks it at the node instead of relaunching every tick"
        );
        // Only once the forced 5 s has elapsed does it walk the node again.
        let later = ctx_at(now + SINGLE_NODE_FORCED_DELAY, 10.0);
        assert!(
            next_leg(fixture.map(), guid, &later).is_some(),
            "after the forced delay the lone node is re-walked, re-firing its script"
        );
    }

    /// The x of each of the next `legs` legs the unit's generator wants, driving arrivals through.
    fn leg_run(
        map: &mut crate::world::MapState,
        guid: ObjectGuid,
        ctx: &MotionCtx,
        legs: usize,
    ) -> Vec<f32> {
        (0..legs).filter_map(|_| next_leg(map, guid, ctx)).collect()
    }

    /// PIN. A creature whose `MovementType` is 4 walks its path THERE AND BACK, and — the part that
    /// was simply absent — walks it at all. `MovementType` 4 used to fall through the spawn
    /// dispatch's catch-all arm, so 335 spawns carrying it on their own `creature.MovementType`
    /// (the per-spawn column overrides the template's, which sets 4 on only 9 entries) loaded their
    /// waypoints and then stood still forever.
    ///
    /// upstream: `MotionMaster::Initialize` (:83) dispatching `LINEAR_WP_MOTION_TYPE`.
    #[tokio::test]
    async fn a_movement_type_four_spawn_walks_its_path_there_and_back() {
        let mut fixture = TestMap::new();
        let now = Instant::now();
        let mut creature = crate::entities::Creature::test_dummy();
        creature.movement_type = 4;
        creature.health = 100;
        let guid = creature.guid;
        let map = fixture.map();
        map.sim.paths.waypoint.insert(
            guid.counter(),
            vec![node(1, 10.0, 0), node(2, 20.0, 0), node(3, 30.0, 0)],
        );
        map.place_creature(creature, now);

        assert!(
            map.sim.escort.patrols.contains_key(&guid),
            "MovementType 4 starts a waypoint walk instead of standing still"
        );
        let ctx = ctx_at(now, 0.0);
        assert_eq!(
            leg_run(map, guid, &ctx, 5),
            vec![10.0, 20.0, 30.0, 20.0, 10.0],
            "it bounces off the far end back down the path, rather than wrapping to the start"
        );
    }

    /// PIN. `MovementType` 2 still LOOPS — the linear arm must not have swallowed the cyclic one.
    #[tokio::test]
    async fn a_movement_type_two_spawn_still_loops_its_path() {
        let mut fixture = TestMap::new();
        let now = Instant::now();
        let mut creature = crate::entities::Creature::test_dummy();
        creature.movement_type = 2;
        creature.health = 100;
        let guid = creature.guid;
        let map = fixture.map();
        map.sim.paths.waypoint.insert(
            guid.counter(),
            vec![node(1, 10.0, 0), node(2, 20.0, 0), node(3, 30.0, 0)],
        );
        map.place_creature(creature, now);

        let ctx = ctx_at(now, 0.0);
        assert_eq!(
            leg_run(map, guid, &ctx, 5),
            vec![10.0, 20.0, 30.0, 10.0, 20.0],
            "a cyclic patrol wraps from the last node back to the first"
        );
    }

    /// PIN. A creature whose `MovementType` is 3 (`PATH_MOTION_TYPE`) actually FLIES its path — and
    /// keeps flying it, wrapping at the end. `MovementType` 3 used to fall through the spawn
    /// dispatch's catch-all arm, so 38 spawns carrying it (every Sand/Coral Shark, the Brood of
    /// Nozdormu, the Highperch/Pridewing soarers, the Blackrock Drakes) loaded their 1,610
    /// `creature_movement` rows and then hung motionless in mid-air forever.
    ///
    /// The whole ring is ONE cyclic spline, not a chain of per-node legs: the position advances
    /// smoothly through every node and then round again, and the mover NEVER finalises.
    ///
    /// upstream: `MotionMaster::Initialize` → `FactorySelector::selectMovementGenerator` dispatching
    /// `PATH_MOTION_TYPE` to `FixedPathMovementGenerator(Creature&)` (cyclic, flying)
    #[tokio::test]
    async fn a_movement_type_three_spawn_flies_its_path_and_wraps() {
        let mut fixture = TestMap::new();
        let now = Instant::now();
        let mut creature = crate::entities::Creature::test_dummy();
        creature.movement_type = 3;
        creature.health = 100;
        creature.position.x = 0.0;
        creature.position.y = 0.0;
        creature.position.z = 0.0;
        let guid = creature.guid;
        let map = fixture.map();
        // A 30-yd out-and-back ring; the entry point is the spawn spot at x = 0.
        map.sim.paths.waypoint.insert(
            guid.counter(),
            vec![node(1, 10.0, 0), node(2, 20.0, 0), node(3, 30.0, 0)],
        );
        map.place_creature(creature, now);

        assert_eq!(
            map.sim
                .motion_state
                .masters
                .get(&guid)
                .map(super::MotionMaster::top_kind),
            Some(GeneratorKind::FixedPath),
            "MovementType 3 installs the cyclic fixed-path flyer instead of standing still"
        );

        // Act: the first tick launches the whole ring as one cyclic spline.
        super::update_motion(map, now, false);
        assert!(
            map.sim
                .motion_state
                .masters
                .get(&guid)
                .is_some_and(super::MotionMaster::has_spline),
            "the ring goes out as a single in-flight cyclic spline"
        );

        // Walk gait (2.5 yd/s) over 10 + 10 + 10 out and the 20-yd closing leg back to node 1 =
        // 50 yd, so a lap is 20 s. Sample the position every second for two full laps.
        let mut xs = Vec::new();
        for step in 1..=40 {
            super::update_motion(map, now + Duration::from_secs(step), false);
            xs.push(
                map.sim
                    .map
                    .get(guid)
                    .map(|e| e.position().x)
                    .expect("the flyer is on the map"),
            );
        }

        // Assert: it climbs out through the nodes...
        let at = |secs: usize| xs.get(secs - 1).copied().unwrap_or(f32::NAN);
        assert!(
            (at(4) - 10.0).abs() < 0.5,
            "4 s in it is at node 1 (x=10), got {}",
            at(4)
        );
        assert!(
            (at(8) - 20.0).abs() < 0.5,
            "8 s in it is at node 2 (x=20), got {}",
            at(8)
        );
        assert!(
            (at(12) - 30.0).abs() < 0.5,
            "12 s in it is at node 3 (x=30), got {}",
            at(12)
        );
        // ...then flies the closing leg back down to the ring's first node and WRAPS...
        assert!(
            at(16) < 25.0,
            "16 s in it is on the closing leg heading back, got {}",
            at(16)
        );
        // ...and lap two stays on the ring: the entry point (x = 0) is erased, so it never returns
        // to the spawn spot.
        for (i, x) in xs.iter().enumerate().skip(21) {
            assert!(
                *x > 5.0,
                "lap 2 stays on the ring (x > 5); at {} s it was at {x}",
                i + 1
            );
        }
        // And it is still flying — a cyclic mover never arrives.
        assert!(
            map.sim
                .motion_state
                .masters
                .get(&guid)
                .is_some_and(super::MotionMaster::has_spline),
            "the cyclic spline never finalises"
        );
    }

    /// PIN. A `MovementType` 3 path that carries a WAIT is not a loop: upstream clears `m_cyclic`
    /// the moment any node has a delay, and flies the path in pieces with the pause honoured, then
    /// restarts it. Treating such a path as one uninterrupted cyclic spline would silently drop
    /// every wait and every per-node script hook. 7 of the 38 live `PATH_MOTION_TYPE` spawns (the
    /// Highperch/Pridewing Soarers and a Soaring Razorbeak) carry `waittime` rows, and all 7 carry
    /// a `scriptid` too.
    ///
    /// upstream: `AbstractPathMovementGenerator`'s `WaypointPath` constructor —
    /// `for (auto& data : m_path) if (data.second.delay) { m_cyclic = false; break; }`
    #[tokio::test]
    async fn a_type_three_path_with_a_wait_flies_it_in_pieces_and_pauses() {
        let mut fixture = TestMap::new();
        let now = Instant::now();
        let mut creature = crate::entities::Creature::test_dummy();
        creature.movement_type = 3;
        creature.health = 100;
        creature.position.x = 0.0;
        creature.position.y = 0.0;
        creature.position.z = 0.0;
        let guid = creature.guid;
        let map = fixture.map();
        // Node 2 holds for 10 s; at walk gait (2.5 yd/s) each 10-yd leg takes ~4 s.
        map.sim.paths.waypoint.insert(
            guid.counter(),
            vec![node(1, 10.0, 0), node(2, 20.0, 10_000), node(3, 30.0, 0)],
        );
        map.place_creature(creature, now);

        // Sample the position once a second for half a minute.
        let mut xs = Vec::new();
        for secs in 1..=30 {
            super::update_motion(map, now + Duration::from_secs(secs), false);
            xs.push(
                map.sim
                    .map
                    .get(guid)
                    .map(|e| e.position().x)
                    .expect("the flyer is on the map"),
            );
        }

        // Assert: there is a long stationary stretch AT the waiting node — the 10 s wait honoured.
        // A cyclic (wait-free) flight would sail straight past x = 20 without ever holding.
        let parked = xs.iter().filter(|x| (**x - 20.0).abs() < 0.5).count();
        assert!(
            parked >= 8,
            "the 10 s wait parks it on node 2 (x=20) for most of that time; \
             only {parked} of 30 samples were there. samples: {xs:?}"
        );
        // ...once the wait elapses it flies on and reaches node 3 rather than staying put forever...
        assert!(
            xs.iter().any(|x| (*x - 30.0).abs() < 0.5),
            "past the wait it flies on and reaches node 3 (x=30). samples: {xs:?}"
        );
        // ...and then the path RESTARTS from the top (heading back toward node 1) instead of the
        // generator dying at the end. upstream: the generator returns false, `MovementExpired`
        // empties the stack, and `MotionMaster::Initialize` rebuilds it from node 0.
        let last = *xs.last().expect("30 samples");
        assert!(
            last < 25.0,
            "running off the end restarts the path back toward node 1, got {last}. samples: {xs:?}"
        );
    }

    /// PIN. A `FLAG_FOLLOW` slave is on its master's heel from the initial load, not only after one
    /// of the pair dies and respawns. Upstream fires `LINKING_EVENT_RESPAWN` from
    /// `Creature::LoadFromDB` ("Initial load is handled like respawn"); this port only raised it
    /// from the respawn paths, leaving 386 `creature_linking` + 32 `creature_linking_template`
    /// `FLAG_FOLLOW` rows standing still on their spawn points.
    ///
    /// upstream: `Creature::LoadFromDB` (:1745-1746) → `DoCreatureLinkingEvent` → `SetFollowing`.
    #[tokio::test]
    async fn a_flag_follow_slave_is_following_from_the_initial_load() {
        let mut fixture = TestMap::new();
        let master = fixture.spawn_creature(|c| {
            c.position.x = 0.0;
            c.health = 100;
        });
        let slave = fixture.spawn_creature(|c| {
            c.position.x = 5.0;
            c.health = 100;
        });
        let coord = |x: f32| SpawnCoord {
            x,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        };
        let map = fixture.map();
        map.sim
            .spawns
            .creature_guids
            .insert(master.counter(), master);
        map.sim.spawns.creature_guids.insert(slave.counter(), slave);
        map.sim
            .links
            .store
            .push_link(master.counter(), slave.counter(), linking::flag::FOLLOW);
        map.sim
            .links
            .store
            .push_spawn_coord(master.counter(), coord(0.0));
        map.sim
            .links
            .store
            .push_spawn_coord(slave.counter(), coord(5.0));
        assert_ne!(
            map.sim
                .motion_state
                .masters
                .get(&slave)
                .map(super::MotionMaster::top_kind),
            Some(GeneratorKind::Follow),
            "the slave is not following before the load-time pass runs"
        );

        map.apply_load_time_linked_follow(&[master, slave]);

        assert_eq!(
            map.sim
                .motion_state
                .masters
                .get(&slave)
                .map(super::MotionMaster::top_kind),
            Some(GeneratorKind::Follow),
            "the load-time pass puts the FLAG_FOLLOW slave on its master's heel"
        );
    }

    /// PIN. A dead (spawn-gated) slave is left alone by the load-time follow pass — upstream's
    /// event is guarded by `IsAlive()` on both ends, which is what stops a creature the
    /// `CanSpawn` gate just parked from walking off after its master.
    #[tokio::test]
    async fn the_load_time_follow_pass_skips_a_gated_slave() {
        let mut fixture = TestMap::new();
        let master = fixture.spawn_creature(|c| c.health = 100);
        let slave = fixture.spawn_creature(|c| c.health = 0);
        let coord = |x: f32| SpawnCoord {
            x,
            y: 0.0,
            z: 0.0,
            orientation: 0.0,
        };
        let map = fixture.map();
        map.sim
            .spawns
            .creature_guids
            .insert(master.counter(), master);
        map.sim.spawns.creature_guids.insert(slave.counter(), slave);
        map.sim
            .links
            .store
            .push_link(master.counter(), slave.counter(), linking::flag::FOLLOW);
        map.sim
            .links
            .store
            .push_spawn_coord(master.counter(), coord(0.0));
        map.sim
            .links
            .store
            .push_spawn_coord(slave.counter(), coord(5.0));

        map.apply_load_time_linked_follow(&[master, slave]);

        assert_ne!(
            map.sim
                .motion_state
                .masters
                .get(&slave)
                .map(super::MotionMaster::top_kind),
            Some(GeneratorKind::Follow),
            "a slave the spawn gate parked dead does not start following"
        );
        let _ = MotionVec3::new(0.0, 0.0, 0.0);
    }
}
