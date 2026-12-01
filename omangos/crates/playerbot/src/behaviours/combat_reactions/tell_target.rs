//! Tell the master what we're attacking when our target changes (`tell target` strategy, off by
//! default). Self-fails with no master / no target / no change, so it's transparent — it wins a single
//! tick only on an actual target change, then falls through to the rotation.

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `tell_target` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "tell_target",
        placements: &[(Tree::CombatReactions, 820)],
        build: |_| Node::new(Bt::TellTarget).when(Bt::StrategyEnabled(StrategyFlags::TELL_TARGET)),
    }
}
