//! Chat + channel wire decode tests (mirrors `src/messages/chat.rs` + `src/messages/channel.rs`,
//! decision 0288 phase 1): one golden per `SMSG_MESSAGECHAT` per-type wire shape (the reader was
//! byte-correct before this decision but had zero golden coverage), `SMSG_TEXT_EMOTE`/`SMSG_EMOTE`,
//! every `SMSG_CHANNEL_NOTIFY` tail shape, `SMSG_CHANNEL_LIST`, `SMSG_CHAT_PLAYER_NOT_FOUND`,
//! `SMSG_CHAT_WRONG_FACTION`, `SMSG_NOTIFICATION`, `SMSG_PLAYED_TIME`, and `MSG_RANDOM_ROLL`'s
//! broadcast shape. Bytes
//! hand-computed from the vmangos layout (citations inline), independent of the Rust decoder — see
//! `tests/common` for the shared `hx` fixture helper.

// Vendored from benilla (github.com/samwhosung/benilla, rev d88aa932, MIT OR Apache-2.0);
// see crates/wire/FORK.md. The `expect`s are the imported suite's lint debt against this
// workspace's lint set, cleared per opcode family as Phase 2 migrates each one.
#![expect(
    clippy::pedantic,
    reason = "vendored third-party tests; lint debt burnt down per opcode family (see FORK.md)"
)]

mod common;

use common::hx;
use wire::messages::ServerPacket;
use wire::messages::{self};

/// `SMSG_MESSAGECHAT`'s five distinct wire shapes (VERIFIED vmangos `ChatHandler::BuildChatPacket`,
/// `Chat/Chat.cpp:2542-2599`): SAY/PARTY/YELL (sender guid **twice**), MONSTER_SAY/MONSTER_YELL
/// (guid + length-prefixed name + target guid), CHANNEL (cstring channel + `u32` rank + guid),
/// MONSTER_WHISPER/RAID_BOSS_WHISPER/RAID_BOSS_EMOTE/MONSTER_EMOTE (length-prefixed name + target
/// guid, no leading sender guid), and the `default:` shape (one sender guid) — SYSTEM, WHISPER,
/// EMOTE, RAID, GUILD, OFFICER, AFK, DND, IGNORED, RAID_LEADER/WARNING, BATTLEGROUND(+LEADER) all
/// fall here. Every shape ends `u32 len (incl NUL) + text + NUL`, then the trailing `u8 chatTag`
/// (`Chat/Chat.h:86-92`) this decision surfaces on [`messages::ChatMessage::chat_tag`].
#[test]
fn message_chat_decodes_every_wire_shape() {
    // SAY: guid twice, chat_tag = AFK (1) — proves the tag rides through on the "two guid" shape.
    let body = hx("0007000000887766554433221188776655443322110900000068692074686572650001");
    match messages::parse_server(messages::opcode::SMSG_MESSAGECHAT, &body)
        .expect("the fixture body parses")
    {
        ServerPacket::MessageChat(m) => {
            assert_eq!(m.chat_type, messages::CHAT_MSG_SAY);
            assert_eq!(m.language, 7);
            assert_eq!(m.sender_guid, 0x1122_3344_5566_7788);
            assert_eq!(m.sender_name, None);
            assert_eq!(m.channel, None);
            assert_eq!(m.text, "hi there");
            assert_eq!(m.chat_tag, messages::chat_tag::AFK);
        }
        _ => panic!("expected MessageChat"),
    }

    // MONSTER_SAY: guid + length-prefixed name + target guid, chat_tag = none. Body: type(0b) +
    // language(00000000) + sender guid(ddccbbaa…) + namelen(0f000000) + "Timmy the Wolf\0" +
    // target guid(66778899…) + msglen(05000000) + "Grr!\0" + chatTag(00).
    let body = hx(
        "0b00000000ddccbbaa000000000f00000054696d6d792074686520576f6c6600667788990000000005000000477272210000",
    );
    match messages::parse_server(messages::opcode::SMSG_MESSAGECHAT, &body)
        .expect("the fixture body parses")
    {
        ServerPacket::MessageChat(m) => {
            assert_eq!(m.chat_type, messages::CHAT_MSG_MONSTER_SAY);
            assert_eq!(m.sender_guid, 0xAABB_CCDD);
            // The addressee — the guid slot between the name and the message. It is the subject
            // the real client's `$`-macro expander resolves this line against (decision 0754), so
            // it has to survive the parse instead of being read and dropped.
            assert_eq!(m.target_guid, 0x9988_7766);
            assert_eq!(m.sender_name.as_deref(), Some("Timmy the Wolf"));
            assert_eq!(m.channel, None);
            assert_eq!(m.text, "Grr!");
            assert_eq!(m.chat_tag, messages::chat_tag::NONE);
        }
        _ => panic!("expected MessageChat"),
    }

    // CHANNEL: cstring channel + u32 rank + guid. Body: type(0e) + language(00000000) +
    // "General\0" + playerRank(00000000) + sender guid(3412…) + msglen(10000000) +
    // "wtb boar livers\0" + chatTag(00).
    let body = hx(
        "0e0000000047656e6572616c000000000034120000000000001000000077746220626f6172206c69766572730000",
    );
    match messages::parse_server(messages::opcode::SMSG_MESSAGECHAT, &body)
        .expect("the fixture body parses")
    {
        ServerPacket::MessageChat(m) => {
            assert_eq!(m.chat_type, messages::CHAT_MSG_CHANNEL);
            assert_eq!(m.channel.as_deref(), Some("General"));
            assert_eq!(m.sender_guid, 0x1234);
            assert_eq!(m.sender_name, None);
            assert_eq!(m.text, "wtb boar livers");
        }
        _ => panic!("expected MessageChat"),
    }

    // MONSTER_WHISPER: length-prefixed name + target guid (no leading sender guid at all). Body:
    // type(1a) + language(00000000) + namelen(0e000000) + "Innkeeper Bob\0" + target guid(55…) +
    // msglen(19000000) + "Welcome, weary traveler!\0".
    let body = hx(
        "1a000000000e000000496e6e6b656570657220426f620055000000000000001900000057656c636f6d652c2077656172792074726176656c6572210000",
    );
    match messages::parse_server(messages::opcode::SMSG_MESSAGECHAT, &body)
        .expect("the fixture body parses")
    {
        ServerPacket::MessageChat(m) => {
            assert_eq!(m.chat_type, messages::CHAT_MSG_MONSTER_WHISPER);
            assert_eq!(m.sender_guid, 0, "no leading guid on this shape");
            assert_eq!(m.target_guid, 0x55, "the whispered-at player");
            assert_eq!(m.sender_name.as_deref(), Some("Innkeeper Bob"));
            assert_eq!(m.text, "Welcome, weary traveler!");
        }
        _ => panic!("expected MessageChat"),
    }

    // default shape (SYSTEM): one sender guid (0), chat_tag = GM (3). Body: type(0a) +
    // language(00000000) + sender guid(0000000000000000) + msglen(1a000000) +
    // "This is a system message.\0" + chatTag(03).
    let body = hx(
        "0a0000000000000000000000001a0000005468697320697320612073797374656d206d6573736167652e0003",
    );
    match messages::parse_server(messages::opcode::SMSG_MESSAGECHAT, &body)
        .expect("the fixture body parses")
    {
        ServerPacket::MessageChat(m) => {
            assert_eq!(m.chat_type, messages::CHAT_MSG_SYSTEM);
            assert_eq!(m.sender_guid, 0);
            assert_eq!(m.text, "This is a system message.");
            assert_eq!(m.chat_tag, messages::chat_tag::GM);
        }
        _ => panic!("expected MessageChat"),
    }
}

/// `SMSG_CHANNEL_LIST` (VERIFIED vmangos `Channel::List`, `Chat/Channel.cpp:513-556`): cstring
/// channel + `u8` flags + `u32` count + that many `(u64 guid, u8 memberFlags)` rows.
#[test]
fn channel_list_decodes_roster() {
    let body = hx("47656e6572616c001802000000011000000000000001021000000000000000");
    match messages::parse_server(messages::opcode::SMSG_CHANNEL_LIST, &body)
        .expect("the fixture body parses")
    {
        ServerPacket::ChannelList {
            channel,
            flags,
            members,
        } => {
            assert_eq!(channel, "General");
            assert_eq!(flags, 0x18);
            assert_eq!(members, vec![(0x1001, 0x01), (0x1002, 0x00)]);
        }
        _ => panic!("expected ChannelList"),
    }
}

/// The `$`-macro gate is a byte-level fact, not a design choice — pin it.
///
/// **The reference has TWO gates, and we want the WIRE one** (decision 0759 corrects 0754). The
/// `SMSG_MESSAGECHAT` parser `0x49d560` routes `0x0B 0x0C 0x0D 0x1A 0x5A` into the expanding branch
/// at `0x49da3d` (`0x49d5e4-0x49d606`) and `0x52 0x53 0x54` into the one at `0x49d961` — **eight**.
/// The seven-value chain at `0x49cf36-0x49cf5d` is the *pending-chat re-expansion* gate and omits
/// `0x5A`; 0754 cited that one by mistake, leaving boss emotes unexpanded.
///
/// Three plausible-and-wrong edits this guards against: dropping `RAID_BOSS_EMOTE` (0x5A) because
/// the other gate omits it, adding `RAID_BOSS_WHISPER` (0x59) because it looks like its sibling, and
/// dropping the BG_SYSTEM trio (0x52-0x54) because they look like plain system lines. Player chat is
/// never expanded.
#[test]
fn the_macro_expanded_chat_types_are_the_reference_wire_gate() {
    let mut got = messages::MACRO_EXPANDED_TYPES;
    got.sort_unstable();
    assert_eq!(got, [0x0B, 0x0C, 0x0D, 0x1A, 0x52, 0x53, 0x54, 0x5A]);
    // 0x59 RAID_BOSS_WHISPER takes its own branch (`0x49d610`), never expands, and is remapped to a
    // plain whisper — it must never creep in alongside 0x5A.
    for t in [
        messages::CHAT_MSG_SAY,
        messages::CHAT_MSG_YELL,
        messages::CHAT_MSG_WHISPER,
        messages::CHAT_MSG_GUILD,
        messages::CHAT_MSG_CHANNEL,
        messages::CHAT_MSG_SYSTEM,
        messages::CHAT_MSG_RAID_BOSS_WHISPER,
    ] {
        assert!(
            !messages::MACRO_EXPANDED_TYPES.contains(&t),
            "type {t:#04x} must reach the frame verbatim"
        );
    }
}

/// **Addon chat is ordinary chat with a sentinel language** (decision 1029, B215). 1.12.1 has no
/// addon opcode and no addon `ChatMsg` type: a hunter addon's version ping reaches the client as a
/// `CHAT_MSG_PARTY` like any other, and only `language == LANG_ADDON` (`0xFFFFFFFF`) separates it
/// from someone talking. Miss that field and it renders — which is exactly what printed
/// `[Party] [Soreen]: Quiver VERSION:3.1.4` in a mixed-client party.
///
/// The bytes below are the shape `addon_chat_probe` observed coming back off the **live** vmangos
/// on both lanes it tested (`cargo run -p benilla-protocol --example addon_chat_probe`): the
/// reported PARTY lane and the CHANNEL lane. Note what the payload is — `prefix`, a TAB, then the
/// addon's own encoding — and that the server passes it through untouched (addon chat skips
/// `SanitizeChatMessage` entirely, vmangos `Handlers/ChatHandler.cpp:49`).
#[test]
fn addon_chat_is_an_ordinary_type_with_the_sentinel_language() {
    // PARTY (the reported case): the two-guid shape, language 0xFFFFFFFF, "Quiver\tVERSION:3.1.4".
    let body = hx(
        "01ffffffff21000000000000002100000000000000150000005175697665720956455253494f4e3a332e312e340000",
    );
    match messages::parse_server(messages::opcode::SMSG_MESSAGECHAT, &body)
        .expect("the fixture body parses")
    {
        ServerPacket::MessageChat(m) => {
            assert_eq!(
                m.chat_type,
                messages::CHAT_MSG_PARTY,
                "no addon-only type byte"
            );
            assert_eq!(m.language, messages::LANGUAGE_ADDON);
            assert_eq!(m.text, "Quiver\tVERSION:3.1.4");
            assert!(m.is_addon());
        }
        _ => panic!("expected MessageChat"),
    }
    // The control, same lane, same shape: speech must not be caught by a language-keyed gate. The
    // live server hands party speech back as LANG_UNIVERSAL (0) — `HandleChatMessageOpcode`
    // rewrites the tongue for GMs and for two-side-enabled lanes, and the one language it never
    // rewrites is LANG_ADDON (the whole normalisation block sits in that `if`'s `else`).
    let body = hx(
        "01000000002100000000000000210000000000000013000000706172747920636f6e74726f6c206c696e650000",
    );
    match messages::parse_server(messages::opcode::SMSG_MESSAGECHAT, &body)
        .expect("the fixture body parses")
    {
        ServerPacket::MessageChat(m) => {
            assert_eq!(m.chat_type, messages::CHAT_MSG_PARTY);
            assert_eq!(m.text, "party control line");
            assert!(!m.is_addon(), "speech must survive the addon gate");
        }
        _ => panic!("expected MessageChat"),
    }
    // Every tongue a character can actually speak is speech, sentinel or not — the gate is an
    // equality test against 0xFFFFFFFF, never a range or a "not a known language" test.
    for lang in [0, 1, 2, 3, 6, 7, 8, 9, 10, 11, 12, 13, 14, 33] {
        let m = messages::ChatMessage {
            chat_type: messages::CHAT_MSG_PARTY,
            language: lang,
            sender_guid: 0x21,
            target_guid: 0x21,
            sender_name: None,
            channel: None,
            text: "hello".into(),
            chat_tag: 0,
        };
        assert!(
            !m.is_addon(),
            "language {lang} is a tongue, not the sentinel"
        );
    }
}
