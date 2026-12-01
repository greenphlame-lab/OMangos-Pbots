//! The flight-master window: node status, the available-nodes query, and activating a taxi hop.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_TAXINODE_STATUS_QUERY` `0x1AA` | in | `u64` guid |
//! | `CMSG_TAXIQUERYAVAILABLENODES` `0x1AC` | in | `u64` guid |
//! | `CMSG_ACTIVATETAXI` `0x1AD` | in | `u64` guid + `u32` source node + `u32` destination node |
//! | `CMSG_ACTIVATETAXIEXPRESS` `0x312` | in | `u64` guid + a discarded `u32` total cost + `u32` node count + `count` × `u32` node |
//! | `SMSG_SHOWTAXINODES` `0x1A9` | out | a constant `u32` 1 + `u64` guid + `u32` current node + eight `u32` taximask words |
//! | `SMSG_TAXINODE_STATUS` `0x1AB` | out | `u64` guid + `u8` known |
//! | `SMSG_ACTIVATETAXIREPLY` `0x1AE` | out | `u32` reply code |
//! | `SMSG_NEW_TAXI_PATH` `0x1AF` | out | **empty** |
//!
//! ## The taximask is always eight words, whichever mask it is
//!
//! `PlayerTaxi::AppendTaximaskTo` writes the whole array either way — the player's own
//! `m_taximask` normally, or the realm-wide `sTaxiNodesMask` for a taxi cheater — and both are
//! `TaxiMask`, i.e. `uint32[TaxiMaskSize]` with `TaxiMaskSize` 8 (`DBCStructure.h:1137-1138`).
//! There is no count word: the length is the type, so [`show_taxi_nodes`] takes a fixed array
//! rather than a slice and a short mask cannot be expressed.
//!
//! ## `SMSG_NEW_TAXI_PATH` really is empty
//!
//! `WorldPacket msg(SMSG_NEW_TAXI_PATH, 0); SendPacket(msg);` — a bare header. It is sent
//! immediately before a `SMSG_TAXINODE_STATUS` carrying a hard-coded `1`, because the only path
//! that sends it is the one that just learned the node.
//!
//! upstream: classic/src/game/Maps/TaxiHandler.cpp `WorldSession::HandleTaxiNodeStatusQueryOpcode`
//! (:30-38), `WorldSession::SendTaxiStatus` (:40-64),
//! `WorldSession::HandleTaxiQueryAvailableNodes` (:66-87), `WorldSession::SendTaxiMenu` (:89-107),
//! `WorldSession::SendLearnNewTaxiNode` (:109-130), `WorldSession::SendActivateTaxiReply`
//! (:132-139), `WorldSession::HandleActivateTaxiOpcode` (:195-204),
//! `WorldSession::HandleActivateTaxiExpressOpcode` (:141-162), and
//! classic/src/game/Entities/Player.cpp `PlayerTaxi::AppendTaximaskTo` (:317-329).

use std::io;

use crate::opcodes::{
    SMSG_ACTIVATETAXIREPLY, SMSG_NEW_TAXI_PATH, SMSG_SHOWTAXINODES, SMSG_TAXINODE_STATUS,
    ServerOpcode,
};
use crate::primitives::{read_u32_le, read_u64_le};

/// `TaxiMaskSize` — how many `uint32` words a taximask is, on the wire and in the DBC.
/// upstream: classic/src/game/Server/DBCStructure.h:1137 — `#define TaxiMaskSize 8`.
pub const TAXI_MASK_SIZE: usize = 8;

/// `ActivateTaxiReply` — the `uint32` [`activate_taxi_reply`] carries.
///
/// Transcribed whole rather than only the codes this port sends: the field is a plain `uint32`
/// the reference never validates, and a reader checking one value wants the full table.
///
/// upstream: classic/src/game/Globals/SharedDefines.h `enum ActivateTaxiReply` (:1959-1974).
pub mod taxi_reply {
    /// `ERR_TAXIOK` — the flight is booked. upstream: SharedDefines.h:1961.
    pub const OK: u32 = 0;
    /// `ERR_TAXIUNSPECIFIEDSERVERERROR`. upstream: SharedDefines.h:1962.
    pub const UNSPECIFIED_SERVER_ERROR: u32 = 1;
    /// `ERR_TAXINOSUCHPATH`. upstream: SharedDefines.h:1963.
    pub const NO_SUCH_PATH: u32 = 2;
    /// `ERR_TAXINOTENOUGHMONEY`. upstream: SharedDefines.h:1964.
    pub const NOT_ENOUGH_MONEY: u32 = 3;
    /// `ERR_TAXITOOFARAWAY`. upstream: SharedDefines.h:1965.
    pub const TOO_FAR_AWAY: u32 = 4;
    /// `ERR_TAXINOVENDORNEARBY`. upstream: SharedDefines.h:1966.
    pub const NO_VENDOR_NEARBY: u32 = 5;
    /// `ERR_TAXINOTVISITED` — the destination node was never discovered.
    /// upstream: SharedDefines.h:1967.
    pub const NOT_VISITED: u32 = 6;
    /// `ERR_TAXIPLAYERBUSY` — dead, or in combat. upstream: SharedDefines.h:1968.
    pub const PLAYER_BUSY: u32 = 7;
    /// `ERR_TAXIPLAYERALREADYMOUNTED`. upstream: SharedDefines.h:1969.
    pub const PLAYER_ALREADY_MOUNTED: u32 = 8;
    /// `ERR_TAXIPLAYERSHAPESHIFTED`. upstream: SharedDefines.h:1970.
    pub const PLAYER_SHAPESHIFTED: u32 = 9;
    /// `ERR_TAXIPLAYERMOVING`. upstream: SharedDefines.h:1971.
    pub const PLAYER_MOVING: u32 = 10;
    /// `ERR_TAXISAMENODE`. upstream: SharedDefines.h:1972.
    pub const SAME_NODE: u32 = 11;
    /// `ERR_TAXINOTSTANDING`. upstream: SharedDefines.h:1973.
    pub const NOT_STANDING: u32 = 12;
}

/// Builds `SMSG_TAXINODE_STATUS` — the flight master's full guid and whether the player has
/// discovered the node it serves (the green versus yellow exclamation over the NPC).
///
/// upstream: classic/src/game/Maps/TaxiHandler.cpp `WorldSession::SendTaxiStatus` (:58-61) —
/// `WorldPacket data(SMSG_TAXINODE_STATUS, 9); data << ObjectGuid(guid);
/// data << uint8(GetPlayer()->m_taxi.IsTaximaskNodeKnown(curloc) ? 1 : 0);`
#[must_use]
pub fn taxi_node_status(flight_master: u64, known: bool) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(9);
    body.extend_from_slice(&flight_master.to_le_bytes());
    body.push(u8::from(known));
    (SMSG_TAXINODE_STATUS, body)
}

/// Builds `SMSG_SHOWTAXINODES` — the flight map.
///
/// The leading word is the reference's literal `uint32(1)`, not a count of anything that follows.
/// `taximask` is the whole eight-word array `AppendTaximaskTo` writes; the caller chooses which
/// array (the player's own, or the realm-wide `sTaxiNodesMask` for a taxi cheater), and both are
/// the same length.
///
/// upstream: classic/src/game/Maps/TaxiHandler.cpp `WorldSession::SendTaxiMenu` (:99-104) —
/// `WorldPacket data(SMSG_SHOWTAXINODES, (4 + 8 + 4 + 8 * 4)); data << uint32(1);
/// data << unit->GetObjectGuid(); data << uint32(curloc);
/// GetPlayer()->m_taxi.AppendTaximaskTo(data, GetPlayer()->isTaxiCheater());`
#[must_use]
pub fn show_taxi_nodes(
    flight_master: u64,
    current_node: u32,
    taximask: &[u32; TAXI_MASK_SIZE],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + 8 + 4 + TAXI_MASK_SIZE * 4);
    body.extend_from_slice(&1_u32.to_le_bytes());
    body.extend_from_slice(&flight_master.to_le_bytes());
    body.extend_from_slice(&current_node.to_le_bytes());
    for word in taximask {
        body.extend_from_slice(&word.to_le_bytes());
    }
    (SMSG_SHOWTAXINODES, body)
}

/// Builds `SMSG_ACTIVATETAXIREPLY` — one `uint32` from [`taxi_reply`].
///
/// upstream: classic/src/game/Maps/TaxiHandler.cpp `WorldSession::SendActivateTaxiReply`
/// (:134-135) — `WorldPacket data(SMSG_ACTIVATETAXIREPLY, 4); data << uint32(reply);`
#[must_use]
pub fn activate_taxi_reply(reply: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_ACTIVATETAXIREPLY, reply.to_le_bytes().to_vec())
}

/// Builds `SMSG_NEW_TAXI_PATH` — a bare header with **no body at all**.
///
/// upstream: classic/src/game/Maps/TaxiHandler.cpp `WorldSession::SendLearnNewTaxiNode` (:119-120)
/// — `WorldPacket msg(SMSG_NEW_TAXI_PATH, 0); SendPacket(msg);`
#[must_use]
pub fn new_taxi_path() -> (ServerOpcode, Vec<u8>) {
    (SMSG_NEW_TAXI_PATH, Vec::new())
}

/// Parses a `CMSG_TAXINODE_STATUS_QUERY` or `CMSG_TAXIQUERYAVAILABLENODES` body: the flight
/// master's guid, and nothing else. Both opcodes share this one-guid shape.
///
/// upstream: `WorldSession::HandleTaxiNodeStatusQueryOpcode` (:30-38) — `recv_data >> guid;`;
/// `WorldSession::HandleTaxiQueryAvailableNodes` (:66-72) — `recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_taxi_guid(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// A parsed `CMSG_ACTIVATETAXI`: a fixed two-node hop, source then destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivateTaxi {
    /// The flight master's guid.
    pub guid: u64,
    /// The node the player is flying from.
    pub source_node: u32,
    /// The node the player is flying to.
    pub destination_node: u32,
}

/// Parses a `CMSG_ACTIVATETAXI` body.
///
/// upstream: classic/src/game/Maps/TaxiHandler.cpp `WorldSession::HandleActivateTaxiOpcode`
/// (:195-204) — `recv_data >> guid >> nodes[0] >> nodes[1];`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 16 bytes it must carry.
pub fn read_activate_taxi(body: &[u8]) -> io::Result<ActivateTaxi> {
    let mut cursor = body;
    Ok(ActivateTaxi {
        guid: read_u64_le(&mut cursor)?,
        source_node: read_u32_le(&mut cursor)?,
        destination_node: read_u32_le(&mut cursor)?,
    })
}

/// A parsed `CMSG_ACTIVATETAXIEXPRESS`: the full node chain for a multi-hop flight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivateTaxiExpress {
    /// The flight master's guid.
    pub guid: u64,
    /// The chain of nodes to fly, in order.
    pub nodes: Vec<u32>,
}

/// Parses a `CMSG_ACTIVATETAXIEXPRESS` body. `_totalcost` is read and discarded — the reference's
/// own local is underscore-prefixed and never referenced again; the server prices the flight
/// itself rather than trusting the client's total.
///
/// upstream: classic/src/game/Maps/TaxiHandler.cpp `WorldSession::HandleActivateTaxiExpressOpcode`
/// (:141-162) — `recv_data >> guid >> _totalcost >> node_count;` then `node_count` reads of a
/// single `uint32 node`.
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than its declared node count requires.
pub fn read_activate_taxi_express(body: &[u8]) -> io::Result<ActivateTaxiExpress> {
    let mut cursor = body;
    let guid = read_u64_le(&mut cursor)?;
    let _total_cost = read_u32_le(&mut cursor)?;
    let node_count = read_u32_le(&mut cursor)?;
    // `node_count` is an attacker-controlled u32 straight off the wire; pre-allocating it
    // verbatim would let a four-byte body claim a multi-gigabyte Vec before the first read even
    // fails. Cap the reservation at what the remaining bytes could possibly hold — the loop
    // below still reads (and errors on) exactly `node_count` entries.
    let capacity = usize::try_from(node_count)
        .unwrap_or(usize::MAX)
        .min(cursor.len() / 4);
    let mut nodes = Vec::with_capacity(capacity);
    for _ in 0..node_count {
        nodes.push(read_u32_le(&mut cursor)?);
    }
    Ok(ActivateTaxiExpress { guid, nodes })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nine bytes: the full guid and one flag byte. A packed guid would shrink the leading eight.
    #[test]
    fn a_node_status_is_the_full_guid_then_the_known_flag() {
        // Arrange
        let expected: [u8; 9] = [0x02, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01];

        // Act
        let (opcode, body) = taxi_node_status(0x0102, true);

        // Assert
        assert_eq!(opcode, SMSG_TAXINODE_STATUS);
        assert_eq!(body.len(), 9, "the size the reference reserves");
        assert_eq!(body, expected);
    }

    /// The flag really is one byte, and `false` is `0` — the reference writes
    /// `uint8(known ? 1 : 0)`, so an unknown node is a shorter-looking value, not a shorter body.
    #[test]
    fn an_unknown_node_zeroes_only_the_flag_byte() {
        // Arrange / Act
        let (_, known) = taxi_node_status(0x0102, true);
        let (_, unknown) = taxi_node_status(0x0102, false);

        // Assert
        assert_eq!(known.len(), unknown.len());
        assert_eq!(known.get(..8), unknown.get(..8));
        assert_eq!(unknown.last(), Some(&0));
    }

    /// The flight map: a literal `1`, the guid, the node, and eight mask words — 48 bytes, with
    /// the mask always the full array however few nodes are known.
    #[test]
    fn the_flight_map_is_a_literal_one_a_guid_a_node_and_eight_mask_words() {
        // Arrange: only the first mask word is non-zero.
        let mut expected = vec![0x01, 0x00, 0x00, 0x00]; // uint32(1), a literal
        expected.extend_from_slice(&[0x02, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]); // guid
        expected.extend_from_slice(&[0x02, 0x00, 0x00, 0x00]); // uint32 curloc
        expected.extend_from_slice(&[0x04, 0x00, 0x00, 0x80]); // taximask[0]
        expected.extend_from_slice(&[0; 28]); // taximask[1..8]
        let mut mask = [0_u32; TAXI_MASK_SIZE];
        mask[0] = 0x8000_0004;

        // Act
        let (opcode, body) = show_taxi_nodes(0x0102, 2, &mask);

        // Assert
        assert_eq!(opcode, SMSG_SHOWTAXINODES);
        assert_eq!(body.len(), 4 + 8 + 4 + 32, "4 + 8 + 4 + 8 * 4");
        assert_eq!(body, expected);
    }

    /// An all-zero taximask still writes its eight words: the mask is fixed-length, so "knows
    /// nothing" is 48 bytes and not 16.
    #[test]
    fn an_empty_taximask_still_occupies_its_eight_words() {
        // Arrange / Act
        let (_, body) = show_taxi_nodes(1, 1, &[0; TAXI_MASK_SIZE]);

        // Assert
        assert_eq!(body.len(), 48);
        assert_eq!(body.get(16..), Some(&[0_u8; 32][..]));
    }

    /// The reply is one word. `NOT_ENOUGH_MONEY` is 3 (`SharedDefines.h:1964`).
    #[test]
    fn an_activate_reply_is_one_word() {
        // Arrange / Act
        let (opcode, body) = activate_taxi_reply(taxi_reply::NOT_ENOUGH_MONEY);

        // Assert
        assert_eq!(opcode, SMSG_ACTIVATETAXIREPLY);
        assert_eq!(body, vec![0x03, 0x00, 0x00, 0x00]);
        assert_eq!(taxi_reply::OK, 0, "and the success code really is zero");
    }

    /// `SMSG_NEW_TAXI_PATH` carries nothing — a header and no body. An accidental payload here
    /// would be read by the client as the start of the next field it does not expect.
    #[test]
    fn the_new_path_notice_has_no_body() {
        // Arrange / Act
        let (opcode, body) = new_taxi_path();

        // Assert
        assert_eq!(opcode, SMSG_NEW_TAXI_PATH);
        assert!(body.is_empty());
    }

    /// `CMSG_TAXINODE_STATUS_QUERY`/`CMSG_TAXIQUERYAVAILABLENODES` are a bare guid.
    #[test]
    fn a_taxi_guid_body_is_one_guid() {
        assert_eq!(
            read_taxi_guid(&9_u64.to_le_bytes()).expect("8 bytes parses"),
            9
        );
        assert!(read_taxi_guid(&[0; 7]).is_err());
    }

    /// `CMSG_ACTIVATETAXI` is guid, source, destination — in that order, not a symmetric pair
    /// that a transposition could swap unnoticed.
    #[test]
    fn an_activate_taxi_body_reads_guid_source_then_destination() {
        let mut body = 1_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&2_u32.to_le_bytes());
        body.extend_from_slice(&3_u32.to_le_bytes());
        assert_eq!(
            read_activate_taxi(&body).expect("16 bytes parses"),
            ActivateTaxi {
                guid: 1,
                source_node: 2,
                destination_node: 3
            }
        );
    }

    /// `CMSG_ACTIVATETAXIEXPRESS` skips the total-cost field entirely — it is never part of the
    /// parsed result, matching the reference's underscore-prefixed, never-read local.
    #[test]
    fn an_activate_taxi_express_body_skips_the_discarded_total_cost() {
        let mut body = 1_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&999_u32.to_le_bytes()); // total cost, discarded
        body.extend_from_slice(&3_u32.to_le_bytes()); // node count
        for node in [10_u32, 20, 30] {
            body.extend_from_slice(&node.to_le_bytes());
        }
        assert_eq!(
            read_activate_taxi_express(&body).expect("a well-formed chain parses"),
            ActivateTaxiExpress {
                guid: 1,
                nodes: vec![10, 20, 30]
            }
        );
    }

    /// An empty node chain is a legal (if useless) body: zero nodes, not an error.
    #[test]
    fn an_activate_taxi_express_body_with_no_nodes_is_an_empty_chain() {
        let mut body = 1_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(&0_u32.to_le_bytes());
        assert_eq!(
            read_activate_taxi_express(&body).expect("a zero-node chain still parses"),
            ActivateTaxiExpress {
                guid: 1,
                nodes: vec![]
            }
        );
    }

    /// A declared node count longer than the body actually carries is refused, not silently
    /// truncated.
    #[test]
    fn a_short_node_chain_is_refused_not_truncated() {
        let mut body = 1_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(&5_u32.to_le_bytes()); // claims 5 nodes
        body.extend_from_slice(&10_u32.to_le_bytes()); // but only 1 follows
        assert!(read_activate_taxi_express(&body).is_err());
    }

    /// A node count of `u32::MAX` over a 16-byte body must fail fast on the missing bytes, not
    /// attempt a multi-gigabyte `Vec::with_capacity` first — the denial-of-service this parser's capacity cap
    /// exists to close.
    #[test]
    fn an_absurd_node_count_over_a_tiny_body_fails_without_a_huge_allocation() {
        let mut body = 1_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(&u32::MAX.to_le_bytes()); // claims 4 billion nodes
        assert!(read_activate_taxi_express(&body).is_err());
    }
}
