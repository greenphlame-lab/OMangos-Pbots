//! Auction-house settlement helpers, relocated verbatim from [`super`](super).
//!
//! The world-loop side of the auction house: expiry settlement, proceeds/return mail delivery, and
//! the owner/bidder live-popup notification builders, plus the bot buy-scan candidate row. The
//! map-coupled auction *operations* (the packet handlers, the in-memory house actor) stay on
//! `MapState`. Byte-identical moves — bodies, doc comments, and `upstream:` tags are carried
//! unchanged; cross-accessed fields widened to `pub(crate)`.

use std::collections::HashMap;

use db::PgPool;
use shared::{HighGuid, ObjectGuid};
use wire::server::auction::CommandOutcome;

use super::math::apply_rate;
use super::{
    AUCTION_CANCELED, AUCTION_CANCELLED_TO_BIDDER, AUCTION_OUTBIDDED, Arc, Entity, MapState,
    trade_ops,
};

/// `AuctionError` codes the reference's `default:` arm writes with no tail. Named here rather than
/// in `wire` because choosing between them is a world-layer decision.
/// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.h:34-45 `enum AuctionError`.
const AUCTION_ERR_DATABASE: u32 = 2;
/// `AUCTION_ERR_NOT_ENOUGH_MONEY`. upstream: AuctionHouseMgr.h:39.
const AUCTION_ERR_NOT_ENOUGH_MONEY: u32 = 3;
/// `AUCTION_ERR_ITEM_NOT_FOUND`. upstream: AuctionHouseMgr.h:40.
const AUCTION_ERR_ITEM_NOT_FOUND: u32 = 4;
/// `AUCTION_ERR_BID_INCREMENT`. upstream: AuctionHouseMgr.h:42.
const AUCTION_ERR_BID_INCREMENT: u32 = 7;
/// `AUCTION_ERR_BID_OWN`. upstream: AuctionHouseMgr.h:43.
const AUCTION_ERR_BID_OWN: u32 = 10;

/// One of the `AuctionError` codes above, as the tail-less outcome the reference's `default:` arm
/// writes for every code it does not name.
const fn plain(error: u32) -> CommandOutcome {
    CommandOutcome::Plain { error }
}
use super::{
    AUCTION_EXPIRED, AUCTION_SUCCESSFUL, AUCTION_WON, OnlinePlayer, Outgoing, notify_online_raw,
    now_unix,
};
use crate::auction;
use crate::entities;
use crate::mail;

/// The cut a listing in pool `house_code` pays on `bid`: the house's `AuctionHouse.dbc`
/// `cutPercent`, scaled by `Rate.Auction.Cut`. A pool the DBC has no row for (a data directory
/// without `AuctionHouse.dbc` rows) is charged nothing, and says so.
/// upstream: `AuctionEntry::GetAuctionCut`.
pub(crate) fn house_cut(
    dbc: &dbc::Dbc,
    config: &crate::config::ServerConfig,
    house_code: u8,
    bid: u32,
) -> u32 {
    let house = auction::HouseType::from_code(house_code);
    let Some(rates) =
        auction::HouseRates::of(dbc, house, config.allow_two_side.interaction_auction)
    else {
        tracing::error!(
            ?house,
            "no AuctionHouse.dbc row for the auction's house; no cut taken"
        );
        return 0;
    };
    auction::cut(rates, bid, config.rate.auction.cut)
}

/// Resolves every auction whose time is up: a bid one is sold (the seller is mailed the proceeds
/// and the high bidder the item); an unbid one returns its item to the seller by mail. Run from the
/// world registry loop, where the online directory lets the mail icon light up live.
/// upstream: `AuctionHouseObject::Update` (`AuctionBidWinning` / `SendAuctionExpiredMail`).
pub(crate) async fn settle_expired_auctions(
    pool: &PgPool,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    config: &crate::config::ServerConfig,
    dbc: &dbc::Dbc,
    expired: Vec<auction::AuctionRow>,
) {
    // The auction-house actor has already removed these listings (in memory and via a write-behind
    // DB delete); the world loop only delivers the resulting winner/expiry mail.
    for listing in expired {
        if listing.current_bid != 0 {
            let cut = house_cut(dbc, config, listing.house, listing.current_bid);
            let proceeds = listing
                .current_bid
                .saturating_add(listing.deposit)
                .saturating_sub(cut);
            // upstream: `SendAuctionSuccessfulMail` / `SendAuctionWonMail`'s bodies.
            deliver_auction_mail(
                pool,
                online,
                config,
                &listing,
                listing.owner,
                AUCTION_SUCCESSFUL,
                auction::successful_mail_body(
                    listing.bidder,
                    listing.current_bid,
                    listing.buyout,
                    listing.deposit,
                    cut,
                ),
                proceeds,
                false,
            )
            .await;
            deliver_auction_mail(
                pool,
                online,
                config,
                &listing,
                listing.bidder,
                AUCTION_WON,
                auction::won_mail_body(listing.owner, listing.current_bid, listing.buyout),
                0,
                true,
            )
            .await;
            // The instant "your auction sold" / "you won" popups, if either party is online.
            // upstream: `SendAuctionSuccessfulMail` / `SendAuctionWonMail` fire the owner/bidder
            // notifications before the mail.
            notify_online_raw(
                online,
                listing.owner,
                auction_owner_notification(&listing, listing.current_bid, 0),
            );
            notify_online_raw(
                online,
                listing.bidder,
                auction::bidder_notification(
                    &listing,
                    listing.bidder,
                    listing.current_bid,
                    true,
                    config.allow_two_side.interaction_auction,
                ),
            );
            // upstream Eluna: SERVER_EVENT_ON_AUCTION_SUCCESSFUL — a winning bid resolved at expiry.
            #[cfg(feature = "plugins")]
            if let Some(sink) = crate::plugins::world_events() {
                sink.auction_successful(
                    listing.id,
                    u64::from(listing.owner),
                    u64::from(listing.bidder),
                    listing.item_entry,
                    listing.current_bid,
                );
            }
        } else {
            deliver_auction_mail(
                pool,
                online,
                config,
                &listing,
                listing.owner,
                AUCTION_EXPIRED,
                String::new(),
                0,
                true,
            )
            .await;
            // upstream Eluna: SERVER_EVENT_ON_AUCTION_EXPIRE — no bids; the item returns to owner.
            #[cfg(feature = "plugins")]
            if let Some(sink) = crate::plugins::world_events() {
                sink.auction_expired(listing.id, u64::from(listing.owner), listing.item_entry);
            }
        }
    }
}

/// The base charge count `item_entry`'s template carries — the fallback a listing shows when its
/// instance has never spent a charge. `0` for an entry the item store does not know, which is the
/// `: 0` arm of upstream's "no item" ternary.
///
/// This is world data, not auction data: the `auction`/`item_instance` join cannot reach it, so the
/// three list handlers resolve it here from the same item store the mail inbox builds its
/// `mail::AttachmentTemplate` out of.
///
/// upstream: classic/src/game/Entities/Item.cpp `Item::LoadFromDB` seeds
/// `ITEM_FIELD_SPELL_CHARGES` from `proto->Spells[i].SpellCharges`; `AuctionEntry::BuildAuctionInfo`
/// then reads it back with `pItem->GetSpellCharges()`.
fn template_spell_charges(world: &MapState, item_entry: u32) -> i32 {
    world
        .sim
        .loot_state
        .store
        .item_info(item_entry)
        .map_or(0, |info| info.spell_charges_base)
}

/// Mails an expired/sold auction's proceeds (and optionally its item) to a player, lighting their
/// mail icon if they are online. The world-loop counterpart of `MapState::send_auction_mail`.
#[expect(
    clippy::too_many_arguments,
    reason = "the world-loop mail: its stores, the config for the sender house, and the letter's \
              own fields — none derivable from the others"
)]
pub(crate) async fn deliver_auction_mail(
    pool: &PgPool,
    online: &HashMap<ObjectGuid, OnlinePlayer>,
    config: &crate::config::ServerConfig,
    listing: &auction::AuctionRow,
    receiver: u32,
    answer: u32,
    body: String,
    money: u32,
    with_item: bool,
) {
    if with_item
        && let Err(err) = entities::detach_item_to_mail(pool, listing.item_guid, receiver).await
    {
        return tracing::error!(?err, "could not reassign resolved auction item");
    }
    let now = now_unix();
    let outgoing = mail::OutgoingMail {
        message_type: mail::message_type::AUCTION,
        stationery: mail::STATIONERY_AUCTION,
        sender: auction::HouseRates::listing_house_id(
            listing,
            config.allow_two_side.interaction_auction,
        ),
        receiver,
        subject: auction_subject(listing, answer),
        body,
        money,
        cod: 0,
        item_guid: with_item.then_some(listing.item_guid),
        item_entry: with_item.then_some(listing.item_entry),
        has_items: with_item,
        checked: mail::check_mask::COPIED,
        deliver_time: now,
        expire_time: now + mail::EXPIRE_NORMAL_SECS,
        mail_template_id: 0,
    };
    match mail::insert(pool, db::mail_ids::allocate(), &outgoing).await {
        Ok(()) => {
            let guid = ObjectGuid::from_high_counter(HighGuid::Player, receiver);
            if let Some(entry) = online.get(&guid) {
                let (opcode, body) = wire::server::mail::received_mail();
                let _ = entry.session.send(Outgoing::Packet { opcode, body });
            }
        }
        Err(err) => tracing::error!(?err, "could not deliver auction mail"),
    }
}

/// Builds an auction mail's subject, `"{item_entry}:{random_property}:{answer}"` — the client parses
/// it to show the right auction-house message. upstream: the `msgAuction*Subject` streams.
pub(crate) fn auction_subject(listing: &auction::AuctionRow, answer: u32) -> String {
    format!(
        "{}:{}:{}",
        listing.item_entry, listing.item_random_prop, answer
    )
}

/// The seller's live popup: "your auction sold" (when `bidder` is `0`) or the bid update that lands
/// when a bid is placed (when `bidder` is the new high bidder's low guid). `bid` is the auction's
/// current bid. upstream: `WorldSession::SendAuctionOwnerNotification`.
pub(crate) fn auction_owner_notification(
    listing: &auction::AuctionRow,
    bid: u32,
    bidder: u32,
) -> (wire::ServerOpcode, Vec<u8>) {
    wire::server::auction::owner_notification(
        listing.id,
        bid,
        auction::out_bid(bid),
        ObjectGuid::from_high_counter(HighGuid::Player, bidder).raw(),
        listing.item_entry,
        listing.item_random_prop,
    )
}

/// The bidder's live popup: "you won" (`won`) or "you were outbid" (otherwise). `bid` is the auction
/// bid the notification reports its outbid increment against (the new high bid on a win, the bid the
/// outbid player was beaten at otherwise). upstream: `WorldSession::SendAuctionBidderNotification`.
pub(crate) fn auction_bidder_notification(
    world: &MapState,
    listing: &auction::AuctionRow,
    bidder: u32,
    bid: u32,
    won: bool,
) -> (wire::ServerOpcode, Vec<u8>) {
    auction::bidder_notification(
        listing,
        bidder,
        bid,
        won,
        world.sim.config.allow_two_side.interaction_auction,
    )
}

/// `MSG_AUCTION_HELLO`: opens the auction window at a valid auctioneer. upstream:
/// `HandleAuctionHelloOpcode` / `SendAuctionHello`.
pub(crate) fn auction_hello(world: &MapState, player: ObjectGuid, auctioneer: ObjectGuid) {
    let Some(house_id) = world.auctioneer_house_id(player, auctioneer) else {
        return;
    };
    let (opcode, body) = wire::server::auction::auction_hello(auctioneer.raw(), house_id);
    world.send_raw(player, opcode, body);
}

/// `MSG_AUCTION_HELLO` addressed at the caller themselves, with no auctioneer NPC — the window the
/// four `.auction` mode leaves open.
///
/// Upstream reaches this by passing the PLAYER to `SendAuctionHello`, which makes
/// `AuctionHouseMgr::GetAuctionHouseEntry` take its player branch instead of the creature one
/// (`AuctionHouseMgr.cpp:501-514`): access mode `> 0` is house 7 outright, otherwise the caller's
/// team picks between its own house and the enemy's — Alliance 1/6 and Horde 6/1, swapped when the
/// mode is non-zero. That swap is why mode `-1` shows an Alliance GM the Horde house.
///
/// The `auctioneer` guid on the wire is the player's own, which is what upstream sends too; the
/// client accepts it because it never validates the sender against a nearby NPC.
///
/// Deliberately does NOT go through [`super::MapState::valid_auctioneer`]: that helper exists to
/// police the real `MSG_AUCTION_HELLO` opcode (an auctioneer NPC, the `AUCTIONEER` flag, 5 yd), and
/// none of those are true here by construction. This is the GM bypass, and upstream's own hello
/// handler carries the matching carve-out — `if (GetPlayer()->GetAuctionAccessMode() == 0 &&
/// !ChatHandler(GetPlayer()).FindCommand("auction"))` (`AuctionHouseHandler.cpp:203`).
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp
/// `AuctionHouseMgr::GetAuctionHouseEntry` (:501-514) via `WorldSession::SendAuctionHello`
pub(crate) fn auction_hello_self(world: &MapState, player: ObjectGuid) {
    let (opcode, body) =
        wire::server::auction::auction_hello(player.raw(), world.gm_auction_house_id(player));
    world.send_raw(player, opcode, body);
}

/// Sends an `SMSG_AUCTION_COMMAND_RESULT` for a create (`Started`) outcome.
pub(crate) fn auction_started(
    world: &MapState,
    player: ObjectGuid,
    auction_id: u32,
    outcome: CommandOutcome,
) {
    let (opcode, body) = wire::server::auction::command_result(
        auction_id,
        wire::server::auction::AuctionAction::Started,
        outcome,
    );
    world.send_raw(player, opcode, body);
}

/// Sends an `SMSG_AUCTION_COMMAND_RESULT` for a cancel (`Removed`) outcome.
pub(crate) fn auction_removed_result(
    world: &MapState,
    player: ObjectGuid,
    auction_id: u32,
    outcome: CommandOutcome,
) {
    let (opcode, body) = wire::server::auction::command_result(
        auction_id,
        wire::server::auction::AuctionAction::Removed,
        outcome,
    );
    world.send_raw(player, opcode, body);
}

/// Sends an `SMSG_AUCTION_COMMAND_RESULT` for a bid (`BidPlaced`) outcome.
pub(crate) fn auction_bid_result(
    world: &MapState,
    player: ObjectGuid,
    auction_id: u32,
    outcome: CommandOutcome,
) {
    let (opcode, body) = wire::server::auction::command_result(
        auction_id,
        wire::server::auction::AuctionAction::BidPlaced,
        outcome,
    );
    world.send_raw(player, opcode, body);
}

/// `CMSG_AUCTION_SELL_ITEM`: lists an inventory item for auction, charging the deposit.
/// upstream: `HandleAuctionSellItem`.
///
/// Synchronous: the id is minted in memory and the in-bag mutations land on the tick, so the
/// listing is live immediately; only the two DB writes (item detach + row insert) are deferred
/// to the persist queue.
pub(crate) fn auction_sell(
    world: &mut MapState,
    player_guid: ObjectGuid,
    auctioneer: ObjectGuid,
    item_guid: ObjectGuid,
    start_bid: u32,
    buyout: u32,
    duration_minutes: u32,
) {
    /// `ITEM_FLAG_CONJURED` — set on mage-conjured food/water. upstream: ItemPrototype.h.
    const ITEM_FLAG_CONJURED: u32 = 0x0000_0002;
    let Some(house) = world.valid_auctioneer(player_guid, auctioneer) else {
        return;
    };
    // The house the listing is created at, kept on it for its letters and notifications.
    // upstream: `HandleAuctionSellItem`'s `GetCheckedAuctionHouseForAuctioneer` →
    // `AuctionHouseObject::AddAuction(auctionHouseEntry, …)` (`AH->auctionHouseEntry`).
    let house_id = world
        .auctioneer_house_id(player_guid, auctioneer)
        .unwrap_or_else(|| house.listing_house());
    // The client offers only three durations (2h / 8h / 24h), sent in minutes. The *raw*
    // duration is validated and the deposit is computed from it; `Rate.Auction.Time` scales
    // only the final expiry below. upstream: HandleAuctionSellItem validates `etime` and feeds
    // the raw seconds to `GetAuctionDeposit`, while `AuctionHouseObject::AddAuction` applies the
    // rate to `auction_time` (the expiry) alone.
    let duration_secs = i64::from(duration_minutes * 60);
    if start_bid == 0
        || item_guid == ObjectGuid::default()
        || !matches!(duration_secs, 7200 | 28800 | 86400)
    {
        return;
    }
    let Some(Entity::Player(seller)) = world.sim.map.get(player_guid) else {
        return;
    };
    let Some(item) = seller
        .items
        .iter()
        .find(|owned| owned.guid == item_guid)
        .copied()
    else {
        return auction_started(world, player_guid, 0, plain(AUCTION_ERR_ITEM_NOT_FOUND));
    };
    let info = world.sim.loot_state.store.item_info(item.entry);
    // A soulbound instance (BoE worn / BoU used), a bind-on-pickup/quest template, or a bag that
    // sits in a bag slot or still holds items cannot be auctioned.
    // upstream: `HandleAuctionSellItem` → `Item::CanBeTraded`.
    if !trade_ops::item_can_be_traded(&world.sim, player_guid, &item) {
        return auction_started(world, player_guid, 0, plain(AUCTION_ERR_ITEM_NOT_FOUND));
    }
    // A conjured item (mage food/water) or one carrying a remaining lifetime cannot be
    // auctioned. upstream: HandleAuctionSellItem rejects
    // `(Flags & ITEM_FLAG_CONJURED) || GetUInt32Value(ITEM_FIELD_DURATION)`.
    if item.flags & ITEM_FLAG_CONJURED != 0 || item.duration != 0 {
        return auction_started(world, player_guid, 0, plain(AUCTION_ERR_ITEM_NOT_FOUND));
    }
    let sell_price = info.map_or(0, |i| i.sell_price);
    // The house's `AuctionHouse.dbc` row prices the deposit; an auctioneer whose house has no row
    // is refused without an answer. upstream: `GetCheckedAuctionHouseForAuctioneer` returning null.
    let Some(rates) = auction::HouseRates::of(
        &world.sim.dbc,
        house,
        world.sim.config.allow_two_side.interaction_auction,
    ) else {
        return;
    };
    // The raw deposit is floored at `Auction.Deposit.Min` and then scaled by
    // `Rate.Auction.Deposit`, in float, truncated once. upstream:
    // `AuctionHouseMgr::GetAuctionDeposit`.
    let deposit = auction::deposit(
        rates,
        sell_price,
        item.count,
        duration_secs,
        world.sim.config.rate.auction.deposit_min,
        world.sim.config.rate.auction.deposit,
    );
    if seller.money < deposit {
        return auction_started(world, player_guid, 0, plain(AUCTION_ERR_NOT_ENOUGH_MONEY));
    }
    // The listing exists the moment we mint its id and remove the stack from the seller's bags;
    // the DB row is written off the tick. upstream mints the id in memory too
    // (`GenerateAuctionID`).
    let id = db::auction_ids::allocate();
    world.charge_money(player_guid, deposit);
    trade_ops::remove_traded_item(world, player_guid, &item);
    let row = auction::AuctionRow {
        id,
        house: house.code(),
        house_id,
        item_guid: item.guid.counter(),
        item_entry: item.entry,
        item_count: item.count,
        owner: player_guid.counter(),
        start_bid,
        current_bid: 0,
        buyout,
        bidder: 0,
        deposit,
        // upstream: `AuctionHouseObject::AddAuction` — `expireTime = now + etime * Rate.Auction.Time`.
        expire_time: now_unix()
            + i64::from(apply_rate(
                duration_minutes * 60,
                world.sim.config.rate.auction.time,
            )),
        item_perm_enchant: item.perm_enchant,
        item_random_prop: item.random_prop,
        // The stack came out of the seller's bags, so its live `ITEM_FIELD_SPELL_CHARGES` is
        // authoritative — a half-spent wand lists at what is left of it, not at the template's
        // base. upstream: `AuctionHouseMgr` keeps the seller's `Item*` itself and
        // `BuildAuctionInfo` reads `pItem->GetSpellCharges()` off it.
        item_spell_charges: Some(item.spell_charges),
    };
    // upstream Eluna: SERVER_EVENT_ON_AUCTION_ADD — routed to the world plugin host via the
    // world-event sink (the auction house is a global, not a per-map subsystem).
    #[cfg(feature = "plugins")]
    if let Some(sink) = crate::plugins::world_events() {
        sink.auction_added(
            id,
            u64::from(row.owner),
            row.item_entry,
            row.start_bid,
            row.buyout,
        );
    }
    // Add the listing to the authoritative auction house *before* telling the client it started,
    // so the client's immediate "My Auctions" refresh sees it (ADR 0012). The actor writes the
    // auction row write-behind; detaching the item from the seller's bags is a separate
    // write-behind keyed by the same id (order is irrelevant — the item already exists).
    if let Some(ah) = crate::auction_house::handle() {
        ah.post(row);
    }
    let pool = world.sim.pool.clone();
    let owner = player_guid.counter();
    let item_low = item.guid.counter();
    crate::persist::submit(u64::from(id), async move {
        if let Err(err) = entities::detach_item_to_mail(&pool, item_low, owner).await {
            tracing::error!(?err, "could not detach auctioned item");
        }
    });
    auction_started(world, player_guid, id, CommandOutcome::Ok { out_bid: 0 });
}

/// `CMSG_AUCTION_PLACE_BID`: bids on (or buys out) an auction. upstream: `HandleAuctionPlaceBid`
/// + `AuctionEntry::UpdateBid`.
pub(crate) async fn auction_place_bid(
    world: &mut MapState,
    player_guid: ObjectGuid,
    auctioneer: ObjectGuid,
    auction_id: u32,
    price: u32,
) {
    if auction_id == 0 || price == 0 || world.valid_auctioneer(player_guid, auctioneer).is_none() {
        return;
    }
    let Some(ah) = crate::auction_house::handle() else {
        return;
    };
    let me = player_guid.counter();
    // Validate against a snapshot, then hand the actor that snapshot's bid state: it applies the
    // bid only if no other map's bid, buyout or cancel (nor its own expiry sweep) reached the
    // listing in between, and otherwise answers `Stale` with nothing changed — so the checks run
    // again on the listing as it now stands, exactly as if the two requests had arrived in order
    // on upstream's single world thread. No money moves until the actor has accepted.
    let (listing, outcome, bid) = loop {
        // `!auction` answers the same "your own auction" error as the owner check. upstream:
        // `if (!auction || auction->owner == pl->GetGUIDLow())`.
        let Some(listing) = ah.get(auction_id).await else {
            return auction_bid_result(world, player_guid, 0, plain(AUCTION_ERR_BID_OWN));
        };
        let Some(bid) = validate_bid(world, player_guid, auction_id, &listing, price).await else {
            return;
        };
        let expected = crate::auction_house::ListingBid::of(&listing);
        match ah.bid(auction_id, me, bid, Some(expected)).await {
            crate::auction_house::BidOutcome::Stale => {}
            // Gone (bought out, cancelled or expired) between the snapshot and the bid.
            crate::auction_house::BidOutcome::Rejected => {
                return auction_bid_result(world, player_guid, 0, plain(AUCTION_ERR_BID_OWN));
            }
            outcome => break (listing, outcome, bid),
        }
    };
    let (prev_bidder, prev_bid, bought) = match outcome {
        crate::auction_house::BidOutcome::Accepted {
            prev_bidder,
            prev_bid,
        } => (prev_bidder, prev_bid, false),
        crate::auction_house::BidOutcome::Bought {
            prev_bidder,
            prev_bid,
            ..
        } => (prev_bidder, prev_bid, true),
        crate::auction_house::BidOutcome::Rejected | crate::auction_house::BidOutcome::Stale => {
            return;
        }
    };
    auction_bid_result(
        world,
        player_guid,
        auction_id,
        CommandOutcome::Ok {
            out_bid: auction::out_bid(bid),
        },
    );
    // Charge the bidder; a player raising their own bid pays only the difference, else the old
    // bidder is refunded by mail. Both read the bid the ACTOR displaced. upstream:
    // `AuctionEntry::UpdateBid`.
    if prev_bidder == me {
        world.charge_money(player_guid, bid.saturating_sub(prev_bid));
    } else {
        world.charge_money(player_guid, bid);
        if prev_bidder != 0 {
            let subject = auction_subject(&listing, AUCTION_OUTBIDDED);
            world
                .send_auction_mail(
                    world.auction_mail_sender(&listing),
                    prev_bidder,
                    subject,
                    String::new(),
                    prev_bid,
                    None,
                    None,
                )
                .await;
            // The "you were outbid" popup to the prior high bidder. upstream:
            // `SendAuctionOutbiddedMail` notifies the old bidder before mailing the refund; its
            // bid/outbid fields read the auction's *current* (pre-update) bid.
            let (opcode, body) =
                auction_bidder_notification(world, &listing, prev_bidder, prev_bid, false);
            world.notify_player_raw(prev_bidder, opcode, body);
        }
    }
    // The actor has applied the transition (and persists it write-behind); the buyout's settlement
    // mail is delivered here from the player's task.
    if bought {
        world.resolve_auction_sale(&listing, me, bid).await;
    } else {
        // A bid (not a buyout) landed: tell the seller their auction has a new high bid.
        // upstream: `AuctionEntry::UpdateBid` calls `SendAuctionOwnerNotification(this, false)`
        // in the non-buyout branch, after the bid/bidder were updated to the new values.
        let (opcode, body) = auction_owner_notification(&listing, bid, me);
        world.notify_player_raw(listing.owner, opcode, body);
    }
}

/// `HandleAuctionPlaceBid`'s checks against one snapshot of the listing, in upstream's order,
/// sending each refusal's result. Returns the bid to place — the price, capped at the buyout — or
/// `None` when refused.
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp `HandleAuctionPlaceBid`
/// (:351-395) and `AuctionEntry::UpdateBid`'s `newbid > buyout` clamp.
async fn validate_bid(
    world: &mut MapState,
    player_guid: ObjectGuid,
    auction_id: u32,
    listing: &auction::AuctionRow,
    price: u32,
) -> Option<u32> {
    let me = player_guid.counter();
    if listing.owner == me {
        auction_bid_result(world, player_guid, 0, plain(AUCTION_ERR_BID_OWN));
        return None;
    }
    // A different character on the *same account* cannot bid either (anti wash-trade): in
    // vanilla only one of an account's characters is ever online, so an account match is
    // conclusive without an "is the owner online" short-circuit. upstream: HandleAuctionPlaceBid
    // rejects when `GetPlayerAccountIdByGUID(ownerGuid) == GetSession()->GetAccountId()`.
    let bidder_account = match world.sim.map.get(player_guid) {
        Some(Entity::Player(p)) => p.account_id,
        _ => return None,
    };
    // upstream: `ObjectMgr::GetPlayerAccountIdByGUID(ownerGuid)` resolved from the character row.
    let owner_account = match sqlx::query!(
        "SELECT account_id FROM vanilla.character WHERE guid = $1",
        i32::try_from(listing.owner).unwrap_or(0),
    )
    .fetch_optional(&world.sim.pool)
    .await
    {
        Ok(row) => row.map(|row| u32::try_from(row.account_id).unwrap_or(0)),
        Err(err) => {
            tracing::error!(
                ?err,
                owner = listing.owner,
                "could not resolve auction owner account"
            );
            None
        }
    };
    if owner_account == Some(bidder_account) {
        auction_bid_result(world, player_guid, 0, plain(AUCTION_ERR_BID_OWN));
        return None;
    }
    if price <= listing.current_bid {
        auction_bid_result(
            world,
            player_guid,
            auction_id,
            CommandOutcome::HigherBid {
                bidder: ObjectGuid::from_high_counter(HighGuid::Player, listing.bidder).raw(),
                bid: listing.current_bid,
                out_bid: auction::out_bid(listing.current_bid),
            },
        );
        return None;
    }
    let increment = listing.current_bid + auction::out_bid(listing.current_bid);
    if (price < listing.buyout || listing.buyout == 0) && price < increment {
        auction_bid_result(
            world,
            player_guid,
            auction_id,
            plain(AUCTION_ERR_BID_INCREMENT),
        );
        return None;
    }
    let player_money = match world.sim.map.get(player_guid) {
        Some(Entity::Player(p)) => p.money,
        _ => return None,
    };
    if price > player_money || price < listing.start_bid {
        return None;
    }
    // A buyout is capped at the buyout price. upstream: the `newbid > buyout` clamp.
    Some(if listing.buyout > 0 && price > listing.buyout {
        listing.buyout
    } else {
        price
    })
}

/// The cut an owner pays to cancel a listing in pool `house_code` carrying `bid`. upstream:
/// `AuctionEntry::GetAuctionCut` scaled by `Rate.Auction.Cut`.
fn auction_cancel_cut(world: &MapState, house_code: u8, bid: u32) -> u32 {
    house_cut(&world.sim.dbc, &world.sim.config, house_code, bid)
}

/// `CMSG_AUCTION_REMOVE_ITEM`: the owner cancels their auction (paying the cut and refunding the
/// bidder if one exists; the item is mailed back). upstream: `HandleAuctionRemoveItem`.
pub(crate) async fn auction_remove(
    world: &mut MapState,
    player_guid: ObjectGuid,
    auctioneer: ObjectGuid,
    auction_id: u32,
) {
    if world.valid_auctioneer(player_guid, auctioneer).is_none() {
        return;
    }
    let Some(ah) = crate::auction_house::handle() else {
        return auction_removed_result(world, player_guid, 0, plain(AUCTION_ERR_DATABASE));
    };
    let me = player_guid.counter();
    // As for a bid: the cut is priced from a snapshot, and the actor cancels only while the listing
    // still carries that bid (`Stale` otherwise, nothing changed, check again) — so the owner pays
    // the cut on, and the refund goes to, the bid the listing really had when it was cancelled.
    // upstream: `HandleAuctionRemoveItem` reads and removes the one authoritative `AuctionEntry`.
    let (listing, removed) = loop {
        let Some(listing) = ah.get(auction_id).await.filter(|l| l.owner == me) else {
            return auction_removed_result(world, player_guid, 0, plain(AUCTION_ERR_DATABASE));
        };
        // A bid in progress costs the owner the auction cut; one they cannot pay stops the cancel
        // silently. upstream: "player doesn't have enough money, maybe message needed".
        if listing.current_bid != 0 {
            let player_money = match world.sim.map.get(player_guid) {
                Some(Entity::Player(p)) => p.money,
                _ => return,
            };
            if player_money < auction_cancel_cut(world, listing.house, listing.current_bid) {
                return;
            }
        }
        let expected = crate::auction_house::ListingBid::of(&listing);
        match ah.remove(auction_id, me, Some(expected)).await {
            crate::auction_house::RemoveResult::Removed(removed) => break (listing, removed),
            crate::auction_house::RemoveResult::Stale => {}
            crate::auction_house::RemoveResult::Refused => {
                return auction_removed_result(world, player_guid, 0, plain(AUCTION_ERR_DATABASE));
            }
        }
    };
    // Settle from what the actor removed: the bid it carried is refunded to its bidder by mail and
    // costs the owner the cut.
    if removed.current_bid != 0 {
        if removed.bidder != 0 {
            // The bidder, if online, is told the auction is gone before the refund is mailed.
            // upstream: `WorldSession::SendAuctionCancelledToBidderMail` —
            // `if (bidder) bidder->GetSession()->SendAuctionRemovedNotification(auction);`
            let (opcode, body) = wire::server::auction::removed_notification(
                auction_id,
                listing.item_entry,
                listing.item_random_prop,
            );
            world.notify_player_raw(removed.bidder, opcode, body);
            let subject = auction_subject(&listing, AUCTION_CANCELLED_TO_BIDDER);
            world
                .send_auction_mail(
                    world.auction_mail_sender(&listing),
                    removed.bidder,
                    subject,
                    String::new(),
                    removed.current_bid,
                    None,
                    None,
                )
                .await;
        }
        let cut = auction_cancel_cut(world, listing.house, removed.current_bid);
        world.charge_money(player_guid, cut);
    }
    let subject = auction_subject(&listing, AUCTION_CANCELED);
    world
        .send_auction_mail(
            world.auction_mail_sender(&listing),
            removed.owner,
            subject,
            String::new(),
            0,
            Some(removed.item_guid),
            Some(removed.item_entry),
        )
        .await;
    auction_removed_result(
        world,
        player_guid,
        auction_id,
        CommandOutcome::Ok { out_bid: 0 },
    );
    // upstream Eluna: SERVER_EVENT_ON_AUCTION_REMOVE — the owner cancelled their listing.
    #[cfg(feature = "plugins")]
    if let Some(sink) = crate::plugins::world_events() {
        sink.auction_removed(auction_id, u64::from(listing.owner), listing.item_entry);
    }
}

/// `CMSG_AUCTION_LIST_OWNER_ITEMS`: the player's own listings. upstream:
/// `HandleAuctionListOwnerItems`.
pub(crate) async fn auction_list_owner(
    world: &mut MapState,
    player_guid: ObjectGuid,
    auctioneer: ObjectGuid,
) {
    let Some(house) = world.valid_auctioneer(player_guid, auctioneer) else {
        return;
    };
    let rows = match crate::auction_house::handle() {
        Some(ah) => ah.list_owner(house.code(), player_guid.counter()).await,
        None => Vec::new(),
    };
    let now = now_unix();
    let auctions: Vec<_> = rows
        .iter()
        .take(auction::PAGE_SIZE)
        .map(|row| row.to_list_item(now, template_spell_charges(world, row.item_entry)))
        .collect();
    let (opcode, body) = wire::server::auction::list_result(
        wire::opcodes::SMSG_AUCTION_OWNER_LIST_RESULT,
        &auctions,
        u32::try_from(rows.len()).unwrap_or(0),
    );
    world.send_raw(player_guid, opcode, body);
}

/// `CMSG_AUCTION_LIST_BIDDER_ITEMS`: the auctions the player is bidding on. upstream:
/// `HandleAuctionListBidderItems`.
pub(crate) async fn auction_list_bidder(
    world: &mut MapState,
    player_guid: ObjectGuid,
    auctioneer: ObjectGuid,
) {
    let Some(house) = world.valid_auctioneer(player_guid, auctioneer) else {
        return;
    };
    let rows = match crate::auction_house::handle() {
        Some(ah) => ah.list_bidder(house.code(), player_guid.counter()).await,
        None => Vec::new(),
    };
    let now = now_unix();
    let auctions: Vec<_> = rows
        .iter()
        .take(auction::PAGE_SIZE)
        .map(|row| row.to_list_item(now, template_spell_charges(world, row.item_entry)))
        .collect();
    let (opcode, body) = wire::server::auction::list_result(
        wire::opcodes::SMSG_AUCTION_BIDDER_LIST_RESULT,
        &auctions,
        u32::try_from(rows.len()).unwrap_or(0),
    );
    world.send_raw(player_guid, opcode, body);
}

/// `CMSG_AUCTION_LIST_ITEMS`: the search list. Applies the full filter set the client sends — name
/// substring, level range, item class / subclass / inventory-type (with the chest⇄robe
/// equivalence), quality floor, and the "usable" checkbox (`Player::CanUseItem` + the
/// recipe-already-known exclusion). upstream: `HandleAuctionListItems` / `BuildListAuctionItems`.
#[expect(clippy::too_many_arguments)] // mirrors the wire packet's filter set 1:1
pub(crate) async fn auction_list_items(
    world: &mut MapState,
    player_guid: ObjectGuid,
    auctioneer: ObjectGuid,
    list_from: u32,
    search_name: &str,
    min_level: u8,
    max_level: u8,
    filters: auction::SearchFilters,
) {
    let Some(house) = world.valid_auctioneer(player_guid, auctioneer) else {
        return;
    };
    let rows = match crate::auction_house::handle() {
        Some(ah) => ah.search(house.code()).await,
        None => Vec::new(),
    };
    let needle = search_name.to_lowercase();
    // The name filter runs against the SEARCHER's language, because that is the language their
    // client showed them the item in and therefore the language they typed into the box. A German
    // session searching "Schwert" must match items whose `item_template.name` is "Sword".
    // upstream: `int loc_idx = player->GetSession()->GetSessionDbLocaleIndex();` at the head of
    // `BuildListAuctionItems` (classic/src/game/AuctionHouse/AuctionHouseMgr.cpp:590), fed to
    // `GetItemLocaleStrings` just before the `Utf8FitTo` test (:641).
    let locale = world.map_player_locale(player_guid);
    // The "usable" filter reads the searcher's character; snapshot the fields it needs so the
    // predicate is a pure function. upstream: BuildListAuctionItems consults `player` directly.
    let searcher_snapshot = filters.usable.then(|| {
        if let Some(Entity::Player(p)) = world.sim.map.get(player_guid) {
            let skills: Vec<(u16, u16)> = p
                .skills
                .iter()
                .map(|rank| (rank.skill, rank.value))
                .collect();
            Some((p.class, p.race, skills, p.spells.clone()))
        } else {
            None
        }
    });
    let spell_store = Arc::clone(&world.sim.spell_store);
    let recipe_teaches = |recipe_spell: u32| {
        spell_store
            .get(recipe_spell)
            .map_or(0, |t| t.effect_trigger_spell.first().copied().unwrap_or(0))
    };
    let matched: Vec<&auction::SearchRow> = rows
        .iter()
        .filter(|row| {
            if !auction::matches_searched_name(row, &needle, locale) {
                return false;
            }
            if min_level != 0 && row.required_level < min_level {
                return false;
            }
            if max_level != 0 && row.required_level > max_level {
                return false;
            }
            if !auction::passes_category_filters(row, &filters) {
                return false;
            }
            if filters.usable {
                // A usable search with no live player snapshot returns nothing usable (the
                // searcher must be in-world to issue the search, but guard defensively).
                let Some(Some((class, race, ref skills, ref spells))) = searcher_snapshot else {
                    return false;
                };
                let searcher = auction::Searcher {
                    class,
                    race,
                    skills,
                    spells,
                };
                if !auction::usable_by_searcher(&searcher, row, recipe_teaches) {
                    return false;
                }
            }
            true
        })
        .collect();
    let total = u32::try_from(matched.len()).unwrap_or(0);
    let now = now_unix();
    let auctions: Vec<_> = matched
        .iter()
        .skip(usize::try_from(list_from).unwrap_or(0))
        .take(auction::PAGE_SIZE)
        .map(|row| {
            row.row
                .to_list_item(now, template_spell_charges(world, row.row.item_entry))
        })
        .collect();
    let (opcode, body) = wire::server::auction::list_result(
        wire::opcodes::SMSG_AUCTION_LIST_RESULT,
        &auctions,
        total,
    );
    world.send_raw(player_guid, opcode, body);
}

#[cfg(test)]
mod tests {
    use crate::auction;
    use crate::auction_house;
    use crate::commands;
    use crate::entities::OwnedItem;
    use crate::world::Outgoing;
    use crate::world::harness::TestMap;

    /// A stack sold into the auction house is listed at the charges it STILL has, not at the
    /// template's base and not at zero.
    ///
    /// This is the arm that matters on a running server: [`crate::auction::search`] only reloads
    /// the persisted charge counts at boot, so every listing posted during a session gets its count
    /// from right here — the seller's live `ITEM_FIELD_SPELL_CHARGES`.
    ///
    /// The seller is their own auctioneer (the GM `.auction` window path), which is what lets the
    /// whole handler run in the harness; the charge decision it exercises is the same one a real
    /// auctioneer NPC reaches.
    ///
    /// Mutation: `item_spell_charges: None` on the row the sell path builds fails this test.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp — `HandleAuctionSellItem` hands
    /// the seller's own `Item*` to `AddAItem`, and `AuctionEntry::BuildAuctionInfo` (:722) reads
    /// `pItem->GetSpellCharges()` back off it.
    #[tokio::test]
    async fn a_part_spent_charged_stack_is_listed_at_the_charges_it_still_has() {
        // Arrange: a GM-mode seller holding a 20-use expendable with 3 uses left.
        let mut sink = auction_house::install_test_sink();
        let mut fixture = TestMap::new().with_dbc(push_shipped_auction_houses);
        let mut spent = OwnedItem::test_dummy(4242);
        spent.spell_charges = -3;
        let item_guid = spent.guid;
        let seller = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
            player.money = 1_000_000;
            player.items.push(spent);
        });

        // Act: a 2-hour listing at 500c, no buyout.
        super::auction_sell(fixture.map(), seller, seller, item_guid, 500, 0, 120);

        // Assert: the listing pins the live count, and reaches the browser reinterpreted.
        let listing = sink.next_post().expect("the sale posted a listing");
        assert_eq!(listing.item_spell_charges, Some(-3));
        assert_eq!(listing.to_list_item(0, -20).charges, 0xFFFF_FFFD);
    }

    /// The whole browser path, end to end: a listing whose instance has never spent a charge
    /// reaches `SMSG_AUCTION_OWNER_LIST_RESULT` carrying the TEMPLATE's base count.
    ///
    /// This is what the offline `to_list_item` tests cannot reach — that the handler feeds the real
    /// item store into the packet rather than a literal. The base is `-1` because that is the live
    /// data: every charged listing standing on the server has base `-1`, so a wiring that passed
    /// `0` would be invisible against a positive fixture.
    ///
    /// Mutation: passing `0` instead of `template_spell_charges(world, ..)` at the list call site,
    /// or reading anything but `spell_charges_base` out of the store, fails this test.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp
    /// `AuctionHouseObject::BuildListOwnerItems` → `AuctionEntry::BuildAuctionInfo` (:722)
    #[tokio::test]
    async fn an_untouched_charged_listing_reaches_the_browser_at_its_templates_base() {
        /// A single-use expendable: `item_template.spellcharges_1 = -1`.
        const CHARGED_ENTRY: u32 = 5512;

        // Arrange: a GM-mode viewer (their own auctioneer) and one listing of a charged item with
        // nothing persisted for its instance.
        let mut sink = auction_house::install_test_sink();
        let mut fixture = TestMap::new().with_charged_items([(CHARGED_ENTRY, -1)]);
        let viewer = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
        });
        let listing = auction::AuctionRow {
            id: 1,
            house: 0,
            house_id: 1,
            item_guid: 77,
            item_entry: CHARGED_ENTRY,
            item_count: 1,
            owner: viewer.counter(),
            start_bid: 500,
            current_bid: 0,
            buyout: 0,
            bidder: 0,
            deposit: 0,
            expire_time: 0,
            item_perm_enchant: 0,
            item_random_prop: 0,
            item_spell_charges: None,
        };

        // Act: the handler sends its ListOwner request on the first poll, the sink answers it on
        // the second future's first poll (`join!` polls left to right).
        let ((), ()) = tokio::join!(
            super::auction_list_owner(fixture.map(), viewer, viewer),
            async { sink.answer_list_owner(vec![listing]) },
        );

        // Assert: -1 reaches the client as 0xFFFFFFFF, not 0. Read out of the serialized body —
        // the charges word is the SEVENTH of the row, and the row starts after the `u32` count.
        let charges: Vec<u32> = fixture
            .drain_packets(viewer)
            .iter()
            .filter_map(|packet| match packet {
                Outgoing::Packet { opcode, body }
                    if *opcode == wire::opcodes::SMSG_AUCTION_OWNER_LIST_RESULT =>
                {
                    let at = 4 + 6 * 4;
                    body.get(at..at + 4)
                        .and_then(|word| word.try_into().ok())
                        .map(u32::from_le_bytes)
                }
                _ => None,
            })
            .collect();
        assert_eq!(charges, vec![0xFFFF_FFFF]);
    }

    /// The seller of the race fixtures (offline; their mail and popups route elsewhere).
    const RACE_SELLER: u32 = 900;
    /// The standing high bidder of the race fixtures (offline).
    const RACE_PRIOR_BIDDER: u32 = 901;
    /// A bidder on ANOTHER map, whose request reaches the shared actor inside this map's await.
    const RACE_OTHER_MAP: u32 = 902;

    /// One listing in a house the stand-in actor owns: `start_bid` 50, the given standing bid and
    /// bidder, and `buyout`.
    fn race_house(
        owner: u32,
        current_bid: u32,
        bidder: u32,
        buyout: u32,
    ) -> auction_house::AuctionHouses {
        let mut houses = auction_house::AuctionHouses::new();
        houses.post(auction::SearchRow::from_meta(
            auction::AuctionRow {
                id: 1,
                house: 0,
                house_id: 1,
                item_guid: 77,
                item_entry: 4604,
                item_count: 1,
                owner,
                start_bid: 50,
                current_bid,
                buyout,
                bidder,
                deposit: 5,
                expire_time: i64::MAX,
                item_perm_enchant: 0,
                item_random_prop: 0,
                item_spell_charges: None,
            },
            &auction::ItemSearchMeta::default(),
        ));
        houses
    }

    /// A GM-mode player (their own auctioneer) holding `money`.
    fn race_player(fixture: &mut TestMap, money: u32) -> shared::ObjectGuid {
        fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
            player.money = money;
        })
    }

    /// Seeds the shipped `AuctionHouse.dbc` rows (id, faction, deposit %, cut %).
    fn push_shipped_auction_houses(dbc: &mut dbc::Dbc) {
        for (id, faction, deposit, cut) in [
            (1, 1, 5, 5),
            (2, 3, 5, 5),
            (3, 4, 5, 5),
            (4, 5, 5, 5),
            (5, 6, 5, 5),
            (6, 2, 5, 5),
            (7, 369, 25, 15),
        ] {
            dbc.push_auction_house(id, faction, deposit, cut);
        }
    }

    /// What a 24h listing of one item worth 1g costs to post, at the house `access_mode` opens.
    fn deposit_charged(access_mode: Option<i8>) -> u32 {
        const PRICED_ENTRY: u32 = 4243;
        let mut fixture = TestMap::new().with_dbc(push_shipped_auction_houses);
        fixture.map().sim.loot_state =
            crate::world::loot_state::LootState::new(std::sync::Arc::new(
                crate::loot::LootStore::with_priced_items([(PRICED_ENTRY, 10_000)]),
            ));
        let item = OwnedItem::test_dummy(PRICED_ENTRY);
        let item_guid = item.guid;
        let seller = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
            player.money = 1_000_000;
            player.items.push(item);
        });
        if let Some(mode) = access_mode {
            fixture
                .map()
                .sim
                .gm
                .auction_access_mode
                .insert(seller, mode);
        }
        super::auction_sell(fixture.map(), seller, seller, item_guid, 500, 0, 24 * 60);
        1_000_000 - money(&mut fixture, seller)
    }

    /// A listing keeps the house it was created at: an Alliance GM's own `.auction` window is house
    /// 1 (Stormwind), and the posted row carries 1 — not the Alliance pool's hello house 2 — so its
    /// letters and bidder notifications later name house 1.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp `HandleAuctionSellItem`
    /// (`AddAuction(auctionHouseEntry, …)`) and classic/src/game/AuctionHouse/AuctionHouseMgr.cpp
    /// `GetAuctionHouseEntry`'s player branch (Alliance, mode 0 → house 1)
    #[tokio::test]
    async fn a_posted_listing_records_the_house_it_was_created_at() {
        let mut sink = auction_house::install_test_sink();
        let _ = deposit_charged(None);
        let posted = sink.next_post().expect("the listing was posted");
        assert_eq!(posted.house_id, 1);
        assert_eq!(
            auction::HouseRates::listing_house_id(&posted, false),
            1,
            "its letters come from house 1"
        );
    }

    /// The deposit is the house's `AuctionHouse.dbc` `depositPercent`: 5% at a faction house, 25%
    /// at the goblin house — never a flat 15%.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp
    /// `AuctionHouseMgr::GetAuctionDeposit` (`deposit * entry->depositPercent / 100`)
    #[tokio::test]
    async fn the_deposit_is_the_houses_dbc_percentage() {
        let _sink = auction_house::install_test_sink();
        // 1g × 12 two-hour blocks × 5% = 60s at the player's own faction house.
        assert_eq!(deposit_charged(None), 6_000);
        // The goblin house (GM access mode > 0) charges 25%.
        assert_eq!(deposit_charged(Some(1)), 30_000);
    }

    /// A bag in a bag slot cannot be auctioned: nothing is listed and the seller is told
    /// `AUCTION_ERR_INVENTORY` / `EQUIP_ERR_ITEM_NOT_FOUND`.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp `HandleAuctionSellItem` —
    /// `if (!it->CanBeTraded())`; Item.cpp `Item::CanBeTraded` (`IsBag() && (IsBagPos(GetPos()) ||
    /// !IsEmpty())`).
    #[tokio::test]
    async fn an_equipped_bag_cannot_be_auctioned() {
        let mut sink = auction_house::install_test_sink();
        let mut fixture = TestMap::new().with_dbc(push_shipped_auction_houses);
        let mut bag = OwnedItem::test_dummy(4245);
        bag.bag = crate::inventory::BUILTIN_BAG;
        bag.slot = crate::inventory::FIRST_BAG_SLOT;
        bag.container_slots = 6;
        let bag_guid = bag.guid;
        let seller = fixture.spawn_player(|player| {
            player.gm_level = commands::security::ADMINISTRATOR;
            player.money = 1_000_000;
            player.items.push(bag);
        });

        super::auction_sell(fixture.map(), seller, seller, bag_guid, 500, 0, 120);

        assert!(sink.next_post().is_none(), "the equipped bag is not listed");
        assert!(
            matches!(fixture.map().sim.map.get(seller),
                Some(crate::entities::Entity::Player(p)) if p.items.iter().any(|i| i.guid == bag_guid)),
            "and stays in its bag slot"
        );
    }

    /// The money `player` holds now.
    fn money(fixture: &mut TestMap, player: shared::ObjectGuid) -> u32 {
        match fixture.map().sim.map.get(player) {
            Some(crate::entities::Entity::Player(p)) => p.money,
            _ => 0,
        }
    }

    /// A bid validated against a snapshot that another map's higher bid has overtaken moves no
    /// money: the actor's answer is authoritative. Serially (upstream, one world thread) the second
    /// bid simply meets the higher standing bid and is refused with `AUCTION_ERR_HIGHER_BID`.
    ///
    /// The port charged the bidder and refunded the SNAPSHOT's bidder before asking the actor, and
    /// ignored the actor's refusal — so the bidder lost 110 and the prior bidder was refunded twice.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp `HandleAuctionPlaceBid`
    /// (:348-399, every check and `UpdateBid` on the one authoritative `AuctionEntry`)
    #[tokio::test]
    async fn a_bid_overtaken_in_the_await_window_moves_no_money() {
        // Arrange: 100 standing from the prior bidder; our player bids 110.
        let mut sink = auction_house::install_test_sink();
        let mut fixture = TestMap::new();
        let bidder = race_player(&mut fixture, 1000);
        let mut houses = race_house(RACE_SELLER, 100, RACE_PRIOR_BIDDER, 0);
        let mut raced = false;

        // Act: the other map's 120 lands right after our snapshot.
        sink.serve(
            &mut houses,
            super::auction_place_bid(fixture.map(), bidder, bidder, 1, 110),
            |kind, houses| {
                if kind == auction_house::TestReqKind::Get && !raced {
                    raced = true;
                    houses.bid(1, RACE_OTHER_MAP, 120, None);
                }
            },
        )
        .await;

        // Assert
        assert_eq!(
            money(&mut fixture, bidder),
            1000,
            "an overtaken bid costs nothing"
        );
        let standing = houses.get(1).expect("the listing stands");
        assert_eq!(
            (standing.bidder, standing.current_bid),
            (RACE_OTHER_MAP, 120)
        );
    }

    /// Two buyouts racing: the one the actor settles first wins, and the other buyer pays nothing
    /// and receives nothing — the listing is gone when their request lands.
    ///
    /// upstream: `HandleAuctionPlaceBid` — `!auction` → `AUCTION_ERR_BID_OWN`, no money moves
    #[tokio::test]
    async fn a_buyout_beaten_by_another_maps_buyout_moves_no_money() {
        // Arrange
        let mut sink = auction_house::install_test_sink();
        let mut fixture = TestMap::new();
        let buyer = race_player(&mut fixture, 1000);
        let mut houses = race_house(RACE_SELLER, 0, 0, 500);
        let mut raced = false;

        // Act
        sink.serve(
            &mut houses,
            super::auction_place_bid(fixture.map(), buyer, buyer, 1, 500),
            |kind, houses| {
                if kind == auction_house::TestReqKind::Get && !raced {
                    raced = true;
                    houses.bid(1, RACE_OTHER_MAP, 500, None);
                }
            },
        )
        .await;

        // Assert
        assert_eq!(
            money(&mut fixture, buyer),
            1000,
            "the losing buyer pays nothing"
        );
        assert!(
            houses.get(1).is_none(),
            "the winning buyout settled the listing"
        );
    }

    /// Cancelling a bid-on auction tells its high bidder, when online, that the auction was
    /// removed: `SMSG_AUCTION_REMOVED_NOTIFICATION` carrying the auction id, item entry and random
    /// property id.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp
    /// `WorldSession::SendAuctionCancelledToBidderMail` (:166-188) →
    /// `WorldSession::SendAuctionRemovedNotification` (:130-138)
    #[tokio::test]
    async fn a_cancel_tells_the_online_high_bidder_the_auction_was_removed() {
        // Arrange: our player owns a listing our second player holds the high bid on.
        let mut sink = auction_house::install_test_sink();
        let mut fixture = TestMap::new();
        let owner = race_player(&mut fixture, 1000);
        let bidder = race_player(&mut fixture, 1000);
        let mut houses = race_house(owner.counter(), 200, bidder.counter(), 0);
        let _ = fixture.drain_packets(bidder);

        // Act
        sink.serve(
            &mut houses,
            super::auction_remove(fixture.map(), owner, owner, 1),
            |_, _| {},
        )
        .await;

        // Assert
        let notices: Vec<Vec<u8>> = fixture
            .drain_packets(bidder)
            .into_iter()
            .filter_map(|out| match out {
                crate::world::Outgoing::Packet { opcode, body }
                    if opcode == wire::opcodes::SMSG_AUCTION_REMOVED_NOTIFICATION =>
                {
                    Some(body)
                }
                _ => None,
            })
            .collect();
        let mut expected = Vec::new();
        expected.extend(1_u32.to_le_bytes());
        expected.extend(4604_u32.to_le_bytes());
        expected.extend(0_u32.to_le_bytes());
        assert_eq!(notices, vec![expected]);
    }

    /// A cancel whose snapshot showed no bid, but on which another map's bid landed first, is a
    /// cancel of a BID-ON auction: the owner pays the cut on that bid, exactly as if the two had
    /// run in order.
    ///
    /// The port cancelled from the stale no-bid snapshot and discarded the actor's answer, so the
    /// owner kept the cut and the bidder's 200 was never refunded.
    ///
    /// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp `HandleAuctionRemoveItem`
    /// (:438-447 — `GetAuctionCut`, `SendAuctionCancelledToBidderMail`, `ModifyMoney(-cut)`)
    #[tokio::test]
    async fn a_cancel_overtaken_by_a_bid_charges_the_cut_on_that_bid() {
        // Arrange: our player owns an unbid listing.
        let mut sink = auction_house::install_test_sink();
        let mut fixture = TestMap::new().with_dbc(push_shipped_auction_houses);
        let owner = race_player(&mut fixture, 1000);
        let mut houses = race_house(owner.counter(), 0, 0, 0);
        let mut raced = false;
        // The faction house's 5% of the 200 bid.
        let cut = 10;

        // Act
        sink.serve(
            &mut houses,
            super::auction_remove(fixture.map(), owner, owner, 1),
            |kind, houses| {
                if kind == auction_house::TestReqKind::Get && !raced {
                    raced = true;
                    houses.bid(1, RACE_OTHER_MAP, 200, None);
                }
            },
        )
        .await;

        // Assert
        assert!(houses.get(1).is_none(), "the listing is cancelled");
        assert_eq!(
            money(&mut fixture, owner),
            1000 - cut,
            "the owner paid the cut on the bid"
        );
    }
}
