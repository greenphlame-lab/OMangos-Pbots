//! The quest log and quest sharing: objective progress, the log's own opcodes, and the
//! push-to-party handshake. The questgiver *dialog* packets live in [`crate::server::quest_giver`].
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_QUEST_QUERY` `0x05C` | in  | `u32` quest id |
//! | `CMSG_QUESTGIVER_QUEST_AUTOLAUNCH` `0x187` | in  | empty |
//! | `CMSG_QUESTGIVER_CANCEL` `0x190` | in  | empty |
//! | `SMSG_QUESTGIVER_QUEST_INVALID` `0x18F` | out | `u32` reason |
//! | `SMSG_QUESTGIVER_QUEST_FAILED` `0x192` | out | `u32` quest id + `u32` reason |
//! | `CMSG_QUESTLOG_SWAP_QUEST` `0x193` | in  | `u8` + `u8` slot |
//! | `CMSG_QUESTLOG_REMOVE_QUEST` `0x194` | in  | `u8` slot |
//! | `SMSG_QUESTLOG_FULL` `0x195` | out | **empty** |
//! | `SMSG_QUESTUPDATE_FAILEDTIMER` `0x197` | out | `u32` quest id |
//! | `SMSG_QUESTUPDATE_COMPLETE` `0x198` | out | `u32` quest id |
//! | `SMSG_QUESTUPDATE_ADD_KILL` `0x199` | out | see [`update_add_kill`] |
//! | `SMSG_QUESTUPDATE_ADD_ITEM` `0x19A` | out | `u32` item id + `u32` count |
//! | `CMSG_QUEST_CONFIRM_ACCEPT` `0x19B` | in  | `u32` quest id |
//! | `SMSG_QUEST_CONFIRM_ACCEPT` `0x19C` | out | see [`confirm_accept`] |
//! | `CMSG_PUSHQUESTTOPARTY` `0x19D` | in  | `u32` quest id |
//! | `MSG_QUEST_PUSH_RESULT` `0x276` | both | `u64` guid + `u8` message |
//!
//! ## A gameobject objective's id carries a flag bit
//!
//! `quest_template.ReqCreatureOrGOId` is **signed**: positive is a creature entry, negative is a
//! gameobject entry. The wire word is not the absolute value — `SendQuestUpdateAddCreatureOrGo`
//! writes `(-entry) | 0x80000000` for the negative case, with the reference's own comment saying
//! *"client expected gameobject template id in form (id|0x80000000)"*. Dropping that bit sends the
//! gameobject's entry as if it were a creature's. [`creature_or_go_wire_id`] is the transform, so
//! there is one tested place for it.
//!
//! ## Two failure packets, and only one of them names the quest
//!
//! `Player::FailQuest` forks on whether the quest is timed: a timed quest gets
//! `SMSG_QUESTUPDATE_FAILEDTIMER` with a bare quest id, anything else gets
//! `SMSG_QUESTGIVER_QUEST_FAILED` with a quest id **and** a reason. And
//! `SMSG_QUESTGIVER_QUEST_INVALID` — a different packet again — carries only a reason and no quest
//! id at all.
//!
//! ## `SMSG_QUESTLOG_FULL` has no body
//!
//! `WorldPacket data(SMSG_QUESTLOG_FULL, 0)` and nothing written into it. Zero bytes, not a zeroed
//! word.

use std::io;

use crate::opcodes::{
    MSG_QUEST_PUSH_RESULT, SMSG_QUEST_CONFIRM_ACCEPT, SMSG_QUESTGIVER_QUEST_FAILED,
    SMSG_QUESTGIVER_QUEST_INVALID, SMSG_QUESTLOG_FULL, SMSG_QUESTUPDATE_ADD_ITEM,
    SMSG_QUESTUPDATE_ADD_KILL, SMSG_QUESTUPDATE_COMPLETE, SMSG_QUESTUPDATE_FAILEDTIMER,
    ServerOpcode,
};
use crate::primitives::{read_u8, read_u32_le, read_u64_le};

/// `MAX_QUEST_LOG_SIZE` — the number of quest-log slots the client has.
/// upstream: classic/src/game/Quests/QuestDef.h:32.
pub const MAX_QUEST_LOG_SIZE: u8 = 20;

/// The wire form of a `quest_template.ReqCreatureOrGOId`: a creature entry rides as itself, a
/// **gameobject** entry (stored negative) rides as its absolute value with `0x8000_0000` set.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendQuestUpdateAddCreatureOrGo`
/// (:13954-13957) — `int32 entry = pQuest->ReqCreatureOrGOId[idx]; if (entry < 0) entry =
/// (-entry) | 0x80000000;`
#[must_use]
pub const fn creature_or_go_wire_id(entry: i32) -> u32 {
    if entry < 0 {
        entry.unsigned_abs() | 0x8000_0000
    } else {
        entry.unsigned_abs()
    }
}

/// `SMSG_QUESTLOG_FULL` — the log has no free slot. **No body at all.**
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SatisfyQuestLog` (:12897-12902) —
/// `WorldPacket data(SMSG_QUESTLOG_FULL, 0); GetSession()->SendPacket(data);`
#[must_use]
pub fn questlog_full() -> (ServerOpcode, Vec<u8>) {
    (SMSG_QUESTLOG_FULL, Vec::new())
}

/// `SMSG_QUESTUPDATE_COMPLETE` — every objective of `quest_id` is now satisfied.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendQuestCompleteEvent` (:13836-13844).
#[must_use]
pub fn update_complete(quest_id: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_QUESTUPDATE_COMPLETE, quest_id.to_le_bytes().to_vec())
}

/// `SMSG_QUESTUPDATE_ADD_ITEM` — a quest item was picked up.
///
/// The first word is the **required item's** id, not the quest's: this packet never names the
/// quest at all, and the client resolves it from the item.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendQuestUpdateAddItem`
/// (:13944-13946) — `data << pQuest->ReqItemId[item_idx]; data << count;`
#[must_use]
pub fn update_add_item(required_item_id: u32, count: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&required_item_id.to_le_bytes());
    body.extend_from_slice(&count.to_le_bytes());
    (SMSG_QUESTUPDATE_ADD_ITEM, body)
}

/// `SMSG_QUESTUPDATE_ADD_KILL` — a creature or gameobject objective advanced.
///
/// `entry` is the **signed** template value; see [`creature_or_go_wire_id`] for the flag bit a
/// gameobject's id carries. `source` is a full guid, not a packed one.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendQuestUpdateAddCreatureOrGo`
/// (:13960-13967) — `data << uint32(GetQuestId()); data << uint32(entry); data << uint32(count);
/// data << uint32(ReqCreatureOrGOCount[idx]); data << guid;`
#[must_use]
pub fn update_add_kill(
    quest_id: u32,
    entry: i32,
    count: u32,
    required_count: u32,
    source: u64,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(24);
    body.extend_from_slice(&quest_id.to_le_bytes());
    body.extend_from_slice(&creature_or_go_wire_id(entry).to_le_bytes());
    body.extend_from_slice(&count.to_le_bytes());
    body.extend_from_slice(&required_count.to_le_bytes());
    body.extend_from_slice(&source.to_le_bytes());
    (SMSG_QUESTUPDATE_ADD_KILL, body)
}

/// `SMSG_QUEST_CONFIRM_ACCEPT` — the "your group member wants you to take this quest" box, raised
/// on every eligible groupmate when a `QUEST_FLAGS_PARTY_ACCEPT` quest is accepted.
///
/// The trailing guid is the **accepter's**, not the recipient's: the reference writes
/// `GetObjectGuid()` on the sharer's own `Player` and sends the packet to `pReceiver`.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendQuestConfirmAccept`
/// (:13916-13919) — `data << uint32(GetQuestId()); data << title; data << GetObjectGuid();`
#[must_use]
pub fn confirm_accept(quest_id: u32, title: &str, accepter: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + title.len() + 1 + 8);
    body.extend_from_slice(&quest_id.to_le_bytes());
    body.extend_from_slice(title.as_bytes());
    body.push(0);
    body.extend_from_slice(&accepter.to_le_bytes());
    (SMSG_QUEST_CONFIRM_ACCEPT, body)
}

/// `MSG_QUEST_PUSH_RESULT` — the sharee's verdict on a pushed quest, and the sharer's own
/// "sharing…" notice. One opcode, one layout, both directions.
///
/// `message` is a plain `u8`: the relay arm writes back whatever byte the sharee sent, with no
/// validation, so a value outside `QuestShareMessages`' `0..=8` must be expressible.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendPushToPartyResponse`
/// (:13930-13932) — `data << pPlayer->GetObjectGuid(); data << uint8(msg);` — and
/// classic/src/game/Quests/QuestHandler.cpp `WorldSession::HandleQuestPushResult`, which relays it.
#[must_use]
pub fn push_result(subject: u64, message: u8) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(9);
    body.extend_from_slice(&subject.to_le_bytes());
    body.push(message);
    (MSG_QUEST_PUSH_RESULT, body)
}

/// `SMSG_QUESTGIVER_QUEST_INVALID` — a take-quest refusal. The word is the **reason**, and there is
/// no quest id anywhere in the body.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendCanTakeQuestResponse`
/// (:13900-13906) — `WorldPacket data(SMSG_QUESTGIVER_QUEST_INVALID, 4); data << uint32(msg);`
#[must_use]
pub fn quest_invalid(reason: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_QUESTGIVER_QUEST_INVALID, reason.to_le_bytes().to_vec())
}

/// Which packet a quest failure sends, and its body.
///
/// A TIMED quest gets `SMSG_QUESTUPDATE_FAILEDTIMER` with a bare `u32 quest_id`; anything else gets
/// `SMSG_QUESTGIVER_QUEST_FAILED` with `u32 quest_id`, `u32 reason`. The fork is the whole of
/// `Player::FailQuest`, kept pure here so both arms are pinnable without a session.
///
/// **Eight bytes on the untimed arm, not four.** Upstream writes
/// `WorldPacket data(SMSG_QUESTGIVER_QUEST_FAILED, 4)` and then pushes TWO `uint32`s — the `4` is
/// `WorldPacket`'s reserve hint, not the body size.
///
/// `reason` is upstream's defaulted second parameter (`Player.h:1325`) and every classic caller
/// takes the default, so it is always `0` today; it stays a parameter so the wire shape is visible.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::FailQuest` (:12841-12866) over
/// `Player::SendQuestTimerFailed` (:13889) / `Player::SendQuestFailed` (:13877)
#[must_use]
pub fn failed(is_timed: bool, quest_id: u32, reason: u32) -> (ServerOpcode, Vec<u8>) {
    if is_timed {
        (
            SMSG_QUESTUPDATE_FAILEDTIMER,
            quest_id.to_le_bytes().to_vec(),
        )
    } else {
        let mut body = Vec::with_capacity(8);
        body.extend_from_slice(&quest_id.to_le_bytes());
        body.extend_from_slice(&reason.to_le_bytes());
        (SMSG_QUESTGIVER_QUEST_FAILED, body)
    }
}

/// Parses a body that is one `u32` quest id and nothing else: `CMSG_QUEST_QUERY`,
/// `CMSG_QUEST_CONFIRM_ACCEPT` and `CMSG_PUSHQUESTTOPARTY` all read exactly that.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp `WorldSession::HandleQuestQueryOpcode`
/// (:220-221) / `WorldSession::HandleQuestConfirmAccept` (:459-460) /
/// `WorldSession::HandlePushQuestToParty` (:525-526).
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the word it must carry.
pub fn read_quest_id(body: &[u8]) -> io::Result<u32> {
    read_u32_le(&mut &body[..])
}

/// Parses a `CMSG_QUESTLOG_SWAP_QUEST` body: the two log slots to exchange, as **bytes**.
///
/// The slot range check (`>= MAX_QUEST_LOG_SIZE`) and the same-slot check are gameplay, applied
/// after the read — a slot the reference refuses still has to parse.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp `WorldSession::HandleQuestLogSwapQuest`
/// (:419-420) — `uint8 slot1, slot2; recv_data >> slot1 >> slot2;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than two bytes.
pub fn read_questlog_swap(body: &[u8]) -> io::Result<(u8, u8)> {
    let mut cursor = body;
    let first = read_u8(&mut cursor)?;
    let second = read_u8(&mut cursor)?;
    Ok((first, second))
}

/// Parses a `CMSG_QUESTLOG_REMOVE_QUEST` body: the log slot to abandon, as one byte.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp `WorldSession::HandleQuestLogRemoveQuest`
/// (:432-433) — `uint8 slot; recv_data >> slot;`
///
/// # Errors
/// Returns the underlying I/O error if the body is empty.
pub fn read_questlog_remove(body: &[u8]) -> io::Result<u8> {
    read_u8(&mut &body[..])
}

/// A parsed inbound `MSG_QUEST_PUSH_RESULT`: the sharee's verdict on a pushed quest.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp `WorldSession::HandleQuestPushResult`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestPushResult {
    /// The guid out of the **body** — the reference relays this one, not the divider's.
    pub subject: u64,
    /// The verdict byte. `QuestShareMessages` (`QuestDef.h:58-69`) runs `0..8`, but the handler
    /// constrains nothing, so any byte reaches the sharer's client.
    pub message: u8,
}

/// Parses a `MSG_QUEST_PUSH_RESULT` body: `ObjectGuid guid` (a plain little-endian `uint64` —
/// `operator<<(ByteBuffer&, ObjectGuid const&)` writes `uint64(guid.GetRawValue())`) then a
/// `uint8` message. A trailing tail is ignored, as upstream's `ByteBuffer` only logs one.
///
/// upstream: classic/src/game/Quests/QuestHandler.cpp `WorldSession::HandleQuestPushResult`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the nine bytes it must carry.
pub fn read_quest_push_result(body: &[u8]) -> io::Result<QuestPushResult> {
    let mut cursor = body;
    let subject = read_u64_le(&mut cursor)?;
    let message = read_u8(&mut cursor)?;
    Ok(QuestPushResult { subject, message })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A creature id rides as itself; a gameobject id — stored NEGATIVE in the template — rides as
    /// its absolute value with the top bit set. `unsigned_abs()` alone loses that bit, which sends
    /// a gameobject's entry as if it were a creature's.
    #[test]
    fn a_gameobject_objective_id_carries_the_high_bit_and_a_creature_id_does_not() {
        // Arrange / Act / Assert: Hogger is creature 448; gameobject 1731 is stored as -1731.
        assert_eq!(creature_or_go_wire_id(448), 448);
        assert_eq!(creature_or_go_wire_id(-1731), 0x06C3 | 0x8000_0000);
        assert_eq!(creature_or_go_wire_id(-1731), 0x8000_06C3);
        assert_eq!(creature_or_go_wire_id(0), 0);
    }

    /// The kill update, byte for byte: four words then a FULL guid. The second word is where the
    /// gameobject flag bit lands, so it is asserted on a gameobject objective.
    #[test]
    fn the_kill_update_is_four_words_then_a_full_guid() {
        // Arrange / Act: quest 1097, gameobject objective -1731, 2 of 5, credited on guid 0x2A.
        let (opcode, body) = update_add_kill(1097, -1731, 2, 5, 0xF110_0000_0000_002A);

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&1097_u32.to_le_bytes());
        expected.extend_from_slice(&0x8000_06C3_u32.to_le_bytes());
        expected.extend_from_slice(&2_u32.to_le_bytes());
        expected.extend_from_slice(&5_u32.to_le_bytes());
        expected.extend_from_slice(&0xF110_0000_0000_002A_u64.to_le_bytes());
        assert_eq!(opcode, SMSG_QUESTUPDATE_ADD_KILL);
        assert_eq!(body, expected);
        assert_eq!(body.len(), 4 * 4 + 8, "the reference's own reservation");
    }

    /// The item update names the ITEM, never the quest — eight bytes, and the quest id appears
    /// nowhere. A builder that led with the quest id would be twelve.
    #[test]
    fn the_item_update_names_the_item_and_not_the_quest() {
        // Arrange / Act
        let (opcode, body) = update_add_item(3, 1);

        // Assert
        assert_eq!(opcode, SMSG_QUESTUPDATE_ADD_ITEM);
        assert_eq!(body, vec![3, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(body.len(), 8);
    }

    /// A full log is a body of ZERO bytes, not a zeroed word — `WorldPacket(SMSG_QUESTLOG_FULL, 0)`
    /// with nothing pushed into it.
    #[test]
    fn a_full_quest_log_sends_an_empty_body() {
        // Arrange / Act
        let (opcode, body) = questlog_full();

        // Assert
        assert_eq!(opcode, SMSG_QUESTLOG_FULL);
        assert!(body.is_empty());
    }

    /// The confirmation box: quest id, the title as a C-string, then the ACCEPTER's full guid. The
    /// guid is last, so a missing NUL after the title would swallow its first byte.
    #[test]
    fn the_confirm_box_is_the_quest_the_title_then_the_accepters_guid() {
        // Arrange / Act
        let (opcode, body) = confirm_accept(1097, "Kill Hogger", 0xF130_0000_0000_0007);

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&1097_u32.to_le_bytes());
        expected.extend_from_slice(b"Kill Hogger\0");
        expected.extend_from_slice(&0xF130_0000_0000_0007_u64.to_le_bytes());
        assert_eq!(opcode, SMSG_QUEST_CONFIRM_ACCEPT);
        assert_eq!(body, expected);
        assert_eq!(body.len(), 4 + 12 + 8);
    }

    /// The two failure packets are different opcodes AND different lengths: four bytes for the
    /// timed arm, eight for the other. The reference reserves 4 on both and writes 8 on one.
    #[test]
    fn the_timed_failure_is_four_bytes_and_the_other_is_eight() {
        // Arrange / Act
        let (timed_opcode, timed) = failed(true, 0x0000_2BC3, 0);
        let (plain_opcode, plain) = failed(false, 0x0000_2BC3, 0);

        // Assert
        assert_eq!(timed_opcode, SMSG_QUESTUPDATE_FAILEDTIMER);
        assert_eq!(timed, vec![0xC3, 0x2B, 0, 0]);
        assert_eq!(plain_opcode, SMSG_QUESTGIVER_QUEST_FAILED);
        assert_eq!(plain, vec![0xC3, 0x2B, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            failed(false, 1, 7).1.get(4..),
            Some(&7_u32.to_le_bytes()[..])
        );
    }

    /// `SMSG_QUESTGIVER_QUEST_INVALID` carries a REASON and no quest id — the same four bytes as
    /// `SMSG_QUESTUPDATE_COMPLETE`, under a different opcode and meaning something else entirely.
    #[test]
    fn the_invalid_reply_is_a_reason_and_the_complete_reply_is_a_quest_id() {
        // Arrange / Act
        let (invalid_opcode, invalid) = quest_invalid(13);
        let (complete_opcode, complete) = update_complete(13);

        // Assert
        assert_eq!(invalid, complete, "the same bytes…");
        assert_ne!(invalid_opcode, complete_opcode, "…under different opcodes");
        assert_eq!(invalid_opcode, SMSG_QUESTGIVER_QUEST_INVALID);
        assert_eq!(complete_opcode, SMSG_QUESTUPDATE_COMPLETE);
        assert_eq!(invalid, vec![13, 0, 0, 0]);
    }

    /// The push result is an UNPACKED guid then the message byte — nine bytes, which is exactly
    /// the reference's `WorldPacket(MSG_QUEST_PUSH_RESULT, 8 + 1)` reservation.
    #[test]
    fn the_push_result_is_an_unpacked_guid_then_one_byte() {
        // Arrange / Act
        let (opcode, body) = push_result(0x0000_0000_0000_2A2B, 9);

        // Assert
        assert_eq!(opcode, MSG_QUEST_PUSH_RESULT);
        assert_eq!(body, vec![0x2B, 0x2A, 0, 0, 0, 0, 0, 0, 9]);
    }

    /// The push result round-trips as a shape, not as bytes: the reader is fed the reference's
    /// layout written out by hand, including a message byte outside `QuestShareMessages`' `0..=8`
    /// — the handler relays whatever arrives, so a value the typed model refuses must parse here.
    #[test]
    fn a_push_verdict_outside_the_documented_range_still_parses() {
        // Arrange
        let mut body = 0x0000_0F13_0000_0042_u64.to_le_bytes().to_vec();
        body.push(0xFF);

        // Act
        let parsed = read_quest_push_result(&body).expect("nine bytes parse");

        // Assert
        assert_eq!(
            parsed,
            QuestPushResult {
                subject: 0x0000_0F13_0000_0042,
                message: 0xFF,
            }
        );
    }

    /// The three one-word requests, and the two slot requests. Grouped because the point is that
    /// each reads exactly its own field width — a `u32` slot read would take three bytes too many.
    #[test]
    fn the_request_bodies_read_their_own_field_widths() {
        // Arrange / Act / Assert
        assert_eq!(
            read_quest_id(&1097_u32.to_le_bytes()).expect("4 bytes"),
            1097
        );
        assert_eq!(read_questlog_swap(&[3, 7]).expect("2 bytes"), (3, 7));
        assert_eq!(read_questlog_remove(&[19]).expect("1 byte"), 19);
    }

    /// A slot the reference range-checks away still PARSES: `slot >= MAX_QUEST_LOG_SIZE` is a
    /// gameplay test applied after the read, so the parser must hand the value over.
    #[test]
    fn an_out_of_range_log_slot_parses_and_is_left_for_the_handler() {
        // Arrange / Act
        let slot = read_questlog_remove(&[200]).expect("one byte is one byte");
        let swap = read_questlog_swap(&[200, 201]).expect("two bytes are two bytes");

        // Assert
        assert!(u32::from(slot) >= u32::from(MAX_QUEST_LOG_SIZE));
        assert_eq!(swap, (200, 201));
    }

    /// Truncated bodies are errors, not zeros. A zero quest id resolves to no quest and looks
    /// exactly like the server ignoring the request.
    #[test]
    fn truncated_request_bodies_are_refused_rather_than_read_as_zero() {
        // Arrange / Act / Assert
        assert!(read_quest_id(&[1, 2, 3]).is_err());
        assert!(read_questlog_swap(&[3]).is_err(), "one slot, not two");
        assert!(read_questlog_remove(&[]).is_err());
        assert!(read_quest_push_result(&[0; 8]).is_err(), "no message byte");
    }
}
