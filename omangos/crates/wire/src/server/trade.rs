//! The player-to-player trade family: the ten client verbs and the full window snapshot.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_INITIATE_TRADE` `0x116` | in | `u64` target guid |
//! | `CMSG_BEGIN_TRADE` `0x117` | in | nothing |
//! | `CMSG_BUSY_TRADE` `0x118` | in | nothing |
//! | `CMSG_IGNORE_TRADE` `0x119` | in | nothing |
//! | `CMSG_ACCEPT_TRADE` `0x11A` | in | `u32` (read and discarded) |
//! | `CMSG_UNACCEPT_TRADE` `0x11B` | in | nothing |
//! | `CMSG_CANCEL_TRADE` `0x11C` | in | nothing |
//! | `CMSG_SET_TRADE_ITEM` `0x11D` | in | `u8` trade slot + `u8` bag + `u8` slot |
//! | `CMSG_CLEAR_TRADE_ITEM` `0x11E` | in | `u8` trade slot |
//! | `CMSG_SET_TRADE_GOLD` `0x11F` | in | `u32` copper |
//! | `SMSG_TRADE_STATUS` `0x120` | out | `u32` status + a tail on three of them |
//! | `SMSG_TRADE_STATUS_EXTENDED` `0x121` | out | `u8` side + `u32` x2 slot count + `u32` gold + `u32` enchant spell + 7 x (`u8` index + 60-byte item block) |
//!
//! ## `SMSG_TRADE_STATUS` is one word, and three statuses out of twenty-three add a tail
//!
//! `WorldSession::SendTradeStatus` writes `uint32(info.Status)` and then `switch`es on it:
//!
//! ```text
//! TRADE_STATUS_BEGIN_TRADE  -> ObjectGuid traderGuid
//! TRADE_STATUS_CLOSE_WINDOW -> uint32 InventoryResult + uint8 isTargetError + uint32 itemLimitCategoryId
//! TRADE_STATUS_WRONG_REALM  -> uint8 slot
//! default                   -> nothing
//! ```
//!
//! The status is a plain `uint32` the reference never validates, and the run it comes from has a
//! **hole at 13** (`SharedDefines.h:1934` — a bare `// 13?`). It also carries `TRADE_STATUS_BUSY_2
//! = 5` alongside `TRADE_STATUS_BUSY = 0`. So the tail is chosen by the *value*, and the value set
//! is neither contiguous nor closed: builders are named per status here, and the raw word rides
//! out unjudged.
//!
//! `WRONG_REALM` is a cross-realm-battleground status this port cannot reach (one realm), so it
//! gets no builder rather than an untested one.
//!
//! ## The 444-byte body was already right
//!
//! `WorldSession::SendUpdateTrade` reserves `WorldPacket data(SMSG_TRADE_STATUS_EXTENDED, (100));
//! // guess size` — a hundred bytes, explicitly a guess. Transcribing the real writes gives a
//! 17-byte header plus seven 61-byte slot records (1-byte index + a 60-byte item block, present or
//! all-zero): `17 + 7*61 = 444`. That is exactly what the typed crate already declared for this
//! packet — the crate had the real number, and the reserve hint was just smaller than the body it
//! sits in front of, which upstream does routinely (`WorldPacket`'s constructor argument sizes the
//! initial allocation, not the final write count). No divergence here, only the byte-for-byte
//! transcription this migration always does.
//!
//! ## The item block, field by field
//!
//! Eleven `u32`s and two raw (unpacked) 8-byte guids, in this exact order — mixing up the two
//! guids' position relative to the surrounding `u32`s is the easy mistake:
//!
//! ```text
//! uint32(entry) uint32(displayId) uint32(count) uint32(wrapped)
//! ObjectGuid(giftCreator) uint32(enchantId) ObjectGuid(creator)
//! uint32(charges) uint32(suffixFactor) uint32(randomPropertyId) uint32(lockId)
//! uint32(maxDurability) uint32(durability)
//! ```
//!
//! `charges` is `uint32(item->GetSpellCharges())` — an explicit cast of a *signed* count to
//! `uint32` on the wire, so a partly-spent expendable's negative charge count rides as its bit
//! pattern (`-20` on the wire is `0xFFFFFFEC`), never clamped to zero.
//!
//! upstream: classic/src/game/Trade/TradeHandler.cpp `WorldSession::SendUpdateTrade` (:69-113).

use std::io;

use crate::opcodes::{SMSG_TRADE_STATUS, SMSG_TRADE_STATUS_EXTENDED, ServerOpcode};
use crate::primitives::{read_u8, read_u32_le, read_u64_le};

/// `TRADE_SLOT_COUNT` — seven trade slots per side (six tradeable, one non-traded/enchant target).
/// upstream: classic/src/game/Entities/Player.h `enum TradeSlots` (:631).
pub const TRADE_SLOT_COUNT: usize = 7;

/// One trade slot's item block — eleven `u32`s and two raw guids, always written in this order
/// whether the slot is populated or not (an empty slot is fifteen zero `u32`s on the wire; this
/// crate models that as `None` rather than a zeroed `Some`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TradeSlotItem {
    /// `Item::GetProto()->ItemId`.
    pub entry: u32,
    /// `Item::GetProto()->DisplayInfoID`.
    pub display_id: u32,
    /// `Item::GetCount()` — stack size.
    pub count: u32,
    /// `true` when `ITEM_DYNFLAG_WRAPPED` is set: the window hides stats and shows the
    /// gift-creator name instead.
    pub wrapped: bool,
    /// `ITEM_FIELD_GIFTCREATOR` — raw 8-byte guid, unpacked.
    pub gift_creator: u64,
    /// The permanent-slot enchant id (`0` = none).
    pub perm_enchant: u32,
    /// `ITEM_FIELD_CREATOR` — raw 8-byte guid, unpacked.
    pub creator: u64,
    /// `Item::GetSpellCharges()`, written through an explicit `uint32` cast — a negative count
    /// rides as its bit pattern, never clamped.
    pub charges: u32,
    /// `Item::GetItemSuffixFactor()`.
    pub suffix_factor: u32,
    /// `Item::GetItemRandomPropertyId()`.
    pub random_property_id: u32,
    /// `Item::GetProto()->LockID`.
    pub lock_id: u32,
    /// `ITEM_FIELD_MAXDURABILITY`.
    pub max_durability: u32,
    /// `ITEM_FIELD_DURABILITY`.
    pub durability: u32,
}

impl TradeSlotItem {
    fn push(self, body: &mut Vec<u8>) {
        body.extend_from_slice(&self.entry.to_le_bytes());
        body.extend_from_slice(&self.display_id.to_le_bytes());
        body.extend_from_slice(&self.count.to_le_bytes());
        body.extend_from_slice(&u32::from(self.wrapped).to_le_bytes());
        body.extend_from_slice(&self.gift_creator.to_le_bytes());
        body.extend_from_slice(&self.perm_enchant.to_le_bytes());
        body.extend_from_slice(&self.creator.to_le_bytes());
        body.extend_from_slice(&self.charges.to_le_bytes());
        body.extend_from_slice(&self.suffix_factor.to_le_bytes());
        body.extend_from_slice(&self.random_property_id.to_le_bytes());
        body.extend_from_slice(&self.lock_id.to_le_bytes());
        body.extend_from_slice(&self.max_durability.to_le_bytes());
        body.extend_from_slice(&self.durability.to_le_bytes());
    }
}

/// `TRADE_STATUS_BUSY` — the target is already trading.
/// upstream: classic/src/game/Globals/SharedDefines.h:1921.
pub const STATUS_BUSY: u32 = 0;
/// `TRADE_STATUS_BEGIN_TRADE` — carries the initiator's guid.
/// upstream: classic/src/game/Globals/SharedDefines.h:1922.
pub const STATUS_BEGIN_TRADE: u32 = 1;
/// `TRADE_STATUS_OPEN_WINDOW`. upstream: SharedDefines.h:1923.
pub const STATUS_OPEN_WINDOW: u32 = 2;
/// `TRADE_STATUS_TRADE_CANCELED`. upstream: SharedDefines.h:1924.
pub const STATUS_TRADE_CANCELED: u32 = 3;
/// `TRADE_STATUS_TRADE_ACCEPT`. upstream: SharedDefines.h:1925.
pub const STATUS_TRADE_ACCEPT: u32 = 4;
/// `TRADE_STATUS_BUSY_2` — a second busy code, distinct from [`STATUS_BUSY`].
/// upstream: SharedDefines.h:1926.
pub const STATUS_BUSY_2: u32 = 5;
/// `TRADE_STATUS_NO_TARGET`. upstream: SharedDefines.h:1927.
pub const STATUS_NO_TARGET: u32 = 6;
/// `TRADE_STATUS_BACK_TO_TRADE`. upstream: SharedDefines.h:1928.
pub const STATUS_BACK_TO_TRADE: u32 = 7;
/// `TRADE_STATUS_TRADE_COMPLETE`. upstream: SharedDefines.h:1929.
pub const STATUS_TRADE_COMPLETE: u32 = 8;
/// `TRADE_STATUS_TRADE_REJECTED`. upstream: SharedDefines.h:1930.
pub const STATUS_TRADE_REJECTED: u32 = 9;
/// `TRADE_STATUS_TARGET_TO_FAR` — upstream's own spelling. upstream: SharedDefines.h:1931.
pub const STATUS_TARGET_TO_FAR: u32 = 10;
/// `TRADE_STATUS_WRONG_FACTION`. upstream: SharedDefines.h:1932.
pub const STATUS_WRONG_FACTION: u32 = 11;
/// `TRADE_STATUS_CLOSE_WINDOW` — carries an inventory result. upstream: SharedDefines.h:1933.
pub const STATUS_CLOSE_WINDOW: u32 = 12;
// 13 is a hole in the reference's own run (`// 13?`, SharedDefines.h:1934).
/// `TRADE_STATUS_IGNORE_YOU`. upstream: SharedDefines.h:1935.
pub const STATUS_IGNORE_YOU: u32 = 14;
/// `TRADE_STATUS_YOU_STUNNED`. upstream: SharedDefines.h:1936.
pub const STATUS_YOU_STUNNED: u32 = 15;
/// `TRADE_STATUS_TARGET_STUNNED`. upstream: SharedDefines.h:1937.
pub const STATUS_TARGET_STUNNED: u32 = 16;
/// `TRADE_STATUS_YOU_DEAD`. upstream: SharedDefines.h:1938.
pub const STATUS_YOU_DEAD: u32 = 17;
/// `TRADE_STATUS_TARGET_DEAD`. upstream: SharedDefines.h:1939.
pub const STATUS_TARGET_DEAD: u32 = 18;
/// `TRADE_STATUS_YOU_LOGOUT`. upstream: SharedDefines.h:1940.
pub const STATUS_YOU_LOGOUT: u32 = 19;
/// `TRADE_STATUS_TARGET_LOGOUT`. upstream: SharedDefines.h:1941.
pub const STATUS_TARGET_LOGOUT: u32 = 20;

/// `SMSG_TRADE_STATUS` for the twenty statuses that carry NO tail — the `default: break;` arm.
///
/// The status rides as a plain `uint32`; nothing validates it, and the tail-bearing three have
/// their own builders below so a caller cannot reach them through this one by accident.
///
/// upstream: classic/src/game/Trade/TradeHandler.cpp `WorldSession::SendTradeStatus` (:32-56).
#[must_use]
pub fn trade_status(status: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_TRADE_STATUS, status.to_le_bytes().to_vec())
}

/// `SMSG_TRADE_STATUS` with `TRADE_STATUS_BEGIN_TRADE`: the status word, then the INITIATOR's full
/// guid (`CGTradeInfo::m_tradingPlayer`).
///
/// upstream: classic/src/game/Trade/TradeHandler.cpp (:39-41).
#[must_use]
pub fn trade_status_begin(trader: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&STATUS_BEGIN_TRADE.to_le_bytes());
    body.extend_from_slice(&trader.to_le_bytes());
    (SMSG_TRADE_STATUS, body)
}

/// `SMSG_TRADE_STATUS` with `TRADE_STATUS_CLOSE_WINDOW`: the status word, the `InventoryResult`,
/// a ONE-BYTE "this is the target's error, not yours" flag, and the item-limit category.
///
/// The middle field is `uint8`, not a word — the reference's own comment lists the four inventory
/// results it is meaningful for. `item_limit_category` is `ItemLimitCategory.dbc`, which 1.12 has
/// no entries for; the reference sends `0` and the client ignores it.
///
/// upstream: classic/src/game/Trade/TradeHandler.cpp (:42-46).
#[must_use]
pub fn trade_status_close_window(
    inventory_result: u32,
    is_target_error: bool,
    item_limit_category: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(13);
    body.extend_from_slice(&STATUS_CLOSE_WINDOW.to_le_bytes());
    body.extend_from_slice(&inventory_result.to_le_bytes());
    body.push(u8::from(is_target_error));
    body.extend_from_slice(&item_limit_category.to_le_bytes());
    (SMSG_TRADE_STATUS, body)
}

/// `SMSG_TRADE_STATUS_EXTENDED` — the full snapshot of one side of the window.
///
/// `their_window` is upstream's `trader_state`: `true` sends the *partner's* offer (what
/// `TradeData::Update(true)` pushes whenever the partner's offer changes), `false` sends the
/// caller's own (used so a caster sees the enchant spell land on their own non-traded slot).
///
/// upstream: classic/src/game/Trade/TradeHandler.cpp `WorldSession::SendUpdateTrade` (:69-113).
#[must_use]
pub fn trade_status_extended(
    their_window: bool,
    gold: u32,
    enchant_spell_id: u32,
    slots: &[Option<TradeSlotItem>; TRADE_SLOT_COUNT],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(17 + TRADE_SLOT_COUNT * 61);
    let slot_count = u32::try_from(TRADE_SLOT_COUNT).unwrap_or(0);
    body.push(u8::from(their_window));
    body.extend_from_slice(&slot_count.to_le_bytes());
    body.extend_from_slice(&slot_count.to_le_bytes());
    body.extend_from_slice(&gold.to_le_bytes());
    body.extend_from_slice(&enchant_spell_id.to_le_bytes());
    for (index, slot) in slots.iter().enumerate() {
        // `TRADE_SLOT_COUNT` is 7, always in range for a `u8`.
        #[expect(clippy::cast_possible_truncation)]
        body.push(index as u8);
        slot.unwrap_or_default().push(&mut body);
    }
    (SMSG_TRADE_STATUS_EXTENDED, body)
}

/// Parses `CMSG_INITIATE_TRADE`'s body: the guid of the player being invited.
///
/// upstream: `WorldSession::HandleInitiateTradeOpcode` (:565-567) — `ObjectGuid otherGuid;
/// recvPacket >> otherGuid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_initiate_trade(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// `CMSG_ACCEPT_TRADE`'s body: one `u32` the reference reads and never looks at again.
///
/// upstream: `WorldSession::HandleAcceptTradeOpcode` (:241-243) —
/// `recvPacket.read_skip<uint32>();`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the four bytes it must carry.
pub fn read_accept_trade(body: &[u8]) -> io::Result<()> {
    read_u32_le(&mut &body[..])?;
    Ok(())
}

/// A parsed `CMSG_SET_TRADE_ITEM`: which trade slot, and the inventory position to place there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetTradeItem {
    /// The trade-window slot (0..[`TRADE_SLOT_COUNT`)) receiving the item.
    pub trade_slot: u8,
    /// Source bag.
    pub bag: u8,
    /// Source slot.
    pub slot: u8,
}

/// Parses `CMSG_SET_TRADE_ITEM`'s body: `u8 tradeSlot, u8 bag, u8 slot`.
///
/// upstream: `WorldSession::HandleSetTradeItemOpcode` (:415-424) — `recvPacket >> tradeSlot;
/// recvPacket >> bag; recvPacket >> slot;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the three bytes it must carry.
pub fn read_set_trade_item(body: &[u8]) -> io::Result<SetTradeItem> {
    let mut cursor = body;
    Ok(SetTradeItem {
        trade_slot: read_u8(&mut cursor)?,
        bag: read_u8(&mut cursor)?,
        slot: read_u8(&mut cursor)?,
    })
}

/// Parses `CMSG_CLEAR_TRADE_ITEM`'s body: `u8 tradeSlot`.
///
/// upstream: `WorldSession::HandleClearTradeItemOpcode` (:709-711) — `recvPacket >> tradeSlot;`
///
/// # Errors
/// Returns the underlying I/O error if the body is empty.
pub fn read_clear_trade_item(body: &[u8]) -> io::Result<u8> {
    read_u8(&mut &body[..])
}

/// Parses `CMSG_SET_TRADE_GOLD`'s body: `u32 gold` (copper).
///
/// upstream: `WorldSession::HandleSetTradeGoldOpcode` (:652-656) — `recvPacket >> gold;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the four bytes it must carry.
pub fn read_set_trade_gold(body: &[u8]) -> io::Result<u32> {
    read_u32_le(&mut &body[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tail-less status is the word and nothing else — four bytes, whatever the value.
    ///
    /// The reserve is `WorldPacket data(SMSG_TRADE_STATUS, 13)`, sized for the LONGEST tail; the
    /// twenty statuses that hit `default: break;` send four bytes.
    ///
    /// upstream: classic/src/game/Trade/TradeHandler.cpp `WorldSession::SendTradeStatus` (:34-52).
    #[test]
    fn a_tail_less_status_is_four_bytes() {
        let (opcode, body) = trade_status(STATUS_TRADE_CANCELED);
        assert_eq!(u16::from(opcode), 0x0120);
        assert_eq!(body, 3_u32.to_le_bytes().to_vec());

        // The status is unjudged: a value the reference's own run does not name still rides out.
        // 13 is the hole in `TradeStatus` (`// 13?`, SharedDefines.h:1934).
        assert_eq!(trade_status(13).1, 13_u32.to_le_bytes().to_vec());
    }

    /// The status numbers, transcribed a second time from `SharedDefines.h:1919-1944`.
    ///
    /// The run is NOT contiguous — 13 is missing — and it carries two busy codes, so an
    /// off-by-one anywhere past 12 silently renames a status.
    #[test]
    fn the_status_constants_match_the_reference_run_hole_included() {
        assert_eq!(
            [
                STATUS_BUSY,
                STATUS_BEGIN_TRADE,
                STATUS_OPEN_WINDOW,
                STATUS_TRADE_CANCELED,
                STATUS_TRADE_ACCEPT,
                STATUS_BUSY_2,
                STATUS_NO_TARGET,
                STATUS_BACK_TO_TRADE,
                STATUS_TRADE_COMPLETE,
                STATUS_TRADE_REJECTED,
                STATUS_TARGET_TO_FAR,
                STATUS_WRONG_FACTION,
                STATUS_CLOSE_WINDOW,
            ],
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
        );
        assert_eq!(
            [
                STATUS_IGNORE_YOU,
                STATUS_YOU_STUNNED,
                STATUS_TARGET_STUNNED,
                STATUS_YOU_DEAD,
                STATUS_TARGET_DEAD,
                STATUS_YOU_LOGOUT,
                STATUS_TARGET_LOGOUT,
            ],
            [14, 15, 16, 17, 18, 19, 20],
            "the run resumes at 14, not 13",
        );
    }

    /// `BEGIN_TRADE` appends the initiator's FULL guid after the status word.
    ///
    /// upstream: classic/src/game/Trade/TradeHandler.cpp (:39-41).
    #[test]
    fn begin_trade_appends_the_initiators_full_guid() {
        let (opcode, body) = trade_status_begin(0xF130_0004_5C00_1A2B);
        assert_eq!(u16::from(opcode), 0x0120);
        let mut want = 1_u32.to_le_bytes().to_vec();
        want.extend_from_slice(&0xF130_0004_5C00_1A2B_u64.to_le_bytes());
        assert_eq!(body, want);
        assert_eq!(body.len(), 12);
    }

    /// `CLOSE_WINDOW`'s middle field is ONE byte between two words.
    ///
    /// A widened flag would push the item-limit category three bytes late and make the body 16
    /// where the reference reserves 13 — the reserve here IS the real size, unusually.
    ///
    /// upstream: classic/src/game/Trade/TradeHandler.cpp (:42-46).
    #[test]
    fn close_window_puts_one_byte_between_its_two_words() {
        // EQUIP_ERR_NOT_ENOUGH_MONEY, reported as the target's error.
        let (opcode, body) = trade_status_close_window(31, true, 0);

        assert_eq!(u16::from(opcode), 0x0120);
        let mut want = 12_u32.to_le_bytes().to_vec();
        want.extend_from_slice(&31_u32.to_le_bytes());
        want.push(1);
        want.extend_from_slice(&0_u32.to_le_bytes());
        assert_eq!(body, want);
        assert_eq!(body.len(), 13, "the reserve, for once, is the body size");
        assert_eq!(trade_status_close_window(31, false, 0).1.get(8), Some(&0));
    }

    /// A fully populated slot, in exact field order — the eleven `u32`s and two raw guids.
    #[test]
    fn a_populated_slot_writes_thirteen_fields_in_order() {
        // Arrange
        let slot = TradeSlotItem {
            entry: 4242,
            display_id: 777,
            count: 3,
            wrapped: true,
            gift_creator: 0x1111_1111_1111_1111,
            perm_enchant: 2564,
            creator: 0x2222_2222_2222_2222,
            charges: 0xFFFF_FFEC, // -20, the bit pattern a spent expendable carries
            suffix_factor: 5,
            random_property_id: 711,
            lock_id: 9,
            max_durability: 50,
            durability: 40,
        };
        let mut slots: [Option<TradeSlotItem>; TRADE_SLOT_COUNT] = [None; TRADE_SLOT_COUNT];
        slots[1] = Some(slot);

        // Act
        let (opcode, body) = trade_status_extended(true, 1234, 0, &slots);

        // Assert
        assert_eq!(opcode, SMSG_TRADE_STATUS_EXTENDED);
        assert_eq!(body.len(), 17 + TRADE_SLOT_COUNT * 61, "444 bytes total");
        // Header: side, count, count, gold, enchant spell.
        assert_eq!(body.first(), Some(&1));
        assert_eq!(body.get(1..5), Some(&7_u32.to_le_bytes()[..]));
        assert_eq!(body.get(5..9), Some(&7_u32.to_le_bytes()[..]));
        assert_eq!(body.get(9..13), Some(&1234_u32.to_le_bytes()[..]));
        assert_eq!(body.get(13..17), Some(&0_u32.to_le_bytes()[..]));
        // Slot 0 is empty: index byte 0, then 60 zero bytes.
        assert_eq!(body.get(17), Some(&0));
        assert_eq!(body.get(18..78), Some(&[0_u8; 60][..]));
        // Slot 1: index byte 1, then the field block in order.
        let s1 = 78;
        assert_eq!(body.get(s1), Some(&1));
        assert_eq!(body.get(s1 + 1..s1 + 5), Some(&4242_u32.to_le_bytes()[..]));
        assert_eq!(body.get(s1 + 5..s1 + 9), Some(&777_u32.to_le_bytes()[..]));
        assert_eq!(body.get(s1 + 9..s1 + 13), Some(&3_u32.to_le_bytes()[..]));
        assert_eq!(body.get(s1 + 13..s1 + 17), Some(&1_u32.to_le_bytes()[..]));
        assert_eq!(
            body.get(s1 + 17..s1 + 25),
            Some(&0x1111_1111_1111_1111_u64.to_le_bytes()[..]),
            "gift creator guid rides right after the wrapped flag"
        );
        assert_eq!(
            body.get(s1 + 25..s1 + 29),
            Some(&2564_u32.to_le_bytes()[..])
        );
        assert_eq!(
            body.get(s1 + 29..s1 + 37),
            Some(&0x2222_2222_2222_2222_u64.to_le_bytes()[..]),
            "creator guid rides right after the enchant id"
        );
        assert_eq!(
            body.get(s1 + 37..s1 + 41),
            Some(&0xFFFF_FFEC_u32.to_le_bytes()[..]),
            "the negative charge count rides as its raw bit pattern"
        );
        assert_eq!(body.get(s1 + 41..s1 + 45), Some(&5_u32.to_le_bytes()[..]));
        assert_eq!(body.get(s1 + 45..s1 + 49), Some(&711_u32.to_le_bytes()[..]));
        assert_eq!(body.get(s1 + 49..s1 + 53), Some(&9_u32.to_le_bytes()[..]));
        assert_eq!(body.get(s1 + 53..s1 + 57), Some(&50_u32.to_le_bytes()[..]));
        assert_eq!(body.get(s1 + 57..s1 + 61), Some(&40_u32.to_le_bytes()[..]));
    }

    /// The 444-byte total holds regardless of which slots are populated — the reserve hint (100)
    /// in the reference is just smaller than the real body, not a second candidate length.
    #[test]
    fn the_body_is_always_444_bytes() {
        let slots: [Option<TradeSlotItem>; TRADE_SLOT_COUNT] = [None; TRADE_SLOT_COUNT];
        let (_, body) = trade_status_extended(false, 0, 0, &slots);
        assert_eq!(body.len(), 444);
    }

    #[test]
    fn initiate_trade_reads_the_target_guid() {
        let body = 0xF130_0000_0001_2345_u64.to_le_bytes();
        assert_eq!(
            read_initiate_trade(&body).expect("8 bytes is a full guid"),
            0xF130_0000_0001_2345
        );
    }

    #[test]
    fn accept_trade_reads_and_discards_the_u32() {
        assert!(read_accept_trade(&1_u32.to_le_bytes()).is_ok());
        assert!(
            read_accept_trade(&[0, 0]).is_err(),
            "too short to hold a u32"
        );
    }

    #[test]
    fn set_trade_item_reads_slot_bag_slot_in_order() {
        assert_eq!(
            read_set_trade_item(&[2, 0, 23]).expect("3 bytes parses"),
            SetTradeItem {
                trade_slot: 2,
                bag: 0,
                slot: 23
            }
        );
    }

    #[test]
    fn clear_trade_item_reads_one_byte() {
        assert_eq!(read_clear_trade_item(&[5]).expect("1 byte parses"), 5);
    }

    #[test]
    fn set_trade_gold_reads_one_u32() {
        assert_eq!(
            read_set_trade_gold(&123_456_u32.to_le_bytes()).expect("4 bytes parses"),
            123_456
        );
    }

    /// benilla reads our extended snapshot back — an independently written parser over the same
    /// reference.
    #[test]
    fn benilla_reads_our_trade_status_extended() {
        // Arrange
        let mut slots: [Option<TradeSlotItem>; TRADE_SLOT_COUNT] = [None; TRADE_SLOT_COUNT];
        slots[3] = Some(TradeSlotItem {
            entry: 111,
            display_id: 222,
            count: 1,
            wrapped: false,
            gift_creator: 0,
            perm_enchant: 0,
            creator: 0,
            charges: 0,
            suffix_factor: 0,
            random_property_id: 0,
            lock_id: 0,
            max_durability: 100,
            durability: 80,
        });
        let (opcode, body) = trade_status_extended(true, 500, 42, &slots);

        // Act
        let parsed = crate::messages::parse_server(opcode.get(), &body)
            .expect("the extended snapshot parses");

        // Assert
        match parsed {
            crate::messages::ServerPacket::TradeStatusExtended { state } => {
                assert!(state.their_window);
                assert_eq!(state.gold, 500);
                assert_eq!(state.enchant_spell_id, 42);
                let item = state.slots[3].expect("slot 3 was populated");
                assert_eq!(item.entry, 111);
                assert_eq!(item.display_id, 222);
                assert_eq!(item.max_durability, 100);
                assert_eq!(item.durability, 80);
                assert!(state.slots[0].is_none());
            }
            other => panic!("expected TradeStatusExtended, got {}", other.name()),
        }
    }

    /// Our readers parse the bodies benilla's client-side builders emit.
    #[test]
    fn our_readers_parse_what_a_client_writes() {
        assert_eq!(
            read_initiate_trade(&crate::messages::initiate_trade(0xABCD)).expect("parses"),
            0xABCD
        );
        assert!(read_accept_trade(&crate::messages::accept_trade()).is_ok());
        assert_eq!(
            read_set_trade_item(&crate::messages::set_trade_item(2, 0, 23)).expect("parses"),
            SetTradeItem {
                trade_slot: 2,
                bag: 0,
                slot: 23
            }
        );
        assert_eq!(
            read_clear_trade_item(&crate::messages::clear_trade_item(5)).expect("parses"),
            5
        );
        assert_eq!(
            read_set_trade_gold(&crate::messages::set_trade_gold(0x0001_E240)).expect("parses"),
            0x0001_E240
        );
    }
}
