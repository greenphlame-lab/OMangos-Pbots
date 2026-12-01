//! Untick needless at-war flags so neutral/unfriendly factions' guards stop hunting the bot. Gated
//! behind the `nowar` strategy exactly like upstream `NoWarStrategy` (a toggle strategy, never in the
//! default set) — off by default, fires only when a master/config enables it. Out of combat; the seam
//! self-gates (no-op when nothing is needlessly at war).

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `clear_needless_war` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "clear_needless_war",
        placements: &[(Tree::Maintenance, 200)],
        build: |_| {
            Node::new(Bt::ClearNeedlessWar)
                .when(Bt::InCombat.not())
                .when(Bt::StrategyEnabled(StrategyFlags::NOWAR))
                .every(60_000)
        },
    }
}
