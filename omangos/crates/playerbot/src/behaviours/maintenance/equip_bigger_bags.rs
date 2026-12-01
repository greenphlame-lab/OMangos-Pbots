//! Put looted bags to use: equip any container bigger than what's in a bag slot (empty slots first),
//! so the bot stops cramming its small starter bags and then failing to loot — including quest items,
//! which `tick_loot` skips once bags are nearly full. Out of combat, throttled.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `equip_bigger_bags` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "equip_bigger_bags",
        placements: &[(Tree::Maintenance, 120)],
        build: |_| {
            Node::new(Bt::EquipBetterBags)
                .when(Bt::InCombat.not())
                .every(15_000)
        },
    }
}
