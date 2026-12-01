//! The auction house: opening the window, listing, bidding, cancelling, the three list pages, and
//! the two live notifications.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `MSG_AUCTION_HELLO` `0x255` | in | `u64` auctioneer guid |
//! | `MSG_AUCTION_HELLO` `0x255` | out | `u64` auctioneer guid + `u32` house id |
//! | `CMSG_AUCTION_SELL_ITEM` `0x256` | in | `u64` auctioneer + `u64` item + `u32` bid + `u32` buyout + `u32` duration |
//! | `CMSG_AUCTION_REMOVE_ITEM` `0x257` | in | `u64` auctioneer + `u32` auction id |
//! | `CMSG_AUCTION_LIST_OWNER_ITEMS` `0x259` | in | `u64` auctioneer + `u32` page offset |
//! | `CMSG_AUCTION_PLACE_BID` `0x25A` | in | `u64` auctioneer + `u32` auction id + `u32` price |
//! | `SMSG_AUCTION_COMMAND_RESULT` `0x25B` | out | see [`command_result`] |
//! | `SMSG_AUCTION_LIST_RESULT` `0x25C` | out | see [`list_result`] |
//! | `SMSG_AUCTION_OWNER_LIST_RESULT` `0x25D` | out | see [`list_result`] |
//! | `SMSG_AUCTION_BIDDER_NOTIFICATION` `0x25E` | out | see [`bidder_notification`] |
//! | `SMSG_AUCTION_OWNER_NOTIFICATION` `0x25F` | out | see [`owner_notification`] |
//! | `CMSG_AUCTION_LIST_BIDDER_ITEMS` `0x264` | in | `u64` auctioneer + `u32` page + a counted list |
//! | `SMSG_AUCTION_BIDDER_LIST_RESULT` `0x265` | out | see [`list_result`] |
//!
//! ## The command result's tail is keyed on the ERROR, not on the action
//!
//! `SendAuctionCommandResult` writes `auctionId`, `action`, `errorCode` and then `switch
//! (ErrorCode)`: `AUCTION_OK` adds the outbid increment **only when the action was a bid**,
//! `AUCTION_ERR_INVENTORY` adds the inventory result, `AUCTION_ERR_HIGHER_BID` adds a guid and two
//! words, and everything else adds nothing. [`CommandOutcome`] is that switch, not the action.
//!
//! The typed model inverted the nesting — it branches on the action first and carries a separate
//! error enum per branch — and in doing so wrote the inventory result as a **`u8`**
//! (`InventoryResult::as_int()` is a `u8`) where the reference writes `uint32(invError)`. Every
//! `AUCTION_ERR_INVENTORY` result would have gone out 13 bytes instead of 16, with the client's
//! parse of the tail sliding by three. See `docs/porting/WIRE_MIGRATION.md` for why that never
//! bit: this port's auction handlers never take that arm.
//!
//! ## Three list pages, one row layout, and a count that is patched afterwards
//!
//! `SMSG_AUCTION_LIST_RESULT`, `_OWNER_LIST_RESULT` and `_BIDDER_LIST_RESULT` share [`list_result`]
//! and [`AuctionRow`]: a `u32` count, that many 64-byte rows, then a `u32` grand total. Upstream
//! writes a zero placeholder for the count, builds the rows, and patches it with `data.put<uint32>
//! (0, count)` — because a row whose item has gone missing is *skipped* (`BuildAuctionInfo`
//! returns `false` after writing nothing). The count is therefore what was actually written, never
//! what was intended, and a builder that writes the intended number slides the trailing total.
//!
//! `count` and `total` are genuinely different numbers: `count` is the rows in THIS page, `total`
//! is every match. Sending the same value for both is invisible until a search exceeds one page.

use std::io;

use crate::opcodes::{
    MSG_AUCTION_HELLO, SMSG_AUCTION_BIDDER_NOTIFICATION, SMSG_AUCTION_COMMAND_RESULT,
    SMSG_AUCTION_OWNER_NOTIFICATION, SMSG_AUCTION_REMOVED_NOTIFICATION, ServerOpcode,
};
use crate::primitives::{read_u32_le, read_u64_le};

/// The serialized width of one [`AuctionRow`]: seven `u32`s, a guid, three `u32`s, the time-left
/// `u32`, a guid, and the current bid. Asserted by the golden test rather than trusted.
pub const AUCTION_ROW_BYTES: usize = 64;

/// `AuctionAction` — which command the result answers. Written as a plain `uint32`; kept as a
/// named set here only because all three values are the reference's own and the caller reads
/// better for it.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.h:47-52 `enum AuctionAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuctionAction {
    /// `AUCTION_STARTED` — a listing was created.
    Started,
    /// `AUCTION_REMOVED` — a listing was cancelled.
    Removed,
    /// `AUCTION_BID_PLACED` — a bid or buyout.
    BidPlaced,
}

impl AuctionAction {
    /// The `uint32` the reference writes.
    #[must_use]
    pub const fn as_u32(self) -> u32 {
        match self {
            Self::Started => 0,
            Self::Removed => 1,
            Self::BidPlaced => 2,
        }
    }
}

/// The `switch (ErrorCode)` of `SendAuctionCommandResult`, which is what decides the packet's
/// tail. Each variant carries exactly the words its arm writes.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp
/// `WorldSession::SendAuctionCommandResult` (:71-87), against
/// classic/src/game/AuctionHouse/AuctionHouseMgr.h:34-45 `enum AuctionError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandOutcome {
    /// `AUCTION_OK` (0). The outbid increment follows **only** when the action was
    /// [`AuctionAction::BidPlaced`] — `if (Action == AUCTION_BID_PLACED) data <<
    /// uint32(auc->GetAuctionOutBid());`. A create or a cancel writes nothing after the error.
    Ok {
        /// `GetAuctionOutBid()` for the bid arm; ignored on the other two actions.
        out_bid: u32,
    },
    /// `AUCTION_ERR_INVENTORY` (1) with an `InventoryChangeResult` code. **A full `uint32`** —
    /// the reference writes `data << uint32(invError)`, not a byte.
    Inventory {
        /// The `EQUIP_ERR_*` code.
        inventory_result: u32,
    },
    /// `AUCTION_ERR_HIGHER_BID` (5): somebody already bid more. Carries the new high bidder, their
    /// bid, and the increment needed to beat it.
    HigherBid {
        /// The current high bidder's full guid.
        bidder: u64,
        /// Their bid.
        bid: u32,
        /// `GetAuctionOutBid()`.
        out_bid: u32,
    },
    /// Any other `AuctionError` — `AUCTION_ERR_DATABASE` (2), `_NOT_ENOUGH_MONEY` (3),
    /// `_ITEM_NOT_FOUND` (4), `_BID_INCREMENT` (7), `_BID_OWN` (10), `_RESTRICTED_ACCOUNT` (13).
    /// The reference's `default:` arm writes nothing at all after the error word, whatever the
    /// code, so this variant carries the raw code and no tail.
    Plain {
        /// The `AuctionError` value.
        error: u32,
    },
}

impl CommandOutcome {
    /// The `uint32 ErrorCode` word this outcome puts on the wire.
    const fn error_code(self) -> u32 {
        match self {
            Self::Ok { .. } => 0,
            Self::Inventory { .. } => 1,
            Self::HigherBid { .. } => 5,
            Self::Plain { error } => error,
        }
    }
}

/// One row of any of the three auction list pages.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseMgr.cpp `AuctionEntry::BuildAuctionInfo`
/// (:708-729).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuctionRow {
    /// The auction id.
    pub id: u32,
    /// The listed item's entry.
    pub item: u32,
    /// The item's permanent enchantment id. 1.12 carries only this one slot — the reference's own
    /// `// [-ZERO] no other infos about enchantment in 1.12` note sits over the commented-out
    /// per-slot loop.
    pub enchantment: u32,
    /// `GetItemRandomPropertyId()`.
    pub random_property_id: u32,
    /// `GetItemSuffixFactor()`.
    pub suffix_factor: u32,
    /// Stack size.
    pub count: u32,
    /// Remaining spell charges, **reinterpreted, never clamped**: an expendable consumable holds a
    /// negative count and the client reads `0xFFFFFFFF` for `-1` — upstream's own
    /// `// item->charge FFFFFFF` note.
    pub charges: u32,
    /// The seller's full guid.
    pub owner: u64,
    /// The opening bid.
    pub start_bid: u32,
    /// The minimum acceptable next bid: `bid ? GetAuctionOutBid() : 0`, so a listing nobody has
    /// bid on sends `0` here rather than the increment.
    pub minimum_bid: u32,
    /// The buyout price, `0` when there is none.
    pub buyout: u32,
    /// Time left in **milliseconds** — `(expireTime - now) * IN_MILLISECONDS`.
    pub time_left_ms: u32,
    /// The current high bidder's full guid, `0` when nobody has bid.
    pub bidder: u64,
    /// The current bid.
    pub bid: u32,
}

/// Builds the outbound `MSG_AUCTION_HELLO` — "open the auction window at this house".
///
/// `house_id` is the plain `AuctionHouse.dbc` id the reference writes
/// (`data << uint32(ahEntry->houseId)`): `1` human, `2` Alliance generic, `3` Darnassus,
/// `4` Undercity, `5` trolls, `6` orc, `7` goblin/neutral. A `uint32` with no validation.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp `WorldSession::SendAuctionHello`
/// (:57-59) — `WorldPacket data(MSG_AUCTION_HELLO, 12); data << unit->GetObjectGuid();
/// data << uint32(ahEntry->houseId);`
#[must_use]
pub fn auction_hello(auctioneer: u64, house_id: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&auctioneer.to_le_bytes());
    body.extend_from_slice(&house_id.to_le_bytes());
    (MSG_AUCTION_HELLO, body)
}

/// Builds `SMSG_AUCTION_COMMAND_RESULT`.
///
/// `auction_id` is `auc ? auc->Id : 0` — the reference passes a null auction for most of the
/// rejects and sends a zero id, which the client accepts.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp
/// `WorldSession::SendAuctionCommandResult` (:66-89).
#[must_use]
pub fn command_result(
    auction_id: u32,
    action: AuctionAction,
    outcome: CommandOutcome,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(24);
    body.extend_from_slice(&auction_id.to_le_bytes());
    body.extend_from_slice(&action.as_u32().to_le_bytes());
    body.extend_from_slice(&outcome.error_code().to_le_bytes());
    match outcome {
        // `if (Action == AUCTION_BID_PLACED)` — a successful create or cancel ends here.
        CommandOutcome::Ok { out_bid } => {
            if action == AuctionAction::BidPlaced {
                body.extend_from_slice(&out_bid.to_le_bytes());
            }
        }
        CommandOutcome::Inventory { inventory_result } => {
            body.extend_from_slice(&inventory_result.to_le_bytes());
        }
        CommandOutcome::HigherBid {
            bidder,
            bid,
            out_bid,
        } => {
            body.extend_from_slice(&bidder.to_le_bytes());
            body.extend_from_slice(&bid.to_le_bytes());
            body.extend_from_slice(&out_bid.to_le_bytes());
        }
        CommandOutcome::Plain { .. } => {}
    }
    (SMSG_AUCTION_COMMAND_RESULT, body)
}

/// Builds `SMSG_AUCTION_BIDDER_NOTIFICATION` — the live "you won" / "you were outbid" popup.
///
/// **`bid` is the discriminant the client renders on.** Zero makes it show `ERR_AUCTION_WON_S`;
/// anything else shows `ERR_AUCTION_OUTBID_S`. The reference passes `won ? 0 : auction->bid`.
///
/// The last field is written as `int32` upstream and is the item's random property id, which is
/// negative for a suffix — hence the `i32`.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp
/// `WorldSession::SendAuctionBidderNotification` (:95-104).
#[must_use]
pub fn bidder_notification(
    house_id: u32,
    auction_id: u32,
    bidder: u64,
    bid: u32,
    out_bid: u32,
    item_template: u32,
    item_random_property_id: i32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(32);
    body.extend_from_slice(&house_id.to_le_bytes());
    body.extend_from_slice(&auction_id.to_le_bytes());
    body.extend_from_slice(&bidder.to_le_bytes());
    body.extend_from_slice(&bid.to_le_bytes());
    body.extend_from_slice(&out_bid.to_le_bytes());
    body.extend_from_slice(&item_template.to_le_bytes());
    body.extend_from_slice(&item_random_property_id.to_le_bytes());
    (SMSG_AUCTION_BIDDER_NOTIFICATION, body)
}

/// Builds `SMSG_AUCTION_OWNER_NOTIFICATION` — "your auction sold" / "your auction expired".
///
/// **The bidder guid is the discriminant here**, not the bid: the reference sends `ObjectGuid()`
/// when the auction SOLD and the real bidder guid when it did not, with its own comment —
/// "bidder==0 and moneyDeliveryTime==0 for expired auctions … if bidder!=0 client updates auctions
/// with new bid, outbid and bidderGuid". So a sale and a live outbid differ by which guid rides.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp
/// `WorldSession::SendAuctionOwnerNotification` (:112-126).
#[must_use]
pub fn owner_notification(
    auction_id: u32,
    bid: u32,
    out_bid: u32,
    bidder: u64,
    item_template: u32,
    item_random_property_id: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(28);
    body.extend_from_slice(&auction_id.to_le_bytes());
    body.extend_from_slice(&bid.to_le_bytes());
    body.extend_from_slice(&out_bid.to_le_bytes());
    body.extend_from_slice(&bidder.to_le_bytes());
    body.extend_from_slice(&item_template.to_le_bytes());
    body.extend_from_slice(&item_random_property_id.to_le_bytes());
    (SMSG_AUCTION_OWNER_NOTIFICATION, body)
}

/// Builds `SMSG_AUCTION_REMOVED_NOTIFICATION` — the high bidder's `ERR_AUCTION_REMOVED_S` line when
/// the seller cancels: the auction id, the item entry and its random property id, three `u32`s.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp
/// `WorldSession::SendAuctionRemovedNotification` (:130-138).
#[must_use]
pub fn removed_notification(
    auction_id: u32,
    item_template: u32,
    item_random_property_id: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&auction_id.to_le_bytes());
    body.extend_from_slice(&item_template.to_le_bytes());
    body.extend_from_slice(&item_random_property_id.to_le_bytes());
    (SMSG_AUCTION_REMOVED_NOTIFICATION, body)
}

/// Builds any of the three auction list pages: `u32` rows-in-this-page, the rows, `u32` grand
/// total.
///
/// `opcode` picks which page — [`SMSG_AUCTION_LIST_RESULT`], [`SMSG_AUCTION_OWNER_LIST_RESULT`] or
/// [`SMSG_AUCTION_BIDDER_LIST_RESULT`]. All three build the identical body; upstream builds them
/// with the same `BuildAuctionInfo` and the same count/total pair, differing only in which
/// auctions it walks.
///
/// The leading count is `rows.len()` — what is actually written — because that is what upstream's
/// `data.put<uint32>(0, count)` patches in after skipping any auction whose item went missing.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp
/// `WorldSession::HandleAuctionListOwnerItems` (:537-546),
/// `WorldSession::HandleAuctionListBidderItems` (:495-516) and
/// `WorldSession::HandleAuctionListItems` (:577-596).
#[must_use]
pub fn list_result(
    opcode: ServerOpcode,
    rows: &[AuctionRow],
    total: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8 + rows.len() * AUCTION_ROW_BYTES);
    body.extend_from_slice(&u32::try_from(rows.len()).unwrap_or(u32::MAX).to_le_bytes());
    for row in rows {
        body.extend_from_slice(&row.id.to_le_bytes());
        body.extend_from_slice(&row.item.to_le_bytes());
        body.extend_from_slice(&row.enchantment.to_le_bytes());
        body.extend_from_slice(&row.random_property_id.to_le_bytes());
        body.extend_from_slice(&row.suffix_factor.to_le_bytes());
        body.extend_from_slice(&row.count.to_le_bytes());
        body.extend_from_slice(&row.charges.to_le_bytes());
        body.extend_from_slice(&row.owner.to_le_bytes());
        body.extend_from_slice(&row.start_bid.to_le_bytes());
        body.extend_from_slice(&row.minimum_bid.to_le_bytes());
        body.extend_from_slice(&row.buyout.to_le_bytes());
        body.extend_from_slice(&row.time_left_ms.to_le_bytes());
        body.extend_from_slice(&row.bidder.to_le_bytes());
        body.extend_from_slice(&row.bid.to_le_bytes());
    }
    body.extend_from_slice(&total.to_le_bytes());
    (opcode, body)
}

/// Parses the bare-guid body of the inbound `MSG_AUCTION_HELLO`.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp
/// `WorldSession::HandleAuctionHelloOpcode` (:38-39) — `ObjectGuid auctioneerGuid; recv_data >>
/// auctioneerGuid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid.
pub fn read_auctioneer(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// A parsed `CMSG_AUCTION_SELL_ITEM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SellItem {
    /// The auctioneer the player is standing at.
    pub auctioneer: u64,
    /// The item guid being listed.
    pub item: u64,
    /// The opening bid.
    pub bid: u32,
    /// The buyout price, `0` for none.
    pub buyout: u32,
    /// The listing duration in minutes, as the client's dropdown sends it.
    pub duration: u32,
}

/// Parses `CMSG_AUCTION_SELL_ITEM`.
///
/// **`bid` comes before `buyout`, and the duration comes LAST** — the reference declares the three
/// locals as `uint32 etime, bid, buyout` and then reads them in a different order, which is the
/// exact trap this transcription exists to avoid.
///
/// The `!bid || !etime` refusal is the handler's, not the parser's: upstream reads all five fields
/// and only then returns, with its own `// check for cheaters` comment.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp
/// `WorldSession::HandleAuctionSellItem` (:228-236) — `recv_data >> auctioneerGuid; recv_data >>
/// itemGuid; recv_data >> bid; recv_data >> buyout; recv_data >> etime;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 28 bytes it must carry.
pub fn read_sell_item(body: &[u8]) -> io::Result<SellItem> {
    let mut r = body;
    let auctioneer = read_u64_le(&mut r)?;
    let item = read_u64_le(&mut r)?;
    let bid = read_u32_le(&mut r)?;
    let buyout = read_u32_le(&mut r)?;
    let duration = read_u32_le(&mut r)?;
    Ok(SellItem {
        auctioneer,
        item,
        bid,
        buyout,
        duration,
    })
}

/// Parses `CMSG_AUCTION_REMOVE_ITEM`: the auctioneer, then the auction to cancel.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp
/// `WorldSession::HandleAuctionRemoveItem` (:407-410) — `recv_data >> auctioneerGuid; recv_data >>
/// auctionId;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 12 bytes it must carry.
pub fn read_remove_item(body: &[u8]) -> io::Result<(u64, u32)> {
    let mut r = body;
    let auctioneer = read_u64_le(&mut r)?;
    let auction_id = read_u32_le(&mut r)?;
    Ok((auctioneer, auction_id))
}

/// Parses `CMSG_AUCTION_LIST_OWNER_ITEMS`: the auctioneer, then the page offset the client is
/// scrolled to (`listfrom`, in units of 50).
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp
/// `WorldSession::HandleAuctionListOwnerItems` (:526-527).
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 12 bytes it must carry.
pub fn read_list_owner_items(body: &[u8]) -> io::Result<(u64, u32)> {
    let mut r = body;
    let auctioneer = read_u64_le(&mut r)?;
    let list_from = read_u32_le(&mut r)?;
    Ok((auctioneer, list_from))
}

/// Parses `CMSG_AUCTION_PLACE_BID`: the auctioneer, the auction, and the price offered (a bid, or
/// the buyout amount).
///
/// The `!auctionId || !price` refusal is the handler's.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp
/// `WorldSession::HandleAuctionPlaceBid` (:334-336) — `recv_data >> auctioneerGuid; recv_data >>
/// auctionId >> price;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 16 bytes it must carry.
pub fn read_place_bid(body: &[u8]) -> io::Result<(u64, u32, u32)> {
    let mut r = body;
    let auctioneer = read_u64_le(&mut r)?;
    let auction_id = read_u32_le(&mut r)?;
    let price = read_u32_le(&mut r)?;
    Ok((auctioneer, auction_id, price))
}

/// A parsed `CMSG_AUCTION_LIST_BIDDER_ITEMS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListBidderItems {
    /// The auctioneer.
    pub auctioneer: u64,
    /// The page offset.
    pub list_from: u32,
    /// The auction ids the CLIENT believes it has been outbid on — it asks for these explicitly
    /// so they can be shown alongside its live bids.
    pub outbid: Vec<u32>,
}

/// Parses `CMSG_AUCTION_LIST_BIDDER_ITEMS`: guid, page offset, a `u32` count, and then that many
/// auction ids.
///
/// **The count is the client's and the reference does not trust it.** It cross-checks the body
/// length — `if (recv_data.size() != (16 + outbiddedCount * 4)) { sLog.outError("Client sent bad
/// opcode!!! …"); outbiddedCount = 0; }` — and on a mismatch reads NONE of the ids rather than
/// failing the frame or reading past the end. That is reproduced exactly: a body whose length does
/// not match its own count yields an empty [`ListBidderItems::outbid`] and a successful parse.
///
/// upstream: classic/src/game/AuctionHouse/AuctionHouseHandler.cpp
/// `WorldSession::HandleAuctionListBidderItems` (:479-486, :500-504).
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 16-byte header.
pub fn read_list_bidder_items(body: &[u8]) -> io::Result<ListBidderItems> {
    let mut r = body;
    let auctioneer = read_u64_le(&mut r)?;
    let list_from = read_u32_le(&mut r)?;
    let claimed = read_u32_le(&mut r)?;
    // The reference's own length cross-check. `16` is the header it has already consumed.
    let count = if body.len() == 16 + (claimed as usize) * 4 {
        claimed
    } else {
        0
    };
    let mut outbid = Vec::with_capacity(count as usize);
    for _ in 0..count {
        outbid.push(read_u32_le(&mut r)?);
    }
    Ok(ListBidderItems {
        auctioneer,
        list_from,
        outbid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opcodes::{
        SMSG_AUCTION_BIDDER_LIST_RESULT, SMSG_AUCTION_LIST_RESULT, SMSG_AUCTION_OWNER_LIST_RESULT,
    };

    /// `body` truncated to `len` bytes.
    fn short(body: &[u8], len: usize) -> &[u8] {
        body.get(..len).expect("the caller built a longer body")
    }

    /// A row with every field distinct, so a transposition anywhere shows up.
    fn sample_row(id: u32) -> AuctionRow {
        AuctionRow {
            id,
            item: 0x0101,
            enchantment: 0x0202,
            random_property_id: 0x0303,
            suffix_factor: 0x0404,
            count: 0x0505,
            charges: 0xFFFF_FFFF,
            owner: 0x0000_0000_0000_0606,
            start_bid: 0x0707,
            minimum_bid: 0x0808,
            buyout: 0x0909,
            time_left_ms: 0x0A0A,
            bidder: 0x0000_0000_0000_0B0B,
            bid: 0x0C0C,
        }
    }

    /// The expected bytes of [`sample_row`], written out from `BuildAuctionInfo`'s `<<` sequence.
    fn sample_row_bytes(id: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&id.to_le_bytes());
        for word in [0x0101_u32, 0x0202, 0x0303, 0x0404, 0x0505, 0xFFFF_FFFF] {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out.extend_from_slice(&0x0606_u64.to_le_bytes());
        for word in [0x0707_u32, 0x0808, 0x0909, 0x0A0A] {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out.extend_from_slice(&0x0B0B_u64.to_le_bytes());
        out.extend_from_slice(&0x0C0C_u32.to_le_bytes());
        out
    }

    /// Guid then house id, 12 bytes — the size the reference reserves and, unusually, also writes.
    #[test]
    fn the_hello_is_a_guid_then_a_house_id() {
        // Arrange / Act: house 7, the goblin house.
        let (opcode, body) = auction_hello(0xF130_0000_0001_2345, 7);

        // Assert
        assert_eq!(opcode, MSG_AUCTION_HELLO);
        assert_eq!(body.len(), 12);
        assert_eq!(
            body.get(0..8),
            Some(&0xF130_0000_0001_2345_u64.to_le_bytes()[..])
        );
        assert_eq!(body.get(8..12), Some(&7_u32.to_le_bytes()[..]));
    }

    /// A successful CREATE ends after the error word: the outbid increment is written only for a
    /// bid. This is the case the reference's `if (Action == AUCTION_BID_PLACED)` guards, and a
    /// builder that always wrote it would add four bytes the client does not expect.
    #[test]
    fn an_ok_create_stops_after_the_error_word() {
        // Arrange / Act
        let (opcode, body) = command_result(
            7,
            AuctionAction::Started,
            CommandOutcome::Ok { out_bid: 99 },
        );

        // Assert
        assert_eq!(opcode, SMSG_AUCTION_COMMAND_RESULT);
        assert_eq!(
            body,
            vec![
                0x07, 0x00, 0x00, 0x00, // auction id
                0x00, 0x00, 0x00, 0x00, // AUCTION_STARTED
                0x00, 0x00, 0x00, 0x00, // AUCTION_OK
            ]
        );
    }

    /// A successful BID carries the increment, and only it — 16 bytes, the size the reference
    /// reserves.
    #[test]
    fn an_ok_bid_carries_the_outbid_increment() {
        // Arrange / Act
        let (_, body) = command_result(
            7,
            AuctionAction::BidPlaced,
            CommandOutcome::Ok { out_bid: 99 },
        );

        // Assert
        assert_eq!(body.len(), 16);
        assert_eq!(body.get(4..8), Some(&2_u32.to_le_bytes()[..]));
        assert_eq!(body.get(8..12), Some(&0_u32.to_le_bytes()[..]));
        assert_eq!(body.get(12..16), Some(&99_u32.to_le_bytes()[..]));
    }

    /// The inventory arm's code is a FULL WORD. The typed model wrote `InventoryResult::as_int()`,
    /// a `u8`, so this body would have been 13 bytes instead of 16 and every byte after it — of
    /// which there are none, but the client still reads four — would have come from nowhere.
    #[test]
    fn the_inventory_arm_writes_a_full_word_not_a_byte() {
        // Arrange / Act: EQUIP_ERR_ITEM_NOT_FOUND is 22 (0x16).
        let (_, body) = command_result(
            0,
            AuctionAction::Started,
            CommandOutcome::Inventory {
                inventory_result: 22,
            },
        );

        // Assert
        assert_eq!(body.len(), 16, "4 words, not 3 words and a byte");
        assert_eq!(
            body.get(8..12),
            Some(&1_u32.to_le_bytes()[..]),
            "ERR_INVENTORY"
        );
        assert_eq!(body.get(12..16), Some(&22_u32.to_le_bytes()[..]));
    }

    /// The higher-bid arm is the longest form: guid, bid, increment after the three header words.
    #[test]
    fn the_higher_bid_arm_carries_a_guid_and_two_words() {
        // Arrange / Act
        let (_, body) = command_result(
            7,
            AuctionAction::BidPlaced,
            CommandOutcome::HigherBid {
                bidder: 0x0000_0000_0000_002A,
                bid: 500,
                out_bid: 25,
            },
        );

        // Assert
        assert_eq!(body.len(), 12 + 8 + 4 + 4);
        assert_eq!(
            body.get(8..12),
            Some(&5_u32.to_le_bytes()[..]),
            "ERR_HIGHER_BID"
        );
        assert_eq!(body.get(12..20), Some(&0x2A_u64.to_le_bytes()[..]));
        assert_eq!(body.get(20..24), Some(&500_u32.to_le_bytes()[..]));
        assert_eq!(body.get(24..28), Some(&25_u32.to_le_bytes()[..]));
    }

    /// Every other error is three words and nothing else, whatever the code — the reference's
    /// `default:` arm. `AUCTION_ERR_BID_OWN` is 10, and 10 is not a value the switch names.
    #[test]
    fn every_other_error_writes_no_tail_at_all() {
        // Arrange / Act
        for error in [2_u32, 3, 4, 7, 10, 13] {
            let (_, body) =
                command_result(0, AuctionAction::BidPlaced, CommandOutcome::Plain { error });

            // Assert
            assert_eq!(body.len(), 12, "error {error} must write no tail");
            assert_eq!(body.get(8..12), Some(&error.to_le_bytes()[..]));
        }
    }

    /// The bidder popup, byte for byte. Seven fields, 32 bytes — `(8 * 4)` is what the reference
    /// reserves and, this time, what it writes.
    #[test]
    fn the_bidder_notification_matches_the_reference_sequence() {
        // Arrange / Act: an outbid — a non-zero bid is what makes the client say "outbid".
        let (opcode, body) = bidder_notification(1, 7, 0x2A, 500, 25, 1234, -42);

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&1_u32.to_le_bytes()); // house id
        expected.extend_from_slice(&7_u32.to_le_bytes()); // auction id
        expected.extend_from_slice(&0x2A_u64.to_le_bytes()); // bidder
        expected.extend_from_slice(&500_u32.to_le_bytes()); // bid (0 would mean "won")
        expected.extend_from_slice(&25_u32.to_le_bytes()); // outbid
        expected.extend_from_slice(&1234_u32.to_le_bytes()); // item template
        expected.extend_from_slice(&(-42_i32).to_le_bytes()); // random property, SIGNED
        assert_eq!(opcode, SMSG_AUCTION_BIDDER_NOTIFICATION);
        assert_eq!(body, expected);
        assert_eq!(body.len(), 32);
    }

    /// The owner popup, byte for byte. Six fields, 28 bytes — `(7 * 4)`, and the guid is where the
    /// seventh word would be.
    #[test]
    fn the_owner_notification_matches_the_reference_sequence() {
        // Arrange / Act: sold — the reference sends a NULL bidder guid on a sale.
        let (opcode, body) = owner_notification(7, 500, 25, 0, 1234, 0);

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&7_u32.to_le_bytes());
        expected.extend_from_slice(&500_u32.to_le_bytes());
        expected.extend_from_slice(&25_u32.to_le_bytes());
        expected.extend_from_slice(&0_u64.to_le_bytes()); // ObjectGuid() — this is the "sold" tell
        expected.extend_from_slice(&1234_u32.to_le_bytes());
        expected.extend_from_slice(&0_u32.to_le_bytes());
        assert_eq!(opcode, SMSG_AUCTION_OWNER_NOTIFICATION);
        assert_eq!(body, expected);
        assert_eq!(body.len(), 28);
    }

    /// **Two rows, deliberately.** Each row is a fixed 64 bytes with two guids inside it, so a
    /// single-row page cannot tell a right row layout from one that mis-sizes a guid — the
    /// trailing total lands in the same place either way when there is nothing after the first
    /// row. With two, the second row's offset and the total's offset both move.
    #[test]
    fn a_list_page_is_a_count_then_fixed_rows_then_the_grand_total() {
        // Arrange / Act: 2 rows on this page out of 137 matches.
        let rows = [sample_row(11), sample_row(22)];
        let (opcode, body) = list_result(SMSG_AUCTION_LIST_RESULT, &rows, 137);

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&2_u32.to_le_bytes());
        expected.extend_from_slice(&sample_row_bytes(11));
        expected.extend_from_slice(&sample_row_bytes(22));
        expected.extend_from_slice(&137_u32.to_le_bytes());
        assert_eq!(opcode, SMSG_AUCTION_LIST_RESULT);
        assert_eq!(body, expected);
        assert_eq!(body.len(), 4 + 2 * AUCTION_ROW_BYTES + 4);
    }

    /// One row is exactly [`AUCTION_ROW_BYTES`]. Asserted rather than assumed, because the
    /// constant is what the capacity hint and the length assertions above are built on.
    #[test]
    fn one_auction_row_is_sixty_four_bytes() {
        // Arrange / Act
        let (_, body) = list_result(SMSG_AUCTION_OWNER_LIST_RESULT, &[sample_row(1)], 1);

        // Assert
        assert_eq!(AUCTION_ROW_BYTES, 64);
        assert_eq!(body.len(), 4 + AUCTION_ROW_BYTES + 4);
    }

    /// An empty page is eight bytes: a zero count and the total. The total is NOT the count — a
    /// search whose matches all fell off this page still reports them.
    #[test]
    fn an_empty_page_still_reports_the_grand_total() {
        // Arrange / Act
        let (opcode, body) = list_result(SMSG_AUCTION_BIDDER_LIST_RESULT, &[], 42);

        // Assert
        assert_eq!(opcode, SMSG_AUCTION_BIDDER_LIST_RESULT);
        assert_eq!(body, vec![0, 0, 0, 0, 42, 0, 0, 0]);
    }

    /// `bid` then `buyout` then `duration` — the order the reference READS, not the order it
    /// declares the three locals in (`uint32 etime, bid, buyout`). Reading by the declaration
    /// would put the duration first and swap two prices.
    #[test]
    fn a_sell_reads_bid_then_buyout_then_duration() {
        // Arrange: 10g opening, 25g buyout, 24 h.
        let mut body = Vec::new();
        body.extend_from_slice(&0x2A_u64.to_le_bytes());
        body.extend_from_slice(&0x0BAD_u64.to_le_bytes());
        body.extend_from_slice(&100_000_u32.to_le_bytes());
        body.extend_from_slice(&250_000_u32.to_le_bytes());
        body.extend_from_slice(&1440_u32.to_le_bytes());

        // Act
        let read = read_sell_item(&body).expect("28 bytes parse");

        // Assert
        assert_eq!(body.len(), 28);
        assert_eq!(
            read,
            SellItem {
                auctioneer: 0x2A,
                item: 0x0BAD,
                bid: 100_000,
                buyout: 250_000,
                duration: 1440,
            }
        );
        assert!(read_sell_item(short(&body, 27)).is_err());
    }

    /// A zero bid or a zero duration — both of which the reference REFUSES — still parses. The
    /// `!bid || !etime` test is the handler's cheat check, and moving it into the reader would
    /// make a refused listing indistinguishable from a corrupt frame.
    #[test]
    fn a_sell_with_a_zero_bid_or_duration_still_parses() {
        // Arrange / Act
        let body = vec![0_u8; 28];
        let read = read_sell_item(&body).expect("all-zero is a valid parse");

        // Assert
        assert_eq!(read.bid, 0);
        assert_eq!(read.duration, 0);
    }

    /// The two `{guid, u32}` requests are 12 bytes with the guid first.
    #[test]
    fn the_cancel_and_owner_list_requests_read_a_guid_then_a_word() {
        // Arrange
        let mut body = 0x2A_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&7_u32.to_le_bytes());

        // Act / Assert
        assert_eq!(read_remove_item(&body).expect("12 bytes"), (0x2A, 7));
        assert_eq!(read_list_owner_items(&body).expect("12 bytes"), (0x2A, 7));
        assert!(read_remove_item(short(&body, 11)).is_err());
    }

    /// The bid request adds a third field.
    #[test]
    fn a_bid_reads_the_auction_then_the_price() {
        // Arrange
        let mut body = 0x2A_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&7_u32.to_le_bytes());
        body.extend_from_slice(&500_u32.to_le_bytes());

        // Act / Assert
        assert_eq!(read_place_bid(&body).expect("16 bytes"), (0x2A, 7, 500));
        assert!(read_place_bid(short(&body, 15)).is_err());
    }

    /// The bidder-list request's trailing ids, with **two** of them so the loop's stride is
    /// pinned, and the body length matching its own count so the cross-check passes.
    #[test]
    fn the_bidder_list_request_reads_its_counted_tail() {
        // Arrange
        let mut body = 0x2A_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&50_u32.to_le_bytes());
        body.extend_from_slice(&2_u32.to_le_bytes());
        body.extend_from_slice(&11_u32.to_le_bytes());
        body.extend_from_slice(&22_u32.to_le_bytes());

        // Act
        let read = read_list_bidder_items(&body).expect("16 + 2 * 4 bytes parse");

        // Assert
        assert_eq!(body.len(), 24);
        assert_eq!(
            read,
            ListBidderItems {
                auctioneer: 0x2A,
                list_from: 50,
                outbid: vec![11, 22],
            }
        );
    }

    /// A count that disagrees with the body length yields NO ids and still parses — the
    /// reference's own `if (recv_data.size() != (16 + outbiddedCount * 4))` sets the count to zero
    /// and carries on rather than reading past the end or dropping the request.
    #[test]
    fn a_bidder_list_request_whose_count_lies_is_read_as_empty() {
        // Arrange: claims 9 ids, carries one.
        let mut body = 0x2A_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(&9_u32.to_le_bytes());
        body.extend_from_slice(&11_u32.to_le_bytes());

        // Act
        let read = read_list_bidder_items(&body).expect("the reference does not fail this");

        // Assert
        assert!(read.outbid.is_empty(), "a lying count reads as none");
        assert_eq!(read.auctioneer, 0x2A);
    }

    /// The header alone, with an honest zero count, is the common case — the client sends it every
    /// time it has no outbid auctions to ask about.
    #[test]
    fn a_bidder_list_request_with_no_ids_is_the_bare_header() {
        // Arrange
        let mut body = 0x2A_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(&0_u32.to_le_bytes());

        // Act / Assert
        assert_eq!(body.len(), 16);
        assert!(
            read_list_bidder_items(&body)
                .expect("16 bytes parse")
                .outbid
                .is_empty()
        );
        assert!(read_list_bidder_items(short(&body, 15)).is_err());
    }
}
