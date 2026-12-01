//! Pre-heal: healers cast a heal on an injured party member as combat starts. The generic leaf
//! returns Failure; class files provide the real implementation via higher-priority
//! HealLowest/CastOnLowestAlly leaves.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `preheal` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "preheal",
        placements: &[(Tree::CombatReactions, 850)],
        build: |_| Node::new(Bt::PreHeal).every(2_000),
    }
}
