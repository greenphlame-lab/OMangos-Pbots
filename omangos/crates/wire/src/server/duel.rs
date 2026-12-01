//! The duel family: the challenge, the bubble warnings, the countdown, and the completion.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `SMSG_DUEL_REQUESTED` `0x167` | out | `u64` arbiter + `u64` challenger |
//! | `SMSG_DUEL_OUTOFBOUNDS` `0x168` | out | nothing |
//! | `SMSG_DUEL_INBOUNDS` `0x169` | out | nothing |
//! | `SMSG_DUEL_COMPLETE` `0x16A` | out | `u8` ended-without-interruption |
//! | `SMSG_DUEL_WINNER` `0x16B` | out | `u8` fled + cstring winner + cstring loser |
//! | `CMSG_DUEL_ACCEPTED` `0x16C` | in | `u64` arbiter guid |
//! | `CMSG_DUEL_CANCELLED` `0x16D` | in | `u64` arbiter guid |
//! | `SMSG_DUEL_COUNTDOWN` `0x2B7` | out | `u32` milliseconds |
//!
//! ## A wire field is the integer the C++ reads
//!
//! `Player::DuelComplete` writes two bytes that are each already a boolean by the time they reach
//! the `<<`: `(type != DUEL_INTERRUPTED) ? 1 : 0` for [`duel_complete`] and `(type == DUEL_WON) ? 0
//! : 1` for [`duel_winner`]'s leading byte. Neither is the enum-shrinkage trap the rest of this
//! migration guards against — the reference itself has already collapsed the three-way
//! `DuelCompleteType` to a boolean before the write, so a `bool` parameter here loses nothing a
//! `u8` would have kept.
//!
//! ## The typed crate's field names, corrected
//!
//! `Player::DuelComplete` writes `duel->opponent->GetName()` first and `GetName()` (the player the
//! method is called on) second. Tracing every call site shows the method is always called on the
//! *losing* side — the forfeiter in `HandleDuelCancelledOpcode`, the player who logs out mid-duel
//! in `CleanupsBeforeDelete` — so `duel->opponent` there is always the actual winner. The names
//! below say so directly: [`duel_winner`] takes `winner_name` (written first) then `loser_name`
//! (written second), rather than the vendored crate's opaque `opponent_name`/`initiator_name`
//! (which name wire POSITION, not who anybody is).
//!
//! Likewise `SMSG_DUEL_REQUESTED` writes the duel-flag `GameObject`'s guid first and the caster's
//! guid second; [`duel_requested`] names them `arbiter` and `challenger` rather than reusing the
//! dependency's `initiator`/`target`, which the port's own call site already flags as a mislabel
//! (`crates/world-core/src/world/duel_ops.rs`: "upstream sends `pGameObj` guid then `caster` guid
//! (the typed field names mislabel them)").
//!
//! ## Inbound carries a guid nothing reads
//!
//! `HandleDuelAcceptedOpcode` and `HandleDuelCancelledOpcode` both read `ObjectGuid guid;` off the
//! wire and never look at it again — the duel is resolved entirely from `GetPlayer()->duel`. The
//! readers below still parse it (a malformed guid still has to be consumed to keep the stream
//! aligned), but nothing downstream should expect it to name anything real.

use std::io;

use crate::opcodes::{
    SMSG_DUEL_COMPLETE, SMSG_DUEL_COUNTDOWN, SMSG_DUEL_INBOUNDS, SMSG_DUEL_OUTOFBOUNDS,
    SMSG_DUEL_REQUESTED, SMSG_DUEL_WINNER, ServerOpcode,
};
use crate::primitives::read_u64_le;

/// `SMSG_DUEL_REQUESTED` — the duel-flag guid, then the challenger's. Sent to both duellists.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDuel` (:4283-4287) —
/// `WorldPacket data(SMSG_DUEL_REQUESTED, 8 + 8); data << pGameObj->GetObjectGuid(); data <<
/// caster->GetObjectGuid();`
#[must_use]
pub fn duel_requested(arbiter: u64, challenger: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&arbiter.to_le_bytes());
    body.extend_from_slice(&challenger.to_le_bytes());
    (SMSG_DUEL_REQUESTED, body)
}

/// `SMSG_DUEL_OUTOFBOUNDS` — left the 50 yd bubble around the duel flag; empty body.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::CheckDuelDistance` (:6920-6924) —
/// `WorldPacket data(SMSG_DUEL_OUTOFBOUNDS, 0);` with no further writes.
#[must_use]
pub fn duel_out_of_bounds() -> (ServerOpcode, Vec<u8>) {
    (SMSG_DUEL_OUTOFBOUNDS, Vec::new())
}

/// `SMSG_DUEL_INBOUNDS` — came back inside the bubble; empty body.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::CheckDuelDistance` (:6930-6934) —
/// `WorldPacket data(SMSG_DUEL_INBOUNDS, 0);` with no further writes.
#[must_use]
pub fn duel_in_bounds() -> (ServerOpcode, Vec<u8>) {
    (SMSG_DUEL_INBOUNDS, Vec::new())
}

/// `SMSG_DUEL_COMPLETE` — the duel is over. `ended_without_interruption` is `false` only when it
/// ended before it began (declined, or cancelled during the countdown).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::DuelComplete` (:6949-6952) —
/// `WorldPacket data(SMSG_DUEL_COMPLETE, (1)); data << (uint8)((type != DUEL_INTERRUPTED) ? 1 : 0);`
#[must_use]
pub fn duel_complete(ended_without_interruption: bool) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_DUEL_COMPLETE,
        vec![u8::from(ended_without_interruption)],
    )
}

/// `SMSG_DUEL_WINNER` — the outcome line, broadcast to everyone near the loser. `fled` is `false`
/// for a knockout, `true` for a flee/forfeit. `winner_name` rides first on the wire, `loser_name`
/// second — see the module doc for why that is not `opponent`/`self`.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::DuelComplete` (:6955-6959) —
/// `data.Initialize(SMSG_DUEL_WINNER, (1 + 20)); data << (uint8)((type == DUEL_WON) ? 0 : 1); data
/// << duel->opponent->GetName(); data << GetName();` (the `1 + 20` is a size guess, not the real
/// length — two names of any length follow).
#[must_use]
pub fn duel_winner(fled: bool, winner_name: &str, loser_name: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(1 + winner_name.len() + 1 + loser_name.len() + 1);
    body.push(u8::from(fled));
    body.extend_from_slice(winner_name.as_bytes());
    body.push(0);
    body.extend_from_slice(loser_name.as_bytes());
    body.push(0);
    (SMSG_DUEL_WINNER, body)
}

/// `SMSG_DUEL_COUNTDOWN` — the pre-start countdown, in MILLISECONDS on the wire (every upstream
/// caller passes the literal `3000`; the client itself divides by 1000 for its display tick).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendDuelCountdown` (:19960-19963) —
/// `WorldPacket data(SMSG_DUEL_COUNTDOWN, 4); data << uint32(counter);`
#[must_use]
pub fn duel_countdown(counter_millis: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_DUEL_COUNTDOWN, counter_millis.to_le_bytes().to_vec())
}

/// Parses `CMSG_DUEL_ACCEPTED`'s body: the arbiter guid the handler reads and never uses.
///
/// upstream: classic/src/game/Combat/DuelHandler.cpp `WorldSession::HandleDuelAcceptedOpcode`
/// (:25-29) — `ObjectGuid guid; recvPacket >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_duel_accepted(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// Parses `CMSG_DUEL_CANCELLED`'s body: the arbiter guid the handler reads and never uses.
///
/// upstream: classic/src/game/Combat/DuelHandler.cpp `WorldSession::HandleDuelCancelledOpcode`
/// (:65-69) — `ObjectGuid guid; recvPacket >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_duel_cancelled(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The challenge is arbiter guid then challenger guid, both full little-endian `u64`s, 16
    /// bytes total — never the typed crate's mislabeled `initiator`/`target` order confused for
    /// meaning.
    #[test]
    fn duel_requested_is_arbiter_then_challenger() {
        // Arrange / Act
        let (opcode, body) = duel_requested(0xF100_0000_DEAD_BEEF, 7);

        // Assert
        assert_eq!(opcode, SMSG_DUEL_REQUESTED);
        assert_eq!(
            body.len(),
            16,
            "8 + 8, as `SMSG_DUEL_REQUESTED, 8 + 8` reserves"
        );
        assert_eq!(
            body.get(0..8),
            Some(&0xF100_0000_DEAD_BEEF_u64.to_le_bytes()[..])
        );
        assert_eq!(body.get(8..16), Some(&7_u64.to_le_bytes()[..]));
    }

    /// Both bubble-warning packets are opcode-only: no body at all.
    #[test]
    fn the_bubble_warnings_carry_no_body() {
        // Arrange / Act
        let (out_opcode, out_body) = duel_out_of_bounds();
        let (in_opcode, in_body) = duel_in_bounds();

        // Assert
        assert_eq!(out_opcode, SMSG_DUEL_OUTOFBOUNDS);
        assert!(out_body.is_empty());
        assert_eq!(in_opcode, SMSG_DUEL_INBOUNDS);
        assert!(in_body.is_empty());
    }

    /// `SMSG_DUEL_COMPLETE` is a single byte: 1 unless the duel was interrupted before it began.
    #[test]
    fn duel_complete_is_one_byte() {
        // Arrange / Act
        let (opcode, body) = duel_complete(true);

        // Assert
        assert_eq!(opcode, SMSG_DUEL_COMPLETE);
        assert_eq!(body, vec![1]);
        assert_eq!(duel_complete(false).1, vec![0]);
    }

    /// `SMSG_DUEL_WINNER`: fled byte, then winner cstring, then loser cstring — exactly the
    /// reference's write order, byte for byte.
    #[test]
    fn duel_winner_is_flag_then_winner_then_loser() {
        // Arrange / Act
        let (opcode, body) = duel_winner(false, "Onerogue", "Twomage");

        // Assert
        assert_eq!(opcode, SMSG_DUEL_WINNER);
        let mut expected = vec![0u8];
        expected.extend_from_slice(b"Onerogue\0");
        expected.extend_from_slice(b"Twomage\0");
        assert_eq!(body, expected);
    }

    /// A fled/forfeited duel sets the leading byte to 1, matching `(type == DUEL_WON) ? 0 : 1`.
    #[test]
    fn a_fled_duel_sets_the_flag_byte() {
        // Arrange / Act
        let (_, body) = duel_winner(true, "Winner", "Loser");

        // Assert
        assert_eq!(body.first(), Some(&1));
    }

    /// `SMSG_DUEL_COUNTDOWN` carries the raw millisecond value — no unit conversion on the wire.
    #[test]
    fn duel_countdown_is_the_raw_millisecond_value() {
        // Arrange / Act
        let (opcode, body) = duel_countdown(3000);

        // Assert
        assert_eq!(opcode, SMSG_DUEL_COUNTDOWN);
        assert_eq!(body, 3000_u32.to_le_bytes());
    }

    /// Both inbound readers pull exactly one little-endian guid.
    #[test]
    fn accept_and_cancel_read_the_arbiter_guid() {
        // Arrange
        let body = 0x0000_00F1_DEAD_BEEF_u64.to_le_bytes();

        // Act / Assert
        assert_eq!(
            read_duel_accepted(&body).expect("8 bytes is a full guid"),
            0x0000_00F1_DEAD_BEEF
        );
        assert_eq!(
            read_duel_cancelled(&body).expect("8 bytes is a full guid"),
            0x0000_00F1_DEAD_BEEF
        );
    }

    /// A truncated body is refused, not read as guid zero.
    #[test]
    fn a_truncated_body_is_refused() {
        assert!(read_duel_accepted(&[0x45, 0x23, 0x01]).is_err());
        assert!(read_duel_cancelled(&[0x45, 0x23, 0x01]).is_err());
    }

    /// benilla reads our outbound packets back — an independently written parser over the same
    /// reference, so agreement here is a genuine cross-check.
    #[test]
    fn benilla_reads_our_duel_requested() {
        // Arrange
        let (opcode, body) = duel_requested(0x1234, 0x5678);

        // Act
        let parsed = crate::messages::parse_server(opcode.get(), &body)
            .expect("the requested packet parses");

        // Assert
        match parsed {
            crate::messages::ServerPacket::DuelRequested {
                arbiter,
                challenger,
            } => {
                assert_eq!(arbiter, 0x1234);
                assert_eq!(challenger, 0x5678);
            }
            other => panic!("expected DuelRequested, got {}", other.name()),
        }
    }

    /// benilla reads our winner line back, winner first and loser second.
    #[test]
    fn benilla_reads_our_duel_winner() {
        // Arrange
        let (opcode, body) = duel_winner(true, "Winner", "Loser");

        // Act
        let parsed =
            crate::messages::parse_server(opcode.get(), &body).expect("the winner line parses");

        // Assert
        match parsed {
            crate::messages::ServerPacket::DuelWinner {
                fled,
                winner,
                loser,
            } => {
                assert!(fled);
                assert_eq!(winner, "Winner");
                assert_eq!(loser, "Loser");
            }
            other => panic!("expected DuelWinner, got {}", other.name()),
        }
    }

    /// Our readers parse the bodies benilla's client-side builders emit for the two client sends.
    #[test]
    fn our_readers_parse_what_a_client_writes() {
        // Arrange
        let guid = 0xF130_0000_0001_2345_u64;
        let accepted_body = crate::messages::duel_accepted(guid);
        let cancelled_body = crate::messages::duel_cancelled(guid);

        // Act / Assert
        assert_eq!(
            read_duel_accepted(&accepted_body).expect("a full guid body parses"),
            guid
        );
        assert_eq!(
            read_duel_cancelled(&cancelled_body).expect("a full guid body parses"),
            guid
        );
    }
}
