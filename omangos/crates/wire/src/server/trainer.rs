//! The trainer window: the offered-spell list and buying a spell.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_TRAINER_LIST` `0x1B0` | in | `u64` guid |
//! | `SMSG_TRAINER_LIST` `0x1B1` | out | `u64` guid + `u32` trainer type + `u32` count + `count` × 38-byte rows + cstring greeting |
//! | `CMSG_TRAINER_BUY_SPELL` `0x1B2` | in | `u64` guid + `u32` spell |
//! | `SMSG_TRAINER_BUY_SUCCEEDED` `0x1B3` | out | `u64` guid + `u32` spell |
//!
//! ## The row's `state` byte collapses one value before it ever reaches the wire
//!
//! `TrainerSpellState` (`Player.h:132-137`) has a fourth value, `GREEN_DISABLED` (10), the
//! comment on which is explicit: `"custom value, not send to client"`. `SendTrainerSpellHelper`
//! collapses it to plain `GREEN` (0) at the point of writing:
//!
//! ```text
//! data << uint8(state == TRAINER_SPELL_GREEN_DISABLED ? TRAINER_SPELL_GREEN : state);
//! ```
//!
//! [`trainer_list`] does the same collapse, so a caller may pass [`state::GREEN_DISABLED`]
//! (should this port ever produce it — it does not today) without duplicating the check at every
//! call site.
//!
//! ## The row is 38 bytes, and `required_skill` is a `u32`, not the narrower type its name suggests
//!
//! `tSpell->reqSkill` is a `SkillLine.dbc` id but the reference writes it as a bare `uint32` with
//! no bounds check (`data << uint32(tSpell->reqSkill);`) — the field this port passes straight
//! through rather than routing through a closed `Skill` enum.
//!
//! upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleTrainerListOpcode`
//! (:90-97), `SendTrainerSpellHelper` (:100-124), `WorldSession::SendTrainerList` (:129-227),
//! `WorldSession::HandleTrainerBuySpellOpcode` (:229-...).

use std::io;

use crate::opcodes::{SMSG_TRAINER_BUY_SUCCEEDED, SMSG_TRAINER_LIST, ServerOpcode};
use crate::primitives::{read_u32_le, read_u64_le};

/// `TrainerSpellState` (`Player.h:132-137`). [`GREEN_DISABLED`](Self::GREEN_DISABLED) never rides
/// the wire itself — [`trainer_list`] collapses it to [`GREEN`](Self::GREEN) at write time,
/// exactly as the reference does.
pub mod state {
    /// `TRAINER_SPELL_GREEN` — learnable now.
    pub const GREEN: u8 = 0;
    /// `TRAINER_SPELL_RED` — a requirement is unmet.
    pub const RED: u8 = 1;
    /// `TRAINER_SPELL_GRAY` — already known.
    pub const GRAY: u8 = 2;
    /// `TRAINER_SPELL_GREEN_DISABLED` — "formally green but learn not allowed"; the reference
    /// itself never sends this value, collapsing it to [`GREEN`] first.
    pub const GREEN_DISABLED: u8 = 10;
}

/// One offered spell, resolved against the asking player. Field order and widths are pinned to
/// `SendTrainerSpellHelper`'s `<<` sequence, not to any Rust-side grouping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrainerSpell {
    /// The taught (or wrapper-cast) spell id.
    pub spell: u32,
    /// One of the [`state`] constants; [`state::GREEN_DISABLED`] is collapsed to
    /// [`state::GREEN`] by [`trainer_list`], not by the caller.
    pub state: u8,
    /// `floor(spellCost * discountMod)`.
    pub spell_cost: u32,
    /// Always `0` — spells never cost talent points.
    pub talent_point_cost: u32,
    /// Whether this is a primary profession's first rank (gates the two-professions warning).
    pub first_rank: bool,
    /// The player's resolved required level, narrowed to a `u8` exactly as the reference writes
    /// it (`data << uint8(reqLevel)`), unlike every neighbouring `u32` field.
    pub required_level: u8,
    /// The required `SkillLine.dbc` id, a plain `u32` — see the module doc.
    pub required_skill: u32,
    /// The required skill value at [`Self::required_skill`].
    pub required_skill_value: u32,
    /// Up to three prerequisite spells (rank-chain or explicit), `0` for an unused slot.
    pub required_spells: [u32; 3],
}

/// `SMSG_TRAINER_LIST` — the trainer's offered spells, resolved for this player.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::SendTrainerList`
/// (:129-227).
#[must_use]
pub fn trainer_list(
    trainer: u64,
    trainer_type: u32,
    spells: &[TrainerSpell],
    greeting: &str,
) -> (ServerOpcode, Vec<u8>) {
    let count = u32::try_from(spells.len()).unwrap_or(u32::MAX);
    let mut body = Vec::with_capacity(16 + spells.len() * 38 + greeting.len() + 1);
    body.extend_from_slice(&trainer.to_le_bytes());
    body.extend_from_slice(&trainer_type.to_le_bytes());
    body.extend_from_slice(&count.to_le_bytes());
    for spell in spells {
        body.extend_from_slice(&spell.spell.to_le_bytes());
        // The one collapse the reference makes at write time: GREEN_DISABLED never rides.
        body.push(if spell.state == state::GREEN_DISABLED {
            state::GREEN
        } else {
            spell.state
        });
        body.extend_from_slice(&spell.spell_cost.to_le_bytes());
        body.extend_from_slice(&spell.talent_point_cost.to_le_bytes());
        body.extend_from_slice(&u32::from(spell.first_rank).to_le_bytes());
        body.push(spell.required_level);
        body.extend_from_slice(&spell.required_skill.to_le_bytes());
        body.extend_from_slice(&spell.required_skill_value.to_le_bytes());
        for required in spell.required_spells {
            body.extend_from_slice(&required.to_le_bytes());
        }
    }
    body.extend_from_slice(greeting.as_bytes());
    body.push(0);
    (SMSG_TRAINER_LIST, body)
}

/// `SMSG_TRAINER_BUY_SUCCEEDED` — confirms a trainer purchase.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `HandleTrainerBuySpellOpcode` (:306-309) —
/// `data << ObjectGuid(guid); data << uint32(spellId);`
#[must_use]
pub fn trainer_buy_succeeded(trainer: u64, spell: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&trainer.to_le_bytes());
    body.extend_from_slice(&spell.to_le_bytes());
    (SMSG_TRAINER_BUY_SUCCEEDED, body)
}

/// Parses a `CMSG_TRAINER_LIST` body: the trainer's guid, and nothing else.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleTrainerListOpcode`
/// (:90-97) — `recv_data >> guid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_trainer_list(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

/// A parsed `CMSG_TRAINER_BUY_SPELL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrainerBuySpell {
    /// The trainer's guid.
    pub trainer: u64,
    /// The spell being bought.
    pub spell: u32,
}

/// Parses a `CMSG_TRAINER_BUY_SPELL` body.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleTrainerBuySpellOpcode`
/// — `recv_data >> guid >> spellId;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the 12 bytes it must carry.
pub fn read_trainer_buy_spell(body: &[u8]) -> io::Result<TrainerBuySpell> {
    let mut cursor = body;
    Ok(TrainerBuySpell {
        trainer: read_u64_le(&mut cursor)?,
        spell: read_u32_le(&mut cursor)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spell(id: u32) -> TrainerSpell {
        TrainerSpell {
            spell: id,
            state: state::GREEN,
            spell_cost: 100,
            talent_point_cost: 0,
            first_rank: false,
            required_level: 10,
            required_skill: 0,
            required_skill_value: 0,
            required_spells: [0, 0, 0],
        }
    }

    /// An empty trainer list is 16 bytes: guid + trainer type + a zero count, then the greeting
    /// cstring.
    #[test]
    fn an_empty_trainer_list_is_the_header_plus_the_greeting() {
        // Arrange / Act
        let (opcode, body) = trainer_list(0xF130_0000_0001_2345, 0, &[], "Hello");

        // Assert
        assert_eq!(opcode, SMSG_TRAINER_LIST);
        assert_eq!(body.len(), 16 + 6, "header(16) + \"Hello\\0\"(6)");
        assert_eq!(
            body.get(8..12),
            Some(&0_u32.to_le_bytes()[..]),
            "trainer_type"
        );
        assert_eq!(body.get(12..16), Some(&0_u32.to_le_bytes()[..]), "count");
        assert_eq!(body.get(16..), Some(b"Hello\0".as_slice()));
    }

    /// Each row is 38 bytes, and the fields land in the reference's exact order — pinned field by
    /// field because a grouping change (e.g. swapping `required_skill`/`required_skill_value`)
    /// would still "look right" without this.
    #[test]
    fn a_row_is_38_bytes_in_the_reference_order() {
        // Arrange
        let row = TrainerSpell {
            spell: 4200,
            state: state::RED,
            spell_cost: 500,
            talent_point_cost: 0,
            first_rank: true,
            required_level: 20,
            required_skill: 171,
            required_skill_value: 150,
            required_spells: [111, 222, 0],
        };

        // Act
        let (_, body) = trainer_list(1, 0, &[row], "");
        let rowbytes = body.get(16..16 + 38).expect("one 38-byte row");

        // Assert
        assert_eq!(rowbytes.len(), 38);
        assert_eq!(
            rowbytes.get(0..4),
            Some(&4200_u32.to_le_bytes()[..]),
            "spell"
        );
        assert_eq!(rowbytes.get(4), Some(&state::RED), "state");
        assert_eq!(
            rowbytes.get(5..9),
            Some(&500_u32.to_le_bytes()[..]),
            "spell_cost"
        );
        assert_eq!(
            rowbytes.get(9..13),
            Some(&0_u32.to_le_bytes()[..]),
            "talent_point_cost, always 0"
        );
        assert_eq!(
            rowbytes.get(13..17),
            Some(&1_u32.to_le_bytes()[..]),
            "first_rank"
        );
        assert_eq!(rowbytes.get(17), Some(&20), "required_level is a u8");
        assert_eq!(
            rowbytes.get(18..22),
            Some(&171_u32.to_le_bytes()[..]),
            "required_skill is a u32"
        );
        assert_eq!(
            rowbytes.get(22..26),
            Some(&150_u32.to_le_bytes()[..]),
            "required_skill_value"
        );
        assert_eq!(rowbytes.get(26..30), Some(&111_u32.to_le_bytes()[..]));
        assert_eq!(rowbytes.get(30..34), Some(&222_u32.to_le_bytes()[..]));
        assert_eq!(rowbytes.get(34..38), Some(&0_u32.to_le_bytes()[..]));
    }

    /// `GREEN_DISABLED` never rides the wire — it collapses to plain `GREEN`, matching the
    /// reference's own `state == TRAINER_SPELL_GREEN_DISABLED ? TRAINER_SPELL_GREEN : state`.
    #[test]
    fn green_disabled_collapses_to_green_on_the_wire() {
        // Arrange
        let mut row = spell(1);
        row.state = state::GREEN_DISABLED;

        // Act
        let (_, body) = trainer_list(1, 0, &[row], "");

        // Assert
        assert_eq!(body.get(16 + 4), Some(&state::GREEN));
    }

    /// The count field and the row count never disagree — `trainer_list` derives one from the
    /// other, so a caller cannot construct the two out of step.
    #[test]
    fn the_count_field_matches_the_row_count() {
        // Arrange / Act
        let (_, body) = trainer_list(1, 7, &[spell(1), spell(2), spell(3)], "hi");

        // Assert
        assert_eq!(
            body.get(8..12),
            Some(&7_u32.to_le_bytes()[..]),
            "trainer_type"
        );
        assert_eq!(body.get(12..16), Some(&3_u32.to_le_bytes()[..]), "count");
    }

    /// `SMSG_TRAINER_BUY_SUCCEEDED` is a bare guid then the spell id — twelve bytes total.
    #[test]
    fn buy_succeeded_is_guid_then_spell() {
        // Arrange / Act
        let (opcode, body) = trainer_buy_succeeded(0xF130_0000_0001_2345, 3286);

        // Assert
        assert_eq!(opcode, SMSG_TRAINER_BUY_SUCCEEDED);
        assert_eq!(body.len(), 12);
        assert_eq!(
            body.get(0..8),
            Some(&0xF130_0000_0001_2345_u64.to_le_bytes()[..])
        );
        assert_eq!(body.get(8..12), Some(&3286_u32.to_le_bytes()[..]));
    }

    /// `CMSG_TRAINER_LIST` is a bare guid.
    #[test]
    fn a_trainer_list_request_is_one_guid() {
        assert_eq!(
            read_trainer_list(&9_u64.to_le_bytes()).expect("8 bytes parses"),
            9
        );
        assert!(read_trainer_list(&[0; 7]).is_err());
    }

    /// `CMSG_TRAINER_BUY_SPELL` is a guid then the spell id.
    #[test]
    fn a_trainer_buy_spell_request_reads_guid_then_spell() {
        let mut body = 1_u64.to_le_bytes().to_vec();
        body.extend_from_slice(&2740_u32.to_le_bytes());
        assert_eq!(
            read_trainer_buy_spell(&body).expect("12 bytes parses"),
            TrainerBuySpell {
                trainer: 1,
                spell: 2740
            }
        );
    }
}
