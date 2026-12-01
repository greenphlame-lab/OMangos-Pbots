//! Class-prefs upkeep. Shaman: apply the configured weapon imbues out of combat. Self-filters by
//! class.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `shaman_imbues` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "shaman_imbues",
        placements: &[(Tree::Maintenance, 320)],
        build: |_| {
            Node::new(Bt::ApplyShamanImbues)
                .when(Bt::InCombat.not())
                .every(30_000)
        },
    }
}
