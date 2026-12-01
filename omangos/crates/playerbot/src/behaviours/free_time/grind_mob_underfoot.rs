//! Opportunistic grind BEFORE travel: a bot travelling somewhere kills a grindable mob right in its
//! path instead of walking past it (travel was ordered ahead of grind, so a mob underfoot was
//! ignored). Gated tightly — only a mob within ~20yd, and never for a Town-purpose bot (heading in to
//! sell/repair, it shouldn't dawdle). For a Grind/Gather/Quest bot out in the world, swatting a mob in
//! its path reads as a real player and feeds the combat loop. `GrindMobUnderfoot` fails when nothing is
//! in reach, so this is transparent then and travel runs as before.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `grind_mob_underfoot` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "grind_mob_underfoot",
        placements: &[(Tree::FreeTime, 400)],
        build: |_| {
            Node::new(crate::world::grind::grind_subtree())
                .when(Bt::PurposeIsTown.not())
                .when(Bt::GrindMobUnderfoot)
        },
    }
}
