//! The chat-channel administration family: join/leave/list, password, ownership, moderator/mute
//! flags, invite/kick/ban/unban, the announcements/moderation toggles — and the one reply they all
//! share, `SMSG_CHANNEL_NOTIFY`.
//!
//! The inbound half is all plain cstrings — no counted lists, no conditional tails.
//!
//! | opcode | body |
//! |---|---|
//! | `CMSG_JOIN_CHANNEL` `0x97` | cstring name + cstring password |
//! | `CMSG_LEAVE_CHANNEL` `0x98` | cstring name |
//! | `CMSG_CHANNEL_LIST` `0x9A` | cstring name |
//! | `SMSG_CHANNEL_LIST` `0x9B` | cstring name + `u8` flags + `u32` count + count × (`u64` + `u8`) |
//! | `CMSG_CHANNEL_PASSWORD` `0x9C` | cstring name + cstring password |
//! | `CMSG_CHANNEL_SET_OWNER` `0x9D` | cstring name + cstring new owner |
//! | `CMSG_CHANNEL_OWNER` `0x9E` | cstring name |
//! | `CMSG_CHANNEL_MODERATOR` `0x9F` | cstring name + cstring target |
//! | `CMSG_CHANNEL_UNMODERATOR` `0xA0` | cstring name + cstring target |
//! | `CMSG_CHANNEL_MUTE` `0xA1` | cstring name + cstring target |
//! | `CMSG_CHANNEL_UNMUTE` `0xA2` | cstring name + cstring target |
//! | `CMSG_CHANNEL_INVITE` `0xA3` | cstring name + cstring target |
//! | `CMSG_CHANNEL_KICK` `0xA4` | cstring name + cstring target |
//! | `CMSG_CHANNEL_BAN` `0xA5` | cstring name + cstring target |
//! | `CMSG_CHANNEL_UNBAN` `0xA6` | cstring name + cstring target |
//! | `CMSG_CHANNEL_ANNOUNCEMENTS` `0xA7` | cstring name |
//! | `CMSG_CHANNEL_MODERATE` `0xA8` | cstring name |
//! | `SMSG_CHANNEL_NOTIFY` `0x99` | `u8` notice + cstring channel + a per-notice tail |
//!
//! ## One outbound opcode, six tails
//!
//! Every channel reply is `SMSG_CHANNEL_NOTIFY`. `Channel::MakeNotifyPacket` writes the head all
//! of them share — `uint8(type)` then the channel name as a cstring — and each `Channel::Make*`
//! helper appends its own tail. There are exactly six tail shapes across the thirty-two notices:
//!
//! | tail | notices |
//! |---|---|
//! | nothing | `YOU_LEFT`, `WRONG_PASSWORD`, `NOT_MEMBER`, `NOT_MODERATOR`, `NOT_OWNER`, `MUTED`, `BANNED`, `INVITE_WRONG_FACTION`, `WRONG_FACTION`, `INVALID_NAME`, `NOT_MODERATED`, `THROTTLED` |
//! | one `u64` guid | `JOINED`, `LEFT`, `PASSWORD_CHANGED`, `OWNER_CHANGED`, `ANNOUNCEMENTS_{ON,OFF}`, `MODERATION_{ON,OFF}`, `PLAYER_ALREADY_MEMBER`, `INVITE` |
//! | two `u64` guids, target then source | `PLAYER_KICKED`, `PLAYER_BANNED`, `PLAYER_UNBANNED` |
//! | one cstring | `PLAYER_NOT_FOUND`, `CHANNEL_OWNER`, `PLAYER_NOT_BANNED`, `PLAYER_INVITED`, `PLAYER_INVITE_BANNED` |
//! | `u32` flags + `u32` split index | `YOU_JOINED` |
//! | `u64` guid + `u8` old + `u8` new | `MODE_CHANGE` |
//!
//! The guids are the **full** eight bytes (`data << guid`, not `GetPackGUID()`), and the
//! `WorldPacket data(SMSG_CHANNEL_NOTIFY, 1 + channel.size() + 1)` inside `MakeNotifyPacket` is a
//! reserve hint covering the head alone — every tail is written past it.
//!
//! upstream: classic/src/game/Chat/ChannelHandler.cpp (every inbound handler in the file), and
//! classic/src/game/Chat/Channel.cpp `Channel::MakeNotifyPacket` plus the thirty-two
//! `Channel::Make*` helpers (:748-946).

use std::io;

use crate::opcodes::SMSG_CHANNEL_LIST;
use crate::opcodes::{SMSG_CHANNEL_NOTIFY, ServerOpcode};
use crate::primitives::read_cstring;

/// The `ChatNotify` byte every `SMSG_CHANNEL_NOTIFY` opens with: the notice the client renders,
/// and the only thing that says which tail follows.
///
/// Transcribed whole rather than only the values this port sends — the tail shape is keyed off
/// this byte, so a reader checking one body needs the complete table.
///
/// upstream: classic/src/game/Chat/Channel.h `enum ChatNotify : uint8` (:33-69).
pub mod notify {
    /// `0x00` — "%s joined channel." Tail: one guid.
    pub const JOINED: u8 = 0x00;
    /// `0x01` — "%s left channel." Tail: one guid.
    pub const LEFT: u8 = 0x01;
    /// `0x02` — "Joined Channel: [%s]". Tail: `u32` channel flags + `u32` split index.
    pub const YOU_JOINED: u8 = 0x02;
    /// `0x03` — "Left Channel: [%s]". No tail.
    pub const YOU_LEFT: u8 = 0x03;
    /// `0x04` — "Wrong password for %s." No tail.
    pub const WRONG_PASSWORD: u8 = 0x04;
    /// `0x05` — "Not on channel %s." No tail.
    pub const NOT_MEMBER: u8 = 0x05;
    /// `0x06` — "Not a moderator of %s." No tail.
    pub const NOT_MODERATOR: u8 = 0x06;
    /// `0x07` — "[%s] Password changed by %s." Tail: one guid.
    pub const PASSWORD_CHANGED: u8 = 0x07;
    /// `0x08` — "[%s] Owner changed to %s." Tail: one guid.
    pub const OWNER_CHANGED: u8 = 0x08;
    /// `0x09` — "[%s] Player %s was not found." Tail: one cstring.
    pub const PLAYER_NOT_FOUND: u8 = 0x09;
    /// `0x0A` — "[%s] You are not the channel owner." No tail.
    pub const NOT_OWNER: u8 = 0x0A;
    /// `0x0B` — "[%s] Channel owner is %s." Tail: one cstring.
    pub const CHANNEL_OWNER: u8 = 0x0B;
    /// `0x0C` — the member-flags change. Tail: one guid + `u8` old flags + `u8` new flags.
    pub const MODE_CHANGE: u8 = 0x0C;
    /// `0x0D` — "[%s] Channel announcements enabled by %s." Tail: one guid.
    pub const ANNOUNCEMENTS_ON: u8 = 0x0D;
    /// `0x0E` — "[%s] Channel announcements disabled by %s." Tail: one guid.
    pub const ANNOUNCEMENTS_OFF: u8 = 0x0E;
    /// `0x0F` — "[%s] Channel moderation enabled by %s." Tail: one guid.
    pub const MODERATION_ON: u8 = 0x0F;
    /// `0x10` — "[%s] Channel moderation disabled by %s." Tail: one guid.
    pub const MODERATION_OFF: u8 = 0x10;
    /// `0x11` — "[%s] You do not have permission to speak." No tail.
    pub const MUTED: u8 = 0x11;
    /// `0x12` — "[%s] Player %s kicked by %s." Tail: two guids, target then source.
    pub const PLAYER_KICKED: u8 = 0x12;
    /// `0x13` — "[%s] You are banned from that channel." No tail.
    pub const BANNED: u8 = 0x13;
    /// `0x14` — "[%s] Player %s banned by %s." Tail: two guids, target then source.
    pub const PLAYER_BANNED: u8 = 0x14;
    /// `0x15` — "[%s] Player %s unbanned by %s." Tail: two guids, target then source.
    pub const PLAYER_UNBANNED: u8 = 0x15;
    /// `0x16` — "[%s] Player %s is not banned." Tail: one cstring.
    pub const PLAYER_NOT_BANNED: u8 = 0x16;
    /// `0x17` — "[%s] Player %s is already on the channel." Tail: one guid.
    pub const PLAYER_ALREADY_MEMBER: u8 = 0x17;
    /// `0x18` — "%2$s has invited you to join the channel '%1$s'." Tail: one guid.
    pub const INVITE: u8 = 0x18;
    /// `0x19` — "Target is in the wrong alliance for %s." No tail.
    pub const INVITE_WRONG_FACTION: u8 = 0x19;
    /// `0x1A` — "Wrong alliance for %s." No tail. `Channel::MakeWrongFaction` (Channel.cpp:916)
    /// is **declared and never called** anywhere in the reference; recorded so the gap is not
    /// rediscovered as a missing notice.
    pub const WRONG_FACTION: u8 = 0x1A;
    /// `0x1B` — "Invalid channel name". No tail.
    pub const INVALID_NAME: u8 = 0x1B;
    /// `0x1C` — "%s is not moderated". No tail. `Channel::MakeNotModerated` (Channel.cpp:926) is
    /// **declared and never called** anywhere in the reference.
    pub const NOT_MODERATED: u8 = 0x1C;
    /// `0x1D` — "[%s] You invited %s to join the channel". Tail: one cstring.
    pub const PLAYER_INVITED: u8 = 0x1D;
    /// `0x1E` — "[%s] %s has been banned." Tail: one cstring.
    pub const PLAYER_INVITE_BANNED: u8 = 0x1E;
    /// `0x1F` — the channel's message rate limit was hit. No tail. `Channel::MakeThrottled`
    /// (Channel.cpp:943) is **declared and never called** anywhere in the reference.
    pub const THROTTLED: u8 = 0x1F;
}

/// The head every notice shares: the notice byte, then the channel name as a cstring.
///
/// upstream: classic/src/game/Chat/Channel.cpp `Channel::MakeNotifyPacket` (:748-753) —
/// `data.Initialize(SMSG_CHANNEL_NOTIFY, 1 + channel.size() + 1); data << uint8(type);
/// data << channel;`
fn notify_head(kind: u8, channel: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(2 + channel.len() + 18);
    body.push(kind);
    push_cstring(&mut body, channel);
    body
}

fn push_cstring(body: &mut Vec<u8>, s: &str) {
    body.extend_from_slice(s.as_bytes());
    body.push(0);
}

/// `SMSG_CHANNEL_LIST` — the roster of one channel.
///
/// The count is a `u32` and it is a REAL count: the reference writes a placeholder, skips members
/// a `SEC_PLAYER` viewer may not see, and patches the true number afterwards. So the caller does
/// the filtering and this writes what it is given.
///
/// Name FIRST, before the flags byte — the opposite of the client's own request, which is the
/// name alone.
///
/// upstream: classic/src/game/Chat/Channel.cpp `Channel::List` (:492-518).
#[must_use]
pub fn channel_list(name: &str, flags: u8, members: &[(u64, u8)]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(name.len() + 1 + 1 + 4 + members.len() * 9);
    body.extend_from_slice(name.as_bytes());
    body.push(0);
    body.push(flags);
    body.extend_from_slice(
        &u32::try_from(members.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    for &(guid, member_flags) in members {
        body.extend_from_slice(&guid.to_le_bytes());
        body.push(member_flags);
    }
    (SMSG_CHANNEL_LIST, body)
}
/// Builds a tail-less `SMSG_CHANNEL_NOTIFY` — the head, and nothing after it.
///
/// upstream: classic/src/game/Chat/Channel.cpp — `Channel::MakeYouLeft` (:774),
/// `MakeWrongPassword` (:779), `MakeNotMember` (:784), `MakeNotModerator` (:789),
/// `MakeNotOwner` (:812), `MakeMuted` (:862), `MakeBanned` (:874),
/// `MakeInviteWrongFaction` (:911), `MakeWrongFaction` (:916), `MakeInvalidName` (:921),
/// `MakeNotModerated` (:926), `MakeThrottled` (:943). Each is one
/// `MakeNotifyPacket(data, channel, <notice>);` and no further write.
#[must_use]
pub fn plain(kind: u8, channel: &str) -> (ServerOpcode, Vec<u8>) {
    (SMSG_CHANNEL_NOTIFY, notify_head(kind, channel))
}

/// Builds a `SMSG_CHANNEL_NOTIFY` whose tail is one **full** eight-byte guid.
///
/// upstream: classic/src/game/Chat/Channel.cpp — `Channel::MakeJoined` (:755),
/// `MakeLeft` (:761), `MakePasswordChanged` (:794), `MakeOwnerChanged` (:800),
/// `MakeAnnouncementsOn` (:838), `MakeAnnouncementsOff` (:844), `MakeModerationOn` (:850),
/// `MakeModerationOff` (:856), `MakePlayerAlreadyMember` (:899), `MakeInvite` (:905).
/// Each ends `data << guid;`.
#[must_use]
pub fn with_guid(kind: u8, channel: &str, guid: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = notify_head(kind, channel);
    body.extend_from_slice(&guid.to_le_bytes());
    (SMSG_CHANNEL_NOTIFY, body)
}

/// Builds a `SMSG_CHANNEL_NOTIFY` whose tail is two full guids — the **target first**, the acting
/// player second. Both are eight bytes, so a swapped pair is a well-formed packet naming the two
/// players the wrong way round and no length check separates them.
///
/// upstream: classic/src/game/Chat/Channel.cpp — `Channel::MakePlayerKicked` (:867),
/// `MakePlayerBanned` (:879), `MakePlayerUnbanned` (:886). Each ends
/// `data << target; data << source;`.
#[must_use]
pub fn with_two_guids(
    kind: u8,
    channel: &str,
    target: u64,
    source: u64,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = notify_head(kind, channel);
    body.extend_from_slice(&target.to_le_bytes());
    body.extend_from_slice(&source.to_le_bytes());
    (SMSG_CHANNEL_NOTIFY, body)
}

/// Builds a `SMSG_CHANNEL_NOTIFY` whose tail is one cstring — a player name.
///
/// The reference never guards the string. `MakeChannelOwner` substitutes the literals `"Nobody"`
/// and `"PLAYER_NOT_FOUND"` when it cannot resolve the owner, which are real names on the wire
/// rather than sentinels, and an empty name is a single terminator byte like any other cstring.
///
/// upstream: classic/src/game/Chat/Channel.cpp — `Channel::MakePlayerNotFound` (:806),
/// `MakeChannelOwner` (:817), `MakePlayerNotBanned` (:893), `MakePlayerInvited` (:931),
/// `MakePlayerInviteBanned` (:937). Each ends `data << name;`.
#[must_use]
pub fn with_name(kind: u8, channel: &str, name: &str) -> (ServerOpcode, Vec<u8>) {
    let mut body = notify_head(kind, channel);
    push_cstring(&mut body, name);
    (SMSG_CHANNEL_NOTIFY, body)
}

/// Builds the `YOU_JOINED` notice: the channel's flags **widened to a `u32`**, then a second word
/// that is always zero.
///
/// `Channel::GetFlags()` returns a `uint8` (`Channel.h:160`) and the reference writes
/// `uint32(which.GetFlags())`, so the three high bytes are always zero — this takes the `u8` the
/// server actually holds rather than inviting a caller to invent a wider value. The trailing word
/// is the reference's own `uint32(0) // channel index (when split occurs due to player count)`,
/// which vanilla never splits on.
///
/// upstream: classic/src/game/Chat/Channel.cpp `Channel::MakeYouJoined` (:767-773).
#[must_use]
pub fn you_joined(channel: &str, flags: u8) -> (ServerOpcode, Vec<u8>) {
    let mut body = notify_head(notify::YOU_JOINED, channel);
    body.extend_from_slice(&u32::from(flags).to_le_bytes());
    body.extend_from_slice(&0_u32.to_le_bytes());
    (SMSG_CHANNEL_NOTIFY, body)
}

/// Builds the `MODE_CHANGE` notice: the member's guid, then the old and new flag bytes in that
/// order.
///
/// Both flag fields are `uint8` — `ChannelMemberFlags` is a `uint8` set — and the reference
/// validates neither, so an unmodelled bit reaches the client exactly as written.
///
/// upstream: classic/src/game/Chat/Channel.cpp `Channel::MakeModeChange` (:830-836) —
/// `MakeNotifyPacket(...); data << guid; data << uint8(oldflags); data << uint8(newFlags);`
#[must_use]
pub fn mode_change(
    channel: &str,
    guid: u64,
    old_flags: u8,
    new_flags: u8,
) -> (ServerOpcode, Vec<u8>) {
    let (_, mut body) = with_guid(notify::MODE_CHANGE, channel, guid);
    body.push(old_flags);
    body.push(new_flags);
    (SMSG_CHANNEL_NOTIFY, body)
}

/// Parses the single-cstring bodies shared by `CMSG_LEAVE_CHANNEL`, `CMSG_CHANNEL_LIST`,
/// `CMSG_CHANNEL_OWNER`, `CMSG_CHANNEL_ANNOUNCEMENTS`, and `CMSG_CHANNEL_MODERATE`: a bare
/// channel name.
///
/// # Errors
/// Returns the underlying I/O error if the cstring is not terminated within the body.
pub fn read_channel_name(body: &[u8]) -> io::Result<String> {
    read_cstring(&mut &body[..])
}

/// Parses the two-cstring bodies shared by `CMSG_JOIN_CHANNEL`, `CMSG_CHANNEL_PASSWORD`,
/// `CMSG_CHANNEL_SET_OWNER`, `CMSG_CHANNEL_MODERATOR`/`UNMODERATOR`, `CMSG_CHANNEL_MUTE`/`UNMUTE`,
/// `CMSG_CHANNEL_INVITE`, and `CMSG_CHANNEL_KICK`/`BAN`/`UNBAN`: the channel name, then a second
/// string whose meaning (password, or a target character name) is the caller's to know from the
/// opcode.
///
/// # Errors
/// Returns the underlying I/O error if either cstring is not terminated within the body.
pub fn read_channel_name_and_second(body: &[u8]) -> io::Result<(String, String)> {
    let mut r = body;
    let name = read_cstring(&mut r)?;
    let second = read_cstring(&mut r)?;
    Ok((name, second))
}

#[cfg(test)]
mod tests {
    /// `SMSG_CHANNEL_LIST` leads with the NAME, then one flags byte, then a `u32` count.
    ///
    /// The count is a real one — the reference patches it after skipping members a `SEC_PLAYER`
    /// viewer may not see — so the caller filters and this writes what it is handed. Each row is
    /// nine bytes: a FULL guid and one flags byte.
    ///
    /// upstream: classic/src/game/Chat/Channel.cpp `Channel::List` (:492-518).
    #[test]
    fn the_channel_roster_leads_with_the_name() {
        // Arrange / Act
        let (opcode, body) = channel_list("General", 0x18, &[(0xC8, 0x01), (0xC9, 0x04)]);

        // Assert
        let mut want = b"General\0".to_vec();
        want.push(0x18);
        want.extend_from_slice(&2_u32.to_le_bytes());
        want.extend_from_slice(&0xC8_u64.to_le_bytes());
        want.push(0x01);
        want.extend_from_slice(&0xC9_u64.to_le_bytes());
        want.push(0x04);
        assert_eq!(u16::from(opcode), 0x009B, "Opcodes.h:193");
        assert_eq!(body, want);

        // An empty channel is a name, a flags byte and a zero count — not an empty body.
        assert_eq!(channel_list("LFG", 0, &[]).1, b"LFG\0\0\0\0\0\0".to_vec());
    }

    use super::*;

    /// The head, alone. Bytes written out by hand from `MakeNotifyPacket`'s two writes: the
    /// notice byte, then the channel name terminated. Nothing follows it.
    #[test]
    fn a_tail_less_notice_is_the_byte_and_the_terminated_name() {
        // Arrange: "Not on channel General."
        let expected: [u8; 9] = [
            0x05, // uint8 CHAT_NOT_MEMBER_NOTICE
            b'G', b'e', b'n', b'e', b'r', b'a', b'l', 0x00, // the channel cstring
        ];

        // Act
        let (opcode, body) = plain(notify::NOT_MEMBER, "General");

        // Assert
        assert_eq!(opcode, SMSG_CHANNEL_NOTIFY);
        assert_eq!(body.len(), 9, "1 + name + terminator, no tail");
        assert_eq!(body, expected);
    }

    /// The guid tail is the FULL eight bytes. A packed guid would compress the six zero octets
    /// here down to two, so the length is what separates the two encodings.
    #[test]
    fn a_guid_notice_ends_in_eight_unpacked_bytes() {
        // Arrange: "[General] Owner changed to <guid 0x2A>."
        let expected: [u8; 17] = [
            0x08, // uint8 CHAT_OWNER_CHANGED_NOTICE
            b'G', b'e', b'n', b'e', b'r', b'a', b'l', 0x00, // the channel cstring
            0x2A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // ObjectGuid, all eight bytes
        ];

        // Act
        let (opcode, body) = with_guid(notify::OWNER_CHANGED, "General", 0x2A);

        // Assert
        assert_eq!(opcode, SMSG_CHANNEL_NOTIFY);
        assert_eq!(body.len(), 17, "a packed guid would make this 11");
        assert_eq!(body, expected);
    }

    /// Target first, actor second — the reference writes `data << target; data << source;` and
    /// both are eight bytes, so only the order tells the kicked player from the kicker.
    #[test]
    fn a_kick_notice_writes_the_target_before_the_actor() {
        // Arrange
        let expected: [u8; 21] = [
            0x12, // uint8 CHAT_PLAYER_KICKED_NOTICE
            b'L', b'F', b'G', 0x00, // the channel cstring
            0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // target
            0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // source
        ];

        // Act
        let (_, body) = with_two_guids(notify::PLAYER_KICKED, "LFG", 1, 2);

        // Assert
        assert_eq!(body, expected);
    }

    /// Two cstrings back to back, each terminated. The second is a player name, and an empty one
    /// is a lone terminator rather than an absent field.
    #[test]
    fn a_name_notice_is_two_terminated_strings() {
        // Arrange
        let expected: [u8; 12] = [
            0x0B, // uint8 CHAT_CHANNEL_OWNER_NOTICE
            b'L', b'F', b'G', 0x00, // the channel cstring
            b'T', b'h', b'r', b'a', b'l', b'l', 0x00, // the owner's name
        ];

        // Act
        let (_, body) = with_name(notify::CHANNEL_OWNER, "LFG", "Thrall");

        // Assert
        assert_eq!(body, expected);
    }

    /// An empty name is one byte, not zero — the same shape a bare `uint8(0)` would make, which
    /// is what `MakeChannelOwner` would send if `sObjectMgr` ever handed it an empty string.
    #[test]
    fn an_empty_name_is_a_single_terminator() {
        // Arrange / Act
        let (_, body) = with_name(notify::PLAYER_NOT_FOUND, "LFG", "");

        // Assert
        assert_eq!(body, vec![0x09, b'L', b'F', b'G', 0x00, 0x00]);
    }

    /// The join confirmation widens a `uint8` flag set into a `uint32` and then writes a second,
    /// always-zero word. Eight bytes of tail, not four.
    #[test]
    fn you_joined_widens_the_flag_byte_and_writes_the_split_index() {
        // Arrange: General is CHANNEL_FLAG_GENERAL | CHANNEL_FLAG_NOT_LFG = 0x18.
        let expected: [u8; 17] = [
            0x02, // uint8 CHAT_YOU_JOINED_NOTICE
            b'G', b'e', b'n', b'e', b'r', b'a', b'l', 0x00, // the channel cstring
            0x18, 0x00, 0x00, 0x00, // uint32(GetFlags()), widened from a uint8
            0x00, 0x00, 0x00, 0x00, // uint32(0), the channel split index
        ];

        // Act
        let (opcode, body) = you_joined("General", 0x18);

        // Assert
        assert_eq!(opcode, SMSG_CHANNEL_NOTIFY);
        assert_eq!(body.len(), 17, "the split index is part of the body");
        assert_eq!(body, expected);
    }

    /// Old flags then new, each one byte, after the guid. Nineteen bytes for a four-character
    /// channel — the two trailing bytes are what a length check catches if they are dropped.
    #[test]
    fn a_mode_change_ends_in_the_old_and_new_flag_bytes_in_that_order() {
        // Arrange: promoted to moderator (0x02) while already the owner (0x01).
        let expected: [u8; 15] = [
            0x0C, // uint8 CHAT_MODE_CHANGE_NOTICE
            b'L', b'F', b'G', 0x00, // the channel cstring
            0x07, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // the member's guid
            0x01, // uint8 oldflags
            0x03, // uint8 newFlags
        ];

        // Act
        let (_, body) = mode_change("LFG", 7, 0x01, 0x03);

        // Assert
        assert_eq!(body, expected);
    }

    /// Every notice shares one opcode, so the notice byte is the whole discriminator: two bodies
    /// for the same channel differ in their first byte and nowhere else.
    #[test]
    fn the_notice_byte_is_the_only_thing_separating_two_tail_less_notices() {
        // Arrange / Act
        let (banned_opcode, banned) = plain(notify::BANNED, "General");
        let (muted_opcode, muted) = plain(notify::MUTED, "General");

        // Assert
        assert_eq!(
            banned_opcode, muted_opcode,
            "one opcode for the whole family"
        );
        assert_eq!(
            banned.get(1..),
            muted.get(1..),
            "same head after the notice"
        );
        assert_ne!(banned.first(), muted.first());
        assert_eq!(banned.first(), Some(&0x13));
        assert_eq!(muted.first(), Some(&0x11));
    }

    #[test]
    fn read_channel_name_reads_a_bare_cstring() {
        assert_eq!(read_channel_name(b"General\0").expect("valid"), "General");
    }

    #[test]
    fn read_channel_name_and_second_reads_both_cstrings_in_order() {
        assert_eq!(
            read_channel_name_and_second(b"General\0hunter2\0").expect("valid"),
            ("General".to_owned(), "hunter2".to_owned())
        );
    }

    #[test]
    fn read_channel_name_and_second_allows_an_empty_second_string() {
        // upstream never guards `CheckChatChannelNameAndPassword`'s password argument against
        // being empty — an empty password is exactly how a channel with no password reads.
        assert_eq!(
            read_channel_name_and_second(b"General\0\0").expect("valid"),
            ("General".to_owned(), String::new())
        );
    }
}
