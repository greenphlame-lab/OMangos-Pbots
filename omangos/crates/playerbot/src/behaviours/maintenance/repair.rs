//! Repair behaviour — find a repair NPC and repair all equipment, out of combat, when auto-repair is
//! on.

use crate::Sel;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::engine::bt::Setting;
use playerbot_world::World;

/// The `repair` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "repair",
        placements: &[(Tree::Maintenance, 50)],
        build: |_| {
            Node::new(Bt::RepairEquipment)
                .when(Bt::InCombat.not())
                .when(Bt::SettingEnabled(Setting::AutoRepair))
                // Repair when the gear is broadly worn (average <30%) OR when a single item is near-broken
                // (<10%) even though the average looks fine — a dead weapon does almost no damage and makes
                // the bot look bugged.
                .when(Sel!(
                    Bt::DurabilityBelow(0.30),
                    Bt::LowestItemDurabilityBelow(0.10)
                ))
                .every(60_000)
        },
    }
}
