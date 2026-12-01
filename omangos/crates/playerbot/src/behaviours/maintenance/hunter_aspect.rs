//! Class-prefs upkeep. Hunter: maintain the configured Aspect (`ClassPrefs::Hunter`). Self-filters by
//! class.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `hunter_aspect` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "hunter_aspect",
        placements: &[(Tree::Maintenance, 350)],
        build: |_| Node::new(Bt::MaintainHunterAspect).every(2_000),
    }
}
