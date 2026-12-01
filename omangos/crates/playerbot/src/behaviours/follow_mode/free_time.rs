//! Everything in [`Tree::FreeTime`] is self-directed — the random-bot autonomy a free bot fills its
//! time with. A bot in a real player's group does NONE of it (the design-strict human-group kit,
//! `KitContext::HumanGroup`): when it cannot follow (the master is somewhere the travel executor cannot
//! route) it waits rather than going off to quest or grind. An explicit `grind` / `quest` / `rpg` MODE
//! still works — those are separate behaviours in [`Tree::Modes`].

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `free_time` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "free_time",
        placements: &[(Tree::FollowMode, 100)],
        build: |kit| Node::new(kit.tree(Tree::FreeTime)).when(Bt::ServesHumanGroup.not()),
    }
}
