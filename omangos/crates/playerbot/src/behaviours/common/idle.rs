//! The last resort of a selector tree: claim the tick and do nothing, so the tree succeeds.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `idle` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "idle",
        placements: &[
            (Tree::World, 0),
            (Tree::Combat, 0),
            (Tree::CombatRotation, 0),
            (Tree::DeathRecovery, 0),
        ],
        build: |_| Node::new(Bt::Noop),
    }
}
