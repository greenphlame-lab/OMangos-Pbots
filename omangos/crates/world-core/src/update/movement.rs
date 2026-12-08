//! Monster-move / spline movement packet builders, extracted from [`super`](super) (the `update.rs`
//! monolith split).
//!
//! `SMSG_MONSTER_MOVE` spline builders (point move, run move + run path, charge), the taxi-flight
//! spline, the mount-display update, and the leg-duration helper. Byte-identical: the items move
//! verbatim from `update.rs`.

use shared::ObjectGuid;
use wire::Vector3d;
use wire::server::monster_move;
use wire::server::update_object;
use wire::server::update_object::fields as uf;

use crate::motion::move_spline::Facing;

use super::{RUN_SPEED, WALK_SPEED, linear_facing, next_spline_id};

/// Builds a one-shot `SMSG_MONSTER_MOVE` walking a creature from `from` to `to`, returning the packet
/// and the travel time in milliseconds (so the caller can schedule the creature's next move).
///
/// upstream: classic/src/game/MotionGenerators/RandomMovementGenerator.cpp + the movement splines
///
/// No `CYCLIC` flag: the client walks once to `to` and stops (patrols chain these per leg).
#[must_use]
pub fn create_point_move(
    guid: ObjectGuid,
    from: Vector3d,
    to: Vector3d,
) -> ((wire::ServerOpcode, Vec<u8>), u32) {
    point_move_at(guid, from, to, WALK_SPEED)
}

/// Like [`create_point_move`] but the leg's duration is computed at [`RUN_SPEED`], so an
/// observing client interpolates the spline at 7 yd/s — matching a creature that the server
/// advances at run speed (chase, fear-flee, run-home evade). `EnableWalking()` is false for
/// these generators upstream, so the spline runs.
///
/// upstream: `TargetedMovementGenerator::DispatchSplineToPosition` (`SetWalk(false)`),
/// `FleeingMovementGenerator` (`i_walk = false`), `HomeMovementGenerator` (`runHome = true`).
#[must_use]
pub fn create_run_move(
    guid: ObjectGuid,
    from: Vector3d,
    to: Vector3d,
) -> ((wire::ServerOpcode, Vec<u8>), u32) {
    point_move_at(guid, from, to, RUN_SPEED)
}

/// Like [`create_run_move`] but at an explicit yards/second velocity, for a chase that the server
/// advances at a non-default speed (a wounded creature crawling at a fraction of run speed). The
/// spline duration is computed at the same `speed` so the client interpolates in lockstep with the
/// server step. upstream: `MoveSplineInit::SetCombatSlowed` shrinking the chase spline velocity.
#[must_use]
pub fn create_run_move_at(
    guid: ObjectGuid,
    from: Vector3d,
    to: Vector3d,
    speed: f32,
) -> ((wire::ServerOpcode, Vec<u8>), u32) {
    point_move_at(guid, from, to, speed)
}

/// Builds the raw `SMSG_MONSTER_MOVE` body walking a unit along `path` (which must start at the
/// unit's current position and hold at least one destination after it) at `speed` yd/s, arriving on
/// `facing`, returning the body and the leg's travel time in ms. The single spline duration is the
/// summed segment length over `speed`, so an observing client interpolates the whole polyline in
/// lockstep with a server that advances the unit at the same speed. A nav route's intermediate
/// points route the walk around terrain. The spline id is a fresh per-launch counter value
/// ([`next_spline_id`]), not the constant `guid.counter()`.
///
/// The body is wire-assembled by [`monster_move::linear_body`]: the linear ground layout
/// reconstructs every interior node as `destination - unpack(packed)`, so the destination is the
/// packing reference. The typed crate's writer instead emits the first point full and packs later
/// points as raw world coordinates, garbling any path of three or more nodes (the 2-point case is
/// accidentally faithful and is preserved).
///
/// upstream: `MoveSplineInit` with a `PointsArray` (`MotionMaster::MovePath` / a `PathGenerator`
/// route) + `Movement/packet_builder.cpp` (`WriteCommonMonsterMovePart` + `WriteLinearPath`).
///
/// # Panics
/// Panics if `path` has fewer than two points (a move needs a current position and a destination).
#[must_use]
pub fn create_run_path(
    guid: ObjectGuid,
    path: &[Vector3d],
    speed: f32,
    facing: Facing,
) -> ((wire::ServerOpcode, Vec<u8>), u32) {
    // The leg is a LINEAR spline, so each segment's `SegLength` is the chord between consecutive
    // path points — accumulated one segment at a time, exactly as `CommonInitializer` does.
    let duration = spline_duration_ms(
        path.windows(2).map(|w| match w {
            [a, b] => distance(a, b),
            _ => 0.0,
        }),
        speed,
    );
    let tuples: Vec<(f32, f32, f32)> = path.iter().map(|p| (p.x, p.y, p.z)).collect();
    let move_packet = monster_move::linear_body(
        guid.raw(),
        next_spline_id(),
        duration,
        &tuples,
        linear_facing(facing),
    );
    (move_packet, duration)
}

/// Builds a one-shot `SMSG_MONSTER_MOVE` leg whose duration is the straight-line distance over
/// `speed` (yd/s). The client interpolates the spline at exactly that velocity.
fn point_move_at(
    guid: ObjectGuid,
    from: Vector3d,
    to: Vector3d,
    speed: f32,
) -> ((wire::ServerOpcode, Vec<u8>), u32) {
    // A two-point linear spline: one segment, whose `SegLength` is the straight-line chord. The
    // body is the same `monster_move::linear_body` every other move in this port uses; only
    // the path is shorter.
    let duration = spline_duration_ms([distance(&from, &to)], speed);
    let move_packet = monster_move::linear_body(
        guid.raw(),
        next_spline_id(),
        duration,
        &[(from.x, from.y, from.z), (to.x, to.y, to.z)],
        monster_move::MonsterMoveFacing::None,
    );
    (move_packet, duration)
}

/// Builds the in-place `SMSG_MONSTER_MOVE` that turns a unit to a fixed world `orientation` without
/// moving it — a cinematic actor pivoting on the spot (Warchief Rend Blackhand turning to face the
/// Blackrock Spire arena as Lord Victor Nefarius opens the show).
///
/// Upstream's `SetFacingTo` launches a spline carrying ONLY a facing: `MoveSplineInit::Launch` with
/// no `MoveTo` leaves the path at the unit's own position, so the leg is zero-length and the
/// `Mask_Final_Facing` switch writes `MonsterMoveFacingAngle` (byte **4**) + the angle in place of
/// the usual `MonsterMoveNormal` (byte **0**). A server-side orientation write alone is invisible:
/// nothing in the create block or a values update carries a unit's facing, so without this packet
/// the turn never reaches the client.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::SetFacingTo` (:4433) →
/// `Movement::MoveSplineInit::SetFacing(float)` + `Launch`, over
/// classic/src/game/Movement/`packet_builder.cpp` `WriteCommonMonsterMovePart`'s
/// `MoveSplineFlag::Final_Angle` arm.
#[must_use]
pub fn create_facing_move(
    guid: ObjectGuid,
    at: Vector3d,
    orientation: f32,
) -> (wire::ServerOpcode, Vec<u8>) {
    monster_move::linear_body(
        guid.raw(),
        next_spline_id(),
        // The turn is in-place: a zero-length leg the client resolves immediately.
        0,
        &[(at.x, at.y, at.z), (at.x, at.y, at.z)],
        monster_move::MonsterMoveFacing::Angle(orientation),
    )
}

/// A values update putting a unit on (or off, with `0`) a mount display.
///
/// upstream: `Unit::Mount` / `Unmount` — `UNIT_FIELD_MOUNTDISPLAYID`.
#[must_use]
pub fn mount_display_update(guid: ObjectGuid, display: u32) -> (wire::ServerOpcode, Vec<u8>) {
    update_object::values_update(guid.raw(), &[(uf::FIELD_UNIT_MOUNTDISPLAYID, display)])
}

/// Builds the flight spline moving a PLAYER along a taxi ride: a flying Catmull-Rom monster move
/// over the path points at the taxi speed (the client locks input and plays it). `path` is the
/// whole ride's waypoint list for this game level, junctions already trimmed out, so a multi-hop
/// flight is one uninterrupted arc.
///
/// Returns the raw `SMSG_MONSTER_MOVE` body, the ride's travel time in ms, and the arrival
/// timestamp of each waypoint (same index space as `path`) — the schedule the map tick follows the
/// rider by, taken from the very spline the client is flying.
///
/// The body is wire-assembled: a flying spline carries FULL waypoint vectors, which the
/// typed crate's writer cannot emit (it packs everything after the first entry — the
/// linear ground layout; sending that crashed the client).
///
/// upstream: PathMovementGenerator.cpp (`TAXI_FLIGHT_SPEED` 32, `SetFly`) +
/// `Movement/packet_builder.cpp` (`WriteCatmullRomPath`).
#[must_use]
pub fn taxi_flight_move(
    guid: ObjectGuid,
    path: &[(f32, f32, f32)],
) -> ((wire::ServerOpcode, Vec<u8>), u32, Vec<u32>) {
    // Validated against the official 1.12 client with the InFlight timer addon:
    // Sepulcher↔Undercity (3378 yd arc) measures 1:52 there vs 1:46 here (~30 vs 32
    // yd/s — within curve-sampling and takeoff-timing tolerance), after a detour through
    // a 20 yd/s guess that retail data disproved.
    const TAXI_FLIGHT_SPEED: f32 = 32.0;
    // The duration is the CURVE's arc length over the velocity — the client flies the
    // Catmull-Rom spline, which is longer than the chords between waypoints; chord-based
    // timing made the flight visibly fast. upstream: `MoveSplineInit::Launch` →
    // `Spline::initLengths` (the same machinery the transports port already carries).
    let controls: Vec<crate::transports::Vec3> = path
        .iter()
        .map(|&(x, y, z)| crate::transports::Vec3 { x, y, z })
        .collect();
    let spline = crate::transports::CatmullRom::new(&controls);
    // Accumulate the timestamp SEGMENT BY SEGMENT, not with one divide over the whole arc:
    // `CommonInitializer::operator()` truncates the running total back to whole milliseconds after
    // every segment, so the leg's duration is `1 + Σ` of truncated steps and lands either side of
    // the single-divide answer. upstream: `Spline::initLengths(CommonInitializer)`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "path lengths are thousands of yards at most"
    )]
    let arrivals = spline_arrivals_ms(
        (spline.first()..spline.last()).map(|i| spline.length_between(i, i + 1) as f32),
        TAXI_FLIGHT_SPEED,
    );
    let duration = arrivals.last().copied().unwrap_or(1);
    let start = path.first().copied().unwrap_or((0.0, 0.0, 0.0));
    let move_packet = monster_move::flying_body(
        guid.raw(),
        start,
        next_spline_id(),
        duration,
        path.get(1..).unwrap_or(&[]),
    );
    (move_packet, duration, arrivals)
}

/// Builds a multi-waypoint spline rush for `SPELL_EFFECT_CHARGE` along a terrain-following
/// `PathFinder` polyline at `BASE_CHARGE_SPEED` (27 yd/s).
///
/// upstream: `MotionMaster::MoveCharge` (`MovebyPath(path.getPath())` + `BASE_CHARGE_SPEED`).
#[must_use]
pub fn charge_path(guid: ObjectGuid, points: &[Vector3d]) -> ((wire::ServerOpcode, Vec<u8>), u32) {
    /// upstream: Entities/Unit.h `BASE_CHARGE_SPEED` (27 yd/s).
    const BASE_CHARGE_SPEED: f32 = 27.0;
    let segments = points
        .iter()
        .zip(points.iter().skip(1))
        .map(|(a, b)| distance(a, b));
    let duration = spline_duration_ms(segments, BASE_CHARGE_SPEED);
    let coords: Vec<(f32, f32, f32)> = points.iter().map(|p| (p.x, p.y, p.z)).collect();
    let move_packet = monster_move::linear_body(
        guid.raw(),
        next_spline_id(),
        duration,
        &coords,
        monster_move::MonsterMoveFacing::None,
    );
    (move_packet, duration)
}

/// Builds the spline rush for `SPELL_EFFECT_CHARGE`: the same point move as
/// [`create_point_move`] but at the charge velocity, not the walk speed.
///
/// upstream: `MotionMaster::MoveCharge` (`BASE_CHARGE_SPEED`).
#[must_use]
pub fn charge_move(
    guid: ObjectGuid,
    from: Vector3d,
    to: Vector3d,
) -> ((wire::ServerOpcode, Vec<u8>), u32) {
    charge_path(guid, &[from, to])
}

/// The spline leg duration in milliseconds: upstream's `CommonInitializer` accumulate run over the
/// spline's per-segment lengths (yards), at `speed` yards/second.
///
/// Two details this reproduces that a single `total / speed` divide does not:
///
/// * The accumulator is **seeded at `minimal_duration` = 1 ms** before the first segment, so every
///   leg carries a 1 ms base. `MoveSpline::Duration()` returns that accumulator verbatim.
/// * `int32 time += SegLength(i) * velocityInv` is an `int32 += float`, so the running total is
///   **truncated back to whole milliseconds after every segment**, not once at the end. The
///   sum-of-truncations lands either side of the truncation-of-the-sum, so this is not merely a
///   "+1 ms" shift.
///
/// `velocityInv` is `1000 / velocity`, and the per-segment product is formed with that reciprocal
/// (not as `length / velocity * 1000`), because the rounding of the reciprocal is what decides
/// which side of a millisecond boundary a segment falls on.
///
/// The trailing `max(1)` is the zero-length arm of `init_spline` (`spline.length() <
/// minimal_duration` → `set_length(last, 1)`); with the 1 ms base it can only bite on an empty
/// segment list.
///
/// upstream: classic/src/game/Movement/MoveSpline.cpp `MoveSpline::init_spline` +
/// `CommonInitializer`
pub(crate) fn spline_duration_ms(segments: impl IntoIterator<Item = f32>, speed: f32) -> u32 {
    spline_arrivals_ms(segments, speed)
        .last()
        .copied()
        .unwrap_or(1)
}

/// [`spline_duration_ms`]'s running total: the timestamp of every control point, the first at the
/// 1 ms base and the last equal to the whole spline's duration. Same accumulation, same truncation —
/// the schedule the server follows a spline by is therefore the very one it put on the wire.
///
/// upstream: classic/src/game/Movement/MoveSpline.cpp `MoveSpline::init_spline` +
/// `CommonInitializer` (the per-segment `times` array it fills)
pub(crate) fn spline_arrivals_ms(segments: impl IntoIterator<Item = f32>, speed: f32) -> Vec<u32> {
    /// upstream: Movement/MoveSpline.cpp `enum { minimal_duration = 1 }`.
    const MINIMAL_DURATION: i32 = 1;
    let velocity_inv = 1000.0 / speed.max(0.1);
    let mut time = MINIMAL_DURATION;
    let mut arrivals = vec![u32::try_from(MINIMAL_DURATION).unwrap_or(1)];
    for segment in segments {
        // `(float)time + (SegLength * velocityInv)` — the multiply is rounded to f32 BEFORE the
        // add (so no `mul_add`/FMA here), and the sum is truncated back to `int32` by the
        // assignment. Rust's `as` saturates rather than wrapping, which stands in for upstream's
        // `if (new_length < 0) new_length = numeric_limits::max()` overflow guard in `initLengths`.
        #[expect(
            clippy::cast_precision_loss,
            clippy::suboptimal_flops,
            reason = "mirrors upstream's int32 += float step, rounding included"
        )]
        let stepped = (time as f32) + (segment * velocity_inv);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "mirrors upstream's int32 += float step, rounding included"
        )]
        {
            time = stepped as i32;
        }
        arrivals.push(u32::try_from(time.max(MINIMAL_DURATION)).unwrap_or(u32::MAX));
    }
    arrivals
}

/// Straight-line distance between two points.
fn distance(a: &Vector3d, b: &Vector3d) -> f32 {
    let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
    dx.mul_add(dx, dy.mul_add(dy, dz * dz)).sqrt()
}

/// Milliseconds to walk one straight leg at the same base walk speed the patrol splines
/// use — the server-side point schedule must match what the client shows, so it goes through the
/// same [`spline_duration_ms`] accumulate [`create_point_move`] puts on the wire.
#[must_use]
pub fn walk_leg_ms(from: (f32, f32, f32), to: (f32, f32, f32)) -> u32 {
    let a = Vector3d {
        x: from.0,
        y: from.1,
        z: from.2,
    };
    let b = Vector3d {
        x: to.0,
        y: to.1,
        z: to.2,
    };
    spline_duration_ms([distance(&a, &b)], WALK_SPEED)
}

#[cfg(test)]
mod tests {
    use super::{charge_move, create_run_move, create_run_path, taxi_flight_move, walk_leg_ms};
    use crate::motion::move_spline::Facing;
    use shared::{HighGuid, ObjectGuid};
    use wire::Vector3d;

    fn guid() -> ObjectGuid {
        ObjectGuid::from_high_entry_counter(HighGuid::Unit, 1, 1)
    }

    fn at(x: f32, y: f32, z: f32) -> Vector3d {
        Vector3d { x, y, z }
    }

    /// `CommonInitializer` seeds the spline's timestamp accumulator at `minimal_duration` (1 ms)
    /// BEFORE the first segment is added, so `MoveSpline::Duration()` is `1 + …` and never the bare
    /// distance-over-speed quotient. A 10 yd run leg at 7 yd/s is `1 + trunc(10 * (1000/7))` =
    /// `1 + 1428` = 1429 ms, not 1428.
    ///
    /// upstream: classic/src/game/Movement/MoveSpline.cpp `CommonInitializer` (`time(minimal_duration)`)
    #[test]
    fn a_point_leg_carries_the_one_millisecond_minimal_duration_base() {
        // Arrange / Act: a 10 yd leg at the 7 yd/s base run speed.
        let (_, duration) = create_run_move(guid(), at(0.0, 0.0, 0.0), at(10.0, 0.0, 0.0));

        // Assert
        assert_eq!(duration, 1429, "1 ms base + trunc(10 * 1000/7) = 1 + 1428");
    }

    /// The same 1 ms base on a charge leg (`BASE_CHARGE_SPEED` = 27 yd/s): `1 + trunc(10 *
    /// (1000/27))` = `1 + 370` = 371 ms.
    ///
    /// upstream: classic/src/game/Movement/MoveSpline.cpp `CommonInitializer`
    #[test]
    fn a_charge_leg_carries_the_one_millisecond_minimal_duration_base() {
        // Arrange / Act
        let (_, duration) = charge_move(guid(), at(0.0, 0.0, 0.0), at(10.0, 0.0, 0.0));

        // Assert
        assert_eq!(duration, 371, "1 ms base + trunc(10 * 1000/27) = 1 + 370");
    }

    /// The server-side walk schedule must agree with the duration the client is handed, so
    /// `walk_leg_ms` runs the same accumulate: a 10 yd walk at 2.5 yd/s is `1 + trunc(10 * 400)` =
    /// 4001 ms.
    ///
    /// upstream: classic/src/game/Movement/MoveSpline.cpp `CommonInitializer`
    #[test]
    fn the_walk_schedule_matches_the_spline_duration_on_the_wire() {
        // Arrange / Act
        let scheduled = walk_leg_ms((0.0, 0.0, 0.0), (10.0, 0.0, 0.0));

        // Assert
        assert_eq!(
            scheduled, 4001,
            "1 ms base + trunc(10 * 1000/2.5) = 1 + 4000"
        );
    }

    /// A multi-node linear path accumulates PER SEGMENT with an int truncation at every step
    /// (`int32 time += SegLength(i) * velocityInv`), so the answer is a sum of truncations, not the
    /// truncation of a sum. A 3 yd + 4 yd path at 5 yd/s is `1 → 601 → 1401` ms, where one divide
    /// over the 7 yd total gives 1400.
    ///
    /// upstream: classic/src/game/Movement/MoveSpline.cpp `CommonInitializer::operator()` via
    /// `Spline::initLengths`
    #[test]
    fn a_linear_path_accumulates_its_duration_segment_by_segment() {
        // Arrange: two legs of 3 and 4 yards at 5 yd/s (velocityInv = 200 ms/yd exactly).
        let path = [at(0.0, 0.0, 0.0), at(3.0, 0.0, 0.0), at(3.0, 4.0, 0.0)];

        // Act
        let (_, duration) = create_run_path(guid(), &path, 5.0, Facing::Tangent);

        // Assert
        assert_eq!(
            duration, 1401,
            "1 + 3*200 = 601, then 601 + 4*200 = 1401 (a single divide gives 1400)"
        );
    }

    /// A taxi flight is a Catmull-Rom spline whose duration upstream accumulates one ARC segment at
    /// a time, truncating to whole milliseconds each step. That is measurably not the same integer
    /// as one divide over the whole arc — and it lands on BOTH sides of it, which is what rules out
    /// "the old value plus one".
    ///
    /// upstream: classic/src/game/Movement/MoveSpline.cpp `CommonInitializer::operator()`
    /// (`time += SegLength(i) * velocityInv`)
    #[test]
    fn a_taxi_flight_accumulates_its_duration_segment_by_segment() {
        // Arrange: two four-node routes; the single-divide form answers 1811 and 3639.
        let short_route = [
            (0.0_f32, 0.0_f32, 0.0_f32),
            (14.0, 3.0, 0.0),
            (33.0, 15.0, 0.0),
            (40.0, 34.0, 5.0),
        ];
        let long_route = [
            (0.0_f32, 0.0_f32, 0.0_f32),
            (32.0, 3.0, 0.0),
            (69.0, 33.0, 0.0),
            (40.0, 52.0, 5.0),
        ];

        // Act
        let (_, short_ms, _) = taxi_flight_move(guid(), &short_route);
        let (_, long_ms, _) = taxi_flight_move(guid(), &long_route);

        // Assert: per-segment truncation loses a millisecond on one route and gains one on the
        // other, so neither is reachable by shifting the single-divide answer by a constant.
        assert_eq!(
            short_ms, 1810,
            "per-segment accumulate, one divide gives 1811"
        );
        assert_eq!(
            long_ms, 3640,
            "per-segment accumulate, one divide gives 3639"
        );
    }
}
