//! Looting — approach and loot nearby corpses, out of combat, when auto-loot is on.
//!
//! Gear upgrades are EVENT-DRIVEN, not polled here. Receiving an item queues a `BotEvent::ItemReceived`
//! whose handler runs one strict-upgrade equip pass + re-enchant (bot/tick.rs `process_events`;
//! docs/design/bot-event-driven-brain.md §8 Round 1). The old
//! `Seq!(InCombat.not(), throttle(5_000, AutoEquipUpgrades), EnchantEquipment)` that lived next to this
//! re-scanned bags every 5 s and — together with the skinning-knife swap — ping-ponged a grouped bot's
//! weapon forever. It is DELETED, not throttled: the polling was the disease.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::engine::bt::Setting;
use playerbot_world::World;

/// The `loot_corpses` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "loot_corpses",
        placements: &[(Tree::Maintenance, 110)],
        build: |_| {
            Node::new(Bt::LootNearest)
                .when(Bt::InCombatFsm.not())
                .when(Bt::SettingEnabled(Setting::AutoLoot))
                .every(2_000)
        },
    }
}
