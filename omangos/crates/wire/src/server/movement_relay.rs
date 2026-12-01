//! The movement frames the server echoes back to onlookers.
//!
//! These are the `MSG_` opcodes in the literal sense: the same number travels both ways. A client
//! sends `MSG_MOVE_START_FORWARD`, the server validates it, and sends `MSG_MOVE_START_FORWARD`
//! back out to everyone who can see the mover — the mover's packed guid, then the same
//! `MovementInfo`.
//!
//! | opcode | body |
//! |---|---|
//! | `MSG_MOVE_START_FORWARD` `0xB5` … `MSG_MOVE_SET_WALK_MODE` `0xC3` | packed mover + `MovementInfo` |
//! | `MSG_MOVE_FALL_LAND` `0xC9`, `MSG_MOVE_START_SWIM` `0xCA`, `MSG_MOVE_STOP_SWIM` `0xCB` | packed mover + `MovementInfo` |
//! | `MSG_MOVE_SET_FACING` `0xDA`, `MSG_MOVE_SET_PITCH` `0xDB` | packed mover + `MovementInfo` |
//! | `MSG_MOVE_HEARTBEAT` `0xEE` | packed mover + `MovementInfo` |
//! | `MSG_MOVE_SET_RUN_SPEED` `0xCD` | packed mover + `MovementInfo` + `f32` new speed |
//! | `MSG_MOVE_TIME_SKIPPED` `0x319` | packed mover + `u32` skipped ms |
//!
//! ## The clock-jump relay packs its guid; the inbound opcode does not
//!
//! `HandleMoveTimeSkippedOpcode` reads `recv_data >> guid` — a plain eight bytes — and relays
//! `data << mover->GetPackGUID()`. Same guid, two widths, eight lines apart. And the broadcast is
//! centred on the MOVER (`mover->SendMessageToSetExcept`), which is not the sender when a possess
//! is running.
//!
//! ## The relayed set has holes in it, and they are not accidents
//!
//! `0xB4` is `MSG_MOVE_START_FORWARD`'s predecessor `MSG_MOVE_WORLDPORT_ACK`'s neighbour, `0xBB`
//! is `MSG_MOVE_JUMP`, and `0xC4`–`0xC8` are the `_CHEAT` variants no honest client sends. The
//! relayed run is not one contiguous range, and it deliberately excludes
//! `CMSG_MOVE_FALL_RESET` (`0x2CA`): the reference reads and applies it, then `return`s before
//! the relay with the comment *"CMSG opcode has no handler in client, should not be sent to
//! others"*. Relaying it would send the client an opcode it cannot parse.
//!
//! ## The speed ack relays under its own opcode, and carries the speed
//!
//! `HandleForceSpeedChangeAckOpcodes` does not relay a heartbeat. It looks the acknowledged move
//! type up in `SetSpeed2Opc_table` and broadcasts that row's THIRD entry — for a run ack,
//! `MSG_MOVE_SET_RUN_SPEED` — with the new speed appended after the movement block:
//!
//! ```text
//! const SpeedOpcodePair& speedOpcodes = SetSpeed2Opc_table[move_type];
//! WorldPacket data(speedOpcodes[2], 18);
//! data << guid.WriteAsPacked();
//! data << movementInfo;
//! data << newspeed;
//! ```
//!
//! This port used to relay `MSG_MOVE_HEARTBEAT` here instead, with the trailing speed dropped,
//! because the typed crate models no vanilla `MSG_MOVE_SET_RUN_SPEED`. Observers therefore got a
//! position update that never mentioned the speed change and kept dead-reckoning the unit at its
//! old rate — visible as a stealthed or snared player sliding at the wrong speed until the next
//! full update contradicted them. Owning the opcode table is what makes the faithful relay
//! expressible.
//!
//! Only the RUN row is reachable today: `CMSG_FORCE_RUN_SPEED_CHANGE_ACK` is the one speed ack
//! this port handles. The other five rows of `SetSpeed2Opc_table` get no mapping rather than an
//! unreachable one.
//!
//! upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
//! `WorldSession::HandleMovementOpcodes` (:363-393) and
//! `WorldSession::HandleForceSpeedChangeAckOpcodes` (:395-458);
//! classic/src/game/Entities/Unit.h `SetSpeed2Opc_table` (:407-415).

use crate::ServerOpcode;
use crate::opcodes::MSG_MOVE_TIME_SKIPPED;
use crate::write_packed_guid;

/// `MSG_MOVE_SET_RUN_SPEED` — `SetSpeed2Opc_table[MOVE_RUN][2]`.
/// upstream: classic/src/game/Server/Opcodes.h:243.
pub const MSG_MOVE_SET_RUN_SPEED: ServerOpcode = ServerOpcode::new(0x00CD);

/// `MSG_MOVE_ROOT` — what a `CMSG_FORCE_MOVE_ROOT_ACK` relays. upstream: Opcodes.h:274.
pub const MSG_MOVE_ROOT: ServerOpcode = ServerOpcode::new(0x00EC);

/// `MSG_MOVE_UNROOT` — what a `CMSG_FORCE_MOVE_UNROOT_ACK` relays. upstream: Opcodes.h:275.
pub const MSG_MOVE_UNROOT: ServerOpcode = ServerOpcode::new(0x00ED);

/// `MSG_MOVE_KNOCK_BACK` — what a `CMSG_MOVE_KNOCK_BACK_ACK` relays. upstream: Opcodes.h:279.
pub const MSG_MOVE_KNOCK_BACK: ServerOpcode = ServerOpcode::new(0x00F1);

/// The body of a `MSG_MOVE_KNOCK_BACK` relay after the packed mover guid: the movement block, then
/// the launch the client acknowledged — `cosAngle`, `sinAngle`, `xyspeed`, `zspeed`, in that order
/// — written AGAIN after the block (whose own jump tail carries them only while
/// `MOVEFLAG_JUMPING` is set). A block with no jump tail writes zeros, the values an unread
/// `JumpInfo` holds.
///
/// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
/// `WorldSession::HandleMoveKnockBackAck` (:557-563) — `data << movementInfo; data <<
/// movementInfo.jump.cosAngle; data << movementInfo.jump.sinAngle; data <<
/// movementInfo.jump.xyspeed; data << movementInfo.jump.zspeed;`
#[must_use]
pub fn knock_back_payload(
    movement_bytes: &[u8],
    jump: Option<crate::messages::movement::JumpInfo>,
) -> Vec<u8> {
    let jump = jump.unwrap_or_default();
    let mut payload = Vec::with_capacity(movement_bytes.len() + 16);
    payload.extend_from_slice(movement_bytes);
    for field in [jump.cos_angle, jump.sin_angle, jump.xy_speed, jump.zspeed] {
        payload.extend_from_slice(&field.to_le_bytes());
    }
    payload
}

/// Every opcode `HandleMovementOpcodes` echoes back, in numeric order.
///
/// Held as a table rather than a range because the run is not contiguous — see the module doc.
/// upstream: classic/src/game/Server/Opcodes.h:225-259.
pub const RELAYED: [ServerOpcode; 21] = [
    ServerOpcode::new(0x00B5), // MSG_MOVE_START_FORWARD
    ServerOpcode::new(0x00B6), // MSG_MOVE_START_BACKWARD
    ServerOpcode::new(0x00B7), // MSG_MOVE_STOP
    ServerOpcode::new(0x00B8), // MSG_MOVE_START_STRAFE_LEFT
    ServerOpcode::new(0x00B9), // MSG_MOVE_START_STRAFE_RIGHT
    ServerOpcode::new(0x00BA), // MSG_MOVE_STOP_STRAFE
    ServerOpcode::new(0x00BB), // MSG_MOVE_JUMP
    ServerOpcode::new(0x00BC), // MSG_MOVE_START_TURN_LEFT
    ServerOpcode::new(0x00BD), // MSG_MOVE_START_TURN_RIGHT
    ServerOpcode::new(0x00BE), // MSG_MOVE_STOP_TURN
    ServerOpcode::new(0x00BF), // MSG_MOVE_START_PITCH_UP
    ServerOpcode::new(0x00C0), // MSG_MOVE_START_PITCH_DOWN
    ServerOpcode::new(0x00C1), // MSG_MOVE_STOP_PITCH
    ServerOpcode::new(0x00C2), // MSG_MOVE_SET_RUN_MODE
    ServerOpcode::new(0x00C3), // MSG_MOVE_SET_WALK_MODE
    ServerOpcode::new(0x00C9), // MSG_MOVE_FALL_LAND
    ServerOpcode::new(0x00CA), // MSG_MOVE_START_SWIM
    ServerOpcode::new(0x00CB), // MSG_MOVE_STOP_SWIM
    ServerOpcode::new(0x00DA), // MSG_MOVE_SET_FACING
    ServerOpcode::new(0x00DB), // MSG_MOVE_SET_PITCH
    ServerOpcode::new(0x00EE), // MSG_MOVE_HEARTBEAT
];

/// Whether `opcode` is one the reference relays back to onlookers.
#[must_use]
pub fn is_relayed(opcode: ServerOpcode) -> bool {
    RELAYED.contains(&opcode)
}

/// Builds a movement relay: the MOVER's packed guid, then the client's movement bytes as they
/// stand. Their time word already holds the session-synchronised server time
/// ([`crate::MovementPacket::synchronize_time`]), which is what `MovementInfo::Write` emits, so it is
/// NOT re-stamped here: re-stamping with the arrival clock would replace the client's own packet
/// spacing with network and tick jitter.
///
/// The guid names the mover, not the sender, so a possessed creature's movement reaches observers
/// as the creature moving rather than as its possessor.
///
/// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
/// `WorldSession::HandleMovementOpcodes` (:389-392) — `WorldPacket data(opcode, recv_data.size());
/// data << mover->GetPackGUID(); movementInfo.Write(data);`
#[must_use]
pub fn relay(opcode: ServerOpcode, mover: u64, movement_bytes: &[u8]) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(9 + movement_bytes.len());
    write_packed_guid(mover, &mut body);
    body.extend_from_slice(movement_bytes);
    (opcode, body)
}

/// The payload a speed ack relays: the acknowledged movement block with the new speed appended.
///
/// This is the part of the body that is NOT the guid. The mover's packed guid goes on in [`relay`],
/// which is the only place that knows which unit a session drives — so a speed relay is
/// `relay(MSG_MOVE_SET_RUN_SPEED, mover, speed_change_payload(bytes, speed))`, and the result is
/// byte-for-byte the reference's `guid + movementInfo + newspeed`.
///
/// The trailing `f32` is the whole point: observers read the unit's new rate from it, and a relay
/// that omits it leaves them dead-reckoning at the old one.
///
/// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
/// `WorldSession::HandleForceSpeedChangeAckOpcodes` (:444-449) — `data << guid.WriteAsPacked();
/// data << movementInfo; data << newspeed;`
#[must_use]
pub fn speed_change_payload(movement_bytes: &[u8], new_speed: f32) -> Vec<u8> {
    let mut payload = Vec::with_capacity(movement_bytes.len() + 4);
    payload.extend_from_slice(movement_bytes);
    payload.extend_from_slice(&new_speed.to_le_bytes());
    payload
}

/// `MSG_MOVE_TIME_SKIPPED` — the mover's clock jumped, told to everyone around it but the
/// sender.
///
/// The guid is PACKED here; the inbound `CMSG_MOVE_TIME_SKIPPED` carries a plain eight-byte one.
///
/// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
/// `WorldSession::HandleMoveTimeSkippedOpcode` (:799-801) —
/// `WorldPacket data(MSG_MOVE_TIME_SKIPPED, 16); data << mover->GetPackGUID();
/// data << timeSkipped;`
#[must_use]
pub fn move_time_skipped(mover: u64, skipped_ms: u32) -> (ServerOpcode, Vec<u8>) {
    let mut body = Vec::with_capacity(13);
    write_packed_guid(mover, &mut body);
    body.extend_from_slice(&skipped_ms.to_le_bytes());
    (MSG_MOVE_TIME_SKIPPED, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A guid whose low byte alone is set — packed to a 2-byte form.
    const GUID: u64 = 0x42;
    const PACKED_GUID: [u8; 2] = [0b0000_0001, 0x42];

    /// A minimal movement block: flags, time, position, facing, fall time.
    fn movement_block() -> Vec<u8> {
        let mut block = Vec::new();
        block.extend_from_slice(&0_u32.to_le_bytes()); // moveFlags
        block.extend_from_slice(&0x1111_1111_u32.to_le_bytes()); // the synchronised stime
        block.extend_from_slice(&1.0_f32.to_le_bytes()); // x
        block.extend_from_slice(&2.0_f32.to_le_bytes()); // y
        block.extend_from_slice(&3.0_f32.to_le_bytes()); // z
        block.extend_from_slice(&0.5_f32.to_le_bytes()); // orientation
        block.extend_from_slice(&0_u32.to_le_bytes()); // fallTime
        block
    }

    /// The knock-back relay repeats the acknowledged launch after the movement block, in
    /// `cosAngle, sinAngle, xyspeed, zspeed` order — not the block's own jump-tail order (`zspeed`
    /// first).
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp
    /// `WorldSession::HandleMoveKnockBackAck` (:557-563).
    #[test]
    fn the_knock_back_relay_appends_the_launch_after_the_block() {
        let jump = crate::messages::movement::JumpInfo {
            zspeed: -7.5,
            cos_angle: 0.25,
            sin_angle: 0.75,
            xy_speed: 12.0,
        };
        let body = knock_back_payload(&movement_block(), Some(jump));
        let mut want = movement_block();
        for field in [0.25_f32, 0.75, 12.0, -7.5] {
            want.extend_from_slice(&field.to_le_bytes());
        }
        assert_eq!(body, want);
        assert_eq!(
            knock_back_payload(&movement_block(), None).len(),
            movement_block().len() + 16,
            "an absent jump tail still writes the four floats, as zeros"
        );
    }

    /// The clock-jump relay packs its guid, unlike the inbound opcode that triggers it.
    ///
    /// The reserve is 16 and the body is 6 for this guid — another reserve that is not a size.
    ///
    /// upstream: classic/src/game/MotionGenerators/MovementHandler.cpp (:799-801).
    #[test]
    fn the_clock_jump_relay_packs_its_guid() {
        let (opcode, body) = move_time_skipped(GUID, 1500);
        assert_eq!(u16::from(opcode), 0x0319);
        let mut want = PACKED_GUID.to_vec();
        want.extend_from_slice(&1500_u32.to_le_bytes());
        assert_eq!(body, want);
        assert!(body.len() < 16, "the reserve is not the body size");
    }

    /// The relayed set is exactly the reference's, holes included. Numbers transcribed from
    /// `Opcodes.h` (:225-259), not from this crate's own table.
    ///
    /// The holes are the point: `0xC4`–`0xC8` are `_CHEAT` variants, `0xCC`/`0xCE` are more of
    /// them, and `0x2CA` (`CMSG_MOVE_FALL_RESET`) is read and deliberately NOT relayed — the
    /// reference `return`s before the broadcast because the client has no handler for it.
    #[test]
    fn the_relayed_set_matches_the_reference_holes_and_all() {
        let numbers: Vec<u16> = RELAYED.iter().copied().map(u16::from).collect();
        assert_eq!(
            numbers,
            vec![
                0x00B5, 0x00B6, 0x00B7, 0x00B8, 0x00B9, 0x00BA, 0x00BB, 0x00BC, 0x00BD, 0x00BE,
                0x00BF, 0x00C0, 0x00C1, 0x00C2, 0x00C3, 0x00C9, 0x00CA, 0x00CB, 0x00DA, 0x00DB,
                0x00EE,
            ],
        );
        assert!(
            !is_relayed(ServerOpcode::new(0x02CA)),
            "CMSG_MOVE_FALL_RESET is applied and never echoed",
        );
        for cheat in [0x00C4_u16, 0x00C5, 0x00C6, 0x00C7, 0x00C8, 0x00CC, 0x00CE] {
            assert!(
                !is_relayed(ServerOpcode::new(cheat)),
                "{cheat:#06X} is a _CHEAT variant, not a relay",
            );
        }
        let mut sorted = numbers.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted, numbers, "numeric order, no duplicates");
    }

    /// A relay is the packed guid then the movement block — nothing before, nothing after.
    #[test]
    fn a_relay_is_the_packed_mover_then_the_movement_block() {
        let block = movement_block();
        let (opcode, body) = relay(ServerOpcode::new(0x00B5), GUID, &block);

        assert_eq!(u16::from(opcode), 0x00B5, "the opcode echoes unchanged");
        assert_eq!(body.get(..2), Some(&PACKED_GUID[..]));
        assert_eq!(body.len(), PACKED_GUID.len() + block.len(), "no tail");
        // The block rides through untouched, its (already synchronised) time word included.
        assert_eq!(body.get(2..), Some(&block[..]));
    }

    /// The speed relay is an ordinary relay plus a trailing `f32`, under its own opcode — NOT
    /// `MSG_MOVE_HEARTBEAT`, which is what this port sent before it owned the opcode table.
    ///
    /// upstream: classic/src/game/Entities/Unit.h `SetSpeed2Opc_table[MOVE_RUN][2]` (:410).
    #[test]
    fn the_speed_relay_appends_the_new_speed_under_its_own_opcode() {
        let block = movement_block();
        let (opcode, body) = relay(
            MSG_MOVE_SET_RUN_SPEED,
            GUID,
            &speed_change_payload(&block, 11.2),
        );
        let (_, plain) = relay(MSG_MOVE_SET_RUN_SPEED, GUID, &block);

        assert_eq!(u16::from(opcode), 0x00CD, "Opcodes.h:243");
        assert_ne!(
            u16::from(opcode),
            0x00EE,
            "the heartbeat is what the old workaround sent",
        );
        assert_eq!(body.len(), plain.len() + 4, "exactly one f32 longer");
        assert_eq!(
            body.get(body.len() - 4..),
            Some(&11.2_f32.to_le_bytes()[..]),
            "the new speed is the last field",
        );
    }
}
