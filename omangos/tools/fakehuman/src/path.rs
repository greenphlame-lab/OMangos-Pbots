//! Movement geometry: distances, facings and the position along a straight-line polyline walked at
//! constant speed. Pure functions, shared by the walk driver ([`crate::session`]) and the mirror's
//! server-spline interpolation ([`crate::mirror`]).

use std::f32::consts::TAU;

/// A position in raw `WoW` yards: x north, y west, z up.
pub type Pos = [f32; 3];

/// Ground distance, ignoring height: what "is the bot next to me" means on uneven terrain.
pub fn distance_2d(a: Pos, b: Pos) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Straight-line distance in all three axes.
pub fn distance_3d(a: Pos, b: Pos) -> f32 {
    let (dx, dy, dz) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// The facing (radians, `0..TAU`, 0 = +x) that looks from `from` toward `to`, as the client's
/// orientation field carries it. A zero-length step keeps facing +x.
pub fn facing(from: Pos, to: Pos) -> f32 {
    normalize_angle((to[1] - from[1]).atan2(to[0] - from[0]))
}

/// `angle` folded into `0..TAU`.
pub fn normalize_angle(angle: f32) -> f32 {
    let folded = angle.rem_euclid(TAU);
    // `rem_euclid` can round up to exactly TAU for tiny negative inputs.
    if folded >= TAU { 0.0 } else { folded }
}

/// The point `yards` ahead of `start` along `facing`, at the same height.
pub fn ahead(start: Pos, facing: f32, yards: f32) -> Pos {
    [
        start[0] + facing.cos() * yards,
        start[1] + facing.sin() * yards,
        start[2],
    ]
}

/// The linear blend of `a` and `b` at `t` (`0.0` = `a`, `1.0` = `b`).
fn lerp(a: Pos, b: Pos, t: f32) -> Pos {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

/// Where a walker is after covering `travelled` yards of a polyline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlongPath {
    pub position: Pos,
    /// The facing of the segment being walked (the last segment's once arrived).
    pub facing: f32,
    /// Index of the segment being walked: segment `i` runs from `points[i]` to `points[i + 1]`.
    pub segment: usize,
    /// The walker has reached the last point.
    pub arrived: bool,
}

/// Total length of a polyline, in yards (3-D, the way a walker covers it).
pub fn length(points: &[Pos]) -> f32 {
    points
        .windows(2)
        .map(|pair| match pair {
            [a, b] => distance_3d(*a, *b),
            _ => 0.0,
        })
        .sum()
}

/// The point `travelled` yards along `points`, clamped to its ends. An empty polyline answers the
/// origin; a single point is already arrived.
pub fn along(points: &[Pos], travelled: f32) -> AlongPath {
    let Some(&first) = points.first() else {
        return AlongPath {
            position: [0.0; 3],
            facing: 0.0,
            segment: 0,
            arrived: true,
        };
    };
    let mut remaining = travelled.max(0.0);
    let mut last_facing = 0.0;
    for (segment, pair) in points.windows(2).enumerate() {
        let [a, b] = pair else { continue };
        let seg_len = distance_3d(*a, *b);
        last_facing = facing(*a, *b);
        if remaining < seg_len {
            return AlongPath {
                position: lerp(*a, *b, remaining / seg_len),
                facing: last_facing,
                segment,
                arrived: false,
            };
        }
        remaining -= seg_len;
    }
    AlongPath {
        position: points.last().copied().unwrap_or(first),
        facing: last_facing,
        segment: points.len().saturating_sub(2),
        arrived: true,
    }
}

/// The point a fraction `t` (`0..=1`) of the way along `points` by arc length: a server spline is
/// time-uniform in arc length, so elapsed / duration is that fraction.
pub fn along_fraction(points: &[Pos], t: f32) -> Pos {
    along(points, length(points) * t.clamp(0.0, 1.0)).position
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Pos, b: Pos) -> bool {
        distance_3d(a, b) < 1e-3
    }

    #[test]
    fn facing_points_along_the_axes() {
        let o = [0.0, 0.0, 0.0];
        assert!((facing(o, [1.0, 0.0, 0.0]) - 0.0).abs() < 1e-6);
        assert!((facing(o, [0.0, 1.0, 0.0]) - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        // Facing -y is 3π/2, not -π/2: the wire orientation is never negative.
        assert!((facing(o, [0.0, -1.0, 0.0]) - 3.0 * std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    }

    #[test]
    fn ahead_moves_along_the_facing() {
        let end = ahead([10.0, 20.0, 5.0], std::f32::consts::FRAC_PI_2, 40.0);
        assert!(close(end, [10.0, 60.0, 5.0]), "{end:?}");
    }

    #[test]
    fn along_walks_each_segment_and_clamps_at_the_end() {
        let points = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]];
        assert!((length(&points) - 20.0).abs() < 1e-5);

        let mid_first = along(&points, 5.0);
        assert!(close(mid_first.position, [5.0, 0.0, 0.0]));
        assert_eq!(mid_first.segment, 0);
        assert!(!mid_first.arrived);

        let mid_second = along(&points, 15.0);
        assert!(close(mid_second.position, [10.0, 5.0, 0.0]));
        assert_eq!(mid_second.segment, 1);

        let past = along(&points, 99.0);
        assert!(past.arrived);
        assert!(close(past.position, [10.0, 10.0, 0.0]));
    }

    #[test]
    fn along_fraction_is_by_arc_length() {
        let points = [[0.0, 0.0, 0.0], [30.0, 0.0, 0.0], [30.0, 10.0, 0.0]];
        assert!(close(along_fraction(&points, 0.75), [30.0, 0.0, 0.0]));
        assert!(close(along_fraction(&points, 2.0), [30.0, 10.0, 0.0]));
    }

    #[test]
    fn degenerate_paths_are_arrived() {
        assert!(along(&[], 3.0).arrived);
        let one = along(&[[1.0, 2.0, 3.0]], 3.0);
        assert!(one.arrived);
        assert!(close(one.position, [1.0, 2.0, 3.0]));
    }

    #[test]
    fn distance_2d_ignores_height() {
        assert!((distance_2d([0.0, 0.0, 0.0], [3.0, 4.0, 100.0]) - 5.0).abs() < 1e-6);
    }
}
