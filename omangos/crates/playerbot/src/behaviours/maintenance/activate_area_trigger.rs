//! Fire any non-teleport area trigger the bot has wandered into (exploration credit, tavern rest) — the
//! server stand-in for the `CMSG_AREATRIGGER` a real client sends. Cheap and edge-gated in the seam (only
//! fires on entering a new trigger), so safe to tick often.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `activate_area_trigger` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "activate_area_trigger",
        placements: &[(Tree::Maintenance, 250)],
        build: |_| Node::new(Bt::ActivateAreaTrigger).every(2_000),
    }
}
