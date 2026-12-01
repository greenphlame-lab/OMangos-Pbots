//! React to a real player opening a trade and gifting gold: accept the fair offer and build up a
//! trade-familiarity discount with that player (what `HireAction` reads). Out of combat; self-gates to
//! Failure when no player trade is pending, so it's a no-op the rest of the time. upstream:
//! `TradeStatusAction` (the bot's reaction to `TRADE_STATUS_TRADE_ACCEPT`).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `accept_trade` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "accept_trade",
        placements: &[(Tree::Maintenance, 220)],
        build: |_| {
            Node::new(Bt::AcceptTradeRequest)
                .when(Bt::InCombat.not())
                .every(2_000)
        },
    }
}
