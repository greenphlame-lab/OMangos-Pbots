//! The class's combat rotation for the bot's spec (`classes/<class>/<spec>.rs`).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use playerbot_world::World;

/// The `class_rotation` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "class_rotation",
        placements: &[(Tree::CombatRotation, 100)],
        build: |kit| Node::new(kit.rotation()),
    }
}
