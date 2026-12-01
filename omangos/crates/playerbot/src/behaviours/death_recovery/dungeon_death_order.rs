//! Dead in a bot-led dungeon run (design §16 D27): the coordinator decides. With a groupmate up
//! who can resurrect, the bot stays a corpse for the rez; with nobody, it releases, and the ghost
//! runs back in (`run_back_to_corpse`). Above the mastered bot's wait-for-master (which would stand
//! a corpse still forever while its master tanks on) and below accepting a rez that has arrived.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `dungeon_death_order` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "dungeon_death_order",
        placements: &[(Tree::DeathRecovery, 860)],
        build: |_| Node::new(Bt::DungeonDeathOrder),
    }
}
