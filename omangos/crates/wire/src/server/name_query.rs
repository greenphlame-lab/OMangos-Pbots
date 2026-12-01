//! The three name/text query answers whose layouts are small enough to state in full: a
//! character's name row, an item's name row, and one page of a readable item's text.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_NAME_QUERY_RESPONSE` `0x51` | `u64` guid + name + realm + `u32` race + `u32` gender + `u32` class |
//! | `SMSG_PAGE_TEXT_QUERY_RESPONSE` `0x5B` | `u32` page id + text + `u32` next page |
//! | `SMSG_ITEM_NAME_QUERY_RESPONSE` `0x2C5` | `u32` item + name + `u32` inventory type |
//!
//! ## Race, gender and class are `u32`s that can legitimately be zero
//!
//! `SendNameQueryResponse` writes `response.race`, `response.gender` and `response.classid` — and
//! `CharacterNameQueryResponse`'s members default to `0`, which the DB callback leaves untouched
//! when the stored name is blank (`if (!response.name.empty())` guards the assignment). So a blank
//! row goes out as `NON_EXIST_CHARACTER` with three zeroes behind it.
//!
//! `0` is not a member of the client's `Race`, `Gender` or `Class` sets. The `wow_world_messages`
//! model types these three fields as those enums, so it cannot express the row the reference
//! actually sends — which is why this packet was hand-serialized in this port from the start, and
//! is one of the concrete cases behind the whole `crates/wire` fork.
//!
//! ## The realm name is a `uint8(0)`, not an empty string that happens to be one byte
//!
//! `if (response.realm.empty()) data << uint8(0); else data << response.realm;` — the two branches
//! produce the same single zero byte for an empty realm, but the reference writes the byte
//! explicitly rather than falling through the string writer. Same bytes; worth knowing when
//! reading the C++.
//!
//! ## The page chain terminates on a `next_page` of zero, and a missing page still answers
//!
//! `HandlePageTextQueryOpcode` loops `while (pageID)`, and a page the database does not have is
//! answered with the literal text `"Item page missing."` and a next-page of `0` — an answer, not a
//! silence. Every page in the chain is its own packet.
//!
//! upstream: classic/src/game/Entities/QueryHandler.cpp `WorldSession::SendNameQueryResponse`
//! (:36-54) and `HandlePageTextQueryOpcode` (:386-417); classic/src/game/Entities/ItemHandler.cpp
//! `WorldSession::HandleItemNameQueryOpcode` (:1053-1057); the `0` defaults are
//! classic/src/game/Server/WorldSession.h `CharacterNameQueryResponse` (:144).

use crate::ServerOpcode;
use crate::opcodes::{
    SMSG_ITEM_NAME_QUERY_RESPONSE, SMSG_NAME_QUERY_RESPONSE, SMSG_PAGE_TEXT_QUERY_RESPONSE,
};

/// The body a page the database does not hold is answered with, ahead of its zero next-page.
/// upstream: classic/src/game/Entities/QueryHandler.cpp:391 — `data << "Item page missing.";`
pub const PAGE_MISSING_TEXT: &str = "Item page missing.";

/// `SMSG_NAME_QUERY_RESPONSE` — one character's name row.
///
/// `race`, `gender` and `class_id` are plain `u32`s, and `0` is a real value the reference sends
/// for a blank name (see the module doc). The caller decides what name to send; this builder
/// writes what it is given.
///
/// The realm is empty for a character on this realm, which the client then fills in itself.
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp `WorldSession::SendNameQueryResponse`
/// (:39-52).
#[must_use]
pub fn name_query_response(
    guid: u64,
    name: &str,
    realm: &str,
    race: u32,
    gender: u32,
    class_id: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8 + name.len() + 1 + realm.len() + 1 + 12);
    body.extend_from_slice(&guid.to_le_bytes());
    body.extend_from_slice(name.as_bytes());
    body.push(0);
    body.extend_from_slice(realm.as_bytes());
    body.push(0);
    body.extend_from_slice(&race.to_le_bytes());
    body.extend_from_slice(&gender.to_le_bytes());
    body.extend_from_slice(&class_id.to_le_bytes());
    (SMSG_NAME_QUERY_RESPONSE, body)
}

/// `SMSG_ITEM_NAME_QUERY_RESPONSE` — one item's name and inventory slot.
///
/// upstream: classic/src/game/Entities/ItemHandler.cpp `WorldSession::HandleItemNameQueryOpcode`
/// (:1053-1057) — `data << uint32(pProto->ItemId); data << name;
/// data << uint32(pProto->InventoryType);`
#[must_use]
pub fn item_name_query_response(
    item: u32,
    name: &str,
    inventory_type: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + name.len() + 1 + 4);
    body.extend_from_slice(&item.to_le_bytes());
    body.extend_from_slice(name.as_bytes());
    body.push(0);
    body.extend_from_slice(&inventory_type.to_le_bytes());
    (SMSG_ITEM_NAME_QUERY_RESPONSE, body)
}

/// `SMSG_PAGE_TEXT_QUERY_RESPONSE` — one page of a readable item.
///
/// `next_page` of `0` ends the chain. A page the database does not hold is still answered — pass
/// [`PAGE_MISSING_TEXT`] with `next_page` `0`.
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp `HandlePageTextQueryOpcode` (:386-413).
#[must_use]
pub fn page_text_query_response(
    page_id: u32,
    text: &str,
    next_page: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + text.len() + 1 + 4);
    body.extend_from_slice(&page_id.to_le_bytes());
    body.extend_from_slice(text.as_bytes());
    body.push(0);
    body.extend_from_slice(&next_page.to_le_bytes());
    (SMSG_PAGE_TEXT_QUERY_RESPONSE, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYER: u64 = 0x0000_0000_0032_5F71;

    /// The name row, byte for byte, with an empty realm.
    ///
    /// Expected bytes written from `SendNameQueryResponse` (:39-52), not from this builder.
    #[test]
    fn the_name_row_is_guid_name_realm_then_three_words() {
        let (opcode, body) = name_query_response(PLAYER, "Thrall", "", 2, 0, 7);

        assert_eq!(u16::from(opcode), 0x0051);
        let mut want = PLAYER.to_le_bytes().to_vec();
        want.extend_from_slice(b"Thrall\0");
        want.push(0); // the empty realm's lone byte
        want.extend_from_slice(&2_u32.to_le_bytes()); // Orc
        want.extend_from_slice(&0_u32.to_le_bytes()); // male
        want.extend_from_slice(&7_u32.to_le_bytes()); // Shaman
        assert_eq!(body, want);
    }

    /// A blank row's three zeroes must reach the wire.
    ///
    /// `0` is not a member of the client's `Race`, `Gender` or `Class` sets, so a model that types
    /// these fields as those enums cannot produce this packet at all — which is one of the
    /// concrete reasons this crate exists. The test therefore asserts the zeroes rather than
    /// trusting that "nothing clamps them".
    ///
    /// upstream: classic/src/game/Server/WorldSession.h `CharacterNameQueryResponse` (:144), whose
    /// members default to `0` and are left untouched when the stored name is blank.
    #[test]
    fn a_blank_row_sends_three_zero_words() {
        let (_, body) = name_query_response(PLAYER, "<non-exist>", "", 0, 0, 0);
        let tail = body.len() - 12;
        assert_eq!(body.get(tail..), Some(&[0_u8; 12][..]), "race/gender/class");
    }

    /// A named realm replaces the lone zero byte with a real string, and the three words follow it
    /// unchanged.
    #[test]
    fn a_named_realm_lengthens_the_body_ahead_of_the_words() {
        let (_, empty) = name_query_response(PLAYER, "Thrall", "", 2, 0, 7);
        let (_, named) = name_query_response(PLAYER, "Thrall", "Kirin Tor", 2, 0, 7);
        assert_eq!(named.len(), empty.len() + "Kirin Tor".len());
        assert_eq!(named.get(named.len() - 12..), empty.get(empty.len() - 12..));
    }

    /// The item name row: entry, name, inventory type.
    ///
    /// upstream: classic/src/game/Entities/ItemHandler.cpp (:1054-1056).
    #[test]
    fn the_item_name_row_is_entry_name_then_inventory_type() {
        let (opcode, body) = item_name_query_response(12_640, "Lionheart Helm", 1);

        assert_eq!(u16::from(opcode), 0x02C5);
        let mut want = 12_640_u32.to_le_bytes().to_vec();
        want.extend_from_slice(b"Lionheart Helm\0");
        want.extend_from_slice(&1_u32.to_le_bytes()); // INVTYPE_HEAD
        assert_eq!(body, want);
    }

    /// A page names the NEXT page after its text; `0` ends the chain, and a missing page is still
    /// an answer.
    ///
    /// upstream: classic/src/game/Entities/QueryHandler.cpp (:387-412).
    #[test]
    fn a_page_carries_its_successor_after_the_text() {
        let (opcode, body) = page_text_query_response(2458, "Verdant Note", 2459);

        assert_eq!(u16::from(opcode), 0x005B);
        let mut want = 2458_u32.to_le_bytes().to_vec();
        want.extend_from_slice(b"Verdant Note\0");
        want.extend_from_slice(&2459_u32.to_le_bytes());
        assert_eq!(body, want);

        // The missing-page answer: the reference's own literal, then a zero successor.
        let (_, missing) = page_text_query_response(2458, PAGE_MISSING_TEXT, 0);
        assert_eq!(missing.get(missing.len() - 4..), Some(&[0_u8; 4][..]));
        assert!(
            missing
                .windows(PAGE_MISSING_TEXT.len())
                .any(|w| w == PAGE_MISSING_TEXT.as_bytes()),
            "a missing page is answered, not dropped",
        );
    }
}
