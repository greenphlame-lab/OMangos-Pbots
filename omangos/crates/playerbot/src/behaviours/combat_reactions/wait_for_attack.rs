//! Wait-for-attack: bots hold off engaging until the pull target is within melee range (mob has
//! arrived). Gated on the `WAIT_FOR_ATTACK` strategy flag. When active, this fires among the reactions
//! and short-circuits the combat pipeline, preventing bots from charging into the pull. Can be set on
//! any role including tanks (e.g. a tank waiting for mobs to arrive at a chokepoint after pulling
//! back).

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `wait_for_attack` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "wait_for_attack",
        placements: &[(Tree::CombatReactions, 860)],
        build: |_| {
            Node::new(Bt::WaitForAttack).when(Bt::StrategyEnabled(StrategyFlags::WAIT_FOR_ATTACK))
        },
    }
}
