//! Return any items a real player mailed the bot back to that player. Gated like upstream's
//! `CheckMailAction::isUseful`: a commanded bot (it has a master) and a bot in a battleground skip this
//! housekeeping. upstream: `CheckMailAction::isUseful`.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `return_mail` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "return_mail",
        placements: &[(Tree::Maintenance, 140)],
        build: |_| {
            Node::new(Bt::CheckMail)
                .when(Bt::HasMaster.not())
                .when(Bt::InBattleground.not())
                .every(10_000)
        },
    }
}
