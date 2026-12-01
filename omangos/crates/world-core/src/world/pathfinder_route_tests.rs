//! Reachability through the reference `PathFinder` over a real terrain navmesh
//! ([`harness::terrain`](super::harness::terrain)): each end located on the nearest polygon within
//! the search boxes, the mover's polygon filter, and the path type the caller tests.

use ::terrain as terrain_grid;
use shared::ObjectGuid;

use super::harness::{TestMap, terrain};
use super::{PathRoute, Vector3d};
use crate::bot_host::MapAccess;

fn at((x, y, z): (f32, f32, f32)) -> Vector3d {
    Vector3d { x, y, z }
}

/// A map over the plain-and-hill terrain.
fn terrain_map() -> TestMap {
    TestMap::new().with_terrain_navmesh(&[terrain::plain_and_hill()])
}

/// A route around mobs is re-planned once the bot has walked 20 yards of it — the mobs it skirted
/// have moved and new ones are in range — while a re-issue before that keeps the leg in flight,
/// and a plain move keeps its leg however far it has walked. The live capture: a bot walking to its
/// next quest spot kept the route it planned at the start of a 200-yard leg and walked straight
/// into the mobs it passed.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/SetAvoidAreaAction.cpp
/// `SetAvoidAreaAction::isUseful` (`"last avoid"` more than 20 yards behind)
#[tokio::test]
async fn an_avoiding_leg_is_replanned_after_twenty_yards() {
    let mut fixture = terrain_map();
    let bot = bot_at(&mut fixture, terrain::PLAIN);
    let map = fixture.map();
    let (dx, dy, dz) = terrain::PLAIN_FAR;
    assert!(map.bot_move_avoiding_mobs(bot.raw(), dx, dy, dz, 0));
    assert!(
        map.bot_point_leg_in_flight(bot, dx, dy, true),
        "the leg is in flight"
    );
    // Three seconds at run speed: 21 of the 30 yards walked.
    let later = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    let walked = map
        .sim
        .motion_state
        .masters
        .get_mut(&bot)
        .and_then(|mm| {
            mm.advance(later);
            mm.spline_travelled_yards()
        })
        .expect("still walking");
    assert!(walked >= 20.0, "walked {walked}");
    assert!(
        !map.bot_point_leg_in_flight(bot, dx, dy, true),
        "an avoiding re-issue now re-plans"
    );
    assert!(
        map.bot_point_leg_in_flight(bot, dx, dy, false),
        "a plain re-issue still keeps the leg"
    );
}

/// A playerbot standing at `pos`.
fn bot_at(fixture: &mut TestMap, pos: (f32, f32, f32)) -> ObjectGuid {
    fixture.spawn_player(|player| {
        player.is_bot = true;
        (player.position.x, player.position.y, player.position.z) = pos;
    })
}

/// The path type follows upstream's: a reached goal is NORMAL, a goal on a ledge with no way up
/// is INCOMPLETE, and a goal with no polygon in reach (and no water) is NOPATH for a player.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
/// (:414-448, :786-789)
#[tokio::test]
async fn the_pathfinder_route_carries_upstreams_path_type() {
    let mut fixture = terrain_map();
    let walker = fixture.spawn_player(|player| {
        (player.position.x, player.position.y, player.position.z) = terrain::PLAIN;
    });
    let map = fixture.map();
    assert!(matches!(
        map.pathfinder_route(walker, at(terrain::PLAIN), at(terrain::PLAIN_FAR)),
        PathRoute::Normal(_)
    ));
    assert!(matches!(
        map.pathfinder_route(walker, at(terrain::PLAIN), at(terrain::LEDGE)),
        PathRoute::Incomplete(_)
    ));
    assert_eq!(
        map.pathfinder_route(walker, at(terrain::PLAIN), at((-300.0, -300.0, 0.0))),
        PathRoute::NoPath
    );
}

/// A point on the ledge block's top with no polygon under it: the nearest polygon is the plain's,
/// at the foot of the block's west face about 5 yards away, inside the search box and within
/// `farFromPoly`'s 7 yards.
const LEDGE_EDGE: (f32, f32, f32) = (-25.5, -23.0, 3.0);

/// A route to a goal beside its end polygon (located within the search box, not far from it) ends
/// on that polygon's boundary, not on the goal: `findSmoothPath` steers to
/// `closestPointOnPolyBoundary(endPoly, endPos)` and the path type stays NORMAL. The port ended the
/// route on the requested goal, so a leg there climbed the 3-yard block.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::findSmoothPath`
/// (`closestPointOnPolyBoundary(m_smoothPathPolyRefs[npolys - 1], endPos, targetPos)`, the
/// "Reached end of path" copy of `targetPos`) and `PathFinder::BuildPointPath`
/// (`setActualEndPosition(m_pathPoints[pointCount - 1])`)
#[tokio::test]
async fn a_route_to_a_goal_beside_its_polygon_ends_on_the_polygon_boundary() {
    let mut fixture = terrain_map();
    let walker = fixture.spawn_player(|player| {
        (player.position.x, player.position.y, player.position.z) = terrain::PLAIN;
    });
    let map = fixture.map();
    let PathRoute::Normal(points) =
        map.pathfinder_route(walker, at(terrain::PLAIN), at(LEDGE_EDGE))
    else {
        panic!("the goal's polygon is reached: a NORMAL route");
    };
    let &(x, y, z) = points.last().expect("a route has an end");
    let (gx, gy, _) = LEDGE_EDGE;
    assert!(
        (x - gx).hypot(y - gy) > 4.0,
        "the route ends on the plain polygon's boundary, short of the goal: {points:?}"
    );
    assert!(
        z < 1.5,
        "the route stays on the plain, it does not climb the block: {points:?}"
    );
}

/// A bot can path from just beside the mesh (its end located within the 5-yard box) but not up
/// a 55° slope its filter keeps it off — on the map thread and in the parallel decide pass alike.
/// The complete-only point-in-polygon query answered both the other way round.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::getPolyByLocation`
/// (`NearPolySearchBound`) and `PathFinder::createFilter` (`excludeFlags |= NAV_GROUND_STEEP` for a
/// bot), tested `PATHFIND_NORMAL`
#[tokio::test]
async fn a_bot_can_path_from_beside_the_mesh_but_not_up_a_steep_slope() {
    let mut fixture = terrain_map();
    let beside = bot_at(&mut fixture, terrain::BESIDE_PLAIN);
    let foot = bot_at(&mut fixture, terrain::HILL_FOOT);
    let (fx, fy, fz) = terrain::PLAIN_FAR;
    let (tx, ty, tz) = terrain::hill_top();

    let map = fixture.map();
    assert!(
        map.bot_can_pathfind_to(beside.raw(), fx, fy, fz),
        "the map thread locates the off-mesh start"
    );
    assert!(
        !map.bot_can_pathfind_to(foot.raw(), tx, ty, tz),
        "the map thread keeps a bot off the steep ramp"
    );

    let los = map.nav.as_ref().expect("terrain nav").los_view();
    let mut decide = super::bot_decide::DecideAccess::new(&map.sim, los);
    assert!(
        decide.bot_can_pathfind_to(beside.raw(), fx, fy, fz),
        "the decide pass locates the off-mesh start"
    );
    assert!(
        !decide.bot_can_pathfind_to(foot.raw(), tx, ty, tz),
        "the decide pass keeps a bot off the steep ramp"
    );
}

/// A pet ordered onto a target on a ledge with no way up attacks: its `PathFinder` route is the
/// partial one to the ledge's foot, and only `PATHFIND_NOPATH` makes it refuse. The complete-only
/// query had no route, and the pet answered "can't attack".
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `CheckPathToTarget` (:38-42)
#[tokio::test]
async fn a_pet_has_a_path_to_a_target_on_a_ledge() {
    let mut fixture = terrain_map();
    let pet = fixture.spawn_creature(|creature| {
        (
            creature.position.x,
            creature.position.y,
            creature.position.z,
        ) = terrain::PLAIN;
    });
    let ledged = fixture.spawn_creature(|creature| {
        (
            creature.position.x,
            creature.position.y,
            creature.position.z,
        ) = terrain::LEDGE;
    });
    let stranded = fixture.spawn_creature(|creature| {
        (
            creature.position.x,
            creature.position.y,
            creature.position.z,
        ) = (-300.0, -300.0, 0.0);
    });
    let map = fixture.map();
    assert!(map.pet_has_path_to(pet, ledged));
    assert!(
        !map.pet_has_path_to(pet, stranded),
        "no polygon in reach of the target: NOPATH"
    );
}

/// Each leg of a pet's path to its target is sighted at the pet's own collision height: its
/// model's `CollisionHeight` at its scale. A beam hung from 2.5 to 3.5 yards across the path lets a
/// pet of the default height see under it, but blocks one whose model stands three yards tall. The
/// port sighted every pet at the unscaled default.
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `CheckPathToTarget` (:44-51, `float
/// collisionHeight = pet->GetCollisionHeight();`)
#[tokio::test]
async fn a_pets_path_is_sighted_at_its_own_collision_height() {
    /// A model 1.5 yards tall, worn at scale 2.
    const TALL_DISPLAY: u32 = 9001;
    /// A beam across the x = 0 plane, between 2.5 and 3.5 yards up.
    const BEAM: [[(f32, f32, f32); 3]; 2] = [
        [(0.0, -5.0, 2.5), (0.0, 5.0, 2.5), (0.0, 5.0, 3.5)],
        [(0.0, -5.0, 2.5), (0.0, 5.0, 3.5), (0.0, -5.0, 3.5)],
    ];
    let mut fixture = TestMap::new().with_los_occluders(&BEAM).with_dbc(|dbc| {
        dbc.push_display_model(TALL_DISPLAY, 1.0, 1.0);
        if let Some(model) = dbc.creature_model_data.rows.last_mut() {
            model.collision_height = 1.5;
        }
    });
    let short = creature_at(&mut fixture, (-10.0, 0.0, 0.0));
    let tall = fixture.spawn_creature(|creature| {
        creature.display_id = TALL_DISPLAY;
        creature.scale = 2.0;
        (
            creature.position.x,
            creature.position.y,
            creature.position.z,
        ) = (-10.0, 1.0, 0.0);
    });
    let target = creature_at(&mut fixture, (10.0, 0.0, 0.0));
    let map = fixture.map();
    // Both walk the straight line, so the one leg crosses the beam.
    map.sim.ignore_mmap.insert(short);
    map.sim.ignore_mmap.insert(tall);
    assert!(
        map.pet_has_path_to(short, target),
        "the default height sees under the beam"
    );
    assert!(
        !map.pet_has_path_to(tall, target),
        "three yards up, the beam is in the way"
    );
}

/// The imp's goal is its casting position chosen the way `GetNearPoint` chooses it: the naive point
/// 25 yards from the target toward the imp is tried first, and when the target cannot see it the
/// `ObjectPosSelector` sweep turns the angle until it finds one the target can. A post stands just
/// in front of the naive point, so the target cannot see it and the imp's leg to it runs into the
/// post; a few hundredths of a radian round, both clear. The port projected the naive point
/// straight, with no sight test or sweep, so the imp refused the order ("can't attack").
///
/// upstream: classic/src/game/Entities/PetHandler.cpp `CheckPathToTarget` (:34-36,
/// `target->GetNearPoint(pet, ..., pet->GetObjectBoundingRadius(), attackDistance, angle, ...)`),
/// classic/src/game/Entities/Object.cpp `WorldObject::GetNearPointAt`
#[tokio::test]
async fn an_imps_casting_position_sweeps_round_what_its_target_cannot_see_through() {
    /// A thin post across the x = -23 plane, half a yard either side of the line, floor to sky.
    const POST: [[(f32, f32, f32); 3]; 2] = [
        [
            (-23.0, -0.5, -10.0),
            (-23.0, 0.5, -10.0),
            (-23.0, 0.5, 10.0),
        ],
        [
            (-23.0, -0.5, -10.0),
            (-23.0, 0.5, 10.0),
            (-23.0, -0.5, 10.0),
        ],
    ];
    let mut fixture = TestMap::new().with_los_occluders(&POST);
    let owner = fixture.spawn_player(|player| player.level = 40);
    let imp = creature_at(&mut fixture, (-10.0, 0.0, 0.0));
    let target = creature_at(&mut fixture, (0.0, 0.0, 0.0));
    let now = tokio::time::Instant::now();
    fixture.map().sim.controlled.insert_active_pet(
        imp,
        crate::pets::Controlled {
            owner,
            command: crate::pets::COMMAND_FOLLOW,
            react: crate::pets::REACT_DEFENSIVE,
            spells: Vec::new(),
            autocast: Vec::new(),
            teach: Vec::new(),
            spells_disabled_until: now,
            next_follow_at: now,
            next_happiness_at: now,
            next_loyalty_at: now,
            next_focus_at: now,
            last_attack_command_at: None,
            stay_pos: None,
            mode_flags: crate::pets::mode::DEFAULT,
            name_timestamp: 0,
            aspect: crate::pets::Aspect::SummonPet(crate::pets::SummonPet {
                pet_number: 1,
                name: "Imp".to_owned(),
                level: 40,
                created_by_spell: 688,
            }),
        },
    );
    let map = fixture.map();
    // The imp walks the straight line, so its one leg is the line to the chosen point.
    map.sim.ignore_mmap.insert(imp);
    assert!(
        map.pet_has_path_to(imp, target),
        "the sweep moves the casting position round the post"
    );
}

/// A creature at `pos`.
fn creature_at(fixture: &mut TestMap, pos: (f32, f32, f32)) -> ObjectGuid {
    fixture.spawn_creature(|creature| {
        (
            creature.position.x,
            creature.position.y,
            creature.position.z,
        ) = pos;
    })
}

/// A chase relaunch launches only a leg that ends within combat reach of its victim. A victim just
/// off the mesh edge is reached: the route locates its end within the 5-yard box and ends within
/// combat reach, so the leg flies and the chase is reachable. A victim across a trench the mesh
/// does not bridge is not: the partial route ends on the near rim, out of combat reach, so the leg
/// is refused, the creature stays put, and the unreachable victim arms the evade timer. A victim
/// with no polygon in reach has no route at all (`PATHFIND_NOPATH`) and is unreachable the same
/// way — however close it stands: the dispatch fails on `PATHFIND_NOPATH` rather than flying a
/// short straight leg. The chase launched the partial leg and, with a spline in flight, read the
/// far floor as reachable; and it flew a straight leg of up to 15 yards with no route at all.
///
/// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `ChaseMovementGenerator::DispatchSplineToPosition` (`checkReachable`: `IsReachablePositionToTarget`
/// on the path's last point), `ChaseMovementGenerator::IsReachable`, and
/// classic/src/game/Entities/Unit.cpp `Unit::SelectHostileTarget` (:9084-9101)
#[tokio::test]
async fn a_chaser_refuses_a_leg_that_ends_out_of_reach_of_its_victim() {
    for (tile, chaser_at, victim_at, reachable, case) in [
        (
            terrain::plain_and_hill(),
            terrain::PLAIN,
            terrain::BESIDE_PLAIN,
            true,
            "the off-mesh victim",
        ),
        (
            terrain::trench(),
            terrain::TRENCH_WEST,
            terrain::TRENCH_EAST,
            false,
            "the victim across the trench",
        ),
        (
            terrain::plain_and_hill(),
            terrain::PLAIN,
            (-300.0, -300.0, 0.0),
            false,
            "the victim with no polygon in reach",
        ),
        (
            terrain::plain_and_hill(),
            (-30.0, -39.0, 0.0),
            (-30.0, -54.0, 0.0),
            false,
            "the nearby victim with no polygon in reach",
        ),
    ] {
        let mut fixture = TestMap::new().with_terrain_navmesh(&[tile]);
        let chaser = fixture.spawn_creature(|creature| {
            creature.health = 500;
            (
                creature.position.x,
                creature.position.y,
                creature.position.z,
            ) = chaser_at;
        });
        let victim = fixture.spawn_player(|player| {
            (player.position.x, player.position.y, player.position.z) = victim_at;
        });
        let map = fixture.map();
        let now = tokio::time::Instant::now();
        map.begin_attack(chaser, victim, now);
        super::threat_state::add_threat(map, chaser, victim, 50.0, now);

        // Both movement passes: the one for movers a player can see, and the one for the rest.
        super::motion_state::update_motion(map, now, true);
        super::motion_state::update_motion(map, now, false);
        let launched = map
            .sim
            .motion_state
            .masters
            .get(&chaser)
            .is_some_and(super::MotionMaster::has_spline);
        assert_eq!(launched, reachable, "{case}: the chase leg launches");

        // A refused first relaunch leaves the chase travelling (`!i_targetReached`) until the frame
        // that counts it arrived, and only the relaunch on the next 250 ms recheck leaves it
        // standing unreachable.
        let later = now + std::time::Duration::from_millis(300);
        super::motion_state::update_motion(map, later, true);
        super::motion_state::update_motion(map, later, false);
        map.resolve_combat(later);
        assert_eq!(
            map.sim.melee.evade_timer.contains_key(&chaser),
            !reachable,
            "{case}: the evade timer is armed"
        );
    }
}

/// A resident `.map` tile over ADT `32_32` whose ground is at 0 under water whose surface is at
/// `surface` (no water when `None`).
pub(super) fn flooded(scratch: &str, surface: Option<f32>) -> terrain_grid::HeightMap {
    let root =
        std::env::temp_dir().join(format!("omangos-bot-path-{scratch}-{}", std::process::id()));
    let dir = root.join("maps").join("0");
    std::fs::create_dir_all(&dir).expect("creating the scratch map directory");
    let tile = terrain_grid::HeightTile::from_grids(
        vec![0.0; 129 * 129],
        vec![0.0; 128 * 128],
        vec![1; 16 * 16],
        terrain_grid::LiquidGrids {
            kinds: vec![
                if surface.is_some() {
                    terrain_grid::LIQUID_WATER
                } else {
                    0
                };
                16 * 16
            ],
            show: vec![0xFF; 128 * 128 / 8],
            heights: vec![surface.unwrap_or(0.0); 129 * 129],
        },
    )
    .expect("the grids are the documented lengths");
    let mut bytes = Vec::new();
    tile.write(&mut bytes).expect("serialising the tile");
    std::fs::write(dir.join("32_32.map"), &bytes).expect("writing the tile");
    let mut height = terrain_grid::HeightMap::new(root.join("maps"), 0);
    let (a, b) = (32, 32);
    assert!(height.load(a, b), "the tile is resident");
    height
}

/// A bot's reachability is the playerbots' `canPathTo`: up to 40 `PathFinder` attempts chained end to
/// start, the last ending within `TargetPosRecalcDistance` of the target. A partial route that stops
/// underwater swims on toward an underwater target it can see, so a bot crosses a flooded trench
/// its navmesh does not bridge — on the map thread and in the decide pass alike — but not a dry one.
/// A single `PATHFIND_NORMAL` test refused both.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/WorldPosition.cpp `WorldPosition::getPathFromPath`,
/// `WorldPosition::getPathStepFrom` (the underwater `PATHFIND_INCOMPLETE` step) and
/// `WorldPosition::isPathTo`
#[tokio::test]
async fn a_bot_swims_across_a_flooded_trench_but_not_a_dry_one() {
    let mut fixture = TestMap::new().with_terrain_navmesh(&[terrain::trench()]);
    let bot = bot_at(&mut fixture, terrain::TRENCH_WEST);
    let (tx, ty, tz) = terrain::TRENCH_EAST;
    let map = fixture.map();

    map.sim.height = flooded("dry", None);
    assert!(
        !map.bot_can_pathfind_to(bot.raw(), tx, ty, tz),
        "no water: the partial route stops at the trench"
    );

    map.sim.height = flooded("wet", Some(10.0));
    assert!(
        map.bot_can_pathfind_to(bot.raw(), tx, ty, tz),
        "the map thread swims on across the trench"
    );
    let los = map.nav.as_ref().expect("terrain nav").los_view();
    let mut decide = super::bot_decide::DecideAccess::new(&map.sim, los);
    assert!(
        decide.bot_can_pathfind_to(bot.raw(), tx, ty, tz),
        "the decide pass swims on across the trench"
    );
}

/// Eight and a half yards beyond the plain's west edge: off the mesh, outside `farFromPoly`'s 7
/// yards but inside the 10-yard search box, so its end is located far from its polygon.
const FAR_OFF_PLAIN: (f32, f32, f32) = (-128.5, -23.0, 0.0);
/// [`FAR_OFF_PLAIN`] a yard higher than the plain: a player's goal above its start.
const FAR_OFF_PLAIN_ABOVE: (f32, f32, f32) = (-128.5, -23.0, 1.0);

/// A goal far off its polygon is swum straight to when it lies under water and the mover can swim
/// (`PATHFIND_NORMAL | PATHFIND_NOT_USING_PATH`); on dry ground a mover that cannot fly gets the
/// INCOMPLETE route pulled onto the polygon. The playerbots build skips the shortcut for a player
/// whose goal is higher than its start. The port pulled every such goal onto the polygon.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
/// (:452-491, `farFromPoly` → `IsUnderWater` → `CanSwim`/`CanFly`, `IsPointHigherThan`)
#[tokio::test]
async fn a_swimmer_shortcuts_to_a_goal_far_off_its_polygon_under_water() {
    let mut fixture = terrain_map();
    let swimmer = creature_at(&mut fixture, terrain::PLAIN);
    let player = fixture.spawn_player(|player| {
        (player.position.x, player.position.y, player.position.z) = terrain::PLAIN;
    });
    let map = fixture.map();
    let straight = |to: (f32, f32, f32)| PathRoute::Normal(vec![terrain::PLAIN, to]);

    map.sim.height = flooded("far-dry", None);
    assert!(
        matches!(
            map.pathfinder_route(swimmer, at(terrain::PLAIN), at(FAR_OFF_PLAIN)),
            PathRoute::Incomplete(_)
        ),
        "dry ground and no wings: the goal is pulled onto the polygon"
    );

    map.sim.height = flooded("far-wet", Some(10.0));
    assert_eq!(
        map.pathfinder_route(swimmer, at(terrain::PLAIN), at(FAR_OFF_PLAIN)),
        straight(FAR_OFF_PLAIN),
        "a swimmer swims the straight line to an underwater goal"
    );
    assert_eq!(
        map.pathfinder_route(player, at(terrain::PLAIN), at(FAR_OFF_PLAIN)),
        straight(FAR_OFF_PLAIN),
        "a player swims too"
    );
    assert!(
        matches!(
            map.pathfinder_route(player, at(terrain::PLAIN), at(FAR_OFF_PLAIN_ABOVE)),
            PathRoute::Incomplete(_)
        ),
        "a player's goal higher than its start skips the shortcut"
    );
}

/// The movement legs a chase, follow or point move launches take the same shortcut: the batched
/// planner and the serial one-shot leg both end on the underwater goal, not on the polygon edge.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath`
/// (:452-491)
#[tokio::test]
async fn a_swimmers_leg_to_a_goal_far_off_its_polygon_ends_on_the_goal() {
    let mut fixture = terrain_map();
    let swimmer = creature_at(&mut fixture, terrain::PLAIN);
    let map = fixture.map();
    map.sim.height = flooded("far-leg", Some(10.0));
    let (here, dest) = (at(terrain::PLAIN), at(FAR_OFF_PLAIN));

    let request = super::LegRequest {
        guid: swimmer,
        from: map
            .sim
            .map
            .get(swimmer)
            .map(crate::entities::Entity::position)
            .expect("the swimmer is on the map"),
        here,
        dest,
        speed: 7.0,
        walk: false,
        facing: super::Facing::Tangent,
        cut: None,
        reach_check: None,
        no_route: super::NoRouteLeg::ShortStraight,
        shortcut_speed: None,
        ignore_mmap: false,
        routing: map.mover_routing(swimmer, here, dest),
        straight_first: None,
        normalize: None,
    };
    let los = map.nav.as_ref().expect("terrain nav").los_view();
    let plan = super::plan_leg(map.sim.resident_terrain(los), &request).expect("the leg launches");
    assert_eq!(
        plan.path,
        vec![here, dest],
        "the batched planner swims straight"
    );

    let spline = map
        .launch_leg(
            swimmer,
            dest,
            &[],
            7.0,
            false,
            super::Facing::Tangent,
            false,
            tokio::time::Instant::now(),
        )
        .expect("the serial leg launches");
    let end = spline.final_destination();
    assert_eq!(
        (end.x, end.y, end.z),
        FAR_OFF_PLAIN,
        "the serial leg swims straight"
    );
}

/// A bot's `canPathTo` step toward an underwater goal far off its polygon is the swim shortcut,
/// whose `PATHFIND_NORMAL | PATHFIND_NOT_USING_PATH` type `getPathStepFrom` does not accept: the
/// step is empty and the bot cannot path there. With the goal higher than the bot the shortcut is
/// skipped and the step is the partial route, swum on toward the goal. The port swam on to both.
///
/// upstream: classic/src/modules/PlayerBots/playerbot/WorldPosition.cpp `WorldPosition::getPathStepFrom`
/// (`type == PATHFIND_NORMAL`) over classic/src/game/MotionGenerators/PathFinder.cpp
/// `PathFinder::BuildPolyPath` (:452-491, `IsPointHigherThan`)
#[tokio::test]
async fn a_bot_cannot_path_to_an_underwater_goal_far_off_its_polygon() {
    let mut fixture = terrain_map();
    let bot = bot_at(&mut fixture, terrain::PLAIN);
    let map = fixture.map();
    map.sim.height = flooded("far-bot", Some(10.0));
    let (fx, fy, fz) = FAR_OFF_PLAIN;
    assert!(
        !map.bot_can_pathfind_to(bot.raw(), fx, fy, fz),
        "the map thread's step is the shortcut, which is no path"
    );
    let los = map.nav.as_ref().expect("terrain nav").los_view();
    let mut decide = super::bot_decide::DecideAccess::new(&map.sim, los);
    assert!(
        !decide.bot_can_pathfind_to(bot.raw(), fx, fy, fz),
        "the decide pass's step is the shortcut, which is no path"
    );

    let step =
        |goal| super::bot_path_step_end(map.sim.resident_terrain(los), None, terrain::PLAIN, goal);
    assert_eq!(step(FAR_OFF_PLAIN), None, "the shortcut step is empty");
    let (x, _, _) = step(FAR_OFF_PLAIN_ABOVE).expect("a higher goal's step is the partial route");
    assert!(
        x < -120.0,
        "the partial route ends on the polygon's edge and swims on past it, to {x}"
    );
}

/// On a map with no nav data a bot's `canPathTo` step is the pathfinding-disabled shortcut
/// (`PATHFIND_NORMAL | PATHFIND_NOT_USING_PATH`), which `getPathStepFrom` does not accept: the bot
/// can path only to where it already stands — on the map thread as in the decide pass. The map
/// thread failed open and answered every target reachable.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::calculate` (`!m_navMesh`
/// → `BuildShortcut`) under classic/src/modules/PlayerBots/playerbot/WorldPosition.cpp
/// `WorldPosition::getPathStepFrom` (`type == PATHFIND_NORMAL`) and `WorldPosition::isPathTo`
#[tokio::test]
async fn a_bot_on_a_map_with_no_nav_data_cannot_path_anywhere_else() {
    let mut fixture = TestMap::new();
    let bot = bot_at(&mut fixture, (0.0, 0.0, 0.0));
    let map = fixture.map();
    assert!(map.nav.is_none(), "the map has no nav data");
    assert!(
        !map.bot_can_pathfind_to(bot.raw(), 30.0, 0.0, 0.0),
        "the map thread has no path to a target elsewhere"
    );
    assert!(
        map.bot_can_pathfind_to(bot.raw(), 0.0, 0.0, 0.0),
        "the path starts where the bot stands"
    );
    let mut decide = super::bot_decide::DecideAccess::new(&map.sim, nav::LosView::empty());
    assert!(
        !decide.bot_can_pathfind_to(bot.raw(), 30.0, 0.0, 0.0),
        "the decide pass agrees"
    );
}

/// A `Pet` swims wherever it is player-controlled, and otherwise wherever its owner can, whatever
/// its own template says; only a creature that is not a `Pet` (a plain spawn, a summoned Infernal)
/// is held to its `InhabitType`. Every unit here is of a template that cannot swim, so only those
/// that swim by `Pet::CanSwim` take the shortcut to the underwater goal. The port read every
/// creature's template.
///
/// upstream: classic/src/game/Entities/Pet.h `Pet::CanSwim` under
/// classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildPolyPath` (:452-491)
#[tokio::test]
async fn a_pet_swims_wherever_its_owner_can() {
    /// A template that walks but cannot swim.
    const LANDLUBBER: u32 = 9_917;
    let mut fixture = terrain_map();
    let player = fixture.spawn_player(|player| {
        (player.position.x, player.position.y, player.position.z) = terrain::PLAIN;
    });
    let ground_only = |fixture: &mut TestMap, flags: u32| {
        fixture.spawn_creature(|creature| {
            creature.entry = LANDLUBBER;
            creature.unit_flags |= flags;
            (
                creature.position.x,
                creature.position.y,
                creature.position.z,
            ) = terrain::PLAIN;
        })
    };
    let plain = ground_only(&mut fixture, 0);
    let players_guardian = ground_only(&mut fixture, 0);
    let players_infernal = ground_only(&mut fixture, 0);
    let creatures_guardian = ground_only(&mut fixture, 0);
    let controlled_guardian =
        ground_only(&mut fixture, crate::entities::UNIT_FLAG_PLAYER_CONTROLLED);
    let map = fixture.map();
    map.sim.height = flooded("pet-swim", Some(10.0));
    map.sim.inhabit_types = std::sync::Arc::new(std::collections::HashMap::from([(
        LANDLUBBER,
        crate::entities::INHABIT_GROUND,
    )]));
    for (guardian, owner, pet) in [
        (players_guardian, player, true),
        (players_infernal, player, false),
        (creatures_guardian, plain, true),
        (controlled_guardian, plain, true),
    ] {
        map.sim.guardian_owner.insert(guardian, owner);
        if pet {
            map.sim.summons.guardian_pets.insert(guardian);
        }
    }
    let straight = PathRoute::Normal(vec![terrain::PLAIN, FAR_OFF_PLAIN]);

    for (mover, swims, case) in [
        (plain, false, "a plain creature keeps to its template"),
        (
            players_guardian,
            true,
            "a player's guardian swims as its owner does",
        ),
        (players_infernal, false, "a summoned Infernal is no Pet"),
        (
            creatures_guardian,
            false,
            "a landlubber's guardian keeps to the shore",
        ),
        (
            controlled_guardian,
            true,
            "a player-controlled Pet always swims",
        ),
    ] {
        let route = map.pathfinder_route(mover, at(terrain::PLAIN), at(FAR_OFF_PLAIN));
        assert_eq!(route == straight, swims, "{case}: {route:?}");
    }
}

/// The chase contact point by a victim standing on the ledge is on the ledge top: upstream's
/// `GetNearPoint` starts the point at the victim's own height and snaps it through the chaser's
/// `UpdateAllowedPositionZ`, which leaves it there when no surface answers (the fixture has no
/// `.map` grid, and its ledge block is terrain, not a placed model the vmap holds). The port bypassed
/// `GetNearPoint` and fell back to the CHASER's height, the plain below the block.
///
/// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `ChaseMovementGenerator::_getLocation` → classic/src/game/Entities/Object.cpp
/// `WorldObject::GetNearPointAt`
#[tokio::test]
async fn a_chase_contact_by_a_victim_on_the_ledge_is_on_the_ledge_top() {
    let mut fixture = terrain_map();
    let chaser = creature_at(&mut fixture, terrain::PLAIN);
    let victim = fixture.spawn_player(|player| {
        (player.position.x, player.position.y, player.position.z) = terrain::LEDGE;
    });
    let map = fixture.map();
    let contact = map
        .resolve_chase_input(chaser, victim)
        .expect("both units are on the map")
        .contact;
    assert!(
        (contact.z - terrain::LEDGE.2).abs() < 0.5,
        "the contact point stands on the ledge top: {contact:?}"
    );
}

/// A follow's `IsReachable` is its last path's type: a creature following a leader up on the ledge
/// it has no way onto routes only the partial path to the ledge's foot, which is not
/// `PATHFIND_NORMAL`, so its current generator reads as unreachable; following one across the
/// plain it reads as reachable. A follow that has built no path yet is reachable. The port answered
/// `true` for every follow.
///
/// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `TargetedMovementGeneratorMedium::IsReachable` (`i_path ? i_path->getPathType() &
/// PATHFIND_NORMAL : true`)
#[tokio::test]
async fn a_follow_is_reachable_by_its_last_paths_type() {
    for (leader_at, reachable, case) in [
        (terrain::LEDGE, false, "a leader on the ledge"),
        (terrain::PLAIN_FAR, true, "a leader across the plain"),
    ] {
        let mut fixture = terrain_map();
        let follower = creature_at(&mut fixture, terrain::PLAIN);
        let leader = fixture.spawn_player(|player| {
            (player.position.x, player.position.y, player.position.z) = leader_at;
        });
        let map = fixture.map();
        map.start_follow(follower, leader, 1.0, 0.0);
        assert!(
            map.current_generator_reachable(follower),
            "{case}: a follow with no path yet is reachable"
        );

        let now = tokio::time::Instant::now();
        super::motion_state::update_motion(map, now, true);
        super::motion_state::update_motion(map, now, false);
        assert_eq!(
            map.current_generator_reachable(follower),
            reachable,
            "{case}: the follow's path type decides"
        );
    }
}

/// A chase leg from `here` to `dest` for `chaser`, as the movement gather builds one, with its
/// straight-line first try set to `straight_first`.
fn chase_leg(
    map: &mut super::MapState,
    chaser: ObjectGuid,
    here: Vector3d,
    dest: Vector3d,
    straight_first: Option<super::StraightFirst>,
) -> super::LegRequest {
    super::LegRequest {
        guid: chaser,
        from: map
            .sim
            .map
            .get(chaser)
            .map(crate::entities::Entity::position)
            .expect("the chaser is on the map"),
        here,
        dest,
        speed: 7.0,
        walk: false,
        facing: super::Facing::Tangent,
        cut: None,
        reach_check: None,
        no_route: super::NoRouteLeg::Fail,
        shortcut_speed: None,
        ignore_mmap: false,
        routing: map.mover_routing(chaser, here, dest),
        straight_first,
        normalize: None,
    }
}

/// The shapes a chaser of default size hands its straight-line first try.
const DEFAULT_STRAIGHT_FIRST: super::StraightFirst = super::StraightFirst {
    eye_height: crate::environment::DEFAULT_COLLISION_HEIGHT,
    target_height: crate::environment::DEFAULT_COLLISION_HEIGHT,
    collision_width: crate::environment::DEFAULT_COLLISION_WIDTH,
};

/// A chase leg whose gate opens takes the straight-line `PathFinder` first: across open plain it
/// reaches the goal (`PATHFIND_NORMAL`), so the leg is the two-point line, not the dense full route.
/// Into the ledge block the straight line stops at the wall (`PATHFIND_INCOMPLETE`), so the leg
/// falls back to the full route around it. The port always took the full route.
///
/// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `ChaseMovementGenerator::DispatchSplineToPosition` (`i_path->calculate(x, y, z, false, true)`,
/// then `if (!gen || (getPathType() & (PATHFIND_NOPATH | PATHFIND_INCOMPLETE)))
/// i_path->calculate(x, y, z)`)
#[tokio::test]
async fn a_chase_leg_tries_the_straight_line_before_the_full_route() {
    let mut fixture = terrain_map();
    let chaser = creature_at(&mut fixture, terrain::PLAIN);
    let map = fixture.map();
    let (here, dest) = (at(terrain::PLAIN), at(terrain::PLAIN_FAR));

    let full = chase_leg(map, chaser, here, dest, None);
    let first = chase_leg(map, chaser, here, dest, Some(DEFAULT_STRAIGHT_FIRST));
    let los = map.nav.as_ref().expect("terrain nav").los_view();
    let full =
        super::plan_leg(map.sim.resident_terrain(los), &full).expect("the full route launches");
    assert!(
        full.path.len() > 2,
        "the full route is dense: {:?}",
        full.path
    );
    let first =
        super::plan_leg(map.sim.resident_terrain(los), &first).expect("the straight line launches");
    assert_eq!(
        first.path,
        vec![here, dest],
        "the open plain is crossed straight"
    );
    assert!(first.normal, "the straight line reaches the goal");

    // Straight through the ledge block: the line stops at its west face, so the full route.
    let (here, dest) = (at((-40.0, -23.0, 0.0)), at((-8.0, -23.0, 0.0)));
    let full = chase_leg(map, chaser, here, dest, None);
    let first = chase_leg(map, chaser, here, dest, Some(DEFAULT_STRAIGHT_FIRST));
    let los = map.nav.as_ref().expect("terrain nav").los_view();
    let full =
        super::plan_leg(map.sim.resident_terrain(los), &full).expect("the full route launches");
    let first =
        super::plan_leg(map.sim.resident_terrain(los), &first).expect("the full route launches");
    assert_eq!(
        first.path, full.path,
        "a straight line into the wall falls back to the full route"
    );
    assert!(
        first.path.iter().any(|p| p.y < -30.0 || p.y > -16.0),
        "the full route goes around the block: {:?}",
        first.path
    );
}

/// The straight-line first try's map-thread gate: a destination within 200 yards (plus the
/// chaser's combat reach) and under 5 yards of height of the chaser, and neither the chaser nor
/// its target in water.
///
/// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `ChaseMovementGenerator::DispatchSplineToPosition` (:501)
#[tokio::test]
async fn a_chase_legs_straight_line_gate_reads_distance_height_and_water() {
    let mut fixture = terrain_map();
    let chaser = fixture.spawn_creature(|creature| {
        creature.health = 500;
        (
            creature.position.x,
            creature.position.y,
            creature.position.z,
        ) = terrain::PLAIN;
    });
    let victim = fixture.spawn_player(|player| {
        (player.position.x, player.position.y, player.position.z) = terrain::PLAIN_FAR;
    });
    let map = fixture.map();
    map.begin_attack(chaser, victim, tokio::time::Instant::now());
    let here = at(terrain::PLAIN);

    assert_eq!(
        map.chase_straight_first(chaser, here, at(terrain::PLAIN_FAR)),
        Some(DEFAULT_STRAIGHT_FIRST),
        "near, level and dry: the straight line is tried"
    );
    assert_eq!(
        map.chase_straight_first(chaser, here, at((-100.0, -23.0, 5.0))),
        None,
        "five yards of height: the full route"
    );
    assert!(
        map.chase_straight_first(chaser, here, at((-100.0, -23.0, 4.9)))
            .is_some(),
        "under five yards of height: the straight line"
    );
    assert_eq!(
        map.chase_straight_first(chaser, here, at((-70.0, 240.0, 0.0))),
        None,
        "263 yards away: the full route"
    );

    map.sim.height = flooded("chase-straight", Some(10.0));
    assert_eq!(
        map.chase_straight_first(chaser, here, at(terrain::PLAIN_FAR)),
        None,
        "a chaser in water: the full route"
    );
}

/// The straight-line try's line of sight is cast at each unit's own `GetCollisionHeight()`: its
/// native model's `CreatureModelData.CollisionHeight` times its object scale, and the unscaled
/// default only when the model has none. The port used the scaled default for every unit.
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::GetCollisionHeight` (:11951-11957) read by
/// classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `ChaseMovementGenerator::DispatchSplineToPosition` (`owner.IsWithinLOS(x, y, z +
/// i_target->GetCollisionHeight())`)
#[tokio::test]
async fn a_chase_legs_straight_line_sight_reads_each_units_model_collision_height() {
    /// A model 4.5 yards tall, like a giant's.
    const TALL_DISPLAY: u32 = 9001;
    /// A display whose model carries no collision height.
    const FLAT_DISPLAY: u32 = 9002;
    let mut fixture = TestMap::new()
        .with_terrain_navmesh(&[terrain::plain_and_hill()])
        .with_dbc(|dbc| {
            dbc.push_display_model(TALL_DISPLAY, 1.0, 1.0);
            if let Some(model) = dbc.creature_model_data.rows.last_mut() {
                model.collision_height = 4.5;
            }
            dbc.push_display_model(FLAT_DISPLAY, 1.0, 1.0);
        });
    let chaser = fixture.spawn_creature(|creature| {
        creature.health = 500;
        creature.display_id = TALL_DISPLAY;
        creature.scale = 2.0;
        (
            creature.position.x,
            creature.position.y,
            creature.position.z,
        ) = terrain::PLAIN;
    });
    let victim = fixture.spawn_creature(|creature| {
        creature.health = 500;
        creature.display_id = FLAT_DISPLAY;
        creature.scale = 2.0;
        (
            creature.position.x,
            creature.position.y,
            creature.position.z,
        ) = terrain::PLAIN_FAR;
    });
    let map = fixture.map();
    map.begin_attack(chaser, victim, tokio::time::Instant::now());

    let first = map
        .chase_straight_first(chaser, at(terrain::PLAIN), at(terrain::PLAIN_FAR))
        .expect("near, level and dry: the straight line is tried");
    assert!(
        (first.eye_height - 9.0).abs() < 1e-4,
        "the chaser's eye is its model's 4.5 yards at scale 2: {first:?}"
    );
    assert!(
        (first.target_height - crate::environment::DEFAULT_COLLISION_HEIGHT).abs() < 1e-4,
        "a model with no height falls back to the unscaled default: {first:?}"
    );
}

/// Turns `PathFinder.NormalizeZ` on for `map`.
fn normalize_z_on(map: &mut super::MapState) {
    let mut config = (*map.sim.config).clone();
    config.path_finder.normalize_z = true;
    map.sim.config = std::sync::Arc::new(config);
}

/// With `PathFinder.NormalizeZ` on, a chase's straight line whose re-grounded path steps more than
/// a yard is abandoned for the full route: straight up the 5.7-yard ramp the chaser would otherwise
/// take the two-point line. Off (upstream's default), the straight line stands.
///
/// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `ChaseMovementGenerator::DispatchSplineToPosition` (:507-517, `if
/// (sWorld.getConfig(CONFIG_BOOL_PATH_FIND_NORMALIZE_Z) ...) gen = false;`)
#[tokio::test]
async fn normalize_z_abandons_a_chases_straight_line_that_steps_over_a_yard() {
    let mut fixture = terrain_map();
    let chaser = creature_at(&mut fixture, (-95.0, -65.0, 0.0));
    let map = fixture.map();
    let rise = terrain::hill_top().2;
    let (here, dest) = (at((-95.0, -65.0, 0.0)), at((-82.0, -65.0, rise)));

    let off = chase_leg(map, chaser, here, dest, Some(DEFAULT_STRAIGHT_FIRST));
    let los = map.nav.as_ref().expect("terrain nav").los_view();
    let off = super::plan_leg(map.sim.resident_terrain(los), &off).expect("the leg launches");
    assert_eq!(
        off.path,
        vec![here, dest],
        "NormalizeZ off: the chaser takes the straight line up the ramp"
    );

    normalize_z_on(map);
    let shape = map.normalize_shape(chaser);
    assert!(
        shape.is_some(),
        "the option hands the leg its mover's shape"
    );
    let mut full = chase_leg(map, chaser, here, dest, None);
    full.normalize = shape;
    let mut first = chase_leg(map, chaser, here, dest, Some(DEFAULT_STRAIGHT_FIRST));
    first.normalize = shape;
    let los = map.nav.as_ref().expect("terrain nav").los_view();
    let full = super::plan_leg(map.sim.resident_terrain(los), &full).expect("the leg launches");
    let first = super::plan_leg(map.sim.resident_terrain(los), &first).expect("the leg launches");
    assert!(
        full.path.len() > 2,
        "the full route is dense: {:?}",
        full.path
    );
    assert_eq!(
        first.path, full.path,
        "NormalizeZ on: the 5.7-yard step sends the chase down the full route"
    );
}

/// With `PathFinder.NormalizeZ` on, every point of a leg's path is re-grounded to where its mover
/// may stand: a walker's straight shortcut to a point three yards up in the air ends on the ground.
///
/// upstream: classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::BuildShortcut` →
/// `PathFinder::NormalizePath` (:988-1002)
#[tokio::test]
async fn normalize_z_regrounds_a_legs_path() {
    let mut fixture = terrain_map();
    let walker = creature_at(&mut fixture, terrain::PLAIN);
    let map = fixture.map();
    map.sim.height = flooded("normalize-leg", None);
    normalize_z_on(map);
    let (here, dest) = (at(terrain::PLAIN), at((-100.0, -23.0, 3.0)));
    let mut leg = chase_leg(map, walker, here, dest, None);
    leg.ignore_mmap = true;
    leg.normalize = map.normalize_shape(walker);
    let los = map.nav.as_ref().expect("terrain nav").los_view();
    let plan = super::plan_leg(map.sim.resident_terrain(los), &leg).expect("the leg launches");
    let end = plan.path.last().expect("a leg has an end");
    assert!(
        end.z.abs() < 1e-3,
        "the end is on the ground: {:?}",
        plan.path
    );
}

/// A script's point move re-grounds its path the same way when `PathFinder.NormalizeZ` is on, and
/// keeps the requested height when it is off (upstream's default).
///
/// upstream: classic/src/game/Movement/MoveSplineInit.h `MoveSplineInit::MoveTo` (`PathFinder
/// path(&unit)`) → classic/src/game/MotionGenerators/PathFinder.cpp `PathFinder::NormalizePath`
#[tokio::test]
async fn normalize_z_regrounds_a_point_moves_path() {
    let mut fixture = TestMap::new();
    let walker = creature_at(&mut fixture, (-20.0, -20.0, 0.0));
    let map = fixture.map();
    map.sim.height = flooded("normalize-point", None);
    let from = map
        .sim
        .map
        .get(walker)
        .map(crate::entities::Entity::position)
        .expect("the walker is on the map");
    let dest = at((-30.0, -20.0, 4.0));
    let off = map.point_move_path(walker, &from, dest);
    assert!(
        off.last().is_some_and(|end| (end.z - 4.0).abs() < 1e-3),
        "NormalizeZ off: the requested height: {off:?}"
    );
    normalize_z_on(map);
    let on = map.point_move_path(walker, &from, dest);
    assert!(
        on.last().is_some_and(|end| end.z.abs() < 1e-3),
        "NormalizeZ on: on the ground: {on:?}"
    );
}

/// A swimmer in water ten yards deep may hold a depth of five yards: `Unit::UpdateAllowedPositionZ`
/// keeps it between the bed and the surface less its height. A game object is only ever put on
/// the ground (`WorldObject::UpdateAllowedPositionZ`).
///
/// upstream: classic/src/game/Entities/Unit.cpp `Unit::UpdateAllowedPositionZ` (:11835) over
/// classic/src/game/Entities/Object.cpp `WorldObject::UpdateAllowedPositionZ` (:1634)
#[tokio::test]
async fn update_allowed_position_z_dispatches_on_what_it_is_called_on() {
    let mut fixture = TestMap::new();
    let swimmer = creature_at(&mut fixture, (-20.0, -20.0, 5.0));
    let object = fixture.spawn_gameobject(|object| {
        (object.position.x, object.position.y, object.position.z) = (-20.0, -20.0, 5.0);
    });
    let map = fixture.map();
    map.sim.height = flooded("allowed-z-dispatch", Some(10.0));
    assert!(
        (map.object_allowed_position_z(swimmer, -22.0, -20.0, 5.0) - 5.0).abs() < 1e-4,
        "a swimmer keeps its depth"
    );
    let ceiling = 10.0 - crate::environment::DEFAULT_COLLISION_HEIGHT;
    assert!(
        (map.object_allowed_position_z(swimmer, -22.0, -20.0, 12.0) - ceiling).abs() < 1e-4,
        "and is held under the surface by its height"
    );
    assert!(
        map.object_allowed_position_z(object, -22.0, -20.0, 5.0)
            .abs()
            < 1e-4,
        "a game object is put on the bed"
    );
}

/// A swimming wander follower's formation slot keeps the depth its leader swims at: each point the
/// slot path pushes is the follower's own `UpdateAllowedPositionZ` (and so is the slot
/// `MovePositionToFirstCollision` projects), not the bare ground height that dropped the follower
/// onto the lake bed under its swimming leader.
///
/// upstream: classic/src/game/MotionGenerators/TargetedMovementGenerator.cpp
/// `FormationMovementGenerator::BuildPath` (:1321-1326, `owner.UpdateAllowedPositionZ`) and
/// classic/src/game/Entities/Object.cpp `WorldObject::MovePositionToFirstCollision` (:1679-1725)
#[tokio::test]
async fn a_swimming_formation_follower_keeps_its_leaders_depth() {
    let mut fixture = TestMap::new();
    let follower = creature_at(&mut fixture, (-20.0, -22.0, 5.0));
    let map = fixture.map();
    map.sim.height = flooded("formation-swim", Some(10.0));
    let mut slot = super::wander_state::WanderSlot {
        follower,
        angle: std::f32::consts::FRAC_PI_2,
        dist: 2.0,
        last_angle: 0.0,
    };
    let leader_path = [at((-20.0, -20.0, 5.0)), at((-40.0, -20.0, 5.0))];
    let from = map
        .sim
        .map
        .get(follower)
        .map(crate::entities::Entity::position)
        .expect("the follower is on the map");
    let (path, _) = map
        .formation_slot_path(&mut slot, from, &leader_path, 3.0, (false, false))
        .expect("the follower keeps up with its leader");
    assert!(path.len() > 1, "a slot path: {path:?}");
    assert!(
        path.iter().all(|point| (point.z - 5.0).abs() < 1e-3),
        "every point at the leader's depth: {path:?}"
    );
}

/// A near point found for a swimming searcher keeps the anchor's depth: the candidate is snapped by
/// the searcher's own `UpdateAllowedPositionZ`. Without a searcher it is put on the ground.
///
/// upstream: classic/src/game/Entities/Object.cpp `WorldObject::GetNearPointAt` (:2306,
/// `searcher->UpdateAllowedPositionZ(x, y, z, GetMap())` / `UpdateGroundPositionZ`)
#[tokio::test]
async fn a_near_point_for_a_swimming_searcher_keeps_its_depth() {
    let mut fixture = TestMap::new();
    let anchor = creature_at(&mut fixture, (-20.0, -20.0, 5.0));
    let swimmer = creature_at(&mut fixture, (-25.0, -20.0, 5.0));
    let map = fixture.map();
    map.sim.height = flooded("near-point-swim", Some(10.0));
    let at_anchor = map
        .sim
        .map
        .get(anchor)
        .map(crate::entities::Entity::position)
        .expect("the anchor is on the map");
    let (_, _, z) = map.near_point(anchor, Some(swimmer), 0.5, 2.0, 0.0, &at_anchor);
    assert!((z - 5.0).abs() < 1e-3, "the swimmer's depth: {z}");
    let (_, _, z) = map.near_point(anchor, None, 0.5, 2.0, 0.0, &at_anchor);
    assert!(
        (z - 0.05).abs() < 1e-3,
        "no searcher: on the bed, `+ 0.05`: {z}"
    );
}
