//! Gameobject use and the animations it plays: doors, chests, goobers, and the fishing bobber's
//! two outcomes.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_GAMEOBJECT_QUERY` `0x05E` | in  | `u32` entry + `u64` guid |
//! | `SMSG_GAMEOBJECT_QUERY_RESPONSE` `0x05F` | out | entry + type + display + four names + icon + 24 words |
//! | `CMSG_GAMEOBJ_USE` `0x0B1` | in  | `u64` guid |
//! | `SMSG_GAMEOBJECT_CUSTOM_ANIM` `0x0B3` | out | `u64` guid + `u32` anim id |
//! | `SMSG_FISH_NOT_HOOKED` `0x1C8` | out | **empty** |
//! | `SMSG_FISH_ESCAPED` `0x1C9` | out | **empty** |
//! | `SMSG_GAMEOBJECT_PAGETEXT` `0x1DF` | out | `u64` guid |
//! | `SMSG_GAMEOBJECT_DESPAWN_ANIM` `0x215` | out | `u64` guid |
//!
//! ## The query answers a MISS as loudly as a hit
//!
//! An entry the server has no template for is answered with `uint32(entryID | 0x80000000)` and
//! nothing else — four bytes, the high bit set. That is an answer, not a silence: a client left
//! unanswered shows its placeholder forever. The two shapes share an opcode, so the high bit is
//! the only thing distinguishing them.
//!
//! ## Four name slots, and three of them are always empty
//!
//! `data << Name; data << uint8(0) << uint8(0) << uint8(0);` — name2, name3 and name4 are written
//! as bare NUL bytes rather than omitted, then the icon name follows as a real string. A builder
//! that dropped the three padding bytes would slide the icon name and all 24 data words forward.
//!
//! ## `data.append(info->raw.data, 24)` is 24 WORDS, not 24 bytes
//!
//! `raw.data` is `uint32 data[24]`, and `ByteBuffer::append(T const*, size_t)` takes an ELEMENT
//! count — so the tail is 96 bytes. Reading it as a byte count would truncate the packet to a
//! quarter of its data block.
//!
//! ## The two fishing replies are empty AND distinct
//!
//! `WorldPacket data(SMSG_FISH_NOT_HOOKED, 0)` and `WorldPacket data(SMSG_FISH_ESCAPED, 0)`: zero
//! bytes each, so the opcode is the entire message. They are not interchangeable —
//! `GameObject::Use`'s `GAMEOBJECT_TYPE_FISHINGNODE` case sends ESCAPED when a fish was on the
//! line and got away, and `NOT_HOOKED` when there was never one. The client renders different
//! text.
//!
//! ## Every guid here is a full guid
//!
//! `data << ObjectGuid(guid)` is `uint64(guid.GetRawValue())` — eight bytes, no packed-guid mask
//! byte anywhere in this family.

use std::io;

use crate::opcodes::{
    SMSG_FISH_ESCAPED, SMSG_FISH_NOT_HOOKED, SMSG_GAMEOBJECT_CUSTOM_ANIM,
    SMSG_GAMEOBJECT_DESPAWN_ANIM, SMSG_GAMEOBJECT_PAGETEXT, SMSG_GAMEOBJECT_QUERY_RESPONSE,
    SMSG_GAMEOBJECT_SPAWN_ANIM, ServerOpcode,
};
use crate::primitives::{read_u32_le, read_u64_le};

/// `SMSG_FISH_NOT_HOOKED` — the bobber was reeled in with nothing on the line. **No body.**
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (:1827-1828) and
/// `GameObject::Update` (:396-397) — `WorldPacket data(SMSG_FISH_NOT_HOOKED, 0);`
#[must_use]
pub fn fish_not_hooked() -> (ServerOpcode, Vec<u8>) {
    (SMSG_FISH_NOT_HOOKED, Vec::new())
}

/// `SMSG_FISH_ESCAPED` — a fish WAS on the line and got away. **No body**, and a different message
/// from [`fish_not_hooked`]: the client's text differs.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (:1816-1817) —
/// `WorldPacket data(SMSG_FISH_ESCAPED, 0);`
#[must_use]
pub fn fish_escaped() -> (ServerOpcode, Vec<u8>) {
    (SMSG_FISH_ESCAPED, Vec::new())
}

/// `SMSG_GAMEOBJECT_SPAWN_ANIM` — play a just-summoned object's spawn animation. One full guid,
/// broadcast to everyone who can see the summoner.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonObject` (:4783-4785) —
/// `WorldPacket data(SMSG_GAMEOBJECT_SPAWN_ANIM_OBSOLETE, 8); data << ObjectGuid(...);
/// m_caster->SendMessageToSet(data, true);`
#[must_use]
pub fn spawn_anim(object: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_GAMEOBJECT_SPAWN_ANIM, object.to_le_bytes().to_vec())
}

/// `SMSG_GAMEOBJECT_DESPAWN_ANIM` — play the object's despawn animation. One full guid, broadcast
/// to everyone who can see it.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::SendGameObjectDespawnAnim`
/// (:1950-1952) — `WorldPacket data(SMSG_GAMEOBJECT_DESPAWN_ANIM, 8); data << ObjectGuid(guid);`
#[must_use]
pub fn despawn_anim(object: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_GAMEOBJECT_DESPAWN_ANIM, object.to_le_bytes().to_vec())
}

/// `SMSG_GAMEOBJECT_PAGETEXT` — this goober carries page text. The body names only the OBJECT; the
/// client answers with its own page-text query, so no page id travels here.
///
/// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use` (:1670-1672) —
/// `WorldPacket data(SMSG_GAMEOBJECT_PAGETEXT, 8); data << ObjectGuid(GetObjectGuid());`
#[must_use]
pub fn page_text(object: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_GAMEOBJECT_PAGETEXT, object.to_le_bytes().to_vec())
}

/// `SMSG_GAMEOBJECT_CUSTOM_ANIM` — play animation `anim_id` on the object, for everyone nearby.
///
/// `anim_id` is a plain `uint32` and upstream defaults it to `0`, which is a real animation index
/// and not "none".
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::SendGameObjectCustomAnim`
/// (:1955-1960) — `data << ObjectGuid(guid); data << uint32(animId);`
#[must_use]
pub fn custom_anim(object: u64, anim_id: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&object.to_le_bytes());
    body.extend_from_slice(&anim_id.to_le_bytes());
    (SMSG_GAMEOBJECT_CUSTOM_ANIM, body)
}

/// Parses a `CMSG_GAMEOBJ_USE` body: the object's guid.
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleGameObjectUseOpcode`
/// (:255-257) — `ObjectGuid guid; recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_gameobject_use(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// Parses a `CMSG_GAMEOBJECT_QUERY` body: `(entry, guid)`.
///
/// **The entry comes first, then a guid the reference reads and never uses.** Skipping that guid
/// costs nothing today — it is the last field — but the reference consumes it, so this does too,
/// and the request is refused rather than half-read if it is missing.
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp
/// `WorldSession::HandleGameObjectQueryOpcode` (:198-201) — `uint32 entryID; recv_data >> entryID;
/// ObjectGuid guid; recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the twelve bytes it must carry.
pub fn read_gameobject_query(body: &[u8]) -> io::Result<(u32, u64)> {
    let mut cursor = body;
    let entry = read_u32_le(&mut cursor)?;
    let object = read_u64_le(&mut cursor)?;
    Ok((entry, object))
}

/// The number of `uint32` data words a gameobject template carries.
/// upstream: classic/src/game/Globals/ObjectMgr.h `GameObjectInfo::raw.data[24]`.
pub const GAMEOBJECT_DATA_WORDS: usize = 24;

/// `SMSG_GAMEOBJECT_QUERY_RESPONSE` for a template the server has.
///
/// `name2`, `name3` and `name4` have no counterpart in any 1.12 template and are written as empty
/// strings; `icon_name` is a real field the reference reads from `GameObjectInfo::IconName`.
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp `WorldSession::HandleGameObjectQueryOpcode`
/// (:220-228).
#[must_use]
pub fn gameobject_query_response(
    entry: u32,
    go_type: u32,
    display_id: u32,
    name: &str,
    icon_name: &str,
    data: &[u32; GAMEOBJECT_DATA_WORDS],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12 + name.len() + 5 + icon_name.len() + 4 * data.len());
    body.extend_from_slice(&entry.to_le_bytes());
    body.extend_from_slice(&go_type.to_le_bytes());
    body.extend_from_slice(&display_id.to_le_bytes());
    body.extend_from_slice(name.as_bytes());
    body.push(0);
    body.extend_from_slice(&[0, 0, 0]); // name2, name3, name4 — always empty, never omitted
    body.extend_from_slice(icon_name.as_bytes());
    body.push(0);
    for word in data {
        body.extend_from_slice(&word.to_le_bytes());
    }
    (SMSG_GAMEOBJECT_QUERY_RESPONSE, body)
}

/// `SMSG_GAMEOBJECT_QUERY_RESPONSE` for an entry the server does not know: the entry with its high
/// bit set, and nothing else.
///
/// upstream: classic/src/game/Entities/QueryHandler.cpp (:235-236) —
/// `WorldPacket data(SMSG_GAMEOBJECT_QUERY_RESPONSE, 4); data << uint32(entryID | 0x80000000);`
#[must_use]
pub fn gameobject_query_unknown(entry: u32) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_GAMEOBJECT_QUERY_RESPONSE,
        (entry | 0x8000_0000).to_le_bytes().to_vec(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The response's shape, field by field, with the three empty name slots between the real name
    /// and the icon.
    ///
    /// Expected bytes written from `HandleGameObjectQueryOpcode` (:221-227), not from this
    /// builder. Dropping the padding NULs slides the icon name and all 24 data words forward,
    /// which stays a well-formed frame.
    #[test]
    fn the_response_writes_three_empty_names_between_the_name_and_the_icon() {
        let data = [0_u32; GAMEOBJECT_DATA_WORDS];
        let (opcode, body) = gameobject_query_response(1618, 3, 259, "Chest", "Attack", &data);

        assert_eq!(u16::from(opcode), 0x005F);
        let mut want = 1618_u32.to_le_bytes().to_vec();
        want.extend_from_slice(&3_u32.to_le_bytes());
        want.extend_from_slice(&259_u32.to_le_bytes());
        want.extend_from_slice(b"Chest\0");
        want.extend_from_slice(&[0, 0, 0]); // name2, name3, name4
        want.extend_from_slice(b"Attack\0");
        want.extend_from_slice(&[0_u8; 4 * GAMEOBJECT_DATA_WORDS]);
        assert_eq!(body, want);
    }

    /// The data block is 24 WORDS — 96 bytes — because `append(raw.data, 24)` takes an element
    /// count, not a byte count.
    ///
    /// upstream: classic/src/game/Entities/QueryHandler.cpp (:227).
    #[test]
    fn the_data_block_is_ninety_six_bytes() {
        let mut data = [0_u32; GAMEOBJECT_DATA_WORDS];
        data[0] = 0x1122_3344;
        data[23] = 0x5566_7788;
        let (_, body) = gameobject_query_response(1, 0, 0, "", "", &data);

        let tail = body.len() - 4 * GAMEOBJECT_DATA_WORDS;
        assert_eq!(body.len() - tail, 96, "24 words, not 24 bytes");
        assert_eq!(
            body.get(tail..tail + 4),
            Some(&0x1122_3344_u32.to_le_bytes()[..])
        );
        assert_eq!(
            body.get(body.len() - 4..),
            Some(&0x5566_7788_u32.to_le_bytes()[..])
        );
    }

    /// An unknown entry is ANSWERED — four bytes with the high bit set, sharing the opcode with
    /// the full response.
    ///
    /// upstream: classic/src/game/Entities/QueryHandler.cpp (:235-236).
    #[test]
    fn an_unknown_entry_is_answered_with_its_high_bit_set() {
        let (opcode, body) = gameobject_query_unknown(1618);
        assert_eq!(u16::from(opcode), 0x005F);
        assert_eq!(body, 0x8000_0652_u32.to_le_bytes().to_vec());
        assert_eq!(body.len(), 4, "a miss is four bytes and no more");
    }

    /// Both fishing replies are ZERO bytes, and they are different packets. A test that only
    /// checked "empty body" would pass with the two opcodes swapped, so the opcodes are asserted
    /// against each other.
    #[test]
    fn the_two_fishing_replies_are_empty_and_not_interchangeable() {
        // Arrange / Act
        let (not_hooked_opcode, not_hooked) = fish_not_hooked();
        let (escaped_opcode, escaped) = fish_escaped();

        // Assert
        assert!(not_hooked.is_empty());
        assert!(escaped.is_empty());
        assert_eq!(not_hooked_opcode, SMSG_FISH_NOT_HOOKED);
        assert_eq!(escaped_opcode, SMSG_FISH_ESCAPED);
        assert_ne!(not_hooked_opcode, escaped_opcode);
    }

    /// The bare-guid notices: eight bytes each, unpacked, under different opcodes. A PACKED
    /// guid would be two bytes here and the client would read past the frame.
    #[test]
    fn the_bare_guid_notices_are_eight_unpacked_bytes() {
        // Arrange / Act
        let guid = 0xF110_0000_0000_002A_u64;
        let (despawn_opcode, despawn) = despawn_anim(guid);
        let (page_opcode, page) = page_text(guid);
        let (spawn_opcode, spawn) = spawn_anim(guid);

        // Assert
        assert_eq!(despawn, guid.to_le_bytes().to_vec());
        assert_eq!(
            spawn, despawn,
            "the spawn animation carries the same bare guid"
        );
        assert_eq!(spawn_opcode, SMSG_GAMEOBJECT_SPAWN_ANIM);
        assert_eq!(u16::from(spawn_opcode), 0x0214, "Opcodes.h:570");
        assert_eq!(despawn, page, "the same body…");
        assert_ne!(despawn_opcode, page_opcode, "…under different opcodes");
        assert_eq!(despawn.len(), 8);
        assert_eq!(despawn_opcode, SMSG_GAMEOBJECT_DESPAWN_ANIM);
        assert_eq!(page_opcode, SMSG_GAMEOBJECT_PAGETEXT);
    }

    /// The custom animation is a full guid then the animation word — twelve bytes, matching the
    /// reference's `8 + 4` reservation. Animation `0` is a real index, so it is asserted rather
    /// than treated as an absent field.
    #[test]
    fn the_custom_animation_is_a_full_guid_then_the_anim_word() {
        // Arrange / Act
        let (opcode, body) = custom_anim(0xF110_0000_0000_002A, 3);
        let (_, zero) = custom_anim(0xF110_0000_0000_002A, 0);

        // Assert
        let mut expected = Vec::new();
        expected.extend_from_slice(&0xF110_0000_0000_002A_u64.to_le_bytes());
        expected.extend_from_slice(&3_u32.to_le_bytes());
        assert_eq!(opcode, SMSG_GAMEOBJECT_CUSTOM_ANIM);
        assert_eq!(body, expected);
        assert_eq!(body.len(), 8 + 4);
        assert_eq!(zero.len(), 12, "animation 0 still writes its word");
    }

    /// The query reads the ENTRY first and the guid second — the reverse would read the low half
    /// of the guid as the entry and answer for a template that does not exist.
    #[test]
    fn the_query_reads_the_entry_before_the_guid() {
        // Arrange: gameobject 1731 (a copper vein), guid 0xF110_0000_0000_002A.
        let mut body = 1731_u32.to_le_bytes().to_vec();
        body.extend_from_slice(&0xF110_0000_0000_002A_u64.to_le_bytes());

        // Act
        let (entry, object) = read_gameobject_query(&body).expect("a 12-byte body parses");

        // Assert
        assert_eq!(body.len(), 12);
        assert_eq!(entry, 1731);
        assert_eq!(object, 0xF110_0000_0000_002A);
    }

    /// The use request is one bare guid.
    #[test]
    fn the_use_request_is_one_guid() {
        // Arrange / Act
        let guid = 0xF110_0000_0000_002A_u64;

        // Assert
        assert_eq!(
            read_gameobject_use(&guid.to_le_bytes()).expect("8 bytes"),
            guid
        );
    }

    /// A truncated body is an error, not a zero guid. Guid zero resolves to no object, which looks
    /// exactly like the server ignoring the click.
    #[test]
    fn truncated_request_bodies_are_refused_rather_than_read_as_zero() {
        // Arrange / Act / Assert
        assert!(read_gameobject_use(&[0; 7]).is_err());
        assert!(
            read_gameobject_query(&1731_u32.to_le_bytes()).is_err(),
            "the entry alone is not the whole request"
        );
    }
}
