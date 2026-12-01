//! Guard mode — stay near a position, fight hostiles in range.

use crate::bot::settings::BehaviorMode;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `guard_mode` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "guard_mode",
        placements: &[(Tree::Modes, 300)],
        build: |_| {
            Node::new(Seq!(
                Bt::InCombat.not(),
                Sel!(
                    // Return to guard position if too far.
                    Bt::throttle(2_000, Bt::GuardReturn),
                    // Hold position.
                    Bt::StopMoving,
                ),
            ))
            .when(Bt::ModeIs(BehaviorMode::Guard))
        },
    }
}
