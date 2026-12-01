//! `SMSG_CAST_RESULT` — the caster's own answer to "did that spell go off?".
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_CAST_RESULT` `0x130` | `u32` spell + `u8` status (+ `u8` reason and per-reason extras on a failure) |
//!
//! ## The success and the failure are different LENGTHS, not different values of one field
//!
//! ```text
//! data << uint32(spellInfo->Id);
//! if (result != SPELL_CAST_OK && !HasAttribute(DO_NOT_REPORT_SPELL_FAILURE))
//! {
//!     data << uint8(2);            // status = fail
//!     data << uint8(reason);
//!     switch (result) { ... }      // per-reason extras
//! }
//! else
//!     data << uint8(0);            // status = ok
//! ```
//!
//! So a success is five bytes and a failure is at least six. The typed vanilla model flips the
//! ok/fail polarity of the status byte; this is the reference's.
//!
//! Note the `else`: a failure on a spell carrying `SPELL_ATTR_EX2_DO_NOT_REPORT_SPELL_FAILURE`
//! goes out as an **OK**, not as a suppressed packet. That decision belongs to the caller — the
//! attribute is not on the wire.
//!
//! ## The extras are a per-reason tail of whole words
//!
//! Every arm of the reference's `switch` appends `uint32`s and nothing narrower:
//!
//! | reason | extras |
//! |---|---|
//! | `SPELL_FAILED_NOT_READY` | the permanent-cooldown flag, but only if the spell has `SPELL_ATTR_COOLDOWN_ON_EVENT` |
//! | `SPELL_FAILED_REQUIRES_SPELL_FOCUS` | `spellInfo->RequiresSpellFocus` |
//! | `SPELL_FAILED_TOTEMS` | every non-zero entry of `spellInfo->Totem` — a VARIABLE count |
//! | `SPELL_FAILED_EQUIPPED_ITEM_CLASS{,_MAINHAND,_OFFHAND}` | the item class AND its subclass mask |
//! | `SPELL_FAILED_NEED_EXOTIC_AMMO` | the subclass mask alone |
//! | `SPELL_FAILED_REAGENTS` / `SPELL_FAILED_PREVENTED_BY_MECHANIC` | `param1` |
//! | `SPELL_FAILED_MIN_SKILL` | a literal `uint32(0)` |
//!
//! Which extras a reason takes is a property of the spell, not of the wire, so this builder takes
//! them as a slice: the caller reads the template and hands over the words. `SPELL_FAILED_REQUIRES_AREA`
//! is the one arm that appends nothing — its write is commented out in the reference with a
//! `[-ZERO]` marker.
//!
//! upstream: classic/src/game/Spells/Spell.cpp `Spell::SendCastResult` (:3844-3899).

use crate::ServerOpcode;
use crate::opcodes::SMSG_CAST_RESULT;

/// The status byte for a cast that went off. upstream: Spell.cpp:3897.
pub const STATUS_OK: u8 = 0;
/// The status byte for a refused cast. upstream: Spell.cpp:3851.
pub const STATUS_FAIL: u8 = 2;

/// `SMSG_CAST_RESULT` confirming a successful cast: the spell, then `0`.
///
/// Without it the client's pending-cast state never clears and the spell bar stays locked, so this
/// is not an optional acknowledgement.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendCastResult` (:3847, :3897).
#[must_use]
pub fn cast_result_ok(spell: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(5);
    body.extend_from_slice(&spell.to_le_bytes());
    body.push(STATUS_OK);
    (SMSG_CAST_RESULT, body)
}

/// `SMSG_CAST_RESULT` refusing a cast: the spell, `2`, the reason byte, then the reason's extras.
///
/// `reason` is a plain `u8` — `uint8(result)` with no validation beyond the passive-spell
/// substitution, which is the caller's. `extras` is the per-reason word tail; see the module doc
/// for which reason takes which, and pass `&[]` for the reasons that take none.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendCastResult` (:3849-3894).
#[must_use]
pub fn cast_result_fail(spell: u32, reason: u8, extras: &[u32]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(6 + extras.len() * 4);
    body.extend_from_slice(&spell.to_le_bytes());
    body.push(STATUS_FAIL);
    body.push(reason);
    for extra in extras {
        body.extend_from_slice(&extra.to_le_bytes());
    }
    (SMSG_CAST_RESULT, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A success is FIVE bytes and a failure is at least six — the difference is a field's
    /// presence, not a field's value.
    ///
    /// The typed vanilla model flips this polarity, so the status byte is asserted against the
    /// reference's own literals (`uint8(2)` for fail at :3851, `uint8(0)` for ok at :3897) rather
    /// than against a name.
    #[test]
    fn a_success_is_five_bytes_and_a_failure_is_six() {
        // Frostbolt (116) went off.
        let (opcode, ok) = cast_result_ok(116);
        assert_eq!(u16::from(opcode), 0x0130);
        let mut want = 116_u32.to_le_bytes().to_vec();
        want.push(0);
        assert_eq!(ok, want);

        // ...and refused, with SPELL_FAILED_NOT_READY (4).
        let (_, fail) = cast_result_fail(116, 4, &[]);
        let mut want = 116_u32.to_le_bytes().to_vec();
        want.push(2);
        want.push(4);
        assert_eq!(fail, want);
        assert_eq!(fail.len(), ok.len() + 1);
    }

    /// The extras are whole `u32`s appended after the reason byte, in the order given.
    ///
    /// The equipped-item arms append TWO words (class, then subclass mask) and the totem arm
    /// appends a variable number, so a builder that could take only one would be unable to express
    /// either.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp (:3873-3878, :3868-3872).
    #[test]
    fn the_extras_ride_as_whole_words_after_the_reason() {
        // SPELL_FAILED_EQUIPPED_ITEM_CLASS: class 2 (weapon), subclass mask for swords.
        let (_, two) = cast_result_fail(2098, 0x2E, &[2, 0x0000_0084]);
        let mut want = 2098_u32.to_le_bytes().to_vec();
        want.push(2);
        want.push(0x2E);
        want.extend_from_slice(&2_u32.to_le_bytes());
        want.extend_from_slice(&0x0000_0084_u32.to_le_bytes());
        assert_eq!(two, want);

        // SPELL_FAILED_TOTEMS: a variable run, here two of the four slots filled.
        let (_, totems) = cast_result_fail(8017, 0x60, &[5175, 5176]);
        assert_eq!(totems.len(), 4 + 1 + 1 + 2 * 4);
        assert_eq!(totems.get(6..10), Some(&5175_u32.to_le_bytes()[..]));
        assert_eq!(totems.get(10..14), Some(&5176_u32.to_le_bytes()[..]));
    }

    /// A reason the reference's own enum does not name still rides out: the write is
    /// `uint8(result)` with no range check.
    #[test]
    fn an_unmodelled_reason_is_not_clamped() {
        let (_, body) = cast_result_fail(116, 0xFE, &[]);
        assert_eq!(body.get(5), Some(&0xFE));
    }
}
