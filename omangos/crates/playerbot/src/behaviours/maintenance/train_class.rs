//! Class training in passing: a bot with a trainer of its own class within 60 yards walks over and
//! buys the spells it can afford, paying the trainer's price. Silvermoon bots get no free trainer
//! spells (`auto_learn_trainer_spells` off), so this is how they keep their kit current.
//!
//! What it buys is Silvermoon's: every spell the trainer shows green, damage spells first, then
//! heals, then the rest, cheapest first within each, and never with the money its full repair would
//! cost. It goes once per level, and again every half hour while it stays that level, to spend money
//! it has since earned. Gated on the same `AutoVendor` setting as the other paid town errands.
//!
//! upstream: greenbots `playerbot/silvermoon/SilvermoonMgr.cpp` `[SilvermoonTrainNearby]`;
//! `playerbot/strategy/actions/TrainerAction.cpp` `[TrainerAction::Iterate]`, `[TrainerAction::Learn]`

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::blackboard::{Key, Value};
use crate::engine::bt::{BehaviorLeaf, Bt, Setting, approach_and_interact};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// How far the bot looks for its class trainer. upstream: `AnyUnitInObjectRangeCheck(bot, 60.0f)`.
const TRAINER_RANGE: f32 = 60.0;
/// How long before a bot that already trained at this level checks its trainer again.
const RETRY_MS: u64 = 30 * 60 * 1000;

/// The `train_class` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "train_class",
        // Just below `repair` (50): mend first, then train with what is left at the same stop.
        // upstream: the resting pass calls `SilvermoonRepairNearby` before `SilvermoonTrainNearby`.
        placements: &[(Tree::Maintenance, 49)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "train_class",
                handler: train_class,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
            .when(Bt::SettingEnabled(Setting::AutoVendor))
            .every(60_000)
        },
    }
}

/// Whether a trainer visit is due: a level the bot has not trained at yet, or the same level half an
/// hour after its last visit.
pub(crate) fn training_due(
    level: u32,
    trained_at_level: Option<u32>,
    trained_at_ms: Option<u64>,
    now: u64,
) -> bool {
    match (trained_at_level, trained_at_ms) {
        (Some(trained), Some(at)) if trained == level => now.saturating_sub(at) >= RETRY_MS,
        _ => true,
    }
}

/// Whether a dedicated training trip to a class trainer is due: training is due at this level,
/// no trainer-futility cooldown is active, there are learnable class spells (`bot_train_cost(0) > 0`),
/// and the bot can afford them without dipping into its full-repair reserve.
pub(crate) fn training_trip_due<W: World + ?Sized>(
    world: &W,
    bb: &crate::engine::blackboard::Blackboard,
    level: u8,
    now: u64,
) -> bool {
    if !training_due(
        u32::from(level),
        bb.get_u32(Key::TrainedAtLevel),
        bb.get_u64(Key::TrainedAtMs),
        now,
    ) {
        return false;
    }
    if bb
        .get_u64(Key::ServiceFutileUntilMs)
        .is_some_and(|until| now < until)
    {
        return false;
    }
    let cost = world.bot_train_cost(0);
    if cost == 0 {
        return false;
    }
    let spendable = world
        .bot_get_money()
        .saturating_sub(world.bot_max_repair_cost());
    spendable >= cost
}

/// Walk to the class trainer in reach and buy what the bot can afford.
fn train_class<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.self_on_taxi() || ctx.interface.bot_get_money() == 0 {
        return BtResult::Failure;
    }
    let level = u32::from(ctx.self_level());
    let now = ctx.server_time_ms;
    if !training_due(
        level,
        ctx.blackboard.get_u32(Key::TrainedAtLevel),
        ctx.blackboard.get_u64(Key::TrainedAtMs),
        now,
    ) {
        return BtResult::Failure;
    }
    let Some(trainer) = ctx.interface.class_trainer_near(TRAINER_RANGE) else {
        return BtResult::Failure;
    };
    approach_and_interact(ctx, trainer, move |ctx| {
        let reserve = ctx.interface.bot_max_repair_cost();
        let money = ctx.interface.bot_get_money();
        ctx.interface.train_at(trainer, reserve);
        ctx.blackboard.set(Key::TrainedAtLevel, Value::U32(level));
        ctx.blackboard.set(Key::TrainedAtMs, Value::U64(now));
        ctx.blackboard.clear(Key::TrainerWaitSinceMs);
        ctx.monitor(format_args!(
            "TRAINING: at my class trainer (level {level}, {money} copper, keeping {reserve} for repairs)"
        ));
        BtResult::Success
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_level_is_always_due() {
        assert!(training_due(12, None, None, 0));
        assert!(training_due(12, Some(11), Some(1_000), 2_000));
    }

    #[test]
    fn the_same_level_waits_half_an_hour() {
        assert!(!training_due(
            12,
            Some(12),
            Some(1_000),
            1_000 + RETRY_MS - 1
        ));
        assert!(training_due(12, Some(12), Some(1_000), 1_000 + RETRY_MS));
    }
}
