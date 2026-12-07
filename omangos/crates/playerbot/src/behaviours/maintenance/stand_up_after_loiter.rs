//! A bot the town loiter sat down (`free_time::rpg_town`) stands back up when the loiter is over or
//! anything else takes it — a fight, a walk, a summons — instead of sliding across the square
//! sitting. So does a bot that sat down to eat or drink, once the meal is over however it ended:
//! topped up, out of food, or another leaf taking the bot. Self-fails (transparent, a blackboard
//! read or two) unless the bot is sitting from a loiter or a meal.

use crate::behaviours::free_time::rpg_town::STAND;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::blackboard::Key;
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// The `stand_up_after_loiter` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "stand_up_after_loiter",
        placements: &[(Tree::Maintenance, 195)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "StandUpAfterLoiter",
                handler: tick_stand_up,
                display_text: None,
            }))
        },
    }
}

/// A meal is over once `tick_consumables` has not held it for this long: it refreshes
/// `RecoverActiveMs` on every tick it keeps eating or drinking.
const MEAL_OVER_AFTER_MS: u64 = 3_000;

/// Stand up when sitting from a loiter that has ended, or while moving or fighting; or when sitting
/// from a meal that is over.
fn tick_stand_up<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.blackboard.get_bool(Key::MealSeated) == Some(true) {
        let eating = ctx
            .blackboard
            .get_u64(Key::RecoverActiveMs)
            .is_some_and(|at| ctx.server_time_ms.saturating_sub(at) < MEAL_OVER_AFTER_MS);
        if eating {
            return BtResult::Failure;
        }
        // The meal ended without the eat/drink leaf getting the bot up — it ran out of food, or a
        // follow or a hold order took the bot first and the leaf never saw it full. Seated, it reads
        // as eating to a leader waiting on it (live R13 run12: a priest sat 4.5 min after his last
        // drink, the run held "for Grayso to finish eating and drinking"). upstream:
        // classic/src/modules/PlayerBots/playerbot/PlayerbotAI.cpp `PlayerbotAI::DoNextAction`
        // (`bot->SetStandState(UNIT_STAND_STATE_STAND)` once the eat/drink wait is over).
        ctx.blackboard.clear(Key::MealSeated);
        ctx.blackboard.clear(Key::LastConsumeMs);
        ctx.interface.set_stand_state(STAND);
        return BtResult::Success;
    }
    if !ctx.blackboard.town.sitting {
        return BtResult::Failure;
    }
    let over = ctx.server_time_ms >= ctx.blackboard.town.loiter_until_ms;
    if !over && !ctx.interface.unit_is_moving(ctx.bot_handle) && !ctx.in_combat() {
        return BtResult::Failure;
    }
    ctx.blackboard.town.sitting = false;
    ctx.blackboard.town.loiter_until_ms = 0;
    ctx.interface.set_stand_state(STAND);
    BtResult::Success
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::MockEvent;

    #[test]
    fn a_sitting_bot_that_starts_moving_stands_up() {
        let mut owned = TestCtxOwned::new();
        owned.blackboard.town.sitting = true;
        owned.blackboard.town.loiter_until_ms = owned.time_ms + 30_000;
        assert_eq!(
            tick_stand_up(&mut owned.ctx()),
            BtResult::Failure,
            "still loitering"
        );

        owned.snap.self_.is_moving = true;
        assert_eq!(tick_stand_up(&mut owned.ctx()), BtResult::Success);
        assert!(!owned.blackboard.town.sitting);
        assert_eq!(
            owned.interface.last_event(),
            Some(MockEvent::StandState(STAND))
        );
    }

    /// A bot that sat down to drink stands up once the meal is over, however it ended — and not
    /// while it is still eating or drinking.
    #[test]
    fn a_bot_whose_meal_is_over_stands_up() {
        use crate::engine::blackboard::Value;
        let mut owned = TestCtxOwned::new();
        owned.blackboard.set(Key::MealSeated, Value::Bool(true));
        owned
            .blackboard
            .set(Key::RecoverActiveMs, Value::U64(owned.time_ms));
        assert_eq!(
            tick_stand_up(&mut owned.ctx()),
            BtResult::Failure,
            "still drinking"
        );
        assert!(owned.interface.events().is_empty());

        owned.time_ms += MEAL_OVER_AFTER_MS;
        assert_eq!(tick_stand_up(&mut owned.ctx()), BtResult::Success);
        assert_eq!(
            owned.interface.last_event(),
            Some(MockEvent::StandState(STAND))
        );
        assert_eq!(owned.blackboard.get_bool(Key::MealSeated), None);
        assert_eq!(
            tick_stand_up(&mut owned.ctx()),
            BtResult::Failure,
            "up once, then left alone"
        );
    }

    #[test]
    fn a_bot_that_is_not_sitting_is_left_alone() {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.is_moving = true;
        assert_eq!(tick_stand_up(&mut owned.ctx()), BtResult::Failure);
        assert!(owned.interface.events().is_empty());
    }
}
