//! Eat/drink to recover between fights. Self-fails when already topped up.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `rest` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "rest",
        placements: &[(Tree::World, 700)],
        build: |_| Node::new(Bt::Consumables),
    }
}
