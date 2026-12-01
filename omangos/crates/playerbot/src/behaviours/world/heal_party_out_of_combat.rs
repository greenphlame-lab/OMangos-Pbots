//! Out-of-combat healing — healers top off injured group members. Runs before `rest` so the healer
//! heals first, then drinks.
//!
//! The body is the same class combat rotation the combat tree runs, gated behind
//! `GroupMembersBelow` so healer specs can top off injured party members out of combat. Non-healer
//! rotations (which only have damage nodes) simply return Failure when no enemy target exists, falling
//! through harmlessly.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `heal_party_out_of_combat` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "heal_party_out_of_combat",
        placements: &[(Tree::World, 800)],
        build: |kit| {
            Node::new(kit.rotation())
                .when(Bt::GroupMembersBelow(1, 0.90))
                .every(1_000)
        },
    }
}
