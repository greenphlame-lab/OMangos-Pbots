//! `SpellCastTargets` — the variable-length target block shared by `CMSG_CAST_SPELL`,
//! `CMSG_USE_ITEM` and `CMSG_PET_CAST_SPELL`.
//!
//! One `u16` mask, then one optional field per set bit, **in this order**: a unit guid, a
//! gameobject guid, an item guid, a source position, a destination position, a string, a corpse
//! guid. Every guid here is **packed**, so the block's length is not a function of the mask alone
//! — reading one field wrong slides everything after it, and the reader cannot resynchronise.
//!
//! upstream: classic/src/game/Spells/Spell.cpp `SpellCastTargets::read` (:237-280), against
//! classic/src/game/Spells/SpellTargetDefines.h:92-112 `enum SpellCastTargetFlags`.
//!
//! ## The mask is a `u16`, and that matters
//!
//! `SpellCastTargets::m_targetMask` is a `uint16` (`Spell.h:175`) while `SpellCastTargetFlags`
//! declares values up to `TARGET_FLAG_UNIT_MINIPET = 0x00010000`. The top bit is therefore
//! **unreachable from the wire** in 1.12 — upstream sets it internally and reads it back in the
//! same expression, which is why the unit arm's condition mentions it at all.
//!
//! ## Where the typed model disagreed with the reference
//!
//! `wow_world_messages`'s `SpellCastTargetFlags` names the same sixteen bits differently, and two
//! of its READ conditions do not match `SpellCastTargets::read`:
//!
//! - **`TARGET_FLAG_LOCKED` (`0x4000`)**: the reference reads a gameobject packed guid for it
//!   (its own comment: "199 spells, opening object/lock"); the typed model calls the bit `UNK1`
//!   and reads **nothing**, so a frame carrying it desynchronises from that point on.
//! - **`TARGET_FLAG_UNIT_ENEMY` (`0x0080`)**: the reference reads it in the UNIT arm; the typed
//!   model calls it `OBJECT_UNK` and reads it in the GAMEOBJECT arm, guarded by an `else if`. A
//!   frame with `UNIT | UNIT_ENEMY` therefore makes the typed model read one packed guid too many.
//!
//! Both are latent against a stock 1.12 client, and the evidence is unusually direct: benilla's
//! `messages::spells::cast_spell_gameobject` records a whole-image census of every write to the
//! outgoing mask word at `0xceac5c` in the 1.12.1 client binary — one `movw` restore and eleven
//! `orb` sites, none of them `0x4000`. The client consumes `LOCKED` in its own targeting word and
//! puts `GAMEOBJECT` on the wire instead. This reader follows the reference regardless, because
//! the reference is what a server must accept.

use std::io::{self, Read};

use crate::primitives::{Vector3d, read_cstring, read_packed_guid, read_u16_le};

/// `TARGET_FLAG_UNIT` — a bound unit. upstream: SpellTargetDefines.h:96.
pub const TARGET_FLAG_UNIT: u16 = 0x0002;
/// `TARGET_FLAG_ITEM` — a bound inventory item. upstream: SpellTargetDefines.h:99.
pub const TARGET_FLAG_ITEM: u16 = 0x0010;
/// `TARGET_FLAG_SOURCE_LOCATION` — three floats. upstream: SpellTargetDefines.h:100.
pub const TARGET_FLAG_SOURCE_LOCATION: u16 = 0x0020;
/// `TARGET_FLAG_DEST_LOCATION` — three floats. upstream: SpellTargetDefines.h:101.
pub const TARGET_FLAG_DEST_LOCATION: u16 = 0x0040;
/// `TARGET_FLAG_UNIT_ENEMY` — read in the UNIT arm, not the gameobject one.
/// upstream: SpellTargetDefines.h:102.
pub const TARGET_FLAG_UNIT_ENEMY: u16 = 0x0080;
/// `TARGET_FLAG_CORPSE_ENEMY`. upstream: SpellTargetDefines.h:104.
pub const TARGET_FLAG_CORPSE_ENEMY: u16 = 0x0200;
/// `TARGET_FLAG_GAMEOBJECT`. upstream: SpellTargetDefines.h:106.
pub const TARGET_FLAG_GAMEOBJECT: u16 = 0x0800;
/// `TARGET_FLAG_TRADE_ITEM`. upstream: SpellTargetDefines.h:107.
pub const TARGET_FLAG_TRADE_ITEM: u16 = 0x1000;
/// `TARGET_FLAG_STRING` — a cstring. upstream: SpellTargetDefines.h:108.
pub const TARGET_FLAG_STRING: u16 = 0x2000;
/// `TARGET_FLAG_LOCKED` — "opening object/lock"; reads a GAMEOBJECT guid.
/// upstream: SpellTargetDefines.h:109.
pub const TARGET_FLAG_LOCKED: u16 = 0x4000;
/// `TARGET_FLAG_CORPSE_ALLY`. upstream: SpellTargetDefines.h:110.
pub const TARGET_FLAG_CORPSE_ALLY: u16 = 0x8000;

/// A parsed `SpellCastTargets` block.
///
/// Every field is `None` unless its mask bit was set. `mask` is kept so a caller can tell an
/// absent field from a zero one, and because the reference itself branches on the raw mask
/// afterwards (`SpellCastTargets::Update`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpellCastTargets {
    /// The raw `uint16` the client sent, unvalidated.
    pub mask: u16,
    /// The unit guid, for `TARGET_FLAG_UNIT` or `TARGET_FLAG_UNIT_ENEMY`.
    pub unit: Option<u64>,
    /// The gameobject guid, for `TARGET_FLAG_GAMEOBJECT` or `TARGET_FLAG_LOCKED`.
    pub gameobject: Option<u64>,
    /// The item guid, for `TARGET_FLAG_ITEM` or `TARGET_FLAG_TRADE_ITEM`.
    pub item: Option<u64>,
    /// The source position, for `TARGET_FLAG_SOURCE_LOCATION`.
    pub source: Option<Vector3d>,
    /// The destination position, for `TARGET_FLAG_DEST_LOCATION`.
    pub destination: Option<Vector3d>,
    /// The target string, for `TARGET_FLAG_STRING`.
    pub string: Option<String>,
    /// The corpse guid, for `TARGET_FLAG_CORPSE_ALLY` or `TARGET_FLAG_CORPSE_ENEMY`.
    pub corpse: Option<u64>,
}

impl SpellCastTargets {
    /// The unit this cast binds, whichever slot it arrived in.
    ///
    /// A gathering cast (Herbalism, Mining, a key in a lock) binds a **gameobject** and an
    /// offensive cast a unit; both are just guids the map resolves against whatever entity they
    /// name, so callers that do not care which take this.
    #[must_use]
    pub fn entity(&self) -> Option<u64> {
        self.unit.or(self.gameobject)
    }
}

/// Reads a `SpellCastTargets` block.
///
/// `caster_is_player` gates the item arm exactly as the reference does — `if ((m_targetMask &
/// (TARGET_FLAG_ITEM | TARGET_FLAG_TRADE_ITEM)) && caster->GetTypeId() == TYPEID_PLAYER)`. It is
/// `true` for `CMSG_CAST_SPELL` and `CMSG_USE_ITEM` (the caster is the session's player) and
/// `false` for `CMSG_PET_CAST_SPELL`, where a set item bit consumes **no** bytes.
///
/// A mask of exactly `TARGET_FLAG_SELF` (`0`) reads nothing further and is the common case: it is
/// what an ordinary self-cast and an ordinary consumable send. The reference returns early there
/// after filling the destination from the caster's own position, which is a `world-core` job.
///
/// The two `IsValidMapCoord` throws the reference performs on the positions are **not** reproduced
/// here: they abort the whole packet with a `ByteBufferException`, and a coordinate check is a
/// world-layer decision, not a parse one. The bytes are consumed either way, so nothing downstream
/// shifts.
///
/// upstream: classic/src/game/Spells/Spell.cpp `SpellCastTargets::read` (:237-280).
///
/// # Errors
/// Returns the underlying I/O error if the body ends inside a field the mask promised.
pub fn read_spell_cast_targets(
    r: &mut impl Read,
    caster_is_player: bool,
) -> io::Result<SpellCastTargets> {
    let mask = read_u16_le(r)?;
    let mut targets = SpellCastTargets {
        mask,
        ..SpellCastTargets::default()
    };
    // `if (m_targetMask == TARGET_FLAG_SELF) { … return; }` — an exact zero, not a bit test.
    if mask == 0 {
        return Ok(targets);
    }
    if mask & (TARGET_FLAG_UNIT | TARGET_FLAG_UNIT_ENEMY) != 0 {
        targets.unit = Some(read_packed_guid(r)?);
    }
    if mask & (TARGET_FLAG_GAMEOBJECT | TARGET_FLAG_LOCKED) != 0 {
        targets.gameobject = Some(read_packed_guid(r)?);
    }
    if mask & (TARGET_FLAG_ITEM | TARGET_FLAG_TRADE_ITEM) != 0 && caster_is_player {
        targets.item = Some(read_packed_guid(r)?);
    }
    if mask & TARGET_FLAG_SOURCE_LOCATION != 0 {
        targets.source = Some(Vector3d::read(r)?);
    }
    if mask & TARGET_FLAG_DEST_LOCATION != 0 {
        targets.destination = Some(Vector3d::read(r)?);
    }
    if mask & TARGET_FLAG_STRING != 0 {
        targets.string = Some(read_cstring(r)?);
    }
    if mask & (TARGET_FLAG_CORPSE_ALLY | TARGET_FLAG_CORPSE_ENEMY) != 0 {
        targets.corpse = Some(read_packed_guid(r)?);
    }
    Ok(targets)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A packed guid: the byte mask of non-zero octets, then those octets.
    fn packed(guid: u64) -> Vec<u8> {
        let mut out = Vec::new();
        crate::primitives::write_packed_guid(guid, &mut out).expect("a Vec never fails to write");
        out
    }

    /// `TARGET_FLAG_SELF` is an exact ZERO mask and the block is two bytes. This is the ordinary
    /// self-cast and the ordinary consumable, so it is the most common shape on the wire.
    #[test]
    fn a_self_cast_is_two_zero_bytes_and_nothing_else() {
        // Arrange / Act
        let body = [0_u8, 0];
        let read = read_spell_cast_targets(&mut &body[..], true).expect("the empty mask parses");

        // Assert
        assert_eq!(read, SpellCastTargets::default());
    }

    /// A unit target is a packed guid, not a full one — the length depends on the guid's value.
    #[test]
    fn a_unit_target_is_a_packed_guid() {
        // Arrange: guid 0xF130_0000_0001_2345 has 5 non-zero bytes, so 1 + 5 on the wire.
        let guid = 0xF130_0000_0001_2345_u64;
        let mut body = TARGET_FLAG_UNIT.to_le_bytes().to_vec();
        body.extend_from_slice(&packed(guid));

        // Act
        let read = read_spell_cast_targets(&mut &body[..], true).expect("mask + packed guid");

        // Assert
        assert_eq!(body.len(), 2 + 6, "two mask bytes, then 1 + 5 packed");
        assert_eq!(read.unit, Some(guid));
        assert_eq!(read.gameobject, None);
    }

    /// `TARGET_FLAG_UNIT_ENEMY` reads in the UNIT arm. The typed model put this bit in the
    /// GAMEOBJECT arm behind an `else if`, so a frame with both `UNIT` and `UNIT_ENEMY` made it
    /// read a SECOND packed guid that was never sent — pinned here by asserting that this body,
    /// which carries exactly one guid, parses to completion with nothing left over.
    #[test]
    fn unit_enemy_reads_in_the_unit_arm_not_the_gameobject_one() {
        // Arrange
        let guid = 0x0000_0000_0000_002A_u64;
        let mut body = (TARGET_FLAG_UNIT | TARGET_FLAG_UNIT_ENEMY)
            .to_le_bytes()
            .to_vec();
        body.extend_from_slice(&packed(guid));
        let mut cursor = &body[..];

        // Act
        let read = read_spell_cast_targets(&mut cursor, true).expect("one guid, not two");

        // Assert
        assert_eq!(read.unit, Some(guid));
        assert_eq!(read.gameobject, None);
        assert!(cursor.is_empty(), "the block consumed the whole body");
    }

    /// `TARGET_FLAG_LOCKED` reads a GAMEOBJECT guid. The typed model reads nothing for this bit,
    /// which desynchronises the rest of the block — proven here by putting a destination AFTER it
    /// and checking the coordinates arrive intact.
    #[test]
    fn locked_reads_a_gameobject_guid_and_keeps_the_tail_aligned() {
        // Arrange
        let guid = 0xF110_0000_0000_00AA_u64;
        let mut body = (TARGET_FLAG_LOCKED | TARGET_FLAG_DEST_LOCATION)
            .to_le_bytes()
            .to_vec();
        body.extend_from_slice(&packed(guid));
        for coord in [1.5_f32, -2.5, 3.5] {
            body.extend_from_slice(&coord.to_le_bytes());
        }

        // Act
        let read = read_spell_cast_targets(&mut &body[..], true).expect("guid then a position");

        // Assert
        assert_eq!(read.gameobject, Some(guid));
        assert_eq!(
            read.destination,
            Some(Vector3d {
                x: 1.5,
                y: -2.5,
                z: 3.5
            }),
            "a reader that skipped the LOCKED guid would decode the guid bytes as coordinates"
        );
    }

    /// Every field at once, in the reference's order. The two positions are what pin the ORDER:
    /// source comes before destination, and swapping them is invisible on a body carrying only one.
    #[test]
    fn every_field_is_read_in_the_reference_order() {
        // Arrange
        let mask = TARGET_FLAG_UNIT
            | TARGET_FLAG_GAMEOBJECT
            | TARGET_FLAG_ITEM
            | TARGET_FLAG_SOURCE_LOCATION
            | TARGET_FLAG_DEST_LOCATION
            | TARGET_FLAG_STRING
            | TARGET_FLAG_CORPSE_ALLY;
        let mut body = mask.to_le_bytes().to_vec();
        body.extend_from_slice(&packed(0x11));
        body.extend_from_slice(&packed(0x22));
        body.extend_from_slice(&packed(0x33));
        for coord in [1.0_f32, 2.0, 3.0] {
            body.extend_from_slice(&coord.to_le_bytes());
        }
        for coord in [4.0_f32, 5.0, 6.0] {
            body.extend_from_slice(&coord.to_le_bytes());
        }
        body.extend_from_slice(b"who\0");
        body.extend_from_slice(&packed(0x44));
        let mut cursor = &body[..];

        // Act
        let read = read_spell_cast_targets(&mut cursor, true).expect("the full block parses");

        // Assert
        assert_eq!(read.mask, mask);
        assert_eq!(read.unit, Some(0x11));
        assert_eq!(read.gameobject, Some(0x22));
        assert_eq!(read.item, Some(0x33));
        assert_eq!(
            read.source,
            Some(Vector3d {
                x: 1.0,
                y: 2.0,
                z: 3.0
            })
        );
        assert_eq!(
            read.destination,
            Some(Vector3d {
                x: 4.0,
                y: 5.0,
                z: 6.0
            })
        );
        assert_eq!(read.string.as_deref(), Some("who"));
        assert_eq!(read.corpse, Some(0x44));
        assert!(cursor.is_empty(), "no byte over, no byte short");
    }

    /// A non-player caster (`CMSG_PET_CAST_SPELL`) does not read the item guid even when the bit
    /// is set — the reference's arm is `&& caster->GetTypeId() == TYPEID_PLAYER`. The destination
    /// after it proves no bytes were consumed for the absent guid.
    #[test]
    fn a_pet_caster_skips_the_item_guid_entirely() {
        // Arrange
        let mut body = (TARGET_FLAG_ITEM | TARGET_FLAG_DEST_LOCATION)
            .to_le_bytes()
            .to_vec();
        for coord in [7.0_f32, 8.0, 9.0] {
            body.extend_from_slice(&coord.to_le_bytes());
        }
        let mut cursor = &body[..];

        // Act
        let read = read_spell_cast_targets(&mut cursor, false).expect("no item guid is read");

        // Assert
        assert_eq!(read.item, None);
        assert_eq!(
            read.destination,
            Some(Vector3d {
                x: 7.0,
                y: 8.0,
                z: 9.0
            })
        );
        assert!(cursor.is_empty());
    }

    /// A mask promising a field the body does not carry is an error, not a zero guid — a spell
    /// aimed at guid 0 would silently become an implicit self-cast.
    #[test]
    fn a_mask_promising_more_than_the_body_carries_is_refused() {
        // Arrange / Act / Assert
        let body = TARGET_FLAG_UNIT.to_le_bytes();
        assert!(read_spell_cast_targets(&mut &body[..], true).is_err());
        assert!(read_spell_cast_targets(&mut &[0_u8][..], true).is_err());
    }

    /// `entity()` prefers the unit, then falls back to the gameobject — the same either-or the
    /// gathering and offensive casts both route through.
    #[test]
    fn entity_prefers_the_unit_then_falls_back_to_the_gameobject() {
        // Arrange / Act / Assert
        let go = SpellCastTargets {
            gameobject: Some(9),
            ..SpellCastTargets::default()
        };
        assert_eq!(go.entity(), Some(9));
        let unit = SpellCastTargets {
            unit: Some(1),
            gameobject: Some(9),
            ..SpellCastTargets::default()
        };
        assert_eq!(unit.entity(), Some(1));
        assert_eq!(SpellCastTargets::default().entity(), None);
    }
}
