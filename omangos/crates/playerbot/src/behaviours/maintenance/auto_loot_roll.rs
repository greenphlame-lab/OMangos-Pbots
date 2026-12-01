//! Auto-roll on pending loot items (delayed roll strategy).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `auto_loot_roll` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "auto_loot_roll",
        placements: &[(Tree::Maintenance, 150)],
        build: |_| Node::new(Bt::AutoLootRoll).every(2_000),
    }
}
