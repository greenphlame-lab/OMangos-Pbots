//! The meeting-stone (LFG) status packets.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `SMSG_MEETINGSTONE_SETQUEUE` `0x295` | out | `u32` area id + `u8` status |
//! | `SMSG_MEETINGSTONE_COMPLETE` `0x297` | out | empty |
//! | `SMSG_MEETINGSTONE_IN_PROGRESS` `0x298` | out | empty |
//! | `SMSG_MEETINGSTONE_MEMBER_ADDED` `0x299` | out | `u64` player guid |
//! | `SMSG_MEETINGSTONE_JOINFAILED` `0x2BB` | out | `u8` failure code |
//!
//! Five outbound packets, all fixed-shape and none longer than five bytes — the whole family is
//! smaller than a single roster row. It moved here not because the layouts were at risk but
//! because `handrolled` bodies are exactly what nothing scans and nothing byte-tests: these lived
//! as `Vec<u8>` helpers in `world-core::lfg`, outside both the typed-struct discovery and
//! `outbound.py`.
//!
//! ## The status byte carries more values than this port produces
//!
//! `MeetingstoneQueueStatus` has six members and the port only ever sends three of them. The
//! other three (`PARTY_MEMBER_LEFT_LFG` 2, `PARTY_MEMBER_REMOVED_PARTY_REMOVED` 3,
//! `LOOKING_FOR_NEW_PARTY_IN_QUEUE` 4) are named here so the gap is visible rather than implied,
//! and the builder takes a plain `u8` so adding one later is a `world-core` change alone.

use crate::opcodes::{
    SMSG_MEETINGSTONE_COMPLETE, SMSG_MEETINGSTONE_IN_PROGRESS, SMSG_MEETINGSTONE_JOINFAILED,
    SMSG_MEETINGSTONE_MEMBER_ADDED, SMSG_MEETINGSTONE_SETQUEUE, ServerOpcode,
};

/// `MEETINGSTONE_STATUS_LEAVE_QUEUE`. upstream: classic/src/game/LFG/LFGDefines.h:52.
pub const STATUS_LEAVE_QUEUE: u8 = 0;
/// `MEETINGSTONE_STATUS_JOINED_QUEUE`. upstream: LFGDefines.h:53.
pub const STATUS_JOINED_QUEUE: u8 = 1;
/// `MEETINGSTONE_STATUS_PARTY_MEMBER_LEFT_LFG` — a member left a queued party.
/// upstream: LFGDefines.h:54.
pub const STATUS_PARTY_MEMBER_LEFT_LFG: u8 = 2;
/// `MEETINGSTONE_STATUS_PARTY_MEMBER_REMOVED_PARTY_REMOVED` — a member was kicked from a queued
/// party, which leaves the queue. upstream: LFGDefines.h:55.
pub const STATUS_PARTY_MEMBER_REMOVED: u8 = 3;
/// `MEETINGSTONE_STATUS_LOOKING_FOR_NEW_PARTY_IN_QUEUE` — the member kicked from a queued party
/// is queued on their own. upstream: LFGDefines.h:56.
pub const STATUS_LOOKING_FOR_NEW_PARTY: u8 = 4;
/// `MEETINGSTONE_STATUS_NONE`. upstream: LFGDefines.h:57.
pub const STATUS_NONE: u8 = 5;

/// `MEETINGSTONE_FAIL_PARTYLEADER` — only the party leader may queue.
/// upstream: classic/src/game/LFG/LFGDefines.h:63.
pub const FAIL_PARTYLEADER: u8 = 1;
/// `MEETINGSTONE_FAIL_FULL_GROUP` — the group is already full. upstream: LFGDefines.h:64.
pub const FAIL_FULL_GROUP: u8 = 2;
/// `MEETINGSTONE_FAIL_RAID_GROUP` — raids cannot queue. upstream: LFGDefines.h:65.
pub const FAIL_RAID_GROUP: u8 = 3;

/// Builds `SMSG_MEETINGSTONE_SETQUEUE` — "you are (not) in the queue for this area".
///
/// The area id is a plain `uint32` and the status a plain `uint8`; the reference validates
/// neither.
///
/// upstream: classic/src/game/LFG/LFGMgr.cpp `LFGMgr::BuildSetQueuePacket` (:290-292) and
/// classic/src/game/LFG/LFGHandler.cpp `WorldSession::SendMeetingstoneSetqueue` (:148-150) —
/// `data << uint32(areaId); data << uint8(status);`
#[must_use]
pub fn setqueue(area_id: u32, status: u8) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(5);
    body.extend_from_slice(&area_id.to_le_bytes());
    body.push(status);
    (SMSG_MEETINGSTONE_SETQUEUE, body)
}

/// Builds `SMSG_MEETINGSTONE_JOINFAILED` — one refusal byte.
///
/// upstream: classic/src/game/LFG/LFGHandler.cpp `WorldSession::SendMeetingstoneFailed`
/// (:141-142) — `WorldPacket data(SMSG_MEETINGSTONE_JOINFAILED, 1); data << uint8(status);`
#[must_use]
pub fn join_failed(status: u8) -> (ServerOpcode, Vec<u8>) {
    (SMSG_MEETINGSTONE_JOINFAILED, vec![status])
}

/// Builds `SMSG_MEETINGSTONE_MEMBER_ADDED` — a FULL 8-byte guid, not a packed one.
///
/// upstream: classic/src/game/LFG/LFGMgr.cpp `LFGMgr::BuildMemberAddedPacket` (:297-298) —
/// `data.Initialize(SMSG_MEETINGSTONE_MEMBER_ADDED, 8); data << uint64(plrGuid);`
#[must_use]
pub fn member_added(player: u64) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_MEETINGSTONE_MEMBER_ADDED,
        player.to_le_bytes().to_vec(),
    )
}

/// Builds `SMSG_MEETINGSTONE_IN_PROGRESS` — an empty body; the group is still waiting.
///
/// upstream: classic/src/game/LFG/LFGMgr.cpp `LFGMgr::BuildInProgressPacket` (:303) —
/// `data.Initialize(SMSG_MEETINGSTONE_IN_PROGRESS, 0);`
#[must_use]
pub fn in_progress() -> (ServerOpcode, Vec<u8>) {
    (SMSG_MEETINGSTONE_IN_PROGRESS, Vec::new())
}

/// Builds `SMSG_MEETINGSTONE_COMPLETE` — an empty body; the group filled.
///
/// upstream: classic/src/game/LFG/LFGMgr.cpp `LFGMgr::BuildCompletePacket` (:308) —
/// `data.Initialize(SMSG_MEETINGSTONE_COMPLETE, 0);`
#[must_use]
pub fn complete() -> (ServerOpcode, Vec<u8>) {
    (SMSG_MEETINGSTONE_COMPLETE, Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Five bytes: the area word then the status byte, in that order. A `u32` status would make
    /// it eight and a `u16` area six, so the length alone separates the plausible wrong shapes.
    #[test]
    fn the_queue_status_is_an_area_word_then_one_byte() {
        // Arrange / Act: Deadmines' meeting stone area, joined.
        let (opcode, body) = setqueue(1581, STATUS_JOINED_QUEUE);

        // Assert
        assert_eq!(opcode, SMSG_MEETINGSTONE_SETQUEUE);
        assert_eq!(body.len(), 5, "4 + 1, the size the reference reserves");
        assert_eq!(body.get(0..4), Some(&1581_u32.to_le_bytes()[..]));
        assert_eq!(body.get(4), Some(&1));
    }

    /// A status this port does not produce today still rides out — the field is a `uint8` the
    /// reference never range-checks, and three of the six `MeetingstoneQueueStatus` members have
    /// no caller here yet.
    #[test]
    fn a_status_the_port_does_not_yet_send_is_still_expressible() {
        // Arrange / Act
        for status in [
            STATUS_PARTY_MEMBER_LEFT_LFG,
            STATUS_PARTY_MEMBER_REMOVED,
            STATUS_LOOKING_FOR_NEW_PARTY,
        ] {
            let (_, body) = setqueue(0, status);

            // Assert
            assert_eq!(body.get(4), Some(&status));
        }
    }

    /// The refusal is one byte and the constants are the header's, not memory's.
    #[test]
    fn the_join_failure_is_one_byte_with_the_headers_codes() {
        // Arrange / Act / Assert
        assert_eq!(
            join_failed(FAIL_PARTYLEADER),
            (SMSG_MEETINGSTONE_JOINFAILED, vec![1])
        );
        assert_eq!(join_failed(FAIL_FULL_GROUP).1, vec![2]);
        assert_eq!(join_failed(FAIL_RAID_GROUP).1, vec![3]);
        assert_eq!(STATUS_LEAVE_QUEUE, 0, "LFGDefines.h:52");
        assert_eq!(STATUS_NONE, 5, "LFGDefines.h:57 — 5, not 4");
    }

    /// The member-added notice is a FULL guid: eight bytes with the zero octets kept, not the
    /// packed form the spell and movement paths use.
    #[test]
    fn a_member_added_notice_is_a_full_eight_byte_guid() {
        // Arrange / Act: a guid with six zero bytes, which a packed encoding would shrink to two.
        let (opcode, body) = member_added(0x0000_0000_0000_002A);

        // Assert
        assert_eq!(opcode, SMSG_MEETINGSTONE_MEMBER_ADDED);
        assert_eq!(body, vec![0x2A, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            body.len(),
            8,
            "the reference reserves 8 and writes a uint64"
        );
    }

    /// The two progress notices carry nothing at all — they are opcode-only.
    #[test]
    fn the_progress_notices_have_no_body() {
        // Arrange / Act
        let (progress_opcode, progress) = in_progress();
        let (complete_opcode, complete_body) = complete();

        // Assert
        assert_eq!(progress_opcode, SMSG_MEETINGSTONE_IN_PROGRESS);
        assert!(progress.is_empty());
        assert_eq!(complete_opcode, SMSG_MEETINGSTONE_COMPLETE);
        assert!(complete_body.is_empty());
        assert_ne!(
            progress_opcode, complete_opcode,
            "same empty body, different opcode — the number is the whole message"
        );
    }
}
