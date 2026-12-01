//! Follow the master (masterless bots self-fail and fall through).
//!
//! NOTE: following a master through an instance portal is NOT a behaviour here. A portal is a
//! transport modality like a boat or a taxi, so it is planned as a `Leg::Portal` by the core travel
//! executor (`bot_travel_exec`) and driven deterministically — the BT only sets the target via
//! `Follow`. A BT leaf re-deciding it every tick is exactly the pattern that made travel oscillate.
//! upstream: `ReachAreaTriggerAction`, now core.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `follow_master` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "follow_master",
        placements: &[(Tree::FollowMode, 300)],
        build: |_| Node::new(Bt::Follow),
    }
}
