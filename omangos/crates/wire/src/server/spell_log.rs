//! `SMSG_SPELLLOGEXECUTE` — the per-effect "what this cast actually did" log.
//!
//! Upstream builds this packet incrementally while the effects run: [`SpellLog::Initialize`]
//! writes the header, every effect that has something worth showing calls `AddLog(effect, …)`,
//! and `Spell::_handle_finish_phase` flushes the whole thing with `SendToSet` (to the caster's
//! visibility set, self included) unless the spell carries `SPELL_ATTR_DO_NOT_LOG` or
//! `SPELL_ATTR_DO_NOT_DISPLAY`.
//!
//! The wire shape (`SpellLog::Initialize` + `SpellLog::SetCurrentEffect`):
//!
//! ```text
//! PackedGuid caster          // GetTrueCaster()->GetPackGUID()
//! u32        spell_id
//! u32        effect_block_count
//! per block: u32 effect_id
//!            u32 target_count
//!            target_count × a payload whose SHAPE DEPENDS ON THE EFFECT
//! ```
//!
//! The per-target payload is not uniform, which is why this is a hand-rolled builder and not a
//! struct: `SPELL_EFFECT_CREATE_ITEM` logs a bare item entry with no guid at all,
//! `SPELL_EFFECT_SUMMON` logs a **packed** guid where every other effect logs a raw `uint64`,
//! and `SPELL_EFFECT_POWER_DRAIN` logs a guid plus three scalars ending in an `f32`.
//!
//! # Why this is not `wow_world_messages::vanilla::SMSG_SPELLLOGEXECUTE`
//!
//! The typed crate has this packet, and it is wrong on 1.12 in two ways that cannot be worked
//! around from outside its sealed models:
//!
//! 1. **The per-effect target count is a hard-coded `1`.** `SpellLog::write_into_vec` emits
//!    `Self::AMOUNT_OF_LOGS_VALUE`, `pub const AMOUNT_OF_LOGS_VALUE: u32 = 0x01`. Upstream writes
//!    the real count — `SetCurrentEffect` reuses one effect block for every target that logs the
//!    same effect and back-patches the counter in `FinalizePrevious`. An area taunt
//!    (`SPELL_EFFECT_ATTACK_ME`, Challenging Shout) or a multi-target dispel is unrepresentable:
//!    the typed writer would claim one target and leave the rest as trailing garbage.
//! 2. **`SpellLog::Summon` carries a full 8-byte `Guid`.** Upstream's `EffectSummonTotem` logs
//!    `pTotem->GetPackGUID()` — a packed guid, 2..9 bytes. Byte counts and every field after it
//!    shift.
//!
//! Two lesser reasons: the effect id round-trips through the typed `SpellEffect` enum (an effect
//! id it does not know is a parse error rather than a `u32`), and `PowerDrain::power` is the typed
//! `Power` enum while upstream writes `uint32(powerType)` including `POWER_HAPPINESS`.
//!
//! # The effect-block count is per BLOCK here, not per `AddLog` call
//!
//! Upstream's `AddLog` does `++m_spellLogDataEffectsCounter` on **every** call, including the
//! calls that `SetCurrentEffect` folds into an existing block. Log one effect for three targets
//! and upstream's header says three effect blocks while the body holds one — the client reads off
//! the end of the packet. This builder writes the count the packet structure requires: the number
//! of effect blocks actually serialized. Byte-for-byte identical to upstream for the
//! single-target case (which is every logged effect in classic except the area taunt/threat ones),
//! and correct instead of self-contradictory for the rest.
//!
//! upstream: classic/src/game/Spells/Spell.h [`SpellLog`], classic/src/game/Spells/Spell.cpp
//! [`SpellLog::Initialize`] (:330-338), [`SpellLog::FinalizePrevious`] (:340-348),
//! [`SpellLog::SetCurrentEffect`] (:350-366), [`SpellLog::SendToSet`] (:368-382).

use crate::opcodes::{SMSG_SPELLLOGEXECUTE, ServerOpcode};
use crate::write_packed_guid;

/// One target's payload inside an effect block. The variant IS the payload shape upstream's
/// `AddLog` call for that effect passes after the effect id.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp — the `m_spellLog.AddLog(…)` calls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpellLogTarget {
    /// A raw `uint64` guid and nothing else — `AddLog(effect, target->GetObjectGuid())`.
    ///
    /// Used by `SPELL_EFFECT_OPEN_LOCK` (33), `SPELL_EFFECT_DISPEL` (38),
    /// `SPELL_EFFECT_THREAT` (63), `SPELL_EFFECT_DISTRACT` (69), `SPELL_EFFECT_SANCTUARY` (79),
    /// `SPELL_EFFECT_DISMISS_PET` (102), `SPELL_EFFECT_DISPEL_MECHANIC` (108),
    /// `SPELL_EFFECT_RESURRECT` (18) / `SPELL_EFFECT_RESURRECT_NEW` (113),
    /// `SPELL_EFFECT_ATTACK_ME` (114), `SPELL_EFFECT_SKIN_PLAYER_CORPSE` (116) and
    /// `SPELL_EFFECT_MODIFY_THREAT_PERCENT` (125).
    Guid(u64),
    /// A **packed** guid. The only effect that logs one is `SPELL_EFFECT_SUMMON` (28), from
    /// `Spell::EffectSummonTotem`'s `AddLog(SPELL_EFFECT_SUMMON, pTotem->GetPackGUID())`.
    PackedGuid(u64),
    /// A bare `uint32` entry with no guid: the created item's entry for
    /// `SPELL_EFFECT_CREATE_ITEM` (24), the consumed food's entry for
    /// `SPELL_EFFECT_FEED_PET` (101).
    Entry(u32),
    /// `SPELL_EFFECT_POWER_DRAIN` (8): the drained unit, the power actually taken, the power
    /// type as a raw `uint32`, and the caster's gain multiplier.
    ///
    /// upstream: `Spell::EffectPowerDrain` (:1788) — `AddLog(SPELL_EFFECT_POWER_DRAIN,
    /// unitTarget->GetObjectGuid(), new_damage, uint32(powerType), gainMultiplier)`.
    PowerDrain {
        /// The unit whose power pool was siphoned.
        target: u64,
        /// `new_damage` — the power removed, clamped to the target's current pool.
        amount: i32,
        /// `uint32(powerType)`, the raw `Powers` value (mana 0 … happiness 4).
        power: u32,
        /// `gainMultiplier` — `1.0` unless the caster shares the power type and is not the target.
        multiplier: f32,
    },
    /// `SPELL_EFFECT_ADD_EXTRA_ATTACKS` (19): the unit and the granted swing count.
    ///
    /// upstream: `Spell::EffectAddExtraAttacks` (:4881).
    ExtraAttacks {
        /// The unit granted the extra swings.
        target: u64,
        /// The effect's rolled `damage`, signed as upstream's `int32 damage` is.
        count: i32,
    },
    /// `SPELL_EFFECT_INTERRUPT_CAST` (68): the interrupted unit and the spell it lost.
    ///
    /// upstream: `Spell::EffectInterruptCast` (:3614) — only logged when something was
    /// actually interrupted.
    InterruptCast {
        /// The interrupted unit.
        target: u64,
        /// The id of the spell that was interrupted.
        interrupted_spell: u32,
    },
    /// `SPELL_EFFECT_DURABILITY_DAMAGE` (111): the player, the item, and the durability points.
    ///
    /// upstream: `Spell::EffectDurabilityDamage` (:5220, :5230) — `item` is the literal `-1`
    /// for the "all equipped items" arm and the item's entry for the single-slot arm.
    DurabilityDamage {
        /// The player losing durability.
        target: u64,
        /// `-1` for the whole-inventory arm, else the affected item's entry.
        item: i32,
        /// The effect's rolled `damage` in durability points.
        points: i32,
    },
}

impl SpellLogTarget {
    /// Appends this target's payload, in upstream's argument order.
    fn write(self, out: &mut Vec<u8>) {
        match self {
            Self::Guid(guid) => out.extend_from_slice(&guid.to_le_bytes()),
            Self::PackedGuid(guid) => write_packed_guid(guid, out),
            Self::Entry(entry) => out.extend_from_slice(&entry.to_le_bytes()),
            Self::PowerDrain {
                target,
                amount,
                power,
                multiplier,
            } => {
                out.extend_from_slice(&target.to_le_bytes());
                out.extend_from_slice(&amount.to_le_bytes());
                out.extend_from_slice(&power.to_le_bytes());
                out.extend_from_slice(&multiplier.to_le_bytes());
            }
            Self::ExtraAttacks { target, count } => {
                out.extend_from_slice(&target.to_le_bytes());
                out.extend_from_slice(&count.to_le_bytes());
            }
            Self::InterruptCast {
                target,
                interrupted_spell,
            } => {
                out.extend_from_slice(&target.to_le_bytes());
                out.extend_from_slice(&interrupted_spell.to_le_bytes());
            }
            Self::DurabilityDamage {
                target,
                item,
                points,
            } => {
                out.extend_from_slice(&target.to_le_bytes());
                out.extend_from_slice(&item.to_le_bytes());
                out.extend_from_slice(&points.to_le_bytes());
            }
        }
    }
}

/// One effect block: the effect id, then every target that effect logged, in the order the
/// effect processed them.
///
/// upstream: classic/src/game/Spells/Spell.cpp [`SpellLog::SetCurrentEffect`] — consecutive
/// `AddLog` calls for the same effect id share one block and bump its target counter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpellLogEffect<'a> {
    /// The `SPELL_EFFECT_*` id, written as a raw `uint32` exactly as upstream's
    /// `AddLog(uint32(SPELL_EFFECT_…), …)` does.
    pub effect: u32,
    /// The per-target payloads. Every payload in one block must be the same variant — the
    /// client parses them by the block's effect id.
    pub targets: &'a [SpellLogTarget],
}

/// The `SMSG_SPELLLOGEXECUTE` packet: the caster's PACKED guid, the spell id, the effect-block
/// count, then the blocks.
///
/// Returns `None` when nothing was logged, mirroring `SendToSet`'s
/// `if (!m_spellLogDataEffectsCounter) return;` — a cast with no loggable effect sends no packet
/// at all. The caller is `GetTrueCaster()`: the packet goes to that unit's visibility set with
/// self included (`SendMessageToSet(data, true)`).
///
/// Note for the eventual call sites: `SPELL_EFFECT_POWER_BURN` (62) must NOT log a
/// `SPELL_EFFECT_POWER_DRAIN` block. Upstream removed that entry from `Spell::EffectPowerBurn`
/// (`cec5d348b`); power burn is silent on this packet.
///
/// upstream: classic/src/game/Spells/Spell.cpp [`SpellLog::Initialize`] (:330-338) +
/// [`SpellLog::SendToSet`] (:368-382).
#[must_use]
pub fn spell_log_execute(
    caster: u64,
    spell_id: u32,
    effects: &[SpellLogEffect<'_>],
) -> Option<(ServerOpcode, Vec<u8>)> {
    let block_count = u32::try_from(effects.len()).ok()?;
    if block_count == 0 {
        return None;
    }

    let mut out = Vec::with_capacity(16 + effects.len() * 16);
    write_packed_guid(caster, &mut out);
    out.extend_from_slice(&spell_id.to_le_bytes());
    out.extend_from_slice(&block_count.to_le_bytes());

    for block in effects {
        out.extend_from_slice(&block.effect.to_le_bytes());
        let target_count = u32::try_from(block.targets.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&target_count.to_le_bytes());
        for &target in block.targets {
            target.write(&mut out);
        }
    }

    Some((SMSG_SPELLLOGEXECUTE, out))
}

#[cfg(test)]
mod tests {
    use super::{SMSG_SPELLLOGEXECUTE, SpellLogEffect, SpellLogTarget, spell_log_execute};

    /// A drain-life-shaped cast: `SPELL_EFFECT_POWER_DRAIN` (8) on one target.
    ///
    /// The bytes, in upstream's write order: the caster's PACKED guid
    /// (`SpellLog::Initialize`'s `GetTrueCaster()->GetPackGUID()`), `uint32` spell id, `uint32`
    /// effect-block count, then the one block — `uint32` effect id, `uint32` target count, and
    /// `AddLog`'s four arguments: `uint64` guid, `int32 new_damage`, `uint32(powerType)`,
    /// `float gainMultiplier`.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectPowerDrain` (:1788).
    #[test]
    fn power_drain_block_is_packed_caster_spell_counts_then_guid_amount_power_multiplier() {
        // Arrange
        let targets = [SpellLogTarget::PowerDrain {
            target: 0x0000_0000_0000_2A2B,
            amount: 120,
            power: 0, // POWER_MANA
            multiplier: 1.0,
        }];
        let effects = [SpellLogEffect {
            effect: 8, // SPELL_EFFECT_POWER_DRAIN
            targets: &targets,
        }];

        // Act
        let (_, body) = spell_log_execute(0x0000_0000_0001_0203, 5138, &effects)
            .expect("one logged effect makes a body");

        // Assert
        assert_eq!(
            body,
            vec![
                // caster packed guid 0x0001_0203: mask 0b0000_0111, then 03 02 01
                0x07, 0x03, 0x02, 0x01, //
                // spell id 5138 = 0x1412
                0x12, 0x14, 0x00, 0x00, //
                // effect block count = 1
                0x01, 0x00, 0x00, 0x00, //
                // effect id 8 (SPELL_EFFECT_POWER_DRAIN)
                0x08, 0x00, 0x00, 0x00, //
                // target count = 1
                0x01, 0x00, 0x00, 0x00, //
                // target guid 0x2A2B, FULL uint64 (not packed)
                0x2B, 0x2A, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
                // new_damage = 120
                0x78, 0x00, 0x00, 0x00, //
                // powerType = POWER_MANA (0)
                0x00, 0x00, 0x00, 0x00, //
                // gainMultiplier = 1.0f
                0x00, 0x00, 0x80, 0x3F,
            ],
        );
        assert_eq!(SMSG_SPELLLOGEXECUTE, 0x024C, "Opcodes.h:626");
    }

    /// A totem summon plus a created item, in one packet: two effect blocks with payload shapes
    /// that share nothing.
    ///
    /// `SPELL_EFFECT_SUMMON` (28) logs a **packed** guid — the one effect in classic that does —
    /// while `SPELL_EFFECT_CREATE_ITEM` (24) logs a bare `uint32` entry with no guid at all.
    /// Both still carry the `uint32` target count their block header requires.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonTotem` (:4559),
    /// `Spell::EffectCreateItem` (:2039).
    #[test]
    fn summon_logs_a_packed_guid_and_create_item_logs_a_bare_entry() {
        // Arrange
        let summoned = [SpellLogTarget::PackedGuid(0x0000_0000_0000_2A2B)];
        let created = [SpellLogTarget::Entry(5175)];
        let effects = [
            SpellLogEffect {
                effect: 28, // SPELL_EFFECT_SUMMON
                targets: &summoned,
            },
            SpellLogEffect {
                effect: 24, // SPELL_EFFECT_CREATE_ITEM
                targets: &created,
            },
        ];

        // Act
        let (_, body) = spell_log_execute(0x0000_0000_0001_0203, 8075, &effects)
            .expect("two logged effects make a body");

        // Assert
        assert_eq!(
            body,
            vec![
                // caster packed guid 0x0001_0203
                0x07, 0x03, 0x02, 0x01, //
                // spell id 8075 = 0x1F8B
                0x8B, 0x1F, 0x00, 0x00, //
                // effect block count = 2
                0x02, 0x00, 0x00, 0x00, //
                // block 1: effect 28, one target
                0x1C, 0x00, 0x00, 0x00, //
                0x01, 0x00, 0x00, 0x00, //
                // the totem's PACKED guid 0x2A2B: mask 0b0000_0011, then 2B 2A
                0x03, 0x2B, 0x2A, //
                // block 2: effect 24, one target
                0x18, 0x00, 0x00, 0x00, //
                0x01, 0x00, 0x00, 0x00, //
                // item entry 5175 = 0x1437, no guid
                0x37, 0x14, 0x00, 0x00,
            ],
        );
    }

    /// An area taunt shape: one `SPELL_EFFECT_ATTACK_ME` (114) block whose header counts THREE
    /// targets, each a raw `uint64`. Upstream's `SetCurrentEffect` folds repeat `AddLog` calls
    /// for the same effect into one block and back-patches this counter in `FinalizePrevious`.
    ///
    /// This is the case the typed crate cannot express: its `SpellLog` writer hard-codes the
    /// per-effect count to `AMOUNT_OF_LOGS_VALUE = 1`.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp [`SpellLog::SetCurrentEffect`] (:350-366),
    /// classic/src/game/Spells/SpellEffects.cpp `Spell::EffectTaunt` (:3439).
    #[test]
    fn one_effect_with_three_targets_is_one_block_with_a_target_count_of_three() {
        // Arrange
        let targets = [
            SpellLogTarget::Guid(0x0000_0000_0000_00A1),
            SpellLogTarget::Guid(0x0000_0000_0000_00A2),
            SpellLogTarget::Guid(0x0000_0000_0000_00A3),
        ];
        let effects = [SpellLogEffect {
            effect: 114, // SPELL_EFFECT_ATTACK_ME
            targets: &targets,
        }];

        // Act
        let (_, body) = spell_log_execute(0x0000_0000_0000_0004, 1161, &effects)
            .expect("one logged effect makes a body");

        // Assert
        assert_eq!(
            body,
            vec![
                // caster packed guid 0x04: mask 0b0000_0001, then 04
                0x01, 0x04, //
                // spell id 1161 = 0x0489
                0x89, 0x04, 0x00, 0x00, //
                // effect block count = 1 — ONE block, not one per target
                0x01, 0x00, 0x00, 0x00, //
                // effect id 114 = 0x72
                0x72, 0x00, 0x00, 0x00, //
                // target count = 3
                0x03, 0x00, 0x00, 0x00, //
                0xA1, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
                0xA2, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
                0xA3, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ],
        );
    }

    /// The remaining scalar payload shapes, each after its block header: interrupt-cast's
    /// `guid + uint32 spellId`, durability damage's `guid + int32 item + int32 points` (with
    /// upstream's literal `-1` for the whole-inventory arm), and extra attacks' `guid + int32`.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectInterruptCast` (:3614),
    /// `Spell::EffectDurabilityDamage` (:5220), `Spell::EffectAddExtraAttacks` (:4881).
    #[test]
    fn scalar_payloads_follow_their_guid_in_upstream_argument_order() {
        // Arrange
        let interrupt = [SpellLogTarget::InterruptCast {
            target: 0x0000_0000_0000_00A1,
            interrupted_spell: 133,
        }];
        let durability = [SpellLogTarget::DurabilityDamage {
            target: 0x0000_0000_0000_00A1,
            item: -1,
            points: 20,
        }];
        let extra = [SpellLogTarget::ExtraAttacks {
            target: 0x0000_0000_0000_00A1,
            count: 1,
        }];
        let effects = [
            SpellLogEffect {
                effect: 68, // SPELL_EFFECT_INTERRUPT_CAST
                targets: &interrupt,
            },
            SpellLogEffect {
                effect: 111, // SPELL_EFFECT_DURABILITY_DAMAGE
                targets: &durability,
            },
            SpellLogEffect {
                effect: 19, // SPELL_EFFECT_ADD_EXTRA_ATTACKS
                targets: &extra,
            },
        ];

        // Act
        let (_, body) = spell_log_execute(0x0000_0000_0000_0004, 2139, &effects)
            .expect("three logged effects make a body");

        // Assert
        assert_eq!(
            body,
            vec![
                0x01, 0x04, // caster packed guid 0x04
                0x5B, 0x08, 0x00, 0x00, // spell id 2139 = 0x085B
                0x03, 0x00, 0x00, 0x00, // effect block count = 3
                // block 1: effect 68, one target, guid + interrupted spell 133 = 0x85
                0x44, 0x00, 0x00, 0x00, //
                0x01, 0x00, 0x00, 0x00, //
                0xA1, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
                0x85, 0x00, 0x00, 0x00, //
                // block 2: effect 111 = 0x6F, one target, guid + item -1 + 20 points
                0x6F, 0x00, 0x00, 0x00, //
                0x01, 0x00, 0x00, 0x00, //
                0xA1, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
                0xFF, 0xFF, 0xFF, 0xFF, //
                0x14, 0x00, 0x00, 0x00, //
                // block 3: effect 19 = 0x13, one target, guid + 1 extra attack
                0x13, 0x00, 0x00, 0x00, //
                0x01, 0x00, 0x00, 0x00, //
                0xA1, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, //
                0x01, 0x00, 0x00, 0x00,
            ],
        );
    }

    /// A cast that logged nothing sends nothing — `SendToSet` bails on a zero effect counter
    /// rather than writing a header-only packet.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp [`SpellLog::SendToSet`] (:370-371).
    #[test]
    fn a_cast_that_logged_nothing_produces_no_body() {
        // Arrange + Act
        let nothing = spell_log_execute(0x0000_0000_0001_0203, 5138, &[]);

        // Assert
        assert!(nothing.is_none(), "no block, no packet");
    }
}
