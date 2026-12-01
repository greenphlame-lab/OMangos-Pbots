//! Quest-log behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs` monolith
//! split).
//!
//! Quest-progression leaves: accept quests from nearby givers, abandon grey (trivial) quests, and
//! attack a quest-objective mob. Byte-identical: the items move verbatim from `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

use super::{
    ERRAND_RANGE, MAX_ACTIVE_QUESTS, NPC_FLAG_QUESTGIVER, approach_and_interact, is_traced_bot,
    qtrace,
};

pub(crate) fn tick_accept_quests<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let incomplete = ctx
        .interface
        .get_quest_log()
        .iter()
        .filter(|q| !q.complete)
        .count();
    if incomplete >= MAX_ACTIVE_QUESTS {
        // Carrying enough — fall through so the bot turns in / works objectives
        // (and travels OUT of the hub to do so) instead of grabbing more.
        return BtResult::Failure;
    }

    let npcs = ctx
        .interface
        .get_nearby_npcs(ERRAND_RANGE, NPC_FLAG_QUESTGIVER);
    // Only walk to a quest giver that actually has a quest we can take. Without
    // this, the bot walks to ANY nearby giver — including ones it's already
    // exhausted — gets nothing, and ends up oscillating between the giver and
    // its quest objective, never doing the objective.
    // Skip a giver whose ground was blacklisted as unreachable by a stalled approach — otherwise
    // the bot re-picks the one NPC it demonstrably cannot walk to, every activation, forever.
    let now = ctx.server_time_ms;
    let target = npcs.iter().copied().find(|&n| {
        if !ctx.interface.npc_has_available_quest(n) {
            return false;
        }
        let p = ctx.interface.unit_position(n);
        !super::dest_blacklisted(ctx, p.x, p.y, now)
    });
    if let Some(npc) = target {
        return approach_and_interact(ctx, npc, |ctx| {
            if ctx.interface.accept_all_quests(npc) {
                BtResult::Success
            } else {
                BtResult::Failure
            }
        });
    }
    BtResult::Failure
}

/// Drop grey (trivial / no-XP) quests. A bot that out-levels a zone otherwise
/// keeps low-level quests forever — trying to travel to / work objectives that
/// reward nothing, and (at a hub) milling among the givers that offer them.
/// Only INCOMPLETE quests are dropped; a complete grey quest is still turned in
/// for its item/money reward.
pub(crate) fn tick_abandon_grey_quests<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    let ids: Vec<u32> = {
        let log = ctx.interface.get_quest_log();
        log.iter()
            .filter(|q| !q.complete)
            .map(|q| q.quest_id)
            .collect()
    };
    let grey: Vec<u32> = ids
        .into_iter()
        .filter(|&id| ctx.interface.bot_quest_is_grey(id))
        .collect();
    if grey.is_empty() {
        return BtResult::Failure;
    }
    for id in grey {
        ctx.interface.bot_quest_abandon(id);
        qtrace(ctx, &format!("abandoned grey quest {id}"));
    }
    BtResult::Success
}

pub(crate) fn tick_attack_quest_mob<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let quests = ctx.interface.get_quest_log();
    let has_active = quests.iter().any(|q| !q.complete);
    if !has_active {
        if is_traced_bot(ctx) {
            qtrace(ctx, "AttackQuestMob: no incomplete quests");
        }
        return BtResult::Failure;
    }
    if is_traced_bot(ctx) {
        let attackable = ctx
            .nearby
            .iter()
            .filter(|&&u| ctx.interface.is_attackable(u))
            .count();
        let obj_mobs = ctx
            .nearby
            .iter()
            .filter(|&&u| {
                ctx.interface
                    .is_quest_objective_creature(ctx.interface.unit_npc_entry(u))
            })
            .count();
        let can_atk = ctx
            .nearby
            .iter()
            .filter(|&&u| ctx.interface.can_attack(u))
            .count();
        qtrace(
            ctx,
            &format!(
                "AttackQuestMob: near={} attackable={attackable} canAttack={can_atk} objMobs={obj_mobs}",
                ctx.nearby.len()
            ),
        );
    }
    // Prefer a nearby unit that is actually a kill objective for an incomplete
    // quest (the *right* mob), and only fall back to any attackable unit once
    // the bot is in the objective area. Without the preference the bot would
    // grind whatever is nearest, ignoring which mobs give quest credit.
    // For the quest objective itself, use `can_attack` (allowed-to-attack,
    // incl. NEUTRAL mobs) — not `is_attackable` (hostile only). Quest kill
    // targets are routinely neutral/yellow until provoked (e.g. the undead
    // "Mindless Ones" zombies), so the hostile gate left the bot standing
    // among its objective mobs unable to engage any of them. The generic
    // fallback stays `is_attackable`: outside its objective the bot should
    // only grind things already hostile, not pull random neutral wildlife.
    // Skip a target recently abandoned as unreachable (no LOS / can't path),
    // so the bot picks a DIFFERENT objective mob instead of re-locking onto
    // the one it just gave up on.
    let bad_target = {
        use crate::engine::blackboard::Key;
        match ctx.blackboard.get_u64(Key::BadTargetHandle) {
            Some(h)
                if ctx.server_time_ms
                    < ctx.blackboard.get_u64(Key::BadTargetUntilMs).unwrap_or(0) =>
            {
                h
            }
            _ => 0,
        }
    };
    // Pick the nearest objective mob the bot can actually WALK TO. Collect the
    // valid objective mobs, sort by distance, and take the first one that's
    // pathfind-reachable. This is the fix for the bot freezing among quest mobs
    // it can't reach: rattlecage / caged mobs sit ~28y away with no LOS and no
    // navmesh route, so locking onto the nearest one left the bot unable to walk
    // there, unable to cast, cycling focuses forever. Skipping unreachable mobs
    // means: if a nearby objective mob is reachable it engages it; if NONE are
    // reachable it returns Failure so travel takes over (re-approach the spawn,
    // or move on to another quest) instead of standing frozen.
    let mut obj_candidates: Vec<u64> = ctx
        .nearby
        .iter()
        .copied()
        .filter(|&u| {
            u != bad_target
                && ctx.interface.can_attack(u)
                && ctx
                    .interface
                    .is_quest_objective_creature(ctx.interface.unit_npc_entry(u))
        })
        .collect();
    obj_candidates.sort_by(|&a, &b| {
        ctx.interface
            .unit_distance(a)
            .partial_cmp(&ctx.interface.unit_distance(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let obj_target = obj_candidates.into_iter().find(|&u| {
        ctx.interface.can_pathfind_to(
            ctx.interface.unit_position(u).x,
            ctx.interface.unit_position(u).y,
            ctx.interface.unit_position(u).z,
        )
    });
    // Only engage an actual quest-objective mob here. Do NOT grab a random
    // nearby mob as a fallback — that pins the bot in the Combat FSM and stops
    // it from TRAVELLING to where its real objective is (the DB-resolved mob /
    // item drop-source spawn). When there's no reachable objective mob, this
    // returns Failure so travel (and then grind) take over.
    let target = obj_target;
    // Hand the objective mob to the tick loop, which promotes it to focus_target
    // so the combat FSM engages it with the full class rotation (positioning +
    // casts). Quest mobs are routinely NEUTRAL, so they never trip the combat
    // FSM on their own — without this the bot just held a melee order it
    // couldn't land (a mage "meleeing" at range, never casting).
    if let Some(target) = target {
        ctx.blackboard.set(
            crate::engine::blackboard::Key::EngageTargetHandle,
            crate::engine::blackboard::Value::U64(target),
        );
        // Caster/ranged: don't melee in the world tree. The objective mob was
        // handed to the tick loop (EngageTargetHandle) which promotes it to
        // focus_target → Combat FSM → the rotation casts. Meleeing here would
        // start a server melee-chase that cancels those casts. Just mark the
        // target and stop any lingering swing.
        if ctx.is_ranged_or_healer() {
            ctx.interface.auto_attack(false);
            ctx.pending_target.set(Some(target));
            return BtResult::Success;
        }
        if ctx.attack(target) {
            return BtResult::Success;
        }
    }
    BtResult::Failure
}
