//! Help a groupmate's summon: a grouped bot next to a summoning portal — the one a meeting stone
//! opens (two participants) or a warlock's Ritual of Summoning (three) — clicks it once, so the
//! summon completes without a human having to (design D26, the meet-up at a dungeon's stone). The
//! core accepts only the portal owner's groupmates.
//!
//! upstream: classic/src/game/Entities/GameObject.cpp `GameObject::Use`
//! (`GAMEOBJECT_TYPE_SUMMONING_RITUAL`) is the click; upstream's bots never make it — a human's
//! groupmates had to.

use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::{BehaviorLeaf, Bt};
use crate::engine::bt_nodes::BtResult;
use crate::engine::context::TickContext;
use crate::lfg::{MEETING_STONE_PORTAL, RITUAL_PORTAL};
use playerbot_world::World;

/// How close a portal must be to be clicked (`INTERACTION_DISTANCE`).
const PORTAL_REACH: f32 = 5.0;
/// How far a groupmate's portal is seen and walked to: the meet-up's gathered radius round the
/// stone. The stone's portal opens in front of its summoner, often more than [`PORTAL_REACH`] from
/// the others gathered there — the live meeting-stone-fill run: no helper stood in reach, the
/// portal timed out and the human was never summoned.
const PORTAL_SEEN: f32 = 20.0;

/// The `help_summoning_ritual` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "help_summoning_ritual",
        placements: &[(Tree::Maintenance, 388)],
        build: |_| {
            Node::new(Bt::Custom(BehaviorLeaf {
                label: "click_a_groupmates_summoning_portal",
                handler: click_portal,
                display_text: None,
            }))
            .when(Bt::InCombat.not())
            .every(1_000)
        },
    }
}

/// Click the nearest summoning portal of the group, once per portal — walking up to it first when
/// it opened out of reach.
fn click_portal<W: World + 'static>(ctx: &mut TickContext<'_, W>) -> BtResult {
    if ctx.interface.bot_group_members().as_slice().is_empty() {
        return BtResult::Failure;
    }
    let here = ctx.self_pos();
    let distance = |at: &playerbot_world::BotPosition| (at.x - here.x).hypot(at.y - here.y);
    let portal = [MEETING_STONE_PORTAL, RITUAL_PORTAL]
        .into_iter()
        .flat_map(|entry| {
            ctx.interface
                .gameobject_hazards_by_entry(entry, PORTAL_SEEN)
        })
        .filter(|(guid, at)| {
            ctx.blackboard.group_finder.helped_portal != Some(*guid) && distance(at) <= PORTAL_SEEN
        })
        .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)));
    let Some((portal, at)) = portal else {
        return BtResult::Failure;
    };
    if distance(&at) > PORTAL_REACH {
        if !ctx.interface.move_to(at.x, at.y, at.z) {
            return BtResult::Failure;
        }
        ctx.why(format_args!(
            "walking to help a summon at portal 0x{portal:X}"
        ));
        return BtResult::Running;
    }
    if !ctx.interface.use_gameobject(portal) {
        return BtResult::Failure;
    }
    ctx.blackboard.group_finder.helped_portal = Some(portal);
    ctx.why(format_args!("helping a summon at portal 0x{portal:X}"));
    BtResult::Success
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::state::{PlayerClass, PlayerSpec};
    use crate::engine::behaviour::Kit;
    use crate::engine::bt_nodes::BtNode;
    use crate::engine::context::tests::TestCtxOwned;
    use playerbot_world::{MockEvent, MockWorld};

    fn tick(owned: &mut TestCtxOwned) -> BtResult {
        let tree =
            (behaviour::<MockWorld>().build)(&Kit::new(PlayerClass::Mage, PlayerSpec::MageFrost))
                .into_bt();
        let mut ctx = owned.ctx();
        tree.tick(&mut ctx)
    }

    #[test]
    fn a_grouped_bot_clicks_a_summoning_portal_once() {
        let mut owned = TestCtxOwned::new();
        owned.snap.group_size = 2;
        owned.snap.group_members[0] = 7;
        owned.interface =
            MockWorld::default().with_gameobject_hazards(MEETING_STONE_PORTAL, &[(1.0, 1.0, 0.0)]);
        assert_eq!(tick(&mut owned), BtResult::Success);
        assert!(owned.blackboard.group_finder.helped_portal.is_some());
        // The same portal is not clicked again (its channel would restart).
        owned.time_ms += 5_000;
        assert_eq!(tick(&mut owned), BtResult::Failure);
    }

    /// A portal that opened out of reach is walked to, then clicked.
    #[test]
    fn a_grouped_bot_walks_to_a_portal_out_of_reach_then_clicks_it() {
        let mut owned = TestCtxOwned::new();
        owned.snap.group_size = 2;
        owned.snap.group_members[0] = 7;
        owned.interface =
            MockWorld::default().with_gameobject_hazards(MEETING_STONE_PORTAL, &[(12.0, 0.0, 0.0)]);
        assert_eq!(tick(&mut owned), BtResult::Running, "walking up to it");
        assert!(
            owned
                .interface
                .events()
                .iter()
                .any(|e| matches!(e, MockEvent::MoveTo { x, .. } if (*x - 12.0).abs() < 0.1)),
            "the bot walks to the portal"
        );
        assert!(owned.blackboard.group_finder.helped_portal.is_none());
        // Arrived next to it.
        owned.snap.self_.pos.x = 10.0;
        owned.time_ms += 5_000;
        assert_eq!(tick(&mut owned), BtResult::Success);
        assert!(owned.blackboard.group_finder.helped_portal.is_some());
    }

    /// A portal beyond the gathering is not this group's business.
    #[test]
    fn a_far_portal_is_left_alone() {
        let mut owned = TestCtxOwned::new();
        owned.snap.group_size = 2;
        owned.snap.group_members[0] = 7;
        owned.interface =
            MockWorld::default().with_gameobject_hazards(MEETING_STONE_PORTAL, &[(40.0, 0.0, 0.0)]);
        assert_eq!(tick(&mut owned), BtResult::Failure);
    }

    #[test]
    fn an_ungrouped_bot_leaves_portals_alone() {
        let mut owned = TestCtxOwned::new();
        owned.interface =
            MockWorld::default().with_gameobject_hazards(MEETING_STONE_PORTAL, &[(1.0, 1.0, 0.0)]);
        assert_eq!(tick(&mut owned), BtResult::Failure);
    }
}
