//! The guild family: roster, query, invite/accept/decline, info, membership admin, and rank
//! administration.
//!
//! | opcode | body |
//! |---|---|
//! | `CMSG_GUILD_QUERY` `0x54` | `u32` guild id |
//! | `SMSG_GUILD_QUERY_RESPONSE` `0x55` | see [`query_response`] |
//! | `CMSG_GUILD_CREATE` `0x81` | cstring guild name |
//! | `CMSG_GUILD_INVITE` `0x82` | cstring target name |
//! | `SMSG_GUILD_INVITE` `0x83` | cstring inviter name + cstring guild name |
//! | `CMSG_GUILD_ACCEPT` `0x84` | empty |
//! | `CMSG_GUILD_DECLINE` `0x85` | empty |
//! | `SMSG_GUILD_DECLINE` `0x86` | cstring decliner name |
//! | `CMSG_GUILD_INFO` `0x87` | empty |
//! | `SMSG_GUILD_INFO` `0x88` | cstring name + `u32` day + `u32` month + `u32` year + `u32` member count + `u32` account count |
//! | `CMSG_GUILD_ROSTER` `0x89` | empty |
//! | `SMSG_GUILD_ROSTER` `0x8A` | see [`roster`] |
//! | `CMSG_GUILD_PROMOTE` `0x8B` | cstring target name |
//! | `CMSG_GUILD_DEMOTE` `0x8C` | cstring target name |
//! | `CMSG_GUILD_LEAVE` `0x8D` | empty |
//! | `CMSG_GUILD_REMOVE` `0x8E` | cstring target name |
//! | `CMSG_GUILD_DISBAND` `0x8F` | empty |
//! | `CMSG_GUILD_LEADER` `0x90` | cstring new leader name |
//! | `CMSG_GUILD_MOTD` `0x91` | cstring MOTD, **or an empty body** — see below |
//! | `SMSG_GUILD_EVENT` `0x92` | `u8` event + `u8` string count + that many cstrings + an OPTIONAL `u64` guid |
//! | `SMSG_GUILD_COMMAND_RESULT` `0x93` | `u32` command + cstring + `u32` result |
//! | `CMSG_GUILD_RANK` `0x231` | `u32` rank id + `u32` rights + cstring rank name |
//! | `CMSG_GUILD_ADD_RANK` `0x232` | cstring rank name |
//! | `CMSG_GUILD_DEL_RANK` `0x233` | empty |
//! | `CMSG_GUILD_SET_PUBLIC_NOTE` `0x234` | cstring target name + cstring note |
//! | `CMSG_GUILD_SET_OFFICER_NOTE` `0x235` | cstring target name + cstring note |
//! | `CMSG_GUILD_INFO_TEXT` `0x2FC` | cstring guild info text |
//!
//! ## `SMSG_GUILD_ROSTER` layout
//!
//! `u32 member_count` + cstring `motd` + cstring `guild_info` + `u32 rank_count` + `rank_count` ×
//! `u32` (rank rights), then `member_count` member entries:
//!
//! `u64 guid` (a **plain, unpacked** guid — `data << pl->GetObjectGuid()`, not `GetPackGUID()`) +
//! `u8 online` (`1` if a live session was found, else `0`) + cstring `name` + `u32 rank` + `u8
//! level` + `u8 class` + `u32 zone` + **`f32 logout_days`, present only when `online == 0`** +
//! cstring `public_note` + cstring `officer_note`.
//!
//! `member_count` is the real member count, not count-minus-one.
//!
//! An offline member is 4 bytes longer than an online one, so getting that one conditional wrong
//! does not corrupt a single field — it desyncs every member packed after it. Pinned below with a
//! two-member (one online, one offline) golden test: a single-member case would pass whether or
//! not the conditional field is even implemented.
//!
//! ## `CMSG_GUILD_MOTD` accepts an empty body
//!
//! `WorldSession::HandleGuildMOTDOpcode` reads `if (!recvPacket.empty()) recvPacket >> MOTD; else
//! MOTD.clear();` — a client clearing the guild's message of the day sends a genuinely empty
//! packet, not a lone null terminator. [`read_guild_motd`] returns an empty string for an empty
//! body instead of erroring, matching that.
//!
//! upstream: classic/src/game/Guilds/Guild.cpp `Guild::Roster` (:713-753), `Guild::Query`
//! (:757-773); classic/src/game/Guilds/GuildHandler.cpp (all handlers).

use std::io;

use crate::ServerOpcode;
use crate::opcodes::{
    SMSG_GUILD_COMMAND_RESULT, SMSG_GUILD_DECLINE, SMSG_GUILD_EVENT, SMSG_GUILD_INFO,
    SMSG_GUILD_INVITE, SMSG_GUILD_QUERY_RESPONSE, SMSG_GUILD_ROSTER,
};
use crate::primitives::{read_cstring, read_u32_le};

/// How many rank-name slots [`query_response`] always shows, padding with empty strings.
/// upstream: `Guild::Query` — `GUILD_RANKS_MAX_COUNT`.
pub const GUILD_RANKS_MAX_COUNT: usize = 10;

/// Parses `CMSG_GUILD_QUERY`: a bare `u32` guild id.
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the id it must carry.
pub fn read_guild_query(body: &[u8]) -> io::Result<u32> {
    read_u32_le(&mut &body[..])
}

/// Parses the single-cstring-name bodies shared by `CMSG_GUILD_CREATE`, `CMSG_GUILD_INVITE`,
/// `CMSG_GUILD_PROMOTE`, `CMSG_GUILD_DEMOTE`, `CMSG_GUILD_REMOVE`, `CMSG_GUILD_LEADER`, and
/// `CMSG_GUILD_ADD_RANK`.
///
/// # Errors
/// Returns the underlying I/O error if the cstring is not terminated within the body.
pub fn read_guild_name(body: &[u8]) -> io::Result<String> {
    read_cstring(&mut &body[..])
}

/// Parses `CMSG_GUILD_MOTD`: a cstring, **or an empty body**, which means "clear the MOTD" rather
/// than a parse error. See the module doc.
///
/// # Errors
/// Returns the underlying I/O error if the body is non-empty and its cstring is not terminated.
pub fn read_guild_motd(body: &[u8]) -> io::Result<String> {
    if body.is_empty() {
        return Ok(String::new());
    }
    read_cstring(&mut &body[..])
}

/// Parses `CMSG_GUILD_SET_PUBLIC_NOTE` / `CMSG_GUILD_SET_OFFICER_NOTE`: target name, then the new
/// note (either may legitimately be empty — clearing a note is ordinary use).
///
/// # Errors
/// Returns the underlying I/O error if either cstring is not terminated within the body.
pub fn read_guild_note(body: &[u8]) -> io::Result<(String, String)> {
    let mut r = body;
    let name = read_cstring(&mut r)?;
    let note = read_cstring(&mut r)?;
    Ok((name, note))
}

/// Parses `CMSG_GUILD_RANK`: rank id, rights mask, then the new rank name.
///
/// # Errors
/// Returns the underlying I/O error if the body is too short or the name is not terminated.
pub fn read_guild_rank(body: &[u8]) -> io::Result<(u32, u32, String)> {
    let mut r = body;
    let rank_id = read_u32_le(&mut r)?;
    let rights = read_u32_le(&mut r)?;
    let name = read_cstring(&mut r)?;
    Ok((rank_id, rights, name))
}

/// Parses `CMSG_GUILD_INFO_TEXT`: a bare cstring.
///
/// # Errors
/// Returns the underlying I/O error if the cstring is not terminated within the body.
pub fn read_guild_info_text(body: &[u8]) -> io::Result<String> {
    read_cstring(&mut &body[..])
}

/// Builds `SMSG_GUILD_QUERY_RESPONSE`: guild id, name, always [`GUILD_RANKS_MAX_COUNT`] rank
/// names (padded with empty strings past the guild's real rank count), then the five emblem
/// fields. upstream: `Guild::Query` (Guild.cpp:757-773).
#[must_use]
pub fn query_response(
    id: u32,
    name: &str,
    rank_names: &[String],
    // `[style, color, border_style, border_color, background_color]` — the same shape
    // `MapState::save_guild_emblem` already takes.
    emblem: [u32; 5],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::new();
    body.extend_from_slice(&id.to_le_bytes());
    push_cstring(&mut body, name);
    for i in 0..GUILD_RANKS_MAX_COUNT {
        push_cstring(&mut body, rank_names.get(i).map_or("", String::as_str));
    }
    for field in emblem {
        body.extend_from_slice(&field.to_le_bytes());
    }
    (SMSG_GUILD_QUERY_RESPONSE, body)
}

/// Builds `SMSG_GUILD_INFO`: name, then created day/month/year, member count, account count.
/// upstream: `WorldSession::HandleGuildInfoOpcode` (GuildHandler.cpp).
#[must_use]
pub fn guild_info(
    name: &str,
    created_day: u32,
    created_month: u32,
    created_year: u32,
    member_count: u32,
    account_count: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::new();
    push_cstring(&mut body, name);
    body.extend_from_slice(&created_day.to_le_bytes());
    body.extend_from_slice(&created_month.to_le_bytes());
    body.extend_from_slice(&created_year.to_le_bytes());
    body.extend_from_slice(&member_count.to_le_bytes());
    body.extend_from_slice(&account_count.to_le_bytes());
    (SMSG_GUILD_INFO, body)
}

/// Builds `SMSG_GUILD_INVITE`: the inviter's name, then the guild's name. upstream:
/// `WorldSession::HandleGuildInviteOpcode` (GuildHandler.cpp:128-130).
#[must_use]
pub fn guild_invite(inviter_name: &str, guild_name: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::new();
    push_cstring(&mut body, inviter_name);
    push_cstring(&mut body, guild_name);
    (SMSG_GUILD_INVITE, body)
}

/// Builds `SMSG_GUILD_DECLINE`: the decliner's name. upstream:
/// `WorldSession::HandleGuildDeclineOpcode` (GuildHandler.cpp:206-217).
#[must_use]
pub fn guild_decline(decliner_name: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::new();
    push_cstring(&mut body, decliner_name);
    (SMSG_GUILD_DECLINE, body)
}

/// Builds `SMSG_GUILD_EVENT`: the event byte, a count of description strings, those strings, and
/// — only when `actor` is non-zero — the acting player's full guid.
///
/// **The trailing guid is present or absent, not zero.** The reference writes it under
/// `if (!guid.IsEmpty())`, and `ObjectGuid::IsEmpty()` is the raw value being `0` — so a caller
/// with nobody to name must pass `0` and get a body eight bytes shorter, never eight zero bytes.
/// That is why this takes a plain `u64` rather than an `Option`: the reference's own test is on
/// the value, and modelling it as an option invites `Some(0)`, which would put a guid on the wire
/// that upstream never writes.
///
/// The string count is a `uint8` and the reference derives it by counting its non-null `char*`
/// arguments (`uint8 strCount = !str1 ? 0 : (!str2 ? 1 : (!str3 ? 2 : 3));`), so it is a count of
/// strings actually written and never a capacity. Its reserve hint is wrong in the usual way —
/// `1 + 1 + 1 * strCount` allows one byte per whole string, where each is a full cstring.
///
/// upstream: classic/src/game/Guilds/Guild.cpp `Guild::BroadcastEvent` (:885-914).
#[must_use]
pub fn event(event: u8, descriptions: &[&str], actor: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::new();
    body.push(event);
    body.push(u8::try_from(descriptions.len()).unwrap_or(u8::MAX));
    for description in descriptions {
        push_cstring(&mut body, description);
    }
    if actor != 0 {
        body.extend_from_slice(&actor.to_le_bytes());
    }
    (SMSG_GUILD_EVENT, body)
}

/// Builds `SMSG_GUILD_COMMAND_RESULT`: the command id, an associated string (often empty), and
/// the result code — all plain wire integers, not the closed `GuildCommand`/`GuildCommandResult`
/// enums a caller may use for its own readability. upstream:
/// `WorldSession::SendGuildCommandResult` (GuildHandler.cpp:684-692).
#[must_use]
pub fn command_result(command: u32, string: &str, result: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::new();
    body.extend_from_slice(&command.to_le_bytes());
    push_cstring(&mut body, string);
    body.extend_from_slice(&result.to_le_bytes());
    (SMSG_GUILD_COMMAND_RESULT, body)
}

/// One row of [`roster`]'s member list.
#[derive(Debug, Clone, PartialEq)]
pub struct RosterMember {
    /// The member's player guid.
    pub guid: u64,
    /// Whether a live session was found for this member (`FindPlayer` succeeded). Gates whether
    /// [`Self::logout_days`] rides the wire.
    pub online: bool,
    /// Character name.
    pub name: String,
    /// Rank id, 0-based (0 = guild master).
    pub rank: u32,
    /// Character level.
    pub level: u8,
    /// Class id.
    pub class: u8,
    /// Zone id — the member's current zone if online, else their last known zone.
    pub zone: u32,
    /// Days since this member last logged out, as a fraction (`(now - logout_time) / 86400`).
    /// Meaningless — and not written — when [`Self::online`].
    pub logout_days: f32,
    /// The member's public note.
    pub public_note: String,
    /// The member's officer note. The caller is responsible for blanking this per-viewer when the
    /// viewer lacks `GR_RIGHT_VIEWOFFNOTE` — the wire does not distinguish "no note" from "not
    /// allowed to see it".
    pub officer_note: String,
}

/// Builds `SMSG_GUILD_ROSTER`: member count, MOTD, guild info text, the rank-rights table, then
/// one entry per member. upstream: `Guild::Roster` (Guild.cpp:713-753).
#[must_use]
pub fn roster(
    motd: &str,
    guild_info: &str,
    rank_rights: &[u32],
    members: &[RosterMember],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::new();
    let member_count = u32::try_from(members.len()).unwrap_or(u32::MAX);
    body.extend_from_slice(&member_count.to_le_bytes());
    push_cstring(&mut body, motd);
    push_cstring(&mut body, guild_info);
    let rank_count = u32::try_from(rank_rights.len()).unwrap_or(u32::MAX);
    body.extend_from_slice(&rank_count.to_le_bytes());
    for rights in rank_rights {
        body.extend_from_slice(&rights.to_le_bytes());
    }
    for member in members {
        body.extend_from_slice(&member.guid.to_le_bytes());
        body.push(u8::from(member.online));
        push_cstring(&mut body, &member.name);
        body.extend_from_slice(&member.rank.to_le_bytes());
        body.push(member.level);
        body.push(member.class);
        body.extend_from_slice(&member.zone.to_le_bytes());
        if !member.online {
            body.extend_from_slice(&member.logout_days.to_le_bytes());
        }
        push_cstring(&mut body, &member.public_note);
        push_cstring(&mut body, &member.officer_note);
    }
    (SMSG_GUILD_ROSTER, body)
}

fn push_cstring(body: &mut Vec<u8>, s: &str) {
    body.extend_from_slice(s.as_bytes());
    body.push(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A guild event whose actor is empty: the event byte, the string count, the strings, and
    /// nothing else. The reference's `if (!guid.IsEmpty())` means the guid is absent, not zeroed.
    #[test]
    fn an_event_with_no_actor_ends_after_its_strings() {
        // Arrange: GE_MOTD is 2 (`Guild.h`'s `GuildEvents`), one description string.
        let expected: [u8; 10] = [
            0x02, // uint8 event
            0x01, // uint8 strCount
            b'W', b'e', b'l', b'c', b'o', b'm', b'e', 0x00, // str1
        ];

        // Act
        let (opcode, body) = event(2, &["Welcome"], 0);

        // Assert
        assert_eq!(opcode, SMSG_GUILD_EVENT);
        assert_eq!(body.len(), 10, "no trailing guid");
        assert_eq!(body, expected);
    }

    /// An event with an actor appends the FULL eight-byte guid after the last string.
    #[test]
    fn an_event_with_an_actor_appends_eight_more_bytes() {
        // Arrange: GE_JOINED is 3.
        let expected: [u8; 14] = [
            0x03, // uint8 event
            0x01, // uint8 strCount
            b'B', b'o', b'b', 0x00, // str1
            0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11, // ObjectGuid, all eight bytes
        ];

        // Act
        let (_, body) = event(3, &["Bob"], 0x1122_3344_5566_7788);

        // Assert
        assert_eq!(body, expected);
    }

    /// Every description string is a full cstring, so the count byte and the terminators are
    /// independent: three strings is three terminators, not one.
    #[test]
    fn every_description_string_carries_its_own_terminator() {
        // Arrange / Act
        let (_, body) = event(4, &["A", "BB", "CCC"], 0);

        // Assert
        assert_eq!(body.first(), Some(&4));
        assert_eq!(body.get(1), Some(&3), "strCount");
        assert_eq!(body.get(2..), Some(&b"A\0BB\0CCC\0"[..]));
        assert_eq!(body.len(), 2 + 2 + 3 + 4);
    }

    /// A zero actor is the reference's `IsEmpty()` case and must shorten the body, not fill it
    /// with zeroes — the difference between a guild join naming nobody and one naming guid 0.
    #[test]
    fn a_zero_actor_shortens_the_body_rather_than_zero_filling_it() {
        // Arrange / Act
        let (_, absent) = event(3, &["Bob"], 0);
        let (_, present) = event(3, &["Bob"], 1);

        // Assert
        assert_eq!(absent.len() + 8, present.len());
        assert_eq!(absent.len(), 6);
    }

    #[test]
    fn read_guild_query_reads_a_bare_u32() {
        assert_eq!(read_guild_query(&7_u32.to_le_bytes()).expect("valid"), 7);
    }

    #[test]
    fn read_guild_name_reads_a_bare_cstring() {
        assert_eq!(read_guild_name(b"Alice\0").expect("valid"), "Alice");
    }

    #[test]
    fn read_guild_motd_treats_an_empty_body_as_clearing_the_motd() {
        // upstream: `if (!recvPacket.empty()) recvPacket >> MOTD; else MOTD.clear();` — a client
        // clearing the MOTD sends zero bytes, not a lone null terminator. The typed crate this
        // port used to route through requires `body_size` in `1..=256` and would reject this.
        assert_eq!(read_guild_motd(&[]).expect("valid"), "");
        assert_eq!(read_guild_motd(b"Hi\0").expect("valid"), "Hi");
    }

    #[test]
    fn read_guild_note_reads_name_then_note_and_allows_an_empty_note() {
        assert_eq!(
            read_guild_note(b"Alice\0Great raider\0").expect("valid"),
            ("Alice".to_owned(), "Great raider".to_owned())
        );
        assert_eq!(
            read_guild_note(b"Alice\0\0").expect("valid"),
            ("Alice".to_owned(), String::new()),
            "clearing a note sends an empty second cstring, not an absent one"
        );
    }

    #[test]
    fn read_guild_rank_reads_id_rights_then_name() {
        let mut body = Vec::new();
        body.extend_from_slice(&2_u32.to_le_bytes());
        body.extend_from_slice(&0x0000_0040_u32.to_le_bytes());
        body.extend_from_slice(b"Officer\0");
        assert_eq!(
            read_guild_rank(&body).expect("valid"),
            (2, 0x0000_0040, "Officer".to_owned())
        );
    }

    #[test]
    fn query_response_pads_to_ten_rank_names_and_carries_the_emblem() {
        let ranks = vec!["Master".to_owned(), "Member".to_owned()];
        let (opcode, body) = query_response(7, "Knights", &ranks, [1, 2, 3, 4, 5]);
        assert_eq!(opcode, SMSG_GUILD_QUERY_RESPONSE);

        let mut want: Vec<u8> = Vec::new();
        want.extend_from_slice(&7_u32.to_le_bytes());
        want.extend_from_slice(b"Knights\0");
        want.extend_from_slice(b"Master\0");
        want.extend_from_slice(b"Member\0");
        // The eight unused rank slots are empty (null) strings.
        want.extend(std::iter::repeat_n(0_u8, 8));
        want.extend_from_slice(&1_u32.to_le_bytes());
        want.extend_from_slice(&2_u32.to_le_bytes());
        want.extend_from_slice(&3_u32.to_le_bytes());
        want.extend_from_slice(&4_u32.to_le_bytes());
        want.extend_from_slice(&5_u32.to_le_bytes());
        assert_eq!(body, want);
    }

    #[test]
    fn guild_info_carries_the_name_dates_and_counts() {
        let (opcode, body) = guild_info("Knights", 1, 2, 2004, 10, 3);
        assert_eq!(opcode, SMSG_GUILD_INFO);
        let mut want: Vec<u8> = Vec::new();
        want.extend_from_slice(b"Knights\0");
        want.extend_from_slice(&1_u32.to_le_bytes());
        want.extend_from_slice(&2_u32.to_le_bytes());
        want.extend_from_slice(&2004_u32.to_le_bytes());
        want.extend_from_slice(&10_u32.to_le_bytes());
        want.extend_from_slice(&3_u32.to_le_bytes());
        assert_eq!(body, want);
    }

    #[test]
    fn guild_invite_carries_the_inviter_then_the_guild_name() {
        let (opcode, body) = guild_invite("Alice", "Knights");
        assert_eq!(opcode, SMSG_GUILD_INVITE);
        assert_eq!(body, b"Alice\0Knights\0");
    }

    #[test]
    fn guild_decline_carries_the_decliners_name() {
        let (opcode, body) = guild_decline("Bob");
        assert_eq!(opcode, SMSG_GUILD_DECLINE);
        assert_eq!(body, b"Bob\0");
    }

    #[test]
    fn command_result_packs_command_string_then_result_as_plain_integers() {
        let (opcode, body) = command_result(1, "Bob", 0xb);
        assert_eq!(opcode, SMSG_GUILD_COMMAND_RESULT);
        let mut want: Vec<u8> = Vec::new();
        want.extend_from_slice(&1_u32.to_le_bytes());
        want.extend_from_slice(b"Bob\0");
        want.extend_from_slice(&0xb_u32.to_le_bytes());
        assert_eq!(body, want);
    }

    /// Two members — one online, one offline — in the same packet. A single-member test would
    /// pass whether or not the offline-only `logout_days` field is implemented at all; this one
    /// pins that the offline entry's extra four bytes do not shift the packet's own trailing
    /// fields (there are none after the last member here, but this is the shape every later
    /// member in a bigger roster depends on getting right too).
    ///
    /// upstream: classic/src/game/Guilds/Guild.cpp `Guild::Roster` (:713-753) — the `FindPlayer`
    /// / else branches.
    #[test]
    fn roster_pins_the_online_and_offline_member_split() {
        let members = vec![
            RosterMember {
                guid: 1,
                online: true,
                name: "On".to_owned(),
                rank: 0,
                level: 10,
                class: 1, // Warrior
                zone: 0,  // Area::None
                logout_days: 0.0,
                public_note: "p".to_owned(),
                officer_note: "o".to_owned(),
            },
            RosterMember {
                guid: 2,
                online: false,
                name: "Off".to_owned(),
                rank: 1,
                level: 5,
                class: 8, // Mage
                zone: 12, // Elwynn Forest
                logout_days: 1.5,
                public_note: String::new(),
                officer_note: String::new(),
            },
        ];

        let (opcode, body) = roster("Hi", "Info", &[0x0000_0040], &members);
        assert_eq!(opcode, SMSG_GUILD_ROSTER);

        let mut want: Vec<u8> = Vec::new();
        want.extend_from_slice(&2_u32.to_le_bytes()); // member count
        want.extend_from_slice(b"Hi\0");
        want.extend_from_slice(b"Info\0");
        want.extend_from_slice(&1_u32.to_le_bytes()); // rank count
        want.extend_from_slice(&0x0000_0040_u32.to_le_bytes());
        // Online member: guid | 1 | name | rank | level | class | zone | pnote | offnote.
        want.extend_from_slice(&1_u64.to_le_bytes());
        want.push(1);
        want.extend_from_slice(b"On\0");
        want.extend_from_slice(&0_u32.to_le_bytes());
        want.push(10);
        want.push(1);
        want.extend_from_slice(&0_u32.to_le_bytes());
        want.extend_from_slice(b"p\0");
        want.extend_from_slice(b"o\0");
        // Offline member: the same, plus the f32 logout age after `zone`.
        want.extend_from_slice(&2_u64.to_le_bytes());
        want.push(0);
        want.extend_from_slice(b"Off\0");
        want.extend_from_slice(&1_u32.to_le_bytes());
        want.push(5);
        want.push(8);
        want.extend_from_slice(&12_u32.to_le_bytes());
        want.extend_from_slice(&1.5_f32.to_le_bytes());
        want.extend_from_slice(b"\0");
        want.extend_from_slice(b"\0");

        assert_eq!(body, want);
    }

    #[test]
    fn roster_with_no_members_is_just_the_header() {
        let (_, body) = roster("", "", &[], &[]);
        let mut want: Vec<u8> = Vec::new();
        want.extend_from_slice(&0_u32.to_le_bytes());
        want.push(0); // motd: empty cstring
        want.push(0); // guild_info: empty cstring
        want.extend_from_slice(&0_u32.to_le_bytes());
        assert_eq!(body, want);
    }
}
