//! The class rotation (the main event), [`Tree::CombatRotation`]. Always runs so healers can heal out
//! of combat and DPS can use their rotation in combat. Non-tank DPS pause when about to pull aggro
//! (>90% of tank threat) — the `threat_dump` reaction handles classes with dumps (Fade, Feign, Vanish);
//! for everyone else, skipping the rotation for one tick lets natural threat decay work.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use playerbot_world::World;

/// The `rotate` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "rotate",
        placements: &[(Tree::CombatPipeline, 100)],
        build: |kit| Node::new(kit.tree(Tree::CombatRotation)),
    }
}
