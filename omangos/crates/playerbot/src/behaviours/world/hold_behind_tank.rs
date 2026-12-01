//! Between pulls in a coordinated dungeon: hold a spot behind the tank (D14). It only claims the
//! movement (coordinator class beats the follow below) and always falls through.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `hold_behind_tank` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "hold_behind_tank",
        placements: &[(Tree::World, 600)],
        build: |_| Node::new(Bt::HoldBehindTank),
    }
}
