//! Warlock: keep the configured Curse on the current target (`ClassPrefs::Warlock`).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `configured_curse` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "configured_curse",
        placements: &[(Tree::CombatRotation, 200)],
        build: |_| Node::new(Bt::MaintainConfiguredCurse).every(2_000),
    }
}
