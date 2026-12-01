//! Flee on an explicit `flee` command, or — under `StrategyFlags::FLEE` — on upstream's panic /
//! out-numbered triggers (the latter never in a dungeon, a raid group or a real player's group) or the
//! `flee_hp_pct` backstop; see `Bt::ShouldFlee`. The flight runs `[playerbots.distance] flee` yards out
//! (`Bt::FleeFromCombat`). Both read live settings / config, so thresholds re-tune at runtime without
//! rebuilding the tree.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `flee` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "flee",
        placements: &[(Tree::CombatReactions, 1000)],
        build: |_| Node::new(Bt::FleeFromCombat).when(Bt::ShouldFlee),
    }
}
