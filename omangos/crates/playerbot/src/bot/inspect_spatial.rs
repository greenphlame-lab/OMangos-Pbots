//! The spatial section of a bot-brain snapshot — what the live 3D overlay draws (design D32 "See
//! why": targets, paths, leash and formation slots). Own tooling, not a port.
//!
//! ## The spatial lease
//!
//! Almost everything here is a live map read (other units' positions, the in-flight spline, the
//! travel route, the hostiles around the bot), and a snapshot runs *between* ticks with the map
//! unbound — so, like the vitals, it is captured during the tick. Unlike the vitals it is not free
//! (a nearby-hostile scan, a spline walk, a few allocations), and nothing needs it unless someone is
//! looking. So it is captured only while a **lease** is held: every snapshot that asks for
//! [`BotSections::SPATIAL`](world_core::inspect::BotSections::SPATIAL) renews the lease for the next
//! [`SPATIAL_LEASE_TICKS`] ticks; each captured tick spends one; when it runs out the cached view is
//! dropped and capture stops. A poller (the nav-viewer's live mode) or a streaming subscriber keeps
//! it alive simply by asking. The snapshot that starts a lease answers with `captured == false`
//! (nothing has been captured yet); the next tick fills it in.

use core::sync::atomic::{AtomicU32, Ordering};

use playerbot_world::{BotPosition, MoveClass, MoveGoal, MoveRequest, World};
use world_core::inspect::{
    Point3, SpatialHostile, SpatialLeash, SpatialMoveGoal, SpatialPull, SpatialTravel, SpatialUnit,
    SpatialView,
};

use crate::bot::state::BotState;
use crate::engine::blackboard::Key;

/// How many bot ticks one spatial request keeps capture on (~5 s at the 200 ms bot cadence).
pub const SPATIAL_LEASE_TICKS: u32 = 25;
/// How far around the bot hostile units are listed, yards.
pub const HOSTILE_RANGE: f32 = 40.0;
/// At most this many hostiles (nearest first) are listed.
pub const MAX_HOSTILES: usize = 24;

/// The spatial capture state carried in the bot's inspection cache.
#[derive(Debug, Default)]
pub struct SpatialCapture {
    /// Ticks of capture left. Renewed from the `&self` snapshot path, hence atomic.
    lease: AtomicU32,
    /// The view captured on the last leased tick (`None` before the first one / after expiry).
    pub last: Option<SpatialView>,
}

impl Clone for SpatialCapture {
    fn clone(&self) -> Self {
        Self {
            lease: AtomicU32::new(self.lease.load(Ordering::Relaxed)),
            last: self.last.clone(),
        }
    }
}

impl SpatialCapture {
    /// Renew the lease (a spatial snapshot was asked for).
    pub fn renew(&self) {
        self.lease.store(SPATIAL_LEASE_TICKS, Ordering::Relaxed);
    }

    /// Spend one tick of the lease; `false` when none is left (capture is off).
    fn take_tick(&self) -> bool {
        self.lease
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(1)
            })
            .is_ok()
    }
}

/// Capture this tick's spatial view if a lease is held, else drop any stale one. Must be called
/// inside the bound-map window of a tick (it reads the live map through the bot's `World`).
pub fn capture<W: World + 'static>(bot: &mut BotState<W>) {
    if !bot.inspect.spatial.take_tick() {
        bot.inspect.spatial.last = None;
        return;
    }
    let view = build(bot);
    bot.inspect.spatial.last = Some(view);
}

/// The snapshot's spatial section: renews the lease and returns the last captured view, or an
/// uncaptured one carrying only the cached position when nothing has been captured yet.
#[must_use]
pub fn view<W: World + 'static>(bot: &BotState<W>) -> SpatialView {
    bot.inspect.spatial.renew();
    bot.inspect
        .spatial
        .last
        .clone()
        .unwrap_or_else(|| SpatialView {
            captured: false,
            map_id: 0,
            position: Point3 {
                x: bot.inspect.x,
                y: bot.inspect.y,
                z: bot.inspect.z,
            },
            orientation: 0.0,
            target: None,
            master: None,
            focus: None,
            pull: None,
            move_goal: None,
            path: Vec::new(),
            travel: None,
            leash: None,
            formation_slot: None,
            flee_dest: None,
            hold_spot: None,
            hostiles: Vec::new(),
        })
}

fn point(pos: BotPosition) -> Point3 {
    Point3 {
        x: pos.x,
        y: pos.y,
        z: pos.z,
    }
}

/// `target`'s live position, as a [`SpatialUnit`] (`None` for the empty handle).
fn unit<W: World + 'static>(bot: &BotState<W>, guid: u64) -> Option<SpatialUnit> {
    (guid != 0).then(|| SpatialUnit {
        guid,
        pos: point(bot.interface.unit_position(guid)),
    })
}

/// The heel point of a follow/chase goal: `dist` yards out at `angle` off the target's facing —
/// the same placement the core's follow generator steers to (`heel_point` in `motion_master`).
fn heel(target: BotPosition, dist: f32, angle: f32) -> Point3 {
    let a = target.o + angle;
    Point3 {
        x: dist.mul_add(a.cos(), target.x),
        y: dist.mul_add(a.sin(), target.y),
        z: target.z,
    }
}

fn goal_view<W: World + 'static>(bot: &BotState<W>, request: MoveRequest) -> SpatialMoveGoal {
    let class = format!("{:?}", request.class);
    let point_goal = |kind: &str, x: f32, y: f32, z: f32, map: u32| SpatialMoveGoal {
        class: class.clone(),
        kind: kind.to_string(),
        point: Some(Point3 { x, y, z }),
        target: 0,
        dist: 0.0,
        angle: 0.0,
        map,
    };
    match request.goal {
        MoveGoal::MoveTo { x, y, z } => point_goal("MoveTo", x, y, z, 0),
        MoveGoal::MoveAvoiding { x, y, z, .. } => point_goal("MoveAvoiding", x, y, z, 0),
        MoveGoal::Travel { map, x, y, z } => point_goal("Travel", x, y, z, map),
        MoveGoal::Follow {
            target,
            dist,
            angle,
        }
        | MoveGoal::Chase {
            target,
            dist,
            angle,
        } => SpatialMoveGoal {
            class: class.clone(),
            kind: if matches!(request.goal, MoveGoal::Follow { .. }) {
                "Follow"
            } else {
                "Chase"
            }
            .to_string(),
            point: (target != 0).then(|| heel(bot.interface.unit_position(target), dist, angle)),
            target,
            dist,
            angle,
            map: 0,
        },
        MoveGoal::Stop => SpatialMoveGoal {
            class,
            kind: "Stop".to_string(),
            point: None,
            target: 0,
            dist: 0.0,
            angle: 0.0,
            map: 0,
        },
    }
}

fn hostiles<W: World + 'static>(bot: &BotState<W>, me: BotPosition) -> Vec<SpatialHostile> {
    let units = bot.interface.get_nearby_units(HOSTILE_RANGE, true);
    let mut out: Vec<(f32, SpatialHostile)> = units
        .as_slice()
        .iter()
        .filter(|&&guid| guid != 0 && guid != bot.handle)
        .map(|&guid| {
            let pos = bot.interface.unit_position(guid);
            let dist_sq = (pos.x - me.x).powi(2) + (pos.y - me.y).powi(2);
            (
                dist_sq,
                SpatialHostile {
                    guid,
                    pos: point(pos),
                    threat: bot.interface.get_unit_threat(guid, bot.handle),
                    targets_me: bot.interface.unit_current_target(guid) == bot.handle,
                    in_combat: bot.interface.unit_in_combat(guid),
                },
            )
        })
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.truncate(MAX_HOSTILES);
    out.into_iter().map(|(_, hostile)| hostile).collect()
}

/// The combat leash around `master`, as `Bt::CombatLeash` applies it: `max_combat_range` out, a
/// returning bot stops inside half of it. A master on another map is the travel executor's job,
/// not the leash's, so no leash is drawn then.
fn leash_view<W: World + 'static>(
    bot: &BotState<W>,
    master: SpatialUnit,
    me: BotPosition,
) -> Option<SpatialLeash> {
    let master_here = bot
        .interface
        .master_location()
        .is_none_or(|(map, _)| map == me.map_id);
    master_here.then(|| {
        let radius = bot.settings.max_combat_range;
        SpatialLeash {
            center: master.pos,
            radius,
            return_radius: radius * 0.5,
            returning: bot
                .blackboard
                .get_bool(Key::LeashReturning)
                .unwrap_or(false),
        }
    })
}

/// Build the full view from live reads. `&mut` only for the movement arbiter accessor.
fn build<W: World + 'static>(bot: &mut BotState<W>) -> SpatialView {
    let committed = bot
        .interface
        .movement_arbiter()
        .and_then(|arbiter| arbiter.committed());
    let bot = &*bot;
    let me = bot.self_pos();

    let master_guid = bot.master_guid.filter(|&m| m != 0 && m != bot.handle);
    let master = master_guid.and_then(|guid| unit(bot, guid));
    let leash = master.and_then(|m| leash_view(bot, m, me));

    let focus = bot
        .group_state
        .as_ref()
        .and_then(|handle| {
            handle
                .state()
                .try_read()
                .and_then(|state| state.coordination.main_assist_target)
        })
        .and_then(|guid| unit(bot, guid));

    let pull = bot.blackboard.pull.as_ref().map(|pull| SpatialPull {
        target: SpatialUnit {
            guid: pull.target,
            pos: point(bot.interface.unit_position(pull.target)),
        },
        return_pos: pull.position.map(Point3::from_tuple),
        return_after: pull.return_after,
        phase: format!("{:?}", pull.phase),
    });

    let formation_slot = committed.and_then(|request| match request.goal {
        MoveGoal::Follow {
            target,
            dist,
            angle,
        } if target != 0 => Some(heel(bot.interface.unit_position(target), dist, angle)),
        _ => None,
    });
    let flee_dest = committed
        .filter(|request| request.class == MoveClass::Flee)
        .and_then(|_| bot.blackboard.get_vec3(Key::LastSafePosition))
        .map(Point3::from_tuple);
    let hold_spot = bot
        .settings
        .coordinator
        .hold_behind
        .filter(|hold| hold.anchor != 0 && hold.anchor != bot.handle)
        .map(|hold| {
            let anchor = bot.interface.unit_position(hold.anchor);
            let distance = crate::config::get().dungeon.hold_distance;
            let (x, y) = crate::bot::coordination::hold_spot(
                anchor.x,
                anchor.y,
                hold.facing_or(anchor.o),
                distance,
                hold.index,
            );
            Point3 { x, y, z: anchor.z }
        });

    let travel = bot.interface.travel_route().map(|route| SpatialTravel {
        dest_map: route.dest_map,
        dest: Point3::from_tuple(route.dest),
        waypoints: route
            .waypoints
            .into_iter()
            .map(Point3::from_tuple)
            .collect(),
        leg: u32::try_from(route.leg).unwrap_or(u32::MAX),
    });

    SpatialView {
        captured: true,
        map_id: me.map_id,
        position: point(me),
        orientation: me.o,
        target: unit(bot, bot.self_current_target()),
        master,
        focus,
        pull,
        move_goal: committed.map(|request| goal_view(bot, request)),
        path: bot
            .interface
            .unit_move_path(bot.handle)
            .into_iter()
            .map(Point3::from_tuple)
            .collect(),
        travel,
        leash,
        formation_slot,
        flee_dest,
        hold_spot,
        hostiles: hostiles(bot, me),
    }
}

#[cfg(test)]
mod tests {
    use core::f32::consts::FRAC_PI_2;

    use playerbot_world::{
        BotPosition, BotThreatEntry, BotTravelRoute, MockUnit, MockWorld, MoveClass, MoveGoal,
        World,
    };
    use world_core::inspect::{BotSections, Point3};

    use super::SPATIAL_LEASE_TICKS;
    use crate::bot::coordination::HoldBehind;
    use crate::bot::init::create_bot;
    use crate::bot::state::{BotState, PlayerClass, PlayerSpec};
    use crate::combat::pull::PullState;
    use crate::engine::blackboard::{Key, Value};

    const ME: u64 = 1;
    const TARGET: u64 = 0x10;
    const MASTER: u64 = 0x20;
    const PULLED: u64 = 0x30;
    const TANK: u64 = 0x40;

    fn at(x: f32, y: f32, z: f32, o: f32) -> MockUnit {
        MockUnit {
            pos: BotPosition {
                x,
                y,
                z,
                o,
                map_id: 0,
            },
            is_alive: true,
            ..MockUnit::default()
        }
    }

    fn bot() -> Box<BotState<MockWorld>> {
        let mut bot = create_bot(
            ME,
            MockWorld::default(),
            PlayerClass::Warrior,
            PlayerSpec::WarriorProtection,
        );
        bot.interface.with_state(|s| {
            s.world_snap.self_ = at(1.0, 2.0, 3.0, 0.5);
            s.units.insert(TARGET, at(10.0, 0.0, 0.0, 0.0));
            s.units.insert(MASTER, at(0.0, 20.0, 0.0, FRAC_PI_2));
            let mut pulled = at(30.0, 30.0, 1.0, 0.0);
            pulled.current_target = ME;
            pulled.in_combat = true;
            s.units.insert(PULLED, pulled);
            s.units.insert(TANK, at(50.0, 0.0, 2.0, 0.0));
            s.nearby_hostile = vec![PULLED, TARGET];
            s.threat.insert(
                PULLED,
                vec![BotThreatEntry {
                    unit: ME,
                    threat: 120.0,
                    is_online: true,
                    is_taunted: false,
                }],
            );
        });
        bot.interface.set_self_target(TARGET);
        bot
    }

    /// Commit `goal` at `class` through the arbiter, as a tick's movement flush would. Each commit
    /// lands well past the previous one's dwell window, so a weaker class can replace it.
    fn commit(bot: &mut BotState<MockWorld>, class: MoveClass, goal: MoveGoal) {
        let arbiter = bot
            .interface
            .movement_arbiter()
            .expect("the mock arbitrates");
        arbiter.begin(arbiter.applied_count() * 10_000);
        arbiter.set_class(class);
        assert!(arbiter.request(goal));
        assert_eq!(arbiter.finish(false), Some(goal));
        arbiter.end_apply();
    }

    /// Ask for the section (starting the lease), run one tick's capture, then ask again.
    fn captured(bot: &mut BotState<MockWorld>) -> world_core::inspect::SpatialView {
        let first = crate::bot::inspect::snapshot(bot, BotSections::SPATIAL)
            .spatial
            .expect("spatial requested");
        assert!(!first.captured, "nothing is captured before a leased tick");
        crate::bot::inspect::refresh_cache(bot);
        crate::bot::inspect::snapshot(bot, BotSections::SPATIAL)
            .spatial
            .expect("spatial requested")
    }

    #[test]
    fn the_spatial_view_carries_target_master_leash_pull_and_formation_slot() {
        let mut bot = bot();
        bot.master_guid = Some(MASTER);
        bot.settings.max_combat_range = 30.0;
        bot.blackboard.pull = Some(PullState::new(PULLED, true, (5.0, 6.0, 7.0), 0));
        commit(
            &mut bot,
            MoveClass::Follow,
            MoveGoal::Follow {
                target: MASTER,
                dist: 3.0,
                angle: FRAC_PI_2,
            },
        );

        let view = captured(&mut bot);
        assert!(view.captured);
        assert_eq!(view.position, Point3::from_tuple((1.0, 2.0, 3.0)));
        assert!((view.orientation - 0.5).abs() < 1e-6);

        let target = view.target.expect("the bot has a target");
        assert_eq!(target.guid, TARGET);
        assert_eq!(target.pos, Point3::from_tuple((10.0, 0.0, 0.0)));

        let master = view.master.expect("the bot has a master");
        assert_eq!(master.guid, MASTER);
        let leash = view.leash.expect("a mastered bot is leashed");
        assert_eq!(leash.center, Point3::from_tuple((0.0, 20.0, 0.0)));
        assert!((leash.radius - 30.0).abs() < 1e-6);
        assert!((leash.return_radius - 15.0).abs() < 1e-6);
        assert!(!leash.returning);

        let pull = view.pull.expect("a pull is active");
        assert_eq!(pull.target.guid, PULLED);
        assert_eq!(pull.target.pos, Point3::from_tuple((30.0, 30.0, 1.0)));
        assert_eq!(pull.return_pos, Some(Point3::from_tuple((5.0, 6.0, 7.0))));
        assert!(pull.return_after);

        // The heel point: 3 yd out at 90 degrees off the master's facing (90 degrees) = -x.
        let slot = view.formation_slot.expect("a follow goal has a slot");
        assert!((slot.x + 3.0).abs() < 1e-4, "{slot:?}");
        assert!((slot.y - 20.0).abs() < 1e-4, "{slot:?}");
        let goal = view.move_goal.expect("a goal is committed");
        assert_eq!(goal.class, "Follow");
        assert_eq!(goal.kind, "Follow");
        assert_eq!(goal.target, MASTER);
        assert_eq!(goal.point, Some(slot));

        // Hostiles are nearest first, with the aggro hint and the bot's threat.
        let hostile_guids: Vec<u64> = view.hostiles.iter().map(|h| h.guid).collect();
        assert_eq!(hostile_guids, vec![TARGET, PULLED]);
        let pulled = view.hostiles.get(1).copied().expect("two hostiles");
        assert!(pulled.targets_me && pulled.in_combat);
        assert!((pulled.threat - 120.0).abs() < 1e-6);
        assert!(!view.hostiles.first().expect("two hostiles").targets_me);

        assert_eq!(view.flee_dest, None, "not fleeing");
        assert_eq!(view.hold_spot, None, "no coordinator hold");
        assert!(view.path.is_empty() && view.travel.is_none());
    }

    #[test]
    fn a_returning_leash_and_a_master_on_another_map() {
        let mut bot = bot();
        bot.master_guid = Some(MASTER);
        bot.blackboard.set(Key::LeashReturning, Value::Bool(true));
        assert!(captured(&mut bot).leash.expect("leashed").returning);

        bot.interface.with_state(|s| {
            s.master_location = Some((
                1,
                BotPosition {
                    map_id: 1,
                    ..BotPosition::default()
                },
            ));
        });
        crate::bot::inspect::refresh_cache(&mut bot);
        let view = crate::bot::inspect::snapshot(&bot, BotSections::SPATIAL)
            .spatial
            .expect("spatial requested");
        assert!(view.master.is_some());
        assert!(view.leash.is_none(), "no leash toward another map");
    }

    #[test]
    fn flee_hold_path_and_travel_are_projected() {
        let mut bot = bot();
        bot.blackboard
            .set(Key::LastSafePosition, Value::Vec3(-5.0, -6.0, 0.0));
        bot.settings.coordinator.hold_behind = Some(HoldBehind {
            anchor: TANK,
            index: 0,
            facing: None,
        });
        bot.interface.with_state(|s| {
            s.move_paths
                .insert(ME, vec![(1.0, 2.0, 3.0), (-5.0, -6.0, 0.0)]);
            s.travel_route = Some(BotTravelRoute {
                dest_map: 1,
                dest: (100.0, 0.0, 0.0),
                waypoints: vec![(50.0, 0.0, 0.0), (100.0, 0.0, 0.0)],
                leg: 1,
            });
        });
        commit(
            &mut bot,
            MoveClass::Flee,
            MoveGoal::MoveTo {
                x: -5.0,
                y: -6.0,
                z: 0.0,
            },
        );

        let view = captured(&mut bot);
        assert_eq!(view.flee_dest, Some(Point3::from_tuple((-5.0, -6.0, 0.0))));
        let goal = view.move_goal.expect("committed");
        assert_eq!(
            (goal.class.as_str(), goal.kind.as_str()),
            ("Flee", "MoveTo")
        );
        assert_eq!(view.formation_slot, None, "a point goal has no slot");
        // Straight back from the tank (facing 0 → behind is -x) by the configured hold distance.
        let hold = view.hold_spot.expect("held behind the tank");
        let distance = crate::config::get().dungeon.hold_distance;
        assert!((hold.x - (50.0 - distance)).abs() < 1e-3, "{hold:?}");
        assert!(hold.y.abs() < 1e-3 && (hold.z - 2.0).abs() < 1e-6);
        assert_eq!(view.path.len(), 2);
        let travel = view.travel.expect("a travel job");
        assert_eq!(travel.dest_map, 1);
        assert_eq!(travel.leg, 1);
        assert_eq!(travel.waypoints.len(), 2);

        // A stale flee point is not drawn once the winning goal is no longer a flee.
        commit(
            &mut bot,
            MoveClass::Combat,
            MoveGoal::Chase {
                target: TARGET,
                dist: 2.0,
                angle: 0.0,
            },
        );
        crate::bot::inspect::refresh_cache(&mut bot);
        let view = crate::bot::inspect::snapshot(&bot, BotSections::SPATIAL)
            .spatial
            .expect("spatial requested");
        assert_eq!(view.flee_dest, None);
        assert_eq!(view.move_goal.expect("committed").kind, "Chase");
    }

    #[test]
    fn capture_runs_only_under_a_lease_and_lapses() {
        let mut bot = bot();
        // Never asked: ticks capture nothing, and a snapshot without the bit carries no section.
        crate::bot::inspect::refresh_cache(&mut bot);
        assert!(bot.inspect.spatial.last.is_none());
        assert!(
            crate::bot::inspect::snapshot(&bot, BotSections::CORE)
                .spatial
                .is_none()
        );
        crate::bot::inspect::refresh_cache(&mut bot);
        assert!(
            bot.inspect.spatial.last.is_none(),
            "a snapshot without SPATIAL starts no lease"
        );

        // One request keeps capture on for exactly the lease, then it lapses and the view drops.
        let _ = crate::bot::inspect::snapshot(&bot, BotSections::SPATIAL);
        for tick in 0..SPATIAL_LEASE_TICKS {
            crate::bot::inspect::refresh_cache(&mut bot);
            assert!(bot.inspect.spatial.last.is_some(), "tick {tick} is leased");
        }
        crate::bot::inspect::refresh_cache(&mut bot);
        assert!(bot.inspect.spatial.last.is_none(), "the lease lapsed");
    }
}
