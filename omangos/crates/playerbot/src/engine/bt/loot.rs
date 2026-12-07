//! Loot behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs` monolith split).
//!
//! Looting leaves: loot a corpse/object, loot a quest container, and vote on / auto-pass group loot
//! rolls. Byte-identical: the items move verbatim from `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

use super::{interaction_dwell_done, ok};

pub(crate) fn tick_loot<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    // Never stand up mid-drink/eat just to walk over and loot a corpse — moving cancels the
    // food/drink aura and wastes the water/food. Finish the meal first, then loot.
    if super::self_sustain::mid_meal(ctx) {
        return BtResult::Failure;
    }
    // Bags full → do NOT loot. With no free space the loot never fits, the
    // corpse stays lootable, and the bot loops walking-to / opening it forever —
    // which BLOCKS the fall-through to vendor travel, so a full bot just stands
    // on a corpse instead of going to sell. Bail here so the bot heads to a vendor.
    // `bot_bag_space_pct` is the whole inventory, as upstream's "bag space" value;
    // `bot_empty_bag_slot_count` counts the slots bags are WORN in, so every bot with four bags on
    // read as full here and no bot looted a single corpse of a run (live R13 run14: 92 lootable, 0
    // looted, each with 30 free slots).
    let used = ctx.interface.bot_bag_space_pct();
    if used >= 100 {
        return ctx.fail_why(format_args!("bags full ({used}% used)"));
    }
    // Loot range, per upstream `AddAllLootAction::AddLoot`: a group leader or an ungrouped bot loots
    // anything within `lootDistance` of itself; a grouped follower only what lies within
    // `groupMemberLootDistance` (`…WithActiveMaster` when a real player leads) of its MASTER, so a
    // looting groupmate never strays from the group — and so the formation follow, which yields
    // while a loot is in progress (`Key::LootActiveMs`), can never be held off by a corpse the bot
    // would have to run away for. The scan radius from the bot covers the farthest corpse the
    // requester-relative range can admit. upstream: AddLootAction.cpp `AddAllLootAction::AddLoot`.
    let (anchor, range) = loot_range(ctx);
    let anchor_pos = ctx.interface.unit_position(anchor);
    let scan = if anchor == ctx.bot_handle {
        range
    } else {
        range + ctx.interface.unit_distance(anchor)
    };
    let lootable = ctx.interface.get_nearby_lootable(scan);
    let corpse = lootable.iter().copied().find(|&corpse| {
        let p = ctx.interface.unit_position(corpse);
        (p.x - anchor_pos.x).hypot(p.y - anchor_pos.y) <= range
    });
    if let Some(corpse) = corpse {
        ctx.blackboard.set(
            crate::engine::blackboard::Key::LootActiveMs,
            crate::engine::blackboard::Value::U64(ctx.server_time_ms),
        );
        let dist = ctx.interface.unit_distance(corpse);
        if dist > 5.0 {
            let p = ctx.interface.unit_position(corpse);
            if ctx.interface.move_to(p.x, p.y, p.z) {
                ctx.why(format_args!("walking to corpse 0x{corpse:X} ({dist:.0}y)"));
                return BtResult::Running;
            }
            ctx.why(format_args!(
                "cannot walk to corpse 0x{corpse:X} ({dist:.0}y)"
            ));
        } else {
            // Looting takes a moment — hold ~1.5s at the corpse before taking,
            // like a real player with a loot window open, instead of vacuuming
            // it instantly.
            const LOOT_DWELL_MS: u64 = 1_500;
            if !interaction_dwell_done(ctx, corpse, LOOT_DWELL_MS) {
                ctx.interface.stop_moving();
                ctx.why(format_args!("at corpse 0x{corpse:X}, loot window open"));
                return BtResult::Running;
            }
            // Loot in ONE shot by queuing open → take-all → finish as ordered intents. The apply pass
            // runs them in sequence — the loot window `open_loot` sets persists for `take_all_loot` in
            // the same pass — so the items actually transfer. The old code read `bot_loot_slots` right
            // after `open_loot` and took them selectively, but in the off-thread decide `open_loot` is
            // DEFERRED to apply, so that read saw an EMPTY window: the bot walked to every corpse,
            // "opened" it, and took nothing (killed but never looted). `take_all_loot` already filters
            // to the slots this bot may take (NORMAL: skips quest items it doesn't need and not-its-turn
            // group loot), which is exactly the random-bot "all" loot strategy.
            // upstream: StoreLootAction::Execute + IsLootAllowed.
            ctx.interface.open_loot(corpse);
            ctx.interface.take_all_loot();
            ctx.interface.bot_finish_looting();
            ctx.blackboard
                .clear(crate::engine::blackboard::Key::LootActiveMs);
            ctx.why(format_args!("looted 0x{corpse:X}"));
            return BtResult::Success;
        }
    } else {
        ctx.why(format_args!("no corpse in {range:.0}y"));
    }
    ctx.blackboard
        .clear(crate::engine::blackboard::Key::LootActiveMs);
    BtResult::Failure
}

/// The unit loot range is measured from, and that range (yards): the bot itself with `lootDistance`
/// when it leads its group or is ungrouped, else its master with `groupMemberLootDistance` —
/// `…WithActiveMaster` when the master is a real player. upstream: AddLootAction.cpp
/// `AddAllLootAction::AddLoot` (`lootDistanceToUse`, measured `GetDistance2d(requester, wo)`).
/// Upstream's `requester` is null for a masterless bot, which makes that distance `0` and the range
/// check a no-op (`docs/porting/UPSTREAM_BUGS.md`, "A masterless bot's loot range is never
/// checked"); here such a bot measures from itself.
pub(crate) fn loot_range<W: World + 'static>(ctx: &TickContext<'_, W>) -> (u64, f32) {
    let (anchor, range) = default_loot_range(ctx);
    // upstream: `customLootDistance` (`range loot`) replaces whichever distance applied.
    let custom = ctx.settings.loot_range;
    (anchor, if custom >= 0.1 { custom } else { range })
}

fn default_loot_range<W: World + 'static>(ctx: &TickContext<'_, W>) -> (u64, f32) {
    let cfg = crate::config::get();
    // In a bot-led run (D27) the leader is the master: a follower loots what lies near the leader,
    // and the leader loots as a group leader does — not around the human, who trails the group
    // (live R13: nobody looted a single corpse of the run; every corpse lay beyond the 10 yards
    // of the human the followers were held to).
    if let Some(leader) = ctx.settings.coordinator.follow_leader {
        return if leader == ctx.bot_handle {
            (ctx.bot_handle, cfg.loot_distance)
        } else {
            (leader, cfg.group_member_loot_distance)
        };
    }
    let grouped = ctx.interface.bot_group_size() > 0;
    match ctx.master_guid {
        Some(master)
            if grouped
                && master != 0
                && master != ctx.bot_handle
                && !ctx.interface.bot_is_leader() =>
        {
            let range = if ctx.interface.factory_has_real_player_master() {
                cfg.group_member_loot_distance_with_active_master
            } else {
                cfg.group_member_loot_distance
            };
            (master, range)
        }
        _ => (ctx.bot_handle, cfg.loot_distance),
    }
}

/// `Bt::LootQuestContainer`. Walk to and loot a nearby gameobject container
/// (chest/box) that holds a still-needed quest item — e.g. the Equipment Boxes
/// for "Scavenging Deathknell" (item drops from GOs, not mobs). Returns Running
/// while walking to the box, Success when it loots one, Failure when there's no
/// such container nearby (so the rest of the quest tree runs).
pub(crate) fn tick_loot_quest_container<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    const CONTAINER_DWELL_MS: u64 = 1_500;
    let Some((guid, x, y, z)) = ctx.interface.nearest_quest_container(40.0) else {
        return BtResult::Failure;
    };
    let pos = &ctx.self_pos();
    let dist_sq = (pos.x - x).powi(2) + (pos.y - y).powi(2);
    if dist_sq > 5.0 * 5.0 {
        return if ctx.interface.move_to(x, y, z) {
            BtResult::Running
        } else {
            BtResult::Failure
        };
    }
    // Opening a chest/looting a container has a cast/channel in-game — hold a
    // beat instead of popping it instantly.
    if !interaction_dwell_done(ctx, guid, CONTAINER_DWELL_MS) {
        ctx.interface.stop_moving();
        return BtResult::Running;
    }
    ok(ctx.interface.loot_gameobject(guid))
}

/// `Bt::LootRoll`. Vote on the next pending loot roll using the bot's
/// auto-determined vote (need/greed/pass).
/// Vote on every pending group loot roll using the full item valuation: classify each rolled item
/// with [`crate::item_usage::query_item_usage`] and map it to a need/greed/pass vote
/// ([`crate::item_usage::calculate_roll_vote`]). upstream: `RollAction` / `AutoLootRollAction`.
fn vote_on_pending_rolls<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let rolls = ctx.interface.bot_pending_roll_items();
    if rolls.is_empty() {
        return BtResult::Failure;
    }
    let has_master = ctx.interface.factory_has_real_player_master();
    let mut voted = false;
    for roll in &rolls {
        let usage = crate::item_usage::query_item_usage(ctx, roll.item_id);
        // `roll_bad_items_with_player` config defaults off; the item is votable so it is lootable.
        let vote = crate::item_usage::calculate_roll_vote(usage, has_master, false, true);
        if ctx
            .interface
            .vote_loot_roll(roll.corpse_guid, roll.slot, vote)
        {
            voted = true;
        }
    }
    if voted {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

pub(crate) fn tick_loot_roll<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    vote_on_pending_rolls(ctx)
}

/// `Bt::AutoLootRoll`. Same as `LootRoll` but intended for the delayed-roll
/// strategy (rolls after a short delay).
pub(crate) fn tick_auto_loot_roll<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    vote_on_pending_rolls(ctx)
}
