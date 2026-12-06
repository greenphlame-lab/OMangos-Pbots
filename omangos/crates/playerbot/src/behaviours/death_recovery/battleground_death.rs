//! Dying in a battleground: release at once, walk to the graveyard's spirit guide and wait in its
//! queue for the next Spirit Heal wave. No corpse run, no waiting on a groupmate or a master, and
//! never the instant spirit-healer revive the open world's give-up paths take — a battleground
//! graveyard has no Spirit Healer, only its owning side's guide, which revives every 30 seconds.
//! Live: bots "not releasing spirit in AB", "ressing instantly rather than waiting for the 30s
//! res", "ressing at a graveyard they don't own".
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/ReleaseSpiritAction.h
//! (`AutoReleaseSpiritAction::isUseful` — `if (bot->InBattleGround()) return true`) and
//! `SpiritHealerAction` (`CMSG_AREA_SPIRIT_HEALER_QUEUE` at a battleground's guide)

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `battleground_death` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "battleground_death",
        // Above every wait / corpse-run / spirit-healer arm; a pending resurrect (a priest's) is
        // still taken first.
        placements: &[(Tree::DeathRecovery, 890)],
        build: |_| {
            Node::new(Sel!(
                Seq!(Bt::IsGhost.not(), Bt::ReleaseSpirit),
                // Queue at the guide once beside it (the queue only ever waits for the wave).
                Bt::throttle(5_000, Bt::UseSpiritHealer),
                Bt::throttle(2_000, Bt::MoveToGraveyard),
                Bt::Noop,
            ))
            .when(Bt::InBattleground)
        },
    }
}
