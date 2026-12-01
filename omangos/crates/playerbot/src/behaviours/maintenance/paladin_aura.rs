//! Class-prefs upkeep. Paladin: maintain the configured self-aura (`ClassPrefs::Paladin`). Each
//! class-prefs handler self-filters by `ClassPrefs` variant, so only the one matching the bot's class
//! ever does work. Safe to run unconditionally.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `paladin_aura` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "paladin_aura",
        placements: &[(Tree::Maintenance, 360)],
        build: |_| Node::new(Bt::MaintainPaladinAura).every(2_000),
    }
}
