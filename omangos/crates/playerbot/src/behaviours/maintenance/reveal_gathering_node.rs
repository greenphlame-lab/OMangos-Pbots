//! Grouped bot: occasionally ping + call out a gathering node its profession can work, like a real
//! player flagging one for the party. Out of combat; the seam self-gates on group + skill + a node in
//! sight, so it is a no-op solo or away from nodes.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `reveal_gathering_node` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "reveal_gathering_node",
        placements: &[(Tree::Maintenance, 210)],
        build: |_| {
            Node::new(Bt::RevealGatheringNode)
                .when(Bt::InCombat.not())
                .every(30_000)
        },
    }
}
