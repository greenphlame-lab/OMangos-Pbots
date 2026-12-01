//! Collision-clamped destination math: "a point `dist` yards from here at bearing `angle`, moved
//! back to wherever the mover would actually come to rest".
//!
//! Every other projection helper in the port answers the *geometric* question — [`near_point_2d`]
//! and friends put a point on a circle and, at best, drop it onto the ground. That is fine for a
//! chase leg, which is afterwards routed over the navmesh and so can never end inside a wall. It is
//! wrong for the handful of callers that take the projected point as an **authoritative placement**:
//! a charge writes it straight into the mover's position, a pet spawn creates a creature at it.
//! Those need the reference's [`MovePositionToFirstCollision`], which is what this module is.
//!
//! The walk itself ([`move_position_to_first_collision`]) is pure and drives the three world queries
//! through [`CollisionProbe`], so it is testable against real occluder geometry without a live map;
//! [`MapState::first_collision_position`] is the map-side binding.
//!
//! [`near_point_2d`]: super::geometry::near_point_2d
//! [`MovePositionToFirstCollision`]: https://github.com/cmangos/mangos-classic
//!
//! upstream: classic/src/game/Entities/Object.cpp `WorldObject::MovePositionToFirstCollision`
//! (:1644) / `WorldObject::GetFirstCollisionPosition` (Object.h:936)

use shared::ObjectGuid;

use super::movement_math::normalize_map_coord;
use super::{Entity, MapState};
use crate::entities::Position;

/// The pull-back a unit keeps from whatever it collided with, subtracted along the bearing after the
/// first cast reports a hit.
/// upstream: classic/src/game/Entities/ObjectDefines.h `CONTACT_DISTANCE` (:24)
const CONTACT_DISTANCE: f32 = 1.0;

/// The vertical gap above which the destination is considered "somewhere else entirely" and the walk
/// starts stepping back toward the source; half of it is the per-step jump that condemns the result.
/// upstream: classic/src/game/Entities/ObjectDefines.h `ATTACK_DISTANCE` (:26)
const ATTACK_DISTANCE: f32 = 5.0;

/// The `modifyDist` both `GetHitPosition` casts pass: negative, so the hit point is pulled back
/// toward the source by half a yard rather than left flush against the surface.
/// upstream: the `-0.5f` literal in `MovePositionToFirstCollision` (:1681, :1691)
const HIT_PULLBACK: f32 = -0.5;

/// How many times the walk steps back toward the source looking for a Z it can live with.
/// upstream: the `for (int i = 0; i < 10; i++)` loop (:1700)
const WALKBACK_STEPS: i32 = 10;

/// The three world queries [`move_position_to_first_collision`] makes, factored out so the walk
/// itself is pure and testable against synthetic geometry. Each is one reference call:
///
/// * [`allowed_position_z`](Self::allowed_position_z) — `UpdateAllowedPositionZ` called on the
///   mover, a virtual: `Unit::UpdateAllowedPositionZ` for a unit (a swimmer keeps its depth, a
///   flyer its height), else `WorldObject::UpdateAllowedPositionZ`, which overwrites `z` with
///   `Map::GetHeight` only when that height beats `INVALID_HEIGHT`. `None` is the reference's
///   "leave `z` alone".
/// * [`ground_height`](Self::ground_height) — `Map::GetHeight` itself, which
///   `Unit::AdjustZForCollision` reads for a flyer. `None` is `INVALID_HEIGHT`.
/// * [`hit_position`](Self::hit_position) — `Map::GetHitPosition(from, to&, modifyDist)`, returning
///   the clamped stop point when the leg is blocked and `None` (the reference's `false`, which
///   leaves the destination untouched) when it is clear.
/// * [`route_end`](Self::route_end) — the `PathFinder` leg the reference runs for units only,
///   reporting the last point of the route it found. `None` is `PATHFIND_NOPATH` or an empty path.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::UpdateAllowedPositionZ` (:1634),
/// classic/src/game/Maps/Map.cpp `Map::GetHitPosition`,
/// classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::calculate`
pub(crate) trait CollisionProbe {
    /// The height `mover` is allowed to stand at over `(x, y)` near `z`, or `None` to keep `z`.
    fn allowed_position_z(&mut self, mover: &Mover, x: f32, y: f32, z: f32) -> Option<f32>;
    /// The ground height over `(x, y)` near `z`, or `None` where there is none.
    fn ground_height(&mut self, x: f32, y: f32, z: f32) -> Option<f32>;
    /// Where a straight leg `from`→`to` first meets geometry, pulled back by `modify_dist`.
    fn hit_position(
        &mut self,
        from: (f32, f32, f32),
        to: (f32, f32, f32),
        modify_dist: f32,
    ) -> Option<(f32, f32, f32)>;
    /// The last point of the walkable route `from`→`to`, or `None` when there is no route.
    fn route_end(
        &mut self,
        mover: &Mover,
        from: (f32, f32, f32),
        to: (f32, f32, f32),
    ) -> Option<(f32, f32, f32)>;
}

/// The mover's own shape and flags — the three virtuals `MovePositionToFirstCollision` reads off
/// `this` while it walks. Note that "the mover" is whoever the reference called the method *on*,
/// which is not always the thing being placed: `MotionMaster::MoveCharge` asks the **charge target**
/// for a position near itself, and the charger is merely who ends up standing there.
///
/// upstream: `WorldObject::GetCollisionHeight` / `WorldObject::IsUnit` /
/// classic/src/game/Entities/Unit.cpp `Unit::AdjustZForCollision` (:11866)
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mover {
    /// The object itself — the `PathFinder`'s source unit, whose swimming, flying and player-ness
    /// decide a far-from-polygon end's shortcut.
    pub guid: ObjectGuid,
    /// `GetCollisionHeight()` — the lift applied to both raycasts so they run at chest height
    /// rather than scraping the floor.
    pub half_height: f32,
    /// `IsUnit()` — only a unit gets the navmesh pre-clamp; a gameobject or a corpse skips it.
    pub is_unit: bool,
    /// `CanFly()` — the sole condition under which `Unit::AdjustZForCollision` does anything at all
    /// (the base `WorldObject` override is an empty body).
    pub can_fly: bool,
    /// The polygons the unit's `PathFinder` may cross (`createFilter`).
    pub filter: nav::PathFilter,
    /// `GetCollisionWidth()` — how far the straight-line route backs off the wall its ray meets.
    pub collision_width: f32,
    /// The unit ignores the navmesh (`IsPathfindingEnabled` false): its route is the straight
    /// shortcut to the destination.
    pub ignores_navmesh: bool,
}

/// Projects `dist` yards from `from` along `angle` and returns where the mover would actually come
/// to rest: clamped at the first obstacle along the way, then at anything directly overhead, then
/// walked back toward the source until the Z stops disagreeing with the source's.
///
/// The three stages, in the reference's order:
///
/// 1. **Navmesh pre-clamp** (units only). The leg is routed; a route that exists replaces the raw
///    projection with its endpoint. A flying mover whose Z the route left untouched — the
///    reference's "no collision detected - reset height" — additionally gets lifted out of the floor
///    by `AdjustZForCollision`.
/// 2. **Two raycasts.** The first runs source→destination at `half_height`; on a hit the
///    destination becomes the hit point and is pulled a further [`CONTACT_DISTANCE`] back along the
///    bearing, so the mover stands beside the wall rather than in it. The second runs straight
///    *down* the destination's own height, catching a destination that ended up under a ceiling or
///    inside a floor. Each hit re-measures the remaining distance.
/// 3. **The Z walk-back.** While the destination's Z is more than [`ATTACK_DISTANCE`] from the
///    source's, the point steps back a tenth of the remaining distance and re-grounds. A step whose
///    re-grounding moves Z by more than half of [`ATTACK_DISTANCE`] marks the whole result unsafe.
///
/// Two quirks of the reference are load-bearing and reproduced verbatim. `tempPos` is captured
/// **before** the loop, so a walk-back that never trips the unsafe flag is *discarded* and the
/// pre-walk destination wins. And when the flag does trip and the loop then runs out of steps
/// without ever finding an acceptable Z, nothing is ever assigned: the result is the caller's own
/// starting position, i.e. "give up, stay put".
///
/// The returned orientation is the caller's business — the reference closes with
/// `pos.o = m_position.o`, keeping the mover's existing facing rather than the bearing it projected
/// along.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::MovePositionToFirstCollision`
/// (:1644-1727)
pub(crate) fn move_position_to_first_collision<P: CollisionProbe>(
    probe: &mut P,
    mover: Mover,
    from: (f32, f32, f32),
    dist: f32,
    angle: f32,
) -> (f32, f32, f32) {
    let half = mover.half_height;
    let (mut dest_x, mut dest_y, mut dest_z) = (
        angle.cos().mul_add(dist, from.0),
        angle.sin().mul_add(dist, from.1),
        from.2,
    );

    if mover.is_unit {
        // `PathFinder path(this); path.calculate(src, dest, false, true)` — the destination is
        // probed at head height and grounded first, so the route is planned to where the mover's
        // eyes would be rather than to a point that may be buried.
        let mut target = (dest_x, dest_y, dest_z + half);
        if let Some(z) = probe.allowed_position_z(&mover, target.0, target.1, target.2) {
            target.2 = z;
        }
        // `(getPathType() & PATHFIND_NOPATH) == 0 && !getPath().empty()` is exactly "a route came
        // back"; our nav layer answers `None` for both halves of that rejection.
        if let Some(end) = probe.route_end(&mover, from, target) {
            dest_x = end.0;
            dest_y = end.1;
            dest_z = end.2;
            // "no collision detected - reset height" — an exact float equality upstream, because it
            // is asking whether the router handed the requested Z straight back, not whether it is
            // close. `Unit::AdjustZForCollision` is a no-op for anything that cannot fly, so the
            // ground read is skipped entirely for walkers.
            #[expect(
                clippy::float_cmp,
                reason = "upstream's `dest.z == result.z` identity test, not a tolerance"
            )]
            let untouched = target.2 == end.2;
            if untouched
                && mover.can_fly
                && let Some(ground) = probe.ground_height(dest_x, dest_y, dest_z)
                && dest_z - half < ground
            {
                dest_z = ground;
            }
        }
    }

    if let Some(z) = probe.allowed_position_z(&mover, dest_x, dest_y, dest_z) {
        dest_z = z;
    }

    // Both casts run between the two points' chest heights; the destination carries the lift only
    // for the duration of the first cast, exactly as the reference adds and subtracts it.
    dest_z += half;
    let mut dist = dist;
    let col_point = probe.hit_position(
        (from.0, from.1, from.2 + half),
        (dest_x, dest_y, dest_z),
        HIT_PULLBACK,
    );
    if let Some(hit) = col_point {
        dest_x = hit.0;
        dest_y = hit.1;
        dest_z = hit.2;
    }
    dest_z -= half;
    if col_point.is_some() {
        dest_x -= CONTACT_DISTANCE * angle.cos();
        dest_y -= CONTACT_DISTANCE * angle.sin();
        dist = (from.0 - dest_x).hypot(from.1 - dest_y);
    }

    // The second cast is the destination's own height, top down: it catches a point that survived
    // the horizontal leg but sits inside a floor or under a low ceiling.
    if let Some(hit) = probe.hit_position(
        (dest_x, dest_y, dest_z + half),
        (dest_x, dest_y, dest_z),
        HIT_PULLBACK,
    ) {
        dest_x = hit.0;
        dest_y = hit.1;
        dest_z = hit.2;
        dist = (from.0 - dest_x).hypot(from.1 - dest_y);
    }

    let step = dist / 10.0;
    // Captured BEFORE the walk-back, and restored over it whenever the walk stayed "safe" — so a
    // walk-back that found a gentler Z is thrown away unless some step jumped hard. Reproduced.
    let pre_walk = (dest_x, dest_y, dest_z);
    let mut distance_z_safe = true;
    // `pos` is the reference's in/out parameter, which starts as the caller's own position and is
    // only ever written by the loop's `else` arm. A walk that exhausts its steps without finding an
    // acceptable Z therefore leaves the source position standing.
    let mut pos = from;
    for _ in 0..WALKBACK_STEPS {
        if (from.2 - dest_z).abs() > ATTACK_DISTANCE {
            let previous_z = dest_z;
            dest_x -= step * angle.cos();
            dest_y -= step * angle.sin();
            if let Some(z) = probe.allowed_position_z(&mover, dest_x, dest_y, dest_z) {
                dest_z = z;
            }
            if (previous_z - dest_z).abs() > ATTACK_DISTANCE / 2.0 {
                distance_z_safe = false;
            }
        } else {
            pos = (dest_x, dest_y, dest_z);
            break;
        }
    }
    if distance_z_safe {
        pos = pre_walk;
    }

    let mut pos = (
        normalize_map_coord(pos.0),
        normalize_map_coord(pos.1),
        pos.2,
    );
    if let Some(z) = probe.allowed_position_z(&mover, pos.0, pos.1, pos.2) {
        pos.2 = z;
    }
    pos
}

impl MapState {
    /// `GetFirstCollisionPosition(pos, dist, angle)`: a position `dist` yards from `who` along
    /// `angle`, clamped at the first thing in the way. `who`'s own position is the starting point
    /// and `who`'s own orientation is carried through, exactly as the reference's
    /// `pos = GetPosition()` / `pos.o = m_position.o` bracket does.
    ///
    /// Returns `None` only when `who` is not on the map.
    ///
    /// upstream: classic/src/game/Entities/Object.h `WorldObject::GetFirstCollisionPosition` (:936)
    pub(crate) fn first_collision_position(
        &mut self,
        who: ObjectGuid,
        dist: f32,
        angle: f32,
    ) -> Option<Position> {
        let at = self.sim.map.get(who).map(Entity::position)?;
        Some(self.first_collision_position_from(who, at, dist, angle))
    }

    /// `MovePositionToFirstCollision(pos, dist, angle)` proper: the walk from an ARBITRARY starting
    /// `from`, using `who`'s shape. The reference's method is not `GetFirstCollisionPosition`'s
    /// self-relative special case — `FormationMovementGenerator::BuildPath` calls it on the
    /// *follower* while handing it the *leader's* position as the point to project from, so the slot
    /// is measured off the leader but clamped for the body that has to fit there.
    ///
    /// The returned orientation is `from`'s, matching the reference's closing `pos.o = m_position.o`
    /// applied to the `Position` it was handed.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::MovePositionToFirstCollision`
    /// (:1644)
    pub(crate) fn first_collision_position_from(
        &mut self,
        who: ObjectGuid,
        from: Position,
        dist: f32,
        angle: f32,
    ) -> Position {
        let mover = self.mover_shape(who);
        let (x, y, z) =
            move_position_to_first_collision(self, mover, (from.x, from.y, from.z), dist, angle);
        Position { x, y, z, ..from }
    }

    /// Where a player's pet materialises: two yards off the owner's LEFT (`orientation + π/2`),
    /// clamped so a pet summoned with the owner's back to a wall appears beside them rather than
    /// inside the masonry. The orientation carried through is the owner's, so the pet faces the same
    /// way its owner does.
    ///
    /// Returns `None` only when the owner is not on the map.
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::GetPetSpawnPosition` (:538)
    pub(crate) fn pet_spawn_position(&mut self, owner: ObjectGuid) -> Option<Position> {
        let at = self.sim.map.get(owner).map(Entity::position)?;
        self.first_collision_position(owner, 2.0, at.orientation + std::f32::consts::FRAC_PI_2)
    }

    /// The three virtuals `MovePositionToFirstCollision` reads off the object it was called on.
    ///
    /// `GetCollisionHeight` is upstream's `GetObjectScale() * modelData->CollisionHeight`
    /// ([`MapData::unit_collision_height`](super::MapData::unit_collision_height)).
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetCollisionHeight` (:11930) /
    /// `Unit::CanFly`, classic/src/game/Entities/Object.h `WorldObject::IsUnit`
    fn mover_shape(&self, who: ObjectGuid) -> Mover {
        let is_unit = matches!(
            self.sim.map.get(who),
            Some(Entity::Player(_) | Entity::Creature(_))
        );
        Mover {
            guid: who,
            half_height: if is_unit {
                self.sim.unit_collision_height(who)
            } else {
                // `WorldObject::GetCollisionHeight` is `0.f` for anything that is not a unit.
                0.0
            },
            is_unit,
            can_fly: self.creature_can_fly(who),
            filter: self.path_filter(who),
            collision_width: self.sim.unit_collision_width(who),
            ignores_navmesh: self.sim.ignore_mmap.contains(&who),
        }
    }
}

/// The map's answers to the three queries the collision walk makes. Each is one reference call; the
/// walk itself is [`move_position_to_first_collision`], which stays pure.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::UpdateAllowedPositionZ` (:1634),
/// classic/src/game/Maps/Map.cpp `Map::GetHitPosition`,
/// classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::calculate`
impl CollisionProbe for MapState {
    /// `UpdateAllowedPositionZ` on the mover: [`MapState::object_allowed_position_z`], which
    /// dispatches a unit to `Unit::UpdateAllowedPositionZ` and anything else to the bare ground
    /// height.
    fn allowed_position_z(&mut self, mover: &Mover, x: f32, y: f32, z: f32) -> Option<f32> {
        Some(self.object_allowed_position_z(mover.guid, x, y, z))
    }

    /// `Map::GetHeight` gated on `> INVALID_HEIGHT`, which is precisely what
    /// [`MapState::ground_z`] already answers `None` for — it reconciles the vmap (WMO and M2
    /// surfaces) against the terrain grid exactly as the reference does, then the placed game
    /// objects.
    fn ground_height(&mut self, x: f32, y: f32, z: f32) -> Option<f32> {
        self.ground_z(x, y, z)
    }

    /// `Map::GetHitPosition(from, to&, modifyDist)` — the nav raycast, which already chains the
    /// endpoint tiles' static geometry and then the placed game-object models exactly as the
    /// reference chains its static and dynamic trees. With no nav mesh nothing can block, matching
    /// the reference's disabled-vmap behaviour (ADR 0005's fail-open).
    fn hit_position(
        &mut self,
        from: (f32, f32, f32),
        to: (f32, f32, f32),
        modify_dist: f32,
    ) -> Option<(f32, f32, f32)> {
        self.nav.as_mut()?.hit_position(from, to, modify_dist)
    }

    /// The reference plans this leg with `PathFinder::calculate(src, dest, forceDest = false,
    /// straightLine = true)` and keeps `getPath().back()`: a ray cast along the navmesh under the
    /// unit's filter, stopped (and backed off by its collision width) at the first wall — a partial
    /// path ending there. `None` is `PATHFIND_NOPATH`. A unit that ignores the navmesh walks the
    /// shortcut, which ends at the destination itself, and so does an end more than 7 yards off its
    /// polygon that the unit swims or flies to ([`MapState::far_poly_shortcut`]). A map with no
    /// navmesh answers no route question (ADR 0005), leaving the raw projection for the raycasts
    /// below.
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
    /// (:452-491, the `farFromPoly` shortcut before the `m_straightLine` raycast)
    fn route_end(
        &mut self,
        mover: &Mover,
        from: (f32, f32, f32),
        to: (f32, f32, f32),
    ) -> Option<(f32, f32, f32)> {
        let nav = self.nav.as_mut()?;
        let at = |(x, y, z): (f32, f32, f32)| super::Vector3d { x, y, z };
        let end = if mover.ignores_navmesh {
            to
        } else {
            let route =
                nav.route_straight_filtered(from, to, mover.filter, mover.collision_width)?;
            let far = route.far_end.map(|end| match end {
                nav::RouteEnd::Start => from,
                nav::RouteEnd::Goal => to,
            });
            if far.is_some_and(|far| self.far_poly_shortcut(mover.guid, at(far), at(from), at(to)))
            {
                to
            } else {
                route.points.last().copied()?
            }
        };
        // The `PathFinder`'s path is re-grounded when `PathFinder.NormalizeZ` is on.
        // upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::NormalizePath`
        let mut end = [at(end)];
        self.normalize_path_z(mover.guid, &mut end);
        let [end] = end;
        Some((end.x, end.y, end.z))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A probe backed by REAL occluder geometry (`nav::NavMap::from_occluders` builds the same
    /// `CollisionBvh` a shipped `.navbvh` tile carries) plus a flat floor at a fixed height.
    ///
    /// A mocked-out probe that answered `None` to `hit_position` would let every test here pass
    /// whether the clamp existed or not — ADR 0005 makes a nav-less map answer permissively — so the
    /// raycast half is never faked.
    struct Fixture {
        nav: nav::NavMap,
        /// The floor `UpdateAllowedPositionZ` snaps to at a given `x`, or `None` for "no ground
        /// known", the reference's `INVALID_HEIGHT` case. A function of position so a test can build
        /// a cliff, which is the only shape that makes the Z walk-back observable.
        floor: Box<dyn Fn(f32) -> Option<f32>>,
        /// The route `route_end` reports, or `None` for `PATHFIND_NOPATH`.
        route: Option<(f32, f32, f32)>,
    }

    impl Fixture {
        fn new(occluders: &[[(f32, f32, f32); 3]]) -> Self {
            Self {
                nav: nav::NavMap::from_occluders("collision-position", occluders),
                floor: Box::new(|_| None),
                route: None,
            }
        }

        fn with_floor(mut self, z: f32) -> Self {
            self.floor = Box::new(move |_| Some(z));
            self
        }

        /// A cliff: ground at `high` west of `edge`, at `low` from `edge` eastward.
        fn with_cliff(mut self, edge: f32, high: f32, low: f32) -> Self {
            self.floor = Box::new(move |x| Some(if x < edge { high } else { low }));
            self
        }

        fn with_route(mut self, end: (f32, f32, f32)) -> Self {
            self.route = Some(end);
            self
        }
    }

    impl CollisionProbe for Fixture {
        fn allowed_position_z(&mut self, _mover: &Mover, x: f32, _y: f32, _z: f32) -> Option<f32> {
            (self.floor)(x)
        }

        fn ground_height(&mut self, x: f32, _y: f32, _z: f32) -> Option<f32> {
            (self.floor)(x)
        }

        fn hit_position(
            &mut self,
            from: (f32, f32, f32),
            to: (f32, f32, f32),
            modify_dist: f32,
        ) -> Option<(f32, f32, f32)> {
            self.nav.hit_position(from, to, modify_dist)
        }

        fn route_end(
            &mut self,
            _mover: &Mover,
            _from: (f32, f32, f32),
            _to: (f32, f32, f32),
        ) -> Option<(f32, f32, f32)> {
            self.route
        }
    }

    /// A wall quad at x = 5 spanning z = -10..10, tall enough that a chest-height cast into it
    /// cannot pass over or under.
    const WALL_AT_5: [[(f32, f32, f32); 3]; 2] = [
        [(5.0, -20.0, -10.0), (5.0, 20.0, -10.0), (5.0, 20.0, 10.0)],
        [(5.0, -20.0, -10.0), (5.0, 20.0, 10.0), (5.0, -20.0, 10.0)],
    ];

    /// A walker with the default collision height and no flight.
    const WALKER: Mover = Mover {
        guid: ObjectGuid::EMPTY,
        half_height: crate::environment::DEFAULT_COLLISION_HEIGHT,
        is_unit: true,
        can_fly: false,
        filter: nav::PathFilter::PLAYER,
        collision_width: crate::environment::DEFAULT_COLLISION_WIDTH,
        ignores_navmesh: false,
    };

    #[test]
    fn an_open_projection_keeps_the_full_distance() {
        // Arrange: nothing in the way along +x.
        let mut probe = Fixture::new(&[]);

        // Act: 20 yards due east.
        let dest = move_position_to_first_collision(&mut probe, WALKER, (0.0, 0.0, 0.0), 20.0, 0.0);

        // Assert: the projection survives untouched.
        assert!(
            (dest.0 - 20.0).abs() < 1e-3 && dest.1.abs() < 1e-3,
            "a clear leg keeps its projected destination, got {dest:?}"
        );
    }

    #[test]
    fn a_wall_stops_the_destination_short_of_itself() {
        // Arrange: the same 20-yard leg, now with a wall five yards out.
        let mut probe = Fixture::new(&WALL_AT_5);

        // Act
        let dest = move_position_to_first_collision(&mut probe, WALKER, (0.0, 0.0, 0.0), 20.0, 0.0);

        // Assert: clamped at the wall, pulled back half a yard by the cast's `modifyDist` and a
        // further CONTACT_DISTANCE along the bearing — so strictly on the near side, never inside.
        assert!(
            dest.0 < 5.0,
            "the destination must land on the near side of the wall, got {dest:?}"
        );
        assert!(
            (dest.0 - (5.0 - 0.5 - CONTACT_DISTANCE)).abs() < 1e-2,
            "clamped at the wall less the raycast pull-back and the contact distance, got {dest:?}"
        );
    }

    #[test]
    fn a_wall_behind_the_mover_does_not_clamp_a_leg_running_away_from_it() {
        // Arrange: wall at x = 5, but the leg runs due WEST.
        let mut probe = Fixture::new(&WALL_AT_5);

        // Act
        let dest = move_position_to_first_collision(
            &mut probe,
            WALKER,
            (0.0, 0.0, 0.0),
            20.0,
            std::f32::consts::PI,
        );

        // Assert: the full 20 yards, in the other direction.
        assert!(
            (dest.0 + 20.0).abs() < 1e-3,
            "a wall behind the mover clamps nothing, got {dest:?}"
        );
    }

    #[test]
    fn a_non_unit_skips_the_navmesh_preclamp_but_still_clamps_on_geometry() {
        // Arrange: a route that would drag the point somewhere else entirely, offered to a mover
        // that is NOT a unit — the reference gates the whole PathFinder arm on `IsUnit()`.
        const GAMEOBJECT: Mover = Mover {
            guid: ObjectGuid::EMPTY,
            half_height: 0.0,
            is_unit: false,
            can_fly: false,
            filter: nav::PathFilter::PLAYER,
            collision_width: 0.0,
            ignores_navmesh: false,
        };
        let mut probe = Fixture::new(&WALL_AT_5).with_route((0.0, 15.0, 0.0));

        // Act
        let dest =
            move_position_to_first_collision(&mut probe, GAMEOBJECT, (0.0, 0.0, 0.0), 20.0, 0.0);

        // Assert: the route was ignored (still on the x axis) and the wall still clamped it.
        assert!(
            dest.1.abs() < 1e-3,
            "a non-unit never consults the navmesh, got {dest:?}"
        );
        assert!(
            dest.0 < 5.0,
            "the raycast clamp applies to every mover, unit or not, got {dest:?}"
        );
    }

    #[test]
    fn a_unit_takes_the_navmesh_route_endpoint_over_the_raw_projection() {
        // Arrange: a clear map, but the navmesh routes the leg to a different endpoint (the
        // reference replaces destX/destY/destZ with `path.getPath().back()`).
        let mut probe = Fixture::new(&[]).with_route((3.0, 4.0, 0.0));

        // Act
        let dest = move_position_to_first_collision(&mut probe, WALKER, (0.0, 0.0, 0.0), 20.0, 0.0);

        // Assert
        assert!(
            (dest.0 - 3.0).abs() < 1e-3 && (dest.1 - 4.0).abs() < 1e-3,
            "the route endpoint replaces the raw projection, got {dest:?}"
        );
    }

    /// The reference captures `tempPos` BEFORE the walk-back loop and restores it whenever
    /// `distanceZSafe` survived — so a walk-back over ground that never lurches is *discarded* and
    /// the original, far-below destination wins. Counter-intuitive, and load-bearing: it is why a
    /// mob standing on a uniformly deep floor still gets the full projection.
    #[test]
    fn a_uniform_drop_keeps_the_projected_point_because_the_walk_back_never_lurched() {
        // Arrange: a floor 40 yards down everywhere. The destination grounds there, which is more
        // than ATTACK_DISTANCE below the source, so all ten walk-back steps run — but every step
        // re-grounds to the same -40, so no step ever moves Z by more than ATTACK_DISTANCE / 2.
        let mut probe = Fixture::new(&[]).with_floor(-40.0);

        // Act
        let dest = move_position_to_first_collision(&mut probe, WALKER, (0.0, 0.0, 0.0), 20.0, 0.0);

        // Assert: `distanceZSafe` never fell, so `tempPos` — the pre-walk destination — is restored
        // over everything the loop did.
        assert!(
            (dest.0 - 20.0).abs() < 1e-3 && (dest.2 + 40.0).abs() < 1e-3,
            "a walk-back that never lurched is thrown away for the pre-walk point, got {dest:?}"
        );
    }

    #[test]
    fn a_cliff_edge_walks_the_destination_back_onto_the_high_ground() {
        // Arrange: level ground west of x = 10, a 40-yard drop from there east. The 20-yard
        // projection lands at the bottom of the cliff.
        let mut probe = Fixture::new(&[]).with_cliff(10.0, 0.0, -40.0);

        // Act
        let dest = move_position_to_first_collision(&mut probe, WALKER, (0.0, 0.0, 0.0), 20.0, 0.0);

        // Assert: the walk-back steps 2 yards at a time until it re-grounds on the cliff top, where
        // the 40-yard jump trips `distanceZSafe` — so the walked-back point is KEPT rather than
        // replaced by `tempPos`, and the mover ends up on the ledge instead of at its foot.
        assert!(
            (dest.2).abs() < 1e-3,
            "the destination must end on the high ground, got {dest:?}"
        );
        assert!(
            dest.0 < 10.0 && dest.0 > 0.0,
            "the walked-back point sits west of the cliff edge, got {dest:?}"
        );
    }

    #[test]
    fn a_walk_back_that_never_finds_a_liveable_z_leaves_the_mover_where_it_stood() {
        // Arrange: a drop that trips `distanceZSafe` (a 10-yard lurch at x = 10) but whose lower
        // shelf is still 30 yards below the source, so no walk-back step ever gets within
        // ATTACK_DISTANCE of the source's Z and the loop's `else` arm never runs.
        let mut probe = Fixture::new(&[]).with_cliff(10.0, -30.0, -40.0);

        // Act
        let dest = move_position_to_first_collision(&mut probe, WALKER, (0.0, 0.0, 0.0), 20.0, 0.0);

        // Assert: nothing was ever written to the reference's in/out `pos`, so it is still the
        // caller's own position — the "give up, stay put" arm.
        assert!(
            dest.0.abs() < 1e-3 && dest.1.abs() < 1e-3,
            "an unreachable drop leaves the mover at its own position, got {dest:?}"
        );
    }

    #[test]
    fn a_gentle_ground_snap_keeps_the_projected_point() {
        // Arrange: a floor two yards down — well inside ATTACK_DISTANCE, so the walk-back's `else`
        // arm fires on the first iteration and the point is kept.
        let mut probe = Fixture::new(&[]).with_floor(-2.0);

        // Act
        let dest = move_position_to_first_collision(&mut probe, WALKER, (0.0, 0.0, 0.0), 20.0, 0.0);

        // Assert
        assert!(
            (dest.0 - 20.0).abs() < 1e-3 && (dest.2 + 2.0).abs() < 1e-3,
            "a shallow ground snap keeps the full projection, got {dest:?}"
        );
    }

    /// The second cast is the one the reference added for a destination that survived the
    /// horizontal leg and is still buried: a slab lying between the mover's feet and its head at
    /// the destination is invisible to the chest-height leg and only the top-down cast finds it.
    #[test]
    fn a_slab_between_the_destination_feet_and_head_clamps_on_the_second_cast() {
        // Arrange: a horizontal slab at z = 1, spanning x = 15..25 — above the leg's z = 0 feet but
        // below its 2.03-yard chest height, so the horizontal cast at z = 2.03 flies clean over it.
        const SLAB: [[(f32, f32, f32); 3]; 2] = [
            [(15.0, -5.0, 1.0), (25.0, -5.0, 1.0), (25.0, 5.0, 1.0)],
            [(15.0, -5.0, 1.0), (25.0, 5.0, 1.0), (15.0, 5.0, 1.0)],
        ];
        let mut probe = Fixture::new(&SLAB);

        // Act
        let dest = move_position_to_first_collision(&mut probe, WALKER, (0.0, 0.0, 0.0), 20.0, 0.0);

        // Assert: the horizontal leg was never clamped (still the full 20 yards, no CONTACT_DISTANCE
        // pull-back), but the top-down cast lifted the destination onto the slab — at z = 1 plus the
        // half-yard the cast's negative `modifyDist` pulls back toward the head it came from.
        assert!(
            (dest.0 - 20.0).abs() < 1e-3,
            "the horizontal cast must stay clear of a slab below chest height, got {dest:?}"
        );
        assert!(
            (dest.2 - 1.5).abs() < 1e-2,
            "the top-down cast lifts the destination out of the slab, got {dest:?}"
        );
    }

    /// A unit projected across the floor toward a block standing on it stops at the block's foot:
    /// the reference plans the leg as a STRAIGHT LINE (`calculate(src, dest, false, true)`), a ray
    /// cast along the navmesh that the block's edge stops. The corridor search walked around the
    /// block and put the unit on its far side.
    ///
    /// upstream: classic/src/game/Entities/Object.cpp `WorldObject::MovePositionToFirstCollision`
    /// (:1664-1673), classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
    /// (:693-760)
    #[tokio::test]
    async fn a_unit_projected_at_a_block_stops_where_the_navmesh_ray_meets_it() {
        use super::super::harness::{TestMap, terrain};
        let mut fixture = TestMap::new().with_terrain_navmesh(&[terrain::plain_and_hill()]);
        let walker = fixture.spawn_player(|player| {
            (player.position.x, player.position.y, player.position.z) = (-45.0, -23.0, 0.0);
            player.position.orientation = 0.0;
        });
        let dest = fixture
            .map()
            .first_collision_position(walker, 30.0, 0.0)
            .expect("the walker is on the map");
        assert!(
            dest.x < -30.0 && dest.x > -35.0 && dest.z.abs() < 0.8,
            "the projection stops on the floor at the block's foot, got {dest:?}"
        );
    }

    /// The ground height a unit snaps to is `Map::GetHeight`: the `.map` grid reconciled with the
    /// vmap (the tile's placed models) and then the placed game objects. A unit on top of a WMO
    /// pillar too small to carry a navmesh polygon stands on the pillar's top, one at its foot on
    /// the grid; a unit on top of a placed game object's model stands on the model. The port read
    /// the navmesh and then the grid, never the models, and dropped both onto the grid below.
    ///
    /// upstream: classic/src/game/Maps/Map.cpp `Map::GetHeight` over
    /// classic/src/game/Maps/GridMap.cpp `TerrainInfo::GetHeightStatic`,
    /// classic/src/game/vmap/MapTree.cpp `StaticMapTree::getHeight` and
    /// classic/src/game/vmap/DynamicTree.cpp `DynamicMapTree::getHeight`
    #[tokio::test]
    async fn a_unit_on_a_model_with_no_navmesh_stands_on_the_model() {
        use super::super::harness::{TestMap, terrain};
        use super::super::pathfinder_route_tests::flooded;
        /// The display of the placed crate below.
        const CRATE_DISPLAY: u32 = 1;

        let mut fixture = TestMap::new().with_terrain_navmesh(&[terrain::plain_with_pillar()]);
        let map = fixture.map();
        map.sim.height = flooded("pillar-ground", None);
        let (px, py, pz) = terrain::PILLAR_TOP;
        let on_top = map.ground_height(px, py, pz);
        assert!(
            on_top.is_some_and(|z| (z - pz).abs() < 1e-3),
            "on the pillar's top: {on_top:?}"
        );
        let at_foot = map.ground_height(px, py, 0.0);
        assert!(
            at_foot.is_some_and(|z| z.abs() < 1e-3),
            "beneath the top, the grid: {at_foot:?}"
        );
        let beside = map.ground_height(px + 5.0, py, pz);
        assert!(
            beside.is_some_and(|z| z.abs() < 1e-3),
            "beside the pillar, the grid: {beside:?}"
        );

        // A placed game object: a crate two yards tall.
        let crate_model: Vec<[(f32, f32, f32); 3]> = vec![
            [(-1.0, -1.0, 2.0), (1.0, -1.0, 2.0), (1.0, 1.0, 2.0)],
            [(-1.0, -1.0, 2.0), (1.0, 1.0, 2.0), (-1.0, 1.0, 2.0)],
        ];
        let mut fixture = TestMap::new()
            .with_terrain_navmesh(&[terrain::plain_and_hill()])
            .with_gameobject_model(CRATE_DISPLAY, &crate_model);
        fixture.spawn_gameobject(|object| {
            object.display_id = CRATE_DISPLAY;
            // `GAMEOBJECT_TYPE_GENERIC`: its collision does not depend on `GOState`.
            object.go_type = 5;
            object.size = 1.0;
            (object.position.x, object.position.y, object.position.z) = terrain::PLAIN;
        });
        let map = fixture.map();
        map.sync_gameobject_collision_models();
        map.sim.height = flooded("crate-ground", None);
        let (cx, cy, _) = terrain::PLAIN;
        let on_crate = map.ground_height(cx, cy, 2.0);
        assert!(
            on_crate.is_some_and(|z| (z - 2.0).abs() < 1e-3),
            "on the crate's top: {on_crate:?}"
        );
    }

    /// A wall quad at x = 1.5 spanning z = -10..10, standing between a pet owner at the origin and
    /// the two-yard slot its pet would otherwise occupy.
    const WALL_AT_1_5: [[(f32, f32, f32); 3]; 2] = [
        [(1.5, -20.0, -10.0), (1.5, 20.0, -10.0), (1.5, 20.0, 10.0)],
        [(1.5, -20.0, -10.0), (1.5, 20.0, 10.0), (1.5, -20.0, 10.0)],
    ];

    /// The near and far faces of a wall one yard thick, occupying x = 4..5 — so a point at x = 4.5
    /// is *inside the masonry*.
    const THICK_WALL_4_TO_5: [[(f32, f32, f32); 3]; 4] = [
        [(4.0, -20.0, -10.0), (4.0, 20.0, -10.0), (4.0, 20.0, 10.0)],
        [(4.0, -20.0, -10.0), (4.0, 20.0, 10.0), (4.0, -20.0, 10.0)],
        [(5.0, -20.0, -10.0), (5.0, 20.0, -10.0), (5.0, 20.0, 10.0)],
        [(5.0, -20.0, -10.0), (5.0, 20.0, 10.0), (5.0, -20.0, 10.0)],
    ];

    /// The pet spawn is an authoritative placement — the creature is *created* at the returned point,
    /// with no navmesh route to correct it afterwards — so an unclamped projection materialises a
    /// freshly summoned minion inside a wall. With the wall one and a half yards out, the raycast's
    /// half-yard pull-back plus `CONTACT_DISTANCE` collapse the offset entirely and the pet appears
    /// at its owner's feet; take the wall away and the same summon uses the full two yards.
    ///
    /// Only observable with real geometry: a `nav: None` map answers every raycast permissively
    /// (ADR 0005), which is exactly what `TestMap::with_los_occluders` exists to fix.
    ///
    /// upstream: classic/src/game/Entities/Pet.cpp `Pet::GetPetSpawnPosition` (:538)
    #[tokio::test]
    async fn a_pet_summoned_against_a_wall_is_not_placed_inside_it() {
        use super::super::harness::TestMap;

        // The owner faces -Y, so the pet's spawn bearing (orientation + π/2) points straight at the
        // wall on the +X axis.
        let arrange = |occluders: &[[(f32, f32, f32); 3]]| {
            let mut fixture = TestMap::new().with_los_occluders(occluders);
            let owner = fixture.spawn_player(|player| {
                player.position.orientation = -std::f32::consts::FRAC_PI_2;
            });
            (fixture, owner)
        };

        let (mut open, owner) = arrange(&[]);
        let clear = open
            .map()
            .pet_spawn_position(owner)
            .expect("the owner is on the map");
        assert!(
            (clear.x - 2.0).abs() < 1e-2,
            "with nothing in the way the pet takes the full two yards, got {clear:?}"
        );

        let (mut walled, owner) = arrange(&WALL_AT_1_5);
        let clamped = walled
            .map()
            .pet_spawn_position(owner)
            .expect("the owner is on the map");
        assert!(
            clamped.x < 1.5,
            "a pet summoned toward a wall must not materialise inside it, got {clamped:?}"
        );
        assert!(
            clamped.x < clear.x,
            "the wall must actually shorten the spawn offset, got {clamped:?} vs {clear:?}"
        );
    }

    /// `MoveCharge` writes its destination straight into the charger's position with no navmesh
    /// route behind it, so this is the one projection in the port where an unclamped point is an
    /// authoritative teleport. With a wall occupying x = 4..5, the naive "combat reach back toward
    /// the charger" slot at x = 4.5 is *inside the masonry*; the clamp refuses it.
    ///
    /// Note the direction the reference pulls back in: `destX -= CONTACT_DISTANCE * cos(angle)`
    /// retreats along the reverse of the projection bearing, i.e. back toward — and here past — the
    /// victim the point was projected from. Upstream keeps a charge from crossing the wall at all
    /// through `Spell::CheckCast`'s `PathFinder` gate, not through this function.
    ///
    /// upstream: classic/src/game/MotionGenerators/MotionMaster.cpp `MotionMaster::MoveCharge`
    /// (:557)
    #[tokio::test]
    async fn a_charge_does_not_land_the_charger_inside_a_wall() {
        use super::super::harness::TestMap;

        // Charger at the origin, victim six yards east. The destination is projected FROM the victim
        // back toward the charger at the victim's combat reach (1.5), landing at x = 4.5.
        let arrange = |occluders: &[[(f32, f32, f32); 3]]| {
            let mut fixture = TestMap::new().with_los_occluders(occluders);
            let charger = fixture.spawn_player(|player| player.name = "Charger".to_owned());
            let victim = fixture.spawn_creature(|creature| {
                creature.faction = 21;
                creature.position.x = 6.0;
            });
            (fixture, charger, victim)
        };

        let (mut open, charger, victim) = arrange(&[]);
        open.map().charge_to(charger, victim);
        let clear = open
            .map()
            .sim
            .map
            .get(charger)
            .map(Entity::position)
            .expect("the charger is on the map");
        assert!(
            (clear.x - 4.5).abs() < 1e-2,
            "with nothing in the way the charge stops at the victim's combat reach, got {clear:?}"
        );

        let (mut walled, charger, victim) = arrange(&THICK_WALL_4_TO_5);
        walled.map().charge_to(charger, victim);
        let clamped = walled
            .map()
            .sim
            .map
            .get(charger)
            .map(Entity::position)
            .expect("the charger is on the map");
        assert!(
            !(4.0..=5.0).contains(&clamped.x),
            "a charge must not leave the charger standing inside the wall, got {clamped:?}"
        );
    }

    /// The leader's leg in these tests: from x = -10 to the origin along +x, at 7 yd/s (so its
    /// `distAhead` of 23⅓ yards covers the whole ten-yard segment).
    const LEADER_PATH: [wire::Vector3d; 2] = [
        wire::Vector3d {
            x: -10.0,
            y: 0.0,
            z: 0.0,
        },
        wire::Vector3d {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        },
    ];

    /// A leader at x = -10 with one follower beside it, slotted four yards along the leader's
    /// heading.
    fn formation_fixture(
        occluders: &[[(f32, f32, f32); 3]],
    ) -> (super::super::harness::TestMap, ObjectGuid, ObjectGuid) {
        let mut fixture = super::super::harness::TestMap::new().with_los_occluders(occluders);
        let leader = fixture.spawn_creature(|creature| creature.position.x = -10.0);
        let follower = fixture.spawn_creature(|creature| creature.position.x = -10.0);
        fixture.map().sim.wander.followers.insert(
            leader,
            super::super::wander_state::WanderFormation {
                random_shape: false,
                uses_mmap: true,
                slots: vec![super::super::wander_state::WanderSlot::new(
                    follower, 0.0, 4.0,
                )],
            },
        );
        (fixture, leader, follower)
    }

    /// Where `follower`'s slot spline ends, if it was sent one.
    fn slot_spline_end(
        fixture: &mut super::super::harness::TestMap,
        follower: ObjectGuid,
    ) -> Option<crate::motion::spline::Vec3> {
        fixture
            .map()
            .sim
            .motion_state
            .masters
            .get(&follower)
            .and_then(crate::motion::motion_master::MotionMaster::spline_final)
    }

    /// A formation follower's slot is projected off the LEADER's path, with the FOLLOWER as the
    /// mover — so a formation whose outside rank sweeps past a wall parks that follower inside it
    /// unless the slot is clamped.
    ///
    /// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
    /// `FormationMovementGenerator::BuildPath` (:1289) — `owner.MovePositionToFirstCollision(bestPos,
    /// slotDist, angle)` where `bestPos` starts at the master's path point
    #[tokio::test]
    async fn a_formation_slot_behind_a_wall_is_not_written_into_the_wall() {
        let (mut open, leader, follower) = formation_fixture(&[]);
        open.map().pull_wander_followers(
            leader,
            &LEADER_PATH,
            7.0,
            true,
            tokio::time::Instant::now(),
        );
        let clear = slot_spline_end(&mut open, follower).expect("the follower got a slot leg");
        assert!(
            (clear.x - 4.0).abs() < 1e-2,
            "with nothing in the way the follower takes its full slot offset, got {clear:?}"
        );

        let (mut walled, leader, follower) = formation_fixture(&WALL_AT_1_5);
        walled.map().pull_wander_followers(
            leader,
            &LEADER_PATH,
            7.0,
            true,
            tokio::time::Instant::now(),
        );
        let clamped = slot_spline_end(&mut walled, follower).expect("the follower got a slot leg");
        assert!(
            clamped.x < 1.5,
            "a formation slot beyond a wall must be pulled back to the near side, got {clamped:?}"
        );
    }

    /// A follower is not teleported to its slot when the leader sets off: it gets a spline to the
    /// slot on its own motion master and stays where it stands until that spline moves it. Its
    /// speed is its own travel over the leader's travel time (14 yards against the leader's ten at
    /// 7 yd/s: 9.8 yd/s), clamped to 1.5 × the leader's speed — not a fixed walk.
    ///
    /// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
    /// `FormationMovementGenerator::BuildPath` (:1335-1343, the slave speed) and `_setLocation`
    /// (:1468-1478, `MovebyPath` + `SetVelocity(speed)` + `Launch`)
    #[tokio::test]
    async fn a_formation_follower_travels_to_its_slot_at_the_leaders_pace() {
        let (mut fixture, leader, follower) = formation_fixture(&[]);
        fixture.map().pull_wander_followers(
            leader,
            &LEADER_PATH,
            7.0,
            true,
            tokio::time::Instant::now(),
        );

        let stood = fixture
            .map()
            .sim
            .map
            .get(follower)
            .map(Entity::position)
            .expect("the follower is on the map");
        assert!(
            (stood.x + 10.0).abs() < 1e-3,
            "the follower is not snapped ahead to its slot, got {stood:?}"
        );
        let speed = fixture
            .map()
            .sim
            .motion_state
            .masters
            .get(&follower)
            .and_then(crate::motion::motion_master::MotionMaster::spline_speed)
            .expect("the follower runs a slot spline");
        assert!(
            (speed - 9.8).abs() < 1e-2,
            "the slot leg keeps pace with the leader, got {speed}"
        );
    }
}
