//! Core, deterministic bot **travel executor**.
//!
//! Movement to a point — or to a master — is CORE functionality, not a behaviour-tree decision. The
//! BT (or the `follow`/`come` command) only ever *requests* a destination; this module owns the plan
//! and drives it.
//!
//! The failure mode this replaces: when travel was BT-driven, every 200 ms tick made a fresh greedy
//! decision (nearest dock, hop toward, board-if-at-dock, disembark-if-same-map) with no memory of a
//! plan. That oscillated — a follower boarded a boat, was carried across, and immediately re-boarded
//! back — and stranded or froze bots. Here the route is **planned once** into an ordered list of
//! [`Leg`]s, and [`TravelJob::next_action`] advances leg-by-leg with explicit completion criteria, so
//! the same tick always continues the same plan instead of re-deciding it.
//!
//! The module is deliberately decoupled from [`super::MapData`]: the planner and the per-tick advancer
//! operate on plain values (positions, DBC/schedule facts fed in through small query closures), so the
//! whole state machine is unit-testable without a live map. The map layer supplies the environment
//! queries and performs the resulting [`TravelAction`] (issue a move, take a taxi, board/disembark).
//!
//! The live map wiring (per-bot [`BotTravelState`] on [`super::MapData`], the map-thread advance
//! driver `MapState::advance_bot_travel`, and the `PlanEnv`/`TravelAction` bridges onto
//! `taxi_plan`/`linking_docks`/`track_aboard`/`teleport_player`) lives in
//! [`super::bot_travel_exec`]; this module owns the pure, unit-tested planner + leg state machine.

use std::collections::HashMap;

use shared::ObjectGuid;

/// Yard gap under which a leg's on-foot destination counts as reached.
const ARRIVE: f32 = 5.0;
/// Yard gap under which the bot is "standing at" a boarding point (dock / flight master) and may act
/// on it (board a transport, take a taxi). Larger than [`ARRIVE`] because decks and flight-master
/// gossip ranges are generous.
const AT_BOARD: f32 = 12.0;
/// Yard gap under which a bot may act on an instance-entrance portal. Much wider than [`AT_BOARD`]
/// because these triggers sit below or inside geometry (Scholomance's is ~6y under the approach), so a
/// bot walks to the mesh edge and stops a couple of yards short of ANY tight radius — live, followers
/// parked at 12-16y for 34s and never entered. The executor closes this gap with a bounded, ground-
/// snapped step onto the trigger, so a generous radius is what makes entry deterministic rather than a
/// coin flip on where formation follow happened to park the bot.
const AT_PORTAL: f32 = 30.0;

/// Planar (x,y) distance — travel decisions ignore z, which the nav layer resolves on the ground.
fn planar(a: (f32, f32, f32), b: (f32, f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// Where a travel job is headed. A `Point` is resolved once at planning time; a follow job re-aims at
/// the master's live location by re-planning when the master moves far (the caller owns that policy).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TravelTarget {
    /// Destination map (continent / instance id).
    pub map: u32,
    /// Destination world position.
    pub pos: (f32, f32, f32),
}

/// One leg of a computed route, executed in order. Each leg has an explicit completion test so the
/// advancer never re-decides mid-leg.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Leg {
    /// Walk (nav) to a point on the current map, then the leg is done.
    Walk { to: (f32, f32, f32) },
    /// Fly a known taxi route: walk to the boarding flight master at `board`, take off along `route`
    /// (a node id path), and the leg is done once the flight has landed (the bot is no longer on a
    /// taxi and stands near the final node).
    Flight {
        /// The boarding flight master's world position on the current map.
        board: (f32, f32, f32),
        /// The taxi node id path (>= 2 nodes) — the first is the boarding node.
        route: Vec<u32>,
        /// The final node's world position (where the flight lands).
        land: (f32, f32, f32),
    },
    /// Walk to the entrance area-trigger `trigger` at `at` on the current map and step through it into
    /// `exit_map` (a dungeon/raid copy). The trigger performs the transfer; the leg is done once the
    /// bot is on `exit_map`.
    ///
    /// A portal is simply another transport modality — no boat reaches an instance — so it belongs in
    /// the planned route exactly like [`Leg::Transport`], not in a behaviour-tree leaf re-deciding it
    /// every tick.
    Portal {
        /// `areatrigger` id of the instance entrance on the current map.
        trigger: u32,
        /// The trigger's world position on the current map.
        at: (f32, f32, f32),
        /// The instance map the trigger transfers the bot to.
        exit_map: u32,
    },
    /// Board transport `entry` at `board` on the current map, ride it to `exit_map`, and step off at
    /// `exit`. Riding + the cross-map carry are performed by the core transport tick; this leg is done
    /// once the bot has disembarked on `exit_map`.
    Transport {
        /// `gameobject_template.entry` of the boat / zeppelin.
        entry: u32,
        /// The boarding dock on the current map.
        board: (f32, f32, f32),
        /// The continent the transport carries the bot to.
        exit_map: u32,
        /// The arrival dock on `exit_map`.
        exit: (f32, f32, f32),
    },
    /// Use the hearthstone: the cast recalls the bot to its home bind `home` on `home_map`, and the
    /// leg is done once it stands there (a home on another map changes map task, and the bot
    /// re-plans from the inn). upstream: the `PortalNode` `SetPortal(start, homeNode, 8690)` edge of
    /// `TravelNodeMap::getRoute`, taken by `MovementAction::MoveTo2`'s `NODE_TELEPORT` arm.
    Hearth {
        /// The map of the home bind.
        home_map: u32,
        /// The home bind's world position.
        home: (f32, f32, f32),
    },
}

/// What the core layer should do THIS tick to advance the job. The map layer maps these onto its
/// existing primitives (`move_to`, `activate_taxi`, `track_aboard`, `teleport_player`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TravelAction {
    /// Issue a nav move toward this point on the current map.
    MoveTo(f32, f32, f32),
    /// Stand at the flight master and take off along this node route.
    TakeTaxi(Vec<u32>),
    /// Wait — the core is carrying the bot (aboard a transport, or a taxi flight is in progress). No
    /// per-tick action; the transport / taxi tick does the moving.
    Wait,
    /// Board transport `entry` at the dock (the bot and boat are both here).
    Board { entry: u32 },
    /// Step through the instance entrance area-trigger `trigger` (the bot is standing on it).
    EnterPortal { trigger: u32 },
    /// Step off at `(map, pos)` — a cross-map teleport onto the arrival dock, clearing the aboard flag.
    Disembark { map: u32, pos: (f32, f32, f32) },
    /// Use the hearthstone (the executor waits out the cast it starts).
    UseHearthstone,
    /// The whole route is complete — the bot is at its destination.
    Arrived,
    /// The plan can no longer make progress (no leg, or an impossible leg). The caller drops the job.
    Failed,
}

/// A live travel job: the target, the planned legs, and the cursor into them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TravelJob {
    /// Where the job is headed (for replan-on-move decisions by the caller).
    pub target: TravelTarget,
    /// The ordered route.
    pub legs: Vec<Leg>,
    /// Index of the leg currently being executed.
    pub leg: usize,
}

impl TravelJob {
    /// Build a job from a planned route. An empty route yields a job that immediately reports
    /// [`TravelAction::Arrived`] (already there).
    pub(crate) fn new(target: TravelTarget, legs: Vec<Leg>) -> TravelJob {
        TravelJob {
            target,
            legs,
            leg: 0,
        }
    }

    /// The leg currently under execution, if any.
    fn current(&self) -> Option<&Leg> {
        self.legs.get(self.leg)
    }

    /// The leg currently under execution, exposed for the map-thread driver (which reads the active
    /// [`Leg::Transport`]'s board dock to compute the deck offset when a [`TravelAction::Board`] fires).
    pub(crate) fn current_leg(&self) -> Option<&Leg> {
        self.current()
    }

    /// Decide the action for THIS tick and advance the leg cursor when a leg completes.
    ///
    /// Inputs describe the live bot: its `map`, planar-world `pos`, whether it is mid-taxi-flight
    /// (`on_taxi`), and the transport entry it is aboard (`aboard`, `None` when on foot). The advancer
    /// is a pure function of these plus the plan, so a tick always continues the same plan instead of
    /// re-deriving it.
    pub(crate) fn next_action(
        &mut self,
        map: u32,
        pos: (f32, f32, f32),
        on_taxi: bool,
        aboard: Option<u32>,
    ) -> TravelAction {
        // A taxi flight is in progress — the server owns movement until it lands. Never issue anything
        // that would fight the flight spline.
        if on_taxi {
            return TravelAction::Wait;
        }

        loop {
            let Some(leg) = self.current() else {
                return TravelAction::Arrived;
            };
            match leg {
                Leg::Walk { to } => {
                    if planar(pos, *to) <= ARRIVE {
                        self.leg += 1;
                        continue; // leg done — evaluate the next one this same tick
                    }
                    return TravelAction::MoveTo(to.0, to.1, to.2);
                }
                Leg::Flight { board, route, land } => {
                    // Landed near the final node → leg done.
                    if planar(pos, *land) <= AT_BOARD {
                        self.leg += 1;
                        continue;
                    }
                    // At the boarding flight master → take off.
                    if planar(pos, *board) <= AT_BOARD {
                        return TravelAction::TakeTaxi(route.clone());
                    }
                    // Walk to the flight master first.
                    return TravelAction::MoveTo(board.0, board.1, board.2);
                }
                Leg::Portal {
                    trigger,
                    at,
                    exit_map,
                } => {
                    // Through the portal → on the instance map → leg done.
                    if map == *exit_map {
                        self.leg += 1;
                        continue;
                    }
                    // Within portal range → act on it (the executor steps onto the trigger as needed);
                    // else walk closer first.
                    if planar(pos, *at) <= AT_PORTAL {
                        return TravelAction::EnterPortal { trigger: *trigger };
                    }
                    return TravelAction::MoveTo(at.0, at.1, at.2);
                }
                Leg::Transport {
                    entry,
                    board,
                    exit_map,
                    exit,
                } => {
                    // Aboard the WRONG transport: an inconsistent state the plan cannot drive (the
                    // executor only ever boards this leg's own boat, so this means the bot boarded
                    // something else). Fail so the caller drops the job and re-plans, rather than
                    // walking toward the dock forever from a deck it will never leave here.
                    if aboard.is_some() && aboard != Some(*entry) {
                        return TravelAction::Failed;
                    }
                    // Aboard this transport.
                    if aboard == Some(*entry) {
                        // Reached the arrival continent → step off; else keep riding.
                        if map == *exit_map {
                            let (m, p) = (*exit_map, *exit);
                            self.leg += 1; // the transport leg is complete once we disembark
                            return TravelAction::Disembark { map: m, pos: p };
                        }
                        return TravelAction::Wait;
                    }
                    // Already on the far continent on foot (disembarked, or planned mid-crossing) → done.
                    if map == *exit_map {
                        self.leg += 1;
                        continue;
                    }
                    // At the boarding dock → board; else walk to it.
                    if planar(pos, *board) <= AT_BOARD {
                        return TravelAction::Board { entry: *entry };
                    }
                    return TravelAction::MoveTo(board.0, board.1, board.2);
                }
                Leg::Hearth { home_map, home } => {
                    // Recalled → standing at the inn → leg done.
                    if map == *home_map && planar(pos, *home) <= AT_BOARD {
                        self.leg += 1;
                        continue;
                    }
                    return TravelAction::UseHearthstone;
                }
            }
        }
    }
}

/// World position `(x, y, z)`.
type Pos = (f32, f32, f32);
/// `true` if the bot can walk (nav corridor exists) from its position to the given point.
type CanWalk<'a> = &'a dyn Fn(Pos) -> bool;
/// The bot's nearest usable (same-faction) flight-master node position on a map near a point.
type NearestFlightMaster<'a> = &'a dyn Fn(u32, Pos) -> Option<Pos>;
/// A known taxi route `(node path, land position)` between two points on a map, or `None`.
type FlightRoute<'a> = &'a dyn Fn(u32, Pos, Pos) -> Option<(Vec<u32>, Pos)>;
/// Every way off a map from a point on it — see [`PlanEnv::hops`].
type Hops<'a> = &'a dyn Fn(u32, Pos) -> Vec<Hop>;

/// How a [`Hop`] carries the bot off its map.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum HopKind {
    /// Ride boat / zeppelin `entry`, boarding at `board`.
    Transport {
        /// `gameobject_template.entry` of the transport.
        entry: u32,
        /// The boarding dock on the origin map.
        board: Pos,
    },
    /// Step through teleport area-trigger `trigger` standing at `at` — an instance entrance, an
    /// instance's exit back to its continent, or any other cross-map trigger (the Deeprun Tram).
    Trigger {
        /// `areatrigger_teleport` id.
        trigger: u32,
        /// The trigger's world position on the origin map.
        at: Pos,
    },
}

/// One map-to-map edge of the travel graph: from the map it was enumerated on to `to_map`, landing
/// at `arrive`. upstream: a `TravelNodePath` of type `transport` / `areaTrigger` between two
/// `TravelNode`s on different maps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Hop {
    /// The map the hop lands on.
    pub to_map: u32,
    /// What carries the bot.
    pub kind: HopKind,
    /// Where on `to_map` the bot stands once across (the exit dock / the trigger's target).
    pub arrive: Pos,
}

/// The environment facts the planner needs, supplied by the map layer so the planner stays pure and
/// unit-testable. All positions are world `(x, y, z)`; maps are continent / instance ids.
pub(crate) struct PlanEnv<'a> {
    /// `true` if the bot can walk (nav corridor exists) from its position to `to` on the current map.
    pub can_walk: CanWalk<'a>,
    /// The bot's nearest usable (same-faction) flight-master node position on `map`, if any.
    pub nearest_flight_master: NearestFlightMaster<'a>,
    /// A known taxi route `(node path, land position)` from a flight master near `from` to the node
    /// nearest `to`, both on `map`; `None` when the faction has no such route.
    pub flight_route: FlightRoute<'a>,
    /// Every hop off `map` the bot could take from `from`: each faction-reachable transport to each
    /// map it links, and the nearest teleport area-trigger to each map one leads to. How a follower
    /// chains a boat into an instance entrance, or an instance's exit into a boat.
    pub hops: Hops<'a>,
    /// The bot's usable hearthstone home `(map, position)` — alive, carrying a hearthstone that is
    /// off cooldown — or `None`. Only ever the FIRST step of a route, as upstream adds it.
    pub hearth: Option<(u32, Pos)>,
}

/// Beyond this planar gap a same-map destination is reached by flight rather than a single walk — kept
/// at the nav's ~1500y walkable range so anything the walker cannot path in one shot is flown.
const WALK_RANGE: f32 = 1500.0;
/// The most map-to-map hops a route may chain (e.g. instance exit → boat → instance entrance is 3).
const MAX_HOPS: usize = 4;
/// Run speed (yd/s) the route search prices a walk at. upstream: `TravelNodeRoute` costs by
/// `GetSpeed(MOVE_RUN)`.
const ROUTE_RUN_SPEED: f32 = 7.0;
/// Taxi speed (yd/s) the route search prices a flight at, plus a fixed boarding/landing overhead.
const ROUTE_FLIGHT_SPEED: f32 = 32.0;
const ROUTE_FLIGHT_OVERHEAD_S: f32 = 60.0;
/// What a boat / zeppelin hop costs in the route search: on average half a loop of waiting at the
/// dock plus the crossing.
const ROUTE_TRANSPORT_S: f32 = 300.0;
/// What stepping through an area trigger costs in the route search (the load screen).
const ROUTE_TRIGGER_S: f32 = 5.0;
/// What a hearthstone costs in the route search: upstream prices the home-bind portal node at
/// `max(2, 10 - deathCount)` minutes so a bot walks anything it can reach in ten; the port does not
/// keep a per-bot death count on the map, so it is the ten-minute ceiling. upstream:
/// `TravelNodeMap::getRoute` (`childNode->m_g = std::max((uint32)2, (10 - AI_VALUE(uint32, "death
/// count")) * MINUTE)`).
const ROUTE_HEARTH_S: f32 = 600.0;

/// The search's estimate of how long reaching `to` from `from` on one map takes: a run inside the
/// walkable range, a flight beyond it.
fn leg_secs(from: Pos, to: Pos) -> f32 {
    let d = planar(from, to);
    if d <= WALK_RANGE {
        d / ROUTE_RUN_SPEED
    } else {
        d / ROUTE_FLIGHT_SPEED + ROUTE_FLIGHT_OVERHEAD_S
    }
}

/// A partial route in the search: where it has got to, what it cost, and its legs so far.
#[derive(Clone)]
struct Frontier {
    map: u32,
    pos: Pos,
    secs: f32,
    hops: usize,
    legs: Vec<Leg>,
}

/// Plan a route from `(start_map, start_pos)` to `target`, composing walk / flight / transport /
/// area-trigger / hearthstone legs from the environment queries. Returns an empty `Vec` when already
/// at the destination, or a best-effort route; an unreachable target yields a single `Walk` to it
/// (the advancer then moves as far as the mesh allows and the caller times it out) rather than
/// nothing.
///
/// The route is the cheapest chain of map-to-map hops (at most [`MAX_HOPS`]) by estimated travel
/// time — so a follower on Kalimdor reaches a master inside the Deadmines by boat THEN the entrance
/// portal, and one deep in a dungeon leaves by the instance's exit trigger before anything else.
/// Only the legs on the bot's current map are ever driven by this plan: a hop changes map task, and
/// the bot re-plans from where it lands. upstream: `TravelNodeMap::getRoute` (an A* over walk /
/// flight / transport / area-trigger / home-bind portal edges) feeding `MovementAction::MoveTo2`.
pub(crate) fn plan_route(
    start_map: u32,
    start_pos: (f32, f32, f32),
    target: TravelTarget,
    env: &PlanEnv<'_>,
) -> Vec<Leg> {
    if let Some(legs) = search_route(start_map, start_pos, target, env) {
        return legs;
    }
    if target.map == start_map {
        return same_map_legs(start_map, start_pos, target.pos, env, true);
    }
    // No chain of hops reaches the map — best effort: walk toward the target (same-map advancer
    // moves as far as it can; the caller's timeout replans). Keeps the bot from freezing.
    vec![Leg::Walk { to: target.pos }]
}

/// Whether any chain of hops reaches `target_map` from `(start_map, start_pos)`. The cheap question
/// the follow leaf asks before it sets a cross-map target.
pub(crate) fn route_exists(
    start_map: u32,
    start_pos: (f32, f32, f32),
    target_map: u32,
    env: &PlanEnv<'_>,
) -> bool {
    target_map == start_map
        || search_route(
            start_map,
            start_pos,
            TravelTarget {
                map: target_map,
                pos: start_pos,
            },
            env,
        )
        .is_some()
}

/// The cheapest route by estimated seconds, or `None` when no chain of at most [`MAX_HOPS`] hops
/// reaches `target.map`. A uniform-cost search over maps: each map is expanded once, from the
/// cheapest way the search reached it.
fn search_route(
    start_map: u32,
    start_pos: Pos,
    target: TravelTarget,
    env: &PlanEnv<'_>,
) -> Option<Vec<Leg>> {
    let mut open = vec![Frontier {
        map: start_map,
        pos: start_pos,
        secs: 0.0,
        hops: 0,
        legs: Vec::new(),
    }];
    let mut expanded: Vec<u32> = Vec::new();
    let mut best: Option<(f32, Vec<Leg>)> = None;
    // The hearthstone is an edge out of the START only (upstream adds the home-bind portal node
    // while expanding the start stub).
    if let Some((home_map, home)) = env.hearth {
        open.push(Frontier {
            map: home_map,
            pos: home,
            secs: ROUTE_HEARTH_S,
            hops: 1,
            legs: vec![Leg::Hearth { home_map, home }],
        });
    }
    while let Some(index) = cheapest(&open) {
        let node = open.swap_remove(index);
        if best.as_ref().is_some_and(|(secs, _)| node.secs >= *secs) {
            break;
        }
        if node.map == target.map {
            let secs = node.secs + leg_secs(node.pos, target.pos);
            if best.as_ref().is_none_or(|(known, _)| secs < *known) {
                let mut legs = node.legs.clone();
                legs.extend(same_map_legs(
                    node.map,
                    node.pos,
                    target.pos,
                    env,
                    node.map == start_map && node.legs.is_empty(),
                ));
                best = Some((secs, legs));
            }
        }
        if expanded.contains(&node.map) || node.hops >= MAX_HOPS {
            continue;
        }
        expanded.push(node.map);
        let on_start = node.map == start_map && node.legs.is_empty();
        for hop in (env.hops)(node.map, node.pos) {
            if expanded.contains(&hop.to_map) {
                continue;
            }
            let (board, hop_secs, leg) = match hop.kind {
                HopKind::Transport { entry, board } => (
                    board,
                    ROUTE_TRANSPORT_S,
                    Leg::Transport {
                        entry,
                        board,
                        exit_map: hop.to_map,
                        exit: hop.arrive,
                    },
                ),
                HopKind::Trigger { trigger, at } => (
                    at,
                    ROUTE_TRIGGER_S,
                    Leg::Portal {
                        trigger,
                        at,
                        exit_map: hop.to_map,
                    },
                ),
            };
            let mut legs = node.legs.clone();
            let mut approach = same_map_legs(node.map, node.pos, board, env, on_start);
            // The Portal leg walks to the trigger itself and fires once within AT_PORTAL, so a
            // trailing Walk to that same point is redundant — and it is a STRICTER gate (ARRIVE),
            // which strands the bot a few yards short of a doorway it cannot path exactly onto.
            // Live: Scholomance's trigger sits ~6y below the approach, so followers 9y away walked
            // at it forever and never stepped through. Keep any Flight leg that gets the bot to the
            // right region; drop the final walk and let the Portal leg close the gap.
            if matches!(hop.kind, HopKind::Trigger { .. })
                && matches!(approach.last(), Some(Leg::Walk { to }) if *to == board)
            {
                approach.pop();
            }
            legs.extend(approach);
            legs.push(leg);
            open.push(Frontier {
                map: hop.to_map,
                pos: hop.arrive,
                secs: node.secs + leg_secs(node.pos, board) + hop_secs,
                hops: node.hops + 1,
                legs,
            });
        }
    }
    best.map(|(_, legs)| legs)
}

/// The index of the cheapest frontier entry.
fn cheapest(open: &[Frontier]) -> Option<usize> {
    open.iter()
        .enumerate()
        .min_by(|a, b| a.1.secs.total_cmp(&b.1.secs))
        .map(|(index, _)| index)
}

/// The legs to reach `to` from `from` on a single map: a direct walk when close / walkable, otherwise
/// a flight to the nearest node plus a short walk from where it lands. Empty when already there.
/// `on_start` says the bot is standing on this map right now, so the resident-nav walkability probe
/// means something; on a map further down the route the planner assumes the near walk is walkable
/// (those legs are re-planned on arrival anyway).
fn same_map_legs(
    map: u32,
    from: (f32, f32, f32),
    to: (f32, f32, f32),
    env: &PlanEnv<'_>,
    on_start: bool,
) -> Vec<Leg> {
    if planar(from, to) <= ARRIVE {
        return Vec::new();
    }
    // Close enough to walk, or a real nav corridor exists → one walk leg.
    if planar(from, to) <= WALK_RANGE && (!on_start || (env.can_walk)(to)) {
        return vec![Leg::Walk { to }];
    }
    // Too far / unreachable on foot → fly if the faction has a route, then walk the last bit.
    if let Some((route, land)) = (env.flight_route)(map, from, to) {
        let mut legs = Vec::with_capacity(2);
        if let Some(board) = (env.nearest_flight_master)(map, from) {
            legs.push(Leg::Flight { board, route, land });
        }
        // Walk from where the flight lands to the target (only if the land point isn't already there).
        if planar(land, to) > ARRIVE {
            legs.push(Leg::Walk { to });
        }
        return legs;
    }
    // No flight route either — best effort walk (advancer moves to the mesh edge; caller times out).
    vec![Leg::Walk { to }]
}

/// A bot's live job on the map plus the bookkeeping the map-thread advance driver needs. The plan
/// itself never changes once built (that is the whole point — no per-tick re-deciding); these extra
/// fields only decide *when* the caller is allowed to throw the plan away and build a new one (the
/// master moved far, the plan is stale, or one on-foot leg has been stuck too long).
pub(crate) struct ActiveJob {
    /// The planned route + leg cursor.
    pub(crate) job: TravelJob,
    /// Map clock (ms) when this route was planned — a plan older than [`PLAN_TIMEOUT_MS`] is rebuilt
    /// (only while the bot is on foot, never mid-transit).
    pub(crate) planned_at_ms: u64,
    /// The leg index last observed by the driver, so it can tell when a leg completes and reset the
    /// per-leg progress tracking.
    pub(crate) observed_leg: usize,
    /// Map clock (ms) of the last real progress toward the current on-foot leg's target (a leg change
    /// counts as progress). A walk/hop leg that makes NO progress for [`WALK_LEG_TIMEOUT_MS`] is
    /// treated as un-navigable and dropped; a bot still closing the gap (walking or hopping) keeps
    /// resetting this, so long legs don't false-trip. Riding / flying legs never move it.
    pub(crate) progress_ms: u64,
    /// Closest planar-squared distance the bot has been to the current leg's move target, so the driver
    /// can tell real progress (got closer) from thrashing. Reset to `f32::MAX` on a leg change.
    pub(crate) best_dist_sq: f32,
    /// Map clock (ms) before which the next teleport-hop is suppressed — a hop is priced by the time it
    /// would take to run its distance, so hop travel advances at a believable pace (`PlayerBots` `MoveDelay`).
    pub(crate) hop_cooldown_ms: u64,
    /// Map clock (ms) of the last portal fire, so the executor waits out the lock verdict instead of
    /// re-firing every tick ([`PORTAL_REFIRE_MS`]).
    pub(crate) portal_fired_ms: Option<u64>,
}

/// Per-map ownership of every active bot [`TravelJob`], keyed by bot guid — the transport-executor
/// analogue of [`super::TransportState::aboard`]. Only human-mastered followers ever get an entry
/// (the `follow`/`come` leaves set the target); the ~2000 living-world bots never do, so the
/// map-thread advance pass is a cheap no-op for them.
#[derive(Default)]
pub(crate) struct BotTravelState {
    /// One live route per travelling bot.
    pub(crate) jobs: HashMap<ObjectGuid, ActiveJob>,
    /// The teleport trigger each follower should take because it watched its master step through
    /// it: the route planner prefers it over the nearest door to the same map. Set when a master
    /// crosses a teleport trigger within sight of the follower; it lapses after
    /// [`PREFERRED_PORTAL_MS`]. upstream: `ReachAreaTriggerAction`'s `MovePoint` onto the master's own
    /// `atEntry` and the `"last area trigger"` value `AreaTriggerAction` fires.
    pub(crate) preferred_portals: HashMap<ObjectGuid, PreferredPortal>,
    /// The playerbot settings the host hands down (`bot_configure`).
    pub(crate) config: crate::bot_host::BotCoreConfig,
    /// Doors that refused each bot, with the map clock (ms) the refusal lapses at: the planner
    /// routes around them, and a destination only they lead to is not travelled to at all — so a
    /// locked portal is reported once and abandoned instead of re-fired until a leg timeout and then
    /// re-planned straight back into. A refusal that cannot change while the master stays where it
    /// is (level, key, attunement, raid group, bind, rank) holds until the master comes back within
    /// plain-follow range (`bot_clear_travel_target`); a passing one (a full copy, a fight in
    /// progress, the hourly cap) lapses after [`TRANSIENT_REFUSAL_MS`].
    pub(crate) refused: HashMap<ObjectGuid, Vec<RefusedDoor>>,
    /// Map clock (ms) until which taxi planning is suppressed for a bot whose flight master
    /// refused boarding (e.g. not enough money, unvisited node, in combat) so it travels overland
    /// instead of hammering the flight master 5x/sec until the 10-minute leg timeout.
    pub(crate) taxi_refused_until: HashMap<ObjectGuid, u64>,
}

/// A door that refused a bot. See [`BotTravelState::refused`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RefusedDoor {
    /// The `areatrigger_teleport` id.
    pub(crate) trigger: u32,
    /// Map clock (ms) the refusal lapses at (`u64::MAX` = until cleared).
    pub(crate) until_ms: u64,
}

/// How long (ms) a passing refusal (full copy, encounter in progress, hourly instance cap) keeps a
/// bot off that door before it tries again.
pub(crate) const TRANSIENT_REFUSAL_MS: u64 = 300_000;
/// After firing a portal, the bot waits this long (ms) before firing it again — the dungeon lock
/// verdict comes back from the registry asynchronously, and re-firing every tick meanwhile would
/// queue a request (and, on refusal, a notice) per tick.
pub(crate) const PORTAL_REFIRE_MS: u64 = 3_000;

/// A trigger a follower saw its master take. See [`BotTravelState::preferred_portals`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PreferredPortal {
    /// The `areatrigger_teleport` id the master stepped through.
    pub(crate) trigger: u32,
    /// Map clock (ms) after which the preference lapses.
    pub(crate) until_ms: u64,
}

/// How long (ms) a follower keeps preferring the trigger it watched its master take — long enough
/// to walk a sight distance to it and step through, short enough that a stale one never steers a
/// later, unrelated trip.
#[cfg(feature = "playerbots")]
pub(crate) const PREFERRED_PORTAL_MS: u64 = 120_000;

/// A master that has drifted more than this (planar yards) from where the current plan aimed forces a
/// re-plan — but only while the follower is on foot. A smaller gap keeps the existing deterministic
/// plan (the follow leaf re-sets the same target every tick).
pub(crate) const REPLAN_MOVE: f32 = 60.0;
/// A plan older than this (ms) is rebuilt from the bot's live position — a coarse safety net for a
/// route that quietly stopped making progress. Only applied on foot, never mid-flight / aboard.
pub(crate) const PLAN_TIMEOUT_MS: u64 = 90_000;
/// A single on-foot leg stuck this long (ms) with no leg advance is treated as un-navigable: the job
/// is dropped so the follow leaf re-plans from a fresh position next tick. Riding / flying legs are
/// exempt (a boat leg or taxi flight legitimately takes minutes).
pub(crate) const WALK_LEG_TIMEOUT_MS: u64 = 45_000;

#[cfg(test)]
mod tests {
    use super::*;

    /// A boat hop boarding at `board`, landing at `exit` on `to_map`.
    fn boat(entry: u32, board: Pos, to_map: u32, exit: Pos) -> Hop {
        Hop {
            to_map,
            kind: HopKind::Transport { entry, board },
            arrive: exit,
        }
    }

    /// An area-trigger hop standing at `at`, landing at `arrive` on `to_map`.
    fn door(trigger: u32, at: Pos, to_map: u32, arrive: Pos) -> Hop {
        Hop {
            to_map,
            kind: HopKind::Trigger { trigger, at },
            arrive,
        }
    }

    fn tgt(map: u32, x: f32, y: f32) -> TravelTarget {
        TravelTarget {
            map,
            pos: (x, y, 0.0),
        }
    }

    /// An env where everything on the same map is walkable and there are no flights / crossings.
    fn walkable_env() -> PlanEnv<'static> {
        PlanEnv {
            can_walk: &|_| true,
            nearest_flight_master: &|_, _| None,
            flight_route: &|_, _, _| None,
            hops: &|_, _| Vec::new(),
            hearth: None,
        }
    }

    #[test]
    fn already_there_plans_no_legs() {
        let legs = plan_route(0, (10.0, 10.0, 0.0), tgt(0, 12.0, 11.0), &walkable_env());
        assert!(legs.is_empty(), "within arrive radius → no legs");
    }

    #[test]
    fn near_same_map_target_is_a_single_walk() {
        let legs = plan_route(0, (0.0, 0.0, 0.0), tgt(0, 300.0, 0.0), &walkable_env());
        assert_eq!(
            legs,
            vec![Leg::Walk {
                to: (300.0, 0.0, 0.0)
            }]
        );
    }

    #[test]
    fn far_same_map_target_flies_then_walks() {
        // 5000y away — beyond walk range — with a flight route landing 100y short of the target.
        let env = PlanEnv {
            can_walk: &|_| true,
            nearest_flight_master: &|_, _| Some((10.0, 0.0, 0.0)),
            flight_route: &|_, _, _| Some((vec![1, 2], (4900.0, 0.0, 0.0))),
            hops: &|_, _| Vec::new(),
            hearth: None,
        };
        let legs = plan_route(0, (0.0, 0.0, 0.0), tgt(0, 5000.0, 0.0), &env);
        assert_eq!(
            legs,
            vec![
                Leg::Flight {
                    board: (10.0, 0.0, 0.0),
                    route: vec![1, 2],
                    land: (4900.0, 0.0, 0.0),
                },
                Leg::Walk {
                    to: (5000.0, 0.0, 0.0)
                },
            ]
        );
    }

    #[test]
    fn cross_continent_composes_walk_transport_walk() {
        // On map 1, board a transport at a dock, exit on map 0, then walk to the master.
        let env = PlanEnv {
            can_walk: &|_| true,
            nearest_flight_master: &|_, _| None,
            flight_route: &|_, _, _| None,
            hops: &|from, _| {
                if from == 1 {
                    vec![boat(20808, (100.0, 0.0, 0.0), 0, (9000.0, 0.0, 0.0))]
                } else {
                    Vec::new()
                }
            },
            hearth: None,
        };
        // Bot standing AT the dock on map 1 (within ARRIVE); master at (9100,0) on map 0 — 100y from
        // the exit dock.
        let legs = plan_route(1, (98.0, 0.0, 0.0), tgt(0, 9100.0, 0.0), &env);
        assert_eq!(
            legs,
            vec![
                // already within ARRIVE of the board dock (10y) → no pre-walk leg
                Leg::Transport {
                    entry: 20808,
                    board: (100.0, 0.0, 0.0),
                    exit_map: 0,
                    exit: (9000.0, 0.0, 0.0),
                },
                Leg::Walk {
                    to: (9100.0, 0.0, 0.0)
                },
            ]
        );
    }

    #[test]
    fn cross_continent_with_no_crossing_falls_back_to_walk() {
        let legs = plan_route(1, (0.0, 0.0, 0.0), tgt(0, 100.0, 0.0), &walkable_env());
        assert_eq!(
            legs,
            vec![Leg::Walk {
                to: (100.0, 0.0, 0.0)
            }]
        );
    }

    #[test]
    fn advancer_walks_then_arrives() {
        let mut job = TravelJob::new(
            tgt(0, 100.0, 0.0),
            vec![Leg::Walk {
                to: (100.0, 0.0, 0.0),
            }],
        );
        // Far → move toward it.
        assert_eq!(
            job.next_action(0, (0.0, 0.0, 0.0), false, None),
            TravelAction::MoveTo(100.0, 0.0, 0.0)
        );
        // Arrived → the leg completes and the job reports Arrived.
        assert_eq!(
            job.next_action(0, (99.0, 0.0, 0.0), false, None),
            TravelAction::Arrived
        );
    }

    #[test]
    fn advancer_flight_walks_boards_waits_lands() {
        let mut job = TravelJob::new(
            tgt(0, 5000.0, 0.0),
            vec![Leg::Flight {
                board: (10.0, 0.0, 0.0),
                route: vec![1, 2],
                land: (4900.0, 0.0, 0.0),
            }],
        );
        // Far from the flight master → walk to it.
        assert_eq!(
            job.next_action(0, (500.0, 0.0, 0.0), false, None),
            TravelAction::MoveTo(10.0, 0.0, 0.0)
        );
        // At the flight master → take off.
        assert_eq!(
            job.next_action(0, (12.0, 0.0, 0.0), false, None),
            TravelAction::TakeTaxi(vec![1, 2])
        );
        // Mid-flight → wait (server flies it).
        assert_eq!(
            job.next_action(0, (2000.0, 0.0, 0.0), true, None),
            TravelAction::Wait
        );
        // Landed near the final node → leg done → Arrived.
        assert_eq!(
            job.next_action(0, (4901.0, 0.0, 0.0), false, None),
            TravelAction::Arrived
        );
    }

    #[test]
    fn advancer_transport_walks_boards_rides_disembarks() {
        let mut job = TravelJob::new(
            tgt(0, 9000.0, 0.0),
            vec![Leg::Transport {
                entry: 20808,
                board: (100.0, 0.0, 0.0),
                exit_map: 0,
                exit: (9000.0, 0.0, 0.0),
            }],
        );
        // On map 1, far from the dock → walk to it.
        assert_eq!(
            job.next_action(1, (0.0, 0.0, 0.0), false, None),
            TravelAction::MoveTo(100.0, 0.0, 0.0)
        );
        // At the dock, on foot → board.
        assert_eq!(
            job.next_action(1, (105.0, 0.0, 0.0), false, None),
            TravelAction::Board { entry: 20808 }
        );
        // Aboard, still on the origin continent → wait (the core carries it).
        assert_eq!(
            job.next_action(1, (500.0, -200.0, 0.0), false, Some(20808)),
            TravelAction::Wait
        );
        // Aboard, now on the destination continent → step off (cross-map teleport to the exit dock).
        assert_eq!(
            job.next_action(0, (500.0, -200.0, 0.0), false, Some(20808)),
            TravelAction::Disembark {
                map: 0,
                pos: (9000.0, 0.0, 0.0)
            }
        );
        // Disembarked on the far map → the transport leg is done → Arrived (no more legs).
        assert_eq!(
            job.next_action(0, (9000.0, 0.0, 0.0), false, None),
            TravelAction::Arrived
        );
    }

    #[test]
    fn advancer_does_not_reboard_after_disembark() {
        // Regression for the live oscillation: once disembarked (leg advanced past the Transport), a
        // bot standing back near the ORIGIN dock must NOT re-board — the cursor has moved on.
        let mut job = TravelJob::new(
            tgt(0, 9000.0, 0.0),
            vec![
                Leg::Transport {
                    entry: 20808,
                    board: (100.0, 0.0, 0.0),
                    exit_map: 0,
                    exit: (9000.0, 0.0, 0.0),
                },
                Leg::Walk {
                    to: (9000.0, 0.0, 0.0),
                },
            ],
        );
        // Ride + disembark.
        assert_eq!(
            job.next_action(0, (0.0, 0.0, 0.0), false, Some(20808)),
            TravelAction::Disembark {
                map: 0,
                pos: (9000.0, 0.0, 0.0)
            }
        );
        // Now on the far map, walking the final leg — even if physically near a dock, it walks to the
        // target, never re-boards.
        assert_eq!(
            job.next_action(0, (8000.0, 0.0, 0.0), false, None),
            TravelAction::MoveTo(9000.0, 0.0, 0.0)
        );
    }

    #[test]
    fn cross_map_instance_plans_a_walk_then_a_portal() {
        // No transport reaches a dungeon copy, so the route ends at the entrance area-trigger: walk to
        // the portal, step through. Nothing inside the copy is plannable from out here.
        let env = PlanEnv {
            can_walk: &|_| true,
            nearest_flight_master: &|_, _| None,
            flight_route: &|_, _, _| None,
            hops: &|from, _| {
                if from == 0 {
                    vec![door(2567, (200.0, 0.0, 0.0), 289, (190.0, 126.0, 0.0))]
                } else {
                    Vec::new()
                }
            },
            hearth: None,
        };
        let legs = plan_route(0, (0.0, 0.0, 0.0), tgt(289, 190.0, 126.0), &env);
        // Just the Portal leg: it walks to the trigger itself, so no redundant (and stricter) pre-walk.
        assert_eq!(
            legs,
            vec![Leg::Portal {
                trigger: 2567,
                at: (200.0, 0.0, 0.0),
                exit_map: 289,
            }]
        );
    }

    #[test]
    fn a_portal_fires_from_the_band_where_followers_actually_park() {
        // Regression for the live Scholomance failure: followers parked at 12-16y — just outside the
        // 12y transport boarding radius — and never closed the last 2-4y in 34s, because the trigger
        // sits ~6y below the walkable approach. A portal must be actionable from that whole band.
        let mut job = TravelJob::new(
            tgt(289, 190.0, 126.0),
            vec![Leg::Portal {
                trigger: 2567,
                at: (16.0, 0.0, 0.0),
                exit_map: 289,
            }],
        );
        assert_eq!(
            job.next_action(0, (0.0, 0.0, 0.0), false, None),
            TravelAction::EnterPortal { trigger: 2567 }
        );
        // Genuinely far still walks in first.
        let mut far = TravelJob::new(
            tgt(289, 190.0, 126.0),
            vec![Leg::Portal {
                trigger: 2567,
                at: (400.0, 0.0, 0.0),
                exit_map: 289,
            }],
        );
        assert_eq!(
            far.next_action(0, (0.0, 0.0, 0.0), false, None),
            TravelAction::MoveTo(400.0, 0.0, 0.0)
        );
    }

    #[test]
    fn a_portal_fires_from_boarding_range_not_only_on_top_of_it() {
        // Regression for the live Scholomance failure: the trigger sits a few yards below the approach,
        // so a follower could never close to ARRIVE (5y) — but a portal is boardable from AT_BOARD
        // (12y). Standing 9y out must step through, not keep walking.
        let env = PlanEnv {
            can_walk: &|_| true,
            nearest_flight_master: &|_, _| None,
            flight_route: &|_, _, _| None,
            hops: &|from, _| {
                if from == 0 {
                    vec![door(2567, (9.0, 0.0, 0.0), 289, (190.0, 126.0, 0.0))]
                } else {
                    Vec::new()
                }
            },
            hearth: None,
        };
        let legs = plan_route(0, (0.0, 0.0, 0.0), tgt(289, 190.0, 126.0), &env);
        let mut job = TravelJob::new(tgt(289, 190.0, 126.0), legs);
        assert_eq!(
            job.next_action(0, (0.0, 0.0, 0.0), false, None),
            TravelAction::EnterPortal { trigger: 2567 }
        );
    }

    #[test]
    fn advancer_walks_to_the_portal_then_steps_through() {
        let mut job = TravelJob::new(
            tgt(289, 190.0, 126.0),
            vec![Leg::Portal {
                trigger: 2567,
                at: (200.0, 0.0, 0.0),
                exit_map: 289,
            }],
        );
        // Far from the trigger on the parent map → walk to it.
        assert_eq!(
            job.next_action(0, (0.0, 0.0, 0.0), false, None),
            TravelAction::MoveTo(200.0, 0.0, 0.0)
        );
        // Standing on it → step through.
        assert_eq!(
            job.next_action(0, (198.0, 0.0, 0.0), false, None),
            TravelAction::EnterPortal { trigger: 2567 }
        );
        // Now on the instance map → the leg completes and the route is done.
        assert_eq!(
            job.next_action(289, (190.0, 126.0, 0.0), false, None),
            TravelAction::Arrived
        );
    }

    #[test]
    fn advancer_fails_when_aboard_the_wrong_transport() {
        // A bot that somehow boarded a DIFFERENT boat than the plan's cannot make progress on this
        // Transport leg — the advancer reports Failed so the caller drops the job and re-plans.
        let mut job = TravelJob::new(
            tgt(0, 9000.0, 0.0),
            vec![Leg::Transport {
                entry: 20808,
                board: (100.0, 0.0, 0.0),
                exit_map: 0,
                exit: (9000.0, 0.0, 0.0),
            }],
        );
        assert_eq!(
            job.next_action(1, (500.0, 0.0, 0.0), false, Some(176_231)),
            TravelAction::Failed
        );
    }

    #[test]
    fn advancer_waits_during_taxi_regardless_of_leg() {
        let mut job = TravelJob::new(
            tgt(0, 0.0, 0.0),
            vec![Leg::Walk {
                to: (100.0, 0.0, 0.0),
            }],
        );
        assert_eq!(
            job.next_action(0, (0.0, 0.0, 0.0), true, None),
            TravelAction::Wait
        );
    }

    /// An env with the given hop table (`from_map` → its hops) and hearthstone; same-map walking
    /// always succeeds and there are no flights.
    fn hop_env(hops: &dyn Fn(u32, Pos) -> Vec<Hop>, hearth: Option<(u32, Pos)>) -> PlanEnv<'_> {
        PlanEnv {
            can_walk: &|_| true,
            nearest_flight_master: &|_, _| None,
            flight_route: &|_, _, _| None,
            hops,
            hearth,
        }
    }

    #[test]
    fn a_master_inside_an_instance_on_another_continent_is_reached_by_boat_then_the_portal() {
        // Bot on Kalimdor (1); master inside the Deadmines (36), whose entrance is on map 0. No
        // single hop reaches 36 — the route chains the boat into the entrance portal.
        let hops = |from: u32, _: Pos| match from {
            1 => vec![boat(20808, (100.0, 0.0, 0.0), 0, (9000.0, 0.0, 0.0))],
            0 => vec![door(2567, (9500.0, 0.0, 0.0), 36, (10.0, 10.0, 0.0))],
            _ => Vec::new(),
        };
        let env = hop_env(&hops, None);
        let legs = plan_route(1, (0.0, 0.0, 0.0), tgt(36, 50.0, 10.0), &env);
        assert_eq!(
            legs,
            vec![
                Leg::Walk {
                    to: (100.0, 0.0, 0.0)
                },
                Leg::Transport {
                    entry: 20808,
                    board: (100.0, 0.0, 0.0),
                    exit_map: 0,
                    exit: (9000.0, 0.0, 0.0),
                },
                Leg::Portal {
                    trigger: 2567,
                    at: (9500.0, 0.0, 0.0),
                    exit_map: 36,
                },
                Leg::Walk {
                    to: (50.0, 10.0, 0.0)
                },
            ]
        );
        assert!(route_exists(1, (0.0, 0.0, 0.0), 36, &env));
    }

    #[test]
    fn a_bot_inside_an_instance_leaves_by_its_exit_trigger_before_anything_else() {
        // Inside map 36 with the master back outside on map 0, then on map 1 across the sea: the
        // first leg is the instance's own exit trigger, then the boat.
        let hops = |from: u32, _: Pos| match from {
            36 => vec![door(119, (50.0, 0.0, 0.0), 0, (8000.0, 0.0, 0.0))],
            0 => vec![boat(20808, (8100.0, 0.0, 0.0), 1, (0.0, 0.0, 0.0))],
            _ => Vec::new(),
        };
        let env = hop_env(&hops, None);
        let outside = plan_route(36, (0.0, 0.0, 0.0), tgt(0, 8300.0, 0.0), &env);
        assert_eq!(
            outside,
            vec![
                Leg::Portal {
                    trigger: 119,
                    at: (50.0, 0.0, 0.0),
                    exit_map: 0,
                },
                Leg::Walk {
                    to: (8300.0, 0.0, 0.0)
                },
            ]
        );
        let overseas = plan_route(36, (0.0, 0.0, 0.0), tgt(1, 200.0, 0.0), &env);
        assert!(
            matches!(
                overseas.as_slice(),
                [
                    Leg::Portal { trigger: 119, .. },
                    Leg::Walk { .. },
                    Leg::Transport { exit_map: 1, .. },
                    ..
                ]
            ),
            "exit, walk to the dock, boat: {overseas:?}"
        );
    }

    #[test]
    fn a_bot_shut_in_an_instance_with_no_exit_hearths_out() {
        // No exit trigger out of map 33 (as some instances have none) — the hearthstone is the way.
        let hops = |_: u32, _: Pos| Vec::new();
        let env = hop_env(&hops, Some((0, (320.0, 0.0, 0.0))));
        let legs = plan_route(33, (0.0, 0.0, 0.0), tgt(0, 300.0, 0.0), &env);
        assert_eq!(
            legs,
            vec![
                Leg::Hearth {
                    home_map: 0,
                    home: (320.0, 0.0, 0.0),
                },
                Leg::Walk {
                    to: (300.0, 0.0, 0.0)
                },
            ]
        );
        // Without a usable hearthstone there is no route at all.
        let no_stone = hop_env(&hops, None);
        assert!(!route_exists(33, (0.0, 0.0, 0.0), 0, &no_stone));
    }

    #[test]
    fn the_hearthstone_is_taken_only_when_it_beats_the_way_on_foot() {
        // A short walk to the exit trigger beats ten minutes of hearthstone.
        let exit = |from: u32, _: Pos| match from {
            36 => vec![door(119, (50.0, 0.0, 0.0), 0, (300.0, 0.0, 0.0))],
            _ => Vec::new(),
        };
        let env = hop_env(&exit, Some((0, (320.0, 0.0, 0.0))));
        let legs = plan_route(36, (0.0, 0.0, 0.0), tgt(0, 310.0, 0.0), &env);
        assert!(
            matches!(legs.first(), Some(Leg::Portal { trigger: 119, .. })),
            "{legs:?}"
        );
        // A boat plus a 20 000-yard trek loses to a hearth that lands next to the master.
        let boat_only = |from: u32, _: Pos| match from {
            1 => vec![boat(20808, (1400.0, 0.0, 0.0), 0, (0.0, 0.0, 0.0))],
            _ => Vec::new(),
        };
        let env = hop_env(&boat_only, Some((0, (19_900.0, 0.0, 0.0))));
        let legs = plan_route(1, (0.0, 0.0, 0.0), tgt(0, 20_000.0, 0.0), &env);
        assert!(matches!(legs.first(), Some(Leg::Hearth { .. })), "{legs:?}");
    }

    #[test]
    fn an_unreachable_map_has_no_route() {
        let hops = |from: u32, _: Pos| match from {
            1 => vec![boat(20808, (100.0, 0.0, 0.0), 0, (9000.0, 0.0, 0.0))],
            _ => Vec::new(),
        };
        let env = hop_env(&hops, None);
        assert!(!route_exists(1, (0.0, 0.0, 0.0), 530, &env));
        assert!(route_exists(1, (0.0, 0.0, 0.0), 0, &env));
        assert!(route_exists(1, (0.0, 0.0, 0.0), 1, &env), "its own map");
    }

    #[test]
    fn advancer_hearths_until_it_stands_at_home() {
        let mut job = TravelJob::new(
            tgt(0, 300.0, 0.0),
            vec![
                Leg::Hearth {
                    home_map: 0,
                    home: (320.0, 0.0, 0.0),
                },
                Leg::Walk {
                    to: (300.0, 0.0, 0.0),
                },
            ],
        );
        // Still in the instance → keep using the stone (the executor waits out the cast).
        assert_eq!(
            job.next_action(33, (0.0, 0.0, 0.0), false, None),
            TravelAction::UseHearthstone
        );
        // Recalled to the inn → on to the walk.
        assert_eq!(
            job.next_action(0, (321.0, 0.0, 0.0), false, None),
            TravelAction::MoveTo(300.0, 0.0, 0.0)
        );
    }
}
