//! Answer a ready check: when the group leader (or an assistant) starts one, the bot answers ready.
//! The server's prompt reaches a bot as the `ReadyCheckRequested` event (it has no session to
//! receive `MSG_RAID_READY_CHECK`), which marks the check pending on the blackboard; this behaviour
//! takes it and answers once.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/generic/WorldPacketHandlerStrategy.cpp
//! ("ready check" → "ready check") and `actions/ReadyCheckAction.cpp`
//! (`ReadyCheckAction::ReadyCheck`): the bot always answers `uint8(1)` (ready) — its checkers
//! (health, mana, distance, a hunter's ammo and pet, food / water / potions) only colour the status
//! report it whispers the requester, which is not ported here.

use crate::Seq;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::blackboard::Key;
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// The `answer_ready_check` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "answer_ready_check",
        // Right after an expiring summon: a ready check times out too, and answering is instant.
        placements: &[(Tree::Maintenance, 385)],
        build: |_| {
            Node::new(Seq!(
                Bt::Custom(BehaviorLeaf {
                    label: "take_ready_check",
                    handler: take_ready_check,
                    display_text: None,
                }),
                Bt::AcceptReadyCheck,
            ))
        },
    }
}

/// Success once per started ready check: takes (clears) the pending mark so it is answered once.
fn take_ready_check<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.blackboard.get_u64(Key::ReadyCheckRequestedBy).is_none() {
        return BtResult::Failure;
    }
    ctx.blackboard.clear(Key::ReadyCheckRequestedBy);
    BtResult::Success
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use crate::engine::behaviour::Kit;
    use crate::engine::blackboard::Value;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{MockEvent, MockWorld};

    fn answers(owned: &mut TestCtxOwned) -> usize {
        let tree = (behaviour::<MockWorld>().build)(&Kit::new(
            PlayerClass::Paladin,
            PlayerSpec::PaladinHoly,
        ))
        .into_bt();
        let _ = tree.tick(&mut owned.ctx());
        owned
            .interface
            .events()
            .iter()
            .filter(|e| matches!(e, MockEvent::AcceptReadyCheck))
            .count()
    }

    #[test]
    fn a_started_ready_check_is_answered_once() {
        let mut owned = TestCtxOwned::new();
        owned
            .blackboard
            .set(Key::ReadyCheckRequestedBy, Value::U64(100));
        assert_eq!(answers(&mut owned), 1);
        // The mark is taken: the next tick answers nothing more.
        assert_eq!(answers(&mut owned), 1);
    }

    #[test]
    fn no_ready_check_no_answer() {
        let mut owned = TestCtxOwned::new();
        assert_eq!(answers(&mut owned), 0);
    }

    #[test]
    fn answer_ready_check_is_mounted_in_the_maintenance_tree() {
        let trees = crate::bot::init::build_bot_trees::<MockWorld>(
            PlayerClass::Druid,
            PlayerSpec::DruidRestoration,
        );
        assert!(format!("{:?}", trees.maintenance).contains("AcceptReadyCheck"));
    }
}
