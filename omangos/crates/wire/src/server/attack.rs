//! The melee attack handshake and the AI reaction notice.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `CMSG_ATTACKSWING` `0x141` | in | `u64` victim guid |
//! | `CMSG_ATTACKSTOP` `0x142` | in | empty |
//! | `SMSG_ATTACKSTART` `0x143` | out | `u64` attacker + `u64` victim, both FULL |
//! | `SMSG_ATTACKSTOP` `0x144` | out | PACKED attacker + PACKED victim + `u32` dead flag |
//! | `SMSG_ATTACKERSTATEUPDATE` `0x14A` | out | `u32` hit info + two PACKED guids + damage + lines + state |
//! | `SMSG_ATTACKSWING_NOTINRANGE` `0x145` | out | empty |
//! | `SMSG_ATTACKSWING_BADFACING` `0x146` | out | empty |
//! | `SMSG_ATTACKSWING_DEADTARGET` `0x148` | out | empty |
//! | `SMSG_ATTACKSWING_CANT_ATTACK` `0x149` | out | empty |
//! | `SMSG_AI_REACTION` `0x13C` | out | `u64` guid + `u32` reaction |
//!
//! ## The swing errors carry no body at all — and the run has a hole in it
//!
//! All four are `WorldPacket data(OP, 0); GetSession()->SendPacket(data);`. The opcode IS the
//! message, so a builder for them exists to bind the opcode to an empty body once, where the
//! ledger and the golden test can both see it, rather than four bare `Vec::new()`s at the call
//! sites.
//!
//! `0x147` between BADFACING and DEADTARGET is `SMSG_ATTACKSWING_NOTSTANDING`
//! (`Player::SendAttackSwingNotStanding`), which this port never sends — it has no sit/stand
//! refusal on the melee path — so it gets no builder rather than an untested one. That is why the
//! four numbers below are not consecutive.
//!
//! ## Adjacent opcodes, opposite guid conventions
//!
//! `SMSG_ATTACKSTART` (`0x143`) writes `GetObjectGuid()` twice — eight bytes each. Its immediate
//! neighbour `SMSG_ATTACKSTOP` (`0x144`) writes `GetPackGUID()` twice. Nothing about the pair
//! suggests the difference: they are consecutive numbers, sent from adjacent methods, and the stop
//! packet's reserve of `(4 + 16)` is explicitly commented "we guess size" upstream. The width has
//! to come from the `<<`, and each is pinned below with a guid whose high zero octets a packed
//! encoding would compress away.
//!
//! ## The swing log's damage lines are a COUNTED run, and its resist is signed
//!
//! `SendAttackStateUpdate` writes `uint8(lines)` — the weapon's subdamage line count — and then
//! that many `{school, float damage, uint32 damage, uint32 absorb, int32 resist}` records. A
//! builder that hard-codes one line cannot express a weapon with two, and one that writes the
//! count without matching the run desynchronises everything after it.
//!
//! The school field is the school INDEX, not the mask: the reference writes
//! `GetFirstSchoolInMask(line.damageSchoolMask)`, which returns the position of the lowest set
//! bit — so `SPELL_SCHOOL_MASK_NORMAL` (`1`) maps to `SPELL_SCHOOL_NORMAL` (`0`), not to `1`,
//! which is `SPELL_SCHOOL_HOLY`. Writing the mask would recolour every physical hit as holy.
//!
//! `resist` is `int32`. The others in the record are unsigned.
//!
//! ## The hit-info word is an accumulator, not an enum
//!
//! `calcDamageInfo->HitInfo` is a base swing bit for the hand OR'd with the outcome's flag, and
//! an evade sets TWO (`HITINFO_MISS | HITINFO_SWINGNOHITSOUND`). `wow_world_messages`' `HitInfo`
//! is a closed enum over one value, which cannot represent that at all.
//!
//! A trailing debug block rides the packet when `HITINFO_UNK0` is set. This port never sets it, so
//! the block has no builder rather than an untested one.
//!
//! upstream: classic/src/game/Entities/Unit.cpp `Unit::SendAttackStateUpdate` (:6091-6126),
//! `Unit::SendMeleeAttackStart` (:2810-2818),
//! `Unit::SendMeleeAttackStop` (:2820-2828) and `Unit::SendAIReaction` (:6064-6073); inbound,
//! classic/src/game/Combat/CombatHandler.cpp `WorldSession::HandleAttackSwingOpcode` (:26-29) and
//! `WorldSession::HandleAttackStopOpcode` (:59-62).

use crate::opcodes::{
    SMSG_AI_REACTION, SMSG_ATTACKERSTATEUPDATE, SMSG_ATTACKSTART, SMSG_ATTACKSTOP,
    SMSG_ATTACKSWING_BADFACING, SMSG_ATTACKSWING_CANT_ATTACK, SMSG_ATTACKSWING_DEADTARGET,
    SMSG_ATTACKSWING_NOTINRANGE, ServerOpcode,
};
use crate::write_packed_guid;

/// Builds `SMSG_ATTACKSTART` — two FULL guids, no trailing field.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendMeleeAttackStart` (:2812-2814) —
/// `WorldPacket data(SMSG_ATTACKSTART, 8 + 8); data << GetObjectGuid();
/// data << victim.GetObjectGuid();`
#[must_use]
pub fn attack_start(attacker: u64, victim: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&attacker.to_le_bytes());
    body.extend_from_slice(&victim.to_le_bytes());
    (SMSG_ATTACKSTART, body)
}

/// Builds `SMSG_ATTACKSTOP` — two PACKED guids and a dead flag.
///
/// The final word is `uint32(IsDead() ? 1 : 0)` for the ATTACKER, not the victim: the reference
/// calls this on the attacker and asks whether *it* is dead.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendMeleeAttackStop` (:2822-2825) —
/// `WorldPacket data(SMSG_ATTACKSTOP, (4 + 16)); data << GetPackGUID();
/// data << victim.GetPackGUID(); data << uint32(IsDead() ? 1 : 0);`
#[must_use]
pub fn attack_stop(attacker: u64, victim: u64, attacker_dead: bool) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + 4 + 4);
    write_packed_guid(attacker, &mut body);
    write_packed_guid(victim, &mut body);
    body.extend_from_slice(&u32::from(attacker_dead).to_le_bytes());
    (SMSG_ATTACKSTOP, body)
}

/// Builds `SMSG_AI_REACTION` — a full guid and the reaction code.
///
/// The reaction rides as a plain `uint32`; the reference casts its `AiReaction` enum straight into
/// the write and never range-checks it.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendAIReaction` (:6066-6069) —
/// `WorldPacket data(SMSG_AI_REACTION, 12); data << GetObjectGuid();
/// data << uint32(reactionType);`
#[must_use]
pub fn ai_reaction(unit: u64, reaction: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&unit.to_le_bytes());
    body.extend_from_slice(&reaction.to_le_bytes());
    (SMSG_AI_REACTION, body)
}

/// `HITINFO_NORMALSWING2` — the main hand's base swing bit.
/// upstream: classic/src/game/Entities/Unit.h `HitInfo`.
pub const HITINFO_NORMALSWING2: u32 = 0x0000_0002;
/// `HITINFO_LEFTSWING` — the off hand's base swing bit.
pub const HITINFO_LEFTSWING: u32 = 0x0000_0004;
/// `HITINFO_MISS`.
pub const HITINFO_MISS: u32 = 0x0000_0010;
/// `HITINFO_ABSORB` — some of the swing was absorbed; plays the absorb sound.
/// upstream: classic/src/game/Entities/Unit.h:182.
pub const HITINFO_ABSORB: u32 = 0x0000_0020;
/// `HITINFO_CRITICALHIT`.
pub const HITINFO_CRITICALHIT: u32 = 0x0000_0080;
/// `HITINFO_BLOCK`.
pub const HITINFO_BLOCK: u32 = 0x0000_0800;
/// `HITINFO_GLANCING`.
pub const HITINFO_GLANCING: u32 = 0x0000_4000;
/// `HITINFO_CRUSHING`.
pub const HITINFO_CRUSHING: u32 = 0x0000_8000;
/// `HITINFO_SWINGNOHITSOUND` — an evade rides this WITH [`HITINFO_MISS`].
/// upstream: classic/src/game/Entities/Unit.h:191.
pub const HITINFO_SWINGNOHITSOUND: u32 = 0x0008_0000;

/// `VICTIMSTATE_UNAFFECTED` — a MISS, not "normal".
/// upstream: classic/src/game/Entities/Unit.h `VictimState`.
pub const VICTIMSTATE_UNAFFECTED: u32 = 0;
/// `VICTIMSTATE_NORMAL`.
pub const VICTIMSTATE_NORMAL: u32 = 1;
/// `VICTIMSTATE_DODGE`.
pub const VICTIMSTATE_DODGE: u32 = 2;
/// `VICTIMSTATE_PARRY`.
pub const VICTIMSTATE_PARRY: u32 = 3;
/// `VICTIMSTATE_BLOCKS` — only when the shield covered the WHOLE swing.
pub const VICTIMSTATE_BLOCKS: u32 = 5;
/// `VICTIMSTATE_EVADES` — the state that renders the floating "Evade".
/// upstream: classic/src/game/Entities/Unit.h:169.
pub const VICTIMSTATE_EVADES: u32 = 6;
/// `VICTIMSTATE_IS_IMMUNE` — the victim is immune to every damage line of the swing.
/// upstream: classic/src/game/Entities/Unit.h:170.
pub const VICTIMSTATE_IS_IMMUNE: u32 = 7;

/// One subdamage record of a swing.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendAttackStateUpdate` (:6110-6116).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeleeDamageLine {
    /// `GetFirstSchoolInMask(line.damageSchoolMask)` — the school INDEX, not the mask.
    pub school: u32,
    /// The line's damage, written twice: once as a `float`, then as a `uint32`.
    pub damage: u32,
    /// Absorbed amount.
    pub absorb: u32,
    /// Resisted amount — SIGNED, unlike its neighbours.
    pub resist: i32,
}

/// Builds `SMSG_ATTACKERSTATEUPDATE` — the swing log the client renders damage and hit-table
/// outcomes from.
///
/// `hit_info` is an accumulator and `damage_state` a `VictimState`; both are plain words the
/// reference never validates, so the outcome-to-flags mapping stays in `world-core`.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendAttackStateUpdate` (:6100-6125).
#[must_use]
#[expect(clippy::too_many_arguments)] // one parameter per wire field, in wire order
pub fn attacker_state_update(
    hit_info: u32,
    attacker: u64,
    victim: u64,
    total_damage: u32,
    lines: &[MeleeDamageLine],
    damage_state: u32,
    spell_id: u32,
    blocked: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(48 + lines.len() * 20);
    body.extend_from_slice(&hit_info.to_le_bytes());
    write_packed_guid(attacker, &mut body);
    write_packed_guid(victim, &mut body);
    body.extend_from_slice(&total_damage.to_le_bytes());
    body.push(u8::try_from(lines.len()).unwrap_or(u8::MAX));
    for line in lines {
        body.extend_from_slice(&line.school.to_le_bytes());
        #[expect(
            clippy::cast_precision_loss,
            reason = "the reference writes this same float(line.damage) narrowing"
        )]
        body.extend_from_slice(&(line.damage as f32).to_le_bytes());
        body.extend_from_slice(&line.damage.to_le_bytes());
        body.extend_from_slice(&line.absorb.to_le_bytes());
        body.extend_from_slice(&line.resist.to_le_bytes());
    }
    body.extend_from_slice(&damage_state.to_le_bytes());
    body.extend_from_slice(&0_u32.to_le_bytes()); // "unknown, usually seen with -1, 0 and 1000"
    body.extend_from_slice(&spell_id.to_le_bytes());
    body.extend_from_slice(&blocked.to_le_bytes());
    (SMSG_ATTACKERSTATEUPDATE, body)
}

/// `SMSG_ATTACKSWING_NOTINRANGE` — the swing was refused because the victim is too far.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendAttackSwingNotInRange` (:16383-16387)
/// — `WorldPacket data(SMSG_ATTACKSWING_NOTINRANGE, 0);`
#[must_use]
pub fn swing_not_in_range() -> (ServerOpcode, Vec<u8>) {
    (SMSG_ATTACKSWING_NOTINRANGE, Vec::new())
}

/// `SMSG_ATTACKSWING_BADFACING` — the swing was refused because the victim is not in front.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendAttackSwingBadFacingAttack`
/// (:16435-16439) — `WorldPacket data(SMSG_ATTACKSWING_BADFACING, 0);`
#[must_use]
pub fn swing_bad_facing() -> (ServerOpcode, Vec<u8>) {
    (SMSG_ATTACKSWING_BADFACING, Vec::new())
}

/// `SMSG_ATTACKSWING_DEADTARGET` — the swing was refused because the victim is already dead.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendAttackSwingDeadTarget`
/// (:16417-16421) — `WorldPacket data(SMSG_ATTACKSWING_DEADTARGET, 0);`
#[must_use]
pub fn swing_dead_target() -> (ServerOpcode, Vec<u8>) {
    (SMSG_ATTACKSWING_DEADTARGET, Vec::new())
}

/// `SMSG_ATTACKSWING_CANT_ATTACK` — the swing was refused outright (friendly, immune, invalid).
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendAttackSwingCantAttack`
/// (:16423-16427) — `WorldPacket data(SMSG_ATTACKSWING_CANT_ATTACK, 0);`
#[must_use]
pub fn swing_cant_attack() -> (ServerOpcode, Vec<u8>) {
    (SMSG_ATTACKSWING_CANT_ATTACK, Vec::new())
}

/// Reads `CMSG_ATTACKSWING`'s victim guid, or `None` when the body is short.
///
/// A full eight-byte read (`recv_data >> guid`). The reference then rejects a guid that is not a
/// unit, which is a gameplay check on the value rather than a parse failure, so it stays in
/// `world-core`.
///
/// upstream: classic/src/game/Combat/CombatHandler.cpp `WorldSession::HandleAttackSwingOpcode`
/// (:28-29).
#[must_use]
pub fn read_attack_swing(body: &[u8]) -> Option<u64> {
    let raw: [u8; 8] = body.get(0..8)?.try_into().ok()?;
    Some(u64::from_le_bytes(raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two full guids, sixteen bytes, and no trailing word — the zero octets stay.
    #[test]
    fn attack_start_writes_two_unpacked_guids() {
        // Arrange / Act
        let (opcode, body) = attack_start(0x2A, 0x1B);

        // Assert
        assert_eq!(opcode, SMSG_ATTACKSTART);
        assert_eq!(body.len(), 16, "8 + 8, and nothing after");
        assert_eq!(body.get(0..8), Some(&[0x2A, 0, 0, 0, 0, 0, 0, 0][..]));
        assert_eq!(body.get(8..16), Some(&[0x1B, 0, 0, 0, 0, 0, 0, 0][..]));
    }

    /// Its NEIGHBOUR packs the same two guids. Same inputs as the test above, so the contrast is
    /// the assertion: sixteen bytes of guid there, four here.
    #[test]
    fn attack_stop_packs_the_same_guids_its_neighbour_sends_full() {
        // Arrange / Act
        let (opcode, body) = attack_stop(0x2A, 0x1B, false);

        // Assert
        assert_eq!(opcode, SMSG_ATTACKSTOP);
        let mut want = Vec::new();
        want.extend_from_slice(&[0x01, 0x2A]); // mask + one significant byte
        want.extend_from_slice(&[0x01, 0x1B]);
        want.extend_from_slice(&0_u32.to_le_bytes());
        assert_eq!(body, want);
        assert_eq!(body.len(), 8, "not the 20 its `(4 + 16)` guess reserves");
    }

    /// The trailing word is the ATTACKER's dead flag, and it is the only thing that changes.
    #[test]
    fn the_stop_flag_is_the_attackers_own_dead_state() {
        // Arrange / Act
        let (_, alive) = attack_stop(0x2A, 0x1B, false);
        let (_, dead) = attack_stop(0x2A, 0x1B, true);

        // Assert
        assert_eq!(alive.get(4..8), Some(&0_u32.to_le_bytes()[..]));
        assert_eq!(dead.get(4..8), Some(&1_u32.to_le_bytes()[..]));
        assert_eq!(alive.get(0..4), dead.get(0..4), "only the flag differs");
    }

    /// A full guid and an unvalidated reaction word.
    #[test]
    fn an_ai_reaction_is_a_full_guid_and_a_word() {
        // Arrange / Act: 2 is `AI_REACTION_HOSTILE`.
        let (opcode, body) = ai_reaction(0x2A, 2);

        // Assert
        assert_eq!(opcode, SMSG_AI_REACTION);
        assert_eq!(body.len(), 12, "the size the reference reserves");
        assert_eq!(body.get(0..8), Some(&[0x2A, 0, 0, 0, 0, 0, 0, 0][..]));
        assert_eq!(body.get(8..12), Some(&2_u32.to_le_bytes()[..]));
    }

    /// A reaction the reference's own enum does not name still rides out — the field is written
    /// as a plain `uint32` with no range check.
    #[test]
    fn an_unmodelled_reaction_code_is_not_clamped() {
        assert_eq!(
            ai_reaction(1, 9_999).1.get(8..12),
            Some(&9_999_u32.to_le_bytes()[..])
        );
    }

    /// Every swing refusal is its own opcode with nothing behind it.
    ///
    /// The empty body is the whole layout, so what can go wrong is the opcode — and the four
    /// numbers are not consecutive (`0x147` is the `NOTSTANDING` this port does not send), which
    /// is exactly the shape an off-by-one produces.
    ///
    /// Numbers read from `Opcodes.cpp` (:353-357), not from this crate's own table.
    #[test]
    fn the_swing_refusals_are_bodiless_and_keep_their_own_numbers() {
        for (built, want) in [
            (swing_not_in_range(), 0x0145_u16),
            (swing_bad_facing(), 0x0146),
            (swing_dead_target(), 0x0148),
            (swing_cant_attack(), 0x0149),
        ] {
            let (opcode, body) = built;
            assert_eq!(u16::from(opcode), want, "{opcode:?} number");
            assert!(body.is_empty(), "{opcode:?} carries no body");
        }
    }

    /// The swing request is one full guid; a short body is not a swing.
    #[test]
    fn a_swing_request_is_one_full_guid() {
        // Arrange / Act / Assert
        assert_eq!(read_attack_swing(&0x2A_u64.to_le_bytes()), Some(0x2A));
        assert_eq!(read_attack_swing(&[0u8; 7]), None, "seven bytes is short");
        assert_eq!(read_attack_swing(&[]), None, "an empty body is not a swing");
    }
}
