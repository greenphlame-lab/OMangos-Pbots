//! Otherwise corpse-run: move the ghost toward its body.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `corpse_run` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "corpse_run",
        placements: &[(Tree::DeathRecovery, 300)],
        build: |_| Node::new(Bt::CorpseRun).every(3_000),
    }
}
