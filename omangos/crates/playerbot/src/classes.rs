use crate::bot::settings::StrategyFlags;
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

pub mod deathknight;
pub mod druid;
pub mod hunter;
pub mod mage;
pub mod paladin;
pub mod priest;
pub mod rogue;
pub mod shaman;
pub mod warlock;
pub mod warrior;

/// The gate on a healing spec's damage block: the `offdps` strategy (upstream `AiFactory` gives it
/// to holy priests, resto shamans, holy paladins and resto druids), or a wild solo bot of any healing
/// spec — alone in the world there is nobody else to kill its mob, and a discipline priest (which
/// upstream gives `offheal`, not `offdps`) would otherwise stand and wand, or with no wand do
/// nothing at all, until it died (the live capture: a holy priest left a Mine Spider at 98%).
///
/// upstream: classic/src/modules/PlayerBots/playerbot/AiFactory.cpp
/// `AiFactory::AddDefaultCombatStrategies` (`offdps` for the heal tabs).
#[must_use]
pub fn offdps_gate<W: World + 'static>() -> Bt<W> {
    crate::Sel!(
        Bt::StrategyEnabled(StrategyFlags::OFFDPS),
        Bt::Custom(BehaviorLeaf {
            label: "WildSolo",
            handler: wild_solo_leaf,
            display_text: None,
        }),
    )
}

/// `Success` for a wild solo bot (no group, no master).
fn wild_solo_leaf<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    crate::engine::bt::ok(crate::engine::bt::wild_solo(ctx))
}

/// Every class's `co +boost` subtree is the FIRST child of its spec's combat `Sel!`, so whatever it
/// returns decides whether the rotation below it runs at all. These tests pin the two ways it can
/// wrongly answer Success forever.
#[cfg(test)]
mod boost_never_starves_the_rotation_tests {
    use crate::bot::settings::BotStateKind;
    use crate::bot::settings::StrategyFlags;
    use crate::data::spells::vanilla;
    use crate::engine::bt::Bt;
    use crate::engine::bt_nodes::{BtNode, BtResult};
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{MockWorld, SpellId};

    /// Tick `tree` for a bot that is in combat with `boost` enabled, holding `auras`.
    fn boost_result(tree: &Bt<MockWorld>, auras: &[SpellId]) -> BtResult {
        let mut owned = TestCtxOwned::new();
        let combat = owned.settings.strategies.get(BotStateKind::Combat);
        owned
            .settings
            .strategies
            .set(BotStateKind::Combat, combat | StrategyFlags::BOOST);
        owned.snap.self_.in_combat = true;
        for &aura in auras {
            owned.interface = std::mem::take(&mut owned.interface).with_aura(aura);
        }
        tree.tick(&mut owned.ctx())
    }

    /// The reference gates every boost behind `BuffTrigger::IsActive` — `!ai->HasAura(spell,
    /// target)`. Without it the subtree re-fires for the whole duration of the buff it just applied
    /// and short-circuits the rotation underneath it, which is what left mages casting nothing but
    /// Combustion and warriors never taking a stance.
    ///
    /// upstream: classic/src/modules/PlayerBots/playerbot/strategy/triggers/GenericTriggers.cpp
    /// `BuffTrigger::IsActive`
    #[test]
    fn a_boost_falls_through_once_its_buff_is_up() {
        use vanilla::{druid, hunter, mage, paladin, priest, rogue, shaman, warrior};
        // (subtree, the buffs whose presence must silence it)
        let cases: Vec<(Bt<MockWorld>, Vec<SpellId>)> = vec![
            (super::paladin::boost(), vec![paladin::DIVINE_FAVOR]),
            (super::priest::boost(), vec![priest::INNER_FOCUS]),
            (
                super::mage::boost(),
                vec![mage::COMBUSTION, mage::ARCANE_POWER, mage::PRESENCE_OF_MIND],
            ),
            (
                super::rogue::boost(),
                vec![
                    rogue::ADRENALINE_RUSH,
                    rogue::BLADE_FLURRY,
                    rogue::COLD_BLOOD,
                ],
            ),
            (
                super::hunter::boost(),
                vec![hunter::RAPID_FIRE, hunter::BESTIAL_WRATH],
            ),
            (
                super::shaman::boost(),
                vec![shaman::ELEMENTAL_MASTERY, shaman::NATURE_SWIFTNESS],
            ),
            (
                super::druid::boost(),
                vec![druid::TIGERS_FURY, druid::NATURE_SWIFTNESS],
            ),
            (
                super::warrior::boost(),
                vec![
                    warrior::RECKLESSNESS,
                    warrior::DEATH_WISH,
                    warrior::BERSERKER_RAGE,
                    SpellId(29131), // the aura Bloodrage triggers
                ],
            ),
        ];
        for (tree, buffs) in cases {
            assert_eq!(
                boost_result(&tree, &[]),
                BtResult::Success,
                "an unbuffed bot in combat must still fire its boost"
            );
            assert_eq!(
                boost_result(&tree, &buffs),
                BtResult::Failure,
                "a boost whose buffs are all up must fall through to the rotation"
            );
        }
    }

    /// A class with no boost to cast must FAIL, not succeed. `Bt::Noop` returns Success, so an
    /// "empty" subtree written as `Sel!(Bt::Noop)` swallowed every tick of the rotation below it.
    /// The warlock's was worse still: Dark Pact grants no aura at all, so no buff gate could ever
    /// silence it — the reference hangs it off "low mana", not off boost.
    #[test]
    fn a_class_with_no_boost_fails_instead_of_swallowing_the_tick() {
        assert_eq!(
            boost_result(&super::warlock::boost(), &[]),
            BtResult::Failure,
            "1.12 gives the warlock no boost; the subtree must fall through"
        );
        assert_eq!(
            boost_result(&super::deathknight::boost(), &[]),
            BtResult::Failure,
            "an empty boost list must fall through, not answer Success"
        );
    }
}
