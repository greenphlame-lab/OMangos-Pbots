//! Accept a pending battleground queue invite so a queued bot ports into the BG, the way it already
//! auto-accepts resurrect / duel / trade prompts. Not gated on combat — a real player can accept the
//! port mid-fight — and the seam self-gates to Failure when there is no pending invite, so it is a
//! no-op the rest of the time. The 80s accept window makes a 2s poll ample. upstream: `PlayerBots`
//! `AcceptBattleGroundInvitationAction` (always-active BG-invite reaction).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `accept_bg_invite` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "accept_bg_invite",
        placements: &[(Tree::Maintenance, 240)],
        build: |_| Node::new(Bt::AcceptBgInvite).every(2_000),
    }
}
