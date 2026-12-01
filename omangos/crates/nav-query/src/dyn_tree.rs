//! The dynamic collision tree: line of sight against *placed game-object models*.
//!
//! The static per-tile [`CollisionBvh`](crate::CollisionBvh) answers for what the map files ship;
//! this answers for what the server spawns. A door that swings shut, an ice block summoned onto a
//! raider — geometry that appears and disappears at runtime and therefore cannot live in the
//! immutable, shared, mmap-backed tile artifacts.
//!
//! It is the counterpart of the reference's `DynamicMapTree` (`Map::m_dyn_tree`), which
//! `Map::IsInLineOfSight` ANDs with the static vmap answer. Structure differs, semantics do not:
//!   - the reference keys a `RegularGrid2D` of BIH trees; we key a uniform XY cell grid of instance
//!     ids and walk the cells a query segment crosses (a 2D DDA), which needs no rebalancing pass —
//!     the reference's `CHECK_TREE_PERIOD` re-balance exists only because a BIH cannot be edited in
//!     place;
//!   - per instance, the reference does `ray.intersectionTime(iBound)` and then transforms the ray
//!     into model space (`iInvRot * (origin - iPos) * iInvScale`) before casting at the shared
//!     `WorldModel`. We do exactly that, against a shared per-model `parry3d` BVH.
//!
//! Model meshes are shared: every ice block on the map points at one [`DynModel`], so N instances
//! cost N transforms, not N meshes. Nothing here holds a navmesh tile, so the runtime's zero-copy
//! mmap residency and its recency-protected eviction are untouched.
//!
//! upstream: classic/src/game/vmap/DynamicTree.cpp `DynamicMapTree` +
//! classic/src/game/vmap/GameObjectModel.cpp `GameObjectModel::intersectRay`

use std::collections::HashMap;
use std::sync::Arc;

use nav_geom::GameObjectMesh;
use parry3d::math::Vector;
use parry3d::partitioning::Bvh;
use parry3d::query::{Ray, RayCast};
use parry3d::shape::Triangle;

use crate::NavPoint;

/// Side of one broadphase cell, in yards. Sized so a 200-yard line-of-sight segment (Sapphiron's
/// Frost Breath radius, `SpellRadius.dbc` row 22) walks a handful of cells, while a cell stays small
/// enough that a crowded city block does not degenerate into a linear scan.
const CELL: f32 = 64.0;

/// Degenerate-segment threshold: a query whose endpoints coincide is trivially clear, matching the
/// reference's `if (!G3D::fuzzyGt(maxDist, 0)) return true;`.
const MIN_SEGMENT: f32 = 1e-4;

/// One display model's collision mesh with its `parry3d` BVH, shared by every instance placed from
/// it — the reference's refcounted `WorldModel` behind `acquireModelInstance`.
pub struct DynModel {
    verts: Vec<Vector>,
    tris: Vec<[u32; 3]>,
    bvh: Bvh,
    /// Model-local bounds, kept so each placement can derive its world AABB without re-walking the
    /// vertices (the reference's `mdl_box`).
    local_min: Vector,
    local_max: Vector,
}

impl DynModel {
    /// Builds a shareable model from an extracted display mesh, or `None` when it has no triangles.
    #[must_use]
    pub fn new(mesh: &GameObjectMesh) -> Option<Self> {
        let (lo, hi) = mesh.bounds()?;
        if mesh.tris.is_empty() {
            return None;
        }
        let verts: Vec<Vector> = mesh
            .verts
            .iter()
            .map(|v| Vector::new(v.x, v.y, v.z))
            .collect();
        let bvh = nav_build::build_bvh(&verts, &mesh.tris);
        Some(Self {
            verts,
            tris: mesh.tris.clone(),
            bvh,
            local_min: Vector::new(lo.x, lo.y, lo.z),
            local_max: Vector::new(hi.x, hi.y, hi.z),
        })
    }

    /// The number of collision triangles.
    #[must_use]
    pub fn triangle_count(&self) -> usize {
        self.tris.len()
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "leaf ids index our own triangle list; vertex indices were range-checked at decode"
    )]
    fn triangle(&self, leaf: u32) -> Triangle {
        let [a, b, c] = self.tris[leaf as usize];
        Triangle::new(
            self.verts[a as usize],
            self.verts[b as usize],
            self.verts[c as usize],
        )
    }
}

/// One placed game-object model: a shared mesh plus this placement's transform and collision state.
///
/// The transform is the reference's exactly — position, uniform scale, and a rotation about Z by the
/// object's orientation ONLY. `GameObjectModel::initialize` builds
/// `Matrix3::fromEulerAnglesZYX(pGo->GetOrientation(), 0, 0)`, so a game object's pitch/roll
/// (`rotation2`/`rotation3`) is ignored by collision even though the client renders it. Replicated
/// as-is.
struct Instance {
    model: Arc<DynModel>,
    position: Vector,
    /// `cos`/`sin` of the *negated* yaw — the world→model rotation, the reference's `iInvRot`.
    inv_cos: f32,
    inv_sin: f32,
    scale: f32,
    inv_scale: f32,
    /// World-space AABB of the placed model (`iBound`), for the broadphase reject.
    world_min: Vector,
    world_max: Vector,
    /// Whether this placement currently collides (`GameObject::IsCollisionEnabled`). A disabled
    /// instance stays in the tree and answers `false` — the reference's `m_model->enable(false)`.
    collision_enabled: bool,
}

impl Instance {
    /// Whether the segment `origin` → `origin + dir * max` hits this placement, and if so at what
    /// distance along it. Mirrors `GameObjectModel::intersectRay`.
    fn cast(&self, origin: Vector, dir: Vector, max: f32) -> Option<f32> {
        // `if (!collision_enabled) return false;`
        if !self.collision_enabled {
            return None;
        }
        // `float time = ray.intersectionTime(iBound); if (time == inf) return false;`
        if !segment_hits_aabb(origin, dir, max, self.world_min, self.world_max) {
            return None;
        }
        // Child bounds are defined in object space:
        // `p = iInvRot * (ray.origin() - iPos) * iInvScale; modRay(p, iInvRot * ray.direction())`.
        let local_origin = self.to_model(origin - self.position) * self.inv_scale;
        let local_dir = self.to_model(dir);
        let ray = Ray::new(local_origin, local_dir);
        // `float distance = MaxDist * iInvScale;` … on hit, `distance *= iScale`.
        let local_max = max * self.inv_scale;
        let model = &self.model;
        let hit = model
            .bvh
            .cast_ray(&ray, local_max, |leaf, best| {
                model.triangle(leaf).cast_local_ray(&ray, best, false)
            })
            .map(|(_, toi)| toi)?;
        Some(hit * self.scale)
    }

    /// Rotates a world-frame vector into model space (`iInvRot * v`): a rotation about Z by the
    /// negated orientation.
    fn to_model(&self, v: Vector) -> Vector {
        Vector::new(
            v.x * self.inv_cos - v.y * self.inv_sin,
            v.x * self.inv_sin + v.y * self.inv_cos,
            v.z,
        )
    }
}

/// Every placed game-object model on one map, queryable by segment.
///
/// Owned by the map (single-threaded, like the rest of the nav stack) — no interior mutability, no
/// locks.
#[derive(Default)]
pub struct DynamicModels {
    /// Placements by the owning game object's raw guid.
    instances: HashMap<u64, Instance>,
    /// Broadphase: cell → the placements whose world AABB overlaps it. A placement appears in every
    /// cell it touches, so a query may test one twice; for a boolean/nearest answer that is
    /// harmless and cheaper than deduplicating.
    cells: HashMap<(i32, i32), Vec<u64>>,
}

impl DynamicModels {
    /// An empty tree.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How many placements are tracked.
    #[must_use]
    pub fn len(&self) -> usize {
        self.instances.len()
    }

    /// Whether nothing is placed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    /// Whether `key` currently has a placement (the reference's `Map::ContainsGameObjectModel`).
    #[must_use]
    pub fn contains(&self, key: u64) -> bool {
        self.instances.contains_key(&key)
    }

    /// Places (or re-places) `key`'s model at `position` with `orientation` radians of yaw and a
    /// uniform `scale`, collision `enabled`.
    ///
    /// Re-inserting an existing key relocates it, which is what the reference's
    /// `UpdateModelPosition` (remove → `Relocate` → insert) amounts to.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::InsertGameObjectModel`
    pub fn insert(
        &mut self,
        key: u64,
        model: Arc<DynModel>,
        position: NavPoint,
        orientation: f32,
        scale: f32,
        enabled: bool,
    ) {
        self.remove(key);
        // A zero/negative scale would make `iInvScale` non-finite; the reference reads
        // `GetObjectScale()`, which is clamped positive by the template loader.
        let scale = if scale > 0.0 { scale } else { 1.0 };
        let position = Vector::new(position.0, position.1, position.2);
        let (sin, cos) = orientation.sin_cos();
        let (world_min, world_max) = world_bounds(&model, position, cos, sin, scale);
        let instance = Instance {
            model,
            position,
            inv_cos: cos,
            inv_sin: -sin,
            scale,
            inv_scale: 1.0 / scale,
            world_min,
            world_max,
            collision_enabled: enabled,
        };
        for cell in cells_of(world_min, world_max) {
            self.cells.entry(cell).or_default().push(key);
        }
        self.instances.insert(key, instance);
    }

    /// Removes `key`'s placement, if any.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::RemoveGameObjectModel`
    pub fn remove(&mut self, key: u64) {
        let Some(instance) = self.instances.remove(&key) else {
            return;
        };
        for cell in cells_of(instance.world_min, instance.world_max) {
            let empty = match self.cells.get_mut(&cell) {
                Some(bucket) => {
                    bucket.retain(|&held| held != key);
                    bucket.is_empty()
                }
                None => false,
            };
            if empty {
                self.cells.remove(&cell);
            }
        }
    }

    /// Turns `key`'s collision on or off in place, leaving it in the tree. Returns whether a
    /// placement was found. This is the reference's `GameObjectModel::enable`, driven by
    /// `GameObject::UpdateCollisionState` — an opened door stops occluding without being removed.
    ///
    /// upstream: classic/src/game/Entities/GameObject.cpp `GameObject::UpdateCollisionState`
    pub fn set_collision_enabled(&mut self, key: u64, enabled: bool) -> bool {
        match self.instances.get_mut(&key) {
            Some(instance) => {
                instance.collision_enabled = enabled;
                true
            }
            None => false,
        }
    }

    /// Whether an unobstructed straight line connects `from` and `to` through the placed models.
    /// A degenerate segment is clear.
    ///
    /// upstream: classic/src/game/vmap/DynamicTree.cpp `DynamicMapTree::isInLineOfSight`
    #[must_use]
    pub fn line_of_sight(&self, from: NavPoint, to: NavPoint) -> bool {
        self.first_hit(from, to).is_none()
    }

    /// Where a straight move `from` → `to` first meets a placed model, or `None` when the leg is
    /// clear (the caller then keeps its own destination).
    ///
    /// `modify_dist` nudges the hit point along the leg exactly as the static
    /// [`CollisionBvh::object_hit_position`](crate::CollisionBvh::object_hit_position) does: a
    /// negative value pulls it back toward the source, collapsing to the source when the obstacle is
    /// nearer than the pull-back.
    ///
    /// upstream: classic/src/game/vmap/DynamicTree.cpp `DynamicMapTree::getObjectHitPos`
    #[must_use]
    pub fn hit_position(&self, from: NavPoint, to: NavPoint, modify_dist: f32) -> Option<NavPoint> {
        let distance = self.first_hit(from, to)?;
        let origin = Vector::new(from.0, from.1, from.2);
        let delta = Vector::new(to.0, to.1, to.2) - origin;
        let length = delta.length();
        if length < MIN_SEGMENT {
            return None;
        }
        let dir = delta / length;
        let hit = origin + dir * distance;
        let result = if modify_dist < 0.0 {
            if (hit - origin).length() > -modify_dist {
                hit + dir * modify_dist
            } else {
                origin
            }
        } else {
            hit + dir * modify_dist
        };
        Some((result.x, result.y, result.z))
    }

    /// The height of the nearest placed-model surface directly below `point` within `max_search`,
    /// or `None` when there is none.
    ///
    /// upstream: classic/src/game/vmap/DynamicTree.cpp `DynamicMapTree::getHeight` (a downward
    /// vertical ray cast; `v.z - maxSearchDist` on a hit, `-G3D::inf()` otherwise)
    #[must_use]
    pub fn height(&self, point: NavPoint, max_search: f32) -> Option<f32> {
        if max_search <= 0.0 {
            return None;
        }
        let below = (point.0, point.1, point.2 - max_search);
        self.first_hit(point, below)
            .map(|distance| point.2 - distance)
    }

    /// The distance along `from` → `to` at which a placed model first blocks it, or `None` when the
    /// segment is clear.
    ///
    /// upstream: classic/src/game/vmap/DynamicTree.cpp `DynamicMapTree::getIntersectionTime`
    #[must_use]
    pub fn first_hit(&self, from: NavPoint, to: NavPoint) -> Option<f32> {
        if self.instances.is_empty() {
            return None;
        }
        let origin = Vector::new(from.0, from.1, from.2);
        let target = Vector::new(to.0, to.1, to.2);
        let delta = target - origin;
        let max = delta.length();
        if max < MIN_SEGMENT {
            return None;
        }
        let dir = delta / max;
        let mut best: Option<f32> = None;
        for cell in SegmentCells::new(from, to) {
            let Some(bucket) = self.cells.get(&cell) else {
                continue;
            };
            for key in bucket {
                let Some(instance) = self.instances.get(key) else {
                    continue;
                };
                let limit = best.unwrap_or(max);
                if let Some(hit) = instance.cast(origin, dir, limit) {
                    best = Some(best.map_or(hit, |current| current.min(hit)));
                }
            }
        }
        best
    }
}

/// The world AABB of a placement: the model's local box, scaled, rotated about Z by the yaw, then
/// translated — the reference's `rotated_bounds + iPos` over the eight corners.
fn world_bounds(
    model: &DynModel,
    position: Vector,
    cos: f32,
    sin: f32,
    scale: f32,
) -> (Vector, Vector) {
    let (lo, hi) = (model.local_min * scale, model.local_max * scale);
    let mut min = Vector::new(f32::MAX, f32::MAX, f32::MAX);
    let mut max = Vector::new(f32::MIN, f32::MIN, f32::MIN);
    for corner in 0..8_u8 {
        let v = Vector::new(
            if corner & 1 == 0 { lo.x } else { hi.x },
            if corner & 2 == 0 { lo.y } else { hi.y },
            if corner & 4 == 0 { lo.z } else { hi.z },
        );
        let rotated = Vector::new(v.x * cos - v.y * sin, v.x * sin + v.y * cos, v.z) + position;
        min = min.min(rotated);
        max = max.max(rotated);
    }
    (min, max)
}

/// The broadphase cell containing world `(x, y)`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "world coordinates are bounded well inside i32 at 64-yard cells"
)]
fn cell_of(x: f32, y: f32) -> (i32, i32) {
    ((x / CELL).floor() as i32, (y / CELL).floor() as i32)
}

/// The world coordinate of a cell index's low edge.
#[expect(
    clippy::cast_precision_loss,
    reason = "cell indices are small integers by construction"
)]
fn cell_origin(index: i32) -> f32 {
    index as f32 * CELL
}

/// Every cell an AABB's XY footprint overlaps.
fn cells_of(min: Vector, max: Vector) -> impl Iterator<Item = (i32, i32)> {
    let (lo_x, lo_y) = cell_of(min.x, min.y);
    let (hi_x, hi_y) = cell_of(max.x, max.y);
    (lo_x..=hi_x).flat_map(move |cx| (lo_y..=hi_y).map(move |cy| (cx, cy)))
}

/// The cells a query segment passes through, in order — a 2D Amanatides–Woo grid walk, so a
/// 200-yard query touches ~4 cells rather than the 16 its bounding rectangle would.
struct SegmentCells {
    cell: (i32, i32),
    last: (i32, i32),
    step: (i32, i32),
    t_max: (f32, f32),
    t_delta: (f32, f32),
    done: bool,
    /// Cells left to visit. A hard stop so a degenerate (NaN / astronomically long) segment can
    /// never spin the map thread: [`MAX_WALK`] cells span more than a whole 64x64-ADT map.
    budget: u32,
}

/// The most cells one query walks. `64 * 533.33 / 64` ≈ 534 cells crosses the whole world, so this
/// is unreachable for any legal segment and exists purely as a fuse.
const MAX_WALK: u32 = 1024;

impl SegmentCells {
    fn new(from: NavPoint, to: NavPoint) -> Self {
        let cell = cell_of(from.0, from.1);
        let last = cell_of(to.0, to.1);
        // Per axis: which way the walk steps, the parameter at which it first crosses a cell
        // boundary, and the parameter span of one whole cell.
        let axis = |start: f32, end: f32, index: i32| -> (i32, f32, f32) {
            let delta = end - start;
            let low = cell_origin(index);
            if delta > 0.0 {
                (1, (low + CELL - start) / delta, CELL / delta)
            } else if delta < 0.0 {
                (-1, (low - start) / delta, CELL / -delta)
            } else {
                (0, f32::INFINITY, f32::INFINITY)
            }
        };
        let (step_x, t_max_x, t_delta_x) = axis(from.0, to.0, cell.0);
        let (step_y, t_max_y, t_delta_y) = axis(from.1, to.1, cell.1);
        Self {
            cell,
            last,
            step: (step_x, step_y),
            t_max: (t_max_x, t_max_y),
            t_delta: (t_delta_x, t_delta_y),
            done: false,
            budget: MAX_WALK,
        }
    }
}

impl Iterator for SegmentCells {
    type Item = (i32, i32);

    fn next(&mut self) -> Option<(i32, i32)> {
        if self.done || self.budget == 0 {
            return None;
        }
        self.budget -= 1;
        let current = self.cell;
        if current == self.last {
            self.done = true;
            return Some(current);
        }
        if self.t_max.0 < self.t_max.1 {
            self.cell.0 += self.step.0;
            self.t_max.0 += self.t_delta.0;
        } else {
            self.cell.1 += self.step.1;
            self.t_max.1 += self.t_delta.1;
        }
        // A non-finite step (both axes stationary) would loop forever; the equality test above
        // normally ends the walk, this is the belt-and-braces stop.
        if !self.t_max.0.is_finite() && !self.t_max.1.is_finite() {
            self.done = true;
        }
        Some(current)
    }
}

/// Whether the segment `origin` → `origin + dir * max` meets the AABB — the slab test standing in
/// for the reference's `G3D::Ray::intersectionTime(AABox)` reject.
fn segment_hits_aabb(origin: Vector, dir: Vector, max: f32, min: Vector, upper: Vector) -> bool {
    let mut enter = 0.0_f32;
    let mut exit = max;
    for axis in 0..3 {
        let (o, d, lo, hi) = (
            component(origin, axis),
            component(dir, axis),
            component(min, axis),
            component(upper, axis),
        );
        if d.abs() < f32::EPSILON {
            if o < lo || o > hi {
                return false;
            }
            continue;
        }
        let (mut near, mut far) = ((lo - o) / d, (hi - o) / d);
        if near > far {
            std::mem::swap(&mut near, &mut far);
        }
        enter = enter.max(near);
        exit = exit.min(far);
        if enter > exit {
            return false;
        }
    }
    true
}

/// One component of a vector by index (parry's `Vector` has no runtime indexing we want to rely on).
fn component(v: Vector, axis: u8) -> f32 {
    match axis {
        0 => v.x,
        1 => v.y,
        _ => v.z,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::Vec3;
    use nav_geom::GameObjectMesh;

    use super::{CELL, DynModel, DynamicModels, SegmentCells};

    /// An axis-aligned box mesh spanning `[-hx, hx] × [-hy, hy] × [lo, hi]` in model space, as 12
    /// triangles — the shape of a summoned ice block, in miniature.
    fn box_mesh(hx: f32, hy: f32, lo: f32, hi: f32) -> GameObjectMesh {
        let verts = vec![
            Vec3::new(-hx, -hy, lo),
            Vec3::new(hx, -hy, lo),
            Vec3::new(hx, hy, lo),
            Vec3::new(-hx, hy, lo),
            Vec3::new(-hx, -hy, hi),
            Vec3::new(hx, -hy, hi),
            Vec3::new(hx, hy, hi),
            Vec3::new(-hx, hy, hi),
        ];
        let tris = vec![
            [0, 1, 2],
            [0, 2, 3], // bottom
            [4, 5, 6],
            [4, 6, 7], // top
            [0, 1, 5],
            [0, 5, 4], // -y
            [2, 3, 7],
            [2, 7, 6], // +y
            [1, 2, 6],
            [1, 6, 5], // +x
            [3, 0, 4],
            [3, 4, 7], // -x
        ];
        GameObjectMesh { verts, tris }
    }

    fn model() -> Arc<DynModel> {
        Arc::new(DynModel::new(&box_mesh(2.0, 2.0, -1.0, 10.0)).expect("box has geometry"))
    }

    #[test]
    fn an_empty_tree_blocks_nothing() {
        let tree = DynamicModels::new();
        assert!(tree.is_empty());
        assert!(tree.line_of_sight((0.0, 0.0, 2.0), (100.0, 0.0, 2.0)));
    }

    #[test]
    fn a_placed_model_blocks_the_line_through_it_and_nothing_else() {
        let mut tree = DynamicModels::new();
        tree.insert(1, model(), (10.0, 0.0, 0.0), 0.0, 1.0, true);

        assert!(
            !tree.line_of_sight((0.0, 0.0, 2.0), (20.0, 0.0, 2.0)),
            "straight through the block"
        );
        assert!(
            tree.line_of_sight((0.0, 10.0, 2.0), (20.0, 10.0, 2.0)),
            "ten yards to the side is clear"
        );
        assert!(
            tree.line_of_sight((0.0, 0.0, 20.0), (20.0, 0.0, 20.0)),
            "over the top is clear"
        );
        assert!(
            tree.line_of_sight((0.0, 0.0, 2.0), (5.0, 0.0, 2.0)),
            "a segment that stops short of the block never reaches it"
        );
    }

    /// The downward height probe lands on a placed model's top within the search distance, and on
    /// nothing beside it, below its reach, or with the model's collision off.
    #[test]
    fn the_height_probe_finds_the_top_of_a_placed_model() {
        let mut tree = DynamicModels::new();
        tree.insert(1, model(), (10.0, 0.0, 0.0), 0.0, 1.0, true);
        let top = tree
            .height((10.0, 0.0, 15.0), 20.0)
            .expect("the box's top is below");
        assert!((top - 10.0).abs() < 1e-4, "{top}");
        assert_eq!(tree.height((10.0, 0.0, 15.0), 4.0), None, "out of reach");
        assert_eq!(tree.height((20.0, 0.0, 15.0), 20.0), None, "beside it");
        tree.set_collision_enabled(1, false);
        assert_eq!(tree.height((10.0, 0.0, 15.0), 20.0), None, "collision off");
    }

    #[test]
    fn removing_a_placement_restores_the_line() {
        let mut tree = DynamicModels::new();
        tree.insert(7, model(), (10.0, 0.0, 0.0), 0.0, 1.0, true);
        assert!(tree.contains(7));
        assert!(!tree.line_of_sight((0.0, 0.0, 2.0), (20.0, 0.0, 2.0)));

        tree.remove(7);
        assert!(!tree.contains(7));
        assert!(tree.is_empty(), "the broadphase is emptied with it");
        assert!(tree.line_of_sight((0.0, 0.0, 2.0), (20.0, 0.0, 2.0)));
    }

    /// `GameObject::UpdateCollisionState` disables the model of an opened door without removing it;
    /// the placement stays tracked but stops occluding.
    #[test]
    fn a_disabled_placement_stays_tracked_but_stops_blocking() {
        let mut tree = DynamicModels::new();
        tree.insert(3, model(), (10.0, 0.0, 0.0), 0.0, 1.0, true);
        assert!(tree.set_collision_enabled(3, false));
        assert_eq!(tree.len(), 1);
        assert!(tree.line_of_sight((0.0, 0.0, 2.0), (20.0, 0.0, 2.0)));
        assert!(tree.set_collision_enabled(3, true));
        assert!(!tree.line_of_sight((0.0, 0.0, 2.0), (20.0, 0.0, 2.0)));
        assert!(
            !tree.set_collision_enabled(999, true),
            "an unknown key reports no placement"
        );
    }

    /// Yaw and scale go through the reference's transform: a long, thin slab turned 90° blocks a
    /// line its unrotated self would miss, and doubling the scale widens its reach.
    #[test]
    fn the_placement_transform_applies_yaw_and_scale() {
        let slab = Arc::new(DynModel::new(&box_mesh(1.0, 8.0, -1.0, 6.0)).expect("slab"));
        let probe = |orientation: f32, scale: f32| {
            let mut tree = DynamicModels::new();
            tree.insert(
                1,
                Arc::clone(&slab),
                (0.0, 0.0, 0.0),
                orientation,
                scale,
                true,
            );
            // A line running along +x, offset 6 yards in y: only reachable if the slab's long axis
            // (model +y, half-length 8) has been turned onto x… no — offset in y is covered by the
            // unrotated slab and missed once it is turned. Probe both.
            (
                tree.line_of_sight((-20.0, 6.0, 2.0), (20.0, 6.0, 2.0)),
                tree.line_of_sight((6.0, -20.0, 2.0), (6.0, 20.0, 2.0)),
            )
        };
        let (along_x, along_y) = probe(0.0, 1.0);
        assert!(!along_x, "unrotated, the slab reaches y = 6");
        assert!(along_y, "unrotated, it does not reach x = 6");

        let (along_x, along_y) = probe(std::f32::consts::FRAC_PI_2, 1.0);
        assert!(along_x, "turned 90°, it no longer reaches y = 6");
        assert!(!along_y, "turned 90°, it now reaches x = 6");

        // Scale 2 doubles the half-width (1 → 2), so a line at x = 1.5 that missed now hits.
        let mut tree = DynamicModels::new();
        tree.insert(1, Arc::clone(&slab), (0.0, 0.0, 0.0), 0.0, 1.0, true);
        assert!(tree.line_of_sight((1.5, -20.0, 2.0), (1.5, 20.0, 2.0)));
        tree.insert(1, Arc::clone(&slab), (0.0, 0.0, 0.0), 0.0, 2.0, true);
        assert!(!tree.line_of_sight((1.5, -20.0, 2.0), (1.5, 20.0, 2.0)));
    }

    /// Re-inserting the same key relocates rather than duplicating — the reference's
    /// `UpdateModelPosition` (remove → relocate → insert).
    #[test]
    fn reinserting_a_key_relocates_it() {
        let mut tree = DynamicModels::new();
        tree.insert(1, model(), (10.0, 0.0, 0.0), 0.0, 1.0, true);
        tree.insert(1, model(), (10.0, 200.0, 0.0), 0.0, 1.0, true);
        assert_eq!(tree.len(), 1);
        assert!(
            tree.line_of_sight((0.0, 0.0, 2.0), (20.0, 0.0, 2.0)),
            "the old spot is clear"
        );
        assert!(
            !tree.line_of_sight((0.0, 200.0, 2.0), (20.0, 200.0, 2.0)),
            "the new spot blocks"
        );
    }

    /// The broadphase must not lose a placement whose model straddles a cell boundary, nor let a
    /// query that crosses many cells skip one.
    #[test]
    fn the_broadphase_walk_finds_placements_across_cell_boundaries() {
        let mut tree = DynamicModels::new();
        // Straddling the cell boundary at x = CELL.
        tree.insert(1, model(), (CELL, 0.0, 0.0), 0.0, 1.0, true);
        // Far down the segment, several cells away.
        tree.insert(2, model(), (CELL * 3.5, 0.0, 0.0), 0.0, 1.0, true);
        assert!(
            !tree.line_of_sight((CELL - 10.0, 0.0, 2.0), (CELL + 10.0, 0.0, 2.0)),
            "a straddling placement is found from either side"
        );
        assert!(
            !tree.line_of_sight((0.0, 0.0, 2.0), (CELL * 4.0, 0.0, 2.0)),
            "a long segment finds the far placement"
        );
        // A diagonal segment that passes between the two placements stays clear.
        assert!(tree.line_of_sight((0.0, 60.0, 2.0), (CELL * 4.0, 90.0, 2.0)));
    }

    #[test]
    fn the_segment_walk_starts_at_the_source_and_ends_at_the_destination() {
        let cells: Vec<(i32, i32)> = SegmentCells::new((5.0, 5.0, 0.0), (CELL * 3.0, 5.0, 0.0))
            .take(64)
            .collect();
        assert_eq!(cells.first(), Some(&(0, 0)));
        assert_eq!(cells.last(), Some(&(3, 0)));
        assert!(
            cells.len() <= 5,
            "no more cells than the span, got {cells:?}"
        );
        // A segment inside one cell yields exactly that cell.
        let single: Vec<(i32, i32)> = SegmentCells::new((1.0, 1.0, 0.0), (2.0, 2.0, 0.0)).collect();
        assert_eq!(single, vec![(0, 0)]);
    }

    /// Characterises the cost of the query that runs **per gathered target** inside an area-spell
    /// line-of-sight filter, at three placement counts: a raid room (8 ice blocks + doors), a busy
    /// instance (500) and a whole continent's worth of modelled game objects (5000).
    ///
    /// Ignored: it is a measurement, not an assertion. Run with
    /// `cargo test -p nav-query --release dynamic_tree_query_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "a timing characterisation, not an assertion"]
    #[expect(
        clippy::disallowed_macros,
        clippy::cast_precision_loss,
        reason = "an ignored diagnostic: eprintln for --nocapture output"
    )]
    fn dynamic_tree_query_cost() {
        // Sapphiron's Frost Breath radius (`SpellRadius.dbc` row 22) — the longest segment any AoE
        // gather in 1.12 casts.
        const RADIUS: f32 = 200.0;
        // A 40-man raid: the gather runs one segment query per candidate.
        const TARGETS: usize = 40;

        let model = model();
        for placements in [8_usize, 500, 5000] {
            let mut tree = DynamicModels::new();
            // Scatter the placements over a 1000 x 1000 yard patch centred on the caster — the
            // scale of a raid wing or a city district — so the local density the walk actually sees
            // is realistic rather than clumped off to one side.
            let mut seed = 0x2545_F491_4F6C_DD1D_u64;
            let mut next = move || {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 11) as f32 / ((1_u64 << 53) as f32) * 1000.0
            };
            for i in 0..placements {
                let (x, y) = (next(), next());
                tree.insert(i as u64, Arc::clone(&model), (x, y, 0.0), 0.0, 1.0, true);
            }
            let source = (500.0, 500.0, 2.0);
            let started = std::time::Instant::now();
            let rounds = 200_usize;
            let mut blocked = 0_u32;
            for round in 0..rounds {
                for t in 0..TARGETS {
                    let angle = (round * TARGETS + t) as f32 * 0.031;
                    let to = (
                        source.0 + RADIUS * angle.cos(),
                        source.1 + RADIUS * angle.sin(),
                        2.0,
                    );
                    if !tree.line_of_sight(source, to) {
                        blocked += 1;
                    }
                }
            }
            let per_query = started.elapsed().as_secs_f64() / (rounds * TARGETS) as f64;
            eprintln!(
                "placements {placements:>5}: {:>7.3} us per target query, \
                 {:>7.2} us per 40-target gather ({blocked} blocked)",
                per_query * 1e6,
                per_query * 1e6 * TARGETS as f64,
            );
        }
    }

    #[test]
    fn the_first_hit_is_the_nearest_placement() {
        let mut tree = DynamicModels::new();
        tree.insert(1, model(), (40.0, 0.0, 0.0), 0.0, 1.0, true);
        tree.insert(2, model(), (10.0, 0.0, 0.0), 0.0, 1.0, true);
        let hit = tree
            .first_hit((0.0, 0.0, 2.0), (60.0, 0.0, 2.0))
            .expect("blocked");
        assert!(
            (hit - 8.0).abs() < 0.01,
            "the near block's face is 8 yards out, got {hit}"
        );
    }
}
