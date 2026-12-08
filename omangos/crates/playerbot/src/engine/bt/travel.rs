//! Travel behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs` monolith split).
//!
//! Long-distance travel leaves: take a flight-path taxi, cross a continent (boat/zeppelin/portal),
//! and the general travel-to-destination leaf with its destination blacklist/tracking helpers.
//! Byte-identical: the items move verbatim from `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

use super::{is_self_bot, qtrace};

/// Walk to the nearest flight master, then fly toward `(tx, ty, tz)` on the CURRENT continent — the
/// reusable "approach via taxi" leg shared by [`tick_take_taxi`] (aiming at the travel dest) and the
/// cross-continent boarding-dock leg ([`tick_cross_continent`]). Returns `Running` while walking to
/// the flight master (or while already aloft), and `Success` once the flight starts. When flight
/// genuinely can't get the bot there — no flight master in reach, the flight master is beyond the
/// walkable mesh, or no boardable route exists — it hands off to [`teleport_hop_toward`], the
/// PlayerBots-faithful fallback that blinks the bot a bounded chunk toward the target instead of idling.
fn approach_via_taxi<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    tx: f32,
    ty: f32,
    tz: f32,
) -> BtResult {
    /// How close (yards) to the flight master counts as "standing at it": inside the server's
    /// 5-yard interaction distance (`INTERACTION_DISTANCE`), which boarding checks.
    const AT_MASTER: f32 = 4.0;
    /// Within this of the taxi node, the bot makes for the flight master NPC itself.
    const NEAR_NODE: f32 = 60.0;

    // Already on a flight — let the server fly the bot. Return RUNNING (not Failure) so the travel
    // Sel stops here and does NOT fall through to a `move_to` that would fight the taxi spline and
    // make the bot "glide" off-path. The server owns movement until the flight ends and `on_taxi`
    // clears.
    if ctx.self_on_taxi() {
        return BtResult::Running;
    }
    let pos = ctx.self_pos();

    // Locate the nearest flight master (taxi node), and verify the bot actually has a boardable,
    // affordable flight route that gets it closer to the destination BEFORE walking over. Walking
    // a broke or unroutable bot to the flight master causes an endless ping-pong loop whenever a
    // watching human suppresses `teleport_hop_toward` (walk to flight master -> boarding fails ->
    // walk 9 yd away -> walk back to flight master).
    let Some(node) = ctx.interface.nearest_taxi_node_pos() else {
        return teleport_hop_toward(ctx, tx, ty, tz);
    };
    if !ctx.interface.has_taxi_route_to(pos.map_id, tx, ty, tz) {
        return teleport_hop_toward(ctx, tx, ty, tz);
    }
    // The taxi node is where flights land, not where the flight master stands: the two are 6 yards
    // apart at Splintertree Post and The Sepulcher, outside the 5-yard reach boarding needs. Bots
    // walked to the node, could not board, hopped 150 yards on toward the goal, and walked back to
    // the node, over and over (Blenaku, Totempole and Lazybiscuit on every auction house trip,
    // Silvermoon, 2026-12-05). Near the node, walk to the flight master NPC instead.
    let fm = if (pos.x - node.x).hypot(pos.y - node.y) <= NEAR_NODE {
        ctx.interface
            .get_nearby_npcs(NEAR_NODE, crate::npc_flags::FLIGHTMASTER)
            .iter()
            .map(|&npc| ctx.interface.unit_position(npc))
            .min_by(|a, b| {
                let da = (a.x - node.x).powi(2) + (a.y - node.y).powi(2);
                let db = (b.x - node.x).powi(2) + (b.y - node.y).powi(2);
                da.total_cmp(&db)
            })
            .unwrap_or(node)
    } else {
        node
    };

    // Walk to the flight master first if not already standing at it.
    let fm_dist_sq = (pos.x - fm.x).powi(2) + (pos.y - fm.y).powi(2);
    if fm_dist_sq > AT_MASTER * AT_MASTER {
        // Only commit to the walk if the flight master is genuinely reachable on the resident mesh. A
        // bot deep in a zone interior, beyond nav's ~1500y walkable range from any flight master, is
        // stranded: `move_to` would issue a spline `find_path` can't complete and the bot would idle
        // "walking to flight master" forever. Detect that HONESTLY (a real `find_path` connectivity
        // check) and, since it cannot walk to the taxi either, teleport-hop toward the target instead.
        if !ctx.interface.nav_can_pathfind_to(fm.x, fm.y, fm.z) {
            return teleport_hop_toward(ctx, tx, ty, tz);
        }
        if ctx.interface.move_to(fm.x, fm.y, fm.z) {
            ctx.monitor(format_args!("TAXI: walking to flight master"));
            return BtResult::Running;
        }
        return teleport_hop_toward(ctx, tx, ty, tz);
    }

    // At the flight master — take off toward the target. `take_taxi_toward` is HONEST off-thread (it
    // returns false when no flight master is in reach or no known route exists); when there is no
    // boardable route, teleport-hop toward the target rather than idling at the flight master.
    if ctx.interface.take_taxi_toward(pos.map_id, tx, ty, tz) {
        ctx.monitor(format_args!("TAXI: flight started toward dest"));
        return BtResult::Success;
    }
    teleport_hop_toward(ctx, tx, ty, tz)
}

/// PlayerBots-faithful long-haul travel fallback: when a bot genuinely cannot reach a far *same-continent*
/// destination on foot or by flight (no reachable flight master, no boardable taxi route), teleport
/// it a bounded chunk toward the target instead of idling forever. Hops are spaced by the time
/// running the leg would take (`MoveDelay`), so the trip still costs real travel time, and are
/// suppressed while a real player is close enough to watch the bot pop out (it walks in view instead).
/// Returns `Running` between and at hops (the bot is "en route"), `Success` once it is on top of the
/// target, and `Failure` only when a nearby player means it should stay visible and walk.
///
/// The caller MUST pass a target on the bot's OWN map — a cross-map hop would blink toward another
/// continent's coordinates. Cross-continent travel reaches the far map through the boat/zeppelin
/// machinery, and only the same-continent legs (to the boarding dock, or to a same-map master) hop.
/// upstream: `PlayerBots` `MovementAction::MoveTo` — the `totalDistance > maxDist && !detailedMove &&
/// !HasPlayerNearby(movePosition)` → `bot->TeleportTo(...)` branch, delayed by `MoveDelay`.
pub(crate) fn teleport_hop_toward<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    tx: f32,
    ty: f32,
    tz: f32,
) -> BtResult {
    use crate::engine::blackboard::{Key, Value};

    /// Ground distance covered by one hop — `PlayerBots` `AiPlayerbot.ReactDistance` (`maxDist`).
    const MAX_HOP: f32 = 150.0;
    /// A real player within this range of where the bot stands, or of where the hop lands, would
    /// SEE it vanish or pop up, so it walks in view instead of teleporting: the client's create box
    /// with margin ([`crate::login::population::HUMAN_RENDER_KEEPOUT`]). upstream's gate is
    /// `HasPlayerNearby(movePosition)` at the visibility distance — the landing point only, so a bot
    /// hopping away from a watching player blinked out in front of them (`UPSTREAM_BUGS` U188).
    const OBSERVE: f32 = crate::login::population::HUMAN_RENDER_KEEPOUT;
    /// Base run speed (yd/s) used to price a hop's cooldown, so teleport travel matches run timing —
    /// `PlayerBots` `MoveDelay = distance / GetSpeed(MOVE_RUN)`.
    const RUN_SPEED: f32 = 7.0;

    let now = ctx.server_time_ms;
    // Between hops, hold position: the bot is "covering" the last hop's ground at run speed before the
    // next blink, so a teleport-travelling bot advances at a believable pace instead of skipping the
    // whole map in one tick.
    if now
        < ctx
            .blackboard
            .get_u64(Key::FollowHopCooldownMs)
            .unwrap_or(0)
    {
        return BtResult::Running;
    }
    // Don't blink out where a real player is watching — defer to a smooth walk this tick.
    if ctx.interface.bot_human_player_nearby(OBSERVE) {
        return BtResult::Failure;
    }

    let pos = ctx.self_pos();
    let dx = tx - pos.x;
    let dy = ty - pos.y;
    let dist = dx.hypot(dy);
    if dist <= f32::EPSILON {
        return BtResult::Success;
    }
    // Crop the step to MAX_HOP toward the target (PlayerBots `movePosition.limit(startPosition, maxDist)`).
    let hop = dist.min(MAX_HOP);
    let t = hop / dist;
    let hx = pos.x + dx * t;
    let hy = pos.y + dy * t;
    // Nor pop up in front of one at the landing point (upstream's `HasPlayerNearby(movePosition)`).
    if ctx.interface.human_player_near_point(hx, hy, OBSERVE) {
        return BtResult::Failure;
    }
    // Interpolate z toward the target; the host ground-snaps it to the navmesh on apply.
    let hz = pos.z + (tz - pos.z) * t;
    if !ctx.interface.teleport_to(pos.map_id, hx, hy, hz, 0.0) {
        return BtResult::Failure;
    }
    // Price the next hop by the time it would take to run this leg, so the trip is not instant. The
    // hop is capped at MAX_HOP (150y), so the delay is bounded well within u32 ms.
    let cooldown_ms = u64::from(crate::num::trunc_f32_u32(hop / RUN_SPEED * 1000.0));
    ctx.blackboard
        .set(Key::FollowHopCooldownMs, Value::U64(now + cooldown_ms));
    if is_self_bot(ctx) {
        qtrace(ctx, "taxi: no flight route — teleport-hopping toward dest");
    }
    ctx.monitor(format_args!("TAXI: teleport-hopping toward dest"));
    BtResult::Running
}

/// `Bt::TakeTaxi`. For a *far* blackboard travel destination, route the bot to
/// the nearest flight master and take a multi-hop taxi toward it. Returns
/// `Running` while walking to the flight master, `Success` once the flight
/// starts, and `Failure` (so walking takes over) when the destination is near,
/// the bot is already flying, or no usable flight route exists.
pub(crate) fn tick_take_taxi<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    // A leg longer than this is flown; a shorter one is walked. It MUST sit below the nav's walkable
    // range or a gap opens: `find_path` stitches at most `CROSS_ADT_SPAN` (4) ADTs of 533yd, so a
    // diagonal leg beyond ~1500yd (4·533·√2/2) exceeds the cap and returns None — and if the taxi
    // threshold were higher (it was 2500), such a leg would fall through to WALKING, where the
    // straight-line fallback carries the bot into terrain instead. Aligned to ~1500 so anything the
    // walker can't route is flown instead. Short hops (Deathknell→Brill ~1000yd) still walk.
    const TAXI_MIN_DIST: f32 = 1500.0;
    const TAXI_BLOCKED_MIN_DIST: f32 = 350.0;
    use crate::engine::blackboard::Key;

    // Already on a flight — let the server fly the bot (see `approach_via_taxi`).
    if ctx.self_on_taxi() {
        return BtResult::Running;
    }

    let Some((dx, dy, dz)) = ctx.blackboard.get_vec3(Key::TravelDest) else {
        return BtResult::Failure;
    };

    let pos = ctx.self_pos();

    // A CROSS-MAP destination is the cross-continent machinery's job (boat/zeppelin): the taxi/hop
    // here only ever aims at a point on the bot's OWN continent, so a teleport-hop can't blink toward
    // another map's coordinates. Bail when the recorded dest map isn't this one and let
    // `tick_cross_continent` (the earlier Sel sibling) carry the crossing.
    if ctx
        .blackboard
        .get_u32(Key::TravelDestMap)
        .is_some_and(|m| m != pos.map_id)
    {
        return BtResult::Failure;
    }

    // Only fly for genuinely long journeys (multiple zones) — OR when a shorter journey (>= 350y)
    // is blocked on the navmesh (e.g. Undercity → Silverpine/Hillsbrad, Ironforge → Wetlands,
    // Thunder Bluff → Barrens/Stonetalon) AND the bot has a discovered flight path that lands
    // closer to the destination. Short open walks (Deathknell→Brill) and elevator-only neighbours
    // (Undercity→Tirisfal, Thunder Bluff→Mulgore, where no closer flight node exists) still walk /
    // ride the city elevator instead.
    let dest_dist_sq = (pos.x - dx).powi(2) + (pos.y - dy).powi(2);
    if dest_dist_sq < TAXI_MIN_DIST * TAXI_MIN_DIST {
        let over_mulgore_wall = pos.map_id == 1
            && matches!(ctx.interface.bot_zone_id(), 215 | 1_638)
            && !dest_in_mulgore_bowl(dx, dy);
        let fly_around_block = (over_mulgore_wall
            && ctx.interface.has_taxi_route_to(pos.map_id, dx, dy, dz))
            || (dest_dist_sq >= TAXI_BLOCKED_MIN_DIST * TAXI_BLOCKED_MIN_DIST
                && ctx.interface.has_taxi_route_to(pos.map_id, dx, dy, dz)
                && !ctx.interface.nav_can_pathfind_to(dx, dy, dz));
        if !fly_around_block {
            return BtResult::Failure;
        }
    }

    let res = approach_via_taxi(ctx, dx, dy, dz);
    // If the destination is beyond Detour's walkable range (>= 1,500 yd), we have no affordable
    // flight route, AND a watching human suppressed the teleport hop, don't let an autonomous bot
    // fall through to `tick_travel` and straight-line into ocean/cliffs (e.g. Menethil Harbor bay
    // toward Dun Morogh). Drop & blacklist the unreachable far target so it picks a local spot.
    if res == BtResult::Failure
        && dest_dist_sq >= TAXI_MIN_DIST * TAXI_MIN_DIST
        && !ctx.interface.factory_has_real_player_master()
        && !ctx.interface.nav_can_pathfind_to(dx, dy, dz)
    {
        blacklist_dest(ctx, dx, dy, ctx.server_time_ms);
        ctx.blackboard.clear(Key::TravelDest);
        clear_travel_tracking(ctx);
    }
    res
}

pub(crate) fn tick_cross_continent<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::engine::blackboard::{Key, Value};

    /// How often the (expensive, find_path-backed) cross-continent dock query actually runs. It picks
    /// a REACHABLE boarding dock by pathfinding over every linking transport — ~90ms, the dominant
    /// per-bot tick cost for a bot mid-crossing. That choice doesn't change while the bot walks to the
    /// dock, and the boat dwells ~20-30s at the dock, so re-running it every 200ms tick is pure waste.
    const RECHECK_MS: u64 = 1_500;
    /// Beyond this gap (yards) to the boarding dock, fly instead of walking — kept in lockstep with
    /// `tick_take_taxi`'s `TAXI_MIN_DIST` / the nav's ~1500y walkable range, so a dock the walker
    /// can't route to is flown to instead.
    const CROSS_CONT_DOCK_FLY_DIST: f32 = 1_500.0;

    let Some(dest_map) = ctx.blackboard.get_u32(Key::TravelDestMap) else {
        return BtResult::Failure;
    };
    let self_map = ctx.self_pos().map_id;
    // Same continent — taxi/walk handles it.
    if dest_map == self_map {
        return BtResult::Failure;
    }

    // Throttle: between rechecks just keep Running. The walk-to-dock spline persists on its own and the
    // transport carries an aboard bot, so no per-tick work is needed to keep moving; boarding and
    // disembarking are still detected within RECHECK_MS. Only engaged after a recheck that put the bot
    // in a live crossing state (below), so a "can't board" result is never masked as Running.
    let now = ctx.server_time_ms;
    if now.saturating_sub(ctx.blackboard.get_u64(Key::CrossContRecheckMs).unwrap_or(0)) < RECHECK_MS
    {
        return BtResult::Running;
    }

    let (state, dock) = ctx.interface.cross_continent_travel(dest_map);
    let running = match state {
        // Disembarked on the destination continent — next tick the dest is same-map, taxi/walk takes over.
        1 => {
            ctx.monitor(format_args!("BOAT: disembarked on dest continent"));
            true
        }
        // Riding / just boarded — the core carries the bot across.
        2 | 3 => {
            ctx.monitor(format_args!("BOAT: aboard transport (state={state})"));
            true
        }
        // Head to the boarding dock and wait for the transport. The dock is on the CURRENT continent,
        // but it can be most of a continent away (e.g. a bot in Winterspring boarding the Orgrimmar
        // zeppelin to Eastern Kingdoms). `move_to` alone can't path a multi-zone gap (`find_path`
        // caps ~1500y), so it would idle "walking to dock" forever and never cross — a follower on
        // another continent than its master never arrives. So FLY to a far dock first (same-continent
        // taxi to the nearest flight master → the node nearest the dock), then walk the last leg and
        // board. A near dock still walks.
        4 => match dock {
            Some(d) => {
                let pos = ctx.self_pos();
                let near = (pos.x - d.x).powi(2) + (pos.y - d.y).powi(2)
                    <= CROSS_CONT_DOCK_FLY_DIST * CROSS_CONT_DOCK_FLY_DIST;
                if near {
                    // Dock within walkable range — walk the last leg and wait for the transport.
                    ctx.interface.move_to(d.x, d.y, d.z);
                    ctx.monitor(format_args!("BOAT: walking to dock"));
                    true
                } else {
                    // A far dock (e.g. a wilderness Kalimdor follower boarding the Orgrimmar zeppelin)
                    // is beyond nav's ~1500y walkable range, so `move_to` alone would idle forever.
                    // Walk to a flight master, fly to the node nearest the dock, then walk + board —
                    // the same multi-hop approach `tick_take_taxi` uses. If there is no reachable
                    // flight master / no boardable route, `approach_via_taxi` Fails and we fall through
                    // HONESTLY (the leaf re-evaluates next tick) rather than faking a crossing.
                    match approach_via_taxi(ctx, d.x, d.y, d.z) {
                        BtResult::Running | BtResult::Success => true,
                        BtResult::Failure => false,
                    }
                }
            }
            None => false,
        },
        // 0 = no boardable transport reaches the destination continent; any other value is unexpected —
        // both mean "can't board", so the bot falls through to other travel.
        _ => false,
    };
    if running {
        // Arm the throttle only for a live crossing, so a Failure re-evaluates next tick (and the Sel
        // falls through to taxi/walk) instead of being short-circuited to Running for RECHECK_MS.
        ctx.blackboard.set(Key::CrossContRecheckMs, Value::U64(now));
        BtResult::Running
    } else {
        ctx.blackboard.clear(Key::CrossContRecheckMs);
        BtResult::Failure
    }
}

/// How long (ms) a FAILED travel dest stays suppressed — it was unreachable, and terrain does not
/// change, so the bot should not retry it for a good while.
const FAILED_SUPPRESS_MS: u64 = 120_000;

/// How long (ms) a dest the bot successfully ARRIVED at stays suppressed, so it moves on somewhere
/// new instead of immediately re-selecting where it already is.
///
/// This is what breaks the pacing. Travel candidates are individual creature SPAWN rows, often only
/// 10-40y apart, and the chooser takes the nearest one it is not already standing on (an 8y skip
/// band) while arrival clears the destination at 5y. So a bot arriving at A found A inside the skip
/// band, walked to neighbouring B, and from B found A nearest and eligible again — an endless A-B-A
/// shuffle that reads as "pacing back and forth on the spot". The stall watchdogs never caught it
/// because every leg genuinely completes: there is no lack of progress, only a lack of memory.
///
/// Long enough to leave the local spawn cluster behind, short enough that a bot may work an area
/// again later. Combined with [`DEST_BLACKLIST_RADIUS`] this suppresses the whole camp, not one mob.
const ARRIVED_SUPPRESS_MS: u64 = 90_000;

/// Record a travel dest location as recently UNREACHABLE/unactionable so the
/// chooser skips it for a couple of minutes. Small 3-slot ring.
pub(crate) fn blacklist_dest<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    x: f32,
    y: f32,
    now: u64,
) {
    suppress_dest_for(ctx, x, y, now, FAILED_SUPPRESS_MS);
}

/// Push `(x, y)` into the 3-slot suppression ring for `ttl_ms`, so `dest_blacklisted` skips it (and
/// anything within [`DEST_BLACKLIST_RADIUS`] of it) until then.
///
/// Three slots is the load-bearing detail: a single remembered point breaks no cycle at all (the bot
/// alternates A, B, A, B, forgetting each as it records the other), whereas three defeat both 2- and
/// 3-point shuffles. Once every nearby candidate is suppressed the chooser simply yields, and the
/// bot falls through to fighting/pottering where it stands — the desired outcome, not a stall.
pub(crate) fn suppress_dest_for<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    x: f32,
    y: f32,
    now: u64,
    ttl_ms: u64,
) {
    use crate::engine::blackboard::{Key, Value};
    let idx = ctx.blackboard.get_u32(Key::BlDestIdx).unwrap_or(0) % 3;
    let (kp, km) = match idx {
        0 => (Key::BlDest0, Key::BlDestMs0),
        1 => (Key::BlDest1, Key::BlDestMs1),
        _ => (Key::BlDest2, Key::BlDestMs2),
    };
    ctx.blackboard.set(kp, Value::Vec2(x, y));
    ctx.blackboard
        .set(km, Value::U64(now.saturating_add(ttl_ms)));
    ctx.blackboard
        .set(Key::BlDestIdx, Value::U32((idx + 1) % 3));
}

/// Radius (yards) around a failed travel dest that counts as blacklisted. Sized to cover a whole
/// unreachable POCKET (a mob spawned in a disconnected mesh area / on a ledge), not just the exact
/// coord: a bot that fails to reach one point in the pocket was picking dests ~20-30yd apart all
/// inside it and, with a tight radius, kept re-trying the pocket instead of grinding a REACHABLE
/// spot elsewhere. Wide enough to rule out the pocket, narrow enough not to blanket a whole zone.
const DEST_BLACKLIST_RADIUS: f32 = 40.0;

/// Squared distance under which a STALLED travel dest is treated as "basically arrived but can't close
/// the last bit" — the bot has reached within ~35y and is now circling a just-out-of-reach (off-mesh)
/// point, e.g. a gather node on a rock/ledge it can't path onto. ~35y².
const NEAR_STUCK_BAND_SQ: f32 = 35.0 * 35.0;

/// No-progress window (ms) when the bot is already NEAR the dest ([`NEAR_STUCK_BAND_SQ`]) — give up
/// fast so it stops pacing back and forth between two near-equal partial endpoints and picks a
/// different target. A bot still FAR from its dest keeps the longer [`FAR_STALL_MS`] window, since a
/// long winding path can legitimately plateau in straight-line distance for a while.
const NEAR_STALL_MS: u64 = 5_000;

/// No-progress window (ms) for a bot still far from its dest — the original anti-wedge timeout.
const FAR_STALL_MS: u64 = 12_000;

/// True if `(x,y)` is within [`DEST_BLACKLIST_RADIUS`] of a non-expired blacklisted dest.
pub(crate) fn dest_blacklisted<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    x: f32,
    y: f32,
    now: u64,
) -> bool {
    dest_blacklisted_within(ctx, x, y, now, DEST_BLACKLIST_RADIUS)
}

/// True if `(x,y)` is within `radius` yards of a non-expired blacklisted dest.
pub(crate) fn dest_blacklisted_within<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    x: f32,
    y: f32,
    now: u64,
    radius: f32,
) -> bool {
    use crate::engine::blackboard::Key;
    const SLOTS: [(Key, Key); 3] = [
        (Key::BlDest0, Key::BlDestMs0),
        (Key::BlDest1, Key::BlDestMs1),
        (Key::BlDest2, Key::BlDestMs2),
    ];
    let radius_sq = radius * radius;
    SLOTS.iter().any(
        |&(kp, km)| match (ctx.blackboard.get_vec2(kp), ctx.blackboard.get_u64(km)) {
            (Some((bx, by)), Some(until)) => {
                now < until && (bx - x).powi(2) + (by - y).powi(2) < radius_sq
            }
            _ => false,
        },
    )
}

fn clear_travel_tracking<W: World + 'static>(ctx: &mut TickContext<'_, W>) {
    use crate::engine::blackboard::Key;
    ctx.blackboard.clear(Key::TravelTrack);
    ctx.blackboard.clear(Key::TravelMinDistSq);
}

/// Handle capital-city elevator crossings (Undercity Undervators, Thunder Bluff Mesa Elevators)
/// so bots travelling to/from nearby zones without a separate flight path (Tirisfal Glades,
/// Mulgore) walk to the lift, wait for a car, ride it smoothly between floors, and step off.
fn try_city_elevator<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    dx: f32,
    dy: f32,
    dz: f32,
    now: u64,
) -> Option<BtResult> {
    use crate::engine::blackboard::{Key, Value};
    let (state, landing) = ctx.interface.city_elevator_travel(dx, dy, dz);
    match state {
        1 => {
            ctx.blackboard.set(Key::TravelProgressMs, Value::U64(now));
            ctx.blackboard.set(Key::TravelFailStreak, Value::U32(0));
            ctx.why("stepped off city elevator");
            Some(BtResult::Running)
        }
        2 => {
            ctx.interface.stop_moving();
            ctx.blackboard.set(Key::TravelProgressMs, Value::U64(now));
            ctx.why("riding city elevator");
            Some(BtResult::Running)
        }
        3 => {
            /// Maximum time (ms) to wait at a city elevator landing before treating the lift as
            /// stalled and rescuing/re-picking. Well over one full Thunder Bluff / Undercity lift
            /// cycle (~30 s), so normal waits never trip it while a wedged wait can't last 30 min.
            const ELEVATOR_WAIT_TIMEOUT_MS: u64 = 60_000;
            ctx.interface.stop_moving();
            let waiting_since = if let Some(t) = ctx.blackboard.get_u64(Key::TravelProgressMs) {
                t
            } else {
                ctx.blackboard.set(Key::TravelProgressMs, Value::U64(now));
                now
            };
            if now.saturating_sub(waiting_since) > ELEVATOR_WAIT_TIMEOUT_MS {
                clear_travel_tracking(ctx);
                if try_unstuck_off_mesh(ctx, dx, dy, dz) {
                    ctx.blackboard.set(Key::TravelFailStreak, Value::U32(0));
                    ctx.why("unstuck after waiting for city elevator");
                    return Some(BtResult::Running);
                }
                blacklist_dest(ctx, dx, dy, now);
                ctx.blackboard.clear(Key::TravelDest);
                return Some(ctx.fail_why(format_args!(
                    "waited > {ELEVATOR_WAIT_TIMEOUT_MS}ms for city elevator — blacklisted"
                )));
            }
            ctx.why("waiting for city elevator");
            Some(BtResult::Running)
        }
        4 => {
            let l = landing?;
            let pos = ctx.self_pos();
            let dist = (pos.x - l.x).hypot(pos.y - l.y);
            let dist_sq = dist * dist;
            let same_landing = matches!(
                ctx.blackboard.get_vec2(Key::TravelTrack),
                Some((tx, ty)) if (tx - l.x).abs() < 1.0 && (ty - l.y).abs() < 1.0
            );
            let prev_min = ctx.blackboard.get_f32(Key::TravelMinDistSq);
            if !same_landing || prev_min.is_none() {
                ctx.blackboard.set(Key::TravelTrack, Value::Vec2(l.x, l.y));
                ctx.blackboard
                    .set(Key::TravelMinDistSq, Value::F32(dist_sq));
                ctx.blackboard.set(Key::TravelProgressMs, Value::U64(now));
            } else if prev_min.unwrap_or(f32::MAX).sqrt() - dist > 4.0 {
                // Got >4 yd closer in linear distance (not squared) — real progress.
                ctx.blackboard
                    .set(Key::TravelMinDistSq, Value::F32(dist_sq));
                ctx.blackboard.set(Key::TravelProgressMs, Value::U64(now));
                ctx.blackboard.set(Key::TravelFailStreak, Value::U32(0));
            } else {
                let stalled_ms = now
                    .saturating_sub(ctx.blackboard.get_u64(Key::TravelProgressMs).unwrap_or(now));
                if stalled_ms > FAR_STALL_MS {
                    // Wedged trying to walk to the elevator landing (e.g. a cliff ledge on Thunder
                    // Bluff): escalate `TravelFailStreak` directly and rescue via
                    // `try_unstuck_off_mesh` once streak >= 3. Returning `Some(Failure)` instead
                    // of `None` prevents `tick_travel` from overwriting `TravelTrack` and
                    // resetting the 12 s timer on the next tick.
                    let streak = ctx
                        .blackboard
                        .get_u32(Key::TravelFailStreak)
                        .unwrap_or(0)
                        .saturating_add(1);
                    ctx.blackboard
                        .set(Key::TravelFailStreak, Value::U32(streak));
                    clear_travel_tracking(ctx);
                    if streak >= 3 && try_unstuck_off_mesh(ctx, dx, dy, dz) {
                        ctx.blackboard.set(Key::TravelFailStreak, Value::U32(0));
                        ctx.why("unstuck while walking to city elevator");
                        return Some(BtResult::Running);
                    }
                    blacklist_dest(ctx, dx, dy, now);
                    ctx.blackboard.clear(Key::TravelDest);
                    return Some(ctx.fail_why(format_args!(
                        "no progress to city elevator landing ({:.0}, {:.0}) for {stalled_ms}ms — blacklisted (streak {streak})",
                        l.x, l.y
                    )));
                }
            }
            if ctx.interface.move_to(l.x, l.y, l.z) {
                ctx.why("walking to city elevator");
                Some(BtResult::Running)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Whether `(dx, dy)` lies inside Mulgore's playable mountain bowl on Kalimdor (map 1).
fn dest_in_mulgore_bowl(dx: f32, dy: f32) -> bool {
    (-3_200.0..=-650.0).contains(&dx) && (-1_450.0..=620.0).contains(&dy)
}

/// Mulgore (`zone = 215`) and the ground-level Thunder Bluff ramps (`zone = 1638`, `z < 100`)
/// sit inside a sealed mountain bowl whose only walkable exit is The Great Gate into The Barrens
/// (`-2384, -1881`). Mid-level Horde bots leaving Thunder Bluff for Desolace/Stonetalon/Ashenvale
/// otherwise walk straight north into Mulgore's northern mountain wall (or oscillate at the base
/// of the Thunder Bluff ramps where the zone flips between 1638 and 215). Stage them out along
/// verified road waypoints (< 1,050 yd each) through The Great Gate and north along the Barrens
/// road toward Crossroads (`-437, -2596`) so their straight line never pulls them back west into
/// the Mulgore mountain wall.
fn mulgore_exit_waypoint(
    map_id: u32,
    zone_id: u32,
    x: f32,
    y: f32,
    z: f32,
    dx: f32,
    dy: f32,
) -> Option<(f32, f32, f32)> {
    const ZONE_BARRENS: u32 = 17;
    const ZONE_MULGORE: u32 = 215;
    const ZONE_THUNDER_BLUFF: u32 = 1_638;
    if map_id != 1 {
        return None;
    }
    // Already cleared The Great Gate into southern Barrens, heading for Desolace/Stonetalon
    // across the western mountain wall: follow the Barrens road north to Crossroads so the
    // straight line doesn't drag the bot back west into The Great Gate.
    if zone_id == ZONE_BARRENS && x < -500.0 && y < -1_400.0 && dy > 400.0 {
        return Some(if x < -1_450.0 {
            (-1_410.0, -2_238.0, 92.0)
        } else {
            (-437.1, -2_596.0, 95.9)
        });
    }
    if !matches!(zone_id, ZONE_MULGORE | ZONE_THUNDER_BLUFF) || z >= 100.0 {
        return None;
    }
    // Destinations inside Mulgore's playable bowl walk normally.
    if dest_in_mulgore_bowl(dx, dy) {
        return None;
    }
    Some(if y > -100.0 {
        (-1_777.2, -198.8, -9.3)
    } else if y > -350.0 && x > -2_200.0 {
        (-2_351.7, -393.5, -8.0)
    } else if y > -900.0 {
        (-2_414.0, -962.1, -7.4)
    } else {
        (-2_384.1, -1_880.9, 95.9)
    })
}

fn try_mulgore_exit<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    dx: f32,
    dy: f32,
    dz: f32,
    now: u64,
) -> Option<BtResult> {
    use crate::engine::blackboard::{Key, Value};
    let pos = ctx.self_pos();
    let (wx, wy, wz) = mulgore_exit_waypoint(
        pos.map_id,
        ctx.interface.bot_zone_id(),
        pos.x,
        pos.y,
        pos.z,
        dx,
        dy,
    )?;
    let dist = (pos.x - wx).hypot(pos.y - wy);
    let dist_sq = dist * dist;
    let same_wp = matches!(
        ctx.blackboard.get_vec2(Key::TravelTrack),
        Some((tx, ty)) if (tx - wx).abs() < 1.0 && (ty - wy).abs() < 1.0
    );
    let prev_min = ctx.blackboard.get_f32(Key::TravelMinDistSq);
    if !same_wp || prev_min.is_none() {
        ctx.blackboard.set(Key::TravelTrack, Value::Vec2(wx, wy));
        ctx.blackboard
            .set(Key::TravelMinDistSq, Value::F32(dist_sq));
        ctx.blackboard.set(Key::TravelProgressMs, Value::U64(now));
    } else if prev_min.unwrap_or(f32::MAX).sqrt() - dist > 4.0 {
        ctx.blackboard
            .set(Key::TravelMinDistSq, Value::F32(dist_sq));
        ctx.blackboard.set(Key::TravelProgressMs, Value::U64(now));
        ctx.blackboard.set(Key::TravelFailStreak, Value::U32(0));
    } else {
        let stalled_ms =
            now.saturating_sub(ctx.blackboard.get_u64(Key::TravelProgressMs).unwrap_or(now));
        if stalled_ms > FAR_STALL_MS {
            let streak = ctx
                .blackboard
                .get_u32(Key::TravelFailStreak)
                .unwrap_or(0)
                .saturating_add(1);
            ctx.blackboard
                .set(Key::TravelFailStreak, Value::U32(streak));
            clear_travel_tracking(ctx);
            if streak >= 3 && try_unstuck_off_mesh(ctx, dx, dy, dz) {
                ctx.blackboard.set(Key::TravelFailStreak, Value::U32(0));
                ctx.why("unstuck while exiting Mulgore");
                return Some(BtResult::Running);
            }
            blacklist_dest(ctx, dx, dy, now);
            ctx.blackboard.clear(Key::TravelDest);
            return Some(ctx.fail_why(format_args!(
                "no progress exiting Mulgore via ({wx:.0}, {wy:.0}) for {stalled_ms}ms — streak {streak}"
            )));
        }
    }
    let moved = if ctx
        .settings
        .strategies
        .has_any(crate::bot::settings::StrategyFlags::AVOID_MOBS)
    {
        ctx.interface.move_to_avoiding_mobs(wx, wy, wz, 0)
    } else {
        ctx.interface.move_to(wx, wy, wz)
    };
    if moved {
        ctx.why(format_args!(
            "exiting Mulgore via Great Gate road ({wx:.0}, {wy:.0})"
        ));
        Some(BtResult::Running)
    } else {
        None
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "single straight-line travel execution and stall-unstuck pass"
)]
pub(crate) fn tick_travel<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::engine::blackboard::{Key, Value};

    if super::gathering::is_gather_or_cast_busy(ctx) {
        return BtResult::Failure;
    }

    // No destination set → bail instead of defaulting the coordinates to 0, which would route the
    // bot to world origin (0,0,0) and strand it in the map void. An ungated caller that falls
    // through to `TravelToBlackboard` with no dest (e.g. the world-buff strategy when no buff is
    // needed) must not drag the bot to origin. Mirrors the taxi leaf's `let-else` guard.
    let Some((dx, dy, dz)) = ctx.blackboard.get_vec3(Key::TravelDest) else {
        clear_travel_tracking(ctx);
        return ctx.fail_why("no travel destination");
    };

    let pos = &ctx.self_pos();
    // A destination on ANOTHER map is the boat/zeppelin leg's ([`tick_cross_continent`], an earlier
    // sibling): its coordinates mean nothing on this continent. When that leg could not board, walking
    // "toward" them here walked a straight line across this continent instead — live, from Elwynn
    // into Burning Steppes toward the Mulgore coordinates (-2812, -687). Drop the dest so the chooser
    // picks again.
    if ctx
        .blackboard
        .get_u32(Key::TravelDestMap)
        .is_some_and(|map| map != pos.map_id)
    {
        crate::travel::planner::clear_travel_dest(ctx.blackboard);
        clear_travel_tracking(ctx);
        return ctx.fail_why("travel destination is on another map");
    }
    let dist_sq = (pos.x - dx).powi(2) + (pos.y - dy).powi(2);
    let now = ctx.server_time_ms;

    if dist_sq < 25.0 {
        ctx.blackboard.clear(Key::TravelDest);
        ctx.blackboard.set(Key::TravelFailStreak, Value::U32(0));
        clear_travel_tracking(ctx);
        // Remember where we just got to, or the chooser sends the bot straight back — see
        // `ARRIVED_SUPPRESS_MS`.
        suppress_dest_for(ctx, dx, dy, now, ARRIVED_SUPPRESS_MS);
        ctx.why(format_args!("arrived at ({dx:.0}, {dy:.0})"));
        return BtResult::Success;
    }

    if let Some(res) = try_city_elevator(ctx, dx, dy, dz, now) {
        return res;
    }

    if let Some(res) = try_mulgore_exit(ctx, dx, dy, dz, now) {
        return res;
    }

    // Progress-toward-dest tracking. `move_to` returns true even when it can only
    // reach the navmesh EDGE (re-pathing to the same partial endpoint), so a dest
    // just past the mesh (an off-mesh quest objective) never arrives and never
    // bails — the bot circles ~30y short forever. So if the closest distance to
    // THIS dest hasn't improved for 12s, treat it as unreachable: blacklist it
    // and drop it so ChooseTravelTarget picks a DIFFERENT objective/service.
    let same_dest = matches!(
        ctx.blackboard.get_vec2(Key::TravelTrack),
        Some((tx, ty)) if (tx - dx).abs() < 1.0 && (ty - dy).abs() < 1.0
    );
    let prev_min = ctx.blackboard.get_f32(Key::TravelMinDistSq);
    if !same_dest || prev_min.is_none() {
        ctx.blackboard.set(Key::TravelTrack, Value::Vec2(dx, dy));
        ctx.blackboard
            .set(Key::TravelMinDistSq, Value::F32(dist_sq));
        ctx.blackboard.set(Key::TravelProgressMs, Value::U64(now));
    } else if dist_sq + 16.0 < prev_min.unwrap_or(f32::MAX) {
        // Got >4y closer — real progress, clear any consecutive stall streak.
        ctx.blackboard
            .set(Key::TravelMinDistSq, Value::F32(dist_sq));
        ctx.blackboard.set(Key::TravelProgressMs, Value::U64(now));
        ctx.blackboard.set(Key::TravelFailStreak, Value::U32(0));
    } else {
        // No progress this tick. Give up sooner when the bot is already NEAR the dest but can't close
        // the final gap (circling a just-out-of-reach point — the "paces ~25y short of a gather node,
        // back and forth between two spots" case); keep the longer window when it's still far away (a
        // long path may plateau in straight-line distance for a bit before rounding an obstacle).
        let stalled_ms =
            now.saturating_sub(ctx.blackboard.get_u64(Key::TravelProgressMs).unwrap_or(now));
        let window = if prev_min.is_some_and(|m| m < NEAR_STUCK_BAND_SQ) {
            NEAR_STALL_MS
        } else {
            FAR_STALL_MS
        };
        if stalled_ms > window {
            blacklist_dest(ctx, dx, dy, now);
            ctx.blackboard.clear(Key::TravelDest);
            clear_travel_tracking(ctx);
            let streak = ctx
                .blackboard
                .get_u32(Key::TravelFailStreak)
                .unwrap_or(0)
                .saturating_add(1);
            ctx.blackboard
                .set(Key::TravelFailStreak, Value::U32(streak));
            if streak >= 3 && try_unstuck_off_mesh(ctx, dx, dy, dz) {
                ctx.blackboard.set(Key::TravelFailStreak, Value::U32(0));
                return BtResult::Running;
            }
            if is_self_bot(ctx) {
                qtrace(
                    ctx,
                    "travel: no progress to dest (stalled) — blacklisting, replanning",
                );
            }
            return ctx.fail_why(format_args!(
                "no progress to ({dx:.0}, {dy:.0}) for {stalled_ms}ms — blacklisted (streak {streak})"
            ));
        }
    }

    // With the `avoid mobs` strategy, route the travel leg around nearby hostile mob packs (upstream
    // SetAvoidAreaAction); otherwise step straight toward the destination.
    let moved = if ctx
        .settings
        .strategies
        .has_any(crate::bot::settings::StrategyFlags::AVOID_MOBS)
    {
        ctx.interface.move_to_avoiding_mobs(dx, dy, dz, 0)
    } else {
        ctx.interface.move_to(dx, dy, dz)
    };
    if moved {
        // Do NOT clear `TravelFailStreak` here: off-thread decide always records `BotMoveTo` and
        // returns `true` even when `launch_leg` later finds no route on the map thread. The streak
        // is cleared only on real >4 yd distance progress or arrival above.
        ctx.why(format_args!(
            "travelling to ({dx:.0}, {dy:.0}), {:.0}y left",
            dist_sq.sqrt()
        ));
        return BtResult::Running;
    }

    // Couldn't path there (unreachable / no navmesh route). Blacklist it and drop
    // the destination so ChooseTravelTarget re-plans next tick (a DIFFERENT spot)
    // instead of retrying the same bad one forever.
    blacklist_dest(ctx, dx, dy, now);
    clear_travel_tracking(ctx);
    //
    // NOTE: do NOT teleport here. An earlier attempt to teleport autonomous bots
    // to a NOPATH destination sent the whole population under the map to their
    // deaths — blackboard travel-dest coordinates are not guaranteed to be a
    // safe on-ground position (a NOPATH is often exactly a bad/below-terrain
    // target), so teleporting to them is unsafe. The conservative anti-wedge
    // teleport in bot/tick.rs (gated on a live unit snapshot's position) is the
    // only place allowed to teleport.
    ctx.blackboard.clear(Key::TravelDest);
    let streak = ctx
        .blackboard
        .get_u32(Key::TravelFailStreak)
        .unwrap_or(0)
        .saturating_add(1);
    ctx.blackboard
        .set(Key::TravelFailStreak, Value::U32(streak));
    if streak >= 3 {
        ctx.blackboard.set(
            Key::PreferNearUntilMs,
            Value::U64(ctx.server_time_ms.saturating_add(30_000)),
        );
        ctx.blackboard.set(Key::TravelFailStreak, Value::U32(0));
    }
    ctx.fail_why(format_args!(
        "no path to ({dx:.0}, {dy:.0}) — blacklisted (streak {streak})"
    ))
}

/// Rescue an autonomous bot that has stalled with zero movement across 3 consecutive travel
/// destinations (e.g. trapped underground under a city floor, up on a rooftop, or wedged off-mesh)
/// by moving it onto known-safe walkable ground when no real player is within render distance.
fn try_unstuck_off_mesh<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    dx: f32,
    dy: f32,
    dz: f32,
) -> bool {
    // 600 yd covers every capital interior including Ironforge's Military Ward / Hall of Explorers
    // (531 yd from Ironforge Front Square) and Stormwind Keep (551 yd), matching
    // `CAPITAL_EXCLUSION_YARDS`.
    const CAPITAL_RESCUE_RANGE: f32 = 600.0;
    const CAPITAL_RESCUE_MIN_DIST: f32 = 60.0;
    const CAPITAL_RESCUE_MAX_DZ: f32 = 45.0;
    const TAXI_RESCUE_RANGE: f32 = 1_200.0;
    const TAXI_RESCUE_MIN_DIST: f32 = 40.0;
    const TAXI_RESCUE_MAX_DZ: f32 = 35.0;
    const OBSERVE: f32 = crate::login::population::HUMAN_RENDER_KEEPOUT;

    if ctx.in_combat()
        || is_self_bot(ctx)
        || ctx.interface.factory_has_real_player_master()
        || ctx.interface.bot_human_player_nearby(OBSERVE)
    {
        return false;
    }
    let pos = ctx.self_pos();
    // 1. Inside a capital city: step back onto the capital's known-safe main square/exit unless
    //    we are already right next to it (in which case fall through to `teleport_hop_toward` to
    //    clear the exit bottleneck). Never fall through to the outdoor flight-master rescue while
    //    inside a capital — Ironforge bots in Military/Mystic Ward (531 yd from Front Square) were
    //    repeatedly warped onto Gryth Thurden inside the Great Forge and looped 5,000+ times.
    if ctx.interface.is_in_capital() {
        if let Some((map, sx, sy, sz)) = super::travel_select::nearest_capital_square(
            pos.map_id,
            pos.x,
            pos.y,
            CAPITAL_RESCUE_RANGE,
        ) && (sx - pos.x).hypot(sy - pos.y) > CAPITAL_RESCUE_MIN_DIST
            && (sz - pos.z).abs() <= CAPITAL_RESCUE_MAX_DZ
            && !ctx.interface.human_player_near_point(sx, sy, OBSERVE)
            && ctx.interface.teleport_to(map, sx, sy, sz, 0.0)
        {
            tracing::info!(
                bot = ctx.interface.factory_bot_guid_low(),
                map,
                from_x = pos.x,
                from_y = pos.y,
                from_z = pos.z,
                to_x = sx,
                to_y = sy,
                to_z = sz,
                "silvermoon unstuck: rescued stalled city bot to capital street"
            );
            return true;
        }
        return matches!(
            teleport_hop_toward(ctx, dx, dy, dz),
            BtResult::Running | BtResult::Success
        );
    }
    // 2. Outdoors: step to the nearest same-map flight master only if we aren't already standing
    //    right beside it and it's on a comparable elevation (so a Mulgore or Tirisfal bot isn't
    //    warped up onto Thunder Bluff or down into Undercity); otherwise hop cleanly toward the
    //    outdoor destination.
    if let Some(fm) = ctx.interface.nearest_taxi_node_pos()
        && fm.map_id == pos.map_id
        && (fm.x - pos.x).hypot(fm.y - pos.y) > TAXI_RESCUE_MIN_DIST
        && (fm.x - pos.x).hypot(fm.y - pos.y) <= TAXI_RESCUE_RANGE
        && (fm.z - pos.z).abs() <= TAXI_RESCUE_MAX_DZ
        && !ctx.interface.human_player_near_point(fm.x, fm.y, OBSERVE)
        && ctx.interface.teleport_to(fm.map_id, fm.x, fm.y, fm.z, 0.0)
    {
        tracing::info!(
            bot = ctx.interface.factory_bot_guid_low(),
            map = fm.map_id,
            from_x = pos.x,
            from_y = pos.y,
            from_z = pos.z,
            to_x = fm.x,
            to_y = fm.y,
            to_z = fm.z,
            "silvermoon unstuck: rescued stalled outdoor bot to nearby flight master"
        );
        return true;
    }
    matches!(
        teleport_hop_toward(ctx, dx, dy, dz),
        BtResult::Running | BtResult::Success
    )
}

#[cfg(test)]
mod tests {
    use super::{ARRIVED_SUPPRESS_MS, dest_blacklisted, suppress_dest_for};
    use crate::engine::context::tests::TestCtxOwned;

    /// A destination the bot ARRIVED at must be suppressed, not just a failed one.
    ///
    /// This is the pacing fix. Travel candidates are individual creature spawn rows 10-40y apart;
    /// arrival clears the destination at 5y while re-selection only skips candidates within 8y. So a
    /// bot that arrived at A found A eligible again the moment it stepped over to neighbouring B,
    /// and shuffled A-B-A forever. Nothing caught it because every leg completes: the stall
    /// watchdogs look for a LACK OF PROGRESS, and there was none — only a lack of memory.
    #[test]
    fn an_arrived_at_dest_is_suppressed_so_the_bot_does_not_walk_straight_back() {
        let mut owned = TestCtxOwned::new();
        let now = owned.time_ms;
        let mut ctx = owned.ctx();

        assert!(
            !dest_blacklisted(&ctx, 100.0, 200.0, now),
            "nothing is suppressed to begin with"
        );

        suppress_dest_for(&mut ctx, 100.0, 200.0, now, ARRIVED_SUPPRESS_MS);

        assert!(
            dest_blacklisted(&ctx, 100.0, 200.0, now),
            "the bot must not immediately re-select where it just arrived"
        );
        // A neighbouring spawn inside the same camp is covered too — the shuffle was between
        // adjacent spawn points, so suppressing only the exact coordinate would not break it.
        assert!(dest_blacklisted(&ctx, 120.0, 200.0, now));
        // Somewhere genuinely else stays available, so the bot still has work to go to.
        assert!(!dest_blacklisted(&ctx, 400.0, 200.0, now));
        // And it expires, so an area can be worked again later.
        assert!(!dest_blacklisted(
            &ctx,
            100.0,
            200.0,
            now + ARRIVED_SUPPRESS_MS + 1
        ));
    }

    /// Three slots is what actually breaks the cycle: with a single remembered point the bot
    /// alternates A, B, A, B, forgetting each as it records the other.
    #[test]
    fn the_ring_remembers_enough_points_to_break_a_two_and_three_cycle() {
        let mut owned = TestCtxOwned::new();
        let now = owned.time_ms;
        let mut ctx = owned.ctx();

        for (i, x) in [0.0_f32, 100.0, 200.0].into_iter().enumerate() {
            suppress_dest_for(&mut ctx, x, 0.0, now, ARRIVED_SUPPRESS_MS);
            assert!(
                dest_blacklisted(&ctx, 0.0, 0.0, now),
                "the first point must still be remembered after {i} more arrivals"
            );
        }
        assert!(dest_blacklisted(&ctx, 100.0, 0.0, now));
        assert!(dest_blacklisted(&ctx, 200.0, 0.0, now));
    }

    /// An autonomous bot stuck off-mesh in Stormwind that stalls on 3 consecutive destinations
    /// without moving rescues itself back onto Stormwind's street square when no human is watching.
    #[test]
    fn stalled_off_mesh_city_bot_rescues_to_capital_square_after_three_stalls() {
        use crate::engine::blackboard::{Key, Value};
        use crate::engine::bt_nodes::BtResult;
        use playerbot_world::MockEvent;

        let mut owned = TestCtxOwned::new();
        owned.interface.with_state(|s| s.in_capital = true);
        owned.snap.self_.pos.map_id = 0;
        owned.snap.self_.pos.x = -8_846.4;
        owned.snap.self_.pos.y = 490.7;
        owned.snap.self_.pos.z = 94.0;
        owned.time_ms = 50_000;
        owned
            .blackboard
            .set(Key::TravelDest, Value::Vec3(-9_300.0, 280.0, 70.0));
        owned.blackboard.set(Key::TravelDestMap, Value::U32(0));
        owned
            .blackboard
            .set(Key::TravelTrack, Value::Vec2(-9_300.0, 280.0));
        owned
            .blackboard
            .set(Key::TravelMinDistSq, Value::F32(250_000.0));
        owned
            .blackboard
            .set(Key::TravelProgressMs, Value::U64(30_000));
        owned.blackboard.set(Key::TravelFailStreak, Value::U32(2));

        let mut ctx = owned.ctx();
        let res = super::tick_travel(&mut ctx);
        assert_eq!(res, BtResult::Running);
        assert_eq!(owned.blackboard.get_u32(Key::TravelFailStreak), Some(0));
        let teleports: Vec<_> = owned
            .interface
            .events()
            .iter()
            .filter_map(|e| match e {
                MockEvent::Teleport {
                    map_id, x, y, z, ..
                } => Some((*map_id, *x, *y, *z)),
                _ => None,
            })
            .collect();
        assert_eq!(
            teleports,
            vec![(0, -8_833.4, 625.0, 94.0)],
            "third stall near Stormwind must rescue the bot to Stormwind's street square"
        );
    }

    #[test]
    fn blocked_sub_1500yd_trip_with_taxi_route_takes_flight_master() {
        use crate::engine::blackboard::{Key, Value};
        use crate::engine::bt_nodes::BtResult;
        use playerbot_world::BotPosition;

        let mut owned = TestCtxOwned::new();
        owned.snap.self_.pos = BotPosition {
            x: 1_569.0,
            y: 268.0,
            z: -43.0,
            o: 0.0,
            map_id: 0,
        };
        owned.interface.with_state(|s| {
            s.nearest_taxi_node = Some(BotPosition {
                x: 1_569.0,
                y: 268.0,
                z: -43.0,
                o: 0.0,
                map_id: 0,
            });
            s.has_taxi_route = true;
            s.take_taxi_result = true;
            s.unpathable.push((400.0, 268.0));
        });
        owned
            .blackboard
            .set(Key::TravelDest, Value::Vec3(400.0, 268.0, 50.0));
        owned.blackboard.set(Key::TravelDestMap, Value::U32(0));

        let mut ctx = owned.ctx();
        assert_eq!(
            super::tick_take_taxi(&mut ctx),
            BtResult::Success,
            "blocked <1500y journey with a closer flight node must board the flight master"
        );
    }

    #[test]
    fn city_elevator_waiting_and_riding_does_not_trip_stall_watchdog() {
        use crate::engine::blackboard::{Key, Value};
        use crate::engine::bt_nodes::BtResult;
        use playerbot_world::MockEvent;

        let mut owned = TestCtxOwned::new();
        owned.snap.self_.pos.map_id = 1;
        owned.time_ms = 50_000;
        owned.interface.with_state(|s| {
            s.city_elevator = (3, None); // waiting at landing
        });
        owned
            .blackboard
            .set(Key::TravelDest, Value::Vec3(-1_500.0, 400.0, 20.0));
        owned.blackboard.set(Key::TravelDestMap, Value::U32(1));
        owned
            .blackboard
            .set(Key::TravelTrack, Value::Vec2(-1_500.0, 400.0));
        owned
            .blackboard
            .set(Key::TravelMinDistSq, Value::F32(500_000.0));
        owned
            .blackboard
            .set(Key::TravelProgressMs, Value::U64(10_000));

        let mut ctx = owned.ctx();
        assert_eq!(super::tick_travel(&mut ctx), BtResult::Running);
        assert_eq!(
            owned.blackboard.get_u64(Key::TravelProgressMs),
            Some(50_000),
            "waiting for a city elevator refreshes TravelProgressMs so the stall watchdog never fires"
        );
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|ev| matches!(ev, MockEvent::StopMoving))
        );
    }

    #[test]
    fn stalled_walk_to_city_elevator_escalates_streak_and_rescues_to_capital_square() {
        use crate::engine::blackboard::{Key, Value};
        use crate::engine::bt_nodes::BtResult;
        use playerbot_world::{BotPosition, MockEvent};

        let mut owned = TestCtxOwned::new();
        // Wedged on a Thunder Bluff cliff ledge trying to reach the South Lift landing.
        owned.snap.self_.pos = BotPosition {
            map_id: 1,
            x: -991.1,
            y: 161.7,
            z: 120.8,
            o: 0.0,
        };
        owned.interface.with_state(|s| {
            s.in_capital = true;
            s.city_elevator = (
                4,
                Some(BotPosition {
                    map_id: 1,
                    x: -1_069.2,
                    y: -17.5,
                    z: 140.5,
                    o: 0.0,
                }),
            );
        });

        let mut t = 10_000u64;
        for expected_streak in 1u32..=2 {
            owned
                .blackboard
                .set(Key::TravelDest, Value::Vec3(-2_000.0, 500.0, 60.0));
            owned.blackboard.set(Key::TravelDestMap, Value::U32(1));
            owned.time_ms = t;
            assert_eq!(super::tick_travel(&mut owned.ctx()), BtResult::Running);

            // Advance past FAR_STALL_MS without moving — must fail, clear dest, and bump streak.
            t += super::FAR_STALL_MS + 1_000;
            owned.time_ms = t;
            assert_eq!(super::tick_travel(&mut owned.ctx()), BtResult::Failure);
            assert_eq!(
                owned.blackboard.get_u32(Key::TravelFailStreak),
                Some(expected_streak),
                "stall #{expected_streak} walking to a lift must raise TravelFailStreak"
            );
            assert!(
                owned.blackboard.get_vec3(Key::TravelDest).is_none(),
                "stall #{expected_streak} must clear TravelDest instead of ping-ponging"
            );
        }

        // 3rd stall hits streak >= 3 and triggers `try_unstuck_off_mesh` -> teleport to TB square.
        owned
            .blackboard
            .set(Key::TravelDest, Value::Vec3(-2_000.0, 500.0, 60.0));
        owned.blackboard.set(Key::TravelDestMap, Value::U32(1));
        owned.time_ms = t;
        assert_eq!(super::tick_travel(&mut owned.ctx()), BtResult::Running);

        t += super::FAR_STALL_MS + 1_000;
        owned.time_ms = t;
        assert_eq!(super::tick_travel(&mut owned.ctx()), BtResult::Running);
        assert_eq!(
            owned.blackboard.get_u32(Key::TravelFailStreak),
            Some(0),
            "successful unstuck rescue resets TravelFailStreak"
        );
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|ev| matches!(ev, MockEvent::Teleport { map_id: 1, .. })),
            "3rd elevator-walk stall must rescue the wedged bot onto Thunder Bluff's safe square"
        );
    }

    #[test]
    fn mulgore_bot_heading_to_desolace_exits_south_via_great_gate_road() {
        // Northern Mulgore (Cavol's stuck spot) heading north to Desolace routes south-east first.
        let wp = super::mulgore_exit_waypoint(1, 215, -1_088.4, 369.5, 23.4, -1_200.0, 1_200.0);
        assert_eq!(wp, Some((-1_777.2, -198.8, -9.3)));
        // Past central Mulgore -> Bloodhoof -> East Mulgore -> Camp Taurajo (Great Gate).
        assert_eq!(
            super::mulgore_exit_waypoint(1, 215, -1_780.0, -200.0, -9.0, -1_200.0, 1_200.0),
            Some((-2_351.7, -393.5, -8.0))
        );
        assert_eq!(
            super::mulgore_exit_waypoint(1, 215, -2_350.0, -400.0, -8.0, -1_200.0, 1_200.0),
            Some((-2_414.0, -962.1, -7.4))
        );
        assert_eq!(
            super::mulgore_exit_waypoint(1, 215, -2_410.0, -965.0, -7.4, -1_200.0, 1_200.0),
            Some((-2_384.1, -1_880.9, 95.9))
        );
        // Thunder Bluff zone (1638) at ground level (z < 100) also triggers the exit route so the
        // ramp base doesn't oscillate between Mulgore and Thunder Bluff.
        assert_eq!(
            super::mulgore_exit_waypoint(1, 1_638, -1_280.0, 175.0, 69.0, -1_200.0, 1_200.0),
            Some((-1_777.2, -198.8, -9.3))
        );
        // Once in southern Barrens (zone 17) heading for Desolace, stage north to Crossroads
        // instead of cutting back west into The Great Gate.
        assert_eq!(
            super::mulgore_exit_waypoint(1, 17, -2_384.1, -1_880.9, 95.9, -1_200.0, 1_200.0),
            Some((-1_410.0, -2_238.0, 92.0))
        );
        // Destinations inside Mulgore or bots already at Crossroads are unaffected.
        assert_eq!(
            super::mulgore_exit_waypoint(1, 215, -1_088.4, 369.5, 23.4, -2_300.0, -350.0),
            None
        );
        assert_eq!(
            super::mulgore_exit_waypoint(1, 17, -437.1, -2_596.0, 95.9, -1_200.0, 1_200.0),
            None
        );
    }

    #[test]
    fn outdoor_tirisfal_bot_is_never_pulled_back_underground_into_undercity() {
        use crate::engine::blackboard::{Key, Value};
        use crate::engine::bt_nodes::BtResult;
        use playerbot_world::{BotPosition, MockEvent};

        let mut owned = TestCtxOwned::new();
        owned.snap.self_.pos = BotPosition {
            x: 1_870.0,
            y: 302.0,
            z: 62.0,
            o: 0.0,
            map_id: 0,
        };
        owned.interface.with_state(|s| {
            s.in_capital = false;
            s.nearest_taxi_node = Some(BotPosition {
                x: 1_569.0,
                y: 268.0,
                z: -43.0,
                o: 0.0,
                map_id: 0,
            });
        });
        owned.time_ms = 50_000;
        owned
            .blackboard
            .set(Key::TravelDest, Value::Vec3(2_200.0, 400.0, 50.0));
        owned.blackboard.set(Key::TravelDestMap, Value::U32(0));
        owned
            .blackboard
            .set(Key::TravelTrack, Value::Vec2(2_200.0, 400.0));
        owned
            .blackboard
            .set(Key::TravelMinDistSq, Value::F32(100_000.0));
        owned
            .blackboard
            .set(Key::TravelProgressMs, Value::U64(30_000));
        owned.blackboard.set(Key::TravelFailStreak, Value::U32(2));

        let mut ctx = owned.ctx();
        assert_eq!(super::tick_travel(&mut ctx), BtResult::Running);
        let teleports: Vec<_> = owned
            .interface
            .events()
            .iter()
            .filter_map(|e| match e {
                MockEvent::Teleport { x, y, z, .. } => Some((*x, *y, *z)),
                _ => None,
            })
            .collect();
        assert_eq!(teleports.len(), 1);
        let (tx, _ty, tz) = teleports.first().copied().expect("one hop teleport");
        assert!(
            tx > 1_870.0 && tz > 20.0,
            "outdoor Tirisfal bot must hop outward instead of being yanked underground into Undercity: {teleports:?}"
        );
    }

    #[test]
    fn broke_or_unroutable_bot_does_not_walk_to_flight_master_when_human_watches() {
        use crate::engine::blackboard::{Key, Value};
        use crate::engine::bt_nodes::BtResult;
        use playerbot_world::BotPosition;

        let mut owned = TestCtxOwned::new();
        owned.snap.human_player_nearby = true;
        owned.snap.self_.pos = BotPosition {
            x: -3_816.0,
            y: -787.0,
            z: 11.0,
            o: 0.0,
            map_id: 0,
        };
        owned.interface.with_state(|s| {
            s.nearest_taxi_node = Some(BotPosition {
                x: -3_792.0,
                y: -783.0,
                z: 9.1,
                o: 0.0,
                map_id: 0,
            });
            s.has_taxi_route = false; // e.g. cannot afford fare
            s.take_taxi_result = false;
            s.can_reach_default = false; // Dun Morogh across mountains is unpathable
        });
        owned
            .blackboard
            .set(Key::TravelDest, Value::Vec3(-5_451.6, -617.3, 394.5));
        owned.blackboard.set(Key::TravelDestMap, Value::U32(0));
        {
            let mut ctx = owned.ctx();
            assert_eq!(super::tick_take_taxi(&mut ctx), BtResult::Failure);
        }
        assert!(
            owned.interface.events().is_empty(),
            "broke bot must not walk back toward Shellei Brondir or blink while watched"
        );
        assert!(
            owned.blackboard.get_vec3(Key::TravelDest).is_none(),
            "unreachable >1500yd dest must be dropped & blacklisted instead of walking into the bay"
        );
    }

    #[test]
    fn ironforge_interior_unstuck_rescues_to_front_square_not_flight_master() {
        use playerbot_world::{BotPosition, MockEvent};

        let mut owned = TestCtxOwned::new();
        owned.snap.human_player_nearby = false;
        owned.snap.self_.pos = BotPosition {
            x: -4_630.0,
            y: -1_280.0,
            z: 503.0,
            o: 0.0,
            map_id: 0,
        };
        owned.interface.with_state(|s| {
            s.in_capital = true;
            // Gryth Thurden (Ironforge flight master) inside the Great Forge.
            s.nearest_taxi_node = Some(BotPosition {
                x: -4_821.8,
                y: -1_155.4,
                z: 502.2,
                o: 0.0,
                map_id: 0,
            });
        });
        {
            let mut ctx = owned.ctx();
            assert!(super::try_unstuck_off_mesh(
                &mut ctx, -5_600.0, -500.0, 396.0
            ));
        }
        let teleports: Vec<(f32, f32)> = owned
            .interface
            .events()
            .into_iter()
            .filter_map(|e| match e {
                MockEvent::Teleport { x, y, .. } => Some((x, y)),
                _ => None,
            })
            .collect();
        assert_eq!(
            teleports,
            vec![(-4_981.2, -881.5)],
            "stalled bot in Ironforge Military/Mystic Ward (531 yd away) must rescue to Ironforge Front Square, not Gryth Thurden"
        );
    }
}
