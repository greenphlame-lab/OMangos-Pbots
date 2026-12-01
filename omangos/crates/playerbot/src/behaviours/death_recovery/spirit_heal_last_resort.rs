//! Last resort (long dead / corpse unreachable): res at a healer in range, else walk to the nearest
//! graveyard so a healer comes into range.

use crate::Sel;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `spirit_heal_last_resort` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "spirit_heal_last_resort",
        placements: &[(Tree::DeathRecovery, 200)],
        build: |_| {
            Node::new(Sel!(
                Bt::throttle(30_000, Bt::UseSpiritHealer),
                Bt::throttle(3_000, Bt::MoveToGraveyard),
            ))
        },
    }
}
