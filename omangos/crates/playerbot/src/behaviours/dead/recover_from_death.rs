//! Death handling — wait for rez, corpse run, spirit healer ([`Tree::DeathRecovery`]). Always succeeds
//! (`idle` is its last resort).
//!
//! `PlayerBots` behaviour (`ReleaseSpiritAction.h:78-119`):
//! - If in party with alive members: wait ~30s for resurrection before releasing.
//! - Spirit healer: only after many deaths, or dead > 10 min.
//! - Accept pending resurrect immediately.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use playerbot_world::World;

/// The `recover_from_death` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "recover_from_death",
        placements: &[(Tree::Dead, 100)],
        build: |kit| Node::new(kit.tree(Tree::DeathRecovery)),
    }
}
