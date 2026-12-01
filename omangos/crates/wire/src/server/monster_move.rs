//! `SMSG_MONSTER_MOVE` — every spline shape the server launches.
//!
//! One opcode, five bodies: a flying (Catmull-Rom) path of full vectors, its cyclic variant, a
//! stop, a linear ground path whose interior nodes are packed offsets FROM the destination, and a
//! fall. They share one head — packed mover guid, current position, spline id, the facing type
//! byte, the spline-flags word, the duration — and diverge only after it.
//!
//! Two of these exist because the typed crate could not express them: a flying spline emitted with
//! the linear layout crashed the 1.12 client (field-reported on the Sepulcher–Undercity bat), and
//! the typed linear writer packs interior nodes against the FIRST point rather than the
//! destination, garbling any path of three or more nodes.
//!
//! upstream: `classic/src/game/Movement/packet_builder.cpp`
//! (`PacketBuilder::WriteCommonMonsterMovePart`, `WriteCatmullRomPath`, `WriteLinearPath`,
//! `WriteStopMovement`); `MoveSplineFlag.h`.

use crate::write_packed_guid;
use crate::{
    ServerOpcode,
    opcodes::{SMSG_MONSTER_MOVE, SMSG_MONSTER_MOVE_TRANSPORT},
};

/// A flying (Catmull-Rom) monster move: packed mover guid, the current position, spline
/// id, the normal move type, the spline flags — `FLYING`, with `Runmode` force-ORed like
/// the reference ("client has strange issues without that flag") — the duration, then ALL
/// remaining waypoints as FULL vectors. The typed crate's writer can only emit the linear
/// first-full-then-packed-offsets layout, which a flying spline never uses: sending that
/// crashed the 1.12 client (field-reported on the Sepulcher–Undercity bat).
///
/// `points` excludes the current position (it rides in the packet head).
///
/// upstream: `Movement/packet_builder.cpp` (`WriteCommonMonsterMovePart` +
/// `WriteCatmullRomPath`); `MoveSplineFlag.h` (`Flying` 0x200, `Runmode` 0x100).
#[must_use]
pub fn flying_body(
    mover: u64,
    start: (f32, f32, f32),
    spline_id: u32,
    duration_ms: u32,
    points: &[(f32, f32, f32)],
) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_MONSTER_MOVE,
        flying_body_flagged(mover, start, spline_id, duration_ms, points, 0),
    )
}

/// `MoveSplineFlag::Cyclic` — the client flies the spline round and round instead of stopping at
/// its end. upstream: `MoveSplineFlag.h` (`Cyclic` 0x100000).
pub const SPLINEFLAG_CYCLIC: u32 = 0x0010_0000;
/// `MoveSplineFlag::Enter_Cycle` — "erases first spline vertex after first cycle done": the spline's
/// leading point is where the unit joined the ring from, and must not be revisited on later laps.
/// `MoveSplineInit::Launch` sets it on EVERY cyclic launch (`args.flags.enter_cycle =
/// args.flags.cyclic`). upstream: `MoveSplineFlag.h` (`Enter_Cycle` 0x200000).
pub const SPLINEFLAG_ENTER_CYCLE: u32 = 0x0020_0000;
/// `MoveSplineFlag::Falling` — the client drives the spline's elevation off its own free-fall curve
/// rather than interpolating z. upstream: `MoveSplineFlag.h` (`Falling` 0x2).
pub const SPLINEFLAG_FALLING: u32 = 0x0000_0002;

/// A CYCLIC flying monster move: byte-for-byte the [`flying_body`] layout with
/// `Cyclic | Enter_Cycle` added to the flags word — a `PATH_MOTION_TYPE` flyer's whole ring in one
/// packet, which the client then loops forever.
///
/// The BODY is deliberately identical to the non-cyclic one. `WriteCatmullRomCyclicPath` writes
/// `getPointCount() - 4` points from `getPoint(2)` where `WriteCatmullRomPath` writes
/// `getPointCount() - 3`, and the cyclic point array is exactly one longer (it carries two trailing
/// virtual points instead of one) — so both emit the same `controls.len() - 1` full vectors starting
/// at the second control. The difference is entirely in the flags.
///
/// `points` excludes the current position (it rides in the packet head), exactly as for the
/// non-cyclic form.
///
/// upstream: `Movement/packet_builder.cpp` (`WriteCommonMonsterMovePart` +
/// `WriteCatmullRomCyclicPath`); `MoveSplineFlag.h` (`Cyclic`, `Enter_Cycle`).
#[must_use]
pub fn flying_cyclic_body(
    mover: u64,
    start: (f32, f32, f32),
    spline_id: u32,
    duration_ms: u32,
    points: &[(f32, f32, f32)],
) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_MONSTER_MOVE,
        flying_body_flagged(
            mover,
            start,
            spline_id,
            duration_ms,
            points,
            SPLINEFLAG_CYCLIC | SPLINEFLAG_ENTER_CYCLE,
        ),
    )
}

/// The shared flying-monster-move writer; `extra_flags` is OR-ed into the `Flying | Runmode` word.
fn flying_body_flagged(
    mover: u64,
    start: (f32, f32, f32),
    spline_id: u32,
    duration_ms: u32,
    points: &[(f32, f32, f32)],
    extra_flags: u32,
) -> Vec<u8> {
    const FLYING: u32 = 0x200;
    const RUNMODE: u32 = 0x100;
    let mut out = Vec::with_capacity(36 + points.len() * 12);
    write_packed_guid(mover, &mut out);
    for v in [start.0, start.1, start.2] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&spline_id.to_le_bytes());
    out.push(0); // MonsterMoveNormal
    out.extend_from_slice(&(FLYING | RUNMODE | extra_flags).to_le_bytes());
    out.extend_from_slice(&duration_ms.to_le_bytes());
    out.extend_from_slice(
        &u32::try_from(points.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    for &(x, y, z) in points {
        for v in [x, y, z] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

/// Rewrites a monster-move body (any of this module's) for a mover standing on a transport:
/// `SMSG_MONSTER_MOVE_TRANSPORT`, the mover's packed guid, then `transport`'s packed guid, then the
/// rest of the body untouched. The caller has already written the body's points in the transport's
/// local frame. `None` when the body does not start with a well-formed packed guid.
///
/// upstream: classic/src/game/Movement/MoveSplineInit.cpp `MoveSplineInit::Launch` / `Stop`
/// (`data << unit.GetPackGUID(); if (transport) { data.SetOpcode(SMSG_MONSTER_MOVE_TRANSPORT);
/// data << transport->GetPackGUID(); }`)
#[must_use]
pub fn on_transport(body: &[u8], transport: u64) -> Option<(ServerOpcode, Vec<u8>)> {
    let mask = *body.first()?;
    let guid_len = 1 + usize::try_from(mask.count_ones()).ok()?;
    let (mover, rest) = (body.get(..guid_len)?, body.get(guid_len..)?);
    let mut out = Vec::with_capacity(body.len() + 9);
    out.extend_from_slice(mover);
    write_packed_guid(transport, &mut out);
    out.extend_from_slice(rest);
    Some((SMSG_MONSTER_MOVE_TRANSPORT, out))
}

/// A monster-move STOP: packed mover guid, the halt position, spline id, then the stop
/// move type — and nothing after it; the client stops parsing at the type byte. The typed
/// crate appends spline flags/duration/points even for its `Stop` variant, which the
/// reference never sends. Halts a mid-spline mover in place (a creature dying mid-chase
/// would otherwise glide its corpse to the spline's end).
///
/// upstream: `classic/src/game/Movement/MoveSplineInit.cpp` [`MoveSplineInit::Stop`] — the
/// `SMSG_MONSTER_MOVE` it hand-assembles is `packGUID, real_position.{x,y,z}, splineId,
/// uint8(MonsterMoveStop)` and stops there; `MonsterMoveStop` = 1 (`Movement/MoveSpline.h`
/// [`MonsterMoveType`]). Note this body is written inline by `Stop`, *not* by `PacketBuilder` —
/// `packet_builder.cpp` has no stop writer at all.
#[must_use]
pub fn stop_body(mover: u64, at: (f32, f32, f32), spline_id: u32) -> (ServerOpcode, Vec<u8>) {
    let mut out = Vec::with_capacity(25);
    write_packed_guid(mover, &mut out);
    for v in [at.0, at.1, at.2] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&spline_id.to_le_bytes());
    out.push(1); // MonsterMoveStop
    (SMSG_MONSTER_MOVE, out)
}

/// The arrival-facing a monster-move head carries: it selects the `MonsterMoveType` byte written
/// after the spline id and the payload that follows it. upstream: the `switch (splineflags &
/// Mask_Final_Facing)` of `PacketBuilder::WriteCommonMonsterMovePart` — `MonsterMoveNormal` (0, no
/// payload), `MonsterMoveFacingSpot` (2, a `Vector3`), `MonsterMoveFacingTarget` (3, a raw `uint64`
/// guid), `MonsterMoveFacingAngle` (4, a `float`). The `Final_*` flag bits themselves are stripped
/// from the spline-flags word (`& ~Mask_No_Monster_Move`), so only the type byte + payload carry
/// the facing; the builders below never set a `Final_*` bit in their flags.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MonsterMoveFacing {
    /// No arrival facing — `MonsterMoveNormal`. The client holds the spline's travel tangent.
    None,
    /// Face a world spot — `MonsterMoveFacingSpot` + the `(x, y, z)` point.
    Spot(f32, f32, f32),
    /// Face a unit — `MonsterMoveFacingTarget` + the raw `uint64` guid.
    Target(u64),
    /// Face a fixed angle — `MonsterMoveFacingAngle` + the radians.
    Angle(f32),
}

/// Writes the `MonsterMoveType` byte + its facing payload, exactly as the `Mask_Final_Facing` switch
/// in `WriteCommonMonsterMovePart` does. upstream: `Movement/packet_builder.cpp`.
fn write_monster_move_facing(facing: MonsterMoveFacing, out: &mut Vec<u8>) {
    match facing {
        MonsterMoveFacing::None => out.push(0), // MonsterMoveNormal
        MonsterMoveFacing::Spot(x, y, z) => {
            out.push(2); // MonsterMoveFacingSpot
            for v in [x, y, z] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        MonsterMoveFacing::Target(guid) => {
            out.push(3); // MonsterMoveFacingTarget
            out.extend_from_slice(&guid.to_le_bytes());
        }
        MonsterMoveFacing::Angle(angle) => {
            out.push(4); // MonsterMoveFacingAngle
            out.extend_from_slice(&angle.to_le_bytes());
        }
    }
}

/// Packs one waypoint offset into a u32 the way `ByteBuffer::appendPackXYZ` does: x and y in
/// 11 bits, z in 10 bits, each quantised at the 0.25 yard step. The `as i32` cast truncates
/// toward zero, matching the C `(int)` cast. Bit-identical to the typed crate's
/// `vector3d_to_packed`.
///
/// upstream: `ByteBuffer.h` (`ByteBuffer::appendPackXYZ`).
fn append_pack_xyz(x: f32, y: f32, z: f32) -> u32 {
    // The `(int)` truncation toward zero and the i32→u32 bit reinterpret are exactly the C
    // semantics this mirrors — both casts are intentional, not lossy bugs.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        let packed = ((x / 0.25) as i32 & 0x7FF)
            | (((y / 0.25) as i32 & 0x7FF) << 11)
            | (((z / 0.25) as i32 & 0x3FF) << 22);
        packed as u32
    }
}

/// A linear (multi-point ground) monster move: packed mover guid, the current position, spline
/// id, the normal move type, the spline flags (`Runmode` force-ORed like the reference), the
/// duration, then the linear path body — count, the FULL destination vector, and each interior
/// waypoint as a packed offset FROM the destination. The 1.12 client reconstructs every interior
/// node as `destination - unpack(packed)`, so the destination (not the first point) is the
/// reference: the typed crate's writer instead emits the first point full and packs later points
/// as raw world coordinates, which garbles any path of three or more nodes.
///
/// `path[0]` is the current position (rides in the head); `path[1..]` is the route, with the last
/// entry the destination. Requires `path.len() >= 2`. An interior offset shorter than 0.5 yd² is
/// dropped, mirroring the client-freeze guard in `WriteLinearPath`. `facing` selects the arrival
/// facing the head carries ([`MonsterMoveFacing::None`] for the default travel-tangent arrival).
///
/// upstream: `Movement/packet_builder.cpp` (`WriteCommonMonsterMovePart` + `WriteLinearPath`);
/// `MoveSplineFlag.h` (`Runmode` 0x100).
///
/// # Panics
/// Panics if `path` has fewer than two points (a move needs a current position and a destination).
#[must_use]
pub fn linear_body(
    mover: u64,
    spline_id: u32,
    duration_ms: u32,
    path: &[(f32, f32, f32)],
    facing: MonsterMoveFacing,
) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_MONSTER_MOVE,
        linear_body_flagged(mover, spline_id, duration_ms, path, facing, 0),
    )
}

/// A FALLING monster move: the [`linear_body`] layout with [`SPLINEFLAG_FALLING`]
/// added, so the client drives the drop off its own free-fall curve (accelerating to terminal
/// velocity) instead of interpolating z linearly over the duration. `duration_ms` must therefore be
/// the free-fall time for the elevation, not `distance / speed`, or the server's landing instant and
/// the client's will not agree.
///
/// `path` is `[start, ground]` — a fall has no interior nodes.
///
/// upstream: `MotionMaster::MoveFall` (`init.MoveTo(x, y, tz); init.SetFall()`) +
/// `Movement/packet_builder.cpp` (`WriteCommonMonsterMovePart` + `WriteLinearPath`).
///
/// # Panics
/// Panics if `path` has fewer than two points.
#[must_use]
pub fn fall_body(
    mover: u64,
    spline_id: u32,
    duration_ms: u32,
    path: &[(f32, f32, f32)],
) -> (ServerOpcode, Vec<u8>) {
    (
        SMSG_MONSTER_MOVE,
        linear_body_flagged(
            mover,
            spline_id,
            duration_ms,
            path,
            MonsterMoveFacing::None,
            SPLINEFLAG_FALLING,
        ),
    )
}

/// The shared linear-monster-move writer; `extra_flags` is OR-ed into the forced `Runmode` word.
fn linear_body_flagged(
    mover: u64,
    spline_id: u32,
    duration_ms: u32,
    path: &[(f32, f32, f32)],
    facing: MonsterMoveFacing,
    extra_flags: u32,
) -> Vec<u8> {
    const RUN_MODE: u32 = 0x100;
    let (&start, rest) = path
        .split_first()
        .expect("a linear monster move needs the current position plus at least one destination");
    let (&destination, interior) = rest
        .split_last()
        .expect("a linear monster move needs at least one destination after the current position");

    // Interior points only — the current position is in the head, the destination is full.
    let mut offsets = Vec::with_capacity(interior.len());
    for &(x, y, z) in interior {
        let (ox, oy, oz) = (destination.0 - x, destination.1 - y, destination.2 - z);
        if ox * ox + oy * oy + oz * oz < 0.5 {
            continue; // client-freeze guard: skip near-zero offsets
        }
        offsets.push(append_pack_xyz(ox, oy, oz));
    }
    let count = 1 + u32::try_from(offsets.len()).unwrap_or(u32::MAX - 1);

    let mut out = Vec::with_capacity(36 + offsets.len() * 4);
    write_packed_guid(mover, &mut out);
    for v in [start.0, start.1, start.2] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&spline_id.to_le_bytes());
    write_monster_move_facing(facing, &mut out);
    out.extend_from_slice(&(RUN_MODE | extra_flags).to_le_bytes());
    out.extend_from_slice(&duration_ms.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    for v in [destination.0, destination.1, destination.2] {
        out.extend_from_slice(&v.to_le_bytes()); // FULL destination vector
    }
    for packed in offsets {
        out.extend_from_slice(&packed.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        MonsterMoveFacing, SMSG_MONSTER_MOVE, SMSG_MONSTER_MOVE_TRANSPORT, SPLINEFLAG_CYCLIC,
        SPLINEFLAG_ENTER_CYCLE, fall_body, flying_body, flying_cyclic_body, linear_body,
        on_transport, stop_body,
    };

    /// `SMSG_MONSTER_MOVE_TRANSPORT` is the `SMSG_MONSTER_MOVE` body with the transport's packed
    /// guid written straight after the mover's — written out here by hand from the reference.
    /// upstream: classic/src/game/Movement/MoveSplineInit.cpp `MoveSplineInit::Stop`
    #[test]
    fn a_transport_move_puts_the_transport_guid_after_the_mover() {
        let (_, plain) = stop_body(0x0000_0000_0000_0042, (1.0, 2.0, 3.0), 9);
        let (opcode, body) =
            on_transport(&plain, 0x1FC0_0000_0000_0010).expect("a well-formed body");
        assert_eq!(opcode, SMSG_MONSTER_MOVE_TRANSPORT);
        assert_eq!(opcode.get(), 0x02AE);
        let mut want = vec![0b0000_0001, 0x42]; // the mover
        want.extend_from_slice(&[0b1100_0001, 0x10, 0xC0, 0x1F]); // the transport
        for v in [1.0_f32, 2.0, 3.0] {
            want.extend_from_slice(&v.to_le_bytes());
        }
        want.extend_from_slice(&9_u32.to_le_bytes());
        want.push(1); // MonsterMoveStop
        assert_eq!(body, want);
        assert_eq!(on_transport(&[], 1), None, "no packed guid to split");
    }

    /// upstream: `WriteCommonMonsterMovePart` + `WriteCatmullRomPath` — a flying spline
    /// carries FULL waypoint vectors (never the linear packed-offset layout) and the
    /// flags always include the forced `Runmode` bit.
    #[test]
    fn flying_monster_move_carries_full_vectors() {
        // Arrange / Act: two waypoints after the current position.
        let (opcode, body) = flying_body(
            0x0123,
            (1.0, 2.0, 3.0),
            7,
            5000,
            &[(10.0, 20.0, 30.0), (40.0, 50.0, 60.0)],
        );

        // Assert
        assert_eq!(opcode, SMSG_MONSTER_MOVE);
        let mut expected = vec![0x03, 0x23, 0x01]; // packed mover guid
        for v in [1.0_f32, 2.0, 3.0] {
            expected.extend_from_slice(&v.to_le_bytes()); // current position
        }
        expected.extend_from_slice(&7_u32.to_le_bytes()); // spline id
        expected.push(0); // MonsterMoveNormal
        expected.extend_from_slice(&0x300_u32.to_le_bytes()); // FLYING | forced RUNMODE
        expected.extend_from_slice(&5000_u32.to_le_bytes()); // duration
        expected.extend_from_slice(&2_u32.to_le_bytes()); // waypoint count
        for v in [10.0_f32, 20.0, 30.0, 40.0, 50.0, 60.0] {
            expected.extend_from_slice(&v.to_le_bytes()); // FULL vectors
        }
        assert_eq!(body, expected);
    }

    /// PIN. A cyclic flying spline is the SAME body as an open one — `WriteCatmullRomCyclicPath`
    /// writes `pointCount - 4` points from `getPoint(2)` and the cyclic point array is exactly one
    /// longer than the open one, so both emit `controls.len() - 1` full vectors starting at the
    /// second control. Only the flags word differs: `Cyclic | Enter_Cycle` on top of
    /// `Flying | Runmode`.
    ///
    /// upstream: `Movement/packet_builder.cpp` `WriteCatmullRomCyclicPath` vs `WriteCatmullRomPath`
    /// + `MoveSplineInit::Launch` (`args.flags.enter_cycle = args.flags.cyclic`)
    #[test]
    fn cyclic_flying_monster_move_adds_only_the_cycle_flags() {
        // Arrange / Act
        let points = [(10.0_f32, 20.0_f32, 30.0_f32), (40.0, 50.0, 60.0)];
        let (opcode, cyclic) = flying_cyclic_body(0x0123, (1.0, 2.0, 3.0), 7, 5000, &points);
        let (_, open) = flying_body(0x0123, (1.0, 2.0, 3.0), 7, 5000, &points);

        // Assert
        assert_eq!(opcode, SMSG_MONSTER_MOVE);
        // Assert: the flags word (4 bytes, right after the 1-byte move type at offset 3+12+4) is
        // the only difference. Splitting at that boundary compares head and tail without indexing.
        let flags_at = 3 + 12 + 4 + 1;
        assert_eq!(cyclic.len(), open.len());
        let (cyclic_head, cyclic_rest) = cyclic.split_at(flags_at);
        let (open_head, open_rest) = open.split_at(flags_at);
        assert_eq!(cyclic_head, open_head);
        let (cyclic_flags, cyclic_tail) = cyclic_rest.split_at(4);
        let (_, open_tail) = open_rest.split_at(4);
        assert_eq!(cyclic_tail, open_tail);
        let flags = u32::from_le_bytes(cyclic_flags.try_into().expect("four bytes"));
        assert_eq!(flags, 0x300 | SPLINEFLAG_CYCLIC | SPLINEFLAG_ENTER_CYCLE);
        assert_eq!(flags, 0x0030_0300);
    }

    /// PIN. A fall carries `MoveSplineFlag::Falling` (0x2) on top of the forced `Runmode`, over the
    /// ordinary two-point linear body — that bit is what makes the client run its own free-fall
    /// curve instead of interpolating z linearly across the duration.
    ///
    /// upstream: `MotionMaster::MoveFall` (`init.SetFall()`) + `WriteCommonMonsterMovePart`
    #[test]
    fn fall_monster_move_sets_the_falling_flag() {
        // Arrange / Act: a straight drop from z=100 to z=40.
        let (opcode, body) = fall_body(0x0123, 7, 3000, &[(1.0, 2.0, 100.0), (1.0, 2.0, 40.0)]);

        // Assert
        assert_eq!(opcode, SMSG_MONSTER_MOVE);
        let mut expected = vec![0x03, 0x23, 0x01]; // packed mover guid
        for v in [1.0_f32, 2.0, 100.0] {
            expected.extend_from_slice(&v.to_le_bytes()); // current position
        }
        expected.extend_from_slice(&7_u32.to_le_bytes()); // spline id
        expected.push(0); // MonsterMoveNormal
        expected.extend_from_slice(&0x102_u32.to_le_bytes()); // forced RUNMODE | FALLING
        expected.extend_from_slice(&3000_u32.to_le_bytes()); // duration
        expected.extend_from_slice(&1_u32.to_le_bytes()); // count = 1, no interior points
        for v in [1.0_f32, 2.0, 40.0] {
            expected.extend_from_slice(&v.to_le_bytes()); // FULL destination vector
        }
        assert_eq!(body, expected);
    }

    /// upstream: `WriteCommonMonsterMovePart` + `WriteLinearPath` — the body is `count`, the
    /// FULL destination vector, then each interior waypoint packed as an offset FROM the
    /// destination. A 3-point path with a far interior point emits exactly one packed offset.
    #[test]
    fn linear_monster_move_packs_interior_offsets_from_destination() {
        // Arrange / Act: current pos, one interior point, the destination.
        let (opcode, body) = linear_body(
            0x0123,
            7,
            5000,
            &[(1.0, 2.0, 3.0), (40.0, 50.0, 60.0), (100.0, 60.0, 70.0)],
            MonsterMoveFacing::None,
        );

        // The interior offset is destination - interior = (60, 10, 10), well over 0.5 yd².
        // Packed by hand: x=60/0.25=240=0xF0 in 11 bits, y=10/0.25=40=0x28 in bits 11..22,
        // z=40=0x28 in bits 22..32: (0xF0 & 0x7FF) | ((0x28 & 0x7FF) << 11) | ((0x28 & 0x3FF) << 22).
        let packed: u32 = (0xF0 & 0x7FF) | ((0x28 & 0x7FF) << 11) | ((0x28 & 0x3FF) << 22);
        assert_eq!(packed, 0x0A01_40F0);

        // Assert
        assert_eq!(opcode, SMSG_MONSTER_MOVE);
        let mut expected = vec![0x03, 0x23, 0x01]; // packed mover guid
        for v in [1.0_f32, 2.0, 3.0] {
            expected.extend_from_slice(&v.to_le_bytes()); // current position
        }
        expected.extend_from_slice(&7_u32.to_le_bytes()); // spline id
        expected.push(0); // MonsterMoveNormal
        expected.extend_from_slice(&0x100_u32.to_le_bytes()); // forced RUNMODE, no FLYING
        expected.extend_from_slice(&5000_u32.to_le_bytes()); // duration
        expected.extend_from_slice(&2_u32.to_le_bytes()); // count = 1 + one packed offset
        for v in [100.0_f32, 60.0, 70.0] {
            expected.extend_from_slice(&v.to_le_bytes()); // FULL destination vector
        }
        expected.extend_from_slice(&packed.to_le_bytes()); // the single interior offset
        assert_eq!(body, expected);
    }

    /// upstream: `WriteLinearPath` — an interior offset shorter than 0.5 yd² is dropped (the
    /// client-freeze guard), so a near-destination interior point leaves `count = 1`.
    #[test]
    fn linear_monster_move_drops_tiny_interior_offsets() {
        // Arrange / Act: the interior point sits 0.5 yd from the destination → 0.25 yd² < 0.5.
        let (opcode, body) = linear_body(
            0x0123,
            7,
            5000,
            &[(1.0, 2.0, 3.0), (100.5, 60.0, 70.0), (100.0, 60.0, 70.0)],
            MonsterMoveFacing::None,
        );

        // Assert
        assert_eq!(opcode, SMSG_MONSTER_MOVE);
        // Assert: count is 1 with no packed entries, destination full.
        let mut expected = vec![0x03, 0x23, 0x01];
        for v in [1.0_f32, 2.0, 3.0] {
            expected.extend_from_slice(&v.to_le_bytes());
        }
        expected.extend_from_slice(&7_u32.to_le_bytes());
        expected.push(0);
        expected.extend_from_slice(&0x100_u32.to_le_bytes());
        expected.extend_from_slice(&5000_u32.to_le_bytes());
        expected.extend_from_slice(&1_u32.to_le_bytes()); // count = 1, offset skipped
        for v in [100.0_f32, 60.0, 70.0] {
            expected.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(body, expected);
    }

    /// upstream: `WriteLinearPath` — a 2-point path has no interior points: count is 1, the
    /// destination is the only (full) vector. This is the accidentally-faithful single-leg case.
    #[test]
    fn linear_monster_move_single_leg_has_count_one() {
        // Arrange / Act
        let (opcode, body) = linear_body(
            0x0123,
            7,
            5000,
            &[(1.0, 2.0, 3.0), (100.0, 60.0, 70.0)],
            MonsterMoveFacing::None,
        );

        // Assert
        assert_eq!(opcode, SMSG_MONSTER_MOVE);
        let mut expected = vec![0x03, 0x23, 0x01];
        for v in [1.0_f32, 2.0, 3.0] {
            expected.extend_from_slice(&v.to_le_bytes());
        }
        expected.extend_from_slice(&7_u32.to_le_bytes());
        expected.push(0);
        expected.extend_from_slice(&0x100_u32.to_le_bytes());
        expected.extend_from_slice(&5000_u32.to_le_bytes());
        expected.extend_from_slice(&1_u32.to_le_bytes()); // count = 1, no interior points
        for v in [100.0_f32, 60.0, 70.0] {
            expected.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(body, expected);
    }

    /// upstream: `WriteCommonMonsterMovePart` — the `Mask_Final_Facing` switch writes the
    /// `MonsterMoveType` byte + its payload between the spline id and the flags word; the `Final_*`
    /// bits are NOT mirrored into the flags. A `FacingAngle` arrival writes type 4 + the radians.
    #[test]
    fn linear_monster_move_carries_a_facing_angle() {
        // Arrange / Act
        let (opcode, body) = linear_body(
            0x0123,
            7,
            5000,
            &[(1.0, 2.0, 3.0), (100.0, 60.0, 70.0)],
            MonsterMoveFacing::Angle(1.25),
        );

        // Assert
        assert_eq!(opcode, SMSG_MONSTER_MOVE);
        // Assert: head is identical to the Normal single-leg case except the type byte (4) and the
        // 4-byte angle payload, and the flags stay a bare RUNMODE (no Final_Angle bit).
        let mut expected = vec![0x03, 0x23, 0x01];
        for v in [1.0_f32, 2.0, 3.0] {
            expected.extend_from_slice(&v.to_le_bytes());
        }
        expected.extend_from_slice(&7_u32.to_le_bytes());
        expected.push(4); // MonsterMoveFacingAngle
        expected.extend_from_slice(&1.25_f32.to_le_bytes());
        expected.extend_from_slice(&0x100_u32.to_le_bytes()); // RUNMODE only, no Final_Angle
        expected.extend_from_slice(&5000_u32.to_le_bytes());
        expected.extend_from_slice(&1_u32.to_le_bytes());
        for v in [100.0_f32, 60.0, 70.0] {
            expected.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(body, expected);
    }

    /// upstream: `WriteCommonMonsterMovePart` — `MonsterMoveFacingSpot` writes type 2 + a full
    /// `Vector3` spot to face on arrival.
    #[test]
    fn linear_monster_move_carries_a_facing_spot() {
        let (opcode, body) = linear_body(
            0x0123,
            7,
            5000,
            &[(1.0, 2.0, 3.0), (100.0, 60.0, 70.0)],
            MonsterMoveFacing::Spot(11.0, 22.0, 33.0),
        );
        assert_eq!(opcode, SMSG_MONSTER_MOVE);

        let mut expected = vec![0x03, 0x23, 0x01];
        for v in [1.0_f32, 2.0, 3.0] {
            expected.extend_from_slice(&v.to_le_bytes());
        }
        expected.extend_from_slice(&7_u32.to_le_bytes());
        expected.push(2); // MonsterMoveFacingSpot
        for v in [11.0_f32, 22.0, 33.0] {
            expected.extend_from_slice(&v.to_le_bytes()); // the spot vector
        }
        expected.extend_from_slice(&0x100_u32.to_le_bytes());
        expected.extend_from_slice(&5000_u32.to_le_bytes());
        expected.extend_from_slice(&1_u32.to_le_bytes());
        for v in [100.0_f32, 60.0, 70.0] {
            expected.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(body, expected);
    }

    /// upstream: `WriteCommonMonsterMovePart` — `MonsterMoveFacingTarget` writes type 3 + the raw
    /// `uint64` guid of the unit to face.
    #[test]
    fn linear_monster_move_carries_a_facing_target() {
        let (opcode, body) = linear_body(
            0x0123,
            7,
            5000,
            &[(1.0, 2.0, 3.0), (100.0, 60.0, 70.0)],
            MonsterMoveFacing::Target(0xDEAD_BEEF_0000_0042),
        );
        assert_eq!(opcode, SMSG_MONSTER_MOVE);

        let mut expected = vec![0x03, 0x23, 0x01];
        for v in [1.0_f32, 2.0, 3.0] {
            expected.extend_from_slice(&v.to_le_bytes());
        }
        expected.extend_from_slice(&7_u32.to_le_bytes());
        expected.push(3); // MonsterMoveFacingTarget
        expected.extend_from_slice(&0xDEAD_BEEF_0000_0042_u64.to_le_bytes()); // raw guid
        expected.extend_from_slice(&0x100_u32.to_le_bytes());
        expected.extend_from_slice(&5000_u32.to_le_bytes());
        expected.extend_from_slice(&1_u32.to_le_bytes());
        for v in [100.0_f32, 60.0, 70.0] {
            expected.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(body, expected);
    }
}
