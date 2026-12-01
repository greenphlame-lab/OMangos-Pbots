//! The two answers to `CMSG_RESET_INSTANCES` — the reset happened, or it did not — and the
//! countdown warning a scheduled raid reset broadcasts ahead of itself.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_RAID_INSTANCE_MESSAGE` `0x2FA` | `u32` warning kind + `u32` map id + `u32` seconds left |
//! | `SMSG_INSTANCE_RESET` `0x31E` | `u32` map id |
//! | `SMSG_INSTANCE_RESET_FAILED` `0x31F` | `u32` reason + `u32` map id |
//!
//! ## The reset warning counts SECONDS; its travelling companion counts milliseconds
//!
//! `Player::SendInstanceResetWarning` writes `uint32(time)` in seconds. The
//! `SMSG_RAID_GROUP_ONLY` that goes out alongside it during a global reset writes a millisecond
//! countdown. The two packets are sent from the same event and disagree about their unit; that is
//! the reference's own inconsistency, kept.
//!
//! ## The failure reserves four bytes and writes eight
//!
//! `WorldPacket data(SMSG_INSTANCE_RESET_FAILED, 4); data << uint32(reason); data << uint32(MapId);`
//! — a textbook reserve hint that is not a body size, and the reason the two packets look like the
//! same one-word body if you read only the `Initialize` calls. They are not: the failure carries
//! the map id **second**, after a reason word the success has no room for at all.
//!
//! ## The reason codes live in a comment, not an enum
//!
//! The reference has no `enum` for the reason: `Player::SendResetInstanceFailed` documents three
//! values in a `// TODO: find what other fail reasons there are besides players in the instance`
//! block, and only ever sends the first. They are transcribed as constants here because a bare `0`
//! at a call site says nothing, but the field is a plain `uint32` and the reference validates it
//! nowhere.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::SendResetInstanceSuccess` (:16504-16509)
//! and `Player::SendResetInstanceFailed` (:16511-16521).

use crate::opcodes::{
    SMSG_INSTANCE_RESET, SMSG_INSTANCE_RESET_FAILED, SMSG_RAID_INSTANCE_MESSAGE, ServerOpcode,
};

/// "At least one player is in the instance" — the only reason 1.12 ever sends, and the only one
/// this port can raise.
/// upstream: classic/src/game/Entities/Player.cpp:16514 — `// 0 - at least one player is in the
/// instance`.
pub const RESET_FAILED_PLAYER_INSIDE: u32 = 0;

/// "At least one player is offline". Documented by the reference and never sent by it.
/// upstream: classic/src/game/Entities/Player.cpp:16515.
pub const RESET_FAILED_PLAYER_OFFLINE: u32 = 1;

/// "At least one player is trying to enter the instance (being teleported in)". Documented by the
/// reference and never sent by it.
/// upstream: classic/src/game/Entities/Player.cpp:16516.
pub const RESET_FAILED_PLAYER_ENTERING: u32 = 2;

/// Builds `SMSG_INSTANCE_RESET` — one map id, and the client re-reads its lockouts.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendResetInstanceSuccess` (:16506-16507)
/// — `WorldPacket data(SMSG_INSTANCE_RESET, 4); data << uint32(MapId);`
#[must_use]
pub fn instance_reset(map_id: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_INSTANCE_RESET, map_id.to_le_bytes().to_vec())
}

/// Builds `SMSG_INSTANCE_RESET_FAILED` — the reason FIRST, then the map id.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendResetInstanceFailed` (:16517-16519)
/// — `WorldPacket data(SMSG_INSTANCE_RESET_FAILED, 4); data << uint32(reason);
/// data << uint32(MapId);`
#[must_use]
pub fn instance_reset_failed(reason: u32, map_id: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&reason.to_le_bytes());
    body.extend_from_slice(&map_id.to_le_bytes());
    (SMSG_INSTANCE_RESET_FAILED, body)
}

/// `SMSG_RAID_INSTANCE_MESSAGE` — "this raid resets in N seconds".
///
/// `kind` is `RAID_INSTANCE_WARNING_HOURS` / `_MIN` / `_MIN_SOON`, chosen by the caller from the
/// remaining time; the field is a plain `uint32` the reference never validates.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendInstanceResetWarning`
/// (:18228-18232) — `data << uint32(type); data << uint32(mapid); data << uint32(time);`
#[must_use]
pub fn raid_instance_message(kind: u32, map: u32, seconds_left: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&kind.to_le_bytes());
    body.extend_from_slice(&map.to_le_bytes());
    body.extend_from_slice(&seconds_left.to_le_bytes());
    (SMSG_RAID_INSTANCE_MESSAGE, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The success is the map id alone. Deadmines is map 36.
    #[test]
    fn a_successful_reset_is_the_map_id_alone() {
        // Arrange
        let expected: [u8; 4] = [0x24, 0x00, 0x00, 0x00];

        // Act
        let (opcode, body) = instance_reset(36);

        // Assert
        assert_eq!(opcode, SMSG_INSTANCE_RESET);
        assert_eq!(body.len(), 4);
        assert_eq!(body, expected);
    }

    /// The failure is EIGHT bytes despite reserving four, and the reason comes first. Both fields
    /// are asserted by position: a transposed pair would still be eight bytes.
    #[test]
    fn a_failed_reset_is_the_reason_then_the_map_and_twice_the_reserved_size() {
        // Arrange
        let expected: [u8; 8] = [
            0x00, 0x00, 0x00, 0x00, // uint32 reason = 0, a player is inside
            0x24, 0x00, 0x00, 0x00, // uint32 MapId = 36
        ];

        // Act
        let (opcode, body) = instance_reset_failed(RESET_FAILED_PLAYER_INSIDE, 36);

        // Assert
        assert_eq!(opcode, SMSG_INSTANCE_RESET_FAILED);
        assert_eq!(body.len(), 8, "the reference reserves 4 and writes 8");
        assert_eq!(body, expected);
    }

    /// The reason really is the first word: a non-zero one moves, and the map id does not.
    #[test]
    fn the_reason_occupies_the_first_word_and_the_map_the_second() {
        // Arrange / Act
        let (_, body) = instance_reset_failed(RESET_FAILED_PLAYER_ENTERING, 36);

        // Assert
        assert_eq!(body.get(0..4), Some(&2_u32.to_le_bytes()[..]));
        assert_eq!(body.get(4..8), Some(&36_u32.to_le_bytes()[..]));
        assert_eq!(RESET_FAILED_PLAYER_OFFLINE, 1, "the value between them");
    }

    /// The success and the failure are not the same packet with a different opcode: the success
    /// has no room for a reason word at all.
    #[test]
    fn the_success_is_half_the_failure_and_carries_no_reason() {
        // Arrange / Act
        let (_, success) = instance_reset(36);
        let (_, failure) = instance_reset_failed(RESET_FAILED_PLAYER_INSIDE, 36);

        // Assert
        assert_eq!(success.len() * 2, failure.len());
        assert_eq!(success, failure.get(4..).expect("the map id word"));
    }
}
