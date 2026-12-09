//! Travel-destination-selection behaviour-tree leaf nodes, extracted from [`super`](super) (the
//! `bt.rs` monolith split).
//!
//! The leaves that decide *where* an autonomous bot travels next: follow the master into an
//! instance, choose the next quest-objective/gather/world travel target, and apply/travel-to world
//! buffs. Includes the destination-picker helpers.
//! Byte-identical: the items move verbatim from `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{SpellId, World};

use super::{
    ERRAND_RANGE, can_fight_elite, dest_blacklisted, is_self_bot, maybe_flush_grind_stats, qtrace,
};

/// `Bt::ChooseTravelTarget`. Evaluate the bot's needs (repair, vendor,
/// quest objectives, grind) and pick the best reachable destination.
/// Writes the chosen destination to the blackboard so `TravelToBlackboard`
/// can navigate there.
///
/// Port of `PlayerBots`' `TravelStrategy::InitNonCombatTriggers` destination
/// priority table + `ChooseTravelTargetAction`.
/// Whether a `GRIND` travel destination should be suppressed because there's already a
/// level-appropriate mob in sight. When true, the chooser skips the grind-relocation trip so the
/// bot fights the mobs around it in place instead of walking off to a distant grind spot (the "only
/// ever travels, never grinds" report). Uses the same grind predicate as the combat-side picker.
fn grind_relocation_suppressed<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    let take_elites = can_fight_elite(ctx);
    let wild = super::combat_engage::wild_solo(ctx);
    let level = super::combat_engage::effective_combat_level(ctx);
    ctx.nearby
        .iter()
        .any(|&u| super::combat_engage::grind_pick_ok(ctx, u, level, take_elites, wild))
}

/// The ordinary travel search radius — local errands (vendor / repair / trainer / grind …) and the
/// gather-node search, all fulfilled in the bot's own neighbourhood. Gathering stays LOCAL: a
/// gatherer works the skill-appropriate nodes around it and, finding none, falls through to grind
/// rather than trekking the continent (the "blink out of the city" a 100k-yd search produced when
/// paired with relocation). Cross-zone repositioning is the random manager's job, not a per-tick
/// walk target.
const LOCAL_TRAVEL_RANGE: f32 = 1000.0;

/// How long (ms) an in-town service found unactionable — or a young bot's repair errand with no
/// repairer in reach — is suppressed before the chooser tries again.
const SERVICE_FUTILE_MS: u64 = 180_000;
/// Stacks to list that make an auction house trip worth it. upstream: Silvermoon's
/// `ahItems.size() >= 6u` in `RequestGoalAction::Execute`.
/// Stacks worth listing before the bot makes a dedicated AH trip (5 stacks so bots don't
/// constantly abandon questing to walk to a capital city with 3 stray stacks).
pub(crate) const AH_TRIP_STACKS: usize = 5;
/// With this many stacks the trip may be long (up to 3,000 yd).
const AH_TRIP_FAR_STACKS: usize = 7;
/// How far an auction house trip goes: a nearby town, or further with a full load. upstream:
/// `distance > 600.0f && (stacks < 8 || distance > 3000.0f)` makes the trip "too far".
const AH_TRIP_NEAR_RANGE: f32 = 600.0;
const AH_TRIP_FAR_RANGE: f32 = 3_000.0;
/// How long a bot on an auction house trip waits at the auctioneer to post, at most.
const AH_TRIP_MS: u64 = 300_000;
/// How soon a bot with too little to list looks through its bags again.
const AH_TRIP_RECHECK_MS: u64 = 180_000;
/// The least time between two auction house trips.
const AH_TRIP_EVERY_MS: u64 = 1_800_000;
/// The relevance of an auction house trip: after the repair and sell errands, ahead of quest
/// objectives and grinding. upstream: the trip's score is 1 minute of XP per stack, up to 25, so
/// a loaded bot picks it over its quests.
const AH_TRIP_RELEVANCE: f32 = 6.845;

/// How far a bot holding `stacks` to list goes for an auction house, or `None` for no trip.
pub(crate) fn ah_trip_range(stacks: usize) -> Option<f32> {
    if stacks >= AH_TRIP_FAR_STACKS {
        Some(AH_TRIP_FAR_RANGE)
    } else if stacks >= AH_TRIP_STACKS {
        Some(AH_TRIP_NEAR_RANGE)
    } else {
        None
    }
}

/// The bot's single best gathering profession for a relocation/travel decision, as
/// `(gather purpose bit, skill value)` — the profession with the highest skill value among the two
/// that have world nodes (herbalism / mining). `None` when the bot has neither at a workable value.
///
/// Skinning is deliberately excluded: it has no world gather node (it's corpse-skinning, driven per
/// tick by the gather subtree), so a pure skinner has nowhere to travel and falls through to grind,
/// skinning what it kills. Character level and gathering skill are decoupled, so picking by skill
/// value (not level) is what routes the bot to a skill-appropriate band. upstream: the
/// hasHerbalism / hasMining gate on `PlayerBots`' gather-node travel lookup.
fn best_gather_profession<W: World + 'static>(
    ctx: &TickContext<'_, W>,
) -> Option<(crate::travel::destination::TravelPurpose, u32)> {
    use crate::travel::destination::TravelPurpose;
    /// `SkillLine` ids for the gathering professions with world nodes. upstream: `SkillByLockType`.
    const SKILL_HERBALISM: u32 = 182;
    const SKILL_MINING: u32 = 186;
    let herb = ctx.interface.bot_get_skill_value(SKILL_HERBALISM);
    let mining = ctx.interface.bot_get_skill_value(SKILL_MINING);
    if mining >= herb && mining > 0 {
        Some((TravelPurpose::GATHER_MINING, mining))
    } else if herb > 0 {
        Some((TravelPurpose::GATHER_HERBALISM, herb))
    } else {
        None
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one straight-line destination-selection pass (6 lines over); splitting it would only scatter the shared ctx state"
)]
fn try_select_travel_dest<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    purpose: crate::travel::destination::TravelPurpose,
    now: u64,
    max_range: f32,
    skill_cap: Option<u32>,
    quests: QuestFilter,
    exclude_capitals: bool,
) -> bool {
    const ARRIVAL_SKIP_SQ: f32 = 8.0 * 8.0;
    const SPREAD_MAX: usize = 12;
    const SPREAD_SEP_SQ: f32 = 120.0 * 120.0;
    const PATHFIND_CHECK_RANGE_SQ: f32 = 1_200.0 * 1_200.0;
    const MAX_PATHFIND_CHECKS: usize = 6;
    use crate::engine::blackboard::Key;
    use crate::travel::destination::{TravelDestination, TravelKind, TravelPurpose};
    // IN-TOWN SERVICE futility guard (repair / vendor / trainer).
    // The matching action runs every tick and scans for the service NPC:
    // tick_repair / tick_vendor (maintenance, 30y). If the bot is ALREADY
    // within range of a resolved service dest but the service STILL hasn't
    // happened, the resolved spawn has no usable NPC (absent / wrong entry —
    // the service-NPC INDEX returns DB spawn points that may be empty).
    // Travelling there just bounces the bot between in-town service spots
    // forever ("paces Brill" once gear wears down). Suppress in-town services
    // for a cooldown so the chooser falls through to the next need instead of
    // oscillating. (It retries after the cooldown.)
    if purpose == TravelPurpose::TRAINER {
        /// How long (ms) a bot waits beside a real class trainer for `train_class` (60 s throttle)
        /// to run before giving up and backing off for 30 minutes.
        const TRAINER_WAIT_TIMEOUT_MS: u64 = 90_000;
        const TRAINER_NEAR_RANGE: f32 = 60.0;
        if ctx
            .interface
            .class_trainer_near(TRAINER_NEAR_RANGE)
            .is_some()
        {
            let since = if let Some(t) = ctx.blackboard.get_u64(Key::TrainerWaitSinceMs) {
                t
            } else {
                ctx.blackboard.set(
                    Key::TrainerWaitSinceMs,
                    crate::engine::blackboard::Value::U64(now),
                );
                now
            };
            if now.saturating_sub(since) < TRAINER_WAIT_TIMEOUT_MS {
                // Real class trainer is right here — hold in place so `train_class` can fire.
                return true;
            }
            ctx.blackboard.clear(Key::TrainerWaitSinceMs);
            ctx.blackboard.set(
                Key::TrainedAtLevel,
                crate::engine::blackboard::Value::U32(u32::from(ctx.self_level())),
            );
            ctx.blackboard
                .set(Key::TrainedAtMs, crate::engine::blackboard::Value::U64(now));
            qtrace(
                ctx,
                "stood beside class trainer for 90s without training — backing off for 30m",
            );
            return false;
        }
        ctx.blackboard.clear(Key::TrainerWaitSinceMs);
        let p = &ctx.self_pos();
        let near_unactionable = ctx
            .interface
            .find_travel_dests(purpose.bits(), 1000.0, 5)
            .iter()
            .any(|d| {
                d.map_id == p.map_id
                    && (d.x - p.x).powi(2) + (d.y - p.y).powi(2) <= ERRAND_RANGE * ERRAND_RANGE
            });
        if near_unactionable {
            // Travel index says a class trainer is here, but no living class trainer is within
            // 60 yd — back off training for 30 minutes without blocking repair or vendor trips.
            ctx.blackboard.set(
                Key::TrainedAtLevel,
                crate::engine::blackboard::Value::U32(u32::from(ctx.self_level())),
            );
            ctx.blackboard
                .set(Key::TrainedAtMs, crate::engine::blackboard::Value::U64(now));
            qtrace(
                ctx,
                "no live class trainer at indexed spot — backing off training for 30m",
            );
            return false;
        }
    } else if purpose.intersects(TravelPurpose::REPAIR | TravelPurpose::VENDOR) {
        if ctx
            .blackboard
            .get_u64(Key::ServiceFutileUntilMs)
            .is_some_and(|t| now < t)
        {
            return false; // recently found futile — keep working objectives
        }
        let p = &ctx.self_pos();
        let near_unactionable = ctx
            .interface
            .find_travel_dests(purpose.bits(), 1000.0, 5)
            .iter()
            .any(|d| {
                d.map_id == p.map_id
                    && (d.x - p.x).powi(2) + (d.y - p.y).powi(2) <= ERRAND_RANGE * ERRAND_RANGE
            });
        if near_unactionable {
            ctx.blackboard.set(
                Key::ServiceFutileUntilMs,
                crate::engine::blackboard::Value::U64(now.saturating_add(SERVICE_FUTILE_MS)),
            );
            qtrace(
                ctx,
                "in-town service unactionable at range — suppressing services, working objectives",
            );
            return false;
        }
    }

    let query = if matches!(quests, QuestFilter::Any) {
        TRAVEL_QUERY
    } else {
        5
    };
    let dests = level_fit_travel_dests(ctx, purpose.bits(), max_range, query);
    // A quest-objective need (a bot holding quests) goes to ITS quests' objectives; a travel leg
    // to a new questing area (design D23) takes any quest spot the index offers it.
    let own_quests: Vec<u32> = match quests {
        QuestFilter::OwnLog => ctx
            .interface
            .get_quest_log()
            .iter()
            .filter(|q| !q.complete)
            .map(|q| q.quest_id)
            .collect(),
        QuestFilter::Any => Vec::new(),
    };
    let dests: Vec<playerbot_world::BotTravelDest> = dests
        .iter()
        .filter(|d| {
            !matches!(quests, QuestFilter::OwnLog)
                || d.quest_id == 0
                || own_quests.contains(&d.quest_id)
        })
        .copied()
        .collect();
    if dests.is_empty() {
        return false;
    }

    // Prefer the nearest same-map destination; fall back to a cross-map
    // one (reached via boat/zeppelin) when nothing is on the current map.
    let current_map = ctx.self_pos().map_id;
    let pos = &ctx.self_pos();
    // Skip destinations the bot is ALREADY standing on (within arrival
    // range). Such a "travel target" is a no-op: TravelToBlackboard clears
    // it on arrival (<5y) and the chooser just re-picks the same spot every
    // few seconds, pinning the bot in place — the "paces the Brill inn" bug.
    // Skipping at-feet dests lets the chooser fall through to the next need.
    // Same-map candidates, not at the bot's feet, not recently blacklisted (tick_travel blacklists a
    // dest after 12s of no progress). Collected + sorted nearest-first so we can then apply the
    // (mutable) pathfind check below.
    // A gather query passes `skill_cap = Some(bot_skill)`; a gather dest the bot's skill can't work
    // (its `required_skill` exceeds the cap) is dropped so we never route a herbalism-1 bot to a
    // skill-150 herb. `None` (every non-gather query) accepts all; non-gather dests carry
    // `required_skill == 0`, so the cap is a no-op for them even when set.
    let mut candidates: Vec<_> = dests
        .iter()
        .filter(|d| {
            d.map_id == current_map
                && (d.x - pos.x).powi(2) + (d.y - pos.y).powi(2) > ARRIVAL_SKIP_SQ
                && skill_cap.is_none_or(|cap| u32::from(d.required_skill) <= cap)
                && (!exclude_capitals || !near_any_capital(d.map_id, d.x, d.y))
                && !dest_blacklisted(ctx, d.x, d.y, now)
        })
        .collect();
    // A gather run skips spawn points in sight with no node standing there: herbs and veins come
    // in spawn pools, so most indexed points are empty at any moment, and a bot walked from one
    // empty Silverleaf point to the next (Iylysea in Loch Modan, Silvermoon, 2026-12-05). Points
    // beyond sight are unknown and stay candidates.
    if skill_cap.is_some() {
        /// How far the bot sees nodes; the gatherable scan's reach.
        const NODE_SIGHT: f32 = 90.0;
        /// A live node within this of an indexed point stands on it.
        const ON_POINT_SQ: f32 = 6.0 * 6.0;
        let live: Vec<playerbot_world::BotPosition> = ctx
            .interface
            .get_nearby_gatherables(NODE_SIGHT)
            .iter()
            .map(|&node| ctx.interface.gameobject_position(node))
            .collect();
        candidates.retain(|d| {
            (d.x - pos.x).powi(2) + (d.y - pos.y).powi(2) > NODE_SIGHT * NODE_SIGHT
                || live
                    .iter()
                    .any(|n| (n.x - d.x).powi(2) + (n.y - d.y).powi(2) <= ON_POINT_SQ)
        });
    }
    // Broke bots in Mulgore/Thunder Bluff cannot afford a flight over the northern/western
    // mountain wall to Desolace or Feralas (y > 620, x < 400 — covers all of Desolace including
    // eastern Scorpashi spots like (-354, 754)). When walkable Barrens / Stonetalon / Thousand
    // Needles candidates exist, drop unaffordable flight-only spots behind the wall so the bot
    // walks to an area it can actually reach.
    let broke_in_mulgore = exclude_capitals
        && current_map == 1
        && matches!(ctx.interface.bot_zone_id(), 215 | 1_638)
        && (crate::behaviours::maintenance::sell_in_passing::short_of_money(
            ctx.interface.bot_get_money(),
            u32::from(ctx.self_level()),
        ) || crate::bot::policy::broke_with_broken_gear(&*ctx.interface, ctx.blackboard, now));
    if broke_in_mulgore {
        let walkable: Vec<_> = candidates
            .iter()
            .copied()
            .filter(|d| {
                let behind_wall = d.y > 620.0 && d.x < 400.0;
                if !behind_wall {
                    return true;
                }
                if ctx.interface.has_taxi_route_to(d.map_id, d.x, d.y, d.z) {
                    return true;
                }
                let dist_sq = (d.x - pos.x).powi(2) + (d.y - pos.y).powi(2);
                dist_sq <= PATHFIND_CHECK_RANGE_SQ
                    && ctx.interface.nav_can_pathfind_to(d.x, d.y, d.z)
            })
            .collect();
        if !walkable.is_empty() {
            candidates = walkable;
        }
    }
    candidates.sort_by(|a, b| {
        let da = (a.x - pos.x).powi(2) + (a.y - pos.y).powi(2);
        let db = (b.x - pos.x).powi(2) + (b.y - pos.y).powi(2);
        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
    });
    // A cross-continent destination (reached by boat/zeppelin) is only worth it for a real errand the
    // bot can't fulfil on its own continent: following a human master across, or a quest objective.
    // An AUTONOMOUS bot on LOCAL business — a vendor / AH / repair / trainer / grind / gather run —
    // must NOT sail to the far continent for it (there's a vendor in every capital): doing so is how a
    // max-level Town bot in Orgrimmar ended up riding a zeppelin to Stranglethorn and dying there,
    // instead of doing its town business right where it (and any nearby player) already is. So allow
    // the cross-map fallback only for a mastered bot or a quest objective; otherwise a local-purpose
    // bot with no same-continent candidate yields (→ next need / local RPG pottering), staying put.
    //
    // And a quest objective alone is no reason either: an autonomous bot lives near its human (design
    // §16 D22/D23 — bots are placed in the human's zone and imitate questing THERE), and the
    // fallback below takes the first other-continent dest with no level or side check. Live: a
    // level-12 Alliance mage in Elwynn was handed the level-6 Palemane camp in Mulgore, failed to
    // board, and walked the straight line toward it into Burning Steppes, dying to a level-50 drake.
    let allow_cross_map = ctx.interface.factory_has_real_player_master();
    // Spread autonomous `Purpose::Travel` legs across up to 12 distinct camps (>= 120 yd apart)
    // instead of sending every bot leaving a capital to the exact same nearest mob spawn.
    let pool: Vec<&playerbot_world::BotTravelDest> = if exclude_capitals && candidates.len() > 1 {
        let mut diverse: Vec<&playerbot_world::BotTravelDest> = Vec::with_capacity(SPREAD_MAX);
        for &c in &candidates {
            let too_close = diverse
                .iter()
                .any(|d| (d.x - c.x).powi(2) + (d.y - c.y).powi(2) < SPREAD_SEP_SQ);
            if !too_close {
                diverse.push(c);
                if diverse.len() >= SPREAD_MAX {
                    break;
                }
            }
        }
        if diverse.len() > 1 {
            let seed = ctx.bot_handle.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (now / 300_000);
            let rot =
                usize::try_from(seed % u64::try_from(diverse.len()).unwrap_or(1)).unwrap_or(0);
            diverse.rotate_left(rot);
            diverse
        } else {
            candidates.clone()
        }
    } else {
        candidates.clone()
    };
    // Only run the expensive ground `nav_can_pathfind_to` check for near candidates (<= 1,200 yd)
    // and cap checks per tick. Far destinations (> 1,200 yd) exceed Detour's 4-ADT (~1,500 yd)
    // ground corridor anyway and are reached via flight master / long-haul hop, so pathfinding
    // them in the decide phase burned CPU and starved Coarse bots without helping.
    let mut path_checks = 0usize;
    let best = pool
        .iter()
        .copied()
        .find(|d| {
            let dist_sq = (d.x - pos.x).powi(2) + (d.y - pos.y).powi(2);
            if dist_sq > PATHFIND_CHECK_RANGE_SQ {
                return true;
            }
            if path_checks >= MAX_PATHFIND_CHECKS {
                return false;
            }
            path_checks += 1;
            ctx.interface.nav_can_pathfind_to(d.x, d.y, d.z)
        })
        .or_else(|| pool.first().copied())
        .or_else(|| {
            allow_cross_map
                .then(|| {
                    dests.iter().find(|d| {
                        d.map_id != current_map
                            && skill_cap.is_none_or(|cap| u32::from(d.required_skill) <= cap)
                    })
                })
                .flatten()
        });
    if let Some(best) = best {
        let kind = match purpose {
            TravelPurpose::VENDOR | TravelPurpose::REPAIR => TravelKind::Vendor,
            TravelPurpose::TRAINER => TravelKind::Trainer,
            p if p.intersects(TravelPurpose::QUEST_ALL_OBJ) => TravelKind::QuestObjective,
            TravelPurpose::GRIND => TravelKind::GrindSpot,
            TravelPurpose::EXPLORE => TravelKind::Explore,
            TravelPurpose::GENERIC_RPG => TravelKind::Rpg,
            TravelPurpose::AH => TravelKind::AuctionHouse,
            _ => TravelKind::NamedLocation,
        };
        let dest = TravelDestination::new(kind, purpose, best.map_id, best.x, best.y, best.z)
            .with_entry(best.entry);

        crate::travel::planner::set_travel_dest(ctx.blackboard, &dest);
        // Heading to a town NPC (vendor / repair / trainer / auctioneer) →
        // (re)open the "town visit" window so the bot batches all town chores
        // before going back out, instead of leaving after one errand.
        if purpose.intersects(
            TravelPurpose::VENDOR
                | TravelPurpose::REPAIR
                | TravelPurpose::TRAINER
                | TravelPurpose::AH,
        ) {
            ctx.blackboard.set(
                Key::TownErrandUntilMs,
                crate::engine::blackboard::Value::U64(ctx.server_time_ms.saturating_add(60_000)),
            );
        }
        qtrace(
            ctx,
            &format!(
                "chose {:?} dest ({:.0},{:.0}) map{}",
                purpose, best.x, best.y, best.map_id
            ),
        );
        return true;
    }
    false
}

/// An auction house trip under way: the bot waits by the auctioneer until `post_auctions` has
/// listed its loot, rather than walking off to the next need first.
fn waiting_to_post<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> bool {
    let waiting = crate::behaviours::maintenance::post_auctions::on_ah_trip(ctx)
        && !ctx
            .interface
            .get_nearby_npcs(30.0, crate::npc_flags::AUCTIONEER)
            .is_empty();
    if waiting {
        qtrace(ctx, "at the auction house: posting first");
    }
    waiting
}

/// Loot worth listing makes an auction house trip, at most every half hour: how far it may go.
fn ah_trip_need<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> Option<f32> {
    use crate::engine::blackboard::Key;
    let due = super::interpreter::check_setting(ctx, super::Setting::AutoVendor)
        && ctx
            .blackboard
            .get_u64(Key::AhTripNextMs)
            .is_none_or(|next| ctx.server_time_ms >= next);
    if !due {
        return None;
    }
    let range = ah_trip_range(crate::behaviours::maintenance::post_auctions::auction_stacks(ctx));
    if range.is_none() {
        // Too little to list: look through the bags again in a few minutes, not every pick.
        ctx.blackboard.set(
            Key::AhTripNextMs,
            crate::engine::blackboard::Value::U64(
                ctx.server_time_ms.saturating_add(AH_TRIP_RECHECK_MS),
            ),
        );
    }
    range
}

/// The auction house need, when loot worth listing calls for a trip.
fn add_ah_need(
    needs: &mut Vec<(crate::travel::destination::TravelPurpose, f32)>,
    ah_range: Option<f32>,
) {
    if ah_range.is_some() {
        needs.push((
            crate::travel::destination::TravelPurpose::AH,
            AH_TRIP_RELEVANCE,
        ));
        needs.sort_by(|a, b| b.1.total_cmp(&a.1));
    }
}

/// How far the bot looks for a need's destination: an auction house trip's own reach, else the
/// purpose's.
fn need_range(purpose: crate::travel::destination::TravelPurpose, ah_range: Option<f32>) -> f32 {
    use crate::travel::destination::TravelPurpose;
    if purpose == TravelPurpose::TRAINER {
        return CONTINENT_TRAVEL_RANGE;
    }
    if purpose.intersects(TravelPurpose::VENDOR | TravelPurpose::REPAIR) {
        // Wider than `TOWN_LOITER_RANGE` (1,500 yd) so a selling/repair trip picks the nearest
        // village vendor along the route (e.g. Bloodhoof Village, Camp Taurajo) instead of falling
        // through to the capital loiter and walking back to Thunder Bluff.
        return 2_500.0;
    }
    match ah_range {
        Some(range) if purpose == TravelPurpose::AH => range,
        _ => travel_range_for(purpose),
    }
}

/// A chosen auction house destination starts the trip: the bot waits there to post, and plans no
/// other trip soon. Any other purpose leaves the trip state alone.
fn start_ah_trip<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    purpose: crate::travel::destination::TravelPurpose,
    now: u64,
) {
    use crate::engine::blackboard::{Key, Value};
    if purpose != crate::travel::destination::TravelPurpose::AH {
        return;
    }
    crate::log_info!(
        "AUCTION: bot {} heads for the auction house with {} stacks to list",
        ctx.bot_handle,
        ctx.blackboard.get_u32(Key::AhStacks).unwrap_or(0)
    );
    ctx.blackboard.set(
        Key::AhTripUntilMs,
        Value::U64(now.saturating_add(AH_TRIP_MS)),
    );
    ctx.blackboard.set(
        Key::AhTripNextMs,
        Value::U64(now.saturating_add(AH_TRIP_EVERY_MS)),
    );
}

/// The `(average, lowest item)` durability the need table sees. No repair trip the bot can't pay
/// for (`policy::can_repair`): worn gear reads as sound, and the bot keeps working instead of
/// walking to a repairer it can't use.
fn repair_view<W: World + 'static>(ctx: &TickContext<'_, W>, durability: f32) -> (f32, f32) {
    if crate::bot::policy::can_repair(&*ctx.interface, ctx.blackboard, ctx.server_time_ms) {
        (
            durability,
            f32::from(ctx.interface.bot_lowest_item_durability_pct()) / 100.0,
        )
    } else {
        (1.0, 1.0)
    }
}

/// Route a Resurrection-Sickness bot to the nearest same-continent friendly inn (falling back to a
/// friendly capital), or stay put if it is already standing near an innkeeper.
fn try_select_sick_inn_dest<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    now: u64,
) -> BtResult {
    /// Radius (yards) around an innkeeper that counts as "waiting at the inn".
    const AT_INN_RADIUS: f32 = 25.0;
    /// Search radius (yards) for the nearest friendly innkeeper when Resurrection-sick.
    const SICK_INN_RANGE: f32 = 5_000.0;
    if !ctx
        .interface
        .get_nearby_npcs(AT_INN_RADIUS, crate::npc_flags::INNKEEPER)
        .is_empty()
    {
        qtrace(ctx, "resurrection sickness: waiting at the inn");
        return BtResult::Failure;
    }
    if try_select_travel_dest(
        ctx,
        crate::travel::destination::TravelPurpose::INN,
        now,
        SICK_INN_RANGE,
        None,
        QuestFilter::Any,
        false,
    ) || try_select_town_loiter_dest(ctx, now)
    {
        return BtResult::Success;
    }
    BtResult::Failure
}

#[expect(
    clippy::too_many_lines,
    reason = "sequential priority cascade over travel purposes"
)]
pub(crate) fn tick_choose_travel_target<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    use crate::engine::blackboard::Key;

    // Don't overwrite an existing travel destination.
    if ctx.blackboard.get_vec3(Key::TravelDest).is_some() {
        return BtResult::Failure;
    }

    // Don't pick travel targets in combat, while waiting to post at the auction house, or while
    // actively gathering/skinning a node.
    if ctx.in_combat() || waiting_to_post(ctx) || super::gathering::is_gather_or_cast_busy(ctx) {
        return BtResult::Failure;
    }

    maybe_flush_grind_stats(ctx.server_time_ms);

    // Evaluate needs — PlayerBots TravelStrategy priority table. Vendoring is gated on
    // bags being full (not just having a grey), so the bot only makes a vendor run
    // when it actually can't carry more.
    let durability = ctx.interface.get_durability_pct();
    // upstream: PlayerBots playerbot/strategy/values/MaintenanceValues.h — the
    // bag-full maintenance trigger is `AI_VALUE(uint8, "bag space") > 80` (used
    // inventory ≥ 80%). The old `bot_empty_bag_slot_count() < 4` test measured
    // free *equipped-bag-container* slots, so it stayed true the moment a bot had
    // any one bag equipped and never cleared by selling — VENDOR then permanently
    // outranked every other travel decision.
    let bags_full = ctx.interface.bot_bag_space_pct() > 80;
    let has_incomplete_quests = ctx.interface.get_quest_log().iter().any(|q| !q.complete);
    let level = ctx.self_level();
    let has_sellable = ctx.interface.has_sellable_items();
    // "Town visit in progress" — set when the bot heads to any town NPC, kept
    // alive while it still has town chores, so it batches sell + repair before
    // heading back out.
    let town_errand = ctx
        .blackboard
        .get_u64(Key::TownErrandUntilMs)
        .is_some_and(|t| ctx.server_time_ms < t);

    let ah_range = ah_trip_need(ctx);

    let (durability, lowest_durability) = repair_view(ctx, durability);
    let mut needs = crate::travel::planner::evaluate_needs(
        durability,
        lowest_durability,
        bags_full,
        has_sellable,
        has_incomplete_quests,
        town_errand,
        level,
    );

    add_ah_need(&mut needs, ah_range);
    // Broke with broken gear and sellable bag loot: route directly to the nearest friendly vendor
    // so `cash_out` can convert green BoE gear / trade goods / ore / herbs into repair money.
    // Without this, `evaluate_needs` only emits VENDOR when bags > 80% full, so broke bots in
    // `Purpose::Town` with 1–3g of bag loot never walked to a vendor.
    let cash_out_vendor_due = !ctx.interface.factory_has_real_player_master()
        && !ctx.interface.self_is_owned_character()
        && !crate::behaviours::maintenance::cash_out::cash_out_futile(
            ctx.blackboard,
            ctx.server_time_ms,
        )
        && crate::behaviours::maintenance::cash_out::has_cash_out_broken_gear(&*ctx.interface)
        && (crate::behaviours::maintenance::cash_out::cash_out_worth_trip(
            &*ctx.interface,
            ctx.blackboard,
            ctx.server_time_ms,
        ) || (purpose_is(ctx, crate::bot::purpose::Purpose::Town)
            && crate::bot::policy::broke_with_broken_gear(
                &*ctx.interface,
                ctx.blackboard,
                ctx.server_time_ms,
            )
            && (has_sellable
                || crate::behaviours::maintenance::cash_out::cash_out_bag_value(&*ctx.interface)
                    > 0)));
    if cash_out_vendor_due
        && !needs
            .iter()
            .any(|(p, _)| *p == crate::travel::destination::TravelPurpose::VENDOR)
    {
        needs.push((crate::travel::destination::TravelPurpose::VENDOR, 7.5));
        needs.sort_by(|a, b| b.1.total_cmp(&a.1));
    }
    // Out of ammo with the money for it after the repair: a vendor trip, ranked just under a
    // failing-gear repair and full bags (S, Dec 6: ammo "after they can afford repair").
    if super::ammo_trip_due(
        &*ctx.interface,
        ctx.blackboard,
        ctx.self_class_id(),
        level,
        ctx.server_time_ms,
    ) && !needs
        .iter()
        .any(|(p, _)| *p == crate::travel::destination::TravelPurpose::VENDOR)
    {
        needs.push((crate::travel::destination::TravelPurpose::VENDOR, 6.93));
        needs.sort_by(|a, b| b.1.total_cmp(&a.1));
    }

    // Affordable class spells ready to train: head to the nearest class trainer on this continent.
    if crate::behaviours::maintenance::train_class::training_trip_due(
        &*ctx.interface,
        ctx.blackboard,
        level,
        ctx.server_time_ms,
    ) && !needs
        .iter()
        .any(|(p, _)| *p == crate::travel::destination::TravelPurpose::TRAINER)
    {
        needs.push((crate::travel::destination::TravelPurpose::TRAINER, 6.92));
        needs.sort_by(|a, b| b.1.total_cmp(&a.1));
    }

    // Try each need in priority order — query FFI for destinations.
    if is_self_bot(ctx) {
        let summary: Vec<String> = needs
            .iter()
            .map(|(p, _)| {
                let n = ctx.interface.find_travel_dests(p.bits(), 1000.0, 5).len();
                format!("{}={}", p.short_name(), n)
            })
            .collect();
        crate::log_trace!("[QTrace][SELF] ChooseTravel needs: [{}]", summary.join(" "));
    }
    let now = ctx.server_time_ms;

    // Purpose-driven gathering: a bot whose out-of-combat purpose is Gather heads to the nearest node
    // of a gathering profession it actually has — herbalism / mining / skinning — ahead of any grind
    // relocation, through the native travel index. Once there,
    // the maintenance `gather_subtree` collects the node; when its bags fill, `bot::purpose` flips it
    // to `Town` and the need table below routes it to a vendor to sell the mats. upstream: the
    // gather-node branch of PlayerBots' travel target selection.
    if crate::bot::purpose::Purpose::from_u32(ctx.blackboard.get_u32(Key::BotPurpose).unwrap_or(0))
        == crate::bot::purpose::Purpose::Gather
        && let Some((gather, skill_cap)) = best_gather_profession(ctx)
        && try_select_travel_dest(
            ctx,
            gather,
            now,
            LOCAL_TRAVEL_RANGE,
            Some(skill_cap),
            QuestFilter::OwnLog,
            false,
        )
    {
        return BtResult::Success;
    }

    if purpose_is(ctx, crate::bot::purpose::Purpose::Travel) && choose_travel_purpose_leg(ctx, now)
    {
        return BtResult::Success;
    }

    // GRIND is a relocation trip for an EMPTY area. With a level-appropriate mob already in sight,
    // skip it so `travel::build` fails and the Follow selector falls through to the in-place grind
    // subtree just below it — a bot beside a human fights the mobs around it instead of endlessly
    // walking grind-node to grind-node (the "only ever travels, never grinds" report). Errand needs
    // (repair/vendor/turn-in) rank above GRIND, so travel still wins for a real errand.
    let suppress_grind = grind_relocation_suppressed(ctx);
    if suppress_grind {
        qtrace(ctx, "grindable mob in sight — grinding in place");
    }
    // A Town-purpose bot is visiting town: only its town errands (repair, vendor) are its business
    // there, then the capital loiter below. Walking it to a grind spot or a quest objective under
    // the Town purpose sent it questing through the wilds while "visiting town" — and, because a
    // travel leg in progress holds the visit open (`bot::purpose`), it never left the purpose (the
    // live capture: a level-15 paladin crossed Elwynn from quest spot to quest spot for the whole
    // run, died to the Defias there, and still held `town`).
    let visiting_town = purpose_is(ctx, crate::bot::purpose::Purpose::Town);
    // A Town-purpose selling trip with sellable loot (e.g. bags still above the 65% low-water
    // mark, even if below the 80% trigger) should route to the nearest village vendor rather than
    // falling through to `try_select_town_loiter_dest` and marching back to a capital.
    if visiting_town
        && has_sellable
        && !needs
            .iter()
            .any(|(p, _)| *p == crate::travel::destination::TravelPurpose::VENDOR)
    {
        needs.push((crate::travel::destination::TravelPurpose::VENDOR, 6.94));
        needs.sort_by(|a, b| b.1.total_cmp(&a.1));
    }
    if visiting_town && crate::world::wild::is_resurrection_sick(&*ctx.interface, ctx.bot_handle) {
        return try_select_sick_inn_dest(ctx, now);
    }
    for (purpose, _relevance) in &needs {
        if suppress_grind && *purpose == crate::travel::destination::TravelPurpose::GRIND {
            continue;
        }
        if visiting_town
            && !purpose.intersects(
                crate::travel::destination::TravelPurpose::REPAIR
                    | crate::travel::destination::TravelPurpose::VENDOR
                    | crate::travel::destination::TravelPurpose::TRAINER
                    | crate::travel::destination::TravelPurpose::AH,
            )
        {
            continue;
        }
        let range = need_range(*purpose, ah_range);
        if try_select_travel_dest(ctx, *purpose, now, range, None, QuestFilter::OwnLog, false) {
            start_ah_trip(ctx, *purpose, now);
            return BtResult::Success;
        }
    }

    // An idle Town-purpose bot with no local errand makes a long, purposeful journey to its nearest
    // FRIENDLY capital and loiters there (populating cities) instead of pacing the wilderness with the
    // short-hop RpgWander ("bots should never pace in the wild unless it's a really long pace so it
    // looks like they are doing something"). Faction-safe by construction — `try_select_town_loiter_dest`
    // only considers the bot's OWN team's same-continent capitals, never marching a Kalimdor Alliance
    // bot into Orgrimmar. Gated on the Town purpose so a questing/grinding/gathering bot is never
    // pulled off its work; a bot already at its capital yields to `RpgTownChore` for the dwell.
    //
    // A bot too young for town holds the purpose only on a repair errand (`bot::purpose`): it never
    // makes the capital journey. With no repairer in reach, the errand is futile for a while — mark
    // it so (`Key::ServiceFutileUntilMs`), and the purpose sends the bot back out to quest.
    if visiting_town
        && ctx.self_level() < crate::bot::purpose::TOWN_MIN_LEVEL
        && !crate::bot::purpose::stands_in_town(&*ctx.interface)
    {
        ctx.blackboard.set(
            Key::ServiceFutileUntilMs,
            crate::engine::blackboard::Value::U64(now.saturating_add(SERVICE_FUTILE_MS)),
        );
        qtrace(ctx, "young bot's repair errand: no repairer in reach");
        return BtResult::Failure;
    }
    if visiting_town && try_select_town_loiter_dest(ctx, now) {
        return BtResult::Success;
    }

    qtrace(ctx, "no travel dest resolved (will fall through)");
    BtResult::Failure
}

/// Purpose-driven travel (design D23): no quest spot near enough to quest at, so head for the
/// nearest one further away — walking, flying or sailing like any other leg. The leg is marked so
/// the purpose ends on arrival; finding nothing even that far is remembered, and the purpose falls
/// back to questing (and the grind / wander fallbacks) where the bot stands. Returns whether a leg
/// was chosen.
/// Continent-wide fallback radius (yards) for `Purpose::Travel` when the local `wild.travel_range`
/// (3,000 yd) has no level-appropriate outdoor spots — e.g. level 22–44 bots in Stormwind,
/// Orgrimmar, Undercity, Ironforge, Thunder Bluff, or Darnassus whose grind zones sit 3,500–12,000
/// yards away. Still same-continent, faction-safe, level-banded, and sorted nearest-first.
const CONTINENT_TRAVEL_RANGE: f32 = 20_000.0;

fn choose_travel_purpose_leg<W: World + 'static>(ctx: &mut TickContext<'_, W>, now: u64) -> bool {
    use crate::engine::blackboard::{Key, Value};
    use crate::travel::destination::TravelPurpose;
    let range = crate::config::get().wild.travel_range;
    // Silvermoon: a bot leaving a capital city must pick an outdoor leveling spot OUTSIDE capitals.
    // Previously `QUEST_ALL_OBJ | QUEST_GIVER` sorted nearest-first picked another quest giver
    // inside the same capital (so 500+ bots walked across Stormwind/Orgrimmar/Undercity, arrived
    // with no mobs to kill, went idle, and looped straight back into 15-minute `Purpose::Town`).
    // Query outdoor `GRIND` camps first when leaving a capital so the top-30 nearest results aren't
    // filled with in-city NPCs, then fall back to non-capital quest spots — and if nothing sits
    // within `wild.travel_range` (3,000 yd), widen to `CONTINENT_TRAVEL_RANGE` so level 22+ bots
    // in capitals actually reach mid/high-level zones instead of looping in town forever.
    let picked = if ctx.interface.is_in_capital() {
        try_select_travel_dest(
            ctx,
            TravelPurpose::GRIND,
            now,
            range,
            None,
            QuestFilter::Any,
            true,
        ) || try_select_travel_dest(
            ctx,
            TravelPurpose::QUEST_ALL_OBJ | TravelPurpose::QUEST_GIVER,
            now,
            range,
            None,
            QuestFilter::Any,
            true,
        ) || try_select_travel_dest(
            ctx,
            TravelPurpose::GRIND,
            now,
            CONTINENT_TRAVEL_RANGE,
            None,
            QuestFilter::Any,
            true,
        ) || try_select_travel_dest(
            ctx,
            TravelPurpose::QUEST_ALL_OBJ | TravelPurpose::QUEST_GIVER,
            now,
            CONTINENT_TRAVEL_RANGE,
            None,
            QuestFilter::Any,
            true,
        )
    } else {
        try_select_travel_dest(
            ctx,
            TravelPurpose::QUEST_ALL_OBJ | TravelPurpose::QUEST_GIVER | TravelPurpose::GRIND,
            now,
            range,
            None,
            QuestFilter::Any,
            true,
        ) || try_select_travel_dest(
            ctx,
            TravelPurpose::QUEST_ALL_OBJ | TravelPurpose::QUEST_GIVER | TravelPurpose::GRIND,
            now,
            CONTINENT_TRAVEL_RANGE,
            None,
            QuestFilter::Any,
            true,
        )
    };
    if picked {
        ctx.blackboard.set(Key::TravelLegChosen, Value::Bool(true));
        return true;
    }
    ctx.blackboard
        .set(Key::TravelSearchFailedMs, Value::U64(now));
    false
}

/// Which quests a quest destination may belong to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuestFilter {
    /// Only the bot's own incomplete quests (a quest need: it holds quests).
    OwnLog,
    /// Any quest the index offers (it already gates them to the bot's level and side).
    Any,
}

/// Destinations read for a travel leg to a new questing area: many spawns share one camp, so a
/// wider read collects multiple distinct camps/zones to spread bots across.
const TRAVEL_QUERY: u32 = 80;

/// Whether the bot's purpose is `purpose`.
fn purpose_is<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    purpose: crate::bot::purpose::Purpose,
) -> bool {
    use crate::engine::blackboard::Key;
    crate::bot::purpose::Purpose::from_u32(
        ctx.blackboard.get_u32(Key::BotPurpose).unwrap_or(u32::MAX),
    ) == purpose
}

/// A friendly capital city, for the idle-bot town loiter. `team`: `0` = Alliance, `1` = Horde. Coords
/// mirror [`crate::data::named_locations`] (the capital square). A Town-purpose bot with nothing local
/// to do drifts to the nearest SAME-CONTINENT capital of its OWN faction — never an enemy capital
/// (guards would kill it) nor an over-level frontier town. This is the safe, faction-correct successor
/// to the old faction-blind "nearest banker city" resolution that marched a Kalimdor Alliance bot into
/// Orgrimmar.
struct Capital {
    team: u8,
    map: u32,
    x: f32,
    y: f32,
    z: f32,
}

/// The player-faction capitals. Each team has one capital per continent, so a bot always has a
/// same-map friendly capital to drift toward.
const CAPITALS: &[Capital] = &[
    // Alliance
    Capital {
        team: 0,
        map: 0,
        x: -8833.4,
        y: 625.0,
        z: 94.0,
    }, // Stormwind
    Capital {
        team: 0,
        map: 0,
        x: -4981.2,
        y: -881.5,
        z: 502.0,
    }, // Ironforge
    Capital {
        team: 0,
        map: 1,
        x: 9947.5,
        y: 2482.7,
        z: 1316.2,
    }, // Darnassus
    // Horde
    Capital {
        team: 1,
        map: 1,
        x: 1629.9,
        y: -4373.4,
        z: 31.3,
    }, // Orgrimmar
    Capital {
        team: 1,
        map: 1,
        x: -1277.5,
        y: 122.8,
        z: 131.3,
    }, // Thunder Bluff
    Capital {
        team: 1,
        map: 0,
        x: 1633.8,
        y: 240.2,
        z: -43.1,
    }, // Undercity
];

/// Radius (yards) around each capital square inside which a `Purpose::Travel` leveling leg will
/// not land, so bots leaving town head out to real outdoor zones instead of in-city NPCs
/// (600 yd covers Stormwind Keep at 551 yd and all other capital interiors while keeping nearby
/// starter villages like Brill and Kharanos at ~750 yd available).
const CAPITAL_EXCLUSION_YARDS: f32 = 600.0;

fn near_any_capital(map: u32, x: f32, y: f32) -> bool {
    const CAP_SQ: f32 = CAPITAL_EXCLUSION_YARDS * CAPITAL_EXCLUSION_YARDS;
    CAPITALS
        .iter()
        .any(|c| c.map == map && (c.x - x).powi(2) + (c.y - y).powi(2) <= CAP_SQ)
}

/// Known-safe street plaza coordinates for the nearest capital on `map` within `max_range` yards,
/// used by automatic off-mesh unstuck to rescue bots marooned underground or on city rooftops.
pub(crate) fn nearest_capital_square(
    map: u32,
    x: f32,
    y: f32,
    max_range: f32,
) -> Option<(u32, f32, f32, f32)> {
    let max_sq = max_range * max_range;
    CAPITALS
        .iter()
        .filter(|c| c.map == map)
        .filter_map(|c| {
            let d_sq = (c.x - x).powi(2) + (c.y - y).powi(2);
            (d_sq <= max_sq).then_some((d_sq, (c.map, c.x, c.y, c.z)))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, pos)| pos)
}

/// Resolve the nearest same-continent FRIENDLY capital and set it as the travel destination so a
/// Town-purpose bot makes a long, purposeful journey there to loiter (populating cities) instead of
/// pacing the wilderness with `RpgWander`. Returns whether a destination was set. `false` when the bot
/// is already at its capital (within [`IN_TOWN_SQ`] — then `RpgTownChore` drives the dwell), the
/// capital was recently blacklisted as unreachable, or (defensively) its faction has no capital on
/// this map. Faction-safe by construction: only the bot's own team's capitals are considered.
/// How far the bot will travel for a given need. Quest objectives get the tighter
/// [`crate::travel::planner::QUEST_TRAVEL_RANGE`] so a bot works the area it is already in;
/// everything else keeps the general [`LOCAL_TRAVEL_RANGE`].
fn travel_range_for(purpose: crate::travel::destination::TravelPurpose) -> f32 {
    use crate::travel::destination::TravelPurpose;
    if purpose.intersects(TravelPurpose::QUEST_ALL_OBJ) {
        crate::travel::planner::QUEST_TRAVEL_RANGE
    } else {
        LOCAL_TRAVEL_RANGE
    }
}

/// How far a town visit with no errand goes for its capital. Silvermoon: the stock loiter walked a
/// bot from anywhere on the continent to its capital (Arathi to Ironforge), and the walk held the
/// visit open the whole way: 422 of 800 bots held `town` 45 minutes after a restart, most of them
/// healthy and on the road. Old Silvermoon's town trips were errands to the nearest vendor or
/// repairer, never a march across the map.
pub(crate) const TOWN_LOITER_RANGE: f32 = 1_500.0;

/// Whether a friendly capital of `team` lies within [`TOWN_LOITER_RANGE`] of `(map, x, y)`.
pub(crate) fn capital_within_reach(team: u8, map: u32, x: f32, y: f32) -> bool {
    CAPITALS
        .iter()
        .any(|c| c.team == team && c.map == map && (c.x - x).hypot(c.y - y) <= TOWN_LOITER_RANGE)
}

fn try_select_town_loiter_dest<W: World + 'static>(ctx: &mut TickContext<'_, W>, now: u64) -> bool {
    use crate::travel::destination::{TravelDestination, TravelKind, TravelPurpose};
    /// Already within this of the capital square → in town: let `RpgTownChore` loiter, don't re-travel.
    const IN_TOWN_SQ: f32 = 120.0 * 120.0;
    // A bot already in a town (by an inn, a flight master, a bank or an auction house) visits THAT
    // town: it does not walk off to the capital (design D24 town life, D22 placement in towns).
    {
        use crate::npc_flags::{AUCTIONEER, BANKER, FLIGHTMASTER, INNKEEPER};
        /// Radius (yards) of "standing in a town".
        const IN_TOWN_RADIUS: f32 = 80.0;
        if !ctx
            .interface
            .get_nearby_npcs(
                IN_TOWN_RADIUS,
                INNKEEPER | FLIGHTMASTER | BANKER | AUCTIONEER,
            )
            .is_empty()
        {
            return false;
        }
    }
    let pos = ctx.self_pos();
    let team = ctx.self_team();
    let best = CAPITALS
        .iter()
        .filter(|c| {
            c.team == team
                && c.map == pos.map_id
                && (c.x - pos.x).hypot(c.y - pos.y) <= TOWN_LOITER_RANGE
                && !dest_blacklisted(ctx, c.x, c.y, now)
        })
        .min_by(|a, b| {
            let da = (a.x - pos.x).powi(2) + (a.y - pos.y).powi(2);
            let db = (b.x - pos.x).powi(2) + (b.y - pos.y).powi(2);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        });
    let Some(c) = best else {
        return false;
    };
    if (c.x - pos.x).powi(2) + (c.y - pos.y).powi(2) <= IN_TOWN_SQ {
        return false; // already at its capital — RpgTownChore handles the dwell
    }
    // Spread arrivals around the capital square instead of stacking every bot on one coordinate.
    // `CAPITALS` holds a single hard-coded point per city, and travel stops within 5y of its dest,
    // so without this every Town bot of a faction on a continent walks to the SAME spot and stands
    // in the same pile. The offset is derived from the bot's own handle, so it is stable for a given
    // bot (no per-tick jitter that would make it shuffle) and differs between bots.
    let (jx, jy) = loiter_offset(ctx.bot_handle);
    let dest = TravelDestination::new(
        TravelKind::Rpg,
        TravelPurpose::GENERIC_RPG,
        c.map,
        c.x + jx,
        c.y + jy,
        c.z,
    );
    crate::travel::planner::set_travel_dest(ctx.blackboard, &dest);
    qtrace(
        ctx,
        &format!("town loiter → capital ({:.0},{:.0}) map{}", c.x, c.y, c.map),
    );
    true
}

/// Radius (yards) of the ring bots spread over when loitering at a capital. Comfortably inside
/// `IN_TOWN_SQ` (120y) so an offset arrival still counts as "in town" and hands over to
/// `RpgTownChore`, and wide enough that a crowd reads as a city rather than a stack.
const LOITER_SPREAD_YDS: f32 = 45.0;

/// A stable per-bot `(dx, dy)` offset inside the [`LOITER_SPREAD_YDS`] disc, from the bot's handle.
///
/// Deterministic on purpose: the same bot always loiters at the same spot, so it walks there once
/// and stays, rather than being re-aimed every time the destination is recomputed.
///
/// The handle is HASHED rather than used directly. Bot guids are allocated sequentially and are
/// small, so taking `handle % 360` for the angle put consecutive bots one degree apart — and any
/// coarser term (`handle / 360`) was identical across a whole cohort, collapsing the radius too.
/// A sequential run of bots therefore still landed within a yard of each other, which is the pile
/// this offset exists to prevent. The mixer below is `splitmix64`'s finaliser: it decorrelates
/// adjacent inputs, which is exactly the property needed here.
fn loiter_offset(bot_handle: u64) -> (f32, f32) {
    /// Draw a well-distributed `[0, 1)` from `(handle, salt)`. `splitmix64` finaliser.
    fn unit_from(handle: u64, salt: u64) -> f32 {
        let mut z = handle
            .wrapping_add(salt)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        // Top 24 bits over 2^24 — exactly representable in f32, so no rounding to 1.0.
        #[expect(
            clippy::cast_precision_loss,
            reason = "the shift leaves at most 24 bits, which f32 represents exactly"
        )]
        let unit = (z >> 40) as f32 / 16_777_216.0;
        unit
    }

    let angle = unit_from(bot_handle, 0) * std::f32::consts::TAU;
    // sqrt of a uniform draw spreads bots EVENLY over the disc; using the draw directly would
    // bunch them toward the middle, which is where the pile was in the first place.
    let radius = LOITER_SPREAD_YDS * unit_from(bot_handle, 0x5DEE_CE66_D1CE).sqrt();
    (radius * angle.cos(), radius * angle.sin())
}

/// `Bt::ApplyWorldBuffs`. Apply every configured world buff the bot needs
/// directly via `AddAura`, mirroring `WorldBuffAction::NeedWorldBuffs`
/// (`playerbot/strategy/actions/WorldBuffAction.cpp`). The buff list is the
/// bot config's `world_buffs` (so this is AI policy, not a `World` query); a
/// buff is "needed" only when every configured filter matches the bot
/// (faction, class, spec, level range, game event) and the bot does not
/// already hold its aura. A filter field at its `0` sentinel means "any", so
/// it imposes no restriction.
//
// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/WorldBuffAction.cpp [WorldBuffAction::NeedWorldBuffs]
pub(crate) fn tick_apply_world_buffs<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    // C++ derives factionId via reaction to the human faction: Alliance → 1,
    // Horde → 2. Our `unit_team` already resolves to 0=Alliance/1=Horde, so
    // the config's 1-based faction id is simply `team + 1`.
    let bot_faction = u32::from(ctx.self_team()) + 1;
    let bot_class = u32::from(ctx.self_class_id());
    let bot_level = u32::from(ctx.self_level());
    // `GetPlayerSpecTab` is 0-based; the config's `spec_id` is 1-based.
    // An unreadable bot (mid map-transfer) has no spec to key travel off; fall back to tab 0 here —
    // this only picks travel destinations, it never re-specs the bot.
    let bot_spec = ctx.interface.bot_get_spec_tab().unwrap_or(0) + 1;

    let needed: Vec<u32> = crate::config::get()
        .world_buffs
        .iter()
        .filter(|wb| {
            (wb.faction_id == 0 || wb.faction_id == bot_faction)
                && (wb.class_id == 0 || wb.class_id == bot_class)
                && (wb.spec_id == 0 || wb.spec_id == bot_spec)
                && (wb.min_level == 0 || wb.min_level <= bot_level)
                && (wb.max_level == 0 || wb.max_level >= bot_level)
                // TODO upstream: eventId gate needs an active-event seam the BT
                // can reach (`sGameEventMgr.IsActiveEvent`); until one exists we
                // honour only the other five filters and apply event-gated
                // buffs unconditionally.
                && !ctx.interface.has_aura(ctx.bot_handle, SpellId(wb.spell_id))
        })
        .map(|wb| wb.spell_id)
        .collect();
    if needed.is_empty() {
        return BtResult::Failure;
    }
    for spell_id in needed {
        ctx.interface.add_aura(spell_id);
    }
    BtResult::Success
}

/// Travel destinations fitted to the bot's level, or — while Silvermoon recovery has flagged it as
/// struggling (`Key::StruggleLevelDrop`) — to a level that many below its own, so a bot in a death
/// loop heads for an easier area instead of back into the one killing it.
/// upstream: greenbots `playerbot/silvermoon/Recovery.cpp` `[SilvermoonRecoveryTick]`
pub(crate) fn level_fit_travel_dests<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    purpose_flags: u32,
    max_range: f32,
    max_results: u32,
) -> playerbot_world::TravelDestList {
    use crate::engine::blackboard::Key;
    /// Level drop for bots that are broke with broken gear so they farm easier, walkable zones
    /// (e.g. L25 Barrens / Stonetalon / Thousand Needles instead of L30+ Desolace) until repaired.
    const BROKE_BROKEN_LEVEL_DROP: u8 = 4;
    let struggle_drop = ctx
        .blackboard
        .get_u32(Key::StruggleLevelDrop)
        .map_or(0, |d| u8::try_from(d).unwrap_or(u8::MAX));
    let broke_drop = if crate::bot::policy::broke_with_broken_gear(
        &*ctx.interface,
        ctx.blackboard,
        ctx.server_time_ms,
    ) {
        BROKE_BROKEN_LEVEL_DROP
    } else {
        0
    };
    let effective_drop = struggle_drop.max(broke_drop);
    let dests = if effective_drop > 0 {
        let level = ctx.self_level().saturating_sub(effective_drop).max(1);
        ctx.interface
            .find_travel_dests_at_level(purpose_flags, max_range, max_results, level)
    } else {
        ctx.interface
            .find_travel_dests(purpose_flags, max_range, max_results)
    };
    // World PvP avoidance: skip destinations near where players killed the bot in the zone it is
    // avoiding. upstream: greenbots `RelocateGoal.cpp` (`!SilvermoonZoneSafeFor(guid, zoneId)`)
    let Some(map) = ctx.blackboard.get_u32(Key::AvoidMap) else {
        return dests;
    };
    let spots: Vec<(f32, f32)> = [Key::AvoidSpot1, Key::AvoidSpot2]
        .into_iter()
        .filter_map(|key| ctx.blackboard.get_vec3(key))
        .map(|(x, y, _)| (x, y))
        .collect();
    let radius_sq = crate::bot::recovery::AVOID_RADIUS * crate::bot::recovery::AVOID_RADIUS;
    dests
        .iter()
        .filter(|d| {
            d.map_id != map
                || spots
                    .iter()
                    .all(|&(x, y)| (d.x - x).powi(2) + (d.y - y).powi(2) > radius_sq)
        })
        .copied()
        .collect::<Vec<_>>()
        .into()
}

#[cfg(test)]
mod tests {

    #[test]
    fn an_auction_house_trip_needs_three_stacks_and_goes_further_with_five() {
        assert_eq!(ah_trip_range(4), None);
        assert_eq!(ah_trip_range(5), Some(AH_TRIP_NEAR_RANGE));
        assert_eq!(ah_trip_range(6), Some(AH_TRIP_NEAR_RANGE));
        assert_eq!(ah_trip_range(7), Some(AH_TRIP_FAR_RANGE));
    }

    use super::{
        AH_TRIP_FAR_RANGE, AH_TRIP_NEAR_RANGE, LOITER_SPREAD_YDS, ah_trip_range, loiter_offset,
    };

    /// Bots must not all stop on the one hard-coded capital coordinate.
    ///
    /// `CAPITALS` holds a single point per city and travel stops within 5y of its destination, so
    /// every Town bot of a faction on a continent walked to the same spot and stood in a pile —
    /// observed live on prod as groups of up to eight bots sharing an identical position.
    #[test]
    fn bots_loiter_at_different_spots_around_the_capital() {
        let offsets: Vec<(f32, f32)> = (1_u64..=25).map(loiter_offset).collect();

        for (i, a) in offsets.iter().enumerate() {
            for b in offsets.iter().skip(i + 1) {
                let apart = (a.0 - b.0).hypot(a.1 - b.1);
                assert!(
                    apart > 2.0,
                    "two bots resolved to effectively the same loiter spot: \
                     {a:?} vs {b:?} ({apart:.2}y apart)"
                );
            }
        }
    }

    /// The spread has to stay inside the 120y "in town" ring, or an offset arrival would read as
    /// still-travelling and the bot would never hand over to the town-chore dwell.
    #[test]
    fn the_loiter_spread_stays_within_the_in_town_ring() {
        for handle in 1_u64..=500 {
            let (dx, dy) = loiter_offset(handle);
            let dist = dx.hypot(dy);
            assert!(
                dist <= LOITER_SPREAD_YDS,
                "handle {handle} landed {dist}y out, past the {LOITER_SPREAD_YDS}y spread"
            );
        }
    }

    /// Stable per bot: the offset must not be re-rolled, or recomputing the destination would
    /// re-aim the bot every time and produce the very shuffling this whole change removes.
    #[test]
    fn a_bots_loiter_offset_is_stable() {
        assert_eq!(loiter_offset(4242), loiter_offset(4242));
    }

    mod wild {
        use super::super::tick_choose_travel_target;
        use crate::bot::purpose::Purpose;
        use crate::engine::blackboard::{Key, Value};
        use crate::engine::bt_nodes::BtResult;
        use crate::engine::context::tests::TestCtxOwned;
        use crate::travel::destination::TravelPurpose;
        use playerbot_world::BotTravelDest;

        fn owned(purpose: Purpose, dests: Vec<BotTravelDest>) -> TestCtxOwned {
            let mut owned = TestCtxOwned::new();
            owned.snap.self_.is_alive = true;
            owned.snap.self_.level = 20;
            owned.interface.with_state(|s| s.travel_dests = dests);
            owned
                .blackboard
                .set(Key::BotPurpose, Value::U32(purpose.as_u32()));
            owned
        }

        fn quest_spot(x: f32) -> BotTravelDest {
            BotTravelDest {
                entry: 100,
                quest_id: 7,
                purpose: TravelPurpose::QUEST_OBJECTIVE1.bits(),
                map_id: 0,
                x,
                y: 0.0,
                z: 0.0,
                required_skill: 0,
            }
        }

        #[test]
        fn the_travel_purpose_heads_for_a_quest_spot_further_away() {
            let mut owned = owned(Purpose::Travel, vec![quest_spot(-2_000.0)]);
            let mut ctx = owned.ctx();
            assert_eq!(tick_choose_travel_target(&mut ctx), BtResult::Success);
            assert_eq!(
                owned.blackboard.get_vec3(Key::TravelDest),
                Some((-2_000.0, 0.0, 0.0))
            );
            assert_eq!(
                owned.blackboard.get_bool(Key::TravelLegChosen),
                Some(true),
                "the leg is marked so arriving ends the purpose"
            );
        }

        /// An autonomous bot lives near its human (design §16 D22/D23): a quest spot on another
        /// continent is no destination for it — live, a level-12 Elwynn mage handed a Mulgore camp
        /// walked toward it into Burning Steppes. A bot following a real player still crosses.
        #[test]
        fn an_autonomous_bot_never_sails_off_for_a_quest_spot() {
            let far_continent = BotTravelDest {
                map_id: 1,
                ..quest_spot(-2_812.0)
            };
            let mut owned = owned(Purpose::Travel, vec![far_continent]);
            let mut ctx = owned.ctx();
            let _ = tick_choose_travel_target(&mut ctx);
            assert_eq!(owned.blackboard.get_vec3(Key::TravelDest), None);

            let mut mastered = owned_with_master(vec![far_continent]);
            let mut ctx = mastered.ctx();
            let _ = tick_choose_travel_target(&mut ctx);
            assert_eq!(
                mastered.blackboard.get_u32(Key::TravelDestMap),
                Some(1),
                "a bot with a real player master still follows them across"
            );
        }

        fn owned_with_master(dests: Vec<BotTravelDest>) -> TestCtxOwned {
            let mut owned = owned(Purpose::Travel, dests);
            owned
                .interface
                .with_state(|s| s.has_real_player_master = true);
            owned
        }

        #[test]
        fn finding_no_quest_spot_even_far_away_is_remembered() {
            let mut owned = owned(Purpose::Travel, Vec::new());
            let mut ctx = owned.ctx();
            let _ = tick_choose_travel_target(&mut ctx);
            assert!(
                owned
                    .blackboard
                    .get_u64(Key::TravelSearchFailedMs)
                    .is_some()
            );
            assert_eq!(owned.blackboard.get_bool(Key::TravelLegChosen), None);
        }

        #[test]
        fn a_quest_need_goes_only_to_the_bots_own_quests() {
            // Holding no quest 7: a QuestHub-purpose bot's quest NEED (from a quest log) must not
            // walk it to someone else's objective — only the plausible-questing loop does that.
            let mut owned = owned(Purpose::QuestHub, vec![quest_spot(300.0)]);
            let mut ctx = owned.ctx();
            let _ = tick_choose_travel_target(&mut ctx);
            assert_ne!(
                owned.blackboard.get_vec3(Key::TravelDest),
                Some((300.0, 0.0, 0.0))
            );
        }

        #[test]
        fn a_town_bot_standing_in_a_town_stays_there() {
            let mut owned = owned(Purpose::Town, Vec::new());
            owned.snap.self_.team = 0;
            owned.snap.self_.level = 40;
            owned.interface.with_state(|s| s.nearby_npcs = vec![900]);
            let mut ctx = owned.ctx();
            let _ = tick_choose_travel_target(&mut ctx);
            assert_eq!(
                owned.blackboard.get_vec3(Key::TravelDest),
                None,
                "by an inn it does not walk off to the capital"
            );
            let mut away = owned_away();
            let mut ctx = away.ctx();
            assert_eq!(tick_choose_travel_target(&mut ctx), BtResult::Success);
            assert!(
                away.blackboard.get_vec3(Key::TravelDest).is_some(),
                "out in the wild a Town bot does head for its capital"
            );

            // Across the continent from any capital: no march to one (Arathi to Ironforge held
            // the visit open the whole way).
            let mut far = owned_away();
            far.snap.self_.pos.x = 0.0;
            far.snap.self_.pos.y = 0.0;
            let mut ctx = far.ctx();
            let _ = tick_choose_travel_target(&mut ctx);
            assert_eq!(far.blackboard.get_vec3(Key::TravelDest), None);
        }

        /// The live capture: a Town-purpose bot kept walking to quest objectives and grind spots
        /// (and the leg in progress held the visit open). Under the Town purpose only town errands
        /// and the capital count.
        #[test]
        fn a_town_bot_does_not_walk_to_quest_spots_or_grind_spots() {
            let mut grind = quest_spot(150.0);
            grind.quest_id = 0;
            grind.purpose = TravelPurpose::GRIND.bits();
            let mut owned = owned(Purpose::Town, vec![quest_spot(100.0), grind]);
            owned.snap.self_.team = 0;
            owned.snap.self_.level = 40;
            owned.snap.self_.pos.x = -8_033.0;
            owned.snap.self_.pos.y = 625.0;
            owned.interface.with_state(|s| {
                s.quest_log = vec![playerbot_world::BotQuestInfo {
                    quest_id: 7,
                    complete: false,
                }];
            });
            let mut ctx = owned.ctx();
            let _ = tick_choose_travel_target(&mut ctx);
            let dest = owned.blackboard.get_vec3(Key::TravelDest);
            assert_ne!(dest, Some((100.0, 0.0, 0.0)), "not to a quest objective");
            assert_ne!(dest, Some((150.0, 0.0, 0.0)), "not to a grind spot");
            assert!(dest.is_some(), "it heads for its capital instead");
        }

        /// No repair trip the bot can't pay for: with failing gear and no money it doesn't head for
        /// the repairer. upstream: greenbots `RequestGoalAction` (`"should repair" && "can repair"`).
        #[test]
        fn a_broke_bot_makes_no_repair_trip() {
            let repairer = BotTravelDest {
                entry: 200,
                quest_id: 0,
                purpose: TravelPurpose::REPAIR.bits(),
                map_id: 0,
                x: 400.0,
                y: 0.0,
                z: 0.0,
                required_skill: 0,
            };
            // Under the Town purpose only the town errands are tried (the mock's travel index
            // answers every purpose with the same list).
            let mut owned = owned(Purpose::Town, vec![repairer]);
            owned.snap.self_.team = 0;
            owned.snap.self_.level = 30;
            owned
                .interface
                .with_state(|s| s.lowest_item_durability_pct = Some(0));
            let mut ctx = owned.ctx();
            let _ = tick_choose_travel_target(&mut ctx);
            assert_ne!(
                owned.blackboard.get_vec3(Key::TravelDest),
                Some((400.0, 0.0, 0.0)),
                "no money: not to the repairer"
            );
        }

        /// A bot too young for town on a repair errand walks to the nearest repairer, and never to
        /// a capital: with no repairer in reach it marks the errand futile and goes nowhere.
        #[test]
        fn a_young_bots_repair_errand_goes_to_a_repairer_never_a_capital() {
            let repairer = BotTravelDest {
                entry: 200,
                quest_id: 0,
                purpose: TravelPurpose::REPAIR.bits(),
                map_id: 0,
                x: 400.0,
                y: 0.0,
                z: 0.0,
                required_skill: 0,
            };
            let young = |dests| {
                let mut owned = owned(Purpose::Town, dests);
                owned.snap.self_.team = 0;
                owned.snap.self_.level = 7;
                owned.interface.with_state(|s| {
                    s.lowest_item_durability_pct = Some(0);
                    s.money = 300;
                });
                owned
            };

            let mut owned = young(vec![repairer]);
            let mut ctx = owned.ctx();
            assert_eq!(tick_choose_travel_target(&mut ctx), BtResult::Success);
            assert_eq!(
                owned.blackboard.get_vec3(Key::TravelDest),
                Some((400.0, 0.0, 0.0)),
                "to the repairer"
            );

            let mut owned = young(Vec::new());
            let mut ctx = owned.ctx();
            assert_eq!(tick_choose_travel_target(&mut ctx), BtResult::Failure);
            assert_eq!(
                owned.blackboard.get_vec3(Key::TravelDest),
                None,
                "no capital journey for a young bot"
            );
            assert!(
                owned
                    .blackboard
                    .get_u64(Key::ServiceFutileUntilMs)
                    .is_some(),
                "the errand is marked futile, so the purpose ends it"
            );
        }

        /// A Town bot out in Elwynn, 800 yards from Stormwind: within reach of its capital.
        fn owned_away() -> TestCtxOwned {
            let mut owned = owned(Purpose::Town, Vec::new());
            owned.snap.self_.team = 0;
            owned.snap.self_.level = 40;
            owned.snap.self_.pos.x = -8_033.0;
            owned.snap.self_.pos.y = 625.0;
            owned
        }

        /// A bot leaving Stormwind under `Purpose::Travel` must skip in-city quest givers and pick
        /// an outdoor destination outside capital cities.
        #[test]
        fn a_travel_leg_leaving_a_capital_skips_in_city_quest_givers() {
            let in_stormwind = BotTravelDest {
                entry: 1,
                quest_id: 99,
                purpose: TravelPurpose::QUEST_GIVER.bits(),
                map_id: 0,
                x: -8_815.0,
                y: 362.0,
                z: 94.0,
                required_skill: 0,
            };
            let outdoor = BotTravelDest {
                entry: 2,
                quest_id: 0,
                purpose: TravelPurpose::GRIND.bits(),
                map_id: 0,
                x: -10_500.0,
                y: -1_100.0,
                z: 40.0,
                required_skill: 0,
            };
            let mut owned = owned(Purpose::Travel, vec![in_stormwind, outdoor]);
            owned.snap.self_.pos.x = -8_833.0;
            owned.snap.self_.pos.y = 625.0;
            owned.interface.with_state(|s| s.in_capital = true);
            let mut ctx = owned.ctx();
            assert_eq!(tick_choose_travel_target(&mut ctx), BtResult::Success);
            assert_eq!(
                owned.blackboard.get_vec3(Key::TravelDest),
                Some((-10_500.0, -1_100.0, 40.0)),
                "must leave Stormwind instead of walking to an in-city quest giver"
            );
        }

        /// A mid/high-level bot leaving Stormwind whose nearest level-appropriate grind zone sits
        /// beyond `wild.travel_range` (3,000 yd, e.g. STV/Swamp of Sorrows at ~4,500 yd) widens
        /// to `CONTINENT_TRAVEL_RANGE` instead of failing and looping back into `Purpose::Town`.
        #[test]
        fn a_mid_level_bot_leaving_a_capital_widens_to_continent_range() {
            let far_stv = BotTravelDest {
                entry: 3,
                quest_id: 0,
                purpose: TravelPurpose::GRIND.bits(),
                map_id: 0,
                x: -12_500.0,
                y: -300.0,
                z: 20.0,
                required_skill: 0,
            };
            let mut owned = owned(Purpose::Travel, vec![far_stv]);
            owned.snap.self_.level = 32;
            owned.snap.self_.pos.x = -8_833.0;
            owned.snap.self_.pos.y = 625.0;
            owned.interface.with_state(|s| s.in_capital = true);
            let mut ctx = owned.ctx();
            assert_eq!(tick_choose_travel_target(&mut ctx), BtResult::Success);
            assert_eq!(
                owned.blackboard.get_vec3(Key::TravelDest),
                Some((-12_500.0, -300.0, 20.0)),
                "must widen past 3,000 yd to leave Stormwind for a level-appropriate zone"
            );
        }
    }
}
