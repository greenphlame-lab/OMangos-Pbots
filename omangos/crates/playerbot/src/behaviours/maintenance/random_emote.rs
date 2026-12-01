//! Idle liveliness: a free bot plays an occasional social emote (wave/dance/cheer…) so it reads as alive
//! instead of standing frozen — upstream's always-on `emote` strategy (`random → emote`, the frequent
//! one). Gated out of combat; the per-bot throttle starts when each bot first reaches this node, so a
//! crowd desynchronizes rather than emoting in lockstep. upstream: `EmoteStrategy`
//! (`strategy/generic/EmoteStrategy.cpp`).

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `random_emote` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "random_emote",
        placements: &[(Tree::Maintenance, 30)],
        build: |_| {
            Node::new(Bt::RandomEmote)
                .when(Bt::InCombat.not())
                .every(30_000)
        },
    }
}
