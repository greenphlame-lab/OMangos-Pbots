//! The three movement-flag toggles a unit can be handed mid-flight: water walking, feather fall,
//! and hover. Every one of them is a pair of opcodes — set and clear — and every one of them is
//! *also* split by who drives the unit, so each toggle is four opcodes in total.
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_MOVE_WATER_WALK` `0xDE` | packed guid + `u32` move counter |
//! | `SMSG_MOVE_LAND_WALK` `0xDF` | packed guid + `u32` move counter |
//! | `SMSG_MOVE_FEATHER_FALL` `0xF2` | packed guid + `u32` move counter |
//! | `SMSG_MOVE_NORMAL_FALL` `0xF3` | packed guid + `u32` move counter |
//! | `SMSG_MOVE_SET_HOVER` `0xF4` | packed guid + `u32` move counter |
//! | `SMSG_MOVE_UNSET_HOVER` `0xF5` | packed guid + `u32` move counter |
//! | `SMSG_SPLINE_MOVE_FEATHER_FALL` `0x305` | packed guid |
//! | `SMSG_SPLINE_MOVE_NORMAL_FALL` `0x306` | packed guid |
//! | `SMSG_SPLINE_MOVE_SET_HOVER` `0x307` | packed guid |
//! | `SMSG_SPLINE_MOVE_UNSET_HOVER` `0x308` | packed guid |
//! | `SMSG_SPLINE_MOVE_WATER_WALK` `0x309` | packed guid |
//! | `SMSG_SPLINE_MOVE_LAND_WALK` `0x30A` | packed guid |
//!
//! ## Client-controlled or not, never both
//!
//! `Unit::SetWaterWalk`, `Unit::SetFeatherFall` and `Unit::SetHover` share one shape:
//!
//! ```text
//! if (isClientControlled)
//!     if (Player const* player = GetControllingPlayer())
//!         ... data << GetPackGUID(); data << counter;   // SMSG_MOVE_*
//!         player->GetSession()->SendPacket(data);
//!         return;                                       // <- the arms never both run
//! data << GetPackGUID();                                // SMSG_SPLINE_MOVE_*
//! SendMessageToSet(data, true);
//! ```
//!
//! So a player learns the toggle from a packet addressed to them alone and then puts the movement
//! flag into their *own* movement packets, which is how everyone else finds out; a creature never
//! sends movement packets, so its onlookers are told directly and its session-less self is told
//! nothing. Sending both would double-apply the flag on the controlling client.
//!
//! ## The counter is the client's replay guard, not decoration
//!
//! `SMSG_MOVE_*` carries `WorldSession::GetOrderCounter()`, read before the send and incremented
//! after; the client echoes it in the matching `CMSG_*_ACK` and drops an order whose counter it has
//! already carried out. A body that hard-codes `0` therefore stops taking effect the moment the
//! same player is handed the same toggle twice — the Report-106 shape already found and fixed on
//! the forced speed changes. This module takes the counter as an argument so the sequencing stays
//! with the caller that owns `MotionState`.
//!
//! upstream: classic/src/game/Entities/Unit.cpp `Unit::SetFeatherFall` (:12407-12444),
//! `Unit::SetHover` (:12449-12481), `Unit::SetWaterWalk` (:12486-12517).

use crate::ServerOpcode;
use crate::opcodes::{
    SMSG_MOVE_FEATHER_FALL, SMSG_MOVE_LAND_WALK, SMSG_MOVE_NORMAL_FALL, SMSG_MOVE_SET_HOVER,
    SMSG_MOVE_UNSET_HOVER, SMSG_MOVE_WATER_WALK, SMSG_SPLINE_MOVE_FEATHER_FALL,
    SMSG_SPLINE_MOVE_LAND_WALK, SMSG_SPLINE_MOVE_NORMAL_FALL, SMSG_SPLINE_MOVE_SET_HOVER,
    SMSG_SPLINE_MOVE_UNSET_HOVER, SMSG_SPLINE_MOVE_WATER_WALK,
};
use crate::server::movement_force::packed_guid_only;
use crate::write_packed_guid;

/// A packed guid then the move counter the client echoes in its ack — the body every `SMSG_MOVE_*`
/// toggle in this module shares.
fn packed_guid_and_counter(guid: u64, counter: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(13);
    write_packed_guid(guid, &mut body);
    body.extend_from_slice(&counter.to_le_bytes());
    body
}

/// `SMSG_MOVE_WATER_WALK` — tells the controlling client it now walks on water.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetWaterWalk` (:12500-12509).
#[must_use]
pub fn move_water_walk(guid: u64, counter: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_MOVE_WATER_WALK, packed_guid_and_counter(guid, counter))
}

/// `SMSG_MOVE_LAND_WALK` — the clear half of [`move_water_walk`].
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetWaterWalk` (:12500-12509).
#[must_use]
pub fn move_land_walk(guid: u64, counter: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_MOVE_LAND_WALK, packed_guid_and_counter(guid, counter))
}

/// `SMSG_MOVE_FEATHER_FALL` — tells the controlling client its descent is now slow and harmless.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetFeatherFall` (:12422-12440).
#[must_use]
pub fn move_feather_fall(guid: u64, counter: u32) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_MOVE_FEATHER_FALL,
        packed_guid_and_counter(guid, counter),
    )
}

/// `SMSG_MOVE_NORMAL_FALL` — the clear half of [`move_feather_fall`].
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetFeatherFall` (:12422-12440).
#[must_use]
pub fn move_normal_fall(guid: u64, counter: u32) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_MOVE_NORMAL_FALL,
        packed_guid_and_counter(guid, counter),
    )
}

/// `SMSG_MOVE_SET_HOVER` — tells the controlling client it now hovers above the ground (Levitate).
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetHover` (:12462-12475).
#[must_use]
pub fn move_set_hover(guid: u64, counter: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_MOVE_SET_HOVER, packed_guid_and_counter(guid, counter))
}

/// `SMSG_MOVE_UNSET_HOVER` — the clear half of [`move_set_hover`].
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetHover` (:12462-12475).
#[must_use]
pub fn move_unset_hover(guid: u64, counter: u32) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_MOVE_UNSET_HOVER,
        packed_guid_and_counter(guid, counter),
    )
}

/// `SMSG_SPLINE_MOVE_WATER_WALK` — the onlookers' view of a server-driven unit taking to the water.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetWaterWalk` (:12514-12516).
#[must_use]
pub fn spline_move_water_walk(guid: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_SPLINE_MOVE_WATER_WALK, packed_guid_only(guid))
}

/// `SMSG_SPLINE_MOVE_LAND_WALK` — the clear half of [`spline_move_water_walk`].
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetWaterWalk` (:12514-12516).
#[must_use]
pub fn spline_move_land_walk(guid: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_SPLINE_MOVE_LAND_WALK, packed_guid_only(guid))
}

/// `SMSG_SPLINE_MOVE_FEATHER_FALL` — the onlookers' view of a server-driven unit's slowed descent.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetFeatherFall` (:12442-12444).
#[must_use]
pub fn spline_move_feather_fall(guid: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_SPLINE_MOVE_FEATHER_FALL, packed_guid_only(guid))
}

/// `SMSG_SPLINE_MOVE_NORMAL_FALL` — the clear half of [`spline_move_feather_fall`].
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetFeatherFall` (:12442-12444).
#[must_use]
pub fn spline_move_normal_fall(guid: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_SPLINE_MOVE_NORMAL_FALL, packed_guid_only(guid))
}

/// `SMSG_SPLINE_MOVE_SET_HOVER` — the onlookers' view of a creature lifting off the ground.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetHover` (:12478-12480).
#[must_use]
pub fn spline_move_set_hover(guid: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_SPLINE_MOVE_SET_HOVER, packed_guid_only(guid))
}

/// `SMSG_SPLINE_MOVE_UNSET_HOVER` — the clear half of [`spline_move_set_hover`].
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetHover` (:12478-12480).
#[must_use]
pub fn spline_move_unset_hover(guid: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_SPLINE_MOVE_UNSET_HOVER, packed_guid_only(guid))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A guid with only its low byte set, so the packed form is the 2-byte mask + payload the
    /// reference's `PackedGuid` produces and a fixed 8-byte write never would.
    const GUID: u64 = 0x42;
    const PACKED_GUID: [u8; 2] = [0b0000_0001, 0x42];

    /// The six client-addressed toggles: packed guid, then the counter, and nothing else.
    ///
    /// Expected bytes written from `Unit::SetWaterWalk` / `Unit::SetFeatherFall` — `data <<
    /// GetPackGUID(); data << counter;` — not round-tripped through this module.
    #[test]
    fn the_client_toggles_are_the_packed_guid_then_the_counter() {
        let mut want = PACKED_GUID.to_vec();
        want.extend_from_slice(&23u32.to_le_bytes());

        for (built, expected_opcode) in [
            (move_water_walk(GUID, 23), SMSG_MOVE_WATER_WALK),
            (move_land_walk(GUID, 23), SMSG_MOVE_LAND_WALK),
            (move_feather_fall(GUID, 23), SMSG_MOVE_FEATHER_FALL),
            (move_normal_fall(GUID, 23), SMSG_MOVE_NORMAL_FALL),
            (move_set_hover(GUID, 23), SMSG_MOVE_SET_HOVER),
            (move_unset_hover(GUID, 23), SMSG_MOVE_UNSET_HOVER),
        ] {
            let (opcode, body) = built;
            assert_eq!(opcode, expected_opcode);
            assert_eq!(body, want, "{expected_opcode:?} body");
        }
    }

    /// The six broadcasts: the packed guid alone. No counter — nothing acks a broadcast.
    #[test]
    fn the_spline_toggles_are_the_packed_guid_alone() {
        for (built, expected_opcode) in [
            (spline_move_water_walk(GUID), SMSG_SPLINE_MOVE_WATER_WALK),
            (spline_move_land_walk(GUID), SMSG_SPLINE_MOVE_LAND_WALK),
            (
                spline_move_feather_fall(GUID),
                SMSG_SPLINE_MOVE_FEATHER_FALL,
            ),
            (spline_move_normal_fall(GUID), SMSG_SPLINE_MOVE_NORMAL_FALL),
            (spline_move_set_hover(GUID), SMSG_SPLINE_MOVE_SET_HOVER),
            (spline_move_unset_hover(GUID), SMSG_SPLINE_MOVE_UNSET_HOVER),
        ] {
            let (opcode, body) = built;
            assert_eq!(opcode, expected_opcode);
            assert_eq!(body, PACKED_GUID.to_vec(), "{expected_opcode:?} body");
        }
    }

    /// The counter is the caller's, not a constant — the whole point of taking it as an argument.
    /// A hard-coded `0` is what the client reads as an order it has already carried out.
    #[test]
    fn the_counter_reaches_the_wire_unchanged() {
        let (_, first) = move_water_walk(GUID, 1);
        let (_, second) = move_water_walk(GUID, 2);
        assert_ne!(first, second, "two orders must not look identical");
        assert_eq!(
            first.get(PACKED_GUID.len()..),
            Some(&1u32.to_le_bytes()[..])
        );
        assert_eq!(
            second.get(PACKED_GUID.len()..),
            Some(&2u32.to_le_bytes()[..])
        );
    }

    /// The set and clear halves must not collapse onto one opcode — a copy-paste in a pair-heavy
    /// module is exactly the mistake a golden test on one half alone would miss.
    #[test]
    fn every_pair_uses_two_distinct_opcodes() {
        for (set, clear) in [
            (move_water_walk(GUID, 0).0, move_land_walk(GUID, 0).0),
            (move_feather_fall(GUID, 0).0, move_normal_fall(GUID, 0).0),
            (
                spline_move_water_walk(GUID).0,
                spline_move_land_walk(GUID).0,
            ),
            (
                spline_move_feather_fall(GUID).0,
                spline_move_normal_fall(GUID).0,
            ),
            (
                spline_move_set_hover(GUID).0,
                spline_move_unset_hover(GUID).0,
            ),
        ] {
            assert_ne!(set, clear, "a toggle pair collapsed onto one opcode");
        }
    }
}
