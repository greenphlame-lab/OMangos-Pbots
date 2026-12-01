//! `SMSG_RAID_GROUP_ONLY` — the homebind **eviction countdown**, despite the name.
//!
//! The opcode's name suggests a raid-versus-party eligibility gate, and it is not one. In 1.12 the
//! reference constructs this packet in exactly one function,
//! [`Player::UpdateHomebindTime`](https://github.com/cmangos) (`Player.cpp:17694`), which runs off
//! `Player::Update` and drives the client-side "you will be returned to your bind location in N"
//! countdown for a player standing inside an instance they are no longer eligible for — they left
//! the party whose lock held the copy, or the copy was globally reset under them.
//!
//! The wire shape, transcribed from the reference's `<<` sequence:
//!
//! ```text
//! u32 timer_ms   // milliseconds until the eviction; 0 retracts a shown warning
//! u32 error      // an ERR_RAID_GROUP_* code
//! ```
//!
//! Both construction sites pass [`ERR_RAID_GROUP_NONE`], and both carry the reference's own comment
//! `// error used only when timer = 0`. That comment describes the *client's* reading of the field,
//! not a server-side variation: the server never sends a non-zero code here in 1.12, so
//! [`raid_group_only`] takes the code as a parameter but every caller in this port — like every
//! caller upstream — passes `ERR_RAID_GROUP_NONE`.
//!
//! The reserve hint (`4 + 4`) happens to be right here, which is not something to rely on: see
//! `crates/wire/src/server/instance.rs`, where the neighbouring reset packet reserves 4 and writes
//! 8.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::UpdateHomebindTime` (:17694-17730)

use crate::opcodes::{SMSG_RAID_GROUP_ONLY, ServerOpcode};

/// `ERR_RAID_GROUP_NONE` — the code both `SMSG_RAID_GROUP_ONLY` sites carry.
/// upstream: classic/src/game/Entities/Player.h:311 `ERR_RAID_GROUP_NONE`.
pub const ERR_RAID_GROUP_NONE: u32 = 0;

/// `ERR_RAID_GROUP_REQUIRED`. Declared for completeness of the reference's enum; 1.12 never sends
/// it (the enum is read by the client, and no server path selects it).
/// upstream: classic/src/game/Entities/Player.h:312 `ERR_RAID_GROUP_REQUIRED`.
pub const ERR_RAID_GROUP_REQUIRED: u32 = 1;

/// `ERR_RAID_GROUP_FULL`. As [`ERR_RAID_GROUP_REQUIRED`]: declared, never sent in 1.12.
/// upstream: classic/src/game/Entities/Player.h:313 `ERR_RAID_GROUP_FULL`.
pub const ERR_RAID_GROUP_FULL: u32 = 2;

/// How long the reference gives a player to leave an instance they lost eligibility for, in
/// milliseconds. The countdown is armed at this value and decremented by the elapsed tick.
/// upstream: `m_HomebindTimer = 60000` in `Player::UpdateHomebindTime`.
pub const HOMEBIND_EVICTION_MS: u32 = 60_000;

/// Builds `SMSG_RAID_GROUP_ONLY`: the countdown in milliseconds, then the error code.
///
/// Pass `timer_ms = 0` to retract a countdown already showing on the client — that is the
/// reference's "hide reminder" write, which it performs when a player who was counting down becomes
/// eligible again (rejoining the party that holds the copy, or leaving the instance).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::UpdateHomebindTime` —
/// `data << uint32(m_HomebindTimer); data << uint32(ERR_RAID_GROUP_NONE);`
#[must_use]
pub fn raid_group_only(timer_ms: u32, error: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&timer_ms.to_le_bytes());
    body.extend_from_slice(&error.to_le_bytes());
    (SMSG_RAID_GROUP_ONLY, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The armed countdown, byte for byte: `uint32(60000)` then `uint32(ERR_RAID_GROUP_NONE)`, both
    /// little-endian, and nothing else. Pinned against the reference's `<<` sequence rather than
    /// against the builder, so a reordered or widened field fails here.
    #[test]
    fn an_armed_countdown_is_the_timer_then_the_error_code() {
        // Arrange / Act: the packet the reference writes when it starts a 60-second eviction.
        let (opcode, body) = raid_group_only(HOMEBIND_EVICTION_MS, ERR_RAID_GROUP_NONE);

        // Assert: 0xEA60 = 60000 little-endian, then four zero bytes.
        assert_eq!(opcode, SMSG_RAID_GROUP_ONLY);
        assert_eq!(body, vec![0x60, 0xEA, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    }

    /// The retraction is the same eight bytes with a zero timer — the reference sends the SAME
    /// `ERR_RAID_GROUP_NONE` on this arm, so the two frames differ only in the first field.
    #[test]
    fn a_retraction_zeroes_only_the_timer() {
        // Arrange / Act.
        let (_, armed) = raid_group_only(HOMEBIND_EVICTION_MS, ERR_RAID_GROUP_NONE);
        let (_, retracted) = raid_group_only(0, ERR_RAID_GROUP_NONE);

        // Assert.
        assert_eq!(retracted, vec![0; 8]);
        assert_eq!(armed.get(4..), retracted.get(4..));
    }

    /// The error field is a real `u32` in its own right, not a padding byte the timer bleeds into.
    #[test]
    fn the_error_code_occupies_the_second_word() {
        // Arrange / Act.
        let (_, body) = raid_group_only(0, ERR_RAID_GROUP_FULL);

        // Assert.
        assert_eq!(body, vec![0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00]);
        assert_eq!(ERR_RAID_GROUP_REQUIRED, 1);
    }
}
