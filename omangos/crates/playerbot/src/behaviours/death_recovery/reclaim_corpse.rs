//! Standing on the corpse? Reclaim it (resurrect, no sickness).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `reclaim_corpse` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "reclaim_corpse",
        placements: &[(Tree::DeathRecovery, 500)],
        build: |_| Node::new(Bt::ReclaimCorpse),
    }
}
