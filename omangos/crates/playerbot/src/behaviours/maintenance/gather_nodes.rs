//! Gathering — mining, herbalism: find nearby gatherable nodes and collect them while out of combat.
//!
//! `GatherNode` runs EVERY tick (no throttle): it must continuously drive the final approach to the
//! real node's gameobject and gather it, or the maintenance selector falls through to the Follow-mode
//! travel node, which pulls the bot back toward the (approximate, often ~10y-off) travel-index point —
//! so the bot circles NEXT TO the herb it's standing on without ever gathering it. `tick_gather` holds
//! the bot on a running gather cast and self-limits with an approach timeout, so ticking it every frame
//! is safe.
//!
//! Gather/skin are the other half of the weapon thrash `loot_corpses` describes — they equip a
//! skinning knife to work a node. A commanded/grouped bot must never do that: it serves its master and
//! does no autonomous economy (the pivot in docs/design/bot-role-and-raid-coordination.md). So each is
//! gated behind having no master, as independent behaviours (a bot with a master falls through both).
//! A player's own character on Auto (`.bot self`) is its own master and still gathers and skins in
//! passing, as on Silvermoon.

use crate::Seq;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::{MoveClass, World};

/// The `gather_nodes` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "gather_nodes",
        placements: &[(Tree::Maintenance, 100)],
        build: |_| {
            Node::new(Seq!(
                Bt::InCombatFsm.not(),
                Bt::HasGatheringSkill,
                Bt::GatherNode
            ))
            .moves_as(MoveClass::Loot)
            .when(Bt::HasOtherMaster.not())
        },
    }
}
