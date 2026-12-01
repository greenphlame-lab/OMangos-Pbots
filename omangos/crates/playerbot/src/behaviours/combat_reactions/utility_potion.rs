//! Drink a utility potion (Free Action, Swiftness, Limited Invulnerability …) when fighting a player.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/generic/ClassStrategy.cpp
//! (`ClassPvpStrategy::InitCombatTriggers`: "random" → "free action potion", gated on the `pvp`
//! strategy every kit carries) and `actions/UseItemAction.h` (`UseFreeActionPotionAction::isUseful`):
//! level 20+, a player as the current target, and — outside a battleground — only half the time.
//! The pick is the host's `find_potion_in_bags(1)`, the bag's first utility potion, rather than
//! Free Action (5634) alone; the shared potion cooldown and the already-active aura still gate it.

use crate::Seq;
use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// upstream: `UseFreeActionPotionAction::isUseful`'s `bot->GetLevel() < 20`.
const MIN_LEVEL: u8 = 20;
/// `unit_kind` of a player.
const KIND_PLAYER: u8 = 1;

/// The `utility_potion` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "utility_potion",
        // Below the threat dumps (880) and the snare on a fleeing target (870), above waiting for
        // an attacker (860): a potion is worth less than shedding aggro or keeping a runner.
        placements: &[(Tree::CombatReactions, 865)],
        build: |_| {
            Node::new(Seq!(
                Bt::Custom(BehaviorLeaf {
                    label: "fighting_a_player",
                    handler: fighting_a_player,
                    display_text: None,
                }),
                Bt::UseUtilityPotion,
            ))
            .when(Bt::StrategyEnabled(StrategyFlags::PVP))
            // upstream's "random" trigger re-rolls every few seconds.
            .every(5_000)
        },
    }
}

/// upstream: `UseFreeActionPotionAction::isUseful`.
fn fighting_a_player<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.self_level() < MIN_LEVEL {
        return BtResult::Failure;
    }
    let Some(target) = ctx.current_target() else {
        return BtResult::Failure;
    };
    if ctx.interface.unit_kind(target) != KIND_PLAYER {
        return BtResult::Failure;
    }
    // `if (!bot->InBattleGround() && urand(0, 1)) return false;`
    if !ctx.interface.is_in_battleground() && ctx.interface.random_u32(0, 1) != 0 {
        return BtResult::Failure;
    }
    BtResult::Success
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

    const FREE_ACTION: ItemId = ItemId(5634);
    const TARGET: u64 = 9;

    /// A level-`level` bot with a Free Action potion fighting `TARGET` of unit kind `kind`.
    fn drinks(level: u8, kind: u8, in_bg: bool, roll: u32) -> bool {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.level = level;
        owned.snap.self_.in_combat = true;
        owned.snap.self_.current_target = TARGET;
        let mut world = MockWorld::builder()
            .random_default(roll)
            .build()
            .with_bag_potion(1, FREE_ACTION)
            .with_unit_kind(TARGET, kind);
        if in_bg {
            world = world.with_in_battleground();
        }
        owned.interface = world;
        owned
            .settings
            .strategies
            .get_mut(BotStateKind::Combat)
            .insert(StrategyFlags::PVP);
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
            .any(|e| matches!(e, MockEvent::UseItem { item, .. } if *item == FREE_ACTION))
    }

    #[test]
    fn a_bot_fighting_a_player_in_a_battleground_drinks_free_action() {
        assert!(drinks(40, KIND_PLAYER, true, 1));
    }

    #[test]
    fn outside_a_battleground_only_the_winning_coin_flip_drinks() {
        assert!(drinks(40, KIND_PLAYER, false, 0));
        assert!(!drinks(40, KIND_PLAYER, false, 1));
    }

    #[test]
    fn utility_potion_is_mounted_in_the_combat_tree() {
        let trees = crate::bot::init::build_bot_trees::<MockWorld>(
            PlayerClass::Rogue,
            PlayerSpec::RogueCombat,
        );
        assert!(format!("{:?}", trees.combat).contains("\"utility_potion\""));
    }

    #[test]
    fn no_utility_potion_against_a_mob_or_below_level_twenty() {
        assert!(!drinks(40, 0, true, 0));
        assert!(!drinks(19, KIND_PLAYER, true, 0));
    }
}
