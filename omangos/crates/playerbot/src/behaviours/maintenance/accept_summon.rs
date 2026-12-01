//! Accept a summon — a warlock's Ritual of Summoning or a meeting stone — when it comes from the
//! bot's master, its group leader or a GM, or from a groupmate while the group gathers at a
//! dungeon's meeting stone (the bot at the stone summoning the rest, design D26); anyone else's
//! offer is left to expire.
//!
//! upstream: classic/src/modules/PlayerBots/playerbot/strategy/generic/WorldPacketHandlerStrategy.cpp
//! ("summon request" → "accept summon") and `actions/UseMeetingStoneAction.cpp`
//! (`AcceptSummonAction::Execute`, a `CMSG_SUMMON_RESPONSE` naming the summoner). Upstream accepts
//! every summon; a bot here only follows the people it serves (D26: the meeting-stone summon that
//! gathers a group), so a stranger cannot pull a bot across the world.

use crate::Seq;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use playerbot_world::World;

/// The `accept_summon` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "accept_summon",
        // First in upkeep: an offer expires, and accepting it ends whatever else the bot was doing.
        placements: &[(Tree::Maintenance, 390)],
        build: |_| {
            Node::new(Seq!(
                Bt::Custom(BehaviorLeaf {
                    label: "summoned_by_master_leader_or_gm",
                    handler: summoned_by_master_leader_or_gm,
                    display_text: None,
                }),
                Bt::AcceptSummon,
            ))
            .every(1_000)
        },
    }
}

/// Whether the pending summon's summoner is the bot's master, its group leader, or a GM.
fn summoned_by_master_leader_or_gm<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    let Some((summoner, is_gm)) = ctx.interface.pending_summoner() else {
        return BtResult::Failure;
    };
    let gathering_groupmate = ctx.blackboard.group_finder.meet_up.is_some()
        && ctx
            .interface
            .bot_group_members()
            .as_slice()
            .contains(&summoner);
    let trusted = is_gm
        || ctx.master_guid == Some(summoner)
        || ctx.interface.bot_group_leader() == Some(summoner)
        || gathering_groupmate;
    if trusted {
        BtResult::Success
    } else {
        ctx.fail_why(format_args!(
            "summon from 0x{summoner:X} ignored (not master / leader / GM)"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use crate::engine::behaviour::Kit;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{MockEvent, MockWorld};

    const MASTER: u64 = 100;
    const LEADER: u64 = 101;
    const STRANGER: u64 = 102;

    fn accepts(world: MockWorld, master: Option<u64>) -> bool {
        let mut owned = TestCtxOwned::new();
        owned.interface = world;
        let tree = (behaviour::<MockWorld>().build)(&Kit::new(
            PlayerClass::Priest,
            PlayerSpec::PriestHoly,
        ))
        .into_bt();
        let mut ctx = owned.ctx();
        ctx.master_guid = master;
        let _ = tree.tick(&mut ctx);
        owned
            .interface
            .events()
            .iter()
            .any(|e| matches!(e, MockEvent::AcceptSummon))
    }

    fn offer(summoner: u64, is_gm: bool) -> MockWorld {
        MockWorld::builder()
            .build()
            .with_group_leader(LEADER)
            .with_pending_summon(summoner, is_gm)
    }

    #[test]
    fn the_masters_summon_is_accepted() {
        assert!(accepts(offer(MASTER, false), Some(MASTER)));
    }

    #[test]
    fn the_group_leaders_meeting_stone_summon_is_accepted() {
        assert!(accepts(offer(LEADER, false), None));
    }

    #[test]
    fn a_gms_summon_is_accepted() {
        assert!(accepts(offer(STRANGER, true), Some(MASTER)));
    }

    #[test]
    fn a_strangers_summon_is_left_to_expire() {
        assert!(!accepts(offer(STRANGER, false), Some(MASTER)));
    }

    /// While the group gathers at a dungeon's stone, the groupmate at the stone may summon the bot
    /// (design D26); outside a gathering a groupmate who is neither master nor leader may not.
    #[test]
    fn a_groupmates_summon_is_accepted_only_during_a_meet_up() {
        const MATE: u64 = 103;
        let run = |gathering: bool| {
            let mut owned = TestCtxOwned::new();
            owned.snap.group_members[0] = MATE;
            owned.snap.group_size = 1;
            owned.interface = offer(MATE, false);
            if gathering {
                owned.blackboard.group_finder.meet_up = Some(crate::lfg::MeetUp::new(1581, 0));
            }
            let tree = (behaviour::<MockWorld>().build)(&Kit::new(
                PlayerClass::Priest,
                PlayerSpec::PriestHoly,
            ))
            .into_bt();
            let mut ctx = owned.ctx();
            ctx.master_guid = Some(MASTER);
            let _ = tree.tick(&mut ctx);
            owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::AcceptSummon))
        };
        assert!(run(true));
        assert!(!run(false));
    }

    #[test]
    fn accept_summon_is_mounted_in_the_maintenance_tree() {
        let trees = crate::bot::init::build_bot_trees::<MockWorld>(
            PlayerClass::Warlock,
            PlayerSpec::WarlockDemonology,
        );
        assert!(format!("{:?}", trees.maintenance).contains("AcceptSummon"));
    }
}
