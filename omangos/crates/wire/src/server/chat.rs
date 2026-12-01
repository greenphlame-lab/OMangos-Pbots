//! `SMSG_MESSAGECHAT` and `CMSG_MESSAGECHAT` — every line of chat in both directions.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_MESSAGECHAT` `0x95` | in | `u32` type + `u32` language + a tail chosen by the type |
//! | `SMSG_MESSAGECHAT` `0x96` | out | `u8` type + `u32` language + a middle chosen by the type + `u32` length + C-string + `u8` tag |
//!
//! ## The type is a `u32` inbound and a `u8` outbound
//!
//! `recv_data >> type` reads a `uint32`; `data << uint8(msgtype)` writes a byte. The same field,
//! two widths, in the two directions — and the outbound one has to be a byte because
//! `CHAT_MSG_BATTLEGROUND_LEADER` is `0x5D` and would not otherwise fit the client's read.
//!
//! ## SAY, PARTY and YELL write the sender guid TWICE
//!
//! ```text
//! case CHAT_MSG_SAY: case CHAT_MSG_PARTY: case CHAT_MSG_YELL:
//!     data << ObjectGuid(senderGuid);
//!     data << ObjectGuid(senderGuid);
//! ```
//!
//! Not a typo in the reference and not a target guid: the same eight bytes, twice. Sending it once
//! shortens the body by eight and every field after it lands early.
//!
//! ## Five shapes, chosen by the type
//!
//! | types | middle |
//! |---|---|
//! | `MONSTER_WHISPER`, `RAID_BOSS_WHISPER`, `RAID_BOSS_EMOTE`, `MONSTER_EMOTE` | `u32` name length + name + `u64` target. **No sender guid at all.** |
//! | `SAY`, `PARTY`, `YELL` | the sender guid twice |
//! | `MONSTER_SAY`, `MONSTER_YELL` | sender + `u32` name length + name + `u64` target |
//! | `CHANNEL` | channel C-string + `u32` rank + sender |
//! | everything else | the sender guid once |
//!
//! Each length prefix counts the terminator (`strlen(x) + 1`) and the string that follows writes
//! its own, exactly as `SMSG_DEFENSE_MESSAGE` does.
//!
//! ## The inbound tail is chosen by the type too
//!
//! `CHAT_MSG_WHISPER` reads a recipient name before the message and `CHAT_MSG_CHANNEL` reads a
//! channel name; every other type reads the message alone. A type at or above `MAX_CHAT_MSG_TYPE`
//! (`0x5E`) is refused before any of that.
//!
//! upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::BuildChatPacket` (:3596-3649);
//! classic/src/game/Chat/ChatHandler.cpp `WorldSession::HandleMessagechatOpcode` (:84-700);
//! classic/src/game/Globals/SharedDefines.h `enum ChatMsg` (:1545-1583), `MAX_CHAT_MSG_TYPE`
//! (:1599).

use std::io::{self, Read};

use crate::ServerOpcode;
use crate::opcodes::SMSG_MESSAGECHAT;
use crate::primitives::read_cstring;

/// One past the highest chat type the reference accepts inbound.
/// upstream: classic/src/game/Globals/SharedDefines.h:1599 `MAX_CHAT_MSG_TYPE`.
pub const MAX_CHAT_MSG_TYPE: u32 = 0x5E;

/// `LANG_UNIVERSAL`. upstream: classic/src/game/Globals/SharedDefines.h `Language`.
pub const LANG_UNIVERSAL: u32 = 0;

/// `LANG_ADDON` — `0xFFFF_FFFF`, a value no closed enum of the modelled languages can hold, and
/// one the reference passes through untouched.
/// upstream: classic/src/game/Globals/SharedDefines.h `LANG_ADDON`.
pub const LANG_ADDON: u32 = 0xFFFF_FFFF;

/// `CHAT_MSG_SYSTEM`. upstream: SharedDefines.h:1558.
pub const CHAT_MSG_SYSTEM: u32 = 0x0A;

/// `CHAT_MSG_SAY`. upstream: SharedDefines.h:1548.
pub const CHAT_MSG_SAY: u32 = 0x00;
/// `CHAT_MSG_PARTY`. upstream: SharedDefines.h:1549.
pub const CHAT_MSG_PARTY: u32 = 0x01;
/// `CHAT_MSG_YELL`. upstream: SharedDefines.h:1553.
pub const CHAT_MSG_YELL: u32 = 0x05;
/// `CHAT_MSG_WHISPER`. upstream: SharedDefines.h:1554.
pub const CHAT_MSG_WHISPER: u32 = 0x06;
/// `CHAT_MSG_WHISPER_INFORM` — the copy of an outgoing whisper the SENDER is shown.
/// upstream: SharedDefines.h:1555.
pub const CHAT_MSG_WHISPER_INFORM: u32 = 0x07;
/// `CHAT_MSG_AFK`. upstream: SharedDefines.h:1568.
pub const CHAT_MSG_AFK: u32 = 0x14;
/// `CHAT_MSG_DND`. upstream: SharedDefines.h:1569.
pub const CHAT_MSG_DND: u32 = 0x15;
/// `CHAT_MSG_RAID`. upstream: SharedDefines.h:1550.
pub const CHAT_MSG_RAID: u32 = 0x02;
/// `CHAT_MSG_GUILD`. upstream: SharedDefines.h:1551.
pub const CHAT_MSG_GUILD: u32 = 0x03;
/// `CHAT_MSG_OFFICER`. upstream: SharedDefines.h:1552.
pub const CHAT_MSG_OFFICER: u32 = 0x04;
/// `CHAT_MSG_RAID_LEADER`. upstream: SharedDefines.h:1577.
pub const CHAT_MSG_RAID_LEADER: u32 = 0x57;
/// `CHAT_MSG_RAID_WARNING`. upstream: SharedDefines.h:1578.
pub const CHAT_MSG_RAID_WARNING: u32 = 0x58;
/// `CHAT_MSG_BATTLEGROUND`. upstream: SharedDefines.h:1581.
pub const CHAT_MSG_BATTLEGROUND: u32 = 0x5C;
/// `CHAT_MSG_BATTLEGROUND_LEADER`. upstream: SharedDefines.h:1582.
pub const CHAT_MSG_BATTLEGROUND_LEADER: u32 = 0x5D;
/// `CHAT_MSG_BG_SYSTEM_NEUTRAL`. upstream: SharedDefines.h:1574.
pub const CHAT_MSG_BG_SYSTEM_NEUTRAL: u32 = 0x52;
/// `CHAT_MSG_BG_SYSTEM_ALLIANCE` — a battleground system line addressed to the Alliance, carrying
/// the actor whose name the client substitutes for `$n`. upstream: SharedDefines.h:1575.
pub const CHAT_MSG_BG_SYSTEM_ALLIANCE: u32 = 0x53;
/// `CHAT_MSG_BG_SYSTEM_HORDE` — the Horde counterpart. upstream: SharedDefines.h:1576.
pub const CHAT_MSG_BG_SYSTEM_HORDE: u32 = 0x54;
/// `CHAT_MSG_IGNORED`. upstream: SharedDefines.h:1570.
pub const CHAT_MSG_IGNORED: u32 = 0x16;
/// `CHAT_MSG_EMOTE` — the `/e` custom emote, NOT `CHAT_MSG_TEXT_EMOTE`.
/// upstream: SharedDefines.h:1556.
pub const CHAT_MSG_EMOTE: u32 = 0x08;
/// `CHAT_MSG_MONSTER_SAY`. upstream: SharedDefines.h:1559.
pub const CHAT_MSG_MONSTER_SAY: u32 = 0x0B;
/// `CHAT_MSG_MONSTER_YELL`. upstream: SharedDefines.h:1560.
pub const CHAT_MSG_MONSTER_YELL: u32 = 0x0C;
/// `CHAT_MSG_MONSTER_EMOTE`. upstream: SharedDefines.h:1561.
pub const CHAT_MSG_MONSTER_EMOTE: u32 = 0x0D;
/// `CHAT_MSG_CHANNEL`. upstream: SharedDefines.h:1562.
pub const CHAT_MSG_CHANNEL: u32 = 0x0E;
/// `CHAT_MSG_MONSTER_WHISPER`. upstream: SharedDefines.h:1573.
pub const CHAT_MSG_MONSTER_WHISPER: u32 = 0x1A;
/// `CHAT_MSG_RAID_BOSS_WHISPER`. upstream: SharedDefines.h:1579.
pub const CHAT_MSG_RAID_BOSS_WHISPER: u32 = 0x59;
/// `CHAT_MSG_RAID_BOSS_EMOTE`. upstream: SharedDefines.h:1580.
pub const CHAT_MSG_RAID_BOSS_EMOTE: u32 = 0x5A;

/// Everything `ChatHandler::BuildChatPacket` takes, in the same defaulted-parameter shape.
///
/// The reference's own signature accepts all of these and lets its `switch` decide which reach the
/// wire; mirroring that keeps the type-to-shape mapping — a WIRE fact — on the wire side, instead
/// of asking every caller to remember, for instance, that `CHAT_MSG_SAY` writes its sender twice.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::BuildChatPacket` (:3596-3599).
#[derive(Debug, Clone, Copy, Default)]
pub struct ChatLine<'a> {
    /// A `CHAT_MSG_*` id. Written as a BYTE outbound, though the client sends it as a word.
    pub chat_type: u32,
    /// The `Language` id, a plain `u32` — `LANG_ADDON` is `0xFFFF_FFFF`, which no closed enum of
    /// the modelled languages can hold.
    pub language: u32,
    /// The line itself.
    pub message: &'a str,
    /// The `CHAT_TAG_*` byte (AFK, DND, GM).
    pub tag: u8,
    /// The speaker. Unused by the four `Named` types, which carry no sender guid at all.
    pub sender: u64,
    /// The speaker's name. Used only by the monster/boss types.
    pub sender_name: &'a str,
    /// The addressee. Used only by the monster/boss types.
    pub target: u64,
    /// The channel name. Used only by `CHAT_MSG_CHANNEL`.
    pub channel: &'a str,
    /// The speaker's rank in that channel. Used only by `CHAT_MSG_CHANNEL`.
    pub player_rank: u32,
}

/// Writes `strlen(text) + 1` and then the text as a C-string — the pair the reference uses for
/// every counted string in this packet.
fn counted_cstring(body: &mut Vec<u8>, text: &str) {
    let length = u32::try_from(text.len() + 1).unwrap_or(u32::MAX);
    body.extend_from_slice(&length.to_le_bytes());
    body.extend_from_slice(text.as_bytes());
    body.push(0);
}

/// `SMSG_MESSAGECHAT` — one line of chat, in whichever of the five shapes its type calls for.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::BuildChatPacket` (:3596-3649).
#[must_use]
pub fn message_chat(line: &ChatLine<'_>) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(64 + line.message.len());
    // A BYTE here, though the client sends the same field as a word; see the module doc.
    body.push(u8::try_from(line.chat_type).unwrap_or(u8::MAX));
    body.extend_from_slice(&line.language.to_le_bytes());

    match line.chat_type {
        // No sender guid at all: a name and the addressee.
        CHAT_MSG_MONSTER_WHISPER
        | CHAT_MSG_RAID_BOSS_WHISPER
        | CHAT_MSG_RAID_BOSS_EMOTE
        | CHAT_MSG_MONSTER_EMOTE => {
            counted_cstring(&mut body, line.sender_name);
            body.extend_from_slice(&line.target.to_le_bytes());
        }
        // The same eight bytes, TWICE. Not a target; see the module doc.
        CHAT_MSG_SAY | CHAT_MSG_PARTY | CHAT_MSG_YELL => {
            body.extend_from_slice(&line.sender.to_le_bytes());
            body.extend_from_slice(&line.sender.to_le_bytes());
        }
        CHAT_MSG_MONSTER_SAY | CHAT_MSG_MONSTER_YELL => {
            body.extend_from_slice(&line.sender.to_le_bytes());
            counted_cstring(&mut body, line.sender_name);
            body.extend_from_slice(&line.target.to_le_bytes());
        }
        // The channel name is NOT length-prefixed here, unlike every other string in the packet.
        CHAT_MSG_CHANNEL => {
            body.extend_from_slice(line.channel.as_bytes());
            body.push(0);
            body.extend_from_slice(&line.player_rank.to_le_bytes());
            body.extend_from_slice(&line.sender.to_le_bytes());
        }
        _ => body.extend_from_slice(&line.sender.to_le_bytes()),
    }

    counted_cstring(&mut body, line.message);
    body.push(line.tag);
    (SMSG_MESSAGECHAT, body)
}

/// One `SMSG_MESSAGECHAT` read back off the wire.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedChatLine {
    /// The `CHAT_MSG_*` id, as the BYTE the server wrote.
    pub chat_type: u8,
    /// The language word.
    pub language: u32,
    /// The line itself.
    pub message: String,
    /// The `CHAT_TAG_*` byte.
    pub tag: u8,
}

/// Reads a `SMSG_MESSAGECHAT` body back.
///
/// A second transcription of [`message_chat`]'s layout, walking the same five shapes — so a test
/// that reads a line this crate wrote is checking the bytes against an independent reading of the
/// C++, not against the writer that produced them.
///
/// upstream: classic/src/game/Chat/Chat.cpp `ChatHandler::BuildChatPacket` (:3596-3649).
///
/// # Errors
/// Returns the underlying I/O error if the body ends inside a field.
pub fn read_chat_line(body: &[u8]) -> io::Result<ParsedChatLine> {
    let mut cursor = body;
    let mut byte = [0_u8; 1];
    cursor.read_exact(&mut byte)?;
    let chat_type = byte[0];
    let language = read_u32(&mut cursor)?;
    let skip_guid = |r: &mut &[u8]| -> io::Result<()> {
        let mut guid = [0_u8; 8];
        r.read_exact(&mut guid)
    };
    let skip_counted = |r: &mut &[u8]| -> io::Result<()> {
        let _len = read_u32(r)?;
        read_cstring(r).map(|_| ())
    };
    match u32::from(chat_type) {
        CHAT_MSG_MONSTER_WHISPER
        | CHAT_MSG_RAID_BOSS_WHISPER
        | CHAT_MSG_RAID_BOSS_EMOTE
        | CHAT_MSG_MONSTER_EMOTE => {
            skip_counted(&mut cursor)?;
            skip_guid(&mut cursor)?;
        }
        CHAT_MSG_SAY | CHAT_MSG_PARTY | CHAT_MSG_YELL => {
            skip_guid(&mut cursor)?;
            skip_guid(&mut cursor)?;
        }
        CHAT_MSG_MONSTER_SAY | CHAT_MSG_MONSTER_YELL => {
            skip_guid(&mut cursor)?;
            skip_counted(&mut cursor)?;
            skip_guid(&mut cursor)?;
        }
        CHAT_MSG_CHANNEL => {
            let _channel = read_cstring(&mut cursor)?;
            let _rank = read_u32(&mut cursor)?;
            skip_guid(&mut cursor)?;
        }
        _ => skip_guid(&mut cursor)?,
    }
    let _len = read_u32(&mut cursor)?;
    let message = read_cstring(&mut cursor)?;
    let mut tag = [0_u8; 1];
    cursor.read_exact(&mut tag)?;
    Ok(ParsedChatLine {
        chat_type,
        language,
        message,
        tag: tag[0],
    })
}

/// What the client sent in one `CMSG_MESSAGECHAT`.
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::HandleMessagechatOpcode`
/// (:86-90 and the `switch (type)` reads).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChatRequest {
    /// A `CHAT_MSG_*` id, read as a `u32`. Unvalidated here: the reference's
    /// `type >= MAX_CHAT_MSG_TYPE` check is a policy decision, and the caller owns it.
    pub chat_type: u32,
    /// The `Language` id. `LANG_ADDON` is `0xFFFF_FFFF`.
    pub language: u32,
    /// The recipient, for `CHAT_MSG_WHISPER`. Empty for every other type.
    pub to: String,
    /// The channel, for `CHAT_MSG_CHANNEL`. Empty for every other type.
    pub channel: String,
    /// The line itself.
    pub message: String,
}

/// Parses a `CMSG_MESSAGECHAT` body.
///
/// The tail is chosen by the type: `CHAT_MSG_WHISPER` reads a recipient name first,
/// `CHAT_MSG_CHANNEL` a channel name, and everything else reads the message alone.
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp (:86-90, :175-176, :230-232, and the
/// `CHAT_MSG_CHANNEL` arm's `recv_data >> channel; recv_data >> msg;`).
///
/// # Errors
/// Returns the underlying I/O error if the body ends inside a field.
pub fn read_message_chat(mut body: &[u8]) -> io::Result<ChatRequest> {
    let chat_type = read_u32(&mut body)?;
    let language = read_u32(&mut body)?;
    let (to, channel) = match chat_type {
        CHAT_MSG_WHISPER => (read_cstring(&mut body)?, String::new()),
        CHAT_MSG_CHANNEL => (String::new(), read_cstring(&mut body)?),
        _ => (String::new(), String::new()),
    };
    Ok(ChatRequest {
        chat_type,
        language,
        to,
        channel,
        message: read_cstring(&mut body)?,
    })
}

/// A little-endian `u32`.
fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0_u8; 4];
    r.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::{
        CHAT_MSG_CHANNEL, CHAT_MSG_MONSTER_SAY, CHAT_MSG_MONSTER_WHISPER, CHAT_MSG_SAY,
        CHAT_MSG_WHISPER, ChatLine, ChatRequest, message_chat, read_message_chat,
    };

    const SENDER: u64 = 0x0000_0000_0000_00C8;
    const TARGET: u64 = 0xF130_0004_5C00_1A2B;

    /// SAY writes the sender guid TWICE — the single fact in this packet most likely to be
    /// "corrected" by someone reading the field list rather than the C++.
    ///
    /// Sending it once shortens the body by eight bytes and every field after it lands early, so
    /// the length is asserted as well as the bytes.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp (:3617-3622).
    #[test]
    fn say_writes_the_sender_guid_twice() {
        // Arrange / Act
        let (opcode, body) = message_chat(&ChatLine {
            chat_type: CHAT_MSG_SAY,
            language: 0,
            message: "hi",
            tag: 0,
            sender: SENDER,
            ..ChatLine::default()
        });

        // Assert, byte for byte.
        let mut want = vec![0_u8]; // type, as a BYTE
        want.extend_from_slice(&0_u32.to_le_bytes()); // language
        want.extend_from_slice(&SENDER.to_le_bytes());
        want.extend_from_slice(&SENDER.to_le_bytes());
        want.extend_from_slice(&3_u32.to_le_bytes()); // "hi" + NUL
        want.extend_from_slice(b"hi\0");
        want.push(0); // tag
        assert_eq!(u16::from(opcode), 0x0096, "Opcodes.h:186");
        assert_eq!(body, want);
        assert_eq!(body.len(), 1 + 4 + 8 + 8 + 4 + 3 + 1);

        // A whisper — the default shape — is the same line eight bytes shorter.
        let (_, whisper) = message_chat(&ChatLine {
            chat_type: CHAT_MSG_WHISPER,
            message: "hi",
            sender: SENDER,
            ..ChatLine::default()
        });
        assert_eq!(whisper.len(), body.len() - 8);
    }

    /// The four `Named` types carry NO sender guid, and the monster types carry one plus a name
    /// plus a target — three different middles that a single "guid then string" reading would
    /// collapse.
    ///
    /// upstream: classic/src/game/Chat/Chat.cpp (:3607-3615, :3624-3631, :3633-3638).
    #[test]
    fn the_named_and_channel_shapes_differ_in_the_middle() {
        // MONSTER_WHISPER: name, then target. No sender.
        let (_, body) = message_chat(&ChatLine {
            chat_type: CHAT_MSG_MONSTER_WHISPER,
            message: "x",
            sender: SENDER,
            sender_name: "Ragnaros",
            target: TARGET,
            ..ChatLine::default()
        });
        let mut want = vec![0x1A_u8];
        want.extend_from_slice(&0_u32.to_le_bytes());
        want.extend_from_slice(&9_u32.to_le_bytes()); // "Ragnaros" + NUL
        want.extend_from_slice(b"Ragnaros\0");
        want.extend_from_slice(&TARGET.to_le_bytes());
        want.extend_from_slice(&2_u32.to_le_bytes());
        want.extend_from_slice(b"x\0");
        want.push(0);
        assert_eq!(body, want, "the sender guid must NOT appear");

        // MONSTER_SAY: sender, name, target — the same fields plus the sender.
        let (_, body) = message_chat(&ChatLine {
            chat_type: CHAT_MSG_MONSTER_SAY,
            message: "x",
            sender: SENDER,
            sender_name: "Ragnaros",
            target: TARGET,
            ..ChatLine::default()
        });
        assert_eq!(body.get(5..13), Some(&SENDER.to_le_bytes()[..]));
        assert_eq!(body.len(), want.len() + 8);

        // CHANNEL: the channel name is NOT length-prefixed, unlike every other string here.
        let (_, body) = message_chat(&ChatLine {
            chat_type: CHAT_MSG_CHANNEL,
            message: "x",
            sender: SENDER,
            channel: "General",
            player_rank: 3,
            ..ChatLine::default()
        });
        let mut want = vec![0x0E_u8];
        want.extend_from_slice(&0_u32.to_le_bytes());
        want.extend_from_slice(b"General\0");
        want.extend_from_slice(&3_u32.to_le_bytes());
        want.extend_from_slice(&SENDER.to_le_bytes());
        want.extend_from_slice(&2_u32.to_le_bytes());
        want.extend_from_slice(b"x\0");
        want.push(0);
        assert_eq!(body, want);
    }

    /// The inbound tail is chosen by the type: a whisper carries a recipient, a channel line
    /// carries a channel, everything else carries the message alone.
    ///
    /// Reading the wrong one puts the RECIPIENT in the message and the message in nothing — a
    /// whisper that says "Thrall" to nobody.
    ///
    /// upstream: classic/src/game/Chat/ChatHandler.cpp (:86-90, :230-232, and the
    /// `CHAT_MSG_CHANNEL` arm).
    #[test]
    fn the_request_tail_follows_the_type() {
        // A plain say: type, language, message.
        let mut body = CHAT_MSG_SAY.to_le_bytes().to_vec();
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(b"hello\0");
        assert_eq!(
            read_message_chat(&body).expect("a say parses"),
            ChatRequest {
                chat_type: 0,
                language: 0,
                to: String::new(),
                channel: String::new(),
                message: "hello".to_owned(),
            },
        );

        // A whisper: the recipient comes FIRST.
        let mut body = CHAT_MSG_WHISPER.to_le_bytes().to_vec();
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(b"Thrall\0");
        body.extend_from_slice(b"hello\0");
        let parsed = read_message_chat(&body).expect("a whisper parses");
        assert_eq!(parsed.to, "Thrall");
        assert_eq!(parsed.message, "hello");

        // A channel line: the channel comes first, and lands in a DIFFERENT field.
        let mut body = CHAT_MSG_CHANNEL.to_le_bytes().to_vec();
        body.extend_from_slice(&0_u32.to_le_bytes());
        body.extend_from_slice(b"General\0");
        body.extend_from_slice(b"hello\0");
        let parsed = read_message_chat(&body).expect("a channel line parses");
        assert_eq!(parsed.channel, "General");
        assert_eq!(parsed.to, "", "a channel is not a recipient");
        assert_eq!(parsed.message, "hello");

        // `LANG_ADDON` is 0xFFFFFFFF — a value no closed enum of the modelled languages holds.
        let mut body = CHAT_MSG_SAY.to_le_bytes().to_vec();
        body.extend_from_slice(&0xFFFF_FFFF_u32.to_le_bytes());
        body.extend_from_slice(b"\0");
        assert_eq!(
            read_message_chat(&body)
                .expect("an addon line parses")
                .language,
            0xFFFF_FFFF,
        );

        // A body that ends before the message is an error, not an empty line.
        assert!(read_message_chat(&[0; 7]).is_err());
    }
}
