//! Taxi-flight state and routing helpers, relocated verbatim from [`super`](super).
//!
//! One player's in-progress taxi flight, the transport passenger deck-offset record, and the
//! taximask/route free fns (known-node test, nearest team node, and the Dijkstra route over the
//! flight network). The map-coupled taxi *operations* (the packet handlers, leg advancement) stay on
//! `MapState`. Byte-identical moves — bodies, doc comments, and `upstream:` tags are carried
//! unchanged; cross-accessed fields widened to `pub(crate)`.

use std::collections::HashMap;

use dbc::{Dbc, TaxiWaypoint};
use tokio::time::Instant;

use shared::ObjectGuid;

use super::MapState;
use crate::entities::{self, Entity};
use crate::taxi::{self, TaxiRoute};
use crate::update;

/// One player's taxi ride, tracked the way upstream's `Taxi::Tracker` does: a chain of routes laid
/// out as **one continuous spline** for the game level the rider is on.
///
/// The rider is never parked at an intermediate node — the junctions were trimmed away when the
/// spline was built, so a multi-hop flight is a single uninterrupted arc. What the tick does is
/// follow the rider's progress *along* that arc: [`arrivals`](Self::arrivals) says when each
/// waypoint is reached, which is what keeps the server-side position honest, retires each route as
/// its last waypoint goes by, and gives a disconnect a mid-leg resume marker to persist.
///
/// upstream: classic/src/game/Entities/Taxi.h `Taxi::Tracker`
#[derive(Debug)]
pub(crate) struct TaxiFlight {
    /// The routes still to fly, the one being flown first. upstream: `Tracker::m_routes`.
    pub(crate) routes: Vec<TaxiRoute>,
    /// This game level's continuous spline across every remaining route. upstream:
    /// `Tracker::GetMap()` (the front map of the atlas).
    pub(crate) spline: Vec<TaxiWaypoint>,
    /// Milliseconds after launch at which each `spline` entry is reached — same index space, same
    /// length. Derived from the very spline arc-length the client is flying, so the server's idea
    /// of where the rider is matches what the client renders.
    pub(crate) arrivals: Vec<u32>,
    /// Index into `spline` of the last waypoint the rider passed. upstream: `m_locationIndex`.
    pub(crate) location_index: usize,
    /// When the current spline was launched.
    pub(crate) launched: Instant,
}

impl TaxiFlight {
    /// The route being flown right now. upstream: `Tracker::GetRoute`.
    pub(crate) fn route(&self) -> Option<TaxiRoute> {
        self.routes.first().copied()
    }

    /// The waypoint the rider was last seen at. upstream: `Tracker::GetCurrentWaypoint`.
    pub(crate) fn waypoint(&self) -> Option<TaxiWaypoint> {
        self.spline.get(self.location_index).copied()
    }

    /// The `character.taxi_path` cell for this ride as it stands, or `None` when there is nothing
    /// worth resuming. `long_persistence` is the `LongFlightPathsPersistence` setting.
    /// upstream: `Taxi::Tracker::Save`
    pub(crate) fn save(&self, long_persistence: bool) -> Option<String> {
        let resume_node = self.waypoint()?.index;
        taxi::save_flight(&self.routes, resume_node, long_persistence)
    }
}

/// Whether the taximask knows `node` (1-based ids; bit = id − 1).
/// upstream: `Player::IsTaximaskNodeKnown`.
pub(crate) fn taxi_known(taximask: &[u32; 8], node: u32) -> bool {
    if node == 0 {
        return false;
    }
    let bit = node - 1;
    taximask
        .get(usize::try_from(bit / 32).unwrap_or(usize::MAX))
        .is_some_and(|word| word & (1 << (bit % 32)) != 0)
}

/// Whether `player` currently rides the taxi-path override. A cheater sees every node on the flight
/// map and boards any of them without the character learning a single one — the persisted taximask
/// stays untouched either way.
///
/// This is a single session-scoped predicate, not a config OR: the realm-wide `AllFlightPaths`
/// setting is upstream's *seed* for the flag at login, not a separate override, so `.taxicheat off`
/// turns it back off for that session exactly as it does upstream. The set is populated on entry
/// (from the world registry, which carries the flag across a map change) and by `.taxicheat`.
///
/// upstream: classic/src/game/Entities/Player.h `Player::isTaxiCheater` (:949) +
/// classic/src/game/Entities/CharacterHandler.cpp's `CONFIG_BOOL_ALL_TAXI_PATHS` login arm (:921)
pub(crate) fn taxi_cheater(world: &MapState, player: ObjectGuid) -> bool {
    world.sim.gm.taxi_cheat.contains(&player)
}

/// The taximask a cheater's flight map is drawn from: every walk-up node in the flight network,
/// computed once per map and memoized. upstream: `PlayerTaxi::AppendTaximaskTo(data, all)`'s `all`
/// arm, which streams `sTaxiNodesMask` instead of the character's `m_taximask`.
pub(crate) fn taxi_network_mask(world: &MapState) -> [u32; 8] {
    /// `SPELL_EFFECT_SEND_TAXI`. upstream: classic/src/game/Server/DBCStores.cpp `LoadDBCStores`.
    const EFFECT_SEND_TAXI: i32 = 123;
    *world.sim.transport.taxi_network_mask.get_or_init(|| {
        let spell_paths: std::collections::HashSet<u32> = world
            .sim
            .spell_store
            .all()
            .flat_map(|spell| {
                spell
                    .effect
                    .iter()
                    .zip(spell.misc_value.iter())
                    .filter(|(effect, _)| **effect == EFFECT_SEND_TAXI)
                    .map(|(_, misc)| misc.unsigned_abs())
            })
            .collect();
        world
            .sim
            .dbc
            .taxi_network_mask(|path| spell_paths.contains(&path))
    })
}

/// A passenger's deck-local offset on a big transport, from its `ONTRANSPORT` movement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AboardOffset {
    /// The transport's entry (the `MO_TRANSPORT` guid counter).
    pub(crate) entry: u32,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) z: f32,
    pub(crate) orientation: f32,
}

/// The team taxi node nearest `(x, y, z)` on map `map`, or `None` if the map has no team node.
/// upstream: `ObjectMgr::GetNearestTaxiNode`.
pub(crate) fn nearest_taxi_node(
    dbc: &Dbc,
    alliance: bool,
    map: u32,
    x: f32,
    y: f32,
    z: f32,
) -> Option<u32> {
    nearest_taxi_node_excluding(dbc, alliance, map, x, y, z, None)
}

/// Same as [`nearest_taxi_node`], optionally skipping `exclude` (e.g. Thunder Bluff when picking a
/// destination node across Mulgore's impassable mountain wall).
pub(crate) fn nearest_taxi_node_excluding(
    dbc: &Dbc,
    alliance: bool,
    map: u32,
    x: f32,
    y: f32,
    z: f32,
    exclude: Option<u32>,
) -> Option<u32> {
    dbc.team_taxi_nodes(alliance)
        .into_iter()
        .filter(|&(node, _)| Some(node) != exclude)
        .filter_map(|(node, _)| dbc.taxi_node_position(node).map(|pos| (node, pos)))
        .filter(|(_, (node_map, ..))| *node_map == map)
        .map(|(node, (_, nx, ny, nz))| {
            let (dx, dy, dz) = (nx - x, ny - y, nz - z);
            (dx.mul_add(dx, dy.mul_add(dy, dz * dz)), node)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, node)| node)
}

/// Nearest team taxi node on `map` that the player has *already discovered* (`taxi_known`),
/// optionally skipping `exclude`. Used when choosing a landing node so an undiscovered node near
/// the destination never hides a discovered flight point the bot can actually fly to.
#[expect(
    clippy::too_many_arguments,
    reason = "matches nearest_taxi_node_excluding plus the player's taximask"
)]
pub(crate) fn nearest_known_taxi_node_excluding(
    dbc: &Dbc,
    taximask: &[u32; 8],
    alliance: bool,
    map: u32,
    x: f32,
    y: f32,
    z: f32,
    exclude: Option<u32>,
) -> Option<u32> {
    dbc.team_taxi_nodes(alliance)
        .into_iter()
        .filter(|&(node, _)| Some(node) != exclude && taxi_known(taximask, node))
        .filter_map(|(node, _)| dbc.taxi_node_position(node).map(|pos| (node, pos)))
        .filter(|(_, (node_map, ..))| *node_map == map)
        .map(|(node, (_, nx, ny, nz))| {
            let (dx, dy, dz) = (nx - x, ny - y, nz - z);
            (dx.mul_add(dx, dy.mul_add(dy, dz * dz)), node)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, node)| node)
}

/// The cheapest chain of *known* taxi nodes from `start` to `dest` over the flight network, or
/// `None` when unreachable with the bot's discovered nodes. Dijkstra over `Dbc::taxi_edges`,
/// restricted to nodes the bot has visited. upstream: `Player::ActivateTaxiPathTo`'s route lookup.
pub(crate) fn taxi_route(
    dbc: &Dbc,
    taximask: &[u32; 8],
    start: u32,
    dest: u32,
) -> Option<Vec<u32>> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    if start == dest {
        return Some(vec![start]);
    }
    let mut adjacency: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
    for (from, to, cost) in dbc.taxi_edges() {
        if taxi_known(taximask, from) && taxi_known(taximask, to) {
            adjacency.entry(from).or_default().push((to, cost));
        }
    }
    let mut best: HashMap<u32, u32> = HashMap::from([(start, 0)]);
    let mut prev: HashMap<u32, u32> = HashMap::new();
    let mut heap = BinaryHeap::from([Reverse((0u32, start))]);
    while let Some(Reverse((distance, node))) = heap.pop() {
        if node == dest {
            break;
        }
        if distance > best.get(&node).copied().unwrap_or(u32::MAX) {
            continue;
        }
        for &(next, cost) in adjacency.get(&node).map_or(&[][..], Vec::as_slice) {
            let candidate = distance.saturating_add(cost);
            if candidate < best.get(&next).copied().unwrap_or(u32::MAX) {
                best.insert(next, candidate);
                prev.insert(next, node);
                heap.push(Reverse((candidate, next)));
            }
        }
    }
    best.get(&dest)?;
    let mut path = vec![dest];
    let mut cursor = dest;
    while cursor != start {
        cursor = *prev.get(&cursor)?;
        path.push(cursor);
    }
    path.reverse();
    Some(path)
}

/// The taxi node a flight master serves for the asking player's team: the nearest
/// team-usable node to the npc. upstream: `ObjectMgr::GetNearestTaxiNode`.
pub(crate) fn taxi_node_of(
    world: &MapState,
    npc: ObjectGuid,
    player_guid: ObjectGuid,
) -> Option<u32> {
    /// `UNIT_NPC_FLAG_FLIGHTMASTER`. upstream: Unit.h `NPCFlags`.
    const FLIGHTMASTER: u32 = 0x08;
    let alliance = match world.sim.map.get(player_guid) {
        Some(Entity::Player(player)) => matches!(player.race, 1 | 3 | 4 | 7),
        _ => return None,
    };
    let Some(Entity::Creature(creature)) = world.sim.map.get(npc) else {
        return None;
    };
    if creature.npc_flags & FLIGHTMASTER == 0 {
        return None;
    }
    let at = creature.position;
    world
        .sim
        .dbc
        .nearest_taxi_node(world.sim.map_id, at.x, at.y, at.z, alliance)
}

/// Learns the flight master's node on first contact: the taximask bit, the "new
/// flight path" toast, and the status flip. Returns whether it was newly learned.
/// Also called from gossip hello — that is how taxi npcs with menus teach their node.
///
/// upstream: `WorldSession::SendLearnNewTaxiNode` (+ the `HandleGossipHelloOpcode`
/// `IsTaxi()` arm).
pub(crate) fn taxi_learn_node(
    world: &mut MapState,
    player_guid: ObjectGuid,
    npc: ObjectGuid,
) -> bool {
    let Some(node) = taxi_node_of(world, npc, player_guid) else {
        return false;
    };
    let Some(Entity::Player(player)) = world.sim.map.get_mut(player_guid) else {
        return false;
    };
    if taxi_known(&player.taximask, node) {
        return false;
    }
    if let Some(word) = player
        .taximask
        .get_mut(usize::try_from((node - 1) / 32).unwrap_or(0))
    {
        *word |= 1 << ((node - 1) % 32);
    }
    let mask = *player.taximask;
    let (pool, counter) = (world.sim.pool.clone(), player_guid.counter());
    crate::persist::submit(u64::from(counter), async move {
        if let Err(err) = entities::save_taximask(&pool, counter, &mask).await {
            tracing::error!(counter, ?err, "could not persist taximask");
        }
    });
    let (opcode, body) = wire::server::taxi::new_taxi_path();
    world.send_raw(player_guid, opcode, body);
    let (opcode, body) = wire::server::taxi::taxi_node_status(npc.raw(), true);
    world.send_raw(player_guid, opcode, body);
    tracing::info!(?player_guid, node, "flight path learned");
    true
}

/// `CMSG_TAXINODE_STATUS_QUERY`: tells the client whether the player knows the node
/// this flight master serves (the green/yellow exclamation over the npc).
///
/// upstream: `WorldSession::SendTaxiStatus`.
pub(crate) fn taxi_node_status(world: &mut MapState, player_guid: ObjectGuid, npc: ObjectGuid) {
    let Some(node) = taxi_node_of(world, npc, player_guid) else {
        return;
    };
    let known =
        world.sim.map.get(player_guid).is_some_and(
            |entity| matches!(entity, Entity::Player(p) if taxi_known(&p.taximask, node)),
        );
    let (opcode, body) = wire::server::taxi::taxi_node_status(npc.raw(), known);
    world.send_raw(player_guid, opcode, body);
}

/// `CMSG_TAXIQUERYAVAILABLENODES`: the first contact learns the node
/// (`SMSG_NEW_TAXI_PATH` + status), later contacts open the flight map.
///
/// upstream: `WorldSession::HandleTaxiQueryAvailableNodes` →
/// `SendLearnNewTaxiNode` / `SendTaxiMenu`.
pub(crate) fn taxi_query_nodes(world: &mut MapState, player_guid: ObjectGuid, npc: ObjectGuid) {
    // upstream: `HandleTaxiQueryAvailableNodes`'s
    // `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_FLIGHTMASTER)`
    if !world.npc_if_can_interact(player_guid, npc, super::npcflag::FLIGHTMASTER) {
        return;
    }
    if taxi_learn_node(world, player_guid, npc) {
        return;
    }
    let Some(node) = taxi_node_of(world, npc, player_guid) else {
        return;
    };
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    // A taxi cheater is shown the whole flight network; everyone else only what they discovered.
    // upstream: `AppendTaximaskTo(data, GetPlayer()->isTaxiCheater())`.
    let mask = if taxi_cheater(world, player_guid) {
        taxi_network_mask(world)
    } else {
        *player.taximask
    };
    let (opcode, body) = wire::server::taxi::show_taxi_nodes(npc.raw(), node, &mask);
    world.send_raw(player_guid, opcode, body);
}

/// `UNIT_FLAG_CLIENT_CONTROL_LOST | UNIT_FLAG_TAXI_FLIGHT`, the unit flags a taxi rider carries
/// for the whole flight. upstream: classic/src/game/Entities/Unit.h `UnitFlags`.
const TAXI_FLIGHT_UNIT_FLAGS: u32 = 0x0000_0004 | 0x0010_0000;

/// Boarding: the controlling client loses control of the rider, and the rider raises
/// `UNIT_FLAG_CLIENT_CONTROL_LOST | UNIT_FLAG_TAXI_FLIGHT`.
///
/// upstream: classic/src/game/MotionGenerators/PathMovementGenerator.cpp
/// `TaxiMovementGenerator::Initialize`
fn take_taxi_flight_control(world: &mut MapState, rider: ObjectGuid) {
    if let Some(controller) = world.client_controlling(rider) {
        world.send_client_control(controller, rider, false);
    }
    world.set_unit_flag_bit(rider, TAXI_FLIGHT_UNIT_FLAGS, true);
}

/// Landing: the rider lowers `UNIT_FLAG_CLIENT_CONTROL_LOST | UNIT_FLAG_TAXI_FLIGHT`, and the
/// client that now controls it gets control back.
///
/// upstream: classic/src/game/MotionGenerators/PathMovementGenerator.cpp
/// `TaxiMovementGenerator::Finalize`
pub(crate) fn return_taxi_flight_control(world: &mut MapState, rider: ObjectGuid) {
    world.set_unit_flag_bit(rider, TAXI_FLIGHT_UNIT_FLAGS, false);
    if let Some(controller) = world.client_controlling(rider) {
        world.send_client_control(controller, rider, true);
    }
}

/// Mounts the rider and launches the ride's continuous spline — shared by activation (fare already
/// charged) and the post-disconnect resume.
///
/// `routes` is the already-trimmed chain and `resume_node` the waypoint index of the first route to
/// pick up from (`0` for a fresh flight). The whole chain becomes one spline per game level and the
/// first of those is launched here; a chain with nothing flyable on this map simply does not board.
///
/// upstream: classic/src/game/MotionGenerators/PathMovementGenerator.cpp
/// `TaxiMovementGenerator::Resume` → `Move` (the single `MoveSplineInit` over
/// `GetTaxiPathSpline()` from `GetTaxiPathSplineOffset()`), with
/// classic/src/game/Entities/Player.cpp `Player::OnTaxiFlightSplineStart`'s mount.
pub(crate) fn begin_taxi_flight(
    world: &mut MapState,
    player_guid: ObjectGuid,
    routes: &[TaxiRoute],
    resume_node: u32,
    mount_display: u32,
) {
    if routes.is_empty() {
        return;
    }
    let prepared = taxi::prepare(&world.sim.dbc, routes, resume_node, |map| {
        world.sim.dbc.map_instance_type(map).is_some()
    });
    // Only this game level's spline is flown: the port has no cross-continent taxi hand-off, so a
    // chain that leaves this map ends where the map's waypoints do.
    let spline = prepared.atlas.into_iter().next().unwrap_or_default();
    // Upstream asserts a finished map spline is longer than two waypoints; a chain that cannot
    // produce one is simply not boarded rather than crashing the map.
    if spline.len() < 2 || prepared.resume_index >= spline.len() {
        tracing::warn!(
            ?player_guid,
            waypoints = spline.len(),
            "taxi chain has no flyable spline on this map"
        );
        return;
    }
    // A pet cannot ride along: it is saved into its current slot and stored for the duration of the
    // flight, coming back when the ride lands. Upstream unsummons in `ActivateTaxiPathTo`, before
    // the tracker is even built; a RESUMED flight instead never spawns the pet at all, because
    // `Pet::LoadPetFromDB`'s own `IsPetNeedBeTemporaryUnsummoned` gate refuses at login while the
    // rider is still airborne. Doing it here covers both entries with one call and the same result.
    // upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo` (:17180)
    // (`// temporary remove pet` → `UnsummonPetTemporaryIfAny()`)
    world.unsummon_pet_temporary_if_any(player_guid);
    if mount_display != 0 {
        // The taxi model is a NON-aura mount, so it is recorded as the unit's `GetMountID()` — a
        // mount spell cast during the flight is then refused instead of replacing the gryphon.
        // upstream: `Unit::Mount(displayid, nullptr)` — "Custom mount (non-aura such as taxi or
        // command) overwrites aura mounts" (classic/src/game/Entities/Unit.cpp :8029).
        //
        // Boarding drops the auras flagged `AURA_INTERRUPT_FLAG_MOUNTING`, BEFORE the model write,
        // exactly where `Unit::Mount` places it. The taxi is upstream's one genuine non-aura
        // `Unit::Mount` caller (`Player::OnTaxiFlightSplineStart`, Player.cpp:17492), so it takes
        // the same purge the `AURA_MOUNTED` path already does.
        world.purge_mount_interrupts(player_guid, true);
        world
            .sim
            .custom_mount_display
            .insert(player_guid, mount_display);
        let (opcode, mounted) = update::mount_display_update(player_guid, mount_display);
        world.send_raw(player_guid, opcode, mounted.clone());
        for observer in world.players_near(player_guid) {
            world.send_raw(observer, opcode, mounted.clone());
        }
    }
    take_taxi_flight_control(world, player_guid);
    world.sim.transport.taxi_flights.insert(
        player_guid,
        TaxiFlight {
            routes: routes.to_vec(),
            spline,
            arrivals: Vec::new(),
            location_index: prepared.resume_index,
            launched: Instant::now(),
        },
    );
    world.launch_taxi_spline(player_guid);
}

impl MapState {
    /// Takes `player` off its aura mount and out of a form a flight master refuses — what a bot
    /// does before it talks to one, since [`activate_taxi`] turns a mounted or shapeshifted rider
    /// away. Upstream's spell-taxi arm of `ActivateTaxiPathTo` makes the same two removals.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo` (:17128-17131) —
    /// `RemoveSpellsCausingAura(SPELL_AURA_MOUNTED); if (IsInDisallowedMountForm())
    /// RemoveSpellsCausingAura(SPELL_AURA_MOD_SHAPESHIFT);`
    pub(crate) fn leave_mount_and_form_for_taxi(&mut self, player: ObjectGuid) {
        self.remove_spells_causing_aura(player, crate::auras::AURA_MOUNTED);
        if matches!(self.sim.map.get(player), Some(Entity::Player(p))
            if super::cast_state::is_in_disallowed_mount_form(p.shapeshift_form))
        {
            self.remove_spells_causing_aura(player, crate::auras::AURA_MOD_SHAPESHIFT);
        }
    }
}

/// What `ActivateTaxiPathTo`'s source-node gate says about a flight request.
/// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaxiStart {
    /// The rider may board here.
    Ok,
    /// The source node is not in `TaxiNodes.dbc` (`ERR_TAXINOSUCHPATH`).
    NoSuchPath,
    /// The rider is on another map, or too far from the node (`ERR_TAXITOOFARAWAY`).
    TooFarAway,
    /// A taxi-master activation off a position-less node (`ERR_TAXIUNSPECIFIEDSERVERERROR`).
    ServerError,
}

/// The source-node gate: the chain's first node must exist, and when it carries a position the
/// rider must be on its map and within reach of it; a position-less node is only legal for a
/// non-taxi-master (spell/script) activation.
///
/// The reach test is upstream's comparison — a **squared** distance against
/// `(2 * INTERACTION_DISTANCE)` **cubed** (`10 * 10 * 10 = 1000`), i.e. an anti-cheat radius of
/// `sqrt(1000) ≈ 31.6` yd. vMaNGOS ships the same bound. It is not a defect to fix:
/// a flight master stands up to 7.1 yd from its node and is used from `INTERACTION_DISTANCE` away,
/// so a literal 10 yd radius would refuse legitimate boards.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo`
pub(crate) fn taxi_start_check(
    node: Option<(u32, f32, f32, f32)>,
    rider_map: u32,
    rider: (f32, f32, f32),
    taxi_master: bool,
) -> TaxiStart {
    /// upstream: classic/src/game/Entities/ObjectDefines.h `INTERACTION_DISTANCE`
    const INTERACTION_DISTANCE: f32 = 5.0;
    let Some((map, x, y, z)) = node else {
        return TaxiStart::NoSuchPath;
    };
    if x == 0.0 && y == 0.0 && z == 0.0 {
        // A node with no position: legal only when no flight master is involved.
        return if taxi_master {
            TaxiStart::ServerError
        } else {
            TaxiStart::Ok
        };
    }
    let reach = 2.0 * INTERACTION_DISTANCE;
    let (dx, dy, dz) = (x - rider.0, y - rider.1, z - rider.2);
    let distance_sq = dx.mul_add(dx, dy.mul_add(dy, dz * dz));
    if map != rider_map || distance_sq > reach * reach * reach {
        return TaxiStart::TooFarAway;
    }
    TaxiStart::Ok
}

/// Why [`taxi_master_rider_refusal`] turns a rider away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RiderRefusal {
    /// The rider may go on to the route checks.
    None,
    /// Refused with no reply.
    Silent,
    /// Refused with this `ActivateTaxiReply` code.
    Reply(u32),
}

/// The rider-state checks both activations share: a session logging out or a fighting rider is
/// told it is busy, and one whose client control the server took away is refused silently. The
/// dead rider is the port's addition to the busy arm, as for the flight-master case.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo` (:17096-17103)
fn cast_rider_refusal(
    world: &MapState,
    player: &crate::entities::Player,
    logging_out: bool,
) -> RiderRefusal {
    use wire::server::taxi::taxi_reply;
    /// `UNIT_FLAG_CLIENT_CONTROL_LOST`. upstream: classic/src/game/Entities/Unit.h.
    const UNIT_FLAG_CLIENT_CONTROL_LOST: u32 = 0x0000_0004;
    if logging_out || player.is_dead() || world.player_in_combat(player.guid) {
        return RiderRefusal::Reply(taxi_reply::PLAYER_BUSY);
    }
    if player.unit_flags & UNIT_FLAG_CLIENT_CONTROL_LOST != 0 {
        return RiderRefusal::Silent;
    }
    RiderRefusal::None
}

/// The rider-state half of `ActivateTaxiPathTo` for a flight-master activation: a session logging
/// out, a dead or fighting rider, one whose client control the server took away, one still on a
/// mount, in a form a mount refuses, or mid-cast. The mount gate is what keeps a rider from boarding
/// with the mount aura (and its speed) still on.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo` (:17096-17125)
fn taxi_master_rider_refusal(
    world: &MapState,
    player: &crate::entities::Player,
    logging_out: bool,
) -> RiderRefusal {
    use wire::server::taxi::taxi_reply;
    /// `UNIT_FLAG_CLIENT_CONTROL_LOST`. upstream: classic/src/game/Entities/Unit.h.
    const UNIT_FLAG_CLIENT_CONTROL_LOST: u32 = 0x0000_0004;
    // "not let cheating with start flight in time of logout process ... while in combat" —
    // `GetSession()->isLogingOut() || IsInCombat()`.
    if logging_out || player.is_dead() || world.player_in_combat(player.guid) {
        return RiderRefusal::Reply(taxi_reply::PLAYER_BUSY);
    }
    // `if (HasFlag(UNIT_FIELD_FLAGS, UNIT_FLAG_CLIENT_CONTROL_LOST)) return false;`
    if player.unit_flags & UNIT_FLAG_CLIENT_CONTROL_LOST != 0 {
        return RiderRefusal::Silent;
    }
    // The taxi-master case: `GetMountID()`, `IsInDisallowedMountForm()`,
    // `IsNonMeleeSpellCasted(false)`.
    if world.current_mount_display(player.guid) != 0 {
        return RiderRefusal::Reply(taxi_reply::PLAYER_ALREADY_MOUNTED);
    }
    if super::cast_state::is_in_disallowed_mount_form(player.shapeshift_form) {
        return RiderRefusal::Reply(taxi_reply::PLAYER_SHAPESHIFTED);
    }
    if world.is_non_melee_spell_casted(player.guid) {
        return RiderRefusal::Reply(taxi_reply::PLAYER_BUSY);
    }
    RiderRefusal::None
}

/// "stop combat at start taxi flight if any" and "stop trade (client cancel trade at taxi map open
/// but cheating tools can be used for reopen it)".
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo` (:17183-17186) —
/// `CombatStop(); TradeCancel(true);`
fn stop_combat_and_trade_for_taxi(world: &mut MapState, player: ObjectGuid) {
    world.combat_stop(player);
    if world.sim.interactions.trades.contains_key(&player) {
        super::trade_ops::trade_cancel(
            world,
            player,
            wire::server::trade::trade_status(wire::server::trade::STATUS_TRADE_CANCELED),
        );
    }
}

/// Who started a flight: a flight master the client talked to, a `SPELL_EFFECT_SEND_TAXI` cast, or
/// a `SCRIPT_COMMAND_SEND_TAXI_PATH` dbscript.
/// upstream: `Player::ActivateTaxiPathTo`'s `npc` / `spellid` arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaxiActivator {
    /// `npc != nullptr`: the taxi-master case, a paid flight.
    Master(ObjectGuid),
    /// `npc == nullptr` with this `spellid`: the cast case, a free flight. `0` is the scripted
    /// call, which upstream runs through the very same branch with `spellid = 0`.
    Spell(u32),
}

impl TaxiActivator {
    /// Whether the route must have a mount model: every activation but a cast, since upstream
    /// passes `requireModel = !spellid` to the tracker.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo` (:17188,
    /// `m_taxiTracker.AddRoutes(nodes, …, !spellid)`) → classic/src/game/Entities/Taxi.cpp
    /// `Tracker::AddRoute` (`if (requireModel && !displayId) return false;`)
    const fn requires_model(self) -> bool {
        !matches!(self, Self::Spell(spell) if spell != 0)
    }
}

/// The rider-state half of `ActivateTaxiPathTo` for a cast flight: the rider is pulled off its
/// mount and out of a form a mount refuses, and every spell in hand but the one flying it is
/// interrupted — where a flight master would refuse the rider instead.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo` (:17128-17145) —
/// `RemoveSpellsCausingAura(SPELL_AURA_MOUNTED)`, `RemoveSpellsCausingAura(SPELL_AURA_MOD_SHAPESHIFT)`
/// in a disallowed form, `InterruptSpell(CURRENT_GENERIC_SPELL)` unless it is `spellid`,
/// `InterruptSpell(CURRENT_AUTOREPEAT_SPELL)`, `InterruptSpell(CURRENT_CHANNELED_SPELL)` unless it
/// is `spellid`
pub(super) fn prepare_cast_rider(world: &mut MapState, rider: ObjectGuid, spell: u32) {
    world.remove_spells_causing_aura(rider, crate::auras::AURA_MOUNTED);
    let form = match world.sim.map.get(rider) {
        Some(Entity::Player(player)) => player.shapeshift_form,
        _ => 0,
    };
    if super::cast_state::is_in_disallowed_mount_form(form) {
        world.remove_spells_causing_aura(rider, crate::auras::AURA_MOD_SHAPESHIFT);
    }
    if world
        .sim
        .cast
        .pending
        .get(&rider)
        .is_some_and(|cast| cast.spell != spell)
    {
        world.interrupt_pending_cast(rider);
    }
    world.cancel_auto_repeat(rider);
    if world
        .channel_slot_spell(rider)
        .is_some_and(|channel| channel != spell)
    {
        world.cancel_spell_channel(rider);
    }
}

/// `SPELL_EFFECT_SEND_TAXI`: flies `player_guid` along `nodes` for free, as the cast case of
/// `ActivateTaxiPathTo` does — no flight master, no discovered-node gate, no fare, and no mount
/// model required.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSendTaxi` (:5128) →
/// classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo(path_id, spellid)` (:17214)
pub(crate) async fn activate_taxi_by_spell(
    world: &mut MapState,
    player_guid: ObjectGuid,
    nodes: Vec<u32>,
    spell: u32,
) {
    // `GetSession()->isLogingOut()`: the session mirrors its countdown onto the map.
    let logging_out = world.sim.logging_out.contains(&player_guid);
    activate_taxi_path_to(
        world,
        player_guid,
        TaxiActivator::Spell(spell),
        nodes,
        logging_out,
    )
    .await;
}

/// `SCRIPT_COMMAND_SEND_TAXI_PATH` (30): flies `player_guid` along `nodes` as the scripted call of
/// `ActivateTaxiPathTo` — the cast case with `spellid = 0`: free, no flight master and no
/// discovered-node gate, the rider's mount, form and casts dropped rather than refused, but the
/// route must carry a mount model.
///
/// upstream: classic/src/game/DBScripts/ScriptMgr.cpp `SCRIPT_COMMAND_SEND_TAXI_PATH`
/// (:2559-2566) → classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo(path_id)`
/// (:17214)
pub(crate) async fn activate_taxi_by_script(
    world: &mut MapState,
    player_guid: ObjectGuid,
    nodes: Vec<u32>,
) {
    activate_taxi_by_spell(world, player_guid, nodes, 0).await;
}

/// `CMSG_ACTIVATETAXI`(`EXPRESS`): validates the chain (known nodes, money, not
/// mounted, alive, out of combat), charges the fare, mounts the taxi, and starts the
/// first leg's flight spline.
///
/// upstream: `WorldSession::HandleActivateTaxiOpcode` / `HandleActivateTaxiExpressOpcode` →
/// `Player::ActivateTaxiPathTo` + `Taxi::Tracker` (the cost is charged up-front for the whole
/// chain; upstream charges per leg as it starts — same total).
pub(crate) async fn activate_taxi(
    world: &mut MapState,
    player_guid: ObjectGuid,
    npc: ObjectGuid,
    nodes: Vec<u32>,
    logging_out: bool,
) {
    // upstream: `HandleActivateTaxiOpcode` / `HandleActivateTaxiExpressOpcode` —
    // `GetNPCIfCanInteractWith(guid, UNIT_NPC_FLAG_FLIGHTMASTER)`, silent on a refusal.
    if !world.npc_if_can_interact(player_guid, npc, super::npcflag::FLIGHTMASTER) {
        return;
    }
    // The handlers' discovered-node gate runs before `ActivateTaxiPathTo` is even called, so an
    // undiscovered node outranks every rider refusal (busy, mounted, shapeshifted) and the
    // `nodes.size() < 2` return. The cheat waives it without granting the nodes.
    // upstream: classic/src/game/Maps/TaxiHandler.cpp `HandleActivateTaxiOpcode` (:212-219) /
    // `HandleActivateTaxiExpressOpcode` (:163-168) — `!IsTaximaskNodeKnown(node) &&
    // !isTaxiCheater()` → `SendActivateTaxiReply(ERR_TAXINOTVISITED)`.
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    if !taxi_cheater(world, player_guid)
        && !nodes.iter().all(|&node| taxi_known(&player.taximask, node))
    {
        let (opcode, body) =
            wire::server::taxi::activate_taxi_reply(wire::server::taxi::taxi_reply::NOT_VISITED);
        world.send_raw(player_guid, opcode, body);
        return;
    }
    activate_taxi_path_to(
        world,
        player_guid,
        TaxiActivator::Master(npc),
        nodes,
        logging_out,
    )
    .await;
}

/// The shared body of both activations. upstream: `Player::ActivateTaxiPathTo` (:17090-17212);
/// the flight-master handlers' discovered-node gate runs before it, in [`activate_taxi`].
#[expect(
    clippy::too_many_lines,
    reason = "one ActivateTaxiPathTo pass: rider checks, start node, fare, routes, launch"
)]
async fn activate_taxi_path_to(
    world: &mut MapState,
    player_guid: ObjectGuid,
    activator: TaxiActivator,
    nodes: Vec<u32>,
    logging_out: bool,
) {
    // The reply codes are `wire::server::taxi::taxi_reply`, transcribed from
    // `SharedDefines.h`'s `enum ActivateTaxiReply`.
    use wire::server::taxi::taxi_reply;
    let reply = |this: &MapState, code: u32| {
        let (opcode, body) = wire::server::taxi::activate_taxi_reply(code);
        this.send_raw(player_guid, opcode, body);
    };
    if nodes.len() < 2 {
        return;
    }
    let npc = match activator {
        TaxiActivator::Master(npc) => npc,
        TaxiActivator::Spell(_) => ObjectGuid::default(),
    };
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    let alliance = matches!(player.race, 1 | 3 | 4 | 7);
    match activator {
        TaxiActivator::Master(_) => {
            match taxi_master_rider_refusal(world, player, logging_out) {
                RiderRefusal::None => {}
                RiderRefusal::Silent => return,
                RiderRefusal::Reply(code) => return reply(world, code),
            }
            if world.sim.transport.taxi_flights.contains_key(&player_guid) {
                return reply(world, taxi_reply::PLAYER_ALREADY_MOUNTED);
            }
        }
        TaxiActivator::Spell(spell) => {
            match cast_rider_refusal(world, player, logging_out) {
                RiderRefusal::None => {}
                RiderRefusal::Silent => return,
                RiderRefusal::Reply(code) => return reply(world, code),
            }
            // A rider already in the air cannot take on another route: `m_taxiTracker.AddRoutes`
            // fails on a tracker past staging. upstream: `Taxi::Tracker::Clear` returning false.
            if world.sim.transport.taxi_flights.contains_key(&player_guid) {
                return reply(world, taxi_reply::UNSPECIFIED_SERVER_ERROR);
            }
            prepare_cast_rider(world, player_guid, spell);
        }
    }
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    // The chain's first node must exist and the rider must be standing at it — a client that names
    // a source node it is not next to (or is on another map from) is cheating.
    // upstream: ActivateTaxiPathTo's `sTaxiNodesStore.LookupEntry(sourcenode)` + reach test.
    let at = player.position;
    let source = nodes
        .first()
        .and_then(|&node| world.sim.dbc.taxi_node_position(node));
    match taxi_start_check(
        source,
        world.sim.map_id,
        (at.x, at.y, at.z),
        npc != ObjectGuid::default(),
    ) {
        TaxiStart::Ok => {}
        TaxiStart::NoSuchPath => return reply(world, taxi_reply::NO_SUCH_PATH),
        TaxiStart::TooFarAway => return reply(world, taxi_reply::TOO_FAR_AWAY),
        TaxiStart::ServerError => return reply(world, taxi_reply::UNSPECIFIED_SERVER_ERROR),
    }
    stop_combat_and_trade_for_taxi(world, player_guid);
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    // The flight master's faction discounts the fare by reputation/PvP rank, like a vendor.
    // upstream: ActivateTaxiPathTo passes GetReputationPriceDiscount(npc) to the taxi tracker,
    // which multiplies each leg by it (`uint32(cost * discountMulti)`). The upstream
    // `commercial = int32(discountMulti) != 0` gate truncates any fractional discount to 0 and
    // would make a Friendly+ fare free; that refactor quirk is not replicated. A cast flight passes
    // no discount at all (`npc ? … : 0.0f`), so it is not commercial and costs nothing.
    let master_faction = match world.sim.map.get(npc) {
        Some(Entity::Creature(master)) => master.faction,
        _ => 0,
    };
    let discount = match activator {
        TaxiActivator::Master(_) => world.reputation_price_discount(player_guid, master_faction),
        TaxiActivator::Spell(_) => 0.0,
    };
    // Each leg's fare, up to the first pair the flight network has no path for: `AddRoutes` stops
    // there ("Stop on bad input") and flies the legs before it; a chain left empty is refused
    // below. upstream: classic/src/game/Entities/Taxi.cpp `Tracker::AddRoutes` (:191-205)
    let mut fares = Vec::with_capacity(nodes.len().saturating_sub(1));
    for pair in nodes.windows(2) {
        let &[from, to] = pair else { return };
        match world.sim.dbc.taxi_path(from, to) {
            Some((_, cost)) => {
                #[expect(
                    clippy::cast_precision_loss,
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "fare is small; truncating multiply matches uint32(cost * discount)"
                )]
                let discounted = (cost as f32 * discount) as u32;
                fares.push(discounted);
            }
            None => break,
        }
    }
    let money = player.money;
    // The taxi mount's display id lives in creature_template.
    let Some(&first_node) = nodes.first() else {
        return;
    };
    let mount_display = match world.sim.dbc.taxi_mount_creature(first_node, alliance) {
        Some(creature) => entities::fetch_rolled_display_id(&world.sim.pool, creature)
            .await
            .ok()
            .flatten()
            .unwrap_or(0),
        None => 0,
    };
    // Build the chain, trimming each junction so the whole ride is one continuous arc.
    // upstream: `ActivateTaxiPathTo`'s `m_taxiTracker.AddRoutes(nodes, …)`.
    let mut routes = taxi::routes_from_nodes(
        &world.sim.dbc,
        &world.sim.transport.schedule.taxi_shortcuts,
        &nodes,
    );
    // Unless a spell flies it, every leg must depart a node with a mount model: `AddRoutes` stops
    // at the first leg without one and keeps the legs before it, refusing only an empty chain.
    // upstream: classic/src/game/Entities/Taxi.cpp `Tracker::AddRoutes` ("Stop on bad input") →
    // `Tracker::AddRoute` (`GetTaxiMountDisplayId(entry->from, team)`, `if (requireModel &&
    // !displayId) return false;`) over classic/src/game/Globals/ObjectMgr.cpp
    // `ObjectMgr::GetTaxiMountDisplayId`.
    if activator.requires_model() {
        let has_model = |node: u32| {
            world
                .sim
                .dbc
                .taxi_mount_creature(node, alliance)
                .is_some_and(|creature| world.sim.npc_store.creature_display(creature) != 0)
        };
        if let Some(cut) = routes.iter().position(|route| !has_model(route.dest_start)) {
            routes.truncate(cut);
        }
    }
    if routes.is_empty() {
        return reply(world, taxi_reply::UNSPECIFIED_SERVER_ERROR);
    }
    // The fare is the legs the tracker took, checked once they are in.
    // upstream: `if (GetMoney() < m_taxiTracker.GetCostTotal())` after `AddRoutes`.
    let total: u32 = fares.iter().take(routes.len()).sum();
    if money < total {
        return reply(world, taxi_reply::NOT_ENOUGH_MONEY);
    }
    // The fare runs through the money funnel (coinage update + persist + on-money-change).
    world.take_player_money(player_guid, total);
    reply(world, taxi_reply::OK);
    begin_taxi_flight(world, player_guid, &routes, 0, mount_display);
    tracing::info!(?player_guid, ?nodes, fare = total, "taxi flight started");
}

/// Resumes an interrupted flight after a relog from the stored `character.taxi_path` cell.
///
/// The saved cell names the waypoint the ride was cut off at, so the rebuilt spline starts **there**
/// rather than back at the leg's source node: a disconnect halfway between Ironforge and Refuge
/// Pointe resumes halfway, not at Ironforge. An orphaned destination node is not a flight at all —
/// upstream teleports to it, and there is nothing to fly.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::LoadFromDB`'s taxi arm (:14496) →
/// `Taxi::Tracker::Load` / `Player::TaxiFlightResume`
pub(crate) async fn resume_taxi(world: &mut MapState, player_guid: ObjectGuid, stored: String) {
    use crate::taxi::StoredFlight;

    let shortcuts = &world.sim.transport.schedule.taxi_shortcuts;
    let (routes, resume_node) = match taxi::load_flight(&stored) {
        StoredFlight::Paths { resume_node, paths } => (
            taxi::routes_from_paths(&world.sim.dbc, shortcuts, &paths),
            resume_node,
        ),
        StoredFlight::Orphan(node) => {
            // Nothing to fly: park the character at the node the old row named, which is what
            // upstream's orphan handling does with the leftover destination.
            if let Some((map, x, y, z)) = world.sim.dbc.taxi_node_position(node)
                && map == world.sim.map_id
                && let Some(current) = world.sim.map.get(player_guid).map(Entity::position)
            {
                world.sim.map.update_position(
                    player_guid,
                    crate::entities::Position { x, y, z, ..current },
                );
            }
            return;
        }
        StoredFlight::None => return,
    };
    let Some(first_route) = routes.first().copied() else {
        return;
    };
    let Some(Entity::Player(player)) = world.sim.map.get(player_guid) else {
        return;
    };
    let alliance = matches!(player.race, 1 | 3 | 4 | 7);
    let mount_display = match world
        .sim
        .dbc
        .taxi_mount_creature(first_route.dest_start, alliance)
    {
        Some(creature) => entities::fetch_rolled_display_id(&world.sim.pool, creature)
            .await
            .ok()
            .flatten()
            .unwrap_or(0),
        None => 0,
    };
    begin_taxi_flight(world, player_guid, &routes, resume_node, mount_display);
    tracing::info!(?player_guid, stored, "taxi flight resumed");
}

#[cfg(test)]
mod tests {
    use super::{TaxiStart, taxi_start_check};

    /// Stormwind's node (2) in `TaxiNodes.dbc`, close enough to the real row for the reach test.
    const NODE: (u32, f32, f32, f32) = (0, -8848.0, 493.0, 126.0);

    /// A source node the client names but `TaxiNodes.dbc` does not carry is `ERR_TAXINOSUCHPATH`.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo`
    #[test]
    fn an_unknown_source_node_refuses_the_flight() {
        assert_eq!(
            taxi_start_check(None, 0, (-8848.0, 493.0, 126.0), true),
            TaxiStart::NoSuchPath
        );
    }

    /// Standing somewhere else — or on another map — is `ERR_TAXITOOFARAWAY`.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo`
    #[test]
    fn boarding_away_from_the_source_node_refuses_the_flight() {
        assert_eq!(
            taxi_start_check(Some(NODE), 0, (-8848.0, 693.0, 126.0), true),
            TaxiStart::TooFarAway,
            "200 yd away"
        );
        assert_eq!(
            taxi_start_check(Some(NODE), 1, (-8848.0, 493.0, 126.0), true),
            TaxiStart::TooFarAway,
            "same coordinates, wrong map"
        );
    }

    /// Upstream compares the **squared** distance against `(2 * INTERACTION_DISTANCE)` **cubed**
    /// (1000), so the gate admits `sqrt(1000) ≈ 31.6` yd. Every live flight master stands within
    /// 7.1 yd of the node it serves and is used from up to 5 yd away, so a 10 yd radius would
    /// refuse boards the client legitimately makes; the 31.6 yd bound is the correct behaviour.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo`
    #[test]
    fn the_reach_test_keeps_upstreams_cubed_constant() {
        // 20 yd out: past 2*INTERACTION_DISTANCE, inside upstream's cubed bound.
        assert_eq!(
            taxi_start_check(Some(NODE), 0, (-8828.0, 493.0, 126.0), true),
            TaxiStart::Ok
        );
        // 32 yd out: past sqrt(1000).
        assert_eq!(
            taxi_start_check(Some(NODE), 0, (-8816.0, 493.0, 126.0), true),
            TaxiStart::TooFarAway
        );
    }

    /// A position-less node (50, 51 and 81 of the 85 in `TaxiNodes.dbc`) is a server error when a
    /// flight master is involved, and simply allowed for a spell/script activation.
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ActivateTaxiPathTo`
    #[test]
    fn a_position_less_node_only_flies_without_a_flight_master() {
        let blank = Some((0, 0.0, 0.0, 0.0));
        assert_eq!(
            taxi_start_check(blank, 0, (100.0, 100.0, 100.0), true),
            TaxiStart::ServerError
        );
        assert_eq!(
            taxi_start_check(blank, 0, (100.0, 100.0, 100.0), false),
            TaxiStart::Ok
        );
    }
}
