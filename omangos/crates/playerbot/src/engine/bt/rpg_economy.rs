//! RPG economy / trade behaviour-tree leaf nodes, extracted from [`super`](super)
//! (the `bt.rs` monolith split).
//!
//! Living-world "town RPG" leaves: random emotes/say/gossip, vendor/bank/mail actions, and the
//! answer to a real player's gold trade.

use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

use super::ok;

/// The social text emotes an idle bot plays: `/wave` 101, `/bow` 17, `/cheer` 21, `/dance` 34,
/// `/laugh` 60, `/flex` 41, `/clap` 24, `/hello` 55, `/salute` 78. The list used to be
/// mislabelled ids (4 is `/apologize`, not `/dance`), and the pick was `server_time_ms % len`: bot
/// ticks land on 200 ms steps, so every bot played the same emote every time (live: a whole group
/// apologizing over and over at the Deadmines entrance). upstream: SharedDefines.h `TEXTEMOTE_*`.
pub(crate) const IDLE_SOCIAL_EMOTES: &[u32] = &[101, 17, 21, 34, 60, 41, 24, 55, 78];

pub(crate) fn tick_random_emote<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    // Do not spam social emotes on a player's own `.bot self` character or when no real human
    // player is around to see them.
    if super::emotes_squelched(ctx) || !ctx.interface.bot_human_player_nearby(60.0) {
        return BtResult::Failure;
    }
    // One draw per bot and tick, so two bots and two ticks pick independently.
    let mut rng = crate::town_life::Draws::new(ctx.server_time_ms, ctx.bot_handle, 0xE307);
    let idx = crate::num::usize_from_u64(rng.next()) % IDLE_SOCIAL_EMOTES.len();
    if ctx
        .interface
        .do_text_emote(IDLE_SOCIAL_EMOTES.get(idx).copied().unwrap_or_default())
    {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

pub(crate) fn tick_mail_item<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.interface.mail_item_to_master() {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

pub(crate) fn tick_bank_deposit<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.interface.bank_deposit() {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

pub(crate) fn tick_bank_withdraw<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.interface.bank_withdraw() {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

/// `Bt::AcceptTradeRequest`. The bot's reaction to a real player opening a trade and pressing Accept.
/// Mirrors the money branch of `TradeStatusAction::Execute`: a gold gift (the trader offers at least
/// as much gold as the bot itself put up) is accepted, completing the trade, and the surplus
/// `delta = playerMoney − botMoney` is folded into the persistent trade-familiarity discount with
/// that player (`RandomPlayerbotMgr::AddTradeDiscount`). That discount is what gates `HireAction`.
///
/// Scope: the reaction handles gold-only trades — the hire path the player drives. Item-bearing
/// trades are not answered (the master/security paths are N/A in the autonomous model), so a money-only `delta < 0` is the only reject (upstream's
/// `delta < 0 ⇒ moneyDelta ≥ 0` gate can never pass when `moneyDelta == delta`). Returns Failure
/// (transparent) when there is no pending offer, the trade carries items, or the gift is short.
pub(crate) fn tick_accept_trade_request<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    let Some(offer) = ctx.interface.bot_pending_trade_offer() else {
        return BtResult::Failure;
    };
    // The bot's own master trades on trust: whatever the master put up or asked for, items
    // included, the bot accepts once the master has. Only a surplus in the master's favour feeds
    // the hire discount. upstream: `TradeStatusAction::CheckTrade` (`if (!sRandomPlayerbotMgr.
    // IsRandomBot(bot) || ai->GetMaster() == trader) return true` ahead of any valuation).
    if ctx.master_guid == Some(offer.trader) {
        let surplus = (i64::from(offer.trader_money) - i64::from(offer.bot_money)).max(0);
        let surplus = i32::try_from(surplus).unwrap_or(i32::MAX);
        return ok(ctx
            .interface
            .bot_accept_trade_add_discount(offer.trader, surplus));
    }
    if offer.has_items {
        return BtResult::Failure;
    }
    let delta = i64::from(offer.trader_money) - i64::from(offer.bot_money);
    if delta < 0 {
        return BtResult::Failure;
    }
    let delta = i32::try_from(delta).unwrap_or(i32::MAX);
    ok(ctx
        .interface
        .bot_accept_trade_add_discount(offer.trader, delta))
}

#[cfg(test)]
mod tests {
    use super::{IDLE_SOCIAL_EMOTES, tick_random_emote};
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::MockEvent;

    /// `/apologize`. upstream: SharedDefines.h `TEXTEMOTE_APOLOGIZE`.
    const TEXTEMOTE_APOLOGIZE: u32 = 4;

    /// Idle bots' emotes are social ones and differ from bot to bot at the same moment: the pick
    /// used to be `server_time_ms % len`, so every bot ticking at that instant played the same emote
    /// (live: the whole group `/apologize`, in lockstep, over and over).
    #[test]
    fn idle_emotes_differ_between_bots_at_the_same_moment_and_never_apologize() {
        let mut seen = std::collections::BTreeSet::new();
        for bot in 1..=12_u64 {
            let mut owned = TestCtxOwned::new();
            owned.interface.with_state(|s| s.self_handle = bot);
            owned.snap.human_player_nearby = true;
            owned.time_ms = 10_000_000;
            let _ = tick_random_emote(&mut owned.ctx());
            for event in owned.interface.events() {
                if let MockEvent::TextEmote(id) = event {
                    seen.insert(id);
                }
            }
        }
        assert!(!seen.contains(&TEXTEMOTE_APOLOGIZE), "{seen:?}");
        assert!(seen.iter().all(|id| IDLE_SOCIAL_EMOTES.contains(id)));
        assert!(
            seen.len() >= 4,
            "12 bots at one instant pick several emotes: {seen:?}"
        );
    }

    /// A bot in a party with a real player keeps its idle emotes to itself, however many humans are
    /// around to see them; the same bot out of the party emotes again.
    #[test]
    fn a_bot_grouped_with_a_player_plays_no_idle_emote() {
        for (grouped, expect_emote) in [(true, false), (false, true)] {
            let mut owned = TestCtxOwned::new();
            owned.interface.with_state(|s| {
                s.self_handle = 7;
                s.group_has_real_player = grouped;
            });
            owned.snap.human_player_nearby = true;
            owned.time_ms = 10_000_000;
            let _ = tick_random_emote(&mut owned.ctx());
            let emoted = owned
                .interface
                .events()
                .iter()
                .any(|event| matches!(event, MockEvent::TextEmote(_)));
            assert_eq!(emoted, expect_emote, "grouped with a player: {grouped}");
        }
    }
}
