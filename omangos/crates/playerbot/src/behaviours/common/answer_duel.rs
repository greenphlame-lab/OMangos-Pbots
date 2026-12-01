//! Answer a duel request: accept when the `duel` strategy is on, otherwise decline. Runs in combat and
//! out of it (a request can arrive either way).

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `answer_duel` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "answer_duel",
        placements: &[(Tree::Combat, 300), (Tree::World, 650)],
        build: |_| {
            Node::new(Sel!(
                Seq!(
                    Bt::StrategyEnabled(StrategyFlags::DUEL),
                    Bt::AcceptDuelRequest
                ),
                Bt::DeclineDuelRequest,
            ))
            .when(Bt::DuelRequested)
        },
    }
}
