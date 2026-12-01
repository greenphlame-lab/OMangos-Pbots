//! The party/raid family: invites, the roster commands, loot method, raid markers, ready checks,
//! minimap pings and `/roll`.
//!
//! | `SMSG_GROUP_LIST` `0x7D` | out | group type + own flags + count + rows + leader (+ loot block) |
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_GROUP_INVITE` `0x06E` | in | cstring target name |
//! | `SMSG_GROUP_INVITE` `0x06F` | out | cstring inviter name |
//! | `CMSG_GROUP_ACCEPT` `0x072` | in | empty |
//! | `CMSG_GROUP_DECLINE` `0x073` | in | empty |
//! | `SMSG_GROUP_DECLINE` `0x074` | out | cstring decliner name |
//! | `CMSG_GROUP_UNINVITE` `0x075` | in | cstring member name |
//! | `CMSG_GROUP_UNINVITE_GUID` `0x076` | in | `u64` member guid |
//! | `SMSG_GROUP_UNINVITE` `0x077` | out | empty |
//! | `CMSG_GROUP_SET_LEADER` `0x078` | in | `u64` new leader guid |
//! | `SMSG_GROUP_SET_LEADER` `0x079` | out | cstring new leader name |
//! | `CMSG_LOOT_METHOD` `0x07A` | in | `u32` method + `u64` master + `u32` threshold |
//! | `CMSG_GROUP_DISBAND` `0x07B` | in | empty |
//! | `SMSG_PARTY_COMMAND_RESULT` `0x07F` | out | `u32` operation + cstring member + `u32` result |
//! | `MSG_MINIMAP_PING` `0x1D5` | in | `f32` x + `f32` y |
//! | `MSG_MINIMAP_PING` `0x1D5` | out | `u64` pinger + `f32` x + `f32` y |
//! | `MSG_RANDOM_ROLL` `0x1FB` | in | `u32` minimum + `u32` maximum |
//! | `MSG_RANDOM_ROLL` `0x1FB` | out | `u32` min + `u32` max + `u32` roll + `u64` roller |
//! | `CMSG_GROUP_CHANGE_SUB_GROUP` `0x27E` | in | cstring member name + `u8` subgroup |
//! | `CMSG_REQUEST_PARTY_MEMBER_STATS` `0x27F` | in | `u64` member guid |
//! | `CMSG_GROUP_SWAP_SUB_GROUP` `0x280` | in | cstring name + cstring name |
//! | `CMSG_GROUP_RAID_CONVERT` `0x28E` | in | empty |
//! | `CMSG_GROUP_ASSISTANT_LEADER` `0x28F` | in | `u64` member guid + `u8` flag |
//! | `MSG_RAID_TARGET_UPDATE` `0x321` | in | `u8` icon, **and** a `u64` guid unless it is `0xFF` |
//! | `MSG_RAID_TARGET_UPDATE` `0x321` | out | see [`raid_target_set`] / [`raid_target_list`] |
//! | `MSG_RAID_READY_CHECK` `0x322` | in | empty (start), or `u8` state (answer) |
//! | `MSG_RAID_READY_CHECK` `0x322` | out | empty (start), or `u64` guid + `u8` state (answer) |
//!
//! ## Three body shapes decided by size or by a sentinel, not by a field
//!
//! Each of these is a place where a fixed-shape model is simply wrong, and the reference's own
//! control flow says so:
//!
//! - `MSG_RAID_READY_CHECK` inbound branches on `recv_data.empty()`: an empty body starts a check
//!   (leader/assistant only), a one-byte body answers one. Outbound it branches the same way, and
//!   the two branches also have **different recipient sets** — the start broadcasts, the answer
//!   goes to the leader alone.
//! - `MSG_RAID_TARGET_UPDATE` inbound reads `uint8 x` and only then decides: `0xFF` is "send me
//!   the whole list" and consumes nothing further, anything else is followed by a guid. Reading
//!   the guid unconditionally over-reads the query form by 8 bytes.
//! - `MSG_RAID_TARGET_UPDATE` outbound is a **list terminated by the frame**, not a fixed array —
//!   see [`raid_target_list`].
//!
//! ## The icon index is a `u8`, and the range check is not the parser's job
//!
//! `HandleRaidTargetUpdateOpcode` reads a plain `uint8` and hands it to `Group::SetTargetIcon`,
//! which does the bounds test itself (`if (id >= TARGET_ICON_COUNT) return;`). The typed crate
//! modelled the field as a closed `RaidTargetIndex` covering `0..=8` plus `0xFF`, so a value in
//! `9..=0xFE` failed to parse **the whole frame** rather than being ignored one field deep.
//! Latent with a stock client — its raid UI only ever emits `0..=7` or the `0xFF` query — but the
//! same shape as every other defect this migration has found, and the reason
//! [`read_raid_target_update`] returns the byte.
//!
//! The same applies to `CMSG_LOOT_METHOD`, whose three fields the reference reads as
//! `uint32 lootMethod`, `ObjectGuid lootMaster`, `uint32 lootThreshold` and only *then* casts to
//! `LootMethod` / `ItemQualities` inside the setters. The typed crate read each `u32`, **narrowed
//! it to `u8`**, and required the result to be a known enum member.
//!
//! ## `SMSG_GROUP_LIST` has two shapes and the short one is all zeroes
//!
//! `Group::SendUpdateTo` writes a roster: the group type, the RECIPIENT's own flags byte, a count
//! of the OTHER members, one record each, the leader guid, and — only when the group has more than
//! one member — a four-field loot block. Every recipient gets a different packet, because the run
//! lists everyone but them.
//!
//! The other shape is `data.Initialize(SMSG_GROUP_LIST, 24); data << uint64(0) << uint64(0) <<
//! uint64(0);` — twenty-four zero bytes, sent to a member who just left and to every survivor of a
//! disband. It is the ONLY packet either gets: 1.12 suppresses `SMSG_GROUP_DESTROYED` on both
//! paths, and the client's party AND raid frames drop their roster from this list rather than from
//! the destroy. The client reads the first fourteen bytes (type, own flags, count, leader) and
//! stops, so the trailing ten are inert — they are written because the reference writes them and
//! the frame length is observable.
//!
//! The count is `GetMembersCount() - 1`, and the loot block is gated on that same expression being
//! non-zero — so a one-member group sends a count of `0` and no loot block at all.
//!
//! upstream: classic/src/game/Groups/Group.cpp `Group::SendUpdateTo` (:668-710); the cleared form
//! is `Group::RemoveMember` (:456-458) and `Group::Disband` (:546-548).

use std::io;

use crate::opcodes::{
    MSG_MINIMAP_PING, MSG_RAID_READY_CHECK, MSG_RAID_TARGET_UPDATE, MSG_RANDOM_ROLL,
    SMSG_GROUP_DECLINE, SMSG_GROUP_INVITE, SMSG_GROUP_LIST, SMSG_GROUP_SET_LEADER,
    SMSG_GROUP_UNINVITE, SMSG_PARTY_COMMAND_RESULT, ServerOpcode,
};
use crate::primitives::{read_cstring, read_f32_le, read_u8, read_u32_le, read_u64_le};

/// The number of raid-target marker slots a group has, and therefore the highest index
/// [`raid_target_list`] can name. upstream: classic/src/game/Groups/Group.h:43 —
/// `#define TARGET_ICON_COUNT 8`.
pub const TARGET_ICON_COUNT: usize = 8;

/// The `MSG_RAID_TARGET_UPDATE` icon index that means "send me the whole list" rather than naming
/// a slot. upstream: classic/src/game/Groups/GroupHandler.cpp:457 — `if (x == 0xFF)`.
pub const RAID_TARGET_REQUEST_ICONS: u8 = 0xFF;

/// One row of a `SMSG_GROUP_LIST` roster — every member except the recipient.
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::SendUpdateTo` (:692-695).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupListMember<'a> {
    /// The member's name, written as a C-string.
    pub name: &'a str,
    /// The member's FULL guid.
    pub guid: u64,
    /// `GetGroupMemberStatus` — the online/dead/ghost bitfield, `0` for an offline member.
    pub status: u8,
    /// `group | (assistant ? 0x80 : 0)` — the subgroup index with the assistant bit.
    pub flags: u8,
}

/// The loot rules a group of more than one member carries at the end of its roster.
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::SendUpdateTo` (:700-706).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupLootRules {
    /// `m_lootMethod`.
    pub method: u8,
    /// `m_masterLooterGuid`, or a zero guid unless the method is master loot — the reference
    /// substitutes the empty guid itself rather than leaving the field out.
    pub master_looter: u64,
    /// `m_lootThreshold`.
    pub threshold: u8,
}

/// `SMSG_GROUP_LIST` — one recipient's view of their group.
///
/// `rows` must EXCLUDE the recipient: the count the reference writes is
/// `GetMembersCount() - 1` and the loop `continue`s on the recipient's own guid. `loot` is `None`
/// for a one-member group, matching the `if (GetMembersCount() - 1)` gate.
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::SendUpdateTo` (:683-707).
#[must_use]
pub fn group_list(
    group_type: u8,
    own_flags: u8,
    rows: &[GroupListMember<'_>],
    leader: u64,
    loot: Option<GroupLootRules>,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8 + rows.len() * 24);
    body.push(group_type);
    body.push(own_flags);
    body.extend_from_slice(&u32::try_from(rows.len()).unwrap_or(0).to_le_bytes());
    for row in rows {
        body.extend_from_slice(row.name.as_bytes());
        body.push(0);
        body.extend_from_slice(&row.guid.to_le_bytes());
        body.push(row.status);
        body.push(row.flags);
    }
    body.extend_from_slice(&leader.to_le_bytes());
    if let Some(rules) = loot {
        body.push(rules.method);
        body.extend_from_slice(&rules.master_looter.to_le_bytes());
        body.push(rules.threshold);
        body.push(0); // Heroic Mod Group — unused in vanilla
    }
    (SMSG_GROUP_LIST, body)
}

/// `SMSG_GROUP_LIST` in its cleared form: twenty-four zero bytes.
///
/// This is the only packet a leaving member or a disband survivor gets — see the module doc.
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::RemoveMember` (:456-458),
/// `Group::Disband` (:546-548) — `data.Initialize(SMSG_GROUP_LIST, 24);
/// data << uint64(0) << uint64(0) << uint64(0);`
#[must_use]
pub fn group_list_cleared() -> (ServerOpcode, Vec<u8>) {
    (SMSG_GROUP_LIST, vec![0_u8; 24])
}

/// Builds `SMSG_GROUP_INVITE` — the popup on the invitee's screen. One cstring: the **inviter's**
/// name, not the invitee's.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleGroupInviteOpcode`
/// (:177-178) — `WorldPacket data(SMSG_GROUP_INVITE, 10); data << initiator->GetName();`
#[must_use]
pub fn group_invite(inviter_name: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(inviter_name.len() + 1);
    push_cstring(&mut body, inviter_name);
    (SMSG_GROUP_INVITE, body)
}

/// Builds `SMSG_GROUP_DECLINE` — "X has declined your invitation", sent to the LEADER alone. One
/// cstring: the decliner's name.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleGroupDeclineOpcode`
/// (:245-246) — `WorldPacket data(SMSG_GROUP_DECLINE, 10); data << GetPlayer()->GetName();`
#[must_use]
pub fn group_decline(decliner_name: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(decliner_name.len() + 1);
    push_cstring(&mut body, decliner_name);
    (SMSG_GROUP_DECLINE, body)
}

/// Builds `SMSG_GROUP_UNINVITE` — an **empty** body meaning "you have been removed from the
/// group", sent to the kicked member only.
///
/// Not to be confused with the inbound `CMSG_GROUP_UNINVITE` (`0x075`), which is a different
/// opcode number with a cstring body, nor with `SMSG_GROUP_DESTROYED` (`0x07C`), which says the
/// group itself is gone and which 1.12 never actually sends (every route into `Group::Disband`
/// passes `hideDestroy`).
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::RemoveMember` — the `GROUP_KICK` arm's
/// `WorldPacket data(SMSG_GROUP_UNINVITE, 0); player->GetSession()->SendPacket(data);`
#[must_use]
pub fn group_uninvite() -> (ServerOpcode, Vec<u8>) {
    (SMSG_GROUP_UNINVITE, Vec::new())
}

/// Builds `SMSG_GROUP_SET_LEADER` — "X is now the group leader", broadcast to the whole group.
/// One cstring: the new leader's **name**. The guid never rides this packet; the client resolves
/// the name against the roster it already has.
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::ChangeLeader` (:498-499) —
/// `WorldPacket data(SMSG_GROUP_SET_LEADER, slot->name.size() + 1); data << slot->name;` and the
/// identical pair in `Group::RemoveMember`'s `leaderChanged` arm (:468-469).
#[must_use]
pub fn group_set_leader(leader_name: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(leader_name.len() + 1);
    push_cstring(&mut body, leader_name);
    (SMSG_GROUP_SET_LEADER, body)
}

/// Builds `SMSG_PARTY_COMMAND_RESULT` — the line the client prints after a party command
/// ("you have invited X", "X is already in a group", "you are not the party leader").
///
/// `operation` and `result` are plain `uint32`s: the reference casts its `PartyOperation` /
/// `PartyResult` enumerators at the `<<` and validates neither, so any code the world layer wants
/// to state is sendable. `PARTY_OP_INVITE` is `0` and `PARTY_OP_LEAVE` is `2` — note the gap;
/// `1` is not an operation in 1.12 (`WorldSession.h:102-106`).
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::SendPartyResult` (:47-50) —
/// `data << uint32(operation); data << member; data << uint32(res);`
#[must_use]
pub fn party_command_result(operation: u32, member: &str, result: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + member.len() + 1 + 4);
    body.extend_from_slice(&operation.to_le_bytes());
    push_cstring(&mut body, member);
    body.extend_from_slice(&result.to_le_bytes());
    (SMSG_PARTY_COMMAND_RESULT, body)
}

/// Builds the outbound `MSG_MINIMAP_PING` — a ping relayed to the rest of the group. The guid is
/// the **pinger's**, prepended to the coordinates the client sent.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleMinimapPingOpcode`
/// (:409-412) — `WorldPacket data(MSG_MINIMAP_PING, (8 + 4 + 4)); data <<
/// GetPlayer()->GetObjectGuid(); data << float(x); data << float(y);`
#[must_use]
pub fn minimap_ping(pinger: u64, x: f32, y: f32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&pinger.to_le_bytes());
    body.extend_from_slice(&x.to_le_bytes());
    body.extend_from_slice(&y.to_le_bytes());
    (MSG_MINIMAP_PING, body)
}

/// Builds the outbound `MSG_RANDOM_ROLL` — the `/roll` result line. The requested range is echoed
/// back before the roll, and the roller's guid comes **last**.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleRandomRollOpcode`
/// (:433-437) — `data << uint32(minimum); data << uint32(maximum); data << uint32(roll); data <<
/// GetPlayer()->GetObjectGuid();`
#[must_use]
pub fn random_roll(minimum: u32, maximum: u32, roll: u32, roller: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(20);
    body.extend_from_slice(&minimum.to_le_bytes());
    body.extend_from_slice(&maximum.to_le_bytes());
    body.extend_from_slice(&roll.to_le_bytes());
    body.extend_from_slice(&roller.to_le_bytes());
    (MSG_RANDOM_ROLL, body)
}

/// Builds the ready-check **prompt** — `MSG_RAID_READY_CHECK` with an empty body, broadcast to
/// the whole group. The empty body is the discriminant: it is what tells the client this is a
/// question and not somebody's answer.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleRaidReadyCheckOpcode`
/// (:562-563) — `WorldPacket data(MSG_RAID_READY_CHECK, 0); group->BroadcastPacket(data, true, -1);`
#[must_use]
pub fn ready_check_prompt() -> (ServerOpcode, Vec<u8>) {
    (MSG_RAID_READY_CHECK, Vec::new())
}

/// Builds a ready-check **answer** — `MSG_RAID_READY_CHECK` carrying who answered and what they
/// said, sent to the leader alone.
///
/// `state` is a plain `uint8` relayed verbatim; the reference never inspects it.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleRaidReadyCheckOpcode`
/// (:577-579) — `WorldPacket data(MSG_RAID_READY_CHECK, 9); data << GetPlayer()->GetObjectGuid();
/// data << uint8(state);`
#[must_use]
pub fn ready_check_answer(member: u64, state: u8) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(9);
    body.extend_from_slice(&member.to_le_bytes());
    body.push(state);
    (MSG_RAID_READY_CHECK, body)
}

/// Builds the single-marker `MSG_RAID_TARGET_UPDATE` broadcast: a leading `0` ("set targets"),
/// the slot index, and the marked guid (all-zero clears the slot).
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::SetTargetIcon` (:596-599) —
/// `WorldPacket data(MSG_RAID_TARGET_UPDATE, (1 + 1 + 8)); data << uint8(0); data << uint8(id);
/// data << targetGuid;`
#[must_use]
pub fn raid_target_set(index: u8, target: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(10);
    body.push(0);
    body.push(index);
    body.extend_from_slice(&target.to_le_bytes());
    (MSG_RAID_TARGET_UPDATE, body)
}

/// Builds the whole-list `MSG_RAID_TARGET_UPDATE` reply to a `0xFF` query: a leading `1`, then one
/// `u8 index` + `u64 guid` row per **set** marker.
///
/// **The empty slots are skipped, so this is a variable-length list terminated by the frame, not a
/// fixed array.** The reference's loop is `for (i…) { if (!m_targetIcons[i]) continue; data <<
/// uint8(i); data << m_targetIcons[i]; }` — a raid with two marks sends 19 bytes, not 73. This is
/// where the typed crate disagreed: its `Full` variant is `RaidTargetUpdate[8]`, an unconditional
/// eight rows, so this port padded every reply out with `(slot, 0)` rows the reference never
/// writes. A stock client lands in the same end state either way (a `0` guid on a slot clears it,
/// and the query is asked when the client has no marks of its own yet), but the bytes were not
/// the reference's and the shape could not express the reference's.
///
/// Slots past [`TARGET_ICON_COUNT`] cannot be named, because the reference's loop cannot reach
/// them — it iterates `0..TARGET_ICON_COUNT` over a fixed-size array.
///
/// upstream: classic/src/game/Groups/Group.cpp `Group::SendTargetIconList` (:653-663).
#[must_use]
pub fn raid_target_list(markers: &[u64; TARGET_ICON_COUNT]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(1 + TARGET_ICON_COUNT * 9);
    body.push(1);
    for (index, &guid) in markers.iter().enumerate() {
        if guid == 0 {
            continue;
        }
        // `index` is bounded by the array's own length, which is `TARGET_ICON_COUNT` (8).
        body.push(u8::try_from(index).unwrap_or(0));
        body.extend_from_slice(&guid.to_le_bytes());
    }
    (MSG_RAID_TARGET_UPDATE, body)
}

/// Parses the single-cstring bodies of `CMSG_GROUP_INVITE` and `CMSG_GROUP_UNINVITE`: the name of
/// the character to invite or to kick.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleGroupInviteOpcode`
/// (:57-58) and `WorldSession::HandleGroupUninviteOpcode` (:297-298) — `std::string membername;
/// recv_data >> membername;`
///
/// # Errors
/// Returns the underlying I/O error if the cstring is not terminated within the body.
pub fn read_group_name(body: &[u8]) -> io::Result<String> {
    read_cstring(&mut &body[..])
}

/// Parses the bare-guid bodies of `CMSG_GROUP_UNINVITE_GUID`, `CMSG_GROUP_SET_LEADER` and
/// `CMSG_REQUEST_PARTY_MEMBER_STATS`.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp
/// `WorldSession::HandleGroupUninviteGuidOpcode` (:252-253),
/// `WorldSession::HandleGroupSetLeaderOpcode` (:346-347) and
/// `WorldSession::HandleRequestPartyMemberStatsOpcode` (:762-763) —
/// `ObjectGuid guid; recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_group_guid(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// A parsed `CMSG_LOOT_METHOD` — how the group splits loot from now on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LootMethodChange {
    /// The `LootMethod` id, as the raw `uint32` the reference reads. `0` free-for-all,
    /// `1` round-robin, `2` master looter, `3` group loot, `4` need-before-greed — but the
    /// reference range-checks none of that here, it casts inside `Group::SetLootMethod`.
    pub method: u32,
    /// The master looter's guid. Meaningful only for `method == 2`; the client sends whatever is
    /// in its dropdown regardless, and the reference stores it unconditionally.
    pub master: u64,
    /// The `ItemQualities` id at or above which loot is rolled for rather than round-robined.
    /// Again a raw `uint32`; the cast happens in `Group::SetLootThreshold`.
    pub threshold: u32,
}

/// Parses `CMSG_LOOT_METHOD`.
///
/// All three numeric fields are the integers the C++ reads, **not** the typed crate's
/// `GroupLootSetting` / `ItemQuality` enums — see the module doc for what that cost.
///
/// upstream: classic/src/game/Loot/LootHandler.cpp `WorldSession::HandleLootMethodOpcode`
/// (:255-258) — `uint32 lootMethod; ObjectGuid lootMaster; uint32 lootThreshold; recv_data >>
/// lootMethod >> lootMaster >> lootThreshold;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 16 bytes the three fields need.
pub fn read_loot_method(body: &[u8]) -> io::Result<LootMethodChange> {
    let mut r = body;
    let method = read_u32_le(&mut r)?;
    let master = read_u64_le(&mut r)?;
    let threshold = read_u32_le(&mut r)?;
    Ok(LootMethodChange {
        method,
        master,
        threshold,
    })
}

/// Parses the inbound `MSG_MINIMAP_PING`: the minimap coordinates the client clicked. No guid —
/// the server supplies that itself on the way back out (see [`minimap_ping`]).
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleMinimapPingOpcode`
/// (:397-399) — `float x, y; recv_data >> x; recv_data >> y;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the two floats.
pub fn read_minimap_ping(body: &[u8]) -> io::Result<(f32, f32)> {
    let mut r = body;
    let x = read_f32_le(&mut r)?;
    let y = read_f32_le(&mut r)?;
    Ok((x, y))
}

/// Parses the inbound `MSG_RANDOM_ROLL`: the `/roll` bounds. Both are plain `uint32`s and neither
/// is validated here — the reference's `minimum > maximum || maximum > 10000` refusal is a
/// handler decision, not a parse one.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleRandomRollOpcode`
/// (:419-421) — `uint32 minimum, maximum; recv_data >> minimum; recv_data >> maximum;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the two words.
pub fn read_random_roll(body: &[u8]) -> io::Result<(u32, u32)> {
    let mut r = body;
    let minimum = read_u32_le(&mut r)?;
    let maximum = read_u32_le(&mut r)?;
    Ok((minimum, maximum))
}

/// Parses `CMSG_GROUP_CHANGE_SUB_GROUP`: the member to move, then the subgroup to move them into.
/// The subgroup is a plain `uint8`; the reference's `groupNr >= MAX_RAID_SUBGROUPS` refusal is a
/// handler decision made after the read.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp
/// `WorldSession::HandleGroupChangeSubGroupOpcode` (:494-497) — `std::string name; uint8 groupNr;
/// recv_data >> name; recv_data >> groupNr;`
///
/// # Errors
/// Returns the underlying I/O error if the cstring is unterminated or the subgroup byte is missing.
pub fn read_change_sub_group(body: &[u8]) -> io::Result<(String, u8)> {
    let mut r = body;
    let name = read_cstring(&mut r)?;
    let subgroup = read_u8(&mut r)?;
    Ok((name, subgroup))
}

/// Parses `CMSG_GROUP_SWAP_SUB_GROUP`: the two members whose subgroups trade places.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleGroupSwapSubGroupOpcode`
/// (:903-906) — `std::string playerName1, playerName2; recv_data >> playerName1; recv_data >>
/// playerName2;`
///
/// # Errors
/// Returns the underlying I/O error if either cstring is not terminated within the body.
pub fn read_swap_sub_group(body: &[u8]) -> io::Result<(String, String)> {
    let mut r = body;
    let first = read_cstring(&mut r)?;
    let second = read_cstring(&mut r)?;
    Ok((first, second))
}

/// Parses `CMSG_GROUP_ASSISTANT_LEADER`: the member, then the flag.
///
/// The flag is the reference's `(flag != 0)` test, not a `bool` decoded from a two-value set. The
/// typed crate used `read_bool_u8`, whose body is `match v { 0 => false, 1 => true, v =>
/// panic!(…) }` — a value the reference happily accepts unwound the connection's task off the
/// network.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp
/// `WorldSession::HandleGroupAssistantLeaderOpcode` (:529-532, :544) — `ObjectGuid guid; uint8
/// flag; recv_data >> guid; recv_data >> flag;` … `group->SetAssistant(guid, (flag != 0));`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid plus its flag byte.
pub fn read_assistant_leader(body: &[u8]) -> io::Result<(u64, bool)> {
    let mut r = body;
    let target = read_u64_le(&mut r)?;
    let assistant = read_u8(&mut r)? != 0;
    Ok((target, assistant))
}

/// Parses the inbound `MSG_RAID_TARGET_UPDATE`.
///
/// Returns the icon index and, for everything except the [`RAID_TARGET_REQUEST_ICONS`] query, the
/// guid that follows it. **The guid is only present when the index is not `0xFF`** — the
/// reference reads the byte first and only then reaches for the guid, so a query body is one byte
/// long and reading eight more would fail every query.
///
/// The index is returned as the `uint8` it is. `Group::SetTargetIcon` does the `>= 8` bounds test
/// itself, one field deep, where a bad value costs the request and not the frame.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleRaidTargetUpdateOpcode`
/// (:446-447, :457, :468-469) — `uint8 x; recv_data >> x;` … `if (x == 0xFF) …
/// else { ObjectGuid guid; recv_data >> guid; group->SetTargetIcon(x, guid); }`
///
/// # Errors
/// Returns the underlying I/O error if the body is empty, or if a non-query body has no guid.
pub fn read_raid_target_update(body: &[u8]) -> io::Result<(u8, Option<u64>)> {
    let mut r = body;
    let index = read_u8(&mut r)?;
    if index == RAID_TARGET_REQUEST_ICONS {
        return Ok((index, None));
    }
    Ok((index, Some(read_u64_le(&mut r)?)))
}

/// Parses the inbound `MSG_RAID_READY_CHECK`: `None` when the body is **empty** (the leader is
/// starting a check), `Some(state)` when it carries a byte (a member is answering).
///
/// The reference's discriminant is literally `recv_data.empty()`, so the emptiness is the message
/// — a model that requires a byte cannot express the start at all.
///
/// upstream: classic/src/game/Groups/GroupHandler.cpp `WorldSession::HandleRaidReadyCheckOpcode`
/// (:549, :566-567) — `if (recv_data.empty()) … else { uint8 state; recv_data >> state; … }`
///
/// # Errors
/// Infallible in practice — an empty body is the start form and any other body has its first byte
/// read — but it returns `io::Result` so it composes with the rest of the read path.
pub fn read_ready_check(body: &[u8]) -> io::Result<Option<u8>> {
    if body.is_empty() {
        return Ok(None);
    }
    Ok(Some(read_u8(&mut &body[..])?))
}

fn push_cstring(body: &mut Vec<u8>, s: &str) {
    body.extend_from_slice(s.as_bytes());
    body.push(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A three-member party as its leader sees it: the two OTHERS, a count of two, then the loot
    /// block.
    ///
    /// Expected bytes written from `Group::SendUpdateTo` (:684-706), not from this builder. The
    /// count is `GetMembersCount() - 1` and the loop skips the recipient, so a builder that
    /// included the recipient would produce a self-consistent packet listing the reader twice.
    #[test]
    fn the_roster_counts_and_lists_everyone_but_the_recipient() {
        let rows = [
            GroupListMember {
                name: "Thrall",
                guid: 0x0000_0000_0032_5F71,
                status: 0x01,
                flags: 0x00,
            },
            GroupListMember {
                name: "Cairne",
                guid: 0x0000_0000_0032_5F72,
                status: 0x00, // offline
                flags: 0x81,  // subgroup 1, assistant
            },
        ];
        let (opcode, body) = group_list(
            0,
            0,
            &rows,
            0x0000_0000_0032_5F70,
            Some(GroupLootRules {
                method: 2,
                master_looter: 0,
                threshold: 2,
            }),
        );

        assert_eq!(u16::from(opcode), 0x007D);
        let mut want = vec![0, 0];
        want.extend_from_slice(&2_u32.to_le_bytes());
        want.extend_from_slice(b"Thrall\0");
        want.extend_from_slice(&0x0000_0000_0032_5F71_u64.to_le_bytes());
        want.push(0x01);
        want.push(0x00);
        want.extend_from_slice(b"Cairne\0");
        want.extend_from_slice(&0x0000_0000_0032_5F72_u64.to_le_bytes());
        want.push(0x00);
        want.push(0x81);
        want.extend_from_slice(&0x0000_0000_0032_5F70_u64.to_le_bytes());
        want.push(2); // loot method
        want.extend_from_slice(&0_u64.to_le_bytes()); // master looter, empty unless master loot
        want.push(2); // threshold
        want.push(0); // heroic mod group, unused in vanilla
        assert_eq!(body, want);
    }

    /// A one-member group sends a count of zero and NO loot block — `if (GetMembersCount() - 1)`.
    ///
    /// upstream: classic/src/game/Groups/Group.cpp `Group::SendUpdateTo` (:700).
    #[test]
    fn a_lone_member_gets_no_loot_block() {
        let (_, body) = group_list(0, 0, &[], 0x0000_0000_0032_5F70, None);
        let mut want = vec![0, 0];
        want.extend_from_slice(&0_u32.to_le_bytes());
        want.extend_from_slice(&0x0000_0000_0032_5F70_u64.to_le_bytes());
        assert_eq!(body, want);
        assert_eq!(body.len(), 1 + 1 + 4 + 8, "no loot block, no rows");
    }

    /// The cleared list is twenty-four ZERO bytes — not an empty body, and not the 14 the client
    /// actually reads.
    ///
    /// This is the only packet a leaving member or disband survivor receives, so its length is the
    /// whole contract. upstream: `Group::RemoveMember` (:456-458), `Group::Disband` (:546-548).
    #[test]
    fn the_cleared_list_is_three_zero_words() {
        let (opcode, body) = group_list_cleared();
        assert_eq!(u16::from(opcode), 0x007D);
        assert_eq!(body, vec![0_u8; 24]);
        assert_eq!(body.len(), 8 * 3, "uint64 x3, as the reference writes it");
    }

    /// The invite popup is one cstring and nothing else. Bytes written out by hand from the
    /// reference's `data << initiator->GetName();`.
    #[test]
    fn the_invite_popup_is_the_inviters_name_as_one_cstring() {
        // Arrange / Act
        let (opcode, body) = group_invite("Thrall");

        // Assert
        assert_eq!(opcode, SMSG_GROUP_INVITE);
        assert_eq!(body, vec![b'T', b'h', b'r', b'a', b'l', b'l', 0]);
    }

    /// The decline notice has the same one-cstring shape, under a different opcode.
    #[test]
    fn the_decline_notice_is_the_decliners_name_as_one_cstring() {
        // Arrange / Act
        let (opcode, body) = group_decline("Sylvanas");

        // Assert
        assert_eq!(opcode, SMSG_GROUP_DECLINE);
        assert_eq!(
            body,
            vec![b'S', b'y', b'l', b'v', b'a', b'n', b'a', b's', 0]
        );
    }

    /// "You have been removed from the group" carries no body at all, and it is `0x077` — two
    /// above the inbound `CMSG_GROUP_UNINVITE` this port's opcode table warns about.
    #[test]
    fn the_kick_notice_is_empty_and_is_the_smsg_number() {
        // Arrange / Act
        let (opcode, body) = group_uninvite();

        // Assert
        assert_eq!(opcode, 0x0077, "Opcodes.h:157 — not CMSG's 0x075");
        assert!(body.is_empty());
    }

    /// The new leader travels as a NAME, not a guid — an 8-byte body here would be the natural
    /// wrong guess and it fails on length alone.
    #[test]
    fn the_leader_change_is_a_name_not_a_guid() {
        // Arrange / Act
        let (opcode, body) = group_set_leader("Jaina");

        // Assert
        assert_eq!(opcode, SMSG_GROUP_SET_LEADER);
        assert_eq!(body, vec![b'J', b'a', b'i', b'n', b'a', 0]);
        assert_eq!(body.len(), 6, "5 name bytes + the terminator");
    }

    /// `u32` operation, cstring, `u32` result — in that order, with the string in the MIDDLE.
    /// Transcribed from `data << uint32(operation); data << member; data << uint32(res);`.
    #[test]
    fn a_party_command_result_wraps_its_string_between_two_words() {
        // Arrange / Act: PARTY_OP_INVITE (0), ERR_ALREADY_IN_GROUP_S (4).
        let (opcode, body) = party_command_result(0, "Arthas", 4);

        // Assert
        assert_eq!(opcode, SMSG_PARTY_COMMAND_RESULT);
        assert_eq!(
            body,
            vec![
                0x00, 0x00, 0x00, 0x00, // operation = PARTY_OP_INVITE
                b'A', b'r', b't', b'h', b'a', b's', 0x00, // member
                0x04, 0x00, 0x00, 0x00, // result = ERR_ALREADY_IN_GROUP_S
            ]
        );
    }

    /// An empty member string is a single NUL, which is what the reference writes for the
    /// `SendPartyResult(PARTY_OP_LEAVE, "", ERR_NOT_LEADER)` calls — and `PARTY_OP_LEAVE` is `2`,
    /// not `1`. Both constants read off `WorldSession.h:102-120`.
    #[test]
    fn an_empty_member_name_is_one_nul_and_leave_is_two() {
        // Arrange / Act: ERR_NOT_LEADER is 6.
        let (_, body) = party_command_result(2, "", 6);

        // Assert
        assert_eq!(
            body,
            vec![0x02, 0x00, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00]
        );
        assert_eq!(body.len(), 9, "4 + 1 + 4");
    }

    /// Guid first, then the two floats — the reserve hint `(8 + 4 + 4)` and the write order agree
    /// for once, and the body really is 16 bytes.
    #[test]
    fn a_relayed_minimap_ping_is_guid_then_x_then_y() {
        // Arrange / Act
        let (opcode, body) = minimap_ping(0xF130_0000_0001_2345, -8949.95, -132.49);

        // Assert
        assert_eq!(opcode, MSG_MINIMAP_PING);
        assert_eq!(body.len(), 16);
        assert_eq!(
            body.get(0..8),
            Some(&0xF130_0000_0001_2345_u64.to_le_bytes()[..])
        );
        assert_eq!(body.get(8..12), Some(&(-8949.95_f32).to_le_bytes()[..]));
        assert_eq!(body.get(12..16), Some(&(-132.49_f32).to_le_bytes()[..]));
    }

    /// The roll line puts the roller's guid LAST, after three words. Getting that wrong shifts
    /// every field, so the whole 20-byte body is pinned.
    #[test]
    fn a_roll_result_is_three_words_then_the_rollers_guid() {
        // Arrange / Act
        let (opcode, body) = random_roll(1, 100, 73, 0x0000_0000_0000_002A);

        // Assert
        assert_eq!(opcode, MSG_RANDOM_ROLL);
        assert_eq!(
            body,
            vec![
                0x01, 0x00, 0x00, 0x00, // minimum
                0x64, 0x00, 0x00, 0x00, // maximum
                0x49, 0x00, 0x00, 0x00, // roll
                0x2A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // roller
            ]
        );
    }

    /// The ready-check prompt is empty and the answer is nine bytes. The emptiness IS the
    /// discriminant, so a builder that always wrote a guid would turn every prompt into somebody
    /// answering.
    #[test]
    fn a_ready_check_prompt_is_empty_and_an_answer_is_guid_then_state() {
        // Arrange / Act
        let (prompt_opcode, prompt) = ready_check_prompt();
        let (answer_opcode, answer) = ready_check_answer(0xF130_0000_0001_2345, 1);

        // Assert
        assert_eq!(prompt_opcode, MSG_RAID_READY_CHECK);
        assert!(prompt.is_empty());
        assert_eq!(answer_opcode, MSG_RAID_READY_CHECK);
        assert_eq!(answer.len(), 9, "the reference reserves exactly 9");
        assert_eq!(
            answer.get(0..8),
            Some(&0xF130_0000_0001_2345_u64.to_le_bytes()[..])
        );
        assert_eq!(answer.get(8), Some(&1));
    }

    /// A single marker: the `0` "set targets" tag, the slot, the guid.
    #[test]
    fn a_marker_broadcast_is_zero_then_slot_then_guid() {
        // Arrange / Act: skull is slot 7.
        let (opcode, body) = raid_target_set(7, 0xF130_0000_0000_0BAD);

        // Assert
        assert_eq!(opcode, MSG_RAID_TARGET_UPDATE);
        assert_eq!(body.len(), 10, "1 + 1 + 8, as the reference reserves");
        assert_eq!(body.first(), Some(&0));
        assert_eq!(body.get(1), Some(&7));
        assert_eq!(
            body.get(2..10),
            Some(&0xF130_0000_0000_0BAD_u64.to_le_bytes()[..])
        );
    }

    /// Clearing a slot is the same shape with a null guid — the reference has no separate "clear"
    /// packet, it re-sends the slot with `ObjectGuid()`.
    #[test]
    fn clearing_a_marker_is_the_same_shape_with_a_null_guid() {
        // Arrange / Act
        let (_, body) = raid_target_set(3, 0);

        // Assert
        assert_eq!(body, vec![0, 3, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    /// **Two rows, deliberately.** A one-row list passes under both the reference's
    /// skip-the-empty-slots layout and the typed crate's fixed eight-row array, because the first
    /// row sits at the same offset either way. Two non-adjacent rows do not: here slots 0 and 5
    /// are set and the reference's reply is 19 bytes with slot `5` at offset 10, where the fixed
    /// array would put 73 bytes on the wire with slot `5` at offset 46.
    #[test]
    fn a_marker_list_writes_only_the_set_slots_back_to_back() {
        // Arrange: two units marked, the other six slots empty.
        let mut markers = [0_u64; TARGET_ICON_COUNT];
        markers[0] = 0xF130_0000_0000_0001;
        markers[5] = 0xF130_0000_0000_0002;

        // Act
        let (opcode, body) = raid_target_list(&markers);

        // Assert: transcribed from `data << uint8(1); for (…) { if (!icon) continue; data <<
        // uint8(i); data << icon; }`.
        assert_eq!(opcode, MSG_RAID_TARGET_UPDATE);
        assert_eq!(body.len(), 1 + 2 * 9, "one tag byte + two 9-byte rows");
        assert_eq!(body.first(), Some(&1));
        assert_eq!(body.get(1), Some(&0));
        assert_eq!(
            body.get(2..10),
            Some(&0xF130_0000_0000_0001_u64.to_le_bytes()[..])
        );
        assert_eq!(
            body.get(10),
            Some(&5),
            "the second row's index, at offset 10"
        );
        assert_eq!(
            body.get(11..19),
            Some(&0xF130_0000_0000_0002_u64.to_le_bytes()[..])
        );
    }

    /// A raid with no marks answers with the bare tag byte. The typed crate could not send this
    /// at all: its `Full` variant is `[RaidTargetUpdate; 8]`, so the shortest reply it could
    /// produce was 73 bytes.
    #[test]
    fn an_empty_marker_list_is_one_byte() {
        // Arrange / Act
        let (_, body) = raid_target_list(&[0; TARGET_ICON_COUNT]);

        // Assert
        assert_eq!(body, vec![1]);
    }

    /// Every slot set is the longest form the reference can write, and it is the length its own
    /// reserve hint names: `1 + TARGET_ICON_COUNT * 9`.
    #[test]
    fn a_full_marker_list_is_the_length_the_reference_reserves() {
        // Arrange
        let markers: [u64; TARGET_ICON_COUNT] =
            std::array::from_fn(|i| 0xF130_0000_0000_0001 + i as u64);

        // Act
        let (_, body) = raid_target_list(&markers);

        // Assert
        assert_eq!(body.len(), 1 + TARGET_ICON_COUNT * 9);
        assert_eq!(body.first(), Some(&1));
        assert_eq!(body.get(1), Some(&0), "first row names slot 0");
        assert_eq!(body.get(64), Some(&7), "last row names slot 7");
    }

    /// The name bodies read the cstring a client writes, cross-checked against benilla's builder
    /// for the same opcode — independently written from the same reference.
    #[test]
    fn a_group_name_body_reads_the_cstring_a_client_writes() {
        // Arrange
        let body = crate::messages::group_invite("Uther");

        // Act / Assert
        assert_eq!(read_group_name(&body).expect("a terminated name"), "Uther");
    }

    /// An unterminated name is an error rather than a silently truncated string: a kick aimed at
    /// a name the server invented is worse than a dropped frame.
    #[test]
    fn an_unterminated_name_is_refused() {
        assert!(read_group_name(b"Uther").is_err());
    }

    /// The bare-guid bodies are one little-endian `u64`.
    #[test]
    fn a_bare_guid_body_is_one_little_endian_u64() {
        // Arrange / Act
        let read = read_group_guid(&[0x45, 0x23, 0x01, 0x00, 0x00, 0x00, 0x30, 0xF1])
            .expect("a full guid body parses");

        // Assert
        assert_eq!(read, 0xF130_0000_0001_2345);
        assert!(read_group_guid(&[0x45, 0x23, 0x01]).is_err());
    }

    /// `u32` method, `u64` master, `u32` threshold — 16 bytes, guid in the middle.
    #[test]
    fn loot_method_reads_word_guid_word() {
        // Arrange: master loot (2), threshold epic (4).
        let mut body = Vec::new();
        body.extend_from_slice(&2_u32.to_le_bytes());
        body.extend_from_slice(&0xF130_0000_0001_2345_u64.to_le_bytes());
        body.extend_from_slice(&4_u32.to_le_bytes());

        // Act
        let read = read_loot_method(&body).expect("16 bytes parse");

        // Assert
        assert_eq!(body.len(), 16);
        assert_eq!(
            read,
            LootMethodChange {
                method: 2,
                master: 0xF130_0000_0001_2345,
                threshold: 4,
            }
        );
    }

    /// The two numeric fields are raw `u32`s. This is the case the typed crate lost: it read each
    /// word, narrowed it to `u8`, and demanded a known `GroupLootSetting` / `ItemQuality`, so a
    /// method or threshold outside those sets failed the WHOLE packet where the reference casts
    /// after the read and lets the setters shrug.
    #[test]
    fn an_unknown_loot_method_or_threshold_still_parses() {
        // Arrange: values no vanilla enum names, including one that survives a `u8` narrowing as
        // a *different* value (0x0100 -> 0).
        let mut body = Vec::new();
        body.extend_from_slice(&0x0000_0100_u32.to_le_bytes());
        body.extend_from_slice(&0_u64.to_le_bytes());
        body.extend_from_slice(&0xFFFF_FFFF_u32.to_le_bytes());

        // Act
        let read = read_loot_method(&body).expect("the reference reads these too");

        // Assert: no clamp, no refusal, no narrowing.
        assert_eq!(read.method, 0x0000_0100);
        assert_eq!(read.threshold, 0xFFFF_FFFF);
    }

    /// A short loot-method body is refused rather than zero-filled.
    #[test]
    fn a_short_loot_method_body_is_refused() {
        assert!(read_loot_method(&[0; 15]).is_err());
    }

    /// The inbound ping is two floats and NO guid — the client does not name itself here.
    #[test]
    fn the_inbound_ping_is_two_floats_with_no_guid() {
        // Arrange
        let body = crate::messages::minimap_ping(1234.5, -99.25);

        // Act / Assert
        assert_eq!(body.len(), 8);
        assert_eq!(read_minimap_ping(&body).expect("8 bytes"), (1234.5, -99.25));
        assert!(read_minimap_ping(body.get(..7).expect("8 bytes were built")).is_err());
    }

    /// `/roll 1 100` is two words in the order the client typed them.
    #[test]
    fn the_inbound_roll_is_minimum_then_maximum() {
        // Arrange
        let mut body = Vec::new();
        body.extend_from_slice(&1_u32.to_le_bytes());
        body.extend_from_slice(&100_u32.to_le_bytes());

        // Act / Assert
        assert_eq!(read_random_roll(&body).expect("8 bytes"), (1, 100));
    }

    /// A range the handler will refuse still PARSES. The `minimum > maximum` and `> 10000` gates
    /// are the reference's handler logic, and putting them in the reader would make a refused
    /// roll indistinguishable from a corrupt frame.
    #[test]
    fn an_out_of_range_roll_parses_and_is_left_to_the_handler() {
        // Arrange: max < min, and a max the reference rejects.
        let mut body = Vec::new();
        body.extend_from_slice(&50_u32.to_le_bytes());
        body.extend_from_slice(&999_999_u32.to_le_bytes());

        // Act / Assert
        assert_eq!(read_random_roll(&body).expect("8 bytes"), (50, 999_999));
    }

    /// Name then subgroup byte, in that order.
    #[test]
    fn a_subgroup_change_is_a_name_then_one_byte() {
        // Arrange
        let body = crate::messages::group_change_sub_group("Uther", 3);

        // Act / Assert
        assert_eq!(body, b"Uther\0\x03".to_vec());
        assert_eq!(
            read_change_sub_group(&body).expect("name + byte"),
            ("Uther".to_owned(), 3)
        );
        assert!(
            read_change_sub_group(b"Uther\0").is_err(),
            "the subgroup byte is not optional"
        );
    }

    /// A subgroup the reference will refuse (`>= MAX_RAID_SUBGROUPS`) still parses — same
    /// separation of reading from deciding as the roll bounds.
    #[test]
    fn an_out_of_range_subgroup_parses() {
        assert_eq!(
            read_change_sub_group(b"Uther\0\xFF").expect("name + byte"),
            ("Uther".to_owned(), 0xFF)
        );
    }

    /// Two cstrings back to back, and the SECOND one starts right after the first terminator.
    #[test]
    fn a_subgroup_swap_is_two_cstrings() {
        // Arrange / Act
        let read = read_swap_sub_group(b"Uther\0Jaina\0").expect("two names");

        // Assert
        assert_eq!(read, ("Uther".to_owned(), "Jaina".to_owned()));
        assert!(
            read_swap_sub_group(b"Uther\0Jaina").is_err(),
            "the second name must be terminated too"
        );
    }

    /// Guid then flag, and the flag is `!= 0` — not a two-value bool. The byte `2` is the exact
    /// input that made the typed crate's `read_bool_u8` panic on the network path.
    #[test]
    fn the_assistant_flag_is_any_nonzero_byte() {
        // Arrange
        let guid = 0xF130_0000_0001_2345_u64;
        let mut set = guid.to_le_bytes().to_vec();
        set.push(2);
        let mut clear = guid.to_le_bytes().to_vec();
        clear.push(0);

        // Act / Assert
        assert_eq!(read_assistant_leader(&set).expect("9 bytes"), (guid, true));
        assert_eq!(
            read_assistant_leader(&clear).expect("9 bytes"),
            (guid, false)
        );
        assert!(read_assistant_leader(&guid.to_le_bytes()).is_err());
    }

    /// The query form is ONE byte and carries no guid. Reading a guid unconditionally would fail
    /// every "show me the markers" request the client makes.
    #[test]
    fn the_marker_query_is_one_byte_with_no_guid() {
        // Arrange
        let body = crate::messages::raid_target_request();

        // Act / Assert
        assert_eq!(body, vec![0xFF]);
        assert_eq!(
            read_raid_target_update(&body).expect("the query is a lone 0xFF"),
            (RAID_TARGET_REQUEST_ICONS, None)
        );
    }

    /// A set carries the guid after the index.
    #[test]
    fn a_marker_set_carries_its_guid() {
        // Arrange
        let body = crate::messages::raid_target_set(7, 0xF130_0000_0000_0BAD);

        // Act / Assert
        assert_eq!(
            read_raid_target_update(&body).expect("index + guid"),
            (7, Some(0xF130_0000_0000_0BAD))
        );
        assert!(read_raid_target_update(body.get(..8).expect("9 bytes were built")).is_err());
        assert!(read_raid_target_update(&[]).is_err());
    }

    /// An index outside the eight real slots is returned as the integer it is, for the handler to
    /// discard. The typed crate modelled `0..=8` + `0xFF` and failed the frame on anything else.
    #[test]
    fn an_out_of_range_marker_index_parses_as_its_integer() {
        // Arrange: 9 is one past the crate's last named variant; 200 is far outside it.
        for index in [9_u8, 200] {
            let mut body = vec![index];
            body.extend_from_slice(&1_u64.to_le_bytes());

            // Act / Assert
            assert_eq!(
                read_raid_target_update(&body).expect("the reference reads these too"),
                (index, Some(1))
            );
        }
    }

    /// Empty means "start a check"; a byte means "here is my answer". The state byte is relayed
    /// unvalidated, so any value round-trips.
    #[test]
    fn an_empty_ready_check_starts_one_and_a_byte_answers_it() {
        // Act / Assert
        assert_eq!(read_ready_check(&[]).expect("empty is the start"), None);
        assert_eq!(read_ready_check(&[0]).expect("a byte answers"), Some(0));
        assert_eq!(read_ready_check(&[1]).expect("a byte answers"), Some(1));
        assert_eq!(read_ready_check(&[9]).expect("relayed as-is"), Some(9));
    }
}
