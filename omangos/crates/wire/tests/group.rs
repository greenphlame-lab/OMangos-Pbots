//! Golden tests for the group/party opcode family — invite/accept/decline/kick/leader/disband, the
//! loot method, the roster push (`SMSG_GROUP_LIST`), party command feedback, live member stats for
//! the party/raid frame, minimap pings, raid subgroup management, raid-target icons, and ready
//! checks. CMSG bodies are asserted byte-exact against the builder output; SMSG bodies are hand-built
//! per the vmangos layouts (cited inline) and round-tripped through `parse_server` + `decode`. See
//! `tests/common` for the shared `hx()` fixture helper and methodology note.

// Vendored from benilla (github.com/samwhosung/benilla, rev d88aa932, MIT OR Apache-2.0);
// see crates/wire/FORK.md. The `expect`s are the imported suite's lint debt against this
// workspace's lint set, cleared per opcode family as Phase 2 migrates each one.
#![expect(
    clippy::indexing_slicing,
    clippy::pedantic,
    reason = "vendored third-party tests; lint debt burnt down per opcode family (see FORK.md)"
)]

mod common;

use common::hx;
use wire::messages::ServerPacket;
use wire::messages::{
    self, GROUP_MEMBER_ASSISTANT, GroupLootInfo, GroupMemberEntry, member_status, opcode,
};

/// Every CMSG builder in the family, byte-exact — including the empty-body ones (asserting an
/// empty `Vec`) and the `raid_target_set` vs `raid_target_request` distinction.
#[test]
fn cmsg_bodies_golden() {
    let guid = 0x1234_5678_9abc_def0u64;
    let guid_hex = "f0debc9a78563412";

    // CMSG_GROUP_INVITE / CMSG_GROUP_UNINVITE (vmangos Group.cpp:4-7 / 9-12): one cstring.
    assert_eq!(
        messages::group_invite("Bob"),
        hx("426f6200"),
        "CMSG_GROUP_INVITE body"
    );
    assert_eq!(
        messages::group_uninvite("Bob"),
        hx("426f6200"),
        "CMSG_GROUP_UNINVITE body"
    );

    // CMSG_GROUP_ACCEPT / DECLINE / DISBAND / RAID_CONVERT (vmangos Opcodes.cpp: NullClientPacket):
    // all empty.
    assert_eq!(
        messages::group_accept(),
        Vec::<u8>::new(),
        "CMSG_GROUP_ACCEPT body"
    );
    assert_eq!(
        messages::group_decline(),
        Vec::<u8>::new(),
        "CMSG_GROUP_DECLINE body"
    );
    assert_eq!(
        messages::group_disband(),
        Vec::<u8>::new(),
        "CMSG_GROUP_DISBAND body"
    );
    assert_eq!(
        messages::group_raid_convert(),
        Vec::<u8>::new(),
        "CMSG_GROUP_RAID_CONVERT body"
    );

    // CMSG_GROUP_UNINVITE_GUID / CMSG_GROUP_SET_LEADER / CMSG_REQUEST_PARTY_MEMBER_STATS: a full guid.
    assert_eq!(
        messages::group_uninvite_guid(guid),
        hx(guid_hex),
        "CMSG_GROUP_UNINVITE_GUID body"
    );
    assert_eq!(
        messages::group_set_leader(guid),
        hx(guid_hex),
        "CMSG_GROUP_SET_LEADER body"
    );
    assert_eq!(
        messages::request_party_member_stats(guid),
        hx(guid_hex),
        "CMSG_REQUEST_PARTY_MEMBER_STATS body"
    );

    // CMSG_LOOT_METHOD (Group.cpp:26-31): u32 method, full guid lootMaster, u32 threshold.
    assert_eq!(
        messages::loot_method(2, guid, 3),
        hx(concat!("02000000", "f0debc9a78563412", "03000000")),
        "CMSG_LOOT_METHOD body"
    );

    // CMSG_GROUP_CHANGE_SUB_GROUP (Group.cpp:45-49): cstring name + u8 groupNr.
    assert_eq!(
        messages::group_change_sub_group("Bar", 5),
        hx("4261720005"),
        "CMSG_GROUP_CHANGE_SUB_GROUP body"
    );

    // CMSG_GROUP_SWAP_SUB_GROUP (Group.cpp:51-55): cstring name + cstring nameSwapWith.
    assert_eq!(
        messages::group_swap_sub_group("A", "B"),
        hx("41004200"),
        "CMSG_GROUP_SWAP_SUB_GROUP body"
    );

    // CMSG_GROUP_ASSISTANT_LEADER (Group.cpp:66-74, 1.12 guid branch): full guid + u8 flag.
    assert_eq!(
        messages::group_assistant_leader(guid, true),
        hx(concat!("f0debc9a78563412", "01")),
        "CMSG_GROUP_ASSISTANT_LEADER body, grant"
    );
    assert_eq!(
        messages::group_assistant_leader(guid, false),
        hx(concat!("f0debc9a78563412", "00")),
        "CMSG_GROUP_ASSISTANT_LEADER body, revoke"
    );

    // MSG_MINIMAP_PING, outbound (Group.cpp:33-37): f32 x, f32 y — no guid.
    assert_eq!(
        messages::minimap_ping(1.0, 2.0),
        hx("0000803f00000040"),
        "MSG_MINIMAP_PING outbound body"
    );

    // MSG_RAID_TARGET_UPDATE, client bodies (Group.cpp:77-82): icon+guid to set/clear one icon, a
    // lone 0xFF to ask for the current set — the two builders are never interchangeable byte-shapes.
    assert_eq!(
        messages::raid_target_set(3, guid),
        hx(concat!("03", "f0debc9a78563412")),
        "raid_target_set body"
    );
    assert_eq!(
        messages::raid_target_set(1, 0),
        hx(concat!("01", "0000000000000000")),
        "raid_target_set clear (guid 0) body"
    );
    assert_eq!(
        messages::raid_target_request(),
        hx("ff"),
        "raid_target_request body"
    );

    // MSG_RAID_READY_CHECK, client bodies (Group.cpp:84-92): empty to start, one byte to answer.
    assert_eq!(
        messages::ready_check_start(),
        Vec::<u8>::new(),
        "ready_check_start body"
    );
    assert_eq!(
        messages::ready_check_answer(true),
        hx("01"),
        "ready_check_answer(true) body"
    );
    assert_eq!(
        messages::ready_check_answer(false),
        hx("00"),
        "ready_check_answer(false) body"
    );
}

/// `SMSG_GROUP_LIST`, raid shape: `groupType == 1`, one member carrying the raid-assistant bit
/// (`0x80`), round-robin loot (so `looterGuid` is `0` — vmangos only fills it for master loot).
#[test]
fn group_list_raid_with_assistant_flag() {
    let mut body = vec![1u8]; // groupType: raid
    body.push(0x02); // ownGroupAndAssistantFlag: subgroup 2, not assistant
    body.extend_from_slice(&1u32.to_le_bytes()); // memberCount

    body.extend_from_slice(b"Dave\0");
    body.extend_from_slice(&0x4444u64.to_le_bytes());
    body.push(member_status::ONLINE);
    body.push(GROUP_MEMBER_ASSISTANT | 0x01); // subgroup 1, assistant

    body.extend_from_slice(&0x4444u64.to_le_bytes()); // leaderGuid: Dave

    body.push(1); // lootMethod: round-robin
    body.extend_from_slice(&0u64.to_le_bytes()); // looterGuid: 0 (not master loot)
    body.push(2); // lootThreshold
    body.push(0); // dungeonDifficulty

    let p =
        messages::parse_server(opcode::SMSG_GROUP_LIST, &body).expect("the fixture body parses");
    match &p {
        ServerPacket::GroupList {
            group_type,
            own_flags,
            members,
            leader,
            loot,
        } => {
            assert_eq!(*group_type, 1);
            assert_eq!(*own_flags, 0x02);
            assert_eq!(
                members,
                &vec![GroupMemberEntry {
                    name: "Dave".into(),
                    guid: 0x4444,
                    status: member_status::ONLINE,
                    flags: GROUP_MEMBER_ASSISTANT | 0x01,
                }]
            );
            assert!(members[0].flags & GROUP_MEMBER_ASSISTANT != 0);
            assert_eq!(*leader, 0x4444);
            assert_eq!(
                *loot,
                Some(GroupLootInfo {
                    method: 1,
                    master: 0,
                    threshold: 2,
                })
            );
        }
        other => panic!("expected GroupList, got {}", other.name()),
    }
}

/// The offline-miss reply (`Handlers/GroupHandler.cpp:763-774`, the not-in-raid-with-us branch):
/// `SMSG_PARTY_MEMBER_STATS_FULL`, mask `STATUS` only, status `MEMBER_STATUS_OFFLINE` (`0`).
#[test]
fn party_member_stats_offline_miss_is_status_only() {
    let body = hx(concat!(
        "015c",     // packed guid 0x5C
        "01000000", // mask: STATUS only
        "00",       // status: offline
    ));
    let p = messages::parse_server(opcode::SMSG_PARTY_MEMBER_STATS_FULL, &body)
        .expect("the fixture body parses");
    match &p {
        ServerPacket::PartyMemberStats { guid, full, info } => {
            assert_eq!(*guid, 0x5C);
            assert!(*full);
            assert_eq!(info.status, Some(member_status::OFFLINE));
            assert_eq!(info.cur_hp, None);
        }
        other => panic!("expected PartyMemberStats, got {}", other.name()),
    }
}
