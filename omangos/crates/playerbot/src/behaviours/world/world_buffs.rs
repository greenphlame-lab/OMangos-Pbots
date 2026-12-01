//! Apply missing world buffs (configured in server config). `PlayerBots`: `WBuffStrategy` — gated on
//! the `wbuff` strategy flag.
//!
//! Throttled at 30s: once buffs are applied they persist for a long time, so there's no need to check
//! every tick. This also prevents spam if the freshly applied aura takes a tick to become visible to
//! the missing-buff check.
//!
//! It only applies buffs. It used to fall back to walking the bot to whatever travel destination
//! the blackboard held (`HasTravelDest` → `TravelToBlackboard`) — a quest spot, a planner leg, a
//! commanded trip — every 30 s, at a priority above eating (`rest`, 700) and the wild rest (690), and
//! held the tick until it arrived: hurt wild bots walked on to their quest spots and died to the next
//! mob (the live captures: a level-13 priest at 141/252 "via `TravelToBlackboard` … under
//! `world_buffs`", a level-14 priest leaving three Riverpaw fights at half health). Upstream's
//! `wbuff` strategy has one trigger and one action, `need world buff` → `world buff`; walking to a
//! buff location is the separate `wbuff travel` strategy (`WorldBuffTravelStrategy`), and the
//! destination travel is the purpose behaviours' (`free_time::travel`).
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/generic/NonCombatStrategy.cpp
//! `WorldBuffStrategy::InitNonCombatTriggers`.

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `world_buffs` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "world_buffs",
        placements: &[(Tree::World, 850)],
        build: |_| {
            Node::new(Bt::ApplyWorldBuffs)
                .when(Bt::StrategyEnabled(StrategyFlags::WBUFF))
                .every(30_000)
        },
    }
}
