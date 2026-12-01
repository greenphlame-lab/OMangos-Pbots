//! Drink a buff potion or elixir the bot carries, out of combat, unless its aura is already up.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/generic/ConsumableStrategy.cpp
//! (`ConsumableStrategy::InitNonCombatTriggers`: "very often" → "use consumable") and
//! `actions/UseConsumableAction.cpp` (`UseConsumableAction::isUseful` / `isPossible` / `Execute`):
//! never in combat, on a taxi or in a battleground, not below level 5, not while casting, not with
//! the item cheat, and never re-applying an aura the bot already has. The pick is the host's
//! `find_potion_in_bags(0)` (a non-restorative, non-utility potion or elixir), not upstream's
//! role-weighted flask/elixir/food-buff scoring.
//!
//! Gated on the `consumables` strategy, which upstream leaves to a master's `+consumables` and every
//! bot here has by default (D25 §6) — `-consumables` turns it off.

use crate::Seq;
use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// Below this level a bot does not use consumables. upstream: `UseConsumableAction::isUseful`'s
/// `bot->GetLevel() < 5`.
const MIN_LEVEL: u8 = 5;

/// The `use_consumables` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "use_consumables",
        // With the self-buff upkeep (stances, aspects, auras): after the group buffs are up.
        placements: &[(Tree::Maintenance, 345)],
        build: |_| {
            Node::new(Seq!(
                Bt::Custom(BehaviorLeaf {
                    label: "consumable_useful",
                    handler: consumable_useful,
                    display_text: None,
                }),
                Bt::HasBuffPotionAvailable,
                Bt::UseBuffPotion,
            ))
            .when(Bt::StrategyEnabled(StrategyFlags::CONSUMABLES))
            .when(Bt::InCombat.not())
            // upstream's "very often" trigger.
            .every(5_000)
        },
    }
}

/// upstream: `UseConsumableAction::isUseful` + `isPossible` + `Execute`'s `IsNonMeleeSpellCasted`
/// bail.
fn consumable_useful<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let useful = ctx.self_level() >= MIN_LEVEL
        && !ctx.self_on_taxi()
        && !ctx.self_is_casting()
        && !ctx.self_is_channeling()
        && !ctx.interface.is_in_battleground()
        && ctx.interface.bot_cheat_mask() & crate::factory::BOT_CHEAT_ITEM == 0;
    if useful {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::settings::BotStateKind;
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use crate::engine::behaviour::Kit;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{ItemId, MockEvent, MockWorld};

    const ELIXIR: ItemId = ItemId(2457);

    fn drinks(level: u8, world: MockWorld) -> bool {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.level = level;
        owned.interface = world;
        owned
            .settings
            .strategies
            .get_mut(BotStateKind::NonCombat)
            .insert(StrategyFlags::CONSUMABLES);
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
            .any(|e| matches!(e, MockEvent::UseItem { item, .. } if *item == ELIXIR))
    }

    fn with_elixir() -> MockWorld {
        MockWorld::builder().build().with_bag_potion(0, ELIXIR)
    }

    #[test]
    fn a_bot_drinks_the_elixir_it_carries_out_of_combat() {
        assert!(drinks(20, with_elixir()));
    }

    /// An elixir whose aura the bot already wears is not drunk again (upstream's
    /// `HasAnyCandidateAura` skip) — it lasts an hour, a re-use only wastes it.
    #[test]
    fn a_bot_does_not_redrink_an_active_elixir() {
        use crate::itempool::manager::ItemPoolManager;
        use playerbot_world::{BotAuraInfo, BotItemProtoSpellRef, BotItemPrototype, MockItemWorld};
        const ELIXIR_AURA: u32 = 3_166;
        let mut mgr = ItemPoolManager::new();
        let mut proto = BotItemPrototype {
            item_id: ELIXIR.raw(),
            ..Default::default()
        };
        if let Some(first) = proto.spells.first_mut() {
            *first = BotItemProtoSpellRef {
                spell_id: i32::try_from(ELIXIR_AURA).expect("small id"),
                ..Default::default()
            };
        }
        mgr.prototypes.push(proto);
        crate::itempool::host::install_state_for_test(
            mgr,
            std::sync::Arc::new(MockItemWorld::new()),
        );
        let aura = BotAuraInfo {
            spell_id: ELIXIR_AURA,
            duration_ms: 3_600_000,
            max_duration_ms: 3_600_000,
            stacks: 1,
            is_mine: true,
            is_harmful: false,
            is_passive: false,
        };
        let world = MockWorld::builder()
            .aura(1, aura)
            .build()
            .with_bag_potion(0, ELIXIR);
        let redrinks = drinks(20, world);
        crate::itempool::host::shutdown();
        assert!(!redrinks);
    }

    #[test]
    fn a_level_four_bot_keeps_its_elixir() {
        assert!(!drinks(4, with_elixir()));
    }

    #[test]
    fn no_elixir_in_a_battleground() {
        assert!(!drinks(20, with_elixir().with_in_battleground()));
    }

    #[test]
    fn use_consumables_is_mounted_in_the_maintenance_tree() {
        let trees = crate::bot::init::build_bot_trees::<MockWorld>(
            PlayerClass::Priest,
            PlayerSpec::PriestHoly,
        );
        assert!(format!("{:?}", trees.maintenance).contains("\"use_consumables\""));
    }

    #[test]
    fn every_bot_kit_carries_the_consumables_strategy() {
        let set = crate::bot::init::kit_strategies_for(
            PlayerClass::Mage,
            PlayerSpec::MageFire,
            crate::bot::settings::KitContext::HumanGroup,
        );
        assert!(set.has(BotStateKind::NonCombat, StrategyFlags::CONSUMABLES));
    }
}
