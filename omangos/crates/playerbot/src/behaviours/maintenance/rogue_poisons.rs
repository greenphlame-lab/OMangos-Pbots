//! Class-prefs upkeep. Rogue: keep the configured weapon poisons on, out of combat — the poison
//! counterpart of `shaman_imbues`. Self-filters by class.
//!
//! This is the fix for rogues never poisoning their weapons: the leaf lived only in the rogue
//! spec's `world_tree`, which no tree ever mounted (a class kit contributes only its combat
//! rotation). upstream: classic/src/modules/PlayerBots/playerbot/strategy/rogue/RogueStrategy.cpp
//! (`RoguePoisonsPveStrategy::InitNonCombatTriggers`: "apply instant poison main hand" / "… off
//! hand", the non-combat `poisons` strategy every rogue gets from `AiFactory`).

use crate::bot::state::PlayerClass;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use playerbot_world::World;

/// The `rogue_poisons` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "rogue_poisons",
        // Beside the shaman's imbues (320): self-upkeep before the group buffs settle.
        placements: &[(Tree::Maintenance, 325)],
        build: |_| {
            Node::new(Bt::ApplyPoisons)
                .when(Bt::IsClass(PlayerClass::Rogue))
                .when(Bt::InCombat.not())
                // Applying a poison is a three-second use; moving would cancel it.
                .when(Bt::IsMoving.not())
                // upstream's `ApplyPoisonTrigger` interval (5 s).
                .every(5_000)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::class_prefs::ClassPrefs;
    use crate::bot::state::PlayerSpec;
    use crate::engine::behaviour::Kit;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{BotInventoryItem, ItemId, MockEvent, MockUnit, MockWorld};

    /// Instant Poison III and Deadly Poison II.
    const INSTANT_III: u32 = 6950;
    const INSTANT_I: u32 = 6947;
    const DEADLY_II: u32 = 2893;
    const SHAMAN: u64 = 30;

    fn carried(id: u32) -> BotInventoryItem {
        BotInventoryItem {
            item_id: id,
            count: 5,
            ..Default::default()
        }
    }

    /// One tick for a level-40 rogue with `world`; the poison uses it issued, as `(item, hand)`.
    fn applied(world: MockWorld) -> Vec<(ItemId, u8)> {
        applied_in_party(world, &[])
    }

    fn applied_in_party(world: MockWorld, party: &[u64]) -> Vec<(ItemId, u8)> {
        let mut owned = TestCtxOwned::new();
        owned.snap.group_size = u8::try_from(party.len()).expect("small party");
        for (slot, &member) in owned.snap.group_members.iter_mut().zip(party) {
            *slot = member;
        }
        owned.snap.self_.level = 40;
        owned.snap.self_.class_id = 4;
        owned.settings.class_prefs =
            ClassPrefs::default_for(PlayerClass::Rogue, PlayerSpec::RogueCombat);
        owned.interface = world;
        let tree = (behaviour::<MockWorld>().build)(&Kit::new(
            PlayerClass::Rogue,
            PlayerSpec::RogueCombat,
        ))
        .into_bt();
        let mut ctx = owned.ctx();
        ctx.class = PlayerClass::Rogue;
        let _ = tree.tick(&mut ctx);
        owned
            .interface
            .events()
            .iter()
            .filter_map(|e| match e {
                MockEvent::UseItemOnWeapon { item, hand } => Some((*item, *hand)),
                _ => None,
            })
            .collect()
    }

    fn rogue_carrying(items: Vec<BotInventoryItem>) -> playerbot_world::MockWorldBuilder {
        MockWorld::builder().inventory_items(items)
    }

    #[test]
    fn an_idle_rogue_poisons_its_main_hand_with_its_best_instant_poison() {
        let got = applied(
            rogue_carrying(vec![
                carried(INSTANT_I),
                carried(INSTANT_III),
                carried(DEADLY_II),
            ])
            .build(),
        );
        assert_eq!(got, vec![(ItemId(INSTANT_III), 0)]);
    }

    #[test]
    fn a_poisoned_main_hand_moves_on_to_the_off_hand() {
        let got = applied(
            rogue_carrying(vec![carried(INSTANT_III), carried(DEADLY_II)])
                .build()
                .with_enchanted_weapon(0),
        );
        assert_eq!(got, vec![(ItemId(DEADLY_II), 1)]);
    }

    #[test]
    fn a_rogue_without_poisons_applies_nothing() {
        assert!(applied(rogue_carrying(Vec::new()).build()).is_empty());
    }

    /// upstream `ApplyPoisonAction::isUseful`: a shaman above 32 in the party has the main hand.
    #[test]
    fn a_windfury_shaman_in_the_party_keeps_the_main_hand_free() {
        let shaman = MockUnit {
            class_id: 7,
            level: 40,
            is_alive: true,
            ..MockUnit::default()
        };
        let world = rogue_carrying(vec![carried(INSTANT_III), carried(DEADLY_II)])
            .unit(SHAMAN, shaman)
            .build();
        assert_eq!(
            applied_in_party(world, &[SHAMAN]),
            vec![(ItemId(DEADLY_II), 1)]
        );
    }

    #[test]
    fn rogue_poisons_is_mounted_in_the_maintenance_tree() {
        let trees = crate::bot::init::build_bot_trees::<MockWorld>(
            PlayerClass::Rogue,
            PlayerSpec::RogueAssassination,
        );
        assert!(format!("{:?}", trees.maintenance).contains("ApplyPoisons"));
    }
}
