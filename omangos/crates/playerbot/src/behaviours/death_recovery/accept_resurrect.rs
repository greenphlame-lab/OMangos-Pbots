//! Accept a pending resurrect from another player — always first.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `accept_resurrect` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "accept_resurrect",
        placements: &[(Tree::DeathRecovery, 900)],
        build: |_| Node::new(Bt::AcceptResurrect),
    }
}
