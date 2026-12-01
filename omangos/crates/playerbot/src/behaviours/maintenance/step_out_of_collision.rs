//! Step off friendly bots/players the bot is standing inside (idle piles at vendors / quest hubs). Out
//! of combat; self-gates to Failure when not crowded.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `step_out_of_collision` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "step_out_of_collision",
        placements: &[(Tree::Maintenance, 190)],
        build: |_| {
            Node::new(Bt::MoveOutOfCollision)
                .when(Bt::InCombat.not())
                .every(2_000)
        },
    }
}
