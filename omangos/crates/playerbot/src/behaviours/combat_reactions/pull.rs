//! A pull in progress owns the bot: walk to range, fire, hold or walk back — ahead of the leash, the
//! coordinator's holds, targeting and the rotation, so none of them moves or retargets it until the
//! pull ends (upstream `PullMultiplier`). Transparent without a pull.
//!
//! While the bot has a pull to make (`pull`, `pull back`, `pull rti`, the dungeon coordinator's paced
//! pull), `Bt::Pull` runs it and nothing else moves or retargets the bot: its moves are classed
//! [`MoveClass::Commanded`], so even a movement request issued elsewhere this tick (the encounter
//! overlay, a coordinator hold) cannot pre-empt it. upstream: `PullStrategy` + its `PullMultiplier`, and
//! the `pull back` strategy's return to the pull position.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::{MoveClass, World};

/// The `pull` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "pull",
        placements: &[(Tree::CombatReactions, 970)],
        build: |_| Node::new(Bt::Pull).moves_as(MoveClass::Commanded),
    }
}
