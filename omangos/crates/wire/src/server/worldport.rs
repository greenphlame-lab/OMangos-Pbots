//! World entry and teleport: the packets that move a client between maps.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `SMSG_LOGIN_VERIFY_WORLD` `0x0236` | out | `u32` map + `f32` x, y, z, o |
//! | `SMSG_NEW_WORLD` `0x003E` | out | `u32` map + `f32` x, y, z, o |
//! | `SMSG_TRANSFER_PENDING` `0x003F` | out | `u32` map, optionally + `u32` transport entry + `u32` current map |
//! | `SMSG_TRANSFER_ABORTED` `0x0040` | out | `u8` reason — **and nothing else** |
//!
//! ## `SMSG_TRANSFER_ABORTED` was the wrong length
//!
//! The 1.12 body is one byte. `WorldSession::SendTransferAborted` is three lines:
//!
//! ```text
//! WorldPacket data(SMSG_TRANSFER_ABORTED, 1);
//! data << uint8(reason);
//! SendPacket(data);
//! ```
//!
//! The typed crate models it as `Map map; TransferAbortReason reason; u8 argument` and writes
//! **six** bytes — a TBC-and-later layout applied to a vanilla opcode, the same mistake as its
//! `MOVEFLAG_ONTRANSPORT` bit. So the client read the low byte of the *map id* as the reason code
//! and the trailing five bytes as the start of the next packet. "You have entered too many
//! instances recently" could not display: at Deadmines (map 36) the client was handed reason 36,
//! which names nothing.
//!
//! Two independent references agree on the one-byte body against the typed crate: CMaNGOS
//! (`WorldSession.cpp:1189`) and benilla, whose parser reads a single `u8`
//! ([`crate::messages::ServerPacket::TransferAborted`]).
//!
//! ## The map ids are integers
//!
//! Every `map` here is the plain `uint32` the reference writes (`data << uint32(mapid)`,
//! `data << pCurrChar->GetMapId()`). The typed crate models them as the closed `Map` enum, and the
//! consequences on this path were worse than a wrong value: a far teleport to a map the enum did
//! not name **returned early and never happened**, and the transport block on
//! `SMSG_TRANSFER_PENDING` was dropped whole (`MapId::try_from(..).ok()?`) whenever the map being
//! left was unnamed, un-anchoring a rider from the deck mid-crossing.
//!
//! As with [`crate::server::binder`], that is latent rather than observed for stock data: the `Map`
//! enum covers all 44 rows of the client's `Map.dbc`. It matters because the reference validates
//! nothing here, and because "the teleport silently did not happen" is the kind of failure that is
//! very hard to diagnose from a bug report.
//!
//! The length bug above is a different matter — that one is live on every instance refusal,
//! regardless of what the DBCs contain.

use crate::opcodes::{
    SMSG_LOGIN_VERIFY_WORLD, SMSG_NEW_WORLD, SMSG_TRANSFER_ABORTED, SMSG_TRANSFER_PENDING,
    ServerOpcode,
};

/// `TRANSFER_ABORT_MAX_PLAYERS` — "Transfer Aborted: instance is full".
/// upstream: classic/src/game/Server/WorldSession.h:139.
pub const TRANSFER_ABORT_MAX_PLAYERS: u8 = 0x01;
/// `TRANSFER_ABORT_NOT_FOUND` — "Transfer Aborted: instance not found".
/// upstream: classic/src/game/Server/WorldSession.h:140.
pub const TRANSFER_ABORT_NOT_FOUND: u8 = 0x02;
/// `TRANSFER_ABORT_TOO_MANY_INSTANCES` — "You have entered too many instances recently".
/// upstream: classic/src/game/Server/WorldSession.h:141.
pub const TRANSFER_ABORT_TOO_MANY_INSTANCES: u8 = 0x03;
/// `TRANSFER_ABORT_ZONE_IN_COMBAT` — "Unable to zone in while an encounter is in progress".
/// Note the gap: `0x04` is not a 1.12 reason.
/// upstream: classic/src/game/Server/WorldSession.h:142.
pub const TRANSFER_ABORT_ZONE_IN_COMBAT: u8 = 0x05;

/// Appends a `map + x + y + z + orientation` body — the shape both world-entry packets carry.
fn map_and_position(map: u32, position: (f32, f32, f32), orientation: f32) -> Vec<u8> {
    let (x, y, z) = position;
    let mut body = Vec::with_capacity(20);
    body.extend_from_slice(&map.to_le_bytes());
    body.extend_from_slice(&x.to_le_bytes());
    body.extend_from_slice(&y.to_le_bytes());
    body.extend_from_slice(&z.to_le_bytes());
    body.extend_from_slice(&orientation.to_le_bytes());
    body
}

/// `SMSG_LOGIN_VERIFY_WORLD` — where the client should place the camera on entering the world.
///
/// upstream: classic/src/game/Entities/CharacterHandler.cpp `WorldSession::HandlePlayerLogin`
/// (:731-745) — `data << pCurrChar->GetMapId();` then the four position floats.
#[must_use]
pub fn login_verify_world(
    map: u32,
    position: (f32, f32, f32),
    orientation: f32,
) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_LOGIN_VERIFY_WORLD,
        map_and_position(map, position, orientation),
    )
}

/// `SMSG_NEW_WORLD` — the far teleport has completed; start loading the destination.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::TeleportTo` (:2149-2163) —
/// `data << uint32(mapid);` then the four destination floats.
#[must_use]
pub fn new_world(map: u32, position: (f32, f32, f32), orientation: f32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_NEW_WORLD, map_and_position(map, position, orientation))
}

/// `SMSG_TRANSFER_PENDING` — put the loading screen up; a far teleport is starting.
///
/// `transport` is the reference's conditional tail, present only when the player is riding one:
/// `(transport entry, the map being left)`. The reference writes the destination map first and
/// appends the pair only inside `if (targetTransport)`, so a plain teleport is a four-byte body.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::TeleportTo` (:2110-2118).
#[must_use]
pub fn transfer_pending(map: u32, transport: Option<(u32, u32)>) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&map.to_le_bytes());
    if let Some((entry, from_map)) = transport {
        body.extend_from_slice(&entry.to_le_bytes());
        body.extend_from_slice(&from_map.to_le_bytes());
    }
    (SMSG_TRANSFER_PENDING, body)
}

/// `SMSG_TRANSFER_ABORTED` — the announced transfer will not happen. **One byte.**
///
/// `reason` is a plain `uint8` the reference never validates, so the `TRANSFER_ABORT_*` constants
/// above are a vocabulary rather than a gate. See the module doc for what the typed crate's
/// six-byte body did to this packet.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::SendTransferAborted`
/// (:1187-1192) — `WorldPacket data(SMSG_TRANSFER_ABORTED, 1); data << uint8(reason);`
#[must_use]
pub fn transfer_aborted(reason: u8) -> (ServerOpcode, Vec<u8>) {
    (SMSG_TRANSFER_ABORTED, vec![reason])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole point of migrating this packet: one byte, carrying the reason itself.
    ///
    /// RED BEFORE THE FIX: the typed crate wrote `u32 map + u8 reason + u8 argument`, six bytes,
    /// so the client took the map id's low byte as the reason. This asserts the length as well as
    /// the content, because the length was the bug.
    #[test]
    fn a_transfer_abort_is_exactly_one_byte() {
        // Arrange / Act
        let (opcode, body) = transfer_aborted(TRANSFER_ABORT_TOO_MANY_INSTANCES);

        // Assert
        assert_eq!(opcode, SMSG_TRANSFER_ABORTED);
        assert_eq!(
            body,
            vec![0x03],
            "1.12 sends `uint8(reason)` and nothing else"
        );
    }

    /// benilla reads this packet as a lone `u8` too — an independent transcription of the same
    /// reference. Encoding here and decoding there is the round trip the fork was taken for.
    #[test]
    fn benilla_reads_back_the_reason_we_write() {
        // Arrange
        let (opcode, body) = transfer_aborted(TRANSFER_ABORT_ZONE_IN_COMBAT);

        // Act
        let parsed = crate::messages::parse_server(opcode.get(), &body)
            .expect("a one-byte abort body parses");

        // Assert
        assert!(
            matches!(
                parsed,
                crate::messages::ServerPacket::TransferAborted { reason: 0x05 }
            ),
            "got {}",
            parsed.name()
        );
    }

    /// A reason outside the 1.12 set still goes out as itself. The reference reads no enum here
    /// and validates nothing, and the typed crate's `TransferAbortReason` could not carry one.
    #[test]
    fn an_unknown_reason_is_sent_as_the_byte_it_is() {
        // Arrange / Act: 0x04 is a real gap in upstream's enum.
        let (_, body) = transfer_aborted(0x04);

        // Assert
        assert_eq!(body, vec![0x04]);
    }

    /// Both world-entry packets are the map then four floats, in that order — 20 bytes, the size
    /// the reference reserves for each.
    #[test]
    fn the_world_entry_packets_are_a_map_then_four_floats() {
        // Arrange / Act: Kalimdor (map 1), Durotar.
        let (verify_op, verify) = login_verify_world(1, (-618.5, -4251.6, 38.7), 0.5);
        let (new_op, new) = new_world(1, (-618.5, -4251.6, 38.7), 0.5);

        // Assert: identical bodies, different opcodes — the reference writes the same five fields.
        assert_eq!(verify_op, SMSG_LOGIN_VERIFY_WORLD);
        assert_eq!(new_op, SMSG_NEW_WORLD);
        assert_eq!(verify, new);
        assert_eq!(verify.len(), 20);
        assert_eq!(verify.get(0..4), Some(&1_u32.to_le_bytes()[..]));
        assert_eq!(verify.get(4..8), Some(&(-618.5_f32).to_le_bytes()[..]));
        assert_eq!(verify.get(16..20), Some(&0.5_f32.to_le_bytes()[..]));
    }

    /// A map id no enum names rides out as the integer it is — the same guarantee the bind family
    /// needed, on the packet that decides which world the client loads.
    #[test]
    fn an_unknown_map_still_reaches_the_client() {
        // Arrange / Act
        let (_, body) = new_world(9_999, (0.0, 0.0, 0.0), 0.0);

        // Assert
        assert_eq!(body.get(0..4), Some(&9_999_u32.to_le_bytes()[..]));
    }

    /// The transport tail is conditional: a plain teleport is four bytes, a teleport while riding
    /// a boat or zeppelin is twelve. The reference appends the pair only inside
    /// `if (targetTransport)`, so a body that always carried it would desync every ordinary
    /// teleport.
    #[test]
    fn the_pending_transport_tail_is_present_only_when_riding_one() {
        // Arrange / Act
        let (opcode, plain) = transfer_pending(0, None);
        let (_, riding) = transfer_pending(0, Some((176_231, 1)));

        // Assert
        assert_eq!(opcode, SMSG_TRANSFER_PENDING);
        assert_eq!(plain, 0_u32.to_le_bytes().to_vec(), "map only");
        assert_eq!(riding.len(), 12);
        assert_eq!(riding.get(4..8), Some(&176_231_u32.to_le_bytes()[..]));
        assert_eq!(riding.get(8..12), Some(&1_u32.to_le_bytes()[..]));
    }

    /// And benilla reads both shapes back, tail and all.
    #[test]
    fn benilla_reads_back_both_pending_shapes() {
        for transport in [None, Some((176_231_u32, 1_u32))] {
            // Arrange / Act
            let (opcode, body) = transfer_pending(571, transport);
            let parsed = crate::messages::parse_server(opcode.get(), &body)
                .expect("a transfer-pending body parses");

            // Assert
            match parsed {
                crate::messages::ServerPacket::TransferPending {
                    map,
                    transport: got,
                } => {
                    assert_eq!(map, 571);
                    assert_eq!(got, transport);
                }
                other => panic!("expected TransferPending, got {}", other.name()),
            }
        }
    }
}
