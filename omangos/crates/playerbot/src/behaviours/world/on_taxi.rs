//! On a taxi flight: do nothing (claim the tick so nothing below moves the bot off the flight path).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `on_taxi` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "on_taxi",
        placements: &[(Tree::World, 1000)],
        build: |_| Node::new(Bt::Noop).when(Bt::OnTaxi),
    }
}
