//! Dwarf priest reactive: pre-ward the instant an enemy starts a fear cast (bypasses the proactive
//! `fear_ward_party` throttle so a just-joined / unwarded ally still gets warded in time).

use crate::bot::state::PlayerClass;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `fear_ward_incoming` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "fear_ward_incoming",
        placements: &[(Tree::Maintenance, 280)],
        build: |_| {
            Node::new(Bt::FearWardIncoming)
                .when(Bt::IsClass(PlayerClass::Priest))
                .every(2_000)
        },
    }
}
