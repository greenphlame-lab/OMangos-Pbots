//! Forced-movement broadcasts: speed changes, roots, and knock-back. All outbound; none of these
//! opcodes carry an inbound counterpart in scope here (the client's
//! `CMSG_FORCE_*_SPEED_CHANGE_ACK` replies are handled elsewhere as `native`).
//!
//! | opcode | body |
//! |---|---|
//! | `SMSG_FORCE_RUN_SPEED_CHANGE` `0xE2` | packed guid + `u32` move counter + `f32` speed |
//! | `SMSG_FORCE_RUN_BACK_SPEED_CHANGE` `0xE4` | packed guid + `u32` move counter + `f32` speed |
//! | `SMSG_FORCE_SWIM_SPEED_CHANGE` `0xE6` | packed guid + `u32` move counter + `f32` speed |
//! | `SMSG_FORCE_WALK_SPEED_CHANGE` `0x2DA` | packed guid + `u32` move counter + `f32` speed |
//! | `SMSG_FORCE_MOVE_ROOT` `0xE8` | packed guid + `u32` move counter |
//! | `SMSG_FORCE_MOVE_UNROOT` `0xEA` | packed guid + `u32` move counter |
//! | `SMSG_MOVE_KNOCK_BACK` `0xEF` | packed guid + `u32` move counter + `f32` cos + `f32` sin + `f32` horizontal speed + `f32` vertical speed |
//! | `SMSG_SPLINE_SET_RUN_SPEED` `0x2FE` | packed guid + `f32` speed |
//! | `SMSG_SPLINE_SET_RUN_BACK_SPEED` `0x2FF` | packed guid + `f32` speed |
//! | `SMSG_SPLINE_SET_SWIM_SPEED` `0x300` | packed guid + `f32` speed |
//! | `SMSG_SPLINE_SET_WALK_SPEED` `0x301` | packed guid + `f32` speed |
//! | `SMSG_SPLINE_MOVE_SET_RUN_MODE` `0x30D` | packed guid |
//! | `SMSG_SPLINE_MOVE_SET_WALK_MODE` `0x30E` | packed guid |
//! | `SMSG_SPLINE_MOVE_UNROOT` `0x304` | packed guid |
//! | `SMSG_SPLINE_MOVE_ROOT` `0x31A` | packed guid |
//! | `MSG_MOVE_TELEPORT_ACK` `0xC7` | packed mover + `u32` counter + the mover's `MovementInfo` |
//! | `MSG_MOVE_TELEPORT` `0xC5` | packed mover + the mover's `MovementInfo` (to onlookers) |
//! | `MSG_MOVE_HEARTBEAT` `0xEE` | packed mover + the mover's `MovementInfo` (a server-moved unit) |
//!
//! ## The root pair is split two ways, and both splits matter
//!
//! `Unit::SetRoot` picks by *who drives the unit*, not by what is being rooted: a client-controlled
//! unit's own session gets `SMSG_FORCE_MOVE_ROOT` with a move counter, and a server-driven one is
//! broadcast to onlookers as `SMSG_SPLINE_MOVE_ROOT` with no counter at all. Never both — the arms
//! `return` past each other. Then the opcode numbers themselves are split: `SMSG_SPLINE_MOVE_UNROOT`
//! is `0x304` but `SMSG_SPLINE_MOVE_ROOT` is `0x31A`, 22 apart, unlike every other pair in this
//! module.
//!
//! ## The guid is packed, not the gtker crate's fixed 8 bytes
//!
//! `wow_world_messages`' `SMSG_FORCE_MOVE_ROOT`/`SMSG_FORCE_MOVE_UNROOT` model a fixed-width
//! `Guid` (`smsg_force_move_root.wowm`: `Guid guid; u32 counter;`, `body_size != 12`) and its
//! writer emits the raw 8-byte value unconditionally. The reference builds these bodies from
//! `const PackedGuid& guid = GetPackGUID();` and sizes the packet `guid.size() + 4` — a variable
//! length, almost always shorter than 8 bytes for a live guid. Every `SMSG_FORCE_MOVE_ROOT` /
//! `SMSG_FORCE_MOVE_UNROOT` this port sent through the typed struct carried the wrong body: a
//! fixed-width guid the 1.12 client's packed-guid reader was never going to agree with.
//!
//! `SMSG_MOVE_KNOCK_BACK` and the run/swim speed pair already modelled a `PackedGuid` correctly in
//! the typed crate (or were already hand-assembled); only the root pair had this shape wrong.
//!
//! upstream: classic/src/game/Entities/Unit.cpp `Unit::SendMoveRoot` (:759-779) — `data << guid;`
//! where `guid` is the `PackedGuid`, not `Guid`.
//!
//! ## The move counter
//!
//! Every packet here except the two spline broadcasts carries `WorldSession::GetOrderCounter()`,
//! read before the send and incremented after (`Unit::SetSpeedRate`, `Unit::SendMoveRoot`,
//! `WorldSession::SendKnockBack`). The client treats a repeated counter as a stale retransmit of an
//! order already carried out and drops it — see [`crate`]'s callers for the
//! `MotionState::next_move_order` sequencing this module does not own.
//!
//! upstream: classic/src/game/Entities/Unit.cpp `Unit::SetSpeedRate` (:8503-8524),
//! `Unit::SendMoveRoot` (:759-779); classic/src/game/MotionGenerators/MovementHandler.cpp
//! `WorldSession::SendKnockBack` (:567-582).

use crate::ServerOpcode;
use crate::opcodes::{
    MSG_MOVE_HEARTBEAT, MSG_MOVE_TELEPORT, MSG_MOVE_TELEPORT_ACK, SMSG_FORCE_MOVE_ROOT,
    SMSG_FORCE_MOVE_UNROOT, SMSG_FORCE_RUN_BACK_SPEED_CHANGE, SMSG_FORCE_RUN_SPEED_CHANGE,
    SMSG_FORCE_SWIM_SPEED_CHANGE, SMSG_FORCE_WALK_SPEED_CHANGE, SMSG_MOVE_KNOCK_BACK,
    SMSG_SPLINE_MOVE_ROOT, SMSG_SPLINE_MOVE_SET_RUN_MODE, SMSG_SPLINE_MOVE_SET_WALK_MODE,
    SMSG_SPLINE_MOVE_UNROOT, SMSG_SPLINE_SET_RUN_BACK_SPEED, SMSG_SPLINE_SET_RUN_SPEED,
    SMSG_SPLINE_SET_SWIM_SPEED, SMSG_SPLINE_SET_WALK_SPEED,
};
use crate::{MovementInfo, Vector3d, write_packed_guid};

/// Builds a `SMSG_FORCE_MOVE_ROOT` body: packed guid + move counter. upstream:
/// `Unit::SendMoveRoot`'s `state == true` arm.
#[must_use]
pub fn force_move_root(guid: u64, counter: u32) -> (ServerOpcode, Vec<u8>) {
    (SMSG_FORCE_MOVE_ROOT, packed_guid_and_counter(guid, counter))
}

/// Builds a `SMSG_FORCE_MOVE_UNROOT` body: packed guid + move counter. upstream:
/// `Unit::SendMoveRoot`'s `state == false` arm.
#[must_use]
pub fn force_move_unroot(guid: u64, counter: u32) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_FORCE_MOVE_UNROOT,
        packed_guid_and_counter(guid, counter),
    )
}

/// Builds a `SMSG_SPLINE_MOVE_ROOT` body: the packed guid, nothing else. The broadcast a
/// server-driven unit's onlookers get, where the controlling client would have got
/// [`force_move_root`] and its counter.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetRoot` (:763-766) —
/// `WorldPacket data(state ? SMSG_SPLINE_MOVE_ROOT : SMSG_SPLINE_MOVE_UNROOT, guid.size());
/// data << guid;`
#[must_use]
pub fn spline_move_root(guid: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_SPLINE_MOVE_ROOT, packed_guid_only(guid))
}

/// Builds a `SMSG_SPLINE_MOVE_UNROOT` body: the packed guid, nothing else. Note the opcode is
/// `0x304`, 22 below its `ROOT` partner rather than adjacent to it.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetRoot` (:763-766).
#[must_use]
pub fn spline_move_unroot(guid: u64) -> (ServerOpcode, Vec<u8>) {
    (SMSG_SPLINE_MOVE_UNROOT, packed_guid_only(guid))
}

/// A packed guid and nothing after it — every spline broadcast in this module.
pub(crate) fn packed_guid_only(guid: u64) -> Vec<u8> {
    let mut body = Vec::with_capacity(9);
    write_packed_guid(guid, &mut body);
    body
}

fn packed_guid_and_counter(guid: u64, counter: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(13);
    write_packed_guid(guid, &mut body);
    body.extend_from_slice(&counter.to_le_bytes());
    body
}

/// Builds the `SMSG_MOVE_KNOCK_BACK` body: packed guid + move counter + launch direction
/// (`cos`/`sin`) + horizontal speed + vertical speed. The vertical speed is negated here, matching
/// the reference's own `data << float(-verticalSpeed)` — callers pass the *upward* speed and this
/// function does the sign flip, not the caller.
///
/// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
/// `WorldSession::SendKnockBack` (:567-582).
#[must_use]
pub fn move_knock_back(
    guid: u64,
    counter: u32,
    v_cos: f32,
    v_sin: f32,
    horizontal_speed: f32,
    vertical_speed_up: f32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(29);
    write_packed_guid(guid, &mut body);
    body.extend_from_slice(&counter.to_le_bytes());
    body.extend_from_slice(&v_cos.to_le_bytes());
    body.extend_from_slice(&v_sin.to_le_bytes());
    body.extend_from_slice(&horizontal_speed.to_le_bytes());
    body.extend_from_slice(&(-vertical_speed_up).to_le_bytes());
    (SMSG_MOVE_KNOCK_BACK, body)
}

/// Builds a forced speed-change body shared by the run and swim variants: packed guid + move
/// counter + the new speed in yd/s. upstream: `Unit::SetSpeedRate`'s `forced && IsClientControlled()`
/// arm (:8503-8520).
fn force_speed_change(
    opcode: ServerOpcode,
    guid: u64,
    counter: u32,
    speed: f32,
) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(17);
    write_packed_guid(guid, &mut body);
    body.extend_from_slice(&counter.to_le_bytes());
    body.extend_from_slice(&speed.to_le_bytes());
    (opcode, body)
}

/// `SMSG_FORCE_RUN_SPEED_CHANGE` — the controlling client's forced run-speed change.
#[must_use]
pub fn force_run_speed_change(guid: u64, counter: u32, speed: f32) -> (ServerOpcode, Vec<u8>) {
    force_speed_change(SMSG_FORCE_RUN_SPEED_CHANGE, guid, counter, speed)
}

/// `SMSG_FORCE_RUN_BACK_SPEED_CHANGE` — the controlling client's forced backpedal-speed change.
#[must_use]
pub fn force_run_back_speed_change(guid: u64, counter: u32, speed: f32) -> (ServerOpcode, Vec<u8>) {
    force_speed_change(SMSG_FORCE_RUN_BACK_SPEED_CHANGE, guid, counter, speed)
}

/// `SMSG_FORCE_SWIM_SPEED_CHANGE` — the controlling client's forced swim-speed change.
#[must_use]
pub fn force_swim_speed_change(guid: u64, counter: u32, speed: f32) -> (ServerOpcode, Vec<u8>) {
    force_speed_change(SMSG_FORCE_SWIM_SPEED_CHANGE, guid, counter, speed)
}

/// `SMSG_FORCE_WALK_SPEED_CHANGE` — the controlling client's forced walk-speed change.
/// upstream: `Unit::SetSpeedRate` (`SetSpeed2Opc_table[MOVE_WALK][0]`).
#[must_use]
pub fn force_walk_speed_change(guid: u64, counter: u32, speed: f32) -> (ServerOpcode, Vec<u8>) {
    force_speed_change(SMSG_FORCE_WALK_SPEED_CHANGE, guid, counter, speed)
}

/// `SMSG_SPLINE_SET_WALK_SPEED` — everyone else's view of a walk-speed change.
/// upstream: `Unit::SetSpeedRate` (`SetSpeed2Opc_table[MOVE_WALK][1]`).
#[must_use]
pub fn spline_set_walk_speed(guid: u64, speed: f32) -> (ServerOpcode, Vec<u8>) {
    spline_speed(SMSG_SPLINE_SET_WALK_SPEED, guid, speed)
}

/// `SMSG_SPLINE_MOVE_SET_WALK_MODE` (`walk`) or `SMSG_SPLINE_MOVE_SET_RUN_MODE`: a server-driven
/// unit's walk flag flipped, the packed guid alone.
///
/// upstream: classic/src/game/Entities/Creature.cpp `Creature::SetWalk` (:2800-2802) —
/// `WorldPacket data(enable ? SMSG_SPLINE_MOVE_SET_WALK_MODE : SMSG_SPLINE_MOVE_SET_RUN_MODE, 9);
/// data << GetPackGUID();`
#[must_use]
pub fn spline_move_set_walk_mode(guid: u64, walk: bool) -> (ServerOpcode, Vec<u8>) {
    let opcode = if walk {
        SMSG_SPLINE_MOVE_SET_WALK_MODE
    } else {
        SMSG_SPLINE_MOVE_SET_RUN_MODE
    };
    (opcode, packed_guid_only(guid))
}

/// A spline speed-change body shared by the run and swim broadcasts: packed guid + the new speed
/// in yd/s, no counter. upstream: `Unit::SetSpeedRate`'s non-forced (broadcast) arm (:8521-8524).
fn spline_speed(opcode: ServerOpcode, guid: u64, speed: f32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(13);
    write_packed_guid(guid, &mut body);
    body.extend_from_slice(&speed.to_le_bytes());
    (opcode, body)
}

/// `SMSG_SPLINE_SET_RUN_SPEED` — everyone else's view of an un-forced run-speed change.
#[must_use]
pub fn spline_set_run_speed(guid: u64, speed: f32) -> (ServerOpcode, Vec<u8>) {
    spline_speed(SMSG_SPLINE_SET_RUN_SPEED, guid, speed)
}

/// `SMSG_SPLINE_SET_RUN_BACK_SPEED` — everyone else's view of an un-forced backpedal-speed change.
#[must_use]
pub fn spline_set_run_back_speed(guid: u64, speed: f32) -> (ServerOpcode, Vec<u8>) {
    spline_speed(SMSG_SPLINE_SET_RUN_BACK_SPEED, guid, speed)
}

/// `SMSG_SPLINE_SET_SWIM_SPEED` — everyone else's view of an un-forced swim-speed change.
#[must_use]
pub fn spline_set_swim_speed(guid: u64, speed: f32) -> (ServerOpcode, Vec<u8>) {
    spline_speed(SMSG_SPLINE_SET_SWIM_SPEED, guid, speed)
}

/// The body of the owning client's same-map teleport order: packed mover guid, the session's
/// order counter, then the mover's CURRENT `MovementInfo` with only its position rewritten.
///
/// `Unit::SendTeleportPacket` copies the whole live `m_movementInfo` and calls `ChangePosition` on
/// the copy, so the acknowledgement preserves the entire `moveFlags` word, the fall time, the swim
/// pitch, the jump block and the transport block. `info` is the caller's stored copy of that
/// struct; passing `MovementInfo::default()` reproduces the freshly-constructed struct a unit that
/// has never sent a movement packet still carries.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendTeleportPacket`
#[must_use]
pub fn teleport_ack(
    mover: u64,
    counter: u32,
    info: &MovementInfo,
    destination: (f32, f32, f32, f32),
) -> (ServerOpcode, Vec<u8>) {
    let (x, y, z, orientation) = destination;
    // `MovementInfo::ChangePosition` rewrites the position and facing and nothing else.
    let relocated = MovementInfo {
        position: Vector3d { x, y, z },
        orientation,
        ..*info
    };
    let mut out = Vec::with_capacity(9 + 4 + 32);
    write_packed_guid(mover, &mut out);
    out.extend_from_slice(&counter.to_le_bytes());
    relocated.write(&mut out);
    (MSG_MOVE_TELEPORT_ACK, out)
}

/// `MSG_MOVE_TELEPORT`: what everyone else who sees a near-teleporting unit is told — the packed
/// mover guid and its live `MovementInfo` with only the position and facing rewritten (no order
/// counter; that is the mover's own `MSG_MOVE_TELEPORT_ACK`).
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendTeleportPacket` (`moveUpdateTeleport`)
#[must_use]
pub fn teleport_observed(
    mover: u64,
    info: &MovementInfo,
    destination: (f32, f32, f32, f32),
) -> (ServerOpcode, Vec<u8>) {
    let (x, y, z, orientation) = destination;
    let relocated = MovementInfo {
        position: Vector3d { x, y, z },
        orientation,
        ..*info
    };
    let mut out = Vec::with_capacity(9 + 32);
    write_packed_guid(mover, &mut out);
    relocated.write(&mut out);
    (MSG_MOVE_TELEPORT, out)
}

/// `MSG_MOVE_HEARTBEAT` as the server sends it for a unit it moved itself: the packed mover guid
/// and its `MovementInfo` as it now stands.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendHeartBeat` (:731-737 —
/// `data << GetPackGUID(); data << m_movementInfo;`)
#[must_use]
pub fn heartbeat(mover: u64, info: &MovementInfo) -> (ServerOpcode, Vec<u8>) {
    let mut out = Vec::with_capacity(9 + 32);
    write_packed_guid(mover, &mut out);
    info.write(&mut out);
    (MSG_MOVE_HEARTBEAT, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MSG_MOVE_TELEPORT_ACK`, byte-for-byte: packed mover guid, the order counter, then the
    /// mover's LIVE `MovementInfo` with only the position rewritten. `Unit::SendTeleportPacket`
    /// copies `m_movementInfo` wholesale (`MovementInfo teleportMovementInfo = m_movementInfo;`)
    /// and calls `ChangePosition` on the copy, so the swim flag, the swim pitch and the fall time
    /// all survive the teleport — building a fresh struct would tell the client the unit is doing
    /// none of those.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::SendTeleportPacket`
    #[test]
    fn the_teleport_ack_preserves_the_whole_movement_state_and_rewrites_only_the_position() {
        use crate::{raw_movement_flags, read_movement_info};
        /// `MOVEFLAG_SWIMMING`. upstream: classic/src/game/Entities/Object.h `MovementFlags`.
        const SWIMMING: u32 = 0x0020_0000;

        // Arrange: a swimming, 900 ms-falling mover at (1, 2, 3) facing 0.25.
        const FELL_FOR_MS: u32 = 900;
        let mut body = Vec::new();
        body.extend_from_slice(&SWIMMING.to_le_bytes());
        body.extend_from_slice(&7_u32.to_le_bytes()); // client time
        for v in [1.0_f32, 2.0, 3.0, 0.25] {
            body.extend_from_slice(&v.to_le_bytes());
        }
        body.extend_from_slice(&(-0.5_f32).to_le_bytes()); // swim pitch
        body.extend_from_slice(&FELL_FOR_MS.to_le_bytes());
        let info = read_movement_info(&mut body.as_slice()).expect("parses");

        // Act: teleport it to (10, 20, 30) facing 1.5.
        let (opcode, out) = teleport_ack(0x0000_0000_0000_0042, 3, &info, (10.0, 20.0, 30.0, 1.5));

        // Assert
        let mut want = Vec::new();
        want.extend_from_slice(&[0x01, 0x42]); // packed guid 0x42
        want.extend_from_slice(&3_u32.to_le_bytes()); // order counter
        want.extend_from_slice(&SWIMMING.to_le_bytes()); // the WHOLE moveFlags word survives
        want.extend_from_slice(&7_u32.to_le_bytes()); // and the timestamp
        for v in [10.0_f32, 20.0, 30.0, 1.5] {
            want.extend_from_slice(&v.to_le_bytes()); // only the position changed
        }
        want.extend_from_slice(&(-0.5_f32).to_le_bytes()); // the swim pitch survives
        want.extend_from_slice(&FELL_FOR_MS.to_le_bytes()); // and so does the fall time
        assert_eq!(u16::from(opcode), 0x00C7);
        assert_eq!(out, want);
        assert_eq!(
            raw_movement_flags(&body),
            SWIMMING,
            "the leading moveFlags word is readable back off the wire bytes"
        );
    }

    /// A guid whose low byte alone is set, packing to a 2-byte form (`0b0000_0001` mask + one
    /// payload byte) — the shape the fixed 8-byte gtker model could never produce.
    const GUID: u64 = 0x42;
    const PACKED_GUID: [u8; 2] = [0b0000_0001, 0x42];

    #[test]
    fn force_move_root_is_the_packed_guid_then_the_counter() {
        let (opcode, body) = force_move_root(GUID, 7);
        assert_eq!(opcode, SMSG_FORCE_MOVE_ROOT);
        let mut want = PACKED_GUID.to_vec();
        want.extend_from_slice(&7u32.to_le_bytes());
        assert_eq!(body, want, "not the fixed 8-byte guid gtker would write");
    }

    /// The spline root pair is the guid alone: no counter, because nothing acks a broadcast.
    ///
    /// Expected bytes written from `Unit::SetRoot` (:763-766) directly, not from this module's
    /// own builder.
    #[test]
    fn the_spline_root_pair_is_the_packed_guid_alone() {
        let (root_opcode, root) = spline_move_root(GUID);
        let (unroot_opcode, unroot) = spline_move_unroot(GUID);

        assert_eq!(root_opcode, SMSG_SPLINE_MOVE_ROOT);
        assert_eq!(unroot_opcode, SMSG_SPLINE_MOVE_UNROOT);
        assert_eq!(root, PACKED_GUID.to_vec(), "no counter rides the broadcast");
        assert_eq!(unroot, PACKED_GUID.to_vec());
        assert_ne!(
            root_opcode, unroot_opcode,
            "0x31A and 0x304 — the one pair in this module that is not adjacent",
        );
    }

    /// The backpedal speed pair, which `world.rs` used to hand-assemble.
    #[test]
    fn the_run_back_speed_pair_differs_only_by_the_counter() {
        let (forced_opcode, forced) = force_run_back_speed_change(GUID, 5, 2.5);
        let (spline_opcode, spline) = spline_set_run_back_speed(GUID, 2.5);

        assert_eq!(forced_opcode, SMSG_FORCE_RUN_BACK_SPEED_CHANGE);
        assert_eq!(spline_opcode, SMSG_SPLINE_SET_RUN_BACK_SPEED);

        let mut want_forced = PACKED_GUID.to_vec();
        want_forced.extend_from_slice(&5u32.to_le_bytes());
        want_forced.extend_from_slice(&2.5f32.to_le_bytes());
        assert_eq!(forced, want_forced);

        let mut want_spline = PACKED_GUID.to_vec();
        want_spline.extend_from_slice(&2.5f32.to_le_bytes());
        assert_eq!(spline, want_spline, "the broadcast carries no counter");
    }

    #[test]
    fn force_move_unroot_is_the_packed_guid_then_the_counter() {
        let (opcode, body) = force_move_unroot(GUID, 9);
        assert_eq!(opcode, SMSG_FORCE_MOVE_UNROOT);
        let mut want = PACKED_GUID.to_vec();
        want.extend_from_slice(&9u32.to_le_bytes());
        assert_eq!(body, want);
    }

    #[test]
    fn move_knock_back_negates_the_vertical_speed() {
        let (opcode, body) = move_knock_back(GUID, 3, 1.0, 0.0, 5.0, 12.0);
        assert_eq!(opcode, SMSG_MOVE_KNOCK_BACK);
        let mut want = PACKED_GUID.to_vec();
        want.extend_from_slice(&3u32.to_le_bytes());
        want.extend_from_slice(&1.0f32.to_le_bytes());
        want.extend_from_slice(&0.0f32.to_le_bytes());
        want.extend_from_slice(&5.0f32.to_le_bytes());
        want.extend_from_slice(&(-12.0f32).to_le_bytes());
        assert_eq!(
            body, want,
            "the caller's upward speed must come out negated"
        );
    }

    #[test]
    fn force_run_and_swim_speed_change_carry_the_counter() {
        let (run_opcode, run_body) = force_run_speed_change(GUID, 11, 7.0);
        assert_eq!(run_opcode, SMSG_FORCE_RUN_SPEED_CHANGE);
        let mut want = PACKED_GUID.to_vec();
        want.extend_from_slice(&11u32.to_le_bytes());
        want.extend_from_slice(&7.0f32.to_le_bytes());
        assert_eq!(run_body, want);

        let (swim_opcode, swim_body) = force_swim_speed_change(GUID, 12, 4.5);
        assert_eq!(swim_opcode, SMSG_FORCE_SWIM_SPEED_CHANGE);
        let mut want = PACKED_GUID.to_vec();
        want.extend_from_slice(&12u32.to_le_bytes());
        want.extend_from_slice(&4.5f32.to_le_bytes());
        assert_eq!(swim_body, want);
    }

    #[test]
    fn spline_set_run_and_swim_speed_carry_no_counter() {
        let (run_opcode, run_body) = spline_set_run_speed(GUID, 7.0);
        assert_eq!(run_opcode, SMSG_SPLINE_SET_RUN_SPEED);
        let mut want = PACKED_GUID.to_vec();
        want.extend_from_slice(&7.0f32.to_le_bytes());
        assert_eq!(run_body, want, "no move counter on the broadcast form");

        let (swim_opcode, swim_body) = spline_set_swim_speed(GUID, 4.5);
        assert_eq!(swim_opcode, SMSG_SPLINE_SET_SWIM_SPEED);
        let mut want = PACKED_GUID.to_vec();
        want.extend_from_slice(&4.5f32.to_le_bytes());
        assert_eq!(swim_body, want);
    }
}
