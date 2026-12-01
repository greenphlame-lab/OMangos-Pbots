//! Stay mode — hold position, fight if attacked.

use crate::Seq;
use crate::bot::settings::BehaviorMode;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `stay_mode` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "stay_mode",
        placements: &[(Tree::Modes, 600)],
        build: |_| {
            Node::new(Seq!(Bt::InCombat.not(), Bt::StopMoving)).when(Bt::ModeIs(BehaviorMode::Stay))
        },
    }
}
