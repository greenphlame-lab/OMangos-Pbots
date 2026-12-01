//! Grind mode — autonomously find and kill level-appropriate mobs nearby.

use crate::bot::settings::BehaviorMode;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `grind_mode` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "grind_mode",
        placements: &[(Tree::Modes, 500)],
        build: |_| {
            Node::new(crate::world::grind::grind_subtree()).when(Bt::ModeIs(BehaviorMode::Grind))
        },
    }
}
