//! Combat engage / grind / pull / crowd-control behaviour-tree leaf nodes, extracted from
//! [`super`](super) (the `bt.rs` monolith split).
//!
//! The core PvE combat rotation leaves: grind for mobs, kite / close / engage / pull a target, wait
//! for the attack, pre-heal + heal-interrupt, cast crowd-control (on RTI marker or nearest), assist
//! the raid-target-icon priority, and use a combat potion. Byte-identical: the items move verbatim
//! from `bt.rs`.

use std::sync::atomic::Ordering;

use crate::bot::settings::{BotStateKind, StrategyFlags};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{SpellId, UnitHandle, World};

use super::{
    GRIND_ATTACKED, GRIND_CALLS, GRIND_HAD_NEARBY, GRIND_HAD_TARGET, can_fight_elite, cast,
    maybe_flush_grind_stats, ok, retreat_dest,
};

pub(crate) fn tick_grind<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    /// Engage range for a freshly-picked grind target: beyond this the bot walks up avoidance-routed
    /// (dodging other packs); within it the bot attacks and the combat FSM closes the final gap.
    const GRIND_APPROACH_RANGE: f32 = 15.0;
    if super::gathering::is_gather_or_cast_busy(ctx) {
        return BtResult::Failure;
    }
    GRIND_CALLS.fetch_add(1, Ordering::Relaxed);
    if !ctx.nearby.is_empty() {
        GRIND_HAD_NEARBY.fetch_add(1, Ordering::Relaxed);
    }
    maybe_flush_grind_stats(ctx.server_time_ms);

    let my_level = effective_combat_level(ctx);
    let wild = wild_solo(ctx);
    let take_elites = can_fight_elite(ctx);

    // Re-engage existing target only if it is already in combat or passes the level/XP grind filter
    // (never sprint off to kill a grey mob just because it happened to be selected).
    if let Some(t) = ctx.current_target()
        && ctx.interface.can_attack(t)
        && (ctx.interface.unit_in_combat(t) || grind_pick_ok(ctx, t, my_level, take_elites, wild))
    {
        GRIND_HAD_TARGET.fetch_add(1, Ordering::Relaxed);
        if ctx.engage(t) {
            GRIND_ATTACKED.fetch_add(1, Ordering::Relaxed);
            // Running, NOT Success: `grind_subtree` wraps this in a 2s throttle, and a Success there
            // arms a 2s cooldown during which the grind branch fails and the Follow-mode selector
            // falls through to TRAVEL — the bot then walks off toward a distant grind-relocation dest
            // (pacing) even though a grindable mob is right at its feet, until combat happens to start.
            // Returning Running engages the throttle's running-transparency, so the bot stays COMMITTED
            // to the mob every tick and never gaps into travel; when the swing lands and combat opens,
            // the Combat FSM takes over on the next tick. upstream: a grind pull holds until engaged.
            return BtResult::Running;
        }
    }
    // A wild solo bot (design D23) starts a fight only rested — below the pull line it eats, drinks
    // or waits instead of opening a fight it could lose.
    if wild
        && !crate::world::wild::fit_to_pull(
            &*ctx.interface,
            ctx.bot_handle,
            ctx.self_hp_pct(),
            ctx.self_mana_pct(),
            ctx.self_power_type() == 0 && ctx.self_max_mana() > 0,
        )
    {
        return ctx.fail_why("resting before the next pull");
    }
    // Same grind predicate the belief/travel layers use, so "there is local grind work" agrees
    // everywhere: attackable, level-appropriate, elites only if fit to fight them — and, for a wild
    // solo bot, only a safe pull fought in the clear (`world::wild`). Nearest first, so the map
    // queries of the clear-ground test stop at the first mob that passes.
    let mut by_distance: Vec<(UnitHandle, f32)> = ctx
        .nearby
        .iter()
        .map(|&unit| (unit, ctx.interface.unit_distance(unit)))
        .collect();
    by_distance.sort_by(|a, b| a.1.total_cmp(&b.1));
    let best = by_distance
        .into_iter()
        .map(|(unit, _)| unit)
        .find(|&unit| grind_pick_ok(ctx, unit, my_level, take_elites, wild));
    if let Some(t) = best {
        GRIND_HAD_TARGET.fetch_add(1, Ordering::Relaxed);
        // A freshly-picked target may be well across the zone ("anywhere in sight"). With the
        // `avoid mobs` strategy, walk up to it dodging every *other* hostile pack before engaging —
        // a low-level bot pulling a level-appropriate mob must not path straight through an
        // over-level pack's (level-scaled) aggro and get dragged into a lethal fight. Only engage
        // once close; the combat FSM then closes the final gap. upstream: a free bot runs both
        // `grind` and `avoid mobs`, so its approach to a grind target is already avoidance-routed.
        let avoid = ctx
            .settings
            .strategies
            .has_any(crate::bot::settings::StrategyFlags::AVOID_MOBS);
        if avoid && ctx.interface.unit_distance(t) > GRIND_APPROACH_RANGE {
            let pos = ctx.interface.unit_position(t);
            if ctx.interface.move_to_avoiding_mobs(pos.x, pos.y, pos.z, t) {
                return BtResult::Running;
            }
            // No safe route — fall through and engage anyway rather than freeze in place.
        }
        if ctx.engage(t) {
            GRIND_ATTACKED.fetch_add(1, Ordering::Relaxed);
            // Running (not Success): commit to the just-pulled mob so the 2s grind throttle doesn't
            // gap into travel and pace the bot off toward a distant relocation dest. See the sibling
            // return above.
            return BtResult::Running;
        }
    }
    BtResult::Failure
}

/// Whether this bot gets the wild-solo pull rules (`world::wild`): in no group, serving no master.
pub(crate) fn wild_solo<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    crate::world::wild::is_wild_solo(&*ctx.interface, ctx.master_guid, ctx.bot_handle)
}

/// The bot's effective target level for grinding/questing: its own level minus any active
/// `StruggleLevelDrop` (set by death-loop recovery or broke broken-gear recovery), clamped to >= 1.
pub(crate) fn effective_combat_level<W: World + 'static>(ctx: &TickContext<'_, W>) -> u8 {
    let drop = ctx
        .blackboard
        .get_u32(crate::engine::blackboard::Key::StruggleLevelDrop)
        .and_then(|d| u8::try_from(d).ok())
        .unwrap_or(0);
    ctx.self_level().saturating_sub(drop).max(1)
}

/// The one grind pick filter every grind site shares: the ordinary grind predicate, and for a wild
/// solo bot also a safe pull — a green/yellow con at or below its level, a normal mob, not fighting
/// someone else, and alone (design D23) — and fought clear of every other mob's aggro reach
/// (`quest_hub::fights_in_the_clear`, asked last: it is the one map query).
pub(crate) fn grind_pick_ok<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    unit: UnitHandle,
    my_level: u8,
    take_elites: bool,
    wild: bool,
) -> bool {
    crate::world::grind::is_grindable_mob(&*ctx.interface, unit, my_level, take_elites)
        && (!wild
            || (crate::world::wild::is_safe_pull(
                &*ctx.interface,
                ctx.bot_handle,
                unit,
                my_level,
                ctx.nearby,
            ) && crate::behaviours::free_time::quest_hub::fights_in_the_clear(ctx, unit)))
}

/// `Bt::GrindMobUnderfoot` — condition: is a grindable mob within [`GRIND_UNDERFOOT_RANGE`]?
///
/// Seeds an opportunistic grind ahead of travel so a bot walking somewhere kills a mob it is about
/// to walk past, instead of ignoring it (the "travel ordered before grind → ignores a mob underfoot"
/// gap). The range is deliberately short — this is "a mob is right here", not "there is grind work
/// somewhere in sight" (that is `GrindTarget`'s job once travel yields). Same `is_grindable_mob`
/// predicate as every other grind site, so the three layers agree on what counts.
pub(crate) fn grind_mob_underfoot<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    /// "Underfoot" radius: close enough that a travelling bot is essentially on top of the mob. Short
    /// so a dense zone doesn't stall the bot's journey — only a mob genuinely in its path pre-empts.
    const GRIND_UNDERFOOT_RANGE: f32 = 20.0;

    if super::gathering::is_gather_or_cast_busy(ctx) {
        return BtResult::Failure;
    }

    let my_level = effective_combat_level(ctx);
    let take_elites = can_fight_elite(ctx);
    let wild = wild_solo(ctx);
    let found = ctx.nearby.iter().copied().any(|unit| {
        ctx.interface.unit_distance(unit) <= GRIND_UNDERFOOT_RANGE
            && grind_pick_ok(ctx, unit, my_level, take_elites, wild)
    });
    if found {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// Approach an NPC and interact when close enough.
/// Make an interaction feel human: once the bot reaches `target`, hold for
/// `delay_ms` before completing the action (talk/loot/use). Returns true when
/// the dwell has elapsed; while it returns false the caller should hold still
/// and return Running. Keyed on the target GUID, so moving to a new target
/// restarts the beat.
pub(crate) fn interaction_dwell_done<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    target: u64,
    delay_ms: u64,
) -> bool {
    use crate::engine::blackboard::{Key, Value};
    let now = ctx.server_time_ms;
    if ctx.blackboard.get_u64(Key::ActionDwellTarget) != Some(target) {
        ctx.blackboard
            .set(Key::ActionDwellTarget, Value::U64(target));
        ctx.blackboard.set(Key::ActionDwellSince, Value::U64(now));
        return false;
    }
    let since = ctx.blackboard.get_u64(Key::ActionDwellSince).unwrap_or(now);
    now.saturating_sub(since) >= delay_ms
}

/// No-progress window (ms) before an approach is abandoned. Generous enough that a long walk round
/// a building is never cut short, short enough that a bot does not stand on an unreachable NPC for
/// minutes. Mirrors `tick_travel`'s `FAR_STALL_MS`.
const APPROACH_STALL_MS: u64 = 12_000;

/// Whether the walk toward `npc` is still closing. Resets the tracking whenever the target changes,
/// and reports `false` once [`APPROACH_STALL_MS`] has passed with no meaningful gain.
fn approach_is_progressing<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    npc: u64,
    dist: f32,
) -> bool {
    use crate::engine::blackboard::{Key, Value};

    let now = ctx.server_time_ms;
    let same_target = ctx.blackboard.get_u64(Key::ApproachNpc) == Some(npc);
    let best = ctx.blackboard.get_f32(Key::ApproachMinDistSq);
    if !same_target || best.is_none() {
        ctx.blackboard.set(Key::ApproachNpc, Value::U64(npc));
        ctx.blackboard.set(Key::ApproachMinDistSq, Value::F32(dist));
        ctx.blackboard.set(Key::ApproachProgressMs, Value::U64(now));
        return true;
    }
    // Got meaningfully closer (a yard or better) — that is progress, restart the clock.
    if dist + 1.0 < best.unwrap_or(f32::MAX) {
        ctx.blackboard.set(Key::ApproachMinDistSq, Value::F32(dist));
        ctx.blackboard.set(Key::ApproachProgressMs, Value::U64(now));
        return true;
    }
    let since = ctx
        .blackboard
        .get_u64(Key::ApproachProgressMs)
        .unwrap_or(now);
    now.saturating_sub(since) < APPROACH_STALL_MS
}

/// Drop the approach tracking once the walk ends (arrived, abandoned, or the move was refused).
fn clear_approach_tracking<W: World + 'static>(ctx: &mut TickContext<'_, W>) {
    use crate::engine::blackboard::Key;
    ctx.blackboard.clear(Key::ApproachNpc);
    ctx.blackboard.clear(Key::ApproachMinDistSq);
    ctx.blackboard.clear(Key::ApproachProgressMs);
}

/// Default beat for "talking to" an NPC (vendor / trainer / quest giver).
pub(crate) const NPC_INTERACT_DWELL_MS: u64 = 1_200;

/// How far from an NPC a bot stops to interact — a couple of yards short of the model, never on
/// top of it. A `ClickToMove` aimed at the NPC's exact centre runs to completion on 1.12, walking the
/// bot *into* the model before the arrival check can halt it; aiming a few yards short keeps the bot
/// standing in front of the NPC like a real player. Inside `INTERACTION_DISTANCE` (5yd) either way.
pub(crate) const NPC_INTERACT_STOP: f32 = 3.5;

/// Radius (yards) around a stalled NPC that counts as blacklisted for NPC errand selection.
/// Tighter than `DEST_BLACKLIST_RADIUS` (40yd) so an unreachable shopkeeper in a crowded city
/// ring (like Ironforge) does not suppress reachable vendors in neighbouring stalls.
const NPC_BLACKLIST_RADIUS: f32 = 10.0;

/// True if `npc`'s position was recently blacklisted as unreachable by [`approach_and_interact`].
pub(crate) fn npc_blacklisted<W: World + 'static>(ctx: &TickContext<'_, W>, npc: u64) -> bool {
    let p = ctx.interface.unit_position(npc);
    crate::engine::bt::dest_blacklisted_within(
        ctx,
        p.x,
        p.y,
        ctx.server_time_ms,
        NPC_BLACKLIST_RADIUS,
    )
}

/// Returns the first NPC from `npcs` whose position is not currently blacklisted as unreachable.
pub(crate) fn first_reachable_npc<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    npcs: &[u64],
) -> Option<u64> {
    npcs.iter().copied().find(|&npc| !npc_blacklisted(ctx, npc))
}

pub(crate) fn approach_and_interact<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    npc: u64,
    on_interact: impl FnOnce(&mut TickContext<'_, W>) -> BtResult,
) -> BtResult {
    if npc_blacklisted(ctx, npc) {
        clear_approach_tracking(ctx);
        return BtResult::Failure;
    }
    let dist = ctx.interface.unit_distance(npc);
    if dist > 5.0 {
        // GIVE-UP GUARD. An NPC the bot cannot actually path to wedges this helper forever: it
        // re-issues the same `move_to` every activation, the bot never advances a yard, and the leaf
        // keeps reporting Running so the tree never falls through. Observed live as one bot
        // approaching a quest giver 111 times from an unchanging position, at a distance identical
        // to 14 decimal places.
        //
        // `tick_travel` already solves this for blackboard destinations (progress tracking, a stall
        // timeout, a blacklist ring). Approaches had none of it, and — because this helper stores no
        // destination — none of those guards could ever see the loop. So track progress here too,
        // and on a stall blacklist the NPC's ground so the chooser stops picking it and the tree
        // moves on to something the bot can actually do.
        if !approach_is_progressing(ctx, npc, dist) {
            let p = ctx.interface.unit_position(npc);
            let now = ctx.server_time_ms;
            crate::engine::bt::blacklist_dest(ctx, p.x, p.y, now);
            clear_approach_tracking(ctx);
            return BtResult::Failure;
        }
        // Aim a couple of yards SHORT of the NPC when we have clear line of sight and are making
        // progress — `retreat_dest` yields a point `NPC_INTERACT_STOP` yds out along the NPC→bot
        // line so the bot stops in front of the model instead of walking onto it. When a wall sits
        // between bot and NPC (no LoS) or the bot has stalled for half the stall window (e.g.
        // through an open Ironforge shop window where LoS still passes but the 3.5yd point lands
        // outside the wall!), path straight to the NPC's actual position inside the room so the
        // navmesh routes around through the doorway.
        let stalled_ms = ctx.server_time_ms.saturating_sub(
            ctx.blackboard
                .get_u64(crate::engine::blackboard::Key::ApproachProgressMs)
                .unwrap_or(ctx.server_time_ms),
        );
        let use_short_stop = ctx.interface.has_los(npc) && stalled_ms < APPROACH_STALL_MS / 2;
        let (tx, ty, tz) = if use_short_stop {
            retreat_dest(ctx, npc, NPC_INTERACT_STOP).unwrap_or_else(|| {
                let p = ctx.interface.unit_position(npc);
                (p.x, p.y, p.z)
            })
        } else {
            let p = ctx.interface.unit_position(npc);
            (p.x, p.y, p.z)
        };
        if ctx.interface.move_to(tx, ty, tz) {
            return BtResult::Running;
        }
        clear_approach_tracking(ctx);
        return BtResult::Failure;
    }
    clear_approach_tracking(ctx);
    // Arrived — pause a beat so it looks like a player reading the gossip, not a
    // bot instantly transacting.
    if !interaction_dwell_done(ctx, npc, NPC_INTERACT_DWELL_MS) {
        ctx.interface.stop_moving();
        return BtResult::Running;
    }
    if ctx.interface.interact_npc(npc) {
        return on_interact(ctx);
    }
    BtResult::Failure
}

// ── 11f: generic movement / positioning helpers ────────────────────────────

/// Move directly away from the current target along the target→bot
/// line until the bot sits at `dist * 2` yards from the target. Used by
/// `Bt::KiteFromTarget`. Returns `Failure` when the bot has no target,
/// is already outside `dist`, the horizontal line length collapses to
/// zero (the bot is standing exactly on the target — movement would
/// pick an undefined direction), or the move request is refused by the
/// interface. Returns `Running` on success.
pub(crate) fn tick_kite_from_target<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    dist: f32,
) -> BtResult {
    let Some(target) = ctx.current_target() else {
        return BtResult::Failure;
    };
    if ctx.interface.unit_distance(target) >= dist {
        return BtResult::Failure;
    }
    match retreat_dest(ctx, target, dist * 2.0) {
        Some((x, y, z)) if ctx.interface.move_to(x, y, z) => BtResult::Running,
        _ => BtResult::Failure,
    }
}

/// Chase the current target when outside `dist` yards. Used by
/// upstream `AiPlayerbot.TooCloseDistance` (default 5y) — the gap below which `move style wait`
/// stops holding and lets the bot close the last bit. Hardcoded like the other BT thresholds until
/// `BotAiConfig` is plumbed through `TickContext`.
const MOVE_STYLE_TOO_CLOSE_DISTANCE: f32 = 5.0;

/// How long `CloseToTarget` keeps its line-of-sight walk after the last sample without line of sight.
const LOS_WALK_HOLD_MS: u64 = 1_500;

/// `Bt::CloseToTarget`. Semantically equivalent to `StickToTarget`
/// but kept as its own helper so future divergence (e.g. a "close
/// with leap" variant for classes with a gap closer) lands cleanly.
pub(crate) fn tick_close_to_target<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    dist: f32,
) -> BtResult {
    use crate::engine::blackboard::{Key, Value};
    // No `is_casting` guard — the server handles pausing MoveChase
    // during cast-time spells. We need melee bots to always track.
    let Some(target) = ctx.current_target() else {
        return BtResult::Failure;
    };
    let cur_dist = ctx.interface.unit_distance(target);
    if cur_dist <= dist {
        // In range. A ranged approach this leaf launched walks to a fixed stop point, so a target
        // that closed the gap itself would carry the bot on past the range it asked for (a caster
        // trotting into the mob it meant to nuke). Stop that walk now. A melee contact chase needs
        // no stop — its own generator holds at contact. upstream: `ReachTargetAction::isUseful`
        // turning false once `GetDistance(target) <= range`, which ends the reach movement.
        if ctx.blackboard.get_handle(Key::RangeApproachTarget) == Some(target) {
            ctx.blackboard.clear(Key::RangeApproachTarget);
            if ctx.self_is_moving() {
                ctx.monitor(format_args!(
                    "MOVE: CloseToTarget({dist}) in range at {cur_dist:.1}y -> stop approach"
                ));
                ctx.interface.stop_moving();
            }
        }
        return BtResult::Failure;
    }
    // `move style wait` (upstream `MoveStyleValue::WaitForEnemy`): don't chase a moving enemy that is
    // approaching head-on — hold position and let it close. Gated on the bot being in the target's
    // frontal arc (`!bot_is_behind` == upstream `IsInFront(target, bot, π)`), the target moving, and
    // a gap wider than `TooCloseDistance`. Returns Failure (no chase) like the already-in-range case.
    if ctx.settings.move_style_wait
        && cur_dist > MOVE_STYLE_TOO_CLOSE_DISTANCE
        && ctx.interface.unit_is_moving(target)
        && !ctx.interface.bot_is_behind(target)
    {
        return BtResult::Failure;
    }
    // A bot-led run (D27): a follower never walks past the group into a pack nobody pulled to
    // reach range or sight of its target — it casts from where it stands, or not at all, rather
    // than ninja-pull the next pack (live R13: a mage stepping in for line of sight on the tank's
    // mob walked into the next pack's reach and dragged it in).
    if let Some(threat) = led_approach_threat(ctx, target, cur_dist, dist) {
        ctx.interface.stop_moving();
        ctx.why(format_args!(
            "not stepping in for 0x{target:X}: 0x{threat:X}'s pack is not pulled"
        ));
        return BtResult::Failure;
    }
    // No line of sight → pathfind-WALK to the target's position rather than
    // chase it. `chase`/MoveChase silently reports success even when it can't
    // route (so the bot "decides" it's repositioning while standing still, e.g.
    // beside caged mobs it can't path straight to), whereas `move_to` runs the
    // PathFinder, walks the real route around obstacles, and returns false when
    // there genuinely is no path — letting the focus-abandon take over instead
    // of freezing. This is what lets the bot actually reach LOS and then cast.
    //
    // HYSTERESIS: once LoS is lost, keep walking for `LOS_WALK_HOLD_MS` after the LAST no-LoS sample
    // before going back to the chase. At a pillar/doorway edge LoS flickers tick to tick, and
    // switching generator on every sample (point walk ↔ chase) restarted the spline each tick — the
    // bot twitched in place at the corner instead of walking round it.
    let now = ctx.server_time_ms;
    let has_los = ctx.interface.has_los(target);
    if !has_los {
        ctx.blackboard
            .set(Key::LosWalkUntilMs, Value::U64(now + LOS_WALK_HOLD_MS));
        ctx.blackboard
            .set(Key::LosWalkTarget, Value::Handle(target));
    }
    let walking = !has_los
        || (ctx.blackboard.get_handle(Key::LosWalkTarget) == Some(target)
            && ctx
                .blackboard
                .get_u64(Key::LosWalkUntilMs)
                .is_some_and(|until| now < until));
    if walking {
        ctx.monitor(format_args!(
            "MOVE: CloseToTarget({dist}) no-LOS -> walk to 0x{target:X}",
        ));
        return if ctx.interface.move_to(
            ctx.interface.unit_position(target).x,
            ctx.interface.unit_position(target).y,
            ctx.interface.unit_position(target).z,
        ) {
            BtResult::Running
        } else {
            BtResult::Failure
        };
    }
    ctx.monitor(format_args!(
        "MOVE: CloseToTarget({dist}) cur={cur_dist:.1}y -> chase 0x{target:X}",
    ));
    if ctx.interface.chase(target, dist, 0.0) {
        if dist > playerbot_world::MELEE_CHASE_MAX_DIST {
            ctx.blackboard
                .set(Key::RangeApproachTarget, Value::Handle(target));
        }
        BtResult::Running
    } else {
        BtResult::Failure
    }
}

/// In a bot-led run, for a follower that is no tank: the hostile not yet in the fight whose aggro
/// reach the approach to `target` (from here to `dist` yards short of it, or to it with no line of
/// sight) would walk into, sampled every few yards. `None` outside a led run, for the leader and
/// tanks, and for an approach clear of every pack.
fn led_approach_threat<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    target: UnitHandle,
    cur_dist: f32,
    dist: f32,
) -> Option<UnitHandle> {
    /// Sample the approach every this many yards.
    const STEP: f32 = 4.0;
    /// Look this far around each sample for mobs whose reach could cover it.
    const SCAN: f32 = 40.0;
    let leader = ctx.settings.coordinator.follow_leader?;
    if leader == ctx.bot_handle || ctx.is_tank() || !cur_dist.is_finite() {
        return None;
    }
    let me = ctx.self_pos();
    let at = ctx.interface.unit_position(target);
    let walk = if ctx.interface.has_los(target) {
        (cur_dist - dist).max(0.0)
    } else {
        cur_dist
    };
    let length = cur_dist.max(f32::EPSILON);
    let steps = (walk / STEP).ceil().max(1.0);
    let around = ctx
        .interface
        .aggro_units_near(me.x, me.y, me.z, walk + SCAN);
    let unpulled: Vec<UnitHandle> = around
        .iter()
        .copied()
        .filter(|&u| u != target && !ctx.interface.unit_in_combat(u))
        .collect();
    (1..=crate::num::trunc_f32_u32(steps))
        .map(|i| (crate::num::f32_from_u32(i) * walk / steps).min(walk))
        .find_map(|d| {
            let t = d / length;
            let (x, y) = (me.x + (at.x - me.x) * t, me.y + (at.y - me.y) * t);
            crate::world::wild::aggro_threat_at(&*ctx.interface, &unpulled, x, y, 0.0, &[target])
        })
}

/// Ensure auto-attack / auto-shoot is engaged on the current target.
/// For ranged-equipped bots, tries `auto_shoot` first (Auto Shot for
/// bow/gun/crossbow, Shoot for wand). Falls back to melee `auto_attack`.
/// Always returns Success so the combat Seq continues.
/// Mana % at/below which a caster gives up casting and melees in combat.
const OOM_MELEE_PCT: u64 = 10;

pub(crate) fn tick_engage_target<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(target) = ctx.current_target() else {
        ctx.monitor(format_args!("ENGAGE: no target — pass-through"));
        return BtResult::Success; // no target yet — don't block
    };
    // Don't start auto-shoot/auto-attack while casting — it would
    // interrupt the current spell (especially wand Shoot on mages/priests).
    if ctx.self_is_casting() {
        ctx.why("casting — engage deferred");
        return BtResult::Success;
    }
    // The dungeon coordinator holds the bot off this target (the tank has no safe lead yet): no
    // swing, no shot. `Bt::CoordinatorHold` right after the targeting step stops the rest of the
    // combat pipeline. design: D5.
    if ctx.coordinator_holds(target) {
        ctx.monitor(format_args!(
            "ENGAGE: held by the coordinator on 0x{target:X}"
        ));
        return BtResult::Success;
    }
    // The bot's target is the unit it fights: select it, as a player's target frame shows it. A
    // caster's targeting arms only name the mob for this tick (`pending_target`), so without this a
    // priest fighting back read `tgt=0` for the whole fight — and everything that reads the bot's
    // target between ticks (the kill tally, the back-off check, the "why" line) saw no fight at all.
    // upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/AttackAction.cpp
    // `AttackAction::Attack` (`bot->SetSelectionGuid(guid)`).
    if ctx.self_current_target() != target {
        ctx.interface.select_target(target);
    }
    // Only ranged attackers (hunters, casters with a wand) auto-shoot.
    // Melee bots — rogues, warriors, enhancement/feral/ret/DK — keep a
    // bow/gun/crossbow in the ranged slot for the stats (and for ranged
    // *pulls*, handled separately in `tick_pull`), but in a normal
    // engage they must close and melee. Without this gate a rogue with a
    // crossbow auto-shoots forever and never reaches its energy rotation.
    // A holy paladin alone in the world is a plate-wearing melee class with no ranged damage at
    // all: its seal and judgement need the swing to kill anything (`paladin::holy::offdps`). In a
    // group it keeps its healer's distance.
    let solo_melee_healer = ctx.class == crate::bot::state::PlayerClass::Paladin
        && ctx.role.is_heal()
        && wild_solo(ctx);
    if ctx.is_ranged_or_healer() && !solo_melee_healer {
        // Ranged/caster: auto-shoot with a wand/gun if one is equipped.
        // Otherwise do NOTHING and let the class rotation deal damage with
        // spells — a caster must NEVER melee: `Unit::Attack(.., true)` makes
        // the server chase the bot into melee range, and that movement cancels
        // every cast-time spell (the "mage runs in and melees, cast cancels"
        // loop). Stop any lingering melee swing so the bot holds at range.
        //
        // Out of mana mid-fight: a drained caster has nothing to cast, so it
        // wands — and only a caster with no wand melees with its fists. The
        // OOM arm used to melee first, which held a wand-carrying caster at
        // its casting range swinging at nothing: "caster bots never wand when
        // OOM, they just stand there". There's no cast to cancel when OOM, so
        // the melee chase is harmless here.
        let max_mana = ctx.self_max_mana();
        let oom = ctx.in_combat()
            && max_mana > 0
            && u64::from(ctx.self_mana()) * 100 < u64::from(max_mana) * OOM_MELEE_PCT;
        if ctx.interface.auto_shoot(target) {
            ctx.monitor(format_args!("ENGAGE: auto_shoot on 0x{target:X}"));
        } else if oom && ctx.class != crate::bot::state::PlayerClass::Hunter {
            // Hunters deal Auto Shot damage for 0 mana — never send a ranged-ready hunter into
            // melee chase just because mana dipped below 10% on a tick where auto_shoot missed.
            ctx.interface.attack(target);
            ctx.monitor(format_args!("ENGAGE: OOM melee on 0x{target:X}"));
        } else {
            ctx.interface.auto_attack(false);
        }
    } else {
        // Melee bot — start (or keep) the melee swing on the target. Go through
        // `attack` (→ Unit::Attack, idempotent: a no-op when already swinging
        // the same victim, so it never resets the swing timer).
        ctx.interface.attack(target);
        ctx.monitor(format_args!("ENGAGE: melee attack on 0x{target:X}"));
    }
    BtResult::Success
}

/// `Bt::Pull` — make the bot's pull, while it has one (`Failure`, transparent, when it has none or
/// the pull just ended, so the combat pipeline takes over the same tick).
///
/// Every tick of a pull, in upstream's trigger order:
///
/// 1. **gone / self-defence** — a dead or unattackable target ends it; so does another mob hitting
///    the bot (the one thing a pull yields to — upstream's `PullMultiplier` lets only
///    emergency-relevance actions through);
/// 2. **pull start** (once) — the pet goes passive for the pull, its stance saved;
/// 3. **pull end** — [`pull_end_reached`];
/// 4. **return to the pull position** — a returning pull (`pull back`, or the `pull back` strategy)
///    walks back while the mob is on the bot; a position beyond the react distance is given up for
///    the spot the bot is on, and the master told;
/// 5. **pull action** — out of range: walk into it (a standoff approach, never a melee commit); in
///    range: stop, cast the pre-pull (bear form / seal) if it is not up, then fire the pull action
///    and re-arm the pull timer.
///
/// While the pull runs it answers `Running`, so nothing below it in the combat wrapper — the leash,
/// the coordinator's holds, targeting, positioning, the rotation — moves or retargets the bot; its
/// own moves are `MoveClass::Commanded` (the `pull` behaviour). upstream:
/// `PullStrategy` (`PullMultiplier`), `PullStartAction`, `PullEndTrigger`, `ReturnToPullPosition*`,
/// `ReachPullAction`, `PullAction::Execute`.
pub(crate) fn tick_pull<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(mut pull) = ctx.blackboard.pull else {
        return ctx.fail_why("no pull order");
    };
    let result = step_pull(ctx, &mut pull);
    // `finish_pull` took the record if the pull ended; otherwise keep this tick's progress.
    if ctx.blackboard.pull.is_some() {
        ctx.blackboard.pull = Some(pull);
    }
    result
}

/// One tick of [`tick_pull`]: steps 1–4, then [`fire_pull`].
fn step_pull<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    pull: &mut crate::combat::pull::PullState,
) -> BtResult {
    use crate::combat::pull::{PullPhase, is_ranged};
    use playerbot_world::PetReactState;

    let me = ctx.bot_handle;
    let target = pull.target;
    if !ctx.interface.unit_is_alive(target) || !ctx.interface.can_attack(target) {
        ctx.blackboard.pull = Some(*pull);
        return finish_pull(ctx, "target gone");
    }
    if let Some(other) = other_attacker_on_me(ctx, target) {
        ctx.monitor(format_args!(
            "PULL: 0x{other:X} is on me — fighting back, pull of 0x{target:X} over"
        ));
        ctx.blackboard.pull = Some(*pull);
        return finish_pull(ctx, "self-defence");
    }

    // Pull start: the pet waits out the pull passively. Its stance is saved once — re-saving on a
    // later start would save the PASSIVE it was just given (docs/porting/UPSTREAM_BUGS.md, "a
    // re-armed pull start leaves the pet passive").
    if !pull.started {
        pull.started = true;
        if let Some(stance) = ctx.interface.pet_react_state() {
            pull.pet_react = Some(stance);
            ctx.interface.set_pet_react_state(PetReactState::Passive);
        }
    }

    let returning = pull.return_after
        || ctx
            .settings
            .strategies
            .has(BotStateKind::Combat, StrategyFlags::PULL_BACK);
    let follow_range = if ctx.interface.bot_is_raid_group() {
        ctx.settings.follow_distance_raid
    } else {
        ctx.settings.follow_distance
    };
    let ranged = is_ranged(&*ctx.interface, ctx.class, &ctx.settings.strategies);
    if pull_end_reached(ctx, pull, returning, follow_range, ranged) {
        ctx.blackboard.pull = Some(*pull);
        return finish_pull(ctx, "ended");
    }

    // Return to the pull position — only once the mob is on the bot, so a bot still walking out to
    // its pull is never dragged home (upstream `ReturnToPullPositionAction::isPossible`).
    if returning
        && let Some((px, py, pz)) = pull.position
        && ctx.interface.unit_current_target(target) == me
    {
        let here = ctx.self_pos();
        let away = (here.x - px).hypot(here.y - py).hypot(here.z - pz);
        if away > follow_range {
            if away > crate::config::get().react_distance {
                pull.position = Some((here.x, here.y, here.z));
                if let Some(master) = ctx.master_guid.filter(|&m| m != 0) {
                    ctx.interface.whisper(
                        master,
                        "The pull position is too far to return. I am going to pull where I am now",
                    );
                }
                return BtResult::Running;
            }
            pull.phase = PullPhase::Returning;
            ctx.monitor(format_args!(
                "PULL: returning to ({px:.0}, {py:.0}, {pz:.0}) — {away:.1}y"
            ));
            ctx.interface.move_to(px, py, pz);
            return BtResult::Running;
        }
    }

    if pull.landed() && ctx.interface.unit_current_target(target) == me {
        // Pulled and the mob is coming: hold here (plain pull, or a returning pull back on its
        // spot) — no re-approach, nothing more to fire.
        ctx.why(format_args!(
            "pulled 0x{target:X} — holding for it to arrive"
        ));
        return BtResult::Running;
    }
    fire_pull(ctx, pull)
}

/// Step 5 of [`tick_pull`]: the pre-pull, the reach-pull walk, stop, and the pull action.
fn fire_pull<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    pull: &mut crate::combat::pull::PullState,
) -> BtResult {
    use crate::combat::pull::{PullPhase, approach_range, pre_pull_spell, pull_action, pull_range};

    let me = ctx.bot_handle;
    let target = pull.target;
    let action = pull_action(&*ctx.interface, ctx.class, &ctx.settings.strategies);
    // The pre-pull first (bear form / a seal), as upstream's pull start runs it before the reach.
    if let Some(pre) = action
        .pre
        .and_then(|pre| pre_pull_spell(&*ctx.interface, pre))
        && ctx.interface.can_cast(pre, me)
        && ctx.interface.cast_spell(pre, me)
    {
        ctx.monitor(format_args!("PULL: pre-pull {}", pre.raw()));
        return BtResult::Running;
    }
    let dist = ctx.interface.unit_distance(target);
    if dist > pull_range(&*ctx.interface, &action) {
        // Reach pull: a standoff walk to inside the action's range (`chase` with a ranged distance
        // never installs a melee pursuit — see `playerbot_world::chase`); no `attack`, ever.
        let stop = approach_range(&*ctx.interface, &action);
        ctx.monitor(format_args!(
            "PULL: approaching 0x{target:X} {dist:.1}y -> {stop:.1}y ({})",
            action.name
        ));
        if stop <= playerbot_world::chase::MELEE_CHASE_MAX_DIST {
            // A short-range pull (Judgement's 10 yards, less the reach threshold: 5) is still a
            // walk to a point, never the melee pursuit a `chase` this short installs: that pursuit
            // runs off the chaser's melee victim, and a puller has none — live (R11) a paladin tank
            // stood "approaching" its pull for minutes without a step while the leader re-ordered
            // it every ten seconds. upstream: `ReachPullAction` → `MovementAction::ChaseTo` (a
            // `MovePath` to the end point).
            let (me, at) = (ctx.self_pos(), ctx.interface.unit_position(target));
            let (dx, dy) = (me.x - at.x, me.y - at.y);
            let len = dx.hypot(dy).max(f32::EPSILON);
            let reach = (stop - playerbot_world::chase::CONTACT_DISTANCE).max(0.0);
            ctx.interface
                .move_to(dx / len * reach + at.x, dy / len * reach + at.y, at.z);
        } else if !ctx.interface.chase(target, stop, 0.0) {
            let at = ctx.interface.unit_position(target);
            ctx.interface.move_to(at.x, at.y, at.z);
        }
        return BtResult::Running;
    }
    if !ctx.interface.has_los(target) {
        let at = ctx.interface.unit_position(target);
        ctx.monitor(format_args!(
            "PULL: no line of sight to 0x{target:X} — closing"
        ));
        ctx.interface.move_to(at.x, at.y, at.z);
        return BtResult::Running;
    }
    if ctx.interface.unit_is_moving(me) {
        // Stop before casting: the cast would fail on the move. upstream: `PullAction::Execute`.
        ctx.interface.stop_moving();
        ctx.why("stopping to fire the pull");
        return BtResult::Running;
    }
    let spell = ctx.interface.highest_known_rank(action.spell);
    if ctx.interface.can_cast(spell, target) && ctx.interface.cast_spell(spell, target) {
        // The pull action landed: re-arm the timer so a returning pull has time to walk back.
        // upstream: `PullAction::Execute`'s `strategy->RequestPull(target)`.
        ctx.interface.select_target(target);
        if pull.phase == PullPhase::Approach {
            pull.phase = PullPhase::Pulled;
        }
        pull.timer_ms = ctx.server_time_ms;
        ctx.monitor(format_args!(
            "PULL: {} on 0x{target:X} at {dist:.1}y",
            action.name
        ));
    } else if ctx.interface.cast_recently_refused(spell) {
        ctx.monitor(format_args!(
            "PULL: {} on 0x{target:X} refused by the server — retrying",
            action.name
        ));
        ctx.why(format_args!(
            "refused cast: {} on 0x{target:X} (server refused it) — retrying",
            action.name
        ));
    } else {
        ctx.why(format_args!(
            "{} on 0x{target:X} not castable yet (range / power / cooldown)",
            action.name
        ));
    }
    BtResult::Running
}

/// Whether the pull is over. upstream: `PullEndTrigger::IsActive` — the 15 s cap; otherwise the mob
/// has arrived in melee, is casting in combat (it is not coming), has been not targeting the bot for
/// 10 s, or a ranged bot has it within spell range. A returning pull is only over once it is also
/// back within follow range of its pull position — the cap aside.
fn pull_end_reached<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    pull: &crate::combat::pull::PullState,
    returning: bool,
    follow_range: f32,
    ranged: bool,
) -> bool {
    use crate::combat::pull::{CREATURE_MELEE_RANGE, MAX_PULL_TIME_MS, NOT_COMING_MS};
    let elapsed = ctx.server_time_ms.saturating_sub(pull.timer_ms);
    if elapsed >= MAX_PULL_TIME_MS {
        return true;
    }
    let target = pull.target;
    let dist = ctx.interface.unit_distance(target);
    let arrived = dist <= CREATURE_MELEE_RANGE
        || (ctx.interface.unit_is_casting(target) && ctx.interface.unit_in_combat(target))
        || (elapsed >= NOT_COMING_MS
            && ctx.interface.unit_current_target(target) != ctx.bot_handle)
        || (ranged && dist <= crate::config::get().spell_distance);
    if !arrived {
        return false;
    }
    match pull.position {
        Some((px, py, pz)) if returning => {
            let here = ctx.self_pos();
            (here.x - px).hypot(here.y - py).hypot(here.z - pz) <= follow_range
        }
        _ => true,
    }
}

/// End the pull from the tree: restore the pet and drop the record (`combat::pull::end_pull`).
///
/// A pull that landed hands over to the fight (`Failure`: the combat pipeline engages the pulled mob
/// this tick). One that never landed marks its mob abandoned — the tick then drops the order — and
/// holds this one tick still (`Running`), so the pipeline does not walk on and body-pull it first.
fn finish_pull<W: World + 'static>(ctx: &mut TickContext<'_, W>, why: &str) -> BtResult {
    let Some(pull) = crate::combat::pull::end_pull(&mut *ctx.interface, &mut *ctx.blackboard)
    else {
        return BtResult::Failure;
    };
    ctx.monitor(format_args!("PULL: 0x{:X} over ({why})", pull.target));
    if pull.landed() {
        return BtResult::Failure;
    }
    ctx.blackboard.set(
        crate::engine::blackboard::Key::PullAbandoned,
        crate::engine::blackboard::Value::Handle(pull.target),
    );
    ctx.interface.stop_moving();
    BtResult::Running
}

/// A living mob other than the pull target that has the bot as its victim — the one thing a pull
/// gives way to.
fn other_attacker_on_me<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    pull_target: UnitHandle,
) -> Option<UnitHandle> {
    let me = ctx.bot_handle;
    ctx.attackers.iter().copied().find(|&unit| {
        unit != pull_target
            && ctx.interface.unit_is_alive(unit)
            && ctx.interface.unit_in_combat(unit)
            && ctx.interface.unit_current_target(unit) == me
    })
}

// ── cross-class reactive combat helpers ──────────────────────────

/// `Bt::WaitForAttack`. Pauses until an attacker is within melee range
/// (≤ 8 yards). Used after a pull-back so the tank waits for the mob
/// to arrive instead of running back out to meet it.
pub(crate) fn tick_wait_for_attack<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(target) = ctx.current_target() else {
        return BtResult::Failure;
    };
    let dist = ctx.interface.unit_distance(target);
    if dist <= 8.0 {
        BtResult::Success
    } else {
        BtResult::Running
    }
}

/// `Bt::PreHeal`. Generic cross-class preheal — find the most injured
/// group member and cast the bot's best known heal on them. This runs
/// in the reactive layer so healers respond to damage immediately.
/// Non-healer classes return Failure (no heal spell known).
pub(crate) fn tick_preheal<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::bot::state::PlayerClass;
    use crate::data::spells::vanilla::{druid, paladin, priest, shaman};

    // Pick the class's fastest/cheapest single-target heal.
    let heal_spell = match ctx.class {
        PlayerClass::Priest => priest::FLASH_HEAL,
        PlayerClass::Paladin => paladin::FLASH_OF_LIGHT,
        PlayerClass::Druid => druid::REGROWTH,
        PlayerClass::Shaman => shaman::LESSER_HEALING_WAVE,
        _ => return BtResult::Failure,
    };

    let target = crate::combat::targeting::find_heal_target(ctx, 0.85);
    match target {
        Some(t) => {
            ctx.try_claim_heal(t, 3000);
            cast(ctx, heal_spell, t)
        }
        None => BtResult::Failure,
    }
}

/// `Bt::HealInterrupt`. Cancel the bot's own cast if the heal target
/// is no longer injured (overheal prevention). Uses the
/// `interrupt_own_cast` FFI callback.
pub(crate) fn tick_heal_interrupt<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    // Only relevant if the bot is currently casting
    if !ctx.self_is_casting() {
        return BtResult::Failure;
    }

    // Check if the target we're healing is still injured
    if let Some(target) = ctx.current_target()
        && ctx.interface.unit_max_health(target) > 0
    {
        let pct = crate::num::f32_from_u32(ctx.interface.unit_health(target))
            / crate::num::f32_from_u32(ctx.interface.unit_max_health(target));
        // If the target is above 95% health, cancel the heal
        if pct > 0.95 && ctx.interface.interrupt_own_cast() {
            return BtResult::Success;
        }
    }

    BtResult::Failure
}

// ── 11g: RTI / CC targeting helpers ────────────────────────────────────────

/// Resolve the unit currently wearing icon `icon_0to7` and cast `spell`
/// on it. Used by `Bt::CcCastOnRti`. The `get_unit_with_raid_icon` FFI
/// uses 1..=8 indexing while the settings use 0..=7, so the caller
/// passes the 0..=7 form and we translate here.
/// Whether `spell` can affect a target of the given `CMaNGOS` creature type.
/// Used to pre-filter CC candidates so we don't probe `can_cast` (which
/// allocates a `Spell` on the C++ side) against targets the spell can never
/// hit — meaningful when hundreds of bots scan many adds. `ctype == 0`
/// (players / unknown) is permissive; `can_cast` remains the final authority.
pub(crate) fn cc_spell_targets_type(spell: SpellId, ctype: u8) -> bool {
    // CMaNGOS CreatureType ids.
    const BEAST: u8 = 1;
    const DRAGONKIN: u8 = 2;
    const DEMON: u8 = 3;
    const ELEMENTAL: u8 = 4;
    const UNDEAD: u8 = 6;
    const HUMANOID: u8 = 7;
    const CRITTER: u8 = 8;

    if ctype == 0 {
        return true; // player / unknown — let can_cast decide
    }
    match spell.0 {
        118 => matches!(ctype, BEAST | HUMANOID | CRITTER), // Polymorph
        710 => matches!(ctype, DEMON | ELEMENTAL),          // Banish
        2637 => matches!(ctype, BEAST | DRAGONKIN),         // Hibernate
        10955 => ctype == UNDEAD,                           // Shackle Undead
        6770 | 20066 => ctype == HUMANOID,                  // Sap / Repentance
        // Fear (5782), Entangling Roots (339), etc. have no type restriction.
        _ => true,
    }
}

pub(crate) fn tick_cc_cast_on_rti<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    spell: SpellId,
) -> BtResult {
    // Icons are 1..=8 (star..skull), matching `parse_rti` / `rti_icon_name` / `RTI_KILL_ORDER`.
    // Moon is the conventional "sheep this one" mark, so it is the default CC target.
    let icon = ctx
        .settings
        .preferred_cc_rti_icon
        .unwrap_or(crate::bot::settings::RTI_MOON);
    if !(1..=8).contains(&icon) {
        return BtResult::Failure;
    }
    let Some(unit) = ctx.interface.get_unit_with_raid_icon(icon) else {
        return BtResult::Failure;
    };
    // A crowd control is a debuff: a marked mob already wearing it is held, not re-cast on.
    // upstream: `CastCrowdControlSpellAction` (a `CastRangedDebuffSpellAction`).
    if ctx.interface.has_aura(unit, spell) {
        return BtResult::Failure;
    }
    if !cc_spell_targets_type(spell, ctx.interface.unit_creature_type(unit)) {
        return BtResult::Failure;
    }
    if !ctx.interface.can_cast(spell, unit) {
        return BtResult::Failure;
    }
    cast(ctx, spell, unit)
}

/// Cast `spell` on the nearest attackable unit that is NOT the current
/// target and does NOT already carry `spell`. Mirrors
/// `Bt::CastCrowdControl` — kept as its own helper so future divergence
/// (line-of-sight, facing, aura-stack caps) doesn't disturb the
/// existing reactive code path.
pub(crate) fn tick_cc_cast_on_nearest<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    spell: SpellId,
) -> BtResult {
    // NEVER crowd-control the mob we're actually killing. A caster nukes via
    // `focus_target` and has NO `current_target`, so excluding only
    // current_target let the bot Polymorph the very mob it was Frostbolting.
    // Exclude BOTH the unit target AND the focus. CC is for EXTRA adds only — and
    // with the kill target excluded, a single-mob pull has no CC candidate, so
    // the bot won't poly when there's only one mob (exactly the reported bug).
    let current = ctx.current_target().unwrap_or(0);
    let focus = ctx.settings.focus_target.unwrap_or(0);
    // Cap active CC at ONE add. If any nearby mob already carries our CC, do NOT
    // sheep another — go DPS the kill target instead. Without this, a pull of 3+
    // mobs made the bot polymorph a DIFFERENT add every cycle (sheep A, then B,
    // then C, re-sheep as they break) and it never dealt damage. CC is meant to
    // neutralise ONE extra while the bot kills the rest one at a time.
    let already_cc = ctx
        .nearby
        .iter()
        .copied()
        .any(|u| u != current && u != focus && ctx.interface.has_aura(u, spell));
    if already_cc {
        return BtResult::Failure;
    }
    // Outside a coordinated group the CC is competitive: skip an add another bot has claimed and
    // claim ours before casting, so two casters never sheep the same mob (design D10's fallback).
    let victim = ctx.nearby.iter().copied().find(|&u| {
        u != current
            && u != focus
            && ctx.interface.is_attackable(u)
            // An add is a mob already fighting the party — never one that would have left the
            // party alone. upstream: `CcTargetValue` walks `"attackers"` only.
            && ctx.engaged_with_party(u)
            && cc_spell_targets_type(spell, ctx.interface.unit_creature_type(u))
            && !ctx.interface.has_aura(u, spell)
            && !ctx.is_cc_claimed_by_other(u)
            && ctx.interface.can_cast(spell, u)
    });
    match victim {
        Some(t) if ctx.try_claim_cc(t, CC_CLAIM_TTL_MS) => cast(ctx, spell, t),
        _ => BtResult::Failure,
    }
}

/// How long a competitive CC claim on an add holds (a Polymorph's cast plus margin).
const CC_CLAIM_TTL_MS: u64 = 5_000;

/// Canonical raid-wide kill order, high to low priority.
/// Matches Blizzard's /assist convention and common raid addons:
/// skull → cross → square → moon → triangle → diamond → circle → star.
/// Indices are 1..=8 (FFI convention for `get_unit_with_raid_icon`).
const RTI_KILL_ORDER: [u8; 8] = [
    8, // skull
    7, // cross
    6, // square
    5, // moon
    4, // triangle
    3, // diamond
    2, // circle
    1, // star
];

/// `Bt::AttackRtiPriority`. Unified RTI target acquisition for every
/// class/role. Runs three phases:
///
/// 1. **Assigned multi-select** — if the bot has one or more RTI icons
///    stored in `GroupCoordination::tank_focus_targets` (set by `tank`
///    / `@all tank` commands or the pull resolver), walk those icons
///    in canonical kill order (skull first) and engage the first live
///    attackable mob. For tank-flagged bots this also runs cooperation
///    logic so multi-tank groups don't fight over threat: if another
///    healthy tank already holds the mob, attack without taunting; if
///    that tank is dying (< 15% HP), take over with a taunt.
/// 2. **Preferred icon** — fall back to `preferred_rti_icon`
///    (configured via `rti <icon>` or the addon button) when the bot
///    has no assignments.
/// 3. **Canonical kill order** — walk skull → cross → square → moon →
///    triangle → diamond → circle → star and engage the first painted
///    mob found.
///
/// Falls through to `Failure` when no RTI-marked attackable mob exists,
/// letting the parent `Sel` run the generic assist/protect/aggressive
/// leaves as fallback.
pub(crate) fn tick_attack_rti_priority<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    // 1) Assigned RTI icons (multi-select) — gathered from
    //    GroupCoordination and walked in canonical kill order.
    let mut assigned = [0u8; 8];
    let assigned_count = ctx.group_state.map_or(0, |gs| {
        gs.coordination
            .tank_target_icons(ctx.bot_handle, &mut assigned)
    });

    if assigned_count > 0 {
        for &kill_icon in &RTI_KILL_ORDER {
            // Only consider icons the bot is actually assigned to.
            if !assigned
                .get(..assigned_count)
                .unwrap_or(&[])
                .contains(&kill_icon)
            {
                continue;
            }
            if let Some(unit) = ctx.interface.get_unit_with_raid_icon(kill_icon)
                && ctx.interface.is_attackable(unit)
            {
                return engage_rti_target(ctx, unit, kill_icon, true);
            }
        }
        // Fall through to phases 2+3 so a bot with assignments still
        // engages something when none of the assigned icons are painted.
    }

    // 2) Preferred icon — `rti <icon>` / the addon's icon selector.
    //    Icons are 1..=8 (star..skull) everywhere: that is what `parse_rti` stores, what
    //    `rti_icon_name` prints, and what `RTI_KILL_ORDER` hands `get_unit_with_raid_icon`
    //    directly. This arm used to treat the setting as 0-based and pass `pref + 1`, which shifted
    //    every choice by one icon (`rti moon` hunted the SQUARE) and dropped skull entirely, since
    //    the stored 8 failed the `< 8` guard — so the single most common setting silently did
    //    nothing.
    if let Some(pref) = ctx.settings.preferred_rti_icon
        && (1..=8).contains(&pref)
        && let Some(unit) = ctx.interface.get_unit_with_raid_icon(pref)
        && ctx.interface.is_attackable(unit)
    {
        return engage_rti_target(ctx, unit, pref, false);
    }

    // 3) Canonical kill order fallback.
    for &icon in &RTI_KILL_ORDER {
        if let Some(unit) = ctx.interface.get_unit_with_raid_icon(icon)
            && ctx.interface.is_attackable(unit)
        {
            return engage_rti_target(ctx, unit, icon, false);
        }
    }

    BtResult::Failure
}

/// Engage a specific RTI-marked mob. Shared helper for
/// `tick_attack_rti_priority` used by all three phases.
///
/// When `assigned=true` and the bot runs the `TANK` strategy flag, the
/// helper runs multi-tank cooperation: if another healthy tank already
/// holds the mob, we attack without taunting; if that tank is dying
/// (< 15% HP), we taunt to take over. For non-tanks, for unassigned
/// fallback engagements, and whenever the mob is not already on
/// another tank, `assigned`/role doesn't matter — we just attack.
fn engage_rti_target<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    target: UnitHandle,
    icon: u8,
    assigned: bool,
) -> BtResult {
    // Cooperation + taunt logic only applies to tank-flagged bots
    // that are running an assigned icon. Everyone else skips straight
    // to the attack path.
    let is_tank = assigned
        && ctx
            .settings
            .strategies
            .has_any(crate::bot::settings::StrategyFlags::TANK);

    if is_tank {
        let other_tank_on_target = if ctx.interface.unit_current_target(target) != ctx.bot_handle
            && ctx.interface.unit_current_target(target) != 0
        {
            let members = ctx.group_members();
            members.iter().copied().find(|&h| {
                h != 0
                    && h != ctx.bot_handle
                    && h == ctx.interface.unit_current_target(target)
                    && ctx.interface.group_get_role(h).is_tank()
            })
        } else {
            None
        };

        let should_taunt = if let Some(other_tank) = other_tank_on_target {
            let other_hp_pct = if ctx.interface.unit_max_health(other_tank) > 0 {
                crate::num::f32_from_u32(ctx.interface.unit_health(other_tank))
                    / crate::num::f32_from_u32(ctx.interface.unit_max_health(other_tank))
            } else {
                0.0
            };
            if other_hp_pct > 0.15 {
                ctx.monitor(format_args!(
                    "TARGET: RtiPriority -> cooperate on 0x{target:X} (icon={icon}, other tank 0x{other_tank:X} healthy at {:.0}%)",
                    other_hp_pct * 100.0,
                ));
                false
            } else {
                ctx.monitor(format_args!(
                    "TARGET: RtiPriority -> TAKEOVER 0x{target:X} (icon={icon}, other tank 0x{other_tank:X} dying at {:.0}%)",
                    other_hp_pct * 100.0,
                ));
                true
            }
        } else {
            ctx.interface.unit_current_target(target) != ctx.bot_handle
        };

        if should_taunt && ctx.interface.taunt(target) {
            ctx.monitor(format_args!(
                "TARGET: RtiPriority -> taunt 0x{target:X} (icon={icon})"
            ));
        }
    }

    if ctx.current_target() == Some(target) {
        ctx.pending_target.set(Some(target));
        if assigned {
            ctx.monitor(format_args!(
                "TARGET: RtiPriority -> stay on 0x{target:X} (assigned icon={icon})"
            ));
        }
        return BtResult::Success;
    }

    if ctx.attack(target) {
        let label = if assigned { "assigned" } else { "kill order" };
        ctx.monitor(format_args!(
            "TARGET: RtiPriority -> {label} icon {icon} 0x{target:X}"
        ));
        return BtResult::Success;
    }

    ctx.monitor(format_args!(
        "TARGET: RtiPriority -> attack(0x{target:X}) REFUSED (icon={icon})"
    ));
    BtResult::Failure
}

// ── 11h: consumable / potion helper ────────────────────────────────────────

/// Look up a potion from bags by `category` (0 = buff, 1 = utility),
/// gate on the shared potion cooldown, and use it on self. Used by
/// `Bt::UseBuffPotion` and `Bt::UseUtilityPotion`.
///
/// A potion whose on-use aura the bot already wears is not drunk again (an elixir lasts an hour; its
/// re-use would only waste it). upstream: `UseConsumableAction::HasAnyCandidateAura` / the
/// `!bot->HasAura(..)` gate of each `Use*PotionAction::isUseful`.
pub(crate) fn tick_use_potion<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    category: u8,
) -> BtResult {
    let item = ctx.interface.find_potion_in_bags(category);
    if item.0 == 0 {
        return BtResult::Failure;
    }
    if !ctx.interface.potion_cooldown_ready() {
        return BtResult::Failure;
    }
    let already_active = crate::itempool::host::prototype(item.raw()).is_some_and(|proto| {
        proto.spells.iter().any(|spell| {
            u32::try_from(spell.spell_id).is_ok_and(|id| {
                id != 0
                    && ctx
                        .interface
                        .has_aura(ctx.bot_handle, playerbot_world::SpellId(id))
            })
        })
    });
    if already_active {
        return BtResult::Failure;
    }
    ok(ctx.interface.use_item(item, ctx.bot_handle))
}

#[cfg(test)]
mod tests {
    use super::{APPROACH_STALL_MS, approach_is_progressing, clear_approach_tracking};
    use crate::engine::blackboard::Key;
    use crate::engine::context::tests::TestCtxOwned;

    /// An approach that never closes must be abandoned.
    ///
    /// `approach_and_interact` walks a bot to an NPC without storing any blackboard destination, so
    /// none of the travel guards (progress tracking, stall timeout, blacklist) could see it. An NPC
    /// the bot cannot path to therefore wedged it forever: observed live as one bot re-issuing the
    /// same approach 111 times from an unchanging position, at a distance identical to 14 decimal
    /// places, because the leaf kept reporting Running and the tree never fell through.
    #[test]
    fn an_approach_that_never_closes_gives_up() {
        let mut owned = TestCtxOwned::new();
        let start = owned.time_ms;
        let mut ctx = owned.ctx();

        // First sight of this NPC arms the tracking.
        assert!(approach_is_progressing(&mut ctx, 7, 40.0));
        // Still exactly as far away, but inside the window — keep walking.
        assert!(approach_is_progressing(&mut ctx, 7, 40.0));

        // Past the window with no gain: give up.
        ctx.server_time_ms = start + APPROACH_STALL_MS + 1;
        assert!(
            !approach_is_progressing(&mut ctx, 7, 40.0),
            "an approach that has not gained a yard in {APPROACH_STALL_MS}ms must be abandoned"
        );
    }

    /// Real progress keeps the walk alive however long it takes — a long path round a building must
    /// never be cut short.
    #[test]
    fn closing_the_distance_keeps_the_approach_alive() {
        let mut owned = TestCtxOwned::new();
        let start = owned.time_ms;
        let mut ctx = owned.ctx();

        assert!(approach_is_progressing(&mut ctx, 7, 40.0));
        for (step, dist) in [(1_u64, 30.0_f32), (2, 20.0), (3, 10.0)] {
            ctx.server_time_ms = start + step * (APPROACH_STALL_MS - 1);
            assert!(
                approach_is_progressing(&mut ctx, 7, dist),
                "closing to {dist}y is progress and must restart the clock"
            );
        }
    }

    /// Switching target re-arms the tracking, so a fresh NPC is never judged by the old one's clock.
    #[test]
    fn a_new_target_resets_the_stall_clock() {
        let mut owned = TestCtxOwned::new();
        let start = owned.time_ms;
        let mut ctx = owned.ctx();

        assert!(approach_is_progressing(&mut ctx, 7, 40.0));
        ctx.server_time_ms = start + APPROACH_STALL_MS + 1;
        assert!(!approach_is_progressing(&mut ctx, 7, 40.0));

        // A different NPC starts clean.
        assert!(approach_is_progressing(&mut ctx, 9, 40.0));
        assert_eq!(ctx.blackboard.get_u64(Key::ApproachNpc), Some(9));

        clear_approach_tracking(&mut ctx);
        assert_eq!(ctx.blackboard.get_u64(Key::ApproachNpc), None);
    }
}
