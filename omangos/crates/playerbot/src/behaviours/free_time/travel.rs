//! Travel to a purpose — quest giver / objective / turn-in, or a repair/vendor/grind destination
//! (planner picks by need). Ahead of grind so the bot walks to its quests instead of grinding in place;
//! `grind_nearby` is the fallback when there's no destination to travel to.
//!
//! `PlayerBots`: `TravelStrategy` — chooses quest/vendor/repair/grind destinations and moves toward
//! them when not in combat. Gated on the `travel` strategy flag and the absence of follow/stay/guard
//! modes.

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `travel` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "travel",
        placements: &[(Tree::FreeTime, 300)],
        build: |_| {
            Node::new(Sel!(
                // Cross-continent destination → board a boat/zeppelin. Falls
                // through for same-continent destinations.
                Seq!(Bt::HasTravelDest, Bt::CrossContinentTravel),
                // Far same-continent destination → fly: walk to the nearest flight
                // master, then take a taxi. While the flight is in progress TakeTaxi
                // returns Running so it does NOT fall through to TravelToBlackboard
                // (a `move_to` issued during a taxi flight fights the flight spline —
                // the bot "glides on the ground at high speed" / clips under the
                // map). Falls through to walking only for near dests / no route.
                Seq!(Bt::HasTravelDest, Bt::TakeTaxi),
                // If we already have a travel destination, keep walking.
                Seq!(Bt::HasTravelDest, Bt::TravelToBlackboard,),
                // Otherwise pick a new destination.
                Bt::throttle(5_000, Bt::ChooseTravelTarget),
            ))
            .when(Bt::StrategyEnabled(StrategyFlags::TRAVEL))
            .when(Bt::Not(Box::new(Bt::InCombat)))
            // Never world-travel from inside a dungeon/raid instance — every travel
            // destination is on the world map, so the bot would just path to the
            // instance entrance and back (the "stagger to the exit" bug).
            .when(Bt::Not(Box::new(Bt::InInstance)))
        },
    }
}
