//! Forsaken: Cannibalize a nearby corpse to recover out of combat. Knows-gated (the racial), so
//! non-Forsaken no-op; self-gates on health + a corpse in reach.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `cannibalize` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "cannibalize",
        placements: &[(Tree::Maintenance, 270)],
        build: |_| {
            Node::new(Bt::Cannibalize)
                .when(Bt::InCombat.not())
                .every(5_000)
        },
    }
}
