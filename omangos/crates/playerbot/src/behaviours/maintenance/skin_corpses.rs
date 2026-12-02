//! Skinning is grind-driven: after a kill, when a skinnable corpse the bot can work sits nearby, it
//! walks up and skins it. Runs out of combat like gathering; `SkinCorpse` self-gates on the skinning
//! skill (a herbalist/miner with no skinning just falls through) and drives the approach + cast.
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

/// The `skin_corpses` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "skin_corpses",
        placements: &[(Tree::Maintenance, 90)],
        build: |_| {
            Node::new(Seq!(
                Bt::InCombatFsm.not(),
                Bt::HasGatheringSkill,
                Bt::SkinCorpse
            ))
            .moves_as(MoveClass::Loot)
            .when(Bt::HasOtherMaster.not())
        },
    }
}
