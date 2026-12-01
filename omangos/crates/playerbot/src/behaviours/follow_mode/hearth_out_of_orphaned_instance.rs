//! A bot left in a dungeon or raid with no human in its group — ungrouped (the group disbanded
//! when its human logged out), or grouped with bots alone — leaves it. Without this a bot whose
//! human left fell to its solo tree inside the instance and ran it on its own, pulling pack after
//! pack (live R13: after a test run ended the mage and the priest of the group ran the Deadmines
//! alone, ninja-pulling as they went).
//!
//! It waits [`ORPHAN_GRACE_MS`] first, standing where it is (a re-invite or a quick regroup keeps it
//! there), then, out of combat, uses its hearthstone; a bot that has none to use (or whose stone is
//! cooling down) asks the population planner to log it out (`login::retire`, design D22: only where
//! no human sees it). A fight already on is fought out first: the Combat tree runs it, and this
//! waits for it to end. A bot in a battleground is not its business.
//!
//! Not upstream's: its random bots leave an instance only through the periodic random teleport.
//! This is the World tree's, ahead of every errand but riding a taxi, so the solo tree's purposes
//! never start a fight in the instance meanwhile.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::blackboard::{Key, Value};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// Within this many yards of the exit portal the bot steps through it.
const EXIT_REACH: f32 = 4.0;

/// How long an orphaned bot stands before it leaves: time for a re-invite or a regroup.
pub(crate) const ORPHAN_GRACE_MS: u64 = 15_000;

/// The `hearth_out_of_orphaned_instance` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "hearth_out_of_orphaned_instance",
        // Below riding a taxi (`on_taxi`, 1000), above every other World behaviour.
        placements: &[(Tree::World, 960)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "leave_orphaned_instance",
                handler: tick_leave_orphaned_instance,
                display_text: Some("leaving the dungeon: nobody to run it with"),
            }))
        },
    }
}

/// Whether the bot stands in a dungeon or raid with no human in its group.
fn orphaned<W: World + 'static>(ctx: &TickContext<'_, W>) -> bool {
    ctx.in_instance()
        && !ctx.interface.is_in_battleground()
        && !ctx.interface.factory_group_has_real_player()
}

/// One tick: `Failure` (transparent) for a bot with a human in its group or outside an instance;
/// otherwise `Running` while it waits out the grace, its fight, or its hearthstone cast.
pub(crate) fn tick_leave_orphaned_instance<W: World + 'static>(
    ctx: &mut TickContext<'_, W>,
) -> BtResult {
    if !ctx.self_is_alive() || !orphaned(ctx) {
        ctx.blackboard.clear(Key::OrphanedSinceMs);
        return BtResult::Failure;
    }
    let now = ctx.server_time_ms;
    let since = ctx
        .blackboard
        .get_u64(Key::OrphanedSinceMs)
        .unwrap_or_else(|| {
            ctx.blackboard.set(Key::OrphanedSinceMs, Value::U64(now));
            now
        });
    if ctx.self_is_casting() {
        ctx.why("leaving the dungeon: hearthstone");
        return BtResult::Running;
    }
    if now.saturating_sub(since) < ORPHAN_GRACE_MS || !ctx.attackers.is_empty() {
        ctx.interface.stop_moving();
        ctx.why("nobody left to run the dungeon with — waiting a moment before leaving");
        return BtResult::Running;
    }
    if ctx.interface.bot_use_hearthstone() {
        ctx.why("leaving the dungeon: hearthstone");
        return BtResult::Running;
    }
    // No stone to use: walk out through the instance's exit portal, as a player would — a logout
    // waits until no human sees the bot (D22), and one watching (a GM spectating) would keep it
    // standing in the dungeon indefinitely (live R13: thirty seconds among the miners until the
    // GM left).
    if let Some((trigger, x, y, z)) = ctx.interface.bot_instance_exit() {
        let me = ctx.self_pos();
        if (me.x - x).hypot(me.y - y) <= EXIT_REACH {
            ctx.interface.bot_enter_area_trigger(trigger);
            ctx.why("leaving the dungeon: through the exit");
        } else {
            ctx.interface.move_to(x, y, z);
            ctx.why("leaving the dungeon: walking to the exit");
        }
        return BtResult::Running;
    }
    crate::login::retire::request(crate::town_life::low_guid(ctx.bot_handle));
    ctx.why("leaving the dungeon: no hearthstone, no exit — asked to log out");
    BtResult::Running
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{MockEvent, MockWorld};

    fn orphan_in_a_dungeon(time_ms: u64) -> TestCtxOwned {
        let mut owned = TestCtxOwned::new();
        owned.snap.self_.is_alive = true;
        owned.interface = MockWorld::builder()
            .build()
            .with_in_instance()
            .with_hearthstone_ready();
        owned.time_ms = time_ms;
        owned
    }

    fn hearthed(owned: &TestCtxOwned) -> bool {
        owned
            .interface
            .events()
            .contains(&MockEvent::UseHearthstone)
    }

    /// R13 (the user watching): once the human logged out the bots left in the Deadmines ran it
    /// solo. A bot in a dungeon with no human in its group waits out the grace, then hearths out —
    /// holding the World tree all the while, so no errand starts a fight meanwhile.
    #[test]
    fn a_bot_left_in_a_dungeon_with_no_human_hearths_out_after_the_grace() {
        let t0 = 1_000_000;
        let mut owned = orphan_in_a_dungeon(t0);
        assert_eq!(
            tick_leave_orphaned_instance(&mut owned.ctx()),
            BtResult::Running
        );
        assert!(!hearthed(&owned), "not before the grace");
        owned.time_ms = t0 + ORPHAN_GRACE_MS - 1;
        assert_eq!(
            tick_leave_orphaned_instance(&mut owned.ctx()),
            BtResult::Running
        );
        assert!(!hearthed(&owned), "not before the grace");
        owned.time_ms = t0 + ORPHAN_GRACE_MS;
        assert_eq!(
            tick_leave_orphaned_instance(&mut owned.ctx()),
            BtResult::Running
        );
        assert!(hearthed(&owned));
    }

    /// A human in the group (a regroup, a re-invite within the grace) keeps the bot, and resets the
    /// grace; outside an instance, or in a battleground, it is not this behaviour's business.
    #[test]
    fn a_bot_with_a_human_in_its_group_or_outside_a_dungeon_stays() {
        let t0 = 1_000_000;
        let mut owned = orphan_in_a_dungeon(t0);
        assert_eq!(
            tick_leave_orphaned_instance(&mut owned.ctx()),
            BtResult::Running
        );
        owned
            .interface
            .with_state(|s| s.group_has_real_player = true);
        owned.time_ms = t0 + ORPHAN_GRACE_MS;
        assert_eq!(
            tick_leave_orphaned_instance(&mut owned.ctx()),
            BtResult::Failure
        );
        assert_eq!(owned.blackboard.get_u64(Key::OrphanedSinceMs), None);
        owned
            .interface
            .with_state(|s| s.group_has_real_player = false);
        assert_eq!(
            tick_leave_orphaned_instance(&mut owned.ctx()),
            BtResult::Running
        );
        assert!(!hearthed(&owned), "the grace starts over");
        let mut outside = TestCtxOwned::new();
        outside.snap.self_.is_alive = true;
        outside.interface = MockWorld::builder().build().with_hearthstone_ready();
        assert_eq!(
            tick_leave_orphaned_instance(&mut outside.ctx()),
            BtResult::Failure
        );
        let mut bg = orphan_in_a_dungeon(t0);
        bg.interface.with_state(|s| s.in_battleground = true);
        assert_eq!(
            tick_leave_orphaned_instance(&mut bg.ctx()),
            BtResult::Failure
        );
    }

    /// R13: a bot with no hearthstone walks out through the instance's exit portal (a logout would
    /// wait for no human to see it, and a GM watching kept the bots standing among the miners): it
    /// walks to the portal, and steps through it once there.
    #[test]
    fn a_bot_with_no_hearthstone_walks_out_through_the_exit() {
        let t0 = 1_000_000;
        let mut owned = orphan_in_a_dungeon(t0);
        owned.interface.with_state(|s| {
            s.hearthstone_ready = false;
            s.instance_exit = Some((78, 30.0, 0.0, 0.0));
        });
        let _ = tick_leave_orphaned_instance(&mut owned.ctx());
        owned.time_ms = t0 + ORPHAN_GRACE_MS;
        assert_eq!(
            tick_leave_orphaned_instance(&mut owned.ctx()),
            BtResult::Running
        );
        let events = owned.interface.events();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, MockEvent::MoveTo { x, .. } if (*x - 30.0).abs() < 0.1)),
            "walks to the exit: {events:?}"
        );
        assert!(
            !events.contains(&MockEvent::EnterAreaTrigger(78)),
            "not there yet"
        );
        owned
            .interface
            .with_state(|s| s.instance_exit = Some((78, 2.0, 0.0, 0.0)));
        let _ = tick_leave_orphaned_instance(&mut owned.ctx());
        assert!(
            owned
                .interface
                .events()
                .contains(&MockEvent::EnterAreaTrigger(78)),
            "steps through it"
        );
    }

    /// A bot with no hearthstone and no exit to walk to asks the population planner to log it out.
    #[test]
    fn a_bot_with_no_hearthstone_asks_to_log_out() {
        let t0 = 1_000_000;
        let mut owned = orphan_in_a_dungeon(t0);
        owned.interface.with_state(|s| s.hearthstone_ready = false);
        let guid = crate::town_life::low_guid(owned.interface.bot_self());
        crate::login::retire::withdraw(guid);
        let _ = tick_leave_orphaned_instance(&mut owned.ctx());
        owned.time_ms = t0 + ORPHAN_GRACE_MS;
        assert_eq!(
            tick_leave_orphaned_instance(&mut owned.ctx()),
            BtResult::Running
        );
        assert!(crate::login::retire::is_requested(guid));
        crate::login::retire::withdraw(guid);
    }
}
