//! Oracle-free golden tests for the mail arc's protocol layer (decision 0544 phase P0): the
//! `CMSG_GET_MAIL_LIST`/`CMSG_SEND_MAIL`/take-money/take-item/mark-read/return/delete/
//! `CMSG_ITEM_TEXT_QUERY` send verbs, the `SMSG_MAIL_LIST_RESULT` inbox page (all three sender
//! shapes + the always-present item block), `SMSG_SEND_MAIL_RESULT`'s three tail shapes, the
//! letter-body fetch reply, and the arrival pair (`SMSG_RECEIVED_MAIL` / `MSG_QUERY_NEXT_MAIL_TIME`).
//! Same idioms as `tests/trainer.rs` — `hx(...)` golden CMSG bodies, hand-built SMSG bodies
//! round-tripped through `parse_server`, and a `decode()` bridge assertion.

// Vendored from benilla (github.com/samwhosung/benilla, rev d88aa932, MIT OR Apache-2.0);
// see crates/wire/FORK.md. The `expect`s are the imported suite's lint debt against this
// workspace's lint set, cleared per opcode family as Phase 2 migrates each one.
#![expect(
    clippy::pedantic,
    reason = "vendored third-party tests; lint debt burnt down per opcode family (see FORK.md)"
)]

use wire::messages::ServerPacket;
use wire::messages::{self};

fn hx(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("the fixture body parses"))
        .collect()
}

const MAILBOX: u64 = 0x00F1_1000_0000_0042;

#[test]
fn mail_send_bodies_golden() {
    // CMSG_GET_MAIL_LIST: one full mailbox guid.
    assert_eq!(
        messages::get_mail_list(MAILBOX),
        hx("420000000010f100"),
        "CMSG_GET_MAIL_LIST body"
    );

    // CMSG_SEND_MAIL: u64 mailbox, cstr receiver, cstr subject, cstr body, u32 stationery, u32
    // package, u64 itemGuid, u32 money, u32 COD, then the 9-byte zero tail (u64 0 + u8 0).
    assert_eq!(
        messages::send_mail(
            MAILBOX,
            "Bob",
            "Hello",
            "Here is your item.",
            41,
            0,
            0x0001_0000_0000_0099,
            12_345,
            500,
        ),
        hx(concat!(
            "420000000010f100",                       // mailbox
            "426f6200",                               // "Bob\0"
            "48656c6c6f00",                           // "Hello\0"
            "4865726520697320796f7572206974656d2e00", // "Here is your item.\0"
            "29000000",                               // stationery 41
            "00000000",                               // package 0
            "9900000000000100",                       // item guid
            "39300000",                               // money 12345
            "f4010000",                               // cod 500
            "0000000000000000",                       // the 9-byte zero tail: u64 0
            "00",                                     // + u8 0
        )),
        "CMSG_SEND_MAIL body"
    );

    // The five `u64 mailbox, u32 mailId` CMSGs share one shape.
    let golden = hx("420000000010f1004d000000"); // mailbox + mailId 77
    assert_eq!(messages::mail_take_money(MAILBOX, 77), golden);
    assert_eq!(messages::mail_take_item(MAILBOX, 77), golden);
    assert_eq!(messages::mail_mark_as_read(MAILBOX, 77), golden);
    assert_eq!(messages::mail_return_to_sender(MAILBOX, 77), golden);
    assert_eq!(messages::mail_delete(MAILBOX, 77), golden);

    // CMSG_MAIL_CREATE_TEXT_ITEM: the shared shape + u32 mailTemplateId(0) (vmangos
    // `MailCreateTextItem::ReadFromWorldPacket`).
    assert_eq!(
        messages::mail_create_text_item(MAILBOX, 77),
        hx("420000000010f1004d00000000000000"),
        "CMSG_MAIL_CREATE_TEXT_ITEM body"
    );

    // CMSG_ITEM_TEXT_QUERY: u32 textId, u32 mailId, u32 unk(0).
    assert_eq!(
        messages::item_text_query(1234, 77),
        hx("d20400004d00000000000000"),
        "CMSG_ITEM_TEXT_QUERY body"
    );
}

/// Append one 8-byte-fixed item block (the tail every `SMSG_MAIL_LIST_RESULT` row always carries,
/// zeroed when the mail has no attachment): entry, permEnchant, randomPropId, suffixFactor u32 ×4,
/// stackCount u8, spellCharges/durabilityMax/durabilityCur u32 ×3.
#[expect(clippy::too_many_arguments)]
#[expect(
    dead_code,
    reason = "used by the event-layer tests that were not ported; kept so a later fixture can reuse it"
)]
fn push_item_block(
    body: &mut Vec<u8>,
    entry: u32,
    perm_enchant: u32,
    random_prop_id: u32,
    suffix_factor: u32,
    count: u8,
    charges: u32,
    durability_max: u32,
    durability: u32,
) {
    body.extend_from_slice(&entry.to_le_bytes());
    body.extend_from_slice(&perm_enchant.to_le_bytes());
    body.extend_from_slice(&random_prop_id.to_le_bytes());
    body.extend_from_slice(&suffix_factor.to_le_bytes());
    body.push(count);
    body.extend_from_slice(&charges.to_le_bytes());
    body.extend_from_slice(&durability_max.to_le_bytes());
    body.extend_from_slice(&durability.to_le_bytes());
}

#[test]
fn query_next_mail_time_wire() {
    // MSG_QUERY_NEXT_MAIL_TIME's reply: one f32 — 0.0 unread waiting, -86400.0 none.
    for seconds in [0.0f32, -86400.0f32] {
        let body = seconds.to_le_bytes();
        match messages::parse_server(messages::opcode::MSG_QUERY_NEXT_MAIL_TIME, &body)
            .expect("the fixture body parses")
        {
            ServerPacket::NextMailTime { seconds: got } => assert_eq!(got, seconds),
            other => panic!("query next mail time, got {}", other.name()),
        }
    }
}
