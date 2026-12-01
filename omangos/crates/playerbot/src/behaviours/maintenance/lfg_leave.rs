//! Give up on the meeting-stone queue: a bot that has waited five minutes solo, is not part of a
//! group its leader keeps queued and serves no human master leaves the queue, so the queue holds
//! the bots that are still useful to the humans waiting in it.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/actions/LfgActions.cpp
//! `LfgLeaveAction::isUseful` + `LfgLeaveAction::Execute` (`MANGOSBOT_ZERO`), fired by
//! classic/src/modules/PlayerBots/playerbot/strategy/generic/LfgStrategy.cpp's "seldom" trigger.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::lfg::lfg_leave_useful;
use playerbot_world::World;

/// How often the bot reconsiders — upstream's "seldom" cadence.
const SELDOM_MS: u64 = 60_000;

/// The `lfg_leave` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "lfg_leave",
        placements: &[(Tree::Maintenance, 224)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "leave_a_stale_lfg_queue",
                handler: leave_lfg,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
            .every(SELDOM_MS)
        },
    }
}

/// `LfgLeaveAction`: leave once the wait is stale.
fn leave_lfg<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let board = ctx.interface.lfg_board();
    let me = shared::ObjectGuid::from_raw(ctx.bot_handle).counter();
    let queued = board.queued.get(&me).copied();
    // A member of a group whose leader still waits in the queue stays.
    let leader_queued = ctx
        .interface
        .bot_group_leader()
        .filter(|&leader| leader != ctx.bot_handle)
        .is_some_and(|leader| {
            board
                .queued
                .contains_key(&shared::ObjectGuid::from_raw(leader).counter())
        });
    let human_master = ctx.interface.bot_real_player_master().is_some();
    if !lfg_leave_useful(queued, leader_queued, human_master) {
        return BtResult::Failure;
    }
    if !ctx.interface.lfg_leave() {
        return BtResult::Failure;
    }
    ctx.blackboard.group_finder.queued = None;
    ctx.why(format_args!(
        "left the LFG queue after {} minutes",
        queued.map_or(0, |q| q.time_in_lfg_ms / 60_000)
    ));
    BtResult::Success
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use crate::engine::behaviour::Kit;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{LfgBoard, LfgQueued, MockEvent, MockWorld};

    fn leaves(waited_ms: u32) -> bool {
        let mut board = LfgBoard::default();
        board.queued.insert(
            1,
            LfgQueued {
                area_id: 1581,
                time_in_lfg_ms: waited_ms,
                grouped: false,
            },
        );
        let mut owned = TestCtxOwned::new();
        owned.interface = MockWorld::default().with_lfg_board(board);
        owned.time_ms = 10 * SELDOM_MS;
        let tree =
            (behaviour::<MockWorld>().build)(&Kit::new(PlayerClass::Mage, PlayerSpec::MageFrost))
                .into_bt();
        let mut ctx = owned.ctx();
        let _ = tree.tick(&mut ctx);
        owned.interface.events().contains(&MockEvent::LfgLeave)
    }

    #[test]
    fn a_bot_leaves_the_queue_only_after_five_minutes() {
        assert!(!leaves(crate::lfg::LFG_LEAVE_AFTER_MS - 1));
        assert!(leaves(crate::lfg::LFG_LEAVE_AFTER_MS));
    }
}
