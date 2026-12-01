//! Pet attack: send the hunter/warlock pet at the bot's current target (`PlayerBots` `AttackAction`).
//! Optional so it never blocks the rotation; throttled because the C++ side only needs an occasional
//! re-issue (it skips when the pet is already on that victim). Without this a `REACT_DEFENSIVE` pet
//! ignores a mob the bot pulled at range.

use crate::Seq;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `pet_attack` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "pet_attack",
        placements: &[(Tree::CombatPipeline, 300)],
        build: |_| {
            Node::new(Bt::Optional(Box::new(Bt::throttle(
                1_000,
                Seq!(Bt::IsPetClass, Bt::HasPet, Bt::PetAlive, Bt::PetAttack),
            ))))
        },
    }
}
