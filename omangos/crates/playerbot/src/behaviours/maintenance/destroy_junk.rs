//! Bags critically full (90 %+) and nothing left to sell: destroy the most expendable items to make
//! room, so a bot that loots out in the world keeps looting. Runs after the vendor run
//! (`sell_to_vendor`), so selling always wins when a vendor is in reach.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/generic/MaintenanceStrategy.cpp
//! (`MaintenanceStrategy::InitNonCombatTriggers`: "random" → "smart destroy item") and
//! `actions/DestroyItemAction.cpp` (`SmartDestroyItemAction::Execute`, the leaf
//! `Bt::SmartDestroyJunk`). Gated on the `maintenance` strategy, which `AiFactory` gives a bot with
//! no master or a bot master — a human's bot never destroys on its own.

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `destroy_junk` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "destroy_junk",
        // Just below `sell_to_vendor` (70): vendor first, destroy only what selling cannot clear.
        placements: &[(Tree::Maintenance, 65)],
        build: |_| {
            Node::new(Bt::SmartDestroyJunk)
                .when(Bt::StrategyEnabled(StrategyFlags::MAINTENANCE))
                .when(Bt::InCombat.not())
                // upstream's "random" trigger; the leaf self-fails below 90 % bag use.
                .every(10_000)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::settings::{BotStateKind, KitContext};
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use crate::engine::behaviour::Kit;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{BotInventoryItem, ItemId, MockEvent, MockWorld};

    const GREY: u32 = 2_934;

    /// Run the behaviour for a bot with `bag_pct` of its bags used, carrying one grey item, its only
    /// interest greys (`real_master`). Returns what it destroyed.
    fn destroyed(bag_pct: u8, maintenance: bool) -> Vec<ItemId> {
        let mut owned = TestCtxOwned::new();
        owned.interface = MockWorld::builder()
            .inventory_items(vec![BotInventoryItem {
                item_id: GREY,
                count: 1,
                quality: 0,
                ..Default::default()
            }])
            .has_real_player_master(true)
            .build();
        owned.snap.bag_space_pct = bag_pct;
        if maintenance {
            owned
                .settings
                .strategies
                .get_mut(BotStateKind::NonCombat)
                .insert(StrategyFlags::MAINTENANCE);
        }
        let tree = (behaviour::<MockWorld>().build)(&Kit::new(
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
        ))
        .into_bt();
        let _ = tree.tick(&mut owned.ctx());
        owned
            .interface
            .events()
            .iter()
            .filter_map(|e| match e {
                MockEvent::DestroyItem { item } => Some(*item),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn full_bags_destroy_the_grey() {
        assert_eq!(destroyed(95, true), vec![ItemId(GREY)]);
    }

    #[test]
    fn bags_with_room_keep_everything() {
        assert!(destroyed(80, true).is_empty());
    }

    #[test]
    fn without_the_maintenance_strategy_nothing_is_destroyed() {
        assert!(destroyed(95, false).is_empty());
    }

    #[test]
    fn a_free_bot_has_maintenance_and_a_humans_bot_does_not() {
        let kit = |ctx| {
            crate::bot::init::kit_strategies_for(
                PlayerClass::Hunter,
                PlayerSpec::HunterSurvival,
                ctx,
            )
        };
        assert!(
            kit(KitContext::Ungrouped).has(BotStateKind::NonCombat, StrategyFlags::MAINTENANCE)
        );
        assert!(
            !kit(KitContext::HumanGroup)
                .get(BotStateKind::NonCombat)
                .contains(StrategyFlags::MAINTENANCE)
        );
    }

    #[test]
    fn destroy_junk_is_mounted_in_the_maintenance_tree() {
        let trees = crate::bot::init::build_bot_trees::<MockWorld>(
            PlayerClass::Mage,
            PlayerSpec::MageArcane,
        );
        assert!(format!("{:?}", trees.maintenance).contains("\"destroy_junk\""));
    }
}
