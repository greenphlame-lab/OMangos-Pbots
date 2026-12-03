//! Leave town (design D24 "arrive & leave", coordinated with the population model D22).
//!
//! After `leave_after_errands_min ..= leave_after_errands_max` errands in a town (rolled per visit)
//! a free bot leaves the way a player does: it says goodbye now and then, then either walks to the
//! flight master and takes a flight to a friendly capital on its continent
//! (`leave_by_flight_pct`), or mounts up and rides out, leg after leg, away from the humans. The
//! moment no human can see it any more (farther than [`HUMAN_RENDER_KEEPOUT`] from all of them,
//! or in the air) it is [`departures::mark`]ed: the population model then logs it out where nobody
//! sees (and a fresh face logs in for the human in its place, arriving the same way — mounted,
//! riding to its first errand). A bot nobody logs out (`[playerbots.population]` off) gives up
//! after `departed_linger_secs` and goes on with its life where it is; so does one whose departure
//! takes longer than [`DEPARTURE_TIMEOUT_MS`].
//!
//! A free-time behaviour above `travel`, so nothing re-routes a leaving bot; self-fails (and is
//! transparent) when the bot is not leaving and has not done its errands yet.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::login::population::HUMAN_RENDER_KEEPOUT;
use crate::town_life::{DEPARTURE_TIMEOUT_MS, Departure, Draws, departures, low_guid};
use playerbot_world::World;

/// The `rpg_depart` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "rpg_depart",
        // Above travel (300); below the quest hub (350), which only runs for a QuestHub bot.
        placements: &[(Tree::FreeTime, 340)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "LeaveTown",
                handler: tick_leave_town,
                display_text: Some("leaving town"),
            }))
            .when(Bt::InCombat.not())
            .when(Bt::InInstance.not())
        },
    }
}

/// The flight master must be at most this far (yards) for a bot to fly out.
const FLIGHT_MASTER_REACH: f32 = 150.0;
/// Close enough (yards) to the flight master to talk to it.
const FLIGHT_MASTER_TALK: f32 = 5.0;
/// A flight goes to a capital at least this far (yards) away.
const FLIGHT_MIN_DISTANCE: f32 = 800.0;
/// A leg ends this close (yards) to its point.
const LEG_ARRIVED: f32 = 4.0;
/// A leg must take the bot at least this far (yards) from where it stands.
const LEG_MIN: f32 = 40.0;
/// How many candidate points a leg is chosen from.
const LEG_SAMPLES: usize = 5;
/// After this many legs a bot still in sight stops trying (and goes back to town life).
const MAX_LEGS: u8 = 8;
/// A bot this close (yards) to a human says goodbye out loud when it leaves (sometimes).
const GOODBYE_RANGE: f32 = 40.0;

/// The friendly capitals a leaving bot flies to, by team (`0` Alliance, `1` Horde): names in
/// [`crate::data::named_locations`].
const FLIGHT_DESTINATIONS: [&[&str]; 2] = [
    &["stormwind", "ironforge", "darnassus"],
    &["orgrimmar", "thunderbluff", "undercity"],
];

/// Ground distance.
fn ground(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// The humans on the bot's map, `(x, y)`.
fn humans_here<W: World + 'static>(ctx: &TickContext<'_, W>) -> Vec<(f32, f32)> {
    let map = ctx.self_pos().map_id;
    crate::human_presence::on_map(map)
        .into_iter()
        .map(|(x, y, _)| (x, y))
        .collect()
}

/// The distance from `p` to the nearest of `humans` (infinite with none).
fn nearest_human(p: (f32, f32), humans: &[(f32, f32)]) -> f32 {
    humans
        .iter()
        .map(|&h| ground(p, h))
        .fold(f32::INFINITY, f32::min)
}

/// A capital of the bot's side on its map, far enough to fly to, chosen by `draw`.
fn flight_destination<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    draw: u64,
) -> Option<(u32, f32, f32, f32)> {
    let pos = ctx.self_pos();
    let team = usize::from(ctx.self_team().min(1));
    let names = FLIGHT_DESTINATIONS.get(team)?;
    let options: Vec<_> = names
        .iter()
        .filter_map(|n| crate::data::named_locations::lookup(n))
        .filter(|l| {
            l.map == pos.map_id && ground((l.x, l.y), (pos.x, pos.y)) >= FLIGHT_MIN_DISTANCE
        })
        .collect();
    let pick = options.get(crate::num::usize_from_u64(draw) % options.len().max(1))?;
    Some((pick.map, pick.x, pick.y, pick.z))
}

/// The next ride-out leg: of a few walkable points within `ride_out_distance`, the one farthest
/// from every human (and at least [`LEG_MIN`] from the bot).
fn next_leg<W: World + 'static>(
    ctx: &TickContext<'_, W>,
    humans: &[(f32, f32)],
) -> Option<(f32, f32, f32)> {
    let range = crate::config::get()
        .town_life
        .ride_out_distance
        .max(LEG_MIN * 2.0);
    let me = ctx.self_pos();
    (0..LEG_SAMPLES)
        .filter_map(|_| ctx.interface.get_random_point_nearby(range))
        .filter(|p| ground((p.x, p.y), (me.x, me.y)) >= LEG_MIN)
        .max_by(|a, b| {
            nearest_human((a.x, a.y), humans).total_cmp(&nearest_human((b.x, b.y), humans))
        })
        .map(|p| (p.x, p.y, p.z))
}

/// Start, drive or finish leaving town. See the module docs.
fn tick_leave_town<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    // Town departure (`Departure::Gone` waiting for the population planner to log the bot out)
    // only makes sense when `[playerbots.population].enabled` is true. In an always-on persistent
    // world (`population.enabled = false`), nobody logs departed bots out — intercepting bots
    // leaving a capital here froze them in place inside Ironforge/Stormwind/Undercity or flew
    // them between capitals instead of letting `travel` (priority 300) walk them out to level.
    if !crate::config::get().population.enabled {
        return BtResult::Failure;
    }
    let cfg = &crate::config::get().town_life;
    let now = ctx.server_time_ms;
    let me = low_guid(ctx.bot_handle);
    let Some(departure) = ctx.blackboard.town.departure else {
        if !cfg.enabled {
            return BtResult::Failure;
        }
        return begin(ctx, cfg);
    };
    if let Departure::Gone { since_ms } = departure {
        if now.saturating_sub(since_ms) >= u64::from(cfg.departed_linger_secs) * 1_000 {
            // Nobody logged it out: give up leaving and carry on here (a fresh visit).
            departures::forget(me);
            ctx.blackboard.town = crate::town_life::TownLifeState::default();
            return BtResult::Failure;
        }
        // Out of sight, waiting for the population model: hold still.
        return BtResult::Running;
    }
    if now.saturating_sub(ctx.blackboard.town.departure_started_ms) > DEPARTURE_TIMEOUT_MS {
        ctx.blackboard.town = crate::town_life::TownLifeState::default();
        return BtResult::Failure;
    }
    let humans = humans_here(ctx);
    let pos = ctx.self_pos();
    // In the air on its flight, or out of every human's sight: gone.
    if ctx.interface.unit_on_taxi(ctx.bot_handle)
        || (matches!(departure, Departure::RideOut { legs, .. } if legs > 0)
            && nearest_human((pos.x, pos.y), &humans) > HUMAN_RENDER_KEEPOUT)
    {
        departures::mark(me, now);
        ctx.blackboard.town.departure = Some(Departure::Gone { since_ms: now });
        if !ctx.interface.unit_on_taxi(ctx.bot_handle) {
            ctx.interface.stop_moving();
        }
        return BtResult::Running;
    }
    match departure {
        Departure::ToFlightMaster { fm, dest } => {
            if ground((pos.x, pos.y), (fm.0, fm.1)) > FLIGHT_MASTER_TALK {
                if ctx.interface.move_to(fm.0, fm.1, fm.2) {
                    return BtResult::Running;
                }
            } else if ctx
                .interface
                .take_taxi_toward(dest.0, dest.1, dest.2, dest.3)
            {
                return BtResult::Running;
            }
            // No route to the flight master, or no flight from it: ride out instead.
            ctx.blackboard.town.departure = Some(Departure::RideOut { leg: None, legs: 0 });
            BtResult::Running
        }
        Departure::RideOut { leg, legs } => ride_out(ctx, &humans, leg, legs),
        Departure::Gone { .. } => BtResult::Running,
    }
}

/// Decide to leave, once the visit's errands are done.
fn begin<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    cfg: &crate::config::toml::TownLife,
) -> BtResult {
    let now = ctx.server_time_ms;
    let mut rng = Draws::new(now, ctx.bot_handle, 0xDE9A);
    let leave_after = *ctx.blackboard.town.leave_after.get_or_insert_with(|| {
        let lo = cfg.leave_after_errands_min.max(1);
        let hi = cfg.leave_after_errands_max.max(lo);
        u32::try_from(rng.between(u64::from(lo), u64::from(hi))).unwrap_or(lo)
    });
    // A visit can also end before its errands do: the town dwell runs out and the bot's purpose
    // moves on (in a capital, to travel). It still leaves the way a visitor does — rides out of
    // sight and is handed to the population. (Only in a capital: elsewhere a visit over goes on
    // questing where it stands.) Walking out on the new purpose instead, it stayed the
    // human's town bot for good: the live town-life run after a meeting-stone run, five level 32-36
    // bots "questing" in Elwynn just outside the gate, none at a counter, and no fresh face
    // replacing any of them (one counter visit in eight minutes).
    let purpose = ctx
        .blackboard
        .get_u32(crate::engine::blackboard::Key::BotPurpose)
        .map(crate::bot::purpose::Purpose::from_u32);
    let visit_over = ctx.interface.is_in_capital()
        && purpose.is_some_and(|p| p != crate::bot::purpose::Purpose::Town);
    if ctx.blackboard.town.errands_done < leave_after && !visit_over {
        return BtResult::Failure;
    }
    if !super::rpg_town::in_town(ctx) {
        // It did its errands and then wandered out on its own: that visit is over.
        ctx.blackboard.town = crate::town_life::TownLifeState::default();
        return BtResult::Failure;
    }
    let pos = ctx.self_pos();
    let humans = humans_here(ctx);
    if !crate::engine::bt::is_self_bot(ctx)
        && nearest_human((pos.x, pos.y), &humans) <= GOODBYE_RANGE
        && rng.chance(cfg.greet_say_chance_pct)
        && let Some(entry) = crate::text_mgr::get().bot_text("goodbye", rng.next())
    {
        let line = entry.text_for(cfg.text_locale).to_owned();
        ctx.interface.say(&line, 0);
    }
    if ctx.blackboard.town.sitting {
        ctx.blackboard.town.sitting = false;
        ctx.interface.set_stand_state(super::rpg_town::STAND);
    }
    ctx.blackboard.town.loiter_until_ms = 0;
    let fm = ctx
        .interface
        .nearest_taxi_node_pos()
        .filter(|fm| ground((fm.x, fm.y), (pos.x, pos.y)) <= FLIGHT_MASTER_REACH);
    let departure = match (fm, rng.chance(cfg.leave_by_flight_pct)) {
        (Some(fm), true) => flight_destination(ctx, rng.next()).map_or(
            Departure::RideOut { leg: None, legs: 0 },
            |dest| Departure::ToFlightMaster {
                fm: (fm.x, fm.y, fm.z),
                dest,
            },
        ),
        _ => Departure::RideOut { leg: None, legs: 0 },
    };
    ctx.blackboard.town.departure = Some(departure);
    ctx.blackboard.town.departure_started_ms = now;
    BtResult::Running
}

/// One tick of riding out: mount, follow the current leg, pick the next one when it ends.
fn ride_out<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
    humans: &[(f32, f32)],
    leg: Option<(f32, f32, f32)>,
    legs: u8,
) -> BtResult {
    if !ctx.interface.is_mounted() && !ctx.interface.is_indoor() {
        // `mount_up` is a no-op without a mount; a low-level bot just runs.
        ctx.interface.mount_up();
    }
    let pos = ctx.self_pos();
    let leg = match leg {
        Some(p) if ground((pos.x, pos.y), (p.0, p.1)) > LEG_ARRIVED => Some(p),
        _ if legs >= MAX_LEGS => {
            // Every way out stays in sight (a human following it around): stay after all.
            ctx.blackboard.town = crate::town_life::TownLifeState::default();
            return BtResult::Failure;
        }
        _ => next_leg(ctx, humans),
    };
    let Some(p) = leg else {
        // Nowhere walkable to go this tick (the nav tile is not resident yet): try again.
        return BtResult::Running;
    };
    let fresh = leg
        != ctx.blackboard.town.departure.and_then(|d| match d {
            Departure::RideOut { leg, .. } => leg,
            _ => None,
        });
    let legs = if fresh { legs.saturating_add(1) } else { legs };
    ctx.blackboard.town.departure = Some(Departure::RideOut { leg: Some(p), legs });
    if !ctx.interface.move_to(p.0, p.1, p.2) {
        // Unreachable: drop the leg, pick another next tick.
        ctx.blackboard.town.departure = Some(Departure::RideOut { leg: None, legs });
    }
    BtResult::Running
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{BotPosition, MockEvent, MockWorld};

    /// A bot in town (an auctioneer in reach) on map `map`, at the origin, with a mount.
    fn town_bot(map: u32) -> TestCtxOwned {
        let mut owned = TestCtxOwned::new();
        owned.interface = MockWorld::builder()
            .nearby_npcs(vec![77])
            .build()
            .with_mount();
        owned.snap.self_.pos = BotPosition {
            map_id: map,
            ..BotPosition::default()
        };
        owned
    }

    #[test]
    fn a_bot_does_not_leave_before_its_errands_are_done() {
        let mut owned = town_bot(4_201);
        owned.blackboard.town.leave_after = Some(3);
        owned.blackboard.town.errands_done = 2;
        assert_eq!(tick_leave_town(&mut owned.ctx()), BtResult::Failure);
        assert_eq!(owned.blackboard.town.departure, None);
    }

    /// A capital visit the dwell ended before its errands (the purpose moved on to travel) is still
    /// left the visitor's way — ridden out of sight, to be replaced by a fresh face — not walked out
    /// of on the new purpose as the human's town bot for good.
    #[test]
    fn a_capital_visit_over_before_its_errands_still_rides_out() {
        use crate::bot::purpose::Purpose;
        use crate::engine::blackboard::{Key, Value};
        let mut owned = town_bot(4_203);
        owned.interface.with_state(|s| s.in_capital = true);
        owned.blackboard.town.leave_after = Some(3);
        owned.blackboard.town.errands_done = 1;
        owned
            .blackboard
            .set(Key::BotPurpose, Value::U32(Purpose::Town.as_u32()));
        assert_eq!(
            tick_leave_town(&mut owned.ctx()),
            BtResult::Failure,
            "still visiting: errands first"
        );
        owned
            .blackboard
            .set(Key::BotPurpose, Value::U32(Purpose::Travel.as_u32()));
        assert_eq!(tick_leave_town(&mut owned.ctx()), BtResult::Running);
        assert!(matches!(
            owned.blackboard.town.departure,
            Some(Departure::RideOut { legs: 0, .. })
        ));
    }

    /// Outside a capital a visit over goes on where it stands: no departure.
    #[test]
    fn a_village_visit_over_before_its_errands_does_not_ride_out() {
        use crate::bot::purpose::Purpose;
        use crate::engine::blackboard::{Key, Value};
        let mut owned = town_bot(4_204);
        owned.blackboard.town.leave_after = Some(3);
        owned.blackboard.town.errands_done = 1;
        owned
            .blackboard
            .set(Key::BotPurpose, Value::U32(Purpose::QuestHub.as_u32()));
        assert_eq!(tick_leave_town(&mut owned.ctx()), BtResult::Failure);
        assert_eq!(owned.blackboard.town.departure, None);
    }

    #[test]
    fn after_its_errands_a_bot_rides_out_until_no_human_sees_it_then_is_handed_to_the_population() {
        let map = 4_202;
        // A human 20 yd away.
        crate::human_presence::publish(map, &[(20.0, 0.0, 0.0)]);
        let mut owned = town_bot(map);
        owned.blackboard.town.leave_after = Some(3);
        owned.blackboard.town.errands_done = 3;

        // Decide: no flight master in the mock, so ride out.
        assert_eq!(tick_leave_town(&mut owned.ctx()), BtResult::Running);
        assert!(matches!(
            owned.blackboard.town.departure,
            Some(Departure::RideOut { legs: 0, .. })
        ));

        // First leg: mount up and ride to the point away from the human.
        owned.interface.with_state(|s| {
            s.random_point_nearby = Some(BotPosition {
                x: -150.0,
                map_id: map,
                ..BotPosition::default()
            });
        });
        assert_eq!(tick_leave_town(&mut owned.ctx()), BtResult::Running);
        let events = owned.interface.events();
        assert!(events.contains(&MockEvent::MountUp), "{events:?}");
        assert!(
            events.iter().any(
                |event| matches!(event, MockEvent::MoveTo { x, .. } if (*x + 150.0).abs() < 0.01)
            ),
            "{events:?}"
        );
        assert!(!departures::is_departed(low_guid(
            owned.interface.bot_self()
        )));

        // Still in sight at the leg's end (170 yd from the human): not gone yet.
        owned.snap.self_.pos.x = -150.0;
        let _ = tick_leave_town(&mut owned.ctx());
        assert!(!matches!(
            owned.blackboard.town.departure,
            Some(Departure::Gone { .. })
        ));

        // Past the edge of what the human's client draws: gone, handed to the population model.
        owned.snap.self_.pos.x = -200.0;
        assert_eq!(tick_leave_town(&mut owned.ctx()), BtResult::Running);
        assert!(matches!(
            owned.blackboard.town.departure,
            Some(Departure::Gone { .. })
        ));
        let me = low_guid(owned.interface.bot_self());
        assert!(departures::is_departed(me));

        // Nobody logs it out: after the linger it gives up and carries on.
        let linger = u64::from(crate::config::get().town_life.departed_linger_secs) * 1_000;
        owned.time_ms += linger;
        assert_eq!(tick_leave_town(&mut owned.ctx()), BtResult::Failure);
        assert!(!departures::is_departed(me));
        assert_eq!(
            owned.blackboard.town,
            crate::town_life::TownLifeState::default()
        );
        crate::human_presence::publish(map, &[]);
    }

    #[test]
    fn a_bot_whose_round_ended_out_of_town_starts_a_fresh_visit() {
        let mut owned = TestCtxOwned::new();
        owned.blackboard.town.leave_after = Some(1);
        owned.blackboard.town.errands_done = 4;
        assert_eq!(tick_leave_town(&mut owned.ctx()), BtResult::Failure);
        assert_eq!(owned.blackboard.town.errands_done, 0);
    }

    #[test]
    fn a_bot_at_the_flight_master_takes_a_flight_and_is_gone_once_airborne() {
        let map = 0;
        let mut owned = town_bot(map);
        // Goldshire-ish: Stormwind and Ironforge are both far; the flight master is next to it.
        owned.snap.self_.pos = BotPosition {
            map_id: 0,
            x: -9_460.0,
            y: 60.0,
            z: 56.0,
            o: 0.0,
        };
        owned.interface = MockWorld::builder()
            .nearby_npcs(vec![77])
            .build()
            .with_mount()
            .with_taxi(
                Some(BotPosition {
                    map_id: 0,
                    x: -9_462.0,
                    y: 60.0,
                    z: 56.0,
                    o: 0.0,
                }),
                true,
            );
        owned.blackboard.town.departure = Some(Departure::ToFlightMaster {
            fm: (-9_462.0, 60.0, 56.0),
            dest: (0, -8_833.4, 625.0, 94.0),
        });
        owned.blackboard.town.departure_started_ms = owned.time_ms;
        assert_eq!(tick_leave_town(&mut owned.ctx()), BtResult::Running);
        assert!(matches!(
            owned.blackboard.town.departure,
            Some(Departure::ToFlightMaster { .. })
        ));
        // In the air: gone.
        owned.snap.self_.on_taxi = true;
        assert_eq!(tick_leave_town(&mut owned.ctx()), BtResult::Running);
        assert!(matches!(
            owned.blackboard.town.departure,
            Some(Departure::Gone { .. })
        ));
        departures::forget(low_guid(owned.interface.bot_self()));
    }

    #[test]
    fn a_flight_goes_to_a_far_friendly_capital_on_the_same_continent() {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.pos = BotPosition {
            map_id: 0,
            x: -8_830.0,
            y: 620.0,
            z: 94.0,
            o: 0.0,
        };
        // Alliance (team 0) in Stormwind: Ironforge, never Stormwind itself nor Undercity.
        owned.snap.self_.team = 0;
        for draw in 0..4 {
            let dest = flight_destination(&owned.ctx(), draw).expect("a destination");
            assert!((dest.1 - -4_981.2).abs() < 1.0, "{dest:?}");
        }
    }
}
