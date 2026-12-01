//! Class-prefs upkeep. Warrior: swap into the forced stance when one is set. Self-filters by class.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `warrior_stance` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "warrior_stance",
        placements: &[(Tree::Maintenance, 340)],
        build: |_| Node::new(Bt::EnforceWarriorStance).every(1_000),
    }
}
