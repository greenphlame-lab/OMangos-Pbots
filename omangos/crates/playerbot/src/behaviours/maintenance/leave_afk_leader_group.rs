//! Leave a group whose leader has gone AFK (the leader-is-afk trigger, checked every ~10s like
//! upstream's `Trigger(..., 10)`). The leaf self-gates on `LeaveFarAwayAction::isUseful`, so a bot
//! making progress in a level-matched group stays. upstream: `GroupStrategy` "leader is afk" → "leave
//! far away".
//!
//! Auto-forming parties by proximity (upstream `GroupStrategy` "invite nearby", `FormPartyNearby`) is
//! DISABLED and has no behaviour: proximity alone is not a reason to group — bots must group for a
//! *purpose* (a dungeon/shared objective), not just to be in a group. Left on, a crowded hub (e.g. a
//! starting zone) had grouping-inclined bots recruit idle neighbours into aimless parties; being in any
//! party flips `autonomous` off, and the pairs then deadlocked on mutual `FollowLeader` — freezing the
//! whole population instead of grinding/travelling. Purposeful grouping (LFG/dungeon) is a separate
//! path and unaffected; a leader-led purposeful party is the planned replacement.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `leave_afk_leader_group` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "leave_afk_leader_group",
        placements: &[(Tree::Maintenance, 170)],
        build: |_| {
            Node::new(Bt::LeaveFarAwayAfk)
                .when(Bt::InCombat.not())
                .every(10_000)
        },
    }
}
