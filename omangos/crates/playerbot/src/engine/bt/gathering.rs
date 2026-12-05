//! Gathering / profession behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs`
//! monolith split).
//!
//! Profession-gathering leaves: fish (find a spot, cast, continue), gather a herb/ore/object node, and
//! skin a corpse. Byte-identical: the items move verbatim from `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

use super::{SKILL_FISHING, blacklist_dest, dest_blacklisted};

/// Keep a running fishing cast alive: reel in a bite (which grants the skill-up)
/// and immediately recast. Returns Failure when no bobber is out, so it only
/// "sticks" while the bot is actually fishing.
pub(crate) fn tick_fish_continue<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    match ctx.interface.update_fishing() {
        // 2 = caught a fish this tick — recast to keep the skill ticking up.
        2 => {
            ctx.interface.start_fishing();
            BtResult::Running
        }
        // 1 = bobber out, waiting for a bite.
        1 => BtResult::Running,
        // 0 = not fishing (cast ended / never started).
        _ => BtResult::Failure,
    }
}

/// How far a bot will walk to reach a fishing spot. Real fishable water (the
/// hand-placed `FISH_LOCATION` data) is needed because the fishing spell rejects
/// random shoreline; a few hundred yards keeps the trip believable.
const FISH_SPOT_RANGE: f32 = 250.0;

/// `Bt::GoFishing` — walk to the nearest known fishing spot, then cast there.
/// The chosen spot is held on the blackboard so the bot walks to it in one line
/// (and we don't re-scan the spot list every tick).
pub(crate) fn tick_go_fishing<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    const ARRIVAL_SQ: f32 = 4.0 * 4.0;
    use crate::engine::blackboard::{Key, Value};

    if ctx.interface.bot_get_skill_value(SKILL_FISHING) == 0 {
        return BtResult::Failure;
    }

    // Walking to a committed spot?
    if let Some((sx, sy, sz)) = ctx.blackboard.get_vec3(Key::FishSpot) {
        let pos = &ctx.self_pos();
        let dist_sq = (pos.x - sx).powi(2) + (pos.y - sy).powi(2);
        if dist_sq <= ARRIVAL_SQ {
            // At the spot — cast. `start_fishing` finds the open water here and
            // faces it; `ContinueFishing` then drives the bite/recast loop.
            ctx.blackboard.clear(Key::FishSpot);
            if ctx.interface.start_fishing() {
                return BtResult::Running;
            }
            return BtResult::Failure;
        }
        if ctx.interface.move_to(sx, sy, sz) {
            return BtResult::Running;
        }
        ctx.blackboard.clear(Key::FishSpot);
        return BtResult::Failure;
    }

    // No committed spot — find the nearest one and head for it.
    match ctx.interface.nearest_fishing_spot(FISH_SPOT_RANGE) {
        Some(spot) => {
            ctx.blackboard
                .set(Key::FishSpot, Value::Vec3(spot.x, spot.y, spot.z));
            BtResult::Running
        }
        None => BtResult::Failure,
    }
}

/// True while the bot is mid-cast (e.g. Mining, Herbalism, Skinning) or actively walking up to /
/// starting a gather or skin (`GatherApproachSinceMs` fresh within 8 s). `Tree::World` leaves
/// (`rest`, `wild_rest`, `quest_hub`, `travel`, `rpg`, `grind`) yield when this holds so
/// `Tree::Maintenance` (`gather_nodes` / `skin_corpses`) finishes cleanly without being interrupted
/// to eat food or pulled away toward the next quest/travel task.
pub(crate) fn is_gather_or_cast_busy<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    const BUSY_WINDOW_MS: u64 = 8_000;
    ctx.self_is_casting()
        || ctx
            .blackboard
            .get_u64(crate::engine::blackboard::Key::GatherApproachSinceMs)
            .is_some_and(|t| ctx.server_time_ms.saturating_sub(t) <= BUSY_WINDOW_MS)
}

pub(crate) fn tick_gather<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::engine::blackboard::{Key, Value};

    /// How close (yd) the bot must be to work a node — its interact reach.
    const GATHER_RANGE: f32 = 4.0;
    /// Stop this far (yd) IN FRONT of the node rather than walking onto it, so the bot gathers from a
    /// step back like a real player instead of standing on top of the herb/vein.
    const STOP_DIST: f32 = 2.5;
    /// Give up approaching a gather node after this long without reaching it — an unreachable node (on
    /// a rock/ledge the navmesh can't put the bot within range of) that `move_to` would circle forever.
    const GATHER_APPROACH_TIMEOUT_MS: u64 = 8_000;

    let now = ctx.server_time_ms;
    // The nearest gatherable we haven't recently given up on. Skipping blacklisted nodes stops the bot
    // re-locking onto an unreachable one it just abandoned.
    let node = ctx
        .interface
        .get_nearby_gatherables(30.0)
        .iter()
        .copied()
        .find(|&n| {
            let p = ctx.interface.gameobject_position(n);
            !dest_blacklisted(ctx, p.x, p.y, now)
        });
    let Some(node) = node else {
        ctx.blackboard.clear(Key::GatherApproachSinceMs);
        return BtResult::Failure;
    };
    let pos = ctx.interface.gameobject_position(node);

    // A gather cast is running (high-res: a real player is watching) — hold still and let the
    // kneel/cast animation finish; the node is collected when the cast completes.
    if ctx.self_is_casting() || ctx.self_is_channeling() {
        ctx.interface.stop_moving();
        return BtResult::Running;
    }

    // Not yet in reach: walk to a point a couple of yards IN FRONT of the node, not onto it.
    if ctx.interface.gameobject_distance(node) > GATHER_RANGE {
        let me = ctx.self_pos();
        let (dx, dy) = (me.x - pos.x, me.y - pos.y);
        let len = dx.hypot(dy);
        let (tx, ty) = if len > 0.001 {
            (pos.x + dx / len * STOP_DIST, pos.y + dy / len * STOP_DIST)
        } else {
            (pos.x, pos.y)
        };
        // Time out an unreachable node so continuous ticking can't wedge the bot circling it.
        match ctx.blackboard.get_u64(Key::GatherApproachSinceMs) {
            None => ctx
                .blackboard
                .set(Key::GatherApproachSinceMs, Value::U64(now)),
            Some(since) if now.saturating_sub(since) > GATHER_APPROACH_TIMEOUT_MS => {
                blacklist_dest(ctx, pos.x, pos.y, now);
                ctx.blackboard.clear(Key::GatherApproachSinceMs);
                return BtResult::Failure;
            }
            Some(_) => {}
        }
        ctx.interface.move_to(tx, ty, pos.z);
        return BtResult::Running;
    }

    // In reach: stop, face the node, and drive the gather. `gather_node` returns 0 (can't work it),
    // 1 (gathering — a cast started, let it play out next ticks), or 2 (gathered: loot taken, skill
    // checked, node depleted / vein refilled). Keep `GatherApproachSinceMs` stamped on `1` so
    // `Tree::World` yields on the handoff tick before `self_is_casting()` flips true.
    ctx.interface.stop_moving();
    // Drop the travel leg that brought the bot here: its point is the index's spawn spot, a few
    // yards off the node, and a travel executor still walking to it breaks the cast (S watched
    // Iylysea start on a Mageroyal, stop, walk off and come straight back, 2026-12-05).
    if crate::travel::planner::has_travel_dest(ctx.blackboard) {
        crate::travel::planner::clear_travel_dest(ctx.blackboard);
        ctx.interface.clear_travel_target();
    }
    let me = ctx.self_pos();
    ctx.interface.set_facing((pos.y - me.y).atan2(pos.x - me.x));
    match ctx.interface.gather_node(node) {
        2 => {
            ctx.blackboard.clear(Key::GatherApproachSinceMs);
            // Collected — drop the (approximate) travel-index dest that routed us here so the bot
            // re-picks a fresh gather target next tick instead of walking on to the now-empty point.
            crate::travel::planner::clear_travel_dest(ctx.blackboard);
            BtResult::Success
        }
        1 => {
            ctx.blackboard
                .set(Key::GatherApproachSinceMs, Value::U64(now));
            BtResult::Running
        }
        // Can't work this node (the list is skill-filtered, so this is a stale/just-depleted handle) —
        // blacklist so the bot moves on instead of camping it.
        _ => {
            ctx.blackboard.clear(Key::GatherApproachSinceMs);
            blacklist_dest(ctx, pos.x, pos.y, now);
            BtResult::Failure
        }
    }
}

/// `Bt::SkinCorpse`. Skin a nearby corpse of one of the bot's own kills. Skinning is grind-driven: the
/// bot fights mobs, and when a skinnable corpse it can work is nearby it walks up (stopping in front),
/// faces it, and skins it — casting the Skinning spell so a watching player sees the animation
/// (high-resolution), or skinning instantly when nobody can see (low-resolution). Mirrors
/// [`tick_gather`] for corpse targets (creatures, so `unit_*` not `gameobject_*`).
pub(crate) fn tick_skin<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::engine::blackboard::{Key, Value};

    /// `SkillLine` id for skinning — self-gate so only skinners pay the corpse scan.
    const SKILL_SKINNING: u32 = 393;
    /// How close (yd) the bot must be to skin a corpse.
    const SKIN_RANGE: f32 = 4.0;
    /// Stop this far (yd) in front of the corpse rather than standing on top of it.
    const STOP_DIST: f32 = 2.5;
    const SKIN_APPROACH_TIMEOUT_MS: u64 = 8_000;

    if ctx.interface.bot_get_skill_value(SKILL_SKINNING) == 0 {
        return BtResult::Failure;
    }
    let now = ctx.server_time_ms;
    // Nearest skinnable corpse we can work and haven't recently given up on.
    let corpse = ctx
        .interface
        .get_nearby_skinnables(30.0)
        .iter()
        .copied()
        .find(|&c| {
            let p = ctx.interface.unit_position(c);
            !dest_blacklisted(ctx, p.x, p.y, now)
        });
    let Some(corpse) = corpse else {
        ctx.blackboard.clear(Key::GatherApproachSinceMs);
        return BtResult::Failure;
    };
    let pos = ctx.interface.unit_position(corpse);

    // A skinning cast is running (high-res) — hold still and let the animation finish.
    if ctx.self_is_casting() || ctx.self_is_channeling() {
        ctx.interface.stop_moving();
        return BtResult::Running;
    }

    // Not yet in reach: walk to a point a couple of yards in front of the corpse, not onto it.
    if ctx.interface.unit_distance(corpse) > SKIN_RANGE {
        let me = ctx.self_pos();
        let (dx, dy) = (me.x - pos.x, me.y - pos.y);
        let len = dx.hypot(dy);
        let (tx, ty) = if len > 0.001 {
            (pos.x + dx / len * STOP_DIST, pos.y + dy / len * STOP_DIST)
        } else {
            (pos.x, pos.y)
        };
        match ctx.blackboard.get_u64(Key::GatherApproachSinceMs) {
            None => ctx
                .blackboard
                .set(Key::GatherApproachSinceMs, Value::U64(now)),
            Some(since) if now.saturating_sub(since) > SKIN_APPROACH_TIMEOUT_MS => {
                blacklist_dest(ctx, pos.x, pos.y, now);
                ctx.blackboard.clear(Key::GatherApproachSinceMs);
                return BtResult::Failure;
            }
            Some(_) => {}
        }
        ctx.interface.move_to(tx, ty, pos.z);
        return BtResult::Running;
    }

    // In reach: stop, face the corpse, and drive the skin. 0 can't-skin / 1 in-progress / 2 skinned.
    ctx.interface.stop_moving();
    let me = ctx.self_pos();
    ctx.interface.set_facing((pos.y - me.y).atan2(pos.x - me.x));
    match ctx.interface.skin_corpse(corpse) {
        2 => {
            ctx.blackboard.clear(Key::GatherApproachSinceMs);
            BtResult::Success
        }
        1 => {
            ctx.blackboard
                .set(Key::GatherApproachSinceMs, Value::U64(now));
            BtResult::Running
        }
        _ => {
            ctx.blackboard.clear(Key::GatherApproachSinceMs);
            blacklist_dest(ctx, pos.x, pos.y, now);
            BtResult::Failure
        }
    }
}
