//! The dungeon coordinator's crowd-control duty (D10): keep the assigned mob under its CC — in combat,
//! and out of combat as the rogue's pre-pull Sap (D14). Transparent while the CC holds, and for a bot
//! without a duty.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `coordinator_cc` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "coordinator_cc",
        placements: &[(Tree::CombatReactions, 950), (Tree::World, 950)],
        build: |_| Node::new(Bt::CoordinatorCc),
    }
}
