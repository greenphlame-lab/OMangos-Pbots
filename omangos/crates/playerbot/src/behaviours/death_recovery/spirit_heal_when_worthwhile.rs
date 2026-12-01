//! Nothing to lose (ress sickness / gear nearly broken), dying in a loop (death count > 8), no corpse
//! left, or long dead? Spirit-heal. Use the healer if one is in range; otherwise WALK to the nearest
//! graveyard (where a spirit healer stands) — a ghost that was relocated away from its graveyard, or
//! whose corpse expired, has no healer beside it and would otherwise sit dead forever. A mastered bot
//! waits for its master. upstream: `ShouldSpiritHealerValue`.

use crate::Sel;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `spirit_heal_when_worthwhile` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "spirit_heal_when_worthwhile",
        placements: &[(Tree::DeathRecovery, 400)],
        build: |_| {
            Node::new(Sel!(
                Bt::throttle(5_000, Bt::UseSpiritHealer),
                Bt::throttle(3_000, Bt::MoveToGraveyard),
            ))
            .when(Bt::ShouldSpiritHealer)
        },
    }
}
