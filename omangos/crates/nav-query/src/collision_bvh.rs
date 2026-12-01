//! Line-of-sight and indoor queries over a tile's collision geometry, via a parry3d BVH.
//!
//! Replaces namigator's `Ray::IntersectBoundingBox` (the #1 world-tick CPU site under bot load).
//! The BVH is built once when the tile loads; each query is a filtered ray cast.
//!
//! Crucially, line of sight rays against **placed model geometry only** — never the ADT terrain
//! surface, which does not exist in the reference's vmap tree at all. Whether M2 doodads are part of
//! that set is the caller's `ignore_m2` choice, exactly as the reference's `ignoreM2Model` parameter
//! threads from `Map::IsInLineOfSight` down to `WorldModel::IntersectRay`'s
//! `if (ignoreM2Model && (modelFlags & MOD_M2)) return false;`. Namigator's `LineOfSight` hard-codes
//! `doodads = false`; CMaNGOS does not, and it is CMaNGOS we port. Indoor probes always consider
//! doodads but still ignore terrain. Fails open (a query we cannot answer counts as visible),
//! matching the facade contract.
//!
//! Coordinates need no axis remap here: line of sight works in the server frame `(x, y, z)`
//! directly (the navmesh query does its Recast↔server conversion at load, in `poly_mesh`). We build
//! parry's `Vector` (its glam `Vec3`) straight from the server coordinates.
//!
//! upstream(dep): namigator `pathfind/Map.cpp` (`LineOfSight`, `IsInraw`).

use nav_build::{CollisionData, decode_collision_bvh};
use nav_geom::{NO_WMO_GROUP, NO_WMO_LIQUID, TriTag, WmoGroupArea, WmoLiquidVolume};
use parry3d::math::Vector;
use parry3d::partitioning::Bvh;
use parry3d::query::{Ray, RayCast};
use parry3d::shape::Triangle;

use crate::{NavPoint, QueryError};

/// How far down `is_indoors` searches for a surface, in yards. A WMO floor is always within this.
const INDOOR_PROBE_DEPTH: f32 = 500.0;
/// Degenerate-segment threshold: endpoints closer than this are trivially visible.
const MIN_SEGMENT: f32 = 1e-4;

/// What a downward area probe found under a point: the WMO group's `WMOAreaTable.dbc` key, its
/// `MOGP` flags, and the world height of the surface that was hit.
///
/// The reference's `VMapManager2::getAreaInfo` writes exactly these out-parameters
/// (`flags`, `adtId`, `rootId`, `groupId`, and `z` overwritten with the hit's `ground_Z`).
///
/// upstream: classic/src/game/vmap/ModelInstance.h [`AreaInfo`]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AreaInfo {
    /// The hit group's `WMOAreaTable.dbc` key — `rootId` / `adtId` / `groupId` in the reference's
    /// naming.
    pub group: WmoGroupArea,
    /// The world Z of the surface that was hit — the reference's `AreaInfo::ground_Z`, which
    /// `TerrainInfo::GetAreaInfo` compares against the terrain grid height.
    pub ground_z: f32,
}

impl AreaInfo {
    /// Whether the hit group is an OUTDOOR group (`MOGP` flag `0x8000`).
    ///
    /// upstream: classic/src/game/Maps/GridMap.cpp `IsOutdoorWMO`
    #[must_use]
    pub const fn is_outdoors(&self) -> bool {
        self.group.mogp_flags & MOGP_OUTDOOR != 0
    }
}

/// `MOGP` flag `0x8000`: the group is OUTDOOR.
const MOGP_OUTDOOR: u32 = 0x8000;

/// What a downward liquid probe found under a point — the three out-parameters
/// `VMapManager2::GetLiquidLevel` fills in.
///
/// It is returned whenever a WMO group sits below the point, *even when that group carries no
/// liquid*, because the reference writes `floor` and `type` through their references before its mask
/// check can make it answer `false` — and the caller's `GridMap` fallback then compares against that
/// overwritten floor.
///
/// upstream: classic/src/game/vmap/VMapManager2.cpp [`VMapManager2::GetLiquidLevel`]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiquidInfo {
    /// The hit group's `LiquidType.dbc` entry, or `0` when it has no liquid at all
    /// (`GroupModel::GetLiquidType`'s null-`iLiquid` answer).
    pub liquid_type: u32,
    /// The world Z of the WMO surface below the point — the reference's `floor` out-parameter,
    /// written from `LocationInfo::ground_Z`.
    pub floor: f32,
    /// The liquid surface height, or `None` when the group's grid does not cover this XY (or it has
    /// no grid). `None` is exactly the reference answering `false` after having written `floor`.
    pub level: Option<f32>,
}

/// One tile's collision geometry indexed by a parry3d BVH, answering line-of-sight and indoor
/// queries.
pub struct CollisionBvh {
    verts: Vec<Vector>,
    tris: Vec<[u32; 3]>,
    tags: Vec<TriTag>,
    /// Every placed WMO group whose triangles this tile holds, indexed by
    /// [`tri_groups`](Self::tri_groups).
    groups: Vec<WmoGroupArea>,
    /// Per-triangle index into [`groups`](Self::groups), or [`NO_WMO_GROUP`].
    tri_groups: Vec<u32>,
    /// This tile's WMO liquid volumes.
    liquids: Vec<WmoLiquidVolume>,
    /// Per-group index into [`liquids`](Self::liquids), or [`NO_WMO_LIQUID`]; `groups.len()` long.
    /// Built at load so the probe is an index, not a scan — the reference reads the liquid straight
    /// off the `GroupModel` it hit.
    group_liquids: Vec<u32>,
    bvh: Bvh,
}

impl CollisionBvh {
    /// Builds a `CollisionBvh` from a `.navbvh` payload, using the file's **pre-built** BVH tree when
    /// present (~12 ms to deserialize) and only rebuilding it (~220 ms) for legacy geometry-only tiles.
    ///
    /// # Errors
    /// Returns [`QueryError::Format`] if the bytes are not a valid collision artifact.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, QueryError> {
        let (data, prebuilt) =
            decode_collision_bvh(bytes).map_err(|err| QueryError::Format(err.to_string()))?;
        Ok(Self::assemble(&data, prebuilt))
    }

    /// Builds a BVH by rebuilding the tree from already-decoded geometry (the slow path — prefer
    /// [`from_bytes`], which reuses the extractor's serialized tree).
    #[must_use]
    pub fn from_data(data: &CollisionData) -> Self {
        Self::assemble(data, None)
    }

    /// Assembles the resident tile, reusing `prebuilt` when its leaf set matches the geometry and
    /// otherwise rebuilding via the canonical [`nav_build::build_bvh`] (the single source of the
    /// leaf-id ↔ triangle-index convention the casts below rely on).
    fn assemble(data: &CollisionData, prebuilt: Option<Bvh>) -> Self {
        let verts: Vec<Vector> = data
            .verts
            .iter()
            .map(|v| Vector::new(v[0], v[1], v[2]))
            .collect();
        let tags: Vec<TriTag> = data.tags.iter().map(|&b| TriTag::from_bits(b)).collect();
        let bvh = match prebuilt {
            // Leaf ids index our triangle list directly; a tree whose leaf count disagrees with the
            // geometry could return an out-of-range index, so fall back to a fresh build.
            Some(bvh) if bvh.leaf_count() as usize == data.tris.len() => bvh,
            Some(_) => {
                tracing::warn!("prebuilt .navbvh tree leaf count != triangle count; rebuilding");
                nav_build::build_bvh(&verts, &data.tris)
            }
            None => nav_build::build_bvh(&verts, &data.tris),
        };
        let mut group_liquids = vec![NO_WMO_LIQUID; data.groups.len()];
        for (index, volume) in data.liquids.iter().enumerate() {
            if let Some(slot) = group_liquids.get_mut(volume.group as usize) {
                *slot = u32::try_from(index).unwrap_or(NO_WMO_LIQUID);
            }
        }
        Self {
            verts,
            tris: data.tris.clone(),
            tags,
            groups: data.groups.clone(),
            tri_groups: data.tri_groups.clone(),
            liquids: data.liquids.clone(),
            group_liquids,
            bvh,
        }
    }

    /// The number of collision triangles.
    #[must_use]
    pub fn triangle_count(&self) -> usize {
        self.tris.len()
    }

    /// Whether an unobstructed straight line connects `from` and `to`. A degenerate segment is
    /// visible.
    ///
    /// `ignore_m2` is the reference's `ignoreM2Model`: with it set only WMO geometry blocks; with it
    /// clear (the reference's *default*) M2 doodads block too. Terrain never participates either way
    /// — the reference's static tree holds placed models only, and our tile carries terrain as
    /// [`TriTag::TERRAIN`] purely for the height probe.
    ///
    /// upstream: classic/src/game/vmap/MapTree.cpp `StaticMapTree::isInLineOfSight` →
    /// classic/src/game/vmap/WorldModel.cpp `WorldModel::IntersectRay`
    #[must_use]
    pub fn line_of_sight(&self, from: NavPoint, to: NavPoint, ignore_m2: bool) -> bool {
        let Some((ray, len)) = segment(from, to) else {
            return true;
        };
        self.cast(&ray, len, occluders(ignore_m2)).is_none()
    }

    /// Whether `point` is inside an indoor WMO group: the nearest surface directly below it (WMO or
    /// doodad, ignoring terrain) belongs to an indoor group. Returns `Some(false)` when nothing is
    /// below. Mirrors namigator's `is_indoor` (a downward `RayCast` with `doodads = true`).
    #[must_use]
    pub fn is_indoors(&self, point: NavPoint) -> Option<bool> {
        let ray = Ray::new(self::point(point), Vector::new(0.0, 0.0, -1.0));
        match self.cast(&ray, INDOOR_PROBE_DEPTH, |tag| !tag.is_terrain()) {
            Some((leaf, _)) => Some(self.tag(leaf).is_indoor()),
            None => Some(false),
        }
    }

    /// The `WMOAreaTable.dbc` key of the WMO group `point` sits inside, or `None` when no building
    /// surface is below it.
    ///
    /// The reference reaches this through four layers — `StaticMapTree::getAreaInfo` walks the model
    /// instances whose bounds contain the point, `ModelInstance::intersectPoint` skips `MOD_M2` and
    /// transforms into model space, `WorldModel::IntersectPoint` walks the group tree, and
    /// `GroupModel::IsInsideObject` casts *straight down* from the point and reports a hit plus its
    /// distance. Every layer then keeps the hit nearest below the point (`WModelAreaCallback` keeps
    /// the smallest `zDist`; `intersectPoint` keeps the largest `ground_Z`, which is the same
    /// ordering). Our tile is one flat world-space soup with the group recorded per triangle, so the
    /// whole chain collapses into a single downward cast that keeps the nearest WMO triangle — the
    /// same surface, found in one traversal instead of four.
    ///
    /// M2 doodads never participate, matching `intersectPoint`'s `if (flags & MOD_M2) return;`
    /// ("M2 files don't contain area info, only WMO files"), and terrain never does because it is not
    /// vmap geometry at all.
    ///
    /// upstream: classic/src/game/vmap/MapTree.cpp `StaticMapTree::getAreaInfo` →
    /// classic/src/game/vmap/ModelInstance.cpp `ModelInstance::intersectPoint` →
    /// classic/src/game/vmap/WorldModel.cpp `WorldModel::IntersectPoint` / `GroupModel::IsInsideObject`
    #[must_use]
    pub fn area_info(&self, point: NavPoint) -> Option<AreaInfo> {
        let ray = Ray::new(self::point(point), Vector::new(0.0, 0.0, -1.0));
        let (leaf, dist) = self.cast(&ray, INDOOR_PROBE_DEPTH, TriTag::is_wmo)?;
        Some(AreaInfo {
            group: self.group(leaf)?,
            ground_z: point.2 - dist,
        })
    }

    /// The liquid the WMO group below `point` carries, or `None` when no building surface is below
    /// it at all.
    ///
    /// The reference's `VMapManager2::GetLiquidLevel` is `StaticMapTree::GetLocationInfo` — the same
    /// "nearest group below" walk `getAreaInfo` does, differing only in that it keeps the whole
    /// `GroupModel` rather than its area triple — followed by `WmoLiquid::GetLiquidHeight` on that
    /// group's grid, with the point transformed into model space. Our tile collapses the walk into
    /// one downward cast against the WMO triangles (see [`area_info`](Self::area_info) for why that
    /// is the same surface), and the volume carries the placement's world→model matrix.
    ///
    /// Answers `Some` with `level: None` when the group has no liquid over this XY: the reference
    /// has already written its `floor` and `type` out-parameters by that point, and its caller's
    /// `GridMap` fallback reads the overwritten floor.
    ///
    /// upstream: classic/src/game/vmap/VMapManager2.cpp [`VMapManager2::GetLiquidLevel`] →
    /// classic/src/game/vmap/ModelInstance.cpp [`ModelInstance::GetLiquidLevel`] →
    /// classic/src/game/vmap/WorldModel.cpp [`WmoLiquid::GetLiquidHeight`]
    #[must_use]
    pub fn liquid_level(&self, point: NavPoint) -> Option<LiquidInfo> {
        let ray = Ray::new(self::point(point), Vector::new(0.0, 0.0, -1.0));
        let (leaf, dist) = self.cast(&ray, INDOOR_PROBE_DEPTH, TriTag::is_wmo)?;
        let floor = point.2 - dist;
        let Some(volume) = self.liquid(leaf) else {
            // A group below, but no liquid on it: `GetLiquidType()` answers 0 and `GetLiquidLevel`
            // answers false — after `floor` is already written.
            return Some(LiquidInfo {
                liquid_type: 0,
                floor,
                level: None,
            });
        };
        Some(LiquidInfo {
            liquid_type: volume.grid.liquid_type,
            floor,
            level: volume.level_at(glam::Vec3::new(point.0, point.1, point.2)),
        })
    }

    /// The liquid volume of the WMO group a triangle belongs to, or `None` when it has none.
    fn liquid(&self, leaf: u32) -> Option<&WmoLiquidVolume> {
        let group = *self.tri_groups.get(leaf as usize)?;
        let index = *self.group_liquids.get(group as usize)?;
        if index == NO_WMO_LIQUID {
            return None;
        }
        self.liquids.get(index as usize)
    }

    /// The WMO group a triangle belongs to, or `None` for terrain / an M2 doodad, or for a tile
    /// extracted before the group table existed.
    fn group(&self, leaf: u32) -> Option<WmoGroupArea> {
        let index = *self.tri_groups.get(leaf as usize)?;
        if index == NO_WMO_GROUP {
            return None;
        }
        self.groups.get(index as usize).copied()
    }

    /// Where a straight move `from`→`to` first meets an obstacle, or `None` when the leg is clear
    /// (the caller keeps its own destination — the reference's "result pos is the dest pos").
    ///
    /// `modify_dist` nudges the hit point along the leg: a negative value pulls it *back* toward the
    /// source (so a charge stops short of the wall rather than inside it) and collapses to the source
    /// itself when the obstacle is nearer than the pull-back; a positive value pushes past it.
    ///
    /// This always casts against **vmap geometry**, WMO *and* doodads: `getObjectHitPos` takes no
    /// `ignoreM2Model` at all, so it is the `false` arm unconditionally — the same filter
    /// [`line_of_sight`](Self::line_of_sight) uses when its caller leaves `ignore_m2` clear. Terrain is
    /// excluded because it is not vmap geometry at all (the reference's static tree holds only placed
    /// models); our tile carries it as [`TriTag::TERRAIN`] triangles for the height probe, so it is
    /// filtered here.
    ///
    /// upstream: classic/src/game/vmap/MapTree.cpp `StaticMapTree::getObjectHitPos`
    #[must_use]
    pub fn object_hit_position(
        &self,
        from: NavPoint,
        to: NavPoint,
        modify_dist: f32,
    ) -> Option<NavPoint> {
        // A degenerate leg cannot hit anything (the reference's `maxDist < 1e-10` guard, which also
        // returns the destination unchanged).
        let (ray, max) = segment(from, to)?;
        let (_, dist) = self.cast(&ray, max, occluders(false))?;
        let origin = point(from);
        let hit = origin + ray.dir * dist;
        let result = if modify_dist < 0.0 {
            if (hit - origin).length() > -modify_dist {
                hit + ray.dir * modify_dist
            } else {
                origin
            }
        } else {
            hit + ray.dir * modify_dist
        };
        Some((result.x, result.y, result.z))
    }

    /// The height of the nearest **vmap** surface (a placed WMO or M2 doodad, never terrain)
    /// directly below `point` within `max_search`, or `None` when there is none. A **negative**
    /// `max_search` reads upward instead over `|max_search|`.
    ///
    /// The reference's static tree holds only placed models (the terrain is the `.map` grid, which
    /// `TerrainInfo::GetHeightStatic` reconciles this against), and its height ray leaves
    /// `ignoreM2Model` at its `false` default — the same filter
    /// [`object_hit_position`](Self::object_hit_position) casts with.
    ///
    /// upstream: classic/src/game/vmap/MapTree.cpp `StaticMapTree::getHeight`
    /// (`getIntersectionTime(ray, maxDist)`: `pStopAtFirstHit = false`, `ignoreM2Model = false`)
    #[must_use]
    pub fn vmap_height(&self, point: NavPoint, max_search: f32) -> Option<f32> {
        let up = max_search < 0.0;
        let dir = Vector::new(0.0, 0.0, if up { 1.0 } else { -1.0 });
        let ray = Ray::new(self::point(point), dir);
        let (_, dist) = self.cast(&ray, max_search.abs(), occluders(false))?;
        Some(if up { point.2 + dist } else { point.2 - dist })
    }

    /// Diagnostic: the tag and distance of the first triangle blocking the line of sight `from`→`to`
    /// under the same `ignore_m2` filter [`line_of_sight`](Self::line_of_sight) uses, or `None` if
    /// clear. Used by the A/B validation to categorise occluders.
    #[must_use]
    pub fn first_hit(
        &self,
        from: NavPoint,
        to: NavPoint,
        ignore_m2: bool,
    ) -> Option<(TriTag, f32)> {
        let (ray, len) = segment(from, to)?;
        self.cast(&ray, len, occluders(ignore_m2))
            .map(|(leaf, toi)| (self.tag(leaf), toi))
    }

    /// Casts a ray against the BVH, considering only triangles for which `participates` is true,
    /// returning the closest hit `(triangle index, distance)` or `None`.
    fn cast(
        &self,
        ray: &Ray,
        max: f32,
        participates: impl Fn(TriTag) -> bool,
    ) -> Option<(u32, f32)> {
        self.bvh.cast_ray(ray, max, |leaf, best| {
            if !participates(self.tag(leaf)) {
                return None;
            }
            self.triangle(leaf).cast_local_ray(ray, best, false)
        })
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "leaf ids are BVH-internal triangle indices we supplied; always in range"
    )]
    fn tag(&self, leaf: u32) -> TriTag {
        self.tags[leaf as usize]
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

fn point(p: NavPoint) -> Vector {
    Vector::new(p.0, p.1, p.2)
}

/// The triangle filter one line-of-sight cast uses: placed models only (terrain is never vmap
/// geometry), minus the M2 doodads when `ignore_m2`.
///
/// upstream: classic/src/game/vmap/WorldModel.cpp `WorldModel::IntersectRay`
/// (`if (ignoreM2Model && (modelFlags & MOD_M2)) return false;`)
fn occluders(ignore_m2: bool) -> impl Fn(TriTag) -> bool {
    move |tag| !(tag.is_terrain() || (ignore_m2 && tag.is_m2()))
}

/// Builds a normalized ray + length for the segment `from`→`to`, or `None` if degenerate.
fn segment(from: NavPoint, to: NavPoint) -> Option<(Ray, f32)> {
    let (origin, target) = (point(from), point(to));
    let delta = target - origin;
    let len = delta.length();
    if len < MIN_SEGMENT {
        return None;
    }
    Some((Ray::new(origin, delta / len), len))
}

#[cfg(test)]
mod tests {
    use nav_build::CollisionData;
    use nav_geom::TriTag;

    use super::CollisionBvh;

    /// Appends an axis-parallel quad (two triangles) with a tag and no WMO group.
    fn quad(data: &mut CollisionData, corners: [[f32; 3]; 4], tag: TriTag) {
        grouped_quad(data, corners, tag, nav_geom::NO_WMO_GROUP);
    }

    /// Appends an axis-parallel quad (two triangles) belonging to `group`.
    fn grouped_quad(data: &mut CollisionData, corners: [[f32; 3]; 4], tag: TriTag, group: u32) {
        let base = u32::try_from(data.verts.len()).expect("small");
        data.verts.extend_from_slice(&corners);
        data.tris.push([base, base + 1, base + 2]);
        data.tris.push([base, base + 2, base + 3]);
        data.tags.push(tag.bits());
        data.tags.push(tag.bits());
        data.tri_groups.push(group);
        data.tri_groups.push(group);
    }

    fn scene() -> CollisionBvh {
        let mut data = CollisionData::default();
        // A blocking WMO wall at x=5, across y in [-10,10], z in [0,10].
        quad(
            &mut data,
            [
                [5.0, -10.0, 0.0],
                [5.0, 10.0, 0.0],
                [5.0, 10.0, 10.0],
                [5.0, -10.0, 10.0],
            ],
            TriTag::WMO,
        );
        // An M2 panel at x=5 but offset to y≈20 — blocking unless the caller sets `ignore_m2`.
        quad(
            &mut data,
            [
                [5.0, 15.0, 0.0],
                [5.0, 25.0, 0.0],
                [5.0, 25.0, 10.0],
                [5.0, 15.0, 10.0],
            ],
            TriTag::M2,
        );
        // An indoor floor under (0,0,·) and a terrain floor under (0,40,·).
        quad(
            &mut data,
            [
                [-5.0, -5.0, 1.0],
                [5.0, -5.0, 1.0],
                [5.0, 5.0, 1.0],
                [-5.0, 5.0, 1.0],
            ],
            TriTag::WMO.indoor(),
        );
        quad(
            &mut data,
            [
                [-5.0, 35.0, 1.0],
                [5.0, 35.0, 1.0],
                [5.0, 45.0, 1.0],
                [-5.0, 45.0, 1.0],
            ],
            TriTag::TERRAIN,
        );
        CollisionBvh::from_data(&data)
    }

    /// A two-storey building: an indoor lower group at z=1 and an outdoor roof group at z=20, each
    /// carrying its own `WMOAreaTable` triple, plus a terrain floor and an M2 shelf off to the side.
    /// Stands in for the real Ironforge case — a WMO whose interior area id the flat ADT grid does
    /// not carry at all.
    fn area_scene() -> (CollisionBvh, nav_geom::WmoGroupArea, nav_geom::WmoGroupArea) {
        use nav_geom::WmoGroupArea;
        let interior = WmoGroupArea {
            root_wmo_id: 208,
            name_set_id: 0,
            group_wmo_id: 3550,
            mogp_flags: 0x2000, // indoor
        };
        let roof = WmoGroupArea {
            root_wmo_id: 208,
            name_set_id: 0,
            group_wmo_id: 3551,
            mogp_flags: 0x8000, // outdoor
        };
        let mut data = CollisionData::default();
        data.groups.push(interior);
        data.groups.push(roof);
        let slab = |z: f32| {
            [
                [-5.0, -5.0, z],
                [5.0, -5.0, z],
                [5.0, 5.0, z],
                [-5.0, 5.0, z],
            ]
        };
        grouped_quad(&mut data, slab(1.0), TriTag::WMO.indoor(), 0);
        grouped_quad(&mut data, slab(20.0), TriTag::WMO, 1);
        // Bare terrain and a doodad shelf, neither of which the reference's probe can hit.
        quad(
            &mut data,
            [
                [-5.0, 35.0, 1.0],
                [5.0, 35.0, 1.0],
                [5.0, 45.0, 1.0],
                [-5.0, 45.0, 1.0],
            ],
            TriTag::TERRAIN,
        );
        quad(
            &mut data,
            [
                [-5.0, 55.0, 1.0],
                [5.0, 55.0, 1.0],
                [5.0, 65.0, 1.0],
                [-5.0, 65.0, 1.0],
            ],
            TriTag::M2,
        );
        (CollisionBvh::from_data(&data), interior, roof)
    }

    /// Standing inside the building answers the *interior* group's `WMOAreaTable` triple, not the
    /// roof above it and not "nothing" — the nearest WMO surface below the point wins, exactly as
    /// `WModelAreaCallback` keeps the smallest `zDist`. This is the Ironforge case in miniature:
    /// without it the caller falls through to the flat ADT area grid, which for Ironforge holds
    /// Dun Morogh and never 1537.
    #[test]
    fn a_point_inside_a_wmo_resolves_to_that_group_not_the_terrain() {
        let (bvh, interior, roof) = area_scene();
        let inside = bvh.area_info((0.0, 0.0, 5.0)).expect("a surface below");
        assert_eq!(inside.group, interior);
        assert!(!inside.is_outdoors(), "the interior group is not outdoor");
        assert!((inside.ground_z - 1.0).abs() < 1e-3);

        // Standing on the roof, the nearest surface below is the roof group.
        let on_roof = bvh.area_info((0.0, 0.0, 25.0)).expect("the roof below");
        assert_eq!(on_roof.group, roof);
        assert!(on_roof.is_outdoors());
    }

    /// A scene shaped like a Molten Core lava pool: an indoor WMO floor slab under `(0, 0)` with an
    /// `MLIQ` magma volume over it, a *second* group's slab under `(0, 20)` carrying no liquid at
    /// all, plus bare terrain and a doodad. The liquid grid is given in world space (identity
    /// placement) and slopes from 4 to 6 along +x.
    fn lava_scene() -> CollisionBvh {
        use glam::{Mat4, Vec3};
        use nav_geom::{WmoGroupArea, WmoLiquidGrid, WmoLiquidVolume};

        let tile = nav_geom::LIQUID_TILE_SIZE;
        let mut data = CollisionData::default();
        for group_id in [4000, 4001] {
            data.groups.push(WmoGroupArea {
                root_wmo_id: 1123,
                name_set_id: 0,
                group_wmo_id: group_id,
                mogp_flags: 0x2000,
            });
        }
        // Only group 0 has lava; the grid's corner is the world origin, so tile (0,0) covers
        // x,y in [0, tile).
        data.liquids.push(WmoLiquidVolume {
            group: 0,
            grid: WmoLiquidGrid {
                tiles_x: 2,
                tiles_y: 2,
                corner: Vec3::ZERO,
                liquid_type: 3, // magma
                heights: vec![4.0, 5.0, 6.0, 4.0, 5.0, 6.0, 4.0, 5.0, 6.0],
                flags: vec![0x00, 0x00, 0x00, 0x0F],
            },
            world_to_model: Mat4::IDENTITY,
        });
        // Group 0's floor spans the whole 2×2-tile grid; the others are strips well clear of it.
        let pool = [
            [0.5, 0.5, 1.0],
            [tile * 2.0 - 0.5, 0.5, 1.0],
            [tile * 2.0 - 0.5, tile * 2.0 - 0.5, 1.0],
            [0.5, tile * 2.0 - 0.5, 1.0],
        ];
        let strip = |y: f32| {
            [
                [0.5, y - 5.0, 1.0],
                [tile - 0.5, y - 5.0, 1.0],
                [tile - 0.5, y + 5.0, 1.0],
                [0.5, y + 5.0, 1.0],
            ]
        };
        grouped_quad(&mut data, pool, TriTag::WMO.indoor(), 0);
        grouped_quad(&mut data, strip(20.0), TriTag::WMO.indoor(), 1);
        quad(&mut data, strip(40.0), TriTag::TERRAIN);
        quad(&mut data, strip(60.0), TriTag::M2);
        CollisionBvh::from_data(&data)
    }

    /// Standing inside the lava pool reports magma at the interpolated surface height, over the
    /// building's own floor — the answer a WMO-only instance has *no other source for*, because it
    /// has no ADT and therefore no `.map` liquid grid at all.
    ///
    /// Mutation: dropping the group→liquid lookup (always answering `level: None`) fails this and
    /// nothing else.
    ///
    /// upstream: classic/src/game/vmap/VMapManager2.cpp `VMapManager2::GetLiquidLevel`
    #[test]
    fn a_point_inside_a_wmo_liquid_volume_reports_its_type_and_level() {
        let bvh = lava_scene();
        let half = nav_geom::LIQUID_TILE_SIZE * 0.5;
        let hit = bvh
            .liquid_level((half, 1.0, 3.0))
            .expect("a WMO surface below");
        assert_eq!(hit.liquid_type, 3, "the MLIQ magma entry");
        assert!((hit.floor - 1.0).abs() < 1e-3, "floor {}", hit.floor);
        // Half a tile along +x between lattice heights 4 and 5.
        let level = hit.level.expect("lava over this XY");
        assert!((level - 4.5).abs() < 1e-3, "level {level}");
    }

    /// The disabled tile of the grid (`0x?F`) and the ground outside it carry no liquid — but the
    /// probe still answers, with the floor it found, because the reference writes its `floor`
    /// out-parameter before it can decide there is no liquid.
    #[test]
    fn a_disabled_tile_answers_a_floor_but_no_level() {
        let bvh = lava_scene();
        let one_and_a_half = nav_geom::LIQUID_TILE_SIZE * 1.5;
        let hit = bvh
            .liquid_level((one_and_a_half, one_and_a_half, 3.0))
            .expect("a WMO surface below");
        assert_eq!(hit.liquid_type, 3, "the group's type is still reported");
        assert_eq!(hit.level, None, "the tile is flagged 0x0F");
        assert!((hit.floor - 1.0).abs() < 1e-3);
    }

    /// A WMO group with no `MLIQ` chunk answers a floor and `liquid_type` 0 — `GroupModel::
    /// GetLiquidType`'s null-`iLiquid` arm, which the caller's `ReqLiquidType` mask then rejects.
    /// Off the buildings entirely there is no answer at all and the caller uses the `.map` grid.
    #[test]
    fn a_group_without_liquid_answers_a_floor_and_no_type() {
        let bvh = lava_scene();
        let half = nav_geom::LIQUID_TILE_SIZE * 0.5;
        let dry = bvh
            .liquid_level((half, 20.0, 3.0))
            .expect("the second group's floor");
        assert_eq!(dry.liquid_type, 0);
        assert_eq!(dry.level, None);

        // Terrain and doodads are not vmap building geometry, so neither answers.
        assert_eq!(bvh.liquid_level((half, 40.0, 3.0)), None, "over terrain");
        assert_eq!(bvh.liquid_level((half, 60.0, 3.0)), None, "over a doodad");
        assert_eq!(
            bvh.liquid_level((-500.0, -500.0, 3.0)),
            None,
            "over nothing"
        );
    }

    /// Terrain and M2 doodads are invisible to the probe: `ModelInstance::intersectPoint` returns
    /// immediately on `MOD_M2` ("M2 files don't contain area info, only WMO files"), and terrain is
    /// not in the reference's static tree at all. Both must read as "no WMO here" so the caller
    /// falls back to the ADT area grid.
    #[test]
    fn terrain_and_doodads_yield_no_area_info() {
        let (bvh, _, _) = area_scene();
        assert_eq!(bvh.area_info((0.0, 40.0, 5.0)), None, "over terrain");
        assert_eq!(bvh.area_info((0.0, 60.0, 5.0)), None, "over a doodad");
        assert_eq!(bvh.area_info((100.0, 100.0, 5.0)), None, "over nothing");
    }

    #[test]
    fn wmo_wall_blocks_under_either_m2_setting() {
        let bvh = scene();
        // Straight through the WMO wall (y=0 band): blocked either way.
        assert!(!bvh.line_of_sight((0.0, 0.0, 5.0), (10.0, 0.0, 5.0), true));
        assert!(!bvh.line_of_sight((0.0, 0.0, 5.0), (10.0, 0.0, 5.0), false));
        // A clear lane above the wall.
        assert!(bvh.line_of_sight((0.0, 0.0, 15.0), (10.0, 0.0, 15.0), true));
        assert!(bvh.line_of_sight((0.0, 0.0, 15.0), (10.0, 0.0, 15.0), false));
    }

    /// The `ignoreM2Model` parameter itself: a pair separated ONLY by an M2 doodad is blocked with
    /// the reference's default (`ignoreM2Model = false`) and clear when the caller opts out.
    ///
    /// upstream: classic/src/game/vmap/WorldModel.cpp `WorldModel::IntersectRay`
    #[test]
    fn an_m2_doodad_blocks_unless_the_caller_ignores_m2() {
        let bvh = scene();
        // The y=20 band crosses the M2 panel and nothing else.
        assert!(
            !bvh.line_of_sight((0.0, 20.0, 5.0), (10.0, 20.0, 5.0), false),
            "ignoreM2Model = false: the doodad occludes"
        );
        assert!(
            bvh.line_of_sight((0.0, 20.0, 5.0), (10.0, 20.0, 5.0), true),
            "ignoreM2Model = true: the doodad is transparent"
        );
        // And the occluder the diagnostic names is the M2 triangle itself.
        let (tag, _) = bvh
            .first_hit((0.0, 20.0, 5.0), (10.0, 20.0, 5.0), false)
            .expect("the doodad is hit");
        assert!(tag.is_m2());
        assert_eq!(
            bvh.first_hit((0.0, 20.0, 5.0), (10.0, 20.0, 5.0), true),
            None
        );
    }

    /// Terrain is not vmap geometry: it never occludes, whichever way `ignore_m2` is set.
    #[test]
    fn terrain_never_occludes_line_of_sight() {
        let bvh = scene();
        // A leg that dips through the terrain floor at z = 1 under (0, 40).
        for ignore_m2 in [false, true] {
            assert!(
                bvh.line_of_sight((-4.0, 40.0, 1.5), (4.0, 40.0, 0.5), ignore_m2),
                "terrain blocked with ignore_m2 = {ignore_m2}"
            );
        }
    }

    #[test]
    fn indoor_probe_distinguishes_indoor_floor_from_terrain() {
        let bvh = scene();
        assert_eq!(bvh.is_indoors((0.0, 0.0, 5.0)), Some(true)); // over the indoor floor
        assert_eq!(bvh.is_indoors((0.0, 40.0, 5.0)), Some(false)); // over terrain
        assert_eq!(bvh.is_indoors((100.0, 100.0, 5.0)), Some(false)); // nothing below
    }

    /// `getObjectHitPos` clamps a leg at the first *model* it crosses (terrain is not in the vmap,
    /// so it never blocks) and applies the negative `modifyDist` pull-back, collapsing to the origin
    /// when the hit is nearer than the pull-back itself.
    #[test]
    fn object_hit_position_clamps_at_the_first_model() {
        let bvh = scene();
        // Straight at the WMO wall (x = 5): hit, pulled back half a yard.
        let hit = bvh
            .object_hit_position((0.0, 0.0, 5.0), (10.0, 0.0, 5.0), -0.5)
            .expect("the wall is hit");
        assert!((hit.0 - 4.5).abs() < 1e-3, "hit x {} != 4.5", hit.0);
        // A hit nearer than the pull-back collapses to the source position.
        let hit = bvh
            .object_hit_position((0.0, 0.0, 5.0), (10.0, 0.0, 5.0), -10.0)
            .expect("the wall is hit");
        assert!((hit.0 - 0.0).abs() < 1e-3, "clamped x {} != 0.0", hit.0);
        // The M2 panel (y = 20 band) DOES block a hit-position query — `getObjectHitPos` has no
        // `ignoreM2Model` opt-out at all.
        assert!(
            bvh.object_hit_position((0.0, 20.0, 5.0), (10.0, 20.0, 5.0), 0.0)
                .is_some(),
            "doodads participate in getObjectHitPos"
        );
        // Nothing in the way (away from both panels): no hit.
        assert_eq!(
            bvh.object_hit_position((0.0, 60.0, 5.0), (10.0, 60.0, 5.0), -0.5),
            None
        );
        // Skimming just over the terrain floor: terrain is not vmap geometry, so it cannot block.
        assert_eq!(
            bvh.object_hit_position((-4.0, 40.0, 1.5), (4.0, 40.0, 0.5), -0.5),
            None
        );
    }

    /// The vmap height probe sees placed models only: the WMO floor under (0, 0), but not the
    /// terrain under (0, 40), which is the `.map` grid's to answer.
    #[test]
    fn vmap_height_reads_placed_models_but_not_terrain() {
        let bvh = scene();
        assert_eq!(bvh.vmap_height((0.0, 0.0, 20.0), 100.0), Some(1.0));
        assert_eq!(bvh.vmap_height((0.0, 0.0, 20.0), 5.0), None);
        assert_eq!(bvh.vmap_height((0.0, 0.0, -20.0), -100.0), Some(1.0));
        assert_eq!(bvh.vmap_height((0.0, 40.0, 20.0), 100.0), None);
    }

    #[test]
    fn round_trips_through_bytes() {
        let bvh = CollisionBvh::from_bytes(&encode()).expect("decode");
        assert!(bvh.triangle_count() >= 2);
        assert!(!bvh.line_of_sight((0.0, 0.0, 5.0), (10.0, 0.0, 5.0), true));
    }

    /// The serialized (loaded) tree must answer every query identically to a tree freshly rebuilt
    /// from the same geometry — otherwise "load from disk" would silently change pathing/LoS.
    #[test]
    fn prebuilt_tree_matches_a_fresh_rebuild() {
        let bytes = encode_scene_tile();
        // `from_bytes` uses the serialized tree; `from_data` on the decoded geometry rebuilds it.
        let loaded = CollisionBvh::from_bytes(&bytes).expect("decode with prebuilt tree");
        let data = nav_build::decode_collision(&bytes).expect("decode geometry");
        let rebuilt = CollisionBvh::from_data(&data);
        assert_eq!(loaded.triangle_count(), rebuilt.triangle_count());

        // Sweep a grid of segments and downward probes across the scene; every answer must agree.
        let coords = [-8.0_f32, -2.0, 0.0, 2.0, 5.0, 20.0, 40.0];
        for &sy in &coords {
            for &sz in &[1.0_f32, 5.0, 15.0] {
                for &ex in &coords {
                    let from = (-8.0, sy, sz);
                    let to = (ex, sy, sz);
                    for ignore_m2 in [false, true] {
                        assert_eq!(
                            loaded.line_of_sight(from, to, ignore_m2),
                            rebuilt.line_of_sight(from, to, ignore_m2),
                            "LoS disagreement {from:?} -> {to:?} (ignore_m2 {ignore_m2})"
                        );
                    }
                }
                assert_eq!(
                    loaded.is_indoors((0.0, sy, sz)),
                    rebuilt.is_indoors((0.0, sy, sz)),
                    "indoor disagreement at (0,{sy},{sz})"
                );
            }
        }
    }

    /// The four quads of [`scene`], as a `CollisionTile` so we can round-trip through `encode_collision`.
    fn encode_scene_tile() -> Vec<u8> {
        let mut tile = nav_geom::CollisionTile::empty((32, 32));
        let mut push_quad = |c: [[f32; 3]; 4], tag: TriTag| {
            let v = |p: [f32; 3]| glam::Vec3::new(p[0], p[1], p[2]);
            tile.push_triangle(v(c[0]), v(c[1]), v(c[2]), tag);
            tile.push_triangle(v(c[0]), v(c[2]), v(c[3]), tag);
        };
        push_quad(
            [
                [5.0, -10.0, 0.0],
                [5.0, 10.0, 0.0],
                [5.0, 10.0, 10.0],
                [5.0, -10.0, 10.0],
            ],
            TriTag::WMO,
        );
        push_quad(
            [
                [5.0, 15.0, 0.0],
                [5.0, 25.0, 0.0],
                [5.0, 25.0, 10.0],
                [5.0, 15.0, 10.0],
            ],
            TriTag::M2,
        );
        push_quad(
            [
                [-5.0, -5.0, 1.0],
                [5.0, -5.0, 1.0],
                [5.0, 5.0, 1.0],
                [-5.0, 5.0, 1.0],
            ],
            TriTag::WMO.indoor(),
        );
        push_quad(
            [
                [-5.0, 35.0, 1.0],
                [5.0, 35.0, 1.0],
                [5.0, 45.0, 1.0],
                [-5.0, 45.0, 1.0],
            ],
            TriTag::TERRAIN,
        );
        nav_build::encode_collision(&tile)
    }

    fn encode() -> Vec<u8> {
        let mut tile = nav_geom::CollisionTile::empty((0, 0));
        tile.push_triangle(
            glam::Vec3::new(5.0, -10.0, 0.0),
            glam::Vec3::new(5.0, 10.0, 0.0),
            glam::Vec3::new(5.0, 10.0, 10.0),
            TriTag::WMO,
        );
        tile.push_triangle(
            glam::Vec3::new(5.0, -10.0, 0.0),
            glam::Vec3::new(5.0, 10.0, 10.0),
            glam::Vec3::new(5.0, -10.0, 10.0),
            TriTag::WMO,
        );
        nav_build::encode_collision(&tile)
    }
}
