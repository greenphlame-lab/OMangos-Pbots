//! Release the spirit if we haven't yet — become a ghost at the graveyard so a corpse exists to run
//! back to. (Failure once we're already a ghost, so we fall through to the run/reclaim.)

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `release_spirit` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "release_spirit",
        placements: &[(Tree::DeathRecovery, 600)],
        build: |_| Node::new(Bt::ReleaseSpirit),
    }
}
