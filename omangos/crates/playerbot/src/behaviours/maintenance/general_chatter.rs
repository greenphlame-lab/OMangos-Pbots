//! Channel chatter (design D24): now and then a free bot posts a suggestion — a dungeon of its level
//! in `LookingForGroup`, a reagent or a trade good in Trade, a social line in General
//! (upstream `SuggestWhatToDoAction`). `crate::suggest::broadcast` posts only in a zone a human is
//! in and never more than one line per channel per zone per `[playerbots.town_life]` interval, so a
//! zone full of bots reads as a busy channel, not spam. A bot in a group with a human (the
//! design-strict human-group kit) does not chatter.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `general_chatter` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "general_chatter",
        placements: &[(Tree::Maintenance, 40)],
        build: |_| {
            // upstream's "often" trigger: checked every `AiPlayerbot.RepeatDelay` (5 s), firing one
            // time in five; `suggest::broadcast` then applies each action's own gate.
            Node::new(Bt::BroadcastChatter)
                .when(Bt::InCombat.not())
                .when(Bt::ServesHumanGroup.not())
                .every(crate::suggest::OFTEN_CHECK_MS)
        },
    }
}
