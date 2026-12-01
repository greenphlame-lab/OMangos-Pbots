//! Dispel party debuffs (healer/dispel classes only).

use crate::Sel;
use crate::bot::state::PlayerClass;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `dispel` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "dispel",
        placements: &[(Tree::CombatReactions, 920)],
        build: |_| {
            Node::new(Bt::DispelParty)
                .when(Sel!(
                    Bt::IsClass(PlayerClass::Priest),
                    Bt::IsClass(PlayerClass::Paladin),
                    Bt::IsClass(PlayerClass::Druid),
                    Bt::IsClass(PlayerClass::Mage),
                    Bt::IsClass(PlayerClass::Shaman),
                ))
                .every(1_000)
        },
    }
}
