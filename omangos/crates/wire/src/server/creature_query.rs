//! `CMSG_CREATURE_QUERY` / `SMSG_CREATURE_QUERY_RESPONSE`: the client's name/model lookup for a
//! creature template entry.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_CREATURE_QUERY` `0x60` | in | `u32` entry + `u64` asking guid (read but never checked) |
//! | `SMSG_CREATURE_QUERY_RESPONSE` `0x61` | out | see [`creature_query_response`] |
//!
//! The database read that resolves an entry to a template row is async (`bin/vanilla-world`'s
//! `query::creature_response`) and stays there; this module only encodes the already-resolved
//! fields, so it needs no `sqlx` dependency.
//!
//! ## No `CreatureFamily` enum
//!
//! The reference writes `creature_family` and `creature_type` as plain, unvalidated `uint32`s —
//! `data << uint32(ci->Family)` — so [`CreatureQueryFields::family`] and
//! [`CreatureQueryFields::creature_type`] are `u32`, not a closed enum. A family id no `.dbc` this
//! port has loaded recognizes (a content plugin's own family, say) rides out exactly as the
//! reference sends it, rather than being silently clamped to `0`.
//!
//! upstream: classic/src/game/Entities/QueryHandler.cpp `WorldSession::HandleCreatureQueryOpcode`
//! (:143-193).

use crate::opcodes::{SMSG_CREATURE_QUERY_RESPONSE, ServerOpcode};

/// The fields upstream reads off a resolved `CreatureInfo` row, in wire order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatureQueryFields {
    /// The primary name (`name1` on the wire; `name2..4` are always empty).
    pub name: String,
    /// The subtitle shown under the name (empty when the template has none).
    pub sub_name: String,
    /// `CreatureInfo::TypeFlags` — a plain bitmask, not a validated set.
    pub type_flags: u32,
    /// `CreatureInfo::CreatureType` — a `CreatureType.dbc` row id.
    pub creature_type: u32,
    /// `CreatureInfo::Family` — a `CreatureFamily.dbc` row id, or `0` for "none".
    pub family: u32,
    /// `CreatureInfo::Rank` (normal/elite/rare elite/boss/rare).
    pub rank: u32,
    /// The `CreatureSpellData.dbc` id the client uses to render a tamed/controlled pet's spell
    /// list.
    pub spell_data_id: u32,
    /// `CreatureInfo::DisplayId[0]` — the first of the four possible display ids.
    pub display_id: u32,
    /// `CreatureInfo::Civilian`. Written as the trailing `uint16`, not the typed crate's split
    /// `civilian:u8` + `racial_leader:u8` pair.
    pub civilian: u16,
}

/// Builds `SMSG_CREATURE_QUERY_RESPONSE`. `found: None` answers `entry | 0x80000000` alone —
/// upstream's reply when `ObjectMgr::GetCreatureTemplate` returns null.
///
/// upstream: `WorldSession::HandleCreatureQueryOpcode` — `data << uint32(entry); data << name;
/// data << uint8(0)×3; data << subName; data << uint32(TypeFlags); data << uint32(CreatureType);
/// data << uint32(Family); data << uint32(Rank); data << uint32(0); data <<
/// uint32(PetSpellDataId); data << uint32(DisplayId[0]); data << uint16(Civilian);` (or, unknown:
/// `data << uint32(entry | 0x80000000)`).
#[must_use]
pub fn creature_query_response(
    entry: u32,
    found: Option<&CreatureQueryFields>,
) -> (ServerOpcode, Vec<u8>) {
    let Some(fields) = found else {
        let mut body = Vec::with_capacity(4);
        body.extend_from_slice(&(entry | 0x8000_0000).to_le_bytes());
        return (SMSG_CREATURE_QUERY_RESPONSE, body);
    };

    let mut body =
        Vec::with_capacity(4 + fields.name.len() + 1 + 3 + fields.sub_name.len() + 1 + 4 * 6 + 2);
    body.extend_from_slice(&entry.to_le_bytes());
    body.extend_from_slice(fields.name.as_bytes());
    body.push(0);
    body.extend_from_slice(&[0, 0, 0]); // name2..4 (always empty)
    body.extend_from_slice(fields.sub_name.as_bytes());
    body.push(0);
    body.extend_from_slice(&fields.type_flags.to_le_bytes());
    body.extend_from_slice(&fields.creature_type.to_le_bytes());
    body.extend_from_slice(&fields.family.to_le_bytes());
    body.extend_from_slice(&fields.rank.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes()); // unknown0
    body.extend_from_slice(&fields.spell_data_id.to_le_bytes());
    body.extend_from_slice(&fields.display_id.to_le_bytes());
    body.extend_from_slice(&fields.civilian.to_le_bytes());
    (SMSG_CREATURE_QUERY_RESPONSE, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> CreatureQueryFields {
        CreatureQueryFields {
            name: "Flesh Eater".to_owned(),
            sub_name: String::new(),
            type_flags: 0,
            creature_type: 1,
            family: 0,
            rank: 0,
            spell_data_id: 0,
            display_id: 481,
            civilian: 0,
        }
    }

    #[test]
    fn an_unknown_entry_answers_with_the_high_bit_set_alone() {
        let (opcode, body) = creature_query_response(3, None);
        assert_eq!(opcode, SMSG_CREATURE_QUERY_RESPONSE);
        assert_eq!(body, (3u32 | 0x8000_0000).to_le_bytes().to_vec());
    }

    #[test]
    fn a_known_entry_packs_entry_name_padding_subname_then_the_fixed_tail() {
        let (_, body) = creature_query_response(3, Some(&sample()));

        let mut want = 3u32.to_le_bytes().to_vec();
        want.extend_from_slice(b"Flesh Eater\0");
        want.extend_from_slice(&[0, 0, 0]); // name2..4
        want.push(0); // empty subname
        want.extend_from_slice(&0u32.to_le_bytes()); // type_flags
        want.extend_from_slice(&1u32.to_le_bytes()); // creature_type
        want.extend_from_slice(&0u32.to_le_bytes()); // family
        want.extend_from_slice(&0u32.to_le_bytes()); // rank
        want.extend_from_slice(&0u32.to_le_bytes()); // unknown0
        want.extend_from_slice(&0u32.to_le_bytes()); // spell_data_id
        want.extend_from_slice(&481u32.to_le_bytes()); // display_id
        want.extend_from_slice(&0u16.to_le_bytes()); // civilian
        assert_eq!(body, want);
    }

    /// A family id no `.dbc` this port has loaded recognizes rides out unchanged — the whole
    /// reason this module takes `u32`, not a `CreatureFamily` enum.
    #[test]
    fn an_unrecognized_family_id_is_not_clamped() {
        let mut fields = sample();
        fields.family = 9_999;
        let (_, body) = creature_query_response(3, Some(&fields));
        // entry(4) + "Flesh Eater\0"(12) + name2..4(3) + subname\0(1) + type_flags(4) +
        // creature_type(4) = 28, then family follows.
        assert_eq!(body.get(28..32), Some(&9_999u32.to_le_bytes()[..]));
    }
}
