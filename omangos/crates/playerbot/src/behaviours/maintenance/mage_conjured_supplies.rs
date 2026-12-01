//! Mage: keep a mana gem conjured and ready (out of combat). `ConjureManaGem` self-gates to Failure
//! once one is carried, so this is transparent for non-mages and the already-stocked.

use crate::Sel;
use crate::bot::state::PlayerClass;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `mage_conjured_supplies` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "mage_conjured_supplies",
        placements: &[(Tree::Maintenance, 310)],
        build: |_| {
            Node::new(Sel!(
                Bt::throttle(30_000, Bt::ConjureManaGem),
                // Conjure a stack for a party member who has none (so GiveConjured can hand it over).
                Bt::throttle(15_000, Bt::ConjureForParty(true)),
                Bt::throttle(15_000, Bt::ConjureForParty(false)),
                // Share conjured food/water with party members who have none.
                Bt::throttle(15_000, Bt::GiveConjured(true)),
                Bt::throttle(15_000, Bt::GiveConjured(false)),
            ))
            .when(Bt::IsClass(PlayerClass::Mage))
            .when(Bt::InCombat.not())
        },
    }
}
