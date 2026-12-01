//! Record when we died (idempotent — only sets if not already set). First step of the Dead tree: the
//! root FSM's Dead state already guarantees `IsAlive.not()`, and nothing else runs while dead.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `record_death_time` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "record_death_time",
        placements: &[(Tree::Dead, 200)],
        build: |_| Node::new(Bt::RecordDeathTime),
    }
}
