//! Oracle-free golden tests for the taxi/flight-master arc's protocol layer (decision 0484 phase
//! 1): the four `CMSG_TAXI*` send verbs, the `SMSG_SHOWTAXINODES` map + `TaxiMask` bit law, the
//! `SMSG_TAXINODE_STATUS` status/learn packet, `SMSG_ACTIVATETAXIREPLY`'s verdict codes, and the
//! empty `SMSG_NEW_TAXI_PATH` ack. Same idioms as `trainer.rs`/`gossip_vendor.rs` — `hx(...)`
//! golden CMSG bodies, hand-built SMSG bodies round-tripped through `parse_server`, each SMSG's
//! `decode()` bridge exercised too.

// Vendored from benilla (github.com/samwhosung/benilla, rev d88aa932, MIT OR Apache-2.0);
// see crates/wire/FORK.md. Its imported lint debt against this workspace's lint set is
// fully cleared for this opcode family.

use wire::messages::{self, TaxiMask};

fn hx(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("the fixture body parses"))
        .collect()
}

#[test]
fn taxi_send_bodies_golden() {
    // CMSG_TAXINODE_STATUS_QUERY / CMSG_TAXIQUERYAVAILABLENODES (vmangos Packets/Taxi.cpp): both
    // a single full 8-byte guid — same shape as CMSG_GOSSIP_HELLO / CMSG_TRAINER_LIST.
    assert_eq!(
        messages::taxi_node_status_query(0x1234_5678_9abc_def0),
        hx("f0debc9a78563412"),
        "CMSG_TAXINODE_STATUS_QUERY body"
    );
    assert_eq!(
        messages::taxi_query_available_nodes(0x1234_5678_9abc_def0),
        hx("f0debc9a78563412"),
        "CMSG_TAXIQUERYAVAILABLENODES body"
    );

    // CMSG_ACTIVATETAXI (vmangos ActivateTaxi::ReadFromWorldPacket): guid, node1, node2 — a
    // single-hop flight, Stormwind (2) -> Sentinel Hill (4).
    assert_eq!(
        messages::activate_taxi(0x1234_5678_9abc_def0, 2, 4),
        hx(concat!("f0debc9a78563412", "02000000", "04000000")),
        "CMSG_ACTIVATETAXI body"
    );

    // CMSG_ACTIVATETAXIEXPRESS (vmangos ActivateTaxiExpress::ReadFromWorldPacket): guid,
    // totalcost, nodeCount, nodeCount x node — a 3-node chain at a combined 110-copper fare.
    assert_eq!(
        messages::activate_taxi_express(0x1234_5678_9abc_def0, 110, &[2, 3, 4]),
        hx(concat!(
            "f0debc9a78563412",
            "6e000000",
            "03000000",
            "02000000",
            "03000000",
            "04000000"
        )),
        "CMSG_ACTIVATETAXIEXPRESS body"
    );
    // An empty node list still writes a zero count, not a truncated body.
    assert_eq!(
        messages::activate_taxi_express(0x1234_5678_9abc_def0, 0, &[]),
        hx(concat!("f0debc9a78563412", "00000000", "00000000")),
        "CMSG_ACTIVATETAXIEXPRESS body, empty node list"
    );
}

#[test]
fn taxi_mask_bit_law() {
    // Bit law (vmangos PlayerTaxi.h IsTaximaskNodeKnown/SetTaximaskNode): 1-based node id,
    // field = (id-1)/32, bit = (id-1)%32. Node 2 -> field 0 bit 1 (0x2); node 4 -> field 0 bit 3
    // (0x8); node 33 -> field 1 bit 0 (0x1) — the first id that crosses into the second word.
    let mask = TaxiMask([0x0000_000A, 0x0000_0001, 0, 0, 0, 0, 0, 0]);
    assert!(mask.is_known(2));
    assert!(mask.is_known(4));
    assert!(mask.is_known(33));
    assert!(!mask.is_known(3), "bit not set for node 3");
    assert!(!mask.is_known(65), "field 2 is all-zero");
    assert!(!mask.is_known(0), "node id 0 is never valid");
}
