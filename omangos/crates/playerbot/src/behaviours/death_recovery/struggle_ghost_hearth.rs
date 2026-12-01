//! A ghost in a death loop takes its hearth home. A struggling bot (`bot/recovery.rs`) whose spirit
//! healer stands among the mobs that keep killing it never lives the ten seconds a hearthstone cast
//! needs: it revives, is attacked at once and dies again (the live case, Dec 1: a level-14 warrior in
//! the Badlands died 61 times in 16 minutes at the graveyard, one death every 15 seconds). So the
//! ghost uses the hearth instead: when its Hearthstone is ready, the stone's hour-long cooldown starts
//! and the ghost moves to its home bind, where it revives at the nearest spirit healer as usual. It
//! is the hearth the struggling bot would have cast alive, not a free trip: no stone, or a stone on
//! cooldown, and nothing happens.
//!
//! upstream: greenbots `playerbot/silvermoon/Recovery.cpp` `[SilvermoonMarkStruggling]` (the
//! "hearthed home to zone %u to recover" branch), moved to the ghost

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::blackboard::{Key, Value};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// A try at most this often (shared with the living struggle hearth).
const RETRY_MS: u64 = 60_000;

/// The `struggle_ghost_hearth` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "struggle_ghost_hearth",
        // Just ahead of the quiet recovery (850), which would revive it among the same mobs.
        placements: &[(Tree::DeathRecovery, 855)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "struggle_ghost_hearth",
                handler: struggle_ghost_hearth,
                display_text: Some("hearthing home out of a death loop"),
            }))
            .when(Bt::InInstance.not())
        },
    }
}

fn struggle_ghost_hearth<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if !ctx.interface.unit_is_ghost(ctx.bot_handle)
        || !crate::engine::bt::wild_solo(ctx)
        || !crate::behaviours::maintenance::struggle_hearth::wants_out(ctx)
    {
        return BtResult::Failure;
    }
    let now = ctx.server_time_ms;
    if ctx
        .blackboard
        .get_u64(Key::StruggleHearthTryMs)
        .is_some_and(|t| now.saturating_sub(t) < RETRY_MS)
    {
        return BtResult::Failure;
    }
    ctx.blackboard
        .set(Key::StruggleHearthTryMs, Value::U64(now));
    if ctx.interface.ghost_hearth() {
        ctx.monitor(format_args!(
            "RECOVERY: struggling ghost, hearthing home to revive there"
        ));
        BtResult::Success
    } else {
        BtResult::Failure
    }
}
