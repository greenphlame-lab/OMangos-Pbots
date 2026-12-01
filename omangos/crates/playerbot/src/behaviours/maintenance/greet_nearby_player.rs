//! Greet a human walking past (design D24 idle social): face them and `/hello` at them, now and then
//! with a `hello` line — upstream's `greet` strategy (`GreetAction`). The world picks the human (a
//! real player in range the bot has not greeted while they stayed), so this only fires when someone
//! new arrives. A bot in a group with a human does not greet passers-by.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `greet_nearby_player` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "greet_nearby_player",
        placements: &[(Tree::Maintenance, 20)],
        build: |_| {
            Node::new(Bt::GreetNearbyPlayer)
                .when(Bt::InCombat.not())
                .when(Bt::ServesHumanGroup.not())
                .every(20_000)
        },
    }
}
