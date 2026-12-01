//! Paladin emergency: Blessing of Protection a low-HP ally an enemy is on. Self-gates to Failure for
//! non-paladins and when there's no one to save, so it's transparent otherwise.

use crate::bot::state::PlayerClass;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `protect_low_ally` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "protect_low_ally",
        placements: &[(Tree::CombatReactions, 910)],
        build: |_| {
            Node::new(Bt::ProtectLowAlly)
                .when(Bt::IsClass(PlayerClass::Paladin))
                .every(2_000)
        },
    }
}
