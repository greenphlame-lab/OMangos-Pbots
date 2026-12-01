//! Resurrect dead party/raid members (class-appropriate). In the World tree this is the highest
//! out-of-combat priority after the coordinator's CC, so healers rez before buffing or drinking; in
//! combat it is one of the reactions (a battle rez).

use crate::Sel;
use crate::bot::state::PlayerClass;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `resurrect_party` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "resurrect_party",
        placements: &[(Tree::CombatReactions, 890), (Tree::World, 900)],
        build: |_| {
            Node::new(Bt::ResurrectParty)
                .when(Sel!(
                    Bt::IsClass(PlayerClass::Priest),
                    Bt::IsClass(PlayerClass::Paladin),
                    Bt::IsClass(PlayerClass::Druid),
                    Bt::IsClass(PlayerClass::Shaman),
                ))
                .every(5_000)
        },
    }
}
