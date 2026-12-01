//! RANGED: keep distance + close if too far.

use crate::bot::settings::StrategyFlags;
use crate::engine::behaviour::{Behaviour, Node, Tree};
use crate::engine::bt::Bt;
use crate::{Sel, Seq};
use playerbot_world::World;

/// The `position_ranged` behaviour.
pub(crate) fn behaviour<W: World + 'static>() -> Behaviour<W> {
    Behaviour {
        name: "position_ranged",
        placements: &[(Tree::CombatPositioning, 200)],
        build: |_| {
            Node::new(Sel!(ranged_subtree(), Bt::FaceTarget))
                .when(Bt::StrategyEnabled(StrategyFlags::RANGED))
        },
    }
}

/// Ranged combat positioning. Gated on the RANGED strategy flag. Behaviours: walk closer to clear
/// an obstacle when there's no line of sight, chase when too far to cast (> 30y). When in range WITH
/// line of sight it returns Failure so the caller falls through to `FaceTarget` (turn-only, no
/// movement) and the bot PLANTS to cast.
///
/// NOTE: this deliberately does NOT kite (retreat) from a mob that closes to melee. A retreat issues
/// `move_to`, and ANY movement cancels a cast-time spell server-side — so a `MaintainRange(8)` here
/// made a low-level caster back-pedal from every melee mob, cancel its Frostbolt every tick, and kite
/// the mob until it de-aggroed without ever landing a spell. Casters now hold their ground and nuke.
/// Real kiting is situational and belongs to the flee / explicit-kite paths, not the default rotation
/// positioning.
fn ranged_subtree<W: World + 'static>() -> Bt<W> {
    Seq!(
        Bt::StrategyEnabled(StrategyFlags::RANGED),
        Sel!(
            // No line of sight → approach to CAST RANGE first (~18y), not all the
            // way to melee. A caster should "run until range and then attack",
            // not run onto the mob and stand there getting hit. Open terrain
            // (most quest mobs) gains LOS well before 18y, so the bot stops at
            // range and nukes.
            Seq!(Bt::TargetInLos.not(), Bt::CloseToTarget(18.0)),
            // Still no LOS even at 18y (a real obstacle: wall/cave) → close to
            // adjacent so it can clear the obstacle and cast.
            Seq!(Bt::TargetInLos.not(), Bt::CloseToTarget(5.0)),
            // In LOS but too far to cast → close to 30y, then hold and nuke.
            Bt::CloseToTarget(30.0),
        ),
    )
}
