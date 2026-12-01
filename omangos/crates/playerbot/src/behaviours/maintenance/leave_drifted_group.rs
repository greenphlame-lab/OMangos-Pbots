//! Periodically leave a drifted group (the `seldom` random trigger). Modelled as a long throttle:
//! upstream `RandomTrigger("seldom", 300)` fires ~1-in-300 per `RepeatDelay` (5000ms) check, i.e. a mean
//! ~25-minute interval. Same `isUseful` gate. upstream: `GroupStrategy` "seldom" → "leave far away".

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `leave_drifted_group` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "leave_drifted_group",
        placements: &[(Tree::Maintenance, 160)],
        build: |_| {
            Node::new(Bt::LeaveFarAwaySeldom)
                .when(Bt::InCombat.not())
                .every(1_500_000)
        },
    }
}
