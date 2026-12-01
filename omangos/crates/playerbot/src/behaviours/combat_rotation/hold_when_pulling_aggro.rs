//! A non-tank about to pull aggro (>90% of tank threat) skips the rotation this tick, so natural
//! threat decay works.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `hold_when_pulling_aggro` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "hold_when_pulling_aggro",
        placements: &[(Tree::CombatRotation, 300)],
        build: |_| {
            Node::new(Bt::Noop)
                .when(Bt::IsTank.not())
                .when(Bt::PullingAggro)
        },
    }
}
