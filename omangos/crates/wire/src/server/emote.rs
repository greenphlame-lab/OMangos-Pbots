//! `/`-emotes: the one the player typed, and the line everyone nearby is shown.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_TEXT_EMOTE` `0x104` | in | `u32` emote + `u32` emote number + `u64` target guid |
//! | `SMSG_TEXT_EMOTE` `0x105` | out | `u64` sender + `u32` emote + `u32` emote number + `u32` name length + that many bytes of target name |
//! | `SMSG_EMOTE` `0x103` | out | `u32` emote + `u64` guid |
//! | `SMSG_MOUNTSPECIAL_ANIM` `0x172` | out | `u64` guid |
//!
//! ## `SMSG_EMOTE` and `SMSG_TEXT_EMOTE` put their guid at opposite ends
//!
//! `Unit::HandleEmoteCommand` writes `uint32(emote_id)` and THEN `GetObjectGuid()`;
//! `HandleTextEmoteOpcode`'s reply writes the sender's guid first. Two adjacent opcodes, both
//! carrying a guid and an emote, in opposite orders — which is exactly where a copy-paste
//! produces a well-formed packet that animates the wrong thing.
//!
//! ## Thirteen emotes did not work
//!
//! The emote id is a plain `uint32` on the wire, and the reference validates it against
//! **`EmotesText.dbc`** — `EmotesTextEntry const* em = sEmotesTextStore.LookupEntry(textEmote);
//! if (!em) return;`. The valid set is therefore whatever that file contains, which is exactly the
//! sort of open, data-driven field a closed Rust enum cannot model.
//!
//! The typed crate models it as `TextEmote`, and its enum is **short by thirteen** of the ids
//! `SharedDefines.h` names:
//!
//! ```text
//! 365 SERIOUS   366 MOUNTSPECIAL  367 GOODLUCK  368 BLAME    369 BLANK
//! 370 BRANDISH  371 BREATH        372 DISAGREE  373 DOUBT    374 EMBARRASS
//! 375 ENCOURAGE 376 ENEMY         377 EYEBROW
//! ```
//!
//! Both halves of the round trip were blocked, so these emotes did nothing at all:
//!
//! - inbound, the frame could not be decoded, so `CMSG_TEXT_EMOTE` was dropped before dispatch;
//! - outbound, the broadcast bailed on `let Ok(text_emote) = TextEmote::try_from(..) else
//!   { return; }`.
//!
//! `/goodluck`, `/mountspecial`, `/eyebrow`, `/serious` and nine others were silently inert. The id
//! is a `u32` here, and `world-core` validates it the way the reference does — against the DBC.
//!
//! ## The name tail
//!
//! `namlen` is `strlen(name) + 1` — it counts the terminator — and exactly `namlen` bytes follow.
//! With no target the reference still writes `namlen = 1` and a single `0x00`, so the tail is never
//! absent, only empty. upstream: `MaNGOS::EmoteChatBuilder::operator()`.

use std::io;

use crate::opcodes::{SMSG_EMOTE, SMSG_MOUNTSPECIAL_ANIM};
use crate::opcodes::{SMSG_TEXT_EMOTE, ServerOpcode};
use crate::primitives::{read_u32_le, read_u64_le};

/// `SMSG_EMOTE` — a unit played a one-shot animation.
///
/// Emote FIRST, guid second — the reverse of [`text_emote`]'s order; see the module doc.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::HandleEmoteCommand` (:2313-2316).
#[must_use]
pub fn emote(emote_id: u32, unit: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&emote_id.to_le_bytes());
    body.extend_from_slice(&unit.to_le_bytes());
    (SMSG_EMOTE, body)
}

/// `SMSG_MOUNTSPECIAL_ANIM` — the mount's special animation, played for everyone nearby.
///
/// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
/// `WorldSession::HandleMountSpecialAnimOpcode` (:522-525).
#[must_use]
pub fn mount_special_anim(unit: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_MOUNTSPECIAL_ANIM, unit.to_le_bytes().to_vec())
}

/// `SMSG_TEXT_EMOTE` — the emote line shown to everyone within hearing range.
///
/// `text_emote` is the raw `EmotesText.dbc` id; `emote_num` is the client's variation index, which
/// the reference echoes without inspecting. `target_name` is the name of the emote's target, or
/// empty when there is none.
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp `MaNGOS::EmoteChatBuilder::operator()`
/// (:728-739) — `data << ObjectGuid; data << uint32(i_text_emote); data << uint32(i_emote_num);
/// data << uint32(namlen);` then the name, or `uint8(0x00)`.
#[must_use]
pub fn text_emote(
    sender: u64,
    text_emote: u32,
    emote_num: u32,
    target_name: &str,
) -> (ServerOpcode, Vec<u8>) {
    let name = target_name.as_bytes();
    // `namlen = (nam ? strlen(nam) : 0) + 1` — the terminator is counted, and the same number of
    // bytes always follows, so an absent target is an empty string rather than a missing field.
    let namlen = u32::try_from(name.len().saturating_add(1)).unwrap_or(u32::MAX);
    let mut body = Vec::with_capacity(20 + name.len() + 1);
    body.extend_from_slice(&sender.to_le_bytes());
    body.extend_from_slice(&text_emote.to_le_bytes());
    body.extend_from_slice(&emote_num.to_le_bytes());
    body.extend_from_slice(&namlen.to_le_bytes());
    body.extend_from_slice(name);
    body.push(0);
    (SMSG_TEXT_EMOTE, body)
}

/// A parsed `CMSG_TEXT_EMOTE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextEmoteRequest {
    /// The `EmotesText.dbc` id the client typed. **Unvalidated here** — the reference looks it up
    /// in the DBC and ignores the packet if it is not there, which is `world-core`'s job.
    pub text_emote: u32,
    /// The client's variation index, echoed back untouched.
    pub emote_num: u32,
    /// The unit the emote was aimed at, or an empty guid.
    pub target: u64,
}

/// Parses a `CMSG_TEXT_EMOTE` body.
///
/// upstream: classic/src/game/Chat/ChatHandler.cpp `WorldSession::HandleTextEmoteOpcode` —
/// `recv_data >> textEmote; recv_data >> emoteNum; recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 16 bytes it must carry.
pub fn read_text_emote(body: &[u8]) -> io::Result<TextEmoteRequest> {
    let mut cursor = body;
    Ok(TextEmoteRequest {
        text_emote: read_u32_le(&mut cursor)?,
        emote_num: read_u32_le(&mut cursor)?,
        target: read_u64_le(&mut cursor)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole reason this family moved: an id the typed crate's enum did not name rides through
    /// untouched, in both directions.
    ///
    /// RED BEFORE THE FIX: `/goodluck` (367) could not be decoded inbound, and the outbound
    /// broadcast bailed on `TextEmote::try_from`. Thirteen ids behaved this way, so those emotes
    /// did nothing at all.
    #[test]
    fn the_thirteen_emotes_the_typed_enum_lacked_now_round_trip() {
        for (id, name) in [
            (365_u32, "SERIOUS"),
            (366, "MOUNTSPECIAL"),
            (367, "GOODLUCK"),
            (368, "BLAME"),
            (369, "BLANK"),
            (370, "BRANDISH"),
            (371, "BREATH"),
            (372, "DISAGREE"),
            (373, "DOUBT"),
            (374, "EMBARRASS"),
            (375, "ENCOURAGE"),
            (376, "ENEMY"),
            (377, "EYEBROW"),
        ] {
            // Arrange: the body a client sends for this emote, aimed at nobody.
            let mut inbound = id.to_le_bytes().to_vec();
            inbound.extend_from_slice(&0_u32.to_le_bytes());
            inbound.extend_from_slice(&0_u64.to_le_bytes());

            // Act
            let request = read_text_emote(&inbound)
                .unwrap_or_else(|err| panic!("TEXTEMOTE_{name} ({id}) must decode: {err}"));
            let (_, outbound) = text_emote(0x2A, request.text_emote, request.emote_num, "");

            // Assert: the id survives both halves as itself.
            assert_eq!(request.text_emote, id, "TEXTEMOTE_{name}");
            assert_eq!(
                outbound.get(8..12),
                Some(&id.to_le_bytes()[..]),
                "TEXTEMOTE_{name} must reach the broadcast"
            );
        }
    }

    /// The broadcast body, field by field against the reference's `<<` sequence, with a target.
    #[test]
    fn the_broadcast_is_guid_emote_num_namlen_then_the_name() {
        // Arrange / Act: /wave at "Thrall".
        let (opcode, body) = text_emote(0xF130_0000_0001_2345, 4, 0, "Thrall");

        // Assert
        assert_eq!(opcode, SMSG_TEXT_EMOTE);
        assert_eq!(
            body.get(0..8),
            Some(&0xF130_0000_0001_2345_u64.to_le_bytes()[..])
        );
        assert_eq!(body.get(8..12), Some(&4_u32.to_le_bytes()[..]));
        assert_eq!(body.get(12..16), Some(&0_u32.to_le_bytes()[..]));
        assert_eq!(
            body.get(16..20),
            Some(&7_u32.to_le_bytes()[..]),
            "namlen counts the terminator: strlen(\"Thrall\") + 1",
        );
        assert_eq!(body.get(20..), Some(&b"Thrall\0"[..]));
        assert_eq!(body.len(), 27, "20 + namlen");
    }

    /// With no target the reference still writes `namlen = 1` and one `0x00`. The tail is empty,
    /// never absent — a body that stopped after `namlen` would desync the client.
    #[test]
    fn an_untargeted_emote_still_carries_a_one_byte_name() {
        // Arrange / Act
        let (_, body) = text_emote(1, 367, 0, "");

        // Assert
        assert_eq!(body.get(16..20), Some(&1_u32.to_le_bytes()[..]));
        assert_eq!(body.get(20..), Some(&[0_u8][..]));
        assert_eq!(body.len(), 21);
    }

    /// `SMSG_EMOTE` leads with the emote and `SMSG_TEXT_EMOTE` leads with the guid.
    ///
    /// Both carry a guid and an emote id; only the order and the opcode separate them, so a
    /// copy-paste between the two produces a well-formed packet that animates the wrong thing.
    /// Numbers from `Opcodes.h:297` and `:408`.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::HandleEmoteCommand` (:2313-2315),
    /// classic/src/game/MotionGenerators/MovementHandler.cpp (:522-523)
    #[test]
    fn the_animation_notices_lead_with_the_emote_and_the_guid_respectively() {
        // Arrange / Act
        const UNIT: u64 = 0xF130_0004_5C00_1A2B;
        let (emote_opcode, emoted) = emote(11, UNIT); // ONESHOT_WAVE
        let (mount_opcode, mounted) = mount_special_anim(UNIT);

        // Assert
        assert_eq!(u16::from(emote_opcode), 0x0103, "Opcodes.h:297");
        assert_eq!(u16::from(mount_opcode), 0x0172, "Opcodes.h:408");

        assert_eq!(
            emoted,
            vec![11, 0, 0, 0, 0x2B, 0x1A, 0x00, 0x5C, 0x04, 0x00, 0x30, 0xF1],
            "the emote id is the FIRST four bytes",
        );
        assert_eq!(
            mounted,
            vec![0x2B, 0x1A, 0x00, 0x5C, 0x04, 0x00, 0x30, 0xF1]
        );

        // The outbound text emote puts the same guid first, which is the whole point.
        let (_, spoken) = text_emote(UNIT, 11, 0, "");
        assert_eq!(spoken.get(..8), Some(&UNIT.to_le_bytes()[..]));
        assert_ne!(emoted.get(..8), Some(&UNIT.to_le_bytes()[..]));
    }

    /// The inbound field order is emote, emote number, guid — the guid LAST, unlike almost every other
    /// client packet, which leads with it. Getting this wrong reads the emote id out of the guid.
    #[test]
    fn the_request_puts_the_target_guid_last() {
        // Arrange
        let mut body = 367_u32.to_le_bytes().to_vec();
        body.extend_from_slice(&2_u32.to_le_bytes());
        body.extend_from_slice(&0xDEAD_BEEF_u64.to_le_bytes());

        // Act / Assert
        assert_eq!(
            read_text_emote(&body).expect("16 bytes is a complete request"),
            TextEmoteRequest {
                text_emote: 367,
                emote_num: 2,
                target: 0xDEAD_BEEF,
            }
        );
    }

    /// A short body is an error rather than a zeroed request, which would emote at nobody.
    #[test]
    fn a_truncated_request_is_refused() {
        assert!(read_text_emote(&[0; 15]).is_err(), "15 bytes is one short");
    }
}
