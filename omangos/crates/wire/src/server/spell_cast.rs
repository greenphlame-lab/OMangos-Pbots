//! `SMSG_SPELL_START` and `SMSG_SPELL_GO` — a cast opening and a cast landing.
//!
//! The two share a head — packed cast-source guid, packed caster guid, `uint32` spell id,
//! `uint16` cast flags — and both end with a [`SpellCastTargets`] block and, when
//! [`CAST_FLAG_AMMO`] is set, the projectile pair. Between them `SPELL_START` writes its cast
//! timer and `SPELL_GO` writes the hit and miss lists.
//!
//! Two layout details the typed crate could not express, both of which desync the client from the
//! byte they occur at onward:
//!
//! * A `SPELL_MISS_REFLECT` entry writes a SECOND byte after its miss condition — the outcome of
//!   the reflected cast landing back on the caster. The typed `SpellMiss` writes guid + condition
//!   and stops, so the client reads the following `SpellCastTargets` target-flags `u16` one byte
//!   early.
//! * Both counts are single bytes and upstream CLAMPS at 255, dropping the overflow. Deriving the
//!   count with `len() as u8` wraps instead: 300 hits announce 44 and the client then reads 256
//!   guids' worth of the rest of the packet as target data.
//!
//! upstream: classic/src/game/Spells/Spell.cpp (`Spell::SendSpellStart`, `Spell::SendSpellGo`,
//! `Spell::WriteSpellGoTargets`, `Spell::WriteAmmoToPacket`, `SpellCastTargets::write`).

use crate::opcodes::{SMSG_SPELL_GO, SMSG_SPELL_START, ServerOpcode};
use crate::write_packed_guid;

/// `CAST_FLAG_HIDDEN_COMBATLOG` — the cast plays its visual without a combat-log line.
/// upstream: classic/src/game/Spells/Spell.h `SpellCastFlags`.
pub const CAST_FLAG_HIDDEN_COMBATLOG: u16 = 0x0001;
/// `CAST_FLAG_UNKNOWN2` — set unconditionally on every `SMSG_SPELL_START`.
pub const CAST_FLAG_UNKNOWN2: u16 = 0x0002;
/// `CAST_FLAG_UNKNOWN3`.
pub const CAST_FLAG_UNKNOWN3: u16 = 0x0004;
/// `CAST_FLAG_UNKNOWN4`.
pub const CAST_FLAG_UNKNOWN4: u16 = 0x0008;
/// `CAST_FLAG_PERSISTENT_AA` — the cast creates a persistent ground area aura.
pub const CAST_FLAG_PERSISTENT_AA: u16 = 0x0010;
/// `CAST_FLAG_AMMO` — a ranged cast; the projectile `(display id, inventory type)` pair rides the
/// packet tail.
pub const CAST_FLAG_AMMO: u16 = 0x0020;
/// `CAST_FLAG_UNKNOWN7` — set on `SMSG_SPELL_GO` for an item cast (`CGTradeSkillInfo::DoRecast`).
pub const CAST_FLAG_UNKNOWN7: u16 = 0x0040;
/// `CAST_FLAG_UNKNOWN8`.
pub const CAST_FLAG_UNKNOWN8: u16 = 0x0080;
/// `CAST_FLAG_UNKNOWN9` — set unconditionally on every `SMSG_SPELL_GO`.
pub const CAST_FLAG_UNKNOWN9: u16 = 0x0100;

/// `TARGET_FLAG_UNIT` — the block carries a packed unit guid.
///
/// The mask is a `uint32` in `SpellCastTargets` but is written to the wire as `uint16(m_targetMask)`
/// — so [`TARGET_FLAG_UNIT_MINIPET`] (`0x10000`) gates which guid gets written while never
/// appearing in the flags word the client reads. Modelling the mask as a `u16` would lose that.
///
/// upstream: classic/src/game/Spells/SpellTargetDefines.h `SpellCastTargetFlags`.
pub const TARGET_FLAG_UNIT: u32 = 0x0002;
/// `TARGET_FLAG_ITEM` — a packed item guid.
pub const TARGET_FLAG_ITEM: u32 = 0x0010;
/// `TARGET_FLAG_SOURCE_LOCATION` — three floats.
pub const TARGET_FLAG_SOURCE_LOCATION: u32 = 0x0020;
/// `TARGET_FLAG_DEST_LOCATION` — three floats.
pub const TARGET_FLAG_DEST_LOCATION: u32 = 0x0040;
/// `TARGET_FLAG_CORPSE_ENEMY` — a packed corpse guid.
pub const TARGET_FLAG_CORPSE_ENEMY: u32 = 0x0200;
/// `TARGET_FLAG_GAMEOBJECT` — a packed gameobject guid.
pub const TARGET_FLAG_GAMEOBJECT: u32 = 0x0800;
/// `TARGET_FLAG_TRADE_ITEM` — a packed item guid in the trade window.
pub const TARGET_FLAG_TRADE_ITEM: u32 = 0x1000;
/// `TARGET_FLAG_STRING` — a C-string.
pub const TARGET_FLAG_STRING: u32 = 0x2000;
/// `TARGET_FLAG_LOCKED` — opening an object or lock.
pub const TARGET_FLAG_LOCKED: u32 = 0x4000;
/// `TARGET_FLAG_CORPSE_ALLY` — a packed corpse guid.
pub const TARGET_FLAG_CORPSE_ALLY: u32 = 0x8000;
/// `TARGET_FLAG_UNIT_MINIPET` — a packed unit guid.
pub const TARGET_FLAG_UNIT_MINIPET: u32 = 0x0001_0000;

/// `SPELL_MISS_REFLECT` — the only miss condition that writes a second byte after itself.
///
/// **11, not 5.** `SpellMissInfo` runs `NONE 0, MISS 1, RESIST 2, DODGE 3, PARRY 4, BLOCK 5,
/// EVADE 6, IMMUNE 7, IMMUNE2 8, DEFLECT 9, ABSORB 10, REFLECT 11` — the reflect case is the LAST
/// entry, and 5 is `SPELL_MISS_BLOCK`. Getting it wrong drops the reflect byte off every genuine
/// reflect and appends a spurious one to every block, either of which shifts the whole
/// `SpellCastTargets` block that follows.
///
/// upstream: classic/src/game/Globals/SharedDefines.h `SpellMissInfo` (:485-496).
pub const SPELL_MISS_REFLECT: u8 = 11;

/// Both `SMSG_SPELL_GO` target counts are `uint8`, so at most 255 of each ride the packet and the
/// rest are DROPPED — upstream stops filling the hit list at `hit < 255`, clamps the written count
/// with `std::min(hit, 255u)`, and breaks the miss loop once `missCounter >= 255`.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::WriteSpellGoTargets`.
pub const MAX_SPELL_GO_TARGETS: usize = 255;

/// The `SpellCastTargets` block: a `uint16` mask and whichever payloads its bits select.
///
/// The mask is the integer the C++ reads — the caller decides what a cast is aimed at, and this
/// writes exactly the fields the bits it was handed call for. A guid field whose flag is set but
/// whose value is `0` writes the single `uint8(0)` upstream's `else` branch writes, which is what
/// an empty packed guid is.
///
/// upstream: classic/src/game/Spells/Spell.cpp `SpellCastTargets::write`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SpellCastTargets<'a> {
    /// The `TARGET_FLAG_*` mask. Written to the wire truncated to its low 16 bits.
    pub target_flags: u32,
    /// The unit guid, for `TARGET_FLAG_UNIT`.
    pub unit_target: u64,
    /// The gameobject guid, for `TARGET_FLAG_GAMEOBJECT` / `TARGET_FLAG_LOCKED`.
    pub go_target: u64,
    /// The corpse guid, for the two `TARGET_FLAG_CORPSE_*` bits.
    pub corpse_target: u64,
    /// The item guid, for `TARGET_FLAG_ITEM` / `TARGET_FLAG_TRADE_ITEM`.
    pub item_target: u64,
    /// The source point, for `TARGET_FLAG_SOURCE_LOCATION`.
    pub source: (f32, f32, f32),
    /// The destination point, for `TARGET_FLAG_DEST_LOCATION`.
    pub dest: (f32, f32, f32),
    /// The target string, for `TARGET_FLAG_STRING`.
    pub string_target: &'a str,
}

impl SpellCastTargets<'_> {
    /// The common case: a cast aimed at one unit.
    #[must_use]
    pub fn unit(unit: u64) -> Self {
        Self {
            target_flags: TARGET_FLAG_UNIT,
            unit_target: unit,
            ..Self::default()
        }
    }

    /// Appends the block to `out`.
    ///
    /// The guid arm is upstream's cascade, in its order and with its exact conditions: ONE guid is
    /// written for the whole `UNIT | CORPSE_ENEMY | GAMEOBJECT | CORPSE_ALLY | UNIT_MINIPET` group,
    /// chosen by `UNIT` first, then `GAMEOBJECT | LOCKED`, then either corpse bit. Note the group
    /// gate does not include `LOCKED` while the second arm tests it — a `LOCKED`-only mask writes
    /// nothing at all, which is upstream's behaviour and not a transcription slip.
    fn write(self, out: &mut Vec<u8>) {
        // `data << uint16(m_targetMask)` — the top half of the mask gates the guid arms below
        // but never reaches the client.
        #[expect(clippy::cast_possible_truncation)]
        out.extend_from_slice(&(self.target_flags as u16).to_le_bytes());

        let has = |flag: u32| self.target_flags & flag != 0;
        if has(TARGET_FLAG_UNIT
            | TARGET_FLAG_CORPSE_ENEMY
            | TARGET_FLAG_GAMEOBJECT
            | TARGET_FLAG_CORPSE_ALLY
            | TARGET_FLAG_UNIT_MINIPET)
        {
            if has(TARGET_FLAG_UNIT) {
                write_packed_guid(self.unit_target, out);
            } else if has(TARGET_FLAG_GAMEOBJECT | TARGET_FLAG_LOCKED) {
                write_packed_guid(self.go_target, out);
            } else if has(TARGET_FLAG_CORPSE_ALLY | TARGET_FLAG_CORPSE_ENEMY) {
                write_packed_guid(self.corpse_target, out);
            } else {
                out.push(0);
            }
        }

        if has(TARGET_FLAG_ITEM | TARGET_FLAG_TRADE_ITEM) {
            write_packed_guid(self.item_target, out);
        }

        if has(TARGET_FLAG_SOURCE_LOCATION) {
            for v in [self.source.0, self.source.1, self.source.2] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        if has(TARGET_FLAG_DEST_LOCATION) {
            for v in [self.dest.0, self.dest.1, self.dest.2] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        if has(TARGET_FLAG_STRING) {
            out.extend_from_slice(self.string_target.as_bytes());
            out.push(0);
        }
    }
}

/// The projectile pair `CAST_FLAG_AMMO` announces: `(display id, inventory type)`.
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::WriteAmmoToPacket`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ammo {
    /// `ammoDisplayID`.
    pub display_id: u32,
    /// `ammoInventoryType`.
    pub inventory_type: u32,
}

/// One avoiding target of a cast: whose roll it was, what the roll said, and — only for
/// [`SPELL_MISS_REFLECT`] — how the reflected cast then landed on the original caster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpellMiss {
    /// The avoiding unit. Written as a FULL 8-byte guid, not packed.
    pub target: u64,
    /// The `SPELL_MISS_*` condition.
    pub condition: u8,
    /// The reflected cast's own `SPELL_MISS_*` outcome. Written only when `condition` is
    /// [`SPELL_MISS_REFLECT`].
    pub reflect_result: u8,
}

/// `SMSG_SPELL_START` — a cast has begun; the client raises its cast bar.
///
/// `cast_source` is the cast item for an item cast and the caster otherwise, and is never zero:
/// the client matches its pending cast by this guid and leaves the spell bar locked forever if no
/// confirmation matches. `caster` is written as an EMPTY packed guid when the true caster is a
/// gameobject — pass `0` for that case.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendSpellStart`.
#[must_use]
pub fn spell_start(
    cast_source: u64,
    caster: u64,
    spell: u32,
    flags: u16,
    timer_ms: u32,
    targets: SpellCastTargets<'_>,
    ammo: Ammo,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8 + 8 + 4 + 2 + 4);
    write_packed_guid(cast_source, &mut body);
    write_packed_guid(caster, &mut body);
    body.extend_from_slice(&spell.to_le_bytes());
    body.extend_from_slice(&flags.to_le_bytes());
    body.extend_from_slice(&timer_ms.to_le_bytes());
    targets.write(&mut body);
    write_ammo(flags, ammo, &mut body);
    (SMSG_SPELL_START, body)
}

/// `SMSG_SPELL_GO` — a cast has landed, with everyone it struck and everyone who avoided it.
///
/// `hits` and `misses` are clamped to [`MAX_SPELL_GO_TARGETS`], matching upstream's own drop of
/// the overflow; both target lists write FULL 8-byte guids, unlike the packed guids in the head.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendSpellGo` + `Spell::WriteSpellGoTargets`.
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "the SPELL_GO body carries the cast source, the caster, both target lists and both \
              cast-flag riders; grouping them into a struct would only move the same fields"
)]
pub fn spell_go(
    cast_source: u64,
    caster: u64,
    spell: u32,
    flags: u16,
    hits: &[u64],
    misses: &[SpellMiss],
    targets: SpellCastTargets<'_>,
    ammo: Ammo,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(53);
    write_packed_guid(cast_source, &mut body);
    write_packed_guid(caster, &mut body);
    body.extend_from_slice(&spell.to_le_bytes());
    body.extend_from_slice(&flags.to_le_bytes());

    let hits = hits
        .get(..hits.len().min(MAX_SPELL_GO_TARGETS))
        .unwrap_or(hits);
    let misses = misses
        .get(..misses.len().min(MAX_SPELL_GO_TARGETS))
        .unwrap_or(misses);
    // Both lengths are clamped just above, so neither cast can truncate.
    #[expect(clippy::cast_possible_truncation)]
    body.push(hits.len() as u8);
    for hit in hits {
        body.extend_from_slice(&hit.to_le_bytes());
    }
    #[expect(clippy::cast_possible_truncation)]
    body.push(misses.len() as u8);
    for miss in misses {
        body.extend_from_slice(&miss.target.to_le_bytes());
        body.push(miss.condition);
        if miss.condition == SPELL_MISS_REFLECT {
            body.push(miss.reflect_result);
        }
    }

    targets.write(&mut body);
    write_ammo(flags, ammo, &mut body);
    (SMSG_SPELL_GO, body)
}

/// The projectile block, written only when the flags word carries [`CAST_FLAG_AMMO`].
fn write_ammo(flags: u16, ammo: Ammo, out: &mut Vec<u8>) {
    if flags & CAST_FLAG_AMMO != 0 {
        out.extend_from_slice(&ammo.display_id.to_le_bytes());
        out.extend_from_slice(&ammo.inventory_type.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Ammo, CAST_FLAG_AMMO, CAST_FLAG_UNKNOWN2, CAST_FLAG_UNKNOWN9, MAX_SPELL_GO_TARGETS,
        SPELL_MISS_REFLECT, SpellCastTargets, SpellMiss, TARGET_FLAG_DEST_LOCATION,
        TARGET_FLAG_SOURCE_LOCATION, TARGET_FLAG_UNIT, spell_go, spell_start,
    };
    use crate::opcodes::{SMSG_SPELL_GO, SMSG_SPELL_START};

    /// upstream: `Spell::SendSpellStart` — packed cast source, packed caster, `uint32` spell,
    /// `uint16` flags, `uint32` timer, then the targets block. No ammo without `CAST_FLAG_AMMO`.
    #[test]
    fn spell_start_writes_the_head_then_the_targets_block() {
        // Arrange / Act
        let (opcode, body) = spell_start(
            0x0000_0000_0000_00C8,
            0x0000_0000_0000_00C8,
            133,
            CAST_FLAG_UNKNOWN2,
            1500,
            SpellCastTargets::unit(0x0000_0000_0000_002A),
            Ammo::default(),
        );

        // Assert
        assert_eq!(opcode, SMSG_SPELL_START);
        let mut expected = Vec::new();
        expected.extend_from_slice(&[0x01, 0xC8]); // packed cast source: byte 0 only
        expected.extend_from_slice(&[0x01, 0xC8]); // packed caster
        expected.extend_from_slice(&133_u32.to_le_bytes());
        expected.extend_from_slice(&2_u16.to_le_bytes()); // CAST_FLAG_UNKNOWN2
        expected.extend_from_slice(&1500_u32.to_le_bytes());
        expected.extend_from_slice(&2_u16.to_le_bytes()); // TARGET_FLAG_UNIT
        expected.extend_from_slice(&[0x01, 0x2A]); // packed unit target
        assert_eq!(body, expected);
    }

    /// The projectile pair rides the tail — AFTER the targets block, not before it.
    ///
    /// upstream: `Spell::SendSpellStart` — `data << m_targets;` then
    /// `if (castFlags & CAST_FLAG_AMMO) WriteAmmoToPacket(data);`.
    #[test]
    fn the_ammo_pair_follows_the_targets_block() {
        // Arrange / Act
        let (_, body) = spell_start(
            0xC8,
            0xC8,
            2764,
            CAST_FLAG_UNKNOWN2 | CAST_FLAG_AMMO,
            0,
            SpellCastTargets::unit(0x2A),
            Ammo {
                display_id: 5996,
                inventory_type: 24,
            },
        );

        // Assert: the last eight bytes are the pair, and the target guid is still in front of it.
        assert_eq!(
            body.get(body.len() - 8..),
            Some(
                [5996_u32.to_le_bytes(), 24_u32.to_le_bytes()]
                    .concat()
                    .as_slice()
            )
        );
        assert_eq!(
            body.get(body.len() - 10..body.len() - 8),
            Some(&[0x01, 0x2A][..])
        );
    }

    /// upstream: `Spell::WriteSpellGoTargets` — `uint8` hit count, FULL 8-byte hit guids, `uint8`
    /// miss count, then per avoider a full guid + condition byte.
    #[test]
    fn spell_go_writes_full_guids_in_both_target_lists() {
        // Arrange / Act
        let (opcode, body) = spell_go(
            0xC8,
            0xC8,
            133,
            CAST_FLAG_UNKNOWN9,
            &[0x2A, 0x2B],
            &[SpellMiss {
                target: 0x2C,
                condition: 1, // SPELL_MISS_MISS
                reflect_result: 0,
            }],
            SpellCastTargets::unit(0x2A),
            Ammo::default(),
        );

        // Assert
        assert_eq!(opcode, SMSG_SPELL_GO);
        let mut expected = Vec::new();
        expected.extend_from_slice(&[0x01, 0xC8]); // packed cast source
        expected.extend_from_slice(&[0x01, 0xC8]); // packed caster
        expected.extend_from_slice(&133_u32.to_le_bytes());
        expected.extend_from_slice(&0x100_u16.to_le_bytes()); // CAST_FLAG_UNKNOWN9
        expected.push(2); // hit count
        expected.extend_from_slice(&0x2A_u64.to_le_bytes());
        expected.extend_from_slice(&0x2B_u64.to_le_bytes());
        expected.push(1); // miss count
        expected.extend_from_slice(&0x2C_u64.to_le_bytes());
        expected.push(1); // SPELL_MISS_MISS
        expected.extend_from_slice(&2_u16.to_le_bytes()); // TARGET_FLAG_UNIT
        expected.extend_from_slice(&[0x01, 0x2A]);
        assert_eq!(body, expected);
    }

    /// The miss conditions are the `SpellMissInfo` enum's ordinals, and only the LAST of them
    /// takes a second byte. Every golden below names [`SPELL_MISS_REFLECT`] symbolically, so they
    /// all pass just as happily with the wrong number in it — this is the one that says which
    /// number, and it was written after shipping 5 (`SPELL_MISS_BLOCK`) here.
    ///
    /// upstream: classic/src/game/Globals/SharedDefines.h `SpellMissInfo` (:485-496).
    #[test]
    fn the_reflect_condition_is_the_last_ordinal_not_the_block_one() {
        assert_eq!(SPELL_MISS_REFLECT, 11);
    }

    /// A reflected miss writes a SECOND byte after its condition. This is the byte the typed model
    /// could not carry, and its absence shifts every following field — starting with the
    /// `SpellCastTargets` flags word — one byte early.
    ///
    /// upstream: `Spell::WriteSpellGoTargets` — `if (ihit.missCondition == SPELL_MISS_REFLECT)
    /// data << uint8(ihit.reflectResult);`.
    #[test]
    fn a_reflected_miss_carries_its_reflect_result_byte() {
        // Arrange / Act
        let reflect = SpellMiss {
            target: 0x2C,
            condition: SPELL_MISS_REFLECT,
            reflect_result: 2, // SPELL_MISS_RESIST on the bounce
        };
        let plain = SpellMiss {
            condition: 1,
            ..reflect
        };
        let go = |miss| {
            spell_go(
                0xC8,
                0xC8,
                133,
                CAST_FLAG_UNKNOWN9,
                &[],
                &[miss],
                SpellCastTargets::unit(0x2A),
                Ammo::default(),
            )
            .1
        };

        // Assert: exactly one byte longer, and it is the reflect result sitting right after the
        // condition — with the targets block starting one byte later than in the plain case.
        let (reflected, plain) = (go(reflect), go(plain));
        assert_eq!(reflected.len(), plain.len() + 1);
        let condition_at = 2 + 2 + 4 + 2 + 1 + 1 + 8;
        assert_eq!(reflected.get(condition_at), Some(&SPELL_MISS_REFLECT));
        assert_eq!(reflected.get(condition_at + 1), Some(&2));
        assert_eq!(
            reflected.get(condition_at + 2..condition_at + 4),
            Some(&2_u16.to_le_bytes()[..]),
            "the targets block follows the reflect byte"
        );
        assert_eq!(
            plain.get(condition_at + 1..condition_at + 3),
            Some(&2_u16.to_le_bytes()[..]),
            "and without it, one byte earlier"
        );
    }

    /// Both counts are `uint8` and upstream drops the overflow rather than wrapping.
    ///
    /// upstream: `Spell::WriteSpellGoTargets` — `hit = std::min(hit, 255u);` and the miss loop's
    /// `if (missCounter >= 255) break;`.
    #[test]
    fn the_target_lists_clamp_at_255_instead_of_wrapping() {
        // Arrange: 300 of each — `len() as u8` would announce 44.
        let hits: Vec<u64> = (0..300).collect();
        let misses: Vec<SpellMiss> = (0..300)
            .map(|n| SpellMiss {
                target: n,
                condition: 1,
                reflect_result: 0,
            })
            .collect();

        // Act
        let (_, body) = spell_go(
            0xC8,
            0xC8,
            133,
            CAST_FLAG_UNKNOWN9,
            &hits,
            &misses,
            SpellCastTargets::unit(0x2A),
            Ammo::default(),
        );

        // Assert: the count byte says 255 and exactly 255 guids follow it.
        let hit_count_at = 2 + 2 + 4 + 2;
        assert_eq!(body.get(hit_count_at), Some(&255));
        let miss_count_at = hit_count_at + 1 + MAX_SPELL_GO_TARGETS * 8;
        assert_eq!(body.get(miss_count_at), Some(&255));
        assert_eq!(
            body.len(),
            miss_count_at + 1 + MAX_SPELL_GO_TARGETS * 9 + 2 + 2,
            "255 hits, 255 miss (guid + condition) pairs, then the targets block"
        );
    }

    /// The two location flags write three raw floats each, source before destination.
    ///
    /// upstream: `SpellCastTargets::write` — `data << m_srcPos.x << m_srcPos.y << m_srcPos.z;`
    /// then the same for `m_destPos`.
    #[test]
    fn the_location_flags_write_source_then_destination() {
        // Arrange / Act
        let (_, body) = spell_start(
            0xC8,
            0xC8,
            133,
            CAST_FLAG_UNKNOWN2,
            0,
            SpellCastTargets {
                target_flags: TARGET_FLAG_SOURCE_LOCATION | TARGET_FLAG_DEST_LOCATION,
                source: (1.0, 2.0, 3.0),
                dest: (4.0, 5.0, 6.0),
                ..SpellCastTargets::default()
            },
            Ammo::default(),
        );

        // Assert: no guid at all — neither location bit is in the guid group.
        let mut expected = Vec::new();
        expected.extend_from_slice(&[0x01, 0xC8, 0x01, 0xC8]);
        expected.extend_from_slice(&133_u32.to_le_bytes());
        expected.extend_from_slice(&CAST_FLAG_UNKNOWN2.to_le_bytes());
        expected.extend_from_slice(&0_u32.to_le_bytes());
        // The mask is a `u32` field written as `uint16` — two bytes, not four.
        let mask = TARGET_FLAG_SOURCE_LOCATION | TARGET_FLAG_DEST_LOCATION;
        expected.extend_from_slice(
            &u16::try_from(mask)
                .expect("both bits are low")
                .to_le_bytes(),
        );
        for v in [1.0_f32, 2.0, 3.0, 4.0, 5.0, 6.0] {
            expected.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(body, expected);
    }

    /// A `TARGET_FLAG_UNIT` bit with a zero guid still writes a guid — the single `0x00` mask byte
    /// an empty packed guid is — not nothing.
    ///
    /// upstream: `SpellCastTargets::write` — the `else data << uint8(0);` arm, which is what
    /// `ObjectGuid().WriteAsPacked()` also produces.
    #[test]
    fn an_empty_unit_target_still_writes_its_mask_byte() {
        // Arrange / Act
        let (_, body) = spell_start(
            0xC8,
            0xC8,
            133,
            CAST_FLAG_UNKNOWN2,
            0,
            SpellCastTargets::unit(0),
            Ammo::default(),
        );

        // Assert
        assert_eq!(body.last(), Some(&0x00));
        assert_eq!(
            body.get(body.len() - 3..body.len() - 1),
            Some(
                &u16::try_from(TARGET_FLAG_UNIT)
                    .expect("a low bit")
                    .to_le_bytes()[..]
            )
        );
    }
}
