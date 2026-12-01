//! A ghost whose body lies on another map — released out of an instance, standing at the graveyard
//! outside — travels back to it; the instance door revives it on the way in. Above every same-map
//! recovery: a released ghost on the continent has no body there to run to, and a mastered bot
//! would otherwise stand still as a ghost waiting for a rez that cannot reach it.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `run_back_to_corpse` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "run_back_to_corpse",
        placements: &[(Tree::DeathRecovery, 870)],
        build: |_| Node::new(Bt::RunBackToCorpse),
    }
}
