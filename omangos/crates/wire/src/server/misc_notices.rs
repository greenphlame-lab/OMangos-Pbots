//! Four notices with no family of their own: the dispel log, the saved-raid list, the pet
//! untrain confirmation and the chat spam-filter records.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_SPELLDISPELLOG` `0x27B` | packed victim + packed caster + `u32` count + `u32` per spell |
//! | `SMSG_DISPEL_FAILED` `0x262` | `u64` caster + `u64` victim + `u32` per spell, no count |
//! | `SMSG_RAID_INSTANCE_INFO` `0x2CC` | `u32` count + per entry `u32` map, `u32` seconds left, `u32` instance |
//! | `SMSG_PET_UNLEARN_CONFIRM` `0x2F1` | `u64` pet guid + `u32` reset cost |
//! | `SMSG_EXPECTED_SPAM_RECORDS` `0x332` | `u32` count + one cstring per record |
//!
//! ## Two guid conventions, one module
//!
//! `SMSG_SPELLDISPELLOG` writes both of its guids with `GetPackGUID()`, while
//! `SMSG_PET_UNLEARN_CONFIRM` writes a full `ObjectGuid`. The reserve hints do not distinguish
//! them — the dispel log reserves `8 + 8 + 4 + count * 4` for two guids it then packs — so the
//! width has to come from the `<<` itself, which is why each builder here is transcribed
//! separately rather than sharing a guid helper.
//!
//! upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EvaluateResultLists` (:2580-2589),
//! classic/src/game/Entities/Player.cpp `Player::SendRaidInfo` (:15432-15457) and
//! `Player::SendPetUntrainConfirm` (:7794-7802), and
//! classic/src/game/Server/WorldSession.cpp `WorldSession::SendExpectedSpamRecords` (:856-867).

use crate::opcodes::{
    SMSG_DISPEL_FAILED, SMSG_EXPECTED_SPAM_RECORDS, SMSG_PET_UNLEARN_CONFIRM,
    SMSG_RAID_INSTANCE_INFO, SMSG_SPELLDISPELLOG, ServerOpcode,
};
use crate::write_packed_guid;

/// One permanently-bound raid the player is saved to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RaidBind {
    /// The instance's map id.
    pub map: u32,
    /// Seconds until the save resets — `GetResetTime() - time(nullptr)`, already relative.
    pub seconds_remaining: u32,
    /// The instance id.
    pub instance: u32,
}

/// Builds `SMSG_SPELLDISPELLOG` — which auras a dispel stripped.
///
/// Both guids are PACKED. The reserve hint counts eight bytes for each, which they will not
/// usually occupy.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EvaluateResultLists` (:2581-2587) —
/// `data << unitTarget->GetPackGUID(); data << m_caster->GetPackGUID(); data << uint32(count);`
/// then `data << uint32(dispelledHolder->GetId());` per entry.
#[must_use]
pub fn spell_dispel_log(victim: u64, caster: u64, spells: &[u32]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + 4 + 4 + spells.len() * 4);
    write_packed_guid(victim, &mut body);
    write_packed_guid(caster, &mut body);
    body.extend_from_slice(
        &u32::try_from(spells.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    for spell in spells {
        body.extend_from_slice(&spell.to_le_bytes());
    }
    (SMSG_SPELLDISPELLOG, body)
}

/// Builds `SMSG_DISPEL_FAILED` — the auras a dispel tried and failed to strip (Vile Poisons'
/// resist-dispel chance).
///
/// Unlike the dispel log, both guids are FULL `ObjectGuid`s and the victim comes SECOND; there is
/// no count — the spell ids run to the end of the packet.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EvaluateResultLists` (:2609-2618) —
/// `data << m_caster->GetObjectGuid(); data << unitTarget->GetObjectGuid();` then
/// `data << uint32(*j);` per failed spell.
#[must_use]
pub fn dispel_failed(caster: u64, victim: u64, spells: &[u32]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8 + 8 + spells.len() * 4);
    body.extend_from_slice(&caster.to_le_bytes());
    body.extend_from_slice(&victim.to_le_bytes());
    for spell in spells {
        body.extend_from_slice(&spell.to_le_bytes());
    }
    (SMSG_DISPEL_FAILED, body)
}

/// Builds `SMSG_RAID_INSTANCE_INFO` — every permanent raid save the player holds.
///
/// The reference writes a placeholder count, appends the entries, then back-patches the count with
/// `data.put<uint32>(p_counter, counter)`; only PERMANENT binds are counted, so the number is the
/// entries actually written and never the size of the bind map.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendRaidInfo` (:15436-15455).
#[must_use]
pub fn raid_instance_info(binds: &[RaidBind]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + binds.len() * 12);
    body.extend_from_slice(&u32::try_from(binds.len()).unwrap_or(u32::MAX).to_le_bytes());
    for bind in binds {
        body.extend_from_slice(&bind.map.to_le_bytes());
        body.extend_from_slice(&bind.seconds_remaining.to_le_bytes());
        body.extend_from_slice(&bind.instance.to_le_bytes());
    }
    (SMSG_RAID_INSTANCE_INFO, body)
}

/// Builds `SMSG_PET_UNLEARN_CONFIRM` — the pet's guid and what a talent reset would cost.
///
/// A FULL eight-byte guid here, unlike [`spell_dispel_log`]'s packed pair.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendPetUntrainConfirm` (:7798-7800) —
/// `WorldPacket data(SMSG_PET_UNLEARN_CONFIRM, (8 + 4)); data << ObjectGuid(pet->GetObjectGuid());
/// data << uint32(pet->resetTalentsCost());`
#[must_use]
pub fn pet_unlearn_confirm(pet: u64, reset_cost: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&pet.to_le_bytes());
    body.extend_from_slice(&reset_cost.to_le_bytes());
    (SMSG_PET_UNLEARN_CONFIRM, body)
}

/// Builds `SMSG_EXPECTED_SPAM_RECORDS` — the chat spam-filter patterns the client applies.
///
/// upstream: classic/src/game/Server/WorldSession.cpp `WorldSession::SendExpectedSpamRecords`
/// (:860-864) — `data << (uint32) spamRecords.size();` then `data << record;` per entry.
#[must_use]
pub fn expected_spam_records(records: &[String]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + records.iter().map(|r| r.len() + 1).sum::<usize>());
    body.extend_from_slice(
        &u32::try_from(records.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    for record in records {
        body.extend_from_slice(record.as_bytes());
        body.push(0);
    }
    (SMSG_EXPECTED_SPAM_RECORDS, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The failed-dispel notice writes the caster FIRST, both guids at full width, and no count.
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EvaluateResultLists` (:2611-2616)
    #[test]
    fn the_dispel_failed_notice_writes_full_guids_caster_first_and_no_count() {
        let (opcode, body) = dispel_failed(0x2A, 0x1B, &[2818]);

        assert_eq!(opcode, SMSG_DISPEL_FAILED);
        let mut expected = Vec::new();
        expected.extend_from_slice(&0x2A_u64.to_le_bytes());
        expected.extend_from_slice(&0x1B_u64.to_le_bytes());
        expected.extend_from_slice(&2818_u32.to_le_bytes());
        assert_eq!(body, expected);
    }

    /// Both dispel-log guids are packed, so a guid with high zero octets shrinks. Asserted as
    /// exact bytes: a full-width pair would make this body eight bytes longer.
    #[test]
    fn the_dispel_log_packs_both_of_its_guids() {
        // Arrange / Act: two low guids — one significant byte each under packing.
        let (opcode, body) = spell_dispel_log(0x2A, 0x1B, &[552, 988]);

        // Assert
        assert_eq!(opcode, SMSG_SPELLDISPELLOG);
        let mut want = Vec::new();
        want.extend_from_slice(&[0x01, 0x2A]); // mask + one byte
        want.extend_from_slice(&[0x01, 0x1B]);
        want.extend_from_slice(&2_u32.to_le_bytes());
        want.extend_from_slice(&552_u32.to_le_bytes());
        want.extend_from_slice(&988_u32.to_le_bytes());
        assert_eq!(body, want);
        assert_eq!(body.len(), 16, "not the 8 + 8 + 4 + 8 the reserve suggests");
    }

    /// An empty dispel list still writes its zero count — the reference only reaches this builder
    /// with a non-empty list, but the count is written unconditionally once it does.
    #[test]
    fn a_dispel_log_with_no_spells_is_just_the_guids_and_a_zero() {
        // Arrange / Act
        let (_, body) = spell_dispel_log(0x2A, 0x1B, &[]);

        // Assert
        assert_eq!(body.len(), 2 + 2 + 4);
        assert_eq!(body.get(4..8), Some(&0_u32.to_le_bytes()[..]));
    }

    /// Three words per bind, count first — and the count is the number of entries written, which
    /// upstream back-patches after filtering out non-permanent binds.
    #[test]
    fn the_raid_list_is_a_count_then_three_words_per_bind() {
        // Arrange / Act
        let (opcode, body) = raid_instance_info(&[
            RaidBind {
                map: 409,
                seconds_remaining: 3_600,
                instance: 7,
            },
            RaidBind {
                map: 469,
                seconds_remaining: 60,
                instance: 9,
            },
        ]);

        // Assert
        assert_eq!(opcode, SMSG_RAID_INSTANCE_INFO);
        assert_eq!(body.len(), 4 + 2 * 12);
        assert_eq!(body.get(0..4), Some(&2_u32.to_le_bytes()[..]), "count");
        assert_eq!(body.get(4..8), Some(&409_u32.to_le_bytes()[..]), "map");
        assert_eq!(body.get(8..12), Some(&3_600_u32.to_le_bytes()[..]), "left");
        assert_eq!(body.get(12..16), Some(&7_u32.to_le_bytes()[..]), "instance");
        assert_eq!(body.get(16..20), Some(&469_u32.to_le_bytes()[..]), "second");
    }

    /// No saves is a lone zero word, not an empty body.
    #[test]
    fn no_raid_saves_is_a_zero_count() {
        assert_eq!(raid_instance_info(&[]).1, 0_u32.to_le_bytes().to_vec());
    }

    /// The pet confirmation carries a FULL guid — the six zero octets a packed encoding would
    /// have removed are still here.
    #[test]
    fn the_pet_confirmation_guid_is_not_packed() {
        // Arrange / Act
        let (opcode, body) = pet_unlearn_confirm(0x2A, 100_000);

        // Assert
        assert_eq!(opcode, SMSG_PET_UNLEARN_CONFIRM);
        assert_eq!(body.len(), 12, "8 + 4");
        assert_eq!(body.get(0..8), Some(&[0x2A, 0, 0, 0, 0, 0, 0, 0][..]));
        assert_eq!(body.get(8..12), Some(&100_000_u32.to_le_bytes()[..]));
    }

    /// Each spam record is a null-terminated string, counted first.
    #[test]
    fn spam_records_are_counted_then_null_terminated() {
        // Arrange / Act
        let (opcode, body) = expected_spam_records(&["ab".to_owned(), String::new()]);

        // Assert
        assert_eq!(opcode, SMSG_EXPECTED_SPAM_RECORDS);
        let mut want = Vec::new();
        want.extend_from_slice(&2_u32.to_le_bytes());
        want.extend_from_slice(b"ab\0");
        want.push(0); // an empty record is its terminator alone
        assert_eq!(body, want);
    }
}
