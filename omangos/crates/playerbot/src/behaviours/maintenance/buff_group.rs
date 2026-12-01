//! Keep the group's buffs up (throttled, out of combat).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `buff_group` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "buff_group",
        placements: &[(Tree::Maintenance, 370)],
        build: |kit| {
            Node::new(Bt::Buff(kit.buffs()))
                .when(Bt::InCombat.not())
                .every(5_000)
        },
    }
}
