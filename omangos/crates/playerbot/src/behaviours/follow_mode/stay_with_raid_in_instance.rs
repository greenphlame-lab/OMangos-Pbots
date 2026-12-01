//! Inside a dungeon/raid instance, a bot with a human master sticks with the raid rather than falling
//! through to travel/grind — otherwise after a fight it wanders off.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `stay_with_raid_in_instance` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "stay_with_raid_in_instance",
        placements: &[(Tree::FollowMode, 200)],
        build: |_| Node::new(Bt::Follow).when(Bt::InInstance),
    }
}
