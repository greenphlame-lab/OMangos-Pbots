//! RPG mode is only active if the RPG strategy flag is set; without it, rpg-mode bots just idle-follow
//! instead of wandering into NPCs.

use crate::bot::settings::BehaviorMode;
use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `rpg_mode` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "rpg_mode",
        placements: &[(Tree::Modes, 200)],
        build: |_| {
            Node::new(crate::behaviours::free_time::rpg::rpg_subtree())
                .when(Bt::ModeIs(BehaviorMode::Rpg))
                .when(Bt::StrategyEnabled(StrategyFlags::RPG))
        },
    }
}
