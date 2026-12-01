//! Paladin: Blessing of Freedom a rooted/snared ally. Self-gates for non-paladins / nobody rooted, so
//! it's transparent.

use crate::bot::state::PlayerClass;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `free_rooted_ally` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "free_rooted_ally",
        placements: &[(Tree::CombatReactions, 900)],
        build: |_| {
            Node::new(Bt::FreeRootedAlly)
                .when(Bt::IsClass(PlayerClass::Paladin))
                .every(2_000)
        },
    }
}
