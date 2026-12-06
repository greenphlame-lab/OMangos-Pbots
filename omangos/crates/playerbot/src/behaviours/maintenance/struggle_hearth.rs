//! Hearth out of a death loop: a bot Silvermoon recovery has marked as struggling (`bot/recovery.rs`)
//! uses its hearthstone to get back to its home inn instead of reviving into the same mobs again (the
//! live case: a level 14 bot in the Badlands died 53 times in 11 minutes, and the easier-zone travel
//! never got a turn between deaths). It tries once a minute while it is still near where the struggle
//! began, and holds the tree while the cast runs so nothing walks it out of the cast.
//!
//! The same hearth gets a bot out of a zone it avoids after dying to players there twice (world `PvP`
//! avoidance, `bot/recovery.rs`). Silvermoon also skipped the hearth when the home zone was a `PvP`
//! hotspot; that needs the server-wide `PvP` death counts, which are not ported yet, so every home
//! counts as safe here.
//!
//! upstream: greenbots `playerbot/silvermoon/Recovery.cpp` `[SilvermoonMarkStruggling]` (the
//! "hearthed home to zone %u to recover" branch)

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::blackboard::{Key, Value};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// Once the bot is this far from where the struggle began, it has left: no more hearth tries.
const LEFT_SPOT_YARDS: f32 = 300.0;
/// A try at most this often (the stone's cooldown makes later tries fail harmlessly).
const RETRY_MS: u64 = 60_000;
/// Hold the tree this long after starting the cast (the hearthstone casts for 10 seconds).
const CAST_HOLD_MS: u64 = 12_000;

/// The `struggle_hearth` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "struggle_hearth",
        // Ahead of the other upkeep: getting out of the death loop comes first.
        placements: &[(Tree::Maintenance, 400)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "struggle_hearth",
                handler: struggle_hearth,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
        },
    }
}

/// Whether the bot is still at the struggle spot: same map and within [`LEFT_SPOT_YARDS`].
pub(crate) fn still_at_struggle_spot(
    start_map: u32,
    start: (f32, f32, f32),
    map: u32,
    pos: (f32, f32, f32),
) -> bool {
    let (dx, dy) = (pos.0 - start.0, pos.1 - start.1);
    map == start_map && dx * dx + dy * dy <= LEFT_SPOT_YARDS * LEFT_SPOT_YARDS
}

/// Whether the bot should hearth out: still at the spot its struggle began, or standing in the
/// zone it avoids after dying to players there.
pub(crate) fn wants_out<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    // Never out of a battleground or an instance: a hearth there leaves the match (Arathi Basin,
    // Dec 6: bots marked broke with broken gear stood at their graveyard casting the stone after
    // every revive instead of heading back to the flags).
    if ctx.interface.is_in_battleground() || !ctx.interface.bot_is_overworld() {
        return false;
    }
    if ctx
        .blackboard
        .get_u32(Key::AvoidZone)
        .is_some_and(|zone| zone == ctx.interface.bot_zone_id())
    {
        return true;
    }
    if ctx.blackboard.get_u32(Key::StruggleLevelDrop).is_none() {
        return false;
    }
    let (Some(start), Some(start_map)) = (
        ctx.blackboard.get_vec3(Key::StruggleStartPos),
        ctx.blackboard.get_u32(Key::StruggleStartMap),
    ) else {
        return false;
    };
    let p = ctx.self_pos();
    still_at_struggle_spot(start_map, start, p.map_id, (p.x, p.y, p.z))
}

fn struggle_hearth<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if !ctx.self_is_alive() || !wants_out(ctx) {
        return BtResult::Failure;
    }
    let now = ctx.server_time_ms;
    let last = ctx.blackboard.get_u64(Key::StruggleHearthTryMs);
    if last.is_some_and(|t| now.saturating_sub(t) < CAST_HOLD_MS) && ctx.self_is_casting() {
        return BtResult::Running;
    }
    if last.is_some_and(|t| now.saturating_sub(t) < RETRY_MS) {
        return BtResult::Failure;
    }
    ctx.blackboard
        .set(Key::StruggleHearthTryMs, Value::U64(now));
    if ctx.interface.bot_use_hearthstone() {
        ctx.monitor(format_args!("RECOVERY: struggling, hearthing home"));
        BtResult::Running
    } else {
        BtResult::Failure
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spot_is_left_by_distance_or_by_map() {
        let start = (100.0, 100.0, 0.0);
        assert!(still_at_struggle_spot(0, start, 0, (250.0, 100.0, 0.0)));
        assert!(!still_at_struggle_spot(0, start, 0, (500.0, 100.0, 0.0)));
        assert!(!still_at_struggle_spot(0, start, 1, (100.0, 100.0, 0.0)));
    }
}
