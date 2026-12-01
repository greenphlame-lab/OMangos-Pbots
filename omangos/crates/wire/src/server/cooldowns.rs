//! The spellbook's cooldown and rank notices, plus the two observer-facing interrupt packets.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_SUPERCEDED_SPELL` `0x12C` | `u16` old rank + `u16` new rank |
//! | `SMSG_ITEM_COOLDOWN` `0x0B0` | `u64` item + `u32` spell |
//! | `SMSG_LEARNED_SPELL` `0x12B` | `u32` spell |
//! | `SMSG_COOLDOWN_EVENT` `0x135` | `u32` spell + `u64` caster |
//! | `SMSG_UPDATE_AURA_DURATION` `0x137` | `u8` aura slot + `u32` remaining ms |
//! | `MSG_CHANNEL_START` `0x139` | `u32` spell + `u32` duration ms |
//! | `MSG_CHANNEL_UPDATE` `0x13A` | `u32` remaining ms |
//! | `SMSG_SPELL_UPDATE_CHAIN_TARGETS` `0x330` | `u64` caster + `u32` spell + `u32` count + count × `u64` target |
//! | `SMSG_SPELL_FAILURE` `0x133` | PACKED caster + `u32` spell + `u8` result |
//! | `SMSG_SPELL_COOLDOWN` `0x134` | `u64` unit + n × (`u32` spell + `u32` ms) |
//! | `SMSG_CLEAR_COOLDOWN` `0x1DE` | `u32` spell + `u64` target |
//! | `SMSG_SPELL_DELAYED` `0x1E2` | `u64` caster + `u32` delay ms |
//! | `SMSG_SPELL_FAILED_OTHER` `0x2A6` | `u64` caster + `u32` spell |
//!
//! ## `SMSG_SPELL_COOLDOWN` carries NO count field
//!
//! `WorldPacket data(SMSG_SPELL_COOLDOWN, 8 + 1 + n * 8)` looks like it reserves room for a
//! leading count or flag byte, and `Player::AddGCD`'s copy even has a `//data << uint8(1);` line
//! sitting there commented out — but nothing writes it, on any of the reference's senders.
//! `Player::LockOutSpells` writes the guid and then `data.append(cdData)` directly. The client
//! derives the pair count from the remaining body length, so writing that byte would desync every
//! pair after it.
//!
//! ## The two interrupt packets disagree about the guid, three lines apart
//!
//! `Spell::SendInterrupted` builds one `WorldPacket`, sends it as `SMSG_SPELL_FAILURE` with
//! `GetPackGUID()`, then re-initialises the SAME variable as `SMSG_SPELL_FAILED_OTHER` and writes
//! `GetObjectGuid()` — the full eight bytes. Both reserve `8 + …`, so the reserve says nothing.
//! And the second has no result byte at all: it is guid + spell and stops.
//!
//! ## `SMSG_UPDATE_AURA_DURATION`'s slot is a BYTE and its duration a word
//!
//! `data << uint8(GetAuraSlot()); data << uint32(GetAuraDuration());` — five bytes, and the
//! reserve says so. The slot is a `u8` because `MAX_AURAS` is 48; widening it would push the
//! duration four bytes late.
//!
//! ## The two channel packets are asymmetric
//!
//! `MSG_CHANNEL_START` carries the spell AND the duration; `MSG_CHANNEL_UPDATE` carries the
//! remaining time ALONE — no spell id, because the client already knows which channel is running.
//! They are adjacent opcodes with different bodies, which is where a copy-paste hides.
//!
//! ## The superseded pair is OLD first, and the typed model had it backwards
//!
//! `data << uint16(oldSpell); data << uint16(newSpell);`. The `wow_world_messages` field names are
//! swapped relative to this order, so sending them by name made the client replace the *new* rank
//! with the *old* one — field-reported as "can't learn rank 2 of Frostbolt". Both fields are
//! `u16`, not `u32`, despite the packet reserving four bytes total for the pair.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::SendSupercededSpell` (:3027-3033),
//! `Player::SendClearCooldown` (:19871-19877), `Player::LockOutSpells` (:20397-20400);
//! classic/src/game/Spells/Spell.cpp `Spell::SendInterrupted` (:4130-4142), `Spell::Delayed`
//! (:6834-6840).

use crate::ServerOpcode;
use crate::opcodes::{
    MSG_CHANNEL_START, MSG_CHANNEL_UPDATE, SMSG_CLEAR_COOLDOWN, SMSG_COOLDOWN_EVENT,
    SMSG_ITEM_COOLDOWN, SMSG_LEARNED_SPELL, SMSG_SPELL_COOLDOWN, SMSG_SPELL_DELAYED,
    SMSG_SPELL_FAILED_OTHER, SMSG_SPELL_FAILURE, SMSG_SPELL_UPDATE_CHAIN_TARGETS,
    SMSG_SUPERCEDED_SPELL, SMSG_UPDATE_AURA_DURATION,
};
use crate::write_packed_guid;

/// `SPELL_FAILED_INTERRUPTED`. upstream: classic/src/game/Spells/SpellDefines.h:233.
pub const SPELL_FAILED_INTERRUPTED: u8 = 0x23;

/// `SMSG_LEARNED_SPELL` — a spell entered the book.
///
/// The id is a full `u32` here, unlike [`superceded_spell`]'s pair of `u16`s two opcodes away.
///
/// upstream: classic/src/game/Entities/Player.cpp (:3463-3465) —
/// `WorldPacket data(SMSG_LEARNED_SPELL, 4); data << uint32(spell_id);`
#[must_use]
pub fn learned_spell(spell: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_LEARNED_SPELL, spell.to_le_bytes().to_vec())
}

/// `SMSG_COOLDOWN_EVENT` — start the client-side cooldown sweep on one spell.
///
/// Spell first, then the caster's FULL guid — the reverse field order of
/// [`spell_cooldown`], and the same order as [`clear_cooldown`].
///
/// upstream: classic/src/game/Entities/Player.cpp (:20300-20302) —
/// `WorldPacket data(SMSG_COOLDOWN_EVENT, (4 + 8)); data << uint32(spellEntry.Id);
/// data << GetObjectGuid();`
#[must_use]
pub fn cooldown_event(spell: u32, caster: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&spell.to_le_bytes());
    body.extend_from_slice(&caster.to_le_bytes());
    (SMSG_COOLDOWN_EVENT, body)
}

/// `SMSG_ITEM_COOLDOWN` — the item's FULL guid, then the on-use spell. The client reads it as the
/// fixed 30 s equip cooldown on that item; nothing in the body carries the duration.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::ApplyEquipCooldown` (:18256-18259) —
/// `WorldPacket data(SMSG_ITEM_COOLDOWN, 12); data << ObjectGuid(pItem->GetObjectGuid());
/// data << uint32(spellData.SpellId);`
#[must_use]
pub fn item_cooldown(item: u64, spell: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&item.to_le_bytes());
    body.extend_from_slice(&spell.to_le_bytes());
    (SMSG_ITEM_COOLDOWN, body)
}

/// `SMSG_UPDATE_AURA_DURATION` — one aura slot's remaining time.
///
/// The slot is a BYTE; see the module doc.
///
/// upstream: classic/src/game/Spells/SpellAuras.cpp (:5983-5985) —
/// `WorldPacket data(SMSG_UPDATE_AURA_DURATION, 5); data << uint8(GetAuraSlot());
/// data << uint32(GetAuraDuration());`
#[must_use]
pub fn update_aura_duration(slot: u8, duration_ms: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(5);
    body.push(slot);
    body.extend_from_slice(&duration_ms.to_le_bytes());
    (SMSG_UPDATE_AURA_DURATION, body)
}

/// `MSG_CHANNEL_START` — a channel began: the spell, and how long it runs.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendChannelStart` (:4265-4268).
#[must_use]
pub fn channel_start(spell: u32, duration_ms: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&spell.to_le_bytes());
    body.extend_from_slice(&duration_ms.to_le_bytes());
    (MSG_CHANNEL_START, body)
}

/// The most guids one `SMSG_SPELL_UPDATE_CHAIN_TARGETS` carries. upstream: `Spell::SendChannelStart`
/// (`if (hit >= 32) break;`).
pub const MAX_CHAIN_TARGETS: usize = 32;

/// `SMSG_SPELL_UPDATE_CHAIN_TARGETS` — the beam list an `IS_CHANNELED` spell draws from its caster:
/// the caster and spell, a `u32` count, then each target's FULL eight-byte guid (not packed), the
/// channel target first. `targets` is that ordered list; anything past
/// [`MAX_CHAIN_TARGETS`] is dropped, as upstream stops at 32.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendChannelStart` (:4274-4300) —
/// `data << m_caster->GetObjectGuid(); data << uint32(m_spellInfo->Id); … data << uint32(0);`
/// (the count, patched with `data.put<uint32>(count_pos, hit)`), then `data << targetGuid` each.
#[must_use]
pub fn spell_update_chain_targets(
    caster: u64,
    spell: u32,
    targets: &[u64],
) -> (ServerOpcode, Vec<u8>) {
    let targets = targets.get(..MAX_CHAIN_TARGETS).unwrap_or(targets);
    let mut body = Vec::with_capacity(16 + targets.len() * 8);
    body.extend_from_slice(&caster.to_le_bytes());
    body.extend_from_slice(&spell.to_le_bytes());
    let count = u32::try_from(targets.len()).unwrap_or(u32::MAX);
    body.extend_from_slice(&count.to_le_bytes());
    for target in targets {
        body.extend_from_slice(&target.to_le_bytes());
    }
    (SMSG_SPELL_UPDATE_CHAIN_TARGETS, body)
}

/// `MSG_CHANNEL_UPDATE` — the running channel's remaining time, ALONE.
///
/// No spell id: the client already knows which channel is running. A `0` here ends it.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendChannelUpdate` (:4192-4194).
#[must_use]
pub fn channel_update(remaining_ms: u32) -> (ServerOpcode, Vec<u8>) {
    (MSG_CHANNEL_UPDATE, remaining_ms.to_le_bytes().to_vec())
}

/// `SMSG_SUPERCEDED_SPELL` — one rank replaces another in the book. OLD first, NEW second.
///
/// Both ids are `u16`. Every 1.12 spell id fits, but the narrowing is the reference's own
/// (`uint16(oldSpell)`), not an assumption about the data.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendSupercededSpell` (:3027-3033).
#[must_use]
pub fn superceded_spell(old_spell: u32, new_spell: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4);
    body.extend_from_slice(&u16::try_from(old_spell).unwrap_or(0).to_le_bytes());
    body.extend_from_slice(&u16::try_from(new_spell).unwrap_or(0).to_le_bytes());
    (SMSG_SUPERCEDED_SPELL, body)
}

/// `SMSG_SPELL_COOLDOWN` — the unit, then a flat run of `(spell, duration_ms)` pairs with no count
/// in front of them. See the module doc for the reserve that looks like one.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::LockOutSpells` (:20397-20400).
#[must_use]
pub fn spell_cooldown(unit: u64, cooldowns: &[(u32, u32)]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8 + cooldowns.len() * 8);
    body.extend_from_slice(&unit.to_le_bytes());
    for &(spell, duration_ms) in cooldowns {
        body.extend_from_slice(&spell.to_le_bytes());
        body.extend_from_slice(&duration_ms.to_le_bytes());
    }
    (SMSG_SPELL_COOLDOWN, body)
}

/// `SMSG_CLEAR_COOLDOWN` — one spell's cooldown is gone. Spell FIRST, then the unit's full guid —
/// the opposite field order from [`spell_cooldown`] one opcode family away.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendClearCooldown` (:19871-19877) —
/// `WorldPacket data(SMSG_CLEAR_COOLDOWN, 4 + 8); data << uint32(spell_id);
/// data << target->GetObjectGuid();`
#[must_use]
pub fn clear_cooldown(spell: u32, target: u64) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&spell.to_le_bytes());
    body.extend_from_slice(&target.to_le_bytes());
    (SMSG_CLEAR_COOLDOWN, body)
}

/// `SMSG_SPELL_DELAYED` — pushback: the cast bar slides back by `delay_ms`.
///
/// The guid is FULL (`ObjectGuid(m_caster->GetObjectGuid())`), unlike [`spell_failure`]'s packed
/// one in the same file.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::Delayed` (:6834-6836).
#[must_use]
pub fn spell_delayed(caster: u64, delay_ms: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&caster.to_le_bytes());
    body.extend_from_slice(&delay_ms.to_le_bytes());
    (SMSG_SPELL_DELAYED, body)
}

/// `SMSG_SPELL_FAILURE` — snaps the cast bar off every observer's client. PACKED caster guid.
///
/// The result rides as a plain `uint8`, cast straight from `SpellCastResult` with no validation,
/// so it stays a `u8` here rather than a closed enum.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendInterrupted` (:4132-4135).
#[must_use]
pub fn spell_failure(caster: u64, spell: u32, result: u8) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8 + 4 + 1);
    write_packed_guid(caster, &mut body);
    body.extend_from_slice(&spell.to_le_bytes());
    body.push(result);
    (SMSG_SPELL_FAILURE, body)
}

/// `SMSG_SPELL_FAILED_OTHER` — the companion of [`spell_failure`], sent to the same set three
/// lines later. FULL guid, and NO result byte.
///
/// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendInterrupted` (:4138-4141).
#[must_use]
pub fn spell_failed_other(caster: u64, spell: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&caster.to_le_bytes());
    body.extend_from_slice(&spell.to_le_bytes());
    (SMSG_SPELL_FAILED_OTHER, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A caster guid with high octets set: packed it is shorter than eight bytes, full it is not.
    const CASTER: u64 = 0xF130_0004_5C00_1A2B;

    /// `SMSG_SPELL_UPDATE_CHAIN_TARGETS` writes full guids (never packed), a `u32` count, and stops
    /// at 32 targets however many the spell gathered.
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendChannelStart` (:4274-4300)
    #[test]
    fn the_chain_target_list_is_full_width_counted_and_capped_at_32() {
        let targets: Vec<u64> = (1..=40).map(|n| 0xF130_0000_0000_0000 | n).collect();
        let (opcode, body) = spell_update_chain_targets(CASTER, 15_407, &targets);
        assert_eq!(opcode, 0x0330);
        assert_eq!(body.get(..8), Some(&CASTER.to_le_bytes()[..]));
        assert_eq!(body.get(8..12), Some(&15_407_u32.to_le_bytes()[..]));
        assert_eq!(body.get(12..16), Some(&32_u32.to_le_bytes()[..]));
        assert_eq!(body.len(), 16 + 32 * 8);
        let first = targets.first().copied().unwrap_or_default();
        assert_eq!(body.get(16..24), Some(&first.to_le_bytes()[..]));
    }

    /// The five small notices, each against its own oracle number and width.
    ///
    /// `SMSG_LEARNED_SPELL` writes a full `u32` where its neighbour `SMSG_SUPERCEDED_SPELL`
    /// writes two `u16`s, and `SMSG_UPDATE_AURA_DURATION` opens with a BYTE — so the widths are
    /// asserted, not just the values.
    #[test]
    fn the_small_spell_notices_keep_their_widths_and_numbers() {
        let (learned_opcode, learned) = learned_spell(2050);
        assert_eq!(u16::from(learned_opcode), 0x012B);
        assert_eq!(learned, 2050_u32.to_le_bytes().to_vec(), "a full word");

        let (event_opcode, event) = cooldown_event(1953, CASTER);
        assert_eq!(u16::from(event_opcode), 0x0135);
        let mut want = 1953_u32.to_le_bytes().to_vec();
        want.extend_from_slice(&CASTER.to_le_bytes());
        assert_eq!(event, want, "spell first, then the FULL guid");

        let (duration_opcode, duration) = update_aura_duration(3, 12_000);
        assert_eq!(u16::from(duration_opcode), 0x0137);
        assert_eq!(duration.len(), 5, "the reserve IS the size: u8 + u32");
        assert_eq!(duration.first(), Some(&3), "the slot is one byte");
        assert_eq!(duration.get(1..), Some(&12_000_u32.to_le_bytes()[..]));
    }

    /// `SMSG_ITEM_COOLDOWN` is the item's full guid, then the spell, and nothing else: twelve
    /// bytes, as its reserve says.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::ApplyEquipCooldown` (:18256-18259)
    #[test]
    fn the_item_cooldown_is_the_item_guid_then_the_spell() {
        const ITEM: u64 = 0x4000_0000_0000_0123;
        let (opcode, body) = item_cooldown(ITEM, 24_427);
        assert_eq!(u16::from(opcode), 0x00B0);
        let mut want = ITEM.to_le_bytes().to_vec();
        want.extend_from_slice(&24_427_u32.to_le_bytes());
        assert_eq!(body, want);
    }

    /// The two channel packets are adjacent opcodes with DIFFERENT bodies: start carries the
    /// spell and the duration, update carries the remaining time alone.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendChannelStart` (:4265-4267),
    /// `Spell::SendChannelUpdate` (:4192-4193).
    #[test]
    fn the_channel_pair_do_not_share_a_body() {
        let (start_opcode, start) = channel_start(746, 8000); // First Aid
        let (update_opcode, update) = channel_update(4000);

        assert_eq!(u16::from(start_opcode), 0x0139);
        assert_eq!(u16::from(update_opcode), 0x013A);

        let mut want_start = 746_u32.to_le_bytes().to_vec();
        want_start.extend_from_slice(&8000_u32.to_le_bytes());
        assert_eq!(start, want_start);
        assert_eq!(update, 4000_u32.to_le_bytes().to_vec(), "no spell id");
        assert_eq!(update.len(), start.len() - 4);

        // A zero update ends the channel; it is a real send, not an omission.
        assert_eq!(channel_update(0).1, 0_u32.to_le_bytes().to_vec());
    }

    /// The superseded pair is OLD, NEW — the order the client acts on, and the one the typed model
    /// had backwards. Both halves are `u16`.
    ///
    /// Expected bytes written from `Player::SendSupercededSpell` (:3029-3031), not from this
    /// builder.
    #[test]
    fn the_superceded_pair_is_the_old_rank_then_the_new_one() {
        // Frostbolt rank 1 (116) superseded by rank 2 (205).
        let (opcode, body) = superceded_spell(116, 205);

        assert_eq!(u16::from(opcode), 0x012C);
        assert_eq!(body.len(), 4, "two u16s, not two u32s");
        assert_eq!(body.get(..2), Some(&116_u16.to_le_bytes()[..]), "old first");
        assert_eq!(
            body.get(2..),
            Some(&205_u16.to_le_bytes()[..]),
            "new second"
        );
    }

    /// `SMSG_SPELL_COOLDOWN` is the guid then bare pairs — no count, no flag byte.
    ///
    /// The reserve is `8 + 1 + n * 8` and the `+ 1` is never written. An extra byte here shifts
    /// every pair by one and the client reads garbage durations, so the exact length is pinned.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::LockOutSpells` (:20397-20400).
    #[test]
    fn the_cooldown_run_has_no_count_in_front_of_it() {
        let (opcode, body) = spell_cooldown(CASTER, &[(133, 1500), (116, 0)]);

        assert_eq!(u16::from(opcode), 0x0134);
        assert_eq!(body.len(), 8 + 2 * 8, "guid + two pairs, and nothing else");
        assert_eq!(body.get(..8), Some(&CASTER.to_le_bytes()[..]));
        assert_eq!(body.get(8..12), Some(&133_u32.to_le_bytes()[..]));
        assert_eq!(body.get(12..16), Some(&1500_u32.to_le_bytes()[..]));

        // An empty run is the guid alone — a real send, not an error.
        let (_, empty) = spell_cooldown(CASTER, &[]);
        assert_eq!(empty.len(), 8);
    }

    /// `SMSG_CLEAR_COOLDOWN` puts the SPELL first and the guid second — the reverse of
    /// `SMSG_SPELL_COOLDOWN`. Both fields are fixed-width, so a transposition still yields a
    /// well-formed 12-byte packet that clears the wrong thing on the wrong unit.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SendClearCooldown` (:19873-19875).
    #[test]
    fn clear_cooldown_puts_the_spell_before_the_guid() {
        let (opcode, body) = clear_cooldown(1953, CASTER); // Blink

        assert_eq!(u16::from(opcode), 0x01DE);
        let mut want = 1953_u32.to_le_bytes().to_vec();
        want.extend_from_slice(&CASTER.to_le_bytes());
        assert_eq!(body, want);
    }

    /// Pushback: full guid, then the delay in milliseconds.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::Delayed` (:6834-6836).
    #[test]
    fn spell_delayed_is_the_full_guid_then_the_delay() {
        let (opcode, body) = spell_delayed(CASTER, 500);

        assert_eq!(u16::from(opcode), 0x01E2);
        let mut want = CASTER.to_le_bytes().to_vec();
        want.extend_from_slice(&500_u32.to_le_bytes());
        assert_eq!(body, want);
    }

    /// The interrupt pair: one packed guid with a result byte, one full guid without.
    ///
    /// They are built from the same `WorldPacket` variable three lines apart, both reserve
    /// `8 + …`, and both name the same caster and spell — so the guid width and the trailing byte
    /// are the only things that separate them, and neither is inferable from the other.
    ///
    /// upstream: classic/src/game/Spells/Spell.cpp `Spell::SendInterrupted` (:4130-4142).
    #[test]
    fn the_interrupt_pair_disagrees_about_the_guid_and_the_result_byte() {
        let (failure_opcode, failure) = spell_failure(CASTER, 116, SPELL_FAILED_INTERRUPTED);
        let (other_opcode, other) = spell_failed_other(CASTER, 116);

        assert_eq!(u16::from(failure_opcode), 0x0133);
        assert_eq!(u16::from(other_opcode), 0x02A6);

        // FAILED_OTHER: the eight raw bytes, then the spell, and it stops.
        let mut want_other = CASTER.to_le_bytes().to_vec();
        want_other.extend_from_slice(&116_u32.to_le_bytes());
        assert_eq!(other, want_other, "full guid, no result byte");

        // FAILURE: packed, so shorter, and one byte longer at the end.
        let mut packed = Vec::new();
        write_packed_guid(CASTER, &mut packed);
        assert!(packed.len() < 8, "this guid must actually pack shorter");
        let mut want_failure = packed;
        want_failure.extend_from_slice(&116_u32.to_le_bytes());
        want_failure.push(0x23);
        assert_eq!(failure, want_failure);
        assert_eq!(
            failure.last(),
            Some(&0x23),
            "SPELL_FAILED_INTERRUPTED, SpellDefines.h:233",
        );
    }

    /// A result the reference's own enum does not name still rides out — `uint8(result)` has no
    /// range check.
    #[test]
    fn an_unmodelled_cast_result_is_not_clamped() {
        let (_, body) = spell_failure(CASTER, 116, 0xFE);
        assert_eq!(body.last(), Some(&0xFE));
    }
}
