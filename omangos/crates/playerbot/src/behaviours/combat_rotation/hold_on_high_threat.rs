//! upstream `ThreatStrategy` (the opt-in `threat` strategy): a grouped non-tank holds its
//! threat-generating rotation once it reaches the high-threat band (≥80% of tank threat) and is
//! projected to overtake — the proactive throttle, on top of the always-on >90% safety
//! (`hold_when_pulling_aggro`). Off by default (random bots run `-threat`), so this is transparent
//! unless a master enables it.

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `hold_on_high_threat` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "hold_on_high_threat",
        placements: &[(Tree::CombatRotation, 400)],
        build: |_| {
            Node::new(Bt::Noop)
                .when(Bt::StrategyEnabled(StrategyFlags::THREAT))
                .when(Bt::IsTank.not())
                .when(Bt::HighThreat)
        },
    }
}
