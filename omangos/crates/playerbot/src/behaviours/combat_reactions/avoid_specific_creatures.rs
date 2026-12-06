//! The `avoid specific creatures` strategy: a creature on the bot's `avoid creature` list that comes
//! within 8 yards is a hazard the bot steps out of, at emergency priority, in and out of combat. One
//! that is fighting the bot itself is left alone (the bot is its target; running would only drag
//! it). upstream: `AvoidSpecificCreaturesStrategy` → `CloseToSpecificCreaturesTrigger` ("specific
//! creature too close") → `MoveAwayFromSpecificCreatures` at `ACTION_EMERGENCY + 5`, on the combat
//! and reaction engines.

use crate::Seq;
use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// How close a listed creature may come. upstream: `CloseToSpecificCreaturesTrigger` `range = 8.0f`.
const AVOID_RANGE: f32 = 8.0;
/// How long a sighting stays a hazard without being seen again — long enough to finish the step
/// away, short enough that a creature that walked off stops steering the bot.
const SIGHTING_MS: u64 = 1_500;

/// The `avoid_specific_creatures` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "avoid_specific_creatures",
        placements: &[(Tree::CombatReactions, 995), (Tree::World, 970)],
        build: |_| {
            Node::new(Seq!(
                Bt::Custom(BehaviorLeaf {
                    label: "SpecificCreatureTooClose",
                    handler: tick_mark_listed_creatures,
                    display_text: None,
                }),
                Bt::MoveAwayFromHazard
            ))
            .when(Bt::StrategyEnabled(StrategyFlags::AVOID_SPECIFIC_CREATURES))
        },
    }
}

/// Remember every listed, living creature within [`AVOID_RANGE`] that is not fighting the bot as a
/// hazard of that radius. `Success` when at least one is that close (so the step away runs),
/// `Failure` otherwise.
fn tick_mark_listed_creatures<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.settings.avoid_creatures.is_empty() {
        return BtResult::Failure;
    }
    let expires_at = ctx.server_time_ms.saturating_add(SIGHTING_MS);
    let mut close = false;
    for &unit in ctx.nearby {
        if unit == 0
            || !ctx
                .settings
                .avoid_creatures
                .contains(&ctx.interface.unit_npc_entry(unit))
            || !ctx.interface.unit_is_alive(unit)
            || ctx.interface.unit_current_target(unit) == ctx.bot_handle
            || ctx.interface.unit_distance(unit) > AVOID_RANGE
        {
            continue;
        }
        let pos = ctx.interface.unit_position(unit);
        ctx.hazards
            .add_object(unit, pos.x, pos.y, pos.z, AVOID_RANGE, expires_at);
        close = true;
    }
    if close {
        BtResult::Success
    } else {
        BtResult::Failure
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{MockUnit, MockWorld};

    fn ctx_with(entry: u32, victim: u64, distance: f32) -> TestCtxOwned {
        const MOB: u64 = 40;
        let mut owned = TestCtxOwned::new();
        owned.interface = MockWorld::builder()
            .unit(
                MOB,
                MockUnit {
                    is_alive: true,
                    npc_entry: entry,
                    current_target: victim,
                    ..Default::default()
                },
            )
            .unit_distance(MOB, distance)
            .build();
        owned.nearby = vec![MOB];
        owned.settings.avoid_creatures = vec![1234];
        owned
    }

    #[test]
    fn a_listed_creature_close_by_is_a_hazard_and_others_are_not() {
        let mut owned = ctx_with(1234, 0, 5.0);
        assert_eq!(
            tick_mark_listed_creatures(&mut owned.ctx()),
            BtResult::Success
        );

        let mut owned = ctx_with(999, 0, 5.0);
        assert_eq!(
            tick_mark_listed_creatures(&mut owned.ctx()),
            BtResult::Failure,
            "an unlisted creature"
        );

        let mut owned = ctx_with(1234, 0, 12.0);
        assert_eq!(
            tick_mark_listed_creatures(&mut owned.ctx()),
            BtResult::Failure,
            "too far to matter"
        );
    }

    #[test]
    fn a_listed_creature_fighting_the_bot_is_not_run_from() {
        let mut owned = ctx_with(1234, 0, 5.0);
        let me = owned.ctx().bot_handle;
        let mut owned = ctx_with(1234, me, 5.0);
        assert_eq!(
            tick_mark_listed_creatures(&mut owned.ctx()),
            BtResult::Failure
        );
    }
}
