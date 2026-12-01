//! Snare a fleeing or chasing attacker (class snare: Concussive Shot / Entangling Roots / Hammer of
//! Justice / Curse of Exhaustion). Self-fails for classes without a snare or when nothing is running,
//! so it's transparent. Throttled so it never starves the rotation.
//! upstream: the per-class `SnareTargetTrigger` (a `DebuffTrigger`, interval 1-5).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `snare` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "snare",
        placements: &[(Tree::CombatReactions, 870)],
        build: |_| {
            Node::new(Bt::SnareFleeingTarget)
                .when(Bt::InCombat)
                .every(2_000)
        },
    }
}
