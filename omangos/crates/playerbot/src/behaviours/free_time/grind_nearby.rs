//! Grind nearby level-appropriate mobs when there's nothing to quest or travel toward — still better
//! than idle wandering.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use playerbot_world::World;

/// The `grind_nearby` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "grind_nearby",
        placements: &[(Tree::FreeTime, 200)],
        build: |_| Node::new(crate::world::grind::grind_subtree()),
    }
}
