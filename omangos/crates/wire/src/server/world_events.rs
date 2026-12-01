//! Five notices about the world around a player rather than about the player: the weather, a
//! cinematic, a summon offer, and the two death-side acknowledgements.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_TRIGGER_CINEMATIC` `0xFA` | `u32` sequence id |
//! | `SMSG_CORPSE_RECLAIM_DELAY` `0x269` | `u32` delay ms |
//! | `SMSG_SUMMON_REQUEST` `0x2AB` | `u64` summoner + `u32` area + `u32` decline ms |
//! | `SMSG_DURABILITY_DAMAGE_DEATH` `0x2BD` | empty |
//! | `SMSG_WEATHER` `0x2F4` | `u32` type + `f32` grade + `u32` sound + `u8` instant |
//! | `SMSG_UPDATE_WORLD_STATE` `0x2C3` | `u32` field + `u32` value |
//! | `SMSG_INIT_WORLD_STATES` `0x2C2` | `u32` map + `u32` zone + `u16` count + pairs |
//!
//! ## `SMSG_INIT_WORLD_STATES`' count is a `u16`, and its map and zone are plain words
//!
//! The reference writes `data << uint16(0)` as the placeholder and patches it with
//! `put<uint16>`, under its own comment "count of uint64 blocks" — the pairs are counted, not the
//! bytes. And the map and zone are `uint32(mapid)` / `uint32(zoneid)`, not modelled ids: a zone
//! the server knows and a closed enum does not would otherwise have no world-state packet at all.
//!
//! ## `SMSG_WEATHER`'s sound word is the field the typed crate did not model
//!
//! `Weather::SendWeatherUpdateToPlayer` writes four fields, and the third is
//! `uint32(GetSound())` under the reference's own comment `// 1.12 soundid`. The
//! `wow_world_messages` vanilla model omits it entirely, which is why this port hand-serialized
//! the packet from the start. The trailing byte is the change mode — `1` instant, `0` smooth —
//! and the reference writes a literal `0` at both of its senders.
//!
//! ## The summon offer names an AREA, not a zone
//!
//! `data << uint32(m_caster->GetAreaId())` — the ADT area under the summoner's feet, which is
//! usually a sub-region of the zone and often has a different name. The client renders that name
//! in the accept dialog, so passing a zone id puts the wrong (broader) place in the prompt. The
//! field is a plain `u32` either way, so nothing downstream can tell.
//!
//! ## Both death notices are ends of the same event and share nothing else
//!
//! `SMSG_DURABILITY_DAMAGE_DEATH` is `WorldPacket data(OP, 0)` — the opcode is the message, and it
//! is sent from two places (`Unit::Kill` and `Player::ResurrectPlayer`'s repop arm).
//! `SMSG_CORPSE_RECLAIM_DELAY` carries the delay already in milliseconds: the reference computes
//! `delay` in whole seconds and writes `uint32(delay * IN_MILLISECONDS)`.
//!
//! upstream: classic/src/game/Entities/Player.cpp `Player::SendCinematicStart` (:6134-6138),
//! `Player::SendCorpseReclaimDelay` (:19046-19048), (:1042); classic/src/game/Entities/Unit.cpp
//! (:1160); classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonPlayer` (:4369-4373);
//! classic/src/game/Weather/Weather.cpp `Weather::SendWeatherUpdateToPlayer` (:207-218),
//! `Weather::SendWeatherForPlayersInZone` (:221-235).

use crate::ServerOpcode;
use crate::opcodes::{
    SMSG_CORPSE_RECLAIM_DELAY, SMSG_DURABILITY_DAMAGE_DEATH, SMSG_SUMMON_REQUEST,
    SMSG_TRIGGER_CINEMATIC, SMSG_WEATHER,
};
use crate::opcodes::{SMSG_INIT_WORLD_STATES, SMSG_UPDATE_WORLD_STATE};

/// `SMSG_TRIGGER_CINEMATIC` — plays a `CinematicSequences.dbc` sequence. The client does not start
/// it until it answers `CMSG_NEXT_CINEMATIC_CAMERA`.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendCinematicStart` (:6134-6138).
#[must_use]
pub fn trigger_cinematic(sequence: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_TRIGGER_CINEMATIC, sequence.to_le_bytes().to_vec())
}

/// `SMSG_CORPSE_RECLAIM_DELAY` — how long before the corpse can be reclaimed, in MILLISECONDS.
///
/// The reference holds the delay in whole seconds and writes `uint32(delay * IN_MILLISECONDS)`,
/// so the multiplication has already happened by the time it reaches the wire.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendCorpseReclaimDelay` (:19046-19048).
#[must_use]
pub fn corpse_reclaim_delay(delay_ms: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_CORPSE_RECLAIM_DELAY, delay_ms.to_le_bytes().to_vec())
}

/// `SMSG_DURABILITY_DAMAGE_DEATH` — "your equipment took durability damage". Empty body.
///
/// upstream: classic/src/game/Entities/Unit.cpp (:1160), classic/src/game/Entities/Player.cpp
/// (:1042) — `WorldPacket data(SMSG_DURABILITY_DAMAGE_DEATH, 0);`
#[must_use]
pub fn durability_damage_death() -> (ServerOpcode, Vec<u8>) {
    (SMSG_DURABILITY_DAMAGE_DEATH, Vec::new())
}

/// `SMSG_SUMMON_REQUEST` — the accept/decline dialog for a warlock summon or a Ritual of Summoning.
///
/// `area` is the summoner's **area** id, not their zone: see the module doc.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectSummonPlayer` (:4369-4373) —
/// `data << m_caster->GetObjectGuid(); data << uint32(m_caster->GetAreaId());
/// data << uint32(MAX_PLAYER_SUMMON_DELAY * IN_MILLISECONDS);`
#[must_use]
pub fn summon_request(summoner: u64, area: u32, decline_after_ms: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&summoner.to_le_bytes());
    body.extend_from_slice(&area.to_le_bytes());
    body.extend_from_slice(&decline_after_ms.to_le_bytes());
    (SMSG_SUMMON_REQUEST, body)
}

/// `SMSG_INIT_WORLD_STATES` — every worldstate a zone shows, sent on entering it.
///
/// See the module doc for the `u16` count and the plain map/zone words.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendInitWorldStates` (:7738-7742 and
/// the `put<uint16>` that closes it).
#[must_use]
pub fn init_world_states(map: u32, zone: u32, states: &[(u32, u32)]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(4 + 4 + 2 + states.len() * 8);
    body.extend_from_slice(&map.to_le_bytes());
    body.extend_from_slice(&zone.to_le_bytes());
    body.extend_from_slice(
        &u16::try_from(states.len())
            .unwrap_or(u16::MAX)
            .to_le_bytes(),
    );
    for &(state, value) in states {
        body.extend_from_slice(&state.to_le_bytes());
        body.extend_from_slice(&value.to_le_bytes());
    }
    (SMSG_INIT_WORLD_STATES, body)
}

/// `SMSG_UPDATE_WORLD_STATE` — one worldstate field's new value.
///
/// The singular sibling of `SMSG_INIT_WORLD_STATES`: same two words, sent one at a time as the
/// value changes rather than as a zone-entry block.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SendUpdateWorldState` (:7722-7725).
#[must_use]
pub fn update_world_state(field: u32, value: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(8);
    body.extend_from_slice(&field.to_le_bytes());
    body.extend_from_slice(&value.to_le_bytes());
    (SMSG_UPDATE_WORLD_STATE, body)
}

/// `SMSG_WEATHER` — the zone's weather kind, its intensity, its ambient sound, and whether the
/// change is instant.
///
/// The `sound` word is the field the typed crate omits; see the module doc. `instant` is `false`
/// at both of the reference's senders, but it is a real field the caller owns rather than a
/// constant this builder should bake in.
///
/// upstream: classic/src/game/Weather/Weather.cpp `Weather::SendWeatherUpdateToPlayer` (:211-215).
#[must_use]
pub fn weather(
    weather_type: u32,
    grade: f32,
    sound: u32,
    instant: bool,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(13);
    body.extend_from_slice(&weather_type.to_le_bytes());
    body.extend_from_slice(&grade.to_le_bytes());
    body.extend_from_slice(&sound.to_le_bytes());
    body.push(u8::from(instant));
    (SMSG_WEATHER, body)
}

#[cfg(test)]
mod tests {
    /// `SMSG_INIT_WORLD_STATES` counts its PAIRS, in a `u16`, after two plain map/zone words.
    ///
    /// The reference's placeholder is `data << uint16(0)` patched with `put<uint16>`, under its
    /// own comment "count of uint64 blocks" — so the number is pairs, not bytes, and it is two
    /// bytes wide. Writing a `u32` there would push every pair two bytes late.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SendInitWorldStates` (:7738-7742).
    #[test]
    fn the_world_state_block_counts_pairs_in_two_bytes() {
        // Arrange / Act: Silithus (1377) on Kalimdor (1), two AQ bars.
        let (opcode, body) = init_world_states(1, 1377, &[(2264, 7), (2265, 0)]);

        // Assert, byte for byte.
        let mut want = 1_u32.to_le_bytes().to_vec();
        want.extend_from_slice(&1377_u32.to_le_bytes());
        want.extend_from_slice(&2_u16.to_le_bytes());
        want.extend_from_slice(&2264_u32.to_le_bytes());
        want.extend_from_slice(&7_u32.to_le_bytes());
        want.extend_from_slice(&2265_u32.to_le_bytes());
        want.extend_from_slice(&0_u32.to_le_bytes());
        assert_eq!(u16::from(opcode), 0x02C2, "Opcodes.h:744");
        assert_eq!(body, want);
        assert_eq!(body.len(), 4 + 4 + 2 + 2 * 8);

        // A zone with no world states is still a ten-byte packet, not an absent one.
        assert_eq!(init_world_states(0, 12, &[]).1.len(), 10);
    }

    /// `SMSG_UPDATE_WORLD_STATE` is field then value, and eight bytes exactly.
    ///
    /// Number from `Opcodes.h:751`. A swap here is silent: both halves are opaque `u32`s and the
    /// client would simply show the wrong bar at the wrong length.
    ///
    /// upstream: classic/src/game/Entities/Player.cpp `Player::SendUpdateWorldState` (:7722-7724).
    #[test]
    fn a_worldstate_update_is_field_then_value() {
        let (opcode, body) = update_world_state(2_264, 7);
        assert_eq!(u16::from(opcode), 0x02C3);
        assert_eq!(body, vec![0xD8, 0x08, 0x00, 0x00, 0x07, 0x00, 0x00, 0x00]);
        assert_eq!(body.len(), 8);
    }

    use super::*;

    /// The three single-scalar notices, each against its own oracle number.
    #[test]
    fn the_single_scalar_world_notices_carry_their_field() {
        let (cinematic, sequence) = trigger_cinematic(81);
        assert_eq!(u16::from(cinematic), 0x00FA);
        assert_eq!(sequence, 81_u32.to_le_bytes().to_vec());

        let (reclaim, delay) = corpse_reclaim_delay(30_000);
        assert_eq!(u16::from(reclaim), 0x0269);
        assert_eq!(
            delay,
            30_000_u32.to_le_bytes().to_vec(),
            "milliseconds — the reference multiplies before the write",
        );

        let (durability, empty) = durability_damage_death();
        assert_eq!(u16::from(durability), 0x02BD);
        assert!(empty.is_empty());
    }

    /// The summon offer: guid, area, decline timeout. Sixteen bytes, and the middle word is the
    /// AREA the client names in the prompt.
    ///
    /// upstream: classic/src/game/Spells/SpellEffects.cpp (:4369-4373).
    #[test]
    fn the_summon_offer_is_guid_area_then_timeout() {
        let (opcode, body) = summon_request(0xF130_0004_5C00_1A2B, 1519, 120_000);

        assert_eq!(u16::from(opcode), 0x02AB);
        let mut want = 0xF130_0004_5C00_1A2B_u64.to_le_bytes().to_vec();
        want.extend_from_slice(&1519_u32.to_le_bytes()); // Stormwind City
        want.extend_from_slice(&120_000_u32.to_le_bytes());
        assert_eq!(body, want);
        assert_eq!(body.len(), 8 + 4 + 4, "the reference's own reserve");
    }

    /// `SMSG_WEATHER` has FOUR fields. The third — the 1.12 sound id — is the one the typed model
    /// omits, and dropping it would shift the change byte into the sound's low byte and truncate
    /// the body by three, which is why the length is asserted alongside the fields.
    ///
    /// Expected bytes written from `Weather::SendWeatherUpdateToPlayer` (:211-215).
    #[test]
    fn the_weather_body_carries_the_1_12_sound_word() {
        // Rain (1) at half grade, with the light-rain ambience.
        let (opcode, body) = weather(1, 0.5, 8534, false);

        assert_eq!(u16::from(opcode), 0x02F4);
        assert_eq!(body.len(), 4 + 4 + 4 + 1);
        assert_eq!(body.get(..4), Some(&1_u32.to_le_bytes()[..]), "type");
        assert_eq!(body.get(4..8), Some(&0.5_f32.to_le_bytes()[..]), "grade");
        assert_eq!(
            body.get(8..12),
            Some(&8534_u32.to_le_bytes()[..]),
            "the sound word the typed model has no field for",
        );
        assert_eq!(body.last(), Some(&0), "0 = smooth change");
    }

    /// The change byte is the caller's. The reference writes `0` at both senders, but an instant
    /// change is a real value and this builder must be able to express it.
    #[test]
    fn the_weather_change_byte_tracks_its_argument() {
        assert_eq!(weather(1, 0.5, 0, true).1.last(), Some(&1));
        assert_eq!(weather(1, 0.5, 0, false).1.last(), Some(&0));
    }
}
