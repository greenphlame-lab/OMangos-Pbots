//! `PathFinder.NormalizeZ`: re-grounding every point of a unit's computed path to where that unit
//! may stand, and the chase's refusal of a straight line that steps more than a yard.
//!
//! The re-grounding is `Unit::UpdateAllowedPositionZ` applied point by point
//! ([`unit_allowed_position_z`]). It is pure over the resident terrain (a [`nav::LosView`], the
//! `.map` grids and the DBC), so the off-thread movement planner runs it in place; the map thread
//! warms the tiles first ([`MapState::normalize_path_z`]).
//!
//! upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::NormalizePath` (:988),
//! classic/src/game/Entities/Unit.cpp `Unit::UpdateAllowedPositionZ` (:11835),
//! classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
//! `ChaseMovementGenerator::DispatchSplineToPosition` (:507-517)

use dbc::Dbc;
use shared::ObjectGuid;
use terrain::HeightMap;

use super::{Entity, MapData, MapState, Vector3d};
use crate::environment;

/// `SPELL_AURA_WATER_WALK`: its holder stands on a liquid's surface rather than swimming under it.
/// upstream: classic/src/game/Spells/SpellAuraDefines.h
const AURA_WATER_WALK: u32 = 104;

/// The height step between two consecutive points of a chase's straight line above which the chase
/// takes the full route instead.
/// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `ChaseMovementGenerator::DispatchSplineToPosition` (`std::abs(path[i].z - path[i + 1].z) > 1.f`)
const STRAIGHT_MAX_Z_STEP: f32 = 1.0;

/// How far below a height read a walker may stand before `unit_allowed_position_z` leaves its Z
/// alone instead of yanking it straight up onto an overhead ceiling or mountain terrain (Ironforge
/// roof / cave ceiling when a vmap tile is not resident yet or a downward ray slips through a tiny
/// WMO floor seam).
const BLIND_LIFT_YARDS: f32 = 5.0;

/// How far above a height read a walker may stand before `unit_allowed_position_z` leaves its Z
/// alone instead of dropping it straight down through an elevated city street, bridge, or mesa onto
/// bare `.map` terrain underneath (Stormwind streets sit ~34 yd above bare terrain at z=60; Thunder
/// Bluff mesas sit ~150 yd above Mulgore).
const BLIND_DROP_YARDS: f32 = 15.0;

/// What `Unit::UpdateAllowedPositionZ` reads off the unit it is called on.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::UpdateAllowedPositionZ` (`CanFly()`,
/// `CanSwim()`, `HasAuraType(SPELL_AURA_WATER_WALK)`, `GetCollisionHeight()`)
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AllowedZShape {
    /// `CanFly()`: the unit is only kept out of the ground, never pulled down to it.
    pub can_fly: bool,
    /// `CanSwim()`: the unit may float in water, up to its surface less its own height.
    pub can_swim: bool,
    /// `HasAuraType(SPELL_AURA_WATER_WALK)`: a swimmer stands on the surface instead.
    pub water_walk: bool,
    /// `GetCollisionHeight()`: how deep water must be to swim in, and how far under its surface a
    /// swimmer floats.
    pub collision_height: f32,
}

/// The resident terrain the re-grounding reads: the navmesh tiles' static and placed models, the
/// `.map` grids and the liquid types.
#[derive(Clone, Copy)]
pub(crate) struct ResidentTerrain<'a> {
    pub los: nav::LosView<'a>,
    pub height: &'a HeightMap,
    pub dbc: &'a Dbc,
}

impl ResidentTerrain<'_> {
    /// `Map::GetHeight(x, y, z, swim)`: the `.map` grid height reconciled with the static models,
    /// then raised to any placed game object's surface. `None` is `INVALID_HEIGHT`.
    fn height(&self, x: f32, y: f32, z: f32, swim: bool) -> Option<f32> {
        self.los
            .get_height_swim(x, y, z, self.height.height_at_resident(x, y), swim)
    }

    /// `TerrainInfo::GetWaterOrGroundLevel(x, y, z, groundZ, swim, minWaterDeep)` for a known
    /// `ground`: with any liquid at the ground (`getLiquidStatus(x, y, groundZ, MAP_ALL_LIQUIDS)`),
    /// a swimmer floats `min_water_deep` under its surface where it is deeper than that and stands
    /// on the ground where it is not, and a non-swimmer stands on the surface; with none, the
    /// ground. Vmaps are always on here, so `CanCheckLiquidLevel` holds.
    ///
    /// upstream: classic/src/game/Maps/GridMap.cpp `TerrainInfo::GetWaterOrGroundLevel` (:1194)
    fn water_or_ground_level(
        &self,
        (x, y): (f32, f32),
        ground: f32,
        swim: bool,
        min_water_deep: f32,
    ) -> f32 {
        let liquid = super::liquid_status_resident(
            self.los,
            self.height,
            self.dbc,
            (x, y, ground),
            environment::DEFAULT_COLLISION_HEIGHT,
            None,
        );
        match liquid {
            Some(liquid) if swim => {
                if liquid.surface - ground > min_water_deep {
                    liquid.surface - min_water_deep
                } else {
                    // "its shallow water so return ground under it"
                    ground
                }
            }
            Some(liquid) => liquid.surface,
            None => ground,
        }
    }
}

/// `Unit::UpdateAllowedPositionZ`: the height a unit of `shape` may hold at `(x, y)` near `z`.
///
/// A unit that cannot fly is kept between the ground and its ceiling: the ground itself, or for a
/// swimmer the water's surface less its own height (on the surface with water walking, on the bed in
/// water too shallow to swim). A flyer is only lifted out of the ground. Where no ground is known
/// (`INVALID_HEIGHT`) `z` stands.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::UpdateAllowedPositionZ` (:11835-11864)
pub(crate) fn unit_allowed_position_z(
    terrain: &ResidentTerrain<'_>,
    shape: AllowedZShape,
    x: f32,
    y: f32,
    z: f32,
) -> f32 {
    if shape.can_fly {
        return match terrain.height(x, y, z, false) {
            Some(ground) if z < ground => ground,
            _ => z,
        };
    }
    // "non fly unit don't must be in air; non swim unit must be at ground"
    let Some(ground) = terrain.height(x, y, z, shape.can_swim) else {
        return z;
    };
    // Silvermoon: never blindly yank a walker straight up onto an overhead ceiling or mountain
    // terrain (Ironforge roof / caves) — whether the vmap tile is not resident yet OR a single
    // downward ray slipped through a tiny WMO floor seam and hit the upward ceiling search or the
    // bare `.map` grid 35-300 yards above the city floor.
    if z < ground - BLIND_LIFT_YARDS {
        return z;
    }
    let max_z = if shape.can_swim {
        terrain.water_or_ground_level((x, y), ground, !shape.water_walk, shape.collision_height)
    } else {
        ground
    };
    // Silvermoon: symmetric guard in the downward direction — never drop a walker straight through
    // an elevated city street, bridge or mesa onto the bare `.map` terrain far underneath when the
    // vmap tile is not resident yet or a ray slips through a WMO floor seam (Stormwind streets at
    // z=94 above z=60 terrain; Thunder Bluff mesas at z=177 above z=20 terrain).
    if z > max_z + BLIND_DROP_YARDS {
        return z;
    }
    if z > max_z {
        max_z
    } else if z < ground {
        ground
    } else {
        z
    }
}

/// `PathFinder::NormalizePath`: every point of `path` re-grounded through
/// [`unit_allowed_position_z`].
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::NormalizePath` (:988-1002)
pub(crate) fn normalize_path(
    terrain: &ResidentTerrain<'_>,
    shape: AllowedZShape,
    path: &mut [Vector3d],
) {
    for point in path {
        point.z = unit_allowed_position_z(terrain, shape, point.x, point.y, point.z);
    }
}

/// Whether any step of `path` climbs or drops more than a yard: a chase's normalized straight line
/// with such a step is abandoned for the full route.
///
/// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `ChaseMovementGenerator::DispatchSplineToPosition` (:507-517)
pub(crate) fn has_z_step(path: &[Vector3d]) -> bool {
    path.windows(2).any(|pair| match pair {
        [a, b] => (a.z - b.z).abs() > STRAIGHT_MAX_Z_STEP,
        _ => false,
    })
}

impl MapData {
    /// [`AllowedZShape`] of a player: it flies only while its client claims `MOVEFLAG_FLYING`, and
    /// always swims.
    ///
    /// upstream: classic/src/game/Entities/Player.h `Player::CanFly` / `Player::CanSwim`
    pub(crate) fn player_allowed_z_shape(&self, player: ObjectGuid) -> AllowedZShape {
        /// upstream: classic/src/game/Entities/Object.h `MOVEFLAG_FLYING`
        const MOVEFLAG_FLYING: u32 = 0x0000_0800;
        AllowedZShape {
            can_fly: self
                .movement_info
                .get(&player)
                .is_some_and(|movement| movement.flags & MOVEFLAG_FLYING != 0),
            can_swim: true,
            water_walk: self.aura.book.has_kind(player, AURA_WATER_WALK),
            collision_height: self.unit_collision_height(player),
        }
    }

    /// The shape a playerbot's `PathFinder(bot)` re-grounds its path with when
    /// `PathFinder.NormalizeZ` is on; `None` when it is off.
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::NormalizePath`
    /// (`if (!sWorld.getConfig(CONFIG_BOOL_PATH_FIND_NORMALIZE_Z) ...) return;`)
    pub(crate) fn bot_normalize_shape(&self, bot: ObjectGuid) -> Option<AllowedZShape> {
        self.config
            .path_finder
            .normalize_z
            .then(|| self.player_allowed_z_shape(bot))
    }

    /// The resident terrain the off-thread re-grounding reads, over `los`.
    pub(crate) fn resident_terrain<'a>(&'a self, los: nav::LosView<'a>) -> ResidentTerrain<'a> {
        ResidentTerrain {
            los,
            height: &self.height,
            dbc: &self.dbc,
        }
    }
}

impl MapState {
    /// [`AllowedZShape`] of `unit`: `CanFly`, `CanSwim`, a water-walking aura and its collision
    /// height.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::UpdateAllowedPositionZ`
    pub(crate) fn allowed_z_shape(&self, unit: ObjectGuid) -> AllowedZShape {
        if matches!(self.sim.map.get(unit), Some(Entity::Player(_))) {
            return self.sim.player_allowed_z_shape(unit);
        }
        AllowedZShape {
            can_fly: self.creature_can_fly(unit),
            can_swim: self.unit_can_swim(unit),
            water_walk: self.sim.aura.book.has_kind(unit, AURA_WATER_WALK),
            collision_height: self.sim.unit_collision_height(unit),
        }
    }

    /// The shape `unit`'s `PathFinder` re-grounds its paths with when `PathFinder.NormalizeZ` is on;
    /// `None` when it is off.
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::NormalizePath`
    /// (`if (!sWorld.getConfig(CONFIG_BOOL_PATH_FIND_NORMALIZE_Z) || m_ignoreNormalization ||
    /// !m_sourceUnit) return;`)
    pub(crate) fn normalize_shape(&self, unit: ObjectGuid) -> Option<AllowedZShape> {
        self.sim
            .config
            .path_finder
            .normalize_z
            .then(|| self.allowed_z_shape(unit))
    }

    /// `object->UpdateAllowedPositionZ(x, y, z)`: the height `object` may hold at `(x, y)` near `z`.
    ///
    /// The call is virtual upstream, so what it does depends on what `object` is: a unit (a player
    /// or a creature) takes `Unit::UpdateAllowedPositionZ` ([`unit_allowed_position_z`] over its
    /// [`AllowedZShape`]: a flyer only lifted out of the ground, a swimmer floating up to the
    /// water's surface less its height), anything else `WorldObject::UpdateAllowedPositionZ` (the
    /// bare ground height, `z` kept where there is none). The `.map` and navmesh tiles under the
    /// point are loaded first.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::UpdateAllowedPositionZ` (:11835) over
    /// classic/src/game/Entities/Object.cpp `WorldObject::UpdateAllowedPositionZ` (:1634)
    pub(crate) fn object_allowed_position_z(
        &mut self,
        object: ObjectGuid,
        x: f32,
        y: f32,
        z: f32,
    ) -> f32 {
        if !matches!(
            self.sim.map.get(object),
            Some(Entity::Player(_) | Entity::Creature(_))
        ) {
            return self.ground_z(x, y, z).unwrap_or(z);
        }
        let shape = self.allowed_z_shape(object);
        let _ = self.sim.height.height_at(x, y);
        if let Some(nav) = self.nav.as_mut() {
            nav.ensure_loaded(x, y);
        }
        let los = match self.nav.as_ref() {
            Some(nav) => nav.los_view(),
            None => nav::LosView::empty(),
        };
        unit_allowed_position_z(&self.sim.resident_terrain(los), shape, x, y, z)
    }

    /// `PathFinder::NormalizePath` on the map thread for `unit`'s `path`: a no-op unless
    /// `PathFinder.NormalizeZ` is on. The `.map` and navmesh tiles under every point are loaded first
    /// so the resident re-grounding sees them.
    ///
    /// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::NormalizePath`
    pub(crate) fn normalize_path_z(&mut self, unit: ObjectGuid, path: &mut [Vector3d]) {
        let Some(shape) = self.normalize_shape(unit) else {
            return;
        };
        for point in path.iter() {
            let _ = self.sim.height.height_at(point.x, point.y);
            if let Some(nav) = self.nav.as_mut() {
                nav.ensure_loaded(point.x, point.y);
            }
        }
        let los = match self.nav.as_ref() {
            Some(nav) => nav.los_view(),
            None => nav::LosView::empty(),
        };
        normalize_path(&self.sim.resident_terrain(los), shape, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::pathfinder_route_tests::flooded;

    /// A world point inside the scratch tiles' ADT `32_32`.
    const AT: (f32, f32) = (-20.0, -20.0);

    fn walker() -> AllowedZShape {
        AllowedZShape {
            can_fly: false,
            can_swim: false,
            water_walk: false,
            collision_height: environment::DEFAULT_COLLISION_HEIGHT,
        }
    }

    fn reground(height: &HeightMap, shape: AllowedZShape, z: f32) -> f32 {
        let dbc = Dbc::empty();
        let terrain = ResidentTerrain {
            los: nav::LosView::empty(),
            height,
            dbc: &dbc,
        };
        unit_allowed_position_z(&terrain, shape, AT.0, AT.1, z)
    }

    /// A walker is pulled onto the ground from above and below; a flyer is only lifted out of it.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::UpdateAllowedPositionZ` (:11842-11863)
    #[test]
    fn a_walker_is_held_on_the_ground_and_a_flyer_only_out_of_it() {
        let dry = flooded("normalize-dry", None);
        assert!((reground(&dry, walker(), 6.0)).abs() < 1e-4, "pulled down");
        assert!((reground(&dry, walker(), -0.5)).abs() < 1e-4, "lifted up");
        let flyer = AllowedZShape {
            can_fly: true,
            ..walker()
        };
        assert!(
            (reground(&dry, flyer, 6.0) - 6.0).abs() < 1e-4,
            "a flyer keeps its height in the air"
        );
        assert!(
            reground(&dry, flyer, -0.5).abs() < 1e-4,
            "but not under ground"
        );
    }

    /// Without the static models under it (or across a WMO floor seam), a walker far under the
    /// overhead terrain/ceiling (Ironforge) or far above the bare ground underneath (Stormwind /
    /// Thunder Bluff) keeps its height; small steps are still snapped onto the ground.
    #[test]
    fn a_walker_far_under_the_grid_is_not_lifted_without_the_models() {
        let dry = flooded("normalize-blind", None);
        assert!(
            (reground(&dry, walker(), -20.0) + 20.0).abs() < 1e-4,
            "kept under a terrain it may be inside"
        );
        assert!(reground(&dry, walker(), -4.0).abs() < 1e-4, "lifted a step");
        assert!(
            (reground(&dry, walker(), 34.0) - 34.0).abs() < 1e-4,
            "kept above bare terrain on an elevated city street (Stormwind)"
        );
        assert!(
            reground(&dry, walker(), 6.0).abs() < 1e-4,
            "small step down still grounds"
        );
    }

    /// A swimmer in water ten yards deep may hold any height between the bed and the surface less
    /// its own height; water walking puts it on the surface; a walker stays on the bed.
    ///
    /// upstream: classic/src/game/Entities/Unit.cpp `Unit::UpdateAllowedPositionZ` (:11844-11856)
    /// over classic/src/game/Maps/GridMap.cpp `TerrainInfo::GetWaterOrGroundLevel` (:1194-1220)
    #[test]
    fn a_swimmer_floats_under_the_surface_less_its_height() {
        let lake = flooded("normalize-lake", Some(10.0));
        let swimmer = AllowedZShape {
            can_swim: true,
            ..walker()
        };
        let ceiling = 10.0 - environment::DEFAULT_COLLISION_HEIGHT;
        assert!(
            (reground(&lake, swimmer, 12.0) - ceiling).abs() < 1e-4,
            "above the water: down to its surface less the swimmer's height"
        );
        assert!(
            (reground(&lake, swimmer, 4.0) - 4.0).abs() < 1e-4,
            "mid-water: where it is"
        );
        let water_walker = AllowedZShape {
            water_walk: true,
            ..swimmer
        };
        assert!(
            (reground(&lake, water_walker, 12.0) - 10.0).abs() < 1e-4,
            "water walking: on the surface"
        );
        assert!(
            reground(&lake, walker(), 4.0).abs() < 1e-4,
            "a non-swimmer walks the bed"
        );
    }

    /// A chase's straight line with any step over a yard of height is abandoned.
    ///
    /// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
    /// `ChaseMovementGenerator::DispatchSplineToPosition` (:507-517)
    #[test]
    fn a_step_over_a_yard_of_height_is_a_z_step() {
        let at = |z| Vector3d { x: 0.0, y: 0.0, z };
        assert!(!has_z_step(&[at(0.0), at(1.0), at(1.5)]));
        assert!(has_z_step(&[at(0.0), at(1.0), at(2.1)]));
    }
}
