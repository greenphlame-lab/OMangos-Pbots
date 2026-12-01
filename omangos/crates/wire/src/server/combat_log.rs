//! Combat-log lines: the heal and energize entries, and the five refusal/outcome notices that
//! ride the same log.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_ENCHANTMENTLOG` `0x1D7` | `u64` owner + `u64` caster + `u32` item + `u32` enchant + `u8` affiliation |
//! | `SMSG_PARTYKILLLOG` `0x1F5` | `u64` killer + `u64` victim |
//! | `SMSG_PROCRESIST` `0x260` | `u64` caster + `u64` target + `u32` spell + `u8` log format |
//! | `SMSG_SPELLORDAMAGE_IMMUNE` `0x263` | `u64` caster + `u64` target + `u32` spell + `u8` log format |
//! | `SMSG_FEIGN_DEATH_RESISTED` `0x2B4` | empty |
//! | `SMSG_SPELLLOGMISS` `0x24B` | `u32` spell + `u64` caster + `u8` + `u32` count + rows |
//! | `SMSG_PERIODICAURALOG` `0x24E` | packed target + packed caster + `u32` spell + `u32` 1 + `u32` aura + a per-aura tail |
//! | `SMSG_SPELLNONMELEEDAMAGELOG` `0x250` | packed target + packed attacker + eight fields + a debug byte |
//! | `SMSG_LOG_XPGAIN` `0x1D0` | `u64` victim + `u32` total + `u8` kind (+ `u32` + `f32` on a kill) |
//!
//! ## `SMSG_SPELLLOGMISS` is a counted run whose count the reference hard-codes to one
//!
//! `data << uint32(1); // target count` — `Unit::SendSpellMiss` logs exactly one miss per call, so
//! the count and the run are always length one there. The field is a `u32` run header all the
//! same, and this port batches several avoiders into one packet, so the builder takes a slice and
//! writes the real length.
//!
//! ## `SMSG_PERIODICAURALOG`'s tail depends on the AURA TYPE, and the damage arm writes `u32`
//!
//! Five shapes behind one `switch (mod->m_auraname)`: damage writes four words (the school as a
//! `uint32`), heal writes one, energize writes two, mana-leech writes two plus a `float`, and an
//! unrecognised aura logs an error and sends NOTHING. `wow_world_messages` writes the damage arm's
//! school as a single BYTE, three short, which mis-parses absorb and resist on every damage tick —
//! the reason that arm was hand-rolled in this port before the rest followed.
//!
//! ## `SMSG_SPELLNONMELEEDAMAGELOG`'s hit info is an open bitfield
//!
//! `data << uint32(log->HitInfo)` carries `SPELL_HIT_TYPE_*` bits, and the reference reads them
//! back to decide whether a debug block follows. The typed model types that field as a closed
//! `HitInfo` enum — the same shape as the melee log's accumulator, which cannot express a
//! combination.
//!
//! The trailing byte is that debug switch: `uint8(0)` unless one of the three `_DEBUG` bits is set,
//! which this port never sets. The block behind the `1` has no builder rather than an untested one.
//! | `SMSG_SPELLINSTAKILLLOG` `0x32F` | `u64` victim + `u32` spell |
//! | `SMSG_SPELLHEALLOG` `0x150` | packed victim + packed caster + `u32` spell + `u32` amount + `u8` crit |
//! | `SMSG_SPELLENERGIZELOG` `0x151` | packed victim + packed caster + `u32` spell + `u32` power + `u32` amount |
//!
//! ## Packed here, full there — inside one module
//!
//! The heal and energize pair write `GetPackGUID()`; every other line in this module writes
//! `GetObjectGuid()`, eight bytes each. They are sent from neighbouring methods of the same class
//! and none of the reserve sizes distinguishes them (`8+8+4+1` reserves the *full* width even
//! where the packet is packed). The width comes from the `<<` and nowhere else, which is why each
//! builder below carries its own line reference.
//!
//! Both are sent from adjacent methods and open identically — victim guid, caster guid, spell id —
//! and then diverge. The heal log ends with a ONE-BYTE crit flag; the energize log ends with two
//! words, and the power type comes BEFORE the amount. Transposing the energize pair would log the
//! right number against the wrong pool, or a mana gain of `POWER_ENERGY`.
//!
//! ## The power type is a plain `uint32`
//!
//! `data << uint32(powertype)`, written straight through from the value handed to
//! `EnergizeBySpell`, with no validation at the write. `Powers` also has a member outside the
//! `0..=4` run this port used to map — `POWER_HEALTH = 0xFFFFFFFE` — so a closed five-value enum
//! here silently relabels anything it does not recognize as `POWER_MANA`.
//!
//! upstream: classic/src/game/Entities/Unit.cpp `Unit::SendHealSpellLog` (:6936-6944) and
//! `Unit::SendEnergizeSpellLog` (:6947-6956); `Powers` is
//! classic/src/game/Globals/SharedDefines.h:149-157.

use crate::opcodes::{
    SMSG_ENCHANTMENTLOG, SMSG_FEIGN_DEATH_RESISTED, SMSG_LOG_XPGAIN, SMSG_PARTYKILLLOG,
    SMSG_PERIODICAURALOG, SMSG_PROCRESIST, SMSG_SPELLENERGIZELOG, SMSG_SPELLHEALLOG,
    SMSG_SPELLINSTAKILLLOG, SMSG_SPELLLOGMISS, SMSG_SPELLNONMELEEDAMAGELOG,
    SMSG_SPELLORDAMAGE_IMMUNE, ServerOpcode,
};
use crate::write_packed_guid;

/// Two full guids, a spell, and the log-format byte — the body `SMSG_PROCRESIST` and
/// `SMSG_SPELLORDAMAGE_IMMUNE` share exactly.
///
/// The trailing byte is `uint8(0)` at both sites, commented "log format: 0-default, 1-debug"; the
/// reference never writes anything else, so it is not a parameter.
fn two_guids_a_spell_and_the_log_format(caster: u64, target: u64, spell: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(8 + 8 + 4 + 1);
    body.extend_from_slice(&caster.to_le_bytes());
    body.extend_from_slice(&target.to_le_bytes());
    body.extend_from_slice(&spell.to_le_bytes());
    body.push(0);
    body
}

/// `SMSG_PROCRESIST` — a triggered spell was resisted outright.
///
/// Broadcast from the CASTER's set (`SendMessageToSet` on `this`), unlike its byte-identical
/// neighbour [`spell_or_damage_immune`], which broadcasts from the target's.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendSpellDamageResist` (:5968-5975) —
/// `data << GetObjectGuid(); data << target->GetObjectGuid(); data << uint32(spellId);
/// data << uint8(0);`
#[must_use]
pub fn spell_damage_resist(caster: u64, target: u64, spell: u32) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_PROCRESIST,
        two_guids_a_spell_and_the_log_format(caster, target, spell),
    )
}

/// `SMSG_SPELLORDAMAGE_IMMUNE` — the target was immune to the spell or its damage school.
///
/// Byte-identical to [`spell_damage_resist`] and sent from the method immediately below it, but
/// broadcast from the TARGET's set (`target->SendMessageToSet`), not the caster's. That
/// distinction is the caller's; only the body is here.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendSpellOrDamageImmune` (:5978-5985).
#[must_use]
pub fn spell_or_damage_immune(caster: u64, target: u64, spell: u32) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_SPELLORDAMAGE_IMMUNE,
        two_guids_a_spell_and_the_log_format(caster, target, spell),
    )
}

/// `SMSG_PARTYKILLLOG` — the killing blow, for the group's `PARTY_KILL` event.
///
/// Killer first, then victim; both FULL guids. Nothing else rides along.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::DealDamage` (:1070-1072) —
/// `WorldPacket data(SMSG_PARTYKILLLOG, (8 + 8)); data << responsiblePlayer->GetObjectGuid();
/// data << victim->GetObjectGuid();`
#[must_use]
pub fn party_kill_log(killer: u64, victim: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&killer.to_le_bytes());
    body.extend_from_slice(&victim.to_le_bytes());
    (SMSG_PARTYKILLLOG, body)
}

/// `SMSG_SPELLINSTAKILLLOG` — an instakill effect, logged BEFORE the damage lands.
///
/// Note the order: the VICTIM comes first and the caster is not in the body at all — it is implied
/// by the broadcast set (`m_caster->SendMessageToSet`).
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectInstaKill` (:215-218) —
/// `WorldPacket data(SMSG_SPELLINSTAKILLLOG, (8 + 4)); data << unitTarget->GetObjectGuid();
/// data << uint32(m_spellInfo->Id);`
#[must_use]
pub fn spell_instakill_log(victim: u64, spell: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&victim.to_le_bytes());
    body.extend_from_slice(&spell.to_le_bytes());
    (SMSG_SPELLINSTAKILLLOG, body)
}

/// `SMSG_SPELLLOGMISS` — who avoided a cast, and how.
///
/// `misses` is `(target guid, SpellMissInfo)`. The reference's own sender writes a hard-coded
/// count of `1` because it logs one target per call; the field is a real `u32` run header, so this
/// builder writes the slice's length and this port batches.
///
/// The `u8` between the caster and the count is the reference's *"can be 0 or 1"* — always `0`.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendSpellMiss` (:5956-5964).
#[must_use]
pub fn spell_log_miss(spell: u32, caster: u64, misses: &[(u64, u8)]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + 8 + 1 + 4 + misses.len() * 9);
    body.extend_from_slice(&spell.to_le_bytes());
    body.extend_from_slice(&caster.to_le_bytes());
    body.push(0); // "can be 0 or 1"
    body.extend_from_slice(&u32::try_from(misses.len()).unwrap_or(0).to_le_bytes());
    for &(target, miss_info) in misses {
        body.extend_from_slice(&target.to_le_bytes());
        body.push(miss_info);
    }
    (SMSG_SPELLLOGMISS, body)
}

/// `SMSG_SPELLNONMELEEDAMAGELOG` — the combat-log line for spell damage.
///
/// Both guids are PACKED. `damage` is the amount the victim actually took, AFTER resist and
/// absorb; those two are reported separately so the client can show the breakdown. `hit_info` is
/// an open `SPELL_HIT_TYPE_*` bitfield, not a closed enum.
///
/// The trailing `uint8(0)` is the debug-block switch; see the module doc.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendSpellNonMeleeDamageLog` (:5848-5863).
#[must_use]
#[expect(clippy::too_many_arguments)] // one parameter per wire field, in wire order
pub fn spell_non_melee_damage_log(
    target: u64,
    attacker: u64,
    spell: u32,
    damage: u32,
    school: u8,
    absorbed: u32,
    resisted: i32,
    periodic: bool,
    blocked: u32,
    hit_info: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(40);
    write_packed_guid(target, &mut body);
    write_packed_guid(attacker, &mut body);
    body.extend_from_slice(&spell.to_le_bytes());
    body.extend_from_slice(&damage.to_le_bytes());
    body.push(school);
    body.extend_from_slice(&absorbed.to_le_bytes());
    body.extend_from_slice(&resisted.to_le_bytes());
    body.push(u8::from(periodic));
    body.push(0); // `log->unused`
    body.extend_from_slice(&blocked.to_le_bytes());
    body.extend_from_slice(&hit_info.to_le_bytes());
    body.push(0); // the debug-block switch, never set by this port
    (SMSG_SPELLNONMELEEDAMAGELOG, body)
}

/// One periodic tick's payload — the arm of `SendPeriodicAuraLog`'s `switch` that matches the
/// aura type.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendPeriodicAuraLog` (:5923-5945).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PeriodicAuraTail {
    /// `SPELL_AURA_PERIODIC_DAMAGE` / `_DAMAGE_PERCENT`: damage, school, absorb, resist — four
    /// WORDS. The school is a `uint32` here, which is where the typed model writes a byte.
    Damage {
        /// The tick's damage.
        damage: u32,
        /// `GetSpellProto()->School`, as a full word.
        school: u32,
        /// Absorbed amount.
        absorb: u32,
        /// Resisted amount — signed.
        resist: i32,
    },
    /// `SPELL_AURA_PERIODIC_HEAL` / `_OBS_MOD_HEALTH`: the amount alone.
    Heal {
        /// The tick's healing.
        amount: u32,
    },
    /// `SPELL_AURA_OBS_MOD_MANA` / `_PERIODIC_ENERGIZE`: power type, then amount.
    Energize {
        /// `mod->m_miscvalue` — the `Powers` id.
        power_type: u32,
        /// The tick's amount.
        amount: u32,
    },
    /// `SPELL_AURA_PERIODIC_MANA_LEECH`: power type, amount, then the gain multiplier.
    ManaLeech {
        /// `mod->m_miscvalue`.
        power_type: u32,
        /// The tick's amount.
        amount: u32,
        /// `pInfo->multiplier`.
        multiplier: f32,
    },
}

/// `SMSG_PERIODICAURALOG` — one DoT/HoT/energize tick's combat-log line.
///
/// Both guids are PACKED. The count word is a hard-coded `uint32(1)`: the reference logs exactly
/// one aura per call. `aura_type` is `mod->m_auraname` and MUST agree with `tail`'s variant — the
/// client parses the tail by that word.
///
/// An aura type the reference's `switch` does not name logs an error and sends nothing at all,
/// which is a caller decision: there is no "unknown" tail to build.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendPeriodicAuraLog` (:5917-5951).
#[must_use]
pub fn periodic_aura_log(
    target: u64,
    caster: u64,
    spell: u32,
    aura_type: u32,
    tail: PeriodicAuraTail,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(40);
    write_packed_guid(target, &mut body);
    write_packed_guid(caster, &mut body);
    body.extend_from_slice(&spell.to_le_bytes());
    body.extend_from_slice(&1_u32.to_le_bytes()); // count — the reference hard-codes it
    body.extend_from_slice(&aura_type.to_le_bytes());
    match tail {
        PeriodicAuraTail::Damage {
            damage,
            school,
            absorb,
            resist,
        } => {
            body.extend_from_slice(&damage.to_le_bytes());
            body.extend_from_slice(&school.to_le_bytes());
            body.extend_from_slice(&absorb.to_le_bytes());
            body.extend_from_slice(&resist.to_le_bytes());
        }
        PeriodicAuraTail::Heal { amount } => body.extend_from_slice(&amount.to_le_bytes()),
        PeriodicAuraTail::Energize { power_type, amount } => {
            body.extend_from_slice(&power_type.to_le_bytes());
            body.extend_from_slice(&amount.to_le_bytes());
        }
        PeriodicAuraTail::ManaLeech {
            power_type,
            amount,
            multiplier,
        } => {
            body.extend_from_slice(&power_type.to_le_bytes());
            body.extend_from_slice(&amount.to_le_bytes());
            body.extend_from_slice(&multiplier.to_le_bytes());
        }
    }
    (SMSG_PERIODICAURALOG, body)
}

/// `SMSG_LOG_XPGAIN` — the experience toast.
///
/// **The tail is on the KILL, not the quest.** `Player::SendLogXPGain` writes the guid, the total
/// (given + rested), and `uint8(victim ? 0 : 1)`; only when there IS a victim does it append the
/// un-rested amount and the group rate. The `wow_world_messages` vanilla model attaches those two
/// fields to the NON-kill variant instead — inverted against the 1.12.1 client — which is why this
/// packet was hand-rolled before the move.
///
/// The kind byte is inverted too: `0` means a kill, `1` means a quest or other non-kill award.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendLogXPGain` (:2654-2666).
#[must_use]
pub fn log_xp_gain(
    victim: u64,
    total: u32,
    without_rested: u32,
    kill: bool,
    group_rate: f32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(21);
    body.extend_from_slice(&victim.to_le_bytes());
    body.extend_from_slice(&total.to_le_bytes());
    body.push(u8::from(!kill)); // 0 = kill, 1 = non-kill
    if kill {
        body.extend_from_slice(&without_rested.to_le_bytes());
        body.extend_from_slice(&group_rate.to_le_bytes());
    }
    (SMSG_LOG_XPGAIN, body)
}

/// `SMSG_FEIGN_DEATH_RESISTED` — the feign failed. The opcode is the whole message.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendFeignDeathResisted` (:16447-16451)
/// — `WorldPacket data(SMSG_FEIGN_DEATH_RESISTED, 0);`
#[must_use]
pub fn feign_death_resisted() -> (ServerOpcode, Vec<u8>) {
    (SMSG_FEIGN_DEATH_RESISTED, Vec::new())
}

/// The `SMSG_ENCHANTMENTLOG` body without its trailing `showAffiliation` byte.
fn enchantment_log_prefix(owner: u64, caster: u64, item_entry: u32, enchant_id: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(25);
    body.extend_from_slice(&owner.to_le_bytes());
    body.extend_from_slice(&caster.to_le_bytes());
    body.extend_from_slice(&item_entry.to_le_bytes());
    body.extend_from_slice(&enchant_id.to_le_bytes());
    body
}

/// `SMSG_ENCHANTMENTLOG` addressed to the item's owner: `showAffiliation = false`.
///
/// **One buffer, two sends, one mutated byte.** Upstream builds the packet, sends it to the owning
/// player with the trailing byte `false`, then patches that same byte to `true` in place and
/// re-broadcasts. Two named builders rather than one `bool` parameter, because a caller that got
/// the flag backwards would produce a packet that is valid, plausible, and wrong.
///
/// `caster` is an EMPTY guid (`0`) on the clear-the-old-enchant call — upstream passes
/// `ObjectGuid()` — so this takes a raw `u64` and asserts nothing about it.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendEnchantmentLog` (:5988-6004).
#[must_use]
pub fn enchantment_log_for_owner(
    owner: u64,
    caster: u64,
    item_entry: u32,
    enchant_id: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = enchantment_log_prefix(owner, caster, item_entry, enchant_id);
    body.push(0);
    (SMSG_ENCHANTMENTLOG, body)
}

/// `SMSG_ENCHANTMENTLOG` broadcast to everyone else: `showAffiliation = true`. The owner is not
/// served twice — the broadcast is `SendMessageToSet(data, false)`.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendEnchantmentLog` (:6001-6003).
#[must_use]
pub fn enchantment_log_for_onlookers(
    owner: u64,
    caster: u64,
    item_entry: u32,
    enchant_id: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = enchantment_log_prefix(owner, caster, item_entry, enchant_id);
    body.push(1);
    (SMSG_ENCHANTMENTLOG, body)
}

/// Builds `SMSG_SPELLHEALLOG` — packed victim, packed caster, spell, amount, crit flag.
///
/// The crit flag is ONE byte (`uint8(critical ? 1 : 0)`), not a word.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendHealSpellLog` (:6939-6943).
#[must_use]
pub fn spell_heal_log(
    victim: u64,
    caster: u64,
    spell: u32,
    amount: u32,
    critical: bool,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + 4 + 4 + 4 + 1);
    write_packed_guid(victim, &mut body);
    write_packed_guid(caster, &mut body);
    body.extend_from_slice(&spell.to_le_bytes());
    body.extend_from_slice(&amount.to_le_bytes());
    body.push(u8::from(critical));
    (SMSG_SPELLHEALLOG, body)
}

/// Builds `SMSG_SPELLENERGIZELOG` — packed victim, packed caster, spell, POWER, then amount.
///
/// `power` is a plain `u32`: the reference writes `uint32(powertype)` unvalidated, and `Powers`
/// carries `POWER_HEALTH = 0xFFFFFFFE` outside the ordinary `0..=4` run.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendEnergizeSpellLog` (:6950-6954).
#[must_use]
pub fn spell_energize_log(
    victim: u64,
    caster: u64,
    spell: u32,
    power: u32,
    amount: u32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + 4 + 4 + 4 + 4);
    write_packed_guid(victim, &mut body);
    write_packed_guid(caster, &mut body);
    body.extend_from_slice(&spell.to_le_bytes());
    body.extend_from_slice(&power.to_le_bytes());
    body.extend_from_slice(&amount.to_le_bytes());
    (SMSG_SPELLENERGIZELOG, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A guid whose high octets are set, so a packed write would visibly shorten it. The heal
    /// and energize logs pack; every other line in this module does not.
    const FULL_GUID_A: u64 = 0xF130_0004_5C00_1A2B;
    const FULL_GUID_B: u64 = 0x0000_0000_0032_5F71;

    /// `SMSG_PROCRESIST` and `SMSG_SPELLORDAMAGE_IMMUNE` are byte-identical and sit five opcodes
    /// apart, built by adjacent methods. Only the opcode separates them, so both are checked
    /// against the same expected body — a copy-paste between them would otherwise be invisible.
    ///
    /// Full guids, not packed: `data << GetObjectGuid()`.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendSpellDamageResist` (:5968-5975),
    /// `Unit::SendSpellOrDamageImmune` (:5978-5985).
    #[test]
    fn the_resist_and_immune_lines_share_a_body_and_differ_only_in_opcode() {
        // Arrange: the bytes the reference writes.
        let mut want = Vec::new();
        want.extend_from_slice(&FULL_GUID_A.to_le_bytes());
        want.extend_from_slice(&FULL_GUID_B.to_le_bytes());
        want.extend_from_slice(&11_366_u32.to_le_bytes()); // Pyroblast
        want.push(0); // log format
        assert_eq!(want.len(), 8 + 8 + 4 + 1, "the reference's own reserve");

        // Act
        let (resist_opcode, resist) = spell_damage_resist(FULL_GUID_A, FULL_GUID_B, 11_366);
        let (immune_opcode, immune) = spell_or_damage_immune(FULL_GUID_A, FULL_GUID_B, 11_366);

        // Assert
        assert_eq!(resist, want, "resist body");
        assert_eq!(immune, want, "immune body");
        assert_eq!(
            u16::from(resist_opcode),
            0x0260,
            "Opcodes.h SMSG_PROCRESIST"
        );
        assert_eq!(
            u16::from(immune_opcode),
            0x0263,
            "Opcodes.h SMSG_SPELLORDAMAGE_IMMUNE"
        );
    }

    /// The miss log's count is a real run header, and this port batches where the reference does
    /// not.
    ///
    /// `Unit::SendSpellMiss` writes `uint32(1)` because it logs one target per call. A builder
    /// that hard-coded that would silently truncate a batched packet's run to its first row while
    /// still writing every row.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp (:5956-5964).
    #[test]
    fn the_miss_log_counts_the_rows_it_actually_writes() {
        let (opcode, body) = spell_log_miss(
            133,
            FULL_GUID_A,
            &[(FULL_GUID_B, 1), (0x0000_0000_0032_5F72, 2)],
        );

        assert_eq!(u16::from(opcode), 0x024B);
        let mut want = 133_u32.to_le_bytes().to_vec();
        want.extend_from_slice(&FULL_GUID_A.to_le_bytes());
        want.push(0); // "can be 0 or 1"
        want.extend_from_slice(&2_u32.to_le_bytes()); // the REAL count, not the reference's 1
        want.extend_from_slice(&FULL_GUID_B.to_le_bytes());
        want.push(1);
        want.extend_from_slice(&0x0000_0000_0032_5F72_u64.to_le_bytes());
        want.push(2);
        assert_eq!(body, want);
    }

    /// The spell-damage log packs both guids and writes the school as ONE byte.
    ///
    /// The school's width is the opposite of `SMSG_PERIODICAURALOG`'s, which writes it as a word —
    /// two logs in the same file, four lines apart, disagreeing.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp (:5849-5860).
    #[test]
    fn the_spell_damage_log_packs_its_guids_and_writes_a_one_byte_school() {
        let (opcode, body) =
            spell_non_melee_damage_log(FULL_GUID_A, FULL_GUID_B, 133, 250, 4, 30, -5, false, 0, 0);

        assert_eq!(u16::from(opcode), 0x0250);
        let mut want = Vec::new();
        write_packed_guid(FULL_GUID_A, &mut want);
        write_packed_guid(FULL_GUID_B, &mut want);
        want.extend_from_slice(&133_u32.to_le_bytes());
        want.extend_from_slice(&250_u32.to_le_bytes());
        want.push(4); // SPELL_SCHOOL_FROST, one byte
        want.extend_from_slice(&30_u32.to_le_bytes());
        want.extend_from_slice(&(-5_i32).to_le_bytes()); // resist is SIGNED
        want.push(0); // not periodic
        want.push(0); // unused
        want.extend_from_slice(&0_u32.to_le_bytes()); // blocked
        want.extend_from_slice(&0_u32.to_le_bytes()); // hit info — an open bitfield
        want.push(0); // the debug switch
        assert_eq!(body, want);
    }

    /// Each periodic arm writes its own tail, and the damage arm's school is a WORD.
    ///
    /// `wow_world_messages` writes that school as a single byte, leaving the body three short and
    /// mis-parsing absorb and resist on every damage tick. The four arms have four different
    /// lengths, so the tail length is asserted for each.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp (:5923-5945).
    #[test]
    fn each_periodic_arm_writes_its_own_tail() {
        let head = {
            let mut head = Vec::new();
            write_packed_guid(FULL_GUID_A, &mut head);
            write_packed_guid(FULL_GUID_B, &mut head);
            head.extend_from_slice(&172_u32.to_le_bytes()); // Corruption
            head.extend_from_slice(&1_u32.to_le_bytes()); // the hard-coded count
            head.extend_from_slice(&3_u32.to_le_bytes()); // SPELL_AURA_PERIODIC_DAMAGE
            head
        };
        let (opcode, damage) = periodic_aura_log(
            FULL_GUID_A,
            FULL_GUID_B,
            172,
            3,
            PeriodicAuraTail::Damage {
                damage: 30,
                school: 5,
                absorb: 2,
                resist: -1,
            },
        );
        assert_eq!(u16::from(opcode), 0x024E);
        let mut want = head.clone();
        want.extend_from_slice(&30_u32.to_le_bytes());
        want.extend_from_slice(&5_u32.to_le_bytes()); // school as a WORD, not a byte
        want.extend_from_slice(&2_u32.to_le_bytes());
        want.extend_from_slice(&(-1_i32).to_le_bytes());
        assert_eq!(damage, want);

        // The other three arms, by tail length.
        let tail_len = |tail| {
            periodic_aura_log(FULL_GUID_A, FULL_GUID_B, 172, 3, tail)
                .1
                .len()
                - head.len()
        };
        assert_eq!(tail_len(PeriodicAuraTail::Heal { amount: 40 }), 4);
        assert_eq!(
            tail_len(PeriodicAuraTail::Energize {
                power_type: 0,
                amount: 40
            }),
            8
        );
        assert_eq!(
            tail_len(PeriodicAuraTail::ManaLeech {
                power_type: 0,
                amount: 40,
                multiplier: 1.0
            }),
            12
        );
    }

    /// The XP toast's two trailing fields ride the KILL, and the kind byte is inverted.
    ///
    /// A quest award is thirteen bytes and a kill is twenty-one. The typed model put the tail on
    /// the wrong branch, so both lengths are asserted — the field values alone would not catch it.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SendLogXPGain` (:2656-2664).
    #[test]
    fn the_xp_tail_rides_the_kill_and_the_kind_byte_is_inverted() {
        // A kill: guid, total, 0, un-rested, group rate.
        let (opcode, kill) = log_xp_gain(FULL_GUID_A, 150, 100, true, 1.0);
        assert_eq!(u16::from(opcode), 0x01D0);
        let mut want = FULL_GUID_A.to_le_bytes().to_vec();
        want.extend_from_slice(&150_u32.to_le_bytes());
        want.push(0); // 0 == kill
        want.extend_from_slice(&100_u32.to_le_bytes());
        want.extend_from_slice(&1.0_f32.to_le_bytes());
        assert_eq!(kill, want);
        assert_eq!(kill.len(), 21, "the reference's own reserve");

        // A quest: the same head, kind 1, and it stops.
        let (_, quest) = log_xp_gain(0, 200, 200, false, 1.0);
        assert_eq!(quest.len(), 8 + 4 + 1, "no tail on a non-kill");
        assert_eq!(quest.last(), Some(&1), "1 == non-kill");
    }

    /// The killing blow: killer, then victim, both full, nothing after.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::DealDamage` (:1070-1072).
    #[test]
    fn the_party_kill_log_is_killer_then_victim() {
        let (opcode, body) = party_kill_log(FULL_GUID_A, FULL_GUID_B);

        assert_eq!(u16::from(opcode), 0x01F5);
        let mut want = FULL_GUID_A.to_le_bytes().to_vec();
        want.extend_from_slice(&FULL_GUID_B.to_le_bytes());
        assert_eq!(body, want);
        assert_eq!(body.len(), 16, "no trailing field");
    }

    /// The instakill log names the VICTIM only. The caster is nowhere in the body — it is implied
    /// by the broadcast set — so a reader that expected caster-then-victim would take the victim
    /// for the caster and then run off the end.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectInstaKill` (:215-218).
    #[test]
    fn the_instakill_log_names_the_victim_and_no_caster() {
        let (opcode, body) = spell_instakill_log(FULL_GUID_A, 20_479);

        assert_eq!(u16::from(opcode), 0x032F);
        let mut want = FULL_GUID_A.to_le_bytes().to_vec();
        want.extend_from_slice(&20_479_u32.to_le_bytes());
        assert_eq!(body, want);
        assert_eq!(body.len(), 12, "one guid and one spell, nothing else");
    }

    /// The feign refusal is the opcode alone.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SendFeignDeathResisted`
    /// (:16447-16451).
    #[test]
    fn the_feign_death_refusal_carries_no_body() {
        let (opcode, body) = feign_death_resisted();
        assert_eq!(u16::from(opcode), 0x02B4);
        assert!(body.is_empty());
    }

    /// The enchantment log's two sends differ in exactly one byte, the last one, and in nothing
    /// else. Upstream builds one buffer, sends it with `showAffiliation = false`, then patches
    /// that byte to `true` in place and re-broadcasts — so the two bodies MUST agree everywhere
    /// before it. Two named builders exist rather than one `bool` because a flipped flag produces
    /// a packet that is valid, plausible, and wrong.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendEnchantmentLog` (:5988-6004).
    #[test]
    fn the_enchantment_log_pair_differs_in_exactly_the_last_byte() {
        // Arrange: enchant 1226 (+46 Intellect) written onto item 12_640.
        let (owner_opcode, to_owner) =
            enchantment_log_for_owner(FULL_GUID_A, FULL_GUID_B, 12_640, 1226);
        let (onlooker_opcode, to_onlookers) =
            enchantment_log_for_onlookers(FULL_GUID_A, FULL_GUID_B, 12_640, 1226);

        // Assert: the shared prefix is the reference's four fields, full guids first.
        let mut want = FULL_GUID_A.to_le_bytes().to_vec();
        want.extend_from_slice(&FULL_GUID_B.to_le_bytes());
        want.extend_from_slice(&12_640_u32.to_le_bytes());
        want.extend_from_slice(&1226_u32.to_le_bytes());
        assert_eq!(to_owner.get(..want.len()), Some(&want[..]));
        assert_eq!(to_onlookers.get(..want.len()), Some(&want[..]));

        assert_eq!(owner_opcode, onlooker_opcode, "one opcode, two audiences");
        assert_eq!(u16::from(owner_opcode), 0x01D7);
        assert_eq!(to_owner.last(), Some(&0), "the owner sees no affiliation");
        assert_eq!(to_onlookers.last(), Some(&1), "onlookers do");
        assert_eq!(to_owner.len(), 8 + 8 + 4 + 4 + 1);
        assert_eq!(to_owner.len(), to_onlookers.len());
    }

    /// An empty caster guid is a real value here, not a bug: the clear-the-old-enchant call passes
    /// `ObjectGuid()`. Nothing may reject or substitute it.
    #[test]
    fn a_zero_caster_guid_rides_the_enchantment_log_unchanged() {
        let (_, body) = enchantment_log_for_owner(FULL_GUID_A, 0, 12_640, 0);
        assert_eq!(body.get(8..16), Some(&[0u8; 8][..]));
    }

    /// Victim first, then caster — the reference writes the TARGET's guid before the caster's,
    /// which is the reverse of the usual "who did it to whom" reading order.
    #[test]
    fn the_heal_log_writes_the_victim_before_the_caster() {
        // Arrange / Act
        let (opcode, body) = spell_heal_log(0x2A, 0x1B, 2050, 300, false);

        // Assert
        assert_eq!(opcode, SMSG_SPELLHEALLOG);
        let mut want = Vec::new();
        want.extend_from_slice(&[0x01, 0x2A]); // victim, packed
        want.extend_from_slice(&[0x01, 0x1B]); // caster, packed
        want.extend_from_slice(&2050_u32.to_le_bytes());
        want.extend_from_slice(&300_u32.to_le_bytes());
        want.push(0);
        assert_eq!(body, want);
    }

    /// The crit flag is a single byte. A `u32` would make the body three bytes longer and shift
    /// nothing else, so only the length catches it.
    #[test]
    fn the_heal_crit_flag_is_one_byte() {
        // Arrange / Act
        let (_, plain) = spell_heal_log(0x2A, 0x1B, 1, 1, false);
        let (_, crit) = spell_heal_log(0x2A, 0x1B, 1, 1, true);

        // Assert
        assert_eq!(plain.len(), 2 + 2 + 4 + 4 + 1);
        assert_eq!(plain.last(), Some(&0));
        assert_eq!(crit.last(), Some(&1));
        assert_eq!(crit.len(), plain.len(), "the flag never changes the length");
    }

    /// Power BEFORE amount. Both are `u32`, so a transposition is invisible to any length check —
    /// it just logs the right number against the wrong pool.
    #[test]
    fn the_energize_log_writes_the_power_before_the_amount() {
        // Arrange / Act: 3 is POWER_ENERGY, and 60 is the amount.
        let (opcode, body) = spell_energize_log(0x2A, 0x1B, 8_026, 3, 60);

        // Assert
        assert_eq!(opcode, SMSG_SPELLENERGIZELOG);
        assert_eq!(body.get(8..12), Some(&3_u32.to_le_bytes()[..]), "power");
        assert_eq!(body.get(12..16), Some(&60_u32.to_le_bytes()[..]), "amount");
        assert_eq!(body.len(), 2 + 2 + 4 + 4 + 4);
    }

    /// `POWER_HEALTH` is `0xFFFFFFFE` and rides out unchanged. A closed five-value enum over this
    /// field would have relabelled it `POWER_MANA`, logging a health gain as mana.
    #[test]
    fn power_health_is_not_folded_into_mana() {
        // Arrange / Act
        let (_, body) = spell_energize_log(0x2A, 0x1B, 1, 0xFFFF_FFFE, 5);

        // Assert
        assert_eq!(body.get(8..12), Some(&0xFFFF_FFFE_u32.to_le_bytes()[..]));
        assert_ne!(body.get(8..12), Some(&0_u32.to_le_bytes()[..]), "not mana");
    }

    /// Both logs pack their guids, so a high guid costs more bytes than a low one — the packing is
    /// real rather than a fixed-width write behind a helper name.
    #[test]
    fn a_high_guid_packs_wider_than_a_low_one() {
        // Arrange / Act
        let (_, low) = spell_heal_log(0x2A, 0x1B, 1, 1, false);
        let (_, high) = spell_heal_log(0xFFFF_FFFF_FFFF_FFFF, 0x1B, 1, 1, false);

        // Assert
        assert!(high.len() > low.len(), "packing widens with the guid");
        assert_eq!(
            high.len() - low.len(),
            7,
            "eight significant bytes, not one"
        );
    }
}
