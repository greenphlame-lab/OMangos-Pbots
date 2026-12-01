//! Interrupt enemy casts (class-appropriate). Prefers silencing an enemy *healer* (a nearby off-target
//! enemy casting a positive spell) over interrupting the current target's cast — the upstream "kick on
//! enemy healer" runs at a higher interrupt priority than the plain kick.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `interrupt` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "interrupt",
        placements: &[(Tree::CombatReactions, 940)],
        build: |_| {
            Node::new(Sel!(
                Bt::InterruptEnemyHealer,
                Seq!(Bt::TargetCastingInterruptible, Bt::Interrupt),
            ))
            .every(500)
        },
    }
}
