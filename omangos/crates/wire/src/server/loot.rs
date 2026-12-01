//! The group-loot roll: the roll window's lines, its result, and the client's vote.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `SMSG_LOOT_RESPONSE` `0x160` | out | see [`loot_response`] and [`loot_error`] |
//! | `SMSG_LOOT_START_ROLL` `0x2A1` | out | `u64` corpse + `u32` slot + `u32` item + `u32` suffix + `u32` property + `u32` timeout + `u8` vote mask |
//! | `SMSG_LOOT_ROLL` `0x2A2` | out | `u64` corpse + `u32` slot + `u64` roller + `u32` item + `u32` suffix + `u32` property + `u8` number + `u8` type + `u8` **0** |
//! | `SMSG_LOOT_ROLL_WON` `0x29F` | out | `u64` corpse + `u32` slot + `u32` item + `u32` suffix + `u32` property + `u64` winner + `u8` number + `u8` type |
//! | `SMSG_LOOT_ALL_PASSED` `0x29E` | out | `u64` corpse + `u32` slot + `u32` item + `u32` suffix + `u32` property |
//! | `CMSG_LOOT_ROLL` `0x2A0` | in | `u64` corpse + `u32` slot + `u8` vote |
//! | `CMSG_AUTOSTORE_LOOT_ITEM` `0x108` | in | `u8` loot slot |
//! | `CMSG_LOOT_MONEY` `0x15E` | in | empty |
//! | `CMSG_LOOT_RELEASE` `0x15F` | in | `u64` loot-owner guid |
//! | `SMSG_LOOT_RELEASE_RESPONSE` `0x161` | out | `u64` guid + a constant `1` |
//! | `SMSG_LOOT_REMOVED` `0x162` | out | `u8` slot |
//! | `SMSG_LOOT_MONEY_NOTIFY` `0x163` | out | `u32` copper |
//! | `SMSG_LOOT_CLEAR_MONEY` `0x165` | out | empty |
//! | `SMSG_ITEM_PUSH_RESULT` `0x166` | out | see [`item_push_result`] |
//! | `CMSG_LOOT_MASTER_GIVE` `0x2A3` | in | `u64` loot + `u8` slot + `u64` receiver |
//! | `SMSG_LOOT_MASTER_LIST` `0x2A4` | out | `u8` count + that many `u64` guids |
//!
//! ## `SMSG_LOOT_START_ROLL`'s vote mask is per recipient
//!
//! `GroupLootRoll::SendStartRoll` builds ONE body, records the offset of its trailing byte
//! (`size_t voteMaskPos = data.wpos(); data << uint8(0);`), and then re-patches that byte per
//! roller — `data.put<uint8>(voteMaskPos, uint8(mask))` — before each `SendPacket`, because
//! `NEED_BEFORE_GREED` withdraws the Need button from a player who cannot use the item. The same
//! twenty-nine bytes therefore go out with a **different last byte** to different members of the
//! same group, which is why [`loot_start_roll`] takes the mask as an argument rather than reading
//! it off the roll.
//!
//! ## `SMSG_LOOT_RESPONSE` is two packets under one opcode
//!
//! The window (`Loot::ShowContentTo` + `Loot::GetLootContentFor`) is guid, client loot type, gold,
//! a **back-patched** item count, and that many rows. `Player::SendLootError` sends the same
//! opcode as **ten** bytes — guid, a literal `uint8(0)` where the window puts its loot type, and
//! an error code — with no gold, no count and no rows. They are [`loot_response`] and
//! [`loot_error`] here: two builders, because they are two packets, and a ten-byte body is not a
//! truncated window.
//!
//! Note that `SMSG_LOOT_ROLL` puts the roller's guid **second**, right after the slot, while
//! `SMSG_LOOT_ROLL_WON` puts the winner's guid **after** the whole item block. The two are not the
//! same layout with a different opcode, and transposing them is the easy mistake here.
//!
//! ## Two defects this family was carrying
//!
//! **The body was a byte short.** `GroupLootRoll::SendRoll` writes nine fields and ends
//! `data << uint8(0); // auto pass on loot`. The typed crate declares eight and writes 34 bytes
//! where the reference writes 35, so every roll line the client received was truncated.
//!
//! **A pass could not be expressed.** The reference overloads `(rollNumber, rollType)` as a
//! *display* pair while a roll is still open, and sends **128** in both slots for a player who has
//! not voted yet or whose vote is hidden — `SendRoll(itr->first, 128, 128)` at `LootMgr.cpp:684`.
//! 128 is not in `enum RollVote` at all (`ROLL_PASS` 0, `ROLL_NEED` 1, `ROLL_GREED` 2,
//! `ROLL_DISENCHANT` 3, `ROLL_NOT_EMITED_YET` 4, `ROLL_NOT_VALID` 5), so `RollVote` could not carry it and this
//! port folded it to `Pass`/0 — which the client renders as **need**. `world-core` even carried a
//! comment admitting it:
//!
//! ```text
//! _ => (128, 0), // ROLL_PASS → (128, 128); 128 rollType folds to Pass
//! ```
//!
//! Both slots are plain `uint8` here, so the placeholders survive.
//!
//! ## Inbound is validated, but by the handler
//!
//! `HandleLootRoll` reads `guid + uint32 slot + uint8 rollType` and then rejects
//! `rollType >= ROLL_NOT_EMITED_YET`. That test is handler behaviour, not wire framing, so
//! [`read_loot_roll`] returns the byte and `world-core` applies the gate — a malformed vote must
//! be *ignored*, which is not the same as the frame failing to parse.

use std::io;

use crate::opcodes::{
    SMSG_ITEM_PUSH_RESULT, SMSG_LOOT_ALL_PASSED, SMSG_LOOT_CLEAR_MONEY, SMSG_LOOT_MASTER_LIST,
    SMSG_LOOT_MONEY_NOTIFY, SMSG_LOOT_RELEASE_RESPONSE, SMSG_LOOT_REMOVED, SMSG_LOOT_RESPONSE,
    SMSG_LOOT_ROLL, SMSG_LOOT_ROLL_WON, SMSG_LOOT_START_ROLL, ServerOpcode,
};
use crate::primitives::{read_u8, read_u32_le, read_u64_le};

/// `ROLL_PASS`. upstream: classic/src/game/Loot/LootMgr.h:65.
pub const ROLL_PASS: u8 = 0;
/// `ROLL_NEED`. upstream: classic/src/game/Loot/LootMgr.h:66.
pub const ROLL_NEED: u8 = 1;
/// `ROLL_GREED`. upstream: classic/src/game/Loot/LootMgr.h:67.
pub const ROLL_GREED: u8 = 2;
/// `ROLL_DISENCHANT`. upstream: classic/src/game/Loot/LootMgr.h:68.
pub const ROLL_DISENCHANT: u8 = 3;
/// `ROLL_NOT_EMITED_YET` — the first value the inbound handler rejects, and the lower bound of the
/// "not a real vote" range. upstream: classic/src/game/Loot/LootMgr.h:69.
pub const ROLL_NOT_EMITED_YET: u8 = 4;

/// The display placeholder the reference sends in **both** `SMSG_LOOT_ROLL` slots for a roller
/// whose vote is not to be revealed yet. Deliberately outside `enum RollVote`.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `GroupLootRoll::SendLootRollWon` (:684) —
/// `SendRoll(itr->first, 128, 128);`
pub const ROLL_HIDDEN: u8 = 128;

/// The item block every packet in this family shares: entry, random suffix, random property.
///
/// The three ride together because the reference writes them together, in this order, at all four
/// sites. (benilla's parser reads the last two the other way round for `SMSG_LOOT_ALL_PASSED`,
/// citing vmangos; both are literally `0` on this server, so the orders cannot be told apart on
/// the wire today. CMaNGOS is this port's spec — see `crates/wire/FORK.md`.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RolledItem {
    /// `m_lootItem->itemId` — the entry being rolled for.
    pub id: u32,
    /// `m_lootItem->randomSuffix`. This port does not generate random suffixes, so it is `0`.
    pub random_suffix: u32,
    /// `m_lootItem->randomPropertyId`.
    pub random_property_id: u32,
}

impl RolledItem {
    /// An item with no random suffix or property.
    #[must_use]
    pub const fn plain(id: u32) -> Self {
        Self {
            id,
            random_suffix: 0,
            random_property_id: 0,
        }
    }

    fn push(self, body: &mut Vec<u8>) {
        body.extend_from_slice(&self.id.to_le_bytes());
        body.extend_from_slice(&self.random_suffix.to_le_bytes());
        body.extend_from_slice(&self.random_property_id.to_le_bytes());
    }
}

/// `RollVoteMask` — which roll buttons `SMSG_LOOT_START_ROLL`'s trailing byte offers.
///
/// upstream: classic/src/game/Loot/LootMgr.h `enum RollVoteMask` (:74-82).
pub mod roll_vote_mask {
    /// `ROLL_VOTE_MASK_PASS` — always offered. upstream: LootMgr.h:76.
    pub const PASS: u8 = 0x01;
    /// `ROLL_VOTE_MASK_NEED` — withdrawn under `NEED_BEFORE_GREED` from a player who cannot use
    /// the item. upstream: LootMgr.h:77.
    pub const NEED: u8 = 0x02;
    /// `ROLL_VOTE_MASK_GREED`. upstream: LootMgr.h:78.
    pub const GREED: u8 = 0x04;
    /// `ROLL_VOTE_MASK_DISENCHANT`. Part of `ALL`, and vanilla never offers it on its own.
    /// upstream: LootMgr.h:79.
    pub const DISENCHANT: u8 = 0x08;
    /// `ROLL_VOTE_MASK_ALL` — every bit above. upstream: LootMgr.h:81.
    pub const ALL: u8 = 0x0F;
}

/// `LOOT_ROLL_TIMEOUT` — how long the roll window stays open, in milliseconds.
///
/// upstream: classic/src/game/Loot/LootMgr.h:29 — `#define LOOT_ROLL_TIMEOUT (1*MINUTE*IN_MILLISECONDS)`.
pub const LOOT_ROLL_TIMEOUT_MS: u32 = 60_000;

/// `SMSG_LOOT_START_ROLL` — opens the roll window on one contested item.
///
/// `vote_mask` is the last byte and it is **per recipient**: the reference patches it in place
/// before each send so a player who cannot use the item loses the Need button. See this module's
/// header.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `GroupLootRoll::SendStartRoll` (:608-637) —
/// `WorldPacket data(SMSG_LOOT_START_ROLL, (8 + 4 + 4 + 4 + 4 + 4 + 1));
/// data << m_loot->GetLootGuid(); data << uint32(m_itemSlot); data << uint32(m_lootItem->itemId);
/// data << uint32(m_lootItem->randomSuffix); data << uint32(m_lootItem->randomPropertyId);
/// data << uint32(LOOT_ROLL_TIMEOUT);` then the patched `uint8` mask.
#[must_use]
pub fn loot_start_roll(
    looted_target: u64,
    item_slot: u32,
    item: RolledItem,
    timeout_ms: u32,
    vote_mask: u8,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(29);
    body.extend_from_slice(&looted_target.to_le_bytes());
    body.extend_from_slice(&item_slot.to_le_bytes());
    item.push(&mut body);
    body.extend_from_slice(&timeout_ms.to_le_bytes());
    body.push(vote_mask);
    (SMSG_LOOT_START_ROLL, body)
}

/// `SMSG_LOOT_RESPONSE` in its **error** shape: ten bytes, and not a truncated window.
///
/// The `0` after the guid sits where [`loot_response`] writes its `m_clientLootType`, and the
/// reference writes it as a literal rather than as the loot type of anything. `error` is a plain
/// `uint8` from `enum LootError` (`LootMgr.h:109-124`, mirrored by
/// [`crate::messages::loot::loot_error`]); the reference validates nothing on the way out.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendLootError` (:20115-20122) —
/// `WorldPacket data(SMSG_LOOT_RESPONSE, 10); data << uint64(guid); data << uint8(0);
/// data << uint8(error);`
#[must_use]
pub fn loot_error(looted_target: u64, error: u8) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(10);
    body.extend_from_slice(&looted_target.to_le_bytes());
    body.push(0);
    body.push(error);
    (SMSG_LOOT_RESPONSE, body)
}

/// One visible row of a `SMSG_LOOT_RESPONSE` window.
///
/// The five item words are `operator<<(ByteBuffer&, LootItem const&)`, and the **fourth of them is
/// a literal `uint32(0)`** — not a field of `LootItem` at all — sitting between the display id and
/// the random property. Dropping it slides every later row.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `operator<<(ByteBuffer&, LootItem const&)`
/// (:2372-2380) and the `buffer << uint8(lootItem->lootSlot);` / `buffer << uint8(slot_type);`
/// that bracket it in `Loot::GetLootContentFor` (:2360-2362).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LootResponseItem {
    /// `lootItem->lootSlot` — the slot the client names back in `CMSG_AUTOSTORE_LOOT_ITEM`.
    pub loot_slot: u8,
    /// `li.itemId`.
    pub id: u32,
    /// `li.count` — a `uint32` on the wire even though a stack never exceeds a `u8`.
    pub count: u32,
    /// `ObjectMgr::GetItemPrototype(li.itemId)->DisplayInfoID`.
    pub display_id: u32,
    /// `li.randomPropertyId`. This port does not generate random properties, so it is `0`.
    pub random_property_id: u32,
    /// `LootSlotType` — `LOOT_SLOT_NORMAL` 0, `LOOT_SLOT_VIEW` 1, `LOOT_SLOT_MASTER` 2. A row the
    /// viewer may not see is omitted upstream rather than given a slot type, so this is never a
    /// "hidden" sentinel.
    pub slot_type: u8,
}

/// `SMSG_LOOT_RESPONSE` — the loot window as one viewer sees it.
///
/// The item count is a **`u8`** written before the rows; upstream reserves it and back-patches it
/// with the number of rows it actually wrote (`buffer.put<uint8>(count_pos, itemsShown)`), which is
/// the same bytes as counting the rows first. Rows the viewer may not see never reach this
/// builder — `GetLootContentFor` `continue`s on them, so they occupy no slot in the list.
///
/// `client_loot_type` is a plain `uint8` (`m_clientLootType`); the reference writes it unvalidated.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::ShowContentTo` (:1489-1493) —
/// `WorldPacket data(SMSG_LOOT_RESPONSE); data << m_guidTarget; data << uint8(m_clientLootType);
/// GetLootContentFor(plr, data);` — and `Loot::GetLootContentFor` (:2340-2369).
#[must_use]
pub fn loot_response(
    looted_target: u64,
    client_loot_type: u8,
    gold: u32,
    items: &[LootResponseItem],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(14 + items.len() * 22);
    body.extend_from_slice(&looted_target.to_le_bytes());
    body.push(client_loot_type);
    body.extend_from_slice(&gold.to_le_bytes());
    body.push(u8::try_from(items.len()).unwrap_or(u8::MAX));
    for item in items {
        body.push(item.loot_slot);
        body.extend_from_slice(&item.id.to_le_bytes());
        body.extend_from_slice(&item.count.to_le_bytes());
        body.extend_from_slice(&item.display_id.to_le_bytes());
        // `b << uint32(0);` — a literal, not a field of `LootItem`.
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(&item.random_property_id.to_le_bytes());
        body.push(item.slot_type);
    }
    (SMSG_LOOT_RESPONSE, body)
}

/// `SMSG_LOOT_ROLL` — one roller's line in the roll window, echoed to every eligible roller.
///
/// `roll_number` and `roll_type` are a display pair, not a result: while the roll is open the
/// reference sends [`ROLL_HIDDEN`] in both to conceal a vote. Both are plain `uint8`.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `GroupLootRoll::SendRoll` (:708-719).
#[must_use]
pub fn loot_roll(
    looted_target: u64,
    item_slot: u32,
    roller: u64,
    item: RolledItem,
    roll_number: u8,
    roll_type: u8,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(35);
    body.extend_from_slice(&looted_target.to_le_bytes());
    body.extend_from_slice(&item_slot.to_le_bytes());
    body.extend_from_slice(&roller.to_le_bytes());
    item.push(&mut body);
    body.push(roll_number);
    body.push(roll_type);
    // `data << uint8(0); // auto pass on loot` — the field the typed crate did not have.
    body.push(0);
    (SMSG_LOOT_ROLL, body)
}

/// `SMSG_LOOT_ROLL_WON` — the roll resolved. The winner's guid follows the item block, unlike
/// [`loot_roll`], where the roller's guid precedes it.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `GroupLootRoll::SendLootRollWon` (:664-674).
#[must_use]
pub fn loot_roll_won(
    looted_target: u64,
    item_slot: u32,
    item: RolledItem,
    winner: u64,
    roll_number: u8,
    roll_type: u8,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(34);
    body.extend_from_slice(&looted_target.to_le_bytes());
    body.extend_from_slice(&item_slot.to_le_bytes());
    item.push(&mut body);
    body.extend_from_slice(&winner.to_le_bytes());
    body.push(roll_number);
    body.push(roll_type);
    (SMSG_LOOT_ROLL_WON, body)
}

/// `SMSG_LOOT_ALL_PASSED` — everyone passed; the roll closes and the item returns to the corpse.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `GroupLootRoll::SendAllPassed` (:641-648).
#[must_use]
pub fn loot_all_passed(
    looted_target: u64,
    item_slot: u32,
    item: RolledItem,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(24);
    body.extend_from_slice(&looted_target.to_le_bytes());
    body.extend_from_slice(&item_slot.to_le_bytes());
    item.push(&mut body);
    (SMSG_LOOT_ALL_PASSED, body)
}

/// A parsed `CMSG_LOOT_ROLL`: which corpse, which slot, and the vote byte **unvalidated**.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LootRollVote {
    /// The corpse (or chest) whose roll this vote is for.
    pub looted_target: u64,
    /// The slot within that loot window.
    pub item_slot: u32,
    /// The raw vote byte. The handler ignores anything `>= ROLL_NOT_EMITED_YET`; that gate belongs
    /// to `world-core`, not here.
    pub vote: u8,
}

/// Parses a `CMSG_LOOT_ROLL` body.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootRoll` —
/// `recv_data >> lootedTarget; recv_data >> itemSlot; recv_data >> rollType;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 13 bytes it must carry.
pub fn read_loot_roll(body: &[u8]) -> io::Result<LootRollVote> {
    let mut cursor = body;
    Ok(LootRollVote {
        looted_target: read_u64_le(&mut cursor)?,
        item_slot: read_u32_le(&mut cursor)?,
        vote: read_u8(&mut cursor)?,
    })
}

/// The `item_slot` value `SMSG_ITEM_PUSH_RESULT` carries when the loot merged onto an existing
/// stack instead of taking a fresh slot.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendNewItem` (:11499-11500) —
/// `// item slot, but when added to stack: 0xFFFFFFFF` / `data << uint32((item->GetCount() ==
/// count) ? item->GetSlot() : -1);`
pub const ITEM_PUSH_MERGED_INTO_STACK: u32 = 0xFFFF_FFFF;

/// Builds `SMSG_LOOT_RELEASE_RESPONSE` — "your loot window is closed".
///
/// The trailing byte is a literal `1` in the reference, never anything else.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::SendReleaseFor` (:1188-1190) —
/// `WorldPacket data(SMSG_LOOT_RELEASE_RESPONSE, (8 + 1)); data << m_guidTarget; data << uint8(1);`
#[must_use]
pub fn loot_release_response(target: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(9);
    body.extend_from_slice(&target.to_le_bytes());
    body.push(1);
    (SMSG_LOOT_RELEASE_RESPONSE, body)
}

/// Builds `SMSG_LOOT_REMOVED` — one slot has been taken, grey it out.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::NotifyItemRemoved` (:1141-1142) —
/// `WorldPacket data(SMSG_LOOT_REMOVED, 1); data << uint8(lootIndex);`
#[must_use]
pub fn loot_removed(slot: u8) -> (ServerOpcode, Vec<u8>) {
    (SMSG_LOOT_REMOVED, vec![slot])
}

/// Builds `SMSG_LOOT_MONEY_NOTIFY` — "your share is N copper".
///
/// upstream: classic/src/game/Loot/LootMgr.cpp (:2265-2266) —
/// `WorldPacket data(SMSG_LOOT_MONEY_NOTIFY, 4); data << uint32(money_per_player);`
#[must_use]
pub fn loot_money_notify(copper: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_LOOT_MONEY_NOTIFY, copper.to_le_bytes().to_vec())
}

/// Builds `SMSG_LOOT_CLEAR_MONEY` — the coin line is gone from every open window.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::NotifyMoneyRemoved` (:1157) —
/// `WorldPacket data(SMSG_LOOT_CLEAR_MONEY, 0);`
#[must_use]
pub fn loot_clear_money() -> (ServerOpcode, Vec<u8>) {
    (SMSG_LOOT_CLEAR_MONEY, Vec::new())
}

/// Builds `SMSG_LOOT_MASTER_LIST` — who the master looter may hand this loot to.
///
/// The count is a **`u8`** and the guids that follow are FULL 8-byte guids, not packed. A raid of
/// 40 is 321 bytes, comfortably inside the count's range; the reference does not bound it, and
/// nor does this beyond what a `u8` can say.
///
/// upstream: classic/src/game/Loot/LootMgr.cpp `Loot::SendAllowedLooter` (:1543-1546) —
/// `WorldPacket data(SMSG_LOOT_MASTER_LIST); data << uint8(playerList.size()); for (auto itr :
/// playerList) data << itr->GetObjectGuid();`
#[must_use]
pub fn loot_master_list(eligible: &[u64]) -> (ServerOpcode, Vec<u8>) {
    let count = u8::try_from(eligible.len()).unwrap_or(u8::MAX);
    let mut body = Vec::with_capacity(1 + usize::from(count) * 8);
    body.push(count);
    for &guid in eligible.iter().take(usize::from(count)) {
        body.extend_from_slice(&guid.to_le_bytes());
    }
    (SMSG_LOOT_MASTER_LIST, body)
}

/// Builds `SMSG_ITEM_PUSH_RESULT` — the "You receive loot: [X]." toast and the bag-slot flash.
///
/// The three leading words are all `uint32` booleans in the reference and are what the client
/// switches its wording on: `from_npc` (`0` looted / `1` from an NPC), `created` (`0` received /
/// `1` created), and `show_in_chat`. The bag slot in the middle is the only `u8` in the packet.
///
/// `item_slot` is [`ITEM_PUSH_MERGED_INTO_STACK`] when the loot merged onto an existing stack;
/// `random_property_id` is written as an `int32` because a random SUFFIX is negative.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendNewItem` (:11493-11504).
#[must_use]
#[expect(clippy::too_many_arguments)] // one parameter per wire field, in wire order
pub fn item_push_result(
    owner: u64,
    from_npc: bool,
    created: bool,
    show_in_chat: bool,
    bag_slot: u8,
    item_slot: u32,
    item: u32,
    suffix_factor: u32,
    random_property_id: i32,
    count: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(41);
    body.extend_from_slice(&owner.to_le_bytes());
    body.extend_from_slice(&u32::from(from_npc).to_le_bytes());
    body.extend_from_slice(&u32::from(created).to_le_bytes());
    body.extend_from_slice(&u32::from(show_in_chat).to_le_bytes());
    body.push(bag_slot);
    body.extend_from_slice(&item_slot.to_le_bytes());
    body.extend_from_slice(&item.to_le_bytes());
    body.extend_from_slice(&suffix_factor.to_le_bytes());
    body.extend_from_slice(&random_property_id.to_le_bytes());
    body.extend_from_slice(&count.to_le_bytes());
    (SMSG_ITEM_PUSH_RESULT, body)
}

/// Parses `CMSG_AUTOSTORE_LOOT_ITEM`: which slot of the open loot window to take.
///
/// One byte. The reference range-checks it against the live loot afterwards.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleAutostoreLootItemOpcode`
/// (:33-34) — `uint8 itemSlot; recv_data >> itemSlot;`
///
/// # Errors
/// Returns the underlying I/O error if the body is empty.
pub fn read_autostore_loot_item(body: &[u8]) -> io::Result<u8> {
    read_u8(&mut &body[..])
}

/// Parses `CMSG_LOOT_RELEASE`: which loot object the client is closing.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootReleaseOpcode`
/// (:173-174) — `ObjectGuid lguid; recv_data >> lguid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid.
pub fn read_loot_release(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// A parsed `CMSG_LOOT_MASTER_GIVE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LootMasterGive {
    /// The loot object the item is in.
    pub loot: u64,
    /// The slot within that loot window.
    pub slot: u8,
    /// The player the master looter picked.
    pub receiver: u64,
}

/// Parses `CMSG_LOOT_MASTER_GIVE`.
///
/// **The one-byte slot sits BETWEEN the two guids.** `recv_data >> lootguid >> itemSlot >>
/// targetGuid;` — an unaligned single byte in the middle of a 17-byte body, which is exactly the
/// shape a transcription gets wrong by grouping the two guids together.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootMasterGiveOpcode`
/// (:182-186).
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 17 bytes it must carry.
pub fn read_loot_master_give(body: &[u8]) -> io::Result<LootMasterGive> {
    let mut r = body;
    let loot = read_u64_le(&mut r)?;
    let slot = read_u8(&mut r)?;
    let receiver = read_u64_le(&mut r)?;
    Ok(LootMasterGive {
        loot,
        slot,
        receiver,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Twenty-nine bytes: guid, slot, the three item words, the timeout, and the vote mask. The
    /// expected array is written out by hand from `SendStartRoll`'s `<<` sequence.
    #[test]
    fn a_start_roll_is_twenty_nine_bytes_ending_in_the_vote_mask() {
        // Arrange: slot 3 of corpse 0x2A, item 21, all buttons but Need.
        let expected: [u8; 29] = [
            0x2A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // ObjectGuid, all eight bytes
            0x03, 0x00, 0x00, 0x00, // uint32 m_itemSlot
            0x15, 0x00, 0x00, 0x00, // uint32 itemId = 21
            0x00, 0x00, 0x00, 0x00, // uint32 randomSuffix
            0x00, 0x00, 0x00, 0x00, // uint32 randomPropertyId
            0x60, 0xEA, 0x00, 0x00, // uint32 LOOT_ROLL_TIMEOUT = 60000
            0x0D, // uint8 voteMask: ALL (0x0F) without NEED (0x02)
        ];

        // Act
        let (opcode, body) =
            loot_start_roll(0x2A, 3, RolledItem::plain(21), LOOT_ROLL_TIMEOUT_MS, 0x0D);

        // Assert
        assert_eq!(opcode, SMSG_LOOT_START_ROLL);
        assert_eq!(body.len(), 29, "8 + 4 + 4 + 4 + 4 + 4 + 1");
        assert_eq!(body, expected);
    }

    /// The vote mask is the LAST byte and the only thing that differs between two recipients of
    /// the same roll — the reference patches that one offset in place per player. Two masks must
    /// therefore give bodies identical everywhere else.
    #[test]
    fn two_recipients_of_one_roll_differ_only_in_the_last_byte() {
        // Arrange / Act
        let (_, all) = loot_start_roll(9, 0, RolledItem::plain(21), LOOT_ROLL_TIMEOUT_MS, 0x0F);
        let (_, no_need) = loot_start_roll(9, 0, RolledItem::plain(21), LOOT_ROLL_TIMEOUT_MS, 0x0D);

        // Assert
        assert_eq!(all.get(..28), no_need.get(..28));
        assert_eq!(all.last(), Some(&0x0F));
        assert_eq!(no_need.last(), Some(&0x0D));
    }

    /// The error shape is ten bytes under the same opcode as the window, and its third field is a
    /// literal `0` where the window puts its loot type. An empty window is FOURTEEN bytes, so the
    /// two cannot be confused by length either.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SendLootError` (:20115-20122).
    #[test]
    fn a_loot_error_is_ten_bytes_and_not_a_short_window() {
        // Arrange: LOOT_ERROR_TOO_FAR is 4 (`LootMgr.h:112`).
        let expected: [u8; 10] = [
            0x2A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // uint64 guid
            0x00, // uint8(0), a literal
            0x04, // uint8 error
        ];

        // Act
        let (opcode, body) = loot_error(0x2A, 4);
        let (window_opcode, window) = loot_response(0x2A, 0, 0, &[]);

        // Assert
        assert_eq!(opcode, SMSG_LOOT_RESPONSE);
        assert_eq!(opcode, window_opcode, "one opcode, two packets");
        assert_eq!(body.len(), 10, "the size the reference reserves");
        assert_eq!(body, expected);
        assert_ne!(body.len(), window.len(), "10 against the window's 14");
    }

    /// An empty window is still fourteen bytes: guid, loot type, gold, and a zero count. The count
    /// is written whether or not any row follows it, so a "nothing here" window is not an empty
    /// body.
    #[test]
    fn an_empty_loot_window_is_the_header_and_a_zero_count() {
        // Arrange
        let expected: [u8; 14] = [
            0x2A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // m_guidTarget
            0x02, // uint8 m_clientLootType
            0x64, 0x00, 0x00, 0x00, // uint32 m_gold = 100
            0x00, // uint8 itemsShown
        ];

        // Act
        let (opcode, body) = loot_response(0x2A, 2, 100, &[]);

        // Assert
        assert_eq!(opcode, SMSG_LOOT_RESPONSE);
        assert_eq!(body.len(), 14);
        assert_eq!(body, expected);
    }

    /// One row is twenty-two bytes: the slot byte, the five item words — of which the fourth is a
    /// literal zero the `LootItem` struct has no field for — and the slot type. Dropping that
    /// literal would shorten every row by four and slide the next one.
    #[test]
    fn a_loot_row_is_the_slot_five_words_and_the_slot_type() {
        // Arrange
        let expected: [u8; 36] = [
            0x09, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // m_guidTarget
            0x01, // uint8 m_clientLootType
            0x00, 0x00, 0x00, 0x00, // uint32 m_gold = 0
            0x01, // uint8 itemsShown = 1
            0x03, // uint8 lootItem->lootSlot
            0x15, 0x00, 0x00, 0x00, // uint32 li.itemId = 21
            0x05, 0x00, 0x00, 0x00, // uint32 li.count = 5
            0xE8, 0x03, 0x00, 0x00, // uint32 DisplayInfoID = 1000
            0x00, 0x00, 0x00, 0x00, // uint32(0) — a literal, not a LootItem field
            0x00, 0x00, 0x00, 0x00, // uint32 li.randomPropertyId
            0x01, // uint8 slot_type = LOOT_SLOT_VIEW
        ];

        // Act
        let (_, body) = loot_response(
            9,
            1,
            0,
            &[LootResponseItem {
                loot_slot: 3,
                id: 21,
                count: 5,
                display_id: 1_000,
                random_property_id: 0,
                slot_type: 1,
            }],
        );

        // Assert
        assert_eq!(body.len(), 36, "14 header + 22 per row");
        assert_eq!(body, expected);
    }

    /// The count byte counts the rows that were written, and rows the viewer may not see never
    /// reach the builder — so the count and the row run always agree.
    #[test]
    fn the_count_byte_matches_the_rows_that_follow_it() {
        // Arrange
        let row = LootResponseItem {
            loot_slot: 0,
            id: 21,
            count: 1,
            display_id: 1,
            random_property_id: 0,
            slot_type: 0,
        };

        // Act
        let (_, body) = loot_response(9, 1, 0, &[row, row, row]);

        // Assert
        assert_eq!(body.get(13).copied(), Some(3), "the count byte");
        assert_eq!(body.len(), 14 + 3 * 22);
    }

    /// The bug this family moved for: nine fields, thirty-five bytes, ending in the auto-pass byte.
    ///
    /// RED BEFORE THE FIX: the typed crate declared eight fields and wrote 34, so every roll line
    /// the client received was one byte short. The length is asserted first because the length
    /// *was* the defect.
    #[test]
    fn a_roll_line_is_thirty_five_bytes_ending_in_the_auto_pass_byte() {
        // Arrange / Act
        let (opcode, body) = loot_roll(0x0123, 2, 0xABCD, RolledItem::plain(1234), 57, ROLL_GREED);

        // Assert
        assert_eq!(opcode, SMSG_LOOT_ROLL);
        assert_eq!(body.len(), 35, "8+4+8+4+4+4+1+1+1, as SendRoll writes it");
        assert_eq!(body.get(32), Some(&57), "roll number");
        assert_eq!(body.get(33), Some(&ROLL_GREED), "roll type");
        assert_eq!(
            body.get(34),
            Some(&0),
            "`data << uint8(0)` — auto pass on loot"
        );
    }

    /// The other bug: the reference sends 128 in both display slots to hide a vote, and 128 is not
    /// in `enum RollVote`. The typed crate's enum could not carry it, so this port folded it to
    /// `Pass`/0 — which the client renders as NEED. Here it survives as itself.
    #[test]
    fn a_hidden_vote_keeps_the_reference_placeholder() {
        // The placeholder is deliberately outside `enum RollVote`, which is precisely why a
        // closed enum could not carry it. Held at compile time rather than asserted at runtime.
        const _: () = assert!(ROLL_HIDDEN > ROLL_NOT_EMITED_YET);

        // Arrange / Act: `SendRoll(itr->first, 128, 128)`.
        let (_, body) = loot_roll(1, 0, 2, RolledItem::plain(3), ROLL_HIDDEN, ROLL_HIDDEN);

        // Assert
        assert_eq!(body.get(32), Some(&128));
        assert_eq!(body.get(33), Some(&128), "not folded to Pass/0");
    }

    /// The roller's guid comes SECOND in the roll line and LAST-but-two in the won packet. Pinning
    /// both together, because the two packets are otherwise near-identical and swapping the guid's
    /// position is invisible until a client shows the wrong name.
    #[test]
    fn the_guid_sits_in_a_different_place_in_each_packet() {
        // Arrange
        let (corpse, who, item) = (0x1111_1111_1111_1111_u64, 0x2222_2222_2222_2222_u64, 777);

        // Act
        let (_, roll) = loot_roll(corpse, 5, who, RolledItem::plain(item), 1, ROLL_NEED);
        let (_, won) = loot_roll_won(corpse, 5, RolledItem::plain(item), who, 1, ROLL_NEED);

        // Assert: second field in one, after the item block in the other.
        assert_eq!(roll.get(12..20), Some(&who.to_le_bytes()[..]));
        assert_eq!(won.get(24..32), Some(&who.to_le_bytes()[..]));
        assert_eq!(
            won.len(),
            34,
            "8+4+4+4+4+8+1+1 — no auto-pass byte on this one"
        );
    }

    /// All-passed is the item block and nothing else.
    #[test]
    fn all_passed_is_the_corpse_slot_and_item_block() {
        // Arrange / Act
        let (opcode, body) = loot_all_passed(0xFEED, 3, RolledItem::plain(4242));

        // Assert
        assert_eq!(opcode, SMSG_LOOT_ALL_PASSED);
        assert_eq!(body.len(), 24);
        assert_eq!(body.get(12..16), Some(&4242_u32.to_le_bytes()[..]));
    }

    /// The vote byte comes back unjudged: the handler's `rollType >= ROLL_NOT_EMITED_YET` gate is
    /// gameplay, not framing, and a bad vote must be *ignored* rather than fail the read.
    #[test]
    fn an_out_of_range_vote_parses_and_is_left_for_the_handler_to_reject() {
        // Arrange: a client claiming ROLL_NOT_VALID (5).
        let mut body = 0x99_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&7_u32.to_le_bytes());
        body.push(5);

        // Act
        let vote = read_loot_roll(&body).expect("13 bytes is a complete vote");

        // Assert
        assert_eq!(
            vote,
            LootRollVote {
                looted_target: 0x99,
                item_slot: 7,
                vote: 5
            }
        );
        assert!(
            vote.vote >= ROLL_NOT_EMITED_YET,
            "the caller's gate rejects it"
        );
    }

    /// A body too short to hold the vote is an error, not a silent `Pass`.
    #[test]
    fn a_truncated_vote_is_refused() {
        assert!(read_loot_roll(&[0; 12]).is_err(), "12 bytes is one short");
    }

    /// benilla reads our roll line back — an independently written parser over the same reference.
    /// It stops after `roll_type` (it has no field for the auto-pass byte), which is exactly what a
    /// lenient client parser is allowed to do; what matters is that the eight fields it does read
    /// land where it expects them.
    #[test]
    fn benilla_reads_our_roll_line() {
        // Arrange
        let (opcode, body) = loot_roll(
            0x1234,
            9,
            0x5678,
            RolledItem {
                id: 999,
                random_suffix: 0,
                random_property_id: 42,
            },
            77,
            ROLL_GREED,
        );

        // Act
        let parsed =
            crate::messages::parse_server(opcode.get(), &body).expect("the roll line parses");

        // Assert
        match parsed {
            crate::messages::ServerPacket::LootRoll(roll) => {
                assert_eq!(roll.looted_target, 0x1234);
                assert_eq!(roll.item_slot, 9);
                assert_eq!(roll.roller, 0x5678);
                assert_eq!(roll.item_id, 999);
                assert_eq!(roll.random_property_id, 42);
                assert_eq!(roll.roll_number, 77);
                assert_eq!(roll.roll_type, ROLL_GREED);
            }
            other => panic!("expected LootRoll, got {}", other.name()),
        }
    }

    /// The release ack is a guid and a literal `1` — nine bytes, the size the reference reserves.
    /// A trailing `0` would look equally plausible and is not what the reference writes.
    #[test]
    fn the_release_ack_ends_in_a_literal_one() {
        // Arrange / Act
        let (opcode, body) = loot_release_response(0xF130_0000_0001_2345);

        // Assert
        assert_eq!(opcode, SMSG_LOOT_RELEASE_RESPONSE);
        assert_eq!(body.len(), 9);
        assert_eq!(
            body.get(0..8),
            Some(&0xF130_0000_0001_2345_u64.to_le_bytes()[..])
        );
        assert_eq!(body.get(8), Some(&1));
    }

    /// The three one-field notices, each exactly as wide as the reference reserves — and the
    /// cleared-money one carries no body at all.
    #[test]
    fn the_one_field_notices_are_as_wide_as_the_reference_reserves() {
        // Arrange / Act
        let (removed_opcode, removed) = loot_removed(3);
        let (money_opcode, money) = loot_money_notify(1234);
        let (clear_opcode, clear) = loot_clear_money();

        // Assert
        assert_eq!(removed_opcode, SMSG_LOOT_REMOVED);
        assert_eq!(removed, vec![3], "one byte, not a u32 slot");
        assert_eq!(money_opcode, SMSG_LOOT_MONEY_NOTIFY);
        assert_eq!(money, 1234_u32.to_le_bytes().to_vec());
        assert_eq!(clear_opcode, SMSG_LOOT_CLEAR_MONEY);
        assert!(
            clear.is_empty(),
            "the reference reserves 0 and writes nothing"
        );
    }

    /// **Two guids, deliberately.** The count is a `u8` and the guids are FULL 8-byte ones; a
    /// one-guid list cannot tell a `u8` count from a `u32` count that happens to be small, because
    /// the leading byte reads the same and only the offsets after it move.
    #[test]
    fn the_master_list_is_a_u8_count_then_full_guids() {
        // Arrange / Act
        let (opcode, body) = loot_master_list(&[0x11, 0xF130_0000_0001_2345]);

        // Assert
        let mut expected = vec![2_u8];
        expected.extend_from_slice(&0x11_u64.to_le_bytes());
        expected.extend_from_slice(&0xF130_0000_0001_2345_u64.to_le_bytes());
        assert_eq!(opcode, SMSG_LOOT_MASTER_LIST);
        assert_eq!(body, expected);
        assert_eq!(body.len(), 1 + 2 * 8, "not packed guids");
    }

    /// Nobody eligible is a single zero byte, which is what the reference's `uint8(0)` writes for
    /// an empty `playerList`.
    #[test]
    fn an_empty_master_list_is_one_zero_byte() {
        // Arrange / Act / Assert
        assert_eq!(loot_master_list(&[]).1, vec![0]);
    }

    /// The push toast, byte for byte. The three leading booleans are full `uint32`s and the bag
    /// slot is the packet's only `u8` — a model that made the booleans bytes would be 9 bytes
    /// short, and one that made the bag slot a word 3 long.
    #[test]
    fn the_push_toast_has_three_word_booleans_and_one_byte_slot() {
        // Arrange / Act: an NPC-given, created item shown in chat, in bag 1 slot 5.
        let (opcode, body) = item_push_result(0x2A, true, true, true, 1, 5, 1234, 77, -42, 20);

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&0x2A_u64.to_le_bytes());
        expected.extend_from_slice(&1_u32.to_le_bytes()); // received (from npc)
        expected.extend_from_slice(&1_u32.to_le_bytes()); // created
        expected.extend_from_slice(&1_u32.to_le_bytes()); // showInChat
        expected.push(1); // bagslot, the only u8 in the packet
        expected.extend_from_slice(&5_u32.to_le_bytes());
        expected.extend_from_slice(&1234_u32.to_le_bytes());
        expected.extend_from_slice(&77_u32.to_le_bytes());
        expected.extend_from_slice(&(-42_i32).to_le_bytes()); // SIGNED: a suffix is negative
        expected.extend_from_slice(&20_u32.to_le_bytes());
        assert_eq!(opcode, SMSG_ITEM_PUSH_RESULT);
        assert_eq!(body, expected);
        assert_eq!(body.len(), 8 + 4 + 4 + 4 + 1 + 4 + 4 + 4 + 4 + 4);
    }

    /// A stack merge sends `0xFFFFFFFF` in the slot word, which the reference writes as
    /// `uint32(-1)` — not a zero, and not an omission.
    #[test]
    fn a_stack_merge_sends_the_minus_one_slot_sentinel() {
        // Arrange / Act
        let (_, body) = item_push_result(
            0,
            false,
            false,
            true,
            0,
            ITEM_PUSH_MERGED_INTO_STACK,
            1234,
            0,
            0,
            5,
        );

        // Assert
        assert_eq!(ITEM_PUSH_MERGED_INTO_STACK, (-1_i32).cast_unsigned());
        assert_eq!(body.get(21..25), Some(&0xFFFF_FFFF_u32.to_le_bytes()[..]));
    }

    /// The two bare-field requests.
    #[test]
    fn the_loot_requests_read_one_field_each() {
        // Arrange / Act / Assert
        assert_eq!(read_autostore_loot_item(&[7]).expect("one byte"), 7);
        assert!(read_autostore_loot_item(&[]).is_err());
        assert_eq!(
            read_loot_release(&0xF130_0000_0001_2345_u64.to_le_bytes()).expect("a guid"),
            0xF130_0000_0001_2345
        );
        assert!(read_loot_release(&[0; 7]).is_err());
    }

    /// The master-give body puts the SLOT BYTE BETWEEN the two guids — 17 bytes with a one-byte
    /// hole in the middle. Reading the two guids first and the slot last decodes the receiver from
    /// seven guid bytes plus the slot, which is why both guids are distinct here.
    #[test]
    fn a_master_give_reads_a_guid_then_a_byte_then_a_guid() {
        // Arrange
        let loot = 0xF150_0000_0000_0BAD_u64;
        let receiver = 0x0000_0000_0000_002A_u64;
        let mut body = loot.to_le_bytes().to_vec();
        body.push(3);
        body.extend_from_slice(&receiver.to_le_bytes());

        // Act
        let read = read_loot_master_give(&body).expect("17 bytes parse");

        // Assert
        assert_eq!(body.len(), 17);
        assert_eq!(
            read,
            LootMasterGive {
                loot,
                slot: 3,
                receiver,
            }
        );
        assert!(
            read_loot_master_give(body.get(..16).expect("17 bytes were built")).is_err(),
            "sixteen bytes is one guid and a slot, not a master give"
        );
    }
}
