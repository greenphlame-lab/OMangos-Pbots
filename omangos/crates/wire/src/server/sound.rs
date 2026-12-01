//! The sound, music and pet-talk notices.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_PLAY_SOUND` `0x2D2` | `u32` sound id |
//! | `SMSG_PLAY_MUSIC` `0x277` | `u32` sound id |
//! | `SMSG_PLAY_OBJECT_SOUND` `0x278` | `u32` sound id + `u64` guid |
//! | `SMSG_PET_ACTION_SOUND` `0x324` | `u64` guid + `u32` talk id |
//! | `SMSG_PET_DISMISS_SOUND` `0x325` | `u32` sound id + `f32` x + `f32` y + `f32` z |
//!
//! ## The two guid-carrying bodies put their fields in opposite orders
//!
//! `SMSG_PLAY_OBJECT_SOUND` writes the sound id first and the guid second
//! (`data << uint32(sound_id); data << GetObjectGuid();`), while `SMSG_PET_ACTION_SOUND` writes
//! the guid first and the talk id second (`data << GetObjectGuid(); data << uint32(pettalk);`).
//! Both bodies are twelve bytes, so no length check separates them and a swapped pair reaches the
//! client as a plausible-looking packet naming the wrong object. The tests below pin the order for
//! each rather than only the length.
//!
//! Both guids are the full eight bytes — `operator<<(ObjectGuid)`, not `GetPackGUID()`.
//!
//! upstream: classic/src/game/Entities/Object.cpp `WorldObject::PlayDistanceSound` (:2415-2421),
//! `WorldObject::PlayDirectSound` (:2423-2428), `WorldObject::PlayMusic` (:2430-2435), and
//! classic/src/game/Entities/Unit.cpp `Unit::SendPetTalk` (:9874-9884).

use crate::opcodes::{
    SMSG_PET_ACTION_SOUND, SMSG_PET_DISMISS_SOUND, SMSG_PLAY_MUSIC, SMSG_PLAY_OBJECT_SOUND,
    SMSG_PLAY_SOUND, ServerOpcode,
};

/// Builds `SMSG_PLAY_SOUND` — one sound id, played unattenuated.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::PlayDirectSound` (:2425-2426) —
/// `WorldPacket data(SMSG_PLAY_SOUND, 4); data << uint32(sound_id);`
#[must_use]
pub fn play_sound(sound_id: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_PLAY_SOUND, sound_id.to_le_bytes().to_vec())
}

/// Builds `SMSG_PLAY_MUSIC` — the same one-word body under the music opcode.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::PlayMusic` (:2432-2433) —
/// `WorldPacket data(SMSG_PLAY_MUSIC, 4); data << uint32(sound_id);`
#[must_use]
pub fn play_music(sound_id: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_PLAY_MUSIC, sound_id.to_le_bytes().to_vec())
}

/// Builds `SMSG_PLAY_OBJECT_SOUND` — sound id THEN the emitting object's guid.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::PlayDistanceSound` (:2417-2419) —
/// `WorldPacket data(SMSG_PLAY_OBJECT_SOUND, 4 + 8); data << uint32(sound_id);
/// data << GetObjectGuid();`
#[must_use]
pub fn play_object_sound(sound_id: u32, source: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&sound_id.to_le_bytes());
    body.extend_from_slice(&source.to_le_bytes());
    (SMSG_PLAY_OBJECT_SOUND, body)
}

/// Builds `SMSG_PET_ACTION_SOUND` — the pet's guid THEN the talk id, the opposite order to
/// [`play_object_sound`].
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendPetTalk` (:9880-9882) —
/// `WorldPacket data(SMSG_PET_ACTION_SOUND, 8 + 4); data << GetObjectGuid();
/// data << uint32(pettalk);`
#[must_use]
pub fn pet_action_sound(pet: u64, talk: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&pet.to_le_bytes());
    body.extend_from_slice(&talk.to_le_bytes());
    (SMSG_PET_ACTION_SOUND, body)
}

/// Builds `SMSG_PET_DISMISS_SOUND` — a sound id played at a point: the id, then x, y, z.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendPetDismiss` (:9898-9903) —
/// `WorldPacket data(SMSG_PET_DISMISS_SOUND, 4 + 4 + 4 + 4); data << soundId;
/// data << GetPositionX() << GetPositionY() << GetPositionZ();`
#[must_use]
pub fn pet_dismiss_sound(sound_id: u32, x: f32, y: f32, z: f32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&sound_id.to_le_bytes());
    body.extend_from_slice(&x.to_le_bytes());
    body.extend_from_slice(&y.to_le_bytes());
    body.extend_from_slice(&z.to_le_bytes());
    (SMSG_PET_DISMISS_SOUND, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two one-word bodies differ only by opcode.
    #[test]
    fn a_sound_and_a_music_cue_are_one_word_each() {
        // Arrange / Act
        let (sound_op, sound) = play_sound(8_454);
        let (music_op, music) = play_music(8_454);

        // Assert
        assert_eq!(sound_op, SMSG_PLAY_SOUND);
        assert_eq!(music_op, SMSG_PLAY_MUSIC);
        assert_eq!(sound, 8_454_u32.to_le_bytes().to_vec());
        assert_eq!(sound, music, "same body, different opcode");
    }

    /// Sound id first, guid second — and asserted field by field, because both twelve-byte bodies
    /// in this module would pass a length-only check under either order.
    #[test]
    fn an_object_sound_is_the_id_then_the_guid() {
        // Arrange / Act
        let (opcode, body) = play_object_sound(0x1234, 0xDEAD_BEEF);

        // Assert
        assert_eq!(opcode, SMSG_PLAY_OBJECT_SOUND);
        assert_eq!(body.len(), 12, "4 + 8, the size the reference reserves");
        assert_eq!(body.get(0..4), Some(&0x1234_u32.to_le_bytes()[..]), "id");
        assert_eq!(
            body.get(4..12),
            Some(&0xDEAD_BEEF_u64.to_le_bytes()[..]),
            "guid",
        );
    }

    /// Guid first, talk id second — the reverse of its neighbour, and the reason both are pinned.
    #[test]
    fn a_pet_talk_is_the_guid_then_the_id() {
        // Arrange / Act
        let (opcode, body) = pet_action_sound(0xDEAD_BEEF, 0x1234);

        // Assert
        assert_eq!(opcode, SMSG_PET_ACTION_SOUND);
        assert_eq!(body.len(), 12, "8 + 4, the size the reference reserves");
        assert_eq!(
            body.get(0..8),
            Some(&0xDEAD_BEEF_u64.to_le_bytes()[..]),
            "guid",
        );
        assert_eq!(body.get(8..12), Some(&0x1234_u32.to_le_bytes()[..]), "talk");
    }

    /// The two twelve-byte bodies are NOT interchangeable: built from the same pair of values,
    /// they differ. A swapped call site would otherwise produce a well-formed packet naming the
    /// wrong object, which no length or parse check would catch.
    #[test]
    fn the_two_twelve_byte_bodies_are_not_the_same_bytes() {
        // Arrange / Act: the same id and guid through both builders.
        let (_, object) = play_object_sound(0x1234, 0xDEAD_BEEF);
        let (_, pet) = pet_action_sound(0xDEAD_BEEF, 0x1234);

        // Assert
        assert_eq!(object.len(), pet.len(), "the length cannot tell them apart");
        assert_ne!(object, pet, "but the byte order can");
    }

    /// A full eight-byte guid, zero octets kept — `operator<<(ObjectGuid)`, not `GetPackGUID()`,
    /// which would shrink this to two bytes.
    #[test]
    fn the_guid_is_the_full_eight_bytes_not_a_packed_one() {
        // Arrange / Act: six zero bytes is what a packed encoding would compress away.
        let (_, body) = pet_action_sound(0x0000_0000_0000_002A, 1);

        // Assert
        assert_eq!(body.get(0..8), Some(&[0x2A, 0, 0, 0, 0, 0, 0, 0][..]));
        assert_eq!(body.len(), 12);
    }
}
