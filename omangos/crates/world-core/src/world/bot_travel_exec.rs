//! Live-map wiring for the core bot **travel executor** (the pure planner + leg state machine live in
//! [`super::bot_travel`]).
//!
//! Movement to a point — or to a master — is CORE functionality, not a behaviour-tree decision. The
//! `follow` / `come` leaves only ever *request* a destination (`bot_set_travel_target`); this module
//! plans the route **once** into an ordered list of [`Leg`]s and, every map tick, advances the plan
//! leg-by-leg on the map thread ([`MapState::advance_bot_travel`]) — so the same tick always continues
//! the same plan instead of re-deriving it. That is what fixes the old BT-driven oscillation (a
//! follower boarded a boat, was carried across, and immediately re-boarded back).
//!
//! The planner is fed through small query closures ([`PlanEnv`]) so it stays pure; here those closures
//! are bridged onto the live primitives — nav reachability, the faction taxi network
//! (`nearest_taxi_node`/`taxi_route`), and the transport timetable (`linking_docks_nearest_first` +
//! the destination-map stop keyframe). The per-tick [`TravelAction`] is mapped onto `start_bot_move`
//! (walk), `activate_taxi` (fly), `track_aboard` (board), and a cross-map `bot_teleport` (disembark).
#![expect(clippy::doc_markdown)]

use super::bot_travel::{
    ActiveJob, Hop, HopKind, Leg, PLAN_TIMEOUT_MS, PORTAL_REFIRE_MS, PlanEnv, REPLAN_MOVE,
    RefusedDoor, TRANSIENT_REFUSAL_MS, TravelAction, TravelJob, TravelTarget, WALK_LEG_TIMEOUT_MS,
    plan_route, route_exists,
};
#[cfg(feature = "playerbots")]
use super::bot_travel::{PREFERRED_PORTAL_MS, PreferredPortal};
#[cfg_attr(not(test), expect(clippy::wildcard_imports))]
use super::*;

/// A resolved transport crossing: `(transport entry, board dock on the origin map, exit dock on the
/// destination map)`.
type Crossing = (u32, (f32, f32, f32), (f32, f32, f32));

/// `UNIT_NPC_FLAG_FLIGHTMASTER`. upstream: Unit.h `NPCFlags`.
const FLIGHTMASTER_FLAG: u32 = 0x08;
/// How close (yards) a same-faction flight node must sit to a dock for the bot to reach it by taxi —
/// the nav's ~1500y walkable range, so the bot flies to the node then walks the last leg to the dock.
const DOCK_FLIGHT_RANGE: f32 = 1_500.0;
/// Beyond this planar gap (yards) to a leg's move target, nav's single-shot `find_path` (capped at
/// ~4 ADTs) cannot route it, so the bot advances by a bounded teleport-hop instead of a walk that
/// would never start. Matches the planner's `WALK_RANGE`.
const HOP_RANGE: f32 = 1_500.0;
/// Ground distance (yards) covered by one teleport-hop toward a far leg target. PlayerBots
/// `AiPlayerbot.ReactDistance` (`maxDist`).
const MAX_HOP: f32 = 150.0;
/// A real player within this range (yards) of where the bot stands, or of where the hop lands, would
/// SEE it blink, so it walks in view instead of hopping: the client's create box with margin
/// (`HUMAN_RENDER_KEEPOUT`). upstream's gate is `HasPlayerNearby(movePosition)` at the visibility
/// distance — the landing point only, so a bot hopping away from a watching player blinked out in
/// front of them (`UPSTREAM_BUGS` U188).
const HOP_OBSERVE: f32 = super::HUMAN_RENDER_KEEPOUT;
/// Base run speed (yd/s) used to price a hop's cooldown so teleport travel advances at run pace — PlayerBots
/// `MoveDelay = distance / GetSpeed(MOVE_RUN)`.
const RUN_SPEED: f32 = 7.0;
/// How far (yards) to look for the real flight-master NPC once the bot stands on the planned taxi
/// NODE. The DBC node coordinate is only an anchor — the npc routinely stands tens of yards off it
/// (Cenarion Hold: node vs. Bor Wildmane ~26y) — and boarding needs `INTERACTION_DISTANCE` (5y), so
/// the executor closes that last gap against the LIVE npc instead of parking on the node forever.
const FLIGHTMASTER_SEARCH: f32 = 200.0;
/// Backstop (ms) for a leg that is not a walk: a `TakeTaxi` that can never board or a dock wait whose
/// boat never comes is dropped so the follow leaf re-plans, instead of parking the bot indefinitely.
/// Generous, because a legitimate boat wait is minutes (the walk legs use the tighter progress-based
/// [`WALK_LEG_TIMEOUT_MS`]); never applied while the core is actually carrying the bot.
const LEG_HARD_TIMEOUT_MS: u64 = 600_000;
/// Slack (yards) the area-trigger handler allows around a trigger volume. Mirrors its own `DELTA`, so
/// the executor tests entry exactly the way the handler will.
const AREA_TRIGGER_DELTA: f32 = 5.0;
/// The Hearthstone item. upstream: the `6948` `SummonAction` / `HearthstoneAction` check for.
const HEARTHSTONE_ITEM: u32 = 6948;
/// The Hearthstone's recall spell, whose cooldown gates using it. upstream: `8690`, the home-bind
/// portal node's `SetPortal(start, homeNode, 8690)`.
const HEARTHSTONE_SPELL: u32 = 8690;

impl MapData {
    /// `true` if the bot currently has an active core travel job. Read by the `follow` leaf (on both
    /// the map thread and the parallel decide worker, since it is a plain resident read) to decide
    /// whether it must clear a stale job when the master is close again.
    pub(crate) fn bot_travel_active(&self, guid: u64) -> bool {
        self.bot_travel
            .jobs
            .contains_key(&ObjectGuid::from_raw(guid))
    }

    /// Every hop off `from_map` a bot of the given faction could take from `from` — the travel-graph
    /// edges the route planner chains ([`PlanEnv::hops`]).
    ///
    /// * One faction-reachable boat / zeppelin per map a transport links `from_map` to (see
    ///   [`Self::resolve_crossing`]).
    /// * One teleport area-trigger per map a trigger on `from_map` leads to: the NEAREST to `from`,
    ///   because several can lead to the same map (Dire Maul's three wings, the Blackrock Mountain
    ///   entrances) and the teleport table is a `HashMap` — taking the first match would aim the bot
    ///   at a door on the far side of the world. `preferred` (the door the bot watched its master
    ///   take) wins over nearer ones. Instance entrances, instance exits back to the continent, and
    ///   the Deeprun Tram all come through here; battleground maps (entered by queue, never a door)
    ///   do not.
    ///
    /// A pure local read of the shared transport timetable and the loaded teleport table — no
    /// cross-task registry round-trip, so it is safe from the planner and the decide worker.
    /// upstream: the `transport` / `areaTrigger` `TravelNodePath` links of `TravelNodeMap`.
    pub(crate) fn travel_hops(
        &self,
        alliance: bool,
        from_map: u32,
        from: (f32, f32, f32),
        preferred: Option<u32>,
        refused: &[u32],
    ) -> Vec<Hop> {
        let schedule = &self.transport.schedule;
        let mut linked: Vec<u32> = schedule
            .specs
            .iter()
            .filter(|spec| spec.path.maps.contains(&from_map))
            .flat_map(|spec| spec.path.maps.iter().copied())
            .filter(|&map| map != from_map)
            .collect();
        linked.sort_unstable();
        linked.dedup();
        let mut hops: Vec<Hop> = linked
            .into_iter()
            .filter_map(|to_map| {
                let (entry, board, exit) =
                    self.resolve_crossing(alliance, from_map, to_map, from)?;
                Some(Hop {
                    to_map,
                    kind: HopKind::Transport { entry, board },
                    arrive: exit,
                })
            })
            .collect();
        let mut doors: HashMap<u32, (f32, Hop)> = HashMap::new();
        for (&trigger, at) in self.areatrigger_teleports.iter() {
            let to_map = at.target.map;
            if to_map == from_map
                || refused.contains(&trigger)
                || self.dbc.map_instance_type(to_map) == Some(INSTANCE_TYPE_BATTLEGROUND)
            {
                continue;
            }
            let Some((src_map, x, y, z)) = self.dbc.area_trigger_source(trigger) else {
                continue;
            };
            if src_map != from_map {
                continue;
            }
            let rank = if preferred == Some(trigger) {
                -1.0
            } else {
                (x - from.0).powi(2) + (y - from.1).powi(2)
            };
            if doors.get(&to_map).is_some_and(|(best, _)| *best <= rank) {
                continue;
            }
            let hop = Hop {
                to_map,
                kind: HopKind::Trigger {
                    trigger,
                    at: (x, y, z),
                },
                arrive: (at.target.x, at.target.y, at.target.z),
            };
            doors.insert(to_map, (rank, hop));
        }
        let mut doors: Vec<Hop> = doors.into_values().map(|(_, hop)| hop).collect();
        doors.sort_by_key(|hop| hop.to_map);
        hops.extend(doors);
        hops
    }

    /// Whether a real player online anywhere stands within `range` (planar yards) of `at` on `map` —
    /// read off the cross-map leader mirror, so it answers for another map too (the far dock a
    /// dock-to-dock step would land on).
    pub(crate) fn human_online_near(&self, map: u32, at: (f32, f32, f32), range: f32) -> bool {
        #[cfg(feature = "playerbots")]
        {
            let range_sq = range * range;
            self.bot_mirror.masters.values().any(|row| {
                !row.is_bot
                    && row.map_id == map
                    && (row.x - at.0).powi(2) + (row.y - at.1).powi(2) <= range_sq
            })
        }
        #[cfg(not(feature = "playerbots"))]
        {
            let _ = (&self.map_id, map, at, range);
            false
        }
    }

    /// Whether `who` carries a Hearthstone whose recall is off cooldown. upstream: the
    /// `HasItemCount(6948, 1)` + `IsSpellReady(player, 8690)` checks of `SummonAction::SummonUsingNpcs`
    /// and the `"action useful", "hearthstone"` value.
    pub(crate) fn bot_hearth_ready(&self, who: ObjectGuid) -> bool {
        matches!(self.map.get(who), Some(Entity::Player(player))
            if player.count_item(HEARTHSTONE_ITEM) > 0)
            && self.spell_cooldown_ms(who.raw(), HEARTHSTONE_SPELL) == 0
    }

    /// Where `bot`'s hearthstone would take it — `(map, position)` of its home bind — when it could
    /// use one right now: alive, out of combat, carrying a Hearthstone whose spell is off cooldown.
    /// upstream: the `AI_VALUE2(bool, "action useful", "hearthstone") && bot->IsAlive()` gate on the
    /// home-bind portal node of `TravelNodeMap::getRoute`.
    fn bot_hearth_home(&self, bot: ObjectGuid, player: &Player) -> Option<(u32, (f32, f32, f32))> {
        if player.is_dead() || !self.bot_hearth_ready(bot) || self.unit_in_combat(bot.raw()) {
            return None;
        }
        let home = player.home;
        Some((home.map, (home.x, home.y, home.z)))
    }

    /// Run `plan` against the route-planning environment for `bot`, built from its live state: its
    /// position, faction and known flight paths, the hops off each map, its hearthstone, and the door
    /// it watched its master take. `can_walk` is the resident-nav probe for the bot's own map (the
    /// map thread passes the real one; a cheap existence check passes "yes"). `None` when the bot is
    /// not a player on this map.
    pub(crate) fn with_plan_env<R>(
        &self,
        bot: ObjectGuid,
        can_walk: &dyn Fn((f32, f32, f32)) -> bool,
        plan: impl FnOnce(u32, (f32, f32, f32), &PlanEnv<'_>) -> R,
    ) -> Option<R> {
        let Some(Entity::Player(player)) = self.map.get(bot) else {
            return None;
        };
        let start = (player.position.x, player.position.y, player.position.z);
        let alliance = is_alliance_race(player.race);
        let taximask = *player.taximask;
        let dbc = &self.dbc;
        let nearest_flight_master = |map: u32, from: (f32, f32, f32)| {
            nearest_taxi_node(dbc, alliance, map, from.0, from.1, from.2)
                .and_then(|node| dbc.taxi_node_position(node))
                .and_then(|(nmap, nx, ny, nz)| (nmap == map).then_some((nx, ny, nz)))
        };
        let now = self.now_ms();
        let taxi_blocked = self
            .bot_travel
            .taxi_refused_until
            .get(&bot)
            .is_some_and(|&until| now < until);
        let flight_route = |map: u32, from: (f32, f32, f32), to: (f32, f32, f32)| {
            if taxi_blocked {
                return None;
            }
            let start = nearest_taxi_node(dbc, alliance, map, from.0, from.1, from.2)?;
            let dest = nearest_taxi_node(dbc, alliance, map, to.0, to.1, to.2)?;
            let route = taxi_route(dbc, &taximask, start, dest)?;
            if route.len() < 2 {
                return None;
            }
            let (lmap, lx, ly, lz) = dbc.taxi_node_position(dest)?;
            (lmap == map).then_some((route, (lx, ly, lz)))
        };
        let preferred = self
            .bot_travel
            .preferred_portals
            .get(&bot)
            .filter(|portal| now < portal.until_ms)
            .map(|portal| portal.trigger);
        let refused: Vec<u32> = self
            .bot_travel
            .refused
            .get(&bot)
            .into_iter()
            .flatten()
            .filter(|door| now < door.until_ms)
            .map(|door| door.trigger)
            .collect();
        let here = self.map_id;
        let hops = |from_map: u32, from: (f32, f32, f32)| {
            self.travel_hops(
                alliance,
                from_map,
                from,
                preferred.filter(|_| from_map == here),
                &refused,
            )
        };
        let env = PlanEnv {
            can_walk,
            nearest_flight_master: &nearest_flight_master,
            flight_route: &flight_route,
            hops: &hops,
            hearth: self.bot_hearth_home(bot, player),
        };
        Some(plan(here, start, &env))
    }

    /// Whether the executor could actually route this bot to `dest_map`: its own map, or any chain of
    /// boats / zeppelins / area triggers (entrances, instance exits, the tram) or its hearthstone
    /// that reaches it.
    ///
    /// Without this gate the planner's "no route" fallback emits a single `Walk` to the DESTINATION
    /// map's coordinates — for an instance that means marching the bot toward instance-INTERNAL
    /// coords on the continent, a meaningless point. The follow leaf asks this first and simply
    /// declines to travel when the answer is no.
    pub(crate) fn bot_travel_route_exists(&self, guid: u64, dest_map: u32) -> bool {
        if dest_map == self.map_id {
            return true;
        }
        self.with_plan_env(ObjectGuid::from_raw(guid), &|_| true, |map, pos, env| {
            route_exists(map, pos, dest_map, env)
        })
        .unwrap_or(false)
    }

    /// Whether the bot stands inside `trigger`'s DBC volume — the SAME test the area-trigger handler
    /// applies before acting (volume + [`AREA_TRIGGER_DELTA`] slack).
    ///
    /// Firing a trigger from outside the volume is silently discarded, so without this check a bot
    /// "near" a portal accomplishes nothing while reporting success: live, two followers fired the
    /// Scholomance entrance 80 times from ~11y out and never moved.
    pub(crate) fn bot_in_area_trigger(&self, guid: u64, trigger: u32) -> bool {
        let Some(pos) = self
            .map
            .get(ObjectGuid::from_raw(guid))
            .map(Entity::position)
        else {
            return false;
        };
        self.dbc
            .point_in_area_trigger(trigger, pos.map, pos.x, pos.y, pos.z, AREA_TRIGGER_DELTA)
            .unwrap_or(false)
    }

    /// The position of the nearest live flight-master NPC within `radius` of the bot, or `None`.
    ///
    /// The planner aims a [`Leg::Flight`] at the DBC taxi-NODE coordinate (the only thing it can know
    /// off-map), but boarding needs the bot within `INTERACTION_DISTANCE` of the actual npc, which
    /// commonly stands tens of yards from that anchor. The executor uses this to close the final gap
    /// against live world state once the bot has arrived at the node.
    pub(crate) fn nearest_flightmaster_pos(
        &self,
        bot: ObjectGuid,
        radius: f32,
    ) -> Option<(f32, f32, f32)> {
        let origin = self.map.get(bot).map(Entity::position)?;
        self.map
            .entities_near(&origin)
            .into_iter()
            .filter_map(|entity| match entity {
                Entity::Creature(creature)
                    if creature.npc_flags & FLIGHTMASTER_FLAG != 0 && creature.health > 0 =>
                {
                    let distance = horizontal_distance(&creature.position, &origin);
                    (distance <= radius).then_some((creature.position, distance))
                }
                _ => None,
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(pos, _)| (pos.x, pos.y, pos.z))
    }

    /// Resolve a faction-reachable transport crossing from `from_map` to `to_map` for a bot at
    /// `from_pos` of the given faction: `(transport entry, board dock on from_map, exit dock on
    /// to_map)`, or `None` when no loaded transport bridges the two maps.
    ///
    /// Prefers a dock whose boarding point has a same-faction flight node within walkable range (so
    /// the bot's taxi network can actually reach it) — without this a Horde follower deep in Kalimdor
    /// is aimed at the geographically nearest, *Alliance*, boat (Menethil/Auberdine), can't taxi to an
    /// Alliance flight node, and walks the wilderness until it dies instead of routing to the Horde
    /// Orgrimmar zeppelin. Falls back to the nearest linking dock when the faction has none, so a bot
    /// is never stranded. The exit dock is the transport's stop keyframe on `to_map` (a fixed land
    /// spot — the boat's live position may be over open water mid-approach). upstream: the reverted
    /// `faction_reachable_docks` (c5a4d6c6) + `MoveOffTransport` at the arrival dock (e245cbc5).
    pub(crate) fn resolve_crossing(
        &self,
        alliance: bool,
        from_map: u32,
        to_map: u32,
        from_pos: (f32, f32, f32),
    ) -> Option<Crossing> {
        let schedule = &self.transport.schedule;
        let docks =
            schedule.linking_docks_nearest_first(from_map, to_map, (from_pos.0, from_pos.1));
        // A dock the bot's own faction can taxi to: a same-faction flight node within walkable range
        // of the boarding point, on this map.
        let reachable = |&(_, d): &(u32, (f32, f32, f32))| {
            nearest_taxi_node(&self.dbc, alliance, from_map, d.0, d.1, d.2)
                .and_then(|node| self.dbc.taxi_node_position(node))
                .is_some_and(|(nmap, nx, ny, _)| {
                    nmap == from_map
                        && (nx - d.0).powi(2) + (ny - d.1).powi(2)
                            <= DOCK_FLIGHT_RANGE * DOCK_FLIGHT_RANGE
                })
        };
        let (entry, board) = docks
            .iter()
            .find(|dock| reachable(dock))
            .or_else(|| docks.first())
            .copied()?;
        // The arrival dock: the chosen transport's stop keyframe on the destination map.
        let exit = schedule
            .specs
            .iter()
            .find(|spec| spec.entry == entry)
            .and_then(|spec| {
                spec.path
                    .keyframes
                    .iter()
                    .find(|kf| kf.node.map == to_map && kf.is_stop_frame())
            })
            .map(|kf| (kf.node.x, kf.node.y, kf.node.z))?;
        Some((entry, board, exit))
    }
}

impl MapState {
    /// Plan (or re-plan) a route to `(map, x, y, z)` for the bot and store it as its live job — the
    /// map-thread apply of a `follow`/`come` "set target" request. The plan is built **once**; a later
    /// call with the same target keeps the existing plan (the deterministic leg cursor keeps driving
    /// it), and a re-plan is only allowed while the bot is on foot — never mid-flight or aboard a
    /// transport, which is exactly the per-tick re-decide that made the old BT travel oscillate.
    pub(crate) fn bot_set_travel_target(&mut self, guid: u64, map: u32, x: f32, y: f32, z: f32) {
        let bot = ObjectGuid::from_raw(guid);
        let now = self.sim.now_ms();
        let target = TravelTarget {
            map,
            pos: (x, y, z),
        };
        if let Some(active) = self.sim.bot_travel.jobs.get(&bot) {
            // Never re-plan while the core is carrying the bot (a taxi flight or a transport ride):
            // rebuilding the route from a mid-ocean / mid-air position is the oscillation this executor
            // exists to prevent. Keep the plan; the leg cursor completes the crossing.
            if self.sim.transport.taxi_flights.contains_key(&bot)
                || self.sim.transport.aboard.contains_key(&bot)
            {
                return;
            }
            let dest = active.job.target.pos;
            let same =
                active.job.target.map == map && (dest.0 - x).hypot(dest.1 - y) <= REPLAN_MOVE;
            let stale = now.saturating_sub(active.planned_at_ms) > PLAN_TIMEOUT_MS;
            if same && !stale {
                return;
            }
        }
        // A map no route reaches — a door that refused the bot was its only way in — is not travelled
        // to: the planner's best-effort fallback would march the bot toward that map's coordinates on
        // this one. The follow leaf waits instead (its route-exists check says no).
        if map != self.sim.map_id && !self.sim.bot_travel_route_exists(guid, map) {
            self.sim.bot_travel.jobs.remove(&bot);
            return;
        }
        let Some(legs) = self.plan_travel_route(bot, target) else {
            return;
        };
        // Lifecycle events (plan / board / disembark / arrive / fail) log at INFO so a fresh subsystem
        // is observable in the default log; the per-tick MoveTo/Wait stay at TRACE to avoid spam.
        let here = self
            .sim
            .map
            .get(bot)
            .map(Entity::position)
            .map_or((0.0, 0.0), |p| (p.x, p.y));
        let dist = |t: (f32, f32, f32)| (t.0 - here.0).hypot(t.1 - here.1);
        let kinds = legs
            .iter()
            .map(|leg| match leg {
                Leg::Walk { to } => format!("walk->({:.0},{:.0}) d={:.0}", to.0, to.1, dist(*to)),
                Leg::Flight { board, .. } => {
                    format!(
                        "flight@({:.0},{:.0}) d={:.0}",
                        board.0,
                        board.1,
                        dist(*board)
                    )
                }
                Leg::Portal { trigger, at, .. } => {
                    format!(
                        "portal#{trigger}@({:.0},{:.0}) d={:.0}",
                        at.0,
                        at.1,
                        dist(*at)
                    )
                }
                Leg::Transport { entry, board, .. } => {
                    format!(
                        "boat#{entry}@({:.0},{:.0}) d={:.0}",
                        board.0,
                        board.1,
                        dist(*board)
                    )
                }
                Leg::Hearth { home_map, home } => {
                    format!("hearth->{home_map}@({:.0},{:.0})", home.0, home.1)
                }
            })
            .collect::<Vec<_>>()
            .join(" | ");
        tracing::info!(
            ?bot,
            map,
            x,
            y,
            z,
            legs = legs.len(),
            kinds,
            "bot travel: planned route"
        );
        self.sim.bot_travel.jobs.insert(
            bot,
            ActiveJob {
                job: TravelJob::new(target, legs),
                planned_at_ms: now,
                observed_leg: 0,
                progress_ms: now,
                best_dist_sq: f32::MAX,
                hop_cooldown_ms: 0,
                portal_fired_ms: None,
            },
        );
    }

    /// A player stepped through teleport area-trigger `trigger` here: tell each of its followers on
    /// this map. One within sight of the trigger takes that very door after it (the planner prefers
    /// it over a nearer door to the same map) and says "Wait for me"; one farther off says it is too
    /// far to follow straight through — and, when its travel graph still reaches the destination,
    /// that it is making its own way there instead (upstream's "I won't follow" is wrong whenever
    /// `MoveTo2` then follows anyway; see `UPSTREAM_BUGS.md`).
    ///
    /// Only a real player's crossing is relayed: upstream's hook is the master's own
    /// `CMSG_AREATRIGGER`, which a bot leader never sends — its followers aim at its travel
    /// destination instead (`bot_master_follow_aim`). A non-teleport trigger is not relayed: upstream
    /// re-fires it for the bot, which the handler then ignores unless the bot stands in its volume —
    /// and a bot that does already fires it itself (`bot_activate_area_trigger_here`).
    ///
    /// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/AreaTriggerAction.cpp
    /// `ReachAreaTriggerAction::Execute` (:8-50), fed by `PlayerbotAI`'s `CMSG_AREATRIGGER`
    /// master-packet handler (PlayerbotAI.cpp:163)
    #[cfg(feature = "playerbots")]
    pub(crate) fn note_master_took_portal(&mut self, master: ObjectGuid, trigger: u32) {
        if matches!(self.sim.map.get(master), Some(Entity::Player(p)) if p.is_bot) {
            return;
        }
        let Some(dest_map) = self
            .sim
            .areatrigger_teleports
            .get(&trigger)
            .map(|at| at.target.map)
        else {
            return;
        };
        let Some((src_map, tx, ty, tz)) = self.sim.dbc.area_trigger_source(trigger) else {
            return;
        };
        let sight = self.sim.bot_travel.config.sight_distance;
        let followers: Vec<(ObjectGuid, f32)> = self
            .sim
            .loot_state
            .group
            .iter()
            .filter(|(bot, cfg)| cfg.leader == master && **bot != master)
            .filter_map(|(&bot, _)| match self.sim.map.get(bot) {
                Some(Entity::Player(p)) if p.is_bot => {
                    let at = p.position;
                    let d =
                        ((at.x - tx).powi(2) + (at.y - ty).powi(2) + (at.z - tz).powi(2)).sqrt();
                    Some((bot, d))
                }
                _ => None,
            })
            .collect();
        let now = self.sim.now_ms();
        for (bot, distance) in followers {
            if src_map == self.sim.map_id && distance <= sight {
                self.sim.bot_travel.preferred_portals.insert(
                    bot,
                    PreferredPortal {
                        trigger,
                        until_ms: now.saturating_add(PREFERRED_PORTAL_MS),
                    },
                );
                self.sim.bot_mirror.push_notice(
                    bot,
                    crate::bot_host::BOT_NOTICE_WAIT_FOR_ME,
                    master,
                    "Wait for me".to_owned(),
                );
            } else {
                let text = if self.sim.bot_travel_route_exists(bot.raw(), dest_map) {
                    "Too far away to follow you straight in — I'll make my own way there."
                } else {
                    "I won't follow: too far away"
                };
                self.sim.bot_mirror.push_notice(
                    bot,
                    crate::bot_host::BOT_NOTICE_TOO_FAR,
                    master,
                    text.to_owned(),
                );
            }
        }
    }

    /// Drop the bot's travel job (the `follow`/`come` leaf clears it once the master is close enough to
    /// resume plain formation follow). A no-op when there is no job.
    pub(crate) fn bot_clear_travel_target(&mut self, guid: u64) {
        let bot = ObjectGuid::from_raw(guid);
        self.sim.bot_travel.jobs.remove(&bot);
        // The master is back within plain-follow range: whatever kept the bot out of where the master
        // was is moot, and the next trip starts with every door open again.
        self.sim.bot_travel.refused.remove(&bot);
    }

    /// Door `trigger` refused `player` for `reason`. When `player` is a bot whose travel job was
    /// stepping through exactly that door, the job is abandoned, the door is remembered as refused
    /// (until the master returns for a lasting reason, for [`TRANSIENT_REFUSAL_MS`] for a passing
    /// one), and the bot's brain is told why — once — to pass on to its master. Anyone else is the
    /// door's ordinary business and ignored here. The refusal itself (the client message) has
    /// already been sent by the handler that refused.
    pub(crate) fn note_bot_door_refused(
        &mut self,
        player: ObjectGuid,
        trigger: u32,
        reason: &str,
        transient: bool,
    ) {
        let on_this_door = self
            .sim
            .bot_travel
            .jobs
            .get(&player)
            .and_then(|active| active.job.current_leg())
            .is_some_and(|leg| matches!(leg, Leg::Portal { trigger: t, .. } if *t == trigger));
        if !on_this_door {
            return;
        }
        let now = self.sim.now_ms();
        let until_ms = if transient {
            now.saturating_add(TRANSIENT_REFUSAL_MS)
        } else {
            u64::MAX
        };
        self.sim.bot_travel.jobs.remove(&player);
        let doors = self.sim.bot_travel.refused.entry(player).or_default();
        doors.retain(|door| door.trigger != trigger && now < door.until_ms);
        doors.push(RefusedDoor { trigger, until_ms });
        tracing::info!(
            ?player,
            trigger,
            reason,
            "bot travel: door refused — abandoning"
        );
        #[cfg(feature = "playerbots")]
        if let Some(master) = self
            .sim
            .loot_state
            .group
            .get(&player)
            .map(|cfg| cfg.leader)
            .filter(|&leader| leader != player)
        {
            self.sim.bot_mirror.push_notice(
                player,
                crate::bot_host::BOT_NOTICE_REFUSED,
                master,
                format!("I can't follow you in: {reason}"),
            );
        }
    }

    /// Build the ordered leg list for `target`, bridging [`PlanEnv`] onto the live nav / taxi /
    /// transport primitives. `None` when the bot entity is not resolvable. Pure read of the map — the
    /// caller stores the returned plan.
    fn plan_travel_route(&self, bot: ObjectGuid, target: TravelTarget) -> Option<Vec<Leg>> {
        // Resident-tile reachability (the same view the decide worker uses): unloaded ground reads as
        // un-walkable, which biases the planner toward flying — a safe, conservative default.
        let los = crate::bot_host::MapAccess::los_view(self);
        let start_pos = self.sim.map.get(bot).map(Entity::position)?;
        let start_pos = (start_pos.x, start_pos.y, start_pos.z);
        let can_walk =
            |to: (f32, f32, f32)| super::bot_can_path(los, &self.sim, bot, start_pos, to);
        self.sim
            .with_plan_env(bot, &can_walk, |start_map, start, env| {
                plan_route(start_map, start, target, env)
            })
    }

    /// The map the transport `entry` is on RIGHT NOW, resolved cold from the shared timetable clock. A
    /// rider rides on its origin map task and never changes map itself, so this — not the rider's own
    /// map — is what tells the leg state machine the boat has reached the destination continent.
    fn boat_live_map(&self, entry: u32) -> Option<u32> {
        let schedule = &self.sim.transport.schedule;
        let spec = schedule.specs.iter().find(|spec| spec.entry == entry)?;
        Some(crate::transports::locate(spec, schedule.progress(spec)).0)
    }

    /// Advance every active bot travel job by one tick. Called on the map thread right after the bot AI
    /// tick, so a target set this tick is planned and begins driving immediately. Cheap when no bot is
    /// travelling (the common case — only human-mastered followers ever have a job).
    pub(crate) fn advance_bot_travel(&mut self, now_ms: u64) {
        if self.sim.bot_travel.jobs.is_empty() {
            return;
        }
        let guids: Vec<ObjectGuid> = self.sim.bot_travel.jobs.keys().copied().collect();
        for bot in guids {
            self.advance_one_travel_job(bot, now_ms);
        }
    }

    /// Advance one bot's job: read its live movement state, ask the leg state machine for the action,
    /// and perform it. The job's `&mut` borrow is always scoped and dropped before any `self` mutation.
    fn advance_one_travel_job(&mut self, bot: ObjectGuid, now_ms: u64) {
        let Some(pos) = self.sim.map.get(bot).map(Entity::position) else {
            // The bot is gone (logged out / mid teleport) — drop the job.
            self.sim.bot_travel.jobs.remove(&bot);
            return;
        };
        let pos3 = (pos.x, pos.y, pos.z);
        let on_taxi = self.sim.transport.taxi_flights.contains_key(&bot);
        let aboard = self
            .sim
            .transport
            .aboard
            .get(&bot)
            .map(|offset| offset.entry);
        // PAUSED while the bot is fighting (and not mid-crossing on a flight / boat, which cannot
        // stop): driving the walk leg on would drag the bot — and every mob on it — across the map
        // toward its master, through whatever it passes. The bot's combat tree owns its movement
        // until the fight ends; the job's progress clocks are held so the pause never reads as a
        // stalled leg, and it resumes exactly where it stopped.
        if !on_taxi && aboard.is_none() && self.sim.unit_in_combat(bot.raw()) {
            if let Some(active) = self.sim.bot_travel.jobs.get_mut(&bot) {
                active.progress_ms = now_ms;
            }
            return;
        }
        // Aboard: feed the leg machine the BOAT's live map (from the shared clock), not the rider's own
        // map (which never changes while aboard) — that is the disembark signal (upstream e245cbc5).
        let effective_map = match aboard {
            Some(entry) => self.boat_live_map(entry).unwrap_or(self.sim.map_id),
            None => self.sim.map_id,
        };

        let (action, leg_now) = {
            let Some(active) = self.sim.bot_travel.jobs.get_mut(&bot) else {
                return;
            };
            let action = active.job.next_action(effective_map, pos3, on_taxi, aboard);
            (action, active.job.leg)
        };
        // Reset the per-leg progress tracking when the cursor advanced.
        if let Some(active) = self.sim.bot_travel.jobs.get_mut(&bot)
            && active.observed_leg != leg_now
        {
            active.observed_leg = leg_now;
            active.progress_ms = now_ms;
            active.best_dist_sq = f32::MAX;
        }

        match action {
            TravelAction::MoveTo(x, y, z) => {
                // Progress tracking: a leg whose target the bot keeps getting CLOSER to (walking or
                // hopping) resets the stall clock; a leg making no progress for WALK_LEG_TIMEOUT_MS is
                // un-navigable (an off-mesh point / a boat that never shows) → drop so the follow leaf
                // re-plans from a fresh position rather than idling forever. This is progress-based (not
                // just leg-change based) so a long multi-hop approach doesn't false-trip the timeout.
                let dist_sq = (pos3.0 - x).powi(2) + (pos3.1 - y).powi(2);
                let stalled = {
                    let Some(active) = self.sim.bot_travel.jobs.get_mut(&bot) else {
                        return;
                    };
                    if dist_sq + 1.0 < active.best_dist_sq {
                        active.best_dist_sq = dist_sq;
                        active.progress_ms = now_ms;
                    }
                    now_ms.saturating_sub(active.progress_ms) > WALK_LEG_TIMEOUT_MS
                };
                if stalled {
                    tracing::info!(
                        ?bot,
                        "bot travel: walk leg stalled — dropping job to re-plan"
                    );
                    self.sim.bot_travel.jobs.remove(&bot);
                    return;
                }
                self.travel_move_to(bot, pos3, (x, y, z), leg_now, now_ms);
            }
            TravelAction::TakeTaxi(route) => {
                if self.travel_leg_timed_out(bot, now_ms) {
                    return;
                }
                self.travel_take_taxi(bot, route, leg_now, pos3, now_ms);
            }
            TravelAction::Wait => {
                tracing::trace!(?bot, leg = leg_now, "bot travel: Wait (core carrying)");
            }
            TravelAction::Board { entry } => {
                if self.travel_leg_timed_out(bot, now_ms) {
                    return;
                }
                self.travel_board(bot, entry, pos3);
            }
            TravelAction::EnterPortal { trigger } => {
                if self.travel_leg_timed_out(bot, now_ms) {
                    return;
                }
                self.travel_enter_portal(bot, trigger, now_ms);
            }
            TravelAction::UseHearthstone => {
                if self.travel_leg_timed_out(bot, now_ms) {
                    return;
                }
                self.travel_use_hearthstone(bot);
            }
            TravelAction::Disembark { map, pos } => {
                tracing::info!(?bot, map, "bot travel: Disembark (cross-map step-off)");
                // Cross-map transfer off the boat onto the arrival dock (ground-snaps), then clear the
                // aboard flag so next tick the bot — now on the destination continent — walks to its
                // remaining legs / master.
                crate::bot_host::MapAccess::bot_teleport(self, bot.raw(), map, pos.0, pos.1, pos.2);
                self.track_aboard(bot, None);
            }
            TravelAction::Arrived => {
                tracing::info!(?bot, "bot travel: Arrived — job complete");
                self.sim.bot_travel.jobs.remove(&bot);
            }
            TravelAction::Failed => {
                tracing::info!(?bot, "bot travel: Failed — dropping job");
                self.sim.bot_travel.jobs.remove(&bot);
            }
        }
    }

    /// Drive a [`TravelAction::MoveTo`]: walk the leg when nav can path it in one shot, otherwise
    /// advance by a bounded teleport-hop toward the target (the leg's board dock / flight master / far
    /// point is routinely beyond nav's ~1500y single-path cap). The hop is PlayerBots-faithful — suppressed
    /// while a real player is close enough to see the bot blink (it walks in view instead), and priced
    /// so the trip takes real run-time rather than skipping the map in one tick. This is what makes a
    /// remote-wilderness follower actually reach its boarding point instead of stalling at leg 0.
    /// upstream: PlayerBots `MovementAction::MoveTo`'s `totalDistance > maxDist && !HasPlayerNearby` →
    /// `bot->TeleportTo(...)` branch, delayed by `MoveDelay`.
    fn travel_move_to(
        &mut self,
        bot: ObjectGuid,
        pos: (f32, f32, f32),
        target: (f32, f32, f32),
        leg: usize,
        now_ms: u64,
    ) {
        let planar = (pos.0 - target.0).hypot(pos.1 - target.1);
        let reachable = planar <= HOP_RANGE && self.nav_can_reach(bot, pos, target);
        let hop = planar.min(MAX_HOP);
        let t = if planar <= f32::EPSILON {
            0.0
        } else {
            hop / planar
        };
        let landing = (
            pos.0 + (target.0 - pos.0) * t,
            pos.1 + (target.1 - pos.1) * t,
            pos.2 + (target.2 - pos.2) * t, // bot_teleport ground-snaps this to the mesh
        );
        let watched =
            self.human_within(pos, HOP_OBSERVE) || self.human_within(landing, HOP_OBSERVE);
        tracing::trace!(
            ?bot,
            leg,
            planar,
            reachable,
            watched,
            tx = target.0,
            ty = target.1,
            "bot travel: MoveTo"
        );
        // Close enough that nav can route it, and a real corridor exists on the resident mesh → walk it
        // smoothly. `start_bot_move` warms tiles and advances the position over time (no snap).
        if reachable {
            self.start_bot_move(
                bot,
                Vector3d {
                    x: target.0,
                    y: target.1,
                    z: target.2,
                },
                &[],
            );
            return;
        }
        // Too far / no resident corridor. If a real player is watching, keep it visible: walk toward the
        // target (reaches the mesh edge; the progress tracker times it out if it truly can't close).
        if watched {
            self.start_bot_move(
                bot,
                Vector3d {
                    x: target.0,
                    y: target.1,
                    z: target.2,
                },
                &[],
            );
            return;
        }
        // Unobserved and beyond nav range → blink a bounded chunk toward the target, paced at run speed.
        let cooling = self
            .sim
            .bot_travel
            .jobs
            .get(&bot)
            .is_some_and(|active| now_ms < active.hop_cooldown_ms);
        if cooling {
            return;
        }
        if planar <= f32::EPSILON {
            return;
        }
        let (hx, hy, hz) = landing;
        tracing::info!(?bot, leg, hop, hx, hy, "bot travel: MoveTo teleport-hop");
        crate::bot_host::MapAccess::bot_teleport(self, bot.raw(), self.sim.map_id, hx, hy, hz);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "hop <= MAX_HOP (150), so hop/RUN_SPEED*1000 fits u64 well within range"
        )]
        let cooldown = (hop / RUN_SPEED * 1000.0) as u64;
        if let Some(active) = self.sim.bot_travel.jobs.get_mut(&bot) {
            active.hop_cooldown_ms = now_ms.saturating_add(cooldown);
        }
    }

    /// Backstop for a non-walk leg that cannot complete — a `TakeTaxi` with no boardable flight master
    /// or a dock wait whose boat never arrives. Drops the job (so the follow leaf re-plans from a fresh
    /// position) once the leg has made no progress for [`LEG_HARD_TIMEOUT_MS`]. Returns whether the job
    /// was dropped. Walk legs use the tighter progress-based timeout instead.
    fn travel_leg_timed_out(&mut self, bot: ObjectGuid, now_ms: u64) -> bool {
        let timed_out =
            self.sim.bot_travel.jobs.get(&bot).is_some_and(|active| {
                now_ms.saturating_sub(active.progress_ms) > LEG_HARD_TIMEOUT_MS
            });
        if timed_out {
            tracing::info!(
                ?bot,
                "bot travel: leg could not complete — dropping job to re-plan"
            );
            self.sim.bot_travel.jobs.remove(&bot);
        }
        timed_out
    }

    /// `true` if the resident navmesh can path from `from` to `to` in one query. Resident-only (no tile
    /// warming), matching the decide worker's reachability read — an unloaded far target reads as
    /// unreachable, which correctly routes it to the teleport-hop.
    ///
    /// upstream: PlayerBots `WorldPosition::canPathTo`.
    fn nav_can_reach(&self, bot: ObjectGuid, from: (f32, f32, f32), to: (f32, f32, f32)) -> bool {
        super::bot_can_path(
            crate::bot_host::MapAccess::los_view(self),
            &self.sim,
            bot,
            from,
            to,
        )
    }

    /// `true` if any real human player is within `range` (planar yards) of `at` — the gate that keeps a
    /// teleport-hop from popping the bot out where someone would see it.
    fn human_within(&self, at: (f32, f32, f32), range: f32) -> bool {
        let range_sq = range * range;
        self.sim
            .human_player_positions()
            .iter()
            .any(|&(hx, hy, _)| (hx - at.0).powi(2) + (hy - at.1).powi(2) <= range_sq)
    }

    /// Perform a [`TravelAction::TakeTaxi`]: board the flight master in reach and fly the planned node
    /// route.
    ///
    /// The planned boarding point is the DBC taxi NODE, but `activate_taxi` needs the bot within
    /// `INTERACTION_DISTANCE` (5y) of the actual npc, which routinely stands well off that anchor
    /// (Cenarion Hold's node sits ~26y from Bor Wildmane). So when no flight master is in reach, walk
    /// the last few yards to the LIVE npc rather than parking on the node forever — that is what
    /// turned a follower standing at its flight point into one that actually takes off.
    fn travel_take_taxi(
        &mut self,
        bot: ObjectGuid,
        route: Vec<u32>,
        leg: usize,
        pos: (f32, f32, f32),
        now_ms: u64,
    ) {
        let Some(master) = self.sim.bot_nearest_npc_with_flag(bot, FLIGHTMASTER_FLAG) else {
            if let Some(npc) = self.sim.nearest_flightmaster_pos(bot, FLIGHTMASTER_SEARCH) {
                tracing::trace!(?bot, leg, "bot travel: closing on the flight master npc");
                self.travel_move_to(bot, pos, npc, leg, now_ms);
            } else {
                tracing::trace!(
                    ?bot,
                    leg,
                    "bot travel: no flight master npc nearby — holding"
                );
            }
            return;
        };
        tracing::info!(?bot, ?route, leg, "bot travel: TakeTaxi");
        // A bot dismounts and drops a form a flight master refuses before it talks to one, as a
        // player does. upstream: playerbot `TaxiAction` (`HandleCancelMountAuraOpcode` +
        // `RemoveShapeshift` ahead of `ActivateTaxiPathTo`).
        self.leave_mount_and_form_for_taxi(bot);
        block_on_in_place(taxi_state::activate_taxi(self, bot, master, route, false));
        // Silvermoon: if the flight master refused (too poor, unvisited node, combat, etc.), do not
        // hammer `TakeTaxi` 5x/sec until the 10-minute hard leg timeout. Suppress taxi planning
        // briefly and drop the job so the next tick re-plans overland (walk / teleport-hop).
        if !self.sim.unit_on_taxi(bot.raw()) {
            const TAXI_REFUSAL_COOLDOWN_MS: u64 = 300_000;
            tracing::info!(
                ?bot,
                leg,
                "bot travel: TakeTaxi refused — falling back to overland travel"
            );
            self.sim
                .bot_travel
                .taxi_refused_until
                .insert(bot, now_ms.saturating_add(TAXI_REFUSAL_COOLDOWN_MS));
            self.sim.bot_travel.jobs.remove(&bot);
        }
    }

    /// Perform a [`TravelAction::EnterPortal`]: step through the instance entrance.
    ///
    /// The handler silently discards a fire from OUTSIDE the trigger volume, so being merely "at
    /// boarding range" accomplishes nothing while looking like success — live, two followers fired the
    /// Scholomance entrance 80 times from ~11y out and never moved. Verify the volume with the
    /// handler's own test first and, when short, step onto the trigger: a bounded (the leg only issues
    /// this within `AT_BOARD`), ground-snapped nudge onto a doorway the bot often cannot path exactly
    /// onto, since these triggers sit below or inside geometry.
    fn travel_enter_portal(&mut self, bot: ObjectGuid, trigger: u32, now: u64) {
        if !self.sim.bot_in_area_trigger(bot.raw(), trigger) {
            let at = match self
                .sim
                .bot_travel
                .jobs
                .get(&bot)
                .and_then(|active| active.job.current_leg())
            {
                Some(Leg::Portal { at, .. }) => *at,
                _ => return,
            };
            // Step onto the trigger's EXACT coordinate — deliberately NOT `bot_teleport`, which
            // ground-snaps to the navmesh. These triggers are boxes tested in 3D (|dz| against
            // box_height/2), and the walkable floor above a crypt doorway can sit outside that band,
            // so a snapped landing leaves the bot standing "on" the portal yet still outside its
            // volume — firing forever with nothing happening. The transfer relocates it immediately
            // anyway, so an unsnapped position here is harmless.
            let here = self
                .sim
                .map
                .get(bot)
                .map(Entity::position)
                .map_or((0.0, 0.0, 0.0), |p| (p.x, p.y, p.z));
            tracing::info!(
                ?bot,
                trigger,
                bz = here.2,
                tz = at.2,
                dz = here.2 - at.2,
                "bot travel: stepping onto the portal trigger"
            );
            let map = self.sim.map_id;
            self.teleport_player(
                bot,
                Position {
                    map,
                    zone: 0,
                    x: at.0,
                    y: at.1,
                    z: at.2,
                    orientation: 0.0,
                },
            );
            return;
        }
        // Inside the volume — step through. The trigger performs the transfer (and the group's soft
        // binding drops the bot into the master's copy); the leg completes next tick when the bot
        // reads as being on the instance map. A fire still waiting on its lock verdict is not
        // repeated.
        let waiting = self
            .sim
            .bot_travel
            .jobs
            .get(&bot)
            .and_then(|active| active.portal_fired_ms)
            .is_some_and(|fired| now.saturating_sub(fired) < PORTAL_REFIRE_MS);
        if waiting {
            return;
        }
        if let Some(active) = self.sim.bot_travel.jobs.get_mut(&bot) {
            active.portal_fired_ms = Some(now);
        }
        let entered = crate::bot_host::MapAccess::bot_enter_area_trigger(self, bot.raw(), trigger);
        tracing::info!(?bot, trigger, entered, "bot travel: EnterPortal");
    }

    /// Perform a [`TravelAction::UseHearthstone`]: start the recall, or wait out the one already
    /// casting (re-using the item mid-cast would only be refused). The leg completes when the bot
    /// stands at its home bind; a recall to another map changes task and the bot re-plans there.
    fn travel_use_hearthstone(&mut self, bot: ObjectGuid) {
        if self.sim.unit_cast(bot.raw()).is_some() {
            return;
        }
        let used =
            crate::bot_host::MapAccess::bot_use_item(self, bot.raw(), HEARTHSTONE_ITEM, bot.raw());
        tracing::info!(?bot, used, "bot travel: UseHearthstone");
    }

    /// Perform a [`TravelAction::Board`]: if the boat is at the dock and visible, step aboard (compute
    /// the deck offset and track it); otherwise the bot is standing at the dock and simply waits for
    /// the boat. The board dock is read from the active [`Leg::Transport`].
    fn travel_board(&mut self, bot: ObjectGuid, entry: u32, bp: (f32, f32, f32)) {
        let (dock, exit_map, exit) = match self
            .sim
            .bot_travel
            .jobs
            .get(&bot)
            .and_then(|active| active.job.current_leg())
        {
            Some(Leg::Transport {
                board,
                exit_map,
                exit,
                ..
            }) => (*board, *exit_map, *exit),
            _ => return,
        };
        // `TransportTeleportType = 2`: step from this dock straight onto the far one instead of
        // waiting for the boat and riding it — unless someone would watch the bot vanish here or
        // pop in there, in which case it rides like a player (type 1). upstream: `TravelPath::
        // makeShortCut`'s `transportTeleportType == 2` cut to the transport's far stop, then
        // `MoveTo2`'s `!HasPlayerNearby(teleportPosition)` teleport.
        if self.sim.bot_travel.config.transport_teleport_type == 2
            && !self.human_within(bp, HOP_OBSERVE)
            && !self.sim.human_online_near(exit_map, exit, HOP_OBSERVE)
        {
            tracing::info!(
                ?bot,
                entry,
                exit_map,
                "bot travel: dock-to-dock (teleport type 2)"
            );
            crate::bot_host::MapAccess::bot_teleport(
                self,
                bot.raw(),
                exit_map,
                exit.0,
                exit.1,
                exit.2,
            );
            return;
        }
        match self.sim.cross_continent_finalize(bp, entry, dock) {
            CrossFinal::Board { aboard } => {
                tracing::info!(?bot, entry, "bot travel: Board (boat at dock)");
                self.track_aboard(bot, Some(aboard));
            }
            CrossFinal::WalkTo { .. } => {
                // At the dock, boat not here yet — hold and wait for it to arrive.
                tracing::trace!(?bot, entry, "bot travel: at dock, waiting for boat");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::entities::Entity;
    use crate::world::harness::TestMap;

    /// The bot's position and whether it has a motion master driving it.
    fn moved(fixture: &mut TestMap, bot: shared::ObjectGuid) -> (Option<(f32, f32)>, bool) {
        let pos = fixture
            .map()
            .sim
            .map
            .get(bot)
            .map(Entity::position)
            .map(|p| (p.x, p.y));
        let driven = fixture.map().sim.motion_state.masters.contains_key(&bot);
        (pos, driven)
    }

    /// A follower's travel job does not drag it across the map while it fights: the job is held
    /// (and its stall clock with it) until the fight ends, then resumes.
    #[tokio::test]
    async fn a_fighting_bots_travel_job_is_paused_until_the_fight_ends() {
        // Arrange: a bot with a walk job to a point well away from it, in combat.
        let mut fixture = TestMap::new();
        let bot = fixture.spawn_player(|p| p.is_bot = true);
        let map_id = fixture.map().sim.map_id;
        let start = moved(&mut fixture, bot);
        fixture
            .map()
            .bot_set_travel_target(bot.raw(), map_id, 400.0, 400.0, 0.0);
        assert!(
            fixture.map().sim.bot_travel.jobs.contains_key(&bot),
            "the job is planned"
        );
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
        fixture.map().sim.player_combat_until.insert(bot, deadline);
        let now = fixture.map().sim.now_ms();

        // Act: drive the executor while fighting.
        fixture.map().advance_bot_travel(now);

        // Assert: nothing moved the bot, and the job is still there to resume.
        assert_eq!(moved(&mut fixture, bot), start, "paused while fighting");
        assert!(fixture.map().sim.bot_travel.jobs.contains_key(&bot));

        // Act: the fight ends.
        fixture.map().sim.player_combat_until.remove(&bot);
        fixture.map().advance_bot_travel(now);

        // Assert: the job drives the bot again.
        assert_ne!(moved(&mut fixture, bot), start, "resumes after the fight");
    }

    /// A far leg nav cannot route is covered by teleport-hops — never where a player would see the
    /// bot blink: not with a player in view of where it stands, and not with one in view of where
    /// the hop lands (a human 300 y ahead of the bot, 150 y past the landing point).
    #[tokio::test]
    async fn a_travel_hop_never_lands_in_a_players_view() {
        let mut fixture = TestMap::new();
        let bot = fixture.spawn_player(|p| p.is_bot = true);
        let _human = fixture.spawn_player(|p| {
            p.position.x = 300.0;
            p.position.y = 0.0;
        });
        let now = fixture.map().sim.now_ms();

        fixture
            .map()
            .travel_move_to(bot, (0.0, 0.0, 0.0), (3_000.0, 0.0, 0.0), 0, now);

        let (pos, _) = moved(&mut fixture, bot);
        let x = pos.expect("the bot is on the map").0;
        assert!(x < 100.0, "no hop toward the watching player: x = {x}");
    }

    /// The same leg with nobody in view of either end hops.
    #[tokio::test]
    async fn an_unwatched_travel_leg_hops() {
        let mut fixture = TestMap::new();
        let bot = fixture.spawn_player(|p| p.is_bot = true);
        let now = fixture.map().sim.now_ms();

        fixture
            .map()
            .travel_move_to(bot, (0.0, 0.0, 0.0), (3_000.0, 0.0, 0.0), 0, now);

        let (pos, _) = moved(&mut fixture, bot);
        let x = pos.expect("the bot is on the map").0;
        assert!((x - 150.0).abs() < 1.0, "one bounded hop: x = {x}");
    }

    /// A two-door world: triggers `NEAR` (10 y from the origin) and `FAR` (60 y) both lead from this
    /// map into map 289, and a human master leads a bot follower standing at the origin.
    #[cfg(feature = "playerbots")]
    mod portals {
        use std::collections::HashMap;

        use crate::entities::{AreaTriggerTeleport, Entity, Position};
        use crate::world::bot_travel::{HopKind, PlanEnv};
        use crate::world::harness::TestMap;
        use crate::world::loot_state::GroupLootCfg;
        use shared::ObjectGuid;

        pub(super) const NEAR: u32 = 7_001;
        pub(super) const FAR: u32 = 7_002;
        pub(super) const INSTANCE: u32 = 289;

        fn door(entry: u32) -> AreaTriggerTeleport {
            AreaTriggerTeleport {
                entry,
                target: Position {
                    map: INSTANCE,
                    zone: 0,
                    x: 190.0,
                    y: 126.0,
                    z: 0.0,
                    orientation: 0.0,
                },
                required_level: 0,
                required_item: 0,
                required_item2: 0,
                required_quest: 0,
                condition_id: 0,
                status_failed_text: crate::locales::LocaleText::default(),
            }
        }

        /// `(fixture, master, follower)`; the follower stands at `follower_at`, the master on `FAR`.
        pub(super) fn world(follower_at: (f32, f32)) -> (TestMap, ObjectGuid, ObjectGuid) {
            let mut fixture = TestMap::new();
            let map_id = fixture.map().sim.map_id;
            let mut fixture = fixture
                .with_dbc(|dbc| {
                    dbc.push_area_trigger(NEAR, map_id, (10.0, 0.0, 0.0), 5.0);
                    dbc.push_area_trigger(FAR, map_id, (60.0, 0.0, 0.0), 5.0);
                })
                .with_areatrigger_teleports(HashMap::from([(NEAR, door(NEAR)), (FAR, door(FAR))]));
            let master = fixture.spawn_player(|p| {
                p.position.x = 60.0;
                p.position.y = 0.0;
            });
            let follower = fixture.spawn_player(|p| {
                p.is_bot = true;
                p.position.x = follower_at.0;
                p.position.y = follower_at.1;
            });
            fixture.map().sim.loot_state.group.insert(
                follower,
                GroupLootCfg {
                    leader: master,
                    ..Default::default()
                },
            );
            (fixture, master, follower)
        }

        /// The door the planner would take from where `bot` stands into the instance.
        pub(super) fn chosen_door(fixture: &mut TestMap, bot: ObjectGuid) -> Option<u32> {
            fixture
                .map()
                .sim
                .with_plan_env(bot, &|_| true, |map, at, env: &PlanEnv<'_>| {
                    (env.hops)(map, at)
                        .into_iter()
                        .find(|hop| hop.to_map == INSTANCE)
                        .and_then(|hop| match hop.kind {
                            HopKind::Trigger { trigger, .. } => Some(trigger),
                            HopKind::Transport { .. } => None,
                        })
                })
                .flatten()
        }

        /// The notice kinds queued for `bot`.
        pub(super) fn notices(fixture: &mut TestMap, bot: ObjectGuid) -> Vec<(u8, String)> {
            fixture
                .map()
                .sim
                .bot_notices(bot.raw(), 0)
                .into_iter()
                .map(|(_, kind, _, text)| (kind, text))
                .collect()
        }

        pub(super) fn is_bot(fixture: &mut TestMap, guid: ObjectGuid) -> bool {
            matches!(fixture.map().sim.map.get(guid), Some(Entity::Player(p)) if p.is_bot)
        }
    }

    /// A follower in sight of the portal its master steps through takes THAT door after it — not
    /// the nearer one to the same instance — and says "Wait for me".
    ///
    /// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/AreaTriggerAction.cpp
    /// `ReachAreaTriggerAction::Execute` (:8-50)
    #[cfg(feature = "playerbots")]
    #[tokio::test]
    async fn a_follower_in_sight_takes_the_door_its_master_took() {
        let (mut fixture, master, follower) = portals::world((0.0, 0.0));
        assert!(portals::is_bot(&mut fixture, follower));
        assert_eq!(
            portals::chosen_door(&mut fixture, follower),
            Some(portals::NEAR),
            "before the master crosses, the nearest door is the way in"
        );

        fixture.map().area_trigger(master, portals::FAR);

        assert_eq!(
            portals::chosen_door(&mut fixture, follower),
            Some(portals::FAR)
        );
        assert_eq!(
            portals::notices(&mut fixture, follower),
            vec![(
                crate::bot_host::BOT_NOTICE_WAIT_FOR_ME,
                "Wait for me".to_owned()
            )]
        );
    }

    /// A follower beyond sight distance of its master's portal is told it is too far to follow
    /// straight in — and, since its travel graph still reaches the instance, that it is coming
    /// anyway — and keeps the nearest door.
    #[cfg(feature = "playerbots")]
    #[tokio::test]
    async fn a_follower_out_of_sight_of_its_masters_portal_says_it_is_too_far() {
        let (mut fixture, master, follower) = portals::world((-400.0, 0.0));

        fixture.map().area_trigger(master, portals::FAR);

        assert_eq!(
            portals::chosen_door(&mut fixture, follower),
            Some(portals::NEAR)
        );
        let said = portals::notices(&mut fixture, follower);
        let [(kind, text)] = said.as_slice() else {
            panic!("exactly one notice: {said:?}");
        };
        assert_eq!(*kind, crate::bot_host::BOT_NOTICE_TOO_FAR);
        assert!(text.contains("my own way"), "{text}");
    }

    /// A cross-map step (off a boat, or dock to dock) is a real transfer, not a near relocation that
    /// would only relabel the bot's map while it stays on this task.
    #[tokio::test]
    async fn a_cross_map_bot_teleport_is_a_far_transfer() {
        let mut fixture = TestMap::new();
        let bot = fixture.spawn_player(|p| p.is_bot = true);
        let map_id = fixture.map().sim.map_id;
        crate::bot_host::MapAccess::bot_teleport(
            fixture.map(),
            bot.raw(),
            map_id + 1,
            10.0,
            20.0,
            30.0,
        );
        assert!(fixture.map().sim.far_teleports.contains(&bot));
        let at = fixture.map().sim.map.get(bot).map(Entity::position);
        assert_eq!(
            at.map(|p| p.map),
            Some(map_id),
            "the bot is still here, its map not relabelled"
        );
    }

    /// The hearthstone is a route edge only while it is usable: carried, and off cooldown.
    #[tokio::test]
    async fn the_hearthstone_is_offered_only_when_carried() {
        let mut fixture = TestMap::new();
        let bot = fixture.spawn_player(|p| {
            p.is_bot = true;
            p.home.map = 1;
            p.home.x = 1_629.0;
        });
        let hearth = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .with_plan_env(bot, &|_| true, |_, _, env| env.hearth)
                .flatten()
        };
        assert_eq!(hearth(&mut fixture), None, "no stone, no hearth");
        if let Some(Entity::Player(p)) = fixture.map().sim.map.get_mut(bot) {
            let mut stone = crate::entities::OwnedItem::test_dummy(900);
            stone.entry = 6948;
            stone.count = 1;
            p.items.push(stone);
        }
        assert_eq!(
            hearth(&mut fixture).map(|(map, at)| (map, at.0)),
            Some((1, 1_629.0))
        );
    }

    /// A boat that docks at `(100, 200)` on `here` and at `(900, 900)` on `there`.
    fn two_dock_schedule(
        entry: u32,
        here: u32,
        there: u32,
    ) -> crate::transports::TransportSchedule {
        use crate::transports::{
            KeyFrame, PathNode, TransportPath, TransportSchedule, TransportSpec,
        };
        let frame = |map: u32, x: f32, y: f32| KeyFrame {
            index: 1,
            node: PathNode {
                map,
                x,
                y,
                z: 5.0,
                action_flag: 2,
                delay: 0,
            },
            initial_orientation: 0.0,
            dist_since_stop: 0.0,
            dist_until_stop: 0.0,
            dist_from_prev: 0.0,
            time_from: 0.0,
            time_to: 0.0,
            teleport: false,
            arrive_time: 0,
            departure_time: u32::MAX,
            spline: 0,
            next_dist_from_prev: 0.0,
            next_arrive_time: 0,
        };
        TransportSchedule {
            specs: vec![TransportSpec {
                entry,
                name: "test boat".to_owned(),
                display_id: 0,
                size: 1.0,
                flags: 0,
                faction: 0,
                path: TransportPath {
                    keyframes: vec![frame(here, 100.0, 200.0), frame(there, 900.0, 900.0)],
                    splines: Vec::new(),
                    path_time: u32::MAX,
                    accel_time: 0.0,
                    accel_dist: 0.0,
                    speed: 1.0,
                    accel: 0.0,
                    maps: vec![here, there],
                },
            }],
            epoch: std::time::Instant::now(),
            taxi_shortcuts: crate::taxi::TaxiShortcutStore::default(),
        }
    }

    /// `TransportTeleportType = 2` (upstream's default): a bot standing at the dock, unwatched,
    /// steps straight to the far dock instead of waiting for the boat; type 1 waits and rides.
    #[tokio::test]
    async fn teleport_type_two_steps_dock_to_dock_and_type_one_waits_for_the_boat() {
        for (kind, expect_transfer) in [(2, true), (1, false)] {
            let mut fixture = TestMap::new();
            let map_id = fixture.map().sim.map_id;
            fixture.map().sim.transport.schedule =
                std::sync::Arc::new(two_dock_schedule(20_808, map_id, map_id + 1));
            fixture.map().sim.bot_travel.config.transport_teleport_type = kind;
            let bot = fixture.spawn_player(|p| {
                p.is_bot = true;
                p.position.x = 101.0;
                p.position.y = 200.0;
            });
            fixture
                .map()
                .bot_set_travel_target(bot.raw(), map_id + 1, 950.0, 950.0, 0.0);
            let now = fixture.map().sim.now_ms();
            fixture.map().advance_bot_travel(now);
            assert_eq!(
                fixture.map().sim.far_teleports.contains(&bot),
                expect_transfer,
                "transport_teleport_type {kind}"
            );
        }
    }

    /// A level-gated dungeon door on the follower's only route into its master's copy refuses the
    /// bot once: the job is abandoned (no retry loop until the leg timeout), the master is told why,
    /// the destination reads as unreachable while the refusal holds, and the master coming back
    /// clears it.
    #[cfg(feature = "playerbots")]
    #[tokio::test]
    async fn a_door_that_refuses_a_follower_is_reported_once_and_abandoned() {
        use std::collections::HashMap;

        use crate::entities::{AreaTriggerTeleport, Position};
        use crate::world::loot_state::GroupLootCfg;

        const DOOR: u32 = 7_101;
        const DUNGEON: u32 = 389;
        let mut fixture = TestMap::new();
        let map_id = fixture.map().sim.map_id;
        let door = AreaTriggerTeleport {
            entry: DOOR,
            target: Position {
                map: DUNGEON,
                zone: 0,
                x: 1.0,
                y: 2.0,
                z: 3.0,
                orientation: 0.0,
            },
            required_level: 50,
            required_item: 0,
            required_item2: 0,
            required_quest: 0,
            condition_id: 0,
            status_failed_text: crate::locales::LocaleText::default(),
        };
        let mut fixture = fixture
            .with_dbc(|dbc| {
                dbc.push_area_trigger(DOOR, map_id, (10.0, 0.0, 0.0), 5.0);
                dbc.push_map(DUNGEON, 1, false);
            })
            .with_areatrigger_teleports(HashMap::from([(DOOR, door)]));
        let master = shared::ObjectGuid::from_high_counter(shared::HighGuid::Player, 9_100);
        let bot = fixture.spawn_player(|p| {
            p.is_bot = true;
            p.level = 10;
            p.position.x = 10.0;
        });
        fixture.map().sim.loot_state.group.insert(
            bot,
            GroupLootCfg {
                leader: master,
                ..Default::default()
            },
        );

        assert!(
            fixture
                .map()
                .sim
                .bot_travel_route_exists(bot.raw(), DUNGEON)
        );
        fixture
            .map()
            .bot_set_travel_target(bot.raw(), DUNGEON, 1.0, 2.0, 3.0);
        let now = fixture.map().sim.now_ms();
        // Onto the trigger (the executor steps into the volume if the walk parked short), then fire.
        fixture.map().advance_bot_travel(now);
        fixture.map().advance_bot_travel(now);

        assert!(
            !fixture.map().sim.bot_travel.jobs.contains_key(&bot),
            "the refused trip is abandoned"
        );
        let told: Vec<(u8, u64, String)> = fixture
            .map()
            .sim
            .bot_notices(bot.raw(), 0)
            .into_iter()
            .map(|(_, kind, to, text)| (kind, to, text))
            .collect();
        assert_eq!(
            told,
            vec![(
                crate::bot_host::BOT_NOTICE_REFUSED,
                master.raw(),
                "I can't follow you in: I must reach level 50 first".to_owned()
            )]
        );
        // The follow leaf asks again next tick: the only door is shut, so no route and no new job.
        assert!(
            !fixture
                .map()
                .sim
                .bot_travel_route_exists(bot.raw(), DUNGEON)
        );
        fixture
            .map()
            .bot_set_travel_target(bot.raw(), DUNGEON, 1.0, 2.0, 3.0);
        assert!(!fixture.map().sim.bot_travel.jobs.contains_key(&bot));
        assert_eq!(fixture.map().sim.bot_notices(bot.raw(), 0).len(), 1);

        // The master came back within plain-follow range: the door is open to try again.
        fixture.map().bot_clear_travel_target(bot.raw());
        assert!(
            fixture
                .map()
                .sim
                .bot_travel_route_exists(bot.raw(), DUNGEON)
        );
    }

    /// A portal fire waits out its lock verdict: the executor does not re-fire the same door every
    /// tick (which would queue a registry request per tick), only after [`PORTAL_REFIRE_MS`].
    #[tokio::test]
    async fn a_fired_portal_is_not_refired_until_its_verdict_had_time() {
        use std::collections::HashMap;

        use crate::entities::{AreaTriggerTeleport, Position};

        const DOOR: u32 = 7_201;
        let mut fixture = TestMap::new();
        let map_id = fixture.map().sim.map_id;
        let door = AreaTriggerTeleport {
            entry: DOOR,
            target: Position {
                map: 999,
                zone: 0,
                x: 1.0,
                y: 2.0,
                z: 3.0,
                orientation: 0.0,
            },
            required_level: 0,
            required_item: 0,
            required_item2: 0,
            required_quest: 0,
            condition_id: 0,
            status_failed_text: crate::locales::LocaleText::default(),
        };
        let mut fixture = fixture
            .with_dbc(|dbc| dbc.push_area_trigger(DOOR, map_id, (10.0, 0.0, 0.0), 5.0))
            .with_areatrigger_teleports(HashMap::from([(DOOR, door)]));
        let bot = fixture.spawn_player(|p| {
            p.is_bot = true;
            p.position.x = 10.0;
            p.position.y = 0.0;
            p.position.z = 0.0;
        });
        fixture
            .map()
            .bot_set_travel_target(bot.raw(), 999, 1.0, 2.0, 3.0);
        let fired = |fixture: &mut TestMap| {
            fixture
                .map()
                .sim
                .bot_travel
                .jobs
                .get(&bot)
                .and_then(|active| active.portal_fired_ms)
        };
        let t0 = fixture.map().sim.now_ms() + 10_000;
        fixture.map().advance_bot_travel(t0);
        fixture.map().advance_bot_travel(t0);
        assert!(fired(&mut fixture).is_some(), "the door was fired");
        let first = fired(&mut fixture);
        fixture.map().advance_bot_travel(t0 + 1_000);
        assert_eq!(
            fired(&mut fixture),
            first,
            "not again while the verdict is pending"
        );
        fixture
            .map()
            .advance_bot_travel(t0 + crate::world::bot_travel::PORTAL_REFIRE_MS + 1_000);
        assert_ne!(fired(&mut fixture), first, "fired again once it had time");
    }

    /// The executor's walk check is the reference `PathFinder`'s `PATHFIND_NORMAL` test under the
    /// bot's filter: a start beside the mesh is located within the 5-yard box, and a 55° ramp the
    /// bot filter excludes is no walk.
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::getPolyByLocation`
    /// and `PathFinder::createFilter` (`excludeFlags |= NAV_GROUND_STEEP` for a bot)
    #[tokio::test]
    async fn the_walk_check_locates_its_ends_and_keeps_a_bot_off_a_steep_slope() {
        use crate::world::harness::terrain;
        let mut fixture = TestMap::new().with_terrain_navmesh(&[terrain::plain_and_hill()]);
        let map = fixture.map();
        assert!(map.nav_can_reach(
            shared::ObjectGuid::EMPTY,
            terrain::BESIDE_PLAIN,
            terrain::PLAIN_FAR
        ));
        assert!(!map.nav_can_reach(
            shared::ObjectGuid::EMPTY,
            terrain::HILL_FOOT,
            terrain::hill_top()
        ));
    }
}
