//! The pet family: the action-bar/spellbook snapshot, one feedback byte, and the seven client
//! verbs that drive a controlled pet or charm.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_CANCEL_AURA` `0x136` | in | `u32` spell id |
//! | `CMSG_PET_NAME_QUERY` `0x52` | in | `u32` pet number + `u64` pet guid |
//! | `SMSG_PET_NAME_QUERY_RESPONSE` `0x53` | out | `u32` pet number, cstring name, `u32` name timestamp |
//! | `CMSG_PET_SET_ACTION` `0x174` | in | `u64` pet + one or two (`u32` position, `u32` data) pairs |
//! | `CMSG_PET_ACTION` `0x175` | in | `u64` pet + `u32` data + `u64` target |
//! | `CMSG_PET_ABANDON` `0x176` | in | `u64` pet |
//! | `CMSG_PET_RENAME` `0x177` | in | `u64` pet + cstring name |
//! | `SMSG_PET_NAME_INVALID` `0x178` | out | **empty** |
//! | `SMSG_PET_SPELLS` `0x179` | out | `u64` pet (+ everything below, or nothing if the pet is `0`) |
//! | `CMSG_PET_CANCEL_AURA` `0x26B` | in | `u64` pet + `u32` spell id |
//! | `SMSG_PET_MODE` `0x17A` | out | `u64` pet + `u32` mode flags |
//! | `SMSG_PET_TAME_FAILURE` `0x173` | out | `u8` reason |
//! | `SMSG_PET_ACTION_FEEDBACK` `0x2C6` | out | `u8` reason |
//! | `SMSG_PET_CAST_FAILED` `0x138` | out | `u32` spell, `u8` status, then `u8` reason on a failure |
//! | `CMSG_PET_STOP_ATTACK` `0x2EA` | in | `u64` pet |
//! | `CMSG_PET_UNLEARN` `0x2F0` | in | `u64` pet (see [`super::gossip`]) |
//!
//! ## `SMSG_PET_SPELLS` is built by two helper functions, not inline
//!
//! `Player::PetSpellInitialize`, `Player::PossessSpellInitialize` and `Player::CharmSpellInitialize`
//! each construct this packet, and all three delegate the action bar and the cooldowns to
//! `CharmInfo::BuildActionBar` and `Unit::CharmCooldownInitialize` rather than writing them inline.
//! Transcribed together, the three builders share one shape:
//!
//! ```text
//! u64 petGuid
//! u32 0                                    // "duration" — always 0 for a real pet
//! u8 reactState, u8 commandState, u16 0    // OR the same 4 bytes as two zero u32s (possess)
//! u32 × 10                                 // CharmInfo::BuildActionBar: PetActionBar[i].packedData
//! u8 spellCount, then that many u32         // the pet's known spells, packed the same way
//! u8 cdCount, then that many                // Unit::CharmCooldownInitialize
//!   { u16 spellId, u16 category, u32 spellCdMs, u32 catCdMs }
//! ```
//!
//! `PossessSpellInitialize` writes its four leading state bytes as two `uint32(0)`s rather than
//! `u8+u8+u16`, but the bytes on the wire are identical (all zero either way) — not a different
//! layout, just a different way of spelling the same four zero bytes.
//!
//! **The empty/teardown form is different, not a special case of this one**:
//! `Player::RemovePetActionBar` sends `WorldPacket data(SMSG_PET_SPELLS, 8); data <<
//! ObjectGuid();` — eight bytes total, a zero guid and nothing after it. [`pet_spells_clear`]
//! models that separately rather than as `pet_spells(0, ..)` with empty everything, because the
//! reference genuinely stops after the guid instead of writing zeroed react/command/bar bytes.
//!
//! `Unit::CharmCooldownInitialize` writes `u8` count and `u16 spellId` per entry (12 bytes) — the
//! layout the real 1.12 client's own parser expects. **This is a real CMaNGOS/vmangos divergence,
//! not a formatting choice**: vmangos's `Unit::WritePetSpellsCooldown` writes `u16` count and
//! `u32 spellId` per entry (14 bytes) instead — the later-expansion layout, which a real 1.12
//! client mis-parses. benilla follows vmangos (see its own arbitration comment in
//! `crate::messages::pet::read_cooldown_block`, which resolves the ambiguity by measuring the
//! tail length rather than picking a side) — so this is a place benilla's own parser would
//! misread bytes CMaNGOS sends, if it were ever asked to. CMaNGOS already writes the client-correct
//! form, so there is nothing to fix on our side, only to transcribe faithfully. Recorded in
//! `crates/wire/FORK.md` under "Divergences found so far".
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::PetSpellInitialize` (:16642-16680),
//! `Player::PossessSpellInitialize` (:16682-16700), `Player::RemovePetActionBar` (:16775-16780);
//! classic/src/game/Entities/Unit.cpp `CharmInfo::BuildActionBar` (:9784-9787),
//! `Unit::CharmCooldownInitialize` (:12522-12551).

use std::io;

use crate::opcodes::{
    SMSG_PET_ACTION_FEEDBACK, SMSG_PET_CAST_FAILED, SMSG_PET_MODE, SMSG_PET_NAME_INVALID,
    SMSG_PET_NAME_QUERY_RESPONSE, SMSG_PET_SPELLS, SMSG_PET_TAME_FAILURE, ServerOpcode,
};
use crate::primitives::{read_cstring, read_u32_le, read_u64_le};

/// Builds `SMSG_PET_NAME_INVALID` — the rename refusal, with **no body at all**.
///
/// Unlike its neighbour `SMSG_PET_ACTION_FEEDBACK`, which carries a reason byte, this one says
/// only that the name was rejected: the reference gives the client no reason code and no string.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::SendPetNameInvalid`
/// (:810-814) — `WorldPacket data(SMSG_PET_NAME_INVALID, 0); SendPacket(data);`
#[must_use]
pub fn pet_name_invalid() -> (ServerOpcode, Vec<u8>) {
    (SMSG_PET_NAME_INVALID, Vec::new())
}

/// `MAX_UNIT_ACTION_BAR_INDEX` — ten action-bar slots. upstream: classic/src/game/Entities/Unit.h
/// (`ACTION_BAR_INDEX_END(10) - ACTION_BAR_INDEX_START(0)`, :866-872).
pub const MAX_UNIT_ACTION_BAR_INDEX: usize = 10;

/// `ActionFeedback` — `SMSG_PET_ACTION_FEEDBACK`'s reason byte.
/// upstream: classic/src/game/Entities/Pet.h `enum ActionFeedback` (:105-111).
pub mod pet_feedback {
    /// `FEEDBACK_PET_DEAD`.
    pub const PET_DEAD: u8 = 1;
    /// `FEEDBACK_NOTHING_TO_ATT`.
    pub const NOTHING_TO_ATTACK: u8 = 2;
    /// `FEEDBACK_CANT_ATT_TARGET`.
    pub const CANT_ATTACK_TARGET: u8 = 3;
}

/// One running cooldown in the trailing block. upstream: `Unit::CharmCooldownInitialize`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PetSpellCooldown {
    /// `cdData->GetSpellId()` — a `u16` on the wire (the client-correct layout).
    pub spell_id: u16,
    /// `cdData->GetCategory()`.
    pub category: u16,
    /// Remaining spell-category cooldown, in milliseconds; `0` if not on cooldown.
    pub spell_cd_ms: u32,
    /// Remaining category cooldown, in milliseconds — with `0x0800_0000` OR-ed in when the
    /// cooldown is permanent (`cdData->IsPermanent()`).
    pub category_cd_ms: u32,
}

/// `SMSG_PET_SPELLS` — the populated form: a real pet, a possessed unit, or a charm.
///
/// `react`/`command` are the raw `ActiveStates`/`ReactStates`/`CommandStates` bytes the reference
/// writes (`0` for both on a possessed unit, whose builder never reads a real react/command
/// state). `action_bar` is `CharmInfo::PetActionBar`'s ten packed words, verbatim.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::PetSpellInitialize` (:16642-16680).
#[must_use]
pub fn pet_spells(
    pet: u64,
    react: u8,
    command: u8,
    action_bar: [u32; MAX_UNIT_ACTION_BAR_INDEX],
    spells: &[u32],
    cooldowns: &[PetSpellCooldown],
) -> (ServerOpcode, Vec<u8>) {
    let mut body =
        Vec::with_capacity(8 + 4 + 4 + 40 + 1 + spells.len() * 4 + 1 + cooldowns.len() * 12);
    body.extend_from_slice(&pet.to_le_bytes());
    body.extend_from_slice(&0_u32.to_le_bytes()); // "duration" — always 0 for a real pet
    body.push(react);
    body.push(command);
    body.extend_from_slice(&0_u16.to_le_bytes());
    for word in action_bar {
        body.extend_from_slice(&word.to_le_bytes());
    }
    body.push(u8::try_from(spells.len()).unwrap_or(u8::MAX));
    for &spell in spells {
        body.extend_from_slice(&spell.to_le_bytes());
    }
    body.push(u8::try_from(cooldowns.len()).unwrap_or(u8::MAX));
    for cd in cooldowns {
        body.extend_from_slice(&cd.spell_id.to_le_bytes());
        body.extend_from_slice(&cd.category.to_le_bytes());
        body.extend_from_slice(&cd.spell_cd_ms.to_le_bytes());
        body.extend_from_slice(&cd.category_cd_ms.to_le_bytes());
    }
    (SMSG_PET_SPELLS, body)
}

/// `SMSG_PET_SPELLS` — the teardown form: a lone zero guid, eight bytes, nothing after it.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::RemovePetActionBar` (:16775-16780) —
/// `WorldPacket data(SMSG_PET_SPELLS, 8); data << ObjectGuid();`
#[must_use]
pub fn pet_spells_clear() -> (ServerOpcode, Vec<u8>) {
    (SMSG_PET_SPELLS, 0_u64.to_le_bytes().to_vec())
}

/// `SMSG_PET_ACTION_FEEDBACK` — one reason byte for a refused pet order.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendPetActionFeedback` (:9863-9872) —
/// `WorldPacket data(SMSG_PET_ACTION_FEEDBACK, 1); data << uint8(msg);`
#[must_use]
pub fn pet_action_feedback(reason: u8) -> (ServerOpcode, Vec<u8>) {
    (SMSG_PET_ACTION_FEEDBACK, vec![reason])
}

/// `SMSG_PET_CAST_FAILED` — a controlled pet's cast was refused. `reason` is the
/// `SpellCastResult` byte (`u32 spell, u8 2, u8 reason`); `None` is the "do not report" form a spell
/// carrying `SPELL_ATTR_EX2_DO_NOT_REPORT_SPELL_FAILURE` answers with, the status byte `0` and no
/// reason, as `Spell::SendCastResult` writes for that attribute. No argument words follow the
/// reason: the pet's twin of `SMSG_CAST_RESULT` carries none.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendCastResult` (:3844-3899, the
/// `isPetCastResult` recipient); the layout VERIFIED against vmangos
/// `WorldPackets::Pet::PetCastFailed::AppendBodyTo` (`Server/Packets/Pet.cpp:127-132`)
#[must_use]
pub fn pet_cast_failed(spell: u32, reason: Option<u8>) -> (ServerOpcode, Vec<u8>) {
    /// `SPELL_RESULT_STATUS_FAIL`, the status byte of a refusal.
    const STATUS_FAIL: u8 = 2;
    let mut body = Vec::with_capacity(6);
    body.extend_from_slice(&spell.to_le_bytes());
    match reason {
        Some(reason) => body.extend_from_slice(&[STATUS_FAIL, reason]),
        None => body.push(0),
    }
    (SMSG_PET_CAST_FAILED, body)
}

/// `SMSG_PET_MODE` — the pet's react/command mode flags changed.
///
/// upstream: classic/src/game/Entities/Pet.cpp `Pet::SetModeFlags` (:2228-2231) —
/// `WorldPacket data(SMSG_PET_MODE, 12); data << GetObjectGuid(); data << uint32(m_petModeFlags);`
#[must_use]
pub fn pet_mode(pet: u64, mode_flags: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&pet.to_le_bytes());
    body.extend_from_slice(&mode_flags.to_le_bytes());
    (SMSG_PET_MODE, body)
}

/// `SMSG_PET_TAME_FAILURE` — a taming attempt was refused. One byte, and nothing else.
///
/// The reason is `uint8(reason)` straight from `PetTameFailureReason` with no validation, so it
/// stays a `u8` here rather than a closed enum.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendPetTameFailure` (:12453-12458) —
/// `WorldPacket data(SMSG_PET_TAME_FAILURE, 1); data << uint8(reason);`
#[must_use]
pub fn pet_tame_failure(reason: u8) -> (ServerOpcode, Vec<u8>) {
    (SMSG_PET_TAME_FAILURE, vec![reason])
}

/// Parses `CMSG_CANCEL_AURA`'s body: the spell id to cancel.
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandleCancelAuraOpcode`
/// (:412-415) — `uint32 spellId; recvPacket >> spellId;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the four bytes it must carry.
pub fn read_cancel_aura(body: &[u8]) -> io::Result<u32> {
    read_u32_le(&mut &body[..])
}

/// A parsed `CMSG_PET_SET_ACTION`: which pet, and one or two (position, data) slot writes. A
/// second entry means the client is MOVING a command/reaction button (swapping two slots); a lone
/// entry sets or clears one spell slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PetSetAction {
    /// The controlled unit whose bar is being edited.
    pub pet: u64,
    /// One entry for a plain set, two for a command/reaction move — decided purely by the body's
    /// length (`24` bytes means two), never by a count field on the wire.
    pub slots: Vec<(u32, u32)>,
}

/// Parses `CMSG_PET_SET_ACTION`'s body. The reference reads a fixed one-or-two-slot body, decided
/// entirely by the packet's total size: `uint8 count = (recv_data.size() == 24) ? 2 : 1;` — there
/// is no count field on the wire.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetSetAction`
/// (:466-497) — `recv_data >> petGuid;` then, per slot, `recv_data >> position[i]; recv_data >>
/// data[i];`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than one (guid + position + data)
/// triple, i.e. shorter than 16 bytes.
pub fn read_pet_set_action(body: &[u8]) -> io::Result<PetSetAction> {
    let mut cursor = body;
    let pet = read_u64_le(&mut cursor)?;
    let count = if body.len() == 24 { 2 } else { 1 };
    let mut slots = Vec::with_capacity(count);
    for _ in 0..count {
        let position = read_u32_le(&mut cursor)?;
        let data = read_u32_le(&mut cursor)?;
        slots.push((position, data));
    }
    Ok(PetSetAction { pet, slots })
}

/// A parsed `CMSG_PET_ACTION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PetAction {
    /// The controlled unit being ordered.
    pub pet: u64,
    /// The packed action word: `UNIT_ACTION_BUTTON_ACTION(data)` (low 24 bits) names the
    /// command/reaction/spell, `UNIT_ACTION_BUTTON_TYPE(data)` (top byte) names the button kind.
    /// Left packed here — splitting it is a `world-core` decision, not a wire one.
    pub data: u32,
    /// The order's target, `0` for none.
    pub target: u64,
}

/// Parses `CMSG_PET_ACTION`'s body: `u64 pet, u32 data, u64 target`.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAction` (:62-69) —
/// `recv_data >> petGuid; recv_data >> data; recv_data >> targetGuid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the twenty bytes it must carry.
pub fn read_pet_action(body: &[u8]) -> io::Result<PetAction> {
    let mut cursor = body;
    Ok(PetAction {
        pet: read_u64_le(&mut cursor)?,
        data: read_u32_le(&mut cursor)?,
        target: read_u64_le(&mut cursor)?,
    })
}

/// Parses `CMSG_PET_ABANDON`'s body: the pet guid.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetAbandon`
/// (:626-629) — `ObjectGuid guid; recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_pet_abandon(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// Parses `CMSG_PET_RENAME`'s body: the pet guid, then the new cstring name.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetRename`
/// (:581-587) — `ObjectGuid petGuid; std::string name; recv_data >> petGuid; recv_data >> name;`
///
/// # Errors
/// Returns the underlying I/O error if the body ends before the guid or the name's terminator.
pub fn read_pet_rename(body: &[u8]) -> io::Result<(u64, String)> {
    let mut cursor = body;
    let pet = read_u64_le(&mut cursor)?;
    let name = read_cstring(&mut cursor)?;
    Ok((pet, name))
}

/// Parses `CMSG_PET_NAME_QUERY`'s body: `u32 pet_number, u64 pet guid`.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetNameQueryOpcode`
/// (:420-431) — `uint32 petnumber; ObjectGuid petguid; recv_data >> petnumber; recv_data >>
/// petguid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the twelve bytes it must carry.
pub fn read_pet_name_query(body: &[u8]) -> io::Result<(u32, u64)> {
    let mut cursor = body;
    let pet_number = read_u32_le(&mut cursor)?;
    let pet = read_u64_le(&mut cursor)?;
    Ok((pet_number, pet))
}

/// Builds `SMSG_PET_NAME_QUERY_RESPONSE`: `u32 pet_number`, cstring `name`, `u32 timestamp`.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::SendPetNameQuery` (:433-465)
/// — `data << uint32(petnumber); data << name; data << uint32(pet->GetUInt32Value(
/// UNIT_FIELD_PET_NAME_TIMESTAMP));` (the not-found branch instead sends `petnumber`, an empty
/// name, and a zero timestamp).
#[must_use]
pub fn pet_name_query_response(
    pet_number: u32,
    name: &str,
    timestamp: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + name.len() + 1 + 4);
    body.extend_from_slice(&pet_number.to_le_bytes());
    body.extend_from_slice(name.as_bytes());
    body.push(0);
    body.extend_from_slice(&timestamp.to_le_bytes());
    (SMSG_PET_NAME_QUERY_RESPONSE, body)
}

/// A parsed `CMSG_PET_CANCEL_AURA`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PetCancelAura {
    /// The pet or charm the aura is cancelled on.
    pub pet: u64,
    /// The spell id to cancel.
    pub spell_id: u32,
}

/// Parses `CMSG_PET_CANCEL_AURA`'s body: `u64 guid, u32 spellId`.
///
/// upstream: classic/src/game/Spells/SpellHandler.cpp `WorldSession::HandlePetCancelAuraOpcode`
/// (:481-487) — `recvPacket >> guid; recvPacket >> spellId;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the twelve bytes it must carry.
pub fn read_pet_cancel_aura(body: &[u8]) -> io::Result<PetCancelAura> {
    let mut cursor = body;
    Ok(PetCancelAura {
        pet: read_u64_le(&mut cursor)?,
        spell_id: read_u32_le(&mut cursor)?,
    })
}

/// Parses `CMSG_PET_STOP_ATTACK`'s body: the pet guid.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetStopAttack`
/// (:394-397) — `ObjectGuid petGuid; recv_data >> petGuid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_pet_stop_attack(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// Parses `CMSG_PET_UNLEARN`'s body: the pet guid.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `WorldSession::HandlePetUnlearnOpcode`
/// (:659-662) — `ObjectGuid guid; recvPacket >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_pet_unlearn(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// A read helper shared by nothing else in this module but kept alongside the rest: reads a
/// little-endian `u16`, used by cooldown-block goldens in tests.
#[cfg(test)]
fn read_u16(body: &[u8]) -> u16 {
    u16::from_le_bytes(body.try_into().expect("caller passes exactly 2 bytes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pet-mode notice is the pet's FULL guid then the flag word — twelve bytes, the size the
    /// reference reserves and the size it writes.
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::SetModeFlags` (:2228-2231).
    #[test]
    fn the_pet_mode_notice_is_the_guid_then_the_flags() {
        let (opcode, body) = pet_mode(0xF140_0000_0001_0203, 0x0000_0301);

        assert_eq!(u16::from(opcode), 0x017A);
        let mut want = 0xF140_0000_0001_0203_u64.to_le_bytes().to_vec();
        want.extend_from_slice(&0x0000_0301_u32.to_le_bytes());
        assert_eq!(body, want);
        assert_eq!(body.len(), 12);
    }

    /// A pet's cast refusal is the spell, the fail status `2` and the reason byte — six bytes the
    /// client's reader stops after; the "do not report" form drops the reason and says status `0`.
    #[test]
    fn the_pet_cast_refusal_is_spell_status_reason() {
        let (opcode, body) = pet_cast_failed(3110, Some(0x59));
        assert_eq!(u16::from(opcode), 0x0138);
        let mut want = 3110_u32.to_le_bytes().to_vec();
        want.extend_from_slice(&[2, 0x59]);
        assert_eq!(body, want);
        let (_, quiet) = pet_cast_failed(3110, None);
        assert_eq!(quiet, [3110_u32.to_le_bytes().as_slice(), &[0]].concat());
    }

    /// The tame refusal is one byte, and an unmodelled reason still rides out — the reference
    /// writes `uint8(reason)` with no range check.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SendPetTameFailure` (:12455-12456).
    #[test]
    fn the_tame_refusal_is_one_unvalidated_byte() {
        let (opcode, body) = pet_tame_failure(4);
        assert_eq!(u16::from(opcode), 0x0173);
        assert_eq!(body, vec![4]);
        assert_eq!(pet_tame_failure(0xFE).1, vec![0xFE], "not clamped");
    }

    /// The rename refusal is a bare header. Its neighbour `SMSG_PET_ACTION_FEEDBACK` carries a
    /// reason byte and this one does not, so "one byte" is a plausible wrong shape to pin against.
    #[test]
    fn the_pet_name_refusal_has_no_body() {
        // Arrange / Act
        let (opcode, body) = pet_name_invalid();
        let (feedback_opcode, feedback) = pet_action_feedback(1);

        // Assert
        assert_eq!(opcode, SMSG_PET_NAME_INVALID);
        assert!(body.is_empty(), "SendPetNameInvalid writes nothing");
        assert_ne!(opcode, feedback_opcode);
        assert_eq!(feedback.len(), 1, "the neighbour that does carry a byte");
    }

    /// A populated pet bar: guid, zero duration, react/command/pad, the ten-slot bar, then an
    /// empty spell list and no cooldowns.
    #[test]
    fn pet_spells_is_guid_duration_state_bar_spells_cooldowns() {
        // Arrange / Act
        let bar = [0x0700_0002, 0x0700_0001, 0x0700_0000, 0, 0, 0, 0, 0, 0, 0];
        let (opcode, body) = pet_spells(0xABCD, 1, 0, bar, &[], &[]);

        // Assert
        assert_eq!(opcode, SMSG_PET_SPELLS);
        assert_eq!(body.get(0..8), Some(&0xABCD_u64.to_le_bytes()[..]));
        assert_eq!(
            body.get(8..12),
            Some(&0_u32.to_le_bytes()[..]),
            "duration is always 0"
        );
        assert_eq!(body.get(12), Some(&1), "react state");
        assert_eq!(body.get(13), Some(&0), "command state");
        assert_eq!(
            body.get(14..16),
            Some(&0_u16.to_le_bytes()[..]),
            "the pad u16"
        );
        assert_eq!(body.get(16..20), Some(&0x0700_0002_u32.to_le_bytes()[..]));
        assert_eq!(
            body.get(16 + 36..16 + 40),
            Some(&0_u32.to_le_bytes()[..]),
            "the tenth (last) bar slot"
        );
        assert_eq!(body.get(56), Some(&0), "spell count");
        assert_eq!(body.get(57), Some(&0), "cooldown count");
        assert_eq!(body.len(), 58);
    }

    /// The spell list and cooldown block both ride after the bar, each with its own leading
    /// `u8` count.
    #[test]
    fn pet_spells_carries_the_spell_list_and_cooldowns() {
        // Arrange
        let bar = [0_u32; MAX_UNIT_ACTION_BAR_INDEX];
        let spells = [0x0100_03E8_u32, 0x8100_03E9];
        let cooldowns = [PetSpellCooldown {
            spell_id: 133,
            category: 7,
            spell_cd_ms: 1500,
            category_cd_ms: 0,
        }];

        // Act
        let (_, body) = pet_spells(1, 0, 0, bar, &spells, &cooldowns);

        // Assert
        let spells_start = 16 + 40;
        assert_eq!(body.get(spells_start), Some(&2), "two spells");
        assert_eq!(
            body.get(spells_start + 1..spells_start + 5),
            Some(&0x0100_03E8_u32.to_le_bytes()[..])
        );
        assert_eq!(
            body.get(spells_start + 5..spells_start + 9),
            Some(&0x8100_03E9_u32.to_le_bytes()[..])
        );
        let cd_start = spells_start + 9;
        assert_eq!(body.get(cd_start), Some(&1), "one cooldown");
        assert_eq!(
            read_u16(body.get(cd_start + 1..cd_start + 3).expect("spell id")),
            133
        );
        assert_eq!(
            read_u16(body.get(cd_start + 3..cd_start + 5).expect("category")),
            7
        );
        assert_eq!(
            body.get(cd_start + 5..cd_start + 9),
            Some(&1500_u32.to_le_bytes()[..])
        );
        assert_eq!(
            body.get(cd_start + 9..cd_start + 13),
            Some(&0_u32.to_le_bytes()[..])
        );
        assert_eq!(body.len(), cd_start + 13);
    }

    /// The teardown form is eight bytes: a zero guid and nothing else — not a `pet_spells(0, ..)`
    /// call, which would append the react/command/bar bytes the reference never writes here.
    #[test]
    fn pet_spells_clear_is_eight_zero_bytes() {
        // Arrange / Act
        let (opcode, body) = pet_spells_clear();

        // Assert
        assert_eq!(opcode, SMSG_PET_SPELLS);
        assert_eq!(body, vec![0_u8; 8]);
    }

    #[test]
    fn pet_action_feedback_is_one_byte() {
        assert_eq!(pet_action_feedback(5).1, vec![5]);
    }

    #[test]
    fn cancel_aura_reads_the_spell_id() {
        assert_eq!(
            read_cancel_aura(&1234_u32.to_le_bytes()).expect("4 bytes parses"),
            1234
        );
    }

    /// A 16-byte body is one slot; a 24-byte body is two — decided by length, not a count field.
    #[test]
    fn pet_set_action_slot_count_follows_body_length() {
        // Arrange: one slot.
        let mut one = 0xABCD_u64.to_le_bytes().to_vec();
        one.extend_from_slice(&3_u32.to_le_bytes());
        one.extend_from_slice(&0x0100_1234_u32.to_le_bytes());
        assert_eq!(one.len(), 16);

        // Act / Assert
        assert_eq!(
            read_pet_set_action(&one).expect("16 bytes parses"),
            PetSetAction {
                pet: 0xABCD,
                slots: vec![(3, 0x0100_1234)]
            }
        );

        // Arrange: two slots (a command/reaction swap).
        let mut two = 0xABCD_u64.to_le_bytes().to_vec();
        two.extend_from_slice(&0_u32.to_le_bytes());
        two.extend_from_slice(&0x0700_0000_u32.to_le_bytes());
        two.extend_from_slice(&1_u32.to_le_bytes());
        two.extend_from_slice(&0x0700_0001_u32.to_le_bytes());
        assert_eq!(two.len(), 24);

        assert_eq!(
            read_pet_set_action(&two).expect("24 bytes parses"),
            PetSetAction {
                pet: 0xABCD,
                slots: vec![(0, 0x0700_0000), (1, 0x0700_0001)]
            }
        );
    }

    #[test]
    fn pet_action_reads_guid_data_target_in_order() {
        let mut body = 0x1111_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&0xC100_03E8_u32.to_le_bytes());
        body.extend_from_slice(&0x2222_u64.to_le_bytes());
        assert_eq!(
            read_pet_action(&body).expect("20 bytes parses"),
            PetAction {
                pet: 0x1111,
                data: 0xC100_03E8,
                target: 0x2222
            }
        );
    }

    #[test]
    fn pet_abandon_and_stop_attack_and_unlearn_read_one_guid() {
        let body = 0x9999_u64.to_le_bytes();
        assert_eq!(read_pet_abandon(&body).expect("parses"), 0x9999);
        assert_eq!(read_pet_stop_attack(&body).expect("parses"), 0x9999);
        assert_eq!(read_pet_unlearn(&body).expect("parses"), 0x9999);
    }

    #[test]
    fn pet_rename_reads_guid_then_cstring_name() {
        let mut body = 0x4242_u64.to_le_bytes().to_vec();
        body.extend_from_slice(b"Fluffy\0");
        assert_eq!(
            read_pet_rename(&body).expect("parses"),
            (0x4242, "Fluffy".to_owned())
        );
    }

    #[test]
    fn pet_cancel_aura_reads_guid_then_spell_id() {
        let mut body = 0x5555_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&991_u32.to_le_bytes());
        assert_eq!(
            read_pet_cancel_aura(&body).expect("parses"),
            PetCancelAura {
                pet: 0x5555,
                spell_id: 991
            }
        );
    }

    /// A truncated body is refused for every reader here, not read as zero.
    #[test]
    fn truncated_bodies_are_refused() {
        assert!(read_cancel_aura(&[1, 2]).is_err());
        assert!(read_pet_set_action(&[1, 2, 3]).is_err());
        assert!(read_pet_action(&[0; 10]).is_err());
        assert!(read_pet_abandon(&[1]).is_err());
        assert!(read_pet_rename(&[1, 2, 3]).is_err());
        assert!(read_pet_cancel_aura(&[0; 8]).is_err());
        assert!(read_pet_stop_attack(&[]).is_err());
    }

    /// benilla reads our populated pet-spells packet back — an independently written parser over
    /// the same reference.
    #[test]
    fn benilla_reads_our_pet_spells() {
        // Arrange
        let bar = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        let cooldowns = [PetSpellCooldown {
            spell_id: 133,
            category: 7,
            spell_cd_ms: 1500,
            category_cd_ms: 0,
        }];
        let (opcode, body) = pet_spells(0xABCD, 1, 2, bar, &[0x0100_03E8], &cooldowns);

        // Act
        let parsed =
            crate::messages::parse_server(opcode.get(), &body).expect("the pet-spells body parses");

        // Assert
        match parsed {
            crate::messages::ServerPacket::PetSpells(spells) => {
                assert_eq!(spells.pet_guid, 0xABCD);
                assert_eq!(spells.react_state(), 1);
                assert_eq!(spells.command_state(), 2);
                assert_eq!(spells.bar[0].action(), 1);
                assert_eq!(spells.spells.len(), 1);
                let spell = spells.spells.first().expect("one spell");
                assert_eq!(spell.action(), 0x03E8);
                assert_eq!(spells.cooldowns.len(), 1);
                let cooldown = spells.cooldowns.first().expect("one cooldown");
                assert_eq!(cooldown.spell_id, 133);
                assert_eq!(cooldown.spell_cd_ms, 1500);
            }
            other => panic!("expected PetSpells, got {}", other.name()),
        }
    }

    /// benilla reads our teardown form as a default-valued, zero-guid packet.
    #[test]
    fn benilla_reads_our_clear_form_as_zero_guid() {
        let (opcode, body) = pet_spells_clear();
        let parsed = crate::messages::parse_server(opcode.get(), &body).expect("parses");
        match parsed {
            crate::messages::ServerPacket::PetSpells(spells) => {
                assert_eq!(spells.pet_guid, 0);
                assert!(spells.bar.iter().all(|entry| entry.action() == 0));
            }
            other => panic!("expected PetSpells, got {}", other.name()),
        }
    }

    /// benilla reads our feedback byte back.
    #[test]
    fn benilla_reads_our_action_feedback() {
        let (opcode, body) = pet_action_feedback(3);
        let parsed = crate::messages::parse_server(opcode.get(), &body).expect("parses");
        match parsed {
            crate::messages::ServerPacket::PetActionFeedback { reason } => assert_eq!(reason, 3),
            other => panic!("expected PetActionFeedback, got {}", other.name()),
        }
    }

    #[test]
    fn read_pet_name_query_reads_number_then_guid() {
        let mut body = Vec::new();
        body.extend_from_slice(&7u32.to_le_bytes());
        body.extend_from_slice(&0xABCD_u64.to_le_bytes());

        let (pet_number, pet) = read_pet_name_query(&body).expect("parses");

        assert_eq!(pet_number, 7);
        assert_eq!(pet, 0xABCD);
    }

    #[test]
    fn pet_name_query_response_packs_number_name_then_timestamp() {
        let (opcode, body) = pet_name_query_response(7, "Fido", 123);

        assert_eq!(opcode, SMSG_PET_NAME_QUERY_RESPONSE);
        let mut want = 7u32.to_le_bytes().to_vec();
        want.extend_from_slice(b"Fido\0");
        want.extend_from_slice(&123u32.to_le_bytes());
        assert_eq!(body, want);
    }

    /// The not-found reply upstream sends is the same shape with an empty name and a zero
    /// timestamp — not a distinct wire form.
    #[test]
    fn pet_name_query_response_allows_an_empty_name_for_the_not_found_case() {
        let (_, body) = pet_name_query_response(7, "", 0);
        let mut want = 7u32.to_le_bytes().to_vec();
        want.push(0); // empty cstring
        want.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(body, want);
    }
}
