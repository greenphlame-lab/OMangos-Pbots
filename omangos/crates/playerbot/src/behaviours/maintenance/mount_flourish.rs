//! Mounted idle flourish: occasionally play the mount's special animation, like a real player rearing
//! their mount at a flight master. upstream `EmoteStrategy` "random" → "mount anim"; gated behind `emote`
//! (default-on). `MountAnim` self-gates on mounted && standing still.

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `mount_flourish` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "mount_flourish",
        placements: &[(Tree::Maintenance, 180)],
        build: |_| {
            Node::new(Bt::MountAnim)
                .when(Bt::InCombat.not())
                .when(Bt::StrategyEnabled(StrategyFlags::EMOTE))
                .when(Bt::throttle(8_000, Bt::RandomChance(20)))
        },
    }
}
