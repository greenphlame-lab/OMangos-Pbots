//! Formation / wander / dynamic-move math, relocated verbatim from [`super`](super).
//!
//! Pure module-scope helpers: formation slot offsets, there-and-back path cycles, follower offset
//! cycles, random wander points, `MOVE_DYNAMIC` destinations, the wounded chase-speed factor, and
//! the closest chair-slot search. Byte-identical moves — bodies, doc comments, and `upstream:`
//! provenance tags are carried unchanged.

use rand::Rng;

use crate::entities::{self, Position};

use super::math::to_f32_count;

/// The nearest chair seat (x, y) to the user along the bench line orthogonal to the chair's
/// facing. Slots are spaced `size` apart and centred on the chair; a user farther than the
/// visibility distance from every slot falls back to the chair centre, and an exact distance tie
/// is resolved in favour of the later slot.
///
/// upstream: `GameObject::GetClosestChairSlotPosition` (seeds `lowestDist =
/// DEFAULT_VISIBILITY_DISTANCE`, compares squared `DIST_CALC_NONE` distances with `<=`).
pub(crate) fn closest_chair_slot(
    center: (f32, f32),
    orientation: f32,
    size: f32,
    slots: u32,
    user: (f32, f32),
) -> (f32, f32) {
    /// upstream: `ObjectDefines.h` `DEFAULT_VISIBILITY_DISTANCE` (compared against squared dist).
    const DEFAULT_VISIBILITY_DISTANCE: f32 = 100.0;
    if slots == 0 {
        return center;
    }
    let orthogonal = orientation + std::f32::consts::FRAC_PI_2;
    let mut best = DEFAULT_VISIBILITY_DISTANCE;
    let mut seat = center;
    for slot in 0..slots {
        let relative = size * to_f32_count(slot as usize)
            - size * to_f32_count(slots.saturating_sub(1) as usize) / 2.0;
        let (sx, sy) = (
            center.0 + relative * orthogonal.cos(),
            center.1 + relative * orthogonal.sin(),
        );
        let distance = (sx - user.0) * (sx - user.0) + (sy - user.1) * (sy - user.1);
        // `<=` so a later slot wins an exact tie, matching upstream's selection.
        if distance <= best {
            best = distance;
            seat = (sx, sy);
        }
    }
    seat
}

/// The follower slot offsets for a formation shape: per follower `k` (1-based), `(angle,
/// distance)` relative to the leader's heading — π is directly behind.
///
/// upstream: `FormationData::FixSlotsPositions`.
#[expect(
    clippy::cast_precision_loss,
    reason = "follower counts are single digits"
)]
pub(crate) fn formation_slots(
    shape: u32,
    spread: f32,
    followers: usize,
    model_width: f32,
) -> Vec<(f32, f32)> {
    use std::f32::consts::PI;
    let total = followers.max(1) as f32;
    (1..=followers)
        .map(|k| {
            let kf = k as f32;
            let pair_rank = ((kf - 1.0) / 2.0).floor() + 1.0;
            match shape {
                // Single file: a straight line behind the leader.
                1 => (PI, spread * kf),
                // Side by side: pairs flanking left/right.
                2 => {
                    let angle = if k.is_multiple_of(2) {
                        PI + PI / 2.0
                    } else {
                        PI / 2.0
                    };
                    (angle, spread * pair_rank)
                }
                // Like geese: a V opening behind.
                3 => {
                    let angle = if k.is_multiple_of(2) {
                        PI + PI / 4.0
                    } else {
                        PI - PI / 4.0
                    };
                    (angle, spread * pair_rank)
                }
                // Fanned out behind: a half circle across the rear arc.
                4 => (PI / 2.0 + PI / total * (kf - 1.0), spread),
                // Fanned out in front.
                5 => {
                    let mut angle = PI + PI / 2.0 + PI / total * (kf - 1.0);
                    if angle > PI * 2.0 {
                        angle -= PI * 2.0;
                    }
                    (angle, spread)
                }
                // Circle the leader.
                6 => (PI * 2.0 / total * (kf - 1.0), spread),
                // Random (the loose default pack): the reference's per-member case table.
                _ => random_formation_slot(k, spread, model_width),
            }
        })
        .collect()
}

/// The "random" formation's loose pack offsets, member by member.
/// upstream: `FixSlotsPositions`'s `SPAWN_GROUP_FORMATION_TYPE_RANDOM` case table.
#[expect(
    clippy::cast_precision_loss,
    reason = "follower counts are single digits"
)]
pub(crate) fn random_formation_slot(k: usize, spread: f32, model_width: f32) -> (f32, f32) {
    use std::f32::consts::PI;
    let inter = model_width * 3.0;
    let diagonal = |rows: f32, left: bool| {
        let back = spread + inter * rows;
        let hyp = back.hypot(inter);
        let lean = (inter / hyp).asin();
        (if left { PI - lean } else { PI + lean }, hyp)
    };
    match k {
        1 => diagonal(1.0, true),
        2 => diagonal(1.0, false),
        3 => (PI, spread + inter * 2.0),
        4 => (PI, spread + inter * 3.0),
        5 => diagonal(2.0, true),
        6 => diagonal(2.0, false),
        7 => diagonal(3.0, true),
        8 => diagonal(3.0, false),
        9 => (PI, spread + inter),
        _ => {
            let angle = if k.is_multiple_of(2) {
                PI / 2.0 + PI
            } else {
                PI / 2.0
            };
            (angle, inter * (((k - 10) / 2) as f32 + 1.0))
        }
    }
}

/// Turns a linear path into a there-and-back cycle: out along the points, home through the
/// interior ones reversed (the cyclic spline closes the loop back to the start).
pub(crate) fn there_and_back(base: &[entities::Waypoint]) -> Vec<entities::Waypoint> {
    let mut cycle = base.to_vec();
    if let Some(interior) = base.get(1..base.len().saturating_sub(1)) {
        for point in interior.iter().rev() {
            cycle.push(*point);
        }
    }
    cycle
}

/// Half the world square, in yards: `MAP_SIZE / 2` where `MAP_SIZE = SIZE_OF_GRIDS *
/// MAX_NUMBER_OF_GRIDS` (`533.33333 * 64`).
///
/// upstream: classic/src/game/Maps/GridDefines.h `MAP_HALFSIZE`
#[expect(
    clippy::excessive_precision,
    reason = "upstream's SIZE_OF_GRIDS literal (533.33333f) verbatim; the extra digit rounds to the same f32"
)]
const MAP_HALFSIZE: f32 = 533.333_33 * 64.0 / 2.0;

/// Clamps one generated world coordinate into the map square, half a yard inside the edge — the
/// same bound [`IsValidMapCoord`](https://github.com/cmangos) tests, so a projected point can never
/// be rejected as off-map by the grid code that consumes it. A NaN passes through unchanged, as it
/// does upstream (both `>` and `<` are false for NaN).
///
/// Every point drawn by projecting an angle+distance off an existing position goes through this
/// before it is handed on: `GetRandomPoint`, `MovePositionToFirstCollision` and `GetNearPoint2dAt`
/// all end in a `NormalizeMapCoord` pair.
///
/// upstream: classic/src/game/Maps/GridDefines.h `MaNGOS::NormalizeMapCoord`
pub(crate) fn normalize_map_coord(c: f32) -> f32 {
    /// upstream: the `MAP_HALFSIZE - 0.5` bound `NormalizeMapCoord` clamps to.
    const LIMIT: f32 = MAP_HALFSIZE - 0.5;
    c.clamp(-LIMIT, LIMIT)
}

/// Picks a random point within `radius` yards of (`ox`, `oy`): a uniform angle and distance,
/// clamped into the map square.
///
/// upstream: classic/src/game/MotionGenerators/RandomMovementGenerator.cpp (`_setRandomLocation`)
/// over `WorldObject::GetRandomPoint` (the `NormalizeMapCoord` pair at its tail)
pub(crate) fn pick_wander_point(ox: f32, oy: f32, radius: f32, rng: &mut impl Rng) -> (f32, f32) {
    let angle = rng.random_range(0.0..std::f32::consts::TAU);
    let dist = rng.random_range(0.0..=radius);
    (
        normalize_map_coord(dist.mul_add(angle.cos(), ox)),
        normalize_map_coord(dist.mul_add(angle.sin(), oy)),
    )
}

/// The (x, y) destination for `SCRIPT_COMMAND_MOVE_DYNAMIC`, before the ground-z snap. Each pose
/// is `(position, bounding_radius)`. With `dists[0]` (max distance) zero the source moves to the
/// target's contact point — `dists[2]` (fixed distance) plus both bounding radii, in the
/// target→source direction — or, with `additional`, a bare near-point at the fixed distance.
/// Otherwise it is a random point in the `[dists[1], dists[0]]` annulus around the target, at
/// bearing `o` when non-zero (the additional flag rotates `o` by the source's facing), else a
/// uniform random bearing.
///
/// Both forms end in the [`normalize_map_coord`] clamp their upstream counterparts apply: the
/// contact/near form through `GetNearPoint2dAt`, the annulus form through `GetRandomPoint`.
///
/// upstream: `GetContactPoint` / `GetNearPoint2dAt` / `GetRandomPoint` driven by `MOVE_DYNAMIC`.
pub(crate) fn move_dynamic_xy(
    source: (Position, f32),
    target: (Position, f32),
    dists: [f32; 3],
    o: f32,
    additional: bool,
    rng: &mut impl Rng,
) -> (f32, f32) {
    let (sp, sr) = source;
    let (tp, tr) = target;
    let [max_dist, min_dist, fixed_dist] = dists;
    if max_dist == 0.0 {
        let angle = (sp.y - tp.y).atan2(sp.x - tp.x);
        let dist = if additional {
            fixed_dist
        } else {
            fixed_dist + sr + tr
        };
        (
            normalize_map_coord(dist.mul_add(angle.cos(), tp.x)),
            normalize_map_coord(dist.mul_add(angle.sin(), tp.y)),
        )
    } else {
        let orientation = if additional { sp.orientation + o } else { o };
        let angle = if orientation == 0.0 {
            rng.random_range(0.0..std::f32::consts::TAU)
        } else {
            orientation
        };
        let span = max_dist - min_dist;
        let new_dist = if min_dist == 0.0 {
            rng.random_range(0.0..max_dist)
        } else if span > 0.0 {
            min_dist + rng.random_range(0.0..span)
        } else {
            min_dist
        };
        (
            normalize_map_coord(new_dist.mul_add(angle.cos(), tp.x)),
            normalize_map_coord(new_dist.mul_add(angle.sin(), tp.y)),
        )
    }
}

/// The chase-speed multiplier for a wounded creature at `health_pct` percent health (0.0..=100.0).
/// A creature at or above 30% health chases at full speed (factor `1.0`); below that it slows
/// linearly to roughly half speed at 0% health.
///
/// upstream: `ChaseMovementGenerator` (`init.SetCombatSlowed(1.f - ((30.f -
/// std::min(GetHealthPercent(), 30.f)) * 1.67) / 100)`).
pub(crate) fn wounded_chase_factor(health_pct: f32) -> f32 {
    const WOUNDED_THRESHOLD: f32 = 30.0;
    const SLOW_SLOPE: f32 = 1.67;
    1.0 - ((WOUNDED_THRESHOLD - health_pct.min(WOUNDED_THRESHOLD)) * SLOW_SLOPE) / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `(position, bounding_radius)` pose at (x, y) with the given orientation.
    fn pose_at(x: f32, y: f32, orientation: f32, radius: f32) -> (Position, f32) {
        (
            Position {
                map: 0,
                zone: 0,
                x,
                y,
                z: 0.0,
                orientation,
            },
            radius,
        )
    }

    #[test]
    fn chair_slot_tie_break_prefers_the_later_slot() {
        // Two slots equidistant from a user on the chair centre: the later slot wins the tie.
        // A single-slot bench at the centre with size 1.0, facing 0 (slots run along +Y).
        let seat = closest_chair_slot((0.0, 0.0), 0.0, 1.0, 2, (0.0, 0.0));
        // Slots sit at relative -0.5 and +0.5 along +Y; both 0.5 from the user, later (+0.5) wins.
        assert!(
            (seat.1 - 0.5).abs() < 1e-4,
            "later slot at +0.5 chosen on the tie, got {seat:?}"
        );
    }

    #[test]
    fn chair_slot_falls_back_to_centre_beyond_visibility() {
        // A user 20 yards away (400 sq > 100 visibility threshold) snaps to the chair centre.
        let center = (100.0, 100.0);
        let seat = closest_chair_slot(center, 0.0, 1.0, 1, (120.0, 100.0));
        assert_eq!(seat, center, "out-of-range user keeps the chair centre");
    }

    #[test]
    fn single_file_slots_line_up_behind_the_leader() {
        // Arrange / Act
        let slots = formation_slots(1, 3.0, 3, 1.0);

        // Assert: all directly behind (π), one spread length apart.
        assert_eq!(slots.len(), 3);
        for (k, &(angle, dist)) in slots.iter().enumerate() {
            assert!((angle - std::f32::consts::PI).abs() < 1e-5, "behind");
            #[expect(clippy::cast_precision_loss)]
            let expected = 3.0 * (k as f32 + 1.0);
            assert!((dist - expected).abs() < 1e-5, "{dist} vs {expected}");
        }
    }

    #[test]
    fn linear_paths_walk_there_and_back() {
        // Arrange
        let point = |x: f32| entities::Waypoint {
            orientation: None,
            x,
            y: 0.0,
            z: 0.0,
            point_id: 0,
            script_id: 0,
            wait_ms: 0,
        };
        let base = [point(0.0), point(10.0), point(20.0)];

        // Act
        let cycle = there_and_back(&base);

        // Assert: out 0→10→20, back through 10; the spline closes 10→0.
        let xs: Vec<f32> = cycle.iter().map(|p| p.x).collect();
        assert_eq!(xs, [0.0, 10.0, 20.0, 10.0]);
    }

    #[test]
    fn wander_points_stay_within_the_radius() {
        // Arrange
        let mut rng = rand::rng();
        let (ox, oy, radius) = (100.0_f32, -50.0_f32, 5.0_f32);

        // Act / Assert: every sampled point is inside the spawn circle (small float slack).
        for _ in 0..10_000 {
            let (x, y) = pick_wander_point(ox, oy, radius, &mut rng);
            let dist = (x - ox).hypot(y - oy);
            assert!(
                dist <= radius + 1e-3,
                "point {dist} yd out exceeds radius {radius}"
            );
        }
    }

    #[test]
    fn move_dynamic_contact_point_adds_both_bounding_radii() {
        // Arrange: source due east of the target; contact form (max_dist == 0, no flag).
        let source = pose_at(10.0, 0.0, 0.0, 1.0);
        let target = pose_at(0.0, 0.0, 0.0, 2.0);

        // Act
        let (x, y) = move_dynamic_xy(
            source,
            target,
            [0.0, 0.0, 3.0],
            0.0,
            false,
            &mut rand::rng(),
        );

        // Assert: fixed 3 + source 1 + target 2 = 6 yards toward the source (due east).
        assert!((x - 6.0).abs() < 1e-3, "x = {x}");
        assert!(y.abs() < 1e-3, "y = {y}");
    }

    #[test]
    fn move_dynamic_additional_near_point_ignores_radii() {
        // Arrange: same geometry, but the additional flag means the bare fixed distance.
        let source = pose_at(10.0, 0.0, 0.0, 1.0);
        let target = pose_at(0.0, 0.0, 0.0, 2.0);

        // Act
        let (x, y) = move_dynamic_xy(source, target, [0.0, 0.0, 3.0], 0.0, true, &mut rand::rng());

        // Assert: exactly the fixed distance east, no radii.
        assert!((x - 3.0).abs() < 1e-3, "x = {x}");
        assert!(y.abs() < 1e-3, "y = {y}");
    }

    #[test]
    fn move_dynamic_annulus_point_lands_in_band_at_the_bearing() {
        // Arrange: a bearing of +y (pi/2) so the band is sampled straight north of the target.
        let source = pose_at(0.0, 0.0, 0.0, 1.0);
        let target = pose_at(0.0, 0.0, 0.0, 1.0);
        let bearing = std::f32::consts::FRAC_PI_2;
        let mut rng = rand::rng();

        // Act / Assert: every sample sits in [2, 5] yards, due north (x ~ 0).
        for _ in 0..10_000 {
            let (x, y) = move_dynamic_xy(source, target, [5.0, 2.0, 0.0], bearing, false, &mut rng);
            let dist = x.hypot(y);
            assert!(
                (2.0 - 1e-3..=5.0 + 1e-3).contains(&dist),
                "distance {dist} outside [2, 5]"
            );
            assert!(x.abs() < 1e-3, "x = {x} should be ~0 at a +y bearing");
            assert!(y > 0.0, "y = {y} should be north");
        }
    }

    /// Every point upstream projects off an existing position ends in a `NormalizeMapCoord` pair
    /// that pins it half a yard inside the `MAP_HALFSIZE` edge. `GetRandomPoint`'s tail is the one
    /// `pick_wander_point` stands in for, so a wander draw taken near (or past) the world edge must
    /// come back on the map rather than at a coordinate the grid code calls invalid.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::GetRandomPoint`
    #[test]
    fn wander_points_are_clamped_into_the_map_square() {
        // Arrange: an origin past the world edge, with a radius wide enough that no draw can land
        // back inside — so the assertion does not depend on which angle/distance the rng rolls.
        let limit = MAP_HALFSIZE - 0.5;
        let mut rng = rand::rng();

        // Act / Assert
        for _ in 0..1_000 {
            let (x, y) = pick_wander_point(20_000.0, -20_000.0, 5.0, &mut rng);
            assert!(
                (x - limit).abs() < f32::EPSILON,
                "x {x} should be clamped to +{limit}"
            );
            assert!(
                (y + limit).abs() < f32::EPSILON,
                "y {y} should be clamped to -{limit}"
            );
        }
    }

    /// The `MOVE_DYNAMIC` contact point runs through `GetNearPoint2dAt`, whose tail is the same
    /// `NormalizeMapCoord` pair — in both directions.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::GetNearPoint2dAt`
    #[test]
    fn move_dynamic_contact_points_are_clamped_into_the_map_square() {
        // Arrange: a target 6 yd inside the east edge with the source further east, and its mirror
        // on the west edge. The contact form is deterministic (max_dist == 0).
        let limit = MAP_HALFSIZE - 0.5;
        let east = move_dynamic_xy(
            pose_at(17_100.0, 0.0, 0.0, 1.0),
            pose_at(17_060.0, 0.0, 0.0, 1.0),
            [0.0, 0.0, 20.0],
            0.0,
            true,
            &mut rand::rng(),
        );
        let west = move_dynamic_xy(
            pose_at(-17_100.0, 0.0, 0.0, 1.0),
            pose_at(-17_060.0, 0.0, 0.0, 1.0),
            [0.0, 0.0, 20.0],
            0.0,
            true,
            &mut rand::rng(),
        );

        // Assert: the raw projections are +/-17080, both half a yard outside the map square.
        assert!(
            (east.0 - limit).abs() < f32::EPSILON,
            "east contact {} should be clamped to +{limit}",
            east.0
        );
        assert!(
            (west.0 + limit).abs() < f32::EPSILON,
            "west contact {} should be clamped to -{limit}",
            west.0
        );
    }

    #[test]
    fn wounded_chase_factor_is_full_at_or_above_thirty_percent() {
        // Arrange / Act / Assert: at and above the 30% threshold the creature chases at full speed.
        assert!((wounded_chase_factor(30.0) - 1.0).abs() < f32::EPSILON);
        assert!((wounded_chase_factor(50.0) - 1.0).abs() < f32::EPSILON);
        assert!((wounded_chase_factor(100.0) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn wounded_chase_factor_slows_to_roughly_half_at_zero_health() {
        // Arrange / Act
        let factor = wounded_chase_factor(0.0);

        // Assert: 1 - (30 * 1.67)/100 = 0.499.
        assert!((factor - 0.499).abs() < 0.001, "got {factor}");
    }

    #[test]
    fn wounded_chase_factor_interpolates_below_threshold() {
        // Arrange / Act: at 15% HP the slow is half of the maximum span.
        let factor = wounded_chase_factor(15.0);

        // Assert: 1 - (15 * 1.67)/100 = 0.7495.
        assert!((factor - 0.7495).abs() < 0.001, "got {factor}");
    }
}
