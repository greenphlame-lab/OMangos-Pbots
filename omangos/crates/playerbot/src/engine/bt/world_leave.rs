//! World / leave-far-away behaviour-tree leaf nodes, extracted from [`super`](super) (the `bt.rs`
//! monolith split).
//!
//! Living-world upkeep leaves: rebind home at an inn, leave a far-away instance/zone the bot drifted
//! into (the AFK + seldom variants + their usefulness/stale checks), and form a party with nearby
//! bots. Byte-identical: the items move verbatim from `bt.rs`.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// Rebind the hearthstone at a nearby innkeeper when the current home is far away (another zone,
/// or over 500y off), so a roaming bot recalls near where it now operates rather than its starting
/// inn. The seam re-validates the innkeeper and the distance and Fails when there's nothing to do;
/// this leaf only delegates. upstream: `RpgHomeBindTrigger` → `SetHomeAction`/`RpgHomeBindAction`.
pub(crate) fn tick_rebind_home_at_inn<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    if ctx.interface.rebind_home_at_inn() {
        ctx.monitor(format_args!("RPG: rebind home at inn"));
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// Leave-far-away when the group leader is AFK. upstream: `GroupStrategy` "leader is afk" trigger
/// (`LeaderIsAfkTrigger`: `!HasRealPlayerMaster && group leader isAFK()`) → `LeaveFarAwayAction`,
/// whose `isUseful` still gates execution.
pub(crate) fn tick_leave_far_away_afk<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    // LeaderIsAfkTrigger: only an autonomous bot, and only when the leader is flagged AFK.
    if ctx.interface.factory_has_real_player_master() {
        return BtResult::Failure;
    }
    let Some(facts) = ctx.interface.bot_leave_far_away_facts() else {
        return BtResult::Failure;
    };
    if !facts.leader_is_afk || !leave_far_away_useful(ctx, facts) {
        return BtResult::Failure;
    }
    do_leave_far_away(ctx)
}

/// Periodic leave-far-away (the `seldom` random trigger). The trigger itself is modelled by the
/// wrapping throttle; this leaf only re-checks `LeaveFarAwayAction::isUseful`. upstream:
/// `GroupStrategy` "seldom" trigger → `LeaveFarAwayAction`.
pub(crate) fn tick_leave_far_away_seldom<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    let Some(facts) = ctx.interface.bot_leave_far_away_facts() else {
        return BtResult::Failure;
    };
    if !leave_far_away_useful(ctx, facts) {
        return BtResult::Failure;
    }
    do_leave_far_away(ctx)
}

/// `LeaveFarAwayAction::isUseful`, shared by both triggers. `AiPlayerbot.RandomBotGroupNearby`
/// defaults `true`, so the upstream `if (!randomBotGroupNearby) return true` early-out does NOT apply
/// and the full progress/death/level/grouper gate runs.
///
/// This native model has every bot as an autonomous random bot (`factory_is_random_bot` is always
/// true, `factory_has_real_player_master` always false), so `HasActivePlayerMaster`,
/// `HasRealPlayerMaster`, and `IsRandomBot` collapse to the single `factory_has_real_player_master`
/// seam — we still code to the seam (not the constant) so the mock can drive both paths.
///
pub(crate) fn leave_far_away_useful<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    facts: playerbot_world::BotLeaveFarAwayFacts,
) -> bool {
    use crate::bot::population::{GrouperType, grouper_type};
    use crate::budget::NeedMoneyFor;
    use crate::engine::blackboard::Key;
    use crate::item_usage::query_free_money_for;

    /// `LastChangeDelay()` threshold for the no-progress branch (`15 * MINUTE`, in ms).
    const PROGRESS_STALE_MS: u64 = 15 * 60 * 1000;
    /// `ShouldGetMoneyValue`: only bots above this level are expected to bankroll themselves.
    const SHOULD_GET_MONEY_MIN_LEVEL: u32 = 6;

    // IRON RULE: a bot in a HUMAN's party must never leave it autonomously — only an explicit
    // `leave` command or a kick removes it. `factory_has_real_player_master` (checked below) only sees
    // a master who is resolvable *this instant*, so a momentary blip — the human tabbing out, a brief
    // disconnect, a stale cross-map mirror, the human on an instance the mirror hasn't caught up with,
    // or the whole window after a restart before the human signs back in — used to flip it false and
    // let LeaveFarAway drop the bot from the party PERMANENTLY over a transient absence ("I tabbed out
    // and came back and all the bots had left"). Gate instead on GROUP DATA: if any member of the
    // group is a real player, the party is untouchable. Only a genuine bot-only party (no real player
    // member) stays LeaveFarAway-eligible, so ambient bot parties still dissolve as before. upstream:
    // this whole action is `GroupStrategy`'s RANDOM-bot logic — it must be impossible to fire for a
    // human-grouped bot.
    if ctx.interface.factory_group_has_real_player() {
        return false;
    }
    if ctx.interface.is_in_battleground() {
        return false;
    }
    // upstream `if (InBattlegroundQueue()) return false`: a bot waiting for a pop stays grouped.
    if ctx.interface.bot_in_battleground_queue() {
        return false;
    }
    let has_real_master = ctx.interface.factory_has_real_player_master();
    // upstream `if (HasActivePlayerMaster()) return false` (collapses to the factory seam here).
    if has_real_master {
        return false;
    }
    if !facts.all_members_safe {
        return false;
    }

    let bot = ctx.bot_handle;
    let level_u8 = ctx.interface.unit_level(bot);
    let level = u32::from(level_u8);

    // A solo-preference grouper that got pulled into a group leaves immediately.
    if matches!(
        grouper_type(
            ctx.interface.factory_bot_guid_low(),
            level,
            has_real_master,
            false
        ),
        GrouperType::Solo
    ) {
        return true;
    }

    let death_count = ctx.blackboard.get_u32(Key::DeathCount).unwrap_or(0);
    // upstream `if (HasRealPlayerMaster && !IsRandomBot) return false` — `has_real_master` is already
    // false here, so it never fires.
    if death_count > 9 {
        return true;
    }
    // upstream `if (dCount > 4 && !HasRealPlayerMaster) return true` — `!has_real_master` holds.
    if death_count > 4 {
        return true;
    }

    // Same guild + much higher level than the leader + still needs money → stay and earn.
    if facts.leader_guild_id != 0
        && ctx.interface.bot_guild_id() == facts.leader_guild_id
        && level > u32::from(facts.leader_level) + 5
        && level > SHOULD_GET_MONEY_MIN_LEVEL
        && query_free_money_for(ctx, NeedMoneyFor::Ammo) == 0
    {
        return false;
    }

    // Far off the leader's level → leave.
    if (i32::from(facts.leader_level) - i32::from(level_u8)).abs() > 4 {
        return true;
    }

    // No XP and no honor progress for 15 minutes → leave.
    progress_stale(ctx, Key::LastXpChangeMs, PROGRESS_STALE_MS)
        && progress_stale(ctx, Key::LastHonorChangeMs, PROGRESS_STALE_MS)
}

/// Whether the value last stamped at blackboard `key` is older than `limit_ms` (the upstream
/// `LastChangeDelay() > limit`). `None` (never observed) is treated as not stale.
fn progress_stale<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    key: crate::engine::blackboard::Key,
    limit_ms: u64,
) -> bool {
    ctx.blackboard
        .get_u64(key)
        .is_some_and(|stamped| ctx.server_time_ms.saturating_sub(stamped) > limit_ms)
}

/// Execute the actual group leave. upstream: `LeaveGroupAction::Leave`.
fn do_leave_far_away<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.interface.leave_group() {
        ctx.monitor(format_args!("GROUP: leave far away"));
        BtResult::Success
    } else {
        BtResult::Failure
    }
}
