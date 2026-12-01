//! The battleground queue and scoreboard packets.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_BATTLEFIELD_LIST` `0x23C` | in  | `u32` map id |
//! | `SMSG_BATTLEFIELD_LIST` `0x23D` | out | see [`battlefield_list`] |
//! | `CMSG_BATTLEFIELD_STATUS` `0x2D3` | in  | empty |
//! | `SMSG_BATTLEFIELD_STATUS` `0x2D4` | out | see [`battlefield_status`] |
//! | `CMSG_BATTLEFIELD_PORT` `0x2D5` | in  | `u32` map id + `u8` action |
//! | `CMSG_BATTLEMASTER_HELLO` `0x2D7` | in  | `u64` battlemaster guid |
//! | `MSG_PVP_LOG_DATA` `0x2E0` | in  | empty |
//! | `MSG_PVP_LOG_DATA` `0x2E0` | out | see [`pvp_log_data`] |
//! | `CMSG_LEAVE_BATTLEFIELD` `0x2E1` | in  | `u32` map id |
//! | `CMSG_AREA_SPIRIT_HEALER_QUERY` `0x2E2` | in  | `u64` healer guid |
//! | `CMSG_AREA_SPIRIT_HEALER_QUEUE` `0x2E3` | in  | `u64` healer guid |
//! | `SMSG_AREA_SPIRIT_HEALER_TIME` `0x2E4` | out | `u64` healer guid + `u32` ms |
//! | `SMSG_GROUP_JOINED_BATTLEGROUND` `0x2E8` | out | see [`group_joined_battleground`] |
//! | `MSG_BATTLEGROUND_PLAYER_POSITIONS` `0x2E9` | in  | empty |
//! | `MSG_BATTLEGROUND_PLAYER_POSITIONS` `0x2E9` | out | see [`player_positions`] |
//! | `SMSG_BATTLEGROUND_PLAYER_JOINED` `0x2EC` | out | `u64` player guid |
//! | `SMSG_BATTLEGROUND_PLAYER_LEFT` `0x2ED` | out | `u64` player guid |
//! | `CMSG_BATTLEMASTER_JOIN` `0x2EE` | in  | see [`BattlemasterJoin`] |
//!
//! Three of the inbound opcodes have an **empty body** and so no reader here:
//! `CMSG_BATTLEFIELD_STATUS`, `MSG_PVP_LOG_DATA` and `MSG_BATTLEGROUND_PLAYER_POSITIONS` all take
//! `WorldPacket& /*recv_data*/` upstream and read nothing at all.
//!
//! ## `SMSG_BATTLEFIELD_STATUS` is two packets under one opcode
//!
//! `BuildBattleGroundStatusPacket` returns early for `statusId == 0 || !bgExists` and sends
//! **eight bytes** — the queue slot and a zero, nothing else. Anything else sends a 25-to-29 byte
//! body whose tail length depends on the status: two time words while queued, ONE while invited,
//! two while in progress. The status word is a `uint32`, not the `u8` the typed model uses, and
//! the cleared form carries a literal `0` where that model puts the battleground's map id.
//!
//! ## `MSG_PVP_LOG_DATA`'s header is one byte or two
//!
//! `if (bg->GetStatus() != STATUS_WAIT_LEAVE) data << uint8(0); else { data << uint8(1); data <<
//! uint8(bg->GetWinner()); }` — the winner byte exists only on an ended match, so the player count
//! that follows sits at a different offset in the two cases and every row after it moves with it.
//!
//! Each row then ends with a **count-prefixed** run of battleground-specific words: seven for
//! Alterac Valley, two for Warsong Gulch and Arathi Basin, and a lone `0` for anything else. The
//! count is part of the row, so a row with the wrong count slides every later row.

use std::io;

use crate::opcodes::{
    MSG_BATTLEGROUND_PLAYER_POSITIONS, MSG_PVP_LOG_DATA, SMSG_AREA_SPIRIT_HEALER_TIME,
    SMSG_BATTLEFIELD_LIST, SMSG_BATTLEFIELD_STATUS, SMSG_BATTLEGROUND_PLAYER_JOINED,
    SMSG_BATTLEGROUND_PLAYER_LEFT, SMSG_GROUP_JOINED_BATTLEGROUND, ServerOpcode,
};
use crate::primitives::{read_u8, read_u32_le, read_u64_le};

/// `STATUS_WAIT_QUEUE` — waiting in the queue.
/// upstream: classic/src/game/BattleGround/BattleGround.h:127.
pub const STATUS_WAIT_QUEUE: u32 = 1;
/// `STATUS_WAIT_JOIN` — invited, the "Enter Battle" button is up.
/// upstream: BattleGround.h:128.
pub const STATUS_WAIT_JOIN: u32 = 2;
/// `STATUS_IN_PROGRESS` — inside a running match. upstream: BattleGround.h:129.
pub const STATUS_IN_PROGRESS: u32 = 3;

/// Which of `BuildBattleGroundStatusPacket`'s three `switch (statusId)` arms to write, and the
/// time words that arm carries.
///
/// upstream: classic/src/game/BattleGround/BattleGroundMgr.cpp
/// `BattleGroundMgr::BuildBattleGroundStatusPacket` (:104-120).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BattlefieldStatus {
    /// `STATUS_WAIT_QUEUE`: two words.
    Queued {
        /// Average wait, milliseconds.
        average_wait_ms: u32,
        /// Time already spent in the queue, milliseconds — the reference's own comment notes the
        /// client only refreshes this once a minute.
        elapsed_ms: u32,
    },
    /// `STATUS_WAIT_JOIN`: **one** word. This is the arm whose tail is shorter than its
    /// neighbours', and writing two here is four bytes the client does not expect.
    Invited {
        /// Time until the invitation lapses, milliseconds.
        remove_from_queue_ms: u32,
    },
    /// `STATUS_IN_PROGRESS`: two words.
    InProgress {
        /// Time until the auto-leave, milliseconds: `0` at the start, 120000 once the match ends.
        auto_leave_ms: u32,
        /// Time since the match started, milliseconds.
        since_start_ms: u32,
    },
}

impl BattlefieldStatus {
    /// The `uint32 statusId` word this arm writes.
    const fn status_id(self) -> u32 {
        match self {
            Self::Queued { .. } => STATUS_WAIT_QUEUE,
            Self::Invited { .. } => STATUS_WAIT_JOIN,
            Self::InProgress { .. } => STATUS_IN_PROGRESS,
        }
    }
}

/// One scoreboard row of `MSG_PVP_LOG_DATA`.
///
/// upstream: classic/src/game/BattleGround/BattleGroundMgr.cpp
/// `BattleGroundMgr::BuildPvpLogDataPacket` (:145-186).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PvpScoreRow {
    /// The player's FULL guid, not packed.
    pub player: u64,
    /// The visual honor rank. The reference substitutes **4** when the player is not online
    /// (`plr ? plr->GetHonorRankInfo().rank : 4`), which is a real value on the wire and not a
    /// sentinel.
    pub honor_rank: u32,
    /// Killing blows.
    pub killing_blows: u32,
    /// Honorable kills.
    pub honorable_kills: u32,
    /// Deaths.
    pub deaths: u32,
    /// Bonus honor.
    pub bonus_honor: u32,
    /// The battleground-specific counters, in wire order. Written **count-prefixed**: seven words
    /// for Alterac Valley, two for Warsong Gulch and Arathi Basin, and an empty list for anything
    /// else — which the reference writes as a bare `uint32(0)`, the same bytes as an empty list.
    pub extra: Vec<u32>,
}

/// Builds `SMSG_BATTLEGROUND_PLAYER_JOINED` — one FULL guid.
///
/// upstream: classic/src/game/BattleGround/BattleGroundMgr.cpp
/// `BattleGroundMgr::BuildPlayerJoinedBattleGroundPacket` (:257-258) —
/// `data.Initialize(SMSG_BATTLEGROUND_PLAYER_JOINED, 8); data << player->GetObjectGuid();`
#[must_use]
pub fn player_joined(player: u64) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_BATTLEGROUND_PLAYER_JOINED,
        player.to_le_bytes().to_vec(),
    )
}

/// Builds `SMSG_BATTLEGROUND_PLAYER_LEFT` — the same body under a different opcode.
///
/// upstream: classic/src/game/BattleGround/BattleGroundMgr.cpp
/// `BattleGroundMgr::BuildPlayerLeftBattleGroundPacket` (:245-246).
#[must_use]
pub fn player_left(player: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_BATTLEGROUND_PLAYER_LEFT, player.to_le_bytes().to_vec())
}

/// Builds `SMSG_BATTLEFIELD_LIST` — the battlemaster's "which instance?" dialog.
///
/// The `0` byte after the map id is the reference's `uint8(0x00) // min level offset`. The
/// instance list is count-prefixed with a `u32`, and an empty list is what makes the client offer
/// only "First Available".
///
/// upstream: classic/src/game/BattleGround/BattleGroundQueue.cpp
/// `BattleGroundQueue::BuildBattleGroundListPacket` (:1172-1189).
#[must_use]
pub fn battlefield_list(
    battlemaster: u64,
    map_id: u32,
    client_instance_ids: &[u32],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(17 + client_instance_ids.len() * 4);
    body.extend_from_slice(&battlemaster.to_le_bytes());
    body.extend_from_slice(&map_id.to_le_bytes());
    body.push(0); // min level offset
    body.extend_from_slice(
        &u32::try_from(client_instance_ids.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    for &id in client_instance_ids {
        body.extend_from_slice(&id.to_le_bytes());
    }
    (SMSG_BATTLEFIELD_LIST, body)
}

/// Builds the CLEARED `SMSG_BATTLEFIELD_STATUS` — the queue slot and a literal zero, and nothing
/// else.
///
/// This is the reference's early return, and it is a genuinely different packet from
/// [`battlefield_status`]: eight bytes against twenty-five or more, with a `0` where the full form
/// puts the battleground's map id.
///
/// upstream: classic/src/game/BattleGround/BattleGroundMgr.cpp
/// `BattleGroundMgr::BuildBattleGroundStatusPacket` (:89-95) — `if (statusId == 0 || !bgExists) {
/// data.Initialize(SMSG_BATTLEFIELD_STATUS, 4 * 2); data << uint32(queueSlot); data << uint32(0);
/// return; }`
#[must_use]
pub fn battlefield_status_cleared(queue_slot: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&queue_slot.to_le_bytes());
    body.extend_from_slice(&0_u32.to_le_bytes());
    (SMSG_BATTLEFIELD_STATUS, body)
}

/// Builds the full `SMSG_BATTLEFIELD_STATUS`.
///
/// The status is a `uint32` and the tail length varies with it — see [`BattlefieldStatus`].
///
/// upstream: classic/src/game/BattleGround/BattleGroundMgr.cpp
/// `BattleGroundMgr::BuildBattleGroundStatusPacket` (:97-120).
#[must_use]
pub fn battlefield_status(
    queue_slot: u32,
    map_id: u32,
    client_instance_id: u32,
    status: BattlefieldStatus,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(29);
    body.extend_from_slice(&queue_slot.to_le_bytes());
    body.extend_from_slice(&map_id.to_le_bytes());
    body.push(0); // the reference's `uint8(0) // Unknown`
    body.extend_from_slice(&client_instance_id.to_le_bytes());
    body.extend_from_slice(&status.status_id().to_le_bytes());
    match status {
        BattlefieldStatus::Queued {
            average_wait_ms,
            elapsed_ms,
        } => {
            body.extend_from_slice(&average_wait_ms.to_le_bytes());
            body.extend_from_slice(&elapsed_ms.to_le_bytes());
        }
        // ONE word, unlike its two neighbours.
        BattlefieldStatus::Invited {
            remove_from_queue_ms,
        } => body.extend_from_slice(&remove_from_queue_ms.to_le_bytes()),
        BattlefieldStatus::InProgress {
            auto_leave_ms,
            since_start_ms,
        } => {
            body.extend_from_slice(&auto_leave_ms.to_le_bytes());
            body.extend_from_slice(&since_start_ms.to_le_bytes());
        }
    }
    (SMSG_BATTLEFIELD_STATUS, body)
}

/// Builds `MSG_PVP_LOG_DATA` — the scoreboard.
///
/// `winner` is `Some(code)` only once the match has ended (`GetStatus() == STATUS_WAIT_LEAVE`),
/// and that is what decides whether the header is one byte or two.
///
/// upstream: classic/src/game/BattleGround/BattleGroundMgr.cpp
/// `BattleGroundMgr::BuildPvpLogDataPacket` (:131-186).
#[must_use]
pub fn pvp_log_data(winner: Option<u8>, rows: &[PvpScoreRow]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(6 + rows.len() * 40);
    match winner {
        Some(code) => {
            body.push(1);
            body.push(code);
        }
        None => body.push(0),
    }
    body.extend_from_slice(&u32::try_from(rows.len()).unwrap_or(u32::MAX).to_le_bytes());
    for row in rows {
        body.extend_from_slice(&row.player.to_le_bytes());
        body.extend_from_slice(&row.honor_rank.to_le_bytes());
        body.extend_from_slice(&row.killing_blows.to_le_bytes());
        body.extend_from_slice(&row.honorable_kills.to_le_bytes());
        body.extend_from_slice(&row.deaths.to_le_bytes());
        body.extend_from_slice(&row.bonus_honor.to_le_bytes());
        body.extend_from_slice(&u32::try_from(row.extra.len()).unwrap_or(0).to_le_bytes());
        for &value in &row.extra {
            body.extend_from_slice(&value.to_le_bytes());
        }
    }
    (MSG_PVP_LOG_DATA, body)
}

/// `BG_GROUP_JOIN_STATUS_DESERTERS` — you or a party member carries the Deserter debuff.
/// upstream: classic/src/game/BattleGround/BattleGroundDefines.h:44.
pub const BG_GROUP_JOIN_STATUS_DESERTERS: i32 = -2;

/// `BG_GROUP_JOIN_STATUS_NOT_ELIGIBLE` — the group queued, but this member cannot play.
/// upstream: classic/src/game/BattleGround/BattleGroundDefines.h:45.
pub const BG_GROUP_JOIN_STATUS_NOT_ELIGIBLE: i32 = -1;

/// Builds `SMSG_GROUP_JOINED_BATTLEGROUND` — one `int32`, and which number it is depends on the
/// outcome.
///
/// The reference `switch`es on the join status and writes **the status itself** for a refusal but
/// **the battleground's map id** for `BG_GROUP_JOIN_STATUS_SUCCESS` (which is `0`, so writing the
/// status there would send a literal zero and name no battleground). Both arms are the same four
/// bytes, so this takes the word rather than the status: pass
/// [`BG_GROUP_JOIN_STATUS_DESERTERS`] / [`BG_GROUP_JOIN_STATUS_NOT_ELIGIBLE`] to refuse, or the
/// map id to accept.
///
/// The `switch` has no `default`, so the remaining statuses (`-7..=-3`, all arena-era) write
/// **nothing at all** and leave a zero-length body. Classic never sends one.
///
/// upstream: classic/src/game/BattleGround/BattleGroundMgr.cpp
/// `BattleGroundMgr::BuildGroupJoinedBattlegroundPacket` (:196-209).
#[must_use]
pub fn group_joined_battleground(code: i32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_GROUP_JOINED_BATTLEGROUND, code.to_le_bytes().to_vec())
}

/// Builds `SMSG_AREA_SPIRIT_HEALER_TIME` — how long until the healer's next mass resurrection.
///
/// The guid is the **healer's**, not the asking player's, and it is a full guid. The reference
/// sources the time from the healer's channelled spell (`GetCastedTime()`) and sends `0` when it
/// is not channelling, which is a real value here rather than "unknown".
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SendAreaSpiritHealerQueryOpcode`
/// (:2700-2709) — `data << ObjectGuid(GetObjectGuid()); data << uint32(next_resurrect);`
#[must_use]
pub fn area_spirit_healer_time(healer: u64, next_resurrect_ms: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&healer.to_le_bytes());
    body.extend_from_slice(&next_resurrect_ms.to_le_bytes());
    (SMSG_AREA_SPIRIT_HEALER_TIME, body)
}

/// Builds `MSG_BATTLEGROUND_PLAYER_POSITIONS` — the minimap dots for the viewer's own team plus
/// the flag carrier's arrow.
///
/// The count is written first and back-patched upstream (`data.put<uint32>(countPos, count)`),
/// which is the same bytes as counting first here. The carrier is a `u8` present-flag followed by
/// its row only when set, so an absent carrier is ONE byte and not a zeroed row.
///
/// Alterac Valley and Arathi Basin take the reference's other arm and send an empty list with no
/// carrier — the same five bytes this builds for `(&[], None)`.
///
/// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
/// `WorldSession::HandleBattleGroundPlayerPositionsOpcode` (:257-319).
#[must_use]
pub fn player_positions(
    mates: &[(u64, f32, f32)],
    carrier: Option<(u64, f32, f32)>,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + mates.len() * 16 + 1 + 16);
    body.extend_from_slice(&u32::try_from(mates.len()).unwrap_or(u32::MAX).to_le_bytes());
    for &(guid, x, y) in mates {
        body.extend_from_slice(&guid.to_le_bytes());
        body.extend_from_slice(&x.to_le_bytes());
        body.extend_from_slice(&y.to_le_bytes());
    }
    body.push(u8::from(carrier.is_some()));
    if let Some((guid, x, y)) = carrier {
        body.extend_from_slice(&guid.to_le_bytes());
        body.extend_from_slice(&x.to_le_bytes());
        body.extend_from_slice(&y.to_le_bytes());
    }
    (MSG_BATTLEGROUND_PLAYER_POSITIONS, body)
}

/// One `CMSG_BATTLEMASTER_JOIN` body.
///
/// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
/// `WorldSession::HandleBattlemasterJoinOpcode` (:100-103).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BattlemasterJoin {
    /// The battlemaster clicked. The reference drops the request unless this is a creature on the
    /// player's map with the battlemaster npcflag (`GetMap()->GetCreature(guid)` +
    /// `isBattleMaster()`); the check is the world's, not the parser's.
    pub battlemaster: u64,
    /// The battleground's map id. A plain `uint32`: the reference hands it to
    /// `GetBattleGroundTypeIdByMapId` and logs an error for an unknown one, well after parsing.
    pub map_id: u32,
    /// The running instance the player picked out of `SMSG_BATTLEFIELD_LIST`, or `0` for
    /// "First Available".
    pub instance_id: u32,
    /// Non-zero to queue the whole party. The reference reads a plain `uint8` and tests it for
    /// truth (`if (joinAsGroup && group)`), so every non-zero byte means the same thing.
    pub join_as_group: u8,
}

/// Parses a `CMSG_BATTLEMASTER_JOIN` body: guid, map, instance, join-as-group.
///
/// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
/// `WorldSession::HandleBattlemasterJoinOpcode` (:100-103) — `recv_data >> guid; recv_data >>
/// mapId; recv_data >> instanceId; recv_data >> joinAsGroup;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 17 bytes it must carry.
pub fn read_battlemaster_join(body: &[u8]) -> io::Result<BattlemasterJoin> {
    let mut cursor = body;
    Ok(BattlemasterJoin {
        battlemaster: read_u64_le(&mut cursor)?,
        map_id: read_u32_le(&mut cursor)?,
        instance_id: read_u32_le(&mut cursor)?,
        join_as_group: read_u8(&mut cursor)?,
    })
}

/// Parses a `CMSG_BATTLEMASTER_HELLO` body: the battlemaster's guid.
///
/// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
/// `WorldSession::HandleBattlemasterHelloOpcode` (:38-39) — `ObjectGuid guid; recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_battlemaster_hello(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// Parses a `CMSG_BATTLEFIELD_LIST` body: the battleground's map id, unvalidated.
///
/// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
/// `WorldSession::HandleBattlefieldListOpcode` (:342-343) — `uint32 mapId; recv_data >> mapId;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the word it must carry.
pub fn read_battlefield_list(body: &[u8]) -> io::Result<u32> {
    read_u32_le(&mut &body[..])
}

/// Parses a `CMSG_LEAVE_BATTLEFIELD` body: the map the client thinks it is leaving.
///
/// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
/// `WorldSession::HandleLeaveBattlefieldOpcode` (:512-513) — `uint32 mapId; recv_data >> mapId;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the word it must carry.
pub fn read_leave_battlefield(body: &[u8]) -> io::Result<u32> {
    read_u32_le(&mut &body[..])
}

/// Parses a `CMSG_BATTLEFIELD_PORT` body: `(map id, action)`.
///
/// **The map comes first and the action second** — the reference DECLARES `uint8 action` above
/// `uint32 mapId` and then reads `recv_data >> mapId >> action`, so declaration order is not wire
/// order and transcribing the declarations gives a body five bytes long and wrong. `action` is
/// a plain `uint8`: the reference reads it unvalidated and only then rejects anything but `0` or
/// `1`, so a bad value must reach the handler rather than kill the frame here.
///
/// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
/// `WorldSession::HandleBattlefieldPortOpcode` (:370-373).
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 5 bytes it must carry.
pub fn read_battlefield_port(body: &[u8]) -> io::Result<(u32, u8)> {
    let mut cursor = body;
    let map_id = read_u32_le(&mut cursor)?;
    let action = read_u8(&mut cursor)?;
    Ok((map_id, action))
}

/// Parses a `CMSG_AREA_SPIRIT_HEALER_QUERY` or `CMSG_AREA_SPIRIT_HEALER_QUEUE` body: the healer's
/// guid. The two opcodes share this layout exactly — both handlers read one `ObjectGuid` and
/// nothing else.
///
/// upstream: classic/src/game/BattleGround/BattleGroundHandler.cpp
/// `WorldSession::HandleAreaSpiritHealerQueryOpcode` (:604-605) /
/// `WorldSession::HandleAreaSpiritHealerQueueOpcode` (:626-627).
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_area_spirit_healer(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both roster notices are one FULL guid — same eight bytes, different opcode. The opcode IS
    /// the message here, so the test asserts they differ.
    #[test]
    fn the_roster_notices_share_a_body_and_differ_only_in_opcode() {
        // Arrange / Act
        let guid = 0xF130_0000_0001_2345_u64;
        let (joined_opcode, joined) = player_joined(guid);
        let (left_opcode, left) = player_left(guid);

        // Assert
        assert_eq!(joined, guid.to_le_bytes().to_vec());
        assert_eq!(joined, left);
        assert_eq!(joined.len(), 8, "a full guid, not a packed one");
        assert_eq!(joined_opcode, SMSG_BATTLEGROUND_PLAYER_JOINED);
        assert_eq!(left_opcode, SMSG_BATTLEGROUND_PLAYER_LEFT);
        assert_ne!(joined_opcode, left_opcode);
    }

    /// The list, with **two** instance ids so the count's width is pinned by where the second one
    /// lands. The `0` byte between the map id and the count is the reference's min-level offset,
    /// and dropping it would leave the count aligned one byte early.
    #[test]
    fn the_battlefield_list_is_guid_map_a_zero_byte_then_a_counted_run() {
        // Arrange / Act: Warsong Gulch is map 489.
        let (opcode, body) = battlefield_list(0x2A, 489, &[3, 7]);

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&0x2A_u64.to_le_bytes());
        expected.extend_from_slice(&489_u32.to_le_bytes());
        expected.push(0);
        expected.extend_from_slice(&2_u32.to_le_bytes());
        expected.extend_from_slice(&3_u32.to_le_bytes());
        expected.extend_from_slice(&7_u32.to_le_bytes());
        assert_eq!(opcode, SMSG_BATTLEFIELD_LIST);
        assert_eq!(body, expected);
    }

    /// No advertised instances is a zero count, which is what makes the client offer only
    /// "First Available" — 17 bytes, not a shorter body with the count omitted.
    #[test]
    fn an_empty_battlefield_list_still_writes_its_zero_count() {
        // Arrange / Act
        let (_, body) = battlefield_list(0x2A, 489, &[]);

        // Assert
        assert_eq!(body.len(), 8 + 4 + 1 + 4);
        assert_eq!(body.get(13..17), Some(&0_u32.to_le_bytes()[..]));
    }

    /// The cleared status is EIGHT bytes and its second word is a literal `0`, not the
    /// battleground's map id. This is the reference's early return, and it is why
    /// [`battlefield_status_cleared`] is a separate function rather than a fourth enum arm.
    #[test]
    fn a_cleared_status_is_the_slot_and_a_literal_zero() {
        // Arrange / Act
        let (opcode, body) = battlefield_status_cleared(2);

        // Assert
        assert_eq!(opcode, SMSG_BATTLEFIELD_STATUS);
        assert_eq!(body, vec![2, 0, 0, 0, 0, 0, 0, 0]);
    }

    /// The queued form: 29 bytes with two trailing time words, and a `uint32` status — a `u8`
    /// status would make it 26 and slide both times.
    #[test]
    fn a_queued_status_writes_a_word_status_and_two_times() {
        // Arrange / Act
        let (_, body) = battlefield_status(
            0,
            489,
            0,
            BattlefieldStatus::Queued {
                average_wait_ms: 60_000,
                elapsed_ms: 15_000,
            },
        );

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&0_u32.to_le_bytes()); // queue slot
        expected.extend_from_slice(&489_u32.to_le_bytes()); // map id
        expected.push(0); // unknown
        expected.extend_from_slice(&0_u32.to_le_bytes()); // client instance id
        expected.extend_from_slice(&1_u32.to_le_bytes()); // STATUS_WAIT_QUEUE, as a WORD
        expected.extend_from_slice(&60_000_u32.to_le_bytes());
        expected.extend_from_slice(&15_000_u32.to_le_bytes());
        assert_eq!(body, expected);
        assert_eq!(body.len(), 4 + 4 + 1 + 4 + 4 + 4 + 4);
    }

    /// The invited form is FOUR BYTES SHORTER than the other two: one time word, not two. This is
    /// the arm a shared writer gets wrong, so it is asserted against the queued form's length.
    #[test]
    fn an_invited_status_writes_one_time_word_where_the_others_write_two() {
        // Arrange / Act
        let (_, invited) = battlefield_status(
            1,
            489,
            4,
            BattlefieldStatus::Invited {
                remove_from_queue_ms: 120_000,
            },
        );
        let (_, in_progress) = battlefield_status(
            1,
            489,
            4,
            BattlefieldStatus::InProgress {
                auto_leave_ms: 90_000,
                since_start_ms: 30_000,
            },
        );

        // Assert
        assert_eq!(invited.len(), 21, "17 header bytes + ONE time word");
        assert_eq!(in_progress.len(), 25, "17 header bytes + two time words");
        assert_eq!(invited.get(13..17), Some(&2_u32.to_le_bytes()[..]));
        assert_eq!(invited.get(17..21), Some(&120_000_u32.to_le_bytes()[..]));
        assert_eq!(in_progress.get(13..17), Some(&3_u32.to_le_bytes()[..]));
        // upstream: BattleGroundMgr.cpp `BuildBattleGroundStatusPacket`'s STATUS_IN_PROGRESS arm
        // writes time1 (the auto-leave countdown, `GetEndTime`) BEFORE time2 (`GetStartTime`).
        assert_eq!(in_progress.get(17..21), Some(&90_000_u32.to_le_bytes()[..]));
        assert_eq!(in_progress.get(21..25), Some(&30_000_u32.to_le_bytes()[..]));
        assert_eq!(
            invited.get(..13),
            in_progress.get(..13),
            "the two differ only in the status word and the tail after it"
        );
    }

    /// A live scoreboard's header is ONE byte, and there is no winner in it.
    #[test]
    fn a_live_scoreboard_header_is_one_byte() {
        // Arrange / Act
        let (opcode, body) = pvp_log_data(None, &[]);

        // Assert
        assert_eq!(opcode, MSG_PVP_LOG_DATA);
        assert_eq!(body, vec![0, 0, 0, 0, 0], "the flag byte then a zero count");
    }

    /// An ended scoreboard's header is TWO bytes, which moves the player count and every row with
    /// it. Asserted against the live form so the one-byte shift is explicit.
    #[test]
    fn an_ended_scoreboard_header_is_two_bytes_and_shifts_the_count() {
        // Arrange / Act: winner code 1.
        let (_, ended) = pvp_log_data(Some(1), &[]);
        let (_, live) = pvp_log_data(None, &[]);

        // Assert
        assert_eq!(ended, vec![1, 1, 0, 0, 0, 0]);
        assert_eq!(ended.len(), live.len() + 1);
    }

    /// **Two rows, with different extra-field counts.** Each row's tail is count-prefixed, so a
    /// row that miscounts slides the next one — which a single-row scoreboard cannot show. Here
    /// the first row is a Warsong Gulch pair and the second has none at all.
    #[test]
    fn each_scoreboard_row_carries_its_own_counted_tail() {
        // Arrange
        let rows = vec![
            PvpScoreRow {
                player: 0x11,
                honor_rank: 4,
                killing_blows: 3,
                honorable_kills: 5,
                deaths: 1,
                bonus_honor: 200,
                extra: vec![2, 1],
            },
            PvpScoreRow {
                player: 0x22,
                honor_rank: 0,
                killing_blows: 0,
                honorable_kills: 0,
                deaths: 9,
                bonus_honor: 0,
                extra: Vec::new(),
            },
        ];

        // Act
        let (_, body) = pvp_log_data(Some(0), &rows);

        // Assert
        let mut expected = vec![1_u8, 0];
        expected.extend_from_slice(&2_u32.to_le_bytes());
        expected.extend_from_slice(&0x11_u64.to_le_bytes());
        for word in [4_u32, 3, 5, 1, 200, 2, 2, 1] {
            expected.extend_from_slice(&word.to_le_bytes());
        }
        expected.extend_from_slice(&0x22_u64.to_le_bytes());
        for word in [0_u32, 0, 0, 9, 0, 0] {
            expected.extend_from_slice(&word.to_le_bytes());
        }
        assert_eq!(body, expected);
    }

    /// A row with no battleground-specific fields writes a bare zero count, which is the same
    /// bytes as the reference's `default:` arm (`data << (uint32)0;`).
    #[test]
    fn a_row_with_no_extra_fields_is_the_references_default_arm() {
        // Arrange / Act
        let row = PvpScoreRow {
            player: 0,
            honor_rank: 0,
            killing_blows: 0,
            honorable_kills: 0,
            deaths: 0,
            bonus_honor: 0,
            extra: Vec::new(),
        };
        let (_, body) = pvp_log_data(None, std::slice::from_ref(&row));

        // Assert: 1 header + 4 count + (8 + 5*4 + 4) row.
        assert_eq!(body.len(), 1 + 4 + 8 + 5 * 4 + 4);
        let at = body.len() - 4;
        assert_eq!(body.get(at..), Some(&0_u32.to_le_bytes()[..]));
    }

    /// A refusal writes the negative status code and SUCCESS writes the battleground's MAP ID —
    /// `BG_GROUP_JOIN_STATUS_SUCCESS` is `0`, so the reference deliberately does NOT write the
    /// status on that arm. Four bytes either way; only the number differs.
    #[test]
    fn the_group_join_reply_carries_a_status_to_refuse_and_a_map_id_to_accept() {
        // Arrange / Act
        let (deserter_opcode, deserter) = group_joined_battleground(BG_GROUP_JOIN_STATUS_DESERTERS);
        let (_, not_eligible) = group_joined_battleground(BG_GROUP_JOIN_STATUS_NOT_ELIGIBLE);
        // Warsong Gulch is map 489 = 0x01E9.
        let (_, success) = group_joined_battleground(489);

        // Assert
        assert_eq!(deserter_opcode, SMSG_GROUP_JOINED_BATTLEGROUND);
        assert_eq!(
            deserter,
            vec![0xFE, 0xFF, 0xFF, 0xFF],
            "-2 as a little-endian int32"
        );
        assert_eq!(not_eligible, vec![0xFF, 0xFF, 0xFF, 0xFF], "-1");
        assert_eq!(
            success,
            vec![0xE9, 0x01, 0x00, 0x00],
            "the map id, not a 0 status"
        );
        assert_eq!(deserter.len(), 4);
    }

    /// The healer time is the HEALER's full guid then the milliseconds — guid first, and eight
    /// bytes of it. A packed guid here would be two bytes and slide the time word.
    #[test]
    fn the_spirit_healer_time_is_a_full_guid_then_the_countdown() {
        // Arrange / Act
        let (opcode, body) = area_spirit_healer_time(0xF130_0000_0002_ABCD, 30_000);

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&0xF130_0000_0002_ABCD_u64.to_le_bytes());
        expected.extend_from_slice(&30_000_u32.to_le_bytes());
        assert_eq!(opcode, SMSG_AREA_SPIRIT_HEALER_TIME);
        assert_eq!(body, expected);
        assert_eq!(body.len(), 12, "8 + 4, as the reference reserves");
    }

    /// Two teammates and a flag carrier: the count is a `u32`, each row is `u64 + f32 + f32`, and
    /// the carrier rides behind a present-flag byte. Two rows are needed to pin the row stride —
    /// one row cannot tell a 16-byte row from a 20-byte one.
    #[test]
    fn the_position_list_is_a_counted_run_then_a_flagged_carrier() {
        // Arrange / Act
        let (opcode, body) = player_positions(
            &[(0x11, 1.0, 2.0), (0x22, -3.5, 4.25)],
            Some((0x33, 0.0, 512.0)),
        );

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&2_u32.to_le_bytes());
        expected.extend_from_slice(&0x11_u64.to_le_bytes());
        expected.extend_from_slice(&1.0_f32.to_le_bytes());
        expected.extend_from_slice(&2.0_f32.to_le_bytes());
        expected.extend_from_slice(&0x22_u64.to_le_bytes());
        expected.extend_from_slice(&(-3.5_f32).to_le_bytes());
        expected.extend_from_slice(&4.25_f32.to_le_bytes());
        expected.push(1);
        expected.extend_from_slice(&0x33_u64.to_le_bytes());
        expected.extend_from_slice(&0.0_f32.to_le_bytes());
        expected.extend_from_slice(&512.0_f32.to_le_bytes());
        assert_eq!(opcode, MSG_BATTLEGROUND_PLAYER_POSITIONS);
        assert_eq!(body, expected);
        assert_eq!(body.len(), 4 + 2 * 16 + 1 + 16);
    }

    /// No carrier is ONE byte, not a zeroed sixteen-byte row — and the AB/AV arm is exactly this
    /// with an empty list, the five bytes `uint32(0)` + `uint8(0)` the reference writes there.
    #[test]
    fn an_absent_carrier_costs_one_byte_and_the_default_arm_is_five() {
        // Arrange / Act
        let (_, none) = player_positions(&[], None);
        let (_, with_carrier) = player_positions(&[], Some((0x44, 1.0, 1.0)));

        // Assert
        assert_eq!(none, vec![0, 0, 0, 0, 0], "uint32(0) then uint8(0)");
        assert_eq!(with_carrier.len(), none.len() + 16);
    }

    /// The join body, in wire order: guid, map, instance, flag — 17 bytes. `join_as_group` stays a
    /// raw `u8`, because the reference tests it for truth rather than for equality with 1.
    #[test]
    fn the_join_request_reads_guid_map_instance_then_a_raw_flag_byte() {
        // Arrange: battlemaster 0xF130_0000_0000_0007, Warsong Gulch (489), instance 3, as group.
        let mut body = Vec::new();
        body.extend_from_slice(&0xF130_0000_0000_0007_u64.to_le_bytes());
        body.extend_from_slice(&489_u32.to_le_bytes());
        body.extend_from_slice(&3_u32.to_le_bytes());
        body.push(1);

        // Act
        let join = read_battlemaster_join(&body).expect("a 17-byte body parses");

        // Assert
        assert_eq!(body.len(), 17);
        assert_eq!(
            join,
            BattlemasterJoin {
                battlemaster: 0xF130_0000_0000_0007,
                map_id: 489,
                instance_id: 3,
                join_as_group: 1,
            }
        );
    }

    /// A `join_as_group` byte of `2` is a value the typed model's `read_bool_u8` PANICS on, and it
    /// arrives here as the integer it is. The reference reads a plain `uint8` and branches on
    /// `if (joinAsGroup && group)`, so `2` means the same as `1`; deciding that is the handler's
    /// job, not the parser's.
    #[test]
    fn a_join_flag_outside_zero_and_one_is_carried_through_rather_than_refused() {
        // Arrange
        let mut body = Vec::new();
        body.extend_from_slice(&0_u64.to_le_bytes());
        body.extend_from_slice(&489_u32.to_le_bytes());
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.push(2);

        // Act
        let join = read_battlemaster_join(&body).expect("the frame is well formed");

        // Assert
        assert_eq!(join.join_as_group, 2);
    }

    /// The port request is MAP FIRST, action second — the reverse of the reference's own
    /// declaration order, which is the transcription trap here.
    #[test]
    fn the_port_request_reads_the_map_before_the_action() {
        // Arrange: map 489, action 1 (enter battle).
        let mut body = Vec::new();
        body.extend_from_slice(&489_u32.to_le_bytes());
        body.push(1);

        // Act
        let (map_id, action) = read_battlefield_port(&body).expect("a 5-byte body parses");

        // Assert
        assert_eq!(body.len(), 5);
        assert_eq!(map_id, 489);
        assert_eq!(action, 1);
    }

    /// An action byte the reference rejects (`action != 0 && action != 1`) still PARSES — it is
    /// rejected in the handler, after reading, so the parser must hand it over rather than drop
    /// the frame. The typed model's `BattlefieldPortAction` enum cannot express it at all.
    #[test]
    fn an_out_of_range_port_action_parses_and_is_left_for_the_handler_to_refuse() {
        // Arrange / Act
        let mut body = Vec::new();
        body.extend_from_slice(&489_u32.to_le_bytes());
        body.push(7);
        let (map_id, action) = read_battlefield_port(&body).expect("the frame is well formed");

        // Assert
        assert_eq!((map_id, action), (489, 7));
    }

    /// The single-field requests: a bare map id, or a bare full guid. Grouped into one test
    /// because the point is that each reads ONE field and stops.
    #[test]
    fn the_single_field_requests_read_exactly_one_field() {
        // Arrange / Act / Assert
        assert_eq!(
            read_battlefield_list(&489_u32.to_le_bytes()).expect("4 bytes"),
            489
        );
        assert_eq!(
            read_leave_battlefield(&489_u32.to_le_bytes()).expect("4 bytes"),
            489
        );
        let guid = 0xF130_0000_0003_1337_u64;
        assert_eq!(
            read_battlemaster_hello(&guid.to_le_bytes()).expect("8 bytes"),
            guid
        );
        assert_eq!(
            read_area_spirit_healer(&guid.to_le_bytes()).expect("8 bytes"),
            guid
        );
    }

    /// A truncated body is an error, not a zero. A zero guid or map would resolve to nothing and
    /// look exactly like the server ignoring the click.
    #[test]
    fn truncated_request_bodies_are_refused_rather_than_read_as_zero() {
        // Arrange / Act / Assert
        assert!(read_battlefield_list(&[0x01, 0x02]).is_err());
        assert!(read_leave_battlefield(&[]).is_err());
        assert!(read_battlemaster_hello(&[0; 7]).is_err());
        assert!(read_area_spirit_healer(&[0; 7]).is_err());
        assert!(read_battlefield_port(&[0; 4]).is_err(), "no action byte");
        assert!(read_battlemaster_join(&[0; 16]).is_err(), "no flag byte");
    }
}
