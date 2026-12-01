//! The two `SpellVisualKit.dbc` notices — the visual an object emits, and the impact it takes.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_PLAY_SPELL_VISUAL` `0x1F3` | `u64` guid + `u32` kit index |
//! | `SMSG_PLAY_SPELL_IMPACT` `0x1F7` | `u64` guid + `u32` kit index |
//!
//! ## Identical layouts, opposite subjects
//!
//! Both are `data << guid; data << uint32(kit)`, so nothing about the BYTES tells the two apart —
//! only the opcode does. They are also not interchangeable: the visual plays *on* the caster or
//! the object emitting it (`WorldObject::SendPlaySpellVisual` writes `GetObjectGuid()`), the
//! impact plays on the recipient (`HandleTrainerBuySpellOpcode` writes `_player->GetObjectGuid()`
//! for the buyer while the visual in the same handler names the trainer). Sending one for the
//! other produces a well-formed packet that animates the wrong end of the interaction.
//!
//! ## The reserve on the visual sender lies by eight
//!
//! `WorldPacket data(SMSG_PLAY_SPELL_VISUAL, 4)` at `Object.cpp:2439` is followed by a guid AND a
//! word — twelve bytes into a four-byte hint. The other two senders reserve `8 + 4` and `12`.
//! `WorldPacket`'s first argument has never been a body size.
//!
//! upstream: classic/src/game/Entities/Object.cpp `WorldObject::SendPlaySpellVisual` (:2439-2442),
//! classic/src/game/Server/WorldSession.cpp (:1227-1229),
//! classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleTrainerBuySpellOpcode`
//! (:298-301).

use crate::ServerOpcode;
use crate::opcodes::{SMSG_PLAY_SPELL_IMPACT, SMSG_PLAY_SPELL_VISUAL};

/// The body both notices share: a FULL guid, then the `SpellVisualKit.dbc` index.
fn guid_and_kit(unit: u64, kit: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&unit.to_le_bytes());
    body.extend_from_slice(&kit.to_le_bytes());
    body
}

/// `SMSG_PLAY_SPELL_VISUAL` — play a visual kit on the named object.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::SendPlaySpellVisual` (:2439-2442).
#[must_use]
pub fn play_spell_visual(unit: u64, kit: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_PLAY_SPELL_VISUAL, guid_and_kit(unit, kit))
}

/// `SMSG_PLAY_SPELL_IMPACT` — play an impact kit on the named object.
///
/// Same body as [`play_spell_visual`], different opcode and different subject; see the module doc.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp
/// `WorldSession::HandleTrainerBuySpellOpcode` (:298-301).
#[must_use]
pub fn play_spell_impact(unit: u64, kit: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_PLAY_SPELL_IMPACT, guid_and_kit(unit, kit))
}

#[cfg(test)]
mod tests {
    use super::{play_spell_impact, play_spell_visual};

    /// The bodies are identical and the opcodes are not — which is the only thing that can go
    /// wrong here, so it is what the test pins.
    ///
    /// The numbers are transcribed from `Opcodes.h:537` and `:541` rather than read back from
    /// `crate::opcodes`, and the expected bytes are written out by hand rather than round-tripped
    /// through `guid_and_kit`.
    ///
    /// upstream: classic/src/game/Entities/NPCHandler.cpp (:298-300) — the trainer handler sends
    /// both, one after the other, with different guids.
    #[test]
    fn the_two_kits_share_a_body_and_not_an_opcode() {
        // Arrange: the trainer case — the visual names the trainer, the impact names the buyer.
        const TRAINER: u64 = 0xF130_0007_0000_1234;
        const BUYER: u64 = 0x0000_0000_0000_00C8;
        /// `0x016A`, the kit the reference's trainer handler uses for the impact.
        const KIT: u32 = 362;

        // Act
        let (visual_opcode, visual) = play_spell_visual(TRAINER, 0xB3);
        let (impact_opcode, impact) = play_spell_impact(BUYER, KIT);

        // Assert
        assert_eq!(u16::from(visual_opcode), 0x01F3, "Opcodes.h:537");
        assert_eq!(u16::from(impact_opcode), 0x01F7, "Opcodes.h:541");
        assert_ne!(visual_opcode, impact_opcode);

        assert_eq!(
            visual,
            vec![
                0x34, 0x12, 0x00, 0x00, 0x07, 0x00, 0x30, 0xF1, 0xB3, 0x00, 0x00, 0x00
            ],
            "guid little-endian, then the kit index",
        );
        assert_eq!(
            impact,
            vec![0xC8, 0, 0, 0, 0, 0, 0, 0, 0x6A, 0x01, 0x00, 0x00],
            "0x016A is 362, and it is the LAST four bytes, not the first",
        );
        assert_eq!(
            visual.len(),
            12,
            "the sender's `4` reserve is a hint, not a size"
        );
    }
}
