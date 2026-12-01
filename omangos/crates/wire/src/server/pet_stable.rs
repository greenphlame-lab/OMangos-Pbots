//! The stable master family: listing, stabling, unstabling and buying a slot.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `MSG_LIST_STABLED_PETS` `0x26F` | in | `u64` stable-master guid |
//! | `MSG_LIST_STABLED_PETS` `0x26F` | out | `u64` guid + `u8` count + `u8` stable slots + entries |
//! | `CMSG_STABLE_PET` `0x270` | in | `u64` stable-master guid |
//! | `CMSG_UNSTABLE_PET` `0x271` | in | `u64` stable-master guid + `u32` pet number |
//! | `CMSG_BUY_STABLE_SLOT` `0x272` | in | `u64` stable-master guid |
//! | `SMSG_STABLE_RESULT` `0x273` | out | `u8` result code |
//!
//! Nothing in `crates/wire/src/messages` models this family — benilla (a *client*) never had to
//! build or parse it for the test harness's purposes, so there is no independent parser to
//! cross-check against here; every test below is a golden byte test transcribed straight from the
//! reference, which is the fallback the rest of this crate uses when no such second reader exists.
//!
//! ## The listing's per-pet entry, field by field
//!
//! `WorldSession::SendStablePet` writes a placeholder count byte, backpatches it once the real
//! count is known, then one entry per pet: `u32` pet number, `u32` creature entry, `u32` level,
//! a cstring name, `u32` loyalty, then a `u8` **client slot** — 1 for the live current pet, or the
//! stored DB slot **plus one** for anything stabled. The live pet (if any) always comes first.
//!
//! upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::SendStablePet` (:504-579).

use std::io;

use crate::opcodes::{MSG_LIST_STABLED_PETS, SMSG_STABLE_RESULT, ServerOpcode};
use crate::primitives::{read_u32_le, read_u64_le};

/// `StableResultCode`. upstream: classic/src/game/Entities/NPCHandler.cpp (:38-45).
pub mod stable_result {
    /// `STABLE_ERR_MONEY` — "you don't have enough money".
    pub const ERR_MONEY: u8 = 0x01;
    /// `STABLE_ERR_STABLE` — the catch-all failure (not alive, no such stable master, no such
    /// pet, wrong pet type, slot occupied, load failed, …).
    pub const ERR_STABLE: u8 = 0x06;
    /// `STABLE_SUCCESS_STABLE`.
    pub const SUCCESS_STABLE: u8 = 0x08;
    /// `STABLE_SUCCESS_UNSTABLE` — also the swap-pet success code.
    pub const SUCCESS_UNSTABLE: u8 = 0x09;
    /// `STABLE_SUCCESS_BUY_SLOT`.
    pub const SUCCESS_BUY_SLOT: u8 = 0x0A;
}

/// One entry in the stable listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StabledPetEntry {
    /// `character_pet.id` — the pet's persistent number.
    pub pet_number: u32,
    /// The creature template entry.
    pub entry: u32,
    /// The pet's level.
    pub level: u32,
    /// The pet's name.
    pub name: String,
    /// Loyalty level.
    pub loyalty: u32,
    /// The client-facing slot: `1` for the live current pet, else the DB slot + 1.
    pub slot: u8,
}

/// `MSG_LIST_STABLED_PETS` — the stable master's contents.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::SendStablePet` (:504-579) —
/// `WorldPacket data(MSG_LIST_STABLED_PETS, 200); data << guid;` then the placeholder count byte,
/// `data << uint8(GetPlayer()->m_stableSlots);`, then each entry, then `data.put<uint8>(wpos,
/// num);` backpatching the real count.
#[must_use]
pub fn list_stabled_pets(
    guid: u64,
    stable_slots: u8,
    pets: &[StabledPetEntry],
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(10 + pets.len() * 20);
    body.extend_from_slice(&guid.to_le_bytes());
    body.push(u8::try_from(pets.len()).unwrap_or(u8::MAX));
    body.push(stable_slots);
    for pet in pets {
        body.extend_from_slice(&pet.pet_number.to_le_bytes());
        body.extend_from_slice(&pet.entry.to_le_bytes());
        body.extend_from_slice(&pet.level.to_le_bytes());
        body.extend_from_slice(pet.name.as_bytes());
        body.push(0);
        body.extend_from_slice(&pet.loyalty.to_le_bytes());
        body.push(pet.slot);
    }
    (MSG_LIST_STABLED_PETS, body)
}

/// `SMSG_STABLE_RESULT` — the outcome of a stable / unstable / buy-slot request.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::SendStableResult`
/// (:583-587) — `WorldPacket data(SMSG_STABLE_RESULT, 1); data << uint8(res);`
#[must_use]
pub fn stable_result(result: u8) -> (ServerOpcode, Vec<u8>) {
    (SMSG_STABLE_RESULT, vec![result])
}

/// Parses `MSG_LIST_STABLED_PETS`'s inbound body: the stable master's guid.
///
/// upstream: `WorldSession::HandleListStabledPetsOpcode` (:488-492) — `ObjectGuid npcGUID;
/// recv_data >> npcGUID;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_list_stabled_pets(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// Parses `CMSG_STABLE_PET`'s body: the stable master's guid.
///
/// upstream: `WorldSession::HandleStablePet` (:619-621) — `ObjectGuid npcGUID; recv_data >>
/// npcGUID;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_stable_pet(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// Parses `CMSG_UNSTABLE_PET`'s body: `u64 npcGuid, u32 petNumber`.
///
/// upstream: `WorldSession::HandleUnstablePet` (:720-726) — `recv_data >> npcGUID >>
/// petnumber;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the twelve bytes it must carry.
pub fn read_unstable_pet(body: &[u8]) -> io::Result<(u64, u32)> {
    let mut cursor = body;
    let npc = read_u64_le(&mut cursor)?;
    let pet_number = read_u32_le(&mut cursor)?;
    Ok((npc, pet_number))
}

/// Parses `CMSG_BUY_STABLE_SLOT`'s body: the stable master's guid.
///
/// upstream: `WorldSession::HandleBuyStableSlot` (:843-847) — `ObjectGuid npcGUID; recv_data >>
/// npcGUID;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_buy_stable_slot(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One live pet and one stabled pet, in the reference's exact field order.
    #[test]
    fn list_stabled_pets_is_guid_count_slots_then_entries() {
        // Arrange
        let pets = [
            StabledPetEntry {
                pet_number: 1,
                entry: 416,
                level: 20,
                name: "Fluffy".to_owned(),
                loyalty: 6,
                slot: 1,
            },
            StabledPetEntry {
                pet_number: 2,
                entry: 417,
                level: 25,
                name: "Rex".to_owned(),
                loyalty: 5,
                slot: 3,
            },
        ];

        // Act
        let (opcode, body) = list_stabled_pets(0xABCD, 2, &pets);

        // Assert
        assert_eq!(opcode, MSG_LIST_STABLED_PETS);
        assert_eq!(body.get(0..8), Some(&0xABCD_u64.to_le_bytes()[..]));
        assert_eq!(body.get(8), Some(&2), "the backpatched real count");
        assert_eq!(body.get(9), Some(&2), "stable slot total");
        let e0 = 10;
        assert_eq!(body.get(e0..e0 + 4), Some(&1_u32.to_le_bytes()[..]));
        assert_eq!(body.get(e0 + 4..e0 + 8), Some(&416_u32.to_le_bytes()[..]));
        assert_eq!(body.get(e0 + 8..e0 + 12), Some(&20_u32.to_le_bytes()[..]));
        assert_eq!(body.get(e0 + 12..e0 + 19), Some(&b"Fluffy\0"[..]));
        assert_eq!(body.get(e0 + 19..e0 + 23), Some(&6_u32.to_le_bytes()[..]));
        assert_eq!(body.get(e0 + 23), Some(&1), "the live pet's client slot");
        let e1 = e0 + 24;
        assert_eq!(body.get(e1..e1 + 4), Some(&2_u32.to_le_bytes()[..]));
        assert_eq!(body.get(e1 + 12..e1 + 16), Some(&b"Rex\0"[..]));
        assert_eq!(body.get(e1 + 20), Some(&3), "the stabled pet's client slot");
    }

    /// No pets at all: guid, count zero, stable slot total, nothing after.
    #[test]
    fn an_empty_stable_is_guid_zero_count_and_slots() {
        // Arrange / Act
        let (opcode, body) = list_stabled_pets(0x1234, 4, &[]);

        // Assert
        assert_eq!(opcode, MSG_LIST_STABLED_PETS);
        assert_eq!(body, {
            let mut expected = 0x1234_u64.to_le_bytes().to_vec();
            expected.push(0);
            expected.push(4);
            expected
        });
    }

    #[test]
    fn stable_result_is_one_byte() {
        assert_eq!(stable_result(stable_result::ERR_STABLE).1, vec![0x06]);
        assert_eq!(stable_result(stable_result::SUCCESS_BUY_SLOT).1, vec![0x0A]);
    }

    /// The result codes match the reference enum's numeric values.
    #[test]
    fn the_result_codes_match_the_reference_enum() {
        assert_eq!(stable_result::ERR_MONEY, 0x01);
        assert_eq!(stable_result::ERR_STABLE, 0x06);
        assert_eq!(stable_result::SUCCESS_STABLE, 0x08);
        assert_eq!(stable_result::SUCCESS_UNSTABLE, 0x09);
        assert_eq!(stable_result::SUCCESS_BUY_SLOT, 0x0A);
    }

    #[test]
    fn the_four_inbound_readers_parse_their_bodies() {
        let guid_body = 0xFEED_u64.to_le_bytes();
        assert_eq!(read_list_stabled_pets(&guid_body).expect("parses"), 0xFEED);
        assert_eq!(read_stable_pet(&guid_body).expect("parses"), 0xFEED);
        assert_eq!(read_buy_stable_slot(&guid_body).expect("parses"), 0xFEED);

        let mut unstable_body = guid_body.to_vec();
        unstable_body.extend_from_slice(&7_u32.to_le_bytes());
        assert_eq!(
            read_unstable_pet(&unstable_body).expect("parses"),
            (0xFEED, 7)
        );
    }

    #[test]
    fn truncated_bodies_are_refused() {
        assert!(read_list_stabled_pets(&[1, 2, 3]).is_err());
        assert!(read_stable_pet(&[1, 2, 3]).is_err());
        assert!(read_buy_stable_slot(&[1, 2, 3]).is_err());
        assert!(read_unstable_pet(&[0; 10]).is_err());
    }
}
