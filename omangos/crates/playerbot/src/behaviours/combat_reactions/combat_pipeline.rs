//! The combat pipeline ([`Tree::CombatPipeline`]): target → hold → pet → position → rotate. Each step
//! before the rotation always succeeds (it is `Optional` or self-transparent) so the pipeline continues
//! to the next step regardless; this ensures the class rotation always gets a chance to run.
//! Positioning fires-and-forgets movement commands; the rotation naturally fails when out of range
//! (melee at 30y) but succeeds once the bot arrives.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use playerbot_world::World;

/// The `combat_pipeline` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "combat_pipeline",
        placements: &[(Tree::CombatReactions, 100)],
        build: |kit| Node::new(kit.tree(Tree::CombatPipeline)),
    }
}
