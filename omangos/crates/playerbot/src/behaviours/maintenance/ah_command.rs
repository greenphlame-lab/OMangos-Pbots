//! The commanded auction-house pass: `ah vendor` (list what the bot's item usage says belongs on
//! the auction house) and `ah bid vendor` (buy what it needs from it), run once for the requester at
//! the auctioneer the command found, with every listing and purchase reported to them. The same
//! planning as the bots' own `post_auctions` / `buy_auctions` passes, without their throttles.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/AhAction.cpp
//! `AhAction::ExecuteCommand` and `AhBidAction::ExecuteCommand` (the `"vendor"` arms).

use super::{buy_auctions, post_auctions};
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::blackboard::{Key, Value};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::itempool::host as itempool;
use playerbot_world::World;

/// The `ah_command` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "ah_command",
        // Just above `fetch` (740): a commanded errand, below the follow leash (750).
        placements: &[(Tree::World, 745)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "AhCommand",
                handler: tick_ah_order,
                display_text: None,
            }))
        },
    }
}

/// Run the standing `ah vendor` / `ah bid vendor` order until its pass ends, then mark it done (by
/// its issue time, so a new order runs again).
fn tick_ah_order<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(order) = ctx.settings.ah_order.as_ref() else {
        return BtResult::Failure;
    };
    let (buy, requester, issued) = (order.buy, order.requester, order.issued_ms);
    if ctx.blackboard.get_u64(Key::AhOrderDoneMs) == Some(issued) {
        return BtResult::Failure;
    }
    let to = (requester != 0).then_some(requester);
    let result = if buy {
        buy_auctions::buy_auctions_for(ctx, to)
    } else {
        post_auctions::post_auctions_for(ctx, to)
    };
    if result == BtResult::Running {
        return result;
    }
    ctx.blackboard.set(Key::AhOrderDoneMs, Value::U64(issued));
    if result == BtResult::Failure
        && let Some(requester) = to
    {
        let msg = if buy {
            "I found nothing on the AH worth buying"
        } else {
            "I have nothing to post to the AH"
        };
        ctx.interface.whisper(requester, msg);
    }
    result
}

/// Tell the requester (if any) about a listing. upstream: `AhAction::PostItem`'s message.
pub(crate) fn tell_posting<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    requester: Option<u64>,
    item_id: u32,
    count: u32,
    price: u32,
) {
    if let Some(requester) = requester {
        let msg = format!(
            "Posting {} for {} to the AH",
            item_text(item_id, count),
            money_text(price)
        );
        ctx.interface.whisper(requester, &msg);
    }
}

/// Tell the requester (if any) about a buyout. upstream: `AhBidAction::BidItem`'s message.
pub(crate) fn tell_buyout<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    requester: Option<u64>,
    item_id: u32,
    count: u32,
    price: u32,
) {
    if let Some(requester) = requester {
        let msg = format!(
            "Buying out {} for {} on the AH",
            item_text(item_id, count),
            money_text(price)
        );
        ctx.interface.whisper(requester, &msg);
    }
}

/// An item as chat shows it: its link, and ` x<count>` for a stack. upstream:
/// `ChatHelper::formatItem`.
pub(crate) fn item_text(item_id: u32, count: u32) -> String {
    let (quality, name) = itempool::prototype(item_id).map_or_else(
        || (1, format!("item {item_id}")),
        |proto| (u8::try_from(proto.quality).unwrap_or(1), proto.name),
    );
    let color = crate::commands::quality_color(quality);
    let link = format!("|c{color}|Hitem:{item_id}:0:0:0|h[{name}]|h|r");
    if count > 1 {
        format!("{link}x{count}")
    } else {
        link
    }
}

/// Copper as gold, silver and copper (`1g 20s 5c`), the empty parts left out. upstream:
/// `ChatHelper::formatMoney`.
pub(crate) fn money_text(copper: u32) -> String {
    let (gold, silver, rest) = (copper / 10_000, copper / 100 % 100, copper % 100);
    let mut parts = Vec::new();
    if gold > 0 {
        parts.push(format!("{gold}g"));
    }
    if silver > 0 {
        parts.push(format!("{silver}s"));
    }
    if rest > 0 || parts.is_empty() {
        parts.push(format!("{rest}c"));
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_reads_as_gold_silver_and_copper() {
        assert_eq!(money_text(12_005), "1g 20s 5c");
        assert_eq!(money_text(300), "3s");
        assert_eq!(money_text(0), "0c");
    }
}
