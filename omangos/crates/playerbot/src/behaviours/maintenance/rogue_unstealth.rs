//! Drop Rogue Stealth while travelling or chasing distant targets out of combat so rogues run at
//! full speed instead of crawling at 50% speed across towns and zones.
//!
//! Respects an explicit `stealthed` strategy (`StrategyFlags::STEALTHED`), leaves Stealth alone
//! while actively closing in on a combat target (`ActiveFsm::Combat` within 25 yd, matching
//! `classes::rogue::stealth_approach`'s `< 25` yd entry gate with a 2 yd hysteresis band), and
//! never cancels Stealth once in combat (e.g. Vanish).

use crate::bot::settings::StrategyFlags;
use crate::bot::state::PlayerClass;
use crate::engine::aura_helpers::STEALTH_RANKS;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{Bt, Op, Resource};
use crate::{Sel, Seq};
use playerbot_world::World;

/// Distance above which a pre-combat rogue drops Stealth to close at full run speed.
const UNSTEALTH_TARGET_DISTANCE: u32 = 25;

/// The `rogue_unstealth` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "rogue_unstealth",
        // Right above `rogue_poisons` (325) in the class-upkeep band.
        placements: &[(Tree::Maintenance, 326)],
        build: |_| {
            let cancel_ranks: Vec<Bt<W>> = STEALTH_RANKS
                .iter()
                .map(|&rank| Seq!(Bt::self_has(rank), Bt::CancelSelfAura(rank)))
                .collect();
            Node::new(Bt::Sel(cancel_ranks))
                .when(Bt::IsClass(PlayerClass::Rogue))
                .when(Bt::InCombat.not())
                .when(Bt::StrategyEnabled(StrategyFlags::STEALTHED).not())
                .when(Sel!(
                    Bt::InCombatFsm.not(),
                    Bt::Cmp(
                        Resource::TargetDistance,
                        Op::Above(UNSTEALTH_TARGET_DISTANCE),
                    ),
                ))
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::settings::BotStateKind;
    use crate::bot::state::PlayerSpec;
    use crate::engine::behaviour::Kit;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use crate::engine::macro_fsm::ActiveFsm;
    use playerbot_world::{BotAuraInfo, MockEvent, MockUnit, MockWorld, SpellId};

    const STEALTH_R1: SpellId = SpellId(1784);
    const MOB: u64 = 42;

    fn run_tick(
        fsm: ActiveFsm,
        in_combat: bool,
        strategies: StrategyFlags,
        target_dist: Option<f32>,
    ) -> Vec<SpellId> {
        let mut owned = TestCtxOwned::new();
        let bot_handle = owned.interface.bot_self();
        owned.snap.self_.class_id = 4;
        owned.snap.self_.in_combat = in_combat;
        owned
            .settings
            .strategies
            .set(BotStateKind::Combat, strategies);
        let stealth_aura = BotAuraInfo {
            spell_id: STEALTH_R1.0,
            duration_ms: 60_000,
            max_duration_ms: 60_000,
            stacks: 1,
            is_mine: true,
            is_harmful: false,
            is_passive: false,
        };
        let mut builder = MockWorld::builder().aura(bot_handle, stealth_aura);
        if let Some(dist) = target_dist {
            owned.snap.self_.current_target = MOB;
            builder = builder
                .unit(
                    MOB,
                    MockUnit {
                        is_alive: true,
                        ..MockUnit::default()
                    },
                )
                .unit_distance(MOB, dist);
        }
        owned.interface = builder.build();
        let tree = (behaviour::<MockWorld>().build)(&Kit::new(
            PlayerClass::Rogue,
            PlayerSpec::RogueCombat,
        ))
        .into_bt();
        let mut ctx = owned.ctx();
        ctx.class = PlayerClass::Rogue;
        ctx.active_fsm = fsm;
        let _ = tree.tick(&mut ctx);
        owned
            .interface
            .events()
            .iter()
            .filter_map(|e| match e {
                MockEvent::RemoveAura(spell) => Some(*spell),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn rogue_drops_stealth_while_travelling_in_world_fsm() {
        let removed = run_tick(ActiveFsm::World, false, StrategyFlags::STEALTH, None);
        assert_eq!(removed, vec![STEALTH_R1]);
    }

    #[test]
    fn rogue_drops_stealth_in_world_fsm_even_when_targeting_nearby_npc() {
        let removed = run_tick(ActiveFsm::World, false, StrategyFlags::STEALTH, Some(8.0));
        assert_eq!(removed, vec![STEALTH_R1]);
    }

    #[test]
    fn rogue_drops_stealth_when_combat_target_is_far_away() {
        let removed = run_tick(ActiveFsm::Combat, false, StrategyFlags::STEALTH, Some(50.0));
        assert_eq!(removed, vec![STEALTH_R1]);
    }

    #[test]
    fn rogue_keeps_stealth_while_closing_on_nearby_combat_target() {
        let removed = run_tick(ActiveFsm::Combat, false, StrategyFlags::STEALTH, Some(15.0));
        assert!(removed.is_empty());
    }

    #[test]
    fn rogue_keeps_stealth_when_stealthed_strategy_is_enabled() {
        let removed = run_tick(
            ActiveFsm::World,
            false,
            StrategyFlags::STEALTH | StrategyFlags::STEALTHED,
            None,
        );
        assert!(removed.is_empty());
    }

    #[test]
    fn rogue_unstealth_is_mounted_in_the_maintenance_tree() {
        let trees = crate::bot::init::build_bot_trees::<MockWorld>(
            PlayerClass::Rogue,
            PlayerSpec::RogueCombat,
        );
        assert!(format!("{:?}", trees.maintenance).contains("rogue_unstealth"));
    }
}
