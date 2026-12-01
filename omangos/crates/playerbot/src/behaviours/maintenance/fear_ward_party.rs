//! Dwarf priest: keep Fear Ward up on the party. Knows-gated, so non-dwarf priests no-op.

use crate::bot::state::PlayerClass;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `fear_ward_party` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "fear_ward_party",
        placements: &[(Tree::Maintenance, 290)],
        build: |_| {
            Node::new(Bt::FearWardParty)
                .when(Bt::IsClass(PlayerClass::Priest))
                .every(10_000)
        },
    }
}
