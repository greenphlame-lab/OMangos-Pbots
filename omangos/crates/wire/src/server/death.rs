//! Death and resurrection: the corpse-reclaim/resurrect-response inbound pair, the corpse-location
//! query, and the spirit healer.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `SMSG_RESURRECT_REQUEST` `0x15B` | out | `u64` caster + `u32` name length + cstring name + `u8` spirit healer + `u8` use reclaim timer |
//! | `CMSG_RESURRECT_RESPONSE` `0x15C` | in | `u64` guid + `u8` status (0 = declined) |
//! | `CMSG_RECLAIM_CORPSE` `0x1D2` | in | `u64` guid (read and never used) |
//! | `MSG_CORPSE_QUERY` `0x216` | in/out | in: empty; out: `u8` found + (`u32` shown map + `f32`×3 position + `u32` corpse's true map) **iff found** |
//! | `CMSG_SPIRIT_HEALER_ACTIVATE` `0x21C` | in | `u64` guid |
//! | `SMSG_SPIRIT_HEALER_CONFIRM` `0x222` | out | `u64` spirit healer guid (full width) |
//!
//! ## The resurrect offer's length word counts the terminator
//!
//! `data << uint32(strlen(sentName) + 1);` then `data << sentName;`, and `operator<<(char const*)`
//! writes the string **with** its terminator — so the word is the exact byte count that follows it
//! and an empty name is a length of `1` and one zero byte, never a length of `0` and nothing. A
//! reader that took the word as `strlen` would be one byte out for the rest of the packet.
//!
//! ## The corpse query's two map fields are not redundant
//!
//! `HandleCorpseQueryOpcode` writes the corpse's *true* map last (`corpsemapid`, never
//! reassigned), but writes a *shown* map first (`mapid`) that starts equal to it and is only
//! overwritten — together with the position — when the corpse sits on a different map than the
//! asker **and** that map's instance template names a ghost entrance. A corpse across an instance
//! boundary is drawn at the entrance the client can actually walk to, not at coordinates on a map
//! the client hasn't loaded.
//!
//! Both ride as the plain `uint32` the reference writes
//! (`data << int32(mapid); …; data << uint32(corpsemapid);`), not the closed, `Map.dbc`-backed enum
//! the typed crate routed them through — the same shape already on record for `wire::server::binder`
//! and, unlike that case, an id the enum could not name meant the **entire reply collapsed to
//! "corpse not found"** rather than one field defaulting.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::SendResurrectRequest` (:18892-18903);
//! classic/src/game/Entities/QueryHandler.cpp `WorldSession::HandleCorpseQueryOpcode`
//! (:242-290); classic/src/game/Entities/MiscHandler.cpp
//! `WorldSession::HandleResurrectResponseOpcode` (:636-657),
//! `WorldSession::HandleReclaimCorpseOpcode` (:603-631);
//! classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleSpiritHealerActivateOpcode`
//! (:398-414).

use std::io;

use crate::opcodes::{
    MSG_CORPSE_QUERY, SMSG_RESURRECT_REQUEST, SMSG_SPIRIT_HEALER_CONFIRM, ServerOpcode,
};
use crate::primitives::{read_u8, read_u64_le};

/// Where a queried corpse lies, resolved for the reply — `None` when the asker has no corpse to
/// find. See the module doc for why `shown_map` and `corpse_map` can differ.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CorpseLocation {
    /// The map the client should draw the corpse marker on — the true map, unless a
    /// cross-instance ghost entrance substitutes its own map and position.
    pub shown_map: u32,
    /// The position on `shown_map`.
    pub position: (f32, f32, f32),
    /// The corpse's own map, always sent verbatim in the trailing field.
    pub corpse_map: u32,
}

/// `MSG_CORPSE_QUERY` (server half) — the corpse's location, or a bare "not found" byte.
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp `WorldSession::HandleCorpseQueryOpcode`
/// (:242-290) — the `!corpse` arm writes one zero byte; the found arm writes
/// `uint8(1) + int32(mapid) + float×3 + uint32(corpsemapid)`.
#[must_use]
pub fn corpse_query_result(found: Option<CorpseLocation>) -> (ServerOpcode, Vec<u8>) {
    let Some(location) = found else {
        return (MSG_CORPSE_QUERY, vec![0]);
    };
    let mut body = Vec::with_capacity(21);
    body.push(1);
    body.extend_from_slice(&location.shown_map.to_le_bytes());
    let (x, y, z) = location.position;
    body.extend_from_slice(&x.to_le_bytes());
    body.extend_from_slice(&y.to_le_bytes());
    body.extend_from_slice(&z.to_le_bytes());
    body.extend_from_slice(&location.corpse_map.to_le_bytes());
    (MSG_CORPSE_QUERY, body)
}

/// A parsed `CMSG_RESURRECT_RESPONSE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResurrectResponse {
    /// The guid of whoever offered the resurrect.
    pub caster: u64,
    /// `0` declines; the reference tests only `status == 0`, nothing else.
    pub status: u8,
}

/// `SPELL_ATTR_EX3_NO_RES_TIMER` — the resurrecting spell's attribute that makes the rez instant.
/// The wire field is its INVERSE: the reference writes
/// `uint8(!spellInfo->HasAttribute(SPELL_ATTR_EX3_NO_RES_TIMER))`, so a spell carrying this bit
/// sends `0` for "use reclaim timer".
///
/// upstream: classic/src/game/Spells/SpellDefines.h:142 —
/// `SPELL_ATTR_EX3_NO_RES_TIMER = 0x00000010,// 4`.
pub const SPELL_ATTR_EX3_NO_RES_TIMER: u32 = 0x0000_0010;

/// Builds `SMSG_RESURRECT_REQUEST` — the "accept resurrection?" dialog.
///
/// `caster_name` is what the dialog names as the rezzer; a player caster sends an empty one and
/// the client uses the guid instead. Empty or not, the length word counts the terminator (see this
/// module's header), so an empty name is `1` and a single zero byte.
///
/// `use_reclaim_timer` is the reference's inverted attribute test, not the attribute:
/// `uint8(!spellInfo->HasAttribute(SPELL_ATTR_EX3_NO_RES_TIMER))`. Pass `false` for a spell that
/// carries [`SPELL_ATTR_EX3_NO_RES_TIMER`], which overrides the delay already sent with
/// `SMSG_CORPSE_RECLAIM_DELAY`.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendResurrectRequest` (:18894-18902) —
/// `WorldPacket data(SMSG_RESURRECT_REQUEST, (8 + 4 + strlen(sentName) + 1 + 1 + 1));
/// data << m_resurrectGuid; data << uint32(strlen(sentName) + 1); data << sentName;
/// data << uint8(isSpiritHealer);
/// data << uint8(!spellInfo->HasAttribute(SPELL_ATTR_EX3_NO_RES_TIMER));`
#[must_use]
pub fn resurrect_request(
    caster: u64,
    caster_name: &str,
    is_spirit_healer: bool,
    use_reclaim_timer: bool,
) -> (ServerOpcode, Vec<u8>) {
    let name = caster_name.as_bytes();
    let mut body = Vec::with_capacity(8 + 4 + name.len() + 1 + 1 + 1);
    body.extend_from_slice(&caster.to_le_bytes());
    body.extend_from_slice(
        &u32::try_from(name.len() + 1)
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    body.extend_from_slice(name);
    body.push(0);
    body.push(u8::from(is_spirit_healer));
    body.push(u8::from(use_reclaim_timer));
    (SMSG_RESURRECT_REQUEST, body)
}

/// Parses a `CMSG_RESURRECT_RESPONSE` body.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp
/// `WorldSession::HandleResurrectResponseOpcode` (:636-643) — `recv_data >> guid; recv_data >>
/// status;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 9 bytes it must carry.
pub fn read_resurrect_response(body: &[u8]) -> io::Result<ResurrectResponse> {
    let mut cursor = body;
    Ok(ResurrectResponse {
        caster: read_u64_le(&mut cursor)?,
        status: read_u8(&mut cursor)?,
    })
}

/// Parses a `CMSG_RECLAIM_CORPSE` body: a guid the reference reads and never uses again
/// (`GetPlayer()->GetCorpse()` resolves the corpse independently of it) — read here purely to
/// keep the frame aligned.
///
/// upstream: classic/src/game/Entities/MiscHandler.cpp `WorldSession::HandleReclaimCorpseOpcode`
/// (:603-608) — `recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_reclaim_corpse(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// `SMSG_SPIRIT_HEALER_CONFIRM` — the ghost's "return to life here?" box, naming the spirit healer
/// whose accept (`CMSG_SPIRIT_HEALER_ACTIVATE`) resurrects. The guid is the full eight bytes.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectDummy` (`case 17251`, :627-638)
/// — `WorldPacket data(SMSG_SPIRIT_HEALER_CONFIRM, 8); data << unitTarget->GetObjectGuid();`
#[must_use]
pub fn spirit_healer_confirm(healer: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_SPIRIT_HEALER_CONFIRM, healer.to_le_bytes().to_vec())
}

/// Parses a `CMSG_SPIRIT_HEALER_ACTIVATE` body: the spirit healer's guid, and nothing else.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp
/// `WorldSession::HandleSpiritHealerActivateOpcode` (:398-404) — `recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_spirit_healer_activate(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A player rez offer: the caster's full guid, a length word of `1`, the lone terminator, and
    /// the two trailing flags. Fifteen bytes, written out by hand from the reference's `<<`
    /// sequence.
    #[test]
    fn a_player_resurrect_offer_is_fifteen_bytes_with_an_empty_name() {
        // Arrange
        let expected: [u8; 15] = [
            0x2A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // m_resurrectGuid
            0x01, 0x00, 0x00, 0x00, // uint32 strlen("") + 1
            0x00, // the name's terminator
            0x00, // uint8 isSpiritHealer
            0x01, // uint8 !HasAttribute(NO_RES_TIMER)
        ];

        // Act
        let (opcode, body) = resurrect_request(0x2A, "", false, true);

        // Assert
        assert_eq!(opcode, SMSG_RESURRECT_REQUEST);
        assert_eq!(body.len(), 15, "8 + 4 + 0 + 1 + 1 + 1");
        assert_eq!(body, expected);
    }

    /// The length word counts the terminator, so it is the exact number of bytes between it and
    /// the two flags. A `strlen` reading would leave the client a byte behind for the rest.
    #[test]
    fn the_name_length_word_includes_the_terminator() {
        // Arrange / Act
        let (_, body) = resurrect_request(1, "Anduin", true, false);

        // Assert
        assert_eq!(body.get(8..12), Some(&7_u32.to_le_bytes()[..]), "6 + 1");
        assert_eq!(body.get(12..19), Some(&b"Anduin\0"[..]));
        assert_eq!(body.get(19), Some(&1), "isSpiritHealer");
        assert_eq!(body.get(20), Some(&0), "the NO_RES_TIMER spell");
        assert_eq!(body.len(), 21);
    }

    /// The two trailing flags are independent bytes in a fixed order — spirit healer first, then
    /// the reclaim timer. Both are asserted from MIXED pairs, because two equal flags cannot tell
    /// a transposition apart, and getting either wrong silently changes the dialog rather than
    /// breaking the frame.
    #[test]
    fn the_two_trailing_flags_are_separate_bytes_in_that_order() {
        // Arrange / Act: a spirit healer with an instant rez, and its opposite.
        let (_, healer) = resurrect_request(1, "", true, false);
        let (_, timed_player) = resurrect_request(1, "", false, true);

        // Assert
        assert_eq!(healer.len(), timed_player.len());
        assert_eq!(healer.get(13..), Some(&[1_u8, 0][..]), "healer, no timer");
        assert_eq!(
            timed_player.get(13..),
            Some(&[0_u8, 1][..]),
            "player, timer"
        );
    }

    /// "Not found" is a single zero byte, not the 21-byte shape with zeroed fields.
    #[test]
    fn a_missing_corpse_is_a_single_zero_byte() {
        // Arrange / Act
        let (opcode, body) = corpse_query_result(None);

        // Assert
        assert_eq!(opcode, MSG_CORPSE_QUERY);
        assert_eq!(body, vec![0]);
    }

    /// A found corpse is 21 bytes, and the two map fields land in the reference's order: the
    /// shown map first, the corpse's own map last — pinned so a transposition (an easy mistake,
    /// since both are `u32` map ids) fails immediately.
    #[test]
    fn a_found_corpse_is_shown_map_then_position_then_true_map() {
        // Arrange / Act: a corpse shown at a different map than it truly sits on (the
        // cross-instance ghost-entrance case).
        let (opcode, body) = corpse_query_result(Some(CorpseLocation {
            shown_map: 0,
            position: (-8949.95, -132.49, 83.53),
            corpse_map: 389,
        }));

        // Assert
        assert_eq!(opcode, MSG_CORPSE_QUERY);
        assert_eq!(body.len(), 21);
        assert_eq!(body.first(), Some(&1), "found");
        assert_eq!(body.get(1..5), Some(&0_u32.to_le_bytes()[..]), "shown map");
        assert_eq!(body.get(5..9), Some(&(-8949.95_f32).to_le_bytes()[..]));
        assert_eq!(body.get(9..13), Some(&(-132.49_f32).to_le_bytes()[..]));
        assert_eq!(body.get(13..17), Some(&83.53_f32.to_le_bytes()[..]));
        assert_eq!(
            body.get(17..21),
            Some(&389_u32.to_le_bytes()[..]),
            "the corpse's true map, trailing"
        );
    }

    /// An id no `Map.dbc`-backed enum would name still rides verbatim — the whole point of
    /// leaving this field a plain `u32`.
    #[test]
    fn an_unknown_map_id_is_sent_as_the_integer_it_is() {
        // Arrange / Act
        let (_, body) = corpse_query_result(Some(CorpseLocation {
            shown_map: 9_999,
            position: (0.0, 0.0, 0.0),
            corpse_map: 9_999,
        }));

        // Assert
        assert_eq!(body.get(1..5), Some(&9_999_u32.to_le_bytes()[..]));
        assert_eq!(body.get(17..21), Some(&9_999_u32.to_le_bytes()[..]));
    }

    /// `CMSG_RESURRECT_RESPONSE` is guid then a status byte.
    #[test]
    fn a_resurrect_response_reads_guid_then_status() {
        let mut body = 0xF130_0000_0001_2345_u64.to_le_bytes().to_vec();
        body.push(1);
        assert_eq!(
            read_resurrect_response(&body).expect("9 bytes parses"),
            ResurrectResponse {
                caster: 0xF130_0000_0001_2345,
                status: 1
            }
        );
    }

    /// `CMSG_RECLAIM_CORPSE`/`CMSG_SPIRIT_HEALER_ACTIVATE` are both a bare guid.
    #[test]
    fn a_bare_guid_body_parses_for_reclaim_and_spirit_healer() {
        let body = 42_u64.to_le_bytes();
        assert_eq!(read_reclaim_corpse(&body).expect("8 bytes parses"), 42);
        assert_eq!(
            read_spirit_healer_activate(&body).expect("8 bytes parses"),
            42
        );
        assert!(read_reclaim_corpse(&[0; 7]).is_err());
    }
}
