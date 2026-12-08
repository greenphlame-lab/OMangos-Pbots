//! Plausible questing (design D23): a free bot whose purpose is
//! [`QuestHub`](crate::bot::purpose::Purpose::QuestHub) works the spots the zone's quests send
//! players to, without a quest log.
//!
//! The loop, one spot at a time:
//! 1. **Pick a spot** — the nearest quest destinations from the travel index (the quests' kill,
//!    use and loot objectives, and now and then a quest giver's hub), filtered host-side to quests a
//!    lone bot of its level and side would be on. A random one of the nearest few, never the spot it
//!    just left and never one it recently failed to reach.
//! 2. **Walk there** (the shared travel leg, `tick_travel`, with its stall watchdog).
//! 3. **Work it** — fight the objective mobs there first (any other safe mob after them), loot (the
//!    upkeep tree's `loot_corpses`), use the quest object at an object spot, rest between pulls
//!    (`rest` in the World tree eats and drinks; without food it waits). At a quest giver it just
//!    stands a moment, as a player reading the quest text.
//! 4. **Move on** after `spot_kills_min..=spot_kills_max` kills there, `spot_max_secs` at the spot,
//!    or `spot_empty_secs` with nothing left to fight.
//!
//! After `kills_before_town` kills, or with full bags, the purpose itself sends the bot back to
//! town (`bot::purpose`). Every pull goes through the wild-solo safety (`world::wild`).
//!
//! upstream: the quest-objective half of `ChooseTravelTargetAction` (`getQuestTarget` →
//! `QuestObjectiveTravelDestination`) and `GrindTargetValue`'s "needed for quest" preference — the
//! quest log those read is replaced by the quest data alone.

use crate::bot::purpose::Purpose;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::blackboard::{
    Key, QUEST_SPOT_ROLE_OBJECTIVE, QUEST_SPOT_ROLE_PICKUP, QUEST_SPOT_ROLE_TURNIN, Value,
};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::travel::destination::TravelPurpose;
use playerbot_world::{UnitHandle, World};

/// Destinations read per spot search (nearest first).
const SPOT_QUERY: u32 = 40;
/// A new spot is picked at random among this many nearest candidates.
const SPOT_PICK_FROM: usize = 6;
/// Within this many yards of the spot the bot has arrived.
const ARRIVE_RADIUS: f32 = 20.0;
/// The area a spot covers: mobs and objects within this many yards of it belong to it.
const SPOT_RADIUS: f32 = 45.0;
/// A wild solo bot walking to its spot stops this far out (yards) once it has a mob to pull, or
/// would walk into a mob's reach: it works the spot from its edge ([`at_the_edge`]).
const EDGE_RADIUS: f32 = SPOT_RADIUS + 25.0;
/// How far round the bot (yards) a mob may stand and still have it inside its aggro reach — past
/// the widest level-scaled aggro distance (45) plus both bodies and the margin.
const AGGRO_SCAN_RADIUS: f32 = 60.0;
/// The next spot is at least this far from the current and the previous one.
const MOVE_ON_DISTANCE: f32 = 60.0;
/// Max time (ms) a bot spends at a quest giver / turn-in hub before moving on (enough to walk
/// from `ARRIVE_RADIUS` into interaction range, dwell, and turn in / accept quests).
const GIVER_VISIT_MS: u64 = 15_000;
/// Minimum pause (ms) at a quest giver once all available turn-ins and pickups are done.
const GIVER_DONE_PAUSE_MS: u64 = 2_000;
/// One spot in this many is a quest giver's hub when the bot already has active objectives here.
const GIVER_ONE_IN: u32 = 5;
/// One spot in this many is a quest giver's hub when none of the bot's active quests have an
/// objective in range (encourages picking up local quests promptly).
const GIVER_NEED_ONE_IN: u32 = 2;
/// How far (yards) a bot searches on the current map to turn in a completed quest from its log.
const TURN_IN_SEARCH_RANGE: f32 = 2_500.0;
/// Kill cap while working an objective for an active incomplete quest in the bot's log — high
/// enough to finish 10–15 kill/drop Vanilla quests instead of leaving after 3–6 kills.
const ACTIVE_QUEST_MAX_KILLS: u32 = 25;
/// Within this many yards of a quest object the bot uses it.
const OBJECT_REACH: f32 = 4.0;
/// How long (ms) the bot stands at a quest object before using it.
const OBJECT_DWELL_MS: u64 = 1_500;
/// An objective mob is preferred over a closer non-objective one by this many yards.
const OBJECTIVE_PREFERENCE: f32 = 25.0;

/// The `quest_hub` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "quest_hub",
        // Above the generic travel chooser (300) — a questing bot walks to its quest spots, not to
        // grind-relocation points — and below the opportunistic swat of a mob in its path (400).
        placements: &[(Tree::FreeTime, 350)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "work_quest_spot",
                handler: tick_quest_hub,
                display_text: Some("questing"),
            }))
            .when(Bt::Custom(BehaviorLeaf {
                label: "purpose_is_quest_hub",
                handler: purpose_is_quest_hub,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
        },
    }
}

/// Whether the bot's purpose is questing.
fn purpose_is_quest_hub<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let purpose = Purpose::from_u32(ctx.blackboard.get_u32(Key::BotPurpose).unwrap_or(u32::MAX));
    if purpose == Purpose::QuestHub {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// One tick of the quest-spot loop (see the module docs).
pub(crate) fn tick_quest_hub<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if crate::engine::bt::is_gather_or_cast_busy(ctx) {
        return BtResult::Failure;
    }
    let now = ctx.server_time_ms;
    let wild = crate::engine::bt::wild_solo(ctx);

    // Rested first: a wild bot below the pull line — or carrying Resurrection Sickness — waits (the
    // World tree's `rest` eats and drinks when it has food; without, `wild_rest` sits it down).
    if wild
        && !crate::world::wild::fit_to_pull(
            &*ctx.interface,
            ctx.bot_handle,
            ctx.self_hp_pct(),
            ctx.self_mana_pct(),
            ctx.self_power_type() == 0 && ctx.self_max_mana() > 0,
        )
    {
        ctx.interface.stop_moving();
        ctx.why("resting before the next pull");
        return BtResult::Running;
    }

    if spot(ctx).is_none_or(|_| spot_done(ctx, now)) {
        finish_spot(ctx);
        if !choose_spot(ctx, now) {
            ctx.blackboard
                .set(Key::QuestHubSearchFailedMs, Value::U64(now));
            return ctx.fail_why("no quest spot in range");
        }
        ctx.blackboard.clear(Key::QuestHubSearchFailedMs);
    }
    let Some((sx, sy, sz)) = spot(ctx) else {
        return BtResult::Failure;
    };

    // Walk there.
    if ctx.blackboard.get_u64(Key::QuestHubSpotSinceMs).is_none() {
        let me = ctx.self_pos();
        if (me.x - sx).powi(2) + (me.y - sy).powi(2) <= ARRIVE_RADIUS * ARRIVE_RADIUS
            || (wild && at_the_edge(ctx, (sx, sy)))
        {
            crate::travel::planner::clear_travel_dest(ctx.blackboard);
            ctx.blackboard
                .set(Key::QuestHubSpotSinceMs, Value::U64(now));
            ctx.blackboard
                .set(Key::QuestHubSpotLastFightMs, Value::U64(now));
        } else {
            if ctx.blackboard.get_vec3(Key::TravelDest).is_none() {
                let map = ctx
                    .blackboard
                    .get_u32(Key::QuestHubSpotMap)
                    .unwrap_or(me.map_id);
                ctx.blackboard.set(Key::TravelDest, Value::Vec3(sx, sy, sz));
                ctx.blackboard.set(Key::TravelDestMap, Value::U32(map));
            }
            if matches!(
                crate::engine::bt::tick_take_taxi(ctx),
                BtResult::Running | BtResult::Success
            ) {
                return BtResult::Running;
            }
            return match crate::engine::bt::tick_travel(ctx) {
                BtResult::Failure => {
                    // The travel leg gave up on the spot (unreachable: blacklisted): pick another.
                    clear_spot(ctx);
                    BtResult::Failure
                }
                _ => BtResult::Running,
            };
        }
    }

    work_spot(ctx, now, (sx, sy), wild)
}

/// The current spot, if any.
fn spot<W: World + 'static>(ctx: &TickContext<'_, W>) -> Option<(f32, f32, f32)> {
    ctx.blackboard.get_vec3(Key::QuestHubSpot)
}

/// The signed entry of the current spot: a creature (+) or a gameobject (-); `0` for a quest
/// giver's hub.
fn spot_entry<W: World + 'static>(ctx: &TickContext<'_, W>) -> i32 {
    ctx.blackboard
        .get_u32(Key::QuestHubSpotEntry)
        .map_or(0, u32::cast_signed)
}

/// Whether the bot is done with its spot: enough kills, too long there, or nothing left to fight.
fn spot_done<W: World + 'static>(ctx: &TickContext<'_, W>, now: u64) -> bool {
    let cfg = &crate::config::get().wild;
    let Some(arrived) = ctx.blackboard.get_u64(Key::QuestHubSpotSinceMs) else {
        return false;
    };
    let goal = ctx
        .blackboard
        .get_u32(Key::QuestHubSpotKillGoal)
        .unwrap_or(0);
    let at_spot = now.saturating_sub(arrived);
    if goal == 0 {
        let giver_done = ctx.blackboard.get_bool(Key::QuestHubSpotObjectUsed) == Some(true);
        return at_spot >= GIVER_VISIT_MS || (giver_done && at_spot >= GIVER_DONE_PAUSE_MS);
    }
    let kills = ctx.blackboard.get_u32(Key::QuestHubSpotKills).unwrap_or(0);
    let last_fight = ctx
        .blackboard
        .get_u64(Key::QuestHubSpotLastFightMs)
        .unwrap_or(arrived);
    let active_quest_id = ctx
        .blackboard
        .get_u32(Key::QuestHubSpotQuestId)
        .unwrap_or(0);
    if active_quest_id != 0
        && let Some(entry) = ctx
            .interface
            .get_quest_log()
            .iter()
            .find(|q| q.quest_id == active_quest_id)
    {
        if entry.complete {
            // Active quest just finished — leave the camp immediately and go turn it in!
            return true;
        }
        // Still working an active incomplete quest in our log: stay past the generic 3-6 kill cap
        // so 10-15 kill/drop Vanilla quests actually finish instead of being abandoned halfway.
        let kill_cap = goal.max(ACTIVE_QUEST_MAX_KILLS);
        let max_ms = u64::from(cfg.spot_max_secs).saturating_mul(3_000);
        return kills >= kill_cap
            || at_spot >= max_ms
            || now.saturating_sub(last_fight) >= u64::from(cfg.spot_empty_secs) * 1_000;
    }
    kills >= goal
        || at_spot >= u64::from(cfg.spot_max_secs) * 1_000
        || now.saturating_sub(last_fight) >= u64::from(cfg.spot_empty_secs) * 1_000
}

/// Remember the spot being left (so the next pick moves on) and drop it.
fn finish_spot<W: World + 'static>(ctx: &mut TickContext<'_, W>) {
    if let Some((x, y, z)) = spot(ctx) {
        ctx.blackboard
            .set(Key::QuestHubLastSpot, Value::Vec3(x, y, z));
    }
    clear_spot(ctx);
}

/// Drop the current spot (and its travel leg).
fn clear_spot<W: World + 'static>(ctx: &mut TickContext<'_, W>) {
    clear_spot_keys(ctx.blackboard);
}

/// Drop the current quest spot and, when the bot is walking to it, that travel leg too — for a bot
/// leaving the quest-hub purpose (`bot::purpose`), so no other behaviour walks it on to a spot it
/// no longer works.
pub(crate) fn clear_spot_keys(bb: &mut crate::engine::blackboard::Blackboard) {
    if let (Some((sx, sy, _)), Some((tx, ty, _))) =
        (bb.get_vec3(Key::QuestHubSpot), bb.get_vec3(Key::TravelDest))
        && (sx - tx).abs() < 1.0
        && (sy - ty).abs() < 1.0
    {
        crate::travel::planner::clear_travel_dest(bb);
    }
    for key in [
        Key::QuestHubSpot,
        Key::QuestHubSpotMap,
        Key::QuestHubSpotEntry,
        Key::QuestHubSpotQuestId,
        Key::QuestHubSpotRole,
        Key::QuestHubSpotSinceMs,
        Key::QuestHubSpotKills,
        Key::QuestHubSpotKillGoal,
        Key::QuestHubSpotLastFightMs,
        Key::QuestHubSpotObjectUsed,
    ] {
        bb.clear(key);
    }
}

/// Search up to [`TURN_IN_SEARCH_RANGE`] on the current map for turn-in NPCs matching any
/// completed quest in the bot's log (unfiltered by level so completed grey quests still hand in).
fn wide_turn_in_dests<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    completed_ids: &[u32],
    now: u64,
) -> Vec<playerbot_world::BotTravelDest> {
    if completed_ids.is_empty() {
        return Vec::new();
    }
    let me = ctx.self_pos();
    let last = ctx.blackboard.get_vec3(Key::QuestHubLastSpot);
    let move_on_sq = MOVE_ON_DISTANCE * MOVE_ON_DISTANCE;
    let avoid_map = ctx.blackboard.get_u32(Key::AvoidMap);
    let avoid_spots: Vec<(f32, f32)> = [Key::AvoidSpot1, Key::AvoidSpot2]
        .into_iter()
        .filter_map(|key| ctx.blackboard.get_vec3(key))
        .map(|(x, y, _)| (x, y))
        .collect();
    let avoid_radius_sq = crate::bot::recovery::AVOID_RADIUS * crate::bot::recovery::AVOID_RADIUS;
    ctx.interface
        .find_travel_dests(TravelPurpose::QUEST_TAKER.bits(), TURN_IN_SEARCH_RANGE, 60)
        .iter()
        .filter(|d| {
            d.map_id == me.map_id
                && completed_ids.contains(&d.quest_id)
                && !crate::engine::bt::turn_in_on_cooldown(ctx, d.quest_id, now)
                && !crate::engine::bt::dest_blacklisted(ctx, d.x, d.y, now)
                && !(avoid_map == Some(d.map_id)
                    && avoid_spots.iter().any(|&(sx, sy)| {
                        (d.x - sx).powi(2) + (d.y - sy).powi(2) <= avoid_radius_sq
                    }))
                && last
                    .is_none_or(|(lx, ly, _)| (d.x - lx).powi(2) + (d.y - ly).powi(2) > move_on_sq)
        })
        .copied()
        .collect()
}

/// Partition nearby quest destinations into the winning candidate pool and its spot role
/// (`QUEST_SPOT_ROLE_TURNIN`, `_PICKUP`, or `_OBJECTIVE`), or `None` if there is no work in range.
fn select_spot_pool<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    usable: &[playerbot_world::BotTravelDest],
    now: u64,
) -> Option<(Vec<playerbot_world::BotTravelDest>, u32)> {
    let quest_log = ctx.interface.get_quest_log();
    let completed_ids: Vec<u32> = quest_log
        .iter()
        .filter(|q| {
            q.complete
                && q.quest_id != 0
                && !crate::engine::bt::turn_in_on_cooldown(ctx, q.quest_id, now)
        })
        .map(|q| q.quest_id)
        .collect();
    let active_ids: Vec<u32> = quest_log
        .iter()
        .filter(|q| !q.complete && q.quest_id != 0)
        .map(|q| q.quest_id)
        .collect();
    let mut turn_ins: Vec<_> = usable
        .iter()
        .filter(|d| {
            d.purpose & (TravelPurpose::QUEST_TAKER | TravelPurpose::QUEST_GIVER).bits() != 0
                && completed_ids.contains(&d.quest_id)
        })
        .copied()
        .collect();
    if turn_ins.is_empty() && !completed_ids.is_empty() {
        turn_ins = wide_turn_in_dests(ctx, &completed_ids, now);
    }
    let objectives: Vec<_> = usable
        .iter()
        .filter(|d| d.purpose & TravelPurpose::QUEST_ALL_OBJ.bits() != 0)
        .copied()
        .collect();
    let active_objectives: Vec<_> = objectives
        .iter()
        .filter(|d| d.quest_id != 0 && active_ids.contains(&d.quest_id))
        .copied()
        .collect();
    let givers: Vec<_> = usable
        .iter()
        .filter(|d| {
            d.purpose & TravelPurpose::QUEST_GIVER.bits() != 0
                && (d.quest_id == 0 || !quest_log.iter().any(|q| q.quest_id == d.quest_id))
        })
        .copied()
        .collect();
    // Quest givers alone are no place to quest: a bot whose town visit ended in a capital found
    // only the city's givers in range (no objective of its level there) and hopped between them for
    // good, "questing" in town. With no objective (and no completed turn-in) in range the search
    // fails, so the purpose sends the bot travelling to an area with work for its level.
    if turn_ins.is_empty() && objectives.is_empty() {
        return None;
    }
    let giver_chance = if active_objectives.is_empty() {
        GIVER_NEED_ONE_IN
    } else {
        GIVER_ONE_IN
    };
    if !turn_ins.is_empty() {
        Some((turn_ins, QUEST_SPOT_ROLE_TURNIN))
    } else if !givers.is_empty() && ctx.interface.random_u32(1, giver_chance) == giver_chance {
        Some((givers, QUEST_SPOT_ROLE_PICKUP))
    } else if !active_objectives.is_empty() {
        Some((active_objectives, QUEST_SPOT_ROLE_OBJECTIVE))
    } else {
        Some((objectives, QUEST_SPOT_ROLE_OBJECTIVE))
    }
}

/// Pick the next spot: turn in a completed quest in range first, then work objectives for active
/// quests in the log, or pick a nearby quest objective / quest giver hub. With no completed
/// turn-in and no objective in range, returns `false` (givers alone are no questing area).
fn choose_spot<W: World + 'static>(ctx: &mut TickContext<'_, W>, now: u64) -> bool {
    let _ = crate::engine::bt::tick_abandon_grey_quests(ctx);
    let cfg = &crate::config::get().wild;
    let me = ctx.self_pos();
    let last = ctx.blackboard.get_vec3(Key::QuestHubLastSpot);
    let dests = crate::engine::bt::travel_select::level_fit_travel_dests(
        ctx,
        (TravelPurpose::QUEST_ALL_OBJ | TravelPurpose::QUEST_GIVER | TravelPurpose::QUEST_TAKER)
            .bits(),
        cfg.quest_hub_range,
        SPOT_QUERY,
    );
    let move_on_sq = MOVE_ON_DISTANCE * MOVE_ON_DISTANCE;
    let usable: Vec<_> = dests
        .iter()
        .filter(|d| {
            d.map_id == me.map_id
                && last
                    .is_none_or(|(lx, ly, _)| (d.x - lx).powi(2) + (d.y - ly).powi(2) > move_on_sq)
                && !crate::engine::bt::dest_blacklisted(ctx, d.x, d.y, now)
        })
        .copied()
        .collect();
    let Some((pool, role)) = select_spot_pool(ctx, &usable, now) else {
        return false;
    };
    let is_giver_spot = role != QUEST_SPOT_ROLE_OBJECTIVE;
    let reach = pool.len().min(SPOT_PICK_FROM);
    let top = u32::try_from(reach - 1).unwrap_or(0);
    let pick = usize::try_from(ctx.interface.random_u32(0, top)).unwrap_or(0);
    let Some(dest) = pool.get(pick.min(reach - 1)).copied() else {
        return false;
    };
    let goal = if is_giver_spot {
        0
    } else {
        let (lo, hi) = (
            cfg.spot_kills_min.max(1),
            cfg.spot_kills_max.max(cfg.spot_kills_min.max(1)),
        );
        ctx.interface.random_u32(lo, hi).clamp(lo, hi)
    };
    let bb = &mut *ctx.blackboard;
    bb.set(Key::QuestHubSpot, Value::Vec3(dest.x, dest.y, dest.z));
    bb.set(Key::QuestHubSpotMap, Value::U32(dest.map_id));
    bb.set(
        Key::QuestHubSpotEntry,
        Value::U32(if is_giver_spot {
            0
        } else {
            dest.entry.cast_unsigned()
        }),
    );
    bb.set(Key::QuestHubSpotQuestId, Value::U32(dest.quest_id));
    bb.set(Key::QuestHubSpotRole, Value::U32(role));
    bb.set(Key::QuestHubSpotKillGoal, Value::U32(goal));
    bb.set(Key::QuestHubSpotKills, Value::U32(0));
    bb.clear(Key::QuestHubSpotSinceMs);
    bb.clear(Key::QuestHubSpotObjectUsed);
    let kind_label = match role {
        QUEST_SPOT_ROLE_TURNIN => "a quest turn-in",
        QUEST_SPOT_ROLE_PICKUP => "a quest giver",
        _ => "an objective",
    };
    ctx.why(format_args!(
        "next quest spot: {kind_label} for quest {} at ({:.0}, {:.0})",
        dest.quest_id, dest.x, dest.y
    ));
    true
}

/// Interact with a nearby quest giver or turn-in NPC when at a giver spot: hand in completed
/// quests first, then accept available quests (if `auto_accept_quest` is enabled). Marks
/// `QuestHubSpotObjectUsed` once no nearby giver has further turn-ins or pickups.
fn work_giver_spot<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    match crate::engine::bt::tick_turn_in_quest(ctx) {
        BtResult::Running => {
            ctx.why("turning in quest");
            return BtResult::Running;
        }
        BtResult::Success => {
            ctx.why("turned in quest");
            return BtResult::Running;
        }
        BtResult::Failure => {}
    }
    if ctx.settings.auto_accept_quest {
        match crate::engine::bt::tick_accept_quests(ctx) {
            BtResult::Running => {
                ctx.why("picking up quest");
                return BtResult::Running;
            }
            BtResult::Success => {
                ctx.why("accepted quest");
                return BtResult::Running;
            }
            BtResult::Failure => {}
        }
    }
    ctx.blackboard
        .set(Key::QuestHubSpotObjectUsed, Value::Bool(true));
    ctx.interface.stop_moving();
    ctx.why("at a quest giver");
    BtResult::Running
}

/// Walk up to and talk to a nearby friendly "speak to" quest-objective NPC, if one is in sight.
fn try_talk_to_quest_npc<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> Option<BtResult> {
    let npc = ctx.nearby.iter().copied().find(|&u| {
        !ctx.interface.can_attack(u)
            && ctx
                .interface
                .is_quest_objective_creature(ctx.interface.unit_npc_entry(u))
    })?;
    if ctx.interface.unit_distance(npc) > 5.0 {
        let p = ctx.interface.unit_position(npc);
        return if ctx.interface.move_to(p.x, p.y, p.z) {
            ctx.why("walking to quest NPC");
            Some(BtResult::Running)
        } else {
            None
        };
    }
    if ctx.interface.talk_to_nearby_quest_npc(0.0) {
        ctx.why("spoke to quest NPC");
        Some(BtResult::Running)
    } else {
        None
    }
}

/// At the spot: turn in / accept quests at a giver hub, loot quest containers / talk to quest
/// NPCs / use quest objects, fight its mobs, or wait for them to respawn.
fn work_spot<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    now: u64,
    center: (f32, f32),
    wild: bool,
) -> BtResult {
    let entry = spot_entry(ctx);
    let goal = ctx
        .blackboard
        .get_u32(Key::QuestHubSpotKillGoal)
        .unwrap_or(0);
    if goal == 0 {
        return work_giver_spot(ctx);
    }
    // Complete nearby quest containers (crates/chests/stashes), friendly "speak to" NPCs, and
    // active-quest gameobjects before falling through to combat pulls.
    match crate::engine::bt::tick_loot_quest_container(ctx) {
        BtResult::Running | BtResult::Success => {
            ctx.blackboard
                .set(Key::QuestHubSpotLastFightMs, Value::U64(now));
            return BtResult::Running;
        }
        BtResult::Failure => {}
    }
    if let Some(result) = try_talk_to_quest_npc(ctx) {
        ctx.blackboard
            .set(Key::QuestHubSpotLastFightMs, Value::U64(now));
        return result;
    }
    if ctx.interface.use_nearby_quest_object(25.0) {
        ctx.blackboard
            .set(Key::QuestHubSpotLastFightMs, Value::U64(now));
        ctx.why("used quest object");
        return BtResult::Running;
    }
    if entry < 0
        && ctx.blackboard.get_bool(Key::QuestHubSpotObjectUsed) != Some(true)
        && let Some(result) = use_quest_object(ctx, entry.unsigned_abs(), now)
    {
        return result;
    }
    if let Some(target) = pick_target(ctx, center, entry, wild)
        && ctx.engage(target)
    {
        ctx.blackboard
            .set(Key::QuestHubSpotLastFightMs, Value::U64(now));
        return BtResult::Running;
    }
    // Nothing to pull: wait out of every mob's reach. Standing in a camp's middle until something
    // wanders into it is how a lone bot gets the whole camp — the live deaths: a priest waiting by
    // Crystal Lake drew three Murlocs, a warlock in a Riverpaw camp three gnolls.
    if wild {
        let me = ctx.self_pos();
        if let Some((reason, step)) = crate::world::wild::step_clear_of_aggro(
            &*ctx.interface,
            ctx.nearby,
            me,
            me,
            SPOT_RADIUS,
            &[],
        ) {
            let _ = ctx
                .interface
                .move_to_avoiding_mobs(step.x, step.y, step.z, 0);
            let away = reason.phrase(&*ctx.interface);
            ctx.why(format_args!("waiting for the spot's mobs, {away}"));
            return BtResult::Running;
        }
    }
    ctx.interface.stop_moving();
    ctx.why("waiting for the spot's mobs");
    BtResult::Running
}

/// Whether a wild solo bot walking to its spot has reached the spot's edge — within
/// [`EDGE_RADIUS`] of it, and with a mob there it may pull, or about to walk into a mob's aggro
/// reach. It works the spot from there: a lone player pulls a camp's outliers from its edge
/// instead of walking to its middle (the spot is a spawn point, often the camp's centre).
fn at_the_edge<W: World + 'static>(ctx: &TickContext<'_, W>, center: (f32, f32)) -> bool {
    let me = ctx.self_pos();
    if (me.x - center.0).powi(2) + (me.y - center.1).powi(2) > EDGE_RADIUS * EDGE_RADIUS {
        return false;
    }
    let entry = spot_entry(ctx);
    // Mobs that would aggro on the bot stand at the spot: it is a camp, and its middle is where a
    // lone bot meets all of it at once (the live deaths: a warlock walking to a Riverpaw camp's
    // centre was jumped by its Outrunners, Runts and Fedfennel in turn). Asked of the map, not of
    // the bot's own nearby scan: that scan is line-of-sight filtered and bot-centred, so it missed
    // the kobolds inside Jasperlode Mine and a Cutpurse spawn round a bend, and the bot walked in.
    let camp = !ctx
        .interface
        .aggro_units_near(center.0, center.1, me.z, SPOT_RADIUS)
        .is_empty();
    if camp || pick_target(ctx, center, entry, true).is_some() {
        return true;
    }
    let around_me = ctx
        .interface
        .aggro_units_near(me.x, me.y, me.z, AGGRO_SCAN_RADIUS);
    crate::world::wild::aggro_threat_at(
        &*ctx.interface,
        &around_me,
        me.x,
        me.y,
        crate::world::wild::AGGRO_MARGIN,
        &[],
    )
    .is_some()
}

/// Walk to the spot's quest object and use it once. `None` when there is none in reach (the spot's
/// object is gone or despawned): then the bot just fights around it.
fn use_quest_object<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    go_entry: u32,
    now: u64,
) -> Option<BtResult> {
    let go = ctx
        .interface
        .nearby_gameobject_by_entry(go_entry, SPOT_RADIUS)?;
    if ctx.interface.gameobject_distance(go) > OBJECT_REACH {
        let p = ctx.interface.gameobject_position(go);
        return Some(if ctx.interface.move_to(p.x, p.y, p.z) {
            BtResult::Running
        } else {
            BtResult::Failure
        });
    }
    ctx.interface.stop_moving();
    if !crate::engine::bt::interaction_dwell_done(ctx, go, OBJECT_DWELL_MS) {
        return Some(BtResult::Running);
    }
    let _ = ctx.interface.use_gameobject(go);
    ctx.blackboard
        .set(Key::QuestHubSpotObjectUsed, Value::Bool(true));
    let kills = ctx.blackboard.get_u32(Key::QuestHubSpotKills).unwrap_or(0);
    ctx.blackboard
        .set(Key::QuestHubSpotKills, Value::U32(kills.saturating_add(1)));
    ctx.blackboard
        .set(Key::QuestHubSpotLastFightMs, Value::U64(now));
    ctx.why("used the quest object");
    Some(BtResult::Running)
}

/// How far (yards) from its mob a ranged bot stands to open: a little inside the 30-yard reach of
/// its casts and wands, the distance its combat chase closes to.
const RANGED_PULL_RANGE: f32 = 28.0;

/// Whether a wild solo bot can fight `mob` without standing in another mob's aggro reach: the point
/// it fights from — where it already stands when the mob is in reach of its pull, else as far
/// forward as it must walk (the mob itself for a melee bot, which closes to it; [`RANGED_PULL_RANGE`]
/// short of it for a ranged one) — and the mob's own spot, which the fight drifts over, lie outside
/// every other hostile mob's aggro reach plus [`crate::world::wild::AGGRO_MARGIN`]. Asked of the map
/// ([`playerbot_world::World::aggro_units_near`]), not the bot's line-of-sight scan.
///
/// The live deaths it ends: a priest and a warlock picked a mob at a camp's edge, walked their
/// combat chase 25 yards into the camp to get it in range, and met its Murloc Streamrunners — or a
/// Defias Rogue Wizard — three at a time.
///
/// A melee bot that opens with a shot or a throw ([`TickContext::can_shoot_pull`]) fights from
/// where it fires, as a ranged one does. Every wild grind pick asks this too
/// (`engine::bt::grind_pick_ok`): grinding ran a bot into a pack as surely as questing did (S,
/// Dec 6: "rushing headfirst into 3 mob packs alone").
pub(crate) fn fights_in_the_clear<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    mob: UnitHandle,
) -> bool {
    let me = ctx.self_pos();
    let at = ctx.interface.unit_position(mob);
    let dist = (at.x - me.x).hypot(at.y - me.y);
    let reach = if ctx.is_ranged_or_healer() || ctx.can_shoot_pull() {
        RANGED_PULL_RANGE
    } else {
        0.0
    };
    let walk = (dist - reach).max(0.0);
    let t = if dist > f32::EPSILON {
        walk / dist
    } else {
        0.0
    };
    let from = (me.x + (at.x - me.x) * t, me.y + (at.y - me.y) * t);
    let clear = |x: f32, y: f32, margin: f32| {
        let around = ctx
            .interface
            .aggro_units_near(x, y, me.z, AGGRO_SCAN_RADIUS);
        crate::world::wild::aggro_threat_at(&*ctx.interface, &around, x, y, margin, &[mob])
            .is_none()
    };
    // The bot's own fight spot keeps the full margin; the mob's spot only the bare reach — it is
    // where the fight drifts, not where the bot stands, and a margin there ruled out every mob
    // with a neighbour in sight (objective kills fell by half live).
    clear(from.0, from.1, crate::world::wild::AGGRO_MARGIN) && clear(at.x, at.y, 0.0)
}

/// The mob to fight at the spot: within [`SPOT_RADIUS`] of it, passing the grind filter (and the
/// wild-solo safety, [`fights_in_the_clear`]), nearest first with the spot's own objective creature
/// preferred by [`OBJECTIVE_PREFERENCE`] yards. upstream: `GrindTargetValue` (non-quest targets get
/// `+20` distance).
fn pick_target<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    center: (f32, f32),
    entry: i32,
    wild: bool,
) -> Option<UnitHandle> {
    let level = crate::engine::bt::effective_combat_level(ctx);
    let take_elites = crate::engine::bt::can_fight_elite(ctx);
    let objective = u32::try_from(entry).ok().filter(|&wanted| wanted != 0);
    let r_sq = SPOT_RADIUS * SPOT_RADIUS;
    ctx.nearby
        .iter()
        .copied()
        .filter(|&u| {
            let p = ctx.interface.unit_position(u);
            (p.x - center.0).powi(2) + (p.y - center.1).powi(2) <= r_sq
                && crate::engine::bt::grind_pick_ok(ctx, u, level, take_elites, wild)
        })
        .map(|u| {
            let mut score = ctx.interface.unit_distance(u);
            if objective.is_some_and(|wanted| ctx.interface.unit_npc_entry(u) == wanted) {
                score -= OBJECTIVE_PREFERENCE;
            }
            (u, score)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(u, _)| u)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{BotPosition, BotTravelDest, MockEvent, MockUnit, MockWorld};

    const OBJECTIVE_MOB: UnitHandle = 200;
    const OTHER_MOB: UnitHandle = 201;
    const OBJECTIVE_ENTRY: u32 = 299;

    fn at(x: f32, y: f32) -> BotPosition {
        BotPosition {
            x,
            y,
            ..BotPosition::default()
        }
    }

    fn mob(entry: u32, pos: BotPosition, level: u8) -> MockUnit {
        MockUnit {
            is_alive: true,
            level,
            npc_entry: entry,
            pos,
            health: 100,
            max_health: 100,
            ..MockUnit::default()
        }
    }

    fn dest(entry: i32, purpose: TravelPurpose, x: f32, y: f32) -> BotTravelDest {
        BotTravelDest {
            entry,
            quest_id: 33,
            purpose: purpose.bits(),
            map_id: 0,
            x,
            y,
            z: 0.0,
            required_skill: 0,
        }
    }

    /// A level-10 questing bot at the origin, full health, with the given quest destinations.
    fn owned(dests: Vec<BotTravelDest>) -> TestCtxOwned {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.is_alive = true;
        owned.snap.self_.level = 10;
        owned.snap.self_.health = 100;
        owned.snap.self_.max_health = 100;
        owned.interface.with_state(|s| s.travel_dests = dests);
        owned
            .blackboard
            .set(Key::BotPurpose, Value::U32(Purpose::QuestHub.as_u32()));
        owned
    }

    fn tick(owned: &mut TestCtxOwned) -> BtResult {
        let mut ctx = owned.ctx();
        tick_quest_hub(&mut ctx)
    }

    #[test]
    fn a_questing_bot_picks_an_objective_spot_and_walks_there() {
        let mut owned = owned(vec![dest(
            OBJECTIVE_ENTRY.cast_signed(),
            TravelPurpose::QUEST_OBJECTIVE1,
            300.0,
            0.0,
        )]);
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert_eq!(
            owned.blackboard.get_vec3(Key::QuestHubSpot),
            Some((300.0, 0.0, 0.0))
        );
        assert_eq!(
            owned.blackboard.get_vec3(Key::TravelDest),
            Some((300.0, 0.0, 0.0)),
            "the walk goes through the shared travel leg"
        );
        let goal = owned
            .blackboard
            .get_u32(Key::QuestHubSpotKillGoal)
            .unwrap_or(0);
        assert!(goal >= 1, "an objective spot has a kill goal");
    }

    #[test]
    fn no_quest_spot_in_range_fails_and_is_remembered() {
        let mut owned = owned(Vec::new());
        assert_eq!(tick(&mut owned), BtResult::Failure);
        assert!(
            owned
                .blackboard
                .get_u64(Key::QuestHubSearchFailedMs)
                .is_some(),
            "the purpose reads the failure to turn questing into travel"
        );
    }

    /// A bot whose only quest destinations in range are quest givers — a capital's, after its town
    /// visit — does not "quest" among them: the search fails and the purpose sends it travelling.
    #[test]
    fn quest_givers_alone_are_no_quest_spot() {
        let mut owned = owned(vec![
            dest(0, TravelPurpose::QUEST_GIVER, 100.0, 0.0),
            dest(0, TravelPurpose::QUEST_GIVER, 200.0, 0.0),
        ]);
        assert_eq!(tick(&mut owned), BtResult::Failure);
        assert_eq!(owned.blackboard.get_vec3(Key::QuestHubSpot), None);
        assert!(
            owned
                .blackboard
                .get_u64(Key::QuestHubSearchFailedMs)
                .is_some()
        );
    }

    #[test]
    fn the_spot_just_left_is_not_picked_again() {
        let mut owned = owned(vec![
            dest(1, TravelPurpose::QUEST_OBJECTIVE1, 100.0, 0.0),
            dest(2, TravelPurpose::QUEST_OBJECTIVE1, 400.0, 0.0),
        ]);
        owned
            .blackboard
            .set(Key::QuestHubLastSpot, Value::Vec3(110.0, 0.0, 0.0));
        let _ = tick(&mut owned);
        assert_eq!(
            owned.blackboard.get_vec3(Key::QuestHubSpot),
            Some((400.0, 0.0, 0.0))
        );
    }

    #[test]
    fn at_the_spot_the_objective_mob_is_fought_before_a_closer_other_mob() {
        let mut owned = owned(Vec::new());
        owned.interface.with_state(|s| {
            s.units
                .insert(OBJECTIVE_MOB, mob(OBJECTIVE_ENTRY, at(25.0, 0.0), 9));
            s.units.insert(OTHER_MOB, mob(77, at(-12.0, 0.0), 9));
            s.unit_distance.insert(OBJECTIVE_MOB, 25.0);
            s.unit_distance.insert(OTHER_MOB, 12.0);
            s.nearby_hostile = vec![OBJECTIVE_MOB, OTHER_MOB];
        });
        owned.nearby = vec![OBJECTIVE_MOB, OTHER_MOB];
        let bb = &mut owned.blackboard;
        bb.set(Key::QuestHubSpot, Value::Vec3(0.0, 0.0, 0.0));
        bb.set(Key::QuestHubSpotEntry, Value::U32(OBJECTIVE_ENTRY));
        bb.set(Key::QuestHubSpotKillGoal, Value::U32(4));
        bb.set(Key::QuestHubSpotSinceMs, Value::U64(9_000));
        bb.set(Key::QuestHubSpotLastFightMs, Value::U64(9_000));
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::Attack(OBJECTIVE_MOB))),
            "the objective mob is attacked: {:?}",
            owned.interface.events()
        );
    }

    /// A wild bot does not take a mob it would have to fight inside another mob's aggro reach: the
    /// live deaths were bots walking their combat chase into a camp after a mob at its edge and
    /// meeting the rest of it. With the neighbour standing far off, the same mob is pulled.
    #[test]
    fn a_wild_bot_never_pulls_a_mob_another_mob_would_join() {
        const NEIGHBOUR: UnitHandle = 202;
        let world = |neighbour_x: f32| {
            MockWorld::builder()
                .unit(OBJECTIVE_MOB, mob(OBJECTIVE_ENTRY, at(30.0, 0.0), 9))
                .unit(NEIGHBOUR, mob(77, at(neighbour_x, 0.0), 9))
                .aggro_reach(OBJECTIVE_MOB, 18.0)
                .aggro_reach(NEIGHBOUR, 18.0)
                .nearby_hostile(vec![OBJECTIVE_MOB, NEIGHBOUR])
                .build()
        };
        let pulled = |neighbour_x: f32| {
            let mut owned = owned(Vec::new());
            owned.interface = world(neighbour_x);
            owned.interface.with_state(|s| {
                s.unit_distance.insert(OBJECTIVE_MOB, 30.0);
                s.unit_distance.insert(NEIGHBOUR, neighbour_x);
                s.attackable.insert(OBJECTIVE_MOB);
                s.attackable.insert(NEIGHBOUR);
            });
            owned.nearby = vec![OBJECTIVE_MOB, NEIGHBOUR];
            let bb = &mut owned.blackboard;
            bb.set(Key::QuestHubSpot, Value::Vec3(30.0, 0.0, 0.0));
            bb.set(Key::QuestHubSpotEntry, Value::U32(OBJECTIVE_ENTRY));
            bb.set(Key::QuestHubSpotKillGoal, Value::U32(4));
            bb.set(Key::QuestHubSpotSinceMs, Value::U64(9_000));
            bb.set(Key::QuestHubSpotLastFightMs, Value::U64(9_000));
            let _ = tick(&mut owned);
            owned.interface.events().iter().find_map(|e| match e {
                MockEvent::Attack(t) => Some(*t),
                _ => None,
            })
        };
        // 15 yards apart: whichever it pulled, the other's reach covers the fight.
        assert_eq!(pulled(45.0), None, "a neighbour 15 y off would join");
        // 50 yards apart: nobody joins.
        assert_eq!(pulled(80.0), Some(OBJECTIVE_MOB), "a lone mob is pulled");
    }

    /// A caster opens from range, but the fight still comes to the mob's spot when the mob closes or
    /// flees: a neighbour whose reach covers the mob is trouble even when the caster stands clear.
    #[test]
    fn a_wild_caster_never_pulls_a_mob_whose_spot_another_mob_covers() {
        const NEIGHBOUR: UnitHandle = 202;
        let mut owned = owned(Vec::new());
        owned.interface = MockWorld::builder()
            .unit(OBJECTIVE_MOB, mob(OBJECTIVE_ENTRY, at(30.0, 0.0), 9))
            .unit(NEIGHBOUR, mob(77, at(45.0, 0.0), 9))
            .aggro_reach(NEIGHBOUR, 18.0)
            .build();
        let mut ctx = owned.ctx();
        ctx.class = crate::bot::state::PlayerClass::Mage;
        assert!(ctx.is_ranged_or_healer());
        assert!(!fights_in_the_clear(&ctx, OBJECTIVE_MOB));
    }

    /// The spot is the camp's centre. A wild bot walking in stops at the edge, where it has a mob it
    /// may pull, rather than walking on into the middle of the camp.
    #[test]
    fn a_wild_bot_works_its_spot_from_the_edge() {
        let mut owned = owned(Vec::new());
        owned.interface.with_state(|s| {
            // The spot at (100, 0); the bot 60 yards short of it; an objective mob 40 yards ahead.
            s.units
                .insert(OBJECTIVE_MOB, mob(OBJECTIVE_ENTRY, at(80.0, 0.0), 9));
            s.unit_distance.insert(OBJECTIVE_MOB, 40.0);
            s.nearby_hostile = vec![OBJECTIVE_MOB];
        });
        owned.snap.self_.pos = at(40.0, 0.0);
        owned.nearby = vec![OBJECTIVE_MOB];
        let bb = &mut owned.blackboard;
        bb.set(Key::QuestHubSpot, Value::Vec3(100.0, 0.0, 0.0));
        bb.set(Key::QuestHubSpotEntry, Value::U32(OBJECTIVE_ENTRY));
        bb.set(Key::QuestHubSpotKillGoal, Value::U32(4));
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert!(
            owned.blackboard.get_u64(Key::QuestHubSpotSinceMs).is_some(),
            "it has arrived at the spot's edge"
        );
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::Attack(OBJECTIVE_MOB))),
            "and pulls from there: {:?}",
            owned.interface.events()
        );
    }

    /// A camp with nothing in it the bot may pull alone: it stops at the edge all the same, rather
    /// than walk into the middle of it.
    #[test]
    fn a_wild_bot_stops_at_a_camps_edge_with_nothing_to_pull() {
        let mut owned = owned(Vec::new());
        owned.interface = MockWorld::builder()
            .unit(OBJECTIVE_MOB, mob(OBJECTIVE_ENTRY, at(90.0, 0.0), 12))
            .aggro_reach(OBJECTIVE_MOB, 18.0)
            .nearby_hostile(vec![OBJECTIVE_MOB])
            .build();
        owned.snap.self_.pos = at(40.0, 0.0);
        owned.nearby = vec![OBJECTIVE_MOB];
        let bb = &mut owned.blackboard;
        bb.set(Key::QuestHubSpot, Value::Vec3(100.0, 0.0, 0.0));
        bb.set(Key::QuestHubSpotEntry, Value::U32(OBJECTIVE_ENTRY));
        bb.set(Key::QuestHubSpotKillGoal, Value::U32(4));
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert!(
            owned.blackboard.get_u64(Key::QuestHubSpotSinceMs).is_some(),
            "it has stopped at the camp's edge"
        );
        assert!(
            !owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::MoveTo { x, .. } if *x > 60.0)),
            "and walks no further in: {:?}",
            owned.interface.events()
        );
    }

    /// The camp's mobs are out of the bot's own sight (inside a mine, round a bend — the scan is
    /// line-of-sight filtered and bot-centred): the map still knows they are there, and the bot
    /// stops at the edge rather than walk in among them (the live runs: Soloria into Jasperlode
    /// Mine, Pothkish onto a Cutpurse spawn).
    #[test]
    fn a_wild_bot_stops_at_the_edge_of_a_camp_it_cannot_see() {
        let mut owned = owned(Vec::new());
        owned.interface = MockWorld::builder()
            .unit(OBJECTIVE_MOB, mob(OBJECTIVE_ENTRY, at(95.0, 0.0), 12))
            .aggro_reach(OBJECTIVE_MOB, 18.0)
            .build();
        owned.snap.self_.pos = at(40.0, 0.0);
        // Nothing in the bot's own scan.
        owned.nearby = Vec::new();
        let bb = &mut owned.blackboard;
        bb.set(Key::QuestHubSpot, Value::Vec3(100.0, 0.0, 0.0));
        bb.set(Key::QuestHubSpotEntry, Value::U32(OBJECTIVE_ENTRY));
        bb.set(Key::QuestHubSpotKillGoal, Value::U32(4));
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert!(
            owned.blackboard.get_u64(Key::QuestHubSpotSinceMs).is_some(),
            "it has stopped at the camp's edge: {:?}",
            owned.interface.events()
        );
    }

    /// Nothing to pull, and the bot stands inside a mob's aggro reach: it waits out of reach
    /// instead — the live deaths were bots standing in a camp's middle until it came to them.
    #[test]
    fn a_wild_bot_waits_for_its_mobs_out_of_their_reach() {
        let mut owned = owned(Vec::new());
        owned.interface = MockWorld::builder()
            .unit(OBJECTIVE_MOB, mob(OBJECTIVE_ENTRY, at(10.0, 0.0), 12))
            .aggro_reach(OBJECTIVE_MOB, 18.0)
            .nearby_hostile(vec![OBJECTIVE_MOB])
            .build();
        owned.nearby = vec![OBJECTIVE_MOB];
        let bb = &mut owned.blackboard;
        bb.set(Key::QuestHubSpot, Value::Vec3(0.0, 0.0, 0.0));
        bb.set(Key::QuestHubSpotEntry, Value::U32(OBJECTIVE_ENTRY));
        bb.set(Key::QuestHubSpotKillGoal, Value::U32(4));
        bb.set(Key::QuestHubSpotSinceMs, Value::U64(9_000));
        bb.set(Key::QuestHubSpotLastFightMs, Value::U64(9_000));
        assert_eq!(tick(&mut owned), BtResult::Running);
        let step = owned
            .interface
            .events()
            .iter()
            .find_map(|e| match e {
                MockEvent::MoveTo { x, y, .. } => Some((*x, *y)),
                _ => None,
            })
            .expect("it steps away");
        assert!(
            (step.0 - 10.0).hypot(step.1) > 18.0 + crate::world::wild::AGGRO_MARGIN,
            "out of the mob's reach: {step:?}"
        );
    }

    #[test]
    fn an_unsafe_objective_mob_is_left_alone() {
        let mut owned = owned(Vec::new());
        owned.interface.with_state(|s| {
            // Two levels above the bot: never a wild solo pull.
            s.units
                .insert(OBJECTIVE_MOB, mob(OBJECTIVE_ENTRY, at(10.0, 0.0), 12));
            s.unit_distance.insert(OBJECTIVE_MOB, 10.0);
            s.nearby_hostile = vec![OBJECTIVE_MOB];
        });
        owned.nearby = vec![OBJECTIVE_MOB];
        let bb = &mut owned.blackboard;
        bb.set(Key::QuestHubSpot, Value::Vec3(0.0, 0.0, 0.0));
        bb.set(Key::QuestHubSpotEntry, Value::U32(OBJECTIVE_ENTRY));
        bb.set(Key::QuestHubSpotKillGoal, Value::U32(4));
        bb.set(Key::QuestHubSpotSinceMs, Value::U64(9_000));
        bb.set(Key::QuestHubSpotLastFightMs, Value::U64(9_000));
        let _ = tick(&mut owned);
        assert!(
            !owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::Attack(_))),
            "no pull of an over-level mob"
        );
    }

    #[test]
    fn enough_kills_at_a_spot_move_the_bot_on_to_the_next() {
        let mut owned = owned(vec![
            dest(1, TravelPurpose::QUEST_OBJECTIVE1, 0.0, 0.0),
            dest(2, TravelPurpose::QUEST_OBJECTIVE1, 500.0, 0.0),
        ]);
        let bb = &mut owned.blackboard;
        bb.set(Key::QuestHubSpot, Value::Vec3(0.0, 0.0, 0.0));
        bb.set(Key::QuestHubSpotEntry, Value::U32(1));
        bb.set(Key::QuestHubSpotKillGoal, Value::U32(3));
        bb.set(Key::QuestHubSpotKills, Value::U32(3));
        bb.set(Key::QuestHubSpotSinceMs, Value::U64(9_000));
        bb.set(Key::QuestHubSpotLastFightMs, Value::U64(9_000));
        let _ = tick(&mut owned);
        assert_eq!(
            owned.blackboard.get_vec3(Key::QuestHubSpot),
            Some((500.0, 0.0, 0.0)),
            "the next spot, away from the one just finished"
        );
        assert_eq!(owned.blackboard.get_u32(Key::QuestHubSpotKills), Some(0));
    }

    #[test]
    fn a_spot_with_nothing_left_to_fight_is_given_up_after_the_empty_window() {
        let empty_ms = u64::from(crate::config::get().wild.spot_empty_secs) * 1_000;
        let mut owned = owned(Vec::new());
        owned.time_ms = 10_000 + empty_ms;
        let bb = &mut owned.blackboard;
        bb.set(Key::QuestHubSpot, Value::Vec3(0.0, 0.0, 0.0));
        bb.set(Key::QuestHubSpotKillGoal, Value::U32(5));
        bb.set(Key::QuestHubSpotSinceMs, Value::U64(10_000));
        bb.set(Key::QuestHubSpotLastFightMs, Value::U64(10_000));
        let ctx = owned.ctx();
        assert!(spot_done(&ctx, 10_000 + empty_ms));
        assert!(!spot_done(&ctx, 10_000 + empty_ms - 1));
    }

    #[test]
    fn at_an_object_spot_the_bot_walks_to_the_object_and_uses_it_once() {
        const GO: u64 = 0xF110_0000_0000_0042;
        let mut owned = owned(Vec::new());
        owned.interface = MockWorld::builder()
            .build()
            .with_nearby_gameobject(1234, GO)
            .with_gameobject_position(GO, 10.0, 0.0, 0.0);
        let bb = &mut owned.blackboard;
        bb.set(Key::QuestHubSpot, Value::Vec3(0.0, 0.0, 0.0));
        bb.set(
            Key::QuestHubSpotEntry,
            Value::U32((-1234_i32).cast_unsigned()),
        );
        bb.set(Key::QuestHubSpotKillGoal, Value::U32(3));
        bb.set(Key::QuestHubSpotSinceMs, Value::U64(9_000));
        bb.set(Key::QuestHubSpotLastFightMs, Value::U64(9_000));
        let _ = tick(&mut owned);
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::MoveTo { x, .. } if (*x - 10.0).abs() < 0.1)),
            "walks to the object first: {:?}",
            owned.interface.events()
        );
    }

    #[test]
    fn a_hurt_wild_bot_rests_instead_of_pulling() {
        let mut owned = owned(vec![dest(1, TravelPurpose::QUEST_OBJECTIVE1, 300.0, 0.0)]);
        owned.snap.self_.health = 30;
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert_eq!(
            owned.blackboard.get_vec3(Key::QuestHubSpot),
            None,
            "it rests before even picking its next spot"
        );
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::StopMoving))
        );
    }

    #[test]
    fn the_behaviour_runs_only_for_the_quest_hub_purpose() {
        let tree = (behaviour::<MockWorld>().build)(&crate::engine::behaviour::Kit::new(
            crate::bot::state::PlayerClass::Warrior,
            crate::bot::state::PlayerSpec::WarriorArms,
        ))
        .into_bt();
        let mut owned = owned(vec![dest(1, TravelPurpose::QUEST_OBJECTIVE1, 300.0, 0.0)]);
        owned
            .blackboard
            .set(Key::BotPurpose, Value::U32(Purpose::Town.as_u32()));
        let mut ctx = owned.ctx();
        assert_eq!(tree.tick(&mut ctx), BtResult::Failure);
        ctx.blackboard
            .set(Key::BotPurpose, Value::U32(Purpose::QuestHub.as_u32()));
        assert_eq!(tree.tick(&mut ctx), BtResult::Running);
    }

    #[test]
    fn at_a_quest_giver_spot_the_bot_accepts_available_quests() {
        const GIVER: u64 = 0xF130_0000_0000_04F2;
        let mut owned = owned(Vec::new());
        owned.time_ms = 20_000;
        owned.interface.with_state(|s| {
            s.units.insert(GIVER, mob(1266, at(3.0, 0.0), 15));
            s.nearby_npcs.push(GIVER);
            s.available_quest_npcs.insert(GIVER);
        });
        let bb = &mut owned.blackboard;
        bb.set(Key::QuestHubSpot, Value::Vec3(3.0, 0.0, 0.0));
        bb.set(Key::QuestHubSpotQuestId, Value::U32(312));
        bb.set(Key::QuestHubSpotRole, Value::U32(QUEST_SPOT_ROLE_PICKUP));
        bb.set(Key::QuestHubSpotKillGoal, Value::U32(0));
        bb.set(Key::QuestHubSpotSinceMs, Value::U64(19_000));
        // First tick starts the NPC interaction dwell; second tick after dwell accepts the quest.
        assert_eq!(tick(&mut owned), BtResult::Running);
        owned.time_ms = 22_000;
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|ev| matches!(ev, MockEvent::AcceptAllQuests { npc } if *npc == GIVER)),
            "bot must accept available quests at a quest giver instead of walking away: {:?}",
            owned.interface.events()
        );
    }

    #[test]
    fn completed_quest_prioritizes_turn_in_spot_and_records_quest_id() {
        let mut turnin = dest(0, TravelPurpose::QUEST_TAKER, 250.0, 0.0);
        turnin.quest_id = 312;
        let mut obj = dest(
            OBJECTIVE_ENTRY.cast_signed(),
            TravelPurpose::QUEST_OBJECTIVE1,
            150.0,
            0.0,
        );
        obj.quest_id = 999;
        let mut owned = owned(vec![obj, turnin]);
        owned.interface.with_state(|s| {
            s.quest_log.push(playerbot_world::BotQuestInfo {
                quest_id: 312,
                complete: true,
            });
        });
        assert_eq!(tick(&mut owned), BtResult::Running);
        assert_eq!(
            owned.blackboard.get_vec3(Key::QuestHubSpot),
            Some((250.0, 0.0, 0.0))
        );
        assert_eq!(
            owned.blackboard.get_u32(Key::QuestHubSpotQuestId),
            Some(312)
        );
        assert_eq!(
            owned.blackboard.get_u32(Key::QuestHubSpotRole),
            Some(QUEST_SPOT_ROLE_TURNIN)
        );
    }

    #[test]
    fn active_quest_spot_stays_past_generic_kill_goal_until_complete() {
        let mut owned = owned(Vec::new());
        owned.time_ms = 20_000;
        owned.interface.with_state(|s| {
            s.quest_log.push(playerbot_world::BotQuestInfo {
                quest_id: 312,
                complete: false,
            });
        });
        let bb = &mut owned.blackboard;
        bb.set(Key::QuestHubSpot, Value::Vec3(0.0, 0.0, 0.0));
        bb.set(Key::QuestHubSpotQuestId, Value::U32(312));
        bb.set(Key::QuestHubSpotKillGoal, Value::U32(4));
        bb.set(Key::QuestHubSpotKills, Value::U32(8));
        bb.set(Key::QuestHubSpotSinceMs, Value::U64(15_000));
        bb.set(Key::QuestHubSpotLastFightMs, Value::U64(19_000));
        {
            let ctx = owned.ctx();
            assert!(
                !spot_done(&ctx, 20_000),
                "must keep working active incomplete quest past generic 4-kill cap"
            );
        }
        owned.interface.with_state(|s| {
            if let Some(q) = s.quest_log.first_mut() {
                q.complete = true;
            }
        });
        let ctx = owned.ctx();
        assert!(
            spot_done(&ctx, 20_000),
            "must leave the camp immediately once the active quest completes"
        );
    }
}
