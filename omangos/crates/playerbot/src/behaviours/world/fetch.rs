//! The `fetch` strategy: walk to the object a `get <link>` named, open and loot it, and leave the
//! outcome on the blackboard for the tick to retire the order (it whispers the requester and turns
//! the strategy back off). It runs above the mode dispatch, so a following bot leaves its master for
//! the trip, and below the follow leash, so it never strays out of free-move range.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/LootAction.cpp
//! `FetchObjectAction::Execute` (move to the `fetch target`, `LootObject` it, then come back).

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::blackboard::{FETCH_FAILED, FETCH_GOT_IT, Key, Value};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// How close the bot walks before it uses the object (inside the 5-yard interaction reach).
const REACH: f32 = 3.0;
/// Uses without the object going away before the fetch looks at whether it is still lootable.
const MAX_TRIES: u32 = 3;
/// How near the bot looks for a herb node or vein it should gather rather than open.
const GATHER_LOOK: f32 = 10.0;

/// The `fetch` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "fetch",
        placements: &[(Tree::World, 740)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "FetchObject",
                handler: tick_fetch,
                display_text: None,
            }))
            .when(Bt::StrategyEnabled(StrategyFlags::FETCH))
        },
    }
}

fn finish<W: World + 'static>(ctx: &mut TickContext<'_, W>, outcome: u32) -> BtResult {
    ctx.blackboard.set(Key::FetchOutcome, Value::U32(outcome));
    ctx.blackboard.clear(Key::FetchTries);
    BtResult::Failure
}

/// Drive the fetch one tick. `Running` while walking, casting or opening; `Failure` once there is
/// nothing to do (no order, or its outcome is set and waiting to be retired).
fn tick_fetch<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some(object) = ctx.settings.fetch.as_ref().map(|order| order.object) else {
        return BtResult::Failure;
    };
    if ctx.blackboard.get_u32(Key::FetchOutcome).is_some() {
        return BtResult::Failure;
    }
    let tries = ctx.blackboard.get_u32(Key::FetchTries).unwrap_or(0);
    let distance = ctx.interface.gameobject_distance(object);
    if distance >= f32::MAX {
        // Gone: taken by the use that went before (it despawned), or by someone else first.
        return finish(
            ctx,
            if tries > 0 {
                FETCH_GOT_IT
            } else {
                FETCH_FAILED
            },
        );
    }
    if ctx.self_is_casting() {
        return BtResult::Running;
    }
    if distance > REACH {
        let pos = ctx.interface.gameobject_position(object);
        let me = ctx.self_pos();
        let (dx, dy) = (me.x - pos.x, me.y - pos.y);
        let len = dx.hypot(dy);
        let (tx, ty) = if len > 0.001 {
            (
                pos.x + dx / len * (REACH - 1.0),
                pos.y + dy / len * (REACH - 1.0),
            )
        } else {
            (pos.x, pos.y)
        };
        return if ctx.interface.move_to(tx, ty, pos.z) {
            BtResult::Running
        } else {
            finish(ctx, FETCH_FAILED)
        };
    }
    ctx.interface.stop_moving();
    let pos = ctx.interface.gameobject_position(object);
    let me = ctx.self_pos();
    ctx.interface.set_facing((pos.y - me.y).atan2(pos.x - me.x));

    // A herb node or vein is gathered the way the gathering behaviour does it (the cast, the
    // skill-up); `2` is gathered.
    if ctx
        .interface
        .get_nearby_gatherables(GATHER_LOOK)
        .contains(&object)
    {
        return match ctx.interface.gather_node(object) {
            2 => finish(ctx, FETCH_GOT_IT),
            1 => BtResult::Running,
            _ if tries >= MAX_TRIES => finish(ctx, FETCH_FAILED),
            _ => {
                ctx.blackboard
                    .set(Key::FetchTries, Value::U32(tries.saturating_add(1)));
                BtResult::Running
            }
        };
    }

    if tries >= MAX_TRIES {
        // Still standing: a chest that stays put empty to restock is done once it no longer
        // counts as lootable; one that still does would not open for the bot.
        let still_lootable = ctx
            .interface
            .bot_collectables_near(GATHER_LOOK)
            .iter()
            .any(|&(handle, ..)| handle == object);
        return finish(
            ctx,
            if still_lootable {
                FETCH_FAILED
            } else {
                FETCH_GOT_IT
            },
        );
    }
    // Open it and take what it holds; the take is a no-op when no window opened.
    ctx.interface.use_gameobject(object);
    ctx.interface.take_all_loot();
    ctx.blackboard
        .set(Key::FetchTries, Value::U32(tries.saturating_add(1)));
    BtResult::Running
}
