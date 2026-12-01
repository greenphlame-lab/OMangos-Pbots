//! Already fishing? Hold the line — ahead of grind so a nearby mob (or wander) doesn't move the bot
//! and cancel its own cast. Returns Failure when not fishing, so it's transparent then. (Starting a
//! cast still happens in rpg, only when nothing to grind; this just keeps an in-progress one alive.)

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `continue_fishing` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "continue_fishing",
        placements: &[(Tree::FreeTime, 800)],
        build: |_| Node::new(Bt::ContinueFishing),
    }
}
