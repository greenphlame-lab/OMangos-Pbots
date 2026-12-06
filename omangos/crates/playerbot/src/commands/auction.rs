//! `ah <price> <item>` / `ah vendor` and `ah bid <price> <item name>` / `ah bid vendor` — the bot's
//! auction-house commands at a nearby auctioneer.
//!
//! - `ah <price> <item>` lists the item (a link or a name; one stack) for a buyout of `<price>`
//!   (`5g`, `50s`, `5g50s20c`), the starting bid 95% of it, for 8 hours.
//! - `ah vendor` lists everything the bot's item usage says belongs on the auction house, priced
//!   the way the bots price their own listings.
//! - `ah bid <price> <name>` buys the best-value listing whose item name contains `<name>`, at or
//!   under `<price>` (no price: anything the bot can afford).
//! - `ah bid vendor` buys what the bot needs from the house, the way the bots shop on their own.
//!
//! The bots here always buy out; they never leave a bid standing.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/AhAction.cpp
//! `AhAction::Execute` / `ExecuteCommand` / `PostItem`, `AhBidAction::ExecuteCommand` / `BidItem`.

use super::{PendingCommand, outfit, parse_money, reply};
use crate::behaviours::maintenance::ah_command::{item_text, money_text};
use crate::bot::settings::AhOrder;
use crate::bot::state::BotState;
use crate::itempool::host as itempool;
use playerbot_world::World;

/// How far the bot looks for an auctioneer (as its own auction passes do).
const AUCTIONEER_RANGE: f32 = 30.0;

/// The auctioneer near the bot, if any. upstream: the `"nearest npcs"` scan in
/// `AhAction::Execute` ("Cannot find auctioneer nearby").
fn has_auctioneer<W: World + 'static>(bot: &BotState<W>) -> bool {
    !bot.interface
        .get_nearby_npcs(AUCTIONEER_RANGE, crate::npc_flags::AUCTIONEER)
        .is_empty()
}

/// Split `<price> <rest>`: the price when the first word is money, else 0 and the whole text.
fn price_and_rest(text: &str) -> (u32, &str) {
    let text = text.trim();
    let (first, rest) = text.split_once(' ').unwrap_or((text, ""));
    match parse_money(first) {
        0 => (0, text),
        price => (price, rest.trim()),
    }
}

/// Queue the commanded `vendor` pass for the requester.
fn order_vendor_pass<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand, buy: bool) {
    bot.settings.ah_order = Some(AhOrder {
        buy,
        requester: pc.sender.unwrap_or(0),
        issued_ms: bot.server_time_ms,
    });
}

/// Handle `ah …`.
pub(crate) fn post<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand, text: &str) {
    if !has_auctioneer(bot) {
        reply(bot, pc, "Cannot find auctioneer nearby");
        return;
    }
    if text.trim() == "vendor" {
        order_vendor_pass(bot, pc, false);
        return;
    }
    let (price, rest) = price_and_rest(text);
    if price == 0 || rest.is_empty() {
        reply(bot, pc, "Usage: ah <price> <item> | ah vendor");
        return;
    }
    let item_id = outfit::parse_item_ids(rest)
        .first()
        .copied()
        .unwrap_or_else(|| bot.interface.resolve_item_by_name(rest));
    let Some(count) = bot
        .interface
        .bot_get_inventory()
        .iter()
        .find(|item| item_id != 0 && item.item_id == item_id)
        .map(|item| item.count.max(1))
    else {
        reply(bot, pc, "I don't have that item in my bags");
        return;
    };
    // upstream: `PostItem` posts the bid at 95% of the price and refuses a price that leaves none.
    let bid = u32::try_from(u64::from(price) * 95 / 100).unwrap_or(u32::MAX);
    let link = item_text(item_id, count);
    if bid == 0 || !bot.interface.auction_post(item_id, bid, price) {
        reply(bot, pc, &format!("I could not post {link} to the AH"));
        return;
    }
    reply(
        bot,
        pc,
        &format!("Posting {link} for {} to the AH", money_text(price)),
    );
}

/// Handle `ah bid …`.
pub(crate) fn bid<W: World + 'static>(bot: &mut BotState<W>, pc: &PendingCommand, text: &str) {
    if !has_auctioneer(bot) {
        reply(bot, pc, "Cannot find auctioneer nearby");
        return;
    }
    if text.trim() == "vendor" {
        order_vendor_pass(bot, pc, true);
        return;
    }
    let (price, wanted) = price_and_rest(text);
    let wanted = wanted.to_ascii_lowercase();
    if wanted.is_empty() {
        reply(bot, pc, "Usage: ah bid [price] <item name> | ah bid vendor");
        return;
    }
    let money = bot.interface.bot_get_money();
    let cap = if price == 0 { money } else { price.min(money) };
    let house = bot.interface.unit_team(bot.handle);
    // The listing giving the most items per copper. upstream: `power = itemCount * 1000 / cost`.
    let best = bot
        .interface
        .ah_house_listings(house, cap)
        .into_iter()
        .filter(|listing| listing.buyout > 0)
        .filter(|listing| {
            itempool::prototype(listing.item_id)
                .is_some_and(|proto| proto.name.to_ascii_lowercase().contains(&wanted))
        })
        .max_by_key(|listing| u64::from(listing.count.max(1)) * 1000 / u64::from(listing.buyout));
    let Some(listing) = best else {
        reply(bot, pc, "I found nothing like that on the AH I can afford");
        return;
    };
    let link = item_text(listing.item_id, listing.count);
    if !bot
        .interface
        .auction_buy(listing.auction_id, listing.buyout)
    {
        reply(bot, pc, &format!("I could not buy {link} on the AH"));
        return;
    }
    reply(
        bot,
        pc,
        &format!(
            "Buying out {link} for {} on the AH",
            money_text(listing.buyout)
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leading_price_is_split_from_the_item() {
        assert_eq!(price_and_rest("5g linen cloth"), (50_000, "linen cloth"));
        assert_eq!(price_and_rest("linen cloth"), (0, "linen cloth"));
        assert_eq!(price_and_rest("50s"), (5_000, ""));
    }
}
