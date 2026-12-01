//! Classic LFG: click a meeting stone in reach to queue for its dungeon — the bot-side join the
//! manager's `fill_lfg_queues` nudge resolves into, and the always-on path for a bot that wandered up
//! to a stone on its own. Out of combat; the seam self-gates to Failure when no stone is in reach (or
//! the bot is outside its level band), so it is a no-op the rest of the time. upstream: `PlayerBots`
//! `LfgJoinAction::JoinLFG` (`MANGOSBOT_ZERO` meeting-stone path).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `use_meeting_stone` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "use_meeting_stone",
        placements: &[(Tree::Maintenance, 230)],
        build: |_| {
            Node::new(Bt::UseMeetingStone)
                .when(Bt::InCombat.not())
                .every(10_000)
        },
    }
}
