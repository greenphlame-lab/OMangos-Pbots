//! Follow / formation / guard behaviour-tree leaf nodes, extracted from [`super`](super) (the
//! `bt.rs` monolith split).
//!
//! Non-combat positioning leaves: follow the group leader (with formation offsets) and return to a
//! guard post when leashed. Byte-identical: the items move verbatim from `bt.rs`.

use crate::bot::formation::{
    ChaosState, FormationContext, FormationMember, FormationOutput, resolve_formation,
};
use crate::engine::blackboard::{Key as BbKey, Value as BbValue};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{FollowAim, UnitHandle, World};

use super::{HUMANOID_BOUNDING_RADIUS, REFOLLOW_THRESHOLD, is_melee_class};

/// How long after the loot leaf's last tick the follow keeps yielding to it.
const LOOT_HOLD_MS: u64 = 1_500;

pub(crate) fn tick_follow<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    use crate::bot::settings::FollowFormation;
    // Follow the authoritative core group leader, human or bot.
    //
    // Result semantics — this is load-bearing for the follow mode (`Tree::FollowMode`):
    //
    //   * Success — a follow target was resolvable (we either kicked off a
    //     re-follow movement, or we're already close enough to stay put).
    //   * Failure — there is literally no follow target for this bot
    //     (solo, masterless random bot). The selector falls through to
    //     RPG/Grind so unclaimed bots still do something.

    // The leader of a bot-led run (D27) follows nobody: between its orders (a fight's end, the loot
    // window) it stands where it is rather than walking back to the human.
    if ctx.settings.coordinator.follow_leader == Some(ctx.bot_handle) {
        if ctx.interface.travel_target_active() {
            ctx.interface.clear_travel_target();
        }
        ctx.why("leading the run — following nobody");
        return BtResult::Success;
    }
    let Some(target) = pick_follow_target(ctx) else {
        return ctx.fail_why("no one to follow");
    };
    // A bot-led run's leader (D27) is followed on this map only: one that is dead, or out of the
    // instance (released, running back in), is waited for here — never travelled after out of the
    // dungeon, never swapped for the human.
    if ctx.settings.coordinator.follow_leader == Some(target)
        && (!ctx.interface.unit_is_alive(target) || ctx.interface.unit_distance(target) >= f32::MAX)
    {
        if ctx.interface.travel_target_active() {
            ctx.interface.clear_travel_target();
        }
        ctx.interface.stop_moving();
        ctx.why("the leader is down or out — waiting for it here");
        return BtResult::Success;
    }

    // Don't interrupt a long cast (Summon Demon, Hearthstone, etc.) with
    // a movement command — the cast would be cancelled server-side.
    if ctx.self_is_casting() {
        ctx.why("casting — not moving");
        return BtResult::Success;
    }

    // For chase-offset formations (Melee, Queue, Far), the chase movement
    // generator maintains the offset once started. We only need to re-issue
    // when the bot drifts far from the target.
    //
    // For position-based formations (Near, Arrow, Raid, Line, Shield, etc.),
    // the bot must recompute its formation slot each tick as the leader moves.
    // The dedup in CB_MoveTo/CB_Follow prevents redundant commands when the
    // computed position hasn't changed, so we can safely call every tick.
    let uses_chase = matches!(
        ctx.settings.follow_formation,
        FollowFormation::Melee | FollowFormation::Queue | FollowFormation::Far
    );

    let dist_to_target = ctx.interface.unit_distance(target);

    // Travel to a FAR / cross-continent group leader is a CORE operation, not a behaviour-tree
    // decision. The leaf only SETS the destination on the core travel executor; the executor plans a
    // route once (walk / flight-path taxi / boat-zeppelin, with the cross-map carry) and drives it
    // deterministically, leg by leg, on the map thread. This replaces the old BT-driven travel, which
    // made a fresh greedy per-tick decision and oscillated (boarded a boat, was carried across, and
    // immediately re-boarded back), froze, or stranded followers.
    //
    // `master_guid` is the core-selected leader, whether that leader is a player or another bot.
    // Keeping this gate tied to the resolved leader lets a promoted bot regroup its followers.
    if ctx.master_guid == Some(target) {
        /// Beyond this gap (yards), or on another continent, the core travel executor drives the
        /// catch-up; below it the formation follow (a `MoveFollow` chase) keeps station.
        ///
        /// Deliberately SHORT. The chase generator only reliably closes a gap it can path in one hop —
        /// live-verified, followers handed over at 1000-1200y simply parked and never closed it, while
        /// the executor had already carried one of them in from 2500y. "Go to your master" is a core
        /// operation, so the executor owns the whole journey and only releases the bot once it is close
        /// enough for the chase to trivially finish and hold formation. Normal grouped play keeps
        /// followers within a few yards, so this engages only on genuine separation.
        const FAR_FOLLOW_RANGE: f32 = 80.0;
        // The master's TRUE current map+position. `master_location()` resolves it even when the master
        // is on another map — unlike `unit_position(target)`, which reports the bot's OWN spot for an
        // off-map unit and would mask the cross-map move (the bot would think the master is right
        // next to it and set a travel target at its own feet, forever). A master this bot can see
        // (`unit_distance` is finite) is on this map, so its live position is right there; one it can
        // neither see nor locate is offline or mid-transfer — the position is UNKNOWN, and the bot
        // waits for it to resolve instead of guessing. upstream: `MovementAction::Follow` →
        // `!ai->IsSafe(target)` (another map / copy / `IsBeingTeleported`) → `MoveTo2(target)`.
        let visible = dist_to_target < f32::MAX;
        let located = ctx
            .interface
            .master_location()
            .map(|(map, pos)| (map, pos.x, pos.y, pos.z))
            .or_else(|| {
                visible.then(|| {
                    let p = ctx.interface.unit_position(target);
                    (p.map_id, p.x, p.y, p.z)
                })
            });
        let Some((master_map, mx, my, mz)) = located else {
            ctx.monitor(format_args!(
                "FOLLOW: master location unknown (offline / mid-transfer) — holding"
            ));
            ctx.why("master location unknown (offline / mid-transfer) — holding");
            return BtResult::Success;
        };
        // `cross_continent` keys off the master's TRUE map; the far-gap check keeps using
        // `dist_to_target` (the same-map walking distance) — meaningful only when same-map, and ~0
        // cross-map where `cross_continent` already fires.
        let cross_continent = master_map != ctx.self_pos().map_id;

        // A master on this map may want the bot somewhere other than at its side: at its corpse while
        // it is dead, at its landing point while it flies, or — a bot master beyond sight — where that
        // bot is travelling to.
        if visible
            && !cross_continent
            && let Some(aim) = ctx.interface.master_follow_aim()
            && let Some(result) = follow_aim(ctx, aim, dist_to_target)
        {
            return result;
        }

        if cross_continent || dist_to_target > FAR_FOLLOW_RANGE {
            // Only hand over a destination the executor can actually route to (its own map, a
            // transport crossing, or an instance entrance). Asking for an unroutable map would make
            // the planner fall back to a single Walk toward THAT map's coordinates — i.e. march the
            // bot to a meaningless point on this one.
            if ctx.interface.travel_route_exists(master_map) {
                // Set the target every tick with the master's live location — the executor keeps its
                // running plan (idempotent) and only re-plans when the master moves far or a leg
                // fails, so this is cheap. Yield `Running`: the executor owns movement, so don't also
                // formation-follow.
                ctx.interface.set_travel_target(master_map, mx, my, mz);
                ctx.monitor(format_args!("FOLLOW: core executor traveling to master"));
                if cross_continent {
                    ctx.why(format_args!("travelling to master on map {master_map}"));
                } else {
                    ctx.why(format_args!(
                        "travelling to master ({dist_to_target:.0}y > {FAR_FOLLOW_RANGE:.0}y)"
                    ));
                }
                return BtResult::Running;
            }
            return ctx.fail_why(format_args!("no travel route to master's map {master_map}"));
        }
        // Master is on this continent within walking range — drop any finished/stale travel job so the
        // executor stops driving, then fall through to plain formation follow.
        if ctx.interface.travel_target_active() {
            ctx.interface.clear_travel_target();
        }
    }

    // A groupmate walking to / looting a corpse holds station instead of being yanked back to its
    // formation slot: the loot leaf only picks corpses inside the master-relative loot range
    // (`loot::loot_range`, a few yards), so the bot never strays — and re-issuing the follow here
    // replaced the loot walk every second, which then re-issued itself (the loot ↔ follow flip).
    // The far-gap / cross-map catch-up above still runs first.
    let loot_active = ctx
        .blackboard
        .get_u64(BbKey::LootActiveMs)
        .is_some_and(|stamp| ctx.server_time_ms.saturating_sub(stamp) < LOOT_HOLD_MS);
    if loot_active {
        ctx.why("holding station while looting");
        return BtResult::Success;
    }

    if uses_chase && dist_to_target <= REFOLLOW_THRESHOLD {
        // Chase generator is handling it — don't re-issue.
        ctx.why(format_args!(
            "in formation ({dist_to_target:.0}y, chase holds it)"
        ));
        return BtResult::Success;
    }

    // Position-based formations re-resolve their slot every tick. Re-issuing it is free: the
    // per-tick movement arbiter treats a slot within its offset/angle tolerance as the same goal
    // (a no-op while the bot is already moving to it) and holds a changed slot for its commitment
    // dwell, which is what the old 1 s `LastFollowMs` re-issue throttle hand-rolled for this one
    // caller.
    apply_formation_follow(ctx, target);
    ctx.why(format_args!(
        "formation slot ({:?}, leader {dist_to_target:.0}y)",
        ctx.settings.follow_formation
    ));
    BtResult::Success
}

/// Within this gap (yards) of a follow aim the bot has arrived and holds there instead of re-asking
/// the executor every tick.
const AIM_ARRIVE: f32 = 5.0;

/// Act on a [`FollowAim`] for a master on this map: `Some(result)` when the aim decides the tick,
/// `None` to fall through to following the master itself.
///
/// * Corpse — beyond `spell_distance` of it, travel there; within it, stand and wait for the master
///   to come back (upstream returns `false`: no follow move, the ghost is not chased).
/// * Taxi end — always travel to where the flight lands (upstream: `target->IsTaxiFlying()`).
/// * Bot-leader destination — only once the leader is beyond `sight_distance` (upstream's
///   `tDist > sightDistance` gate in front of the `"last long move"` arm).
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/MovementActions.cpp
/// `MovementAction::Follow` (:2322-2368)
fn follow_aim<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    aim: FollowAim,
    dist_to_master: f32,
) -> Option<BtResult> {
    let cfg = crate::config::get();
    let here = ctx.self_pos();
    let at = aim.position();
    let dist = if at.map_id == here.map_id {
        ((at.x - here.x).powi(2) + (at.y - here.y).powi(2) + (at.z - here.z).powi(2)).sqrt()
    } else {
        f32::MAX
    };
    let hold_radius = match aim {
        FollowAim::Corpse(_) => cfg.spell_distance,
        FollowAim::TaxiEnd(_) => AIM_ARRIVE,
        FollowAim::LeaderDestination(_) => {
            if dist_to_master <= cfg.sight_distance {
                return None;
            }
            AIM_ARRIVE
        }
    };
    if dist <= hold_radius {
        // There: hold, and stop any follow chase still trailing the master (a ghost running off to
        // its graveyard must not drag the bot along).
        if ctx.interface.travel_target_active() {
            ctx.interface.clear_travel_target();
        }
        ctx.interface.stop_moving();
        ctx.monitor(format_args!("FOLLOW: holding at the master's {aim:?}"));
        ctx.why(format_args!("holding at the master's {aim:?}"));
        return Some(BtResult::Success);
    }
    if !ctx.interface.travel_route_exists(at.map_id) {
        return None;
    }
    ctx.interface.set_travel_target(at.map_id, at.x, at.y, at.z);
    ctx.monitor(format_args!("FOLLOW: core executor traveling to {aim:?}"));
    ctx.why(format_args!("travelling to the master's {aim:?}"));
    Some(BtResult::Running)
}

/// Pick the follow target handle. Bots follow the authoritative core group leader, human or bot.
pub(crate) fn pick_follow_target<W: World + 'static>(
    ctx: &TickContext<'_, W>,
) -> Option<UnitHandle> {
    // The player's own character running on AI (`.bot self`) is its OWN master
    // (master_guid == bot_handle). It is the leader, not a follower — it must
    // never trail a groupmate (real player or bot). Returning None makes the
    // Follow leaf fail so the follow mode falls through to autonomous questing
    // instead of milling around whoever it's grouped with.
    if ctx.master_guid == Some(ctx.bot_handle) {
        return None;
    }
    // In a bot-led dungeon run the leading bot is the master (D27): one owner, whoever leads the
    // group in the core.
    if let Some(leader) = ctx.settings.coordinator.follow_leader
        && leader != 0
        && leader != ctx.bot_handle
    {
        return Some(leader);
    }
    // `master_guid` comes from the core group context, so every follower sees the same leader. A
    // group leader (including a promoted bot) remains autonomous and chooses the party's purpose.
    match ctx.master_guid {
        Some(master) if master != 0 && master != ctx.bot_handle => Some(master),
        _ => None,
    }
}

/// Resolve the bot's formation slot against `target` and issue the
/// resulting movement command. Chase-offset formations go through
/// `interface.follow(target, offset, angle)`; position-based formations
/// go through `interface.move_to(x, y, z)`.
fn apply_formation_follow<W: World + 'static>(ctx: &mut TickContext<'_, W>, target: UnitHandle) {
    let follow_range = ctx.settings.follow_distance;
    let formation = ctx.settings.follow_formation;

    // Pull the follow target's world position via an extra unit-snapshot
    // FFI call. Position-based formations need the target's `(x,y,z,o)`
    // to rotate offsets; chase-offset formations only need `o` for the
    // angle computation, but the call cost is identical.
    let follow_target = ctx.interface.unit_position(target);

    // Build the group roster for formations that care (line, shield,
    // arrow, raid, near's `group_follow_angle`). Each member's role is
    // resolved via `group_get_role` — this is the only place in the
    // tick that walks the roster, so the cost is bounded.
    let members = ctx.group_members();
    let mut roster: Vec<FormationMember> = Vec::with_capacity(members.len());
    for &h in &members {
        if h == 0 || h == target {
            // Skip empty slots and the leader itself — PlayerBots' roster walks
            // exclude the follow target, and `group_follow_angle` expects
            // the leader already stripped.
            continue;
        }
        let role = ctx.interface.group_get_role(h);
        let is_melee = is_melee_class(ctx.interface.unit_class(h));
        roster.push(FormationMember {
            handle: h,
            role: crate::bot::formation::FormationRole::classify(
                role.is_tank(),
                role.is_heal(),
                is_melee,
            ),
            is_alive: true,
        });
    }

    // Include the bot ITSELF in the roster. `group_members()` returns only the OTHER members, and
    // `group_follow_angle` locates this bot via `self_handle` to choose its slot — with self absent
    // the search falls through so every follower resolves to `frac = 1.0` (the same trailing angle)
    // and they all stack on one point instead of spreading into a formation. Its role is resolved
    // through the same interface calls as the others.
    {
        let role = ctx.interface.group_get_role(ctx.bot_handle);
        let is_melee = is_melee_class(ctx.interface.unit_class(ctx.bot_handle));
        roster.push(FormationMember {
            handle: ctx.bot_handle,
            role: crate::bot::formation::FormationRole::classify(
                role.is_tank(),
                role.is_heal(),
                is_melee,
            ),
            is_alive: true,
        });
    }
    // Canonical order: each follower's `group_members()` differs only by which member is omitted, so
    // without a shared ordering the role-based center-insert in `group_follow_angle` could hand two
    // bots the same slot. Sorting by handle makes every follower build an identical roster and thus
    // agree on a distinct index for each member.
    roster.sort_by_key(|m| m.handle);

    // Load chaos state from blackboard so the jitter stays stable
    // within each 3-second window.
    let chaos_offset = ctx
        .blackboard
        .get_vec2(BbKey::ChaosOffset)
        .unwrap_or((0.0, 0.0));
    let chaos_in = ChaosState {
        dx: chaos_offset.0,
        dy: chaos_offset.1,
        last_change_secs: ctx
            .blackboard
            .get_u64(BbKey::ChaosLastChangeSecs)
            .unwrap_or(0),
    };

    let fctx = FormationContext {
        self_handle: ctx.bot_handle,
        follow_target,
        follow_range,
        bounding_radius: HUMANOID_BOUNDING_RADIUS,
        current_target: None,
        group: &roster,
        now_secs: ctx.server_time_ms / 1000,
        chaos_state: chaos_in,
        // `custom` formation offset plumbing lands when the
        // `setposition` command is ported (PlayerBots `SetPositionAction`).
        // Until then Custom falls back to `near`.
        custom_offset: None,
    };

    let result = resolve_formation(formation, &fctx);

    // Persist chaos state for the next tick.
    if result.chaos_state != chaos_in {
        ctx.blackboard.set(
            BbKey::ChaosOffset,
            BbValue::Vec2(result.chaos_state.dx, result.chaos_state.dy),
        );
        ctx.blackboard.set(
            BbKey::ChaosLastChangeSecs,
            BbValue::U64(result.chaos_state.last_change_secs),
        );
    }

    match result.output {
        FormationOutput::ChaseOffset { offset, angle } => {
            ctx.interface.follow(target, offset, angle);
        }
        FormationOutput::Position { x, y, z: _ } => {
            // Convert absolute position to follow offset so we can use
            // MoveFollow (smooth target tracking) instead of MovePoint
            // (restarts spline every tick, causing stutter).
            let tx = follow_target.x;
            let ty = follow_target.y;
            let dx = x - tx;
            let dy = y - ty;
            let offset = dx.hypot(dy).max(0.5);
            let angle = dy.atan2(dx) - follow_target.o;
            ctx.interface.follow(target, offset, angle);
        }
    }
}

// ── Guard return ────────────────────────────────────────────────────────────

const GUARD_LEASH_DIST: f32 = 5.0;

pub(crate) fn tick_guard_return<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if let Some((gx, gy, gz)) = ctx.settings.guard_position {
        let pos = &ctx.self_pos();
        let dx = pos.x - gx;
        let dy = pos.y - gy;
        let dist = dx.hypot(dy);
        if dist > GUARD_LEASH_DIST && ctx.interface.move_to(gx, gy, gz) {
            ctx.why(format_args!("{dist:.0}y from guard post — returning"));
            return BtResult::Running;
        }
        ctx.why(format_args!("at guard post ({dist:.0}y)"));
        return BtResult::Failure;
    }
    ctx.fail_why("no guard post")
}
