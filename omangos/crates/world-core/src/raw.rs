//! Hand-serialized `SMSG_UPDATE_OBJECT` values updates for indexed unit fields.
//!
//! Every values update this server sends is `(field index, value)` pairs — a descriptor field is a
//! numbered slot, and the indexed arrays (aura slots and their per-slot flag/level/application
//! bytes, a creature's `UNIT_FIELD_BYTES_0`) have no other spelling. The bytes are
//! [`wire::server::update_object`]'s; what lives here is the bag's container-width variant. The
//! format is pinned by a golden written from the reference layout, so the writer and the
//! expectation can disagree.
//!
//! upstream: classic/src/game/Entities/UpdateData.cpp (`UpdateData::BuildPacket`) and
//! Object.cpp (`Object::BuildValuesUpdateBlockForPlayer`).

use shared::ObjectGuid;

pub use wire::opcodes::{SMSG_TRIGGER_CINEMATIC, SMSG_UPDATE_OBJECT};
use wire::server::update_object;

/// The descriptor-field indices, under the names this crate has always used for them.
///
/// The table itself is [`wire::server::update_object::fields`] — one copy, read by the writer here
/// and by the packet reader in `wire`. This alias keeps the five names the aura code addresses
/// without a second transcription of the numbers.
pub mod fields {
    pub use wire::server::update_object::fields::{
        FIELD_UNIT_AURA as UNIT_AURA, FIELD_UNIT_AURAAPPLICATIONS as UNIT_AURAAPPLICATIONS,
        FIELD_UNIT_AURAFLAGS as UNIT_AURAFLAGS, FIELD_UNIT_AURALEVELS as UNIT_AURALEVELS,
        FIELD_UNIT_BYTES_0 as UNIT_BYTES_0,
    };
}

/// Serializes a values-update `SMSG_UPDATE_OBJECT` body for raw `(field index, value)` pairs.
///
/// Only the fields named ride, exactly as `Object::_SetUpdateBits` marks only the changed ones:
/// `OBJECT_FIELD_TYPE` is set once at create and never changes, so no values update carries it.
/// The mask width is the object class the guid names.
///
/// Returns `None` when `pairs` is empty.
///
/// upstream: classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdateBlockForPlayer` +
/// `Object::_SetUpdateBits`
#[must_use]
pub fn values_update(guid: ObjectGuid, pairs: &[(u16, u32)]) -> Option<Vec<u8>> {
    if pairs.is_empty() {
        return None;
    }
    Some(update_object::values_update(guid.raw(), pairs).1)
}

/// [`values_update`] for a bag: the mask is `CONTAINER_END` wide, which a guid alone cannot say —
/// bags share `HIGHGUID_ITEM` with plain items.
///
/// upstream: classic/src/game/Entities/Bag.cpp `Bag::Bag` (`m_valuesCount = CONTAINER_END`) +
/// Object.cpp `Object::BuildValuesUpdateBlockForPlayer`
#[must_use]
pub fn container_values_update(guid: ObjectGuid, pairs: &[(u16, u32)]) -> Option<Vec<u8>> {
    if pairs.is_empty() {
        return None;
    }
    Some(update_object::container_values_update(guid.raw(), pairs).1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use shared::HighGuid;

    /// The whole body, byte for byte, for the simplest possible update: one unit's
    /// `UNIT_FIELD_HEALTH` (index 22).
    ///
    /// The expected bytes are written out here from the reference layout rather than produced by
    /// this module's own writer, so the two can disagree. Layout:
    /// `[object count u32][has_transport u8][update type u8][packed guid][mask words u8]
    /// [mask u32 × n][one value u32 per set bit, ascending index]`.
    ///
    /// This is the format the indexed-field updates (aura slots, `UNIT_FIELD_BYTES_0`) are trusted
    /// to use, so it is pinned before they are.
    ///
    /// upstream: classic/src/game/Entities/UpdateData.cpp `UpdateData::BuildPacket`;
    /// classic/src/game/Entities/Object.cpp `Object::BuildValuesUpdate`
    #[test]
    fn values_update_serializes_the_reference_layout() {
        // Arrange — a creature guid, whose packed form is its non-zero little-endian bytes behind
        // a mask byte naming their positions (`ObjectGuid::WriteAsPacked`).
        let guid = ObjectGuid::from_high_entry_counter(HighGuid::Unit, 7, 1234);
        let mut mask = 0_u8;
        let mut payload = Vec::new();
        for (position, byte) in guid.raw().to_le_bytes().into_iter().enumerate() {
            if byte != 0 {
                mask |= 1 << position;
                payload.push(byte);
            }
        }

        // Act — a values update carries only the fields named: `_SetUpdateBits` marks the CHANGED
        // fields, and `OBJECT_FIELD_TYPE` never changes after the create.
        let body = values_update(guid, &[(22, 64)]).expect("non-empty update");

        // Assert
        let mut want = Vec::new();
        want.extend_from_slice(&1_u32.to_le_bytes()); // one object block
        want.push(0); // has_transport
        want.push(0); // UPDATETYPE_VALUES
        want.push(mask);
        want.extend_from_slice(&payload);
        want.push(6); // a unit's mask is UNIT_END (0xBC) wide: six words
        // Bit 22 (`UNIT_FIELD_HEALTH`) alone, then five empty words.
        want.extend_from_slice(&(0x0040_0000_u32).to_le_bytes());
        want.extend_from_slice(&[0_u8; 20]);
        want.extend_from_slice(&64_u32.to_le_bytes()); // the health value
        assert_eq!(body, want, "the values body is the reference layout");
    }

    /// Reads the value a `values_update` body assigns to descriptor field `index`, if it is set.
    /// Body layout: `[count u32][has_transport u8][update_type u8][packed guid][block_count u8]
    /// [mask words][values]` — the value at position N maps to the Nth set mask bit, low to high.
    fn field_value(body: &[u8], index: u16) -> Option<u32> {
        let read_u32 = |at: usize| -> u32 {
            let bytes: [u8; 4] = body
                .get(at..at + 4)
                .expect("body has a full field word")
                .try_into()
                .expect("a four-byte slice");
            u32::from_le_bytes(bytes)
        };
        let packed_mask = u32::from(*body.get(6).expect("packed-guid mask byte"));
        let packed_len = 1 + packed_mask.count_ones() as usize;
        let mut at = 6 + packed_len;
        let blocks = usize::from(*body.get(at).expect("block-count byte"));
        at += 1;
        let mask: Vec<u32> = (0..blocks).map(|i| read_u32(at + i * 4)).collect();
        at += blocks * 4;
        let mut position = 0usize;
        for bit in 0..(blocks * 32) {
            // `bit / 32 < blocks` by construction, so the word is always present.
            if mask.get(bit / 32).copied().unwrap_or(0) & (1u32 << (bit % 32)) == 0 {
                continue;
            }
            if u16::try_from(bit).ok() == Some(index) {
                return Some(read_u32(at + position * 4));
            }
            position += 1;
        }
        None
    }

    /// A bag's slot-fields re-send names no `OBJECT_FIELD_TYPE` (the create already said
    /// CONTAINER, and a values update carries only changed fields), yet its mask is the CONTAINER
    /// width (`CONTAINER_END` 0x7A, four words) — bags share `HIGHGUID_ITEM` with plain items, so the
    /// guid alone would give the two-word item mask.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `Object::_SetUpdateBits`;
    /// `UpdateMask::SetCount(m_valuesCount)` over `Bag`'s `CONTAINER_END`.
    #[test]
    fn container_values_update_names_no_type_but_keeps_the_container_width() {
        // Arrange
        const OBJECT_FIELD_TYPE: u16 = 2;
        let bag = ObjectGuid::from_high_counter(HighGuid::Item, 12013);

        // Act
        let body = container_values_update(bag, &[(50, 0)]).expect("non-empty update");

        // Assert
        assert_eq!(
            field_value(&body, OBJECT_FIELD_TYPE),
            None,
            "no type field rides"
        );
        assert_eq!(field_value(&body, 50), Some(0), "the slot field rides");
        let packed_len = 1 + body.get(6).copied().unwrap_or(0).count_ones() as usize;
        assert_eq!(
            body.get(6 + packed_len),
            Some(&4),
            "CONTAINER_END is four mask words"
        );
    }

    /// No values update names `OBJECT_FIELD_TYPE` unless the caller changes it.
    /// upstream: classic/src/game/Entities/Object.cpp `Object::_SetUpdateBits` (`m_changedValues`)
    #[test]
    fn values_update_adds_no_type_field() {
        let player = ObjectGuid::from_high_counter(HighGuid::Player, 5);
        let body = values_update(player, &[(22, 1)]).expect("non-empty update");
        assert_eq!(field_value(&body, 2), None);
        assert_eq!(field_value(&body, 22), Some(1));
    }
}
