//! Masterless / bot-only group with alive members: wait up to 30s for a groupmate rez before releasing
//! spirit. (A human master is handled by `wait_for_master_rez`; this is the bot-only / no-human-master
//! case, which then falls through to release + corpse-run.)

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `wait_for_group_rez` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "wait_for_group_rez",
        placements: &[(Tree::DeathRecovery, 700)],
        build: |_| {
            Node::new(Bt::Noop) // Consume the tick — do nothing, just wait
                .when(Bt::HasAliveGroupMember)
                .when(Bt::DeadForLessThan(30_000))
        },
    }
}
