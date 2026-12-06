//! CC adds on the `cc` strategy: the bot's class crowd control on the RTI CC target (the mob wearing
//! its `rti cc` icon, moon by default) first, then on the nearest extra add — never the kill target,
//! never a second add while one is already held, never one another bot has claimed.
//!
//! In a coordinated dungeon group the coordinator's collision-free assignment (`coordinator_cc`,
//! design D10) owns crowd control: this behaviour stands down for it, so the two never fight over a
//! mob.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/generic/CcStrategy.cpp and the class
//! `*CcStrategy`s (`MageCcStrategy::InitCombatTriggers`' "polymorph", …) driven by
//! `HasCcTargetTrigger` / `CcTargetValue` (`"rti cc target"`, else `FindTargetForCcStrategy`) and
//! `CastCrowdControlSpellAction` (a debuff: never re-cast on a mob already wearing it).

use crate::bot::settings::StrategyFlags;
use crate::bot::state::PlayerClass;
use crate::engine::behaviour::{Behaviour, Kit, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::{SpellId, World};

/// The `auto_cc` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "auto_cc",
        placements: &[(Tree::CombatReactions, 840)],
        build: |kit| {
            Node::new(cc_tree(*kit))
                .when(Bt::StrategyEnabled(StrategyFlags::CC))
                .when(Bt::Custom(BehaviorLeaf {
                    label: "not_coordinator_directed",
                    handler: not_coordinator_directed,
                    display_text: None,
                }))
                .every(2_000)
        },
    }
}

/// The class's crowd-control spells, tried in order: a typed CC first, a general one (Fear,
/// Entangling Roots) for the targets it cannot hit. Hunters are absent — Freezing Trap is laid at
/// the hunter's feet, not cast at a mob, and only the coordinator drives it.
fn cc_spells(class: PlayerClass) -> &'static [SpellId] {
    match class {
        PlayerClass::Mage => &[SpellId(118)], // Polymorph
        // Banish (demon/elemental) then Fear (everything else).
        PlayerClass::Warlock => &[SpellId(710), SpellId(5782)],
        PlayerClass::Priest => &[SpellId(10955)], // Shackle Undead (undead only)
        // Hibernate (beast/dragonkin) then Entangling Roots — PlayerBots
        // `CastEntanglingRootsCcAction` (caster-form druids).
        PlayerClass::Druid => &[SpellId(2637), SpellId(339)],
        PlayerClass::Paladin => &[SpellId(20066)], // Repentance
        PlayerClass::Rogue => &[SpellId(6770)],    // Sap
        PlayerClass::Warrior
        | PlayerClass::Hunter
        | PlayerClass::Shaman
        | PlayerClass::DeathKnight => &[],
    }
}

/// The RTI CC target with each spell, then the nearest add with each spell.
fn cc_tree<W: World + 'static>(kit: Kit) -> Bt<W> {
    let spells = cc_spells(kit.class());
    Bt::Sel(
        spells
            .iter()
            .map(|&spell| Bt::CcCastOnRti(spell))
            .chain(spells.iter().map(|&spell| Bt::CcCastOnNearest(spell)))
            .collect(),
    )
}

/// The coordinator's assignment wins in a coordinated group.
fn not_coordinator_directed<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.settings.coordinator.directed {
        ctx.fail_why("the coordinator assigns crowd control here")
    } else {
        BtResult::Success
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::coordination::CoordinatorOrders;
    use crate::bot::settings::BotStateKind;
    use crate::bot::state::PlayerSpec;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{BotAuraInfo, MockEvent, MockUnit, MockWorld, MockWorldBuilder};

    const POLYMORPH: SpellId = SpellId(118);
    /// The mob the bot is killing.
    const KILL: u64 = 20;
    /// An extra add.
    const ADD: u64 = 21;
    /// The mob a human marked with moon.
    const MOON: u64 = 22;
    /// `CREATURE_TYPE_HUMANOID`.
    const HUMANOID: u8 = 7;

    /// The mock world's own bot.
    const SELF: u64 = 1;

    /// A humanoid fighting the bot.
    fn humanoid() -> MockUnit {
        MockUnit {
            is_alive: true,
            health: 100,
            max_health: 100,
            creature_type: HUMANOID,
            in_combat: true,
            current_target: SELF,
            ..MockUnit::default()
        }
    }

    fn mage(world: MockWorldBuilder, moon: bool) -> TestCtxOwned {
        mage_with_add(world, moon, humanoid())
    }

    /// [`mage`] with the extra add given.
    fn mage_with_add(world: MockWorldBuilder, moon: bool, add: MockUnit) -> TestCtxOwned {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.is_alive = true;
        owned.snap.self_.in_combat = true;
        owned.snap.self_.current_target = KILL;
        if moon {
            // Raid-icon slots are 0..=7; moon is icon 5.
            if let Some(slot) = owned.snap.group_raid_target_icons.get_mut(4) {
                *slot = MOON;
            }
        }
        owned.nearby = vec![KILL, ADD, MOON];
        owned.interface = world
            .unit(KILL, humanoid())
            .unit(ADD, add)
            .unit(MOON, humanoid())
            .attackable(KILL)
            .attackable(ADD)
            .attackable(MOON)
            .can_cast_default(true)
            .build();
        owned
            .settings
            .strategies
            .set(BotStateKind::Combat, StrategyFlags::CC);
        owned
    }

    fn sheeped(owned: &mut TestCtxOwned) -> Vec<u64> {
        let kit = Kit::new(PlayerClass::Mage, PlayerSpec::MageFrost);
        let tree = (behaviour::<MockWorld>().build)(&kit).into_bt();
        let _ = tree.tick(&mut owned.ctx());
        owned
            .interface
            .events()
            .iter()
            .filter_map(|e| match e {
                MockEvent::CastSpell { spell, target } if *spell == POLYMORPH => Some(*target),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_moon_marked_mob_is_sheeped_before_the_nearest_add() {
        let mut owned = mage(MockWorld::builder(), true);
        assert_eq!(sheeped(&mut owned), vec![MOON]);
    }

    #[test]
    fn without_a_mark_the_nearest_extra_add_is_sheeped_never_the_kill_target() {
        let mut owned = mage(MockWorld::builder(), false);
        assert_eq!(sheeped(&mut owned), vec![ADD]);
    }

    /// A mob that is not fighting the party is no add: it is left alone, not crowd-controlled into
    /// the fight (S, 2026-12-06). upstream: `CcTargetValue` walks `"attackers"` only.
    #[test]
    fn a_mob_not_fighting_the_party_is_never_crowd_controlled() {
        let idle = MockUnit {
            in_combat: false,
            current_target: 0,
            ..humanoid()
        };
        let mut owned = mage_with_add(MockWorld::builder(), false, idle);
        // The unmarked moon mob is still fighting the bot, so it is the add that gets held.
        assert_eq!(sheeped(&mut owned), vec![MOON]);
    }

    /// upstream `CastCrowdControlSpellAction` is a debuff: a marked mob already sheeped is not
    /// sheeped again, and with one add held no second one is.
    #[test]
    fn an_already_sheeped_moon_is_not_sheeped_again() {
        let held = BotAuraInfo {
            spell_id: POLYMORPH.raw(),
            duration_ms: 30_000,
            max_duration_ms: 50_000,
            stacks: 1,
            ..BotAuraInfo::default()
        };
        let mut owned = mage(MockWorld::builder().aura(MOON, held), true);
        assert!(sheeped(&mut owned).is_empty());
    }

    /// In a coordinated group the coordinator's assignment wins: the bot's own pick stands down.
    #[test]
    fn auto_cc_stands_down_for_the_coordinator() {
        let mut owned = mage(MockWorld::builder(), true);
        owned.settings.coordinator = CoordinatorOrders {
            directed: true,
            ..CoordinatorOrders::default()
        };
        assert!(sheeped(&mut owned).is_empty());
    }

    #[test]
    fn a_mages_combat_tree_mounts_cc_on_rti_then_nearest() {
        let trees =
            crate::bot::init::build_bot_trees::<MockWorld>(PlayerClass::Mage, PlayerSpec::MageFire);
        let combat = format!("{:?}", trees.combat);
        let rti = combat
            .find("CcCastOnRti(SpellId(118))")
            .expect("RTI CC mounted");
        let nearest = combat
            .find("CcCastOnNearest(SpellId(118))")
            .expect("nearest CC mounted");
        assert!(rti < nearest, "the RTI target comes first");
    }

    #[test]
    fn without_the_cc_strategy_nothing_is_sheeped() {
        let mut owned = mage(MockWorld::builder(), true);
        owned
            .settings
            .strategies
            .set(BotStateKind::Combat, StrategyFlags::NONE);
        assert!(sheeped(&mut owned).is_empty());
    }
}
