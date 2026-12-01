//! Emergency potion: drink a health/mana potion when critical. Allowed to fire even mid-cast (like
//! flee) — surviving beats finishing a Frostbolt. Self-fails when not critical or no usable potion, so
//! it's transparent.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `emergency_potion` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "emergency_potion",
        placements: &[(Tree::CombatReactions, 990)],
        build: |_| Node::new(Bt::UseEmergencyPotion),
    }
}
