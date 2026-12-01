//! Strayed beyond the leash from the master: run back to the group before anything else (after the
//! cast in hand finishes). Transparent inside the leash and for a masterless bot.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `combat_leash` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "combat_leash",
        placements: &[(Tree::CombatReactions, 960)],
        build: |_| Node::new(Bt::CombatLeash),
    }
}
