//! CLOSE melee (warriors, paladins, enh shaman, feral bear): approach from front. Re-issued every tick
//! so the bot keeps tracking after spell casts. `FaceTarget` fires when already in melee range.

use crate::Sel;
use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `position_close` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "position_close",
        placements: &[(Tree::CombatPositioning, 300)],
        build: |_| {
            // Back out of a mob's model before sticking, so the bot melees at the edge instead of
            // clipped inside it.
            Node::new(Sel!(
                Bt::MoveOutOfContact,
                Bt::StickToTarget(5.0),
                Bt::FaceTarget
            ))
            .when(Bt::StrategyEnabled(StrategyFlags::CLOSE))
        },
    }
}
