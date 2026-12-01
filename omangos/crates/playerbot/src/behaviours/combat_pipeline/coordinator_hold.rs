//! The dungeon coordinator's hold (design D5): a DPS whose pick is still the tank's to take (no safe
//! threat lead yet) or that has reached its threat cap stops here — no pet send, no positioning, no
//! rotation this tick. Transparent outside a coordinated dungeon and for tanks / healers.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `coordinator_hold` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "coordinator_hold",
        placements: &[(Tree::CombatPipeline, 400)],
        build: |_| Node::new(Bt::CoordinatorHold),
    }
}
