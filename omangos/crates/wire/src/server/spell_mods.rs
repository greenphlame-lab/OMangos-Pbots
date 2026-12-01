//! The two spell-modifier notices the client uses to render talent-adjusted tooltips.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_SET_FLAT_SPELL_MODIFIER` `0x266` | `u8` effect index + `u8` op + `i32` value |
//! | `SMSG_SET_PCT_SPELL_MODIFIER` `0x267` | the same three fields |
//!
//! One body, two opcodes: the reference picks the opcode from the modifier's `SpellModType` and
//! then writes an identical `(1 + 1 + 4)` body either way.
//!
//! ## The value is SIGNED
//!
//! `data << int32(val)` — and the sign is load-bearing rather than incidental. A modifier's
//! running total is summed across every modifier sharing the op and effect mask, and reductions
//! are negative: Improved Fireball's cast-time cut, cost reductions, threat drops. A field typed
//! unsigned here forces callers to bit-reinterpret their `i32` to hand it over, which is what this
//! port did before this module existed.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::AddSpellMod` (:16841-16863) and
//! `Player::SendAllSpellMods` (:16877-16900) — `WorldPacket data(opcode, (1 + 1 + 4));
//! data << uint8(eff); data << uint8(mod->op); data << int32(val);`

use crate::opcodes::{SMSG_SET_FLAT_SPELL_MODIFIER, SMSG_SET_PCT_SPELL_MODIFIER, ServerOpcode};

/// Which of the two opcodes a modifier rides under. upstream: `SpellModType`
/// (`SPELLMOD_FLAT` / `SPELLMOD_PCT`), which the reference reads to pick the opcode and nothing
/// else — the body is identical.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModKind {
    /// `SPELLMOD_FLAT` — an absolute adjustment.
    Flat,
    /// `SPELLMOD_PCT` — a percentage adjustment.
    Pct,
}

/// Builds `SMSG_SET_FLAT_SPELL_MODIFIER` or `SMSG_SET_PCT_SPELL_MODIFIER`.
///
/// `effect_index` is the bit position in the modifier's 64-bit family mask, `op` the
/// `SpellModOp`, and `value` the running total for that pair — signed, because reductions are
/// negative.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::AddSpellMod` (:16852-16856) —
/// `data << uint8(eff); data << uint8(mod->op); data << int32(val);`
#[must_use]
pub fn set_spell_modifier(
    kind: ModKind,
    effect_index: u8,
    op: u8,
    value: i32,
) -> (ServerOpcode, Vec<u8>) {
    let opcode = match kind {
        ModKind::Flat => SMSG_SET_FLAT_SPELL_MODIFIER,
        ModKind::Pct => SMSG_SET_PCT_SPELL_MODIFIER,
    };
    let mut body = Vec::with_capacity(6);
    body.push(effect_index);
    body.push(op);
    body.extend_from_slice(&value.to_le_bytes());
    (opcode, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two bytes then a word, in that order — the size the reference reserves.
    #[test]
    fn a_modifier_is_two_bytes_then_a_signed_word() {
        // Arrange / Act: effect 3, op 7, +12.
        let (opcode, body) = set_spell_modifier(ModKind::Flat, 3, 7, 12);

        // Assert
        assert_eq!(opcode, SMSG_SET_FLAT_SPELL_MODIFIER);
        assert_eq!(body.len(), 6, "1 + 1 + 4");
        assert_eq!(body.first(), Some(&3), "effect index");
        assert_eq!(body.get(1), Some(&7), "op");
        assert_eq!(body.get(2..6), Some(&12_i32.to_le_bytes()[..]), "value");
    }

    /// A negative total rides as two's complement, which is the whole reason the field is `i32`.
    /// A cast-time or cost reduction is the ordinary case, not an edge one.
    #[test]
    fn a_reduction_rides_as_a_negative_word() {
        // Arrange / Act: Improved Fireball's -0.5s shape — a negative running total.
        let (_, body) = set_spell_modifier(ModKind::Pct, 0, 10, -500);

        // Assert
        assert_eq!(body.get(2..6), Some(&(-500_i32).to_le_bytes()[..]));
        assert_eq!(
            body.get(2..6),
            Some(&[0x0C, 0xFE, 0xFF, 0xFF][..]),
            "two's complement, little-endian",
        );
    }

    /// The two kinds differ ONLY by opcode: same three fields, same six bytes.
    #[test]
    fn flat_and_pct_share_one_body_and_differ_only_in_opcode() {
        // Arrange / Act
        let (flat_op, flat) = set_spell_modifier(ModKind::Flat, 5, 2, -1);
        let (pct_op, pct) = set_spell_modifier(ModKind::Pct, 5, 2, -1);

        // Assert
        assert_eq!(flat_op, SMSG_SET_FLAT_SPELL_MODIFIER);
        assert_eq!(pct_op, SMSG_SET_PCT_SPELL_MODIFIER);
        assert_ne!(flat_op, pct_op);
        assert_eq!(flat, pct, "the reference writes the same body for both");
    }

    /// The effect index runs to 63 — one bit per position in the 64-bit family mask — and the op
    /// byte is written unvalidated, so neither is range-checked here either.
    #[test]
    fn the_highest_effect_index_and_an_unmodelled_op_both_ride_out() {
        // Arrange / Act: `for (int eff = 0; eff < 64; ++eff)` tops out at 63.
        let (_, body) = set_spell_modifier(ModKind::Flat, 63, 255, i32::MIN);

        // Assert
        assert_eq!(body.first(), Some(&63));
        assert_eq!(body.get(1), Some(&255), "the op byte is not range-checked");
        assert_eq!(body.get(2..6), Some(&i32::MIN.to_le_bytes()[..]));
    }
}
