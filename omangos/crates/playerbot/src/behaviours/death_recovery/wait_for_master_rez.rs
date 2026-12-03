//! Grouped under a REAL-PLAYER master: hold still — a corpse waiting for its master's (battle-)rez, NOT
//! a ghost sprinting laps around the graveyard (jarring next to a master who's trying to rez it — "if
//! he is waiting for revive he should just stand still and not run around"). It waits in place until
//! either the rez lands (`accept_resurrect`) or it has waited long enough to give up, at which point it
//! spirit-heals IN PLACE (`spirit_resurrect` revives a standing corpse — no ghost/corpse-run needed).
//! The give-up itself lives in `ShouldSpiritHealer`, which for a mastered bot returns Success only past
//! the corpse-run give-up window. So a mastered bot never releases or corpse-runs: it stands, then
//! teleport/revives. This also unsticks a bot invited to a group while ALREADY dead mid-run — it stops
//! and waits instead of running on.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `wait_for_master_rez` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "wait_for_master_rez",
        placements: &[(Tree::DeathRecovery, 800)],
        build: |_| {
            Node::new(Sel!(
                Seq!(
                    Bt::ShouldSpiritHealer,
                    Bt::throttle(5_000, Bt::UseSpiritHealer)
                ),
                Bt::Noop, // still waiting for the master — stand still, claim the tick
            ))
            // Silvermoon: a real player's own character on Auto (`.bot self`) is its own master
            // (`HasMaster == true`), so gating on `HasMaster` trapped it dead forever waiting for
            // itself to rez instead of releasing spirit and running back to its corpse.
            .when(Bt::HasOtherMaster)
        },
    }
}
