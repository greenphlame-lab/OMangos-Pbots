//! The three client mirror-timer bars: fatigue, breath and feign death.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_START_MIRROR_TIMER` `0x1D9` | `u32` type + `u32` remaining + `u32` duration + `i32` scale + `u8` paused + `u32` spell id |
//! | `SMSG_STOP_MIRROR_TIMER` `0x1DB` | `u32` type |
//!
//! ## `SMSG_PAUSE_MIRROR_TIMER` `0x1DA` has no builder here, deliberately
//!
//! `Player::SendMirrorTimerPause` (`4 + 1`: `uint32 type`, `uint8 state`) exists in the reference
//! and **nothing calls it**. Its one would-be caller is commented out inside
//! `Player::SendMirrorTimers` — `// SendMirrorTimerPause(timer.GetType(), timer.IsFrozen());` —
//! under the reference's own note: *"Note: Default UI handler for this is bugged, args dont match
//! / Gotta do a full update with `SMSG_START_MIRROR_TIMER` to avoid lua errors"*. A pause goes out
//! as a **full** [`start_mirror_timer`] with its `paused` byte set instead, which is what
//! `world-core`'s `PlayerEnvironment::drain_client_packets` does. Writing a builder no caller can
//! reach would be a layout with no golden test behind it in the one place this migration exists
//! to keep clean, so the layout is recorded here and the code is not.
//!
//! ## `scale` is signed and the sign is the direction
//!
//! `int32 scale` counts the bar **down** at `-1` and **up** at `+10` —
//! `m_mirrorTimers[MirrorTimer::FATIGUE].SetScale(apply ? -1 : 10);` and its two neighbours in
//! `Player::SetEnvironmentFlags` (classic/src/game/Entities/Player.cpp:1129-1139). A `u32` would
//! send `0xFFFFFFFF` for the ordinary drowning case, which is the same four bytes — so nothing
//! breaks — but it would invite a caller to clamp the value at zero, and a clamped scale is a bar
//! that never moves.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::SendMirrorTimerStart` (:1142-1152),
//! `Player::SendMirrorTimerStop` (:1154-1159), `Player::SendMirrorTimerPause` (:1161-1169).

use crate::opcodes::{SMSG_START_MIRROR_TIMER, SMSG_STOP_MIRROR_TIMER, ServerOpcode};

/// Builds `SMSG_START_MIRROR_TIMER` — the whole bar, sent both to open it and to refresh it.
///
/// `timer_type` is a plain `uint32`: `MirrorTimer::Type` is `FATIGUE = 0, BREATH = 1,
/// FEIGNDEATH = 2, NUM_CLIENT_TIMERS, ENVIRONMENTAL = NUM_CLIENT_TIMERS`
/// (classic/src/game/Entities/Player.h:415-421), so `3` is the server-only hazardous-liquid timer
/// and never reaches a client — `SendMirrorTimers` returns on `GetType() >= NUM_CLIENT_TIMERS`.
/// The reference never validates the word on the way out.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendMirrorTimerStart` (:1144-1150) —
/// `WorldPacket data(SMSG_START_MIRROR_TIMER, (4 + 4 + 4 + 4 + 1 + 4)); data << uint32(type);
/// data << uint32(remaining); data << uint32(duration); data << int32(scale);
/// data << uint8(paused); data << uint32(spellId);`
#[must_use]
pub fn start_mirror_timer(
    timer_type: u32,
    remaining: u32,
    duration: u32,
    scale: i32,
    paused: bool,
    spell_id: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(21);
    body.extend_from_slice(&timer_type.to_le_bytes());
    body.extend_from_slice(&remaining.to_le_bytes());
    body.extend_from_slice(&duration.to_le_bytes());
    body.extend_from_slice(&scale.to_le_bytes());
    body.push(u8::from(paused));
    body.extend_from_slice(&spell_id.to_le_bytes());
    (SMSG_START_MIRROR_TIMER, body)
}

/// Builds `SMSG_STOP_MIRROR_TIMER` — the bar's type and nothing else.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendMirrorTimerStop` (:1156-1157) —
/// `WorldPacket data(SMSG_STOP_MIRROR_TIMER, 4); data << uint32(type);`
#[must_use]
pub fn stop_mirror_timer(timer_type: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_STOP_MIRROR_TIMER, timer_type.to_le_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The full bar, byte for byte against the reference's six writes. The expected array is
    /// written out by hand from the `<<` sequence rather than assembled from the same values the
    /// builder was given.
    #[test]
    fn a_started_timer_is_four_words_a_byte_and_a_word() {
        // Arrange: the drowning bar opening — type 1, 30s left of a 60s bar, counting down.
        let expected: [u8; 21] = [
            0x01, 0x00, 0x00, 0x00, // uint32 type = 1
            0x30, 0x75, 0x00, 0x00, // uint32 remaining = 30000
            0x60, 0xEA, 0x00, 0x00, // uint32 duration = 60000
            0xFF, 0xFF, 0xFF, 0xFF, // int32 scale = -1
            0x00, // uint8 paused = false
            0x00, 0x00, 0x00, 0x00, // uint32 spellId = 0
        ];

        // Act
        let (opcode, body) = start_mirror_timer(1, 30_000, 60_000, -1, false, 0);

        // Assert
        assert_eq!(opcode, SMSG_START_MIRROR_TIMER);
        assert_eq!(body.len(), 21, "4 + 4 + 4 + 4 + 1 + 4");
        assert_eq!(body, expected);
    }

    /// `paused` is one byte in the middle of the body, so getting it wrong slides the spell id.
    /// A refilling bar counts UP at `+10`, which pins the signed field from the other side.
    #[test]
    fn a_paused_timer_sets_the_single_byte_and_keeps_the_spell_id_in_place() {
        // Arrange: the feign-death bar, frozen, driven by spell 1010.
        let expected: [u8; 21] = [
            0x02, 0x00, 0x00, 0x00, // uint32 type = 2
            0xE8, 0x03, 0x00, 0x00, // uint32 remaining = 1000
            0xD0, 0x07, 0x00, 0x00, // uint32 duration = 2000
            0x0A, 0x00, 0x00, 0x00, // int32 scale = 10
            0x01, // uint8 paused = true
            0xF2, 0x03, 0x00, 0x00, // uint32 spellId = 1010
        ];

        // Act
        let (_, body) = start_mirror_timer(2, 1_000, 2_000, 10, true, 1_010);

        // Assert
        assert_eq!(body, expected);
    }

    /// A stop is the timer type alone. The opcode is what says "remove"; the body says only which.
    #[test]
    fn a_stop_is_the_timer_type_alone() {
        // Arrange
        let expected: [u8; 4] = [0x02, 0x00, 0x00, 0x00];

        // Act
        let (opcode, body) = stop_mirror_timer(2);

        // Assert
        assert_eq!(opcode, SMSG_STOP_MIRROR_TIMER);
        assert_eq!(body.len(), 4);
        assert_eq!(body, expected);
    }
}
