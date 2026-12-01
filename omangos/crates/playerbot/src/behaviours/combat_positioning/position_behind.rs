//! BEHIND melee (rogues, feral cat): position behind. `MoveBehind` returns Running while moving,
//! Failure when already behind + in range. `FaceTarget` ensures the bot faces its target when already
//! in position.

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `position_behind` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "position_behind",
        placements: &[(Tree::CombatPositioning, 400)],
        build: |_| {
            Node::new(Sel!(
                // Step out first if clipped inside a large mob's model.
                Bt::MoveOutOfContact,
                behind_subtree(),
                Bt::StickToTarget(5.0),
                Bt::FaceTarget
            ))
            .when(Bt::StrategyEnabled(StrategyFlags::BEHIND))
        },
    }
}

/// Stay behind the target. Gated on the BEHIND strategy flag AND `InCombatFsm` so the `MoveBehind`
/// chase command does NOT fire out-of-combat. Without this gate the bot issues combat `chase()`
/// calls while the world tree tries to Follow, causing rogues to "glide away" from the group as the
/// two movement systems fight.
///
/// Not throttled. The old 1 s throttle made every other tick FAIL this subtree, and the BEHIND
/// branch then fell through to the front `StickToTarget` chase — so a rogue alternated a behind
/// offset-follow and a front chase each second. The per-tick movement arbiter makes the re-issue
/// free: the same behind goal while the bot is already moving to it is a no-op.
fn behind_subtree<W: World + 'static>() -> Bt<W> {
    Seq!(
        Bt::StrategyEnabled(StrategyFlags::BEHIND),
        Bt::InCombatFsm,
        Bt::MoveBehind(2.0),
    )
}
