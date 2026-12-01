//! The fight: the combat reactions and the combat pipeline ([`Tree::CombatReactions`]). Also fires
//! when group members are injured (healers top off out of combat), when dueling, or when commanded to
//! focus a target.
//!
//! `HasTankFocusTarget` lets tanks auto-engage mobs that have been marked with their assigned RTI icon
//! (via `@all tank <icon>`) even when the tank is not yet being attacked — a defensive tank with a
//! painted skull should charge in, not wait for aggro.

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `fight` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "fight",
        placements: &[(Tree::Combat, 200)],
        build: |kit| {
            Node::new(kit.tree(Tree::CombatReactions)).when(Sel!(
                Bt::InCombat,
                Bt::ShouldEngage,
                Bt::InDuel,
                // PvP (default-on): a nearby enemy player makes the bot enter combat regardless of
                // reactivity, matching upstream `AttackEnemyPlayersStrategy`'s emergency trigger.
                Seq!(Bt::StrategyEnabled(StrategyFlags::PVP), Bt::EnemyPlayerNear),
                Bt::GroupMembersBelow(1, 0.90),
                Bt::HasFocusTarget,
                Bt::HasTankFocusTarget,
            ))
        },
    }
}
