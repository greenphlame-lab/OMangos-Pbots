//! Warlock: keep a soulstone created (out of combat), then hand it to a healer/tank ally for res
//! insurance. Each leaf self-gates to Failure when nothing to do.

use crate::Sel;
use crate::bot::state::PlayerClass;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `warlock_soulstones` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "warlock_soulstones",
        placements: &[(Tree::Maintenance, 300)],
        build: |_| {
            Node::new(Sel!(
                Bt::throttle(30_000, Bt::CreateSoulstone),
                Bt::throttle(10_000, Bt::SoulstoneAlly),
            ))
            .when(Bt::IsClass(PlayerClass::Warlock))
            .when(Bt::InCombat.not())
        },
    }
}
