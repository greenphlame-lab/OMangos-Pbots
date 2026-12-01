//! Mode dispatch — each behaviour mode gets its own subtree ([`Tree::Modes`]): follow, stay, grind,
//! quest, guard, rpg, battleground.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use playerbot_world::World;

/// The `modes` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "modes",
        placements: &[(Tree::World, 500)],
        build: |kit| Node::new(kit.tree(Tree::Modes)),
    }
}
