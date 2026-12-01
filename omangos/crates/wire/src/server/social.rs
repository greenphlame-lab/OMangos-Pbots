//! Friends, ignores, and the bare name lookup.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_NAME_QUERY` `0x050` | in | `u64` guid |
//! | `CMSG_FRIEND_LIST` `0x066` | in | empty |
//! | `SMSG_FRIEND_LIST` `0x067` | out | `u8` count + `count` × (`u64` guid + `u8` status + `u32`×3 area/level/class **iff status != OFFLINE**) |
//! | `SMSG_FRIEND_STATUS` `0x068` | out | `u8` result + `u64` guid + `u8` status + `u32`×3 area/level/class **iff result is `ONLINE` or `ADDED_ONLINE`** |
//! | `CMSG_ADD_FRIEND` `0x069` | in | cstring name |
//! | `CMSG_DEL_FRIEND` `0x06A` | in | `u64` guid |
//! | `SMSG_IGNORE_LIST` `0x06B` | out | `u8` count + `count` × `u64` guid |
//! | `CMSG_ADD_IGNORE` `0x06C` | in | cstring name |
//! | `CMSG_DEL_IGNORE` `0x06D` | in | `u64` guid |
//! | `CMSG_WHO` `0x062` | in | `u32`×2 level range + 2 cstrings + `u32`×2 race/class mask + a zone-id list + a search-string list |
//! | `SMSG_WHO` `0x063` | out | `u32` displayed + `u32` matched + that many rows of (name, guild cstrings + `u32`×4 level/class/race/zone) |
//!
//! ## `CMSG_WHO`'s two count-prefixed lists cap the whole query, not just themselves
//!
//! `zones_count` over 10 or `str_count` over 4 makes the reference return **immediately**,
//! answering nothing — `"can't be received from real client or broken packet"` is the reference's
//! own comment on both. [`read_who`] mirrors that with `Ok(None)`, not a parse error: the frame is
//! still well-formed (the transport already knows its length from the header), so treating an
//! over-limit count as unparsable would risk a disconnect (`kick_on_bad_packet`) the reference
//! itself never inflicts.
//!
//! ## The level range is a plain `u32`, not the narrower type the typed crate read it as
//!
//! The reference reads `level_min`/`level_max` as bare `uint32`s (`recv_data >> level_min;`) and
//! compares them against the searched player's full level with no narrowing at all. The typed
//! crate's `CMSG_WHO` instead reads each as `Level::new(read_u32_le()? as u8)` — an `as` cast, so
//! a client (or a non-stock tool) sending a level outside `0..=255` is not refused, it is silently
//! corrupted before the comparison ever runs. [`read_who`] keeps both fields the `u32`s they are.
//!
//! ## The friend row's tail is conditional on the row's own status, not a fixed shape
//!
//! `PlayerSocial::SendFriendList` writes `guid + status`, then the three-`u32` area/level/class
//! block **only when `status` is nonzero** (i.e. anything but [`friend_status::OFFLINE`]) — an
//! offline friend's row is nine bytes, an online one twenty-one. `SMSG_FRIEND_STATUS` makes the
//! same choice on its own `result` field instead: the tail rides only for
//! [`friend_result::ONLINE`] and [`friend_result::ADDED_ONLINE`], never for a bare
//! [`friend_result::ADDED_OFFLINE`] or any of the removal/error codes.
//!
//! upstream: classic/src/game/Social/SocialMgr.cpp `PlayerSocial::SendFriendList` (:108-139),
//! `PlayerSocial::SendIgnoreList` (:141-162), `SocialMgr::SendFriendStatus` (:234-259);
//! classic/src/game/Entities/QueryHandler.cpp `WorldSession::HandleNameQueryOpcode` (:100-104);
//! classic/src/game/Entities/MiscHandler.cpp `HandleFriendListOpcode`/`HandleAddFriendOpcode`/
//! `HandleDelFriendOpcode`/`HandleAddIgnoreOpcode`/`HandleDelIgnoreOpcode` (:418-580),
//! `WorldSession::HandleWhoOpcode` (:71-266).

use std::io;

use crate::opcodes::{
    SMSG_FRIEND_LIST, SMSG_FRIEND_STATUS, SMSG_IGNORE_LIST, SMSG_WHO, ServerOpcode,
};
use crate::primitives::{read_cstring, read_u32_le, read_u64_le};

/// `FriendStatus` (`SocialMgr.h:31-37`): the byte a friend-list row or an online/added-online
/// `SMSG_FRIEND_STATUS` tail carries. `UNK3` (3) sits between `AFK` and `DND` and this port never
/// emits it — the reference never constructs it either (`GetFriendInfo` only ever sets `ONLINE`,
/// `AFK`, or `DND`).
pub mod friend_status {
    /// `FRIEND_STATUS_OFFLINE` — the sentinel that also means "no status tail follows" on a
    /// friend-list row.
    pub const OFFLINE: u8 = 0;
    /// `FRIEND_STATUS_ONLINE`.
    pub const ONLINE: u8 = 1;
    /// `FRIEND_STATUS_AFK`.
    pub const AFK: u8 = 2;
    /// `FRIEND_STATUS_DND`.
    pub const DND: u8 = 4;
}

/// `FriendsResult` (`SocialMgr.h:78-101`) — `SMSG_FRIEND_STATUS`'s `result` byte. Contiguous
/// 0x00..=0x1A; every value the reference names is listed, including the mute-list codes this
/// port's caller never sends today (vanilla 1.12.1 has no voice-mute UI, but the wire field is the
/// C++'s full byte regardless of which values this port's own callers reach for).
pub mod friend_result {
    /// `FRIEND_DB_ERROR`.
    pub const DB_ERROR: u8 = 0x00;
    /// `FRIEND_LIST_FULL`.
    pub const LIST_FULL: u8 = 0x01;
    /// `FRIEND_ONLINE` — selects the status/area/level/class tail.
    pub const ONLINE: u8 = 0x02;
    /// `FRIEND_OFFLINE`.
    pub const OFFLINE: u8 = 0x03;
    /// `FRIEND_NOT_FOUND`.
    pub const NOT_FOUND: u8 = 0x04;
    /// `FRIEND_REMOVED`.
    pub const REMOVED: u8 = 0x05;
    /// `FRIEND_ADDED_ONLINE` — selects the status/area/level/class tail.
    pub const ADDED_ONLINE: u8 = 0x06;
    /// `FRIEND_ADDED_OFFLINE`.
    pub const ADDED_OFFLINE: u8 = 0x07;
    /// `FRIEND_ALREADY`.
    pub const ALREADY: u8 = 0x08;
    /// `FRIEND_SELF`.
    pub const SELF: u8 = 0x09;
    /// `FRIEND_ENEMY`.
    pub const ENEMY: u8 = 0x0A;
    /// `FRIEND_IGNORE_FULL`.
    pub const IGNORE_FULL: u8 = 0x0B;
    /// `FRIEND_IGNORE_SELF`.
    pub const IGNORE_SELF: u8 = 0x0C;
    /// `FRIEND_IGNORE_NOT_FOUND`.
    pub const IGNORE_NOT_FOUND: u8 = 0x0D;
    /// `FRIEND_IGNORE_ALREADY`.
    pub const IGNORE_ALREADY: u8 = 0x0E;
    /// `FRIEND_IGNORE_ADDED`.
    pub const IGNORE_ADDED: u8 = 0x0F;
    /// `FRIEND_IGNORE_REMOVED`.
    pub const IGNORE_REMOVED: u8 = 0x10;
    /// `FRIEND_IGNORE_AMBIGUOUS`.
    pub const IGNORE_AMBIGUOUS: u8 = 0x11;
    /// `FRIEND_MUTE_FULL`.
    pub const MUTE_FULL: u8 = 0x12;
    /// `FRIEND_MUTE_SELF`.
    pub const MUTE_SELF: u8 = 0x13;
    /// `FRIEND_MUTE_NOT_FOUND`.
    pub const MUTE_NOT_FOUND: u8 = 0x14;
    /// `FRIEND_MUTE_ALREADY`.
    pub const MUTE_ALREADY: u8 = 0x15;
    /// `FRIEND_MUTE_ADDED`.
    pub const MUTE_ADDED: u8 = 0x16;
    /// `FRIEND_MUTE_REMOVED`.
    pub const MUTE_REMOVED: u8 = 0x17;
    /// `FRIEND_MUTE_AMBIGUOUS`.
    pub const MUTE_AMBIGUOUS: u8 = 0x18;
    /// `FRIEND_UNK7`.
    pub const UNK7: u8 = 0x19;
    /// `FRIEND_UNKNOWN`.
    pub const UNKNOWN: u8 = 0x1A;
}

/// A contact's live status tail — present on a friend-list row whose `status` is not
/// [`friend_status::OFFLINE`], and on an `SMSG_FRIEND_STATUS` reply whose result is
/// [`friend_result::ONLINE`]/[`friend_result::ADDED_ONLINE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnlineStatus {
    /// One of the [`friend_status`] constants (never [`friend_status::OFFLINE`] here — that case
    /// is `None` at the call site, not a variant of this struct).
    pub status: u8,
    /// The contact's current zone.
    pub area: u32,
    /// The contact's level.
    pub level: u32,
    /// The contact's class.
    pub class: u32,
}

/// One row of [`friend_list`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FriendEntry {
    /// The friend's guid.
    pub guid: u64,
    /// `Some` for anything but [`friend_status::OFFLINE`]; `None` writes the status byte alone.
    pub online: Option<OnlineStatus>,
}

/// `SMSG_FRIEND_LIST` — the caller's own friend list, each row's tail present only when the
/// friend is not offline.
///
/// upstream: classic/src/game/Social/SocialMgr.cpp `PlayerSocial::SendFriendList` (:108-139).
#[must_use]
pub fn friend_list(friends: &[FriendEntry]) -> (ServerOpcode, Vec<u8>) {
    let count = u8::try_from(friends.len()).unwrap_or(u8::MAX);
    let mut body = Vec::with_capacity(1 + friends.len() * 21);
    body.push(count);
    for friend in friends.iter().take(usize::from(count)) {
        body.extend_from_slice(&friend.guid.to_le_bytes());
        match friend.online {
            Some(online) => {
                body.push(online.status);
                for field in [online.area, online.level, online.class] {
                    body.extend_from_slice(&field.to_le_bytes());
                }
            }
            None => body.push(friend_status::OFFLINE),
        }
    }
    (SMSG_FRIEND_LIST, body)
}

/// `SMSG_IGNORE_LIST` — the caller's own ignore list: a flat count then that many guids, no
/// per-row status (an ignored contact's online state is never shown).
///
/// upstream: classic/src/game/Social/SocialMgr.cpp `PlayerSocial::SendIgnoreList` (:141-162).
#[must_use]
pub fn ignore_list(ignored: &[u64]) -> (ServerOpcode, Vec<u8>) {
    let count = u8::try_from(ignored.len()).unwrap_or(u8::MAX);
    let mut body = Vec::with_capacity(1 + ignored.len() * 8);
    body.push(count);
    for &guid in ignored.iter().take(usize::from(count)) {
        body.extend_from_slice(&guid.to_le_bytes());
    }
    (SMSG_IGNORE_LIST, body)
}

/// `SMSG_FRIEND_STATUS` — the answer to an add/remove, and the fan-out when a friend's own
/// online state changes. The status/area/level/class tail rides only for
/// [`friend_result::ONLINE`]/[`friend_result::ADDED_ONLINE`], and only when `online` is `Some` —
/// mirroring the reference's `switch (result)` over its always-populated `FriendInfo`, whose
/// `GetFriendInfo` call already resolves nothing (all-zero) into `FRIEND_STATUS_OFFLINE`.
///
/// upstream: classic/src/game/Social/SocialMgr.cpp `SocialMgr::MakeFriendStatusPacket` (:227-232),
/// `SocialMgr::SendFriendStatus` (:234-259).
#[must_use]
pub fn friend_status_packet(
    result: u8,
    target: u64,
    online: Option<OnlineStatus>,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(22);
    body.push(result);
    body.extend_from_slice(&target.to_le_bytes());
    if matches!(result, friend_result::ONLINE | friend_result::ADDED_ONLINE)
        && let Some(online) = online
    {
        body.push(online.status);
        for field in [online.area, online.level, online.class] {
            body.extend_from_slice(&field.to_le_bytes());
        }
    }
    (SMSG_FRIEND_STATUS, body)
}

/// Parses a `CMSG_NAME_QUERY` body: the guid being asked about, and nothing else.
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp `WorldSession::HandleNameQueryOpcode`
/// (:100-104) — `recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_name_query(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// Parses a `CMSG_ADD_FRIEND` or `CMSG_ADD_IGNORE` body: the target's character name, and
/// nothing else. Both opcodes share this one-cstring shape.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleAddFriendOpcode`
/// (:424-441) / `HandleAddIgnoreOpcode` (:507-524) — `recv_data >> friendName;` /
/// `recv_data >> IgnoreName;`
///
/// # Errors
/// Returns the underlying I/O error if the body has no terminated cstring.
pub fn read_add_contact(body: &[u8]) -> io::Result<String> {
    read_cstring(&mut &body[..])
}

/// Parses a `CMSG_DEL_FRIEND` or `CMSG_DEL_IGNORE` body: the target's guid, and nothing else.
/// Both opcodes share this one-guid shape.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleDelFriendOpcode`
/// (:492-503) / `HandleDelIgnoreOpcode` (:566-580) — `recv_data >> friendGuid;` /
/// `recv_data >> ignoreGuid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_del_contact(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// The client's own cap on `CMSG_WHO`'s zone-id list — "10 is client limit" in the reference.
pub const WHO_MAX_ZONES: usize = 10;

/// The client's own cap on `CMSG_WHO`'s free-text search strings — "4 is client limit ... checked
/// on 2.0.10" in the reference.
pub const WHO_MAX_STRINGS: usize = 4;

/// A parsed `CMSG_WHO`.
#[derive(Debug, Clone, PartialEq)]
pub struct WhoRequest {
    /// Minimum level to match, a plain `u32` — see the module doc for what narrowing it cost.
    pub min_level: u32,
    /// Maximum level to match.
    pub max_level: u32,
    /// Player-name substring filter (case handling is the caller's).
    pub player_name: String,
    /// Guild-name substring filter.
    pub guild_name: String,
    /// Allowed-race bitmask (`1 << race`); a fully-set mask means "unfiltered", not `0`.
    pub race_mask: u32,
    /// Allowed-class bitmask (`1 << class`).
    pub class_mask: u32,
    /// Up to [`WHO_MAX_ZONES`] zone ids; empty means "any zone".
    pub zones: Vec<u32>,
    /// Up to [`WHO_MAX_STRINGS`] free-text search terms, OR'd against name/guild/zone-name.
    pub search_strings: Vec<String>,
}

/// Parses a `CMSG_WHO` body. Returns `Ok(None)` — not an error — when `zones_count` exceeds
/// [`WHO_MAX_ZONES`] or `str_count` exceeds [`WHO_MAX_STRINGS`]: the reference returns at that
/// point without answering, so there is no query to run, but the frame was well-formed. See the
/// module doc.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode` (:71-125).
///
/// # Errors
/// Returns the underlying I/O error if the body ends before a declared field or list entry.
pub fn read_who(body: &[u8]) -> io::Result<Option<WhoRequest>> {
    let mut cursor = body;
    let min_level = read_u32_le(&mut cursor)?;
    let max_level = read_u32_le(&mut cursor)?;
    let player_name = read_cstring(&mut cursor)?;
    let guild_name = read_cstring(&mut cursor)?;
    let race_mask = read_u32_le(&mut cursor)?;
    let class_mask = read_u32_le(&mut cursor)?;
    let zones_count = read_u32_le(&mut cursor)?;
    if zones_count as usize > WHO_MAX_ZONES {
        return Ok(None);
    }
    let mut zones = Vec::with_capacity(zones_count as usize);
    for _ in 0..zones_count {
        zones.push(read_u32_le(&mut cursor)?);
    }
    let str_count = read_u32_le(&mut cursor)?;
    if str_count as usize > WHO_MAX_STRINGS {
        return Ok(None);
    }
    let mut search_strings = Vec::with_capacity(str_count as usize);
    for _ in 0..str_count {
        search_strings.push(read_cstring(&mut cursor)?);
    }
    Ok(Some(WhoRequest {
        min_level,
        max_level,
        player_name,
        guild_name,
        race_mask,
        class_mask,
        zones,
        search_strings,
    }))
}

/// One matched-and-displayed `/who` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhoRow {
    /// The character's name.
    pub name: String,
    /// Their guild's name, or empty for no guild.
    pub guild: String,
    /// Character level.
    pub level: u32,
    /// Character class.
    pub class: u32,
    /// Character race.
    pub race: u32,
    /// The zone they are in.
    pub zone: u32,
}

/// `SMSG_WHO` — the `/who` reply. `matched` is the total match count (client-capped at 49 by the
/// caller, not here); `rows` is what actually gets displayed, and its length is written as its own
/// (usually equal, sometimes smaller) count. Six fixed fields per row: **not** the typed crate's
/// `WhoPlayer`, whose extra `party_status` `u32` does not exist on the 1.12 wire and would garble
/// every row after the first.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleWhoOpcode` — the
/// `data << pname; data << gname; data << uint32(lvl) ...` block (:249-255) and the
/// `data.put(0, displaycount); data.put(4, matchcount);` patch (:258-259).
#[must_use]
pub fn who_result(matched: u32, rows: &[WhoRow]) -> (ServerOpcode, Vec<u8>) {
    let displayed = u32::try_from(rows.len()).unwrap_or(u32::MAX);
    let mut body = Vec::with_capacity(8 + rows.len() * 24);
    body.extend_from_slice(&displayed.to_le_bytes());
    body.extend_from_slice(&matched.to_le_bytes());
    for row in rows {
        body.extend_from_slice(row.name.as_bytes());
        body.push(0);
        body.extend_from_slice(row.guild.as_bytes());
        body.push(0);
        for field in [row.level, row.class, row.race, row.zone] {
            body.extend_from_slice(&field.to_le_bytes());
        }
    }
    (SMSG_WHO, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An offline friend's row is nine bytes; an online one carries the extra 12-byte tail —
    /// pinned so a transcription cannot collapse the two shapes into one fixed width.
    #[test]
    fn a_friend_rows_width_follows_its_own_status() {
        // Arrange / Act
        let (opcode, offline) = friend_list(&[FriendEntry {
            guid: 1,
            online: None,
        }]);
        let (_, online) = friend_list(&[FriendEntry {
            guid: 1,
            online: Some(OnlineStatus {
                status: friend_status::ONLINE,
                area: 12,
                level: 60,
                class: 1,
            }),
        }]);

        // Assert
        assert_eq!(opcode, SMSG_FRIEND_LIST);
        assert_eq!(offline.len(), 1 + 9, "count + guid(8) + status(1)");
        assert_eq!(online.len(), 1 + 21, "+ area/level/class (4*3)");
        assert_eq!(offline.get(9), Some(&friend_status::OFFLINE));
    }

    /// The three trailing fields land in area/level/class order, not any other permutation.
    #[test]
    fn an_online_friends_tail_is_area_then_level_then_class() {
        // Arrange / Act
        let (_, body) = friend_list(&[FriendEntry {
            guid: 0xF130_0000_0001_2345,
            online: Some(OnlineStatus {
                status: friend_status::DND,
                area: 1519,
                level: 60,
                class: 8,
            }),
        }]);

        // Assert
        assert_eq!(
            body.get(0..9),
            Some(&[1u8, 0x45, 0x23, 0x01, 0x00, 0x00, 0x00, 0x30, 0xF1][..]),
            "count then the guid"
        );
        assert_eq!(body.get(9), Some(&friend_status::DND));
        assert_eq!(body.get(10..14), Some(&1519_u32.to_le_bytes()[..]), "area");
        assert_eq!(body.get(14..18), Some(&60_u32.to_le_bytes()[..]), "level");
        assert_eq!(body.get(18..22), Some(&8_u32.to_le_bytes()[..]), "class");
    }

    /// An empty ignore list is a single zero byte.
    #[test]
    fn an_empty_ignore_list_is_one_zero_byte() {
        // Arrange / Act
        let (opcode, body) = ignore_list(&[]);

        // Assert
        assert_eq!(opcode, SMSG_IGNORE_LIST);
        assert_eq!(body, vec![0]);
    }

    /// The ignore list carries no per-row status, unlike the friend list — just count then guids.
    #[test]
    fn an_ignore_list_is_a_flat_guid_run() {
        // Arrange / Act
        let (_, body) = ignore_list(&[1, 2]);

        // Assert
        assert_eq!(body.len(), 1 + 16);
        assert_eq!(body.get(1..9), Some(&1_u64.to_le_bytes()[..]));
        assert_eq!(body.get(9..17), Some(&2_u64.to_le_bytes()[..]));
    }

    /// `ADDED_OFFLINE` carries no tail even though an `online` value is passed — only the two
    /// results named in the reference's `switch` select it, matching the reference exactly rather
    /// than "whenever we happen to have the data".
    #[test]
    fn added_offline_carries_no_tail_even_with_data_on_hand() {
        // Arrange / Act
        let (opcode, body) = friend_status_packet(
            friend_result::ADDED_OFFLINE,
            1,
            Some(OnlineStatus {
                status: friend_status::ONLINE,
                area: 1,
                level: 1,
                class: 1,
            }),
        );

        // Assert
        assert_eq!(opcode, SMSG_FRIEND_STATUS);
        assert_eq!(body.len(), 9, "result(1) + guid(8), no tail");
    }

    /// `ONLINE` and `ADDED_ONLINE` both select the tail, and it lands in the reference's order.
    #[test]
    fn online_and_added_online_both_carry_the_tail() {
        // Arrange / Act
        let (_, online) = friend_status_packet(
            friend_result::ONLINE,
            0xDEAD_BEEF,
            Some(OnlineStatus {
                status: friend_status::AFK,
                area: 12,
                level: 60,
                class: 4,
            }),
        );
        let (_, added_online) = friend_status_packet(
            friend_result::ADDED_ONLINE,
            0xDEAD_BEEF,
            Some(OnlineStatus {
                status: friend_status::AFK,
                area: 12,
                level: 60,
                class: 4,
            }),
        );

        // Assert: only the leading result byte differs (2 vs 6) — the guid and the whole tail
        // that follows it are identical.
        assert_eq!(online.len(), 22, "result(1) + guid(8) + tail(13)");
        assert_eq!(online.first(), Some(&friend_result::ONLINE));
        assert_eq!(added_online.first(), Some(&friend_result::ADDED_ONLINE));
        assert_eq!(online.get(1..), added_online.get(1..));
        assert_eq!(online.get(9), Some(&friend_status::AFK));
    }

    /// The two selector codes, pinned to the header rather than trusted from memory.
    #[test]
    fn the_friend_result_codes_match_the_header() {
        assert_eq!(friend_result::ONLINE, 0x02, "SocialMgr.h:80");
        assert_eq!(friend_result::ADDED_ONLINE, 0x06, "SocialMgr.h:84");
        assert_eq!(friend_result::REMOVED, 0x05, "SocialMgr.h:83");
        assert_eq!(friend_result::IGNORE_REMOVED, 0x10, "SocialMgr.h:94");
    }

    /// `CMSG_NAME_QUERY` is a bare guid.
    #[test]
    fn a_name_query_body_is_one_guid() {
        assert_eq!(
            read_name_query(&0xF130_0000_0001_2345_u64.to_le_bytes()).expect("8 bytes parses"),
            0xF130_0000_0001_2345
        );
        assert!(read_name_query(&[0; 7]).is_err());
    }

    /// `CMSG_ADD_FRIEND`/`CMSG_ADD_IGNORE` share one shape: a single terminated cstring.
    #[test]
    fn an_add_contact_body_is_one_cstring() {
        let mut body = b"Thrall".to_vec();
        body.push(0);
        assert_eq!(
            read_add_contact(&body).expect("a terminated name parses"),
            "Thrall"
        );
    }

    /// `CMSG_DEL_FRIEND`/`CMSG_DEL_IGNORE` share one shape: a single guid.
    #[test]
    fn a_del_contact_body_is_one_guid() {
        assert_eq!(
            read_del_contact(&9_u64.to_le_bytes()).expect("8 bytes parses"),
            9
        );
    }
    /// A `/who` row is SIX fields, not seven.
    ///
    /// The typed crate's `WhoPlayer` appends a `party_status: u32` that the 1.12 wire does not
    /// carry (`MiscHandler.cpp:251-256` writes name, guild, level, class, race, zone and stops),
    /// so a row built from it is four bytes too long and every row after the first is shifted.
    /// `world-core` already hand-serialized this packet to avoid exactly that; the length
    /// assertion here is what keeps the replacement honest.
    #[test]
    fn a_who_row_is_six_fields_and_nothing_more() {
        // Arrange / Act
        let (opcode, body) = who_result(
            1,
            &[WhoRow {
                name: "Ann".to_owned(),
                guild: String::new(),
                level: 60,
                class: 1,
                race: 3,
                zone: 1537,
            }],
        );

        // Assert: 4 displayed + 4 matched + "Ann\0" + "\0" + 4 x u32.
        assert_eq!(opcode, SMSG_WHO);
        assert_eq!(body.len(), 8 + 4 + 1 + 16, "no seventh field");
        assert_eq!(body.get(8..12), Some(&b"Ann\0"[..]));
        assert_eq!(body.get(12), Some(&0), "an empty guild is one terminator");
        assert_eq!(body.get(13..17), Some(&60_u32.to_le_bytes()[..]), "level");
        assert_eq!(body.get(25..29), Some(&1537_u32.to_le_bytes()[..]), "zone");
    }

    /// The two leading counts are different numbers: `displaycount` is what is in the body,
    /// `matchcount` is how many were found. Upstream caps the first at 49 and clamps the second by
    /// config, so they diverge on any busy realm — writing one twice would misreport the total.
    #[test]
    fn the_displayed_and_matched_counts_are_independent() {
        // Arrange / Act: one row shown, 300 found.
        let (_, body) = who_result(
            300,
            &[WhoRow {
                name: "A".to_owned(),
                guild: String::new(),
                level: 1,
                class: 1,
                race: 1,
                zone: 1,
            }],
        );

        // Assert
        assert_eq!(body.get(0..4), Some(&1_u32.to_le_bytes()[..]), "displayed");
        assert_eq!(body.get(4..8), Some(&300_u32.to_le_bytes()[..]), "matched");
    }

    /// A request over either client limit is answered with silence, not an error.
    ///
    /// `HandleWhoOpcode` simply `return`s on `zones_count > 10` or `str_count > 4` — the frame was
    /// well-formed, there is just no query to run. Reporting a parse error instead would log noise
    /// on every such packet and, worse, invite a caller to disconnect the session over it.
    #[test]
    fn an_over_limit_request_is_ignored_rather_than_refused() {
        // Arrange: a body claiming 11 zones (the client limit is 10).
        let mut body = Vec::new();
        body.extend_from_slice(&1_u32.to_le_bytes()); // min level
        body.extend_from_slice(&60_u32.to_le_bytes()); // max level
        body.push(0); // player name
        body.push(0); // guild name
        body.extend_from_slice(&0_u32.to_le_bytes()); // race mask
        body.extend_from_slice(&0_u32.to_le_bytes()); // class mask
        body.extend_from_slice(&11_u32.to_le_bytes()); // zones_count, over the limit

        // Act / Assert
        assert_eq!(
            read_who(&body).expect("the frame is well-formed"),
            None,
            "upstream returns without answering; that is not a parse failure",
        );
    }

    /// The ordinary request round-trips, lists and all — the field order is level pair, the two
    /// names, the two masks, then each counted list.
    #[test]
    fn a_who_request_reads_its_two_counted_lists() {
        // Arrange
        let mut body = Vec::new();
        body.extend_from_slice(&10_u32.to_le_bytes());
        body.extend_from_slice(&60_u32.to_le_bytes());
        body.extend_from_slice(b"Ann\0");
        body.extend_from_slice(b"Horde\0");
        body.extend_from_slice(&7_u32.to_le_bytes());
        body.extend_from_slice(&3_u32.to_le_bytes());
        body.extend_from_slice(&2_u32.to_le_bytes()); // two zones
        body.extend_from_slice(&1537_u32.to_le_bytes());
        body.extend_from_slice(&1_u32.to_le_bytes());
        body.extend_from_slice(&1_u32.to_le_bytes()); // one search string
        body.extend_from_slice(b"war\0");

        // Act
        let request = read_who(&body)
            .expect("a well-formed request parses")
            .expect("it is under both limits");

        // Assert
        assert_eq!(request.min_level, 10);
        assert_eq!(request.max_level, 60);
        assert_eq!(request.player_name, "Ann");
        assert_eq!(request.guild_name, "Horde");
        assert_eq!(request.race_mask, 7);
        assert_eq!(request.class_mask, 3);
        assert_eq!(request.zones, vec![1537, 1]);
        assert_eq!(request.search_strings, vec!["war".to_owned()]);
    }

    /// A body that ends inside a declared list IS an error — unlike the over-limit case, the
    /// counts promised data that is not there.
    #[test]
    fn a_request_truncated_inside_its_zone_list_is_refused() {
        // Arrange: claims two zones, supplies one.
        let mut body = Vec::new();
        body.extend_from_slice(&1_u32.to_le_bytes());
        body.extend_from_slice(&60_u32.to_le_bytes());
        body.push(0);
        body.push(0);
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(&2_u32.to_le_bytes());
        body.extend_from_slice(&1537_u32.to_le_bytes());

        // Act / Assert
        assert!(read_who(&body).is_err(), "the second zone is missing");
    }
}
