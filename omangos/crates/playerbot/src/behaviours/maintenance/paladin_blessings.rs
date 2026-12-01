//! Class-prefs upkeep. Paladin: cast the configured Blessing on any party member missing it, out of
//! combat. Self-filters by class.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `paladin_blessings` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "paladin_blessings",
        placements: &[(Tree::Maintenance, 330)],
        build: |_| {
            Node::new(Bt::ApplyConfiguredBlessings)
                .when(Bt::InCombat.not())
                .every(5_000)
        },
    }
}
