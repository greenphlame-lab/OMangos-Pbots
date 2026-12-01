//! A bot-led dungeon run (design §16 D27): the leading tank walks to the coordinator's lead spot —
//! the next pack's pull spot, or the regroup spot after a death — and holds it while the group
//! gets ready. It only claims the movement (coordinator class beats the follow below) and always
//! falls through; the pull comes as the coordinator's `PullOrder`.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `lead_the_way` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "lead_the_way",
        placements: &[(Tree::World, 610)],
        build: |_| Node::new(Bt::LeadTheWay),
    }
}
