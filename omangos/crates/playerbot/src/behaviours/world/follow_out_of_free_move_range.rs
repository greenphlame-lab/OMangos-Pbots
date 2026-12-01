//! A master who walked off outranks the meal: get up and follow. upstream: `FollowMasterStrategy`'s
//! "out of free move range" → `follow` at `ACTION_HIGH`, above food/drink (3.0).
//!
//! Not while the bot is meeting its group at a dungeon's meeting stone (design D26): the meet-up
//! walks it to the stone instead, and a master far away is exactly what it is for. Upstream has
//! no meet-up for this to yield to.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use playerbot_world::World;

/// The `follow_out_of_free_move_range` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "follow_out_of_free_move_range",
        placements: &[(Tree::World, 750)],
        build: |_| {
            Node::new(Bt::Follow)
                .when(Bt::OutOfFreeMoveRange)
                .when(Bt::Custom(BehaviorLeaf {
                    label: "not_meeting_at_a_stone",
                    handler: crate::behaviours::follow_mode::meet_at_meeting_stone::not_meeting,
                    display_text: None,
                }))
        },
    }
}
