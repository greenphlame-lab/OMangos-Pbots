//! Threat dump when DPS is about to pull aggro (Fade, Feign Death, Vanish, …).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `threat_dump` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "threat_dump",
        placements: &[(Tree::CombatReactions, 880)],
        build: |_| {
            Node::new(Bt::ThreatDump)
                .when(Bt::IsTank.not())
                .when(Bt::InCombat)
                .when(Bt::PullingAggro)
        },
    }
}
