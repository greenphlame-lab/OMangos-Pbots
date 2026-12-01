//! The bank family: opening the window, buying a bag slot, and the two right-click item moves.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_BANKER_ACTIVATE` `0x1B7` | in | `u64` banker guid |
//! | `SMSG_SHOW_BANK` `0x1B8` | out | `u64` banker guid |
//! | `CMSG_BUY_BANK_SLOT` `0x1B9` | in | `u64` banker guid |
//! | `SMSG_BUY_BANK_SLOT_RESULT` `0x1BA` | out | `u32` result code |
//! | `CMSG_AUTOSTORE_BANK_ITEM` `0x282` | in | `u8` srcbag + `u8` srcslot |
//! | `CMSG_AUTOBANK_ITEM` `0x283` | in | `u8` srcbag + `u8` srcslot |
//!
//! The vault contents themselves ride the ordinary player descriptor (bank slots and bag slots are
//! just more inventory positions) — this family only opens the window, prices the next bag slot,
//! and moves one item across the bank/bags boundary. `HandleBuyBankSlotOpcode`'s slot INDEX is
//! never on the wire at all: the server buys `GetBankBagSlotCount() + 1` itself, and the client's
//! only job is displaying the next price from `BankBagSlotPrices.dbc`.

use std::io;

use crate::opcodes::{SMSG_BUY_BANK_SLOT_RESULT, SMSG_SHOW_BANK, ServerOpcode};
use crate::primitives::{read_u8, read_u64_le};

/// `SMSG_BUY_BANK_SLOT_RESULT`'s `u32` reason. upstream: classic/src/game/Entities/Player.h
/// (`BankBagSlotResults`, :99-104).
pub mod bank_slot_result {
    /// `ERR_BANKSLOT_FAILED_TOO_MANY`. upstream: Player.h:100.
    pub const FAILED_TOO_MANY: u32 = 0;
    /// `ERR_BANKSLOT_INSUFFICIENT_FUNDS`. upstream: Player.h:101.
    pub const INSUFFICIENT_FUNDS: u32 = 1;
    /// `ERR_BANKSLOT_NOTBANKER`. Not reachable from `HandleBuyBankSlotOpcode` today (its
    /// `CheckBanker` failure just returns with no packet at all), but it is part of the reference
    /// enum and named here for completeness. upstream: Player.h:102.
    pub const NOTBANKER: u32 = 2;
    /// `ERR_BANKSLOT_OK`. upstream: Player.h:103.
    pub const OK: u32 = 3;
}

/// `SMSG_SHOW_BANK` — opens the bank window at `banker`. Also sent unprompted for the
/// `GOSSIP_OPTION_BANKER` gossip option, so a handler must not assume it only ever answers a
/// client's own [`read_banker_activate`].
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::SendShowBank` (:83-88) —
/// `WorldPacket data(SMSG_SHOW_BANK, 8); data << ObjectGuid(guid);`
#[must_use]
pub fn show_bank(banker: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_SHOW_BANK, banker.to_le_bytes().to_vec())
}

/// `SMSG_BUY_BANK_SLOT_RESULT` — sent only on FAILURE; a successful buy is silent (visible only as
/// the `PLAYER_BYTES_2` bank-bag-count byte advancing plus the coinage drop, both via
/// `UPDATE_OBJECT`). `result` is one of the [`bank_slot_result`] codes.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleBuyBankSlotOpcode`
/// (:908-930) — `WorldPacket data(SMSG_BUY_BANK_SLOT_RESULT, 4); data << uint32(result);`
#[must_use]
pub fn buy_bank_slot_result(result: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_BUY_BANK_SLOT_RESULT, result.to_le_bytes().to_vec())
}

/// Parses `CMSG_BANKER_ACTIVATE`'s body: the banker guid the client right-clicked.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp
/// `WorldSession::HandleBankerActivateOpcode` (:69-81) — `ObjectGuid guid; recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_banker_activate(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// Parses `CMSG_BUY_BANK_SLOT`'s body: the banker guid. The slot index is never on the wire — the
/// handler buys `GetBankBagSlotCount() + 1` itself.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp
/// `WorldSession::HandleBuyBankSlotOpcode` (:887-892) — `ObjectGuid guid; recvPacket >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_buy_bank_slot(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// A parsed source item position: which bag, which slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BankItemMove {
    /// The source bag (`255`/`NULL_BAG` for the player's own backpack).
    pub bag: u8,
    /// The source slot within that bag.
    pub slot: u8,
}

fn read_bank_item_move(body: &[u8]) -> io::Result<BankItemMove> {
    let mut cursor = body;
    Ok(BankItemMove {
        bag: read_u8(&mut cursor)?,
        slot: read_u8(&mut cursor)?,
    })
}

/// Parses `CMSG_AUTOBANK_ITEM`'s body: `u8 srcbag, u8 srcslot`. Deposit-only — moves a
/// non-bank-position item into the bank.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleAutoBankItemOpcode`
/// (:933-938) — `uint8 srcbag, srcslot; recvPacket >> srcbag >> srcslot;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the two bytes it must carry.
pub fn read_autobank_item(body: &[u8]) -> io::Result<BankItemMove> {
    read_bank_item_move(body)
}

/// Parses `CMSG_AUTOSTORE_BANK_ITEM`'s body: `u8 srcbag, u8 srcslot`. Direction-tolerant — the
/// handler withdraws to the bags when `srcbag`/`srcslot` name a bank position, else deposits;
/// the same opcode drives both halves of the client's right-click auto-move while the bank window
/// is open.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp
/// `WorldSession::HandleAutoStoreBankItemOpcode` (:966-971) — `uint8 srcbag, srcslot; recvPacket >>
/// srcbag >> srcslot;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the two bytes it must carry.
pub fn read_autostore_bank_item(body: &[u8]) -> io::Result<BankItemMove> {
    read_bank_item_move(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `SMSG_SHOW_BANK` is a bare little-endian guid, 8 bytes.
    #[test]
    fn show_bank_is_one_little_endian_guid() {
        // Arrange / Act
        let (opcode, body) = show_bank(0xF130_0000_0001_2345);

        // Assert
        assert_eq!(opcode, SMSG_SHOW_BANK);
        assert_eq!(body.len(), 8);
        assert_eq!(body, 0xF130_0000_0001_2345_u64.to_le_bytes());
    }

    /// `SMSG_BUY_BANK_SLOT_RESULT` is a bare little-endian `u32`, 4 bytes — the reserve hint (`4`)
    /// happens to equal the real size here, unlike some other families.
    #[test]
    fn buy_bank_slot_result_is_one_u32() {
        // Arrange / Act
        let (opcode, body) = buy_bank_slot_result(bank_slot_result::INSUFFICIENT_FUNDS);

        // Assert
        assert_eq!(opcode, SMSG_BUY_BANK_SLOT_RESULT);
        assert_eq!(body.len(), 4);
        assert_eq!(body, 1_u32.to_le_bytes());
    }

    /// The three reachable result codes are the values `Player.h`'s `BankBagSlotResults` enum
    /// declares them as — pinned because a mistyped constant here changes which client string
    /// appears on a refused purchase.
    #[test]
    fn the_result_codes_match_the_reference_enum() {
        assert_eq!(bank_slot_result::FAILED_TOO_MANY, 0);
        assert_eq!(bank_slot_result::INSUFFICIENT_FUNDS, 1);
        assert_eq!(bank_slot_result::NOTBANKER, 2);
        assert_eq!(bank_slot_result::OK, 3);
    }

    /// `CMSG_BANKER_ACTIVATE` and `CMSG_BUY_BANK_SLOT` both read a single little-endian guid and
    /// nothing else.
    #[test]
    fn banker_activate_and_buy_bank_slot_read_one_guid() {
        // Arrange
        let body = 0x0000_00F1_DEAD_BEEF_u64.to_le_bytes();

        // Act / Assert
        assert_eq!(
            read_banker_activate(&body).expect("8 bytes is a full guid"),
            0x0000_00F1_DEAD_BEEF
        );
        assert_eq!(
            read_buy_bank_slot(&body).expect("8 bytes is a full guid"),
            0x0000_00F1_DEAD_BEEF
        );
    }

    /// `CMSG_AUTOBANK_ITEM` / `CMSG_AUTOSTORE_BANK_ITEM` both read `bag` then `slot`, one byte
    /// each — and nothing more, unlike the four-byte `CMSG_AUTOSTORE_BAG_ITEM` sibling opcode.
    #[test]
    fn the_item_moves_read_bag_then_slot() {
        // Arrange / Act / Assert
        assert_eq!(
            read_autobank_item(&[255, 23]).expect("2 bytes is a full body"),
            BankItemMove { bag: 255, slot: 23 }
        );
        assert_eq!(
            read_autostore_bank_item(&[72, 5]).expect("2 bytes is a full body"),
            BankItemMove { bag: 72, slot: 5 }
        );
    }

    /// A truncated body is refused, not read as a partial guid or a zero slot.
    #[test]
    fn truncated_bodies_are_refused() {
        assert!(read_banker_activate(&[1, 2, 3]).is_err());
        assert!(read_buy_bank_slot(&[1, 2, 3]).is_err());
        assert!(read_autobank_item(&[1]).is_err());
        assert!(read_autostore_bank_item(&[1]).is_err());
    }

    /// benilla reads our two outbound packets back — an independently written parser over the
    /// same reference.
    #[test]
    fn benilla_reads_our_outbound_packets() {
        // Arrange
        let (show_opcode, show_body) = show_bank(0xABCD);
        let (result_opcode, result_body) = buy_bank_slot_result(bank_slot_result::OK);

        // Act
        let show_parsed = crate::messages::parse_server(show_opcode.get(), &show_body)
            .expect("the show-bank packet parses");
        let result_parsed = crate::messages::parse_server(result_opcode.get(), &result_body)
            .expect("the result packet parses");

        // Assert
        match show_parsed {
            crate::messages::ServerPacket::ShowBank { banker } => assert_eq!(banker, 0xABCD),
            other => panic!("expected ShowBank, got {}", other.name()),
        }
        match result_parsed {
            crate::messages::ServerPacket::BuyBankSlotResult { result } => {
                assert_eq!(result, bank_slot_result::OK);
            }
            other => panic!("expected BuyBankSlotResult, got {}", other.name()),
        }
    }

    /// Our readers parse the bodies benilla's client-side builders emit for the two guid-only
    /// client sends.
    #[test]
    fn our_readers_parse_what_a_client_writes() {
        // Arrange
        let guid = 0xF130_0000_0001_2345_u64;
        let activate_body = crate::messages::banker_activate(guid);
        let buy_body = crate::messages::buy_bank_slot(guid);

        // Act / Assert
        assert_eq!(
            read_banker_activate(&activate_body).expect("a full guid body parses"),
            guid
        );
        assert_eq!(
            read_buy_bank_slot(&buy_body).expect("a full guid body parses"),
            guid
        );
    }

    /// Our readers parse the bodies benilla's client-side builders emit for the two item-move
    /// client sends.
    #[test]
    fn our_item_move_readers_parse_what_a_client_writes() {
        // Arrange
        let autobank_body = crate::messages::autobank_item(23, 4);
        let autostore_body = crate::messages::autostore_bank_item(72, 9);

        // Act / Assert
        assert_eq!(
            read_autobank_item(&autobank_body).expect("2 bytes parses"),
            BankItemMove { bag: 23, slot: 4 }
        );
        assert_eq!(
            read_autostore_bank_item(&autostore_body).expect("2 bytes parses"),
            BankItemMove { bag: 72, slot: 9 }
        );
    }

    /// The opcode numbers themselves, cross-witnessed against the reference header.
    #[test]
    fn the_opcode_numbers_match_the_reference() {
        assert_eq!(crate::opcodes::CMSG_BANKER_ACTIVATE, 0x01B7);
        assert_eq!(SMSG_SHOW_BANK, 0x01B8);
        assert_eq!(crate::opcodes::CMSG_BUY_BANK_SLOT, 0x01B9);
        assert_eq!(SMSG_BUY_BANK_SLOT_RESULT, 0x01BA);
        assert_eq!(crate::opcodes::CMSG_AUTOSTORE_BANK_ITEM, 0x0282);
        assert_eq!(crate::opcodes::CMSG_AUTOBANK_ITEM, 0x0283);
    }
}
