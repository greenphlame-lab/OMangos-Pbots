//! Position / orientation math, relocated verbatim from [`super`](super).
//!
//! Pure distance, bearing, orientation-wrap, arc, and projectile-flight helpers over entity
//! [`Position`](crate::entities::Position)s. Byte-identical moves — bodies, doc comments, and
//! `upstream:` provenance tags are carried unchanged.

use super::movement_math::normalize_map_coord;
use crate::entities::Position;
use crate::motion::motion_master::Transform;
use crate::motion::spline::Vec3 as MotionVec3;

/// Horizontal (XY) distance between two positions, in yards. Height is ignored for range checks.
pub(crate) fn horizontal_distance(a: &Position, b: &Position) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}

/// The motion-layer [`Transform`] (point + facing) of an entity [`Position`], dropping the map/zone
/// fields the spline generators do not read.
pub(crate) fn transform_of(pos: &Position) -> Transform {
    Transform {
        point: MotionVec3::new(pos.x, pos.y, pos.z),
        orientation: pos.orientation,
    }
}

/// Wraps an angle into `[0, 2π)`. upstream: `MapManager::NormalizeOrientation`.
pub(crate) fn normalize_orientation(o: f32) -> f32 {
    o.rem_euclid(2.0 * std::f32::consts::PI)
}

/// `DEFAULT_WORLD_OBJECT_SIZE` (`0.388999998569489f`, identical as an `f32`) — the fallback
/// `ObjectPosSelector`'s constructor substitutes for a zero size or a zero search distance, either
/// of which would otherwise make the step angle `0` and freeze the sweep.
///
/// upstream: classic/src/game/Globals/ObjectDefines.h [`DEFAULT_WORLD_OBJECT_SIZE`]
pub(crate) const DEFAULT_WORLD_OBJECT_SIZE: f32 = 0.389;

/// `OCCUPY_POS_ANGLE_ATAN_FACTOR` — "the bigger this value, the more space npcs require around
/// their target". upstream: classic/src/game/Maps/ObjectPosSelector.cpp (:23)
const OCCUPY_POS_ANGLE_ATAN_FACTOR: f32 = 1.8;

/// Half the angle the searcher subtends at `searcher_dist`, which is the sweep's step size.
///
/// upstream: classic/src/game/Maps/ObjectPosSelector.cpp [`ObjectPosSelector::ObjectPosSelector`] —
/// `m_searchedForReqHAngle = atan(OCCUPY_POS_ANGLE_ATAN_FACTOR * searchedForSize / m_searcherDist)`,
/// with both zero-guards applied first.
pub(crate) fn searched_for_req_h_angle(searched_for_size: f32, searcher_dist: f32) -> f32 {
    let size = if searched_for_size == 0.0 {
        DEFAULT_WORLD_OBJECT_SIZE
    } else {
        searched_for_size
    };
    let dist = if searcher_dist == 0.0 {
        DEFAULT_WORLD_OBJECT_SIZE
    } else {
        searcher_dist
    };
    (OCCUPY_POS_ANGLE_ATAN_FACTOR * size / dist).atan()
}

/// The exact sequence of angle offsets `ObjectPosSelector` hands out, relative to the caller's
/// `absAngle`: `+0.01, -0.01, +(0.01 + s), -(0.01 + s), …` for `s = req_h_angle + 0.01`, stopping
/// once the magnitude would pass π.
///
/// This is `NextAngle` + `NextSideAngle` collapsed. The used-area lists those two consult are
/// **always empty at runtime** — the block that fills them is commented out upstream with
/// "adding used positions around object - unused because its not blizzlike"
/// (`Object.cpp:2331-2337`) — so `CheckOriginalAngle` is always true, `InitializeAngle` always
/// seeds `m_stepAngle[side] = -m_searchedForReqHAngle`, `NextSideAngle` always takes its "no used
/// area anymore on this side" branch, and `NextUsedAngle` always returns false immediately. What
/// survives is this symmetric alternating sweep, and the second (used-position) pass never runs.
///
/// The two sides advance in lockstep with identical arithmetic, so they cross π together and the
/// caller sees clean `±` pairs.
///
/// upstream: classic/src/game/Maps/ObjectPosSelector.cpp [`ObjectPosSelector::NextAngle`] /
/// [`ObjectPosSelector::NextSideAngle`]
pub(crate) fn pos_selector_angles(req_h_angle: f32) -> impl Iterator<Item = f32> {
    let step = req_h_angle + 0.01;
    (0u32..)
        .map(move |k| {
            // `m_stepAngle[side] += (m_searchedForReqHAngle + 0.01)`, from a `-req_h_angle` seed.
            0.01_f32 + f64_to_f32(f64::from(k) * f64::from(step))
        })
        .take_while(|angle| *angle <= std::f32::consts::PI)
        .flat_map(|angle| [angle, -angle])
}

/// The repeated `+=` upstream does in `f32` accumulates differently from a single multiply; the
/// multiply is done in `f64` and narrowed once so the k-th angle is the exact value the accumulator
/// converges on rather than a drifting partial sum.
#[expect(
    clippy::cast_possible_truncation,
    reason = "narrowing an angle in [0, π] back to the f32 the wire and the reference both use"
)]
fn f64_to_f32(v: f64) -> f32 {
    v as f32
}

/// A 2D point at `distance` and absolute `angle` from `(ax, ay)` — the planar core of the chase
/// repositioning placement.
///
/// Both coordinates end in the [`normalize_map_coord`] clamp upstream applies, so a projection off
/// the edge of the world square can never hand the grid code an off-map point. There is no vanilla
/// content within a chase distance of ±17066, so this is a consistency fix rather than a live one —
/// but the clamp is part of what `GetNearPoint2dAt` *is*, and the sibling projections
/// (`GetRandomPoint`, `MovePositionToFirstCollision`) already carry it.
///
/// upstream: `WorldObject::GetNearPoint2dAt` (the `MaNGOS::NormalizeMapCoord` pair at its tail).
pub(crate) fn near_point_2d(distance: f32, angle: f32, ax: f32, ay: f32) -> (f32, f32) {
    (
        normalize_map_coord(angle.cos().mul_add(distance, ax)),
        normalize_map_coord(angle.sin().mul_add(distance, ay)),
    )
}

/// Full 3D distance — what the reference's `WorldObject::GetDistance` measures; the aggro
/// scan needs the vertical component so overhead transports stay out of reach.
pub(crate) fn distance_3d(a: &Position, b: &Position) -> f32 {
    (a.x - b.x).hypot(a.y - b.y).hypot(a.z - b.z)
}

/// The projectile flight time in milliseconds for a `distance`-yard, `speed`-yd/s spell: the
/// distance is floored to 5 yards and the result truncated, matching the reference exactly. A
/// non-positive speed yields no delay (the caller never reaches here for instants).
///
/// upstream: `Spell::DoAllEffectOnTarget` — `timeDelay = floor(max(dist, 5) / speed * 1000)`.
pub(crate) fn travel_delay_ms(distance: f32, speed: f32) -> u64 {
    if speed <= 0.0 {
        return 0;
    }
    let dist = distance.max(5.0);
    let ms = (dist / speed * 1000.0).floor();
    if !ms.is_finite() || ms < 0.0 {
        return 0;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a floored, finite, non-negative flight time across a map fits in u64"
    )]
    let delay = ms as u64;
    delay
}

/// Squared 3D distance — `WorldObject::IsInRange` compares against `(range + sizefactor)²`
/// without taking a square root. upstream: `GetDistance(obj, is3D, DIST_CALC_NONE)`.
pub(crate) fn distance_3d_sq(a: &Position, b: &Position) -> f32 {
    let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
    dx * dx + dy * dy + dz * dz
}

/// Whether the direction `to_target` (radians) lies within the half-arc of `arc` radians centered
/// on `facing`: the wrapped angular delta between them is `<= arc / 2`. The basis of every front-arc
/// / behind check (a π arc is the frontal hemisphere).
///
/// upstream: `WorldObject::HasInArc` (`|NormalizeAngle(targetAngle - facing)| <= arc / 2`).
pub(crate) fn angle_within_half_arc(facing: f32, to_target: f32, arc: f32) -> bool {
    let mut delta = (to_target - facing).abs();
    if delta > std::f32::consts::PI {
        delta = std::f32::consts::TAU - delta;
    }
    delta <= arc / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bare position at (x, y, z) with default map/zone/orientation.
    fn at(x: f32, y: f32, z: f32) -> Position {
        Position {
            map: 0,
            zone: 0,
            x,
            y,
            z,
            orientation: 0.0,
        }
    }

    #[test]
    fn backpedal_destination_is_outward_at_three_quarter_reach() {
        // Arrange: attacker facing +x (orientation 0), standing on top of a target at the origin.
        // Backpedal aims along orientation+π (i.e. -x) at 0.75 × target_dist.
        let attacker_orientation = 0.0_f32;
        let target_dist = 3.0_f32;
        let (ax, ay) = (0.0_f32, 0.0_f32); // anchor = target position

        // Act
        let ori = normalize_orientation(attacker_orientation + std::f32::consts::PI);
        let (x, y) = near_point_2d(target_dist * 0.75, ori, ax, ay);

        // Assert: the point sits 0.75×3 = 2.25 yd behind the attacker's facing (negative x).
        assert!((x - (-2.25)).abs() < 1e-4, "x was {x}");
        assert!(y.abs() < 1e-4, "y was {y}");
    }

    /// `GetNearPoint2dAt` ends in a `NormalizeMapCoord` pair, so a projection that would leave the
    /// world square is pinned half a yard inside its edge rather than handed on as an off-map
    /// coordinate that the grid code would reject.
    #[test]
    fn a_projection_past_the_world_edge_is_clamped_into_the_map_square() {
        // Arrange: the clamp bound, `MAP_HALFSIZE - 0.5` — read off the clamp itself rather than
        // restated, so the two cannot drift apart.
        let limit = normalize_map_coord(f32::MAX);

        // Act: stand on the +x edge and project 100 yards further out (angle 0 = +x).
        let (x, y) = near_point_2d(100.0, 0.0, limit, 0.0);

        // Assert: x is pinned at the bound; y, which never left the square, is untouched.
        assert!((x - limit).abs() < 1e-3, "x was {x}, expected {limit}");
        assert!(y.abs() < 1e-4, "y was {y}");

        // And the same on the -y edge (angle 3π/2 = -y).
        let (_, y) = near_point_2d(100.0, std::f32::consts::PI * 1.5, 0.0, -limit);
        assert!((y + limit).abs() < 1e-3, "y was {y}, expected {}", -limit);
    }

    #[test]
    fn fan_out_offset_angle_lands_within_the_fan_band_off_the_back_direction() {
        // Arrange: fan-out offsets the back-of-target direction by ±frand(π/5, π/4). Take the band
        // edges and confirm the chosen contact point sits at an angle in [π/5, π/4) from the
        // straight-back point, on one side. upstream: FanOut fanAngleMin/fanAngleMax.
        let fan_min = std::f32::consts::PI / 5.0;
        let fan_max = std::f32::consts::PI / 4.0;
        let orientation = 0.0_f32;
        let combined = 4.0_f32;
        let back = normalize_orientation(orientation + std::f32::consts::PI);
        let (bx, by) = near_point_2d(combined, back, 0.0, 0.0);

        // Act: a +π/5 fan offset.
        let fan_ori = normalize_orientation(orientation + std::f32::consts::PI + fan_min);
        let (fx, fy) = near_point_2d(combined, fan_ori, 0.0, 0.0);

        // Assert: same radius from the anchor, and the angular separation from the straight-back
        // point falls inside the fan band.
        let r_back = bx.hypot(by);
        let r_fan = fx.hypot(fy);
        assert!(
            (r_back - r_fan).abs() < 1e-4,
            "radii differ: {r_back} vs {r_fan}"
        );
        let sep = (fy.atan2(fx) - by.atan2(bx)).abs();
        assert!(
            sep >= fan_min - 1e-4 && sep < fan_max,
            "separation {sep} not in fan band"
        );
    }

    #[test]
    fn facing_arc_distinguishes_front_from_back() {
        use std::f32::consts::PI;
        // Arrange: a unit facing +x (orientation 0); the frontal arc is π.

        // Act / Assert: a target dead ahead is in front, directly behind is out, and the ±90°
        // edges of the π arc are the inclusive boundary.
        assert!(
            angle_within_half_arc(0.0, 0.0, PI),
            "dead ahead is in the front arc"
        );
        assert!(
            !angle_within_half_arc(0.0, PI, PI),
            "directly behind is outside it"
        );
        assert!(
            angle_within_half_arc(0.0, PI / 2.0, PI),
            "the +90° edge is inclusive"
        );
        assert!(
            !angle_within_half_arc(0.0, 3.0 * PI / 4.0, PI),
            "135° is behind the π arc"
        );
    }

    #[test]
    fn distance_3d_sq_counts_the_vertical_separation() {
        // A purely vertical 3-yard gap is invisible to the 2D metric but real in 3D.
        let a = at(0.0, 0.0, 0.0);
        let b = at(0.0, 0.0, 3.0);

        assert!((distance_3d_sq(&a, &b) - 9.0).abs() < 1e-4);
        assert!(horizontal_distance(&a, &b).abs() < 1e-4, "2D ignores z");
    }

    #[test]
    fn travel_delay_is_distance_over_speed() {
        // Fireball: speed 24 yd/s, 30 yd away → floor(30/24*1000) = 1250 ms.
        assert_eq!(travel_delay_ms(30.0, 24.0), 1250);
        // The distance floor is 5 yards: a point-blank cast still flies the minimum.
        assert_eq!(travel_delay_ms(1.0, 24.0), travel_delay_ms(5.0, 24.0));
        // A speed-0 spell lands instantly (no travel).
        assert_eq!(travel_delay_ms(30.0, 0.0), 0);
    }

    /// The sweep opens on the naive bearing's immediate neighbours and alternates sides, each pair
    /// one step further out. upstream: `ObjectPosSelector::NextAngle` / `NextSideAngle`
    #[test]
    fn the_pos_selector_sweep_alternates_sides_one_step_at_a_time() {
        // Arrange
        let req_h = 0.2_f32;
        let step = req_h + 0.01;

        // Act
        let angles: Vec<f32> = pos_selector_angles(req_h).take(6).collect();

        // Assert
        let expected = [
            0.01,
            -0.01,
            0.01 + step,
            -(0.01 + step),
            0.01 + 2.0 * step,
            -(0.01 + 2.0 * step),
        ];
        for (got, want) in angles.iter().zip(expected) {
            assert!(
                (got - want).abs() < 1e-5,
                "swept {got}, reference yields {want}"
            );
        }
    }

    /// `m_stepAngle[side] > M_PI_F` ends each side, and both sides run identical arithmetic so they
    /// stop together — the sweep never wraps past half a turn and never yields an unpaired side.
    /// upstream: the `if (m_stepAngle[side] > M_PI_F) return false;` of `NextSideAngle`
    #[test]
    fn the_pos_selector_sweep_stops_at_half_a_turn_on_both_sides() {
        // Arrange
        let req_h = searched_for_req_h_angle(0.5, 3.0);

        // Act
        let angles: Vec<f32> = pos_selector_angles(req_h).collect();

        // Assert
        assert!(
            angles.iter().all(|a| a.abs() <= std::f32::consts::PI),
            "the sweep left the [-π, π] band"
        );
        assert_eq!(angles.len() % 2, 0, "a side was left unpaired");
        for pair @ [plus, minus] in angles.as_chunks::<2>().0 {
            assert!(
                (plus + minus).abs() < 1e-6,
                "the ± pair is not symmetric: {pair:?}"
            );
        }
        let widest = angles.iter().fold(0.0_f32, |acc, a| acc.max(a.abs()));
        assert!(
            widest + req_h + 0.01 > std::f32::consts::PI,
            "the sweep gave up early — one more step would still have fit under π"
        );
    }

    /// A zero size or a zero search distance would make the step angle `0` and hang the sweep, so
    /// the constructor substitutes `DEFAULT_WORLD_OBJECT_SIZE` for either.
    /// upstream: `ObjectPosSelector::ObjectPosSelector`'s two zero-guards
    #[test]
    fn a_zero_size_or_distance_falls_back_to_the_default_object_size() {
        // Act / Assert — a zero step angle would make `pos_selector_angles` never terminate.
        assert!(searched_for_req_h_angle(0.0, 3.0) > 0.0);
        assert!(searched_for_req_h_angle(0.5, 0.0) > 0.0);
        // Substituting the fallback by hand must land on the same angle the guard produces.
        assert!(
            (searched_for_req_h_angle(0.0, 3.0)
                - searched_for_req_h_angle(DEFAULT_WORLD_OBJECT_SIZE, 3.0))
            .abs()
                < f32::EPSILON,
            "a zero size did not fall back to DEFAULT_WORLD_OBJECT_SIZE"
        );
        assert!(
            (searched_for_req_h_angle(0.5, 0.0)
                - searched_for_req_h_angle(0.5, DEFAULT_WORLD_OBJECT_SIZE))
            .abs()
                < f32::EPSILON,
            "a zero distance did not fall back to DEFAULT_WORLD_OBJECT_SIZE"
        );
        // atan(1.8 * 0.389 / 0.389) = atan(1.8).
        assert!((searched_for_req_h_angle(0.0, 0.0) - 1.8_f32.atan()).abs() < 1e-6);
    }
}
