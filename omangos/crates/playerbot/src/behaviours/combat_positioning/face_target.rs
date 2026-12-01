//! Fallback (healers etc): just face the target.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `face_target` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "face_target",
        placements: &[(Tree::CombatPositioning, 100)],
        build: |_| Node::new(Bt::FaceTarget),
    }
}
