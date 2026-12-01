//! The vendor window's stock list, buy/sell/buyback/repair.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `SMSG_LIST_INVENTORY` `0x019F` | out | `u64` vendor + `u8` count + `count` × 7 `u32` + a trailing `u8` **iff count is 0** |
//! | `CMSG_SELL_ITEM` `0x01A0` | in | `u64` vendor + `u64` item + `u8` count |
//! | `SMSG_SELL_ITEM` `0x01A1` | out | `u64` vendor + `u64` item + a `u32` **iff param > 0** + `u8` error |
//! | `CMSG_BUY_ITEM` `0x01A2` | in | `u64` vendor + `u32` item + `u8` count + a discarded `u8` |
//! | `CMSG_BUY_ITEM_IN_SLOT` `0x01A3` | in | `u64` vendor + `u32` item + `u64` bag + `u8` bag slot + `u8` count |
//! | `SMSG_BUY_ITEM` `0x01A4` | out | `u64` vendor + `u32` vendor slot (1-based) + `u32` remaining stock + `u32` bought |
//! | `SMSG_BUY_FAILED` `0x01A5` | out | `u64` vendor + `u32` item + a `u32` **iff param > 0** + `u8` error |
//! | `CMSG_BUYBACK_ITEM` `0x0290` | in | `u64` vendor + `u32` slot (69-80) |
//! | `CMSG_REPAIR_ITEM` `0x02A8` | in | `u64` npc + `u64` item (empty guid = repair everything) |
//!
//! ## The buyback slot was a closed enum over an open field
//!
//! `HandleBuybackItem` (classic/src/game/Entities/ItemHandler.cpp:600-606; vmangos
//! Handlers/ItemHandler.cpp does the same) reads the slot as a plain, unvalidated `uint32` and
//! only range-checks it later, inside `GetItemFromBuyBackSlot`. The typed crate modelled it as a
//! 13-variant `BuybackSlot` enum (69..=81) that fails to parse **the entire packet** on any other
//! value — where the reference would simply carry on and resolve no item. A legitimate client only
//! ever offers 69..=80 (`BUYBACK_SLOT_START`/`_END`), so this is latent, not an observed failure:
//! it bites a client that sends something else, not a stock one. [`read_buyback_item`] reads the
//! field as the `u32` it is.
//!
//! ## `SMSG_SELL_ITEM` / `SMSG_BUY_FAILED`'s conditional `param`
//!
//! `Player::SendSellError`/`SendBuyError` only append the `param` `u32` when the caller passes a
//! nonzero one, and every call site in the reference passes `0` — so the tail has never actually
//! ridden the wire. Implemented anyway, because the reference's own signature carries it and a
//! future caller (a plugin, a GM command) may not stay silent forever.
//!
//! ## The empty list was a byte short
//!
//! `SendListInventory` appends an error byte whenever the final count is zero, and it does so on
//! **both** paths out of the function:
//!
//! ```text
//! if (!vItems && !tItems)                  // no vendor rows at all
//! {
//!     data << ObjectGuid(vendorguid);
//!     data << uint8(0);                    // count==0, next will be error code
//!     data << uint8(0);                    // "Vendor has no inventory"
//! }
//! ...
//! if (count == 0)                          // or every row filtered out
//! {
//!     data << uint8(0);                    // "Vendor has no inventory"
//! }
//! ```
//!
//! The typed crate models the packet as `guid + u8 count + items[count]` and has nowhere to put
//! that byte, so an empty list went out nine bytes long where the reference sends ten and the
//! client never got its "Vendor has no inventory" line.
//!
//! The second path is the reachable one. `count` is what survives the per-player filters —
//! `AllowableClass` on a bind-on-pickup item, `AllowableRace`, a reputation rank the player has not
//! earned, an unmet `conditionId` — so a vendor with a full stock table still sends an empty list
//! to a player none of it is for. It is not a broken-data case.
//!
//! ## The item block
//!
//! Seven `u32`s, in this order, and the crate's field names for three of them are wrong (the first
//! is the 1-based row index, not a stack count; the last is the per-click buy count, not
//! durability), which is worth restating because the names travel into call sites:
//!
//! ```text
//! uint32(count)                                       // 1-based index within THIS list
//! uint32(itemId)
//! uint32(pProto->DisplayInfoID)
//! uint32(maxcount <= 0 ? 0xFFFFFFFF : currentCount)   // 0xFFFFFFFF = unlimited
//! uint32(price)                                       // floor(BuyPrice * discountMod)
//! uint32(pProto->MaxDurability)
//! uint32(pProto->BuyCount)                            // items delivered per click
//! ```
//!
//! upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::SendListInventory`
//! (:729-805).

use std::io;

use crate::opcodes::{
    SMSG_BUY_FAILED, SMSG_BUY_ITEM, SMSG_LIST_INVENTORY, SMSG_SELL_ITEM, ServerOpcode,
};
use crate::primitives::{read_u8, read_u32_le, read_u64_le};

/// One row of the vendor window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VendorItem {
    /// `itemId` — the template entry.
    pub item: u32,
    /// `pProto->DisplayInfoID`.
    pub display_id: u32,
    /// Remaining stock, or [`UNLIMITED_STOCK`] for a row with no `maxcount`.
    pub stock: u32,
    /// `floor(BuyPrice * discountMod)` — the reputation discount is already applied.
    pub price: u32,
    /// `pProto->MaxDurability`.
    pub max_durability: u32,
    /// `pProto->BuyCount` — how many items one click delivers.
    pub buy_count: u32,
}

/// The stock value for a row the vendor never runs out of (`maxcount <= 0`).
///
/// upstream: `crItem->maxcount <= 0 ? 0xFFFFFFFF : GetVendorItemCurrentCount(crItem)`.
pub const UNLIMITED_STOCK: u32 = 0xFFFF_FFFF;

/// `SMSG_LIST_INVENTORY` — the vendor's stock, as this player may see it.
///
/// `items` is the list **after** the per-player filters; an empty slice is a normal outcome, not
/// an error, and produces the reference's ten-byte "no inventory" form.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::SendListInventory`.
#[must_use]
pub fn list_inventory(vendor: u64, items: &[VendorItem]) -> (ServerOpcode, Vec<u8>) {
    let count = u8::try_from(items.len()).unwrap_or(u8::MAX);
    let mut body = Vec::with_capacity(9 + items.len() * 28 + 1);
    body.extend_from_slice(&vendor.to_le_bytes());
    body.push(count);
    for (index, item) in items.iter().enumerate().take(usize::from(count)) {
        // The first field is the 1-based index within this list, NOT the item's stack size.
        let row = u32::try_from(index).unwrap_or(0).saturating_add(1);
        for field in [
            row,
            item.item,
            item.display_id,
            item.stock,
            item.price,
            item.max_durability,
            item.buy_count,
        ] {
            body.extend_from_slice(&field.to_le_bytes());
        }
    }
    if count == 0 {
        // `data << uint8(0); // "Vendor has no inventory"` — appended on BOTH of the reference's
        // count==0 paths, and the field the typed crate had nowhere to put.
        body.push(0);
    }
    (SMSG_LIST_INVENTORY, body)
}

/// `SellResult` — `SMSG_SELL_ITEM`'s error code. upstream: classic/src/game/Entities/Item.h:126-133.
pub mod sell_result {
    /// `SELL_ERR_CANT_FIND_ITEM`.
    pub const CANT_FIND_ITEM: u8 = 1;
    /// `SELL_ERR_CANT_SELL_ITEM` — the merchant doesn't buy that item.
    pub const CANT_SELL_ITEM: u8 = 2;
    /// `SELL_ERR_CANT_FIND_VENDOR` — the merchant doesn't like you (or isn't there).
    pub const CANT_FIND_VENDOR: u8 = 3;
    /// `SELL_ERR_YOU_DONT_OWN_THAT_ITEM`.
    pub const YOU_DONT_OWN_THAT_ITEM: u8 = 4;
    /// `SELL_ERR_UNK` — "nothing appears...".
    pub const UNK: u8 = 5;
    /// `SELL_ERR_ONLY_EMPTY_BAG`.
    pub const ONLY_EMPTY_BAG: u8 = 6;
}

/// `BuyResult` — `SMSG_BUY_FAILED`'s error code. Note the gaps at 3, 6, 9 and 10 — a closed enum
/// over this field would have to invent names for them.
/// upstream: classic/src/game/Entities/Item.h:113-123.
pub mod buy_result {
    /// `BUY_ERR_CANT_FIND_ITEM`.
    pub const CANT_FIND_ITEM: u8 = 0;
    /// `BUY_ERR_ITEM_ALREADY_SOLD` — a limited-stock row ran dry.
    pub const ITEM_ALREADY_SOLD: u8 = 1;
    /// `BUY_ERR_NOT_ENOUGHT_MONEY`.
    pub const NOT_ENOUGH_MONEY: u8 = 2;
    /// `BUY_ERR_SELLER_DONT_LIKE_YOU`.
    pub const SELLER_DONT_LIKE_YOU: u8 = 4;
    /// `BUY_ERR_DISTANCE_TOO_FAR`.
    pub const DISTANCE_TOO_FAR: u8 = 5;
    /// `BUY_ERR_ITEM_SOLD_OUT`.
    pub const ITEM_SOLD_OUT: u8 = 7;
    /// `BUY_ERR_CANT_CARRY_MORE`.
    pub const CANT_CARRY_MORE: u8 = 8;
    /// `BUY_ERR_RANK_REQUIRE` — an honor-ranked item below the player's highest-ever rank.
    pub const RANK_REQUIRE: u8 = 11;
    /// `BUY_ERR_REPUTATION_REQUIRE`.
    pub const REPUTATION_REQUIRE: u8 = 12;
}

/// `SMSG_SELL_ITEM` — the sell-side reply. A successful sale is silent; this is only ever an
/// error. `param` rides as a `u32` tail iff nonzero — see the module doc.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendSellError` (:11134-11144).
#[must_use]
pub fn sell_item_result(vendor: u64, item: u64, error: u8, param: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(21);
    body.extend_from_slice(&vendor.to_le_bytes());
    body.extend_from_slice(&item.to_le_bytes());
    if param > 0 {
        body.extend_from_slice(&param.to_le_bytes());
    }
    body.push(error);
    (SMSG_SELL_ITEM, body)
}

/// `SMSG_BUY_FAILED` — the buy-side error reply. `param` rides as a `u32` tail iff nonzero — see
/// the module doc.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendBuyError` (:11122-11132).
#[must_use]
pub fn buy_failed(vendor: u64, item: u32, error: u8, param: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(17);
    body.extend_from_slice(&vendor.to_le_bytes());
    body.extend_from_slice(&item.to_le_bytes());
    if param > 0 {
        body.extend_from_slice(&param.to_le_bytes());
    }
    body.push(error);
    (SMSG_BUY_FAILED, body)
}

/// `SMSG_BUY_ITEM` — the buy-side success confirmation. `vendor_slot` is 1-based (the row's index
/// within the vendor's own list, `vendorslot + 1`); `amount_for_sale` is
/// [`UNLIMITED_STOCK`] for an unlimited row.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::BuyItemFromVendor` (:17681-17686).
#[must_use]
pub fn buy_item_result(
    vendor: u64,
    vendor_slot: u32,
    amount_for_sale: u32,
    amount_bought: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(20);
    body.extend_from_slice(&vendor.to_le_bytes());
    body.extend_from_slice(&vendor_slot.to_le_bytes());
    body.extend_from_slice(&amount_for_sale.to_le_bytes());
    body.extend_from_slice(&amount_bought.to_le_bytes());
    (SMSG_BUY_ITEM, body)
}

/// A parsed `CMSG_SELL_ITEM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SellItem {
    /// The vendor's guid.
    pub vendor: u64,
    /// The item stack's guid.
    pub item: u64,
    /// `0` means "sell the whole stack" — the client's own auto-sell shorthand, not an absence.
    pub count: u8,
}

/// Parses a `CMSG_SELL_ITEM` body.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleSellItemOpcode`
/// (:474-480) — `recv_data >> vendorGuid; recv_data >> itemGuid; recv_data >> _count;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 17 bytes it must carry.
pub fn read_sell_item(body: &[u8]) -> io::Result<SellItem> {
    let mut cursor = body;
    Ok(SellItem {
        vendor: read_u64_le(&mut cursor)?,
        item: read_u64_le(&mut cursor)?,
        count: read_u8(&mut cursor)?,
    })
}

/// A parsed `CMSG_BUY_ITEM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuyItem {
    /// The vendor's guid.
    pub vendor: u64,
    /// The item template entry.
    pub item: u32,
    /// Clicks to buy; each delivers the template's `BuyCount`.
    pub count: u8,
}

/// Parses a `CMSG_BUY_ITEM` body. The trailing `u8` the reference reads is annotated "hardcoded 1u
/// inside TBC client" and never read back — consumed to keep the reader aligned, never
/// interpreted.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleBuyItemOpcode`
/// (:680-690) — `recv_data >> vendorGuid >> item >> count >> unk1;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 14 bytes it must carry.
pub fn read_buy_item(body: &[u8]) -> io::Result<BuyItem> {
    let mut cursor = body;
    let vendor = read_u64_le(&mut cursor)?;
    let item = read_u32_le(&mut cursor)?;
    let count = read_u8(&mut cursor)?;
    let _unk1 = read_u8(&mut cursor)?;
    Ok(BuyItem {
        vendor,
        item,
        count,
    })
}

/// A parsed `CMSG_BUY_ITEM_IN_SLOT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuyItemInSlot {
    /// The vendor's guid.
    pub vendor: u64,
    /// The item template entry.
    pub item: u32,
    /// The destination bag's guid — the player's own guid names the backpack.
    pub bag: u64,
    /// The destination slot within `bag`.
    pub bag_slot: u8,
    /// Clicks to buy; each delivers the template's `BuyCount`.
    pub count: u8,
}

/// Parses a `CMSG_BUY_ITEM_IN_SLOT` body.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp
/// `WorldSession::HandleBuyItemInSlotOpcode` (:643-651) — `recv_data >> vendorGuid >> item >>
/// bagGuid >> bagslot >> count;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 22 bytes it must carry.
pub fn read_buy_item_in_slot(body: &[u8]) -> io::Result<BuyItemInSlot> {
    let mut cursor = body;
    Ok(BuyItemInSlot {
        vendor: read_u64_le(&mut cursor)?,
        item: read_u32_le(&mut cursor)?,
        bag: read_u64_le(&mut cursor)?,
        bag_slot: read_u8(&mut cursor)?,
        count: read_u8(&mut cursor)?,
    })
}

/// Parses a `CMSG_BUYBACK_ITEM` body: the vendor guid, then the raw buyback window slot
/// (69-80 — `BUYBACK_SLOT_START..BUYBACK_SLOT_END`), unvalidated.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleBuybackItem`
/// (:600-606) — `recv_data >> vendorGuid >> slot;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 12 bytes it must carry.
pub fn read_buyback_item(body: &[u8]) -> io::Result<(u64, u32)> {
    let mut cursor = body;
    Ok((read_u64_le(&mut cursor)?, read_u32_le(&mut cursor)?))
}

/// Parses a `CMSG_REPAIR_ITEM` body: the repairing npc's guid, then the item to repair — an empty
/// (all-zero) guid means "repair everything worn and carried".
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleRepairItemOpcode`
/// (:987-994) — `recv_data >> npcGuid >> itemGuid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 16 bytes it must carry.
pub fn read_repair_item(body: &[u8]) -> io::Result<(u64, u64)> {
    let mut cursor = body;
    Ok((read_u64_le(&mut cursor)?, read_u64_le(&mut cursor)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(entry: u32) -> VendorItem {
        VendorItem {
            item: entry,
            display_id: 1,
            stock: UNLIMITED_STOCK,
            price: 100,
            max_durability: 55,
            buy_count: 1,
        }
    }

    /// The bug: an empty list is ten bytes, and the tenth is the "Vendor has no inventory" code.
    ///
    /// RED BEFORE THE FIX: the typed crate wrote `guid + u8(0)` and stopped, so the client was
    /// handed nine bytes and never got the message. This is reachable with a perfectly good stock
    /// table — `count` is what survives the per-player class/race/reputation/condition filters.
    #[test]
    fn an_empty_vendor_list_carries_the_error_byte() {
        // Arrange / Act
        let (opcode, body) = list_inventory(0xF130_0000_0001_2345, &[]);

        // Assert
        assert_eq!(opcode, SMSG_LIST_INVENTORY);
        assert_eq!(body.len(), 10, "8 guid + 1 count + 1 error code");
        assert_eq!(body.get(8), Some(&0), "count");
        assert_eq!(body.get(9), Some(&0), "\"Vendor has no inventory\"");
    }

    /// And a non-empty list does NOT carry it — appending it unconditionally would desync every
    /// vendor window instead of only the empty ones.
    #[test]
    fn a_stocked_vendor_list_has_no_error_byte() {
        // Arrange / Act
        let (_, body) = list_inventory(1, &[item(4540), item(159)]);

        // Assert
        assert_eq!(
            body.len(),
            9 + 2 * 28,
            "no trailing byte when something is for sale"
        );
        assert_eq!(body.get(8), Some(&2), "count");
    }

    /// The row index is 1-based and per-list, not the item's stack size — the field the typed
    /// crate names `item_stack_count`.
    #[test]
    fn the_first_field_of_each_row_is_its_one_based_index() {
        // Arrange / Act
        let (_, body) = list_inventory(1, &[item(4540), item(159), item(2589)]);

        // Assert
        for (nth, expected) in [(0_usize, 1_u32), (1, 2), (2, 3)] {
            let at = 9 + nth * 28;
            assert_eq!(
                body.get(at..at + 4),
                Some(&expected.to_le_bytes()[..]),
                "row {nth} carries index {expected}",
            );
        }
    }

    /// Seven `u32`s per row, in the reference's order. Pinned field by field because the crate's
    /// names for three of them are wrong, so "it matched the struct" proves nothing.
    #[test]
    fn a_row_is_seven_u32s_in_the_reference_order() {
        // Arrange
        let row = VendorItem {
            item: 4540,
            display_id: 6768,
            stock: UNLIMITED_STOCK,
            price: 27,
            max_durability: 0,
            buy_count: 5,
        };

        // Act
        let (_, body) = list_inventory(1, &[row]);

        // Assert
        let fields: Vec<u32> = body
            .get(9..9 + 28)
            .expect("one row follows the header")
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect();
        assert_eq!(fields, vec![1, 4540, 6768, UNLIMITED_STOCK, 27, 0, 5]);
    }

    /// The common case: no call site ever passes a nonzero `param`, so the reply is 17 bytes —
    /// two guids and the error code, no tail.
    #[test]
    fn a_sell_error_with_no_param_carries_no_tail() {
        // Arrange / Act
        let (opcode, body) = sell_item_result(
            0xF130_0000_0001_2345,
            0xF140_0000_0007_89AB,
            sell_result::CANT_SELL_ITEM,
            0,
        );

        // Assert
        assert_eq!(opcode, SMSG_SELL_ITEM);
        assert_eq!(body.len(), 17, "vendor(8) + item(8) + error(1)");
        assert_eq!(
            body.get(0..8),
            Some(&0xF130_0000_0001_2345_u64.to_le_bytes()[..])
        );
        assert_eq!(
            body.get(8..16),
            Some(&0xF140_0000_0007_89AB_u64.to_le_bytes()[..])
        );
        assert_eq!(body.get(16), Some(&sell_result::CANT_SELL_ITEM));
    }

    /// A nonzero `param` does ride, even though the reference never triggers it today — the
    /// reference's own signature carries it, so this port should not refuse to send it.
    #[test]
    fn a_sell_error_with_a_param_carries_the_tail() {
        // Arrange / Act
        let (_, body) = sell_item_result(1, 2, sell_result::CANT_FIND_ITEM, 99);

        // Assert
        assert_eq!(body.len(), 21, "vendor(8) + item(8) + param(4) + error(1)");
        assert_eq!(body.get(16..20), Some(&99_u32.to_le_bytes()[..]));
        assert_eq!(body.get(20), Some(&sell_result::CANT_FIND_ITEM));
    }

    /// `SMSG_BUY_FAILED` follows the same conditional-tail shape, over a `u32` item entry instead
    /// of an item guid.
    #[test]
    fn a_buy_failure_follows_the_same_conditional_tail() {
        // Arrange / Act
        let (opcode, no_param) = buy_failed(1, 4540, buy_result::NOT_ENOUGH_MONEY, 0);
        let (_, with_param) = buy_failed(1, 4540, buy_result::NOT_ENOUGH_MONEY, 7);

        // Assert
        assert_eq!(opcode, SMSG_BUY_FAILED);
        assert_eq!(no_param.len(), 13, "vendor(8) + item(4) + error(1)");
        assert_eq!(with_param.len(), 17, "+ param(4)");
        assert_eq!(no_param.get(12), Some(&buy_result::NOT_ENOUGH_MONEY));
    }

    /// `SMSG_BUY_ITEM`'s fixed four fields, in the reference's order — vendor slot is 1-based.
    #[test]
    fn a_buy_success_is_four_fields_in_order() {
        // Arrange / Act
        let (opcode, body) = buy_item_result(0xF130_0000_0001_2345, 3, UNLIMITED_STOCK, 5);

        // Assert
        assert_eq!(opcode, SMSG_BUY_ITEM);
        assert_eq!(body.len(), 20);
        assert_eq!(
            body.get(0..8),
            Some(&0xF130_0000_0001_2345_u64.to_le_bytes()[..])
        );
        assert_eq!(body.get(8..12), Some(&3_u32.to_le_bytes()[..]));
        assert_eq!(body.get(12..16), Some(&UNLIMITED_STOCK.to_le_bytes()[..]));
        assert_eq!(body.get(16..20), Some(&5_u32.to_le_bytes()[..]));
    }

    /// The sell request's field order: vendor guid, then the item guid, then the click count —
    /// where `0` means "sell the whole stack", not "sell nothing".
    #[test]
    fn a_sell_item_body_reads_vendor_then_item_then_count() {
        // Arrange
        let mut body = 0xDEAD_BEEF_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&0xF00D_u64.to_le_bytes());
        body.push(0);

        // Act / Assert
        assert_eq!(
            read_sell_item(&body).expect("17 bytes is a complete request"),
            SellItem {
                vendor: 0xDEAD_BEEF,
                item: 0xF00D,
                count: 0
            }
        );
        assert!(
            read_sell_item(body.get(..16).expect("16 of 17 bytes")).is_err(),
            "missing the count byte"
        );
    }

    /// `CMSG_BUY_ITEM`'s trailing byte is read and discarded, not rejected — a well-formed 14-byte
    /// body still parses.
    #[test]
    fn a_buy_item_body_reads_and_discards_its_trailing_byte() {
        // Arrange
        let mut body = 1_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&4540_u32.to_le_bytes());
        body.push(2); // count
        body.push(1); // unk1, hardcoded 1u client-side, discarded here too

        // Act / Assert
        assert_eq!(
            read_buy_item(&body).expect("14 bytes is a complete request"),
            BuyItem {
                vendor: 1,
                item: 4540,
                count: 2
            }
        );
    }

    /// `CMSG_BUY_ITEM_IN_SLOT` carries a second guid (the destination bag) between the item and
    /// the two trailing bytes — the field a transposition would most easily swap with the vendor.
    #[test]
    fn a_buy_item_in_slot_body_reads_in_order() {
        // Arrange
        let mut body = 1_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&4540_u32.to_le_bytes());
        body.extend_from_slice(&2_u64.to_le_bytes());
        body.push(3); // bag_slot
        body.push(4); // count

        // Act / Assert
        assert_eq!(
            read_buy_item_in_slot(&body).expect("22 bytes is a complete request"),
            BuyItemInSlot {
                vendor: 1,
                item: 4540,
                bag: 2,
                bag_slot: 3,
                count: 4
            }
        );
    }

    /// `CMSG_BUYBACK_ITEM` is the vendor guid then the raw window slot — unvalidated here, exactly
    /// as the reference reads it before its own range check.
    #[test]
    fn a_buyback_item_body_reads_vendor_then_slot() {
        // Arrange
        let mut body = 9_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&72_u32.to_le_bytes());

        // Act / Assert
        assert_eq!(read_buyback_item(&body).expect("12 bytes parses"), (9, 72));
    }

    /// `CMSG_REPAIR_ITEM` is two guids in order — the second all-zero means "repair everything".
    #[test]
    fn a_repair_item_body_reads_npc_then_item() {
        // Arrange
        let mut body = 5_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&0_u64.to_le_bytes());

        // Act / Assert
        assert_eq!(read_repair_item(&body).expect("16 bytes parses"), (5, 0));
    }
}
