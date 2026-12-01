//! RPG: rebind the hearthstone at a nearby innkeeper when the current home is far away, so a roaming
//! bot recalls near where it operates. The seam self-gates on distance + an inn in reach, so this is a
//! no-op away from inns.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `rebind_hearthstone` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "rebind_hearthstone",
        placements: &[(Tree::Maintenance, 260)],
        build: |_| {
            Node::new(Bt::RebindHomeAtInn)
                .when(Bt::InCombat.not())
                .every(60_000)
        },
    }
}
