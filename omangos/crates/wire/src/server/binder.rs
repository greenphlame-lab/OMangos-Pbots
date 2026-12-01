//! The innkeeper bind family: the confirm question, the client's answer, and the two packets the
//! bind itself sends.
//!
//! | opcode | direction | body |
//! |---|---|---|
//! | `SMSG_BINDER_CONFIRM` `0x2EB` | out | `u64` binder guid |
//! | `CMSG_BINDER_ACTIVATE` `0x1B5` | in  | `u64` binder guid |
//! | `SMSG_BINDPOINTUPDATE` `0x155` | out | `f32` x, y, z + `u32` map + `u32` area |
//! | `SMSG_PLAYERBOUND` `0x158` | out | `u64` binder guid + `u32` area |
//!
//! ## Why this family moved first
//!
//! `SMSG_BINDPOINTUPDATE`'s map and area are plain `uint32`s in the reference — `data << (uint32)
//! m_homebindMapId; data << (uint32) m_homebindAreaId;` — written without validation. The typed
//! crate modelled them as the closed `Map` and `Area` enums, so an id neither enum names could not
//! be sent, and the two call sites failed differently: `Spell::EffectBind` substituted the enum's
//! **default** (`unwrap_or_default()`), binding the player somewhere other than where they stood,
//! while the login path had nothing to default to and returned `EnterError::UnknownArea`, failing
//! the character's world entry outright.
//!
//! **How reachable was that?** Measured, not assumed: the two enums cover *every* id in the 1.12
//! client's own `AreaTable.dbc` (1081 rows) and `Map.dbc` (44 rows) — nothing missing on either
//! side. So with stock extracted data this was a latent failure mode, not an observed bug. It bites
//! on ids that do not come from those files: a content plugin's own area, hand-edited DBCs, or a
//! corrupt `home_zone` column. The reason to fix it anyway is that the reference validates neither
//! field, so neither should this port — and a packet builder that can refuse to send is a
//! liability on a path this load-bearing.
//!
//! Either way it is gone: the fields are the integers the C++ writes, and an id this port has
//! never heard of rides out exactly as the reference sends it.
//!
//! ## The law worth stating plainly
//!
//! Selecting the innkeeper's gossip line does not bind anything. `GOSSIP_OPTION_INNKEEPER` closes
//! the menu and calls `Player::SetBindPoint`, which sends [`binder_confirm`] and stops. The bind
//! happens only when the client answers `CMSG_BINDER_ACTIVATE`, at which point the innkeeper casts
//! spell 3286 and `SPELL_EFFECT_BIND` writes the homebind and sends [`bindpoint_update`] +
//! [`player_bound`]. A client that shows the line and never answers looks exactly like a server
//! that ignored the click.
//!
//! The guid in the answer is load-bearing, not decorative: `HandleBinderActivateOpcode` resolves
//! it to a live `UNIT_NPC_FLAG_INNKEEPER` creature in interact range and drops the request if it
//! cannot, so a zero or stale guid binds nothing and reports nothing.

use std::io;

use crate::opcodes::{SMSG_BINDER_CONFIRM, SMSG_BINDPOINTUPDATE, SMSG_PLAYERBOUND, ServerOpcode};
use crate::primitives::read_u64_le;

/// `SMSG_BINDER_CONFIRM` — the innkeeper's "make this your home?" question. One full guid.
///
/// upstream: classic/src/game/Entities/Player.cpp `Player::SetBindPoint` (:7778-7783) —
/// `WorldPacket data(SMSG_BINDER_CONFIRM, 8); data << ObjectGuid(guid);`
#[must_use]
pub fn binder_confirm(binder: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_BINDER_CONFIRM, binder.to_le_bytes().to_vec())
}

/// `SMSG_BINDPOINTUPDATE` — where the client should draw the hearthstone's home.
///
/// `map` and `area` are plain `uint32`s: the reference casts them to `uint32` at the `<<` and
/// never validates them, so any id the world can produce is sendable. See the module doc for what
/// modelling them as enums cost.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectBind` (:5559-5565) and
/// classic/src/game/Entities/Player.cpp `Player::SendInitialPacketsBeforeAddToMap` (:18065-18069)
/// — both write `float x, y, z` then `uint32 mapid` then `uint32 areaId`.
#[must_use]
pub fn bindpoint_update(position: (f32, f32, f32), map: u32, area: u32) -> (ServerOpcode, Vec<u8>) {
    let (x, y, z) = position;
    let mut body = Vec::with_capacity(20);
    body.extend_from_slice(&x.to_le_bytes());
    body.extend_from_slice(&y.to_le_bytes());
    body.extend_from_slice(&z.to_le_bytes());
    body.extend_from_slice(&map.to_le_bytes());
    body.extend_from_slice(&area.to_le_bytes());
    (SMSG_BINDPOINTUPDATE, body)
}

/// `SMSG_PLAYERBOUND` — the echo once the bind has actually taken. The guid is the **caster** of
/// spell 3286 (the innkeeper), not the bound player.
///
/// upstream: classic/src/game/Spells/SpellEffects.cpp `Spell::EffectBind` (:5574-5576) —
/// `data << m_caster->GetObjectGuid(); data << uint32(area_id);`
#[must_use]
pub fn player_bound(binder: u64, area: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(12);
    body.extend_from_slice(&binder.to_le_bytes());
    body.extend_from_slice(&area.to_le_bytes());
    (SMSG_PLAYERBOUND, body)
}

/// Parses a `CMSG_BINDER_ACTIVATE` body: the guid of the innkeeper the client answered at.
///
/// upstream: classic/src/game/Entities/NPCHandler.cpp `WorldSession::HandleBinderActivateOpcode` —
/// `ObjectGuid npcGuid; recv_data >> npcGuid;`
///
/// # Errors
/// Returns the underlying I/O error if the body is shorter than the guid it must carry.
pub fn read_binder_activate(body: &[u8]) -> io::Result<u64> {
    read_u64_le(&mut &body[..])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The confirm is a bare little-endian guid and nothing else — the reference reserves exactly
    /// 8 bytes for it and writes one `ObjectGuid`.
    #[test]
    fn the_confirm_is_one_little_endian_guid() {
        // Arrange / Act
        let (opcode, body) = binder_confirm(0xF130_0000_0001_2345);

        // Assert
        assert_eq!(opcode, SMSG_BINDER_CONFIRM);
        assert_eq!(body, vec![0x45, 0x23, 0x01, 0x00, 0x00, 0x00, 0x30, 0xF1]);
    }

    /// The bind point, byte for byte against the reference's `<<` sequence: three floats, then the
    /// map, then the area — and the two ids are the last eight bytes, in that order. A transposed
    /// map/area pair is the easy mistake here and it fails on the tail alone.
    #[test]
    fn the_bind_point_is_three_floats_then_map_then_area() {
        // Arrange / Act: Northshire Valley (area 9) on Eastern Kingdoms (map 0).
        let (opcode, body) = bindpoint_update((-8949.95, -132.49, 83.53), 0, 9);

        // Assert
        assert_eq!(opcode, SMSG_BINDPOINTUPDATE);
        assert_eq!(body.len(), 20, "5 * 4 bytes, as the reference reserves");
        assert_eq!(body.get(0..4), Some(&(-8949.95_f32).to_le_bytes()[..]));
        assert_eq!(body.get(4..8), Some(&(-132.49_f32).to_le_bytes()[..]));
        assert_eq!(body.get(8..12), Some(&83.53_f32.to_le_bytes()[..]));
        assert_eq!(body.get(12..16), Some(&0_u32.to_le_bytes()[..]));
        assert_eq!(body.get(16..20), Some(&9_u32.to_le_bytes()[..]));
    }

    /// An id outside anything this port knows still goes out verbatim. This is the whole point of
    /// the migration: the typed crate modelled these two fields as closed enums, so an unnamed id
    /// was either silently replaced with the enum's default (the bind path) or refused outright
    /// (the login path, which failed the character's world entry).
    #[test]
    fn an_unknown_map_or_area_is_sent_as_the_integer_it_is() {
        // Arrange / Act: ids no vanilla enum names.
        let (_, body) = bindpoint_update((0.0, 0.0, 0.0), 9_999, 65_000);

        // Assert: no substitution, no refusal.
        assert_eq!(body.get(12..16), Some(&9_999_u32.to_le_bytes()[..]));
        assert_eq!(body.get(16..20), Some(&65_000_u32.to_le_bytes()[..]));
    }

    /// The bound echo is the binder's guid then the area — 8 + 4, the size the reference reserves.
    #[test]
    fn the_bound_echo_is_the_binder_then_the_area() {
        // Arrange / Act
        let (opcode, body) = player_bound(0xF130_0000_0001_2345, 141);

        // Assert
        assert_eq!(opcode, SMSG_PLAYERBOUND);
        assert_eq!(body.len(), 12);
        assert_eq!(
            body.get(0..8),
            Some(&0xF130_0000_0001_2345_u64.to_le_bytes()[..])
        );
        assert_eq!(body.get(8..12), Some(&141_u32.to_le_bytes()[..]));
    }

    /// The answer round-trips against benilla's builder for the same opcode — it writes the body a
    /// real client sends, this reads it. The two were written independently from the same
    /// reference, so agreement here is a genuine cross-check rather than a self-consistency test.
    #[test]
    fn the_answer_reads_the_guid_a_client_writes() {
        // Arrange: the body benilla's client-side builder emits.
        let guid = 0xF130_0000_0001_2345_u64;
        let body = crate::messages::binder_activate(guid);

        // Act
        let read = read_binder_activate(&body).expect("a full guid body parses");

        // Assert
        assert_eq!(read, guid);
    }

    /// A body too short to hold the guid is an error, not a zero. A zero guid would resolve to no
    /// innkeeper and bind nothing, which is indistinguishable from the server ignoring the click.
    #[test]
    fn a_truncated_answer_is_refused_rather_than_read_as_guid_zero() {
        // Arrange / Act
        let result = read_binder_activate(&[0x45, 0x23, 0x01]);

        // Assert
        assert!(result.is_err(), "three bytes cannot carry a u64 guid");
    }
}
