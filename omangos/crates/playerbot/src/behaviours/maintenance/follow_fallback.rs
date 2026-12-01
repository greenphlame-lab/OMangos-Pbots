//! Follow as absolute fallback — but not during combat FSM (would fight with combat positioning,
//! causing the bot to ping-pong between following master and closing to target). Uses `InCombatFsm`
//! (not `InCombat`) because the server combat flag can briefly drop while the bot still has attackers.
//!
//! Also skipped when the bot is commanded to HOLD (Stay): this fallback runs every tick AFTER the
//! primary tree, so in Stay mode it was overriding `stay_mode`'s `StopMoving` — re-pulling the bot toward
//! its master's formation slot every 2s and drifting it off the spot it was told to hold (the "stayed
//! bot won't stand still / oscillates" bug). A held bot must stand its ground. upstream: `FollowStrategy`
//! is dropped under Stay.
//!
//! PASSIVE IS NOT A HOLD. It was excluded here too, which is why passive bots stood around doing
//! nothing: `passive` means "don't fight", not "don't move" — the bot must still walk with its master
//! (that is how you lead it away from a fight you don't want it in). Only `Stay` (and `guard`, via its
//! own subtree) deliberately roots a bot.
//!
//! And skipped while the bot is eating/drinking: `rest` (world tree) holds it seated with a stop each
//! tick, and this fallback — which runs after it — stood it up toward its slot every 2s, cancelling the
//! meal so it never recovered (the rest ↔ follow flip).
//!
//! And skipped while the bot is meeting its group at a dungeon's meeting stone (design D26): the
//! meet-up holds it at the stone, and this fallback, running after the primary tree, walked it after
//! a human who stepped off the stone — the live meeting-stone-fill: the gathered bots followed the
//! human 80 yards off, nobody was left at the stone, and the summon back never came.

use crate::bot::settings::BehaviorMode;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use playerbot_world::World;

/// The `follow_fallback` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "follow_fallback",
        placements: &[(Tree::Maintenance, 10)],
        build: |_| {
            Node::new(Bt::Follow)
                .when(Bt::InCombatFsm.not())
                .when(Bt::ModeIs(BehaviorMode::Stay).not())
                .when(Bt::Recovering.not())
                .when(Bt::Custom(BehaviorLeaf {
                    label: "not_meeting_at_a_stone",
                    handler: crate::behaviours::follow_mode::meet_at_meeting_stone::not_meeting,
                    display_text: None,
                }))
                .every(2_000)
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use crate::engine::behaviour::Kit;
    use crate::engine::bt_nodes::{BtNode, BtResult};
    use crate::engine::context::tests::TestCtxOwned;
    use crate::lfg::MeetUp;
    use playerbot_world::MockWorld;

    fn tick(owned: &mut TestCtxOwned) -> BtResult {
        let tree = (behaviour::<MockWorld>().build)(&Kit::new(
            PlayerClass::Warrior,
            PlayerSpec::WarriorArms,
        ))
        .into_bt();
        let mut ctx = owned.ctx();
        ctx.master_guid = Some(0xDEAD_BEEF);
        ctx.bot_handle = 0x1234_5678;
        tree.tick(&mut ctx)
    }

    /// A bot meeting its group at a dungeon's meeting stone is not walked after its master by the
    /// fallback follow; without a meet-up it follows.
    #[test]
    fn the_fallback_follow_leaves_a_meet_up_at_the_stone() {
        let mut meeting = TestCtxOwned::new();
        meeting.blackboard.group_finder.meet_up = Some(MeetUp::new(1581, meeting.time_ms));
        assert_eq!(tick(&mut meeting), BtResult::Failure);

        let mut free = TestCtxOwned::new();
        assert_eq!(tick(&mut free), BtResult::Success);
    }
}
