//! Click-picking: the nearest drawn triangle a ray hits. A self-contained Möller–Trumbore test
//! over the scene triangles — a single ray per click, so a linear scan is ample and keeps the tool
//! free of a heavier collision dependency.

use glam::Vec3;

/// The index and world hit-point of the nearest triangle of `tris` that `ray` (origin, unit dir)
/// strikes where
/// `shown(verts, hit)` — so a click skips what the view filters hide (a culled ceiling, geometry
/// above the height clip).
#[must_use]
pub fn pick_visible(
    tris: impl IntoIterator<Item = [Vec3; 3]>,
    origin: Vec3,
    dir: Vec3,
    shown: impl Fn([Vec3; 3], Vec3) -> bool,
) -> Option<(usize, Vec3)> {
    let mut best: Option<(f32, usize)> = None;
    for (i, verts) in tris.into_iter().enumerate() {
        if let Some(dist) = ray_triangle(origin, dir, verts)
            && dist > 1e-3
            && best.is_none_or(|(b, _)| dist < b)
            && shown(verts, origin + dir * dist)
        {
            best = Some((dist, i));
        }
    }
    best.map(|(dist, i)| (i, origin + dir * dist))
}

/// Möller–Trumbore ray/triangle intersection: the ray parameter `t` at the hit, or `None` if the ray
/// misses or is parallel.
#[expect(
    clippy::many_single_char_names,
    reason = "e1/e2/p/q/u/v are the standard Möller–Trumbore edge/barycentric names"
)]
fn ray_triangle(origin: Vec3, dir: Vec3, tri: [Vec3; 3]) -> Option<f32> {
    const EPS: f32 = 1e-7;
    let e1 = tri[1] - tri[0];
    let e2 = tri[2] - tri[0];
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < EPS {
        return None; // ray parallel to the triangle plane.
    }
    let inv_det = 1.0 / det;
    let tvec = origin - tri[0];
    let u = tvec.dot(p) * inv_det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = tvec.cross(e1);
    let v = dir.dot(q) * inv_det;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv_det;
    (t > 0.0).then_some(t)
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use crate::scene::{SOLID_FRONT_CCW, ViewFilter};

    /// A click from above through a room lands on the ceiling unless backface culling or the height
    /// clip hides it — then on the floor, as drawn.
    #[test]
    fn a_click_skips_the_ceiling_the_view_filters_hide() {
        let (a, b, c) = (
            Vec3::new(-10.0, -10.0, 0.0),
            Vec3::new(10.0, -10.0, 0.0),
            Vec3::new(0.0, 10.0, 0.0),
        );
        let up = Vec3::Z * 5.0;
        // Floor front up (counter-clockwise from above), ceiling front down.
        let tris = [[a, b, c], [a + up, c + up, b + up]];
        let eye = Vec3::new(0.0, 0.0, 50.0);
        let hit_z = |filter: ViewFilter| {
            super::pick_visible(tris, eye, -Vec3::Z, |verts, hit| {
                filter.shows(verts, SOLID_FRONT_CCW, hit, eye)
            })
            .map(|(_, hit)| hit.z.round())
        };
        assert_eq!(hit_z(ViewFilter::default()), Some(5.0));
        let culled = ViewFilter {
            cull_back: true,
            clip_z: None,
        };
        assert_eq!(hit_z(culled), Some(0.0));
        let clipped = ViewFilter {
            cull_back: false,
            clip_z: Some(3.0),
        };
        assert_eq!(hit_z(clipped), Some(0.0));
        let below = ViewFilter {
            cull_back: false,
            clip_z: Some(-1.0),
        };
        assert_eq!(hit_z(below), None);
    }
}
