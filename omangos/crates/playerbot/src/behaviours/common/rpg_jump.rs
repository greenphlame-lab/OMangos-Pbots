//! The `rpg jump` strategy: now and then a moving bot hops, as a player's running-jump habit, when a
//! real player is near enough to see it. It never takes the tick (a pass-through), so it runs in and
//! out of combat over whatever the bot is doing.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/generic/RpgStrategy.cpp
//! `RpgJumpStrategy::InitNonCombatTriggers` (`"random jump"` → `jump::random`, `ACTION_PASSTROUGH`,
//! also its combat and reaction triggers) and triggers/RpgTriggers.cpp `RandomJumpTrigger::IsActive`
//! (`HasPlayerNearby() && !IsJumping() && frand(0, 1) < jumpRandomChance`).

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// How often the jump trigger is weighed.
const CHECK_MS: u64 = 2_000;

/// The `rpg_jump` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "rpg_jump",
        placements: &[(Tree::World, 1010), (Tree::CombatReactions, 1010)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "RandomJump",
                handler: tick_random_jump,
                display_text: None,
            }))
            .when(Bt::StrategyEnabled(StrategyFlags::RPG_JUMP))
            .every(CHECK_MS)
        },
    }
}

/// Hop when a player is near and the roll comes up, only while moving (a standing bot twitching in
/// place reads as a bug). Always `Failure`, so the tick goes on to the bot's real work.
fn tick_random_jump<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let cfg = crate::config::get();
    let chance = crate::num::trunc_f32_u32(cfg.jump_random_chance.clamp(0.0, 1.0) * 1000.0);
    if ctx.interface.bot_human_player_nearby(cfg.sight_distance)
        && ctx.interface.random_u32(0, 999) < chance
        && ctx.interface.unit_is_moving(ctx.bot_handle)
    {
        ctx.interface.bot_jump();
    }
    BtResult::Failure
}
