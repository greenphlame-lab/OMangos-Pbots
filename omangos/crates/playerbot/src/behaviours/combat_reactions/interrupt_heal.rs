//! Interrupt own cast when the heal target is no longer injured (overheal prevention).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `interrupt_heal` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "interrupt_heal",
        placements: &[(Tree::CombatReactions, 930)],
        build: |_| Node::new(Bt::HealInterrupt),
    }
}
